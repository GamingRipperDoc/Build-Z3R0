//! Translated shaders kept on disk (decision 0003): under the configured
//! cache folder, keyed by the container's content and by the translator
//! (the BLAKE3 of its sources) and its settings, so a changed translator
//! never serves an old translation. Entries go through
//! `victory-pipeline`'s content-addressed cache, which writes them
//! atomically; an entry that does not read back is translated again.
//!
//! The entry is our own encoding of [`HostShader`]: a field added to it
//! must be added to `encode` and `decode` too (entries of older builds
//! are ignored anyway). An entry with ray-tracing structure bindings
//! ([`HostShader::tlas_srvs`]) is marked [`MAGIC_RT`] and has them at its
//! end; every other entry is as it was ([`MAGIC`]), so the translations
//! cached before them are still served.

use std::path::PathBuf;
use std::sync::{Mutex, Once, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use victory_pipeline::{Cache, Converter};
use victory_shader::emit::{HostShader, StaticSampler, UserData};
use victory_shader::resource::RootIndexedView;
use victory_shader::{HwStage, RootType};

static CACHE: OnceLock<Cache> = OnceLock::new();
static HITS: AtomicU64 = AtomicU64::new(0);
static MISSES: AtomicU64 = AtomicU64::new(0);
/// Translations of this run that could not be written into the cache.
static NOT_KEPT: AtomicU64 = AtomicU64::new(0);

/// How many translations of this run are not in the cache, as they could not
/// be written there (`victory shaders`: not all is done then).
pub fn not_kept() -> u64 {
    NOT_KEPT.load(Ordering::Relaxed)
}

/// Keeps translated shaders in `dir` from now on.
pub fn use_shader_cache(dir: PathBuf) {
    #[cfg(windows)]
    crate::pipeline::samplers::use_folder(dir.with_file_name("pipelines"));
    match Cache::open(dir) {
        Ok(cache) => {
            let _ = CACHE.set(cache);
        }
        Err(e) => tracing::warn!(error = %e, "no shader cache"),
    }
}

/// Shaders found in the cache and translated since the start.
pub(crate) fn counts() -> (u64, u64) {
    (HITS.load(Ordering::Relaxed), MISSES.load(Ordering::Relaxed))
}

/// The translator's switches whose values are always part of [`build`]. One
/// that is missing (there or in [`KEYED_WHILE_SET`]) has no effect against a
/// warm cache: a run is served what an earlier one cached without it. It has
/// happened with seven of them, so a test compares these lists with the
/// translator's source.
const KEYED: &[&str] = &[
    "VICTORY_WAVE_WIDE",
    "VICTORY_WAVE_DEEP_SKIPS",
    "VICTORY_WAVE_OWN_BITS",
    "VICTORY_WAVE_LOCAL",
    "VICTORY_F16_NEAREST",
    "VICTORY_FILTER_3D",
    "VICTORY_HELPER_OWN",
    "VICTORY_HELPER_HANDLES",
    "VICTORY_FIRSTLANE_OWN",
    "VICTORY_FIRST_HALF",
    "VICTORY_STRICT_JOINS",
    "VICTORY_MESH_OUTPUT_STRICT",
    "VICTORY_BVH_FENCES",
    "VICTORY_BVH_BOUNDS",
    "VICTORY_THREAD_TICKET",
    "VICTORY_MEMORY_NEAR",
    "VICTORY_LDS_LOOP_ATOMICS",
    "VICTORY_LDS_BOUNDS",
    "VICTORY_LDS_FIRST_INIT",
    "VICTORY_LOOPS_WAVE",
];

/// As [`KEYED`], but part of it only while set.
const KEYED_WHILE_SET: &[&str] = &[
    "VICTORY_CONSTANT_MARKS",
    "VICTORY_LDS_START",
    "VICTORY_WATER_TILE_SLOTS",
    "VICTORY_WAVE_LOOP_SKIPS",
];

/// What identifies a translation beside its container: the translator
/// (the BLAKE3 of its sources, `build.rs`), the settings it runs with, and
/// what it was told of the host. Not our executable: a rebuild of anything
/// else used to translate every shader again.
fn build() -> [u8; 32] {
    // The view heap's null slot differs by host GPU: a translation cached
    // without the clamp must not be served (`host_settings` below).
    crate::descriptor::host::probe_view_limit();
    static FIXED: OnceLock<Vec<u8>> = OnceLock::new();
    let fixed = FIXED.get_or_init(|| {
        let limit = victory_shader::emit::loop_limit();
        if limit != victory_shader::emit::DEFAULT_LOOP_LIMIT {
            tracing::warn!(
                limit,
                "VICTORY_SHADER_LOOP_LIMIT: translated loops stop sooner"
            );
        }
        let mut bytes = env!("VICTORY_TRANSLATOR").as_bytes().to_vec();
        bytes.extend_from_slice(&limit.to_le_bytes());
        // Which group barriers wait is part of the translation too.
        bytes.push(victory_shader::emit::group_sync());
        // So are the switches that pick the form of a wave64 program:
        // without them here a run with `VICTORY_WAVE_WIDE=0` was
        // served the translations an earlier run of the same
        // executable had cached with the switch unset.
        for name in KEYED {
            bytes.extend_from_slice(name.as_bytes());
            bytes.push(b'=');
            if let Some(value) = std::env::var_os(name) {
                bytes.extend_from_slice(value.as_encoded_bytes());
            }
            bytes.push(0);
        }
        // So are these, only while they are set: without them the translations
        // cached before they were part of this are still served.
        for name in KEYED_WHILE_SET {
            if let Some(value) = std::env::var_os(name) {
                bytes.extend_from_slice(name.as_bytes());
                bytes.push(b'=');
                bytes.extend_from_slice(value.as_encoded_bytes());
                bytes.push(0);
            }
        }
        // So is whether pixel programs keep the console's early depth test
        // (`VICTORY_EARLY_DEPTH=1`): only while it is on, so that the
        // translations cached without it are still served without it.
        if victory_shader::emit::early_depth() {
            tracing::info!(
                "VICTORY_EARLY_DEPTH=1: pixel programs whose console code tests depth before them get the host's early depth-stencil test"
            );
            bytes.extend_from_slice(b"VICTORY_EARLY_DEPTH=1");
            bytes.push(0);
        }
        // So is hardware ray tracing (`VICTORY_HW_RT=1`, the title's ray
        // queries lifted to DXR `RayQuery`), only while it is on: asked for
        // and the device can do it (`hwrt::device_made` decided before
        // `probe_view_limit` above returned), so a card without DXR 1.1 is
        // served the translations of a run without the switch.
        if victory_shader::emit::hw_rt() {
            bytes.extend_from_slice(b"VICTORY_HW_RT=1");
            bytes.push(0);
        }
        // So is the NaN scrub (`VICTORY_NAN_SCRUB=1`), only while it is on.
        if victory_shader::emit::nan_scrub() {
            bytes.extend_from_slice(b"VICTORY_NAN_SCRUB=1");
            bytes.push(0);
        }
        // So is bindless usage feedback (`VICTORY_BINDLESS_FEEDBACK=1`,
        // `crate::feedback`), only while it is on: every program that takes a
        // texture from the heap stores to the feedback buffer then.
        if victory_shader::emit::bindless_feedback() {
            bytes.extend_from_slice(b"VICTORY_BINDLESS_FEEDBACK=1");
            bytes.push(0);
        }
        // And which clean-up passes ran over the translated code.
        bytes.extend_from_slice(&victory_shader::emit::shader_opt().to_le_bytes());
        bytes
    });
    let mut hash = blake3::Hasher::new();
    hash.update(fixed);
    for value in victory_shader::emit::host_settings() {
        hash.update(&value.to_le_bytes());
    }
    *hash.finalize().as_bytes()
}

/// What tells one set of translations from another ([`build`]).
pub(crate) fn translation() -> [u8; 32] {
    build()
}

/// Puts the translation of `container` into the cache before any title asks
/// for it (`victory shaders`): whether it was there already, or why it does
/// not translate. The host is opened first, as a run does: what the card
/// can do decides the form of some programs.
pub fn precompile(container: &[u8]) -> Result<bool, String> {
    let _ = crate::host::host();
    let misses = MISSES.load(Ordering::Relaxed);
    host_shader(container)?;
    // (Counts other threads' misses too: the caller only adds them up.)
    Ok(MISSES.load(Ordering::Relaxed) == misses)
}

/// The translation of a console shader container, from the cache when
/// there is one, and its entry there (its code is at [`CODE_AT`]), if it could
/// be kept.
pub(crate) fn host_shader(container: &[u8]) -> Result<(HostShader, Option<PathBuf>), String> {
    let shader = match CACHE.get() {
        Some(cache) => cached(cache, &build(), container, translate),
        None => translate(container).map(|shader| (shader, None)),
    }?;
    // Its static samplers into the list every process makes them from.
    #[cfg(windows)]
    crate::pipeline::samplers::know(&shader.0.static_samplers);
    Ok(shader)
}

/// The translation of a console shader container, made now, whatever is in the
/// cache.
pub(crate) fn translate(container: &[u8]) -> Result<HostShader, String> {
    victory_shader::emit::translate(container).map_err(|e| e.to_string())
}

/// The cache entry's converter: the build and the container in, the
/// encoded translation out. `ran` tells a miss from a hit.
struct Translate<F> {
    translate: F,
    ran: AtomicBool,
    /// What it translated last, for when the entry can't be written.
    made: Mutex<Option<HostShader>>,
}

impl<F: Fn(&[u8]) -> Result<HostShader, String> + Send + Sync> Converter for Translate<F> {
    fn id(&self) -> &'static str {
        "shader.dxil"
    }
    fn version(&self) -> u32 {
        // The build fingerprint in the input does the versioning.
        1
    }
    fn convert(&self, input: &[u8]) -> anyhow::Result<Vec<u8>> {
        self.ran.store(true, Ordering::Relaxed);
        let shader = (self.translate)(&input[32..]).map_err(anyhow::Error::msg)?;
        let entry = encode(&shader);
        *self.made.lock().unwrap_or_else(|e| e.into_inner()) = Some(shader);
        Ok(entry)
    }
}

fn cached(
    cache: &Cache,
    build: &[u8; 32],
    container: &[u8],
    translate: impl Fn(&[u8]) -> Result<HostShader, String> + Send + Sync,
) -> Result<(HostShader, Option<PathBuf>), String> {
    let input = [&build[..], container].concat();
    let converter = Translate {
        translate,
        ran: AtomicBool::new(false),
        made: Mutex::new(None),
    };
    for _ in 0..2 {
        let path = match cache.get_or_convert(&converter, &input) {
            Ok(path) => path,
            Err(e) => {
                // Translated, but not kept (a full disk): it draws all the same.
                let Some(shader) = converter.made.lock().unwrap_or_else(|e| e.into_inner()).take() else {
                    return Err(format!("{e:#}"));
                };
                static ONCE: Once = Once::new();
                ONCE.call_once(|| tracing::warn!(error = format!("{e:#}"), "translated shaders can't be kept on disk"));
                MISSES.fetch_add(1, Ordering::Relaxed);
                NOT_KEPT.fetch_add(1, Ordering::Relaxed);
                return Ok((shader, None));
            }
        };
        if let Some(shader) = std::fs::read(&path).ok().and_then(|b| decode(&b)) {
            let (counter, what) = if converter.ran.load(Ordering::Relaxed) {
                (&MISSES, "translated and cached")
            } else {
                (&HITS, "from the cache")
            };
            counter.fetch_add(1, Ordering::Relaxed);
            tracing::debug!(path = %path.display(), "shader {what}");
            return Ok((shader, Some(path)));
        }
        tracing::debug!(path = %path.display(), "unreadable shader cache entry; translating again");
        let _ = std::fs::remove_file(&path);
    }
    // The entry is unreadable, and stays.
    MISSES.fetch_add(1, Ordering::Relaxed);
    let shader = (converter.translate)(container)?;
    NOT_KEPT.fetch_add(1, Ordering::Relaxed);
    Ok((shader, None))
}

/// Where a translation's code starts in its entry ([`encode`]): behind the mark,
/// the stage and its length.
pub(crate) const CODE_AT: u64 = 12;

const MAGIC: &[u8; 4] = b"VSH1";
/// [`MAGIC`] of an entry that ends with its TLAS bindings: a build that
/// knows no such bindings does not read one.
const MAGIC_RT: &[u8; 4] = b"VSH2";
const STAGES: [HwStage; 8] = [
    HwStage::Ls,
    HwStage::Hs,
    HwStage::Es,
    HwStage::Gs,
    HwStage::Vs,
    HwStage::Ps,
    HwStage::Ms,
    HwStage::Cs,
];

fn root_code(r: RootType) -> u32 {
    match r {
        RootType::Constants => 0,
        RootType::Descriptor => 1,
        RootType::Table => 2,
        RootType::ImmediateSampler => 3,
        RootType::ResourceHeap => 4,
        RootType::SamplerHeap => 5,
        RootType::Other(x) => 6 + x,
    }
}

fn root_type(code: u32) -> RootType {
    match code {
        0 => RootType::Constants,
        1 => RootType::Descriptor,
        2 => RootType::Table,
        3 => RootType::ImmediateSampler,
        4 => RootType::ResourceHeap,
        5 => RootType::SamplerHeap,
        x => RootType::Other(x - 6),
    }
}

/// Little-endian words and length-prefixed lists.
fn encode(s: &HostShader) -> Vec<u8> {
    let mut out = if s.tlas_srvs.is_empty() { MAGIC } else { MAGIC_RT }.to_vec();
    let word = |out: &mut Vec<u8>, v: u32| out.extend(v.to_le_bytes());
    let stage = STAGES.iter().position(|&x| x == s.stage).unwrap_or(0) as u32;
    word(&mut out, stage);
    word(&mut out, s.dxil.len() as u32);
    out.extend(&s.dxil);
    word(&mut out, s.user_data.len() as u32);
    for u in &s.user_data {
        for v in [u.index, u32::from(u.slot), root_code(u.root), u.dword] {
            word(&mut out, v);
        }
    }
    word(&mut out, s.samplers.len() as u32);
    for sampler in &s.samplers {
        for &v in sampler {
            word(&mut out, v);
        }
    }
    word(&mut out, s.static_samplers.len() as u32);
    for t in &s.static_samplers {
        let [u, v, w] = t.address;
        let words = [
            t.filter,
            u,
            v,
            w,
            t.mip_lod_bias.to_bits(),
            t.max_anisotropy,
            t.comparison,
            t.border,
            t.min_lod.to_bits(),
            t.max_lod.to_bits(),
        ];
        for v in words {
            word(&mut out, v);
        }
    }
    for slots in [&s.root_cbvs, &s.root_srvs, &s.root_uavs] {
        word(&mut out, slots.len() as u32);
        out.extend(slots);
    }
    word(&mut out, s.root_indexed_views.len() as u32);
    for view in &s.root_indexed_views {
        for value in [
            u32::from(view.table_slot),
            u32::from(view.constant_slot),
            view.constant_dword,
            view.byte_offset,
            u32::from(view.shift),
        ] {
            word(&mut out, value);
        }
    }
    if !s.tlas_srvs.is_empty() {
        word(&mut out, s.tlas_srvs.len() as u32);
    }
    for &(tlas_slot, table_slot, dword) in &s.tlas_srvs {
        word(&mut out, u32::from(tlas_slot));
        word(&mut out, u32::from(table_slot));
        word(&mut out, dword);
    }
    out
}

fn decode(bytes: &[u8]) -> Option<HostShader> {
    struct Reader<'a>(&'a [u8]);
    impl<'a> Reader<'a> {
        fn take(&mut self, n: usize) -> Option<&'a [u8]> {
            let (head, rest) = self.0.split_at_checked(n)?;
            self.0 = rest;
            Some(head)
        }
        fn word(&mut self) -> Option<u32> {
            Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
        }
        fn list(&mut self) -> Option<Vec<u8>> {
            let n = self.word()? as usize;
            Some(self.take(n)?.to_vec())
        }
    }
    let mut r = Reader(bytes);
    let rt = match r.take(4)? {
        m if m == MAGIC => false,
        m if m == MAGIC_RT => true,
        _ => return None,
    };
    let stage = *STAGES.get(r.word()? as usize)?;
    let dxil = r.list()?;
    let n = r.word()? as usize;
    let mut user_data = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        user_data.push(UserData {
            index: r.word()?,
            slot: u8::try_from(r.word()?).ok()?,
            root: root_type(r.word()?),
            dword: r.word()?,
        });
    }
    let n = r.word()? as usize;
    let mut samplers = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        samplers.push([r.word()?, r.word()?, r.word()?, r.word()?]);
    }
    let n = r.word()? as usize;
    let mut static_samplers = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        static_samplers.push(StaticSampler {
            filter: r.word()?,
            address: [r.word()?, r.word()?, r.word()?],
            mip_lod_bias: f32::from_bits(r.word()?),
            max_anisotropy: r.word()?,
            comparison: r.word()?,
            border: r.word()?,
            min_lod: f32::from_bits(r.word()?),
            max_lod: f32::from_bits(r.word()?),
        });
    }
    let root_cbvs = r.list()?;
    let root_srvs = r.list()?;
    let root_uavs = r.list()?;
    let n = r.word()? as usize;
    let mut root_indexed_views = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        root_indexed_views.push(RootIndexedView {
            table_slot: u8::try_from(r.word()?).ok()?,
            constant_slot: u8::try_from(r.word()?).ok()?,
            constant_dword: r.word()?,
            byte_offset: r.word()?,
            shift: u8::try_from(r.word()?).ok().filter(|&s| s < 32)?,
        });
    }
    let n = if rt { r.word()? as usize } else { 0 };
    if rt && n == 0 {
        return None;
    }
    let mut tlas_srvs = Vec::with_capacity(n.min(16));
    for _ in 0..n {
        tlas_srvs.push((
            u8::try_from(r.word()?).ok()?,
            u8::try_from(r.word()?).ok()?,
            r.word()?,
        ));
    }
    r.0.is_empty().then_some(HostShader {
        stage,
        dxil,
        user_data,
        samplers,
        static_samplers,
        root_cbvs,
        root_srvs,
        root_uavs,
        root_indexed_views,
        tlas_srvs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every switch the translator reads is in the key, or known not to change
    /// a translation.
    #[test]
    fn every_translator_switch_is_in_the_key() {
        // In the key by their meaning (`build`, `host_settings`).
        let by_meaning = [
            "VICTORY_BINDLESS_FEEDBACK",
            "VICTORY_EARLY_DEPTH",
            "VICTORY_GROUP_SYNC",
            "VICTORY_HW_RT",
            "VICTORY_NAN_SCRUB",
            "VICTORY_RDNA_FLOAT",
            "VICTORY_SHADER_LOOP_LIMIT",
            "VICTORY_SHADER_OPT",
        ];
        // They only report, or only the translator's tests read them.
        let no_part = [
            "VICTORY_ADAPTER",
            "VICTORY_CONSOLE_DXC",
            "VICTORY_D3D12_DEBUG",
            "VICTORY_DESC_WHY",
            "VICTORY_DIFF_ONLY",
            "VICTORY_DXIL",
            "VICTORY_EMIT_DUMP",
            "VICTORY_HW_RT_WHY",
            "VICTORY_KNOWN_SHADERS",
            "VICTORY_PC_DXC",
            "VICTORY_PROBE",
            "VICTORY_REF_PS",
            "VICTORY_REF_VS",
            "VICTORY_SHADER_CENSUS",
            "VICTORY_SHADER_FILTER",
            "VICTORY_WARP",
            "VICTORY_WAVE_WHY",
        ];
        fn read(dir: &std::path::Path, found: &mut std::collections::BTreeSet<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    read(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    found.extend(text.split('"').filter(|s| {
                        s.strip_prefix("VICTORY_").is_some_and(|rest| {
                            !rest.is_empty()
                                && rest.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                        })
                    }).map(str::to_owned));
                }
            }
        }
        let mut found = std::collections::BTreeSet::new();
        read(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../victory-shader/src"), &mut found);
        let known: std::collections::BTreeSet<String> = [KEYED, KEYED_WHILE_SET, &by_meaning, &no_part]
            .concat()
            .into_iter()
            .map(str::to_owned)
            .collect();
        assert_eq!(found, known, "left: read by the translator; right: in the key, or listed as no part of it");
    }

    fn shader() -> HostShader {
        HostShader {
            stage: HwStage::Ps,
            dxil: b"DXBC and the rest".to_vec(),
            user_data: vec![UserData {
                index: 8,
                slot: 1,
                root: RootType::Table,
                dword: 0,
            }],
            samplers: vec![[0x400, 0xc0_0000, 0x18f0_0000, 0]],
            static_samplers: vec![StaticSampler::from_words([
                0x400,
                0xc0_0000,
                0x18f0_0000,
                0,
            ])],
            root_cbvs: vec![2],
            root_srvs: vec![0, 3],
            root_uavs: vec![1],
            root_indexed_views: vec![RootIndexedView {
                table_slot: 1,
                constant_slot: 2,
                constant_dword: 3,
                byte_offset: 32,
                shift: 5,
            }],
            tlas_srvs: Vec::new(),
        }
    }

    /// [`super::cached`] without the entry's path.
    fn cached(
        cache: &Cache,
        build: &[u8; 32],
        container: &[u8],
        translate: impl Fn(&[u8]) -> Result<HostShader, String> + Send + Sync,
    ) -> Result<HostShader, String> {
        super::cached(cache, build, container, translate).map(|(shader, _)| shader)
    }

    /// The code is where its bytes are read back from, and the entry says so.
    #[test]
    fn the_code_is_read_back_from_its_entry() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(dir.path()).unwrap();
        let (made, path) = super::cached(&cache, &[7; 32], b"a console container", |_| Ok(shader())).unwrap();
        let entry = std::fs::read(path.expect("kept")).unwrap();
        assert_eq!(entry[CODE_AT as usize..][..made.dxil.len()], made.dxil);
    }

    #[test]
    fn translations_come_back_from_the_cache() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(dir.path()).unwrap();
        let build = [7u8; 32];
        let container = b"a console container".as_slice();
        let runs = AtomicU64::new(0);
        let translate = |_: &[u8]| {
            runs.fetch_add(1, Ordering::Relaxed);
            Ok(shader())
        };
        assert_eq!(cached(&cache, &build, container, translate), Ok(shader()));
        assert_eq!(cached(&cache, &build, container, translate), Ok(shader()));
        assert_eq!(runs.load(Ordering::Relaxed), 1, "the second came from disk");

        // Another build translates again.
        assert_eq!(cached(&cache, &[8; 32], container, translate), Ok(shader()));
        assert_eq!(runs.load(Ordering::Relaxed), 2);

        // A damaged entry is a miss, translated and stored again.
        for e in walk(dir.path()) {
            std::fs::write(e, b"VSH1 broken").unwrap();
        }
        assert_eq!(cached(&cache, &build, container, translate), Ok(shader()));
        assert_eq!(runs.load(Ordering::Relaxed), 3);
        assert_eq!(cached(&cache, &build, container, translate), Ok(shader()));
        assert_eq!(runs.load(Ordering::Relaxed), 3);

        // One that can't be taken away either is translated each time, and
        // counted as not kept.
        for e in walk(dir.path()) {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::write(&e, b"VSH1 broken").unwrap();
            let _held = std::fs::OpenOptions::new().read(true).share_mode(1).open(&e).unwrap();
            let before = not_kept();
            assert_eq!(cached(&cache, &build, container, translate), Ok(shader()));
            assert_eq!(cached(&cache, &[8; 32], container, translate), Ok(shader()));
            assert!(not_kept() > before);
        }

        // Failures are not stored.
        let fail = |_: &[u8]| Err::<HostShader, _>("unsupported".to_owned());
        assert!(cached(&cache, &build, b"other", fail).is_err());

        // A translation that can't be written is given all the same (here:
        // files stand where the folders would be made).
        for first in 0..=255u8 {
            let folder = dir.path().join(format!("{first:02x}"));
            if !folder.exists() {
                std::fs::write(folder, b"").unwrap();
            }
        }
        let before = not_kept();
        for one in 0..8u8 {
            assert_eq!(cached(&cache, &build, &[one], translate), Ok(shader()));
        }
        assert!(not_kept() >= before + 8);
    }

    fn walk(dir: &std::path::Path) -> Vec<PathBuf> {
        let mut files = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.path().is_dir() {
                files.extend(walk(&e.path()));
            } else {
                files.push(e.path());
            }
        }
        files
    }

    #[test]
    fn entries_round_trip_and_reject_damage() {
        let bytes = encode(&shader());
        assert_eq!(decode(&bytes), Some(shader()));
        assert_eq!(decode(&bytes[..bytes.len() - 1]), None);
        assert_eq!(decode(&[bytes.as_slice(), &[0]].concat()), None);
        assert_eq!(decode(b"VSH0"), None);
        // With TLAS bindings: the other mark, the bindings at the end.
        let rt = HostShader {
            tlas_srvs: vec![(240, 1, 16), (241, 2, 0)],
            ..shader()
        };
        let bytes = encode(&rt);
        assert_eq!(&bytes[..4], MAGIC_RT);
        assert_eq!(decode(&bytes), Some(rt));
        assert_eq!(decode(&bytes[..bytes.len() - 4]), None);
        // An entry without them is as before this field.
        assert_eq!(&encode(&shader())[..4], MAGIC);
    }
}
