//! `victory optimize`: looks at this PC, picks the few settings there is a reason for, writes quality presets for
//! the F1 menu and says why (docs/optimize.md). Only on request; nothing is sent anywhere.
//!
//! Setting lines go only into `victory play`'s own `victory-settings.txt`: the launcher and `play-foxhound.ps1`
//! save what they find in the repository's file as their own choice, which `--undo` could not take back. Beside
//! either file go `victory-presets.txt` and `victory-auto.txt` (what was written, and why).

mod probe;
mod rules;

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{ErrorKind, Write as _};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

use crate::play;

const SETTINGS: &str = "victory-settings.txt";
const RECORD: &str = "victory-auto.txt";
const PRESETS: &str = "victory-presets.txt";
const LOCK: &str = "victory-auto.lock";
const RECORD_HEAD: &str = "# victory optimize record";

#[derive(clap::Args)]
pub struct Optimize {
    /// The settings file to look at and write beside [default: `victory play`'s own].
    #[arg(long)]
    file: Option<PathBuf>,
    /// Write: setting lines (`victory play`'s file only), the quality presets and the record.
    #[arg(long, conflicts_with = "undo")]
    apply: bool,
    /// Take out what `--apply` wrote.
    #[arg(long)]
    undo: bool,
}

pub fn run(o: &Optimize) -> Result<()> {
    let home = play::home()?;
    let plays = home.join(SETTINGS);
    let target = o.file.clone().unwrap_or_else(|| plays.clone());
    let running = probe::game_running();
    let _lock = if o.apply || o.undo {
        ensure!(
            target.file_name().is_some_and(|n| n.eq_ignore_ascii_case(SETTINGS)),
            "{}: the file to change must be named {SETTINGS}",
            target.display()
        );
        // The running game's menu writes the file at every change.
        ensure!(!running, "the game is running, or Windows would not say; close it first (a plain preview is fine)");
        ensure!(
            !target.symlink_metadata().is_ok_and(|m| m.is_symlink()),
            "{}: this is a link; nothing is changed through it",
            target.display()
        );
        Some(lock(&target)?)
    } else {
        None
    };
    let own = same_file(&plays, &target);
    let lines = if o.undo {
        undo(&target, own)?
    } else {
        look(&target, own, o.apply, |adapter| {
            let mut facts = probe::facts(adapter, running);
            let (dlss, fsr) = upscaler_files(&target, own);
            (facts.dlss_files, facts.fsr_files, facts.play_home) = (Some(dlss), Some(fsr), own.then(|| home.clone()));
            // Asked again after the probe, the slow part: a game started meanwhile stops the writes.
            facts.running_after_probe = probe::game_running();
            facts
        })?
    };
    for line in lines {
        println!("{line}");
    }
    Ok(())
}

/// Whether NVIDIA's and AMD's files are where the next start looks: `victory play`'s places for its own settings
/// file; `play-foxhound.ps1`'s for any other (a folder the switch names, else beside the settings file).
fn upscaler_files(target: &Path, own: bool) -> (bool, bool) {
    if own {
        let program = std::env::current_exe().unwrap_or_default();
        let here = program.parent().unwrap_or(Path::new("."));
        return (play::streamline_dir(here).is_some(), play::fsr_dir(here).is_some());
    }
    use victory_hle::fsr::{DEFAULT_DIR, LOADER, UPSCALER};
    let repo = target.parent().unwrap_or(Path::new("."));
    let folder = |switch: &str, default: &str| {
        std::env::var_os(switch).filter(|v| !v.is_empty()).map_or_else(|| repo.join(default), PathBuf::from)
    };
    let nvidia = folder("VICTORY_STREAMLINE_DIR", r"nvidia-sdk\Streamline\bin\x64");
    let amd = folder("VICTORY_FSR_DIR", DEFAULT_DIR);
    (nvidia.join("sl.interposer.dll").is_file(), amd.join(LOADER).is_file() && amd.join(UPSCALER).is_file())
}

/// Looks, decides and, with `apply`, writes. Returns what to tell the player.
fn look(target: &Path, own: bool, apply: bool, facts: impl FnOnce(Option<&str>) -> rules::Facts) -> Result<Vec<String>> {
    let record_file = target.with_file_name(RECORD);
    let presets_file = target.with_file_name(PRESETS);
    let record = ours_to_write(&record_file, RECORD_HEAD)?;
    ours_to_write(&presets_file, rules::PRESETS_HEAD)?;
    let before = read(target)?;
    // A record beside any other file claims nothing there.
    let owned = if own { rules::ours(&record) } else { BTreeMap::new() };
    let kept = rules::without_ours(&before, &owned);
    let held = rules::held(&kept);
    let facts = facts(held.get("VICTORY_ADAPTER").map(String::as_str));
    let choices = rules::decide(&facts, &held);
    let presets = rules::presets(&facts, &held);
    let mut lines = report(&facts, &held, &choices, own);
    lines.push(String::new());
    if !apply {
        lines.push("The presets it would write:".to_owned());
        lines.extend(presets.lines().skip(1).map(|l| format!("  {l}")));
        lines.push(format!("Nothing was written ({} is as it was). --apply writes.", target.display()));
        return Ok(lines);
    }
    // shortcut: a game started between this answer and the writes (milliseconds) is not seen.
    ensure!(
        !facts.game_running && !facts.running_after_probe,
        "the game is running, or Windows would not say; close it first. Nothing changed"
    );

    let written: &[rules::Choice] = if own { &choices } else { &[] };
    let head = format!("{RECORD_HEAD}\r\n");
    let mut changed = false;
    if own {
        // Before the record claims anything: a file saved since it was read stops the run here.
        unchanged(target, &before)?;
        // While the file is replaced the record names old and new lines, so whichever the file ends up with can be
        // undone. (Each key has one value we ever write.)
        let mut both = owned.clone();
        both.extend(written.iter().map(|c| (c.key.to_owned(), c.value.to_owned())));
        let both: String = both.iter().map(|(k, v)| format!("{k}={v}\r\n")).collect();
        let after = rules::with_choices(&kept, written);
        changed = after != before;
        claim_and_replace(target, &record_file, &record, &format!("{head}{both}"), &before, &after)?;
    }
    write(&presets_file, &presets)?;
    let comments: String = lines.iter().map(|l| format!("# {l}").trim_end().to_owned() + "\r\n").collect();
    write(&record_file, &rules::with_choices(&format!("{head}{comments}"), written))?;
    lines.push(if changed {
        format!("Done: {} changed (reasons: {RECORD} beside it). Applies at the next start.", target.display())
    } else {
        format!("Done: presets and reasons written beside {}; its settings are as they were.", target.display())
    });
    Ok(lines)
}

/// Takes out of `target` what `--apply` put there and beside it.
fn undo(target: &Path, own: bool) -> Result<Vec<String>> {
    let record_file = target.with_file_name(RECORD);
    let presets_file = target.with_file_name(PRESETS);
    let record = ours_to_write(&record_file, RECORD_HEAD)?;
    let presets = ours_to_write(&presets_file, rules::PRESETS_HEAD)?;
    let mut said = Vec::new();
    if own {
        let before = read(target)?;
        let after = rules::without_ours(&before, &rules::ours(&record));
        if after != before {
            // (A byte-order mark left alone is an empty file.)
            if after.trim_start_matches('\u{feff}').is_empty() {
                remove(target, &before)?;
            } else {
                replace(target, &before, &after)?;
            }
            said.push(format!("Took this tool's setting lines out of {}; lines you changed since stay.", target.display()));
        }
    }
    for (file, text) in [(record_file, record), (presets_file, presets)] {
        if !text.is_empty() {
            remove(&file, &text)?;
            said.push(format!("Removed {}.", file.display()));
        }
    }
    if said.is_empty() {
        said.push("There was nothing of this tool's to take out.".to_owned());
    }
    Ok(said)
}

/// Held until dropped (opened with no sharing): a second `--apply` or `--undo` in this folder is refused.
fn lock(target: &Path) -> Result<File> {
    let file = target.with_file_name(LOCK);
    make_folder(&file)?;
    File::options().create(true).truncate(false).write(true).share_mode(0).open(&file).with_context(|| {
        format!("{}: another `victory optimize` is at work, or the folder cannot be written", file.display())
    })
}

fn make_folder(file: &Path) -> Result<()> {
    match file.parent().filter(|d| !d.as_os_str().is_empty()) {
        Some(folder) => std::fs::create_dir_all(folder).with_context(|| folder.display().to_string()),
        None => Ok(()),
    }
}

/// A file's text, empty when there is none. A file that is there but cannot be read stops the tool: taking it for
/// empty would write over what the player saved.
fn read(file: &Path) -> Result<String> {
    match std::fs::read_to_string(file) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e).with_context(|| format!("{}: nothing changed", file.display())),
    }
}

/// The text of a file this tool writes whole: someone else's file of that name stops it.
fn ours_to_write(file: &Path, head: &str) -> Result<String> {
    let text = read(file)?;
    ensure!(
        text.is_empty() || text.trim_start_matches('\u{feff}').lines().next() == Some(head),
        "{}: not a file this tool wrote; move it away first. Nothing changed",
        file.display()
    );
    Ok(text)
}

/// Stops unless `file` still reads `expected` (the F1 menu or the launcher may have saved meanwhile).
// shortcut: a save between this look and the change is lost; the game, the usual writer, is refused before.
fn unchanged(file: &Path, expected: &str) -> Result<()> {
    ensure!(read(file)? == expected, "{} changed while this ran; run it again", file.display());
    Ok(())
}

fn replace(file: &Path, expected: &str, text: &str) -> Result<()> {
    unchanged(file, expected)?;
    write(file, text)
}

/// Writes the record's `claim`, then `after` over `target` if it differs from `before`. A refused replace puts the
/// record back as it was (`record`, or none): a claim on a line this run never wrote would let `--undo` take it.
fn claim_and_replace(target: &Path, record_file: &Path, record: &str, claim: &str, before: &str, after: &str) -> Result<()> {
    write(record_file, claim)?;
    let Err(refused) = (if after == before { Ok(()) } else { replace(target, before, after) }) else { return Ok(()) };
    let back = if record.is_empty() { std::fs::remove_file(record_file).map_err(anyhow::Error::from) } else { write(record_file, record) };
    Err(match back {
        Ok(()) => refused,
        Err(e) => refused.context(format!("{} could not be put back ({e:#}): move it away before --undo", record_file.display())),
    })
}

fn remove(file: &Path, expected: &str) -> Result<()> {
    unchanged(file, expected)?;
    std::fs::remove_file(file).with_context(|| file.display().to_string())
}

/// Written beside and renamed over, so a stop half way leaves the old file.
fn write(file: &Path, text: &str) -> Result<()> {
    make_folder(file)?;
    // A name of this run's own, made anew: never over a file that is there.
    let mut beside = file.as_os_str().to_owned();
    beside.push(format!(".{}.tmp", std::process::id()));
    let mut new = File::options()
        .write(true)
        .create_new(true)
        .open(&beside)
        .with_context(|| Path::new(&beside).display().to_string())?;
    let written = new.write_all(text.as_bytes());
    drop(new);
    written
        .and_then(|()| std::fs::rename(&beside, file))
        .inspect_err(|_| drop(std::fs::remove_file(&beside)))
        .with_context(|| file.display().to_string())
}

/// Whether the two paths name one file (which need not be there). Not sure counts as no.
fn same_file(a: &Path, b: &Path) -> bool {
    let full = |p: &Path| {
        let folder = p.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        Some(std::fs::canonicalize(folder).ok()?.join(p.file_name()?).to_string_lossy().to_lowercase())
    };
    a == b || full(a).is_some_and(|a| full(b) == Some(a))
}

fn gib(mib: u64) -> String {
    format!("{:.1} GiB", mib as f64 / 1024.0)
}

fn machine(f: &rules::Facts) -> Vec<String> {
    let known = |v: Option<String>| v.unwrap_or_else(|| "not known".to_owned());
    let card = f.card.as_ref().map(|c| {
        format!(
            "{} (vendor {:#06x}), {} of its own, budget now {}, driver {}, ray tracing tier {}",
            c.name,
            c.vendor,
            gib(c.own_mib),
            known(c.budget_mib.map(gib)),
            known(c.driver.clone()),
            known(c.rt_tier.map(|t| if t == 0 { "none".to_owned() } else { format!("{}.{}", t / 10, t % 10) })),
        )
    });
    vec![
        format!("Card      : {}", known(card)),
        format!(
            "PC        : {} memory, {} threads, Windows build {}",
            known(f.ram_mib.map(gib)),
            known(f.processors.map(|n| n.to_string())),
            known(f.windows_build.map(|b| b.to_string())),
        ),
        format!("Screen    : {}", known(f.monitor.map(|(w, h, hz)| format!("{w}x{h} at {hz} Hz")))),
    ]
}

/// What was looked at, what is picked and why, as the console shows it and the record keeps it.
fn report(f: &rules::Facts, held: &BTreeMap<String, String>, choices: &[rules::Choice], own: bool) -> Vec<String> {
    let mut out = machine(f);
    out.push(String::new());
    if choices.is_empty() {
        out.push("No setting to write.".to_owned());
    } else if !own {
        out.push(
            "Settings are written only to `victory play`'s own file; the launcher and play-foxhound.ps1 keep their own \
             choices, so set these there."
                .to_owned(),
        );
    }
    let verb = if own { "Picks     " } else { "Suggests  " };
    for c in choices {
        out.push(format!("{verb}: {}={} [{}]", c.key, c.value, c.basis));
        out.push(format!("            {}", c.why));
    }
    if own && !choices.is_empty() {
        out.push("A written line also goes over --profile, --series-s and --res given at a start.".to_owned());
    }
    for key in rules::LOOKED_AT {
        if let Some(value) = held.get(key) {
            out.push(format!("Yours     : {key}={value} is in the file already and stays."));
        }
    }
    out.push(String::new());
    out.extend(rules::LEFT_ALONE.iter().map(|l| format!("Left alone: {l}")));
    out.extend(rules::warnings(f).iter().map(|w| format!("Note      : {w}")));
    out
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    /// A folder of this test's own, gone when it is dropped.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let path = std::env::temp_dir().join(format!("victory-optimize-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Folder(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn apply(file: &Path, own: bool) -> Result<Vec<String>> {
        look(file, own, true, |_| rules::Facts::default())
    }

    #[test]
    fn plays_file_gets_the_lines_once_and_undo_gives_it_back() {
        let folder = Folder::new("own");
        let file = folder.0.join(SETTINGS);
        std::fs::write(&file, "VICTORY_MENU_FPS=60\r\n").unwrap();
        look(&file, true, false, |_| rules::Facts::default()).unwrap();
        assert!(!folder.0.join(RECORD).exists() && !folder.0.join(PRESETS).exists());
        apply(&file, true).unwrap();
        let once = read(&file).unwrap();
        assert_eq!(once, "VICTORY_MENU_FPS=60\r\nVICTORY_MENU_RT=off\r\n");
        let record = read(&folder.0.join(RECORD)).unwrap();
        apply(&file, true).unwrap();
        assert_eq!(read(&file).unwrap(), once);
        assert_eq!(read(&folder.0.join(RECORD)).unwrap(), record);
        undo(&file, true).unwrap();
        assert_eq!(read(&file).unwrap(), "VICTORY_MENU_FPS=60\r\n");
        assert!(!folder.0.join(RECORD).exists() && !folder.0.join(PRESETS).exists());
    }

    #[test]
    fn any_other_file_is_left_byte_for_byte() {
        let folder = Folder::new("other");
        let file = folder.0.join(SETTINGS);
        // An empty one stays, and a record carried over from elsewhere claims no line in it.
        for text in ["", "VICTORY_MENU_RT=off\r\n"] {
            std::fs::write(&file, text).unwrap();
            std::fs::write(folder.0.join(RECORD), format!("{RECORD_HEAD}\r\nVICTORY_MENU_RT=off\r\n")).unwrap();
            apply(&file, false).unwrap();
            assert_eq!(read(&file).unwrap(), text);
            assert!(folder.0.join(PRESETS).exists());
            undo(&file, false).unwrap();
            assert!(file.exists() && !folder.0.join(PRESETS).exists());
            assert_eq!(read(&file).unwrap(), text);
        }
    }

    #[test]
    fn someone_elses_file_of_our_name_stops_it_before_any_write() {
        for name in [RECORD, PRESETS] {
            let folder = Folder::new("foreign");
            let file = folder.0.join(SETTINGS);
            std::fs::write(folder.0.join(name), "my notes\r\n").unwrap();
            assert!(apply(&file, true).is_err());
            assert!(undo(&file, true).is_err());
            assert!(!file.exists());
            assert_eq!(read(&folder.0.join(name)).unwrap(), "my notes\r\n");
        }
    }

    #[test]
    fn one_writer_at_a_time() {
        let folder = Folder::new("lock");
        let file = folder.0.join(SETTINGS);
        let held = lock(&file).unwrap();
        assert!(lock(&file).is_err());
        drop(held);
        assert!(lock(&file).is_ok());
    }

    #[test]
    fn a_file_that_cannot_be_read_is_not_empty() {
        let folder = Folder::new("read");
        let file = folder.0.join(SETTINGS);
        assert_eq!(read(&file).unwrap(), "");
        std::fs::write(&file, [0xff, 0xfe, 0x00]).unwrap();
        assert!(read(&file).is_err());
        let theirs = folder.0.join(format!("{SETTINGS}.tmp"));
        std::fs::write(&theirs, "theirs").unwrap();
        write(&file, "VICTORY_MENU_FPS=60\r\n").unwrap();
        assert_eq!(read(&theirs).unwrap(), "theirs");
        // A file saved by another since it was read is left as it is.
        assert!(replace(&file, "", "x").is_err());
        assert!(remove(&file, "").is_err());
        assert_eq!(read(&file).unwrap(), "VICTORY_MENU_FPS=60\r\n");
    }

    #[test]
    fn the_repositorys_upscaler_files_are_found_for_its_settings_file() {
        let folder = Folder::new("sdk");
        let file = folder.0.join(SETTINGS);
        // (With a switch naming another folder in the test's surroundings, that one counts.)
        if std::env::var_os("VICTORY_FSR_DIR").is_some() || std::env::var_os("VICTORY_STREAMLINE_DIR").is_some() {
            return;
        }
        assert_eq!(upscaler_files(&file, false), (false, false));
        let amd = folder.0.join(victory_hle::fsr::DEFAULT_DIR);
        std::fs::create_dir_all(&amd).unwrap();
        for name in [victory_hle::fsr::LOADER, victory_hle::fsr::UPSCALER] {
            std::fs::write(amd.join(name), "x").unwrap();
        }
        assert_eq!(upscaler_files(&file, false), (false, true));
    }

    #[test]
    fn a_save_during_the_look_leaves_no_claim_on_it() {
        let folder = Folder::new("meanwhile");
        let file = folder.0.join(SETTINGS);
        let applied = look(&file, true, true, |_| {
            std::fs::write(&file, "VICTORY_MENU_RT=off\r\n").unwrap();
            rules::Facts::default()
        });
        assert!(applied.is_err());
        undo(&file, true).unwrap();
        assert_eq!(read(&file).unwrap(), "VICTORY_MENU_RT=off\r\n");
    }

    #[test]
    fn a_save_before_the_replace_takes_the_claim_back() {
        let folder = Folder::new("claim");
        let file = folder.0.join(SETTINGS);
        let record_file = folder.0.join(RECORD);
        let claim = format!("{RECORD_HEAD}\r\nVICTORY_MENU_RT=off\r\n");
        // An editor saved the line after the run read the file empty: once with no record before, once with one.
        for earlier in [String::new(), format!("{RECORD_HEAD}\r\n# an earlier run\r\n")] {
            std::fs::write(&file, "VICTORY_MENU_RT=off\r\n").unwrap();
            if !earlier.is_empty() {
                std::fs::write(&record_file, &earlier).unwrap();
            }
            assert!(claim_and_replace(&file, &record_file, &earlier, &claim, "", "VICTORY_MENU_RT=off\r\n").is_err());
            assert_eq!(read(&record_file).unwrap(), earlier);
            assert_eq!(record_file.exists(), !earlier.is_empty());
            undo(&file, true).unwrap();
            assert_eq!(read(&file).unwrap(), "VICTORY_MENU_RT=off\r\n");
        }
    }

    #[test]
    fn a_game_started_during_the_probe_stops_the_writes() {
        let folder = Folder::new("started");
        let file = folder.0.join(SETTINGS);
        std::fs::write(&file, "VICTORY_MENU_FPS=60\r\n").unwrap();
        let started = rules::Facts { running_after_probe: true, ..rules::Facts::default() };
        assert!(look(&file, true, true, |_| started.clone()).is_err());
        assert_eq!(read(&file).unwrap(), "VICTORY_MENU_FPS=60\r\n");
        assert!(!folder.0.join(RECORD).exists() && !folder.0.join(PRESETS).exists());
    }

    #[test]
    fn the_byte_order_mark_stays_with_the_players_lines() {
        let folder = Folder::new("mark");
        let file = folder.0.join(SETTINGS);
        let record = format!("{RECORD_HEAD}\r\nVICTORY_MENU_RT=off\r\n");
        std::fs::write(folder.0.join(RECORD), &record).unwrap();
        std::fs::write(&file, "\u{feff}VICTORY_MENU_RT=off\r\nVICTORY_MENU_FPS=60\r\n").unwrap();
        undo(&file, true).unwrap();
        assert_eq!(read(&file).unwrap(), "\u{feff}VICTORY_MENU_FPS=60\r\n");
        // Only ours behind the mark: the file goes, as an empty one does.
        std::fs::write(folder.0.join(RECORD), &record).unwrap();
        std::fs::write(&file, "\u{feff}VICTORY_MENU_RT=off\r\n").unwrap();
        undo(&file, true).unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn paths_are_told_apart() {
        let here = Path::new(SETTINGS);
        assert!(same_file(here, &Path::new(".").join("VICTORY-SETTINGS.TXT")));
        assert!(!same_file(here, &std::env::temp_dir().join(SETTINGS)));
    }

    #[test]
    fn the_launchers_arguments_are_understood() {
        let path = r"G:\a folder\victory-settings.txt";
        let cli = crate::Cli::try_parse_from(["victory", "optimize", "--apply", "--file", path]).unwrap();
        let crate::Command::Optimize(o) = cli.command else { panic!("not optimize") };
        assert!(o.apply && !o.undo);
        assert_eq!(o.file, Some(PathBuf::from(path)));
        assert!(crate::Cli::try_parse_from(["victory", "optimize", "--apply", "--undo"]).is_err());
    }
}
