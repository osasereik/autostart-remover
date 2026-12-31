//! A single-series line chart of a value over the last few minutes.
//!
//! One hue, a 2px line, hairline grid, and the current value labelled at the line's
//! end, so no legend is needed. Hovering shows a crosshair and the exact reading.

use super::{AXIS, GRID, INK, INK_2, SERIES};
use eframe::egui::{self, pos2, Align2, FontId, Pos2, Sense, Stroke};

/// One reading: how many seconds ago it was taken, and its value.
#[derive(Clone, Copy)]
pub struct Point {
    pub secs_ago: f32,
    pub value: f64,
}

pub struct LineChart<'a> {
    pub points: &'a [Point],
    /// Width of the time axis in seconds.
    pub window_secs: f32,
    /// Top of the value axis. `None` scales to the data.
    pub y_max: Option<f64>,
    pub height: f32,
    pub format: &'a dyn Fn(f64) -> String,
    /// Optional threshold drawn as a labelled dashed line.
    pub limit: Option<(f64, &'a str)>,
}

impl LineChart<'_> {
    pub fn show(self, ui: &mut egui::Ui) {
        let width = ui.available_width().max(120.0);
        let (outer, response) = ui.allocate_exact_size(egui::vec2(width, self.height), Sense::hover());
        let painter = ui.painter_at(outer);
        let font = FontId::proportional(11.0);

        if self.points.len() < 2 {
            painter.text(outer.center(), Align2::CENTER_CENTER, "Collecting readings\u{2026}", font, INK_2);
            return;
        }

        let data_max = self.points.iter().map(|p| p.value).fold(0.0f64, f64::max);
        let y_max = self.y_max.unwrap_or_else(|| nice_ceiling(data_max)).max(f64::MIN_POSITIVE);

        // Leave room on the right for the end label and on the left for axis labels.
        let last = self.points.last().unwrap();
        let end_label = (self.format)(last.value);
        let top_label = (self.format)(y_max);
        let right_pad = 8.0 + end_label.len() as f32 * 6.2;
        let left_pad = 6.0 + top_label.len() as f32 * 6.2;
        let plot = egui::Rect::from_min_max(
            pos2(outer.left() + left_pad, outer.top() + 8.0),
            pos2(outer.right() - right_pad, outer.bottom() - 16.0),
        );
        if plot.width() < 40.0 || plot.height() < 20.0 {
            return;
        }

        let to_screen = |p: &Point| -> Pos2 {
            let x = plot.right() - (p.secs_ago / self.window_secs).clamp(0.0, 1.0) * plot.width();
            let y = plot.bottom() - ((p.value / y_max).clamp(0.0, 1.0) as f32) * plot.height();
            pos2(x, y)
        };

        // Recessive grid: top and middle hairlines, a slightly stronger baseline.
        painter.hline(plot.x_range(), plot.top(), Stroke::new(1.0, GRID));
        painter.hline(plot.x_range(), plot.center().y, Stroke::new(1.0, GRID));
        painter.hline(plot.x_range(), plot.bottom(), Stroke::new(1.0, AXIS));
        painter.text(pos2(plot.left() - 5.0, plot.top()), Align2::RIGHT_CENTER, &top_label, font.clone(), INK_2);
        painter.text(pos2(plot.left() - 5.0, plot.bottom()), Align2::RIGHT_CENTER, "0", font.clone(), INK_2);
        let mins = (self.window_secs / 60.0).round() as i32;
        painter.text(pos2(plot.left(), plot.bottom() + 3.0), Align2::LEFT_TOP, format!("{mins} min ago"), font.clone(), INK_2);
        painter.text(pos2(plot.right(), plot.bottom() + 3.0), Align2::RIGHT_TOP, "now", font.clone(), INK_2);

        if let Some((limit, label)) = self.limit {
            if limit > 0.0 && limit <= y_max {
                let y = plot.bottom() - (limit / y_max) as f32 * plot.height();
                let mut x = plot.left();
                while x < plot.right() {
                    painter.hline(x..=(x + 4.0).min(plot.right()), y, Stroke::new(1.0, INK_2));
                    x += 8.0;
                }
                painter.text(pos2(plot.left() + 4.0, y - 2.0), Align2::LEFT_BOTTOM, label, font.clone(), INK_2);
            }
        }

        let line: Vec<Pos2> = self.points.iter().filter(|p| p.secs_ago <= self.window_secs).map(to_screen).collect();
        if line.len() >= 2 {
            painter.line(line.clone(), Stroke::new(2.0, SERIES));
        }
        if let Some(end) = line.last() {
            painter.circle_filled(*end, 3.0, SERIES);
            // The value label wears text ink; the mark beside it carries the colour.
            painter.text(pos2(end.x + 7.0, end.y), Align2::LEFT_CENTER, &end_label, font.clone(), INK);
        }

        // Hover: snap to the nearest reading, draw a crosshair and a ringed marker.
        if let Some(pointer) = response.hover_pos() {
            if plot.expand(6.0).contains(pointer) {
                let nearest = self
                    .points
                    .iter()
                    .filter(|p| p.secs_ago <= self.window_secs)
                    .min_by(|a, b| {
                        let (da, db) = ((to_screen(a).x - pointer.x).abs(), (to_screen(b).x - pointer.x).abs());
                        da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
                    });
                if let Some(p) = nearest {
                    let at = to_screen(p);
                    painter.vline(at.x, plot.y_range(), Stroke::new(1.0, AXIS));
                    let surface = ui.visuals().panel_fill;
                    painter.circle_filled(at, 6.0, surface);
                    painter.circle_filled(at, 4.0, SERIES);
                    let when = if p.secs_ago < 1.5 {
                        "now".to_string()
                    } else if p.secs_ago < 90.0 {
                        format!("{:.0} s ago", p.secs_ago)
                    } else {
                        format!("{:.1} min ago", p.secs_ago / 60.0)
                    };
                    let text = format!("{}\n{when}", (self.format)(p.value));
                    response.on_hover_text_at_pointer(text);
                }
            }
        }
    }
}

/// Round up to a tidy axis maximum (1, 2, 2.5, 5 x a power of ten).
fn nice_ceiling(v: f64) -> f64 {
    if v <= 0.0 {
        return 1.0;
    }
    let mag = 10f64.powf(v.log10().floor());
    for m in [1.0, 2.0, 2.5, 5.0, 10.0] {
        if v <= m * mag {
            return m * mag;
        }
    }
    10.0 * mag
}

#[cfg(test)]
mod tests {
    use super::nice_ceiling;

    #[test]
    fn ceilings_are_tidy() {
        assert_eq!(nice_ceiling(0.0), 1.0);
        assert_eq!(nice_ceiling(7.3), 10.0);
        assert_eq!(nice_ceiling(180.0), 200.0);
        assert_eq!(nice_ceiling(2.2), 2.5);
        assert_eq!(nice_ceiling(500.0), 500.0);
    }
}
