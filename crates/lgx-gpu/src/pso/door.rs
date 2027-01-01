//! The way to our translator (`larp_shader::vulkan`) from this layer: what it is told of the card ([`target`]), and what
//! becomes of a program it refuses: the pipeline is missing, and the log names it.
//!
//! What a translated program and the layer agree on:
//!
//! | | here | there |
//! |---|---|---|
//! | push words | the title's user words from 0, a spilled table's address in words 0 and 1; none past [`PUSH_WORDS`] | `rec/draw.rs`, `lgx_vk::route` (256 bytes) |
//! | descriptors | sets 0 (resources), 1 (the second half of a pair) and 2 (samplers), binding 0 of each, by the slot in the view | `lgx_vk::route` |
//! | slots | resources of 32 bytes and samplers of 16, both from the view's start: no word says where | `HeapView::base`, which must be [`VIEW`] |
//! | an address out of the title's memory | the page of zeros for a read, the page in front of it for a write | `lgx_isa::frame::ZERO_PAGE_VA`, `spirv::SINK_VA` |
//! | samplers of constant words | specialisation constants, number n for sampler n | nothing is specialised: [`fill_samplers`] writes their slots into the module |
//! | a dispatch by a number of threads | the word [`THREADS_WORD`](super::builder::THREADS_WORD), all lanes on for `u32::MAX` | `rec/draw.rs` |
//! | a pixel program | its user words from [`PIXEL_WORDS`](super::spirv::PIXEL_WORDS); behind the title's the quad mask of the draw ([`quad_word`]) | `rec/draw.rs` |
//! | vertex buffers | their table's address in words 0 and 1: 32 descriptors, then 32 sizes | `spirv::VertexTable` |
//! | values between the stages | [`vulkan::Link`], the same for both programs and for what stands between them (a rectangle list's geometry program) | nobody else has to know |
//! | a mesh program | a compute program that writes records, and a vertex program that draws them | `rec/own_stream.rs`, `rec/stream.rs` |
//! | the wave | what the program needs, else the console's | `Module::wave64`: always asked for |

mod pixel;
pub use pixel::{code_key, in_code};

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use larp_shader::FourCC;
use larp_shader::native::{HwStage, NativeProgram};
use larp_shader::vulkan::{self, Drawn, Element, Link, Program, Target};
use lgx_vk::card::Generation;
use lgx_vk::device::FloatControls;

use super::key::Hash;
use super::spirv::Graphics;
use super::template::InputElement;
use super::translations;
use crate::host::Host;
use crate::rec::own_stream;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Compute,
    Pixel,
    Vertex,
    Mesh,
}

const STAGES: [(Stage, &str); 4] = [(Stage::Compute, "compute"), (Stage::Pixel, "pixel"), (Stage::Vertex, "vertex"), (Stage::Mesh, "mesh")];

/// Push words of every stage: what the layouts of the descriptor buffer have.
const PUSH_WORDS: u32 = super::spirv::WORDS as u32;
/// Push word with the pixels of each quad a draw hides: the pixel program's user word 30. The title's pixel
/// programs have 30 at most ([`programs_of`] holds them to it), and user word 31 is the zero of `rec/draw.rs`.
const QUAD_WORD: usize = super::spirv::PIXEL_WORDS + USER_WORDS as usize;
const USER_WORDS: u32 = 30;
/// Where the view of the title's heaps begins: its low memory, 2 GiB long.
const VIEW: u64 = 1 << 31;

// (The translator has these places in it.)
const _: () = assert!(PUSH_WORDS == Target::RX_5000.push_words && super::spirv::PIXEL_WORDS == 32);
const _: () = assert!(super::builder::THREADS_WORD + 3 <= PUSH_WORDS as usize && Target::RX_5000.resource_base as u64 == VIEW);
const _: () = assert!(crate::mem::WINDOW.start == 0x40_0000_0000 && crate::mem::WINDOW.end == 0x80_0000_0000);
const _: () = assert!(lgx_isa::frame::ZERO_PAGE_VA == 0x7F_FFC0_0000);

/// The push word with the quad mask of a draw (`LGX_QUAD_MASK`), if this run's draws have one.
pub fn quad_word() -> Option<usize> {
    static WORD: OnceLock<Option<usize>> = OnceLock::new();
    *WORD.get_or_init(|| (super::spirv::on() && larp_core::switch::on("LGX_QUAD_MASK")).then_some(QUAD_WORD))
}

/// Whether the pipeline of `g`, whose draws have a quad mask, is made with one: where a program has no word left for it the
/// draws go without.
pub fn masks(host: &Host, g: &Graphics) -> bool {
    asked(host, g, None).is_ok()
}

/// What the translator has to know of a run.
#[derive(Clone, Copy)]
struct Facts {
    generation: Option<Generation>,
    floats: FloatControls,
    /// The title's descriptors are read through a descriptor buffer.
    buffer: bool,
    /// Where the view of the title's heaps begins, how long it is, and where the title's low memory is.
    view: u64,
    len: u64,
    low: u64,
}

/// The target of every program of a run: the one place it is made in.
fn target_of(f: &Facts) -> Result<Target, String> {
    let generation = f.generation.ok_or("the card's generation is not known")?;
    if generation == Generation::Gfx12 {
        return Err("the card has samplers and trees of another form than the console".into());
    }
    if !f.buffer {
        return Err("the driver has no descriptor buffers".into());
    }
    if (f.view, f.len, f.low) != (VIEW, VIEW, VIEW) {
        return Err(format!("the title's low memory lies at {:#x}, the view of its heaps at {:#x}, {:#x} long", f.low, f.view, f.len));
    }
    // (Bit 0: 16-bit floats, bit 1: those of 32. Not those of 64: a mode for them makes every module ask for doubles.)
    let [half, single, _] = f.floats.keeps_special;
    let halves = u8::from(f.floats.exact_halves());
    Ok(Target {
        rdna1: generation == Generation::Gfx10_1,
        push_words: PUSH_WORDS,
        threads_word: Some(super::builder::THREADS_WORD as u32),
        records_word: super::spirv::STREAM_ADDRESS as u32,
        place_word: super::spirv::STREAM_BASE as u32,
        quad_mask_word: QUAD_WORD as u32,
        keep_nans: u8::from(half) | u8::from(single) << 1,
        keep_denormals: halves,
        flush_denormals: u8::from(f.floats.flushes_32_alone()) << 1,
        to_nearest: halves,
        cheaper: super::spirv::cheaper(),
        ..Target::RX_5000
    })
}

/// The target of this run, or why it has none.
pub fn target(host: &Host) -> Result<&'static Target, String> {
    static TARGET: OnceLock<Result<Target, String>> = OnceLock::new();
    let target = TARGET.get_or_init(|| {
        let view = host.memory.heap().ok_or("no view of the title's heaps")?;
        let target = target_of(&Facts {
            generation: host.dev.caps.card.generation,
            floats: host.dev.caps.floats,
            buffer: host.dev.buffer_route.is_some(),
            view: view.base,
            len: view.len,
            low: crate::mem::title().g_range().start,
        });
        match &target {
            Ok(t) => tracing::info!(target = ?t, "lgx: the title's programs are translated for this card"),
            Err(why) => tracing::error!("lgx: no program of the title's can be translated in this run: {why}"),
        }
        target
    });
    target.as_ref().map_err(Clone::clone)
}

/// A translated program: its SPIR-V, and whether it runs 64 lanes a wave.
pub struct Made {
    pub words: Vec<u32>,
    pub wave64: bool,
}

/// Writes the slot of each sampler of constant words into `words`: the value of the specialisation constant with its
/// number. `slot` is asked for those the program has, by number.
fn fill_samplers(words: &mut [u32], mut slot: impl FnMut(u32) -> Result<u32, String>) -> Result<(), String> {
    const DECORATE: u32 = 71;
    const SPEC_ID: u32 = 1;
    const SPEC_CONSTANT: u32 = 50;
    let (mut at, mut numbers) = (5, Vec::new());
    while let Some(&head) = words.get(at) {
        match (head & 0xFFFF, head >> 16) {
            (DECORATE, 4) if words[at + 2] == SPEC_ID => numbers.push((words[at + 1], words[at + 3])),
            (SPEC_CONSTANT, 4) => {
                if let Some((_, n)) = numbers.iter().find(|(id, _)| *id == words[at + 2]) {
                    words[at + 3] = slot(*n)?;
                }
            }
            _ => {}
        }
        at += (head >> 16).max(1) as usize;
    }
    Ok(())
}

/// `p` with its samplers where the layer puts them.
fn filled(p: &Program, mut literal: impl FnMut([u32; 4]) -> Option<u32>) -> Result<Made, String> {
    let mut words = p.words.clone();
    fill_samplers(&mut words, |n| {
        let (words, _) = p.samplers.get(n as usize).ok_or("a sampler without words")?;
        literal(*words).ok_or_else(|| "no slot left for a sampler".into())
    })?;
    Ok(Made { wave64: p.wave.unwrap_or(p.console_wave) == 64, words })
}

fn placed(host: &Host, p: &Program) -> Result<Made, String> {
    filled(p, |words| {
        let slot = super::spirv::literal(host, words);
        translations::note_sampler(slot, words);
        slot
    })
}

/// The compute program `cs`.
pub fn compute(host: &Host, cs: &[u8]) -> Result<Made, String> {
    let target = target(host)?;
    let trees = by_nodes(cs);
    // (The title's trees are walked by their nodes; those programs are then made for the card's own.)
    let made = if trees && crate::trees::cell_base().is_some() {
        Err("it reads the title's ray-tracing trees, which this run has in the card's form".into())
    } else {
        vulkan::translate(cs, target).map_err(|e| e.to_string()).and_then(|p| placed(host, &p))
    };
    match made {
        Ok(made) => {
            count(Stage::Compute);
            crate::mem::report::WALKERS.fetch_add(trees.into(), Ordering::Relaxed);
            Ok(made)
        }
        Err(why) => Err(refused(refusal(Stage::Compute, cs, why))),
    }
}

/// The console's programs in a container.
fn programs(container: &[u8]) -> Result<Vec<NativeProgram>, String> {
    let c = larp_shader::Container::parse(container).map_err(|e| e.to_string())?;
    larp_shader::native_programs(c.part(FourCC::DXIL).ok_or("no DXIL part")?.data).map_err(|e| e.to_string())
}

/// The stage of the program in `container`.
pub fn stage_of(container: &[u8]) -> Result<Stage, String> {
    let stage = |p: &NativeProgram| match p.stage {
        HwStage::Cs => Some(Stage::Compute),
        HwStage::Ps => Some(Stage::Pixel),
        HwStage::Ms => Some(Stage::Mesh),
        HwStage::Vs => Some(Stage::Vertex),
        _ => None,
    };
    programs(container)?.iter().find_map(stage).ok_or_else(|| "no program of a stage that is translated".into())
}

/// Whether the program walks a ray-tracing tree of the title's by itself, or builds one. Says yes too often rather than too seldom.
fn by_nodes(container: &[u8]) -> bool {
    programs(container).map_or(true, |p| larp_shader::emit::light::by_light(container, &p))
}

/// Programs of each stage translated in this run.
static MADE: [AtomicU64; STAGES.len()] = [const { AtomicU64::new(0) }; STAGES.len()];
/// Programs that were refused, each named once.
static REFUSED: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// Counts a translated program, and says now and then how many there are.
fn count(stage: Stage) {
    MADE[stage as usize].fetch_add(1, Ordering::Relaxed);
    let made = MADE.iter().map(|m| m.load(Ordering::Relaxed)).sum::<u64>();
    if made.is_power_of_two() || made.is_multiple_of(256) {
        let of = STAGES.iter().map(|&(s, name)| format!("{name} {}", MADE[s as usize].load(Ordering::Relaxed))).collect::<Vec<_>>().join(", ");
        let refused = REFUSED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(0, HashSet::len);
        tracing::info!(refused, "lgx: programs translated: {of}");
    }
}

/// What the log says of the program of `stage` in `container` that is refused because of `why`.
fn refusal(stage: Stage, container: &[u8], why: impl std::fmt::Display) -> String {
    format!("{} {:032x}: {why}", STAGES[stage as usize].1, super::admit::index_name(container))
}

/// Names a refused program once.
fn refused(why: String) -> String {
    if REFUSED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(why.clone()) {
        tracing::warn!("lgx: a program is refused, its pipeline is missing: {why}");
    }
    why
}

/// The programs of a graphics pipeline.
struct Programs {
    /// The vertex program, or the one that draws a mesh program's records.
    first: Program,
    /// The mesh program as a compute program.
    half: Option<Program>,
    /// The geometry program of a rectangle list.
    rect: Option<Vec<u32>>,
    pixel: Option<PixelProgram>,
}

enum PixelProgram {
    Translated(Program),
    /// By hand, in the place of the title's.
    Written(&'static super::ours::Program),
}

/// What a card may lack of what programs declare: what it has, or what a program asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Extensions {
    /// `VK_AMD_shader_explicit_vertex_parameter`: the values of a triangle's vertices.
    explicit_vertex: bool,
    /// `VK_EXT_shader_stencil_export`.
    stencil_export: bool,
    /// `shaderDrawParameters`: the first vertex and instance of a draw.
    draw_parameters: bool,
}

impl Extensions {
    /// The card's, as the device was made.
    fn of_card(host: &Host) -> Extensions {
        static DRAW_PARAMETERS: OnceLock<bool> = OnceLock::new();
        // (The device is made with every feature of these the card has.)
        let draw_parameters = *DRAW_PARAMETERS.get_or_init(|| {
            let mut f11 = ash::vk::PhysicalDeviceVulkan11Features::default();
            let mut all = ash::vk::PhysicalDeviceFeatures2::default().push_next(&mut f11);
            // SAFETY: the device's own instance and card, and a chain of structures that live to the end of the call.
            unsafe { host.dev.instance.get_physical_device_features2(host.dev.pd, &mut all) };
            f11.shader_draw_parameters != 0
        });
        Extensions { explicit_vertex: host.dev.caps.card.amd_barycentric, stencil_export: host.dev.stencil_export, draw_parameters }
    }

    /// What `words` asks for.
    fn asked_by(words: &[u32]) -> Extensions {
        const EXTENSION: u32 = 10;
        const MEMORY_MODEL: u32 = 14;
        const CAPABILITY: u32 = 17;
        const EXPLICIT_VERTEX: &str = "SPV_AMD_shader_explicit_vertex_parameter";
        let (mut at, mut all) = (5, Extensions::default());
        while let Some(&head) = words.get(at) {
            let (op, end) = (head & 0xFFFF, (at + (head >> 16).max(1) as usize).min(words.len()));
            match op {
                // (They all stand in front of it.)
                MEMORY_MODEL => break,
                CAPABILITY => {
                    all.stencil_export |= words[at + 1] == 5013;
                    all.draw_parameters |= words[at + 1] == 4427;
                }
                EXTENSION => all.explicit_vertex |= words[at + 1..end].iter().flat_map(|w| w.to_le_bytes()).take_while(|b| *b != 0).eq(EXPLICIT_VERTEX.bytes()),
                _ => {}
            }
            at = end;
        }
        all
    }

    /// What a program that asks for `of` does not get.
    fn lacks(self, of: Extensions) -> Option<&'static str> {
        let all = [
            (self.explicit_vertex, of.explicit_vertex, "the card does not show it the vertices of a triangle"),
            (self.stencil_export, of.stencil_export, "the card takes no stencil value from it"),
            (self.draw_parameters, of.draw_parameters, "the card does not tell it a draw's first vertex and instance"),
        ];
        all.into_iter().find(|(has, asks, _)| *asks && !has).map(|l| l.2)
    }
}

fn link_of(first: &[u8], pixel: Option<&[u8]>) -> Result<Link, String> {
    pixel.map_or(Ok(Link::default()), |ps| Link::between(first, ps).map_err(|e| refusal(Stage::Pixel, ps, e)))
}

fn elements(layout: &[InputElement]) -> Vec<Element> {
    layout.iter().map(|e| Element { name: e.name.clone(), index: e.index, format: e.format as u32, slot: e.slot, offset: e.offset, per_instance: e.class == 1, step: e.step }).collect()
}

/// Whether a card with `has` runs `p` in a stage that draws: that cannot be told how wide its waves are.
fn runs(has: Extensions, p: &Program) -> Result<(), vulkan::Refusal> {
    match p.wave.map(|_| "it depends on how wide the waves are").or_else(|| has.lacks(Extensions::asked_by(&p.words))) {
        Some(why) => Err(vulkan::Refusal::Vulkan(why.into())),
        None => Ok(()),
    }
}

/// The programs of `g` before its pixel program, which has its values by `link`: [`Programs::first`] and, for a rectangle list, the
/// geometry program. What a mesh program writes ahead is for the link `kept`.
fn stages_before(target: &Target, has: Extensions, g: &Graphics, link: &Link, kept: &Link) -> Result<(Program, Option<Vec<u32>>), String> {
    let of_first = |e: vulkan::Refusal| refusal(if g.mesh { Stage::Mesh } else { Stage::Vertex }, g.first, e);
    let first = if g.mesh {
        let words = own_stream::drawing(g.first, kept, link, target).map_err(of_first)?;
        Program { words, wave: None, console_wave: 32, threads: [0; 3], samplers: Vec::new(), targets: 0 }
    } else {
        let drawn = Drawn { link: link.clone(), fetch: elements(g.layout), ..Drawn::default() };
        vulkan::translate_drawn(g.first, target, &drawn).map_err(of_first)?
    };
    runs(has, &first).map_err(of_first)?;
    let rect = if g.rect && !g.mesh { Some(link.rectangles(g.first).map_err(of_first)?) } else { None };
    Ok((first, rect))
}

/// The programs of `g`, or the one that is refused. `two_sources`: its first target blends with a second colour. `written`: the
/// program by hand that stands for its pixel program.
fn programs_of(target: &Target, has: Extensions, g: &Graphics, two_sources: bool, written: Option<&'static super::ours::Program>) -> Result<Programs, String> {
    let link = link_of(g.first, g.pixel)?;
    let half = if g.mesh { Some(own_stream::ahead(g.first, &link, target).map_err(|e| refusal(Stage::Mesh, g.first, e))?) } else { None };
    if let Some(p) = written {
        let (first, rect) = stages_before(target, has, g, &link.clone().joined(), &link)?;
        return Ok(Programs { first, half, rect, pixel: Some(PixelProgram::Written(p)) });
    }
    let (first, rect) = stages_before(target, has, g, &link, &link)?;
    let pixel = g.pixel.map(|ps| {
        let of_pixel = |e: vulkan::Refusal| refusal(Stage::Pixel, ps, e);
        if g.masked && pixel::user_words(ps)? > USER_WORDS {
            return Err(refusal(Stage::Pixel, ps, "the quad mask has the place of one of its user words"));
        }
        let p = vulkan::translate_drawn(ps, target, &Drawn { link, two_sources, masked: g.masked, ..Drawn::default() }).map_err(of_pixel)?;
        runs(has, &p).map_err(of_pixel)?;
        // (The fourth corner is no vertex of the title's.)
        if rect.is_some() && Extensions::asked_by(&p.words).explicit_vertex {
            return Err(refusal(Stage::Pixel, ps, "it reads the vertices of a rectangle"));
        }
        Ok(PixelProgram::Translated(p))
    });
    Ok(Programs { first, half, rect, pixel: pixel.transpose()? })
}

/// A hash of all that [`programs_of`] goes by, but for the second colour.
fn set_key(target: &Target, has: Extensions, g: &Graphics, written: Option<&super::ours::Program>) -> Hash {
    let mut h = blake3::Hasher::new();
    h.update(b"lgx-own-set-1").update(&sources()).update(&vulkan::key(g.first, target)).update(&g.pixel.map_or([0; 32], |p| vulkan::key(p, target)));
    h.update(format!("{has:?} {} {} {} {:?}", g.mesh, g.rect, g.masked, elements(g.layout)).as_bytes());
    if let Some(p) = written {
        h.update(b"written").update(p.code);
    }
    *h.finalize().as_bytes()
}

type Last = (Hash, bool, Rc<Result<Programs, String>>);

thread_local! {
    /// The programs made last on this thread: the two pipelines of a mesh program are asked for one behind the other.
    static LAST: RefCell<Option<Last>> = const { RefCell::new(None) };
}

/// A pipeline whose programs were asked for: what they are made of and for.
struct Asked {
    key: Hash,
    target: &'static Target,
    has: Extensions,
    written: Option<&'static super::ours::Program>,
}

impl Asked {
    /// [`programs_of`], or what it was the last time. `two_sources`: none where it does not matter.
    fn programs(&self, g: &Graphics, two_sources: Option<bool>) -> Rc<Result<Programs, String>> {
        let last = LAST.with_borrow(|l| l.as_ref().filter(|(key, two, _)| *key == self.key && two_sources.is_none_or(|t| t == *two)).map(|l| Rc::clone(&l.2)));
        last.unwrap_or_else(|| {
            let two = two_sources.unwrap_or(false);
            let made = Rc::new(programs_of(self.target, self.has, g, two, self.written));
            if made.is_ok() {
                count(if g.mesh { Stage::Mesh } else { Stage::Vertex });
                if g.pixel.is_some() {
                    count(Stage::Pixel);
                }
            }
            LAST.set(Some((self.key, two, Rc::clone(&made))));
            made
        })
    }
}

/// What the programs of `g` are made of, or why one of them is refused. What is found is kept with the early keys
/// ([`translations::decided`]): who finds its pipeline there has nothing translated.
fn asked(host: &Host, g: &Graphics, two_sources: Option<bool>) -> Result<Asked, String> {
    let (target, has) = (target(host)?, Extensions::of_card(host));
    // (Where nobody says whether there is a second colour, it does not matter: what a mesh program writes ahead.)
    let written = g.pixel.and_then(|ps| link_of(g.first, Some(ps)).ok()).and_then(|link| pixel::written(host, g, &link, two_sources.unwrap_or(false)));
    let asked = Asked { key: set_key(target, has, g, written), target, has, written };
    translations::decided(&asked.key, || asked.programs(g, two_sources).as_ref().as_ref().map(|_| ()).map_err(Clone::clone)).map(|()| asked)
}

/// A graphics pipeline's modules, but for a mesh program's own ([`half`]).
pub struct Modules {
    pub first: Made,
    pub rect: Option<Vec<u32>>,
    pub pixel: Option<Made>,
    /// The colour targets the pixel program writes, a bit each.
    pub targets: u8,
}

/// The modules of `g`.
pub fn graphics(host: &Host, g: &Graphics, two_sources: bool) -> Result<Modules, String> {
    let made = asked(host, g, Some(two_sources)).map_err(refused)?.programs(g, Some(two_sources));
    let p = made.as_ref().as_ref().map_err(Clone::clone)?;
    Ok(Modules {
        first: placed(host, &p.first)?,
        rect: p.rect.clone(),
        pixel: match &p.pixel {
            Some(PixelProgram::Translated(p)) => Some(placed(host, p)?),
            Some(PixelProgram::Written(p)) => Some(Made { words: super::ours::words(host, p)?, wave64: p.wave64 }),
            None => None,
        },
        targets: match &p.pixel {
            Some(PixelProgram::Translated(p)) => p.targets,
            Some(PixelProgram::Written(p)) => pixel::targets_of(&pixel::words_of(p)),
            None => 0,
        },
    })
}

/// What the recorder has to know of the records of the mesh program of `g`.
pub fn records(host: &Host, g: &Graphics) -> Result<own_stream::Own, String> {
    target(host)?;
    own_stream::layout(g.first, &link_of(g.first, g.pixel)?).map_err(|e| e.to_string())
}

/// The compute program that writes them.
pub fn half(host: &Host, g: &Graphics) -> Result<Made, String> {
    let made = asked(host, g, None).map_err(refused)?.programs(g, None);
    let p = made.as_ref().as_ref().map_err(Clone::clone)?;
    placed(host, p.half.as_ref().ok_or("no mesh program")?)
}

/// A hash of the sources that decide what the translator is asked and what is made of its answer.
pub fn sources() -> Hash {
    static SOURCES: OnceLock<Hash> = OnceLock::new();
    *SOURCES.get_or_init(|| {
        let mut h = blake3::Hasher::new();
        let all = [
            &include_bytes!("door.rs")[..], include_bytes!("door/pixel.rs"), include_bytes!("spirv.rs"), include_bytes!("builder.rs"),
            include_bytes!("translations.rs"), include_bytes!("../rec/own_stream.rs"),
        ];
        for s in all {
            // (The same file with other line ends is the same file.)
            let s: Vec<u8> = s.iter().copied().filter(|b| *b != b'\r').collect();
            h.update(&(s.len() as u64).to_le_bytes()).update(&s);
        }
        *h.finalize().as_bytes()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ash::vk;
    use super::pixel::places;
    use std::collections::{BTreeMap, BTreeSet, HashMap};

    /// An RX 5700 XT in the run it gets: its driver has all that programs ask of floating point.
    const RX_5700_XT: Facts = Facts {
        generation: Some(Generation::Gfx10_1),
        floats: FloatControls {
            keeps_special: [true; 3],
            flushes: [true; 3],
            rounds_toward_zero: [true; 3],
            keeps_denormals: [true; 3],
            rounds_to_nearest: [true; 3],
            denormals: vk::ShaderFloatControlsIndependence::ALL,
            rounding: vk::ShaderFloatControlsIndependence::ALL,
        },
        buffer: true,
        view: VIEW,
        len: VIEW,
        low: VIEW,
    };

    #[test]
    fn the_target_is_the_cards() {
        let t = target_of(&RX_5700_XT).unwrap();
        println!("{t:?}");
        assert!(t.amd && t.rdna1 && t.samplers_word.is_none());
        assert_eq!((t.keep_nans, t.keep_denormals, t.flush_denormals, t.to_nearest, t.push_words), (3, 1, 2, 1, 64));
        assert!(!target_of(&Facts { generation: Some(Generation::Gfx10_3), ..RX_5700_XT }).unwrap().rdna1);
        assert!(STAGES.iter().enumerate().all(|(k, s)| s.0 as usize == k));
        for shut in [
            Facts { generation: None, ..RX_5700_XT },
            Facts { generation: Some(Generation::Gfx12), ..RX_5700_XT },
            Facts { buffer: false, ..RX_5700_XT },
            Facts { len: 1 << 30, ..RX_5700_XT },
            Facts { view: 1 << 32, ..RX_5700_XT },
            Facts { low: 1 << 32, ..RX_5700_XT },
        ] {
            assert!(target_of(&shut).is_err());
        }
        assert_eq!(crate::mem::title().g_range(), VIEW..VIEW * 2);
    }

    /// Both pipelines of a mesh program get the answer the first of them found.
    #[test]
    fn whether_a_program_is_refused_is_found_once() {
        for (key, answer) in [([0xA1; 32], Ok(())), ([0xA2; 32], Err("why".to_string()))] {
            assert_eq!(translations::decided(&key, || answer.clone()), answer);
            assert_eq!(translations::decided(&key, || unreachable!("found before")), answer);
        }
    }

    #[test]
    fn samplers_go_where_their_numbers_say() {
        let decorate = |id, n| [4 << 16 | 71, id, 1, n];
        let constant = |id, v| [4 << 16 | 50, 9, id, v];
        let mut words = [&[0; 5][..], &decorate(20, 1), &decorate(21, 0), &[3 << 16 | 71, 22, 24], &constant(20, 7), &constant(21, 7), &constant(22, 7)].concat();
        fill_samplers(&mut words, |n| Ok(100 + n)).unwrap();
        assert_eq!([0, 4, 8].map(|k| words[words.len() - 12 + k + 3]), [101, 100, 7]);
        assert!(fill_samplers(&mut words, |_| Err("full".into())).is_err());
    }

    /// The instructions of a module behind its head: number and words.
    fn instructions(words: &[u32]) -> impl Iterator<Item = (u32, &[u32])> {
        let mut rest = &words[5..];
        std::iter::from_fn(move || {
            let (one, next) = rest.split_at_checked((*rest.first()? >> 16) as usize)?;
            rest = next;
            Some((one[0] & 0xFFFF, one))
        })
    }

    /// Push words a module reads, its descriptors' places, and its capabilities.
    fn asks(words: &[u32]) -> (BTreeSet<u32>, BTreeSet<(u32, u32)>, BTreeSet<u32>) {
        let (mut constants, mut blocks, mut places) = (BTreeMap::new(), BTreeSet::new(), BTreeMap::<u32, (u32, u32)>::new());
        let (mut pushed, mut capabilities) = (BTreeSet::new(), BTreeSet::new());
        for (op, i) in instructions(words) {
            match op {
                17 => _ = capabilities.insert(i[1]),
                43 => _ = constants.insert(i[2], i[3]),
                59 if i[3] == 9 => _ = blocks.insert(i[2]),
                71 if i[2] == 34 => places.entry(i[1]).or_default().0 = i[3],
                71 if i[2] == 33 => places.entry(i[1]).or_default().1 = i[3],
                65 | 66 if blocks.contains(&i[3]) => _ = pushed.insert(constants[i.last().unwrap()]),
                _ => assert!(op == 59 || !i[1..].iter().any(|w| blocks.contains(w)) || ![61, 62].contains(&op), "the push block read whole"),
            }
        }
        (pushed, places.into_values().collect(), capabilities)
    }

    /// The records of a file: a mark of eight bytes, then each behind its length.
    fn records(file: &[u8]) -> Vec<&[u8]> {
        let (mut rest, mut all) = (&file[8..], Vec::new());
        while let Some((len, more)) = rest.split_first_chunk::<4>() {
            let Some((one, more)) = more.split_at_checked(u32::from_le_bytes(*len) as usize) else { break };
            all.push(one);
            rest = more;
        }
        all
    }

    /// What `spirv-val` has against a module; nothing where there is none (`VULKAN_SDK`).
    fn valid(words: &[u32]) -> Result<(), String> {
        use std::io::Write;
        static VALIDATOR: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
        let of = || std::env::var_os("VULKAN_SDK").map(|d| std::path::Path::new(&d).join("Bin/spirv-val.exe")).filter(|v| v.exists());
        let Some(validator) = VALIDATOR.get_or_init(of) else { return Ok(()) };
        let io = std::process::Stdio::piped;
        let mut v = std::process::Command::new(validator).args(["--target-env", "vulkan1.3", "-"]).stdin(io()).stdout(io()).stderr(io()).spawn().unwrap();
        let sent = v.stdin.take().unwrap().write_all(&words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<_>>());
        let out = v.wait_with_output().unwrap();
        if sent.is_ok() && out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned()) }
    }

    /// `one` of each of `all`, on threads with the stack the layer's own workers have; what was wrong.
    fn each<T: Sync>(all: &[T], one: impl Fn(&T) -> Result<(), String> + Sync) -> Vec<String> {
        let (next, wrong) = (AtomicU64::new(0), Mutex::new(Vec::new()));
        std::thread::scope(|s| {
            for _ in 0..12 {
                let work = || {
                    while let Some(t) = all.get(next.fetch_add(1, Ordering::Relaxed) as usize) {
                        if let Err(e) = one(t) {
                            wrong.lock().unwrap().push(e);
                        }
                    }
                };
                std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(s, work).unwrap();
            }
        });
        wrong.into_inner().unwrap()
    }

    /// The module with its samplers in some slots and the loops' budget, as the layer hands it on.
    fn finished(p: &Program, budget: bool) -> Result<Vec<u32>, String> {
        let words = filled(p, |_| Some(0x4001))?.words;
        let report = Some(lgx_vk::loops::Report { at: 0x7F_FFBE_0000 });
        Ok(if budget { lgx_vk::loops::bound(&words, 16384, report).map_or(words, |b| b.words) } else { words })
    }

    #[test]
    fn a_program_the_card_lacks_something_for_is_named() {
        let text = |s: &str| {
            let bytes: Vec<u8> = s.bytes().chain([0; 4]).collect();
            bytes.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect::<Vec<_>>()
        };
        let name = text("SPV_AMD_shader_explicit_vertex_parameter");
        let extension = [&[(name.len() as u32 + 1) << 16 | 10][..], &name].concat();
        let words = [&[0; 5][..], &[2 << 16 | 17, 1, 2 << 16 | 17, 4427], &extension, &[3 << 16 | 14, 5348, 1, 2 << 16 | 17, 5013]].concat();
        let asked = Extensions::asked_by(&words);
        assert_eq!(asked, Extensions { explicit_vertex: true, stencil_export: false, draw_parameters: true });
        let all = Extensions { explicit_vertex: true, stencil_export: true, draw_parameters: true };
        assert_eq!(all.lacks(asked), None);
        assert!(Extensions { explicit_vertex: false, ..all }.lacks(asked).is_some() && Extensions { draw_parameters: false, ..all }.lacks(asked).is_some());
        assert_eq!(Extensions { stencil_export: false, ..all }.lacks(asked), None);
    }

    /// First program, whether it is a mesh program, pixel program, layout, rectangles, a second colour.
    type Set = (u64, bool, Option<u64>, Vec<InputElement>, bool, bool);

    /// The title's graphics pipelines (`LGX_BATCH_FROM`: the folder where the D3D12 layer keeps its list and the programs;
    /// `LGX_EVERY`: one in so many), their programs, and how many descriptions lack theirs.
    fn pipelines() -> Option<(Vec<Set>, HashMap<u64, Vec<u8>>, u32)> {
        let Some(from) = std::env::var_os("LGX_BATCH_FROM").map(std::path::PathBuf::from) else {
            println!("skipped: LGX_BATCH_FROM names no folder with a list of the title's pipelines");
            return None;
        };
        let shaders = std::fs::read(from.join("created-shaders.bin")).unwrap();
        let shaders: HashMap<u64, Vec<u8>> = records(&shaders).into_iter().map(|c| (super::super::queue::name(&super::super::template::program_hash(c)), c.to_vec())).collect();
        let list = std::fs::read(from.join("created-pipelines.bin")).unwrap();
        let word = |b: &[u8], at: usize| b.get(at..at + 4).map(|w| u32::from_le_bytes(w.try_into().unwrap()));
        let (mut sets, mut lost) = (std::collections::HashSet::<Set>::new(), 0);
        for r in records(&list) {
            let (programs, mut rest) = r[1..].split_at(9 * usize::from(r[0]));
            let programs: Vec<(u8, u64)> = programs.chunks(9).map(|p| (p[0], u64::from_le_bytes(p[1..].try_into().unwrap()))).collect();
            let of = |stage: u8| programs.iter().find(|p| p.0 == stage).map(|p| p.1);
            let (Some(first), mesh) = (of(7).or(of(0)), of(7).is_some()) else { continue };
            if programs.iter().any(|p| !shaders.contains_key(&p.1)) {
                lost += 1;
                continue;
            }
            let (mut layout, mut rect, mut two) = (Vec::new(), false, false);
            rest = &rest[1..];
            while let (Some(kind), Some(len)) = (word(rest, 0), word(rest, 4)) {
                let data = &rest[8..][..len as usize];
                rest = &rest[8 + len as usize..];
                match kind {
                    8 => {
                        // (The first target's: on, source, target, the same of alpha.)
                        let on = word(data, 8) != Some(0);
                        two = on && [16, 20, 28, 32].iter().any(|&at| matches!(word(data, at), Some(16..=19)));
                    }
                    12 => {
                        let mut at = 4;
                        for _ in 0..word(data, 0).unwrap() {
                            let len = word(data, at).unwrap() as usize;
                            let name = String::from_utf8(data[at + 4..][..len].to_vec()).unwrap();
                            let [index, format, slot, offset, class, step] = std::array::from_fn(|k| word(data, at + 4 + len + 4 * k).unwrap());
                            layout.push(InputElement { name, index, format: format as i32, slot, offset, class: class as i32, step });
                            at += 28 + len;
                        }
                    }
                    14 => rect = word(data, 0) == Some(19),
                    _ => {}
                }
            }
            sets.insert((first, mesh, of(1), if mesh { Vec::new() } else { layout }, rect, two));
        }
        let every = std::env::var("LGX_EVERY").ok().and_then(|e| e.parse().ok()).unwrap_or(1);
        let mut sets: Vec<Set> = sets.into_iter().collect();
        sets.sort_by_key(|s| (s.0, s.2, s.4, s.5, format!("{:?}", s.3)));
        let sets: Vec<Set> = sets.into_iter().step_by(every).collect();
        Some((sets, shaders, lost))
    }

    /// Every graphics pipeline of the title's as the RX 5700 XT gets it: none of its programs refused, each valid, and what one stage
    /// reads the one before it writes.
    #[test]
    fn the_titles_pipelines_go_through() {
        let Some((sets, shaders, lost)) = pipelines() else { return };
        let (target, has) = (target_of(&RX_5700_XT).unwrap(), Extensions { explicit_vertex: true, stencil_export: true, draw_parameters: true });
        // (A module many pipelines share is looked at once.)
        let (known, capabilities) = (Mutex::new(std::collections::HashSet::new()), Mutex::new(BTreeSet::new()));
        let (kinds, refused) = (Mutex::new(BTreeMap::<String, u32>::new()), Mutex::new(BTreeSet::new()));
        let masked = Mutex::new(HashSet::new());
        let wrong = each(&sets, |(first, mesh, pixel, layout, rect, two)| {
            let name = || format!("{first:016x} {:016x} mesh {mesh} rect {rect} two {two}", pixel.unwrap_or(0));
            let g = Graphics { first: &shaders[first], mesh: *mesh, pixel: pixel.map(|p| &shaders[&p][..]), layout, rect: *rect, masked: false };
            *kinds.lock().unwrap().entry(format!("mesh {mesh} pixel {} rect {rect} two {two}", pixel.is_some())).or_default() += 1;
            let p = programs_of(&target, has, &g, *two, None).map_err(|e| {
                refused.lock().unwrap().insert(e.clone());
                format!("{}: refused: {e}", name())
            })?;
            let mut modules = vec![("first", finished(&p.first, !mesh)?, 0..32)];
            if let Some(half) = &p.half {
                modules.push(("half", finished(half, true)?, 0..37));
            }
            if let Some(words) = &p.rect {
                modules.push(("rect", words.clone(), 0..0));
            }
            if let Some(PixelProgram::Translated(pixel)) = &p.pixel {
                modules.push(("pixel", finished(pixel, true)?, 32..QUAD_WORD as u32));
            }
            // (Each pixel program once more, for draws that hide pixels of their quads.)
            if let Some(ps) = pixel && masked.lock().unwrap().insert(*ps) {
                let p = programs_of(&target, has, &Graphics { masked: true, ..g }, *two, None).map_err(|e| format!("{}: with a quad mask: {e}", name()))?;
                let Some(PixelProgram::Translated(p)) = p.pixel else { unreachable!() };
                let words = finished(&p, true)?;
                let (pushed, ..) = asks(&words);
                if !pushed.contains(&(QUAD_WORD as u32)) || pushed.iter().any(|w| !(32..=QUAD_WORD as u32).contains(w)) {
                    return Err(format!("{}: with a quad mask it reads push words {pushed:?}", name()));
                }
                valid(&words).map_err(|e| format!("{}: with a quad mask: {e}", name()))?;
            }
            let of = |what: &str| modules.iter().find(|m| m.0 == what).map(|m| &m.1[..]);
            // What is written for a stage is there, in no more places than the card has.
            let mut before = places(of("first").unwrap(), 3);
            for stage in ["rect", "pixel"].into_iter().filter_map(of) {
                let reads = places(stage, 1);
                if !reads.is_subset(&before) || before.last().is_some_and(|p| p.0 >= 32) {
                    return Err(format!("{}: reads {reads:?} of {before:?}", name()));
                }
                before = places(stage, 3);
            }
            for (what, words, sent) in &modules {
                if !known.lock().unwrap().insert(blake3::hash(&words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<_>>())) {
                    continue;
                }
                let (pushed, places, needs) = asks(words);
                capabilities.lock().unwrap().extend(needs);
                if pushed.iter().any(|w| !sent.contains(w)) || !places.iter().all(|&(set, binding)| set < 3 && binding == 0) {
                    return Err(format!("{} {what}: push words {pushed:?}, descriptors {places:?}", name()));
                }
                valid(words).map_err(|e| format!("{} {what}: {e}", name()))?;
            }
            Ok(())
        });
        println!("{} pixel programs with a quad mask too", masked.into_inner().unwrap().len());
        println!("{} pipelines ({lost} descriptions without their programs), {} modules, {} not right", sets.len(), known.into_inner().unwrap().len(), wrong.len());
        println!("{:#?}\ncapabilities {:?}", kinds.into_inner().unwrap(), capabilities.into_inner().unwrap());
        for r in refused.into_inner().unwrap() {
            println!("refused: {r}");
        }
        assert!(!sets.is_empty() && wrong.is_empty(), "{}", wrong[..wrong.len().min(20)].join("\n"));
    }

    /// Every pipeline of the title's whose pixel program an RX 5000 card does not have translated: what stands for it finds each
    /// value it reads, its own kind of it, in what the stage before it writes.
    #[test]
    fn pixel_programs_that_are_not_translated_find_their_values() {
        let Some((sets, shaders, _)) = pipelines() else { return };
        let native = include_str!("../../../lgx-gpu-common/src/by_card.rs").split_once("const PIXELS: &str = \"").unwrap().1.split_once('"').unwrap().0;
        let native: Vec<String> = native.replace('\\', "").split(',').map(|n| n.trim().to_string()).collect();
        let (target, has) = (target_of(&RX_5700_XT).unwrap(), Extensions { explicit_vertex: true, stencil_export: true, draw_parameters: true });
        let names: HashMap<u64, u128> = shaders.iter().map(|(k, c)| (*k, super::super::admit::index_name(c))).collect();
        let by_hand = |name: u128| super::super::ours::PROGRAMS.iter().filter(move |p| p.name == name);
        let in_code = |name: u128| native.iter().any(|n| format!("{name:032x}").starts_with(n)) && by_hand(name).next().is_none();
        let all: Vec<&Set> = sets.iter().filter(|s| s.2.is_some_and(|ps| in_code(names[&ps]) || by_hand(names[&ps]).next().is_some())).collect();
        let (seen, kinds) = (Mutex::new(BTreeSet::new()), Mutex::new(BTreeMap::<&str, u32>::new()));
        let modules = Mutex::new(HashSet::new());
        let say = |what: &'static str, n: usize| *kinds.lock().unwrap().entry(what).or_default() += n as u32;
        let wrong = each(&all, |(first, mesh, pixel, layout, rect, two)| {
            let (ps, name) = (&shaders[&pixel.unwrap()][..], names[&pixel.unwrap()]);
            let g = Graphics { first: &shaders[first], mesh: *mesh, pixel: Some(ps), layout, rect: *rect, masked: false };
            let id = |why: String| format!("{first:016x} {name:032x} mesh {mesh} rect {rect}: {why}");
            seen.lock().unwrap().insert(name);
            let link = link_of(g.first, g.pixel).map_err(id)?;
            // (Location, component and, for the console's code, what is there: nothing, a float, or halves.)
            let (before, reads) = if let Some(p) = by_hand(name).next() {
                say("by hand", 1);
                if *two || !pixel::fits(p, ps, &link) {
                    return Err(id(format!("its places are not those of the program by hand, or two colours ({two})")));
                }
                let programs = programs_of(&target, has, &g, false, Some(p)).map_err(id)?;
                if pixel::targets_of(&pixel::words_of(p)) != 1 {
                    return Err(id("its targets".into()));
                }
                ((programs.first, programs.rect), places(&pixel::words_of(p), 1))
            } else {
                say("in code", 1);
                let code = pixel::Code::of(g.first, ps).map_err(id)?;
                let io = programs(ps).map_err(id)?.into_iter().find(|p| p.stage == HwStage::Ps).unwrap().io;
                let larp_shader::native::StageIo::Ps { inputs, .. } = io else { unreachable!() };
                let mut reads = BTreeSet::new();
                // Against the link of a translation: the same values, in the places their attributes have.
                for (k, i) in code.inputs.iter().enumerate() {
                    let Some(location) = i.location else {
                        say("attributes not read or not fed", 1);
                        continue;
                    };
                    let entry = inputs.iter().find(|e| usize::from(e.attr) == k).unwrap();
                    let fed: Vec<_> = code.link.fed().filter(|(_, p)| u32::from(p.location) == location).collect();
                    let of_primitive = fed.iter().any(|(from, _)| matches!(from, vulkan::Output::Primitive(_)));
                    if fed.iter().any(|(from, p)| link.output(*from).is_none() || p.half.is_some() != entry.fp16) || i.flat != (entry.flat || of_primitive) {
                        return Err(id(format!("attribute {k}: {fed:?}")));
                    }
                    say(if of_primitive { "attributes of a primitive" } else if entry.fp16 { "attributes of halves" } else if entry.flat { "flat attributes" } else { "attributes" }, 1);
                    // (Of its first row every channel the program declares has to be there, or the title never gave it.)
                    if !entry.fp16 {
                        for k in (0..4).filter(|k| entry.mask >> k & 1 != 0) {
                            let here = fed.iter().any(|(_, p)| p.component == k);
                            if here != matches!(link.input(entry.row * 4 + k), Some(Some(_))) {
                                return Err(id(format!("attribute {} channel {k}", entry.attr)));
                            }
                        }
                    }
                    reads.extend((0..4).map(|k| (location, k)));
                }
                (pixel::before(&target, has, &g, &code).map_err(id)?, reads)
            };
            let (first, rect) = (finished(&before.0, !mesh)?, before.1);
            let mut writes = places(&first, 3);
            if let Some(rect) = &rect {
                say("rectangles", 1);
                if places(rect, 1) != writes {
                    return Err(id(format!("the rectangle takes {:?} of {writes:?}", places(rect, 1))));
                }
                writes = places(rect, 3);
            }
            if !reads.is_subset(&writes) || writes.last().is_some_and(|p| p.0 >= 31) {
                return Err(id(format!("reads {reads:?} of {writes:?}")));
            }
            for words in [Some(first), rect].into_iter().flatten() {
                if modules.lock().unwrap().insert(blake3::hash(&words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<_>>())) {
                    valid(&words).map_err(id)?;
                }
            }
            Ok(())
        });
        let seen = seen.into_inner().unwrap();
        println!("{} pipelines of {} pixel programs, {} modules, {} not right\n{:#?}", all.len(), seen.len(), modules.into_inner().unwrap().len(), wrong.len(), kinds.into_inner().unwrap());
        for n in native.iter().filter(|n| !seen.iter().any(|s| format!("{s:032x}").starts_with(*n))) {
            println!("in no pipeline: {n}");
        }
        assert!(!all.is_empty() && wrong.is_empty(), "{}", wrong[..wrong.len().min(20)].join("\n"));
    }

    /// Every compute program of the title's (`LARP_SHADER_CORPUS`: a private list of containers; those a cache has too, `LGX_BATCH_FROM`, for
    /// the structure builder's are in no other) as the RX 5700 XT gets it:
    /// none refused, nothing asked for that the layer does not give, and valid with its samplers and its loops' budget.
    #[test]
    fn the_titles_compute_programs_go_through() {
        let Some(path) = std::env::var_os("LARP_SHADER_CORPUS") else {
            println!("skipped: LARP_SHADER_CORPUS names no list of the title's programs");
            return;
        };
        let bytes = std::fs::read(path).unwrap();
        let more = std::env::var_os("LGX_BATCH_FROM").map(|d| std::fs::read(std::path::Path::new(&d).join("created-shaders.bin")).unwrap());
        let all: Vec<&[u8]> = records(&bytes).into_iter().chain(more.iter().flat_map(|b| records(b))).collect::<BTreeSet<_>>().into_iter().filter(|c| stage_of(c) == Ok(Stage::Compute)).collect();
        let target = target_of(&RX_5700_XT).unwrap();
        let (by_threads, capabilities) = (Mutex::new(BTreeSet::new()), Mutex::new(BTreeSet::new()));
        // (Open: loops left by a return alone, which the budget does not see. The translator's own limit ends them, as it does all:
        // 4,096 rounds of a loop, 2^18 of a nest.)
        let (loops, open) = (AtomicU64::new(0), AtomicU64::new(0));
        let one = |cs: &[u8], name: u128| -> Result<(), String> {
            let mut slots = 0;
            let made = filled(&vulkan::translate(cs, &target).map_err(|e| e.to_string())?, |_| {
                slots += 1;
                Some(0x4000 + slots)
            })?;
            let (pushed, places, needs) = asks(&made.words);
            let threads = super::super::builder::THREADS_WORD as u32;
            if pushed.contains(&threads) {
                by_threads.lock().unwrap().insert(name);
            }
            if let Some(w) = pushed.iter().find(|&&w| w >= u32::from(crate::pso::table::COMPUTE_WORDS) && w != threads) {
                return Err(format!("it reads push word {w}"));
            }
            if !places.iter().all(|&(set, binding)| set < 3 && binding == 0) {
                return Err(format!("its descriptors: {places:?}"));
            }
            capabilities.lock().unwrap().extend(needs);
            let mut words = made.words;
            let filled = instructions(&words).filter(|(op, i)| *op == 50 && (0x4001..=0x4000 + slots).contains(&i[3])).count();
            if filled != slots as usize {
                return Err(format!("{filled} samplers of {slots} in their slots"));
            }
            if let Some(b) = lgx_vk::loops::bound(&words, 16384, Some(lgx_vk::loops::Report { at: 0x7F_FFBE_0000 })) {
                loops.fetch_add(u64::from(b.loops), Ordering::Relaxed);
                open.fetch_add(b.open.len() as u64, Ordering::Relaxed);
                words = b.words;
            }
            valid(&words)
        };
        let wrong = each(&all, |cs| {
            let name = super::super::admit::index_name(cs);
            one(cs, name).map_err(|e| format!("{name:032x}: {e}"))
        });
        println!("{} compute programs, {} not right, {} loops, {} of them open; capabilities {:?}", all.len(), wrong.len(), loops.into_inner(), open.into_inner(), capabilities.into_inner().unwrap());
        assert!(!all.is_empty() && wrong.is_empty(), "{}", wrong[..wrong.len().min(20)].join("\n"));
        // Exactly the builder's programs the layer dispatches by threads read the number of them.
        let by_threads = by_threads.into_inner().unwrap();
        let known: BTreeSet<u128> = all.iter().map(|c| super::super::admit::index_name(c)).filter(|&n| super::super::builder::by_threads(n)).collect();
        assert_eq!(by_threads, known);
        println!("{} of them by a number of threads", known.len());
        // (It counts the instances it rejects where only the D3D12 layer looks.)
        const LOAD_INSTANCES: u128 = 0x70a6_f36d_7246_ea36_ab0e_1d28_ca45_24a4;
        println!("LoadInstances among them: {}", all.iter().any(|c| super::super::admit::index_name(c) == LOAD_INSTANCES));
    }
}
