//! The `StartupApproved` registry keys are how Task Manager records whether a
//! Run-key entry or startup-folder shortcut is enabled. Mirroring them keeps this
//! app and Task Manager in agreement.
//!
//! Value layout: 12 bytes. Byte 0 is `0x02` (enabled) or `0x03` (disabled); an odd
//! value always means disabled. Bytes 4..12 hold the FILETIME of the disable.

use crate::model::{Scope, Source, StartupItem};
use winreg::enums::*;
use winreg::{RegKey, RegValue};

const APPROVED_BASE: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

fn hive(scope: Scope) -> RegKey {
    match scope {
        Scope::CurrentUser => RegKey::predef(HKEY_CURRENT_USER),
        Scope::AllUsers => RegKey::predef(HKEY_LOCAL_MACHINE),
    }
}

/// Name of the StartupApproved subkey for a given item.
fn approved_subkey(item_source: Source, wow64: bool) -> &'static str {
    match (item_source, wow64) {
        (Source::StartupFolder, _) => "StartupFolder",
        (_, true) => "Run32",
        (_, false) => "Run",
    }
}

/// Read enabled state for `name` under the given approved subkey. Missing = enabled.
pub fn is_enabled(scope: Scope, source: Source, wow64: bool, name: &str) -> bool {
    let path = format!(r"{APPROVED_BASE}\{}", approved_subkey(source, wow64));
    let Ok(key) = hive(scope).open_subkey_with_flags(&path, KEY_READ | KEY_WOW64_64KEY) else {
        return true;
    };
    match key.get_raw_value(name) {
        Ok(v) if !v.bytes.is_empty() => v.bytes[0] % 2 == 0,
        _ => true,
    }
}

pub fn set_enabled(item: &StartupItem, enabled: bool) -> Result<(), String> {
    let wow64 = item.location.to_lowercase().contains("wow6432node");
    let path = format!(r"{APPROVED_BASE}\{}", approved_subkey(item.source, wow64));
    let (key, _) = hive(item.scope)
        .create_subkey_with_flags(&path, KEY_READ | KEY_WRITE | KEY_WOW64_64KEY)
        .map_err(|e| friendly(e, item.scope))?;

    let mut bytes = vec![0u8; 12];
    if enabled {
        bytes[0] = 0x02;
    } else {
        bytes[0] = 0x03;
        bytes[4..12].copy_from_slice(&filetime_now().to_le_bytes());
    }
    key.set_raw_value(&item.name, &RegValue { bytes: bytes.into(), vtype: REG_BINARY })
        .map_err(|e| friendly(e, item.scope))
}

fn filetime_now() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    // FILETIME counts 100 ns intervals since 1601-01-01.
    since.as_nanos() as u64 / 100 + 116_444_736_000_000_000
}

pub fn friendly(e: std::io::Error, scope: Scope) -> String {
    if e.kind() == std::io::ErrorKind::PermissionDenied && scope == Scope::AllUsers {
        "Access denied. Changing all-users entries requires running as administrator.".into()
    } else {
        format!("Registry error: {e}")
    }
}
