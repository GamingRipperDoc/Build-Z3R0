//! AMD FSR frame generation beside FSR upscaling: a frame made by AMD's
//! library is shown between every two the title renders.
//!
//! - `VICTORY_FSR_FRAMEGEN=1` (with `VICTORY_FSR=1`): on. `0`: made ready
//!   but off, so that the F1 menu switches it while the title runs. Unset:
//!   nothing here runs and the swap chain is the plain one.
//!
//! Three things of the library's take part (FSR SDK 2.4.0,
//! `docs/techniques/frame-interpolation-swap-chain.md` and
//! `frame-interpolation-api.md`):
//! - its swap chain, made in place of ours for the window ([`swap_chain`]).
//!   It shows each frame we present and, with frame generation on, a
//!   generated one in front of it, paced by two threads of its own;
//! - a frame generation context ([`prepare`] makes it at the first
//!   upscaling of one of the title's upscalers, and it is that upscaler's),
//!   which is given each frame's depth and motion vectors right behind the
//!   upscaling in the title's list (the same textures, in the states the
//!   upscaling left them);
//! - a configuration before each of our presents ([`present_begins`]): on for
//!   a present whose frame was prepared and submitted since the last one, off
//!   for any other (menus, loading: nothing to generate from).
//!
//! One lock ([`STATE`]) is held around every call into the library that the
//! SDK wants serialized, the swap chain's Present among them (it calls
//! [`generate`] back): always our lock first, then whatever the swap chain
//! takes.
//!
//! Which frame generation runs: FSR 3.1's wherever the library offers it.
//! FSR 4's (Windows 11, Radeon RX 9000) reads the camera's position and axes,
//! which the title's FidelityFX calls do not carry, so it is not chosen while
//! a 3.1 is offered. The log names the version.
//!
//! The interface (the title's, and our own frame-rate line, panel and menu)
//! is drawn into the same picture as the scene. So that it is not moved with
//! the scene in the generated frames, the library is also given the picture
//! as it was in front of the title's interface composite, where there is one
//! for the frame (`streamline::before_target_draw` copies it; Series X, one
//! plane): it finds the interface as the difference between the two and
//! leaves it where it is. `VICTORY_FRAMEGEN_HUDLESS=0`: not given.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};
use std::sync::{Mutex, MutexGuard};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D12::{ID3D12CommandQueue, ID3D12Resource};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R16G16B16A16_FLOAT};
use windows::Win32::Graphics::Dxgi::{DXGI_SWAP_CHAIN_DESC1, IDXGIFactory2, IDXGISwapChain3};
use windows::core::Interface;

use super::{LIB, abi};
use crate::streamline::Upscale;

/// The library for it, beside the loader.
pub const LIBRARY: &str = "amd_fidelityfx_framegeneration_dx12.dll";

/// Presents a context that is no longer used is kept for, after the last
/// list that could name it was submitted: the lists recorded with it have
/// run on the card by then (a present waits for the frames before it).
const RETIRED_FOR_PRESENTS: u32 = 4;

/// Asked for at the start and the library is loaded.
static PLANNED: AtomicBool = AtomicBool::new(false);
/// On now (the start's choice, then the F1 menu's).
static WANTED: AtomicBool = AtomicBool::new(false);
/// Our swap chain is the library's.
static SWAPPED: AtomicBool = AtomicBool::new(false);
/// Frames shown for the last one presented.
static SHOWN: AtomicU32 = AtomicU32::new(1);
/// The latest prepared frame whose list was submitted, and the one the last
/// present was configured for.
static SUBMITTED: AtomicU64 = AtomicU64::new(0);
static PRESENTED: AtomicU64 = AtomicU64::new(0);
// Since the last line: frames prepared, presents configured on, frames
// generated; and generated in all.
static PREPARED: AtomicU64 = AtomicU64::new(0);
static ON: AtomicU64 = AtomicU64::new(0);
static GENERATED: AtomicU64 = AtomicU64::new(0);
static GENERATED_ALL: AtomicU64 = AtomicU64::new(0);
/// Presents with it on that were given the picture without the interface.
static WITHOUT_INTERFACE: AtomicU64 = AtomicU64::new(0);

/// One of the title's upscalers: its handle, its creation flags and its
/// largest render size.
#[derive(Clone, Copy)]
struct Upscaler {
    title: usize,
    flags: u32,
    max_render: [u32; 2],
}

/// A context taken out of use, destroyed once nothing recorded with it can
/// still run.
struct Retired {
    context: *mut c_void,
    /// The last frame prepared with it.
    frame: u64,
    /// Presents seen since that frame's list was submitted.
    presents: u32,
}

struct State {
    /// The library's swap chain context, and the swap chain it made (ours
    /// to use, owned by the presenter; null while its buffers are remade).
    swap: *mut c_void,
    swap_chain: *mut c_void,
    /// The size and format of its buffers; a zero size while they are being
    /// made again (no context is made then).
    size: [u32; 2],
    format: DXGI_FORMAT,
    /// The frame generation context (null: none), and the upscaler it was
    /// made for.
    context: *mut c_void,
    made_for: Upscaler,
    /// The title's upscalers there are.
    upscalers: Vec<Upscaler>,
    retired: Vec<Retired>,
    /// The last frame prepared.
    frame: u64,
    /// The library took the newer prepare description badly: the older one.
    old_prepare: bool,
    /// A context could not be made for this swap chain and this upscaler:
    /// not tried again for them.
    refused: Option<usize>,
    /// Frame generation is in force on the swap chain: as the last configuration that took
    /// left it (one that failed leaves what was), off when the swap chain goes.
    applied: bool,
}

// SAFETY: handles of the library's, used by one caller at a time (the lock).
unsafe impl Send for State {}

static STATE: Mutex<State> = Mutex::new(State {
    swap: std::ptr::null_mut(),
    swap_chain: std::ptr::null_mut(),
    size: [0; 2],
    format: DXGI_FORMAT(0),
    context: std::ptr::null_mut(),
    made_for: Upscaler { title: 0, flags: 0, max_render: [0; 2] },
    upscalers: Vec::new(),
    retired: Vec::new(),
    frame: 0,
    old_prepare: false,
    refused: None,
    applied: false,
});

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

macro_rules! once {
    ($level:ident, $($arg:tt)*) => {{
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::$level!($($arg)*));
    }};
}

/// The library is loaded with its frame generation: ready, and on if `on`.
pub(super) fn planned(on: bool) {
    PLANNED.store(true, Release);
    WANTED.store(on, Relaxed);
}

/// Whether frame generation can be switched while the title runs: our swap
/// chain is the library's (the F1 menu asks).
pub(crate) fn live() -> bool {
    SWAPPED.load(Acquire)
}

/// Asks frame generation off (0) or on (anything else: it shows two frames
/// for each one rendered, no other count), from the next present on.
pub(crate) fn set(times: u32) {
    if PLANNED.load(Acquire) {
        WANTED.store(times >= 2, Relaxed);
        tracing::info!(on = times >= 2, "FSR frame generation: asked from the settings menu");
    }
}

/// Whether the picture in front of the title's interface is to be copied for
/// the presents (our swap chain is the library's, and
/// `VICTORY_FRAMEGEN_HUDLESS` is not 0).
pub(crate) fn hudless_wanted() -> bool {
    static ASKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    SWAPPED.load(Relaxed) && *ASKED.get_or_init(|| std::env::var("VICTORY_FRAMEGEN_HUDLESS").ok().is_none_or(|v| v.trim() != "0"))
}

/// For the frame-rate texts: frames shown for each one rendered (1 without
/// frame generation).
pub(crate) fn shown_per_frame() -> u32 {
    SHOWN.load(Relaxed).max(1)
}

/// The window's swap chain as the library makes it, in place of
/// `CreateSwapChainForHwnd` on `factory`; `None` when frame generation is not
/// planned or the library made none (then the plain one is made).
pub(crate) fn swap_chain(
    factory: &IDXGIFactory2,
    queue: &ID3D12CommandQueue,
    hwnd: HWND,
    desc: &DXGI_SWAP_CHAIN_DESC1,
) -> Option<IDXGISwapChain3> {
    if !PLANNED.load(Acquire) {
        return None;
    }
    let lib = LIB.get()?;
    let mut made: *mut c_void = std::ptr::null_mut();
    let mut version =
        abi::CreateVersion { header: abi::Header::new(abi::CREATE_SWAPCHAIN_VERSION), version: abi::SWAPCHAIN_VERSION };
    let mut create = abi::CreateSwapChainForHwnd {
        header: abi::Header::new(abi::CREATE_SWAPCHAIN_FOR_HWND),
        swap_chain: &raw mut made,
        hwnd: hwnd.0.cast(),
        desc: std::ptr::from_ref(desc).cast(),
        fullscreen: std::ptr::null(),
        factory: factory.as_raw(),
        queue: queue.as_raw(),
    };
    create.header.next = (&raw mut version).cast();
    let mut context = std::ptr::null_mut();
    // What a failed try left is let go: a window has one swap chain.
    let undo = |context: &mut *mut c_void, made: &mut *mut c_void| {
        if !made.is_null() {
            // SAFETY: the reference the library gave its caller.
            drop(unsafe { windows::core::IUnknown::from_raw(*made) });
            *made = std::ptr::null_mut();
        }
        if !context.is_null() {
            // SAFETY: our context; its swap chain was let go above.
            unsafe { (lib.destroy)(context, std::ptr::null()) };
            *context = std::ptr::null_mut();
        }
    };
    // SAFETY: a chain of filled descriptions that lives through the call.
    let mut code = unsafe { (lib.create)(&mut context, (&raw mut create).cast(), std::ptr::null()) };
    if code != abi::OK || context.is_null() || made.is_null() {
        undo(&mut context, &mut made);
        // (A provider from before the version description.)
        create.header.next = std::ptr::null_mut();
        // SAFETY: as above.
        code = unsafe { (lib.create)(&mut context, (&raw mut create).cast(), std::ptr::null()) };
    }
    if code != abi::OK || context.is_null() || made.is_null() {
        undo(&mut context, &mut made);
        tracing::warn!(
            code,
            result = abi::return_name(code),
            "FSR frame generation: the library made no swap chain; the plain one is used and frame generation stays off"
        );
        return None;
    }
    // SAFETY: the swap chain the library made, with the one reference it
    // gives its caller.
    let unknown = unsafe { windows::core::IUnknown::from_raw(made) };
    let chain = match unknown.cast::<IDXGISwapChain3>() {
        Ok(chain) => chain,
        Err(e) => {
            tracing::warn!(error = %e, "FSR frame generation: the library's swap chain is not one we can use; the plain one is used");
            // (The context first, then the last reference, as the SDK orders them.)
            // SAFETY: our context.
            unsafe { (lib.destroy)(&mut context, std::ptr::null()) };
            drop(unknown);
            return None;
        }
    };
    drop(unknown);
    let mut s = state();
    s.swap = context;
    s.swap_chain = chain.as_raw();
    s.size = [desc.Width, desc.Height];
    s.format = desc.Format;
    s.refused = None;
    drop(s);
    SWAPPED.store(true, Release);
    tracing::info!(
        width = desc.Width,
        height = desc.Height,
        format = desc.Format.0,
        on = WANTED.load(Relaxed),
        "FSR frame generation: the window's swap chain is AMD's"
    );
    Some(chain)
}

/// The title made upscaler `title` with these creation flags and this
/// largest render size.
pub(super) fn upscaler_made(title: usize, flags: u32, max_render: [u32; 2]) {
    let mut s = state();
    s.upscalers.retain(|u| u.title != title);
    s.upscalers.push(Upscaler { title, flags, max_render });
    if s.refused == Some(title) {
        s.refused = None;
    }
}

/// The title's upscaler `title` is destroyed (everything submitted has run):
/// the frame generation context made for it goes too.
pub(super) fn upscaler_destroyed(title: usize) {
    let mut s = state();
    s.upscalers.retain(|u| u.title != title);
    if !s.context.is_null() && s.made_for.title == title {
        retire(&mut s, "the title's upscaler it was made for was destroyed");
    }
}

/// Takes the frame generation context out of use: frame generation is off
/// for the presents from here on, and the context is destroyed a few
/// presents after the last list that names it was submitted
/// ([`present_begins`]), or when the swap chain goes.
fn retire(s: &mut State, why: &str) {
    if s.context.is_null() {
        return;
    }
    let Some(lib) = LIB.get() else { return };
    // (The swap chain would ask this context for frames otherwise.)
    if !s.swap_chain.is_null() {
        let code = configure(lib, s, false, s.frame, abi::Resource::NONE);
        // A disable that failed counts as on (VSync stays off) until a configuration takes.
        s.applied = crate::display::applied(s.applied, false, code == abi::OK);
    }
    let context = std::mem::replace(&mut s.context, std::ptr::null_mut());
    let frame = s.frame;
    s.retired.push(Retired { context, frame, presents: 0 });
    SHOWN.store(1, Relaxed);
    tracing::info!(frame, "FSR frame generation: its context is taken out of use ({why})");
}

/// Destroys the retired contexts whose time has come (`all`: every one;
/// its caller knows that nothing recorded with them is still to run).
fn destroy_retired(lib: &super::Lib, s: &mut State, all: bool) {
    if s.retired.is_empty() {
        return;
    }
    let submitted = SUBMITTED.load(Relaxed);
    let mut kept = Vec::new();
    for mut retired in std::mem::take(&mut s.retired) {
        if !all {
            if submitted >= retired.frame {
                retired.presents += 1;
            }
            if retired.presents <= RETIRED_FOR_PRESENTS {
                kept.push(retired);
                continue;
            }
        }
        // SAFETY: our context; nothing that names it is in flight.
        let code = unsafe { (lib.destroy)(&mut retired.context, std::ptr::null()) };
        tracing::info!(code, result = abi::return_name(code), "FSR frame generation: a context out of use was destroyed");
    }
    s.retired = kept;
}

/// Makes the frame generation context for the swap chain as it is now and
/// the title's upscaler `title`. Whether there is one for that upscaler.
fn make(lib: &super::Lib, s: &mut State, title: usize, debug: bool) -> bool {
    if !s.context.is_null() {
        // (One context, one upscaler: a second upscaler's frames are not
        // mixed into it.)
        return s.made_for.title == title;
    }
    let Some(upscaler) = s.upscalers.iter().copied().find(|u| u.title == title) else { return false };
    if s.refused == Some(title) || s.swap.is_null() || s.swap_chain.is_null() || s.size.contains(&0) || upscaler.max_render.contains(&0) {
        return false;
    }
    let Some(host) = crate::host::host() else { return false };
    let device = host.device.as_raw();
    let offered = super::versions(lib, device, abi::CREATE_FRAMEGEN);
    let names = offered.iter().map(|v| v.1.clone()).collect::<Vec<_>>();
    // FSR 3.1's where the library's own choice is another (see the top).
    let pinned = super::pick_version(&offered, "3.1").filter(|id| offered.first().is_some_and(|first| first.0 != *id));
    let mut over = abi::OverrideVersion { header: abi::Header::new(abi::OVERRIDE_VERSION), version_id: pinned.unwrap_or(0) };
    let mut backend = abi::CreateBackendDx12 { header: abi::Header::new(abi::CREATE_BACKEND_DX12), device };
    if pinned.is_some() {
        backend.header.next = (&raw mut over).cast();
    }
    let mut version = abi::CreateVersion { header: abi::Header::new(abi::CREATE_FRAMEGEN_VERSION), version: abi::FRAMEGEN_VERSION };
    version.header.next = (&raw mut backend).cast();
    // (A 16-bit float back buffer is shown as scRGB, which goes above 1.)
    let hdr = if s.format == DXGI_FORMAT_R16G16B16A16_FLOAT { abi::FRAMEGEN_ENABLE_HIGH_DYNAMIC_RANGE } else { 0 };
    let mut create = abi::CreateFrameGeneration {
        header: abi::Header::new(abi::CREATE_FRAMEGEN),
        flags: (upscaler.flags & abi::FRAMEGEN_FLAGS_PASSED) | hdr | if debug { abi::FRAMEGEN_ENABLE_DEBUG_CHECKING } else { 0 },
        display: s.size,
        max_render: upscaler.max_render,
        back_buffer_format: super::surface_format(s.format),
    };
    create.header.next = (&raw mut version).cast();
    let mut raw = std::ptr::null_mut();
    // SAFETY: a chain of filled descriptions that lives through the call.
    let mut code = unsafe { (lib.create)(&mut raw, (&raw mut create).cast(), std::ptr::null()) };
    if code != abi::OK || raw.is_null() {
        create.header.next = (&raw mut backend).cast();
        raw = std::ptr::null_mut();
        // SAFETY: as above.
        code = unsafe { (lib.create)(&mut raw, (&raw mut create).cast(), std::ptr::null()) };
    }
    if code != abi::OK || raw.is_null() {
        s.refused = Some(title);
        tracing::error!(
            code,
            result = abi::return_name(code),
            flags = format_args!("{:#x}", create.flags),
            display = ?s.size,
            max_render = ?upscaler.max_render,
            back_buffer_format = create.back_buffer_format,
            offered = ?names,
            "FSR frame generation: its context was not made; frames are shown as rendered"
        );
        return false;
    }
    s.context = raw;
    s.made_for = upscaler;
    s.old_prepare = false;
    tracing::info!(
        version = %super::provider_version(lib, &mut s.context),
        offered = ?names,
        pinned_to_3_1 = pinned.is_some(),
        flags = format_args!("{:#x}", create.flags),
        display = ?s.size,
        max_render = ?upscaler.max_render,
        back_buffer_format = create.back_buffer_format,
        "FSR frame generation: its context is made"
    );
    true
}

/// Right behind an upscaling FSR recorded into `host`: the frame's depth and
/// motion vectors (as the upscaling was given them) are handed to frame
/// generation in the same list, and the list is marked with the frame so
/// that the present after its submission is configured for it.
pub(super) fn prepare(host: &crate::host::HostList, up: &Upscale, depth: abi::Resource, motion: abi::Resource, debug: bool) {
    if !SWAPPED.load(Acquire) {
        return;
    }
    let Some(lib) = LIB.get() else { return };
    let mut s = state();
    if !make(lib, &mut s, up.context, debug) {
        return;
    }
    let camera = up.camera;
    if camera.render[0] > s.made_for.max_render[0] || camera.render[1] > s.made_for.max_render[1] {
        once!(warn, "FSR frame generation: a frame is rendered larger than its context was made for; such frames are not prepared");
        return;
    }
    // (The picture generated from is the one presented: frame generation
    // works over the whole of it, and expects the upscaler's output there.)
    if camera.output != s.size {
        once!(
            warn,
            output = ?camera.output,
            shown = ?s.size,
            "FSR frame generation: the upscaler's output is not the size shown; such frames are not prepared"
        );
        return;
    }
    let frame = s.frame + 1;
    let mut desc = abi::Prepare {
        header: abi::Header::new(if s.old_prepare { abi::DISPATCH_FRAMEGEN_PREPARE } else { abi::DISPATCH_FRAMEGEN_PREPARE_V2 }),
        frame_id: frame,
        flags: 0,
        list: host.list.as_raw(),
        render_size: camera.render,
        jitter: camera.jitter,
        motion_scale: camera.motion_scale,
        frame_time_delta: up.frame_ms,
        reset: u8::from(camera.reset),
        camera_near: camera.near,
        camera_far: camera.far,
        camera_fov_angle_vertical: camera.fov_y,
        view_space_to_meters_factor: if up.view_to_meters > 0.0 { up.view_to_meters } else { 1.0 },
        depth,
        motion,
        // The title's FidelityFX calls carry no camera position or axes:
        // a camera at the origin looking along z stands in. (What 3.1 does
        // with them is not known here; FSR 4's frame generation needs the
        // real ones and is not chosen for that reason.)
        camera_position: [0.0; 3],
        camera_up: [0.0, 1.0, 0.0],
        camera_right: [1.0, 0.0, 0.0],
        camera_forward: [0.0, 0.0, 1.0],
    };
    // SAFETY: an open command list, live textures in the states named, a
    // description that lives through the call; one caller at a time.
    let mut code = unsafe { (lib.dispatch)(&mut s.context, (&raw const desc).cast()) };
    if !s.old_prepare && matches!(code, abi::UNKNOWN_DESCRIPTION | abi::NEWER_DESCRIPTION) {
        // (The older description is the start of the newer one.)
        s.old_prepare = true;
        desc.header.kind = abi::DISPATCH_FRAMEGEN_PREPARE;
        // SAFETY: as above.
        code = unsafe { (lib.dispatch)(&mut s.context, (&raw const desc).cast()) };
        tracing::info!(code, "FSR frame generation: the library takes the older prepare description");
    }
    if code != abi::OK {
        once!(warn, code, result = abi::return_name(code), "FSR frame generation: a frame was not prepared (said once)");
        return;
    }
    s.frame = frame;
    drop(s);
    host.mark_upscale(frame);
    if PREPARED.fetch_add(1, Relaxed) == 0 {
        once!(
            info,
            render = ?camera.render,
            depth_format = depth.description.format,
            motion_format = motion.description.format,
            depth_state = depth.state,
            motion_state = motion.state,
            "FSR frame generation: a frame's depth and motion vectors were handed over (first time)"
        );
    }
}

/// A host list that prepared frame `frame` is submitted (in submission
/// order, before the present that follows it).
pub(crate) fn submitted(frame: u64) {
    if SWAPPED.load(Acquire) {
        SUBMITTED.fetch_max(frame, Relaxed);
    }
}

/// The library's swap chain asks for the generated frame, inside our
/// Present, which holds [`STATE`] ([`present_begins`]): `user` is where the
/// frame generation context's handle is kept, as the SDK's own sample
/// passes it.
unsafe extern "C" fn generate(params: *mut abi::Header, user: *mut c_void) -> u32 {
    let Some(lib) = LIB.get() else { return 1 };
    let context = user.cast::<*mut c_void>();
    // SAFETY: the handle's place in `STATE`, which the presenting thread
    // holds for the whole Present.
    if context.is_null() || unsafe { *context }.is_null() {
        return 1;
    }
    // SAFETY: the swap chain's filled description, for our context.
    let code = unsafe { (lib.dispatch)(context, params) };
    if code == abi::OK {
        GENERATED.fetch_add(1, Relaxed);
        GENERATED_ALL.fetch_add(1, Relaxed);
    } else {
        once!(warn, code, result = abi::return_name(code), "FSR frame generation: a frame was not generated (said once)");
    }
    code
}

/// Tells the swap chain what the next present is: frame `frame`, with or
/// without a generated frame in front of it.
fn configure(lib: &super::Lib, s: &mut State, on: bool, frame: u64, hudless: abi::Resource) -> u32 {
    let desc = abi::ConfigureFrameGeneration {
        header: abi::Header::new(abi::CONFIGURE_FRAMEGEN),
        swap_chain: s.swap_chain,
        present_callback: None,
        present_context: std::ptr::null_mut(),
        generate: Some(generate),
        // (A place in a static: it does not move.)
        generate_context: (&raw mut s.context).cast(),
        enabled: u8::from(on),
        allow_async: 0,
        hudless,
        flags: 0,
        only_generated: 0,
        rect: [0, 0, s.size[0] as i32, s.size[1] as i32],
        frame_id: frame,
    };
    // SAFETY: our context and a filled description that lives through the call.
    unsafe { (lib.configure)(&mut s.context, (&raw const desc).cast()) }
}

/// What [`present_begins`] began: the lock, held until [`present_ends`], and
/// the count of generated frames before the present.
pub(crate) struct Presenting {
    state: MutexGuard<'static, State>,
    generated: u64,
}

/// Whether frame generation is in force for the present `presenting` began (no guard: our swap
/// chain is not the library's). Read under the lock the present holds.
pub(crate) fn generates(presenting: &Option<Presenting>) -> bool {
    presenting.as_ref().is_some_and(|p| p.state.applied)
}

/// Before our swap chain's Present: frame generation is on for it when a
/// frame was prepared and submitted since the last present, and it is asked.
/// What it returns is kept until the Present has returned: the SDK wants a
/// Present that may generate serialized with the other calls on the context.
///
/// `without_interface`: the picture of this present as it was in front of
/// the title's interface (a texture of ours in the back buffer's format,
/// always a copy's destination), if there is one.
pub(crate) fn present_begins(without_interface: Option<&ID3D12Resource>) -> Option<Presenting> {
    if !SWAPPED.load(Acquire) {
        return None;
    }
    let lib = LIB.get()?;
    let mut s = state();
    destroy_retired(lib, &mut s, false);
    if !s.context.is_null() {
        let (latest, shown) = (SUBMITTED.load(Relaxed), PRESENTED.load(Relaxed));
        let fresh = latest > shown;
        // (The textures prepared are those the submissions before this
        // present wrote: only the line of submissions orders the two.)
        let ordered = crate::queue::line_on();
        if !ordered {
            once!(warn, "FSR frame generation: the line of submissions did not start; frame generation stays off");
        }
        let on = fresh && ordered && WANTED.load(Relaxed);
        PRESENTED.store(latest, Relaxed);
        let hudless = without_interface.filter(|_| on).map_or(abi::Resource::NONE, |texture| {
            // SAFETY: a live texture.
            let desc = unsafe { texture.GetDesc() };
            abi::Resource { resource: texture.as_raw(), description: super::description(&desc, 0), state: abi::STATE_COPY_DEST }
        });
        let given = !hudless.resource.is_null();
        let code = configure(lib, &mut s, on, latest, hudless);
        s.applied = crate::display::applied(s.applied, on, code == abi::OK);
        if code != abi::OK {
            once!(warn, code, result = abi::return_name(code), "FSR frame generation: a present was not configured (said once)");
        } else if on {
            ON.fetch_add(1, Relaxed);
            if given {
                WITHOUT_INTERFACE.fetch_add(1, Relaxed);
            }
        }
    }
    Some(Presenting { state: s, generated: GENERATED_ALL.load(Relaxed) })
}

/// After our swap chain's Present: whether a frame was generated for it.
pub(crate) fn present_ends(presenting: Option<Presenting>) {
    let Some(presenting) = presenting else { return };
    let generated = GENERATED_ALL.load(Relaxed) != presenting.generated;
    SHOWN.store(if generated { 2 } else { 1 }, Relaxed);
}

/// Our swap chain's buffers are about to be made again: the frame generation
/// context was made for the old size and is taken out of use, and none is
/// made until [`resized`] says what the buffers are now.
pub(crate) fn resizing() {
    if !SWAPPED.load(Acquire) {
        return;
    }
    let mut s = state();
    retire(&mut s, "the swap chain's size or format changes");
    if let Some(lib) = LIB.get() {
        wait_for_presents(lib, &mut s);
    }
    s.size = [0; 2];
}

/// The buffers are what they are now (made again, or left as they were
/// where that failed): the next upscaling makes a context for them.
pub(crate) fn resized(size: [u32; 2], format: DXGI_FORMAT) {
    if !SWAPPED.load(Acquire) {
        return;
    }
    let mut s = state();
    (s.size, s.format, s.refused) = (size, format, None);
}

/// Waits until the swap chain's own threads have shown what they hold.
fn wait_for_presents(lib: &super::Lib, s: &mut State) {
    if s.swap.is_null() {
        return;
    }
    let wait = abi::Header::new(abi::DISPATCH_SWAPCHAIN_WAIT_FOR_PRESENTS);
    // SAFETY: our swap chain context and a description without fields.
    unsafe { (lib.dispatch)(&mut s.swap, &raw const wait) };
}

/// The presenter is about to let the swap chain go (everything sent has
/// run): frame generation off, its contexts destroyed, then the swap chain's
/// context, in the order the SDK gives. The presenter's reference, the last,
/// goes after this.
pub(crate) fn swap_chain_going() {
    if !SWAPPED.swap(false, AcqRel) {
        return;
    }
    let Some(lib) = LIB.get() else { return };
    let mut s = state();
    retire(&mut s, "the swap chain goes");
    wait_for_presents(lib, &mut s);
    destroy_retired(lib, &mut s, true);
    s.swap_chain = std::ptr::null_mut();
    if !s.swap.is_null() {
        // SAFETY: our context; frame generation is off and its presents are shown.
        unsafe { (lib.destroy)(&mut s.swap, std::ptr::null()) };
        s.swap = std::ptr::null_mut();
    }
    s.size = [0; 2];
    s.applied = false;
}

/// The line about frame generation since the last one (with the frame
/// rate's).
pub(super) fn line(frames: f64) {
    if !SWAPPED.load(Acquire) {
        return;
    }
    let [prepared, on, generated, without] = [&PREPARED, &ON, &GENERATED, &WITHOUT_INTERFACE].map(|c| c.swap(0, Relaxed));
    tracing::info!(
        "FSR frame generation per frame: {:.2} frames prepared, {:.2} presents with it on ({:.2} given the picture without the interface), {:.2} frames generated ({} generated so far; asked {})",
        prepared as f64 / frames,
        on as f64 / frames,
        without as f64 / frames,
        generated as f64 / frames,
        GENERATED_ALL.load(Relaxed),
        if WANTED.load(Relaxed) { "on" } else { "off" }
    );
}
