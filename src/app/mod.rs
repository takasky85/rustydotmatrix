//! The RetroImpact window: open captures in tabs, look at the sheets, tune the look, organise pages, export.
mod audio;
mod browser;
mod files;
mod canvas;
mod dialogs;
mod gfx;
mod icons;
mod menus;
mod panel;
mod play;
mod printhead;
mod tab;
mod thumbs;
#[cfg(windows)]
mod winicon;

use dialogs::{ExportDlg, Which};
use eframe::egui::{self, Color32};
use gfx::Gfx;
use retroimpact::emu::detect::score_printers;
use retroimpact::emu::emulate::{emulate, thousands};
use retroimpact::emu::model::{Document, EmuOptions};
use retroimpact::emu::samples::SAMPLES;
use retroimpact::emu::settings::{RenderSettings, LOOK_PRESETS};
use retroimpact::export::Format;
use retroimpact::fontraster::AbRaster;
use retroimpact::session::{from_json, to_json, Prefs, Session};
use retroimpact::vprinter::{Config, Job, VirtualPrinter};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use tab::{Tab, ZoomMode, MAX_ZOOM, MIN_ZOOM};

/// The look a fresh installation (and "Reset look") starts with.
const DEFAULT_LOOK: usize = 1; // Office workhorse
/// The interface sizes on offer, smallest first.
const UI_SCALES: [f32; 7] = [0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75];
const MAX_RECENT: usize = 10;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Arrow,
    Hand,
    Zoom,
}

/// Everything menus, toolbar, shortcuts and panels can ask for.
pub enum Action {
    Open,
    /// The system's own file dialog.
    OpenSystem,
    OpenPath(PathBuf),
    ClearRecent,
    Sample(usize),
    Reload,
    CloseTab(Option<u64>),
    SelectTab(usize),
    StepTab(i32),
    SaveRaw,
    /// Ask about deleting the file of the tab that is showing, or of the tab with this id.
    DeleteFile(Option<u64>),
    Export(Format),
    Quit,
    CopyPage(Option<usize>),
    Reroll,
    Playback,
    StopPlayback,
    ResetLook,
    Look(usize),
    ToggleHoles,
    ZoomBy(f32),
    SetZoom(ZoomMode, f32),
    ToggleTool(Tool),
    Columns(usize),
    Continuous(bool),
    Rotate(i32),
    ResetRotation,
    Strip(bool),
    ToggleThumbs,
    UiScale(f32),
    HideFlagged(bool),
    StepPage(i32),
    GoTo(usize),
    DeletePages(Vec<usize>),
    DeleteSelected,
    HidePages(Vec<usize>),
    Reveal(usize, usize),
    RestorePages,
    Printer(String),
    NextPrinter,
    EmuChanged,
    VirtualPrinterDialog,
    VpStart,
    VpStop,
}

struct Converted {
    tab: u64,
    token: u64,
    doc: Document,
}

pub struct App {
    ctx: egui::Context,
    gfx: Gfx,
    settings: RenderSettings,
    emu: EmuOptions,
    /// Bumped when `emu` changes; tabs convert again when they are next shown.
    emu_version: u64,
    prefs: Prefs,
    tool: Tool,
    tabs: Vec<Tab>,
    current: usize,
    next_id: u64,
    tx: mpsc::Sender<Converted>,
    rx: mpsc::Receiver<Converted>,
    recent: Vec<PathBuf>,
    /// The tab whose file we are asking about deleting.
    asking_delete: Option<(u64, PathBuf, bool)>,
    /// A file on its way to the Recycle Bin.
    deleting: Option<(u64, PathBuf, mpsc::Receiver<Result<(), String>>)>,
    export: ExportDlg,
    vp_cfg: Config,
    vprinter: Option<VirtualPrinter>,
    vp_tx: mpsc::Sender<Job>,
    vp_rx: mpsc::Receiver<Job>,
    vp_error: String,
    show_vp: bool,
    show_printers: bool,
    show_about: bool,
    browser: browser::Browser,
    playback: Option<play::Playback>,
    zoom_entry: String,
    error: String,
    notice: String,
    title: String,
    #[cfg(windows)]
    window_icon: Option<winicon::WindowIcon>,
}

fn ranked_printers(data: &[u8]) -> Vec<&'static str> {
    let mut s = score_printers(data).to_vec();
    s.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    std::iter::once("auto").chain(s.into_iter().map(|(k, _)| k)).collect()
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.display().to_string())
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, files: Vec<PathBuf>) -> Self {
        retroimpact::emu::glyphs::set_font_raster(Box::new(AbRaster::new()));
        // Ctrl +/-/0 zoom the pages, not the whole interface
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let rs = cc.wgpu_render_state.clone().expect("RetroImpact needs the wgpu renderer");
        let get = |key: &str| cc.storage.and_then(|s| s.get_string(key));
        let settings = match get("settings") {
            Some(kv) => RenderSettings::from_kv(&kv),
            None => {
                let mut s = RenderSettings::default();
                s.apply_look(&LOOK_PRESETS[DEFAULT_LOOK]);
                s
            }
        };
        let recent = get("recent").map(|r| r.lines().map(PathBuf::from).filter(|p| p.exists()).collect()).unwrap_or_default();
        let prefs: Prefs = get("prefs").map(|t| from_json(&t)).unwrap_or_default();
        let vp_cfg: Config = get("virtual_printer").map(|t| from_json(&t)).unwrap_or_default();
        let session: Session = get("session").map(|t| from_json(&t)).unwrap_or_default();
        let (tx, rx) = mpsc::channel();
        let (vp_tx, vp_rx) = mpsc::channel();
        let mut app = App {
            ctx: cc.egui_ctx.clone(),
            gfx: Gfx::new(rs),
            settings,
            emu: EmuOptions::default(),
            emu_version: 0,
            prefs,
            tool: Tool::Arrow,
            tabs: Vec::new(),
            current: 0,
            next_id: 1,
            tx,
            rx,
            recent,
            asking_delete: None,
            deleting: None,
            export: ExportDlg::default(),
            vp_cfg,
            vprinter: None,
            vp_tx,
            vp_rx,
            vp_error: String::new(),
            show_vp: false,
            show_printers: false,
            show_about: false,
            browser: browser::Browser::default(),
            playback: None,
            zoom_entry: String::new(),
            error: String::new(),
            notice: String::new(),
            title: String::new(),
            #[cfg(windows)]
            window_icon: winicon::WindowIcon::new(cc),
        };
        if app.prefs.reopen_session {
            let mut current = 0;
            for (i, entry) in session.tabs.into_iter().enumerate() {
                let path = PathBuf::from(&entry.path);
                let Ok(data) = std::fs::read(&path) else { continue };
                if i == session.current {
                    current = app.tabs.len();
                }
                let mut t = app.make_tab(file_name(&path), Some(path), data);
                t.restore_from(entry);
                app.tabs.push(t);
            }
            app.current = current;
            for i in 0..app.tabs.len() {
                app.convert(i);
            }
        }
        for f in files {
            app.open_path(&f);
        }
        if app.vp_cfg.autostart {
            app.vp_start();
        }
        app
    }

    fn tab(&self) -> Option<&Tab> {
        self.tabs.get(self.current)
    }

    fn tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.current)
    }

    fn make_tab(&mut self, name: String, path: Option<PathBuf>, data: Vec<u8>) -> Tab {
        let id = self.next_id;
        self.next_id += 1;
        Tab::new(id, name, path, Arc::new(data))
    }

    /// Convert tab `i` in the background with the current options and its own printer.
    fn convert(&mut self, i: usize) {
        let token = self.next_id;
        self.next_id += 1;
        let Some(t) = self.tabs.get_mut(i) else { return };
        t.token = token;
        t.busy = true;
        t.emu_version = self.emu_version;
        let mut opts = self.emu.clone();
        opts.printer = t.printer.clone();
        let (tx, ctx, raw, id) = (self.tx.clone(), self.ctx.clone(), t.raw.clone(), t.id);
        std::thread::spawn(move || {
            let doc = emulate(&raw, &opts);
            let _ = tx.send(Converted { tab: id, token, doc });
            ctx.request_repaint();
        });
    }

    /// Show `data` in a tab; a file that is already open is refreshed instead of opened twice.
    fn open_data(&mut self, name: String, path: Option<PathBuf>, data: Vec<u8>) {
        if let Some(i) = path.as_ref().and_then(|p| self.tabs.iter().position(|t| t.path.as_ref() == Some(p))) {
            self.tabs[i].raw = Arc::new(data);
            self.tabs[i].printer_order.clear();
            self.current = i;
            self.convert(i);
            return;
        }
        let t = self.make_tab(name, path, data);
        self.tabs.push(t);
        self.current = self.tabs.len() - 1;
        self.convert(self.current);
    }

    fn open_path(&mut self, path: &Path) {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        match std::fs::read(&path) {
            Ok(data) => {
                self.recent.retain(|p| p != &path);
                self.recent.insert(0, path.clone());
                self.recent.truncate(MAX_RECENT);
                if let Some(d) = path.parent() {
                    self.prefs.last_dir = d.display().to_string();
                }
                self.error.clear();
                self.open_data(file_name(&path), Some(path), data);
            }
            Err(e) => self.error = format!("Cannot open {}: {e}", path.display()),
        }
    }

    fn close_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        let mut t = self.tabs.remove(i);
        t.release(&mut self.gfx);
        if self.current > i || self.current >= self.tabs.len() {
            self.current = self.current.saturating_sub(1);
        }
    }

    /// The question about deleting an open file, and what comes of the answer.
    fn delete_file(&mut self, ctx: &egui::Context) {
        if let Some((id, path, recyclable)) = self.asking_delete.clone() {
            if let Some(yes) = browser::ask_delete(ctx, std::slice::from_ref(&path), recyclable) {
                self.asking_delete = None;
                if yes {
                    let rx = files::recycle_later(ctx, vec![path.clone()]);
                    self.deleting = Some((id, path, rx));
                }
            }
        }
        let Some(result) = self.deleting.as_ref().and_then(|d| d.2.try_recv().ok()) else { return };
        let Some((id, path, _)) = self.deleting.take() else { return };
        match result {
            Ok(()) => {
                if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
                    self.close_tab(i);
                }
                self.recent.retain(|p| p != &path);
                self.error.clear();
                self.notice = format!("Deleted {}", path.display());
            }
            Err(e) => self.error = format!("Could not delete {}: {e}", file_name(&path)),
        }
        ctx.request_repaint();
    }

    fn vp_start(&mut self) {
        self.vprinter = None; // frees the port and the pipe before we take them again
        let (tx, ctx) = (std::sync::Mutex::new(self.vp_tx.clone()), self.ctx.clone());
        let started = VirtualPrinter::start(self.vp_cfg.clone(), move |job| {
            if let Ok(tx) = tx.lock() {
                let _ = tx.send(job);
            }
            ctx.request_repaint();
        });
        match started {
            Ok(v) => {
                self.vprinter = Some(v);
                self.vp_error.clear();
            }
            Err(e) => {
                self.vp_error = format!("Could not start listening: {e}");
                self.error = self.vp_error.clone();
            }
        }
    }

    /// Finished conversions and received print jobs.
    fn poll(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            if let Some(t) = self.tabs.iter_mut().find(|t| t.id == m.tab && t.token == m.token) {
                t.set_document(m.doc, self.prefs.hide_flagged, &mut self.gfx);
            }
        }
        while let Ok(job) = self.vp_rx.try_recv() {
            self.notice = format!("Received {}: {} bytes", job.name, thousands(job.data.len()));
            if let Some(e) = job.save_error {
                self.error = e;
            }
            self.open_data(job.name, job.path, job.data);
        }
        // a tab that has come to the front after the options changed
        if self.tab().is_some_and(|t| t.emu_version != self.emu_version) {
            self.convert(self.current);
        }
    }

    fn run(&mut self, a: Action) {
        match a {
            Action::Open => {
                let mut places: Vec<(String, PathBuf)> = Vec::new();
                for (label, dir) in [("Print jobs", &self.vp_cfg.folder), ("Hot folder", &self.vp_cfg.watch)] {
                    places.push((label.into(), PathBuf::from(dir.trim())));
                }
                for dir in self.recent.iter().filter_map(|p| p.parent()).take(6) {
                    places.push((file_name(dir), dir.to_path_buf()));
                }
                self.browser.show_in(&self.ctx, &self.prefs.last_dir, &places);
            }
            Action::OpenSystem => {
                let mut d = rfd::FileDialog::new()
                    .set_title("Open raw printer data")
                    .add_filter("Raw printer data", &["prn", "bin", "dat", "txt", "out", "lst", "spool", "raw"])
                    .add_filter("All files", &["*"]);
                if !self.prefs.last_dir.is_empty() {
                    d = d.set_directory(&self.prefs.last_dir);
                }
                for p in d.pick_files().unwrap_or_default() {
                    self.open_path(&p);
                }
            }
            Action::OpenPath(p) => self.open_path(&p),
            Action::ClearRecent => self.recent.clear(),
            Action::Sample(i) => {
                if let Some((name, make)) = SAMPLES.get(i) {
                    self.open_data((*name).to_string(), None, make());
                }
            }
            Action::Reload => {
                let i = self.current;
                if let Some(t) = self.tabs.get_mut(i) {
                    if let Some(p) = &t.path {
                        match std::fs::read(p) {
                            Ok(d) => t.raw = Arc::new(d),
                            Err(e) => {
                                self.error = format!("Cannot read {}: {e}", p.display());
                                return;
                            }
                        }
                    }
                    t.printer_order.clear();
                    self.convert(i);
                }
            }
            Action::CloseTab(id) => {
                let i = match id {
                    Some(id) => self.tabs.iter().position(|t| t.id == id),
                    None => Some(self.current),
                };
                if let Some(i) = i {
                    self.close_tab(i);
                }
            }
            Action::SelectTab(i) => {
                if i < self.tabs.len() {
                    self.current = i;
                    self.tabs[i].thumb_follow = Some(self.tabs[i].current);
                }
            }
            Action::StepTab(d) => {
                let n = self.tabs.len() as i32;
                if n > 0 {
                    self.current = (self.current as i32 + d).rem_euclid(n) as usize;
                }
            }
            Action::DeleteFile(id) => {
                let t = match id {
                    Some(id) => self.tabs.iter().find(|t| t.id == id),
                    None => self.tab(),
                };
                if let Some((id, path)) = t.and_then(|t| Some((t.id, t.path.clone()?))) {
                    if self.deleting.is_none() {
                        let recyclable = files::recyclable(&files::drives_now(), &path);
                        // the question is about what can be seen
                        if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
                            self.current = i;
                        }
                        self.asking_delete = Some((id, path, recyclable));
                    }
                }
            }
            Action::SaveRaw => {
                let Some(t) = self.tab() else { return };
                let base: String = t.name.chars().map(|c| if c.is_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
                let base = base.trim_matches('_');
                let name = if base.to_lowercase().ends_with(".prn") { base.to_string() } else { format!("{base}.prn") };
                if let Some(out) = rfd::FileDialog::new().set_title("Save raw data").set_file_name(name).save_file() {
                    match std::fs::write(&out, t.raw.as_slice()) {
                        Ok(()) => self.notice = format!("Wrote {}", out.display()),
                        Err(e) => self.error = format!("Could not save: {e}"),
                    }
                }
            }
            Action::Export(f) => {
                if self.tab().is_some_and(|t| t.doc.is_some()) {
                    self.export.opts.format = f;
                    self.export.open = true;
                    self.export.which = Which::All;
                    if self.export.job.is_none() {
                        self.export.message.clear();
                    }
                } else {
                    self.error = "Open some printer data first.".into();
                }
            }
            Action::Quit => self.ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Action::CopyPage(p) => {
                if let Some(t) = self.tabs.get(self.current) {
                    if let Some(doc) = t.doc.clone() {
                        let i = p.unwrap_or(t.current);
                        if i < doc.pages.len() {
                            let s = t.settings(&self.settings);
                            let image = self.gfx.page_image(&doc, i, &s, 150);
                            self.ctx.copy_image(image);
                            self.notice = format!("Page {} copied", i + 1);
                        }
                    }
                }
            }
            Action::Playback => {
                self.stop_playback();
                if let Some(t) = self.tabs.get(self.current) {
                    match &t.doc {
                        Some(doc) if !t.pages.visible().is_empty() => {
                            let (pages, settings) = (t.pages.visible(), t.settings(&self.settings));
                            self.playback = Some(play::Playback::new(&self.ctx, t.id, doc.clone(), settings, pages, t.current));
                        }
                        _ => self.error = "There are no pages to play.".into(),
                    }
                }
            }
            Action::StopPlayback => self.stop_playback(),
            Action::Reroll => {
                let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
                self.settings.seed = (retroimpact::render::dots::Rng::new(t).next_u64() % 1_000_000) as i64;
            }
            Action::ResetLook => {
                self.settings = RenderSettings::default();
                self.settings.apply_look(&LOOK_PRESETS[DEFAULT_LOOK]);
            }
            Action::Look(i) => {
                if let Some(p) = LOOK_PRESETS.get(i) {
                    self.settings.clean = false;
                    self.settings.apply_look(p);
                }
            }
            Action::ToggleHoles => self.settings.show_holes = !self.settings.show_holes,
            Action::ZoomBy(f) => {
                if let Some(t) = self.tab_mut() {
                    t.zoom = (t.zoom * f).clamp(MIN_ZOOM, MAX_ZOOM);
                    t.mode = ZoomMode::Fixed;
                }
            }
            Action::SetZoom(mode, z) => {
                if let Some(t) = self.tab_mut() {
                    t.mode = mode;
                    if mode == ZoomMode::Fixed {
                        t.zoom = z.clamp(MIN_ZOOM, MAX_ZOOM);
                    }
                }
            }
            Action::ToggleTool(tool) => self.tool = if self.tool == tool { Tool::Arrow } else { tool },
            Action::Columns(n) => self.relayout(|p| p.columns = n.clamp(1, 2)),
            Action::Continuous(on) => self.relayout(|p| p.continuous = on),
            Action::Rotate(d) => {
                if let Some(t) = self.tab_mut() {
                    t.rotation = (t.rotation + d).rem_euclid(360);
                    t.goto = Some(t.current);
                }
            }
            Action::ResetRotation => {
                if let Some(t) = self.tab_mut() {
                    t.rotation = 0;
                    t.goto = Some(t.current);
                }
            }
            Action::Strip(on) => {
                if let Some(t) = self.tab_mut() {
                    t.strip = on;
                    t.first = t.current;
                    t.goto = Some(t.current);
                }
            }
            Action::ToggleThumbs => self.prefs.show_thumbs = !self.prefs.show_thumbs,
            Action::UiScale(v) => self.relayout(|p| p.ui_scale = v),
            Action::HideFlagged(on) => {
                self.prefs.hide_flagged = on; // window-wide: every open file follows, and so does the next one
                for t in &mut self.tabs {
                    t.pages.set_hide_flagged(on);
                    t.goto = Some(t.current);
                }
            }
            Action::StepPage(d) => {
                let cols = self.prefs.columns;
                if let Some(t) = self.tab_mut() {
                    t.step_page(d, cols);
                }
            }
            Action::GoTo(p) => {
                if let Some(t) = self.tab_mut() {
                    t.goto = Some(p);
                    t.current = p;
                }
            }
            Action::DeletePages(v) => self.organise(|t| t.pages.delete(&v)),
            Action::DeleteSelected => {
                if self.prefs.show_thumbs {
                    let v: Vec<usize> = self.tab().map(|t| t.selected.iter().copied().collect()).unwrap_or_default();
                    if !v.is_empty() {
                        self.organise(|t| t.pages.delete(&v));
                    }
                }
            }
            Action::HidePages(v) => self.organise(|t| t.pages.hide(&v)),
            Action::Reveal(a, b) => self.organise(|t| t.pages.reveal(a, b)),
            Action::RestorePages => {
                self.prefs.hide_flagged = false;
                self.organise(|t| {
                    t.pages.deleted.clear();
                    t.pages.reveal_all();
                    t.pages.set_hide_flagged(false);
                });
            }
            Action::Printer(key) => {
                let i = self.current;
                if let Some(t) = self.tabs.get_mut(i) {
                    t.printer = key;
                    self.convert(i);
                }
            }
            Action::NextPrinter => {
                let i = self.current;
                if let Some(t) = self.tabs.get_mut(i) {
                    if t.printer_order.is_empty() {
                        t.printer_order = ranked_printers(&t.raw);
                    }
                    let pos = t.printer_order.iter().position(|&k| k == t.printer).unwrap_or(0);
                    t.printer = t.printer_order[(pos + 1) % t.printer_order.len()].to_string();
                    self.convert(i);
                }
            }
            Action::EmuChanged => self.emu_version += 1, // `poll` converts the tab that is showing
            Action::VirtualPrinterDialog => self.show_vp = true,
            Action::VpStart => self.vp_start(),
            Action::VpStop => {
                self.vprinter = None;
                self.vp_error.clear();
            }
        }
    }

    fn stop_playback(&mut self) {
        if let Some(mut p) = self.playback.take() {
            p.release(&mut self.gfx);
        }
    }

    /// Change a layout preference and stay on the current page.
    fn relayout(&mut self, change: impl FnOnce(&mut Prefs)) {
        change(&mut self.prefs);
        for t in &mut self.tabs {
            t.first = t.current;
            t.goto = Some(t.current);
        }
    }

    /// Delete / hide / reveal pages of the current tab.
    fn organise(&mut self, change: impl FnOnce(&mut Tab)) {
        if let Some(t) = self.tab_mut() {
            change(t);
            let live = t.pages.visible();
            t.selected.retain(|p| live.contains(p));
            t.goto = Some(t.current);
        }
    }

    fn update_title(&mut self) {
        let title = match self.tab() {
            Some(t) => format!("{} - RetroImpact", t.name),
            None => "RetroImpact".into(),
        };
        if title != self.title {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.gfx.begin_frame();
        #[cfg(windows)]
        if let Some(icon) = &mut self.window_icon {
            icon.update(ctx);
        }
        let scale = self.prefs.ui_scale.clamp(UI_SCALES[0], UI_SCALES[UI_SCALES.len() - 1]);
        if (ctx.zoom_factor() - scale).abs() > 1e-3 {
            ctx.set_zoom_factor(scale);
        }
        self.poll();
        for f in ctx.input(|i| i.raw.dropped_files.clone()) {
            if let Some(p) = &f.path {
                self.open_path(p);
            } else if let Some(b) = &f.bytes {
                let name = if f.name.is_empty() { "dropped file".to_owned() } else { f.name.clone() };
                self.open_data(name, None, b.to_vec());
            }
        }
        // playback belongs to the document it was started on
        let stale = self.playback.as_ref().is_some_and(|p| !self.tab().is_some_and(|t| t.id == p.tab && t.doc.as_ref().is_some_and(|d| Arc::ptr_eq(d, &p.doc))));
        if stale {
            self.stop_playback();
        }
        let mut actions = Vec::new();
        // the open window and the playback have keys of their own
        if !self.browser.open && self.playback.is_none() && self.asking_delete.is_none() {
            self.shortcuts(ctx, &mut actions);
        }

        egui::TopBottomPanel::top("menu").show(ctx, |ui| self.menu_bar(ui, &mut actions));
        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| self.toolbar(ui, &mut actions));
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| self.status_bar(ui));
        let playing = self.playback.is_some();
        if !playing {
        egui::SidePanel::left("settings").resizable(true).default_width(300.0).min_width(260.0).show(ctx, |ui| {
            egui::TopBottomPanel::bottom("picker").show_inside(ui, |ui| self.printer_picker(ui, &mut actions));
            egui::CentralPanel::default().frame(egui::Frame::new()).show_inside(ui, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| self.look_panel(ui, &mut actions));
            });
        });
        }
        if !playing && self.prefs.show_thumbs && !self.tabs.is_empty() {
            egui::SidePanel::left("thumbs").resizable(true).default_width(150.0).min_width(120.0).show(ctx, |ui| {
                let i = self.current;
                if let Some(t) = self.tabs.get_mut(i) {
                    thumbs::thumbs_ui(ui, t, &self.settings, &mut self.gfx, &mut self.prefs.thumb_w, &mut actions);
                }
            });
        }
        if !self.tabs.is_empty() {
            egui::TopBottomPanel::top("tabs").show(ctx, |ui| self.tab_strip(ui, &mut actions));
        }
        egui::CentralPanel::default().frame(egui::Frame::new()).show(ctx, |ui| {
            if let Some(p) = &mut self.playback {
                p.ui(ui, &mut self.gfx, &mut self.prefs, &mut actions);
                return;
            }
            let view = canvas::ViewOpts { columns: self.prefs.columns, continuous: self.prefs.continuous, tool: self.tool };
            let i = self.current;
            match self.tabs.get_mut(i) {
                Some(t) => canvas::canvas_ui(ui, t, &self.settings, &mut self.gfx, &view, &mut actions),
                None => {
                    let r = ui.max_rect();
                    ui.painter().rect_filled(r, 0.0, canvas::BACKGROUND);
                    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, "Drop a raw printer file here\nor use File > Open", egui::FontId::proportional(16.0), Color32::from_gray(180));
                }
            }
        });
        let p = &mut self.prefs;
        let remembered = browser::BrowserPrefs { dir: &mut p.last_dir, width: &mut p.browse_w, sort: &mut p.browse_sort, reverse: &mut p.browse_reverse, kind: &mut p.browse_kind, details: &mut p.browse_details, maximized: &mut p.browse_max };
        self.browser.window(ctx, &self.settings, &mut self.gfx, remembered, &mut actions);
        self.export_window(ctx);
        self.virtual_printer_window(ctx, &mut actions);
        self.help_windows(ctx);
        self.delete_file(ctx);

        let acted = !actions.is_empty();
        for a in actions {
            self.run(a);
        }
        if acted {
            ctx.request_repaint();
        }
        self.update_title();
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        storage.set_string("settings", self.settings.to_kv());
        storage.set_string("recent", self.recent.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n"));
        storage.set_string("prefs", to_json(&self.prefs));
        storage.set_string("virtual_printer", to_json(&self.vp_cfg));
        let mut session = Session::default();
        for (i, t) in self.tabs.iter().enumerate() {
            if let Some(entry) = t.session() {
                if i == self.current {
                    session.current = session.tabs.len();
                }
                session.tabs.push(entry);
            }
        }
        storage.set_string("session", to_json(&session));
    }
}

fn show_error(msg: &str) {
    eprintln!("{msg}");
    let _ = std::fs::write(std::env::temp_dir().join("retroimpact-error.txt"), msg);
    let _ = rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title("RetroImpact").set_description(msg).show();
}

pub fn run() {
    std::panic::set_hook(Box::new(|info| {
        if std::thread::current().name() == Some(browser::THREAD) {
            return; // a file that cannot be read only loses its picture
        }
        show_error(&format!("RetroImpact crashed:\n{info}"));
    }));
    // files given to the program (dropped on the .exe, "Open with")
    let files: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default().with_inner_size([1280.0, 800.0]).with_title("RetroImpact").with_icon(icons::app_icon(128)),
        ..Default::default()
    };
    let result = eframe::run_native("RetroImpact", options, Box::new(move |cc| Ok(Box::new(App::new(cc, files)))));
    if let Err(e) = result {
        show_error(&format!("RetroImpact failed to start:\n{e}"));
    }
}
