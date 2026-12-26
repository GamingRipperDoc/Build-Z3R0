//! Shader bytes that are on disk too: kept in memory only while they are used.
//!
//! The title makes its pipelines out of some 19,000 shader containers (189 MB)
//! while it starts, and a session translates 4,000 to 5,000 of them (137 MB of
//! code, 268 MB with the title's ray tracing). Each is needed once or twice: to
//! be translated, and when a pipeline is made of it. All of them lay in memory
//! until the end, though the containers are in the file of known shaders
//! (`super::known`) and the translations in the shader cache.

use std::fs::File;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

/// Where bytes lie on disk.
pub(crate) enum Place {
    /// In a file that is held open, from this byte on.
    Open(Arc<File>, u64),
    /// In a file opened for each read, from this byte on.
    Named(PathBuf, u64),
}

pub(crate) struct Bytes {
    len: usize,
    /// Their BLAKE3: what is read back is these bytes or nothing.
    hash: [u8; 32],
    here: Mutex<Option<Arc<[u8]>>>,
    place: OnceLock<Place>,
    /// Whether they were read back from `place` once: not tried, whole, or not.
    proved: AtomicU8,
    /// When they were last asked for ([`seconds`]).
    used: AtomicU32,
}

const WHOLE: u8 = 1;
const NOT_WHOLE: u8 = 2;

/// Seconds since the first call.
fn seconds() -> u32 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_secs() as u32
}

/// Fills `into` with what `file` holds from `at` on. (Without the file's own
/// position: several threads read one file.)
fn read_at(file: &File, mut at: u64, mut into: &mut [u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    use std::os::unix::fs::FileExt;
    #[cfg(windows)]
    use std::os::windows::fs::FileExt;
    while !into.is_empty() {
        #[cfg(unix)]
        let n = file.read_at(into, at)?;
        #[cfg(windows)]
        let n = file.seek_read(into, at)?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        at += n as u64;
        into = &mut into[n..];
    }
    Ok(())
}

impl Bytes {
    /// `bytes`, whose BLAKE3 is `hash`, and where they are on disk, if they are
    /// there already.
    pub(crate) fn new(bytes: &[u8], hash: [u8; 32], place: Option<Place>) -> Bytes {
        Bytes {
            len: bytes.len(),
            hash,
            here: Mutex::new(Some(bytes.into())),
            place: place.map(OnceLock::from).unwrap_or_default(),
            proved: AtomicU8::new(0),
            used: AtomicU32::new(seconds()),
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    pub(crate) fn hash(&self) -> &[u8; 32] {
        &self.hash
    }

    /// The bytes, read back if they were let go; `None` if that fails (the disk,
    /// or a cache emptied while the title runs).
    /// shortcut: a disk that fails twice on a container costs the title its
    /// pipeline until the next start, which it did not while all stayed in memory.
    pub(crate) fn get(&self) -> Option<Arc<[u8]>> {
        self.used.store(seconds(), Relaxed);
        let mut here = self.here.lock().unwrap_or_else(|e| e.into_inner());
        if here.is_none() {
            *here = self.read().or_else(|| {
                std::thread::sleep(std::time::Duration::from_millis(20));
                self.read()
            });
        }
        here.clone()
    }

    /// The bytes as they are on disk, if they are these.
    fn read(&self) -> Option<Arc<[u8]>> {
        let mut bytes = vec![0; self.len];
        match self.place.get()? {
            Place::Open(file, at) => read_at(file, *at, &mut bytes),
            Place::Named(path, at) => File::open(path).and_then(|file| read_at(&file, *at, &mut bytes)),
        }
        .ok()?;
        (blake3::hash(&bytes).as_bytes() == &self.hash).then(|| bytes.into())
    }

    /// `bytes`, made again, if they are these: on no disk any more, so they
    /// stay in memory from now on.
    pub(crate) fn keep(&self, bytes: &[u8]) -> Option<Arc<[u8]>> {
        if blake3::hash(bytes).as_bytes() != &self.hash {
            return None;
        }
        let mut here = self.here.lock().unwrap_or_else(|e| e.into_inner());
        self.proved.store(NOT_WHOLE, Relaxed);
        Some(here.get_or_insert_with(|| bytes.into()).clone())
    }

    /// Whether they are in memory and nobody asked for them in `idle` seconds.
    pub(super) fn due(&self, idle: u32) -> bool {
        seconds().saturating_sub(self.used.load(Relaxed)) >= idle && self.here()
    }

    /// Whether they are in memory. (Not while another thread fetches them: that
    /// one may wait for the disk, and nobody who asks this should.)
    pub(super) fn here(&self) -> bool {
        self.here.try_lock().is_ok_and(|here| here.is_some())
    }

    /// Lets them go if nobody asked for them in `idle` seconds and they can be
    /// read back: read once now, the first time. `find` tells where they are on
    /// disk, if it was not known yet. How many bytes went.
    pub(super) fn let_go(&self, idle: u32, find: impl FnOnce() -> Option<Place>) -> usize {
        if !self.due(idle) {
            return 0;
        }
        if self.place.get().is_none() {
            let Some(place) = find() else { return 0 };
            let _ = self.place.set(place);
        }
        if self.proved.load(Relaxed) == 0 {
            self.proved.store(if self.read().is_some() { WHOLE } else { NOT_WHOLE }, Relaxed);
        }
        let mut here = self.here.lock().unwrap_or_else(|e| e.into_inner());
        // (Asked for since, perhaps.)
        let used = seconds().saturating_sub(self.used.load(Relaxed)) < idle;
        if used || self.proved.load(Relaxed) != WHOLE {
            return 0;
        }
        here.take().map_or(0, |bytes| bytes.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(content: &[u8], place: Option<Place>) -> Bytes {
        Bytes::new(content, *blake3::hash(content).as_bytes(), place)
    }

    /// Bytes on disk go and come back the same, from a file held open and from
    /// one opened by its name; used ones, and ones on no disk, stay.
    #[test]
    fn bytes_on_disk_go_and_come_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("all");
        std::fs::write(&path, b"..the first..the second").unwrap();
        let open = Arc::new(File::open(&path).unwrap());
        let first = bytes(b"the first", Some(Place::Open(open.clone(), 2)));
        let second = bytes(b"the second", None);
        assert_eq!((first.let_go(9, || None), first.here()), (0, true), "just made");
        assert_eq!((second.let_go(0, || None), second.here()), (0, true), "not on disk yet");
        assert_eq!(second.let_go(0, || Some(Place::Named(path.clone(), 13))), 10);
        assert_eq!(first.let_go(0, || unreachable!()), 9);
        assert_eq!((first.here(), second.here(), first.len()), (false, false, 9));
        assert_eq!(first.let_go(0, || None), 0, "gone already");
        assert_eq!(first.get().as_deref(), Some(&b"the first"[..]));
        assert_eq!(second.get().as_deref(), Some(&b"the second"[..]));
        assert_eq!((first.here(), first.let_go(9, || None)), (true, 0), "used just now");
    }

    /// Bytes are let go only once the same were read back, and what comes back
    /// later is the same or nothing.
    #[test]
    fn other_bytes_on_disk_are_never_taken_for_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("one");
        std::fs::write(&path, b"other").unwrap();
        let named = || Some(Place::Named(path.clone(), 0));
        let mine = bytes(b"mine!", None);
        assert_eq!((mine.let_go(0, named), mine.here()), (0, true), "not these");
        std::fs::write(&path, b"mine!").unwrap();
        assert_eq!(mine.let_go(0, named), 0, "nor asked again");
        let mine = bytes(b"mine!", named());
        assert_eq!(mine.let_go(0, || None), 5);
        std::fs::write(&path, b"other").unwrap();
        assert_eq!(mine.get(), None);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(mine.get(), None);
        std::fs::write(&path, b"mine!").unwrap();
        assert_eq!(mine.get().as_deref(), Some(&b"mine!"[..]));
        // Made again, as they are gone from the disk: only the same, and for good.
        assert_eq!(mine.let_go(0, || None), 5);
        std::fs::remove_file(&path).unwrap();
        assert_eq!((mine.keep(b"other"), mine.here()), (None, false));
        assert_eq!(mine.keep(b"mine!").as_deref(), Some(&b"mine!"[..]));
        assert_eq!((mine.let_go(0, || None), mine.here()), (0, true));
    }
}
