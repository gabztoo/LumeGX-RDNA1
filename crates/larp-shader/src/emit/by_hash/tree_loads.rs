// The programs whose loads by address are all of the title's ray structures, for `by_hash::tree_load`, and how many they are.
//
// Each load's address was followed back through the code to where it comes from, whatever way led there: it starts from a top level
// the same program tests nodes of, or from the bottom level an instance's node names (its last word), and adds a node's number, a
// place in the header or one behind it. The programs load nothing else by address.
//
// Not here: the reflections' rays (6d7fe7745ab9c6d8), where 232 of 244 loads are such and the others read tables of numbers behind
// the code: they gain nothing by it on an RX 5700 XT. The reflections' shadows (0873f80dd84a3c5c), whose 50 loads are such too: no
// recorded rays that walk far enough to try them.
&[
    (0x3592_426e_3e91_42d8, 213), // CS_Primary_GatherVBuffer_WithFar_cc76bb5a_Wrapped
    (0x36f0_4a4e_d0ad_1d9b, 103), // CS_GatherAlphaVBuffer_WithFar_e491b82f_Wrapped
    (0xb58e_b3ca_6ee4_6427, 213), // CS_IrradianceCache_GatherVBuffer_WithFar_cc76bb5a_Wrapped
    (0xf607_780a_a8e5_02d0, 34),  // CS_IrradianceCache_ShadowTrace_WithFar_ad5ad774_Wrapped
]
