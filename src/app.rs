use crate::elevation;
use crate::model::{Source, StartupItem};
use crate::processes::{self, AppGroup, Snapshot};
use crate::sources::{self, Scan};
use eframe::egui::{self, Align, Color32, Id, Layout, RichText};
use egui_extras::{Column, TableBuilder};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Startup,
    Running,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StartupCol {
    On,
    Name,
    Source,
    Scope,
    Command,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AppCol {
    App,
    Processes,
    Memory,
    Cpu,
    Path,
}

/// Which column a table is sorted by, and in which direction.
#[derive(Clone, Copy)]
struct Sort<C> {
    col: C,
    asc: bool,
}

impl<C: PartialEq + Copy> Sort<C> {
    /// Click a header: flip direction if it's already the sort column, otherwise
    /// switch to it with the given default direction.
    fn click(&mut self, col: C, default_asc: bool) {
        if self.col == col {
            self.asc = !self.asc;
        } else {
            self.col = col;
            self.asc = default_asc;
        }
    }
}

/// Draw a clickable column header with a sort arrow; returns true when clicked.
fn sortable_header(ui: &mut egui::Ui, label: &str, active: bool, asc: bool) -> bool {
    let caption = if active {
        format!("{label} {}", if asc { '\u{25B2}' } else { '\u{25BC}' })
    } else {
        label.to_string()
    };
    let text = RichText::new(caption).strong();
    ui.add(egui::Button::new(text).frame(false).fill(Color32::TRANSPARENT))
        .on_hover_text("Click to sort")
        .clicked()
}

enum Pending {
    Delete(String),
    ForceStop(String),
    ForceStopDisable(String),
}

struct Status {
    text: String,
    error: bool,
    at: Instant,
}

pub struct App {
    tab: Tab,
    elevated: bool,

    // Startup tab
    items: Vec<StartupItem>,
    scan_rx: Option<Receiver<Scan>>,
    warnings: Vec<String>,
    search: String,
    source_filter: Option<Source>,
    show_windows: bool,
    selected: Option<String>,
    startup_sort: Sort<StartupCol>,

    // Running apps tab
    snap: Snapshot,
    snap_rx: Receiver<Snapshot>,
    proc_search: String,
    show_windows_procs: bool,
    selected_app: Option<String>,
    app_sort: Sort<AppCol>,

    status: Option<Status>,
    confirm: Option<Pending>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        cc.egui_ctx.all_styles_mut(|s| s.spacing.item_spacing = egui::vec2(8.0, 6.0));

        let snap_rx = spawn_monitor(cc.egui_ctx.clone());
        let mut app = Self {
            tab: Tab::Startup,
            elevated: elevation::is_elevated(),
            items: Vec::new(),
            scan_rx: None,
            warnings: Vec::new(),
            search: String::new(),
            source_filter: None,
            show_windows: false,
            selected: None,
            startup_sort: Sort { col: StartupCol::Name, asc: true },
            snap: Snapshot::default(),
            snap_rx,
            proc_search: String::new(),
            show_windows_procs: false,
            selected_app: None,
            app_sort: Sort { col: AppCol::Memory, asc: false },
            status: None,
            confirm: None,
        };
        app.start_scan(&cc.egui_ctx);
        app
    }

    fn start_scan(&mut self, ctx: &egui::Context) {
        if self.scan_rx.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let scan = sources::scan_all();
            let _ = tx.send(scan);
            ctx.request_repaint();
        });
        self.scan_rx = Some(rx);
    }

    fn poll(&mut self) {
        if let Some(rx) = &self.scan_rx {
            if let Ok(scan) = rx.try_recv() {
                self.items = scan.items;
                self.warnings = scan.warnings;
                self.scan_rx = None;
                if let Some(sel) = &self.selected {
                    if !self.items.iter().any(|i| &i.id == sel) {
                        self.selected = None;
                    }
                }
            }
        }
        while let Ok(snap) = self.snap_rx.try_recv() {
            self.snap = snap;
        }
    }

    fn set_status(&mut self, text: impl Into<String>, error: bool) {
        self.status = Some(Status { text: text.into(), error, at: Instant::now() });
    }

    fn item(&self, id: &str) -> Option<&StartupItem> {
        self.items.iter().find(|i| i.id == id)
    }

    fn group(&self, key: &str) -> Option<&AppGroup> {
        self.snap.groups.iter().find(|g| g.key == key)
    }

    fn toggle_item(&mut self, idx: usize, enabled: bool) {
        let item = self.items[idx].clone();
        match sources::set_enabled(&item, enabled) {
            Ok(()) => {
                self.items[idx].enabled = enabled;
                self.set_status(
                    format!("{} {}", if enabled { "Enabled" } else { "Disabled" }, item.name),
                    false,
                );
            }
            Err(e) => self.set_status(format!("{}: {e}", item.name), true),
        }
    }

    fn visible_items(&self) -> Vec<usize> {
        let mut v: Vec<usize> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, it)| {
                (self.show_windows || !it.is_windows)
                    && self.source_filter.map_or(true, |s| s == it.source)
                    && it.matches(&self.search)
            })
            .map(|(i, _)| i)
            .collect();
        let s = self.startup_sort;
        v.sort_by(|&a, &b| {
            let (a, b) = (&self.items[a], &self.items[b]);
            let ord = match s.col {
                StartupCol::On => a.enabled.cmp(&b.enabled),
                StartupCol::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                StartupCol::Source => a.source.label().cmp(b.source.label()),
                StartupCol::Scope => a.scope.label().cmp(b.scope.label()),
                StartupCol::Command => a.command.to_lowercase().cmp(&b.command.to_lowercase()),
            };
            // Keep a stable, useful secondary ordering by name.
            let ord = ord.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
            if s.asc { ord } else { ord.reverse() }
        });
        v
    }

    fn visible_groups(&self) -> Vec<usize> {
        let needle = self.proc_search.to_lowercase();
        let mut v: Vec<usize> = self
            .snap
            .groups
            .iter()
            .enumerate()
            .filter(|(_, g)| {
                (self.show_windows_procs || !g.is_windows)
                    && (needle.is_empty()
                        || g.name.to_lowercase().contains(&needle)
                        || g.key.contains(&needle))
            })
            .map(|(i, _)| i)
            .collect();
        let s = self.app_sort;
        v.sort_by(|&a, &b| {
            let (a, b) = (&self.snap.groups[a], &self.snap.groups[b]);
            let ord = match s.col {
                AppCol::App => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                AppCol::Processes => a.pids.len().cmp(&b.pids.len()),
                AppCol::Memory => a.memory.cmp(&b.memory),
                AppCol::Cpu => a.cpu.partial_cmp(&b.cpu).unwrap_or(std::cmp::Ordering::Equal),
                AppCol::Path => {
                    let pa = a.exe.as_ref().map(|p| p.to_string_lossy().to_lowercase()).unwrap_or_default();
                    let pb = b.exe.as_ref().map(|p| p.to_string_lossy().to_lowercase()).unwrap_or_default();
                    pa.cmp(&pb)
                }
            };
            let ord = ord.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
            if s.asc { ord } else { ord.reverse() }
        });
        v
    }

    // ----- UI -----------------------------------------------------------------

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.heading("Autostart Manager");
                ui.add_space(16.0);
                ui.selectable_value(&mut self.tab, Tab::Startup, "  Startup items  ");
                ui.selectable_value(&mut self.tab, Tab::Running, "  Running apps & memory  ");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.elevated {
                        ui.label(RichText::new("Administrator").color(Color32::from_rgb(120, 200, 120)));
                    } else {
                        if ui.button("Relaunch as administrator").clicked() {
                            if elevation::relaunch_as_admin() {
                                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                            } else {
                                self.set_status("Elevation was cancelled or failed.", true);
                            }
                        }
                        ui.label(
                            RichText::new("Not elevated: all-users entries, services and other users' processes are read-only")
                                .color(Color32::from_rgb(230, 180, 80)),
                        );
                    }
                });
            });
            ui.add_space(4.0);
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(s) = &self.status {
                    if s.at.elapsed() > Duration::from_secs(12) {
                        self.status = None;
                    } else {
                        let color = if s.error { Color32::from_rgb(255, 120, 120) } else { Color32::from_rgb(150, 210, 150) };
                        ui.label(RichText::new(&s.text).color(color));
                    }
                }
                if self.status.is_none() {
                    for w in &self.warnings {
                        ui.label(RichText::new(w).color(Color32::from_rgb(230, 180, 80)));
                    }
                    if self.warnings.is_empty() {
                        ui.label(RichText::new("Ready").weak());
                    }
                }
            });
        });
    }

    fn startup_tab(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let ctx = &ctx;
        let selected_id = self.selected.clone();
        if let Some(id) = selected_id.as_deref() {
            if self.item(id).is_some() {
                egui::Panel::right("details")
                    .resizable(true)
                    .default_size(360.0)
                    .min_size(260.0)
                    .show(ui, |ui| self.item_details(ui, id));
            }
        }

        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                let scanning = self.scan_rx.is_some();
                if ui.add_enabled(!scanning, egui::Button::new("⟳ Refresh")).clicked() {
                    self.start_scan(ctx);
                }
                if scanning {
                    ui.spinner();
                    ui.label("Scanning registry, startup folders, scheduled tasks and services…");
                }
                ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search name, command or location").desired_width(260.0));
                egui::ComboBox::from_id_salt("source_filter")
                    .selected_text(self.source_filter.map_or("All sources", Source::label))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.source_filter, None, "All sources");
                        for s in Source::ALL {
                            ui.selectable_value(&mut self.source_filter, Some(s), s.label());
                        }
                    });
                ui.checkbox(&mut self.show_windows, "Show Windows / Microsoft items")
                    .on_hover_text("Microsoft scheduled tasks and Windows services are hidden by default. Turning them off can break Windows features.");
            });

            let visible = self.visible_items();
            let enabled_count = visible.iter().filter(|&&i| self.items[i].enabled).count();
            ui.label(RichText::new(format!("{} items shown, {} enabled, {} hidden", visible.len(), enabled_count, self.items.len() - visible.len())).weak());
            ui.separator();

            let mut toggle: Option<(usize, bool)> = None;
            let mut clicked: Option<String> = None;
            let mut header_click: Option<StartupCol> = None;
            let row_h = 24.0;
            let items = &self.items;
            let selected = &self.selected;
            let sort = self.startup_sort;

            TableBuilder::new(ui)
                .striped(true)
                .resizable(true)
                .sense(egui::Sense::click())
                .cell_layout(Layout::left_to_right(Align::Center))
                .column(Column::exact(28.0))
                .column(Column::initial(240.0).at_least(120.0).clip(true))
                .column(Column::initial(110.0).at_least(80.0))
                .column(Column::initial(100.0).at_least(80.0))
                .column(Column::remainder().at_least(150.0).clip(true))
                .header(24.0, |mut h| {
                    let a = |c| sort.col == c;
                    h.col(|ui| { if sortable_header(ui, "On", a(StartupCol::On), sort.asc) { header_click = Some(StartupCol::On); } });
                    h.col(|ui| { if sortable_header(ui, "Name", a(StartupCol::Name), sort.asc) { header_click = Some(StartupCol::Name); } });
                    h.col(|ui| { if sortable_header(ui, "Source", a(StartupCol::Source), sort.asc) { header_click = Some(StartupCol::Source); } });
                    h.col(|ui| { if sortable_header(ui, "Scope", a(StartupCol::Scope), sort.asc) { header_click = Some(StartupCol::Scope); } });
                    h.col(|ui| { if sortable_header(ui, "Command", a(StartupCol::Command), sort.asc) { header_click = Some(StartupCol::Command); } });
                })
                .body(|body| {
                    body.rows(row_h, visible.len(), |mut row| {
                        let idx = visible[row.index()];
                        let it = &items[idx];
                        row.set_selected(selected.as_deref() == Some(it.id.as_str()));
                        row.col(|ui| {
                            let mut on = it.enabled;
                            let resp = ui.add_enabled(it.can_toggle, egui::Checkbox::without_text(&mut on));
                            if resp.changed() {
                                toggle = Some((idx, on));
                            }
                            if !it.can_toggle {
                                let tip = match it.source {
                                    Source::Service => "Protected by Windows and cannot be changed here. Select the row for why.",
                                    Source::RegistryRunOnce => "Runs only once; delete it instead of disabling.",
                                    _ => "This entry cannot be switched off here. Select the row for details.",
                                };
                                resp.on_hover_text(tip);
                            }
                        });
                        row.col(|ui| {
                            let mut text = RichText::new(&it.name);
                            if !it.enabled {
                                text = text.weak();
                            }
                            ui.add(egui::Label::new(text).truncate());
                        });
                        row.col(|ui| { ui.label(it.source.short()); });
                        row.col(|ui| { ui.label(it.scope.label()); });
                        row.col(|ui| {
                            ui.add(egui::Label::new(RichText::new(&it.command).weak()).truncate())
                                .on_hover_text(&it.command);
                        });
                        if row.response().clicked() {
                            clicked = Some(it.id.clone());
                        }
                    });
                });

            if let Some(col) = header_click {
                // "On" groups by state, so enabled-first reads best; names/commands
                // read best A to Z.
                self.startup_sort.click(col, col == StartupCol::On);
            }
            if let Some(id) = clicked {
                self.selected = if self.selected.as_deref() == Some(id.as_str()) { None } else { Some(id) };
            }
            if let Some((idx, on)) = toggle {
                self.toggle_item(idx, on);
            }
        });
    }

    fn item_details(&mut self, ui: &mut egui::Ui, id: &str) {
        let Some(it) = self.item(id).cloned() else { return };
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.heading(&it.name);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("✕").clicked() {
                    self.selected = None;
                }
            });
        });
        ui.label(RichText::new(format!("{} · {}", it.source.label(), it.scope.label())).weak());
        ui.separator();

        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.strong("Status");
            ui.label(if it.enabled { "Enabled: starts with Windows" } else { "Disabled" });
            ui.add_space(6.0);

            ui.strong("Command");
            ui.add(egui::Label::new(RichText::new(&it.command).monospace()).wrap());
            ui.add_space(6.0);

            ui.strong("Location");
            ui.add(egui::Label::new(RichText::new(&it.location).monospace()).wrap());
            ui.add_space(6.0);

            if !it.details.is_empty() {
                ui.strong("Details");
                ui.add(egui::Label::new(&it.details).wrap());
                ui.add_space(6.0);
            }

            if let Some(p) = &it.exe_path {
                ui.strong("Executable");
                let exists = p.exists();
                ui.add(egui::Label::new(RichText::new(p.display().to_string()).monospace()).wrap());
                if !exists {
                    ui.label(RichText::new("File not found: this entry points at something that no longer exists.").color(Color32::from_rgb(230, 180, 80)));
                }
                ui.add_space(6.0);
            }

            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if it.can_toggle {
                    let label = if it.enabled { "Disable" } else { "Enable" };
                    if ui.button(label).clicked() {
                        if let Some(idx) = self.items.iter().position(|i| i.id == id) {
                            self.toggle_item(idx, !it.enabled);
                        }
                    }
                }
                if let Some(p) = it.exe_path.as_ref().filter(|p| p.exists()) {
                    if ui.button("Open file location").clicked() {
                        elevation::reveal_in_explorer(p);
                    }
                }
                match it.source {
                    Source::RegistryRun | Source::RegistryRunOnce => {
                        if ui.button("Open in Registry Editor").clicked() {
                            elevation::open_regedit_at(&it.location);
                        }
                    }
                    Source::StartupFolder => {
                        if ui.button("Open folder").clicked() {
                            elevation::shell_open(&it.location, None);
                        }
                    }
                    Source::ScheduledTask => {
                        if ui.button("Open Task Scheduler").clicked() {
                            elevation::shell_open("taskschd.msc", None);
                        }
                    }
                    Source::Service => {
                        if ui.button("Open Services").clicked() {
                            elevation::shell_open("services.msc", None);
                        }
                    }
                    Source::StoreApp => {
                        if ui.button("Open Startup settings").clicked() {
                            elevation::shell_open("ms-settings:startupapps", None);
                        }
                    }
                }
                if ui.button("Copy command").clicked() {
                    ui.ctx().copy_text(it.command.clone());
                }
                if it.can_delete {
                    if ui.add(egui::Button::new(RichText::new("Delete entry").color(Color32::from_rgb(255, 130, 130)))).clicked() {
                        self.confirm = Some(Pending::Delete(id.to_string()));
                    }
                }
            });
        });
    }

    fn running_tab(&mut self, ui: &mut egui::Ui) {
        let sel = self.selected_app.clone();
        if let Some(key) = sel.as_deref() {
            if self.group(key).is_some() {
                egui::Panel::right("app_details")
                    .resizable(true)
                    .default_size(380.0)
                    .min_size(280.0)
                    .show(ui, |ui| self.app_details(ui, key));
            }
        }

        egui::CentralPanel::default().show(ui, |ui| {
            let snap = &self.snap;
            let frac = if snap.total_memory > 0 { snap.used_memory as f64 / snap.total_memory as f64 } else { 0.0 };
            ui.horizontal(|ui| {
                ui.strong("System memory");
                ui.label(format!(
                    "{} of {} used ({:.0}%) · {} available",
                    processes::fmt_bytes(snap.used_memory),
                    processes::fmt_bytes(snap.total_memory),
                    frac * 100.0,
                    processes::fmt_bytes(snap.available_memory)
                ));
                ui.label(RichText::new(format!("· {} processes in {} apps", snap.process_count, snap.groups.len())).weak());
            });
            let bar_color = if frac > 0.9 { Color32::from_rgb(220, 80, 80) } else if frac > 0.75 { Color32::from_rgb(230, 170, 60) } else { Color32::from_rgb(80, 160, 230) };
            ui.add(egui::ProgressBar::new(frac as f32).fill(bar_color).desired_height(14.0));
            ui.add_space(4.0);

            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.proc_search).hint_text("Search running apps").desired_width(260.0));
                ui.checkbox(&mut self.show_windows_procs, "Show Windows processes");
                ui.label(RichText::new("Updates every 2 seconds. Click an app for details and Force stop.").weak());
            });
            ui.separator();

            let visible = self.visible_groups();
            let groups = &self.snap.groups;
            let selected = &self.selected_app;
            let mut clicked: Option<String> = None;
            let mut header_click: Option<AppCol> = None;
            let sort = self.app_sort;

            TableBuilder::new(ui)
                .striped(true)
                .resizable(true)
                .sense(egui::Sense::click())
                .cell_layout(Layout::left_to_right(Align::Center))
                .column(Column::initial(260.0).at_least(120.0).clip(true))
                .column(Column::initial(80.0).at_least(60.0))
                .column(Column::initial(110.0).at_least(80.0))
                .column(Column::initial(70.0).at_least(50.0))
                .column(Column::remainder().at_least(150.0).clip(true))
                .header(24.0, |mut h| {
                    let a = |c| sort.col == c;
                    h.col(|ui| { if sortable_header(ui, "App", a(AppCol::App), sort.asc) { header_click = Some(AppCol::App); } });
                    h.col(|ui| { if sortable_header(ui, "Processes", a(AppCol::Processes), sort.asc) { header_click = Some(AppCol::Processes); } });
                    h.col(|ui| { if sortable_header(ui, "Memory", a(AppCol::Memory), sort.asc) { header_click = Some(AppCol::Memory); } });
                    h.col(|ui| { if sortable_header(ui, "CPU", a(AppCol::Cpu), sort.asc) { header_click = Some(AppCol::Cpu); } });
                    h.col(|ui| { if sortable_header(ui, "Path", a(AppCol::Path), sort.asc) { header_click = Some(AppCol::Path); } });
                })
                .body(|body| {
                    body.rows(24.0, visible.len(), |mut row| {
                        let g = &groups[visible[row.index()]];
                        row.set_selected(selected.as_deref() == Some(g.key.as_str()));
                        row.col(|ui| {
                            let mut t = RichText::new(&g.name);
                            if g.protected {
                                t = t.color(Color32::from_rgb(180, 180, 200));
                            }
                            ui.add(egui::Label::new(t).truncate());
                        });
                        row.col(|ui| { ui.label(g.pids.len().to_string()); });
                        row.col(|ui| { ui.label(processes::fmt_bytes(g.memory)); });
                        row.col(|ui| { ui.label(format!("{:.1}%", g.cpu)); });
                        row.col(|ui| {
                            let p = g.exe.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
                            ui.add(egui::Label::new(RichText::new(&p).weak()).truncate()).on_hover_text(&p);
                        });
                        if row.response().clicked() {
                            clicked = Some(g.key.clone());
                        }
                    });
                });

            if let Some(col) = header_click {
                // Text columns default to A to Z; the number columns to largest first,
                // which is what you want when hunting a memory or CPU hog.
                let default_asc = matches!(col, AppCol::App | AppCol::Path);
                self.app_sort.click(col, default_asc);
            }
            if let Some(k) = clicked {
                self.selected_app = if self.selected_app.as_deref() == Some(k.as_str()) { None } else { Some(k) };
            }
        });
    }

    fn app_details(&mut self, ui: &mut egui::Ui, key: &str) {
        let Some(g) = self.group(key).cloned() else { return };
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.heading(&g.name);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("✕").clicked() {
                    self.selected_app = None;
                }
            });
        });
        ui.label(RichText::new(format!("{} · {} process(es) · {:.1}% CPU", processes::fmt_bytes(g.memory), g.pids.len(), g.cpu)).weak());
        ui.separator();

        let related: Vec<StartupItem> = processes::related_startup_items(&g, &self.items).into_iter().cloned().collect();

        egui::ScrollArea::vertical().show(ui, |ui| {
            if let Some(p) = &g.exe {
                ui.strong("Executable");
                ui.add(egui::Label::new(RichText::new(p.display().to_string()).monospace()).wrap());
                ui.add_space(6.0);
            }

            ui.strong("Processes");
            for pid in &g.pids {
                if let Some(p) = self.snap.procs.iter().find(|p| p.pid == *pid) {
                    ui.label(format!("PID {pid}  ·  {}", processes::fmt_bytes(p.memory)));
                }
            }
            ui.add_space(6.0);

            ui.strong("Startup entries for this app");
            if related.is_empty() {
                ui.label(RichText::new("None found. This app was started manually or by another app.").weak());
            } else {
                for it in &related {
                    let state = if it.enabled { "on" } else { "off" };
                    ui.label(format!("• {} ({}, {state})", it.name, it.source.short()));
                }
            }
            ui.add_space(8.0);
            ui.separator();

            if g.protected {
                ui.label(RichText::new("This is a critical Windows process. Ending it would crash or sign out Windows, so Force stop is disabled.").color(Color32::from_rgb(230, 180, 80)));
            } else {
                ui.label(RichText::new("Force stop ends every process of this app right now (like Android's Force stop).").weak());
                ui.horizontal_wrapped(|ui| {
                    if ui.add(egui::Button::new(RichText::new("Force stop").color(Color32::WHITE)).fill(Color32::from_rgb(190, 60, 60))).clicked() {
                        self.confirm = Some(Pending::ForceStop(key.to_string()));
                    }
                    if ui.add(egui::Button::new(RichText::new("Force stop & disable autostart").color(Color32::WHITE)).fill(Color32::from_rgb(150, 40, 40)))
                        .on_hover_text("Ends all of the app's processes, stops its services and sets them to Manual, and switches off every startup entry so it stays gone after a reboot.")
                        .clicked()
                    {
                        self.confirm = Some(Pending::ForceStopDisable(key.to_string()));
                    }
                    if let Some(p) = g.exe.as_ref().filter(|p| p.exists()) {
                        if ui.button("Open file location").clicked() {
                            elevation::reveal_in_explorer(p);
                        }
                    }
                });
            }
        });
    }

    fn confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.confirm else { return };
        let (title, body, ok_label) = match pending {
            Pending::Delete(id) => {
                let name = self.item(id).map(|i| i.name.clone()).unwrap_or_default();
                ("Delete startup entry?", format!("\"{name}\" will be removed permanently. The program itself is not uninstalled; it just won't start automatically."), "Delete")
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
                ("Force stop and disable autostart?", format!("\"{name}\" and any helper processes from its folder will be ended, and {related} startup entr{} will be switched off so it does not come back after a reboot. You can turn them back on from the Startup tab at any time.", if related == 1 { "y" } else { "ies" }), "Force stop & disable")
            }
        };

        let mut decision: Option<bool> = None;
        let modal = egui::Modal::new(Id::unique("confirm")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.heading(title);
            ui.add_space(6.0);
            ui.label(body);
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(RichText::new(ok_label).color(Color32::WHITE)).fill(Color32::from_rgb(190, 60, 60))).clicked() {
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
                self.execute(pending, ctx);
            }
            Some(false) => self.confirm = None,
            None => {}
        }
    }

    fn execute(&mut self, pending: Pending, ctx: &egui::Context) {
        match pending {
            Pending::Delete(id) => {
                if let Some(it) = self.item(&id).cloned() {
                    match sources::delete(&it) {
                        Ok(()) => {
                            self.items.retain(|i| i.id != id);
                            self.selected = None;
                            self.set_status(format!("Deleted {}", it.name), false);
                        }
                        Err(e) => self.set_status(format!("{}: {e}", it.name), true),
                    }
                }
            }
            Pending::ForceStop(k) => {
                if let Some(g) = self.group(&k).cloned() {
                    let r = processes::force_stop(&self.snap, &g);
                    self.set_status(format!("{}: {}", g.name, r.summary()), !r.errors.is_empty());
                }
            }
            Pending::ForceStopDisable(k) => {
                if let Some(g) = self.group(&k).cloned() {
                    let r = processes::force_stop_and_disable(&self.snap, &g, &self.items);
                    self.set_status(format!("{}: {}", g.name, r.summary()), !r.errors.is_empty());
                    self.start_scan(ctx);
                }
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let ctx = &ctx;
        self.poll();
        self.top_bar(ui);
        self.status_bar(ui);
        match self.tab {
            Tab::Startup => self.startup_tab(ui),
            Tab::Running => self.running_tab(ui),
        }
        self.confirm_dialog(ctx);
        if self.status.is_some() {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }
}

/// Background thread that refreshes the process snapshot every two seconds.
fn spawn_monitor(ctx: egui::Context) -> Receiver<Snapshot> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut mon = processes::Monitor::new();
        loop {
            let snap = mon.snapshot();
            if tx.send(snap).is_err() {
                break;
            }
            ctx.request_repaint();
            std::thread::sleep(Duration::from_secs(2));
        }
    });
    rx
}
