//! The FPS counter: the run's numbers on the picture, in every build, shown
//! from the start (`VICTORY_PANEL=0`: hidden; F3 or the settings menu shows
//! and hides it while our window has the focus). Since 2026-12-05 a small box
//! (the user's wish: one counter, no key to press) in place of the frame-rate
//! line and the big panel: frame rate, frame times and a graph of them, the
//! lows over three minutes, stutters, pipelines, streaming, the card and
//! memory (below, "The panel's picture"). Made again four times a second; a
//! frame itself only copies the box out of a buffer in the card's memory. Its
//! own time goes to the log once a minute. Copied onto the swap chain's
//! buffer, behind the title's picture: saved frames and the frame recorder
//! see the title's own.

use std::collections::VecDeque;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_F3};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

#[cfg(test)]
use super::font::{colours, glyph};
use super::{Host, HostList, transition};


/// A character's dots, and with the space beside and below it.
const GLYPH: (u32, u32) = (5, 7);
#[cfg(test)]
const CELL: (u32, u32) = (6, 9);
/// Characters in a line, lines, and the box's rim in dots.
#[cfg(test)]
const COLUMNS: u32 = 40;
#[cfg(test)]
const LINES: u32 = 10;
#[cfg(test)]
const RIM: u32 = 3;

fn asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| on_unless_0(std::env::var_os("VICTORY_PANEL").as_deref()))
}

/// The counter's setting: shown unless it is `0`.
fn on_unless_0(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_none_or(|v| v != "0")
}

/// Whether it is shown now.
pub(super) fn shown() -> &'static AtomicBool {
    static SHOWN: OnceLock<AtomicBool> = OnceLock::new();
    SHOWN.get_or_init(|| AtomicBool::new(asked()))
}

/// F3 was pressed since the last call, with one of our windows in front.
fn pressed() -> bool {
    static DOWN: AtomicBool = AtomicBool::new(false);
    // SAFETY: a plain query.
    let down = unsafe { GetAsyncKeyState(i32::from(VK_F3)) } < 0;
    if DOWN.swap(down, Ordering::Relaxed) || !down {
        return false;
    }
    let mut process = 0;
    // SAFETY: plain queries; room for the answer.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut process) };
    process == std::process::id()
}

/// The box's size in pixels, a dot being `scale` of them each way. (The plain box of
/// letters: in this tree, with no start notice, only its test paints one.)
#[cfg(test)]
const fn size(scale: u32) -> (u32, u32) {
    ((COLUMNS * CELL.0 + 2 * RIM) * scale, (LINES * CELL.1 + 2 * RIM) * scale)
}

/// Whether a dot of the picture of `lines` is white.
#[cfg(test)]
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

/// The box as rows of `pitch` bytes.
#[cfg(test)]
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

/// The counters read for it, each a total since the start that only grows: the submitting thread's time worked in
/// stretches already ended (us), the card idle with nothing of ours queued (us), the copy back's time (us), the draws
/// dropped, the draws run.
#[derive(Clone, Copy, Default)]
struct Counters([u64; COUNTERS]);

const COUNTERS: usize = 5;

impl Counters {
    fn now() -> Counters {
        use super::{CARD_CLOCK_US, COPY_BACK, LINE_TAKEN, so_far};
        Counters([
            // (Not `worked()`: its two reads can straddle the end of a stretch.)
            super::WORKING[0].load(Ordering::Relaxed),
            so_far(&LINE_TAKEN[0], &CARD_CLOCK_US[0]),
            so_far(&LINE_TAKEN[1], &COPY_BACK[0]),
            crate::draw::dropped_now(),
            crate::draw::drawn(),
        ])
    }

    /// What came since `before`, per frame.
    fn since(self, before: Counters, frames: f64) -> [f64; COUNTERS] {
        std::array::from_fn(|i| self.0[i].saturating_sub(before.0[i]) as f64 / frames)
    }
}

/// The process's memory in bytes: in physical memory, and committed
/// (private bytes).
fn process_memory() -> (u64, u64) {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: our own process and a sized structure.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    (c.WorkingSetSize as u64, c.PagefileUsage as u64)
}

// ---- The panel's picture (2026-11-29): the HUD of Biskwit/VIctory-reloaded be395180 (host/panel.rs; VIctory's
// panel as restyled by beloooo 626562bd, GPU load from Windows' engine counters 3d2ef51c, GPL-3.0-or-later as
// this), ported onto this tree's counters, with more: the lows over three minutes, stutters, pipelines and
// streaming. Made small on 2026-12-05 (384 x 235 dots in place of 560 x 470). ----

mod gpu_load;

/// How often the picture is made again.
const HUD_EVERY: Duration = Duration::from_millis(250);
/// The picture's size in dots (doubled at 4K).
const HUD_W: u32 = 384;
const HUD_H: u32 = 235;
/// Frames in the frame-time graph: two dots each.
const HISTORY: usize = 180;
/// The graph's top and height; the lines under it, the first's top and the step between them.
const GRAPH: (u32, u32) = (55, 34);
const ROWS: (u32, u32) = (94, 17);
/// How long frames are kept for the lows and the stutters.
const LONG: Duration = Duration::from_secs(180);
/// Uploads written in turn: at four a second, each is the card's again two seconds later.
const HUD_UPLOADS: usize = 8;
const FRAME_BUDGET_MS: f32 = 1000.0 / 30.0;

const BG: [u8; 3] = [24, 20, 36];
const HEADER_BG: [u8; 3] = [37, 28, 48];
const BORDER: [u8; 3] = [82, 69, 96];
const GRAPH_BG: [u8; 3] = [18, 15, 29];
const GRAPH_TARGET: [u8; 3] = [165, 145, 194];
const GRAPH_FILL: [u8; 3] = [73, 57, 87];
const PINK: [u8; 3] = [250, 165, 212];
const LILAC: [u8; 3] = [209, 186, 248];
const BLUE: [u8; 3] = [151, 211, 255];
const FG_MINT: [u8; 3] = [134, 255, 170];
const AMBER: [u8; 3] = [255, 194, 106];
const RED: [u8; 3] = [255, 130, 140];
const WHITE: [u8; 3] = [255, 248, 245];
const MUTED: [u8; 3] = [205, 193, 215];

/// Pink, lilac and blue from oldest to newest.
fn accent(position: u32, last: u32) -> [u8; 3] {
    let last = last.max(1);
    let t = 2 * position.min(last);
    let (from, to, t) = if t <= last { (PINK, LILAC, t) } else { (LILAC, BLUE, t - last) };
    std::array::from_fn(|i| ((u32::from(from[i]) * (last - t) + u32::from(to[i]) * t) / last) as u8)
}

/// Seven rows of five dots, the leftmost the highest bit.
#[rustfmt::skip]
const fn hud_glyph(c: u8) -> [u8; 7] {
    match c {
        b'0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        b'1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        b'2' => [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
        b'3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
        b'4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        b'5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        b'6' => [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
        b'7' => [0b11111, 0b00001, 0b00010, 0b00010, 0b00100, 0b00100, 0b00100],
        b'8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        b'9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
        b'A' => [0b00100, 0b01010, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001],
        b'B' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110],
        b'C' => [0b01111, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b01111],
        b'D' => [0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110],
        b'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        b'F' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000],
        b'G' => [0b01111, 0b10000, 0b10000, 0b10011, 0b10001, 0b10001, 0b01111],
        b'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        b'I' => [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        b'J' => [0b00111, 0b00010, 0b00010, 0b00010, 0b00010, 0b10010, 0b01100],
        b'K' => [0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001],
        b'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        b'M' => [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001],
        b'N' => [0b10001, 0b11001, 0b11001, 0b10101, 0b10011, 0b10011, 0b10001],
        b'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        b'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        b'Q' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101],
        b'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
        b'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
        b'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        b'U' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        b'V' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100],
        b'W' => [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001],
        b'X' => [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001],
        b'Y' => [0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100],
        b'Z' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111],
        b'.' => [0, 0, 0, 0, 0, 0b01100, 0b01100],
        b'/' => [0b00001, 0b00010, 0b00010, 0b00100, 0b01000, 0b01000, 0b10000],
        b'-' => [0, 0, 0, 0b11111, 0, 0, 0],
        b'|' => [0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        b'%' => [0b11001, 0b11010, 0b00010, 0b00100, 0b01000, 0b01011, 0b10011],
        b':' => [0, 0b00100, 0b00100, 0, 0b00100, 0b00100, 0],
        b'>' => [0b10000, 0b01000, 0b00100, 0b00010, 0b00100, 0b01000, 0b10000],
        b'+' => [0, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0],
        b' ' => [0; 7],
        _ => [0b11111, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11111],
    }
}

/// Dots to a pixel for a picture that high: 1 up to 1440p, 2 at 4K.
fn hud_scale(height: u32) -> u32 {
    if height >= 1800 { 2 } else { 1 }
}

/// Bytes per pixel of a swap chain format.
fn bpp(format: DXGI_FORMAT) -> Option<usize> {
    match format {
        DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_R10G10B10A2_UNORM => Some(4),
        DXGI_FORMAT_R16G16B16A16_FLOAT => Some(8),
        _ => None,
    }
}

/// IEEE 754 binary16 of a value in `[0, 1]`.
fn f32_to_f16(v: f32) -> u16 {
    let bits = v.to_bits();
    let exp = ((bits >> 23) & 0xff) as i32 - 127;
    let mant = bits & 0x7f_ffff;
    if exp < -14 {
        return 0;
    }
    (((exp + 15).clamp(0, 31) as u16) << 10) | (mant >> 13) as u16
}

/// A colour in `format`'s bytes.
fn encode(format: DXGI_FORMAT, [r, g, b]: [u8; 3], dst: &mut [u8]) {
    match format {
        DXGI_FORMAT_R8G8B8A8_UNORM => dst[..4].copy_from_slice(&[r, g, b, 0xFF]),
        DXGI_FORMAT_B8G8R8A8_UNORM => dst[..4].copy_from_slice(&[b, g, r, 0xFF]),
        DXGI_FORMAT_R10G10B10A2_UNORM => {
            let c = |v: u8| (u32::from(v) * 1023 / 255) & 0x3FF;
            dst[..4].copy_from_slice(&(c(r) | (c(g) << 10) | (c(b) << 20) | (0x3 << 30)).to_le_bytes());
        }
        DXGI_FORMAT_R16G16B16A16_FLOAT => {
            let h = |c: u8| {
                let s = f32::from(c) / 255.0;
                f32_to_f16(s * s)
            };
            dst[0..2].copy_from_slice(&h(r).to_le_bytes());
            dst[2..4].copy_from_slice(&h(g).to_le_bytes());
            dst[4..6].copy_from_slice(&h(b).to_le_bytes());
            dst[6..8].copy_from_slice(&0x3C00u16.to_le_bytes());
        }
        _ => {}
    }
}

/// An RGB picture in dots.
struct Canvas {
    w: usize,
    h: usize,
    rgb: Vec<[u8; 3]>,
    /// For the tests: each piece of text lettered, its box (left, top, right, bottom) and itself.
    #[cfg(test)]
    texts: Vec<([u32; 4], String)>,
}

impl Canvas {
    fn new(w: u32, h: u32, fill: [u8; 3]) -> Canvas {
        Canvas {
            w: w as usize,
            h: h as usize,
            rgb: vec![fill; (w * h) as usize],
            #[cfg(test)]
            texts: Vec::new(),
        }
    }

    fn rect(&mut self, x: u32, y: u32, w: u32, h: u32, color: [u8; 3]) {
        let x1 = (x + w).min(self.w as u32) as usize;
        let y1 = (y + h).min(self.h as u32) as usize;
        for yy in (y as usize).min(y1)..y1 {
            self.rgb[yy * self.w + (x as usize).min(x1)..yy * self.w + x1].fill(color);
        }
    }

    /// Body text with square dots; headings taller, tighter and slanted.
    fn lettering(&mut self, mut x: u32, y: u32, (sx, sy): (u32, u32), color: [u8; 3], text: &str, display: bool) -> u32 {
        let gap = if display { (sx / 2).max(1) } else { sx };
        #[cfg(test)]
        let left = x;
        for ch in text.bytes() {
            for (row, mask) in hud_glyph(ch.to_ascii_uppercase()).into_iter().enumerate() {
                let row = row as u32;
                let lean = if display { (GLYPH.1 - 1 - row) * sx / GLYPH.1 } else { 0 };
                for col in 0..GLYPH.0 {
                    if mask & (1 << (GLYPH.0 - 1 - col)) != 0 {
                        self.rect(x + lean + col * sx, y + row * sy, sx, sy, color);
                    }
                }
            }
            x += GLYPH.0 * sx + gap;
        }
        #[cfg(test)]
        {
            let lean = if display { (GLYPH.1 - 1) * sx / GLYPH.1 } else { 0 };
            self.texts.push(([left, y, x.saturating_sub(gap) + lean, y + GLYPH.1 * sy], text.to_owned()));
        }
        x
    }

    fn text(&mut self, x: u32, y: u32, px: u32, color: [u8; 3], text: &str) -> u32 {
        self.lettering(x, y, (px, px), color, text, false)
    }

    fn text_right(&mut self, right: u32, y: u32, px: u32, color: [u8; 3], text: &str) -> u32 {
        let left = right.saturating_sub(text.len() as u32 * (GLYPH.0 + 1) * px);
        self.text(left, y, px, color, text);
        left
    }

    /// The picture at `scale` pixels a dot, as rows of `pitch` bytes of `format`.
    fn pack(&self, scale: u32, format: DXGI_FORMAT, pitch: usize) -> Vec<u8> {
        let bytes = bpp(format).unwrap_or(4);
        let s = scale as usize;
        let mut out = vec![0u8; pitch * self.h * s];
        let mut enc = [0u8; 8];
        for y in 0..self.h {
            let top = y * s * pitch;
            for x in 0..self.w {
                encode(format, self.rgb[y * self.w + x], &mut enc[..bytes]);
                for i in 0..s {
                    let at = top + (x * s + i) * bytes;
                    out[at..at + bytes].copy_from_slice(&enc[..bytes]);
                }
            }
            for i in 1..s {
                out.copy_within(top..top + pitch, top + i * pitch);
            }
        }
        out
    }
}

/// The PC's memory: used and installed (bytes).
fn system_memory() -> (u64, u64) {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: zeroed is a valid MEMORYSTATUSEX; the call fills it.
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: a sized structure.
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
        return (0, 0);
    }
    (m.ullTotalPhys.saturating_sub(m.ullAvailPhys), m.ullTotalPhys)
}

/// Each logical processor's load, from `NtQuerySystemInformation(8)`.
#[derive(Default)]
struct CpuMeter {
    prev: Vec<(i64, i64)>,
    total_pct: f32,
    cores_pct: Vec<f32>,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SysProcPerfInfo {
    idle: i64,
    kernel: i64,
    user: i64,
    dpc: i64,
    interrupt: i64,
    interrupt_count: u32,
    _pad: u32,
}

impl CpuMeter {
    fn sample(&mut self) {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
        type NtQuery = unsafe extern "system" fn(u32, *mut u8, u32, *mut u32) -> i32;
        static FN: OnceLock<Option<NtQuery>> = OnceLock::new();
        // SAFETY: ntdll's own export, with this signature.
        let query = *FN.get_or_init(|| unsafe {
            let ntdll = GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
            if ntdll.is_null() {
                return None;
            }
            let p = GetProcAddress(ntdll, c"NtQuerySystemInformation".as_ptr().cast())?;
            Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, NtQuery>(p))
        });
        let Some(query) = query else { return };
        let n = std::thread::available_parallelism().map_or(8, |n| n.get()).min(64);
        let mut buf = vec![SysProcPerfInfo::default(); n];
        let mut ret = 0u32;
        // SAFETY: SystemProcessorPerformanceInformation into a buffer of that size.
        let status = unsafe { query(8, buf.as_mut_ptr().cast(), (buf.len() * size_of::<SysProcPerfInfo>()) as u32, &mut ret) };
        if status < 0 {
            return;
        }
        let count = (ret as usize / size_of::<SysProcPerfInfo>()).min(buf.len());
        let now: Vec<(i64, i64)> = buf[..count].iter().map(|p| (p.idle, p.kernel + p.user)).collect();
        if count > 0 && self.prev.len() == count {
            self.cores_pct.clear();
            let mut sum = 0.0f32;
            for (&(pi, pt), &(ni, nt)) in self.prev.iter().zip(&now) {
                let dt = (nt - pt).max(1);
                let di = (ni - pi).clamp(0, dt);
                let busy = ((1.0 - di as f32 / dt as f32) * 100.0).clamp(0.0, 100.0);
                self.cores_pct.push(busy);
                sum += busy;
            }
            self.total_pct = sum / count as f32;
        }
        self.prev = now;
    }
}

/// What the picture shows.
struct Snapshot {
    fps: f64,
    /// Frames shown for each one rendered (1: no frame generation).
    per: u32,
    frame_ms: f64,
    gpu_ms: f64,
    gpu_pct: u32,
    gpu_measured: bool,
    submit_ms: f64,
    copy_ms: f64,
    low1_fps: f64,
    low01_fps: f64,
    longest_minute_ms: f32,
    over100: u64,
    over200: u64,
    draws: u64,
    dropped: u64,
    /// Host pipelines made since the start, and of them those seen made in the last minute.
    pipelines: u64,
    pipelines_minute: u64,
    tex_waiting: u64,
    vram_used_gb: f64,
    vram_budget_gb: f64,
    vram_shared_gb: f64,
    /// None until the processor's load was sampled twice.
    cpu_pct: Option<f32>,
    proc_ram_gb: f64,
    sys_ram_used_gb: f64,
    sys_ram_total_gb: f64,
    history_ms: Vec<f32>,
}

/// `v` in at most `width` characters: with a decimal (if `tenths`), whole, in thousands or in millions, the first
/// whose rounded text fits.
fn fit(v: f64, width: usize, tenths: bool) -> String {
    let tries = [format!("{v:.1}"), format!("{v:.0}"), format!("{:.0}K", v / 1e3), format!("{:.0}M", v / 1e6)];
    tries.into_iter().skip(usize::from(!tenths)).find(|s| s.len() <= width).unwrap_or_else(|| "MANY".to_owned())
}

/// A time, rate or size in at most four characters.
fn num(v: f64) -> String {
    fit(v, 4, true)
}

/// A count in at most five characters.
fn count(n: u64) -> String {
    fit(n as f64, 5, false)
}

/// What a growing total gained at the pictures of the last minute.
#[derive(Default)]
struct LastMinute {
    gains: VecDeque<(Instant, u64)>,
    total: Option<u64>,
}

impl LastMinute {
    /// `total` seen at `now`: the gains seen within the last minute (a gain counts from the picture that saw it).
    fn seen(&mut self, now: Instant, total: u64) -> u64 {
        let gain = total.saturating_sub(self.total.replace(total).unwrap_or(total));
        if gain > 0 {
            self.gains.push_back((now, gain));
        }
        while self.gains.front().is_some_and(|&(t, _)| now.duration_since(t) > Duration::from_secs(60)) {
            self.gains.pop_front();
        }
        self.gains.iter().map(|&(_, g)| g).sum()
    }
}

/// The last frames' times as bars, the newest at the right; the 30 fps line dashed.
fn paint_history(c: &mut Canvas, history: &[f32]) {
    let (x, (y, h), w) = (12, GRAPH, HUD_W - 24);
    let bottom = y + h - 1;
    c.rect(x, y, w, h, GRAPH_BG);
    let peak = history.iter().copied().fold(0.0f32, f32::max);
    let ceiling = if peak <= FRAME_BUDGET_MS * 2.0 {
        FRAME_BUDGET_MS * 2.0
    } else if peak <= FRAME_BUDGET_MS * 4.0 {
        FRAME_BUDGET_MS * 4.0
    } else {
        peak.min(1000.0)
    };
    let to_height = |ms: f32| ((ms / ceiling).clamp(0.0, 1.0) * (h - 2) as f32).round() as u32;
    let n = history.len().min(HISTORY);
    for (i, &ms) in history[history.len() - n..].iter().enumerate() {
        let slot = (HISTORY - n + i) as u32;
        let left = x + slot * w / HISTORY as u32;
        let right = x + (slot + 1) * w / HISTORY as u32;
        let height = to_height(ms).max(1);
        let top = bottom - height;
        c.rect(left, top, right - left, height, GRAPH_FILL);
        let color = if ms <= FRAME_BUDGET_MS {
            accent(slot, HISTORY as u32 - 1)
        } else if ms <= FRAME_BUDGET_MS * 2.0 {
            AMBER
        } else {
            RED
        };
        c.rect(left, top, right - left, height.min(2), color);
    }
    let target = bottom - to_height(FRAME_BUDGET_MS);
    for dx in (0..w).step_by(8) {
        c.rect(x + dx, target, 4, 1, GRAPH_TARGET);
    }
}

/// The stepped outline.
fn panel_frame(c: &mut Canvas) {
    const CUT: u32 = 8;
    c.rect(CUT, 0, HUD_W - 2 * CUT, 2, BORDER);
    c.rect(CUT, HUD_H - 2, HUD_W - 2 * CUT, 2, BORDER);
    c.rect(0, CUT, 2, HUD_H - 2 * CUT, BORDER);
    c.rect(HUD_W - 2, CUT, 2, HUD_H - 2 * CUT, BORDER);
    for y in (0..CUT).step_by(2) {
        let x = CUT - y - 2;
        for left in [x, HUD_W - x - 4] {
            c.rect(left, y, 4, 2, BORDER);
            c.rect(left, HUD_H - y - 2, 4, 2, BORDER);
        }
    }
}

/// Pieces of one line, each in its colour, from the left margin.
fn line(c: &mut Canvas, y: u32, pieces: &[([u8; 3], &str)]) {
    pieces.iter().fold(10, |x, &(color, text)| c.text(x, y, 2, color, text));
}

fn paint_hud(s: &Snapshot) -> Canvas {
    let mut c = Canvas::new(HUD_W, HUD_H, BG);
    c.rect(8, 2, HUD_W - 16, 30, HEADER_BG);
    c.rect(2, 8, HUD_W - 4, 24, HEADER_BG);
    for x in (12..HUD_W - 12).step_by(4) {
        c.rect(x, 3, (HUD_W - 12 - x).min(4), 2, accent(x - 12, HUD_W - 25));
    }
    panel_frame(&mut c);

    // The frame rate, the frames shown with frame generation, the frame's time.
    let pace = if s.fps >= 30.0 { PINK } else if s.fps >= 15.0 { AMBER } else { RED };
    let x = c.lettering(10, 7, (3, 3), pace, &num(s.fps), true);
    let x = c.lettering(x + 6, 7, (2, 3), MUTED, "FPS", true);
    if s.per > 1 {
        c.text(x + 12, 11, 2, FG_MINT, &format!("FG {}", num(s.fps * f64::from(s.per))));
    }
    c.text_right(HUD_W - 10, 11, 2, WHITE, &format!("{} MS", num(s.frame_ms)));
    let longest = num(f64::from(s.longest_minute_ms));
    line(&mut c, 37, &[(MUTED, &format!("1% {}  .1% {}  MAX {longest} MS", num(s.low1_fps), num(s.low01_fps)))]);

    // The last frames, where a frame's time goes, stutters, pipelines and streaming.
    paint_history(&mut c, &s.history_ms);
    let row = |i: u32| ROWS.0 + i * ROWS.1;
    let (submit, gpu, back) = (num(s.submit_ms), num(s.gpu_ms), num(s.copy_ms));
    line(&mut c, row(0), &[(LILAC, "SUBMIT "), (WHITE, &submit), (BLUE, " GPU "), (WHITE, &gpu), (AMBER, " BACK "), (WHITE, &back)]);
    let stutter = if s.over200 > 0 { RED } else if s.over100 > 0 { AMBER } else { MUTED };
    line(&mut c, row(1), &[(stutter, &format!("OVER 100/200 MS {}/{}", count(s.over100), count(s.over200)))]);
    let new = if s.pipelines_minute > 0 { AMBER } else { MUTED };
    line(&mut c, row(2), &[(new, &format!("PIPELINES {} +{}/MIN", count(s.pipelines), count(s.pipelines_minute)))]);
    let waiting = if s.tex_waiting > 2000 { AMBER } else { MUTED };
    line(&mut c, row(3), &[(waiting, &format!("TEXTURES WAITING {}", count(s.tex_waiting)))]);
    line(&mut c, row(4), &[(MUTED, &format!("DRAWS {}  DROPPED {}", count(s.draws), count(s.dropped)))]);

    // The card, the processor and memory.
    let gpu = format!("GPU {}%{}", s.gpu_pct, if s.gpu_measured { "" } else { " EST" });
    let cpu = s.cpu_pct.map_or_else(|| "  CPU N/A".to_owned(), |p| format!("  CPU {p:.0}%"));
    line(&mut c, row(5), &[(BLUE, &gpu), (LILAC, &cpu)]);
    let vram = if s.vram_budget_gb > 0.0 { format!("VRAM {}/{} GIB", num(s.vram_used_gb), num(s.vram_budget_gb)) } else { "VRAM N/A".to_owned() };
    let full = s.vram_budget_gb > 0.0 && s.vram_used_gb >= 0.92 * s.vram_budget_gb;
    line(&mut c, row(6), &[(if full { PINK } else { WHITE }, &vram), (MUTED, &format!(" SHARED {}", num(s.vram_shared_gb)))]);
    let pc = format!("PC {}/{} GIB", num(s.sys_ram_used_gb), num(s.sys_ram_total_gb));
    let pc_full = s.sys_ram_total_gb > 0.0 && s.sys_ram_used_gb >= 0.92 * s.sys_ram_total_gb;
    line(&mut c, row(7), &[(WHITE, &format!("RAM {}  ", num(s.proc_ram_gb))), (if pc_full { PINK } else { WHITE }, &pc)]);
    c
}

/// The HUD's buffers for a picture of that format and scale.
struct HudBuffers {
    format: DXGI_FORMAT,
    scale: u32,
    pitch: u32,
    uploads: Vec<(ID3D12Resource, *mut u8)>,
    card: ID3D12Resource,
    turn: usize,
    fresh: bool,
    copied: bool,
}

// SAFETY: free-threaded resources, and memory only written under the presenter's lock.
unsafe impl Send for HudBuffers {}

impl HudBuffers {
    fn new(host: &Host, format: DXGI_FORMAT, scale: u32) -> Option<HudBuffers> {
        let (width, height) = (HUD_W * scale, HUD_H * scale);
        let pitch = (width * bpp(format)? as u32).next_multiple_of(256);
        let bytes = u64::from(pitch) * u64::from(height);
        let uploads = (0..HUD_UPLOADS).map(|_| host.upload_buffer(bytes)).collect::<Option<Vec<_>>>()?;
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
        Some(HudBuffers { format, scale, pitch, uploads, card: card?, turn: 0, fresh: false, copied: false })
    }

    fn write(&mut self, snap: &Snapshot) {
        let picture = paint_hud(snap).pack(self.scale, self.format, self.pitch as usize);
        self.turn = (self.turn + 1) % HUD_UPLOADS;
        // SAFETY: a mapped upload of the picture's size; written four times a second in turn, the card read it
        // two seconds or more ago.
        unsafe { std::ptr::copy_nonoverlapping(picture.as_ptr(), self.uploads[self.turn].1, picture.len()) };
        self.fresh = true;
    }

    /// Records the copy of the picture onto `back` (of `width` x `height`, to be copied into) at its corner.
    fn copy(&mut self, list: &ID3D12GraphicsCommandList, back: &ID3D12Resource, (width, height): (u32, u32)) {
        let (w, h) = (HUD_W * self.scale, HUD_H * self.scale);
        // SAFETY: an open list and live resources; the box lies within both.
        unsafe {
            if std::mem::take(&mut self.fresh) {
                if self.copied {
                    list.ResourceBarrier(&[transition(&self.card, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST)]);
                }
                list.CopyResource(&self.card, &self.uploads[self.turn].0);
                list.ResourceBarrier(&[transition(&self.card, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                self.copied = true;
            }
            if !self.copied {
                return;
            }
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&self.card),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: self.format, Width: w, Height: h, Depth: 1, RowPitch: self.pitch },
                    },
                },
            };
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(back),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let part = D3D12_BOX { left: 0, top: 0, front: 0, right: w.min(width), bottom: h.min(height), back: 1 };
            list.CopyTextureRegion(&to, 0, 0, 0, &from, Some(&part));
        }
    }
}

/// The panel of a presenter.
pub(super) struct Panel {
    since: Instant,
    frames: u32,
    last: Instant,
    /// What this took since the last picture.
    cost: Duration,
    /// For the log: its time and frames since the minute began, and when.
    own: (Duration, u64, Instant),
    before: Counters,
    /// Hidden at the last frame (and before the first).
    hidden: bool,
    history: VecDeque<f32>,
    /// Frames of the last [`LONG`], with when they ended.
    long: VecDeque<(Instant, f32)>,
    /// Host pipelines seen made in the last minute.
    pipelines: LastMinute,
    cpu: CpuMeter,
    snap: Option<Snapshot>,
    changed: bool,
    buffers: Option<HudBuffers>,
    failed: bool,
}

impl Panel {
    pub(super) fn new() -> Panel {
        let now = Instant::now();
        Panel {
            since: now,
            frames: 0,
            last: now,
            cost: Duration::ZERO,
            own: (Duration::ZERO, 0, now),
            before: Counters::default(),
            hidden: true,
            history: VecDeque::with_capacity(HISTORY),
            long: VecDeque::new(),
            pipelines: LastMinute::default(),
            cpu: CpuMeter::default(),
            snap: None,
            changed: false,
            buffers: None,
            failed: false,
        }
    }

    /// A frame was presented. (Not shown it asks for the key's state, and no more.)
    pub(super) fn frame(&mut self) {
        if pressed() {
            shown().fetch_xor(true, Ordering::Relaxed);
        }
        let shown = shown().load(Ordering::Relaxed);
        let now = Instant::now();
        if self.seen(shown, now) {
            self.sample(now);
        }
        if shown {
            self.cost += now.elapsed();
        }
    }

    /// Counts a frame and makes a snapshot every [`HUD_EVERY`].
    fn sample(&mut self, now: Instant) {
        self.frames += 1;
        let elapsed = now - self.since;
        if elapsed < HUD_EVERY {
            return;
        }
        let Some(host) = super::host() else { return };
        self.cpu.sample();
        let frames = f64::from(self.frames.max(1));
        let counters = Counters::now();
        let c = counters.since(self.before, frames);
        self.before = counters;

        let ms = elapsed.as_secs_f64() * 1e3 / frames;
        let fps = 1e3 / ms.max(0.001);
        let idle = (c[1] / 1e3).min(ms);
        let gpu_ms = (ms - idle).max(0.0);
        let measured = gpu_load::latest(&host.device);
        let gpu_pct = measured.unwrap_or_else(|| ((gpu_ms / ms.max(0.001)) * 100.0).clamp(0.0, 100.0).round() as u32);

        // The lows over the last three minutes: the average of the slowest 1 % and 0.1 % of frames.
        while self.long.front().is_some_and(|(t, _)| now - *t > LONG) {
            self.long.pop_front();
        }
        let mut sorted: Vec<f32> = self.long.iter().map(|&(_, ms)| ms).collect();
        sorted.sort_by(|a, b| b.total_cmp(a));
        let low = |share: usize| {
            let k = (sorted.len() / share).max(1).min(sorted.len());
            let mean = sorted[..k].iter().map(|&v| f64::from(v)).sum::<f64>() / k as f64;
            if sorted.is_empty() { fps } else { 1e3 / mean.max(0.001) }
        };
        let (low1_fps, low01_fps) = (low(100), low(1000));
        let minute: Vec<f32> = self.long.iter().filter(|(t, _)| now - *t <= Duration::from_secs(60)).map(|&(_, ms)| ms).collect();

        let gb = |bytes: u64| bytes as f64 / (1u64 << 30) as f64;
        let (_, private) = process_memory();
        let [budget, used, _, shared] = host.video_memory().unwrap_or_default();
        let (sys_used, sys_total) = system_memory();
        let pipelines = crate::pipeline::made();

        self.snap = Some(Snapshot {
            fps,
            per: crate::streamline::shown_per_frame().max(1),
            frame_ms: ms,
            gpu_ms,
            gpu_pct,
            gpu_measured: measured.is_some(),
            submit_ms: c[0] / 1e3,
            copy_ms: c[2] / 1e3,
            low1_fps,
            low01_fps,
            longest_minute_ms: minute.iter().copied().fold(0.0, f32::max),
            over100: minute.iter().filter(|&&v| v >= 100.0).count() as u64,
            over200: minute.iter().filter(|&&v| v >= 200.0).count() as u64,
            draws: c[4].round() as u64,
            dropped: c[3].round() as u64,
            pipelines,
            pipelines_minute: self.pipelines.seen(now, pipelines),
            tex_waiting: crate::draw::HEAP_TEXTURES_WAITING.load(Ordering::Relaxed),
            vram_used_gb: gb(used),
            vram_budget_gb: gb(budget),
            vram_shared_gb: gb(shared),
            cpu_pct: (!self.cpu.cores_pct.is_empty()).then_some(self.cpu.total_pct),
            proc_ram_gb: gb(private),
            sys_ram_used_gb: gb(sys_used),
            sys_ram_total_gb: gb(sys_total),
            history_ms: self.history.iter().copied().collect(),
        });
        self.changed = true;

        // Its own time on this thread (the snapshots, painting, recording the copies), to the log once a minute.
        self.own.0 += self.cost;
        self.own.1 += u64::from(self.frames);
        if now - self.own.2 >= Duration::from_secs(60) {
            let (time, frames, _) = std::mem::replace(&mut self.own, (Duration::ZERO, 0, now));
            let us_per_frame = (time.as_secs_f64() * 1e6 / frames.max(1) as f64).round() as u64;
            tracing::info!(us_per_frame, frames, "fps counter's own time over the last minute");
        }
        // (This snapshot's own time goes to the next minute, through `frame`.)
        (self.since, self.frames, self.cost) = (now, 0, Duration::ZERO);
    }

    /// Its part of every presented frame: false while hidden, and on the first frame shown after a hidden one, which
    /// only starts every window again (the time since the frame before it is not known). On the others the frame's
    /// time goes to the graph and the lows.
    fn seen(&mut self, shown: bool, now: Instant) -> bool {
        if !shown {
            // Nothing old is shown again: the first picture after this is a new snapshot.
            (self.hidden, self.snap) = (true, None);
            return false;
        }
        if std::mem::take(&mut self.hidden) {
            (self.since, self.last, self.before, self.frames, self.cost) = (now, now, Counters::now(), 0, Duration::ZERO);
            self.own = (Duration::ZERO, 0, now);
            // shortcut: counts only while shown; pipelines made while hidden are in the total only. Count them at
            // the pipelines' side if that matters.
            self.pipelines = LastMinute::default();
            self.pipelines.seen(now, crate::pipeline::made());
            self.cpu.sample();
            return false;
        }
        let dt_ms = ((now - self.last).as_secs_f64() * 1e3) as f32;
        if self.history.len() == HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(dt_ms);
        self.long.push_back((now, dt_ms));
        self.last = now;
        true
    }

    /// Records the copy of the picture onto `back`, a buffer of the swap chain of that size and format in the
    /// state to be copied into.
    pub(super) fn draw(&mut self, host: &Host, list: &HostList, back: &ID3D12Resource, (width, height): (u32, u32), format: DXGI_FORMAT) {
        if !shown().load(Ordering::Relaxed) || self.failed {
            return;
        }
        let Some(snap) = &self.snap else { return };
        let began = Instant::now();
        // Not the title's: the frame recorder leaves it out.
        #[cfg(feature = "diagnostics")]
        let _ours = crate::replay::record::unrecorded();
        let scale = hud_scale(height);
        if self.buffers.as_ref().is_none_or(|b| (b.format, b.scale) != (format, scale)) {
            // shortcut: the old set (about 13 MB at 4K) is kept, never freed, as the card may still read it; this
            // happens only when the scale or the format changes. Free it behind a confirmed fence if that ever comes
            // often.
            std::mem::forget(self.buffers.take());
            self.buffers = HudBuffers::new(host, format, scale);
            self.failed = self.buffers.is_none();
            self.changed = true;
        }
        let Some(buffers) = &mut self.buffers else { return };
        if std::mem::take(&mut self.changed) {
            buffers.write(snap);
        }
        buffers.copy(&list.list, back, (width, height));
        self.cost += began.elapsed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every character the lines use has its own picture, and no two look
    /// alike.
    #[test]
    fn characters_differ() {
        let used: Vec<u8> = (b'0'..=b'9').chain(b'A'..=b'Z').chain(*b"./- ").collect();
        for (i, a) in used.iter().enumerate() {
            assert_ne!(glyph(*a), glyph(b'#'), "{} has a picture", *a as char);
            assert!(glyph(*a).iter().all(|row| row >> GLYPH.0 == 0));
            for b in &used[i + 1..] {
                assert_ne!(glyph(*a), glyph(*b), "{} {}", *a as char, *b as char);
            }
        }
    }

    #[test]
    fn a_box_is_painted() {
        let lines = vec!["I".to_owned(), " i".to_owned()];
        for scale in [1, 2, 4] {
            let (width, height) = size(scale);
            let pitch = (width * 4).next_multiple_of(256) as usize;
            let colours = colours(DXGI_FORMAT_R10G10B10A2_UNORM).unwrap();
            let picture = painted(&lines, scale, colours, pitch);
            assert_eq!(picture.len(), pitch * height as usize);
            let at = |x: u32, y: u32| &picture[y as usize * pitch + x as usize * 4..][..4];
            // The rim is black, the first letter's top row lit in its middle.
            assert_eq!(at(0, 0), colours[0]);
            assert_eq!(at((RIM + 2) * scale, RIM * scale), colours[1]);
            assert_eq!(at((RIM + 2) * scale + scale - 1, RIM * scale + scale - 1), colours[1]);
            assert_eq!(at(RIM * scale, RIM * scale), colours[0]);
            // Small letters are shown as capitals, a line and a cell on.
            assert_eq!(at((RIM + CELL.0 + 2) * scale, (RIM + CELL.1) * scale), colours[1]);
            // Nothing past a line's end.
            assert_eq!(at((RIM + CELL.0 * 2 + 2) * scale, (RIM + CELL.1) * scale), colours[0]);
        }
    }

    #[test]
    fn what_the_line_takes_counts_once() {
        use super::super::{so_far, take_for_line};
        use std::sync::atomic::AtomicU64;
        let (counter, taken) = (AtomicU64::new(2), AtomicU64::new(0));
        let before = so_far(&taken, &counter);
        // One more between the counter's look and the line's, then 4 after the line.
        counter.fetch_add(1, Ordering::Relaxed);
        assert_eq!(take_for_line(&counter, &taken), 3);
        counter.fetch_add(4, Ordering::Relaxed);
        assert_eq!(so_far(&taken, &counter) - before, 5);
    }

    #[test]
    fn a_long_frame_is_a_frame_and_hiding_starts_again() {
        let t = Instant::now();
        let at = |ms: u64| t + Duration::from_millis(ms);
        let mut p = Panel::new();
        // The first frame shown only starts the windows: a frame 200 ms later is the first one counted.
        assert!(!p.seen(true, at(0)) && p.history.is_empty());
        assert!(p.seen(true, at(200)));
        p.sample(at(200));
        assert_eq!((p.frames, at(200) - p.since), (1, Duration::from_millis(200)));
        // 700 ms right after a snapshot (no frames counted yet): a frame, and the minutes go on.
        (p.frames, p.own.1) = (0, 7);
        // Pipelines made between showing and the first snapshot count (the minute starts from the total at showing).
        let seed = p.pipelines.total.expect("the pipelines' total is taken when shown");
        assert!(p.seen(true, at(900)));
        assert!(p.history.back().is_some_and(|&ms| (ms - 700.0).abs() < 0.01), "{:?}", p.history);
        assert_eq!((p.own.1, p.pipelines.seen(at(900), seed + 40)), (7, 40));
        // Hidden for one frame of 20 ms: the old snapshot is not shown again, no frame of its own, and every window
        // starts again.
        p.snap = Some(snapshot(30.0, 1, 1.0, 1, true, 1.0));
        assert!(!p.seen(false, at(920)) && p.snap.is_none());
        assert!(!p.seen(true, at(940)));
        assert_eq!(p.history.len(), 2);
        let seed = p.pipelines.total.expect("taken again when shown again");
        assert_eq!((p.own.1, p.own.2, p.pipelines.seen(at(990), seed + 40)), (0, at(940), 40));
    }

    /// A snapshot with every time, rate and size at `v` and every count at `n`.
    fn snapshot(fps: f64, per: u32, v: f64, n: u64, sampled: bool, budget: f64) -> Snapshot {
        Snapshot {
            fps,
            per,
            frame_ms: v,
            gpu_ms: v,
            gpu_pct: 100,
            gpu_measured: false,
            submit_ms: v,
            copy_ms: v,
            low1_fps: v,
            low01_fps: v,
            longest_minute_ms: v as f32,
            over100: n,
            over200: n,
            draws: n,
            dropped: n,
            pipelines: n,
            pipelines_minute: n,
            tex_waiting: n,
            vram_used_gb: v,
            vram_budget_gb: budget,
            vram_shared_gb: v,
            cpu_pct: sampled.then_some(100.0),
            proc_ram_gb: v,
            sys_ram_used_gb: v,
            sys_ram_total_gb: v,
            history_ms: vec![1000.0; HISTORY],
        }
    }

    #[test]
    fn the_counter_fits_its_box() {
        // The widest text each format gives: four characters for a time, rate or size, five for a count.
        assert_eq!((num(9999.0).len(), count(99_999).len()), (4, 5));
        for (fps, per) in [(9999.0, 1), (9999.0, 6), (1000.0, 6)] {
            for (sampled, budget) in [(true, 9999.0), (false, 0.0)] {
                let c = paint_hud(&snapshot(fps, per, 9999.0, 99_999, sampled, budget));
                assert_eq!((c.w, c.h), (HUD_W as usize, HUD_H as usize));
                for (i, (a, text)) in c.texts.iter().enumerate() {
                    assert!(a[0] >= 10 && a[2] <= HUD_W - 10 && a[1] >= 4 && a[3] <= HUD_H - 4, "{text} at {a:?}");
                    for (b, other) in &c.texts[i + 1..] {
                        let meet = a[1] < b[3] && b[1] < a[3] && a[0] < b[2] && b[0] < a[2];
                        assert!(!meet, "{text} at {a:?} and {other} at {b:?}");
                    }
                }
                let has = |start: &str| c.texts.iter().any(|(_, t)| t.starts_with(start));
                assert!(has("RAM ") && has("PC "), "the last line is drawn");
                assert_eq!(has("FG "), per > 1);
            }
        }
    }

    #[test]
    fn the_counter_font_has_every_character() {
        let mut used: Vec<u8> = b"0123456789.KMANY".to_vec();
        for s in [snapshot(9999.0, 6, 9999.0, 99_999, false, 0.0), snapshot(21.4, 1, 12.5, 123_456, true, 15.9)] {
            used.extend(paint_hud(&s).texts.iter().flat_map(|(_, t)| t.bytes()));
        }
        used.sort_unstable();
        used.dedup();
        let fallback = hud_glyph(b'#');
        for (i, &a) in used.iter().enumerate() {
            assert_ne!(hud_glyph(a), fallback, "{} has no picture", a as char);
            for &b in &used[i + 1..] {
                assert_ne!(hud_glyph(a), hud_glyph(b), "{} {}", a as char, b as char);
            }
        }
    }

    #[test]
    fn pipelines_of_the_last_minute() {
        let start = Instant::now();
        let at = |s: f64| start + Duration::from_secs_f64(s);
        let mut m = LastMinute::default();
        let seen: Vec<u64> =
            [(0.0, 0), (20.0, 40), (50.0, 40), (70.0, 40), (79.9, 40), (80.1, 40), (90.0, 45)].iter().map(|&(s, total)| m.seen(at(s), total)).collect();
        // The burst seen at 20 s counts until 80 s.
        assert_eq!(seen, [0, 40, 40, 40, 40, 0, 5]);
        assert_eq!(LastMinute::default().seen(at(100.0), 4021), 0);
    }

    #[test]
    fn num_and_count_keep_their_width() {
        for (v, text) in [(99.94, "99.9"), (99.96, "100"), (9999.4, "9999"), (9999.6, "10K"), (999_499.0, "999K"), (999_600.0, "1M"), (1e12, "MANY")] {
            assert_eq!(num(v), text, "{v}");
        }
        for (n, text) in [(9_999, "9999"), (99_999, "99999"), (100_000, "100K"), (99_999_499, "100M"), (u64::MAX, "MANY")] {
            assert_eq!(count(n), text, "{n}");
        }
        let mut v = 0.0f64;
        while v < 1e13 {
            assert!(num(v).len() <= 4 && count(v as u64).len() <= 5, "{v}");
            v = v * 1.07 + 0.01;
        }
    }

    #[test]
    fn the_counter_is_on_unless_0() {
        use std::ffi::OsStr;
        assert!(on_unless_0(None) && on_unless_0(Some(OsStr::new(""))) && on_unless_0(Some(OsStr::new("1"))));
        assert!(!on_unless_0(Some(OsStr::new("0"))));
    }

    #[test]
    #[ignore = "writes a picture of the counter to the file VICTORY_COUNTER_PREVIEW names"]
    fn preview() {
        let Some(path) = std::env::var_os("VICTORY_COUNTER_PREVIEW") else { return };
        let history = (0..HISTORY).map(|i| if i % 45 == 44 { 140.0 } else { 38.0 + (i * 37 % 25) as f32 }).collect();
        let s = Snapshot {
            fps: 21.4,
            per: 1,
            frame_ms: 46.7,
            gpu_ms: 31.2,
            gpu_pct: 87,
            gpu_measured: true,
            submit_ms: 38.5,
            copy_ms: 12.9,
            low1_fps: 11.8,
            low01_fps: 7.4,
            longest_minute_ms: 312.0,
            over100: 18,
            over200: 2,
            draws: 8650,
            dropped: 170,
            pipelines: 4021,
            pipelines_minute: 3,
            tex_waiting: 1420,
            vram_used_gb: 13.1,
            vram_budget_gb: 15.4,
            vram_shared_gb: 2.1,
            cpu_pct: Some(34.0),
            proc_ram_gb: 9.8,
            sys_ram_used_gb: 22.4,
            sys_ram_total_gb: 31.1,
            history_ms: history,
        };
        let c = paint_hud(&s);
        let mut out = format!("P6 {} {} 255
", c.w, c.h).into_bytes();
        out.extend(c.rgb.iter().flatten());
        std::fs::write(path, out).expect("the preview is written");
    }
}
