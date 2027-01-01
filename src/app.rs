//! Application state, background polling, and every action that changes the system.
//! The per-tab drawing code lives in `ui/`.

use crate::elevation;
use crate::fileinfo::{self, FileInfo};
use crate::history::{Action, Backup, History};
use crate::installer;
use crate::instance;
use crate::model::{sanitize_name, split_command, Source, StartupItem};
use crate::notify;
use crate::processes::{self, AppGroup, Snapshot};
use crate::sources::{self, scheduled_tasks, services};
use crate::store::{self, watch_key, Settings, StartMode};
use crate::tray::{Tray, TrayCmd};
use crate::ui::{self, Sort};
use crate::watcher::{Outcome, Scanner, Shared};
use eframe::egui::{self, Align, Layout, RichText};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Startup,
    Running,
    Activity,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StartupCol {
    On,
    Name,
    Publisher,
    Source,
    Scope,
    Command,
}

impl StartupCol {
    const ALL: [(StartupCol, &'static str); 6] = [
        (StartupCol::On, "On"),
        (StartupCol::Name, "Name"),
        (StartupCol::Publisher, "Publisher"),
        (StartupCol::Source, "Source"),
        (StartupCol::Scope, "Scope"),
        (StartupCol::Command, "Command"),
    ];
    pub fn name(self) -> &'static str {
        Self::ALL.iter().find(|(c, _)| *c == self).map(|(_, n)| *n).unwrap_or("Name")
    }
    fn from_name(s: &str) -> Self {
        Self::ALL.iter().find(|(_, n)| *n == s).map(|(c, _)| *c).unwrap_or(StartupCol::Name)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AppCol {
    App,
    Publisher,
    Processes,
    Memory,
    Cpu,
    Path,
}

impl AppCol {
    const ALL: [(AppCol, &'static str); 6] = [
        (AppCol::App, "App"),
        (AppCol::Publisher, "Publisher"),
        (AppCol::Processes, "Processes"),
        (AppCol::Memory, "Memory"),
        (AppCol::Cpu, "CPU"),
        (AppCol::Path, "Path"),
    ];
    pub fn name(self) -> &'static str {
        Self::ALL.iter().find(|(c, _)| *c == self).map(|(_, n)| *n).unwrap_or("Memory")
    }
    fn from_name(s: &str) -> Self {
        Self::ALL.iter().find(|(_, n)| *n == s).map(|(c, _)| *c).unwrap_or(AppCol::Memory)
    }
}

/// Steps of starting hidden in the tray. The UI framework always shows its window
/// after the first frame, so the window is cloaked, hidden once it has been shown,
/// and then uncloaked.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StartHide {
    No,
    WaitShown,
    WaitHidden,
}

pub enum Pending {
    Delete(Vec<String>),
    ForceStop(String),
    ForceStopDisable(String),
    KillPid(u32, String),
    Uninstall,
    ClearHistory,
}

pub struct Status {
    pub text: String,
    pub error: bool,
    pub at: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AlertKind {
    Info,
    Warning,
    Error,
}

pub struct Alert {
    pub time: String,
    pub kind: AlertKind,
    pub title: String,
    pub text: String,
}

/// What we know about a file on disk, plus its icon uploaded as a texture.
pub struct FileEntry {
    pub info: Option<FileInfo>,
    pub texture: Option<egui::TextureHandle>,
}

/// How long memory readings are kept for the charts.
pub const HISTORY_SECS: f32 = 300.0;

pub struct App {
    pub tab: Tab,
    pub elevated: bool,
    pub shared: Arc<Mutex<Shared>>,
    pub settings: Settings,
    saved_settings: Settings,
    pub history: History,
    pub alerts: Vec<Alert>,
    pub unread_alerts: usize,

    // Startup tab
    pub items: Vec<StartupItem>,
    pub scanner: Scanner,
    pub warnings: Vec<String>,
    pub search: String,
    /// Selected item ids, in the order they were picked.
    pub selection: Vec<String>,
    pub anchor: Option<String>,
    pub startup_sort: Sort<StartupCol>,

    pub files: HashMap<PathBuf, FileEntry>,
    file_worker: fileinfo::Worker,

    // Running apps tab
    pub snap: Snapshot,
    snap_rx: Receiver<Snapshot>,
    monitor_interval_ms: Arc<AtomicU64>,
    pub proc_search: String,
    pub selected_app: Option<String>,
    pub app_sort: Sort<AppCol>,
    /// Processes this session froze, so the UI can offer "Resume".
    pub suspended: HashSet<u32>,
    pub services_by_pid: HashMap<u32, Vec<services::RunningService>>,
    services_at: Option<Instant>,
    pub sys_hist: VecDeque<(Instant, f64)>,
    pub app_hist: HashMap<String, VecDeque<(Instant, u64)>>,
    alert_cooldown: HashMap<String, Instant>,

    pub status: Option<Status>,
    pub confirm: Option<Pending>,
    tray: Option<Tray>,
    ctx: egui::Context,
    quitting: bool,
    window_hidden: bool,
    start_hide: StartHide,
    tray_notice_shown: bool,
    /// Test hook (AUTOSTART_DEBUG_SELECT): select the first entry and app whose
    /// name contains this text, so the details panels can be checked unattended.
    debug_select: Option<String>,
    /// Kept so the single-instance mutex lives as long as the app.
    _instance: Option<instance::Guard>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, start_hidden: bool, guard: Option<instance::Guard>) -> Self {
        let ctx = cc.egui_ctx.clone();
        ctx.set_theme(egui::Theme::Dark);
        ctx.all_styles_mut(|s| s.spacing.item_spacing = egui::vec2(8.0, 6.0));

        let shared = Arc::new(Mutex::new(Shared::load()));
        let mut settings = shared.lock().unwrap().settings.clone();
        // Trust what is really configured over what the settings file remembers.
        settings.start_mode = installer::current_start_mode();
        shared.lock().unwrap().settings = settings.clone();

        let wake = ctx.clone();
        let scanner = Scanner::spawn(shared.clone(), move || wake.request_repaint());
        let wake = ctx.clone();
        let file_worker = fileinfo::Worker::spawn(move || wake.request_repaint());
        let monitor_interval_ms = Arc::new(AtomicU64::new(2000));
        let snap_rx = spawn_monitor(ctx.clone(), monitor_interval_ms.clone());

        let wake = ctx.clone();
        let tray = Tray::create(move |cmd| {
            if cmd == TrayCmd::Open {
                instance::show_own_window();
            }
            wake.request_repaint();
        });

        // A second launch of the app asks this one to come forward.
        let wake = ctx.clone();
        instance::listen(instance::SHOW_EVENT, move || {
            instance::show_own_window();
            wake.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            wake.send_viewport_cmd(egui::ViewportCommand::Focus);
            wake.request_repaint();
        });
        // The uninstaller asks a running copy to exit so its files can be removed.
        instance::listen(instance::QUIT_EVENT, || std::process::exit(0));

        let start_hide = if start_hidden && tray.is_some() {
            instance::set_cloaked(true);
            StartHide::WaitShown
        } else {
            StartHide::No
        };

        let args: Vec<String> = std::env::args().collect();
        let tab = match args.iter().position(|a| a == "--tab").and_then(|i| args.get(i + 1)).map(String::as_str) {
            Some("running") => Tab::Running,
            Some("activity") => Tab::Activity,
            Some("settings") => Tab::Settings,
            _ => Tab::Startup,
        };

        Self {
            tab,
            elevated: elevation::is_elevated(),
            startup_sort: Sort { col: StartupCol::from_name(&settings.startup_sort.0), asc: settings.startup_sort.1 },
            app_sort: Sort { col: AppCol::from_name(&settings.app_sort.0), asc: settings.app_sort.1 },
            saved_settings: settings.clone(),
            settings,
            shared,
            history: History::load(),
            alerts: Vec::new(),
            unread_alerts: 0,
            items: Vec::new(),
            scanner,
            warnings: Vec::new(),
            search: String::new(),
            selection: Vec::new(),
            anchor: None,
            files: HashMap::new(),
            file_worker,
            snap: Snapshot::default(),
            snap_rx,
            monitor_interval_ms,
            proc_search: String::new(),
            selected_app: None,
            suspended: HashSet::new(),
            services_by_pid: HashMap::new(),
            services_at: None,
            sys_hist: VecDeque::new(),
            app_hist: HashMap::new(),
            alert_cooldown: HashMap::new(),
            status: None,
            confirm: None,
            tray,
            ctx,
            quitting: false,
            window_hidden: start_hidden,
            start_hide,
            tray_notice_shown: false,
            debug_select: std::env::var("AUTOSTART_DEBUG_SELECT").ok().map(|s| s.to_lowercase()),
            _instance: guard,
        }
    }

    // ----- small accessors ----------------------------------------------------

    pub fn set_status(&mut self, text: impl Into<String>, error: bool) {
        self.status = Some(Status { text: text.into(), error, at: Instant::now() });
    }

    pub fn item(&self, id: &str) -> Option<&StartupItem> {
        self.items.iter().find(|i| i.id == id)
    }

    pub fn group(&self, key: &str) -> Option<&AppGroup> {
        self.snap.groups.iter().find(|g| g.key == key)
    }

    pub fn file(&self, path: Option<&PathBuf>) -> Option<&FileEntry> {
        self.files.get(path?)
    }

    pub fn file_info(&self, path: Option<&PathBuf>) -> Option<&FileInfo> {
        self.file(path)?.info.as_ref()
    }

    pub fn is_blocked(&self, item: &StartupItem) -> bool {
        self.shared.lock().unwrap().blocklist.contains(&watch_key(item))
    }

    pub fn blocklist_len(&self) -> usize {
        self.shared.lock().unwrap().blocklist.len()
    }

    pub fn clear_blocklist(&mut self) {
        let mut sh = self.shared.lock().unwrap();
        sh.blocklist.clear();
        store::save(store::BLOCKLIST_FILE, &sh.blocklist);
    }

    /// An entry worth a second look: an odd location, a bad signature or a target
    /// that no longer exists.
    pub fn needs_attention(&self, it: &StartupItem) -> bool {
        it.suspicious
            || self
                .file_info(it.exe_path.as_ref())
                .map(|f| f.signature.needs_attention())
                .unwrap_or(false)
    }

    pub fn request_scan(&mut self) {
        self.scanner.scan_now();
    }

    fn alert(&mut self, kind: AlertKind, title: impl Into<String>, text: impl Into<String>) {
        let (title, text) = (title.into(), text.into());
        if self.settings.toasts {
            notify::toast(&title, &text);
        }
        self.alerts.push(Alert { time: crate::history::now_text(), kind, title, text });
        if self.alerts.len() > 200 {
            self.alerts.remove(0);
        }
        if self.tab != Tab::Activity || self.window_hidden {
            self.unread_alerts += 1;
        }
    }

    // ----- background polling -------------------------------------------------

    fn poll(&mut self, ctx: &egui::Context) {
        // The window can be brought back from outside (a second launch, the tray),
        // so ask Windows rather than trusting our own bookkeeping.
        if let Some(visible) = instance::window_visible() {
            self.window_hidden = !visible;
        }
        while let Ok(outcome) = self.scanner.rx.try_recv() {
            self.apply_outcome(outcome);
        }
        let mut got_snapshot = false;
        while let Ok(snap) = self.snap_rx.try_recv() {
            self.snap = snap;
            got_snapshot = true;
        }
        if got_snapshot {
            self.on_snapshot();
        }
        while let Ok((path, info)) = self.file_worker.rx.try_recv() {
            let texture = info.icon.as_ref().map(|icon| {
                let image = egui::ColorImage::from_rgba_unmultiplied([icon.width, icon.height], &icon.rgba);
                ctx.load_texture(path.to_string_lossy(), image, egui::TextureOptions::LINEAR)
            });
            self.files.insert(path, FileEntry { info: Some(info), texture });
        }

        if let Some(needle) = self.debug_select.clone() {
            if self.selection.is_empty() {
                self.selection =
                    self.items.iter().filter(|i| i.name.to_lowercase().contains(&needle)).map(|i| i.id.clone()).collect();
            }
            if self.selected_app.is_none() {
                self.selected_app = self.snap.groups.iter().find(|g| g.name.to_lowercase().contains(&needle)).map(|g| g.key.clone());
            }
        }

        let cmds: Vec<TrayCmd> = self.tray.as_ref().map(|t| t.rx.try_iter().collect()).unwrap_or_default();
        for cmd in cmds {
            match cmd {
                TrayCmd::Open => self.show_window(ctx),
                TrayCmd::ScanNow => self.request_scan(),
                TrayCmd::Quit => self.quit(),
            }
        }

        // The process monitor runs fast only while someone is looking at it.
        let interval = if self.window_hidden {
            15_000
        } else if self.tab == Tab::Running {
            2_000
        } else {
            5_000
        };
        self.monitor_interval_ms.store(interval, Ordering::Relaxed);
    }

    fn apply_outcome(&mut self, outcome: Outcome) {
        self.items = outcome.scan.items;
        self.warnings = outcome.scan.warnings;
        self.selection.retain(|id| self.items.iter().any(|i| &i.id == id));

        for it in outcome.new_items {
            self.history.record(Action::NewEntry, &it, None, "Appeared since the last scan");
            self.alert(
                AlertKind::Warning,
                "New startup entry",
                format!("{} was added to startup ({}).", it.name, it.source.label()),
            );
        }
        for (it, result) in outcome.redisabled {
            match result {
                Ok(()) => {
                    self.history.record(Action::AutoRedisabled, &it, None, "It had switched itself back on");
                    self.alert(
                        AlertKind::Info,
                        "Startup entry switched off again",
                        format!("{} turned itself back on and was disabled again.", it.name),
                    );
                }
                Err(e) => self.alert(
                    AlertKind::Error,
                    "Could not keep an entry disabled",
                    format!("{} turned itself back on: {e}", it.name),
                ),
            }
        }
        self.request_file_info();
    }

    /// Queue publisher, signature and icon lookups for files not seen yet.
    fn request_file_info(&mut self) {
        let mut wanted: Vec<(bool, PathBuf)> = Vec::new();
        for it in &self.items {
            if let Some(p) = &it.exe_path {
                // Relative guesses ("U", "/UserInstall") are not real files.
                if p.is_absolute() && !self.files.contains_key(p) {
                    wanted.push((it.is_windows, p.clone()));
                }
            }
        }
        for g in &self.snap.groups {
            if let Some(p) = &g.exe {
                if !self.files.contains_key(p) {
                    wanted.push((g.is_windows, p.clone()));
                }
            }
        }
        // Third-party files first: they are what is on screen by default.
        wanted.sort_by_key(|(is_windows, _)| *is_windows);
        for (_, p) in wanted {
            if !self.files.contains_key(&p) {
                self.files.insert(p.clone(), FileEntry { info: None, texture: None });
                self.file_worker.request(p);
            }
        }
    }

    fn on_snapshot(&mut self) {
        let now = Instant::now();
        let keep = Duration::from_secs_f32(HISTORY_SECS + 30.0);
        if self.snap.total_memory > 0 {
            let pct = self.snap.used_memory as f64 / self.snap.total_memory as f64 * 100.0;
            self.sys_hist.push_back((now, pct));
        }
        while self.sys_hist.front().map_or(false, |(t, _)| now.duration_since(*t) > keep) {
            self.sys_hist.pop_front();
        }
        for g in &self.snap.groups {
            let h = self.app_hist.entry(g.key.clone()).or_default();
            h.push_back((now, g.memory));
            while h.front().map_or(false, |(t, _)| now.duration_since(*t) > keep) {
                h.pop_front();
            }
        }
        let alive: HashSet<&str> = self.snap.groups.iter().map(|g| g.key.as_str()).collect();
        self.app_hist.retain(|k, _| alive.contains(k.as_str()));
        let pids: HashSet<u32> = self.snap.procs.iter().map(|p| p.pid).collect();
        self.suspended.retain(|p| pids.contains(p));

        if let Some(tray) = &self.tray {
            let pct = self.snap.used_memory as f64 / self.snap.total_memory.max(1) as f64 * 100.0;
            let on = self.items.iter().filter(|i| i.enabled && !i.is_windows).count();
            tray.set_tooltip(&format!("Autostart Manager\nMemory in use: {pct:.0}%\nThird-party startup entries on: {on}"));
        }

        self.check_memory_alerts(now);
        self.request_file_info();
    }

    fn check_memory_alerts(&mut self, now: Instant) {
        let cooled = |map: &HashMap<String, Instant>, key: &str, mins: u64| {
            map.get(key).map_or(true, |t| now.duration_since(*t) > Duration::from_secs(mins * 60))
        };
        if self.settings.mem_alert && self.snap.total_memory > 0 {
            let pct = self.snap.used_memory as f64 / self.snap.total_memory as f64 * 100.0;
            if pct >= self.settings.mem_alert_percent as f64 && cooled(&self.alert_cooldown, "system", 10) {
                self.alert_cooldown.insert("system".into(), now);
                let top = self.snap.groups.iter().max_by_key(|g| g.memory);
                let hog = top
                    .map(|g| format!(" Biggest user: {} at {}.", g.name, processes::fmt_bytes(g.memory)))
                    .unwrap_or_default();
                self.alert(
                    AlertKind::Warning,
                    "Memory is running low",
                    format!("{pct:.0}% of memory is in use (limit {}%).{hog}", self.settings.mem_alert_percent),
                );
            }
        }
        if self.settings.app_alert {
            let limit = self.settings.app_alert_mb as u64 * 1024 * 1024;
            let over: Vec<(String, String, u64)> = self
                .snap
                .groups
                .iter()
                .filter(|g| g.memory >= limit && cooled(&self.alert_cooldown, &g.key, 30))
                .map(|g| (g.key.clone(), g.name.clone(), g.memory))
                .collect();
            for (key, name, mem) in over {
                self.alert_cooldown.insert(key, now);
                self.alert(
                    AlertKind::Warning,
                    "App using a lot of memory",
                    format!("{name} is using {} (limit {} MB).", processes::fmt_bytes(mem), self.settings.app_alert_mb),
                );
            }
        }
    }

    /// Services grouped by hosting process, refreshed at most every few seconds.
    pub fn refresh_services(&mut self) {
        if self.services_at.map_or(true, |t| t.elapsed() > Duration::from_secs(4)) {
            self.services_by_pid = services::running_by_pid();
            self.services_at = Some(Instant::now());
        }
    }

    // ----- window, tray, lifetime ---------------------------------------------

    fn show_window(&mut self, ctx: &egui::Context) {
        self.window_hidden = false;
        instance::show_own_window();
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }

    fn hide_to_tray(&mut self, ctx: &egui::Context) {
        self.window_hidden = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        if !self.tray_notice_shown {
            self.tray_notice_shown = true;
            if self.settings.toasts {
                notify::toast(
                    "Autostart Manager is still running",
                    "It keeps watching startup entries from the tray. Right-click the tray icon to quit.",
                );
            }
        }
    }

    pub fn quit(&mut self) {
        self.quitting = true;
        self.persist_settings();
        // Dropping the tray icon removes it from the notification area at once.
        self.tray = None;
        // Close normally so the window size is saved. A hidden window may never
        // process that, so make sure the process ends either way.
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        self.ctx.request_repaint();
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(1500));
            std::process::exit(0);
        });
    }

    fn persist_settings(&mut self) {
        self.settings.startup_sort = (self.startup_sort.col.name().to_string(), self.startup_sort.asc);
        self.settings.app_sort = (self.app_sort.col.name().to_string(), self.app_sort.asc);
        if self.settings == self.saved_settings {
            return;
        }
        if self.settings.start_mode != self.saved_settings.start_mode {
            match installer::apply_start_mode(self.settings.start_mode) {
                Ok(()) => {
                    let msg = match self.settings.start_mode {
                        StartMode::Off => "Autostart Manager will no longer start with Windows.",
                        StartMode::Normal => "Autostart Manager will start in the tray when you sign in.",
                        StartMode::Elevated => "Autostart Manager will start elevated in the tray when you sign in.",
                    };
                    self.set_status(msg, false);
                    self.request_scan();
                }
                Err(e) => {
                    self.settings.start_mode = self.saved_settings.start_mode;
                    self.set_status(e, true);
                }
            }
        }
        let interval_changed = self.settings.watch_interval_secs != self.saved_settings.watch_interval_secs
            || self.settings.watch_enabled != self.saved_settings.watch_enabled;
        store::save(store::SETTINGS_FILE, &self.settings);
        self.shared.lock().unwrap().settings = self.settings.clone();
        self.saved_settings = self.settings.clone();
        if interval_changed {
            // Wake the scanner so it picks up the new schedule.
            self.request_scan();
        }
    }

    // ----- actions on startup entries -----------------------------------------

    /// Enable or disable one entry, recording it in the history and the
    /// keep-disabled list. Returns true on success.
    pub fn set_item_enabled(&mut self, id: &str, enabled: bool) -> bool {
        let Some(idx) = self.items.iter().position(|i| i.id == id) else { return false };
        // Switching a delayed entry back on means dropping the delay; otherwise it
        // would start twice, once at sign-in and once from the delay task.
        if enabled {
            if let Some(task) = self.delay_task_for(id) {
                return self.remove_delay(&task.id);
            }
        }
        let before = self.items[idx].clone();
        match sources::set_enabled(&before, enabled) {
            Ok(()) => {
                self.items[idx].enabled = enabled;
                self.history.record(if enabled { Action::Enabled } else { Action::Disabled }, &before, None, "");
                let mut sh = self.shared.lock().unwrap();
                if enabled {
                    sh.unblock(&before);
                } else {
                    sh.block(&before);
                }
                true
            }
            Err(e) => {
                self.set_status(format!("{}: {e}", before.name), true);
                false
            }
        }
    }

    pub fn toggle_item(&mut self, id: &str, enabled: bool) {
        let name = self.item(id).map(|i| i.name.clone()).unwrap_or_default();
        if enabled && self.delay_task_for(id).is_some() {
            // remove_delay reports its own result.
            self.set_item_enabled(id, true);
            return;
        }
        if self.set_item_enabled(id, enabled) {
            self.set_status(format!("{} {name}", if enabled { "Enabled" } else { "Disabled" }), false);
        }
    }

    /// Enable or disable several entries at once.
    pub fn set_many_enabled(&mut self, ids: &[String], enabled: bool) {
        let mut done = 0;
        let mut failed = 0;
        for id in ids {
            let Some(it) = self.item(id) else { continue };
            if !it.can_toggle || it.enabled == enabled {
                continue;
            }
            if self.set_item_enabled(id, enabled) {
                done += 1;
            } else {
                failed += 1;
            }
        }
        let verb = if enabled { "Enabled" } else { "Disabled" };
        if failed == 0 {
            self.set_status(format!("{verb} {done} entr{}", if done == 1 { "y" } else { "ies" }), false);
        } else {
            self.set_status(format!("{verb} {done}, {failed} failed (see Activity for details; some need administrator rights)"), true);
        }
    }

    pub fn delete_items(&mut self, ids: &[String]) {
        let mut done = 0;
        let mut last_error = None;
        for id in ids {
            let Some(it) = self.item(id).cloned() else { continue };
            if !it.can_delete {
                continue;
            }
            let result = sources::backup_for_delete(&it).and_then(|backup| sources::delete(&it).map(|_| backup));
            match result {
                Ok(backup) => {
                    self.history.record(Action::Deleted, &it, backup, "");
                    self.shared.lock().unwrap().unblock(&it);
                    self.items.retain(|i| i.id != *id);
                    done += 1;
                }
                Err(e) => last_error = Some(format!("{}: {e}", it.name)),
            }
        }
        self.selection.retain(|id| self.items.iter().any(|i| &i.id == id));
        match last_error {
            Some(e) => self.set_status(e, true),
            None => self.set_status(
                format!("Deleted {done} entr{}. Undo is available in Activity.", if done == 1 { "y" } else { "ies" }),
                false,
            ),
        }
    }

    /// Replace an entry with a task that starts it a few minutes after logon.
    pub fn delay_item(&mut self, id: &str) {
        let Some(it) = self.item(id).cloned() else { return };
        let minutes = self.settings.delay_minutes.clamp(1, 60);
        let (exe, args) = split_command(&it.command);
        if exe.is_empty() {
            self.set_status(format!("{}: no command to delay", it.name), true);
            return;
        }
        let workdir = Path::new(&exe).parent().map(|p| p.display().to_string()).filter(|d| !d.is_empty());
        let name = format!("Delayed - {}", sanitize_name(&it.name));
        let description = format!(
            "Starts {} {minutes} minute(s) after sign-in. Created by Autostart Manager. {}{}]",
            it.name,
            scheduled_tasks::DELAY_MARKER,
            it.id
        );
        let created = scheduled_tasks::create_logon_task(&scheduled_tasks::NewTask {
            name: &name,
            exe: &exe,
            args: &args,
            workdir: workdir.as_deref(),
            delay_minutes: minutes,
            highest: false,
            description: &description,
        });
        let task_path = match created {
            Ok(p) => p,
            Err(e) => {
                self.set_status(format!("{}: {e}", it.name), true);
                return;
            }
        };
        if let Err(e) = sources::set_enabled(&it, false) {
            // Without this the app would start twice; roll the task back.
            let _ = scheduled_tasks::delete_task(&task_path);
            self.set_status(format!("{}: {e}", it.name), true);
            return;
        }
        self.shared.lock().unwrap().block(&it);
        self.history.record(Action::Delayed, &it, Some(Backup::DelayTask { task_path }), format!("{minutes} min after sign-in"));
        self.set_status(format!("{} will now start {minutes} min after you sign in", it.name), false);
        self.request_scan();
    }

    /// Undo a delay, given the delayed task's own id. Returns true when the original
    /// entry starts normally again.
    pub fn remove_delay(&mut self, task_id: &str) -> bool {
        let Some(task) = self.item(task_id).cloned() else { return false };
        let origin = scheduled_tasks::delay_origin(&task).and_then(|id| self.item(&id).cloned());
        if let Err(e) = scheduled_tasks::delete_task(&task.location) {
            self.set_status(format!("{}: {e}", task.name), true);
            return false;
        }
        // Reflect the change now; the rescan below confirms it a moment later.
        self.items.retain(|i| i.id != task.id);
        self.selection.retain(|id| *id != task.id);
        let ok = match origin {
            Some(orig) => {
                let restored = sources::set_enabled(&orig, true);
                self.shared.lock().unwrap().unblock(&orig);
                // The delay is gone, so its own history line has nothing left to undo.
                if let Some(e) = self.history.entries.iter_mut().rev().find(|e| e.action == Action::Delayed && e.item.id == orig.id && !e.undone) {
                    e.undone = true;
                }
                self.history.record(Action::DelayRemoved, &orig, None, "");
                match restored {
                    Ok(()) => {
                        if let Some(it) = self.items.iter_mut().find(|i| i.id == orig.id) {
                            it.enabled = true;
                        }
                        self.set_status(format!("{} starts normally again", orig.name), false);
                        true
                    }
                    Err(e) => {
                        self.set_status(format!("Delay removed, but {} could not be re-enabled: {e}", orig.name), true);
                        false
                    }
                }
            }
            None => {
                self.set_status("Delay removed. The original entry no longer exists.", false);
                false
            }
        };
        self.request_scan();
        ok
    }

    pub fn undo(&mut self, seq: u64) {
        let entry = self.history.entries.iter().find(|e| e.seq == seq).cloned();
        match self.history.undo(seq) {
            Ok(msg) => {
                if let Some(e) = entry {
                    let mut sh = self.shared.lock().unwrap();
                    match e.action {
                        Action::Enabled => sh.block(&e.item),
                        _ => sh.unblock(&e.item),
                    }
                }
                self.set_status(msg, false);
                self.request_scan();
            }
            Err(e) => self.set_status(format!("Undo failed: {e}"), true),
        }
    }

    pub fn service_control(&mut self, name: &str, display: &str, start: bool) {
        let result = if start { services::start(name) } else { services::stop(name) };
        match result {
            Ok(()) => {
                self.history.record_note(
                    if start { Action::ServiceStarted } else { Action::ServiceStopped },
                    display,
                    format!("Service name: {name}"),
                );
                self.set_status(format!("{} {display}", if start { "Started" } else { "Stopped" }), false);
                self.services_at = None;
                self.request_scan();
            }
            Err(e) => self.set_status(format!("{display}: {e}"), true),
        }
    }

    // ----- confirmations ------------------------------------------------------

    fn confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.confirm else { return };
        let (title, body, ok_label): (&str, String, &str) = match pending {
            Pending::Delete(ids) => {
                let names: Vec<String> = ids.iter().filter_map(|id| self.item(id)).map(|i| i.name.clone()).collect();
                let what = if names.len() == 1 { format!("\"{}\"", names[0]) } else { format!("{} entries", names.len()) };
                ("Delete startup entry?", format!("{what} will be removed. The programs themselves are not uninstalled; they just won't start automatically. A backup is kept, so you can undo this from the Activity tab."), "Delete")
            }
            Pending::ForceStop(k) => {
                let g = self.group(k);
                let n = g.map(|g| g.pids.len()).unwrap_or(0);
                let name = g.map(|g| g.name.clone()).unwrap_or_default();
                ("Force stop app?", format!("End {n} process(es) of \"{name}\" now? Unsaved work in that app will be lost."), "Force stop")
            }
            Pending::ForceStopDisable(k) => {
                let g = self.group(k);
                let name = g.map(|g| g.name.clone()).unwrap_or_default();
                let related = g.map(|g| processes::related_startup_items(g, &self.items).len()).unwrap_or(0);
                ("Force stop and disable autostart?", format!("\"{name}\" and any helper processes from its folder will be ended, and {related} startup entr{} will be switched off and kept off. You can turn them back on from the Startup tab or undo in Activity.", if related == 1 { "y" } else { "ies" }), "Force stop & disable")
            }
            Pending::KillPid(pid, name) => (
                "End this process?",
                format!("End {name} (PID {pid})? Unsaved work in it will be lost."),
                "End process",
            ),
            Pending::Uninstall => (
                "Uninstall Autostart Manager?",
                "The installed copy, its Start Menu shortcut and its own autostart entry will be removed, and the app will close. Your settings and history stay in your AppData folder.".to_string(),
                "Uninstall",
            ),
            Pending::ClearHistory => (
                "Clear the history?",
                "All history entries and their saved backups will be removed. Past changes can then no longer be undone from here.".to_string(),
                "Clear history",
            ),
        };

        let mut decision: Option<bool> = None;
        let modal = egui::Modal::new(egui::Id::unique("confirm")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.heading(title);
            ui.add_space(6.0);
            ui.label(body);
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.add(ui::danger_button(ok_label)).clicked() {
                    decision = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    decision = Some(false);
                }
            });
        });
        if modal.should_close() {
            decision = Some(false);
        }
        match decision {
            Some(true) => {
                let pending = self.confirm.take().unwrap();
                self.execute(pending);
            }
            Some(false) => self.confirm = None,
            None => {}
        }
    }

    fn execute(&mut self, pending: Pending) {
        match pending {
            Pending::Delete(ids) => self.delete_items(&ids),
            Pending::ForceStop(k) => {
                if let Some(g) = self.group(&k).cloned() {
                    let r = processes::force_stop(&self.snap, &g);
                    self.history.record_note(Action::ForceStopped, &g.name, r.summary());
                    self.set_status(format!("{}: {}", g.name, r.summary()), !r.errors.is_empty());
                }
            }
            Pending::ForceStopDisable(k) => {
                if let Some(g) = self.group(&k).cloned() {
                    let r = processes::force_stop_and_disable(&self.snap, &g, &self.items);
                    for it in &r.disabled_items {
                        self.history.record(Action::Disabled, it, None, format!("Force stop of {}", g.name));
                        self.shared.lock().unwrap().block(it);
                    }
                    self.history.record_note(Action::ForceStopped, &g.name, r.summary());
                    self.set_status(format!("{}: {}", g.name, r.summary()), !r.errors.is_empty());
                    self.request_scan();
                }
            }
            Pending::KillPid(pid, name) => match processes::kill_pid(pid) {
                Ok(()) => {
                    self.history.record_note(Action::ForceStopped, &name, format!("Ended PID {pid}"));
                    self.set_status(format!("Ended {name} (PID {pid})"), false);
                }
                Err(e) => self.set_status(e, true),
            },
            Pending::Uninstall => match installer::uninstall() {
                Ok(()) => self.quit(),
                Err(e) => self.set_status(e, true),
            },
            Pending::ClearHistory => {
                for e in self.history.entries.drain(..) {
                    if let Some(Backup::File { backup, .. }) = e.backup {
                        let _ = std::fs::remove_file(backup);
                    }
                }
                store::save(store::HISTORY_FILE, &self.history);
                self.set_status("History cleared", false);
            }
        }
    }

    // ----- chrome -------------------------------------------------------------

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.heading("Autostart Manager");
                ui.add_space(16.0);
                ui.selectable_value(&mut self.tab, Tab::Startup, "  Startup items  ");
                ui.selectable_value(&mut self.tab, Tab::Running, "  Running apps & memory  ");
                let activity = if self.unread_alerts > 0 {
                    format!("  Activity ({})  ", self.unread_alerts)
                } else {
                    "  Activity  ".to_string()
                };
                ui.selectable_value(&mut self.tab, Tab::Activity, activity);
                ui.selectable_value(&mut self.tab, Tab::Settings, "  Settings  ");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.elevated {
                        ui.label(RichText::new("Administrator").color(ui::GOOD));
                    } else {
                        if ui.button("Relaunch as administrator").clicked() {
                            if elevation::relaunch_as_admin() {
                                self.quit();
                            } else {
                                self.set_status("Elevation was cancelled or failed.", true);
                            }
                        }
                        ui.label(RichText::new("Not elevated: all-users entries and services are read-only").color(ui::WARNING));
                    }
                });
            });
            ui.add_space(4.0);
        });
        if self.tab == Tab::Activity {
            self.unread_alerts = 0;
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(s) = &self.status {
                    if s.at.elapsed() > Duration::from_secs(12) {
                        self.status = None;
                    } else {
                        ui::dot(ui, if s.error { ui::CRITICAL } else { ui::GOOD });
                        ui.label(&s.text);
                    }
                }
                if self.status.is_none() {
                    for w in &self.warnings {
                        ui::dot(ui, ui::WARNING);
                        ui.label(w);
                    }
                    if self.warnings.is_empty() {
                        let watching = if self.settings.watch_enabled {
                            format!("Watching startup entries every {} s", self.settings.watch_interval_secs)
                        } else {
                            "Watcher is off".to_string()
                        };
                        ui.label(RichText::new(watching).weak());
                    }
                }
            });
        });
    }
}

impl eframe::App for App {
    /// Runs before every frame and also while the window is hidden in the tray, so
    /// the watcher, alerts and tray menu keep working with no window on screen.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        match self.start_hide {
            StartHide::No => {}
            StartHide::WaitShown => {
                if instance::window_visible() == Some(true) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                    self.start_hide = StartHide::WaitHidden;
                }
                ctx.request_repaint();
            }
            StartHide::WaitHidden => {
                if instance::window_visible() == Some(false) {
                    instance::set_cloaked(false);
                    self.start_hide = StartHide::No;
                } else {
                    ctx.request_repaint();
                }
            }
        }
        self.poll(ctx);
        if ctx.input(|i| i.viewport().close_requested()) {
            if !self.quitting && self.settings.close_to_tray && self.tray.is_some() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.hide_to_tray(ctx);
            } else {
                self.persist_settings();
                self.tray = None;
            }
        }
        self.persist_settings();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.top_bar(ui);
        self.status_bar(ui);
        match self.tab {
            Tab::Startup => self.startup_tab(ui),
            Tab::Running => self.running_tab(ui),
            Tab::Activity => self.activity_tab(ui),
            Tab::Settings => self.settings_tab(ui),
        }
        self.confirm_dialog(&ctx);
        if self.status.is_some() {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }
}

/// Background thread that refreshes the process snapshot. `interval_ms` is adjusted
/// by the UI: fast while the Running tab is open, slow when hidden in the tray.
fn spawn_monitor(ctx: egui::Context, interval_ms: Arc<AtomicU64>) -> Receiver<Snapshot> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut mon = processes::Monitor::new();
        loop {
            let snap = mon.snapshot();
            if tx.send(snap).is_err() {
                break;
            }
            ctx.request_repaint();
            // Sleep in short steps so a change of pace takes effect quickly.
            let started = Instant::now();
            while started.elapsed() < Duration::from_millis(interval_ms.load(Ordering::Relaxed)) {
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    });
    rx
}

/// Source filter label helper shared by the tabs.
pub fn source_filter_label(filter: Option<Source>) -> &'static str {
    filter.map_or("All sources", Source::label)
}
