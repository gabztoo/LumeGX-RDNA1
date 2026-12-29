// The entries of `by_hash::ROOM_CELLS_CODE`: as those of `CODE`, but only with `parts::Part::RoomCells`.
//
// CS_ScreenProbes_ActivateRays (39f0e9aeb156a61c): for every pixel tried as the place of a further probe the program asks
// whether one of the 8 cells around it in the grid of the rooms (t0+50) has bit 29 clear, and sets bit 3 of the pixel's flags
// then. A cell outside the grid (either side) does not count. The console's compiler unrolled the question into a tree of
// branches, once for the first pixel and once in the loop over the others: 310 of the program's 333 KB. AMD's compiler for the
// RX 5700 XT makes 1 MB of it, with every vector register and 5.6 KB of scratch a lane.
//
// Here the 8 cells are read side by side and joined, without a branch. Nothing a tree makes is read behind it but the flags
// (v20, v17); the scalars and vectors used here are the tree's own. A place outside the grid may be read: the typed buffer
// gives 0 or another cell there, and the cell counts as set whatever it gave.
//
// In both, with x, y, z the lower cell, d and h the grid's size across and up, c its level, f the flags:
//   n = c*d*d*h + x*d*h + y*h + z; each of x, x+1, y, y+1 (against d), z, z+1 (against h) that is outside: 1 << 29, else 0;
//   the 8 cells, each | what is outside of its three; all & together; f | (bit 29 clear ? 8 : 0); on where the tree ends.
&[
    // the first pixel: x s80, y s90, z s18, d s92, h s93, c s75, f s27 -> v20; the tree ends at 0x2a068
    Code {
        len: 333_760,
        fnv: 0x8631_d364_a1b0_2e46,
        from: 0x244c,
        to: 0x25cc,
        words: &[
            0xF408_0302, 0xFA00_0640, 0x9308_5D5C, 0x9310_4B5C, 0x9310_0810, 0x9311_0850, 0x8110_1110, 0x9311_5D5A,
            0x8110_1110, 0x8110_1210, 0xBE87_0B84, 0xBF0B_505C, 0x8513_8007, 0x8111_8150, 0xBF0B_115C, 0x8519_8007,
            0xBF0B_5A5C, 0x852E_8007, 0x8111_815A, 0xBF0B_115C, 0x852F_8007, 0xBF0B_125D, 0x8536_8007, 0x8111_8112,
            0xBF0B_115D, 0x8547_8007, 0x7E1A_0210, 0x8111_8110, 0x7E1C_0211, 0x8111_5D10, 0x7E20_0211, 0x8111_8111,
            0x7E2A_0211, 0x8110_0810, 0x7E2C_0210, 0x8111_8110, 0x7E2E_0211, 0x8111_5D10, 0x7E30_0211, 0x8111_8111,
            0x7E32_0211, 0xE000_2000, 0x8003_0D0D, 0xE000_2000, 0x8003_0E0E, 0xE000_2000, 0x8003_1010, 0xE000_2000,
            0x8003_1515, 0xE000_2000, 0x8003_1616, 0xE000_2000, 0x8003_1717, 0xE000_2000, 0x8003_1818, 0xE000_2000,
            0x8003_1919, 0xBF8C_3F70, 0x8811_2E13, 0xD772_000D, 0x00D8_230D, 0xD772_000E, 0x011C_230E, 0x8811_2F13,
            0xD772_0010, 0x00D8_2310, 0xD772_0015, 0x011C_2315, 0x8811_2E19, 0xD772_0016, 0x00D8_2316, 0xD772_0017,
            0x011C_2317, 0x8811_2F19, 0xD772_0018, 0x00D8_2318, 0xD772_0019, 0x011C_2319, 0x361A_1D0D, 0x361A_210D,
            0x361A_2B0D, 0x361A_2D0D, 0x361A_2F0D, 0x361A_310D, 0x361A_330D, 0x7E22_050D, 0x8711_0711, 0xBF06_8011,
            0x8511_8088, 0x8811_111B, 0x7E28_0211, 0xBE8C_1F00, 0x800C_FF0C, 0x0002_7AAC, 0x820D_800D, 0xBE80_200C,
        ],
        every_host: true,
    },
    // the others: x s75, y s26, z s18, d s84, h s85, c s27, f s24 -> v17; the tree ends at 0x50708
    Code {
        len: 333_760,
        fnv: 0x8631_d364_a1b0_2e46,
        from: 0x2b3e4,
        to: 0x2b564,
        words: &[
            0xF408_0302, 0xFA00_0640, 0x9308_5554, 0x9310_1B54, 0x9310_0810, 0x9311_084B, 0x8110_1110, 0x9311_551A,
            0x8110_1110, 0x8110_1210, 0xBE87_0B84, 0xBF0B_4B54, 0x8513_8007, 0x8111_814B, 0xBF0B_1154, 0x8519_8007,
            0xBF0B_1A54, 0x852C_8007, 0x8111_811A, 0xBF0B_1154, 0x852D_8007, 0xBF0B_1255, 0x852E_8007, 0x8111_8112,
            0xBF0B_1155, 0x852F_8007, 0x7E24_0210, 0x8111_8110, 0x7E26_0211, 0x8111_5510, 0x7E28_0211, 0x8111_8111,
            0x7E2A_0211, 0x8110_0810, 0x7E2C_0210, 0x8111_8110, 0x7E2E_0211, 0x8111_5510, 0x7E30_0211, 0x8111_8111,
            0x7E32_0211, 0xE000_2000, 0x8003_1212, 0xE000_2000, 0x8003_1313, 0xE000_2000, 0x8003_1414, 0xE000_2000,
            0x8003_1515, 0xE000_2000, 0x8003_1616, 0xE000_2000, 0x8003_1717, 0xE000_2000, 0x8003_1818, 0xE000_2000,
            0x8003_1919, 0xBF8C_3F70, 0x8811_2C13, 0xD772_0012, 0x00B8_2312, 0xD772_0013, 0x00BC_2313, 0x8811_2D13,
            0xD772_0014, 0x00B8_2314, 0xD772_0015, 0x00BC_2315, 0x8811_2C19, 0xD772_0016, 0x00B8_2316, 0xD772_0017,
            0x00BC_2317, 0x8811_2D19, 0xD772_0018, 0x00B8_2318, 0xD772_0019, 0x00BC_2319, 0x3624_2712, 0x3624_2912,
            0x3624_2B12, 0x3624_2D12, 0x3624_2F12, 0x3624_3112, 0x3624_3312, 0x7E22_0512, 0x8711_0711, 0xBF06_8011,
            0x8511_8088, 0x8811_1118, 0x7E22_0211, 0xBE8C_1F00, 0x800C_FF0C, 0x0002_51B4, 0x820D_800D, 0xBE80_200C,
        ],
        every_host: true,
    },
]
