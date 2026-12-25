//! The F1 settings menu. F1 shows and hides it while our window has the
//! focus; Up/Down pick a setting, Left/Right change it, Enter runs the line
//! picked (save, save and restart, reset, close), Esc closes. While it is
//! shown the title sees no keyboard (`crate::SETTINGS_MENU_OPEN`, read by the
//! input module); a pad still works.
//!
//! A row marked LIVE applies in this run: frame generation (when made ready), the
//! frame rate cap, the FPS counter, VSync, mouse capture, and the display mode
//! (on Enter on its row or on closing the menu; Alt+Enter also switches between
//! window and borderless). The rows marked RST are read once at start.
//!
//! A change is saved at once (as well as by the save
//! lines) to the file
//! `VICTORY_MENU_FILE` names (`scripts\play-foxhound.ps1` sets it to
//! `victory-settings.txt` in the repository's folder and applies it at every
//! start) and takes effect at the next start; "SAVE AND RESTART" starts the
//! launcher again (`VICTORY_MENU_PLAY`, with `VICTORY_MENU_ARGS`) and ends
//! this run. The `VICTORY_MENU_...` settings are the launcher's own choices
//! (DLSS mode, AMD FSR mode, frame generation, frame rate, console, ray tracing, picture
//! size), which it turns into the layer's switches; the others are the
//! switches themselves. Console and ray tracing together are the launcher's
//! profile (`-Profile series-x`, `series-s`, `series-x-rt`, `series-s-rt`).
//!
//! In every build, as the FPS counter (panel.rs) is: white text on a black
//! box, copied onto the swap chain's buffer, in the middle of the picture;
//! nothing while it is closed.

use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_DOWN, VK_MENU, VK_ESCAPE, VK_F1, VK_F3, VK_LEFT, VK_RETURN, VK_RIGHT, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use super::font::{colours, glyph};
use super::{Host, HostList, transition};

const GLYPH: (u32, u32) = (5, 7);
const CELL: (u32, u32) = (6, 9);
const COLUMNS: u32 = 60;
/// Lines of the box: a title, a help line, a blank, the settings shown, a
/// blank and a note.
const ROWS: usize = 20;
const LINES: u32 = ROWS as u32 + 5;
/// The console, and the picture row of each: only the one of the console picked is shown.
const CONSOLE: &str = "VICTORY_MENU_CONSOLE";
const X_RES: &str = "VICTORY_MENU_RES";
const S_RES: &str = "VICTORY_MENU_S_RES";
const DLSS: &str = "VICTORY_MENU_DLSS";
/// The Series S scene sizes and the DLSS mode of each (the picture is 1920x1080). Only DLSS
/// changes it: the title's own FidelityFX path from 540 stopped it at the start (0xc0000094,
/// a division by zero in the title, 2026-11-28), so with DLSS off the scene stays at 720.
const S_MODES: [(&str, &str); 4] = [("1080", "dlaa"), ("720", "quality"), ("626", "balanced"), ("540", "performance")];
const RIM: u32 = 4;
const DISPLAY: &str = "VICTORY_FULLSCREEN";
const PANEL: &str = "VICTORY_PANEL";
const FPS: &str = "VICTORY_MENU_FPS";
const VSYNC: &str = "VICTORY_VSYNC";
const CAPTURE: &str = "VICTORY_MOUSE_CAPTURE";
/// The quality preset row: not a setting itself (never saved), it fills the ones in [`PRESET_KEYS`].
const PRESET: &str = "VICTORY_MENU_PRESET";
const PRESETS: [&str; 3] = ["quality", "balanced", "performance"];
const PRESET_KEYS: [&str; 6] = [CONSOLE, "VICTORY_MENU_RT", X_RES, S_RES, "VICTORY_MENU_FSR", DLSS];
/// The key thread's code for Alt+Enter (no virtual key has it).
const ALT_ENTER: u16 = 0x100;
/// The label's width and the longest value shown, so the mark after it always fits.
const LABEL: usize = 26;
const VALUE: usize = 20;
const UPLOADS: usize = 4;

/// A setting: the variable, its name in the menu, the values it takes
/// (`""`: not set, the build's own default), and whether a change applies at once.
struct Item {
    var: &'static str,
    label: &'static str,
    values: &'static [(&'static str, &'static str)],
    live: bool,
}

const ON_UNSET: &[(&str, &str)] = &[("1", "ON"), ("", "OFF")];
const UNSET_ON: &[(&str, &str)] = &[("", "OFF"), ("1", "ON")];
const STAGES: &[(&str, &str)] = &[("2", "2"), ("1", "1"), ("0", "0 OFF")];

/// The first value of each is what the launcher starts with.
#[rustfmt::skip]
const ITEMS: &[Item] = &[
    // The launcher's own choices.
    Item { var: "VICTORY_MENU_DLSS", label: "DLSS", values: &[("quality", "QUALITY"), ("balanced", "BALANCED"), ("performance", "PERFORMANCE"), ("dlaa", "DLAA (NATIVE)"), ("off", "OFF")], live: false },
    // In place of DLSS when not off: the launcher starts one upscaler.
    Item { var: "VICTORY_MENU_FSR", label: "AMD FSR (IN PLACE OF DLSS)", values: &[("off", "OFF"), ("quality", "QUALITY"), ("balanced", "BALANCED"), ("performance", "PERFORMANCE"), ("native", "NATIVE (NO UPSCALE)")], live: false },
    Item { var: "VICTORY_MENU_FRAMEGEN", label: "FRAME GENERATION",values: &[("0", "OFF"), ("2", "2X"), ("3", "3X"), ("4", "4X"), ("5", "5X"), ("6", "6X (MOST)")], live: false },
    Item { var: "VICTORY_MENU_FPS", label: "FRAME RATE CAP", values: &[("1000", "NONE"), ("120", "120"), ("60", "60"), ("30", "30 (THE GAME)")], live: true },
    // On unless "0" (the FPS counter, panel.rs). A file saved by the old menu may hold "1": still on, shown as "1"
    // until changed.
    Item { var: "VICTORY_PANEL", label: "FPS COUNTER (F3)", values: &[("", "ON"), ("0", "OFF")], live: true },
    Item { var: "VICTORY_FULLSCREEN", label: "DISPLAY MODE", values: &[("", "WINDOWED"), ("1", "BORDERLESS FULL"), ("exclusive", "EXCLUSIVE FULL")], live: true },
    Item { var: "VICTORY_VSYNC", label: "VSYNC", values: UNSET_ON, live: true },
    Item { var: "VICTORY_MOUSE_CAPTURE", label: "MOUSE CAPTURE", values: UNSET_ON, live: true },
    Item { var: "VICTORY_IME_ENGLISH", label: "ENGLISH KEYBOARD", values: UNSET_ON, live: false },
    // Shown only with a presets file beside the settings file (`victory optimize --apply`).
    Item { var: PRESET, label: "QUALITY PRESET", values: &[("", "PICK ONE"), ("quality", "QUALITY"), ("balanced", "BALANCED"), ("performance", "PERFORMANCE")], live: false },
    Item { var: "VICTORY_MENU_CONSOLE", label: "CONSOLE", values: &[("series-x", "SERIES X"), ("series-s", "SERIES S (FASTER)")], live: false },
    // With CONSOLE, the profile: the launcher sets the builder's switch and what goes with it.
    Item { var: "VICTORY_MENU_RT", label: "RAY TRACING", values: &[("off", "OFF (LIGHT ESTIMATE)"), ("on", "ON (SLOWER OUTDOORS)")], live: false },
    Item { var: X_RES, label: "SERIES X PICTURE",values: &[("1440", "2560X1440"), ("1080to1440", "1080P TO 1440P"), ("4k", "3840X2160")], live: false },
    // In place of SERIES X PICTURE when CONSOLE is Series S.
    Item { var: S_RES, label: "SERIES S PICTURE", values: &[("1080", "1920X1080 (DLAA)"), ("720", "1280X720 (THE GAME)"), ("626", "1113X626"), ("540", "960X540 (FASTEST)")], live: false },
    // The layer's switches.
    Item { var: "VICTORY_DLSS_PRESET", label: "DLSS MODEL", values: &[("", "DEFAULT"), ("k", "K"), ("j", "J"), ("m", "M"), ("l", "L")], live: false },
    Item { var: "VICTORY_AMBIENT", label: "LIGHT ESTIMATE", values: &[("0.8", "0.8"), ("1", "1"), ("0.5", "0.5"), ("", "OFF")], live: false },
    Item { var: "VICTORY_AMBIENT_SPECULAR", label: "REFLECTION ESTIMATE", values: ON_UNSET, live: false },
    Item { var: "VICTORY_AMBIENT_AIR", label: "FOG CAP", values: &[("1.5", "1.5"), ("1", "1"), ("2", "2"), ("", "NONE")], live: false },
    // On unless "0": a file saved by an earlier version holds an empty value (its OFF) or "1",
    // and both start it on, so nobody keeps it off from before by accident (2026-11-27).
    Item { var: "VICTORY_WATER_LIGHT", label: "WATER LIGHT", values: &[("", "ON"), ("0", "OFF")], live: false },
    Item { var: "VICTORY_LEAVE_OUT", label: "HEAT HAZE AND DECAL DEFRAG", values: &[("02384a60fda6f2d0,731a39171b568298", "LEFT OUT"), ("", "RUN (SLOWER, SMEARS)")], live: false },
    Item { var: "VICTORY_EARLY_DEPTH", label: "EARLY DEPTH TEST", values: ON_UNSET, live: false },
    Item { var: "VICTORY_WC_NO_BACK", label: "SKIP BIG COPY-BACKS", values: ON_UNSET, live: false },
    Item { var: "VICTORY_SOFT_VIEWS", label: "SOFT VIEWS (NO CUT FREEZES)", values: &[("copies", "ON"), ("", "OFF")], live: false },
    Item { var: "VICTORY_TEXTURE_NO_WAIT", label: "TEXTURE NO WAIT", values: ON_UNSET, live: false },
    Item { var: "VICTORY_RELAY", label: "RELAY (SPEED, TRIANGLES)", values: STAGES, live: false },
    Item { var: "VICTORY_CARD_STEPS", label: "CARD STEPS", values: STAGES, live: false },
    Item { var: "VICTORY_INDIRECT_BATCH", label: "INDIRECT BATCH", values: STAGES, live: false },
    Item { var: "VICTORY_CARD_BUFFERS_MIN_KB", label: "CARD COMPARES FROM (KB)", values: &[("64", "64"), ("1024", "1024")], live: false },
    Item { var: "VICTORY_PORT_CONSTANTS", label: "CONSTANTS HEAP IN PLACE", values: UNSET_ON, live: false },
];

/// A text in quotes for the line the menu's restart has PowerShell run. It ends a quoted text at any of these
/// five, so each is doubled.
pub fn quoted(text: &str) -> String {
    let mut out = String::from("'");
    for c in text.chars() {
        if matches!(c, '\'' | '\u{2018}'..='\u{201b}') {
            out.push(c);
        }
        out.push(c);
    }
    out + "'"
}

/// The settings for the launcher's Settings page (`victory menu-items`): a line each, the variable, its name
/// and its values with their names, split by tabs (an empty value: not set).
pub fn listing() -> String {
    let mut out = String::new();
    for item in ITEMS {
        out.push_str(item.var);
        out.push('\t');
        out.push_str(item.label);
        for (value, text) in item.values {
            out.push('\t');
            out.push_str(value);
            out.push('\t');
            out.push_str(text);
        }
        out.push('\n');
    }
    out
}

/// The lines after the settings.
const ACTIONS: [&str; 4] = ["SAVE AND RESTART NOW", "SAVE FOR NEXT START", "RESET ALL TO PLAY DEFAULTS", "CLOSE"];

/// A row takes what is so now. A change not saved yet stays one to save.
fn follow(value: &mut String, started: &mut String, now: &str) {
    if value == started {
        now.clone_into(started);
    }
    now.clone_into(value);
}

/// Writes `changed` over what the settings file holds. A file that is there but cannot be
/// read is left alone (writing would drop the rest of it), and the new text takes its
/// place whole, by a rename.
fn write_settings(path: &std::path::Path, changed: &[(&str, &str)]) -> std::io::Result<()> {
    let old = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    // (A file saved by Notepad as UTF-8 may start with a byte order mark: its first line is kept too.)
    let mut kept: Vec<(&str, &str)> = old
        .trim_start_matches('\u{feff}')
        .lines()
        .filter_map(|l| l.split_once('=').map(|(k, v)| (k.trim(), v.trim())))
        .filter(|(k, _)| k.starts_with("VICTORY_"))
        .collect();
    for &(var, value) in changed {
        kept.retain(|(k, _)| *k != var);
        kept.push((var, value));
    }
    let mut text = String::from("# Saved by the F1 menu; applied over the play settings at every start (an empty value: unset).\r\n");
    for (k, v) in &kept {
        text.push_str(&format!("{k}={v}\r\n"));
    }
    // shortcut: one writer at a time (one game; the launcher's Clear-MenuChoices runs before the game starts); two games saving at once can lose a key.
    let mut partial = path.as_os_str().to_owned();
    partial.push(format!(".{}.partial", std::process::id()));
    // Never over a file that is there; removed on failure only once it is ours.
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&partial)?;
    let written = std::io::Write::write_all(&mut file, text.as_bytes());
    drop(file);
    written.and_then(|()| std::fs::rename(&partial, path)).inspect_err(|_| {
        let _ = std::fs::remove_file(&partial);
    })
}

fn get(var: &str) -> String {
    std::env::var(var).unwrap_or_default()
}

/// Where the menu saves: the file `VICTORY_MENU_FILE` names (`victory play` sets it); else,
/// however the game was started (a script, another launcher), the one `victory play` reads at
/// every start, `victory-settings.txt` in `VICTORY_HOME` or `%LOCALAPPDATA%\victory`.
fn settings_file() -> Option<std::path::PathBuf> {
    let set = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
    set("VICTORY_MENU_FILE")
        .or_else(|| set("VICTORY_HOME").map(|home| home.join("victory-settings.txt")))
        .or_else(|| set("LOCALAPPDATA").map(|base| base.join("victory").join("victory-settings.txt")))
}

/// Whether a change of `item` shows at once. Frame generation does when this run started with
/// it ready (the launcher asks for that whenever Streamline is there).
fn live(item: &Item) -> bool {
    item.live || (item.var == "VICTORY_MENU_FRAMEGEN" && crate::streamline::framegen_live())
}

/// The index of `value` among the item's values (an unknown value: shown as
/// itself, at the end).
fn index_of(item: &Item, value: &str) -> Option<usize> {
    item.values.iter().position(|(v, _)| *v == value)
}

/// Keys pressed, gathered on a thread of their own every 10 ms: a frame
/// lasts 50 ms and more, and a short press would fall between two frames.
fn keys() -> &'static Mutex<Vec<u16>> {
    static KEYS: OnceLock<Mutex<Vec<u16>>> = OnceLock::new();
    KEYS.get_or_init(|| {
        let _ = std::thread::Builder::new().name("settings menu keys".into()).spawn(|| {
            const WATCHED: [u16; 8] = [VK_F1, VK_F3, VK_UP, VK_DOWN, VK_LEFT, VK_RIGHT, VK_RETURN, VK_ESCAPE];
            let mut was = [false; WATCHED.len()];
            let mut script = scripted(&get("VICTORY_MENU_KEYS"));
            let started = std::time::Instant::now();
            loop {
                std::thread::sleep(Duration::from_millis(10));
                while let Some(&(at, vk)) = script.first()
                    && started.elapsed() >= at
                {
                    script.remove(0);
                    tracing::info!(vk, "settings menu: scripted key (VICTORY_MENU_KEYS)");
                    keys().lock().unwrap_or_else(|e| e.into_inner()).push(vk);
                }
                let mut process = 0;
                // SAFETY: plain queries; room for the answer.
                unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut process) };
                let ours = process == std::process::id();
                for (i, &vk) in WATCHED.iter().enumerate() {
                    // SAFETY: a plain query.
                    let down = ours && unsafe { GetAsyncKeyState(i32::from(vk)) } < 0;
                    if down && !was[i] {
                        // SAFETY: a plain query.
                        let alt = unsafe { GetAsyncKeyState(i32::from(VK_MENU)) } < 0;
                        let vk = if vk == VK_RETURN && alt { ALT_ENTER } else { vk };
                        keys().lock().unwrap_or_else(|e| e.into_inner()).push(vk);
                    }
                    was[i] = down;
                }
            }
        });
        Mutex::new(Vec::new())
    })
}

/// `VICTORY_MENU_KEYS=<seconds>:<key>,...` (f1, up, down, left, right, enter, esc,
/// altenter): the menu's keys, pressed that long after the first frame. For test runs.
fn scripted(list: &str) -> Vec<(Duration, u16)> {
    let mut out: Vec<(Duration, u16)> = list
        .split(',')
        .filter_map(|entry| {
            let (at, key) = entry.trim().split_once(':')?;
            let at = Duration::try_from_secs_f64(at.trim().parse().ok()?).ok()?;
            let vk = match key.trim().to_ascii_lowercase().as_str() {
                "f1" => VK_F1,
                "f3" => VK_F3,
                "up" => VK_UP,
                "down" => VK_DOWN,
                "left" => VK_LEFT,
                "right" => VK_RIGHT,
                "enter" => VK_RETURN,
                "esc" => VK_ESCAPE,
                "altenter" => ALT_ENTER,
                _ => return None,
            };
            Some((at, vk))
        })
        .collect();
    out.sort_by_key(|(at, _)| *at);
    out
}

/// The box's size in pixels.
const fn size(scale: u32) -> (u32, u32) {
    ((COLUMNS * CELL.0 + 2 * RIM) * scale, (LINES * CELL.1 + 2 * RIM) * scale)
}

fn lit(lines: &[String], x: u32, y: u32) -> bool {
    let (Some(x), Some(y)) = (x.checked_sub(RIM), y.checked_sub(RIM)) else {
        return false;
    };
    if x % CELL.0 >= GLYPH.0 || y % CELL.1 >= GLYPH.1 || x / CELL.0 >= COLUMNS {
        return false;
    }
    let Some(&c) = lines.get((y / CELL.1) as usize).and_then(|l| l.as_bytes().get((x / CELL.0) as usize)) else {
        return false;
    };
    (glyph(c.to_ascii_uppercase())[(y % CELL.1) as usize] >> (GLYPH.0 - 1 - x % CELL.0)) & 1 != 0
}

fn painted(lines: &[String], scale: u32, colours: [&[u8]; 2], pitch: usize) -> Vec<u8> {
    let (width, height) = size(scale);
    let bytes = colours[0].len();
    let mut out = vec![0; pitch * height as usize];
    for y in 0..height / scale {
        let top = pitch * (y * scale) as usize;
        for x in 0..width / scale {
            let colour = colours[usize::from(lit(lines, x, y))];
            for i in 0..scale {
                let at = top + (x * scale + i) as usize * bytes;
                out[at..at + bytes].copy_from_slice(colour);
            }
        }
        for i in 1..scale as usize {
            out.copy_within(top..top + pitch, top + i * pitch);
        }
    }
    out
}

struct Buffers {
    format: DXGI_FORMAT,
    scale: u32,
    pitch: u32,
    uploads: Vec<(ID3D12Resource, *mut u8)>,
    card: ID3D12Resource,
    turn: usize,
    fresh: bool,
    /// The card's buffer was copied into before (it is in the copy-source state;
    /// at first it is in the common state, promoted by the first copy).
    used: bool,
}

// SAFETY: free-threaded resources, and memory only written under the presenter's lock.
unsafe impl Send for Buffers {}

impl Buffers {
    fn new(host: &Host, format: DXGI_FORMAT, scale: u32) -> Option<Buffers> {
        let (width, height) = size(scale);
        let pitch = (width * colours(format)?[0].len() as u32).next_multiple_of(256);
        let bytes = u64::from(pitch) * u64::from(height);
        let uploads = (0..UPLOADS).map(|_| host.upload_buffer(bytes)).collect::<Option<Vec<_>>>()?;
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut card: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a buffer.
        unsafe {
            host.device
                .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut card)
                .ok()?;
        }
        Some(Buffers { format, scale, pitch, uploads, card: card?, turn: 0, fresh: false, used: false })
    }

    fn write(&mut self, lines: &[String]) {
        let Some(colours) = colours(self.format) else { return };
        let picture = painted(lines, self.scale, colours, self.pitch as usize);
        self.turn = (self.turn + 1) % UPLOADS;
        // SAFETY: a mapped upload buffer of the picture's size, which the card read frames ago.
        unsafe { std::ptr::copy_nonoverlapping(picture.as_ptr(), self.uploads[self.turn].1, picture.len()) };
        self.fresh = true;
    }
}

/// `victory-presets.txt`: lines `<preset>.<KEY>=<value>`, and `suggested=<preset>`.
#[derive(Default)]
struct Presets {
    lines: Vec<(&'static str, String, String)>,
    suggested: String,
}

impl Presets {
    fn parse(text: &str) -> Presets {
        let mut out = Presets::default();
        for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
            let (key, value) = (key.trim(), value.trim());
            if key == "suggested" && PRESETS.contains(&value) {
                value.clone_into(&mut out.suggested);
            } else if let Some((preset, var)) = key.split_once('.')
                && let Some(preset) = PRESETS.iter().find(|p| **p == preset)
                // Only the six rows, and only values they list: anything else is ignored.
                && PRESET_KEYS.contains(&var)
                && ITEMS.iter().any(|i| i.var == var && index_of(i, value).is_some())
            {
                out.lines.push((preset, var.to_owned(), value.to_owned()));
            }
        }
        out
    }

    fn read() -> Presets {
        let text = settings_file().and_then(|p| std::fs::read_to_string(p.with_file_name("victory-presets.txt")).ok());
        Presets::parse(&text.unwrap_or_default())
    }

    fn has(&self, preset: &str) -> bool {
        self.lines.iter().any(|l| l.0 == preset)
    }
}

/// Ends this run at once, after [`Menu::restart`] started the launcher.
pub(super) fn end_now() -> ! {
    // Ended at once: std::process::exit runs the DLLs' unloading, which with
    // Streamline loaded did not come back (a windowless leftover process).
    // SAFETY: this process, with nothing of its own left to save.
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        TerminateProcess(GetCurrentProcess(), 0);
    }
    std::process::exit(0);
}

/// A value the menu does not know, as the box draws it: upper case, and `?` (one cell, with a
/// picture) for each character that is not printable ASCII, so a cell is a byte.
fn printable(value: &str) -> String {
    value.chars().map(|c| if c == ' ' || c.is_ascii_graphic() { c.to_ascii_uppercase() } else { '?' }).collect()
}

/// The menu of a presenter.
pub(super) struct Menu {
    /// The values chosen, by item (as at start until changed).
    values: Vec<String>,
    /// The values at start.
    started: Vec<String>,
    /// The line picked: an item, or an action after them.
    at: usize,
    note: String,
    changed: bool,
    buffers: Option<Buffers>,
    failed: bool,
    /// The presenting window.
    window: usize,
    presets: Presets,
    /// Frame generation is in force on the swap chain, as the presenter last said ([`Self::frame`]).
    generating: bool,
}

impl Menu {
    pub(super) fn new(window: usize) -> Menu {
        // Start the key thread now: F1 must be seen while the menu is closed.
        let _ = keys();
        // `VICTORY_MENU_OPEN=1`: shown from the start (to look at it in a run nobody presses keys in).
        if std::env::var_os("VICTORY_MENU_OPEN").is_some_and(|v| v == "1") {
            crate::SETTINGS_MENU_OPEN.store(true, Ordering::Relaxed);
        }
        let values: Vec<String> = ITEMS.iter().map(|i| get(i.var)).collect();
        let mut menu = Menu { started: values.clone(), values, at: 0, note: String::new(), changed: true, buffers: None, failed: false, window, presets: Presets::default(), generating: false };
        menu.refresh();
        menu
    }

    /// What may have changed outside the menu (F3, Alt+Enter, a refusal), as it is now,
    /// not to be saved for that.
    fn refresh(&mut self) {
        let panel = if super::panel::shown().load(Ordering::Relaxed) { "" } else { "0" };
        let display = crate::display::value_of(crate::display::wanted());
        for (var, now) in [(PANEL, panel), (DISPLAY, display)] {
            if let Some(i) = ITEMS.iter().position(|x| x.var == var) {
                // A file saved by the old menu may hold "1" for the counter: left as it is.
                if var == PANEL && (self.values[i] == "0") == (now == "0") {
                    continue;
                }
                follow(&mut self.values[i], &mut self.started[i], now);
            }
        }
    }

    /// The mark after a row: whether a change of it shows now.
    fn mark(&self, item: &Item) -> &'static str {
        match item.var {
            FPS if !crate::frame::cap_live() => "FIXED",
            CAPTURE if !crate::display::is_hooked(self.window) => "N/A",
            VSYNC if self.generating => "N/A",
            _ if live(item) => "LIVE",
            _ => "RST",
        }
    }

    /// Gives the window the display mode chosen.
    fn commit_display(&mut self) {
        let mode = crate::display::mode_of(self.value(DISPLAY));
        if mode != crate::display::wanted() {
            crate::display::want(mode, self.window);
        }
    }

    fn close(&mut self) {
        self.commit_display();
        crate::SETTINGS_MENU_OPEN.store(false, Ordering::Relaxed);
    }

    fn open() -> bool {
        crate::SETTINGS_MENU_OPEN.load(Ordering::Relaxed)
    }

    /// The value of the setting `var` as the menu holds it now.
    fn value(&self, var: &str) -> &str {
        ITEMS.iter().position(|i| i.var == var).map_or("", |i| self.values[i].as_str())
    }

    /// Row `row` is left out: the picture row of the console not picked.
    fn hidden(&self, row: usize) -> bool {
        let series_s = self.value(CONSOLE) == "series-s";
        let no_presets = self.presets.lines.is_empty();
        ITEMS.get(row).is_some_and(|i| (i.var == PRESET && no_presets) || if series_s { i.var == X_RES } else { i.var == S_RES })
    }

    /// The rows shown, settings then actions.
    fn rows(&self) -> Vec<usize> {
        (0..ITEMS.len() + ACTIONS.len()).filter(|r| !self.hidden(*r)).collect()
    }

    /// The row shown `step` (+1 / -1) from the one picked, round the ends.
    fn step(&self, step: isize) -> usize {
        let rows = self.rows();
        let n = rows.len() as isize;
        match rows.iter().position(|r| *r == self.at) {
            Some(p) => rows[(p as isize + step).rem_euclid(n) as usize],
            None => rows.iter().copied().find(|r| *r > self.at).unwrap_or(rows[0]),
        }
    }

    fn lines(&self) -> Vec<String> {
        let rows = self.rows();
        let total = rows.len();
        let at = rows.iter().position(|r| *r == self.at).unwrap_or(0);
        let first = at.saturating_sub(ROWS / 2).min(total.saturating_sub(ROWS));
        let mut out = vec![
            "SETTINGS                       F1 OR ESC CLOSES".to_owned(),
            "UP/DOWN PICK  LEFT/RIGHT CHANGE  ENTER DOES IT".to_owned(),
            String::new(),
        ];
        for &row in &rows[first..(first + ROWS).min(total)] {
            let cursor = if row == self.at { '>' } else { ' ' };
            let line = if let Some(item) = ITEMS.get(row) {
                let value = &self.values[row];
                let shown = index_of(item, value).map_or_else(|| printable(value), |i| item.values[i].1.to_owned());
                let star = if *value != self.started[row] { "*" } else { "" };
                let shown: String = shown.chars().take(VALUE).collect();
                format!("{cursor} {:<LABEL$} < {shown} > {}{star}", item.label, self.mark(item))
            } else {
                format!("{cursor} {}", ACTIONS[row - ITEMS.len()])
            };
            out.push(line.chars().take(COLUMNS as usize).collect());
        }
        while out.len() < 3 + ROWS {
            out.push(String::new());
        }
        out.push(String::new());
        out.push(if self.note.is_empty() { "LIVE: APPLIES NOW.  RST: AT THE NEXT START".to_owned() } else { self.note.clone() });
        out
    }

    /// Changes item `i` by `step` (+1 / -1) through its values.
    fn change(&mut self, i: usize, step: isize) {
        let item = &ITEMS[i];
        if item.var == PRESET {
            self.pick_preset(i, step);
            return;
        }
        let n = item.values.len() as isize;
        let now = index_of(item, &self.values[i]).map_or(-1, |x| x as isize);
        let next = if now < 0 { if step > 0 { 0 } else { n - 1 } } else { (now + step).rem_euclid(n) };
        self.values[i] = item.values[next as usize].0.to_owned();
        // The display mode waits for Enter or the menu closing: no mode change per press.
        if live(item) && item.var != DISPLAY {
            self.apply_live(i);
        }
        self.note.clear();
        self.match_series_s(item.var);
    }

    /// The next preset the file has, and its values set as if changed by hand.
    fn pick_preset(&mut self, i: usize, step: isize) {
        let there: Vec<&str> = PRESETS.into_iter().filter(|p| self.presets.has(p)).collect();
        let n = there.len() as isize;
        if n == 0 {
            return;
        }
        let next = match there.iter().position(|p| *p == self.values[i]) {
            Some(now) => (now as isize + step).rem_euclid(n),
            None if step > 0 => 0,
            None => n - 1,
        };
        let preset = there[next as usize];
        preset.clone_into(&mut self.values[i]);
        for (_, var, value) in self.presets.lines.iter().filter(|l| l.0 == preset) {
            if let Some(j) = ITEMS.iter().position(|x| x.var == var) {
                value.clone_into(&mut self.values[j]);
            }
        }
        self.match_series_s(DLSS);
        self.note = match self.presets.suggested.as_str() {
            "" => String::new(),
            s => format!("SUGGESTED FOR THIS PC: {}. RESTART TO APPLY", s.to_ascii_uppercase()),
        };
    }

    /// On Series S the scene's size and DLSS's mode are one choice: a change of either
    /// (`changed`) sets the other. DLSS off is the game's 720, and 720 picked leaves it off.
    fn match_series_s(&mut self, changed: &str) {
        let (Some(dlss), Some(res)) = (ITEMS.iter().position(|i| i.var == DLSS), ITEMS.iter().position(|i| i.var == S_RES)) else {
            return;
        };
        if self.value(CONSOLE) != "series-s" {
            return;
        }
        let off = matches!(self.values[dlss].as_str(), "" | "off");
        if changed == DLSS {
            let size = S_MODES.iter().find(|(_, m)| *m == self.values[dlss]).map_or("720", |(s, _)| *s);
            size.clone_into(&mut self.values[res]);
        } else if changed == S_RES
            && !(off && self.values[res] == "720")
            && let Some((_, mode)) = S_MODES.iter().find(|(s, _)| *s == self.values[res])
        {
            (*mode).clone_into(&mut self.values[dlss]);
        }
    }

    /// A setting the build reads at each use: changed in this run's environment at once.
    fn apply_live(&self, i: usize) {
        let (var, value) = (ITEMS[i].var, &self.values[i]);
        // SAFETY: the variables changed here are read by this build with
        // std::env::var at each use; Windows' environment block is locked by
        // the process heap's routines, and std holds its own lock.
        unsafe {
            if value.is_empty() {
                std::env::remove_var(var);
            } else {
                std::env::set_var(var, value);
            }
        }
        match var {
            // Off (0) or the frames shown for each one rendered, from the next present on.
            "VICTORY_MENU_FRAMEGEN" => crate::streamline::set_framegen(value.parse().unwrap_or(0)),
            "VICTORY_PANEL" => super::panel::shown().store(value != "0", Ordering::Relaxed),
            FPS => crate::frame::set_cap(value.parse().unwrap_or(0)),
            VSYNC => crate::display::vsync().store(value == "1", Ordering::Relaxed),
            // The window's thread takes or lets go of the cursor.
            CAPTURE => crate::display::request(self.window),
            _ => {}
        }
    }

    /// Writes the changed values over those in the settings file.
    fn save(&mut self) -> bool {
        let Some(path) = settings_file() else {
            self.note = "NO FOLDER FOR THE SETTINGS FILE".to_owned();
            return false;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let changed: Vec<(&str, &str)> = ITEMS
            .iter()
            .enumerate()
            .filter(|&(i, item)| item.var != PRESET && self.values[i] != self.started[i])
            .map(|(i, item)| (item.var, self.values[i].as_str()))
            .collect();
        match write_settings(&path, &changed) {
            Ok(()) => {
                tracing::info!(path = %path.display(), "settings menu: saved");
                self.started = self.values.clone();
                self.note = if std::env::var_os("VICTORY_MENU_FILE").is_some() {
                    "SAVED. APPLIES AT THE NEXT START"
                } else {
                    // Started some other way (a script, another launcher): the file `victory play`
                    // reads at every start, which this start did not.
                    "SAVED. APPLIES WHEN VICTORY.EXE STARTS THE GAME"
                }
                .to_owned();
                true
            }
            Err(e) => {
                tracing::warn!(error = %e, "settings menu: not saved");
                self.note = "COULD NOT SAVE THE SETTINGS FILE".to_owned();
                false
            }
        }
    }

    /// Starts the launcher again in a new console, a few seconds on. True: it started, and the
    /// presenter ends this run ([`end_now`]) once it has given the screen back.
    pub(super) fn restart(&mut self) -> bool {
        use std::os::windows::process::CommandExt;
        let Some(play) = std::env::var_os("VICTORY_MENU_PLAY") else {
            self.note = "SAVED. START THE LAUNCHER AGAIN YOURSELF".to_owned();
            return false;
        };
        let args = get("VICTORY_MENU_ARGS");
        let command = format!("Start-Sleep 3; & {} {args}", quoted(&play.to_string_lossy()));
        const CREATE_NEW_CONSOLE: u32 = 0x10;
        match std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &command])
            .creation_flags(CREATE_NEW_CONSOLE)
            .spawn()
        {
            Ok(_) => {
                tracing::info!(command, "settings menu: restarting");
                true
            }
            Err(e) => {
                tracing::warn!(error = %e, "settings menu: restart failed");
                self.note = "SAVED, BUT THE RESTART FAILED".to_owned();
                false
            }
        }
    }

    /// Removes the settings file: the launcher's own settings at the next start.
    fn reset(&mut self) {
        if let Some(path) = settings_file() {
            let _ = std::fs::remove_file(path);
        }
        self.note = "RESET. PLAY DEFAULTS AT THE NEXT START".to_owned();
    }

    /// Changes a setting and saves it at once: many players changed settings and closed the
    /// menu without the save lines, and lost them. The save lines stay (and restart, preload).
    fn change_and_save(&mut self, i: usize, step: isize) {
        self.change(i, step);
        let mark = self.mark(&ITEMS[i]);
        let said = self.note.clone();
        if !self.save() {
            return;
        }
        // The preset's own line stays.
        if ITEMS[i].var == PRESET && !said.is_empty() {
            self.note = said;
            return;
        }
        let note = match mark {
            "LIVE" if ITEMS[i].var == DISPLAY => "SAVED. ENTER OR CLOSE SWITCHES",
            "LIVE" => "SAVED. ON NOW",
            "FIXED" => "SAVED. FIXED BY THE INTERVAL SWITCH FOR NOW",
            "N/A" if ITEMS[i].var == VSYNC => "SAVED. VSYNC IS OFF WHILE FRAME GENERATION IS ON",
            "N/A" => "SAVED. MOUSE CAPTURE NEEDS A TITLE WINDOW",
            _ => return,
        };
        self.note = note.to_owned();
    }

    /// A frame was presented, with frame generation in force or not (`generating`, as the
    /// presenter read it for this present): the keys pressed since the last one. True: restart
    /// now (the presenter then calls [`Self::restart`]).
    pub(super) fn frame(&mut self, generating: bool) -> bool {
        self.follow_generation(generating);
        if let Some(why) = crate::display::take_refusal() {
            if let Some(i) = ITEMS.iter().position(|x| x.var == DISPLAY) {
                crate::display::value_of(crate::display::wanted()).clone_into(&mut self.values[i]);
            }
            // A save that fails says so instead.
            if self.save() {
                self.note = why.to_owned();
            }
            self.changed = true;
        }
        let pressed = std::mem::take(&mut *keys().lock().unwrap_or_else(|e| e.into_inner()));
        if pressed.is_empty() {
            return false;
        }
        let display = ITEMS.iter().position(|i| i.var == DISPLAY);
        let mut restart = false;
        for vk in pressed {
            let open = Self::open();
            if vk == VK_F3 {
                super::panel::shown().fetch_xor(true, Ordering::Relaxed);
                continue;
            }
            if vk == ALT_ENTER {
                use crate::display::{BORDERLESS, WINDOWED, wanted, want};
                want(if wanted() == WINDOWED { BORDERLESS } else { WINDOWED }, self.window);
                if let Some(i) = display {
                    crate::display::value_of(wanted()).clone_into(&mut self.values[i]);
                    self.save();
                }
                self.changed = true;
                continue;
            }
            if vk == VK_F1 || (open && vk == VK_ESCAPE) {
                if open {
                    // Cleared on closing only: a refusal that came while closed is read on opening.
                    self.note.clear();
                    self.close();
                } else if vk == VK_F1 {
                    self.refresh();
                    // Read on opening only: nothing is read from disk at the start.
                    self.presets = Presets::read();
                    crate::SETTINGS_MENU_OPEN.store(true, Ordering::Relaxed);
                }
                self.changed = true;
                continue;
            }
            if !open {
                continue;
            }
            match vk {
                VK_UP => self.at = self.step(-1),
                VK_DOWN => self.at = self.step(1),
                VK_LEFT if self.at < ITEMS.len() => self.change_and_save(self.at, -1),
                VK_RIGHT if self.at < ITEMS.len() => self.change_and_save(self.at, 1),
                VK_RETURN if Some(self.at) == display => {
                    self.commit_display();
                    self.note.clear();
                }
                VK_RETURN if self.at < ITEMS.len() => self.change_and_save(self.at, 1),
                VK_RETURN => match self.at - ITEMS.len() {
                    0 => restart = self.save(),
                    1 => {
                        self.save();
                    }
                    2 => self.reset(),
                    _ => self.close(),
                },
                _ => {}
            }
            self.changed = true;
        }
        restart
    }

    /// The VSYNC row's mark follows frame generation: redrawn when it changes.
    fn follow_generation(&mut self, generating: bool) {
        if generating != self.generating {
            self.generating = generating;
            self.changed = true;
        }
    }

    /// Records the copy of the box onto `back` (in the copy-destination state).
    pub(super) fn draw(&mut self, host: &Host, list: &HostList, back: &ID3D12Resource, (width, height): (u32, u32), format: DXGI_FORMAT) {
        if self.failed || !Self::open() {
            return;
        }
        // Our own copies are not part of a recorded frame (the recorder is in diagnostics builds).
        #[cfg(feature = "diagnostics")]
        let _ours = crate::replay::record::unrecorded();
        let scale = (height / 540).max(1);
        if self.buffers.as_ref().is_none_or(|b| (b.format, b.scale) != (format, scale)) {
            // shortcut: the old set is kept, never freed, as the card may still read it; this happens only when the
            // scale or the format changes. Free it behind a confirmed fence if that ever comes often.
            std::mem::forget(self.buffers.take());
            self.buffers = Buffers::new(host, format, scale);
            self.failed = self.buffers.is_none();
            self.changed = true;
        }
        let lines = if self.changed { Some(self.lines()) } else { None };
        let Some(buffers) = &mut self.buffers else { return };
        if let Some(lines) = lines {
            self.changed = false;
            buffers.write(&lines);
        }
        // The box in the middle.
        let (w, h) = size(scale);
        let (w, h) = (w.min(width), h.min(height));
        let (x, y) = ((width - w) / 2, (height - h) / 2);
        let list = &list.list;
        // SAFETY: an open list and live resources; the box lies within both.
        unsafe {
            if std::mem::take(&mut buffers.fresh) {
                if std::mem::replace(&mut buffers.used, true) {
                    list.ResourceBarrier(&[transition(&buffers.card, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST)]);
                }
                list.CopyResource(&buffers.card, &buffers.uploads[buffers.turn].0);
                list.ResourceBarrier(&[transition(&buffers.card, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            }
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&buffers.card),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: size(scale).0, Height: size(scale).1, Depth: 1, RowPitch: buffers.pitch },
                    },
                },
            };
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(back),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let part = D3D12_BOX { left: 0, top: 0, front: 0, right: w, bottom: h, back: 1 };
            list.CopyTextureRegion(&to, x, y, 0, &from, Some(&part));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quoted_text_ends_where_it_should() {
        assert_eq!(quoted(r"C:\it's\$x;"), r"'C:\it''s\$x;'");
        assert_eq!(quoted("a\u{2018}b\u{2019}c\u{201a}d\u{201b}"), "'a\u{2018}\u{2018}b\u{2019}\u{2019}c\u{201a}\u{201a}d\u{201b}\u{201b}'");
    }

    #[test]
    fn a_change_is_saved_at_once_however_the_game_was_started() {
        let home = std::env::temp_dir().join(format!("victory-menu-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        // SAFETY: no other test in this crate reads these two.
        unsafe {
            std::env::remove_var("VICTORY_MENU_FILE");
            std::env::set_var("VICTORY_HOME", &home);
        }
        let mut menu = Menu { values: ITEMS.iter().map(|_| String::new()).collect(), started: Vec::new(), at: 0, note: String::new(), changed: false, buffers: None, failed: false, window: 0, presets: Presets::default(), generating: false };
        menu.started = menu.values.clone();
        let dlss = ITEMS.iter().position(|i| i.var == "VICTORY_MENU_DLSS").expect("in the menu");
        menu.change_and_save(dlss, 1);
        let text = std::fs::read_to_string(home.join("victory-settings.txt")).expect("saved without a save line");
        assert!(text.contains("VICTORY_MENU_DLSS=quality"), "{text}");
        assert_eq!(menu.note, "SAVED. APPLIES WHEN VICTORY.EXE STARTS THE GAME");
        // Every note fits the box and has its letters.
        for note in [menu.note.as_str(), "SAVED. ON NOW", "SAVED. APPLIES AT THE NEXT START", "NO FOLDER FOR THE SETTINGS FILE"] {
            assert!(note.len() <= COLUMNS as usize, "{note}");
            assert!(note.bytes().all(|c| glyph(c) != glyph(b'#')), "{note}");
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn every_line_fits_and_every_character_has_a_picture() {
        let mut menu = Menu { values: ITEMS.iter().map(|_| String::new()).collect(), started: Vec::new(), at: 0, note: String::new(), changed: false, buffers: None, failed: false, window: 0, presets: Presets::default(), generating: false };
        menu.started = menu.values.clone();
        for at in 0..ITEMS.len() + ACTIONS.len() {
            menu.at = at;
            for line in menu.lines() {
                assert!(line.len() <= COLUMNS as usize, "{line}");
                for c in line.bytes() {
                    assert_ne!(glyph(c.to_ascii_uppercase()), glyph(b'#'), "{line}: {}", c as char);
                }
            }
        }
    }

    #[test]
    fn the_picture_line_is_the_consoles() {
        let mut menu = Menu { values: ITEMS.iter().map(|_| String::new()).collect(), started: Vec::new(), at: 0, note: String::new(), changed: false, buffers: None, failed: false, window: 0, presets: Presets::default(), generating: false };
        menu.started = menu.values.clone();
        let at = |var: &str| ITEMS.iter().position(|i| i.var == var).expect("in the menu");
        let (console, rt, x, s, dlss) = (at(CONSOLE), at("VICTORY_MENU_RT"), at(X_RES), at(S_RES), at(DLSS));
        let shown = |menu: &Menu, label: &str| menu.lines().iter().any(|l| l.contains(label));
        "series-x".clone_into(&mut menu.values[console]);
        assert!(shown(&menu, "SERIES X PICTURE") && !shown(&menu, "SERIES S PICTURE"));
        // down from the ray tracing line: the Series X line, never the hidden one
        menu.at = rt;
        assert_eq!(menu.step(1), x);
        assert!(!menu.rows().contains(&s));
        "series-s".clone_into(&mut menu.values[console]);
        assert!(shown(&menu, "SERIES S PICTURE") && !shown(&menu, "SERIES X PICTURE"));
        assert_eq!(menu.step(1), s);
        assert_eq!(menu.step(-1), console);
        // the size and DLSS's mode follow each other on Series S
        "quality".clone_into(&mut menu.values[dlss]);
        "720".clone_into(&mut menu.values[s]);
        menu.change(s, 1);
        assert_eq!((menu.values[s].as_str(), menu.values[dlss].as_str()), ("626", "balanced"));
        menu.change(s, 1);
        assert_eq!((menu.values[s].as_str(), menu.values[dlss].as_str()), ("540", "performance"));
        "off".clone_into(&mut menu.values[dlss]);
        menu.change(dlss, -1);
        assert_eq!((menu.values[s].as_str(), menu.values[dlss].as_str()), ("1080", "dlaa"));
        "off".clone_into(&mut menu.values[dlss]);
        "626".clone_into(&mut menu.values[s]);
        menu.change(s, -1);
        assert_eq!((menu.values[s].as_str(), menu.values[dlss].as_str()), ("720", "off"));
        menu.change(s, 2);
        assert_eq!((menu.values[s].as_str(), menu.values[dlss].as_str()), ("540", "performance"));
    }

    #[test]
    fn an_unreadable_settings_file_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("victory-settings.txt");
        // Not there yet: made.
        write_settings(&path, &[("VICTORY_A", "1")]).unwrap();
        write_settings(&path, &[("VICTORY_B", "2")]).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("VICTORY_A=1") && text.contains("VICTORY_B=2"), "{text}");
        // A byte order mark before the first line: that line is kept.
        std::fs::write(&path, "\u{feff}VICTORY_THIN=0\r\n").unwrap();
        write_settings(&path, &[("VICTORY_B", "2")]).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("VICTORY_THIN=0") && text.contains("VICTORY_B=2"), "{text}");
        // A read that fails for another reason than a missing file (here: not text).
        let held = b"VICTORY_A=1\r\n\xff\r\n";
        std::fs::write(&path, held).unwrap();
        assert!(write_settings(&path, &[("VICTORY_B", "3")]).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), held);
    }

    #[test]
    fn an_unsaved_change_stays_one_to_save() {
        let (mut value, mut started) = ("1".to_owned(), "1".to_owned());
        follow(&mut value, &mut started, "exclusive");
        assert_eq!((value.as_str(), started.as_str()), ("exclusive", "exclusive"));
        value = String::new();
        follow(&mut value, &mut started, "1");
        assert_eq!((value.as_str(), started.as_str()), ("1", "exclusive"));
    }

    #[test]
    fn a_temp_file_in_the_way_fails_the_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("victory-settings.txt");
        let partial = dir.path().join(format!("victory-settings.txt.{}.partial", std::process::id()));
        std::fs::write(&path, "VICTORY_A=1\r\n").unwrap();
        std::fs::write(&partial, "theirs").unwrap();
        assert!(write_settings(&path, &[("VICTORY_B", "2")]).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "VICTORY_A=1\r\n");
        assert_eq!(std::fs::read_to_string(&partial).unwrap(), "theirs");
    }

    #[test]
    fn the_mark_is_never_cut_off() {
        let mut menu = Menu { values: ITEMS.iter().map(|_| String::new()).collect(), started: Vec::new(), at: 0, note: String::new(), changed: false, buffers: None, failed: false, window: 0, presets: Presets::default(), generating: false };
        menu.started = menu.values.clone();
        for (i, item) in ITEMS.iter().enumerate() {
            let long = "X".repeat(80);
            for value in item.values.iter().map(|(v, _)| *v).chain([long.as_str()]) {
                menu.at = i;
                value.clone_into(&mut menu.values[i]);
                if item.var == S_RES {
                    let console = ITEMS.iter().position(|x| x.var == CONSOLE).expect("in the menu");
                    "series-s".clone_into(&mut menu.values[console]);
                }
                // Changed from the start: the widest mark.
                let Some(line) = menu.lines().into_iter().find(|l| l.starts_with('>')) else { continue };
                let tail = format!("> {}{}", menu.mark(item), if value == menu.started[i] { "" } else { "*" });
                assert!(line.ends_with(&tail), "{line}");
            }
            menu.values[i].clear();
        }
    }

    #[test]
    fn the_scripted_keys_are_read_in_time_order() {
        let keys = scripted("5:enter, 2:F1,x:up,3:nothing,4:altenter,4.5:f3");
        assert_eq!(keys.iter().map(|k| k.1).collect::<Vec<_>>(), [VK_F1, ALT_ENTER, VK_F3, VK_RETURN]);
    }

    #[test]
    fn a_preset_fills_only_the_listed_rows_and_values() {
        let mut menu = Menu { values: ITEMS.iter().map(|_| String::new()).collect(), started: Vec::new(), at: 0, note: String::new(), changed: false, buffers: None, failed: false, window: 0, presets: Presets::default(), generating: false };
        menu.started = menu.values.clone();
        let at = |var: &str| ITEMS.iter().position(|i| i.var == var).expect("in the menu");
        assert!(!menu.rows().contains(&at(PRESET)), "hidden without a file");
        menu.presets = Presets::parse(
            "balanced.VICTORY_MENU_FSR=balanced\nbalanced.VICTORY_MENU_RT=maybe\nbalanced.VICTORY_RELAY=0\nsuggested=balanced\nultra.VICTORY_MENU_RT=on\n",
        );
        assert!(menu.rows().contains(&at(PRESET)));
        menu.change(at(PRESET), 1);
        assert_eq!(menu.values[at(PRESET)], "balanced", "the only one in the file");
        assert_eq!(menu.values[at("VICTORY_MENU_FSR")], "balanced");
        assert_eq!((menu.values[at("VICTORY_MENU_RT")].as_str(), menu.values[at("VICTORY_RELAY")].as_str()), ("", ""));
        assert!(menu.note.len() <= COLUMNS as usize && menu.note.contains("BALANCED"), "{}", menu.note);
    }

    #[test]
    fn values_cycle_both_ways() {
        let mut menu = Menu { values: ITEMS.iter().map(|i| i.values[0].0.to_owned()).collect(), started: Vec::new(), at: 0, note: String::new(), changed: false, buffers: None, failed: false, window: 0, presets: Presets::default(), generating: false };
        menu.started = menu.values.clone();
        let n = ITEMS[0].values.len();
        for _ in 0..n {
            menu.change(0, 1);
        }
        assert_eq!(menu.values[0], ITEMS[0].values[0].0);
        menu.change(0, -1);
        assert_eq!(menu.values[0], ITEMS[0].values[n - 1].0);
    }

    #[test]
    fn listing_has_every_item_in_whole_pairs() {
        let text = listing();
        assert_eq!(text.lines().count(), ITEMS.len());
        for (line, item) in text.lines().zip(ITEMS) {
            let fields: Vec<&str> = line.split('\t').collect();
            assert_eq!((fields[0], fields[1]), (item.var, item.label));
            assert_eq!(fields.len(), 2 + 2 * item.values.len(), "{line}");
        }
    }

    #[test]
    fn launcher_presets_fill_the_menus_rows() {
        // The launcher's Settings page fills a preset's rows by its own list: it has to be this one.
        let launcher = include_str!("../../../../scripts/launcher.ps1");
        let line = launcher.lines().find(|l| l.starts_with("$presetKeys = ")).expect("no $presetKeys line in scripts/launcher.ps1");
        let keys: Vec<&str> = line.split('\'').skip(1).step_by(2).collect();
        assert_eq!(keys, PRESET_KEYS);
    }

    /// DISP-04: the VSYNC row says N/A while frame generation is in force, as the presenter
    /// says it for each present, and the box is drawn again when that changes.
    #[test]
    fn the_vsync_mark_follows_frame_generation() {
        let mut menu = Menu { values: ITEMS.iter().map(|_| String::new()).collect(), started: Vec::new(), at: 0, note: String::new(), changed: false, buffers: None, failed: false, window: 0, presets: Presets::default(), generating: false };
        menu.started = menu.values.clone();
        let vsync = ITEMS.iter().find(|i| i.var == VSYNC).expect("in the menu");
        assert_ne!(menu.mark(vsync), "N/A");
        assert!(!menu.frame(true));
        assert!(menu.changed, "redrawn when generation starts");
        assert_eq!(menu.mark(vsync), "N/A");
        menu.changed = false;
        assert!(!menu.frame(true));
        assert!(!menu.changed, "not redrawn while nothing changes");
        assert!(!menu.frame(false));
        assert!(menu.changed, "redrawn when generation stops");
        assert_ne!(menu.mark(vsync), "N/A");
    }

    /// DISP-07: a value the menu does not know, of characters wider than a byte, keeps the row
    /// inside the box's cells with its mark, and draws `?` for each of them.
    #[test]
    fn a_multibyte_value_keeps_the_mark_in_the_box() {
        let mut menu = Menu { values: ITEMS.iter().map(|_| String::new()).collect(), started: Vec::new(), at: 0, note: String::new(), changed: false, buffers: None, failed: false, window: 0, presets: Presets::default(), generating: false };
        menu.started = menu.values.clone();
        let row = ITEMS.iter().position(|i| index_of(i, "\u{00e9}\u{4e2d}").is_none()).expect("a row without that value");
        menu.values[row] = "\u{00e9}\u{4e2d}".repeat(20);
        menu.at = row;
        let line = menu.lines().into_iter().find(|l| l.contains(ITEMS[row].label)).expect("the row is shown");
        assert!(line.is_ascii(), "{line}");
        assert!(line.len() <= COLUMNS as usize, "{line}");
        assert!(line.contains('?'), "{line}");
        assert_ne!(glyph(b'?'), glyph(b'#'), "? has a picture");
        let mark = menu.mark(&ITEMS[row]);
        assert!(line.trim_end_matches('*').ends_with(mark), "{line}");
        assert_eq!(printable("a\u{e9} b~"), "A? B~");
    }
}
