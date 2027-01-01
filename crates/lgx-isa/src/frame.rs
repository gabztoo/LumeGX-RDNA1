//! The lane contract types (V1-contracts.md): [`Frame`] from lgx-vk to lgx-isa, [`Translated`] back (same names and
//! fields as `lgx_vk::frame`, which re-exports these once both lanes merge), the stage frames' register environments
//! of the probe carriers, and the pixel input layout.
//!
//! Frames: the prologue/epilogue a translated body runs inside is generated from [`SystemRegs`] instruction for
//! instruction as the driver writes it for a carrier of the same interface (`probes/vkprobe/gfx-carrier.txt`).

/// Hardware stage a translated body runs as.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Stage {
    Compute,
    /// NGG primitive shader (`_amdgpu_gs_main`).
    Vertex,
    Pixel,
    Mesh,
    Task,
    Geometry,
}

impl Stage {
    /// The PAL hardware stage key and entry symbol on gfx12.
    pub fn hardware(self) -> (&'static str, &'static str) {
        match self {
            Stage::Compute | Stage::Task => (".cs", "_amdgpu_cs_main"),
            Stage::Vertex | Stage::Mesh | Stage::Geometry => (".gs", "_amdgpu_gs_main"),
            Stage::Pixel => (".ps", "_amdgpu_ps_main"),
        }
    }

    /// First user-data SGPR: merged (NGG) stages keep s0-s7 for system values.
    pub fn user_base(self) -> u8 {
        match self {
            Stage::Vertex | Stage::Mesh | Stage::Geometry => 8,
            _ => 0,
        }
    }
}

/// System inputs of a frame (registers; None where the stage has none). Scalar registers by operand code (ttmp7 is
/// 115, ttmp9 117).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemRegs {
    /// The driver's global table (low dword; the high dword is the PC's high bits): holds the attribute ring V#.
    pub global_table: Option<u8>,
    pub base_vertex: Option<u8>,
    pub base_instance: Option<u8>,
    pub draw_index: Option<u8>,
    /// Vertex: GS_TG_INFO-style SGPR with the subgroup's vertex count (bits 12+9) and primitive count (22+9).
    pub ngg_counts: Option<u8>,
    /// Vertex: merged wave info (wave index in the subgroup in bits 24+4).
    pub ngg_wave_info: Option<u8>,
    /// Vertex: attribute-ring offset SGPR (shifted left 9 by the frame).
    pub attr_ring_offset: Option<u8>,
    /// Vertex: VGPR with the packed primitive export data.
    pub prim_data: Option<u8>,
    /// Vertex: VGPR with the vertex index (before base vertex) and instance index.
    pub vertex_index: Option<u8>,
    pub instance_index: Option<u8>,
    /// Pixel: SGPR that goes to m0 for `ds_param_load` (primitive mask).
    pub prim_mask: Option<u8>,
    /// Pixel: first of the I/J VGPR pairs.
    pub persp_center: Option<u8>,
    pub linear_center: Option<u8>,
    pub pos_xyzw: [Option<u8>; 4],
    pub front_face: Option<u8>,
    /// Mesh: the group number in x's low 16 bits.
    /// Compute: workgroup id SGPRs. y and z naming the same register (ttmp7): y in bits 15:0, z in 31:16.
    pub workgroup_id: [Option<u8>; 3],
    /// Compute: thread id VGPR (gfx12 packs x, y, z in 10-bit fields of v0).
    pub thread_id: Option<u8>,
    /// GPU address of the GFX10 → GFX12 buffer format table (fixed per process, `desc::FORMAT_TABLE_VA`).
    pub format_table: u64,
}

/// The carrier's own code for the stage, which lgx-isa cuts into prologue/epilogue around the body.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FrameTemplate {
    pub code: Vec<u8>,
    /// The driver's disassembly of the stage (VK_AMD_shader_info), when available.
    pub disasm: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub stage: Stage,
    pub wave64: bool,
    /// Card SGPR holding push-constant dword i (console user data dword i is push-constant dword i).
    pub user_sgprs: Vec<u8>,
    pub sys: SystemRegs,
    pub template: FrameTemplate,
    /// Register counts and LDS of the carrier's code (lower bounds for the frame itself).
    pub sgprs: u8,
    pub vgprs: u16,
    pub lds_bytes: u32,
}

/// What the translated code uses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Uses {
    pub image_ops: bool,
    /// Vertex: attribute-ring params written (highest + 1); the carrier must export as many.
    pub attributes: u8,
    /// Pixel: MRTs exported (bit per target).
    pub mrt_mask: u8,
    /// Pixel: MRTs exported packed as fp16 pairs (console `compr`): the carrier's color format must be FP16_ABGR.
    pub mrt_fp16: u8,
    pub depth_export: bool,
    pub pos_export: bool,
    pub prim_export: bool,
    pub lds: bool,
    /// Pixel: highest interpolated attribute + 1.
    pub interp_attrs: u8,
    /// Pixel: attributes interpolated as two halves a channel (bit per attribute). The card takes the differences
    /// between the vertices before the program runs, so the pipeline must say which attributes hold halves.
    pub half_attrs: u32,
    /// Reads of a T#'s mip fields pointed at the card's place for them.
    pub mip_reads: u16,
    /// Highest console user-data dword the program reads + 1 (push-constant dwords the carrier must keep in SGPRs).
    pub user_dwords: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Translated {
    /// gfx1201 machine code, frame included, ending s_endpgm (padding is added by lgx-vk). When the program reads
    /// its own code through the PC, the console code follows at the next 256-byte boundary.
    pub code: Vec<u8>,
    pub sgprs: u8,
    pub vgprs: u16,
    pub lds_bytes: u32,
    pub scratch_bytes: u32,
    pub uses: Uses,
}

/// The console push-constant dword holding the 32-bit address of the vertex fetch table: one 16-byte typed-buffer V#
/// per console vertex input (order of `VsInput`; base, stride and format from the input layout and the bound
/// buffers), read by the inlined fetch. Console user data 1 is not a root parameter of the title's vertex programs.
/// A zero-filled page of title memory the host keeps mapped (2 MiB): a title load through a null address or a null
/// buffer descriptor reads here instead (the console reads zeros there; the card would fault and reset).
pub const ZERO_PAGE_VA: u64 = 0x7F_FFC0_0000;
pub const ZERO_PAGE_LEN: u32 = 2 << 20;

pub const VERTEX_TABLE_DWORD: usize = 1;

/// The GFX10 → GFX12 buffer format table address lgx-vk fills (`desc::FORMAT_TABLE_VA`).
pub const FORMAT_TABLE_VA: u64 = 0x7F_FFF0_0000;

/// VGPR layout of pixel inputs by `SPI_PS_INPUT_ADDR` (persp sample/center/centroid/pull, linear
/// sample/center/centroid, line stipple, pos x/y/z/w, front face, ancillary, sample coverage, fixed pos).
pub struct PsInputs;

impl PsInputs {
    pub const SIZES: [u8; 16] = [2, 2, 2, 3, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1];

    /// First VGPR of input `bit` (None when not enabled) and the total count.
    pub fn layout(addr: u32) -> ([Option<u8>; 16], u8) {
        let mut at = [None; 16];
        let mut next = 0;
        for b in 0..16 {
            if addr >> b & 1 != 0 {
                at[b] = Some(next);
                next += Self::SIZES[b];
            }
        }
        (at, next)
    }

    /// The card VGPR of pixel input `bit` in `sys`, if the carrier has it.
    pub fn card(sys: &SystemRegs, bit: usize) -> Option<u8> {
        match bit {
            1 => sys.persp_center,
            5 => sys.linear_center,
            8..=11 => sys.pos_xyzw[bit - 8],
            12 => sys.front_face,
            _ => None,
        }
    }

    /// The card inputs a carrier needs for a console `SPI_PS_INPUT_ADDR`: the subset the frames can feed
    /// (persp/linear center, pos x-w, front face).
    pub fn carrier_ena(console_addr: u32) -> u32 {
        console_addr & (1 << 1 | 1 << 5 | 0x1F << 8)
    }
}

impl Frame {
    /// The compute carrier of `probes/vkprobe` (`shaders/carrier.comp`, PAL metadata): internal table s0, push
    /// constants from s1, workgroup id after the user SGPRs; thread id packed in v0.
    pub fn carrier_compute(push_dwords: u8) -> Frame {
        let user = 1 + push_dwords;
        Frame {
            stage: Stage::Compute,
            wave64: true,
            user_sgprs: (1..user).collect(),
            sys: SystemRegs {
                global_table: Some(0),
                workgroup_id: [Some(user), Some(user + 1), Some(user + 2)],
                thread_id: Some(0),
                format_table: FORMAT_TABLE_VA,
                ..SystemRegs::default()
            },
            template: FrameTemplate::default(),
            sgprs: user + 4,
            vgprs: 1,
            lds_bytes: 0,
        }
    }

    /// The NGG vertex carrier of `probes/vkprobe` (`shaders/gv.vert`, `gfx-carrier.txt`): counts s2, wave info s3,
    /// attribute ring offset s5, global table s8 (ring V# at +0xb0), push constants from s9, base vertex/instance
    /// after them; primitive data v0, vertex index v3.
    pub fn carrier_vertex(push_dwords: u8) -> Frame {
        let end = 9 + push_dwords;
        Frame {
            stage: Stage::Vertex,
            wave64: true,
            user_sgprs: (9..end).collect(),
            sys: SystemRegs {
                global_table: Some(8),
                base_vertex: Some(end),
                base_instance: Some(end + 1),
                ngg_counts: Some(2),
                ngg_wave_info: Some(3),
                attr_ring_offset: Some(5),
                prim_data: Some(0),
                vertex_index: Some(3),
                format_table: FORMAT_TABLE_VA,
                ..SystemRegs::default()
            },
            template: FrameTemplate::default(),
            sgprs: end + 2,
            vgprs: 5,
            lds_bytes: 0,
        }
    }

    /// The pixel carrier of `probes/vkprobe` (`shaders/gf.frag`): internal table s0, push constants from s1, the
    /// primitive mask after them; perspective-center I/J in v0, v1.
    pub fn carrier_pixel(push_dwords: u8) -> Frame {
        Self::carrier_pixel_inputs(push_dwords, 1 << 1)
    }

    /// The mesh carrier (driver's own program, `out/lgx-ref/mesh-carrier-r9700.txt`): global table s8, push constants
    /// from s9, wave info s3, group number s4, attribute-ring offset s5.
    pub fn carrier_mesh(push_dwords: u8) -> Frame {
        let end = 9 + push_dwords;
        Frame {
            stage: Stage::Mesh,
            wave64: true,
            user_sgprs: (9..end).collect(),
            sys: SystemRegs {
                global_table: Some(8),
                ngg_counts: Some(2),
                ngg_wave_info: Some(3),
                workgroup_id: [Some(4), None, None],
                attr_ring_offset: Some(5),
                format_table: FORMAT_TABLE_VA,
                ..SystemRegs::default()
            },
            template: FrameTemplate::default(),
            sgprs: end,
            vgprs: 1,
            lds_bytes: 0,
        }
    }

    /// A pixel carrier like [`Frame::carrier_pixel`] whose `SPI_PS_INPUT_ENA` is `ena` (bits 1, 5, 8-12; see
    /// [`PsInputs::carrier_ena`]): the input VGPRs are packed in bit order, as the hardware loads them. A carrier
    /// that reads gl_FragCoord / gl_FrontFacing next to one perspective varying has this layout (from the packing
    /// rule, not yet checked on the card).
    pub fn carrier_pixel_inputs(push_dwords: u8, ena: u32) -> Frame {
        let (at, count) = PsInputs::layout(ena);
        let end = 1 + push_dwords;
        Frame {
            stage: Stage::Pixel,
            wave64: true,
            user_sgprs: (1..end).collect(),
            sys: SystemRegs {
                global_table: Some(0),
                prim_mask: Some(end),
                persp_center: at[1],
                linear_center: at[5],
                pos_xyzw: [at[8], at[9], at[10], at[11]],
                front_face: at[12],
                format_table: FORMAT_TABLE_VA,
                ..SystemRegs::default()
            },
            template: FrameTemplate::default(),
            sgprs: end + 1,
            vgprs: u16::from(count.max(1)),
            lds_bytes: 0,
        }
    }
}
