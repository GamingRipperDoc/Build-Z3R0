//! The title's ray-tracing structure memory, observed (`VICTORY_HW_RT_TITLE_MEMORY=observe` with
//! `VICTORY_HW_RT=1`): hooks on the title's two structure-memory functions (the one that takes a
//! block, the one that gives memory back) record what the title holds, and `hwrt.rs` counts how
//! many of the structures it lets go or finds missing the title still held. Nothing here changes
//! any structure's life: the hooks run the title's own functions and return their results.
//!
//! After larp's hooks of the same two functions (see PROVENANCE.md).

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};

/// The title's block function as it was (a relay), stored by the detour before its entry changes.
static BLOCK_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
/// The title's free function as it was.
static FREE_ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// Where the detour stores the block and the free function as they were, for [`block_hook`] and
/// [`free_hook`].
///
/// # Safety
/// For the one detour of the two functions only: it stores each original before the entry that
/// leads to its hook is written, and nothing stores into them after.
pub unsafe fn originals() -> [&'static AtomicUsize; 2] {
    [&BLOCK_ORIGINAL, &FREE_ORIGINAL]
}
/// Set by [`arm`] once both hooks are in.
static ARMED: AtomicBool = AtomicBool::new(false);

/// The most freed addresses remembered; the oldest go first.
const ENDED_CAP: usize = 65_536;

/// `VICTORY_HW_RT_TITLE_MEMORY`'s value when hardware ray tracing is asked for (`None` when unset,
/// `0`, or without `VICTORY_HW_RT=1`). This build does `observe` only.
pub fn asked() -> Option<String> {
    let v = std::env::var("VICTORY_HW_RT_TITLE_MEMORY").ok().filter(|v| !v.is_empty() && v != "0")?;
    crate::hwrt::requested().then_some(v)
}

/// Both hooks are in: from now on they record.
pub fn arm() {
    ARMED.store(true, Ordering::Release);
}

pub(crate) fn armed() -> bool {
    ARMED.load(Ordering::Acquire)
}

/// What the observer knows of an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    /// Built or copied into inside a clean recorded block, not freed.
    Held,
    /// Its structure was freed by the title.
    Ended,
    /// The observer cannot tell whether the title still owns it.
    Uncertain,
    /// None of these.
    Other,
}

/// What a class is counted for in `hwrt.rs`.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Kind {
    /// Let go by the idle sweep.
    Idle,
    /// Let go for the memory budget.
    Budget,
    /// Named by a sampled top level and missing, at lookup.
    Missing,
    /// Picked to be rebuilt, at lookup.
    Rebuilt,
}

#[derive(Default, Debug, Clone, Copy)]
pub(crate) struct Counts {
    blocks_made: u64,
    stale: u64,
    ambiguous_replaced: u64,
    /// Held or uncertain addresses a free ended (any kind of free).
    frees_ended: u64,
    base_frees: u64,
    range_frees_unheld: u64,
    other_frees: u64,
    /// Of `other_frees`, those that ended an address outside every block.
    other_frees_ended: u64,
    claims: u64,
    outside: u64,
    outside_rehydrate: u64,
    expired: u64,
    /// [kind][class], kinds and classes in their declared order.
    classed: [[u64; 4]; 4],
}

/// The observer's state: the title's blocks and what it built in them.
#[derive(Default)]
pub(crate) struct Tm {
    /// Base, then length and whether its base was freed (`ambiguous`).
    blocks: BTreeMap<u64, (u64, bool)>,
    held: BTreeSet<u64>,
    uncertain: BTreeSet<u64>,
    /// Freed addresses, with the turn they were freed at; the turns in order, oldest first (a turn
    /// whose address was freed again or claimed since no longer matches and is skipped).
    ended: HashMap<u64, u64>,
    ended_order: VecDeque<(u64, u64)>,
    turn: u64,
    n: Counts,
}

impl Tm {
    fn end(&mut self, at: u64) {
        self.held.remove(&at);
        self.uncertain.remove(&at);
        self.turn += 1;
        self.ended.insert(at, self.turn);
        self.ended_order.push_back((self.turn, at));
        while self.ended.len() > ENDED_CAP {
            let Some((turn, at)) = self.ended_order.pop_front() else { break };
            if self.ended.get(&at) == Some(&turn) {
                self.ended.remove(&at);
                self.n.expired += 1;
            }
        }
        // Turns of addresses no longer ended pile up only as fast as claims; keep the queue bounded.
        if self.ended_order.len() > 2 * ENDED_CAP {
            let ended = &self.ended;
            self.ended_order.retain(|(turn, at)| ended.get(at) == Some(turn));
        }
    }

    /// The recorded block holding `at`: (base, length, ambiguous).
    fn block_of(&self, at: u64) -> Option<(u64, u64, bool)> {
        let (&base, &(len, ambiguous)) = self.blocks.range(..=at).next_back()?;
        (at < base.saturating_add(len)).then_some((base, len, ambiguous))
    }

    /// The title took the block `[at, at + size)`.
    pub(crate) fn block(&mut self, at: u64, size: u64) {
        // (An empty one covers nothing: it must not take the place of a block that starts there.)
        if size == 0 {
            return;
        }
        let end = at.saturating_add(size);
        // Its memory handed out again: whatever was there ended, inside a recorded block or not.
        let inside: Vec<u64> = self.held.range(at..end).chain(self.uncertain.range(at..end)).copied().collect();
        for a in inside {
            self.end(a);
        }
        // Blocks never overlap (each one made takes out those it covers; a free only marks one
        // ambiguous in place), so only the one below `at` can reach into the new block, besides
        // those that start inside it.
        let below = self.blocks.range(..at).next_back().filter(|&(&base, &(len, _))| base.saturating_add(len) > at);
        let over: Vec<(u64, u64, bool)> = below
            .into_iter()
            .chain(self.blocks.range(at..end))
            .map(|(&base, &(len, ambiguous))| (base, len, ambiguous))
            .collect();
        for (base, len, ambiguous) in over {
            self.blocks.remove(&base);
            if ambiguous {
                self.n.ambiguous_replaced += 1;
            } else {
                self.n.stale += 1;
            }
            // Outside the new block, a later structure may lie there: no longer held for sure.
            let rest: Vec<u64> = self.held.range(base..base.saturating_add(len)).copied().collect();
            for a in rest {
                self.held.remove(&a);
                self.uncertain.insert(a);
            }
        }
        self.blocks.insert(at, (size, false));
        self.n.blocks_made += 1;
    }

    /// The title gives back the memory at `at`.
    pub(crate) fn free(&mut self, at: u64) {
        let was = self.held.contains(&at) || self.uncertain.contains(&at);
        if was {
            self.end(at);
            self.n.frees_ended += 1;
        }
        match self.block_of(at) {
            Some((base, len, _)) if base == at => {
                // A whole block or the arena's range at offset 0: the observer cannot tell.
                self.blocks.insert(base, (len, true));
                let rest: Vec<u64> = self.held.range(base..base.saturating_add(len)).copied().collect();
                for a in rest {
                    self.held.remove(&a);
                    self.uncertain.insert(a);
                }
                self.n.base_frees += 1;
            }
            Some(_) => {
                if !was {
                    self.n.range_frees_unheld += 1;
                }
            }
            None => {
                self.n.other_frees += 1;
                if was {
                    self.n.other_frees_ended += 1;
                }
            }
        }
    }

    /// The title recorded a structure at `dest` (a build, a copy, or a rehydrate).
    pub(crate) fn claim(&mut self, dest: u64, rehydrate: bool) {
        // A new structure there ends any older lifetime.
        self.ended.remove(&dest);
        self.uncertain.remove(&dest);
        self.n.claims += 1;
        match self.block_of(dest) {
            Some((_, _, false)) => {
                self.held.insert(dest);
            }
            Some((_, _, true)) => {
                self.held.remove(&dest);
                self.uncertain.insert(dest);
            }
            None if rehydrate => self.n.outside_rehydrate += 1,
            None => self.n.outside += 1,
        }
    }

    pub(crate) fn class(&self, at: u64) -> Class {
        if self.held.contains(&at) {
            Class::Held
        } else if self.uncertain.contains(&at) {
            Class::Uncertain
        } else if self.ended.contains_key(&at) {
            Class::Ended
        } else {
            Class::Other
        }
    }

    /// Classes `at` and counts it for `kind`.
    pub(crate) fn note(&mut self, kind: Kind, at: u64) {
        let class = self.class(at);
        self.n.classed[kind as usize][class as usize] += 1;
    }

    /// The log line's text.
    fn line(&self) -> String {
        let mb = |b: u64| b >> 20;
        let (mut clean, mut clean_bytes, mut largest, mut ambiguous, mut ambiguous_bytes) = (0, 0, 0, 0, 0);
        for &(len, amb) in self.blocks.values() {
            if amb {
                ambiguous += 1;
                ambiguous_bytes += len;
            } else {
                clean += 1;
                clean_bytes += len;
                largest = largest.max(len);
            }
        }
        let n = &self.n;
        let c = |k: Kind| {
            let [h, e, u, o] = n.classed[k as usize];
            format!("held {h}, ended {e}, uncertain {u}, other {o}")
        };
        format!(
            "blocks {clean} clean ({} MB, largest {} MB), {ambiguous} ambiguous ({} MB); frees: {} ended a held or \
             uncertain address, {} at a block's base, {} in a block unheld, {} elsewhere ({} of them ended an \
             address outside every block); held {}, uncertain {}, ended {} (expired {}); claims {} ({} outside, {} \
             rehydrates outside); evicted idle: {}; evicted for the budget: {}; missing at lookup: {}; rebuilt at \
             lookup: {}; blocks made {}, stale {}, ambiguous replaced {} (evictions when a title resource or its \
             memory is let go are not classed)",
            mb(clean_bytes),
            mb(largest),
            mb(ambiguous_bytes),
            n.frees_ended,
            n.base_frees,
            n.range_frees_unheld,
            n.other_frees,
            n.other_frees_ended,
            self.held.len(),
            self.uncertain.len(),
            self.ended.len(),
            n.expired,
            n.claims,
            n.outside,
            n.outside_rehydrate,
            c(Kind::Idle),
            c(Kind::Budget),
            c(Kind::Missing),
            c(Kind::Rebuilt),
            n.blocks_made,
            n.stale,
            n.ambiguous_replaced,
        )
    }
}

static TM: LazyLock<Mutex<Tm>> = LazyLock::new(Mutex::default);

fn tm() -> MutexGuard<'static, Tm> {
    TM.lock().unwrap_or_else(|e| e.into_inner())
}

/// The state, when armed, for `hwrt.rs` to class under its own lock (`as_map` or `recipes`, then
/// this one; it takes no lock while held).
pub(crate) fn lock() -> Option<MutexGuard<'static, Tm>> {
    armed().then(tm)
}

/// Whether a copy in this mode (`D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE`) leaves a structure at its
/// destination: clone, compact and deserialize do; serialized bytes and a tool's decoding are plain data.
pub(crate) fn copy_makes_a_structure(mode: u32) -> bool {
    matches!(mode, 0 | 1 | 4)
}

/// The title recorded a structure at `dest`.
pub(crate) fn claim(dest: u64, rehydrate: bool) {
    if dest != 0 && armed() {
        tm().claim(dest, rehydrate);
    }
}

/// [`claim`] for a batch: one look at the switch for all of it.
pub(crate) fn claim_batch(dests: impl IntoIterator<Item = u64>, rehydrate: bool) {
    if armed() {
        for dest in dests.into_iter().filter(|&d| d != 0) {
            tm().claim(dest, rehydrate);
        }
    }
}

/// The log line, when armed.
pub(crate) fn line() -> Option<String> {
    lock().map(|tm| tm.line())
}

/// In place of the title's block function: the title's own result, recorded.
///
/// # Safety
/// Called only by the title, through the entry the detour wrote after storing the original
/// ([`originals`]).
pub unsafe extern "system" fn block_hook(size: u64) -> u64 {
    // SAFETY: stored by the detour before the entry leading here was written (the caller's
    // promise); the relay runs the title's function, with this signature.
    let was: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(BLOCK_ORIGINAL.load(Ordering::Acquire)) };
    let at = was(size);
    if at != 0 && armed() {
        tm().block(at, size);
    }
    at
}

/// In place of the title's free function: recorded, then the title's own function.
///
/// # Safety
/// As for [`block_hook`].
pub unsafe extern "system" fn free_hook(at: u64) -> u64 {
    if at != 0 && armed() {
        tm().free(at);
    }
    // SAFETY: as in `block_hook`.
    let was: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(FREE_ORIGINAL.load(Ordering::Acquire)) };
    was(at)
}

#[cfg(test)]
mod tests {
    use super::{Class, Kind, Tm};

    fn tm() -> Tm {
        Tm::default()
    }

    #[test]
    fn a_claim_inside_a_block_is_held_and_outside_is_counted() {
        let mut t = tm();
        t.block(0x1000, 0x3000);
        t.claim(0x1800, false);
        t.claim(0x9000, false);
        t.claim(0xA000, true);
        assert_eq!((t.class(0x1800), t.class(0x9000)), (Class::Held, Class::Other));
        assert_eq!((t.n.claims, t.n.outside, t.n.outside_rehydrate, t.n.blocks_made), (3, 1, 1, 1));
    }

    #[test]
    fn an_empty_block_leaves_the_one_there_as_it_was() {
        let mut t = tm();
        t.block(0x1000, 0x3000);
        t.claim(0x1800, false);
        t.block(0x1000, 0);
        t.block(0x1400, 0);
        assert_eq!(t.blocks.get(&0x1000), Some(&(0x3000, false)));
        t.claim(0x2000, false);
        assert_eq!((t.class(0x1800), t.class(0x2000)), (Class::Held, Class::Held));
        assert_eq!((t.n.blocks_made, t.n.stale, t.n.outside), (1, 0, 0));
    }

    #[test]
    fn only_a_copy_that_leaves_a_structure_claims_its_place() {
        assert_eq!([0, 1, 2, 3, 4].map(super::copy_makes_a_structure), [true, true, false, false, true]);
    }

    #[test]
    fn a_stale_block_ends_what_the_new_one_covers_and_doubts_the_rest() {
        let mut t = tm();
        t.block(0x1000, 0x3000);
        t.claim(0x1800, false);
        t.claim(0x3000, false);
        t.block(0x1000, 0x1000);
        assert_eq!((t.class(0x1800), t.class(0x3000)), (Class::Ended, Class::Uncertain));
        assert_eq!((t.n.stale, t.n.ambiguous_replaced), (1, 0));
    }

    #[test]
    fn a_base_free_keeps_the_block_ambiguous_and_doubts_its_siblings() {
        let mut t = tm();
        t.block(0x1000, 0x3000);
        t.claim(0x1000, false);
        t.claim(0x2000, false);
        t.free(0x1000);
        assert_eq!((t.class(0x1000), t.class(0x2000)), (Class::Ended, Class::Uncertain));
        assert_eq!(t.blocks.get(&0x1000), Some(&(0x3000, true)));
        // A later claim inside it is uncertain, neither held nor outside.
        t.claim(0x2800, false);
        assert_eq!(t.class(0x2800), Class::Uncertain);
        assert_eq!((t.n.base_frees, t.n.outside), (1, 0));
        // Its sibling's eviction is classed uncertain.
        t.note(Kind::Idle, 0x2000);
        assert_eq!(t.n.classed[Kind::Idle as usize], [0, 0, 1, 0]);
        // The log's block totals count it apart.
        assert!(t.line().starts_with("blocks 0 clean (0 MB, largest 0 MB), 1 ambiguous"));
    }

    #[test]
    fn a_whole_block_freed_then_reused_by_streaming_is_not_held() {
        let mut t = tm();
        t.block(0x1000, 0x3000);
        t.free(0x1000);
        t.claim(0x1000, true);
        assert_eq!(t.class(0x1000), Class::Uncertain);
        t.block(0x1000, 0x1000);
        assert_eq!(t.class(0x1000), Class::Ended);
        assert_eq!((t.n.ambiguous_replaced, t.n.stale), (1, 0));
    }

    #[test]
    fn a_partial_overlap_leaves_the_tail_uncertain_until_a_block_covers_it() {
        let mut t = tm();
        t.block(0x1000, 0x3000);
        t.free(0x1000);
        t.claim(0x1800, false);
        t.claim(0x3000, true);
        t.block(0x1000, 0x1000);
        assert_eq!((t.class(0x1800), t.class(0x3000)), (Class::Ended, Class::Uncertain));
        // A block over no record still ends the orphan in its range, before any claim.
        t.block(0x3000, 0x1000);
        assert_eq!(t.class(0x3000), Class::Ended);
        assert_eq!(t.n.ambiguous_replaced, 1);
    }

    #[test]
    fn a_free_at_an_orphan_ends_it() {
        let mut t = tm();
        t.block(0x1000, 0x3000);
        t.claim(0x3000, false);
        t.block(0x1000, 0x1000);
        assert_eq!(t.class(0x3000), Class::Uncertain);
        assert_eq!(t.block_of(0x3000), None);
        t.free(0x3000);
        assert_eq!(t.class(0x3000), Class::Ended);
        assert_eq!((t.n.other_frees, t.n.other_frees_ended), (1, 1));
    }

    #[test]
    fn range_and_other_frees() {
        let mut t = tm();
        t.block(0x1000, 0x3000);
        t.claim(0x1800, false);
        t.free(0x1800);
        t.free(0x2000);
        assert_eq!(t.class(0x1800), Class::Ended);
        assert_eq!((t.n.frees_ended, t.n.range_frees_unheld), (1, 1));
        // An uncertain address in a block ends on a range free too.
        t.claim(0x2400, false);
        t.free(0x1000);
        t.free(0x2400);
        assert_eq!(t.class(0x2400), Class::Ended);
        // A free of nothing known changes nothing but its count.
        t.free(0x9000);
        assert_eq!((t.n.other_frees, t.n.other_frees_ended, t.class(0x9000)), (1, 0, Class::Other));
    }

    #[test]
    fn a_new_claim_at_a_freed_address_is_no_longer_ended() {
        let mut t = tm();
        t.block(0x1000, 0x3000);
        // Inside a block.
        t.claim(0x1800, false);
        t.free(0x1800);
        assert_eq!(t.class(0x1800), Class::Ended);
        t.claim(0x1800, false);
        assert_eq!(t.class(0x1800), Class::Held);
        // Outside every block, by a build and by a rehydrate.
        for at in [0x3000, 0x3800] {
            t.claim(at, false);
            t.free(at);
        }
        t.block(0x1000, 0x1000); // the old record goes: 0x3000 and 0x3800 lie outside every block
        assert_eq!((t.class(0x3000), t.class(0x3800)), (Class::Ended, Class::Ended));
        t.claim(0x3000, false);
        t.claim(0x3800, true);
        assert_eq!((t.class(0x3000), t.class(0x3800)), (Class::Other, Class::Other));
        assert_eq!((t.n.outside, t.n.outside_rehydrate), (1, 1));
    }

    #[test]
    fn the_ended_cap_drops_the_oldest() {
        let mut t = tm();
        for at in 0..(super::ENDED_CAP as u64 + 10) {
            t.end(at + 1);
        }
        assert_eq!((t.ended.len(), t.n.expired), (super::ENDED_CAP, 10));
        assert_eq!((t.class(1), t.class(11)), (Class::Other, Class::Ended));
    }
}
