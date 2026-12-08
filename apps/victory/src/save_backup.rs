//! The save copied before the title starts: `saves` and `storage` of the title's folder in the data
//! directory, into `<data directory>\..\save-backups\<its name>\<title id>\auto-<number>-<time>`.
//! The newest `VICTORY_SAVE_BACKUPS` (5; 0: off) are kept. Nothing is restored from here:
//! `scripts\restore-save.ps1` does that, run by hand.

use std::collections::BTreeMap;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// A copy of ours has this file; nothing without it is compared or removed.
const MARKER: &str = "victory-auto-backup";
const ROOTS: [&str; 2] = ["saves", "storage"];
/// shortcut: the whole save is held in memory (it is about 1 MB); stream it if it grows past this.
const CAP: u64 = 256 << 20;

/// Relative path to a file's bytes, or `None` for a folder.
type Tree = BTreeMap<PathBuf, Option<Vec<u8>>>;

#[derive(Debug, PartialEq)]
enum Outcome {
    /// Off, or no save to copy yet.
    Nothing,
    Unchanged(PathBuf),
    Copied(PathBuf),
}

/// The step of a start. A failure is said and the start goes on.
pub(crate) fn at_start(data_dir: &Path, title: u32) {
    let keep = std::env::var("VICTORY_SAVE_BACKUPS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(5);
    let started = std::time::Instant::now();
    let done = std::path::absolute(data_dir)
        .map_err(anyhow::Error::from)
        .and_then(|data| backup(&data, &format!("{title:08X}"), keep, CAP).map(|o| (o, data)));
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
        Err(e) => {
            // (`VICTORY_LOG` may have switched the log off; a failure is said all the same.)
            if !tracing::enabled!(tracing::Level::ERROR) {
                eprintln!("save backup FAILED, the save was NOT backed up: {e:#}");
            }
            tracing::error!("save backup FAILED, the save was NOT backed up: {e:#}");
        }
    }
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

fn read_into(base: &Path, rel: &Path, tree: &mut Tree, left: &mut u64) -> Result<()> {
    let path = base.join(rel);
    let meta = not_a_link(&path)?;
    if meta.is_dir() {
        tree.insert(rel.to_path_buf(), None);
        for entry in std::fs::read_dir(&path).with_context(|| format!("listing {}", path.display()))? {
            read_into(base, &rel.join(entry?.file_name()), tree, left)?;
        }
    } else {
        *left = left.checked_sub(meta.len()).context("the save is larger than the backup takes")?;
        let bytes = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        tree.insert(rel.to_path_buf(), Some(bytes));
    }
    Ok(())
}

fn read_tree(folder: &Path, cap: u64) -> Result<Tree> {
    let (mut tree, mut left) = (Tree::new(), cap);
    for root in ROOTS {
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

/// Our finished copies in `set`, oldest first, and the next free number.
fn copies(set: &Path) -> Result<(Vec<PathBuf>, u64)> {
    let (mut found, mut next) = (Vec::new(), 1);
    if !present(set)? {
        return Ok((Vec::new(), next));
    }
    for entry in std::fs::read_dir(set).with_context(|| format!("listing {}", set.display()))? {
        let entry = entry.with_context(|| format!("listing {}", set.display()))?;
        let Some((n, whole)) = number(&entry.file_name().to_string_lossy()) else { continue };
        next = next.max(n.saturating_add(1));
        let path = entry.path();
        if whole && not_a_link(&path).is_ok_and(|m| m.is_dir()) && not_a_link(&path.join(MARKER)).is_ok_and(|m| m.is_file() && m.len() == 0) {
            found.push((n, path));
        }
    }
    found.sort();
    Ok((found.into_iter().map(|(_, p)| p).collect(), next))
}

fn prune(set: &Path, keep: usize) {
    let found = match copies(set) {
        Ok((found, _)) => found,
        Err(e) => return tracing::error!("save backup: old copies not removed: {e:#}"),
    };
    for old in found.iter().rev().skip(keep) {
        if let Err(e) = std::fs::remove_dir_all(old) {
            tracing::error!("save backup: could not remove the old copy {}: {e}", old.display());
        }
    }
}

fn write(staging: &Path, tree: &Tree) -> Result<()> {
    for (rel, bytes) in tree {
        let to = staging.join(rel);
        match bytes {
            None => std::fs::create_dir_all(&to),
            Some(bytes) => std::fs::write(&to, bytes),
        }
        .with_context(|| format!("writing {}", to.display()))?;
    }
    std::fs::write(staging.join(MARKER), b"").context("writing the marker")
}

fn backup(data_dir: &Path, title: &str, keep: usize, cap: u64) -> Result<Outcome> {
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
    if let Some(newest) = found.last()
        && read_tree(newest, cap).is_ok_and(|old| old == tree)
    {
        prune(&set, keep);
        return Ok(Outcome::Unchanged(newest.clone()));
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let copy = set.join(format!("auto-{next:06}-{}", crate::play::stamp(now)));
    let staging = copy.with_extension("partial");
    std::fs::create_dir_all(&set).with_context(|| format!("creating {}", set.display()))?;
    std::fs::create_dir(&staging).with_context(|| format!("creating {}", staging.display()))?;
    let written = write(&staging, &tree)
        .and_then(|()| std::fs::rename(&staging, &copy).with_context(|| format!("naming {}", copy.display())));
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
    fn copies_on_change_and_prunes_only_its_own() {
        let dir = scratch("copy");
        let data = dir.join("data");
        let save = data.join(ID).join("saves").join("c").join("s");
        let run = |keep| backup(&data, ID, keep, CAP).unwrap();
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
    fn a_link_or_a_too_large_save_fails() {
        let dir = scratch("link");
        let data = dir.join("data");
        std::fs::write(data.join(ID).join("saves").join("c").join("s"), b"12345").unwrap();
        assert!(backup(&data, ID, 5, 4).is_err());
        // a root that is a file is not a save
        std::fs::write(data.join(ID).join("storage"), b"x").unwrap();
        assert!(backup(&data, ID, 5, CAP).is_err());
        std::fs::remove_file(data.join(ID).join("storage")).unwrap();
        let elsewhere = dir.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        let link = data.join(ID).join("storage");
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&elsewhere).output().unwrap();
        assert!(made.status.success());
        assert!(backup(&data, ID, 5, CAP).is_err());
        std::fs::remove_dir(&link).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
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
                let o = backup(&data, &title, 5, CAP).unwrap();
                println!("{pass}: {:.1} ms {o:?}", t.elapsed().as_secs_f64() * 1000.0);
            }
        }
    }
}
