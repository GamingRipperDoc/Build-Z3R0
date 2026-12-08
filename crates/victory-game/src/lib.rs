//! Everything specific to the title: its container formats, build
//! identities, and the hooks we place in its code (located by per-build
//! offsets or byte-pattern signatures). What may and may not be stored here
//! is defined in docs/asset-policy.md.

pub mod sgd5;

/// A specific build of the title executable we know how to run.
#[derive(Debug, Clone, Copy)]
pub struct KnownBuild {
    /// Our own label, e.g. "1.0.0 retail".
    pub label: &'static str,
    /// BLAKE3 of the original executable, hex.
    pub blake3: &'static str,
}

/// Builds we support. Empty until the executable is available.
pub const KNOWN_BUILDS: &[KnownBuild] = &[];

/// Looks up a build by the BLAKE3 hash of its executable.
pub fn identify(blake3_hex: &str) -> Option<&'static KnownBuild> {
    KNOWN_BUILDS
        .iter()
        .find(|b| b.blake3.eq_ignore_ascii_case(blake3_hex))
}

/// A place in the title's code: its offset in the image, how many bytes a hook there displaces,
/// and the BLAKE3 (hex) of those bytes, checked before anything is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodeSite {
    pub rva: usize,
    pub len: usize,
    pub hash: &'static str,
}

/// The title's ray-tracing structure memory, for hooks of ours: the function that takes a block
/// of it and the function that gives memory back (a range of its arena, a block, or other
/// memory). Offsets as larp's hook table gives them for the same build (credited in
/// PROVENANCE.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StructureMemorySites {
    pub block: CodeSite,
    pub free: CodeSite,
}

/// The structure memory's sites for the build whose executable hashes to `blake3_hex`.
pub fn structure_memory(blake3_hex: &str) -> Option<StructureMemorySites> {
    const B99F876B: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
    blake3_hex.eq_ignore_ascii_case(B99F876B).then_some(StructureMemorySites {
        block: CodeSite { rva: 0x56A_BF90, len: 6, hash: "9921fbbc90e360318308b3ec1fc8a2aaf00a7433412e21d694ac86640181077d" },
        free: CodeSite { rva: 0xBF_AFB0, len: 5, hash: "688a4227070969424c75f0a25532a498f39eb0365a47f67325c97781706004ad" },
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn structure_memory_is_known_for_one_build_only() {
        let s = super::structure_memory("B99F876B74D4A77F03AF5F878223B27BD647B5C35A79D5DECD9F716504239E93").unwrap();
        assert_eq!((s.block.rva, s.block.len, s.free.rva, s.free.len), (0x56A_BF90, 6, 0xBF_AFB0, 5));
        assert!(super::structure_memory(&"0".repeat(64)).is_none());
    }
}
