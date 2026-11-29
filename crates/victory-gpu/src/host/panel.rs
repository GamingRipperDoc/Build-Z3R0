//! The run's numbers on the picture, in every build (`VICTORY_PANEL=1`; off
//! by default; F3 or the settings menu shows and hides it while our window
//! has the focus): since 2026-11-29 the HUD of Biskwit/VIctory-reloaded (frame
//! rates, a frame-time graph, the card, the processor's cores, memory) on this
//! tree's counters, with the lows over three minutes, the frame's parts over
//! the last minute, stutters, streaming and the session (below, "The panel's
//! picture"). Made again four times a second; a frame itself only copies the
//! box out of a buffer in the card's memory. Copied onto the swap chain's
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
    *ON.get_or_init(|| crate::switch::on("VICTORY_PANEL"))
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

/// The counters read for it. They grow, and go back to 0 with the frame-rate
/// line (right behind a look of ours).
#[derive(Clone, Copy, Default)]
struct Counters([u64; COUNTERS]);

const COUNTERS: usize = 11;

impl Counters {
    fn now() -> Counters {
        use super::{CARD_CLOCK_US, COPY_BACK, PREPARING};
        #[cfg(feature = "diagnostics")]
        let recording = crate::copystat::peek(crate::copystat::C::RecordNs);
        #[cfg(not(feature = "diagnostics"))]
        let recording = 0;
        let get = |a: &std::sync::atomic::AtomicU64| a.load(Ordering::Relaxed);
        Counters([
            super::worked(),
            get(&CARD_CLOCK_US[0]),
            get(&CARD_CLOCK_US[1]),
            get(&CARD_CLOCK_US[2]),
            get(&PREPARING[3]),
            get(&COPY_BACK[0]),
            get(&COPY_BACK[1]),
            get(&crate::shadow::CARD_STATS[0]),
            crate::draw::dropped_now(),
            recording,
            crate::draw::drawn(),
        ])
    }

    /// What came since `before`, per frame.
    fn since(self, before: Counters, frames: f64) -> [f64; COUNTERS] {
        let mut out = [0.0; COUNTERS];
        for (i, out) in out.iter_mut().enumerate() {
            let (was, is) = (before.0[i], self.0[i]);
            *out = if is >= was { is - was } else { is } as f64 / frames;
        }
        out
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
// this), ported onto this tree's counters, with more: the lows over three minutes, a graph of the frame's parts
// over the last minute, stutters, streaming, the session, and what the panel costs. ----

mod gpu_load;

/// How often the picture is made again.
const HUD_EVERY: Duration = Duration::from_millis(250);
/// The picture's size in dots (doubled at 4K).
const HUD_W: u32 = 560;
const HUD_H: u32 = 470;
/// Frames in the frame-time graph.
const HISTORY: usize = 172;
/// How long frames are kept for the lows and the stutters.
const LONG: Duration = Duration::from_secs(180);
/// Pictures in the graph of the frame's parts (a minute at four a second).
const PARTS: usize = 240;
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
}

impl Canvas {
    fn new(w: u32, h: u32, fill: [u8; 3]) -> Canvas {
        Canvas { w: w as usize, h: h as usize, rgb: vec![fill; (w * h) as usize] }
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
        x
    }

    fn text(&mut self, x: u32, y: u32, px: u32, color: [u8; 3], text: &str) -> u32 {
        self.lettering(x, y, (px, px), color, text, false)
    }

    fn heading(&mut self, x: u32, y: u32, color: [u8; 3], text: &str) {
        self.lettering(x, y, (2, 3), color, text, true);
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

/// The processor's name (CPUID), trimmed.
fn cpu_name() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| {
        let mut raw = [0u8; 48];
        for (i, leaf) in (0x8000_0002u32..=0x8000_0004).enumerate() {
            // SAFETY: the brand string leaves of CPUID, on every x86-64 processor.
            #[allow(unused_unsafe)]
            let r = unsafe { std::arch::x86_64::__cpuid(leaf) };
            for (j, v) in [r.eax, r.ebx, r.ecx, r.edx].into_iter().enumerate() {
                raw[i * 16 + j * 4..i * 16 + j * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        let s = String::from_utf8_lossy(&raw).trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_owned();
        let s = s.replace("16-Core Processor", "").replace("12-Core Processor", "").replace("8-Core Processor", "");
        s.replace("6-Core Processor", "").replace("Processor", "").split_whitespace().collect::<Vec<_>>().join(" ")
    })
}

/// The card's name (DXGI), once.
fn gpu_name(host: &Host) -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| {
        // SAFETY: a plain query of the adapter.
        let desc = host.adapter.as_ref().and_then(|a| unsafe { a.GetDesc1() }.ok());
        let name = desc
            .map(|d| {
                let end = d.Description.iter().position(|&c| c == 0).unwrap_or(d.Description.len());
                String::from_utf16_lossy(&d.Description[..end]).trim().to_owned()
            })
            .unwrap_or_default();
        if name.is_empty() { "GPU".to_owned() } else { name }
    })
}

/// The PC's memory: used and installed, committed (bytes).
fn system_memory() -> (u64, u64, u64) {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: zeroed is a valid MEMORYSTATUSEX; the call fills it.
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: a sized structure.
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
        return (0, 0, 0);
    }
    (m.ullTotalPhys.saturating_sub(m.ullAvailPhys), m.ullTotalPhys, m.ullTotalPageFile.saturating_sub(m.ullAvailPageFile))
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
    max_ms: f64,
    longest_minute_ms: f32,
    over100: usize,
    over200: usize,
    draws: u64,
    dropped: u64,
    making: u64,
    tex_waiting: u64,
    width: u32,
    height: u32,
    gpu_name: &'static str,
    vram_used_gb: f64,
    vram_budget_gb: f64,
    vram_shared_gb: f64,
    vram_rt_gb: f64,
    vram_tex_gb: f64,
    vram_oth_gb: f64,
    cpu_name: &'static str,
    cpu_pct: f32,
    cores_pct: Vec<f32>,
    proc_ram_gb: f64,
    sys_ram_used_gb: f64,
    sys_ram_total_gb: f64,
    sys_commit_gb: f64,
    history_ms: Vec<f32>,
    /// Frame, submitting thread, card busy, copying back (ms), a picture each.
    parts: Vec<[f32; 4]>,
    session_s: f64,
    session_fps: f64,
    cost_us: f64,
}

/// A big number that fits its column even at loading screens' hundreds.
fn headline(c: &mut Canvas, x: u32, value: f64, color: [u8; 3]) {
    let digits = if value < 100.0 { format!("{value:.1}") } else { format!("{value:.0}") };
    let px = (174 / (digits.len() as u32 * (GLYPH.0 + 1))).clamp(2, 5);
    c.lettering(x, 68 - GLYPH.1 * px, (px.saturating_sub(1).max(2), px), color, &digits, true);
}

/// The last frames' times as bars, the newest at the right; the 30 fps line dashed.
fn paint_history(c: &mut Canvas, history: &[f32]) {
    let (x, y, w, h) = (14, 100, 320, 52);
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

/// The frame's parts over the last minute: the frame (white), the submitting thread (lilac), the card busy
/// (blue) and copying back (amber), a dot each per picture; the 30 fps line dashed.
fn paint_parts(c: &mut Canvas, parts: &[[f32; 4]], y: u32) {
    let (x, w, h) = (14, HUD_W - 28, 52);
    let bottom = y + h - 1;
    c.rect(x, y, w, h, GRAPH_BG);
    let peak = parts.iter().map(|p| p[0]).fold(0.0f32, f32::max);
    let ceiling = if peak <= FRAME_BUDGET_MS * 2.0 { FRAME_BUDGET_MS * 2.0 } else { (peak * 1.1).min(1000.0) };
    let to_height = |ms: f32| ((ms / ceiling).clamp(0.0, 1.0) * (h - 3) as f32).round() as u32;
    let target = bottom - to_height(FRAME_BUDGET_MS);
    for dx in (0..w).step_by(8) {
        c.rect(x + dx, target, 4, 1, GRAPH_TARGET);
    }
    let n = parts.len().min(PARTS);
    for (i, p) in parts[parts.len() - n..].iter().enumerate() {
        let slot = (PARTS - n + i) as u32;
        let at = x + slot * w / PARTS as u32;
        // The frame last, over the others.
        for (k, color) in [(3, AMBER), (2, BLUE), (1, LILAC), (0, WHITE)] {
            let top = bottom.saturating_sub(to_height(p[k]) + 1);
            c.rect(at, top, 2, 2, color);
        }
    }
}

fn device_row(c: &mut Canvas, y: u32, label: &str, name: &str, load: &str, color: [u8; 3]) {
    c.heading(14, y.saturating_sub(2), color, label);
    let value_x = c.text_right(HUD_W - 12, y, 2, color, load);
    let chars = (value_x.saturating_sub(76) / 12) as usize;
    let name: String = name.chars().filter(char::is_ascii).take(chars).collect();
    c.text(66, y, 2, WHITE, &name);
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

/// The output card: raised while frame generation shows frames of its own.
fn output_card(c: &mut Canvas, generating: bool) {
    c.rect(188, 6, 178, 76, BG);
    c.rect(194, 12, 178, 76, BG);
    c.rect(188, 4, 178, 2, BORDER);
    c.rect(366, 6, 3, 3, BORDER);
    c.rect(369, 9, 3, 3, BORDER);
    c.rect(372, 12, 2, 76, BORDER);
    c.rect(194, 88, 180, 2, BORDER);
    c.rect(191, 85, 3, 3, BORDER);
    c.rect(188, 82, 3, 3, BORDER);
    c.rect(186, 6, 2, 76, BORDER);
    if generating {
        c.rect(352, 17, 13, 10, BG);
    }
}

fn clock(s: f64) -> String {
    let s = s.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

fn paint_hud(s: &Snapshot) -> Canvas {
    let mut c = Canvas::new(HUD_W, HUD_H, BG);
    let right = HUD_W - 12;
    c.rect(8, 2, HUD_W - 16, 90, HEADER_BG);
    c.rect(2, 8, HUD_W - 4, 84, HEADER_BG);
    for x in (12..HUD_W - 12).step_by(4) {
        c.rect(x, 3, (HUD_W - 12 - x).min(4), 2, accent(x - 12, HUD_W - 25));
    }
    panel_frame(&mut c);

    // The three big numbers.
    let generating = s.per > 1;
    output_card(&mut c, generating);
    c.heading(14, 8, WHITE, "RENDER FPS");
    c.heading(198, 8, if generating { WHITE } else { MUTED }, if generating { "SHOWN FPS" } else { "OUTPUT FPS" });
    c.heading(382, 8, WHITE, "FRAME MS");
    let pace = if s.fps >= 30.0 { PINK } else if s.fps >= 15.0 { AMBER } else { RED };
    headline(&mut c, 14, s.fps, pace);
    if generating {
        headline(&mut c, 198, s.fps * f64::from(s.per), FG_MINT);
    } else {
        c.text(198, 40, 2, MUTED, "NO FRAME GEN");
    }
    headline(&mut c, 382, s.frame_ms, WHITE);
    c.text(14, 72, 2, MUTED, &format!("1% {:.0}  .1% {:.0}", s.low1_fps, s.low01_fps));
    let size_end = c.text(198, 72, 2, WHITE, &format!("{}X{}", s.width, s.height));
    if generating {
        let ratio = format!("{}X", s.per);
        if size_end + 6 + ratio.len() as u32 * 12 <= 366 {
            c.text_right(366, 72, 2, MUTED, &ratio);
        }
    }
    c.text(382, 72, 2, MUTED, &format!("MAX {:.0} MS", s.max_ms));

    // The last frames, and where a frame's time goes.
    paint_history(&mut c, &s.history_ms);
    for (y, label, value, color) in [(100, "SUBMIT", s.submit_ms, LILAC), (118, "GPU", s.gpu_ms, BLUE), (136, "COPY BACK", s.copy_ms, AMBER)] {
        c.text(346, y, 2, color, label);
        c.text_right(right, y, 2, WHITE, &format!("{value:.1}"));
    }
    c.text(14, 160, 2, MUTED, "33.3 MS = 30 FPS");
    c.text_right(right, 160, 2, MUTED, &format!("{} DRAWS / {} DROPPED", s.draws, s.dropped));

    c.heading(14, 182, WHITE, "LAST MINUTE");
    let mut x = 196;
    for (label, color) in [("FRAME", WHITE), ("SUBMIT", LILAC), ("GPU", BLUE), ("COPY", AMBER)] {
        x = c.text(x, 184, 2, color, label) + 12;
    }
    paint_parts(&mut c, &s.parts, 202);
    let stutter = if s.over200 > 0 { RED } else if s.over100 > 0 { AMBER } else { MUTED };
    c.text(14, 262, 2, stutter, &format!("OVER 100 MS {}  OVER 200 MS {}", s.over100, s.over200));
    c.text_right(right, 262, 2, MUTED, &format!("LONGEST {:.0} MS", s.longest_minute_ms));
    let waiting = if s.tex_waiting > 2000 { AMBER } else { MUTED };
    c.text(14, 280, 2, waiting, &format!("TEXTURES WAITING {}", s.tex_waiting));
    c.text_right(right, 280, 2, if s.making > 0 { AMBER } else { MUTED }, &format!("PIPELINES BEING MADE {}", s.making));
    c.rect(14, 298, HUD_W - 28, 1, BORDER);

    // The card.
    let source = if s.gpu_measured { "LOAD" } else { "EST" };
    device_row(&mut c, 306, "GPU", s.gpu_name, &format!("{source} {}%", s.gpu_pct), BLUE);
    c.heading(14, 326, BLUE, "VRAM");
    let local = if s.vram_budget_gb > 0.0 { format!("{:.1}/{:.1} GIB", s.vram_used_gb, s.vram_budget_gb) } else { "N/A".to_owned() };
    let full = s.vram_budget_gb > 0.0 && s.vram_used_gb >= 0.92 * s.vram_budget_gb;
    c.text(78, 328, 2, if full { PINK } else { WHITE }, &local);
    c.text_right(right, 328, 2, MUTED, &format!("SHARED {:.1} GIB", s.vram_shared_gb));
    for (x, label, value) in [(14, "TARGETS", s.vram_rt_gb), (186, "TEXTURES", s.vram_tex_gb), (370, "OTHER", s.vram_oth_gb)] {
        c.text(x, 348, 2, MUTED, &format!("{label} {value:.1}"));
    }

    // The processor and memory.
    let load = if s.cores_pct.is_empty() { "NO SAMPLE".to_owned() } else { format!("SYSTEM {:.0}%", s.cpu_pct) };
    device_row(&mut c, 372, "CPU", s.cpu_name, &load, LILAC);
    let width = HUD_W - 28;
    for (i, &pct) in s.cores_pct.iter().enumerate() {
        let left = 14 + i as u32 * width / s.cores_pct.len() as u32;
        let right = 14 + (i + 1) as u32 * width / s.cores_pct.len() as u32;
        let w = (right - left).saturating_sub(2);
        let fill = (pct.clamp(0.0, 100.0) * 0.14).round() as u32;
        c.rect(left, 390, w, 14, GRAPH_FILL);
        c.rect(left, 404 - fill, w, fill, accent(i as u32, s.cores_pct.len().saturating_sub(1) as u32));
    }
    c.heading(14, 410, LILAC, "RAM");
    c.text(66, 412, 2, WHITE, &format!("GAME {:.1} GIB", s.proc_ram_gb));
    c.text_right(right, 412, 2, MUTED, &format!("SYSTEM {:.1}/{:.1}  COMMIT {:.0}", s.sys_ram_used_gb, s.sys_ram_total_gb, s.sys_commit_gb));
    let mem_width = HUD_W - 28;
    c.rect(14, 430, mem_width, 4, GRAPH_FILL);
    if s.sys_ram_total_gb > 0.0 {
        let used = (s.sys_ram_used_gb / s.sys_ram_total_gb).clamp(0.0, 1.0);
        c.rect(14, 430, (used * f64::from(mem_width)).round() as u32, 4, if used >= 0.92 { PINK } else { LILAC });
    }
    c.text(14, 446, 2, MUTED, &format!("SESSION {}  AVG {:.1} FPS", clock(s.session_s), s.session_fps));
    c.text_right(right, 446, 2, MUTED, &format!("PANEL {:.0} US  F3", s.cost_us));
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
    worst: f64,
    /// What this took since the last picture.
    cost: Duration,
    before: Counters,
    history: VecDeque<f32>,
    /// Frames of the last [`LONG`], with when they ended.
    long: VecDeque<(Instant, f32)>,
    parts: VecDeque<[f32; 4]>,
    cpu: CpuMeter,
    last_size: (u32, u32),
    snap: Option<Snapshot>,
    changed: bool,
    buffers: Option<HudBuffers>,
    failed: bool,
    /// The session: since the presenter was made, and its frames.
    started: Instant,
    presented: u64,
}

impl Panel {
    pub(super) fn new() -> Panel {
        let now = Instant::now();
        Panel {
            since: now,
            frames: 0,
            last: now,
            worst: 0.0,
            cost: Duration::ZERO,
            before: Counters::default(),
            history: VecDeque::with_capacity(HISTORY),
            long: VecDeque::new(),
            parts: VecDeque::with_capacity(PARTS),
            cpu: CpuMeter::default(),
            last_size: (0, 0),
            snap: None,
            changed: false,
            buffers: None,
            failed: false,
            started: now,
            presented: 0,
        }
    }

    /// A frame was presented; `line`: the counters go back to 0 right behind this call. (Not shown it counts
    /// the frame for the session and asks for the key's state, and no more.)
    pub(super) fn frame(&mut self, line: bool) {
        self.presented += 1;
        if pressed() {
            shown().fetch_xor(true, Ordering::Relaxed);
        }
        if !shown().load(Ordering::Relaxed) {
            self.frames = 0;
            return;
        }
        let now = Instant::now();
        let dt_ms = (now - self.last).as_secs_f64() * 1e3;
        if self.frames == 0 && now - self.last > 2 * HUD_EVERY {
            // (Shown from here on.)
            (self.since, self.last, self.worst, self.before) = (now, now, 0.0, Counters::now());
            self.cpu.sample();
        } else {
            if self.history.len() == HISTORY {
                self.history.pop_front();
            }
            self.history.push_back(dt_ms as f32);
            self.long.push_back((now, dt_ms as f32));
            self.worst = self.worst.max(dt_ms);
            self.last = now;
        }
        self.frames += 1;
        let elapsed = now - self.since;
        if elapsed < HUD_EVERY && !(line && elapsed * 2 >= HUD_EVERY) {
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
        let (submit_ms, copy_ms) = (c[0] / 1e3, c[5] / 1e3);
        if self.parts.len() == PARTS {
            self.parts.pop_front();
        }
        self.parts.push_back([ms as f32, submit_ms as f32, gpu_ms as f32, copy_ms as f32]);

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
        let all_tex = crate::resource::HOST_TEXTURES[1].load(Ordering::Relaxed);
        let filled_tex = crate::resource::KINDS[1].load(Ordering::Relaxed);
        let rt_bytes = all_tex.saturating_sub(filled_tex);
        let tex_bytes = filled_tex + crate::tiles::given_total();
        let oth_bytes = used.saturating_sub(rt_bytes + tex_bytes);
        let (sys_used, sys_total, sys_commit) = system_memory();
        let session_s = (now - self.started).as_secs_f64();

        self.snap = Some(Snapshot {
            fps,
            per: crate::streamline::shown_per_frame().max(1),
            frame_ms: ms,
            gpu_ms,
            gpu_pct,
            gpu_measured: measured.is_some(),
            submit_ms,
            copy_ms,
            low1_fps,
            low01_fps,
            max_ms: self.worst,
            longest_minute_ms: minute.iter().copied().fold(0.0, f32::max),
            over100: minute.iter().filter(|&&v| v >= 100.0).count(),
            over200: minute.iter().filter(|&&v| v >= 200.0).count(),
            draws: c[10].round() as u64,
            dropped: c[8].round() as u64,
            making: crate::pipeline::making(),
            tex_waiting: crate::draw::HEAP_TEXTURES_WAITING.load(Ordering::Relaxed),
            width: self.last_size.0,
            height: self.last_size.1,
            gpu_name: gpu_name(host),
            vram_used_gb: gb(used),
            vram_budget_gb: gb(budget),
            vram_shared_gb: gb(shared),
            vram_rt_gb: gb(rt_bytes),
            vram_tex_gb: gb(tex_bytes),
            vram_oth_gb: gb(oth_bytes),
            cpu_name: cpu_name(),
            cpu_pct: self.cpu.total_pct,
            cores_pct: self.cpu.cores_pct.clone(),
            proc_ram_gb: gb(private),
            sys_ram_used_gb: gb(sys_used),
            sys_ram_total_gb: gb(sys_total),
            sys_commit_gb: gb(sys_commit),
            history_ms: self.history.iter().copied().collect(),
            parts: self.parts.iter().copied().collect(),
            session_s,
            session_fps: self.presented as f64 / session_s.max(0.001),
            cost_us: self.cost.as_secs_f64() * 1e6 / frames,
        });
        self.changed = true;
        (self.since, self.frames, self.worst) = (now, 0, 0.0);
        self.cost = now.elapsed();
    }

    /// Records the copy of the picture onto `back`, a buffer of the swap chain of that size and format in the
    /// state to be copied into.
    pub(super) fn draw(&mut self, host: &Host, list: &HostList, back: &ID3D12Resource, (width, height): (u32, u32), format: DXGI_FORMAT) {
        self.last_size = (width, height);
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
            // (What the card may still read stays: a picture's size changes once or twice in a run.)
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
    fn counters_that_went_back_to_nothing_count_from_there() {
        let (mut a, mut b) = (Counters::default(), Counters::default());
        (a.0[0], b.0[0]) = (10, 30);
        (a.0[1], b.0[1]) = (50, 20);
        let c = b.since(a, 10.0);
        assert_eq!((c[0], c[1]), (2.0, 2.0));
    }
}
