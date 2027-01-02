//! D3D12.X on host D3D12.
//!
//! D3D12.X records commands from code inlined into the title, which writes
//! packets into the command list while its put pointer is below a limit and
//! calls the list's method otherwise. Our lists keep the limits at zero, so
//! every command arrives here as a call, to be run on host D3D12. The
//! title's GPU addresses are CPU addresses (console memory is unified).
//!
//! [`device`] is the device object titles create, [`dxgi`] its adapter side,
//! [`resource`] heaps and resources, [`fence`] fences, [`queue`] command
//! queues, [`list`] command allocators and lists, [`descriptor`]
//! descriptor heaps, [`root`] root signatures, [`query`] query heaps,
//! [`signature`] command signatures, [`pipeline`] pipeline states,
//! [`frame`] frame pacing, [`object`] what all console graphics objects
//! share, [`console`] which console model the title sees. Planned:
//! `present` (swap chain).

// `println!` and its like that end nothing where the log cannot be written (`larp_core::said`).
// (None is said here now but in tests; the next one is covered as well.)
#[cfg_attr(not(test), macro_use)]
#[allow(unused_imports)]
extern crate larp_core;

mod access;
mod uploadheaps;
mod submitzones;
mod half_check;
mod submitgap;
mod submitwork;
mod feedscatter;
mod thin;
pub mod carry;
mod objectqueue;
mod bindhead;
mod native_cs;
mod lent;
mod listnames;
pub mod entityfront;
mod heappass;
mod recordshortcuts;
mod argcopy;
mod ahead;
mod fedonce;
mod tablesteps;
mod entrysteps;
mod meshsteps;
pub use lgx_gpu_common::framewaits;
pub mod lightalarm;
pub mod keptatlas;
pub mod storageworkers;
pub use lgx_gpu_common::threadpol;
pub mod timeline;
#[cfg(feature = "aftermath")]
mod aftermath;
mod allocators;
use lgx_gpu_common::amdgen;
mod askwhy;
mod texheap;
mod barriers;
mod byteviews;
mod tdr;
/// What the host can do (`lgx-gpu-common`), and the features this layer
/// chooses from it.
mod caps {
    pub(crate) use lgx_gpu_common::caps::*;
    pub(crate) use crate::features::Features;
}
mod features;
pub use lgx_gpu_common::caps::{card_goes_as_nvidia, card_memory_mb, card_vendor, on_card};
mod pix;
mod lastchanges;
mod made;
mod heaps;
mod sparse;
mod cardspace;
pub mod cardmem;
mod commitmem;
mod shortmem;
#[cfg(test)]
mod rootreads;
#[cfg(any(test, feature = "diagnostics"))]
mod rootbounds;
#[cfg(test)]
mod softdevice;
#[cfg(test)]
mod bounds;
#[cfg(test)]
mod nulltiles;
#[cfg(test)]
mod slotcard;
mod slotscan;
mod budgets;
mod hostmem;
mod poolheap;
mod seat;
mod ownedslab;
mod uppack;
mod truebytes;
mod upscalerinput;
mod upscalerlib;
pub mod awake;
mod cardawake;
pub mod heapfeed;
/// What ends the host's render passes, counted.
#[cfg(feature = "diagnostics")]
mod passes;
mod passgate;
pub mod pager;
pub mod pieces;
/// Streamed mip levels on the card, under handles (in the title's memory's place).
pub mod mips;
mod bufobj;
mod buildreads;
/// The title's freed view slots, held back from its pool while lists in flight can name them.
pub mod slotfree;
/// The title's graphics records given back, held until no list in flight
/// can read them.
pub mod recfree;
/// Diagnostics: the title's choice of the local lights given a shadow slot, and its cap.
pub mod shadowslots;
/// Which of the switches that save time are on, in one line.
pub mod speedset;
mod memsaves;
/// Kept shadow maps for lamps marked "moving" that stand still.
pub mod lampmaps;
/// Diagnostics: what each host descriptor shows, and those that show a destroyed object.
mod shows;
/// Diagnostics: places read as a buffer that name a texture, and the other way round.
#[cfg(feature = "diagnostics")]
mod asbuffer;
/// Diagnostics: the slots a material's texture-index table names, by what each names.
#[cfg(feature = "diagnostics")]
pub mod tableslots;
pub mod bvh;
mod trees;
pub mod hitloops;
pub mod scenepass;
pub mod swrt;
pub mod swrtfigure;
mod swrtstreet;
mod lightset;
mod swrtsun;
pub mod smallcasters;
pub mod meshempty;
pub mod lowhistory;
mod swrtevery;
mod swrttitle;
mod swrtfill;
mod swrtworld;
pub mod bodies;
pub mod rtbooks;
pub mod rthold;
mod spared;
mod upscaledepth;
pub mod dlss;
pub mod betweens;
pub mod latecam;
pub mod latetick;
pub mod smallturns;
pub mod dlssfg;
pub mod ffx;
mod thrown;
pub mod fsr;
mod fsrfg;
pub use fsrfg::vulkan as fsrfg_vulkan;
pub use mvfg::vulkan as mvfg_vulkan;
mod helixfg;
mod fgcar;
mod fgaside;
mod fgbars;
mod fgclock;
mod fgcommit;
mod fgdrain;
mod fgpace;
mod fgplace;
mod fgrate;
pub mod fgscope;
mod hairtables;
#[cfg(test)]
#[path = "../build/patch.rs"]
mod ffx_patch;
mod mvfg;
mod xefg;
pub mod xess;
pub mod capture;
pub use lgx_gpu_common::console;
pub use lgx_present::antilag;
pub mod copyback;
#[cfg(feature = "diagnostics")]
mod constcheck;
#[cfg(feature = "diagnostics")]
pub mod passrec;
pub mod portals;
mod copyorder;
#[cfg(feature = "diagnostics")]
mod copystat;
/// The diagnostics build's lines on who holds the large parts of the commit.
#[cfg(feature = "diagnostics")]
pub mod bigblocks;
/// The diagnostics build's counting allocator, for the binary to wrap its
/// own in.
#[cfg(feature = "diagnostics")]
pub use copystat::Counting;
mod heaptally;
pub mod ownheap;
pub use heaptally::{Tallied, tally};
mod insist;
mod madeonce;
mod missing;
mod texwrong;
mod aheadlist;
mod lostlist;
pub mod losslearned;
mod lostlook;
mod longwait;
pub use insist::Insisting;
pub mod descriptor;
pub mod device;
mod demoted;
mod draw;
mod perf_flags;
pub use perf_flags::opt_fence_wait;
pub mod dxgi;
pub mod fence;
pub mod frame;
mod finals;
mod cardmarks;
pub mod cardzones;
pub mod phases;
mod fillclose;
mod fillorder;
mod formatviews;
mod freedtex;
mod bufferbook;
mod smallkeep;
mod smallmem;
mod smallpool;
mod twinheap;
mod halves;
pub use lgx_present::hdr;
pub(crate) mod hudless;
mod host;
mod present_host;
pub use present_host::{Beta2Host, register_present};
mod indirect;
mod meshrecords;
pub mod lighting;
pub mod twolights;
pub mod list;
mod cardtrail;
mod lastword;
mod listguard;
mod listpool;
mod landpile;
mod slotsout;
#[cfg(feature = "diagnostics")]
mod loopreport;
/// What all console graphics objects share (`lgx-gpu-common`), with the
/// methods tied to this layer's device and host names.
pub mod object {
    pub use lgx_gpu_common::object::*;
    pub(crate) use crate::objparts::{d3d12_object, parent_device, title_name};
}
mod objparts;
/// Panels drawn over the frame: kept and painted by `lgx-present`, copied
/// into this layer's back buffer here ([`overlay::perf`]: this layer's
/// figures).
pub mod overlay {
    pub use lgx_present::overlay::*;
    mod blit;
    pub mod perf;
    pub(crate) use blit::{record, warm};
}
mod packbc;
pub mod pipeline;
mod presentqueue;
mod primitive;
pub mod query;
pub mod queue;
mod queues;
pub mod inputage;
pub use lgx_present::reflex;
pub mod records_learned;
pub mod regions;
pub mod resource;
/// Root signatures: serialization (`lgx-gpu-common`) and this layer's objects.
pub mod root {
    pub use lgx_gpu_common::root::*;
    pub(crate) use crate::rootsig::create;
}
mod rootsig;
pub mod rootsize;
mod rt;
mod sampler;
mod scopes;
pub mod shader_cache;
#[cfg(test)]
mod shader_manifest;
pub mod shader_replace;
mod shaderparts;
pub mod sharpen;
mod ambient;
mod screenprobes;
mod ours;
mod exposure;
mod postsweep;
mod census;
mod drawcalls;
#[cfg(test)]
mod callparts;
mod localsums;
mod argpages;
mod drawcount;
mod memory;
mod shadow;
mod safecopy;
mod staging;
#[cfg(feature = "diagnostics")]
mod nullviews;
#[cfg(feature = "diagnostics")]
mod skinstat;
pub mod signature;
pub mod texevents;
#[cfg(feature = "diagnostics")]
mod pickwatch;
#[cfg(feature = "diagnostics")]
mod texlevels;
mod texture;
mod titleviews;
pub mod planes;
mod picturesize;
mod firstchain;
pub mod firsttargets;
mod tearing;
mod screenrate;
mod stall;
mod stressmap;
mod shown;
pub mod stutter;
mod slowframes;
pub mod streamed;
pub mod tablefill;
#[allow(dead_code)] // (Storage first: its users follow in the same change.)
mod tablespans;
mod tabledirect;
mod nodevice;
mod optiscaler;
mod guests;
mod vmcalls;
mod watch;
pub mod wcheap;
pub mod wcdemand;
#[cfg(feature = "diagnostics")]
mod writers;

pub use host::{
    HostAdapter, card_is_rx5000, host_adapter, nvidia_card,
    WindowMessageHandler, alt_enter, ask_borderless, borderless_status, dispatch_presenter_message, dred_after_crash, name_window,
    on_failure_ahead, on_presenter_message, shown_by_vulkan, window_name,
};
pub use lgx_gpu_common::registry::{on_every_report, on_failure, on_frame_thread, on_report};
pub use hostmem::{steady_card_bytes, steady_card_use, title_wc_heap};
pub use uploadheaps::proxy as other_dxgi;
pub use nodevice::no_device;

/// Whether our own pass lights the title's screen probes, none of whose rays are traced then. Known once the host device is
/// ([`no_device`]).
pub fn probes_lit_here() -> bool {
    screenprobes::lights()
}
/// Where the title keeps its own word for a cut (`screenprobes::cutword`): whether its light's part of the frame ran, whether the frame
/// is a cut, and the count of such frames; and the sun's direction as that light has it.
///
/// # Safety
/// Two bytes, an aligned `u32` and three aligned `f32` that can be read for the whole run.
pub unsafe fn light_cut_at(ran: usize, cut: usize, turn: usize, sun: usize) {
    // SAFETY: the caller's.
    unsafe { screenprobes::cutword::at(ran, cut, turn, sun) };
}
/// Whether the title's rays are traced: not on a card without ray tracing 1.1, nor with `LARP_RAY_QUERIES=0`. Known once
/// the host device is ([`no_device`]); true before.
pub fn rays_traced() -> bool {
    larp_shader::emit::host_ray_queries()
}
pub use titleviews::title_memory_view;
/// For the runtime's changes of mapping (`larp-hle` xmem): `f`, a call
/// that maps (`unmap` false) or takes away (true) a view of title memory,
/// timed with our own memory-map calls in diagnostics builds.
pub fn mapping_call<T>(unmap: bool, f: impl FnOnce() -> T) -> T {
    let _zone = if unmap {
        larp_tracy::zone!("title memory: unmap a view")
    } else {
        larp_tracy::zone!("title memory: map a view")
    };
    vmcalls::timed(f, |_| if unmap { vmcalls::Vm::Unmap } else { vmcalls::Vm::Map })
}
/// The runtime's memory-map calls other than mapping a view into a
/// placeholder and taking one away ([`mapping_call`]).
#[derive(Clone, Copy)]
pub enum MappingCall {
    /// Splitting a placeholder around a range before mapping a view there,
    /// or joining the placeholders a range lies over.
    Split,
}
/// For the runtime's other memory-map calls: `f`, a call of kind `kind`,
/// timed with our own memory-map calls in diagnostics builds; `ok` says
/// whether it did what it was asked (a split that failed is counted apart).
pub fn mapping_call_of<T>(kind: MappingCall, f: impl FnOnce() -> T, ok: impl FnOnce(&T) -> bool) -> T {
    let _zone = match kind {
        MappingCall::Split => larp_tracy::zone!("title memory: split a placeholder"),
    };
    vmcalls::timed(f, |r| match kind {
        MappingCall::Split if ok(r) => vmcalls::Vm::Split,
        MappingCall::Split => vmcalls::Vm::SplitFailed,
    })
}
/// Diagnostics, for the runtime's changes of mapping: counts `n` under
/// `what` (0 scattered mappings, 1 their pages, 2 their runs of addresses
/// that follow one another, 3 pages mapped where they are shown already,
/// 4 placeholder splits not made as the range was known to be one
/// placeholder, 5 of those mappings failing all the same).
pub fn mapping_note(what: usize, n: u64) {
    #[cfg(feature = "diagnostics")]
    vmcalls::mapping_note(what, n);
    #[cfg(not(feature = "diagnostics"))]
    let _ = (what, n);
}
/// Where a change of title memory's mapping comes from ([`mapping_change`]).
#[derive(Clone, Copy)]
pub enum MappingOrigin {
    /// `XMemMapPhysicalPages` called by `XMemMapPhysicalPagesScatter`, page
    /// by page.
    Scatter,
    /// `XMemMapPhysicalPages` called by the title, returning to `at`; the
    /// title's image is at `image` (0 unknown).
    Title { at: usize, image: usize },
}
/// Diagnostics: one change of title memory's mapping from `origin`, mapping
/// (`map`) or clearing `pages` pages.
pub fn mapping_change(origin: MappingOrigin, map: bool, pages: u64) {
    #[cfg(feature = "diagnostics")]
    vmcalls::mapping_change(origin, map, pages);
    #[cfg(not(feature = "diagnostics"))]
    let _ = (origin, map, pages);
}
pub use stall::title_file_read;
pub use watch::{
    ViewShort, kernel_write_begins, kernel_wrote, title_memory_reading, title_memory_remapped,
    title_memory_remapping,
    title_memory_view_again, title_memory_view_call, title_memory_view_cut, title_memory_view_short,
};

/// The system refused the title `size` bytes for its commit limit, and it is
/// asked again: the layer's reserve goes and the page file is grown for it
/// (`crate::shortmem`).
pub fn commit_refused(size: usize) {
    shortmem::title_refused(size as u64);
}
