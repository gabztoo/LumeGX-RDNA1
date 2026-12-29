// The entries of `by_hash::OWN_HITS_CODE`: data only, read by the code there (which says what
// an entry means); not part of the translator's identity (`crate::sources`): the variant is
// not kept in the shader cache.
//
// CS_IrradianceCache_Shade, a group a probe of the title's irradiance cache, a thread a ray. A probe stands in a cell of a
// grid about the camera and its rays go where its texels look, moved a little by a number made of its place: the program works
// all of that out again (0x138..0x558) instead of reading it. For a ray that starts anywhere, both are read from its record
// (`translate_own_hits`), and what follows, the light of the hit, is the title's.
&[
    // The word of the probe's cell, of which bits 17 to 28 say its room: here the list's own first word.
    Code {
        len: 85824,
        fnv: 0x0647_41da_2ef1_7966,
        from: 0x15c,
        to: 0x164,
        words: &[],
        every_host: true,
    },
    Code {
        len: 85824,
        fnv: 0x0647_41da_2ef1_7966,
        from: 0x2dc,
        to: 0x584,
        words: &[
            0x9308_8A21, // s_mul_i32 s8, s33, 10          (the probe's tile: its first row)
            0x8868_8108, // s_or_b32 s104, s8, 1
            0xD761_0071, 0x0001_0608, // v_writelane_b32 v113, s8, 3
            0xD746_0000, 0x0401_0C3B, // v_lshl_add_u32 v0, s59, 6, v0  (the ray: probe x 64 + lane)
            0x340A_0082, // v_lshlrev_b32 v5, 2, v0
            0xD746_000D, 0x0415_0700, // v_lshl_add_u32 v13, v0, 3, v5  (x 12 words)
            0xE000_2000, 0x8005_140D, // buffer_load_format_x v20, v13  (the start)
            0x4A1C_1A81, // v_add_nc_u32 v14, 1, v13
            0xE000_2000, 0x8005_150E, // v21
            0x4A1C_1A82, // 2
            0xE000_2000, 0x8005_0A0E, // v10
            0x4A1C_1A83, // 3
            0xE000_2000, 0x8005_080E, // v8  (the way)
            0x4A1C_1A84, // 4
            0xE000_2000, 0x8005_090E, // v9
            0x4A1C_1A85, // 5
            0xE000_2000, 0x8005_070E, // v7
            0x4A1C_1A86, // 6
            0xE000_2000, 0x8005_120E, // v18  (the distance)
            0x4A1C_1A87, // 7
            0xE000_2000, 0x8005_060E, // v6  (the hit's first four bytes)
            0x4A1C_1A88, // 8
            0xE000_2000, 0x8005_0F0E, // v15  (its other two)
            0x4A1C_1A8A, // 10
            0xE000_2000, 0x8005_640E, // v100  (the light's whole way, which nothing else holds before 0x2338)
            0x4A1C_1A8B, // 11
            0xE000_2000, 0x8005_6E0E, // v110  (the root of the bounce's share; free up to 0x80e8)
            0xBF8C_3F70, // s_waitcnt vmcnt(0)
            0x4A0A_0868, // v_add_nc_u32 v5, s104, v4   (where in the picture its light goes)
            0x4A00_0770, // v_add_nc_u32 v0, v112, v3
            // (What the title joins of single bytes: every reader takes its own bits.)
            0x7E16_0306, // v_mov_b32 v11, v6
            0x7E18_0306, // v_mov_b32 v12, v6
            0x7E1A_0306, // v_mov_b32 v13, v6
            0x2C1C_1E88, // v_lshrrev_b32 v14, 8, v15
            0xBE90_047E, // s_mov_b64 s[16:17], exec
            0x3620_24FF, 0x7FFF_FFFF, // v_and_b32 v16, 0x7fffffff, v18
            0x3622_0C81, // v_and_b32 v17, 1, v6
        ],
        every_host: true,
    },
    // How near a lamp may be to a hit before its light grows no more: by the ray's length times a constant meant for the cache's
    // rays, four a metre. The title's program for the hits of what is on screen has the light's whole way, to the eye, there.
    Code {
        len: 85824,
        fnv: 0x0647_41da_2ef1_7966,
        from: 0xb18,
        to: 0xb1c,
        words: &[0x2054_C80F], // v_max_f32 v42, s15, v100
        every_host: true,
    },
    // The cache's light at the hit, which has it as roots, squared behind this: none of it nearer than half a metre to where the ray
    // starts, all of it from three quarters on, as in the title's program for the hits of the probes' rays.
    Code {
        len: 85824,
        fnv: 0x0647_41da_2ef1_7966,
        from: 0x2ed4,
        to: 0x2edc,
        words: &[0xD501_0031, 0x01AA_DC80], // v_cndmask_b32 v49, 0, v110, vcc
        every_host: true,
    },
    // Whether the sun reaches a hit: from a ray of the title's for each cell of its cache, which a card without rays never sends (bit
    // 28 of the program's switches). Read as clear: from the sun's shadow maps.
    Code {
        len: 85824,
        fnv: 0x0647_41da_2ef1_7966,
        from: 0x635c,
        to: 0x6360,
        words: &[0x8712_1280], // s_and_b32 s18, 0, s18
        every_host: true,
    },
]
