	s_mov_b32 s11, exec_lo
	v_cmp_ge_f32_e64 s14, |v6|, |v7|
	v_lshlrev_b32_e32 v40, 3, v0
	v_alignbit_b32 v41, v1, v0, 29
	v_and_b32_e32 v57, 7, v0
	v_cmp_ge_f32_e64 s15, |v7|, |v8|
	v_cmp_ge_f32_e64 s7, |v6|, |v8|
	v_and_b32_e32 v40, -64, v40
	v_lshrrev_b32_e32 v46, 6, v41
	v_and_b32_e32 v47, 6, v57
	s_andn2_b32 s15, s15, s14
	s_and_b32 s14, s14, s7
	v_cmpx_eq_u32_e32 1, v46
	global_load_dwordx4 v[48:51], v[40:41], off offset:48
	v_cmp_eq_u32_e64 s12, 4, v47
	v_cmp_eq_u32_e64 s8, 4, v57
	v_cmp_eq_u32_e64 s10, 6, v57
	v_cmp_gt_u32_e64 s13, 4, v57
	v_lshlrev_b32_e32 v57, 3, v57
	s_andn2_b32 s9, s12, s8
	s_or_b32 s7, s9, s10
	s_cmp_lg_u32 exec_lo, s11
	s_mov_b32 exec_lo, s12
	global_load_dwordx4 v[16:19], v[40:41], off offset:0
	global_load_dwordx4 v[20:23], v[40:41], off offset:16
	global_load_dwordx4 v[24:27], v[40:41], off offset:32
	v_med3_f32 v42, v9, neg(0x7f7fffff), 0x7f7fffff
	v_med3_f32 v43, v10, neg(0x7f7fffff), 0x7f7fffff
	v_med3_f32 v44, v11, neg(0x7f7fffff), 0x7f7fffff
	s_mov_b32 exec_lo, s7
	global_load_dwordx4 v[28:31], v[40:41], off offset:64
	global_load_dwordx4 v[32:35], v[40:41], off offset:80
	global_load_dwordx4 v[36:39], v[40:41], off offset:96
	v_nop
	s_mov_b32 exec_lo, s13
	s_cbranch_execz asked
	v_bfe_u32 v42, 0x18180c00, v57, 8
	v_bfe_u32 v44, 0x3024240c, v57, 8
	v_bfe_u32 v46, 0x301818, v57, 8
	v_mov_b32_e32 v43, v41
	v_mov_b32_e32 v45, v41
	v_mov_b32_e32 v47, v41
	v_or_b32_e32 v42, v40, v42
	v_or_b32_e32 v44, v40, v44
	v_or_b32_e32 v46, v40, v46
	global_load_dwordx3 v[28:30], v[42:43], off
	global_load_dwordx3 v[31:33], v[44:45], off
	global_load_dwordx3 v[34:36], v[46:47], off
	v_cndmask_b32_e64 v42, v8, v7, s15
	v_cndmask_b32_e64 v43, v6, v8, s15
	v_cndmask_b32_e64 v44, v7, v6, s15
	v_cndmask_b32_e64 v42, v42, v6, s14
	v_cndmask_b32_e64 v43, v43, v7, s14
	v_cndmask_b32_e64 v44, v44, v8, s14
asked:
	s_mov_b32 exec_lo, s11
	s_waitcnt vmcnt(0)
	s_cbranch_scc1 outside
inside:
	v_cndmask_b32_e64 v52, v52, v48, s10
	v_cndmask_b32_e64 v53, v53, v49, s10
	v_cndmask_b32_e64 v54, v54, v51, s10
	s_mov_b32 exec_lo, s9
	s_cbranch_execz halves
	v_sub_f32_e32 v20, v20, v3
	v_sub_f32_e32 v21, v21, v4
	v_sub_f32_e32 v22, v22, v5
	v_sub_f32_e32 v23, v23, v3
	v_sub_f32_e32 v24, v24, v4
	v_sub_f32_e32 v25, v25, v5
	v_sub_f32_e32 v26, v26, v3
	v_sub_f32_e32 v27, v27, v4
	v_sub_f32_e32 v48, v48, v5
	v_sub_f32_e32 v49, v49, v3
	v_sub_f32_e32 v50, v50, v4
	v_sub_f32_e32 v51, v51, v5
halves:
	s_or_b32 exec_lo, s9, s13
	v_sub_f32_e32 v28, v28, v3
	v_sub_f32_e32 v29, v29, v4
	v_sub_f32_e32 v30, v30, v5
	v_sub_f32_e32 v31, v31, v3
	v_sub_f32_e32 v32, v32, v4
	v_sub_f32_e32 v33, v33, v5
	v_sub_f32_e32 v34, v34, v3
	v_sub_f32_e32 v35, v35, v4
	v_sub_f32_e32 v36, v36, v5
	v_sub_f32_e32 v37, v37, v3
	v_sub_f32_e32 v38, v38, v4
	v_sub_f32_e32 v39, v39, v5
	s_mov_b32 exec_lo, s8
	s_cbranch_execz boxes
	v_fma_mix_f32 v39, v51, 1.0, -v5 op_sel:[1,0,0] op_sel_hi:[1,0,0]
	v_fma_mix_f32 v38, v51, 1.0, -v4 op_sel:[0,0,0] op_sel_hi:[1,0,0]
	v_fma_mix_f32 v37, v50, 1.0, -v3 op_sel:[1,0,0] op_sel_hi:[1,0,0]
	v_fma_mix_f32 v36, v50, 1.0, -v5 op_sel:[0,0,0] op_sel_hi:[1,0,0]
	v_fma_mix_f32 v35, v49, 1.0, -v4 op_sel:[1,0,0] op_sel_hi:[1,0,0]
	v_fma_mix_f32 v34, v49, 1.0, -v3 op_sel:[0,0,0] op_sel_hi:[1,0,0]
	v_fma_mix_f32 v33, v48, 1.0, -v5 op_sel:[1,0,0] op_sel_hi:[1,0,0]
	v_fma_mix_f32 v32, v48, 1.0, -v4 op_sel:[0,0,0] op_sel_hi:[1,0,0]
	v_fma_mix_f32 v31, v27, 1.0, -v3 op_sel:[1,0,0] op_sel_hi:[1,0,0]
	v_fma_mix_f32 v30, v27, 1.0, -v5 op_sel:[0,0,0] op_sel_hi:[1,0,0]
	v_fma_mix_f32 v29, v26, 1.0, -v4 op_sel:[1,0,0] op_sel_hi:[1,0,0]
	v_fma_mix_f32 v28, v26, 1.0, -v3 op_sel:[0,0,0] op_sel_hi:[1,0,0]
	v_fma_mix_f32 v51, v25, 1.0, -v5 op_sel:[1,0,0] op_sel_hi:[1,0,0]
	v_fma_mix_f32 v50, v25, 1.0, -v4 op_sel:[0,0,0] op_sel_hi:[1,0,0]
	v_fma_mix_f32 v49, v24, 1.0, -v3 op_sel:[1,0,0] op_sel_hi:[1,0,0]
	v_fma_mix_f32 v48, v24, 1.0, -v5 op_sel:[0,0,0] op_sel_hi:[1,0,0]
	v_fma_mix_f32 v27, v23, 1.0, -v4 op_sel:[1,0,0] op_sel_hi:[1,0,0]
	v_fma_mix_f32 v26, v23, 1.0, -v3 op_sel:[0,0,0] op_sel_hi:[1,0,0]
	v_fma_mix_f32 v25, v22, 1.0, -v5 op_sel:[1,0,0] op_sel_hi:[1,0,0]
	v_fma_mix_f32 v24, v22, 1.0, -v4 op_sel:[0,0,0] op_sel_hi:[1,0,0]
	v_fma_mix_f32 v23, v21, 1.0, -v3 op_sel:[1,0,0] op_sel_hi:[1,0,0]
	v_fma_mix_f32 v22, v21, 1.0, -v5 op_sel:[0,0,0] op_sel_hi:[1,0,0]
	v_fma_mix_f32 v21, v20, 1.0, -v4 op_sel:[1,0,0] op_sel_hi:[1,0,0]
	v_fma_mix_f32 v20, v20, 1.0, -v3 op_sel:[0,0,0] op_sel_hi:[1,0,0]
boxes:
	s_mov_b32 exec_lo, s12
	s_cbranch_execz triangles
	v_mul_f32_e32 v20, v20, v42
	v_mul_f32_e32 v21, v21, v43
	v_mul_f32_e32 v22, v22, v44
	v_mul_f32_e32 v23, v23, v42
	v_mul_f32_e32 v24, v24, v43
	v_mul_f32_e32 v25, v25, v44
	v_mul_f32_e32 v26, v26, v42
	v_mul_f32_e32 v27, v27, v43
	v_mul_f32_e32 v48, v48, v44
	v_mul_f32_e32 v49, v49, v42
	v_mul_f32_e32 v50, v50, v43
	v_mul_f32_e32 v51, v51, v44
	v_mul_f32_e32 v28, v28, v42
	v_mul_f32_e32 v29, v29, v43
	v_mul_f32_e32 v30, v30, v44
	v_mul_f32_e32 v31, v31, v42
	v_mul_f32_e32 v32, v32, v43
	v_mul_f32_e32 v33, v33, v44
	v_mul_f32_e32 v34, v34, v42
	v_mul_f32_e32 v35, v35, v43
	v_mul_f32_e32 v36, v36, v44
	v_mul_f32_e32 v37, v37, v42
	v_mul_f32_e32 v38, v38, v43
	v_mul_f32_e32 v39, v39, v44
	v_min_f32_e32 v40, v20, v23
	v_max_f32_e32 v23, v20, v23
	v_min_f32_e32 v20, v21, v24
	v_max_f32_e32 v24, v21, v24
	v_min_f32_e32 v21, v22, v25
	v_max_f32_e32 v25, v22, v25
	v_min_f32_e32 v22, v26, v49
	v_max_f32_e32 v49, v26, v49
	v_min_f32_e32 v26, v27, v50
	v_max_f32_e32 v50, v27, v50
	v_min_f32_e32 v27, v48, v51
	v_max_f32_e32 v51, v48, v51
	v_min_f32_e32 v48, v28, v31
	v_max_f32_e32 v31, v28, v31
	v_min_f32_e32 v28, v29, v32
	v_max_f32_e32 v32, v29, v32
	v_min_f32_e32 v29, v30, v33
	v_max_f32_e32 v33, v30, v33
	v_min_f32_e32 v30, v34, v37
	v_max_f32_e32 v37, v34, v37
	v_min_f32_e32 v34, v35, v38
	v_max_f32_e32 v38, v35, v38
	v_min_f32_e32 v35, v36, v39
	v_max_f32_e32 v39, v36, v39
	v_max3_f32 v40, v40, v20, v21
	v_max3_f32 v22, v22, v26, v27
	v_max3_f32 v48, v48, v28, v29
	v_max3_f32 v30, v30, v34, v35
	v_min3_f32 v23, v23, v24, v25
	v_min3_f32 v49, v49, v50, v51
	v_min3_f32 v31, v31, v32, v33
	v_min3_f32 v37, v37, v38, v39
	v_max_f32_e32 v40, 0, v40
	v_max_f32_e32 v22, 0, v22
	v_max_f32_e32 v48, 0, v48
	v_max_f32_e32 v30, 0, v30
	v_med3_f32 v23, v23, -1.0, v2
	v_med3_f32 v49, v49, -1.0, v2
	v_med3_f32 v31, v31, -1.0, v2
	v_med3_f32 v37, v37, -1.0, v2
	v_add_f32_e32 v23, v16, v23
	v_add_f32_e32 v49, v17, v49
	v_add_f32_e32 v31, v18, v31
	v_add_f32_e32 v37, v19, v37
	v_cmp_le_f32_e64 s7, v40, v23
	v_cmp_le_f32_e64 s8, v22, v49
	v_cmp_le_f32_e64 s9, v48, v31
	v_cmp_le_f32_e64 s10, v30, v37
	v_cndmask_b32_e64 v40, -1, v40, s7
	v_cndmask_b32_e64 v22, -1, v22, s8
	v_cndmask_b32_e64 v48, -1, v48, s9
	v_cndmask_b32_e64 v30, -1, v30, s10
	v_cndmask_b32_e64 v16, -1, v16, s7
	v_cndmask_b32_e64 v17, -1, v17, s8
	v_cndmask_b32_e64 v18, -1, v18, s9
	v_cndmask_b32_e64 v19, -1, v19, s10
	v_cmp_lt_u32_e64 s7, v48, v40
	v_cmp_lt_u32_e64 s8, v30, v22
	v_min_u32_e32 v23, v40, v48
	v_max_u32_e32 v49, v40, v48
	v_min_u32_e32 v31, v22, v30
	v_max_u32_e32 v37, v22, v30
	v_cndmask_b32_e64 v20, v16, v18, s7
	v_cndmask_b32_e64 v26, v18, v16, s7
	v_cndmask_b32_e64 v28, v17, v19, s8
	v_cndmask_b32_e64 v34, v19, v17, s8
	v_cmp_lt_u32_e64 s7, v31, v23
	v_cmp_lt_u32_e64 s8, v37, v49
	v_max_u32_e32 v16, v23, v31
	v_min_u32_e32 v18, v49, v37
	v_cndmask_b32_e64 v12, v20, v28, s7
	v_cndmask_b32_e64 v40, v28, v20, s7
	v_cndmask_b32_e64 v48, v26, v34, s8
	v_cndmask_b32_e64 v15, v34, v26, s8
	v_cmp_lt_u32_e64 s7, v18, v16
	v_cndmask_b32_e64 v13, v40, v48, s7
	v_cndmask_b32_e64 v14, v48, v40, s7
triangles:
	s_mov_b32 exec_lo, s13
	s_cbranch_execz done
	v_cndmask_b32_e64 v16, v30, v29, s15
	v_cndmask_b32_e64 v17, v28, v30, s15
	v_cndmask_b32_e64 v18, v29, v28, s15
	v_cndmask_b32_e64 v19, v33, v32, s15
	v_cndmask_b32_e64 v20, v31, v33, s15
	v_cndmask_b32_e64 v21, v32, v31, s15
	v_cndmask_b32_e64 v22, v36, v35, s15
	v_cndmask_b32_e64 v23, v34, v36, s15
	v_cndmask_b32_e64 v24, v35, v34, s15
	v_cndmask_b32_e64 v16, v16, v28, s14
	v_cndmask_b32_e64 v17, v17, v29, s14
	v_cndmask_b32_e64 v18, v18, v30, s14
	v_cndmask_b32_e64 v19, v19, v31, s14
	v_cndmask_b32_e64 v20, v20, v32, s14
	v_cndmask_b32_e64 v21, v21, v33, s14
	v_cndmask_b32_e64 v22, v22, v34, s14
	v_cndmask_b32_e64 v23, v23, v35, s14
	v_cndmask_b32_e64 v24, v24, v36, s14
	v_mul_f32_e32 v28, v17, v42
	v_mul_f32_e32 v31, v18, v42
	v_mul_f32_e32 v29, v20, v42
	v_mul_f32_e32 v32, v21, v42
	v_mul_f32_e32 v30, v23, v42
	v_mul_f32_e32 v33, v24, v42
	v_mad_f32 v28, -v43, v16, v28
	v_mad_f32 v31, -v44, v16, v31
	v_mad_f32 v29, -v43, v19, v29
	v_mad_f32 v32, -v44, v19, v32
	v_mad_f32 v30, -v43, v22, v30
	v_mad_f32 v33, -v44, v22, v33
	v_mul_f32_e32 v34, v30, v32
	v_mul_f32_e32 v35, v28, v33
	v_mul_f32_e32 v36, v29, v31
	v_lshrrev_b32_e32 v41, v57, v51
	s_mov_b32 s8, 0x7f800000
	v_mad_f32 v34, -v33, v29, v34
	v_mad_f32 v35, -v31, v30, v35
	v_mad_f32 v36, -v32, v28, v36
	v_bfe_u32 v40, v41, 0, 2
	v_bfe_u32 v41, v41, 2, 2
	v_mul_f32_e32 v38, v34, v16
	v_add_f32_e32 v37, v34, v35
	v_min3_f32 v45, v34, v35, v36
	v_max3_f32 v46, v34, v35, v36
	v_min3_f32 v47, |v34|, |v35|, |v36|
	v_mad_f32 v38, v35, v19, v38
	v_add_f32_e32 v37, v37, v36
	v_cmp_gt_f32_e64 s14, 0, v45
	v_cmp_lt_f32_e64 s15, 0, v46
	v_cmp_eq_f32_e64 s7, 0, v47
	v_mad_f32 v38, v36, v22, v38
	v_mul_f32_e32 v37, v37, v42
	s_nand_b32 s14, s14, s15
	s_cmp_lg_u32 s7, 0
	s_cbranch_scc1 edge
settled:
	v_mul_f32_e32 v45, v38, v37
	v_bfi_b32 v46, 0x7fffffff, s8, v37
	v_cmp_neq_f32_e64 s15, 0, v37
	v_cmp_le_f32_e64 s7, 0, v45
	s_and_b32 s14, s14, s15
	s_and_b32 s14, s14, s7
	v_cndmask_b32_e64 v12, v46, v38, s14
	v_cmp_u_f32_e64 s7, v37, v37
	v_cndmask_b32_e64 v13, v37, 1.0, s7
	s_and_b32 exec_lo, exec_lo, s14
	s_cbranch_execz done
	v_mul_f32_e32 v34, v34, v42
	v_mul_f32_e32 v35, v35, v42
	v_mul_f32_e32 v36, v36, v42
	v_cmp_eq_u32_e64 s14, 1, v40
	v_cmp_eq_u32_e64 s15, 1, v41
	v_cmp_eq_u32_e64 s8, 2, v40
	v_cmp_eq_u32_e64 s7, 2, v41
	v_cndmask_b32_e64 v14, v34, v35, s14
	v_cndmask_b32_e64 v15, v34, v35, s15
	v_cndmask_b32_e64 v14, v14, v36, s8
	v_cndmask_b32_e64 v15, v15, v36, s7
done:
	s_mov_b32 exec_lo, s11
	s_branch end
outside:
	v_lshrrev_b32_e32 v46, 6, v41
	v_cmpx_ne_u32_e32 1, v46
	v_mov_b32_e32 v12, -1
	v_mov_b32_e32 v13, -1
	v_mov_b32_e32 v14, -1
	v_mov_b32_e32 v15, -1
	v_mov_b32_e32 v48, 0
	v_mov_b32_e32 v49, 0
	v_mov_b32_e32 v50, 0
	v_mov_b32_e32 v51, 0
	v_mov_b32_e32 v28, 0
	v_mov_b32_e32 v29, 0
	v_mov_b32_e32 v30, 0
	v_mov_b32_e32 v31, 0
	v_mov_b32_e32 v32, 0
	v_mov_b32_e32 v33, 0
	v_mov_b32_e32 v34, 0
	v_mov_b32_e32 v35, 0
	v_mov_b32_e32 v36, 0
	v_mov_b32_e32 v37, 0
	v_mov_b32_e32 v38, 0
	v_mov_b32_e32 v39, 0
	s_mov_b32 exec_lo, s11
	s_branch inside
edge:
	s_and_b32 exec_lo, exec_lo, s7
	v_and_b32_e32 v45, 0x80000000, v42
	v_sub_f32_e32 v46, v30, v29
	v_xor_b32_e32 v46, v45, v46
	v_sub_f32_e32 v47, v33, v32
	v_sub_f32_e32 v26, v28, v29
	v_xor_b32_e32 v26, v45, v26
	v_mul_f32_e32 v26, v26, v47
	v_sub_f32_e32 v27, v31, v32
	v_mad_f32 v26, -v27, v46, v26
	v_cmp_gt_f32_e64 s15, 0, v26
	v_cndmask_b32_e64 v27, -v47, v47, s15
	v_cndmask_b32_e64 v39, v46, -v46, s15
	v_cmp_eq_f32_e64 s15, 0, v27
	v_cndmask_b32_e64 v39, -1.0, v39, s15
	v_cmp_lt_f32_e64 s15, 0, v39
	v_cndmask_b32_e64 v56, 0, 1, s15
	v_cmp_gt_f32_e64 s15, 0, v27
	v_cndmask_b32_e64 v56, v56, 1, s15
	v_cmp_neq_f32_e64 s15, 0, v34
	v_cndmask_b32_e64 v55, v56, 1, s15
	v_sub_f32_e32 v46, v28, v30
	v_xor_b32_e32 v46, v45, v46
	v_sub_f32_e32 v47, v31, v33
	v_sub_f32_e32 v26, v29, v30
	v_xor_b32_e32 v26, v45, v26
	v_mul_f32_e32 v26, v26, v47
	v_sub_f32_e32 v27, v32, v33
	v_mad_f32 v26, -v27, v46, v26
	v_cmp_gt_f32_e64 s15, 0, v26
	v_cndmask_b32_e64 v27, -v47, v47, s15
	v_cndmask_b32_e64 v39, v46, -v46, s15
	v_cmp_eq_f32_e64 s15, 0, v27
	v_cndmask_b32_e64 v39, -1.0, v39, s15
	v_cmp_lt_f32_e64 s15, 0, v39
	v_cndmask_b32_e64 v56, 0, 1, s15
	v_cmp_gt_f32_e64 s15, 0, v27
	v_cndmask_b32_e64 v56, v56, 1, s15
	v_cmp_neq_f32_e64 s15, 0, v35
	v_cndmask_b32_e64 v56, v56, 1, s15
	v_and_b32_e32 v55, v55, v56
	v_sub_f32_e32 v46, v29, v28
	v_xor_b32_e32 v46, v45, v46
	v_sub_f32_e32 v47, v32, v31
	v_sub_f32_e32 v26, v30, v28
	v_xor_b32_e32 v26, v45, v26
	v_mul_f32_e32 v26, v26, v47
	v_sub_f32_e32 v27, v33, v31
	v_mad_f32 v26, -v27, v46, v26
	v_cmp_gt_f32_e64 s15, 0, v26
	v_cndmask_b32_e64 v27, -v47, v47, s15
	v_cndmask_b32_e64 v39, v46, -v46, s15
	v_cmp_eq_f32_e64 s15, 0, v27
	v_cndmask_b32_e64 v39, -1.0, v39, s15
	v_cmp_lt_f32_e64 s15, 0, v39
	v_cndmask_b32_e64 v56, 0, 1, s15
	v_cmp_gt_f32_e64 s15, 0, v27
	v_cndmask_b32_e64 v56, v56, 1, s15
	v_cmp_neq_f32_e64 s15, 0, v36
	v_cndmask_b32_e64 v56, v56, 1, s15
	v_and_b32_e32 v55, v55, v56
	v_cmp_ne_u32_e64 s15, 0, v55
	s_and_b32 s15, s15, s14
	s_andn2_b32 s14, s14, exec_lo
	s_or_b32 s14, s14, s15
	s_mov_b32 exec_lo, s13
	s_branch settled
end:
