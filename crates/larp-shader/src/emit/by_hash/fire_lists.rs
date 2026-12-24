// The entries of `by_hash::FIRE_LISTS`: data only, read by the code there (which says what
// an entry means); not part of the translator's identity (`crate::sources`): each
// program's cache key takes what applies to it (`crate::emit::rules_for`).
//
// Each finds the fires near it in a grid: a count and a first place in a list, up to 4,095 fires
// a cell (`v_lshrrev_b32 count, 20, cell`). The loop over them takes the lowest number any lane of
// the wave comes to next (`v_min_u32` across the lanes), serves the lanes that have it, and goes
// round again: as many rounds as the lists of the wave's lanes hold different fires, not as many as
// it has lanes. Of the title's 25,890 programs these alone have that loop outside compute
// programs; 910 others with whole-wave work in a loop serve one value of the lanes a round and are
// done after 64.
&[
    // PS_MapFires, two builds, and PS_MapFiresPrePass: the map of fires.
    0x4af5_fbd9_51bb_410a,
    0xed4c_f75b_1a86_f1ea,
    0x9ef5_8284_e38e_7033,
    // MS_VS_OctaSLODWindFire, MS_VS_OctaSLODFire, MS_VS_ImposterViewVecFire: burning trees and
    // bushes far away. A vertex left early stays unwritten, a long slab.
    0x6308_3c77_7948_927a,
    0x0bd4_d80a_d23b_106b,
    0x090e_5ceb_709f_a970,
    // MS_VS_TransformFire, fourteen builds: burning plants and props.
    0x170c_ce65_ba18_927b,
    0x303f_b5f0_bcdd_4ced,
    0x4255_e6c1_ac2d_53fb,
    0x42b6_5101_6277_2158,
    0x4b7f_0e7b_97ca_2f4d,
    0x57f4_57e5_59d1_f913,
    0x6a02_2e68_ba24_fa26,
    0x7656_7a96_9605_1a5b,
    0x790f_a672_b8b3_9657,
    0x9c39_ffae_6037_08a1,
    0xc033_8dd8_7365_3540,
    0xd2d2_ccc6_1da7_88e8,
    0xe448_056c_76f7_cba9,
    0xe70e_c796_f49c_6b97,
]
