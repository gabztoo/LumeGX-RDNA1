//! Pipelines: templates at title creation ([`template`]); at first use the programs are translated by
//! lgx-isa into the frame of a carrier of the same interface and made into a pipeline from the edited binary
//! ([`table`]): a table, no compile queue, no misses but programs with no translation yet.

pub mod batch;
pub mod builder;
pub mod cache;
pub mod door;
pub mod drawn;
pub mod fog_lamps;
pub mod key;
pub mod native;
pub mod ours;
pub mod own;
pub mod queue;
pub mod simple;
pub mod spirv;
pub mod admit;
pub mod table;
pub mod template;
pub mod translations;
pub mod wild;
#[doc(hidden)]
pub mod testdir;
