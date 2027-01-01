// The entries of `by_hash::GATHER_HALF_CODE`: as those of `CODE`, but only with `parts::Part::GatherHalf`.
//
// CS_FinalGather sums the light of the screen's probes for each pixel, 8 groups of 8 x 4 pixels a tile of 16 x 16. The title has a
// form of it for every second pixel in the same program (the word at 0x1f8 of its constants): half the groups a tile, each
// thread a pair of pixels one over the other, of which it takes one, as the fields of a chessboard. The pass that then fills
// the others (CS_ScreenProbes_TemporalResolve_CB) is twice as long as the one in use and takes back what is saved.
//
// Here the second four groups of a tile end at once, whole waves of them; the first four take the title's form, with the frame's
// number (0x28 of the constants, by which the title turns its noise) added, so that each of a pair has its turn; and each store
// is made for the other of the pair too (`lower.rs`, `image`), so the pass in use finds every pixel with light. A tile is one
// program's whole, so the other pixel is never another program's. Where the pixel whose turn it is shows sky and the other does
// not, the other is computed: light 0 beside a silhouette would be seen.
//
// It takes for granted that the title does not ask for its own form (it would send half the groups; it goes with the other
// pass, which is not in use), and an even height (the title's are multiples of 8): of an odd one the last row is summed every
// second frame only.
&[
    // CS_FinalGather_0_1_1_0: which pixel each thread takes
    Code {
        len: 10_816,
        fnv: 0x638bdce25f4823f6,
        from: 0x44,
        to: 0xb0,
        words: &[
            0xBF0D_8206, 0xBF85_0A51, 0x9007_8306, 0x7E04_0207, 0xE000_2000, 0x8000_0202, 0x8F00_8306, 0x8701_8800, 0x8700_8206, 0x4A06_0001,
            0xD746_0000, 0x0405_0200, 0xF420_13D4, 0xFA00_0028, 0xBF8C_C07F, 0xBF8C_3F70, 0x7E90_0502, 0x9000_9048, 0x4A02_0648, 0x4A02_024F,
            0x3400_0081, 0x3602_0281, 0xD76D_0001, 0x0400_0101,
        ],
        every_host: true,
    },
    // CS_FinalGather_0_1_1_0: the other of the two where this one is sky
    Code {
        len: 10_816,
        fnv: 0x638bdce25f4823f6,
        from: 0x100,
        to: 0x188,
        words: &[
            0xF40C_0202, 0xFA00_0AC0, 0xF420_0054, 0xFA00_002C, 0xF40C_0426, 0xFA00_01E0, 0xBE80_037E, 0xBF8C_C07F, 0xF000_1108, 0x0002_0500,
            0x7E0C_0300, 0x3A0E_0281, 0xF000_1108, 0x0002_0806, 0xBF8C_3F70, 0x7C04_0A80, 0x020A_1105, 0x0202_0F01, 0x7E04_0D01, 0xF40C_0226,
            0xFA00_01C0, 0x7C24_0A80, 0xBF88_000B, 0xBF8C_C07F, 0x7E04_0280, 0x7E06_0280, 0x7E08_0280, 0xBF06_8001, 0xBF85_0003, 0xF020_1F08,
            0x0004_0200, 0xBF82_0002, 0xF020_1F08, 0x0002_0200,
        ],
        every_host: true,
    },
    // CS_FinalGather_0_1_1_0: the picture of half the size: from columns alone, for a row is taken every second frame,
    // and the row without the 1 the title has added to it for a read: it halves that sum, of an even row only
    Code {
        len: 10_816,
        fnv: 0x638bdce25f4823f6,
        from: 0x27fc,
        to: 0x2800,
        words: &[
            0x4A34_34C1,
        ],
        every_host: true,
    },
    // CS_FinalGather_1_1_1_0: which pixel each thread takes
    Code {
        len: 14_208,
        fnv: 0x7afdb391ad4c18ce,
        from: 0x5c,
        to: 0xe8,
        words: &[
            0xBF0D_8206, 0xBF85_0D8D, 0x7E12_0502, 0x7E0E_0503, 0x9008_8306, 0x8109_8F09, 0x8107_8F07, 0x9009_8409, 0x9007_8407, 0x9307_0907,
            0x8107_0807, 0x7E04_0207, 0xE000_2000, 0x8000_0202, 0x8F00_8306, 0x8701_8206, 0x8700_8800, 0xD746_0001, 0x0405_0201, 0x4A2E_0000,
            0xF420_17D8, 0xFA00_0028, 0xBF8C_C07F, 0xBF8C_3F70, 0x7EC2_0502, 0x9000_9061, 0x4A00_2E61, 0x4A00_005F, 0x3402_0281, 0x3600_0081,
            0xD76D_0001, 0x0402_0200,
        ],
        every_host: true,
    },
    // CS_FinalGather_1_1_1_0: the other of the two where this one is sky
    Code {
        len: 14_208,
        fnv: 0x7afdb391ad4c18ce,
        from: 0x138,
        to: 0x1c0,
        words: &[
            0xF40C_0202, 0xFA00_0AC0, 0xF420_0058, 0xFA00_002C, 0xF40C_042E, 0xFA00_01E0, 0xBE80_037E, 0xBF8C_C07F, 0xF000_1108, 0x0002_0400,
            0x7E0C_0300, 0x3A0E_0281, 0xF000_1108, 0x0002_0806, 0xBF8C_3F70, 0x7C04_0880, 0x0208_1104, 0x0202_0F01, 0x7E06_0D01, 0xF40C_022E,
            0xFA00_01C0, 0x7C24_0880, 0xBF88_000B, 0xBF8C_C07F, 0x7E04_0280, 0x7E06_0280, 0x7E0A_0280, 0xBF06_8001, 0xBF85_0003, 0xF020_1F08,
            0x0004_0200, 0xBF82_0002, 0xF020_1F08, 0x0002_0200,
        ],
        every_host: true,
    },
    // CS_FinalGather_1_1_1_0: the picture of half the size: from columns alone, for a row is taken every second frame,
    // and the row without the 1 the title has added to it for a read: it halves that sum, of an even row only
    Code {
        len: 14_208,
        fnv: 0x7afdb391ad4c18ce,
        from: 0x3504,
        to: 0x3508,
        words: &[
            0x4A3A_3AC1,
        ],
        every_host: true,
    },
]
