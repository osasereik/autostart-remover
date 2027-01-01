//! The "Startup items" tab: the table of everything that starts with Windows, the
//! details panel for one entry and the bulk panel for several.

use super::{danger_button, dot, section, signature_color, sortable_header, INK_2, WARNING};
use crate::app::{App, Pending, StartupCol};
use crate::elevation;
use crate::model::{Source, StartupItem};
use crate::processes;
use crate::sources::scheduled_tasks;
use eframe::egui::{self, Align, Layout, RichText};
use egui_extras::{Column, TableBuilder};

const ICON: egui::Vec2 = egui::vec2(16.0, 16.0);

impl App {
    fn publisher_text(&self, it: &StartupItem) -> String {
        match self.file(it.exe_path.as_ref()) {
            Some(f) => match &f.info {
                Some(info) if !info.company.is_empty() => info.company.clone(),
                Some(info) => info.signature.label().to_string(),
                None => String::new(),
            },
            None => String::new(),
        }
    }

    /// Indices into `self.items` after filters, in display order.
    pub fn visible_items(&self) -> Vec<usize> {
        let needle = self.search.trim().to_lowercase();
        let st = &self.settings;
        let mut v: Vec<usize> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, it)| {
                (st.show_windows || !it.is_windows)
                    && st.source_filter.map_or(true, |s| s == it.source)
                    && (needle.is_empty() || it.matches(&needle))
                    && (!st.attention_only || self.needs_attention(it))
            })
            .map(|(i, _)| i)
            .collect();
        let s = self.startup_sort;
        let publishers: Vec<String> = if s.col == StartupCol::Publisher {
            self.items.iter().map(|it| self.publisher_text(it).to_lowercase()).collect()
        } else {
            Vec::new()
        };
        v.sort_by(|&ia, &ib| {
            let (a, b) = (&self.items[ia], &self.items[ib]);
            let ord = match s.col {
                // Ascending "On" puts enabled entries first.
                StartupCol::On => b.enabled.cmp(&a.enabled),
                StartupCol::Name => std::cmp::Ordering::Equal,
                StartupCol::Publisher => publishers[ia].cmp(&publishers[ib]),
                StartupCol::Source => a.source.short().cmp(b.source.short()),
                StartupCol::Scope => a.scope.label().cmp(b.scope.label()),
                StartupCol::Command => a.command.to_lowercase().cmp(&b.command.to_lowercase()),
            };
            let ord = ord.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
            if s.asc { ord } else { ord.reverse() }
        });
        v
    }

    fn click_row(&mut self, id: String, modifiers: egui::Modifiers, visible: &[usize]) {
        if modifiers.shift {
            let pos = |wanted: &str| visible.iter().position(|&i| self.items[i].id == wanted);
            if let (Some(a), Some(b)) = (self.anchor.as_deref().and_then(pos), pos(&id)) {
                let (lo, hi) = (a.min(b), a.max(b));
                self.selection = visible[lo..=hi].iter().map(|&i| self.items[i].id.clone()).collect();
                return;
            }
        }
        if modifiers.command {
            if let Some(p) = self.selection.iter().position(|s| *s == id) {
                self.selection.remove(p);
            } else {
                self.selection.push(id.clone());
            }
            self.anchor = Some(id);
            return;
        }
        // A plain click selects just this row; clicking the only selected row closes it.
        if self.selection.len() == 1 && self.selection[0] == id {
            self.selection.clear();
            self.anchor = None;
        } else {
            self.selection = vec![id.clone()];
            self.anchor = Some(id);
        }
    }

    pub fn startup_tab(&mut self, ui: &mut egui::Ui) {
        match self.selection.len() {
            0 => {}
            1 => {
                let id = self.selection[0].clone();
                egui::Panel::right("details")
                    .resizable(true)
                    .default_size(380.0)
                    .min_size(280.0)
                    .show(ui, |ui| self.item_details(ui, &id));
            }
            _ => {
                egui::Panel::right("bulk")
                    .resizable(true)
                    .default_size(340.0)
                    .min_size(260.0)
                    .show(ui, |ui| self.bulk_panel(ui));
            }
        }

        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let scanning = self.scanner.is_busy();
                if ui.add_enabled(!scanning, egui::Button::new("Refresh")).clicked() {
                    self.request_scan();
                }
                ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search name, command or location").desired_width(240.0));
                egui::ComboBox::from_id_salt("source_filter")
                    .selected_text(crate::app::source_filter_label(self.settings.source_filter))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.settings.source_filter, None, "All sources");
                        for s in Source::ALL {
                            ui.selectable_value(&mut self.settings.source_filter, Some(s), s.label());
                        }
                    });
                ui.checkbox(&mut self.settings.show_windows, "Show Windows / Microsoft items")
                    .on_hover_text("Microsoft scheduled tasks, Windows services and drivers are hidden by default. Turning them off can break Windows features.");
                ui.checkbox(&mut self.settings.attention_only, "Needs attention only")
                    .on_hover_text("Only entries that are unsigned, have a broken signature, point at a missing file, or sit in an unusual startup location.");
                if scanning {
                    ui.spinner();
                    ui.label(RichText::new("Scanning").color(INK_2));
                }
            });

            let visible = self.visible_items();
            let enabled_count = visible.iter().filter(|&&i| self.items[i].enabled).count();
            let attention = visible.iter().filter(|&&i| self.needs_attention(&self.items[i])).count();
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "{} shown, {} enabled, {} hidden by filters",
                        visible.len(),
                        enabled_count,
                        self.items.len() - visible.len()
                    ))
                    .weak(),
                );
                if attention > 0 {
                    dot(ui, WARNING);
                    ui.label(RichText::new(format!("{attention} need attention")).weak());
                }
                ui.label(RichText::new("Ctrl or Shift click selects several rows").weak());
            });
            ui.separator();

            let mut toggle: Option<(String, bool)> = None;
            let mut clicked: Option<(String, egui::Modifiers)> = None;
            let mut header_click: Option<StartupCol> = None;
            {
                let this = &*self;
                let sort = this.startup_sort;
                // Otherwise a click on a row's text starts a text selection instead of
                // selecting the row.
                ui.style_mut().interaction.selectable_labels = false;
                TableBuilder::new(ui)
                    .id_salt("startup_table")
                    .striped(true)
                    .resizable(true)
                    .sense(egui::Sense::click())
                    .cell_layout(Layout::left_to_right(Align::Center))
                    .column(Column::exact(44.0))
                    .column(Column::initial(240.0).at_least(120.0).clip(true))
                    .column(Column::initial(170.0).at_least(90.0).clip(true))
                    .column(Column::initial(100.0).at_least(70.0).clip(true))
                    .column(Column::initial(95.0).at_least(70.0).clip(true))
                    .column(Column::remainder().at_least(140.0).clip(true))
                    .header(24.0, |mut h| {
                        for col in [
                            StartupCol::On,
                            StartupCol::Name,
                            StartupCol::Publisher,
                            StartupCol::Source,
                            StartupCol::Scope,
                            StartupCol::Command,
                        ] {
                            h.col(|ui| {
                                if sortable_header(ui, col.name(), sort.col == col, sort.asc) {
                                    header_click = Some(col);
                                }
                            });
                        }
                    })
                    .body(|body| {
                        body.rows(24.0, visible.len(), |mut row| {
                            let it = &this.items[visible[row.index()]];
                            let file = this.file(it.exe_path.as_ref());
                            row.set_selected(this.selection.iter().any(|s| *s == it.id));
                            row.col(|ui| {
                                let mut on = it.enabled;
                                let resp = ui.add_enabled(it.can_toggle, egui::Checkbox::without_text(&mut on));
                                if resp.changed() {
                                    toggle = Some((it.id.clone(), on));
                                }
                                if !it.can_toggle {
                                    let tip = match it.source {
                                        Source::Service => "Protected by Windows and cannot be changed here. Select the row for why.",
                                        Source::RegistryRunOnce => "Runs only once; delete it instead of disabling.",
                                        Source::Driver => "Drivers are listed for visibility only.",
                                        _ => "This entry cannot be switched off here. Select the row for details.",
                                    };
                                    resp.on_hover_text(tip);
                                }
                            });
                            row.col(|ui| {
                                match file.and_then(|f| f.texture.as_ref()) {
                                    Some(tex) => {
                                        ui.image((tex.id(), ICON));
                                    }
                                    None => {
                                        ui.allocate_exact_size(ICON, egui::Sense::hover());
                                    }
                                }
                                if it.suspicious {
                                    dot(ui, WARNING);
                                }
                                let mut text = RichText::new(&it.name);
                                if !it.enabled {
                                    text = text.weak();
                                }
                                let label = ui.add(egui::Label::new(text).truncate());
                                if it.suspicious {
                                    label.on_hover_text("Unusual startup location. Select the row for details.");
                                }
                            });
                            row.col(|ui| {
                                if let Some(info) = file.and_then(|f| f.info.as_ref()) {
                                    dot(ui, signature_color(info.signature));
                                    let text = if info.company.is_empty() { info.signature.label() } else { info.company.as_str() };
                                    ui.add(egui::Label::new(text).truncate()).on_hover_text(format!(
                                        "{}\n{}",
                                        info.signature.label(),
                                        if info.description.is_empty() { "No file description" } else { info.description.as_str() }
                                    ));
                                }
                            });
                            row.col(|ui| {
                                ui.add(egui::Label::new(it.source.short()).truncate()).on_hover_text(it.source.label());
                            });
                            row.col(|ui| {
                                ui.add(egui::Label::new(it.scope.label()).truncate());
                            });
                            row.col(|ui| {
                                ui.add(egui::Label::new(RichText::new(&it.command).weak()).truncate()).on_hover_text(&it.command);
                            });
                            if row.response().clicked() {
                                clicked = Some((it.id.clone(), ui_modifiers(&row.response())));
                            }
                        });
                    });
            }

            if let Some(col) = header_click {
                self.startup_sort.click(col, true);
            }
            if let Some((id, modifiers)) = clicked {
                self.click_row(id, modifiers, &visible);
            }
            if let Some((id, on)) = toggle {
                self.toggle_item(&id, on);
            }
        });
    }

    fn bulk_panel(&mut self, ui: &mut egui::Ui) {
        let ids = self.selection.clone();
        let picked: Vec<StartupItem> = ids.iter().filter_map(|id| self.item(id).cloned()).collect();
        let can_disable = picked.iter().filter(|i| i.can_toggle && i.enabled).count();
        let can_enable = picked.iter().filter(|i| i.can_toggle && !i.enabled).count();
        let can_delete = picked.iter().filter(|i| i.can_delete).count();

        ui.add_space(6.0);
        ui.heading(format!("{} entries selected", picked.len()));
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(can_disable > 0, egui::Button::new(format!("Disable {can_disable}"))).clicked() {
                self.set_many_enabled(&ids, false);
            }
            if ui.add_enabled(can_enable > 0, egui::Button::new(format!("Enable {can_enable}"))).clicked() {
                self.set_many_enabled(&ids, true);
            }
            if ui.add_enabled(can_delete > 0, danger_button(&format!("Delete {can_delete}"))).clicked() {
                let deletable = picked.iter().filter(|i| i.can_delete).map(|i| i.id.clone()).collect();
                self.confirm = Some(Pending::Delete(deletable));
            }
            if ui.button("Clear selection").clicked() {
                self.selection.clear();
                self.anchor = None;
            }
        });
        let locked = picked.iter().filter(|i| !i.can_toggle).count();
        if locked > 0 {
            ui.label(RichText::new(format!("{locked} of them cannot be switched on or off and will be skipped.")).weak());
        }
        ui.separator();
        egui::ScrollArea::vertical().show(ui, |ui| {
            for it in &picked {
                ui.horizontal(|ui| {
                    ui.label(if it.enabled { "On " } else { "Off" });
                    ui.add(egui::Label::new(&it.name).truncate());
                });
            }
        });
    }

    fn item_details(&mut self, ui: &mut egui::Ui, id: &str) {
        let Some(it) = self.item(id).cloned() else { return };
        let info = self.file_info(it.exe_path.as_ref()).cloned();
        let texture = self.file(it.exe_path.as_ref()).and_then(|f| f.texture.clone());

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if let Some(tex) = &texture {
                ui.image((tex.id(), egui::vec2(24.0, 24.0)));
            }
            ui.add(egui::Label::new(RichText::new(&it.name).heading()).truncate());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("Close").clicked() {
                    self.selection.clear();
                }
            });
        });
        ui.label(RichText::new(format!("{}, {}", it.source.label(), it.scope.label())).weak());
        ui.separator();

        egui::ScrollArea::vertical().show(ui, |ui| {
            section(ui, "Status");
            let delay_task = self.delay_task_for(&it.id);
            if let Some(task) = &delay_task {
                ui.label(format!("Delayed: started by the task \"{}\" a few minutes after sign-in", task.name));
            } else if it.enabled {
                ui.label("Enabled: starts with Windows");
            } else if self.is_blocked(&it) {
                ui.label("Disabled, and kept disabled if it switches itself back on");
            } else {
                ui.label("Disabled");
            }
            if it.suspicious {
                ui.horizontal_wrapped(|ui| {
                    dot(ui, WARNING);
                    ui.label("Unusual startup location. Legitimate software rarely uses it, so check that you recognise this entry.");
                });
            }

            if let Some(info) = &info {
                section(ui, "Publisher");
                if !info.company.is_empty() {
                    ui.label(&info.company);
                }
                if !info.description.is_empty() {
                    ui.label(RichText::new(&info.description).weak());
                }
                ui.horizontal(|ui| {
                    dot(ui, signature_color(info.signature));
                    ui.label(info.signature.label());
                });
            }

            section(ui, "Command");
            ui.add(egui::Label::new(RichText::new(&it.command).monospace()).wrap());

            section(ui, "Location");
            ui.add(egui::Label::new(RichText::new(&it.location).monospace()).wrap());

            if !it.details.is_empty() {
                section(ui, "Details");
                ui.add(egui::Label::new(&it.details).wrap());
            }

            if let Some(p) = &it.exe_path {
                section(ui, "Executable");
                ui.add(egui::Label::new(RichText::new(p.display().to_string()).monospace()).wrap());
            }

            ui.add_space(6.0);
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if it.can_toggle && delay_task.is_none() {
                    let label = if it.enabled { "Disable" } else { "Enable" };
                    if ui.button(label).clicked() {
                        self.toggle_item(id, !it.enabled);
                    }
                }

                // Delay: only for ordinary per-logon launchers that are currently on.
                let delayable = matches!(it.source, Source::RegistryRun | Source::StartupFolder)
                    && it.can_toggle
                    && it.enabled
                    && !it.is_windows
                    && delay_task.is_none();
                if delayable {
                    let minutes = self.settings.delay_minutes;
                    if ui
                        .button(format!("Delay start by {minutes} min"))
                        .on_hover_text("Stops it launching at sign-in and starts it a few minutes later instead, so sign-in is faster. The delay length is set in Settings.")
                        .clicked()
                    {
                        self.delay_item(id);
                    }
                }
                if let Some(task) = &delay_task {
                    if ui.button("Remove delay").clicked() {
                        self.remove_delay(&task.id);
                    }
                }
                if scheduled_tasks::delay_origin(&it).is_some() && scheduled_tasks::is_managed(&it.location) {
                    if ui.button("Remove delay").on_hover_text("Deletes this task and lets the original entry start normally again.").clicked() {
                        self.remove_delay(id);
                    }
                }

                if it.source == Source::Service && it.can_toggle {
                    self.refresh_services();
                    let running = self
                        .services_by_pid
                        .values()
                        .flatten()
                        .any(|s| s.name.eq_ignore_ascii_case(&it.location));
                    if running {
                        if ui.button("Stop service").clicked() {
                            self.service_control(&it.location, &it.name, false);
                        }
                    } else if ui.button("Start service").clicked() {
                        self.service_control(&it.location, &it.name, true);
                    }
                }

                if let Some(exe) = it.exe_path.as_ref().filter(|_| !it.is_windows) {
                    let siblings: Vec<String> = processes::related_to_exe(exe, &self.items)
                        .into_iter()
                        .filter(|o| o.can_toggle && o.enabled && !o.is_windows)
                        .map(|o| o.id.clone())
                        .collect();
                    if siblings.len() > 1
                        && ui
                            .button(format!("Disable all {} entries from this app", siblings.len()))
                            .on_hover_text("Switches off every startup entry, task and service that points into this app's folder.")
                            .clicked()
                    {
                        self.set_many_enabled(&siblings, false);
                    }
                }

                if let Some(p) = it.exe_path.as_ref().filter(|p| p.exists()) {
                    if ui.button("Open file location").clicked() {
                        elevation::reveal_in_explorer(p);
                    }
                }
                match it.source {
                    Source::RegistryRun | Source::RegistryRunOnce | Source::PolicyRun | Source::ActiveSetup | Source::SystemHook => {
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
                    Source::Service | Source::Driver => {
                        if ui.button("Open Services").clicked() {
                            elevation::shell_open("services.msc", None);
                        }
                    }
                    Source::StoreApp => {
                        if ui.button("Open Startup settings").clicked() {
                            elevation::shell_open("ms-settings:startupapps", None);
                        }
                    }
                    Source::Wmi => {}
                }
                if ui.button("Copy command").clicked() {
                    ui.ctx().copy_text(it.command.clone());
                }
                if it.can_delete && ui.add(danger_button("Delete entry")).clicked() {
                    self.confirm = Some(Pending::Delete(vec![id.to_string()]));
                }
            });
        });
    }

    /// The delayed-start task standing in for the entry with this id, if any.
    pub fn delay_task_for(&self, id: &str) -> Option<StartupItem> {
        self.items
            .iter()
            .find(|t| {
                t.source == Source::ScheduledTask
                    && scheduled_tasks::is_managed(&t.location)
                    && scheduled_tasks::delay_origin(t).as_deref() == Some(id)
            })
            .cloned()
    }
}

/// Modifier keys held when a row was clicked.
fn ui_modifiers(response: &egui::Response) -> egui::Modifiers {
    response.ctx.input(|i| i.modifiers)
}
