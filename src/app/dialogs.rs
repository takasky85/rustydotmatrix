//! Export, virtual printer, supported printers and about windows.
use super::{Action, App};
use eframe::egui;
use retroimpact::emu::model::PROFILES;
use retroimpact::export::pagespec::parse_pages;
use retroimpact::export::{export_sheets, Colour, ExportOptions, Format};
use retroimpact::render::{build_sheet, Renderer, SheetBuf};
use retroimpact::vprinter::Config;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

pub struct ExportJob {
    done: Arc<AtomicUsize>,
    total: usize,
    cancel: Arc<AtomicBool>,
    result: Arc<Mutex<Option<Result<Vec<PathBuf>, String>>>>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Which {
    All,
    Current,
    Range,
}

pub struct ExportDlg {
    pub open: bool,
    pub opts: ExportOptions,
    pub lossless: bool,
    pub quality: u8,
    pub which: Which,
    pub range: String,
    pub rotate: bool,
    pub job: Option<ExportJob>,
    pub message: String,
}

impl Default for ExportDlg {
    fn default() -> Self {
        ExportDlg {
            open: false,
            opts: ExportOptions { dpi: 200, ..Default::default() },
            lossless: false,
            quality: 90,
            which: Which::All,
            range: String::new(),
            rotate: true,
            job: None,
            message: String::new(),
        }
    }
}

impl App {
    /// The sheets the dialog's choice stands for; deleted and hidden ones always stay out.
    fn export_pages(&self) -> Result<Vec<usize>, String> {
        let t = self.tab().filter(|t| t.doc.is_some()).ok_or("open some printer data first")?;
        let shown = t.pages.visible();
        let chosen: Vec<usize> = match self.export.which {
            Which::All => shown.clone(),
            Which::Current => vec![t.current],
            Which::Range => parse_pages(&self.export.range, t.n_pages())?,
        };
        let pages: Vec<usize> = chosen.into_iter().filter(|p| shown.contains(p)).collect();
        if pages.is_empty() {
            return Err("there are no pages to export: they are all deleted or hidden".into());
        }
        Ok(pages)
    }

    pub fn export_window(&mut self, ctx: &egui::Context) {
        // finished? (also when the window has been closed in the meantime)
        let finished = self.export.job.as_ref().and_then(|j| j.result.lock().unwrap().take());
        if let Some(res) = finished {
            self.export.job = None;
            self.export.message = match res {
                Ok(files) => match files.as_slice() {
                    [one] => format!("Wrote {}", one.display()),
                    many => format!("Wrote {} files, the first is {}", many.len(), many.first().map(|f| f.display().to_string()).unwrap_or_default()),
                },
                Err(e) => format!("Export failed: {e}"),
            };
            self.notice = self.export.message.clone();
        }
        if !self.export.open {
            return;
        }
        let pages = self.export_pages();
        let (n, kept, current, rotation) = self.tab().map_or((0, 0, 0, 0), |t| (t.n_pages(), t.pages.visible().len(), t.current, t.rotation));
        let mut open = true;
        let mut go = None;
        egui::Window::new("Export").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
            let e = &mut self.export;
            ui.add_enabled_ui(e.job.is_none(), |ui| {
                ui.horizontal(|ui| {
                    ui.label("Format");
                    ui.selectable_value(&mut e.opts.format, Format::Pdf, "PDF");
                    ui.selectable_value(&mut e.opts.format, Format::Tiff, "TIFF");
                    ui.selectable_value(&mut e.opts.format, Format::Png, "PNG");
                });
                ui.horizontal(|ui| {
                    ui.label("Resolution");
                    ui.add(egui::DragValue::new(&mut e.opts.dpi).range(72..=1200).suffix(" dpi"));
                    for d in [150, 200, 300, 600] {
                        if ui.small_button(d.to_string()).clicked() {
                            e.opts.dpi = d;
                        }
                    }
                });
                let all = if kept == n { "All pages".to_string() } else { format!("All pages shown ({kept} of {n}; deleted and hidden ones are left out)") };
                ui.radio_value(&mut e.which, Which::All, all);
                ui.radio_value(&mut e.which, Which::Current, format!("Current page ({})", current + 1));
                ui.horizontal(|ui| {
                    ui.radio_value(&mut e.which, Which::Range, "Page range");
                    if ui.add(egui::TextEdit::singleline(&mut e.range).hint_text(format!("e.g. 1-3,5  (of {n})")).desired_width(150.0)).changed() {
                        e.which = Which::Range;
                    }
                });
                if rotation != 0 {
                    ui.checkbox(&mut e.rotate, format!("Rotate pages {rotation}° clockwise, like the view"));
                }
                ui.horizontal(|ui| {
                    ui.label("Colour");
                    ui.selectable_value(&mut e.opts.colour, Colour::Rgb, "Colour");
                    ui.selectable_value(&mut e.opts.colour, Colour::Gray, "Greyscale");
                    ui.selectable_value(&mut e.opts.colour, Colour::Mono, "Black & white (1-bit)");
                });
                match e.opts.format {
                    Format::Pdf => {
                        ui.checkbox(&mut e.lossless, "Lossless (bigger files)");
                        ui.add_enabled(!e.lossless, egui::Slider::new(&mut e.quality, 40..=100).text("JPEG quality"));
                    }
                    Format::Tiff => {
                        let label = if e.opts.colour == Colour::Mono { "CCITT Group 4 (fax) compression" } else { "Deflate compression" };
                        ui.checkbox(&mut e.opts.tiff_deflate, label);
                    }
                    Format::Png => {}
                }
                if e.opts.format != Format::Png {
                    let mut per_page = !e.opts.single_file;
                    ui.checkbox(&mut per_page, "One file per page");
                    e.opts.single_file = !per_page;
                }
            });
            ui.separator();
            if let Some(job) = &e.job {
                let done = job.done.load(Ordering::Relaxed);
                ui.add(egui::ProgressBar::new((done as f32 + 0.5) / job.total.max(1) as f32).text(format!("page {} of {}", done + 1, job.total)));
                if ui.button("Cancel").clicked() {
                    job.cancel.store(true, Ordering::Relaxed);
                }
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            } else {
                match &pages {
                    Ok(p) => {
                        if ui.button(format!("Export {} page(s)…", p.len())).clicked() {
                            go = Some(p.clone());
                        }
                    }
                    Err(why) => {
                        ui.add_enabled(false, egui::Button::new("Export…"));
                        ui.label(why);
                    }
                }
            }
            if !e.message.is_empty() {
                ui.label(&e.message);
            }
        });
        self.export.open = open;
        if let Some(pages) = go {
            self.start_export(ctx, pages);
        }
    }

    fn start_export(&mut self, ctx: &egui::Context, pages: Vec<usize>) {
        let Some(t) = self.tab() else { return };
        let Some(doc) = t.doc.clone() else { return };
        let mut opts = self.export.opts.clone();
        opts.pdf_jpeg = (!self.export.lossless).then_some(self.export.quality);
        let mut settings = t.settings(&self.settings);
        if !self.export.rotate {
            settings.rotation = 0;
        }
        settings.dpi = opts.dpi as i32;
        let stem = Path::new(&t.name).file_stem().map(|s| s.to_string_lossy().replace([':', '/', '\\', '*', '?', '"', '<', '>', '|'], "_")).unwrap_or_else(|| "printout".into());
        let mut dialog = rfd::FileDialog::new().set_title("Export to").set_file_name(format!("{stem}.{}", opts.format.ext()));
        if let Some(dir) = t.path.as_ref().and_then(|p| p.parent()) {
            dialog = dialog.set_directory(dir);
        }
        let Some(base) = dialog.add_filter(opts.format.ext().to_uppercase(), &[opts.format.ext()]).save_file() else { return };
        let job = ExportJob { done: Arc::new(AtomicUsize::new(0)), total: pages.len(), cancel: Arc::new(AtomicBool::new(false)), result: Arc::new(Mutex::new(None)) };
        let (done, cancel, result) = (job.done.clone(), job.cancel.clone(), job.result.clone());
        let ctx = ctx.clone();
        self.export.message.clear();
        self.export.job = Some(job);
        std::thread::spawn(move || {
            let res = (|| -> Result<Vec<PathBuf>, String> {
                let mut gpu = Renderer::headless().ok_or("no GPU available for export")?;
                let sheets: Vec<SheetBuf> = pages.iter().map(|&i| gpu.upload(build_sheet(&doc.pages[i], &doc, &settings))).collect();
                let refs: Vec<&SheetBuf> = sheets.iter().collect();
                export_sheets(&mut gpu, &refs, &settings, &opts, &base, |p, _| done.store(p, Ordering::Relaxed), || !cancel.load(Ordering::Relaxed)).map_err(|e| e.to_string())
            })();
            *result.lock().unwrap() = Some(res);
            ctx.request_repaint();
        });
    }

    pub fn virtual_printer_window(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if !self.show_vp {
            return;
        }
        let mut open = true;
        let running = self.vprinter.is_some();
        egui::Window::new("Virtual printer").open(&mut open).collapsible(false).default_width(520.0).show(ctx, |ui| {
            let c: &mut Config = &mut self.vp_cfg;
            ui.label("Point an emulator or an old computer at this program instead of a file. Each print job that arrives opens in its own tab.");
            ui.separator();
            ui.horizontal(|ui| {
                ui.checkbox(&mut c.tcp, "Listen on a TCP port (raw / JetDirect)");
                ui.add(egui::DragValue::new(&mut c.port).range(1..=65535)).on_hover_text("9100 is the standard raw printing port. MAME: -bitb socket.127.0.0.1:9100. Windows: add a printer on a Standard TCP/IP Port with this address.");
            });
            ui.checkbox(&mut c.everyone, "Accept jobs from other computers on the network (otherwise only this computer)");
            ui.horizontal(|ui| {
                ui.checkbox(&mut c.pipe_on, "Listen on a named pipe");
                ui.add(egui::TextEdit::singleline(&mut c.pipe).desired_width(f32::INFINITY));
            });
            let folder_row = |ui: &mut egui::Ui, on: &mut bool, label: &str, path: &mut String, tip: &str| {
                ui.horizontal(|ui| {
                    ui.checkbox(on, label).on_hover_text(tip);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Browse…").clicked() {
                            if let Some(d) = rfd::FileDialog::new().set_title(label).pick_folder() {
                                *path = d.display().to_string();
                            }
                        }
                        ui.add(egui::TextEdit::singleline(path).desired_width(f32::INFINITY));
                    });
                });
            };
            folder_row(ui, &mut c.watch_on, "Watch a folder", &mut c.watch, "Every file that appears in this folder (or changes) opens as a tab once it has stopped growing. Good with 86Box's File printer device.");
            ui.horizontal(|ui| {
                ui.label("A job ends after silence of");
                ui.add(egui::DragValue::new(&mut c.idle).range(0.5..=120.0).speed(0.1).suffix(" s"));
            });
            folder_row(ui, &mut c.keep, "Keep a copy of every job in", &mut c.folder, "Received jobs are saved here as .prn files");
            ui.separator();
            ui.label("Answering the sender (TCP and named pipe)");
            ui.horizontal(|ui| {
                ui.checkbox(&mut c.iw_reply, "Answer the ImageWriter \"who are you?\" question with").on_hover_text("The Macintosh ImageWriter driver asks this before it prints, and waits for the answer.");
                ui.add_enabled(c.iw_reply, egui::TextEdit::singleline(&mut c.iw_id).desired_width(80.0))
                    .on_hover_text("IW10C: 10-inch ImageWriter II with a colour ribbon. IW10: black only. IW15 / IW15C: wide carriage.");
            });
            ui.checkbox(&mut c.xon, "Send \"ready\" (XON) when a sender connects").on_hover_text("For serial-style senders that wait for the printer before sending. Leave it off unless a sender hangs.");
            ui.separator();
            ui.checkbox(&mut c.autostart, "Start listening when RetroImpact opens");
            if cfg!(windows) {
                ui.small("86Box: LPT port device = Named Pipe, mode Auto, pipe path as above, cable type 'Raw SPP with handshaking' (the other cable types are for Direct Cable Connection, not printers). Either program can be started first.");
            }
            ui.separator();
            match &self.vprinter {
                Some(v) => {
                    ui.label(v.status());
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
                }
                None => {
                    ui.label("Not listening.");
                }
            }
            if !self.vp_error.is_empty() {
                ui.colored_label(egui::Color32::LIGHT_RED, &self.vp_error);
            }
            ui.horizontal(|ui| {
                if running {
                    if ui.button("Apply changes").clicked() {
                        actions.push(Action::VpStart);
                    }
                    if ui.button("Stop listening").clicked() {
                        actions.push(Action::VpStop);
                    }
                } else if ui.button("Start listening").clicked() {
                    actions.push(Action::VpStart);
                }
            });
        });
        self.show_vp = open;
    }

    pub fn help_windows(&mut self, ctx: &egui::Context) {
        egui::Window::new("Supported printers").open(&mut self.show_printers).collapsible(false).resizable(false).show(ctx, |ui| {
            for p in PROFILES.iter() {
                ui.strong(p.label);
                ui.label(p.description);
                ui.add_space(6.0);
            }
        });
        egui::Window::new("About RetroImpact").open(&mut self.show_about).collapsible(false).resizable(false).show(ctx, |ui| {
            ui.strong(format!("RetroImpact {}", env!("CARGO_PKG_VERSION")));
            ui.label("Raw dot-matrix printer data to PDF / TIFF with a genuine ribbon-and-paper look.");
            ui.label("Epson ESC/P, IBM Proprinter, Star, Apple ImageWriter, Commodore MPS and Okimate streams, including captures that switch printer type.");
            ui.small("Rust + egui + wgpu");
        });
    }
}
