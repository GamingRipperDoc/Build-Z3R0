//! What making a buffer anew costs beside taking a kept one: COUNT buffers made, mapped,
//! filled and let go, as a frame does that finds its pool empty.
//!
//!     cargo run --release -p victory-gpu --example buffer_churn

// The D3D12 runtime exports `build.rs` asks the linker for.
#[path = "../src/agility.rs"]
mod agility;

use std::time::Instant;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

fn main() {
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: plain creation.
    unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.expect("a D3D12 device");
    let device = device.expect("a D3D12 device");
    let make = |kind, state, size: u64| {
        let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: size,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut buffer: Option<ID3D12Resource> = None;
        let mut data = std::ptr::null_mut();
        // SAFETY: plain creation and mapping.
        unsafe {
            device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut buffer).expect("a buffer");
            let buffer = buffer.expect("a buffer");
            buffer.Map(0, None, Some(&mut data)).expect("a mapping");
            (buffer, data.cast::<u8>())
        }
    };
    for (name, kind, state, kb, count) in [
        ("upload", D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ, 256u64, 70),
        ("upload", D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ, 4096, 10),
        ("upload", D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ, 65536, 1),
        ("read-back", D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, 64, 6),
        ("read-back", D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, 512, 6),
    ] {
        let mut times = [Vec::new(), Vec::new(), Vec::new()];
        for _ in 0..40 {
            let at = Instant::now();
            let made: Vec<_> = (0..count).map(|_| make(kind, state, kb << 10)).collect();
            times[0].push(at.elapsed().as_secs_f64() * 1e3);
            let at = Instant::now();
            for (_, data) in &made {
                // SAFETY: the buffer's own mapping, `kb` KiB long.
                unsafe { std::ptr::write_bytes(*data, 1, (kb << 10) as usize) };
            }
            times[1].push(at.elapsed().as_secs_f64() * 1e3);
            let at = Instant::now();
            drop(made);
            times[2].push(at.elapsed().as_secs_f64() * 1e3);
        }
        let [make, fill, free] = times.map(|mut t| {
            t.sort_by(f64::total_cmp);
            t[t.len() / 2]
        });
        println!("{count} {name} buffers of {kb} KiB: made in {make:.2} ms, first filled in {fill:.2} ms, let go in {free:.2} ms");
    }
}
