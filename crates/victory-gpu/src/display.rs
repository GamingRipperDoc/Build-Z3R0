//! The display mode (windowed, borderless full screen, exclusive full screen)
//! and VSync, changeable while the title runs (the F1 menu, Alt+Enter).
//! `VICTORY_FULLSCREEN` (empty, `1`, `exclusive`) and `VICTORY_VSYNC` (`1`)
//! are what a run starts with.
//!
//! The window's style is changed on the window's own thread: [`request`] posts
//! it a message of ours, which [`handle_message`] answers from the window
//! procedure. DXGI's full screen is the presenting thread's (host.rs).

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::UI::WindowsAndMessaging as wm;

pub const WINDOWED: u8 = 0;
pub const BORDERLESS: u8 = 1;
pub const EXCLUSIVE: u8 = 2;

/// What the swap chain is (recorded when it is made): only the plain one is
/// taken to exclusive full screen.
pub(crate) const PLAIN_CHAIN: u8 = 0;
pub(crate) const FRAMEGEN_CHAIN: u8 = 1;
pub(crate) const HOOKED_CHAIN: u8 = 2;

pub fn mode_of(value: &str) -> u8 {
    match value {
        "1" => BORDERLESS,
        "exclusive" => EXCLUSIVE,
        _ => WINDOWED,
    }
}

pub(crate) fn value_of(mode: u8) -> &'static str {
    ["", "1", "exclusive"][usize::from(mode.min(EXCLUSIVE))]
}

fn wanted_cell() -> &'static AtomicU8 {
    static WANTED: OnceLock<AtomicU8> = OnceLock::new();
    WANTED.get_or_init(|| AtomicU8::new(mode_of(&std::env::var("VICTORY_FULLSCREEN").unwrap_or_default())))
}

pub fn wanted() -> u8 {
    wanted_cell().load(Relaxed)
}

/// Counts what the presenter has to look at again: a mode asked for, or the
/// window's activation changed. Starts at 1, so the first present looks.
static PENDING: AtomicU32 = AtomicU32::new(1);

pub(crate) fn pending() -> u32 {
    PENDING.load(Relaxed)
}

pub fn activation_changed() {
    PENDING.fetch_add(1, Relaxed);
}

pub(crate) fn want(mode: u8, window: usize) {
    wanted_cell().store(mode, Relaxed);
    PENDING.fetch_add(1, Relaxed);
    tracing::info!(mode, "display mode asked for");
    // Out of DXGI's full screen the window is shaped after the presenter has left it.
    if !FULL.load(Relaxed) {
        request(window);
    }
}

/// DXGI holds the screen (as the presenter last saw).
pub(crate) static FULL: AtomicBool = AtomicBool::new(false);

/// Whether `window` has no title bar: the shape DXGI's full screen is entered from.
pub(crate) fn is_borderless(window: usize) -> bool {
    // SAFETY: a plain query.
    let style = unsafe { wm::GetWindowLongW(window as HWND, wm::GWL_STYLE) } as u32;
    style & wm::WS_CAPTION != wm::WS_CAPTION
}

pub(crate) fn vsync() -> &'static AtomicBool {
    static VSYNC: OnceLock<AtomicBool> = OnceLock::new();
    VSYNC.get_or_init(|| AtomicBool::new(std::env::var_os("VICTORY_VSYNC").is_some_and(|v| v == "1")))
}

/// Why exclusive full screen was last refused, until the menu takes it: the
/// kind of chain (plus 1), [`DXGI_SAID_NO`] or [`NOT_LEFT`]; 0 nothing.
static REFUSED: AtomicU8 = AtomicU8::new(0);
pub(crate) const DXGI_SAID_NO: u8 = 255;
const NOT_LEFT: u8 = 254;

pub(crate) fn refuse(why: u8, window: usize) {
    REFUSED.store(why, Relaxed);
    want(BORDERLESS, window);
}

/// DXGI would not give the screen back: the mode wanted is what the screen
/// still is (the menu and its file follow), and the next one asked for tries again.
pub(crate) fn not_left() {
    wanted_cell().store(EXCLUSIVE, Relaxed);
    REFUSED.store(NOT_LEFT, Relaxed);
}

pub(crate) fn take_refusal() -> Option<&'static str> {
    if REFUSED.load(Relaxed) == 0 {
        return None;
    }
    Some(match REFUSED.swap(0, Relaxed) {
        why if why == FRAMEGEN_CHAIN + 1 => "NO EXCLUSIVE: FRAME GEN OFF (DLSS: -NOFRAMEGENREADY TOO)",
        why if why == HOOKED_CHAIN + 1 => "NO EXCLUSIVE: UNSET VICTORY STREAMLINE PRESENT, RESTART",
        NOT_LEFT => "THE SYSTEM KEPT EXCLUSIVE FULL SCREEN: TRY AGAIN",
        _ => "THE SYSTEM REFUSED EXCLUSIVE FULL SCREEN: BORDERLESS",
    })
}

/// The windows whose procedure is the title's, subclassed by the HLE: only
/// those have mouse capture.
static HOOKED: Mutex<Vec<usize>> = Mutex::new(Vec::new());

pub fn hooked(window: usize) {
    HOOKED.lock().unwrap_or_else(|e| e.into_inner()).push(window);
}

/// The window is being destroyed (its handle may be used again).
pub fn gone(window: usize) {
    HOOKED.lock().unwrap_or_else(|e| e.into_inner()).retain(|w| *w != window);
    PLACES.lock().unwrap_or_else(|e| e.into_inner()).retain(|p| p.0 != window);
}

pub(crate) fn is_hooked(window: usize) -> bool {
    HOOKED.lock().unwrap_or_else(|e| e.into_inner()).contains(&window)
}

fn message() -> u32 {
    static MESSAGE: OnceLock<u32> = OnceLock::new();
    // SAFETY: a NUL-terminated name.
    *MESSAGE.get_or_init(|| unsafe { wm::RegisterWindowMessageW(windows_sys::w!("victory.display")) })
}

/// Asks the window's thread to give the window the mode wanted (never waits).
pub(crate) fn request(window: usize) {
    if window != 0 {
        // SAFETY: a posted message with no pointers.
        unsafe { wm::PostMessageW(window as HWND, message(), 0, 0) };
    }
}

/// In a window procedure: whether `msg` was ours (the window's style is then
/// that of the mode wanted).
pub fn handle_message(window: usize, msg: u32) -> bool {
    if msg != message() {
        return false;
    }
    // DXGI's own while it holds the screen (a mouse capture change asks too).
    if !FULL.load(Relaxed) {
        shape(window, wanted() != WINDOWED);
    }
    true
}

/// Each borderless window's style, extended style and place as it was in a window.
static PLACES: Mutex<Vec<(usize, u32, u32, [i32; 4])>> = Mutex::new(Vec::new());

/// `WIDTHxHEIGHT`, both positive.
pub fn parse_size(value: &str) -> Option<(i32, i32)> {
    let (width, height) = value.trim().split_once(['x', 'X'])?;
    let (width, height) = (width.trim().parse().ok()?, height.trim().parse().ok()?);
    (width > 0 && height > 0).then_some((width, height))
}

/// `VICTORY_FULLSCREEN_RES=WIDTHxHEIGHT`, or the primary screen.
fn screen() -> (i32, i32) {
    let asked = std::env::var("VICTORY_FULLSCREEN_RES").ok().and_then(|v| parse_size(&v));
    // SAFETY: plain queries.
    asked.unwrap_or_else(|| unsafe { (wm::GetSystemMetrics(wm::SM_CXSCREEN), wm::GetSystemMetrics(wm::SM_CYSCREEN)) })
}

/// Makes `window` borderless over the screen, or puts it back as it was. Only
/// on the window's own thread.
pub fn shape(window: usize, borderless: bool) {
    let hwnd = window as HWND;
    // SAFETY: this thread owns the top-level window; room for each answer. The
    // lock is not held over the calls that send messages to this window.
    unsafe {
        let style = wm::GetWindowLongW(hwnd, wm::GWL_STYLE) as u32;
        let ex = wm::GetWindowLongW(hwnd, wm::GWL_EXSTYLE) as u32;
        if borderless {
            {
                let mut places = PLACES.lock().unwrap_or_else(|e| e.into_inner());
                if !places.iter().any(|p| p.0 == window) {
                    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                    wm::GetWindowRect(hwnd, &mut r);
                    places.push((window, style, ex, [r.left, r.top, r.right - r.left, r.bottom - r.top]));
                }
            }
            let (width, height) = screen();
            let edges = wm::WS_EX_CLIENTEDGE | wm::WS_EX_WINDOWEDGE | wm::WS_EX_DLGMODALFRAME | wm::WS_EX_STATICEDGE;
            wm::SetWindowLongW(hwnd, wm::GWL_STYLE, ((style & !wm::WS_OVERLAPPEDWINDOW) | wm::WS_POPUP) as i32);
            wm::SetWindowLongW(hwnd, wm::GWL_EXSTYLE, (ex & !edges) as i32);
            wm::SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, width, height, wm::SWP_FRAMECHANGED | wm::SWP_NOZORDER | wm::SWP_NOACTIVATE);
        } else {
            let saved = {
                let mut places = PLACES.lock().unwrap_or_else(|e| e.into_inner());
                places.iter().position(|p| p.0 == window).map(|i| places.remove(i))
            };
            let Some((_, was, was_ex, [x, y, w, h])) = saved else { return };
            wm::SetWindowLongW(hwnd, wm::GWL_STYLE, (was | (style & wm::WS_VISIBLE)) as i32);
            wm::SetWindowLongW(hwnd, wm::GWL_EXSTYLE, was_ex as i32);
            wm::SetWindowPos(hwnd, wm::HWND_NOTOPMOST, x, y, w, h, wm::SWP_FRAMECHANGED | wm::SWP_NOACTIVATE);
        }
    }
}

/// What the presenter does about DXGI's full screen.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Nothing,
    Enter,
    Leave,
    /// The state changed (DXGI left full screen by itself): the buffers are made again.
    Resize,
    Refuse,
}

/// `full`: DXGI's state now; `was_full`: as last seen; `owed`: a resize that has not succeeded.
pub(crate) fn step(wanted: u8, chain: u8, full: bool, was_full: bool, foreground: bool, owed: bool) -> Step {
    if wanted == EXCLUSIVE && chain != PLAIN_CHAIN {
        return Step::Refuse;
    }
    // Without the focus the screen is given back (ours to do, not DXGI's).
    if full && (wanted != EXCLUSIVE || !foreground) {
        return Step::Leave;
    }
    if owed || full != was_full {
        return Step::Resize;
    }
    // Without the focus it waits: the activation brings the presenter back here.
    if wanted == EXCLUSIVE && !full && foreground { Step::Enter } else { Step::Nothing }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_screen_steps() {
        assert_eq!(step(EXCLUSIVE, PLAIN_CHAIN, false, false, true, false), Step::Enter);
        assert_eq!(step(EXCLUSIVE, PLAIN_CHAIN, false, false, false, false), Step::Nothing, "waits for the focus");
        assert_eq!(step(EXCLUSIVE, FRAMEGEN_CHAIN, false, false, true, false), Step::Refuse);
        assert_eq!(step(EXCLUSIVE, HOOKED_CHAIN, false, false, true, false), Step::Refuse);
        assert_eq!(step(BORDERLESS, PLAIN_CHAIN, true, true, false, false), Step::Leave, "leaving needs no focus");
        assert_eq!(step(EXCLUSIVE, PLAIN_CHAIN, true, true, false, false), Step::Leave, "the focus went");
        assert_eq!(step(EXCLUSIVE, PLAIN_CHAIN, false, true, false, false), Step::Resize, "dropped by DXGI");
        assert_eq!(step(WINDOWED, PLAIN_CHAIN, false, false, true, true), Step::Resize, "a failed resize is tried again");
        assert_eq!(step(WINDOWED, PLAIN_CHAIN, false, false, true, false), Step::Nothing);
    }

    #[test]
    fn values_round_trip() {
        for mode in [WINDOWED, BORDERLESS, EXCLUSIVE] {
            assert_eq!(mode_of(value_of(mode)), mode);
        }
    }
}
