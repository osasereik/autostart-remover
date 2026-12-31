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
                reg_value: None,
                suspicious: false,
                details: match spec.source {
                    Source::RegistryRunOnce => "Runs once at next logon, then Windows deletes the entry.".into(),
                    _ => String::new(),
                },
            });
        }
    }
    out
}

/// Open the registry key an item lives in (`item.location` is `HKCU\...` or `HKLM\...`).
fn open_item_key(item: &StartupItem, flags: u32) -> Result<RegKey, String> {
    let (root, sub) = if let Some(sub) = item.location.strip_prefix("HKCU\\") {
        (RegKey::predef(HKEY_CURRENT_USER), sub)
    } else if let Some(sub) = item.location.strip_prefix("HKLM\\") {
        (RegKey::predef(HKEY_LOCAL_MACHINE), sub)
    } else {
        return Err("Unexpected registry location".into());
    };
    root.open_subkey_with_flags(sub, flags | KEY_WOW64_64KEY)
        .map_err(|e| approved::friendly(e, item.scope))
}

fn value_name(item: &StartupItem) -> &str {
    item.reg_value.as_deref().unwrap_or(&item.name)
}

/// Raw type and bytes of the item's registry value, saved before a delete so it can
/// be restored exactly.
pub fn read_raw(item: &StartupItem) -> Result<(u32, Vec<u8>), String> {
    let key = open_item_key(item, KEY_READ)?;
    let v = key.get_raw_value(value_name(item)).map_err(|e| format!("Registry error: {e}"))?;
    Ok((v.vtype as u32, v.bytes.to_vec()))
}

/// Put a deleted value back.
pub fn restore_value(item: &StartupItem, vtype: u32, bytes: &[u8]) -> Result<(), String> {
    let key = open_item_key(item, KEY_READ | KEY_WRITE)?;
    let vtype = match vtype {
        1 => REG_SZ,
        2 => REG_EXPAND_SZ,
        3 => REG_BINARY,
        4 => REG_DWORD,
        7 => REG_MULTI_SZ,
        11 => REG_QWORD,
        _ => REG_SZ,
    };
    key.set_raw_value(value_name(item), &RegValue { bytes: bytes.to_vec().into(), vtype })
        .map_err(|e| approved::friendly(e, item.scope))
}

pub fn delete(item: &StartupItem) -> Result<(), String> {
    let key = open_item_key(item, KEY_READ | KEY_WRITE)?;
    key.delete_value(value_name(item))
        .map_err(|e| approved::friendly(e, item.scope))?;
    if item.source == Source::RegistryRun {
        // Clean up the StartupApproved record too, so a re-added entry starts fresh.
        let root = match item.scope {
            Scope::CurrentUser => RegKey::predef(HKEY_CURRENT_USER),
            Scope::AllUsers => RegKey::predef(HKEY_LOCAL_MACHINE),
        };
        let wow64 = item.location.to_lowercase().contains("wow6432node");
        let approved_path = format!(
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\{}",
            if wow64 { "Run32" } else { "Run" }
        );
        if let Ok(k) = root.open_subkey_with_flags(&approved_path, KEY_WRITE | KEY_WOW64_64KEY) {
            let _ = k.delete_value(&item.name);
        }
    }
    Ok(())
}
