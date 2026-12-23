//! The pure part: what to write for a PC (`decide`), the quality presets (`presets`) and how lines sit in the
//! settings file. Rules and their evidence: docs/optimize.md.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::play;

const RT: &str = "VICTORY_MENU_RT";
const CONSOLE: &str = "VICTORY_MENU_CONSOLE";
const DLSS: &str = "VICTORY_MENU_DLSS";
const FSR: &str = "VICTORY_MENU_FSR";
const NVIDIA: u32 = 0x10de;
/// First line of the presets file.
pub const PRESETS_HEAD: &str = "# victory optimize presets";
/// The saved settings that stand in a rule's way; the report names the ones a file holds.
pub const LOOKED_AT: [&str; 8] = [
    RT,
    "VICTORY_BVH_BUILDER",
    "VICTORY_HW_RT",
    CONSOLE,
    "VICTORY_MENU_RES",
    "VICTORY_MENU_S_RES",
    "VICTORY_NATIVE_1440P",
    "VICTORY_RENDER_1080P",
];
/// All this tool ever writes: a record naming anything else is not believed.
const OURS: [(&str, &str); 2] = [(RT, "off"), (CONSOLE, "series-s")];

#[derive(Clone, Default)]
pub struct Facts {
    pub card: Option<Card>,
    pub ram_mib: Option<u64>,
    pub processors: Option<usize>,
    pub windows_build: Option<u32>,
    /// Width, height and refresh rate of the primary screen.
    pub monitor: Option<(u32, u32, u32)>,
    /// Whether `D3D12\D3D12Core.dll` is beside this `victory.exe`.
    pub agility: Option<bool>,
    /// Whether NVIDIA's and AMD's upscaler files are where a start looks; `None`: not looked.
    pub dlss_files: Option<bool>,
    pub fsr_files: Option<bool>,
    /// `victory play`'s folder, when the settings file is its own (what fetches the files differs).
    pub play_home: Option<PathBuf>,
    /// Another `victory.exe` while the probe ran (the report goes by it), and when asked again after it.
    pub game_running: bool,
    pub running_after_probe: bool,
}

#[derive(Clone, Default)]
pub struct Card {
    pub name: String,
    pub vendor: u32,
    pub own_mib: u64,
    pub budget_mib: Option<u64>,
    pub driver: Option<String>,
    /// `D3D12_RAYTRACING_TIER` (11 is 1.1, 0 none).
    pub rt_tier: Option<i32>,
}

pub struct Choice {
    pub key: &'static str,
    pub value: &'static str,
    pub basis: &'static str,
    pub why: &'static str,
}

fn tested_card(f: &Facts) -> bool {
    f.card.as_ref().is_some_and(|c| c.name.contains("RX 9070 XT"))
}

/// Little card memory, or little PC memory.
fn small(f: &Facts) -> bool {
    f.card.as_ref().is_some_and(|c| c.own_mib < 11 * 1024) || f.ram_mib.is_some_and(|r| r < 22 * 1024)
}

fn hardware_rt(held: &BTreeMap<String, String>) -> bool {
    held.get("VICTORY_HW_RT").is_some_and(|v| v == "1")
}

/// A switch with which Series S stops the start (run.rs: "1440p output needs the Series X profile").
fn series_x_only(held: &BTreeMap<String, String>) -> bool {
    ["VICTORY_NATIVE_1440P", "VICTORY_RENDER_1080P"].iter().any(|k| held.get(*k).is_some_and(|v| v == "1"))
}

/// The menu item of the upscaler a card gets: DLSS on an RTX card, FSR on any other; none when no card is known.
fn upscaler(f: &Facts) -> Option<&'static str> {
    f.card.as_ref().map(|c| if c.vendor == NVIDIA && c.name.contains("RTX") { DLSS } else { FSR })
}

/// The quality presets, for the F1 menu to offer: only its own items and values. All guesses.
pub fn presets(f: &Facts, held: &BTreeMap<String, String>) -> String {
    let small = small(f);
    let roomy = f.card.as_ref().is_some_and(|c| c.own_mib >= 14 * 1024) && f.ram_mib.is_some_and(|r| r >= 30 * 1024);
    let suggested = if small { "performance" } else if roomy { "quality" } else { "balanced" };
    let mut out = format!("{PRESETS_HEAD}\r\nsuggested={suggested}\r\n");
    for (name, mode) in [("quality", "off"), ("balanced", "quality"), ("performance", "performance")] {
        let series_s = name == "performance" && small && !series_x_only(held);
        let mut put = |key: &str, value: &str| out.push_str(&format!("{name}.{key}={value}\r\n"));
        put(CONSOLE, if series_s { "series-s" } else { "series-x" });
        if !hardware_rt(held) {
            put(RT, "off");
        }
        if series_s {
            put("VICTORY_MENU_S_RES", "720");
        } else {
            put("VICTORY_MENU_RES", "1440");
        }
        // Both always: FSR goes over DLSS, so the one not wanted must be off.
        for key in [DLSS, FSR] {
            put(key, if !series_s && upscaler(f) == Some(key) { mode } else { "off" });
        }
    }
    out
}

/// What to write, given what the player's file already holds (`held`): a key held is never written.
/// An unknown fact never triggers a rule.
pub fn decide(f: &Facts, held: &BTreeMap<String, String>) -> Vec<Choice> {
    let mut out = Vec::new();
    let free = |k: &str| !held.contains_key(k);
    // Never over hardware ray tracing the player turned on.
    if free(RT) && free("VICTORY_BVH_BUILDER") && !hardware_rt(held) {
        out.push(Choice {
            key: RT,
            value: "off",
            basis: if tested_card(f) { "measured on this card" } else { "guess: measured on an RX 9070 XT only" },
            why: "The title's own ray tracing measured 35-42 % slower and drew black and garbled surfaces. \
                  Without it, indoor light is only an estimate.",
        });
    }
    // Not over a picture the player chose.
    let pictured = !free("VICTORY_MENU_RES") || !free("VICTORY_MENU_S_RES") || series_x_only(held);
    if small(f) && free(CONSOLE) && !pictured {
        out.push(Choice {
            key: CONSOLE,
            value: "series-s",
            basis: "guess: never measured",
            why: "Little card or PC memory: Series S needs less, with a softer picture (1280x720 inside unless an \
                  upscaler sets the scene's size).",
        });
    }
    out
}

pub const LEFT_ALONE: &[&str] = &[
    "Residency priorities, texture relocation: verified gains, already on by the layer's own defaults.",
    "Unified memory: measured faster on one PC, not verified. Switch it in the F1 menu (CONSTANTS HEAP IN PLACE).",
    "Hardware ray tracing: experimental; the card hung in two play sessions.",
    "Frame-rate cap, thread counts, texture room: tried, no gain.",
    "Upscaling and frame generation: your taste; the launcher and F1 menu have them.",
];

pub fn warnings(f: &Facts) -> Vec<String> {
    let mut out = Vec::new();
    match &f.card {
        None => out.push("No graphics card with Direct3D 12 was found.".to_owned()),
        Some(c) => {
            if c.own_mib < 6 * 1024 {
                out.push("Under 6 GiB of card memory: the game is not expected to run (a guess).".to_owned());
            }
            if c.rt_tier.is_some_and(|t| t < 11) {
                out.push("No ray tracing tier 1.1: hardware ray tracing would not start.".to_owned());
            }
        }
    }
    if f.ram_mib.is_some_and(|r| r < 30 * 1024) {
        out.push("Under 32 GB of memory: the README asks for 32 GB, and the game may run out.".to_owned());
    }
    if f.windows_build.is_some_and(|b| b < 22000) {
        match f.agility {
            Some(false) => out.push("Windows 10 without D3D12\\D3D12Core.dll beside victory.exe: run `cargo xtask agility`.".to_owned()),
            None => out.push("Windows 10 needs Microsoft's Direct3D runtime beside victory.exe.".to_owned()),
            Some(true) => {}
        }
    }
    if !tested_card(f) {
        out.push("Measurements come from one card only (Radeon RX 9070 XT). Yours is another.".to_owned());
    }
    if f.monitor.is_some_and(|(_, height, _)| height < 1440) {
        out.push(
            "Screen under 1440 lines: F1's SERIES X PICTURE has 1080P TO 1440P (with DLSS or FSR the scene's size is \
             theirs, the output still 1440p)."
                .to_owned(),
        );
    }
    let missing = match upscaler(f) {
        Some(DLSS) if f.dlss_files == Some(false) => Some(if f.play_home.is_some() {
            "NVIDIA's DLSS files (`victory get-dlss`)".to_owned()
        } else {
            "NVIDIA's DLSS files (Get-NVIDIA-DLSS.cmd in the repository folder)".to_owned()
        }),
        // The folder spelled out: Command Prompt and PowerShell each leave the other's variables as they are, and a
        // `.cmd` named `.\` runs alike in both. A command only for a folder neither shell changes ($ ` % & ! do).
        Some(FSR) if f.fsr_files == Some(false) => Some(match f.play_home.as_ref().map(|h| h.join("amd-sdk").display().to_string()) {
            Some(to) if to.chars().all(|c| c.is_ascii_alphanumeric() || r" \:._-".contains(c)) => {
                format!(r#"AMD's FSR files (`.\Get-AMD-FSR.cmd -To "{to}"` in the repository folder)"#)
            }
            Some(to) => {
                format!("AMD's FSR files (Get-AMD-FSR.cmd in the repository folder, with -To and this folder, quoted for your shell: {to})")
            }
            None => "AMD's FSR files (Get-AMD-FSR.cmd in the repository folder)".to_owned(),
        }),
        _ => None,
    };
    if let Some(files) = missing {
        out.push(format!("{files} were not found: until then a preset with an upscaler looks like quality."));
    }
    if f.game_running {
        out.push(
            "The game is running: the video memory budget read here is lower than usual, and ray tracing was not asked."
                .to_owned(),
        );
    }
    out
}

/// `NAME=value` of a line after the file's byte-order mark, as `victory play` reads it: one that begins with a mark
/// inside the file is none (`parse_menu` lets a mark through only at the file's start).
fn key_value(line: &str) -> Option<(String, String)> {
    if line.starts_with('\u{feff}') { None } else { play::parse_menu(line).pop() }
}

/// What the player's file holds, whatever the case of a key: `play-foxhound.ps1` reads them that way.
pub fn held(text: &str) -> BTreeMap<String, String> {
    let upper = |l: &str| match l.split_once('=') {
        Some((k, v)) => format!("{}={v}", k.to_ascii_uppercase()),
        None => String::new(),
    };
    // (PowerShell also ends a line at a lone CR; more lines only hold more.)
    let mut out = pairs(&text.split(['\r', '\n']).map(|l| upper(l) + "\n").collect::<String>());
    // A switch `victory play` reads as on counts as on, whatever a line in other letters says after it.
    out.extend(pairs(text).into_iter().filter(|(_, v)| v == "1"));
    out
}

/// The lines a record says are ours.
pub fn ours(record: &str) -> BTreeMap<String, String> {
    pairs(record).into_iter().filter(|(k, v)| OURS.contains(&(k.as_str(), v.as_str()))).collect()
}

/// The settings of a file as a start reads them, the last line of a key winning.
pub fn pairs(text: &str) -> BTreeMap<String, String> {
    play::parse_menu(text).into_iter().collect()
}

/// `file` without the lines whose key and value the record says we wrote; every other byte as it was. The
/// byte-order mark (all those at the start, as `parse_menu` takes them) is the file's, not its first line's: it stays.
// shortcut: a player who sets by hand exactly the value we wrote cannot be told from us.
pub fn without_ours(file: &str, record: &BTreeMap<String, String>) -> String {
    let lines = file.trim_start_matches('\u{feff}');
    let mut kept: String =
        lines.split_inclusive('\n').filter(|line| !key_value(line).is_some_and(|(k, v)| record.get(&k) == Some(&v))).collect();
    // A line with a mark of its own that a removal brought to the front would be read: a line break keeps it unread.
    if kept.starts_with('\u{feff}') {
        kept.insert_str(0, "\r\n");
    }
    format!("{}{kept}", &file[..file.len() - lines.len()])
}

/// `kept` with the choices after it.
pub fn with_choices(kept: &str, choices: &[Choice]) -> String {
    let mut out = kept.to_owned();
    // (The byte-order mark keeps a line of its own, so an undo leaves it where it was.)
    if !choices.is_empty() && !out.is_empty() && !out.ends_with('\n') {
        out.push_str("\r\n");
    }
    for c in choices {
        out.push_str(&format!("{}={}\r\n", c.key, c.value));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pc(card: &str, own_gib: u64, ram_gib: u64, height: u32) -> Facts {
        Facts {
            card: Some(Card { name: card.to_owned(), own_mib: own_gib * 1024, rt_tier: Some(11), ..Card::default() }),
            // (Windows reports a little less than what is installed.)
            ram_mib: Some(ram_gib * 1024 - 700),
            monitor: Some((height * 16 / 9, height, 144)),
            windows_build: Some(19045),
            agility: Some(true),
            ..Facts::default()
        }
    }

    fn written(f: &Facts, file: &str) -> Vec<String> {
        decide(f, &held(file)).iter().map(|c| format!("{}={}", c.key, c.value)).collect()
    }

    #[test]
    fn the_tested_pc_gets_ray_tracing_off_and_nothing_else() {
        let f = pc("AMD Radeon RX 9070 XT", 16, 32, 1440);
        assert_eq!(written(&f, ""), ["VICTORY_MENU_RT=off"]);
        assert_eq!(decide(&f, &BTreeMap::new())[0].basis, "measured on this card");
        assert!(warnings(&f).is_empty(), "{:?}", warnings(&f));
    }

    #[test]
    fn other_pcs() {
        let twelve = pc("NVIDIA GeForce RTX 4070 SUPER", 12, 32, 1080);
        assert_eq!(written(&twelve, ""), ["VICTORY_MENU_RT=off"]);
        assert!(warnings(&twelve).iter().any(|w| w.starts_with("Screen under 1440")));
        assert!(decide(&twelve, &BTreeMap::new())[0].basis.starts_with("guess"));
        // Little card memory, or little PC memory: Series S.
        for small in [pc("x", 8, 32, 1080), pc("x", 16, 16, 1080)] {
            assert_eq!(written(&small, ""), ["VICTORY_MENU_RT=off", "VICTORY_MENU_CONSOLE=series-s"]);
        }
        // 24 GB is not little.
        assert_eq!(written(&pc("x", 12, 24, 2160), ""), ["VICTORY_MENU_RT=off"]);
    }

    #[test]
    fn what_is_not_known_decides_nothing() {
        let f = Facts::default();
        assert_eq!(written(&f, ""), ["VICTORY_MENU_RT=off"]);
        assert!(warnings(&f).iter().any(|w| w.starts_with("No graphics card")));
    }

    #[test]
    fn windows_10_alone_wants_the_runtime() {
        let mut f = pc("x", 16, 32, 1440);
        f.agility = Some(false);
        assert!(warnings(&f).iter().any(|w| w.contains("xtask agility")));
        f.windows_build = Some(26100);
        assert!(!warnings(&f).iter().any(|w| w.contains("xtask agility")));
    }

    #[test]
    fn what_the_player_holds_is_not_written() {
        let f = pc("x", 8, 16, 1080);
        assert_eq!(written(&f, "VICTORY_MENU_RT=on\nVICTORY_MENU_CONSOLE=series-x\n"), Vec::<String>::new());
        // The builder's switch is the ray tracing choice too; a key in small letters counts (PowerShell reads it).
        for file in ["VICTORY_BVH_BUILDER=\n", "victory_menu_rt=on\n", "\u{feff}VICTORY_MENU_RT=on\n"] {
            assert_eq!(written(&f, file), ["VICTORY_MENU_CONSOLE=series-s"], "{file}");
        }
        // A picture the player chose, or a switch Series S cannot start with, keeps the console.
        for file in ["VICTORY_MENU_RES=4k\n", "VICTORY_MENU_S_RES=540\n", "VICTORY_NATIVE_1440P=1\n", "VICTORY_RENDER_1080P=1\n"] {
            assert_eq!(written(&f, file), ["VICTORY_MENU_RT=off"], "{file}");
        }
        assert_eq!(written(&f, "VICTORY_NATIVE_1440P=\n").len(), 2);
        assert_eq!(written(&f, "VICTORY_NATIVE_1440P=1\nvictory_native_1440p=\n"), ["VICTORY_MENU_RT=off"]);
        // A start reads no line that begins with a mark inside the file: the switch is still on.
        assert_eq!(written(&f, "VICTORY_NATIVE_1440P=1\r\n\u{feff}VICTORY_NATIVE_1440P=0\r\n"), ["VICTORY_MENU_RT=off"]);
    }

    #[test]
    fn a_record_is_believed_only_for_what_we_write() {
        let record = "# Writes: VICTORY_MENU_FPS=30\nVICTORY_MENU_FPS=60\nVICTORY_MENU_RT=on\nVICTORY_MENU_RT=off\n";
        assert_eq!(ours(record).into_iter().collect::<Vec<_>>(), [("VICTORY_MENU_RT".to_owned(), "off".to_owned())]);
        let choices = decide(&Facts::default(), &BTreeMap::new());
        assert_eq!(with_choices("\u{feff}", &choices), "\u{feff}\r\nVICTORY_MENU_RT=off\r\n");
    }

    #[test]
    fn apply_again_and_undo_give_the_file_back() {
        let f = pc("x", 8, 32, 1440);
        let before = "\u{feff}# Saved by the F1 menu\r\nVICTORY_MENU_FPS=60\r\nVICTORY_AMBIENT=\r\n";
        let apply = |file: &str, record: &str| {
            let kept = without_ours(file, &ours(record));
            let choices = decide(&f, &held(&kept));
            (with_choices(&kept, &choices), with_choices("", &choices))
        };
        let (once, record) = apply(before, "");
        assert_eq!(once, format!("{before}VICTORY_MENU_RT=off\r\nVICTORY_MENU_CONSOLE=series-s\r\n"));
        assert_eq!(apply(&once, &record), (once.clone(), record.clone()));
        assert_eq!(without_ours(&once, &ours(&record)), before);
        // A line the player has changed since is theirs: kept by a new apply and by undo.
        let changed = once.replace("VICTORY_MENU_RT=off", "VICTORY_MENU_RT=on");
        let (again, record2) = apply(&changed, &record);
        assert!(again.contains("VICTORY_MENU_RT=on") && !again.contains("VICTORY_MENU_RT=off"));
        assert!(!record2.contains("VICTORY_MENU_RT"));
        assert!(without_ours(&changed, &ours(&record)).contains("VICTORY_MENU_RT=on"));
    }

    #[test]
    fn a_file_without_a_last_newline_keeps_its_last_line() {
        let f = pc("x", 16, 32, 1440);
        let choices = decide(&f, &BTreeMap::new());
        assert_eq!(with_choices("VICTORY_MENU_FPS=60", &choices), "VICTORY_MENU_FPS=60\r\nVICTORY_MENU_RT=off\r\n");
        assert_eq!(with_choices("VICTORY_MENU_FPS=60", &[]), "VICTORY_MENU_FPS=60");
    }

    #[test]
    fn keys_are_read_as_victory_play_reads_them() {
        // A mark at the file's start is the file's; a line that begins with one inside the file is no setting.
        assert_eq!(pairs("\u{feff} VICTORY_X = 1 \r\n"), BTreeMap::from([("VICTORY_X".to_owned(), "1".to_owned())]));
        assert!(!pairs("VICTORY_Y=1\r\n\u{feff}VICTORY_X=1\r\n").contains_key("VICTORY_X"));
        assert_eq!(key_value("\u{feff}VICTORY_X=1"), None);
        assert_eq!(key_value("# VICTORY_X=1"), None);
        assert_eq!(key_value("victory_x=1"), None);
    }

    #[test]
    fn the_byte_order_mark_is_the_files() {
        let record = ours("VICTORY_MENU_RT=off\n");
        // Kept with the player's lines when a line of ours before them goes.
        let file = "\u{feff}VICTORY_MENU_RT=off\r\nVICTORY_MENU_FPS=60\r\n";
        assert_eq!(without_ours(file, &record), "\u{feff}VICTORY_MENU_FPS=60\r\n");
        // A line with a mark of its own inside the file is not read, so not ours either.
        let inside = "VICTORY_MENU_FPS=60\r\n\u{feff}VICTORY_MENU_RT=off\r\n";
        assert_eq!(without_ours(inside, &record), inside);
        // Nor does taking a line out in front of one bring it to be read.
        for mark in ["", "\u{feff}"] {
            let kept = without_ours(&format!("{mark}VICTORY_MENU_RT=off\r\n\u{feff}VICTORY_NATIVE_1440P=1\r\n"), &record);
            assert!(pairs(&kept).is_empty(), "{kept:?}");
            assert!(held(&kept).is_empty(), "{kept:?}");
        }
    }

    #[test]
    fn the_amd_hint_runs_in_either_shell() {
        let mut f = pc("AMD Radeon RX 7600", 8, 32, 1440);
        f.fsr_files = Some(false);
        f.play_home = Some(PathBuf::from(r"D:\a b\victory"));
        let hint = r#"`.\Get-AMD-FSR.cmd -To "D:\a b\victory\amd-sdk"` in the repository folder"#;
        assert!(warnings(&f).iter().any(|w| w.contains(hint)), "{:?}", warnings(&f));
        // (get-amd-fsr.ps1 -To X puts them in X\FidelityFX\signedbin, where `victory play` looks.)
        assert_eq!(victory_hle::fsr::DEFAULT_DIR, r"amd-sdk\FidelityFX\signedbin");
        // A folder a shell could change is named, not put in a command.
        for odd in [r"D:\a$b\victory", r"D:\a&b\victory", r"D:\a!b c\victory"] {
            f.play_home = Some(PathBuf::from(odd));
            let named = format!(r"shell: {odd}\amd-sdk)");
            assert!(warnings(&f).iter().any(|w| w.contains(&named) && !w.contains(r".\Get")), "{odd}");
        }
        f.play_home = None;
        assert!(warnings(&f).iter().any(|w| w.contains("(Get-AMD-FSR.cmd in the repository folder)")));
    }

    #[test]
    fn a_lone_carriage_return_ends_a_line_as_powershell_reads_it() {
        let small = pc("x", 8, 32, 1080);
        let file = "# saved\rVICTORY_NATIVE_1440P=1\r\n";
        assert_eq!(written(&small, file), ["VICTORY_MENU_RT=off"]);
        assert!(!presets(&small, &held(file)).contains("series-s"));
    }

    #[test]
    fn hardware_ray_tracing_is_never_turned_off() {
        let f = pc("x", 16, 32, 1440);
        assert_eq!(written(&f, "VICTORY_HW_RT=1\n"), Vec::<String>::new());
        assert!(!presets(&f, &held("VICTORY_HW_RT=1\n")).contains(RT));
        assert_eq!(written(&f, "VICTORY_HW_RT=\n"), ["VICTORY_MENU_RT=off"]);
        for file in ["victory_hw_rt=1\n", "\u{feff}VICTORY_HW_RT=1\r\n", "VICTORY_HW_RT=1\nvictory_hw_rt=\n"] {
            assert_eq!(written(&f, file), Vec::<String>::new(), "{file}");
            assert!(!presets(&f, &held(file)).contains(RT), "{file}");
        }
    }

    fn preset(text: &str, name: &str) -> Vec<String> {
        let from = format!("{name}.VICTORY_MENU_");
        text.lines().filter_map(|l| l.strip_prefix(&from)).map(str::to_owned).collect()
    }

    #[test]
    fn presets_for_a_roomy_radeon_and_a_small_pc() {
        let mut radeon = pc("AMD Radeon RX 9070 XT", 16, 32, 1440);
        let text = presets(&radeon, &BTreeMap::new());
        assert!(text.starts_with("# victory optimize presets\r\nsuggested=quality\r\n"), "{text}");
        assert_eq!(preset(&text, "quality"), ["CONSOLE=series-x", "RT=off", "RES=1440", "DLSS=off", "FSR=off"]);
        assert_eq!(preset(&text, "balanced")[3..], ["DLSS=off", "FSR=quality"]);
        radeon.card = Some(Card { vendor: NVIDIA, name: "NVIDIA GeForce RTX 4070".to_owned(), ..radeon.card.unwrap() });
        assert_eq!(preset(&presets(&radeon, &BTreeMap::new()), "performance")[3..], ["DLSS=performance", "FSR=off"]);
        // No card known: no upscaler asked for.
        assert_eq!(preset(&presets(&Facts::default(), &BTreeMap::new()), "performance")[3..], ["DLSS=off", "FSR=off"]);
        let small = pc("x", 8, 32, 1080);
        let text = presets(&small, &BTreeMap::new());
        assert!(text.contains("suggested=performance"));
        assert_eq!(preset(&text, "performance"), ["CONSOLE=series-s", "RT=off", "S_RES=720", "DLSS=off", "FSR=off"]);
        for switch in ["VICTORY_NATIVE_1440P=1\n", "VICTORY_RENDER_1080P=1\n"] {
            assert!(!presets(&small, &held(switch)).contains("series-s"), "{switch}");
        }
    }

    #[test]
    fn presets_use_only_what_the_menu_lists() {
        let menu = include_str!("../../../../crates/victory-gpu/src/host/menu.rs");
        for f in [pc("x", 8, 16, 1080), pc("x", 16, 32, 1440)] {
            for line in presets(&f, &BTreeMap::new()).lines().skip(2) {
                let (key, value) = line.split_once('.').unwrap().1.split_once('=').unwrap();
                let named = match key {
                    "VICTORY_MENU_RES" => "var: X_RES".to_owned(),
                    "VICTORY_MENU_S_RES" => "var: S_RES".to_owned(),
                    _ => format!("var: \"{key}\""),
                };
                let item = menu.lines().find(|l| l.contains(&named)).unwrap_or_else(|| panic!("no menu item {key}"));
                assert!(item.contains(&format!("(\"{value}\",")), "{line}: not a value of that item");
            }
        }
    }
}
