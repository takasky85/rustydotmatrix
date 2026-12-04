//! One open capture and everything that belongs to its view.
use super::gfx::{Gfx, PageTex, SheetCache, Thumb};
use eframe::egui::{Pos2, Vec2};
use retroimpact::emu::analyze::{classify, Kind, PageInfo};
use retroimpact::emu::model::Document;
use retroimpact::emu::pageset::PageSet;
use retroimpact::emu::settings::{paper_geometry, RenderSettings};
use retroimpact::session::SessionTab;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

/// On-screen points per inch at 100% zoom.
pub const BASE_PPI: f32 = 96.0;
pub const MIN_ZOOM: f32 = 0.05;
pub const MAX_ZOOM: f32 = 8.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ZoomMode {
    Width,
    Page,
    Fixed,
}

impl ZoomMode {
    fn key(self) -> &'static str {
        match self {
            ZoomMode::Width => "width",
            ZoomMode::Page => "page",
            ZoomMode::Fixed => "fixed",
        }
    }
}

pub struct Tab {
    pub id: u64,
    pub name: String,
    /// None for built-in samples and jobs that were not saved.
    pub path: Option<PathBuf>,
    pub raw: Arc<Vec<u8>>,
    pub doc: Option<Arc<Document>>,
    /// The conversion we are waiting for.
    pub token: u64,
    pub busy: bool,
    /// The emulation options the current document was made with.
    pub emu_version: u64,
    /// "auto" or a profile key: belongs to this tab only.
    pub printer: String,
    /// Printers to step through with "Try next printer".
    pub printer_order: Vec<&'static str>,
    pub pages: PageSet,
    pub rotation: i32,
    pub strip: bool,
    pub mode: ZoomMode,
    pub zoom: f32,
    /// The zoom `pan` belongs to (0 = nothing laid out yet).
    pub laid_zoom: f32,
    /// Point to keep still on the next zoom change.
    pub anchor: Option<Pos2>,
    pub pan: Vec2,
    /// First page of the spread when not scrolling continuously.
    pub first: usize,
    pub goto: Option<usize>,
    pub current: usize,
    /// Thumbnail selection and the page a shift-click extends from.
    pub selected: BTreeSet<usize>,
    pub select_from: usize,
    /// The thumbnail rail scrolls to this page once.
    pub thumb_follow: Option<usize>,
    pub restore: Option<SessionTab>,
    pub sheets: HashMap<usize, SheetCache>,
    pub tex: HashMap<usize, PageTex>,
    pub thumbs: HashMap<usize, Thumb>,
}

impl Tab {
    pub fn new(id: u64, name: String, path: Option<PathBuf>, raw: Arc<Vec<u8>>) -> Self {
        Tab {
            id,
            name,
            path,
            raw,
            doc: None,
            token: 0,
            busy: false,
            emu_version: 0,
            printer: "auto".into(),
            printer_order: Vec::new(),
            pages: PageSet::default(),
            rotation: 0,
            strip: false,
            mode: ZoomMode::Width,
            zoom: 1.0,
            laid_zoom: 0.0,
            anchor: None,
            pan: Vec2::new(0.0, 12.0),
            first: 0,
            goto: None,
            current: 0,
            selected: BTreeSet::new(),
            select_from: 0,
            thumb_follow: None,
            restore: None,
            sheets: HashMap::new(),
            tex: HashMap::new(),
            thumbs: HashMap::new(),
        }
    }

    pub fn restore_from(&mut self, s: SessionTab) {
        if s.printer == "auto" || retroimpact::emu::model::profile(&s.printer).is_some() {
            self.printer = s.printer.clone();
        }
        self.rotation = s.rotation.rem_euclid(360) / 90 * 90;
        self.strip = s.strip;
        self.mode = match s.zoom_mode.as_str() {
            "page" => ZoomMode::Page,
            "fixed" => ZoomMode::Fixed,
            _ => ZoomMode::Width,
        };
        if s.zoom.is_finite() && s.zoom > 0.0 {
            self.zoom = s.zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        }
        self.restore = Some(s);
    }

    /// None for tabs without a file to reopen.
    pub fn session(&self) -> Option<SessionTab> {
        let path = self.path.as_ref()?.display().to_string();
        if let Some(r) = &self.restore {
            return Some(r.clone()); // not converted yet: keep what we were given
        }
        let (deleted, hidden, revealed) = self.pages.state();
        Some(SessionTab {
            path,
            printer: self.printer.clone(),
            zoom_mode: self.mode.key().into(),
            zoom: self.zoom,
            page: self.current,
            rotation: self.rotation,
            strip: self.strip,
            deleted,
            hidden,
            revealed,
        })
    }

    /// A new conversion replaces the document.
    pub fn set_document(&mut self, doc: Document, hide_flagged: bool, gfx: &mut Gfx) {
        self.release(gfx);
        let flags: std::collections::BTreeMap<usize, PageInfo> = classify(&doc).into_iter().filter(|i| i.kind != Kind::Ok).map(|i| (i.index, i)).collect();
        let first_document = self.doc.is_none();
        self.pages = PageSet::new(doc.pages.len(), flags);
        self.pages.hide_flagged = hide_flagged;
        self.selected.clear();
        self.first = 0;
        if let Some(r) = self.restore.take() {
            self.pages.apply(&r.deleted, &r.hidden, &r.revealed);
            self.goto = Some(r.page);
        } else if !first_document {
            self.goto = Some(self.current); // stay where we were
        }
        self.current = self.current.min(doc.pages.len().saturating_sub(1));
        self.doc = Some(Arc::new(doc));
        self.busy = false;
    }

    /// Give all GPU memory of this tab back.
    pub fn release(&mut self, gfx: &mut Gfx) {
        for (_, t) in self.tex.drain() {
            gfx.free(t.tid);
        }
        for (_, t) in self.thumbs.drain() {
            gfx.free(t.tid);
        }
        self.sheets.clear();
    }

    pub fn n_pages(&self) -> usize {
        self.doc.as_ref().map_or(0, |d| d.pages.len())
    }

    /// The look as this tab shows it.
    pub fn settings(&self, base: &RenderSettings) -> RenderSettings {
        let mut s = base.clone();
        s.rotation = self.rotation;
        s
    }

    /// (width, height) of sheet `i` in inches as displayed.
    pub fn page_size_in(&self, i: usize, s: &RenderSettings) -> (f32, f32) {
        let Some(doc) = &self.doc else { return (8.5, 11.0) };
        let Some(p) = doc.pages.get(i) else { return (8.5, 11.0) };
        let (pw, ph, ..) = paper_geometry(&s.paper, p.width_in, p.height_in, doc.carriage_in);
        if (self.rotation / 90) % 2 == 1 {
            (ph as f32, pw as f32)
        } else {
            (pw as f32, ph as f32)
        }
    }

    pub fn zoom_text(&self) -> String {
        match self.mode {
            ZoomMode::Width => "Fit width".into(),
            ZoomMode::Page => "Fit page".into(),
            ZoomMode::Fixed => format!("{:.0}%", self.zoom * 100.0),
        }
    }

    /// Step `dir` spreads from the current page.
    pub fn step_page(&mut self, dir: i32, columns: usize) {
        let vis = self.pages.visible();
        if vis.is_empty() {
            return;
        }
        let pos = vis.iter().position(|&p| p >= self.current).unwrap_or(vis.len() - 1) as i32;
        let step = if self.strip { 1 } else { columns.max(1) as i32 };
        let next = (pos + dir * step).clamp(0, vis.len() as i32 - 1) as usize;
        self.goto = Some(vis[next]);
        self.current = vis[next];
    }
}
