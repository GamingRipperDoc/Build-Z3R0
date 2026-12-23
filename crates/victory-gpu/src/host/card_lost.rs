//! The host device lost during play, or another host failure that ends the run (`fail`): a short report in the
//! file `VICTORY_CARD_REPORT` names, which the launcher script finds after the run, tells the player about and
//! starts the game again (`scripts/card-lost.ps1`). Without the switch nothing here does anything; while the
//! layer runs well nothing here runs.
//!
//! The report holds no game data and no folders: values only for the switches named in [`SHOWN`], every other
//! switch by name, and the failure's text and the trail with their addresses and hashes masked.
//!
//! shortcut: a loss or failure that reaches neither `fail` nor `log_removal_context` writes no report (each of
//! the three real losses read, and the failure of 2026-12-08, came through `fail`); a title crash or a panic
//! that never reaches `fail` neither.

use std::io::Write as _;
use std::sync::Once;
use std::time::Duration;

use windows::Win32::Graphics::Direct3D12::ID3D12Device5;
use windows::core::Interface;

/// Switches whose values are scalars: the launcher's, the F1 menu's and hardware ray tracing's.
#[rustfmt::skip]
const SHOWN: &[&str] = &[
    "ALLOCATOR_TRIM", "AMBIENT", "AMBIENT_AIR", "AMBIENT_SPECULAR", "BUDGET_PACK", "BVH_BUILDER", "CARD_AWAKE",
    "CARD_BUFFERS_MIN_KB", "CARD_REHASH_RUNS", "CARD_STEPS", "CARD_WINDOWS_MB", "DLSS", "DLSS_MODE", "DLSS_PRESET",
    "DYNAMIC_WAIT", "EARLY_DEPTH", "FRAMEGEN", "FRAMEGEN_X", "FRAME_INTERVAL_US", "FSR", "FSR_FRAMEGEN", "FSR_MODE",
    "FULLSCREEN", "HEAP_SYNC_AT_SUBMIT", "HEAP_SYNC_FIRST", "HW_RT", "HW_RT_BUDGET_MB", "HW_RT_EVICT",
    "HW_RT_IDLE_S", "HW_RT_REFIT", "IME_ENGLISH", "INDIRECT_BATCH", "MOUSE_CAPTURE",
    "INDIRECT_WINDOW", "JOIN_COPIES", "JOIN_PARTS", "LEVELS_ON_DEMAND", "MAP_THREADS", "MENU_CONSOLE", "MENU_DLSS",
    "MENU_FPS", "MENU_FRAMEGEN", "MENU_FSR", "MENU_RES", "MENU_RT", "NATIVE_1440P", "PANEL", "PIPELINE_BOOK",
    "POOL_FULLEST", "POOL_SMALL", "PORT_CONSTANTS", "PRELUDE_UPLOADS", "QUEUE_HOST_TEXTURES", "RELAY", "RELAY_COPY",
    "RELOCATE", "RENDER_1080P", "RIPE_BLOCKS", "SHOW_AFTER", "SHOW_NEW_LATER", "SLOT_EVICT", "SOFT_VIEWS",
    "SPANS_QUICK", "SYNC_FINE", "SYNC_IN_PLACE", "TABLED_REREAD", "TEXTURE_CATCHUP", "TEXTURE_NO_WAIT",
    "TEXTURE_POOL", "TEXTURE_ROOM_PERCENT", "TEXTURE_STAGE_MS", "THIN", "UPLOAD_AHEAD", "VRAM_BUDGET_MB",
    "WATER_LIGHT", "WC_NO_BACK", "WC_NO_BACK_MIN_KB", "WIDE_BACK", "WINDOWS_LATE",
];

/// The trail's entries the report ends with.
const TRAIL_SHOWN: usize = 24;

/// Seconds after the report from which the process is ended whatever the diagnostics that follow do (the script
/// waits for it to end).
const END_AFTER: Duration = Duration::from_secs(20);

/// The longest `what=` line of a failure's report, in characters.
const WHAT_SHOWN: usize = 300;

/// What ended the run.
enum Cause<'a> {
    /// The host device is gone, for this reason.
    Lost(windows::core::Error),
    /// Another host failure, in `fail`'s words, not rendered yet (an error's words may ask the COM error
    /// provider: only once the deadline runs).
    Failure(std::fmt::Arguments<'a>),
}

/// Writes the report, once, for a host device that is gone. Called only by who has just found it gone, before
/// anything that may stall; takes no lock of the layer's, and a second thread that fails meanwhile waits for it.
pub(crate) fn report() {
    // (Asked again also without a deadline: it has only just answered.)
    write_once(|_| removed().map_or(Cause::Failure(format_args!("the host device was removed")), Cause::Lost));
}

/// Why the host device is gone, if it is. Never makes the host: a failure before it was made is no card loss.
fn removed() -> Option<windows::core::Error> {
    // SAFETY: a plain query.
    super::host_made().and_then(|host| unsafe { host.device.GetDeviceRemovedReason() }.err())
}

/// Writes the report, once, for a host failure that ends the run (`fail`, with its words): a card loss if the
/// host device is gone (`what` is then never rendered), else a failure of its own. As [`report`]: no lock, and
/// the others wait.
pub(super) fn report_failure(what: std::fmt::Arguments) {
    if std::env::var_os("VICTORY_CARD_REPORT").is_none() {
        return;
    }
    // (The driver may stall on the question, so it is asked only once the deadline runs.)
    write_once(|deadline| deadline.then(removed).flatten().map_or(Cause::Failure(what), Cause::Lost));
}

/// The report, by whichever thread comes first; the others wait for it. `cause` is asked for once the first lines
/// are on disk, and told whether the deadline runs.
fn write_once<'a>(cause: impl FnOnce(bool) -> Cause<'a>) {
    let Some(path) = std::env::var_os("VICTORY_CARD_REPORT") else {
        return;
    };
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // The deadline first, so that nothing waits here forever (a stalled disk). Without a thread to spare, as
        // when the PC's memory ran out, the process ends as soon as the report is written, or not.
        let deadline = std::thread::Builder::new()
            .spawn(|| {
                std::thread::sleep(END_AFTER);
                end_process();
            })
            .is_ok();
        // SAFETY: a plain query that fills a SYSTEMTIME.
        let t = unsafe {
            let mut t = std::mem::zeroed();
            windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
            t
        };
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let time = format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
        );
        let mode = if crate::hwrt::active() {
            "hw-rt"
        } else if std::env::var_os("VICTORY_BVH_BUILDER").is_some_and(|v| v == "1") {
            "game-rt"
        } else {
            "off"
        };
        // The time and the mode are on disk before the switches are gathered (memory may have run out) and before
        // anything else is asked: with them alone the script starts the game again. A new file only: nothing already
        // there is written over.
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .and_then(|mut file| {
                file.write_all(head(at, &time, mode).as_bytes())?;
                let vars = std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)));
                file.write_all(settings(&switches(vars), super::submitting_phase()).as_bytes())?;
                file.write_all(ended(cause(deadline), deadline).as_bytes()).map(|()| file)
            });
        if !deadline {
            end_process();
        }
        let mut file = match written {
            Ok(file) => file,
            Err(e) => {
                tracing::error!(error = %e, "the card-loss report could not be written");
                return;
            }
        };
        if let Some([own, shared]) = super::host_made().and_then(|host| host.video_memory_groups()) {
            let _ = write!(
                file,
                "card memory: budget {} MB, in use {} MB; PC memory shared with the card: budget {} MB, in use {} MB\r\n",
                own[0] >> 20,
                own[1] >> 20,
                shared[0] >> 20,
                shared[1] >> 20
            );
        }
        {
            use windows_sys::Win32::System::ProcessStatus::{K32GetPerformanceInfo, PERFORMANCE_INFORMATION};
            let mut info = PERFORMANCE_INFORMATION {
                cb: size_of::<PERFORMANCE_INFORMATION>() as u32,
                ..Default::default()
            };
            // SAFETY: the buffer and size describe a writable PERFORMANCE_INFORMATION.
            if unsafe { K32GetPerformanceInfo(&mut info, info.cb) } != 0 {
                let mb = |pages: usize| (pages * info.PageSize) >> 20;
                let _ = write!(
                    file,
                    "PC memory: commit {} MB of {} MB; RAM {} MB free of {} MB\r\n",
                    mb(info.CommitTotal),
                    mb(info.CommitLimit),
                    mb(info.PhysicalAvailable),
                    mb(info.PhysicalTotal)
                );
            }
        }
        // (Its own copy: nobody waits for the trail's lock while the disk writes.)
        let trail = super::TRAIL
            .try_lock()
            .map(|t| t.iter().skip(t.len().saturating_sub(TRAIL_SHOWN)).cloned().collect::<Vec<_>>());
        if let Ok(trail) = trail {
            let now = super::now_us();
            let _ = write!(file, "last things done, newest last:\r\n");
            for (at, thread, what) in &trail {
                let before = now.saturating_sub(*at) as f64 / 1000.0;
                let _ = write!(file, "  {before:.1} ms before, thread {thread}: {}\r\n", masked(what));
            }
        }
    });
}

/// The report's first lines: when (`at`: UTC seconds, `time`: local) and the ray tracing it ran with.
fn head(at: u64, time: &str, mode: &str) -> String {
    format!("Build Z3R0: the game had to close\r\nat={at}\r\ntime={time}\r\nmode={mode}\r\n")
}

/// The next lines: the switches and the submitting thread's phase.
fn settings(switches: &str, submitting: &str) -> String {
    format!("switches={switches}\r\nsubmitting={submitting}\r\n")
}

/// The lines after them: what ended the run. `words`: whether an error's words may be asked for (they may ask the
/// COM error provider: only once the deadline runs); without them a card loss has its code alone, a failure no code
/// and no words.
fn ended(cause: Cause, words: bool) -> String {
    match cause {
        Cause::Lost(removed) => format!(
            "kind=lost\r\ncode=0x{:08X}{}\r\n",
            removed.code().0,
            if words { format!(" {}", removed.message().trim()) } else { String::new() },
        ),
        Cause::Failure(what) => {
            let what = if words { what.to_string() } else { String::new() };
            let code = failure_code(&what).map_or_else(|| "none".to_owned(), |c| format!("0x{c:08X}"));
            let what: String = masked(own_words(&what)).chars().take(WHAT_SHOWN).collect();
            format!("kind=failure\r\ncode={code}\r\nwhat={what}\r\n")
        }
    }
}

/// The layer's own words in `fail`'s text: those before the first `(` or `:`, after which it writes any error
/// (whose description may be the thread's COM error's, not ours to keep).
///
/// shortcut: a `fail` text that wrote an error before any `(` or `:` would have it kept.
fn own_words(what: &str) -> &str {
    what.split(['(', ':']).next().unwrap_or_default().trim()
}

/// The failure's code in `fail`'s text: the last `(0x` and 8 upper-case hex digits with the top bit set, then
/// `)` or `,`; none if there is no such. `)`: how an error ends when written (`windows::core::Error`: its
/// description, then its code); `,`: an error without a description first in a site's own brackets
/// (`({e}, VICTORY_RELAY=1)`).
fn failure_code(what: &str) -> Option<u32> {
    what.match_indices("(0x")
        .filter_map(|(at, _)| {
            let digits = what.get(at + 3..at + 11)?;
            let upper = digits.bytes().all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b));
            let code = u32::from_str_radix(digits, 16).ok()?;
            let ends = what[at + 11..].starts_with([')', ',']);
            (upper && ends && code & 0x8000_0000 != 0).then_some(code)
        })
        .last()
}

/// Ends this process at once, as the runtime ends it on a host failure.
fn end_process() {
    // SAFETY: ends our own process, which has failed.
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        TerminateProcess(GetCurrentProcess(), 0x887A_0005);
    }
}

/// The `VICTORY_` switches of `vars` on one line: `NAME=value` for those in [`SHOWN`] whose value is a short
/// number or word (so no file name: a dot only in a number), the name alone for every other. A variable whose
/// name is not a switch's (a space, a line break) is left out.
fn switches(vars: impl Iterator<Item = (String, String)>) -> String {
    let mut all: Vec<String> = vars
        .filter_map(|(name, value)| {
            let short = name.strip_prefix("VICTORY_")?;
            if !short
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return None;
            }
            let word = value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-');
            let number = value
                .bytes()
                .all(|b| b.is_ascii_digit() || b == b'-' || b == b'.')
                && value.parse::<f64>().is_ok();
            let plain = !value.is_empty() && value.len() <= 24 && (word || number);
            Some(if SHOWN.contains(&short) && plain {
                format!("{name}={}", masked(&value))
            } else {
                name
            })
        })
        .collect();
    all.sort();
    all.join(" ")
}

/// `text` on one line, with `0x...` words and words of 8 or more hex digits (title addresses, shader hashes)
/// replaced by `#`.
fn masked(text: &str) -> String {
    let text = text.replace(['\r', '\n'], " ");
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while !rest.is_empty() {
        let end = rest
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(rest.len());
        let (word, tail) = rest.split_at(end);
        if word.starts_with("0x")
            || (word.len() >= 8 && word.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            out.push('#');
        } else {
            out.push_str(word);
        }
        let mut chars = tail.chars();
        out.extend(chars.next());
        rest = chars.as_str();
    }
    out
}

/// Test switches, never set in play: `VICTORY_TEST_CARD_LOSS=<seconds>` removes the host device that long after
/// the title's device is made, as a real loss would take it; `VICTORY_TEST_HOST_FAILURE=<seconds>` ends the run
/// that long after through `fail`, with the PC's memory said to have run out and the device kept, as on
/// 2026-12-08.
pub(super) fn test_loss() {
    static ONCE: Once = Once::new();
    let seconds = |name| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok());
    let loss = seconds("VICTORY_TEST_CARD_LOSS");
    let failure = seconds("VICTORY_TEST_HOST_FAILURE");
    if loss.is_none() && failure.is_none() {
        return;
    }
    ONCE.call_once(|| {
        if let Some(seconds) = loss {
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(seconds));
                if let Some(host) = super::host()
                    && let Ok(device) = host.device.cast::<ID3D12Device5>()
                {
                    tracing::warn!("VICTORY_TEST_CARD_LOSS: removing the host device now");
                    // SAFETY: a call on our own device; everything after it fails as after a real loss.
                    unsafe { device.RemoveDevice() };
                }
            });
        }
        if let Some(seconds) = failure {
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(seconds));
                tracing::warn!("VICTORY_TEST_HOST_FAILURE: failing now");
                super::fail(format_args!(
                    "a host command list did not close ({}): a test failure (VICTORY_TEST_HOST_FAILURE)",
                    windows::core::Error::from(windows::Win32::Foundation::E_OUTOFMEMORY)
                ));
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_lost_report_names_switches_without_paths() {
        let vars = [
            ("VICTORY_THIN", "1"),
            ("VICTORY_DYNAMIC_WAIT", "alt"),
            ("VICTORY_AMBIENT", "C:\\somewhere"),
            ("VICTORY_RELAY", "2\nmode=off"),
            ("VICTORY_FRAME_TIMES", "quality"),
            ("VICTORY_RECORD", "quality"),
            ("VICTORY_FAULT_BOOK", "123"),
            ("VICTORY_SHADER_SAVE", "save"),
            ("VICTORY_XMA_DUMP", "dump"),
            ("VICTORY_CONFIG", "personal"),
            ("VICTORY_LEAVE_OUT", "02384a60fda6f2d0,731a39171b568298"),
            ("VICTORY_AMBIENT_AIR", "private.txt"),
            ("VICTORY_AMBIENT_SPECULAR", "1.5"),
            ("VICTORY_A\nmode=off", "1"),
            ("VICTORY_ALLOCATOR_TRIM", "0x20012000"),
            ("PATH", "C:\\bin"),
        ];
        let line = switches(vars.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        assert_eq!(
            line,
            "VICTORY_ALLOCATOR_TRIM=# VICTORY_AMBIENT VICTORY_AMBIENT_AIR VICTORY_AMBIENT_SPECULAR=1.5 VICTORY_CONFIG VICTORY_DYNAMIC_WAIT=alt VICTORY_FAULT_BOOK VICTORY_FRAME_TIMES \
             VICTORY_LEAVE_OUT VICTORY_RECORD VICTORY_RELAY VICTORY_SHADER_SAVE VICTORY_THIN=1 VICTORY_XMA_DUMP"
        );
    }

    #[test]
    fn card_lost_report_masks_addresses_and_hashes() {
        assert_eq!(
            masked("sweep: 3 host copies let go (512 KiB); the first: title texture 0x20012000"),
            "sweep: 3 host copies let go (512 KiB); the first: title texture #"
        );
        assert_eq!(
            // A pipeline's label is its shaders, as `Shader`'s `Debug` writes them.
            masked(
                "pipeline library: loaded [vertex 02384a60fda6f2d0, pixel 1234567812345678] in 0.4 ms"
            ),
            "pipeline library: loaded [vertex #, pixel #] in 0.4 ms"
        );
        assert_eq!(
            masked("saved 1024 bytes,\nrenamed"),
            "saved 1024 bytes, renamed"
        );
    }

    /// The failure of 2026-12-08 09:02, as `fail` wrote it.
    const SEEN: &str = "a host command list did not close (Not enough memory resources are available to complete this \
                        operation. (0x8007000E)): a command recorded into it was invalid; a diagnostics build with \
                        VICTORY_D3D12_DEBUG=1 names the command";

    fn failure_head(what: std::fmt::Arguments) -> String {
        let phase = "preparing a submission (nothing of ours was running on the card)";
        head(1796738569, "2026-12-08 09:02:49", "hw-rt")
            + &settings("VICTORY_HW_RT=1 VICTORY_THIN=1", phase)
            + &ended(Cause::Failure(what), true)
    }

    #[test]
    fn card_lost_failure_code_is_the_errors() {
        assert_eq!(failure_code(SEEN), Some(0x8007_000E));
        assert_eq!(failure_code("the thread that prepares and sends submissions panicked"), None);
        assert_eq!(failure_code("a texture (0xdc2f9e100) and (0x8000f000) and (0x00000001)"), None);
        assert_eq!(failure_code("a submission sent ahead could not be followed by a signal (0x887A0001)"), Some(0x887A_0001));
        // An address in an error's description comes before its code.
        assert_eq!(failure_code("did not close (at (0x8000F000) failed (0x887A0007))"), Some(0x887A_0007));
        // host.rs's fetch after a relay, with an error that has no description.
        let e = windows::core::Error::from(windows::core::HRESULT(0x8BAD_0001_u32 as i32));
        let text = format!("what shaders wrote to the card's memory could not be fetched ({e}, VICTORY_RELAY=1)");
        assert_eq!(text, "what shaders wrote to the card's memory could not be fetched (0x8BAD0001, VICTORY_RELAY=1)");
        assert_eq!(failure_code(&text), Some(0x8BAD_0001));
    }

    #[test]
    fn card_lost_failure_report_head() {
        // The launcher's test (scripts/test-card-lost.ps1) reads this same text.
        assert_eq!(
            failure_head(format_args!("{SEEN}")),
            "Build Z3R0: the game had to close\r\nat=1796738569\r\ntime=2026-12-08 09:02:49\r\n\
             mode=hw-rt\r\nswitches=VICTORY_HW_RT=1 VICTORY_THIN=1\r\n\
             submitting=preparing a submission (nothing of ours was running on the card)\r\n\
             kind=failure\r\ncode=0x8007000E\r\nwhat=a host command list did not close\r\n"
        );
    }

    #[test]
    fn card_lost_report_end_both_forms() {
        let removed = || windows::core::Error::from(windows::Win32::Graphics::Dxgi::DXGI_ERROR_DEVICE_REMOVED);
        let words = format!("kind=lost\r\ncode=0x887A0005 {}\r\n", removed().message().trim());
        assert_eq!(ended(Cause::Lost(removed()), true), words);
        assert_eq!(ended(Cause::Lost(removed()), false), "kind=lost\r\ncode=0x887A0005\r\n");
    }

    #[test]
    fn card_lost_failure_report_keeps_only_the_layers_words() {
        let head = failure_head(format_args!(
            "a host command list did not close (Access to C:\\Games\\Title\\data at 0x8000F000 failed (0x887A0007)): \
             a command recorded into it was invalid"
        ));
        assert_eq!(
            head,
            "Build Z3R0: the game had to close\r\nat=1796738569\r\ntime=2026-12-08 09:02:49\r\n\
             mode=hw-rt\r\nswitches=VICTORY_HW_RT=1 VICTORY_THIN=1\r\n\
             submitting=preparing a submission (nothing of ours was running on the card)\r\n\
             kind=failure\r\ncode=0x887A0007\r\nwhat=a host command list did not close\r\n"
        );
        assert!(!head.contains('\\') && !head.contains("Games") && !head.contains("8000F000"));
        // A long text without an error: cut on a character's boundary.
        let long = format!("{}\u{e9}{}", "x".repeat(299), "y".repeat(700));
        let head = failure_head(format_args!("{long}"));
        let what = head.lines().find_map(|l| l.strip_prefix("what=")).unwrap();
        assert_eq!(what.chars().count(), WHAT_SHOWN);
        assert!(what.ends_with('\u{e9}'));
    }

    /// Says nothing: fails the test if asked to.
    struct Boom;
    impl std::fmt::Display for Boom {
        fn fmt(&self, _: &mut std::fmt::Formatter) -> std::fmt::Result {
            panic!("rendered")
        }
    }

    #[test]
    fn card_lost_failure_without_a_deadline_is_not_rendered() {
        assert_eq!(ended(Cause::Failure(format_args!("{Boom}")), false), "kind=failure\r\ncode=none\r\nwhat=\r\n");
    }

    #[test]
    #[should_panic(expected = "rendered")]
    fn card_lost_failure_with_a_deadline_is_rendered() {
        ended(Cause::Failure(format_args!("{Boom}")), true);
    }
}
