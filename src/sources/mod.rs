pub mod approved;
pub mod registry;
pub mod scheduled_tasks;
pub mod services;
pub mod startup_folder;

use crate::model::StartupItem;

/// Result of a full scan: items plus any non-fatal warnings.
pub struct Scan {
    pub items: Vec<StartupItem>,
    pub warnings: Vec<String>,
}

pub fn scan_all() -> Scan {
    let mut items = Vec::new();
    let mut warnings = Vec::new();

    items.extend(registry::scan());
    items.extend(startup_folder::scan());
    match scheduled_tasks::scan() {
        Ok(v) => items.extend(v),
        Err(e) => warnings.push(format!("Scheduled tasks: {e}")),
    }
    match services::scan() {
        Ok(v) => items.extend(v),
        Err(e) => warnings.push(format!("Services: {e}")),
    }

    items.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Scan { items, warnings }
}

/// Enable or disable one item. Returns a human-readable error on failure.
pub fn set_enabled(item: &StartupItem, enabled: bool) -> Result<(), String> {
    use crate::model::Source::*;
    match item.source {
        RegistryRun | StartupFolder => approved::set_enabled(item, enabled),
        RegistryRunOnce => Err("RunOnce entries run a single time and cannot be disabled; delete the entry instead.".into()),
        ScheduledTask => scheduled_tasks::set_enabled(&item.location, enabled),
        Service => services::set_enabled(&item.location, enabled),
    }
}

/// Permanently remove an item (registry value or startup-folder file).
pub fn delete(item: &StartupItem) -> Result<(), String> {
    use crate::model::Source::*;
    match item.source {
        RegistryRun | RegistryRunOnce => registry::delete(item),
        StartupFolder => startup_folder::delete(item),
        _ => Err("Only registry entries and startup-folder shortcuts can be deleted here.".into()),
    }
}
