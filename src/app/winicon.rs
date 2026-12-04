//! The window's title bar and taskbar icon on Windows, taken from the icon built into the .exe (build.rs).
//!
//! eframe sets `with_icon` once, and only on whichever window is active, so a window that opens behind another one gets
//! none. Setting it once ourselves is not enough either: the taskbar can ask for it while the program is still busy
//! opening files, give up, and keep a blank button. So it is also stored on the window class, where the taskbar can
//! read it without asking us, and announced again a few times after the window is up.
use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, LoadImageW, SendMessageW, SetClassLongPtrW, GCLP_HICON, GCLP_HICONSM, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_SHARED, SM_CXICON,
    SM_CXSMICON, SM_CYICON, SM_CYSMICON, WM_SETICON,
};

/// The resource number `winresource` gives the icon.
const ICON_ID: usize = 1;
/// Seconds after start-up at which the icon is announced again.
const AGAIN_AT: [u64; 3] = [1, 3, 8];

pub struct WindowIcon {
    hwnd: isize,
    started: Instant,
    announced: usize,
}

impl WindowIcon {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Option<Self> {
        let RawWindowHandle::Win32(window) = cc.window_handle().ok()?.as_raw() else { return None };
        let icon = WindowIcon { hwnd: window.hwnd.get(), started: Instant::now(), announced: 0 };
        icon.apply();
        Some(icon)
    }

    /// Call every frame.
    pub fn update(&mut self, ctx: &egui::Context) {
        let Some(&at) = AGAIN_AT.get(self.announced) else { return };
        match Duration::from_secs(at).checked_sub(self.started.elapsed()) {
            Some(wait) if !wait.is_zero() => ctx.request_repaint_after(wait),
            _ => {
                self.apply();
                self.announced += 1;
                ctx.request_repaint();
            }
        }
    }

    fn apply(&self) {
        let hwnd = self.hwnd as HWND;
        for (kind, class_slot, width, height) in [(ICON_BIG, GCLP_HICON, SM_CXICON, SM_CYICON), (ICON_SMALL, GCLP_HICONSM, SM_CXSMICON, SM_CYSMICON)] {
            // SAFETY: the handle is this program's own live window, and we are on the thread that owns it. The icon comes
            // from this program's own resources; LR_SHARED lets Windows keep and free it.
            unsafe {
                let icon = LoadImageW(GetModuleHandleW(std::ptr::null()), ICON_ID as *const u16, IMAGE_ICON, GetSystemMetrics(width), GetSystemMetrics(height), LR_SHARED);
                if icon.is_null() {
                    continue;
                }
                SetClassLongPtrW(hwnd, class_slot, icon as isize);
                // taking it away first makes the taskbar notice, even when it is the same icon as before
                SendMessageW(hwnd, WM_SETICON, kind as usize, 0);
                SendMessageW(hwnd, WM_SETICON, kind as usize, icon as isize);
            }
        }
    }
}
