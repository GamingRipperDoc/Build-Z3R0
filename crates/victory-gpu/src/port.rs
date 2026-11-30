//! Renderer port #1: the title's 32-bit graphics heap as the card's own
//! memory (`VICTORY_PORT_CONSTANTS`, off by default).
//!
//! What the title does (game_scarlett_master.exe, the routine at image
//! +0x1e86440, reached at its start): one `XMemVirtualAlloc` of the five
//! sizes it is given together (kind 0x42000: a reservation of 64 KiB
//! pages, flags 7: graphics memory below 4 GiB, 185 MB at 0x34310000 in
//! every run so far), split into five placeholders (`VirtualFree` with
//! `MEM_PRESERVE_PLACEHOLDER`), each turned into graphics memory of its own
//! protection (`XMemVirtualAlloc`, kind 0x20406000, flags 0x27); then ONE
//! `XMemAllocatePhysicalPages` for all their pages and five
//! `XMemMapPhysicalPages`, in order, each from the next page of that one
//! array. `xmem` makes one section of all the pages, so the whole
//! reservation is one stretch of one section: views that follow one
//! another in memory and in the section alike. The title's 174 MB buffer at
//! 0x34e10000 (where its ring of constants lies, and what the skinning
//! passes write through one view of all of it) is in it; it is never
//! tile-mapped (`CopyPageMappings` maps the GPU heap's pages, not these).
//!
//! What the layer did with it: a host copy in the card's memory, the title's
//! writes found and sent up (17 MB a frame in ~600 pieces), what shaders
//! wrote fetched back and merged, and every constant buffer read out of it
//! (~6,000 fills a frame) either waited for flights or done on the card
//! from the copy.
//!
//! What is done here instead: the stretch is mapped once more, at an
//! address of ours (a view of the same section: the same physical pages),
//! and opened as a host heap there (`OpenExistingHeapFromAddress1`); title
//! buffers and windows of title memory in it are buffers placed in that
//! heap ([`crate::shadow::Shadow`]'s in-place form): the card reads and
//! writes the title's bytes where the title wrote them. Nothing is tracked,
//! sent up, fetched back or compared for it, and no compare or hash pass
//! of ours ever runs over it (they are for copies in the card's memory:
//! one such pass over memory shared with the PC removed the device on
//! another tree). No tile mapping is ever made into this heap (that removes
//! the device).
//!
//! Why our own view: a heap opened from an address holds the pages it was
//! opened on: the title could not unmap, decommit or protect them while it
//! stands. Opened on our view, the title's own views stay free to change.
//! When the title maps other pages at such an address, what is in place
//! there is let go (`crate::inplace::title_memory_freeing`) and the region
//! forgotten; the view of ours stays (shortcut: it is never unmapped, a
//! few hundred MB of address space at most).
//!
//! What it assumes: the CPU steps of ours that read this memory at
//! submission (fills of constant buffers, the title's buffer copies done on
//! the CPU) read what the title's CPU wrote, not what a submission still in
//! the air writes there: in place nothing tells the flights' writes, so
//! nothing waits for them. The title's constants are its CPU's; how many
//! such steps there are is on the frame-rate line ([`log`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::*;
use windows_sys::Win32::System::Memory as mem;

use crate::inplace::{Cover, Placed, cover, stretch};

const K64: u64 = 64 << 10;

/// The ported memory lies below this: the title's graphics memory for
/// 32-bit addresses, which only that heap is.
const LOW: u64 = 1 << 32;

/// The most bytes of one region: its pages are locked into the PC's memory
/// while the heap stands.
const MOST: u64 = 512 << 20;

/// `VICTORY_PORT_CONSTANTS`: `1` turns renderer port #1 on (title buffers
/// and windows of title memory in the title's 32-bit graphics memory, view
/// memory that is one stretch of a section, used in place); unset or
/// anything else: off, everything as before.
pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // Read once, here: the switch of renderer port #1.
    *ON.get_or_init(|| std::env::var("VICTORY_PORT_CONSTANTS").is_ok_and(|v| v.trim() == "1"))
}

/// A stretch of title memory opened as a heap through a view of ours.
struct Region {
    start: u64,
    end: u64,
    heap: ID3D12Heap,
}

// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Region {}

static REGIONS: Mutex<Vec<Region>> = Mutex::new(Vec::new());

/// The lowest start and highest end of every region (both 0: none), for a
/// quick look on the paths that run thousands of times a frame.
static BOUNDS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Since the start: regions opened, their bytes; title buffers and windows
/// placed; refused because the memory is not one stretch of a section,
/// not committed, refused by the host; regions forgotten because the title
/// mapped other pages there. Then, since the last line: fills read out of
/// ported memory on the CPU, their bytes, buffer copies on the CPU that
/// touch it, their bytes.
static STATS: [AtomicU64; 13] = [const { AtomicU64::new(0) }; 13];

/// Whether `[at, at + len)` may be ported: in the title's 32-bit graphics
/// memory.
pub(crate) fn wanted(at: u64, len: u64) -> bool {
    on() && at.checked_add(len).is_some_and(|end| end <= LOW && len > 0)
}

/// Title memory `[start, start + len)` in place, if [`wanted`] and the
/// memory is one stretch of a section: a buffer placed in the region's
/// heap. `None` leaves the caller to do what it did before.
pub(crate) fn place_for(start: u64, len: u64, window: bool) -> Option<Placed> {
    if !wanted(start, len) {
        return None;
    }
    let host = crate::host::host()?;
    match place_in(&host.device, start, len) {
        Ok(placed) => {
            crate::inplace::counted(window, len);
            let n = STATS[2].fetch_add(1, Ordering::Relaxed) + 1;
            if n <= 32 || n.is_power_of_two() {
                tracing::info!(
                    start = format_args!("{start:#x}"),
                    len,
                    window,
                    "renderer port 1: title memory in place, read and written by the card where the title has it"
                );
            }
            Some(placed)
        }
        Err((at, why)) => {
            let n = STATS[at].fetch_add(1, Ordering::Relaxed) + 1;
            if n <= 8 || n.is_power_of_two() {
                tracing::warn!(start = format_args!("{start:#x}"), len, window, why, "renderer port 1: title memory not in place, a copy as before");
            }
            None
        }
    }
}

/// [`place_for`]'s work: the region holding the pages of `[start, start +
/// len)`, opened if none does, and a buffer placed in it. `Err` with the
/// statistic to count and why.
pub(crate) fn place_in(device: &ID3D12Device, start: u64, len: u64) -> Result<Placed, (usize, String)> {
    let at = start & !(K64 - 1);
    let end = (start + len.max(1)).next_multiple_of(K64);
    let mut regions = REGIONS.lock().unwrap_or_else(|e| e.into_inner());
    let i = match regions.iter().position(|r| r.start <= at && end <= r.end) {
        Some(i) => i,
        None => {
            let region = open_region(device, at, end)?;
            regions.push(region);
            let n = regions.len() - 1;
            let r = &regions[n];
            STATS[0].fetch_add(1, Ordering::Relaxed);
            STATS[1].fetch_add(r.end - r.start, Ordering::Relaxed);
            bounds(&regions);
            n
        }
    };
    let region = &regions[i];
    let buffer = crate::inplace::place(device, &region.heap, at - region.start, end - at).map_err(|e| (6, format!("no buffer placed in the region: {e}")))?;
    // SAFETY: a live buffer.
    let gpu = unsafe { buffer.GetGPUVirtualAddress() } + (start - at);
    Ok(Placed { buffer, heap: region.heap.clone(), gpu, bias: start - at })
}

/// Opens the stretch around `[at, end)` (64 KiB aligned) as a heap through
/// a view of ours of the same pages.
fn open_region(device: &ID3D12Device, at: u64, end: u64) -> Result<Region, (usize, String)> {
    let Some((first, bytes, section, offset)) = stretch(at as usize, (end - at) as usize) else {
        return Err((3, format!("not one stretch of a section: {:?}", cover(at as usize, (end - at) as usize))));
    };
    // The whole stretch, kept to what may be ported: the next buffer in it
    // finds the region made.
    let (mut first, mut bytes, mut offset) = (first as u64, bytes as u64, offset);
    if first < LOW && first + bytes > LOW {
        bytes = LOW.saturating_sub(first);
    }
    if bytes > MOST {
        // Only what was asked for.
        offset += at - first;
        (first, bytes) = (at, end - at);
    }
    if bytes > MOST {
        return Err((3, format!("{bytes:#x} bytes, over the most of a region")));
    }
    if first > at || first + bytes < end || offset % K64 != 0 {
        return Err((3, format!("the stretch {first:#x}+{bytes:#x} does not hold it")));
    }
    // SAFETY: the section of a view the title has; the runtime keeps its
    // handle open while a view of it is there, and the range is inside it.
    let view = unsafe { mem::MapViewOfFile(section as _, mem::FILE_MAP_WRITE, (offset >> 32) as u32, offset as u32, bytes as usize) }.Value as usize;
    if view == 0 {
        return Err((5, format!("no view of the stretch: {}", std::io::Error::last_os_error())));
    }
    let unmap = || {
        // SAFETY: our own view, nothing opened on it.
        unsafe { mem::UnmapViewOfFile(mem::MEMORY_MAPPED_VIEW_ADDRESS { Value: view as *mut _ }) };
    };
    if !committed(view, bytes as usize) {
        unmap();
        return Err((4, "pages of the stretch are not committed".to_owned()));
    }
    match crate::inplace::open(device, crate::inplace::From::Part(view, bytes as usize)) {
        Ok(heap) => {
            tracing::info!(
                start = format_args!("{first:#x}"),
                bytes,
                section = format_args!("{section:#x}"),
                offset = format_args!("{offset:#x}"),
                view = format_args!("{view:#x}"),
                "renderer port 1: a stretch of the title's graphics memory opened as a host heap through a view of ours"
            );
            // shortcut: the view stays mapped for good (the heap holds its
            // pages while anything names it).
            Ok(Region { start: first, end: first + bytes, heap })
        }
        Err(e) => {
            unmap();
            Err((5, format!("refused by the host: {e}")))
        }
    }
}

/// Whether every page of `[at, at + len)` is committed.
fn committed(at: usize, len: usize) -> bool {
    let mut here = at;
    while here < at + len {
        // SAFETY: plain data filled in by the query.
        let mut info: mem::MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a valid out pointer of the right size.
        if unsafe { mem::VirtualQuery(here as *const _, &mut info, size_of_val(&info)) } == 0 || info.State != mem::MEM_COMMIT {
            return false;
        }
        here = (info.BaseAddress as usize).saturating_add(info.RegionSize);
    }
    true
}

fn bounds(regions: &[Region]) {
    let lo = regions.iter().map(|r| r.start).min().unwrap_or(0);
    let hi = regions.iter().map(|r| r.end).max().unwrap_or(0);
    BOUNDS[0].store(lo, Ordering::Relaxed);
    BOUNDS[1].store(hi, Ordering::Relaxed);
}

/// The title maps other pages at `[at, at + len)`: the regions over it are
/// forgotten (what is placed in them is let go by the caller).
pub(crate) fn forget(at: usize, len: usize) {
    let (at, end) = (at as u64, (at as u64).saturating_add(len as u64));
    if BOUNDS[1].load(Ordering::Relaxed) <= at || BOUNDS[0].load(Ordering::Relaxed) >= end {
        return;
    }
    let mut regions = REGIONS.lock().unwrap_or_else(|e| e.into_inner());
    let before = regions.len();
    regions.retain(|r| r.end <= at || r.start >= end);
    STATS[7].fetch_add((before - regions.len()) as u64, Ordering::Relaxed);
    bounds(&regions);
}

/// Whether `[at, at + len)` touches ported memory (a quick look).
fn touches(at: usize, len: usize) -> bool {
    let hi = BOUNDS[1].load(Ordering::Relaxed);
    hi != 0 && (at as u64) < hi && (at as u64).saturating_add(len as u64) > BOUNDS[0].load(Ordering::Relaxed)
}

/// A fill of upload memory read `len` bytes at `src` on the CPU.
pub(crate) fn filled(src: usize, len: usize) {
    if touches(src, len) {
        STATS[9].fetch_add(1, Ordering::Relaxed);
        STATS[10].fetch_add(len as u64, Ordering::Relaxed);
    }
}

/// A title buffer copy was done on the CPU.
pub(crate) fn copied(dst: usize, src: usize, len: usize) {
    if touches(dst, len) || touches(src, len) {
        STATS[11].fetch_add(1, Ordering::Relaxed);
        STATS[12].fetch_add(len as u64, Ordering::Relaxed);
    }
}

/// For the frame-rate line: what is in place, and what of ours read or
/// wrote it on the CPU per frame.
pub(crate) fn log(frames: f64) {
    if pool() {
        pool_log();
    }
    if !on() {
        return;
    }
    let s: Vec<u64> = STATS.iter().map(|s| s.load(Ordering::Relaxed)).collect();
    let per: Vec<f64> = STATS[9..].iter().map(|s| s.swap(0, Ordering::Relaxed) as f64 / frames).collect();
    tracing::info!(
        "renderer port 1 (VICTORY_PORT_CONSTANTS=1): {} regions of the title's graphics memory in place ({} MB), {} title buffers and windows placed in them \
         (no host copy, nothing sent up or fetched back for them); per frame on the CPU: {:.0} fills read out of them ({:.1} KB), {:.1} buffer copies \
         touching them ({:.1} KB); since the start refused: {} not one stretch of a section, {} not committed, {} by the host, {} no buffer; {} regions \
         forgotten (other pages mapped there)",
        s[0],
        s[1] >> 20,
        s[2],
        per[0],
        per[1] / 1024.0,
        per[2],
        per[3] / 1024.0,
        s[3],
        s[4],
        s[5],
        s[6],
        s[7],
    );
}

// Renderer port #2: what a draw reads by address in the title's page pool
// (its root views, its vertex and index data), read by the card where it is
// (`VICTORY_PORT_POOL`, off by default).
//
// What was there: the title shows the pages of its pool at other addresses
// a page at a time (118,308 views at 150 s of the opening, 118,302 of them
// one 64 KiB page), and draws read there by address, outside any buffer
// object. The layer copied the 4 MiB window around each ask into the PC's
// memory (some 2,000 windows, 9 to 11 GB, at 230 s) and kept the copies in
// step. Of 774 windows at 150 s, 589 were asked for by root views; in 431
// the asks lie on either side of pages nothing is shown at, so that no heap
// can show the window whole.
//
// What is done here: for a draw's own ask, what of its 4 MiB cell lies in
// the stretch of views around the ask that is one run of a section
// (`crate::inplace::stretch`) is a buffer placed in a heap opened on those
// pages, in our own view of the whole section (`crate::inplace::whole_view`,
// which the title's mapping calls never touch). Each window has a heap of
// its own, of its pages alone, which goes when the window does. A root
// view gives no length: it takes such a window only where nothing of the
// title's is shown after the run, or the cell ends there as its copy would.
//
// Why a draw's own asks alone: a draw finds its data anew each time, so
// that after the title shows other pages at an address (the windows in
// place there are let go then, `crate::inplace::title_memory_freeing`) the
// next draw gets a buffer over the new pages. A descriptor slot keeps the
// buffer it was made on and would go on showing the old pages; slots keep
// their copies, and never find these windows (`crate::shadow`'s own table
// of them). Where a cell has a copy, a draw takes the copy: what a shader
// wrote through it is nowhere else until it is brought back.

/// `VICTORY_PORT_POOL`: `1` turns renderer port #2 on (a draw's vertex and
/// index data in view memory that is one run of a section, in place);
/// unset or anything else: off, everything as before.
pub(crate) fn pool() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // Read once, here: the switch of renderer port #2.
    *ON.get_or_init(|| std::env::var("VICTORY_PORT_POOL").is_ok_and(|v| v.trim() == "1"))
}

/// The most bytes of the pool in place at once (`VICTORY_PORT_POOL_MB`,
/// 4096): a window's pages are locked into the PC's memory while its heap
/// stands, and count as memory shared with the card.
fn pool_most() -> u64 {
    static MOST: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MOST.get_or_init(|| std::env::var("VICTORY_PORT_POOL_MB").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(4096) << 20)
}

/// Since the start: heaps opened, (unused); windows placed, their bytes;
/// asks turned down because the memory is no single run of a section,
/// because of [`pool_most`], by the host (no view of the section, pages not
/// committed, a refusal, no buffer); (unused); asks without a length turned
/// down because other memory of the title's follows the run.
static POOL_STATS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];

/// The window of title memory to put in place for a draw's ask `[address,
/// end)` in the 4 MiB cell `cell` (start, bytes): what of the cell lies in
/// the stretch of views around the ask that is one run of a section.
/// `None`: the switch is off, or the ask is in no such run (memory of
/// another kind, pages from more than one place, a page nothing is shown
/// at).
///
/// With the window, whether an ask without a length may take it: such an
/// ask (a root view) reads on from its address, so only a window that ends
/// where its cell does (as its copy would) or that nothing is shown after.
/// Where other pages of the title's follow the run, the title may read on
/// into them, which a buffer over the run cannot show: `None` for such an
/// ask (`unsized_ask`), and a copy as before.
pub(crate) fn window_for(address: u64, end: u64, unsized_ask: bool, cell: (u64, u64)) -> Option<((u64, u64), bool)> {
    if !pool() || end <= address {
        return None;
    }
    let Some((first, bytes, _, _)) = stretch(address as usize, (end - address) as usize) else {
        POOL_STATS[4].fetch_add(1, Ordering::Relaxed);
        return None;
    };
    let (start, len) = window_in((address, end), cell, (first as u64, bytes as u64))?;
    let stop = start + len;
    let tail = stop == cell.0 + cell.1 || nothing_at(stop);
    if unsized_ask && !tail {
        POOL_STATS[8].fetch_add(1, Ordering::Relaxed);
        return None;
    }
    Some(((start, len), tail))
}

/// Whether nothing of the title's is at `at`: no view of its pages (one
/// kept in the books alone is one too), and no committed memory.
fn nothing_at(at: u64) -> bool {
    cover(at as usize, 1) == Cover::None && !committed(at as usize, 1)
}

/// For the count of what the page pool in place could show: the bytes of
/// the window [`window_for`] would give a sized ask, if any (nothing is
/// counted or placed).
pub(crate) fn run_in(address: u64, end: u64, cell: (u64, u64)) -> Option<u64> {
    let (first, bytes, _, _) = stretch(address as usize, end.checked_sub(address)? as usize)?;
    window_in((address, end), cell, (first as u64, bytes as u64)).map(|(_, len)| len)
}

/// [`window_for`]'s arithmetic: what of `cell` (start, bytes) lies in `run`
/// (start, bytes), if it holds the ask `[ask.0, ask.1)` and is on 64 KiB
/// lines.
fn window_in(ask: (u64, u64), cell: (u64, u64), run: (u64, u64)) -> Option<(u64, u64)> {
    let start = cell.0.max(run.0);
    let stop = (cell.0 + cell.1).min(run.0 + run.1);
    (start <= ask.0 && ask.1 <= stop && start.is_multiple_of(K64) && stop.is_multiple_of(K64)).then(|| (start, stop - start))
}

/// A buffer over the title memory `[start, start + len)` (a window
/// [`window_for`] gave), placed in a part of its section. `None` leaves the
/// caller to make a copy, as before.
pub(crate) fn place_window(start: u64, len: u64) -> Option<Placed> {
    let host = crate::host::host()?;
    match place_in_pool(&host.device, start, len) {
        Ok(placed) => {
            crate::inplace::counted(true, len);
            let n = POOL_STATS[2].fetch_add(1, Ordering::Relaxed) + 1;
            POOL_STATS[3].fetch_add(len, Ordering::Relaxed);
            if n <= 8 || n.is_power_of_two() {
                tracing::info!(start = format_args!("{start:#x}"), len, "renderer port 2: a draw's data in the title's page pool in place, read by the card where the title has it");
            }
            Some(placed)
        }
        Err((at, why)) => {
            let n = POOL_STATS[at].fetch_add(1, Ordering::Relaxed) + 1;
            if n <= 8 || n.is_power_of_two() {
                tracing::warn!(start = format_args!("{start:#x}"), len, why, "renderer port 2: title memory not in place, a copy as before");
            }
            None
        }
    }
}

/// [`place_window`]'s work: a heap opened on the section's pages that
/// `[start, start + len)` shows, in our view of the whole section, and a
/// buffer over all of it. `Err` with the statistic to count and why.
///
/// A heap for each window, of its pages alone, which goes when the window
/// does. Heaps of 32 MiB kept for the windows beside them were tried first:
/// 204 of them (7.5 GB) stood for 311 MB of windows, every byte counted as
/// memory shared with the card, which reached Windows' ceiling for it
/// (15.1 GB on a PC with 32 GB); three openings were refused for want of
/// memory and the card was lost (run pool-s2-2).
pub(crate) fn place_in_pool(device: &ID3D12Device, start: u64, len: u64) -> Result<Placed, (usize, String)> {
    if !start.is_multiple_of(K64) || len == 0 || !len.is_multiple_of(K64) {
        return Err((4, format!("{start:#x}+{len:#x} is not on 64 KiB lines")));
    }
    let Some((first, _, section, offset)) = stretch(start as usize, len as usize) else {
        return Err((4, format!("not one run of a section: {:?}", cover(start as usize, len as usize))));
    };
    let lo = offset + (start - first as u64);
    if !lo.is_multiple_of(K64) {
        return Err((4, format!("the section's offset {lo:#x} is not on a 64 KiB line")));
    }
    let Some((base, size)) = crate::inplace::whole_view(section) else {
        return Err((6, "no view of ours of the section".to_owned()));
    };
    if lo + len > size {
        return Err((6, format!("{:#x} is past the section's {size:#x} bytes", lo + len)));
    }
    let standing = crate::inplace::windows_now().1;
    if standing + len > pool_most() {
        return Err((5, format!("{} MB are in place: over VICTORY_PORT_POOL_MB", standing >> 20)));
    }
    let at = base + lo as usize;
    if !committed(at, len as usize) {
        return Err((6, "pages of the run are not committed".to_owned()));
    }
    let heap = crate::inplace::open(device, crate::inplace::From::Part(at, len as usize)).map_err(|e| (6, format!("refused by the host: {e}")))?;
    POOL_STATS[0].fetch_add(1, Ordering::Relaxed);
    let buffer = crate::inplace::place(device, &heap, 0, len).map_err(|e| (6, format!("no buffer placed in the heap: {e}")))?;
    // SAFETY: a live buffer.
    let gpu = unsafe { buffer.GetGPUVirtualAddress() };
    Ok(Placed { buffer, heap, gpu, bias: 0 })
}

/// For the frame-rate line: what of the page pool is in place.
fn pool_log() {
    let s: Vec<u64> = POOL_STATS.iter().map(|s| s.load(Ordering::Relaxed)).collect();
    let (now, bytes) = crate::inplace::windows_now();
    let (by, run) = crate::shadow::windows_by();
    tracing::info!(
        "renderer port 2: copies of windows made since the start, by who asked first: {} a draw's ask with a length, {} a root view; {} another ask with a length, \
         {} another without. Of the third kind, {} asks lay in one run of a section ({} MB of their cells in that run) and {} did not",
        by[0],
        by[1],
        by[2],
        by[3],
        run[0],
        run[1] >> 20,
        run[2]
    );
    tracing::info!(
        "renderer port 2 (VICTORY_PORT_POOL=1): {now} windows of title memory in place now ({} MB; no copy, nothing sent up); since the start {} windows placed in \
         the title's page pool ({} MB), a heap opened for each ({}); asks turned down: {} in no single run of a section, {} \
         without a length where other memory follows the run, {} over VICTORY_PORT_POOL_MB, {} by the host; {} descriptor slots made again because their \
         window was let go",
        bytes >> 20,
        s[2],
        s[3] >> 20,
        s[0],
        s[4],
        s[8],
        s[5],
        s[6],
        crate::descriptor::POOL_REMADE.load(Ordering::Relaxed),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the title's 32-bit memory is asked for.
    #[test]
    fn only_memory_below_4_gib_is_wanted_with_the_switch() {
        // The switch is read once from the environment; tests do not set
        // it, so nothing is wanted.
        if !on() {
            assert!(!wanted(0x3431_0000, 0x1000));
        }
        let low = |at: u64, len: u64| at.checked_add(len).is_some_and(|end| end <= LOW && len > 0);
        assert!(low(0x34e1_0000, 0xae0_0000));
        assert!(!low(0xffff_0000, 0x2_0000));
        assert!(!low(0x000e_1c80_0000, 0x1000));
        assert!(!low(u64::MAX, 2));
    }

    /// A stretch of a reserved section, mapped as `xmem` maps physical
    /// pages (views of consecutive pages in turn, committed), is opened
    /// through a view of ours: the card reads the bytes the title's views
    /// show, at the buffer's offset, and its writes show in them; a second
    /// buffer in the stretch is placed in the same region.
    #[test]
    fn warp_a_stretch_of_a_reserved_section_is_used_in_place_through_a_view_of_ours() {
        let _turn = crate::indirect::tests::warp_turn();
        let Some(device) = crate::inplace::tests::warp() else { return };
        if windows::core::Interface::cast::<ID3D12Device13>(&device).is_err() {
            return;
        }
        const K: usize = 64 << 10;
        // SAFETY (the whole test): the section, placeholder and views made
        // here.
        unsafe {
            let process = windows_sys::Win32::System::Threading::GetCurrentProcess();
            let section = mem::CreateFileMappingW(
                windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE,
                std::ptr::null(),
                mem::PAGE_READWRITE | mem::SEC_RESERVE,
                0,
                8 * K as u32,
                std::ptr::null(),
            );
            assert!(!section.is_null());
            let hole = mem::VirtualAlloc2(process, std::ptr::null(), 8 * K, mem::MEM_RESERVE | mem::MEM_RESERVE_PLACEHOLDER, mem::PAGE_NOACCESS, std::ptr::null_mut(), 0)
                .cast::<u8>();
            assert!(!hole.is_null());
            // Two views, pages 0..3 and 3..8 of the section, in turn.
            mem::VirtualFree(hole.cast(), 3 * K, mem::MEM_RELEASE | mem::MEM_PRESERVE_PLACEHOLDER);
            let mut views = Vec::new();
            for (page, n) in [(0usize, 3usize), (3, 5)] {
                let view = mem::MapViewOfFile3(section, process, hole.add(page * K).cast(), (page * K) as u64, n * K, mem::MEM_REPLACE_PLACEHOLDER, mem::PAGE_READWRITE, std::ptr::null_mut(), 0);
                assert!(!view.Value.is_null(), "{}", std::io::Error::last_os_error());
                assert!(!mem::VirtualAlloc(view.Value, n * K, mem::MEM_COMMIT, mem::PAGE_READWRITE).is_null());
                crate::inplace::title_memory_view(view.Value as usize, n * K, section as usize, (page * K) as u64);
                views.push(view);
            }
            let base = hole as u64;
            let (start, len) = (base + K as u64 + 0x40, 5 * K as u64);
            let placed = place_in(&device, start, len).unwrap_or_else(|e| panic!("not placed: {e:?}"));
            assert_eq!(placed.bias, 0x40);
            let mut rig = crate::inplace::Rig::new(&device).unwrap();
            for (i, b) in std::slice::from_raw_parts_mut(start as *mut u8, len as usize).iter_mut().enumerate() {
                *b = (i * 7 + 3) as u8;
            }
            let got = rig.fetch(&placed.buffer, placed.bias, len as usize).unwrap();
            assert!(got == std::slice::from_raw_parts(start as *const u8, len as usize), "the card reads the title's bytes, across both views");
            rig.store(&placed.buffer, placed.bias + 3 * K as u64, &[0x5a; 256]).unwrap();
            assert!(std::slice::from_raw_parts((start + 3 * K as u64) as *const u8, 256).iter().all(|&b| b == 0x5a), "the card's write shows in the title's view");
            // Another buffer in the same stretch: the same region.
            let regions = REGIONS.lock().unwrap().len();
            let second = place_in(&device, base + 6 * K as u64, 100).unwrap_or_else(|e| panic!("not placed: {e:?}"));
            assert_eq!(REGIONS.lock().unwrap().len(), regions, "one region for the stretch");
            assert_eq!(second.bias, 0);
            // The title's views may change under the heap.
            drop((placed, second));
            forget(base as usize, 8 * K);
            for view in views {
                assert!(mem::UnmapViewOfFile2(process, view, mem::MEM_PRESERVE_PLACEHOLDER) != 0, "the title's own view can be unmapped");
            }
            crate::inplace::views_gone(base as usize, 8 * K);
            mem::VirtualFree(hole.cast(), 0, mem::MEM_RELEASE);
            mem::VirtualFree(hole.add(3 * K).cast(), 0, mem::MEM_RELEASE);
            windows_sys::Win32::Foundation::CloseHandle(section);
        }
    }

    /// The window in place for a draw's ask is what of its cell lies in the
    /// run of the section around it, and none if the run does not hold the
    /// ask.
    #[test]
    fn a_pool_window_is_the_cells_part_of_the_run() {
        const M: u64 = 1 << 20;
        let cell = (8 * M, 4 * M);
        // A run inside the cell.
        assert_eq!(window_in((9 * M + 5, 9 * M + 900), cell, (9 * M, 2 * K64)), Some((9 * M, 2 * K64)));
        // A run that begins below the cell and ends past it: the cell.
        assert_eq!(window_in((9 * M, 10 * M), cell, (4 * M, 16 * M)), Some(cell));
        // A run that ends in the cell.
        assert_eq!(window_in((8 * M, 8 * M + 1), cell, (6 * M, 2 * M + K64)), Some((8 * M, K64)));
        // The ask reaches past the run, or begins before it.
        assert_eq!(window_in((9 * M, 9 * M + 3 * K64), cell, (9 * M, 2 * K64)), None);
        assert_eq!(window_in((9 * M - 1, 9 * M + 8), cell, (9 * M, 2 * K64)), None);
        // A run off the 64 KiB lines is not taken.
        assert_eq!(window_in((9 * M + 5000, 9 * M + 6000), cell, (9 * M + 4096, K64)), None);
    }

    /// Views of a reserved section as the title's pool has them (pages shown
    /// in another order than the section's): a draw's window over views
    /// that follow one another in the section is a buffer in a heap opened
    /// on those pages in our view of the whole section; the card reads the
    /// bytes the title's views show and its writes show in them; a window
    /// beside it works the same; pages from two places are turned down; and
    /// the title's views unmap with the buffers alive.
    #[test]
    fn warp_a_run_of_the_page_pool_is_used_in_place_through_our_view_of_the_section() {
        let _turn = crate::indirect::tests::warp_turn();
        let Some(device) = crate::inplace::tests::warp() else { return };
        if windows::core::Interface::cast::<ID3D12Device13>(&device).is_err() {
            return;
        }
        const K: usize = 64 << 10;
        // SAFETY (the whole test): the section, placeholder and views made
        // here.
        unsafe {
            let process = windows_sys::Win32::System::Threading::GetCurrentProcess();
            let section = mem::CreateFileMappingW(
                windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE,
                std::ptr::null(),
                mem::PAGE_READWRITE | mem::SEC_RESERVE,
                0,
                16 * K as u32,
                std::ptr::null(),
            );
            assert!(!section.is_null());
            crate::inplace::title_memory_section(section as usize, 16 * K as u64, false);
            let hole = mem::VirtualAlloc2(process, std::ptr::null(), 16 * K, mem::MEM_RESERVE | mem::MEM_RESERVE_PLACEHOLDER, mem::PAGE_NOACCESS, std::ptr::null_mut(), 0)
                .cast::<u8>();
            assert!(!hole.is_null());
            // At addresses 0..3, 3..5 and 5..6 (in pages): the section's
            // pages 4..7, 7..9 and 0. The first two follow one another in
            // the section too.
            let shown = [(0usize, 3usize, 4usize), (3, 2, 7), (5, 1, 0)];
            let mut views = Vec::new();
            for (at, n, page) in shown {
                mem::VirtualFree(hole.add(at * K).cast(), n * K, mem::MEM_RELEASE | mem::MEM_PRESERVE_PLACEHOLDER);
                let view = mem::MapViewOfFile3(section, process, hole.add(at * K).cast(), (page * K) as u64, n * K, mem::MEM_REPLACE_PLACEHOLDER, mem::PAGE_READWRITE, std::ptr::null_mut(), 0);
                assert!(!view.Value.is_null(), "{}", std::io::Error::last_os_error());
                assert!(!mem::VirtualAlloc(view.Value, n * K, mem::MEM_COMMIT, mem::PAGE_READWRITE).is_null());
                crate::inplace::title_memory_view(view.Value as usize, n * K, section as usize, (page * K) as u64);
                views.push(view);
            }
            let base = hole as u64;
            let k = K as u64;
            // What a draw's ask in the second view gets: the run's five
            // pages (its 4 MiB cell holds them all, or ends among them).
            let run = stretch(base as usize + 3 * K + 0x40, 0x100).map(|(first, bytes, ..)| (first as u64, bytes as u64));
            assert_eq!(run, Some((base, 5 * k)));
            let (start, len) = (base + k, 3 * k);
            let placed = place_in_pool(&device, start, len).unwrap_or_else(|e| panic!("not placed: {e:?}"));
            assert_eq!(placed.bias, 0);
            let mut rig = crate::inplace::Rig::new(&device).unwrap();
            for (i, b) in std::slice::from_raw_parts_mut(start as *mut u8, len as usize).iter_mut().enumerate() {
                *b = (i * 5 + 1) as u8;
            }
            let got = rig.fetch(&placed.buffer, 0, len as usize).unwrap();
            assert!(got == std::slice::from_raw_parts(start as *const u8, len as usize), "the card reads the title's bytes, across both views");
            rig.store(&placed.buffer, 2 * k, &[0xa5; 256]).unwrap();
            assert!(std::slice::from_raw_parts((start + 2 * k) as *const u8, 256).iter().all(|&b| b == 0xa5), "the card's write shows in the title's view");
            // Another window of the run, beside the first.
            let second = place_in_pool(&device, base, k).unwrap_or_else(|e| panic!("not placed: {e:?}"));
            for (i, b) in std::slice::from_raw_parts_mut(base as *mut u8, K).iter_mut().enumerate() {
                *b = (i * 3 + 2) as u8;
            }
            let got = rig.fetch(&second.buffer, 0, K).unwrap();
            assert!(got == std::slice::from_raw_parts(base as *const u8, K), "the card reads the second window's bytes");
            // Pages from two places of the section, and a page nothing is
            // shown at: no window.
            assert!(place_in_pool(&device, base + 4 * k, 2 * k).is_err());
            assert!(place_in_pool(&device, base + 5 * k, 2 * k).is_err());
            assert!(place_in_pool(&device, base + k + 0x1000, k).is_err(), "off the 64 KiB lines");
            // The title's views change under the heap, the buffers alive.
            for view in views {
                assert!(mem::UnmapViewOfFile2(process, view, mem::MEM_PRESERVE_PLACEHOLDER) != 0, "the title's own view can be unmapped");
            }
            crate::inplace::views_gone(base as usize, 16 * K);
            assert!(place_in_pool(&device, start, len).is_err(), "nothing is shown there any more");
            drop((placed, second));
            crate::inplace::title_memory_section_gone(section as usize);
            for at in [0, 3, 5, 6] {
                mem::VirtualFree(hole.add(at * K).cast(), 0, mem::MEM_RELEASE);
            }
            windows_sys::Win32::Foundation::CloseHandle(section);
        }
    }
}
