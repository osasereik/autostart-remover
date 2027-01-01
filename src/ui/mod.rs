//! Shared UI helpers and the colour tokens used across the tabs.

pub mod activity;
pub mod chart;
pub mod running;
pub mod settings;
pub mod startup;

use crate::fileinfo::Signature;
use eframe::egui::{self, Color32, RichText};

// Dark-surface tokens. Status colours are reserved for state and always appear
// next to a text label, never on their own.
pub const INK: Color32 = Color32::from_rgb(0xef, 0xef, 0xef);
pub const INK_2: Color32 = Color32::from_rgb(0x9c, 0x9c, 0x9c);
pub const GRID: Color32 = Color32::from_rgb(0x30, 0x30, 0x30);
pub const AXIS: Color32 = Color32::from_rgb(0x47, 0x47, 0x47);
pub const SERIES: Color32 = Color32::from_rgb(0x33, 0x8c, 0xed);
pub const GOOD: Color32 = Color32::from_rgb(0x0a, 0xac, 0x23);
pub const WARNING: Color32 = Color32::from_rgb(0xfb, 0xb3, 0x15);
pub const CRITICAL: Color32 = Color32::from_rgb(0xdc, 0x3c, 0x3d);
pub const DANGER_FILL: Color32 = Color32::from_rgb(0xb4, 0x36, 0x38);

/// Which column a table is sorted by, and in which direction.
#[derive(Clone, Copy)]
pub struct Sort<C> {
    pub col: C,
    pub asc: bool,
}

impl<C: PartialEq + Copy> Sort<C> {
    /// Click a header: flip direction if it's already the sort column, otherwise
    /// switch to it with the given default direction.
    pub fn click(&mut self, col: C, default_asc: bool) {
        if self.col == col {
            self.asc = !self.asc;
        } else {
            self.col = col;
            self.asc = default_asc;
        }
    }
}

/// Draw a clickable column header with a sort arrow; returns true when clicked.
pub fn sortable_header(ui: &mut egui::Ui, label: &str, active: bool, asc: bool) -> bool {
    let clicked = ui
        .add(egui::Button::new(RichText::new(label).strong()).frame(false).fill(Color32::TRANSPARENT))
        .on_hover_text("Click to sort")
        .clicked();
    if active {
        // Painted rather than typed: the bundled font has no arrow glyphs.
        let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
        let (c, w, h) = (rect.center(), 3.5, 2.5);
        let points = if asc {
            vec![egui::pos2(c.x, c.y - h), egui::pos2(c.x + w, c.y + h), egui::pos2(c.x - w, c.y + h)]
        } else {
            vec![egui::pos2(c.x - w, c.y - h), egui::pos2(c.x + w, c.y - h), egui::pos2(c.x, c.y + h)]
        };
        ui.painter().add(egui::Shape::convex_polygon(points, INK_2, egui::Stroke::NONE));
    }
    clicked
}

/// A small filled circle used as a status mark beside a text label.
pub fn dot(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

pub fn signature_color(sig: Signature) -> Color32 {
    match sig {
        Signature::Signed | Signature::Catalog | Signature::StorePackage => GOOD,
        Signature::Unsigned => WARNING,
        Signature::Invalid | Signature::Missing => CRITICAL,
    }
}

pub fn danger_button(label: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(label).color(Color32::WHITE)).fill(DANGER_FILL)
}

pub fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(title).strong());
}
