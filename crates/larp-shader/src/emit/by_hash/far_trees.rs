// The entries of `by_hash::FAR_TREES`: data only, read by the code there (which says what an entry
// means); not part of the translator's identity (`crate::sources`): each program's cache key takes
// what applies to it (`crate::emit::rules_for`).
//
// The six forms of CS_Slod_Batch*, groups of 64 threads that choose which objects of the far
// scenery are drawn. Every thread adds what it keeps to counts in a buffer. Then thread 0 takes 1
// off the count of groups of its batch and hands what it found there to the others through group
// memory. The group that took the last one reads a count, puts an end mark behind what each list
// holds, and replaces the counts by the number of draws, one for sixteen entries. The first
// `v_readfirstlane` behind the read of group memory takes the number of turns of that last step
// and stands between the marks and the counts: the offset here.
//
// The list and this description are adapted from larp (https://github.com/gamingwithhomie/larp, 50e7f89c7 and ef8cd8579)
// by gamingwithhomie and vanya890, and follow Mandy (7260e9967) by OreoFR, all GPL-3.0-or-later.
&[
    (0x1c4b_3c05_47e3_e6fa, 0x5210), // CS_Slod_BatchCull
    (0x651c_3e09_4924_61e5, 0x29f4), // CS_Slod_BatchCull_ImposterOnly
    (0x038b_dace_6570_bb21, 0x20ec), // CS_Slod_BatchCullReflect
    (0x508b_d37c_5156_bbe2, 0x20ec), // CS_Slod_BatchNoCull
    (0xa808_75c4_2562_d595, 0x4b10), // CS_Slod_BatchCull_ValidateInst
    (0x6798_8243_e32a_d516, 0x4b08), // CS_Slod_BatchCull_ValidateInstInv
]
