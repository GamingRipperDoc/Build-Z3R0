//! Bindless usage feedback (`VICTORY_BINDLESS_FEEDBACK=1`; off by default).
//!
//! Ported from skornuta's victory-memory-stack (patches 0009 to 0012, GPL-3.0).
//!
//! Shaders pick most of the title's textures by index from the view heap: nothing on the CPU
//! says whether a frame read one, so the slot eviction (`crate::resource::slot_evict`,
//! `VICTORY_SLOT_EVICT=1`) could never let go of a texture only such slots show. With the
//! switch the translator (`victory_shader::emit::feedback_slot`) has every texture a shader
//! takes from the view heap store 1 into dword `index` of a raw buffer at the slot below the
//! null slot. Every `VICTORY_BINDLESS_FEEDBACK_EVERY` frames (4) a list of its own copies the
//! buffer down and clears it ([`copy_down`]); when the card has run it, each slot found read
//! gets the frame of that copy as the last frame a shader read it ([`seen_since`]).
//!
//! The slot eviction may then take a texture that only such slots show, once none of them was
//! read for `VICTORY_BINDLESS_IDLE_S` seconds (60), the feedback has watched that whole time
//! ([`covers`]) and its host copy is that old too. Its slots are parked
//! (`crate::descriptor::host::HostHeap::park`): the texture queue does not make them again by
//! itself. A slot found read here again is unparked and due at once; so is one the title
//! writes another view into, or one a draw reads through a table.
//!
//! The switch is read once, by the translator (`victory_shader::emit::bindless_feedback`):
//! the host asks it there, so both sides always agree.
//!
//! The buffer rests in the common state between submissions: the copy list goes COMMON ->
//! COPY_SOURCE (copied down) -> COPY_DEST (zeros copied in) -> COMMON, and the title's shaders
//! take it from COMMON as a UAV. The list is sent on its own and signals a fence of its own,
//! so what it copied is read only once that very list has run, whatever order the title's
//! submissions reach the queue in.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS;
use windows::core::Interface;

/// Whether shaders note the textures they take from the view heap: the translator's own
/// decision, read once there.
pub(crate) fn on() -> bool {
    victory_shader::emit::bindless_feedback()
}

/// Frames between copies of the buffer (`VICTORY_BINDLESS_FEEDBACK_EVERY`, 4; 1 to 64).
fn every() -> u64 {
    static N: OnceLock<u64> = OnceLock::new();
    *N.get_or_init(|| {
        std::env::var("VICTORY_BINDLESS_FEEDBACK_EVERY")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(4)
            .clamp(1, 64)
    })
}

/// How long none of a texture's slots may have been read before the eviction may take it
/// (`VICTORY_BINDLESS_IDLE_S`, 60 s; 5 to 600), in milliseconds. A texture sampled again
/// after it went is a short pop-in, until its slot is found read and made again.
pub(crate) fn idle_ms() -> u64 {
    static S: OnceLock<u64> = OnceLock::new();
    *S.get_or_init(|| {
        std::env::var("VICTORY_BINDLESS_IDLE_S")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(60)
            .clamp(5, 600)
    }) * 1000
}

/// Since the start: copies landed, slots found read in them (summed), slots unparked, and
/// slots of textures let go unread that the texture queue came to and parked instead of
/// making them.
pub(crate) static STATS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Per view heap slot: the frame (plus one) of the copy that last found it read; 0 never.
static LAST_SEEN: OnceLock<Vec<AtomicU32>> = OnceLock::new();

/// The frame of the first copy that landed: what the feedback has watched since (0: none).
static COVERED_FROM: AtomicU64 = AtomicU64::new(0);

/// The frame of the newest copy that landed (0: none).
static LANDED: AtomicU64 = AtomicU64::new(0);

/// Frames the newest landed copy may lie back before the feedback stops saying anything is
/// unread: a copy that stopped landing (no read-back buffer free, a list not made) would leave
/// every read since then unknown.
const STALE_FRAMES: u64 = 256;

/// Whether a shader read view heap slot `slot` after frame `cutoff`, as far as the copies
/// landed so far say.
pub(crate) fn seen_since(slot: u32, cutoff: u64) -> bool {
    LAST_SEEN
        .get()
        .and_then(|s| s.get(slot as usize))
        .is_some_and(|f| u64::from(f.load(Relaxed)) > cutoff + 1)
}

/// Set once for the process when some view heap's feedback slot holds no feedback buffer (it
/// could not be made, or the slot is not ours): the reads of shaders through that heap are
/// never seen, so nothing may go because it looks unread ([`disable`]).
static DISABLED: AtomicBool = AtomicBool::new(false);

/// Turns the eviction by feedback off for the rest of the process ([`DISABLED`]), with one
/// warning; the slots parked so far are made again ([`copy_down`]).
pub(crate) fn disable(why: &str) {
    if !DISABLED.swap(true, Relaxed) {
        tracing::warn!("VICTORY_BINDLESS_FEEDBACK=1: {why}; nothing is let go by the feedback from here on");
    }
}

/// Slots parked now over every view heap (`crate::descriptor::host::TextureQueue::parked`),
/// so that the title's writes take the queue's lock only while some are.
pub(crate) static PARKED: AtomicU64 = AtomicU64::new(0);

/// Whether what the feedback says may be acted on at frame `now`: it was not turned off
/// ([`disable`]), and the newest landed copy is not more than [`STALE_FRAMES`] old.
pub(crate) fn live(now: u64) -> bool {
    !DISABLED.load(Relaxed) && now.saturating_sub(LANDED.load(Relaxed)) <= STALE_FRAMES
}

/// Whether the feedback has watched every frame since `cutoff` up to about frame `now`: a
/// slot it never found read since then was not read.
pub(crate) fn covers(cutoff: u64, now: u64) -> bool {
    let from = COVERED_FROM.load(Relaxed);
    from != 0 && from <= cutoff && live(now)
}

struct Back {
    buffer: ID3D12Resource,
    data: usize,
    /// The value of [`State::fence`] the list that copied into it signals: 0 free.
    value: u64,
    /// The frame the copy was recorded in.
    frame: u64,
}

struct State {
    buffer: ID3D12Resource,
    zeros: ID3D12Resource,
    slots: u32,
    backs: Vec<Back>,
    /// Allocators and lists, each with the fence value its last run signals (0: never sent).
    lists: Vec<(ID3D12CommandAllocator, ID3D12GraphicsCommandList, u64)>,
    /// The frame of the last copy recorded (0: none).
    last: u64,
    fence: ID3D12Fence,
    /// The last value signalled on `fence`.
    value: u64,
}

// SAFETY: D3D12 objects (free-threaded) and persistent mappings, used under the lock.
unsafe impl Send for State {}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// The feedback buffer, made on the first ask (with `slots` dwords: the view heap's slots up
/// to and with the null slot); `None` without the switch or if it could not be made.
fn buffer(slots: u32) -> Option<ID3D12Resource> {
    if !on() {
        return None;
    }
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = guard.as_ref() {
        return (s.slots >= slots).then(|| s.buffer.clone());
    }
    let host = crate::host::host()?;
    let bytes = u64::from(slots) * 4;
    let buffer = host.uav_buffer_now(bytes)?;
    crate::host::name(&buffer, || "bindless feedback".into());
    let (zeros, data) = host.upload_buffer(bytes)?;
    // SAFETY: the upload buffer's mapping, `bytes` long.
    unsafe { std::ptr::write_bytes(data, 0, bytes as usize) };
    crate::host::name(&zeros, || "bindless feedback zeros".into());
    let mut backs = Vec::new();
    for _ in 0..3 {
        let (b, d) = host.shared_buffer_now(bytes)?;
        crate::host::name(&b, || "bindless feedback read-back".into());
        backs.push(Back { buffer: b, data: d as usize, value: 0, frame: 0 });
    }
    // SAFETY: plain object creation.
    let fence: ID3D12Fence = match unsafe { host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) } {
        Ok(f) => f,
        Err(e) => {
            tracing::warn!(error = %e, "VICTORY_BINDLESS_FEEDBACK=1: no fence for the copies");
            return None;
        }
    };
    let _ = LAST_SEEN.set((0..slots).map(|_| AtomicU32::new(0)).collect());
    tracing::info!(
        slots,
        every = every(),
        idle_s = idle_ms() / 1000,
        "VICTORY_BINDLESS_FEEDBACK=1: shaders note the textures they take from the view heap"
    );
    *guard = Some(State { buffer: buffer.clone(), zeros, slots, backs, lists: Vec::new(), last: 0, fence, value: 0 });
    Some(buffer)
}

/// For a view heap just made null (`HostHeap::new`): writes the feedback buffer's view into
/// slot `slot` at `at` (a raw UAV over all of it). Whether it did; if it did not, the slot
/// holds a null raw UAV (shaders translated with the switch store through it all the same,
/// and a store through a null view is dropped).
pub(crate) fn install(at: D3D12_CPU_DESCRIPTOR_HANDLE, slot: u32) -> bool {
    let Some(host) = crate::host::host() else {
        return false;
    };
    // One dword per slot up to and with the null slot.
    let slots = slot + 2;
    let buffer = buffer(slots);
    let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV { NumElements: slots, Flags: D3D12_BUFFER_UAV_FLAG_RAW, ..Default::default() },
        },
    };
    // SAFETY: a slot of a live view heap; a live buffer of at least `slots` dwords, or a null
    // resource, which is allowed with a desc.
    unsafe { host.device.CreateUnorderedAccessView(buffer.as_ref(), None, Some(&desc), at) };
    if buffer.is_none() {
        // Reads through this heap are never seen: nothing may look unread.
        disable("a view heap has no feedback buffer");
    }
    buffer.is_some()
}

/// At each submission, under the submission lock (`crate::host`): lands the copies the card
/// has run (the parked slots found read are unparked), and every [`every`] frames sends the
/// list that copies the buffer down and clears it, on the queue now, ahead of the
/// submission's own lists. Nothing without the switch or before a view heap was made.
pub(crate) fn copy_down() {
    if !on() {
        return;
    }
    let Some(host) = crate::host::host() else {
        return;
    };
    let frame = crate::frame::current();
    // What the feedback says may not be acted on (turned off, or no copy landed lately): the
    // slots parked so far are made again, since shaders may read them and the feedback would
    // not say so. Once, as nothing is parked meanwhile (`live` keeps the texture pass from
    // parking, `covers` the eviction).
    if PARKED.load(Relaxed) != 0 && !live(frame) {
        let n = crate::descriptor::unpark_all();
        if n > 0 {
            tracing::warn!(slots = n, "bindless feedback: not live; the parked slots are made again");
        }
        STATS[2].fetch_add(n, Relaxed);
    }
    let mut seen_now: Vec<u32> = Vec::new();
    let landed_before = STATS[0].load(Relaxed);
    {
        let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(state) = guard.as_mut() else {
            return;
        };
        // SAFETY: a plain query of our own fence.
        let completed = unsafe { state.fence.GetCompletedValue() };
        // (`u64::MAX`: the device is gone; nothing it wrote is read.)
        if completed == u64::MAX {
            return;
        }
        land(state, completed, &mut seen_now);
        if let Some((list, back, at)) = record(host, state, frame, completed) {
            state.value += 1;
            let value = state.value;
            // SAFETY: a closed list of ours; the fence is ours.
            let signalled = unsafe {
                host.queue().ExecuteCommandLists(&[Some(list)]);
                host.queue().Signal(&state.fence, value)
            };
            match signalled {
                Ok(()) => {
                    state.backs[back].value = value;
                    state.lists[at].2 = value;
                }
                // Never read: the read-back stays free; the list is never reused (its run
                // is not known to be over).
                Err(e) => {
                    tracing::warn!(error = %e, "bindless feedback: the copy could not be followed by a signal");
                    state.lists[at].2 = u64::MAX;
                }
            }
        }
    }
    if !seen_now.is_empty() {
        let n = crate::descriptor::unpark_seen(&seen_now);
        STATS[2].fetch_add(n, Relaxed);
    }
    // A line every 256 copies landed (about every 1,000 frames): what the
    // feedback found and did so far. (skornuta's tree put these in its
    // memory table, which this one does not have.)
    let landed = STATS[0].load(Relaxed);
    if landed / 256 > landed_before / 256 {
        tracing::info!(
            copies = landed,
            slots_found_read = STATS[1].load(Relaxed),
            unparked = STATS[2].load(Relaxed),
            parked_by_the_queue = STATS[3].load(Relaxed),
            parked_now = crate::descriptor::parked(),
            "bindless feedback"
        );
    }
}

/// The copies the card has run: each slot found read gets the copy's frame and goes into
/// `seen`.
fn land(state: &mut State, completed: u64, seen: &mut Vec<u32>) {
    let Some(last) = LAST_SEEN.get() else { return };
    let slots = (state.slots as usize).min(last.len());
    for back in state.backs.iter_mut().filter(|b| b.value != 0 && b.value <= completed) {
        // SAFETY: the read-back buffer's mapping, at least `slots` dwords, written by a list
        // that has run.
        let words = unsafe { std::slice::from_raw_parts(back.data as *const u32, slots) };
        let stamp = (back.frame + 1).min(u64::from(u32::MAX)) as u32;
        let before = seen.len();
        read_slots(words, seen);
        let found = (seen.len() - before) as u64;
        for &slot in &seen[before..] {
            last[slot as usize].fetch_max(stamp, Relaxed);
        }
        STATS[0].fetch_add(1, Relaxed);
        STATS[1].fetch_add(found, Relaxed);
        if COVERED_FROM.load(Relaxed) == 0 {
            COVERED_FROM.store(back.frame.max(1), Relaxed);
        }
        LANDED.fetch_max(back.frame, Relaxed);
        back.value = 0;
    }
}

/// The slots (indices into `words`) whose dword is not 0, in order, pushed onto `out`. Two
/// dwords at a time: most of the buffer is zeros, and a pair of them is passed over at once.
fn read_slots(words: &[u32], out: &mut Vec<u32>) {
    let pairs = words.chunks_exact(2);
    let tail = pairs.remainder();
    for (pair, two) in pairs.enumerate() {
        if two[0] | two[1] == 0 {
            continue;
        }
        for (k, &word) in two.iter().enumerate() {
            if word != 0 {
                out.push((2 * pair + k) as u32);
            }
        }
    }
    if let [word] = tail
        && *word != 0
    {
        out.push((words.len() - 1) as u32);
    }
}

/// The copy list if one is due and a read-back buffer is free: the list, the read-back's
/// index and the list's.
fn record(
    host: &crate::host::Host,
    state: &mut State,
    frame: u64,
    completed: u64,
) -> Option<(ID3D12CommandList, usize, usize)> {
    if state.last != 0 && frame < state.last + every() {
        return None;
    }
    let back = state.backs.iter().position(|b| b.value == 0)?;
    let at = match state.lists.iter().position(|l| l.2 <= completed) {
        Some(at) => at,
        None => {
            // SAFETY: plain object creation.
            let made: windows::core::Result<(ID3D12CommandAllocator, ID3D12GraphicsCommandList)> = unsafe {
                (|| {
                    let allocator: ID3D12CommandAllocator =
                        host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
                    let list: ID3D12GraphicsCommandList =
                        host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
                    list.Close()?;
                    Ok((allocator, list))
                })()
            };
            match made {
                Ok((a, l)) => {
                    state.lists.push((a, l, 0));
                    state.lists.len() - 1
                }
                Err(e) => {
                    tracing::warn!(error = %e, "bindless feedback: no list for the copy");
                    return None;
                }
            }
        }
    };
    let bytes = u64::from(state.slots) * 4;
    let (allocator, list, _) = &state.lists[at];
    let (b, rb, z) = (&state.buffer, &state.backs[back].buffer, &state.zeros);
    let t = crate::host::transition;
    let (common, source, dest) =
        (D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST);
    // SAFETY: the allocator's last list has run; live buffers of `bytes` bytes.
    let recorded = unsafe {
        (|| -> windows::core::Result<()> {
            allocator.Reset()?;
            list.Reset(allocator, None)?;
            list.ResourceBarrier(&[t(b, common, source)]);
            list.CopyBufferRegion(rb, 0, b, 0, bytes);
            list.ResourceBarrier(&[t(b, source, dest)]);
            list.CopyBufferRegion(b, 0, z, 0, bytes);
            list.ResourceBarrier(&[t(b, dest, common)]);
            list.Close()
        })()
    };
    if let Err(e) = recorded {
        tracing::warn!(error = %e, "bindless feedback: the copy could not be recorded");
        return None;
    }
    let out = list.cast().ok()?;
    state.backs[back].frame = frame;
    state.last = frame;
    Some((out, back, at))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A slot read at frame 100 is seen since frame 99, not since frame 100; coverage starts at
    /// the first landed copy, and ends when copies stop landing.
    #[test]
    fn seen_since_and_covers_go_by_the_copies_frames() {
        let _ = LAST_SEEN.set((0..8).map(|_| AtomicU32::new(0)).collect());
        let last = LAST_SEEN.get().unwrap();
        last[3].store(101, Relaxed);
        assert!(seen_since(3, 99));
        assert!(!seen_since(3, 100));
        assert!(!seen_since(4, 0), "never read");
        assert!(!seen_since(1_000_000, 0), "past the heap");
        assert!(!covers(500, 500), "nothing landed yet");
        COVERED_FROM.store(200, Relaxed);
        LANDED.store(900, Relaxed);
        assert!(covers(200, 900) && covers(900, 900));
        assert!(!covers(150, 900), "not watched since 150");
        assert!(!covers(900, 900 + STALE_FRAMES + 1), "no copy landed lately");
        assert!(!live(900 + STALE_FRAMES + 1));
        // A heap without the buffer turns it off for good.
        disable("a test");
        assert!(!covers(200, 900) && !live(900), "off once a heap has no buffer");
        DISABLED.store(false, Relaxed);
        COVERED_FROM.store(0, Relaxed);
        LANDED.store(0, Relaxed);
    }

    /// The scan two dwords at a time finds what one at a time finds, at any length.
    #[test]
    fn the_scan_finds_every_slot_read() {
        let naive = |words: &[u32]| -> Vec<u32> {
            words.iter().enumerate().filter(|(_, w)| **w != 0).map(|(i, _)| i as u32).collect()
        };
        let mut x = 0x2545_f491u32;
        for len in 0..70 {
            for density in [0u32, 1, 4, 16] {
                let words: Vec<u32> = (0..len)
                    .map(|_| {
                        x ^= x << 13;
                        x ^= x >> 17;
                        x ^= x << 5;
                        u32::from(density != 0 && x % 16 < density)
                    })
                    .collect();
                let mut found = vec![7];
                read_slots(&words, &mut found);
                assert_eq!(found[1..], naive(&words)[..], "length {len}, {words:?}");
            }
        }
        let mut all = Vec::new();
        read_slots(&[1, 0, 0, 1, 1], &mut all);
        assert_eq!(all, [0, 3, 4]);
    }

    /// Off by default: without the switch nothing of this runs.
    #[test]
    fn off_by_default() {
        if std::env::var_os("VICTORY_BINDLESS_FEEDBACK").is_none() {
            assert!(!on());
            assert!(buffer(16).is_none());
        }
    }
}
