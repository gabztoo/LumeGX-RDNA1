//! lgx on Vulkan (V1-vulkan-native.md): the card runs the title's translated GPU programs with title memory in place.
//!
//! - [`device`]: the device, queues and feature chain.
//! - [`card`]: the card's facts that translations go by.
//! - [`mem`]: title memory by class: identity reservations, commit/decommit.
//! - [`card_store`]: card memory under chosen title pages, and what is copied into it when.
//! - [`desc`]: card-native descriptors at title addresses and the GFX10 → GFX12 buffer format table.
//! - [`pipeline`]: carriers, frames, pipelines from translated code through VK_KHR_pipeline_binary.
//! - [`submit`]: command recording, timeline fences, the submission prologue.
//! - [`spirv`]: pipelines from SPIR-V with descriptors in title memory.
//! - [`records`]: indirect argument records capped on the card.
//! - [`route`]: descriptors through the heap or through descriptor buffers, behind one trait.
//! - [`present`]: a swapchain on the title's window.

pub mod card;
pub mod card_store;
pub mod desc;
pub mod device;
pub mod direct;
pub mod elf;
pub mod ffi;
pub mod frame;
pub mod ledger;
pub mod lgxd;
pub mod loops;
pub mod marks;
pub mod mem;
pub mod native;
pub mod pipeline;
pub mod present;
pub mod queues;
pub mod records;
pub mod route;
pub mod seat;
pub mod spirv;
pub mod store;
pub mod stream;
pub mod submit;
pub mod untile;

pub use device::{Device, HostBuffer};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no usable Vulkan device: {0}")]
    NoDevice(String),
    #[error("vulkan: {0}")]
    Vk(#[from] ash::vk::Result),
    #[error("no memory type fits")]
    NoMemoryType,
    #[error("title memory: {0}")]
    Mem(String),
    #[error("pipeline: {0}")]
    Pipeline(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
