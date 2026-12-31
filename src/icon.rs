// The app icon, drawn in code so there is no binary asset to keep in the repo.
// Used for the window, the tray, and (via build.rs) the .exe resource.
// A blue rounded square with a white power symbol.

/// RGBA pixels (unmultiplied alpha) for a `size` x `size` icon.
pub fn rgba(size: u32) -> Vec<u8> {
    const SS: u32 = 4; // supersampling per axis
    let n = size as f32;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (mut bg, mut fg) = (0.0f32, 0.0f32);
            for sy in 0..SS {
                for sx in 0..SS {
                    let px = (x as f32 + (sx as f32 + 0.5) / SS as f32) / n;
                    let py = (y as f32 + (sy as f32 + 0.5) / SS as f32) / n;
                    if in_rounded_square(px, py) {
                        bg += 1.0;
                        if in_power_symbol(px, py) {
                            fg += 1.0;
                        }
                    }
                }
            }
            let samples = (SS * SS) as f32;
            let alpha = bg / samples;
            let white = if bg > 0.0 { fg / bg } else { 0.0 };
            // Background blue with a slight top-to-bottom shade.
            let t = y as f32 / n;
            let base = [37.0 + 14.0 * (1.0 - t), 99.0 + 26.0 * (1.0 - t), 235.0];
            for c in base {
                out.push((c + (255.0 - c) * white).round().clamp(0.0, 255.0) as u8);
            }
            out.push((alpha * 255.0).round() as u8);
        }
    }
    out
}

fn in_rounded_square(x: f32, y: f32) -> bool {
    let (margin, radius) = (0.04, 0.22);
    let (lo, hi) = (margin, 1.0 - margin);
    if x < lo || x > hi || y < lo || y > hi {
        return false;
    }
    let cx = x.clamp(lo + radius, hi - radius);
    let cy = y.clamp(lo + radius, hi - radius);
    let (dx, dy) = (x - cx, y - cy);
    dx * dx + dy * dy <= radius * radius
}

fn in_power_symbol(x: f32, y: f32) -> bool {
    let (cx, cy) = (0.5, 0.54);
    let (dx, dy) = (x - cx, y - cy);
    let dist = (dx * dx + dy * dy).sqrt();
    let (radius, half) = (0.255, 0.048);
    // Ring, open at the top.
    let on_ring = (dist - radius).abs() <= half;
    let angle_from_up = dx.atan2(-dy).abs(); // 0 = straight up
    let ring = on_ring && angle_from_up > 0.62;
    // Vertical bar through the gap, with rounded ends.
    let (top, bottom) = (0.20, 0.50);
    let bar = if y < top {
        (dx * dx + (y - top) * (y - top)).sqrt() <= half
    } else if y > bottom {
        (dx * dx + (y - bottom) * (y - bottom)).sqrt() <= half
    } else {
        dx.abs() <= half
    };
    ring || bar
}
