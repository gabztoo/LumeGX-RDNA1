//! Pixel programs that are not translated, behind a translated first stage: those written by hand
//! ([`super::super::ours`]) and the console's own code ([`super::super::native`]). Each finds its values in its own way, and the
//! first stage writes them so ([`Link::joined`], [`Link::to_code`]). What a mesh program writes ahead stays the same for all.
//!
//! Neither looks at the quad mask, so a draw with one has the translated program.

use std::collections::{BTreeSet, HashMap};
use std::sync::OnceLock;

use ash::vk;
use larp_shader::gfx10::{Fields, Operand, decode};
use larp_shader::native::console::{self, Console};
use larp_shader::native::{HwStage, StageIo};
use larp_shader::vulkan::{Link, Program, Target};
use lgx_vk::native::{Input, Pixel};
use lgx_vk::pipeline::{GraphicsState, Pipeline};
use lgx_vk::spirv::{Module, Place};

use super::{Extensions, Made, Stage, placed, refusal};
use crate::host::Host;
use crate::pso::key::Hash;
use crate::pso::spirv::{Graphics, PIXEL_WORDS, dual_source, settled};
use crate::pso::{admit, native, ours, translations};

/// The user words of the pixel program in `ps`.
pub(super) fn user_words(ps: &[u8]) -> Result<u32, String> {
    console::of(ps, HwStage::Ps).map(|c| c.user_words()).map_err(|e| e.to_string())
}

/// The locations and components a module of a stage has as inputs (1) or outputs (3).
pub(super) fn places(words: &[u32], storage: u32) -> BTreeSet<(u32, u32)> {
    const TYPE_VECTOR: u32 = 23;
    const TYPE_ARRAY: u32 = 28;
    const TYPE_POINTER: u32 = 32;
    const VARIABLE: u32 = 59;
    const DECORATE: u32 = 71;
    // How many components each type has: an array, those of one of its elements.
    let (mut types, mut variables, mut at) = (HashMap::new(), Vec::new(), HashMap::<u32, (Option<u32>, u32)>::new());
    let mut rest = &words[5..];
    while let Some((i, next)) = rest.first().and_then(|head| rest.split_at_checked((head >> 16).max(1) as usize)) {
        rest = next;
        match (i[0] & 0xFFFF, i.len()) {
            (TYPE_VECTOR, 4) => _ = types.insert(i[1], i[3]),
            (TYPE_ARRAY, 4) => _ = types.insert(i[1], types.get(&i[2]).copied().unwrap_or(1)),
            (TYPE_POINTER, 4) => _ = types.insert(i[1], types.get(&i[3]).copied().unwrap_or(1)),
            (VARIABLE, 4..) if i[3] == storage => variables.push((i[2], types.get(&i[1]).copied().unwrap_or(1))),
            (DECORATE, 4) if i[2] == 30 => at.entry(i[1]).or_default().0 = Some(i[3]),
            (DECORATE, 4) if i[2] == 31 => at.entry(i[1]).or_default().1 = i[3],
            _ => {}
        }
    }
    let located = variables.into_iter().filter_map(|(id, count)| at.get(&id).and_then(|&(location, first)| Some((location?, first, count))));
    located.flat_map(|(location, first, count)| (first..first + count).map(move |k| (location, k))).collect()
}

/// The program written by hand that stands for the pixel program of `g`, if what it reads is where `link` has it.
pub(super) fn written(host: &Host, g: &Graphics, link: &Link, two_sources: bool) -> Option<&'static ours::Program> {
    let p = ours::of(host, admit::index_name(g.pixel?)).filter(|_| !g.masked && !two_sources)?;
    fits(p, g.pixel?, link).then_some(p)
}

/// Whether `link` numbers its locations as the program `p`, which stands for `ps`, does: as the console its attributes.
pub(super) fn fits(p: &ours::Program, ps: &[u8], link: &Link) -> bool {
    let count = match console::of(ps, HwStage::Ps).map(|c| c.program.io) {
        Ok(StageIo::Ps { inputs, .. }) => inputs.iter().map(|i| u32::from(i.attr) + 1).max().unwrap_or(0),
        _ => return false,
    };
    link.locations() == count && places(&words_of(p), 1).iter().all(|p| p.0 < count)
}

/// Its module, with the samplers' stand-ins.
pub(super) fn words_of(p: &ours::Program) -> Vec<u32> {
    p.code.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

/// The colour targets it writes, a bit each.
pub(super) fn targets_of(words: &[u32]) -> u8 {
    places(words, 3).iter().filter(|p| p.0 < 8).fold(0, |all, p| all | 1 << p.0)
}

/// A pixel program in the console's own code, and what the stage before it and the card are told of it.
pub(super) struct Code {
    console: Console,
    pub link: Link,
    pub inputs: Vec<Input>,
    /// By the exports: the target of each.
    targets: Vec<u8>,
}

impl Code {
    /// That of the container `ps`, as the program in `first` feeds it.
    pub fn of(first: &[u8], ps: &[u8]) -> Result<Code, String> {
        let console = console::of(ps, HwStage::Ps).map_err(|e| e.to_string())?;
        let pixel = console.pixel.as_ref().ok_or("no pixel program")?;
        let read = attributes(&console.program.code, console.program.wave64)?;
        let (link, attributes) = Link::to_code(first, ps, read).map_err(|e| e.to_string())?;
        let inputs = attributes.iter().map(|a| Input { location: a.location, default: 0, flat: a.flat, half: a.half, second_half: a.second_half }).collect();
        // (The exports are numbered without the gaps between the targets.)
        let all: Vec<u8> = (0..8).filter(|k| pixel.shader_mask >> (4 * k) & 0xF != 0).collect();
        if all.len() != pixel.exports.len() {
            return Err("a target without an export of its own".into());
        }
        let targets = pixel.exports.iter().map(|e| all.get(usize::from(e.mrt)).copied().ok_or("an export for no target")).collect::<Result<_, _>>()?;
        Ok(Code { console, link, inputs, targets })
    }

    /// The pipeline of the modules `before` and this program, whose name is `name`; `translated`: the driver's binary of the
    /// whole pipeline as translated, which a driver of ours does without.
    fn pipeline(&self, host: &Host, name: u128, before: &[Module], state: &GraphicsState, two_sources: bool, translated: &[u8]) -> Result<(vk::Pipeline, Option<Place>), String> {
        let (c, StageIo::Ps { input_addr, db_shader_control, .. }, Some(pixel)) = (&self.console, &self.console.program.io, &self.console.pixel) else {
            return Err("no pixel program".into());
        };
        let exports: Vec<_> = pixel.exports.iter().zip(&self.targets).map(|(e, target)| (*target, e.offset, &e.forms[..])).collect();
        let p = Pixel {
            name, wave64: c.program.wave64, vgprs: c.program.vgprs, float_mode: c.float_mode, code: &c.code(), user: c.user_words(), first_word: PIXEL_WORDS as u32,
            input_addr: *input_addr, inputs: &self.inputs, exports: &exports, targets: lgx_vk::native::written(state, two_sources), low: host.low,
            db_shader_control: *db_shader_control, per_sample: pixel.per_sample,
        };
        lgx_vk::native::graphics(&host.dev, before, state, translated, &p).map_err(|e| e.to_string())
    }

    /// The targets it exports to, a bit each.
    fn written(&self) -> u8 {
        self.targets.iter().fold(0, |all, t| all | 1 << t)
    }
}

/// The attributes a pixel program's code reads, a bit each.
pub(super) fn attributes(code: &[u8], wave64: bool) -> Result<u64, String> {
    let mut read = 0;
    for i in decode(code).map_err(|e| e.to_string())? {
        let mut see = |o: &Operand| {
            if let Operand::Attr { index, .. } = o {
                read |= 1u64 << (index & 63);
            }
        };
        match i.fields(wave64) {
            Fields::Vintrp { attr, .. } => see(&attr),
            Fields::Valu(v) => v.src.iter().for_each(see),
            _ => {}
        }
    }
    Ok(read)
}

/// The vertex program before `code` and, for a rectangle list, the geometry program.
pub(super) fn before(target: &Target, has: Extensions, g: &Graphics, code: &Code) -> Result<(Program, Option<Vec<u32>>), String> {
    super::stages_before(target, has, g, &code.link, &super::link_of(g.first, g.pixel)?)
}

/// The modules of a pipeline, the first stage first.
fn modules<'a>(first: &'a Made, rect: Option<&'a [u32]>, pixel: Option<&'a Made>) -> Vec<Module<'a>> {
    let of = |stage, words, wave64| Module { stage, words, wave64 };
    let mut all = vec![of(vk::ShaderStageFlags::VERTEX, &first.words[..], first.wave64)];
    all.extend(rect.map(|words| of(vk::ShaderStageFlags::GEOMETRY, words, false)));
    all.extend(pixel.map(|p| of(vk::ShaderStageFlags::FRAGMENT, &p.words[..], p.wave64)));
    all
}

/// What decides how a program's own code is made fit for the card, beside the program: the sources, where its loads find the
/// first 4 GiB, and which header the driver takes.
pub fn code_key(host: &Host) -> Hash {
    static KEY: OnceLock<Hash> = OnceLock::new();
    *KEY.get_or_init(|| {
        let mut h = blake3::Hasher::new();
        for s in lgx_isa::SOURCES.into_iter().chain(lgx_vk::native::SOURCES) {
            // (The same file with other line ends is the same file.)
            let s: Vec<u8> = s.iter().copied().filter(|b| *b != b'\r').collect();
            h.update(&(s.len() as u64).to_le_bytes()).update(&s);
        }
        h.update(format!("{:?} {:?}", host.low, host.dev.direct.as_ref().map(|d| d.version)).as_bytes());
        // (The driver's own switches for such code are in its keys, which a link does not ask.)
        for name in ["LGXD_NATIVE", "LGXD_NATIVE_CHECK", "LGXD_NATIVE_PREFETCH"] {
            h.update(std::env::var(name).unwrap_or_default().as_bytes()).update(b"\n");
        }
        *h.finalize().as_bytes()
    })
}

/// The pipeline of `g` if its pixel program is to run in the console's own code; else none.
/// A driver of ours takes that code alone. AMD's wants the whole pipeline translated first, whose binary says how the
/// targets are written; it is also what runs where the code is not taken.
pub fn in_code(host: &Host, g: &Graphics, state: &GraphicsState) -> Option<Result<Pipeline, String>> {
    let ps = g.pixel.filter(|ps| !g.masked && native::wanted(host, ps) && ours::of(host, admit::index_name(ps)).is_none())?;
    let two = dual_source(state);
    let alone = host.dev.direct.is_some();
    let fresh = || {
        // (In here: a pipeline found by its link asks the store for nothing else, by which it is known from run to run.)
        let found = super::asked(host, g, Some(two)).map_err(super::refused)?;
        let code = Code::of(g.first, ps).and_then(|code| {
            let (first, rect) = before(found.target, found.has, g, &code)?;
            Ok((placed(host, &first)?, rect, code))
        });
        let pipeline = |translated: &[u8]| {
            let (first, rect, code) = code.as_ref().map_err(Clone::clone)?;
            let state = &settled(state, code.written());
            let (raw, place) = code.pipeline(host, admit::index_name(ps), &modules(first, rect.as_deref(), None), state, two, translated)?;
            if alone && !native::trial() {
                translations::note_kept(place, state);
            }
            Ok(raw)
        };
        if alone && !native::trial() {
            match pipeline(&[]) {
                Ok(raw) => return Ok(lgx_vk::spirv::of_raw(raw, false)),
                Err(why) => tracing::info!("lgx native: {}", refusal(Stage::Pixel, ps, why)),
            }
        }
        let m = super::graphics(host, g, two)?;
        let (made, key) = translations::placed(host, &modules(&m.first, m.rect.as_deref(), m.pixel.as_ref()), Some(&settled(state, m.targets)))?;
        if alone && native::trial() {
            native::beside_pixel(ps, made.raw, pipeline(&[]));
        } else if !alone {
            let translated = key.and_then(|k| lgx_vk::spirv::binary_of(&k)).ok_or_else(|| "the driver's binary is not kept".to_string());
            native::beside_pixel(ps, made.raw, translated.and_then(|b| pipeline(&b)));
        }
        Ok(made)
    };
    // (With AMD's driver, or both made, no link: it would know of the translated pipeline alone.)
    let linked = alone && !native::trial();
    let wanted = if linked { translations::Wanted::in_code(g, state, code_key(host)) } else { translations::Wanted::graphics(g, state) };
    Some(translations::made(host, &wanted, linked, fresh))
}
