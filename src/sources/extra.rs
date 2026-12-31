//! Less common autostart locations: policy Run keys, Active Setup, and the system
//! hooks (Winlogon, AppInit DLLs, IFEO debuggers, browser helper objects) that the
//! Sysinternals Autoruns tool also reports.

use crate::model::{exe_from_command, expand_env, is_windows_path, Scope, Source, StartupItem};
use crate::sources::approved;
use crate::sources::registry::reg_string;
use winreg::enums::*;
use winreg::RegKey;

fn hives() -> [(Scope, RegKey, &'static str); 2] {
    [
        (Scope::CurrentUser, RegKey::predef(HKEY_CURRENT_USER), "HKCU"),
        (Scope::AllUsers, RegKey::predef(HKEY_LOCAL_MACHINE), "HKLM"),
    ]
}

fn item(source: Source, scope: Scope, id: String, name: String, command: String, location: String) -> StartupItem {
    let exe_path = exe_from_command(&command);
    StartupItem {
        id,
        name,
        command,
        exe_path,
        source,
        scope,
        location,
        enabled: true,
        can_toggle: false,
        can_delete: false,
        is_windows: false,
        details: String::new(),
        reg_value: None,
        suspicious: false,
    }
}

pub fn scan() -> Vec<StartupItem> {
    let mut out = Vec::new();
    policy_run(&mut out);
    active_setup(&mut out);
    winlogon(&mut out);
    appinit(&mut out);
    ifeo(&mut out);
    browser_helpers(&mut out);
    out
}

/// `Policies\Explorer\Run`: started at logon like a Run key, but invisible to Task
/// Manager and not governed by StartupApproved.
fn policy_run(out: &mut Vec<StartupItem>) {
    const PATHS: [&str; 2] = [
        r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer\Run",
        r"Software\Wow6432Node\Microsoft\Windows\CurrentVersion\Policies\Explorer\Run",
    ];
    for (scope, root, hive) in hives() {
        for path in PATHS {
            let Ok(key) = root.open_subkey_with_flags(path, KEY_READ | KEY_WOW64_64KEY) else { continue };
            for (name, value) in key.enum_values().flatten() {
                if name.is_empty() {
                    continue;
                }
                let location = format!(r"{hive}\{path}");
                let mut it = item(
                    Source::PolicyRun,
                    scope,
                    format!("policy|{location}|{name}"),
                    name,
                    reg_string(&value),
                    location,
                );
                it.can_delete = true;
                it.details = "Policy Run key: starts at logon, cannot be switched off, only deleted. Set by group policy or by software that wants to stay out of Task Manager.".into();
                out.push(it);
            }
        }
    }
}

/// Active Setup runs each component's StubPath once per user at logon.
fn active_setup(out: &mut Vec<StartupItem>) {
    const PATHS: [&str; 2] = [
        r"Software\Microsoft\Active Setup\Installed Components",
        r"Software\Wow6432Node\Microsoft\Active Setup\Installed Components",
    ];
    let root = RegKey::predef(HKEY_LOCAL_MACHINE);
    for path in PATHS {
        let Ok(key) = root.open_subkey_with_flags(path, KEY_READ | KEY_WOW64_64KEY) else { continue };
        for sub in key.enum_keys().flatten() {
            let Ok(k) = key.open_subkey_with_flags(&sub, KEY_READ | KEY_WOW64_64KEY) else { continue };
            let stub: String = k.get_value("StubPath").unwrap_or_default();
            if stub.trim().is_empty() {
                continue;
            }
            let command = expand_env(&stub);
            let display: String = k.get_value("").unwrap_or_default();
            let installed: u32 = k.get_value("IsInstalled").unwrap_or(1);
            let location = format!(r"HKLM\{path}\{sub}");
            let mut it = item(
                Source::ActiveSetup,
                Scope::AllUsers,
                format!("activesetup|{location}"),
                if display.trim().is_empty() { sub.clone() } else { display },
                command,
                location,
            );
            it.enabled = installed != 0;
            it.can_toggle = true;
            // Stubs without a drive path (`/UserInstall`, `U`) are Windows built-ins.
            it.is_windows = !it.command.contains(":\\") || it.exe_path.as_deref().map(is_windows_path).unwrap_or(true);
            it.details = "Active Setup: runs once for each user at their next logon, and again when the component's version changes.".into();
            out.push(it);
        }
    }
}

pub fn set_active_setup_enabled(it: &StartupItem, enabled: bool) -> Result<(), String> {
    let sub = it.location.strip_prefix("HKLM\\").ok_or("Unexpected registry location")?;
    let key = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(sub, KEY_SET_VALUE | KEY_WOW64_64KEY)
        .map_err(|e| approved::friendly(e, Scope::AllUsers))?;
    key.set_value("IsInstalled", &(enabled as u32))
        .map_err(|e| approved::friendly(e, Scope::AllUsers))
}

/// Winlogon `Shell` and `Userinit` decide what runs the moment a user signs in.
fn winlogon(out: &mut Vec<StartupItem>) {
    const PATH: &str = r"Software\Microsoft\Windows NT\CurrentVersion\Winlogon";
    for (scope, root, hive) in hives() {
        let Ok(key) = root.open_subkey_with_flags(PATH, KEY_READ | KEY_WOW64_64KEY) else { continue };
        for value in ["Shell", "Userinit", "Taskman", "AppSetup"] {
            let Ok(data) = key.get_value::<String, _>(value) else { continue };
            if data.trim().is_empty() {
                continue;
            }
            let lower = data.trim().trim_end_matches(',').to_lowercase();
            let normal = match value {
                "Shell" => lower == "explorer.exe",
                "Userinit" => lower.ends_with(r"\system32\userinit.exe") || lower == "userinit.exe",
                _ => false,
            };
            // The per-user hive normally has no Shell/Userinit at all.
            let suspicious = !normal || scope == Scope::CurrentUser;
            let location = format!(r"{hive}\{PATH}");
            let mut it = item(
                Source::SystemHook,
                scope,
                format!("winlogon|{location}|{value}"),
                format!("Winlogon {value}"),
                data,
                location,
            );
            it.reg_value = Some(value.to_string());
            it.is_windows = !suspicious;
            it.suspicious = suspicious;
            it.details = if suspicious {
                "Winlogon value differs from the Windows default. Malware replaces these to run at every sign-in. Check the command carefully.".into()
            } else {
                "Winlogon value at its Windows default.".into()
            };
            out.push(it);
        }
    }
}

/// AppInit_DLLs are loaded into every process that uses user32.dll.
fn appinit(out: &mut Vec<StartupItem>) {
    const PATHS: [&str; 2] = [
        r"Software\Microsoft\Windows NT\CurrentVersion\Windows",
        r"Software\Wow6432Node\Microsoft\Windows NT\CurrentVersion\Windows",
    ];
    let root = RegKey::predef(HKEY_LOCAL_MACHINE);
    for path in PATHS {
        let Ok(key) = root.open_subkey_with_flags(path, KEY_READ | KEY_WOW64_64KEY) else { continue };
        let dlls: String = key.get_value("AppInit_DLLs").unwrap_or_default();
        if dlls.trim().is_empty() {
            continue;
        }
        let load: u32 = key.get_value("LoadAppInit_DLLs").unwrap_or(0);
        let location = format!(r"HKLM\{path}");
        let mut it = item(
            Source::SystemHook,
            Scope::AllUsers,
            format!("appinit|{location}"),
            "AppInit DLLs".into(),
            dlls,
            location,
        );
        it.reg_value = Some("AppInit_DLLs".into());
        it.enabled = load != 0;
        it.suspicious = true;
        it.details = "DLLs injected into every program that shows a window. Rarely legitimate on modern Windows.".into();
        out.push(it);
    }
}

/// An IFEO `Debugger` value makes Windows launch another program instead of the
/// named executable.
fn ifeo(out: &mut Vec<StartupItem>) {
    const PATHS: [&str; 2] = [
        r"Software\Microsoft\Windows NT\CurrentVersion\Image File Execution Options",
        r"Software\Wow6432Node\Microsoft\Windows NT\CurrentVersion\Image File Execution Options",
    ];
    let root = RegKey::predef(HKEY_LOCAL_MACHINE);
    for path in PATHS {
        let Ok(key) = root.open_subkey_with_flags(path, KEY_READ | KEY_WOW64_64KEY) else { continue };
        for exe in key.enum_keys().flatten() {
            let Ok(k) = key.open_subkey_with_flags(&exe, KEY_READ | KEY_WOW64_64KEY) else { continue };
            let Ok(debugger) = k.get_value::<String, _>("Debugger") else { continue };
            if debugger.trim().is_empty() {
                continue;
            }
            let location = format!(r"HKLM\{path}\{exe}");
            let mut it = item(
                Source::SystemHook,
                Scope::AllUsers,
                format!("ifeo|{location}"),
                format!("Debugger for {exe}"),
                debugger,
                location,
            );
            it.reg_value = Some("Debugger".into());
            it.can_delete = true;
            it.suspicious = true;
            it.details = format!("Whenever {exe} is started, Windows runs this command instead. Used by debuggers and replacement tools, and by malware to hijack or block programs.");
            out.push(it);
        }
    }
}

/// Browser Helper Objects load into Internet Explorer and File Explorer.
fn browser_helpers(out: &mut Vec<StartupItem>) {
    const PATHS: [&str; 2] = [
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Browser Helper Objects",
        r"Software\Wow6432Node\Microsoft\Windows\CurrentVersion\Explorer\Browser Helper Objects",
    ];
    let root = RegKey::predef(HKEY_LOCAL_MACHINE);
    let classes = RegKey::predef(HKEY_CLASSES_ROOT);
    let mut seen = std::collections::HashSet::new();
    for path in PATHS {
        let Ok(key) = root.open_subkey_with_flags(path, KEY_READ | KEY_WOW64_64KEY) else { continue };
        for clsid in key.enum_keys().flatten() {
            // Skip non-CLSID subkeys (Autoruns parks disabled entries in one) and the
            // 32-bit view when it mirrors the 64-bit one.
            if !clsid.starts_with('{') || !seen.insert(clsid.to_lowercase()) {
                continue;
            }
            let class = classes.open_subkey_with_flags(format!(r"CLSID\{clsid}"), KEY_READ).ok();
            let name: String = class
                .as_ref()
                .and_then(|c| c.get_value("").ok())
                .filter(|n: &String| !n.trim().is_empty())
                .unwrap_or_else(|| clsid.clone());
            let dll: String = class
                .as_ref()
                .and_then(|c| c.open_subkey_with_flags("InprocServer32", KEY_READ).ok())
                .and_then(|k| k.get_value("").ok())
                .unwrap_or_default();
            let location = format!(r"HKLM\{path}\{clsid}");
            let mut it = item(
                Source::SystemHook,
                Scope::AllUsers,
                format!("bho|{location}"),
                format!("Browser helper: {name}"),
                expand_env(&dll),
                location,
            );
            it.is_windows = it.exe_path.as_deref().map(is_windows_path).unwrap_or(false);
            it.details = "Browser Helper Object: a DLL loaded into Explorer and Internet Explorer.".into();
            out.push(it);
        }
    }
}
