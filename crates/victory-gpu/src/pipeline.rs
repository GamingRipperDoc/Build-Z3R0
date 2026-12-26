//! Pipeline states. Both descriptions start as on PC: the root signature,
//! then the shader stages (five for graphics, one for compute); streams
//! carry the rest of the graphics state as subobjects of the standard
//! types.
//!
//! Host pipelines are made on a pipeline's first draw, not at creation:
//! The title creates some 60,000 pipelines in its first 20
//! seconds and draws with a few dozen (decision 0007, step 3). Shader
//! containers are shared by content hash and translated once, on first
//! use (decision 0003).
//!
//! shortcut: only vertex plus pixel pipelines from streams and compute
//! pipelines get host pipelines; mesh, tessellation and geometry stages,
//! and the plain graphics description, keep their containers only. The 32-byte
//! packet after the header stays zero: titles only copy it inline, which
//! our null command-list limits keep from running.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::HashMap;
use std::mem::offset_of;
use std::sync::{Arc, Mutex, OnceLock};

use bytes::Bytes;

use crate::object::{self, E_INVALIDARG, HRESULT, Iid, Object, PIPELINE, Table, This, guid};
use crate::resource::PAGEABLE_IIDS;
#[cfg(windows)]
use windows::Win32::Graphics::{Direct3D12::D3D12_RT_FORMAT_ARRAY, Dxgi::Common::DXGI_FORMAT};

const PIPELINE_IIDS: [Iid; 4] = [
    guid(
        0x765a30f3,
        0xf624,
        0x4c6f,
        [0xa8, 0x28, 0xac, 0xe9, 0x48, 0x62, 0x24, 0x45],
    ),
    PAGEABLE_IIDS[0],
    PAGEABLE_IIDS[1],
    PAGEABLE_IIDS[2],
];

#[repr(C)]
pub(crate) struct Bytecode {
    code: *const u8,
    size: usize,
}

#[repr(C)]
pub(crate) struct GraphicsHead {
    root: This,
    /// Vertex, pixel, domain, hull, geometry.
    stages: [Bytecode; 5],
}

#[repr(C)]
pub(crate) struct ComputeHead {
    root: This,
    stage: Bytecode,
}

/// A shader container a title passed, shared by every pipeline with the
/// same bytes.
pub(crate) struct Shader {
    pub(crate) stage: &'static str,
    /// The first 8 bytes of its BLAKE3, as logged.
    pub(crate) hash: String,
    container: Bytes,
    /// Its part in the stand-in for the indirect light.
    #[cfg(windows)]
    pub(crate) ambient: Option<crate::ambient::Role>,
    #[cfg(windows)]
    translated: OnceLock<Option<Translated>>,
    /// Whether it is a stage of the structure builder ([`of_builder`]) and
    /// whether it is a per-material ray-tracing resolve (`make::resolves`):
    /// looked up in the container once, not for each of its pipelines.
    #[cfg(windows)]
    builder: OnceLock<bool>,
    #[cfg(windows)]
    resolve: OnceLock<bool>,
}

impl std::fmt::Debug for Shader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.stage, self.hash)
    }
}

/// Every container seen, by full content hash.
static SHADERS: Mutex<Option<HashMap<[u8; 32], Arc<Shader>>>> = Mutex::new(None);

/// What the shader table and the pipeline library keep in memory:
/// containers and those of their bytes that are in memory, translations and
/// the same of their code ([`let_go`]), the bytes of the library's file (kept
/// whole while the library lives) and what its last save wrote.
#[cfg(windows)]
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) fn kept() -> [u64; 7] {
    use std::sync::atomic::Ordering::Relaxed;
    let mut of_shaders = [0; 4];
    let here = |b: &Bytes| if b.here() { b.len() as u64 } else { 0 };
    for shader in all_shaders() {
        of_shaders[0] += 1;
        of_shaders[1] += here(&shader.container);
        if let Some(Some(t)) = shader.translated.get() {
            of_shaders[2] += 1;
            of_shaders[3] += here(&t.code);
        }
    }
    let [containers, container_bytes, translations, code_bytes] = of_shaders;
    [
        containers,
        container_bytes,
        translations,
        code_bytes,
        library::BLOB.load(Relaxed),
        library::SAVED.load(Relaxed),
        library::TRIMMED_BYTES.load(Relaxed),
    ]
}

/// Every shader so far. (To be looked at without the table's lock: their bytes
/// may be busy being read from the disk, and the title's threads want the table.)
#[cfg(windows)]
fn all_shaders() -> Vec<Arc<Shader>> {
    SHADERS.lock().unwrap_or_else(|e| e.into_inner()).iter().flat_map(HashMap::values).cloned().collect()
}

/// The shared container for `bytes`.
fn shader(stage: &'static str, bytes: &[u8]) -> Arc<Shader> {
    let full = blake3::hash(bytes);
    let mut shaders = SHADERS.lock().unwrap_or_else(|e| e.into_inner());
    shaders
        .get_or_insert_with(HashMap::new)
        .entry(*full.as_bytes())
        .or_insert_with(|| {
            Arc::new(Shader {
                stage,
                hash: full.to_hex()[..16].to_owned(),
                container: Bytes::new(bytes, *full.as_bytes(), None),
                #[cfg(windows)]
                ambient: (stage == "compute").then(|| crate::ambient::role(bytes)).flatten(),
                #[cfg(windows)]
                translated: OnceLock::new(),
                #[cfg(windows)]
                builder: OnceLock::new(),
                #[cfg(windows)]
                resolve: OnceLock::new(),
            })
        })
        .clone()
}

/// Lets the bytes of `shaders` go that nobody asked for in `idle` seconds and
/// that are on disk: containers in the file of known shaders, where `find` says,
/// and translations in the shader cache. How many bytes went, of each.
#[cfg(windows)]
fn let_go(shaders: &[Arc<Shader>], idle: u32, find: impl Fn(&[u8; 32]) -> Option<bytes::Place>) -> [usize; 2] {
    let mut went = [0; 2];
    for shader in shaders {
        went[0] += shader.container.let_go(idle, || find(shader.container.hash()));
        if let Some(Some(t)) = shader.translated.get() {
            went[1] += t.code.let_go(idle, || None);
        }
    }
    went
}

/// Starts, once, the thread that lets shader bytes go ([`let_go`]).
/// `VICTORY_SHADERS_IN_MEMORY=1`: none, all bytes stay.
#[cfg(windows)]
fn let_go_in_time() {
    /// Seconds.
    const IDLE: u32 = 30;
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        if std::env::var_os("VICTORY_SHADERS_IN_MEMORY").is_some_and(|v| v == "1") {
            return;
        }
        let _ = std::thread::Builder::new().name("victory-shader-bytes".into()).spawn(|| {
            use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
            // SAFETY: this thread's own.
            unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
            loop {
                std::thread::sleep(std::time::Duration::from_secs(5));
                let mut shaders = all_shaders();
                shaders.retain(|s| s.container.due(IDLE) || matches!(s.translated.get(), Some(Some(t)) if t.code.due(IDLE)));
                // (In the file's order, for a disk that seeks.)
                shaders.sort_by_cached_key(|s| match known::place_of(s.container.hash()) {
                    Some(bytes::Place::Open(_, at)) => at,
                    _ => u64::MAX,
                });
                let [containers, code] = let_go(&shaders, IDLE, known::place_of);
                if containers + code >= 16 << 20 {
                    tracing::info!(
                        "shader bytes let go: {} MB as the title gave them and {} MB translated (they are on disk, and read \
                         back when a pipeline needs them; VICTORY_SHADERS_IN_MEMORY=1 keeps them)",
                        containers >> 20,
                        code >> 20
                    );
                }
            }
        });
    });
}

/// A translated shader and the console resources its code reads.
#[cfg(windows)]
pub(crate) struct Translated {
    /// Without its code (`dxil`), which is `code` ([`Shader::code`]).
    pub(crate) host: victory_shader::emit::HostShader,
    code: Bytes,
    /// A compute program's threads in a group.
    pub(crate) threads: Option<[u32; 3]>,
    pub(crate) used: Vec<victory_shader::UsedResource>,
    pub(crate) tables: crate::draw::TablePlan,
    /// Whether the shader's code can store to buffer memory ([`stores`]);
    /// true when its code is not known.
    pub(crate) stores: bool,
    /// Whether it can store through raw addresses ([`stores_by_address`]).
    pub(crate) stores_by_address: bool,
    /// Whether it stores through a view it picks from the heap by an index,
    /// once asked (`crate::picked`).
    pub(crate) picks: std::sync::atomic::AtomicU8,
}

#[cfg(windows)]
impl Shader {
    /// The translation, made on first use; a shader that does not
    /// translate is logged once.
    pub(crate) fn translated(&self) -> Option<&Translated> {
        self.translated
            .get_or_init(|| {
                let done = self.bytes().and_then(|container| {
                    let done = translate(&container);
                    self.save(&container, &done);
                    done
                });
                match &done {
                    Ok(t) => tracing::info!(
                        stage = self.stage,
                        hash = %self.hash,
                        user_data = t.host.user_data.len(),
                        samplers = t.host.samplers.len(),
                        "shader translated"
                    ),
                    Err(e) => tracing::warn!(
                        stage = self.stage,
                        hash = %self.hash,
                        error = %e,
                        "shader does not translate; its pipelines' draws are dropped"
                    ),
                }
                done.ok()
            })
            .as_ref()
    }
}

#[cfg(windows)]
impl Shader {
    /// The container the title gave.
    fn bytes(&self) -> Result<Arc<[u8]>, String> {
        self.container.get().ok_or_else(|| "its bytes can't be read back from the file of known shaders".to_owned())
    }

    /// The translated code (DXIL): from memory, from the shader cache, or
    /// translated once more if its entry is gone or not the same since.
    pub(crate) fn code(&self) -> Option<Arc<[u8]>> {
        let code = &self.translated()?.code;
        code.get().or_else(|| code.keep(&crate::shader_cache::translate(&self.bytes().ok()?).ok()?.dxil))
    }

    /// `VICTORY_SHADER_SAVE=<dir>`: each shader as the title gave it (`.cdxil`) and as
    /// translated (`.dxil`), by the hash crash reports name it with
    fn save(&self, container: &[u8], done: &Result<Translated, String>) {
        let Some(dir) = std::env::var_os("VICTORY_SHADER_SAVE") else { return };
        let dir = std::path::PathBuf::from(dir);
        let _ = std::fs::create_dir_all(&dir);
        let stem = format!("{}.{}", self.hash, self.stage);
        let _ = std::fs::write(dir.join(format!("{stem}.cdxil")), container);
        if let Some(code) = done.as_ref().ok().and_then(|t| t.code.get()) {
            let _ = std::fs::write(dir.join(format!("{stem}.dxil")), code);
        }
    }

    /// The console programs of the container; `None` if they are not known.
    pub(crate) fn programs(&self) -> Option<Vec<victory_shader::NativeProgram>> {
        use victory_shader::{Container, FourCC};
        let bytes = self.bytes().ok()?;
        let c = Container::parse(&bytes).ok()?;
        let part = c.part(FourCC::DXIL).or(c.part(FourCC::ACCC))?;
        victory_shader::native_programs(part.data).ok()
    }
}

#[cfg(windows)]
fn translate(container: &[u8]) -> Result<Translated, String> {
    use victory_shader::{Container, FourCC, HwStage};
    // The translation depends on it (a view index past a capped heap).
    crate::descriptor::host::probe_view_limit();
    let c = Container::parse(container).map_err(|e| e.to_string())?;
    let programs = match c.part(FourCC::DXIL).or(c.part(FourCC::ACCC)) {
        Some(part) => victory_shader::native_programs(part.data).map_err(|e| e.to_string())?,
        None => Vec::new(),
    };
    let (mut host, entry) = crate::shader_cache::host_shader(container)?;
    let code = std::mem::take(&mut host.dxil);
    let place = entry.map(|path| bytes::Place::Named(path, crate::shader_cache::CODE_AT));
    let code = Bytes::new(&code, *blake3::hash(&code).as_bytes(), place);
    let stores = programs.is_empty() || programs.iter().any(stores);
    let threads = programs.iter().find_map(|p| match &p.io {
        victory_shader::native::StageIo::Cs(cs) if cs.threads.iter().all(|&n| n > 0) => Some(cs.threads),
        _ => None,
    });
    let stores_by_address = programs.is_empty() || programs.iter().any(stores_by_address);
    let used = programs
        .into_iter()
        .find(|p| {
            matches!(
                p.stage,
                HwStage::Vs | HwStage::Ps | HwStage::Ms | HwStage::Cs
            )
        })
        .map(|p| p.used)
        .unwrap_or_default();
    let tables = crate::draw::TablePlan::new(&used, &host.root_indexed_views);
    Ok(Translated {
        host,
        code,
        threads,
        used,
        tables,
        stores,
        stores_by_address,
        picks: Default::default(),
    })
}

/// The compute pipelines of the console's ray-tracing structure builder
/// (`XboxBvhBuilder.dll`; its programs are the ones with a spilled
/// user-data table) run **all or none**. Its stages feed each other
/// through memory: a stage that runs on what a dropped stage never wrote
/// computes its store offsets from garbage. The structures lie in plain
/// title memory, between the title's own objects, and a root view has no
/// size, so those stores land on the neighbours (run 98, with 14 of 35
/// stages translated: the title died within a second of the first builder
/// submission, on pointers that had become bounding-box bit patterns).
///
/// So a builder dispatch runs only while every builder pipeline the title
/// has created has a host pipeline; the first builder dispatch makes them
/// all on the spot instead of over the next frames (a stage "still being
/// made" would be a dropped stage). While one cannot be made the builder
/// is off; it is looked at again when the title creates another. A stage
/// that could not be bound stops the stages after it for the rest of that
/// frame and the next ([`builder_rests`]); it turned the builder off for the
/// rest of the run at first.
///
/// Only with `VICTORY_BVH_BUILDER=1` (the RAY TRACING setting for the title's
/// own ray tracing): without it nothing reads the structures.
#[cfg(windows)]
struct Builder {
    pipelines: Vec<Arc<make::Pending>>,
    /// Every one of `pipelines` has a host pipeline.
    whole: bool,
    /// One could not be made, of so many (0: none).
    off: usize,
    /// No stage runs before this frame.
    rests: u64,
}

#[cfg(windows)]
static BUILDER: Mutex<Builder> = Mutex::new(Builder {
    pipelines: Vec::new(),
    whole: false,
    off: 0,
    rests: 0,
});

/// Whether `shaders` are a pipeline of the structure builder.
#[cfg(windows)]
fn of_builder(shaders: &[Arc<Shader>]) -> bool {
    use victory_shader::{Container, FourCC};
    let [shader] = shaders else { return false };
    if shader.stage != "compute" {
        return false;
    }
    *shader.builder.get_or_init(|| {
        let Ok(bytes) = shader.bytes() else { return false };
        let Ok(c) = Container::parse(&bytes) else { return false };
        c.part(FourCC::DXIL)
            .and_then(|part| victory_shader::native_programs(part.data).ok())
            .is_some_and(|programs| programs.iter().any(victory_shader::spill::is_spilled))
    })
}

/// `VICTORY_BVH_QUARANTINE=1`: what the structure builder's stages store
/// stays in the host's copies and is not copied back into title memory. A
/// check for a first run of the whole builder: a stage that stores where
/// it should not can then not reach the title's own objects (run 98), and
/// the programs that walk the structures read the host's copies anyway.
/// shortcut: not a way to run: the title also reads results back (sizes,
/// counters) and gets none, and a copy's pages are overwritten from title
/// memory when the title writes them.
#[cfg(windows)]
pub(crate) fn builder_quarantined(this: This) -> bool {
    is_builder(this) && quarantine() > 0
}

/// `VICTORY_BVH_QUARANTINE`: 0 (unset) none, 1 all the builder's stores
/// stay in the host's copies, 2 those too except its results in small title
/// buffers (`crate::memory::Use::Builds`), which come back as without the
/// quarantine: the structures' compacted sizes the title reads back and
/// copies them by. On an RTX 5080, =1 turned blue paint and walls pink/red
/// (the sizes never came back); =2 drew them right (run av-q2, 2026-11-26).
#[cfg(windows)]
pub(crate) fn quarantine() -> u8 {
    static ON: OnceLock<u8> = OnceLock::new();
    *ON.get_or_init(|| match std::env::var("VICTORY_BVH_QUARANTINE").as_deref() {
        Ok("1") => 1,
        Ok("2") => 2,
        _ => 0,
    })
}

/// Whether the title's pipeline `this` is one of the structure builder's.
#[cfg(windows)]
pub(crate) fn is_builder(this: This) -> bool {
    !this.is_null() && pipeline(this).builder
}

/// A stage of the builder was dropped after all: none runs for the rest of
/// this frame and the next (what it fed is not there).
#[cfg(windows)]
pub(crate) fn builder_rests(why: &'static str) {
    let mut b = BUILDER.lock().unwrap_or_else(|e| e.into_inner());
    b.rests = crate::frame::current() + 2;
    static SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if SAID.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 20 {
        tracing::warn!(why, "the ray-tracing structure builder rests for this frame and the next: its stages run all or none");
    }
}

/// At a dispatch of a builder pipeline: whether the builder runs (see
/// [`Builder`]).
#[cfg(windows)]
pub(crate) fn builder_runs() -> bool {
    static ALLOWED: OnceLock<bool> = OnceLock::new();
    if !*ALLOWED.get_or_init(|| std::env::var_os("VICTORY_BVH_BUILDER").is_some_and(|v| v == "1")) {
        return false;
    }
    let mut b = BUILDER.lock().unwrap_or_else(|e| e.into_inner());
    if b.off == b.pipelines.len() || crate::frame::current() < b.rests {
        return false;
    }
    if b.whole {
        return true;
    }
    let missing: Vec<String> = b.pipelines.iter().filter(|p| !make::now(p)).map(|p| make::hashes(p)).collect();
    if !missing.is_empty() {
        b.off = b.pipelines.len();
        tracing::warn!(
            missing = missing.len(),
            of = b.pipelines.len(),
            which = ?missing,
            "the ray-tracing structure builder stays off: not all of its programs have a host pipeline, and its stages run all or none"
        );
        return false;
    }
    b.off = 0;
    tracing::info!(
        pipelines = b.pipelines.len(),
        "the ray-tracing structure builder runs: all of its programs have host pipelines"
    );
    b.whole = true;
    true
}

/// Whether a console program can store to buffer memory: it has a buffer,
/// typed-buffer, scalar-memory, flat or global store or atomic, or code
/// that is not all known (an instruction of those kinds outside our table,
/// an indirect jump, code that does not decode). Stores to textures
/// (image instructions) and to the program's own scratch memory do not
/// count: neither reaches a buffer's host copy. After upstream #413,
/// which leaves scalar-memory stores out and counts image stores.
#[cfg(windows)]
fn stores(program: &victory_shader::NativeProgram) -> bool {
    use victory_shader::gfx10::{Encoding, decode};
    let Ok(code) = decode(&program.code) else {
        return true;
    };
    code.iter().any(|i| {
        let name = i.name();
        match i.encoding {
            Encoding::Mubuf
            | Encoding::Mtbuf
            | Encoding::Smem
            | Encoding::Flat
            | Encoding::Global => name.is_none_or(|n| {
                (n.contains("store") || n.contains("atomic")) && !n.contains("scratch")
            }),
            Encoding::Sop1 => name.is_none_or(|n| matches!(n, "s_setpc_b64" | "s_swappc_b64")),
            _ => false,
        }
    })
}

/// Whether a console program can store to memory through raw addresses
/// (`crate::memory`): a flat or global store or atomic, or code that does
/// not decode. The programs that only walk ray-tracing structures do not,
/// whatever they store through views.
#[cfg(windows)]
fn stores_by_address(program: &victory_shader::NativeProgram) -> bool {
    use victory_shader::gfx10::{Encoding, decode};
    let Ok(code) = decode(&program.code) else {
        return true;
    };
    code.iter().any(|i| {
        matches!(i.encoding, Encoding::Flat | Encoding::Global)
            && i.name()
                .is_none_or(|n| (n.contains("store") || n.contains("atomic")) && !n.contains("scratch"))
    })
}

#[repr(C)]
struct Pipeline {
    object: Object,
    packet: [u32; 8],
    /// Each used stage's container.
    shaders: Vec<Arc<Shader>>,
    /// Whether a list has bound it yet (its shaders are logged then).
    bound: std::sync::atomic::AtomicBool,
    /// What its host pipeline is made from, and the host pipeline once made
    /// (by a worker: the title may release the pipeline meanwhile).
    #[cfg(windows)]
    host: Arc<make::Pending>,
    /// One of the ray-tracing structure builder's ([`Builder`]).
    #[cfg(windows)]
    builder: bool,
    /// Its host pipelines made for other render-target formats than it
    /// declares ([`host_pipeline_into`]), once it has one: a pointer in
    /// each of the tens of thousands of pipelines the title makes.
    #[cfg(windows)]
    variants: OnceLock<Box<Variants>>,
}
const _: () = assert!(offset_of!(Pipeline, packet) == 0x10);

/// Host pipelines of a title pipeline made for the formats of the targets
/// its draws write ([`host_pipeline_into`]): four at hand, then more. Added
/// in order, never removed while the title pipeline lives, and looked up
/// without a lock.
#[cfg(windows)]
#[derive(Default)]
struct Variants {
    slots: [OnceLock<Variant>; 4],
    more: OnceLock<Box<Variants>>,
}

#[cfg(windows)]
struct Variant {
    targets: D3D12_RT_FORMAT_ARRAY,
    host: Arc<make::Pending>,
    /// Whether its being ready was logged ([`host_pipeline_into`]).
    logged: std::sync::atomic::AtomicBool,
}

#[cfg(windows)]
fn same_formats(a: &D3D12_RT_FORMAT_ARRAY, b: &D3D12_RT_FORMAT_ARRAY) -> bool {
    a.NumRenderTargets == b.NumRenderTargets && a.RTFormats == b.RTFormats
}

#[cfg(windows)]
impl Variants {
    /// The variant for `targets`, if there is one.
    fn find(&self, targets: &D3D12_RT_FORMAT_ARRAY) -> Option<&Variant> {
        let mut at = self;
        loop {
            for slot in &at.slots {
                // Slots fill in order: past an empty one there is none.
                let v = slot.get()?;
                if same_formats(&v.targets, targets) {
                    return Some(v);
                }
            }
            at = at.more.get()?;
        }
    }

    /// The variant for `targets`, added with the host pipeline `make` gives
    /// if there is none yet; whether it was added here. Of two threads adding
    /// at once, one fills the slot and the other finds it filled and looks at
    /// what it holds (its own pending pipeline is dropped, never queued).
    fn get_or_add(
        &self,
        targets: &D3D12_RT_FORMAT_ARRAY,
        make: impl Fn() -> Arc<make::Pending>,
    ) -> (&Variant, bool) {
        let mut at = self;
        loop {
            for slot in &at.slots {
                let added = slot.get().is_none()
                    && slot
                        .set(Variant {
                            targets: *targets,
                            host: make(),
                            logged: std::sync::atomic::AtomicBool::new(false),
                        })
                        .is_ok();
                let Some(v) = slot.get() else {
                    continue;
                };
                if added || same_formats(&v.targets, targets) {
                    return (v, added);
                }
            }
            at = at.more.get_or_init(Box::default);
        }
    }
}

/// Stage names, in description order.
const GRAPHICS_STAGES: [&str; 5] = ["vertex", "pixel", "domain", "hull", "geometry"];

fn pipeline<'a>(this: This) -> &'a Pipeline {
    // SAFETY: the title passes one of our pipelines.
    unsafe { &*this.cast::<Pipeline>() }
}

/// List method: logs each pipeline's shaders the first time a list binds
/// it, so a run lists the shaders its frames need first.
pub(crate) fn bound(this: This) {
    if this.is_null() {
        return;
    }
    let p = pipeline(this);
    if p.bound.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let frame = crate::frame::current();
    for shader in &p.shaders {
        tracing::info!(pipeline = ?this, frame, stage = shader.stage, size = shader.container.len(), hash = %shader.hash, "first bind");
    }
}

/// A title pipeline's shaders in short, for logs: stage and hash each
/// ("" for none). Unlike [`host_pipeline`] it starts and counts nothing.
pub(crate) fn shader_names(this: This) -> String {
    if this.is_null() {
        return String::new();
    }
    let p = pipeline(this);
    p.shaders.iter().map(|s| format!("{}:{}", s.stage, s.hash)).collect::<Vec<_>>().join(" ")
}

/// A title pipeline's shader hashes joined by "+" (diagnostics). Unlike
/// [`host_pipeline`] it starts and waits for nothing: the host pipeline a
/// draw uses may be one made for its targets ([`host_pipeline_into`]).
#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn shader_hashes(this: This) -> String {
    if this.is_null() {
        return String::new();
    }
    make::hashes(&pipeline(this).host)
}

/// The host pipeline of a title pipeline; `None` if one of its shaders does
/// not translate, the host refuses it, or it is still being made (its first
/// use starts that, see [`make`]).
#[cfg(windows)]
pub(crate) fn host_pipeline<'a>(this: This) -> Option<&'a host::HostPipeline> {
    if this.is_null() {
        return None;
    }
    make::ready(&pipeline(this).host)
}

/// Whether draws get host pipelines made for the formats of the targets
/// bound where their pipeline declares others ([`host_pipeline_into`]).
/// `VICTORY_TARGET_VARIANTS=0`: the declared formats, as before (and the
/// draw path collects no formats).
#[cfg(windows)]
pub(crate) fn target_variants() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_TARGET_VARIANTS").is_none_or(|v| v != "0"))
}

/// The render-target formats a draw into `bound` needs of a pipeline of
/// `shaders` and state `g` where they differ from the declared ones
/// ([`host::retarget`]); `None`: the declared ones. Compute pipelines are
/// told by their stages, as [`host::HostPipeline::new`] does: streams give
/// them a graphics state too.
#[cfg(windows)]
fn wanted(
    shaders: &[Arc<Shader>],
    g: &host::GraphicsState,
    bound: &[DXGI_FORMAT; 8],
) -> Option<D3D12_RT_FORMAT_ARRAY> {
    if shaders.iter().any(|s| s.stage == "compute") {
        return None;
    }
    match host::retarget(&g.targets, bound) {
        host::Retarget::Same => None,
        host::Retarget::Into(t) => Some(t),
        host::Retarget::Refused => {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                let count = (g.targets.NumRenderTargets as usize).min(8);
                tracing::warn!(
                    shaders = ?shaders.iter().map(|s| format!("{}:{}", s.stage, s.hash)).collect::<Vec<_>>(),
                    declared = ?&g.targets.RTFormats[..count],
                    bound = ?&bound[..count],
                    "a pipeline draws into integer targets of other formats than it declares (or the reverse): kept as declared"
                );
            });
            None
        }
    }
}

/// The variant of `p` a draw into `bound` uses, and whether it was added
/// here; `None`: the title pipeline's own host pipeline. With `add` false
/// only an existing variant is found.
#[cfg(windows)]
fn variant<'p>(p: &'p Pipeline, bound: &[DXGI_FORMAT; 8], add: bool) -> Option<(&'p Variant, bool)> {
    variant_if(target_variants(), p, bound, add)
}

/// [`variant`] with the switch given: `on` false, none. A pipeline left out
/// on purpose has none either: its variants would be left out as well (its
/// shaders decide that), and its own host pipeline counts and names the
/// draws left out.
#[cfg(windows)]
fn variant_if<'p>(on: bool, p: &'p Pipeline, bound: &[DXGI_FORMAT; 8], add: bool) -> Option<(&'p Variant, bool)> {
    if !on || make::left_out_on_purpose(&p.host) {
        return None;
    }
    let g = p.host.graphics.as_deref()?;
    let targets = wanted(&p.shaders, g, bound)?;
    if !add {
        return p.variants.get()?.find(&targets).map(|v| (v, false));
    }
    Some(p.variants.get_or_init(Box::default).get_or_add(&targets, || {
        Arc::new(make::Pending::new(p.shaders.clone(), Some(Box::new(g.retargeted(targets)))))
    }))
}

/// The host pipeline of a title pipeline for a draw into views of the
/// formats `bound` (per slot; unknown: no live view): one made with those
/// formats where the title's pipeline declares others ([`host::retarget`]),
/// else [`host_pipeline`]'s. A variant is made on its first use (the bound
/// formats are not known before): until it is made the draw is dropped, as
/// for any pipeline, and one the host refuses gives way to the declared one.
/// The saved pipeline library keeps it for later launches.
///
/// As with [`host_pipeline`], the reference is for the operation the title
/// makes with this pipeline set on its list: the title keeps a pipeline a
/// list refers to alive (D3D12's rule), and its variants live as long.
#[cfg(windows)]
pub(crate) fn host_pipeline_into<'a>(this: This, bound: &[DXGI_FORMAT; 8]) -> Option<&'a host::HostPipeline> {
    if this.is_null() {
        return None;
    }
    let p = pipeline(this);
    let Some((v, added)) = variant(p, bound, true) else {
        #[cfg(feature = "diagnostics")]
        LOOKED.set(Looked::Declared);
        return host_pipeline(this);
    };
    if added {
        known::note(v.host.key(), &p.shaders, v.host.graphics.as_deref());
    }
    let made = make::ready(&v.host);
    if made.is_none() && make::refused(&v.host) {
        #[cfg(feature = "diagnostics")]
        LOOKED.set(Looked::Declared);
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            tracing::warn!(
                shaders = %shader_names(this),
                "the host refused a pipeline made for the formats of the targets bound: drawn with the declared formats"
            );
        });
        return host_pipeline(this);
    }
    #[cfg(feature = "diagnostics")]
    looked(this, made.is_some());
    if made.is_some() && !v.logged.swap(true, std::sync::atomic::Ordering::Relaxed) {
        let declared = p.host.graphics.as_deref().map_or(v.targets, |g| g.targets);
        let count = (v.targets.NumRenderTargets as usize).min(8);
        tracing::info!(
            frame = crate::frame::current(),
            shaders = %shader_names(this),
            declared = ?&declared.RTFormats[..count],
            bound = ?&bound[..count],
            made_with = ?&v.targets.RTFormats[..count],
            "a pipeline is used with targets of other formats than it declares: one made with theirs is ready"
        );
    }
    made
}

/// Host pipelines queued and not made yet.
#[cfg(windows)]
pub(crate) fn making() -> u64 {
    make::waiting()
}

/// Host pipelines made since the start: compiled, or loaded from the saved library.
#[cfg(windows)]
pub(crate) fn made() -> u64 {
    library::MADE.load(std::sync::atomic::Ordering::Relaxed) + library::LOADED.load(std::sync::atomic::Ordering::Relaxed)
}

/// Draws and dispatches asked of pipelines left out on purpose since the last
/// call (ray-tracing passes without the structure builder).
#[cfg(windows)]
pub(crate) fn take_left_out() -> u64 {
    make::take_left_out()
}

/// Draws and dispatches dropped since the last [`take_drops`], by reason
/// (diagnostics).
#[cfg(all(windows, feature = "diagnostics"))]
static DROPS: Mutex<Option<HashMap<String, u64>>> = Mutex::new(None);

/// Shader hashes as printed in the pipeline diagnostics.
#[cfg(all(windows, feature = "diagnostics"))]
fn parse_skip_hashes(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|hash| !hash.is_empty())
        .filter_map(|hash| {
            if hash.len() == 16 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                Some(hash.to_ascii_lowercase())
            } else {
                tracing::warn!(
                    hash,
                    "VICTORY_SKIP_PIPELINES expects 16-digit shader hashes"
                );
                None
            }
        })
        .collect()
}

#[cfg(all(windows, feature = "diagnostics"))]
fn skipped_shader(p: &Pipeline) -> Option<&str> {
    static HASHES: OnceLock<Vec<String>> = OnceLock::new();
    let hashes = HASHES.get_or_init(|| {
        let value = std::env::var("VICTORY_SKIP_PIPELINES").unwrap_or_default();
        parse_skip_hashes(&value)
    });
    if hashes.is_empty() {
        return None;
    }
    p.shaders
        .iter()
        .find(|shader| hashes.contains(&shader.hash))
        .map(|shader| shader.hash.as_str())
}

#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn is_skipped(this: This) -> bool {
    !this.is_null() && skipped_shader(pipeline(this)).is_some()
}

/// What the last lookups of a title pipeline on a thread saw
/// ([`host_pipeline_into`]), for [`drop_reason`] (diagnostics).
#[cfg(all(windows, feature = "diagnostics"))]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Looked {
    /// Its declared host pipeline (none since the last drop).
    Declared,
    /// Its variant for the targets bound, made.
    Made(usize),
    /// Its variant for the targets bound, still being made.
    BeingMade(usize),
}

#[cfg(all(windows, feature = "diagnostics"))]
thread_local! {
    /// See [`Looked`]; [`drop_reason`] takes it.
    static LOOKED: std::cell::Cell<Looked> = const { std::cell::Cell::new(Looked::Declared) };
}

/// Why a drop is put down to a variant still being made (diagnostics).
#[cfg(all(windows, feature = "diagnostics"))]
const VARIANT_BEING_MADE: &str = "being made (for the formats of the targets bound)";

/// Notes that a lookup of the variant of `this` found it `made` or not
/// (diagnostics). Not made stays noted over later lookups of the same
/// operation that find it made (a rectangle draw asks again after its
/// preparation failed): the drop is put down to what decided it.
/// shortcut: an operation whose first lookup waits in vain and a later one
/// finds the variant made is not dropped, and leaves "being made" noted
/// until the next drop or lookup without a variant on this thread.
#[cfg(all(windows, feature = "diagnostics"))]
fn looked(this: This, made: bool) {
    let at = this as usize;
    if !made {
        LOOKED.set(Looked::BeingMade(at));
    } else if LOOKED.get() != Looked::BeingMade(at) {
        LOOKED.set(Looked::Made(at));
    }
}

/// Why a draw or dispatch of `this` was dropped, from what its lookups saw
/// (and taken: the next drop starts afresh); `None` if not for want of its
/// host pipeline (diagnostics). A variant that was made leaves the drop to
/// something else, even if the declared pipeline was never asked for.
#[cfg(all(windows, feature = "diagnostics"))]
fn drop_reason(this: This) -> Option<String> {
    let looked = LOOKED.replace(Looked::Declared);
    if this.is_null() {
        return Some("no pipeline set".to_owned());
    }
    let p = pipeline(this);
    if let Some(hash) = skipped_shader(p) {
        return Some(format!("skipped shader {hash}"));
    }
    match looked {
        Looked::BeingMade(at) if at == this as usize => Some(VARIANT_BEING_MADE.to_owned()),
        Looked::Made(at) if at == this as usize => None,
        _ => make::missing(&p.host),
    }
}

/// Counts a draw or dispatch of `this` intentionally skipped or dropped
/// for want of a host pipeline (diagnostics).
#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn note_drop(this: This) {
    if let Some(why) = drop_reason(this) {
        note_why(why);
    }
}

/// Counts a draw or dispatch dropped for `why` (diagnostics).
#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn note_why(why: String) {
    crate::capture::op(0, || format!("DROPPED {why}"));
    let mut drops = DROPS.lock().unwrap_or_else(|e| e.into_inner());
    *drops.get_or_insert_with(HashMap::new).entry(why).or_default() += 1;
}

/// The drops counted since the last call, most first (diagnostics).
#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn take_drops() -> Vec<(String, u64)> {
    let drops = DROPS.lock().unwrap_or_else(|e| e.into_inner()).take();
    let mut drops: Vec<(String, u64)> = drops.into_iter().flatten().collect();
    // Frame reports only show the first 40 reasons. Keep ties ordered so
    // a HashMap iteration order change cannot change which reasons appear.
    drops.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    drops
}

/// The stage's container, if it has one.
fn copy(stage: &'static str, code: &Bytecode) -> Option<Arc<Shader>> {
    if code.code.is_null() || code.size == 0 {
        return None;
    }
    // SAFETY: the title passes `size` bytes of shader code.
    Some(shader(stage, unsafe {
        std::slice::from_raw_parts(code.code, code.size)
    }))
}

fn hand_out(
    shaders: Vec<Arc<Shader>>,
    #[cfg(windows)] graphics: Option<Box<host::GraphicsState>>,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    tracing::trace!(?shaders, "pipeline state");
    #[cfg(windows)]
    let host = Arc::new(make::Pending::new(shaders.clone(), graphics));
    #[cfg(windows)]
    known::note(host.key(), &shaders, host.graphics.as_deref());
    #[cfg(windows)]
    let_go_in_time();
    #[cfg(windows)]
    make::early(&host);
    #[cfg(windows)]
    let builder = of_builder(&shaders);
    #[cfg(windows)]
    if builder {
        // Another stage: the group is looked at again at its next dispatch.
        let mut b = BUILDER.lock().unwrap_or_else(|e| e.into_inner());
        b.pipelines.push(host.clone());
        b.whole = false;
    }
    let pipeline = Box::new(Pipeline {
        object: Object::new(&FUNCTIONS),
        packet: [0; 8],
        #[cfg(windows)]
        host,
        #[cfg(windows)]
        builder,
        #[cfg(windows)]
        variants: OnceLock::new(),
        shaders,
        bound: std::sync::atomic::AtomicBool::new(false),
    });
    object::hand_out(PIPELINE, pipeline, iid, &PIPELINE_IIDS, out)
}

/// Device method.
pub(crate) extern "system" fn create_graphics(
    _: This,
    desc: *const GraphicsHead,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    let stages = GRAPHICS_STAGES.iter().zip(&desc.stages);
    let shaders = stages.filter_map(|(s, c)| copy(s, c)).collect();
    hand_out(
        shaders,
        #[cfg(windows)]
        None,
        iid,
        out,
    )
}

/// Device method.
pub(crate) extern "system" fn create_compute(
    _: This,
    desc: *const ComputeHead,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    hand_out(
        copy("compute", &desc.stage).into_iter().collect(),
        #[cfg(windows)]
        None,
        iid,
        out,
    )
}

/// Device method 0x1f0: the plain compute description plus console
/// extensions `(desc, extension count, extensions, iid, out)`.
/// shortcut: the extensions (console shader settings) are ignored, as is
/// the rest of the description.
pub(crate) extern "system" fn create_compute_x(
    this: This,
    desc: *const ComputeHead,
    _extensions: u32,
    _extended: *const u8,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    create_compute(this, desc, iid, out)
}

/// A pipeline described as a stream: its size and the subobjects, each a
/// type then its data, padded to 8 bytes.
#[repr(C)]
pub(crate) struct StreamDesc {
    size: usize,
    stream: *const u8,
}

/// A subobject type's size (type included), and the stage it is if it is a
/// shader. The console numbers amplification and mesh shaders 23 and 24
/// (PC: 24 and 25); its own types from 25 on are not sized yet.
fn subobject(kind: u32) -> Option<(usize, Option<&'static str>)> {
    let stage = |name| Some((24, Some(name)));
    match kind {
        1 => stage("vertex"),
        2 => stage("pixel"),
        3 => stage("domain"),
        4 => stage("hull"),
        5 => stage("geometry"),
        6 => stage("compute"),
        23 => stage("amplification"),
        24 => stage("mesh"),
        0 => Some((16, None)),
        12 | 19 => Some((24, None)),
        7 | 15 => Some((40, None)),
        8 => Some((336, None)),
        10 => Some((48, None)),
        11 => Some((56, None)),
        17 => Some((16, None)),
        21 => Some((64, None)),
        22 => Some((32, None)),
        9 | 13 | 14 | 16 | 18 | 20 => Some((8, None)),
        _ => None,
    }
}

/// Device method: a pipeline from a stream; the shaders are kept, and the
/// graphics state for the host pipeline.
pub(crate) extern "system" fn create_stream(
    _: This,
    desc: *const StreamDesc,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    if desc.stream.is_null() {
        return E_INVALIDARG;
    }
    let mut shaders = Vec::new();
    #[cfg(windows)]
    let mut graphics = host::GraphicsState::default();
    let mut at = 0;
    while at + 8 <= desc.size {
        // SAFETY: inside the stream the title passes.
        let kind = unsafe { desc.stream.add(at).cast::<u32>().read_unaligned() };
        let Some((size, stage)) = subobject(kind) else {
            tracing::warn!(
                kind,
                at,
                "pipeline subobject of unknown size; the rest is ignored"
            );
            break;
        };
        if let Some(stage) = stage {
            // SAFETY: a shader subobject has its bytecode at +8.
            let code = unsafe { &*desc.stream.add(at + 8).cast::<Bytecode>() };
            shaders.extend(copy(stage, code));
        }
        #[cfg(windows)]
        // SAFETY: a whole subobject of this kind lies at `at`.
        unsafe {
            graphics.read(kind, desc.stream.add(at))
        };
        at += size;
    }
    hand_out(
        shaders,
        #[cfg(windows)]
        Some(Box::new(graphics)),
        iid,
        out,
    )
}

extern "system" fn query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    let found = object::is(iid, &PIPELINE_IIDS).then_some(this);
    object::answer(PIPELINE, iid, found, out)
}
extern "system" fn release(this: This) -> u32 {
    object::release_boxed::<Pipeline>(this)
}

/// IUnknown 3, object 4, device child 1, pipeline 3.
static FUNCTIONS: Table<24> = {
    let mut f = object::d3d12_object(object::missing_table::<PIPELINE, 24>());
    f[0] = query as *const ();
    f[2] = release as *const ();
    f[7] = object::parent_device as *const (); // 0x38
    Table(f)
};

mod bytes;
#[cfg(windows)]
pub(crate) mod host;
#[cfg(windows)]
pub mod known;
#[cfg(windows)]
mod library;
#[cfg(windows)]
mod make;
#[cfg(windows)]
pub(crate) mod samplers;

/// Lets the pipeline library's mapped file go from memory when no pipeline
/// has loaded for a while (`library::trim`); called by the host's sweep.
#[cfg(windows)]
pub(crate) fn trim_library() {
    library::trim();
}

/// The pipeline library's part of the report when the host device is
/// removed (`library::removal_note`).
#[cfg(windows)]
pub(crate) fn library_removal_note() -> String {
    library::removal_note()
}

/// Keeps compiled host pipelines, and the list of title pipelines to start
/// early, in `dir` (a folder of the cache) across runs.
#[cfg(windows)]
pub fn use_pipeline_cache(dir: std::path::PathBuf) {
    library::use_pipeline_cache(dir);
}

/// Saves the pipeline cache now if anything was added (at the end of a run).
#[cfg(windows)]
pub fn save_pipeline_cache() {
    library::save(true);
}

/// The slow-wait screen's final line (`make`), at the end of a run:
/// `suspended` if the title suspended in time, else its deadline ran out.
#[cfg(windows)]
pub fn session_end(suspended: bool) {
    make::session_end(suspended);
}

#[cfg(test)]
mod tests {
    #[cfg(all(windows, feature = "diagnostics"))]
    #[test]
    fn skip_hashes_accepts_full_hashes_only() {
        assert!(super::parse_skip_hashes(" , ").is_empty());
        assert_eq!(
            super::parse_skip_hashes(" 0123456789ABCDEF, 0123456789abcde, xyz, 0011223344556677,"),
            ["0123456789abcdef", "0011223344556677"]
        );
    }

    use super::*;
    use crate::object::{S_OK, slot};

    fn shaders(p: This) -> Vec<(&'static str, Vec<u8>)> {
        pipeline(p)
            .shaders
            .iter()
            .map(|s| (s.stage, s.container.get().unwrap().to_vec()))
            .collect()
    }

    /// The shader of `container`, translated to `code`, which the shader cache
    /// has in `entry`.
    #[cfg(windows)]
    fn kept_on_disk(container: &[u8], code: &[u8], entry: &std::path::Path) -> Arc<Shader> {
        let kept = |bytes: &[u8], place| Bytes::new(bytes, *blake3::hash(bytes).as_bytes(), place);
        let host = victory_shader::emit::HostShader {
            stage: victory_shader::HwStage::Cs,
            dxil: Vec::new(),
            user_data: Vec::new(),
            samplers: Vec::new(),
            static_samplers: Vec::new(),
            root_cbvs: Vec::new(),
            root_srvs: Vec::new(),
            root_uavs: Vec::new(),
            root_indexed_views: Vec::new(),
            tlas_srvs: Vec::new(),
        };
        let translated = Translated {
            tables: crate::draw::TablePlan::new(&[], &[]),
            host,
            code: kept(code, Some(bytes::Place::Named(entry.to_owned(), crate::shader_cache::CODE_AT))),
            threads: None,
            used: Vec::new(),
            stores: false,
            stores_by_address: false,
            picks: Default::default(),
        };
        Arc::new(Shader {
            stage: "compute",
            hash: "bytes read back".into(),
            container: kept(container, None),
            ambient: None,
            translated: OnceLock::from(Some(translated)),
            builder: OnceLock::new(),
            resolve: OnceLock::new(),
        })
    }

    /// Code that was let go, and whose entry in the shader cache is gone or
    /// another's since, is made again, the same, and stays. (Every hundredth of
    /// the user's own `known-shaders.bin`, which `VICTORY_KNOWN_SHADERS` names.)
    #[cfg(windows)]
    #[test]
    fn code_is_made_again_without_its_entry() {
        let Some(file) = std::env::var_os("VICTORY_KNOWN_SHADERS").map(std::path::PathBuf::from) else {
            eprintln!("VICTORY_KNOWN_SHADERS unset; skipped");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let entry = dir.path().join("entry");
        let book = std::fs::read(&file).unwrap();
        let (mut at, mut made) = (0, 0);
        for n in 0.. {
            // A stage, a hash, a length and the container.
            let Some(head) = book.get(at..at + 37) else { break };
            at += 37;
            let len = u32::from_le_bytes(head[33..].try_into().unwrap()) as usize;
            let Some(container) = book.get(at..at + len) else { break };
            if n % 100 == 0
                && let Ok(done) = crate::shader_cache::translate(container)
            {
                std::fs::write(&entry, [&[0; 12], &done.dxil[..]].concat()).unwrap();
                let shader = kept_on_disk(container, &done.dxil, &entry);
                let place = |_: &_| Some(bytes::Place::Named(file.clone(), at as u64));
                assert_eq!(let_go(std::slice::from_ref(&shader), 0, place), [len, done.dxil.len()]);
                if n % 200 == 0 {
                    std::fs::remove_file(&entry).unwrap();
                } else {
                    std::fs::write(&entry, vec![7; 12 + done.dxil.len()]).unwrap();
                }
                assert!(shader.code().as_deref() == Some(&done.dxil[..]), "shader {n}");
                assert!(shader.translated().unwrap().code.here());
                made += 1;
            }
            at += len;
        }
        assert!(made > 0);
        eprintln!("{made} shaders made again, the same");
    }

    /// A shader whose container and code were let go makes its pipeline from
    /// what is on disk; without that there is none.
    #[cfg(windows)]
    #[test]
    fn a_pipeline_is_made_of_bytes_read_back() {
        if crate::host::host().is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (container, entry) = (dir.path().join("container"), dir.path().join("entry"));
        let hlsl = "[numthreads(1, 1, 1)] void main() {}";
        let code = crate::host::compile(hlsl, windows::core::s!("main"), windows::core::s!("cs_5_1")).unwrap();
        std::fs::write(&container, b"not a container").unwrap();
        std::fs::write(&entry, [&[0; 12], &code[..]].concat()).unwrap();
        let shader = kept_on_disk(b"not a container", &code, &entry);
        let all = [shader.clone()];
        let place = |hash: &[u8; 32]| {
            assert_eq!(hash, blake3::hash(b"not a container").as_bytes());
            Some(bytes::Place::Named(container.clone(), 0))
        };
        assert_eq!(let_go(&all, 60, place), [0, 0], "used just now");
        assert!(host::HostPipeline::new(&all, None).is_some());
        assert_eq!(let_go(&all, 0, place), [15, code.len()]);
        assert!(!shader.container.here() && !shader.translated().unwrap().code.here());
        assert!(host::HostPipeline::new(&all, None).is_some(), "read back");
        assert_eq!(shader.bytes().as_deref(), Ok(&b"not a container"[..]));
        // The shader cache emptied meanwhile: translated again, which this can't be.
        let_go(&all, 0, place);
        std::fs::remove_file(&entry).unwrap();
        assert!(host::HostPipeline::new(&all, None).is_none());
    }

    #[test]
    fn pipelines_keep_their_shaders() {
        let (vs, ps) = ([1u8, 2, 3], [4u8; 5]);
        let none = || Bytecode {
            code: std::ptr::null(),
            size: 0,
        };
        let desc = GraphicsHead {
            root: std::ptr::null(),
            stages: [
                Bytecode {
                    code: vs.as_ptr(),
                    size: vs.len(),
                },
                Bytecode {
                    code: ps.as_ptr(),
                    size: ps.len(),
                },
                none(),
                none(),
                none(),
            ],
        };
        let mut p = std::ptr::null();
        assert_eq!(
            create_graphics(std::ptr::null(), &desc, &PIPELINE_IIDS[0], &mut p),
            S_OK
        );
        assert_eq!(
            shaders(p),
            [("vertex", vs.to_vec()), ("pixel", ps.to_vec())]
        );
        // A second pipeline with the same pixel shader shares its container.
        let mut q = std::ptr::null();
        create_graphics(std::ptr::null(), &desc, &PIPELINE_IIDS[0], &mut q);
        assert!(Arc::ptr_eq(
            &pipeline(p).shaders[1],
            &pipeline(q).shaders[1]
        ));
        assert_eq!(slot::<extern "system" fn(This) -> u32>(p, 0x10)(p), 0);
    }

    /// The stream layout the title builds (title+0x86f090): root
    /// signature, five shader slots (the first a mesh shader), blend, sample
    /// mask, rasterizer, depth-stencil 1, sample description, input layout,
    /// topology, render target and depth formats: 0x2b0 bytes.
    #[test]
    fn streams_yield_their_shaders() {
        let (ms, ps) = ([9u8; 7], [4u8; 5]);
        let mut stream = vec![0u8; 0x2b0];
        let mut put = |at: usize, v: u64| stream[at..at + 8].copy_from_slice(&v.to_le_bytes());
        for (at, kind) in [
            (0x10, 24),
            (0x28, 2),
            (0x40, 3),
            (0x58, 4),
            (0x70, 5),
            (0x88, 8),
            (0x1d8, 9),
            (0x1e0, 10),
            (0x210, 21),
            (0x250, 17),
            (0x260, 12),
            (0x278, 14),
            (0x280, 15),
            (0x2a8, 16),
        ] {
            put(at, kind);
        }
        put(0x18, ms.as_ptr() as u64);
        put(0x20, ms.len() as u64);
        put(0x30, ps.as_ptr() as u64);
        put(0x38, ps.len() as u64);
        // Topology type 3 (triangles), one render target of format 28.
        put(0x278, 14 | 3 << 32);
        put(0x280, 15 | 28 << 32);
        put(0x2a0, 1 << 32);
        let desc = StreamDesc {
            size: stream.len(),
            stream: stream.as_ptr(),
        };
        let mut p = std::ptr::null();
        let hr = create_stream(std::ptr::null(), &desc, &PIPELINE_IIDS[0], &mut p);
        assert_eq!(hr, S_OK);
        assert_eq!(shaders(p), [("mesh", ms.to_vec()), ("pixel", ps.to_vec())]);
        #[cfg(windows)]
        {
            let g = pipeline(p).host.graphics.as_deref().unwrap();
            assert_eq!(g.topology.0, 3);
            assert_eq!(
                (g.targets.NumRenderTargets, g.targets.RTFormats[0].0),
                (1, 28)
            );
        }
    }

    /// A pipeline from a stream of the given shader subobjects (kind,
    /// bytecode) and one render target of format `format`.
    #[cfg(windows)]
    fn stream_pipeline(stages: &[(u32, &[u8])], format: u32) -> This {
        let mut stream = vec![0u8; 24 * stages.len() + 40];
        let mut put = |at: usize, v: u64| stream[at..at + 8].copy_from_slice(&v.to_le_bytes());
        for (i, (kind, code)) in stages.iter().enumerate() {
            put(24 * i, u64::from(*kind));
            put(24 * i + 8, code.as_ptr() as u64);
            put(24 * i + 16, code.len() as u64);
        }
        let at = 24 * stages.len();
        put(at, 15 | u64::from(format) << 32);
        // NumRenderTargets, after the eight formats.
        put(at + 0x20, 1 << 32);
        let desc = StreamDesc {
            size: stream.len(),
            stream: stream.as_ptr(),
        };
        let mut p = std::ptr::null();
        assert_eq!(create_stream(std::ptr::null(), &desc, &PIPELINE_IIDS[0], &mut p), S_OK);
        p
    }

    #[cfg(windows)]
    fn bound(format: i32) -> [DXGI_FORMAT; 8] {
        let mut b = [DXGI_FORMAT(0); 8];
        b[0] = DXGI_FORMAT(format);
        b
    }

    /// Streams give compute pipelines a graphics state too, formats and all:
    /// targets left bound by earlier draws must not make variants of them.
    #[cfg(windows)]
    #[test]
    fn compute_pipelines_keep_their_own_host_pipeline() {
        let cs = [7u8; 9];
        let p = stream_pipeline(&[(6, &cs)], 24);
        let title = pipeline(p);
        assert_eq!(title.host.graphics.as_deref().unwrap().targets.RTFormats[0].0, 24);
        assert!(variant_if(true, title, &bound(28), true).is_none());
        assert!(title.variants.get().is_none());
    }

    /// The binoculars' case: declared R10G10B10A2_UNORM (24), drawn into
    /// R8G8B8A8_UNORM (28).
    #[cfg(windows)]
    #[test]
    fn draws_into_other_formats_get_one_variant_each() {
        let (vs, ps) = ([1u8, 5, 3], [4u8, 6]);
        let p = stream_pipeline(&[(1, &vs), (2, &ps)], 24);
        let title = pipeline(p);
        assert!(variant_if(true, title, &bound(24), true).is_none());
        assert!(variant_if(true, title, &bound(0), true).is_none());
        // Switched off (`VICTORY_TARGET_VARIANTS=0`): the declared formats.
        assert!(variant_if(false, title, &bound(28), true).is_none());
        // Nothing allocated for pipelines that need no variant.
        assert!(title.variants.get().is_none());
        let (v, added) = variant_if(true, title, &bound(28), true).unwrap();
        assert!(added);
        assert_eq!(v.host.graphics.as_deref().unwrap().targets.RTFormats[0].0, 28);
        let (again, added) = variant_if(true, title, &bound(28), true).unwrap();
        assert!(!added && std::ptr::eq(v, again));
        assert!(variant_if(true, title, &bound(28), false).is_some_and(|(found, _)| std::ptr::eq(found, v)));
        assert!(variant_if(false, title, &bound(28), false).is_none());
        assert_eq!(title.host.graphics.as_deref().unwrap().targets.RTFormats[0].0, 24);
    }

    /// A pipeline left out on purpose gets no variant (it would be left out
    /// too): its own host pipeline counts its draws and names why.
    #[cfg(windows)]
    #[test]
    fn pipelines_left_out_get_no_variant() {
        let (vs, ps) = ([2u8, 5, 3], [4u8, 7]);
        let p = stream_pipeline(&[(1, &vs), (2, &ps)], 24);
        // SAFETY: the test's own pipeline; no other reference to it is held.
        let title = unsafe { &mut *p.cast_mut().cast::<Pipeline>() };
        let g = title.host.graphics.as_deref().unwrap();
        let mut host = make::Pending::new(title.shaders.clone(), Some(Box::new(g.retargeted(g.targets))));
        make::set_left_out(&mut host, "left out for the test");
        title.host = Arc::new(host);
        let title = pipeline(p);
        assert!(variant_if(true, title, &bound(28), true).is_none());
        assert!(title.variants.get().is_none());
    }

    /// Drops are put down to what the lookups of their operation saw: none
    /// when the variant was made (the declared pipeline never asked for),
    /// "being made" when one lookup found it so, even if a later one found it
    /// made; taken by the drop.
    #[cfg(all(windows, feature = "diagnostics"))]
    #[test]
    fn drops_are_put_down_to_the_pipeline_looked_up() {
        let (vs, ps, other_ps) = ([3u8, 5, 3], [4u8, 8], [4u8, 9]);
        let p = stream_pipeline(&[(1, &vs), (2, &ps)], 24);
        let other = stream_pipeline(&[(1, &vs), (2, &other_ps)], 24);
        looked(p, true);
        assert_eq!(drop_reason(p), None);
        looked(p, false);
        looked(p, true);
        assert_eq!(drop_reason(p).as_deref(), Some(VARIANT_BEING_MADE));
        assert_ne!(drop_reason(p).as_deref(), Some(VARIANT_BEING_MADE));
        looked(other, false);
        assert_ne!(drop_reason(p).as_deref(), Some(VARIANT_BEING_MADE));
    }

    #[cfg(windows)]
    #[test]
    fn variants_are_kept_past_the_first_four() {
        let variants = Variants::default();
        let targets = |f: i32| {
            let mut t = D3D12_RT_FORMAT_ARRAY {
                NumRenderTargets: 1,
                ..Default::default()
            };
            t.RTFormats[0] = DXGI_FORMAT(f);
            t
        };
        let new = || Arc::new(make::Pending::new(Vec::new(), None));
        let first: Vec<*const Variant> = (1..=6)
            .map(|f| {
                let (v, added) = variants.get_or_add(&targets(f), new);
                assert!(added);
                std::ptr::from_ref(v)
            })
            .collect();
        for f in [5, 6, 1] {
            let (v, added) = variants.get_or_add(&targets(f), new);
            assert!(!added);
            assert!(std::ptr::eq(v, first[f as usize - 1]));
            assert!(variants.find(&targets(f)).is_some_and(|found| std::ptr::eq(found, v)));
        }
        assert!(variants.find(&targets(7)).is_none());
    }
}
