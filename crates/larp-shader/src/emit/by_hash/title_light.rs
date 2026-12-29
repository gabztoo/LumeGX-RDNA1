// The entries of `by_hash::TITLE_LIGHT_CODE`: as those of `CODE`, but only with `LARP_SWRT_LIGHT=title`.
&[
    // CS_IrradianceCache_Shade (a53a7977fe762268): the sun's shadow maps, where its switches ask for them and not for its sun ray,
    // are looked up with a second pair that colours the light behind glass. The title makes none for this program: a missing one
    // reads 0, nearer than everything and black, and the sun was gone. The comparison is never true, the light keeps its colour.
    Code {
        len: 85824,
        fnv: 0x0647_41da_2ef1_7966,
        from: 0x6958,
        to: 0x695c,
        words: &[0x7C22_8B45], // v_cmpx_lt_f32 exec, v69, v69 (was v70, v69)
        every_host: true,
    },
]
