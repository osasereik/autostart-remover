//! Startup tasks declared by packaged (Microsoft Store / MSIX) apps such as Spotify,
//! WhatsApp or Telegram. Windows records their state under the per-user
//! `AppModel\SystemAppData` key; Task Manager reads and writes the same values.
//!
//! `State`: 0 disabled (default), 1 disabled by user, 2 enabled,
//! 3 disabled by policy, 4 enabled by policy.

use crate::model::{Scope, Source, StartupItem};
use std::path::{Path, PathBuf};
use winreg::enums::*;
use winreg::RegKey;

const SYSTEM_APP_DATA: &str =
    r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData";
const REPOSITORY: &str =
    r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";

struct Package {
    display_name: String,
    root: PathBuf,
}

/// Map package family name -> installed package info.
fn packages() -> Vec<(String, Package)> {
    let mut out = Vec::new();
    let Ok(repo) = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(REPOSITORY, KEY_READ) else {
        return out;
    };
    for full_name in repo.enum_keys().flatten() {
        let Ok(k) = repo.open_subkey_with_flags(&full_name, KEY_READ) else { continue };
        let root: String = k.get_value("PackageRootFolder").unwrap_or_default();
        let display: String = k.get_value("DisplayName").unwrap_or_default();
        let Some(family) = family_name(&full_name) else { continue };
        let display_name = if display.is_empty() || display.starts_with("ms-resource:") {
            friendly_from_family(&family)
        } else {
            display
        };
        out.push((family, Package { display_name, root: PathBuf::from(root) }));
    }
    out
}

/// `Name_1.2.3.0_x64__publisher` -> `Name_publisher`
fn family_name(full: &str) -> Option<String> {
    let name = full.split('_').next()?;
    let publisher = full.rsplit("__").next()?;
    if publisher == full {
        return None;
    }
    Some(format!("{name}_{publisher}"))
}

fn friendly_from_family(family: &str) -> String {
    let name = family.split('_').next().unwrap_or(family);
    name.rsplit('.').next().unwrap_or(name).to_string()
}

/// Pull the first `Executable="..."` out of the package manifest.
fn manifest_exe(root: &Path) -> Option<PathBuf> {
    let xml = std::fs::read_to_string(root.join("AppxManifest.xml")).ok()?;
    let idx = xml.find("Executable=\"")?;
    let rest = &xml[idx + "Executable=\"".len()..];
    let end = rest.find('"')?;
    let exe = &rest[..end];
    if exe.is_empty() {
        return None;
    }
    Some(root.join(exe.replace('/', "\\")))
}

pub fn scan() -> Vec<StartupItem> {
    let mut out = Vec::new();
    let Ok(base) = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(SYSTEM_APP_DATA, KEY_READ) else {
        return out;
    };
    let pkgs = packages();
    for family in base.enum_keys().flatten() {
        let Ok(pkg_key) = base.open_subkey_with_flags(&family, KEY_READ) else { continue };
        for task_id in pkg_key.enum_keys().flatten() {
            let Ok(task_key) = pkg_key.open_subkey_with_flags(&task_id, KEY_READ) else { continue };
            let Ok(state) = task_key.get_value::<u32, _>("State") else { continue };
            let pkg = pkgs.iter().find(|(f, _)| f.eq_ignore_ascii_case(&family)).map(|(_, p)| p);
            let name = pkg.map(|p| p.display_name.clone()).unwrap_or_else(|| friendly_from_family(&family));
            let exe_path = pkg.and_then(|p| manifest_exe(&p.root));
            let (enabled, state_label, can_toggle) = match state {
                2 => (true, "Enabled", true),
                4 => (true, "Enabled by policy", false),
                3 => (false, "Disabled by policy", false),
                1 => (false, "Disabled by user", true),
                _ => (false, "Disabled (app default)", true),
            };
            let is_windows = family.to_lowercase().starts_with("microsoft.windows")
                || family.to_lowercase().starts_with("microsoftwindows.");
            out.push(StartupItem {
                id: format!("store|{family}|{task_id}"),
                name: name.clone(),
                command: exe_path.as_ref().map(|p| format!("\"{}\"", p.display())).unwrap_or_default(),
                exe_path,
                source: Source::StoreApp,
                scope: Scope::CurrentUser,
                location: format!(r"{family}\{task_id}"),
                enabled,
                can_toggle,
                can_delete: false,
                is_windows,
                reg_value: None,
                suspicious: false,
                details: format!("{state_label} · Package: {family} · Task: {task_id}"),
            });
        }
    }
    out
}

pub fn set_enabled(location: &str, enabled: bool) -> Result<(), String> {
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(format!(r"{SYSTEM_APP_DATA}\{location}"), KEY_READ | KEY_WRITE)
        .map_err(|e| format!("Registry error: {e}"))?;
    let state: u32 = if enabled { 2 } else { 1 };
    key.set_value("State", &state).map_err(|e| format!("Registry error: {e}"))?;
    if enabled {
        // Task Manager sets this when the user enables a task that the app had
        // left off; it tells the app the user made the choice.
        let _ = key.set_value("UserEnabledStartupOnce", &1u32);
    }
    Ok(())
}
