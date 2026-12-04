//! File > Open: an ordinary file window (tree of folders on the left) that can show the first page of every capture,
//! because printer files cannot be told apart by their names and the Windows dialog cannot draw them.
//!
//! Nothing here touches a drive from the window's own thread; see `files`.
use super::files::{self, Drive, DriveKind, Entry, Folder, Known, Listing};
use super::gfx::{hash_of, settings_key, Gfx};
use super::Action;
use eframe::egui::{self, Align2, Color32, FontId, Id, Key, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2};
use retroimpact::emu::analyze::{classify, Kind};
use retroimpact::emu::emulate::{emulate, thousands};
use retroimpact::emu::model::{Document, EmuOptions};
use retroimpact::emu::settings::{paper_geometry, RenderSettings};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Only the start of a file is read for its picture; a first page is never longer than this.
const PREVIEW_BYTES: u64 = 384 * 1024;
const DRAWS_PER_FRAME: usize = 3;
const KEEP: usize = 500;
/// A folder that has not answered for this long gets a word of explanation.
const SLOW: Duration = Duration::from_secs(3);
/// How often the folder on show is read again.
const LOOK_AGAIN: Duration = Duration::from_secs(2);
const WIDTH_MIN: f32 = 80.0;
const WIDTH_MAX: f32 = 320.0;
const ROW: f32 = 20.0;
pub const THREAD: &str = "thumbnails";

/// The "Files of type" choices.
const KINDS: [&str; 3] = ["Printer data", "Printer files (*.prn)", "All files (*.*)"];
const SORTS: [&str; 4] = ["Name", "Date modified", "Type", "Size"];

enum Preview {
    Waiting,
    /// Converted, not yet drawn.
    Ready(Arc<Document>, usize),
    Drawn { doc: Arc<Document>, bytes: usize, tex: egui::TextureId, key: u64 },
    Nothing(String),
}

/// The files waiting for their first page, newest request first so what is on screen comes before what was scrolled past.
#[derive(Default)]
struct Queue {
    wanted: Mutex<(VecDeque<(u64, PathBuf)>, bool)>,
    more: Condvar,
    done: Mutex<Vec<(u64, Result<(Document, usize), String>)>>,
}

/// The first page worth showing of the start of a file, as a document of its own.
fn first_page(path: &Path) -> Result<(Document, usize), String> {
    let mut data = Vec::new();
    std::fs::File::open(path).and_then(|f| f.take(PREVIEW_BYTES).read_to_end(&mut data)).map_err(|e| e.to_string())?;
    if data.is_empty() {
        return Err("empty file".into());
    }
    let mut doc = emulate(&data, &EmuOptions::default());
    let junk: BTreeSet<usize> = classify(&doc).into_iter().filter(|i| i.kind != Kind::Ok).map(|i| i.index).collect();
    let inked = |i: &usize| doc.pages[*i].n_dots() > 0;
    let pick = (0..doc.pages.len()).find(|i| inked(i) && !junk.contains(i)).or_else(|| (0..doc.pages.len()).find(inked));
    let Some(i) = pick else { return Err("nothing printable".into()) };
    let mut page = doc.pages.swap_remove(i);
    page.index = 0;
    doc.pages = vec![page];
    Ok((doc, data.len()))
}

fn worker(queue: Arc<Queue>, ctx: egui::Context) {
    loop {
        let (id, path) = {
            let mut wanted = queue.wanted.lock().unwrap();
            loop {
                if wanted.1 {
                    return;
                }
                if let Some(job) = wanted.0.pop_front() {
                    break job;
                }
                wanted = queue.more.wait(wanted).unwrap();
            }
        };
        // a file that trips up an emulator must cost its picture, not the thumbnail thread
        let page = std::panic::catch_unwind(|| first_page(&path)).unwrap_or_else(|_| Err("could not be read".into()));
        queue.done.lock().unwrap().push((id, page));
        ctx.request_repaint();
    }
}

/// A folder in the tree whose contents have been asked for.
struct Branch {
    coming: Option<mpsc::Receiver<Vec<Folder>>>,
    folders: Vec<Folder>,
}

/// What the browser remembers between launches.
pub struct BrowserPrefs<'a> {
    pub dir: &'a mut String,
    pub width: &'a mut f32,
    /// Index into `SORTS`.
    pub sort: &'a mut u8,
    pub reverse: &'a mut bool,
    /// Index into `KINDS`.
    pub kind: &'a mut u8,
    pub details: &'a mut bool,
    pub maximized: &'a mut bool,
}

/// What a click or a key asks for, carried out once the window has been drawn.
#[derive(Default)]
struct Wish {
    go: Option<PathBuf>,
    back: bool,
    forward: bool,
    up: bool,
    refresh: bool,
    open: Vec<PathBuf>,
    delete: bool,
}

#[derive(Default)]
pub struct Browser {
    pub open: bool,
    dir: PathBuf,
    dir_text: String,
    name_text: String,
    folders: Vec<Folder>,
    files: Vec<Entry>,
    places: Vec<Folder>,
    behind: Vec<PathBuf>,
    ahead: Vec<PathBuf>,
    selected: BTreeSet<PathBuf>,
    anchor: usize,
    error: String,
    /// Something that went wrong while deleting.
    complaint: String,
    reading: Option<(Instant, mpsc::Receiver<Listing>)>,
    looking: Option<mpsc::Receiver<Listing>>,
    looked: Option<Instant>,
    known: Known,
    monitor: Option<files::Monitor>,
    drives: Vec<Drive>,
    expanded: BTreeSet<PathBuf>,
    tree: HashMap<PathBuf, Branch>,
    /// Bring the current folder into view in the tree.
    reveal: bool,
    asking_delete: Vec<PathBuf>,
    deleting: Option<mpsc::Receiver<Result<(), String>>>,
    cache: HashMap<u64, (Preview, u64)>,
    queue: Option<Arc<Queue>>,
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.stop_pictures();
    }
}

fn entry_key(e: &Entry) -> u64 {
    hash_of(&(&e.path, e.len, e.modified))
}

/// `d:` and `d:\x` as the drive list writes them.
fn tidy(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    let b = s.as_bytes();
    if cfg!(windows) && b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        let rest = s[2..].replace('/', "\\");
        let rest = rest.trim_end_matches('\\');
        let rest = if rest.is_empty() { "\\" } else { rest };
        return PathBuf::from(format!("{}:{rest}", (b[0] as char).to_ascii_uppercase()));
    }
    p
}

fn kind_of(e: &Entry) -> String {
    if e.ext.is_empty() {
        "File".into()
    } else {
        format!("{} file", e.ext.to_uppercase())
    }
}

fn size_of(len: u64) -> String {
    format!("{} KB", thousands(len.div_ceil(1024) as usize))
}

fn shown(e: &Entry, kind: u8) -> bool {
    match kind {
        1 => e.ext == "prn" && e.printer,
        2 => true,
        _ => e.printer,
    }
}

// ---------------------------------------------------------------------------------------- small drawings

fn folder_icon(p: &egui::Painter, r: Rect) {
    let (w, h) = (r.width(), r.height());
    let back = Rect::from_min_max(r.min + Vec2::new(0.0, h * 0.12), r.max - Vec2::new(0.0, h * 0.12));
    p.rect_filled(Rect::from_min_size(back.min, Vec2::new(w * 0.45, h * 0.2)), w * 0.05, Color32::from_rgb(206, 160, 58));
    p.rect_filled(Rect::from_min_max(back.min + Vec2::new(0.0, h * 0.1), back.max), w * 0.05, Color32::from_rgb(206, 160, 58));
    p.rect_filled(Rect::from_min_max(back.min + Vec2::new(0.0, h * 0.24), back.max), w * 0.05, Color32::from_rgb(240, 200, 92));
}

fn file_icon(p: &egui::Painter, r: Rect) {
    let r = Rect::from_center_size(r.center(), Vec2::new(r.height() * 0.76, r.height()));
    let c = r.width() * 0.32;
    let outline = vec![r.left_top(), r.right_top() - Vec2::new(c, 0.0), r.right_top() + Vec2::new(0.0, c), r.right_bottom(), r.left_bottom()];
    p.add(Shape::convex_polygon(outline, Color32::from_gray(205), Stroke::new(1.0_f32, Color32::from_gray(110))));
    p.line_segment([r.right_top() - Vec2::new(c, 0.0), r.right_top() + Vec2::new(-c, c)], Stroke::new(1.0_f32, Color32::from_gray(110)));
    p.line_segment([r.right_top() + Vec2::new(-c, c), r.right_top() + Vec2::new(0.0, c)], Stroke::new(1.0_f32, Color32::from_gray(110)));
}

fn drive_icon(p: &egui::Painter, r: Rect, kind: DriveKind) {
    let body = Rect::from_center_size(r.center(), Vec2::new(r.width(), r.height() * 0.55));
    let fill = if kind == DriveKind::Removable { Color32::from_rgb(120, 160, 205) } else { Color32::from_gray(160) };
    p.rect_filled(body, 2.0, fill);
    p.circle_filled(body.right_center() - Vec2::new(body.width() * 0.2, 0.0), 1.5, Color32::from_rgb(60, 200, 90));
}

#[derive(Clone, Copy)]
enum Icon {
    None,
    Folder,
    Drive(DriveKind),
}

/// One line of the tree. `open` is `Some` where there is an arrow. Returns the line and whether the arrow was pressed.
fn tree_row(ui: &mut egui::Ui, id: Id, depth: usize, open: Option<bool>, icon: Icon, text: &str, current: bool) -> (egui::Response, bool) {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let galley = ui.fonts(|f| f.layout_no_wrap(text.to_string(), font, ui.visuals().text_color()));
    let indent = 4.0 + depth as f32 * 14.0;
    let width = (indent + 38.0 + galley.size().x).max(ui.available_width());
    let (r, _) = ui.allocate_exact_size(Vec2::new(width, ROW), Sense::hover());
    let row = ui.interact(r, id, Sense::click());
    let arrow = Rect::from_min_size(r.min + Vec2::new(indent, 0.0), Vec2::new(14.0, ROW));
    let toggle = open.map(|_| ui.interact(arrow, id.with("arrow"), Sense::click()));
    let p = ui.painter();
    if current || row.hovered() {
        p.rect_filled(r, 2.0, ui.visuals().selection.bg_fill.gamma_multiply(if current { 0.8 } else { 0.3 }));
    }
    if let (Some(open), Some(t)) = (open, &toggle) {
        let c = arrow.center();
        let points = if open {
            vec![c + Vec2::new(-4.0, -2.0), c + Vec2::new(4.0, -2.0), c + Vec2::new(0.0, 3.0)]
        } else {
            vec![c + Vec2::new(-2.0, -4.0), c + Vec2::new(3.0, 0.0), c + Vec2::new(-2.0, 4.0)]
        };
        let colour = if t.hovered() { ui.visuals().strong_text_color() } else { ui.visuals().weak_text_color() };
        p.add(Shape::convex_polygon(points, colour, Stroke::NONE));
    }
    let at = Rect::from_min_size(r.min + Vec2::new(indent + 16.0, 3.0), Vec2::splat(14.0));
    match icon {
        Icon::None => {}
        Icon::Folder => folder_icon(p, at),
        Icon::Drive(k) => drive_icon(p, at, k),
    }
    p.galley(Pos2::new(r.min.x + indent + 34.0, r.center().y - galley.size().y / 2.0), galley, ui.visuals().text_color());
    (row, toggle.is_some_and(|t| t.clicked()))
}

/// The maximise / restore button.
fn size_button(ui: &mut egui::Ui, maximized: bool) -> egui::Response {
    let resp = ui.add(egui::Button::new("").min_size(Vec2::new(26.0, 18.0))).on_hover_text(if maximized { "Restore" } else { "Maximize" });
    let s = Stroke::new(1.3_f32, ui.visuals().text_color());
    let c = resp.rect.center();
    if maximized {
        let a = Rect::from_center_size(c + Vec2::new(-1.5, 1.5), Vec2::splat(8.0));
        ui.painter().rect_stroke(a, 0.0, s, StrokeKind::Middle);
        ui.painter().line(vec![a.min + Vec2::new(3.0, 0.0), a.min + Vec2::new(3.0, -3.0), a.max + Vec2::new(3.0, -11.0), a.max + Vec2::new(3.0, -3.0), a.max + Vec2::new(0.0, -3.0)], s);
    } else {
        ui.painter().rect_stroke(Rect::from_center_size(c, Vec2::new(12.0, 10.0)), 0.0, s, StrokeKind::Middle);
    }
    resp
}

impl Browser {
    /// Show the browser in `start` (or the nearest folder that exists). `extra` are folders worth a shortcut.
    pub fn show_in(&mut self, ctx: &egui::Context, start: &str, extra: &[Folder]) {
        let h = files::home();
        let mut places: Vec<Folder> = vec![("Home".into(), h.clone())];
        places.extend(["Downloads", "Documents", "Desktop"].iter().map(|n| (n.to_string(), h.join(n))));
        places.extend(extra.iter().filter(|(_, p)| !p.as_os_str().is_empty()).cloned());
        let mut seen = BTreeSet::new();
        places.retain(|(_, p)| seen.insert(p.clone()));
        self.places = places;
        self.open = true;
        self.behind.clear();
        self.ahead.clear();
        self.tree.clear();
        self.expanded.clear();
        self.asking_delete.clear();
        self.complaint.clear();
        let monitor = files::Monitor::start(ctx);
        self.drives = monitor.drives();
        self.monitor = Some(monitor);
        let start = if start.trim().is_empty() { h } else { PathBuf::from(start) };
        self.read(ctx, start, true);
    }

    fn close(&mut self) {
        self.open = false;
        self.monitor = None;
        self.reading = None;
        self.looking = None;
        self.stop_pictures();
    }

    /// Start reading a folder; the window carries on and shows it as it arrives.
    fn read(&mut self, ctx: &egui::Context, dir: PathBuf, climb: bool) {
        let dir = tidy(dir);
        self.error.clear();
        self.complaint.clear();
        self.folders.clear();
        self.files.clear();
        self.selected.clear();
        self.name_text.clear();
        self.anchor = 0;
        // pictures still wanted from the old folder no longer matter, and its drive may be the one that is stuck
        self.stop_pictures();
        self.looking = None;
        self.arrive(dir.clone());
        self.reading = Some((Instant::now(), files::list(ctx, dir, climb, self.known.clone())));
    }

    fn arrive(&mut self, dir: PathBuf) {
        self.dir_text = dir.display().to_string();
        self.expanded.extend(dir.ancestors().skip(1).map(Path::to_path_buf));
        self.dir = dir;
        self.reveal = true;
    }

    /// Go somewhere new, remembering where we were.
    fn visit(&mut self, ctx: &egui::Context, dir: PathBuf) {
        let dir = tidy(dir);
        if dir != self.dir {
            self.behind.push(self.dir.clone());
            self.ahead.clear();
        }
        self.read(ctx, dir, false);
    }

    /// Let the thumbnail thread go; a new one is made when pictures are wanted again.
    fn stop_pictures(&mut self) {
        if let Some(q) = self.queue.take() {
            q.wanted.lock().unwrap().1 = true;
            q.more.notify_all();
        }
        self.cache.retain(|_, v| !matches!(v.0, Preview::Waiting));
    }

    fn sort(&mut self, by: u8, reverse: bool) {
        self.files.sort_by(|a, b| {
            let name = || a.name.to_lowercase().cmp(&b.name.to_lowercase());
            let o = match by {
                1 => b.modified.cmp(&a.modified).then_with(name),
                2 => a.ext.cmp(&b.ext).then_with(name),
                3 => b.len.cmp(&a.len).then_with(name),
                _ => name(),
            };
            if reverse {
                o.reverse()
            } else {
                o
            }
        });
    }

    fn take(&mut self, listing: Listing, by: u8, reverse: bool) {
        if listing.dir != self.dir {
            self.arrive(listing.dir.clone());
        }
        // the tree learns of folders made or removed here
        if let Some(b) = self.tree.get_mut(&listing.dir) {
            b.folders = listing.folders.clone();
        }
        self.folders = listing.folders;
        self.files = listing.files;
        self.error = listing.error;
        // say it plainly when the whole drive has gone
        let letter = self.dir.to_str().and_then(|s| s.split_once(':')).map(|(l, _)| l.to_string()).filter(|l| l.len() == 1);
        if let Some(l) = letter {
            if !self.error.is_empty() && !self.drives.iter().any(|d| l.starts_with(d.letter)) {
                self.error = format!("Drive {l}: is not connected.");
            }
        }
        self.sort(by, reverse);
        let here: BTreeSet<&PathBuf> = self.files.iter().map(|f| &f.path).chain(self.folders.iter().map(|f| &f.1)).collect();
        self.selected.retain(|p| here.contains(p));
    }

    fn same_as_shown(&self, l: &Listing) -> bool {
        if l.error != self.error || l.folders != self.folders || l.files.len() != self.files.len() {
            return false;
        }
        let mine: HashMap<&PathBuf, &Entry> = self.files.iter().map(|f| (&f.path, f)).collect();
        l.files.iter().all(|f| mine.get(&f.path).is_some_and(|&m| m == f))
    }

    /// Take in whatever the other threads have found.
    fn collect(&mut self, ctx: &egui::Context, by: u8, reverse: bool) {
        if let Some((_, rx)) = &self.reading {
            if let Some(l) = rx.try_iter().last() {
                if l.done {
                    self.reading = None;
                    self.looked = Some(Instant::now());
                }
                self.take(l, by, reverse);
            }
        } else if let Some(rx) = &self.looking {
            if let Some(l) = rx.try_iter().find(|l| l.done) {
                self.looking = None;
                self.looked = Some(Instant::now());
                if !self.same_as_shown(&l) {
                    self.take(l, by, reverse);
                }
            }
        } else if self.looked.is_none_or(|t| t.elapsed() >= LOOK_AGAIN) {
            self.looking = Some(files::list(ctx, self.dir.clone(), false, self.known.clone()));
        }
        ctx.request_repaint_after(LOOK_AGAIN);

        let now = self.monitor.as_ref().map(|m| m.drives()).unwrap_or_default();
        if now != self.drives {
            let changed: Vec<PathBuf> = now
                .iter()
                .chain(&self.drives)
                .filter(|d| !(now.contains(d) && self.drives.contains(d)))
                .map(|d| d.root.clone())
                .collect();
            self.tree.retain(|p, _| !changed.iter().any(|root| p.starts_with(root)));
            self.drives = now;
            // read the folder again at once rather than at the next turn
            if changed.iter().any(|root| self.dir.starts_with(root)) {
                self.looked = None;
                self.looking = None;
                ctx.request_repaint();
            }
        }

        for b in self.tree.values_mut() {
            if let Some(f) = b.coming.as_ref().and_then(|rx| rx.try_recv().ok()) {
                b.folders = f;
                b.coming = None;
            }
        }

        if let Some(result) = self.deleting.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.deleting = None;
            self.complaint = result.err().unwrap_or_default();
            self.looked = None;
            self.looking = None;
            ctx.request_repaint();
        }

        let Some(q) = &self.queue else { return };
        for (id, result) in q.done.lock().unwrap().drain(..) {
            if let Some(slot) = self.cache.get_mut(&id) {
                slot.0 = match result {
                    Ok((doc, bytes)) => Preview::Ready(Arc::new(doc), bytes),
                    Err(why) => Preview::Nothing(why),
                };
            }
        }
    }

    fn request(&mut self, ctx: &egui::Context, id: u64, path: &Path) {
        let queue = self.queue.get_or_insert_with(|| {
            let queue = Arc::new(Queue::default());
            let (q, c) = (queue.clone(), ctx.clone());
            // if the thread cannot be made there are simply no pictures
            let _ = std::thread::Builder::new().name(THREAD.into()).spawn(move || worker(q, c));
            queue
        });
        queue.wanted.lock().unwrap().0.push_front((id, path.to_path_buf()));
        queue.more.notify_one();
    }

    /// Ask for the picture of a file if it has none.
    fn want(&mut self, ctx: &egui::Context, file: &Entry, frame: u64) {
        let id = entry_key(file);
        if self.cache.contains_key(&id) {
            return;
        }
        if file.online_only {
            self.cache.insert(id, (Preview::Nothing("online only".into()), frame));
        } else {
            self.cache.insert(id, (Preview::Waiting, frame));
            self.request(ctx, id, &file.path);
        }
    }

    fn trim(&mut self, gfx: &mut Gfx) {
        if self.cache.len() <= KEEP {
            return;
        }
        let frame = gfx.frame;
        let old: Vec<u64> = self.cache.iter().filter(|(_, v)| v.1 != frame && !matches!(v.0, Preview::Waiting)).map(|(&k, _)| k).collect();
        for k in old {
            if let Some((Preview::Drawn { tex, .. }, _)) = self.cache.remove(&k) {
                gfx.free(tex);
            }
        }
    }

    /// Draw the first page of `file` inside `frame`; returns what it was recognised as.
    #[allow(clippy::too_many_arguments)]
    fn picture(&mut self, ui: &mut egui::Ui, base: &RenderSettings, gfx: &mut Gfx, file: &Entry, frame: Rect, draws: &mut usize) -> String {
        let mut s = base.clone();
        s.rotation = 0;
        let ppp = ui.ctx().pixels_per_point();
        let (w, h) = (frame.width(), frame.height());
        let look = settings_key(&s) ^ hash_of(&((w * ppp).round() as u32));
        self.want(ui.ctx(), file, gfx.frame);
        let mut note = String::new();
        let Some(slot) = self.cache.get_mut(&entry_key(file)) else { return note };
        slot.1 = gfx.frame;
        let stale = match &slot.0 {
            Preview::Ready(doc, bytes) => Some((doc.clone(), *bytes, None)),
            Preview::Drawn { doc, bytes, tex, key } if *key != look => Some((doc.clone(), *bytes, Some(*tex))),
            _ => None,
        };
        if let Some((doc, bytes, old)) = stale {
            if *draws < DRAWS_PER_FRAME {
                *draws += 1;
                let (pw, ph) = sheet_size(&doc, &s);
                let fit = (w / pw).min(h / ph);
                let (_texture, tex) = gfx.thumbnail(&doc, 0, &s, pw, (pw * fit * ppp).round().max(8.0) as u32);
                if let Some(old) = old {
                    gfx.free(old);
                }
                slot.0 = Preview::Drawn { doc, bytes, tex, key: look };
            } else {
                ui.ctx().request_repaint();
            }
        }
        match &slot.0 {
            Preview::Drawn { doc, bytes, tex, .. } => {
                let (pw, ph) = sheet_size(doc, &s);
                let fit = (w / pw).min(h / ph);
                let pic = Rect::from_center_size(frame.center(), Vec2::new(pw, ph) * fit);
                ui.painter().rect_filled(pic, 0.0, Color32::from_rgb(236, 234, 226));
                ui.painter().image(*tex, pic, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                let part = if (*bytes as u64) < file.len { " (picture made from the start of the file)" } else { "" };
                note = format!("{}{part}", doc.detected);
            }
            Preview::Nothing(why) => {
                ui.painter().rect_stroke(frame, 4.0, Stroke::new(1.0_f32, Color32::from_gray(100)), StrokeKind::Inside);
                ui.painter().text(frame.center(), Align2::CENTER_CENTER, why, FontId::proportional(11.0), ui.visuals().weak_text_color());
            }
            Preview::Waiting | Preview::Ready(..) => {
                ui.painter().rect_stroke(frame, 4.0, Stroke::new(1.0_f32, Color32::from_gray(80)), StrokeKind::Inside);
                ui.painter().text(frame.center(), Align2::CENTER_CENTER, "reading…", FontId::proportional(11.0), ui.visuals().weak_text_color());
            }
        }
        note
    }

    pub fn window(&mut self, ctx: &egui::Context, base: &RenderSettings, gfx: &mut Gfx, prefs: BrowserPrefs<'_>, actions: &mut Vec<Action>) {
        if !self.open {
            return;
        }
        self.collect(ctx, *prefs.sort, *prefs.reverse);
        let mut wish = Wish::default();
        let mut stay = true;
        let mut resort = false;
        let before = (*prefs.sort, *prefs.reverse);
        let screen = ctx.screen_rect();
        let maximized = *prefs.maximized;
        // each state has its own window, so that restoring returns to the size it had
        let mut window = egui::Window::new("Open").id(Id::new(("open-window", maximized))).title_bar(false).collapsible(false);
        if maximized {
            window = window.fixed_pos(screen.min + Vec2::splat(2.0)).fixed_size(screen.size() - Vec2::splat(18.0));
        } else {
            let size = Vec2::new((screen.width() - 80.0).clamp(560.0, 1100.0), (screen.height() - 120.0).clamp(360.0, 720.0));
            window = window.default_size(size).default_pos(screen.center() - size / 2.0).min_width(560.0).min_height(360.0);
        }
        window.show(ctx, |ui| {
            egui::TopBottomPanel::top("browse-top").show_inside(ui, |ui| {
                let title = ui.horizontal(|ui| {
                    ui.strong("Open raw printer data");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(egui::Button::new("✖").min_size(Vec2::new(26.0, 18.0))).on_hover_text("Close").clicked() {
                            stay = false;
                        }
                        if size_button(ui, maximized).clicked() {
                            *prefs.maximized = !maximized;
                        }
                    });
                });
                let bar = title.response.rect;
                let free = Rect::from_min_max(bar.min, Pos2::new(bar.max.x - 70.0, bar.max.y));
                // (dragging is left to the window itself)
                if ui.interact(free, ui.id().with("title"), Sense::click()).double_clicked() {
                    *prefs.maximized = !maximized;
                }
                ui.separator();
                ui.horizontal(|ui| {
                    wish.back = ui.add_enabled(!self.behind.is_empty(), egui::Button::new("⏴")).on_hover_text("Back (Alt+Left)").clicked();
                    wish.forward = ui.add_enabled(!self.ahead.is_empty(), egui::Button::new("⏵")).on_hover_text("Forward (Alt+Right)").clicked();
                    wish.up = ui.add_enabled(self.dir.parent().is_some(), egui::Button::new("⏶")).on_hover_text("Up one folder (Backspace)").clicked();
                    wish.refresh = ui.button("⟳").on_hover_text("Refresh (F5)").clicked();
                    let edit = ui.add(egui::TextEdit::singleline(&mut self.dir_text).desired_width(f32::INFINITY));
                    if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        wish.go = Some(PathBuf::from(self.dir_text.trim().trim_matches('"')));
                    }
                });
                ui.add_space(2.0);
            });
            egui::TopBottomPanel::bottom("browse-bottom").show_inside(ui, |ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("File name:");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        egui::ComboBox::from_id_salt("browse-kind").width(170.0).selected_text(KINDS[(*prefs.kind).min(2) as usize]).show_ui(ui, |ui| {
                            for (i, k) in KINDS.iter().enumerate() {
                                ui.selectable_value(prefs.kind, i as u8, *k);
                            }
                        });
                        ui.label("Files of type:");
                        let edit = ui.add(egui::TextEdit::singleline(&mut self.name_text).desired_width(f32::INFINITY));
                        if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !self.name_text.trim().is_empty() {
                            self.typed(&mut wish);
                        }
                    });
                });
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.selectable_value(prefs.details, false, "Thumbnails");
                    ui.selectable_value(prefs.details, true, "Details");
                    ui.separator();
                    if !*prefs.details {
                        egui::ComboBox::from_id_salt("browse-sort").width(100.0).selected_text(SORTS[(*prefs.sort).min(3) as usize]).show_ui(ui, |ui| {
                            for (i, k) in SORTS.iter().enumerate() {
                                if ui.selectable_value(prefs.sort, i as u8, *k).changed() {
                                    *prefs.reverse = false;
                                }
                            }
                        });
                        ui.add(egui::Slider::new(prefs.width, WIDTH_MIN..=WIDTH_MAX).show_value(false)).on_hover_text("Picture size");
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Cancel").clicked() {
                            stay = false;
                        }
                        let chosen = self.chosen_files();
                        let n = chosen.len();
                        let label = if n > 1 { format!("Open {n} files") } else { "Open".to_string() };
                        if ui.add_enabled(!self.selected.is_empty() || !self.name_text.trim().is_empty(), egui::Button::new(label)).clicked() {
                            if self.selected.is_empty() {
                                self.typed(&mut wish);
                            } else {
                                self.activate(&mut wish);
                            }
                        }
                        ui.separator();
                        if ui.add_enabled(n > 0 && self.deleting.is_none(), egui::Button::new("Delete…")).on_hover_text("Delete the selected files (Delete key)").clicked() {
                            wish.delete = true;
                        }
                        if ui.button("Windows dialog…").on_hover_text("The plain system file dialog, without page pictures").clicked() {
                            stay = false;
                            actions.push(Action::OpenSystem);
                        }
                    });
                });
            });
            egui::SidePanel::left("browse-tree").resizable(true).default_width(220.0).width_range(150.0..=420.0).show_inside(ui, |ui| {
                egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| self.tree_view(ui, &mut wish));
            });
            if *prefs.details && ui.available_width() > 560.0 {
                egui::SidePanel::right("browse-preview").resizable(true).default_width(240.0).width_range(150.0..=480.0).show_inside(ui, |ui| {
                    self.preview_pane(ui, base, gfx);
                });
            }
            egui::CentralPanel::default().show_inside(ui, |ui| {
                for text in [&self.error, &self.complaint] {
                    if !text.is_empty() {
                        ui.colored_label(Color32::LIGHT_RED, text);
                    }
                }
                if let Some((since, _)) = &self.reading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Reading the folder…");
                    });
                    if since.elapsed() > SLOW {
                        ui.label("This is taking a long time: the drive may not be answering. You can go somewhere else meanwhile.");
                    }
                    ui.ctx().request_repaint_after(Duration::from_millis(500));
                }
                let kind = *prefs.kind;
                let visible: Vec<Entry> = self.files.iter().filter(|f| shown(f, kind)).cloned().collect();
                // what the filter hides is not selected
                let hidden: Vec<PathBuf> = self.files.iter().filter(|f| !shown(f, kind) && self.selected.contains(&f.path)).map(|f| f.path.clone()).collect();
                for p in hidden {
                    self.selected.remove(&p);
                }
                let left_out = self.files.len() - visible.len();
                if left_out > 0 && self.reading.is_none() {
                    egui::TopBottomPanel::bottom("browse-left-out").show_inside(ui, |ui| {
                        ui.weak(format!("{left_out} other file{} not shown. Choose \"{}\" to see everything.", if left_out == 1 { "" } else { "s" }, KINDS[2]));
                    });
                }
                if *prefs.details {
                    self.table(ui, &visible, prefs.sort, prefs.reverse, &mut wish);
                } else {
                    egui::ScrollArea::vertical().id_salt(&self.dir).auto_shrink([false, false]).show(ui, |ui| {
                        self.nothing_here(ui, &visible);
                        self.grid(ui, base, gfx, &visible, prefs.width.clamp(WIDTH_MIN, WIDTH_MAX), &mut wish);
                    });
                }
                resort = (*prefs.sort, *prefs.reverse) != before;
            });
        });

        if !self.asking_delete.is_empty() {
            self.confirm_delete(ctx);
        } else {
            self.keys(ctx, *prefs.kind, &mut wish, &mut stay);
        }
        if resort {
            self.sort(*prefs.sort, *prefs.reverse);
        }
        if wish.delete && self.deleting.is_none() {
            self.asking_delete = self.chosen_files();
        }
        if !wish.open.is_empty() {
            stay = false;
            for p in wish.open {
                actions.push(Action::OpenPath(p));
            }
        } else if let Some(d) = wish.go {
            self.visit(ctx, d);
        } else if wish.up {
            if let Some(d) = self.dir.parent().map(Path::to_path_buf) {
                self.visit(ctx, d);
            }
        } else if wish.back {
            if let Some(d) = self.behind.pop() {
                self.ahead.push(self.dir.clone());
                self.read(ctx, d, false);
            }
        } else if wish.forward {
            if let Some(d) = self.ahead.pop() {
                self.behind.push(self.dir.clone());
                self.read(ctx, d, false);
            }
        } else if wish.refresh {
            self.tree.clear();
            self.known.lock().unwrap().clear();
            self.read(ctx, self.dir.clone(), false);
        }
        *prefs.dir = self.dir.display().to_string();
        if !stay {
            self.close();
        }
        self.trim(gfx);
    }

    fn chosen_files(&self) -> Vec<PathBuf> {
        self.files.iter().filter(|f| self.selected.contains(&f.path)).map(|f| f.path.clone()).collect()
    }

    /// Open what is selected: files are opened, a folder is entered.
    fn activate(&self, wish: &mut Wish) {
        let files = self.chosen_files();
        if files.is_empty() {
            wish.go = self.folders.iter().find(|f| self.selected.contains(&f.1)).map(|f| f.1.clone());
        } else {
            wish.open = files;
        }
    }

    /// Open what was typed into "File name". Whether it is a folder is learnt from what is listed, without asking the disk.
    fn typed(&self, wish: &mut Wish) {
        let text = self.name_text.trim().trim_matches('"');
        if !self.selected.is_empty() && text == self.selected_names() {
            self.activate(wish);
            return;
        }
        let p = self.dir.join(text);
        let is_file = self.files.iter().any(|f| f.path == p) || (p.parent() != Some(&self.dir) && p.extension().is_some());
        if is_file {
            wish.open = vec![p];
        } else {
            wish.go = Some(p);
        }
    }

    fn selected_names(&self) -> String {
        let names: Vec<&str> = self.files.iter().filter(|f| self.selected.contains(&f.path)).map(|f| f.name.as_str()).collect();
        match names.len() {
            0 => self.folders.iter().find(|f| self.selected.contains(&f.1)).map(|f| f.0.clone()).unwrap_or_default(),
            1 => names[0].to_string(),
            _ => names.iter().map(|n| format!("\"{n}\"")).collect::<Vec<_>>().join(" "),
        }
    }

    fn keys(&mut self, ctx: &egui::Context, kind: u8, wish: &mut Wish, stay: &mut bool) {
        let typing = ctx.wants_keyboard_input();
        let all: BTreeSet<PathBuf> = self.files.iter().filter(|f| shown(f, kind)).map(|f| f.path.clone()).collect();
        ctx.input(|i| {
            if i.key_pressed(Key::Escape) {
                *stay = false;
            }
            wish.refresh |= i.key_pressed(Key::F5);
            wish.back |= i.pointer.button_clicked(egui::PointerButton::Extra1) || (i.modifiers.alt && i.key_pressed(Key::ArrowLeft));
            wish.forward |= i.pointer.button_clicked(egui::PointerButton::Extra2) || (i.modifiers.alt && i.key_pressed(Key::ArrowRight));
            if !typing {
                if i.key_pressed(Key::Enter) && !self.selected.is_empty() {
                    self.activate(wish);
                }
                wish.up |= i.key_pressed(Key::Backspace);
                wish.delete |= i.key_pressed(Key::Delete);
            }
        });
        if !typing && ctx.input(|i| i.modifiers.command && i.key_pressed(Key::A)) {
            self.selected = all;
            self.name_text = self.selected_names();
        }
    }

    fn confirm_delete(&mut self, ctx: &egui::Context) {
        // only drives inside the computer can be counted on to have a Recycle Bin
        let recyclable = files::recyclable(&self.drives, &self.asking_delete[0]);
        match ask_delete(ctx, &self.asking_delete, recyclable) {
            Some(true) => {
                self.deleting = Some(files::recycle_later(ctx, std::mem::take(&mut self.asking_delete)));
            }
            Some(false) => self.asking_delete.clear(),
            None => {}
        }
    }

    // ------------------------------------------------------------------------------------ the tree

    fn tree_view(&mut self, ui: &mut egui::Ui, wish: &mut Wish) {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.strong("Quick access");
        for (n, (label, path)) in self.places.iter().enumerate() {
            let (row, _) = tree_row(ui, ui.id().with(("place", n)), 0, None, Icon::Folder, label, *path == self.dir);
            if row.on_hover_text(path.display().to_string()).clicked() {
                wish.go = Some(path.clone());
            }
        }
        ui.add_space(8.0);
        ui.strong("This PC");
        for d in self.drives.clone() {
            self.branch(ui, 0, &d.title(), &d.root, Icon::Drive(d.kind), wish);
        }
    }

    fn branch(&mut self, ui: &mut egui::Ui, depth: usize, label: &str, path: &Path, icon: Icon, wish: &mut Wish) {
        let open = self.expanded.contains(path);
        let empty = self.tree.get(path).is_some_and(|b| b.coming.is_none() && b.folders.is_empty());
        let current = path == self.dir;
        let (row, toggled) = tree_row(ui, Id::new(("tree", path)), depth, (!empty).then_some(open), icon, label, current);
        if current && self.reveal {
            ui.scroll_to_rect(row.rect, None);
            self.reveal = false;
        }
        let flip = toggled || row.double_clicked();
        if row.clicked() && !toggled {
            wish.go = Some(path.to_path_buf());
        }
        if flip {
            if open {
                self.expanded.remove(path);
            } else {
                self.expanded.insert(path.to_path_buf());
                // look afresh each time it is opened
                self.tree.remove(path);
            }
        }
        if !self.expanded.contains(path) {
            return;
        }
        let ctx = ui.ctx().clone();
        let b = self.tree.entry(path.to_path_buf()).or_insert_with(|| Branch { coming: Some(files::subfolders(&ctx, path.to_path_buf())), folders: Vec::new() });
        let mut folders = b.folders.clone();
        let waiting = b.coming.is_some();
        // the way to where we are is shown even through folders that are normally hidden
        if let Ok(rest) = self.dir.strip_prefix(path) {
            if let Some(next) = rest.components().next() {
                let child = path.join(next);
                if !waiting && !folders.iter().any(|f| f.1 == child) {
                    folders.push((next.as_os_str().to_string_lossy().to_string(), child));
                }
            }
        }
        if waiting && folders.is_empty() {
            tree_row(ui, Id::new(("tree-wait", path)), depth + 1, None, Icon::None, "reading…", false);
        }
        for (name, child) in folders {
            self.branch(ui, depth + 1, &name, &child, Icon::Folder, wish);
        }
    }

    // ------------------------------------------------------------------------------------ the files

    fn nothing_here(&self, ui: &mut egui::Ui, visible: &[Entry]) {
        if self.reading.is_none() && self.error.is_empty() && visible.is_empty() && self.folders.is_empty() {
            ui.weak("There is nothing of this kind in this folder.");
        }
    }

    /// Ctrl adds to the selection, Shift takes a range, a plain click takes one.
    fn click(&mut self, ui: &egui::Ui, visible: &[Entry], n: usize) {
        let path = visible[n].path.clone();
        let m = ui.input(|i| i.modifiers);
        if m.shift {
            let (a, b) = (self.anchor.min(n), self.anchor.max(n));
            self.selected = visible[a.min(visible.len() - 1)..=b.min(visible.len() - 1)].iter().map(|f| f.path.clone()).collect();
        } else if m.command {
            if !self.selected.remove(&path) {
                self.selected.insert(path);
            }
            self.anchor = n;
        } else {
            self.selected = [path].into();
            self.anchor = n;
        }
        self.name_text = self.selected_names();
    }

    fn file_response(&mut self, ui: &egui::Ui, resp: egui::Response, visible: &[Entry], n: usize, wish: &mut Wish) {
        let path = visible[n].path.clone();
        if resp.double_clicked() {
            wish.open = vec![path.clone()];
        } else if resp.clicked() {
            self.click(ui, visible, n);
        } else if resp.secondary_clicked() && !self.selected.contains(&path) {
            self.selected = [path].into();
            self.anchor = n;
            self.name_text = self.selected_names();
        }
        resp.context_menu(|ui| {
            if ui.button("Open").clicked() {
                self.activate(wish);
                ui.close();
            }
            if ui.button("Delete…").clicked() {
                wish.delete = true;
                ui.close();
            }
        });
    }

    fn folder_response(&mut self, resp: &egui::Response, path: &Path, wish: &mut Wish) {
        if resp.double_clicked() {
            wish.go = Some(path.to_path_buf());
        } else if resp.clicked() {
            self.selected = [path.to_path_buf()].into();
            self.name_text = self.selected_names();
        }
    }

    fn grid(&mut self, ui: &mut egui::Ui, base: &RenderSettings, gfx: &mut Gfx, visible: &[Entry], w: f32, wish: &mut Wish) {
        let w = w.round();
        let h = (w * 1.25).round();
        let cell = Vec2::new(w + 14.0, h + 42.0);
        // folders come first, in tiles of their own that are not as tall
        let tile = Vec2::new(cell.x.max(110.0), 92.0);
        let folders = self.folders.clone();
        if !folders.is_empty() {
            let cols = ((ui.available_width() / tile.x).floor() as usize).max(1);
            let rows = folders.len().div_ceil(cols);
            let (area, _) = ui.allocate_exact_size(Vec2::new(cols as f32 * tile.x, rows as f32 * tile.y), Sense::hover());
            for (n, (name, path)) in folders.iter().enumerate() {
                let r = Rect::from_min_size(area.min + Vec2::new((n % cols) as f32 * tile.x, (n / cols) as f32 * tile.y), tile);
                if !ui.is_rect_visible(r) {
                    continue;
                }
                let resp = ui.interact(r, ui.id().with(("folder", path)), Sense::click());
                highlight(ui, r, self.selected.contains(path), resp.hovered());
                folder_icon(ui.painter(), Rect::from_center_size(Pos2::new(r.center().x, r.min.y + 30.0), Vec2::splat(52.0)));
                caption(ui, name, r.center().x, r.min.y + 56.0, tile.x - 10.0);
                self.folder_response(&resp.clone().on_hover_text(name), path, wish);
            }
            ui.add_space(6.0);
        }
        let cols = ((ui.available_width() / cell.x).floor() as usize).max(1);
        let rows = visible.len().div_ceil(cols);
        let (area, _) = ui.allocate_exact_size(Vec2::new(cols as f32 * cell.x, rows as f32 * cell.y), Sense::hover());
        let clip = ui.clip_rect();
        let top = (((clip.min.y - area.min.y) / cell.y).floor().max(0.0) as usize) * cols;
        let bottom = ((((clip.max.y - area.min.y) / cell.y).ceil().max(0.0) as usize) * cols).min(visible.len());
        // backwards, so that the top of the view is converted first
        for n in (top..bottom).rev() {
            if visible[n].printer {
                self.want(ui.ctx(), &visible[n], gfx.frame);
            }
        }
        let mut draws = 0;
        for n in top..bottom {
            let file = &visible[n];
            let r = Rect::from_min_size(area.min + Vec2::new((n % cols) as f32 * cell.x, (n / cols) as f32 * cell.y), cell);
            let frame = Rect::from_min_size(r.min + Vec2::new(7.0, 5.0), Vec2::new(w, h));
            let resp = ui.interact(r, ui.id().with(("file", &file.path)), Sense::click());
            highlight(ui, r, self.selected.contains(&file.path), resp.hovered());
            let note = if file.printer {
                self.picture(ui, base, gfx, file, frame, &mut draws)
            } else {
                file_icon(ui.painter(), Rect::from_center_size(frame.center(), Vec2::splat((w * 0.5).min(80.0))));
                "not printer data".to_string()
            };
            caption(ui, &file.name, r.center().x, frame.max.y + 4.0, w + 4.0);
            let when = file.modified.map(files::local_time).unwrap_or_default();
            let resp = resp.on_hover_text(format!("{}\n{} bytes\n{when}\n{note}", file.name, thousands(file.len as usize)).trim_end().to_string());
            self.file_response(ui, resp, visible, n, wish);
        }
    }

    fn table(&mut self, ui: &mut egui::Ui, visible: &[Entry], sort: &mut u8, reverse: &mut bool, wish: &mut Wish) {
        const FIXED: [f32; 3] = [130.0, 80.0, 80.0];
        let full = ui.available_width();
        let first = (full - FIXED.iter().sum::<f32>() - 12.0).max(140.0);
        let widths = [first, FIXED[0], FIXED[1], FIXED[2]];
        let font = egui::TextStyle::Body.resolve(ui.style());
        let cells = |ui: &egui::Ui, r: Rect, texts: [&str; 4], strong: bool| {
            let colour = if strong { ui.visuals().strong_text_color() } else { ui.visuals().text_color() };
            let mut x = r.min.x;
            for (c, (text, width)) in texts.iter().zip(widths).enumerate() {
                let inset = if c == 0 { 22.0 } else { 4.0 };
                let clip = Rect::from_min_size(Pos2::new(x, r.min.y), Vec2::new(width - 4.0, r.height())).intersect(ui.clip_rect());
                let (at, align) = if c == 3 { (x + width - 8.0, Align2::RIGHT_CENTER) } else { (x + inset, Align2::LEFT_CENTER) };
                ui.painter().with_clip_rect(clip).text(Pos2::new(at, r.center().y), align, text, font.clone(), colour);
                x += width;
            }
        };
        // headings: a click sorts by the column, another turns it round
        let (head, _) = ui.allocate_exact_size(Vec2::new(full, ROW), Sense::hover());
        let mut x = head.min.x;
        for (c, width) in widths.iter().enumerate() {
            let r = Rect::from_min_size(Pos2::new(x, head.min.y), Vec2::new(*width, ROW));
            let resp = ui.interact(r, ui.id().with(("heading", c)), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(r, 2.0, ui.visuals().widgets.hovered.weak_bg_fill);
            }
            if resp.clicked() {
                *reverse = *sort as usize == c && !*reverse;
                *sort = c as u8;
            }
            x += width;
        }
        let mut titles: Vec<String> = SORTS.iter().map(|s| s.to_string()).collect();
        // names and types start at the beginning of the alphabet, dates and sizes with the newest and largest
        let rising = matches!(*sort, 0 | 2) != *reverse;
        titles[(*sort).min(3) as usize].push_str(if rising { " ⏶" } else { " ⏷" });
        cells(ui, head, [&titles[0], &titles[1], &titles[2], &titles[3]], true);
        ui.separator();
        self.nothing_here(ui, visible);
        let folders = self.folders.clone();
        let total = folders.len() + visible.len();
        egui::ScrollArea::vertical().id_salt(("table", &self.dir)).auto_shrink([false, false]).show_rows(ui, ROW, total, |ui, rows| {
            for n in rows {
                let (r, _) = ui.allocate_exact_size(Vec2::new(full - 12.0, ROW), Sense::hover());
                let icon = Rect::from_min_size(r.min + Vec2::new(3.0, 3.0), Vec2::splat(14.0));
                if let Some((name, path)) = folders.get(n) {
                    let resp = ui.interact(r, Id::new(("row", path)), Sense::click());
                    highlight(ui, r, self.selected.contains(path), resp.hovered());
                    folder_icon(ui.painter(), icon);
                    cells(ui, r, [name, "", "Folder", ""], false);
                    self.folder_response(&resp, path, wish);
                } else if let Some(file) = visible.get(n - folders.len()) {
                    let resp = ui.interact(r, Id::new(("row", &file.path)), Sense::click());
                    highlight(ui, r, self.selected.contains(&file.path), resp.hovered());
                    file_icon(ui.painter(), icon);
                    let when = file.modified.map(files::local_time).unwrap_or_default();
                    cells(ui, r, [&file.name, &when, &kind_of(file), &size_of(file.len)], false);
                    self.file_response(ui, resp, visible, n - folders.len(), wish);
                }
            }
        });
    }

    /// Beside the details list: the first page of the selected file.
    fn preview_pane(&mut self, ui: &mut egui::Ui, base: &RenderSettings, gfx: &mut Gfx) {
        let one = (self.selected.len() == 1).then(|| self.files.iter().find(|f| self.selected.contains(&f.path)).cloned()).flatten();
        let area = ui.available_rect_before_wrap();
        let Some(file) = one else {
            ui.weak("Select a file to see its first page.");
            ui.allocate_rect(ui.available_rect_before_wrap(), Sense::hover());
            return;
        };
        let frame = Rect::from_min_max(area.min + Vec2::splat(4.0), Pos2::new(area.max.x - 4.0, area.max.y - 48.0));
        let note = if file.printer && frame.height() > 40.0 {
            let mut draws = 0;
            self.picture(ui, base, gfx, &file, frame, &mut draws)
        } else {
            ui.painter().text(frame.center(), Align2::CENTER_CENTER, "not printer data", FontId::proportional(12.0), ui.visuals().weak_text_color());
            String::new()
        };
        ui.allocate_rect(Rect::from_min_max(area.min, Pos2::new(area.max.x, frame.max.y + 4.0)), Sense::hover());
        ui.add(egui::Label::new(&file.name).truncate());
        ui.add(egui::Label::new(egui::RichText::new(note).weak()).truncate());
    }
}

/// "Really delete these?" Returns the answer once there is one.
pub(super) fn ask_delete(ctx: &egui::Context, paths: &[PathBuf], recyclable: bool) -> Option<bool> {
    let mut answer = None;
    let modal = egui::Modal::new(Id::new("ask-delete")).show(ctx, |ui| {
        ui.set_max_width(420.0);
        let what = if paths.len() == 1 { "this file".to_string() } else { format!("these {} files", paths.len()) };
        if recyclable {
            ui.heading(format!("Move {what} to the Recycle Bin?"));
        } else {
            ui.heading(format!("Permanently delete {what}?"));
            ui.colored_label(Color32::LIGHT_RED, "This drive has no Recycle Bin, so this cannot be undone.");
        }
        ui.add_space(4.0);
        for p in paths.iter().take(8) {
            ui.label(p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
        }
        if paths.len() > 8 {
            ui.label(format!("… and {} more", paths.len() - 8));
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button(if recyclable { "Move to Recycle Bin" } else { "Delete permanently" }).clicked() {
                answer = Some(true);
            }
            if ui.button("Cancel").clicked() {
                answer = Some(false);
            }
        });
    });
    // Enter agrees only where the file can be got back
    if recyclable && ctx.input(|i| i.key_pressed(Key::Enter)) {
        answer = answer.or(Some(true));
    }
    if modal.should_close() {
        answer = answer.or(Some(false));
    }
    answer
}

fn highlight(ui: &egui::Ui, r: Rect, selected: bool, hovered: bool) {
    if selected || hovered {
        let fill = ui.visuals().selection.bg_fill.gamma_multiply(if selected { 0.8 } else { 0.3 });
        ui.painter().rect_filled(r.shrink(1.0), 4.0, fill);
    }
}

/// A name of at most two lines, centred under a picture.
fn caption(ui: &egui::Ui, text: &str, x: f32, y: f32, width: f32) {
    let mut job = egui::text::LayoutJob::simple(text.to_string(), FontId::proportional(11.0), ui.visuals().text_color(), width);
    job.wrap.max_rows = 2;
    job.wrap.break_anywhere = true;
    job.halign = egui::Align::Center;
    let galley = ui.fonts(|f| f.layout_job(job));
    ui.painter().galley(Pos2::new(x, y), galley, ui.visuals().text_color());
}

fn sheet_size(doc: &Document, s: &RenderSettings) -> (f32, f32) {
    let p = &doc.pages[0];
    let (pw, ph, ..) = paper_geometry(&s.paper, p.width_in, p.height_in, doc.carriage_in);
    (pw as f32, ph as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn drive_paths_are_written_one_way() {
        assert_eq!(tidy("d:".into()), PathBuf::from("D:\\"));
        assert_eq!(tidy("d:/prints/".into()), PathBuf::from("D:\\prints"));
        assert_eq!(tidy(r"\\server\share".into()), PathBuf::from(r"\\server\share"));
    }
}
