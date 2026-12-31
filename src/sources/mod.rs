pub mod approved;
pub mod extra;
pub mod registry;
pub mod scheduled_tasks;
pub mod services;
pub mod startup_folder;
pub mod store_apps;
pub mod wmi;

use crate::history::Backup;
use crate::model::StartupItem;

/// Result of a full scan: items plus any non-fatal warnings.
pub struct Scan {
    pub items: Vec<StartupItem>,
    pub warnings: Vec<String>,
}

pub fn scan_all() -> Scan {
    let mut items = Vec::new();
    let mut warnings = Vec::new();

    let debug = std::env::var_os("AUTOSTART_DEBUG").is_some();
    let mut timed = |label: &str, f: &mut dyn FnMut() -> Result<Vec<StartupItem>, String>| {
        let t = std::time::Instant::now();
        match f() {
            Ok(v) => items.extend(v),
            Err(e) => warnings.push(format!("{label}: {e}")),
        }
        if debug {
            eprintln!("{label}: {:?}", t.elapsed());
        }
    };
    timed("Registry", &mut || Ok(registry::scan()));
    timed("Startup folders", &mut || Ok(startup_folder::scan()));
    timed("Scheduled tasks", &mut scheduled_tasks::scan);
    timed("Services and drivers", &mut services::scan);
    timed("Store apps", &mut || Ok(store_apps::scan()));
    timed("Policy, Active Setup, hooks", &mut || Ok(extra::scan()));
    timed("WMI subscriptions", &mut wmi::scan);

    items.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Scan { items, warnings }
}

/// Enable or disable one item. Returns a human-readable error on failure.
pub fn set_enabled(item: &StartupItem, enabled: bool) -> Result<(), String> {
    use crate::model::Source::*;
    if !item.can_toggle {
        return Err("This kind of entry cannot be switched on or off here.".into());
    }
    match item.source {
        RegistryRun | StartupFolder => approved::set_enabled(item, enabled),
        RegistryRunOnce => Err("RunOnce entries run a single time and cannot be disabled; delete the entry instead.".into()),
        ScheduledTask => scheduled_tasks::set_enabled(&item.location, enabled),
        StoreApp => store_apps::set_enabled(&item.location, enabled),
        Service => services::set_enabled(&item.location, enabled),
        ActiveSetup => extra::set_active_setup_enabled(item, enabled),
        PolicyRun | SystemHook | Wmi | Driver => Err("This kind of entry cannot be switched on or off here.".into()),
    }
}

/// Save whatever is needed to undo a delete. Called before [`delete`].
pub fn backup_for_delete(item: &StartupItem) -> Result<Option<Backup>, String> {
    use crate::model::Source::*;
    match item.source {
        RegistryRun | RegistryRunOnce | PolicyRun | SystemHook => {
            let (vtype, bytes) = registry::read_raw(item)?;
            Ok(Some(Backup::RegValue { vtype, bytes }))
        }
        StartupFolder => {
            let original = std::path::Path::new(&item.location).join(&item.name);
            let backup = crate::history::backup_file(&original)?;
            Ok(Some(Backup::File { backup, original }))
        }
        _ => Ok(None),
    }
}

/// Permanently remove an item.
pub fn delete(item: &StartupItem) -> Result<(), String> {
    use crate::model::Source::*;
    if !item.can_delete {
        return Err("This entry cannot be deleted here.".into());
    }
    match item.source {
        RegistryRun | RegistryRunOnce | PolicyRun | SystemHook => registry::delete(item),
        StartupFolder => startup_folder::delete(item),
        ScheduledTask if scheduled_tasks::is_managed(&item.location) => scheduled_tasks::delete_task(&item.location),
        _ => Err("This entry cannot be deleted here.".into()),
    }
}
