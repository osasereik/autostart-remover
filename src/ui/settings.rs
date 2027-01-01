//! The "Settings" tab.

use super::section;
use crate::app::{App, Pending};
use crate::elevation;
use crate::installer;
use crate::store::{self, StartMode};
use eframe::egui::{self, RichText};

impl App {
    pub fn settings_tab(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.set_max_width(720.0);
                let s = &mut self.settings;

                section(ui, "Background");
                ui.checkbox(&mut s.close_to_tray, "Keep running in the tray when the window is closed")
                    .on_hover_text("The watcher and memory alerts keep working. Quit from the tray icon's menu.");
                ui.horizontal(|ui| {
                    ui.label("Start with Windows:");
                    egui::ComboBox::from_id_salt("start_mode")
                        .selected_text(match s.start_mode {
                            StartMode::Off => "No",
                            StartMode::Normal => "Yes, in the tray",
                            StartMode::Elevated => "Yes, in the tray as administrator",
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut s.start_mode, StartMode::Off, "No");
                            ui.selectable_value(&mut s.start_mode, StartMode::Normal, "Yes, in the tray");
                            ui.selectable_value(&mut s.start_mode, StartMode::Elevated, "Yes, in the tray as administrator");
                        });
                });
                ui.label(
                    RichText::new("As administrator, the watcher can also switch all-users entries and services back off. Setting that up needs administrator rights once.")
                        .weak(),
                );

                ui.add_space(8.0);
                section(ui, "Watcher");
                ui.checkbox(&mut s.watch_enabled, "Watch startup entries in the background");
                ui.add_enabled_ui(s.watch_enabled, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Check every");
                        ui.add(egui::DragValue::new(&mut s.watch_interval_secs).range(30..=3600).suffix(" s"));
                    });
                    ui.checkbox(&mut s.notify_new, "Tell me when a new startup entry appears");
                    ui.checkbox(&mut s.auto_redisable, "Switch entries I disabled back off if they turn themselves on again")
                        .on_hover_text("Applies only to third-party entries you disabled in this app. Windows' own entries are never touched.");
                });
                ui.checkbox(&mut s.toasts, "Show Windows notifications");

                ui.add_space(8.0);
                section(ui, "Memory alerts");
                ui.horizontal(|ui| {
                    ui.checkbox(&mut s.mem_alert, "Alert when system memory use reaches");
                    ui.add_enabled(s.mem_alert, egui::DragValue::new(&mut s.mem_alert_percent).range(50..=99).suffix("%"));
                });
                ui.horizontal(|ui| {
                    ui.checkbox(&mut s.app_alert, "Alert when a single app uses more than");
                    ui.add_enabled(s.app_alert, egui::DragValue::new(&mut s.app_alert_mb).range(256..=65536).speed(16).suffix(" MB"));
                });

                ui.add_space(8.0);
                section(ui, "Delayed start");
                ui.horizontal(|ui| {
                    ui.label("\"Delay start\" waits");
                    ui.add(egui::DragValue::new(&mut s.delay_minutes).range(1..=60).suffix(" min"));
                    ui.label("after sign-in");
                });

                ui.add_space(8.0);
                section(ui, "Kept-disabled list");
                let blocked = self.blocklist_len();
                ui.horizontal(|ui| {
                    ui.label(format!("{blocked} entr{} kept disabled", if blocked == 1 { "y is" } else { "ies are" }));
                    if ui.add_enabled(blocked > 0, egui::Button::new("Forget all")).on_hover_text("Entries stay as they are now, but are no longer switched back off automatically.").clicked() {
                        self.clear_blocklist();
                        self.set_status("Kept-disabled list cleared", false);
                    }
                });

                ui.add_space(8.0);
                section(ui, "Install");
                let installed = installer::is_installed();
                if installer::running_installed() {
                    ui.label(format!("Installed in {}", installer::install_dir().display()));
                } else if installed {
                    ui.label(format!("An installed copy exists in {}. This window is a separate, portable copy.", installer::install_dir().display()));
                } else {
                    ui.label("Running as a portable copy. Installing copies it to your user profile, adds a Start Menu shortcut and lists it under Installed apps. No administrator rights needed.");
                }
                ui.horizontal(|ui| {
                    if !installer::running_installed() {
                        let label = if installed { "Update the installed copy" } else { "Install for this user" };
                        if ui.button(label).clicked() {
                            match installer::install() {
                                Ok(p) => self.set_status(format!("Installed to {}. Find it in the Start Menu.", p.display()), false),
                                Err(e) => self.set_status(e, true),
                            }
                        }
                    }
                    if installed && ui.button("Uninstall").clicked() {
                        self.confirm = Some(Pending::Uninstall);
                    }
                    if ui.button("Open data folder").on_hover_text("Settings, history and delete backups are stored here.").clicked() {
                        let dir = store::data_dir();
                        let _ = std::fs::create_dir_all(&dir);
                        elevation::shell_open(&dir.display().to_string(), None);
                    }
                });
                ui.add_space(8.0);
                ui.label(RichText::new(format!("Autostart Manager {}", env!("CARGO_PKG_VERSION"))).weak());
            });
        });
    }
}
