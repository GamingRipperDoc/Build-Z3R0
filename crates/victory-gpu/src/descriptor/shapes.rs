//! The shapes of views of placed memory, by number: one table for all
//! threads, read without a lock.
//!
//! Shapes are only ever added, and keep their number for the run. Every
//! thread used to keep copies of its own (numbers by shape, shapes by
//! number) beside a list and an ordered map behind the views' lock: at the
//! 119,000 shapes of a session with the title's ray tracing 32 MB and 14 MB
//! for each thread that met them. Here a shape is kept once, and its number
//! is found through a table of numbers, hashed by the shape they stand for.

use std::hash::{BuildHasher, BuildHasherDefault, Hasher};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

/// A view of placed memory without its address: whether it is unordered
/// access, the resource description, and the view's words but the two that
/// hold the address (10 and 11).
pub(super) type Shape = (bool, [u32; 14], [u32; 14]);

/// A hasher for [`Shape`]s: eight bytes at a time.
#[derive(Default)]
struct ShapeHasher(u64);

impl Hasher for ShapeHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut word = [0u8; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.0 = (self.0.rotate_left(5) ^ u64::from_le_bytes(word)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        }
    }
}

fn hash(shape: &Shape) -> u64 {
    BuildHasherDefault::<ShapeHasher>::default().hash_one(shape)
}

/// Shapes in one block of [`Shapes`].
pub(super) const BLOCK: usize = 1 << 12;
/// Places in the first table of numbers.
const FIRST: usize = 1 << 12;

/// Up to `BLOCKS` blocks of shapes.
pub(super) struct Shapes<const BLOCKS: usize> {
    /// The shapes in the order of their numbers, in blocks made as they are
    /// reached: none ever moves.
    blocks: [OnceLock<Box<[OnceLock<Shape>]>>; BLOCKS],
    /// The tables of numbers ([`entry`]; 0: free), each twice as long as the
    /// one before it. A thread may still read one that was replaced, so they
    /// stay: all of them together are as long as the last.
    numbers: [OnceLock<Box<[AtomicU32]>>; 24],
    /// Which of `numbers` is in use.
    current: AtomicUsize,
    /// How many shapes there are; held while one is added.
    count: Mutex<usize>,
}

impl<const BLOCKS: usize> Shapes<BLOCKS> {
    pub(super) const fn new() -> Self {
        const { assert!(BLOCKS * BLOCK <= NUMBER as usize) };
        Shapes {
            blocks: [const { OnceLock::new() }; BLOCKS],
            numbers: [const { OnceLock::new() }; 24],
            current: AtomicUsize::new(0),
            count: Mutex::new(0),
        }
    }

    /// The shape numbered `number`, if there is one.
    pub(super) fn get(&self, number: u32) -> Option<&Shape> {
        let number = number as usize;
        self.blocks.get(number / BLOCK)?.get()?[number % BLOCK].get()
    }

    /// The number of `shape`, a new one if it is not there yet; `None` when
    /// the shapes are full.
    pub(super) fn number(&self, shape: &Shape) -> Option<u32> {
        let hash = hash(shape);
        self.find(shape, hash).or_else(|| self.add(shape, hash))
    }

    /// How many there are, and the bytes kept for them.
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    pub(super) fn kept(&self) -> (usize, usize) {
        let blocks = self.blocks.iter().filter(|b| b.get().is_some()).count();
        let numbers: usize = self.numbers.iter().filter_map(|t| t.get()).map(|t| t.len()).sum();
        let count = *self.count.lock().unwrap_or_else(|e| e.into_inner());
        (count, blocks * BLOCK * size_of::<OnceLock<Shape>>() + numbers * size_of::<AtomicU32>())
    }

    /// The number of `shape` in the table in use.
    fn find(&self, shape: &Shape, hash: u64) -> Option<u32> {
        let table = self.numbers[self.current.load(Ordering::Acquire)].get()?;
        // (Never full, so a free place ends the search.)
        for at in places(hash, table.len()) {
            // Acquire: the shape was put down before its number.
            let there = table[at].load(Ordering::Acquire);
            let number = (there & NUMBER).checked_sub(1)?;
            // (The shape itself is read only if the part of the hash is right.)
            if there == entry(hash, number) && self.get(number) == Some(shape) {
                return Some(number);
            }
        }
        None
    }

    /// [`number`](Self::number) of a shape that was not found.
    #[cold]
    fn add(&self, shape: &Shape, hash: u64) -> Option<u32> {
        let mut count = self.count.lock().unwrap_or_else(|e| e.into_inner());
        // Another thread may have added it since, or a longer table be in use.
        if let Some(number) = self.find(shape, hash) {
            return Some(number);
        }
        let number = u32::try_from(*count).ok()?;
        let block = self.blocks.get(*count / BLOCK)?;
        let block = block.get_or_init(|| (0..BLOCK).map(|_| OnceLock::new()).collect());
        block[*count % BLOCK].set(*shape).ok()?;
        *count += 1;
        let current = self.current.load(Ordering::Relaxed);
        match self.numbers[current].get() {
            // At most half full: a search ends after a place or two.
            Some(table) if *count <= table.len() / 2 => put(table, hash, number),
            full => {
                let next = current + usize::from(full.is_some());
                let table: Box<[AtomicU32]> = (0..FIRST << next).map(|_| AtomicU32::new(0)).collect();
                for number in 0..*count as u32 {
                    put(&table, self::hash(self.get(number)?), number);
                }
                self.numbers.get(next)?.set(table).ok()?;
                self.current.store(next, Ordering::Release);
            }
        }
        Some(number)
    }
}

/// The places of a table of `len` (a power of two) in the order a hash
/// takes them. (Its high bits: the ones a multiplication mixes best.)
fn places(hash: u64, len: usize) -> impl Iterator<Item = usize> {
    let first = (hash >> (u64::BITS - len.trailing_zeros())) as usize;
    (0..len).map(move |n| (first + n) & (len - 1))
}

/// The bits of an [`entry`] that hold the number.
const NUMBER: u32 = (1 << 23) - 1;

/// What stands in a table for the shape numbered `number`: one more than the
/// number, under nine bits of its hash that do not place it.
fn entry(hash: u64, number: u32) -> u32 {
    ((hash >> 32) as u32) << NUMBER.count_ones() | (number + 1)
}

/// Puts `number` into the first free place of `hash` in `table`.
fn put(table: &[AtomicU32], hash: u64, number: u32) {
    if let Some(at) = places(hash, table.len()).find(|&at| table[at].load(Ordering::Relaxed) == 0) {
        table[at].store(entry(hash, number), Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `n`th of a kind of shapes that differ as the title's do: in a
    /// word or two of the resource and the view.
    fn shape(n: u32) -> Shape {
        let mut resource = [1, 0, 0, 0, 0x1_0000, 0, 1, 0x10001, 0, 1, 0, 1, 0, 0];
        let mut view = [0x27, 1, 0x1688, 0, 0, 0, 17, 0, 1, 0, 0x16, 0, 0, 0];
        resource[4] += (n / 64) * 0x100;
        view[4] = n % 64;
        (n % 2 == 1, resource, view)
    }

    #[test]
    fn each_shape_keeps_its_number_and_full_is_full() {
        let shapes = Shapes::<5>::new();
        assert_eq!((shapes.get(0), shapes.kept()), (None, (0, 0)));
        let all = 5 * BLOCK as u32;
        for n in 0..all {
            assert_eq!(shapes.number(&shape(n)), Some(n));
            assert_eq!(shapes.number(&shape(n / 2)), Some(n / 2), "found, not added again");
        }
        for n in 0..all {
            assert_eq!(shapes.number(&shape(n)), Some(n), "through every longer table");
            assert_eq!(shapes.get(n), Some(&shape(n)));
        }
        assert_eq!(shapes.number(&shape(all)), None, "no room");
        assert_eq!(shapes.number(&shape(7)), Some(7), "those there are still found");
        assert_eq!((shapes.get(all), shapes.get(u32::MAX)), (None, None));
        let (count, bytes) = shapes.kept();
        assert_eq!(count, all as usize);
        assert!(bytes < count * 160, "{bytes} bytes");
    }

    /// Shapes of one hash are told apart by the shapes themselves.
    #[test]
    fn shapes_of_one_hash_stay_apart() {
        let shapes = Shapes::<1>::new();
        // (With the first comes the table, made with the shape's own hash.)
        assert_eq!(shapes.number(&shape(0)), Some(0));
        for n in 1..100 {
            assert_eq!(shapes.add(&shape(n), u64::MAX), Some(n), "at the table's end, and around it");
        }
        for n in 1..100 {
            assert_eq!(shapes.find(&shape(n), u64::MAX), Some(n));
        }
        assert_eq!(shapes.find(&shape(100), u64::MAX), None);
    }

    /// Threads that meet the same new shapes at once agree on their numbers,
    /// and a number names its shape as soon as anyone holds it.
    #[test]
    fn threads_agree_on_the_numbers() {
        let shapes = Shapes::<8>::new();
        let all = 6 * BLOCK as u32;
        let start = std::sync::Barrier::new(8);
        let numbers: Vec<Vec<u32>> = std::thread::scope(|s| {
            let threads: Vec<_> = (0..8u32)
                .map(|t| {
                    let (shapes, start) = (&shapes, &start);
                    s.spawn(move || {
                        start.wait();
                        let mut numbers = vec![0; all as usize];
                        for n in 0..all {
                            // Half of them the other way round.
                            let n = if t % 2 == 0 { n } else { all - 1 - n };
                            let number = shapes.number(&shape(n)).expect("room for all");
                            assert_eq!(shapes.get(number), Some(&shape(n)));
                            numbers[n as usize] = number;
                        }
                        numbers
                    })
                })
                .collect();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        assert!(numbers.iter().all(|n| *n == numbers[0]), "one number each");
        assert_eq!(shapes.kept().0, all as usize, "none twice");
    }
}
