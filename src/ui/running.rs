//! The "Running apps & memory" tab: system memory, the per-app table, and a details
//! panel with a memory chart, per-process controls and the services in each process.

use super::chart::{LineChart, Point};
use super::{danger_button, dot, section, signature_color, sortable_header, CRITICAL, GOOD, INK_2, SERIES, WARNING};
use crate::app::{App, AppCol, Pending, HISTORY_SECS};
use crate::elevation;
use crate::processes::{self, AppGroup};
use eframe::egui::{self, Align, Layout, RichText};
use egui_extras::{Column, TableBuilder};
use std::time::Instant;

const ICON: egui::Vec2 = egui::vec2(16.0, 16.0);

const MB: f64 = 1024.0 * 1024.0;
const GB: f64 = MB * 1024.0;

impl App {
    fn app_publisher(&self, g: &AppGroup) -> String {
        self.file_info(g.exe.as_ref())
            .map(|i| if i.company.is_empty() { i.signature.label().to_string() } else { i.company.clone() })
            .unwrap_or_default()
    }

    fn visible_groups(&self) -> Vec<usize> {
        let needle = self.proc_search.trim().to_lowercase();
        let mut v: Vec<usize> = self
            .snap
            .groups
            .iter()
            .enumerate()
            .filter(|(_, g)| {
                (self.settings.show_windows_procs || !g.is_windows)
                    && (needle.is_empty() || g.name.to_lowercase().contains(&needle) || g.key.contains(&needle))
            })
            .map(|(i, _)| i)
            .collect();
        let s = self.app_sort;
        let publishers: Vec<String> = if s.col == AppCol::Publisher {
            self.snap.groups.iter().map(|g| self.app_publisher(g).to_lowercase()).collect()
        } else {
            Vec::new()
        };
        v.sort_by(|&ia, &ib| {
            let (a, b) = (&self.snap.groups[ia], &self.snap.groups[ib]);
            let ord = match s.col {
                AppCol::App => std::cmp::Ordering::Equal,
                AppCol::Publisher => publishers[ia].cmp(&publishers[ib]),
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

    pub fn running_tab(&mut self, ui: &mut egui::Ui) {
        let sel = self.selected_app.clone();
        if let Some(key) = sel.as_deref() {
            if self.group(key).is_some() {
                egui::Panel::right("app_details")
                    .resizable(true)
                    .default_size(430.0)
                    .min_size(320.0)
                    .show(ui, |ui| self.app_details(ui, key));
            }
        }

        egui::CentralPanel::default().show(ui, |ui| {
            let snap = &self.snap;
            let frac = if snap.total_memory > 0 { snap.used_memory as f64 / snap.total_memory as f64 } else { 0.0 };
            // Status colour always comes with the words that say what it means.
            let (state_color, state) = if frac > 0.9 {
                (CRITICAL, "Very high")
            } else if frac > 0.75 {
                (WARNING, "High")
            } else {
                (GOOD, "Normal")
            };
            ui.horizontal_wrapped(|ui| {
                ui.strong("System memory");
                ui.label(format!(
                    "{} of {} used ({:.0}%), {} available",
                    processes::fmt_bytes(snap.used_memory),
                    processes::fmt_bytes(snap.total_memory),
                    frac * 100.0,
                    processes::fmt_bytes(snap.available_memory)
                ));
                dot(ui, state_color);
                ui.label(state);
                ui.label(RichText::new(format!("{} processes in {} apps", snap.process_count, snap.groups.len())).weak());
            });
            ui.add(egui::ProgressBar::new(frac as f32).fill(SERIES).desired_height(10.0));

            let now = Instant::now();
            let points: Vec<Point> = self
                .sys_hist
                .iter()
                .map(|(t, v)| Point { secs_ago: now.duration_since(*t).as_secs_f32(), value: *v })
                .collect();
            let limit_label = format!("Alert at {}%", self.settings.mem_alert_percent);
            ui.label(RichText::new("Memory in use, last 5 minutes (% of installed memory)").color(INK_2).small());
            LineChart {
                points: &points,
                window_secs: HISTORY_SECS,
                y_max: Some(100.0),
                height: 96.0,
                format: &|v| format!("{v:.0}%"),
                limit: self.settings.mem_alert.then_some((self.settings.mem_alert_percent as f64, limit_label.as_str())),
            }
            .show(ui);
            ui.add_space(4.0);

            ui.horizontal_wrapped(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.proc_search).hint_text("Search running apps").desired_width(240.0));
                ui.checkbox(&mut self.settings.show_windows_procs, "Show Windows processes");
                ui.label(RichText::new("Click an app for its memory history, processes, services and Force stop.").weak());
            });
            ui.separator();

            let visible = self.visible_groups();
            let mut clicked: Option<String> = None;
            let mut header_click: Option<AppCol> = None;
            {
                let this = &*self;
                let groups = &this.snap.groups;
                let sort = this.app_sort;
                // Otherwise a click on a row's text starts a text selection instead of
                // selecting the row.
                ui.style_mut().interaction.selectable_labels = false;
                TableBuilder::new(ui)
                    .id_salt("running_table")
                    .striped(true)
                    .resizable(true)
                    .sense(egui::Sense::click())
                    .cell_layout(Layout::left_to_right(Align::Center))
                    .column(Column::initial(240.0).at_least(120.0).clip(true))
                    .column(Column::initial(170.0).at_least(90.0).clip(true))
                    .column(Column::initial(80.0).at_least(60.0))
                    .column(Column::initial(100.0).at_least(80.0))
                    .column(Column::initial(64.0).at_least(50.0))
                    .column(Column::remainder().at_least(140.0).clip(true))
                    .header(24.0, |mut h| {
                        for col in [AppCol::App, AppCol::Publisher, AppCol::Processes, AppCol::Memory, AppCol::Cpu, AppCol::Path] {
                            h.col(|ui| {
                                if sortable_header(ui, col.name(), sort.col == col, sort.asc) {
                                    header_click = Some(col);
                                }
                            });
                        }
                    })
                    .body(|body| {
                        body.rows(24.0, visible.len(), |mut row| {
                            let g = &groups[visible[row.index()]];
                            let file = this.file(g.exe.as_ref());
                            row.set_selected(this.selected_app.as_deref() == Some(g.key.as_str()));
                            row.col(|ui| {
                                match file.and_then(|f| f.texture.as_ref()) {
                                    Some(tex) => {
                                        ui.image((tex.id(), ICON));
                                    }
                                    None => {
                                        ui.allocate_exact_size(ICON, egui::Sense::hover());
                                    }
                                }
                                let mut t = RichText::new(&g.name);
                                if g.protected {
                                    t = t.weak();
                                }
                                ui.add(egui::Label::new(t).truncate());
                            });
                            row.col(|ui| {
                                if let Some(info) = file.and_then(|f| f.info.as_ref()) {
                                    dot(ui, signature_color(info.signature));
                                    let text = if info.company.is_empty() { info.signature.label() } else { info.company.as_str() };
                                    ui.add(egui::Label::new(text).truncate()).on_hover_text(info.signature.label());
                                }
                            });
                            row.col(|ui| {
                                ui.label(g.pids.len().to_string());
                            });
                            row.col(|ui| {
                                ui.label(processes::fmt_bytes(g.memory));
                            });
                            row.col(|ui| {
                                ui.label(format!("{:.1}%", g.cpu));
                            });
                            row.col(|ui| {
                                let p = g.exe.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
                                ui.add(egui::Label::new(RichText::new(&p).weak()).truncate()).on_hover_text(&p);
                            });
                            if row.response().clicked() {
                                clicked = Some(g.key.clone());
                            }
                        });
                    });
            }

            if let Some(col) = header_click {
                // Text columns default to A to Z; number columns to largest first,
                // which is what you want when hunting a memory or CPU hog.
                let default_asc = matches!(col, AppCol::App | AppCol::Publisher | AppCol::Path);
                self.app_sort.click(col, default_asc);
            }
            if let Some(key) = clicked {
                self.selected_app = if self.selected_app.as_deref() == Some(key.as_str()) { None } else { Some(key) };
            }
        });
    }

    fn app_details(&mut self, ui: &mut egui::Ui, key: &str) {
        let Some(g) = self.group(key).cloned() else { return };
        let info = self.file_info(g.exe.as_ref()).cloned();
        let texture = self.file(g.exe.as_ref()).and_then(|f| f.texture.clone());
        self.refresh_services();

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if let Some(tex) = &texture {
                ui.image((tex.id(), egui::vec2(24.0, 24.0)));
            }
            ui.add(egui::Label::new(RichText::new(&g.name).heading()).truncate());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("Close").clicked() {
                    self.selected_app = None;
                }
            });
        });
        ui.label(
            RichText::new(format!(
                "{} in {} process{}, {:.1}% CPU",
                processes::fmt_bytes(g.memory),
                g.pids.len(),
                if g.pids.len() == 1 { "" } else { "es" },
                g.cpu
            ))
            .weak(),
        );
        if let Some(info) = &info {
            ui.horizontal(|ui| {
                dot(ui, signature_color(info.signature));
                let who = if info.company.is_empty() { "Unknown publisher" } else { info.company.as_str() };
                ui.label(format!("{who} ({})", info.signature.label()));
            });
        }
        ui.separator();

        egui::ScrollArea::vertical().show(ui, |ui| {
            let now = Instant::now();
            // Chart in whole units (MB or GB) so the axis tops out at a tidy number.
            let history = self.app_hist.get(key);
            let peak = history.and_then(|h| h.iter().map(|(_, v)| *v).max()).unwrap_or(0) as f64;
            let (unit, unit_name) = if peak >= GB { (GB, "GB") } else { (MB, "MB") };
            let points: Vec<Point> = history
                .map(|h| h.iter().map(|(t, v)| Point { secs_ago: now.duration_since(*t).as_secs_f32(), value: *v as f64 / unit }).collect())
                .unwrap_or_default();
            let format = |v: f64| if unit == GB { format!("{v:.2} GB") } else { format!("{v:.0} MB") };
            ui.label(RichText::new(format!("Memory used by this app, last 5 minutes ({unit_name})")).color(INK_2).small());
            LineChart { points: &points, window_secs: HISTORY_SECS, y_max: None, height: 120.0, format: &format, limit: None }.show(ui);
            ui.add_space(4.0);

            if g.protected {
                ui.label("This is a critical Windows process. Ending it would crash or sign out Windows, so its controls are switched off.");
            } else {
                ui.horizontal_wrapped(|ui| {
                    if ui.add(danger_button("Force stop")).on_hover_text("End every process of this app now.").clicked() {
                        self.confirm = Some(Pending::ForceStop(key.to_string()));
                    }
                    if ui
                        .add(danger_button("Force stop & disable autostart"))
                        .on_hover_text("End the app, stop its services and switch off everything that would start it again.")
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

            section(ui, "Processes");
            let mut procs: Vec<(u32, String, u64, f32)> = self
                .snap
                .procs
                .iter()
                .filter(|p| g.pids.contains(&p.pid))
                .map(|p| (p.pid, p.name.clone(), p.memory, p.cpu))
                .collect();
            procs.sort_by(|a, b| b.2.cmp(&a.2));
            for (pid, name, memory, cpu) in procs {
                let frozen = self.suspended.contains(&pid);
                ui.horizontal(|ui| {
                    ui.label(format!("{name}  PID {pid}"));
                    ui.label(RichText::new(format!("{}, {cpu:.1}% CPU", processes::fmt_bytes(memory))).weak());
                    if frozen {
                        dot(ui, WARNING);
                        ui.label("Suspended");
                    }
                });
                if !g.protected {
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        if ui.small_button("End").clicked() {
                            self.confirm = Some(Pending::KillPid(pid, name.clone()));
                        }
                        let label = if frozen { "Resume" } else { "Suspend" };
                        if ui
                            .small_button(label)
                            .on_hover_text("Suspending freezes the process without closing it: it keeps its memory but uses no CPU until resumed.")
                            .clicked()
                        {
                            match processes::set_suspended(pid, !frozen) {
                                Ok(()) => {
                                    if frozen {
                                        self.suspended.remove(&pid);
                                    } else {
                                        self.suspended.insert(pid);
                                    }
                                    self.set_status(format!("{} {name} (PID {pid})", if frozen { "Resumed" } else { "Suspended" }), false);
                                }
                                Err(e) => self.set_status(e, true),
                            }
                        }
                    });
                }
                let hosted = self.services_by_pid.get(&pid).cloned().unwrap_or_default();
                for svc in hosted {
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.label(RichText::new("Service").weak());
                        ui.add(egui::Label::new(&svc.display).truncate()).on_hover_text(&svc.name);
                        if ui.small_button("Stop").on_hover_text("Stop this service now. It may start again if something asks for it or at next boot.").clicked() {
                            self.service_control(&svc.name, &svc.display, false);
                        }
                    });
                }
            }

            let related: Vec<(String, String, bool)> = processes::related_startup_items(&g, &self.items)
                .into_iter()
                .map(|i| (i.id.clone(), format!("{} ({})", i.name, i.source.short()), i.enabled))
                .collect();
            section(ui, "Startup entries for this app");
            if related.is_empty() {
                ui.label(RichText::new("None found. It was started by you or by another program.").weak());
            }
            // svchost alone hosts hundreds of services; keep the panel readable.
            const SHOWN: usize = 12;
            let extra = related.len().saturating_sub(SHOWN);
            for (id, label, enabled) in related.into_iter().take(SHOWN) {
                ui.horizontal(|ui| {
                    ui.label(if enabled { "On " } else { "Off" });
                    if ui.link(label).on_hover_text("Show on the Startup items tab").clicked() {
                        self.selection = vec![id.clone()];
                        self.anchor = Some(id);
                        self.search.clear();
                        // Only widen the filter when the entry would otherwise be hidden.
                        if self.item(&self.selection[0]).map_or(false, |i| i.is_windows) {
                            self.settings.show_windows = true;
                        }
                        self.settings.attention_only = false;
                        self.settings.source_filter = None;
                        self.tab = crate::app::Tab::Startup;
                    }
                });
            }
            if extra > 0 {
                ui.label(RichText::new(format!("and {extra} more. Search the Startup items tab to see them all.")).weak());
            }
        });
    }
}
