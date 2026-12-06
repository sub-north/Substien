use super::{container::SigElement, lower};
use crate::io::Interp;
use crate::native::{HwStage, NativeProgram, PsInput, StageIo, Usage};
use crate::{io, ir, resource, structure};

fn translate(p1: (u32, bool), p2: (u32, bool)) -> (bool, Vec<u8>) {
    translate_with(p1, p2, false, false)
}

fn translate_with(p1: (u32, bool), p2: (u32, bool), high: bool, rtz: bool) -> (bool, Vec<u8>) {
    let vop3 = 0x35 << 26;
    let exp = 0x3e << 26;
    let words = [
        // s_round_mode: the fp16 rounding mode occupies bits 3:2.
        0xbf80_0000 | 0x24 << 16 | (if rtz { 3 << 2 } else { 0 }),
        // v_interp_p1ll_f16 v2, attr0.x, v0
        vop3 | 0x342 << 16 | u32::from(p1.1) << 15 | 2,
        p1.0 << 27 | 256 << 9,
        // v_interp_p2_f16 v3, attr0.x, v1, v2
        vop3 | 0x35a << 16 | u32::from(p2.1) << 15 | u32::from(high) << 14 | 3,
        p2.0 << 27 | 258 << 18 | 257 << 9,
        // exp mrt0 v3, off, off, off done; s_endpgm.
        exp | 1 << 11 | 1,
        3,
        0xbf81_0000,
    ];
    let native = NativeProgram {
        stage: HwStage::Ps,
        wave64: false,
        vgprs: 8,
        layout: Vec::new(),
        used: Vec::new(),
        io: StageIo::Ps {
            inputs: vec![PsInput {
                usage: Usage::Generic,
                row: 0,
                mask: 1,
                attr: 0,
                flat: false,
                fp16: true,
                pack2: false,
                row2: 0,
            }],
            input_addr: 1 << 1, // perspective center in v0 and v1
            db_shader_control: 0,
            patches: Vec::new(),
        },
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    };
    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
    let st = structure::structure(&p).expect("structure");
    let res =
        resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
    let io = io::raise(&p, &native).expect("io::raise");
    let folded = io
        .interps
        .iter()
        .any(|(_, i)| matches!(i, Interp::Interpolated { .. }));
    let input = SigElement {
        name: "TEXCOORD".into(),
        index: 0,
        kind: 0,
        comp: 9,
        interp: 2,
        row: Some(0),
        col: 0,
        cols: 1,
        usage: 0,
        half: true,
    };
    let output = SigElement {
        name: "SV_Target".into(),
        kind: 16,
        comp: 5,
        interp: 0,
        half: false,
        ..input.clone()
    };
    let shader = lower::lower(&lower::Parts {
        native: &native,
        p: &p,
        st: &st,
        io: &io,
        res: &res,
        inputs: vec![input],
        outputs: vec![output],
        prims: Vec::new(),
        mesh_stride: 0,
    })
    .expect("half pixel shader should lower");
    (folded, shader.dxil)
}

#[test]
fn fp16_first_half_modifiers_keep_the_two_operations() {
    let (folded, plain) = translate((0, false), (0, false));
    assert!(folded, "plain hardware barycentrics can fold");
    for modify in [(1, false), (2, false), (3, false), (0, true)] {
        let (folded, shader) = translate(modify, (0, false));
        assert!(!folded, "P2 must consume the modified P1 result");
        assert_ne!(shader, plain);
    }
}

#[test]
fn fp16_second_half_emits_output_modifiers_before_narrowing() {
    let (_, plain) = translate((0, false), (0, false));
    for modify in [(1, false), (2, false), (3, false), (0, true)] {
        let (folded, shader) = translate((0, false), modify);
        assert!(folded, "P2 modifiers apply after the folded interpolation");
        assert!(shader != plain, "P2 modifier {modify:?} must reach DXIL");
    }
}

#[test]
fn fp16_clamp_is_emitted_for_both_destination_halves_and_rounding_modes() {
    let baseline = translate_with((0, false), (0, true), false, false).1;
    for high in [false, true] {
        for rtz in [false, true] {
            let unclamped = translate_with((0, false), (0, false), high, rtz).1;
            let clamped = translate_with((0, false), (0, true), high, rtz).1;
            assert!(unclamped != clamped);
            if high || rtz {
                assert!(clamped != baseline);
            }
        }
    }
}
