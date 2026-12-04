//! The mechanism of the playback, drawn from primitives: platen, paper bail, ribbon, carriage rails, belt, ribbon cable
//! and the print head itself. All sizes are in inches of paper, so it keeps its proportions at every zoom.
use eframe::egui::epaint::{CubicBezierShape, Mesh};
use eframe::egui::{Color32, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2};
use retroimpact::playback::{State, Timeline};

pub struct Scene<'a> {
    pub rect: Rect,
    /// Screen height of the line being printed.
    pub line: f32,
    /// Screen position of the sheet's left edge.
    pub left: f32,
    /// Screen points per inch.
    pub ppi: f32,
    pub state: State,
    pub tl: &'a Timeline,
    pub t: f64,
    /// Printer seconds that pass in one picture.
    pub frame_travel: f64,
}

impl Scene<'_> {
    fn y(&self, inches: f32) -> f32 {
        self.line + inches * self.ppi
    }
    fn x(&self, head_x: f64) -> f32 {
        self.left + head_x as f32 * self.ppi
    }
}

fn grey(v: u8) -> Color32 {
    Color32::from_rgb(v, v, v.saturating_add(4))
}

/// A horizontal band shaded from top to bottom through the given (position 0..1, colour) stops.
fn shaded(p: &Painter, x0: f32, x1: f32, y0: f32, y1: f32, stops: &[(f32, Color32)]) {
    let mut m = Mesh::default();
    for &(at, c) in stops {
        let y = y0 + (y1 - y0) * at;
        m.colored_vertex(Pos2::new(x0, y), c);
        m.colored_vertex(Pos2::new(x1, y), c);
    }
    for i in 0..stops.len().saturating_sub(1) as u32 {
        let a = i * 2;
        m.add_triangle(a, a + 1, a + 2);
        m.add_triangle(a + 1, a + 3, a + 2);
    }
    p.add(Shape::mesh(m));
}

fn rod(p: &Painter, s: &Scene, at: f32, thick: f32) {
    let h = thick * s.ppi;
    let y = s.y(at);
    shaded(p, s.rect.left(), s.rect.right(), y - h / 2.0, y + h / 2.0, &[(0.0, grey(70)), (0.3, grey(215)), (0.55, grey(140)), (1.0, grey(45))]);
}

fn block(p: &Painter, r: Rect, round: f32, top: Color32, bottom: Color32, edge: Color32) {
    let round = CornerRadius::same(round.clamp(0.0, 40.0) as u8);
    p.rect_filled(r, round, bottom);
    shaded(p, r.left() + 2.0, r.right() - 2.0, r.top() + 2.0, r.center().y, &[(0.0, top), (1.0, bottom)]);
    p.rect_stroke(r, round, Stroke::new(1.0_f32, edge), StrokeKind::Inside);
}

fn ribbon_colour(code: u8) -> Color32 {
    // black magenta cyan violet yellow red green
    match code {
        1 => Color32::from_rgb(150, 30, 100),
        2 => Color32::from_rgb(20, 110, 160),
        3 => Color32::from_rgb(80, 45, 130),
        4 => Color32::from_rgb(190, 160, 20),
        5 => Color32::from_rgb(165, 35, 35),
        6 => Color32::from_rgb(30, 120, 60),
        _ => Color32::from_rgb(32, 30, 38),
    }
}

/// The roller the paper wraps around; it shows at both sides of the sheet.
pub fn behind_paper(p: &Painter, s: &Scene) {
    let (y0, y1) = (s.y(-0.42), s.y(0.42));
    shaded(p, s.rect.left(), s.rect.right(), y0, y1, &[(0.0, grey(14)), (0.28, grey(66)), (0.5, grey(48)), (1.0, grey(10))]);
    // grooves that turn as the paper feeds
    let step = 0.11 * s.ppi;
    if step >= 4.0 {
        let turn = ((s.state.paper_y * s.ppi as f64) % step as f64) as f32;
        let mut y = y0 + step - turn;
        while y < y1 {
            p.hline(s.rect.x_range(), y, Stroke::new(1.0_f32, Color32::from_black_alpha(70)));
            y += step;
        }
    }
}

fn head(p: &Painter, s: &Scene, cx: f32, alpha: f32, shake: f32) {
    let u = s.ppi;
    let fade = |c: Color32| c.gamma_multiply(alpha);
    let at = |dx: f32, dy: f32| Pos2::new(cx + dx * u + shake, s.y(dy));
    let rect = |x0: f32, y0: f32, x1: f32, y1: f32| Rect::from_min_max(at(x0, y0), at(x1, y1));
    let solid = alpha >= 1.0;
    if solid {
        p.rect_filled(rect(-0.52, 0.50, 0.64, 1.62), CornerRadius::same(6), Color32::from_black_alpha(80));
    }
    // carriage: the moulded block that rides the rails
    let carriage = rect(-0.58, 0.58, 0.58, 1.52);
    if solid {
        block(p, carriage, 0.08 * u, grey(78), grey(34), grey(105));
    } else {
        p.rect_filled(carriage, CornerRadius::same(6), fade(grey(70)));
    }
    if s.tl.mech.impact {
        // aluminium heat sink of the pin solenoids, with its fins
        let sink = rect(-0.36, 0.40, 0.36, 1.02);
        p.rect_filled(sink, CornerRadius::same(3), fade(grey(122)));
        if solid {
            for i in 0..9 {
                let fx = -0.32 + i as f32 * 0.08;
                shaded(p, at(fx, 0.0).x, at(fx + 0.042, 0.0).x, sink.top() + 2.0, sink.bottom() - 2.0, &[(0.0, grey(236)), (0.35, grey(182)), (1.0, grey(110))]);
            }
            p.rect_stroke(sink, CornerRadius::same(3), Stroke::new(1.0_f32, grey(70)), StrokeKind::Inside);
            for dx in [-0.47, 0.47] {
                p.circle_filled(at(dx, 1.30), 0.045 * u, grey(150));
                p.line_segment([at(dx - 0.025, 1.30), at(dx + 0.025, 1.30)], Stroke::new(1.0_f32, grey(50)));
            }
        }
        // nose: narrows to the pins
        p.add(Shape::convex_polygon(vec![at(-0.075, 0.085), at(0.075, 0.085), at(0.22, 0.44), at(-0.22, 0.44)], fade(grey(92)), Stroke::new(1.0_f32, fade(grey(160)))));
        // ribbon guide: a thin plate with a window at the strike point, so the line stays visible
        let steel = fade(Color32::from_rgb(188, 192, 200));
        let w = Stroke::new((0.022 * u).max(1.0), steel);
        p.add(Shape::line(vec![at(-0.30, 0.30), at(-0.17, 0.12), at(-0.15, -0.105), at(-0.075, -0.105)], w));
        p.add(Shape::line(vec![at(0.30, 0.30), at(0.17, 0.12), at(0.15, -0.105), at(0.075, -0.105)], w));
        // the column of pins
        let firing = s.state.printing && solid;
        let n = 9;
        for i in 0..n {
            let dy = -0.062 + 0.124 * i as f32 / (n - 1) as f32;
            let flicker = ((s.t * 911.0) as u64).wrapping_mul(2654435761).wrapping_add(i * 40503) % 7;
            let hot = firing && flicker < 3;
            let c = if hot { Color32::from_rgb(255, 214, 140) } else { grey(120) };
            p.circle_filled(at(0.0, dy), (0.0085 * u).max(0.8), fade(c));
        }
        if firing {
            p.circle_filled(at(0.0, 0.0), 0.055 * u, Color32::from_rgba_unmultiplied(255, 190, 100, 34));
        }
    } else {
        // a thermal transfer head: broad, flat and quiet
        let body = rect(-0.30, 0.30, 0.30, 1.0);
        p.rect_filled(body, CornerRadius::same(4), fade(grey(58)));
        p.add(Shape::convex_polygon(vec![at(-0.12, 0.09), at(0.12, 0.09), at(0.24, 0.32), at(-0.24, 0.32)], fade(grey(90)), Stroke::new(1.0_f32, fade(grey(150)))));
        let element = rect(-0.022, -0.075, 0.022, 0.09);
        p.rect_filled(element, CornerRadius::ZERO, fade(if s.state.printing { Color32::from_rgb(235, 120, 80) } else { grey(130) }));
        p.rect_stroke(rect(-0.13, -0.10, 0.13, 0.12), CornerRadius::same(2), Stroke::new((0.018 * u).max(1.0), fade(grey(180))), StrokeKind::Inside);
    }
    if solid {
        // power lamp-like label so the carriage reads as a machine part
        let badge = rect(-0.20, 1.18, 0.20, 1.36);
        p.rect_filled(badge, CornerRadius::same(2), grey(24));
        p.rect_filled(rect(-0.17, 1.255, 0.17, 1.285), CornerRadius::ZERO, ribbon_colour(s.state.color));
    }
}

/// Everything between the viewer and the paper.
pub fn in_front(p: &Painter, s: &Scene) {
    let u = s.ppi;
    let full = (s.rect.left(), s.rect.right());
    let cx = s.x(s.state.head_x);
    // the paper curving away over the roller below the line, and under the light above it
    shaded(p, full.0, full.1, s.y(0.45), s.y(1.9), &[(0.0, Color32::TRANSPARENT), (0.5, Color32::from_black_alpha(45)), (1.0, Color32::from_black_alpha(130))]);
    // paper bail: a thin rod with rubber rollers resting on the sheet
    rod(p, s, -0.98, 0.055);
    for k in [-0.34f32, 0.0, 0.34] {
        let x = s.rect.center().x + k * s.rect.width();
        let r = Rect::from_center_size(Pos2::new(x, s.y(-0.98)), Vec2::new(0.34 * u, 0.15 * u));
        block(p, r, 0.05 * u, grey(70), grey(22), grey(90));
    }
    // rails and the toothed belt that drags the carriage along them
    rod(p, s, 0.80, 0.10);
    rod(p, s, 1.40, 0.13);
    let belt = s.y(1.09);
    shaded(p, full.0, full.1, belt - 0.045 * u, belt + 0.045 * u, &[(0.0, grey(28)), (1.0, grey(12))]);
    let tooth = (0.08 * u).max(4.0);
    let mut x = full.0 - tooth + (cx - full.0).rem_euclid(tooth);
    while x < full.1 {
        p.vline(x, (belt - 0.045 * u)..=(belt - 0.012 * u), Stroke::new(1.0_f32, grey(62)));
        x += tooth;
    }
    // the ribbon runs the width of the carriage and creeps along as the head moves
    let rib = ribbon_colour(s.state.color);
    let (r0, r1) = (s.y(0.175), s.y(0.265));
    shaded(p, full.0, full.1, r0, r1, &[(0.0, rib.gamma_multiply(0.85)), (0.5, rib), (1.0, rib.gamma_multiply(0.7))]);
    let weave = (0.13 * u).max(5.0);
    let creep = ((s.t * 1.3 * u as f64) % weave as f64) as f32;
    let mut x = full.0 - weave + creep;
    while x < full.1 {
        p.line_segment([Pos2::new(x, r1), Pos2::new(x + (r1 - r0) * 0.5, r0)], Stroke::new(1.0_f32, Color32::from_white_alpha(22)));
        x += weave;
    }
    // flat cable from the fixed board to the moving head
    let anchor = Pos2::new(s.rect.center().x, s.y(2.35));
    let foot = Pos2::new(cx, s.y(1.50));
    let sag = s.y(2.45) + (cx - anchor.x).abs() * 0.02;
    let curve = [foot, Pos2::new(foot.x, sag), Pos2::new((foot.x + anchor.x) / 2.0, sag), anchor];
    for (width, colour) in [(0.17, Color32::from_black_alpha(90)), (0.13, Color32::from_rgb(176, 168, 150)), (0.012, Color32::from_rgb(120, 112, 96))] {
        p.add(CubicBezierShape::from_points_stroke(curve, false, Color32::TRANSPARENT, Stroke::new((width * u).max(1.0), colour)));
    }
    // fast playback: the head crosses a good part of the line within one picture, so show where it has been
    if s.frame_travel > 0.0 {
        let past: Vec<f32> = (1..=4).map(|k| s.x(s.tl.state(s.t - s.frame_travel * k as f64 / 4.0).head_x)).collect();
        if past.iter().any(|x| (x - cx).abs() > 0.5 * u) {
            for (k, &x) in past.iter().enumerate().rev() {
                head(p, s, x, 0.22 - 0.04 * k as f32, 0.0);
            }
        }
    }
    let shake = if s.state.printing && s.tl.mech.impact && s.frame_travel > 0.0 { (((s.t * 4363.0) as i64 % 3) - 1) as f32 * 0.0045 * u } else { 0.0 };
    head(p, s, cx, 1.0, shake);
}
