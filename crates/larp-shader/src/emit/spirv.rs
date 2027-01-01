//! The module as SPIR-V (feature `spirv`), for the Vulkan layer: the same lowering as DXIL's, written another way.
//!
//! * `flow`: the graph with merge blocks ([`Module::shape`]).
//! * `write`: types, constants, instructions, and the calls Vulkan has a counterpart for ([`Module::spirv`]).
//! * [`Outside`]: all else a module asks the card for: the title's memory, buffers, images and samplers (`views`), and the
//!   inputs and outputs of the stages that draw (`stages`, a part of the lowering).
//!
//! The shader cache's key does not take these files in (`src_hash.rs`): what is made here has a key of its own
//! (`emit::vulkan::key`).

#![allow(dead_code)]

use super::*;

#[path = "spirv/flow.rs"]
mod flow;
#[cfg(test)]
#[path = "spirv/tests.rs"]
pub(super) mod tests;
#[path = "spirv/views.rs"]
mod views;
#[path = "spirv/write.rs"]
mod write;

pub(crate) use flow::{Merge, Shape};
pub(crate) use views::{SECOND_HALF, Views};
pub(crate) use write::{Id, Writer, cap, class, op};

/// Why a module is not written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Refused {
    #[error("block {block} has no end")]
    Open { block: usize },
    #[error("the loop at block {head} has a second way in, from block {from}")]
    TwoWaysIntoALoop { head: usize, from: usize },
    #[error("a phi of block {block} has no value for the way from block {from}")]
    NoValue { block: usize, from: usize },
    #[error("branches and loops nested too deep")]
    Deep,
    /// A fault of the walk itself.
    #[error("block {block} was not reached where it was due")]
    Lost { block: usize },
    /// Memory, a view or a stage's input or output ([`Outside`]).
    #[error("{name} ({number}) is not written yet")]
    Outside { name: String, number: u32 },
    #[error("SPIR-V has nothing for {0}")]
    None(String),
}

/// A call of a card's function (`dx.op.<name>`) that has no counterpart of its own.
pub(crate) struct Call<'a> {
    pub name: &'a str,
    /// The function's number, and its operands after that.
    pub number: u32,
    pub args: &'a [V],
    pub ty: Ty,
    /// The id its result must have; a struct's members are taken from it by `OpCompositeExtract`. 0: it gives none.
    pub result: Id,
    /// The instruction itself.
    pub at: V,
}

/// THE SEAM for memory and descriptors ([`Views`]) and for the stages: what the title's memory, buffers, images and samplers, and
/// the inputs and outputs of the stages that draw, become. Group memory is not among them: [`Writer`] writes that.
pub(crate) trait Outside {
    fn call(&mut self, w: &mut Writer, call: &Call) -> Result<(), Refused>;
}

/// Refuses them all, by name.
pub(crate) struct Nothing;

impl Outside for Nothing {
    fn call(&mut self, _: &mut Writer, call: &Call) -> Result<(), Refused> {
        Err(Refused::Outside { name: call.name.to_owned(), number: call.number })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    /// With the threads of its group.
    Compute([u32; 3]),
    Pixel,
    Vertex,
}

/// What a module is written for. What a card must be asked for by name is off unless set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Options {
    pub stage: Stage,
    /// Depth and stencil are tested before the program runs, whatever it does.
    pub early: bool,
    /// Lanes that part meet again where the merge blocks say (`VK_KHR_shader_maximal_reconvergence`). Without it
    /// a card may let them meet later, and a wave operation then sees fewer lanes than the console's.
    pub meet: bool,
    /// Zeros keep their sign, and infinities and NaNs are kept, in floats of these widths (bit 0: 16, bit 1: 32,
    /// bit 2: 64).
    pub keep_nans: u8,
    /// Denormal floats of these widths are kept.
    pub keep_denormals: u8,
    /// Those of these widths are taken as zeros.
    pub flush_denormals: u8,
    /// Results of these widths are rounded to nearest even.
    pub to_nearest: u8,
}

impl Options {
    pub fn new(stage: Stage) -> Self {
        Options { stage, early: false, meet: false, keep_nans: 0, keep_denormals: 0, flush_denormals: 0, to_nearest: 0 }
    }
}
