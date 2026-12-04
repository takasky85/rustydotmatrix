//! Thumbnail rail: a small picture of every sheet, with page organising (delete, hide, restore).
use super::gfx::{hash_of, settings_key, Gfx, Thumb};
use super::tab::Tab;
use super::Action;
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use retroimpact::emu::analyze::describe_run;
use retroimpact::emu::pageset::Item;
use retroimpact::emu::settings::RenderSettings;

pub const THUMB_MIN: f32 = 56.0;
pub const THUMB_MAX: f32 = 360.0;
const DRAWS_PER_FRAME: usize = 3;
const KEEP: usize = 300;

pub fn thumbs_ui(ui: &mut egui::Ui, tab: &mut Tab, base: &RenderSettings, gfx: &mut Gfx, width: &mut f32, actions: &mut Vec<Action>) {
    ui.strong(format!("Pages ({})", tab.pages.visible().len()));
    let selected: Vec<usize> = tab.selected.iter().copied().collect();
    ui.horizontal_wrapped(|ui| {
        if ui.add_enabled(!selected.is_empty(), egui::Button::new("Delete")).on_hover_text("Delete the selected pages (Del). They are left out of the view and of exports; Restore brings them back.").clicked() {
            actions.push(Action::DeletePages(selected.clone()));
        }
        if ui.add_enabled(!selected.is_empty(), egui::Button::new("Hide")).on_hover_text("Hide the selected pages behind a marker").clicked() {
            actions.push(Action::HidePages(selected.clone()));
        }
        let anything = !tab.pages.deleted.is_empty() || !tab.pages.hidden().is_empty() || !tab.pages.revealed.is_empty();
        if ui.add_enabled(anything, egui::Button::new("Restore")).on_hover_text("Bring back deleted pages and show every hidden page").clicked() {
            actions.push(Action::RestorePages);
        }
    });
    ui.spacing_mut().slider_width = (ui.available_width() - 16.0).max(60.0);
    ui.add(egui::Slider::new(width, THUMB_MIN..=THUMB_MAX).show_value(false)).on_hover_text("Thumbnail size (Ctrl + mouse wheel works too). Make the panel wider for more pages in a row.");
    let note = {
        let (h, d) = (tab.pages.hidden().len(), tab.pages.deleted.len());
        let mut v = Vec::new();
        if h > 0 {
            v.push(format!("{h} hidden"));
        }
        if d > 0 {
            v.push(format!("{d} deleted"));
        }
        v.join(", ")
    };
    if !note.is_empty() {
        ui.small(note);
    }
    let Some(doc) = tab.doc.clone() else { return };
    if ui.rect_contains_pointer(ui.max_rect()) {
        let z = ui.input(|i| i.zoom_delta());
        if (z - 1.0).abs() > 1e-4 {
            *width = (*width * z).clamp(THUMB_MIN, THUMB_MAX);
        }
    }

    let s = tab.settings(base);
    let items = tab.pages.items();
    let ppp = ui.ctx().pixels_per_point();
    let w = width.round();
    let first = items.iter().find_map(|i| if let Item::Page(p) = i { Some(*p) } else { None }).unwrap_or(0);
    let (pw, ph) = tab.page_size_in(first, &s);
    let h = (w * ph / pw).max(20.0);
    let cell = Vec2::new(w + 10.0, h + 24.0);
    let follow = tab.thumb_follow.take();
    let key = settings_key(&s) ^ hash_of(&((w * ppp).round() as u32));
    let mut draws = 0;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let cols = ((ui.available_width() / cell.x).floor() as usize).max(1);
        let rows = items.len().div_ceil(cols);
        let (area, _) = ui.allocate_exact_size(Vec2::new(cols as f32 * cell.x, rows as f32 * cell.y), Sense::hover());
        let clip = ui.clip_rect();
        let cell_rect = |n: usize| Rect::from_min_size(area.min + Vec2::new((n % cols) as f32 * cell.x, (n / cols) as f32 * cell.y), cell);
        if let Some(p) = follow {
            if let Some(n) = items.iter().position(|i| *i == Item::Page(p)) {
                ui.scroll_to_rect(cell_rect(n), None);
            }
        }
        // only the rows that can be seen: a capture can have thousands of sheets
        let top = (((clip.min.y - area.min.y) / cell.y).floor().max(0.0) as usize) * cols;
        let bottom = ((((clip.max.y - area.min.y) / cell.y).ceil().max(0.0) as usize) * cols).min(items.len());
        for n in top..bottom {
            let r = cell_rect(n);
            let pic = Rect::from_min_size(r.min + Vec2::new(5.0, 3.0), Vec2::new(w, h));
            match items[n] {
                Item::Gap(a, b) => {
                    let resp = ui.interact(r, ui.id().with(("tgap", a)), Sense::click());
                    let painter = ui.painter();
                    painter.rect_filled(pic, 6.0, Color32::from_rgb(69, 72, 76));
                    painter.rect_stroke(pic, 6.0, Stroke::new(1.0_f32, Color32::from_rgb(138, 141, 146)), StrokeKind::Inside);
                    painter.text(pic.center(), Align2::CENTER_CENTER, "hidden", FontId::proportional(11.0), Color32::from_gray(220));
                    painter.text(Pos2::new(r.center().x, pic.max.y + 3.0), Align2::CENTER_TOP, format!("{}-{}", a + 1, b + 1), FontId::proportional(11.0), ui.visuals().weak_text_color());
                    if resp.on_hover_text(format!("{}\nDouble-click to show these pages", describe_run(a, b, &tab.pages.flags))).double_clicked() {
                        actions.push(Action::Reveal(a, b));
                    }
                }
                Item::Page(i) => {
                    let resp = ui.interact(r, ui.id().with(("thumb", i)), Sense::click());
                    let (pw, ph) = tab.page_size_in(i, &s);
                    let fit = (w / pw).min(h / ph);
                    let pic = Rect::from_center_size(pic.center(), Vec2::new(pw, ph) * fit);
                    let stale = tab.thumbs.get(&i).map_or(true, |t| t.key != key);
                    if stale {
                        if draws < DRAWS_PER_FRAME {
                            draws += 1;
                            let (_tex, tid) = gfx.thumbnail(&doc, i, &s, pw, (pic.width() * ppp).round().max(8.0) as u32);
                            if let Some(old) = tab.thumbs.insert(i, Thumb { key, tid, used: gfx.frame }) {
                                gfx.free(old.tid);
                            }
                        } else {
                            ui.ctx().request_repaint();
                        }
                    }
                    let painter = ui.painter();
                    let sel = tab.selected.contains(&i);
                    if sel {
                        painter.rect_filled(r.shrink(1.0), 4.0, ui.visuals().selection.bg_fill.gamma_multiply(0.7));
                    }
                    painter.rect_filled(pic, 0.0, Color32::from_rgb(236, 234, 226));
                    if let Some(t) = tab.thumbs.get_mut(&i) {
                        t.used = gfx.frame;
                        painter.image(t.tid, pic, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                    }
                    if i == tab.current {
                        painter.rect_stroke(pic.expand(1.5), 0.0, Stroke::new(2.0_f32, Color32::from_rgb(90, 160, 255)), StrokeKind::Outside);
                    }
                    let flag = tab.pages.flags.get(&i);
                    let label = if flag.is_some() { format!("{} (flagged)", i + 1) } else { format!("{}", i + 1) };
                    painter.text(Pos2::new(r.center().x, r.max.y - 18.0), Align2::CENTER_TOP, label, FontId::proportional(11.0), ui.visuals().text_color());
                    let resp = match flag {
                        Some(f) => resp.on_hover_text(f.reason.clone()),
                        None => resp,
                    };
                    if resp.clicked() {
                        let m = ui.input(|i| i.modifiers);
                        if m.shift {
                            let (a, b) = (tab.select_from.min(i), tab.select_from.max(i));
                            tab.selected = tab.pages.visible().into_iter().filter(|p| (a..=b).contains(p)).collect();
                        } else if m.command {
                            if !tab.selected.remove(&i) {
                                tab.selected.insert(i);
                            }
                            tab.select_from = i;
                        } else {
                            tab.selected = [i].into();
                            tab.select_from = i;
                            tab.goto = Some(i);
                        }
                    }
                    if resp.secondary_clicked() && !tab.selected.contains(&i) {
                        tab.selected = [i].into();
                        tab.select_from = i;
                    }
                    resp.context_menu(|ui| {
                        let sel: Vec<usize> = tab.selected.iter().copied().collect();
                        if ui.button(format!("Delete {} page(s)", sel.len())).clicked() {
                            actions.push(Action::DeletePages(sel.clone()));
                        }
                        if ui.button(format!("Hide {} page(s) as junk", sel.len())).clicked() {
                            actions.push(Action::HidePages(sel.clone()));
                        }
                        ui.separator();
                        if ui.button("Select all").clicked() {
                            tab.selected = tab.pages.visible().into_iter().collect();
                        }
                        if ui.button("Restore deleted and hidden pages").clicked() {
                            actions.push(Action::RestorePages);
                        }
                    });
                }
            }
        }
    });
    if tab.thumbs.len() > KEEP {
        let old: Vec<usize> = tab.thumbs.iter().filter(|(_, t)| t.used != gfx.frame).map(|(&k, _)| k).collect();
        for k in old {
            if let Some(t) = tab.thumbs.remove(&k) {
                gfx.free(t.tid);
            }
        }
    }
}
