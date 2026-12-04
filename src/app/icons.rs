//! Vector toolbar icons, drawn from primitives on a 24 x 24 grid, so they stay sharp at any DPI and follow the theme.
use eframe::egui::{self, Color32, Pos2, Rect, Response, Sense, Shape, Stroke, Vec2};

const GRID: f32 = 24.0;
const STROKE: f32 = 1.75;

#[derive(Default)]
pub struct Art {
    /// (points, closed)
    pub strokes: Vec<(Vec<(f32, f32)>, bool)>,
    /// (centre x, centre y, radius)
    pub dots: Vec<(f32, f32, f32)>,
}

impl Art {
    fn poly(&mut self, pts: &[(f32, f32)]) -> &mut Self {
        self.strokes.push((pts.to_vec(), false));
        self
    }
    fn closed(&mut self, pts: &[(f32, f32)]) -> &mut Self {
        self.strokes.push((pts.to_vec(), true));
        self
    }
    fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32) -> &mut Self {
        self.poly(&[(x0, y0), (x1, y1)])
    }
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32) -> &mut Self {
        let c = 1.0;
        self.closed(&[(x + c, y), (x + w - c, y), (x + w, y + c), (x + w, y + h - c), (x + w - c, y + h), (x + c, y + h), (x, y + h - c), (x, y + c)])
    }
    fn arc(&mut self, cx: f32, cy: f32, r: f32, a0: f32, a1: f32) -> &mut Self {
        let n = (((a1 - a0).abs() / 8.0) as usize).max(8);
        let pts: Vec<(f32, f32)> = (0..=n)
            .map(|i| {
                let a = (a0 + (a1 - a0) * i as f32 / n as f32).to_radians();
                (cx + r * a.cos(), cy + r * a.sin())
            })
            .collect();
        self.strokes.push((pts, false));
        self
    }
    /// A V-shaped head whose tip is at the end of an arc going clockwise at angle `a` (degrees).
    fn arc_head(&mut self, cx: f32, cy: f32, r: f32, a: f32) -> &mut Self {
        let (s, c) = a.to_radians().sin_cos();
        let tip = (cx + r * c + 0.5, cy + r * s + 0.3);
        let dir = (-s, c);
        let pts: Vec<(f32, f32)> = [140.0f32, 220.0]
            .iter()
            .map(|d| {
                let (ds, dc) = d.to_radians().sin_cos();
                (tip.0 + 4.3 * (dir.0 * dc - dir.1 * ds), tip.1 + 4.3 * (dir.0 * ds + dir.1 * dc))
            })
            .collect();
        self.poly(&[pts[0], tip, pts[1]])
    }
    fn dot(&mut self, x: f32, y: f32, r: f32) -> &mut Self {
        self.dots.push((x, y, r));
        self
    }
    fn magnifier(&mut self) -> &mut Self {
        self.arc(10.2, 10.2, 6.6, 0.0, 360.0).line(15.1, 15.1, 21.0, 21.0)
    }
}

pub fn art(name: &str) -> Art {
    let mut a = Art::default();
    match name {
        "open" => {
            a.poly(&[(3.0, 19.0), (3.0, 5.5), (9.0, 5.5), (11.0, 8.0), (19.5, 8.0), (19.5, 10.5)]);
            a.closed(&[(3.0, 19.0), (5.4, 10.5), (21.5, 10.5), (19.2, 19.0)]);
        }
        "save" => {
            a.line(12.0, 3.5, 12.0, 15.0).poly(&[(7.5, 10.5), (12.0, 15.0), (16.5, 10.5)]).poly(&[(4.0, 14.5), (4.0, 20.0), (20.0, 20.0), (20.0, 14.5)]);
        }
        "trash" => {
            a.line(4.0, 6.5, 20.0, 6.5).poly(&[(9.0, 6.5), (9.5, 3.8), (14.5, 3.8), (15.0, 6.5)]).poly(&[(6.0, 6.5), (7.2, 20.5), (16.8, 20.5), (18.0, 6.5)]).line(10.0, 10.0, 10.3, 17.0).line(14.0, 10.0, 13.7, 17.0);
        }
        "play" => {
            a.closed(&[(7.0, 4.5), (19.5, 12.0), (7.0, 19.5)]);
        }
        "reload" => {
            a.arc(12.0, 12.0, 7.6, 35.0, 315.0).arc_head(12.0, 12.0, 7.6, 315.0);
        }
        "hand" => {
            // one stroke per finger: a single outline doubles back between the fingers and egui draws spikes there
            a.poly(&[(8.4, 14.2), (8.4, 5.6), (9.5, 4.4), (10.7, 5.6), (10.7, 11.0)]);
            a.poly(&[(10.7, 5.6), (10.7, 3.6), (11.9, 2.6), (13.2, 3.6), (13.2, 11.0)]);
            a.poly(&[(13.2, 5.2), (14.5, 4.2), (15.9, 5.2), (15.9, 11.0)]);
            a.poly(&[(15.9, 7.8), (17.3, 6.8), (18.7, 7.8), (18.6, 15.0), (16.2, 21.0), (8.6, 21.0), (5.4, 15.2), (4.4, 12.6), (5.4, 11.4), (6.8, 12.2), (8.4, 14.2)]);
        }
        "zoom" => {
            a.magnifier();
        }
        "zoom_in" => {
            a.magnifier().line(7.4, 10.2, 13.0, 10.2).line(10.2, 7.4, 10.2, 13.0);
        }
        "zoom_out" => {
            a.magnifier().line(7.4, 10.2, 13.0, 10.2);
        }
        "fit_width" => {
            a.line(3.5, 5.0, 3.5, 19.0).line(20.5, 5.0, 20.5, 19.0).line(7.0, 12.0, 17.0, 12.0).poly(&[(10.0, 9.0), (7.0, 12.0), (10.0, 15.0)]).poly(&[(14.0, 9.0), (17.0, 12.0), (14.0, 15.0)]);
        }
        "fit_page" => {
            a.poly(&[(3.5, 8.5), (3.5, 3.5), (8.5, 3.5)]).poly(&[(15.5, 3.5), (20.5, 3.5), (20.5, 8.5)]).poly(&[(20.5, 15.5), (20.5, 20.5), (15.5, 20.5)]).poly(&[(8.5, 20.5), (3.5, 20.5), (3.5, 15.5)]).rect(8.2, 7.0, 7.6, 10.0);
        }
        "one_up" => {
            a.rect(6.0, 3.0, 12.0, 18.0);
            for y in [8.0, 12.0, 16.0] {
                a.line(9.0, y, 15.0, y);
            }
        }
        "two_up" => {
            a.rect(2.5, 4.5, 8.6, 15.0).rect(12.9, 4.5, 8.6, 15.0);
            for y in [9.0, 12.5, 16.0] {
                a.line(5.0, y, 8.6, y).line(15.4, y, 19.0, y);
            }
        }
        "continuous" => {
            a.rect(6.0, 2.5, 12.0, 8.0).rect(6.0, 13.5, 12.0, 8.0).line(9.0, 6.5, 15.0, 6.5).line(9.0, 17.5, 15.0, 17.5);
        }
        "prev" => {
            a.poly(&[(14.6, 5.2), (7.8, 12.0), (14.6, 18.8)]);
        }
        "next" => {
            a.poly(&[(9.4, 5.2), (16.2, 12.0), (9.4, 18.8)]);
        }
        "dice" => {
            a.rect(3.5, 3.5, 17.0, 17.0);
            for (x, y) in [(8.3, 8.3), (15.7, 8.3), (12.0, 12.0), (8.3, 15.7), (15.7, 15.7)] {
                a.dot(x, y, 1.35);
            }
        }
        "printer" => {
            a.poly(&[(7.0, 8.5), (7.0, 3.5), (17.0, 3.5), (17.0, 8.5)]).rect(2.8, 8.5, 18.4, 8.5).poly(&[(7.0, 14.5), (7.0, 20.5), (17.0, 20.5), (17.0, 14.5)]).dot(17.3, 11.4, 1.1).line(9.5, 17.5, 14.5, 17.5);
        }
        "tractor" => {
            a.rect(3.5, 2.8, 17.0, 18.4).line(8.2, 3.5, 8.2, 20.5).line(15.8, 3.5, 15.8, 20.5);
            for x in [5.85, 18.15] {
                for y in [6.5, 12.0, 17.5] {
                    a.dot(x, y, 0.95);
                }
            }
            for y in [8.5, 12.0, 15.5] {
                a.line(10.6, y, 13.4, y);
            }
        }
        "rotate_cw" | "rotate_ccw" => {
            a.arc(12.0, 12.5, 8.6, 200.0, 338.0).arc_head(12.0, 12.5, 8.6, 338.0).rect(8.2, 11.6, 7.6, 9.4);
            if name == "rotate_ccw" {
                for (pts, _) in &mut a.strokes {
                    for p in pts {
                        p.0 = GRID - p.0;
                    }
                }
            }
        }
        "banner" => {
            a.rect(2.5, 6.0, 19.0, 12.0).line(8.83, 6.0, 8.83, 18.0).line(15.17, 6.0, 15.17, 18.0).line(5.5, 12.0, 18.5, 12.0);
        }
        "thumbs" => {
            a.rect(3.5, 3.5, 7.0, 7.5).rect(3.5, 13.0, 7.0, 7.5);
            for y in [5.5, 9.0, 15.0, 18.5] {
                a.line(14.0, y, 20.5, y);
            }
        }
        _ => {}
    }
    a
}

pub fn paint(painter: &egui::Painter, name: &str, rect: Rect, color: Color32) {
    let k = rect.width() / GRID;
    let at = |p: (f32, f32)| Pos2::new(rect.min.x + p.0 * k, rect.min.y + p.1 * k);
    let stroke = Stroke::new(STROKE * k, color);
    let a = art(name);
    for (pts, closed) in &a.strokes {
        let v: Vec<Pos2> = pts.iter().map(|&p| at(p)).collect();
        // round caps
        if !closed {
            for end in [v[0], v[v.len() - 1]] {
                painter.circle_filled(end, stroke.width / 2.0, color);
            }
        }
        painter.add(if *closed { Shape::closed_line(v, stroke) } else { Shape::line(v, stroke) });
    }
    for &(x, y, r) in &a.dots {
        painter.circle_filled(at((x, y)), r * k, color);
    }
}

/// A square toolbar button.
pub fn button(ui: &mut egui::Ui, name: &str, tip: &str, selected: bool, enabled: bool) -> Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(30.0), sense);
    let vis = if enabled { ui.style().interact_selectable(&resp, selected) } else { ui.visuals().widgets.noninteractive };
    if selected || (enabled && resp.hovered()) {
        ui.painter().rect_filled(rect, 4.0, vis.weak_bg_fill);
    }
    let color = if enabled { ui.visuals().widgets.inactive.fg_stroke.color } else { ui.visuals().weak_text_color().gamma_multiply(0.6) };
    let color = if selected { vis.fg_stroke.color } else { color };
    paint(ui.painter(), name, rect.shrink(4.0), color);
    resp.on_hover_text(tip)
}

fn segment_distance(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx * dx + dy * dy;
    let t = if len > 0.0 { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len).clamp(0.0, 1.0) } else { 0.0 };
    ((p.0 - a.0 - t * dx).powi(2) + (p.1 - a.1 - t * dy).powi(2)).sqrt()
}

/// The window / taskbar icon: a white printer on a dark rounded tile.
pub fn app_icon(size: u32) -> egui::IconData {
    let a = art("printer");
    let s = size as f32;
    let radius = s * 0.22;
    let k = s * 0.74 / GRID;
    let off = s * 0.13;
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let qx = (radius - px).max(px - (s - radius)).max(0.0);
            let qy = (radius - py).max(py - (s - radius)).max(0.0);
            let tile = (radius + 0.5 - (qx * qx + qy * qy).sqrt()).clamp(0.0, 1.0);
            let p = ((px - off) / k, (py - off) / k);
            let mut d = f32::MAX;
            for (pts, closed) in &a.strokes {
                for w in pts.windows(2) {
                    d = d.min(segment_distance(p, w[0], w[1]) - STROKE / 2.0);
                }
                if *closed {
                    d = d.min(segment_distance(p, pts[pts.len() - 1], pts[0]) - STROKE / 2.0);
                }
            }
            for &(cx, cy, r) in &a.dots {
                d = d.min(((p.0 - cx).powi(2) + (p.1 - cy).powi(2)).sqrt() - r);
            }
            let ink = (0.5 - d * k).clamp(0.0, 1.0);
            let mix = |bg: f32, fg: f32| (bg + (fg - bg) * ink) as u8;
            rgba.extend_from_slice(&[mix(43.0, 244.0), mix(45.0, 244.0), mix(49.0, 244.0), (tile * 255.0) as u8]);
        }
    }
    egui::IconData { rgba, width: size, height: size }
}

#[cfg(test)]
mod tests {
    /// Rebuilds `assets/app.ico` (the icon Explorer and the taskbar show for the .exe) from `app_icon`:
    /// `cargo test --bin rustydotmatrix write_app_ico -- --ignored`
    #[test]
    #[ignore]
    fn write_app_ico() {
        let sizes = [16u32, 24, 32, 48, 64, 128, 256];
        let images: Vec<Vec<u8>> = sizes
            .iter()
            .map(|&s| {
                let mut out = Vec::new();
                let mut e = png::Encoder::new(&mut out, s, s);
                e.set_color(png::ColorType::Rgba);
                e.set_depth(png::BitDepth::Eight);
                e.write_header().unwrap().write_image_data(&super::app_icon(s).rgba).unwrap();
                out
            })
            .collect();
        let mut ico = vec![0, 0, 1, 0, sizes.len() as u8, 0];
        let mut offset = 6 + 16 * sizes.len();
        for (&s, data) in sizes.iter().zip(&images) {
            // 256 is written as 0
            ico.extend_from_slice(&[s as u8, s as u8, 0, 0, 1, 0, 32, 0]);
            ico.extend_from_slice(&(data.len() as u32).to_le_bytes());
            ico.extend_from_slice(&(offset as u32).to_le_bytes());
            offset += data.len();
        }
        images.iter().for_each(|d| ico.extend_from_slice(d));
        std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/app.ico"), ico).unwrap();
    }
}
