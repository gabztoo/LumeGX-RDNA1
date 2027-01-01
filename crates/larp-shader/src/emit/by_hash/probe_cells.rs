// The entry of `by_hash::PROBE_CELLS_CODE`: as those of `ROOM_CELLS_CODE`, for a translator that is not this one.
//
// CS_ScreenProbes_ActivateProbes (3fec567b in the shader index): it asks the question of `room_cells.rs` once, for the place of
// a tile's probe, and here each lane has a place of its own: 480 of the program's 488 KB are the tree. AMD's compiler for Vulkan
// takes 30 GB of memory for it and does not come to an end.
//
// Level v10, y v12, x v13, z v22, d s18, h s19, the cells s12..s15, flags v9 -> v9; the tree ends at 0x773d4, where EXEC is as it
// is where the tree begins. The registers used are the tree's own.
&[
    Code {
        len: 488960,
        fnv: 0xcd230f7cc5d9725e,
        from: 0x1b94,
        to: 0x1d90,
        words: &[
            0x9300_1312, 0x9301_1200, 0xD569_000A, 0x0000_030A, 0xD569_000E, 0x0000_010D, 0xD569_000F, 0x0000_270C, 0xD76D_000A, 0x043E_1D0A,
            0x4A14_1516, 0xD4C3_0002, 0x0002_1A12, 0x4A16_1A81, 0xD4C3_0014, 0x0002_1612, 0xD4C3_0004, 0x0002_1812, 0x4A16_1881, 0xD4C3_0016,
            0x0002_1612, 0xD4C3_0006, 0x0002_2C13, 0x4A16_2C81, 0xD4C3_0018, 0x0002_1613, 0x801D_1300, 0x801E_8113, 0x801F_8100, 0x8020_811D,
            0x4A1C_1480, 0x4A1E_1481, 0x4A20_1413, 0x4A22_141E, 0x4A24_1400, 0x4A26_141F, 0x4A28_141D, 0x4A2A_1420, 0xE000_2000, 0x8003_0E0E,
            0xE000_2000, 0x8003_0F0F, 0xE000_2000, 0x8003_1010, 0xE000_2000, 0x8003_1111, 0xE000_2000, 0x8003_1212, 0xE000_2000, 0x8003_1313,
            0xE000_2000, 0x8003_1414, 0xE000_2000, 0x8003_1515, 0xBF8C_3F70, 0x361C_1CFF, 0x2000_0000, 0xD4C2_0022, 0x0002_1C80, 0x8AA2_0222,
            0x8AA2_0422, 0x8AA2_0622, 0x88A4_2222, 0x361E_1EFF, 0x2000_0000, 0xD4C2_0022, 0x0002_1E80, 0x8AA2_0222, 0x8AA2_0422, 0x8AA2_1822,
            0x88A4_2224, 0x3620_20FF, 0x2000_0000, 0xD4C2_0022, 0x0002_2080, 0x8AA2_0222, 0x8AA2_1622, 0x8AA2_0622, 0x88A4_2224, 0x3622_22FF,
            0x2000_0000, 0xD4C2_0022, 0x0002_2280, 0x8AA2_0222, 0x8AA2_1622, 0x8AA2_1822, 0x88A4_2224, 0x3624_24FF, 0x2000_0000, 0xD4C2_0022,
            0x0002_2480, 0x8AA2_1422, 0x8AA2_0422, 0x8AA2_0622, 0x88A4_2224, 0x3626_26FF, 0x2000_0000, 0xD4C2_0022, 0x0002_2680, 0x8AA2_1422,
            0x8AA2_0422, 0x8AA2_1822, 0x88A4_2224, 0x3628_28FF, 0x2000_0000, 0xD4C2_0022, 0x0002_2880, 0x8AA2_1422, 0x8AA2_1622, 0x8AA2_0622,
            0x88A4_2224, 0x362A_2AFF, 0x2000_0000, 0xD4C2_0022, 0x0002_2A80, 0x8AA2_1422, 0x8AA2_1622, 0x8AA2_1822, 0x88A4_2224, 0xD501_000B,
            0x0091_1080, 0x3812_130B, 0xBE80_1F00, 0x8000_FF00, 0x0007_5654, 0x8201_8001, 0xBE80_2000,
        ],
        every_host: true,
    },
]
