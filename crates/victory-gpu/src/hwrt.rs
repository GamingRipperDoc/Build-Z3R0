//! Hardware ray-tracing support (DXR 1.1: native BLAS/TLAS builds via
//! `ID3D12Device5` / `ID3D12GraphicsCommandList4` and SM 6.6 `RayQuery`
//! execution on the host GPU's RT cores).
//!
//! Gated behind `VICTORY_HW_RT=1`. When enabled and the host GPU supports
//! `D3D12_RAYTRACING_TIER_1_1`, VIctory intercepts `XboxBvhBuilder.dll` via
//! HLE, builds native host BLASes and TLASes keyed by console GPU VA, remaps
//! TLAS `D3D12_RAYTRACING_INSTANCE_DESC::AccelerationStructure` addresses on
//! the GPU with a tiny compute shader, and hands host TLAS GPU VAs to lifted
//! `RayQuery` trace shaders.
// (The builder's entry points take the title's pointers, as the D3D12 ones do.)
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{Interface, s};

use crate::host::{HostList, host, retire_resource};
use crate::object::{E_INVALIDARG, HRESULT, S_OK, This};

/// Whether hardware RT-core raytracing is requested (`VICTORY_HW_RT=1`).
pub fn requested() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_HW_RT").is_some_and(|v| v == "1"))
}

/// Whether per-frame dynamic BLAS `PERFORM_UPDATE` refits are enabled
/// (on by default when `VICTORY_HW_RT=1`; set `VICTORY_HW_RT_REFIT=0` to
/// force full BLAS rebuilds).
fn blas_refit_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_HW_RT_REFIT").is_none_or(|v| v != "0"))
}

/// Queries the host D3D12 device's DXR raytracing tier.
pub(crate) fn raytracing_tier(device: &ID3D12Device) -> D3D12_RAYTRACING_TIER {
    let mut opts5 = D3D12_FEATURE_DATA_D3D12_OPTIONS5::default();
    // SAFETY: plain CheckFeatureSupport query for OPTIONS5.
    let ok = unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS5,
            (&raw mut opts5).cast(),
            size_of_val(&opts5) as u32,
        )
    }
    .is_ok();
    if ok {
        opts5.RaytracingTier
    } else {
        D3D12_RAYTRACING_TIER_NOT_SUPPORTED
    }
}

/// Whether the host GPU supports DXR 1.1 (`RayQuery` + `ID3D12Device5` +
/// `ID3D12GraphicsCommandList4`).
pub(crate) fn supported(device: &ID3D12Device) -> bool {
    raytracing_tier(device).0 >= D3D12_RAYTRACING_TIER_1_1.0
        && device.cast::<ID3D12Device5>().is_ok()
}

/// Whether hardware RT is both requested and active on the host GPU (the
/// host's device is made: [`device_made`] decided).
pub(crate) fn active() -> bool {
    requested() && manager().is_some()
}

/// The one answer to "is hardware RT on": asked for (`VICTORY_HW_RT=1`) and
/// the host's device can do it ([`supported`], the manager made). Opens the
/// host when it is asked for and the host is not open yet; without the
/// switch, a cached boolean and nothing else.
pub fn on() -> bool {
    requested() && {
        let _ = host();
        manager().is_some()
    }
}

/// Decides [`on`] for the process, once its device is made and before any
/// translation: with the switch set, the manager is made if the device can
/// do DXR 1.1, and the translator is told whether it may lift ray queries
/// (`victory_shader::emit::set_hw_rt_supported`). Not supported: one warning,
/// and everything stays as with the switch unset.
pub(crate) fn device_made(device: &ID3D12Device) {
    if !requested() {
        return;
    }
    let made = MGR.get_or_init(|| make_manager(device)).is_some();
    victory_shader::emit::set_hw_rt_supported(made);
}

// ---------------------------------------------------------------------------
// Xbox GDK / D3D12 DXR ABI structs (verified against XboxBvhBuilder.dll)
// ---------------------------------------------------------------------------

/// `D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS` (24 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct XboxBuildInputs {
    /// 0 = TOP_LEVEL, 1 = BOTTOM_LEVEL.
    pub kind: u32,
    pub flags: u32,
    pub num_descs: u32,
    /// 0 = ARRAY, 1 = ARRAY_OF_POINTERS.
    pub descs_layout: u32,
    /// `InstanceDescs` (GPU VA) for TLAS, or `pGeometryDescs` / `ppGeometryDescs` for BLAS.
    pub descs: u64,
}
const _: () = assert!(size_of::<XboxBuildInputs>() == 0x18);

/// `D3D12_RAYTRACING_GEOMETRY_DESC` (56 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct XboxGeometryDesc {
    /// 0 = TRIANGLES, 1 = PROCEDURAL_PRIMITIVE_AABBS.
    pub kind: u32,
    pub flags: u32,
    /// Triangles or AABBs payload (48 bytes).
    pub data: [u64; 6],
}
const _: () = assert!(size_of::<XboxGeometryDesc>() == 0x38);

/// `D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC` (48 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct XboxBuildDesc {
    pub dest_va: u64,
    pub inputs: XboxBuildInputs,
    pub source_va: u64,
    pub scratch_va: u64,
}
const _: () = assert!(size_of::<XboxBuildDesc>() == 0x30);

/// `D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC` (16 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct XboxPostbuildDesc {
    pub dest_buffer: u64,
    pub info_type: u32,
    pub _pad: u32,
}
const _: () = assert!(size_of::<XboxPostbuildDesc>() == 0x10);

/// `D3D12XBOX_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_BATCHED_DESC2` (80 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct XboxBatchedBuildDesc2 {
    pub desc: XboxBuildDesc,
    pub num_postbuild_info_descs: u32,
    pub _pad: u32,
    pub postbuild_info_descs: *const XboxPostbuildDesc,
    pub stream_desc: [u64; 2],
}
const _: () = assert!(size_of::<XboxBatchedBuildDesc2>() == 0x50);

/// `D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO` (24 bytes).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct XboxPrebuildInfo {
    pub result_data_max_size: u64,
    pub scratch_data_size: u64,
    pub update_scratch_data_size: u64,
}
const _: () = assert!(size_of::<XboxPrebuildInfo>() == 0x18);

// ---------------------------------------------------------------------------
// Owned recording ops (safe across `VICTORY_THIN=1` worker threads)
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub(crate) enum OwnedGeometry {
    Triangles {
        flags: u32,
        transform3x4: u64,
        index_format: u32,
        vertex_format: u32,
        index_count: u32,
        vertex_count: u32,
        index_buffer: u64,
        vertex_buffer: u64,
        vertex_stride: u64,
    },
    Aabbs {
        flags: u32,
        count: u64,
        start_address: u64,
        stride: u64,
    },
}

#[derive(Clone)]
pub(crate) struct OwnedBuild {
    pub dest_va: u64,
    pub source_va: u64,
    pub is_tlas: bool,
    pub is_rehydrate: bool,
    pub flags: u32,
    pub num_descs: u32,
    pub instance_descs_va: u64,
    pub geometries: Vec<OwnedGeometry>,
    pub postbuild: Vec<(u64, u32)>,
}

pub(crate) enum HwRtOp {
    Build(Vec<OwnedBuild>),
    Copy { dest: u64, src: u64, mode: u32 },
}

/// Converts a slice of `XboxGeometryDesc` (array or array-of-pointers) into
/// owned geometry descriptions.
///
/// # Safety
/// `inputs` must point to valid geometry descriptors for `inputs.num_descs`.
unsafe fn read_geometries(inputs: &XboxBuildInputs) -> Vec<OwnedGeometry> {
    if inputs.kind != 1 || inputs.num_descs == 0 || inputs.descs == 0 {
        return Vec::new();
    }
    let n = inputs.num_descs as usize;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let g = if inputs.descs_layout == 1 {
            // SAFETY: ARRAY_OF_POINTERS layout.
            let ptr = unsafe { *(inputs.descs as *const *const XboxGeometryDesc).add(i) };
            if ptr.is_null() {
                continue;
            }
            // SAFETY: non-null geometry descriptor pointer.
            unsafe { ptr.read_unaligned() }
        } else {
            // SAFETY: contiguous ARRAY layout.
            unsafe { (inputs.descs as *const XboxGeometryDesc).add(i).read_unaligned() }
        };
        if g.kind == 0 {
            let transform3x4 = g.data[0];
            let index_format = g.data[1] as u32;
            let vertex_format = (g.data[1] >> 32) as u32;
            let index_count = g.data[2] as u32;
            let vertex_count = (g.data[2] >> 32) as u32;
            let index_buffer = g.data[3];
            let vertex_buffer = g.data[4];
            let vertex_stride = g.data[5];
            out.push(OwnedGeometry::Triangles {
                flags: g.flags & 0x3,
                transform3x4,
                index_format,
                vertex_format,
                index_count,
                vertex_count,
                index_buffer,
                vertex_buffer,
                vertex_stride,
            });
        } else {
            out.push(OwnedGeometry::Aabbs {
                flags: g.flags & 0x3,
                count: g.data[0],
                start_address: g.data[1],
                stride: g.data[2],
            });
        }
    }
    out
}

/// Masks console build flags to PC-valid `D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS`.
fn pc_build_flags(flags: u32, want_compaction: bool) -> D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS {
    // PC bits: ALLOW_UPDATE(0x1) | ALLOW_COMPACTION(0x2) | PREFER_FAST_TRACE(0x4)
    //        | PREFER_FAST_BUILD(0x8) | MINIMIZE_MEMORY(0x10) | PERFORM_UPDATE(0x20)
    let mut f = flags & 0x3F;
    if want_compaction {
        f |= D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_COMPACTION.0 as u32;
    }
    // D3D12 forbids both PREFER_FAST_TRACE and PREFER_FAST_BUILD together.
    if (f & 0x4) != 0 && (f & 0x8) != 0 {
        f &= !0x8;
    }
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS(f as i32)
}

/// The title's own geometry formats in its structure builder (as the
/// builder's `LoadTriangles` reads them):
/// - `IndexFormat == 53` (`DXGI_FORMAT_R16_TYPELESS`): meshlet-compressed index buffer.
/// - `VertexFormat == 16` (`DXGI_FORMAT_R32G32_FLOAT`): 24-24-16 quantized 3D
///   positions (8 bytes/vertex) with a 32-byte `(bias.xyz, swizzle, scale.xyz)`
///   header at `VertexBuffer.StartAddress - 0x20`.
const TITLE_MESHLET_IFMT: u32 = 53;
const TITLE_QUANT24_VFMT: u32 = 16;

fn pc_vertex_format(console_fmt: u32) -> DXGI_FORMAT {
    match crate::resource::pc_format(console_fmt) {
        // D3D12 DXR forbids 4-component float32 and typeless vertex formats;
        // XYZ layout is identical to R32G32B32_FLOAT (and XY to R32G32_FLOAT)
        // with the original stride. The title's quant24 (16) is decoded to float3.
        1 | 2 | 5 | TITLE_QUANT24_VFMT => DXGI_FORMAT_R32G32B32_FLOAT,
        15 => DXGI_FORMAT_R32G32_FLOAT,
        f => DXGI_FORMAT(f as i32),
    }
}

/// Returns the required byte alignment for a DXR 1.1 supported `VertexFormat`,
/// or `None` if `fmt` is not a valid DXR triangle vertex format.
fn dxr_vertex_align(fmt: DXGI_FORMAT) -> Option<u64> {
    match fmt {
        DXGI_FORMAT_R32G32B32_FLOAT
        | DXGI_FORMAT_R32G32_FLOAT
        | DXGI_FORMAT_R10G10B10A2_UNORM => Some(4),
        DXGI_FORMAT_R16G16B16A16_FLOAT
        | DXGI_FORMAT_R16G16_FLOAT
        | DXGI_FORMAT_R16G16B16A16_SNORM
        | DXGI_FORMAT_R16G16_SNORM
        | DXGI_FORMAT_R16G16B16A16_UNORM
        | DXGI_FORMAT_R16G16_UNORM => Some(2),
        DXGI_FORMAT_R8G8B8A8_UNORM
        | DXGI_FORMAT_R8G8_UNORM
        | DXGI_FORMAT_R8G8B8A8_SNORM
        | DXGI_FORMAT_R8G8_SNORM => Some(1),
        _ => None,
    }
}

fn pc_index_format(console_fmt: u32) -> DXGI_FORMAT {
    match crate::resource::pc_format(console_fmt) {
        0 => DXGI_FORMAT_UNKNOWN,
        39 | 42 => DXGI_FORMAT_R32_UINT,
        TITLE_MESHLET_IFMT | 57 => DXGI_FORMAT_R16_UINT,
        other => DXGI_FORMAT(other as i32),
    }
}

/// Whether a mesh is drawn from indices, and how many corners it then has.
fn corners(format: u32, buffer: u64, indices: u32, vertices: u32) -> (bool, u32) {
    let indexed = format == TITLE_MESHLET_IFMT
        || indices > 0
        || (buffer != 0 && pc_index_format(format) != DXGI_FORMAT_UNKNOWN);
    match (indexed, buffer) {
        (false, _) => (false, vertices),
        (true, 0) => (true, 0),
        (true, _) => (true, indices),
    }
}

fn format_bytes(fmt: DXGI_FORMAT) -> u64 {
    crate::resource::element(fmt.0 as u32).map_or(12, |(b, _)| b)
}

/// Returns how many contiguous committed, CPU-readable bytes exist starting at
/// `addr` (capped at `max_bytes`).
fn readable_len(addr: u64, max_bytes: u64) -> u64 {
    #[repr(C)]
    #[derive(Default)]
    struct MemBasicInfo {
        base_address: usize,
        allocation_base: usize,
        allocation_protect: u32,
        partition_id: u16,
        _pad: u16,
        region_size: usize,
        state: u32,
        protect: u32,
        ty: u32,
        _pad2: u32,
    }
    unsafe extern "system" {
        fn VirtualQuery(
            address: *const std::ffi::c_void,
            buffer: *mut MemBasicInfo,
            length: usize,
        ) -> usize;
    }
    const MEM_COMMIT: u32 = 0x1000;
    const PAGE_NOACCESS: u32 = 0x01;
    const PAGE_GUARD: u32 = 0x100;

    if addr == 0 || max_bytes == 0 {
        return 0;
    }
    // Views the runtime keeps in its books alone (`VICTORY_SOFT_VIEWS`) are
    // placeholders to Windows until something touches them: make them
    // mappings of the host's before asking about the pages, as every touch
    // the fault handler does not see must (`watch::materialize`). Without
    // this nearly every title quant24 VB and meshlet IB read as not there
    // and the ray-tracing scene had 7 meshes instead of ~950 (nvrt-1).
    crate::watch::materialize(addr as usize, max_bytes as usize);
    let mut cur = addr;
    let end = addr.saturating_add(max_bytes);
    while cur < end {
        let mut mbi = MemBasicInfo::default();
        // SAFETY: plain VirtualQuery on a process VA.
        let got = unsafe { VirtualQuery(cur as *const std::ffi::c_void, &mut mbi, size_of::<MemBasicInfo>()) };
        if got == 0 || mbi.state != MEM_COMMIT {
            break;
        }
        if (mbi.protect & 0xFF) == PAGE_NOACCESS || (mbi.protect & PAGE_GUARD) != 0 {
            break;
        }
        let next = (mbi.base_address as u64).saturating_add(mbi.region_size as u64);
        if next <= cur {
            break;
        }
        cur = next.min(end);
    }
    cur.saturating_sub(addr)
}

/// `[at, at + len)` of title memory, if all of it is there. Copied, not asked about and then
/// read in place: `VirtualQuery` walks to the end of a run of like pages, milliseconds in the
/// title's big blocks and asked several times a mesh, and the title may take a page away
/// after the answer.
fn title_bytes(at: u64, len: u64) -> Option<Vec<u8>> {
    // (Nothing of a mesh is that long: a length out of memory that holds something else.)
    if at == 0 || len > 256 << 20 {
        return None;
    }
    let mut bytes = vec![0; len as usize];
    (len == 0 || crate::host::read_into(at as *const u8, &mut bytes)).then_some(bytes)
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

#[inline]
fn align_stage(stage: &mut Vec<u8>) -> u64 {
    let rem = stage.len() & 15;
    if rem != 0 {
        stage.resize(stage.len() + (16 - rem), 0);
    }
    stage.len() as u64
}

/// Decodes a title meshlet-compressed index buffer (`IndexFormat == 53`,
/// `DXGI_FORMAT_R16_TYPELESS`) into standard `DXGI_FORMAT_R16_UINT` indices
/// appended into `stage`.
///
/// Format (as the title's builder's `LoadTriangles` reads it):
/// - `[0..4]`: `num_meshlets = w0 & 0x1FFFF`
/// - `[4..8]`: `num_packed_tris = w1`
/// - `[12 .. 12 + num_meshlets*16]`: 16-byte meshlet headers;
///   `base_vi = ((m0 << 2) & 0x10000) | (m1 & 0xFFFF)`
/// - `[packed_tris_off .. packed_tris_off + num_packed_tris*4]`: 4-byte packed
///   triangles `(i0_loc:7, i1_loc:7, i2_loc:7, meshlet_id:11)`
/// - `[vertex_indices_off ..]`: `u16` vertex indices referenced by `base_vi + i_loc`
fn decode_title_meshlet_ib(
    ib_va: u64,
    icount: u32,
    vertex_count: u32,
    flip_winding: bool,
    stage: &mut Vec<u8>,
) -> Option<(u64, u32)> {
    let ib = ib_va & !3;
    let req_tris = icount / 3;
    if req_tris == 0 || vertex_count == 0 {
        return None;
    }
    let head = title_bytes(ib, 12)?;
    let num_meshlets = word(&head, 0) & 0x1_FFFF;
    let num_packed_tris = word(&head, 4);
    let tris = req_tris.min(num_packed_tris);
    if num_meshlets == 0 || tris == 0 {
        return None;
    }
    let packed_tris_off = 12 + u64::from(num_meshlets) * 16;
    let all = title_bytes(ib, packed_tris_off + u64::from(tris) * 4)?;
    let (meshlets, packed) = all.split_at(packed_tris_off as usize);
    // Where each triangle's corners are among the vertex indices; nowhere if its meshlet is none.
    let corners = packed.chunks_exact(4).map(|packed| {
        let packed = word(packed, 0);
        let meshlet_id = packed >> 21;
        (meshlet_id < num_meshlets).then(|| {
            let m = 12 + meshlet_id as usize * 16;
            let base_vi = ((word(meshlets, m) << 2) & 0x1_0000) | (word(meshlets, m + 4) & 0xFFFF);
            [packed, packed >> 7, packed >> 14].map(|loc| (base_vi + (loc & 0x7F)) as usize)
        })
    });
    let reach = corners.clone().flatten().flatten().max().map_or(0, |last| last as u64 + 1) * 2;
    let vi_addr = ib.checked_add(packed_tris_off + u64::from(num_packed_tris) * 4)?;
    // (If they are not all there: those in front of the first page that is not.)
    let ids = title_bytes(vi_addr, reach)
        .or_else(|| title_bytes(vi_addr, readable_len(vi_addr, reach) & !1).filter(|there| !there.is_empty()))?;
    let vertex = |at: usize| {
        let id = ids.get(at * 2..at * 2 + 2)?;
        Some(u16::from_le_bytes([id[0], id[1]])).filter(|&v| u32::from(v) < vertex_count)
    };

    let stage_off = align_stage(stage);
    stage.reserve((tris as usize) * 6);
    let mut bad_tris = 0u32;
    for at in corners {
        let found = at.and_then(|[a, b, c]| Some([vertex(a)?, vertex(b)?, vertex(c)?]));
        bad_tris += u32::from(found.is_none());
        let [a, b, c] = found.unwrap_or_default();
        for v in if flip_winding { [c, b, a] } else { [a, b, c] } {
            stage.extend_from_slice(&v.to_le_bytes());
        }
    }
    if bad_tris > 0 {
        static BAD_MESHLET: AtomicU64 = AtomicU64::new(0);
        if BAD_MESHLET.fetch_add(1, Ordering::Relaxed) < 8 {
            tracing::warn!(
                ib = format_args!("{ib_va:#x}"),
                tris,
                bad_tris,
                num_meshlets,
                vertex_count,
                "hwrt: meshlet IB had out-of-range triangles (degenerated)"
            );
        }
    }
    Some((stage_off, tris * 3))
}

/// Decodes a title 24-24-16 quantized 3D vertex buffer (`VertexFormat == 16`,
/// `DXGI_FORMAT_R32G32_FLOAT`, 8 bytes/vertex) into standard
/// `DXGI_FORMAT_R32G32B32_FLOAT` (`stride = 12`) appended into `stage`.
///
/// Quantization header lives at `vb_va - 0x20` (`XboxBvhBuilder.dll` binds
/// `vb_va - 0x80` and reads `+0x60` and `+0x70`):
/// - `vb - 0x20`: `bias: [f32; 3]`, `swizzle: u32` (`0`, `1`, `2`)
/// - `vb - 0x10`: `scale: [f32; 3]`
fn decode_title_quant24_vb(
    vb_va: u64,
    vcount: u32,
    stride: u64,
    stage: &mut Vec<u8>,
) -> Option<(u64, [f32; 3], [f32; 3], u32, [f32; 3])> {
    let actual_stride = (stride & 0x7FFF).max(8);
    if vb_va < 0x20 || vcount == 0 {
        return None;
    }
    let all = title_bytes(vb_va - 0x20, 0x20 + u64::from(vcount - 1) * actual_stride + 8)?;
    let (head, vertices) = all.split_at(0x20);
    let three = |at: usize| [0, 4, 8].map(|k| f32::from_bits(word(head, at + k)));
    let (bias, swizzle, scale) = (three(0), word(head, 12), three(16));
    if !bias.iter().all(|f| f.is_finite()) || !scale.iter().all(|f| f.is_finite()) {
        return None;
    }
    let order = match swizzle {
        0 => [2, 1, 0],
        1 => [1, 2, 0],
        _ => [0, 1, 2],
    };

    let stage_off = align_stage(stage);
    stage.reserve((vcount as usize) * 12);
    for v in vertices.chunks(actual_stride as usize) {
        let (w0, w1) = (word(v, 0), word(v, 4));
        let q = [w0 >> 8, ((w1 & 0xFFFF) << 8) | (w0 & 0xFF), w1 >> 16];
        for k in order {
            stage.extend_from_slice(&scale[k].mul_add(q[k] as f32, bias[k]).to_le_bytes());
        }
    }
    let first_pos = [0, 4, 8].map(|k| f32::from_bits(word(&stage[stage_off as usize..], k)));
    Some((stage_off, bias, scale, swizzle, first_pos))
}

// ---------------------------------------------------------------------------
// GPU instance-VA remap compute shader (`console_blas_va -> host_blas_va`)
// ---------------------------------------------------------------------------

/// Remaps `D3D12_RAYTRACING_INSTANCE_DESC::AccelerationStructure` (+0x38)
/// from console BLAS GPU VA to host DXR BLAS GPU VA via a power-of-2 linear
/// probing hash table. An instance without a BLAS stays so (VA and mask 0); one
/// whose BLAS we do not have gets a stand-in no ray hits
/// ([`HwRtManager::build_stand_in`]). It had none either until 2026-12-25: in a
/// test, a ray traced through a scene of nothing but such an instance had the
/// card stop responding (seen once, RX 9070 XT), and the title builds many scenes
/// of one instance.
const REMAP_HLSL: &str = r#"
#define RS "RootConstants(num32BitConstants=6, b0), SRV(t0), SRV(t1), UAV(u0), UAV(u1), UAV(u2)"

cbuffer Params : register(b0) {
    uint num_instances;
    uint table_mask;
    uint src_bias;
    // Non-zero: each instance's console BLAS address goes to g_seen (liveness sampling).
    uint seen_on;
    // The stand-in for a BLAS that is not in the table.
    uint2 stand_in;
};
ByteAddressBuffer g_src : register(t0);
ByteAddressBuffer g_table : register(t1);
RWByteAddressBuffer g_dst : register(u0);
RWByteAddressBuffer g_stats : register(u1);
RWByteAddressBuffer g_seen : register(u2);

uint hash_u64(uint lo, uint hi) {
    uint h = lo ^ (hi * 0x9e3779b9u);
    h ^= h >> 16;
    h *= 0x85ebca6bu;
    h ^= h >> 13;
    h *= 0xc2b2ae35u;
    h ^= h >> 16;
    return h;
}

groupshared uint gs_matched;

[RootSignature(RS)]
[numthreads(64, 1, 1)]
void remap(uint3 tid : SV_DispatchThreadID, uint gtid : SV_GroupIndex) {
    if (gtid == 0) {
        gs_matched = 0;
    }
    GroupMemoryBarrierWithGroupSync();

    uint idx = tid.x;
    if (idx < num_instances) {
        uint src_off = src_bias + idx * 64;
        uint dst_off = idx * 64;

        uint4 d0 = g_src.Load4(src_off + 0);
        uint4 d1 = g_src.Load4(src_off + 16);
        uint4 d2 = g_src.Load4(src_off + 32);
        uint4 d3 = g_src.Load4(src_off + 48);

        uint c_lo = d3.z;
        uint c_hi = d3.w;
        if (seen_on != 0) {
            g_seen.Store2(idx * 8, uint2(c_lo, c_hi));
        }
        uint h_lo = 0;
        uint h_hi = 0;
        bool found = false;

        if ((c_lo | c_hi) != 0) {
            uint slot = hash_u64(c_lo, c_hi) & table_mask;
            // Probe up to 64 slots (table load factor <= 0.5).
            [loop]
            for (uint step = 0; step < 64; ++step) {
                uint4 entry = g_table.Load4(((slot + step) & table_mask) * 16);
                if ((entry.x | entry.y) == 0) {
                    break;
                }
                if (entry.x == c_lo && entry.y == c_hi) {
                    h_lo = entry.z;
                    h_hi = entry.w;
                    found = true;
                    break;
                }
            }
        }

        if (found) {
            d3.z = h_lo;
            d3.w = h_hi;
            uint dummy;
            InterlockedAdd(gs_matched, 1, dummy);
        } else if ((c_lo | c_hi) != 0) {
            d3.zw = stand_in;
            uint prev;
            g_stats.InterlockedAdd(4, 1, prev);
            if (prev == 0) {
                g_stats.Store2(8, uint2(c_lo, c_hi));
            }
        } else {
            // Mask off InstanceMask (high 8 bits of dword 12 = d3.x) and clear VA.
            d3.x &= 0x00FFFFFFu;
            d3.z = 0;
            d3.w = 0;
        }

        g_dst.Store4(dst_off + 0, d0);
        g_dst.Store4(dst_off + 16, d1);
        g_dst.Store4(dst_off + 32, d2);
        g_dst.Store4(dst_off + 48, d3);
    }

    GroupMemoryBarrierWithGroupSync();
    if (gtid == 0 && gs_matched != 0) {
        uint dummy;
        g_stats.InterlockedAdd(0, gs_matched, dummy);
    }
}
"#;

#[inline]
fn hash_u64(va: u64) -> u32 {
    let lo = va as u32;
    let hi = (va >> 32) as u32;
    let mut h = lo ^ hi.wrapping_mul(0x9e37_79b9);
    h ^= h >> 16;
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2_ae35);
    h ^= h >> 16;
    h
}

// ---------------------------------------------------------------------------
// Host DXR Acceleration Structure Manager
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AsKind {
    Blas,
    Tlas,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum GeomKey {
    Triangles {
        flags: i32,
        has_transform: bool,
        index_format: i32,
        vertex_format: i32,
        index_count: u32,
        vertex_count: u32,
        /// Require identical host IB VA so index topology cannot change under
        /// a DXR 1.1 `PERFORM_UPDATE` refit.
        index_buffer: u64,
    },
    Aabbs {
        flags: i32,
        count: u64,
    },
}

fn geom_keys_from_descs(geoms: &[D3D12_RAYTRACING_GEOMETRY_DESC]) -> Vec<GeomKey> {
    geoms
        .iter()
        .map(|g| {
            if g.Type == D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES {
                // SAFETY: `Type == TRIANGLES`.
                let tri = unsafe { &g.Anonymous.Triangles };
                GeomKey::Triangles {
                    flags: g.Flags.0,
                    has_transform: tri.Transform3x4 != 0,
                    index_format: tri.IndexFormat.0,
                    vertex_format: tri.VertexFormat.0,
                    index_count: tri.IndexCount,
                    vertex_count: tri.VertexCount,
                    index_buffer: tri.IndexBuffer,
                }
            } else {
                // SAFETY: `Type == PROCEDURAL_PRIMITIVE_AABBS`.
                let aabb = unsafe { &g.Anonymous.AABBs };
                GeomKey::Aabbs {
                    flags: g.Flags.0,
                    count: aabb.AABBCount,
                }
            }
        })
        .collect()
}

struct PreparedBlas<'a> {
    dest_va: u64,
    source_va: u64,
    #[cfg(feature = "diagnostics")]
    is_rehydrate: bool,
    was_update_req: bool,
    flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
    geoms: Vec<D3D12_RAYTRACING_GEOMETRY_DESC>,
    patches: Vec<(usize, u8)>,
    postbuild: &'a [(u64, u32)],
}

struct ReadyBlas<'a> {
    #[cfg(feature = "diagnostics")]
    dest_va: u64,
    #[cfg(feature = "diagnostics")]
    is_rehydrate: bool,
    was_update_req: bool,
    is_refit: bool,
    flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
    geoms: Vec<D3D12_RAYTRACING_GEOMETRY_DESC>,
    dest_as: Arc<HostAs>,
    src_as: Option<Arc<HostAs>>,
    source_gpu_va: u64,
    scratch_off: u64,
    postbuild: &'a [(u64, u32)],
}

struct HostAs {
    kind: AsKind,
    /// The title address it was made for.
    va: u64,
    /// The list that builds it is being submitted. A table or a slot names it only from then
    /// on: lists are translated ahead, and one submitted before that one would name memory
    /// nothing is built in yet.
    ready: AtomicBool,
    /// BLAS only: what `va` named before, until then.
    before: Mutex<Option<Arc<HostAs>>>,
    buffer: ID3D12Resource,
    gpu_va: u64,
    size: u64,
    allow_update: bool,
    base_flags: i32,
    update_scratch: u64,
    geom_keys: Vec<GeomKey>,
    num_descs: u32,
    /// [`now_ms`] when it was last built, refitted or (BLAS) named by a sampled
    /// TLAS on the card ([`HwRtManager::harvest`]); a TLAS: when it was last built.
    seen_ms: AtomicU64,
    /// TLAS only: structures let go while this TLAS's last build may still name
    /// them. Kept until its next build is recorded, then held by that list until
    /// it has run (so no trace walks into a freed BLAS).
    graveyard: Mutex<Vec<Arc<HostAs>>>,
    /// The addresses `as_map` holds it under: more than one (a copy,
    /// [`HwRtManager::execute_copy`]) and it is never built or refitted in place, nor
    /// let go for the budget. (Not the count of its holders: the BLAS a TLAS's last
    /// build named hold it too, `tlas_named`.)
    aliases: AtomicU32,
}

impl HostAs {
    /// What a list submitted now may name at `va`: this one if it is [`HostAs::ready`], else
    /// what was there before it.
    fn on_card(self: &Arc<Self>, va: u64) -> Option<Arc<HostAs>> {
        if self.ready.load(Ordering::Acquire) {
            return Some(self.clone());
        }
        // (A copy of one not built yet: at the copy's address nothing is known.)
        if self.va != va {
            return None;
        }
        let before = self.before.lock().unwrap_or_else(|e| e.into_inner()).clone();
        before?.on_card(va)
    }

    /// The list that builds it is being submitted.
    fn submitted(&self) {
        self.ready.store(true, Ordering::Release);
        let before = self.before.lock().unwrap_or_else(|e| e.into_inner()).take();
        drop(before);
    }

    fn stamp(&self) {
        self.seen_ms.fetch_max(now_ms(), Ordering::Relaxed);
    }

    /// Under another address too ([`HostAs::aliases`]).
    fn shared(&self) -> bool {
        self.aliases.load(Ordering::Relaxed) > 1
    }

    /// Taken out of `as_map` under one of its addresses.
    fn unmapped(&self) {
        let _ = self.aliases.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| Some(n.saturating_sub(1)));
    }
}

/// Milliseconds since the first call: the clock of [`HostAs::seen_ms`].
fn now_ms() -> u64 {
    static T0: OnceLock<std::time::Instant> = OnceLock::new();
    T0.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

/// A BLAS no sampled TLAS named and nothing built or refitted for this long is let
/// go (its build kept, so it is built again if a TLAS names it later);
/// `VICTORY_HW_RT_IDLE_S`, default 30 s, 0: never (and no sampling).
fn idle_ms() -> u64 {
    static MS: OnceLock<u64> = OnceLock::new();
    *MS.get_or_init(|| {
        std::env::var("VICTORY_HW_RT_IDLE_S")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(30)
            .saturating_mul(1000)
    })
}

/// What the BLAS on the card may take together before those no sampled TLAS named
/// for longest are let go ahead of [`idle_ms`] (their builds kept, as there):
/// `VICTORY_HW_RT_BUDGET_MB`, default 768, 0: no limit.
///
/// 2026-12-02, an RX 9070 XT (16 GB): where the opening gives way to the open
/// world the title builds some 10,000 BLAS in half a minute and names a part of
/// them. With [`idle_ms`] alone they stood at 3,000 MB, the card 2 GB over its
/// budget, and a frame's time on the card went from 3 ms to 30-58 ms; let go
/// after a second unnamed they stood at 300 MB and it stayed at 3 ms.
fn budget_bytes() -> u64 {
    static BYTES: OnceLock<u64> = OnceLock::new();
    *BYTES.get_or_init(|| budget_of(std::env::var("VICTORY_HW_RT_BUDGET_MB").ok().as_deref()))
}

/// [`budget_bytes`] of the variable's value.
fn budget_of(value: Option<&str>) -> u64 {
    value.and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(768).saturating_mul(1 << 20)
}

/// A BLAS a sampled TLAS named this lately is not let go for the budget: a TLAS
/// is sampled every [`SAMPLE_EVERY_MS`] and read when that submission has run, so
/// what a scene names now was seen well within this.
const BUDGET_FLOOR_MS: u64 = 1_500;

/// The BLAS to let go for the budget: of `ours` (last seen, bytes, address: the
/// ones we may let go) those seen longest ago, until the `live` bytes are within
/// `budget`, and none seen at or after `seen_before`.
fn over_budget(mut ours: Vec<(u64, u64, u64)>, mut live: u64, budget: u64, seen_before: u64) -> Vec<u64> {
    let mut gone = Vec::new();
    ours.sort_unstable();
    for (seen, bytes, va) in ours {
        if live <= budget || seen >= seen_before {
            break;
        }
        live = live.saturating_sub(bytes);
        gone.push(va);
    }
    gone
}

/// How often each TLAS (by its address) has its instances' BLAS addresses
/// copied back from the card; read once the submission that copies them has run.
/// (2026-11-30 drive: 970 BLAS named again after being let go in 23 min, each
/// missing from the rays until read and built again: was 250 ms.)
const SAMPLE_EVERY_MS: u64 = 150;
/// A sample whose list was not submitted for this long is given up.
const SAMPLE_LOST_MS: u64 = 10_000;
/// Readback buffers in flight at most (a sample is skipped when all are busy).
const SAMPLE_SLOTS: usize = 32;
/// A TLAS not built for this long has its graveyard let go (the title builds
/// its TLAS every frame; one it stopped building is no longer traced).
const STALE_TLAS_MS: u64 = 10_000;
/// Structures built again from kept builds per harvest at most.
const REBUILDS_PER_HARVEST: usize = 256;

/// One sampled TLAS build's instance BLAS addresses on their way back.
struct SeenSlot {
    rb: ID3D12Resource,
    ptr: *const u64,
    cap: u64,
    /// Instances copied (0: the slot is free).
    n: u32,
    recorded_ms: u64,
    /// The submission that copies them ([`crate::host::submissions`]; 0: not submitted yet).
    sent: Arc<AtomicU64>,
}

/// What to do with a sample recorded `age` ms ago and sent as submission `sent`, with those
/// up to `finished` run: read it (true), give it up (false), or wait. (Read by the clock, as
/// until 2026-12-24, a late one gave the addresses of an older sample, and meshes the title
/// had let go of were built again from memory that held something else.)
fn sample_due(age: u64, sent: u64, finished: u64) -> Option<bool> {
    match sent {
        0 => (age > SAMPLE_LOST_MS).then_some(false),
        _ => (sent <= finished).then_some(true),
    }
}

/// The liveness sampling's buffers and clocks ([`HwRtManager::harvest`]).
#[derive(Default)]
struct Liveness {
    /// Where the remap shader writes the console BLAS address of every instance
    /// when sampling (UAV state between lists).
    seen: Option<(ID3D12Resource, u64)>,
    slots: Vec<SeenSlot>,
    /// TLAS address and when it was last sampled.
    sampled: Vec<(u64, u64)>,
    /// The first and the last harvest that named a structure we have (0: none
    /// yet): nothing is let go unless sampling works.
    first_ok_ms: u64,
    last_ok_ms: u64,
    last_sweep_ms: u64,
}

// SAFETY: D3D12 resources are free-threaded; the mapped pointers are only read
// under the `Mutex`.
unsafe impl Send for Liveness {}

// SAFETY: D3D12 resources are free-threaded.
unsafe impl Send for HostAs {}
// SAFETY: as above.
unsafe impl Sync for HostAs {}

impl Drop for HostAs {
    fn drop(&mut self) {
        // Defer GPU resource release past in-flight submissions.
        retire_resource(self.buffer.clone());
    }
}

struct ScratchPool {
    scratch: Option<(ID3D12Resource, u64)>,
    instances: Option<(ID3D12Resource, u64)>,
    postbuild: ID3D12Resource,
    stats: ID3D12Resource,
    stats_rb: Option<(ID3D12Resource, *const u32)>,
}

// SAFETY: D3D12 resources and persistently mapped readback pointer are
// free-threaded; accessed under `Mutex`.
unsafe impl Send for ScratchPool {}

/// CPU-cached linear-probing BLAS remap hash table (`console_va -> host_va`).
/// Rebuilt in cached RAM only when `as_map_version` changes, then copied
/// sequentially (write-only) into each TLAS upload buffer with zero WC reads.
#[derive(Default)]
struct CachedBlasTable {
    version: u64,
    cap: u32,
    entries: Vec<[u64; 2]>,
    /// The structures `entries` names: what a TLAS built with this table may point at.
    named: Arc<Vec<Arc<HostAs>>>,
}

struct DecodedIb {
    buffer: ID3D12Resource,
    gpu_va: u64,
    icount: u32,
    /// [`now_ms`] of its last use: one unused for [`idle_ms`] is let go (`sweep`).
    used_ms: AtomicU64,
}

// SAFETY: D3D12 resources are free-threaded.
unsafe impl Send for DecodedIb {}
// SAFETY: as above.
unsafe impl Sync for DecodedIb {}

impl Drop for DecodedIb {
    fn drop(&mut self) {
        retire_resource(self.buffer.clone());
    }
}

struct HwRtManager {
    device: ID3D12Device,
    device5: ID3D12Device5,
    remap_root: ID3D12RootSignature,
    remap_pso: ID3D12PipelineState,
    empty_tlas: Arc<HostAs>,
    /// What instances name whose BLAS we do not have ([`REMAP_HLSL`]), and the corners
    /// it is built of ([`stand_in_mesh`]).
    stand_in: Arc<HostAs>,
    stand_in_corners: ID3D12Resource,
    as_map: RwLock<BTreeMap<u64, Arc<HostAs>>>,
    /// Monotonically incremented whenever a BLAS `console_va -> host_va`
    /// mapping is inserted, replaced with a new GPU VA, copied, or evicted.
    as_map_version: AtomicU64,
    blas_table: Mutex<CachedBlasTable>,
    /// Cache of decoded title meshlet index buffers (`(ib_va, icount, vcount, flip)` -> UPLOAD buffer).
    /// Skinned dynamic BLAS updates reuse the same immutable meshlet IB every frame.
    decoded_ibs: RwLock<BTreeMap<(u64, u32, u32, bool), Arc<DecodedIb>>>,
    /// Cache of scanned `max_idx` for standard (non-meshlet) index buffers so
    /// per-frame dynamic BLAS updates skip linear CPU scans.
    validated_ibs: RwLock<BTreeMap<(u64, u32, i32), u32>>,
    pool: Mutex<ScratchPool>,
    /// Liveness sampling ([`HwRtManager::harvest`]).
    live: Mutex<Liveness>,
    /// The last full build (not an update) of every BLAS address, kept so a
    /// structure let go for being idle can be built again if a TLAS names it.
    recipes: Mutex<HashMap<u64, OwnedBuild>>,
    /// By TLAS address: the BLAS its last build's table named ([`CachedBlasTable::named`]),
    /// held until the table of its next build is filled. A BLAS let go (idle, over the
    /// budget, outgrown, or with the title's buffer) is so freed only once no TLAS on the
    /// card can still point at it: the swap happens while the submission that builds the
    /// new TLAS is prepared, which already counts as started, so what is dropped there is
    /// retired after it and every earlier one has run.
    ///
    /// 2026-12-02: without this, BLAS were freed while a TLAS built before still named
    /// them (one built once and traced on, or one whose next build was not yet on the
    /// card): page faults "inside freed hwrt structure" and the device lost (0x887A0006)
    /// where the opening gives way to the open world, in 4 of 7 runs that got that far.
    tlas_named: Mutex<BTreeMap<u64, Arc<Vec<Arc<HostAs>>>>>,
}

// SAFETY: D3D12 devices, roots, PSOs and synchronized maps are free-threaded.
unsafe impl Send for HwRtManager {}
// SAFETY: as above.
unsafe impl Sync for HwRtManager {}

static STATS: [AtomicU64; 23] = [const { AtomicU64::new(0) }; 23];
// 0: blas_builds, 1: blas_refits, 2: tlas_builds, 3: rehydrates, 4: copies,
// 5: evictions, 6: tlas_hits, 7: tlas_misses, 8: decoded_quant24_vbs,
// 9: decoded_meshlet_ibs, 10: blas_update_fallbacks, 11: blas_waves,
// 12: blas_prep_us, 13: tlas_prep_us, 14: bytes let go with evictions,
// 15: title buffer releases that held something of ours, 16: BLAS let go for
// being idle, 17: built again from a kept build, 18: samples read, 19: sampled
// instances naming a structure we did not have, 20: BLAS let go for the budget,
// 21: meshes left out of a structure (not decoded, of a kind we cannot build, not
// in memory we follow, with an index past their vertices); those without one whole
// triangle or box are not counted, 22: of those, in structures built again from a
// kept build (17), whose mesh the title may have let go of since

fn create_default_buffer(
    device: &ID3D12Device,
    bytes: u64,
    flags: D3D12_RESOURCE_FLAGS,
    state: D3D12_RESOURCE_STATES,
) -> windows::core::Result<ID3D12Resource> {
    static SMALL: crate::host::small::Small = crate::host::small::Small::new(false);
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes.max(256).next_multiple_of(256),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    };
    let mut res = SMALL.buffer(device, &desc, state);
    if res.is_none() {
        // SAFETY: plain committed default buffer creation.
        unsafe {
            device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_DEFAULT,
                    ..Default::default()
                },
                D3D12_HEAP_FLAG_NONE,
                &desc,
                state,
                None,
                &mut res,
            )?;
        }
    }
    // (Named for a removed device's fault report: `VICTORY_D3D12_DRED`.)
    #[cfg(feature = "diagnostics")]
    if let Some(res) = &res {
        let name = if state == D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE {
            windows::core::w!("hwrt structure")
        } else {
            windows::core::w!("hwrt work buffer")
        };
        // SAFETY: a live resource and a constant string.
        let _ = unsafe { res.SetName(name) };
    }
    res.ok_or_else(windows::core::Error::empty)
}

/// One triangle a billionth of a unit wide at its instance's origin (its corners in
/// `corners`): valid in every way, and as good as never hit by a ray. From more than
/// a hundredth of a unit away its three corners are one point to a ray's numbers.
/// (The instance keeps its mask: without one it may be as if it were not there.)
fn stand_in_mesh(corners: &ID3D12Resource) -> D3D12_RAYTRACING_GEOMETRY_DESC {
    D3D12_RAYTRACING_GEOMETRY_DESC {
        Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
        Flags: D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE,
        Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
            Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                VertexCount: 3,
                VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                    // SAFETY: a live buffer.
                    StartAddress: unsafe { corners.GetGPUVirtualAddress() },
                    StrideInBytes: 12,
                },
                ..Default::default()
            },
        },
    }
}

/// An upload buffer holding `bytes`. (Not the host's own: the host is still being
/// made when the manager is.)
fn create_upload(device: &ID3D12Device, bytes: &[u8]) -> windows::core::Result<ID3D12Resource> {
    let mut res: Option<ID3D12Resource> = None;
    // SAFETY: plain committed UPLOAD buffer creation + one-shot fill + Unmap.
    unsafe {
        device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_UPLOAD,
                ..Default::default()
            },
            D3D12_HEAP_FLAG_NONE,
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: (bytes.len() as u64).max(256).next_multiple_of(256),
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            },
            D3D12_RESOURCE_STATE_GENERIC_READ,
            None,
            &mut res,
        )?;
        let buffer = res.ok_or_else(windows::core::Error::empty)?;
        let mut ptr = std::ptr::null_mut();
        buffer.Map(0, None, Some(&mut ptr))?;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.cast::<u8>(), bytes.len());
        buffer.Unmap(0, None);
        Ok(buffer)
    }
}

/// A persistently mapped readback buffer of `bytes`, created in the copy-dest state.
fn create_readback(device: &ID3D12Device, bytes: u64) -> Option<(ID3D12Resource, *mut std::ffi::c_void)> {
    let mut res: Option<ID3D12Resource> = None;
    // SAFETY: plain readback buffer creation + persistent map.
    unsafe {
        device
            .CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_READBACK,
                    ..Default::default()
                },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: bytes,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut res,
            )
            .ok()?;
    }
    let rb = res?;
    let mut ptr = std::ptr::null_mut();
    // SAFETY: valid readback buffer mapping.
    unsafe { rb.Map(0, None, Some(&mut ptr)) }.ok()?;
    (!ptr.is_null()).then_some((rb, ptr))
}

/// A transition barrier of all of `resource` (not held by the barrier).
fn transition(
    resource: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                // SAFETY: a borrowed interface pointer, alive for the barrier's use.
                pResource: unsafe { std::mem::transmute_copy(resource) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

impl HwRtManager {
    fn new(device: &ID3D12Device) -> windows::core::Result<Self> {
        let device5: ID3D12Device5 = device.cast()?;
        let code = crate::host::compile(REMAP_HLSL, s!("remap"), s!("cs_5_1"))?;
        // SAFETY: compiled shader carries its own root signature.
        let (remap_root, remap_pso) = unsafe {
            let root: ID3D12RootSignature = device.CreateRootSignature(0, &code)?;
            let pso: ID3D12PipelineState =
                device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE {
                        pShaderBytecode: code.as_ptr().cast(),
                        BytecodeLength: code.len(),
                    },
                    ..Default::default()
                })?;
            (root, pso)
        };

        // Build one valid 0-instance empty TLAS so unbound/missing TLAS slots
        // cleanly miss every ray without page faulting.
        let empty_tlas = Self::build_empty_tlas(device, &device5)?;
        let (stand_in, stand_in_corners) = Self::build_stand_in(device, &device5)?;
        let postbuild = create_default_buffer(
            device,
            4096,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        )?;
        let stats = create_default_buffer(
            device,
            256,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        )?;
        let stats_rb = {
            let mut res: Option<ID3D12Resource> = None;
            // SAFETY: plain readback buffer creation + persistent map.
            let ok = unsafe {
                device.CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_READBACK,
                        ..Default::default()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                        Width: 256,
                        Height: 1,
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                        ..Default::default()
                    },
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut res,
                )
            }
            .is_ok();
            if ok && let Some(rb) = res {
                let mut ptr = std::ptr::null_mut();
                // SAFETY: valid readback buffer mapping.
                if unsafe { rb.Map(0, None, Some(&mut ptr)) }.is_ok() && !ptr.is_null() {
                    Some((rb, ptr.cast::<u32>() as *const u32))
                } else {
                    None
                }
            } else {
                None
            }
        };

        tracing::info!(
            tier = raytracing_tier(device).0,
            empty_tlas = format_args!("{:#x}", empty_tlas.gpu_va),
            "hardware DXR 1.1 RT manager initialized (VICTORY_HW_RT=1)"
        );

        Ok(HwRtManager {
            device: device.clone(),
            device5,
            remap_root,
            remap_pso,
            empty_tlas,
            stand_in,
            stand_in_corners,
            as_map: RwLock::new(BTreeMap::new()),
            as_map_version: AtomicU64::new(1),
            blas_table: Mutex::new(CachedBlasTable::default()),
            decoded_ibs: RwLock::new(BTreeMap::new()),
            validated_ibs: RwLock::new(BTreeMap::new()),
            pool: Mutex::new(ScratchPool {
                scratch: None,
                instances: None,
                postbuild,
                stats,
                stats_rb,
            }),
            live: Mutex::new(Liveness::default()),
            recipes: Mutex::new(HashMap::new()),
            tlas_named: Mutex::new(BTreeMap::new()),
        })
    }

    fn build_empty_tlas(
        device: &ID3D12Device,
        device5: &ID3D12Device5,
    ) -> windows::core::Result<Arc<HostAs>> {
        let inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
            Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL,
            Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
            NumDescs: 0,
            DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
            Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                InstanceDescs: 0,
            },
        };
        Self::build_at_once(device, device5, AsKind::Tlas, inputs)
    }

    /// A structure of nothing but [`stand_in_mesh`], and its corners.
    fn build_stand_in(device: &ID3D12Device, device5: &ID3D12Device5) -> windows::core::Result<(Arc<HostAs>, ID3D12Resource)> {
        const WIDE: f32 = 1.0 / (1u32 << 30) as f32;
        let corners: [f32; 9] = [0.0, 0.0, 0.0, WIDE, 0.0, 0.0, 0.0, WIDE, 0.0];
        let corners = create_upload(device, &corners.map(f32::to_le_bytes).concat())?;
        let geometry = stand_in_mesh(&corners);
        let inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
            Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
            Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
            NumDescs: 1,
            DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
            Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { pGeometryDescs: &geometry },
        };
        Ok((Self::build_at_once(device, device5, AsKind::Blas, inputs)?, corners))
    }

    /// Builds a structure of `inputs` on a queue of its own and waits for it (what
    /// the inputs name may go then).
    fn build_at_once(
        device: &ID3D12Device,
        device5: &ID3D12Device5,
        kind: AsKind,
        inputs: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
    ) -> windows::core::Result<Arc<HostAs>> {
        let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
        // SAFETY: valid inputs and out pointer.
        unsafe { device5.GetRaytracingAccelerationStructurePrebuildInfo(&inputs, &mut info) };
        let size = info.ResultDataMaxSizeInBytes.max(256);
        let buffer = create_default_buffer(
            device,
            size,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
        )?;
        let scratch = create_default_buffer(
            device,
            info.ScratchDataSizeInBytes.max(256),
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        )?;
        // SAFETY: one-shot build on a temporary direct queue, waited for.
        let gpu_va = unsafe {
            let gpu_va = buffer.GetGPUVirtualAddress();
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                ..Default::default()
            })?;
            let alloc: ID3D12CommandAllocator =
                device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
            let list: ID3D12GraphicsCommandList4 =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)?;
            list.BuildRaytracingAccelerationStructure(
                &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                    DestAccelerationStructureData: gpu_va,
                    Inputs: inputs,
                    SourceAccelerationStructureData: 0,
                    ScratchAccelerationStructureData: scratch.GetGPUVirtualAddress(),
                },
                None,
            );
            list.Close()?;
            let cl: ID3D12CommandList = list.cast()?;
            queue.ExecuteCommandLists(&[Some(cl)]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
            queue.Signal(&fence, 1)?;
            while fence.GetCompletedValue() < 1 {
                std::thread::yield_now();
            }
            gpu_va
        };
        Ok(Arc::new(HostAs {
            kind,
            va: 0,
            ready: AtomicBool::new(true),
            before: Mutex::new(None),
            buffer,
            gpu_va,
            size,
            allow_update: false,
            base_flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE.0,
            update_scratch: 0,
            geom_keys: Vec::new(),
            num_descs: 0,
            seen_ms: AtomicU64::new(now_ms()),
            graveyard: Mutex::new(Vec::new()),
            aliases: AtomicU32::new(1),
        }))
    }

    fn ensure_scratch(&self, list: &HostList, bytes: u64) -> Option<ID3D12Resource> {
        let need = bytes.max(256).next_multiple_of(65536);
        let mut pool = self.pool.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((ref buf, cap)) = pool.scratch
            && cap >= need
        {
            list.keep(buf);
            return Some(buf.clone());
        }
        let alloc = need.next_power_of_two().max(4 << 20);
        let buf = create_default_buffer(
            &self.device,
            alloc,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        )
        .ok()?;
        if let Some((old, _)) = pool.scratch.replace((buf.clone(), alloc)) {
            retire_resource(old);
        }
        list.keep(&buf);
        Some(buf)
    }

    fn ensure_instances(&self, list: &HostList, bytes: u64) -> Option<ID3D12Resource> {
        let need = bytes.max(256).next_multiple_of(4096);
        let mut pool = self.pool.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((ref buf, cap)) = pool.instances
            && cap >= need
        {
            list.keep(buf);
            return Some(buf.clone());
        }
        let alloc = need.next_power_of_two().max(256 << 10);
        let buf = create_default_buffer(
            &self.device,
            alloc,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        )
        .ok()?;
        if let Some((old, _)) = pool.instances.replace((buf.clone(), alloc)) {
            retire_resource(old);
        }
        list.keep(&buf);
        Some(buf)
    }

    /// Allocates or reuses a `HostAs` buffer for `console_va`.
    /// Never overwrites a buffer shared with a compacted/cloned copy
    /// ([`HostAs::aliases`]).
    #[allow(clippy::too_many_arguments)]
    fn alloc_or_reuse_as(
        &self,
        console_va: u64,
        kind: AsKind,
        size: u64,
        allow_update: bool,
        base_flags: i32,
        update_scratch: u64,
        geom_keys: Vec<GeomKey>,
        num_descs: u32,
        force_new: bool,
    ) -> Option<Arc<HostAs>> {
        let need = size.max(256).next_multiple_of(256);
        if !force_new {
            let map = self.as_map.read().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = map.get(&console_va)
                && existing.kind == kind
                && existing.size >= need
                && (kind == AsKind::Tlas
                    || (existing.allow_update == allow_update
                        && existing.base_flags == base_flags
                        && existing.update_scratch == update_scratch
                        && existing.num_descs == num_descs
                        && existing.geom_keys == geom_keys))
                && !existing.shared()
            {
                existing.stamp();
                return Some(existing.clone());
            }
        }
        // Round TLAS capacity up to a power of two so per-frame instance count
        // fluctuations reuse the same VRAM buffer and host GPU VA in place.
        let alloc_size = if kind == AsKind::Tlas {
            need.next_power_of_two().max(4096)
        } else {
            need
        };
        let buffer = create_default_buffer(
            &self.device,
            alloc_size,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
        )
        .ok()?;
        // SAFETY: live resource.
        let gpu_va = unsafe { buffer.GetGPUVirtualAddress() };
        let entry = Arc::new(HostAs {
            kind,
            va: console_va,
            ready: AtomicBool::new(false),
            before: Mutex::new(None),
            buffer,
            gpu_va,
            size: alloc_size,
            allow_update,
            base_flags,
            update_scratch,
            geom_keys,
            num_descs,
            seen_ms: AtomicU64::new(now_ms()),
            graveyard: Mutex::new(Vec::new()),
            aliases: AtomicU32::new(1),
        });
        let replaced = {
            let mut map = self.as_map.write().unwrap_or_else(|e| e.into_inner());
            let replaced = map.insert(console_va, entry.clone());
            if kind == AsKind::Blas {
                let before = replaced.clone().filter(|old| old.kind == AsKind::Blas);
                *entry.before.lock().unwrap_or_else(|e| e.into_inner()) = before;
            }
            replaced
        };
        if let Some(old) = &replaced {
            old.unmapped();
        }
        // A TLAS outgrown keeps what its last build may name until the new one's next build.
        if let Some(old) = replaced
            && old.kind == AsKind::Tlas
        {
            let held = std::mem::take(&mut *old.graveyard.lock().unwrap_or_else(|e| e.into_inner()));
            entry.graveyard.lock().unwrap_or_else(|e| e.into_inner()).extend(held);
        }
        // (Lists thrown away build none of theirs: only the last two not built yet are kept.)
        let pending = |of: &Arc<HostAs>| {
            of.before.lock().unwrap_or_else(|e| e.into_inner()).clone().filter(|old| !old.ready.load(Ordering::Acquire))
        };
        if let Some(last) = pending(&entry) {
            while let Some(older) = pending(&last) {
                let mut before = older.before.lock().unwrap_or_else(|e| e.into_inner());
                // (Sent meanwhile: it is the one to name until `last` is.)
                if older.ready.load(Ordering::Acquire) {
                    break;
                }
                let before = before.take();
                *last.before.lock().unwrap_or_else(|e| e.into_inner()) = before;
            }
        }
        Some(entry)
    }

    /// Populates `dst_ptr` (write-combined `UPLOAD` buffer of `cap` `[u64; 2]`
    /// slots) with a linear-probing `console_blas_va -> host_blas_va` hash
    /// table. Rebuilds the table in cached CPU RAM only when `as_map_version`
    /// changes, then issues one sequential write-only `memcpy` into WC memory.
    /// Gives the structures the table names (see [`HwRtManager::tlas_named`]).
    fn fill_blas_table(&self, cap: u32, dst_ptr: *mut [u64; 2]) -> Arc<Vec<Arc<HostAs>>> {
        let ver = self.as_map_version.load(Ordering::Acquire);
        let mut cached = self.blas_table.lock().unwrap_or_else(|e| e.into_inner());
        if cached.version != ver || cached.cap != cap || cached.entries.len() != cap as usize {
            cached.entries.resize(cap as usize, [0, 0]);
            cached.entries.fill([0, 0]);
            let mask = (cap - 1) as usize;
            let limit = (cap as usize * 3) / 4;
            let map = self.as_map.read().unwrap_or_else(|e| e.into_inner());
            let mut inserted = 0usize;
            let mut named = Vec::with_capacity(map.len());
            for (&c_va, entry) in map.iter() {
                if entry.kind != AsKind::Blas || c_va == 0 {
                    continue;
                }
                if inserted >= limit {
                    break;
                }
                let Some(entry) = entry.on_card(c_va) else { continue };
                let mut slot = (hash_u64(c_va) as usize) & mask;
                for _ in 0..64 {
                    if cached.entries[slot][0] == 0 {
                        cached.entries[slot] = [c_va, entry.gpu_va];
                        inserted += 1;
                        named.push(entry);
                        break;
                    }
                    slot = (slot + 1) & mask;
                }
            }
            cached.version = ver;
            cached.cap = cap;
            cached.named = Arc::new(named);
        }
        // SAFETY: `dst_ptr` points to `cap` writable `[u64; 2]` slots from `plane_upload`.
        unsafe {
            std::ptr::copy_nonoverlapping(cached.entries.as_ptr(), dst_ptr, cap as usize);
        }
        cached.named.clone()
    }

    /// Keeps the full builds among `builds` ([`HwRtManager::recipes`]); an update
    /// into another address takes its source's.
    fn keep_recipes(&self, builds: &[OwnedBuild]) {
        if idle_ms() == 0 {
            return;
        }
        let mut recipes = self.recipes.lock().unwrap_or_else(|e| e.into_inner());
        for b in builds {
            // (Descriptions we could not read are no build to repeat; one of nothing is.)
            if b.dest_va == 0 || b.is_tlas || (b.geometries.is_empty() && b.num_descs != 0) {
                continue;
            }
            // Xbox build flags carry the PC bits; 0x20 is PERFORM_UPDATE.
            if b.flags & 0x20 == 0 {
                recipes.insert(
                    b.dest_va,
                    OwnedBuild {
                        source_va: 0,
                        postbuild: Vec::new(),
                        ..b.clone()
                    },
                );
            } else if b.source_va != 0
                && b.source_va != b.dest_va
                && !recipes.contains_key(&b.dest_va)
                && let Some(mut r) = recipes.get(&b.source_va).cloned()
            {
                r.dest_va = b.dest_va;
                recipes.insert(b.dest_va, r);
            }
        }
        // Builds of addresses long gone: dropped when they pile up (a TLAS naming
        // one of those again is not expected; it would only miss its BLAS).
        if recipes.len() > 400_000 {
            let map = self.as_map.read().unwrap_or_else(|e| e.into_inner());
            recipes.retain(|va, _| map.contains_key(va));
        }
    }

    /// The buffer the remap shader writes each instance's BLAS address to (kept
    /// on `list`), and, when the TLAS at `tlas_va` is due a sample, the readback
    /// buffer to copy them into (its slot now in flight).
    fn sample_target(
        &self,
        list: &HostList,
        tlas_va: u64,
        n: u32,
        now: u64,
    ) -> Option<(ID3D12Resource, Option<ID3D12Resource>)> {
        let bytes = u64::from(n) * 8;
        let mut lv = self.live.lock().unwrap_or_else(|e| e.into_inner());
        let need = bytes.max(256);
        if lv.seen.as_ref().is_none_or(|(_, cap)| *cap < need) {
            let alloc = need.next_power_of_two().max(64 << 10);
            let buf = create_default_buffer(
                &self.device,
                alloc,
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            )
            .ok()?;
            if let Some((old, _)) = lv.seen.replace((buf, alloc)) {
                retire_resource(old);
            }
        }
        let seen = lv.seen.as_ref()?.0.clone();
        list.keep(&seen);
        let due = match lv.sampled.iter_mut().find(|(va, _)| *va == tlas_va) {
            Some((_, last)) if now.saturating_sub(*last) < SAMPLE_EVERY_MS => false,
            Some((_, last)) => {
                *last = now;
                true
            }
            None => {
                if lv.sampled.len() >= 64 {
                    lv.sampled.remove(0);
                }
                lv.sampled.push((tlas_va, now));
                true
            }
        };
        if !due || n == 0 {
            return Some((seen, None));
        }
        let slot = if let Some(i) = lv.slots.iter().position(|s| s.n == 0 && s.cap >= bytes) {
            Some(i)
        } else {
            let cap = bytes.next_power_of_two().max(64 << 10);
            let free_small = lv.slots.iter().position(|s| s.n == 0);
            if free_small.is_none() && lv.slots.len() >= SAMPLE_SLOTS {
                None
            } else if let Some((rb, ptr)) = create_readback(&self.device, cap) {
                let slot = SeenSlot {
                    rb,
                    ptr: ptr.cast::<u64>() as *const u64,
                    cap,
                    n: 0,
                    recorded_ms: 0,
                    sent: Arc::default(),
                };
                if let Some(i) = free_small {
                    // Free: its last copy has run, or its list keeps the old buffer.
                    let old = std::mem::replace(&mut lv.slots[i], slot);
                    retire_resource(old.rb);
                    Some(i)
                } else {
                    lv.slots.push(slot);
                    Some(lv.slots.len() - 1)
                }
            } else {
                None
            }
        };
        let Some(i) = slot else {
            return Some((seen, None));
        };
        let s = &mut lv.slots[i];
        s.n = n;
        s.recorded_ms = now;
        s.sent = Arc::default();
        let sent = s.sent.clone();
        // (The submission being prepared counts as begun.)
        list.defer_host(move || sent.store(crate::host::submissions().0, Ordering::Release));
        list.keep(&s.rb);
        Some((seen, Some(s.rb.clone())))
    }

    /// Liveness: reads the sampled TLAS instance addresses that have been
    /// copied, stamps the BLAS they name, and lets go of those idle for
    /// [`idle_ms`] ([`HwRtManager::sweep`]). Returns the kept builds of named
    /// BLAS we had let go, to build again before this TLAS.
    fn harvest(&self, now: u64) -> Vec<OwnedBuild> {
        let mut named: Vec<(u64, u64)> = Vec::new();
        {
            let mut lv = self.live.lock().unwrap_or_else(|e| e.into_inner());
            let finished = crate::host::submissions().1;
            for slot in lv.slots.iter_mut().filter(|s| s.n != 0) {
                let age = now.saturating_sub(slot.recorded_ms);
                match sample_due(age, slot.sent.load(Ordering::Acquire), finished) {
                    Some(true) => {}
                    Some(false) => {
                        slot.n = 0;
                        continue;
                    }
                    None => continue,
                }
                // SAFETY: persistently mapped readback buffer of `cap >= n * 8`
                // bytes, whose copy has run.
                let vas = unsafe { std::slice::from_raw_parts(slot.ptr, slot.n as usize) };
                named.extend(vas.iter().map(|&va| (va, slot.recorded_ms)));
                slot.n = 0;
                STATS[18].fetch_add(1, Ordering::Relaxed);
            }
        }
        let mut rebuild = Vec::new();
        if !named.is_empty() {
            // One per address, its newest stamp.
            named.sort_unstable_by_key(|&(va, t)| (va, std::cmp::Reverse(t)));
            named.dedup_by_key(|e| e.0);
            let mut missing = Vec::new();
            let mut known = 0u64;
            {
                let map = self.as_map.read().unwrap_or_else(|e| e.into_inner());
                // Classed at lookup, under both locks (`as_map`, then the title memory's).
                let mut title = crate::hwrt_title::lock();
                for &(va, t) in &named {
                    if va == 0 {
                        continue;
                    }
                    match map.get(&va) {
                        Some(e) if e.kind == AsKind::Blas => {
                            e.seen_ms.fetch_max(t, Ordering::Relaxed);
                            known += 1;
                        }
                        Some(_) => {}
                        None => {
                            missing.push(va);
                            if let Some(title) = title.as_mut() {
                                title.note(crate::hwrt_title::Kind::Missing, va);
                            }
                        }
                    }
                }
            }
            STATS[19].fetch_add(missing.len() as u64, Ordering::Relaxed);
            if known > 0 {
                let mut lv = self.live.lock().unwrap_or_else(|e| e.into_inner());
                if lv.first_ok_ms == 0 {
                    lv.first_ok_ms = now;
                }
                lv.last_ok_ms = now;
            }
            if !missing.is_empty() {
                let recipes = self.recipes.lock().unwrap_or_else(|e| e.into_inner());
                // (Taken before the lookups, so the rebuilds are classed as the title held them
                // when they were picked: a claim or free cannot come between.)
                let mut title = crate::hwrt_title::lock();
                rebuild.extend(
                    missing
                        .iter()
                        .filter_map(|va| recipes.get(va).cloned())
                        .take(REBUILDS_PER_HARVEST),
                );
                if let Some(title) = title.as_mut() {
                    for r in &rebuild {
                        title.note(crate::hwrt_title::Kind::Rebuilt, r.dest_va);
                    }
                }
            }
        }
        self.sweep(now);
        rebuild
    }

    /// At most once a second: lets go of BLAS idle for [`idle_ms`] (only while
    /// sampling works and has run that long), into the graveyard of every TLAS
    /// built lately; TLAS not built for [`STALE_TLAS_MS`] let their graveyard go.
    fn sweep(&self, now: u64) {
        let idle = idle_ms();
        let budget = budget_bytes();
        // (Both only while sampling works and has run as long as what it lets go was idle.)
        let (may_evict, may_budget) = {
            let mut lv = self.live.lock().unwrap_or_else(|e| e.into_inner());
            if now.saturating_sub(lv.last_sweep_ms) < 1000 {
                return;
            }
            lv.last_sweep_ms = now;
            let sampled = idle > 0 && lv.first_ok_ms != 0 && now.saturating_sub(lv.last_ok_ms) <= 3000;
            let run = now.saturating_sub(lv.first_ok_ms);
            (sampled && run >= idle, sampled && budget > 0 && run >= BUDGET_FLOOR_MS)
        };
        let cutoff = now.saturating_sub(idle);
        let mut gone: Vec<Arc<HostAs>> = Vec::new();
        let mut stale: Vec<Arc<HostAs>> = Vec::new();
        let mut for_budget = 0;
        {
            let mut map = self.as_map.write().unwrap_or_else(|e| e.into_inner());
            if may_evict {
                let keys: Vec<u64> = map
                    .iter()
                    .filter(|(_, e)| e.kind == AsKind::Blas && e.seen_ms.load(Ordering::Relaxed) < cutoff)
                    .map(|(&va, _)| va)
                    .collect();
                // Classed at removal, under both locks; the title memory's goes before the
                // graveyards' below.
                let mut title = crate::hwrt_title::lock();
                for va in &keys {
                    if let Some(e) = map.remove(va) {
                        if let Some(title) = title.as_mut() {
                            title.note(crate::hwrt_title::Kind::Idle, *va);
                        }
                        gone.push(e);
                    }
                }
            }
            for e in &gone {
                e.unmapped();
            }
            let idle_gone = gone.len();
            if may_budget {
                // What is left, and of it what letting go frees: not a buffer under two
                // addresses (a copy) or held by a build under way.
                let (mut buffers, mut live, mut ours) = (HashSet::new(), 0u64, Vec::new());
                for (&va, e) in map.iter().filter(|(_, e)| e.kind == AsKind::Blas) {
                    if buffers.insert(e.gpu_va) {
                        live += e.size;
                    }
                    if !e.shared() {
                        ours.push((e.seen_ms.load(Ordering::Relaxed), e.size, va));
                    }
                }
                let picked = over_budget(ours, live, budget, now.saturating_sub(BUDGET_FLOOR_MS));
                for_budget = picked.len();
                let mut title = crate::hwrt_title::lock();
                for va in &picked {
                    if let Some(e) = map.remove(va) {
                        if let Some(title) = title.as_mut() {
                            title.note(crate::hwrt_title::Kind::Budget, *va);
                        }
                        gone.push(e);
                    }
                }
                drop(title);
                for e in &gone[idle_gone..] {
                    e.unmapped();
                }
            }
            for t in map.values() {
                if t.kind != AsKind::Tlas {
                    continue;
                }
                let mut held = t.graveyard.lock().unwrap_or_else(|e| e.into_inner());
                if now.saturating_sub(t.seen_ms.load(Ordering::Relaxed)) > STALE_TLAS_MS {
                    stale.append(&mut held);
                } else {
                    held.extend(gone.iter().cloned());
                }
            }
        }
        // Decoded index buffers (system memory) no build used for as long go too:
        // each list that used one holds it until it ran.
        let ibs_gone: Vec<Arc<DecodedIb>> = if may_evict {
            let mut ibs = self.decoded_ibs.write().unwrap_or_else(|e| e.into_inner());
            let keys: Vec<_> = ibs
                .iter()
                .filter(|(_, ib)| ib.used_ms.load(Ordering::Relaxed) < cutoff)
                .map(|(&k, _)| k)
                .collect();
            keys.iter().filter_map(|k| ibs.remove(k)).collect()
        } else {
            Vec::new()
        };
        drop(ibs_gone);
        if !gone.is_empty() {
            self.as_map_version.fetch_add(1, Ordering::Release);
            STATS[16].fetch_add((gone.len() - for_budget) as u64, Ordering::Relaxed);
            STATS[20].fetch_add(for_budget as u64, Ordering::Relaxed);
            let mut seen = HashSet::with_capacity(gone.len());
            let bytes: u64 = gone
                .iter()
                .filter(|e| seen.insert(e.gpu_va))
                .map(|e| e.size)
                .sum();
            STATS[14].fetch_add(bytes, Ordering::Relaxed);
        }
        // Each retires its buffer past the submissions running now when its last holder goes.
        drop(gone);
        drop(stale);
    }

    /// Looks up or decodes a title meshlet index buffer (`IndexFormat == 53`)
    /// into a cached host `UPLOAD` buffer (in system RAM under `no_upload_hvv`),
    /// avoiding repeated CPU decodes on per-frame skinned BLAS updates.
    fn cached_meshlet_ib(
        &self,
        list: &HostList,
        ib_va: u64,
        icount: u32,
        vertex_count: u32,
        flip_winding: bool,
    ) -> Option<(u64, u32)> {
        let key = (ib_va & !3, icount, vertex_count, flip_winding);
        {
            let cache = self.decoded_ibs.read().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = cache.get(&key) {
                list.keep(&entry.buffer);
                entry.used_ms.fetch_max(now_ms(), Ordering::Relaxed);
                return Some((entry.gpu_va, entry.icount));
            }
        }
        let mut bytes = Vec::new();
        let (_, decoded_icount) =
            decode_title_meshlet_ib(ib_va, icount, vertex_count, flip_winding, &mut bytes)?;
        let buffer = create_upload(&self.device, &bytes).ok()?;
        let entry = Arc::new(DecodedIb {
            // SAFETY: a live buffer.
            gpu_va: unsafe { buffer.GetGPUVirtualAddress() },
            buffer,
            icount: decoded_icount,
            used_ms: AtomicU64::new(now_ms()),
        });
        list.keep(&entry.buffer);
        let ret = (entry.gpu_va, entry.icount);
        let mut cache = self.decoded_ibs.write().unwrap_or_else(|e| e.into_inner());
        cache.insert(key, entry);
        STATS[9].fetch_add(1, Ordering::Relaxed);
        Some(ret)
    }

    fn emit_blas_wave(
        &self,
        list: &HostList,
        list4: &ID3D12GraphicsCommandList4,
        wave: &mut Vec<ReadyBlas<'_>>,
        wave_scratch: u64,
    ) {
        if wave.is_empty() {
            return;
        }
        let Some(scratch) = self.ensure_scratch(list, wave_scratch) else {
            // Never built: not to be refitted from either. What was there before is again.
            let mut map = self.as_map.write().unwrap_or_else(|e| e.into_inner());
            for r in wave.drain(..).filter(|r| !r.dest_as.ready.load(Ordering::Acquire)) {
                if map.get(&r.dest_as.va).is_some_and(|e| Arc::ptr_eq(e, &r.dest_as)) {
                    map.remove(&r.dest_as.va);
                    if let Some(before) = r.dest_as.before.lock().unwrap_or_else(|e| e.into_inner()).take() {
                        before.aliases.fetch_add(1, Ordering::Relaxed);
                        map.insert(r.dest_as.va, before);
                    }
                }
            }
            drop(map);
            self.as_map_version.fetch_add(1, Ordering::Release);
            return;
        };
        // SAFETY: live scratch buffer kept on `list`.
        let scratch_base = unsafe { scratch.GetGPUVirtualAddress() };
        let uav_barrier = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            ..Default::default()
        };

        for r in wave.iter() {
            list.keep(&r.dest_as.buffer);
            if let Some(ref src) = r.src_as {
                list.keep(&src.buffer);
            }
            let inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
                Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
                Flags: r.flags,
                NumDescs: r.geoms.len() as u32,
                DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
                Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                    pGeometryDescs: r.geoms.as_ptr(),
                },
            };

            #[cfg(feature = "diagnostics")]
            list.gpu_breadcrumb(
                if r.is_refit {
                    "hwrt_refit"
                } else if r.is_rehydrate {
                    "hwrt_rehyd"
                } else {
                    "hwrt_blas"
                },
                if r.is_refit {
                    "refit"
                } else if r.is_rehydrate {
                    "rehydrate"
                } else {
                    "blas"
                },
                [
                    r.geoms.len() as u32,
                    r.dest_va as u32,
                    (r.dest_va >> 32) as u32,
                ],
            );

            // SAFETY: open list, live resources kept on `list`, disjoint scratch slices.
            unsafe {
                list4.BuildRaytracingAccelerationStructure(
                    &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                        DestAccelerationStructureData: r.dest_as.gpu_va,
                        Inputs: inputs,
                        SourceAccelerationStructureData: r.source_gpu_va,
                        ScratchAccelerationStructureData: scratch_base + r.scratch_off,
                    },
                    None,
                );
            }
        }
        let new: Vec<_> = wave.iter().map(|r| &r.dest_as).filter(|a| !a.ready.load(Ordering::Acquire)).cloned().collect();
        if !new.is_empty() {
            list.defer_host(move || {
                new.iter().for_each(|a| a.submitted());
                if let Some(mgr) = manager() {
                    mgr.as_map_version.fetch_add(1, Ordering::Release);
                }
            });
        }
        // One UAV barrier completes all concurrent BLAS builds/refits in this wave.
        // SAFETY: open list.
        unsafe { list4.ResourceBarrier(&[uav_barrier]) };
        STATS[11].fetch_add(1, Ordering::Relaxed);

        let mut builds = 0u64;
        let mut refits = 0u64;
        let mut fallbacks = 0u64;
        for r in wave.drain(..) {
            if !r.postbuild.is_empty() {
                self.emit_postbuild(list, list4, r.dest_as.gpu_va, r.postbuild);
            }
            if r.is_refit {
                refits += 1;
            } else if r.was_update_req {
                fallbacks += 1;
            } else {
                builds += 1;
            }
        }
        if builds > 0 {
            STATS[0].fetch_add(builds, Ordering::Relaxed);
        }
        if refits > 0 {
            STATS[1].fetch_add(refits, Ordering::Relaxed);
        }
        if fallbacks > 0 {
            STATS[10].fetch_add(fallbacks, Ordering::Relaxed);
        }
    }

    fn flush_blas_batch(
        &self,
        list: &HostList,
        list4: &ID3D12GraphicsCommandList4,
        stage: &mut Vec<u8>,
        prepared: &mut Vec<PreparedBlas<'_>>,
    ) {
        if prepared.is_empty() {
            stage.clear();
            return;
        }
        let stage_base = if !stage.is_empty() {
            let bytes = std::mem::take(stage);
            let len = bytes.len() as u64;
            let Some(buf) = list.plane_upload(len, (0, 0), move |dst| {
                // SAFETY: `plane_upload` allocated `len` writable bytes.
                unsafe {
                    std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst as *mut u8, bytes.len());
                }
            }) else {
                prepared.clear();
                return;
            };
            list.keep(&buf);
            // SAFETY: live upload buffer kept on `list`.
            unsafe { buf.GetGPUVirtualAddress() }
        } else {
            0
        };

        let uav_barrier = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            ..Default::default()
        };
        // Ensure prior skinning/compute writes to VBs/IBs and prior BLAS builds
        // are visible to this batch.
        // SAFETY: open list.
        unsafe { list4.ResourceBarrier(&[uav_barrier]) };

        const ALLOW_UPDATE: i32 =
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_UPDATE.0;
        const ALLOW_COMPACT: i32 =
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_COMPACTION.0;
        const PERFORM_UPDATE: i32 =
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PERFORM_UPDATE.0;
        // Cap per-wave scratch at 32 MiB so huge static rehydrate bursts stay
        // VRAM-friendly while per-frame dynamic refit batches run in 1 wave.
        const MAX_WAVE_SCRATCH: u64 = 32 << 20;

        let refit_on = blas_refit_enabled();
        let mut wave: Vec<ReadyBlas<'_>> = Vec::with_capacity(prepared.len());
        let mut wave_scratch = 0u64;

        for pb in prepared.drain(..) {
            let mut host_geoms = pb.geoms;
            if stage_base != 0 {
                for (gi, kind) in pb.patches {
                    // SAFETY: patched entries are always `TRIANGLES` descriptors.
                    let tri = unsafe { &mut host_geoms[gi].Anonymous.Triangles };
                    match kind {
                        1 => tri.VertexBuffer.StartAddress += stage_base,
                        2 => tri.IndexBuffer += stage_base,
                        3 => tri.Transform3x4 += stage_base,
                        _ => {}
                    }
                }
            }
            let geom_keys = geom_keys_from_descs(&host_geoms);
            // If the title requested PERFORM_UPDATE, ensure ALLOW_UPDATE is set
            // so even a first-time fallback rebuild is refittable on subsequent frames.
            let mut cur_base_flags = pb.flags.0 & !PERFORM_UPDATE;
            if pb.was_update_req {
                cur_base_flags |= ALLOW_UPDATE;
            }

            // Attempt a spec-compliant DXR 1.1 BLAS PERFORM_UPDATE refit when
            // source exists with ALLOW_UPDATE, identical base flags, and exact
            // geometry topology parity (no PrebuildInfo COM call needed!).
            let refit_match: Option<(Arc<HostAs>, Arc<HostAs>, i32, u64)> = if pb.was_update_req
                && refit_on
                && pb.source_va != 0
            {
                enum RefitPlan {
                    Ready(Arc<HostAs>, Arc<HostAs>, i32, u64),
                    AllocDest(Arc<HostAs>),
                    None,
                }
                let plan = {
                    let map = self.as_map.read().unwrap_or_else(|e| e.into_inner());
                    if let Some(src_entry) = map.get(&pb.source_va)
                        && src_entry.kind == AsKind::Blas
                        && src_entry.allow_update
                        && src_entry.update_scratch > 0
                        && (cur_base_flags & !ALLOW_COMPACT)
                            == (src_entry.base_flags & !ALLOW_COMPACT)
                        && src_entry.geom_keys == geom_keys
                    {
                        let uf = src_entry.base_flags | PERFORM_UPDATE;
                        let us = src_entry.update_scratch;
                        if pb.dest_va == pb.source_va && !src_entry.shared() {
                            let a = src_entry.clone();
                            RefitPlan::Ready(a.clone(), a, uf, us)
                        } else if let Some(dst_entry) = map.get(&pb.dest_va)
                            && dst_entry.kind == AsKind::Blas
                            && dst_entry.gpu_va != src_entry.gpu_va
                            && dst_entry.size >= src_entry.size
                            && dst_entry.allow_update == src_entry.allow_update
                            && dst_entry.base_flags == src_entry.base_flags
                            && dst_entry.update_scratch == src_entry.update_scratch
                            && dst_entry.geom_keys == src_entry.geom_keys
                            && !dst_entry.shared()
                        {
                            RefitPlan::Ready(src_entry.clone(), dst_entry.clone(), uf, us)
                        } else {
                            RefitPlan::AllocDest(src_entry.clone())
                        }
                    } else {
                        RefitPlan::None
                    }
                };
                match plan {
                    RefitPlan::Ready(src_as, dest_as, uf, us) => Some((src_as, dest_as, uf, us)),
                    RefitPlan::AllocDest(src_as) => self
                        .alloc_or_reuse_as(
                            pb.dest_va,
                            AsKind::Blas,
                            src_as.size,
                            src_as.allow_update,
                            src_as.base_flags,
                            src_as.update_scratch,
                            src_as.geom_keys.clone(),
                            src_as.num_descs,
                            true,
                        )
                        .map(|dest_as| {
                            let uf = src_as.base_flags | PERFORM_UPDATE;
                            let us = src_as.update_scratch;
                            (src_as, dest_as, uf, us)
                        }),
                    RefitPlan::None => None,
                }
            } else {
                None
            };

            let (ready_flags, dest_as, src_as, source_gpu_va, scratch_need, is_refit) =
                if let Some((src_as, dest_as, update_flags, update_scratch)) = refit_match {
                    let src_va = src_as.gpu_va;
                    (
                        D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS(update_flags),
                        dest_as,
                        Some(src_as),
                        src_va,
                        update_scratch,
                        true,
                    )
                } else {
                    let build_flags =
                        D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS(cur_base_flags);
                    let allow_update = (cur_base_flags & ALLOW_UPDATE) != 0;
                    let inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
                        Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
                        Flags: build_flags,
                        NumDescs: host_geoms.len() as u32,
                        DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
                        Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                            pGeometryDescs: host_geoms.as_ptr(),
                        },
                    };
                    let mut info =
                        D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
                    // SAFETY: valid inputs and out pointer.
                    unsafe {
                        self.device5
                            .GetRaytracingAccelerationStructurePrebuildInfo(&inputs, &mut info)
                    };
                    let update_scratch = if allow_update {
                        info.UpdateScratchDataSizeInBytes
                    } else {
                        0
                    };
                    let Some(dest_as) = self.alloc_or_reuse_as(
                        pb.dest_va,
                        AsKind::Blas,
                        info.ResultDataMaxSizeInBytes,
                        allow_update,
                        cur_base_flags,
                        update_scratch,
                        geom_keys,
                        host_geoms.len() as u32,
                        false,
                    ) else {
                        continue;
                    };
                    (
                        build_flags,
                        dest_as,
                        None,
                        0,
                        info.ScratchDataSizeInBytes,
                        false,
                    )
                };

            // Built or refitted by the title: in use.
            dest_as.stamp();
            let need_aligned = scratch_need.max(256).next_multiple_of(256);
            let dest_gpu = dest_as.gpu_va;
            let hazard = wave.iter().any(|w| {
                w.dest_as.gpu_va == dest_gpu
                    || (source_gpu_va != 0 && w.dest_as.gpu_va == source_gpu_va)
                    || (w.source_gpu_va != 0 && w.source_gpu_va == dest_gpu)
            });
            if !wave.is_empty() && (hazard || wave_scratch + need_aligned > MAX_WAVE_SCRATCH) {
                self.emit_blas_wave(list, list4, &mut wave, wave_scratch);
                wave_scratch = 0;
            }
            let scratch_off = wave_scratch;
            wave_scratch += need_aligned;
            wave.push(ReadyBlas {
                #[cfg(feature = "diagnostics")]
                dest_va: pb.dest_va,
                #[cfg(feature = "diagnostics")]
                is_rehydrate: pb.is_rehydrate,
                was_update_req: pb.was_update_req,
                is_refit,
                flags: ready_flags,
                geoms: host_geoms,
                dest_as,
                src_as,
                source_gpu_va,
                scratch_off,
                postbuild: pb.postbuild,
            });
        }
        self.emit_blas_wave(list, list4, &mut wave, wave_scratch);
    }

    /// Builds the BLAS of `builds`; how many of their meshes were left out.
    fn execute_blas_batch(&self, list: &HostList, builds: &[OwnedBuild]) -> u64 {
        let _span = crate::timeline::span("hwrt: BLAS batch");
        let Ok(list4) = list.list.cast::<ID3D12GraphicsCommandList4>() else {
            return 0;
        };
        // In the place of a mesh left out: shaders look a hit's mesh up by its number.
        let no_mesh = |of: D3D12_RAYTRACING_GEOMETRY_TYPE| D3D12_RAYTRACING_GEOMETRY_DESC {
            Type: of,
            Anonymous: if of == D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES {
                D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                    Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                        VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                        VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE { StartAddress: 0, StrideInBytes: 12 },
                        ..Default::default()
                    },
                }
            } else {
                D3D12_RAYTRACING_GEOMETRY_DESC_0 { AABBs: D3D12_RAYTRACING_GEOMETRY_AABBS_DESC::default() }
            },
            ..Default::default()
        };
        let mut left_out = 0;
        let started = std::time::Instant::now();
        let mut stage: Vec<u8> = Vec::new();
        let mut prepared: Vec<PreparedBlas<'_>> = Vec::with_capacity(builds.len().min(64));

        for b in builds {
            if b.dest_va == 0 || b.is_tlas {
                continue;
            }
            let want_compaction = b.postbuild.iter().any(|&(_, kind)| kind == 0);
            let mut flags = pc_build_flags(b.flags, want_compaction);
            let was_update_req = (flags.0 as u32
                & D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PERFORM_UPDATE.0 as u32)
                != 0;
            // Clear PERFORM_UPDATE during geometry preparation; `flush_blas_batch`
            // re-enables it only when DXR 1.1 flag/topology parity is verified.
            flags.0 &= !D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PERFORM_UPDATE.0;

            let mut host_geoms: Vec<D3D12_RAYTRACING_GEOMETRY_DESC> =
                Vec::with_capacity(b.geometries.len());
            let mut patches: Vec<(usize, u8)> = Vec::new();
            let (mut empty, mut meshes) = (0, 0);

            for (number, g) in b.geometries.iter().enumerate() {
                match *g {
                    OwnedGeometry::Triangles {
                        flags: gflags,
                        transform3x4,
                        index_format,
                        vertex_format,
                        index_count,
                        vertex_count,
                        index_buffer,
                        vertex_buffer,
                        vertex_stride,
                    } => {
                        let (indexed, corners) =
                            corners(index_format, index_buffer, index_count, vertex_count);
                        if vertex_buffer == 0 || vertex_count == 0 || corners < 3 {
                            empty += 1;
                            continue;
                        }
                        // Bit 15 of StrideInBytes is the title's winding-flip flag
                        // for meshlet index buffers (`LoadTriangles`: `s14 >> 15`).
                        let flip_winding = (vertex_stride & 0x8000) != 0;
                        let actual_stride = vertex_stride & 0x7FFF;

                        let (vfmt, host_vb, vstride, vb_staged) =
                            if vertex_format == TITLE_QUANT24_VFMT {
                                let Some((vb_off, bias, scale, swizzle, first_pos)) =
                                    decode_title_quant24_vb(
                                        vertex_buffer,
                                        vertex_count,
                                        actual_stride,
                                        &mut stage,
                                    )
                                else {
                                    static BAD_Q24: AtomicU64 = AtomicU64::new(0);
                                    if BAD_Q24.fetch_add(1, Ordering::Relaxed) < 16 {
                                        tracing::warn!(
                                            rehydrate = b.is_rehydrate,
                                            dest = format_args!("{:#x}", b.dest_va),
                                            vb = format_args!("{vertex_buffer:#x}"),
                                            vertex_count,
                                            actual_stride,
                                            "hwrt: failed to decode the title's quant24 VB; skipping geometry"
                                        );
                                    }
                                    continue;
                                };
                                let qn = STATS[8].fetch_add(1, Ordering::Relaxed);
                                if qn < 6 {
                                    tracing::debug!(
                                        idx = qn,
                                        rehydrate = b.is_rehydrate,
                                        dest = format_args!("{:#x}", b.dest_va),
                                        vcount = vertex_count,
                                        swizzle,
                                        bias = ?bias,
                                        scale = ?scale,
                                        v0 = ?first_pos,
                                        "hwrt: decoded title quant24 3D vertex buffer"
                                    );
                                }
                                (DXGI_FORMAT_R32G32B32_FLOAT, vb_off, 12u64, true)
                            } else {
                                let vfmt = pc_vertex_format(vertex_format);
                                let Some(valign) = dxr_vertex_align(vfmt) else {
                                    static BAD_FMT: AtomicU64 = AtomicU64::new(0);
                                    if BAD_FMT.fetch_add(1, Ordering::Relaxed) < 16 {
                                        tracing::warn!(
                                            console_fmt = vertex_format,
                                            pc_fmt = vfmt.0,
                                            rehydrate = b.is_rehydrate,
                                            "hwrt: unsupported BLAS vertex format; skipping geometry"
                                        );
                                    }
                                    continue;
                                };
                                let fmt_sz = format_bytes(vfmt);
                                let vstride = if actual_stride != 0 {
                                    actual_stride
                                } else {
                                    fmt_sz
                                };
                                let vbytes = u64::from(vertex_count.saturating_sub(1))
                                    .saturating_mul(vstride)
                                    .saturating_add(fmt_sz.max(vstride))
                                    .max(16);
                                let Some(sh) = crate::shadow::find(vertex_buffer, vbytes) else {
                                    continue;
                                };
                                sh.refresh(list, vertex_buffer, vbytes);
                                list.keep(&sh.buffer);
                                let host_vb = sh.gpu(vertex_buffer);
                                if host_vb == 0
                                    || !host_vb.is_multiple_of(valign)
                                    || !vstride.is_multiple_of(valign)
                                {
                                    continue;
                                }
                                (vfmt, host_vb, vstride, false)
                            };

                        let (host_ib, icount, ifmt_eff, vcount_eff, ib_staged) =
                            if index_format == TITLE_MESHLET_IFMT {
                                if !b.is_rehydrate {
                                    // Dynamic/skinned BLASes rebuild every frame with the same
                                    // immutable meshlet IB: cache the decoded buffer once.
                                    let Some((ib_gpu, decoded_icount)) = self.cached_meshlet_ib(
                                        list,
                                        index_buffer,
                                        index_count,
                                        vertex_count,
                                        flip_winding,
                                    ) else {
                                        static BAD_MIB: AtomicU64 = AtomicU64::new(0);
                                        if BAD_MIB.fetch_add(1, Ordering::Relaxed) < 16 {
                                            tracing::warn!(
                                                rehydrate = b.is_rehydrate,
                                                dest = format_args!("{:#x}", b.dest_va),
                                                ib = format_args!("{index_buffer:#x}"),
                                                index_count,
                                                vertex_count,
                                                "hwrt: failed to decode the title's meshlet IB; skipping geometry"
                                            );
                                        }
                                        continue;
                                    };
                                    (ib_gpu, decoded_icount, DXGI_FORMAT_R16_UINT, vertex_count, false)
                                } else {
                                    // Static rehydrated BLASes are built once: pack into the
                                    // shared batch upload chunk without allocating per-mesh buffers.
                                    let Some((ib_off, decoded_icount)) = decode_title_meshlet_ib(
                                        index_buffer,
                                        index_count,
                                        vertex_count,
                                        flip_winding,
                                        &mut stage,
                                    ) else {
                                        static BAD_MIB: AtomicU64 = AtomicU64::new(0);
                                        if BAD_MIB.fetch_add(1, Ordering::Relaxed) < 16 {
                                            tracing::warn!(
                                                rehydrate = b.is_rehydrate,
                                                dest = format_args!("{:#x}", b.dest_va),
                                                ib = format_args!("{index_buffer:#x}"),
                                                index_count,
                                                vertex_count,
                                                "hwrt: failed to decode the title's meshlet IB; skipping geometry"
                                            );
                                        }
                                        continue;
                                    };
                                    STATS[9].fetch_add(1, Ordering::Relaxed);
                                    (ib_off, decoded_icount, DXGI_FORMAT_R16_UINT, vertex_count, true)
                                }
                            } else {
                                let ifmt = pc_index_format(index_format);
                                if indexed {
                                    if !matches!(ifmt, DXGI_FORMAT_R16_UINT | DXGI_FORMAT_R32_UINT) {
                                        continue;
                                    }
                                    let icount = (index_count / 3) * 3;
                                    let isize = if ifmt == DXGI_FORMAT_R16_UINT { 2u64 } else { 4u64 };
                                    let ibytes = u64::from(icount).saturating_mul(isize).max(4);
                                    let Some(sh) = crate::shadow::find(index_buffer, ibytes) else {
                                        continue;
                                    };
                                    sh.refresh(list, index_buffer, ibytes);
                                    list.keep(&sh.buffer);
                                    let host_ib = sh.gpu(index_buffer);
                                    if host_ib == 0 || !host_ib.is_multiple_of(isize) {
                                        continue;
                                    }
                                    let mut eff_vc = vertex_count;
                                    // Guard against OOB indices in CPU-readable index buffers.
                                    // Shared terrain/patch pools sometimes pass a sub-patch
                                    // `vertex_count` smaller than `max_idx + 1`: expand the
                                    // vertex count when the same shadow buffer covers it.
                                    // On DXR 1.1 updates (`was_update_req`), index buffers are
                                    // immutable by spec, so reuse the cached `max_idx` to avoid
                                    // per-frame linear CPU index scans.
                                    let ib_key = (index_buffer, icount, ifmt.0);
                                    let cached_max = if was_update_req {
                                        self.validated_ibs
                                            .read()
                                            .unwrap_or_else(|e| e.into_inner())
                                            .get(&ib_key)
                                            .copied()
                                    } else {
                                        None
                                    };
                                    let scanned_max = if let Some(m) = cached_max {
                                        Some(m)
                                    } else if let Some(ids) = title_bytes(index_buffer, ibytes) {
                                        let m = if ifmt == DXGI_FORMAT_R16_UINT {
                                            ids.chunks_exact(2).map(|id| u32::from(u16::from_le_bytes([id[0], id[1]]))).max()
                                        } else {
                                            ids.chunks_exact(4).map(|id| word(id, 0)).max()
                                        }
                                        .unwrap_or(0);
                                        if !b.is_rehydrate {
                                            self.validated_ibs
                                                .write()
                                                .unwrap_or_else(|e| e.into_inner())
                                                .insert(ib_key, m);
                                        }
                                        Some(m)
                                    } else {
                                        // Not readable now: nothing checks the indices against
                                        // the vertex count, and an index past it has the card
                                        // read past the vertex buffer. Counted to tell how often
                                        // (a card lost in a build wave, 2026-12-03: page fault
                                        // in freed memory, not yet placed).
                                        static UNREAD_IB: AtomicU64 = AtomicU64::new(0);
                                        let n = UNREAD_IB.fetch_add(1, Ordering::Relaxed);
                                        if n < 16 || (n + 1).is_power_of_two() {
                                            tracing::warn!(
                                                rehydrate = b.is_rehydrate,
                                                update = was_update_req,
                                                dest = format_args!("{:#x}", b.dest_va),
                                                ib = format_args!("{index_buffer:#x}"),
                                                icount,
                                                vertex_count,
                                                times = n + 1,
                                                "hwrt: BLAS index buffer not readable, its indices unchecked"
                                            );
                                        }
                                        None
                                    };
                                    if let Some(max_idx) = scanned_max
                                        && max_idx >= vertex_count
                                    {
                                        let exp_vc = max_idx.saturating_add(1);
                                        let exp_bytes = u64::from(max_idx)
                                            .saturating_mul(vstride)
                                            .saturating_add(format_bytes(vfmt).max(vstride));
                                        if !vb_staged
                                            && let Some(sh_exp) =
                                                crate::shadow::find(vertex_buffer, exp_bytes)
                                            && sh_exp.gpu(vertex_buffer) == host_vb
                                        {
                                            sh_exp.refresh(list, vertex_buffer, exp_bytes);
                                            list.keep(&sh_exp.buffer);
                                            eff_vc = exp_vc;
                                        } else {
                                            static OOB_IB: AtomicU64 = AtomicU64::new(0);
                                            if OOB_IB.fetch_add(1, Ordering::Relaxed) < 16 {
                                                tracing::warn!(
                                                    rehydrate = b.is_rehydrate,
                                                    dest = format_args!("{:#x}", b.dest_va),
                                                    console_ifmt = index_format,
                                                    vertex_count,
                                                    icount,
                                                    max_idx,
                                                    "hwrt: BLAS standard IB has OOB index; skipping geometry"
                                                );
                                            }
                                            continue;
                                        }
                                    }
                                    (host_ib, icount, ifmt, eff_vc, false)
                                } else {
                                    (0, 0, DXGI_FORMAT_UNKNOWN, (vertex_count / 3) * 3, false)
                                }
                            };

                        let (host_tx, tx_staged) = if transform3x4 != 0 {
                            if let Some(sh) = crate::shadow::find(transform3x4, 48) {
                                sh.refresh(list, transform3x4, 48);
                                list.keep(&sh.buffer);
                                let tx = sh.gpu(transform3x4);
                                if tx.is_multiple_of(16) {
                                    (tx, false)
                                } else if let Some(rows) = title_bytes(transform3x4, 48) {
                                    let tx_off = align_stage(&mut stage);
                                    stage.extend_from_slice(&rows);
                                    (tx_off, true)
                                } else {
                                    (0, false)
                                }
                            } else {
                                (0, false)
                            }
                        } else {
                            (0, false)
                        };

                        host_geoms.resize_with(number, || no_mesh(D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES));
                        meshes += 1;
                        let gi = number;
                        if vb_staged {
                            patches.push((gi, 1));
                        }
                        if ib_staged {
                            patches.push((gi, 2));
                        }
                        if tx_staged {
                            patches.push((gi, 3));
                        }
                        host_geoms.push(D3D12_RAYTRACING_GEOMETRY_DESC {
                            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
                            Flags: D3D12_RAYTRACING_GEOMETRY_FLAGS(gflags as i32),
                            Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                                Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                                    Transform3x4: host_tx,
                                    IndexFormat: ifmt_eff,
                                    VertexFormat: vfmt,
                                    IndexCount: icount,
                                    VertexCount: vcount_eff,
                                    IndexBuffer: host_ib,
                                    VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                                        StartAddress: host_vb,
                                        StrideInBytes: vstride,
                                    },
                                },
                            },
                        });
                    }
                    OwnedGeometry::Aabbs {
                        flags: gflags,
                        count,
                        start_address,
                        stride,
                    } => {
                        if start_address == 0 || count == 0 || stride < 24 {
                            empty += usize::from(start_address == 0 || count == 0);
                            continue;
                        }
                        let bytes = count.saturating_mul(stride);
                        let Some(sh) = crate::shadow::find(start_address, bytes) else {
                            continue;
                        };
                        sh.refresh(list, start_address, bytes);
                        list.keep(&sh.buffer);
                        let host_aabb = sh.gpu(start_address);
                        if host_aabb == 0 || !host_aabb.is_multiple_of(8) {
                            continue;
                        }
                        let boxes = D3D12_RAYTRACING_GEOMETRY_TYPE_PROCEDURAL_PRIMITIVE_AABBS;
                        host_geoms.resize_with(number, || no_mesh(boxes));
                        meshes += 1;
                        host_geoms.push(D3D12_RAYTRACING_GEOMETRY_DESC {
                            Type: boxes,
                            Flags: D3D12_RAYTRACING_GEOMETRY_FLAGS(gflags as i32),
                            Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                                AABBs: D3D12_RAYTRACING_GEOMETRY_AABBS_DESC {
                                    AABBCount: count,
                                    AABBs: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                                        StartAddress: host_aabb,
                                        StrideInBytes: stride,
                                    },
                                },
                            },
                        });
                    }
                }
            }

            left_out += (b.geometries.len() - empty - meshes) as u64;
            // Built of not a single triangle or box (a mesh the title hides): built as the
            // stand-in, which no ray hits. What was there before stayed, in shadows and
            // reflections.
            if empty == b.num_descs as usize {
                host_geoms.push(stand_in_mesh(&self.stand_in_corners));
            }
            if !host_geoms.is_empty() {
                prepared.push(PreparedBlas {
                    dest_va: b.dest_va,
                    source_va: b.source_va,
                    #[cfg(feature = "diagnostics")]
                    is_rehydrate: b.is_rehydrate,
                    was_update_req,
                    flags,
                    geoms: host_geoms,
                    patches,
                    postbuild: &b.postbuild,
                });
                // Cap per-chunk staging buffer at 16 MiB so large initial rehydrate
                // batches stay friendly to upload-chunk pooling.
                if stage.len() >= (16 << 20) {
                    self.flush_blas_batch(list, &list4, &mut stage, &mut prepared);
                }
            }
        }
        self.flush_blas_batch(list, &list4, &mut stage, &mut prepared);
        STATS[21].fetch_add(left_out, Ordering::Relaxed);
        STATS[12].fetch_add(started.elapsed().as_micros() as u64, Ordering::Relaxed);
        left_out
    }

    fn execute_build(
        &self,
        list: &HostList,
        clobbered: &mut bool,
        b: &OwnedBuild,
    ) {
        if !b.is_tlas {
            self.execute_blas_batch(list, std::slice::from_ref(b));
            return;
        }
        let _span = crate::timeline::span("hwrt: TLAS build");
        let Ok(list4) = list.list.cast::<ID3D12GraphicsCommandList4>() else {
            return;
        };
        if b.dest_va == 0 {
            return;
        }
        // Liveness (`idle_ms`): what this TLAS's last build may name and was let go
        // is held by this list until it has run; sampled addresses are read, idle
        // BLAS let go, and BLAS named again after being let go are built first.
        let now = now_ms();
        let sampling = idle_ms() > 0;
        if sampling {
            {
                let map = self.as_map.read().unwrap_or_else(|e| e.into_inner());
                if let Some(t) = map.get(&b.dest_va)
                    && t.kind == AsKind::Tlas
                {
                    let held =
                        std::mem::take(&mut *t.graveyard.lock().unwrap_or_else(|e| e.into_inner()));
                    for x in &held {
                        list.keep(&x.buffer);
                    }
                }
            }
            let rebuild = self.harvest(now);
            if !rebuild.is_empty() {
                STATS[17].fetch_add(rebuild.len() as u64, Ordering::Relaxed);
                let left_out = self.execute_blas_batch(list, &rebuild);
                STATS[22].fetch_add(left_out, Ordering::Relaxed);
            }
        }
        let started = std::time::Instant::now();
        let want_compaction = b.postbuild.iter().any(|&(_, kind)| kind == 0);
        let mut flags = pc_build_flags(b.flags, want_compaction);
        let uav_barrier = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            ..Default::default()
        };
        {
            // --- TLAS BUILD ---
            // Always perform full TLAS rebuild (fast on RT cores, avoids stale
            // instance-count / source-mismatch hazards).
            flags.0 &= !D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PERFORM_UPDATE.0;
            let allow_update =
                (flags.0 & D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_UPDATE.0) != 0;

            let n = b.num_descs;
            // Set once the build is recorded: the table's step swaps what this TLAS
            // names only then (`tlas_named`).
            let built = Arc::new(AtomicBool::new(false));
            let mut host_inst_va = 0u64;
            let mut dst_inst_used: Option<ID3D12Resource> = None;
            if n > 0 && b.instance_descs_va != 0 {
                let ibytes = u64::from(n) * 64;
                let Some(src_shadow) = crate::shadow::find(b.instance_descs_va, ibytes) else {
                    tracing::warn!(
                        va = format_args!("{:#x}", b.instance_descs_va),
                        n,
                        "hwrt: TLAS InstanceDescs shadow not found"
                    );
                    return;
                };
                src_shadow.refresh(list, b.instance_descs_va, ibytes);
                list.keep(&src_shadow.buffer);
                let src_gpu = src_shadow.gpu(b.instance_descs_va);
                let src_bias = (src_gpu & 15) as u32;
                let src_aligned = src_gpu & !15;

                let Some(dst_inst_buf) = self.ensure_instances(list, ibytes) else {
                    return;
                };
                // Snapshot-at-submit hash table of all currently live BLAS mappings!
                // Rebuilt in cached CPU RAM only when `as_map_version` changes and
                // sequentially copied into the upload chunk (zero WC memory reads).
                let approx_blas = self.as_map.read().unwrap_or_else(|e| e.into_inner()).len();
                let cap = ((approx_blas + 1024) * 2).next_power_of_two().max(4096) as u32;
                let table_bytes = u64::from(cap) * 16;
                let tlas_va = b.dest_va;
                let recorded = built.clone();
                let Some(table_buf) = list.plane_upload(table_bytes, (0, 0), move |dst_ptr| {
                    let Some(mgr) = manager() else { return };
                    let t0 = std::time::Instant::now();
                    let named = mgr.fill_blas_table(cap, dst_ptr as *mut [u64; 2]);
                    // (A build that never made it into the list leaves the last one on the
                    // card, and what that named held.)
                    if !recorded.load(Ordering::Acquire) {
                        STATS[13].fetch_add(t0.elapsed().as_micros() as u64, Ordering::Relaxed);
                        return;
                    }
                    // The TLAS there now (one the title let go of no longer is: what it
                    // named goes here, not where it was let go, which may be before a
                    // list that traces it has been submitted).
                    let tlases: HashSet<u64> = {
                        let map = mgr.as_map.read().unwrap_or_else(|e| e.into_inner());
                        map.iter().filter(|(_, e)| e.kind == AsKind::Tlas).map(|(&va, _)| va).collect()
                    };
                    // What the last builds named is dropped after the lock: retired past
                    // this submission (see `tlas_named`).
                    let before = {
                        let mut held = mgr.tlas_named.lock().unwrap_or_else(|e| e.into_inner());
                        let gone: Vec<u64> = held.keys().copied().filter(|va| !tlases.contains(va)).collect();
                        let mut before: Vec<_> = gone.iter().filter_map(|va| held.remove(va)).collect();
                        before.extend(held.insert(tlas_va, named));
                        before
                    };
                    drop(before);
                    STATS[13].fetch_add(t0.elapsed().as_micros() as u64, Ordering::Relaxed);
                }) else {
                    return;
                };
                list.keep(&table_buf);

                let stats_buf = {
                    let pool = self.pool.lock().unwrap_or_else(|e| e.into_inner());
                    list.keep(&pool.stats);
                    pool.stats.clone()
                };

                // Run GPU instance-VA remapping compute shader right before TLAS build.
                // Every instance's BLAS address goes to `seen`; a sampled build copies them back.
                let target = if sampling { self.sample_target(list, b.dest_va, n, now) } else { None };
                let sample_rb = target.as_ref().and_then(|(_, rb)| rb.clone());
                let stand_in = self.stand_in.gpu_va;
                let params: [u32; 6] =
                    [n, cap - 1, src_bias, u32::from(sample_rb.is_some()), stand_in as u32, (stand_in >> 32) as u32];
                // SAFETY: live buffers.
                let seen_va = unsafe {
                    match &target {
                        Some((seen, _)) => seen.GetGPUVirtualAddress(),
                        None => stats_buf.GetGPUVirtualAddress(),
                    }
                };
                let inst_to_read = D3D12_RESOURCE_BARRIER {
                    Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                    Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                    Anonymous: D3D12_RESOURCE_BARRIER_0 {
                        Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                            pResource: unsafe { std::mem::transmute_copy(&dst_inst_buf) },
                            Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                            StateBefore: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                            StateAfter: D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                        }),
                    },
                };
                #[cfg(feature = "diagnostics")]
                list.gpu_breadcrumb("hwrt_remap", "remap", [n, cap, src_bias]);
                // SAFETY: open list, live buffers kept on list, state clobber flagged below.
                unsafe {
                    list4.ResourceBarrier(std::slice::from_ref(&uav_barrier));
                    list4.SetComputeRootSignature(&self.remap_root);
                    list4.SetPipelineState(&self.remap_pso);
                    list4.SetComputeRoot32BitConstants(0, params.len() as u32, params.as_ptr().cast(), 0);
                    list4.SetComputeRootShaderResourceView(1, src_aligned);
                    list4.SetComputeRootShaderResourceView(2, table_buf.GetGPUVirtualAddress());
                    list4.SetComputeRootUnorderedAccessView(3, dst_inst_buf.GetGPUVirtualAddress());
                    list4.SetComputeRootUnorderedAccessView(4, stats_buf.GetGPUVirtualAddress());
                    list4.SetComputeRootUnorderedAccessView(5, seen_va);
                    list4.Dispatch(n.div_ceil(64), 1, 1);
                    list4.ResourceBarrier(&[inst_to_read]);
                    host_inst_va = dst_inst_buf.GetGPUVirtualAddress();
                }
                *clobbered = true;
                if let (Some((seen, _)), Some(rb)) = (&target, &sample_rb) {
                    // SAFETY: open list; both buffers kept on it (`sample_target`).
                    unsafe {
                        list4.ResourceBarrier(&[transition(
                            seen,
                            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                            D3D12_RESOURCE_STATE_COPY_SOURCE,
                        )]);
                        list4.CopyBufferRegion(rb, 0, seen, 0, u64::from(n) * 8);
                        list4.ResourceBarrier(&[transition(
                            seen,
                            D3D12_RESOURCE_STATE_COPY_SOURCE,
                            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                        )]);
                    }
                }
                dst_inst_used = Some(dst_inst_buf);
            }

            let inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
                Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL,
                Flags: flags,
                NumDescs: if host_inst_va != 0 { n } else { 0 },
                DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
                Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                    InstanceDescs: host_inst_va,
                },
            };
            let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
            // SAFETY: valid inputs and out pointer.
            unsafe { self.device5.GetRaytracingAccelerationStructurePrebuildInfo(&inputs, &mut info) };
            let Some(scratch) = self.ensure_scratch(list, info.ScratchDataSizeInBytes) else {
                return;
            };
            let Some(dest_as) = self.alloc_or_reuse_as(
                b.dest_va,
                AsKind::Tlas,
                info.ResultDataMaxSizeInBytes,
                allow_update,
                flags.0,
                0,
                Vec::new(),
                inputs.NumDescs,
                false,
            ) else {
                return;
            };
            list.keep(&dest_as.buffer);
            if !dest_as.ready.load(Ordering::Acquire) {
                // The heaps' slots show it from this list on.
                // shortcut: a list on the card now that picks the TLAS by index finds the new
                // one before it is built; slots of their own for each submission would end that.
                let new = dest_as.clone();
                list.defer_host(move || {
                    new.submitted();
                    crate::descriptor::refresh_tlas_views(new.va, new.gpu_va, &new.buffer);
                });
            }

            #[cfg(feature = "diagnostics")]
            list.gpu_breadcrumb(
                "hwrt_tlas",
                "tlas",
                [inputs.NumDescs, b.dest_va as u32, (b.dest_va >> 32) as u32],
            );
            // SAFETY: open list, live resources kept on list.
            unsafe {
                list4.BuildRaytracingAccelerationStructure(
                    &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                        DestAccelerationStructureData: dest_as.gpu_va,
                        Inputs: inputs,
                        SourceAccelerationStructureData: 0,
                        ScratchAccelerationStructureData: scratch.GetGPUVirtualAddress(),
                    },
                    None,
                );
                built.store(true, Ordering::Release);
                if let Some(ref dst_inst_buf) = dst_inst_used {
                    let inst_to_uav = D3D12_RESOURCE_BARRIER {
                        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                        Anonymous: D3D12_RESOURCE_BARRIER_0 {
                            Transition: std::mem::ManuallyDrop::new(
                                D3D12_RESOURCE_TRANSITION_BARRIER {
                                    pResource: std::mem::transmute_copy(dst_inst_buf),
                                    Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                                    StateBefore: D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                                    StateAfter: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                                },
                            ),
                        },
                    };
                    list4.ResourceBarrier(&[uav_barrier, inst_to_uav]);
                } else {
                    list4.ResourceBarrier(&[uav_barrier]);
                }
            }
            self.emit_postbuild(list, &list4, dest_as.gpu_va, &b.postbuild);
            STATS[13].fetch_add(started.elapsed().as_micros() as u64, Ordering::Relaxed);
            let tlas_n = STATS[2].fetch_add(1, Ordering::Relaxed) + 1;
            if tlas_n <= 5 || tlas_n.is_multiple_of(600) {
                let (remap_matched, remap_missed, first_missed_blas) = {
                    let pool = self.pool.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some((ref rb, ptr)) = pool.stats_rb {
                        // Zero-stall read of the previously completed snapshot,
                        // then queue a fresh GPU copy of `pool.stats` for the next log.
                        // SAFETY: persistently mapped 256-byte readback buffer.
                        let words = unsafe { std::slice::from_raw_parts(ptr, 4) };
                        let matched = words[0];
                        let missed = words[1];
                        let miss_va = u64::from(words[2]) | (u64::from(words[3]) << 32);
                        list.keep(&pool.stats);
                        list.keep(rb);
                        let to_src = D3D12_RESOURCE_BARRIER {
                            Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                                Transition: std::mem::ManuallyDrop::new(
                                    D3D12_RESOURCE_TRANSITION_BARRIER {
                                        pResource: unsafe { std::mem::transmute_copy(&pool.stats) },
                                        Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                                        StateBefore: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                                        StateAfter: D3D12_RESOURCE_STATE_COPY_SOURCE,
                                    },
                                ),
                            },
                        };
                        let to_uav = D3D12_RESOURCE_BARRIER {
                            Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                                Transition: std::mem::ManuallyDrop::new(
                                    D3D12_RESOURCE_TRANSITION_BARRIER {
                                        pResource: unsafe { std::mem::transmute_copy(&pool.stats) },
                                        Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                                        StateBefore: D3D12_RESOURCE_STATE_COPY_SOURCE,
                                        StateAfter: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                                    },
                                ),
                            },
                        };
                        // SAFETY: open list, buffers kept on list.
                        unsafe {
                            list4.ResourceBarrier(&[to_src]);
                            list4.CopyBufferRegion(rb, 0, &pool.stats, 0, 16);
                            list4.ResourceBarrier(&[to_uav]);
                        }
                        (matched, missed, miss_va)
                    } else {
                        (0, 0, 0)
                    }
                };
                // Live structures and their bytes on the card (a copy under another key
                // shares its source's buffer), and of them the ones refitted in place.
                let (live, live_mb, live_update_mb, ibs_mb) = {
                    let map = self.as_map.read().unwrap_or_else(|e| e.into_inner());
                    let mut seen = HashSet::with_capacity(map.len());
                    let (mut bytes, mut update_bytes) = (0u64, 0u64);
                    for entry in map.values() {
                        if seen.insert(entry.gpu_va) {
                            bytes += entry.size;
                            if entry.allow_update {
                                update_bytes += entry.size;
                            }
                        }
                    }
                    let ibs = self.decoded_ibs.read().unwrap_or_else(|e| e.into_inner());
                    let ib_bytes: u64 = ibs.values().map(|ib| u64::from(ib.icount) * 2).sum();
                    (map.len(), bytes >> 20, update_bytes >> 20, ib_bytes >> 20)
                };
                // Bytes on the card of BLAS no longer ours that a TLAS's last build may
                // still name (`tlas_named`).
                let held_mb = {
                    let in_map: HashSet<u64> = {
                        let map = self.as_map.read().unwrap_or_else(|e| e.into_inner());
                        map.values().map(|e| e.gpu_va).collect()
                    };
                    let held = self.tlas_named.lock().unwrap_or_else(|e| e.into_inner());
                    let mut seen = HashSet::new();
                    let bytes: u64 = held
                        .values()
                        .flat_map(|named| named.iter())
                        .filter(|e| !in_map.contains(&e.gpu_va) && seen.insert(e.gpu_va))
                        .map(|e| e.size)
                        .sum();
                    bytes >> 20
                };
                tracing::info!(
                    tlas_builds = tlas_n,
                    blas_builds = STATS[0].load(Ordering::Relaxed),
                    blas_refits = STATS[1].load(Ordering::Relaxed),
                    blas_update_fb = STATS[10].load(Ordering::Relaxed),
                    blas_waves = STATS[11].load(Ordering::Relaxed),
                    blas_prep_ms = STATS[12].load(Ordering::Relaxed) / 1000,
                    tlas_prep_ms = STATS[13].load(Ordering::Relaxed) / 1000,
                    rehydrates = STATS[3].load(Ordering::Relaxed),
                    copies = STATS[4].load(Ordering::Relaxed),
                    evictions = STATS[5].load(Ordering::Relaxed),
                    tlas_hits = STATS[6].load(Ordering::Relaxed),
                    tlas_misses = STATS[7].load(Ordering::Relaxed),
                    q24_vbs = STATS[8].load(Ordering::Relaxed),
                    meshlet_ibs = STATS[9].load(Ordering::Relaxed),
                    left_out = STATS[21].load(Ordering::Relaxed),
                    left_out_rebuilt = STATS[22].load(Ordering::Relaxed),
                    remap_matched,
                    remap_missed,
                    first_missed_blas = format_args!("{first_missed_blas:#x}"),
                    live_as = live,
                    live_mb,
                    live_update_mb,
                    ibs_mb,
                    held_mb,
                    evicted_mb = STATS[14].load(Ordering::Relaxed) >> 20,
                    releases_evicting = STATS[15].load(Ordering::Relaxed),
                    idle_evictions = STATS[16].load(Ordering::Relaxed),
                    budget_evictions = STATS[20].load(Ordering::Relaxed),
                    rebuilt = STATS[17].load(Ordering::Relaxed),
                    samples = STATS[18].load(Ordering::Relaxed),
                    sampled_missing = STATS[19].load(Ordering::Relaxed),
                    recipes = self.recipes.lock().unwrap_or_else(|e| e.into_inner()).len(),
                    instances = inputs.NumDescs,
                    dest_va = format_args!("{:#x}", b.dest_va),
                    "hwrt: built native DXR TLAS"
                );
                if let Some(line) = crate::hwrt_title::line() {
                    tracing::info!("hwrt: title memory (observe): {line}");
                }
            }
        }
    }

    fn emit_postbuild(
        &self,
        list: &HostList,
        list4: &ID3D12GraphicsCommandList4,
        as_gpu_va: u64,
        descs: &[(u64, u32)],
    ) {
        if descs.is_empty() {
            return;
        }
        let pb_buf = {
            let pool = self.pool.lock().unwrap_or_else(|e| e.into_inner());
            list.keep(&pool.postbuild);
            pool.postbuild.clone()
        };
        for &(dest_va, info_type) in descs {
            if dest_va == 0 || info_type == 0x10 {
                continue;
            }
            let (pc_type, bytes) = match info_type {
                0 => (D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_COMPACTED_SIZE, 8u64),
                2 => (D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_SERIALIZATION, 16u64),
                3 => (D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_CURRENT_SIZE, 8u64),
                _ => continue,
            };
            let Some(sh) = crate::shadow::find(dest_va, bytes) else {
                continue;
            };
            sh.refresh(list, dest_va, bytes);
            sh.gpu_writes(list, dest_va, bytes);
            list.keep(&sh.buffer);
            let pb_desc = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC {
                // SAFETY: live resource.
                DestBuffer: unsafe { pb_buf.GetGPUVirtualAddress() },
                InfoType: pc_type,
            };
            let to_src = D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: unsafe { std::mem::transmute_copy(&pb_buf) },
                        Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                        StateBefore: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                        StateAfter: D3D12_RESOURCE_STATE_COPY_SOURCE,
                    }),
                },
            };
            let to_uav = D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: unsafe { std::mem::transmute_copy(&pb_buf) },
                        Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                        StateBefore: D3D12_RESOURCE_STATE_COPY_SOURCE,
                        StateAfter: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    }),
                },
            };
            #[cfg(feature = "diagnostics")]
            list.gpu_breadcrumb("hwrt_postbuild", "pb", [info_type, bytes as u32, dest_va as u32]);
            // SAFETY: open list, live buffers kept on list.
            unsafe {
                list4.EmitRaytracingAccelerationStructurePostbuildInfo(&pb_desc, &[as_gpu_va]);
                list4.ResourceBarrier(&[to_src]);
                list4.CopyBufferRegion(&sh.buffer, sh.offset(dest_va), &pb_buf, 0, bytes);
                list4.ResourceBarrier(&[to_uav]);
            }
        }
    }

    fn execute_copy(&self, dest: u64, src: u64, _mode: u32) {
        if dest == 0 || src == 0 || dest == src {
            return;
        }
        let mut is_blas = false;
        let mut is_tlas = false;
        {
            let mut map = self.as_map.write().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = map.get(&src).cloned() {
                is_blas = existing.kind == AsKind::Blas;
                is_tlas = existing.kind == AsKind::Tlas;
                // Zero-overhead Arc copy; `alloc_or_reuse_as` checks `HostAs::aliases`
                // so a future build/update at `src` allocates a fresh buffer without
                // mutating `dest`!
                existing.aliases.fetch_add(1, Ordering::Relaxed);
                if let Some(before) = map.insert(dest, existing) {
                    before.unmapped();
                }
                STATS[4].fetch_add(1, Ordering::Relaxed);
            }
        }
        if is_blas && idle_ms() > 0 {
            let mut recipes = self.recipes.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(mut r) = recipes.get(&src).cloned() {
                r.dest_va = dest;
                recipes.insert(dest, r);
            }
        }
        if is_blas {
            self.as_map_version.fetch_add(1, Ordering::Release);
        }
        if is_tlas {
            // shortcut: a scene copied before its build is sent has no names yet, and a
            // descriptor made for `dest` before the copy goes on showing what it showed. The
            // title was not seen to copy one; done right once this line is in a log.
            static SEEN: std::sync::Once = std::sync::Once::new();
            SEEN.call_once(|| tracing::warn!("hwrt: the title copies a scene (TLAS)"));
            // The copy names what its source's last build named. What the address named
            // before stays with it too: a list recorded earlier may still trace that one
            // (until a build there swaps both out at its submission, `tlas_named`).
            let mut held = self.tlas_named.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(from) = held.get(&src).cloned() {
                let both = match held.get(&dest) {
                    Some(was) => Arc::new(was.iter().chain(from.iter()).cloned().collect()),
                    None => from,
                };
                let before = held.insert(dest, both);
                drop(held);
                drop(before);
            }
        }
    }
}

/// The manager, made by [`device_made`] (none: not asked for, or the device
/// cannot do it).
static MGR: OnceLock<Option<HwRtManager>> = OnceLock::new();

fn make_manager(device: &ID3D12Device) -> Option<HwRtManager> {
    if !supported(device) {
        tracing::warn!(
            tier = raytracing_tier(device).0,
            "VICTORY_HW_RT=1 asked for, but the host GPU lacks DXR 1.1: hardware ray tracing stays off"
        );
        return None;
    }
    HwRtManager::new(device)
        .inspect_err(|e| tracing::warn!(error = %e, "hwrt: no DXR 1.1 manager; hardware ray tracing stays off"))
        .ok()
}

fn manager() -> Option<&'static HwRtManager> {
    // (Tests make it from the host's device whatever the switch says.)
    #[cfg(test)]
    if MGR.get().is_none() {
        let host = host()?;
        return MGR.get_or_init(|| make_manager(&host.device)).as_ref();
    }
    MGR.get()?.as_ref()
}

// ---------------------------------------------------------------------------
// Public API for `victory-hle` (`XboxBvhBuilder.dll`) and `victory-gpu`
// ---------------------------------------------------------------------------

/// `XboxBvhBuilder::GetRaytracingAccelerationStructurePrebuildInfo`.
pub fn prebuild_info(
    inputs: *const XboxBuildInputs,
    _stream_desc: *const u8,
    out: *mut XboxPrebuildInfo,
) {
    if out.is_null() {
        return;
    }
    // SAFETY: checked non-null out pointer.
    let out = unsafe { &mut *out };
    *out = XboxPrebuildInfo {
        result_data_max_size: 256,
        scratch_data_size: 256,
        update_scratch_data_size: 256,
    };
    if inputs.is_null() {
        return;
    }
    let Some(mgr) = manager() else { return };
    // SAFETY: checked non-null inputs.
    let inp = unsafe { inputs.read_unaligned() };
    let mut host_geoms = Vec::new();
    let host_inputs = if inp.kind == 0 {
        D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
            Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL,
            Flags: pc_build_flags(inp.flags, false),
            NumDescs: inp.num_descs,
            DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
            Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                InstanceDescs: 0,
            },
        }
    } else {
        // SAFETY: title passed valid geometry descriptors for `num_descs`.
        let geoms = unsafe { read_geometries(&inp) };
        host_geoms.reserve(geoms.len());
        for g in geoms {
            match g {
                OwnedGeometry::Triangles {
                    flags,
                    transform3x4,
                    index_format,
                    vertex_format,
                    index_count,
                    vertex_count,
                    vertex_stride,
                    ..
                } => {
                    let vfmt = pc_vertex_format(vertex_format);
                    if dxr_vertex_align(vfmt).is_none() || vertex_count == 0 {
                        continue;
                    }
                    let ifmt_raw = pc_index_format(index_format);
                    let (ifmt, icount) = if index_count > 0 {
                        if !matches!(ifmt_raw, DXGI_FORMAT_R16_UINT | DXGI_FORMAT_R32_UINT) {
                            continue;
                        }
                        (ifmt_raw, (index_count / 3) * 3)
                    } else {
                        (DXGI_FORMAT_UNKNOWN, 0)
                    };
                    host_geoms.push(D3D12_RAYTRACING_GEOMETRY_DESC {
                        Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
                        Flags: D3D12_RAYTRACING_GEOMETRY_FLAGS(flags as i32),
                        Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                            Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                                // Only non-zero vs zero matters for prebuild sizing.
                                Transform3x4: if transform3x4 != 0 { 16 } else { 0 },
                                IndexFormat: ifmt,
                                VertexFormat: vfmt,
                                IndexCount: icount,
                                VertexCount: vertex_count,
                                IndexBuffer: 0,
                                VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                                    StartAddress: 0,
                                    StrideInBytes: if vertex_format == TITLE_QUANT24_VFMT {
                                        12
                                    } else {
                                        (vertex_stride & 0x7FFF).max(format_bytes(vfmt))
                                    },
                                },
                            },
                        },
                    });
                }
                OwnedGeometry::Aabbs {
                    flags,
                    count,
                    stride,
                    ..
                } => {
                    if count == 0 || stride < 24 {
                        continue;
                    }
                    host_geoms.push(D3D12_RAYTRACING_GEOMETRY_DESC {
                        Type: D3D12_RAYTRACING_GEOMETRY_TYPE_PROCEDURAL_PRIMITIVE_AABBS,
                        Flags: D3D12_RAYTRACING_GEOMETRY_FLAGS(flags as i32),
                        Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                            AABBs: D3D12_RAYTRACING_GEOMETRY_AABBS_DESC {
                                AABBCount: count,
                                AABBs: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                                    StartAddress: 0,
                                    StrideInBytes: stride,
                                },
                            },
                        },
                    });
                }
            }
        }
        if host_geoms.is_empty() {
            return;
        }
        D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
            Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
            Flags: pc_build_flags(inp.flags, false),
            NumDescs: host_geoms.len() as u32,
            DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
            Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                pGeometryDescs: host_geoms.as_ptr(),
            },
        }
    };
    let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
    // SAFETY: valid inputs and out pointer.
    unsafe { mgr.device5.GetRaytracingAccelerationStructurePrebuildInfo(&host_inputs, &mut info) };
    // Return aligned sizes; keep title scratch tiny since host manages its own VRAM scratch.
    out.result_data_max_size = info.ResultDataMaxSizeInBytes.max(256).next_multiple_of(256);
    out.scratch_data_size = 256;
    out.update_scratch_data_size = 256;
}

/// `XboxBvhBuilder::BuildRaytracingAccelerationStructureBatched2X`.
pub fn build_batched2(list: This, num_descs: u32, descs: *const XboxBatchedBuildDesc2) {
    if list.is_null() || descs.is_null() || num_descs == 0 {
        return;
    }
    let mut builds = Vec::with_capacity(num_descs as usize);
    for i in 0..num_descs as usize {
        // SAFETY: title passed `num_descs` descriptors.
        let d = unsafe { descs.add(i).read_unaligned() };
        let is_tlas = d.desc.inputs.kind == 0;
        // SAFETY: valid geometry array when BLAS.
        let geometries = unsafe { read_geometries(&d.desc.inputs) };
        let mut postbuild = Vec::new();
        if d.num_postbuild_info_descs > 0 && !d.postbuild_info_descs.is_null() {
            for j in 0..d.num_postbuild_info_descs as usize {
                // SAFETY: title passed `num_postbuild_info_descs` descriptors.
                let p = unsafe { d.postbuild_info_descs.add(j).read_unaligned() };
                postbuild.push((p.dest_buffer, p.info_type));
            }
        }
        builds.push(OwnedBuild {
            dest_va: d.desc.dest_va,
            source_va: d.desc.source_va,
            is_tlas,
            is_rehydrate: false,
            flags: d.desc.inputs.flags,
            num_descs: d.desc.inputs.num_descs,
            instance_descs_va: if is_tlas { d.desc.inputs.descs } else { 0 },
            geometries,
            postbuild,
        });
    }
    crate::hwrt_title::claim_batch(builds.iter().map(|b| b.dest_va), false);
    crate::list::record_hwrt(list, HwRtOp::Build(builds));
}

/// `XboxBvhBuilder::BuildRaytracingAccelerationStructure`.
pub fn build_single(
    list: This,
    desc: *const XboxBuildDesc,
    num_postbuild: u32,
    postbuild: *const XboxPostbuildDesc,
) {
    if list.is_null() || desc.is_null() {
        return;
    }
    // SAFETY: checked non-null.
    let d = unsafe { desc.read_unaligned() };
    let batched = XboxBatchedBuildDesc2 {
        desc: d,
        num_postbuild_info_descs: num_postbuild,
        _pad: 0,
        postbuild_info_descs: postbuild,
        stream_desc: [0, 0],
    };
    build_batched2(list, 1, &batched);
}

/// `XboxBvhBuilder::RehydrateRaytracingAccelerationStructureBatched2X` (and `BatchedX`).
pub fn rehydrate_batched2(
    list: This,
    num_descs: u32,
    descs: *const XboxBuildDesc,
    _src_vas: *const u64,
) -> HRESULT {
    if list.is_null() || (num_descs > 0 && descs.is_null()) {
        return E_INVALIDARG;
    }
    if num_descs == 0 {
        return S_OK;
    }
    let mut builds = Vec::with_capacity(num_descs as usize);
    for i in 0..num_descs as usize {
        // SAFETY: title passed `num_descs` descriptors.
        let d = unsafe { descs.add(i).read_unaligned() };
        // SAFETY: rehydration descriptors contain full `D3D12_RAYTRACING_GEOMETRY_DESC` buffers!
        let geometries = unsafe { read_geometries(&d.inputs) };
        builds.push(OwnedBuild {
            dest_va: d.dest_va,
            source_va: 0,
            is_tlas: false,
            is_rehydrate: true,
            flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE.0 as u32,
            num_descs: d.inputs.num_descs,
            instance_descs_va: 0,
            geometries,
            postbuild: Vec::new(),
        });
    }
    STATS[3].fetch_add(u64::from(num_descs), Ordering::Relaxed);
    crate::hwrt_title::claim_batch(builds.iter().map(|b| b.dest_va), true);
    crate::list::record_hwrt(list, HwRtOp::Build(builds));
    S_OK
}

/// `XboxBvhBuilder::CopyRaytracingAccelerationStructure`.
pub fn copy_as(list: This, dest_va: u64, src_va: u64, mode: u32) {
    if list.is_null() || dest_va == 0 || src_va == 0 {
        return;
    }
    if crate::hwrt_title::copy_makes_a_structure(mode) {
        crate::hwrt_title::claim(dest_va, false);
    }
    crate::list::record_hwrt(
        list,
        HwRtOp::Copy {
            dest: dest_va,
            src: src_va,
            mode,
        },
    );
}

/// Executes a recorded `HwRtOp` on a real `HostList` (work of ours in the
/// list, `list::record_hwrt`): whether it set a compute root signature and
/// pipeline of its own, which the list's state then sets again.
pub(crate) fn execute_op(list: &HostList, op: HwRtOp) -> bool {
    let Some(mgr) = manager() else { return false };
    let _span = crate::timeline::span("hwrt: an op");
    let mut clobbered = false;
    match op {
        HwRtOp::Build(builds) => {
            let mut i = 0;
            while i < builds.len() {
                if builds[i].is_tlas {
                    mgr.execute_build(list, &mut clobbered, &builds[i]);
                    i += 1;
                } else {
                    let start = i;
                    while i < builds.len() && !builds[i].is_tlas {
                        i += 1;
                    }
                    mgr.keep_recipes(&builds[start..i]);
                    mgr.execute_blas_batch(list, &builds[start..i]);
                }
            }
        }
        HwRtOp::Copy { dest, src, mode } => mgr.execute_copy(dest, src, mode),
    }
    clobbered
}

/// Returns the host DXR TLAS GPU VA for `console_tlas_va` (keeping its buffer
/// alive on `list`), or the valid empty dummy TLAS if not built yet.
pub(crate) fn tlas_gpu_va(list: &HostList, console_tlas_va: u64) -> u64 {
    let Some(mgr) = manager() else { return 0 };
    if console_tlas_va != 0 {
        let map = mgr.as_map.read().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = map.get(&console_tlas_va)
            && entry.kind == AsKind::Tlas
        {
            STATS[6].fetch_add(1, Ordering::Relaxed);
            list.keep(&entry.buffer);
            return entry.gpu_va;
        }
        STATS[7].fetch_add(1, Ordering::Relaxed);
    }
    list.keep(&mgr.empty_tlas.buffer);
    mgr.empty_tlas.gpu_va
}

/// Returns `(host_tlas_gpu_va, kept_resource)` for a host descriptor heap SRV.
pub(crate) fn tlas_for_descriptor(console_tlas_va: u64) -> Option<(u64, ID3D12Resource)> {
    let mgr = manager()?;
    if console_tlas_va != 0 {
        let map = mgr.as_map.read().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = map.get(&console_tlas_va)
            && entry.kind == AsKind::Tlas
        {
            STATS[6].fetch_add(1, Ordering::Relaxed);
            return Some((entry.gpu_va, entry.buffer.clone()));
        }
        STATS[7].fetch_add(1, Ordering::Relaxed);
    }
    Some((mgr.empty_tlas.gpu_va, mgr.empty_tlas.buffer.clone()))
}

/// Whether the title releasing a buffer lets go of the acceleration structures
/// and decoded index buffers kept for the memory it covered
/// (`VICTORY_HW_RT_EVICT=0`: kept, as before 2026-11-30).
fn evict_on_release() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_HW_RT_EVICT").is_none_or(|v| v != "0"))
}

/// The title released a buffer resource over `[at, at + len)` (see `Resource`'s
/// drop): the structures built into it are gone with it.
///
/// 2026-11-30: before this only memory the title gave back with `xmem` evicted
/// anything, and the title never gives its streaming memory back: in a drive
/// the host structures of everything passed stayed (20k, 17 GB of a 16 GB card
/// in use after 15 minutes, textures waiting for room and DLSS refused). The
/// same hook as maren-halv/VIctory-DXR's `evict_range` (`shadow::unregister`).
pub(crate) fn title_buffer_released(at: usize, len: usize) {
    // (Without `VICTORY_HW_RT=1`: the one cached boolean.)
    if requested() && evict_on_release() {
        title_memory_freed(at, len);
    }
}

/// Evicts any host acceleration structures keyed inside `[at, at + len)` when
/// the title frees or unmaps that memory.
pub(crate) fn title_memory_freed(at: usize, len: usize) {
    if len == 0 || !requested() {
        return;
    }
    let Some(mgr) = manager() else { return };
    let lo = at as u64;
    let hi = lo.saturating_add(len as u64);
    // Most releases cover nothing of ours: look under the read locks first.
    let any_as = mgr
        .as_map
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .range(lo..hi)
        .next()
        .is_some();
    let any_ib = mgr
        .decoded_ibs
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .range((lo, 0, 0, false)..(hi, 0, 0, false))
        .next()
        .is_some();
    let any_vib = mgr
        .validated_ibs
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .range((lo, 0, i32::MIN)..(hi, 0, i32::MIN))
        .next()
        .is_some();
    if !(any_as || any_ib || any_vib) {
        return;
    }
    STATS[15].fetch_add(1, Ordering::Relaxed);
    // Dropped after the locks (each `HostAs` and `DecodedIb` retires its buffer).
    let mut gone: Vec<Arc<HostAs>> = Vec::new();
    let mut gone_ibs: Vec<Arc<DecodedIb>> = Vec::new();
    let mut blas_gone = false;
    if any_as {
        let mut map = mgr.as_map.write().unwrap_or_else(|e| e.into_inner());
        let keys: Vec<u64> = map.range(lo..hi).map(|(&va, _)| va).collect();
        for va in keys {
            if let Some(entry) = map.remove(&va) {
                entry.unmapped();
                blas_gone |= entry.kind == AsKind::Blas;
                gone.push(entry);
            }
        }
    }
    if any_ib {
        let mut ibs = mgr.decoded_ibs.write().unwrap_or_else(|e| e.into_inner());
        let keys: Vec<_> = ibs
            .range((lo, 0, 0, false)..(hi, 0, 0, false))
            .map(|(&k, _)| k)
            .collect();
        gone_ibs.extend(keys.iter().filter_map(|k| ibs.remove(k)));
    }
    if any_vib {
        let mut vibs = mgr.validated_ibs.write().unwrap_or_else(|e| e.into_inner());
        let keys: Vec<_> = vibs
            .range((lo, 0, i32::MIN)..(hi, 0, i32::MIN))
            .map(|(&k, _)| k)
            .collect();
        for k in keys {
            vibs.remove(&k);
        }
    }
    if blas_gone {
        mgr.as_map_version.fetch_add(1, Ordering::Release);
    }
    if !gone.is_empty() {
        STATS[5].fetch_add(gone.len() as u64, Ordering::Relaxed);
        // Bytes let go: a structure copied under another key keeps its buffer.
        let bytes: u64 = gone
            .iter()
            .filter(|&entry| !entry.shared())
            .map(|entry| entry.size)
            .sum();
        STATS[14].fetch_add(bytes, Ordering::Relaxed);
    }
    drop(gone);
    drop(gone_ibs);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The title's own mesh formats, as its builder reads them; a triangle that reaches a page
    /// which is not there is none, and a vertex buffer that does is not taken.
    #[test]
    fn title_meshes_are_decoded_from_what_is_there() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        const PAGE: usize = 4096;
        // SAFETY: memory of our own, two pages of three committed; freed at the end.
        let base = unsafe {
            let base = VirtualAlloc(std::ptr::null(), 3 * PAGE, MEM_RESERVE, PAGE_READWRITE);
            VirtualAlloc(base, 2 * PAGE, MEM_COMMIT, PAGE_READWRITE).cast::<u8>()
        };
        assert!(!base.is_null());
        let put = |at: usize, words: &[u32]| {
            let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
            assert!(at + bytes.len() <= 2 * PAGE);
            // SAFETY: inside the two pages.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), base.add(at), bytes.len()) };
        };
        // One meshlet, three triangles, and six vertex indices up to the page that is not there.
        let ib = 2 * PAGE - 12 - 40;
        let tri = |a: u32, b: u32, c: u32| a | b << 7 | c << 14;
        put(ib, &[1, 3, 0, 0, 0, 0, 0, tri(0, 1, 2), tri(3, 4, 5), tri(4, 5, 6)]);
        put(2 * PAGE - 12, &[10 | 11 << 16, 12 | 13 << 16, 14 | 15 << 16]);
        let decode = |vertices, flip| {
            let mut out = Vec::new();
            decode_title_meshlet_ib((base as usize + ib) as u64, 9, vertices, flip, &mut out)?;
            Some(out.chunks_exact(2).map(|id| u16::from_le_bytes([id[0], id[1]])).collect::<Vec<_>>())
        };
        assert_eq!(decode(50, false), Some(vec![10, 11, 12, 13, 14, 15, 0, 0, 0]));
        assert_eq!(decode(15, true), Some(vec![12, 11, 10, 0, 0, 0, 0, 0, 0]), "one is past the vertices");
        // Offset, order and scale, then vertices of 24, 24 and 16 bits.
        let f = f32::to_bits;
        put(0, &[f(1.0), f(2.0), f(3.0), 0, f(0.5), f(0.25), f(2.0), 0, 2 << 8 | 0x04, 5 << 16 | 0x03]);
        let mut out = Vec::new();
        let vb = base as u64 + 0x20;
        assert!(decode_title_quant24_vb(vb, 1, 8, &mut out).is_some_and(|d| d.4 == [13.0, 195.0, 2.0]));
        assert_eq!(out, [13.0f32, 195.0, 2.0].map(f32::to_le_bytes).concat());
        assert!(decode_title_quant24_vb(vb, 1020, 8, &mut out).is_some());
        assert!(decode_title_quant24_vb(vb, 1021, 8, &mut out).is_none());
        // SAFETY: the reservation made above.
        unsafe { VirtualFree(base.cast(), 0, MEM_RELEASE) };
    }
    use windows::Win32::Graphics::Direct3D::Dxc::*;
    use windows::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_AS_DATAFILE, LoadLibraryExW, LoadLibraryW,
    };
    use windows::core::{GUID, HRESULT as WinHr, PCWSTR};

    /// One of these tests at a time: they count build waves in `STATS`, which
    /// the whole process shares, so one running beside the other sees its
    /// waves too.
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// The corners a mesh is drawn with: its indices where it has any, or
    /// where its format or buffer says so, else its vertices.
    #[test]
    fn corners_come_from_the_indices_where_a_mesh_has_them() {
        let r16 = 57;
        assert_eq!(corners(0, 0, 0, 7), (false, 7));
        assert_eq!(corners(r16, 0, 0, 7), (false, 7));
        assert_eq!(corners(r16, 0x1000, 6, 7), (true, 6));
        assert_eq!(corners(r16, 0x1000, 0, 7), (true, 0));
        assert_eq!(corners(r16, 0, 6, 7), (true, 0));
        assert_eq!(corners(0, 0x1000, 6, 7), (true, 6));
        assert_eq!(corners(TITLE_MESHLET_IFMT, 0, 0, 7), (true, 0));
        assert_eq!(corners(TITLE_MESHLET_IFMT, 0x1000, 6, 7), (true, 6));
    }

    /// (last seen, bytes, address) of four structures of 100 bytes each.
    #[test]
    fn a_sample_is_read_once_its_submission_has_run() {
        // Recorded long ago, on the card still.
        assert_eq!(sample_due(500, 8, 7), None);
        assert_eq!(sample_due(1, 8, 8), Some(true));
        // Its list not submitted yet, and never.
        assert_eq!((sample_due(500, 0, 7), sample_due(SAMPLE_LOST_MS + 1, 0, 7)), (None, Some(false)));
    }

    fn four() -> Vec<(u64, u64, u64)> {
        vec![(4000, 100, 0xD), (1000, 100, 0xA), (3000, 100, 0xC), (2000, 100, 0xB)]
    }

    #[test]
    fn under_the_budget_nothing_goes() {
        assert_eq!(over_budget(four(), 400, 400, u64::MAX), Vec::<u64>::new());
        assert_eq!(over_budget(four(), 400, 1000, u64::MAX), Vec::<u64>::new());
    }

    #[test]
    fn over_the_budget_the_longest_unseen_go_first_and_only_as_many_as_needed() {
        // 400 bytes against 250: two must go (to 200), the two seen longest ago.
        assert_eq!(over_budget(four(), 400, 250, u64::MAX), vec![0xA, 0xB]);
        // 400 against 399: one is enough.
        assert_eq!(over_budget(four(), 400, 399, u64::MAX), vec![0xA]);
    }

    #[test]
    fn what_a_scene_named_just_now_stays_even_over_the_budget() {
        // Only what was last seen before 2500 may go: A and B, though the budget asks for more.
        assert_eq!(over_budget(four(), 400, 50, 2500), vec![0xA, 0xB]);
        // Nothing was last seen before 1000.
        assert_eq!(over_budget(four(), 400, 50, 1000), Vec::<u64>::new());
    }

    #[test]
    fn bytes_held_elsewhere_count_but_cannot_be_let_go() {
        // 1000 bytes live, 400 of them ours to let go: all four go and it is still over.
        assert_eq!(over_budget(four(), 1000, 500, u64::MAX), vec![0xA, 0xB, 0xC, 0xD]);
    }

    #[test]
    fn the_budget_reads_megabytes_and_zero_turns_it_off() {
        assert_eq!(budget_of(None), 768 << 20);
        assert_eq!(budget_of(Some("256")), 256 << 20);
        assert_eq!(budget_of(Some(" 0 ")), 0);
        assert_eq!(budget_of(Some("nonsense")), 768 << 20);
    }

    /// None when the loader finds no dxcompiler.dll (GitHub's runners have none); one that is
    /// there but does not load is a failure, not a skip.
    fn dxc_compile_and_disasm(
        source: &str,
        entry: &str,
        profile: &str,
    ) -> Option<(Vec<u8>, String)> {
        type Create = unsafe extern "system" fn(
            *const GUID,
            *const GUID,
            *mut *mut std::ffi::c_void,
        ) -> WinHr;
        unsafe {
            let name = windows::core::w!("dxcompiler.dll");
            let module = match LoadLibraryW(name) {
                Ok(module) => module,
                // "Module not found" is also what a missing dependency gives: a skip only when the
                // loader, looking at the name as a data file (imports not resolved), finds no file.
                Err(e)
                    if e.code() == WinHr::from_win32(126)
                        && LoadLibraryExW(name, None, LOAD_LIBRARY_AS_DATAFILE)
                            .is_err_and(|p| p.code() == WinHr::from_win32(2)) =>
                {
                    return None;
                }
                Err(e) => panic!("dxcompiler.dll is there but does not load: {e}"),
            };
            let sym = GetProcAddress(module, windows::core::s!("DxcCreateInstance"))
                .expect("DxcCreateInstance");
            let create: Create = std::mem::transmute(sym);
            let mut raw = std::ptr::null_mut();
            create(&CLSID_DxcCompiler, &IDxcCompiler3::IID, &mut raw)
                .ok()
                .expect("create IDxcCompiler3");
            let compiler = IDxcCompiler3::from_raw(raw);

            let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
            let owned = [
                wide("-T"),
                wide(profile),
                wide("-E"),
                wide(entry),
                wide("-O3"),
            ];
            let args: Vec<PCWSTR> = owned.iter().map(|a| PCWSTR(a.as_ptr())).collect();
            let buf = DxcBuffer {
                Ptr: source.as_ptr().cast(),
                Size: source.len(),
                Encoding: DXC_CP_UTF8.0,
            };
            let res: IDxcResult = compiler
                .Compile(&buf, Some(&args), None)
                .expect("DXC Compile");
            let status = res.GetStatus().expect("GetStatus");
            if status.is_err() {
                let err_txt = res
                    .GetErrorBuffer()
                    .map(|b| {
                        String::from_utf8_lossy(std::slice::from_raw_parts(
                            b.GetBufferPointer().cast::<u8>(),
                            b.GetBufferSize(),
                        ))
                        .into_owned()
                    })
                    .unwrap_or_default();
                panic!("DXC compile failed ({status:?}): {err_txt}");
            }
            let blob = res.GetResult().expect("GetResult");
            let bytes = std::slice::from_raw_parts(
                blob.GetBufferPointer().cast::<u8>(),
                blob.GetBufferSize(),
            )
            .to_vec();

            let dbuf = DxcBuffer {
                Ptr: bytes.as_ptr().cast(),
                Size: bytes.len(),
                Encoding: 0,
            };
            let dres: IDxcResult = compiler.Disassemble(&dbuf).expect("DXC Disassemble");
            let dblob = dres.GetResult().expect("Disassemble GetResult");
            let disasm = String::from_utf8_lossy(std::slice::from_raw_parts(
                dblob.GetBufferPointer().cast::<u8>(),
                dblob.GetBufferSize(),
            ))
            .into_owned();
            Some((bytes, disasm))
        }
    }

    fn make_buffer(
        device: &ID3D12Device,
        heap_type: D3D12_HEAP_TYPE,
        bytes: u64,
        flags: D3D12_RESOURCE_FLAGS,
        state: D3D12_RESOURCE_STATES,
    ) -> ID3D12Resource {
        let mut res: Option<ID3D12Resource> = None;
        unsafe {
            device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: heap_type,
                        ..Default::default()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                        Width: bytes.max(256),
                        Height: 1,
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                        Flags: flags,
                        ..Default::default()
                    },
                    state,
                    None,
                    &mut res,
                )
                .expect("CreateCommittedResource");
        }
        res.expect("buffer")
    }

    #[test]
    fn dxr11_hardware_probe_and_dump() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());

        const HLSL: &str = r#"
#define RS "RootFlags(CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED), SRV(t0, space=1), UAV(u0, space=1), RootConstants(num32BitConstants=4, b0, space=0)"
cbuffer Params : register(b0, space0) { uint ray_flags; uint mask; uint commit_nonopaque; uint abort_after_first; };
RaytracingAccelerationStructure g_tlas : register(t0, space1);
RWByteAddressBuffer g_out : register(u0, space1);

[RootSignature(RS)]
[numthreads(1, 1, 1)]
void main() {
    RayDesc ray;
    ray.Origin = float3(0.25, 0.25, -2.0);
    ray.TMin = 0.001;
    ray.Direction = float3(0.0, 0.0, 1.0);
    ray.TMax = 100.0;
    RayQuery<RAY_FLAG_NONE> q;
    q.TraceRayInline(g_tlas, ray_flags, mask, ray);
    while (q.Proceed()) {
        if (q.CandidateType() == CANDIDATE_NON_OPAQUE_TRIANGLE && commit_nonopaque != 0) {
            q.CommitNonOpaqueTriangleHit();
        }
    }
    g_out.Store4(0, uint4(q.CommittedStatus(), asuint(q.CommittedRayT()), asuint(q.CommittedTriangleBarycentrics().x), asuint(q.CommittedTriangleBarycentrics().y)));
    g_out.Store4(16, uint4(q.CommittedTriangleFrontFace() ? 1u : 0u, q.CommittedInstanceID(), q.CommittedInstanceIndex(), q.CommittedInstanceContributionToHitGroupIndex()));
}
"#;
        // DXC first: without it the test is skipped, whatever the card.
        let Some((dxil, _)) = dxc_compile_and_disasm(HLSL, "main", "cs_6_6") else {
            return;
        };
        let Some(host) = crate::host::host() else {
            return;
        };
        assert!(supported(&host.device), "host GPU does not support DXR 1.1");
        let mgr = manager().expect("HwRtManager init");
        assert_ne!(mgr.empty_tlas.gpu_va, 0);

        // End-to-end test through HwRtManager:
        // 1. Build BLAS at fake console VA 0x1000_0000 from title-RAM vertex buffer.
        // 2. Copy (COMPACT) BLAS to fake console VA 0x2000_0000.
        // 3. Build TLAS at fake console VA 0x3000_0000 with 2 instances:
        //    - instance 0 pointing to MISSING console BLAS VA 0xDEAD_BEEF (must be safely masked off!)
        //    - instance 1 pointing to COPIED console BLAS VA 0x2000_0000 (InstanceID=0x777, Contrib=0x33)
        // 4. Trace ray via RayQuery against `tlas_gpu_va(0x3000_0000)` and assert exact hit!
        let verts: Box<[f32; 9]> = Box::new([0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        let vb_va = verts.as_ptr() as u64;
        let insts: Box<[D3D12_RAYTRACING_INSTANCE_DESC; 2]> = Box::new([
            D3D12_RAYTRACING_INSTANCE_DESC {
                Transform: [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                _bitfield1: 0x999 | (0xFF << 24),
                _bitfield2: 0x11,
                AccelerationStructure: 0xDEAD_BEEF_0000,
            },
            D3D12_RAYTRACING_INSTANCE_DESC {
                Transform: [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                _bitfield1: 0x777 | (0xFF << 24),
                _bitfield2: 0x33,
                AccelerationStructure: 0x2000_0000,
            },
        ]);
        let inst_va = insts.as_ptr() as u64;
        let postbuild_box: Box<[u64; 2]> = Box::new([0, 0]);
        let pb_va = postbuild_box.as_ptr() as u64;

        let list = host.new_list().expect("new_list");
        let mut draw_state = false;

        // 1. Build BLAS + request CURRENT_SIZE postbuild info
        mgr.execute_build(
            &list,
            &mut draw_state,
            &OwnedBuild {
                dest_va: 0x1000_0000,
                source_va: 0,
                is_tlas: false,
                is_rehydrate: false,
                flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE.0 as u32,
                num_descs: 1,
                instance_descs_va: 0,
                geometries: vec![OwnedGeometry::Triangles {
                    flags: D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE.0 as u32,
                    transform3x4: 0,
                    index_format: 0,
                    vertex_format: DXGI_FORMAT_R32G32B32_FLOAT.0 as u32,
                    index_count: 0,
                    vertex_count: 3,
                    index_buffer: 0,
                    vertex_buffer: vb_va,
                    vertex_stride: 12,
                }],
                postbuild: vec![(pb_va, 3)],
            },
        );
        // 2. Compact/copy BLAS 0x1000_0000 -> 0x2000_0000
        mgr.execute_copy(0x2000_0000, 0x1000_0000, 1);
        // 3. Build TLAS at 0x3000_0000 (runs GPU remap_instances shader + DXR TLAS build!)
        mgr.execute_build(
            &list,
            &mut draw_state,
            &OwnedBuild {
                dest_va: 0x3000_0000,
                source_va: 0,
                is_tlas: true,
                is_rehydrate: false,
                flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE.0 as u32,
                num_descs: 2,
                instance_descs_va: inst_va,
                geometries: Vec::new(),
                postbuild: Vec::new(),
            },
        );

        let host_tlas_va = tlas_gpu_va(&list, 0x3000_0000);
        assert_ne!(host_tlas_va, mgr.empty_tlas.gpu_va);

        let out_uav = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_DEFAULT,
            256,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        );
        let readback = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_READBACK,
            256,
            D3D12_RESOURCE_FLAG_NONE,
            D3D12_RESOURCE_STATE_COPY_DEST,
        );

        unsafe {
            let root: ID3D12RootSignature = host.device.CreateRootSignature(0, &dxil).unwrap();
            let pso: ID3D12PipelineState = host
                .device
                .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE {
                        pShaderBytecode: dxil.as_ptr().cast(),
                        BytecodeLength: dxil.len(),
                    },
                    ..Default::default()
                })
                .unwrap();
            list.keep(&root);
            list.keep(&pso);
            list.keep(&out_uav);
            list.keep(&readback);
            let params: [u32; 4] = [0, 0xFF, 1, 0];
            list.list.SetComputeRootSignature(&root);
            list.list.SetPipelineState(&pso);
            list.list.SetComputeRootShaderResourceView(0, host_tlas_va);
            list.list.SetComputeRootUnorderedAccessView(1, out_uav.GetGPUVirtualAddress());
            list.list.SetComputeRoot32BitConstants(2, 4, params.as_ptr().cast(), 0);
            list.list.Dispatch(1, 1, 1);
            list.list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: std::mem::transmute_copy(&out_uav),
                        Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                        StateBefore: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                        StateAfter: D3D12_RESOURCE_STATE_COPY_SOURCE,
                    }),
                },
            }]);
            list.list.CopyBufferRegion(&readback, 0, &out_uav, 0, 32);
        }

        unsafe { list.list.Close().expect("Close") };
        host.execute(&[&list]);
        let _ = (&verts, &insts);

        unsafe {
            let mut rb_ptr = std::ptr::null_mut();
            readback.Map(0, None, Some(&mut rb_ptr)).unwrap();
            let out = std::slice::from_raw_parts(rb_ptr.cast::<u32>(), 8).to_vec();
            readback.Unmap(0, None);
            assert_eq!(out[0], 1, "expected COMMITTED_TRIANGLE_HIT");
            assert!((f32::from_bits(out[1]) - 2.0).abs() < 1e-4, "t={}", f32::from_bits(out[1]));
            assert_eq!(out[5], 0x777, "InstanceID from remapped copied BLAS");
            assert_eq!(out[6], 1, "InstanceIndex (slot 1; slot 0 was missing BLAS)");
            assert_eq!(out[7], 0x33, "InstanceContributionToHitGroupIndex");
            assert!(postbuild_box[0] > 0, "CURRENT_SIZE postbuild info must be copied back to title RAM");
        }
    }

    #[test]
    fn dxr11_blas_refit_and_concurrent_batch() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());

        const HLSL: &str = r#"
#define RS "SRV(t0, space=1), UAV(u0, space=1)"
RaytracingAccelerationStructure g_tlas : register(t0, space1);
RWByteAddressBuffer g_out : register(u0, space1);

[RootSignature(RS)]
[numthreads(1, 1, 1)]
void main() {
    RayDesc ray;
    ray.Origin = float3(0.25, 0.25, -2.0);
    ray.TMin = 0.001;
    ray.Direction = float3(0.0, 0.0, 1.0);
    ray.TMax = 100.0;
    RayQuery<RAY_FLAG_NONE> q;
    q.TraceRayInline(g_tlas, 0, 0xFF, ray);
    while (q.Proceed()) {}
    g_out.Store4(0, uint4(q.CommittedStatus(), asuint(q.CommittedRayT()), q.CommittedInstanceID(), q.CommittedGeometryIndex()));
}
"#;
        // DXC first: without it the test is skipped, whatever the card.
        let Some((dxil, _)) = dxc_compile_and_disasm(HLSL, "main", "cs_6_6") else {
            return;
        };
        let Some(host) = crate::host::host() else {
            return;
        };
        assert!(supported(&host.device), "host GPU does not support DXR 1.1");
        let mgr = manager().expect("HwRtManager init");

        // Two dynamic triangles initially at z = 0.0 (tri A) and z = 5.0 (tri B).
        let mut verts_a: Box<[f32; 9]> = Box::new([0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        let mut verts_b: Box<[f32; 9]> = Box::new([0.0, 0.0, 5.0, 1.0, 0.0, 5.0, 0.0, 1.0, 5.0]);
        let vb_a = verts_a.as_ptr() as u64;
        let vb_b = verts_b.as_ptr() as u64;
        let insts: Box<[D3D12_RAYTRACING_INSTANCE_DESC; 2]> = Box::new([
            D3D12_RAYTRACING_INSTANCE_DESC {
                Transform: [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                _bitfield1: 0xAAA | (0xFF << 24),
                _bitfield2: 0,
                AccelerationStructure: 0x4100_0000,
            },
            D3D12_RAYTRACING_INSTANCE_DESC {
                Transform: [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                _bitfield1: 0xBBB | (0xFF << 24),
                _bitfield2: 0,
                AccelerationStructure: 0x4200_0000,
            },
        ]);
        let inst_va = insts.as_ptr() as u64;

        let build_flags = (D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_UPDATE.0
            | D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_BUILD.0)
            as u32;
        let update_flags = build_flags
            | D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PERFORM_UPDATE.0 as u32;

        let make_tri = |vb: u64| OwnedGeometry::Triangles {
            flags: D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE.0 as u32,
            transform3x4: 0,
            index_format: 0,
            vertex_format: DXGI_FORMAT_R32G32B32_FLOAT.0 as u32,
            index_count: 0,
            vertex_count: 3,
            index_buffer: 0,
            vertex_buffer: vb,
            vertex_stride: 12,
        };

        let out_uav = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_DEFAULT,
            256,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        );
        let readback = make_buffer(
            &host.device,
            D3D12_HEAP_TYPE_READBACK,
            256,
            D3D12_RESOURCE_FLAG_NONE,
            D3D12_RESOURCE_STATE_COPY_DEST,
        );
        let (root, pso) = unsafe {
            let root: ID3D12RootSignature = host.device.CreateRootSignature(0, &dxil).unwrap();
            let pso: ID3D12PipelineState = host
                .device
                .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE {
                        pShaderBytecode: dxil.as_ptr().cast(),
                        BytecodeLength: dxil.len(),
                    },
                    ..Default::default()
                })
                .unwrap();
            (root, pso)
        };

        let trace_once = |tlas_va: u64| -> [u32; 4] {
            let list = host.new_list().expect("new_list");
            let host_tlas_va = tlas_gpu_va(&list, tlas_va);
            assert_ne!(host_tlas_va, mgr.empty_tlas.gpu_va);
            unsafe {
                list.keep(&root);
                list.keep(&pso);
                list.keep(&out_uav);
                list.keep(&readback);
                list.list.SetComputeRootSignature(&root);
                list.list.SetPipelineState(&pso);
                list.list.SetComputeRootShaderResourceView(0, host_tlas_va);
                list.list.SetComputeRootUnorderedAccessView(1, out_uav.GetGPUVirtualAddress());
                list.list.Dispatch(1, 1, 1);
                list.list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                    Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                    Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                    Anonymous: D3D12_RESOURCE_BARRIER_0 {
                        Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                            pResource: std::mem::transmute_copy(&out_uav),
                            Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                            StateBefore: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                            StateAfter: D3D12_RESOURCE_STATE_COPY_SOURCE,
                        }),
                    },
                }]);
                list.list.CopyBufferRegion(&readback, 0, &out_uav, 0, 16);
                list.list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                    Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                    Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                    Anonymous: D3D12_RESOURCE_BARRIER_0 {
                        Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                            pResource: std::mem::transmute_copy(&out_uav),
                            Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                            StateBefore: D3D12_RESOURCE_STATE_COPY_SOURCE,
                            StateAfter: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                        }),
                    },
                }]);
                list.list.Close().expect("Close");
            }
            host.execute(&[&list]);
            unsafe {
                let mut rb_ptr = std::ptr::null_mut();
                readback.Map(0, None, Some(&mut rb_ptr)).unwrap();
                let words = std::slice::from_raw_parts(rb_ptr.cast::<u32>(), 4);
                let res = [words[0], words[1], words[2], words[3]];
                readback.Unmap(0, None);
                res
            }
        };

        // Pass 1: Concurrent batched initial build of both BLASes + TLAS.
        let waves_before = STATS[11].load(Ordering::Relaxed);
        {
            let list = host.new_list().expect("new_list");
            let mut draw_state = false;
            mgr.execute_blas_batch(
                &list,
                &[
                    OwnedBuild {
                        dest_va: 0x4100_0000,
                        source_va: 0,
                        is_tlas: false,
                        is_rehydrate: false,
                        flags: build_flags,
                        num_descs: 1,
                        instance_descs_va: 0,
                        geometries: vec![make_tri(vb_a)],
                        postbuild: Vec::new(),
                    },
                    OwnedBuild {
                        dest_va: 0x4200_0000,
                        source_va: 0,
                        is_tlas: false,
                        is_rehydrate: false,
                        flags: build_flags,
                        num_descs: 1,
                        instance_descs_va: 0,
                        geometries: vec![make_tri(vb_b)],
                        postbuild: Vec::new(),
                    },
                ],
            );
            mgr.execute_build(
                &list,
                &mut draw_state,
                &OwnedBuild {
                    dest_va: 0x4300_0000,
                    source_va: 0,
                    is_tlas: true,
                    is_rehydrate: false,
                    flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE.0
                        as u32,
                    num_descs: 2,
                    instance_descs_va: inst_va,
                    geometries: Vec::new(),
                    postbuild: Vec::new(),
                },
            );
            unsafe { list.list.Close().expect("Close") };
            host.execute(&[&list]);
        }
        assert_eq!(
            STATS[11].load(Ordering::Relaxed) - waves_before,
            1,
            "2 independent BLAS builds must run in 1 concurrent wave"
        );
        let hit1 = trace_once(0x4300_0000);
        assert_eq!(hit1[0], 1, "initial hit");
        assert!((f32::from_bits(hit1[1]) - 2.0).abs() < 1e-4, "t1={}", f32::from_bits(hit1[1]));
        assert_eq!(hit1[2], 0xAAA);

        // Pass 2: Move tri A behind tri B (z = 10.0) and move tri B to z = 0.5,
        // then perform in-place concurrent DXR 1.1 PERFORM_UPDATE refits!
        for z in [2usize, 5, 8] {
            verts_a[z] = 10.0;
            verts_b[z] = 0.5;
        }
        let ver_before = mgr.as_map_version.load(Ordering::Relaxed);
        let refits_before = STATS[1].load(Ordering::Relaxed);
        let waves_before = STATS[11].load(Ordering::Relaxed);
        {
            let list = host.new_list().expect("new_list");
            let mut draw_state = false;
            mgr.execute_blas_batch(
                &list,
                &[
                    OwnedBuild {
                        dest_va: 0x4100_0000,
                        source_va: 0x4100_0000,
                        is_tlas: false,
                        is_rehydrate: false,
                        flags: update_flags,
                        num_descs: 1,
                        instance_descs_va: 0,
                        geometries: vec![make_tri(vb_a)],
                        postbuild: Vec::new(),
                    },
                    OwnedBuild {
                        dest_va: 0x4200_0000,
                        source_va: 0x4200_0000,
                        is_tlas: false,
                        is_rehydrate: false,
                        flags: update_flags,
                        num_descs: 1,
                        instance_descs_va: 0,
                        geometries: vec![make_tri(vb_b)],
                        postbuild: Vec::new(),
                    },
                ],
            );
            mgr.execute_build(
                &list,
                &mut draw_state,
                &OwnedBuild {
                    dest_va: 0x4300_0000,
                    source_va: 0,
                    is_tlas: true,
                    is_rehydrate: false,
                    flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE.0
                        as u32,
                    num_descs: 2,
                    instance_descs_va: inst_va,
                    geometries: Vec::new(),
                    postbuild: Vec::new(),
                },
            );
            unsafe { list.list.Close().expect("Close") };
            host.execute(&[&list]);
        }
        assert_eq!(
            STATS[1].load(Ordering::Relaxed) - refits_before,
            2,
            "both BLASes must execute genuine DXR 1.1 PERFORM_UPDATE refits"
        );
        assert_eq!(
            STATS[11].load(Ordering::Relaxed) - waves_before,
            1,
            "2 independent BLAS refits must run in 1 concurrent wave"
        );
        assert_eq!(
            mgr.as_map_version.load(Ordering::Relaxed),
            ver_before,
            "in-place refits must not bump as_map_version"
        );
        // Built anew with another mesh count by a list not submitted yet: a table filled for
        // one submitted before it still names the old structure, and the new one after it.
        let named = |va: u64| {
            // (As when any other structure came or went.)
            mgr.as_map_version.fetch_add(1, Ordering::Release);
            let mut table = vec![[0u64; 2]; 4096];
            mgr.fill_blas_table(4096, table.as_mut_ptr());
            table.iter().find(|e| e[0] == va).map(|e| e[1])
        };
        let (old, other) = (named(0x4100_0000).expect("built"), named(0x4200_0000));
        let anew = |dest_va: u64| OwnedBuild {
            dest_va,
            source_va: 0,
            is_tlas: false,
            is_rehydrate: false,
            flags: build_flags,
            num_descs: 2,
            instance_descs_va: 0,
            geometries: vec![make_tri(vb_a), make_tri(vb_a)],
            postbuild: Vec::new(),
        };
        {
            let list = host.new_list().expect("new_list");
            mgr.execute_blas_batch(&list, &[anew(0x4100_0000), anew(0x4500_0000)]);
            assert_eq!((named(0x4100_0000), named(0x4200_0000)), (Some(old), other), "not submitted yet");
            assert_eq!(named(0x4500_0000), None, "nothing is built there yet");
            // SAFETY: an open list.
            unsafe { list.list.Close().expect("Close") };
            host.execute(&[&list]);
            let now = named(0x4100_0000);
            assert!(now.is_some() && now != Some(old) && named(0x4500_0000).is_some(), "submitted");
        }
        // Recorded again and again on lists that are never sent: the last two are kept, and
        // the one that is built stays the one named.
        {
            let built = named(0x4500_0000);
            let list = host.new_list().expect("new_list");
            for meshes in 3..8 {
                let geometries = (0..meshes).map(|_| make_tri(vb_a)).collect();
                mgr.execute_blas_batch(&list, &[OwnedBuild { geometries, ..anew(0x4500_0000) }]);
            }
            let head = mgr.as_map.read().unwrap_or_else(|e| e.into_inner())[&0x4500_0000].clone();
            let before = |of: &Arc<HostAs>| of.before.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let kept = std::iter::successors(Some(head), before).count();
            assert_eq!((kept, named(0x4500_0000)), (3, built));
            // SAFETY: an open list, not sent.
            unsafe { list.list.Close().expect("Close") };
        }
        let hit2 = trace_once(0x4300_0000);
        assert_eq!(hit2[0], 1, "post-refit hit");
        assert!(
            (f32::from_bits(hit2[1]) - 2.5).abs() < 1e-4,
            "expected refitted tri B at z=0.5 (t=2.5), got t={}",
            f32::from_bits(hit2[1])
        );
        assert_eq!(hit2[2], 0xBBB, "refitted tri B must now be closest hit");

        // A mesh behind an empty one keeps its number: shaders look its data up by it.
        let empty = OwnedGeometry::Triangles {
            flags: 0,
            transform3x4: 0,
            index_format: 0,
            vertex_format: DXGI_FORMAT_R32G32B32_FLOAT.0 as u32,
            index_count: 0,
            vertex_count: 0,
            index_buffer: 0,
            vertex_buffer: 0,
            vertex_stride: 12,
        };
        let one: Box<D3D12_RAYTRACING_INSTANCE_DESC> =
            Box::new(D3D12_RAYTRACING_INSTANCE_DESC { AccelerationStructure: 0x4600_0000, ..insts[0] });
        {
            let list = host.new_list().expect("new_list");
            let meshes = vec![make_tri(vb_a), empty.clone(), make_tri(vb_b)];
            mgr.execute_blas_batch(&list, &[OwnedBuild { num_descs: 3, geometries: meshes, ..anew(0x4600_0000) }]);
            let scene = OwnedBuild {
                is_tlas: true,
                flags: 0,
                num_descs: 1,
                instance_descs_va: std::ptr::from_ref(&*one) as u64,
                geometries: Vec::new(),
                ..anew(0x4700_0000)
            };
            mgr.execute_build(&list, &mut false, &scene);
            // SAFETY: an open list.
            unsafe { list.list.Close().expect("Close") };
            host.execute(&[&list]);
        }
        let hit3 = trace_once(0x4700_0000);
        assert_eq!((hit3[0], hit3[3]), (1, 2), "the third mesh");

        let mesh_at = |at: u64| D3D12_RAYTRACING_INSTANCE_DESC { AccelerationStructure: at, ..insts[0] };
        let scene_of = |dest_va: u64, instances: &[D3D12_RAYTRACING_INSTANCE_DESC]| OwnedBuild {
            is_tlas: true,
            flags: 0,
            num_descs: instances.len() as u32,
            instance_descs_va: instances.as_ptr() as u64,
            geometries: Vec::new(),
            ..anew(dest_va)
        };
        let mesh_of = |meshes: Vec<OwnedGeometry>| OwnedBuild {
            num_descs: meshes.len() as u32,
            geometries: meshes,
            ..anew(0x4600_0000)
        };
        // What the title records in one list, sent or not.
        let run = |ops: Vec<HwRtOp>, send: bool| {
            let list = host.new_list().expect("new_list");
            for op in ops {
                execute_op(&list, op);
            }
            // SAFETY: an open list.
            unsafe { list.list.Close().expect("Close") };
            if send {
                host.execute(&[&list]);
            }
        };

        // A mesh we do not have beside one we have: only that one is hit.
        let both: Box<[D3D12_RAYTRACING_INSTANCE_DESC; 2]> = Box::new([mesh_at(0x4800_0000), insts[1]]);
        run(vec![HwRtOp::Build(vec![scene_of(0x4700_0000, &*both)])], true);
        let hit4 = trace_once(0x4700_0000);
        assert_eq!((hit4[0], hit4[2]), (1, 0xBBB), "the mesh we have");

        // Nothing but one we do not have, where the ray goes through its origin.
        let mut aimed = Box::new([mesh_at(0x4800_0000)]);
        (aimed[0].Transform[3], aimed[0].Transform[7]) = (0.25, 0.25);
        run(vec![HwRtOp::Build(vec![scene_of(0x4700_0000, &*aimed)])], true);
        assert_eq!(trace_once(0x4700_0000)[0], 0, "a ray at the stand-in");

        // Built of nothing by a list that is never sent: what is there stays.
        let there = named(0x4600_0000);
        run(vec![HwRtOp::Build(vec![mesh_of(vec![empty.clone()])])], false);
        assert_eq!((there.is_some(), named(0x4600_0000)), (true, there), "not sent");

        // Built anew of nothing but empty meshes: no ray hits what was there before. Built of
        // a mesh once more, in the same list too, it is hit; the last build is the one kept.
        let tri = make_tri(vb_b);
        let builds: [(Vec<OwnedBuild>, u32); 4] = [
            (vec![mesh_of(vec![empty.clone(), empty.clone()])], 0),
            (vec![mesh_of(vec![tri.clone()])], 1),
            (vec![mesh_of(vec![])], 0),
            (vec![mesh_of(vec![empty.clone()]), mesh_of(vec![tri.clone()])], 1),
        ];
        for (meshes, hit) in builds {
            let last = meshes.last().map(|b| b.geometries.len());
            run(vec![HwRtOp::Build(meshes), HwRtOp::Build(vec![scene_of(0x4700_0000, std::slice::from_ref(&*one))])], true);
            assert_eq!(trace_once(0x4700_0000)[0], hit);
            if idle_ms() > 0 {
                let kept = mgr.recipes.lock().unwrap_or_else(|e| e.into_inner()).get(&0x4600_0000).map(|b| b.geometries.len());
                assert_eq!(kept, last);
            }
        }
        let _ = (&verts_a, &verts_b, &insts, &one, &both, &aimed);

        // A kept build whose mesh is no longer in memory is told as left out; one with no mesh is not.
        let mesh = |vertex_buffer: u64, index_count: u32| OwnedGeometry::Triangles {
            flags: 0,
            transform3x4: 0,
            index_format: TITLE_MESHLET_IFMT,
            vertex_format: TITLE_QUANT24_VFMT,
            index_count,
            vertex_count: 3,
            index_buffer: 0x3000_0001_0000,
            vertex_buffer,
            vertex_stride: 8,
        };
        let kept = OwnedBuild {
            dest_va: 0x4400_0000,
            source_va: 0,
            is_tlas: false,
            is_rehydrate: true,
            flags: 0,
            num_descs: 2,
            instance_descs_va: 0,
            geometries: vec![mesh(0x3000_0000_0000, 3), mesh(0x3000_0000_0000, 0)],
            postbuild: Vec::new(),
        };
        let list = host.new_list().expect("new_list");
        assert_eq!(mgr.execute_blas_batch(&list, &[kept]), 1);
        assert!(!mgr.as_map.read().unwrap_or_else(|e| e.into_inner()).contains_key(&0x4400_0000));
        // SAFETY: open, never run.
        unsafe { list.list.Close().expect("Close") };
    }
}
