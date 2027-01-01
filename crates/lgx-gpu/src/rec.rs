//! Recording (V1 §3.7): title list calls written on the title's own thread straight into the Vulkan command buffer
//! that title list owns.
//!
//! Each title list has a [`ListState`] and, while it records, one command buffer from its allocator's command pool
//! (a title allocator is one `VkCommandPool` plus slabs, [`slab`]; with `LGX_SHARED_POOLS` it shares pools, [`leases`]);
//! the pool is reset at the allocator's `Reset`, once the card is past it. State calls are stores ([`calls`]); the draw
//! and dispatch paths bind a pipeline made from translated programs and push the title's user data ([`draw`], [`dispatch`]).

pub mod barrier;
pub mod calls;
mod canary;
pub mod capped;
pub mod clear;
pub mod copy;
pub mod dispatch;
pub mod draw;
pub mod foreign;
pub mod freeze;
pub mod pass;
pub mod texcopy;
pub mod gate;
pub mod held;
#[cfg(test)]
mod on_card;
pub mod home;
pub mod indirect;
mod inputs;
pub mod named;
pub mod native;
pub mod pool;
pub mod ledger;
pub mod leases;
pub mod occlusion;
pub mod own_stream;
pub mod program_time;
pub mod query;
pub mod scope;
pub mod skips;
pub mod slab;
pub(crate) mod starts;
pub mod state;
pub mod stream;
pub mod table_blocks;
pub mod tables;
pub mod trail;
pub mod upload;

use std::cell::UnsafeCell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use ash::vk;

use crate::host::Host;
use crate::obj::once;
use crate::sub::MAX_QUEUES;
pub use pool::Pool;
pub use slab::Cursor;
pub use state::ListState;

/// The host device, if the object model's host has one.
pub(crate) fn device() -> Option<&'static Host> {
    crate::obj::host().ok()?.device()
}

/// A command buffer of `allocator`, begun.
pub fn open_host_list(_kind: u32, allocator: &AllocState) -> Option<vk::CommandBuffer> {
    let host = device()?;
    let d = &host.dev.raw;
    let cb = if allocator.shares {
        leases::open(host, allocator.card, allocator.owner.load(Ordering::Acquire), allocator.generation() == 0)?
    } else {
        let pool = allocator.host?;
        let reuse = allocator.free.lock().unwrap_or_else(|e| e.into_inner()).pop();
        // SAFETY: the allocator's pool, used only by this thread (the console's rule).
        let cb = reuse.or_else(|| unsafe { leases::make_buffer(host, allocator.card, pool) })?;
        allocator.made.lock().unwrap_or_else(|e| e.into_inner()).push(cb);
        cb
    };
    // SAFETY: a command buffer of the allocator's, recorded only by this thread (the console's rule).
    unsafe {
        if let Err(e) = d.begin_command_buffer(cb, &vk::CommandBufferBeginInfo::default()) {
            tracing::error!(error = %e, "lgx: vkBeginCommandBuffer");
            leases::close(cb);
            return None;
        }
        program_time::begins(cb);
        Some(cb)
    }
}

/// Ends a command buffer (title `Close`); false: it cannot be submitted (the driver is out of memory).
pub fn close_host_list(cb: vk::CommandBuffer) -> bool {
    let Some(host) = device() else { return true };
    // SAFETY: a command buffer in the recording state, recorded by this thread.
    let ended = unsafe { host.dev.raw.end_command_buffer(cb) }.inspect_err(|e| tracing::error!(error = %e, "lgx: vkEndCommandBuffer")).is_ok();
    // (Behind the end: another thread may take the pool from here on.)
    leases::close(cb);
    ended
}

/// A title allocator's host side: the host allocator, the slabs, and the last host point each queue used it at.
pub struct AllocState {
    pub kind: u32,
    /// The queue of the card its lists go to ([`crate::sub::card_of`]).
    card: usize,
    /// The command pool; none without a host device, or where pools are shared.
    host: Option<vk::CommandPool>,
    /// Its command buffers come from pools it shares with others ([`leases`]), under the name `owner` until its reset.
    shares: bool,
    owner: AtomicU64,
    /// Command buffers made from the pool since its last reset, and those free to record again after it.
    made: Mutex<Vec<vk::CommandBuffer>>,
    free: Mutex<Vec<vk::CommandBuffer>>,
    slabs: UnsafeCell<Cursor>,
    /// Slabs the card writes.
    written: UnsafeCell<Cursor>,
    uploads: UnsafeCell<upload::Uploads>,
    /// Tables of draws and dispatches.
    tables: UnsafeCell<table_blocks::Tables>,
    /// Things its lists use, let go at the reset.
    held: Mutex<Vec<Box<dyn std::any::Any + Send + Sync>>>,
    last_use: [AtomicU64; MAX_QUEUES],
    /// Counts the host allocator's resets: a list kept for execution again is valid only in the generation it was
    /// recorded in.
    generation: AtomicU64,
}

impl AllocState {
    pub fn new(kind: u32) -> AllocState {
        let device = device();
        let shares = leases::on() && device.is_some();
        let card = device.map_or(0, |h| crate::sub::card_of(h, kind));
        let host = device.filter(|_| !shares).and_then(|h| leases::make_pool(h, card));
        leases::ALLOCATORS.fetch_add(1, Ordering::Relaxed);
        AllocState { kind, card, host, shares, owner: AtomicU64::new(leases::owner()), made: Mutex::new(Vec::new()), free: Mutex::new(Vec::new()), slabs: UnsafeCell::new(Cursor::default()), written: UnsafeCell::new(Cursor::default()), uploads: UnsafeCell::new(Default::default()), tables: UnsafeCell::new(Default::default()), held: Mutex::default(), last_use: [const { AtomicU64::new(0) }; MAX_QUEUES], generation: AtomicU64::new(0) }
    }

    /// Whether lists on it can have command buffers.
    pub fn records(&self) -> bool {
        self.host.is_some() || self.shares
    }

    /// The slab cursor.
    ///
    /// # Safety
    /// Only the thread recording a list on this allocator calls it (one at a time, the console's rule), and does
    /// not keep the reference past the call that took it.
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn slabs(&self) -> &mut Cursor {
        // SAFETY: per the caller, no other reference exists.
        unsafe { &mut *self.slabs.get() }
    }

    /// The cursor of the memory the card writes ([`capped`]).
    ///
    /// # Safety
    /// As [`AllocState::slabs`].
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn written(&self) -> &mut Cursor {
        // SAFETY: per the caller, no other reference exists.
        unsafe { &mut *self.written.get() }
    }

    /// The memory handed to the title by its lists.
    ///
    /// # Safety
    /// As [`AllocState::slabs`].
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn uploads(&self) -> &mut upload::Uploads {
        // SAFETY: per the caller, no other reference exists.
        unsafe { &mut *self.uploads.get() }
    }

    /// The tables its lists' draws and dispatches hand to programs.
    ///
    /// # Safety
    /// As [`AllocState::slabs`].
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn tables(&self) -> &mut table_blocks::Tables {
        // SAFETY: per the caller, no other reference exists.
        unsafe { &mut *self.tables.get() }
    }

    /// `thing` stays until the card is past the lists recorded on this allocator (its reset).
    pub fn hold(&self, thing: Box<dyn std::any::Any + Send + Sync>) {
        self.held.lock().unwrap_or_else(|e| e.into_inner()).push(thing);
    }

    /// How many times the host allocator was reset.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// A submission on host queue `queue` ending at `point` used the allocator.
    pub fn used(&self, queue: u32, point: u64) {
        if let Some(at) = self.last_use.get(queue as usize) {
            at.fetch_max(point, Ordering::Release);
        }
    }

    /// Waits (up to 5 s, logged) until the card is past every use. Whether it is.
    fn past(&self) -> bool {
        if let Ok(host) = crate::obj::host() {
            for (queue, at) in self.last_use.iter().enumerate() {
                let point = at.load(Ordering::Acquire);
                if point != 0 && !host.reached(queue as u32, point, Duration::ZERO) {
                    once!(warn, "lgx: an allocator reset before the card finished with it; waiting");
                    if !host.reached(queue as u32, point, Duration::from_secs(5)) {
                        tracing::error!(queue, point, "lgx: allocator still in use after 5 s; not reset");
                        return false;
                    }
                }
            }
        }
        true
    }

    /// Title `Reset`: waits until the card is past every use, then resets the host allocator and rewinds the slabs.
    /// Whether it could.
    pub fn reset(&self) -> bool {
        if !self.past() {
            return false;
        }
        self.generation.fetch_add(1, Ordering::AcqRel);
        if let (Some(pool), Some(h)) = (self.host, device()) {
            // SAFETY: the card is past every command buffer recorded from the pool.
            if let Err(e) = unsafe { h.dev.raw.reset_command_pool(pool, vk::CommandPoolResetFlags::empty()) } {
                tracing::error!(error = %e, "lgx: vkResetCommandPool");
                return false;
            }
            let made = std::mem::take(&mut *self.made.lock().unwrap_or_else(|e| e.into_inner()));
            self.free.lock().unwrap_or_else(|e| e.into_inner()).extend(made);
        }
        if self.shares {
            leases::give_back(self.card, self.owner.swap(leases::owner(), Ordering::AcqRel));
        }
        // (Let go with nothing locked: a thing may retire others.)
        drop(std::mem::take(&mut *self.held.lock().unwrap_or_else(|e| e.into_inner())));
        // SAFETY: a reset happens with no list recording on the allocator.
        unsafe { self.slabs() }.rewind();
        // SAFETY: as above.
        unsafe { self.written() }.rewind();
        // SAFETY: as above.
        unsafe { self.uploads() }.rewind();
        // SAFETY: as above.
        unsafe { self.tables() }.give_back();
        true
    }
}

impl Drop for AllocState {
    fn drop(&mut self) {
        if let (Some(pool), Some(h)) = (self.host, device()) {
            let buffers = [&mut self.made, &mut self.free].map(|v| v.get_mut().unwrap_or_else(|e| e.into_inner()).len()).iter().sum();
            // SAFETY: the title releases an allocator only once its lists are done (the console's rule).
            unsafe { leases::destroy_pool(h, pool, buffers) };
        }
        // (Others are in the same pools: those of an allocator the card is not past are never reset.)
        if self.shares && self.past() {
            leases::give_back(self.card, self.owner.load(Ordering::Acquire));
        }
        leases::ALLOCATORS.fetch_sub(1, Ordering::Relaxed);
        self.tables.get_mut().give_back();
    }
}
