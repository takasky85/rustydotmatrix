//! The left column (look, info, printer buttons), the tab strip and the status bar.
use super::{Action, App};
use eframe::egui::{self, Color32};
use retroimpact::emu::emulate::thousands;
use retroimpact::emu::model::{profile, short_label, Document, PROFILES};
use retroimpact::emu::settings::{RenderSettings, INK_SETS, LOOK_PRESETS, PAPERS, PIN_SHAPES, RIBBONS};

fn detected_label(doc: &Document) -> String {
    if doc.detected == "mixed" {
        "mixed capture".into()
    } else {
        profile(&doc.detected).unwrap_or(doc.profile).label.to_string()
    }
}

fn info_lines(doc: &Document) -> Vec<String> {
    let mut v = vec![format!("Printer: {}", detected_label(doc))];
    if doc.detected == "mixed" {
        v.extend(doc.notes.iter().map(|n| format!("  {n}")));
    }
    v.extend(doc.fixes.iter().map(|f| format!("Repaired: {f}")));
    v.extend(doc.warnings.iter().map(|w| format!("Warning: {w}")));
    let colours = doc.colors_used();
    if !colours.is_empty() {
        v.push(format!("Colour ribbon: {}", colours.join(", ")));
    }
    v.push(format!("Pages: {}", doc.pages.len()));
    v.push(format!("Dots: {}", thousands(doc.pages.iter().map(|p| p.n_dots()).sum())));
    v.push(format!("Unknown commands: {}", doc.n_unknown));
    v
}

/// The preset the settings currently match, if any.
fn current_look(s: &RenderSettings) -> &'static str {
    LOOK_PRESETS
        .iter()
        .find(|p| {
            let mut t = s.clone();
            t.apply_look(p);
            !s.clean && t == *s
        })
        .map_or("Custom", |p| p.name)
}

fn slider(ui: &mut egui::Ui, v: &mut f64, range: std::ops::RangeInclusive<f64>, title: &str, tip: &str) {
    ui.label(title).on_hover_text(tip);
    ui.add(egui::Slider::new(v, range).fixed_decimals(2)).on_hover_text(tip);
}

fn combo<'a>(ui: &mut egui::Ui, id: &str, v: &mut String, items: impl Iterator<Item = (&'a str, &'a str)> + Clone) {
    let shown = items.clone().find(|i| i.0 == v).map_or("Custom", |i| i.1);
    egui::ComboBox::from_id_salt(id).width(ui.available_width() - 12.0).selected_text(shown).show_ui(ui, |ui| {
        for (key, label) in items {
            if ui.selectable_label(v == key, label).clicked() {
                *v = key.into();
            }
        }
    });
}

impl App {
    pub fn look_panel(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.spacing_mut().slider_width = (ui.available_width() - 70.0).max(80.0);
        ui.label("Look");
        egui::ComboBox::from_id_salt("look").width(ui.available_width() - 12.0).selected_text(current_look(&self.settings)).show_ui(ui, |ui| {
            for (i, p) in LOOK_PRESETS.iter().enumerate() {
                if ui.selectable_label(false, p.name).clicked() {
                    actions.push(Action::Look(i));
                }
            }
        });
        let s = &mut self.settings;
        ui.checkbox(&mut s.clean, "Clean dots (no paper or ribbon simulation)");
        let clean = s.clean;
        egui::CollapsingHeader::new("Print head").default_open(true).show(ui, |ui| {
            slider(ui, &mut s.dot_size, 0.5..=1.6, "Dot size", "Diameter of each pin strike relative to the printer's real pin size.");
            ui.add_enabled_ui(!clean, |ui| {
                slider(ui, &mut s.density, 0.0..=1.0, "Density", "1 = every dot strikes cleanly. Lower = weak and missing strikes.");
                ui.label("Pin shape");
                combo(ui, "pin", &mut s.pin_shape, PIN_SHAPES.iter().map(|p| (p.0, p.1)));
            });
        });
        egui::CollapsingHeader::new("Ribbon").default_open(true).show(ui, |ui| {
            ui.add_enabled_ui(!clean, |ui| {
                slider(ui, &mut s.saturation, 0.05..=1.5, "Saturation", "How much ink the ribbon deposits: pale and grey to dense and black.");
                slider(ui, &mut s.ribbon_wear, 0.0..=1.0, "Wear / streaks", "Line-to-line ink variation and tired pins.");
            });
            ui.label("Colour");
            combo(ui, "ribbon", &mut s.ribbon, RIBBONS.iter().map(|p| (p.0, p.1)));
            ui.checkbox(&mut s.color_ribbon, "Colour ribbon (ESC r colour changes)");
            ui.label("Colour inks");
            combo(ui, "inks", &mut s.ink_set, INK_SETS.iter().map(|p| (p.0, p.1)).chain(std::iter::once(("custom", "Custom (your own three inks)"))));
            ui.horizontal(|ui| {
                for (n, (ink, name)) in [(1u8, "Magenta"), (2, "Cyan"), (4, "Yellow")].into_iter().enumerate() {
                    let mut tones = [s.ink_rgb(1), s.ink_rgb(2), s.ink_rgb(4)];
                    let mut rgb = [tones[n].0, tones[n].1, tones[n].2];
                    let _ = ink;
                    if ui.color_edit_button_srgb(&mut rgb).on_hover_text(format!("Choose the {name} ink")).changed() {
                        tones[n] = (rgb[0], rgb[1], rgb[2]);
                        s.custom_inks = tones.iter().map(|t| format!("#{:02x}{:02x}{:02x}", t.0, t.1, t.2)).collect::<Vec<_>>().join(",");
                        s.ink_set = "custom".into();
                    }
                    ui.small(name);
                }
            });
        });
        egui::CollapsingHeader::new("Mechanics").default_open(true).show(ui, |ui| {
            ui.add_enabled_ui(!clean, |ui| {
                slider(ui, &mut s.misalign, 0.0..=1.0, "Head misalignment", "Left-to-right and right-to-left passes land slightly apart.");
                slider(ui, &mut s.jitter, 0.0..=1.0, "Dot jitter", "Random error in where each dot lands.");
                slider(ui, &mut s.impact, 0.0..=1.0, "Paper impact", "Embossed dents around strikes.");
            });
        });
        egui::CollapsingHeader::new("Paper").default_open(true).show(ui, |ui| {
            combo(ui, "paper", &mut s.paper, PAPERS.iter().map(|p| (p.key, p.label)));
            ui.add_enabled_ui(!clean, |ui| slider(ui, &mut s.paper_texture, 0.0..=1.0, "Texture / ageing", "Paper grain and yellowing."));
            ui.checkbox(&mut s.show_holes, "Show tractor holes");
        });
        ui.horizontal(|ui| {
            ui.label("Random seed");
            ui.add(egui::DragValue::new(&mut s.seed).range(0..=999_999));
            if ui.button("Reroll").clicked() {
                actions.push(Action::Reroll);
            }
        });
        s.clamp();
        if let Some(doc) = self.tab().and_then(|t| t.doc.clone()) {
            ui.separator();
            for line in info_lines(&doc) {
                ui.add(egui::Label::new(egui::RichText::new(line).small()).wrap().selectable(true));
            }
        }
    }

    /// Always visible at the bottom of the left column. The choice belongs to the tab that is showing.
    pub fn printer_picker(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let tab = self.tab();
        let current = tab.map(|t| t.printer.clone()).unwrap_or_else(|| "auto".into());
        let enabled = tab.is_some();
        ui.add_space(4.0);
        ui.strong("Printer for this tab");
        ui.add_enabled_ui(enabled, |ui| {
            let w = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
            let keys: Vec<(&str, &str, &str)> = std::iter::once(("auto", "Auto-detect", "Work out the printer from the data"))
                .chain(PROFILES.iter().map(|p| (p.key, short_label(p.key), p.label)))
                .collect();
            for row in keys.chunks(2) {
                ui.horizontal(|ui| {
                    for (key, label, tip) in row {
                        let b = egui::Button::new(*label).selected(current == *key).min_size(egui::vec2(w, 22.0));
                        if ui.add(b).on_hover_text(*tip).clicked() {
                            actions.push(Action::Printer((*key).into()));
                        }
                    }
                });
            }
            if ui.add(egui::Button::new("Try next printer (F8)").min_size(egui::vec2(ui.available_width(), 26.0))).on_hover_text("Click again until the page looks right").clicked() {
                actions.push(Action::NextPrinter);
            }
        });
        if let Some(doc) = tab.and_then(|t| t.doc.as_ref()) {
            let how = if current == "auto" { "Auto picked" } else { "Forced" };
            ui.small(format!("{how}: {}", detected_label(doc)));
        }
        ui.add_space(4.0);
    }

    pub fn tab_strip(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        // a solid scroll bar takes its own room under the tabs; the default floating one lies on top of them
        ui.spacing_mut().scroll = egui::style::ScrollStyle { bar_width: 8.0, bar_inner_margin: 3.0, ..egui::style::ScrollStyle::solid() };
        egui::ScrollArea::horizontal().show(ui, |ui| {
            ui.horizontal(|ui| {
                for (i, t) in self.tabs.iter().enumerate() {
                    let title = if t.busy { format!("{} …", t.name) } else { t.name.clone() };
                    let tip = t.path.as_ref().map_or_else(|| t.name.clone(), |p| p.display().to_string());
                    let resp = ui.selectable_label(i == self.current, title).on_hover_text(tip);
                    if resp.clicked() {
                        actions.push(Action::SelectTab(i));
                    }
                    if resp.middle_clicked() {
                        actions.push(Action::CloseTab(Some(t.id)));
                    }
                    resp.context_menu(|ui| {
                        if ui.button("Close tab").clicked() {
                            actions.push(Action::CloseTab(Some(t.id)));
                        }
                    });
                    if ui.small_button("×").on_hover_text("Close (Ctrl+W)").clicked() {
                        actions.push(Action::CloseTab(Some(t.id)));
                    }
                    ui.separator();
                }
            });
        });
    }

    pub fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            match self.tab() {
                Some(t) => {
                    let what = match &t.doc {
                        Some(d) if !t.busy => detected_label(d),
                        _ => "converting…".into(),
                    };
                    ui.label(format!("{}  ({} bytes)  -  {what}", t.name, thousands(t.raw.len())));
                }
                None => {
                    ui.label("No file");
                }
            }
            if !self.error.is_empty() {
                ui.colored_label(Color32::LIGHT_RED, &self.error);
                if ui.small_button("×").clicked() {
                    self.error.clear();
                }
            } else if !self.notice.is_empty() {
                ui.weak(&self.notice);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(t) = self.tab() {
                    if let Some(d) = &t.doc {
                        let (h, x) = (t.pages.hidden().len(), t.pages.deleted.len());
                        let mut extra = Vec::new();
                        if h > 0 {
                            extra.push(format!("{h} hidden"));
                        }
                        if x > 0 {
                            extra.push(format!("{x} deleted"));
                        }
                        let extra = if extra.is_empty() { String::new() } else { format!(" ({})", extra.join(", ")) };
                        ui.label(format!("{} page(s){extra}, {} dots", d.pages.len(), thousands(d.pages.iter().map(|p| p.n_dots()).sum())));
                    }
                }
                if let Some(v) = &self.vprinter {
                    ui.separator();
                    ui.label(format!("Virtual printer: {}", v.listening.join(", ")));
                }
            });
        });
    }
}
