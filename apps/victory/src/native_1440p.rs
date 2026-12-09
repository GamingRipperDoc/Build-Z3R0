//! A 2560x1440 SDR display for the supported Series X retail image (the title
//! 1.0.2.1): the title presents at 3840x2160 on Series X, its scene drawn at
//! 2560x1440 and scaled up by its own temporal pass. With 1440p asked for
//! (`VICTORY_NATIVE_1440P=1`, or `VICTORY_RENDER_1080P=1` for a 1920x1080
//! scene scaled to 1440p), the image's SDR display mode, the scanout
//! reservation, the temporal scene scale and the Settings viewport load are
//! patched before it is mapped: the title then makes a 1440p output, and no
//! 4K pass runs.
//!
//! Ported from DexNom's fork (DexNom/VIctory, `apps/victory/src/native_1440p.rs`,
//! GPL-3.0-or-later), its native 1440p part only. Every field is checked
//! against the stock bytes first: another build is refused, not patched.

use anyhow::{Context, Result, ensure};
use victory_formats::texture::{Dimension, Swizzle, Texture, TextureDesc};
use victory_hle::streamline::Mode;
use victory_loader::PreparedImage;

pub(super) const RETAIL_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
pub(super) const WIDTH: u32 = 2560;
pub(super) const HEIGHT: u32 = 1440;
const SDR_MODE: u32 = 0x0615_c100;
const STOCK_SDR_MODE: [u8; 16] = [0, 15, 0, 0, 112, 8, 0, 0, 60, 0, 0, 0, 1, 0, 0, 0];
const SCANOUT_RESERVATION: u32 = 0x0247_ad4a;
const TEMPORAL_SCALE: u32 = 0x028f_1e7e;
const UI_VIEWPORT_LOAD: u32 = 0x0580_48d4;
/// The map cursor keeps its place (+0x140, two floats) as its relative
/// place times the display size: display pixels, (1280, 720) at the centre
/// at 1440p. The interface reads that field by address as 3840x2160 canvas
/// units, so once the stick moved the cursor off every map item, its ring
/// was drawn at a third of the screen. The setter (0x0232_46d0) scales its
/// result by canvas / display (1.5) just before its two change-tracked
/// stores, and the cursor code's reads of the place divide by 1.5 again:
/// they get the stock place, or its float neighbour where two neighbouring
/// places share one canvas value. The exception is a place within 2^-16 px
/// of the screen's top or left edge: there the tracked store's absolute
/// threshold (1e-12) can keep a value stock replaces, or the other way
/// round, and the reads are off by less than 2^-16 px. The size helper and
/// the snap's own calculations stay stock (a canvas size there moved where
/// the game picks). Our routines go in three runs of `int3` padding no unwind entry
/// covers; each is a leaf and leaves the stack alone. Each site's 16 stock
/// bytes are checked as their blake3 hash (the title's code is not kept
/// here), and each padding run as all `int3`, before anything is written.
const CURSOR_PADDING_A: u32 = 0x055f_f284;
/// Four floats 1.5, then the setter's hand-off of the place to the
/// interface: `vmovsd xmm0, [rsi]; vdivps xmm0, xmm0, [rip - 0x1c]` (the
/// 1.5s); `lea rdx, [rsp + 0x48]; ret` (its caller's `lea rdx,
/// [rsp + 0x40]`, one return address down).
const CURSOR_CODE_A: [u8; 0x22] = [
    0x00, 0x00, 0xc0, 0x3f, 0x00, 0x00, 0xc0, 0x3f, 0x00, 0x00, 0xc0, 0x3f, 0x00, 0x00, 0xc0, 0x3f, // 1.5 x4
    0xc5, 0xfb, 0x10, 0x06, 0xc5, 0xf8, 0x5e, 0x05, 0xe4, 0xff, 0xff, 0xff, 0x48, 0x8d, 0x54, 0x24, 0x48, 0xc3,
];
const CURSOR_HANDOFF: u32 = CURSOR_PADDING_A + 0x10;
/// Three reads of the place, each the load it replaces, then `vdivps reg,
/// reg, [rip + rel32]` (the 1.5s) and `ret`: `vmovsd xmm0, [rsi + 0x140]`,
/// `vmovsd xmm0, [rdi + 0x140]`, `vmovsd xmm6, [rcx + 0x140]`.
const CURSOR_PADDING_B: u32 = 0x055f_fd08;
const CURSOR_CODE_B: [u8; 0x33] = [
    0xc5, 0xfb, 0x10, 0x86, 0x40, 0x01, 0x00, 0x00, 0xc5, 0xf8, 0x5e, 0x05, 0x6c, 0xf5, 0xff, 0xff, 0xc3, // rsi
    0xc5, 0xfb, 0x10, 0x87, 0x40, 0x01, 0x00, 0x00, 0xc5, 0xf8, 0x5e, 0x05, 0x5b, 0xf5, 0xff, 0xff, 0xc3, // rdi
    0xc5, 0xfb, 0x10, 0xb1, 0x40, 0x01, 0x00, 0x00, 0xc5, 0xc8, 0x5e, 0x35, 0x4a, 0xf5, 0xff, 0xff, 0xc3, // rcx, xmm6
];
const CURSOR_READ_RSI: u32 = CURSOR_PADDING_B;
const CURSOR_READ_RDI: u32 = CURSOR_PADDING_B + 0x11;
const CURSOR_READ_RCX: u32 = CURSOR_PADDING_B + 0x22;
/// The setter's scale of the place it just made in its local at rbx:
/// `vmovsd xmm1, [rbx]; vmulps xmm1, xmm1, [rip + rel32]` (the 1.5s);
/// `vmovsd [rbx], xmm1`; then the two instructions it replaces, `vmovss
/// xmm1, [rbx]; lea rsi, [rdi + 0x140]`, and `ret`.
const CURSOR_PADDING_C: u32 = 0x055e_824d;
const CURSOR_CODE_C: [u8; 0x1c] = [
    0xc5, 0xfb, 0x10, 0x0b, 0xc5, 0xf0, 0x59, 0x0d, 0x2b, 0x70, 0x01, 0x00, 0xc5, 0xfb, 0x11, 0x0b, //
    0xc5, 0xfa, 0x10, 0x0b, 0x48, 0x8d, 0xb7, 0x40, 0x01, 0x00, 0x00, 0xc3,
];
const CURSOR_SCALE: u32 = CURSOR_PADDING_C;
/// The sites: where, how many stock bytes the `call` (and a nop) replaces,
/// the routine it calls, and the blake3 hash of the 16 stock bytes there.
const CURSOR_SITES: [(u32, usize, u32, &str); 7] = [
    // The per-frame pick.
    (0x0232_2fec, 8, CURSOR_READ_RSI, "5e0dca9675a04bc178e885a8818c952bb123dfd258db64bae179f07c79a51612"),
    // The getter (its copy at +0x168, the item lookup).
    (0x0232_40fa, 8, CURSOR_READ_RDI, "18f667effe0de289e67e201cbd17ef8d8373b949504d685e49c44b0b072923d2"),
    // The destination.
    (0x0232_4f1d, 8, CURSOR_READ_RDI, "3a669acaa7ed78cdf33a935f7db673f37b59b829716c295c2645f4a2a6a107ea"),
    // The hover.
    (0x0232_415d, 8, CURSOR_READ_RCX, "da934d3a688f3423430f53bb4a9200bd3054812126576c0808cf65d0548d7251"),
    // The setter's hand-off, with its `lea`.
    (0x0232_474a, 9, CURSOR_HANDOFF, "b642c4e37b7eea5b66e2ac5e250af92c7c3ec942f0fe14f5206694911152c287"),
    // The zoom anchor (its size call stays stock).
    (0x0232_4356, 8, CURSOR_READ_RDI, "7feffd6fc97ec55e454f9e46bb9a72d3ce7b01bf12f0afc7f89be46a5cede271"),
    // The setter, before its two tracked stores.
    (0x0232_4701, 11, CURSOR_SCALE, "85448d4a959fd227dd6eaa2dd378befb66edf2997f753eca1fc444ddd269e9cb"),
];

/// Patches `image` for a 2560x1440 output; the scene is drawn at 2560x1440,
/// or at 1920x1080 with `render_1080p`. Returns the scene's size.
pub(super) fn prepare(image: &mut PreparedImage, render_1080p: bool) -> Result<(u32, u32)> {
    ensure!(
        image.original_hash.to_hex().as_str() == RETAIL_BUILD,
        "1440p output is only known for the retail build {RETAIL_BUILD}"
    );
    // The map cursor (see `CURSOR_SITES`): every site and padding run is
    // checked before anything in the image is written.
    for (site, _, _, stock) in CURSOR_SITES {
        let code = blake3::hash(field::<16>(image, site)?);
        ensure!(code.to_hex().as_str() == stock, "unexpected map cursor code at {site:#x}");
    }
    ensure!(*field::<0x22>(image, CURSOR_PADDING_A)? == [0xcc; 0x22], "unexpected map cursor padding A");
    ensure!(*field::<0x33>(image, CURSOR_PADDING_B)? == [0xcc; 0x33], "unexpected map cursor padding B");
    ensure!(*field::<0x1c>(image, CURSOR_PADDING_C)? == [0xcc; 0x1c], "unexpected map cursor padding C");

    let mode = field::<16>(image, SDR_MODE)?;
    ensure!(*mode == STOCK_SDR_MODE, "unexpected Series X SDR mode");
    mode[..4].copy_from_slice(&WIDTH.to_le_bytes());
    mode[4..8].copy_from_slice(&HEIGHT.to_le_bytes());

    // Two 64 KiB-aligned, tiled RGBA8 scanout buffers. The reservation is
    // rounded to 2 MiB, matching the title's allocation check.
    let texture = Texture::new(&TextureDesc {
        dimension: Dimension::Tex2d,
        width: WIDTH,
        height: HEIGHT,
        depth_or_array: 1,
        mips: 1,
        format: 28,
        samples: 1,
        swizzle: Swizzle::SW_64KB_D_X,
    })
    .map_err(|error| anyhow::anyhow!("1440p scanout layout: {error:?}"))?;
    let pool_size =
        u32::try_from((texture.size.next_multiple_of(64 * 1024) * 2).next_multiple_of(2 << 20))?;
    let reservation = field::<5>(image, SCANOUT_RESERVATION)?;
    ensure!(*reservation == [0xb9, 0, 0, 0, 4], "unexpected Series X scanout reservation");
    reservation[1..].copy_from_slice(&pool_size.to_le_bytes());

    let scale = field::<4>(image, TEMPORAL_SCALE)?;
    ensure!(*scale == (2.0f32 / 3.0).to_le_bytes(), "unexpected Series X temporal scene scale");
    let (render_width, render_height) = if render_1080p { (1920, 1080) } else { (WIDTH, HEIGHT) };
    *scale = (render_width as f32 / WIDTH as f32).to_le_bytes();

    // Settings lays out its preview panels with a viewport setter of its
    // own that loads the legacy UI size (3840x2160) even when a 1440p UI
    // surface was made: it reads the selected SDR mode instead.
    let viewport = field::<8>(image, UI_VIEWPORT_LOAD)?;
    ensure!(
        *viewport == [0xc5, 0xfb, 0x10, 0x0d, 0x10, 0xf0, 0x13, 0x05],
        "unexpected Settings viewport size load"
    );
    let displacement = (SDR_MODE as i32) - (UI_VIEWPORT_LOAD as i32 + 8);
    viewport[4..].copy_from_slice(&displacement.to_le_bytes());

    // The map cursor's routines and calls (checked at the start).
    *field::<0x22>(image, CURSOR_PADDING_A)? = CURSOR_CODE_A;
    *field::<0x33>(image, CURSOR_PADDING_B)? = CURSOR_CODE_B;
    *field::<0x1c>(image, CURSOR_PADDING_C)? = CURSOR_CODE_C;
    for (site, len, routine, _) in CURSOR_SITES {
        field::<16>(image, site)?[..len].copy_from_slice(&cursor_call(site, len, routine)[..len]);
    }
    Ok((render_width, render_height))
}

/// `call routine` at `site`, then a nop to fill `len` (8, 9 or 11) bytes.
fn cursor_call(site: u32, len: usize, routine: u32) -> [u8; 11] {
    let nop: &[u8] = match len {
        8 => &[0x0f, 0x1f, 0x00],
        9 => &[0x0f, 0x1f, 0x40, 0x00],
        11 => &[0x66, 0x0f, 0x1f, 0x44, 0x00, 0x00],
        _ => unreachable!("no nop for a {len}-byte cursor site"),
    };
    let mut code = [0; 11];
    code[0] = 0xe8;
    code[1..5].copy_from_slice(&(routine as i32 - (site as i32 + 5)).to_le_bytes());
    code[5..len].copy_from_slice(nop);
    code
}

/// The title's renderer selection: `mov eax, 6; cmovne eax, ecx` (the
/// title's own temporal pass, or on Series S with the upscaler there the
/// FidelityFX path, 7).
const RENDERER_SELECTION: u32 = 0x007e_9421;
const STOCK_RENDERER_SELECTION: [u8; 8] = [0xb8, 6, 0, 0, 0, 0x0f, 0x45, 0xc1];
/// The FidelityFX path's render size: the console check's result (Series S)
/// is noted as the FidelityFX quality mode and picks the scaled branch
/// (`movzx eax, al; mov [r14+0x90], eax; test al, al; jne`), whose scale
/// multiplies the output size.
const UPSCALER_SIZING: u32 = 0x028e_f69a;
const STOCK_UPSCALER_SIZING: [u8; 14] = [0x0f, 0xb6, 0xc0, 0x41, 0x89, 0x86, 0x90, 0, 0, 0, 0x84, 0xc0, 0x75, 0x0a];
/// The native branch's load of 1.0, and the scaled branch's of the scale.
const NATIVE_LOAD: u32 = 0x028e_f6a8;
const STOCK_NATIVE_LOAD: [u8; 10] = [0xc5, 0xfa, 0x10, 0x05, 0x28, 0x78, 0x6d, 0x03, 0xeb, 0x08];
const SCALED_LOAD: u32 = 0x028e_f6b2;
const STOCK_SCALED_LOAD: [u8; 8] = [0xc5, 0xfa, 0x10, 0x05, 0xa2, 0xe2, 0x86, 0x03];
/// The scale the scaled branch loads (shared with other code: not written).
const UPSCALER_SCALE: u32 = 0x0615_d95c;

/// Makes the title render through its FidelityFX upscaler path (renderer 7,
/// as Series S does) with the scene at `mode`'s scale of the output, so that
/// DLSS can take its upscale dispatches over (`victory_hle::modules::fidelityfx`).
/// On Series X the stock title uses its own temporal pass instead and never
/// loads its upscaler. The FidelityFX quality mode the title notes is
/// `mode`'s; the temporal scene scale (the title's own pass, and
/// `prepare`'s 1440p patch) is set to the same scale, as the stock Series X
/// image pairs them (2/3 each). Every patched instruction is checked against
/// the stock bytes first; nothing is written if one differs.
///
/// From DexNom's fork (DexNom/VIctory, `apps/victory/src/native_1440p.rs`,
/// `prepare_fsr_4k`, GPL-3.0-or-later), there for a 4K output; kept here
/// with the 1440p one.
pub(super) fn prepare_upscaler(image: &mut PreparedImage, mode: Mode) -> Result<()> {
    ensure!(
        image.original_hash.to_hex().as_str() == RETAIL_BUILD,
        "the upscaler path is only known for the retail build {RETAIL_BUILD}"
    );
    ensure!(*field::<8>(image, RENDERER_SELECTION)? == STOCK_RENDERER_SELECTION, "unexpected renderer selection");
    ensure!(*field::<14>(image, UPSCALER_SIZING)? == STOCK_UPSCALER_SIZING, "unexpected upscaler render size selection");
    ensure!(*field::<10>(image, NATIVE_LOAD)? == STOCK_NATIVE_LOAD, "unexpected upscaler native scale load");
    ensure!(*field::<8>(image, SCALED_LOAD)? == STOCK_SCALED_LOAD, "unexpected upscaler scaled load");
    ensure!(*field::<4>(image, UPSCALER_SCALE)? == (2.0f32 / 3.0).to_le_bytes(), "unexpected upscaler scale");
    let temporal = f32::from_le_bytes(*field::<4>(image, TEMPORAL_SCALE)?);
    ensure!(
        temporal == 2.0 / 3.0 || temporal == 1.0,
        "unexpected temporal scene scale {temporal} (stock 2/3, or 1 with the 1440p output)"
    );
    // Renderer 7 every time it is asked (the console check has run).
    *field::<8>(image, RENDERER_SELECTION)? = [0xb8, 7, 0, 0, 0, 0x90, 0x90, 0x90];
    // `mov eax, mode; mov [r14+0x90], eax; jmp scaled`.
    *field::<14>(image, UPSCALER_SIZING)? = [0xb8, mode.ffx_mode(), 0, 0, 0, 0x41, 0x89, 0x86, 0x90, 0, 0, 0, 0xeb, 0x0a];
    if mode != Mode::Quality {
        // The jump leaves the native branch unreached: its load's operand
        // becomes a literal of ours, which the scaled branch loads.
        let literal = NATIVE_LOAD + 4;
        *field::<4>(image, literal)? = mode.scale().to_le_bytes();
        let displacement = literal as i32 - (SCALED_LOAD as i32 + 8);
        *field::<4>(image, SCALED_LOAD + 4)? = displacement.to_le_bytes();
    }
    *field::<4>(image, TEMPORAL_SCALE)? = mode.scale().to_le_bytes();
    Ok(())
}

fn field<const N: usize>(image: &mut PreparedImage, rva: u32) -> Result<&mut [u8; N]> {
    let offset = image.info.rva_to_file_offset(rva).context("display profile field missing")? as usize;
    image
        .bytes
        .get_mut(offset..offset + N)
        .context("incomplete display profile field")?
        .try_into()
        .context("invalid display profile field length")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With the retail executable named by `VICTORY_DISPLAY_PROFILE_TEST_IMAGE`
    /// (not part of the repository): the four fields hold what a 1440p
    /// output needs, for both scene sizes; without it, nothing is checked.
    #[test]
    fn patches_the_retail_image_for_1440p() {
        let Some(path) = std::env::var_os("VICTORY_DISPLAY_PROFILE_TEST_IMAGE") else {
            return;
        };
        let bytes = std::fs::read(path).unwrap();
        for (render_1080p, scene) in [(false, (2560, 1440)), (true, (1920, 1080))] {
            let mut image = victory_loader::prepare(&bytes).unwrap();
            assert_eq!(prepare(&mut image, render_1080p).unwrap(), scene);
            let mode = *field::<16>(&mut image, SDR_MODE).unwrap();
            assert_eq!(mode[..4], WIDTH.to_le_bytes());
            assert_eq!(mode[4..8], HEIGHT.to_le_bytes());
            let scale = f32::from_le_bytes(*field::<4>(&mut image, TEMPORAL_SCALE).unwrap());
            assert_eq!((WIDTH as f32 * scale) as u32, scene.0);
            let load = *field::<8>(&mut image, UI_VIEWPORT_LOAD).unwrap();
            let disp = i32::from_le_bytes(load[4..].try_into().unwrap());
            assert_eq!(UI_VIEWPORT_LOAD.wrapping_add(8).wrapping_add_signed(disp), SDR_MODE);
            assert_eq!(*field::<0x22>(&mut image, CURSOR_PADDING_A).unwrap(), CURSOR_CODE_A);
            assert_eq!(*field::<0x33>(&mut image, CURSOR_PADDING_B).unwrap(), CURSOR_CODE_B);
            assert_eq!(*field::<0x1c>(&mut image, CURSOR_PADDING_C).unwrap(), CURSOR_CODE_C);
            for (site, len, routine, _) in CURSOR_SITES {
                let code = *field::<16>(&mut image, site).unwrap();
                assert_eq!(code[..len], cursor_call(site, len, routine)[..len]);
            }
            // The cursor's size helper and 0x2324770 (relative x size) stay stock.
            let helper = blake3::hash(field::<0x4e>(&mut image, 0x022d_a840).unwrap());
            assert_eq!(helper.to_hex().as_str(), "9f0e4a9775fe78eee51a03d5b2c3e79b3a930c934fbd5c9ca941229bab5891ad");
            let relative_times_size = blake3::hash(field::<0x40>(&mut image, 0x0232_4770).unwrap());
            assert_eq!(
                relative_times_size.to_hex().as_str(),
                "ba2dea3b4574c886e4592193ba285f9a810c2d4298dbb7268de371bb8c0a8e04"
            );
            // Patched once, the image is no longer the stock one: refused.
            assert!(prepare(&mut image, render_1080p).is_err());
        }
    }

    /// With the retail executable (as above): each cursor guard refuses an
    /// image with one byte changed inside its own checked range (each
    /// site's last checked byte, outside what it replaces; each padding
    /// run's last byte), with its own error, before anything is written.
    #[test]
    fn refuses_a_changed_cursor_site() {
        let Some(path) = std::env::var_os("VICTORY_DISPLAY_PROFILE_TEST_IMAGE") else {
            return;
        };
        let bytes = std::fs::read(path).unwrap();
        let sites = CURSOR_SITES.map(|(site, ..)| (site + 15, format!("unexpected map cursor code at {site:#x}")));
        let padding = [
            (CURSOR_PADDING_A + 0x21, "unexpected map cursor padding A".to_owned()),
            (CURSOR_PADDING_B + 0x32, "unexpected map cursor padding B".to_owned()),
            (CURSOR_PADDING_C + 0x1b, "unexpected map cursor padding C".to_owned()),
        ];
        for (rva, error) in sites.into_iter().chain(padding) {
            let mut image = victory_loader::prepare(&bytes).unwrap();
            field::<1>(&mut image, rva).unwrap()[0] ^= 0xff;
            let before = image.bytes.clone();
            assert_eq!(prepare(&mut image, false).unwrap_err().to_string(), error);
            assert!(image.bytes == before, "{error}: the image was written before the refusal");
        }
    }

    /// Without the retail executable: the cursor routines are the
    /// instructions their comments name, every rip-relative operand lands
    /// on the four 1.5s at the start of padding A, and every site's call
    /// lands on its routine with a nop filling the replaced length.
    #[test]
    fn cursor_routines_decode() {
        // The rip-relative target of the rel32 at `at` in a routine placed at `base`.
        let target = |code: &[u8], base: u32, at: usize| {
            (base + at as u32 + 4).wrapping_add_signed(i32::from_le_bytes(code[at..at + 4].try_into().unwrap()))
        };
        let a = CURSOR_CODE_A;
        for lane in a[..16].chunks_exact(4) {
            let k = f32::from_le_bytes(lane.try_into().unwrap());
            assert_eq!(k, 1.5);
            assert_eq!(k, 3840.0 / WIDTH as f32);
            assert_eq!(k, 2160.0 / HEIGHT as f32);
        }
        assert_eq!(a[0x10..0x14], [0xc5, 0xfb, 0x10, 0x06]); // vmovsd xmm0, [rsi]
        assert_eq!(a[0x14..0x18], [0xc5, 0xf8, 0x5e, 0x05]); // vdivps xmm0, xmm0, [rip + rel32]
        assert_eq!(target(&a, CURSOR_PADDING_A, 0x18), CURSOR_PADDING_A);
        assert_eq!(a[0x1c..], [0x48, 0x8d, 0x54, 0x24, 0x40 + 8, 0xc3]); // lea rdx, [rsp + 0x48]; ret
        assert_eq!(CURSOR_HANDOFF, CURSOR_PADDING_A + 0x10);

        let b = CURSOR_CODE_B;
        for (at, base) in [(0, 0x86), (0x11, 0x87), (0x22, 0xb1)] {
            // vmovsd xmm0 or xmm6, [rsi, rdi or rcx + 0x140]
            assert_eq!(b[at..at + 8], [0xc5, 0xfb, 0x10, base, 0x40, 0x01, 0x00, 0x00]);
            // vdivps xmm0, xmm0 or xmm6, xmm6, [rip + rel32]; ret
            let divide = if at == 0x22 { [0xc5, 0xc8, 0x5e, 0x35] } else { [0xc5, 0xf8, 0x5e, 0x05] };
            assert_eq!(b[at + 8..at + 12], divide);
            assert_eq!(target(&b, CURSOR_PADDING_B, at + 12), CURSOR_PADDING_A);
            assert_eq!(b[at + 16], 0xc3);
        }
        assert_eq!([CURSOR_READ_RSI, CURSOR_READ_RDI, CURSOR_READ_RCX].map(|r| r - CURSOR_PADDING_B), [0, 0x11, 0x22]);

        let c = CURSOR_CODE_C;
        assert_eq!(c[..4], [0xc5, 0xfb, 0x10, 0x0b]); // vmovsd xmm1, [rbx]
        assert_eq!(c[4..8], [0xc5, 0xf0, 0x59, 0x0d]); // vmulps xmm1, xmm1, [rip + rel32]
        assert_eq!(target(&c, CURSOR_PADDING_C, 8), CURSOR_PADDING_A);
        assert_eq!(c[12..16], [0xc5, 0xfb, 0x11, 0x0b]); // vmovsd [rbx], xmm1
        assert_eq!(c[16..20], [0xc5, 0xfa, 0x10, 0x0b]); // vmovss xmm1, [rbx]
        assert_eq!(c[20..27], [0x48, 0x8d, 0xb7, 0x40, 0x01, 0x00, 0x00]); // lea rsi, [rdi + 0x140]
        assert_eq!(c[27], 0xc3);

        // Each site against the plan's own list: the replaced length and the
        // routine whose load uses the site's register (written out, not taken
        // from `CURSOR_SITES`).
        let planned = [
            (0x0232_2fec, 8, 0x055f_fd08),  // pick, [rsi + 0x140]: padding B + 0x00
            (0x0232_40fa, 8, 0x055f_fd19),  // getter, [rdi + 0x140]: padding B + 0x11
            (0x0232_4f1d, 8, 0x055f_fd19),  // destination, [rdi + 0x140]: padding B + 0x11
            (0x0232_415d, 8, 0x055f_fd2a),  // hover, xmm6 from [rcx + 0x140]: padding B + 0x22
            (0x0232_474a, 9, 0x055f_f294),  // hand-off, [rsi] and its lea: padding A + 0x10
            (0x0232_4356, 8, 0x055f_fd19),  // zoom anchor, [rdi + 0x140]: padding B + 0x11
            (0x0232_4701, 11, 0x055e_824d), // setter, before its stores: padding C
        ];
        assert_eq!(CURSOR_SITES.map(|(site, len, routine, _)| (site, len, routine)), planned);
        let nops: [&[u8]; 3] = [&[0x0f, 0x1f, 0x00], &[0x0f, 0x1f, 0x40, 0x00], &[0x66, 0x0f, 0x1f, 0x44, 0x00, 0x00]];
        for (site, len, routine, _) in CURSOR_SITES {
            let code = cursor_call(site, len, routine);
            assert_eq!(code[0], 0xe8);
            assert_eq!(target(&code, site, 1), routine);
            assert!(nops.contains(&&code[5..len]));
        }
        // No two sites' checked 16 bytes overlap.
        let mut sites = CURSOR_SITES.map(|(site, ..)| site);
        sites.sort_unstable();
        assert!(sites.windows(2).all(|w| w[1] >= w[0] + 16));
    }

    /// The setter's c = fl(1.5 d) and the readers' fl(c / 1.5), in f32 as
    /// `vmulps` and `vdivps` do them, over a dense sample of each axis: the
    /// reader gets d or its float neighbour, exactly d at the values the
    /// pad produces; c never decreases as d grows (so a changed c means a
    /// changed d); the zoom anchor's ratio fl(fl(c / 1.5) / size) is within
    /// 1 ulp of the stock fl(d / size) for x and 2 for y. Every float in
    /// [0, 65536] was checked on the host (the plan records it).
    #[test]
    fn cursor_scale_round_trips() {
        let k = std::hint::black_box(1.5f32);
        let ulps = |a: f32, b: f32| a.to_bits().abs_diff(b.to_bits());
        for (size, ratio_bound) in [(WIDTH as f32, 1), (HEIGHT as f32, 2)] {
            let mut previous = 0.0f32;
            for bits in (0..=size.to_bits()).step_by(997) {
                let d = f32::from_bits(bits);
                let c = d * k;
                assert!(c >= previous);
                previous = c;
                assert!(ulps(c / k, d) <= 1, "{d}");
                assert!(ulps(c / k / size, d / size) <= ratio_bound, "{d}");
            }
        }
        for d in [0.0f32, 640.0, 720.0, 1280.0, 1440.0, 1920.0, 2560.0] {
            assert_eq!(d * k / k, d);
        }
        // The reviewer's case: relative y 31/32 + 8 x 2^-24, 2 ulps of the ratio.
        let d = (31.0f32 / 32.0 + 8.0 * 2f32.powi(-24)) * HEIGHT as f32;
        assert_eq!(ulps(d * k / k / HEIGHT as f32, d / HEIGHT as f32), 2);
    }

    /// The tracked store (0x388fa0): a change is |old - new| >
    /// max(1, |old|, |new|) x 1e-12, and only a change is stored (and
    /// notified). Fed the same relative places, the stock setter (d) and
    /// the patched one (c = fl(1.5 d)): after every step the patched field
    /// is fl(1.5 x the stock field), and it stores only where the stock one
    /// does; the one documented exception is a place under the absolute
    /// threshold, from the zeroed field.
    #[test]
    fn cursor_tracked_store_follows_stock() {
        let k = std::hint::black_box(1.5f32);
        let changed = |old: f32, new: f32| (old - new).abs() > 1f32.max(old.abs()).max(new.abs()) * 1e-12;
        let size = WIDTH as f32;
        let mut places = vec![0.5, 0.5, 0.25, 0.75, 0.5, 0.0, 1.0, 0.123_456, 1.0 / 3.0];
        // Neighbouring places, the reviewer's pair among them.
        for base in [0.625f32, 0.5, 0.3] {
            for n in 0..16 {
                places.push(base + n as f32 * 2f32.powi(-24));
            }
        }
        let (mut stock, mut ours) = (0.0f32, 0.0f32);
        for r in places {
            let d = r * size;
            let c = d * k;
            let (stock_stores, our_stores) = (changed(stock, d), changed(ours, c));
            assert!(!our_stores || stock_stores, "store at {r} where stock keeps");
            if stock_stores {
                stock = d;
            }
            if our_stores {
                ours = c;
            }
            assert_eq!(ours, stock * k, "after {r}");
        }
        // The exception: from 0, d = 2^-40 is under the threshold for stock but not once scaled.
        // Stock keeps 0 and its readers get 0; here the field becomes 1.5 x 2^-40 and the readers
        // get 2^-40. Only places this close to the screen's top or left edge (under 2^-16 px) can
        // differ this way, and never by 2^-16 px or more.
        let d = 2f32.powi(-40);
        assert!(!changed(0.0, d) && changed(0.0, d * k));
        let (stock_read, our_read) = (0.0f32, d * k / k);
        assert_eq!(our_read, d);
        assert!((our_read - stock_read).abs() < 2f32.powi(-16));
    }

    /// With the retail executable (as above): the upscaler path at each
    /// scale, alone (4K output) and after the 1440p patch; the scaled
    /// branch then loads the mode's scale and the noted mode is its
    /// FidelityFX mode.
    #[test]
    fn patches_the_upscaler_path() {
        let Some(path) = std::env::var_os("VICTORY_DISPLAY_PROFILE_TEST_IMAGE") else {
            return;
        };
        let bytes = std::fs::read(path).unwrap();
        for native in [false, true] {
            for mode in [Mode::Dlaa, Mode::Quality, Mode::Balanced, Mode::Performance, Mode::UltraPerformance] {
                let mut image = victory_loader::prepare(&bytes).unwrap();
                if native {
                    prepare(&mut image, false).unwrap();
                }
                prepare_upscaler(&mut image, mode).unwrap();
                assert_eq!(*field::<8>(&mut image, RENDERER_SELECTION).unwrap(), [0xb8, 7, 0, 0, 0, 0x90, 0x90, 0x90]);
                let sizing = *field::<14>(&mut image, UPSCALER_SIZING).unwrap();
                assert_eq!(sizing[1], mode.ffx_mode());
                assert_eq!(sizing[12..], [0xeb, 0x0a]);
                // The jump lands on the scaled load.
                assert_eq!(UPSCALER_SIZING + 14 + 0x0a, SCALED_LOAD);
                let disp = i32::from_le_bytes(*field::<4>(&mut image, SCALED_LOAD + 4).unwrap());
                let loaded = (SCALED_LOAD + 8).wrapping_add_signed(disp);
                assert_eq!(f32::from_le_bytes(*field::<4>(&mut image, loaded).unwrap()), mode.scale());
                assert_eq!(f32::from_le_bytes(*field::<4>(&mut image, TEMPORAL_SCALE).unwrap()), mode.scale());
                // The shared constant stays as it was.
                assert_eq!(*field::<4>(&mut image, UPSCALER_SCALE).unwrap(), (2.0f32 / 3.0).to_le_bytes());
                // Patched once, refused.
                assert!(prepare_upscaler(&mut image, mode).is_err());
            }
        }
    }
}
