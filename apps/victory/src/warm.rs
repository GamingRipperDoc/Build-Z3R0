//! `victory warm`: host pipelines made ahead of a run (`known_pipelines`), in
//! processes of their own: a compiler that crashes or hangs costs one pipeline.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use victory_hle::known_pipelines as known;

/// Pipelines a process makes before another takes its place: the compiler's
/// and the translations' memory goes with it.
const AT_ONCE: usize = 40;
/// A pipeline that takes longer is taken for one the compiler hangs on.
const LONGEST: Duration = Duration::from_secs(180);
/// A start with fewer pipelines to make than this goes straight to the game:
/// what a run adds to its list is in the driver's cache already.
const FEW: usize = 100;

fn folder() -> Result<PathBuf> {
    let cfg = victory_core::Config::load()?;
    Ok(cfg.cache_subdir("shaders")?.with_file_name("pipelines"))
}

pub fn run(jobs: Option<usize>, limit: Option<usize>, again: bool, used: bool, these: Option<String>) -> Result<()> {
    let dir = folder()?;
    if let Some(these) = these {
        return make(&dir, &these);
    }
    let began = Instant::now();
    let plan = Plan::of(&dir, again, used);
    let mut all = plan.to_make;
    all.truncate(limit.unwrap_or(usize::MAX));
    let jobs = jobs.unwrap_or_else(default_jobs).max(1);
    let fingerprint = plan.fingerprint;
    println!(
        "{} pipelines known, {} made before ({fingerprint}), {} bad; {} to make, {jobs} processes",
        plan.keys.len(),
        plan.made_before,
        plan.bad,
        all.len()
    );
    let told = |count: usize| {
        if count.is_multiple_of(1000) {
            println!("{count} of {}, {:.0} s", all.len(), began.elapsed().as_secs_f64());
        }
    };
    let never = AtomicBool::new(false);
    let work = Work { dir: &dir, keys: &plan.keys, all: &all, fingerprint: &fingerprint, jobs, stop: &never };
    let (mut times, refused, crashed) = make_all(&work, true, &told)?;
    times.sort_by(f64::total_cmp);
    let at = |q: f64| times.get((times.len() as f64 * q) as usize).copied().unwrap_or(0.0);
    println!(
        "{} made in {:.0} s ({refused} have no host pipeline, {crashed} ended their process); ms each: median {:.1}, p90 {:.1}, p99 {:.1}, most {:.0}, sum {:.0} s",
        times.len(),
        began.elapsed().as_secs_f64(),
        at(0.5),
        at(0.9),
        at(0.99),
        times.last().copied().unwrap_or(0.0),
        times.iter().sum::<f64>() / 1e3
    );
    Ok(())
}

fn default_jobs() -> usize {
    (std::thread::available_parallelism().map_or(4, |n| n.get()) * 2 / 3).max(1)
}

/// What there is to make under this start's switches.
struct Plan {
    fingerprint: String,
    keys: Vec<String>,
    to_make: Vec<usize>,
    made_before: usize,
    bad: usize,
}

impl Plan {
    fn of(dir: &Path, again: bool, used: bool) -> Plan {
        known::use_translations(dir.with_file_name("shaders"));
        let fingerprint = known::fingerprint();
        let keys = known::keys(dir);
        let listed = std::fs::read_to_string(dir.join("warm-done.txt")).unwrap_or_default();
        let done: HashSet<&str> =
            listed.lines().filter_map(|l| l.split_once(' ')).filter(|(of, _)| *of == fingerprint).map(|(_, k)| k).collect();
        let bad = std::fs::read_to_string(dir.join("warm-bad.txt")).unwrap_or_default();
        let bad: HashSet<&str> = bad.lines().filter_map(known::bad_line_key).collect();
        let early = std::fs::read_to_string(dir.join(known::early_list())).unwrap_or_default();
        let early: HashSet<&str> = early.lines().collect();
        let to_make = select(&keys, &done, &bad, &early, again, used);
        let (made_before, bad) = (done.len(), bad.len());
        Plan { fingerprint, to_make, made_before, bad, keys }
    }
}

/// Those earlier runs drew with first, the others in no order (by key).
fn select(
    keys: &[String],
    done: &HashSet<&str>,
    bad: &HashSet<&str>,
    early: &HashSet<&str>,
    again: bool,
    used: bool,
) -> Vec<usize> {
    let mut all: Vec<usize> = (0..keys.len())
        .filter(|&n| {
            let key = keys[n].as_str();
            (again || !done.contains(key)) && !bad.contains(key) && (!used || early.contains(key))
        })
        .collect();
    all.sort_by_key(|&n| (!early.contains(keys[n].as_str()), &keys[n]));
    all
}

struct Work<'a> {
    dir: &'a Path,
    keys: &'a [String],
    all: &'a [usize],
    fingerprint: &'a str,
    jobs: usize,
    stop: &'a AtomicBool,
}

/// Makes the pipelines until done or `stop`; what each took in milliseconds,
/// how many have no host pipeline, how many ended a process.
fn make_all(work: &Work, tell: bool, each: &(dyn Fn(usize) + Sync)) -> Result<(Vec<f64>, usize, usize)> {
    let &Work { dir, keys, all, fingerprint, jobs, stop } = work;
    let chunks: Vec<&[usize]> = all.chunks(AT_ONCE).collect();
    let next = AtomicUsize::new(0);
    let state = Mutex::new((Vec::<f64>::new(), 0usize, 0usize));
    let open = |name: &str| std::fs::OpenOptions::new().create(true).append(true).open(dir.join(name));
    let done_out = Mutex::new(open("warm-done.txt")?);
    // (What took long here is not added to `slow-pipelines.txt`, which the
    // runs read: a time taken among 16 processes at idle priority is not a
    // run's, and the driver's cache then has the pipeline anyway. Added, a
    // warm-up of 88,841 pipelines took the list from some 200 keys to 1,239,
    // 641 of them pipelines the runs draw with, and the ray-traced opening
    // lost the card at its start in 3 runs of 4; without them in 0 of 6
    // (RX 9070 XT, 29 November 2026).)
    let bad_out = Mutex::new(open("warm-bad.txt")?);
    std::thread::scope(|s| {
        for _ in 0..jobs.min(chunks.len()) {
            s.spawn(|| {
                while !stop.load(Ordering::Relaxed)
                    && let Some(&chunk) = chunks.get(next.fetch_add(1, Ordering::Relaxed))
                {
                    let mut rest = chunk;
                    while !rest.is_empty() && !stop.load(Ordering::Relaxed) {
                        let ended = child(rest, stop, |n, ms, there| {
                            let mut state = lock(&state);
                            state.0.push(ms);
                            state.1 += usize::from(!there);
                            let count = state.0.len();
                            drop(state);
                            let _ = writeln!(lock(&done_out), "{fingerprint} {}", keys[n]);
                            each(count);
                        });
                        let Some((at, why)) = ended else { break };
                        // The one it said it was at; a process that ended before
                        // saying so says nothing about any pipeline.
                        let Some((place, n)) = at.and_then(|n| Some((rest.iter().position(|&r| r == n)?, n))) else {
                            if tell {
                                println!("a pipeline process ended before its first pipeline: {why}");
                            }
                            break;
                        };
                        if tell {
                            println!("pipeline {n} {}: {why}", keys[n]);
                        }
                        // Only a crash or a hang goes to `warm-bad.txt`, which
                        // is left out for good: a worker that ended with an
                        // ordinary exit code (a full disk) did not crash the
                        // compiler. (TreXito's, from lobomfz/VIctory-xmem.)
                        if known::ends_compiler(&why) {
                            let _ = writeln!(lock(&bad_out), "{} {why}", keys[n]);
                        }
                        lock(&state).2 += 1;
                        rest = &rest[place + 1..];
                    }
                }
            });
        }
    });
    Ok(state.into_inner().unwrap_or_else(|e| e.into_inner()))
}

/// `warm --before-play`: what a cold start would otherwise make while playing,
/// made first, with its progress and Esc to skip. A process of its own, with
/// the start's switches, so that the game's process is as it was.
pub fn before_play(game: Option<PathBuf>) -> Result<()> {
    let dir = folder()?;
    let plan = Plan::of(&dir, false, true);
    if plan.keys.is_empty() {
        return translate_first(&dir, game);
    }
    let total = plan.to_make.len();
    if total < FEW {
        return Ok(());
    }
    println!("Preparing shaders before the game starts. Esc skips (the game then makes them as it needs them).");
    let (stop, over, count) = (AtomicBool::new(false), AtomicBool::new(false), AtomicUsize::new(0));
    let work = Work {
        dir: &dir,
        keys: &plan.keys,
        all: &plan.to_make,
        fingerprint: &plan.fingerprint,
        jobs: default_jobs(),
        stop: &stop,
    };
    let (made, _, _) = std::thread::scope(|s| {
        s.spawn(|| {
            screen(&over, &stop, || {
                let n = count.load(Ordering::Relaxed);
                (n as f64 / total as f64, format!("{n} / {total} pipelines"))
            });
        });
        let _over = Over(&over);
        make_all(&work, false, &|n| {
            count.fetch_max(n, Ordering::Relaxed);
        })
    })?;
    if stop.load(Ordering::Relaxed) {
        println!("\nSkipped; it goes on at the next start.");
    } else if made.len() < total {
        println!("\n{} of {total} could not be made; the game starts all the same.", total - made.len());
    } else {
        println!("\nDone.");
    }
    Ok(())
}

/// A first start has no pipelines written down: the title's shaders are
/// translated, unless that was done for this copy and these switches.
fn translate_first(dir: &Path, game: Option<PathBuf>) -> Result<()> {
    let Some(game) = game else { return Ok(()) };
    let marker = dir.with_file_name("shaders").join(crate::translate::DONE);
    let mark = crate::translate::done_mark(&game);
    let translated = || std::fs::read_to_string(&marker).is_ok_and(|m| m == mark);
    if translated() {
        return Ok(());
    }
    println!("First start: translating the title's shaders before the game starts. Esc skips.");
    let total = crate::translate::bytes_to_walk(&game).max(1);
    let (walked, stop, over) = (AtomicU64::new(0), AtomicBool::new(false), AtomicBool::new(false));
    std::thread::scope(|s| {
        s.spawn(|| {
            screen(&over, &stop, || {
                let read = walked.load(Ordering::Relaxed);
                (read as f64 / total as f64, format!("{} / {} MB read", read >> 20, total >> 20))
            });
        });
        let _over = Over(&over);
        crate::translate::precompile(vec![game], None, Some((&walked, &stop)))
    })?;
    println!(
        "{}",
        if stop.load(Ordering::Relaxed) {
            "\nSkipped."
        } else if translated() {
            "\nDone."
        } else {
            "\nSome files could not be read; the next start tries again."
        }
    );
    Ok(())
}

/// Ends [`screen`] when dropped: after the work, and if the work panics (the
/// scope would wait for the screen forever otherwise).
struct Over<'a>(&'a AtomicBool);

impl Drop for Over<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// The progress line until `over`; Esc sets `stop`.
fn screen(over: &AtomicBool, stop: &AtomicBool, now: impl Fn() -> (f64, String)) {
    let began = Instant::now();
    let rewrites = std::io::stdout().is_terminal();
    let mut printed = Instant::now();
    while !over.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(200));
        if escape() {
            stop.store(true, Ordering::Relaxed);
        }
        if rewrites || printed.elapsed() >= Duration::from_secs(10) {
            printed = Instant::now();
            let (share, what) = now();
            let line = progress(&what, share, began.elapsed().as_secs_f64());
            if rewrites {
                print!("\r{line}   ");
            } else {
                println!("{line}");
            }
            let _ = std::io::stdout().flush();
        }
    }
}

/// `1200 / 5000 pipelines, 24 %, about 3 min left`.
fn progress(what: &str, share: f64, seconds: f64) -> String {
    let share = share.clamp(0.0, 1.0);
    // (No estimate from the first seconds: the processes are still starting.)
    let left = if share <= 0.0 || seconds < 5.0 {
        String::new()
    } else {
        let left = seconds * (1.0 - share) / share;
        if left < 90.0 { format!(", about {left:.0} s left") } else { format!(", about {:.0} min left", left / 60.0) }
    };
    format!("{what}, {:.0} %{left}", share * 100.0)
}

/// Whether Esc was pressed in this window.
fn escape() -> bool {
    unsafe extern "C" {
        fn _kbhit() -> i32;
        fn _getch() -> i32;
    }
    let mut pressed = false;
    // SAFETY: the C runtime's console input; no arguments, no memory of ours.
    unsafe {
        while _kbhit() != 0 {
            pressed |= _getch() == 27;
        }
    }
    pressed
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Has a process make `these`; if it did not end well, the pipeline it was at
/// and how it ended.
fn child(
    these: &[usize],
    stop: &AtomicBool,
    mut each: impl FnMut(usize, f64, bool),
) -> Option<(Option<usize>, String)> {
    let list: Vec<String> = these.iter().map(usize::to_string).collect();
    let spawned = std::env::current_exe().and_then(|exe| {
        use std::os::windows::process::CommandExt;
        const IDLE_PRIORITY_CLASS: u32 = 0x40;
        Command::new(exe)
            .args(["warm", "--these", &list.join(",")])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(IDLE_PRIORITY_CLASS)
            .spawn()
    });
    let mut process = spawned.ok()?;
    let out = process.stdout.take()?;
    let process = Mutex::new(process);
    let (heard, over) = (Mutex::new(Instant::now()), AtomicBool::new(false));
    let hung = AtomicBool::new(false);
    let mut at = None;
    std::thread::scope(|s| {
        s.spawn(|| {
            while !over.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(500));
                if stop.load(Ordering::Relaxed) {
                    let _ = lock(&process).kill();
                    return;
                }
                if lock(&heard).elapsed() > LONGEST {
                    hung.store(true, Ordering::Relaxed);
                    let _ = lock(&process).kill();
                    return;
                }
            }
        });
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            *lock(&heard) = Instant::now();
            let mut words = line.split(' ');
            match words.next() {
                Some("at") => at = words.next().and_then(|n| n.parse().ok()),
                Some("made") => {
                    if let (Some(n), Some(ms), Some(there)) = (words.next(), words.next(), words.next())
                        && let (Ok(n), Ok(ms)) = (n.parse(), ms.parse())
                    {
                        at = None;
                        each(n, ms, there == "1");
                    }
                }
                _ => {}
            }
        }
        over.store(true, Ordering::Relaxed);
    });
    let status = lock(&process).wait();
    let well = status.as_ref().is_ok_and(|s| s.success());
    // Ended by us: nothing to hold against the pipeline it was at.
    if well || stop.load(Ordering::Relaxed) {
        return None;
    }
    let why = if hung.load(Ordering::Relaxed) {
        format!("hung for {} s", LONGEST.as_secs())
    } else {
        status.map_or_else(|e| e.to_string(), |s| format!("{s}"))
    };
    Some((at, why))
}

/// What such a process does.
fn make(dir: &Path, these: &str) -> Result<()> {
    let these: Vec<usize> = these.split(',').map(|n| n.parse().context("--these")).collect::<Result<_>>()?;
    let cfg = victory_core::Config::load()?;
    victory_hle::known_pipelines::use_translations(cfg.cache_subdir("shaders")?);
    let mut out = std::io::stdout();
    known::make(dir, &these, |n, came| {
        let told = match came {
            None => writeln!(out, "at {n}"),
            Some((ms, there)) => writeln!(out, "made {n} {ms:.2} {}", u8::from(there)),
        };
        if told.and_then(|()| out.flush()).is_err() {
            // Whoever asked is gone.
            std::process::exit(1);
        }
    });
    // Without what a run's end does (nothing to save, the host's threads).
    let _ = out.flush();
    std::process::exit(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_makes_what_was_drawn_with_and_not_made() {
        let keys: Vec<String> = ["d", "c", "b", "a"].map(str::to_owned).to_vec();
        let set = |k: &[&'static str]| k.iter().copied().collect::<HashSet<_>>();
        let (done, bad, early) = (set(&["a"]), set(&["b"]), set(&["a", "b", "c"]));
        assert_eq!(select(&keys, &done, &bad, &early, false, true), [1]);
        assert_eq!(select(&keys, &done, &bad, &early, false, false), [1, 0]);
    }

    #[test]
    fn the_progress_line_estimates_what_is_left() {
        assert_eq!(progress("1 / 4", 0.25, 1.0), "1 / 4, 25 %");
        assert_eq!(progress("1 / 4", 0.25, 20.0), "1 / 4, 25 %, about 60 s left");
        assert_eq!(progress("1 / 4", 0.25, 120.0), "1 / 4, 25 %, about 6 min left");
    }
}
