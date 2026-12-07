//! Presented frames written to PNG files, to see what reaches the screen:
//! with `VICTORY_CAPTURE=<folder>`, every frame whose number is a power of
//! two (the frames the log reports) is saved as `frame-<n>.png`, at half
//! size. Only in builds with diagnostics.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;

use crate::host::HostList;
use windows::Win32::Graphics::Dxgi::Common::*;

/// The folder frames go to, if capturing.
pub(crate) fn folder() -> Option<&'static PathBuf> {
    static FOLDER: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    FOLDER
        .get_or_init(|| std::env::var_os("VICTORY_CAPTURE").map(PathBuf::from))
        .as_ref()
}

/// Frames listed in `VICTORY_CAPTURE_FRAMES` (comma-separated): saved
/// too, and their draws traced at debug level.
pub(crate) fn listed(n: u64) -> bool {
    static LIST: std::sync::OnceLock<Vec<u64>> = std::sync::OnceLock::new();
    let named = LIST
        .get_or_init(|| {
            let list = std::env::var("VICTORY_CAPTURE_FRAMES").unwrap_or_default();
            list.split(',')
                .filter_map(|f| f.trim().parse().ok())
                .collect()
        })
        .contains(&n);
    // `VICTORY_CAPTURE_WORLD`: also the 2nd and the 6th frame after the first
    // one that ran 500 draws or more (a title's first 3D frames: their
    // numbers depend on how long the menus were shown), and the 30th and
    // the 80th (the title opens with a cutscene made in the
    // engine: later shots of it, in case the first is dark by design).
    //
    // `VICTORY_CAPTURE_WORLD_ALSO` (comma-separated): more frames counted
    // from that first one (the title's blue patches show from
    // about the 118th frame on, when the window's model has arrived and
    // the reflections hold values: none of the four above has them).
    static ALSO: std::sync::OnceLock<Vec<u64>> = std::sync::OnceLock::new();
    let also = ALSO.get_or_init(|| {
        let list = std::env::var("VICTORY_CAPTURE_WORLD_ALSO").unwrap_or_default();
        list.split(',')
            .filter_map(|f| f.trim().parse().ok())
            .collect()
    });
    let first = WORLD.load(std::sync::atomic::Ordering::Relaxed);
    let after = n.wrapping_sub(first);
    named || keyed(n) || asked(n) || first != u64::MAX && ([2, 6, 30, 80].contains(&after) || also.contains(&after))
}

/// With a capture folder: F9 pressed makes one coming frame a listed one (saved with its
/// passes when `VICTORY_DUMP_TARGETS` is set), once per press. For a fault that only shows
/// where the player has walked to: no list of frame numbers can name that moment ahead.
/// The key is looked at once per presented frame.
#[cfg(feature = "diagnostics")]
fn keyed(n: u64) -> bool {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
    static FRAME: AtomicU64 = AtomicU64::new(u64::MAX);
    static LOOKED: AtomicU64 = AtomicU64::new(u64::MAX);
    static HELD: AtomicBool = AtomicBool::new(false);
    if folder().is_none() {
        return false;
    }
    let now = crate::queue::presented();
    if LOOKED.swap(now, Relaxed) != now {
        // SAFETY: a plain query of a key's state (0x78: F9).
        let down = unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0x78) } < 0;
        if !down {
            HELD.store(false, Relaxed);
        } else if !HELD.swap(true, Relaxed) {
            FRAME.store(now + 3, Relaxed);
            tracing::info!(frame = now + 3, "F9: this frame is saved with its passes (VICTORY_CAPTURE)");
        }
    }
    n == FRAME.load(Relaxed)
}

#[cfg(not(feature = "diagnostics"))]
fn keyed(_: u64) -> bool {
    false
}

/// Frames ahead of the last present that a file-triggered capture is set
/// to. Lists of the next frame may be recording already; targets and ops
/// are collected while lists are recorded, so a frame that began is too late.
const ASK_LEAD: u64 = 3;
/// Wall time between looks for the trigger file.
const ASK_EVERY_MS: u128 = 250;

/// The frame a trigger file takes, if it is taken now: `pending` is the frame
/// already set (it must have passed, or one capture would eat the next ask),
/// `now` the last presented frame, `seen` whether the file exists.
fn ask_frame(pending: u64, now: u64, seen: bool) -> Option<u64> {
    (seen && (pending == u64::MAX || pending <= now)).then_some(now + ASK_LEAD)
}

/// With a capture folder: a file named `capture-now` in it makes a coming
/// frame a listed one, and is deleted so it can be made again. For a player
/// who cannot hit a frame number by hand. The folder is looked at a few times
/// a second, at the first call after a present, never per draw.
#[cfg(feature = "diagnostics")]
fn asked(n: u64) -> bool {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static FRAME: AtomicU64 = AtomicU64::new(u64::MAX);
    static LOOKED: AtomicU64 = AtomicU64::new(u64::MAX);
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    let Some(folder) = folder() else {
        return false;
    };
    let now = crate::queue::presented();
    if LOOKED.swap(now, Relaxed) != now {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_none_or(|t| t.elapsed().as_millis() >= ASK_EVERY_MS) {
            *last = Some(std::time::Instant::now());
            let file = folder.join("capture-now");
            let pending = FRAME.load(Relaxed);
            if let Some(frame) = ask_frame(pending, now, file.exists())
                && std::fs::remove_file(&file).is_ok()
            {
                FRAME.store(frame, Relaxed);
                tracing::info!(frame, "capture-now: this frame is saved with its passes (VICTORY_CAPTURE)");
            }
        }
    }
    n == FRAME.load(Relaxed)
}

#[cfg(not(feature = "diagnostics"))]
fn asked(_: u64) -> bool {
    false
}

/// With a capture folder, for the frames [`listed`]: `what` is added to
/// the frame's `frame-<n>-ops.txt`, one line per draw, dispatch, copy or
/// drop in the order recorded (the title records on several threads, so
/// lines of different lists interleave; each names its list). The file
/// says which pass writes which target, to find the pass whose output
/// stays empty.
#[cfg(feature = "diagnostics")]
pub(crate) fn op(list: usize, what: impl FnOnce() -> String) {
    op_in(None, list, what);
}

/// As [`op`], for the lines of an operation found eligible for snapshots in
/// frame `frame` (`VICTORY_SNAP`: its own line, its `SNAP` markers, `SNAP
/// LIMIT`): written to that frame's file without asking [`listed`] again (a
/// manual trigger keeps only its latest frame, and may move on while the
/// operation is recorded).
pub(crate) fn op_selected(frame: u64, list: usize, what: impl FnOnce() -> String) {
    op_in(Some(frame), list, what);
}

/// The frame whose file a line goes to: the one fixed when its operation
/// was found eligible ([`op_selected`]), else the frame being built if it
/// is listed ([`op`]).
fn line_frame(selected: Option<u64>, building: u64, listed: impl Fn(u64) -> bool) -> Option<u64> {
    selected.or_else(|| listed(building).then_some(building))
}

fn op_in(selected: Option<u64>, list: usize, what: impl FnOnce() -> String) {
    let frame = crate::queue::presented() + 1;
    let Some(to) = line_frame(selected, frame, listed) else {
        // Before the world: the last lines are kept, and written out when
        // it starts (`before-world-ops.txt`): what the title drew just
        // before (the title shows a title card there, whose text
        // did not show).
        if world_on() && WORLD.load(std::sync::atomic::Ordering::Relaxed) == u64::MAX {
            // At most 300 lines of a frame: the world's first frame alone
            // (thousands of operations, recorded before it is known to be
            // the world's) pushed everything before it out.
            static IN_FRAME: std::sync::Mutex<(u64, u32)> = std::sync::Mutex::new((0, 0));
            {
                let mut in_frame = IN_FRAME.lock().unwrap_or_else(|e| e.into_inner());
                if in_frame.0 != frame {
                    *in_frame = (frame, 0);
                }
                in_frame.1 += 1;
                if in_frame.1 > 300 {
                    return;
                }
            }
            let what = what();
            let mut ring = RING.lock().unwrap_or_else(|e| e.into_inner());
            if ring.len() >= RING_LINES {
                ring.pop_front();
            }
            ring.push_back(format!("frame {frame} list {list:#x} {what}"));
        }
        return;
    };
    op_at(to, list, what);
}

/// `what` added to frame `frame`'s `frame-<n>-ops.txt` ([`OpFiles`]).
fn op_at(frame: u64, list: usize, what: impl FnOnce() -> String) {
    let Some(folder) = folder() else {
        return;
    };
    let what = what();
    OP_FILES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .write(folder, frame, list, &what);
}

static OP_FILES: std::sync::Mutex<OpFiles> = std::sync::Mutex::new(OpFiles::new());

/// Files of open op lines beside the latest frames ([`OpFiles`]).
const OP_OPEN: usize = 4;

/// The `frame-<n>-ops.txt` files this process wrote. A frame's file is made
/// the first time it is written and added to afterwards, each with its own
/// line numbers: a late line of a frame (a list recorded across the present)
/// after lines of the next one used to make the file anew, empty.
struct OpFiles {
    /// The latest frames written, at most [`OP_OPEN`].
    open: Vec<(u64, std::fs::File)>,
    /// Lines written so far, of every frame written.
    lines: std::collections::BTreeMap<u64, u64>,
}

impl OpFiles {
    const fn new() -> Self {
        Self {
            open: Vec::new(),
            lines: std::collections::BTreeMap::new(),
        }
    }

    fn write(&mut self, folder: &std::path::Path, frame: u64, list: usize, what: &str) {
        use std::io::Write;
        let at = match self.open.iter().position(|f| f.0 == frame) {
            Some(at) => at,
            None => {
                let path = folder.join(format!("frame-{frame}-ops.txt"));
                let made = if self.lines.contains_key(&frame) {
                    std::fs::OpenOptions::new().append(true).open(&path)
                } else {
                    std::fs::File::create(&path)
                };
                let Ok(file) = made else { return };
                if self.open.len() >= OP_OPEN
                    && let Some(oldest) = (0..self.open.len()).min_by_key(|&i| self.open[i].0)
                {
                    self.open.remove(oldest);
                }
                self.open.push((frame, file));
                self.open.len() - 1
            }
        };
        let n = self.lines.entry(frame).or_insert(0);
        *n += 1;
        let _ = writeln!(self.open[at].1, "{n} list {list:#x} {what}");
    }
}

/// The last lines of [`op`] before the world.
#[cfg(feature = "diagnostics")]
static RING: std::sync::Mutex<std::collections::VecDeque<String>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());
#[cfg(feature = "diagnostics")]
const RING_LINES: usize = 6000;

/// Whether `VICTORY_CAPTURE_WORLD` is set.
fn world_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_CAPTURE_WORLD").is_some())
}

/// The first frame that ran 500 draws or more (`VICTORY_CAPTURE_WORLD`).
static WORLD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);

/// At the present of `frame`: the draws run on the host so far.
pub(crate) fn frame_drew(frame: u64, drawn: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let before = LAST.swap(drawn, Relaxed);
    if world_on()
        && drawn.saturating_sub(before) >= 500
        && WORLD.compare_exchange(u64::MAX, frame, Relaxed, Relaxed).is_ok()
    {
        tracing::info!(frame, "the first frame of 500 draws or more: frames {} and {} are captured", frame + 2, frame + 6);
        #[cfg(feature = "diagnostics")]
        if let Some(folder) = folder() {
            let lines: Vec<String> = std::mem::take(&mut *RING.lock().unwrap_or_else(|e| e.into_inner())).into();
            let _ = std::fs::write(folder.join("before-world-ops.txt"), lines.join("
"));
        }
    }
}

/// Whether frame `n` is saved.
pub(crate) fn wanted(n: u64) -> bool {
    // Before the world, with `VICTORY_CAPTURE_WORLD`: every 16th frame too
    // (small pictures of menus, loading screens and title cards).
    let before_world = world_on() && n.is_multiple_of(16) && WORLD.load(std::sync::atomic::Ordering::Relaxed) == u64::MAX;
    // In the world: every 8th frame's picture, a timeline of the opening
    // cutscene (its shots do not fall on the same frame numbers from run to
    // run, so single frames cannot be compared between runs).
    let first = WORLD.load(std::sync::atomic::Ordering::Relaxed);
    let in_world = world_on() && first != u64::MAX && n > first && (n - first).is_multiple_of(8);
    folder().is_some() && (n.is_power_of_two() || listed(n) || before_world || in_world)
}

/// Saves 8-bit RGBA or BGRA rows (`pitch` bytes apart) as frame `n`.
pub(crate) fn save(n: u64, width: u32, height: u32, pitch: usize, bgra: bool, rows: &[u8]) {
    save_as(&format!("frame-{n}"), width, height, pitch, bgra, rows);
}

/// Saves 8-bit RGBA or BGRA rows as `<name>.png`, at half size.
fn save_as(name: &str, width: u32, height: u32, pitch: usize, bgra: bool, rows: &[u8]) {
    let Some(folder) = folder() else { return };
    let (w, h) = ((width / 2).max(1), (height / 2).max(1));
    // Filter byte 0 per row, then RGB of every other pixel of every other row.
    let mut raw = Vec::with_capacity((w as usize * 3 + 1) * h as usize);
    for y in 0..h as usize {
        raw.push(0);
        let row = &rows[(2 * y).min(height as usize - 1) * pitch..];
        for x in 0..w as usize {
            let p = &row[(2 * x).min(width as usize - 1) * 4..][..3];
            if bgra {
                raw.extend([p[2], p[1], p[0]]);
            } else {
                raw.extend_from_slice(p);
            }
        }
    }
    let png = encode(w, h, &raw);
    let path = folder.join(format!("{name}.png"));
    match std::fs::write(&path, png) {
        Ok(()) => tracing::info!(path = %path.display(), "frame saved"),
        Err(e) => tracing::warn!(error = %e, path = %path.display(), "frame not saved"),
    }
}

/// A PNG of `width * height` pixels of 8-bit RGB.
pub(crate) fn png(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
    let row = width as usize * 3;
    let mut raw = Vec::with_capacity((row + 1) * height as usize);
    for line in rgb.chunks_exact(row.max(1)) {
        raw.push(0);
        raw.extend_from_slice(line);
    }
    encode(width, height, &raw)
}

/// A PNG of rows of RGB, each behind its filter byte.
fn encode(w: u32, h: u32, raw: &[u8]) -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::new();
    header.extend(w.to_be_bytes());
    header.extend(h.to_be_bytes());
    header.extend([8, 2, 0, 0, 0]); // 8-bit RGB
    chunk(&mut png, b"IHDR", &header);
    let mut compressed = vec![0u8; zlib_rs::compress_bound(raw.len())];
    let (idat, rc) = zlib_rs::compress_slice(&mut compressed, raw, zlib_rs::DeflateConfig::new(3));
    debug_assert_eq!(rc, zlib_rs::ReturnCode::Ok);
    chunk(&mut png, b"IDAT", idat);
    chunk(&mut png, b"IEND", &[]);
    png
}

fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    png.extend((data.len() as u32).to_be_bytes());
    let start = png.len();
    png.extend(kind);
    png.extend(data);
    let crc = crc32(&png[start..]);
    png.extend(crc.to_be_bytes());
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

/// Records a copy of `texture` (in the copy-source state) into a
/// readback buffer.
pub(crate) fn read_back(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
) -> Option<(ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)> {
    read_back_of(device, list, texture, 0)
}

/// As [`read_back`], of subresource `sub` (the stencil plane of a
/// one-level, one-slice depth-stencil texture is subresource 1).
fn read_back_of(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
    sub: u32,
) -> Option<(ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)> {
    let laid = laid_out(device, texture, sub);
    let buffer = readback_buffer(device, laid.total)?;
    copy_into(list, texture, sub, &buffer, laid.footprint);
    Some((buffer, laid.footprint))
}

/// Where subresource `sub` of a texture lies in a readback buffer: its
/// footprint, its rows (`NumRows`), the bytes of a row that hold texels
/// (`RowSizeInBytes`: the last row need not span a whole `RowPitch`) and
/// the buffer's size.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Laid {
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    rows: u32,
    row: u64,
    total: u64,
}

fn laid_out(device: &ID3D12Device, texture: &ID3D12Resource, sub: u32) -> Laid {
    let mut laid = Laid {
        footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(),
        rows: 0,
        row: 0,
        total: 0,
    };
    // SAFETY: a live texture; outputs for one subresource.
    unsafe {
        let desc = texture.GetDesc();
        device.GetCopyableFootprints(
            &desc,
            sub,
            1,
            0,
            Some(&mut laid.footprint),
            Some(&mut laid.rows),
            Some(&mut laid.row),
            Some(&mut laid.total),
        );
    }
    laid
}

/// A readback buffer of `total` bytes, in the state copies into it need.
fn readback_buffer(device: &ID3D12Device, total: u64) -> Option<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_READBACK,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: total,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: plain creation.
    unsafe {
        device
            .CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut buffer,
            )
            .ok()?;
    }
    buffer
}

/// Records a copy of subresource `sub` of `texture` (in the copy-source
/// state) into `buffer` at `footprint`.
fn copy_into(
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
    sub: u32,
    buffer: &ID3D12Resource,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
) {
    // SAFETY: an open list; locations naming live resources (borrowed, never
    // released through them).
    unsafe {
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(buffer),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: footprint,
            },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: sub,
            },
        };
        list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
    }
}

/// Saves a frame read back by [`read_back`] (8-bit color only).
pub(crate) fn save_read_back(
    frame: u64,
    buffer: &ID3D12Resource,
    footprint: &D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
) {
    let f = footprint.Footprint;
    let bgra = match f.Format {
        DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => false,
        DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => true,
        other => {
            tracing::warn!(format = other.0, "frame not saved: not 8-bit color");
            return;
        }
    };
    let mut data = std::ptr::null_mut();
    // SAFETY: the copy finished (every submission is waited for); the
    // mapping spans the footprint's rows.
    unsafe {
        if buffer.Map(0, None, Some(&mut data)).is_err() {
            return;
        }
        let len = f.RowPitch as usize * f.Height as usize;
        let rows = std::slice::from_raw_parts(data.cast::<u8>(), len);
        save(frame, f.Width, f.Height, f.RowPitch as usize, bgra, rows);
        buffer.Unmap(0, None);
    }
}

/// With `VICTORY_DUMP_TARGETS` set: title textures the frames listed in
/// `VICTORY_CAPTURE_FRAMES` render to or write, in first-use order, saved
/// at that frame's present as `frame-<n>-<i>-<resource>-<w>x<h>-f<format>.png`
/// (what each holds at the end of the frame; formats normalized to show
/// structure: floats scaled by their largest value, depth by its range).
/// The host copies are held: the title may release a target before the
/// frame is presented.
static TARGETS: std::sync::Mutex<Vec<(usize, std::sync::Arc<crate::resource::HostTexture>)>> =
    std::sync::Mutex::new(Vec::new());

fn dump_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| folder().is_some() && crate::switch::on("VICTORY_DUMP_TARGETS"))
}

/// With `VICTORY_DUMP_VOLUMES=1` (and a capture folder): 3D textures the
/// frames listed in `VICTORY_CAPTURE_FRAMES` write (unordered access) or
/// read (shader views of pixel and compute passes) are saved at that
/// frame's present too, their first, middle and last depth slices of level
/// 0 as `frame-<n>-<i>-<resource>-<w>x<h>x<d>-f<format>-z<slice>.png`, at
/// full size, normalized as the 2D targets are but over the whole volume
/// (one scale for all its slices). [`dump_targets`] saves 2D textures only.
/// For the colour grading's tables: whether they are built whole, along W
/// too, or repeat or stay stale from slice to slice.
fn volumes_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| folder().is_some() && crate::switch::on("VICTORY_DUMP_VOLUMES"))
}

/// Whether the host copy is a 3D texture.
fn is_volume(copy: &crate::resource::HostTexture) -> bool {
    // SAFETY: a live resource.
    unsafe { copy.texture.GetDesc() }.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D
}

/// Notes a title texture the frame being built renders to or writes.
pub(crate) fn note_target(resource: crate::object::This) {
    let (targets_on, volumes) = (dump_on(), volumes_on());
    if resource.is_null() || !(targets_on || volumes) || !listed(crate::queue::presented() + 1) {
        return;
    }
    let mut targets = TARGETS.lock().unwrap_or_else(|e| e.into_inner());
    if !targets.iter().any(|&(r, _)| r == resource as usize)
        && let Some(copy) = crate::resource::host_copy(resource)
        // (Volumes only: no 2D target is saved.)
        && (targets_on || is_volume(&copy))
    {
        targets.push((resource as usize, copy));
    }
}

/// Notes a title texture a pass of the frame being built reads through a
/// shader view: kept for [`dump_targets`] if it is a 3D texture
/// ([`volumes_on`]).
pub(crate) fn note_read(resource: crate::object::This) {
    if resource.is_null() || !volumes_on() || !listed(crate::queue::presented() + 1) {
        return;
    }
    let mut targets = TARGETS.lock().unwrap_or_else(|e| e.into_inner());
    if !targets.iter().any(|&(r, _)| r == resource as usize)
        && let Some(copy) = crate::resource::host_copy(resource)
        && is_volume(&copy)
    {
        targets.push((resource as usize, copy));
    }
}

/// The depth slices of a volume of `depth` slices that are saved: the
/// first, the middle and the last, each once.
fn volume_slices(depth: u32) -> Vec<u32> {
    let mut slices = vec![0, depth.saturating_sub(1) / 2, depth.saturating_sub(1)];
    slices.dedup();
    slices
}

/// Of RGBA pixels of a volume's slices stacked (`width * height` each, slice
/// after slice), the pixels of slice `z`; `None` past the end.
fn volume_slice(rgba: &[u8], width: usize, height: usize, z: usize) -> Option<&[u8]> {
    let size = width * height * 4;
    rgba.get(z * size..(z + 1) * size)
}

/// The file name (without `.png`) of slice `z` of a volume saved by
/// [`dump_volume`].
fn volume_name(frame: u64, i: usize, resource: crate::object::This, d: &D3D12_RESOURCE_DESC, z: u32) -> String {
    format!(
        "frame-{frame}-{i:02}-{resource:?}-{}x{}x{}-f{}-z{z}",
        d.Width, d.Height, d.DepthOrArraySize, d.Format.0
    )
}

/// At the present of frame `frame`: saves the noted targets.
pub(crate) fn dump_targets(frame: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    let targets = std::mem::take(&mut *TARGETS.lock().unwrap_or_else(|e| e.into_inner()));
    let Some(host) = crate::host::host() else { return };
    for (i, (resource, copy)) in targets.iter().enumerate() {
        let texture = &copy.texture;
        // SAFETY: a live resource.
        let d = unsafe { texture.GetDesc() };
        if d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D && volumes_on() {
            let state = copy.state.load(Relaxed);
            dump_volume(host, texture, state, frame, i, *resource as crate::object::This, &d);
            continue;
        }
        if !dump_on() || d.SampleDesc.Count > 1 || d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D {
            continue;
        }
        // Every submission has run; the dump's list moves it there and back.
        let state = copy.state.load(Relaxed);
        dump_one(host, texture, state, &format!("frame-{frame}"), frame, i, *resource as crate::object::This, &d);
    }
}

/// With `VICTORY_DUMP_BAKES=1` and a capture folder: the targets of each
/// draw of the title's decoration bake, saved a few presents after the draw
/// was recorded (its list has run by then) as
/// `bake-<n>-f<frame>-<i>-<resource>-<w>x<h>-f<format>.png`. A clothing
/// fault is a bake that came out wrong once and stayed: the pictures say
/// which bake, and the log's lines of that frame what its sources were.
static BAKES: std::sync::Mutex<Vec<(u64, u64, u64, usize, std::sync::Arc<crate::resource::HostTexture>)>> =
    std::sync::Mutex::new(Vec::new());

fn bakes_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| folder().is_some() && crate::switch::on("VICTORY_DUMP_BAKES"))
}

/// Notes the targets of a bake draw recorded in `frame`.
pub(crate) fn note_bake(frame: u64, targets: &[usize]) {
    static BAKE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if !bakes_on() {
        return;
    }
    let n = BAKE.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    let at = crate::queue::presented();
    let mut bakes = BAKES.lock().unwrap_or_else(|e| e.into_inner());
    // A target baked again before its picture was taken: the later bake's.
    bakes.retain(|b| !targets.contains(&b.3));
    for &target in targets {
        if let Some(copy) = crate::resource::host_copy(target as crate::object::This) {
            bakes.push((n, frame, at, target, copy));
        }
    }
    tracing::info!(bake = n, frame, targets = ?targets.iter().map(|t| format!("{t:#x}")).collect::<Vec<_>>(), "bake dump: a bake draw's targets are noted");
}

/// Whether bake targets noted three presents ago or more wait to be saved.
pub(crate) fn bakes_due() -> bool {
    if !bakes_on() {
        return false;
    }
    let now = crate::queue::presented();
    BAKES.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|b| now >= b.2 + 3)
}

/// Saves the bake targets that are due (after `before_sync`).
pub(crate) fn dump_bakes() {
    use std::sync::atomic::Ordering::Relaxed;
    let now = crate::queue::presented();
    let due: Vec<_> = {
        let mut bakes = BAKES.lock().unwrap_or_else(|e| e.into_inner());
        let (due, later) = std::mem::take(&mut *bakes).into_iter().partition(|b| now >= b.2 + 3);
        *bakes = later;
        due
    };
    let Some(host) = crate::host::host() else { return };
    for (i, (n, frame, _, resource, copy)) in due.iter().enumerate() {
        let texture = &copy.texture;
        // SAFETY: a live resource.
        let d = unsafe { texture.GetDesc() };
        if d.SampleDesc.Count > 1 || d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D {
            continue;
        }
        let state = copy.state.load(Relaxed);
        dump_one(host, texture, state, &format!("bake-{n:04}-f{frame}"), *frame, i, *resource as crate::object::This, &d);
    }
}

#[allow(clippy::too_many_arguments)]
fn dump_one(
    host: &crate::host::Host,
    texture: &ID3D12Resource,
    state: u32,
    prefix: &str,
    frame: u64,
    i: usize,
    resource: crate::object::This,
    d: &D3D12_RESOURCE_DESC,
) {
    let Ok(list) = host.new_list() else { return };
    let state = D3D12_RESOURCE_STATES(crate::host::legal_state(texture, state) as i32);
    let copy = D3D12_RESOURCE_STATE_COPY_SOURCE;
    // SAFETY: an open list of ours and a live texture.
    let read = unsafe {
        if state != copy {
            list.list
                .ResourceBarrier(&[crate::host::transition(texture, state, copy)]);
        }
        let read = read_back(&host.device, &list.list, texture);
        // The stencil plane of a depth-stencil target, which the title's
        // lighting reads (material class in the low bits; 0x08 "inside a
        // room", which the lamps of a room are multiplied by): the plane
        // after the depth plane of a one-level, one-slice texture.
        let stencil = (matches!(d.Format.0, 19..=22 | 44..=47)
            && d.MipLevels == 1
            && d.DepthOrArraySize == 1)
            .then(|| read_back_of(&host.device, &list.list, texture, 1))
            .flatten();
        if state != copy {
            list.list
                .ResourceBarrier(&[crate::host::transition(texture, copy, state)]);
        }
        (read, stencil)
    };
    let (read, stencil) = read;
    list.close();
    host.execute(&[&list]);
    if let Some((buffer, footprint)) = stencil {
        stencil_values(&buffer, &footprint, frame, resource);
    }
    let Some((buffer, footprint)) = read else { return };
    let f = footprint.Footprint;
    let mut data = std::ptr::null_mut();
    // SAFETY: the copy finished; the mapping spans the footprint's rows.
    unsafe {
        if buffer.Map(0, None, Some(&mut data)).is_err() {
            return;
        }
        let pitch = f.RowPitch as usize;
        let rows = std::slice::from_raw_parts(data.cast::<u8>(), pitch * f.Height as usize);
        // A 24-bit depth plane comes back as 32-bit words: which depth values
        // (low 24 bits) and which top bytes it holds, the most common first.
        if matches!(d.Format.0, 44..=47) {
            let mut depths = std::collections::HashMap::<u32, u32>::new();
            let mut tops = std::collections::HashMap::<u32, u32>::new();
            for y in 0..f.Height as usize {
                for x in 0..f.Width as usize {
                    let at = y * pitch + x * 4;
                    let w = u32::from_le_bytes(rows[at..at + 4].try_into().unwrap_or([0; 4]));
                    *depths.entry(w & 0xff_ffff).or_default() += 1;
                    *tops.entry(w >> 24).or_default() += 1;
                }
            }
            let most = |m: std::collections::HashMap<u32, u32>| {
                let mut v: Vec<(u32, u32)> = m.into_iter().collect();
                v.sort_by_key(|e| std::cmp::Reverse(e.1));
                (v.len(), v.into_iter().take(12).collect::<Vec<_>>())
            };
            tracing::info!(?resource, depths = ?most(depths), top_bytes = ?most(tops), "24-bit depth plane values (value, texels)");
        }
        // Small one-word textures in full, row by row: the water's tile masks are a few texels
        // of R32_UINT words, 8 x 4 tile bits a word, and a picture of them shows no bits. With
        // the frame's `ops` file (which pass binds which texture) they say which blocks the
        // water's classification marked in the frame whose pictures are saved beside them.
        if matches!(d.Format.0, 39..=43) && f.Width <= 64 && f.Height <= 32 {
            let words: Vec<String> = (0..f.Height as usize)
                .map(|y| {
                    (0..f.Width as usize)
                        .map(|x| {
                            let at = y * pitch + x * 4;
                            format!("{:08x}", u32::from_le_bytes(rows[at..at + 4].try_into().unwrap_or([0; 4])))
                        })
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect();
            tracing::info!(
                ?resource,
                frame,
                width = f.Width,
                height = f.Height,
                format = d.Format.0,
                "a small word texture of a dumped frame, row by row: {}",
                words.join(" | ")
            );
        }
        if let Some(rgba) = to_rgba(f.Format.0 as u32, f.Width as usize, f.Height as usize, pitch, rows) {
            let name = format!(
                "{prefix}-{i:02}-{resource:?}-{}x{}-f{}",
                d.Width, d.Height, d.Format.0
            );
            save_as(&name, f.Width, f.Height, f.Width as usize * 4, false, &rgba);
        } else {
            tracing::info!(format = f.Format.0, ?resource, "target not dumped: format");
        }
        buffer.Unmap(0, None);
    }
}

/// Saves [`volume_slices`] of level 0 of the 3D texture `texture` (in the
/// state `state`), read back whole: its slices lie one after another in the
/// readback, so it is normalized as one tall picture and cut into slices.
#[allow(clippy::too_many_arguments)]
fn dump_volume(
    host: &crate::host::Host,
    texture: &ID3D12Resource,
    state: u32,
    frame: u64,
    i: usize,
    resource: crate::object::This,
    d: &D3D12_RESOURCE_DESC,
) {
    let Ok(list) = host.new_list() else { return };
    let state = D3D12_RESOURCE_STATES(crate::host::legal_state(texture, state) as i32);
    let copy = D3D12_RESOURCE_STATE_COPY_SOURCE;
    // SAFETY: an open list of ours and a live texture.
    let read = unsafe {
        if state != copy {
            list.list
                .ResourceBarrier(&[crate::host::transition(texture, state, copy)]);
        }
        let read = read_back(&host.device, &list.list, texture);
        if state != copy {
            list.list
                .ResourceBarrier(&[crate::host::transition(texture, copy, state)]);
        }
        read
    };
    list.close();
    host.execute(&[&list]);
    let Some((buffer, footprint)) = read else { return };
    let f = footprint.Footprint;
    let (w, h, depth, pitch) = (f.Width as usize, f.Height as usize, f.Depth as usize, f.RowPitch as usize);
    if w == 0 || h == 0 || depth == 0 {
        return;
    }
    let mut data = std::ptr::null_mut();
    // SAFETY: the copy finished; the mapping spans the footprint's rows of
    // every slice (rows `pitch` apart, slices `pitch * h`).
    unsafe {
        if buffer.Map(0, None, Some(&mut data)).is_err() {
            return;
        }
        let rows = std::slice::from_raw_parts(data.cast::<u8>(), pitch * h * depth);
        let format = f.Format.0 as u32;
        let diagonal = volume_diagonal(format, w, h, depth, pitch, rows);
        if !diagonal.is_empty() {
            tracing::info!(
                frame,
                ?resource,
                width = w,
                height = h,
                depth,
                format,
                ?diagonal,
                "volume texels (k, k, k), red green blue"
            );
        }
        match to_rgba(format, w, h * depth, pitch, rows) {
            Some(rgba) => {
                for z in volume_slices(depth as u32) {
                    if let Some(slice) = volume_slice(&rgba, w, h, z as usize) {
                        save_full(&volume_name(frame, i, resource, d, z), w as u32, h as u32, slice);
                    }
                }
            }
            None => tracing::info!(format, ?resource, "volume not dumped: format"),
        }
        buffer.Unmap(0, None);
    }
}

/// The colour channels of the texels (k, k, k) of a volume of 16- or
/// 32-bit float RGBA texels read back in rows `pitch` bytes apart (slices
/// `pitch * h`): of a colour table, its grey ramp. Empty for other formats.
fn volume_diagonal(format: u32, w: usize, h: usize, depth: usize, pitch: usize, rows: &[u8]) -> Vec<[f32; 3]> {
    let n = match format {
        1..=2 => 16,
        9..=10 => 8,
        _ => return Vec::new(),
    };
    (0..w.min(h).min(depth))
        .filter_map(|k| {
            let b = rows.get((k * h + k) * pitch + k * n..)?.get(..n)?;
            Some([0, 1, 2].map(|c| {
                if n == 16 {
                    f32::from_bits(u32::from_le_bytes(b[4 * c..4 * c + 4].try_into().unwrap_or([0; 4])))
                } else {
                    half(u16::from_le_bytes([b[2 * c], b[2 * c + 1]]))
                }
            }))
        })
        .collect()
}

/// Saves 8-bit RGBA pixels (`width * height`, no row padding) as
/// `<name>.png` at full size (a volume's slices are small).
fn save_full(name: &str, width: u32, height: u32, rgba: &[u8]) {
    let Some(folder) = folder() else { return };
    let rgb: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
    let path = folder.join(format!("{name}.png"));
    match std::fs::write(&path, png(width, height, &rgb)) {
        Ok(()) => tracing::info!(path = %path.display(), "volume slice saved"),
        Err(e) => tracing::warn!(error = %e, path = %path.display(), "volume slice not saved"),
    }
}

/// Logs which values a stencil plane read back by [`read_back_of`] holds
/// (the most common first), how many texels have each of its bits, and the
/// box of the texels with bit 3 (0x08).
fn stencil_values(
    buffer: &ID3D12Resource,
    footprint: &D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    frame: u64,
    resource: crate::object::This,
) {
    let f = footprint.Footprint;
    let (w, h, pitch) = (f.Width as usize, f.Height as usize, f.RowPitch as usize);
    let mut data = std::ptr::null_mut();
    // SAFETY: the copy finished; the mapping spans the footprint's rows of
    // one byte a texel, the last row without its padding.
    unsafe {
        if h == 0 || w == 0 || buffer.Map(0, None, Some(&mut data)).is_err() {
            return;
        }
        let rows = std::slice::from_raw_parts(data.cast::<u8>(), pitch * (h - 1) + w);
        let mut values = [0u32; 256];
        let mut bits = [0u32; 8];
        // Left, top, right, bottom of the texels with bit 3.
        let mut inside = [u32::MAX, u32::MAX, 0, 0];
        for y in 0..h {
            for (x, &v) in rows[y * pitch..y * pitch + w].iter().enumerate() {
                values[usize::from(v)] += 1;
                for (bit, count) in bits.iter_mut().enumerate() {
                    *count += u32::from(v >> bit & 1);
                }
                if v & 8 != 0 {
                    inside = [
                        inside[0].min(x as u32),
                        inside[1].min(y as u32),
                        inside[2].max(x as u32),
                        inside[3].max(y as u32),
                    ];
                }
            }
        }
        let mut most: Vec<(usize, u32)> = values
            .iter()
            .copied()
            .enumerate()
            .filter(|v| v.1 != 0)
            .collect();
        most.sort_by_key(|v| std::cmp::Reverse(v.1));
        most.truncate(16);
        tracing::info!(
            frame,
            ?resource,
            width = w,
            height = h,
            values = ?most,
            texels_with_bit = ?bits,
            bit3_box = ?inside,
            "stencil plane values (value, texels)"
        );
        buffer.Unmap(0, None);
    }
}

fn half(h: u16) -> f32 {
    let (sign, exp, man) = ((h >> 15) as u32, ((h >> 10) & 0x1f) as i32, (h & 0x3ff) as f32);
    let v = match exp {
        0 => man * 2f32.powi(-24),
        31 => f32::INFINITY,
        e => (1.0 + man / 1024.0) * 2f32.powi(e - 15),
    };
    if sign == 1 { -v } else { v }
}

/// A float packed in `bits` with a 5-bit exponent and `man` mantissa bits
/// (the 11- and 10-bit floats of R11G11B10).
fn small_float(bits: u32, man: u32) -> f32 {
    let (exp, m) = ((bits >> man) & 0x1f, (bits & ((1 << man) - 1)) as f32);
    match exp {
        0 => m / (1 << man) as f32 * 2f32.powi(-14),
        31 => f32::INFINITY,
        e => (1.0 + m / (1 << man) as f32) * 2f32.powi(e as i32 - 15),
    }
}

/// Rows of a host format as 8-bit RGBA: 8-bit color as is, everything else
/// as channel values scaled so the largest finite one is white (single
/// channels: lowest black, highest white, as grey). `None` for formats not
/// handled.
fn to_rgba(format: u32, w: usize, h: usize, pitch: usize, rows: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(w * h * 4);
    let px = |x: usize, y: usize, n: usize| &rows[y * pitch + x * n..][..n];
    let u16_at = |b: &[u8], i: usize| u16::from_le_bytes([b[2 * i], b[2 * i + 1]]);
    let u32_at = |b: &[u8], i: usize| u32::from_le_bytes(b[4 * i..4 * i + 4].try_into().unwrap_or([0; 4]));
    // Rows of `n` bytes a texel inside `rows` (snapshots' rows are packed: a
    // format read as wider than it is would run past them).
    let fits = |n: usize| w * n <= pitch && (h == 0 || rows.len() >= (h - 1) * pitch + w * n);
    // Channel values as floats, then scaled.
    type Decode = Box<dyn Fn(&[u8]) -> [f32; 3]>;
    let (n, decode): (usize, Decode) = match format {
        27..=32 | 87 | 88 | 90..=93 if !fits(4) => return None,
        27..=32 => {
            for y in 0..h {
                for x in 0..w {
                    let p = px(x, y, 4);
                    out.extend([p[0], p[1], p[2], 255]);
                }
            }
            return Some(out);
        }
        // B8G8R8A8 and B8G8R8X8 (89 is R10G10B10_XR_BIAS_A2, below).
        87 | 88 | 90..=93 => {
            for y in 0..h {
                for x in 0..w {
                    let p = px(x, y, 4);
                    out.extend([p[2], p[1], p[0], 255]);
                }
            }
            return Some(out);
        }
        23..=25 | 89 => (4, Box::new(move |b| {
            let v = u32_at(b, 0);
            [(v & 0x3ff) as f32, (v >> 10 & 0x3ff) as f32, (v >> 20 & 0x3ff) as f32]
        })),
        26 => (4, Box::new(move |b| {
            let v = u32_at(b, 0);
            [small_float(v & 0x7ff, 6), small_float(v >> 11 & 0x7ff, 6), small_float(v >> 22, 5)]
        })),
        9..=10 => (8, Box::new(move |b| [half(u16_at(b, 0)), half(u16_at(b, 1)), half(u16_at(b, 2))])),
        11..=14 => (8, Box::new(move |b| [0, 1, 2].map(|i| f32::from(u16_at(b, i))))),
        33..=34 => (4, Box::new(move |b| [half(u16_at(b, 0)), half(u16_at(b, 1)), 0.0])),
        1..=2 => (16, Box::new(move |b| {
            [0, 1, 2].map(|i| f32::from_bits(u32_at(b, i)))
        })),
        15..=16 => (8, Box::new(move |b| [f32::from_bits(u32_at(b, 0)), f32::from_bits(u32_at(b, 1)), 0.0])),
        35..=38 => (4, Box::new(move |b| [f32::from(u16_at(b, 0)), f32::from(u16_at(b, 1)), 0.0])),
        48..=52 => (2, Box::new(move |b| [f32::from(b[0]), f32::from(b[1]), 0.0])),
        // Single channels (and depth planes): shown as grey.
        39..=43 => (4, Box::new(move |b| [f32::from_bits(u32_at(b, 0)); 3])),
        19..=22 => (8, Box::new(move |b| [f32::from_bits(u32_at(b, 0)); 3])),
        44..=47 => (4, Box::new(move |b| [(u32_at(b, 0) & 0xff_ffff) as f32; 3])),
        53..=54 => (2, Box::new(move |b| [half(u16_at(b, 0)); 3])),
        55..=59 => (2, Box::new(move |b| [f32::from(u16_at(b, 0)); 3])),
        60..=65 => (1, Box::new(move |b| [f32::from(b[0]); 3])),
        _ => return None,
    };
    if !fits(n) {
        return None;
    }
    let values: Vec<[f32; 3]> = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .map(|(x, y)| decode(px(x, y, n)))
        .collect();
    let grey = matches!(format, 19..=22 | 39..=47 | 53..=65);
    let finite = values.iter().flatten().copied().filter(|v| v.is_finite());
    let (low, high) = if grey {
        finite.fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(v), h.max(v)))
    } else {
        (0.0, finite.fold(0.0f32, f32::max))
    };
    let range = (high - low).max(1e-20);
    // How much of the target holds anything: a lit scene and one bright
    // lamp on black have the same highest value.
    let above = values.iter().filter(|v| v.iter().any(|c| c.is_finite() && *c > low)).count();
    let nonzero_percent = above as f32 * 100.0 / values.len().max(1) as f32;
    tracing::info!(format, low, high, nonzero_percent, "target values");
    // Small float colour targets (the 1x1 luminance and exposure targets):
    // every texel's four channels as numbers. The picture has no alpha and
    // eight bits a channel.
    if matches!(format, 1..=2 | 9..=10) && w * h <= 16 {
        for y in 0..h {
            for x in 0..w {
                let b = px(x, y, n);
                let texel: [f32; 4] = if n == 16 {
                    [0, 1, 2, 3].map(|i| f32::from_bits(u32_at(b, i)))
                } else {
                    [0, 1, 2, 3].map(|i| half(u16_at(b, i)))
                };
                tracing::info!(format, x, y, ?texel, "target texel");
            }
        }
    }
    // R32_UINT targets hold packed light (the title reads them back as
    // R9G9B9E5): as floats their low, high and share above the lowest say
    // nothing. How many texels hold any bit, and the highest channel value
    // of the packed reading.
    if format == 42 {
        let (mut set, mut packed_high) = (0usize, 0f32);
        for y in 0..h {
            for x in 0..w {
                let v = u32_at(px(x, y, 4), 0);
                set += usize::from(v != 0);
                let scale = 2f32.powi((v >> 27) as i32 - 24);
                for k in 0..3 {
                    packed_high = packed_high.max((v >> (9 * k) & 0x1ff) as f32 * scale);
                }
            }
        }
        let nonzero_bits_percent = set as f32 * 100.0 / (w * h).max(1) as f32;
        tracing::info!(format, nonzero_bits_percent, packed_high, "target values as packed light");
        // The same words as plain numbers, by class. Tables of indices and
        // masks say nothing as floats or as packed light: in the title's
        // shadow-mask table 0 is a block in full shadow, a word up to 255
        // one value for the block, above that a block of the atlas, and all
        // ones a texel never written.
        let mut classes = [0usize; 6];
        let mut highest_below_ones = 0u32;
        for y in 0..h {
            for x in 0..w {
                let v = u32_at(px(x, y, 4), 0);
                classes[match v {
                    0 => 0,
                    1..=15 => 1,
                    16..=255 => 2,
                    256..=0x00ff_ffff => 3,
                    u32::MAX => 5,
                    _ => 4,
                }] += 1;
                if v != u32::MAX {
                    highest_below_ones = highest_below_ones.max(v);
                }
            }
        }
        tracing::info!(
            format,
            width = w,
            height = h,
            zero = classes[0],
            one_to_15 = classes[1],
            to_255 = classes[2],
            to_24_bits = classes[3],
            larger = classes[4],
            all_ones = classes[5],
            highest_below_ones,
            "target values as words"
        );
    }
    // Float colours (scene light) go through a cube root: scaled linearly,
    // a night scene under one lamp of 50 units came out all black.
    let curved = matches!(format, 1..=2 | 9..=10 | 26);
    for v in values {
        let c = v.map(|c| {
            let t = ((c - low) / range).clamp(0.0, 1.0);
            ((if curved { t.cbrt() } else { t }) * 255.0) as u8
        });
        out.extend([c[0], c[1], c[2], 255]);
    }
    Some(out)
}

/// Pixels per side of the grid [`probe`] reads.
const GRID: u32 = 4;
/// Bytes between the grid's pixels in the readback buffer (placement
/// alignment).
const SLOT: u64 = 512;

/// Records copies of a grid of pixels of `texture` (8-bit color, in the
/// copy-source state) into a readback buffer, to tell black frames.
pub(crate) fn probe(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
) -> Option<ID3D12Resource> {
    // SAFETY: a live resource.
    let d = unsafe { texture.GetDesc() };
    if !matches!(d.Format.0, 27..=29 | 87 | 90 | 91) {
        return None;
    }
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: SLOT * u64::from(GRID * GRID),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_READBACK,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: plain creation; an open list; locations naming live resources.
    unsafe {
        device
            .CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut buffer,
            )
            .ok()?;
        let buffer = buffer?;
        for i in 0..GRID * GRID {
            let (x, y) = (
                (2 * (i % GRID) + 1) * d.Width as u32 / (2 * GRID),
                (2 * (i / GRID) + 1) * d.Height / (2 * GRID),
            );
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&buffer),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: SLOT * u64::from(i),
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: d.Format,
                            Width: 1,
                            Height: 1,
                            Depth: 1,
                            RowPitch: 256,
                        },
                    },
                },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(texture),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            };
            let pixel = D3D12_BOX {
                left: x,
                top: y,
                front: 0,
                right: x + 1,
                bottom: y + 1,
                back: 1,
            };
            list.CopyTextureRegion(&to, 0, 0, 0, &from, Some(&pixel));
        }
        Some(buffer)
    }
}

/// Whether every pixel [`probe`] read is (near) black.
pub(crate) fn black(buffer: &ID3D12Resource) -> bool {
    let mut data = std::ptr::null_mut();
    // SAFETY: the copies finished (every submission is waited for).
    unsafe {
        if buffer.Map(0, None, Some(&mut data)).is_err() {
            return false;
        }
        let bytes =
            std::slice::from_raw_parts(data.cast::<u8>(), (SLOT * u64::from(GRID * GRID)) as usize);
        let level = bytes
            .chunks(SLOT as usize)
            .flat_map(|pixel| pixel[..3].iter().copied())
            .max()
            .unwrap_or(0);
        buffer.Unmap(0, None);
        let mut levels = LEVELS.lock().unwrap_or_else(|e| e.into_inner());
        if levels.len() == 12 {
            levels.pop_front();
        }
        levels.push_back(level);
        level < 8
    }
}

/// The brightest probed channel of the last frames, oldest first: a fade
/// darkens over several, a glitch drops at once.
static LEVELS: std::sync::Mutex<std::collections::VecDeque<u8>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());

pub(crate) fn recent_levels() -> Vec<u8> {
    let levels = LEVELS.lock().unwrap_or_else(|e| e.into_inner());
    levels.iter().copied().collect()
}

/// Snapshots (`VICTORY_SNAP`): in the frames [`listed`], each named texture
/// is saved after every draw or dispatch that writes it, not only at the
/// frame's end ([`dump_targets`]): when several passes write one target in
/// a frame, they say which pass first put wrong values in it. What the
/// variable names (comma-separated): textures of the shapes
/// `<w>x<h>f<format>` (width, height and DXGI format of the host texture, as
/// the op lines print them), or `targets` for every 2D texture written.
#[derive(Debug, PartialEq)]
enum Spec {
    Targets,
    Shapes(Vec<(u64, u32, u32)>),
}

fn parse(text: &str) -> Option<Spec> {
    let mut shapes = Vec::new();
    for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        if part.eq_ignore_ascii_case("targets") {
            return Some(Spec::Targets);
        }
        let shape = part.split_once('x').and_then(|(w, rest)| {
            let (h, f) = rest.split_once('f')?;
            Some((w.parse().ok()?, h.parse().ok()?, f.parse().ok()?))
        });
        match shape {
            Some(shape) => shapes.push(shape),
            None => tracing::warn!(
                part,
                "VICTORY_SNAP: neither `targets` nor a shape <w>x<h>f<format>, left out"
            ),
        }
    }
    (!shapes.is_empty()).then_some(Spec::Shapes(shapes))
}

fn matches(spec: &Spec, width: u64, height: u32, format: u32) -> bool {
    match spec {
        Spec::Targets => true,
        Spec::Shapes(shapes) => shapes.contains(&(width, height, format)),
    }
}

fn spec() -> Option<&'static Spec> {
    static SPEC: OnceLock<Option<Spec>> = OnceLock::new();
    SPEC.get_or_init(|| parse(&std::env::var("VICTORY_SNAP").unwrap_or_default()))
        .as_ref()
}

/// Whether snapshots are taken: `VICTORY_SNAP` names something and frames
/// are captured. Unset, this is all a draw or dispatch asks.
pub(crate) fn snap_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = folder().is_some() && spec().is_some();
        if on {
            tracing::info!(spec = ?spec(), most = most(), "VICTORY_SNAP: named textures are saved after each draw or dispatch that writes them, in captured frames");
        }
        on
    })
}

/// The most snapshots a frame takes (`VICTORY_SNAP_MOST`, 32): each holds
/// a readback buffer of a whole texture until its list is reset.
fn most() -> u32 {
    static MOST: OnceLock<u32> = OnceLock::new();
    *MOST.get_or_init(|| {
        std::env::var("VICTORY_SNAP_MOST")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(32)
    })
}

/// Whether a view (its mip, first array slice and plane) includes
/// subresource 0, the only one snapshots take.
pub(crate) fn covers_zero(mip: u32, first_slice: u32, plane: u32) -> bool {
    mip == 0 && first_slice == 0 && plane == 0
}

/// Mip, first array slice and plane of a render target view.
/// (Multisampled views: none, the texture is left out for that.)
pub(crate) fn rtv_sub(d: &D3D12_RENDER_TARGET_VIEW_DESC) -> [u32; 3] {
    // SAFETY: the union member the view's dimension names.
    unsafe {
        let a = &d.Anonymous;
        match d.ViewDimension {
            D3D12_RTV_DIMENSION_TEXTURE1D => [a.Texture1D.MipSlice, 0, 0],
            D3D12_RTV_DIMENSION_TEXTURE1DARRAY => [
                a.Texture1DArray.MipSlice,
                a.Texture1DArray.FirstArraySlice,
                0,
            ],
            D3D12_RTV_DIMENSION_TEXTURE2D => [a.Texture2D.MipSlice, 0, a.Texture2D.PlaneSlice],
            D3D12_RTV_DIMENSION_TEXTURE2DARRAY => {
                let t = a.Texture2DArray;
                [t.MipSlice, t.FirstArraySlice, t.PlaneSlice]
            }
            D3D12_RTV_DIMENSION_TEXTURE3D => [a.Texture3D.MipSlice, 0, 0],
            _ => [0; 3],
        }
    }
}

/// As [`rtv_sub`], of an unordered access view.
pub(crate) fn uav_sub(d: &D3D12_UNORDERED_ACCESS_VIEW_DESC) -> [u32; 3] {
    // SAFETY: the union member the view's dimension names.
    unsafe {
        let a = &d.Anonymous;
        match d.ViewDimension {
            D3D12_UAV_DIMENSION_TEXTURE1D => [a.Texture1D.MipSlice, 0, 0],
            D3D12_UAV_DIMENSION_TEXTURE1DARRAY => [
                a.Texture1DArray.MipSlice,
                a.Texture1DArray.FirstArraySlice,
                0,
            ],
            D3D12_UAV_DIMENSION_TEXTURE2D => [a.Texture2D.MipSlice, 0, a.Texture2D.PlaneSlice],
            D3D12_UAV_DIMENSION_TEXTURE2DARRAY => {
                let t = a.Texture2DArray;
                [t.MipSlice, t.FirstArraySlice, t.PlaneSlice]
            }
            D3D12_UAV_DIMENSION_TEXTURE3D => [a.Texture3D.MipSlice, 0, 0],
            _ => [0; 3],
        }
    }
}

/// As [`rtv_sub`], of a depth view (plane 0: the depth plane).
pub(crate) fn dsv_sub(d: &D3D12_DEPTH_STENCIL_VIEW_DESC) -> [u32; 3] {
    // SAFETY: the union member the view's dimension names.
    unsafe {
        let a = &d.Anonymous;
        match d.ViewDimension {
            D3D12_DSV_DIMENSION_TEXTURE1D => [a.Texture1D.MipSlice, 0, 0],
            D3D12_DSV_DIMENSION_TEXTURE1DARRAY => [
                a.Texture1DArray.MipSlice,
                a.Texture1DArray.FirstArraySlice,
                0,
            ],
            D3D12_DSV_DIMENSION_TEXTURE2D => [a.Texture2D.MipSlice, 0, 0],
            D3D12_DSV_DIMENSION_TEXTURE2DARRAY => [
                a.Texture2DArray.MipSlice,
                a.Texture2DArray.FirstArraySlice,
                0,
            ],
            _ => [0; 3],
        }
    }
}

/// A view an operation writes, for its snapshots: the title resource, the
/// view's mip, first array slice and plane, and why it is left out if it is.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SnapView {
    pub(crate) title: usize,
    pub(crate) sub: [u32; 3],
    pub(crate) skip: Option<&'static str>,
}

/// The output-merger views as `State::set_targets` resolved them when they
/// were bound, kept until the next binding (the title may rewrite a slot
/// once it is bound): per render target its title resource and subresource;
/// of the depth view the same, and whether it is read-only for depth and
/// for stencil.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Merger {
    targets: Vec<(usize, [u32; 3])>,
    depth: Option<(usize, [u32; 3], bool, bool)>,
}

/// The kept binding of render target views `rtvs` and depth view `dsv`, as
/// their records resolve them: title resource, the description the host is
/// given.
pub(crate) fn merger(
    rtvs: &[(usize, Option<D3D12_RENDER_TARGET_VIEW_DESC>)],
    dsv: Option<(usize, Option<D3D12_DEPTH_STENCIL_VIEW_DESC>)>,
) -> Merger {
    let read_only = |d: &Option<D3D12_DEPTH_STENCIL_VIEW_DESC>, flag: D3D12_DSV_FLAGS| {
        d.is_some_and(|d| d.Flags.0 & flag.0 != 0)
    };
    Merger {
        targets: rtvs
            .iter()
            .map(|(title, d)| (*title, d.as_ref().map_or([0; 3], rtv_sub)))
            .collect(),
        depth: dsv.map(|(title, d)| {
            (
                title,
                d.as_ref().map_or([0; 3], dsv_sub),
                read_only(&d, D3D12_DSV_FLAG_READ_ONLY_DEPTH),
                read_only(&d, D3D12_DSV_FLAG_READ_ONLY_STENCIL),
            )
        }),
    }
}

/// The views a graphics operation writes through the kept binding `kept`,
/// its pipeline writing depth and stencil as `writes` says: every render
/// target, and the depth view where the pipeline writes it and the view
/// lets it (one that only its stencil is written through is left out).
pub(crate) fn merger_views(kept: &Merger, writes: (bool, bool)) -> Vec<SnapView> {
    let mut views: Vec<SnapView> = (kept.targets.iter())
        .map(|&(title, sub)| SnapView {
            title,
            sub,
            skip: None,
        })
        .collect();
    if let Some((title, sub, depth_read_only, stencil_read_only)) = kept.depth {
        let depth = writes.0 && !depth_read_only;
        let stencil = writes.1 && !stencil_read_only;
        if depth || stencil {
            let skip = (!depth).then_some("only its stencil plane is written");
            views.push(SnapView { title, sub, skip });
        }
    }
    views
}

/// The views an operation writes: through the output merger (`merger`)
/// only if it is a graphics operation (render targets stay bound across
/// dispatches), through unordered access for both.
pub(crate) fn written<T>(
    graphics: bool,
    merger: impl FnOnce() -> Vec<T>,
    unordered: Vec<T>,
) -> Vec<T> {
    let mut views = if graphics { merger() } else { Vec::new() };
    views.extend(unordered);
    views
}

/// Bytes of `rows` rows of `row` bytes, packed (a snapshot's `.bin`).
fn packed_len(rows: u32, row: u64) -> usize {
    rows as usize * row as usize
}

/// The rows of a readback laid out as `laid`, packed: `RowSizeInBytes` of
/// each row, rows `RowPitch` apart, nothing past the buffer's size; `None`
/// if they do not lie inside `bytes` (the buffer).
fn pack(bytes: &[u8], laid: &Laid) -> Option<Vec<u8>> {
    let bytes = &bytes[..bytes.len().min(usize::try_from(laid.total).ok()?)];
    let (start, pitch, row) = (
        laid.footprint.Offset as usize,
        laid.footprint.Footprint.RowPitch as usize,
        laid.row as usize,
    );
    let mut out = Vec::with_capacity(packed_len(laid.rows, laid.row));
    for r in 0..laid.rows as usize {
        let at = start + r * pitch;
        out.extend_from_slice(bytes.get(at..at + row)?);
    }
    Some(out)
}

/// A snapshot's readback buffer, mapped for its life (and released mapped,
/// as the lists' upload buffers are): the buffer, where its bytes are, how
/// many.
#[derive(Clone)]
pub(crate) struct Mapped {
    buffer: ID3D12Resource,
    data: usize,
    len: usize,
}

/// A snapshot's buffer as its records and the holder see it (a stand-in in
/// tests): its identity (the holder has one entry per buffer) and its
/// bytes, read only once a run of the list that copied into it is confirmed.
pub(crate) trait SnapBuffer: Clone {
    fn key(&self) -> usize;
    fn bytes(&self) -> (*const u8, usize);
}

impl SnapBuffer for Mapped {
    fn key(&self) -> usize {
        windows::core::Interface::as_raw(&self.buffer) as usize
    }

    fn bytes(&self) -> (*const u8, usize) {
        (self.data as *const u8, self.len)
    }
}

/// A snapshot recorded into a host list ([`snaps_after`]): kept by the list until
/// it is reset, its rows taken at the list's first confirmed run
/// ([`snaps_ran`]).
pub(crate) struct Snap<B> {
    buffer: B,
    laid: Laid,
    /// Its files' name, without the extension.
    name: String,
    taken: bool,
}

/// What a run of a list (signalled `fence_value`, the host fence at
/// `completed`) does with one of its snapshots: (take its rows, hold its
/// buffer). The run is confirmed if the fence reached its value, `u64::MAX`
/// (a removed device) aside: the first confirmed run takes; a run not
/// confirmed holds the buffer, which its copy may still be writing.
fn after_run(fence_value: u64, completed: u64, taken: bool) -> (bool, bool) {
    let confirmed = completed >= fence_value && completed != u64::MAX;
    (confirmed && !taken, !confirmed)
}

/// What snapshots leave behind their lists ([`BOOK`]).
struct Book<B> {
    /// Buffers a run not confirmed may still be writing, one entry each (an
    /// extra reference: the list may be reset or go meanwhile), with the
    /// fence value they wait for.
    held: Vec<(B, u64)>,
    /// Snapshots taken, saved at the next present: name, layout, packed rows.
    done: Vec<(String, Laid, Vec<u8>)>,
    /// A run was not confirmed: no new snapshot from then on, so what the
    /// holder keeps is bounded by the snapshots recorded by then.
    stopped: bool,
    /// Per captured frame, for the process's life: snapshots numbered,
    /// whether its limit was told ([`numbered`]).
    counts: std::collections::BTreeMap<u64, (u32, bool)>,
}

impl<B: SnapBuffer> Book<B> {
    const fn new() -> Self {
        Self {
            held: Vec::new(),
            done: Vec::new(),
            stopped: false,
            counts: std::collections::BTreeMap::new(),
        }
    }

    /// After a run of the list whose snapshots are `snaps` ([`after_run`]),
    /// the list named `times` times in its submission (each run wrote the
    /// same buffers: names taken then end `-ran<n>x`); then the held buffers
    /// the fence has passed go. Whether the run was not confirmed: judged
    /// for a list without snapshots too, and then no snapshot is taken from
    /// now on.
    fn ran(
        &mut self,
        snaps: &mut [Snap<B>],
        fence_value: u64,
        completed: u64,
        times: usize,
    ) -> bool {
        let unconfirmed = after_run(fence_value, completed, false).1;
        for snap in snaps.iter_mut() {
            let (take, hold) = after_run(fence_value, completed, snap.taken);
            if take {
                let (data, len) = snap.buffer.bytes();
                // SAFETY: the buffer's mapping, `len` bytes, alive while the
                // record holds the buffer; the run that copied into it is done.
                let bytes = unsafe { std::slice::from_raw_parts(data, len) };
                let name = if times > 1 {
                    static ONCE: std::sync::Once = std::sync::Once::new();
                    ONCE.call_once(|| {
                        tracing::warn!(
                            times,
                            "snapshots (VICTORY_SNAP) of a list its submission names more than once hold its bytes after the last of those runs: named `-ran<n>x` (logged once)"
                        )
                    });
                    format!("{}-ran{times}x", snap.name)
                } else {
                    snap.name.clone()
                };
                match pack(bytes, &snap.laid) {
                    Some(rows) => self.done.push((name, snap.laid, rows)),
                    None => tracing::warn!(
                        name = snap.name,
                        "snapshot not saved: its rows lie past its buffer"
                    ),
                }
                snap.taken = true;
            }
            if hold {
                self.hold(&snap.buffer, fence_value);
            }
        }
        self.stopped |= unconfirmed;
        self.release_covered(completed);
        unconfirmed
    }

    fn hold(&mut self, buffer: &B, fence_value: u64) {
        match self.held.iter_mut().find(|h| h.0.key() == buffer.key()) {
            Some(held) => held.1 = held.1.max(fence_value),
            None => self.held.push((buffer.clone(), fence_value)),
        }
    }

    /// Held buffers whose fence value a valid completed value (not a removed
    /// device's `u64::MAX`) reached go.
    fn release_covered(&mut self, completed: u64) {
        if completed != u64::MAX {
            self.held.retain(|h| h.1 > completed);
        }
    }
}

static BOOK: Mutex<Book<Mapped>> = Mutex::new(Book::new());

fn book() -> std::sync::MutexGuard<'static, Book<Mapped>> {
    BOOK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Numbers for `n` snapshots of frame `frame` ready to be taken, on from
/// the frame's count (`counts`, kept for the process's life: an operation
/// of an old frame recorded late goes on with it), none past `most`; and
/// whether the limit is to be told now (the first time one is refused).
fn numbered(
    counts: &mut std::collections::BTreeMap<u64, (u32, bool)>,
    frame: u64,
    most: u32,
    n: usize,
) -> (Vec<u32>, bool) {
    let count = counts.entry(frame).or_insert((0, false));
    let (mut out, mut tell) = (Vec::new(), false);
    for _ in 0..n {
        if count.0 >= most {
            tell = !std::mem::replace(&mut count.1, true);
            break;
        }
        count.0 += 1;
        out.push(count.0);
    }
    (out, tell)
}

/// Of `items` keyed by their host copy, the first of each.
fn first_of_each<K: PartialEq, T>(items: Vec<(K, T)>) -> Vec<(K, T)> {
    let mut out: Vec<(K, T)> = Vec::new();
    for (key, item) in items {
        if !out.iter().any(|o| o.0 == key) {
            out.push((key, item));
        }
    }
    out
}

/// Whether position `p` of an execution's or flight's namings of its lists
/// (`same`: naming the same list) is that list's last: then how many times
/// the list is named. Its snapshots are handed over there, after all its
/// runs ([`snaps_ran`]).
pub(crate) fn last_run<K>(names: &[K], p: usize, same: impl Fn(&K, &K) -> bool) -> Option<usize> {
    let k = &names[p];
    let later = names[p + 1..].iter().any(|j| same(j, k));
    (!later).then(|| names.iter().filter(|j| same(j, k)).count())
}

/// Where an operation's snapshot records go, under their lock: the list's
/// deferred state ([`HostList::snaps`]); a plain vector in tests.
pub(crate) trait SnapRecords<B> {
    fn with<R>(&self, f: impl FnOnce(&mut Vec<Snap<B>>) -> R) -> R;
}

impl SnapRecords<Mapped> for HostList {
    fn with<R>(&self, f: impl FnOnce(&mut Vec<Snap<Mapped>>) -> R) -> R {
        self.snaps(f)
    }
}

/// An operation's snapshots in frame `frame`, of `candidates` (each texture
/// once): each is prepared first (`prepare`: the tracker's state, the
/// buffer made and mapped; `None` takes no number). Then, with the
/// records' lock and the holder's (`book`) held, in that order as at the
/// hand-overs, and unless snapshots have stopped (checked under them), the
/// prepared ones are numbered up to the frame's limit, recorded (`record`,
/// given each its number) and added. What `record` gave beside each record
/// (its marker line), and whether the limit is to be told now. Buffers the
/// limit refuses go unused; none is made once the frame's limit was told.
fn admit<C, P, B: SnapBuffer, M>(
    records: &impl SnapRecords<B>,
    book: &Mutex<Book<B>>,
    (frame, most): (u64, u32),
    candidates: Vec<C>,
    prepare: impl FnMut(C) -> Option<P>,
    mut record: impl FnMut(P, u32) -> (Snap<B>, M),
) -> (Vec<M>, bool) {
    {
        let book = book.lock().unwrap_or_else(|e| e.into_inner());
        if book.stopped || book.counts.get(&frame).is_some_and(|c| c.1) {
            return (Vec::new(), false);
        }
    }
    let ready: Vec<P> = candidates.into_iter().filter_map(prepare).collect();
    if ready.is_empty() {
        return (Vec::new(), false);
    }
    records.with(|snaps| {
        let mut book = book.lock().unwrap_or_else(|e| e.into_inner());
        if book.stopped {
            return (Vec::new(), false);
        }
        let (numbers, tell) = numbered(&mut book.counts, frame, most, ready.len());
        let marks = (ready.into_iter().zip(numbers))
            .map(|(p, k)| {
                let (snap, mark) = record(p, k);
                snaps.push(snap);
                mark
            })
            .collect();
        (marks, tell)
    })
}

/// An operation's op lines for its snapshots: the accepted ones' markers,
/// then `SNAP LIMIT` if the limit was reached now.
fn snap_lines(frame: u64, most: u32, mut marks: Vec<String>, tell: bool) -> Vec<String> {
    if tell {
        marks.push(format!(
            "SNAP LIMIT frame {frame}: {most} snapshots taken, none more in this frame (VICTORY_SNAP_MOST)"
        ));
    }
    marks
}

/// Logs why a texture an operation writes gets no snapshot, once per reason
/// and shape.
fn skipped(why: &'static str, width: u64, height: u32, format: u32) {
    static SEEN: Mutex<std::collections::BTreeSet<(&str, u64, u32, u32)>> =
        Mutex::new(std::collections::BTreeSet::new());
    if SEEN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert((why, width, height, format))
    {
        tracing::info!(
            width,
            height,
            format,
            "snapshot (VICTORY_SNAP) left out: {why} (logged once per shape)"
        );
    }
}

/// Snapshots not taken: the list had not used the texture before.
static UNTRACKED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// After the host call of an operation found eligible in frame `frame`
/// (`VICTORY_SNAP` set, the frame listed), recorded into `list`, that wrote
/// `views`: a snapshot of each texture that matches the spec, each once, up
/// to the frame's limit ([`admit`]), recorded in the state the list's
/// tracker has for it (a texture the list has not used yet takes none: its
/// prelude sets that state at submission). The list keeps them until it is
/// reset; their markers go to the frame's op file.
/// shortcut: copies, clears and resolves into a named texture get no
/// snapshot (their op lines show where they are); add them if a fault hides
/// between two snapshots of one list with no draw or dispatch between.
/// shortcut: only subresource 0 of a 2D single-sample texture is taken;
/// widen if another level, slice or plane is what goes wrong.
pub(crate) fn snaps_after(list: &HostList, frame: u64, views: &[SnapView]) {
    let Some(spec) = spec() else { return };
    // (Checked again under the locks, in `admit`.)
    if book().stopped {
        return;
    }
    let mut chosen = Vec::new();
    for view in views {
        let Some(copy) = crate::resource::host_copy(view.title as crate::object::This) else {
            continue;
        };
        // SAFETY: a live resource.
        let d = unsafe { copy.texture.GetDesc() };
        let format = d.Format.0 as u32;
        if !matches(spec, d.Width, d.Height, format) {
            continue;
        }
        let [mip, slice, plane] = view.sub;
        let why = view
            .skip
            .or(if d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D {
                Some("not a 2D texture")
            } else if d.SampleDesc.Count > 1 {
                Some("multisampled")
            } else if !covers_zero(mip, slice, plane) {
                Some("the view does not include level 0, slice 0, plane 0")
            } else {
                None
            });
        match why {
            Some(why) => skipped(why, d.Width, d.Height, format),
            None => chosen.push((Arc::as_ptr(&copy) as usize, (view.title, copy, d))),
        }
    }
    let chosen = first_of_each(chosen);
    if chosen.is_empty() {
        return;
    }
    let Some(host) = crate::host::host() else {
        return;
    };
    let prepare = |(_, (title, copy, d)): (
        usize,
        (
            usize,
            Arc<crate::resource::HostTexture>,
            D3D12_RESOURCE_DESC,
        ),
    )| {
        let Some(state) = list.tracked_state(&copy) else {
            if UNTRACKED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 {
                tracing::warn!(
                    "a snapshot (VICTORY_SNAP) not taken: its list had not used the texture before (counted in the `snapshot saved` lines)"
                );
            }
            return None;
        };
        let Some((buffer, laid)) = snap_prepare(&host.device, &copy.texture) else {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                tracing::warn!(
                    "a snapshot (VICTORY_SNAP) not taken: no readback buffer (logged once)"
                )
            });
            return None;
        };
        Some((
            title,
            copy,
            d,
            D3D12_RESOURCE_STATES(state as i32),
            buffer,
            laid,
        ))
    };
    let record = |(title, copy, d, state, buffer, laid): (
        usize,
        Arc<crate::resource::HostTexture>,
        D3D12_RESOURCE_DESC,
        D3D12_RESOURCE_STATES,
        Mapped,
        Laid,
    ),
                  k: u32| {
        snap_record(&list.list, &copy.texture, state, &buffer, &laid);
        let (w, h, f) = (d.Width, d.Height, d.Format.0);
        let host_raw = windows::core::Interface::as_raw(&copy.texture) as usize;
        let name = format!(
            "frame-{frame}-snap-{k}-{:?}-{w}x{h}-f{f}",
            title as crate::object::This
        );
        let mark = format!(
            "SNAP {k} frame {frame} of {title:#x} host {host_raw:#x} {w}x{h} f{f} after this list's last draw/dispatch line"
        );
        (
            Snap {
                buffer,
                laid,
                name,
                taken: false,
            },
            mark,
        )
    };
    let (marks, tell) = admit(list, &BOOK, (frame, most()), chosen, prepare, record);
    let id = std::ptr::from_ref(list) as usize;
    for line in snap_lines(frame, most(), marks, tell) {
        op_selected(frame, id, || line);
    }
}

/// A readback buffer for subresource 0 of `texture`, made and mapped for
/// its life before anything is recorded ([`snap_record`]).
pub(crate) fn snap_prepare(
    device: &ID3D12Device,
    texture: &ID3D12Resource,
) -> Option<(Mapped, Laid)> {
    let laid = laid_out(device, texture, 0);
    let buffer = readback_buffer(device, laid.total)?;
    let mut data = std::ptr::null_mut();
    // SAFETY: a fresh readback buffer, mapped once for its life.
    unsafe { buffer.Map(0, None, Some(&mut data)) }.ok()?;
    if data.is_null() {
        return None;
    }
    let len = laid.total as usize;
    Some((
        Mapped {
            buffer,
            data: data as usize,
            len,
        },
        laid,
    ))
}

/// Records on `list` a copy of subresource 0 of `texture` (in `state`,
/// where it is left) into `buffer`, laid out as `laid`: a barrier to the
/// copy-source state, the copy, a barrier back.
pub(crate) fn snap_record(
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
    state: D3D12_RESOURCE_STATES,
    buffer: &Mapped,
    laid: &Laid,
) {
    let copy = D3D12_RESOURCE_STATE_COPY_SOURCE;
    if state != copy {
        // SAFETY: an open list and a live texture.
        unsafe { list.ResourceBarrier(&[crate::host::transition(texture, state, copy)]) };
    }
    copy_into(list, texture, 0, &buffer.buffer, laid.footprint);
    if state != copy {
        // SAFETY: as above.
        unsafe { list.ResourceBarrier(&[crate::host::transition(texture, copy, state)]) };
    }
}

/// [`snap_prepare`], then [`snap_record`] (the GPU test's one call).
#[cfg(test)]
fn snap_core(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
    state: D3D12_RESOURCE_STATES,
) -> Option<(Mapped, Laid)> {
    let (buffer, laid) = snap_prepare(device, texture)?;
    snap_record(list, texture, state, &buffer, &laid);
    Some((buffer, laid))
}

/// Next to each `read_backs` of `list` (`crate::host`): a run of it that
/// was signalled `fence_value` is handed over, its submission or flight
/// naming it `times` times. With snapshots on, the host fence's completed
/// value is read here, at this list's hand-over; the run is judged (a list
/// without snapshots too), its snapshots are taken or their buffers held
/// ([`Book::ran`]), and buffers held for runs the fence has passed go.
pub(crate) fn snaps_ran(list: &HostList, fence_value: u64, times: usize) {
    if !snap_on() {
        return;
    }
    let Some(completed) = crate::host::host().map(crate::host::Host::fence_completed) else {
        return;
    };
    let unconfirmed = list.snaps(|snaps| book().ran(snaps, fence_value, completed, times));
    if unconfirmed {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            tracing::warn!(
                fence_value,
                completed,
                "a run of a list not confirmed done with snapshots (VICTORY_SNAP) on: its snapshots' buffers, if any, are held until the host fence reaches it, and no snapshot is taken from now on"
            )
        });
    }
}

/// At a list's reset: its snapshot records go, with their buffers (but for
/// the holder's references); those never taken are counted.
pub(crate) fn snaps_dropped(snaps: Vec<Snap<Mapped>>) {
    let untaken = snaps.iter().filter(|s| !s.taken).count();
    if untaken > 0 {
        tracing::info!(
            untaken,
            "snapshots (VICTORY_SNAP) dropped untaken: their list was reset with no confirmed run"
        );
    }
}

/// Whether snapshots taken wait to be saved, or held buffers to go (at a
/// present).
pub(crate) fn snaps_due() -> bool {
    snap_on() && {
        let book = book();
        !book.done.is_empty() || !book.held.is_empty()
    }
}

/// At a present (after `before_sync`): held buffers the host fence has
/// passed go, and the snapshots taken are saved, `<name>.bin` (the packed
/// rows) and `<name>.png` (through [`to_rgba`], full size; formats it does
/// not decode get the `.bin` only, logged once per format).
pub(crate) fn dump_snaps() {
    let completed = crate::host::host().map(crate::host::Host::fence_completed);
    let done = {
        let mut book = book();
        if let Some(completed) = completed {
            book.release_covered(completed);
        }
        std::mem::take(&mut book.done)
    };
    let Some(folder) = folder() else { return };
    let untracked = UNTRACKED.load(std::sync::atomic::Ordering::Relaxed);
    for (name, laid, rows) in done {
        let path = folder.join(format!("{name}.bin"));
        match std::fs::write(&path, &rows) {
            Ok(()) => tracing::info!(path = %path.display(), untracked, "snapshot saved"),
            Err(e) => tracing::warn!(error = %e, path = %path.display(), "snapshot not saved"),
        }
        let f = laid.footprint.Footprint;
        let (w, h, format) = (f.Width as usize, f.Height as usize, f.Format.0 as u32);
        let rgba = (laid.rows as usize == h)
            .then(|| to_rgba(format, w, h, laid.row as usize, &rows))
            .flatten();
        let Some(rgba) = rgba else {
            static FORMATS: Mutex<std::collections::BTreeSet<u32>> =
                Mutex::new(std::collections::BTreeSet::new());
            if FORMATS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(format)
            {
                tracing::info!(
                    format,
                    "snapshots of this format saved as .bin only: the pictures do not decode it (logged once)"
                );
            }
            continue;
        };
        let rgb: Vec<u8> = rgba
            .chunks_exact(4)
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        let path = folder.join(format!("{name}.png"));
        if let Err(e) = std::fs::write(&path, png(f.Width, f.Height, &rgb)) {
            tracing::warn!(error = %e, path = %path.display(), "snapshot picture not saved");
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn crc_matches_the_png_check_value() {
        assert_eq!(super::crc32(b"IEND"), 0xae42_6082);
    }

    #[test]
    fn a_trigger_file_takes_a_frame_not_yet_recording() {
        // No file: nothing. A file: a few frames ahead of the last present.
        assert_eq!(super::ask_frame(u64::MAX, 100, false), None);
        assert_eq!(super::ask_frame(u64::MAX, 100, true), Some(100 + super::ASK_LEAD));
        // A capture still ahead keeps the file for later; a passed one does not.
        assert_eq!(super::ask_frame(103, 100, true), None);
        assert_eq!(super::ask_frame(103, 103, true), Some(103 + super::ASK_LEAD));
    }

    #[test]
    fn a_volume_is_saved_at_its_first_middle_and_last_slices() {
        assert_eq!(super::volume_slices(33), vec![0, 16, 32]);
        assert_eq!(super::volume_slices(64), vec![0, 31, 63]);
        assert_eq!(super::volume_slices(2), vec![0, 1]);
        assert_eq!(super::volume_slices(1), vec![0]);
        assert_eq!(super::volume_slices(0), vec![0]);
    }

    #[test]
    fn volume_slices_are_cut_from_the_stacked_picture() {
        // Two slices of 2 x 1 pixels: slice 1 is the last 8 bytes.
        let rgba: Vec<u8> = (0..16).collect();
        assert_eq!(super::volume_slice(&rgba, 2, 1, 0), Some(&rgba[..8]));
        assert_eq!(super::volume_slice(&rgba, 2, 1, 1), Some(&rgba[8..]));
        assert_eq!(super::volume_slice(&rgba, 2, 1, 2), None);
    }

    #[test]
    fn a_volume_slice_is_named_with_its_depth_and_slice() {
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::*;
        let d = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE3D,
            Width: 33,
            Height: 33,
            DepthOrArraySize: 33,
            Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            ..Default::default()
        };
        let resource = 0x1234usize as crate::object::This;
        assert_eq!(
            super::volume_name(7, 3, resource, &d, 16),
            format!("frame-7-03-{resource:?}-33x33x33-f10-z16")
        );
    }

    #[test]
    fn the_diagonal_of_a_half_float_volume_is_read_across_slices() {
        // 2 x 2 x 2 texels of R16G16B16A16_FLOAT, rows 16 bytes apart (two
        // texels): texel (x, y, z) has red x, green y, blue z + 1.
        let (w, h, d, pitch) = (2usize, 2usize, 2usize, 16usize);
        let mut rows = vec![0u8; pitch * h * d];
        let one = 0x3c00u16; // 1.0
        let two = 0x4000u16; // 2.0
        let as_half = |v: usize| [0, one, two][v];
        for z in 0..d {
            for y in 0..h {
                for x in 0..w {
                    let at = (z * h + y) * pitch + x * 8;
                    for (c, v) in [as_half(x), as_half(y), as_half(z + 1), one].into_iter().enumerate() {
                        rows[at + 2 * c..at + 2 * c + 2].copy_from_slice(&v.to_le_bytes());
                    }
                }
            }
        }
        assert_eq!(
            super::volume_diagonal(10, w, h, d, pitch, &rows),
            vec![[0.0, 0.0, 1.0], [1.0, 1.0, 2.0]]
        );
        // Not a float RGBA format: nothing.
        assert!(super::volume_diagonal(28, w, h, d, pitch, &rows).is_empty());
    }

    /// R16G16B16A16_UNORM is integers, not half floats; 89 is 10:10:10:2,
    /// not B8G8R8A8.
    #[test]
    fn unorm16_and_xr_bias_targets_decode_as_their_formats() {
        // Red 0x8000 (a half-float -0), green 0x4000, blue 0.
        let unorm16 = [0x00, 0x80, 0x00, 0x40, 0, 0, 0xff, 0xff];
        assert_eq!(super::to_rgba(11, 1, 1, 8, &unorm16), Some(vec![255, 127, 0, 255]));
        // Red 0x3ff, green 0x1ff, blue 0, alpha 3.
        let xr = (0x3ffu32 | 0x1ff << 10 | 3 << 30).to_le_bytes();
        assert_eq!(super::to_rgba(89, 1, 1, 4, &xr), Some(vec![255, 127, 0, 255]));
        // B8G8R8A8 still swaps to RGBA.
        assert_eq!(super::to_rgba(87, 1, 1, 4, &[1, 2, 3, 4]), Some(vec![3, 2, 1, 255]));
    }

    #[test]
    fn snap_names_shapes_or_every_target() {
        use super::{Spec, matches, parse};
        assert_eq!(parse("targets"), Some(Spec::Targets));
        assert_eq!(parse(" Targets "), Some(Spec::Targets));
        assert_eq!(
            parse("1920x1080f28, 64x64f10"),
            Some(Spec::Shapes(vec![(1920, 1080, 28), (64, 64, 10)]))
        );
        // A part that is no shape is left out; nothing left: off.
        assert_eq!(parse("big,8x8f2"), Some(Spec::Shapes(vec![(8, 8, 2)])));
        assert_eq!(parse("big"), None);
        assert_eq!(parse(""), None);
        let spec = parse("1920x1080f28").unwrap();
        assert!(matches(&spec, 1920, 1080, 28));
        assert!(!matches(&spec, 1920, 1080, 87));
        assert!(matches(&Spec::Targets, 1, 1, 0));
    }

    /// The laid out rows of a 37 x 5 RGBA8 texture (148 bytes a row, 256
    /// apart, the last one short).
    fn laid_37x5() -> super::Laid {
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::*;
        super::Laid {
            footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    Width: 37,
                    Height: 5,
                    Depth: 1,
                    RowPitch: 256,
                },
            },
            rows: 5,
            row: 148,
            total: 4 * 256 + 148,
        }
    }

    #[test]
    fn packed_rows_leave_out_the_pitch_padding() {
        let laid = laid_37x5();
        let mut bytes = vec![0xee; laid.total as usize];
        for r in 0..5 {
            for i in 0..148 {
                bytes[r * 256 + i] = (r * 7 + i) as u8;
            }
        }
        let packed = super::pack(&bytes, &laid).unwrap();
        assert_eq!(packed.len(), super::packed_len(5, 148));
        for r in 0..5 {
            assert_eq!(
                packed[r * 148..(r + 1) * 148],
                bytes[r * 256..r * 256 + 148]
            );
        }
        // Rows placed further into the buffer.
        let mut moved = laid;
        moved.footprint.Offset = 512;
        moved.total += 512;
        let mut later = vec![0xee; 512];
        later.extend_from_slice(&bytes);
        assert_eq!(super::pack(&later, &moved), Some(packed.clone()));
        // Rows past the buffer or past its size: nothing.
        assert_eq!(super::pack(&bytes[..1000], &laid), None);
        assert_eq!(
            super::pack(
                &bytes,
                &super::Laid {
                    total: 4 * 256 + 100,
                    ..laid
                }
            ),
            None
        );
        // The packed rows decode; short ones do not.
        assert_eq!(
            super::to_rgba(28, 37, 5, 148, &packed).map(|p| p.len()),
            Some(37 * 5 * 4)
        );
        assert_eq!(super::to_rgba(28, 37, 5, 148, &packed[..739]), None);
    }

    #[test]
    fn only_views_of_subresource_zero_are_snapshotted() {
        use windows::Win32::Graphics::Direct3D12::*;
        let zero = |s: [u32; 3]| super::covers_zero(s[0], s[1], s[2]);
        let rtv = |mip, plane| D3D12_RENDER_TARGET_VIEW_DESC {
            ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2D,
            Anonymous: D3D12_RENDER_TARGET_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_RTV {
                    MipSlice: mip,
                    PlaneSlice: plane,
                },
            },
            ..Default::default()
        };
        assert!(zero(super::rtv_sub(&rtv(0, 0))));
        assert!(!zero(super::rtv_sub(&rtv(1, 0))));
        assert!(!zero(super::rtv_sub(&rtv(0, 1))));
        let slice = D3D12_RENDER_TARGET_VIEW_DESC {
            ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2DARRAY,
            Anonymous: D3D12_RENDER_TARGET_VIEW_DESC_0 {
                Texture2DArray: D3D12_TEX2D_ARRAY_RTV {
                    MipSlice: 0,
                    FirstArraySlice: 1,
                    ArraySize: 1,
                    PlaneSlice: 0,
                },
            },
            ..Default::default()
        };
        assert!(!zero(super::rtv_sub(&slice)));
        // An unordered access view as the title's words give it: format,
        // dimension (4: 2D), then mip 1.
        let uav = crate::descriptor::host::uav_desc(&[28, 4, 1, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(super::uav_sub(&uav), [1, 0, 0]);
        let dsv = D3D12_DEPTH_STENCIL_VIEW_DESC {
            ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2DARRAY,
            Anonymous: D3D12_DEPTH_STENCIL_VIEW_DESC_0 {
                Texture2DArray: D3D12_TEX2D_ARRAY_DSV {
                    MipSlice: 0,
                    FirstArraySlice: 1,
                    ArraySize: 1,
                },
            },
            ..Default::default()
        };
        assert!(!zero(super::dsv_sub(&dsv)));
        let whole = D3D12_DEPTH_STENCIL_VIEW_DESC {
            ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        assert!(zero(super::dsv_sub(&whole)));
    }

    #[test]
    fn a_frame_numbers_its_snapshots_up_to_its_limit() {
        // 30 taken in frame 5 already: three ready, two numbered.
        let mut counts = std::collections::BTreeMap::from([(5, (30, false))]);
        assert_eq!(super::numbered(&mut counts, 5, 32, 3), (vec![31, 32], true));
        // The limit is told once.
        assert_eq!(super::numbered(&mut counts, 5, 32, 1), (vec![], false));
        // A new frame starts at 1.
        assert_eq!(super::numbered(&mut counts, 6, 32, 1), (vec![1], false));
        for frame in 7..=11 {
            super::numbered(&mut counts, frame, 32, 1);
        }
        // Back after five later frames: frame 6 numbers on, frame 5 stays
        // capped (its limit not told again).
        assert_eq!(super::numbered(&mut counts, 6, 32, 2), (vec![2, 3], false));
        assert_eq!(super::numbered(&mut counts, 5, 32, 2), (vec![], false));
    }

    #[test]
    fn render_targets_count_only_for_graphics_operations() {
        assert_eq!(super::written(true, || vec![1], vec![]), vec![1]);
        assert_eq!(super::written(true, || vec![1], vec![2]), vec![1, 2]);
        let none = || -> Vec<i32> { unreachable!("a dispatch does not look at render targets") };
        assert_eq!(super::written(false, none, vec![2]), vec![2]);
        // A draw with target A bound, then a dispatch writing B with A still
        // bound: the dispatch collects B only.
        use super::SnapView;
        let kept = super::merger(&[(0xa, None)], None);
        let a = SnapView {
            title: 0xa,
            sub: [0; 3],
            skip: None,
        };
        let b = SnapView {
            title: 0xb,
            sub: [0; 3],
            skip: None,
        };
        let merger = || super::merger_views(&kept, (false, false));
        assert_eq!(super::written(true, merger, vec![]), vec![a]);
        assert_eq!(super::written(false, merger, vec![b.clone()]), vec![b]);
    }

    #[test]
    fn the_kept_binding_gives_each_target_and_the_depth_views_flags() {
        use super::SnapView;
        use windows::Win32::Graphics::Direct3D12::*;
        let rtv = D3D12_RENDER_TARGET_VIEW_DESC {
            ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2DARRAY,
            Anonymous: D3D12_RENDER_TARGET_VIEW_DESC_0 {
                Texture2DArray: D3D12_TEX2D_ARRAY_RTV {
                    MipSlice: 1,
                    FirstArraySlice: 2,
                    ArraySize: 1,
                    PlaneSlice: 0,
                },
            },
            ..Default::default()
        };
        let dsv = |flags| D3D12_DEPTH_STENCIL_VIEW_DESC {
            ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
            Flags: flags,
            ..Default::default()
        };
        let target = |title, sub| SnapView {
            title,
            sub,
            skip: None,
        };
        let kept = super::merger(
            &[(0xa, None), (0xb, Some(rtv))],
            Some((0xd, Some(dsv(D3D12_DSV_FLAG_NONE)))),
        );
        // Only the kept binding is read: a pipeline writing no depth...
        assert_eq!(
            super::merger_views(&kept, (false, false)),
            vec![target(0xa, [0; 3]), target(0xb, [1, 2, 0])]
        );
        // ... or one writing it: the depth view too.
        assert_eq!(
            super::merger_views(&kept, (true, false))[2],
            target(0xd, [0; 3])
        );
        // A depth-read-only view: only a stencil write, left out with why.
        let depth_read = super::merger(&[], Some((0xd, Some(dsv(D3D12_DSV_FLAG_READ_ONLY_DEPTH)))));
        assert_eq!(super::merger_views(&depth_read, (true, false)), vec![]);
        let why = Some("only its stencil plane is written");
        assert_eq!(
            super::merger_views(&depth_read, (true, true)),
            vec![SnapView {
                title: 0xd,
                sub: [0; 3],
                skip: why
            }]
        );
        // Both planes read-only: nothing.
        let flags = D3D12_DSV_FLAG_READ_ONLY_DEPTH.0 | D3D12_DSV_FLAG_READ_ONLY_STENCIL.0;
        let both = super::merger(&[], Some((0xd, Some(dsv(D3D12_DSV_FLAGS(flags))))));
        assert_eq!(super::merger_views(&both, (true, true)), vec![]);
    }

    #[test]
    fn a_run_takes_once_confirmed_and_holds_otherwise() {
        assert_eq!(super::after_run(10, 10, false), (true, false));
        assert_eq!(super::after_run(10, 12, true), (false, false));
        assert_eq!(super::after_run(10, 9, false), (false, true));
        assert_eq!(super::after_run(10, 9, true), (false, true));
        // A removed device's fence: not a confirmation.
        assert_eq!(super::after_run(10, u64::MAX, false), (false, true));
    }

    /// A stand-in snapshot buffer: shared bytes.
    impl super::SnapBuffer for std::sync::Arc<Vec<u8>> {
        fn key(&self) -> usize {
            std::sync::Arc::as_ptr(self) as usize
        }

        fn bytes(&self) -> (*const u8, usize) {
            (self.as_ptr(), self.len())
        }
    }

    type Stand = std::sync::Arc<Vec<u8>>;

    /// A stand-in list's snapshot records.
    impl super::SnapRecords<Stand> for std::sync::Mutex<Vec<super::Snap<Stand>>> {
        fn with<R>(&self, f: impl FnOnce(&mut Vec<super::Snap<Stand>>) -> R) -> R {
            f(&mut self.lock().unwrap())
        }
    }

    fn stand_snap(buffer: &Stand, name: &str) -> super::Snap<Stand> {
        super::Snap {
            buffer: buffer.clone(),
            laid: laid_37x5(),
            name: name.to_owned(),
            taken: false,
        }
    }

    #[test]
    fn snapshots_are_taken_once_and_held_while_unconfirmed() {
        use std::sync::Arc;
        let laid = laid_37x5();
        let buffer = Arc::new((0..laid.total).map(|i| i as u8).collect::<Vec<u8>>());
        let mut snaps = vec![stand_snap(&buffer, "s")];
        let mut book = super::Book::new();
        // Not confirmed: held (the test, the record, the holder), and no
        // snapshot from now on.
        assert!(book.ran(&mut snaps, 10, 9, 1));
        assert!(book.stopped && book.done.is_empty());
        assert_eq!(Arc::strong_count(&buffer), 3);
        // Confirmed: taken, packed, and the holder lets go.
        assert!(!book.ran(&mut snaps, 12, 12, 1));
        assert_eq!(book.done.len(), 1);
        assert_eq!(book.done[0].2, super::pack(&buffer, &laid).unwrap());
        assert!(snaps[0].taken);
        assert_eq!(Arc::strong_count(&buffer), 2);
        // Another run of the list takes nothing more.
        assert!(!book.ran(&mut snaps, 13, 13, 1));
        assert_eq!(book.done.len(), 1);
        drop(snaps);
        assert_eq!(Arc::strong_count(&buffer), 1);

        // Two runs not confirmed: one entry, at the later fence value, kept
        // past the list's reset until the fence reaches it.
        let other = Arc::new(vec![0u8; laid.total as usize]);
        let mut snaps = vec![stand_snap(&other, "t")];
        let mut book = super::Book::new();
        book.ran(&mut snaps, 10, 9, 1);
        book.ran(&mut snaps, 11, 9, 1);
        assert_eq!(book.held.len(), 1);
        assert_eq!(book.held[0].1, 11);
        drop(snaps);
        assert_eq!(Arc::strong_count(&other), 2);
        book.release_covered(10);
        assert_eq!(book.held.len(), 1);
        book.release_covered(u64::MAX);
        assert_eq!(book.held.len(), 1);
        book.release_covered(11);
        assert!(book.held.is_empty());
        assert_eq!(Arc::strong_count(&other), 1);
    }

    #[test]
    fn a_list_named_twice_in_a_submission_has_its_snapshots_say_so() {
        let buffer = std::sync::Arc::new(vec![0u8; laid_37x5().total as usize]);
        let mut book = super::Book::new();
        let mut twice = vec![stand_snap(&buffer, "frame-7-snap-1")];
        book.ran(&mut twice, 3, 3, 2);
        let mut once = vec![stand_snap(&buffer, "frame-7-snap-2")];
        book.ran(&mut once, 4, 4, 1);
        let names: Vec<&str> = book.done.iter().map(|d| d.0.as_str()).collect();
        assert_eq!(names, ["frame-7-snap-1-ran2x", "frame-7-snap-2"]);
    }

    #[test]
    fn snapshots_are_numbered_only_once_ready_and_never_after_a_stop() {
        use std::sync::{Arc, Mutex};
        let buffer = Arc::new(vec![0u8; laid_37x5().total as usize]);
        let records = Mutex::new(Vec::new());
        let book = Mutex::new(super::Book::new());
        // Each texture once (by host copy) before anything is numbered; with
        // a limit of one, the first, not ready (no tracker entry or buffer),
        // takes no number and the second gets 1; the third is refused.
        let candidates = super::first_of_each(vec![(1, "a"), (2, "b"), (1, "a again"), (3, "c")]);
        assert_eq!(candidates, [(1, "a"), (2, "b"), (3, "c")]);
        let (marks, tell) = super::admit(
            &records,
            &book,
            (7, 1),
            candidates,
            |(_, name)| (name != "a").then_some(name),
            |name, k| (stand_snap(&buffer, name), format!("SNAP {k} {name}")),
        );
        assert_eq!(marks, ["SNAP 1 b"]);
        assert!(tell);
        assert_eq!(records.lock().unwrap().len(), 1);
        // The limit line follows the accepted markers.
        assert_eq!(
            super::snap_lines(7, 1, marks, tell),
            [
                "SNAP 1 b",
                "SNAP LIMIT frame 7: 1 snapshots taken, none more in this frame (VICTORY_SNAP_MOST)"
            ]
        );
        // Stopped by a hand-over before the operation is admitted: nothing
        // numbered, recorded or added.
        book.lock().unwrap().stopped = true;
        let (marks, tell) = super::admit(
            &records,
            &book,
            (8, 32),
            vec!["d"],
            Some,
            |_, _| -> (super::Snap<Stand>, String) { unreachable!("recorded after a stop") },
        );
        assert!(marks.is_empty() && !tell);
        assert_eq!(records.lock().unwrap().len(), 1);
        assert!(!book.lock().unwrap().counts.contains_key(&8));
    }

    #[test]
    fn a_list_named_more_than_once_is_handed_over_once_after_its_last_run() {
        // Namings A, B, A signalled 10, 11, 12: B at 11 once, A at 12 twice.
        let (names, values) = (['A', 'B', 'A'], [10u64, 11, 12]);
        let handed: Vec<(char, u64, usize)> = (0..names.len())
            .filter_map(|p| {
                super::last_run(&names, p, |a, b| a == b).map(|times| (names[p], values[p], times))
            })
            .collect();
        assert_eq!(handed, [('B', 11, 1), ('A', 12, 2)]);
        // A handed over with the fence at 10: nothing of A taken, its buffer held.
        let buffer = std::sync::Arc::new(vec![0u8; laid_37x5().total as usize]);
        let mut book = super::Book::new();
        let mut a = vec![stand_snap(&buffer, "frame-7-snap-1")];
        assert!(book.ran(&mut a, 12, 10, 2));
        assert!(book.done.is_empty() && !a[0].taken);
        assert_eq!(book.held.len(), 1);
        assert_eq!(book.held[0].1, 12);
    }

    #[test]
    fn an_unconfirmed_run_of_a_list_without_snapshots_stops_them() {
        use std::sync::Mutex;
        let book = Mutex::new(super::Book::<Stand>::new());
        assert!(!book.lock().unwrap().ran(&mut [], 10, 10, 1));
        assert!(!book.lock().unwrap().stopped);
        assert!(book.lock().unwrap().ran(&mut [], 12, 10, 1));
        assert!(book.lock().unwrap().stopped);
        let buffer = std::sync::Arc::new(vec![0u8; laid_37x5().total as usize]);
        let records = Mutex::new(Vec::<super::Snap<Stand>>::new());
        let (marks, tell) = super::admit(&records, &book, (7, 32), vec!["a"], Some, |name, k| {
            (stand_snap(&buffer, name), format!("SNAP {k} {name}"))
        });
        assert!(marks.is_empty() && !tell);
        assert!(records.lock().unwrap().is_empty());
    }

    #[test]
    fn no_buffer_is_made_once_a_frames_limit_was_told() {
        use std::sync::Mutex;
        let buffer = std::sync::Arc::new(vec![0u8; laid_37x5().total as usize]);
        let records = Mutex::new(Vec::<super::Snap<Stand>>::new());
        let book = Mutex::new(super::Book::new());
        let record = |name: &str, k: u32| (stand_snap(&buffer, name), format!("SNAP {k} {name}"));
        // Limit 1: the second is refused and the limit told.
        let (marks, tell) = super::admit(&records, &book, (7, 1), vec!["a", "b"], Some, record);
        assert_eq!(marks, ["SNAP 1 a"]);
        assert!(tell);
        // From then on nothing of frame 7 is prepared (no buffer made).
        let (marks, tell) = super::admit(
            &records,
            &book,
            (7, 1),
            vec!["c"],
            |_| -> Option<&'static str> { unreachable!("prepared after the limit was told") },
            record,
        );
        assert!(marks.is_empty() && !tell);
        // Another frame's still are.
        let (marks, _) = super::admit(&records, &book, (8, 1), vec!["d"], Some, record);
        assert_eq!(marks, ["SNAP 1 d"]);
        assert_eq!(records.lock().unwrap().len(), 2);
    }

    #[test]
    fn op_lines_go_to_their_frames_file_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let read = |frame: u64| {
            std::fs::read_to_string(dir.path().join(format!("frame-{frame}-ops.txt"))).unwrap()
        };
        let mut files = super::OpFiles::new();
        files.write(dir.path(), 7, 1, "a");
        files.write(dir.path(), 8, 1, "b");
        files.write(dir.path(), 7, 2, "c");
        assert_eq!(read(7), "1 list 0x1 a\n2 list 0x2 c\n");
        assert_eq!(read(8), "1 list 0x1 b\n");
        // A late line of a frame whose file was closed is added to it.
        for frame in 9..=12 {
            files.write(dir.path(), frame, 1, "x");
        }
        assert!(!files.open.iter().any(|f| f.0 == 7));
        files.write(dir.path(), 7, 3, "late");
        assert_eq!(read(7), "1 list 0x1 a\n2 list 0x2 c\n3 list 0x3 late\n");
        // An operation chosen in frame 7 keeps writing there after the
        // trigger moved on; other lines follow the frame being built.
        let listed = |frame: u64| frame == 7;
        assert_eq!(super::line_frame(None, 7, listed), Some(7));
        assert_eq!(super::line_frame(None, 8, listed), None);
        let to = super::line_frame(Some(7), 8, listed).unwrap();
        files.write(dir.path(), to, 4, "SNAP 1");
        assert_eq!(read(7).lines().last(), Some("4 list 0x4 SNAP 1"));
    }

    /// On the software adapter: each snapshot holds the texture as it was
    /// where it was recorded, and the texture's state is as before.
    #[test]
    fn a_snapshot_holds_the_texture_as_it_was_when_recorded() {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::*;
        use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
        use windows::core::Interface;
        let _turn = crate::indirect::tests::warp_turn();
        let device = crate::host::warp_adapter().ok().and_then(|adapter| {
            let mut device: Option<ID3D12Device> = None;
            // SAFETY: plain creation on the software adapter.
            unsafe { D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device) }.ok()?;
            device
        });
        let Some(device) = device else {
            eprintln!("no software adapter: snapshot test skipped");
            return;
        };
        let (w, h) = (37u32, 5u32);
        let solid = |rgba: [u8; 4]| rgba.repeat((w * h) as usize);
        // SAFETY: test setup, then one submission waited for before the
        // buffers are read.
        unsafe {
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })
                .unwrap();
            let allocator: ID3D12CommandAllocator = device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .unwrap();
            let list: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                .unwrap();
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: w.into(),
                Height: h,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                ..Default::default()
            };
            let target = D3D12_RESOURCE_STATE_RENDER_TARGET;
            let mut texture: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_DEFAULT,
                        ..Default::default()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    target,
                    None,
                    &mut texture,
                )
                .unwrap();
            let texture = texture.unwrap();
            let heap: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                    NumDescriptors: 1,
                    ..Default::default()
                })
                .unwrap();
            let rtv = heap.GetCPUDescriptorHandleForHeapStart();
            device.CreateRenderTargetView(&texture, None, rtv);
            list.ClearRenderTargetView(rtv, &[1.0, 0.0, 0.0, 1.0], None);
            let (first, laid) = super::snap_core(&device, &list, &texture, target).unwrap();
            list.ClearRenderTargetView(rtv, &[0.0, 1.0, 0.0, 1.0], None);
            let (second, _) = super::snap_core(&device, &list, &texture, target).unwrap();
            // Left as a render target: cleared once more, then read back.
            list.ClearRenderTargetView(rtv, &[0.0, 0.0, 1.0, 1.0], None);
            list.ResourceBarrier(&[crate::host::transition(
                &texture,
                target,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            let (last, _) = super::read_back(&device, &list, &texture).unwrap();
            list.Close().unwrap();
            queue.ExecuteCommandLists(&[Some(list.cast::<ID3D12CommandList>().unwrap())]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            let event = CreateEventW(None, false, false, None).unwrap();
            queue.Signal(&fence, 1).unwrap();
            fence.SetEventOnCompletion(1, event).unwrap();
            WaitForSingleObject(event, INFINITE);
            let _ = CloseHandle(event);
            assert_eq!((laid.rows, laid.row), (h, 148));
            let rows = |buffer: &super::Mapped| {
                let (data, len) = super::SnapBuffer::bytes(buffer);
                super::pack(std::slice::from_raw_parts(data, len), &laid).unwrap()
            };
            assert_eq!(rows(&first).len(), 37 * 4 * 5);
            assert_eq!(rows(&first), solid([255, 0, 0, 255]));
            assert_eq!(rows(&second), solid([0, 255, 0, 255]));
            let mut data = std::ptr::null_mut();
            last.Map(0, None, Some(&mut data)).unwrap();
            let bytes = std::slice::from_raw_parts(data as *const u8, laid.total as usize);
            assert_eq!(super::pack(bytes, &laid).unwrap(), solid([0, 0, 255, 255]));
            last.Unmap(0, None);
        }
    }
}
