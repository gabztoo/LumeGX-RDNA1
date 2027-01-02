//! The title's ray-tracing trees (`LGX_TREES=1`), built by the driver in memory of ours.
//!
//! The title has its builder library make trees of the console's kind at addresses of its choice, and its programs walk
//! them. Here its calls to the library come to us instead ([`build`], [`rehydrate`], [`copy`]):
//!
//! - **Trees** ([`pool`]) are the driver's own, at addresses the driver gives, and never changed once built: what the
//!   title updates is built anew. So what may still be read is never written, and an update needs nothing kept.
//! - **Names** ([`names`]): the title's address of a tree is only a name for it. The names change in the order the lists
//!   are executed in. No such address reaches the driver.
//! - A **bottom level** is read from the title's vertices in place ([`describe`]); its two packed forms are decoded first
//!   ([`decode`]).
//! - A **top level**'s instances are read when the list is executed, each name replaced by its tree's address
//!   ([`instances`]). What has no tree is hidden, not an error: rays pass it.
//! - A **view** of a top level leads to a cell of 256 bytes in memory of the title's kind ([`names::cell`]), which
//!   programs translated for it (`Target::tree_cells`) take the driver's address out of. For the others, the cell is a
//!   console tree with nothing in it.
//!
//! The title still asks the library itself how large its trees are, and still gives them memory, which nothing uses.
//!
//! LGX_LIGHT_PATH=auto prefers native queries, then the title's own builder and software traversal, then, on
//! a card that has its programs, the light without rays ([`crate::pso::simple`]), then empty views. Where the player chose the
//! simple light that one is drawn (also with LGX_LIGHT_PATH=simple). A restricted program list declares each supported path with a separate "# lgx-light native" or
//! "# lgx-light fallback" line. The latter requires the builder programs too. Off by default.

mod decode;
mod describe;
mod instances;
mod names;
mod pool;
#[cfg(test)]
mod probe;
mod record;

use std::ffi::c_void;
mod route;
pub(crate) use route::request_native;
pub use route::light_preference;

use crate::obj::This;
use crate::obj::list::is_list;
use crate::rec::skips;
use describe::{BUILD, MOST_BUILDS, REHYDRATE, UPDATE};
use names::Op;
pub use names::Ops;

pub const SWITCH: &str = "LGX_TREES";

pub fn on() -> bool {
    matches!(route::chosen(), route::Path::Native(_))
}

/// Whether the light without rays is drawn ([`crate::pso::simple`]): the title's trees are not built then.
pub fn simple() -> bool {
    route::chosen() == route::Path::Simple
}

/// The same before the title runs, where that is settled by then: it was asked for, or the card has no rays of its own.
/// (Else the choice makes the builder and takes title memory, for which it is too early: no.)
pub fn simple_at_start() -> bool {
    (simple_asked() || crate::host::vk_made().is_some_and(|h| !h.dev.caps.ray_query)) && simple()
}

/// Whether that one was asked for. Else it is drawn because the rays had no room.
pub fn simple_asked() -> bool {
    route::simple_asked()
}

/// `LGX_SIMPLE_FREES_RAYS`, on: with the light without rays, what is for rays alone takes no card memory. `0` goes back.
pub const FREES: &str = "LGX_SIMPLE_FREES_RAYS";

pub fn frees() -> bool {
    larp_core::switch::on_or(FREES, true)
}

/// Whether nothing will read the title's ray-tracing area, before the host is made: the light without rays was asked for, or
/// the card is too small for any other.
pub(crate) fn area_unread(dev: &lgx_vk::Device) -> bool {
    frees() && route::without_rays(dev.mem_props.memory_heaps_as_slice())
}

/// The light that is drawn, for the performance panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Light {
    /// The title's own, its rays traced by the card, or by programs.
    Card,
    Programs,
    /// The flat fill ([`crate::pso::simple`]).
    Simple,
    None,
}

pub fn light() -> Light {
    match route::chosen() {
        route::Path::Native(_) => Light::Card,
        route::Path::Fallback => Light::Programs,
        route::Path::Simple => Light::Simple,
        route::Path::Off => Light::None,
    }
}

/// Trees the title had built so far.
pub static BUILT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(crate) fn cell_base() -> Option<u64> {
    match route::chosen() {
        route::Path::Native(base) => Some(base),
        _ => None,
    }
}

fn valid(at: u64) -> bool {
    at != 0 && at.is_multiple_of(256) && (crate::mem::WINDOW.contains(&at) || crate::mem::title().g_range().contains(&at))
}

/// The words at `at`, one row after the other, if all can be read.
fn read<const N: usize>(at: u64, rows: &mut [[u32; N]]) -> bool {
    use windows_sys::Win32::System::{Diagnostics::Debug::ReadProcessMemory, Threading::GetCurrentProcess};
    let (bytes, mut got) = (size_of_val(rows), 0usize);
    // SAFETY: copies at most that many bytes into `rows`; a source that is not there fails the call.
    bytes == 0 || unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const c_void, rows.as_mut_ptr().cast(), bytes, &mut got) } != 0 && got == bytes
}

/// The `count` descriptions of `N` words at `descs`, as those of a batched build.
fn descriptions<const N: usize>(count: u32, descs: u64) -> Vec<[u32; BUILD]> {
    let mut rows = vec![[0; N]; count.min(MOST_BUILDS) as usize];
    if count > MOST_BUILDS || !read(descs, &mut rows) {
        skips::count("tree", "a call whose descriptions cannot be read");
        return Vec::new();
    }
    let wide = |r: &[u32; N]| {
        let mut w = [0; BUILD];
        w[..N].copy_from_slice(r);
        w
    };
    rows.iter().map(wide).collect()
}

/// A list of ours; what is not has no trees built.
fn list(at: usize) -> Option<This> {
    let list = at as This;
    if !is_list(list) {
        crate::obj::once!(error, "lgx trees: a build into a list that is not ours");
        return None;
    }
    Some(list)
}

/// In place of the library's `BuildRaytracingAccelerationStructureBatched2X(list, count, descs)`.
pub fn build(at: usize, count: u32, descs: u64) {
    if let Some(list) = list(at) {
        record::builds(list, &descriptions::<BUILD>(count, descs));
    }
}

/// In place of `RehydrateRaytracingAccelerationStructureBatched2X(list, count, descs, sources)`: the trees the title was
/// shipped with are built from their triangles like all others.
pub fn rehydrate(at: usize, count: u32, descs: u64) {
    let Some(list) = list(at) else { return };
    let mut all = descriptions::<REHYDRATE>(count, descs);
    for w in &mut all {
        w[3] &= !UPDATE;
    }
    record::builds(list, &all);
}

/// In place of `CopyRaytracingAccelerationStructure(list, dest, source, mode)`: whatever the copy is for, `dest` is
/// another name for the tree.
pub fn copy(at: usize, dest: u64, source: u64) {
    if let Some(list) = list(at)
        && dest != source && valid(dest) && valid(source)
    {
        crate::obj::list::trees_of(list).push(Op::Copy { dest, source });
    }
}

/// What a view of the title's top level at `at` leads programs to: its address and bytes. `None` without trees.
pub fn view(at: u64) -> Option<(u64, u64)> {
    if !valid(at) {
        return None;
    }
    match route::chosen() {
        route::Path::Native(_) => names::cell(at).map(|cell| (cell, names::CELL_ADDRESS + 8)),
        route::Path::Fallback => crate::mem::title().card_holds(at, 256).then_some((at, 256)),
        route::Path::Simple | route::Path::Off => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_aligned_tree_names_in_title_memory() {
        let window = crate::mem::WINDOW;
        assert!(valid(window.start) && valid(window.end - 256));
        assert!(!valid(0) && !valid(window.start + 1) && !valid(window.end) && !valid(0x1_4000_0000));
    }

    #[test]
    fn descriptions_are_read_whole_or_not_at_all() {
        let words: Vec<u32> = (0..2 * REHYDRATE as u32).collect();
        let got = descriptions::<REHYDRATE>(2, words.as_ptr() as u64);
        assert_eq!(got.len(), 2);
        assert_eq!(got[1][..REHYDRATE], words[REHYDRATE..], "48 bytes from one to the next");
        assert_eq!(got[1][REHYDRATE..], [0; BUILD - REHYDRATE], "and no size is asked for");
        assert!(descriptions::<BUILD>(1, 0x10).is_empty());
        assert!(descriptions::<BUILD>(u32::MAX, words.as_ptr() as u64).is_empty());
        assert!(read::<4>(0, &mut []));
    }
}
