//! Views of a texture in a format of another family with the same bits per
//! texel. On the console such a view reads and writes the memory's bits as
//! they are. In D3D12 it is valid only for a texture made with that format
//! in its castable list (`RelaxedFormatCastingSupported`). The layer refuses
//! such shader and unordered access views (`descriptor::host::fits`) and
//! passes render target views through as the title gives them, which D3D12
//! does not define.
//!
//! [`note`] logs each such view once, always. It is asked only when views
//! are made (past the targets' cache, and when a descriptor's host view is
//! made), never per draw.
//!
//! The false colour of the binocular and phone-camera views (each byte of a
//! 10:10:10:2 word in one 10-bit channel, frame captures 2026-12) looked
//! like such a view. It is not: in that session not one view of another
//! family was logged, and 32-bit colour targets made castable to the other
//! 32-bit colour formats (tried 2026-12-04, set aside) changed nothing.

use std::sync::Mutex;

/// Whether a view in `view` of a host texture in `own` names another
/// family (either 0: no format, no cast).
pub(crate) fn crosses(own: u32, view: u32) -> bool {
    use crate::resource::family;
    own != 0 && view != 0 && view != own && family(view) != family(own)
}

/// The DXGI name of `format`, for logs ("?" past the colour, depth and
/// block-compressed ones).
pub(crate) fn name(format: u32) -> &'static str {
    const NAMES: [&str; 100] = [
        "UNKNOWN",
        "R32G32B32A32_TYPELESS",
        "R32G32B32A32_FLOAT",
        "R32G32B32A32_UINT",
        "R32G32B32A32_SINT",
        "R32G32B32_TYPELESS",
        "R32G32B32_FLOAT",
        "R32G32B32_UINT",
        "R32G32B32_SINT",
        "R16G16B16A16_TYPELESS",
        "R16G16B16A16_FLOAT",
        "R16G16B16A16_UNORM",
        "R16G16B16A16_UINT",
        "R16G16B16A16_SNORM",
        "R16G16B16A16_SINT",
        "R32G32_TYPELESS",
        "R32G32_FLOAT",
        "R32G32_UINT",
        "R32G32_SINT",
        "R32G8X24_TYPELESS",
        "D32_FLOAT_S8X24_UINT",
        "R32_FLOAT_X8X24_TYPELESS",
        "X32_TYPELESS_G8X24_UINT",
        "R10G10B10A2_TYPELESS",
        "R10G10B10A2_UNORM",
        "R10G10B10A2_UINT",
        "R11G11B10_FLOAT",
        "R8G8B8A8_TYPELESS",
        "R8G8B8A8_UNORM",
        "R8G8B8A8_UNORM_SRGB",
        "R8G8B8A8_UINT",
        "R8G8B8A8_SNORM",
        "R8G8B8A8_SINT",
        "R16G16_TYPELESS",
        "R16G16_FLOAT",
        "R16G16_UNORM",
        "R16G16_UINT",
        "R16G16_SNORM",
        "R16G16_SINT",
        "R32_TYPELESS",
        "D32_FLOAT",
        "R32_FLOAT",
        "R32_UINT",
        "R32_SINT",
        "R24G8_TYPELESS",
        "D24_UNORM_S8_UINT",
        "R24_UNORM_X8_TYPELESS",
        "X24_TYPELESS_G8_UINT",
        "R8G8_TYPELESS",
        "R8G8_UNORM",
        "R8G8_UINT",
        "R8G8_SNORM",
        "R8G8_SINT",
        "R16_TYPELESS",
        "R16_FLOAT",
        "D16_UNORM",
        "R16_UNORM",
        "R16_UINT",
        "R16_SNORM",
        "R16_SINT",
        "R8_TYPELESS",
        "R8_UNORM",
        "R8_UINT",
        "R8_SNORM",
        "R8_SINT",
        "A8_UNORM",
        "R1_UNORM",
        "R9G9B9E5_SHAREDEXP",
        "R8G8_B8G8_UNORM",
        "G8R8_G8B8_UNORM",
        "BC1_TYPELESS",
        "BC1_UNORM",
        "BC1_UNORM_SRGB",
        "BC2_TYPELESS",
        "BC2_UNORM",
        "BC2_UNORM_SRGB",
        "BC3_TYPELESS",
        "BC3_UNORM",
        "BC3_UNORM_SRGB",
        "BC4_TYPELESS",
        "BC4_UNORM",
        "BC4_SNORM",
        "BC5_TYPELESS",
        "BC5_UNORM",
        "BC5_SNORM",
        "B5G6R5_UNORM",
        "B5G5R5A1_UNORM",
        "B8G8R8A8_UNORM",
        "B8G8R8X8_UNORM",
        "R10G10B10_XR_BIAS_A2_UNORM",
        "B8G8R8A8_TYPELESS",
        "B8G8R8A8_UNORM_SRGB",
        "B8G8R8X8_TYPELESS",
        "B8G8R8X8_UNORM_SRGB",
        "BC6H_TYPELESS",
        "BC6H_UF16",
        "BC6H_SF16",
        "BC7_TYPELESS",
        "BC7_UNORM",
        "BC7_UNORM_SRGB",
    ];
    match format {
        115 => "B4G4R4A4_UNORM",
        f => NAMES.get(f as usize).copied().unwrap_or("?"),
    }
}

/// Bits a texel of `format` (0 if not known or block-compressed).
fn bits(format: u32) -> u64 {
    crate::resource::element(format).filter(|&(_, block)| block == 1).map_or(0, |(bytes, _)| bytes * 8)
}

/// Views in another family than their host texture's, logged once each
/// (kind, texture format, view format, pipeline).
static SEEN: Mutex<Vec<(&'static str, u32, u32, usize)>> = Mutex::new(Vec::new());

/// Notes a `kind` of view ("render target", "depth", "shader resource",
/// "unordered access") of a host texture in format `own` in title format
/// `view`, of title texture `title`, set with title pipeline
/// `pipeline` bound (0: not known): logged once if the formats are of
/// different families ([`crosses`]). Such a view is not valid in D3D12
/// unless the texture was made castable to it.
pub(crate) fn note(kind: &'static str, own: u32, view: u32, title: crate::object::This, pipeline: usize) {
    // A stand-in target in the title's format is its own view.
    if !crosses(own, view) || crate::resource::target_format(view) == own {
        return;
    }
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.len() >= 256 || seen.contains(&(kind, own, view, pipeline)) {
        return;
    }
    seen.push((kind, own, view, pipeline));
    drop(seen);
    let (title_format, width, height, title_flags) = crate::resource::title_shape(title).unwrap_or_default();
    let shaders = crate::pipeline::shader_names(pipeline as crate::object::This);
    tracing::warn!(
        kind,
        view = name(view),
        view_format = view,
        view_bits = bits(view),
        texture = name(own),
        texture_format = own,
        texture_bits = bits(own),
        title_texture = ?title,
        title_format,
        width,
        height,
        title_flags = format_args!("{title_flags:#x}"),
        pipeline = format_args!("{pipeline:#x}"),
        shaders,
        "a view in another family of formats than its host texture (logged once per formats and pipeline)"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The false colour of the binocular view looked like R8G8B8A8 over
    /// R10G10B10A2: another family, the same 32 bits.
    #[test]
    fn rgba8_over_rgb10a2_crosses() {
        assert!(crosses(24, 28));
        assert_eq!(bits(24), 32);
        assert_eq!(bits(28), 32);
        assert_eq!(name(24), "R10G10B10A2_UNORM");
        assert_eq!(name(28), "R8G8B8A8_UNORM");
        assert_eq!(name(115), "B4G4R4A4_UNORM");
        assert_eq!(name(200), "?");
    }

    /// Views within a family, and no format, are not crossings.
    #[test]
    fn same_family_does_not_cross() {
        assert!(!crosses(28, 29));
        assert!(!crosses(27, 28));
        assert!(!crosses(87, 91));
        assert!(!crosses(39, 40));
        assert!(!crosses(24, 0));
        assert!(!crosses(0, 24));
        assert!(!crosses(24, 24));
        assert!(crosses(41, 24));
        assert!(crosses(87, 28));
    }
}
