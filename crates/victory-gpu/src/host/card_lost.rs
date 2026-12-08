//! The host device lost during play: a short report in the file `VICTORY_CARD_REPORT` names, which the launcher
//! script finds after the run, tells the player about and starts the game again (`scripts/card-lost.ps1`).
//! Without the switch nothing here does anything; while the device lives nothing here runs.
//!
//! The report holds no game data and no folders: values only for the switches named in [`SHOWN`], every other
//! switch by name, and the trail with its addresses and hashes masked.
//!
//! shortcut: a loss that reaches neither `fail` nor `log_removal_context` writes no report (each of the three
//! real losses read came through `fail`).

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

/// Writes the report, once, if the host device is gone. Called by whoever finds it gone, before anything that
/// may stall; takes no lock of the layer's, and a second thread that fails meanwhile waits for it.
pub(super) fn report() {
    let Some(path) = std::env::var_os("VICTORY_CARD_REPORT") else {
        return;
    };
    let Some(host) = super::host() else {
        return;
    };
    // SAFETY: a plain query.
    let Err(removed) = (unsafe { host.device.GetDeviceRemovedReason() }) else {
        return;
    };
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: a plain query that fills a SYSTEMTIME.
        let t = unsafe {
            let mut t = std::mem::zeroed();
            windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
            t
        };
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let mode = if crate::hwrt::active() {
            "hw-rt"
        } else if std::env::var_os("VICTORY_BVH_BUILDER").is_some_and(|v| v == "1") {
            "game-rt"
        } else {
            "off"
        };
        let vars = std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)));
        let head = format!(
            "Build Z3R0: the graphics card was lost\r\nat={at}\r\ntime={:04}-{:02}-{:02} {:02}:{:02}:{:02}\r\n\
             code=0x{:08X} {}\r\nmode={mode}\r\nswitches={}\r\nsubmitting={}\r\n",
            t.wYear,
            t.wMonth,
            t.wDay,
            t.wHour,
            t.wMinute,
            t.wSecond,
            removed.code().0,
            removed.message().trim(),
            switches(vars),
            super::submitting_phase(),
        );
        std::thread::spawn(|| {
            std::thread::sleep(END_AFTER);
            // SAFETY: ends our own process, its device already gone.
            unsafe {
                use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
                TerminateProcess(GetCurrentProcess(), 0x887A_0005);
            }
        });
        // On disk before anything else is asked: the script needs no more than this. A new file only: nothing
        // already there is written over.
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .and_then(|mut file| file.write_all(head.as_bytes()).map(|()| file));
        let mut file = match written {
            Ok(file) => file,
            Err(e) => {
                tracing::error!(error = %e, "the card-loss report could not be written");
                return;
            }
        };
        if let Some([own, shared]) = host.video_memory_groups() {
            let _ = write!(
                file,
                "card memory: budget {} MB, in use {} MB; PC memory shared with the card: budget {} MB, in use {} MB\r\n",
                own[0] >> 20,
                own[1] >> 20,
                shared[0] >> 20,
                shared[1] >> 20
            );
        }
        if let Ok(trail) = super::TRAIL.try_lock() {
            let now = super::now_us();
            let _ = write!(file, "last things done, newest last:\r\n");
            for (at, thread, what) in trail.iter().skip(trail.len().saturating_sub(TRAIL_SHOWN)) {
                let before = now.saturating_sub(*at) as f64 / 1000.0;
                let _ = write!(file, "  {before:.1} ms before, thread {thread}: {}\r\n", masked(what));
            }
        }
    });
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

/// Test switch, never set in play: `VICTORY_TEST_CARD_LOSS=<seconds>` removes the host device that long after
/// the title's device is made, as a real loss would take it.
pub(super) fn test_loss() {
    static ONCE: Once = Once::new();
    let Some(seconds) = std::env::var("VICTORY_TEST_CARD_LOSS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
    else {
        return;
    };
    ONCE.call_once(|| {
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
}
