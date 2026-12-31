//! A log of everything the app changed, with enough saved state to undo it.

use crate::model::{Scope, Source, StartupItem};
use crate::sources;
use crate::store;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Disabled,
    Enabled,
    Deleted,
    Delayed,
    DelayRemoved,
    /// The watcher switched an entry back off after it re-enabled itself.
    AutoRedisabled,
    ForceStopped,
    ServiceStarted,
    ServiceStopped,
    /// The watcher saw a brand new startup entry.
    NewEntry,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Action::Disabled => "Disabled",
            Action::Enabled => "Enabled",
            Action::Deleted => "Deleted",
            Action::Delayed => "Delayed",
            Action::DelayRemoved => "Delay removed",
            Action::AutoRedisabled => "Re-disabled",
            Action::ForceStopped => "Force stopped",
            Action::ServiceStarted => "Service started",
            Action::ServiceStopped => "Service stopped",
            Action::NewEntry => "New entry",
        }
    }

    pub fn can_undo(self) -> bool {
        matches!(self, Action::Disabled | Action::Enabled | Action::Deleted | Action::Delayed | Action::AutoRedisabled)
    }
}

/// What a delete needs to put things back.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Backup {
    RegValue { vtype: u32, bytes: Vec<u8> },
    File { backup: PathBuf, original: PathBuf },
    /// Path of the delayed-start task created for this entry.
    DelayTask { task_path: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub seq: u64,
    pub time: String,
    pub action: Action,
    pub item: StartupItem,
    pub backup: Option<Backup>,
    pub undone: bool,
    pub note: String,
}

#[derive(Default, Serialize, Deserialize)]
pub struct History {
    pub next_seq: u64,
    pub entries: Vec<Entry>,
}

const MAX_ENTRIES: usize = 500;

impl History {
    pub fn load() -> Self {
        store::load(store::HISTORY_FILE)
    }

    fn save(&self) {
        store::save(store::HISTORY_FILE, self);
    }

    pub fn record(&mut self, action: Action, item: &StartupItem, backup: Option<Backup>, note: impl Into<String>) {
        self.next_seq += 1;
        self.entries.push(Entry {
            seq: self.next_seq,
            time: now_text(),
            action,
            item: item.clone(),
            backup,
            undone: false,
            note: note.into(),
        });
        if self.entries.len() > MAX_ENTRIES {
            let extra = self.entries.len() - MAX_ENTRIES;
            for old in self.entries.drain(..extra) {
                if let Some(Backup::File { backup, .. }) = old.backup {
                    let _ = std::fs::remove_file(backup);
                }
            }
        }
        self.save();
    }

    /// Record something that is not tied to a startup entry (a force stop, an alert).
    pub fn record_note(&mut self, action: Action, name: &str, note: impl Into<String>) {
        let item = StartupItem {
            id: String::new(),
            name: name.to_string(),
            command: String::new(),
            exe_path: None,
            source: Source::RegistryRun,
            scope: Scope::CurrentUser,
            location: String::new(),
            enabled: false,
            can_toggle: false,
            can_delete: false,
            is_windows: false,
            details: String::new(),
            reg_value: None,
            suspicious: false,
        };
        self.record(action, &item, None, note);
    }

    /// Reverse one entry. Returns a short description of what was done.
    pub fn undo(&mut self, seq: u64) -> Result<String, String> {
        let entry = self.entries.iter().find(|e| e.seq == seq).cloned().ok_or("History entry not found")?;
        if entry.undone {
            return Err("Already undone".into());
        }
        let it = &entry.item;
        let msg = match (entry.action, &entry.backup) {
            (Action::Disabled | Action::AutoRedisabled, _) => {
                sources::set_enabled(it, true)?;
                format!("Re-enabled {}", it.name)
            }
            (Action::Enabled, _) => {
                sources::set_enabled(it, false)?;
                format!("Disabled {} again", it.name)
            }
            (Action::Deleted, Some(Backup::RegValue { vtype, bytes })) => {
                sources::registry::restore_value(it, *vtype, bytes)?;
                format!("Restored registry entry {}", it.name)
            }
            (Action::Deleted, Some(Backup::File { backup, original })) => {
                if let Some(dir) = original.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                std::fs::copy(backup, original).map_err(|e| format!("Could not restore {}: {e}", original.display()))?;
                format!("Restored {}", it.name)
            }
            (Action::Delayed, Some(Backup::DelayTask { task_path })) => {
                sources::scheduled_tasks::delete_task(task_path)?;
                sources::set_enabled(it, true)?;
                format!("Removed the delay; {} starts normally again", it.name)
            }
            _ => return Err("This action cannot be undone".into()),
        };
        if let Some(e) = self.entries.iter_mut().find(|e| e.seq == seq) {
            e.undone = true;
        }
        self.save();
        Ok(msg)
    }
}

/// Copy a file into the backups folder before it is deleted.
pub fn backup_file(original: &std::path::Path) -> Result<PathBuf, String> {
    let dir = store::data_dir().join("backups");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create backup folder: {e}"))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let name = original.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
    let dest = dir.join(format!("{stamp}-{name}"));
    std::fs::copy(original, &dest).map_err(|e| format!("Could not back up {}: {e}", original.display()))?;
    Ok(dest)
}

/// Local time as `2026-12-31 23:59:05`.
pub fn now_text() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}
