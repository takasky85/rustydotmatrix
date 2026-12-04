//! Print-head playback: the sheets feed past a working print head, dot by dot, as the printer would have done it.
use super::audio::Audio;
use super::gfx::Gfx;
use super::printhead::{self, Scene};
use super::Action;
use eframe::egui::{self, Color32, Key, Pos2, Rect, Sense, Vec2};
use retroimpact::emu::model::{short_label, Document};
use retroimpact::emu::settings::RenderSettings;
use retroimpact::playback::Timeline;
use retroimpact::render::{build_sheet_timed, LivePicture, LiveSheet, Region};
use retroimpact::session::Prefs;
use std::collections::HashMap;
use std::sync::{mpsc, Arc};
use std::time::Instant;

pub const SPEEDS: [f64; 7] = [1.0, 2.0, 5.0, 10.0, 25.0, 50.0, 100.0];
/// Extra pixels drawn around a finished sheet, so that a feeding paper is not redrawn every frame.
const PAD: f32 = 260.0;

struct SheetTex {
    pic: LivePicture,
    /// The two textures of the picture, as the window knows them.
    tid: [egui::TextureId; 2],
}

fn drop_tex(gfx: &mut Gfx, t: SheetTex) {
    for tid in t.tid {
        gfx.free(tid);
    }
}

pub struct Playback {
    /// The tab being played and the page to start at.
    pub tab: u64,
    pub doc: Arc<Document>,
    settings: RenderSettings,
    start_page: usize,
    building: Option<mpsc::Receiver<Timeline>>,
    tl: Option<Arc<Timeline>>,
    t: f64,
    playing: bool,
    zoom: f32,
    last: Instant,
    audio: Option<Audio>,
    sound_error: String,
    sheets: HashMap<usize, LiveSheet>,
    tex: HashMap<usize, SheetTex>,
}

fn clock(s: f64) -> String {
    let s = s.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

impl Playback {
    pub fn new(ctx: &egui::Context, tab: u64, doc: Arc<Document>, mut settings: RenderSettings, pages: Vec<usize>, start_page: usize) -> Playback {
        settings.rotation = 0;
        let (tx, rx) = mpsc::channel();
        let (d, s, c) = (doc.clone(), settings.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Timeline::build(&d, &pages, &s));
            c.request_repaint();
        });
        Playback { tab, doc, settings, start_page, building: Some(rx), tl: None, t: 0.0, playing: true, zoom: 1.0, last: Instant::now(), audio: None, sound_error: String::new(), sheets: HashMap::new(), tex: HashMap::new() }
    }

    pub fn release(&mut self, gfx: &mut Gfx) {
        self.audio = None;
        for (_, t) in self.tex.drain() {
            drop_tex(gfx, t);
        }
        self.sheets.clear();
    }

    fn seek(&mut self, t: f64) {
        if let Some(tl) = &self.tl {
            self.t = t.clamp(0.0, tl.duration);
        }
    }

    fn toggle(&mut self) {
        if let Some(tl) = &self.tl {
            if !self.playing && self.t >= tl.duration {
                self.t = 0.0;
            }
        }
        self.playing = !self.playing;
    }

    /// Move to the start of the sheet `step` sheets from this one.
    fn step_sheet(&mut self, step: i32) {
        let Some(tl) = &self.tl else { return };
        let here = tl.state(self.t).sheet;
        // "back" first returns to the top of the sheet that is printing
        let target = if step < 0 && self.t > tl.sheet_start(here) + 1.0 { here as i32 } else { here as i32 + step };
        let t = if target >= tl.sheets.len() as i32 { tl.duration } else { tl.sheet_start(target.max(0) as usize) };
        let t = if target <= 0 { 0.0 } else { t };
        self.seek(t);
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, gfx: &mut Gfx, prefs: &mut Prefs, actions: &mut Vec<Action>) {
        if let Some(rx) = &self.building {
            if let Ok(tl) = rx.try_recv() {
                let slot = tl.sheets.iter().position(|s| s.page >= self.start_page).unwrap_or(0);
                self.t = if slot == 0 { 0.0 } else { tl.sheet_start(slot) };
                self.tl = Some(Arc::new(tl));
                self.building = None;
                self.last = Instant::now();
            }
        }
        let Some(tl) = self.tl.clone() else {
            ui.centered_and_justified(|ui| ui.label("Working out the printer's movements…"));
            if ui.input(|i| i.key_pressed(Key::Escape)) {
                actions.push(Action::StopPlayback);
            }
            return;
        };
        let speed = SPEEDS.iter().copied().min_by(|a, b| (a - prefs.play_speed).abs().total_cmp(&(b - prefs.play_speed).abs())).unwrap_or(1.0);

        // the clock; a stalled window does not skip ahead
        let dt = self.last.elapsed().as_secs_f64().min(0.1);
        self.last = Instant::now();
        if self.playing {
            self.t += dt * speed;
            if self.t >= tl.duration {
                self.t = tl.duration;
                self.playing = false;
            }
        }
        if !ui.ctx().wants_keyboard_input() {
            let (space, esc, left, right, home) = ui.input_mut(|i| {
                let none = egui::Modifiers::NONE;
                (i.consume_key(none, Key::Space), i.consume_key(none, Key::Escape), i.consume_key(none, Key::ArrowLeft), i.consume_key(none, Key::ArrowRight), i.consume_key(none, Key::Home))
            });
            if space {
                self.toggle();
            }
            if esc {
                actions.push(Action::StopPlayback);
            }
            if left {
                self.seek(self.t - 2.0 * speed);
            }
            if right {
                self.seek(self.t + 2.0 * speed);
            }
            if home {
                self.seek(0.0);
            }
        }

        egui::TopBottomPanel::bottom("playback-controls").show_inside(ui, |ui| self.controls(ui, &tl, speed, prefs, actions));
        egui::CentralPanel::default().frame(egui::Frame::new()).show_inside(ui, |ui| self.scene(ui, &tl, speed, dt, gfx, prefs));

        if prefs.play_sound && self.audio.is_none() && self.sound_error.is_empty() {
            match Audio::start(tl.clone()) {
                Ok(a) => self.audio = Some(a),
                Err(e) => self.sound_error = e,
            }
        } else if !prefs.play_sound {
            self.audio = None;
            self.sound_error.clear();
        }
        if let Some(a) = &self.audio {
            a.cue(self.t, speed, self.playing, prefs.play_volume);
        }
        if self.playing {
            ui.ctx().request_repaint();
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui, tl: &Timeline, speed: f64, prefs: &mut Prefs, actions: &mut Vec<Action>) {
        ui.add_space(4.0);
        let mut t = self.t;
        ui.spacing_mut().slider_width = (ui.available_width() - 16.0).max(100.0);
        if ui.add(egui::Slider::new(&mut t, 0.0..=tl.duration).show_value(false)).changed() {
            self.seek(t);
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("⏮").on_hover_text("Back a page (Home: back to the beginning)").clicked() {
                self.step_sheet(-1);
            }
            if ui.add(egui::Button::new(if self.playing { "⏸ Pause" } else { "▶ Play" }).min_size(Vec2::new(78.0, 0.0))).on_hover_text("Space").clicked() {
                self.toggle();
            }
            if ui.button("⏭").on_hover_text("On to the next page").clicked() {
                self.step_sheet(1);
            }
            ui.separator();
            ui.label("Speed");
            for v in SPEEDS {
                let label = if v == 1.0 { "Real".to_string() } else { format!("{v:.0}x") };
                if ui.selectable_label(v == speed, label).clicked() {
                    prefs.play_speed = v;
                }
            }
            ui.separator();
            let state = tl.state(self.t);
            let page = tl.sheets.get(state.sheet).map_or(0, |s| s.page + 1);
            ui.label(format!("Page {page} of {}", self.doc.n_pages()));
            ui.label(format!("{} / {}", clock(self.t), clock(tl.duration))).on_hover_text("Time on the real printer");
            if speed > 1.0 {
                ui.weak(format!("{} left at {speed:.0}x", clock((tl.duration - self.t) / speed)));
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut prefs.play_follow, "Follow the head").on_hover_text("Off: watch the whole page");
            ui.label("Zoom");
            ui.spacing_mut().slider_width = 100.0;
            ui.add(egui::Slider::new(&mut self.zoom, 0.5..=3.0).logarithmic(true).show_value(false));
            ui.separator();
            ui.checkbox(&mut prefs.play_sound, "Sound");
            ui.add_enabled(prefs.play_sound, egui::Slider::new(&mut prefs.play_volume, 0.0..=1.0).show_value(false)).on_hover_text("Volume");
            if !self.sound_error.is_empty() {
                ui.colored_label(Color32::LIGHT_RED, &self.sound_error);
            }
            ui.separator();
            let key = tl.sheets.get(tl.state(self.t).sheet).and_then(|s| self.doc.pages.get(s.page)).map(|p| p.profile_key.as_str()).filter(|k| !k.is_empty()).unwrap_or(self.doc.profile.key);
            ui.weak(format!("{}: {:.0} inches a second", short_label(key), retroimpact::playback::mechanics(key).print_ips));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close playback").on_hover_text("Esc").clicked() {
                    actions.push(Action::StopPlayback);
                }
            });
        });
        ui.add_space(2.0);
    }

    fn scene(&mut self, ui: &mut egui::Ui, tl: &Timeline, speed: f64, dt: f64, gfx: &mut Gfx, prefs: &Prefs) {
        let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click());
        if resp.clicked() {
            self.toggle();
        }
        if resp.hovered() {
            let (z, wheel) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta.y));
            self.zoom = (self.zoom * z * (wheel / 500.0).exp()).clamp(0.5, 3.0);
        }
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::from_rgb(31, 32, 36));
        let state = tl.state(self.t);
        let Some(cur) = tl.sheets.get(state.sheet) else {
            painter.text(rect.center(), egui::Align2::CENTER_CENTER, "There is nothing to print", egui::FontId::proportional(16.0), Color32::from_gray(180));
            return;
        };
        let widest = tl.sheets.iter().map(|s| s.width).fold(1.0, f64::max) as f32;
        let ppi = if prefs.play_follow {
            (rect.width() / (widest + 1.4)).min(rect.height() / 4.2)
        } else {
            (rect.width() / (widest + 1.4)).min((rect.height() - 10.0) / (cur.height as f32 + 1.2))
        } * self.zoom;
        // the line of the paper under the head, and where it is on the screen
        let line = if prefs.play_follow { rect.top() + rect.height() * 0.58 } else { rect.top() + 0.15 * ppi + (state.paper_y - cur.top) as f32 * ppi };
        let left = rect.center().x - cur.width as f32 * ppi / 2.0;
        // zoomed in past the window: keep the head in view
        let left = if cur.width as f32 * ppi > rect.width() {
            let want = rect.center().x - state.head_x as f32 * ppi;
            want.clamp(rect.right() - cur.width as f32 * ppi - 20.0, rect.left() + 20.0)
        } else {
            left
        };
        let frame_travel = if self.playing { speed * dt } else { 0.0 };
        let scene = Scene { rect, line, left, ppi, state, tl, t: self.t, frame_travel };
        printhead::behind_paper(&painter, &scene);

        let ppp = ui.ctx().pixels_per_point();
        let rppi = ppi * ppp;
        let mut shown = Vec::new();
        for (slot, sheet) in tl.sheets.iter().enumerate() {
            let top = line + (sheet.top - state.paper_y) as f32 * ppi;
            let x = rect.center().x - sheet.width as f32 * ppi / 2.0;
            let x = if slot == state.sheet { left } else { x };
            let pr = Rect::from_min_size(Pos2::new(x, top), Vec2::new(sheet.width as f32, sheet.height as f32) * ppi);
            let pr = Rect::from_min_size((pr.min.to_vec2() * ppp).round().to_pos2() / ppp, pr.size());
            let vis = pr.intersect(rect);
            if vis.width() < 1.0 || vis.height() < 1.0 || (!prefs.play_follow && slot != state.sheet) {
                continue;
            }
            shown.push(slot);
            painter.rect_filled(pr, 0.0, Color32::from_rgb(236, 234, 226));
            if !self.sheets.contains_key(&slot) {
                let page = &self.doc.pages[sheet.page];
                let buf = gfx.renderer.upload(build_sheet_timed(page, &self.doc, &self.settings, Some(&sheet.times)));
                self.sheets.insert(slot, LiveSheet::new(buf));
            }
            let live = &self.sheets[&slot];
            // finished and untouched sheets stand still; the one being printed gains dots
            let now = if self.t < sheet.first {
                -1.0
            } else if self.t > sheet.last {
                f32::MAX
            } else {
                self.t as f32
            };
            let full = (pr.width() * ppp, pr.height() * ppp);
            let px = |v: f32, max: f32| v.clamp(0.0, max) as i32;
            let need = |pad: f32| {
                let x0 = px(((vis.min.x - pr.min.x) * ppp).floor() - pad, full.0);
                let y0 = px(((vis.min.y - pr.min.y) * ppp).floor() - pad, full.1);
                let x1 = px(((vis.max.x - pr.min.x) * ppp).ceil() + pad, full.0);
                let y1 = px(((vis.max.y - pr.min.y) * ppp).ceil() + pad, full.1);
                Region { x: x0, y: y0, w: (x1 - x0).max(1) as u32, h: (y1 - y0).max(1) as u32 }
            };
            let (seen, mut want) = (need(0.0), need(PAD));
            let max = gfx.renderer.max_tile(&live.buf.sheet, &self.settings, rppi);
            want.w = want.w.min(max);
            want.h = want.h.min(max);
            if !self.tex.get(&slot).is_some_and(|t| t.pic.cap.0 >= want.w && t.pic.cap.1 >= want.h) {
                if let Some(old) = self.tex.remove(&slot) {
                    drop_tex(gfx, old);
                }
                let pic = LivePicture::new(&gfx.renderer, (want.w.next_multiple_of(256), want.h.next_multiple_of(256)));
                let tid = [gfx.register(&pic.tex[0]), gfx.register(&pic.tex[1])];
                self.tex.insert(slot, SheetTex { pic, tid });
            }
            let t = self.tex.get_mut(&slot).unwrap();
            t.pic.update(&mut gfx.renderer, live, &self.settings, rppi, seen, want, now);
            let (r, cap) = (t.pic.region, t.pic.cap);
            let draw = Rect::from_min_size(pr.min + Vec2::new(r.x as f32, r.y as f32) / ppp, Vec2::new(r.w as f32, r.h as f32) / ppp);
            let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(r.w as f32 / cap.0 as f32, r.h as f32 / cap.1 as f32));
            ui.painter_at(vis).image(t.tid[t.pic.front], draw, uv, Color32::WHITE);
        }
        printhead::in_front(&painter, &scene);
        // sheets that have gone past are dropped
        if self.sheets.len() > 4 {
            self.sheets.retain(|k, _| shown.contains(k));
        }
        if self.tex.len() > 4 {
            let gone: Vec<usize> = self.tex.keys().copied().filter(|k| !shown.contains(k)).collect();
            for k in gone {
                if let Some(t) = self.tex.remove(&k) {
                    drop_tex(gfx, t);
                }
            }
        }
    }
}
