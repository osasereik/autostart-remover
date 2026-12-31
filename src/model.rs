use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    RegistryRun,
    RegistryRunOnce,
    StartupFolder,
    ScheduledTask,
    Service,
    StoreApp,
}

impl Source {
    pub const ALL: [Source; 6] = [
        Source::RegistryRun,
        Source::RegistryRunOnce,
        Source::StartupFolder,
        Source::StoreApp,
        Source::ScheduledTask,
        Source::Service,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Source::RegistryRun => "Registry (Run)",
            Source::RegistryRunOnce => "Registry (RunOnce)",
            Source::StartupFolder => "Startup folder",
            Source::ScheduledTask => "Scheduled task",
            Source::Service => "Service",
            Source::StoreApp => "Store app",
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
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

#[derive(Clone, Debug)]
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
    fn empty_command_gives_none() {
        assert!(exe_from_command("").is_none());
        assert!(exe_from_command("   ").is_none());
    }
}
