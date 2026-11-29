//! The FidelityFX API as AMD's PC library takes it (`amd_fidelityfx_loader_dx12.dll`):
//! five functions over chains of descriptions, each starting with a type id
//! and the next one's address. Layouts, type ids and values are those of the
//! FSR SDK 2.4.0 headers (`Kits/FidelityFX/api/include/ffx_api.h`,
//! `ffx_api_types.h`, `dx12/ffx_api_dx12.h`, `upscalers/include/ffx_upscale.h`,
//! MIT). The upscale descriptions are the ones the title's own Xbox library
//! takes (`victory_hle::modules::fidelityfx`).

use std::ffi::{c_char, c_void};

// Return codes (`FfxApiReturnCodes`).
pub const OK: u32 = 0;

pub fn return_name(code: u32) -> &'static str {
    match code {
        0 => "ok",
        1 => "error",
        2 => "unknown description type",
        3 => "runtime error",
        4 => "no provider",
        5 => "out of memory",
        6 => "bad parameter",
        7 => "the provider does not know a newer description",
        _ => "?",
    }
}

// Description types.
pub const CREATE_BACKEND_DX12: u64 = 0x2;
pub const QUERY_GET_VERSIONS: u64 = 0x4;
pub const OVERRIDE_VERSION: u64 = 0x5;
pub const QUERY_PROVIDER_VERSION: u64 = 0x6;
pub const CREATE_UPSCALE: u64 = 0x1_0000;
pub const DISPATCH_UPSCALE: u64 = 0x1_0001;
pub const QUERY_UPSCALE_GPU_MEMORY: u64 = 0x1_0008;
pub const CREATE_UPSCALE_VERSION: u64 = 0x1_000b;
// Frame generation (`framegeneration/include/ffx_framegeneration.h`) and its
// swap chain (`framegeneration/include/dx12/ffx_api_framegeneration_dx12.h`).
pub const CREATE_FRAMEGEN: u64 = 0x2_0001;
pub const CONFIGURE_FRAMEGEN: u64 = 0x2_0002;
pub const DISPATCH_FRAMEGEN_PREPARE: u64 = 0x2_0004;
pub const DISPATCH_FRAMEGEN_PREPARE_V2: u64 = 0x2_000c;
pub const CREATE_FRAMEGEN_VERSION: u64 = 0x2_000e;
pub const CREATE_SWAPCHAIN_FOR_HWND: u64 = 0x3_0006;
pub const DISPATCH_SWAPCHAIN_WAIT_FOR_PRESENTS: u64 = 0x3_0007;
pub const CREATE_SWAPCHAIN_VERSION: u64 = 0x3_000b;

/// `FFX_FRAMEGENERATION_VERSION` (4.0.2) and
/// `FFX_FRAMEGENERATION_SWAPCHAIN_DX12_VERSION` (4.0.0) of those headers.
pub const FRAMEGEN_VERSION: u32 = (4 << 22) | 2;
pub const SWAPCHAIN_VERSION: u32 = 4 << 22;
/// The upscaler's creation flags that mean the same to frame generation, at
/// the same bits: display-resolution motion vectors, jitter cancellation,
/// inverted and infinite depth. (Not high dynamic range: that one is about
/// the picture presented, which is not.)
pub const FRAMEGEN_FLAGS_PASSED: u32 = 0x1e;
/// The picture presented is high dynamic range.
pub const FRAMEGEN_ENABLE_HIGH_DYNAMIC_RANGE: u32 = 1 << 5;
pub const FRAMEGEN_ENABLE_DEBUG_CHECKING: u32 = 1 << 6;

// Return codes a caller acts on.
pub const UNKNOWN_DESCRIPTION: u32 = 2;
pub const NEWER_DESCRIPTION: u32 = 7;

/// `FFX_UPSCALER_VERSION` of the headers this is written from (4.1.2): what a
/// context is told its caller was built against.
pub const UPSCALER_VERSION: u32 = (4 << 22) | (1 << 12) | 2;

// `FfxApiCreateContextUpscaleFlags` beyond those `streamline::plan` names.
pub const UPSCALE_ENABLE_DEBUG_CHECKING: u32 = 1 << 7;
/// The creation flags passed on from the title's context: high dynamic range,
/// display-resolution motion vectors, jitter cancellation, inverted and
/// infinite depth, auto exposure, dynamic resolution, non-linear colour.
pub const UPSCALE_FLAGS_PASSED: u32 = 0x7f | (1 << 8);
/// The dispatch flags passed on: non-linear colour as sRGB or PQ (not the
/// debug view).
pub const DISPATCH_FLAGS_PASSED: u32 = (1 << 1) | (1 << 2);

// `FfxApiResourceState`.
pub const STATE_COMMON: u32 = 1 << 0;
pub const STATE_UNORDERED_ACCESS: u32 = 1 << 1;
pub const STATE_COMPUTE_READ: u32 = 1 << 2;
pub const STATE_PIXEL_READ: u32 = 1 << 3;
pub const STATE_COPY_DEST: u32 = 1 << 5;
pub const STATE_RENDER_TARGET: u32 = 1 << 8;
pub const STATE_DEPTH_ATTACHMENT: u32 = 1 << 9;

// `FfxApiResourceType`.
pub const TYPE_BUFFER: u32 = 0;
pub const TYPE_TEXTURE1D: u32 = 1;
pub const TYPE_TEXTURE2D: u32 = 2;
pub const TYPE_TEXTURE_CUBE: u32 = 3;
pub const TYPE_TEXTURE3D: u32 = 4;

// `FfxApiResourceUsage`.
pub const USAGE_UAV: u32 = 1 << 1;
pub const USAGE_DEPTHTARGET: u32 = 1 << 2;
pub const USAGE_STENCILTARGET: u32 = 1 << 5;

// `FfxApiSurfaceFormat` (those the DX12 mapping gives).
pub const FORMAT_UNKNOWN: u32 = 0;
pub const FORMAT_R32G32B32A32_TYPELESS: u32 = 1;
pub const FORMAT_R32G32B32A32_UINT: u32 = 2;
pub const FORMAT_R32G32B32A32_FLOAT: u32 = 3;
pub const FORMAT_R16G16B16A16_FLOAT: u32 = 4;
pub const FORMAT_R32G32_FLOAT: u32 = 6;
pub const FORMAT_R8_UINT: u32 = 7;
pub const FORMAT_R32_UINT: u32 = 8;
pub const FORMAT_R8G8B8A8_TYPELESS: u32 = 9;
pub const FORMAT_R8G8B8A8_UNORM: u32 = 10;
pub const FORMAT_R8G8B8A8_SNORM: u32 = 11;
pub const FORMAT_R8G8B8A8_SRGB: u32 = 12;
pub const FORMAT_B8G8R8A8_TYPELESS: u32 = 13;
pub const FORMAT_B8G8R8A8_UNORM: u32 = 14;
pub const FORMAT_B8G8R8A8_SRGB: u32 = 15;
pub const FORMAT_R11G11B10_FLOAT: u32 = 16;
pub const FORMAT_R10G10B10A2_UNORM: u32 = 17;
pub const FORMAT_R16G16_FLOAT: u32 = 18;
pub const FORMAT_R16G16_UINT: u32 = 19;
pub const FORMAT_R16_FLOAT: u32 = 21;
pub const FORMAT_R16_UINT: u32 = 22;
pub const FORMAT_R16_UNORM: u32 = 23;
pub const FORMAT_R16_SNORM: u32 = 24;
pub const FORMAT_R8_UNORM: u32 = 25;
pub const FORMAT_R8G8_UNORM: u32 = 26;
pub const FORMAT_R8G8_UINT: u32 = 27;
pub const FORMAT_R32_FLOAT: u32 = 28;
pub const FORMAT_R9G9B9E5_SHAREDEXP: u32 = 29;
pub const FORMAT_R16G16B16A16_TYPELESS: u32 = 30;
pub const FORMAT_R32G32_TYPELESS: u32 = 31;
pub const FORMAT_R10G10B10A2_TYPELESS: u32 = 32;
pub const FORMAT_R16G16_TYPELESS: u32 = 33;
pub const FORMAT_R16_TYPELESS: u32 = 34;
pub const FORMAT_R8_TYPELESS: u32 = 35;
pub const FORMAT_R8G8_TYPELESS: u32 = 36;
pub const FORMAT_R32_TYPELESS: u32 = 37;
pub const FORMAT_R8_SNORM: u32 = 39;

/// Whether a surface format names no way to read the texels (unknown, or a
/// typeless family).
pub fn typeless(format: u32) -> bool {
    matches!(
        format,
        FORMAT_UNKNOWN | FORMAT_R32G32B32A32_TYPELESS | FORMAT_R8G8B8A8_TYPELESS | FORMAT_B8G8R8A8_TYPELESS | 30..=37
    )
}

/// Whether `named` is a way to read the texels of host format `family`: a
/// format of that typeless family, or any named format where the host
/// format has no surface format at all.
pub fn named_in(family: u32, named: u32) -> bool {
    match family {
        FORMAT_UNKNOWN => !typeless(named),
        FORMAT_R32G32B32A32_TYPELESS => matches!(named, FORMAT_R32G32B32A32_UINT | FORMAT_R32G32B32A32_FLOAT),
        FORMAT_R16G16B16A16_TYPELESS => named == FORMAT_R16G16B16A16_FLOAT,
        FORMAT_R32G32_TYPELESS => named == FORMAT_R32G32_FLOAT,
        FORMAT_R10G10B10A2_TYPELESS => named == FORMAT_R10G10B10A2_UNORM,
        FORMAT_R8G8B8A8_TYPELESS => matches!(named, FORMAT_R8G8B8A8_UNORM | FORMAT_R8G8B8A8_SNORM | FORMAT_R8G8B8A8_SRGB),
        FORMAT_B8G8R8A8_TYPELESS => matches!(named, FORMAT_B8G8R8A8_UNORM | FORMAT_B8G8R8A8_SRGB),
        FORMAT_R16G16_TYPELESS => matches!(named, FORMAT_R16G16_FLOAT | FORMAT_R16G16_UINT),
        FORMAT_R16_TYPELESS => matches!(named, FORMAT_R16_FLOAT | FORMAT_R16_UINT | FORMAT_R16_UNORM | FORMAT_R16_SNORM),
        FORMAT_R8_TYPELESS => matches!(named, FORMAT_R8_UINT | FORMAT_R8_UNORM | FORMAT_R8_SNORM),
        FORMAT_R8G8_TYPELESS => matches!(named, FORMAT_R8G8_UNORM | FORMAT_R8G8_UINT),
        FORMAT_R32_TYPELESS => matches!(named, FORMAT_R32_FLOAT | FORMAT_R32_UINT),
        _ => false,
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Header {
    pub kind: u64,
    pub next: *mut Header,
}

impl Header {
    pub fn new(kind: u64) -> Self {
        Header { kind, next: std::ptr::null_mut() }
    }
}

/// `ffxApiMessage`: a message type (0 an error, 1 a warning) and its text.
pub type Message = unsafe extern "C" fn(kind: u32, message: *const u16);

/// `ffxCreateBackendDX12Desc`.
#[repr(C)]
pub struct CreateBackendDx12 {
    pub header: Header,
    pub device: *mut c_void,
}

/// `ffxCreateContextDescUpscale`.
#[repr(C)]
pub struct CreateUpscale {
    pub header: Header,
    pub flags: u32,
    pub max_render: [u32; 2],
    pub max_output: [u32; 2],
    pub message: Option<Message>,
}

/// `ffxCreateContextDescUpscaleVersion`.
#[repr(C)]
pub struct CreateUpscaleVersion {
    pub header: Header,
    pub version: u32,
}

/// `ffxOverrideVersion`.
#[repr(C)]
pub struct OverrideVersion {
    pub header: Header,
    pub version_id: u64,
}

/// `ffxQueryDescGetVersions`.
#[repr(C)]
pub struct QueryGetVersions {
    pub header: Header,
    pub create_desc_type: u64,
    pub device: *mut c_void,
    pub output_count: *mut u64,
    pub version_ids: *mut u64,
    pub version_names: *mut *const c_char,
}

/// `ffxQueryGetProviderVersion`.
#[repr(C)]
pub struct QueryProviderVersion {
    pub header: Header,
    pub version_id: u64,
    pub version_name: *const c_char,
}

/// `FfxApiEffectMemoryUsage`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct EffectMemoryUsage {
    pub total: u64,
    pub aliasable: u64,
}

/// `ffxQueryDescUpscaleGetGPUMemoryUsage`.
#[repr(C)]
pub struct QueryUpscaleGpuMemory {
    pub header: Header,
    pub usage: *mut EffectMemoryUsage,
}

/// `FfxApiResourceDescription`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ResourceDescription {
    pub kind: u32,
    pub format: u32,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub mip_count: u32,
    pub flags: u32,
    pub usage: u32,
}

/// `FfxApiResource`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Resource {
    pub resource: *mut c_void,
    pub description: ResourceDescription,
    pub state: u32,
}

impl Resource {
    pub const NONE: Resource =
        Resource { resource: std::ptr::null_mut(), description: ResourceDescription { kind: 0, format: 0, width: 0, height: 0, depth: 0, mip_count: 0, flags: 0, usage: 0 }, state: 0 };
}

/// `ffxDispatchDescUpscale`. (The C `bool`s are bytes.)
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DispatchUpscale {
    pub header: Header,
    pub list: *mut c_void,
    /// Colour, depth, motion vectors, exposure, reactive mask, transparency
    /// and composition mask, output.
    pub resources: [Resource; 7],
    pub jitter: [f32; 2],
    pub motion_scale: [f32; 2],
    pub render_size: [u32; 2],
    pub upscale_size: [u32; 2],
    pub enable_sharpening: u8,
    pub sharpness: f32,
    pub frame_time_delta: f32,
    pub pre_exposure: f32,
    pub reset: u8,
    pub camera_near: f32,
    pub camera_far: f32,
    pub camera_fov_angle_vertical: f32,
    pub view_space_to_meters_factor: f32,
    pub flags: u32,
}

/// A description of the version its caller was built against
/// (`ffxCreateContextDescFrameGenerationVersion`,
/// `ffxCreateContextDescFrameGenerationSwapChainVersionDX12`).
#[repr(C)]
pub struct CreateVersion {
    pub header: Header,
    pub version: u32,
}

/// `ffxCreateContextDescFrameGenerationSwapChainForHwndDX12`.
#[repr(C)]
pub struct CreateSwapChainForHwnd {
    pub header: Header,
    /// Where the swap chain made is put (an `IDXGISwapChain4`).
    pub swap_chain: *mut *mut c_void,
    pub hwnd: *mut c_void,
    /// A `DXGI_SWAP_CHAIN_DESC1`.
    pub desc: *const c_void,
    /// A `DXGI_SWAP_CHAIN_FULLSCREEN_DESC`, or null for a window.
    pub fullscreen: *const c_void,
    pub factory: *mut c_void,
    pub queue: *mut c_void,
}

/// `ffxCreateContextDescFrameGeneration`.
#[repr(C)]
pub struct CreateFrameGeneration {
    pub header: Header,
    pub flags: u32,
    pub display: [u32; 2],
    pub max_render: [u32; 2],
    pub back_buffer_format: u32,
}

/// `FfxApiFrameGenerationDispatchFunc` and `FfxApiPresentCallbackFunc`: the
/// swap chain's filled description and the context given with the function.
pub type Callback = unsafe extern "C" fn(*mut Header, *mut c_void) -> u32;

/// `ffxConfigureDescFrameGeneration`. (The C `bool`s are bytes.)
#[repr(C)]
pub struct ConfigureFrameGeneration {
    pub header: Header,
    pub swap_chain: *mut c_void,
    pub present_callback: Option<Callback>,
    pub present_context: *mut c_void,
    pub generate: Option<Callback>,
    pub generate_context: *mut c_void,
    pub enabled: u8,
    pub allow_async: u8,
    pub hudless: Resource,
    pub flags: u32,
    pub only_generated: u8,
    /// Left, top, width, height.
    pub rect: [i32; 4],
    pub frame_id: u64,
}

/// `ffxDispatchDescFrameGenerationPrepareV2`; up to the motion vectors it is
/// the older `ffxDispatchDescFrameGenerationPrepare`.
#[repr(C)]
pub struct Prepare {
    pub header: Header,
    pub frame_id: u64,
    pub flags: u32,
    pub list: *mut c_void,
    pub render_size: [u32; 2],
    pub jitter: [f32; 2],
    pub motion_scale: [f32; 2],
    pub frame_time_delta: f32,
    pub reset: u8,
    pub camera_near: f32,
    pub camera_far: f32,
    pub camera_fov_angle_vertical: f32,
    pub view_space_to_meters_factor: f32,
    pub depth: Resource,
    pub motion: Resource,
    pub camera_position: [f32; 3],
    pub camera_up: [f32; 3],
    pub camera_right: [f32; 3],
    pub camera_forward: [f32; 3],
}

pub type Create = unsafe extern "C" fn(*mut *mut c_void, *mut Header, *const c_void) -> u32;
pub type Destroy = unsafe extern "C" fn(*mut *mut c_void, *const c_void) -> u32;
pub type Query = unsafe extern "C" fn(*mut *mut c_void, *mut Header) -> u32;
pub type Dispatch = unsafe extern "C" fn(*mut *mut c_void, *const Header) -> u32;

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;

    #[test]
    fn descriptions_lay_out_as_the_headers() {
        assert_eq!(size_of::<Header>(), 0x10);
        assert_eq!(size_of::<CreateBackendDx12>(), 0x18);
        assert_eq!(size_of::<CreateUpscale>(), 0x30);
        assert_eq!(offset_of!(CreateUpscale, flags), 0x10);
        assert_eq!(offset_of!(CreateUpscale, max_output), 0x1c);
        assert_eq!(offset_of!(CreateUpscale, message), 0x28);
        assert_eq!(size_of::<CreateUpscaleVersion>(), 0x18);
        assert_eq!(size_of::<OverrideVersion>(), 0x18);
        assert_eq!(size_of::<QueryGetVersions>(), 0x38);
        assert_eq!(offset_of!(QueryGetVersions, version_names), 0x30);
        assert_eq!(size_of::<QueryProviderVersion>(), 0x20);
        assert_eq!(size_of::<QueryUpscaleGpuMemory>(), 0x18);
        assert_eq!(size_of::<Resource>(), 0x30);
        assert_eq!(offset_of!(Resource, state), 0x28);
        assert_eq!(size_of::<DispatchUpscale>(), 0x1b0);
        assert_eq!(offset_of!(DispatchUpscale, list), 0x10);
        assert_eq!(offset_of!(DispatchUpscale, resources), 0x18);
        assert_eq!(offset_of!(DispatchUpscale, jitter), 0x168);
        assert_eq!(offset_of!(DispatchUpscale, render_size), 0x178);
        assert_eq!(offset_of!(DispatchUpscale, upscale_size), 0x180);
        assert_eq!(offset_of!(DispatchUpscale, enable_sharpening), 0x188);
        assert_eq!(offset_of!(DispatchUpscale, sharpness), 0x18c);
        assert_eq!(offset_of!(DispatchUpscale, frame_time_delta), 0x190);
        assert_eq!(offset_of!(DispatchUpscale, reset), 0x198);
        assert_eq!(offset_of!(DispatchUpscale, camera_near), 0x19c);
        assert_eq!(offset_of!(DispatchUpscale, flags), 0x1ac);
    }

    #[test]
    fn frame_generation_descriptions_lay_out_as_the_headers() {
        assert_eq!(size_of::<CreateVersion>(), 0x18);
        assert_eq!(size_of::<CreateSwapChainForHwnd>(), 0x40);
        assert_eq!(offset_of!(CreateSwapChainForHwnd, queue), 0x38);
        assert_eq!(size_of::<CreateFrameGeneration>(), 0x28);
        assert_eq!(offset_of!(CreateFrameGeneration, display), 0x14);
        assert_eq!(offset_of!(CreateFrameGeneration, back_buffer_format), 0x24);
        assert_eq!(size_of::<ConfigureFrameGeneration>(), 0x90);
        assert_eq!(offset_of!(ConfigureFrameGeneration, generate), 0x28);
        assert_eq!(offset_of!(ConfigureFrameGeneration, enabled), 0x38);
        assert_eq!(offset_of!(ConfigureFrameGeneration, allow_async), 0x39);
        assert_eq!(offset_of!(ConfigureFrameGeneration, hudless), 0x40);
        assert_eq!(offset_of!(ConfigureFrameGeneration, flags), 0x70);
        assert_eq!(offset_of!(ConfigureFrameGeneration, only_generated), 0x74);
        assert_eq!(offset_of!(ConfigureFrameGeneration, rect), 0x78);
        assert_eq!(offset_of!(ConfigureFrameGeneration, frame_id), 0x88);
        assert_eq!(size_of::<Prepare>(), 0xe8);
        assert_eq!(offset_of!(Prepare, flags), 0x18);
        assert_eq!(offset_of!(Prepare, list), 0x20);
        assert_eq!(offset_of!(Prepare, render_size), 0x28);
        assert_eq!(offset_of!(Prepare, frame_time_delta), 0x40);
        assert_eq!(offset_of!(Prepare, reset), 0x44);
        assert_eq!(offset_of!(Prepare, camera_near), 0x48);
        assert_eq!(offset_of!(Prepare, depth), 0x58);
        assert_eq!(offset_of!(Prepare, motion), 0x88);
        // (Where the older description ends.)
        assert_eq!(offset_of!(Prepare, camera_position), 0xb8);
        assert_eq!(offset_of!(Prepare, camera_forward), 0xdc);
        assert_eq!((FRAMEGEN_VERSION, SWAPCHAIN_VERSION), (16_777_218, 16_777_216));
    }

    #[test]
    fn the_version_and_the_typeless_formats() {
        assert_eq!(UPSCALER_VERSION, 16_781_314);
        assert!(typeless(FORMAT_UNKNOWN) && typeless(FORMAT_R32_TYPELESS) && typeless(FORMAT_R16G16B16A16_TYPELESS));
        assert!(typeless(FORMAT_R8G8B8A8_TYPELESS) && typeless(FORMAT_B8G8R8A8_TYPELESS));
        assert!(!typeless(FORMAT_R32_FLOAT) && !typeless(FORMAT_R16G16B16A16_FLOAT) && !typeless(FORMAT_R8_SNORM));
        assert_eq!(return_name(4), "no provider");
        assert!(named_in(FORMAT_R32_TYPELESS, FORMAT_R32_FLOAT) && named_in(FORMAT_UNKNOWN, FORMAT_R11G11B10_FLOAT));
        assert!(!named_in(FORMAT_R32_TYPELESS, FORMAT_R16_FLOAT) && !named_in(FORMAT_R32_TYPELESS, FORMAT_UNKNOWN));
        assert!(!named_in(FORMAT_R32_FLOAT, FORMAT_R32_UINT) && !named_in(FORMAT_UNKNOWN, FORMAT_R16_TYPELESS));
    }
}
