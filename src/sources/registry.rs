//! Classic `Run` / `RunOnce` registry keys.

use crate::model::{exe_from_command, Scope, Source, StartupItem};
use crate::sources::approved;
use winreg::enums::*;
use winreg::{RegKey, RegValue};

struct KeySpec {
    scope: Scope,
    source: Source,
    path: &'static str,
    wow64: bool,
}

const KEYS: &[KeySpec] = &[
    KeySpec { scope: Scope::CurrentUser, source: Source::RegistryRun, path: r"Software\Microsoft\Windows\CurrentVersion\Run", wow64: false },
    KeySpec { scope: Scope::CurrentUser, source: Source::RegistryRun, path: r"Software\Wow6432Node\Microsoft\Windows\CurrentVersion\Run", wow64: true },
    KeySpec { scope: Scope::CurrentUser, source: Source::RegistryRunOnce, path: r"Software\Microsoft\Windows\CurrentVersion\RunOnce", wow64: false },
    KeySpec { scope: Scope::AllUsers, source: Source::RegistryRun, path: r"Software\Microsoft\Windows\CurrentVersion\Run", wow64: false },
    KeySpec { scope: Scope::AllUsers, source: Source::RegistryRun, path: r"Software\Wow6432Node\Microsoft\Windows\CurrentVersion\Run", wow64: true },
    KeySpec { scope: Scope::AllUsers, source: Source::RegistryRunOnce, path: r"Software\Microsoft\Windows\CurrentVersion\RunOnce", wow64: false },
    KeySpec { scope: Scope::AllUsers, source: Source::RegistryRunOnce, path: r"Software\Wow6432Node\Microsoft\Windows\CurrentVersion\RunOnce", wow64: true },
];

fn hive(scope: Scope) -> (RegKey, &'static str) {
    match scope {
        Scope::CurrentUser => (RegKey::predef(HKEY_CURRENT_USER), "HKCU"),
        Scope::AllUsers => (RegKey::predef(HKEY_LOCAL_MACHINE), "HKLM"),
    }
}

pub fn reg_string(v: &RegValue) -> String {
    match v.vtype {
        REG_SZ | REG_EXPAND_SZ | REG_MULTI_SZ => {
            let u16s: Vec<u16> = v
                .bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .take_while(|&c| c != 0)
                .collect();
            String::from_utf16_lossy(&u16s)
        }
        _ => format!("<{:?}>", v.vtype),
    }
}

pub fn scan() -> Vec<StartupItem> {
    let mut out = Vec::new();
    for spec in KEYS {
        let (root, hive_name) = hive(spec.scope);
        let Ok(key) = root.open_subkey_with_flags(spec.path, KEY_READ | KEY_WOW64_64KEY) else {
            continue;
        };
        for (name, value) in key.enum_values().flatten() {
            if name.is_empty() {
                continue;
            }
            let command = reg_string(&value);
            let location = format!(r"{hive_name}\{}", spec.path);
            let enabled = match spec.source {
                Source::RegistryRun => approved::is_enabled(spec.scope, spec.source, spec.wow64, &name),
                _ => true,
            };
            let exe_path = exe_from_command(&command);
            out.push(StartupItem {
                id: format!("reg|{location}|{name}"),
                name: name.clone(),
                command,
                exe_path,
                source: spec.source,
                scope: spec.scope,
                location,
                enabled,
                can_toggle: spec.source == Source::RegistryRun,
                can_delete: true,
                is_windows: false,
                details: match spec.source {
                    Source::RegistryRunOnce => "Runs once at next logon, then Windows deletes the entry.".into(),
                    _ => String::new(),
                },
            });
        }
    }
    out
}

pub fn delete(item: &StartupItem) -> Result<(), String> {
    let (root, hive_name) = hive(item.scope);
    let sub = item
        .location
        .strip_prefix(&format!("{hive_name}\\"))
        .ok_or_else(|| "Unexpected registry location".to_string())?;
    let key = root
        .open_subkey_with_flags(sub, KEY_READ | KEY_WRITE | KEY_WOW64_64KEY)
        .map_err(|e| approved::friendly(e, item.scope))?;
    key.delete_value(&item.name)
        .map_err(|e| approved::friendly(e, item.scope))?;
    // Clean up the StartupApproved record too, so a re-added entry starts fresh.
    let wow64 = item.location.to_lowercase().contains("wow6432node");
    let approved_path = format!(
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\{}",
        if wow64 { "Run32" } else { "Run" }
    );
    if let Ok(k) = root.open_subkey_with_flags(&approved_path, KEY_WRITE | KEY_WOW64_64KEY) {
        let _ = k.delete_value(&item.name);
    }
    Ok(())
}
