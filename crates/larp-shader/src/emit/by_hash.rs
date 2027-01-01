//! Rules for single programs, keyed by hash: what the general forms cannot give a program, and
//! what in its console code justifies the exception. The title is never updated, so a program's
//! code never changes and a rule here is for good. A rule belongs here when only that program
//! needs it; what many programs need is a rule of the translation itself.
//!
//! Three kinds of rule, each with the key available where it is consulted:
//!
//! - Replaced code ([`CODE`]): a stretch of the program's GFX10 code is swapped for other
//!   GFX10 code before the program is decoded (a program may have several such stretches),
//!   on a host of 32-lane waves or on every host as the rule says ([`replace_code`],
//!   consulted from [`crate::native::NativeProgram::patched_code`], which every translation
//!   path builds its IR from). What follows – IR, structurisation, lowering – then treats the
//!   program like any other. The key is the length and FNV-1a of the code, the only bytes
//!   that path holds.
//! - Lowering rules ([`Rules`], [`TABLE`]): what the lowering does differently for the
//!   program ([`rules`], entered in `emit` for every form tried). The key is the first 8
//!   bytes of the BLAKE3 hash of the container's `DXIL` part (the console code and its stage
//!   data): the 16 hex digits whose first 8 the `translate` tool prints as `~code` beside a
//!   container's `#hash`.
//!
//! - Rules by the program's own hash ([`Rule`], [`WHOLE`], [`IDLE_LDS_READS`], and the
//!   lowering lists [`ALIKE`], [`HALF_WAVE_LDS`], [`BATCHED_LANE_READS`], [`COUNTED_VIEWS`],
//!   [`CHOSEN_SAMPLERS`], [`OWN_BARRIERS`], [`ORDERED_VIEWS`], [`EXCHANGED_ADDS`],
//!   [`CUBE_ARRAYS`], [`LEGACY_ZERO`], [`KEPT_LOOPS`], [`STATED_WAVE64`], [`FIRE_LISTS`], [`STRIPPED_GONE`]): a
//!   form chosen for the program in `emit`, or a lowering detail ([`rule`], [`idle_lds_reads`],
//!   [`lowering`], [`stripped_gone`]: the lists' analyses are general, the lists say for which
//!   programs they are on). The key is the hash a program is known by ([`hash`]): the first 16 hex digits of the BLAKE3 of
//!   its container, which the saved shaders, the logs and the crash reports name it with.
//!
//! Containers that differ only around the code share either of the first two keys, so such a
//! rule holds for each of them; a rule of the third kind is for the one container.

use crate::dxbc::{Container, FourCC};
use crate::ir::Reg;

/// A stretch of one program's code replaced by other code.
pub(crate) struct Code {
    /// The key: the length in bytes and the FNV-1a (64-bit) of the program's GFX10 code as
    /// stored, which is what is replaced. (Containers that differ only around the code share a
    /// rule.)
    pub len: usize,
    pub fnv: u64,
    /// The bytes replaced, `from..to`: `words`, then `s_nop` up to `to`.
    pub from: usize,
    pub to: usize,
    pub words: &'static [u32],
    /// Whether the rule holds on every host, or only on one of 32-lane waves (code that has
    /// no form there; a host with the console's waves runs the title's code as it is).
    pub every_host: bool,
}

/// The table.
pub(crate) const CODE: &[Code] = include!("by_hash/code.rs");

/// Those that hold only where our rays' hits are lit by the title's programs (`LARP_SWRT_LIGHT=title`): without it these programs
/// are the title's to the byte, and keep the translations they had.
const TITLE_LIGHT_CODE: &[Code] = include!("by_hash/title_light.rs");

/// Those for our rays' ends in the title's world probes (`LARP_SWRT_WORLD=1` with it).
const TITLE_WORLD_CODE: &[Code] = include!("by_hash/title_world.rs");

/// Whether they hold: the host says it once, before anything is translated ([`set_title_light`]). Bit 0 the first, bit 1 the second.
static TITLE_LIGHT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// The title's programs light our rays' hits in this run, and (`world`) those rays end in its world probes.
pub fn set_title_light(light: bool, world: bool) {
    TITLE_LIGHT.store(u8::from(light) | u8::from(light && world) << 1, std::sync::atomic::Ordering::Release);
}
fn titles_of(said: u8) -> [&'static [Code]; 2] {
    [if said & 1 != 0 { TITLE_LIGHT_CODE } else { &[] }, if said & 2 != 0 { TITLE_WORLD_CODE } else { &[] }]
}

/// The replacement of CS_DefragHeap_ComputeRelocations' scan (0xcc..0x5dc), for the two builds
/// of the program in [`CODE`]: see the comment of the first.
const DEFRAG_SCAN: &[u32] = include!("by_hash/defrag_scan.rs");

const S_NOP: u32 = 0xBF80_0000;

/// The rules of [`CODE`] for a program's GFX10 code as stored, on this host, in the table's
/// order: a program may have several, each a stretch of its own.
fn code_rules(code: &[u8]) -> impl Iterator<Item = &'static Code> {
    code_rules_of((code.len(), code_key(code)))
}

/// [`code_rules`] of the code whose length and key are `(len, fnv)`.
fn code_rules_of((len, fnv): (usize, u64)) -> impl Iterator<Item = &'static Code> {
    let [titles, world] = titles_of(TITLE_LIGHT.load(std::sync::atomic::Ordering::Acquire));
    CODE.iter()
        .chain(titles)
        .chain(world)
        .filter(|r| r.every_host || super::host_uses_wave32())
        .filter(move |r| r.len == len && r.fnv == fnv)
}

/// The sun cascades' min/max pyramid (`CS_MinMaxGenerateMipMaps`, 52a86f2c41d1882b). It reads
/// level 3 of its input with eight point samples at texel edges, each coordinate an integer
/// times the reciprocal of the level's size; on the RX 5700 XT the product can land a hair
/// short of the edge, and the sample reads the texel before it (80x320: 103 of 400 places of
/// level 3; 160x640: 495 of 1600). The console reads the texel the integer names.
pub const CASCADE_POINT_HASH: u64 = 0x52a8_6f2c_41d1_882b;

/// `LARP_CASCADE_POINT` (default on; `0` or `off`: the title's coordinates): the program's
/// point samples at a whole level move by 1/512 of a texel of the level sampled, toward the
/// texel the coordinate's integer names (`Lower::point_rounded`).
pub fn cascade_point() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let v = std::env::var("LARP_CASCADE_POINT").unwrap_or_default();
        let v = v.trim();
        !(v == "0" || v.eq_ignore_ascii_case("off"))
    })
}

/// Whether the program of hash `h` has its point samples moved ([`cascade_point`]).
pub(super) fn point_rounded_of(h: u64) -> bool {
    h == CASCADE_POINT_HASH && cascade_point()
}

thread_local! {
    /// See [`with_own_hits`].
    static OWN_HITS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` with the program of [`OWN_HITS_CODE`] taking its rays' starts, ways and hits from records of ours
/// ([`super::translate_own_hits`]).
pub(super) fn with_own_hits<R>(f: impl FnOnce() -> R) -> R {
    crate::setting::with(&OWN_HITS, true, f)
}

/// Whether `code` is the program [`with_own_hits`] is for.
pub(super) fn takes_own_hits(code: &[u8]) -> bool {
    OWN_HITS_CODE.iter().any(|r| r.len == code.len() && r.fnv == code_key(code))
}

/// The program that lights the hits of the title's irradiance cache (`CS_IrradianceCache_Shade`, a53a7977fe762268), so
/// that it lights any ray's hit: see the entries.
const OWN_HITS_CODE: &[Code] = include!("by_hash/own_hits.rs");

/// Those that hold only with [`super::parts::Part::RoomCells`] on for the program.
pub(super) const ROOM_CELLS: u64 = 0x39f0_e9ae_b156_a61c;
pub(super) const ROOM_CELLS_CODE: &[Code] = include!("by_hash/room_cells.rs");

/// The same question in CS_ScreenProbes_ActivateProbes, for [`read_room_cells_together`] and a Vulkan target alone.
const PROBE_CELLS_CODE: &[Code] = include!("by_hash/probe_cells.rs");

/// [`ROOM_CELLS_CODE`] and [`PROBE_CELLS_CODE`] put in `code` (a program's GFX10 code as stored), for a translator that is not this one; false where it is
/// not the program they are for.
pub fn read_room_cells_together(code: &mut [u8]) -> bool {
    let rules = || ROOM_CELLS_CODE.iter().chain(PROBE_CELLS_CODE);
    if rules().all(|r| r.len != code.len()) {
        return false;
    }
    let key = (code.len(), code_key(code));
    let mut any = false;
    for rule in ROOM_CELLS_CODE.iter().chain(PROBE_CELLS_CODE).filter(|r| (r.len, r.fnv) == key) {
        put(rule, code);
        any = true;
    }
    any
}

fn put(rule: &Code, code: &mut [u8]) {
    let words = rule.words.iter().copied().chain(std::iter::repeat(S_NOP));
    for (at, word) in (rule.from..rule.to).step_by(4).zip(words) {
        code[at..at + 4].copy_from_slice(&word.to_le_bytes());
    }
}

mod cheaper;
pub use cheaper::{Cheaper, cheaper_light};

/// Those that hold only with [`super::parts::Part::GatherHalf`]: the two forms of CS_FinalGather in use.
pub(super) const GATHER_HALF: &[u64] = &[0x2dc3_64df_5d32_78b8, 0x940c_2635_dc13_12f4];
pub(super) const GATHER_HALF_CODE: &[Code] = include!("by_hash/gather_half.rs");

/// Those that hold only with [`super::parts::Part::NearRays`]: the programs that send the rays of soft light.
pub(super) const NEAR_RAYS: &[u64] = &[0x3592_426e_3e91_42d8, 0x36f0_4a4e_d0ad_1d9b, 0xb58e_b3ca_6ee4_6427, 0xf22a_76fc_b967_ee59];
pub(super) const NEAR_RAYS_CODE: &[Code] = include!("by_hash/near_rays.rs");
/// `s_mov_b32 exec_lo, 0`, in place of a compare that says which lanes go on.
const NO_LANE: &[u32] = &[0xBEFE_0380];

/// The one that holds only with [`super::parts::Part::LampHold`]: CS_ScreenProbes_RadianceSpatialFilter.
pub(super) const LAMP_HOLD: u64 = 0x8cb2_7ccf_2d50_c606;
pub(super) const LAMP_HOLD_CODE: &[Code] = include!("by_hash/lamp_hold.rs");

/// A program that walks the title's ray structures, and where each of its walks holds the count of its steps against the title's
/// limit of 65,535.
#[derive(Debug)]
struct RaySteps {
    hash: u64,
    len: usize,
    fnv: u64,
    /// Whether its rays are the reflections'.
    reflections: bool,
    /// Each check: where, the title's word there, the register of the count.
    checks: &'static [(usize, u32, u8)],
    /// Where a ray's count, copied, is held against the limit once more behind the walks: the title takes a ray that was cut
    /// short for one that met something where it stood.
    cut: &'static [(usize, u32)],
}

const RAY_STEPS: &[RaySteps] = include!("by_hash/ray_steps.rs");

/// A program that walks the title's ray structures and reads the node it has just tested once more, by address.
#[derive(Debug)]
struct NodeLoads {
    hash: u64,
    /// Of each walk: where its test is, the load of the node's last 16 bytes, the first and last load of an instance's matrix.
    walks: &'static [(usize, usize, usize, usize)],
}

const NODE_LOADS: &[NodeLoads] = include!("by_hash/node_once.rs");

/// The loads by address of the program being emitted that read again what the node test at the code's byte `test` has read,
/// where they need not ([`super::lower::node_once`]): the one of the node's last 16 bytes, and from where to where those of an
/// instance's bytes 64 to 111.
pub(super) fn node_loads(test: usize) -> Option<(usize, std::ops::RangeInclusive<usize>)> {
    let h = current_hash();
    if !super::lower::node_once(h) {
        return None;
    }
    let walks = NODE_LOADS.iter().find(|e| e.hash == h)?.walks;
    walks.iter().find(|w| w.0 == test).map(|w| (w.1, w.2..=w.3))
}

/// Whether the program of hash `h` reads a node it has tested once more.
pub(super) fn reads_nodes_again(h: u64) -> bool {
    NODE_LOADS.iter().any(|e| e.hash == h)
}

/// Programs that walk the title's ray structures and load nothing but those by address; how many loads each has.
const TREE_LOADS: &[(u64, usize)] = include!("by_hash/tree_loads.rs");

/// As [`TREE_LOADS`], proven the same way and not yet seen in play: CS_RaytraceShadows_Mixed, the reflections' shadows.
const TREE_LOADS_ASKED: &[(u64, usize)] = &[(0x0873_f80d_d84a_3c5c, 50)];

/// Whether the program of hash `h` is one of [`TREE_LOADS`], or, with `asked`, of [`TREE_LOADS_ASKED`].
pub(super) fn loads_trees_only(h: u64, asked: bool) -> bool {
    TREE_LOADS.iter().chain(if asked { TREE_LOADS_ASKED } else { &[] }).any(|e| e.0 == h)
}

/// `LARP_REFLECTION_STEPS`, for the reflections' rays alone: after how many steps a walk through the title's ray
/// structures ends, in place of the title's 65,535: as the title ends one there. A pass of few rays lasts as long as its longest
/// walk. 0, the title's limit, where it is not set or no number; 64 at most, what a check has room for ([`RaySteps::behind`]).
fn ray_steps(reflections: bool) -> u32 {
    static ASKED: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    if reflections { *ASKED.get_or_init(|| ray_steps_of(std::env::var("LARP_REFLECTION_STEPS").ok().as_deref())) } else { 0 }
}

fn ray_steps_of(value: Option<&str>) -> u32 {
    value.and_then(|v| v.trim().parse::<u32>().ok()).filter(|v| *v > 0).map_or(0, |v| v.clamp(16, 64))
}

impl RaySteps {
    /// The check in place of `title`, a compare of the count in `s<count>` with the limit, in whichever of the title's forms:
    /// the same answer for the limit `most`.
    fn check(title: u32, count: u8, most: u32) -> Option<u32> {
        let below = match title >> 16 {
            // count < 0xffff; limit > count; count != -1
            w if w >> 7 == 0xB680 >> 7 => true,
            0xBF08 | 0xBF07 => true,
            // count > 0xfffe; limit <= count; count == -1
            w if w >> 7 == 0xB580 >> 7 => false,
            0xBF0B | 0xBF06 => false,
            _ => return None,
        };
        // s_cmpk_lt_u32, s_cmpk_ge_u32
        Some(if below { 0xB680_0000 } else { 0xB600_0000 } | u32::from(count) << 16 | most)
    }

    /// The words in place of `title` and the one behind it, a compare of a copied count with the limit: the literal 0xfffe below
    /// it, or the limit in a register at most it.
    fn behind(title: u32, next: u32, most: u32) -> Option<[u32; 2]> {
        match (title >> 17, title & 0x1FF) {
            (0x3EC1, 0xFF) if next == 0xFFFE => Some([title, most - 1]),
            // (128 on: the whole numbers from 0 to 64)
            (0x3EC3, 0..=105) if most <= 64 => Some([title & !0x1FF | 128 + most, next]),
            _ => None,
        }
    }

    fn put(&self, code: &mut [u8], most: u32) {
        let word = |code: &[u8], at: usize| u32::from_le_bytes([code[at], code[at + 1], code[at + 2], code[at + 3]]);
        for &(at, title) in self.cut {
            let words = if word(code, at) == title { Self::behind(title, word(code, at + 4), most) } else { None };
            for (k, w) in words.into_iter().flatten().enumerate() {
                code[at + 4 * k..][..4].copy_from_slice(&w.to_le_bytes());
            }
        }
        for &(at, title, count) in self.checks {
            if let Some(word) = Self::check(title, count, most).filter(|_| code[at..at + 4] == title.to_le_bytes()) {
                code[at..at + 4].copy_from_slice(&word.to_le_bytes());
            }
        }
    }
}

/// Where a program of the fog and cloud march (`CS_Gather_Classified_*`) settles the length of its next step.
#[derive(Debug)]
struct FogStep {
    hash: u64,
    len: usize,
    fnv: u64,
    at: usize,
    step: u8,
    distance: u8,
}

const FOG_STEPS: &[FogStep] = include!("by_hash/fog_steps.rs");

/// The title's least step, 0.1, by its bits.
pub(super) const FOG_LEAST_STEP: u32 = 0x3dcc_cccd;

/// Whether the instruction at `offset` of the program being translated is a step made longer ([`FogStep::longer`]).
pub(super) fn fog_step_at(offset: usize) -> bool {
    fog_steps() != 0 && FOG_STEPS.iter().any(|e| e.at == offset && e.hash == current_hash())
}

/// `LARP_FOG_STEPS`: by how many thousandths of the distance walked each step of the fog and cloud march is longer; 0, the
/// title's own steps, where it is not set or no number. In dense haze the title's march goes on in steps of some metres to
/// the horizon, thousands of them from a place inside a fog volume that fills the picture.
pub fn fog_steps() -> u32 {
    #[cfg(feature = "spirv")]
    if let Some(t) = super::vulkan::target() {
        return t.cheaper.fog_steps;
    }
    static ASKED: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| fog_steps_of(std::env::var("LARP_FOG_STEPS").ok().as_deref()))
}

fn fog_steps_of(value: Option<&str>) -> u32 {
    value.and_then(|v| v.trim().parse::<u32>().ok()).map_or(0, |v| v.min(500))
}

impl FogStep {
    /// `v_max_f32 vS, 0.1, vS`, the title's.
    fn title(&self) -> [u32; 2] {
        let s = u32::from(self.step);
        [0x10 << 25 | s << 17 | s << 9 | 0xff, FOG_LEAST_STEP]
    }

    /// `v_fmamk_f32 vS, vD, k, vS`: the step and k times the distance walked. The lowering keeps the title's 0.1 there
    /// ([`fog_step_at`]), for the step comes to nothing or less where the map of the next occupied slice is empty, and there
    /// is no room for a second instruction: k times the distance, and the title's step of 0.1 or more.
    fn longer(&self, thousandths: u32) -> [u32; 2] {
        let (s, d) = (u32::from(self.step), u32::from(self.distance));
        [0x2c << 25 | s << 17 | s << 9 | (0x100 + d), (thousandths as f32 / 1000.0).to_bits()]
    }

    fn put(&self, code: &mut [u8], thousandths: u32) {
        let at = |k: usize| self.at + 4 * k..self.at + 4 * k + 4;
        if (0..2).all(|k| code[at(k)] == self.title()[k].to_le_bytes()) {
            for (k, word) in self.longer(thousandths).into_iter().enumerate() {
                code[at(k)].copy_from_slice(&word.to_le_bytes());
            }
        }
    }
}

/// `code` (a program's GFX10 code as stored) with what [`CODE`] replaces in that program on
/// this host.
pub(crate) fn replace_code(code: &mut [u8]) {
    let mut rules: Vec<&Code> = code_rules(code).collect();
    if OWN_HITS.get() {
        let key = (code.len(), code_key(code));
        rules.extend(OWN_HITS_CODE.iter().filter(|r| (r.len, r.fnv) == key));
    }
    // (the program's hash is not known here: its code names it)
    for list in super::parts::codes_on() {
        if list.iter().any(|r| r.len == code.len()) {
            let key = (code.len(), code_key(code));
            rules.extend(list.iter().filter(|r| (r.len, r.fnv) == key));
        }
    }
    #[cfg(feature = "spirv")]
    if super::vulkan::target().is_some_and(|t| t.room_cells) && PROBE_CELLS_CODE.iter().any(|r| r.len == code.len()) {
        let key = (code.len(), code_key(code));
        rules.extend(PROBE_CELLS_CODE.iter().filter(|r| (r.len, r.fnv) == key));
    }
    if fog_steps() != 0 && FOG_STEPS.iter().any(|e| e.len == code.len()) {
        let key = code_key(code);
        if let Some(e) = FOG_STEPS.iter().find(|e| (e.len, e.fnv) == (code.len(), key)) {
            e.put(code, fog_steps());
        }
    }
    if RAY_STEPS.iter().any(|e| e.len == code.len() && ray_steps(e.reflections) != 0) {
        let key = code_key(code);
        if let Some(e) = RAY_STEPS.iter().find(|e| (e.len, e.fnv) == (code.len(), key)) {
            e.put(code, ray_steps(e.reflections));
        }
    }
    for rule in rules {
        put(rule, code);
    }
}

/// The FNV-1a (64-bit) of a program's code as stored: with the code's length, the key of a
/// [`Code`] rule.
pub fn code_key(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// LoadInstances of the console's structure builder. Its last instance load is at byte 0x164.
pub(super) const LOAD_INSTANCES: (usize, u64) = (100_800, 0x31bb_34c4_9087_29a2);

/// The shared memory of a program whose replaced code ([`CODE`], for every host) keeps more there than its header
/// allocates: the same key as [`Code`]'s, then the bytes.
const LDS_BYTES: &[(usize, u64, u32)] = include!("by_hash/lds_bytes.rs");

fn lds_rule((len, fnv): (usize, u64)) -> Option<u32> {
    LDS_BYTES.iter().find(|e| e.0 == len && e.1 == fnv).map(|e| e.2)
}

/// The shared memory of the compute program whose code as stored is `code`, in bytes: its header's, or its rule's.
pub(super) fn lds_bytes(code: &[u8], cs: &crate::native::ComputeIo) -> u32 {
    if !LDS_BYTES.iter().any(|e| e.0 == code.len()) {
        return cs.lds_bytes();
    }
    lds_rule((code.len(), code_key(code))).unwrap_or_else(|| cs.lds_bytes())
}

/// What is overridden for one program. The default overrides nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Rules {
    /// `ds_swizzle_b32` gives 0 for a source lane outside EXEC, as the ISA has it (the
    /// instruction reads `thread_valid[j] ? data[j] : 0`), where every lane of the wave walks
    /// the code and EXEC is each lane's guard. Without the rule a swizzle reads whatever the
    /// source lane's register holds.
    pub swizzle_exec: bool,
    /// Registers whose values coming into a join over one of its edges the console never
    /// reads ([`Unread`]): the lowering takes those edges for dead (`Lower::live_edges`), so a
    /// value without a host form there stops nothing. The entry's comment says why no lane
    /// that comes that way reads them.
    pub unread: &'static [Unread],
}

/// Registers no lane carries to a read over one edge into a join: the join's and the
/// predecessor's block, each by the offset of its first instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Unread {
    pub join: usize,
    pub from: usize,
    pub regs: &'static [Reg],
}

/// (code hash, the saved container and the program's name, what is overridden).
const TABLE: &[(u64, &str, Rules)] = include!("by_hash/rules.rs");

/// The key of the program in `c`: see the module notes. None without a `DXIL` part.
fn key(c: &Container) -> Option<u64> {
    let code = c.part(FourCC::DXIL)?.data;
    let hash = blake3::hash(code);
    let mut first = [0u8; 8];
    first.copy_from_slice(&hash.as_bytes()[..8]);
    Some(u64::from_be_bytes(first))
}

/// The rules of the program in `c`.
pub(super) fn rules(c: &Container) -> Rules {
    let Some(key) = key(c) else {
        return Rules::default();
    };
    let Some(row) = TABLE.iter().find(|row| row.0 == key) else {
        return Rules::default();
    };
    row.2
}

thread_local! {
    /// The rules of the program being emitted on this thread ([`enter`]).
    static CURRENT: std::cell::Cell<Rules> =
        const { std::cell::Cell::new(Rules { swizzle_exec: false, unread: &[] }) };
}

/// Restores the rules that held before [`enter`] when dropped.
pub(super) struct Entered(Rules);

impl Drop for Entered {
    fn drop(&mut self) {
        CURRENT.set(self.0);
    }
}

/// Makes `rules` the current ones on this thread until the result is dropped: the lowering
/// reads them ([`current`]) for every form of the program it tries.
pub(super) fn enter(rules: Rules) -> Entered {
    Entered(CURRENT.replace(rules))
}

/// The rules of the program being emitted on this thread; none outside [`enter`].
pub(super) fn current() -> Rules {
    CURRENT.get()
}

thread_local! {
    /// The hash of the program being emitted on this thread ([`enter_hash`]).
    static HASH: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Restores the hash that held before [`enter_hash`] when dropped.
pub(super) struct EnteredHash(u64);

impl Drop for EnteredHash {
    fn drop(&mut self) {
        HASH.set(self.0);
    }
}

/// Makes `hash` ([`hash`]) the current program's on this thread until the result is dropped.
pub(super) fn enter_hash(hash: u64) -> EnteredHash {
    EnteredHash(HASH.replace(hash))
}

/// The hash of the program being emitted on this thread; 0 outside [`enter_hash`].
pub(super) fn current_hash() -> u64 {
    HASH.get()
}

/// What is done differently for a program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Rule {
    /// A console wave64 compute program whose thread group is one console wave, on a host of
    /// 32-lane waves: the program as it is, with the per-lane branches around its cross-lane
    /// code taken by the whole console wave (`widen` in the parent module) and the two host
    /// waves exchanging through group memory – before the forms that leave skips out and
    /// before any approximate form. For a program whose wave is its unit of work (a tile, a probe):
    /// each half-wave on its own would compute half-tile results.
    WaveWide,
    /// A console wave64 compute program on a host of 32-lane waves: before any other form
    /// for such a host, the program as the console runs it with every thread carrying two
    /// console lanes (`lane_pairs` in the parent module). A host wave then is a whole console
    /// wave and gives the wave-wide values itself: no group barrier and no group memory of its
    /// own but the dword the host waves count themselves with (the program's own group memory
    /// and barriers stay as they are). The entry's comment names the wave-wide values and why
    /// each half-wave's own would be wrong.
    LanePairs,
    /// A console wave64 compute program whose thread group is one console wave, on a host of
    /// 32-lane waves: before any approximate form, the program as the console runs it. The
    /// per-lane branches around its wave-wide values are taken by the whole console wave
    /// (`widen` in the parent module, on the program with every skip left in), and the two
    /// host waves exchange those values through group memory. The entry's comment names the
    /// wave-wide values and why each half-wave's own would be wrong.
    ///
    /// Unlike [`Rule::WaveWide`] it is tried after the exact forms, with the resources
    /// (waterfall proofs) tracked on the per-lane form of the program and with the lowering's
    /// rules for console branches (`lower::with_console_branches`: lane loops kept whole in
    /// their regions, values made of scalars read without an exchange).
    ConsoleBranches,
    /// A console wave64 compute program whose thread group is one console wave, on a host of
    /// 32-lane waves: the program as it is, with the per-lane branches around its cross-lane
    /// code taken by the whole console wave (`widen` in the parent module) and the two host
    /// waves exchanging through group memory – before the forms that leave skips out and
    /// before any approximate form – and its first-lane reads of values made of scalars alone
    /// given as what each thread's scalars make (`lower::with_made`, `made`), with no
    /// exchange. For a program whose wave is its unit of work: each half-wave on its own would
    /// compute half-wave results.
    ///
    /// Not `emit`'s own wave-wide form, which starts from the program with its skips left
    /// out: there a wave with no lane in EXEC walks into loops the console never enters with
    /// EXEC empty, and a loop left by a VCC test (`s_cbranch_vccz` back while no lane's compare
    /// holds) never ends, since no lane's compare can hold. It runs to the iteration limit
    /// with every group barrier inside it, which is what stood on the card in four runs
    /// (`ptfx_CS_lightAtlas_Sprite`, 0x3898..0x612c, entered with the skip at 0x377c gone).
    WaveWideMade,
    /// A console wave64 compute program on a host of 32-lane waves whose only wave-wide values
    /// are the allocation idiom's (`lower::wave_local` proves it, or the rule does nothing):
    /// before any other form, each host wave as a wave of its own (`lower::with_local_waves`).
    /// Each host wave counts its own lanes and reserves its own slots with its own atomic add:
    /// no group barrier and no group memory but the dword the host waves count themselves with.
    /// For a program whose first form translates, with the two host waves exchanging lane masks
    /// and the reservation's base through group memory, and loses one host wave's slots on a
    /// host: the entry's comment says what was seen.
    LocalWaves,
}

const WHOLE: &[(u64, Rule)] = include!("by_hash/whole.rs");

/// Programs whose LDS reads stay inside the group's memory in the lanes outside EXEC
/// (`lower::with_idle_lds_reads`). Each of them runs on a host of 32-lane waves in a form that
/// leaves skips or early-outs out, so that every lane walks to the group barriers its LDS
/// accesses need; the lanes the console keeps out of a region then stand at its `ds_read`s
/// with whatever their address registers last held (the places of each program with its
/// entries).
// The same holds for every program that reads LDS under a guard; the rule is by hash only so
// that the other programs' translations stay as they are.
const IDLE_LDS_READS: &[u64] = include!("by_hash/idle_lds_reads.rs");

/// Whether the program in `c` is one of [`IDLE_LDS_READS`].
pub(super) fn idle_lds_reads(c: &Container) -> bool {
    idle_lds_reads_of(hash(c))
}

fn idle_lds_reads_of(h: u64) -> bool {
    IDLE_LDS_READS.contains(&h)
}

/// Programs that are one console wave per group and keep wave-uniform data in VGPRs: the
/// lowering asks [`super::alike`] what every lane of the console wave holds alike and which
/// blocks the wave reaches together, instead of the plainer `lower::lane_uniform` and
/// `lower::all_lane_blocks`. A first-lane read of a value alike in every lane is then the
/// lane's own value (no exchange), and a branch on such values is one the wave takes
/// together (the two host waves can meet behind it).
const ALIKE: &[u64] = include!("by_hash/alike.rs");

/// Programs whose LDS is read and written in one lane-branch region that only lanes of one
/// half of the console wave enter (`lower::lds_meetings` with the lane's number): one host wave
/// holds all of them, and the halves meet before and after the region.
const HALF_WAVE_LDS: &[u64] = include!("by_hash/half_wave_lds.rs");

/// Programs whose lane reads (`v_readlane_b32` at a lane of the other host wave, in a block
/// every lane runs) that stand together in one block share their two group barriers, one LDS
/// dword each (`Lower::lane_reads`).
const BATCHED_LANE_READS: &[u64] = include!("by_hash/batched_lane_reads.rs");

/// Programs that load a 4-dword buffer view from their table only to read its record count
/// (dword 2) as a number, and use the view for nothing else (`Lower::descriptor_data`): the
/// count is the host view's size over the stride of the program's used-resource entry, as for
/// a view an instruction uses.
const COUNTED_VIEWS: &[u64] = include!("by_hash/counted_views.rs");

/// Programs whose immediate sampler is one of two constants by the branch the wave took
/// (`Lower::chosen_samplers`): each constant gets a static sampler of its own, the sample is made
/// with each at the same place and coordinates, and each channel is taken from the sample of the
/// edge the wave came into the join by. The host has no sampler handle that control flow picks
/// (neither a phi nor a select of handles), so the program does not translate otherwise. What
/// the console code does, and the places of each program: with the entries.
const CHOSEN_SAMPLERS: &[u64] = include!("by_hash/chosen_samplers.rs");

/// Programs of several console waves per group, on a host of 32-lane waves, whose LDS needs no
/// barrier beyond the console's own when each host wave runs as a wave of its own (local waves,
/// `lower::with_local_waves`): between two of the console's `s_barrier`s, every LDS dword that
/// one lane writes and another lane reads is touched only by atomics, or by one lane alone. The
/// two host waves of a console wave then keep every order the program relies on without the
/// group barriers a console wave split in two otherwise gets before its LDS accesses
/// (`lower::lds_meetings`), and the wave-wide values are the allocation idiom's, whose
/// reservation may be an atomic add on a counter in LDS (`lower::wave_local`), shared by the
/// whole group as a buffer counter is by every group. These programs' local waves reserve no
/// exchange dwords. (The host waves' own count, `wave_base`, keeps its barrier in the prologue.)
///
/// The number is the LDS the program's own arrays take, in dwords (the console allocates in
/// 512-byte steps): the dword the host waves count themselves with (`wave_base`) goes after it,
/// inside the 32 KiB a host group may have. Every form of the program gets its LDS cut to that
/// number, so the program must not reach past it: say in the entry what bounds its addresses.
const OWN_BARRIERS: &[(u64, u32)] = include!("by_hash/own_barriers.rs");

/// Pixel programs whose unordered views are all rasterizer ordered on the console (its
/// primitive-ordered section, which waits for the earlier overlapping waves before it reads
/// and writes them): every UAV handle of the program is declared rasterizer ordered
/// (`Shader::heap_handle`). What in the console code shows which views the section orders:
/// with the entries.
const ORDERED_VIEWS: &[u64] = include!("by_hash/ordered_views.rs");

/// Compute programs whose LDS atomic adds (`ds_add_u32`, `ds_add_rtn_u32`) are emitted as a
/// compare-exchange loop on the dword (`lower::Lower::lds_exchanged_add`) instead of an
/// `atomicrmw add`: the same value stored, the same old value returned, for a host driver that
/// refuses the pipeline of the program with the atomic add. What the program adds and what
/// the driver refuses: with the entries.
const EXCHANGED_ADDS: &[u64] = include!("by_hash/exchanged_adds.rs");

/// Programs with a sample of a cube array, and that sample's place in the code (the console has
/// one image dimension for 2D arrays and cube arrays, so the instruction does not tell which it
/// means; the view bound is a cube array's, and a program that declares another shape reads
/// nothing from it). How it is told: with the entries.
const CUBE_ARRAYS: &[(u64, usize)] = include!("by_hash/cube_arrays.rs");

/// Programs whose legacy products keep the console's `0 * x = 0` where the others have the plain
/// product (`emit::legacy_mul_plain`). Why these: with the entries.
const LEGACY_ZERO: &[u64] = include!("by_hash/legacy_zero.rs");

/// Programs whose loops keep their form in the host's compiler: the constant a loop counts to is
/// not given it as a constant (`bitcode::Module::hide_counts`), so it cannot write the passes out
/// one after the other. The loops make the same passes with the same values. Why these: with the
/// entries.
const KEPT_LOOPS: &[u64] = include!("by_hash/kept_loops.rs");

/// Compute programs that ask for waves of 64 lanes on AMD RDNA 1, though their translation runs in
/// waves of any size (`lower::stated_wave`): the title wrote them for waves of 64, that card's
/// driver makes 32 of them when not told, and these are faster with 64. Why these and no others:
/// with the entries.
const STATED_WAVE64: &[u64] = include!("by_hash/stated_wave64.rs");

/// Vertex, mesh and pixel programs whose loop over the wave's values has a compute program's limit
/// (`lower::Lower::round_limit`: 4,096 rounds) in place of their stage's 128 or 256: with right data
/// it needs more. All others keep their stage's: with data that is not there yet, longer loops in
/// them lost the card. Why these: with the entries.
const FIRE_LISTS: &[u64] = include!("by_hash/fire_lists.rs");

/// The programs of the far scenery's lists, with the byte offset of an instruction
/// ([`Lowering::meets_before`]). On a host whose widest waves are 32 lanes the two halves of such a
/// group meet where group memory hands a value on, but without order for the buffers: the last
/// group of a batch could read counts that lack another's adds. And the half that comes later could
/// read a count the other has already replaced, and mark entries that should be drawn. So their
/// meetings order the views too, and they meet once more between the marks and the counts. A host
/// with waves of 64 runs the group as the console does and gets nothing. Only with
/// [`far_trees_meet`].
///
/// The first of the two was found by manupa14 and larp (50e7f89c7), the second by larp (ef8cd8579).
const FAR_TREES: &[(u64, u32)] = include!("by_hash/far_trees.rs");

/// CS_CollapseHistogramSlices64, how finely the water's surface is cut up: 32 threads add up 64
/// slices in six steps, each from what other threads stored in the step before. The console's one
/// wave waits there for its stores alone (`s_waitcnt_vscnt`, with no `s_barrier`), which the
/// translation leaves out ([`crate::ir`]). The group meets with its views ordered before the
/// instructions behind these waits. Only with [`water_sums_meet`].
///
/// What such a wait stands for was found by larp (ef8cd8579) and Mandy (7260e9967).
const WATER_SUMS: (u64, &[u32]) = (0x6d3b_a582_b26a_ca9e, &[0x78, 0xD0, 0x128, 0x180, 0x1D8]);

/// A program that takes colours of the rays' picture without asking whether a ray was sent there.
struct WaterRays {
    hash: u64,
    /// Its first load of the rays' words, by which the picture of them is found.
    asks: usize,
    /// Its loads of a colour that ask nothing.
    loads: &'static [usize],
}

/// The water's reflection: why, and what is asked, with the entry.
const WATER_RAYS: WaterRays = include!("by_hash/water_rays.rs");

/// Whether the loads of [`WATER_RAYS`] ask for the ray: unless `LARP_WATER_ASKS_RAYS` is `0`.
fn water_asks_rays() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_WATER_ASKS.get() {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_WATER_ASKS_RAYS").map_or(true, |v| v.trim() != "0"))
}

/// Where the load at `offset` of the program being translated is to give black without a ray: the offset of a load of the rays'
/// words in the same program ([`WATER_RAYS`]).
pub(super) fn asks_ray_at(offset: usize) -> Option<usize> {
    (current_hash() == WATER_RAYS.hash && WATER_RAYS.loads.contains(&offset) && water_asks_rays()).then_some(WATER_RAYS.asks)
}

/// `LARP_FAR_TREES_MEET=1`: [`FAR_TREES`]. Off by default.
fn far_trees_meet() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_MEETS.get() {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_FAR_TREES_MEET").is_ok_and(|v| v.trim() == "1"))
}

/// `LARP_WATER_SUMS_MEET=1`: [`WATER_SUMS`]. Off by default.
fn water_sums_meet() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_MEETS.get() {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_WATER_SUMS_MEET").is_ok_and(|v| v.trim() == "1"))
}

#[cfg(test)]
thread_local! {
    /// For tests on this thread: both switches above, whatever the variables say.
    pub(super) static TEST_MEETS: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// For tests on this thread: [`water_asks_rays`].
    pub(super) static TEST_WATER_ASKS: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// For tests on this thread: the details of any program.
    pub(super) static TEST_LOWERING: std::cell::Cell<Option<Lowering>> = const { std::cell::Cell::new(None) };
}

/// Where the group of program `h` meets besides the title's barriers, and whether every meeting of
/// it orders the views ([`Lowering::meets_before`], [`Lowering::meetings_order_views`]).
/// `widest_32`: the host's widest waves are 32 lanes.
fn meetings_of(h: u64, far_trees: bool, water_sums: bool, widest_32: bool) -> (&'static [u32], bool) {
    if let Some(e) = FAR_TREES.iter().find(|e| far_trees && widest_32 && e.0 == h) {
        return (std::slice::from_ref(&e.1), true);
    }
    (if water_sums && h == WATER_SUMS.0 { WATER_SUMS.1 } else { &[] }, false)
}

/// The lowering details switched on for one program. The default switches nothing on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Lowering {
    /// [`ALIKE`].
    pub alike: bool,
    /// [`HALF_WAVE_LDS`].
    pub halves: bool,
    /// [`BATCHED_LANE_READS`].
    pub batch: bool,
    /// [`COUNTED_VIEWS`].
    pub counted: bool,
    /// [`CHOSEN_SAMPLERS`].
    pub chosen_samplers: bool,
    /// [`OWN_BARRIERS`]: the dwords of LDS the program's own arrays take.
    pub own_barriers: Option<u32>,
    /// [`ORDERED_VIEWS`].
    pub ordered_views: bool,
    /// [`EXCHANGED_ADDS`].
    pub exchanged_adds: bool,
    /// [`CUBE_ARRAYS`]: the place of the sample.
    pub cube_array: Option<usize>,
    /// [`LEGACY_ZERO`].
    pub legacy_zero: bool,
    /// [`KEPT_LOOPS`].
    pub kept_loops: bool,
    /// [`STATED_WAVE64`], on a host it is for.
    pub stated_wave64: bool,
    /// [`FIRE_LISTS`].
    pub fire_lists: bool,
    /// Table view containing a scalar unsigned UAV: user-data index and table dword.
    pub uint_buffer: Option<(u8, u32)>,
    /// The byte offsets of instructions before which the whole group waits with its views in order,
    /// where every thread is shown to come by once (`lower::Lower::meeting_places`); elsewhere the
    /// views are fenced and nobody waits.
    pub meets_before: &'static [u32],
    /// The meetings of two host waves that are one console wave order the views too.
    pub meetings_order_views: bool,
}

/// The lowering details of the program in `c`.
pub(super) fn lowering(c: &Container) -> Lowering {
    #[cfg(test)]
    if let Some(l) = TEST_LOWERING.get() {
        return l;
    }
    lowering_of(hash(c))
}

fn lowering_of(h: u64) -> Lowering {
    let (meets_before, meetings_order_views) =
        meetings_of(h, far_trees_meet(), water_sums_meet(), super::lower::host_widest_32());
    Lowering {
        alike: ALIKE.contains(&h),
        halves: HALF_WAVE_LDS.contains(&h),
        batch: BATCHED_LANE_READS.contains(&h),
        counted: COUNTED_VIEWS.contains(&h),
        chosen_samplers: CHOSEN_SAMPLERS.contains(&h),
        own_barriers: OWN_BARRIERS.iter().find(|e| e.0 == h).map(|e| e.1),
        ordered_views: ORDERED_VIEWS.contains(&h),
        exchanged_adds: EXCHANGED_ADDS.contains(&h),
        cube_array: CUBE_ARRAYS.iter().find(|e| e.0 == h).map(|e| e.1),
        legacy_zero: LEGACY_ZERO.contains(&h),
        kept_loops: KEPT_LOOPS.contains(&h),
        stated_wave64: STATED_WAVE64.contains(&h) && super::lower::host_rdna1() && super::lower::host_runs_wave64(),
        fire_lists: FIRE_LISTS.contains(&h),
        // The shadow and raster classifiers access packed tile flags through R32_UINT.
        uint_buffer: matches!(h, 0x9991e29feaa26e3e | 0x67353810417f6c19 | 0x4e9b58cc637d9272)
            .then_some((4, 480)),
        meets_before,
        meetings_order_views,
    }
}

thread_local! {
    /// The lowering details of the program being emitted on this thread ([`enter_lowering`]).
    static LOWERING: std::cell::Cell<Lowering> =
        const { std::cell::Cell::new(Lowering {
            alike: false,
            halves: false,
            batch: false,
            counted: false,
            chosen_samplers: false,
            own_barriers: None,
            ordered_views: false,
            exchanged_adds: false,
            cube_array: None,
            legacy_zero: false,
            kept_loops: false,
            stated_wave64: false,
            fire_lists: false,
            uint_buffer: None,
            meets_before: &[],
            meetings_order_views: false,
        }) };
}

/// Restores the details that held before [`enter_lowering`] when dropped.
pub(super) struct EnteredLowering(Lowering);

impl Drop for EnteredLowering {
    fn drop(&mut self) {
        LOWERING.set(self.0);
    }
}

/// Makes `l` the current details on this thread until the result is dropped: the lowering
/// reads them ([`current_lowering`]) for every form of the program it tries.
pub(super) fn enter_lowering(l: Lowering) -> EnteredLowering {
    EnteredLowering(LOWERING.replace(l))
}

/// The lowering details of the program being emitted on this thread; none outside
/// [`enter_lowering`].
pub(super) fn current_lowering() -> Lowering {
    LOWERING.get()
}

/// Programs whose stripped forms (`ir::without_early_outs`, `ir::without_skips`, alone or under
/// the wave-wide branches) keep each `s_cbranch_execz` they leave out as a mark, and keep a wave
/// that has no lane left there from what the console does not run behind it (`ir::gone_on`,
/// `lower::Lower::gone`): at an early-out it ends; behind a skip it loads and stores nothing and
/// leaves every loop at its next test. What in the console code asks for it: with the entries.
///
/// Keyed by hash so that no other program reaches the code: CS_ClusterLightsWorldSpace
/// (d3e5b737ea7cc150), whose APPROXIMATE local-waves form also leaves early-outs out, chose
/// another form with it and stays as it was.
pub(super) const STRIPPED_GONE: &[u64] = include!("by_hash/stripped_gone.rs");

/// Pixel programs for waves of 32 that take their lane's number (`super::lower::lanes_in_halves`).
/// The lowering looks at the program and not at this list, which gives those programs a key of
/// their own. Sorted.
const HALF_LANES: &[u64] = include!("by_hash/half_lanes.rs");

/// Programs with fewer instructions on the card where a table's views are found from one place ([`super::list_base_of`]).
pub(super) const LIST_BASE: &[u64] = include!("by_hash/list_base.rs");

/// Programs that round to halves so often that the shorter way shows ([`super::half_adder_of`]).
/// Sorted.
const HALF_ADDER: &[u64] = include!("by_hash/half_adder.rs");

/// Programs that test what kind of number a value is ([`super::class_short_of`]). Sorted.
const CLASS_TESTS: &[u64] = include!("by_hash/class_tests.rs");

/// Programs that take their lane's number ([`super::lane_short_of`]). Sorted.
const LANE_NUMBERS: &[u64] = include!("by_hash/lane_numbers.rs");

/// Programs with a signed bit field at a fixed place ([`super::field_short_of`]). Sorted.
const SIGNED_FIELDS: &[u64] = include!("by_hash/signed_fields.rs");

/// Programs that take a maximum or minimum with a constant other than 0 ([`super::max_short_of`]). Sorted.
const MAX_CONSTANTS: &[u64] = include!("by_hash/max_constants.rs");

/// Looked up by halving.
const fn sorted(list: &[u64]) {
    let mut i = 1;
    while i < list.len() {
        assert!(list[i - 1] < list[i]);
        i += 1;
    }
}
const _: () = (sorted(HALF_ADDER), sorted(HALF_ADDER_LATER), sorted(LIST_BASE), sorted(HALF_LANES), sorted(CLASS_TESTS), sorted(LANE_NUMBERS), sorted(SIGNED_FIELDS), sorted(MAX_CONSTANTS)).0;

/// The same on AMD cards after RDNA 1.
const HALF_ADDER_LATER: &[u64] = include!("by_hash/half_adder_later.rs");

pub(super) fn half_adder_later_listed(h: u64) -> bool {
    HALF_ADDER_LATER.binary_search(&h).is_ok()
}

pub(super) fn half_adder_listed(h: u64) -> bool {
    HALF_ADDER.binary_search(&h).is_ok()
}

pub(super) fn class_test_listed(h: u64) -> bool {
    CLASS_TESTS.binary_search(&h).is_ok()
}

pub(super) fn lane_number_listed(h: u64) -> bool {
    LANE_NUMBERS.binary_search(&h).is_ok()
}

pub(super) fn signed_field_listed(h: u64) -> bool {
    SIGNED_FIELDS.binary_search(&h).is_ok()
}

pub(super) fn max_constant_listed(h: u64) -> bool {
    MAX_CONSTANTS.binary_search(&h).is_ok()
}

/// Whether the program in `c` is one of [`STRIPPED_GONE`].
pub(super) fn stripped_gone(c: &Container) -> bool {
    stripped_gone_of(hash(c))
}

fn stripped_gone_of(h: u64) -> bool {
    STRIPPED_GONE.contains(&h)
}

/// The hash `c` is known by, as a number (its 16 hex digits).
pub(super) fn hash(c: &Container) -> u64 {
    let h = blake3::hash(c.raw);
    u64::from_be_bytes(h.as_bytes()[..8].try_into().expect("8 bytes"))
}

/// The rule for the program in `c`, if it has one.
pub(super) fn rule(c: &Container) -> Option<Rule> {
    rule_of(hash(c))
}

fn rule_of(h: u64) -> Option<Rule> {
    WHOLE.iter().find(|e| e.0 == h).map(|e| e.1)
}

/// [`rules_for`] of a program no table names.
pub const NO_RULES: [u8; 32] = [0; 32];

/// The rules by hash that apply to the program in `container`, as one digest of their values
/// (not of their source text, so that a comment or the order of a table's entries changes
/// nothing): what each lookup above gives for it, the same lookups [`super::translate`]
/// consults, and the [`super::sites`] entry ([`super::sites::feed`]), each in a canonical
/// encoding behind a tag of its own; [`NO_RULES`] when none applies. The shader cache keys
/// each translation on it (`larp-gpu` `shader_cache`), and the tables' data files
/// (`by_hash/`, `sites/`) are not among the translator's sources ([`crate::sources`]): an
/// entry edited, added or removed changes the key of the programs it applies to and of no
/// other. What an entry's fields mean is this file's and the lowering's code, which are.
pub fn rules_for(container: &[u8]) -> [u8; 32] {
    rules_for_code(container, code_identity(container))
}

/// The length and key ([`code_key`]) of the code of the program `translate` builds from, which
/// the rules of [`CODE`] are found by; none for a container without one. Decodes the
/// container's programs: a cache keeps it with what it made, for [`rules_for_code`].
pub fn code_identity(container: &[u8]) -> Option<(usize, u64)> {
    let c = Container::parse(container).ok()?;
    let p = super::translated_program(&c).ok()?;
    Some((p.code.len(), code_key(&p.code)))
}

/// [`rules_for`] of a container whose program's code is `code` ([`code_identity`]), without
/// decoding its programs. With `None`, the digest of the rules that are found by the
/// container's hashes alone, every rule but those of [`CODE`].
pub fn rules_for_code(container: &[u8], code: Option<(usize, u64)>) -> [u8; 32] {
    let Ok(c) = Container::parse(container) else {
        return NO_RULES;
    };
    let h = hash(&c);
    let mut f = Feed(blake3::Hasher::new());
    let mut any = false;
    if code == Some(LOAD_INSTANCES) {
        f.u64(32);
        f.u64(3);
        any = true;
    }
    // [`CODE`], by the code of the program `translate` builds from
    // (`NativeProgram::patched_code`), on this host
    for rule in code.into_iter().flat_map(code_rules_of) {
        let Code { len, fnv, from, to, words, every_host } = rule;
        f.u64(1);
        f.usize(*len);
        f.u64(*fnv);
        f.usize(*from);
        f.usize(*to);
        f.list(words, |f, &w| f.u32(w));
        f.bool(*every_host);
        any = true;
    }
    // [`LDS_BYTES`], by the same code
    if let Some(bytes) = code.and_then(lds_rule) {
        f.u64(12);
        f.u32(bytes);
        any = true;
    }
    // [`TABLE`], by the code's key
    let r = rules(&c);
    if r != Rules::default() {
        let Rules { swizzle_exec, unread } = r;
        f.u64(2);
        f.bool(swizzle_exec);
        f.list(unread, |f, u| {
            let Unread { join, from, regs } = u;
            f.usize(*join);
            f.usize(*from);
            f.list(regs, |f, &r| f.reg(r));
        });
        any = true;
    }
    // the parts on trial (`super::parts`), where one is on for the program
    if let Some(part) = super::parts::part_of(h) {
        f.u64(20);
        f.u64(part as u64);
        if let Some(code) = part.code() {
            f.list(code, |f, rule| {
                let Code { len, fnv, from, to, words, every_host } = rule;
                f.usize(*len);
                f.u64(*fnv);
                f.usize(*from);
                f.usize(*to);
                f.list(words, |f, &w| f.u64(u64::from(w)));
                f.bool(*every_host);
            });
        }
        any = true;
    }
    // quad reads past a kill (`LARP_QUAD_GONE`), where it is on for the program
    if super::quad_gone_own(h) {
        f.u64(21);
        any = true;
    }
    // halves rounded by the adder ([`super::half_adder_of`])
    if super::half_adder_of(h) {
        f.u64(22);
        any = true;
    }
    // lane numbers within 32 on a host of wider waves ([`HALF_LANES`])
    if super::lower::lanes_in_halves() && HALF_LANES.binary_search(&h).is_ok() {
        f.u64(23);
        any = true;
    }
    // tests of a number's kind by its bits ([`super::class_short_of`])
    if super::class_short_of(h) {
        f.u64(24);
        any = true;
    }
    // lane numbers without counting bits ([`super::lane_short_of`])
    if super::lane_short_of(h) {
        f.u64(25);
        any = true;
    }
    // signed bit fields by two shifts ([`super::field_short_of`])
    if super::field_short_of(h) {
        f.u64(26);
        any = true;
    }
    // maxima and minima with a constant ([`super::max_short_of`])
    if super::max_short_of(h) {
        f.u64(27);
        any = true;
    }
    // longer steps of the fog's march ([`fog_steps`])
    if let Some(e) = FOG_STEPS.iter().find(|e| e.hash == h).filter(|_| fog_steps() != 0) {
        f.u64(28);
        f.usize(e.at);
        for word in e.longer(fog_steps()) {
            f.u32(word);
        }
        any = true;
    }
    // a count test made once ([`super::lower::folds_count_test`])
    if super::lower::folds_count_test(h) {
        f.u64(29);
        any = true;
    }
    // the nodes of the title's structures read past the directory ([`super::lower::node_walks`])
    if super::lower::node_walks(h) {
        f.u64(30);
        any = true;
    }
    // loads by address that stand together ([`super::lower::loads_together`])
    if super::lower::loads_together(h) {
        f.u64(31);
        any = true;
    }
    // a node read once for its test and for what is read of it behind that ([`super::lower::node_once`])
    if super::lower::node_once(h) {
        f.u64(34);
        any = true;
    }
    // what is loaded of the title's structures read as their nodes are ([`super::lower::tree_loads`])
    if super::lower::tree_loads(h) {
        f.u64(35);
        any = true;
    }
    // a table's views from one place ([`super::list_base_of`])
    if super::list_base_of(h) {
        f.u64(36);
        any = true;
    }
    // the walks' limit of steps ([`ray_steps`])
    if let Some(e) = RAY_STEPS.iter().find(|e| e.hash == h && ray_steps(e.reflections) != 0) {
        f.u64(32);
        f.u32(ray_steps(e.reflections));
        any = true;
    }
    // colours taken only where a ray was sent ([`WATER_RAYS`])
    if h == WATER_RAYS.hash && water_asks_rays() {
        f.u64(33);
        f.usize(WATER_RAYS.asks);
        f.list(WATER_RAYS.loads, |f, &at| f.usize(at));
        any = true;
    }
    // [`WHOLE`]
    if let Some(rule) = rule_of(h) {
        f.u64(3);
        f.u64(match rule {
            Rule::WaveWide => 0,
            Rule::LanePairs => 1,
            Rule::ConsoleBranches => 2,
            Rule::WaveWideMade => 3,
            Rule::LocalWaves => 4,
        });
        any = true;
    }
    // the lowering lists
    let l = lowering_of(h);
    if l != Lowering::default() {
        let Lowering {
            alike, halves, batch, counted, chosen_samplers, own_barriers, ordered_views, exchanged_adds, cube_array,
            legacy_zero, kept_loops, stated_wave64, fire_lists, uint_buffer, meets_before,
            meetings_order_views,
        } = l;
        f.u64(4);
        for on in [alike, halves, batch, counted, chosen_samplers] {
            f.bool(on);
        }
        match own_barriers {
            None => f.u64(0),
            Some(dwords) => {
                f.u64(1);
                f.u32(dwords);
            }
        }
        f.bool(ordered_views);
        f.bool(exchanged_adds);
        if let Some((user_data, dword)) = uint_buffer {
            f.u64(8);
            f.u64(u64::from(user_data));
            f.u32(dword);
        }
        // (After the rest, and only where they hold: the other programs' keys stay.)
        if let Some(at) = cube_array {
            f.u64(9);
            f.usize(at);
        }
        if legacy_zero {
            f.u64(10);
        }
        if kept_loops {
            f.u64(11);
        }
        if stated_wave64 {
            f.u64(14);
        }
        if fire_lists {
            f.u64(15);
        }
        if !meets_before.is_empty() || meetings_order_views {
            f.u64(16);
            f.bool(meetings_order_views);
            f.list(meets_before, |f, &at| f.u32(at));
        }
        any = true;
    }
    if idle_lds_reads_of(h) {
        f.u64(5);
        any = true;
    }
    if stripped_gone_of(h) {
        f.u64(6);
        any = true;
    }
    // (tag 7)
    any |= super::sites::feed(h, &mut f);
    // [`point_rounded_of`]: 1/512 of a texel. Tag 13, not 9: 9 is the
    // cube-array tag inside the lowering block above, and a program with
    // a cube array at 512 and no point rounding digested as the same
    // program without the cube array but with point rounding. Renumbering
    // changes only those programs' rule digests, once.
    if point_rounded_of(h) {
        f.u64(13);
        f.u32(512);
        any = true;
    }
    if any { *f.0.finalize().as_bytes() } else { NO_RULES }
}

/// The encoding [`rules_for`] digests: every number as 8 bytes little-endian, a list with its
/// length first, a choice by a number of its own.
pub(super) struct Feed(blake3::Hasher);

impl Feed {
    pub(super) fn u64(&mut self, v: u64) {
        self.0.update(&v.to_le_bytes());
    }

    pub(super) fn usize(&mut self, v: usize) {
        self.u64(v as u64);
    }

    pub(super) fn u32(&mut self, v: u32) {
        self.u64(u64::from(v));
    }

    pub(super) fn u8(&mut self, v: u8) {
        self.u64(u64::from(v));
    }

    pub(super) fn bool(&mut self, v: bool) {
        self.u64(u64::from(v));
    }

    pub(super) fn reg(&mut self, r: Reg) {
        match r {
            Reg::S(n) => {
                self.u64(0);
                self.u8(n);
            }
            Reg::Scc => self.u64(1),
            Reg::V(n) => {
                self.u64(2);
                self.u8(n);
            }
        }
    }

    pub(super) fn list<T>(&mut self, items: &[T], mut each: impl FnMut(&mut Self, &T)) {
        self.usize(items.len());
        for item in items {
            each(self, item);
        }
    }
}

#[cfg(test)]
#[path = "by_hash/reflection_tests.rs"]
mod reflection_tests;

#[cfg(test)]
mod water_fog_tests;

#[cfg(test)]
mod water_rays_tests;

#[cfg(test)]
mod light_tile_tests;

#[cfg(test)]
mod milky_glass_tests;

#[cfg(test)]
mod cascade_tests {
    use super::*;

    /// The cascade's point samples are moved for its program alone.
    #[test]
    fn cascade_point_is_for_its_program_alone() {
        assert_eq!(point_rounded_of(CASCADE_POINT_HASH), cascade_point());
        for h in [0, 0x9991_e29f_eaa2_6e3e, CASCADE_POINT_HASH ^ 1] {
            assert!(!point_rounded_of(h));
        }
    }



}

#[cfg(test)]
mod stated_wave64_tests {
    use super::STATED_WAVE64;

    /// Nine programs, each once, and not the meshlet culling that the card's compiler can get wrong with 64 lanes.
    #[test]
    fn the_programs_that_ask_for_64_lanes() {
        assert_eq!(STATED_WAVE64.len(), 9);
        for (i, h) in STATED_WAVE64.iter().enumerate() {
            assert!(!STATED_WAVE64[..i].contains(h), "{h:016x} twice");
        }
        assert!(!STATED_WAVE64.contains(&0x9f01_7d90_1137_7efa));
    }
}

#[cfg(test)]
mod fire_lists_tests {
    use super::{FIRE_LISTS, lowering_of};

    /// The map of fires' three programs and the seventeen of burning plants, each once.
    #[test]
    fn the_programs_with_lists_of_fires() {
        assert_eq!(FIRE_LISTS.len(), 20);
        for (i, h) in FIRE_LISTS.iter().enumerate() {
            assert!(!FIRE_LISTS[..i].contains(h), "{h:016x} twice");
            assert!(lowering_of(*h).fire_lists);
        }
        assert!(!lowering_of(0x9634_f40f_4b7a_835f).fire_lists); // PS_Cable: a round a value
    }
}

#[cfg(test)]
mod picture_rules_tests {
    use super::{CUBE_ARRAYS, KEPT_LOOPS, LEGACY_ZERO, code_rules_of, lowering_of};

    #[test]
    fn each_program_is_named_once_and_gets_its_rule() {
        for (i, &(h, at)) in CUBE_ARRAYS.iter().enumerate() {
            assert!(CUBE_ARRAYS[..i].iter().all(|e| e.0 != h), "{h:016x} twice");
            assert_eq!((lowering_of(h).cube_array, at % 4), (Some(at), 0));
        }
        for (i, &h) in KEPT_LOOPS.iter().enumerate() {
            assert!(!KEPT_LOOPS[..i].contains(&h), "{h:016x} twice");
            assert_eq!(lowering_of(h), super::Lowering { kept_loops: true, ..Default::default() });
        }
        for (i, &h) in LEGACY_ZERO.iter().enumerate() {
            assert!(!LEGACY_ZERO[..i].contains(&h), "{h:016x} twice");
            assert!(lowering_of(h).legacy_zero);
        }
        assert_eq!(LEGACY_ZERO.len(), 26);
        assert_eq!(lowering_of(0), super::Lowering::default());
    }

    /// Programs whose code is the same instruction for instruction under two hashes, of which
    /// the title picks one by the size of the picture or by a setting: the same rules.
    #[test]
    fn programs_of_the_same_code_have_the_same_rules() {
        use super::{rule_of, stripped_gone_of, Rule, IDLE_LDS_READS};
        let mips = 0x7c40_02c5_baa2_8f33;
        for h in [0x1e39_de85_388c_6540, 0xb208_a056_b297_b48d, 0x6474_43e8_b7b6_8415, mips] {
            assert!(stripped_gone_of(h) && IDLE_LDS_READS.contains(&h), "{h:016x}");
        }
        // The lamps' mask pass: the title picks one of the three by the ray-traced lamp shadows'
        // setting and by what the tile holds.
        for h in [0x0a5e_cfee_6b79_e13b, 0xbc76_c37f_9fa3_672b, 0x12b0_005a_30bc_18a9] {
            assert!(matches!(rule_of(h), Some(Rule::WaveWide)) && IDLE_LDS_READS.contains(&h), "{h:016x}");
        }
        // The sun's shadow tiles whose code decides for a whole wave where the waves of a group
        // part: the title runs all of them in one frame, each on its own tiles.
        for h in [
            0x191e_caed_66ee_a3b1, 0xab54_55fc_6abb_804f, 0x1d44_a723_bdeb_bf27, 0xd7db_5773_1ada_919b,
            0xb4b0_4272_3270_7598, 0xabd7_a221_0689_8c66, 0xbe6c_e5d8_49d5_1127, 0x922e_1d0e_e1e1_9a85,
            0xce79_e9eb_a7ae_0348, 0x20b7_8ee1_2ecd_b57d, 0xfa0b_d10a_35bf_ef3c, 0xf133_e35e_fed2_a48a,
            0x804b_342c_b4b9_d1e9, 0x65de_113e_23fa_4fdd, 0x31d7_0320_7b51_549a, 0x240c_b516_c1af_0bc3,
            0x466e_c41d_3f9d_24c0, 0x56f3_bf2d_9388_e5a7,
        ] {
            assert!(matches!(rule_of(h), Some(Rule::LanePairs)), "{h:016x}");
        }
        let lights = [0xd3e5_b737_ea7c_c150, 0x55d2_bce9_1ec9_abcc].map(|h| rule_of(h));
        assert!(matches!(lights, [Some(Rule::WaveWideMade), Some(Rule::WaveWideMade)]));
    }

    #[test]
    fn the_suns_tiles_keep_four_bits_of_the_or() {
        let rules: Vec<_> = code_rules_of((7424, 0x7c6d_ae8c_1b0c_607b)).map(|r| (r.from, r.to, r.words)).collect();
        assert_eq!(rules, [(0x1330, 0x1334, &[0x8709_8F14][..]), (0x1354, 0x1358, &[0x98AE_0809][..])]);
        // Its twin packs the byte the same way: neither goes without.
        let twin: Vec<_> = code_rules_of((5376, 0xef59_5edc_73bc_edba)).map(|r| (r.from, r.to, r.words)).collect();
        assert_eq!(twin, [(0xc6c, 0xc70, &[0x870B_8F10][..]), (0xca4, 0xca8, &[0x98AC_0A0B][..])]);
        // What the two instructions make of the console's two, for every byte's worth.
        for or in [0u32, 1, 0xF, 0x10, 0x1F, 0xFF, u32::MAX] {
            for and in 0u32..16 {
                let byte = ((or & 15) << 4).wrapping_add(and);
                assert_eq!(byte, (and | or << 4) & 0xFF);
            }
        }
        assert_eq!(code_rules_of((7428, 0x7c6d_ae8c_1b0c_607b)).count(), 0);
    }

    /// With LARP_OWN_HITS the container of the title's program: what its variant binds beside the title's, on each kind of host.
    #[test]
    #[ignore = "needs the title's program: LARP_OWN_HITS=<file> cargo test -p larp-shader --lib -- --ignored the_variant_binds"]
    fn the_variant_binds_what_the_title_does() {
        use crate::emit::{binds_within, translate, translate_own_hits};
        let container = std::fs::read(std::env::var("LARP_OWN_HITS").expect("LARP_OWN_HITS")).expect("the file");
        for (wave, amd, rdna2, rdna1) in [(64, false, false, false), (32, false, false, false), (64, true, false, false), (64, true, true, false), (32, true, true, false), (64, true, false, true), (32, true, false, true)] {
            crate::emit::set_host_max_wave(wave);
            crate::emit::set_host_amd(amd);
            crate::emit::set_host_rdna2(rdna2);
            crate::emit::set_host_rdna1(rdna1);
            // (As a card of the first RDNA is taken: no halves of its own, no rays.)
            crate::emit::set_host_native_half(!rdna1);
            crate::emit::set_host_ray_queries(!rdna1);
            let (own, title) = (translate_own_hits(&container).expect("the variant"), translate(&container).expect("the title's"));
            for (whose, h) in [("ours ", &own), ("title", &title)] {
                println!("{wave} {amd} {rdna2} {whose}: user {:?}\n  cbvs {:?} srvs {:?} uavs {:?} indexed {:?} samplers {} halves {:?} slots {:?}",
                    h.user_data, h.root_cbvs, h.root_srvs, h.root_uavs, h.root_indexed_views, h.samplers.len(), h.half_views, h.slot_views);
            }
            let ours: Vec<(u8, u32)> = [0, 3, 7, 12, 13].map(|e| (1, e)).to_vec();
            println!("{:?}", binds_within(&own, &title, &ours));
            assert_eq!(own.samplers, title.samplers);
            binds_within(&own, &title, &ours).expect("within the title's");
        }
    }
}

#[cfg(test)]
mod fog_steps_tests {
    use super::*;

    /// The words are what they are meant to be, for each program, and only the title's instruction is replaced.
    #[test]
    fn a_step_of_the_fog_is_longer_by_a_share_of_the_distance() {
        assert_eq!(FOG_STEPS.len(), 32);
        assert!(FOG_STEPS.is_sorted_by_key(|e| e.hash));
        for e in FOG_STEPS {
            let text = |w: [u32; 2]| {
                let bytes: Vec<u8> = w.into_iter().chain([0xBF81_0000]).flat_map(u32::to_le_bytes).collect();
                crate::gfx10::decode(&bytes).unwrap()[0].text(false)
            };
            let (s, d) = (e.step, e.distance);
            assert_eq!(text(e.title()).trim(), format!("v_max_f32 v{s}, lit(0x3dcccccd), v{s}"));
            assert_eq!(text(e.longer(20)).trim(), format!("v_fmamk_f32 v{s}, v{d}, lit(0x3ca3d70a), v{s}"));
            let mut code = vec![0u8; e.len];
            e.put(&mut code, 20);
            assert!(code.iter().all(|&b| b == 0));
            for (k, w) in e.title().into_iter().enumerate() {
                code[e.at + 4 * k..][..4].copy_from_slice(&w.to_le_bytes());
            }
            e.put(&mut code, 20);
            assert_eq!(code[e.at..e.at + 4], e.longer(20)[0].to_le_bytes());
        }
        assert_eq!([None, Some(""), Some("0"), Some("20"), Some(" 7 "), Some("9999"), Some("x")].map(fog_steps_of), [0, 0, 0, 20, 7, 500, 0]);
    }
}

#[cfg(test)]
mod node_loads_tests {
    use super::*;

    #[test]
    fn each_walk_reads_its_node_again_behind_its_test() {
        assert!(NODE_LOADS.is_sorted_by_key(|e| e.hash));
        for e in NODE_LOADS {
            let mut end = 0;
            for &(test, last, from, to) in e.walks {
                assert!(end < test && test < last && last < from && from < to, "{:016x}: {test:x}", e.hash);
                // (The walks have one shape: a longer way than the longest of them is a wrong number.)
                assert!(last - test <= 0x68 && from - last < 0x180 && to - from < 0x70, "{:016x}: {test:x}", e.hash);
                end = to;
            }
            // The walks are those the limit of steps knows, one check of the count each.
            let steps = RAY_STEPS.iter().find(|s| s.hash == e.hash).expect("a walking program");
            assert_eq!(steps.checks.len(), e.walks.len(), "{:016x}", e.hash);
            assert!(steps.checks.iter().zip(e.walks).all(|(c, w)| c.0 < w.0 && w.0 - c.0 < 0x200), "{:016x}", e.hash);
        }
        // Only where the nodes are read past the directory: not on a card that traces the rays itself.
        assert!(NODE_LOADS.iter().all(|e| !super::super::lower::node_once(e.hash)));
        super::super::lower::TEST_NODE_READS.set(true);
        assert!(NODE_LOADS.iter().all(|e| super::super::lower::node_once(e.hash)));
        // The light probes' rays and the reflections' shadows stay as they were.
        assert!([0xf22a_76fc_b967_ee59, 0x0873_f80d_d84a_3c5c].into_iter().all(|h| !super::super::lower::node_once(h)));
        super::super::lower::TEST_NODE_READS.set(false);
    }

    /// What is read as the structures' is so only with their nodes: not on a card that traces the rays itself.
    #[test]
    fn the_structures_loads_go_with_their_nodes() {
        use super::super::lower;
        assert!(TREE_LOADS.is_sorted_by_key(|e| e.0));
        assert!(TREE_LOADS.iter().all(|e| !lower::tree_loads(e.0)));
        lower::TEST_NODE_READS.set(true);
        assert!(TREE_LOADS.iter().all(|e| lower::tree_loads(e.0)));
        // The light probes' rays read all they load so as it is, by a rule of their own; the reflections and their shadows stay as they were.
        assert!([0xf22a_76fc_b967_ee59, 0x0873_f80d_d84a_3c5c, 0x6d7f_e774_5ab9_c6d8].into_iter().all(|h| !lower::tree_loads(h)));
        lower::TEST_NODE_READS.set(false);
    }

    /// The title's own programs (`LARP_SHADER_CORPUS`, a private folder of containers) load by address as many times as was read
    /// there one by one.
    #[test]
    fn every_load_by_address_was_looked_at() {
        let Some(dir) = std::env::var_os("LARP_SHADER_CORPUS") else {
            return eprintln!("LARP_SHADER_CORPUS names no folder: skipped");
        };
        for &(h, count) in TREE_LOADS.iter().chain(TREE_LOADS_ASKED) {
            let bytes = std::fs::read(std::path::Path::new(&dir).join(format!("{h:016x}.bin"))).expect("the program is in the folder");
            let program = super::super::translated_program(&Container::parse(&bytes).unwrap()).expect("native code");
            let loads = crate::gfx10::decode(&program.code).unwrap().iter().filter(|i| i.text(false).trim().starts_with("global_")).count();
            assert_eq!(loads, count, "{h:016x}");
        }
    }
}

#[cfg(test)]
mod ray_steps_tests {
    use super::*;

    fn text(word: u32) -> String {
        let bytes: Vec<u8> = [word, 0xBF81_0000].into_iter().flat_map(u32::to_le_bytes).collect();
        crate::gfx10::decode(&bytes).unwrap()[0].text(false).trim().to_owned()
    }

    /// What the compare `line` says of the count `n` in `s<count>`, every other register the title's limit.
    fn says(line: &str, count: u8, n: u32) -> bool {
        let (name, rest) = line.split_once(' ').unwrap();
        let value = |a: &str| match a.trim() {
            a if a == format!("s{count}") => n,
            a if a.starts_with('s') => 0xffff,
            "-1" => u32::MAX,
            a => a.strip_prefix("0x").map_or_else(|| a.parse().unwrap(), |h| u32::from_str_radix(h, 16).unwrap()),
        };
        let (a, b) = rest.split_once(',').unwrap();
        let (a, b) = (value(a), value(b));
        match name.trim_start_matches("s_cmpk_").trim_start_matches("s_cmp_") {
            "lt_u32" => a < b,
            "gt_u32" => a > b,
            "le_u32" => a <= b,
            "ge_u32" => a >= b,
            "eq_u32" => a == b,
            "lg_u32" => a != b,
            other => panic!("{other}"),
        }
    }

    /// Each check answers below the new limit as the title's does below its own, and at the limit as the title's at the end.
    #[test]
    fn a_walk_ends_at_the_new_limit_as_the_titles_does_at_its_own() {
        assert!(RAY_STEPS.is_sorted_by_key(|e| e.hash));
        for e in RAY_STEPS {
            assert!(e.checks.is_sorted() && e.checks.iter().all(|c| c.0 + 4 <= e.len));
            for &(at, title, count) in e.checks {
                let (old, new) = (text(title), text(RaySteps::check(title, count, 48).unwrap()));
                let end = if old.ends_with("-1") { u32::MAX } else { 0xffff };
                assert_ne!(says(&old, count, 1), says(&old, count, end), "{old}");
                for n in [1, 2, 47] {
                    assert_eq!(says(&new, count, n), says(&old, count, 1), "{:016x} {at:#x} {old} / {new}", e.hash);
                }
                for n in [48, 49] {
                    assert_eq!(says(&new, count, n), says(&old, count, end), "{:016x} {at:#x} {old} / {new}", e.hash);
                }
            }
            // Behind the walks: cut short from the same count on, and the register is that of the copy.
            for &(_, title) in e.cut {
                let line = |words: [u32; 2]| {
                    let bytes: Vec<u8> = words.into_iter().chain([0xBF80_0000, 0xBF81_0000]).flat_map(u32::to_le_bytes).collect();
                    crate::gfx10::decode(&bytes).unwrap()[0].text(false).trim().to_owned()
                };
                let next = if title & 0x1FF == 0xFF { 0xFFFE } else { 0xBF80_0000 };
                let (old, new) = (line([title, next]), line(RaySteps::behind(title, next, 48).unwrap()));
                let count = old.rsplit(' ').next().unwrap();
                let wanted = if next == 0xFFFE { format!("v_cmp_lt_u32 vcc_lo, 47, {count}") } else { format!("v_cmp_le_u32 vcc_lo, 48, {count}") };
                assert_eq!(new.replace("lit(0x0000002f)", "47"), wanted, "{old}");
            }
            let mut code = vec![0u8; e.len];
            e.put(&mut code, 48);
            assert!(code.iter().all(|&b| b == 0));
        }
        assert_eq!([None, Some(""), Some("0"), Some(" 48 "), Some("3"), Some("99999"), Some("x")].map(ray_steps_of), [0, 0, 0, 48, 16, 64, 0]);
    }

    /// The history of a light probe's direction is moved by its excess, a small part at most, where the title moves it all the way.
    #[test]
    fn a_lamps_light_is_let_go_in_parts() {
        let [rule] = LAMP_HOLD_CODE else { panic!("one rule") };
        assert_eq!((rule.words.len(), rule.to - rule.from), (2, 12));
        let bytes: Vec<u8> = rule.words.iter().copied().chain([0xBF81_0000]).flat_map(u32::to_le_bytes).collect();
        assert_eq!(crate::gfx10::decode(&bytes).unwrap()[0].text(false).trim(), "v_med3_f32 v9, v9, 0, 0.15915494");
    }
}
