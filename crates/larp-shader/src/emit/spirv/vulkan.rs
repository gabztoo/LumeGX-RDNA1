//! Programs for a Vulkan card, as SPIR-V: the lowering of DXIL's, with the title's memory as the card has it
//! (`lower::vulkan`) in place of D3D12's views, and written by `bitcode::spirv`.
//!
//! On while [`translate`] runs, on its thread alone ([`on`]): nothing here changes a D3D12 translation.

use std::rc::Rc;

use super::bitcode::{Attr, V};
use super::shader::Shader;
use super::by_hash;
use crate::ShaderError;
use crate::dxbc::Container;
use crate::native::HwStage;

#[path = "link.rs"]
mod link;
pub use link::{Attribute, Link, Output, Output as From, Place};
pub use super::lower::stages::{BEHIND_THE_LAST, Element};

/// What a program is translated for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    /// An AMD card, and one of RDNA 1.
    pub amd: bool,
    pub rdna1: bool,
    /// The widest waves it runs, 32 or 64.
    pub widest_wave: u32,
    /// Its own halves do as the console's: what `half_check` finds of the card.
    pub halves: bool,
    /// The title address of resource slot 0: a multiple of 32.
    pub resource_base: u32,
    /// The push words of the program, and among them those of the host's own: the title address of sampler slot 0
    /// (none: it is [`Self::resource_base`]), the quad mask, for a mesh program the address the records of its stream
    /// begin at and the one that holds the number of the dispatch's first group there (two words each, `mesh_records::stream`), and for the structure builder's programs dispatched by a number of threads that number
    /// (0: by groups). Without the last those programs are refused.
    pub push_words: u32,
    pub samplers_word: Option<u32>,
    /// A bit for each pixel of a quad the draw hides, `x + 2 * y`; a program is refused where it lies past `push_words`.
    pub quad_mask_word: u32,
    pub records_word: u32,
    pub place_word: u32,
    pub threads_word: Option<u32>,
    /// The sampler slot of the program's first sampler of constant words, the others behind it: the default of
    /// specialisation constants, number n for sampler n.
    pub first_sampler: u32,
    /// The card has `VK_KHR_shader_maximal_reconvergence`, and lanes that part are to meet as it says.
    pub meet: bool,
    /// Floats of these widths (bit 0: 16, bit 1: 32, bit 2: 64) keep the sign of zeros, infinities and NaNs; keep
    /// denormals; take them as zeros.
    pub keep_nans: u8,
    pub keep_denormals: u8,
    pub flush_denormals: u8,
    /// Results of these widths are rounded to nearest even.
    pub to_nearest: u8,
    /// The cheaper forms of the title's own light: here they go by this, not by their switches.
    pub cheaper: by_hash::Cheaper,
    /// The look at the rooms around a place as eight reads side by side, in both programs that take one.
    pub room_cells: bool,
}

impl Target {
    /// An RX 5000 card.
    pub const RX_5000: Target = Target {
        amd: true,
        rdna1: true,
        widest_wave: 64,
        halves: false,
        resource_base: 0x8000_0000,
        push_words: 64,
        samplers_word: None,
        quad_mask_word: 65,
        records_word: 32,
        place_word: 35,
        threads_word: Some(35),
        first_sampler: 0x101,
        meet: false,
        keep_nans: 0,
        keep_denormals: 0,
        flush_denormals: 0,
        to_nearest: 0,
        cheaper: by_hash::Cheaper { gather_half: false, fog_steps: 0, near_rays: false },
        room_cells: true,
    };

    /// Whether the card makes halves of floats as the console does.
    pub(crate) fn card_rounds(&self) -> bool {
        self.keep_nans & self.keep_denormals & self.to_nearest & 1 != 0
    }
}

/// A program as SPIR-V.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pub words: Vec<u32>,
    /// The wave size it must run in, if it depends on one.
    pub wave: Option<u32>,
    /// The console's.
    pub console_wave: u32,
    pub threads: [u32; 3],
    /// The words of its samplers of constant words, and whether each is one that compares, in the order of their
    /// specialisation constants.
    pub samplers: Vec<([u32; 4], bool)>,
    /// The colour targets a pixel program writes, a bit each.
    pub targets: u8,
}

/// What a vertex or pixel program is translated with beside its target.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Drawn {
    /// Where the values between the two stages go: the same for both.
    pub link: Link,
    /// The input layout, for a vertex program.
    pub fetch: Vec<Element>,
    /// The first target blends with a second source: the pixel program's colours 0 and 1 are both for it.
    pub two_sources: bool,
    /// The pixel program first drops the pixels the quad mask hides (`emit::translate_quad_masked`).
    pub masked: bool,
}

/// Why there is none.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// The program is not one this translator lowers, for any card.
    #[error(transparent)]
    Program(#[from] ShaderError),
    /// What it needs is not written for Vulkan.
    #[error("{0}")]
    Vulkan(String),
}

thread_local! {
    static TARGET: std::cell::Cell<Option<Target>> = const { std::cell::Cell::new(None) };
    /// Of the translation on this thread ([`translate_drawn`]).
    static DRAWN: std::cell::RefCell<Rc<Drawn>> = std::cell::RefCell::default();
}

pub(crate) fn drawn() -> Rc<Drawn> {
    DRAWN.with_borrow(Rc::clone)
}

/// The target of the translation on this thread, if it is for Vulkan.
pub(crate) fn target() -> Option<Target> {
    TARGET.get()
}

pub(crate) fn on() -> bool {
    TARGET.get().is_some()
}

/// Translates a container's compute program, or its mesh program as a compute program that writes records
/// (`emit::translate_mesh_records`). A vertex or pixel program is taken by itself: all it gives or takes has a place.
pub fn translate(container: &[u8], target: &Target) -> Result<Program, Refusal> {
    let link = match super::translated_program(&Container::parse(container)?)?.stage {
        HwStage::Vs => Link::alone(container, false)?,
        HwStage::Ps => Link::alone(container, true)?,
        _ => Link::default(),
    };
    translate_drawn(container, target, &Drawn { link, ..Drawn::default() })
}

/// Runs `f` for the pipeline `drawn` tells of.
pub(crate) fn drawing<R>(drawn: &Drawn, f: impl FnOnce() -> R) -> R {
    struct PutBack(Rc<Drawn>);
    impl Drop for PutBack {
        fn drop(&mut self) {
            DRAWN.set(std::mem::take(&mut self.0));
        }
    }
    let _put_back = PutBack(DRAWN.replace(Rc::new(drawn.clone())));
    f()
}

/// Translates a container's vertex or pixel program for the pipeline `drawn` tells of; others as [`translate`] does.
pub fn translate_drawn(container: &[u8], target: &Target, drawn: &Drawn) -> Result<Program, Refusal> {
    drawing(drawn, || {
        crate::setting::with(&TARGET, Some(*target), || {
            let native = super::translated_program(&Container::parse(container)?)?;
            let shader = match native.stage {
                HwStage::Cs => super::translate(container)?,
                HwStage::Ms => super::translate_mesh_records(container)?,
                HwStage::Ps if drawn.masked => super::translate_quad_masked(container)?,
                _ => super::translate(container)?,
            };
            let (threads, wave, targets, words) = opened(&shader.dxil)?;
            let samplers = shader.samplers.iter().zip(&shader.static_samplers).map(|(&w, s)| (w, s.filter & 0x180 == 0x80)).collect();
            Ok(Program { words, wave, console_wave: if native.wave64 { 64 } else { 32 }, threads, samplers, targets })
        })
    })
}

/// The key a translation for `target` is kept by: this translator with all its data, the switches it reads, the target, and the
/// program.
pub fn key(container: &[u8], target: &Target) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(env!("SPIRV_SOURCES").as_bytes());
    for name in env!("SPIRV_SWITCHES").split(' ') {
        if let Some(value) = std::env::var_os(name) {
            h.update(name.as_bytes()).update(&[b'=']);
            h.update(value.as_encoded_bytes()).update(&[0]);
        }
    }
    h.update(format!("{target:?}").as_bytes()).update(&[0]);
    // (What the caller set for the title's programs, beside the switches.)
    h.update(&crate::setting::with(&TARGET, Some(*target), || by_hash::rules_for(container)));
    // (The attributes a mesh program's records keep: `mesh_records::with_records_keep`.)
    h.update(format!("{:?}", super::mesh_records::KEEP.get()).as_bytes());
    h.update(container);
    *h.finalize().as_bytes()
}

/// [`key`] of a vertex or pixel program as [`translate_drawn`] makes it.
pub fn key_drawn(container: &[u8], target: &Target, drawn: &Drawn) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(&key(container, target)).update(format!("{drawn:?}").as_bytes());
    *h.finalize().as_bytes()
}

const DONE: &[u8] = b"SPIR";
const NOT: &[u8] = b"none";

/// The module of `s` as SPIR-V in the place of its DXIL: what [`opened`] takes apart.
pub(super) fn written(s: &mut Shader) -> Vec<u8> {
    use super::bitcode::spirv::{Options, Stage, Views};
    let t = target().expect("a Vulkan target");
    let stage = match s.threads {
        _ if s.geometry.is_some() => return [NOT, b"a geometry program"].concat(),
        Some(threads) => Stage::Compute(threads),
        None if s.pixel => Stage::Pixel,
        None => Stage::Vertex,
    };
    let options = Options {
        stage,
        early: s.pixel && s.flags & super::shader::flags::EARLY_DEPTH != 0,
        meet: t.meet,
        keep_nans: t.keep_nans,
        keep_denormals: t.keep_denormals,
        flush_denormals: t.flush_denormals,
        to_nearest: t.to_nearest,
    };
    let mut views = Views::new(&s.m, t);
    let (words, targets) = if s.threads.is_some() {
        (s.m.spirv(&options, &mut views), 0)
    } else {
        let mut stages = super::lower::stages::Stages::new(s, views, t.amd);
        (s.m.spirv(&options, &mut stages), stages.written)
    };
    match words {
        Ok(words) => {
            let [x, y, z] = s.threads.unwrap_or_default();
            let head = [x, y, z, s.wave_size.unwrap_or(0), targets.into()];
            let words = head.iter().chain(&words).flat_map(|w| w.to_le_bytes());
            DONE.iter().copied().chain(words).collect()
        }
        Err(why) => [NOT, why.to_string().as_bytes()].concat(),
    }
}

pub(super) fn opened(bytes: &[u8]) -> Result<([u32; 3], Option<u32>, u8, Vec<u32>), Refusal> {
    if let Some(why) = bytes.strip_prefix(NOT) {
        return Err(Refusal::Vulkan(String::from_utf8_lossy(why).into_owned()));
    }
    let all: Vec<u32> = bytes[DONE.len()..].chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    Ok(([all[0], all[1], all[2]], Some(all[3]).filter(|&w| w != 0), all[4] as u8, all[5..].to_vec()))
}

// ---- the calls the lowering makes for memory, which `bitcode::spirv` writes; their numbers are none of DXIL's ----

/// Word `n` of the push constants.
pub(crate) const PUSHED: u32 = 1001;
/// Memory from an address on, where the lane has any there; else a page of zeros to read and one to write that nobody reads.
pub(crate) const ADDRESS: u32 = 1002;
/// What there is nothing for.
pub(crate) const REFUSED: u32 = 1003;
/// A load of 8 or 16 bits as a dword, and a store of a dword's low ones.
pub(crate) const LOAD_NARROW: u32 = 1004;
pub(crate) const STORE_NARROW: u32 = 1005;
/// A number of the draw's (`lower::stages`).
pub(crate) const DRAW: u32 = 1006;

/// Push word of a pixel program's user word 0; those of the other stages begin at 0.
pub const PIXEL_WORDS: u32 = 32;

/// Of an address: what other groups write is seen, and what is written they see.
pub(crate) const COHERENT: u32 = 2;
/// Nothing this program writes is read there.
pub(crate) const FIXED: u32 = 4;

/// Pages of zeros to read (at least 8 KiB of them), and one to write.
pub(crate) const ZEROS: u64 = 0x7F_FFC0_0000;
pub(crate) const SINK: u64 = 0x7F_FFBF_0000;

pub(crate) const NO_THREADS: u32 = 0;
pub(crate) const HOST_WORD: u32 = 1;
/// By the numbers above.
pub(crate) const REASONS: [&str; 2] =
    ["a dispatch by a number of threads, which the target has no push word for", "a word of the host's that Vulkan's has not"];

/// The handle of what lies in slot `index`; `apart`: each lane may have a slot of its own.
pub(super) fn slot(s: &mut Shader, block: usize, index: V, sampler: bool, apart: bool, props: (u32, u32)) -> V {
    // Two programs in whose lanes a number differs that is one for the wave on the console: a scalar joined behind a branch
    // each lane takes on its own (`lower::heap_nonuniform_programs`).
    let apart = apart || matches!(by_hash::current_hash(), 0x3e28_ebd6_128b_d351 | 0x3e7c_51f5_a390_d0f0);
    let (handle, args) = (s.t.handle, [index, s.m.bool(sampler), s.m.bool(apart)]);
    let h = s.op(block, "createHandleFromHeap", Attr::ReadNone, handle, 218, &args);
    s.annotate(block, h, props.0, props.1)
}

/// Push word `index`: of a pixel program, one of its own 32 user words, or one behind both stages'.
pub(crate) fn pushed(s: &mut Shader, index: u32) -> V {
    let index = if s.pixel && index < PIXEL_WORDS { index + PIXEL_WORDS } else { index };
    let (entry, i32t, k) = (s.entry, s.t.i32, s.m.i32(index));
    s.op(entry, "vkPushed", Attr::ReadNone, i32t, PUSHED, &[k])
}

/// The handle of the memory at `at` (an i64); `good`: whether there is any.
pub(crate) fn address(s: &mut Shader, block: usize, at: V, good: V, flags: u32) -> V {
    let (handle, flags) = (s.t.handle, s.m.i32(flags));
    s.op(block, "vkAddress", Attr::ReadNone, handle, ADDRESS, &[at, good, flags])
}

pub(crate) fn refused(s: &mut Shader, why: u32) -> V {
    let (entry, i32t, k) = (s.entry, s.t.i32, s.m.i32(why));
    s.op(entry, "vkRefused", Attr::NoUnwind, i32t, REFUSED, &[k])
}

pub(crate) fn load_narrow(s: &mut Shader, block: usize, handle: V, byte: V, bits: u32) -> V {
    let (i32t, bits) = (s.t.i32, s.m.i32(bits));
    s.op(block, "rawBufferLoadNarrow", Attr::ReadOnly, i32t, LOAD_NARROW, &[handle, byte, bits])
}

pub(crate) fn store_narrow(s: &mut Shader, block: usize, handle: V, byte: V, value: V, bits: u32) {
    let (void, bits) = (s.t.void, s.m.i32(bits));
    s.op(block, "rawBufferStoreNarrow", Attr::NoUnwind, void, STORE_NARROW, &[handle, byte, value, bits]);
}


#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// Runs `f` as if a program were translated for an RX 5000.
    pub(in crate::emit) fn with<R>(f: impl FnOnce() -> R) -> R {
        with_target(Target::RX_5000, f)
    }

    /// [`with`] for a card that says more of itself.
    pub(in crate::emit) fn with_target<R>(target: Target, f: impl FnOnce() -> R) -> R {
        crate::setting::with(&TARGET, Some(target), f)
    }
}
