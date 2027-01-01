//! The console's own code as pipelines of AMD's driver, on an RX 5700 XT: `lgx_isa::navi10` makes the code fit for the card,
//! this puts it into a binary the driver takes. No compiler runs: the binary is that of a small program of our own
//! (`native-carrier.comp`), compiled once a wave size, with other code and other settings. The same way takes compute
//! programs that a better compiler than the driver's has finished ahead of time ([`Finished`]).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use ash::vk;
use lgx_isa::navi10::Code;

use crate::elf::{Elf, Value};
use crate::pipeline::GraphicsState;
use crate::spirv::{Module, Place, Taken, of_code, of_code_of, taken, taken_of};
use crate::{Device, Error, Result};

/// The driver counts a program's constants from this word of its user data on.
const PUSH: u64 = 3;
/// And the addresses of its descriptor sets from this one on.
const SETS: u64 = 70;
/// In a register's place in the driver's list: the address of the user data in memory.
const SPILLED: u64 = 0x1000_0002;
const UNUSED: u64 = 0xFFFF_FFFF;
const COMPUTE_USER_DATA_0: u64 = 0x2E40;
/// First of the scalar registers the opening uses, above all a compute program is given.
const OWN: u32 = 88;

/// A compute program and how it starts, from the console's `COMPUTE_PGM_RSRC2` and its header.
pub struct Compute<'a> {
    /// The title's program it is, for the driver to name after a loss ([`crate::lgxd`]).
    pub name: u128,
    pub code: &'a Code,
    pub wave64: bool,
    pub rsrc2: u32,
    pub threads: [u32; 3],
    pub float_mode: u8,
    /// The words of the title's user data are put into registers by the card's front end; else the program's first
    /// instructions read them from memory, as the driver's own compiler has it.
    pub registers: bool,
}

fn bad(what: &str) -> Error {
    Error::Pipeline(format!("the driver's binary: {what}"))
}

fn set(map: &mut Value, key: &str, to: Value) {
    if let Some(v) = map.get_mut(key) {
        *v = to;
    } else if let Value::Map(m) = map {
        m.push((Value::Str(key.into()), to));
    }
}

/// The instructions in front of a program: they read the `words` of its user data, which the driver has in memory from
/// word `first` on (the address is in register `spilled`), into the registers of their numbers, and put the `system`
/// registers, which come behind the driver's own `theirs`, behind the program's `user`.
fn opening(text: &mut Vec<u32>, first: u32, words: &[u32], spilled: u32, theirs: u32, user: u32, system: u32) {
    let mov = |to: u32, from: u32| 0xBE80_0300 | to << 16 | from;
    text.extend((0..system).map(|k| mov(OWN + k, theirs + k)));
    // The user data lies in the same 4 GiB as the code.
    text.push(0xBE80_1F00 | (OWN + 6) << 16); // s_getpc_b64
    text.push(mov(OWN + 6, spilled));
    for &r in words {
        text.extend([0xF400_0000 | r << 6 | (OWN + 6) >> 1, 0xFA00_0000 | 4 * (first + r)]);
    }
    if !words.is_empty() {
        text.push(0xBF8C_C07F); // s_waitcnt lgkmcnt(0)
    }
    text.extend((0..system).map(|k| mov(user + k, OWN + k)));
    while !text.len().is_multiple_of(16) {
        text.push(0xBF80_0000);
    }
}

fn opened(binary: &[u8]) -> Result<(Elf, Value)> {
    let from = binary.windows(4).position(|w| w == b"\x7fELF").ok_or_else(|| bad("no ELF"))?;
    let elf = Elf::parse(&binary[from..])?;
    let meta = elf.metadata()?;
    Ok((elf, meta))
}

/// The driver's count of user registers of a stage, and which of them has the address of the user data in memory.
fn user_registers(hw: &Value) -> Result<(u32, u32)> {
    let theirs = hw.get(".user_sgprs").and_then(Value::as_u64).ok_or_else(|| bad("no user registers"))? as u32;
    let spilled = hw.get(".user_data_reg_map").and_then(|m| m.items().iter().position(|v| v.as_u64() == Some(SPILLED))).ok_or_else(|| bad("no address of the constants"))? as u32;
    Ok((theirs, spilled))
}

/// How the driver starts the compute program of `carrier`: [`user_registers`].
fn start_of(carrier: &[u8]) -> Result<(u32, u32)> {
    let (_, meta) = opened(carrier)?;
    user_registers(meta.at(&["amdpal.pipelines", "0", ".hardware_stages", ".cs"]).ok_or_else(|| bad("no compute stage"))?)
}

/// What the card is told of a compute program.
struct Settings {
    rsrc2: u32,
    threads: [u32; 3],
    float_mode: u8,
    vgprs: u32,
    wave64: bool,
    ordered: bool,
    /// Whether a group may run on a pair of compute units; none: as the carrier has it.
    pair: Option<bool>,
}

/// `carrier` with the program `c` in place of its own.
pub fn compute_binary(carrier: &[u8], c: &Compute) -> Result<Vec<u8>> {
    let (theirs, spilled) = start_of(carrier)?;

    let user = c.rsrc2 >> 1 & 0x1F;
    let system: u32 = (7..11).map(|b| c.rsrc2 >> b & 1).sum();
    if c.rsrc2 & 1 != 0 || user + system > OWN || user > 16 {
        return Err(Error::Pipeline("a compute program that starts in a way not known here".into()));
    }
    let words: Vec<u32> = (0..user).filter(|&r| c.code.live >> r & 1 != 0).collect();
    let mut text: Vec<u32> = vec![0xBFA0_0003]; // s_inst_prefetch 3, as the driver's compiler begins
    if !c.registers {
        opening(&mut text, PUSH as u32, &words, spilled, theirs, user, system);
    }
    text.extend_from_slice(&c.code.words);
    let s = Settings { rsrc2: c.rsrc2, threads: c.threads, float_mode: c.float_mode, vgprs: c.code.vgprs.into(), wave64: c.wave64, ordered: true, pair: None };
    composed(carrier, &text, &s, c.registers.then_some(&words))
}

/// `carrier` with the code `text`; `registers`: the words of the user data the card's front end is to put into registers.
fn composed(carrier: &[u8], text: &[u32], c: &Settings, registers: Option<&[u32]>) -> Result<Vec<u8>> {
    let (mut elf, mut meta) = opened(carrier)?;
    let pipe = meta.at_mut(&["amdpal.pipelines", "0"]).ok_or_else(|| bad("no pipeline"))?;
    let bytes: Vec<u8> = text.iter().flat_map(|w| w.to_le_bytes()).collect();
    elf.set_code(&[("_amdgpu_cs_main", &bytes)])?;

    let hash = blake3::hash(&bytes);
    let word = |k: usize| u64::from_le_bytes(hash.as_bytes()[8 * k..8 * k + 8].try_into().expect("8 bytes"));
    set(pipe, ".internal_pipeline_hash", Value::Array(vec![Value::Uint(word(0)), Value::Uint(word(1) ^ u64::from(registers.is_some()))]));
    set(pipe, ".resource_hash", Value::Uint(word(2)));
    if let Some(shader) = pipe.at_mut(&[".shaders", ".compute"]) {
        set(shader, ".api_shader_hash", Value::Array(vec![Value::Uint(word(3)), Value::Uint(0)]));
    }
    if let Some(words) = registers {
        set(pipe, ".registers", Value::Map(words.iter().map(|&r| (Value::Uint(COMPUTE_USER_DATA_0 + u64::from(r)), Value::Uint(PUSH + u64::from(r)))).collect()));
        set(pipe, ".spill_threshold", Value::Uint(0xFFFF));
    }
    set(pipe, ".user_data_limit", Value::Uint(SETS + 3));
    let starts = pipe.get_mut(".compute_registers").ok_or_else(|| bad("no compute registers"))?;
    for (key, bit) in [(".tgid_x_en", 7), (".tgid_y_en", 8), (".tgid_z_en", 9), (".tg_size_en", 10)] {
        set(starts, key, Value::Bool(c.rsrc2 >> bit & 1 != 0));
    }
    set(starts, ".tidig_comp_cnt", Value::Uint(u64::from(c.rsrc2 >> 11 & 3)));
    let hw = pipe.at_mut(&[".hardware_stages", ".cs"]).ok_or_else(|| bad("no compute stage"))?;
    if let Some(words) = registers {
        set(hw, ".user_sgprs", Value::Uint(u64::from(c.rsrc2 >> 1 & 0x1F)));
        set(hw, ".user_data_reg_map", Value::Array((0..32).map(|r| Value::Uint(if words.contains(&r) { PUSH + u64::from(r) } else { UNUSED })).collect()));
    }
    set(hw, ".sgpr_count", Value::Uint(102));
    set(hw, ".vgpr_count", Value::Uint(c.vgprs.max(1).into()));
    set(hw, ".lds_size", Value::Uint(u64::from(c.rsrc2 >> 15 & 0x1FF) * 512));
    set(hw, ".float_mode", Value::Uint(c.float_mode.into()));
    set(hw, ".mem_ordered", Value::Bool(c.ordered));
    if let Some(pair) = c.pair {
        set(hw, ".wgp_mode", Value::Bool(pair));
    }
    set(hw, ".uses_uavs", Value::Bool(true));
    set(hw, ".writes_uavs", Value::Bool(true));
    set(hw, ".threadgroup_dimensions", Value::Array(c.threads.iter().map(|&t| Value::Uint(t.into())).collect()));
    set(hw, ".wavefront_size", Value::Uint(if c.wave64 { 64 } else { 32 }));
    elf.set_metadata(&meta)?;
    Ok(elf.write())
}

/// The carrier's words.
fn carrier() -> Vec<u32> {
    include_bytes!("native-carrier.spv").chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes"))).collect()
}

static CARRIERS: Mutex<Option<HashMap<bool, &'static Mutex<Taken>>>> = Mutex::new(None);

/// The pipeline of `c`.
pub fn compute(dev: &Arc<Device>, c: &Compute) -> Result<vk::Pipeline> {
    if let Some(d) = &dev.direct {
        return d.compute(dev, c);
    }
    carried(dev, c.wave64, |carrier| compute_binary(carrier, c))
}

/// The pipeline of what `make` makes of the driver's binary of the carrier.
fn carried(dev: &Arc<Device>, wave64: bool, make: impl FnOnce(&[u8]) -> Result<Vec<u8>>) -> Result<vk::Pipeline> {
    let theirs = {
        let mut all = CARRIERS.lock().unwrap_or_else(|e| e.into_inner());
        match all.get_or_insert_default().get(&wave64) {
            Some(t) => *t,
            None => {
                let t = taken(dev, &Module { stage: vk::ShaderStageFlags::COMPUTE, words: &carrier(), wave64 })?;
                let t: &'static Mutex<Taken> = Box::leak(Box::new(Mutex::new(t)));
                all.get_or_insert_default().insert(wave64, t);
                t
            }
        }
    };
    let theirs = theirs.lock().unwrap_or_else(|e| e.into_inner());
    of_code(dev, &theirs, &make(&theirs.data)?)
}

/// A compute module finished ahead of time for this card: lines of a name and numbers, the line `end`, and the code.
pub struct Finished<'a> {
    pub made: &'a [u8],
    pub wave64: bool,
    pub threads: [u32; 3],
}

/// What stands in the code for the high half of the addresses the driver gives by their low one.
const HIGH: u32 = 0x7EAD_BEEF;

fn told(made: &[u8]) -> Option<(HashMap<&str, Vec<u32>>, &[u8])> {
    let end = made.windows(5).position(|w| w == b"\nend\n")?;
    let lines = std::str::from_utf8(&made[..end]).ok()?.lines();
    let told = lines.map(|l| {
        let mut words = l.split_whitespace();
        Some((words.next()?, words.map(|n| n.parse().ok()).collect::<Option<_>>()?))
    });
    Some((told.collect::<Option<_>>()?, &made[end + 5..]))
}

/// `carrier` with the program `f` in place of its own. `high`: the high half of the driver's addresses; `words`: words of
/// the code to replace, and by what.
pub fn finished_binary(carrier: &[u8], f: &Finished, high: u32, words: &[(u32, u32)]) -> Result<Vec<u8>> {
    let (text, settings) = finished_text(f, start_of(carrier)?, high, words)?;
    composed(carrier, &text, &settings, None)
}

/// The code of [`finished_binary`] for a driver that starts it with `theirs` user registers, the address of the user data
/// in `spilled`, and what the card is told of it.
fn finished_text(f: &Finished, (theirs, spilled): (u32, u32), high: u32, words: &[(u32, u32)]) -> Result<(Vec<u32>, Settings)> {
    let odd = |what: &str| Error::Pipeline(format!("a finished program: {what}"));
    let (told, code) = told(f.made).ok_or_else(|| odd("not understood"))?;
    let of = |key: &str| told.get(key).and_then(|v| v.first()).copied();
    let need = |key: &str| of(key).ok_or_else(|| odd(key));
    let (rsrc1, rsrc2, user) = (need("rsrc1")?, need("rsrc2")?, need("user")?);
    if need("scratch")? != 0 || rsrc2 & 1 != 0 || rsrc2 >> 1 & 0x1F != user {
        return Err(odd("it starts in a way not known here"));
    }
    if code.len() % 4 != 0 || code.len() != need("code")? as usize {
        return Err(odd("its length"));
    }
    let system: u32 = (7..11).map(|b| rsrc2 >> b & 1).sum();

    // Where the program expects what: words of the user data, the address of the constants, and whether it runs on the
    // compute queue (then it leaves the samplers' border colours alone).
    let (mut loads, mut address, mut queue) = (Vec::new(), None, None);
    let (pushed, inline) = (need("udpush")?, need("udinline")?);
    for (key, at) in &told {
        let reg = *at.first().ok_or_else(|| odd("a line without numbers"))?;
        if let Some(k) = key.strip_prefix("set") {
            loads.push((reg, SETS as u32 + k.parse::<u32>().ok().filter(|k| *k < 3).ok_or_else(|| odd("a set"))?));
        } else if let Some(k) = key.strip_prefix("ud").and_then(|k| k.parse::<u32>().ok()) {
            if k == pushed {
                address = Some(reg);
            } else if k == inline {
                let mask = told.get("mask").filter(|m| m.len() <= 2).ok_or_else(|| odd("mask"))?;
                let bits = mask.iter().rev().fold(0u64, |a, &m| a << 32 | u64::from(m));
                let held = (0..64).filter(|w| bits >> w & 1 != 0);
                loads.extend(held.enumerate().map(|(n, w)| (reg + n as u32, PUSH as u32 + w)));
                if bits.count_ones() != at.get(1).copied().unwrap_or(0) {
                    return Err(odd("its constants"));
                }
            } else if k == 28 {
                queue = Some(reg);
            } else if k != 0 {
                // (0: the rings of the scratch memory it does not have.)
                return Err(odd("a register for something else"));
            }
        }
    }
    let last = loads.iter().map(|l| l.0).chain(address).chain(queue).max().unwrap_or(0).max(user + system);
    if last >= OWN {
        return Err(odd("too many registers"));
    }

    let mov = |to: u32, from: u32| 0xBE80_0300 | to << 16 | from;
    let own = OWN + 6;
    let mut text = vec![0xBFA0_0003]; // s_inst_prefetch 3
    text.extend((0..system).map(|k| mov(OWN + k, theirs + k)));
    text.extend([0xBE80_1F00 | own << 16, mov(own, spilled)]); // s_getpc_b64
    loads.sort_unstable();
    for &(to, word) in &loads {
        text.extend([0xF400_0000 | to << 6 | own >> 1, 0xFA00_0000 | 4 * word]);
    }
    if !loads.is_empty() {
        text.push(0xBF8C_C07F); // s_waitcnt lgkmcnt(0)
    }
    if let Some(to) = address {
        text.extend([0x8000_FF00 | to << 16 | own, 4 * PUSH as u32]); // s_add_u32
    }
    text.extend(queue.map(|to| mov(to, 0x81)));
    text.extend((0..system).map(|k| mov(user + k, OWN + k)));
    while !text.len().is_multiple_of(16) {
        text.push(0xBF80_0000);
    }
    let run = need("exec")? as usize / 4;
    let put = |w: u32| if w == HIGH { high } else { words.iter().find(|p| p.0 == w).map_or(w, |p| p.1) };
    text.extend(code.chunks_exact(4).enumerate().map(|(k, b)| {
        let w = u32::from_le_bytes(b.try_into().expect("4 bytes"));
        if k < run { put(w) } else { w }
    }));
    text.extend([0xBF9F_0000; 64]); // s_code_end, for the card reads ahead

    let s = Settings { rsrc2, threads: f.threads, float_mode: (rsrc1 >> 12) as u8, vgprs: need("vgprs")?, wave64: f.wave64, ordered: need("ordered")? != 0, pair: Some(need("wgp")? != 0) };
    Ok((text, s))
}

/// The pipeline of `f`: see [`finished_binary`].
pub fn finished(dev: &Arc<Device>, f: &Finished, high: u32, words: &[(u32, u32)]) -> Result<vk::Pipeline> {
    carried(dev, f.wave64, |carrier| finished_binary(carrier, f, high, words))
}

/// A pixel program: the console's code with its exports as they are for a full 32-bit target.
pub struct Pixel<'a> {
    /// As in [`Compute`].
    pub name: u128,
    pub wave64: bool,
    pub vgprs: u16,
    pub float_mode: u8,
    pub code: &'a [u8],
    /// Its user registers, and the word of the pushed ones that is the first of them.
    pub user: u32,
    pub first_word: u32,
    /// `SPI_PS_INPUT_ADDR`: what it starts with in vector registers.
    pub input_addr: u32,
    /// For each input of the console's: the location the stage before writes it at, or none and the default it then has.
    pub inputs: &'a [Input],
    /// For each target: where its export is in the code, and that export for each format.
    pub exports: &'a [(u8, u32, &'a [Vec<u32>])],
    /// The targets the pipeline writes, a bit each ([`written`]).
    pub targets: u8,
    /// Where its scalar loads find the first 4 GiB ([`lgx_isa::navi10::translate`]).
    pub low: Option<u8>,
    /// The title's `DB_SHADER_CONTROL`, and whether it runs once a sample. (For [`crate::direct`]; AMD's driver is told what
    /// the translated program's binary says.)
    pub db_shader_control: u32,
    pub per_sample: bool,
}

impl Pixel<'_> {
    /// The code for this card. `of`: for a target, the number of its export and the format that takes (0: nothing is exported).
    pub(crate) fn finished(&self, of: impl Fn(u8) -> Result<(u8, usize)>) -> Result<Code> {
        let mut code = self.code.to_vec();
        for &(target, at, forms) in self.exports {
            let (place, kind) = of(target)?;
            let mut form = forms.get(kind).ok_or_else(|| bad("an export format"))?.clone();
            // The export comes last in each form.
            let export = form.len().checked_sub(2).map(|k| &mut form[k]).filter(|w| kind == 0 || **w >> 26 == 0x3E).ok_or_else(|| bad("a form without its export"))?;
            if kind != 0 {
                *export = *export & !0x3F0 | u32::from(place) << 4;
            }
            for (k, w) in form.iter().enumerate() {
                code.get_mut(4 * (at as usize + k)..4 * (at as usize + k + 1)).ok_or_else(|| bad("an export"))?.copy_from_slice(&w.to_le_bytes());
            }
        }
        let code = lgx_isa::navi10::translate(&code, self.wave64, self.vgprs, self.low).map_err(|e| Error::Pipeline(e.to_string()))?;
        if code.nodes != 0 || self.user >= 32 || code.live >> (self.user + 1) & ((1 << (106 - self.user - 1)) - 1) != 0 || self.input_addr & 0x7F == 0 {
            return Err(Error::Pipeline("a pixel program that starts in a way not known here".into()));
        }
        Ok(code)
    }
}

/// The targets a pipeline of `state` writes; with a second source of the first one's blending (`dual`) that is number 1.
pub fn written(state: &GraphicsState, dual: bool) -> u8 {
    let own = state.targets.iter().take(8).enumerate().filter(|(_, (format, blend))| *format != vk::Format::UNDEFINED && !blend.write_mask.is_empty()).fold(0, |m, (k, _)| m | 1 << k);
    own | (u8::from(dual) & own) << 1
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Input {
    pub location: Option<u32>,
    pub default: u8,
    pub flat: bool,
    pub half: bool,
    pub second_half: bool,
}

/// Inputs our pixel carrier's array has.
const ARRAY: u32 = 31;

/// The pixel carrier for a stage before it that writes locations below `locations`.
fn pixel_carrier(locations: u32) -> Option<Vec<u32>> {
    let mut words: Vec<u32> = include_bytes!("native-pixel.spv").chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes"))).collect();
    // OpConstant: its value is the length of the array.
    let at = (5..words.len() - 3).find(|&k| words[k] == 4 << 16 | 43 && words[k + 3] == ARRAY)?;
    words[at + 3] = locations.clamp(1, ARRAY);
    (locations <= ARRAY).then_some(words)
}

/// The pixel stage the stages before `p` are compiled with.
pub fn carrier_of(p: &Pixel) -> Option<Vec<u32>> {
    pixel_carrier(p.inputs.iter().filter_map(|i| i.location).max().map_or(0, |l| l + 1))
}

/// What a pixel stage tells the card about its outputs and how it is run: of the translated program's binary.
const OF_OUTPUTS: [&str; 7] = [".cb_shader_mask", ".db_shader_control", ".spi_shader_col_format", ".spi_shader_z_format", ".ps_iter_sample", ".spi_baryc_cntl", ".aa_coverage_to_shader_select"];
/// The bits of `SPI_PS_INPUT_ADDR` by their names.
const ADDR: [&str; 16] = [
    ".persp_sample_ena", ".persp_center_ena", ".persp_centroid_ena", ".persp_pull_model_ena", ".linear_sample_ena", ".linear_center_ena", ".linear_centroid_ena", ".line_stipple_tex_ena",
    ".pos_x_float_ena", ".pos_y_float_ena", ".pos_z_float_ena", ".pos_w_float_ena", ".front_face_ena", ".ancillary_ena", ".sample_coverage_ena", ".pos_fixed_pt_ena",
];

/// `carrier`, the driver's binary of the stages before and [`pixel_carrier`], with the program `p` as its pixel stage;
/// `translated` is that of the whole pipeline as translated, which knows the targets.
pub fn pixel_binary(carrier: &[u8], translated: &[u8], p: &Pixel) -> Result<Vec<u8>> {
    let (mut elf, mut meta) = opened(carrier)?;
    let (_, known) = opened(translated)?;
    let known = known.at(&["amdpal.pipelines", "0"]).ok_or_else(|| bad("no pipeline"))?;
    let outputs = known.get(".graphics_registers").ok_or_else(|| bad("no registers"))?;
    let format = |k: u8| outputs.at(&[".spi_shader_col_format", &format!(".col_{k}_export_format")]).and_then(Value::as_u64).unwrap_or(0) as usize;
    // The driver numbers formats and exports without the gaps between the targets of its mask. (Where a program that discards
    // writes no target, it says it writes the first: that keeps room for the export that ends the program.)
    let masked = |k: u8| outputs.at(&[".cb_shader_mask", &format!(".output{k}_enable")]).and_then(Value::as_u64).unwrap_or(0) != 0;
    let written = |k: u8| p.targets >> k & 1 != 0 && masked(k);
    if (0..8).any(|k| written(k) && !p.exports.iter().any(|e| e.0 == k)) {
        return Err(Error::Pipeline("a target the program does not write".into()));
    }
    if outputs.get(".spi_shader_z_format").and_then(Value::as_u64).unwrap_or(0) > 1 {
        return Err(Error::Pipeline("a depth export with more than depth".into()));
    }
    let code = p.finished(|target| {
        let place = (0..target).filter(|&k| masked(k)).count() as u8;
        match if written(target) { format(place) } else { 0 } {
            0 if written(target) => Err(bad("a target without a format")),
            kind => Ok((place, kind)),
        }
    })?;

    let pipe = meta.at_mut(&["amdpal.pipelines", "0"]).ok_or_else(|| bad("no pipeline"))?;
    let hw = pipe.at_mut(&[".hardware_stages", ".ps"]).ok_or_else(|| bad("no pixel stage"))?;
    let (theirs, spilled) = user_registers(hw)?;
    let words: Vec<u32> = (0..p.user).filter(|&r| code.live >> r & 1 != 0).collect();
    let mut text = vec![0xBFA0_0003]; // s_inst_prefetch 3
    opening(&mut text, PUSH as u32 + p.first_word, &words, spilled, theirs, p.user, 1);
    text.extend_from_slice(&code.words);
    let bytes: Vec<u8> = text.iter().flat_map(|w| w.to_le_bytes()).collect();
    set(hw, ".sgpr_count", Value::Uint(102));
    set(hw, ".vgpr_count", Value::Uint(code.vgprs.max(1).into()));
    set(hw, ".float_mode", Value::Uint(p.float_mode.into()));
    set(hw, ".wavefront_size", Value::Uint(if p.wave64 { 64 } else { 32 }));
    for key in [".mem_ordered", ".uses_uavs", ".writes_uavs"] {
        set(hw, key, Value::Bool(true));
    }

    let registers = pipe.get_mut(".graphics_registers").ok_or_else(|| bad("no registers"))?;
    for key in OF_OUTPUTS {
        if let Some(v) = outputs.get(key) {
            set(registers, key, v.clone());
        }
    }
    let starts = Value::Map(ADDR.iter().enumerate().map(|(k, n)| (Value::Str((*n).into()), Value::Bool(p.input_addr >> k & 1 != 0))).collect());
    set(registers, ".spi_ps_input_addr", starts.clone());
    set(registers, ".spi_ps_input_ena", starts);
    let theirs = registers.get(".spi_ps_input_cntl").map(|v| v.items().to_vec()).unwrap_or_default();
    let none = theirs.first().cloned().ok_or_else(|| bad("no inputs"))?;
    // (A carrier the driver found nothing to do for reads nothing, and the stage before then sends nothing.)
    let sent = registers.at(&[".spi_vs_out_config", ".no_pc_export"]) != Some(&Value::Bool(true));
    if p.inputs.iter().any(|i| i.location.is_some()) && !sent {
        return Err(Error::Pipeline("inputs the stage before does not send".into()));
    }
    let mut inputs = Vec::new();
    for i in p.inputs {
        let mut v = match i.location {
            Some(l) => theirs.get(l as usize).cloned().ok_or_else(|| bad("an input it does not have"))?,
            None => none.clone(),
        };
        if i.location.is_none() {
            set(&mut v, ".offset", Value::Uint(0x20));
            set(&mut v, ".default_val", Value::Uint(i.default.into()));
        } else if v.get(".offset").and_then(Value::as_u64).is_none_or(|o| o >= 0x20) {
            return Err(Error::Pipeline("an input the stage before does not write".into()));
        }
        for (key, on) in [(".flat_shade", i.flat), (".fp16_interp_mode", i.half), (".attr0_valid", i.half), (".attr1_valid", i.second_half)] {
            set(&mut v, key, Value::Bool(on));
        }
        inputs.push(v);
    }
    let count = inputs.len() as u64;
    set(registers, ".spi_ps_input_cntl", Value::Array(if inputs.is_empty() { vec![none] } else { inputs }));
    let control = registers.get_mut(".spi_ps_in_control").ok_or_else(|| bad("no input control"))?;
    set(control, ".num_interps", Value::Uint(count));
    if let Some(v) = known.get(".ps_sample_mask") {
        set(pipe, ".ps_sample_mask", v.clone());
    }
    set(pipe, ".num_interpolants", Value::Uint(count.max(1)));
    set(pipe, ".user_data_limit", Value::Uint(PUSH + 70));
    elf.add_code("_amdgpu_ps_main", &bytes)?;

    // (Names of its own: all that is in it counts.)
    let mut all = Vec::new();
    meta.encode(&mut all);
    let hash = blake3::Hasher::new().update(&bytes).update(&all).finalize();
    let word = |k: usize| u64::from_le_bytes(hash.as_bytes()[8 * k..8 * k + 8].try_into().expect("8 bytes"));
    let pipe = meta.at_mut(&["amdpal.pipelines", "0"]).ok_or_else(|| bad("no pipeline"))?;
    set(pipe, ".internal_pipeline_hash", Value::Array(vec![Value::Uint(word(0)), Value::Uint(word(1))]));
    set(pipe, ".resource_hash", Value::Uint(word(2)));
    if let Some(shader) = pipe.at_mut(&[".shaders", ".pixel"]) {
        set(shader, ".api_shader_hash", Value::Array(vec![Value::Uint(word(3)), Value::Uint(0)]));
    }
    elf.set_metadata(&meta)?;
    Ok(elf.write())
}

/// The sources that decide what a pipeline with a program's own code is made of, beside `lgx_isa`'s.
pub const SOURCES: [&[u8]; 3] = [include_bytes!("native.rs"), include_bytes!("direct.rs"), include_bytes!("lgxd.rs")];

/// The pipeline of the stages `before` and the pixel program `p`, and where it is kept, if it is.
pub fn graphics(dev: &Arc<Device>, before: &[Module], state: &GraphicsState, translated: &[u8], p: &Pixel) -> Result<(vk::Pipeline, Option<Place>)> {
    if let Some(d) = &dev.direct {
        return d.graphics(dev, before, state, p);
    }
    let carrier = carrier_of(p).ok_or_else(|| Error::Pipeline("inputs past the last place".into()))?;
    let mut modules = before.to_vec();
    modules.push(Module { stage: vk::ShaderStageFlags::FRAGMENT, words: &carrier, wave64: p.wave64 });
    let theirs = taken_of(dev, &modules, Some(state))?;
    Ok((of_code_of(dev, &theirs, Some(state), &pixel_binary(&theirs.data, translated, p)?)?, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pixel_carrier_has_the_length_asked_for() {
        let of = |n| pixel_carrier(n).map(|w| w.iter().zip(pixel_carrier(ARRAY).unwrap()).filter(|(a, b)| **a != *b).map(|(a, _)| *a).collect::<Vec<_>>());
        assert_eq!([of(5), of(0), of(ARRAY), of(ARRAY + 1)], [Some(vec![5]), Some(vec![1]), Some(vec![]), None]);
    }

    fn made(lines: &str, code: &[u32]) -> Vec<u8> {
        let head = format!("code {}\nexec {0}\n{lines}end\n", 4 * code.len());
        head.into_bytes().into_iter().chain(code.iter().flat_map(|w| w.to_le_bytes())).collect()
    }

    const LINES: &str = "vgprs 5\nscratch 0\nwgp 1\nordered 0\nrsrc1 786432\nrsrc2 142\nuser 7\nset0 2\nset1 3\nud0 0 2\nud2 4 3\nudpush 1\nudinline 2\nmask 112\n";

    #[test]
    fn a_finished_program_says_how_it_starts() {
        let all = made(LINES, &[1, 2]);
        let (told, code) = told(&all).unwrap();
        assert_eq!((told["ud2"].as_slice(), told["mask"][0], code.len()), (&[4, 3][..], 112, 8));
        assert!(super::told(b"code 1\n").is_none() && super::told(b"code x\nend\n").is_none());
    }

    #[test]
    fn a_finished_program_gets_its_words_and_places() {
        let f = |made: &[u8]| {
            let text = finished_text(&Finished { made, wave64: true, threads: [8, 8, 1] }, (5, 2), 0x1234, &[(0xEED0_0000, 0x70)])?;
            Ok::<_, Error>(text.0)
        };
        let text = f(&made(LINES, &[HIGH, 7, 0xEED0_0000])).unwrap();
        let at = text.len() - 64 - 3;
        assert_eq!((at % 16, &text[at..at + 3]), (0, &[0x1234, 7, 0x70][..]));
        // Registers 2 and 3: the sets; 4 to 6: words 4 to 6 of the constants; 7: the group's number, from the driver's 5.
        for (to, word) in [(2, 70), (3, 71), (4, 7), (5, 8), (6, 9)] {
            assert!(text.windows(2).any(|w| w == [0xF400_0000 | to << 6 | 47, 0xFA00_0000 | 4 * word]), "{to}");
        }
        assert!(text.contains(&(0xBE80_0300 | OWN << 16 | 5)) && text.contains(&(0xBE80_0300 | 7 << 16 | OWN)));
        for (from, to) in [("scratch 0", "scratch 16"), ("ud0 0 2", "ud5 0 2"), ("mask 112", "mask 48"), ("set1 3", "set7 3"), ("set1 3", "set1 90")] {
            assert!(f(&made(&LINES.replace(from, to), &[7])).is_err(), "{to}");
        }
    }
}
