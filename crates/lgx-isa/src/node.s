	s_cselect_b32 s10, 1, 0
	s_mov_b32 s11, exec_lo
	s_lshl_b64 s[8:9], s[0:1], 8
	s_and_b32 s9, s9, 0xffff
	v_mov_b32_e32 v16, -1
	v_mov_b32_e32 v17, -1
	v_mov_b32_e32 v18, -1
	v_mov_b32_e32 v19, -1
	v_lshlrev_b32_e32 v20, 3, v0
	v_and_b32_e32 v20, -64, v20
	v_alignbit_b32 v21, v1, v0, 29
	v_add_co_u32 v20, s13, v20, s8
	v_add_co_ci_u32_e64 v21, s13, v21, s9, s13
	v_and_b32_e32 v22, 7, v0
	v_lshrrev_b32_e32 v23, 6, v21
	v_cmpx_eq_u32_e32 1, v23
	s_cbranch_execz done
	s_mov_b32 s12, exec_lo
	v_and_b32_e32 v23, 6, v22
	v_cmpx_eq_u32_e32 4, v23
	s_cbranch_execz triangle
	global_load_dwordx4 v[24:27], v[20:21], off offset:0
	global_load_dwordx4 v[28:31], v[20:21], off offset:16
	global_load_dwordx4 v[32:35], v[20:21], off offset:32
	global_load_dwordx4 v[36:39], v[20:21], off offset:48
	s_mov_b32 s14, 0x7f7fffff
	v_med3_f32 v52, v9, -s14, s14
	v_med3_f32 v53, v10, -s14, s14
	v_med3_f32 v54, v11, -s14, s14
	s_mov_b32 s14, exec_lo
	v_cmpx_eq_u32_e32 5, v22
	s_cbranch_execz half
	global_load_dwordx4 v[40:43], v[20:21], off offset:64
	global_load_dwordx4 v[44:47], v[20:21], off offset:80
	global_load_dwordx4 v[48:51], v[20:21], off offset:96
half:
	s_mov_b32 exec_lo, s14
	s_waitcnt vmcnt(0)
	v_cmpx_eq_u32_e32 4, v22
	s_cbranch_execz boxes
	v_cvt_f32_f16_sdwa v51, v39 dst_sel:DWORD dst_unused:UNUSED_PAD src0_sel:WORD_1
	v_cvt_f32_f16_e32 v50, v39
	v_cvt_f32_f16_sdwa v49, v38 dst_sel:DWORD dst_unused:UNUSED_PAD src0_sel:WORD_1
	v_cvt_f32_f16_e32 v48, v38
	v_cvt_f32_f16_sdwa v47, v37 dst_sel:DWORD dst_unused:UNUSED_PAD src0_sel:WORD_1
	v_cvt_f32_f16_e32 v46, v37
	v_cvt_f32_f16_sdwa v45, v36 dst_sel:DWORD dst_unused:UNUSED_PAD src0_sel:WORD_1
	v_cvt_f32_f16_e32 v44, v36
	v_cvt_f32_f16_sdwa v43, v35 dst_sel:DWORD dst_unused:UNUSED_PAD src0_sel:WORD_1
	v_cvt_f32_f16_e32 v42, v35
	v_cvt_f32_f16_sdwa v41, v34 dst_sel:DWORD dst_unused:UNUSED_PAD src0_sel:WORD_1
	v_cvt_f32_f16_e32 v40, v34
	v_cvt_f32_f16_sdwa v39, v33 dst_sel:DWORD dst_unused:UNUSED_PAD src0_sel:WORD_1
	v_cvt_f32_f16_e32 v38, v33
	v_cvt_f32_f16_sdwa v37, v32 dst_sel:DWORD dst_unused:UNUSED_PAD src0_sel:WORD_1
	v_cvt_f32_f16_e32 v36, v32
	v_cvt_f32_f16_sdwa v35, v31 dst_sel:DWORD dst_unused:UNUSED_PAD src0_sel:WORD_1
	v_cvt_f32_f16_e32 v34, v31
	v_cvt_f32_f16_sdwa v33, v30 dst_sel:DWORD dst_unused:UNUSED_PAD src0_sel:WORD_1
	v_cvt_f32_f16_e32 v32, v30
	v_cvt_f32_f16_sdwa v31, v29 dst_sel:DWORD dst_unused:UNUSED_PAD src0_sel:WORD_1
	v_cvt_f32_f16_e32 v30, v29
	v_cvt_f32_f16_sdwa v29, v28 dst_sel:DWORD dst_unused:UNUSED_PAD src0_sel:WORD_1
	v_cvt_f32_f16_e32 v28, v28
boxes:
	s_mov_b32 exec_lo, s14
	v_sub_f32_e32 v28, v28, v3
	v_sub_f32_e32 v29, v29, v4
	v_sub_f32_e32 v30, v30, v5
	v_sub_f32_e32 v31, v31, v3
	v_sub_f32_e32 v32, v32, v4
	v_sub_f32_e32 v33, v33, v5
	v_mul_f32_e32 v28, v28, v52
	v_mul_f32_e32 v29, v29, v53
	v_mul_f32_e32 v30, v30, v54
	v_mul_f32_e32 v31, v31, v52
	v_mul_f32_e32 v32, v32, v53
	v_mul_f32_e32 v33, v33, v54
	v_min_f32_e32 v55, v28, v31
	v_min_f32_e32 v56, v29, v32
	v_min_f32_e32 v57, v30, v33
	v_max_f32_e32 v31, v28, v31
	v_max_f32_e32 v32, v29, v32
	v_max_f32_e32 v33, v30, v33
	v_max3_f32 v28, v55, v56, v57
	v_min3_f32 v29, v31, v32, v33
	v_max_f32_e32 v28, 0, v28
	v_cmp_le_f32_e64 s13, v28, v29
	v_cmp_le_f32_e64 s14, v28, v2
	v_cmp_ne_u32_e64 s15, -1, v24
	s_and_b32 s13, s13, s14
	s_and_b32 s13, s13, s15
	v_cndmask_b32_e64 v28, -1, v28, s13
	v_cndmask_b32_e64 v24, -1, v24, s13
	v_sub_f32_e32 v34, v34, v3
	v_sub_f32_e32 v35, v35, v4
	v_sub_f32_e32 v36, v36, v5
	v_sub_f32_e32 v37, v37, v3
	v_sub_f32_e32 v38, v38, v4
	v_sub_f32_e32 v39, v39, v5
	v_mul_f32_e32 v34, v34, v52
	v_mul_f32_e32 v35, v35, v53
	v_mul_f32_e32 v36, v36, v54
	v_mul_f32_e32 v37, v37, v52
	v_mul_f32_e32 v38, v38, v53
	v_mul_f32_e32 v39, v39, v54
	v_min_f32_e32 v55, v34, v37
	v_min_f32_e32 v56, v35, v38
	v_min_f32_e32 v57, v36, v39
	v_max_f32_e32 v37, v34, v37
	v_max_f32_e32 v38, v35, v38
	v_max_f32_e32 v39, v36, v39
	v_max3_f32 v34, v55, v56, v57
	v_min3_f32 v35, v37, v38, v39
	v_max_f32_e32 v34, 0, v34
	v_cmp_le_f32_e64 s13, v34, v35
	v_cmp_le_f32_e64 s14, v34, v2
	v_cmp_ne_u32_e64 s15, -1, v25
	s_and_b32 s13, s13, s14
	s_and_b32 s13, s13, s15
	v_cndmask_b32_e64 v34, -1, v34, s13
	v_cndmask_b32_e64 v25, -1, v25, s13
	v_sub_f32_e32 v40, v40, v3
	v_sub_f32_e32 v41, v41, v4
	v_sub_f32_e32 v42, v42, v5
	v_sub_f32_e32 v43, v43, v3
	v_sub_f32_e32 v44, v44, v4
	v_sub_f32_e32 v45, v45, v5
	v_mul_f32_e32 v40, v40, v52
	v_mul_f32_e32 v41, v41, v53
	v_mul_f32_e32 v42, v42, v54
	v_mul_f32_e32 v43, v43, v52
	v_mul_f32_e32 v44, v44, v53
	v_mul_f32_e32 v45, v45, v54
	v_min_f32_e32 v55, v40, v43
	v_min_f32_e32 v56, v41, v44
	v_min_f32_e32 v57, v42, v45
	v_max_f32_e32 v43, v40, v43
	v_max_f32_e32 v44, v41, v44
	v_max_f32_e32 v45, v42, v45
	v_max3_f32 v40, v55, v56, v57
	v_min3_f32 v41, v43, v44, v45
	v_max_f32_e32 v40, 0, v40
	v_cmp_le_f32_e64 s13, v40, v41
	v_cmp_le_f32_e64 s14, v40, v2
	v_cmp_ne_u32_e64 s15, -1, v26
	s_and_b32 s13, s13, s14
	s_and_b32 s13, s13, s15
	v_cndmask_b32_e64 v40, -1, v40, s13
	v_cndmask_b32_e64 v26, -1, v26, s13
	v_sub_f32_e32 v46, v46, v3
	v_sub_f32_e32 v47, v47, v4
	v_sub_f32_e32 v48, v48, v5
	v_sub_f32_e32 v49, v49, v3
	v_sub_f32_e32 v50, v50, v4
	v_sub_f32_e32 v51, v51, v5
	v_mul_f32_e32 v46, v46, v52
	v_mul_f32_e32 v47, v47, v53
	v_mul_f32_e32 v48, v48, v54
	v_mul_f32_e32 v49, v49, v52
	v_mul_f32_e32 v50, v50, v53
	v_mul_f32_e32 v51, v51, v54
	v_min_f32_e32 v55, v46, v49
	v_min_f32_e32 v56, v47, v50
	v_min_f32_e32 v57, v48, v51
	v_max_f32_e32 v49, v46, v49
	v_max_f32_e32 v50, v47, v50
	v_max_f32_e32 v51, v48, v51
	v_max3_f32 v46, v55, v56, v57
	v_min3_f32 v47, v49, v50, v51
	v_max_f32_e32 v46, 0, v46
	v_cmp_le_f32_e64 s13, v46, v47
	v_cmp_le_f32_e64 s14, v46, v2
	v_cmp_ne_u32_e64 s15, -1, v27
	s_and_b32 s13, s13, s14
	s_and_b32 s13, s13, s15
	v_cndmask_b32_e64 v46, -1, v46, s13
	v_cndmask_b32_e64 v27, -1, v27, s13
	v_cmp_lt_u32_e64 s13, v40, v28
	v_cndmask_b32_e64 v29, v24, v26, s13
	v_cndmask_b32_e64 v26, v26, v24, s13
	v_min_u32_e32 v35, v28, v40
	v_max_u32_e32 v40, v28, v40
	v_cmp_lt_u32_e64 s13, v46, v34
	v_cndmask_b32_e64 v24, v25, v27, s13
	v_cndmask_b32_e64 v27, v27, v25, s13
	v_min_u32_e32 v28, v34, v46
	v_max_u32_e32 v46, v34, v46
	v_cmp_lt_u32_e64 s13, v28, v35
	v_cndmask_b32_e64 v25, v29, v24, s13
	v_cndmask_b32_e64 v24, v24, v29, s13
	v_min_u32_e32 v34, v35, v28
	v_max_u32_e32 v28, v35, v28
	v_cmp_lt_u32_e64 s13, v46, v40
	v_cndmask_b32_e64 v29, v26, v27, s13
	v_cndmask_b32_e64 v27, v27, v26, s13
	v_min_u32_e32 v35, v40, v46
	v_max_u32_e32 v46, v40, v46
	v_cmp_lt_u32_e64 s13, v35, v28
	v_cndmask_b32_e64 v26, v24, v29, s13
	v_cndmask_b32_e64 v29, v29, v24, s13
	v_min_u32_e32 v40, v28, v35
	v_max_u32_e32 v35, v28, v35
	v_mov_b32_e32 v16, v25
	v_mov_b32_e32 v17, v26
	v_mov_b32_e32 v18, v29
	v_mov_b32_e32 v19, v27
triangle:
	s_mov_b32 exec_lo, s12
	v_cmpx_gt_u32_e32 4, v22
	s_cbranch_execz done
	v_lshlrev_b32_e32 v23, 3, v22
	v_bfe_u32 v34, 0x18180c00, v23, 8
	v_or_b32_e32 v34, v20, v34
	v_mov_b32_e32 v35, v21
	v_bfe_u32 v36, 0x3024240c, v23, 8
	v_or_b32_e32 v36, v20, v36
	v_mov_b32_e32 v37, v21
	v_bfe_u32 v38, 0x301818, v23, 8
	v_or_b32_e32 v38, v20, v38
	v_mov_b32_e32 v39, v21
	global_load_dwordx3 v[24:26], v[34:35], off
	global_load_dwordx3 v[27:29], v[36:37], off
	global_load_dwordx3 v[30:32], v[38:39], off
	global_load_dword v33, v[20:21], off offset:60
	v_cmp_ge_f32_e64 s13, |v6|, |v7|
	v_cmp_ge_f32_e64 s14, |v7|, |v8|
	v_cmp_ge_f32_e64 s15, |v6|, |v8|
	s_andn2_b32 s14, s14, s13
	s_and_b32 s13, s13, s15
	v_cndmask_b32_e64 v34, v8, v7, s14
	v_cndmask_b32_e64 v34, v34, v6, s13
	v_cndmask_b32_e64 v35, v6, v8, s14
	v_cndmask_b32_e64 v35, v35, v7, s13
	v_cndmask_b32_e64 v36, v7, v6, s14
	v_cndmask_b32_e64 v36, v36, v8, s13
	s_waitcnt vmcnt(0)
	v_sub_f32_e32 v24, v24, v3
	v_sub_f32_e32 v25, v25, v4
	v_sub_f32_e32 v26, v26, v5
	v_sub_f32_e32 v27, v27, v3
	v_sub_f32_e32 v28, v28, v4
	v_sub_f32_e32 v29, v29, v5
	v_sub_f32_e32 v30, v30, v3
	v_sub_f32_e32 v31, v31, v4
	v_sub_f32_e32 v32, v32, v5
	v_cndmask_b32_e64 v37, v26, v25, s14
	v_cndmask_b32_e64 v37, v37, v24, s13
	v_cndmask_b32_e64 v38, v24, v26, s14
	v_cndmask_b32_e64 v38, v38, v25, s13
	v_cndmask_b32_e64 v39, v25, v24, s14
	v_cndmask_b32_e64 v39, v39, v26, s13
	v_cndmask_b32_e64 v40, v29, v28, s14
	v_cndmask_b32_e64 v40, v40, v27, s13
	v_cndmask_b32_e64 v41, v27, v29, s14
	v_cndmask_b32_e64 v41, v41, v28, s13
	v_cndmask_b32_e64 v42, v28, v27, s14
	v_cndmask_b32_e64 v42, v42, v29, s13
	v_cndmask_b32_e64 v43, v32, v31, s14
	v_cndmask_b32_e64 v43, v43, v30, s13
	v_cndmask_b32_e64 v44, v30, v32, s14
	v_cndmask_b32_e64 v44, v44, v31, s13
	v_cndmask_b32_e64 v45, v31, v30, s14
	v_cndmask_b32_e64 v45, v45, v32, s13
	v_mul_f32_e32 v46, v38, v34
	v_mad_f32 v46, -v35, v37, v46
	v_mul_f32_e32 v49, v39, v34
	v_mad_f32 v49, -v36, v37, v49
	v_mul_f32_e32 v47, v41, v34
	v_mad_f32 v47, -v35, v40, v47
	v_mul_f32_e32 v50, v42, v34
	v_mad_f32 v50, -v36, v40, v50
	v_mul_f32_e32 v48, v44, v34
	v_mad_f32 v48, -v35, v43, v48
	v_mul_f32_e32 v51, v45, v34
	v_mad_f32 v51, -v36, v43, v51
	v_mul_f32_e32 v52, v48, v50
	v_mad_f32 v52, -v51, v47, v52
	v_mul_f32_e32 v53, v46, v51
	v_mad_f32 v53, -v49, v48, v53
	v_mul_f32_e32 v54, v47, v49
	v_mad_f32 v54, -v50, v46, v54
	v_add_f32_e32 v55, v52, v53
	v_add_f32_e32 v55, v55, v54
	v_mul_f32_e32 v55, v55, v34
	v_mul_f32_e32 v56, v52, v37
	v_mad_f32 v56, v53, v40, v56
	v_mad_f32 v56, v54, v43, v56
	v_min3_f32 v24, v52, v53, v54
	v_max3_f32 v25, v52, v53, v54
	v_cmp_gt_f32_e64 s13, 0, v24
	v_cmp_lt_f32_e64 s14, 0, v25
	s_nand_b32 s13, s13, s14
	v_min3_f32 v24, |v52|, |v53|, |v54|
	s_mov_b32 s14, exec_lo
	v_cmpx_eq_f32_e32 0, v24
	s_cbranch_execz settled
	v_and_b32_e32 v24, 0x80000000, v34
	v_sub_f32_e32 v25, v48, v47
	v_xor_b32_e32 v25, v24, v25
	v_sub_f32_e32 v26, v51, v50
	v_sub_f32_e32 v27, v46, v47
	v_xor_b32_e32 v27, v24, v27
	v_mul_f32_e32 v27, v27, v26
	v_sub_f32_e32 v28, v49, v50
	v_mad_f32 v27, -v28, v25, v27
	v_cmp_gt_f32_e64 s15, 0, v27
	v_cndmask_b32_e64 v28, -v26, v26, s15
	v_cndmask_b32_e64 v29, v25, -v25, s15
	v_cmp_eq_f32_e64 s15, 0, v28
	v_cndmask_b32_e64 v29, -1.0, v29, s15
	v_cmp_lt_f32_e64 s15, 0, v29
	v_cndmask_b32_e64 v30, 0, 1, s15
	v_cmp_gt_f32_e64 s15, 0, v28
	v_cndmask_b32_e64 v30, v30, 1, s15
	v_cmp_neq_f32_e64 s15, 0, v52
	v_cndmask_b32_e64 v31, v30, 1, s15
	v_sub_f32_e32 v25, v46, v48
	v_xor_b32_e32 v25, v24, v25
	v_sub_f32_e32 v26, v49, v51
	v_sub_f32_e32 v27, v47, v48
	v_xor_b32_e32 v27, v24, v27
	v_mul_f32_e32 v27, v27, v26
	v_sub_f32_e32 v28, v50, v51
	v_mad_f32 v27, -v28, v25, v27
	v_cmp_gt_f32_e64 s15, 0, v27
	v_cndmask_b32_e64 v28, -v26, v26, s15
	v_cndmask_b32_e64 v29, v25, -v25, s15
	v_cmp_eq_f32_e64 s15, 0, v28
	v_cndmask_b32_e64 v29, -1.0, v29, s15
	v_cmp_lt_f32_e64 s15, 0, v29
	v_cndmask_b32_e64 v30, 0, 1, s15
	v_cmp_gt_f32_e64 s15, 0, v28
	v_cndmask_b32_e64 v30, v30, 1, s15
	v_cmp_neq_f32_e64 s15, 0, v53
	v_cndmask_b32_e64 v32, v30, 1, s15
	v_and_b32_e32 v31, v31, v32
	v_sub_f32_e32 v25, v47, v46
	v_xor_b32_e32 v25, v24, v25
	v_sub_f32_e32 v26, v50, v49
	v_sub_f32_e32 v27, v48, v46
	v_xor_b32_e32 v27, v24, v27
	v_mul_f32_e32 v27, v27, v26
	v_sub_f32_e32 v28, v51, v49
	v_mad_f32 v27, -v28, v25, v27
	v_cmp_gt_f32_e64 s15, 0, v27
	v_cndmask_b32_e64 v28, -v26, v26, s15
	v_cndmask_b32_e64 v29, v25, -v25, s15
	v_cmp_eq_f32_e64 s15, 0, v28
	v_cndmask_b32_e64 v29, -1.0, v29, s15
	v_cmp_lt_f32_e64 s15, 0, v29
	v_cndmask_b32_e64 v30, 0, 1, s15
	v_cmp_gt_f32_e64 s15, 0, v28
	v_cndmask_b32_e64 v30, v30, 1, s15
	v_cmp_neq_f32_e64 s15, 0, v54
	v_cndmask_b32_e64 v32, v30, 1, s15
	v_and_b32_e32 v31, v31, v32
	v_cmp_ne_u32_e64 s15, 0, v31
	s_and_b32 s15, s15, s13
	s_andn2_b32 s13, s13, exec_lo
	s_or_b32 s13, s13, s15
settled:
	s_mov_b32 exec_lo, s14
	v_mul_f32_e32 v24, v56, v55
	v_cmp_neq_f32_e64 s14, 0, v55
	v_cmp_le_f32_e64 s15, 0, v24
	s_and_b32 s13, s13, s14
	s_and_b32 s13, s13, s15
	v_and_b32_e32 v24, 0x80000000, v55
	v_or_b32_e32 v24, 0x7f800000, v24
	v_cndmask_b32_e64 v16, v24, v56, s13
	v_lshrrev_b32_e32 v23, v23, v33
	v_mul_f32_e32 v52, v52, v34
	v_mul_f32_e32 v53, v53, v34
	v_mul_f32_e32 v54, v54, v34
	v_bfe_u32 v25, v23, 0, 2
	v_cmp_eq_u32_e64 s14, 1, v25
	v_cmp_eq_u32_e64 s15, 2, v25
	v_cndmask_b32_e64 v18, v52, v53, s14
	v_cndmask_b32_e64 v18, v18, v54, s15
	v_bfe_u32 v25, v23, 2, 2
	v_cmp_eq_u32_e64 s14, 1, v25
	v_cmp_eq_u32_e64 s15, 2, v25
	v_cndmask_b32_e64 v19, v52, v53, s14
	v_cndmask_b32_e64 v19, v19, v54, s15
	v_mov_b32_e32 v17, v55
	v_cmp_u_f32_e64 s13, v55, v55
	v_cndmask_b32_e64 v16, v16, 0x7f800000, s13
	v_cndmask_b32_e64 v17, v17, 1.0, s13
	v_cndmask_b32_e64 v18, v18, 0, s13
	v_cndmask_b32_e64 v19, v19, 0, s13
done:
	s_mov_b32 exec_lo, s11
	s_cmp_lg_u32 s10, 0
	v_mov_b32_e32 v12, v16
	v_mov_b32_e32 v13, v17
	v_mov_b32_e32 v14, v18
	v_mov_b32_e32 v15, v19
