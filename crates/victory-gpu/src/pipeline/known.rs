//! Every pipeline the title has ever created, kept on disk
//! (`VICTORY_PIPELINE_BOOK=1`), and their host pipelines made ahead of a run
//! (`victory warm`), so that the driver's own cache on disk has them before
//! a draw asks for one.
//!
//! The title creates 84,000 pipelines while it loads and draws with some
//! 2,000 of them; which ones is known from earlier runs (`library`), and
//! those are made during loading. One met for the first time (a place never
//! seen, or everything after a change of the translator or of the driver) is
//! compiled when a draw wants it. Making all of them in the running title
//! (`VICTORY_EARLY_ALL=1`) ended it inside the driver's compiler; made here,
//! a compiler that crashes or hangs ends a child process, costs that pipeline
//! alone and is named in `warm-bad.txt`.
//!
//! Two files beside the library, both only ever added to (a torn end is cut
//! off): `known-shaders.bin` (stage, hash, length, container) and
//! `known-pipelines.bin` (length, then the key, the shaders' stages and
//! hashes, and the graphics state). They hold the title's own code: they stay
//! in the cache folder.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::PCSTR;

use super::Shader;
use super::bytes::Place;
use super::host::{GraphicsState, HostPipeline};

const SHADERS: &str = "known-shaders.bin";
const PIPELINES: &str = "known-pipelines.bin";
/// Stages by their number in the files.
const STAGES: [&str; 8] =
    ["vertex", "pixel", "domain", "hull", "geometry", "compute", "amplification", "mesh"];

/// `VICTORY_PIPELINE_BOOK=1`: the pipelines the title creates are kept.
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_PIPELINE_BOOK").is_some_and(|v| v == "1"))
}

struct Book {
    dir: PathBuf,
    keys: HashSet<[u8; 16]>,
    /// Where each container starts in the file ([`WAITS`]: not written yet).
    shaders: HashMap<[u8; 32], u64>,
    /// The file of containers, to read them back ([`place_of`]).
    file: Option<Arc<std::fs::File>>,
    /// Not yet written: shaders, then pipelines.
    new: [Vec<u8>; 2],
    added: usize,
    /// A write failed: what it held is listed above and in no file, and
    /// nothing is written down any more in this run.
    failed: bool,
}

/// In [`Book::shaders`]: still in [`Book::new`].
const WAITS: u64 = u64::MAX;

static BOOK: OnceLock<Option<Mutex<Book>>> = OnceLock::new();

/// Where the container hashed `hash` lies on disk, if it does.
pub(super) fn place_of(hash: &[u8; 32]) -> Option<Place> {
    let mut book = BOOK.get()?.as_ref()?.lock().unwrap_or_else(|e| e.into_inner());
    let at = *book.shaders.get(hash).filter(|&&at| at != WAITS)?;
    if book.file.is_none() {
        // (Shares everything: what adds to the file, here and elsewhere, still can.)
        book.file = Some(Arc::new(std::fs::File::open(book.dir.join(SHADERS)).ok()?));
    }
    Some(Place::Open(book.file.clone()?, at))
}

fn book() -> Option<&'static Mutex<Book>> {
    BOOK.get_or_init(|| {
        let started = Instant::now();
        let Some(dir) = super::library::folder().filter(|_| on()) else {
            keep_snapshot(started, (closed(on()), [0; 4], HashSet::new()));
            return None;
        };
        if std::fs::create_dir_all(&dir).is_err() {
            keep_snapshot(started, ("read_error", [0; 4], HashSet::new()));
            return None;
        }
        let mut keys = HashSet::new();
        let mut shaders = HashMap::new();
        let walks = [
            walk_shaders(&dir, |_, hash, at, _| {
                shaders.insert(hash, at);
            }),
            walk_pipelines(&dir, |_, bytes| {
                keys.extend(bytes.first_chunk::<16>().copied());
            }),
        ];
        keep_snapshot(started, snapshot_of(&dir, &walks[1], &keys, super::library::EARLY_MAX));
        // In order, up to the first that fails (a file before it may have
        // been cut at its torn end already).
        let mut files = [SHADERS, PIPELINES].into_iter().zip(&walks);
        if let Some((file, walk)) = files.find(|(file, walk)| !settle(&dir.join(file), walk)) {
            tracing::warn!(
                file,
                failed = if walk.is_err() { "read" } else { "cut at its torn end" },
                ?walk,
                "a book file of title pipelines known from earlier runs could not be settled: \
                 nothing is written down in this run"
            );
            return None;
        }
        tracing::info!(pipelines = keys.len(), shaders = shaders.len(), "title pipelines known from earlier runs");
        let spawned = std::thread::Builder::new().name("victory-known".into()).spawn(|| {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(2));
                flush();
            }
        });
        spawned.ok()?;
        Some(Mutex::new(Book { dir, keys, shaders, file: None, new: Default::default(), added: 0, failed: false }))
    })
    .as_ref()
}

/// The title created a pipeline.
pub(super) fn note(key: &str, shaders: &[Arc<Shader>], graphics: Option<&GraphicsState>) {
    let Some(book) = book() else { return };
    let id = id_of(key);
    let mut book = book.lock().unwrap_or_else(|e| e.into_inner());
    if book.failed || shaders.is_empty() || !book.keys.insert(id) {
        return;
    }
    let mut entry = id.to_vec();
    entry.push(shaders.len() as u8);
    for s in shaders {
        let hash = *s.container.hash();
        let stage = STAGES.iter().position(|&x| x == s.stage).unwrap_or(0) as u8;
        entry.push(stage);
        entry.extend(hash);
        if let Entry::Vacant(place) = book.shaders.entry(hash) {
            // (In memory: what is on no disk is not let go.)
            let Some(bytes) = s.container.get() else { return };
            place.insert(WAITS);
            let new = &mut book.new[0];
            new.push(stage);
            new.extend(hash);
            new.extend((bytes.len() as u32).to_le_bytes());
            new.extend(&bytes[..]);
        }
    }
    entry.push(u8::from(graphics.is_some()));
    if let Some(g) = graphics {
        g.put(&mut entry);
    }
    book.new[1].extend((entry.len() as u32).to_le_bytes());
    book.new[1].extend(entry);
    book.added += 1;
}

/// Writes what was noted.
fn flush() {
    let Some(Some(book)) = BOOK.get() else { return };
    let (dir, new, added) = {
        let mut book = book.lock().unwrap_or_else(|e| e.into_inner());
        if book.added == 0 {
            return;
        }
        (book.dir.clone(), std::mem::take(&mut book.new), std::mem::take(&mut book.added))
    };
    for (file, bytes) in [SHADERS, PIPELINES].iter().zip(&new) {
        match append(&dir.join(file), |f| f.write_all(bytes)) {
            Ok(end) if *file == SHADERS => {
                let mut book = book.lock().unwrap_or_else(|e| e.into_inner());
                let _ = walk_shaders_in(std::io::Cursor::new(bytes), Ok(bytes.len() as u64), |_, hash, at, _| {
                    book.shaders.insert(hash, end + at);
                });
            }
            Ok(_) => {}
            Err(e) => {
                tracing::warn!(error = %e, file, "title pipelines not written down, nor any more in this run");
                let mut book = book.lock().unwrap_or_else(|e| e.into_inner());
                book.failed = true;
                book.new = Default::default();
                book.added = 0;
                return;
            }
        }
    }
    tracing::info!(pipelines = added, "title pipelines written down");
}

/// Has `write` add to the end of the file at `path`. If it fails (a full
/// disk) the file is as long as before: what comes behind a part of an entry
/// is not read. Nobody else writes to it meanwhile: a second game that would
/// is refused, and writes nothing down any more. Where what was added starts.
fn append(path: &Path, write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>) -> std::io::Result<u64> {
    // (Not opened to append: such a handle can't cut the file.)
    let mut file = std::fs::OpenOptions::new().create(true).write(true).truncate(false).share_mode(READERS).open(path)?;
    let end = file.seek(SeekFrom::End(0))?;
    write(&mut file).inspect_err(|_| {
        let _ = file.set_len(end);
    })?;
    Ok(end)
}

/// A key as the book keeps it: its first 16 bytes, from hex.
fn id_of(key: &str) -> [u8; 16] {
    let mut id = [0u8; 16];
    for (at, b) in id.iter_mut().enumerate() {
        *b = key.get(2 * at..2 * at + 2).and_then(|x| u8::from_str_radix(x, 16).ok()).unwrap_or(0);
    }
    id
}

/// What others may do with a book file this one writes to: read it
/// (`FILE_SHARE_READ`).
const READERS: u32 = 1;

/// [`id_of`] a key written as the layer writes keys (32 lowercase hex
/// digits, nothing else); `None` for any other line.
fn exact_id(key: &str) -> Option<[u8; 16]> {
    (key.len() == 32 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))).then(|| id_of(key))
}

/// Where a walk of a book file stopped: after its last whole entry (`end`),
/// in a file of `len` bytes as the walk read it. `end < len`: a torn end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Walk {
    end: u64,
    len: u64,
}

/// Whether the book file at `path`, walked as `walk` (`None`: not there when
/// opened), may be added to in this run: absent, whole (never cut, whatever
/// its length is now), or torn and cut off at `end` while it is still as long
/// as the walk read it. Anything else, a failed walk of any kind among them,
/// leaves the file as it is.
// shortcut: one game per cache folder (as for the library and the early list
// beside it); of two that repair or append at the same moment one is refused
// ([`READERS`]), and writes nothing down any more in its run.
fn settle(path: &Path, walk: &std::io::Result<Option<Walk>>) -> bool {
    match walk {
        Err(_) => false,
        Ok(None) => true,
        Ok(Some(w)) if w.end == w.len => true,
        Ok(Some(w)) => std::fs::OpenOptions::new()
            .write(true)
            .share_mode(READERS)
            .open(path)
            .is_ok_and(|f| f.metadata().is_ok_and(|m| m.len() == w.len) && f.set_len(w.end).is_ok()),
    }
}

/// `path` opened to read; `None` only if opening it found nothing there (an
/// error after the open is an error, whatever its kind).
fn open_if_there(path: &Path) -> std::io::Result<Option<std::fs::File>> {
    match std::fs::File::open(path) {
        Ok(file) => Ok(Some(file)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Calls `f` with each container's stage, hash, place and length; where the
/// last whole one ends (`None`: no file), or the first failure to open,
/// measure, read or seek.
fn walk_shaders(dir: &Path, f: impl FnMut(u8, [u8; 32], u64, u32)) -> std::io::Result<Option<Walk>> {
    let Some(file) = open_if_there(&dir.join(SHADERS))? else {
        return Ok(None);
    };
    let len = file.metadata().map(|m| m.len());
    walk_shaders_in(file, len, f).map(Some)
}

/// [`walk_shaders`] over `file`, whose length query gave `len`: only the end
/// of the file (at an entry's head, or an entry running past `len`) ends it
/// without an error.
fn walk_shaders_in(
    file: impl Read + Seek,
    len: std::io::Result<u64>,
    mut f: impl FnMut(u8, [u8; 32], u64, u32),
) -> std::io::Result<Walk> {
    let len = len?;
    let mut file = std::io::BufReader::new(file);
    let mut at = 0;
    let mut head = [0u8; 37];
    loop {
        match file.read_exact(&mut head) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e),
        }
        let size = u32::from_le_bytes([head[33], head[34], head[35], head[36]]);
        if at + 37 + u64::from(size) > len {
            break;
        }
        file.seek_relative(i64::from(size))?;
        let mut hash = [0; 32];
        hash.copy_from_slice(&head[1..33]);
        f(head[0], hash, at + 37, size);
        at += 37 + u64::from(size);
    }
    Ok(Walk { end: at, len })
}

/// Calls `f` with each pipeline's number and entry; where the last whole one
/// ends (`None`: no file), or the failure to open or read the file.
fn walk_pipelines(dir: &Path, mut f: impl FnMut(usize, &[u8])) -> std::io::Result<Option<Walk>> {
    let Some(mut file) = open_if_there(&dir.join(PIPELINES))? else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let (mut at, mut n) = (0, 0);
    while let Some(head) = bytes.get(at..at + 4) {
        let size = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let Some(entry) = bytes.get(at + 4..at + 4 + size) else { break };
        f(n, entry);
        (at, n) = (at + 4 + size, n + 1);
    }
    Ok(Some(Walk { end: at as u64, len: bytes.len() as u64 }))
}

/// The slow-wait screen's startup snapshot (`make`): the early list's keys a
/// start of the early list at the title's start could have made before a
/// draw asked, taken once, at the book's first opening.
pub(super) struct Snapshot {
    status: &'static str,
    eligible: HashSet<String>,
}

static SNAPSHOT: OnceLock<Snapshot> = OnceLock::new();

/// Whether `key` is in the startup snapshot's eligible set.
pub(super) fn eligible(key: &str) -> bool {
    SNAPSHOT.get().is_some_and(|s| s.eligible.contains(key))
}

/// The startup snapshot's status: `ok`, `book_off`, `missing`, `read_error`,
/// or `not_taken` before the title's first pipeline creation.
pub(super) fn snapshot_status() -> &'static str {
    status_of(SNAPSHOT.get())
}

pub(super) fn status_of(snapshot: Option<&Snapshot>) -> &'static str {
    snapshot.map_or("not_taken", |s| s.status)
}

/// The snapshot's status when no book is opened: switched off, or no folder
/// for it.
fn closed(on: bool) -> &'static str {
    if on { "missing" } else { "book_off" }
}

/// A file's text; `None` if it is not there (as [`open_if_there`]).
fn read_optional(path: &Path) -> std::io::Result<Option<String>> {
    let Some(mut file) = open_if_there(path)? else {
        return Ok(None);
    };
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok(Some(text))
}

/// A snapshot from the files in `dir`, read here (the early list, required;
/// `warm-bad.txt` and the slow list, optional), and the book's own read of its
/// pipelines (`book`, whose keys are `known`): its status; the counts listed,
/// named bad, known slow and not in the book; the eligible keys.
fn snapshot_of(
    dir: &Path,
    book: &std::io::Result<Option<Walk>>,
    known: &HashSet<[u8; 16]>,
    max: usize,
) -> (&'static str, [usize; 4], HashSet<String>) {
    let early = read_optional(&dir.join(super::library::early_file()));
    let bad = read_optional(&dir.join("warm-bad.txt"));
    let slow = read_optional(&dir.join(super::library::SLOW_FILE));
    let status = if early.is_err() || bad.is_err() || slow.is_err() || book.is_err() {
        "read_error"
    } else if matches!(book, Ok(None)) || matches!(early, Ok(None)) {
        "missing"
    } else {
        "ok"
    };
    let text = |read: std::io::Result<Option<String>>| read.ok().flatten().unwrap_or_default();
    let (counts, eligible) = screen(&text(early), &text(bad), &text(slow), known, max);
    (status, counts, eligible)
}

/// The keys of the early list `early` (non-empty lines, the first `max`)
/// less those named in `bad` (as `warm-bad.txt`), listed in `slow` (as
/// `slow-pipelines.txt`) or not in `known`, each counted under the first of
/// these that applies (a line that is not exactly a key is not in the book);
/// and the counts listed, bad, slow, not in the book.
fn screen(early: &str, bad: &str, slow: &str, known: &HashSet<[u8; 16]>, max: usize) -> ([usize; 4], HashSet<String>) {
    let mut listed = HashSet::new();
    for key in early.lines().filter(|l| !l.is_empty()) {
        if listed.len() == max {
            break;
        }
        listed.insert(key);
    }
    let bad: HashSet<&str> = bad.lines().filter_map(bad_line_key).collect();
    // As `library::slow_ones` reads it.
    let slow: HashSet<&str> = slow
        .lines()
        .filter_map(|l| l.split_once(' '))
        .filter(|(_, ms)| ms.parse::<u64>().is_ok())
        .map(|(key, _)| key)
        .collect();
    let mut counts = [listed.len(), 0, 0, 0];
    let mut eligible = HashSet::new();
    for key in listed {
        let out = if bad.contains(key) {
            1
        } else if slow.contains(key) {
            2
        } else if !exact_id(key).is_some_and(|id| known.contains(&id)) {
            3
        } else {
            eligible.insert(key.to_owned());
            continue;
        };
        counts[out] += 1;
    }
    (counts, eligible)
}

/// Keeps the startup snapshot (the first only; nothing eligible unless `ok`)
/// and logs it.
fn keep_snapshot(started: Instant, (status, counts, eligible): (&'static str, [usize; 4], HashSet<String>)) {
    let eligible = if status == "ok" { eligible } else { HashSet::new() };
    let mut sorted: Vec<&str> = eligible.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    let digest = blake3::hash(sorted.join("\n").as_bytes()).to_hex();
    let [listed, bad, slow, not_in_book] = counts;
    tracing::info!(
        status,
        listed,
        bad,
        slow,
        not_in_book,
        eligible = eligible.len(),
        digest = &digest[..16],
        ms = started.elapsed().as_millis() as u64,
        "slow-wait screen: early-list pipelines a start at the title's start could have made"
    );
    let _ = SNAPSHOT.set(Snapshot { status, eligible });
}

/// How many pipelines are known in `dir`.
pub fn count(dir: &Path) -> usize {
    let mut n = 0;
    let _ = walk_pipelines(dir, |_, _| n += 1);
    n
}

/// Whether a warm worker's end, as `victory warm` words it, means the driver's
/// compiler crashed or hung on its pipeline: an exception code (`0xC...`, what
/// a worker ends with on a crash) or no answer in time. An ordinary exit code
/// is not: a worker that could not write its cache (a full disk exits with 2)
/// leaves a pipeline the compiler never failed on. (TreXito's, from
/// lobomfz/VIctory-xmem.)
pub fn ends_compiler(why: &str) -> bool {
    let Some(code) = why.trim().strip_prefix("exit code: ") else {
        return true;
    };
    let code = code.trim();
    let code = match code.strip_prefix("0x").or_else(|| code.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None => code.parse::<i64>().ok().map(|c| c as u32),
    };
    code.is_none_or(|c| c >= 0xC000_0000)
}

/// The pipeline a line of `warm-bad.txt` leaves out: its first word, unless the
/// line is a comment or the rest records an end that is not the compiler's
/// ([`ends_compiler`]); lists written before that check named those too.
pub fn bad_line_key(line: &str) -> Option<&str> {
    let line = line.trim_start();
    if line.starts_with('#') {
        return None;
    }
    let (key, why) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    if key.is_empty() || (!why.trim().is_empty() && !ends_compiler(why)) {
        return None;
    }
    Some(key)
}

/// The key of each pipeline known in `dir`, as the early list has it.
pub fn keys(dir: &Path) -> Vec<String> {
    let mut all = Vec::new();
    let _ = walk_pipelines(dir, |_, e| {
        all.push(e.get(..16).unwrap_or_default().iter().map(|b| format!("{b:02x}")).collect());
    });
    all
}

/// What a driver's cached pipelines depend on besides the title's: the
/// translator with its settings, and the driver.
pub fn fingerprint() -> String {
    let mut h = blake3::Hasher::new();
    h.update(&crate::shader_cache::translation());
    if let Some(host) = crate::host::host() {
        h.update(&host.driver().to_le_bytes());
    }
    h.update(&super::samplers::order());
    h.finalize().to_hex()[..16].to_owned()
}

/// The list of pipelines runs draw with, as this start's switches name it.
pub fn early_list() -> &'static str {
    super::library::early_file()
}

/// What the shader translations depend on, without the driver and the
/// samplers met so far (which translating adds to).
pub fn translations() -> String {
    crate::shader_cache::translation().iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// The translations of earlier runs are in `dir` (the pipeline library is
/// not used: what is made here is the driver's to keep).
pub fn use_translations(dir: PathBuf) {
    crate::shader_cache::use_shader_cache(dir);
}

/// Makes the host pipelines of those of `which` (numbers in the file) and
/// lets each go again: the driver's cache on disk keeps them. `each` is told
/// the number before, and what came of it after: milliseconds and whether
/// there is one. It ends early without a device: that says nothing about the
/// pipelines, which would be taken for made ones and not tried again.
pub fn make(dir: &Path, which: &[usize], each: impl FnMut(usize, Option<(f64, bool)>)) {
    // SAFETY: a query of a live device.
    let alive = || crate::host::host().is_some_and(|h| unsafe { h.device.GetDeviceRemovedReason() }.is_ok());
    make_while(alive, dir, which, each);
}

fn make_while(
    alive: impl Fn() -> bool,
    dir: &Path,
    which: &[usize],
    mut each: impl FnMut(usize, Option<(f64, bool)>),
) {
    let mut places = HashMap::new();
    let _ = walk_shaders(dir, |stage, hash, at, len| {
        places.insert(hash, (stage, at, len));
    });
    let Ok(mut file) = std::fs::File::open(dir.join(SHADERS)) else { return };
    let wanted: HashSet<usize> = which.iter().copied().collect();
    let mut entries = HashMap::new();
    let _ = walk_pipelines(dir, |n, bytes| {
        if wanted.contains(&n) {
            entries.insert(n, bytes.to_vec());
        }
    });
    let mut read = |hash: &[u8; 32]| {
        let &(_, at, len) = places.get(hash)?;
        let mut bytes = vec![0; len as usize];
        file.seek(SeekFrom::Start(at)).ok()?;
        file.read_exact(&mut bytes).ok()?;
        Some(bytes)
    };
    for n in which {
        let Some(entry) = entries.get(n) else { continue };
        each(*n, None);
        let began = std::time::Instant::now();
        let made = parse(entry, &mut read)
            .and_then(|(shaders, g)| HostPipeline::new(&shaders, g.as_deref()))
            .is_some();
        if !made && !alive() {
            return;
        }
        each(*n, Some((began.elapsed().as_secs_f64() * 1e3, made)));
    }
}

#[allow(clippy::type_complexity)]
fn parse(
    entry: &[u8],
    read: &mut impl FnMut(&[u8; 32]) -> Option<Vec<u8>>,
) -> Option<(Vec<Arc<Shader>>, Option<Box<GraphicsState>>)> {
    let mut rest = entry.get(16..)?;
    let (&count, after) = rest.split_first()?;
    rest = after;
    let mut shaders = Vec::new();
    for _ in 0..count {
        let (head, after) = rest.split_first_chunk::<33>()?;
        rest = after;
        let mut hash = [0; 32];
        hash.copy_from_slice(&head[1..]);
        shaders.push(super::shader(STAGES.get(usize::from(head[0]))?, &read(&hash)?));
    }
    let (&graphics, rest) = rest.split_first()?;
    let g = match graphics {
        0 => None,
        _ => Some(Box::new(GraphicsState::get(rest)?)),
    };
    Some((shaders, g))
}

/// Calls `$f` with each number of a graphics state but its input elements',
/// as a place of 32 bits, in one order.
macro_rules! numbers {
    ($g:expr, $f:ident) => {{
        $f!($g.blend.AlphaToCoverageEnable.0);
        $f!($g.blend.IndependentBlendEnable.0);
        for t in &mut $g.blend.RenderTarget {
            $f!(t.BlendEnable.0);
            $f!(t.LogicOpEnable.0);
            $f!(t.SrcBlend.0);
            $f!(t.DestBlend.0);
            $f!(t.BlendOp.0);
            $f!(t.SrcBlendAlpha.0);
            $f!(t.DestBlendAlpha.0);
            $f!(t.BlendOpAlpha.0);
            $f!(t.LogicOp.0);
            $f!(t.RenderTargetWriteMask);
        }
        $f!($g.sample_mask);
        $f!($g.rasterizer.FillMode.0);
        $f!($g.rasterizer.CullMode.0);
        $f!($g.rasterizer.FrontCounterClockwise.0);
        $f!($g.rasterizer.DepthBias);
        $f!($g.rasterizer.DepthClipEnable.0);
        $f!($g.rasterizer.MultisampleEnable.0);
        $f!($g.rasterizer.AntialiasedLineEnable.0);
        $f!($g.rasterizer.ForcedSampleCount);
        $f!($g.rasterizer.ConservativeRaster.0);
        $f!($g.depth.DepthEnable.0);
        $f!($g.depth.DepthWriteMask.0);
        $f!($g.depth.DepthFunc.0);
        $f!($g.depth.StencilEnable.0);
        $f!($g.depth.StencilReadMask);
        $f!($g.depth.StencilWriteMask);
        for face in [&mut $g.depth.FrontFace, &mut $g.depth.BackFace] {
            $f!(face.StencilFailOp.0);
            $f!(face.StencilDepthFailOp.0);
            $f!(face.StencilPassOp.0);
            $f!(face.StencilFunc.0);
        }
        $f!($g.strip_cut.0);
        $f!($g.topology.0);
        $f!($g.targets.NumRenderTargets);
        for format in &mut $g.targets.RTFormats {
            $f!(format.0);
        }
        $f!($g.depth_format.0);
        $f!($g.samples.Count);
        $f!($g.samples.Quality);
    }};
}

impl GraphicsState {
    /// The state as bytes.
    fn put(&self, out: &mut Vec<u8>) {
        out.push(u8::from(self.depth_bounds));
        for f in [self.rasterizer.DepthBiasClamp, self.rasterizer.SlopeScaledDepthBias] {
            out.extend(f.to_le_bytes());
        }
        let mut plain = GraphicsState {
            blend: self.blend,
            sample_mask: self.sample_mask,
            rasterizer: self.rasterizer,
            depth: self.depth,
            strip_cut: self.strip_cut,
            topology: self.topology,
            targets: self.targets,
            depth_format: self.depth_format,
            samples: self.samples,
            ..Default::default()
        };
        macro_rules! write {
            ($x:expr) => {
                out.extend(($x as u32).to_le_bytes())
            };
        }
        numbers!(plain, write);
        out.push(self.inputs.len() as u8);
        for (e, name) in self.inputs.iter().zip(&self.names) {
            let name = name.as_bytes();
            out.push(name.len() as u8);
            out.extend(name);
            for v in [
                e.SemanticIndex,
                e.Format.0 as u32,
                e.InputSlot,
                e.AlignedByteOffset,
                e.InputSlotClass.0 as u32,
                e.InstanceDataStepRate,
            ] {
                out.extend(v.to_le_bytes());
            }
        }
    }

    fn get(bytes: &[u8]) -> Option<GraphicsState> {
        let mut g = GraphicsState::default();
        let (&bounds, mut rest) = bytes.split_first()?;
        g.depth_bounds = bounds != 0;
        let mut next = || {
            let (head, after) = rest.split_first_chunk::<4>()?;
            rest = after;
            Some(u32::from_le_bytes(*head))
        };
        g.rasterizer.DepthBiasClamp = f32::from_bits(next()?);
        g.rasterizer.SlopeScaledDepthBias = f32::from_bits(next()?);
        macro_rules! read {
            ($x:expr) => {
                $x = next()? as _
            };
        }
        numbers!(g, read);
        let (&count, mut rest) = rest.split_first()?;
        let mut elements = Vec::new();
        for _ in 0..count {
            let (&len, after) = rest.split_first()?;
            let (name, after) = after.split_at_checked(usize::from(len))?;
            let (numbers, after) = after.split_first_chunk::<24>()?;
            rest = after;
            let mut v = [0u32; 6];
            for (v, b) in v.iter_mut().zip(numbers.chunks_exact(4)) {
                *v = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            }
            elements.push((CString::new(name).ok()?, v));
        }
        g.names = elements.iter().map(|e| e.0.clone()).collect();
        g.inputs = g
            .names
            .iter()
            .zip(&elements)
            .map(|(name, (_, v))| D3D12_INPUT_ELEMENT_DESC {
                SemanticName: PCSTR(name.as_ptr().cast()),
                SemanticIndex: v[0],
                Format: DXGI_FORMAT(v[1] as i32),
                InputSlot: v[2],
                AlignedByteOffset: v[3],
                InputSlotClass: D3D12_INPUT_CLASSIFICATION(v[4] as i32),
                InstanceDataStepRate: v[5],
            })
            .collect();
        Some(g)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_crashes_and_hangs_end_the_compiler() {
        assert!(ends_compiler("exit code: 0xc0000005"));
        assert!(ends_compiler("exit code: -1073741819"));
        assert!(ends_compiler("hung for 45 s"));
        assert!(!ends_compiler("exit code: 2"));
        assert!(!ends_compiler("exit code: 1"));
    }

    #[test]
    fn bad_lines_without_a_compiler_failure_name_nothing() {
        assert_eq!(bad_line_key("k1 exit code: 0xc0000005"), Some("k1"));
        assert_eq!(bad_line_key("k2 hung for 45 s"), Some("k2"));
        assert_eq!(bad_line_key("k3"), Some("k3"));
        assert_eq!(bad_line_key("k4 exit code: 2"), None);
        assert_eq!(bad_line_key("# k5 exit code: 0xc0000005"), None);
        assert_eq!(bad_line_key(""), None);
    }

    #[test]
    fn a_state_comes_back_as_it_was() {
        let mut g = GraphicsState { sample_mask: 7, depth_bounds: true, ..Default::default() };
        g.rasterizer.DepthBias = -3;
        g.rasterizer.SlopeScaledDepthBias = 1.25;
        g.blend.RenderTarget[3].RenderTargetWriteMask = 5;
        g.depth.StencilReadMask = 9;
        g.targets.NumRenderTargets = 2;
        g.targets.RTFormats[1] = DXGI_FORMAT_R8_UNORM;
        g.depth_format = DXGI_FORMAT_D32_FLOAT;
        g.names = vec![CString::new("POSITION").unwrap(), CString::new("T").unwrap()];
        g.inputs = g
            .names
            .iter()
            .enumerate()
            .map(|(n, name)| D3D12_INPUT_ELEMENT_DESC {
                SemanticName: PCSTR(name.as_ptr().cast()),
                SemanticIndex: n as u32,
                Format: DXGI_FORMAT_R32G32_FLOAT,
                InputSlot: 2,
                AlignedByteOffset: D3D12_APPEND_ALIGNED_ELEMENT,
                InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_INSTANCE_DATA,
                InstanceDataStepRate: 4,
            })
            .collect();
        let mut bytes = Vec::new();
        g.put(&mut bytes);
        let back = GraphicsState::get(&bytes).expect("whole");
        assert_eq!(back.describe(), g.describe());
        assert!(GraphicsState::get(&bytes[..bytes.len() - 1]).is_none());
        assert!(GraphicsState::get(&bytes[..9]).is_none());
    }

    #[test]
    fn a_torn_end_is_not_read() {
        let dir = std::env::temp_dir().join(format!("victory-known-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut bytes = Vec::new();
        for n in 0..3u8 {
            bytes.extend(20u32.to_le_bytes());
            bytes.extend([n; 20]);
        }
        std::fs::write(dir.join(PIPELINES), &bytes[..bytes.len() - 5]).unwrap();
        assert_eq!(count(&dir), 2);
        assert_eq!(keys(&dir)[1], "01".repeat(16));
        assert_eq!(walk_pipelines(&dir, |_, _| ()).unwrap(), Some(Walk { end: 48, len: 67 }));
        let mut shader = vec![5u8];
        shader.extend([9; 32]);
        shader.extend(4u32.to_le_bytes());
        shader.extend([1, 2, 3, 4]);
        let one = shader.len() as u64;
        shader.extend_from_slice(&shader.clone()[..20]);
        std::fs::write(dir.join(SHADERS), &shader).unwrap();
        let mut seen = Vec::new();
        assert_eq!(
            walk_shaders(&dir, |stage, hash, at, len| seen.push((stage, hash[0], at, len))).unwrap(),
            Some(Walk { end: one, len: one + 20 })
        );
        assert_eq!(seen, [(5, 9, 37, 4)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A pipeline without shaders gets none on any host: told as tried, but
    /// not when there is no device to try it on.
    #[test]
    fn without_a_device_no_pipeline_is_told_as_tried() {
        let dir = folder("no-device");
        // A key, no shaders, not graphics.
        let entry = [&18u32.to_le_bytes()[..], &[7; 16], &[0, 0]].concat();
        std::fs::write(dir.join(PIPELINES), [&entry[..], &entry[..]].concat()).unwrap();
        std::fs::write(dir.join(SHADERS), []).unwrap();
        let told = |alive: bool| {
            let mut told = Vec::new();
            make_while(|| alive, &dir, &[0, 1], |n, came| told.push((n, came.map(|c| c.1))));
            told
        };
        assert_eq!(told(true), [(0, None), (0, Some(false)), (1, None), (1, Some(false))]);
        assert_eq!(told(false), [(0, None)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An empty folder of this test's own.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("victory-known-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn key(n: u8) -> String {
        format!("{n:02x}").repeat(16)
    }

    fn failed(kind: ErrorKind) -> std::io::Result<Option<Walk>> {
        Err(kind.into())
    }

    /// From the files it reads itself: keys named bad (by a compiler's end
    /// only), listed slow or not in the book are left out, each counted once,
    /// and the list is capped.
    #[test]
    fn the_snapshot_leaves_out_bad_slow_and_unknown_keys() {
        let dir = folder("screen");
        let early = [key(1), key(2), key(3), key(4), String::new(), key(1), key(5), key(6)];
        std::fs::write(dir.join(super::super::library::early_file()), early.join("\n")).unwrap();
        std::fs::write(dir.join("warm-bad.txt"), format!("{} exit code: 0xc0000005\n{} exit code: 2\n", key(2), key(5)))
            .unwrap();
        std::fs::write(dir.join(super::super::library::SLOW_FILE), format!("{} 1500\n", key(3))).unwrap();
        let known: HashSet<[u8; 16]> = [1, 2, 3, 5, 6].map(|n| id_of(&key(n))).into();
        let (status, counts, eligible) = snapshot_of(&dir, &Ok(Some(Walk { end: 0, len: 0 })), &known, 5);
        assert_eq!(status, "ok");
        // Listed 1 to 5 (6 is past the cap); 2 bad, 3 slow, 4 not in the book.
        assert_eq!(counts, [5, 1, 1, 1]);
        assert_eq!(eligible, [key(1), key(5)].into());
        // Only a key written exactly as the layer writes keys is looked up:
        // with a trailing space, in capitals or cut short it is not in the book.
        let known: HashSet<[u8; 16]> = [id_of(&key(10))].into();
        let early = [format!("{} ", key(10)), key(10).to_uppercase(), key(10)[..31].to_owned(), key(10)];
        let (counts, eligible) = screen(&early.join("
"), "", "", &known, 9);
        assert_eq!((counts, eligible), ([4, 0, 0, 3], [key(10)].into()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_snapshot_tells_its_statuses_apart() {
        let dir = folder("status");
        let whole = Ok(Some(Walk { end: 0, len: 0 }));
        let none = HashSet::new();
        assert_eq!(snapshot_of(&dir, &whole, &none, 9).0, "missing", "no early list");
        std::fs::write(dir.join(super::super::library::early_file()), key(1)).unwrap();
        assert_eq!(snapshot_of(&dir, &Ok(None), &none, 9).0, "missing", "no book");
        assert_eq!(snapshot_of(&dir, &failed(ErrorKind::NotFound), &none, 9).0, "read_error", "past the open");
        assert_eq!(snapshot_of(&dir, &failed(ErrorKind::PermissionDenied), &none, 9).0, "read_error");
        // Read, and nothing eligible (the one key is not in the book): still ok.
        let (status, counts, eligible) = snapshot_of(&dir, &whole, &none, 9);
        assert_eq!((status, counts, eligible.len()), ("ok", [1, 0, 0, 1], 0));
        assert_eq!(closed(false), "book_off");
        assert_eq!(closed(true), "missing");
        assert_eq!(status_of(None), "not_taken");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `warm-bad.txt` and the slow list may be absent; one that is there and
    /// can't be read makes the snapshot a read error, as an early list does.
    #[test]
    fn optional_files_may_be_absent_but_not_unreadable() {
        let dir = folder("optional");
        let early = dir.join(super::super::library::early_file());
        std::fs::write(&early, key(1)).unwrap();
        let known: HashSet<[u8; 16]> = [id_of(&key(1))].into();
        let whole = Ok(Some(Walk { end: 0, len: 0 }));
        let (status, counts, eligible) = snapshot_of(&dir, &whole, &known, 9);
        assert_eq!((status, counts, eligible.len()), ("ok", [1, 0, 0, 0], 1));
        for name in ["warm-bad.txt", super::super::library::SLOW_FILE] {
            std::fs::create_dir(dir.join(name)).unwrap();
            assert_eq!(snapshot_of(&dir, &whole, &known, 9).0, "read_error", "{name}");
            std::fs::remove_dir(dir.join(name)).unwrap();
        }
        std::fs::remove_file(&early).unwrap();
        std::fs::create_dir(&early).unwrap();
        assert_eq!(snapshot_of(&dir, &whole, &known, 9).0, "read_error", "early list");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A reader that fails its reads from one place on, and its seeks once
    /// past another.
    struct Faulty {
        bytes: std::io::Cursor<Vec<u8>>,
        reads_fail_from: u64,
        seeks_fail_past: u64,
    }

    impl Read for Faulty {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.bytes.position() >= self.reads_fail_from {
                return Err(ErrorKind::Other.into());
            }
            self.bytes.read(buf)
        }
    }

    impl Seek for Faulty {
        fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
            if self.bytes.position() > self.seeks_fail_past {
                return Err(ErrorKind::Other.into());
            }
            self.bytes.seek(to)
        }
    }

    /// A failure to open, measure, read or seek is an error, never an end to
    /// cut the file at; what was walked before it was still passed on.
    #[test]
    fn a_walk_that_fails_is_an_error_not_an_end() {
        let dir = folder("walks");
        assert_eq!(walk_pipelines(&dir, |_, _| ()).unwrap(), None, "absent");
        assert_eq!(walk_shaders(&dir, |_, _, _, _| ()).unwrap(), None, "absent");
        std::fs::create_dir(dir.join(PIPELINES)).unwrap();
        std::fs::create_dir(dir.join(SHADERS)).unwrap();
        assert!(walk_pipelines(&dir, |_, _| ()).is_err());
        assert!(walk_shaders(&dir, |_, _, _, _| ()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
        // Two entries, each longer than the walk's buffer, so that the second
        // head is read and the second seek is made through the reader.
        let mut entry = vec![5u8];
        entry.extend([9; 32]);
        entry.extend(10_000u32.to_le_bytes());
        entry.extend([1; 10_000]);
        let one = entry.len() as u64;
        let two = [entry.clone(), entry].concat();
        let walk = |reads_fail_from, seeks_fail_past, len: std::io::Result<u64>| {
            let file = Faulty { bytes: std::io::Cursor::new(two.clone()), reads_fail_from, seeks_fail_past };
            let mut seen = 0;
            let walked = walk_shaders_in(file, len, |_, _, _, _| seen += 1);
            (walked.map_err(|e| e.kind()), seen)
        };
        assert_eq!(walk(u64::MAX, u64::MAX, Ok(2 * one)), (Ok(Walk { end: 2 * one, len: 2 * one }), 2));
        assert_eq!(walk(u64::MAX, u64::MAX, Err(ErrorKind::Other.into())), (Err(ErrorKind::Other), 0));
        // Not found once open (the length query here): an error, not absence.
        assert_eq!(walk(u64::MAX, u64::MAX, Err(ErrorKind::NotFound.into())), (Err(ErrorKind::NotFound), 0));
        assert_eq!(walk(one, u64::MAX, Ok(2 * one)), (Err(ErrorKind::Other), 1), "the second head's read");
        assert_eq!(walk(u64::MAX, one, Ok(2 * one)), (Err(ErrorKind::Other), 1), "the second seek");
    }

    /// Only a torn end is ever cut off, and only from a file still as the walk
    /// read it; any other case keeps no book and leaves the bytes alone.
    #[test]
    fn a_failed_append_leaves_the_file_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(PIPELINES);
        assert_eq!(append(&path, |f| f.write_all(b"one")).unwrap(), 0);
        let half = |f: &mut std::fs::File| f.write_all(b"tw").and(Err(ErrorKind::StorageFull.into()));
        assert!(append(&path, half).is_err());
        // While another writes, a torn end is not cut off.
        {
            let _other = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
            assert!(!settle(&path, &Ok(Some(Walk { end: 1, len: 3 }))));
        }
        // Another's meanwhile is refused, not written over.
        append(&path, |f| {
            assert!(append(&path, |f| f.write_all(b"other")).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), b"one");
            f.write_all(b"three")
        })
        .unwrap();
        // One that only reads, as what reads containers back does, is no hindrance.
        let reader = std::fs::File::open(&path).unwrap();
        assert_eq!(append(&path, |f| f.write_all(b"four")).unwrap(), 8);
        assert_eq!(reader.metadata().unwrap().len(), 12);
        std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(8).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"onethree");
    }

    /// Containers are read back from the book: one an earlier run wrote down and
    /// one of this run, which stays in memory until it is written. (In a process
    /// of its own: the book is one for the process.)
    #[test]
    fn containers_are_read_back_from_the_book() {
        const ALONE: &str = "VICTORY_BOOK_TEST_ALONE";
        let Some(dir) = std::env::var_os(ALONE).map(PathBuf::from) else {
            let dir = tempfile::tempdir().unwrap();
            let me = "pipeline::known::tests::containers_are_read_back_from_the_book";
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", me, "--nocapture"])
                .env(ALONE, dir.path())
                .env("VICTORY_PIPELINE_BOOK", "1")
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && text.contains("read back: 3"), "{text}\n{}", String::from_utf8_lossy(&out.stderr));
            return;
        };
        let entry = |bytes: &[u8]| {
            let hash = blake3::hash(bytes);
            [&[5], &hash.as_bytes()[..], &(bytes.len() as u32).to_le_bytes(), bytes].concat()
        };
        std::fs::write(dir.join(SHADERS), [entry(b"an earlier run's"), entry(b"another")].concat()).unwrap();
        super::super::library::use_pipeline_cache(dir.clone());
        let shader = |bytes: &[u8]| super::super::shader("compute", bytes);
        let all = [shader(b"an earlier run's"), shader(b"this run's"), shader(b"this run's second")];
        let gone = |idle| super::super::let_go(&all, idle, place_of)[0];
        assert_eq!(gone(0), 0, "no book yet");
        // (The book's own thread may write in between: what goes when is only
        // sure once this one has written too.)
        note(&key(1), &all[..2], None);
        let first = gone(0);
        assert!(first == 16 || first == 26, "what an earlier run wrote down goes: {first}");
        flush();
        note(&key(2), &all[2..], None);
        flush();
        assert_eq!(first + gone(0), 43, "all of them");
        let back = |n: usize| all[n].bytes().unwrap().to_vec();
        assert_eq!([back(0), back(1), back(2)], [&b"an earlier run's"[..], b"this run's", b"this run's second"]);
        let mut whole = 0;
        walk_shaders(&dir, |_, _, _, _| whole += 1).unwrap();
        assert_eq!(whole, 4, "each once");
        println!("read back: 3");
    }

    #[test]
    fn a_book_is_cut_only_at_a_torn_end_it_read() {
        let dir = folder("settle");
        let path = dir.join(PIPELINES);
        let bytes = |path: &Path| std::fs::read(path).unwrap();
        assert!(settle(&path, &Ok(None)), "absent: a fresh start");
        std::fs::write(&path, [7u8; 10]).unwrap();
        assert!(!settle(&path, &failed(ErrorKind::PermissionDenied)));
        assert_eq!(bytes(&path), [7u8; 10]);
        assert!(!settle(&path, &failed(ErrorKind::NotFound)), "not found past the open: an error");
        assert_eq!(bytes(&path), [7u8; 10]);
        // Whole when walked, added to since: never cut.
        assert!(settle(&path, &Ok(Some(Walk { end: 6, len: 6 }))));
        assert_eq!(bytes(&path), [7u8; 10]);
        // Torn, grown since the walk: left alone, no book.
        assert!(!settle(&path, &Ok(Some(Walk { end: 4, len: 8 }))));
        assert_eq!(bytes(&path), [7u8; 10]);
        // Torn, and it can't be opened to cut: left alone, no book.
        let mut read_only = std::fs::metadata(&path).unwrap().permissions();
        read_only.set_readonly(true);
        std::fs::set_permissions(&path, read_only.clone()).unwrap();
        assert!(!settle(&path, &Ok(Some(Walk { end: 4, len: 10 }))));
        assert_eq!(bytes(&path), [7u8; 10]);
        #[allow(clippy::permissions_set_readonly_false)]
        read_only.set_readonly(false);
        std::fs::set_permissions(&path, read_only).unwrap();
        // Torn, as walked: cut off.
        assert!(settle(&path, &Ok(Some(Walk { end: 4, len: 10 }))));
        assert_eq!(bytes(&path), [7u8; 4]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
