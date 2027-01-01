//! The "Activity" tab: alerts raised this session and the persistent change
//! history with one-click undo.

use super::{dot, section, CRITICAL, GOOD, WARNING};
use crate::app::{AlertKind, App, Pending};
use eframe::egui::{self, Align, Layout, RichText};
use egui_extras::{Column, TableBuilder};

impl App {
    pub fn activity_tab(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                section(ui, "Alerts this session");
                if !self.alerts.is_empty() && ui.small_button("Clear alerts").clicked() {
                    self.alerts.clear();
                }
            });
            if self.alerts.is_empty() {
                ui.label(RichText::new("Nothing yet. New startup entries, entries that switch themselves back on and memory warnings show up here.").weak());
            } else {
                egui::ScrollArea::vertical().id_salt("alerts").max_height(170.0).show(ui, |ui| {
                    for a in self.alerts.iter().rev() {
                        ui.horizontal_wrapped(|ui| {
                            let (color, kind) = match a.kind {
                                AlertKind::Info => (GOOD, "Info"),
                                AlertKind::Warning => (WARNING, "Warning"),
                                AlertKind::Error => (CRITICAL, "Problem"),
                            };
                            dot(ui, color);
                            ui.label(RichText::new(kind).weak());
                            ui.label(RichText::new(&a.time).weak());
                            ui.strong(&a.title);
                            ui.label(&a.text);
                        });
                    }
                });
            }

            ui.add_space(6.0);
            ui.separator();
            ui.horizontal(|ui| {
                section(ui, "History");
                ui.label(RichText::new(format!("{} changes, newest first", self.history.entries.len())).weak());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !self.history.entries.is_empty() && ui.small_button("Clear history").clicked() {
                        self.confirm = Some(Pending::ClearHistory);
                    }
                });
            });
            if self.history.entries.is_empty() {
                ui.label(RichText::new("Every change this app makes is listed here so you can undo it.").weak());
                return;
            }

            let mut undo: Option<u64> = None;
            let entries = &self.history.entries;
            let n = entries.len();
            // Otherwise a click on a row's text starts a text selection instead of
            // selecting the row.
            ui.style_mut().interaction.selectable_labels = false;
            TableBuilder::new(ui)
                .id_salt("history_table")
                .striped(true)
                .resizable(true)
                .cell_layout(Layout::left_to_right(Align::Center))
                .column(Column::initial(140.0).at_least(110.0))
                .column(Column::initial(120.0).at_least(90.0))
                .column(Column::initial(260.0).at_least(120.0).clip(true))
                .column(Column::initial(90.0).at_least(70.0).clip(true))
                .column(Column::remainder().at_least(120.0).clip(true))
                .column(Column::exact(86.0))
                .header(24.0, |mut h| {
                    for title in ["When", "Action", "Entry", "Source", "Note", ""] {
                        h.col(|ui| {
                            ui.strong(title);
                        });
                    }
                })
                .body(|body| {
                    body.rows(24.0, n, |mut row| {
                        let e = &entries[n - 1 - row.index()];
                        let tied_to_entry = !e.item.id.is_empty();
                        row.col(|ui| {
                            ui.label(RichText::new(&e.time).weak());
                        });
                        row.col(|ui| {
                            ui.label(e.action.label());
                        });
                        row.col(|ui| {
                            ui.add(egui::Label::new(&e.item.name).truncate()).on_hover_text(&e.item.command);
                        });
                        row.col(|ui| {
                            if tied_to_entry {
                                ui.label(e.item.source.short());
                            }
                        });
                        row.col(|ui| {
                            ui.add(egui::Label::new(RichText::new(&e.note).weak()).truncate()).on_hover_text(&e.note);
                        });
                        row.col(|ui| {
                            if e.undone {
                                ui.label(RichText::new("Undone").weak());
                            } else if tied_to_entry && e.action.can_undo() && ui.small_button("Undo").clicked() {
                                undo = Some(e.seq);
                            }
                        });
                    });
                });
            if let Some(seq) = undo {
                self.undo(seq);
            }
        });
    }
}
