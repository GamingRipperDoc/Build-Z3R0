//! The dynamic slots of the view heap that one list holds, for the tables and
//! root views it makes afresh: taken as it records, given back together when
//! it has run, is reset or let go.
//!
//! Slots are taken [`ROOM`] at a time and handed out from there. A frame makes
//! some 10,000 tables of 5 to 8 slots in 30 to 70 lists on many threads; each
//! took its slots, and gave them back, under the heap's one lock.

use std::ops::Range;

use super::host::{HostHeap, Released};
use crate::host::slot_stats;

/// How many slots a list takes at once, while at least half of the heap's are
/// free. (Of 852,000 a frame uses 50,000 to 80,000.)
/// shortcut: a table of more slots than are free then (426,000) could have had
/// them but for the rooms; the largest seen have a few hundred.
const ROOM: u32 = 256;

#[derive(Default)]
pub(crate) struct ListSlots {
    /// Title heap, host heap ([`HostHeap::id`]), first, count.
    held: Vec<(usize, u64, u32, u32)>,
    /// The heap (both, as above) and what is left of the room taken last, the
    /// end of one of `held`.
    room: (usize, u64, Range<u32>),
    /// What was left of rooms before it, as `held`: no list ever named these.
    unused: Vec<(usize, u64, u32, u32)>,
    /// For [`slot_stats`]: how many are held, where the list is (0: not
    /// submitted yet, 1: submitted, 2: sent to the card), and when it took its
    /// first.
    count: u32,
    stage: u8,
    since: Option<std::time::Instant>,
}

impl ListSlots {
    /// `n` consecutive slots of `host`, the host heap behind the title's heap
    /// at `heap`: the first's index. Waited for if there are none; `None` if
    /// there still are none then.
    pub(crate) fn take(&mut self, heap: usize, host: &HostHeap, n: u32) -> Option<u32> {
        let (of, id, room) = &mut self.room;
        if (*of, *id) == (heap, host.id()) && room.len() >= n as usize {
            let first = room.start;
            room.start += n;
            return Some(first);
        }
        // (A big table that does not fit takes its own and leaves the room as it is.)
        let whole = if n <= ROOM / 4 { host.dynamic_if_roomy(ROOM) } else { None };
        let (first, count) = match whole {
            Some(first) => {
                self.leave_room();
                self.room = (heap, host.id(), first + n..first + ROOM);
                (first, ROOM)
            }
            None => (host.dynamic(n).or_else(|| crate::host::wait_for_slots(|| host.dynamic(n)))?, n),
        };
        self.held.push((heap, host.id(), first, count));
        self.since.get_or_insert_with(std::time::Instant::now);
        self.count += count;
        slot_stats::held(self.stage, i64::from(count));
        Some(first)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    /// The list is at `stage` now (1: submitted, 2: sent to the card).
    pub(crate) fn at(&mut self, stage: u8) {
        if self.count > 0 {
            slot_stats::held(self.stage, -i64::from(self.count));
            slot_stats::held(stage, i64::from(self.count));
        }
        self.stage = stage;
    }

    /// Nothing more comes from the room: what is left of it is `unused`.
    fn leave_room(&mut self) {
        let (heap, id, room) = std::mem::take(&mut self.room);
        if room.is_empty() {
            return;
        }
        let whole = self.held.iter_mut().rev().find(|h| (h.0, h.1, h.2 + h.3) == (heap, id, room.end));
        if let Some(whole) = whole {
            whole.3 -= room.len() as u32;
            self.unused.push((heap, id, room.start, room.len() as u32));
        }
    }

    /// Gives all of them back; `how` is for those the list named.
    pub(crate) fn give_back(&mut self, how: Released) {
        self.leave_room();
        super::release_dynamic(&self.held, how);
        super::release_dynamic(&self.unused, Released::OwnerGone);
        self.held.clear();
        self.unused.clear();
        let count = std::mem::take(&mut self.count);
        let since = self.since.take();
        if count > 0 {
            slot_stats::held(self.stage, -i64::from(count));
            slot_stats::back(count, since.map_or(0, |s| s.elapsed().as_millis() as u64));
        }
    }

    /// As if the list held four slots of a heap that is gone.
    #[cfg(test)]
    pub(crate) fn hold_some(&mut self) {
        self.held.push((usize::MAX, u64::MAX, 7, 4));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tables come from one room until it is used up, a big one from outside
    /// it if it does not fit, and none share a slot, also between lists; what is left of a room
    /// is not used once it was given back.
    #[test]
    fn tables_share_a_room_and_no_slot() {
        let Some(heap) = HostHeap::new(false, 4) else {
            return;
        };
        let (mut one, mut two) = (ListSlots::default(), ListSlots::default());
        let mut taken = std::collections::HashSet::new();
        for i in 0..200 {
            let (list, n) = (if i % 3 == 0 { &mut two } else { &mut one }, [1, 5, 13, 64, 65, 300][i % 6]);
            let first = list.take(1, &heap, n).unwrap();
            assert!((first..first + n).all(|slot| taken.insert(slot)), "{i}");
            let held = |slot: u32| list.held.iter().any(|h| (h.2..h.2 + h.3).contains(&slot));
            assert!(held(first) && held(first + n - 1));
        }
        let rooms = |list: &ListSlots| list.held.iter().filter(|h| h.3 <= ROOM).count();
        // (200 tables, 5,000 slots in rooms.)
        assert!(rooms(&one) + rooms(&two) <= 24, "{} and {}", rooms(&one), rooms(&two));
        // What was left of a room is told apart, and all of it is still held.
        assert!(!one.room.2.is_empty() && !one.unused.is_empty());
        let slots = |of: &[(usize, u64, u32, u32)]| of.iter().map(|h| h.3).sum::<u32>();
        assert_eq!(slots(&one.held) + slots(&one.unused), one.count);
        assert!(one.unused.iter().flat_map(|h| h.2..h.2 + h.3).all(|slot| !taken.contains(&slot)));
        // (Heap 1 is none of the title's: nothing really goes back.)
        one.give_back(Released::OwnerGone);
        assert!(one.is_empty() && one.count == 0 && one.room.2.is_empty());
        let first = one.take(1, &heap, 1).unwrap();
        assert!(taken.insert(first), "a room of its own again");
        // Another heap's table never comes from this one's room.
        let Some(other) = HostHeap::new(false, 4) else {
            return;
        };
        one.take(1, &other, 1).unwrap();
        assert_eq!(one.held.last().unwrap().1, other.id());
    }

    /// With less than half of the slots free a table takes its own only.
    #[test]
    fn little_room_is_shared_out_by_the_table() {
        let Some(heap) = HostHeap::new(false, 4) else {
            return;
        };
        let _most = heap.dynamic(heap.dynamic_count() / 2 + 1).unwrap();
        let mut list = ListSlots::default();
        list.take(1, &heap, 3).unwrap();
        assert_eq!((list.held.len(), list.held[0].3, list.room.2.len()), (1, 3, 0));
    }
}
