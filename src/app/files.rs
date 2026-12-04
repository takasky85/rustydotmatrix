//! What the Open window asks of the disks. Everything that can wait on a drive runs on a thread of its own: a failing
//! card reader or a network drive that has gone away can keep a single question waiting for a very long time.
use eframe::egui;
use retroimpact::sniff;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// Only files named like this are looked into; the rest are never printer data.
const CANDIDATES: [&str; 9] = ["prn", "spool", "raw", "lst", "bin", "dat", "txt", "out", ""];

#[derive(Clone, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    /// Lower case, without the dot.
    pub ext: String,
    pub len: u64,
    pub modified: Option<SystemTime>,
    /// Looks like something a printer was sent.
    pub printer: bool,
    /// A cloud file that is not on this computer; reading it would download it.
    pub online_only: bool,
}

pub type Folder = (String, PathBuf);

/// What a folder holds.
#[derive(Clone)]
pub struct Listing {
    pub dir: PathBuf,
    pub folders: Vec<Folder>,
    pub files: Vec<Entry>,
    pub error: String,
    /// False while files are still being looked into.
    pub done: bool,
}

/// What has been found out about files already, so that looking again costs nothing.
pub type Known = Arc<Mutex<HashMap<(PathBuf, u64, Option<SystemTime>), bool>>>;

pub fn home() -> PathBuf {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(windows)]
fn attributes(m: &std::fs::Metadata) -> u32 {
    std::os::windows::fs::MetadataExt::file_attributes(m)
}

#[cfg(not(windows))]
fn attributes(_: &std::fs::Metadata) -> u32 {
    0
}

const HIDDEN_SYSTEM: u32 = 0x2 | 0x4;
const ONLINE_ONLY: u32 = 0x1000 | 0x40000 | 0x400000;

/// The folders and files in `dir`, none of the files opened yet.
fn entries(dir: &Path) -> std::io::Result<(Vec<Folder>, Vec<Entry>)> {
    let (mut folders, mut files) = (Vec::new(), Vec::new());
    for e in std::fs::read_dir(dir)?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name.starts_with('$') {
            continue;
        }
        let path = e.path();
        let Ok(mut meta) = e.metadata() else { continue };
        if meta.is_symlink() {
            let Ok(m) = std::fs::metadata(&path) else { continue };
            meta = m;
        }
        let attrs = attributes(&meta);
        if attrs & HIDDEN_SYSTEM == HIDDEN_SYSTEM || (meta.is_dir() && attrs & 0x2 != 0) {
            continue;
        }
        if meta.is_dir() {
            folders.push((name, path));
        } else {
            let ext = path.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
            files.push(Entry { path, name, ext, len: meta.len(), modified: meta.modified().ok(), printer: false, online_only: attrs & ONLINE_ONLY != 0 });
        }
    }
    folders.sort_by_key(|f| f.0.to_lowercase());
    Ok((folders, files))
}

fn look_into(e: &Entry, known: &Known) -> bool {
    if !CANDIDATES.contains(&e.ext.as_str()) || e.len == 0 {
        return false;
    }
    if e.online_only {
        return sniff::PRINTER_EXTENSIONS.contains(&e.ext.as_str());
    }
    let key = (e.path.clone(), e.len, e.modified);
    if let Some(&v) = known.lock().unwrap().get(&key) {
        return v;
    }
    let mut head = Vec::new();
    // a file that cannot be read just now (still being written, say) is asked about again next time
    if std::fs::File::open(&e.path).and_then(|f| f.take(sniff::SNIFF_BYTES).read_to_end(&mut head)).is_err() {
        return false;
    }
    let v = sniff::is_printer_data(&head, &e.ext);
    known.lock().unwrap().insert(key, v);
    v
}

/// Read `dir` on a thread of its own, sending what is known so far now and then and all of it at the end. With `climb`,
/// a folder that no longer exists gives way to the nearest one that does.
pub fn list(ctx: &egui::Context, dir: PathBuf, climb: bool, known: Known) -> mpsc::Receiver<Listing> {
    let (tx, rx) = mpsc::channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let mut dir = dir;
        if climb {
            while !dir.is_dir() && dir.pop() {}
            if !dir.is_dir() {
                dir = home();
            }
        }
        let mut out = Listing { dir, folders: Vec::new(), files: Vec::new(), error: String::new(), done: false };
        match entries(&out.dir) {
            Err(e) => out.error = format!("Cannot open {}: {e}", out.dir.display()),
            Ok((folders, files)) => {
                out.folders = folders;
                let mut said = Instant::now();
                for mut f in files {
                    f.printer = look_into(&f, &known);
                    out.files.push(f);
                    if said.elapsed() > Duration::from_millis(250) {
                        said = Instant::now();
                        if tx.send(out.clone()).is_err() {
                            return; // nobody is waiting any more
                        }
                        ctx.request_repaint();
                    }
                }
            }
        }
        out.done = true;
        let _ = tx.send(out);
        ctx.request_repaint();
    });
    rx
}

/// The folders inside `dir`, for the tree.
pub fn subfolders(ctx: &egui::Context, dir: PathBuf) -> mpsc::Receiver<Vec<Folder>> {
    let (tx, rx) = mpsc::channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(entries(&dir).map(|(f, _)| f).unwrap_or_default());
        ctx.request_repaint();
    });
    rx
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum DriveKind {
    Fixed,
    Removable,
    Network,
    Optical,
    Other,
}

#[derive(Clone, PartialEq)]
pub struct Drive {
    pub root: PathBuf,
    pub letter: char,
    pub kind: DriveKind,
    /// The volume's name; `None` until it has answered, or if there is nothing in the drive.
    pub label: Option<String>,
}

impl Drive {
    pub fn title(&self) -> String {
        let plain = match self.kind {
            DriveKind::Fixed => "Local disk",
            DriveKind::Removable => "Removable drive",
            DriveKind::Network => "Network drive",
            DriveKind::Optical => "Disc drive",
            DriveKind::Other => "Drive",
        };
        let name = self.label.as_deref().filter(|l| !l.is_empty()).unwrap_or(plain);
        format!("{name} ({}:)", self.letter)
    }
}

/// Keeps the list of drives up to date, so that one plugged in while the window is open appears in it.
pub struct Monitor {
    drives: Arc<Mutex<Vec<Drive>>>,
    quit: Arc<AtomicBool>,
}

impl Monitor {
    pub fn start(ctx: &egui::Context) -> Monitor {
        let drives = Arc::new(Mutex::new(present()));
        let quit = Arc::new(AtomicBool::new(false));
        let (d, q, ctx) = (drives.clone(), quit.clone(), ctx.clone());
        std::thread::spawn(move || watch(d, q, ctx));
        Monitor { drives, quit }
    }

    pub fn drives(&self) -> Vec<Drive> {
        self.drives.lock().unwrap().clone()
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::Relaxed);
    }
}

fn watch(drives: Arc<Mutex<Vec<Drive>>>, quit: Arc<AtomicBool>, ctx: egui::Context) {
    // each drive is asked its name on a thread of its own, one question at a time, so a stuck drive holds up only itself
    let mut asking: HashMap<char, mpsc::Receiver<Option<String>>> = HashMap::new();
    let mut asked: HashMap<char, Instant> = HashMap::new();
    while !quit.load(Ordering::Relaxed) {
        let before = drives.lock().unwrap().clone();
        let mut now = present();
        asked.retain(|l, _| now.iter().any(|d| d.letter == *l));
        asking.retain(|l, _| now.iter().any(|d| d.letter == *l));
        for d in &mut now {
            d.label = before.iter().find(|b| b.letter == d.letter).and_then(|b| b.label.clone());
            if let Some(rx) = asking.get(&d.letter) {
                match rx.try_recv() {
                    Ok(label) => {
                        d.label = label;
                        asking.remove(&d.letter);
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        asking.remove(&d.letter);
                    }
                    Err(mpsc::TryRecvError::Empty) => continue,
                }
            }
            // drives whose contents can be changed are asked again, to notice a card or disc being put in
            let changeable = matches!(d.kind, DriveKind::Removable | DriveKind::Optical);
            let due = asked.get(&d.letter).is_none_or(|t| changeable && t.elapsed() > Duration::from_secs(3));
            if due && !asking.contains_key(&d.letter) {
                asked.insert(d.letter, Instant::now());
                let (tx, rx) = mpsc::channel();
                let root = d.root.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(volume_label(&root));
                });
                asking.insert(d.letter, rx);
            }
        }
        if now != before {
            *drives.lock().unwrap() = now;
            ctx.request_repaint();
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

#[cfg(windows)]
fn wide(p: &Path) -> Vec<u16> {
    std::os::windows::ffi::OsStrExt::encode_wide(p.as_os_str()).chain(std::iter::once(0)).collect()
}

/// The drives there are, without asking any of them anything.
#[cfg(windows)]
fn present() -> Vec<Drive> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    // SAFETY: takes no arguments and only reports which letters are in use
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| {
            let letter = (b'A' + i) as char;
            let root = PathBuf::from(format!("{letter}:\\"));
            // SAFETY: a terminated string that lives across the call
            let kind = match unsafe { GetDriveTypeW(wide(&root).as_ptr()) } {
                2 => DriveKind::Removable,
                3 => DriveKind::Fixed,
                4 => DriveKind::Network,
                5 => DriveKind::Optical,
                _ => DriveKind::Other,
            };
            Drive { root, letter, kind, label: None }
        })
        .collect()
}

#[cfg(windows)]
fn volume_label(root: &Path) -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;
    use windows_sys::Win32::System::Diagnostics::Debug::{SetThreadErrorMode, SEM_FAILCRITICALERRORS};
    let mut name = [0u16; 261];
    // SAFETY: the buffer's length is passed with it and the other results are not asked for
    let ok = unsafe {
        // an empty drive should fail quietly rather than ask for a disk
        SetThreadErrorMode(SEM_FAILCRITICALERRORS, std::ptr::null_mut());
        GetVolumeInformationW(wide(root).as_ptr(), name.as_mut_ptr(), name.len() as u32, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), 0)
    };
    (ok != 0).then(|| String::from_utf16_lossy(&name[..name.iter().position(|&c| c == 0).unwrap_or(0)]))
}

#[cfg(not(windows))]
fn present() -> Vec<Drive> {
    vec![Drive { root: PathBuf::from("/"), letter: '/', kind: DriveKind::Fixed, label: None }]
}

#[cfg(not(windows))]
fn volume_label(_: &Path) -> Option<String> {
    None
}

/// Delete files, into the Recycle Bin where the drive has one. Windows warns before destroying anything it cannot keep.
#[cfg(windows)]
pub fn recycle(paths: &[PathBuf]) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::{SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_WANTNUKEWARNING, FO_DELETE, SHFILEOPSTRUCTW};
    let mut from: Vec<u16> = Vec::new();
    for p in paths {
        // a relative name or a wildcard could take more than was chosen
        if !p.is_absolute() || p.to_string_lossy().contains(['*', '?']) || p.is_dir() {
            return Err(format!("{} cannot be deleted from here", p.display()));
        }
        from.extend(wide(p));
    }
    from.push(0);
    // SAFETY: `from` is a doubly terminated list of names that lives across the call; the rest of the structure is zero
    let (code, aborted) = unsafe {
        let mut op: SHFILEOPSTRUCTW = std::mem::zeroed();
        op.wFunc = FO_DELETE;
        op.pFrom = from.as_ptr();
        op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING) as _;
        let code = SHFileOperationW(&mut op);
        (code, { op.fAnyOperationsAborted })
    };
    match (code, aborted) {
        (0, 0) => Ok(()),
        (0, _) => Err("Not everything was deleted.".into()),
        (c, _) => Err(format!("Windows could not delete (error {c}). The file may be in use or protected.")),
    }
}

#[cfg(not(windows))]
pub fn recycle(_: &[PathBuf]) -> Result<(), String> {
    Err("deleting is only available on Windows so far".into())
}

/// Can a file deleted from where `path` is be got back? Only drives inside the computer can be counted on.
pub fn recyclable(drives: &[Drive], path: &Path) -> bool {
    drives.iter().any(|d| d.kind == DriveKind::Fixed && path.starts_with(&d.root))
}

/// The drives as they are now, without their names.
pub fn drives_now() -> Vec<Drive> {
    present()
}

/// `recycle` on a thread of its own.
pub fn recycle_later(ctx: &egui::Context, paths: Vec<PathBuf>) -> mpsc::Receiver<Result<(), String>> {
    let (tx, rx) = mpsc::channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(recycle(&paths));
        ctx.request_repaint();
    });
    rx
}

/// A date and time as the clock on this computer would have shown it.
#[cfg(windows)]
pub fn local_time(t: SystemTime) -> String {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let Ok(since) = t.duration_since(SystemTime::UNIX_EPOCH) else { return String::new() };
    // Windows counts hundreds of nanoseconds from 1601
    let ticks = since.as_nanos() as u64 / 100 + 116_444_736_000_000_000;
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    // SAFETY: plain conversions between structures on the stack
    unsafe {
        let mut utc: SYSTEMTIME = std::mem::zeroed();
        let mut here: SYSTEMTIME = std::mem::zeroed();
        if FileTimeToSystemTime(&ft, &mut utc) == 0 || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut here) == 0 {
            return String::new();
        }
        format!("{:04}-{:02}-{:02} {:02}:{:02}", here.wYear, here.wMonth, here.wDay, here.wHour, here.wMinute)
    }
}

#[cfg(not(windows))]
pub fn local_time(_: SystemTime) -> String {
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_a_folder_and_deletes_from_it() {
        let dir = std::env::temp_dir().join(format!("ri-files-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.bin"), b"\x1b@\x1bEHI\x1bF\r\n").unwrap();
        std::fs::write(dir.join("notes.txt"), b"nothing to print\r\n").unwrap();
        let rx = list(&egui::Context::default(), dir.clone(), false, Known::default());
        let l = rx.iter().find(|l| l.done).unwrap();
        assert_eq!(l.folders.len(), 1);
        let mut found: Vec<(String, bool)> = l.files.iter().map(|f| (f.name.clone(), f.printer)).collect();
        found.sort();
        assert_eq!(found, [("a.bin".to_string(), true), ("notes.txt".to_string(), false)]);
        assert!(recycle(&[PathBuf::from("a.bin")]).is_err());
        assert!(recycle(&[dir.join("sub")]).is_err());
        #[cfg(windows)]
        {
            recycle(&[dir.join("a.bin")]).unwrap();
            assert!(!dir.join("a.bin").exists() && dir.join("notes.txt").exists());
            assert_eq!(local_time(SystemTime::now()).len(), 16);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
