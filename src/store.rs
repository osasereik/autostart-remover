//! Everything the app remembers between runs lives as small JSON files in
//! `%APPDATA%\AutostartManager`.

use crate::model::{Source, StartupItem};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::PathBuf;

pub fn data_dir() -> PathBuf {
    // AUTOSTART_DATA_DIR redirects everything, so a test run cannot touch real data.
    let dir = match std::env::var_os("AUTOSTART_DATA_DIR") {
        Some(custom) => PathBuf::from(custom),
        None => std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("AutostartManager"),
    };
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn load<T: DeserializeOwned + Default>(file: &str) -> T {
    std::fs::read_to_string(data_dir().join(file))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save<T: Serialize>(file: &str, value: &T) {
    if let Ok(json) = serde_json::to_string_pretty(value) {
        let path = data_dir().join(file);
        // Write to a temp file first so a crash mid-write never leaves a half file.
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StartMode {
    Off,
    /// Run key for the current user.
    Normal,
    /// Scheduled task with highest privileges, so the watcher can re-disable
    /// all-users entries and services too.
    Elevated,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub show_windows: bool,
    pub show_windows_procs: bool,
    pub attention_only: bool,
    pub startup_sort: (String, bool),
    pub app_sort: (String, bool),
    pub source_filter: Option<Source>,

    /// Closing the window keeps the app (and its watcher) alive in the tray.
    pub close_to_tray: bool,
    pub start_mode: StartMode,

    pub watch_enabled: bool,
    pub watch_interval_secs: u64,
    pub notify_new: bool,
    pub auto_redisable: bool,
    pub toasts: bool,

    pub mem_alert: bool,
    pub mem_alert_percent: u32,
    pub app_alert: bool,
    pub app_alert_mb: u32,

    pub delay_minutes: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            show_windows: false,
            show_windows_procs: false,
            attention_only: false,
            startup_sort: ("Name".into(), true),
            app_sort: ("Memory".into(), false),
            source_filter: None,
            close_to_tray: true,
            start_mode: StartMode::Off,
            watch_enabled: true,
            watch_interval_secs: 120,
            notify_new: true,
            auto_redisable: true,
            toasts: true,
            mem_alert: true,
            mem_alert_percent: 90,
            app_alert: false,
            app_alert_mb: 2048,
            delay_minutes: 2,
        }
    }
}

pub const SETTINGS_FILE: &str = "settings.json";
pub const BLOCKLIST_FILE: &str = "blocklist.json";
pub const KNOWN_FILE: &str = "known.json";
pub const HISTORY_FILE: &str = "history.json";

/// Startup entries the watcher has already seen. Anything outside this set is new.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Known {
    /// False until the first scan has recorded a baseline; nothing is reported as
    /// "new" before that.
    pub initialized: bool,
    pub keys: BTreeSet<String>,
}

/// Stable identity for the watcher. Scheduled-task names often embed a version
/// number or GUID that changes on every update (`GoogleUpdaterTaskSystem160.0.1{...}`),
/// so those are reduced to their letters; everything else uses the item id.
pub fn watch_key(item: &StartupItem) -> String {
    if item.source == Source::ScheduledTask {
        let mut out = String::from("task|");
        let mut in_guid = false;
        for c in item.location.chars() {
            match c {
                '{' => in_guid = true,
                '}' => in_guid = false,
                _ if in_guid => {}
                c if c.is_alphabetic() || c == '\\' => out.extend(c.to_lowercase()),
                _ => {}
            }
        }
        out
    } else {
        item.id.to_lowercase()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Scope;

    fn task(path: &str) -> StartupItem {
        StartupItem {
            id: format!("task|{path}"),
            name: path.rsplit('\\').next().unwrap().into(),
            command: String::new(),
            exe_path: None,
            source: Source::ScheduledTask,
            scope: Scope::AllUsers,
            location: path.into(),
            enabled: true,
            can_toggle: true,
            can_delete: false,
            is_windows: false,
            details: String::new(),
            reg_value: None,
            suspicious: false,
        }
    }

    #[test]
    fn task_keys_ignore_versions_and_guids() {
        let a = watch_key(&task(r"\GoogleUpdaterTaskSystem160.0.8193.0{AAAA-1111}"));
        let b = watch_key(&task(r"\GoogleUpdaterTaskSystem161.2.1.5{BBBB-2222}"));
        assert_eq!(a, b);
        assert_ne!(a, watch_key(&task(r"\BraveSoftwareUpdateTaskMachineCore")));
    }

    #[test]
    fn settings_tolerate_missing_fields() {
        let s: Settings = serde_json::from_str(r#"{"mem_alert_percent": 75}"#).unwrap();
        assert_eq!(s.mem_alert_percent, 75);
        assert!(s.watch_enabled);
    }
}
