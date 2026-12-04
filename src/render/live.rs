//! A picture of a sheet that is being printed, kept up to date cheaply. Rendering paper and ink is costly and hardly
//! anything changes from one frame to the next, so only the patch where new dots have landed is rendered again, and when
//! the view moves along the paper what is already drawn is carried over.
use super::{displayed_size, margin_px, Region, Renderer, SheetBuf};
use crate::emu::settings::RenderSettings;

/// Uploaded dots, and where and when each one is struck.
pub struct LiveSheet {
    pub buf: SheetBuf,
    /// (time, x, y) in the order of striking; positions are inches on the upright sheet.
    order: Vec<[f32; 3]>,
}

impl LiveSheet {
    pub fn new(buf: SheetBuf) -> LiveSheet {
        let mut order: Vec<[f32; 3]> = buf.sheet.dots.iter().map(|d| [d.t, d.x, d.y]).collect();
        order.sort_by(|a, b| a[0].total_cmp(&b[0]));
        LiveSheet { buf, order }
    }

    /// The pixels that can differ between the sheet at time `a` and at the later time `b` (sheets are shown unrotated).
    fn changed(&self, s: &RenderSettings, ppi: f32, a: f32, b: f32) -> Option<Region> {
        let from = self.order.partition_point(|d| d[0] <= a);
        let to = self.order.partition_point(|d| d[0] <= b);
        let new = self.order.get(from..to).filter(|n| !n.is_empty())?;
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for d in new {
            x0 = x0.min(d[1]);
            y0 = y0.min(d[2]);
            x1 = x1.max(d[1]);
            y1 = y1.max(d[2]);
        }
        // how far one dot reaches, including the ribbon colours being out of register with each other
        let pad = margin_px(&self.buf.sheet, s, ppi) as i32 + (0.008 * s.misalign as f32 * ppi).ceil() as i32 + 1;
        let (x0, y0) = ((x0 * ppi).floor() as i32 - pad, (y0 * ppi).floor() as i32 - pad);
        let (x1, y1) = ((x1 * ppi).ceil() as i32 + pad, (y1 * ppi).ceil() as i32 + pad);
        Some(Region { x: x0, y: y0, w: (x1 - x0) as u32, h: (y1 - y0) as u32 })
    }
}

fn right(r: Region) -> i32 {
    r.x + r.w as i32
}

fn bottom(r: Region) -> i32 {
    r.y + r.h as i32
}

fn rect(x0: i32, y0: i32, x1: i32, y1: i32) -> Option<Region> {
    (x1 > x0 && y1 > y0).then(|| Region { x: x0, y: y0, w: (x1 - x0) as u32, h: (y1 - y0) as u32 })
}

pub fn overlap(a: Region, b: Region) -> Option<Region> {
    rect(a.x.max(b.x), a.y.max(b.y), right(a).min(right(b)), bottom(a).min(bottom(b)))
}

/// The parts of `whole` outside `part`, which lies inside it.
fn around(whole: Region, part: Region) -> impl Iterator<Item = Region> {
    [
        rect(whole.x, whole.y, right(whole), part.y),
        rect(whole.x, bottom(part), right(whole), bottom(whole)),
        rect(whole.x, part.y, part.x, bottom(part)),
        rect(right(part), part.y, right(whole), bottom(part)),
    ]
    .into_iter()
    .flatten()
}

/// Two textures of the same size: the one on show, and a spare to move the picture into.
pub struct LivePicture {
    pub tex: [wgpu::Texture; 2],
    /// Which of the two holds the picture.
    pub front: usize,
    pub cap: (u32, u32),
    /// The part of the sheet that the picture holds, from its top left corner.
    pub region: Region,
    ppi: f32,
    now: f32,
}

impl LivePicture {
    pub fn new(r: &Renderer, cap: (u32, u32)) -> LivePicture {
        LivePicture { tex: [r.out_texture(cap.0, cap.1), r.out_texture(cap.0, cap.1)], front: 0, cap, region: Region { x: 0, y: 0, w: 1, h: 1 }, ppi: 0.0, now: 0.0 }
    }

    /// Make the picture show at least `seen` of the sheet as it is at time `now`. `want` (no larger than `cap`) is what
    /// to draw if the picture has to move: some way past `seen`, so that it does not have to move again at once.
    #[allow(clippy::too_many_arguments)]
    pub fn update(&mut self, r: &mut Renderer, sheet: &LiveSheet, s: &RenderSettings, ppi: f32, seen: Region, want: Region, now: f32) {
        let (wd, hd) = displayed_size(&sheet.buf.sheet, s.rotation, ppi);
        let page = Region { x: 0, y: 0, w: wd, h: hd };
        let (Some(seen), Some(want)) = (overlap(seen, page), overlap(want, page)) else { return };
        let held = self.region;
        // going back in time takes dots away, and another size is another picture: both start again
        let usable = self.ppi == ppi && now >= self.now;
        // a pixel of slack: the size asked for and the size of the sheet may round differently
        let covers = held.x <= seen.x && held.y <= seen.y && right(held) + 1 >= right(seen) && bottom(held) + 1 >= bottom(seen);
        if usable && covers && now == self.now {
            return;
        }
        r.now = now;
        let kept = if usable && !covers { overlap(held, want) } else { None };
        if !usable || (!covers && kept.is_none()) {
            self.region = r.render_into(&sheet.buf, s, ppi, want, &self.tex[self.front]);
        } else {
            if let Some(kept) = kept {
                let back = 1 - self.front;
                r.copy(&self.tex[self.front], (kept.x - held.x, kept.y - held.y), &self.tex[back], (kept.x - want.x, kept.y - want.y), (kept.w, kept.h));
                for strip in around(want, kept) {
                    r.render_patch(&sheet.buf, s, ppi, strip, want, &self.tex[back]);
                }
                self.front = back;
                self.region = want;
            }
            if let Some(area) = sheet.changed(s, ppi, self.now, now).and_then(|c| overlap(c, self.region)) {
                r.render_patch(&sheet.buf, s, ppi, area, self.region, &self.tex[self.front]);
            }
        }
        r.now = f32::MAX;
        self.ppi = ppi;
        self.now = now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emu::samples::SAMPLES;
    use crate::emu::emulate::emulate;
    use crate::emu::model::EmuOptions;
    use crate::playback::Timeline;
    use crate::render::build_sheet_timed;

    /// Printing forward, feeding the paper, panning, jumping on and going back must all leave the same picture as
    /// rendering the view from nothing. Passes without doing anything where there is no graphics adapter.
    #[test]
    fn patched_picture_matches_a_full_render() {
        let Some(mut r) = Renderer::headless() else { return };
        let s = RenderSettings::default();
        for (name, make) in SAMPLES.iter() {
            let doc = emulate(&make(), &EmuOptions::default());
            let tl = Timeline::build(&doc, &[0], &s);
            let sheet = &tl.sheets[0];
            let live = LiveSheet::new(r.upload(build_sheet_timed(&doc.pages[sheet.page], &doc, &s, Some(&sheet.times))));
            let ppi = 110.0;
            let (wd, hd) = displayed_size(&live.buf.sheet, 0, ppi);
            let (vw, vh, pad) = (500.min(wd as i32), 300.min(hd as i32), 90);
            let mut pic = LivePicture::new(&r, (1024, 768));
            let span = sheet.last - sheet.first;
            let mut worst = 0u8;
            // (fraction of the printing done, view position)
            let mut steps: Vec<(f64, i32, i32)> = (0..60).map(|i| (i as f64 / 90.0, 0, i * 11)).collect();
            steps.extend([(0.9, 300, 500), (0.91, 330, 505), (0.92, 200, 380), (0.4, 200, 380), (0.41, 0, 0), (1.2, 40, 30)]);
            for (n, (f, x, y)) in steps.into_iter().enumerate() {
                let now = (sheet.first + span * f) as f32;
                let x = x.min(wd as i32 - vw).max(0);
                let y = y.min(hd as i32 - vh).max(0);
                let seen = Region { x, y, w: vw as u32, h: vh as u32 };
                let want = overlap(Region { x: x - pad, y: y - pad, w: (vw + 2 * pad) as u32, h: (vh + 2 * pad) as u32 }, Region { x: 0, y: 0, w: wd, h: hd }).unwrap();
                pic.update(&mut r, &live, &s, ppi, seen, want, now);
                if n % 5 != 4 && n < 60 {
                    continue;
                }
                let held = pic.region;
                let got = r.read_rgba(&pic.tex[pic.front], held.w, held.h);
                r.now = now;
                let (_, _, full) = r.render_rgba(&live.buf, &s, ppi, held);
                r.now = f32::MAX;
                let diff = got.iter().zip(&full).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
                worst = worst.max(diff);
                assert!(diff <= 2, "{name}: step {n} differs by {diff}");
            }
            println!("{name}: largest difference {worst} of 255");
        }
    }
}
