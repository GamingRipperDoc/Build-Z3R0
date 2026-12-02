//! Bindless usage feedback (`VICTORY_BINDLESS_FEEDBACK=1`, `shader::feedback_slot`; ported from
//! skornuta's victory-memory-stack): a texture a program takes from the view heap is noted in
//! the feedback buffer, and without a feedback slot nothing of a translation changes.

use super::host::{Dispatch, Host, Root, View};
use super::intersect_tests::build_compute_shader;
use crate::native::{
    ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource,
};
use windows::Win32::Graphics::Direct3D12::*;

/// A compute program that samples a cube (heap slot 0, through a table) at level 2 with a
/// sampler (sampler heap slot 0) and stores the red channel into a raw UAV (heap slot 1).
/// Each level of the cube holds its own number.
fn program() -> NativeProgram {
    let mut words = vec![
        0xBE81_0380,
        0xBE83_0380, // s1, s3 = 0 (upper halves of the tables)
        0xF40C_0400,
        0xFA00_0000, // cube SRV to s[16:23] from s[0:1]
        0xF408_0300,
        0xFA00_0020, // raw output UAV to s[12:15] from s[0:1]+32
        0xF408_0601,
        0xFA00_0000, // sampler to s[24:27] from s[2:3]
        0x7E1E_0280, // v15 = 0 for the output's byte offset
    ];
    // image_sample_l: the positive X face's centre, level 2.
    for (reg, value) in [1.5f32, 1.5, 0.0, 2.0].iter().enumerate() {
        words.extend([0x7E00_02FF | ((reg as u32) << 17), value.to_bits()]);
    }
    // MIMG, CUBE, dmask:R, v0... inputs, SRV s16, sampler s24, result v10.
    words.extend([0xF000_0118 | (0x24 << 18), 0x00C4_0A00]);
    // buffer_store_dword v10, v15, s[12:15], 0 offen
    words.extend([0xE070_1000, 0x8003_0A0F]);
    words.push(0xBF81_0000); // s_endpgm
    let table = |slot, user_data| RootParam {
        root: RootType::Table,
        table_offset_dwords: 0,
        sgprs: 1,
        base_register: 0,
        user_data,
        slot,
    };
    let range = |kind, at, words, slot, user_data| UsedResource {
        kind,
        root: RootType::Table,
        table_offset_dwords: at,
        lower_bound: 0,
        stride: 0,
        dwords: words,
        user_data,
        slot,
    };
    NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 16,
        layout: vec![table(0, 0), table(1, 2)],
        used: vec![
            range(ResourceType::Srv, 0, 8, 0, 0),
            range(ResourceType::Uav, 8, 4, 0, 0),
            range(ResourceType::Sampler, 0, 4, 1, 2),
        ],
        io: StageIo::Cs(ComputeIo {
            rsrc2: 3 << 1,
            threads: [1, 1, 1],
        }),
        code: words.into_iter().flat_map(u32::to_le_bytes).collect(),
    }
}

/// Without a feedback slot (the switch off, as every test runs) a translation is the same
/// each time; with one it differs, and passes the validator (`build_compute_shader`
/// validates when `dxil.dll` is there), and the next translation without it is as before.
#[test]
fn without_a_feedback_slot_nothing_of_a_translation_changes() {
    if std::env::var_os("VICTORY_BINDLESS_FEEDBACK").is_none() {
        assert!(!super::shader::bindless_feedback(), "off by default");
        assert_eq!(super::shader::feedback_slot(), None, "no slot without the switch");
    }
    let native = program();
    super::shader::FEEDBACK_TEST.set(None);
    let plain = build_compute_shader(&native).unwrap().0;
    let again = build_compute_shader(&native).unwrap().0;
    assert_eq!(plain.dxil, again.dxil, "a translation without feedback is the same each time");
    super::shader::FEEDBACK_TEST.set(Some(2));
    let noted = build_compute_shader(&native).map(|(s, _)| s);
    super::shader::FEEDBACK_TEST.set(None);
    let noted = noted.unwrap();
    assert_ne!(plain.dxil, noted.dxil, "the feedback store is in the translation");
    let after = build_compute_shader(&native).unwrap().0;
    assert_eq!(plain.dxil, after.dxil, "a translation with feedback leaves nothing behind");
}

/// With the feedback buffer at heap slot 2, the cube's slot (0) is noted and the raw output's
/// (1, a buffer) is not; the sample is what it is without feedback. On the hardware GPU and
/// on WARP, each skipped without a device.
#[test]
fn a_texture_taken_from_the_heap_is_noted_in_the_feedback_buffer() {
    const SIZE: usize = 64;
    const MIPS: u16 = 7;
    let native = program();
    super::shader::FEEDBACK_TEST.set(Some(2));
    let shader = build_compute_shader(&native).map(|(s, _)| s);
    super::shader::FEEDBACK_TEST.set(None);
    let shader = shader.unwrap();
    let texels: Vec<_> = (0..6)
        .flat_map(|_| {
            (0..MIPS).flat_map(|mip| std::iter::repeat_n([f32::from(mip); 4], (SIZE >> mip).pow(2)))
        })
        .collect();
    let sampler = D3D12_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_POINT,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        MaxLOD: f32::MAX,
        MaxAnisotropy: 1,
        ..Default::default()
    };
    let _one = super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    for (name, warp) in [("WARP", true), ("hardware", false)] {
        let Ok(host) = Host::new(warp) else {
            eprintln!("no SM 6.6 {name} device; skipped");
            continue;
        };
        let (root, pso) = host.compute_pipeline(&shader).unwrap();
        let out = host
            .dispatch(
                &root,
                &pso,
                &Dispatch {
                    roots: vec![(0, Root::Constants(vec![0; shader.user_data_dwords() as usize]))],
                    views: &[View::Cube(SIZE as u32, MIPS, &texels), View::RawUav(1), View::RawUav(4)],
                    samplers: &[sampler],
                    groups: [1, 1, 1],
                },
            )
            .unwrap();
        assert_eq!(f32::from_bits(out[0][0]), 2.0, "{name}: the sample as without feedback");
        assert_eq!(out[1], [1, 0, 0, 0], "{name}: the feedback buffer");
    }
}
