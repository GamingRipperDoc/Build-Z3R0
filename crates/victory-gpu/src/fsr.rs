//! AMD FSR upscaling through AMD's own FidelityFX library for Windows, loaded
//! at run time from a folder of the user's; off by default.
//!
//! - `VICTORY_FSR=1`: the title's FidelityFX upscaling (its `ffxDispatch`,
//!   served by `victory_hle::modules::fidelityfx`) is done by AMD's PC library
//!   instead of the title's console one, from the same colour, depth, motion
//!   vectors, exposure and masks into the same output, at the same place of
//!   the title's command list. The title speaks the same API, so jitter,
//!   motion vector scale, camera and flags are passed on as it gives them.
//!   Which FSR runs is the library's choice for the GPU: FSR 4 on a Radeon it
//!   supports with a current driver, FSR 3.1 elsewhere; the log names it.
//! - `VICTORY_FSR_MODE` (native, quality, balanced, performance,
//!   ultraperformance): the render scale the app patches the title's renderer
//!   to, as `VICTORY_DLSS_MODE` is for DLSS.
//! - `VICTORY_FSR_DIR`: the folder of `amd_fidelityfx_loader_dx12.dll` and
//!   `amd_fidelityfx_upscaler_dx12.dll` (default [`DEFAULT_DIR`] under the
//!   current folder; `scripts\get-amd-fsr.ps1` fetches them from AMD).
//! - `VICTORY_FSR_VERSION=3.1` (or `4`, `4.1.2`): another of the versions the
//!   library offers than its own choice, for a comparison.
//! - `VICTORY_FSR_DEBUG=1`: the library checks what it is given and its
//!   messages go to the log.
//! - `VICTORY_FSR_FRAMEGEN` (1 on, 0 ready but off): AMD's frame generation
//!   beside the upscaling ([`framegen`]); it needs a third file of AMD's,
//!   `amd_fidelityfx_framegeneration_dx12.dll`, in the same folder.
//!
//! A missing folder or file, or one not signed by AMD, leaves the title's own
//! upscaling as it was, with a warning in the log. Once the library is loaded
//! the title renders through its FidelityFX path at the scale asked, which
//! its own console upscaler cannot serve: if the library then makes no
//! upscaler on the host device, no upscaling runs (an error in the log, and
//! the line about upscalings counts them as failed). DLSS and DLSS frame
//! generation (`crate::streamline`) go first: FSR is only started when
//! Streamline offers neither.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

pub(crate) mod abi;
pub(crate) mod framegen;

use std::ffi::{CStr, c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::*};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use crate::streamline::{self, EXPOSURE, Mode, OUTPUT, Taken, Upscale, plan};

/// Where AMD's files are looked for without `VICTORY_FSR_DIR`, under the
/// current folder.
pub const DEFAULT_DIR: &str = r"amd-sdk\FidelityFX\signedbin";
/// The library the five functions come from, and the one it loads for an
/// upscaler.
pub const LOADER: &str = "amd_fidelityfx_loader_dx12.dll";
pub const UPSCALER: &str = "amd_fidelityfx_upscaler_dx12.dll";
/// The one it loads for frame generation (`VICTORY_FSR_FRAMEGEN`).
pub const FRAMEGEN: &str = framegen::LIBRARY;
/// What the name on the certificate that signed them must contain.
const SIGNER: &str = "Advanced Micro Devices";

/// What the user asked for, read from the environment once.
#[derive(Clone, Debug)]
pub struct Asked {
    pub on: bool,
    pub mode: Mode,
    pub dir: PathBuf,
    /// `VICTORY_FSR_VERSION`: the start of a version's number.
    pub version: Option<String>,
    pub debug: bool,
    /// `VICTORY_FSR_FRAMEGEN`: frame generation made ready, and whether it
    /// is on from the start.
    pub framegen: Option<bool>,
}

impl Asked {
    /// The switches; an unknown mode name is an error.
    pub fn from_env() -> Result<Self, String> {
        let var = |name: &str| std::env::var(name).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
        let on = |name: &str| var(name).is_some_and(|v| v == "1");
        let asked = on("VICTORY_FSR");
        // (A start without FSR is not stopped by a mode it does not use.)
        let mode = match var("VICTORY_FSR_MODE").map(|name| (Mode::from_name(&name), name)) {
            Some((Some(mode), _)) => mode,
            Some((None, name)) if asked => {
                return Err(format!(
                    "VICTORY_FSR_MODE={name}: not one of native, quality, balanced, performance, ultraperformance"
                ));
            }
            _ => Mode::Quality,
        };
        Ok(Asked {
            on: asked,
            mode,
            dir: var("VICTORY_FSR_DIR").map_or_else(|| PathBuf::from(DEFAULT_DIR), PathBuf::from),
            version: var("VICTORY_FSR_VERSION"),
            debug: on("VICTORY_FSR_DEBUG"),
            framegen: var("VICTORY_FSR_FRAMEGEN").map(|v| v == "1"),
        })
    }
}

/// A mode's name as FSR names it (its full-size mode is "native").
pub fn mode_name(mode: Mode) -> &'static str {
    if mode == Mode::Dlaa { "native" } else { mode.name() }
}

/// The library's exported functions.
struct Lib {
    _upscaler: streamline::Library,
    /// The frame generation library, when it was asked for and is there.
    _framegen: Option<streamline::Library>,
    _loader: streamline::Library,
    create: abi::Create,
    destroy: abi::Destroy,
    query: abi::Query,
    dispatch: abi::Dispatch,
    configure: abi::Dispatch,
}

static LIB: OnceLock<Lib> = OnceLock::new();
static PLAN: OnceLock<Asked> = OnceLock::new();

/// An upscaler of the library's, made for one of the title's.
struct Context {
    /// The title's FidelityFX context it stands in for.
    title: usize,
    /// Which of the upscalers made so far it is: the title may make a context
    /// at the address of one it destroyed while a list of its still holds an
    /// upscaling for the old one.
    serial: u64,
    raw: *mut c_void,
    /// The version that runs, as the library names it.
    version: String,
}

// SAFETY: a handle of the library's, used by one caller at a time (the lock).
unsafe impl Send for Context {}

/// The upscalers made; also the lock the library's calls on them are made
/// under.
static CONTEXTS: Mutex<Vec<Context>> = Mutex::new(Vec::new());

fn contexts() -> std::sync::MutexGuard<'static, Vec<Context>> {
    CONTEXTS.lock().unwrap_or_else(|e| e.into_inner())
}

// Since the last line about it: upscalings recorded, failed, left to the
// title; and recorded in all.
static DONE: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);
static FORWARDED: AtomicU64 = AtomicU64::new(0);
static DONE_ALL: AtomicU64 = AtomicU64::new(0);
/// Upscalers made so far (their serials).
static SERIALS: AtomicU64 = AtomicU64::new(0);

/// Loads AMD's library from `asked.dir`; call once, before the title's
/// imports are bound. Fails soft: whether it is there to take upscalings.
pub fn init(asked: &Asked) -> bool {
    if !asked.on {
        return false;
    }
    match load(&asked.dir, asked.framegen.is_some()) {
        Ok(lib) => {
            let framegen = lib._framegen.is_some();
            let _ = LIB.set(lib);
            if let Some(on) = asked.framegen.filter(|_| framegen) {
                framegen::planned(on);
            }
            let _ = PLAN.set(asked.clone());
            tracing::info!(
                folder = %asked.dir.display(),
                mode = mode_name(asked.mode),
                version = asked.version.as_deref().unwrap_or("the library's choice"),
                frame_generation = match asked.framegen.filter(|_| framegen) {
                    Some(true) => "on",
                    Some(false) => "ready, off",
                    None => "not asked or not there",
                },
                "FSR: AMD's FidelityFX library is loaded; it takes the title's upscalings"
            );
            true
        }
        Err(why) => {
            tracing::warn!(folder = %asked.dir.display(), "FSR: {why}; FSR stays off, the title's own upscaling runs");
            false
        }
    }
}

fn load(dir: &Path, framegen: bool) -> Result<Lib, String> {
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    // Signed by AMD, and from its own folder and System32 only, never the
    // current folder.
    let open = |name: &str| -> Result<streamline::Library, String> {
        let path = std::path::absolute(dir.join(name)).map_err(|e| e.to_string())?;
        if !path.is_file() {
            return Err(format!("no {name} in that folder (VICTORY_FSR_DIR)"));
        }
        streamline::verify_signature(&path, Some(SIGNER))?;
        let file = streamline::wide(&path);
        // SAFETY: a NUL-terminated full path.
        let module =
            unsafe { LoadLibraryExW(file.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if module.is_null() {
            return Err(format!("{name} did not load ({})", std::io::Error::last_os_error()));
        }
        Ok(streamline::Library(module))
    };
    // The upscaler first: the loader looks for it among the modules already
    // loaded, then beside the program, then (2.4.0 on) beside itself.
    let upscaler = open(UPSCALER)?;
    // Frame generation's, if asked; without it the upscaling still runs.
    let framegen = if framegen {
        open(framegen::LIBRARY)
            .inspect_err(|why| tracing::warn!("FSR frame generation: {why}; it stays off (Get-AMD-FSR.cmd fetches that file too)"))
            .ok()
    } else {
        None
    };
    let loader = open(LOADER)?;
    let find = |name: &CStr| {
        // SAFETY: a loaded module and a NUL-terminated name.
        unsafe { GetProcAddress(loader.0, name.as_ptr().cast()) }
            .map(|f| f as *const c_void)
            .ok_or_else(|| format!("{LOADER} has no {}", name.to_string_lossy()))
    };
    macro_rules! get {
        ($name:literal, $t:ty) => {
            // SAFETY: the export of that name has the header's signature.
            unsafe { std::mem::transmute::<*const c_void, $t>(find($name)?) }
        };
    }
    Ok(Lib {
        create: get!(c"ffxCreateContext", abi::Create),
        destroy: get!(c"ffxDestroyContext", abi::Destroy),
        query: get!(c"ffxQuery", abi::Query),
        dispatch: get!(c"ffxDispatch", abi::Dispatch),
        configure: get!(c"ffxConfigure", abi::Dispatch),
        _upscaler: upscaler,
        _framegen: framegen,
        _loader: loader,
    })
}

/// Whether FSR is to take the title's upscale dispatches (`VICTORY_FSR=1` and
/// AMD's library loaded): `victory_hle` then puts its own functions in front
/// of the title's FidelityFX.
pub fn upscaling() -> bool {
    LIB.get().is_some()
}

/// The library's messages (`VICTORY_FSR_DEBUG=1` asks for its checks): the
/// first fifty, then every thousandth.
unsafe extern "C" fn message(kind: u32, text: *const u16) {
    static SEEN: AtomicU64 = AtomicU64::new(0);
    if text.is_null() {
        return;
    }
    let seen = SEEN.fetch_add(1, Relaxed);
    if seen >= 50 && !seen.is_multiple_of(1000) {
        return;
    }
    let mut len = 0;
    // SAFETY: a NUL-terminated wide string for the call.
    while len < 2048 && unsafe { *text.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: `len` characters of it.
    let text = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) });
    let text = text.trim_end();
    if kind == 0 {
        tracing::error!(target: "fsr", "{text}");
    } else {
        tracing::warn!(target: "fsr", "{text}");
    }
}

/// The versions the library offers for `device` of what description `kind`
/// creates (an upscaler, frame generation), as it orders them: ids and names.
fn versions(lib: &Lib, device: *mut c_void, kind: u64) -> Vec<(u64, String)> {
    let mut count: u64 = 0;
    let mut query = abi::QueryGetVersions {
        header: abi::Header::new(abi::QUERY_GET_VERSIONS),
        create_desc_type: kind,
        device,
        output_count: &raw mut count,
        version_ids: std::ptr::null_mut(),
        version_names: std::ptr::null_mut(),
    };
    // SAFETY: a query without a context; the count comes back.
    let code = unsafe { (lib.query)(std::ptr::null_mut(), (&raw mut query).cast()) };
    if code != abi::OK || count == 0 || count > 64 {
        return Vec::new();
    }
    let mut ids = vec![0u64; count as usize];
    let mut names = vec![std::ptr::null::<c_char>(); count as usize];
    query.version_ids = ids.as_mut_ptr();
    query.version_names = names.as_mut_ptr();
    // SAFETY: room for `count` ids and names.
    let code = unsafe { (lib.query)(std::ptr::null_mut(), (&raw mut query).cast()) };
    if code != abi::OK {
        return Vec::new();
    }
    let got = (count as usize).min(ids.len());
    (0..got)
        .map(|i| {
            // SAFETY: a NUL-terminated name of the library's, copied at once.
            let name = if names[i].is_null() { String::new() } else { unsafe { CStr::from_ptr(names[i]) }.to_string_lossy().into_owned() };
            (ids[i], name)
        })
        .collect()
}

/// The first of `versions` whose number starts with `wanted`'s ("3.1" takes
/// "3.1.6", "FSR 4" takes "4.1.2"); numbers are compared from their first
/// digit on.
fn pick_version(versions: &[(u64, String)], wanted: &str) -> Option<u64> {
    let number = |s: &str| s.trim_start_matches(|c: char| !c.is_ascii_digit()).to_ascii_lowercase();
    let wanted = number(wanted);
    if wanted.is_empty() {
        return None;
    }
    versions.iter().find(|(_, name)| number(name).starts_with(&wanted)).map(|&(id, _)| id)
}

/// The version an upscaler runs, as the library names it.
fn provider_version(lib: &Lib, raw: &mut *mut c_void) -> String {
    let mut query = abi::QueryProviderVersion {
        header: abi::Header::new(abi::QUERY_PROVIDER_VERSION),
        version_id: 0,
        version_name: std::ptr::null(),
    };
    // SAFETY: a live context and a description to fill.
    let code = unsafe { (lib.query)(raw, (&raw mut query).cast()) };
    if code != abi::OK || query.version_name.is_null() {
        return "?".to_owned();
    }
    // SAFETY: a NUL-terminated name of the library's, copied at once.
    unsafe { CStr::from_ptr(query.version_name) }.to_string_lossy().into_owned()
}

/// The video memory an upscaler holds, in bytes.
fn memory(lib: &Lib, raw: &mut *mut c_void) -> Option<u64> {
    let mut usage = abi::EffectMemoryUsage::default();
    let mut query =
        abi::QueryUpscaleGpuMemory { header: abi::Header::new(abi::QUERY_UPSCALE_GPU_MEMORY), usage: &raw mut usage };
    // SAFETY: a live context and a description to fill.
    let code = unsafe { (lib.query)(raw, (&raw mut query).cast()) };
    (code == abi::OK).then_some(usage.total)
}

/// The title made its FidelityFX upscaler `title` with these creation flags
/// and largest sizes: the library's upscaler for it is made on the host
/// device, at the sizes the title asked for. Whether it was.
pub fn upscaler_made(title: usize, flags: u32, max_render: [u32; 2], max_output: [u32; 2]) -> bool {
    let (Some(lib), Some(asked)) = (LIB.get(), PLAN.get()) else { return false };
    // (A context of the title's at an address we still hold an upscaler for:
    // that one goes first.)
    upscaler_destroyed(title);
    let Some(host) = crate::host::host() else {
        tracing::error!("FSR: no host device to make the upscaler on; no upscaling will run");
        return false;
    };
    let device = host.device.as_raw();
    let offered = versions(lib, device, abi::CREATE_UPSCALE);
    let wanted = asked.version.as_deref().and_then(|wanted| {
        let id = pick_version(&offered, wanted);
        if id.is_none() {
            tracing::warn!(
                offered = ?offered.iter().map(|v| v.1.as_str()).collect::<Vec<_>>(),
                "FSR: VICTORY_FSR_VERSION={wanted} is none of the versions offered; the library's choice runs"
            );
        }
        id
    });
    let mut over = abi::OverrideVersion { header: abi::Header::new(abi::OVERRIDE_VERSION), version_id: wanted.unwrap_or(0) };
    let mut backend = abi::CreateBackendDx12 { header: abi::Header::new(abi::CREATE_BACKEND_DX12), device };
    if wanted.is_some() {
        backend.header.next = (&raw mut over).cast();
    }
    let mut version =
        abi::CreateUpscaleVersion { header: abi::Header::new(abi::CREATE_UPSCALE_VERSION), version: abi::UPSCALER_VERSION };
    version.header.next = (&raw mut backend).cast();
    let mut create = abi::CreateUpscale {
        header: abi::Header::new(abi::CREATE_UPSCALE),
        flags: (flags & abi::UPSCALE_FLAGS_PASSED) | if asked.debug { abi::UPSCALE_ENABLE_DEBUG_CHECKING } else { 0 },
        max_render,
        max_output,
        message: Some(message),
    };
    let mut raw = std::ptr::null_mut();
    // With the version this was written against named, as the SDK asks from
    // 2.1 on; a provider that does not know that description gets none.
    create.header.next = (&raw mut version).cast();
    // SAFETY: a chain of filled descriptions that lives through the call.
    let mut code = unsafe { (lib.create)(&mut raw, (&raw mut create).cast(), std::ptr::null()) };
    if code != abi::OK || raw.is_null() {
        create.header.next = (&raw mut backend).cast();
        raw = std::ptr::null_mut();
        // SAFETY: as above.
        code = unsafe { (lib.create)(&mut raw, (&raw mut create).cast(), std::ptr::null()) };
    }
    if code != abi::OK || raw.is_null() {
        tracing::error!(
            code,
            result = abi::return_name(code),
            flags = format_args!("{:#x}", create.flags),
            ?max_render,
            ?max_output,
            offered = ?offered.iter().map(|v| v.1.as_str()).collect::<Vec<_>>(),
            "FSR: the upscaler was not made; no upscaling will run (start without VICTORY_FSR)"
        );
        return false;
    }
    let running = provider_version(lib, &mut raw);
    tracing::info!(
        version = %running,
        offered = ?offered.iter().map(|v| v.1.as_str()).collect::<Vec<_>>(),
        flags = format_args!("{:#x}", create.flags),
        ?max_render,
        ?max_output,
        video_memory_mb = memory(lib, &mut raw).map(|b| b >> 20),
        "FSR: the upscaler is made in place of the title's own"
    );
    contexts().push(Context { title, serial: SERIALS.fetch_add(1, Relaxed) + 1, raw, version: running });
    framegen::upscaler_made(title, flags, max_render);
    true
}

/// The title's FidelityFX upscaler `title` is destroyed: ours for it goes
/// once submitted work has run.
pub fn upscaler_destroyed(title: usize) {
    let Some(lib) = LIB.get() else { return };
    if !contexts().iter().any(|c| c.title == title) {
        return;
    }
    // (Not under the lock: work that is sent now may dispatch on it.)
    crate::external::finish_submitted();
    // (Frame generation was fed from this upscaler's inputs.)
    framegen::upscaler_destroyed(title);
    let gone = {
        let mut contexts = contexts();
        let at = contexts.iter().position(|c| c.title == title);
        at.map(|i| contexts.swap_remove(i))
    };
    if let Some(mut gone) = gone {
        // SAFETY: our context; nothing that names it is in flight.
        let code = unsafe { (lib.destroy)(&mut gone.raw, std::ptr::null()) };
        tracing::info!(code, result = abi::return_name(code), "FSR: the title's upscaler was destroyed; ours for it too");
    }
}

/// The upscaling `up` asked for on the title's thread: FSR records it at this
/// place of the title's list instead; the title's own runs otherwise.
pub fn upscale(up: &Upscale) -> Taken {
    if !upscaling() {
        return Taken::No("FSR is not loaded");
    }
    let Some(serial) = contexts().iter().find(|c| c.title == up.context).map(|c| c.serial) else {
        return Taken::No("FSR made no upscaler for this context (see the error above)");
    };
    if [streamline::COLOUR, streamline::DEPTH, streamline::MOTION, OUTPUT].iter().any(|&i| up.resources[i].0.is_null()) {
        return Taken::No("a required texture (colour, depth, motion vectors, output) is missing");
    }
    if up.camera.render.contains(&0) || up.camera.output.contains(&0) {
        return Taken::No("an empty render or output size");
    }
    if let Err(why) = streamline::validate(up, true) {
        return Taken::No(why);
    }
    let up = *up;
    if !crate::list::external(up.list, Box::new(move |host| dispatch(host, &up, serial))) {
        return Taken::No("the title's list records nowhere (no host list)");
    }
    Taken::Fsr
}

/// The title's own upscaling ran instead.
pub fn forwarded() {
    FORWARDED.fetch_add(1, Relaxed);
}

/// An upscaling that was not taken here and could not be left to the title
/// either (its own context is made smaller than the sizes asked): none ran.
/// Counted as failed.
pub fn unserved() {
    FAILED.fetch_add(1, Relaxed);
}

/// An upscaling was not recorded: counted, and each reason said once.
fn failed(why: &str) {
    FAILED.fetch_add(1, Relaxed);
    static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !seen.iter().any(|s| s == why) && seen.len() < 16 {
        seen.push(why.to_owned());
        tracing::warn!("FSR: an upscaling was not recorded: {why} (the output keeps what it had)");
    }
}

/// FSR in place of the title's upscaling, recorded into `host` (where the
/// title's list is now), on the upscaler `serial` that was there for it when
/// the title asked. Whether the list's state has to be set again.
fn dispatch(host: &crate::host::HostList, up: &Upscale, serial: u64) -> bool {
    let Some(lib) = LIB.get() else { return false };
    let camera = up.camera;
    // The inputs as a compute shader's would be (aliased views, uploads of
    // title-written textures, depth twins), then in the states FSR is told.
    let used = |i: usize| !up.resources[i].0.is_null() && (i != EXPOSURE || camera.flags & plan::FFX_AUTO_EXPOSURE == 0);
    let mut resources = [abi::Resource::NONE; 7];
    for (i, slot) in resources.iter_mut().enumerate() {
        if !used(i) {
            continue;
        }
        let (resource, state) = up.resources[i];
        if i != OUTPUT && crate::external::prepare_input(host, resource).is_none() {
            failed("an input could not be prepared");
            return false;
        }
        let wanted = if i == OUTPUT { plan::output_state(state) } else { plan::input_state(state) };
        let Some((texture, legal)) = crate::external::host_texture(host, resource, wanted) else {
            failed("a texture has no host copy");
            return false;
        };
        let Some(told) = ffx_state(legal).filter(|_| legal == wanted) else {
            failed("a texture cannot be in the state FSR needs");
            return false;
        };
        // SAFETY: a live texture.
        let desc = unsafe { texture.GetDesc() };
        *slot = abi::Resource { resource: texture.as_raw(), description: description(&desc, up.formats[i]), state: told };
    }
    let desc = abi::DispatchUpscale {
        header: abi::Header::new(abi::DISPATCH_UPSCALE),
        list: host.list.as_raw(),
        resources,
        jitter: camera.jitter,
        motion_scale: camera.motion_scale,
        render_size: camera.render,
        upscale_size: camera.output,
        enable_sharpening: u8::from(up.sharpness.is_some()),
        sharpness: up.sharpness.unwrap_or(0.0).clamp(0.0, 1.0),
        frame_time_delta: up.frame_ms,
        pre_exposure: if up.pre_exposure > 0.0 { up.pre_exposure } else { 1.0 },
        reset: u8::from(camera.reset),
        camera_near: camera.near,
        camera_far: camera.far,
        camera_fov_angle_vertical: camera.fov_y,
        view_space_to_meters_factor: if up.view_to_meters > 0.0 { up.view_to_meters } else { 1.0 },
        flags: up.dispatch_flags & abi::DISPATCH_FLAGS_PASSED,
    };
    let called = {
        let mut contexts = contexts();
        contexts.iter_mut().find(|c| c.title == up.context && c.serial == serial).map(|context| {
            // SAFETY: an open command list, live textures in the states named, a
            // description that lives through the call; one caller at a time.
            let code = unsafe { (lib.dispatch)(&mut context.raw, (&raw const desc).cast()) };
            (code, (DONE_ALL.load(Relaxed) == 0).then(|| context.version.clone()))
        })
    };
    let Some((code, version)) = called else {
        failed("its upscaler is gone");
        return false;
    };
    if code != abi::OK {
        failed(&format!("ffxDispatch: {} ({code})", abi::return_name(code)));
        // (What it recorded before it failed may have changed the list's state.)
        return true;
    }
    crate::external::output_written(up.resources[OUTPUT].0);
    // Frame generation reads the same depth and motion vectors, right here.
    framegen::prepare(
        host,
        up,
        resources[streamline::DEPTH],
        resources[streamline::MOTION],
        PLAN.get().is_some_and(|asked| asked.debug),
    );
    DONE.fetch_add(1, Relaxed);
    if DONE_ALL.fetch_add(1, Relaxed) == 0 {
        tracing::info!(
            version = version.as_deref().unwrap_or("?"),
            render = ?camera.render,
            output = ?camera.output,
            hdr = camera.flags & plan::FFX_HIGH_DYNAMIC_RANGE != 0,
            depth_inverted = camera.depth_inverted(),
            auto_exposure = resources[EXPOSURE].resource.is_null(),
            reactive = !resources[streamline::REACTIVE].resource.is_null(),
            transparency = !resources[5].resource.is_null(),
            display_motion_vectors = camera.display_motion_vectors(),
            sharpness = ?up.sharpness,
            jitter = ?camera.jitter,
            motion_vector_scale = ?camera.motion_scale,
            formats = ?resources.iter().map(|r| r.description.format).collect::<Vec<_>>(),
            states = ?resources.iter().map(|r| r.state).collect::<Vec<_>>(),
            "FSR: upscaling recorded in place of the title's FidelityFX (first time)"
        );
    }
    true
}

/// The FidelityFX state that means host resource state `state` to the PC
/// backend (the reverse of `plan::host_state` for the states an upscaling's
/// textures are put in).
fn ffx_state(state: u32) -> Option<u32> {
    Some(match state {
        0x8 => abi::STATE_UNORDERED_ACCESS,
        0x40 => abi::STATE_COMPUTE_READ,
        0x80 => abi::STATE_PIXEL_READ,
        0xc0 => abi::STATE_COMPUTE_READ | abi::STATE_PIXEL_READ,
        0x4 => abi::STATE_RENDER_TARGET,
        0x10 => abi::STATE_DEPTH_ATTACHMENT,
        0 => abi::STATE_COMMON,
        _ => return None,
    })
}

/// What the library is told of a host resource (the SDK's
/// `ffxApiGetResourceDX12`). Where the host format names no way to read the
/// texels (a typeless family), the format the title named for it is given, if
/// it is one of that family.
fn description(desc: &D3D12_RESOURCE_DESC, title_format: u32) -> abi::ResourceDescription {
    let mut d = abi::ResourceDescription::default();
    if desc.Dimension == D3D12_RESOURCE_DIMENSION_UNKNOWN {
        return d;
    }
    if desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
        d.kind = abi::TYPE_BUFFER;
        d.usage = abi::USAGE_UAV;
        d.width = desc.Width as u32;
        d.height = desc.Height;
    } else {
        d.usage = match desc.Format {
            DXGI_FORMAT_D16_UNORM | DXGI_FORMAT_D32_FLOAT => abi::USAGE_DEPTHTARGET,
            DXGI_FORMAT_D24_UNORM_S8_UINT | DXGI_FORMAT_D32_FLOAT_S8X24_UINT => abi::USAGE_DEPTHTARGET | abi::USAGE_STENCILTARGET,
            _ => 0,
        };
        if desc.Flags.0 & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0 != 0 {
            d.usage |= abi::USAGE_UAV;
        }
        d.width = desc.Width as u32;
        d.height = desc.Height;
        d.depth = u32::from(desc.DepthOrArraySize);
        d.mip_count = u32::from(desc.MipLevels);
        d.kind = match desc.Dimension {
            D3D12_RESOURCE_DIMENSION_TEXTURE1D => abi::TYPE_TEXTURE1D,
            D3D12_RESOURCE_DIMENSION_TEXTURE2D if desc.DepthOrArraySize == 6 => abi::TYPE_TEXTURE_CUBE,
            D3D12_RESOURCE_DIMENSION_TEXTURE2D => abi::TYPE_TEXTURE2D,
            D3D12_RESOURCE_DIMENSION_TEXTURE3D => abi::TYPE_TEXTURE3D,
            _ => 0,
        };
    }
    let format = surface_format(desc.Format);
    d.format = if abi::named_in(format, title_format) { title_format } else { format };
    d
}

/// The FidelityFX surface format of a DXGI format (the SDK's
/// `ffxApiGetSurfaceFormatDX12`).
fn surface_format(format: DXGI_FORMAT) -> u32 {
    match format {
        DXGI_FORMAT_R32G32B32A32_TYPELESS => abi::FORMAT_R32G32B32A32_TYPELESS,
        DXGI_FORMAT_R32G32B32A32_FLOAT => abi::FORMAT_R32G32B32A32_FLOAT,
        DXGI_FORMAT_R32G32B32A32_UINT => abi::FORMAT_R32G32B32A32_UINT,
        DXGI_FORMAT_R16G16B16A16_TYPELESS => abi::FORMAT_R16G16B16A16_TYPELESS,
        DXGI_FORMAT_R16G16B16A16_FLOAT => abi::FORMAT_R16G16B16A16_FLOAT,
        DXGI_FORMAT_R32G32_TYPELESS => abi::FORMAT_R32G32_TYPELESS,
        DXGI_FORMAT_R32G32_FLOAT => abi::FORMAT_R32G32_FLOAT,
        DXGI_FORMAT_R32G8X24_TYPELESS | DXGI_FORMAT_D32_FLOAT_S8X24_UINT | DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS => {
            abi::FORMAT_R32_FLOAT
        }
        DXGI_FORMAT_R24G8_TYPELESS | DXGI_FORMAT_D24_UNORM_S8_UINT | DXGI_FORMAT_R24_UNORM_X8_TYPELESS => abi::FORMAT_R32_UINT,
        DXGI_FORMAT_X32_TYPELESS_G8X24_UINT | DXGI_FORMAT_X24_TYPELESS_G8_UINT => abi::FORMAT_R8_UINT,
        DXGI_FORMAT_R10G10B10A2_TYPELESS => abi::FORMAT_R10G10B10A2_TYPELESS,
        DXGI_FORMAT_R10G10B10A2_UNORM => abi::FORMAT_R10G10B10A2_UNORM,
        DXGI_FORMAT_R11G11B10_FLOAT => abi::FORMAT_R11G11B10_FLOAT,
        DXGI_FORMAT_R8G8B8A8_TYPELESS => abi::FORMAT_R8G8B8A8_TYPELESS,
        DXGI_FORMAT_R8G8B8A8_UNORM => abi::FORMAT_R8G8B8A8_UNORM,
        DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => abi::FORMAT_R8G8B8A8_SRGB,
        DXGI_FORMAT_R8G8B8A8_SNORM => abi::FORMAT_R8G8B8A8_SNORM,
        DXGI_FORMAT_B8G8R8A8_TYPELESS => abi::FORMAT_B8G8R8A8_TYPELESS,
        DXGI_FORMAT_B8G8R8A8_UNORM => abi::FORMAT_B8G8R8A8_UNORM,
        DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => abi::FORMAT_B8G8R8A8_SRGB,
        DXGI_FORMAT_R16G16_TYPELESS => abi::FORMAT_R16G16_TYPELESS,
        DXGI_FORMAT_R16G16_FLOAT => abi::FORMAT_R16G16_FLOAT,
        DXGI_FORMAT_R16G16_UINT => abi::FORMAT_R16G16_UINT,
        DXGI_FORMAT_R32_UINT => abi::FORMAT_R32_UINT,
        DXGI_FORMAT_R32_TYPELESS => abi::FORMAT_R32_TYPELESS,
        DXGI_FORMAT_D32_FLOAT | DXGI_FORMAT_R32_FLOAT => abi::FORMAT_R32_FLOAT,
        DXGI_FORMAT_R8G8_UINT => abi::FORMAT_R8G8_UINT,
        DXGI_FORMAT_R8G8_TYPELESS => abi::FORMAT_R8G8_TYPELESS,
        DXGI_FORMAT_R8G8_UNORM => abi::FORMAT_R8G8_UNORM,
        DXGI_FORMAT_R16_TYPELESS => abi::FORMAT_R16_TYPELESS,
        DXGI_FORMAT_R16_FLOAT => abi::FORMAT_R16_FLOAT,
        DXGI_FORMAT_R16_UINT => abi::FORMAT_R16_UINT,
        DXGI_FORMAT_D16_UNORM | DXGI_FORMAT_R16_UNORM => abi::FORMAT_R16_UNORM,
        DXGI_FORMAT_R16_SNORM => abi::FORMAT_R16_SNORM,
        DXGI_FORMAT_R8_TYPELESS => abi::FORMAT_R8_TYPELESS,
        DXGI_FORMAT_R8_UNORM | DXGI_FORMAT_A8_UNORM => abi::FORMAT_R8_UNORM,
        DXGI_FORMAT_R8_SNORM => abi::FORMAT_R8_SNORM,
        DXGI_FORMAT_R8_UINT => abi::FORMAT_R8_UINT,
        DXGI_FORMAT_R9G9B9E5_SHAREDEXP => abi::FORMAT_R9G9B9E5_SHAREDEXP,
        _ => abi::FORMAT_UNKNOWN,
    }
}

/// The line about the upscalings since the last one (with the frame rate's).
pub(crate) fn line(frames: f64) {
    if !upscaling() {
        return;
    }
    let [done, failed, forwarded] = [&DONE, &FAILED, &FORWARDED].map(|c| c.swap(0, Relaxed));
    tracing::info!(
        "FSR per frame: {:.2} upscalings by FSR, {:.2} failed, {:.2} left to the title's FidelityFX ({} by FSR so far)",
        done as f64 / frames,
        failed as f64 / frames,
        forwarded as f64 / frames,
        DONE_ALL.load(Relaxed)
    );
    framegen::line(frames);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_is_picked_by_the_start_of_its_number() {
        let offered = vec![(0x8000_0001, "4.1.3 *".to_owned()), (7, "4.1.2".to_owned()), (5, "3.1.6".to_owned()), (2, "2.3.4".to_owned())];
        assert_eq!(pick_version(&offered, "3.1"), Some(5));
        assert_eq!(pick_version(&offered, "FSR 3"), Some(5));
        assert_eq!(pick_version(&offered, "4"), Some(0x8000_0001));
        assert_eq!(pick_version(&offered, "4.1.2"), Some(7));
        assert_eq!(pick_version(&offered, "2"), Some(2));
        assert_eq!(pick_version(&offered, "5"), None);
        assert_eq!(pick_version(&offered, "newest"), None);
        let named = vec![(9, "FSR 4.1.2".to_owned())];
        assert_eq!(pick_version(&named, "4.1"), Some(9));
    }

    #[test]
    fn states_go_back_to_the_names_the_backend_reads() {
        // What `plan` puts an upscaling's textures in, named back.
        for ffx in [0x2, 0x4, 0x8, 0xc, 0x100, 0x200] {
            let host = plan::host_state(ffx).unwrap();
            assert_eq!(ffx_state(host), Some(ffx), "{ffx:#x}");
        }
        assert_eq!(ffx_state(plan::input_state(0x14)), Some(0xc));
        assert_eq!(ffx_state(plan::output_state(0x100)), Some(abi::STATE_UNORDERED_ACCESS));
        assert_eq!(ffx_state(0x800), None);
    }

    fn texture(format: DXGI_FORMAT, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 1706,
            Height: 960,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            Flags: flags,
            ..Default::default()
        }
    }

    #[test]
    fn resources_are_described_as_the_sdk_describes_them() {
        let colour = description(&texture(DXGI_FORMAT_R16G16B16A16_FLOAT, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET), 0);
        assert_eq!(
            colour,
            abi::ResourceDescription { kind: abi::TYPE_TEXTURE2D, format: abi::FORMAT_R16G16B16A16_FLOAT, width: 1706, height: 960, depth: 1, mip_count: 1, flags: 0, usage: 0 }
        );
        let depth = description(&texture(DXGI_FORMAT_D32_FLOAT, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL), 0);
        assert_eq!((depth.format, depth.usage), (abi::FORMAT_R32_FLOAT, abi::USAGE_DEPTHTARGET));
        let output = description(&texture(DXGI_FORMAT_R11G11B10_FLOAT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS), 0);
        assert_eq!((output.format, output.usage), (abi::FORMAT_R11G11B10_FLOAT, abi::USAGE_UAV));
        // A typeless host texture is read as the title named it; a named one stays.
        let typeless = texture(DXGI_FORMAT_R32_TYPELESS, D3D12_RESOURCE_FLAG_NONE);
        assert_eq!(description(&typeless, abi::FORMAT_R32_FLOAT).format, abi::FORMAT_R32_FLOAT);
        assert_eq!(description(&typeless, 0).format, abi::FORMAT_R32_TYPELESS);
        // ... but not as a format of another family.
        assert_eq!(description(&typeless, abi::FORMAT_R16G16B16A16_FLOAT).format, abi::FORMAT_R32_TYPELESS);
        assert_eq!(description(&typeless, abi::FORMAT_R32_UINT).format, abi::FORMAT_R32_UINT);
        assert_eq!(description(&texture(DXGI_FORMAT_R16G16_FLOAT, D3D12_RESOURCE_FLAG_NONE), abi::FORMAT_R32_FLOAT).format, abi::FORMAT_R16G16_FLOAT);
        assert_eq!(surface_format(DXGI_FORMAT_BC1_UNORM), abi::FORMAT_UNKNOWN);
        assert_eq!(mode_name(Mode::Dlaa), "native");
        assert_eq!(mode_name(Mode::Balanced), "balanced");
    }
}
