//! The page view: layout, zoom and pan, the hand and zoom tools, and drawing the sheets from GPU textures.
use super::gfx::{hash_of, settings_key, Gfx, PageTex};
use super::tab::{Tab, ZoomMode, BASE_PPI, MAX_ZOOM, MIN_ZOOM};
use super::{Action, Tool};
use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, PointerButton, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use retroimpact::emu::analyze::describe_run;
use retroimpact::emu::pageset::Item;
use retroimpact::emu::settings::RenderSettings;
use retroimpact::layout::{arrange, rows, shown_items, Opts};
use retroimpact::render::Region;

const PAGE_GAP_IN: f32 = 0.30;
const MARGIN: f32 = 18.0;
/// Page renders per frame; the rest keep their old picture until the next one.
const RENDERS_PER_FRAME: usize = 4;

pub const BACKGROUND: Color32 = Color32::from_rgb(59, 61, 64);

pub struct ViewOpts {
    pub columns: usize,
    pub continuous: bool,
    pub tool: Tool,
}

fn covers(have: &Region, need: &Region) -> bool {
    have.x <= need.x && have.y <= need.y && have.x + have.w as i32 >= need.x + need.w as i32 && have.y + have.h as i32 >= need.y + need.h as i32
}

fn fit_zoom(tab: &Tab, s: &RenderSettings, o: &Opts, view: Vec2, base_ppi: f32) -> f32 {
    let items = tab.pages.items();
    let rows = rows(&items, o);
    if rows.is_empty() {
        return tab.zoom;
    }
    let max_h = rows.iter().flatten().take(64).map(|&p| tab.page_size_in(p, s).1).fold(1.0f32, f32::max);
    let by_height = (view.y - 30.0).max(50.0) / (max_h * base_ppi);
    if tab.strip {
        return by_height.clamp(MIN_ZOOM, MAX_ZOOM); // a banner scrolls sideways: fit its height
    }
    // the widest row, in inches, plus the gap between the pages of a spread
    let mut width = rows.iter().map(|r| r.iter().map(|&p| tab.page_size_in(p, s).0).sum::<f32>() + PAGE_GAP_IN * (r.len() as f32 - 1.0)).fold(1.0f32, f32::max);
    if o.columns == 2 {
        let page = rows.iter().flatten().map(|&p| tab.page_size_in(p, s).0).fold(1.0f32, f32::max);
        width = width.max(2.0 * page + PAGE_GAP_IN);
    }
    let by_width = (view.x - 2.0 * MARGIN - 6.0).max(50.0) / (width * base_ppi);
    let z = if tab.mode == ZoomMode::Page { by_width.min(by_height) } else { by_width };
    z.clamp(MIN_ZOOM, MAX_ZOOM)
}

pub fn canvas_ui(ui: &mut egui::Ui, tab: &mut Tab, base: &RenderSettings, gfx: &mut Gfx, view: &ViewOpts, actions: &mut Vec<Action>) {
    let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, BACKGROUND);
    if tab.doc.is_none() {
        painter.text(rect.center(), Align2::CENTER_CENTER, "Reading printer data…", FontId::proportional(18.0), Color32::from_gray(200));
        return;
    }
    let ctx = ui.ctx().clone();
    let ppp = ctx.pixels_per_point();
    // pages keep their size when the interface is made bigger or smaller
    let base_ppi = BASE_PPI / ctx.zoom_factor();
    let s = tab.settings(base);
    let items = tab.pages.items();
    let mut o = Opts { columns: view.columns, continuous: view.continuous, strip: tab.strip, first: tab.first };

    // where to jump to
    let goto = tab.goto.take().and_then(|target| {
        let vis = tab.pages.visible();
        let p = vis.iter().copied().find(|&p| p >= target).or_else(|| vis.last().copied())?;
        if !o.continuous && !o.strip {
            let pos = vis.iter().position(|&v| v == p).unwrap_or(0);
            let cols = o.columns.max(1);
            tab.first = vis[pos / cols * cols];
            o.first = tab.first;
        }
        Some(p)
    });

    // zoom input
    let zoom_delta = ui.input(|i| i.zoom_delta());
    if resp.contains_pointer() && (zoom_delta - 1.0).abs() > 1e-4 {
        tab.zoom = (tab.zoom * zoom_delta).clamp(MIN_ZOOM, MAX_ZOOM);
        tab.mode = ZoomMode::Fixed;
        tab.anchor = resp.hover_pos();
    }
    if tab.mode != ZoomMode::Fixed {
        tab.zoom = fit_zoom(tab, &s, &o, rect.size(), base_ppi);
    }
    // keep the point under the anchor where it is when the zoom changes
    if tab.laid_zoom > 0.0 && (tab.zoom - tab.laid_zoom).abs() > 1e-6 {
        let f = tab.zoom / tab.laid_zoom;
        let a = tab.anchor.unwrap_or(rect.center());
        let origin = Pos2::new(rect.center().x + tab.pan.x, rect.min.y + tab.pan.y);
        let moved = a - (a - origin) * f;
        tab.pan = Vec2::new(moved.x - rect.center().x, moved.y - rect.min.y);
    }
    tab.anchor = None;
    tab.laid_zoom = tab.zoom;

    let scale = base_ppi * tab.zoom; // points per inch
    let gap = if tab.strip { 0.0 } else { PAGE_GAP_IN * scale };
    let size_pt = |i: usize| {
        let (w, h) = tab.page_size_in(i, &s);
        ((w * scale * ppp).round() / ppp, (h * scale * ppp).round() / ppp)
    };
    let layout = arrange(&items, &o, gap, size_pt);

    // pan: wheel, drag (arrow and hand tools, or the middle button), jumps
    if resp.contains_pointer() {
        let mut scroll = ui.input(|i| i.smooth_scroll_delta);
        if tab.strip && scroll.x == 0.0 && layout.height + 24.0 <= rect.height() {
            scroll = Vec2::new(scroll.y, 0.0); // the wheel scrolls a banner sideways
        }
        tab.pan += scroll;
    }
    let zooming = view.tool == Tool::Zoom;
    if resp.dragged_by(PointerButton::Middle) || (!zooming && resp.dragged_by(PointerButton::Primary)) {
        tab.pan += resp.drag_delta();
    }
    if let Some(p) = goto {
        if let Some(slot) = layout.slots.iter().find(|sl| sl.item == Item::Page(p)) {
            if tab.strip {
                tab.pan.x = -rect.width() / 2.0 + 10.0 - slot.x;
            } else {
                tab.pan.y = 12.0 - slot.y;
            }
        }
        tab.current = p;
        tab.thumb_follow = Some(p);
    }
    if layout.width + 2.0 * MARGIN <= rect.width() {
        tab.pan.x = 0.0;
    } else {
        let limit = (layout.width - rect.width()) / 2.0 + MARGIN;
        tab.pan.x = tab.pan.x.clamp(-limit, limit);
    }
    let min_y = (rect.height() - layout.height - 12.0).min(12.0);
    tab.pan.y = tab.pan.y.clamp(min_y, 12.0);

    // cursor and tools
    if resp.hovered() {
        let dragging = resp.dragged();
        match view.tool {
            Tool::Hand => ctx.set_cursor_icon(if dragging { CursorIcon::Grabbing } else { CursorIcon::Grab }),
            Tool::Zoom => ctx.set_cursor_icon(if ui.input(|i| i.modifiers.shift || i.modifiers.alt) { CursorIcon::ZoomOut } else { CursorIcon::ZoomIn }),
            Tool::Arrow => {}
        }
    }

    let origin = Pos2::new(rect.center().x + tab.pan.x, rect.min.y + tab.pan.y);
    let ppi = base_ppi * tab.zoom * ppp;
    let sk = settings_key(&s);
    let doc = tab.doc.clone().unwrap();
    let mut renders = 0;
    let mut reveal = None;
    let mut context_page = None;
    let mut current = None;
    for slot in &layout.slots {
        let pr = Rect::from_min_size(Pos2::new((origin.x + slot.x) * ppp, (origin.y + slot.y) * ppp).round() / ppp, Vec2::new(slot.w, slot.h));
        let vis = pr.intersect(rect);
        let on_screen = vis.width() > 0.0 && vis.height() > 0.0;
        if let Item::Page(i) = slot.item {
            let reached = if tab.strip { pr.max.x >= rect.min.x + rect.width() / 3.0 } else { pr.max.y >= rect.min.y + rect.height() / 3.0 };
            if current.is_none() && reached {
                current = Some(i);
            }
        }
        if !on_screen {
            continue;
        }
        match slot.item {
            Item::Gap(a, b) => {
                let hit = ui.interact(pr, ui.id().with(("gap", a)), Sense::click());
                painter.rect_filled(pr, 6.0, if hit.hovered() { Color32::from_gray(95) } else { Color32::from_rgb(69, 72, 76) });
                painter.rect_stroke(pr, 6.0, Stroke::new(1.0_f32, Color32::from_rgb(138, 141, 146)), StrokeKind::Inside);
                let text = if tab.strip { "hidden".to_string() } else { format!("{} - click to show", describe_run(a, b, &tab.pages.flags)) };
                painter.text(pr.center(), Align2::CENTER_CENTER, text, FontId::proportional(12.0), Color32::from_gray(220));
                let why = tab.pages.flags.get(&a).map(|f| f.reason.clone()).unwrap_or_default();
                if hit.on_hover_text(why).clicked() {
                    reveal = Some((a, b));
                }
            }
            Item::Page(i) => {
                if !tab.strip {
                    painter.rect_filled(pr.translate(Vec2::new(3.0, 3.0)), 0.0, Color32::from_black_alpha(70));
                }
                painter.rect_filled(pr, 0.0, Color32::from_rgb(236, 234, 226));
                if resp.secondary_clicked() && resp.interact_pointer_pos().is_some_and(|p| pr.contains(p)) {
                    context_page = Some(i);
                }
                let sheet = gfx.sheet(&mut tab.sheets, &doc, i, &s);
                let wd = (slot.w * ppp).round() as i64;
                let hd = (slot.h * ppp).round() as i64;
                // the pixel rectangle we need, a little more than what is visible so small pans need no re-render
                let pad = 160.0;
                let x0 = ((vis.min.x - pr.min.x) * ppp - pad).floor().max(0.0) as i32;
                let y0 = ((vis.min.y - pr.min.y) * ppp - pad).floor().max(0.0) as i32;
                let x1 = (((vis.max.x - pr.min.x) * ppp + pad).ceil() as i64).min(wd) as i32;
                let y1 = (((vis.max.y - pr.min.y) * ppp + pad).ceil() as i64).min(hd) as i32;
                let max_tile = gfx.renderer.max_tile(&sheet.sheet, &s, ppi);
                let need = Region { x: x0, y: y0, w: ((x1 - x0).max(1) as u32).min(max_tile), h: ((y1 - y0).max(1) as u32).min(max_tile) };
                let key = sk ^ hash_of(&(ppi.to_bits(), i));
                let visible = Region {
                    x: ((vis.min.x - pr.min.x) * ppp).floor().max(0.0) as i32,
                    y: ((vis.min.y - pr.min.y) * ppp).floor().max(0.0) as i32,
                    w: ((vis.width() * ppp).floor() as u32).min(need.w),
                    h: ((vis.height() * ppp).floor() as u32).min(need.h),
                };
                let fresh = tab.tex.get(&i).is_some_and(|t| t.key == key && covers(&t.region, &visible));
                if !fresh {
                    if renders < RENDERS_PER_FRAME {
                        renders += 1;
                        let reuse = tab.tex.get(&i).is_some_and(|t| t.cap.0 >= need.w && t.cap.1 >= need.h);
                        if !reuse {
                            if let Some(old) = tab.tex.remove(&i) {
                                gfx.free(old.tid);
                            }
                            let cap = (need.w.max(256), need.h.max(256));
                            let tex = gfx.renderer.out_texture(cap.0, cap.1);
                            let tid = gfx.register(&tex);
                            tab.tex.insert(i, PageTex { key: 0, ppi, region: need, cap, tex, tid, used: gfx.frame });
                        }
                        let t = tab.tex.get_mut(&i).unwrap();
                        t.region = gfx.renderer.render_into(sheet, &s, ppi, need, &t.tex);
                        t.ppi = ppi;
                        t.key = key;
                    } else {
                        ctx.request_repaint();
                    }
                }
                if let Some(t) = tab.tex.get_mut(&i) {
                    t.used = gfx.frame;
                    let r = t.region;
                    let k = ppi / t.ppi / ppp; // an older picture is shown scaled until it is redrawn
                    let draw = Rect::from_min_size(pr.min + Vec2::new(r.x as f32, r.y as f32) * k, Vec2::new(r.w as f32, r.h as f32) * k);
                    let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(r.w as f32 / t.cap.0 as f32, r.h as f32 / t.cap.1 as f32));
                    ui.painter_at(vis).image(t.tid, draw, uv, Color32::WHITE);
                }
                if !tab.strip {
                    painter.text(pr.left_top() + Vec2::new(2.0, -2.0), Align2::LEFT_BOTTOM, format!("{}", i + 1), FontId::proportional(10.0), Color32::from_gray(180));
                }
            }
        }
    }
    if layout.slots.is_empty() {
        painter.text(rect.center(), Align2::CENTER_CENTER, "No pages to show (Edit > Restore deleted and hidden pages)", FontId::proportional(15.0), Color32::from_gray(200));
    }
    // single spread: only report pages of that spread
    let now = current.or_else(|| shown_items(&items, &o).iter().find_map(|it| if let Item::Page(p) = it { Some(*p) } else { None }));
    if goto.is_none() {
        if let Some(p) = now {
            if p != tab.current {
                tab.current = p;
                tab.thumb_follow = Some(p);
            }
        }
    }

    // the zoom tool: drag a box to fill the window with it, click zooms in, Shift+click out
    if zooming {
        let start_id = ui.id().with("zoom-box");
        if resp.drag_started_by(PointerButton::Primary) {
            if let Some(p) = ui.input(|i| i.pointer.press_origin()) {
                ctx.data_mut(|d| d.insert_temp(start_id, p));
            }
        }
        let start: Option<Pos2> = ctx.data(|d| d.get_temp(start_id));
        if let (Some(a), Some(b)) = (start, resp.interact_pointer_pos()) {
            let band = Rect::from_two_pos(a, b).intersect(rect);
            if resp.dragged_by(PointerButton::Primary) {
                painter.rect_filled(band, 0.0, Color32::from_rgba_unmultiplied(120, 170, 255, 40));
                painter.rect_stroke(band, 0.0, Stroke::new(1.0_f32, Color32::from_rgb(150, 190, 255)), StrokeKind::Inside);
            }
            if resp.drag_stopped_by(PointerButton::Primary) {
                if band.width() >= 6.0 && band.height() >= 6.0 {
                    let f = (rect.width() / band.width()).min(rect.height() / band.height()) * 0.97;
                    let z = (tab.zoom * f).clamp(MIN_ZOOM, MAX_ZOOM);
                    // put the centre of the box in the centre of the window
                    let o = Pos2::new(rect.center().x + tab.pan.x, rect.min.y + tab.pan.y);
                    let moved = rect.center() - (band.center() - o) * (z / tab.zoom);
                    tab.pan = Vec2::new(moved.x - rect.center().x, moved.y - rect.min.y);
                    tab.zoom = z;
                    tab.laid_zoom = z;
                    tab.mode = ZoomMode::Fixed;
                }
                ctx.data_mut(|d| d.remove::<Pos2>(start_id));
                ctx.request_repaint();
            }
        }
        if resp.clicked() {
            let out = ui.input(|i| i.modifiers.shift || i.modifiers.alt);
            tab.zoom = (tab.zoom * if out { 0.8 } else { 1.25 }).clamp(MIN_ZOOM, MAX_ZOOM);
            tab.mode = ZoomMode::Fixed;
            tab.anchor = resp.interact_pointer_pos();
            ctx.request_repaint();
        }
    } else if resp.double_clicked() {
        tab.mode = ZoomMode::Width;
    }

    // right-click menu on a sheet
    let menu_id = ui.id().with("context-page");
    if let Some(p) = context_page {
        ctx.data_mut(|d| d.insert_temp(menu_id, p));
    }
    if let Some(p) = ctx.data(|d| d.get_temp::<usize>(menu_id)) {
        resp.context_menu(|ui| {
            ui.label(format!("Page {}", p + 1));
            ui.separator();
            if ui.button("Copy page image").clicked() {
                actions.push(Action::CopyPage(Some(p)));
            }
            if ui.button("Hide page").clicked() {
                actions.push(Action::HidePages(vec![p]));
            }
            if ui.button("Delete page").clicked() {
                actions.push(Action::DeletePages(vec![p]));
            }
        });
    }

    if let Some((a, b)) = reveal {
        tab.pages.reveal(a, b);
    }
    // forget textures and dots of sheets that were not on screen
    if tab.tex.len() > 12 {
        let old: Vec<usize> = tab.tex.iter().filter(|(_, t)| t.used != gfx.frame).map(|(&k, _)| k).collect();
        for k in old {
            if let Some(t) = tab.tex.remove(&k) {
                gfx.free(t.tid);
            }
        }
    }
    if tab.sheets.len() > 16 {
        let frame = gfx.frame;
        tab.sheets.retain(|_, c| c.used == frame);
    }
}
