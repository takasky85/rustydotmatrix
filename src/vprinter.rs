//! A virtual printer: receive raw printer data over TCP (raw / JetDirect), a Windows named pipe or a hot folder,
//! one print job at a time.
//!
//! Some computers will not print before the printer has answered them: the Macintosh ImageWriter driver asks the
//! printer who it is (`ESC ?`) and waits. Such questions are answered on the same connection (see `Handshake`).
//!
//! A job ends when the sender closes the connection, or when nothing has arrived for `idle` seconds (emulators keep the
//! connection open). A print that pauses in the middle of a bitmap row is given more time.
use crate::emu::detect::{is_probe, unfinished_graphics};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

/// A job bigger than this is cut and sent on as several (protects memory).
pub const MAX_JOB_BYTES: usize = 64 * 1024 * 1024;
pub const DEFAULT_PORT: u16 = 9100;
pub const DEFAULT_PIPE: &str = r"\\.\pipe\RetroImpact";
/// What a 10-inch ImageWriter II with a colour ribbon calls itself.
pub const DEFAULT_ID: &str = "IW10C";
const XON: u8 = 0x11;
const POLL: Duration = Duration::from_millis(200);
/// Silence after which even a half-received bitmap row is given up on.
const HARD_IDLE: f64 = 30.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub tcp: bool,
    pub port: u16,
    /// Accept jobs from other computers (otherwise only this one).
    pub everyone: bool,
    pub pipe_on: bool,
    pub pipe: String,
    pub watch_on: bool,
    pub watch: String,
    /// Seconds of silence that end a job.
    pub idle: f64,
    /// Keep a copy of every received job in `folder`.
    pub keep: bool,
    pub folder: String,
    pub autostart: bool,
    /// Answer the ImageWriter "who are you?" question (ESC ?) with `iw_id`.
    pub iw_reply: bool,
    pub iw_id: String,
    /// Say "ready" (XON) as soon as a sender connects.
    pub xon: bool,
}

fn home_sub(name: &str) -> String {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_default();
    home.join(name).display().to_string()
}

impl Default for Config {
    fn default() -> Self {
        Config {
            tcp: true,
            port: DEFAULT_PORT,
            everyone: false,
            pipe_on: false,
            pipe: DEFAULT_PIPE.into(),
            watch_on: false,
            watch: home_sub("RetroImpact Hot Folder"),
            idle: 3.0,
            keep: true,
            folder: home_sub("RetroImpact Jobs"),
            autostart: false,
            iw_reply: true,
            iw_id: DEFAULT_ID.into(),
            xon: false,
        }
    }
}

#[derive(Debug)]
pub struct Job {
    pub data: Vec<u8>,
    pub name: String,
    /// The file the data lives in: a hot-folder file, or the copy kept in the jobs folder.
    pub path: Option<PathBuf>,
    /// Why no copy could be kept, if that failed.
    pub save_error: Option<String>,
}

type OnJob = Box<dyn Fn(Job) + Send + Sync>;

struct Shared {
    cfg: Config,
    on_job: OnJob,
    stop: AtomicBool,
    jobs: AtomicUsize,
    bytes: AtomicUsize,
    watch_taken: AtomicUsize,
    answered: AtomicUsize,
    pipe_state: Mutex<String>,
    watch_settle: Duration,
    workers: Mutex<Vec<JoinHandle<()>>>,
}

impl Shared {
    fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn spawn(self: &Arc<Self>, f: impl FnOnce(Arc<Shared>) + Send + 'static) {
        let me = self.clone();
        let h = std::thread::spawn(move || f(me));
        let mut w = self.workers.lock().unwrap();
        w.retain(|h| !h.is_finished());
        w.push(h);
    }

    /// `file`: (name, path) for a hot-folder job.
    fn emit(&self, data: Vec<u8>, source: &str, file: Option<(String, PathBuf)>) {
        if file.is_none() && (is_probe(&data) || only_questions(&data)) {
            return; // a program testing the port (55 AA 00 ...) or asking who we are, not a print job
        }
        let number = self.jobs.fetch_add(1, Ordering::Relaxed) + 1;
        let t = local_time();
        let (mut path, name) = match file {
            Some((n, p)) => (Some(p), n),
            None => (None, format!("Print job {number} ({:02}:{:02}:{:02}, {source})", t[3], t[4], t[5])),
        };
        let mut save_error = None;
        if path.is_none() && self.cfg.keep && !self.cfg.folder.trim().is_empty() {
            let dir = PathBuf::from(self.cfg.folder.trim());
            let stem = format!("job_{:04}{:02}{:02}_{:02}{:02}{:02}_{number}", t[0], t[1], t[2], t[3], t[4], t[5]);
            match save_new(&dir, &stem, &data) {
                Ok(p) => path = Some(p),
                Err(e) => save_error = Some(format!("could not keep a copy in {}: {e}", dir.display())),
            }
        }
        (self.on_job)(Job { data, name, path, save_error });
    }
}

/// Write `data` to `dir/stem.prn`, never overwriting an earlier job.
fn save_new(dir: &Path, stem: &str, data: &[u8]) -> std::io::Result<PathBuf> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    for k in 0..1000 {
        let p = dir.join(if k == 0 { format!("{stem}.prn") } else { format!("{stem}_{k}.prn") });
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(mut f) => {
                f.write_all(data)?;
                return Ok(p);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("too many files with the same name"))
}

/// [year, month, day, hour, minute, second]
#[cfg(windows)]
fn local_time() -> [u32; 6] {
    let t = unsafe {
        let mut t = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
        t
    };
    [t.wYear as u32, t.wMonth as u32, t.wDay as u32, t.wHour as u32, t.wMinute as u32, t.wSecond as u32]
}

/// UTC where there is no local-time call at hand.
#[cfg(not(windows))]
fn local_time() -> [u32; 6] {
    let s = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    // days -> civil date (proleptic Gregorian)
    let z = (s / 86400) as i64 + 719468;
    let era = z / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    [y as u32, m as u32, d as u32, (s / 3600 % 24) as u32, (s / 60 % 60) as u32, (s % 60) as u32]
}

/// A stream that is nothing but "who are you?" questions has nothing to print.
fn only_questions(data: &[u8]) -> bool {
    !data.is_empty() && data.chunks(2).all(|c| c == [0x1b, b'?'])
}

#[derive(Clone, Copy, Debug, Default)]
enum Scan {
    #[default]
    Text,
    Escape,
    /// Reading the decimal length of a graphics command; each count of it stands for `each` bytes, plus `extra`.
    Length { digits: u8, value: usize, each: usize, extra: usize },
    /// Inside picture data, where any byte pair may turn up by chance.
    Skip(usize),
}

/// Watches the incoming stream, across chunk borders, for questions the sender waits to have answered.
#[derive(Debug, Default)]
pub struct Handshake {
    state: Scan,
}

impl Handshake {
    /// How many times the printer was asked to identify itself (ImageWriter `ESC ?`) in this chunk.
    pub fn questions(&mut self, chunk: &[u8]) -> usize {
        let mut asked = 0;
        let mut i = 0;
        while i < chunk.len() {
            let b = chunk[i];
            i += 1;
            self.state = match self.state {
                Scan::Skip(n) => {
                    let take = n.min(chunk.len() - i + 1);
                    i += take - 1;
                    if take == n { Scan::Text } else { Scan::Skip(n - take) }
                }
                Scan::Text if b == 0x1b => Scan::Escape,
                Scan::Text => Scan::Text,
                Scan::Escape => match b {
                    // on an Epson, ESC ? is followed by K, L, Y or Z and is not a question
                    b'?' => {
                        if !matches!(chunk.get(i), Some(b'K' | b'L' | b'Y' | b'Z')) {
                            asked += 1;
                        }
                        Scan::Text
                    }
                    b'G' | b'S' => Scan::Length { digits: 4, value: 0, each: 1, extra: 0 },
                    b'g' => Scan::Length { digits: 3, value: 0, each: 8, extra: 0 },
                    b'V' => Scan::Length { digits: 4, value: 0, each: 0, extra: 1 },
                    b'R' => Scan::Length { digits: 3, value: 0, each: 0, extra: 1 },
                    0x1b => Scan::Escape,
                    _ => Scan::Text,
                },
                Scan::Length { digits, value, each, extra } if b.is_ascii_digit() => {
                    let value = value * 10 + (b - b'0') as usize;
                    if digits > 1 {
                        Scan::Length { digits: digits - 1, value, each, extra }
                    } else {
                        match value * each + extra {
                            0 => Scan::Text,
                            n => Scan::Skip(n),
                        }
                    }
                }
                // not a length after all (an Epson command that happens to share the letter)
                Scan::Length { .. } => if b == 0x1b { Scan::Escape } else { Scan::Text },
            };
        }
        asked
    }
}

/// Gathers the chunks of one connection and decides when a job is complete.
struct Collector {
    shared: Arc<Shared>,
    source: String,
    buf: Vec<u8>,
    last: Instant,
    mid_row: Option<(usize, bool)>,
    handshake: Handshake,
}

impl Collector {
    fn new(shared: Arc<Shared>, source: String) -> Self {
        Collector { shared, source, buf: Vec::new(), last: Instant::now(), mid_row: None, handshake: Handshake::default() }
    }

    /// What to send as soon as a sender connects.
    fn greeting(&self) -> &'static [u8] {
        if self.shared.cfg.xon { &[XON] } else { &[] }
    }

    /// Take in what arrived; the answer, if any, goes straight back to the sender.
    fn add(&mut self, chunk: &[u8]) -> Vec<u8> {
        let asked = self.handshake.questions(chunk);
        self.shared.bytes.fetch_add(chunk.len(), Ordering::Relaxed);
        self.buf.extend_from_slice(chunk);
        self.last = Instant::now();
        if self.buf.len() >= MAX_JOB_BYTES {
            self.flush();
        }
        if asked == 0 || !self.shared.cfg.iw_reply {
            return Vec::new();
        }
        self.shared.answered.fetch_add(asked, Ordering::Relaxed);
        // one answer, however often the same chunk asked: the Mac reads a single identity
        self.shared.cfg.iw_id.trim().bytes().take(64).collect()
    }

    fn idle_check(&mut self) {
        if self.buf.is_empty() {
            return;
        }
        let idle = self.shared.cfg.idle.max(0.2);
        let quiet = self.last.elapsed().as_secs_f64();
        if quiet < idle {
            return;
        }
        if quiet < (idle * 8.0).max(HARD_IDLE) {
            // scan again only when something new has arrived
            if self.mid_row.map(|m| m.0) != Some(self.buf.len()) {
                self.mid_row = Some((self.buf.len(), unfinished_graphics(&self.buf)));
            }
            if self.mid_row.is_some_and(|m| m.1) {
                return;
            }
        }
        self.flush();
    }

    fn flush(&mut self) {
        if !self.buf.is_empty() {
            let data = std::mem::take(&mut self.buf);
            self.mid_row = None;
            self.shared.emit(data, &self.source, None);
        }
    }
}

pub struct VirtualPrinter {
    shared: Arc<Shared>,
    /// A description of each listener that is running.
    pub listening: Vec<String>,
    pub bound_port: Option<u16>,
}

impl VirtualPrinter {
    /// Open the listeners. `on_job` runs on a listener thread.
    pub fn start(cfg: Config, on_job: impl Fn(Job) + Send + Sync + 'static) -> Result<Self, String> {
        Self::start_with_settle(cfg, Duration::from_millis(1500), on_job)
    }

    /// `watch_settle`: how long a watched file must stay unchanged before it is read.
    pub fn start_with_settle(cfg: Config, watch_settle: Duration, on_job: impl Fn(Job) + Send + Sync + 'static) -> Result<Self, String> {
        let shared = Arc::new(Shared {
            cfg: cfg.clone(),
            on_job: Box::new(on_job),
            stop: AtomicBool::new(false),
            jobs: AtomicUsize::new(0),
            bytes: AtomicUsize::new(0),
            watch_taken: AtomicUsize::new(0),
            answered: AtomicUsize::new(0),
            pipe_state: Mutex::new(String::new()),
            watch_settle,
            workers: Mutex::new(Vec::new()),
        });
        // dropping `vp` on an error stops whatever was already started
        let mut vp = VirtualPrinter { shared: shared.clone(), listening: Vec::new(), bound_port: None };
        if cfg.tcp {
            let host = if cfg.everyone { "0.0.0.0" } else { "127.0.0.1" };
            let srv = TcpListener::bind((host, cfg.port)).map_err(|e| format!("TCP port {}: {e}", cfg.port))?;
            srv.set_nonblocking(true).map_err(|e| e.to_string())?;
            let port = srv.local_addr().map_err(|e| e.to_string())?.port();
            vp.bound_port = Some(port);
            vp.listening.push(format!("TCP {host}:{port}"));
            shared.spawn(move |s| tcp_accept(s, srv));
        }
        if cfg.pipe_on && !cfg.pipe.trim().is_empty() {
            let name = pipe_path(&cfg.pipe);
            start_pipe(&shared, &name)?;
            vp.listening.push(format!("pipe {name}"));
        }
        if cfg.watch_on && !cfg.watch.trim().is_empty() {
            let dir = PathBuf::from(cfg.watch.trim().trim_matches('"'));
            std::fs::create_dir_all(&dir).map_err(|e| format!("folder {}: {e}", dir.display()))?;
            vp.listening.push(format!("folder {}", dir.display()));
            // files that are already there are not new
            let existing = scan(&dir);
            shared.spawn(move |s| watch_loop(s, dir, existing));
        }
        if vp.listening.is_empty() {
            return Err("nothing to listen on: choose a TCP port, a named pipe and/or a folder to watch".into());
        }
        Ok(vp)
    }

    pub fn status(&self) -> String {
        let s = &self.shared;
        let mut out = format!("Listening: {}\n{} job(s), {} bytes received so far", self.listening.join(", "), s.jobs.load(Ordering::Relaxed), crate::emu::emulate::thousands(s.bytes.load(Ordering::Relaxed)));
        let pipe = s.pipe_state.lock().unwrap().clone();
        if !pipe.is_empty() {
            out.push_str(&format!("\nPipe: {pipe}"));
        }
        let answered = s.answered.load(Ordering::Relaxed);
        if answered > 0 {
            out.push_str(&format!("\nAnswered {answered} \"who are you?\" question(s)"));
        }
        if s.cfg.watch_on {
            out.push_str(&format!("\nHot folder: {} file(s) picked up", s.watch_taken.load(Ordering::Relaxed)));
        }
        out
    }

    pub fn stop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        loop {
            // a worker may still have been adding one while we took the list
            let taken: Vec<_> = std::mem::take(&mut *self.shared.workers.lock().unwrap());
            if taken.is_empty() {
                break;
            }
            for h in taken {
                let _ = h.join();
            }
        }
    }
}

impl Drop for VirtualPrinter {
    fn drop(&mut self) {
        self.stop();
    }
}

// ---------------------------------------------------------------------------------------------------- TCP

fn tcp_accept(shared: Arc<Shared>, srv: TcpListener) {
    while !shared.stopping() {
        match srv.accept() {
            Ok((conn, addr)) => shared.spawn(move |s| tcp_conn(s, conn, addr.to_string())),
            Err(_) => std::thread::sleep(POLL / 4),
        }
    }
}

fn tcp_conn(shared: Arc<Shared>, mut conn: TcpStream, source: String) {
    if conn.set_nonblocking(false).is_err() || conn.set_read_timeout(Some(POLL)).is_err() {
        return;
    }
    let mut col = Collector::new(shared.clone(), source);
    let mut chunk = vec![0u8; 65536];
    // a sender that never reads must not be able to stall us, so answers have a time limit and may be lost
    let _ = conn.set_write_timeout(Some(POLL * 5));
    let _ = conn.set_nodelay(true);
    let _ = conn.write_all(col.greeting());
    while !shared.stopping() {
        match conn.read(&mut chunk) {
            Ok(0) => break, // the sender closed the connection: that is the end of the job
            Ok(n) => {
                let answer = col.add(&chunk[..n]);
                if !answer.is_empty() {
                    let _ = conn.write_all(&answer);
                }
            }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => col.idle_check(),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    col.flush();
}

// ---------------------------------------------------------------------------------------------------- hot folder

const IGNORED_EXT: [&str; 9] = ["pdf", "tif", "tiff", "png", "jpg", "jpeg", "tmp", "part", "crdownload"];

type Signature = (u64, Option<SystemTime>);

/// name -> (size, modification time) of the plain files that could be print data.
fn scan(dir: &Path) -> HashMap<String, Signature> {
    let mut out = HashMap::new();
    let Ok(entries) = std::fs::read_dir(dir) else { return out };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let ext = Path::new(&name).extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
        if name.starts_with('.') || IGNORED_EXT.contains(&ext.as_str()) {
            continue;
        }
        if let Ok(m) = e.metadata() {
            if m.is_file() {
                out.insert(name, (m.len(), m.modified().ok()));
            }
        }
    }
    out
}

/// A file is taken once its size and time have stopped changing, so one that is still being written is not read
/// half-way. A file that changes again later is taken again.
fn watch_loop(shared: Arc<Shared>, dir: PathBuf, mut taken: HashMap<String, Signature>) {
    let mut pending: HashMap<String, (Signature, Instant)> = HashMap::new();
    while !shared.stopping() {
        let current = scan(&dir);
        for (name, sig) in &current {
            if taken.get(name) == Some(sig) {
                continue;
            }
            match pending.get(name) {
                Some((s, since)) if s == sig => {
                    if since.elapsed() >= shared.watch_settle && sig.0 > 0 {
                        let path = dir.join(name);
                        let mut data = Vec::new();
                        let read = std::fs::File::open(&path).and_then(|f| f.take(MAX_JOB_BYTES as u64).read_to_end(&mut data));
                        if read.is_ok() {
                            taken.insert(name.clone(), *sig);
                            pending.remove(name);
                            shared.watch_taken.fetch_add(1, Ordering::Relaxed);
                            shared.bytes.fetch_add(data.len(), Ordering::Relaxed);
                            shared.emit(data, "folder", Some((name.clone(), path)));
                        }
                    }
                }
                _ => {
                    pending.insert(name.clone(), (*sig, Instant::now()));
                }
            }
        }
        pending.retain(|n, _| current.contains_key(n));
        std::thread::sleep(POLL);
    }
}

// ---------------------------------------------------------------------------------------------------- named pipe

/// 86Box accepts a bare name for its pipe; so do we.
pub fn pipe_path(name: &str) -> String {
    let name = name.trim();
    if name.starts_with(r"\\") {
        name.to_string()
    } else {
        format!(r"\\.\pipe\{name}")
    }
}

#[cfg(not(windows))]
fn start_pipe(_shared: &Arc<Shared>, _name: &str) -> Result<(), String> {
    Err("named pipes are only supported on Windows; use the TCP port or the hot folder".into())
}

#[cfg(windows)]
use win::start_pipe;

/// 86Box (and others) either create the pipe themselves or connect to one that exists. To work with both we first try
/// to create it; if it is already there we connect to it instead.
#[cfg(windows)]
mod win {
    use super::{Collector, Shared, POLL};
    use std::sync::Arc;
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::Storage::FileSystem::*;
    use windows_sys::Win32::System::Pipes::*;

    struct Handle(HANDLE);
    // the handle is owned and used by one thread at a time
    unsafe impl Send for Handle {}
    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn create(name: &str) -> Result<Handle, u32> {
        // DUPLEX: 86Box opens the pipe for reading and writing. NOWAIT: waiting for a client never blocks stop().
        let h = unsafe { CreateNamedPipeW(wide(name).as_ptr(), PIPE_ACCESS_DUPLEX, PIPE_TYPE_BYTE | PIPE_NOWAIT, 1, 65536, 65536, 0, std::ptr::null()) };
        if h == INVALID_HANDLE_VALUE {
            Err(unsafe { GetLastError() })
        } else {
            Ok(Handle(h))
        }
    }

    fn open_client(name: &str) -> Option<Handle> {
        // writing is needed to answer the sender; a pipe that only lets us read is still worth reading
        [GENERIC_READ | GENERIC_WRITE, GENERIC_READ].into_iter().find_map(|access| {
            let h = unsafe { CreateFileW(wide(name).as_ptr(), access, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut()) };
            (h != INVALID_HANDLE_VALUE).then_some(Handle(h))
        })
    }

    /// Send an answer back. If the other end does not take it, it is lost rather than waited for.
    fn reply(h: &Handle, data: &[u8]) {
        if !data.is_empty() {
            let mut sent = 0u32;
            unsafe { WriteFile(h.0, data.as_ptr(), data.len() as u32, &mut sent, std::ptr::null_mut()) };
        }
    }

    fn set_state(shared: &Shared, text: &str) {
        *shared.pipe_state.lock().unwrap() = text.to_string();
    }

    /// Copy data from a connected pipe until the other end goes away; that ends the job.
    fn drain(shared: &Arc<Shared>, h: &Handle) {
        set_state(shared, "connected");
        let mut col = Collector::new(shared.clone(), "pipe".into());
        let mut buf = vec![0u8; 65536];
        reply(h, col.greeting());
        while !shared.stopping() {
            let mut avail = 0u32;
            if unsafe { PeekNamedPipe(h.0, std::ptr::null_mut(), 0, std::ptr::null_mut(), &mut avail, std::ptr::null_mut()) } == 0 {
                break;
            }
            if avail > 0 {
                let mut got = 0u32;
                let want = avail.min(buf.len() as u32);
                if unsafe { ReadFile(h.0, buf.as_mut_ptr(), want, &mut got, std::ptr::null_mut()) } != 0 && got > 0 {
                    reply(h, &col.add(&buf[..got as usize]));
                }
            } else {
                std::thread::sleep(POLL / 4);
                col.idle_check();
            }
        }
        col.flush();
    }

    fn serve(shared: Arc<Shared>, h: Handle) {
        const WAITING: &str = "pipe created, waiting for the emulator to connect";
        set_state(&shared, WAITING);
        while !shared.stopping() {
            let ok = unsafe { ConnectNamedPipe(h.0, std::ptr::null_mut()) } != 0;
            let err = if ok { 0 } else { unsafe { GetLastError() } };
            if ok || err == ERROR_PIPE_CONNECTED {
                drain(&shared, &h);
                unsafe { DisconnectNamedPipe(h.0) };
                set_state(&shared, WAITING);
            } else {
                if err == ERROR_NO_DATA {
                    // a client came and went between our checks: take what it left, then get ready for the next one
                    drain(&shared, &h);
                    unsafe { DisconnectNamedPipe(h.0) };
                    set_state(&shared, WAITING);
                }
                std::thread::sleep(POLL / 4);
            }
        }
    }

    fn client(shared: Arc<Shared>, name: String) {
        set_state(&shared, "pipe already exists, connecting to it");
        while !shared.stopping() {
            match open_client(&name) {
                Some(h) => {
                    drain(&shared, &h);
                    drop(h);
                    set_state(&shared, "pipe closed by the other end, reconnecting");
                }
                None => std::thread::sleep(POLL * 2),
            }
        }
    }

    pub(super) fn start_pipe(shared: &Arc<Shared>, name: &str) -> Result<(), String> {
        match create(name) {
            Ok(h) => shared.spawn(move |s| serve(s, h)),
            Err(e) if matches!(e, ERROR_ACCESS_DENIED | ERROR_PIPE_BUSY | ERROR_ALREADY_EXISTS) => {
                let name = name.to_string();
                shared.spawn(move |s| client(s, name));
            }
            Err(e) => return Err(format!("could not create the pipe {name}: Windows error {e}")),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::mpsc;

    fn quiet() -> Config {
        Config { tcp: false, pipe_on: false, watch_on: false, keep: false, idle: 0.4, ..Default::default() }
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ri-vp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn start(cfg: Config) -> (VirtualPrinter, mpsc::Receiver<Job>) {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let vp = VirtualPrinter::start_with_settle(cfg, Duration::from_millis(300), move |j| {
            let _ = tx.lock().unwrap().send(j);
        })
        .unwrap();
        (vp, rx)
    }

    const WAIT: Duration = Duration::from_secs(10);

    #[test]
    fn tcp_job_ends_on_close_and_is_kept() {
        let dir = temp("tcp");
        let (vp, rx) = start(Config { tcp: true, port: 0, keep: true, folder: dir.display().to_string(), ..quiet() });
        let mut c = TcpStream::connect(("127.0.0.1", vp.bound_port.unwrap())).unwrap();
        c.write_all(b"HELLO PRINTER\r\n").unwrap();
        drop(c);
        let job = rx.recv_timeout(WAIT).unwrap();
        assert_eq!(job.data, b"HELLO PRINTER\r\n");
        assert_eq!(std::fs::read(job.path.unwrap()).unwrap(), job.data);
        drop(vp);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tcp_job_ends_on_silence_and_probes_are_ignored() {
        let (vp, rx) = start(Config { tcp: true, port: 0, ..quiet() });
        let addr = ("127.0.0.1", vp.bound_port.unwrap());
        TcpStream::connect(addr).unwrap().write_all(&[0x55, 0xAA, 0x00]).unwrap();
        let mut c = TcpStream::connect(addr).unwrap();
        c.write_all(b"FIRST JOB\r\n").unwrap();
        assert_eq!(rx.recv_timeout(WAIT).unwrap().data, b"FIRST JOB\r\n");
        c.write_all(b"SECOND JOB\r\n").unwrap();
        assert_eq!(rx.recv_timeout(WAIT).unwrap().data, b"SECOND JOB\r\n");
    }

    #[test]
    fn questions_are_found_across_chunks_but_not_inside_pictures() {
        let mut h = Handshake::default();
        assert_eq!(h.questions(b"\x1b?"), 1);
        assert_eq!(h.questions(b"text\x1b"), 0);
        assert_eq!(h.questions(b"?"), 1);
        // four data bytes that look like a question, split over two chunks
        assert_eq!(h.questions(b"\x1bG0004\x1b?"), 0);
        assert_eq!(h.questions(b"\x1b?\x1b?"), 1);
        // a repeated byte takes one data byte; ESC g counts groups of eight
        assert_eq!(h.questions(b"\x1bV0009\x1b\x1b?"), 1);
        assert_eq!(h.questions(b"\x1bg001\x1b?\x1b?\x1b?\x1b?\x1b?"), 1);
        // Epson's ESC ? K n re-assigns a graphics mode
        assert_eq!(h.questions(b"\x1b?K\x04"), 0);
    }

    #[test]
    fn tcp_sender_gets_the_identity_and_a_bare_question_is_not_a_job() {
        let (vp, rx) = start(Config { tcp: true, port: 0, xon: true, ..quiet() });
        let mut c = TcpStream::connect(("127.0.0.1", vp.bound_port.unwrap())).unwrap();
        c.set_read_timeout(Some(WAIT)).unwrap();
        let mut got = [0u8; 1];
        c.read_exact(&mut got).unwrap();
        assert_eq!(got, [XON]);
        c.write_all(b"\x1b?").unwrap();
        let mut got = [0u8; 5];
        c.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"IW10C");
        assert!(rx.recv_timeout(Duration::from_millis(900)).is_err());
        c.write_all(b"NOW PRINT\r\n").unwrap();
        assert_eq!(rx.recv_timeout(WAIT).unwrap().data, b"NOW PRINT\r\n");
        assert!(vp.status().contains("Answered 1"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_pipe_sender_gets_the_identity() {
        let name = format!(r"\\.\pipe\RetroImpactAsk{}", std::process::id());
        let (_vp, rx) = start(Config { pipe_on: true, pipe: name.clone(), ..quiet() });
        let mut f = std::fs::OpenOptions::new().read(true).write(true).open(&name).unwrap();
        f.write_all(b"\x1b?").unwrap();
        let mut got = [0u8; 5];
        f.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"IW10C");
        f.write_all(b"PAGE\r\n").unwrap();
        drop(f);
        assert_eq!(rx.recv_timeout(WAIT).unwrap().data, b"\x1b?PAGE\r\n");
    }

    #[test]
    fn hot_folder_takes_new_files_only() {
        let dir = temp("watch");
        std::fs::write(dir.join("old.prn"), b"OLD").unwrap();
        let (_vp, rx) = start(Config { watch_on: true, watch: dir.display().to_string(), ..quiet() });
        std::fs::write(dir.join("skip.pdf"), b"%PDF").unwrap();
        std::fs::write(dir.join("new.prn"), b"NEW JOB").unwrap();
        let job = rx.recv_timeout(WAIT).unwrap();
        assert_eq!((job.name.as_str(), job.data.as_slice()), ("new.prn", &b"NEW JOB"[..]));
        assert!(rx.recv_timeout(Duration::from_millis(900)).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn nothing_to_listen_on_is_an_error() {
        assert!(VirtualPrinter::start(quiet(), |_| {}).is_err());
    }

    #[test]
    fn pipe_names() {
        assert_eq!(pipe_path("RetroImpact"), DEFAULT_PIPE);
        assert_eq!(pipe_path(DEFAULT_PIPE), DEFAULT_PIPE);
    }

    /// We create the pipe, a client (as 86Box would) writes to it.
    #[cfg(windows)]
    #[test]
    fn windows_pipe_receives_a_job() {
        let name = format!(r"\\.\pipe\RetroImpactTest{}", std::process::id());
        let (_vp, rx) = start(Config { pipe_on: true, pipe: name.clone(), ..quiet() });
        let mut f = std::fs::OpenOptions::new().read(true).write(true).open(&name).unwrap();
        f.write_all(b"THROUGH THE PIPE\r\n").unwrap();
        assert_eq!(rx.recv_timeout(WAIT).unwrap().data, b"THROUGH THE PIPE\r\n");
        drop(f);
        // and a second client can connect afterwards
        std::thread::sleep(Duration::from_millis(300));
        let mut f = std::fs::OpenOptions::new().read(true).write(true).open(&name).unwrap();
        f.write_all(b"AGAIN\r\n").unwrap();
        drop(f);
        assert_eq!(rx.recv_timeout(WAIT).unwrap().data, b"AGAIN\r\n");
    }
}
