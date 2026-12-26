//! Host pipelines are made by workers, not by the title thread that first
//! records a draw with them. Translating a shader and the host driver's
//! compile take from milliseconds to seconds each (structurisation of the
//! biggest compute programs ~0.4 s, some driver compiles 3.4 s), and
//! the title's first world frame wants over 1,200 new pipelines: made
//! on its recording threads, that frame took more than 30 s and the
//! title's GPU watchdog ended the run (decision 0007, "Pipelines made off
//! the title's threads").
//!
//! A first use queues the pipeline and waits for it within a budget per
//! frame, so the cheap ones (menus, one-off passes such as a colour-grading
//! bake) are there at once as before; past the budget a draw or dispatch
//! whose pipeline is not ready is dropped, as an untranslated one is.
//!
//! The default budget is half a second per title frame. A pass the title
//! runs only once and whose pipeline takes longer is lost. Passes over the
//! screen (no vertex input, no depth) have workers and a longer budget of
//! their own ([`screen_budget`]): the title fills its lighting tables with
//! such draws once, at the world's first frame, and behind a world's worth of
//! pipelines they were dropped; that run had no lamps and no diffuse light to
//! its end (run textures-d2, the first after a new translation; Belobug
//! 18e57db8 found the same).

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::Shader;
use super::host::{GraphicsState, HostPipeline};

/// What a host pipeline is made from, and the host pipeline once made.
pub(crate) struct Pending {
    shaders: Vec<Arc<Shader>>,
    pub(crate) graphics: Option<Box<GraphicsState>>,
    queue_state: AtomicU8,
    /// Taken by a worker from [`Queue::slow`].
    was_slow: AtomicBool,
    /// Taken by a worker from the resolves' own line ([`Queue::resolves`]).
    as_resolve: AtomicBool,
    made: OnceLock<Option<HostPipeline>>,
    /// What identifies it across runs (shader containers and state), and
    /// whether a draw or dispatch has requested it yet.
    key: String,
    used: AtomicBool,
    /// Microseconds frames stood still for it ([`wait`]).
    waited: AtomicU64,
    /// A pass over the screen ([`GraphicsState::screen_pass`]) or a confirmed
    /// opening-scene / bake producer that must never sit behind cold RT shaders.
    screen: bool,
    /// Confirmed first-scene / bake producer prepared early even on a cold cache.
    scene_input: bool,
    /// Why this pipeline is intentionally skipped (e.g. RT resolve without BVH).
    left_out: Option<&'static str>,
    /// A per-material ray-tracing resolve (`*:CS_RaytracingResolve`): while it
    /// is being made its dispatches are dropped at once, never waited for.
    /// There are about a thousand of these programs and the card's driver
    /// takes seconds for one. Run 403 (ray tracing on): for the 3 minutes some
    /// were being made, the threads that translate the title's lists slept the
    /// frame's wait budget on them and dropped the dispatch anyway: 279 ms a
    /// frame (20 readings) against 54 ms (5 readings) once none was being
    /// made, at the same 3,000-4,000 draws.
    no_wait: bool,
}

/// Dispatches dropped because their resolve was still being made
/// ([`Pending::no_wait`]), since the start.
static NOT_WAITED: AtomicU64 = AtomicU64::new(0);

fn named(shaders: &[Arc<Shader>], name: &[u8]) -> bool {
    shaders
        .iter()
        .any(|s| s.stage == "compute" && s.bytes().is_ok_and(|bytes| bytes.windows(name.len()).any(|w| w == name)))
}

/// Whether `shaders` are a per-material ray-tracing resolve ([`Pending::no_wait`]).
fn resolves(shaders: &[Arc<Shader>]) -> bool {
    shaders.iter().any(|s| *s.resolve.get_or_init(|| named(std::slice::from_ref(s), b"CS_RaytracingResolve")))
}

/// Shader hashes whose pipelines are left out in every build
/// (`VICTORY_LEAVE_OUT=<16 hex digits>[,..]`; `VICTORY_SKIP_PIPELINES` does
/// the same in diagnostics builds only). The decal heap's
/// `CS_DefragHeap_ComputeRelocations` (02384a60fda6f2d0), translatable for
/// 32-lane hosts through host waves that meet by spinning, took 11.85 ms of
/// the card a frame in the first gameplay area (timing run, 2026-11-26).
fn leave_out() -> &'static [String] {
    static HASHES: OnceLock<Vec<String>> = OnceLock::new();
    HASHES.get_or_init(|| {
        std::env::var("VICTORY_LEAVE_OUT")
            .unwrap_or_default()
            .split(',')
            .map(|h| h.trim().to_ascii_lowercase())
            .filter(|h| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()))
            .collect()
    })
}

/// The light in the water's volume, in tiles (`water_shading:CS_TransmissionVolumetrics_Tiled`
/// and `_Tiled_LocalLights`, the title 1.0.2.1): programs of one 64-lane wave a group, which a
/// host of 32-lane waves gets in the wave-wide form only (`victory_shader::emit`, 4 and 7
/// branches taken wave-wide). In that form they leave whole tiles of open water dark, around
/// boats, along shores and under bridges, and take about 15 ms of the card a frame (RTX 5070,
/// runs r_water1 and r_water3 of 2026-11-26: 25 fps with them, 30 without, the blocks gone;
/// fxceless/victory-fork's README of 2026-11-27 names the same two programs and form). Left
/// out there, the water has no light of its own depth (darker, bluer) and no blocks.
/// foxhound 0.2.0-pre.3 fixed the blocks (64-lane programs on 32-lane waves:
/// `VICTORY_LOOPS_WAVE`, `VICTORY_LDS_FIRST_INIT`), so they run now unless
/// `VICTORY_WATER_LIGHT=0` (an empty value, an earlier version's saved OFF, runs them too).
const WATER_LIGHT: [&str; 2] = ["5dc3b25986622949", "6f225b641c5b0708"];

fn water_light_left_out(shaders: &[Arc<Shader>]) -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| std::env::var_os("VICTORY_WATER_LIGHT").is_some_and(|v| v == "0"))
        && victory_shader::emit::host_settings()[0] == 32
        && shaders.iter().any(|s| WATER_LIGHT.contains(&s.hash.as_str()))
}

fn left_out(shaders: &[Arc<Shader>]) -> Option<&'static str> {
    if !leave_out().is_empty() && shaders.iter().any(|s| leave_out().contains(&s.hash)) {
        return Some("named in VICTORY_LEAVE_OUT, left out");
    }
    if water_light_left_out(shaders) {
        return Some("the water's tiled light on a host of 32-lane waves, left out (VICTORY_WATER_LIGHT=0)");
    }
    static SKIP_RT_RESOLVE: OnceLock<bool> = OnceLock::new();
    let skip_rt = *SKIP_RT_RESOLVE.get_or_init(|| {
        let builder = std::env::var_os("VICTORY_BVH_BUILDER").is_some_and(|v| v == "1")
            || crate::hwrt::on();
        if builder {
            return false;
        }
        // Without BVH, ~1,000 CS_RaytracingResolve shaders shade no hits while
        // clogging the cold compiler queue; skip unless VICTORY_RT_RESOLVE=1.
        std::env::var_os("VICTORY_RT_RESOLVE").is_none_or(|v| v == "0")
    });
    if skip_rt && resolves(shaders) {
        return Some("shades ray-tracing hits without BVH, left out");
    }
    // The screen probes' ray activation runs without the structure builder
    // too: left out, the probes kept stale values and surfaces lit mostly by
    // them took a magenta or violet cast (papers on a wall, irises), at no
    // frame-rate gain (bisected and measured by a tester, issue #2 of the
    // public repository, 2026-11-27). `VICTORY_ACTIVATE_RAYS=0`: left out,
    // as before.
    static SKIP_ACTIVATE_RAYS: OnceLock<bool> = OnceLock::new();
    let skip_activate =
        *SKIP_ACTIVATE_RAYS.get_or_init(|| std::env::var_os("VICTORY_ACTIVATE_RAYS").is_some_and(|v| v == "0"));
    if skip_activate && named(shaders, b"CS_ScreenProbes_ActivateRays") {
        return Some("ray activation shader without BVH, left out");
    }
    None
}

/// Confirmed first-scene producers. Prepare these at creation even on a cold
/// launch so cutscene lighting, tiling, and bakes never miss their first frame.
fn scene_input(shaders: &[Arc<Shader>]) -> bool {
    shaders.iter().any(|s| {
        matches!(
            s.hash.as_str(),
            "970c4fbb3b017c0e"
                | "068c90badc86f1fd"
                | "e4a7e088c7780ce8"
                | "ebe4e53f031f5249"
                | "2cc4c197ee29e291"
                | "369cbe906ea72764"
        ) || crate::draw::BAKE_PIXEL_SHADERS.contains(&s.hash.as_str())
    })
}

// SAFETY: D3D12 objects are free-threaded; the graphics state (whose input
// elements point into its own names) is only read after creation.
unsafe impl Send for Pending {}
// SAFETY: as above.
unsafe impl Sync for Pending {}

impl Pending {
    pub(crate) fn new(shaders: Vec<Arc<Shader>>, graphics: Option<Box<GraphicsState>>) -> Pending {
        let mut key = blake3::Hasher::new();
        for s in &shaders {
            key.update(s.stage.as_bytes());
            key.update(s.hash.as_bytes());
        }
        key.update(graphics.as_ref().map(|g| g.describe()).unwrap_or_default().as_bytes());
        let scene_input = scene_input(&shaders);
        let screen = (graphics.as_ref().is_some_and(|g| g.screen_pass())
            && shaders.iter().all(|s| s.stage != "mesh"))
            || scene_input;
        let left_out = left_out(&shaders);
        let no_wait = resolves(&shaders);
        Pending {
            screen,
            scene_input,
            left_out,
            no_wait,
            shaders,
            graphics,
            queue_state: AtomicU8::new(NOT_QUEUED),
            was_slow: AtomicBool::new(false),
            as_resolve: AtomicBool::new(false),
            made: OnceLock::new(),
            key: key.finalize().to_hex()[..32].to_owned(),
            used: AtomicBool::new(false),
            waited: AtomicU64::new(0),
        }
    }

    pub(super) fn key(&self) -> &str {
        &self.key
    }

    fn make(&self) {
        self.make_with(|| {
            let began = Instant::now();
            let made = HostPipeline::new(&self.shaders, self.graphics.as_deref());
            super::library::note_time(&self.key, began.elapsed().as_millis() as u64);
            made
        });
    }

    /// A build that panics counts as refused: left unmade, the pipeline would
    /// stay claimed for good, its worker gone, and draws wait for it in every frame.
    fn make_with(&self, build: impl FnOnce() -> Option<HostPipeline>) {
        self.made.get_or_init(|| {
            catch_unwind(AssertUnwindSafe(build)).unwrap_or_else(|_| {
                tracing::warn!(shaders = ?self.shaders, "making a host pipeline panicked: it is left out");
                None
            })
        });
        let (lock, done) = &DONE;
        let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
        done.notify_all();
    }
}

/// Whether making `p` was tried and gave no host pipeline (a shader that
/// does not translate, or the host refused it).
pub(crate) fn refused(p: &Pending) -> bool {
    matches!(p.made.get(), Some(None))
}

/// Whether `p` is left out on purpose ([`left_out`], decided by its shaders):
/// never queued, never made.
pub(crate) fn left_out_on_purpose(p: &Pending) -> bool {
    p.left_out.is_some()
}

/// Leaves `p` out on purpose for `why`, as [`left_out`] does (tests).
#[cfg(test)]
pub(crate) fn set_left_out(p: &mut Pending, why: &'static str) {
    p.left_out = Some(why);
}

/// Why a pipeline has no host pipeline (diagnostics): left out on purpose
/// ([`left_out`]), its shaders that do not translate, else "refused" or
/// "being made"; `None` if it has one. (A pipeline left out is never made:
/// it was counted as "being made" in every frame, some 630 indirect
/// ray-tracing resolves a frame in gameplay, while no pipeline was queued.)
#[cfg(feature = "diagnostics")]
pub(crate) fn missing(p: &Pending) -> Option<String> {
    if let Some(why) = p.left_out {
        return Some(format!("left out on purpose: {why}"));
    }
    match p.made.get() {
        Some(Some(_)) => None,
        None => Some("being made".into()),
        Some(None) => {
            let failed: Vec<String> = p
                .shaders
                .iter()
                .filter(|s| matches!(s.translated.get(), Some(None)))
                .map(|s| format!("{} {}", s.stage, s.hash))
                .collect();
            Some(if failed.is_empty() {
                format!("refused {:?}", p.shaders)
            } else {
                failed.join(" + ")
            })
        }
    }
}

/// The hashes of the shaders `p` is made of.
pub(crate) fn hashes(p: &Pending) -> String {
    let hashes: Vec<&str> = p.shaders.iter().map(|s| s.hash.as_str()).collect();
    hashes.join("+")
}

/// Signalled whenever a worker has made a pipeline.
static DONE: (Mutex<()>, Condvar) = (Mutex::new(()), Condvar::new());

/// Waiting allowed per title frame, over all threads.
fn wait_budget() -> Duration {
    static BUDGET: OnceLock<Duration> = OnceLock::new();
    *BUDGET.get_or_init(|| {
        let millis = std::env::var("VICTORY_PIPELINE_WAIT_MS")
            .ok()
            .and_then(|value| value.trim().parse::<u64>().ok())
            .unwrap_or(500);
        tracing::info!(millis, "host pipeline wait budget per frame");
        Duration::from_millis(millis)
    })
}

/// As [`wait_budget`], for passes over the screen (`VICTORY_SCREEN_WAIT_MS`,
/// 10 s; 0: like the others). Below the title's 30 s watchdog.
fn screen_budget() -> Duration {
    static BUDGET: OnceLock<Duration> = OnceLock::new();
    *BUDGET.get_or_init(|| {
        let millis = std::env::var("VICTORY_SCREEN_WAIT_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(10_000);
        Duration::from_millis(millis)
    })
}

/// Whether passes over the screen go before the others.
fn screens_first() -> bool {
    !screen_budget().is_zero()
}

/// Pipelines queued and not made yet.
static WAITING: AtomicU64 = AtomicU64::new(0);

/// Draws and dispatches (direct and indirect) asked of a pipeline left out on
/// purpose ([`left_out`]), since the last [`take_left_out`].
static LEFT_OUT: AtomicU64 = AtomicU64::new(0);

/// See [`LEFT_OUT`] (for the frame line).
pub(crate) fn take_left_out() -> u64 {
    LEFT_OUT.swap(0, Ordering::Relaxed)
}

/// Pipelines queued and not made yet (for the frame line).
pub(crate) fn waiting() -> u64 {
    WAITING.load(Ordering::Relaxed)
}

/// The host pipeline if it is made (or is made within the frame's budget);
/// queues it on first use.
pub(crate) fn ready(p: &Arc<Pending>) -> Option<&HostPipeline> {
    if p.left_out.is_some() {
        LEFT_OUT.fetch_add(1, Ordering::Relaxed);
        return None;
    }
    // A still-pending pipeline was requested by the title too. Prewarm it
    // on the next launch, even if this run never got to use it.
    if !p.used.load(Ordering::Relaxed) && !p.used.swap(true, Ordering::Relaxed) {
        super::library::note_used(&p.key);
    }
    if p.made.get().is_none() {
        let before = ask(p);
        if p.no_wait {
            let n = NOT_WAITED.fetch_add(1, Ordering::Relaxed) + 1;
            if n.is_power_of_two() {
                tracing::info!(
                    n,
                    being_made = WAITING.load(Ordering::Relaxed),
                    "ray-tracing resolves dropped while their pipeline is being made, not waited for"
                );
            }
        } else {
            wait(p, crate::frame::current(), before);
        }
    }
    p.made.get()?.as_ref()
}

/// Queues `p` for a draw, or promotes it; the queue state it held before
/// (for the slow-wait line).
fn ask(p: &Arc<Pending>) -> u8 {
    let before = p.queue_state.load(Ordering::Relaxed);
    start(p, REQUESTED);
    before
}

/// Slow waits (50 ms or more) since the start: how many and how long, for
/// pipelines in the startup snapshot ([`super::known::eligible`]) and for the
/// others. The time is exact, never rounded per wait.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct SlowWaits {
    eligible: (u64, Duration),
    other: (u64, Duration),
}

impl SlowWaits {
    /// Counts one; how many there are now.
    fn add(&mut self, eligible: bool, waited: Duration) -> u64 {
        let of = if eligible { &mut self.eligible } else { &mut self.other };
        of.0 += 1;
        of.1 += waited;
        self.eligible.0 + self.other.0
    }
}

static SLOW_WAITS: Mutex<SlowWaits> =
    Mutex::new(SlowWaits { eligible: (0, Duration::ZERO), other: (0, Duration::ZERO) });

/// Whether the `n`th slow wait gets its line.
// shortcut: past 1,000 slow waits only some are logged (the totals stay
// exact); a run with that many has a bigger problem than which ones they were.
fn logged(n: u64) -> bool {
    n <= 1000 || n.is_power_of_two() || n.is_multiple_of(64)
}

/// Waits from `started` up to `left` for `p` to be made or refused: how the
/// wait ended, from the same read of `made` that ended it, and how long it
/// took (whole: it may run past `left`).
fn wait_for(p: &Pending, started: Instant, left: Duration) -> (&'static str, Duration) {
    let (lock, done) = &DONE;
    let mut held = lock.lock().unwrap_or_else(|e| e.into_inner());
    let ended = loop {
        let made = p.made.get();
        let rest = left.saturating_sub(started.elapsed());
        if made.is_some() || rest.is_zero() {
            break outcome(made);
        }
        held = done.wait_timeout(held, rest).unwrap_or_else(|e| e.into_inner()).0;
    };
    drop(held);
    (ended, started.elapsed())
}

/// After a wait of `elapsed` with `left` of the frame's budget: what it takes
/// of the budget (no more than was left); and if it was slow (50 ms or more),
/// counted whole in `all` (the time the frame stood still, past the budget
/// too), its number, whether `eligible`, and the totals then.
fn after_wait(
    all: &Mutex<SlowWaits>,
    elapsed: Duration,
    left: Duration,
    eligible: impl FnOnce() -> bool,
) -> (Duration, Option<(u64, bool, SlowWaits)>) {
    let slow = (elapsed >= Duration::from_millis(50)).then(|| {
        let eligible = eligible();
        let mut all = all.lock().unwrap_or_else(|e| e.into_inner());
        (all.add(eligible, elapsed), eligible, *all)
    });
    (elapsed.min(left), slow)
}

/// What became of a pipeline waited for, from one read of its `made`: made,
/// refused by the host (its draws are dropped), or still being made.
fn outcome(made: Option<&Option<HostPipeline>>) -> &'static str {
    match made {
        Some(Some(_)) => "ready",
        Some(None) => "refused",
        None => "pending",
    }
}

fn state_name(state: u8) -> &'static str {
    match state {
        NOT_QUEUED => "not_queued",
        EARLY => "early",
        REQUESTED => "requested",
        _ => "making",
    }
}

/// How the run ended, and the eligible share of the slow waits' time
/// (`none` without one).
fn final_fields(suspended: bool, all: &SlowWaits) -> (&'static str, String) {
    let total = all.eligible.1 + all.other.1;
    let share = if total.is_zero() {
        "none".to_owned()
    } else {
        format!("{:.1}%", all.eligible.1.as_secs_f64() / total.as_secs_f64() * 100.0)
    };
    (if suspended { "suspended" } else { "deadline" }, share)
}

/// Waits begun and not yet past their count in [`SLOW_WAITS`] (for the final
/// line: the recording threads are not stopped before it).
static IN_WAIT: AtomicU64 = AtomicU64::new(0);

/// `f`, a wait and its count, counted in `in_wait` while it runs.
fn counted<T>(in_wait: &AtomicU64, f: impl FnOnce() -> T) -> T {
    in_wait.fetch_add(1, Ordering::SeqCst);
    let done = f();
    in_wait.fetch_sub(1, Ordering::SeqCst);
    done
}

/// The totals, and how many waits had begun and were not yet past their count
/// (read while the totals are held: a wait is in one or the other, or both).
fn final_totals(all: &Mutex<SlowWaits>, in_wait: &AtomicU64) -> (SlowWaits, u64) {
    let all = all.lock().unwrap_or_else(|e| e.into_inner());
    (*all, in_wait.load(Ordering::SeqCst))
}

/// The slow-wait screen's final line, at the end of a run: `suspended` if the
/// title suspended in time, else its deadline ran out.
pub(crate) fn session_end(suspended: bool) {
    let (all, in_flight) = final_totals(&SLOW_WAITS, &IN_WAIT);
    final_line(suspended, &all, in_flight, super::known::snapshot_status());
}

/// The final line from its inputs (`status`: the snapshot's). A summary, to be
/// read against the per-wait lines: with `in_flight` above 0 the totals may be
/// short by an unknown amount, and at 0 they may still miss a wait.
// shortcut: no cutoff at the end of a run (the recording threads run on past
// this line; inspection 3, END-03/END-04). Build one if a session's figure
// lands near the Stage 2 threshold.
fn final_line(suspended: bool, all: &SlowWaits, in_flight: u64, status: &'static str) {
    let (outcome, share) = final_fields(suspended, all);
    tracing::info!(
        outcome,
        status,
        in_flight,
        eligible_n = all.eligible.0,
        eligible_us = all.eligible.1.as_micros() as u64,
        eligible_ms = all.eligible.1.as_millis() as u64,
        other_n = all.other.0,
        other_us = all.other.1.as_micros() as u64,
        other_ms = all.other.1.as_millis() as u64,
        share = %share,
        "slow-wait screen: the run's pipeline waits of 50 ms or more"
    );
}

/// Makes `p` on this thread if it is not made yet (waiting for a worker
/// that is making it); whether it has a host pipeline.
pub(crate) fn now(p: &Arc<Pending>) -> bool {
    if p.left_out.is_some() {
        return false;
    }
    p.make();
    p.made.get().is_some_and(|made| made.is_some())
}

/// At the title's creation of a pipeline: starts it at once if an earlier
/// run drew with it (during loading, so the world's first frames find it),
/// or if it is a confirmed opening-scene / bake producer.
pub(crate) fn early(p: &Arc<Pending>) {
    if p.left_out.is_some() {
        return;
    }
    if !p.shaders.is_empty() && (p.scene_input || super::library::wanted_early(&p.key)) {
        super::library::EARLY.fetch_add(1, Ordering::Relaxed);
        start(p, if p.scene_input { REQUESTED } else { EARLY });
    }
}

/// Whether the frame's budget is one for all threads together: a thread
/// that waits takes what is left of it and gives back what it did not
/// use. Counted only when a wait had ended, the budget was one per thread:
/// each of the title's five recording threads began its first wait of a
/// frame with nothing counted yet and waited the whole half second, 2.5 s
/// of waiting in every frame in which pipelines were being made (runs
/// 34-49: "2504 ms waiting for pipelines" in each such frame).
/// On by default; `VICTORY_PIPELINE_WAIT_SHARED=0` counts as before.
fn shared_budget() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_PIPELINE_WAIT_SHARED").is_none_or(|v| v != "0"))
}

/// Waits for `p` while frame `frame` has budget left (`before`: its queue
/// state before the draw asked, for the slow-wait line).
fn wait(p: &Pending, frame: u64, before: u8) {
    let screen = p.screen && screens_first();
    let budget = if screen { screen_budget() } else { wait_budget() };
    // (One that took a whole frame's budget already takes long: its draws are left out
    // until it is made, instead of the next frames standing still for it as well.)
    if budget.is_zero() || !screen && p.waited.load(Ordering::Relaxed) >= budget.as_micros() as u64 {
        return;
    }
    // The frame the budget belongs to, and what was waited of it (or is
    // taken by a thread waiting now); of the passes over the screen too.
    static SPENT: [Mutex<(u64, Duration)>; 2] = [const { Mutex::new((u64::MAX, Duration::ZERO)) }; 2];
    let spent_of = &SPENT[usize::from(screen)];
    let shared = shared_budget();
    let left = {
        let mut spent = spent_of.lock().unwrap_or_else(|e| e.into_inner());
        // A thread that read an older frame number gets nothing, rather than
        // resetting the newer frame's budget to spend again (coil111's, from
        // lobomfz/VIctory-xmem). `u64::MAX` is the start value: no frame yet.
        if spent.0 != u64::MAX && frame < spent.0 {
            return;
        }
        if spent.0 != frame {
            *spent = (frame, Duration::ZERO);
        }
        let left = budget.saturating_sub(spent.1);
        if shared {
            spent.1 += left;
        }
        left
    };
    if left.is_zero() {
        return;
    }
    if !screen {
        QUEUE.lock().unwrap_or_else(|e| e.into_inner()).first(p);
    }
    let started = Instant::now();
    // Which pipeline a frame's wait went on, in every build, and whether
    // starting the early list at the title's start could have saved it (the
    // slow-wait screen; [`session_end`] gives the share).
    let (ended, elapsed, waited, slow) = counted(&IN_WAIT, || {
        let (ended, elapsed) = wait_for(p, started, left);
        let (waited, slow) = after_wait(&SLOW_WAITS, elapsed, left, || super::known::eligible(&p.key));
        (ended, elapsed, waited, slow)
    });
    p.waited.fetch_add(elapsed.as_micros() as u64, Ordering::Relaxed);
    if let Some((n, eligible, all)) = slow
        && logged(n)
    {
        tracing::info!(
            n,
            key = %p.key,
            ms = elapsed.as_millis() as u64,
            outcome = ended,
            eligible,
            before = state_name(before),
            eligible_n = all.eligible.0,
            eligible_ms = all.eligible.1.as_millis() as u64,
            other_n = all.other.0,
            other_ms = all.other.1.as_millis() as u64,
            being_made = WAITING.load(Ordering::Relaxed),
            shaders = ?p.shaders,
            "a host pipeline was waited for 50 ms or more"
        );
    }
    if screen && waited > Duration::from_millis(500) {
        tracing::info!(
            ms = waited.as_millis() as u64,
            made = p.made.get().is_some(),
            shaders = ?p.shaders,
            "a pass over the screen was waited for (VICTORY_SCREEN_WAIT_MS=0: dropped past half a second a frame)"
        );
    }
    {
        let mut spent = spent_of.lock().unwrap_or_else(|e| e.into_inner());
        // A frame that began meanwhile has its own budget.
        if spent.0 == frame {
            if shared {
                spent.1 = spent.1.saturating_sub(left - waited);
            } else {
                spent.1 += waited;
            }
        }
    }
    #[cfg(feature = "diagnostics")]
    crate::copystat::add(
        crate::copystat::C::PipelineWaitUs,
        started.elapsed().as_micros() as u64,
    );
}

const NOT_QUEUED: u8 = 0;
const EARLY: u8 = 1;
const REQUESTED: u8 = 2;
const MAKING: u8 = 3;

/// How many workers may make pipelines at once that are known to take long
/// and that no draw has asked for: a quarter of them. On a fresh cache (a
/// change of the translator or the driver) the early list begins with
/// programs that take tens of seconds each: all 16 workers were in them
/// through the whole of the title's loading, 97 pipelines made in 20 s, and
/// the first minute and a half of the world ran at 0.5 to 1.6 s a frame,
/// dropping up to 2,900 draws a frame (run shaders-1).
/// `VICTORY_PIPELINE_SLOW=0`: in the order the title creates them, as before.
fn slow_limit() -> usize {
    static LIMIT: OnceLock<usize> = OnceLock::new();
    *LIMIT.get_or_init(|| {
        if std::env::var_os("VICTORY_PIPELINE_SLOW").is_some_and(|v| v == "0") {
            usize::MAX
        } else {
            (worker_total() / 4).max(1)
        }
    })
}

/// How many workers may make ray-tracing resolves at once: all but a quarter
/// of them, which stay free for the pipelines draws ask for.
fn resolve_limit() -> usize {
    static LIMIT: OnceLock<usize> = OnceLock::new();
    *LIMIT.get_or_init(|| {
        let workers = worker_total();
        (workers - workers / 4).max(1)
    })
}

struct Queue {
    /// Requested passes over the screen: before all others, and the only ones
    /// [`SCREEN_WORKERS`] take.
    screen: VecDeque<Arc<Pending>>,
    early: VecDeque<Arc<Pending>>,
    /// Those of the early ones known to take long, and how many of them are
    /// being made ([`slow_limit`]).
    slow: VecDeque<Arc<Pending>>,
    slow_now: usize,
    requested: VecDeque<Arc<Pending>>,
    /// Requested per-material ray-tracing resolves ([`Pending::no_wait`]), and
    /// how many are being made ([`resolve_limit`]). They are hundreds at once
    /// and take seconds each: in the one line of requested pipelines every
    /// other pipeline a draw asked for stood behind them, and the frame's wait
    /// budget went on that one each frame (run 405: 300 ms frames with the
    /// resolves not waited for, 90 to 530 draws a frame dropped).
    resolves: VecDeque<Arc<Pending>>,
    resolves_now: usize,
}

impl Queue {
    const fn new() -> Self {
        Self {
            screen: VecDeque::new(),
            early: VecDeque::new(),
            slow: VecDeque::new(),
            slow_now: 0,
            requested: VecDeque::new(),
            resolves: VecDeque::new(),
            resolves_now: 0,
        }
    }

    /// Queues an unrequested pipeline or promotes one queued at creation.
    /// Returns whether it is new to the queue, or `None` if nothing changed.
    fn push(&mut self, p: &Arc<Pending>, priority: u8) -> Option<bool> {
        self.push_as(p, priority, slow_limit() != usize::MAX && super::library::slow(&p.key))
    }

    fn push_as(&mut self, p: &Arc<Pending>, priority: u8, slow: bool) -> Option<bool> {
        let prev = p.queue_state.load(Ordering::Relaxed);
        if prev >= priority {
            return None;
        }
        p.queue_state.store(priority, Ordering::Relaxed);
        if priority == REQUESTED && p.screen && screens_first() {
            self.screen.push_back(p.clone());
        } else if priority == REQUESTED && p.no_wait {
            self.resolves.push_back(p.clone());
        } else if priority == REQUESTED {
            self.requested.push_back(p.clone());
        } else if slow {
            self.slow.push_back(p.clone());
        } else {
            self.early.push_back(p.clone());
        }
        Some(prev == NOT_QUEUED)
    }

    /// Puts requested `p`, which a frame stands still for, before the others.
    fn first(&mut self, p: &Pending) {
        if let Some(at) = self.requested.iter().position(|q| std::ptr::eq(&**q, p))
            && let Some(p) = self.requested.remove(at)
        {
            self.requested.push_front(p);
        }
    }

    fn pop(&mut self, screens_only: bool, slow_limit: usize) -> Option<Arc<Pending>> {
        // An early entry can have been promoted and claimed already.
        let unclaimed = |list: &mut VecDeque<Arc<Pending>>| {
            std::iter::from_fn(|| list.pop_front()).find(|p| p.queue_state.load(Ordering::Relaxed) == EARLY)
        };
        let mut p = self.screen.pop_front();
        if p.is_none() && !screens_only {
            p = self.requested.pop_front();
            if p.is_none() && self.resolves_now < resolve_limit() {
                p = self.resolves.pop_front();
                if let Some(p) = &p {
                    p.as_resolve.store(true, Ordering::Relaxed);
                    self.resolves_now += 1;
                }
            }
            if p.is_none() {
                p = unclaimed(&mut self.early);
            }
            if p.is_none() && self.slow_now < slow_limit {
                p = unclaimed(&mut self.slow);
                if let Some(p) = &p {
                    p.was_slow.store(true, Ordering::Relaxed);
                    self.slow_now += 1;
                }
            }
        }
        let p = p?;
        p.queue_state.store(MAKING, Ordering::Relaxed);
        Some(p)
    }
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue::new());
static AVAILABLE: Condvar = Condvar::new();

/// Start or promote work for a draw without waiting behind the entire early
/// list. Queue changes and worker claims happen under the same lock.
fn start(p: &Arc<Pending>, priority: u8) {
    if p.queue_state.load(Ordering::Relaxed) >= priority {
        return;
    }
    if !workers() {
        if p.queue_state.swap(MAKING, Ordering::Relaxed) == NOT_QUEUED {
            p.make();
        }
        return;
    }
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(new) = queue.push(p, priority) {
        if new {
            PEAK.fetch_max(WAITING.fetch_add(1, Ordering::Relaxed) + 1, Ordering::Relaxed);
        }
        // (One woken could be a worker that takes passes over the screen
        // alone: it would leave the pipeline to nobody.)
        AVAILABLE.notify_all();
    }
}

/// Workers that make passes over the screen alone, besides the others.
const SCREEN_WORKERS: usize = 2;

fn next(screens_only: bool) -> Arc<Pending> {
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if let Some(p) = queue.pop(screens_only, slow_limit()) {
            return p;
        }
        queue = AVAILABLE.wait(queue).unwrap_or_else(|e| e.into_inner());
    }
}

/// How many workers make pipelines: `asked` (`VICTORY_PIPELINE_WORKERS`, 1 to
/// 64), else two thirds of the logical processors, 2 to 16. They run below the
/// title's own threads, and a cold cache queues hundreds at once.
/// With little RAM, at most 8.
fn worker_count(asked: Option<usize>, processors: usize, limited_ram: bool) -> usize {
    match asked {
        Some(n) => n.clamp(1, 64),
        None if limited_ram => (processors * 3 / 4).clamp(2, 8),
        None => (processors * 2 / 3).clamp(2, 16),
    }
}

/// [`worker_count`] here.
fn worker_total() -> usize {
    static TOTAL: OnceLock<usize> = OnceLock::new();
    *TOTAL.get_or_init(|| {
        worker_count(
            std::env::var("VICTORY_PIPELINE_WORKERS").ok().and_then(|v| v.trim().parse().ok()),
            std::thread::available_parallelism().map_or(2, |n| n.get()),
            crate::residency::limited_host_ram(),
        )
    })
}

/// Starts the workers ([`worker_total`]) on first use.
fn workers() -> bool {
    static RUNNING: OnceLock<bool> = OnceLock::new();
    *RUNNING.get_or_init(|| {
        let mut running = false;
        let workers = worker_total();
        tracing::info!(workers, "pipeline workers");
        let screens = if screens_first() { SCREEN_WORKERS } else { 0 };
        for i in 0..workers + screens {
            let screens_only = i >= workers;
            let spawned = std::thread::Builder::new()
                .name(format!("victory-pipelines-{i}"))
                .spawn(move || {
                    // Below the title's own threads (loading, recording),
                    // and the streaming one, which is below normal itself
                    // (`VICTORY_PIPELINE_LOWEST=0`: level with it, as before).
                    let lowest = !screens_only && std::env::var_os("VICTORY_PIPELINE_LOWEST").is_none_or(|v| v != "0");
                    // SAFETY: a plain call on our own thread.
                    unsafe {
                        use windows::Win32::System::Threading::*;
                        let priority = if lowest { THREAD_PRIORITY_LOWEST } else { THREAD_PRIORITY_BELOW_NORMAL };
                        let _ = SetThreadPriority(GetCurrentThread(), priority);
                    }
                    loop {
                        let p = next(screens_only);
                        p.make();
                        if p.was_slow.load(Ordering::Relaxed) {
                            let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
                            queue.slow_now -= 1;
                            AVAILABLE.notify_all();
                        }
                        if p.as_resolve.load(Ordering::Relaxed) {
                            let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
                            queue.resolves_now -= 1;
                            AVAILABLE.notify_all();
                        }
                        if WAITING.fetch_sub(1, Ordering::Relaxed) == 1 {
                            drained();
                        } else {
                            super::library::save(false);
                        }
                    }
                });
            if let Err(e) = spawned {
                tracing::warn!(error = %e, "no pipeline worker");
            } else {
                running = true;
            }
        }
        running
    })
}

/// The most pipelines waiting at once since the workers last ran out.
static PEAK: AtomicU64 = AtomicU64::new(0);

/// The workers ran out of work: logged after a batch of 10 or more, and
/// the cache saved (at most every 20 s).
fn drained() {
    use super::library::{EARLY, LOADED, MADE};
    if PEAK.swap(0, Ordering::Relaxed) >= 10 {
        tracing::info!(
            made = MADE.load(Ordering::Relaxed),
            loaded = LOADED.load(Ordering::Relaxed),
            started_early = EARLY.load(Ordering::Relaxed),
            "host pipelines all made"
        );
    }
    super::library::save(false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_count_follows_the_processors_and_the_switch() {
        assert_eq!(worker_count(None, 1, false), 2);
        assert_eq!(worker_count(None, 24, false), 16);
        assert_eq!(worker_count(None, 64, false), 16);
        assert_eq!(worker_count(Some(0), 24, false), 1);
        assert_eq!(worker_count(Some(20), 24, false), 20);
        assert_eq!(worker_count(None, 8, true), 6);
        assert_eq!(worker_count(None, 16, true), 8);
        assert_eq!(worker_count(None, 24, true), 8);
        assert_eq!(worker_count(Some(12), 8, true), 12);
    }

    /// A first use queues the pipeline and, within the budget, gets the
    /// worker's answer (here: no host pipeline for no shaders).
    #[test]
    fn first_use_is_made_by_a_worker() {
        let p = Arc::new(Pending::new(Vec::new(), None));
        assert!(ready(&p).is_none());
        assert_ne!(p.queue_state.load(Ordering::Relaxed), NOT_QUEUED);
        let started = Instant::now();
        while p.made.get().is_none() && started.elapsed() < Duration::from_secs(10) {
            std::thread::yield_now();
        }
        assert!(matches!(p.made.get(), Some(None)));
    }

    /// A build that panics leaves its pipeline refused, and its worker makes the next one.
    #[test]
    fn a_panicking_pipeline_is_refused_and_the_worker_continues() {
        let (bad, good) = [(); 2].map(|()| Arc::new(Pending::new(Vec::new(), None))).into();
        let (failed, next) = (bad.clone(), good.clone());
        let worker = std::thread::spawn(move || {
            failed.make_with(|| panic!("a build that panics"));
            next.make_with(|| None);
        });
        worker.join().expect("the worker goes on");
        assert!(refused(&bad) && refused(&good));
    }

    /// A pipeline left out on purpose (a ray-tracing resolve without the structure builder)
    /// is never queued, so never made: it is counted as left out, and named so, not as
    /// "being made" (some 630 indirect dispatches a frame were, in every gameplay frame).
    #[test]
    fn pipelines_left_out_are_counted_and_never_queued() {
        let mut p = Pending::new(Vec::new(), None);
        p.left_out = Some("shades ray-tracing hits without BVH, left out");
        let p = Arc::new(p);
        let before = LEFT_OUT.load(Ordering::Relaxed);
        assert!(ready(&p).is_none());
        assert!(ready(&p).is_none());
        assert!(!now(&p));
        assert_eq!(p.queue_state.load(Ordering::Relaxed), NOT_QUEUED);
        assert!(p.made.get().is_none());
        assert!(LEFT_OUT.load(Ordering::Relaxed) >= before + 2);
        #[cfg(feature = "diagnostics")]
        assert_eq!(
            missing(&p).as_deref(),
            Some("left out on purpose: shades ray-tracing hits without BVH, left out")
        );
    }

    #[test]
    fn pending_pipeline_is_recorded_for_the_next_launch() {
        let mut p = Pending::new(Vec::new(), None);
        p.key = "pending-pipeline-test".to_owned();
        // Simulate a worker that has taken the job but cannot finish it yet.
        p.queue_state.store(MAKING, Ordering::Relaxed);
        let p = Arc::new(p);

        assert!(!super::super::library::wanted_early(&p.key));
        assert!(ready(&p).is_none());
        assert!(p.made.get().is_none());
        assert!(super::super::library::wanted_early(&p.key));
    }

    #[test]
    fn draws_promote_early_pipelines_without_claiming_them_twice() {
        let earlier = Arc::new(Pending::new(Vec::new(), None));
        let promoted = Arc::new(Pending::new(Vec::new(), None));
        let requested = Arc::new(Pending::new(Vec::new(), None));
        let mut queue = Queue::new();

        assert_eq!(queue.push(&earlier, EARLY), Some(true));
        assert_eq!(queue.push(&promoted, EARLY), Some(true));
        assert_eq!(queue.push(&requested, REQUESTED), Some(true));
        assert_eq!(queue.push(&promoted, REQUESTED), Some(false));
        assert_eq!(queue.push(&promoted, REQUESTED), None);

        assert!(Arc::ptr_eq(&queue.pop(false, 1).unwrap(), &requested));
        assert!(Arc::ptr_eq(&queue.pop(false, 1).unwrap(), &promoted));
        assert_eq!(queue.push(&promoted, REQUESTED), None);
        assert!(Arc::ptr_eq(&queue.pop(false, 1).unwrap(), &earlier));
        assert!(queue.pop(false, 1).is_none());
    }

    /// One a frame stands still for is made next, and once it took a whole budget no
    /// other frame stands still for it.
    #[test]
    fn a_pipeline_waited_for_goes_first_and_is_waited_for_once() {
        let (one, asked) = (Arc::new(Pending::new(Vec::new(), None)), Arc::new(Pending::new(Vec::new(), None)));
        let mut queue = Queue::new();
        assert_eq!(queue.push(&one, REQUESTED), Some(true));
        assert_eq!(queue.push(&asked, REQUESTED), Some(true));
        queue.first(&asked);
        assert!(Arc::ptr_eq(&queue.pop(false, 1).unwrap(), &asked));
        // Taken by a worker already: nothing to move.
        queue.first(&asked);
        assert!(Arc::ptr_eq(&queue.pop(false, 1).unwrap(), &one));
        assert!(queue.pop(false, 1).is_none());

        asked.waited.store(wait_budget().as_micros() as u64, Ordering::Relaxed);
        wait(&asked, u64::MAX - 1, MAKING);
        // (A wait adds its time.)
        assert_eq!(asked.waited.load(Ordering::Relaxed), wait_budget().as_micros() as u64);
    }

    #[test]
    fn pipelines_known_to_take_long_leave_workers_for_the_others() {
        let new = || Arc::new(Pending::new(Vec::new(), None));
        let (long, longer, asked, quick) = (new(), new(), new(), new());
        let mut queue = Queue::new();
        for p in [&long, &longer, &asked] {
            assert_eq!(queue.push_as(p, EARLY, true), Some(true));
        }
        assert_eq!(queue.push_as(&quick, EARLY, false), Some(true));
        // The quick one first, then one long one at a time; one a draw asks
        // for waits for nobody.
        assert!(Arc::ptr_eq(&queue.pop(false, 1).unwrap(), &quick));
        assert!(Arc::ptr_eq(&queue.pop(false, 1).unwrap(), &long));
        assert!(queue.pop(false, 1).is_none());
        assert_eq!(queue.push_as(&asked, REQUESTED, true), Some(false));
        assert!(Arc::ptr_eq(&queue.pop(false, 1).unwrap(), &asked));
        assert!(!asked.was_slow.load(Ordering::Relaxed));
        assert!(queue.pop(false, 1).is_none());
        queue.slow_now -= 1;
        assert!(Arc::ptr_eq(&queue.pop(false, 1).unwrap(), &longer));
        assert!(queue.pop(false, 1).is_none());
    }

    /// Passes over the screen go before all others, and workers of their own
    /// take nothing else.
    #[test]
    fn passes_over_the_screen_go_first() {
        let of = |screen| {
            let mut p = Pending::new(Vec::new(), None);
            p.screen = screen;
            Arc::new(p)
        };
        let (world, screen) = (of(false), of(true));
        let mut queue = Queue::new();
        assert_eq!(queue.push(&world, REQUESTED), Some(true));
        assert_eq!(queue.push(&screen, REQUESTED), Some(true));
        assert!(Arc::ptr_eq(&queue.pop(true, 1).unwrap(), &screen));
        assert!(queue.pop(true, 1).is_none());
        assert!(Arc::ptr_eq(&queue.pop(false, 1).unwrap(), &world));
    }

    /// Slow waits are counted, eligible or not, exactly, past the lines'
    /// limit too, and never rounded per wait.
    #[test]
    fn slow_waits_are_counted_exactly() {
        let wait = |n: u64| Duration::from_micros(50_000 + n * 37);
        let mut all = SlowWaits::default();
        for n in 0..1500 {
            assert_eq!(all.add(n % 3 == 0, wait(n)), n + 1);
        }
        let sum = |eligible: bool| {
            (0..1500).filter(|n| (n % 3 == 0) == eligible).fold((0, Duration::ZERO), |(c, d), n| (c + 1, d + wait(n)))
        };
        assert_eq!((all.eligible, all.other), (sum(true), sum(false)));
        assert!(logged(1000) && !logged(1001) && logged(1024) && logged(1088) && !logged(1089));
        // 19 waits of 52.7 ms are more than a second; whole milliseconds each would not be.
        let mut all = SlowWaits::default();
        for _ in 0..19 {
            all.add(true, Duration::from_micros(52_700));
        }
        assert!(all.eligible.1 > Duration::from_secs(1));
        assert!(19 * Duration::from_micros(52_700).as_millis() < 1000);
    }

    /// The state named is the one the queue held before the draw asked:
    /// queued at the title's creation and not yet claimed, or not queued.
    #[test]
    fn a_wait_names_the_queue_state_before_the_draw() {
        let early = Arc::new(Pending::new(Vec::new(), None));
        assert!(!early.scene_input && !early.screen);
        // Queued at the title's creation: counted as waiting, as `start`
        // counts it (the worker that makes it counts it off).
        early.queue_state.store(EARLY, Ordering::Relaxed);
        WAITING.fetch_add(1, Ordering::Relaxed);
        assert_eq!(state_name(ask(&early)), "early");
        assert!(early.queue_state.load(Ordering::Relaxed) >= REQUESTED);
        let fresh = Arc::new(Pending::new(Vec::new(), None));
        assert_eq!(state_name(ask(&fresh)), "not_queued");
        assert_eq!(state_name(MAKING), "making");
    }

    /// A pipeline the host refused is not called made.
    #[test]
    fn a_refused_pipeline_is_named_so() {
        let p = Pending::new(Vec::new(), None);
        assert_eq!(outcome(p.made.get()), "pending");
        assert!(p.made.set(None).is_ok());
        assert_eq!(outcome(p.made.get()), "refused");
    }

    /// A slow wait is counted whole, though it ran past what the frame's
    /// budget had left; only the budget's share is capped.
    #[test]
    fn a_slow_wait_is_counted_whole_and_only_the_budget_capped() {
        let ms = Duration::from_millis;
        let all = Mutex::new(SlowWaits::default());
        let (taken, slow) = after_wait(&all, ms(65), ms(45), || true);
        assert_eq!(taken, ms(45));
        let one = SlowWaits { eligible: (1, ms(65)), other: (0, Duration::ZERO) };
        assert_eq!(slow, Some((1, true, one)));
        let (taken, slow) = after_wait(&all, ms(65), ms(55), || false);
        assert_eq!(taken, ms(55));
        let two = SlowWaits { eligible: (1, ms(65)), other: (1, ms(65)) };
        assert_eq!(slow, Some((2, false, two)));
        let (taken, slow) = after_wait(&all, ms(49), ms(500), || panic!("not asked below 50 ms"));
        assert_eq!((taken, slow), (ms(49), None));
        assert_eq!(*all.lock().unwrap(), two);
    }

    /// A wait that has begun and is not yet counted is named in flight by the
    /// totals the final line reads, and is counted once it is past.
    #[test]
    fn a_wait_not_yet_counted_is_named_in_flight() {
        let all = Mutex::new(SlowWaits::default());
        let in_wait = AtomicU64::new(0);
        let slow = counted(&in_wait, || {
            // Paused before its count: not in the totals, in flight.
            assert_eq!(final_totals(&all, &in_wait), (SlowWaits::default(), 1));
            after_wait(&all, Duration::from_millis(60), Duration::from_millis(500), || true).1
        });
        let one = SlowWaits { eligible: (1, Duration::from_millis(60)), other: (0, Duration::ZERO) };
        assert_eq!(slow, Some((1, true, one)));
        assert_eq!(final_totals(&all, &in_wait), (one, 0));
    }

    /// The events sent on a thread while it is the default subscriber: each
    /// one's fields, by name, as text.
    #[derive(Clone, Default)]
    struct Events(Arc<Mutex<Vec<Vec<(String, String)>>>>);

    struct Fields(Vec<(String, String)>);

    impl tracing::field::Visit for Fields {
        fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
            self.0.push((field.name().to_owned(), value.to_owned()));
        }

        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            self.0.push((field.name().to_owned(), format!("{value:?}")));
        }
    }

    impl tracing::Subscriber for Events {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }

        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }

        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

        fn event(&self, event: &tracing::Event<'_>) {
            let mut fields = Fields(Vec::new());
            event.record(&mut fields);
            self.0.lock().unwrap().push(fields.0);
        }

        fn enter(&self, _: &tracing::span::Id) {}

        fn exit(&self, _: &tracing::span::Id) {}
    }

    /// The final line as sent: it names a snapshot never taken (the session
    /// ended before the title's first pipeline creation) and waits in flight.
    #[test]
    fn the_final_line_names_a_snapshot_never_taken() {
        let events = Events::default();
        let mut all = SlowWaits::default();
        all.add(true, Duration::from_millis(60));
        let status = super::super::known::status_of(None);
        tracing::subscriber::with_default(events.clone(), || final_line(true, &all, 2, status));
        let sent = events.0.lock().unwrap();
        assert_eq!(sent.len(), 1, "one event sent");
        let field = |name: &str| sent[0].iter().find(|(n, _)| n == name).map(|(_, v)| v.clone());
        assert_eq!(field("status").as_deref(), Some("not_taken"));
        assert_eq!(field("in_flight").as_deref(), Some("2"));
        assert_eq!(field("outcome").as_deref(), Some("suspended"));
        assert_eq!(field("eligible_us").as_deref(), Some("60000"));
        assert_eq!(field("share").as_deref(), Some("100.0%"));
    }

    /// A wait names how it ended as it ended: still pending when its time ran
    /// out, though the pipeline is refused just after; refused when that came
    /// within its time.
    #[test]
    fn a_wait_names_how_it_ended_as_it_ended() {
        let late = Pending::new(Vec::new(), None);
        let (ended, elapsed) = wait_for(&late, Instant::now(), Duration::from_millis(20));
        assert!(elapsed >= Duration::from_millis(20));
        assert!(late.made.set(None).is_ok());
        assert_eq!((ended, outcome(late.made.get())), ("pending", "refused"));
        let refused = Arc::new(Pending::new(Vec::new(), None));
        let maker = {
            let refused = refused.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(20));
                assert!(refused.made.set(None).is_ok());
                let (lock, done) = &DONE;
                let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
                done.notify_all();
            })
        };
        let (ended, elapsed) = wait_for(&refused, Instant::now(), Duration::from_secs(30));
        maker.join().unwrap();
        assert_eq!(ended, "refused");
        assert!(elapsed < Duration::from_secs(30));
    }

    #[test]
    fn the_final_line_says_how_the_run_ended_and_a_share_only_with_waits() {
        assert_eq!(final_fields(false, &SlowWaits::default()), ("deadline", "none".to_owned()));
        let mut all = SlowWaits::default();
        all.add(true, Duration::from_secs(1));
        all.add(false, Duration::from_secs(3));
        assert_eq!(final_fields(true, &all), ("suspended", "25.0%".to_owned()));
    }
}
