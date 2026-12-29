// The checks of how many steps a walk through the title's structures has made, for `by_hash::ray_steps`: the program, its code's
// length and key, whether it is of the reflections, and of each walk where its check is, the title's word there and the register
// of the count; then where a count is looked at again behind the walks, and the title's word there.
&[
    // RaytraceShadows_Mixed
    RaySteps {
        hash: 0x0873_f80d_d84a_3c5c,
        len: 7872,
        fnv: 0x0022_57ff_1290_96eb,
        reflections: true,
        checks: &[(0x8a4, 0xb68e_ffff, 14), (0x10f4, 0xb68c_ffff, 12), (0x1824, 0xb68e_ffff, 14)],
        cut: &[],
    },
    // Primary_GatherVBuffer_WithFar
    RaySteps {
        hash: 0x3592_426e_3e91_42d8,
        len: 39552,
        fnv: 0xdae5_0fc2_de7a_7f82,
        reflections: false,
        checks: &[(0x1024, 0xb5c0_fffe, 64), (0x1ddc, 0xb5bf_fffe, 63), (0x2d0c, 0xb5c3_fffe, 67), (0x3c14, 0xb6c2_ffff, 66), (0x4814, 0xb6c1_ffff, 65), (0x541c, 0xb6c0_ffff, 64), (0x79ac, 0xbf06_c112, 18), (0x8eec, 0xb6c2_ffff, 66)],
        cut: &[(0x5c58, 0x7d82_40ff), (0x9728, 0x7d82_36ff)],
    },
    // GatherAlphaVBuffer_WithFar
    RaySteps {
        hash: 0x36f0_4a4e_d0ad_1d9b,
        len: 17728,
        fnv: 0x1019_ec43_7965_5f45,
        reflections: false,
        checks: &[(0x6dc, 0xb5ab_fffe, 43), (0x15dc, 0xb6ad_ffff, 45), (0x21e4, 0xb6ab_ffff, 43), (0x3c1c, 0xbf07_c11c, 28)],
        cut: &[(0x2a20, 0x7d82_32ff)],
    },
    // RaytraceVBuffer_RayBinning_ShaderBinning_Mixed_WithFar
    RaySteps {
        hash: 0x6d7f_e774_5ab9_c6d8,
        len: 57152,
        fnv: 0x819b_5549_368a_f520,
        reflections: true,
        checks: &[(0xd4c, 0xbf0b_4843, 72), (0x26f4, 0xbf08_4743, 71), (0x39dc, 0xbf0b_4a43, 74), (0x528c, 0xbf08_4943, 73), (0x646c, 0xbf08_4643, 70), (0x7b9c, 0xbf08_4743, 71), (0xa4fc, 0xbf0b_1443, 20)],
        cut: &[(0x7390, 0x7d86_4c43), (0x89e4, 0x7d86_4843)],
    },
    // IrradianceCache_GatherVBuffer_WithFar
    RaySteps {
        hash: 0xb58e_b3ca_6ee4_6427,
        len: 37440,
        fnv: 0xf3eb_404a_ec06_02bc,
        reflections: false,
        checks: &[(0xf44, 0xb5c0_fffe, 64), (0x1cfc, 0xb5bf_fffe, 63), (0x2c2c, 0xb5c3_fffe, 67), (0x3b34, 0xb6c2_ffff, 66), (0x4734, 0xb6c1_ffff, 65), (0x533c, 0xb6c0_ffff, 64), (0x7214, 0xbf06_c11a, 26), (0x86b4, 0xb6c2_ffff, 66)],
        cut: &[(0x5b78, 0x7d82_42ff), (0x8ef0, 0x7d82_38ff)],
    },
    // ScreenProbes_TraceRays_RayBinning_BVH_Mixed_ShaderBinning_WithFar
    RaySteps {
        hash: 0xf22a_76fc_b967_ee59,
        len: 20864,
        fnv: 0xead3_8add_9ea8_5e08,
        reflections: false,
        checks: &[(0xa74, 0xbf0b_2b20, 43), (0x18fc, 0xbf08_2c20, 44), (0x24ac, 0xbf08_2a20, 42), (0x31c4, 0xbf0b_2420, 36), (0x3bcc, 0xbf0b_1720, 23)],
        cut: &[(0x2ca4, 0x7d86_3220)],
    },
    // IrradianceCache_ShadowTrace_WithFar
    RaySteps {
        hash: 0xf607_780a_a8e5_02d0,
        len: 5120,
        fnv: 0x8ea4_b86c_aa7f_f0dd,
        reflections: false,
        checks: &[(0x5fc, 0xb69b_ffff, 27), (0xdf4, 0xb692_ffff, 18)],
        cut: &[],
    },
]
