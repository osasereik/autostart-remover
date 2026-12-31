use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Source {
    RegistryRun,
    RegistryRunOnce,
    StartupFolder,
    ScheduledTask,
    Service,
    StoreApp,
    /// `Policies\Explorer\Run` keys set by group policy (or by software abusing them).
    PolicyRun,
    /// Active Setup per-user install stubs.
    ActiveSetup,
    /// Winlogon shell/userinit, AppInit DLLs, IFEO debuggers, browser helper objects.
    SystemHook,
    /// Permanent WMI event subscriptions.
    Wmi,
    /// Kernel and file-system drivers loaded at boot.
    Driver,
}

impl Source {
    pub const ALL: [Source; 11] = [
        Source::RegistryRun,
        Source::RegistryRunOnce,
        Source::StartupFolder,
        Source::StoreApp,
        Source::ScheduledTask,
        Source::Service,
        Source::PolicyRun,
        Source::ActiveSetup,
        Source::SystemHook,
        Source::Wmi,
        Source::Driver,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Source::RegistryRun => "Registry (Run)",
            Source::RegistryRunOnce => "Registry (RunOnce)",
            Source::StartupFolder => "Startup folder",
            Source::ScheduledTask => "Scheduled task",
            Source::Service => "Service",
            Source::StoreApp => "Store app",
            Source::PolicyRun => "Policy Run key",
            Source::ActiveSetup => "Active Setup",
            Source::SystemHook => "System hook",
            Source::Wmi => "WMI subscription",
            Source::Driver => "Driver",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Source::RegistryRun => "Run key",
            Source::RegistryRunOnce => "RunOnce",
            Source::StartupFolder => "Folder",
            Source::ScheduledTask => "Task",
            Source::Service => "Service",
            Source::StoreApp => "Store app",
            Source::PolicyRun => "Policy",
            Source::ActiveSetup => "Active Setup",
            Source::SystemHook => "Hook",
            Source::Wmi => "WMI",
            Source::Driver => "Driver",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scope {
    CurrentUser,
    AllUsers,
}

impl Scope {
    pub fn label(self) -> &'static str {
        match self {
            Scope::CurrentUser => "Current user",
            Scope::AllUsers => "All users",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StartupItem {
    /// Stable identifier (source + location + name) used for selection.
    pub id: String,
    pub name: String,
    /// Full command line (or task action / service image path).
    pub command: String,
    /// Best-effort resolved executable path.
    pub exe_path: Option<PathBuf>,
    pub source: Source,
    pub scope: Scope,
    /// Where the entry lives: registry key, folder path, task path or service name.
    pub location: String,
    pub enabled: bool,
    /// Whether toggling is supported for this entry.
    pub can_toggle: bool,
    /// Whether the entry can be deleted (registry values and startup folder files).
    pub can_delete: bool,
    /// True for Microsoft / Windows components, hidden unless the user opts in.
    pub is_windows: bool,
    /// Extra human-readable detail (trigger, description, start type ...).
    pub details: String,
    /// Registry value name when it differs from the display name.
    #[serde(default)]
    pub reg_value: Option<String>,
    /// True for entries in places legitimate software rarely uses (IFEO debuggers,
    /// WMI consumers, a replaced Windows shell ...). Worth a second look.
    #[serde(default)]
    pub suspicious: bool,
}

impl StartupItem {
    pub fn matches(&self, needle: &str) -> bool {
        if needle.is_empty() {
            return true;
        }
        let n = needle.to_lowercase();
        self.name.to_lowercase().contains(&n)
            || self.command.to_lowercase().contains(&n)
            || self.location.to_lowercase().contains(&n)
            || self.details.to_lowercase().contains(&n)
    }
}

/// Extract the executable path from a command line such as
/// `"C:\Program Files\Foo\foo.exe" --tray` or `C:\Windows\system32\svchost.exe -k netsvcs`.
pub fn exe_from_command(cmd: &str) -> Option<PathBuf> {
    let cmd = expand_env(cmd.trim());
    if cmd.is_empty() {
        return None;
    }
    let candidate = if let Some(rest) = cmd.strip_prefix('"') {
        rest.split('"').next().unwrap_or("").to_string()
    } else {
        // Unquoted: the path may contain spaces, so try progressively longer prefixes
        // ending in a known executable extension.
        let lower = cmd.to_lowercase();
        let mut best: Option<String> = None;
        for ext in [".exe", ".com", ".bat", ".cmd", ".scr", ".dll", ".vbs", ".js", ".msc"] {
            if let Some(pos) = lower.find(ext) {
                let end = pos + ext.len();
                let s = cmd[..end].to_string();
                if best.as_ref().map_or(true, |b| s.len() < b.len()) {
                    best = Some(s);
                }
            }
        }
        best.unwrap_or_else(|| cmd.split_whitespace().next().unwrap_or("").to_string())
    };
    let candidate = candidate.trim().trim_matches('"').to_string();
    if candidate.is_empty() {
        return None;
    }
    let mut p = PathBuf::from(&candidate);
    // Service image paths sometimes use the NT form `\??\C:\...` or `\SystemRoot\...`.
    let s = candidate.replace("\\??\\", "");
    if s.to_lowercase().starts_with("\\systemroot\\") {
        if let Ok(root) = std::env::var("SystemRoot") {
            p = PathBuf::from(format!("{root}{}", &s[11..]));
        }
    } else if s != candidate {
        p = PathBuf::from(s);
    } else if !p.is_absolute() {
        // Bare "system32\foo.exe" or "foo.exe": try System32 and the Windows dir.
        if let Ok(root) = std::env::var("SystemRoot") {
            for base in [format!("{root}\\System32"), root.clone()] {
                let cand = PathBuf::from(&base).join(&p);
                if cand.exists() {
                    p = cand;
                    break;
                }
            }
        }
    }
    Some(p)
}

/// Split a command line into (program, arguments) for APIs that want them apart.
pub fn split_command(cmd: &str) -> (String, String) {
    let cmd = expand_env(cmd.trim());
    if let Some(rest) = cmd.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return (rest[..end].to_string(), rest[end + 1..].trim().to_string());
        }
        return (rest.to_string(), String::new());
    }
    match exe_from_command(&cmd) {
        Some(p) => {
            let exe = p.to_string_lossy().to_string();
            // Arguments are whatever follows the executable's extension in the original text.
            let lower = cmd.to_lowercase();
            let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())).unwrap_or_default();
            let args = match (!ext.is_empty()).then(|| lower.find(&ext)).flatten() {
                Some(pos) => cmd[pos + ext.len()..].trim().to_string(),
                None => cmd.split_once(char::is_whitespace).map(|(_, a)| a.trim().to_string()).unwrap_or_default(),
            };
            (exe, args)
        }
        None => (cmd, String::new()),
    }
}

/// Make a string safe to use as a file or task name.
pub fn sanitize_name(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').to_string();
    if cleaned.is_empty() { "entry".into() } else { cleaned.chars().take(80).collect() }
}

/// Expand `%VAR%` style environment variables.
pub fn expand_env(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) => {
                let var = &after[..end];
                match std::env::var(var) {
                    Ok(v) => out.push_str(&v),
                    Err(_) => {
                        out.push('%');
                        out.push_str(var);
                        out.push('%');
                    }
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// True when the path points inside the Windows directory.
pub fn is_windows_path(p: &std::path::Path) -> bool {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    p.to_string_lossy()
        .to_lowercase()
        .starts_with(&root.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_command_with_args() {
        let p = exe_from_command(r#""C:\Program Files\Foo\foo.exe" --tray --quiet"#).unwrap();
        assert_eq!(p, PathBuf::from(r"C:\Program Files\Foo\foo.exe"));
    }

    #[test]
    fn unquoted_command_with_spaces_in_path() {
        let p = exe_from_command(r"C:\Program Files\Foo Bar\foo.exe -k netsvcs").unwrap();
        assert_eq!(p, PathBuf::from(r"C:\Program Files\Foo Bar\foo.exe"));
    }

    #[test]
    fn nt_device_prefix_is_stripped() {
        let p = exe_from_command(r"\??\C:\Windows\system32\foo.exe").unwrap();
        assert_eq!(p, PathBuf::from(r"C:\Windows\system32\foo.exe"));
    }

    #[test]
    fn env_vars_expand() {
        std::env::set_var("AUTOSTART_TEST_VAR", "X:\\dir");
        assert_eq!(expand_env("%AUTOSTART_TEST_VAR%\\a.exe"), "X:\\dir\\a.exe");
        assert_eq!(expand_env("%NOPE_NOT_SET%\\a.exe"), "%NOPE_NOT_SET%\\a.exe");
        assert_eq!(expand_env("plain"), "plain");
    }

    #[test]
    fn split_quoted_and_unquoted() {
        assert_eq!(
            split_command(r#""C:\Program Files\Foo\foo.exe" --tray -x"#),
            (r"C:\Program Files\Foo\foo.exe".to_string(), "--tray -x".to_string())
        );
        assert_eq!(
            split_command(r"C:\Tools\My App\app.exe /background"),
            (r"C:\Tools\My App\app.exe".to_string(), "/background".to_string())
        );
        assert_eq!(split_command(r"C:\Tools\app.exe"), (r"C:\Tools\app.exe".to_string(), String::new()));
    }

    #[test]
    fn names_are_sanitized() {
        assert_eq!(sanitize_name(r#"a\b/c:d*e?f"g<h>i|j"#), "a_b_c_d_e_f_g_h_i_j");
        assert_eq!(sanitize_name("  .. "), "entry");
    }

    #[test]
    fn empty_command_gives_none() {
        assert!(exe_from_command("").is_none());
        assert!(exe_from_command("   ").is_none());
    }
}
