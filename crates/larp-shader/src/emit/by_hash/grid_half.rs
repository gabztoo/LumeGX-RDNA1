// The entries of `by_hash::GRID_HALF_CODE`: as those of `CODE`, but only with `parts::Part::GridHalf`.
//
// The light of smoke, glass and leaves stands in a grid before the camera. CS_Alpha_Schedule lists the cells that need a ray, and
// CS_GatherAlphaVBuffer_WithFar sends one for each entry of the list. Here a thread takes two entries: it sends the ray of one,
// the frame's number (0x58 of its constants, by which the title turns its noise) saying which, and marks the other as a cell
// without a ray. The threads of the second half of the list end at once, whole waves of them.
//
// A mark is what CS_Alpha_Schedule leaves where no ray goes: a distance below 0 in the grid's picture and a hit of no instance
// (the second dword of the cell's record, by which
// CS_Alpha_GenerateShaderBins passes it over, and the third, by which it picks a table before that; the first it does not read). CS_ShadeAlpha then stores no
// light and the note "not known"; CS_SpatialFilterAlpha fills such a cell from those around it, and CS_VarianceFilterAlpha
// takes the last frame's light where nothing is around it. The title's -1 stands for a cell behind what is seen, noted 5
// (not known, and hidden: never asked for its neighbours); -0.25 is ours, noted 1 (not known alone).
&[
    // CS_GatherAlphaVBuffer_WithFar: which entry each thread takes
    Code {
        len: 17728,
        fnv: 0x1019ec4379655f45,
        from: 0x0,
        to: 0xac,
        words: &[
            0xBE86_0305, 0xBE87_0380, 0x7E02_0295, 0xF408_0003, 0xFA00_0000, 0xF408_0503, 0xFA00_01A0, 0xD746_0000, 0x0401_0A0C, 0x3400_0081,
            0xBF8C_C07F, 0xE000_2000, 0x8000_0101, 0xF420_020A, 0xFA00_0058, 0xBF8C_0070, 0x7DA8_0101, 0xBF88_111B, 0xF408_0003, 0xFA00_00A0,
            0xBE85_0380, 0xF408_0802, 0xFA00_0280, 0x8708_8108, 0x3806_0008, 0x7D86_0701, 0x0200_0103, 0x3A04_0081, 0xBF8C_C07F, 0xF428_0410,
            0xFA00_03EC, 0xE000_2000, 0x8000_0000, 0xBE89_037E, 0x7DA8_0501, 0xBF82_110A, 0x360E_00FF, 0x0000_03FF, 0xD548_0008, 0x0229_1500,
            0xD548_0009, 0x0229_2900, 0x2C00_0094,
        ],
        every_host: true,
    },
    // CS_GatherAlphaVBuffer_WithFar: the mark of the other entry, in the padding behind the program's end
    Code {
        len: 17728,
        fnv: 0x1019ec4379655f45,
        from: 0x44b8,
        to: 0x4540,
        words: &[
            0xE000_2000, 0x8000_0202, 0xF40C_0603, 0xFA00_0160, 0xF408_0003, 0xFA00_00C0, 0x7E0C_02FF, 0xBE80_0000, 0x7E0E_02FF, 0xFFFE_03FF,
            0x7E10_02FF, 0x0FFF_F800, 0xBF8C_0070, 0x3612_04FF, 0x0000_03FF, 0xD548_000A, 0x0229_1502, 0xD548_000B, 0x0229_2902, 0xD543_000C,
            0x0428_2309, 0xD543_000C, 0x042C_250C, 0xD543_000C, 0x0205_070C, 0x4A1A_1881, 0xF020_1F10, 0x0006_0609, 0xE01C_2000, 0x8000_070C,
            0xE01C_2000, 0x8000_080D, 0xBEFE_0309, 0xBF82_EED4,
        ],
        every_host: true,
    },
    // CS_ShadeAlpha: the note of a cell without a ray, 5 / 255 times what the picture holds below 0
    Code {
        len: 69504,
        fnv: 0x31c217a900ebdb80,
        from: 0x9ec,
        to: 0xa10,
        words: &[
            0x101A_10FF, 0xBCA0_A0A1, 0x7E0C_0280, 0x7E0E_0280, 0x7E10_0280, 0x7E12_0280, 0x7E14_02F0, 0x7E16_02F0, 0x7E18_02F0,
        ],
        every_host: true,
    },
]
