//! What each kind of host object costs in the PC's memory: one kind a run, made
//! COUNT times, written and used by the card once, then released. After each step:
//! the process's private bytes (what counts against the PC's commit limit), the
//! part of them that is write-combined and that lies in 64 KiB pages of the cache,
//! and what the system counts of the card's and of shared memory.
//!
//!     cargo run --release -p victory-gpu --example memory_kinds KIND [COUNT] [KB]
//!
//! KIND: `default` buffers, `gpu-upload` buffers, `upload` buffers, `shared`
//! buffers (cached, as the layer's host copies), `readback` buffers, `blocks` of
//! texture memory, `targets` (committed render targets), `lists` (each with COUNT2 = KB
//! dispatches that set eight root constants and a constant buffer).

// The D3D12 runtime exports `build.rs` asks the linker for.
#[path = "../src/agility.rs"]
mod agility;

use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::{Interface, s};

/// Private MB: all, write-combined, cached; and MB of all in memory.
fn private() -> [f64; 4] {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_PRIVATE, MEMORY_BASIC_INFORMATION, PAGE_WRITECOMBINE, VirtualQuery};
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c: PROCESS_MEMORY_COUNTERS_EX = unsafe { std::mem::zeroed() };
    c.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    // SAFETY: our own process, a counters structure of the size given.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut c).cast(), c.cb) };
    let (mut wc, mut cached, mut at) = (0u64, 0u64, 0usize);
    loop {
        let mut m: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a query of our own address space.
        if unsafe { VirtualQuery(at as *const _, &mut m, size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 {
            break;
        }
        if m.State == MEM_COMMIT && m.Type == MEM_PRIVATE {
            *(if m.Protect & PAGE_WRITECOMBINE != 0 { &mut wc } else { &mut cached }) += m.RegionSize as u64;
        }
        at = m.BaseAddress as usize + m.RegionSize;
    }
    [c.PrivateUsage as u64, wc, cached, c.WorkingSetSize as u64].map(|b| b as f64 / (1 << 20) as f64)
}

/// The PC's commit charge in MB.
fn commit() -> f64 {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: a structure of the size given.
    unsafe { GlobalMemoryStatusEx(&mut m) };
    (m.ullTotalPageFile - m.ullAvailPageFile) as f64 / (1 << 20) as f64
}

struct Bench {
    device: ID3D12Device,
    adapter: IDXGIAdapter3,
    first: Option<([f64; 4], [f64; 2], f64)>,
}

impl Bench {
    fn say(&mut self, step: &str) {
        let card = [DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL].map(|g| {
            let mut i = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
            // SAFETY: a valid out pointer.
            let _ = unsafe { self.adapter.QueryVideoMemoryInfo(0, g, &mut i) };
            i.CurrentUsage as f64 / (1 << 20) as f64
        });
        let (p, c) = (private(), commit());
        let (p0, card0, c0) = *self.first.get_or_insert((p, card, c));
        println!(
            "{step:40} private {:+7.0} (write-combined {:+7.0}, cached {:+7.0}; in memory {:+7.0}); card {:+7.0}, shared {:+7.0}; the PC's commit {:+7.0} MB",
            p[0] - p0[0],
            p[1] - p0[1],
            p[2] - p0[2],
            p[3] - p0[3],
            card[0] - card0[0],
            card[1] - card0[1],
            c - c0
        );
    }
}

fn desc(size: u64, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    }
}

fn main() -> windows::core::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let kind = args.first().cloned().unwrap_or_else(|| "default".into());
    let number = |i: usize, or: usize| args.get(i).and_then(|a| a.parse().ok()).unwrap_or(or);
    let (count, kb) = (number(1, 128), number(2, 8192));
    // SAFETY: plain D3D12 calls with valid out pointers; the card's work is waited for.
    unsafe {
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device)?;
        let device = device.unwrap();
        let factory: IDXGIFactory4 = CreateDXGIFactory1()?;
        let adapter: IDXGIAdapter3 = factory.EnumAdapterByLuid(device.GetAdapterLuid())?;
        let mut b = Bench { device: device.clone(), adapter, first: None };
        let queue: ID3D12CommandQueue =
            device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })?;
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
        let event = CreateEventW(None, false, false, None)?;
        let mut value = 0;
        let mut run = |list: &ID3D12GraphicsCommandList| -> windows::core::Result<()> {
            queue.ExecuteCommandLists(&[Some(list.cast()?)]);
            value += 1;
            queue.Signal(&fence, value)?;
            fence.SetEventOnCompletion(value, event)?;
            WaitForSingleObject(event, INFINITE);
            Ok(())
        };
        let make_list = || -> windows::core::Result<(ID3D12CommandAllocator, ID3D12GraphicsCommandList)> {
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
            list.Close()?;
            Ok((allocator, list))
        };
        let (allocator, list) = make_list()?;
        run(&list)?;
        let size = (kb as u64) << 10;
        let heap = |t| D3D12_HEAP_PROPERTIES { Type: t, ..Default::default() };
        let cached = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_CUSTOM,
            CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
            MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
            ..Default::default()
        };
        let uav = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        let buffers = match kind.as_str() {
            "default" => Some((heap(D3D12_HEAP_TYPE_DEFAULT), uav, D3D12_RESOURCE_STATE_COMMON, false)),
            "gpu-upload" => Some((heap(D3D12_HEAP_TYPE_GPU_UPLOAD), D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COMMON, true)),
            "upload" => Some((heap(D3D12_HEAP_TYPE_UPLOAD), D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ, true)),
            "default-not-zeroed" => Some((heap(D3D12_HEAP_TYPE_DEFAULT), uav, D3D12_RESOURCE_STATE_COMMON, false)),
            "default-shared" => Some((heap(D3D12_HEAP_TYPE_DEFAULT), uav, D3D12_RESOURCE_STATE_COMMON, false)),
            "default-not-resident" => Some((heap(D3D12_HEAP_TYPE_DEFAULT), uav, D3D12_RESOURCE_STATE_COMMON, false)),
            "readback" => Some((heap(D3D12_HEAP_TYPE_READBACK), D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST, true)),
            "shared" => Some((cached, uav, D3D12_RESOURCE_STATE_COMMON, true)),
            _ => None,
        };
        b.say("a device and a list");
        if let Some((heap, flags, state, map)) = buffers {
            let mut alive = Vec::with_capacity(count);
            for _ in 0..count {
                let mut r: Option<ID3D12Resource> = None;
                let how = match kind.as_str() {
                    "default-not-zeroed" => D3D12_HEAP_FLAG_CREATE_NOT_ZEROED,
                    "default-shared" => D3D12_HEAP_FLAG_SHARED,
                    "default-not-resident" => D3D12_HEAP_FLAG_CREATE_NOT_RESIDENT,
                    _ => D3D12_HEAP_FLAG_NONE,
                };
                device.CreateCommittedResource(&heap, how, &desc(size, flags), state, None, &mut r)?;
                alive.push(r.unwrap());
            }
            b.say(&format!("{count} {kind} buffers of {kb} KB made"));
            if map {
                for r in &alive {
                    let mut data = std::ptr::null_mut();
                    r.Map(0, None, Some(&mut data))?;
                    std::ptr::write_bytes(data.cast::<u8>(), 1, size as usize);
                }
                b.say("  mapped and written");
            }
            if kind == "default" {
                let all: Vec<Option<ID3D12Pageable>> = alive.iter().map(|r| r.cast().ok()).collect();
                device.Evict(&all)?;
                b.say("  evicted");
                device.MakeResident(&all)?;
            }
            if kind != "readback" && kind != "default-not-resident" {
                let mut to: Option<ID3D12Resource> = None;
                let own = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
                device.CreateCommittedResource(&own, D3D12_HEAP_FLAG_NONE, &desc(size, uav), D3D12_RESOURCE_STATE_COMMON, None, &mut to)?;
                let to = to.unwrap();
                allocator.Reset()?;
                list.Reset(&allocator, None)?;
                for r in &alive {
                    list.CopyBufferRegion(&to, 0, r, 0, size);
                }
                list.Close()?;
                run(&list)?;
                b.say("  read by the card");
                // (Run again below, when the buffers are gone: empty.)
                allocator.Reset()?;
                list.Reset(&allocator, None)?;
                list.Close()?;
            }
            drop(alive);
            b.say("  released");
            for _ in 0..3 {
                std::thread::sleep(std::time::Duration::from_secs(2));
                run(&list)?;
                b.say("  two seconds later, a list ran");
            }
            return Ok(());
        }
        match kind.as_str() {
            "blocks" => {
                let mut alive = Vec::new();
                for _ in 0..count {
                    let d = D3D12_HEAP_DESC {
                        SizeInBytes: size,
                        Properties: heap(D3D12_HEAP_TYPE_DEFAULT),
                        Alignment: 0,
                        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES,
                    };
                    let mut h: Option<ID3D12Heap> = None;
                    device.CreateHeap(&d, &mut h)?;
                    alive.push(h.unwrap());
                }
                b.say(&format!("{count} texture blocks of {kb} KB made"));
                let texture = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: 256,
                    Height: 256,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: DXGI_FORMAT_BC7_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    ..Default::default()
                };
                let mut placed = Vec::new();
                for h in &alive {
                    for i in 0..size >> 16 {
                        let mut r: Option<ID3D12Resource> = None;
                        device.CreatePlacedResource(h, i << 16, &texture, D3D12_RESOURCE_STATE_COMMON, None, &mut r)?;
                        placed.push(r.unwrap());
                    }
                }
                b.say(&format!("  {} textures of 64 KB placed", placed.len()));
                drop(placed);
                drop(alive);
                b.say("  released");
            }
            "targets" => {
                let mut alive = Vec::new();
                for _ in 0..count {
                    let texture = D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                        Width: 2560,
                        Height: 1440,
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | uav,
                        ..Default::default()
                    };
                    let mut r: Option<ID3D12Resource> = None;
                    device.CreateCommittedResource(
                        &heap(D3D12_HEAP_TYPE_DEFAULT),
                        D3D12_HEAP_FLAG_NONE,
                        &texture,
                        D3D12_RESOURCE_STATE_COMMON,
                        None,
                        &mut r,
                    )?;
                    alive.push(r.unwrap());
                }
                b.say(&format!("{count} render targets 2560x1440, 8 bytes"));
                drop(alive);
                b.say("  released");
            }
            "shared-allocator" => {
                let (one, first) = make_list()?;
                let mut lists = vec![first];
                for _ in 0..count {
                    let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &one, None)?;
                    list.Close()?;
                    lists.push(list);
                }
                b.say(&format!("{count} lists made on one allocator"));
                let four: ID3D12Device4 = device.cast()?;
                let mut closed: Vec<ID3D12GraphicsCommandList> = Vec::new();
                for _ in 0..count {
                    closed.push(four.CreateCommandList1(0, D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_LIST_FLAG_NONE)?);
                }
                b.say(&format!("{count} lists made closed, without an allocator"));
                let mut allocators = Vec::new();
                for _ in 0..count {
                    let a: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
                    allocators.push(a);
                }
                b.say(&format!("{count} allocators made, no list"));
                for (a, l) in allocators.iter().zip(&closed) {
                    l.Reset(a, None)?;
                }
                b.say("  each has a list open on it");
                for l in &closed {
                    l.Close()?;
                }
                b.say("  closed");
                for a in &allocators {
                    a.Reset()?;
                }
                b.say("  allocators reset");
                drop(allocators);
                b.say("  allocators released");
                for _ in 0..3 {
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    run(&list)?;
                    b.say("  two seconds later, a list ran");
                }
            }
            "lists" => {
                let mut lists = Vec::new();
                for _ in 0..count {
                    lists.push(make_list()?);
                }
                b.say(&format!("{count} allocators and lists made"));
                let range = [
                    D3D12_ROOT_PARAMETER {
                        ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                        Anonymous: D3D12_ROOT_PARAMETER_0 { Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: 0, Num32BitValues: 8 } },
                        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
                    },
                    D3D12_ROOT_PARAMETER {
                        ParameterType: D3D12_ROOT_PARAMETER_TYPE_UAV,
                        Anonymous: D3D12_ROOT_PARAMETER_0 { Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: 0, RegisterSpace: 0 } },
                        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
                    },
                ];
                let root = D3D12_ROOT_SIGNATURE_DESC { NumParameters: 2, pParameters: range.as_ptr(), ..Default::default() };
                let mut blob = None;
                D3D12SerializeRootSignature(&root, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
                let blob = blob.unwrap();
                let bytes = |b: &windows::Win32::Graphics::Direct3D::ID3DBlob| std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize());
                let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes(&blob))?;
                let hlsl = b"cbuffer c:register(b0){uint4 a;uint4 b;} RWByteAddressBuffer o:register(u0); [numthreads(1,1,1)] void main(){o.InterlockedAdd(a.x, b.y);}";
                let mut code = None;
                D3DCompile(hlsl.as_ptr().cast(), hlsl.len(), None, None, None, s!("main"), s!("cs_5_0"), 0, 0, &mut code, None)?;
                let code = code.unwrap();
                let pso: ID3D12PipelineState = device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::ManuallyDrop::new(Some(root.clone())),
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.GetBufferPointer(), BytecodeLength: code.GetBufferSize() },
                    ..Default::default()
                })?;
                let mut out: Option<ID3D12Resource> = None;
                device.CreateCommittedResource(&heap(D3D12_HEAP_TYPE_DEFAULT), D3D12_HEAP_FLAG_NONE, &desc(1 << 20, uav), D3D12_RESOURCE_STATE_COMMON, None, &mut out)?;
                let out = out.unwrap();
                for round in 0..2 {
                    for (allocator, list) in &lists {
                        allocator.Reset()?;
                        list.Reset(allocator, &pso)?;
                        list.SetComputeRootSignature(&root);
                        for i in 0..kb as u32 {
                            let words = [i % 1000 * 4, 1, 2, 3, i, 1, 2, 3];
                            list.SetComputeRoot32BitConstants(0, 8, words.as_ptr().cast(), 0);
                            list.SetComputeRootUnorderedAccessView(1, out.GetGPUVirtualAddress());
                            list.Dispatch(1, 1, 1);
                        }
                        list.Close()?;
                        run(list)?;
                    }
                    b.say(&format!("  each ran {kb} dispatches, round {round}"));
                }
                for (allocator, list) in &lists {
                    allocator.Reset()?;
                    list.Reset(allocator, None)?;
                    list.Close()?;
                }
                b.say("  each reset");
                drop(lists);
                b.say("  released");
            }
            _ => eprintln!("no such kind"),
        }
        let _ = b.device;
    }
    Ok(())
}
