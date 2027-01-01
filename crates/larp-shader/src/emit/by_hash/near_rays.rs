// The entries of `by_hash::NEAR_RAYS_CODE`: as those of `CODE`, but only with `parts::Part::NearRays`.
//
// The title keeps its world for rays in two structures: what is near the camera, and the far scenery in coarse pieces. A ray
// that meets nothing near goes on from where it leaves the near one and is walked through the far one, a second walk behind
// the first; a wave is done when its last ray is. Where nothing is left of a ray's length there (the title's compare, 0 <
// what is left) the title leaves the far walk out. Here that is so for every ray: no lane is left behind the compare, and
// the ray has met nothing, as one that the title ends there.
//
// For soft light alone: the rays of the screen's probes, of the light cache, of the world probes and of the grid that lights
// smoke, glass and leaves. Those of the reflections keep their far walk, for a far house is seen in a window. A place outside
// the near structure sends its rays through the far one from the start, as before.
&[
    // CS_ScreenProbes_TraceRays_RayBinning_BVH_Mixed_ShaderBinning_WithFar: v_cmpx_lt_f32 exec_lo, 0, v26
    Code { len: 20_864, fnv: 0xead3_8add_9ea8_5e08, from: 0x223c, to: 0x2240, words: NO_LANE, every_host: true },
    // CS_IrradianceCache_GatherVBuffer_WithFar: v18, then v30
    Code { len: 37_440, fnv: 0xf3eb_404a_ec06_02bc, from: 0x44bc, to: 0x44c0, words: NO_LANE, every_host: true },
    Code { len: 37_440, fnv: 0xf3eb_404a_ec06_02bc, from: 0x50bc, to: 0x50c0, words: NO_LANE, every_host: true },
    // CS_Primary_GatherVBuffer_WithFar: v17, then v29
    Code { len: 39_552, fnv: 0xdae5_0fc2_de7a_7f82, from: 0x459c, to: 0x45a0, words: NO_LANE, every_host: true },
    Code { len: 39_552, fnv: 0xdae5_0fc2_de7a_7f82, from: 0x519c, to: 0x51a0, words: NO_LANE, every_host: true },
    // CS_GatherAlphaVBuffer_WithFar: v27
    Code { len: 17_728, fnv: 0x1019_ec43_7965_5f45, from: 0x1f64, to: 0x1f68, words: NO_LANE, every_host: true },
]
