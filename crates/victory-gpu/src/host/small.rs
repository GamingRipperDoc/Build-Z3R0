//! Small buffers in the card's memory, up to four to one allocation.
//!
//! An allocation in the card's memory takes a multiple of 256 KiB there on an
//! RX 9070 XT, and as much of the PC's commit limit, however small the buffer
//! (`examples/memory_kinds default 4096 64`: 4,096 buffers of 64 KiB took
//! 1,024 MB of each, 2026-12-25). The buffers made ahead (`crate::ahead`), the
//! small title buffers' copies, the lists' own buffers and the small structures
//! rays are traced through are thousands of that size.
//!
//! So buffers of up to three quarters of that are cut from heaps of 256 KiB, in
//! the order they are asked for. Each piece is used once: a buffer made here is
//! zeroed as one with an allocation of its own is. The heap goes with the last
//! of its buffers, which hold it: one left alone takes what it took before.
//! `VICTORY_SMALL_HEAPS=0`: each buffer has an allocation of its own again, as
//! with `VICTORY_ROOT_SRV_DIRECT`, which binds buffers without their size.
//!
//! shortcut: what lies behind a small buffer is now its neighbour, not the
//! unused rest of its allocation: a shader's access past the end of one, where
//! nothing bounds it (constants bound by address alone), reads the neighbour's
//! bytes in place of zeros, as behind every buffer of whole 256 KiB before, and
//! on cards that allocate in 64 KiB. Nothing writes so: see above.

use std::sync::Mutex;

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::GUID;

/// The least the card's memory is allocated in.
const HEAP: u64 = 256 << 10;
/// What a buffer's place in a heap is a multiple of.
const STEP: u64 = D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT as u64;
/// The private data a buffer holds its heap under.
const KEY: GUID = GUID::from_u128(0x0b8f7a52_3d0e_4c5b_9c1e_7c2f64d1a9b3);

fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // (Root descriptors have no size: a shader could write into a neighbour.)
    *ON.get_or_init(|| {
        std::env::var_os("VICTORY_SMALL_HEAPS").is_none_or(|v| v != "0") && crate::pipeline::host::bounded_root_srvs()
    })
}

/// The heap the next small buffer is cut from, and how much of it is taken.
struct Open<H> {
    heap: H,
    taken: u64,
}

impl<H: Clone> Open<H> {
    /// The next `bytes` of the heap `open` holds, if it has them left. A heap
    /// that is all taken is let go: its buffers hold it.
    fn cut(open: &mut Option<Self>, bytes: u64) -> Option<(H, u64)> {
        let this = open.as_mut().filter(|o| o.taken + bytes <= HEAP)?;
        let piece = (this.heap.clone(), this.taken);
        this.taken += bytes;
        if this.taken == HEAP {
            *open = None;
        }
        Some(piece)
    }
}

/// Makes small buffers out of shared heaps, for one kind of user (buffers made
/// for the same thing go at about the same time, and their heaps with them).
pub(crate) struct Small {
    open: Mutex<Option<Open<ID3D12Heap>>>,
    /// Whether a new heap is waited for until the card has it ([`super::resident`]).
    waited: bool,
}

impl Small {
    pub(crate) const fn new(waited: bool) -> Self {
        Small { open: Mutex::new(None), waited }
    }

    /// The buffer `desc` in the card's memory, in `state`, zeroed; `None`: not a
    /// small one, or it could not be made so. It gets an allocation of its own then.
    pub(crate) fn buffer(
        &self,
        device: &ID3D12Device,
        desc: &D3D12_RESOURCE_DESC,
        state: D3D12_RESOURCE_STATES,
    ) -> Option<ID3D12Resource> {
        let bytes = desc.Width.checked_next_multiple_of(STEP).filter(|b| (STEP..HEAP).contains(b))?;
        if !on() {
            return None;
        }
        let open = || self.open.lock().unwrap_or_else(|e| e.into_inner());
        let cut = Open::cut(&mut open(), bytes);
        let (heap, at) = match cut {
            Some(piece) => piece,
            None => {
                // (Made with the lock let go: it can wait for the card.)
                let mut new = Some(Open { heap: self.heap(device)?, taken: 0 });
                let piece = Open::cut(&mut new, bytes)?;
                let mut open = open();
                if let Some(rest) = new
                    && open.as_ref().is_none_or(|o| o.taken > rest.taken)
                {
                    *open = Some(rest);
                }
                piece
            }
        };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: the piece is no one else's, and the buffer holds the heap from here on.
        unsafe {
            device.CreatePlacedResource(&heap, at, desc, state, None, &mut made).ok()?;
            let made = made?;
            made.SetPrivateDataInterface(&KEY, &heap).ok()?;
            Some(made)
        }
    }

    fn heap(&self, device: &ID3D12Device) -> Option<ID3D12Heap> {
        let resident = if self.waited { super::not_resident() } else { D3D12_HEAP_FLAG_NONE };
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: HEAP,
            Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Alignment: 0,
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS | resident,
        };
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: plain creation.
        unsafe { device.CreateHeap(&desc, &mut heap) }.ok()?;
        let heap = heap?;
        if self.waited {
            super::resident(device, &heap).and_then(|()| super::mapped(device)).ok()?;
        }
        Some(heap)
    }
}

/// Whether `buffer` was cut from a heap here.
#[cfg(test)]
pub(crate) fn is_small(buffer: &ID3D12Resource) -> bool {
    let mut size = 0;
    // SAFETY: only asks how long the data is.
    let _ = unsafe { buffer.GetPrivateData(&KEY, &mut size, None) };
    size != 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::host;

    /// Pieces follow each other, a heap that is all taken is let go, and one
    /// without room for a piece keeps what it has for a smaller one.
    #[test]
    fn pieces_are_cut_one_after_the_other() {
        let mut open = Some(Open { heap: 'a', taken: 0 });
        assert_eq!(Open::cut(&mut open, STEP), Some(('a', 0)));
        assert_eq!(Open::cut(&mut open, 2 * STEP), Some(('a', STEP)));
        assert_eq!(Open::cut(&mut open, 2 * STEP), None, "one step left");
        assert_eq!(Open::cut(&mut open, STEP), Some(('a', 3 * STEP)));
        assert!(open.is_none());
        assert_eq!(Open::cut(&mut open, STEP), None);
    }

    fn desc(bytes: u64) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        }
    }

    /// Small buffers share heaps and keep apart: each starts zeroed, holds what
    /// was copied into it, and lives on when the others and our own hold on
    /// their heap have gone.
    #[test]
    fn small_buffers_are_zeroed_and_keep_apart() {
        let Some(host) = host() else { return };
        let small = Small::new(true);
        let common = D3D12_RESOURCE_STATE_COMMON;
        if !on() {
            assert!(small.buffer(&host.device, &desc(STEP), common).is_none());
            return;
        }
        assert!(small.buffer(&host.device, &desc(HEAP - STEP + 1), common).is_none(), "as good as a heap of its own");
        assert!(small.buffer(&host.device, &desc(0), common).is_none());
        // 32 bytes, and one to three steps, some with a last step that is not whole.
        let sizes: Vec<u64> = (0..64).map(|n| [32, STEP, 2 * STEP - 256, 3 * STEP, STEP][n % 5]).collect();
        let mut buffers: Vec<_> = sizes.iter().map(|&n| small.buffer(&host.device, &desc(n), common).expect("a small one")).collect();
        assert!(buffers.iter().all(is_small));
        // SAFETY: live buffers.
        let mut places: Vec<(u64, u64)> = buffers.iter().zip(&sizes).map(|(b, &n)| (unsafe { b.GetGPUVirtualAddress() }, n)).collect();
        places.sort();
        assert!(places.windows(2).all(|p| p[0].0 + p[0].1 <= p[1].0), "none lies in another");

        let total: u64 = sizes.iter().sum();
        let (from, up) = host.upload_buffer(total).unwrap();
        let back = host.read_back_buffer(2 * total).unwrap();
        let mut end = 0;
        let mut ranges: Vec<(u64, u64)> = Vec::new();
        for &n in &sizes {
            ranges.push((end, n));
            end += n;
        }
        for (i, &(at, n)) in ranges.iter().enumerate() {
            // SAFETY: inside the mapping.
            unsafe { std::ptr::write_bytes(up.add(at as usize), i as u8 + 1, n as usize) };
        }
        let list = host.new_list().unwrap();
        // SAFETY: an open list; every range lies in its buffers.
        unsafe {
            for (b, &(at, n)) in buffers.iter().zip(&ranges) {
                list.list.CopyBufferRegion(&back, at, b, 0, n);
                list.list.ResourceBarrier(&[crate::host::transition(b, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST)]);
                list.list.CopyBufferRegion(b, 0, &from, at, n);
            }
        }
        list.close();
        host.execute(&[&list]);
        // All but every seventh go (the card is done with them), then those are read.
        *small.open.lock().unwrap() = None;
        buffers = buffers.into_iter().step_by(7).collect();
        let left: Vec<_> = ranges.iter().enumerate().step_by(7).collect();
        let list = host.new_list().unwrap();
        for (b, &(_, &(at, n))) in buffers.iter().zip(&left) {
            // SAFETY: as above.
            unsafe { list.list.CopyBufferRegion(&back, total + at, b, 0, n) };
        }
        list.close();
        host.execute(&[&list]);
        let mut data = std::ptr::null_mut();
        // SAFETY: the finished lists' copies into a read-back buffer of that size.
        let bytes = unsafe {
            back.Map(0, None, Some(&mut data)).unwrap();
            std::slice::from_raw_parts(data.cast::<u8>(), 2 * total as usize)
        };
        assert!(bytes[..total as usize].iter().all(|&b| b == 0), "zeroed at first");
        for (i, &(at, n)) in left {
            let at = (total + at) as usize;
            assert!(bytes[at..at + n as usize].iter().all(|&b| b == i as u8 + 1), "buffer {i} holds its own");
        }
    }

    /// What 4,096 buffers of 64 KiB (as many as are made ahead) take of the card,
    /// and how long they take to make. (Run alone, once with `VICTORY_SMALL_HEAPS=0`.)
    #[test]
    #[ignore = "counts the card's memory: run it alone"]
    fn what_small_buffers_take() {
        let Some(host) = host() else { return };
        let used = || host.video_memory().unwrap()[1] >> 20;
        drop(host.uav_buffer_now(STEP));
        let (before, started) = (used(), std::time::Instant::now());
        let buffers: Vec<_> = (0..4096).map(|_| host.uav_buffer_now(STEP).unwrap()).collect();
        let (took, made) = (started.elapsed(), used() - before);
        drop(buffers);
        let after = used().saturating_sub(before);
        println!("4,096 buffers of 64 KiB: {made} MB of the card, made in {took:.1?}; {after} MB after they went");
        assert!(!on() || made < 300);
        assert!(after < 64);
    }
}
