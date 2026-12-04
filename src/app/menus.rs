//! The menu bar, the toolbar and the keyboard shortcuts. All of them only queue `Action`s.
use super::icons;
use super::tab::ZoomMode;
use super::{Action, App, Tool, UI_SCALES};
use eframe::egui::{self, Key, KeyboardShortcut, Modifiers};
use retroimpact::emu::charsets::CODEPAGES;
use retroimpact::emu::model::PROFILES;
use retroimpact::emu::samples::SAMPLES;
use retroimpact::emu::settings::LOOK_PRESETS;
use retroimpact::export::Format;

const CBM: [(&str, &str); 4] = [("auto", "Auto-detect"), ("upper", "Uppercase / graphics"), ("lower", "Lower / uppercase"), ("ascii", "ASCII text")];
const MPS_GAP: [(&str, &str); 3] = [("gap", "Authentic: thin gap between lines"), ("fill", "Fill the gap (keeps full height)"), ("close", "Close the gap (picture shrinks)")];
const BLANKS: [(&str, &str); 3] = [("keep", "Keep as sent"), ("collapse", "Collapse runs to one blank line"), ("remove", "Remove all blank lines (single-space)")];
type Newlines = (Option<bool>, Option<bool>, &'static str);
const NEWLINES: [Newlines; 4] = [(None, None, "Auto-detect"), (Some(true), Some(false), "CR = CR+LF"), (Some(false), Some(true), "LF = CR+LF"), (Some(false), Some(false), "Exactly as sent")];
const ZOOMS: [u32; 8] = [25, 50, 75, 100, 150, 200, 300, 400];

const CMD: Modifiers = Modifiers::COMMAND;
const CMD_SHIFT: Modifiers = Modifiers { alt: false, ctrl: false, shift: true, mac_cmd: false, command: true };

fn item(ui: &mut egui::Ui, text: &str, shortcut: &str, enabled: bool) -> bool {
    let clicked = ui.add_enabled(enabled, egui::Button::new(text).shortcut_text(shortcut)).clicked();
    if clicked {
        ui.close();
    }
    clicked
}

/// As in a desktop menu bar: once one menu is open, pointing at another title opens that one instead.
fn follow_pointer(ctx: &egui::Context, titles: &[egui::Response]) {
    let id = egui::Popup::default_response_id;
    if !titles.iter().any(|t| egui::Popup::is_id_open(ctx, id(t))) {
        return;
    }
    if let Some(t) = titles.iter().find(|t| t.hovered() && !egui::Popup::is_id_open(ctx, id(t))) {
        egui::Popup::open_id(ctx, id(t));
        ctx.request_repaint();
    }
}

fn check(ui: &mut egui::Ui, on: bool, text: &str, shortcut: &str, enabled: bool) -> Option<bool> {
    let mark = if on { "✔ " } else { "     " };
    item(ui, &format!("{mark}{text}"), shortcut, enabled).then_some(!on)
}

impl App {
    pub fn shortcuts(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let typing = ctx.wants_keyboard_input();
        let mut hit = |m: Modifiers, k: Key, a: Action| {
            if ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(m, k))) {
                actions.push(a);
            }
        };
        // the ones with Shift come first: a plain Ctrl shortcut would match them too
        hit(CMD_SHIFT, Key::P, Action::VirtualPrinterDialog);
        hit(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab, Action::StepTab(-1));
        hit(Modifiers::CTRL, Key::Tab, Action::StepTab(1));
        hit(CMD, Key::O, Action::Open);
        hit(CMD, Key::W, Action::CloseTab(None));
        // ahead of plain Delete, which removes pages
        hit(CMD, Key::Delete, Action::DeleteFile(None));
        hit(CMD, Key::E, Action::Export(Format::Pdf));
        hit(CMD, Key::T, Action::Export(Format::Tiff));
        hit(CMD, Key::Q, Action::Quit);
        hit(CMD, Key::R, Action::Reroll);
        hit(CMD, Key::Plus, Action::ZoomBy(1.25));
        hit(CMD, Key::Equals, Action::ZoomBy(1.25));
        hit(CMD, Key::Minus, Action::ZoomBy(0.8));
        hit(CMD, Key::Num9, Action::SetZoom(ZoomMode::Width, 1.0));
        hit(CMD, Key::Num8, Action::SetZoom(ZoomMode::Page, 1.0));
        hit(CMD, Key::Num0, Action::SetZoom(ZoomMode::Fixed, 1.0));
        hit(CMD, Key::CloseBracket, Action::Rotate(90));
        hit(CMD, Key::OpenBracket, Action::Rotate(-90));
        hit(CMD, Key::Backspace, Action::ResetRotation);
        hit(Modifiers::NONE, Key::F4, Action::ToggleThumbs);
        hit(Modifiers::NONE, Key::F5, Action::Reload);
        hit(Modifiers::NONE, Key::F8, Action::NextPrinter);
        hit(Modifiers::NONE, Key::F9, Action::Playback);
        if !typing {
            hit(Modifiers::NONE, Key::PageDown, Action::StepPage(1));
            hit(Modifiers::NONE, Key::PageUp, Action::StepPage(-1));
            hit(Modifiers::NONE, Key::H, Action::ToggleTool(Tool::Hand));
            hit(Modifiers::NONE, Key::Z, Action::ToggleTool(Tool::Zoom));
            hit(Modifiers::NONE, Key::Delete, Action::DeleteSelected);
            // Ctrl+C arrives as a copy event
            if ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
                actions.push(Action::CopyPage(None));
            }
        }
    }

    pub fn menu_bar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let has_tab = !self.tabs.is_empty();
        let has_doc = self.tab().is_some_and(|t| t.doc.is_some());
        let has_file = self.tab().is_some_and(|t| t.path.is_some());
        egui::MenuBar::new().ui(ui, |ui| {
            let file = ui.menu_button("File", |ui| {
                if item(ui, "Open raw printer data…", "Ctrl+O", true) {
                    actions.push(Action::Open);
                }
                ui.add_enabled_ui(!self.recent.is_empty(), |ui| {
                    ui.menu_button("Open Recent", |ui| {
                        for p in &self.recent {
                            if item(ui, &p.display().to_string(), "", true) {
                                actions.push(Action::OpenPath(p.clone()));
                            }
                        }
                        ui.separator();
                        if item(ui, "Clear list", "", true) {
                            actions.push(Action::ClearRecent);
                        }
                    });
                });
                ui.menu_button("Load Sample", |ui| {
                    for (i, (name, _)) in SAMPLES.iter().enumerate() {
                        if item(ui, name, "", true) {
                            actions.push(Action::Sample(i));
                        }
                    }
                });
                if let Some(v) = check(ui, self.prefs.reopen_session, "Reopen last files on startup", "", true) {
                    self.prefs.reopen_session = v;
                }
                if item(ui, "Reload", "F5", has_tab) {
                    actions.push(Action::Reload);
                }
                if item(ui, "Close tab", "Ctrl+W", has_tab) {
                    actions.push(Action::CloseTab(None));
                }
                if item(ui, "Save raw data as…", "", has_tab) {
                    actions.push(Action::SaveRaw);
                }
                if item(ui, "Delete this file…", "Ctrl+Del", has_file) {
                    actions.push(Action::DeleteFile(None));
                }
                ui.separator();
                if item(ui, "Virtual printer…", "Ctrl+Shift+P", true) {
                    actions.push(Action::VirtualPrinterDialog);
                }
                ui.separator();
                if item(ui, "Export as PDF…", "Ctrl+E", has_doc) {
                    actions.push(Action::Export(Format::Pdf));
                }
                if item(ui, "Export as TIFF…", "Ctrl+T", has_doc) {
                    actions.push(Action::Export(Format::Tiff));
                }
                if item(ui, "Export as PNG…", "", has_doc) {
                    actions.push(Action::Export(Format::Png));
                }
                ui.separator();
                if item(ui, "Quit", "Ctrl+Q", true) {
                    actions.push(Action::Quit);
                }
            });
            let edit = ui.menu_button("Edit", |ui| {
                if item(ui, "Copy page image", "Ctrl+C", has_doc) {
                    actions.push(Action::CopyPage(None));
                }
                if item(ui, "Re-roll random dots", "Ctrl+R", true) {
                    actions.push(Action::Reroll);
                }
                ui.separator();
                if item(ui, "Reset look to default", "", true) {
                    actions.push(Action::ResetLook);
                }
                if item(ui, "Restore deleted and hidden pages", "", has_doc) {
                    actions.push(Action::RestorePages);
                }
            });
            let view = ui.menu_button("View", |ui| {
                if item(ui, "Zoom in", "Ctrl+=", has_tab) {
                    actions.push(Action::ZoomBy(1.25));
                }
                if item(ui, "Zoom out", "Ctrl+-", has_tab) {
                    actions.push(Action::ZoomBy(0.8));
                }
                if item(ui, "Fit width", "Ctrl+9", has_tab) {
                    actions.push(Action::SetZoom(ZoomMode::Width, 1.0));
                }
                if item(ui, "Fit page", "Ctrl+8", has_tab) {
                    actions.push(Action::SetZoom(ZoomMode::Page, 1.0));
                }
                if item(ui, "Actual size (100%)", "Ctrl+0", has_tab) {
                    actions.push(Action::SetZoom(ZoomMode::Fixed, 1.0));
                }
                ui.separator();
                if check(ui, self.tool == Tool::Hand, "Hand tool (drag to pan)", "H", true).is_some() {
                    actions.push(Action::ToggleTool(Tool::Hand));
                }
                if check(ui, self.tool == Tool::Zoom, "Zoom tool (drag a box; click in, Shift+click out)", "Z", true).is_some() {
                    actions.push(Action::ToggleTool(Tool::Zoom));
                }
                ui.separator();
                if check(ui, self.prefs.columns == 1, "One page across", "", true).is_some() {
                    actions.push(Action::Columns(1));
                }
                if check(ui, self.prefs.columns == 2, "Two pages side by side", "", true).is_some() {
                    actions.push(Action::Columns(2));
                }
                if let Some(v) = check(ui, self.prefs.continuous, "Continuous scrolling", "", true) {
                    actions.push(Action::Continuous(v));
                }
                ui.separator();
                if item(ui, "Rotate view clockwise", "Ctrl+]", has_tab) {
                    actions.push(Action::Rotate(90));
                }
                if item(ui, "Rotate view counter-clockwise", "Ctrl+[", has_tab) {
                    actions.push(Action::Rotate(-90));
                }
                if item(ui, "Reset rotation", "Ctrl+Backspace", has_tab) {
                    actions.push(Action::ResetRotation);
                }
                if let Some(v) = check(ui, self.tab().is_some_and(|t| t.strip), "Banner layout: all pages in one row", "", has_tab) {
                    actions.push(Action::Strip(v));
                }
                ui.separator();
                if check(ui, self.prefs.show_thumbs, "Thumbnails and page organiser", "F4", true).is_some() {
                    actions.push(Action::ToggleThumbs);
                }
                if let Some(v) = check(ui, self.prefs.hide_flagged, "Hide blank and garbled pages", "", true) {
                    actions.push(Action::HideFlagged(v));
                }
                ui.menu_button("Interface size", |ui| {
                    for v in UI_SCALES {
                        let on = (self.prefs.ui_scale - v).abs() < 1e-3;
                        if check(ui, on, &format!("{:.0}%", v * 100.0), "", true).is_some() {
                            actions.push(Action::UiScale(v));
                        }
                    }
                });
                ui.separator();
                if item(ui, "Print-head playback…", "F9", has_doc) {
                    actions.push(Action::Playback);
                }
                ui.separator();
                if item(ui, "Next page", "PgDn", has_doc) {
                    actions.push(Action::StepPage(1));
                }
                if item(ui, "Previous page", "PgUp", has_doc) {
                    actions.push(Action::StepPage(-1));
                }
                if item(ui, "Next tab", "Ctrl+Tab", self.tabs.len() > 1) {
                    actions.push(Action::StepTab(1));
                }
                if item(ui, "Previous tab", "Ctrl+Shift+Tab", self.tabs.len() > 1) {
                    actions.push(Action::StepTab(-1));
                }
            });
            let options = ui.menu_button("Options", |ui| self.options_menu(ui, actions));
            let help = ui.menu_button("Help", |ui| {
                if item(ui, "Supported printers", "", true) {
                    self.show_printers = true;
                }
                if item(ui, "About RetroImpact", "", true) {
                    self.show_about = true;
                }
            });
            follow_pointer(ui.ctx(), &[file.response, edit.response, view.response, options.response, help.response]);
        });
    }

    fn options_menu(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let printer = self.tab().map(|t| t.printer.clone());
        ui.add_enabled_ui(printer.is_some(), |ui| {
            ui.menu_button("Printer (this tab)", |ui| {
                let cur = printer.clone().unwrap_or_default();
                if check(ui, cur == "auto", "Auto-detect printer", "", true).is_some() {
                    actions.push(Action::Printer("auto".into()));
                }
                for p in PROFILES.iter() {
                    if check(ui, cur == p.key, p.label, "", true).is_some() {
                        actions.push(Action::Printer(p.key.into()));
                    }
                }
            });
        });
        if item(ui, "Try next printer", "F8", printer.is_some()) {
            actions.push(Action::NextPrinter);
        }
        let before = self.emu.clone();
        let e = &mut self.emu;
        if let Some(v) = check(ui, e.split_mixed, "Split captures that switch printer type", "", true) {
            e.split_mixed = v;
        }
        let radio = |ui: &mut egui::Ui, title: &str, items: &[(&str, &str)], v: &mut String| {
            ui.menu_button(title, |ui| {
                for (key, label) in items {
                    if check(ui, v == key, label, "", true).is_some() {
                        *v = (*key).into();
                    }
                }
            });
        };
        let mut pages: Vec<(&str, &str)> = vec![("auto", "Printer default")];
        pages.extend(CODEPAGES.iter().copied().filter(|c| c.0 != "auto"));
        radio(ui, "Character set", &pages, &mut e.codepage);
        radio(ui, "Commodore charset", &CBM, &mut e.cbm_charset);
        ui.menu_button("Newlines", |ui| {
            for (cr, lf, label) in NEWLINES {
                if check(ui, e.cr_adds_lf == cr && e.lf_adds_cr == lf, label, "", true).is_some() {
                    e.cr_adds_lf = cr;
                    e.lf_adds_cr = lf;
                }
            }
        });
        radio(ui, "Blank lines", &BLANKS, &mut e.blank_lines);
        ui.separator();
        if let Some(v) = check(ui, e.esc_a_immediate, "ESC A line spacing applies immediately", "", true) {
            e.esc_a_immediate = v;
        }
        radio(ui, "Commodore graphics gap", &MPS_GAP, &mut e.mps_gap);
        if let Some(v) = check(ui, e.skip_blank_ff, "Skip blank form feeds", "", true) {
            e.skip_blank_ff = v;
        }
        if let Some(v) = check(ui, e.honor_page_length, "Honour page-length commands", "", true) {
            e.honor_page_length = v;
        }
        ui.menu_button(format!("Page length: {:.1} in", e.page_length_in), |ui| {
            for (len, label) in [(11.0, "11 in (US continuous)"), (11.69, "11.69 in (A4)"), (12.0, "12 in"), (8.5, "8.5 in"), (14.0, "14 in (legal)")] {
                if check(ui, (e.page_length_in - len).abs() < 1e-6, label, "", true).is_some() {
                    e.page_length_in = len;
                }
            }
        });
        if let Some(v) = check(ui, e.wide_carriage == Some(true), "Wide carriage (13.6 in)", "", true) {
            e.wide_carriage = v.then_some(true);
        }
        if let Some(v) = check(ui, e.force_nlq == Some(true), "Force near-letter-quality", "", true) {
            e.force_nlq = v.then_some(true);
        }
        if *e != before {
            actions.push(Action::EmuChanged);
        }
        ui.separator();
        ui.menu_button("Look presets", |ui| {
            for (i, p) in LOOK_PRESETS.iter().enumerate() {
                if item(ui, p.name, "", true) {
                    actions.push(Action::Look(i));
                }
            }
        });
    }

    pub fn toolbar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let has_doc = self.tab().is_some_and(|t| t.doc.is_some());
        let has_tab = !self.tabs.is_empty();
        let has_file = self.tab().is_some_and(|t| t.path.is_some());
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let mut tool = |ui: &mut egui::Ui, icon: &str, tip: &str, selected: bool, enabled: bool, a: Action| {
                if icons::button(ui, icon, tip, selected, enabled).clicked() {
                    actions.push(a);
                }
            };
            tool(ui, "open", "Open raw printer data (Ctrl+O)", false, true, Action::Open);
            tool(ui, "save", "Export as PDF (Ctrl+E)", false, has_doc, Action::Export(Format::Pdf));
            tool(ui, "reload", "Reload from disk (F5)", false, has_tab, Action::Reload);
            tool(ui, "trash", "Delete this file (Ctrl+Del)", false, has_file, Action::DeleteFile(None));
            tool(ui, "play", "Print-head playback: watch and hear it being printed (F9)", self.playback.is_some(), has_doc, if self.playback.is_some() { Action::StopPlayback } else { Action::Playback });
            tool(ui, "printer", "Virtual printer (Ctrl+Shift+P)", self.vprinter.is_some(), true, Action::VirtualPrinterDialog);
            ui.separator();
            tool(ui, "hand", "Hand tool (H): drag to pan. Middle-mouse drag always pans.", self.tool == Tool::Hand, true, Action::ToggleTool(Tool::Hand));
            tool(ui, "zoom", "Zoom tool (Z): drag a box around what you want to see, or click to zoom in and Shift+click to zoom out", self.tool == Tool::Zoom, true, Action::ToggleTool(Tool::Zoom));
            ui.separator();
            tool(ui, "zoom_out", "Zoom out (Ctrl+-)", false, has_tab, Action::ZoomBy(0.8));
            // zoom box: type a value, or pick from the list
            let current = self.tab().map(|t| t.zoom_text()).unwrap_or_default();
            let id = ui.id().with("zoom-text");
            let focused = ui.memory(|m| m.has_focus(id));
            if !focused {
                self.zoom_entry = current;
            }
            let edit = ui.add_enabled(has_tab, egui::TextEdit::singleline(&mut self.zoom_entry).id(id).desired_width(64.0));
            if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                if let Ok(v) = self.zoom_entry.trim().trim_end_matches('%').trim().parse::<f32>() {
                    actions.push(Action::SetZoom(ZoomMode::Fixed, v.clamp(10.0, 800.0) / 100.0));
                }
            }
            ui.add_enabled_ui(has_tab, |ui| {
                ui.menu_button("⏷", |ui| {
                    if item(ui, "Fit width", "", true) {
                        actions.push(Action::SetZoom(ZoomMode::Width, 1.0));
                    }
                    if item(ui, "Fit page", "", true) {
                        actions.push(Action::SetZoom(ZoomMode::Page, 1.0));
                    }
                    for z in ZOOMS {
                        if item(ui, &format!("{z}%"), "", true) {
                            actions.push(Action::SetZoom(ZoomMode::Fixed, z as f32 / 100.0));
                        }
                    }
                });
            });
            let mut tool = |ui: &mut egui::Ui, icon: &str, tip: &str, selected: bool, enabled: bool, a: Action| {
                if icons::button(ui, icon, tip, selected, enabled).clicked() {
                    actions.push(a);
                }
            };
            tool(ui, "zoom_in", "Zoom in (Ctrl+=)", false, has_tab, Action::ZoomBy(1.25));
            tool(ui, "fit_width", "Fit width (Ctrl+9)", false, has_tab, Action::SetZoom(ZoomMode::Width, 1.0));
            tool(ui, "fit_page", "Fit whole page (Ctrl+8)", false, has_tab, Action::SetZoom(ZoomMode::Page, 1.0));
            ui.separator();
            tool(ui, "one_up", "One page across", self.prefs.columns == 1, true, Action::Columns(1));
            tool(ui, "two_up", "Two pages side by side", self.prefs.columns == 2, true, Action::Columns(2));
            tool(ui, "continuous", "Continuous scrolling (off = one page or spread at a time)", self.prefs.continuous, true, Action::Continuous(!self.prefs.continuous));
            ui.separator();
            tool(ui, "rotate_ccw", "Rotate the view 90° counter-clockwise (Ctrl+[)", false, has_tab, Action::Rotate(-90));
            tool(ui, "rotate_cw", "Rotate the view 90° clockwise (Ctrl+]). Banners from Print Shop print sideways.", false, has_tab, Action::Rotate(90));
            let strip = self.tab().is_some_and(|t| t.strip);
            tool(ui, "banner", "Banner layout: all pages side by side in one row", strip, has_tab, Action::Strip(!strip));
            ui.separator();
            tool(ui, "thumbs", "Thumbnails and page organiser (F4)", self.prefs.show_thumbs, true, Action::ToggleThumbs);
            tool(ui, "prev", "Previous page (PgUp)", false, has_doc, Action::StepPage(-1));
            let (cur, n) = self.tab().map_or((0, 0), |t| (t.current, t.n_pages()));
            let mut page = if n == 0 { 0 } else { cur + 1 };
            if ui.add_enabled(n > 0, egui::DragValue::new(&mut page).range(n.min(1)..=n).speed(0.1).update_while_editing(false)).on_hover_text("Page (click to type a number)").changed() {
                actions.push(Action::GoTo(page.saturating_sub(1)));
            }
            ui.label(format!(" / {n} "));
            let mut tool = |ui: &mut egui::Ui, icon: &str, tip: &str, selected: bool, enabled: bool, a: Action| {
                if icons::button(ui, icon, tip, selected, enabled).clicked() {
                    actions.push(a);
                }
            };
            tool(ui, "next", "Next page (PgDn)", false, has_doc, Action::StepPage(1));
            ui.separator();
            tool(ui, "tractor", "Tractor holes", self.settings.show_holes, true, Action::ToggleHoles);
            tool(ui, "dice", "New random ink, dropouts and jitter (Ctrl+R)", false, true, Action::Reroll);
        });
    }
}
