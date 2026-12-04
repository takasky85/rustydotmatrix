//! Print-head playback: when each dot of a document would have been struck by the printer that produced it.
//!
//! The dot list says which head pass every dot belongs to and which way that pass ran. From this and the speeds of the
//! printer a schedule is made: the carriage moves to the start of a pass while the paper feeds, speeds up, crosses the
//! line at constant speed firing its pins, and slows down again. All pages are one continuous sheet (as on a tractor
//! feed), so a form feed is simply a long paper feed.
use crate::emu::model::{DotPage, Document, U_PER_INCH};
use crate::emu::settings::{paper_geometry, RenderSettings};

/// The pass numbers of graphics dots are offset by this from those of text on the same line.
const GRAPHICS_PASS: i32 = 1_000_003;
/// Time the carriage needs to reach printing speed, and to stop again.
pub const ACCEL_S: f64 = 0.022;
const SETTLE_S: f64 = 0.012;

/// How fast a printer moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mechanics {
    /// Inches per second while printing normal text or low-density graphics.
    pub print_ips: f64,
    /// Inches per second when the carriage only moves.
    pub slew_ips: f64,
    /// Dot columns per second the head can fire: finer dots across mean a slower pass.
    pub fire_hz: f64,
    pub feed_ips: f64,
    /// Prints in both directions (otherwise the carriage always returns to the left first).
    pub bidirectional: bool,
    /// Pins hitting a ribbon (otherwise a quiet thermal head).
    pub impact: bool,
}

/// Round figures from the printers' published draft speeds.
pub fn mechanics(profile_key: &str) -> Mechanics {
    let m = |print_ips, slew_ips, fire_hz, feed_ips| Mechanics { print_ips, slew_ips, fire_hz, feed_ips, bidirectional: true, impact: true };
    match profile_key {
        "epson_lq" => m(20.0, 28.0, 1800.0, 4.0),
        "ibm" => m(16.0, 20.0, 960.0, 4.0),
        "star" => m(12.0, 17.0, 960.0, 3.5),
        "imagewriter" => m(18.0, 22.0, 1440.0, 4.0),
        "okimate" => Mechanics { bidirectional: false, impact: false, ..m(8.0, 11.0, 960.0, 2.5) },
        "mps" => Mechanics { bidirectional: false, ..m(5.0, 7.0, 360.0, 2.0) },
        _ => m(16.0, 21.0, 960.0, 4.0),
    }
}

/// One sweep of the head across the paper. Positions are inches; `y` runs down the continuous paper.
#[derive(Clone, Copy, Debug)]
pub struct Pass {
    /// The carriage sets off and the paper starts to feed.
    pub start: f64,
    /// Printing begins and ends.
    pub print0: f64,
    pub print1: f64,
    pub from_x: f64,
    pub x0: f64,
    pub x1: f64,
    /// Printing speed, inches per second.
    pub speed: f64,
    pub from_y: f64,
    pub y: f64,
    pub move_s: f64,
    pub feed_s: f64,
    /// +1 left to right, -1 right to left.
    pub dir: f64,
    /// Ribbon colour code (0 black).
    pub color: u8,
    /// Which of the sheets (index into `Timeline::sheets`).
    pub sheet: usize,
}

impl Pass {
    fn ramp(&self) -> f64 {
        self.dir * self.speed * ACCEL_S / 2.0
    }
    /// The carriage has stopped.
    pub fn end(&self) -> f64 {
        self.print1 + ACCEL_S
    }
    fn stop_x(&self) -> f64 {
        self.x1 + self.ramp()
    }
}

#[derive(Clone, Debug)]
pub struct Sheet {
    /// Page of the document.
    pub page: usize,
    /// Where its top edge is on the continuous paper, and its size.
    pub top: f64,
    pub width: f64,
    pub height: f64,
    /// When each dot is struck, in the order of the page's dots.
    pub times: Vec<f32>,
    /// First and last moment anything is printed on it.
    pub first: f64,
    pub last: f64,
}

/// One firing of the head: when, and how many pins.
#[derive(Clone, Copy, Debug)]
pub struct Strike {
    pub t: f64,
    pub pins: u16,
}

#[derive(Clone, Debug)]
pub struct Timeline {
    pub mech: Mechanics,
    pub sheets: Vec<Sheet>,
    pub passes: Vec<Pass>,
    pub strikes: Vec<Strike>,
    pub duration: f64,
    home_x: f64,
    /// The last form feed, after the last pass.
    out_from: f64,
    out_to: f64,
}

/// What the mechanism is doing at one moment.
#[derive(Clone, Copy, Debug, Default)]
pub struct State {
    pub head_x: f64,
    /// The line of the continuous paper that is under the head.
    pub paper_y: f64,
    pub printing: bool,
    /// Carriage speed, inches per second, signed.
    pub head_v: f64,
    /// Paper speed, inches per second.
    pub feed_v: f64,
    pub color: u8,
    pub sheet: usize,
    pub pass: usize,
}

/// 0..1 with a gentle start and stop, and its slope.
fn ease(u: f64) -> (f64, f64) {
    let u = u.clamp(0.0, 1.0);
    // mostly constant speed, as a stepper driven carriage is, with rounded ends
    const R: f64 = 0.2;
    let v = 1.0 / (1.0 - R);
    if u < R {
        (v * u * u / (2.0 * R), v * u / R)
    } else if u > 1.0 - R {
        let w = 1.0 - u;
        (1.0 - v * w * w / (2.0 * R), v * w / R)
    } else {
        (v * (u - R / 2.0), v)
    }
}

/// The spacing of the dot columns of a pass (sorted `xs`, in U): the small gaps that occur, ignoring stray tiny ones.
fn column_pitch(xs: &[f32]) -> f64 {
    let mut gaps: Vec<f32> = xs.windows(2).map(|w| w[1] - w[0]).filter(|&g| g > 2.0).collect();
    if gaps.is_empty() {
        return 24.0;
    }
    let k = gaps.len() / 5;
    let (_, g, _) = gaps.select_nth_unstable_by(k, |a, b| a.total_cmp(b));
    *g as f64
}

impl Timeline {
    /// Schedule `pages` (indices into the document), one after another.
    pub fn build(doc: &Document, pages: &[usize], s: &RenderSettings) -> Timeline {
        let key_of = |p: &DotPage| if p.profile_key.is_empty() { doc.profile.key.to_string() } else { p.profile_key.clone() };
        let first_key = pages.first().and_then(|&i| doc.pages.get(i)).map(key_of).unwrap_or_else(|| doc.profile.key.to_string());
        let mut tl = Timeline { mech: mechanics(&first_key), sheets: Vec::new(), passes: Vec::new(), strikes: Vec::new(), duration: 0.0, home_x: 0.0, out_from: 0.0, out_to: 0.0 };
        let mut t = 0.4; // a breath before the first line
        let mut top = 0.0;
        let (mut head, mut paper) = (None::<f64>, 0.0f64);
        for &pi in pages {
            let Some(page) = doc.pages.get(pi) else { continue };
            let mech = mechanics(&key_of(page));
            let (pw, ph, _, _, origin_x) = paper_geometry(&s.paper, page.width_in, page.height_in, doc.carriage_in);
            let slot = tl.sheets.len();
            let mut sheet = Sheet { page: pi, top, width: pw, height: ph, times: vec![0.0; page.n_dots()], first: t, last: t };
            if head.is_none() {
                tl.home_x = origin_x;
            }
            // dots in the order of their passes
            let mut order: Vec<(i32, u32)> = page.pass_no.iter().enumerate().map(|(i, &p)| (p % GRAPHICS_PASS, i as u32)).collect();
            order.sort_by_key(|o| o.0);
            let mut a = 0;
            let mut started = false;
            while a < order.len() {
                let mut b = a + 1;
                while b < order.len() && order[b].0 == order[a].0 {
                    b += 1;
                }
                let group = &order[a..b];
                a = b;
                let mut by_x: Vec<(f32, u32)> = group.iter().map(|&(_, i)| (page.x[i as usize], i)).collect();
                by_x.sort_by(|p, q| p.0.total_cmp(&q.0));
                let xs: Vec<f32> = by_x.iter().map(|d| d.0).collect();
                let inch = |u: f32| u as f64 / U_PER_INCH + origin_x;
                let (xmin, xmax) = (inch(xs[0]), inch(xs[xs.len() - 1]));
                let y = top + group.iter().map(|&(_, i)| page.y[i as usize] as f64).sum::<f64>() / group.len() as f64 / U_PER_INCH;
                let first = group[0].1 as usize;
                let backwards = mech.bidirectional && page.dirn[first] == 1;
                let (x0, x1, dir) = if backwards { (xmax, xmin, -1.0) } else { (xmin, xmax, 1.0) };
                let speed = mech.print_ips.min(mech.fire_hz * column_pitch(&xs) / U_PER_INCH).max(1.0);
                let from_x = head.unwrap_or(origin_x);
                let dist = (from_x - (x0 - dir * speed * ACCEL_S / 2.0)).abs();
                let move_s = if dist > 0.01 { dist / mech.slew_ips + 0.03 } else { 0.0 };
                let dy = (y - paper).abs();
                let feed_s = if dy > 0.002 { dy / mech.feed_ips + 0.03 } else { 0.0 };
                let print0 = t + move_s.max(feed_s) + SETTLE_S + ACCEL_S;
                let print1 = print0 + (xmax - xmin) / speed;
                let pass = Pass { start: t, print0, print1, from_x, x0, x1, speed, from_y: paper, y, move_s, feed_s, dir, color: page.color.as_ref().map_or(0, |c| c[first]), sheet: slot };
                // the moment of every dot, and the firings of the head
                let at = |x: f32| print0 + (inch(x) - x0).abs() / speed;
                for &(x, i) in &by_x {
                    sheet.times[i as usize] = at(x) as f32;
                }
                let from = tl.strikes.len();
                let mut k = 0;
                while k < by_x.len() {
                    let mut n = k + 1;
                    while n < by_x.len() && by_x[n].0 - by_x[k].0 <= 2.0 {
                        n += 1;
                    }
                    tl.strikes.push(Strike { t: at(by_x[k].0), pins: (n - k).min(u16::MAX as usize) as u16 });
                    k = n;
                }
                if backwards {
                    tl.strikes[from..].reverse();
                }
                if !started {
                    sheet.first = print0;
                    started = true;
                }
                sheet.last = print1;
                t = pass.end();
                head = Some(pass.stop_x());
                paper = y;
                tl.passes.push(pass);
            }
            top += ph;
            tl.sheets.push(sheet);
        }
        // feed the last sheet out
        tl.out_from = t;
        tl.out_to = top;
        let out = (top - paper).max(0.0) / tl.mech.feed_ips;
        tl.duration = t + out + 0.3;
        tl
    }

    pub fn state(&self, t: f64) -> State {
        let n = self.passes.partition_point(|p| p.start <= t);
        if n == 0 {
            return State { head_x: self.home_x, ..Default::default() };
        }
        let k = n - 1;
        let p = &self.passes[k];
        let mut s = State { color: p.color, sheet: p.sheet, pass: k, paper_y: p.y, ..Default::default() };
        if k + 1 == self.passes.len() && t > self.out_from {
            let v = self.mech.feed_ips;
            let u = ((t - self.out_from) * v).min((self.out_to - p.y).max(0.0));
            let back = ((t - self.out_from) / ((p.stop_x() - self.home_x).abs() / self.mech.slew_ips + 0.05)).min(1.0);
            let (e, de) = ease(back);
            s.head_x = p.stop_x() + (self.home_x - p.stop_x()) * e;
            s.head_v = if back < 1.0 { (self.home_x - p.stop_x()).signum() * de * self.mech.slew_ips } else { 0.0 };
            s.paper_y = p.y + u;
            s.feed_v = if u < self.out_to - p.y { v } else { 0.0 };
            return s;
        }
        // paper
        let since = t - p.start;
        if p.feed_s > 0.0 && since < p.feed_s {
            let (e, de) = ease(since / p.feed_s);
            s.paper_y = p.from_y + (p.y - p.from_y) * e;
            s.feed_v = ((p.y - p.from_y) / p.feed_s * de).abs();
        }
        // carriage
        let ready = p.x0 - p.ramp();
        if t < p.print0 - ACCEL_S {
            if p.move_s > 0.0 && since < p.move_s {
                let (e, de) = ease(since / p.move_s);
                s.head_x = p.from_x + (ready - p.from_x) * e;
                s.head_v = (ready - p.from_x) / p.move_s * de;
            } else {
                s.head_x = ready;
            }
        } else if t < p.print0 {
            let u = (t - (p.print0 - ACCEL_S)) / ACCEL_S;
            s.head_x = ready + p.ramp() * u * u;
            s.head_v = p.dir * p.speed * u;
        } else if t <= p.print1 {
            s.head_x = p.x0 + p.dir * p.speed * (t - p.print0);
            s.head_v = p.dir * p.speed;
            s.printing = true;
        } else {
            let u = ((t - p.print1) / ACCEL_S).min(1.0);
            s.head_x = p.x1 + p.ramp() * (2.0 * u - u * u);
            s.head_v = p.dir * p.speed * (1.0 - u);
        }
        s
    }

    /// When sheet `slot` starts to be printed.
    pub fn sheet_start(&self, slot: usize) -> f64 {
        self.passes.iter().find(|p| p.sheet >= slot).map_or(self.duration, |p| p.start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emu::emulate::emulate;
    use crate::emu::model::EmuOptions;
    use crate::emu::samples::SAMPLES;

    fn sample() -> (Document, Timeline) {
        let data: Vec<u8> = b"HELLO PRINTER, THIS IS A FIRST LINE\r\nAND A SECOND ONE\r\n\r\n\r\nTHIRD\x0cPAGE TWO\r\n".to_vec();
        let doc = emulate(&data, &EmuOptions { printer: "epson_fx".into(), ..Default::default() });
        let pages: Vec<usize> = (0..doc.n_pages()).collect();
        let tl = Timeline::build(&doc, &pages, &RenderSettings::default());
        (doc, tl)
    }

    #[test]
    fn passes_follow_each_other_and_every_dot_gets_its_moment() {
        let (doc, tl) = sample();
        assert_eq!(tl.sheets.len(), doc.n_pages());
        assert_eq!(tl.sheets.len(), 2);
        assert!(tl.passes.windows(2).all(|w| w[1].start >= w[0].end() - 1e-9));
        assert!(tl.strikes.windows(2).all(|w| w[1].t >= w[0].t - 1e-9));
        let dots: usize = doc.pages.iter().map(|p| p.n_dots()).sum();
        assert_eq!(tl.strikes.iter().map(|s| s.pins as usize).sum::<usize>(), dots);
        for sh in &tl.sheets {
            assert!(sh.times.iter().all(|&t| t as f64 >= sh.first - 1e-3 && t as f64 <= sh.last + 1e-3));
        }
        assert!(tl.sheets[1].first > tl.sheets[0].last);
        assert!(tl.sheets[1].top > 10.0);
    }

    #[test]
    fn the_mechanism_never_jumps() {
        let (_, tl) = sample();
        let dt = 0.0005;
        let mut last = tl.state(0.0);
        let mut t = dt;
        while t < tl.duration {
            let s = tl.state(t);
            assert!((s.head_x - last.head_x).abs() < 0.05, "head jumps at {t}: {} -> {}", last.head_x, s.head_x);
            assert!((s.paper_y - last.paper_y).abs() < 0.05, "paper jumps at {t}: {} -> {}", last.paper_y, s.paper_y);
            last = s;
            t += dt;
        }
    }

    #[test]
    fn draft_text_runs_at_a_believable_speed() {
        let (_, tl) = sample();
        // 35 characters at 10 per inch on a 160 cps printer take about 0.22 s
        let p = &tl.passes[0];
        assert!((0.15..0.35).contains(&(p.print1 - p.print0)), "{}", p.print1 - p.print0);
    }

    #[test]
    fn every_sample_can_be_scheduled() {
        for (name, make) in SAMPLES.iter() {
            let doc = emulate(&make(), &EmuOptions::default());
            let pages: Vec<usize> = (0..doc.n_pages()).collect();
            let tl = Timeline::build(&doc, &pages, &RenderSettings::default());
            assert!(tl.duration.is_finite() && tl.duration > 0.5, "{name}");
            let end = tl.state(tl.duration);
            assert!(end.head_x.is_finite() && end.paper_y.is_finite(), "{name}");
        }
    }
}
