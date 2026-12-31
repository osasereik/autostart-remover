//! The scanner thread. It does every startup scan (on request and on a timer) and,
//! when the watcher is on, reports entries that were not there before and switches
//! back off any entry the user disabled that has turned itself on again.

use crate::model::{Source, StartupItem};
use crate::sources::{self, scheduled_tasks, Scan};
use crate::store::{self, watch_key, Known, Settings};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// State shared between the UI and the scanner thread.
pub struct Shared {
    pub settings: Settings,
    /// Watch keys of entries the user switched off and wants kept off.
    pub blocklist: BTreeSet<String>,
    pub known: Known,
}

impl Shared {
    pub fn load() -> Self {
        Self {
            settings: store::load(store::SETTINGS_FILE),
            blocklist: store::load(store::BLOCKLIST_FILE),
            known: store::load(store::KNOWN_FILE),
        }
    }

    pub fn block(&mut self, item: &StartupItem) {
        // Never fight Windows itself: only third-party entries are kept off.
        if !item.is_windows && self.blocklist.insert(watch_key(item)) {
            store::save(store::BLOCKLIST_FILE, &self.blocklist);
        }
    }

    pub fn unblock(&mut self, item: &StartupItem) {
        if self.blocklist.remove(&watch_key(item)) {
            store::save(store::BLOCKLIST_FILE, &self.blocklist);
        }
    }
}

pub struct Outcome {
    pub scan: Scan,
    /// Entries that appeared since the last scan.
    pub new_items: Vec<StartupItem>,
    /// Entries that had re-enabled themselves, with the result of switching them off.
    pub redisabled: Vec<(StartupItem, Result<(), String>)>,
}

/// Entries the app created for itself must not be reported as intruders.
fn is_own(item: &StartupItem) -> bool {
    (item.source == Source::ScheduledTask && scheduled_tasks::is_managed(&item.location))
        || (item.source == Source::RegistryRun && item.name == crate::installer::RUN_VALUE)
}

/// Decide what is new and what needs switching back off. Pure, so it can be tested:
/// returns indices into `items` as `(new, redisable)` and updates `known`.
pub fn evaluate(
    known: &mut Known,
    blocklist: &BTreeSet<String>,
    items: &[StartupItem],
    notify_new: bool,
    auto_redisable: bool,
) -> (Vec<usize>, Vec<usize>) {
    let mut new = Vec::new();
    let mut redisable = Vec::new();
    let first_run = !known.initialized;
    for (i, it) in items.iter().enumerate() {
        let key = watch_key(it);
        let fresh = known.keys.insert(key.clone());
        // Windows components and drivers come and go with updates; reporting them
        // would be noise. The very first scan only records a baseline.
        if fresh && !first_run && notify_new && !it.is_windows && it.source != Source::Driver && !is_own(it) {
            new.push(i);
        }
        if auto_redisable && it.enabled && it.can_toggle && !it.is_windows && blocklist.contains(&key) {
            redisable.push(i);
        }
    }
    known.initialized = true;
    (new, redisable)
}

pub struct Scanner {
    tx: Sender<()>,
    pub rx: Receiver<Outcome>,
    pub busy: Arc<AtomicBool>,
}

impl Scanner {
    pub fn spawn(shared: Arc<Mutex<Shared>>, wake: impl Fn() + Send + 'static) -> Self {
        let (tx, cmd_rx) = channel::<()>();
        let (out_tx, rx) = channel();
        let busy = Arc::new(AtomicBool::new(true));
        let busy2 = busy.clone();
        std::thread::spawn(move || {
            // Entries we failed to re-disable, so the same error is not repeated
            // on every pass.
            let mut failed: BTreeSet<String> = BTreeSet::new();
            loop {
                busy2.store(true, Ordering::Relaxed);
                let mut scan = sources::scan_all();

                let (new_idx, redisable_idx) = {
                    let mut sh = shared.lock().unwrap();
                    let watch = sh.settings.watch_enabled;
                    let (notify, auto) = (watch && sh.settings.notify_new, watch && sh.settings.auto_redisable);
                    let before = sh.known.keys.len();
                    let was_init = sh.known.initialized;
                    let blocklist = sh.blocklist.clone();
                    let r = evaluate(&mut sh.known, &blocklist, &scan.items, notify, auto);
                    if sh.known.keys.len() != before || !was_init {
                        store::save(store::KNOWN_FILE, &sh.known);
                    }
                    r
                };

                let mut redisabled = Vec::new();
                for i in redisable_idx {
                    let key = watch_key(&scan.items[i]);
                    let result = sources::set_enabled(&scan.items[i], false);
                    match &result {
                        Ok(()) => {
                            failed.remove(&key);
                            let snapshot = scan.items[i].clone();
                            scan.items[i].enabled = false;
                            redisabled.push((snapshot, result));
                        }
                        Err(_) => {
                            if failed.insert(key) {
                                redisabled.push((scan.items[i].clone(), result));
                            }
                        }
                    }
                }
                let new_items = new_idx.into_iter().map(|i| scan.items[i].clone()).collect();

                busy2.store(false, Ordering::Relaxed);
                if out_tx.send(Outcome { scan, new_items, redisabled }).is_err() {
                    break;
                }
                wake();

                // Sleep until the next timed pass, or until someone asks for a scan.
                let (watch, secs) = {
                    let sh = shared.lock().unwrap();
                    (sh.settings.watch_enabled, sh.settings.watch_interval_secs.clamp(30, 3600))
                };
                let got = if watch {
                    cmd_rx.recv_timeout(Duration::from_secs(secs))
                } else {
                    cmd_rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
                };
                match got {
                    Ok(()) | Err(RecvTimeoutError::Timeout) => {
                        // Collapse a burst of requests into one scan.
                        while cmd_rx.try_recv().is_ok() {}
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        });
        Self { tx, rx, busy }
    }

    pub fn scan_now(&self) {
        self.busy.store(true, Ordering::Relaxed);
        let _ = self.tx.send(());
    }

    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Scope;

    fn run_item(name: &str, enabled: bool, is_windows: bool) -> StartupItem {
        StartupItem {
            id: format!("reg|HKCU\\Run|{name}"),
            name: name.into(),
            command: String::new(),
            exe_path: None,
            source: Source::RegistryRun,
            scope: Scope::CurrentUser,
            location: "HKCU\\Run".into(),
            enabled,
            can_toggle: true,
            can_delete: true,
            is_windows,
            details: String::new(),
            reg_value: None,
            suspicious: false,
        }
    }

    #[test]
    fn first_scan_is_a_silent_baseline() {
        let mut known = Known::default();
        let items = vec![run_item("A", true, false), run_item("B", true, false)];
        let (new, _) = evaluate(&mut known, &BTreeSet::new(), &items, true, true);
        assert!(new.is_empty());
        assert!(known.initialized);
        assert_eq!(known.keys.len(), 2);
    }

    #[test]
    fn later_additions_are_reported_once() {
        let mut known = Known::default();
        let mut items = vec![run_item("A", true, false)];
        evaluate(&mut known, &BTreeSet::new(), &items, true, true);
        items.push(run_item("Sneaky", true, false));
        items.push(run_item("WindowsThing", true, true));
        let (new, _) = evaluate(&mut known, &BTreeSet::new(), &items, true, true);
        assert_eq!(new, vec![1], "only the third-party newcomer is reported");
        let (again, _) = evaluate(&mut known, &BTreeSet::new(), &items, true, true);
        assert!(again.is_empty());
    }

    #[test]
    fn blocked_entries_that_come_back_are_redisabled() {
        let mut known = Known::default();
        let a = run_item("A", true, false);
        let off = run_item("AlreadyOff", false, false);
        let win = run_item("Win", true, true);
        let mut block = BTreeSet::new();
        for it in [&a, &off, &win] {
            block.insert(watch_key(it));
        }
        let items = vec![a, off, win, run_item("NotBlocked", true, false)];
        let (_, redisable) = evaluate(&mut known, &block, &items, true, true);
        assert_eq!(redisable, vec![0], "enabled + blocked + third-party only");
        let (_, none) = evaluate(&mut known, &block, &items, true, false);
        assert!(none.is_empty(), "nothing when auto re-disable is off");
    }
}
