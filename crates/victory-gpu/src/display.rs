//! The display mode (windowed, borderless full screen, exclusive full screen)
//! and VSync, changeable while the title runs (the F1 menu, Alt+Enter).
//! `VICTORY_FULLSCREEN` (empty, `1`, `exclusive`) and `VICTORY_VSYNC` (`1`)
//! are what a run starts with.
//!
//! The window's style is changed on the window's own thread: [`request`] posts
//! it a message of ours, which [`handle_message`] answers from the window
//! procedure. DXGI's full screen is the presenting thread's: host.rs keeps a
//! [`FullScreen`] and gives it a [`Screen`] over its swap chain and window.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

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

/// Why exclusive full screen was refused: the kind of chain (plus 1), or these.
const DXGI_SAID_NO: u8 = 255;
const NOT_LEFT: u8 = 254;

/// The display mode's state that the menu, the window threads and the presenter
/// share. The process has one ([`shared`]); tests make their own. Nothing here
/// posts to a window: what asks for a mode is told whether the window is to be shaped.
pub(crate) struct Shared {
    /// Read from the environment at the first look (tests set theirs).
    wanted: OnceLock<AtomicU8>,
    /// Counts what the presenter has to look at again: a mode asked for, or the
    /// window's activation changed. Starts at 1, so the first present looks.
    pending: AtomicU32,
    /// Why exclusive full screen was last refused, until the menu takes it: the
    /// kind of chain (plus 1), [`DXGI_SAID_NO`] or [`NOT_LEFT`]; 0 nothing.
    refused: AtomicU8,
    /// DXGI holds the screen (as the presenter last saw).
    full: AtomicBool,
}

impl Shared {
    const fn new() -> Shared {
        Shared { wanted: OnceLock::new(), pending: AtomicU32::new(1), refused: AtomicU8::new(0), full: AtomicBool::new(false) }
    }

    fn wanted_cell(&self) -> &AtomicU8 {
        self.wanted.get_or_init(|| AtomicU8::new(mode_of(&std::env::var("VICTORY_FULLSCREEN").unwrap_or_default())))
    }

    fn wanted(&self) -> u8 {
        self.wanted_cell().load(Relaxed)
    }

    fn pending(&self) -> u32 {
        self.pending.load(Relaxed)
    }

    fn activation_changed(&self) {
        self.pending.fetch_add(1, Relaxed);
    }

    fn full(&self) -> bool {
        self.full.load(Relaxed)
    }

    fn set_full(&self, full: bool) {
        self.full.store(full, Relaxed);
    }

    /// True: the window is to be shaped now (out of DXGI's full screen the window is
    /// shaped after the presenter has left it).
    #[must_use]
    fn want(&self, mode: u8) -> bool {
        self.wanted_cell().store(mode, Relaxed);
        self.pending.fetch_add(1, Relaxed);
        tracing::info!(mode, "display mode asked for");
        !self.full()
    }

    /// Borderless in place of exclusive, and why (said once in the menu). As [`Self::want`].
    #[must_use]
    fn refuse(&self, why: u8) -> bool {
        self.refused.store(why, Relaxed);
        self.want(BORDERLESS)
    }

    /// DXGI would not give the screen back: the mode wanted is what the screen
    /// still is (the menu and its file follow), and the next one asked for tries again.
    fn not_left(&self) {
        self.wanted_cell().store(EXCLUSIVE, Relaxed);
        self.refused.store(NOT_LEFT, Relaxed);
    }

    fn take_refusal(&self) -> Option<&'static str> {
        if self.refused.load(Relaxed) == 0 {
            return None;
        }
        Some(match self.refused.swap(0, Relaxed) {
            why if why == FRAMEGEN_CHAIN + 1 => "NO EXCLUSIVE: FRAME GEN OFF (DLSS: -NOFRAMEGENREADY TOO)",
            why if why == HOOKED_CHAIN + 1 => "NO EXCLUSIVE: UNSET VICTORY STREAMLINE PRESENT, RESTART",
            NOT_LEFT => "THE SYSTEM KEPT EXCLUSIVE FULL SCREEN: TRY AGAIN",
            _ => "THE SYSTEM REFUSED EXCLUSIVE FULL SCREEN: BORDERLESS",
        })
    }
}

/// The process's display mode state.
pub(crate) fn shared() -> &'static Shared {
    static SHARED: Shared = Shared::new();
    &SHARED
}

pub fn wanted() -> u8 {
    shared().wanted()
}

pub fn activation_changed() {
    shared().activation_changed();
}

pub(crate) fn want(mode: u8, window: usize) {
    if shared().want(mode) {
        request(window);
    }
}

pub(crate) fn take_refusal() -> Option<&'static str> {
    shared().take_refusal()
}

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

/// The Present's sync interval: VSync, unless frame generation is in force.
pub(crate) fn interval(vsync: bool, generating: bool) -> u32 {
    u32::from(vsync && !generating)
}

/// A frame-generation backend's configuration in force after a call that asked for `asked`:
/// what was asked if the call took (`took`), else what was in force `before` (a disable that
/// failed leaves generation on).
pub(crate) fn applied(before: bool, asked: bool, took: bool) -> bool {
    if took { asked } else { before }
}

/// What a user close of our own window (made when the title shows none) does: set by the HLE.
static CLOSE: Mutex<Option<fn()>> = Mutex::new(None);

/// The HLE's way of ending the title, for a user close of our own window (as for the title's).
pub fn on_close(end: fn()) {
    *CLOSE.lock().unwrap_or_else(|e| e.into_inner()) = Some(end);
}

/// A user closed the window presented to: whether the title is ended for it (false: nobody said how).
pub(crate) fn closed() -> bool {
    let end = *CLOSE.lock().unwrap_or_else(|e| e.into_inner());
    end.map(|end| end()).is_some()
}

/// Whether a window message is a user's close (the close button, Alt+F4, the window or taskbar
/// menu, or a WM_CLOSE sent): never the destroy notifications.
pub(crate) fn user_close(message: u32, wparam: usize) -> bool {
    message == wm::WM_CLOSE || (message == wm::WM_SYSCOMMAND && wparam & 0xFFF0 == wm::SC_CLOSE as usize)
}

/// The windows whose procedure is the title's, subclassed by the HLE: only
/// those have mouse capture, and only those (and our own) answer our message.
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
    let shared = shared();
    if !shared.full() {
        shape(window, shared.wanted() != WINDOWED);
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

/// Where a borderless window goes: over `monitor` (left, top, right, bottom), at its
/// origin, `asked` (`VICTORY_FULLSCREEN_RES`) in place of its size. Left, top, width, height.
fn cover(monitor: [i32; 4], asked: Option<(i32, i32)>) -> [i32; 4] {
    let [left, top, right, bottom] = monitor;
    let (width, height) = asked.unwrap_or((right - left, bottom - top));
    [left, top, width, height]
}

/// The monitor `window` is on (the nearest), or the primary screen if that cannot be read.
/// shortcut: a `VICTORY_FULLSCREEN_RES` larger than the monitor can lie mostly on the next one, which
/// is then the one the window is on. The place kept for the window could say which, if anybody asks for that.
fn monitor_of(window: usize) -> [i32; 4] {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: plain queries; room for the answer.
    unsafe {
        let monitor = MonitorFromWindow(windows::Win32::Foundation::HWND(window as *mut _), MONITOR_DEFAULTTONEAREST);
        if !monitor.is_invalid() && GetMonitorInfoW(monitor, &mut info).as_bool() {
            let r = info.rcMonitor;
            return [r.left, r.top, r.right, r.bottom];
        }
        [0, 0, wm::GetSystemMetrics(wm::SM_CXSCREEN), wm::GetSystemMetrics(wm::SM_CYSCREEN)]
    }
}

/// Makes `window` borderless over the monitor it is on, or puts it back as it
/// was. Only on the window's own thread.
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
            let asked = std::env::var("VICTORY_FULLSCREEN_RES").ok().and_then(|v| parse_size(&v));
            let [x, y, width, height] = cover(monitor_of(window), asked);
            let edges = wm::WS_EX_CLIENTEDGE | wm::WS_EX_WINDOWEDGE | wm::WS_EX_DLGMODALFRAME | wm::WS_EX_STATICEDGE;
            wm::SetWindowLongW(hwnd, wm::GWL_STYLE, ((style & !wm::WS_OVERLAPPEDWINDOW) | wm::WS_POPUP) as i32);
            wm::SetWindowLongW(hwnd, wm::GWL_EXSTYLE, (ex & !edges) as i32);
            wm::SetWindowPos(hwnd, std::ptr::null_mut(), x, y, width, height, wm::SWP_FRAMECHANGED | wm::SWP_NOZORDER | wm::SWP_NOACTIVATE);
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

/// What [`FullScreen`] asks of the swap chain and its window (host.rs: DXGI's; tests: a stand-in).
pub(crate) trait Screen {
    /// DXGI's full-screen state now; `None` when it could not be read.
    fn full(&mut self) -> Option<bool>;
    /// Our window has the focus.
    fn foreground(&mut self) -> bool;
    /// Our window has no title bar.
    fn borderless(&mut self) -> bool;
    /// Nothing sent ahead holds a back buffer after this (it may wait for the card).
    fn release(&mut self);
    /// The buffers made again at the size and format they have, as the flip model wants after a
    /// full-screen change: whether that worked. No back buffer may be held.
    fn resize(&mut self) -> bool;
    /// The buffers stay as they are (frame generation is told so).
    fn kept(&mut self);
    /// DXGI's full screen entered or left on a thread of its own (DXGI waits for the window's
    /// thread, which at times waits for the presenting one; seen: the title froze and then ended
    /// itself); its answer comes on the receiver (true: done). `None`: no thread was made.
    fn switch(&mut self, enter: bool) -> Option<Receiver<bool>>;
    /// The window asked to take the style of the mode wanted.
    fn request(&mut self);
}

/// Presents in a row on which the window was asked for its borderless shape before exclusive full
/// screen; then that is given up (the window does not answer our message).
const SHAPE_TRIES: u32 = 600;

/// The presenter's side of DXGI's full screen: what it last saw and what is under way.
pub(crate) struct FullScreen {
    /// What the swap chain is ([`PLAIN_CHAIN`] ...).
    chain: u8,
    /// A switch under way (entering or not) and its answer to come.
    switching: Option<(bool, Receiver<bool>)>,
    /// The pending count last looked at.
    seen: u32,
    /// DXGI's full screen as last seen.
    was_full: bool,
    /// A leave DXGI refused: not tried again until something is asked anew.
    leave_failed: bool,
    resize_owed: bool,
    /// Presents in a row the window was asked for its borderless shape.
    shape_asked: u32,
}

impl FullScreen {
    pub(crate) fn new(chain: u8) -> FullScreen {
        FullScreen { chain, switching: None, seen: 0, was_full: false, leave_failed: false, resize_owed: false, shape_asked: 0 }
    }

    /// Before a present (on the presenting thread, no back buffer held): takes the swap chain
    /// into or out of exclusive full screen as [`step`] says. False: nothing is presented now
    /// (a switch is under way, or the buffers are owed). One load while nothing changed and it
    /// is not in exclusive full screen.
    pub(crate) fn ready(&mut self, shared: &Shared, screen: &mut impl Screen) -> bool {
        if self.under_way(shared, screen) {
            return false;
        }
        if shared.pending() != self.seen || (self.was_full && !self.leave_failed) || self.resize_owed {
            self.sync(shared, screen);
            // Buffers owed after a mode change: nothing is shown until they are made.
            if self.switching.is_some() || self.resize_owed {
                return false;
            }
        }
        true
    }

    /// Exclusive full screen refused (borderless wanted), and the window shaped if it may be now.
    fn refuse(shared: &Shared, screen: &mut impl Screen, why: u8) {
        if shared.refuse(why) {
            screen.request();
        }
    }

    fn sync(&mut self, shared: &Shared, screen: &mut impl Screen) {
        let pending = shared.pending();
        // Any outcome but asking for the shape starts the count again.
        let asked = std::mem::take(&mut self.shape_asked);
        // Not known: looked at again at the next present.
        let Some(full) = screen.full() else { return };
        let front = screen.foreground();
        let step = step(shared.wanted(), self.chain, full, self.was_full, front, self.resize_owed);
        // The window takes its borderless shape (and its place is kept) first.
        if step == Step::Enter && !screen.borderless() {
            if asked < SHAPE_TRIES {
                self.shape_asked = asked + 1;
                screen.request();
                return;
            }
            tracing::warn!(presents = SHAPE_TRIES, "exclusive full screen refused: the window did not take the borderless shape");
            // Looked at again next present, with borderless wanted.
            Self::refuse(shared, screen, DXGI_SAID_NO);
            return;
        }
        self.seen = pending;
        self.was_full = full;
        shared.set_full(full);
        match step {
            Step::Nothing => {}
            Step::Refuse => {
                tracing::warn!(chain = self.chain, "exclusive full screen refused: not the plain swap chain");
                Self::refuse(shared, screen, self.chain + 1);
            }
            Step::Resize => {
                screen.release();
                self.resize_for_mode(shared, screen);
                // Dropped by DXGI with the focus already back: entered again.
                self.seen = 0;
            }
            Step::Enter | Step::Leave => {
                screen.release();
                let enter = step == Step::Enter;
                match screen.switch(enter) {
                    Some(answer) => self.switching = Some((enter, answer)),
                    None => {
                        tracing::warn!(entering = enter, "full screen not changed: no thread");
                        screen.kept();
                        self.leave_failed = !enter;
                        if enter {
                            Self::refuse(shared, screen, DXGI_SAID_NO);
                        } else {
                            shared.not_left();
                        }
                    }
                }
            }
        }
    }

    /// Whether a full-screen switch is still under way (nothing is presented then);
    /// when it has answered, the buffers are made again.
    fn under_way(&mut self, shared: &Shared, screen: &mut impl Screen) -> bool {
        let Some((enter, answer)) = &self.switching else { return false };
        let enter = *enter;
        let done = match answer.try_recv() {
            Err(TryRecvError::Empty) => return true,
            Err(TryRecvError::Disconnected) => {
                tracing::warn!(entering = enter, "full screen not changed: its thread gave no answer");
                false
            }
            Ok(done) => done,
        };
        self.switching = None;
        // Another choice may have been made meanwhile.
        self.seen = 0;
        self.leave_failed = false;
        if done {
            self.was_full = enter;
            shared.set_full(enter);
            self.resize_for_mode(shared, screen);
        } else if !enter {
            // Counted before the chain is asked: a focus change after the answer is then
            // still to be seen.
            let seen = shared.pending();
            let state = screen.full();
            if state == Some(false) {
                // DXGI had left already (the focus went).
                self.was_full = false;
                shared.set_full(false);
                self.resize_for_mode(shared, screen);
                return false;
            }
            screen.kept();
            // Presented as it is; the next mode asked for tries again.
            self.leave_failed = true;
            // Not read: nothing is said of it, and the next present looks again.
            if state.is_some() {
                self.seen = seen;
                shared.not_left();
            }
        } else {
            screen.kept();
            // Counted before the focus is looked at: one coming back between
            // the two is then still to be seen.
            let seen = shared.pending();
            if screen.foreground() {
                Self::refuse(shared, screen, DXGI_SAID_NO);
            } else {
                // Without the focus it is no refusal: the activation tries again.
                self.seen = seen;
            }
        }
        false
    }

    /// Makes the buffers again after a full-screen change. No back buffer may be held.
    fn resize_for_mode(&mut self, shared: &Shared, screen: &mut impl Screen) {
        self.resize_owed = !screen.resize();
        if self.resize_owed {
            if self.was_full {
                // Back out: the next present leaves exclusive and resizes.
                Self::refuse(shared, screen, DXGI_SAID_NO);
            }
            return;
        }
        // Windowed again, however it came to be: the window takes the style wanted.
        if !self.was_full {
            screen.request();
        }
    }

    /// Before the process ends (a restart): exclusive full screen given back through the same
    /// thread as any leave, its answer waited for at most `wait` (the title's window thread may
    /// be waiting for this one). No buffer is released and no card work waited for. Nothing else
    /// changes: the mode wanted and the settings file stay. True when the screen was not held or
    /// was given back.
    pub(crate) fn give_back(&mut self, screen: &mut impl Screen, wait: Duration) -> bool {
        if screen.full() == Some(false) {
            return true;
        }
        let Some(answer) = screen.switch(false) else { return false };
        matches!(answer.recv_timeout(wait), Ok(true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Sender, channel};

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

    const REFUSED: Option<&str> = Some("THE SYSTEM REFUSED EXCLUSIVE FULL SCREEN: BORDERLESS");
    const KEPT: Option<&str> = Some("THE SYSTEM KEPT EXCLUSIVE FULL SCREEN: TRY AGAIN");

    /// How the stand-in answers a switch.
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Answer {
        /// No thread could be made.
        NoThread,
        /// The thread never answers.
        Never,
        /// SetFullscreenState's result (DXGI's state follows a success).
        Says(bool),
    }

    /// A swap chain and window that answer as scripted and keep every call, in order ("state",
    /// "focus" and "caption": the questions).
    struct Stand {
        /// DXGI's state; `None`: not read.
        full: Option<bool>,
        /// The next looks at the state that fail, whatever it is.
        unread: u32,
        focus: bool,
        borderless: bool,
        resizes: bool,
        answer: Answer,
        did: Vec<&'static str>,
        held: Vec<Sender<bool>>,
    }

    impl Stand {
        fn new() -> Stand {
            Stand { full: Some(false), unread: 0, focus: true, borderless: true, resizes: true, answer: Answer::Says(true), did: Vec::new(), held: Vec::new() }
        }

        /// What was asked since the last look (then forgotten).
        fn did(&mut self) -> Vec<&'static str> {
            std::mem::take(&mut self.did)
        }
    }

    impl Screen for Stand {
        fn full(&mut self) -> Option<bool> {
            self.did.push("state");
            if self.unread > 0 {
                self.unread -= 1;
                return None;
            }
            self.full
        }
        fn foreground(&mut self) -> bool {
            self.did.push("focus");
            self.focus
        }
        fn borderless(&mut self) -> bool {
            self.did.push("caption");
            self.borderless
        }
        fn release(&mut self) {
            self.did.push("release");
        }
        fn resize(&mut self) -> bool {
            self.did.push(if self.resizes { "resize" } else { "resize failed" });
            self.resizes
        }
        fn kept(&mut self) {
            self.did.push("kept");
        }
        fn switch(&mut self, enter: bool) -> Option<Receiver<bool>> {
            self.did.push(if enter { "enter" } else { "leave" });
            let (tell, answer) = channel();
            match self.answer {
                Answer::NoThread => return None,
                Answer::Never => self.held.push(tell),
                Answer::Says(done) => {
                    if done {
                        self.full = Some(enter);
                    }
                    let _ = tell.send(done);
                }
            }
            Some(answer)
        }
        fn request(&mut self) {
            self.did.push("shape");
        }
    }

    /// The shared state of a run started in `mode`.
    fn started_in(mode: u8) -> Shared {
        let shared = Shared::new();
        shared.wanted.set(AtomicU8::new(mode)).expect("new");
        shared
    }

    /// A presenter's state, the shared state and a stand-in, with exclusive full screen wanted.
    fn exclusive() -> (FullScreen, Shared, Stand) {
        (FullScreen::new(PLAIN_CHAIN), started_in(EXCLUSIVE), Stand::new())
    }

    /// One present: whether it is shown, and what was asked on the way.
    fn present(f: &mut FullScreen, d: &Shared, s: &mut Stand) -> (bool, Vec<&'static str>) {
        let shown = f.ready(d, s);
        (shown, s.did())
    }

    /// Asks for `mode` as the menu does (the shape posted as the free `want` would).
    fn ask(d: &Shared, s: &mut Stand, mode: u8) {
        if d.want(mode) {
            s.request();
        }
    }

    /// Exclusive full screen entered, as the first presents with the focus do.
    fn entered() -> (FullScreen, Shared, Stand) {
        let (mut f, d, mut s) = exclusive();
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "focus", "caption", "release", "enter"]), "nothing shown while the switch is under way");
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["resize", "state", "focus"]));
        assert!(d.full() && f.was_full);
        assert_eq!(d.take_refusal(), None);
        (f, d, s)
    }

    #[test]
    fn exclusive_is_entered_from_a_borderless_window_with_the_focus() {
        let (mut f, d, mut s) = entered();
        // Nothing changes: shown, DXGI looked at (in exclusive), nothing asked.
        for _ in 0..3 {
            assert_eq!(present(&mut f, &d, &mut s), (true, vec!["state", "focus"]));
        }
        assert_eq!(d.wanted(), EXCLUSIVE);
    }

    #[test]
    fn a_captioned_window_is_shaped_first_and_given_up_on_in_time() {
        let (mut f, d, mut s) = exclusive();
        s.borderless = false;
        // Shown meanwhile; the shape asked at every present.
        for _ in 0..SHAPE_TRIES {
            assert_eq!(present(&mut f, &d, &mut s), (true, vec!["state", "focus", "caption", "shape"]));
        }
        // Then refused: borderless wanted (and shaped), said once.
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["state", "focus", "caption", "shape"]));
        assert_eq!((d.wanted(), d.take_refusal()), (BORDERLESS, REFUSED));
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["state", "focus"]));
        assert_eq!(present(&mut f, &d, &mut s), (true, vec![]));
        // A window that takes the shape in time: entered, and the count starts again.
        let (mut f, d, mut s) = exclusive();
        s.borderless = false;
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["state", "focus", "caption", "shape"]));
        s.borderless = true;
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "focus", "caption", "release", "enter"]));
        assert_eq!(f.shape_asked, 0);
        // Presents in a row: one whose state was not read starts the count again.
        let (mut f, d, mut s) = exclusive();
        s.borderless = false;
        for _ in 0..SHAPE_TRIES {
            present(&mut f, &d, &mut s);
        }
        s.unread = 1;
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["state"]));
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["state", "focus", "caption", "shape"]));
        assert_eq!((d.wanted(), f.shape_asked), (EXCLUSIVE, 1));
    }

    /// The usual state (borderless or a window, nothing asked): neither DXGI nor the window is
    /// asked anything for a present.
    #[test]
    fn a_present_with_nothing_changing_asks_nothing() {
        for mode in [WINDOWED, BORDERLESS] {
            let (mut f, d, mut s) = (FullScreen::new(PLAIN_CHAIN), started_in(mode), Stand::new());
            assert_eq!(present(&mut f, &d, &mut s), (true, vec!["state", "focus"]), "the first present looks");
            for _ in 0..3 {
                assert_eq!(present(&mut f, &d, &mut s), (true, vec![]));
            }
        }
    }

    #[test]
    fn exclusive_waits_for_the_focus() {
        let (mut f, d, mut s) = exclusive();
        s.focus = false;
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["state", "focus"]));
        assert!(!d.full());
        // Not looked at again before the activation.
        s.focus = true;
        assert_eq!(present(&mut f, &d, &mut s), (true, vec![]));
        d.activation_changed();
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "focus", "caption", "release", "enter"]));
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["resize", "state", "focus"]));
        assert!(d.full());
    }

    #[test]
    fn a_frame_generation_or_hooked_chain_is_refused_with_its_reason() {
        for (chain, note) in [
            (FRAMEGEN_CHAIN, "NO EXCLUSIVE: FRAME GEN OFF (DLSS: -NOFRAMEGENREADY TOO)"),
            (HOOKED_CHAIN, "NO EXCLUSIVE: UNSET VICTORY STREAMLINE PRESENT, RESTART"),
        ] {
            let (mut f, d, mut s) = (FullScreen::new(chain), started_in(EXCLUSIVE), Stand::new());
            assert_eq!(present(&mut f, &d, &mut s), (true, vec!["state", "focus", "shape"]));
            assert_eq!((d.wanted(), d.take_refusal()), (BORDERLESS, Some(note)));
            assert_eq!(present(&mut f, &d, &mut s), (true, vec!["state", "focus"]), "not asked again");
            assert_eq!(present(&mut f, &d, &mut s), (true, vec![]));
        }
    }

    #[test]
    fn a_failed_entry_with_the_focus_is_refused_and_not_tried_again() {
        let (mut f, d, mut s) = exclusive();
        s.answer = Answer::Says(false);
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "focus", "caption", "release", "enter"]));
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["kept", "focus", "shape", "state", "focus"]));
        assert_eq!((d.wanted(), d.take_refusal(), d.full()), (BORDERLESS, REFUSED, false));
        assert_eq!(present(&mut f, &d, &mut s), (true, vec![]));
    }

    #[test]
    fn a_failed_entry_after_the_focus_went_waits_for_it() {
        let (mut f, d, mut s) = exclusive();
        s.answer = Answer::Says(false);
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "focus", "caption", "release", "enter"]));
        // The focus went before the answer was read.
        s.focus = false;
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["kept", "focus"]));
        assert_eq!((d.wanted(), d.take_refusal()), (EXCLUSIVE, None), "no refusal without the focus");
        assert_eq!(present(&mut f, &d, &mut s), (true, vec![]));
        // Back, and DXGI says yes this time.
        s.focus = true;
        s.answer = Answer::Says(true);
        d.activation_changed();
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "focus", "caption", "release", "enter"]));
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["resize", "state", "focus"]));
        assert!(d.full());
    }

    #[test]
    fn an_entry_without_a_thread_is_refused() {
        let (mut f, d, mut s) = exclusive();
        s.answer = Answer::NoThread;
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["state", "focus", "caption", "release", "enter", "kept", "shape"]));
        assert_eq!((d.wanted(), d.take_refusal()), (BORDERLESS, REFUSED));
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["state", "focus"]));
        assert_eq!(present(&mut f, &d, &mut s), (true, vec![]));
    }

    #[test]
    fn nothing_is_shown_while_a_switch_is_under_way() {
        let (mut f, d, mut s) = exclusive();
        s.answer = Answer::Never;
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "focus", "caption", "release", "enter"]));
        for _ in 0..10 {
            assert_eq!(present(&mut f, &d, &mut s), (false, vec![]));
        }
        // The thread ends without answering: as a failure (here with the focus: refused).
        s.held.clear();
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["kept", "focus", "shape", "state", "focus"]));
        assert_eq!(d.wanted(), BORDERLESS);
    }

    #[test]
    fn a_failed_resize_after_entry_backs_out_to_borderless() {
        let (mut f, d, mut s) = exclusive();
        s.resizes = false;
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "focus", "caption", "release", "enter"]));
        // Entered, buffers not made: refused (no shape while DXGI holds the screen) and, in the
        // same present, the leave started; nothing shown.
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["resize failed", "state", "focus", "release", "leave"]));
        assert_eq!(d.wanted(), BORDERLESS);
        // Left, and made again in a window: shaped, shown, the refusal said.
        s.resizes = true;
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["resize", "shape", "state", "focus"]));
        assert!(!d.full() && !f.resize_owed);
        assert_eq!(d.take_refusal(), REFUSED);
        assert_eq!(present(&mut f, &d, &mut s), (true, vec![]));
    }

    #[test]
    fn leaving_exclusive_resizes_and_shapes_the_window() {
        for mode in [WINDOWED, BORDERLESS] {
            let (mut f, d, mut s) = entered();
            // DXGI holds the screen: the menu's request posts nothing.
            ask(&d, &mut s, mode);
            assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "focus", "release", "leave"]));
            assert_eq!(present(&mut f, &d, &mut s), (true, vec!["resize", "shape", "state", "focus"]));
            assert!(!d.full() && !f.was_full);
            assert_eq!((d.wanted(), d.take_refusal()), (mode, None));
            assert_eq!(present(&mut f, &d, &mut s), (true, vec![]));
        }
    }

    #[test]
    fn a_failed_leave_with_dxgi_out_already_counts_as_left() {
        let (mut f, d, mut s) = entered();
        s.answer = Answer::Says(false);
        ask(&d, &mut s, WINDOWED);
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "focus", "release", "leave"]));
        // DXGI let go meanwhile (the focus went).
        s.full = Some(false);
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["state", "resize", "shape", "state", "focus"]));
        assert_eq!((d.wanted(), d.take_refusal(), d.full()), (WINDOWED, None, false));
    }

    #[test]
    fn a_failed_leave_keeps_exclusive_says_so_and_waits_to_be_asked() {
        let (mut f, d, mut s) = entered();
        s.answer = Answer::Says(false);
        ask(&d, &mut s, WINDOWED);
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "focus", "release", "leave"]));
        // Shown on as it is (in exclusive), with the menu's choice set back.
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["state", "kept"]));
        assert_eq!((d.wanted(), d.take_refusal(), d.full()), (EXCLUSIVE, KEPT, true));
        for _ in 0..5 {
            assert_eq!(present(&mut f, &d, &mut s), (true, vec![]), "not tried at every present");
        }
        // Asked again: tried again, and DXGI lets go.
        s.answer = Answer::Says(true);
        ask(&d, &mut s, WINDOWED);
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "focus", "release", "leave"]));
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["resize", "shape", "state", "focus"]));
        assert_eq!((d.wanted(), d.full()), (WINDOWED, false));
    }

    #[test]
    fn a_leave_without_a_thread_keeps_exclusive_and_says_so() {
        let (mut f, d, mut s) = entered();
        s.answer = Answer::NoThread;
        ask(&d, &mut s, BORDERLESS);
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["state", "focus", "release", "leave", "kept"]));
        assert_eq!((d.wanted(), d.take_refusal(), d.full()), (EXCLUSIVE, KEPT, true));
        assert_eq!(present(&mut f, &d, &mut s), (true, vec![]));
    }

    #[test]
    fn a_failed_leave_whose_state_is_not_read_is_looked_at_again() {
        let failing = || {
            let (mut f, d, mut s) = entered();
            s.answer = Answer::Says(false);
            ask(&d, &mut s, BORDERLESS);
            assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "focus", "release", "leave"]));
            s.answer = Answer::Says(true);
            (f, d, s)
        };
        // Read at the second look of the same present, still exclusive: the leave starts again at once.
        let (mut f, d, mut s) = failing();
        s.unread = 1;
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "kept", "state", "focus", "release", "leave"]));
        assert_eq!((d.wanted(), d.take_refusal()), (BORDERLESS, None), "nothing said");
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["resize", "shape", "state", "focus"]));
        assert!(!d.full());
        // Not read then either: shown as it is, and looked at again at each present.
        let (mut f, d, mut s) = failing();
        s.unread = 3;
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["state", "kept", "state"]));
        assert_eq!((d.wanted(), d.take_refusal()), (BORDERLESS, None), "nothing said");
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["state"]));
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "focus", "release", "leave"]));
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["resize", "shape", "state", "focus"]));
        assert!(!d.full());
        // With a resize owed (the entry's failed): not shown meanwhile, still owed.
        let (mut f, d, mut s) = exclusive();
        s.resizes = false;
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "focus", "caption", "release", "enter"]));
        s.answer = Answer::Says(false);
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["resize failed", "state", "focus", "release", "leave"]));
        s.unread = 3;
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "kept", "state"]));
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state"]));
        assert!(f.resize_owed);
        (s.answer, s.resizes) = (Answer::Says(true), true);
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "focus", "release", "leave"]));
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["resize", "shape", "state", "focus"]));
        assert!(!f.resize_owed && !d.full());
    }

    #[test]
    fn the_focus_lost_in_exclusive_leaves_and_its_return_enters_again() {
        let (mut f, d, mut s) = entered();
        s.focus = false;
        d.activation_changed();
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "focus", "release", "leave"]));
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["resize", "shape", "state", "focus"]));
        assert_eq!((d.wanted(), d.full(), d.take_refusal()), (EXCLUSIVE, false, None));
        s.focus = true;
        d.activation_changed();
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "focus", "caption", "release", "enter"]));
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["resize", "state", "focus"]));
        assert!(d.full());
    }

    #[test]
    fn exclusive_dropped_by_dxgi_is_resized_then_entered_again() {
        let (mut f, d, mut s) = entered();
        s.full = Some(false);
        // Seen at the next present (exclusive is looked at each present): resized and shaped,
        // shown; the one after enters again.
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["state", "focus", "release", "resize", "shape"]));
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "focus", "caption", "release", "enter"]));
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["resize", "state", "focus"]));
        assert!(d.full());
    }

    #[test]
    fn a_resize_and_a_leave_both_failing_are_tried_at_every_present() {
        let (mut f, d, mut s) = exclusive();
        s.resizes = false;
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "focus", "caption", "release", "enter"]));
        s.answer = Answer::Says(false);
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["resize failed", "state", "focus", "release", "leave"]));
        // Known limit: nothing shown; the leave fails ("kept": exclusive wanted again), the owed resize
        // is tried and fails (refused again: borderless wanted), the leave is tried again, and so on.
        for _ in 0..3 {
            assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "kept", "state", "focus", "release", "resize failed"]));
            assert_eq!(d.wanted(), BORDERLESS);
            assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "focus", "release", "leave"]));
        }
    }

    #[test]
    fn a_rollback_whose_state_is_not_read_waits_with_the_resize_owed() {
        let (mut f, d, mut s) = exclusive();
        s.resizes = false;
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "focus", "caption", "release", "enter"]));
        s.full = None;
        // Entered, buffers not made: refused; the rollback cannot read the state.
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["resize failed", "state"]));
        assert_eq!(d.wanted(), BORDERLESS);
        for _ in 0..3 {
            assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state"]), "not shown while the resize is owed");
            assert!(f.resize_owed);
        }
        // Read again: the leave starts, then the buffers are made in a window.
        s.full = Some(true);
        s.resizes = true;
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "focus", "release", "leave"]));
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["resize", "shape", "state", "focus"]));
        assert!(!f.resize_owed && !d.full());
    }

    #[test]
    fn a_full_screen_state_not_read_changes_nothing() {
        let (mut f, d, mut s) = exclusive();
        s.full = None;
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["state"]));
        assert_eq!(present(&mut f, &d, &mut s), (true, vec!["state"]), "looked at again");
        assert_eq!(d.wanted(), EXCLUSIVE);
        s.full = Some(false);
        assert_eq!(present(&mut f, &d, &mut s), (false, vec!["state", "focus", "caption", "release", "enter"]));
    }

    #[test]
    fn a_restart_gives_the_screen_back_within_its_wait() {
        let wait = Duration::from_millis(200);
        // Not held: nothing to do.
        let (mut f, _, mut s) = exclusive();
        assert!(f.give_back(&mut s, wait));
        assert_eq!(s.did(), ["state"]);
        // Held: given back, with no buffer released; the mode wanted is untouched.
        let (mut f, d, mut s) = entered();
        assert!(f.give_back(&mut s, wait));
        assert_eq!((s.did(), s.full, d.wanted()), (vec!["state", "leave"], Some(false), EXCLUSIVE));
        // Not known: tried all the same.
        let (mut f, _, mut s) = entered();
        s.full = None;
        assert!(f.give_back(&mut s, wait));
        assert_eq!(s.did(), ["state", "leave"]);
        // Refused, no thread, or no answer in time: false, and the restart goes on.
        for answer in [Answer::Says(false), Answer::NoThread, Answer::Never] {
            let (mut f, _, mut s) = entered();
            s.answer = answer;
            let began = std::time::Instant::now();
            assert!(!f.give_back(&mut s, wait), "{answer:?}");
            assert!(began.elapsed() < wait * 5, "{answer:?} waited too long");
            assert_eq!(s.did(), ["state", "leave"], "{answer:?}");
        }
    }

    #[test]
    fn the_sync_interval_is_off_while_frame_generation_is_in_force() {
        assert_eq!(interval(true, false), 1);
        assert_eq!(interval(true, true), 0);
        assert_eq!(interval(false, false), 0);
        assert_eq!(interval(false, true), 0);
    }

    #[test]
    fn a_configuration_counts_only_once_it_took() {
        // On, then a disable that failed: still on (VSync stays off).
        assert!(applied(true, false, false));
        assert!(!applied(true, false, true));
        assert!(applied(false, true, true));
        assert!(!applied(false, true, false));
    }

    #[test]
    fn borderless_covers_the_monitor_the_window_is_on() {
        // The primary monitor, and one to its left and above.
        assert_eq!(cover([0, 0, 2560, 1440], None), [0, 0, 2560, 1440]);
        assert_eq!(cover([-1920, -200, 0, 880], None), [-1920, -200, 1920, 1080]);
        // A size asked for: at that monitor's origin.
        assert_eq!(cover([2560, 0, 4480, 1080], Some((1280, 720))), [2560, 0, 1280, 720]);
    }

    #[test]
    fn a_user_close_is_the_close_messages_only() {
        assert!(user_close(wm::WM_CLOSE, 0));
        assert!(user_close(wm::WM_SYSCOMMAND, wm::SC_CLOSE as usize));
        // The low four bits are the system's own.
        assert!(user_close(wm::WM_SYSCOMMAND, wm::SC_CLOSE as usize | 0x3));
        assert!(!user_close(wm::WM_SYSCOMMAND, wm::SC_MINIMIZE as usize));
        assert!(!user_close(wm::WM_DESTROY, 0));
        assert!(!user_close(wm::WM_NCDESTROY, 0));
    }
}
