//! The save copied before the title starts: `saves` and `storage` of the title's folder in the data
//! directory, into `<data directory>\..\save-backups\<its name>\<title id>\auto-<number>-<time>`.
//! The newest `VICTORY_SAVE_BACKUPS` (5; 0: off) are kept, and the newest of each of the last that many
//! different `saves`. Nothing is restored from here:
//! `scripts\restore-save.ps1` does that, run by hand.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// A copy of ours has this file; nothing without it is compared or removed.
const MARKER: &str = "victory-auto-backup";
const ROOTS: [&str; 2] = ["saves", "storage"];
/// shortcut: the whole save is held in memory (it is about 1 MB); stream it if it grows past this.
const CAP: u64 = 256 << 20;
/// The highest copy number a name can hold (twelve digits, see `number`).
const LAST: u64 = 999_999_999_999;

/// Relative path to a file's bytes, or `None` for a folder.
type Tree = BTreeMap<PathBuf, Option<Vec<u8>>>;

#[derive(Debug, PartialEq)]
enum Outcome {
    /// Off, or no save to copy yet.
    Nothing,
    Unchanged(PathBuf),
    Copied(PathBuf),
}

/// Refuses a start while `scripts\restore-save.ps1` holds its lock: it is moving the save's folders. (The script
/// looks for a running game once it has the lock, so one of the two always sees the other. A lock that nobody holds
/// was left by a PC that lost its power, and is the script's to explain.) And after one that was cut off with the save
/// moved aside and the copy not yet in its place: the title would see no save, and begin a new one.
pub(crate) fn not_while_restoring(data_dir: &Path, title: u32) -> Result<()> {
    let folder = data_dir.join(format!("{title:08X}"));
    let lock = folder.join("restore-save.lock");
    match std::fs::File::open(&lock) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(e).with_context(|| format!("the save is being restored: start the game again when that is done ({})", lock.display()));
        }
        _ => {}
    }
    if !present(&folder)? {
        return Ok(());
    }
    for entry in std::fs::read_dir(&folder).with_context(|| format!("listing {}", folder.display()))? {
        let staged = entry?.path();
        // The script's name for the copy while it moves folders, and what is still in it is not in its place.
        let moving = staged.file_name().is_some_and(|n| n.to_string_lossy().starts_with("restore-")) && staged.extension().is_some_and(|e| e == "moving") && staged.is_dir();
        anyhow::ensure!(
            !moving || std::fs::read_dir(&staged).with_context(|| format!("listing {}", staged.display()))?.next().is_none(),
            "restoring the save was cut off, and the save may not be whole now. Run {} again (the save from before is in the newest \
             before-restore folder beside the copies), or move {} away to start with what is there",
            restore_script().display(),
            staged.display()
        );
    }
    Ok(())
}

/// One game at a time on a save: two would each write their own progress over the other's. The file is held (shared
/// with nobody) until this process ends. One that is still closing, with gigabytes to give back, is waited for.
pub(crate) fn alone(folder: &Path, wait: std::time::Duration) -> Result<std::fs::File> {
    const SHARING_VIOLATION: i32 = 32;
    let path = folder.join("in-use.lock");
    let started = std::time::Instant::now();
    loop {
        match std::fs::File::options().create(true).truncate(false).write(true).share_mode(0).open(&path) {
            Err(e) if e.raw_os_error() == Some(SHARING_VIOLATION) => {
                anyhow::ensure!(
                    started.elapsed() < wait,
                    "the game is already running with this save: close it first. Is there no window of it? Then end \
                     victory.exe in the Task Manager ({})",
                    path.display()
                );
                static ONCE: std::sync::Once = std::sync::Once::new();
                ONCE.call_once(|| tracing::warn!("another game has this save still: waiting up to {} s for it to close", wait.as_secs()));
            }
            opened => return opened.with_context(|| format!("opening {}", path.display())),
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// The step of a start. A failure is said and the start goes on.
pub(crate) fn at_start(data_dir: &Path, title: u32) {
    let keep = std::env::var("VICTORY_SAVE_BACKUPS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(5);
    let started = std::time::Instant::now();
    let done = std::path::absolute(data_dir)
        .map_err(anyhow::Error::from)
        .and_then(|data| backup(&data, &format!("{title:08X}"), keep, CAP, now()).map(|o| (o, data)));
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    match done {
        Ok((Outcome::Nothing, _)) => {}
        Ok((Outcome::Unchanged(at), _)) => {
            tracing::info!("save backup: unchanged since {} ({ms:.0} ms)", at.display());
        }
        Ok((Outcome::Copied(at), data)) => {
            tracing::info!(
                "save backup: {} ({ms:.0} ms). To restore it, with the game closed: powershell -ExecutionPolicy Bypass -File \"{}\" -DataDir \"{}\" -Title {title:08X} -From \"{}\"",
                at.display(),
                restore_script().display(),
                data.display(),
                at.display()
            );
        }
        Err(e) => loud(&format!("save backup FAILED, the save was NOT backed up: {e:#}")),
    }
}

/// A failure, said even when `VICTORY_LOG` has switched the log off.
fn loud(message: &str) {
    if !tracing::enabled!(tracing::Level::ERROR) {
        eprintln!("{message}");
    }
    tracing::error!("{message}");
}

/// Seconds since 1970 (UTC), for a copy's name.
fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// `scripts\restore-save.ps1` of the checkout this program runs from.
fn restore_script() -> PathBuf {
    let script = Path::new("scripts").join("restore-save.ps1");
    let program = std::env::current_exe().unwrap_or_default();
    program.ancestors().map(|a| a.join(&script)).find(|p| p.is_file()).unwrap_or(script)
}

/// Whether something is there. Only "not found" is absence: a folder that cannot be read must
/// not be left out of a copy.
fn present(path: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

fn not_a_link(path: &Path) -> Result<std::fs::Metadata> {
    let meta = std::fs::symlink_metadata(path).with_context(|| format!("reading {}", path.display()))?;
    // FILE_ATTRIBUTE_REPARSE_POINT: junctions as well as symbolic links.
    anyhow::ensure!(meta.file_attributes() & 0x400 == 0, "{} is a link", path.display());
    Ok(meta)
}

#[cfg(test)]
thread_local! {
    /// Tests: called for a file between its checks and its read, where it can grow unseen.
    static BETWEEN: std::cell::Cell<Option<fn(&Path)>> = const { std::cell::Cell::new(None) };
}

fn read_into(base: &Path, rel: &Path, tree: &mut Tree, left: &mut u64) -> Result<()> {
    let path = base.join(rel);
    let meta = not_a_link(&path)?;
    if meta.is_dir() {
        tree.insert(rel.to_path_buf(), None);
        for entry in std::fs::read_dir(&path).with_context(|| format!("listing {}", path.display()))? {
            read_into(base, &rel.join(entry?.file_name()), tree, left)?;
        }
    } else {
        anyhow::ensure!(meta.len() <= *left, "the save is larger than the backup takes");
        #[cfg(test)]
        {
            if let Some(grow) = BETWEEN.get() {
                grow(&path);
            }
        }
        // (Judged by what is read: the file may have grown since its size was looked at.)
        let bytes = std::fs::File::open(&path)
            .map_err(anyhow::Error::from)
            .and_then(|file| read_capped(file, left))
            .with_context(|| format!("reading {}", path.display()))?;
        tree.insert(rel.to_path_buf(), Some(bytes));
    }
    Ok(())
}

/// At most `left` bytes, charged to it; one more is read only to see that there is more.
fn read_capped(reader: impl Read, left: &mut u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(left.saturating_add(1)).read_to_end(&mut bytes)?;
    *left = left.checked_sub(bytes.len() as u64).context("the save is larger than the backup takes")?;
    Ok(bytes)
}

fn read_tree(folder: &Path, cap: u64) -> Result<Tree> {
    read_roots(folder, &ROOTS, cap)
}

fn read_roots(folder: &Path, roots: &[&str], cap: u64) -> Result<Tree> {
    let (mut tree, mut left) = (Tree::new(), cap);
    for root in roots {
        let path = folder.join(root);
        if present(&path)? {
            anyhow::ensure!(not_a_link(&path)?.is_dir(), "{} is not a folder", path.display());
            read_into(folder, Path::new(root), &mut tree, &mut left)?;
        }
    }
    Ok(tree)
}

/// The number in `auto-NNNNNN-YYYYMMDD-HHMMSS`, and whether the name is that and nothing more.
fn number(name: &str) -> Option<(u64, bool)> {
    let (n, rest) = name.strip_prefix("auto-")?.split_once('-')?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let (date, time) = rest.split_once('-')?;
    let whole = date.len() == 8 && time.len() == 6 && digits(date) && digits(time);
    // Six to twelve digits, as written here.
    (digits(n) && (6..=12).contains(&n.len())).then_some(())?;
    Some((n.parse().ok()?, whole))
}

/// Our finished copies in `set`, oldest first, and the number after the newest of them.
fn copies(set: &Path) -> Result<(Vec<PathBuf>, u64)> {
    let mut found = Vec::new();
    if !present(set)? {
        return Ok((Vec::new(), 1));
    }
    for entry in std::fs::read_dir(set).with_context(|| format!("listing {}", set.display()))? {
        let entry = entry.with_context(|| format!("listing {}", set.display()))?;
        let Some((n, true)) = number(&entry.file_name().to_string_lossy()) else { continue };
        let path = entry.path();
        if not_a_link(&path).is_ok_and(|m| m.is_dir()) && not_a_link(&path.join(MARKER)).is_ok_and(|m| m.is_file() && m.len() == 0) {
            found.push((n, path));
        }
    }
    found.sort();
    // Only our copies count: no other entry, whatever its name, moves the number.
    let next = found.last().map_or(1, |(n, _)| n + 1);
    Ok((found.into_iter().map(|(_, p)| p).collect(), next))
}

/// Those of `found` (oldest first) that are the newest with their `saves`, for the last `keep` different ones that
/// hold a file. `storage` changes at nearly every start: by number alone, a few starts with a save that went bad
/// push the last good one out. And those among them that cannot be read: not known is not "the same as another".
fn different(found: &[PathBuf], keep: usize) -> Vec<&PathBuf> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    // (By their hash: up to `keep` whole saves would be held.)
    let mut seen: Vec<(u64, &PathBuf)> = Vec::new();
    let mut unread = Vec::new();
    for copy in found.iter().rev() {
        if seen.len() == keep {
            break;
        }
        let saves = match read_roots(copy, &ROOTS[..1], CAP) {
            Ok(saves) => saves,
            Err(e) => {
                loud(&format!("save backup: an old copy cannot be read, it stays: {e:#}"));
                unread.push(copy);
                continue;
            }
        };
        let mut hash = DefaultHasher::new();
        saves.hash(&mut hash);
        let hash = hash.finish();
        if saves.values().any(Option::is_some) && seen.iter().all(|(h, _)| *h != hash) {
            seen.push((hash, copy));
        }
    }
    seen.into_iter().map(|(_, copy)| copy).chain(unread).collect()
}

fn prune(set: &Path, keep: usize) {
    let found = match copies(set) {
        Ok((found, _)) => found,
        Err(e) => return loud(&format!("save backup: old copies not removed: {e:#}")),
    };
    let old = &found[..found.len().saturating_sub(keep)];
    if old.is_empty() {
        return;
    }
    let spared = different(&found, keep);
    for old in old.iter().rev().filter(|c| !spared.contains(c)) {
        // Renamed first, which fails while a file in it is held: a copy that is partly gone must not
        // be taken for a finished one.
        let gone = old.with_extension("partial");
        if let Err(e) = std::fs::rename(old, &gone).and_then(|()| std::fs::remove_dir_all(&gone)) {
            loud(&format!("save backup: could not remove the old copy {}: {e}", old.display()));
        }
    }
}

fn write(staging: &Path, tree: &Tree) -> Result<()> {
    for (rel, bytes) in tree {
        let to = staging.join(rel);
        match bytes {
            None => std::fs::create_dir_all(&to),
            // (On the disk before an older copy goes.)
            Some(bytes) => std::fs::File::create(&to).and_then(|mut file| file.write_all(bytes).and_then(|()| file.sync_all())),
        }
        .with_context(|| format!("writing {}", to.display()))?;
    }
    std::fs::write(staging.join(MARKER), b"").context("writing the marker")
}

fn backup(data_dir: &Path, title: &str, keep: usize, cap: u64, now: u64) -> Result<Outcome> {
    let source = data_dir.join(title);
    if keep == 0 || !present(&source)? {
        return Ok(Outcome::Nothing);
    }
    not_a_link(&source)?;
    let tree = read_tree(&source, cap)?;
    // No files: nothing to protect, and an emptied save must not push good copies out.
    if tree.values().all(Option::is_none) {
        return Ok(Outcome::Nothing);
    }
    let (parent, name) = data_dir.parent().zip(data_dir.file_name()).context("the data directory has no parent")?;
    let backups = parent.join("save-backups");
    let set = backups.join(name).join(title);
    victory_core::ensure_outside_repo(&set)?;
    for folder in [backups.as_path(), &backups.join(name), &set] {
        if present(folder)? {
            not_a_link(folder)?;
        }
    }
    let (found, next) = copies(&set)?;
    if let Some(newest) = found.last() {
        match read_tree(newest, cap) {
            Ok(old) if old == tree => {
                prune(&set, keep);
                return Ok(Outcome::Unchanged(newest.clone()));
            }
            Ok(_) => {}
            // A new copy holds the save all the same: nothing current is lost.
            Err(e) => tracing::warn!("save backup: could not compare with {}, so a new copy is made: {e:#}", newest.display()),
        }
    }
    anyhow::ensure!(next <= LAST, "no number is left for a new copy in {}", set.display());
    let copy = set.join(format!("auto-{next:06}-{}", crate::play::stamp(now)));
    let staging = copy.with_extension("partial");
    std::fs::create_dir_all(&set).with_context(|| format!("creating {}", set.display()))?;
    std::fs::create_dir(&staging).with_context(|| format!("creating {}", staging.display()))?;
    let written = write(&staging, &tree).and_then(|()| {
        // shortcut: checked, then renamed; an entry made with this name in between is not seen (and
        // `rename` may replace it if it is a file or an empty folder). A rename that never replaces
        // (MoveFileExW without MOVEFILE_REPLACE_EXISTING) if that ever matters.
        anyhow::ensure!(!present(&copy)?, "{} is already there", copy.display());
        std::fs::rename(&staging, &copy).with_context(|| format!("naming {}", copy.display()))
    });
    if let Err(e) = written {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }
    prune(&set, keep);
    Ok(Outcome::Copied(copy))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0000ABCD";

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("victory-backup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("data").join(ID).join("saves").join("c")).unwrap();
        dir
    }

    fn copied(o: Outcome) -> PathBuf {
        match o {
            Outcome::Copied(p) => p,
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn no_start_while_a_restore_holds_its_lock() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = scratch("restoring");
        let data = dir.join("data");
        let start = || not_while_restoring(&data, 0xABCD);
        assert!(start().is_ok(), "no lock");
        let lock = data.join(ID).join("restore-save.lock");
        // (As the script holds it: shared with nobody.)
        let held = std::fs::File::options().write(true).create_new(true).share_mode(0).open(&lock).unwrap();
        assert!(start().unwrap_err().to_string().contains("being restored"));
        drop(held);
        assert!(start().is_ok(), "a lock that nobody holds");
        // Cut off while it copied: nothing was moved yet.
        let staged = data.join(ID).join("restore-20260101-120000-000.partial");
        std::fs::create_dir_all(staged.join("storage")).unwrap();
        assert!(start().is_ok(), "the save is as it was");
        // Cut off between its moves: a part of the copy is not in its place, whichever is.
        let moving = staged.with_extension("moving");
        std::fs::rename(&staged, &moving).unwrap();
        assert!(start().unwrap_err().to_string().contains("cut off"));
        std::fs::remove_dir_all(data.join(ID).join("saves")).unwrap();
        assert!(start().unwrap_err().to_string().contains("cut off"));
        // Cut off after the last one.
        std::fs::remove_dir(moving.join("storage")).unwrap();
        assert!(start().is_ok(), "all of it is in its place");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn one_game_at_a_time_on_a_save() {
        use std::time::Duration;
        let dir = scratch("alone");
        let first = alone(&dir, Duration::ZERO).unwrap();
        assert!(alone(&dir, Duration::ZERO).unwrap_err().to_string().contains("already running"));
        // One that is closing is waited for.
        let closing = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            drop(first);
        });
        alone(&dir, Duration::from_secs(20)).unwrap();
        closing.join().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A fixed time, so a copy's whole name is known in advance.
    const NOW: u64 = 1_765_000_000;

    fn set_of(dir: &Path) -> PathBuf {
        dir.join("save-backups").join("data").join(ID)
    }

    /// A finished copy as `backup` writes it, holding `saves/c/s`.
    fn finished(set: &Path, name: &str, save: &[u8]) -> PathBuf {
        let copy = set.join(name);
        std::fs::create_dir_all(copy.join("saves").join("c")).unwrap();
        std::fs::write(copy.join("saves").join("c").join("s"), save).unwrap();
        std::fs::write(copy.join(MARKER), b"").unwrap();
        copy
    }

    fn entries(set: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(set).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    #[test]
    fn an_unrelated_entry_does_not_pick_the_number() {
        let dir = scratch("unrelated");
        let data = dir.join("data");
        std::fs::write(data.join(ID).join("saves").join("c").join("s"), b"1").unwrap();
        std::fs::create_dir_all(set_of(&dir).join("auto-999999999999-20200101-000000")).unwrap();
        let first = copied(backup(&data, ID, 5, CAP, NOW).unwrap());
        assert!(first.file_name().unwrap().to_string_lossy().starts_with("auto-000001-"), "{}", first.display());
        assert_eq!(backup(&data, ID, 5, CAP, NOW).unwrap(), Outcome::Unchanged(first));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_number_left_fails_and_prunes_nothing() {
        let dir = scratch("last");
        let (data, set) = (dir.join("data"), set_of(&dir));
        let save = data.join(ID).join("saves").join("c").join("s");
        std::fs::write(&save, b"live").unwrap();
        finished(&set, "auto-000001-20200101-000000", b"older");
        let last = finished(&set, "auto-999999999999-20200101-000001", b"last");
        let before = entries(&set);
        assert!(backup(&data, ID, 1, CAP, NOW).is_err());
        assert_eq!(entries(&set), before);
        // an unchanged save needs no new number: unchanged, and pruned as always
        std::fs::write(&save, b"last").unwrap();
        assert_eq!(backup(&data, ID, 1, CAP, NOW).unwrap(), Outcome::Unchanged(last));
        assert_eq!(entries(&set), ["auto-999999999999-20200101-000001"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_taken_name_fails_and_is_left_alone() {
        let dir = scratch("taken");
        let (data, set) = (dir.join("data"), set_of(&dir));
        std::fs::write(data.join(ID).join("saves").join("c").join("s"), b"1").unwrap();
        std::fs::create_dir_all(&set).unwrap();
        // a file, the kind of entry a rename could replace
        let theirs = set.join(format!("auto-000001-{}", crate::play::stamp(NOW)));
        std::fs::write(&theirs, b"x").unwrap();
        assert!(backup(&data, ID, 5, CAP, NOW).is_err());
        assert_eq!(std::fs::read(&theirs).unwrap(), b"x");
        assert_eq!(entries(&set).len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_that_grows_while_read_is_held_to_the_cap() {
        let dir = scratch("grow");
        let data = dir.join("data");
        let save = data.join(ID).join("saves").join("c").join("s");
        std::fs::write(&save, b"1234").unwrap();
        BETWEEN.set(Some(|path: &Path| {
            use std::io::Write;
            std::fs::OpenOptions::new().append(true).open(path).unwrap().write_all(b"5678").unwrap();
        }));
        let read = read_tree(&data.join(ID), 4);
        // grown once already: back to four bytes, so the backup too sees it grow while read
        std::fs::write(&save, b"1234").unwrap();
        let backed = backup(&data, ID, 5, 4, NOW);
        BETWEEN.set(None);
        assert!(read.is_err(), "{read:?}");
        assert!(backed.is_err(), "{backed:?}");
        assert!(!set_of(&dir).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_unreadable_newest_copy_counts_as_changed() {
        let dir = scratch("unreadable");
        let (data, set) = (dir.join("data"), set_of(&dir));
        std::fs::write(data.join(ID).join("saves").join("c").join("s"), b"1").unwrap();
        let old = finished(&set, "auto-000001-20200101-000000", b"1");
        let link = old.join("saves").join("j");
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&dir).output().unwrap();
        assert!(made.status.success());
        let new = copied(backup(&data, ID, 5, CAP, NOW).unwrap());
        assert_eq!(std::fs::read(new.join("saves").join("c").join("s")).unwrap(), b"1");
        assert!(old.exists());
        std::fs::remove_dir(&link).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn copies_on_change_and_prunes_only_its_own() {
        let dir = scratch("copy");
        let data = dir.join("data");
        let save = data.join(ID).join("saves").join("c").join("s");
        let run = |keep| backup(&data, ID, keep, CAP, NOW).unwrap();
        // folders without a file are not a save
        assert_eq!(run(5), Outcome::Nothing);
        std::fs::write(&save, b"1").unwrap();
        std::fs::create_dir_all(data.join(ID).join("temp")).unwrap();
        assert_eq!(run(0), Outcome::Nothing);
        let first = copied(run(5));
        assert_eq!(std::fs::read(first.join("saves/c/s")).unwrap(), b"1");
        assert!(!first.join("temp").exists());
        assert_eq!(run(5), Outcome::Unchanged(first.clone()));
        // someone's own folder with a name like ours, but no marker
        let theirs = first.parent().unwrap().join("auto-000000-20200101-000000");
        std::fs::create_dir(&theirs).unwrap();
        // nor one with a marker we did not write
        let marked = first.parent().unwrap().join("auto-1-20200101-000000");
        std::fs::create_dir(&marked).unwrap();
        std::fs::write(marked.join(MARKER), b"").unwrap();
        std::fs::write(&save, b"2").unwrap();
        let second = copied(run(5));
        // lowering the count prunes without a change
        assert_eq!(run(1), Outcome::Unchanged(second.clone()));
        assert!(!first.exists() && second.exists() && theirs.exists());
        // a copy "from the future" does not make a new one count as old
        let later = second.parent().unwrap().join("auto-000009-29990101-000000");
        std::fs::rename(&second, &later).unwrap();
        std::fs::write(&save, b"3").unwrap();
        let third = copied(run(1));
        assert!(third.exists() && !later.exists() && theirs.exists() && marked.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_copy_that_cannot_be_removed_stays_whole() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = scratch("held");
        let (data, set) = (dir.join("data"), set_of(&dir));
        std::fs::write(data.join(ID).join("saves").join("c").join("s"), b"live").unwrap();
        let old = finished(&set, "auto-000001-20200101-000000", b"old");
        let files = [old.join("saves").join("c").join("s"), old.join("saves").join("z")];
        std::fs::write(&files[1], b"z").unwrap();
        // Readable by others, but not to be deleted.
        let held = std::fs::File::options().read(true).share_mode(1).open(&files[1]).unwrap();
        let new = copied(backup(&data, ID, 1, CAP, NOW).unwrap());
        assert_eq!(copies(&set).unwrap().0, [old.clone(), new.clone()]);
        assert!(files.iter().all(|f| f.is_file()), "all of it is still there");
        drop(held);
        assert_eq!(backup(&data, ID, 1, CAP, NOW).unwrap(), Outcome::Unchanged(new));
        assert_eq!(entries(&set).len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn copies_without_a_save_do_not_push_out_the_last_one_with_it() {
        let dir = scratch("emptied");
        let (data, set) = (dir.join("data"), set_of(&dir));
        let older = finished(&set, "auto-000001-20200101-000000", b"older");
        let good = finished(&set, "auto-000002-20200102-000000", b"good");
        // The live `saves` has no file, but `storage` changes at every start.
        let storage = data.join(ID).join("storage");
        std::fs::create_dir_all(&storage).unwrap();
        for n in 0..4u8 {
            std::fs::write(storage.join("s"), [n]).unwrap();
            copied(backup(&data, ID, 2, CAP, NOW).unwrap());
        }
        assert!(older.is_dir() && good.join("saves").join("c").join("s").is_file(), "the last two different saves");
        assert_eq!(entries(&set).len(), 4);
        // One save, bad or not, start after start: it counts once.
        std::fs::write(data.join(ID).join("saves").join("c").join("s"), b"bad").unwrap();
        for n in 4..8u8 {
            std::fs::write(storage.join("s"), [n]).unwrap();
            copied(backup(&data, ID, 2, CAP, NOW).unwrap());
        }
        assert!(good.is_dir() && !older.exists());
        assert_eq!(entries(&set).len(), 3);
        // Another one: two that differ.
        std::fs::write(data.join(ID).join("saves").join("c").join("s"), b"new").unwrap();
        copied(backup(&data, ID, 2, CAP, NOW).unwrap());
        assert!(!good.exists());
        assert_eq!(entries(&set).len(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Nor does a copy whose save cannot be looked at count as one without; the others go as always.
    #[test]
    fn a_copy_that_cannot_be_read_stays() {
        let dir = scratch("unread");
        let (data, set) = (dir.join("data"), set_of(&dir));
        let twice = finished(&set, "auto-000001-20200101-000000", b"same");
        let newer = finished(&set, "auto-000002-20200101-000000", b"same");
        let old = finished(&set, "auto-000003-20200101-000000", b"old");
        // (A file here: a folder that cannot be listed.)
        std::fs::remove_dir_all(old.join("saves")).unwrap();
        std::fs::write(old.join("saves"), b"x").unwrap();
        let storage = data.join(ID).join("storage");
        std::fs::create_dir_all(&storage).unwrap();
        std::fs::write(storage.join("s"), b"s").unwrap();
        copied(backup(&data, ID, 1, CAP, NOW).unwrap());
        assert!(old.join(MARKER).is_file() && newer.exists() && !twice.exists());
        assert_eq!(entries(&set).len(), 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_link_or_a_too_large_save_fails() {
        let dir = scratch("link");
        let data = dir.join("data");
        std::fs::write(data.join(ID).join("saves").join("c").join("s"), b"12345").unwrap();
        assert!(backup(&data, ID, 5, 4, NOW).is_err());
        // a root that is a file is not a save
        std::fs::write(data.join(ID).join("storage"), b"x").unwrap();
        assert!(backup(&data, ID, 5, CAP, NOW).is_err());
        std::fs::remove_file(data.join(ID).join("storage")).unwrap();
        let elsewhere = dir.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        let link = data.join(ID).join("storage");
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&elsewhere).output().unwrap();
        assert!(made.status.success());
        assert!(backup(&data, ID, 5, CAP, NOW).is_err());
        std::fs::remove_dir(&link).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_bounded_read_consumes_at_most_one_byte_past_the_budget() {
        struct Counted<'a>(&'a [u8], usize);
        impl Read for Counted<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = self.0.read(buf)?;
                self.1 += n;
                Ok(n)
            }
        }
        let long = vec![7u8; 1 << 20];
        let mut reader = Counted(&long, 0);
        let mut left = 4;
        assert!(read_capped(&mut reader, &mut left).is_err());
        assert!(reader.1 <= 5, "{} bytes read", reader.1);
        assert_eq!(read_capped(&b"1234"[..], &mut left).unwrap(), b"1234");
        assert_eq!(left, 0);
    }

    /// `VICTORY_BACKUP_TIMING=<a COPY of a data directory>`: the start's cost on a real save.
    #[test]
    #[ignore]
    fn timing() {
        let data = PathBuf::from(std::env::var_os("VICTORY_BACKUP_TIMING").unwrap());
        // The step a start runs, with its log line and the restore command it prints.
        victory_core::logging::init("info");
        for entry in std::fs::read_dir(&data).unwrap().flatten() {
            at_start(&data, u32::from_str_radix(&entry.file_name().to_string_lossy(), 16).unwrap());
        }
        for pass in ["unchanged", "unchanged", "unchanged"] {
            for entry in std::fs::read_dir(&data).unwrap().flatten() {
                let title = entry.file_name().to_string_lossy().into_owned();
                let t = std::time::Instant::now();
                let o = backup(&data, &title, 5, CAP, now()).unwrap();
                println!("{pass}: {:.1} ms {o:?}", t.elapsed().as_secs_f64() * 1000.0);
            }
        }
    }
}
