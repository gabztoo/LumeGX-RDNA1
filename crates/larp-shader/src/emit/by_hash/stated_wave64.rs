// The entries of `by_hash::STATED_WAVE64`: data only, read by the code there (which says what
// an entry means); not part of the translator's identity (`crate::sources`): each
// program's cache key takes what applies to it (`crate::emit::rules_for`).
//
// 33 of the title's costlier compute programs of 64-lane waves translate to code for waves of any
// size. Each was timed on an RX 5700 XT with the size stated both ways, alone and in play. Stating
// 32 costs what stating nothing does. These are faster with 64 both ways: small groups over a
// texture or a volume and short work, where finding the views and constants, done once a wave, is
// much of the cost. Left out are those with no gain in play, and those slower with 64: the sky
// radiance rays (9938c251a313fe28, cf7a9d328289d2a8), the tone curve's table (c381deaed1adb29e),
// the paraboloid shadows' meshlet culling (764ca63daec9c616), and a program of 32 threads a group
// (ab619d0b7b7684d2), which fills half of such a wave.
//
// Left out too, though faster: the culling of people's meshlets (CS_BatchCullPreSkinnedMeshlets,
// 9f017d9011377efa). With 64 the driver's compiler puts a comparison and the choice made by it in
// a form known to pick the wrong value on that card, here for a corner's depth in the test
// whether a part of a figure is hidden.
&[
    // CS_CopyLatestWindFieldForRenderingWithSmooth
    0x0016_7d58_cc5a_78d7,
    // CS_CloudDensityField
    0x0908_c3a8_5098_c08c,
    // CS_ReconstructSurfaces
    0x11bb_ed94_ee7a_3243,
    // CS_AdvectFromParentStep (the wind)
    0x2c21_eabe_9e9c_0bd4,
    // CS_DepthUpscale
    0x53bf_43a0_abcc_da0e,
    // CS_AlphaTransmissionDenoise
    0x559f_b027_c6d5_b1db,
    // CS_2GBufFixupAndClearTemp
    0x565c_c0b3_8920_b229,
    // CS_GenerateDiffusionMask (fog and haze)
    0x6802_9c67_dca0_1425,
    // CS_BatchCullPreSkinnedMeshlets_ParaboloidShadows
    0x87bf_9e3f_2bf2_f052,
]
