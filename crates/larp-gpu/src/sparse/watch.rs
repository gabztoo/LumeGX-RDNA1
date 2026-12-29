//! Whether the tiles of zeros ([`super::zero_heap`]) still hold zeros: read back once a minute, 192 KB on a copy queue
//! of this module's own, and said once for each that changed. A write the layer does not know of (through a view for
//! writing that a program picks by number) was dropped while places without memory were NULL; now it would show in all
//! of them at once, and nothing else would tell.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::*;

const EVERY: Duration = Duration::from_secs(60);

pub(super) struct Watch {
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    pool: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    /// Over the heap's tiles, and where they are copied to.
    over: ID3D12Resource,
    back: ID3D12Resource,
    sent: u64,
    looked: u64,
    last: Option<Instant>,
    told: [bool; ZERO_TILES as usize],
}

// SAFETY: D3D12 objects are free-threaded; the list and its allocator are used under the owner's lock.
unsafe impl Send for Watch {}

impl Watch {
    pub(super) fn new(device: &ID3D12Device, heap: &ID3D12Heap) -> windows::core::Result<Watch> {
        let desc = |flags| D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: ZERO_TILES * TILE,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: flags,
            ..Default::default()
        };
        let there = windows::core::Error::empty;
        // (Off the card's copy engine as well where the copies are: `LARP_COPY_ON_GRAPHICS`.)
        let kind = crate::allocators::copy_type();
        let (mut over, mut back) = (None::<ID3D12Resource>, None::<ID3D12Resource>);
        // SAFETY: plain creations.
        unsafe {
            let flags = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
            device.CreatePlacedResource(heap, 0, &desc(flags), D3D12_RESOURCE_STATE_COMMON, None, &mut over)?;
            device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &desc(D3D12_RESOURCE_FLAG_NONE),
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut back,
            )?;
            let pool: ID3D12CommandAllocator = device.CreateCommandAllocator(kind)?;
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, kind, &pool, None)?;
            list.Close()?;
            Ok(Watch {
                queue: device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: kind, ..Default::default() })?,
                fence: device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                pool,
                list,
                over: over.ok_or_else(there)?,
                back: back.ok_or_else(there)?,
                sent: 0,
                looked: 0,
                last: None,
                told: Default::default(),
            })
        }
    }

    /// Sends a copy if none is under way and one is due at `now`; the tiles a copy that has run finds changed for the
    /// first time, with their first words that are not zero. Waits for nothing.
    pub(super) fn look(&mut self, now: Instant) -> windows::core::Result<Vec<(usize, usize, [u32; 4])>> {
        // SAFETY: a plain query.
        let done = unsafe { self.fence.GetCompletedValue() };
        // (A lost card's fence.)
        if done == u64::MAX {
            return Ok(Vec::new());
        }
        let mut found = Vec::new();
        if self.sent > self.looked && done >= self.sent {
            self.looked = self.sent;
            let mut at = std::ptr::null_mut();
            // SAFETY: the whole buffer, mapped while it is read; the copy into it has run.
            unsafe {
                self.back.Map(0, None, Some(&mut at))?;
                let words = std::slice::from_raw_parts(at.cast::<u32>(), (ZERO_TILES * TILE / 4) as usize);
                for (n, tile) in words.chunks((TILE / 4) as usize).enumerate() {
                    if !self.told[n]
                        && let Some((at, first)) = changed(tile)
                    {
                        self.told[n] = true;
                        found.push((n, at, first));
                    }
                }
                self.back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            }
        }
        if self.sent == self.looked && self.last.is_none_or(|last| now >= last + EVERY) {
            self.last = Some(now);
            // SAFETY: its last use has run; what it names lives with it.
            unsafe {
                self.pool.Reset()?;
                self.list.Reset(&self.pool, None)?;
                self.list.CopyBufferRegion(&self.back, 0, &self.over, 0, ZERO_TILES * TILE);
                self.list.Close()?;
                self.queue.ExecuteCommandLists(&[Some(self.list.cast()?)]);
                self.queue.Signal(&self.fence, self.sent + 1)?;
            }
            self.sent += 1;
        }
        Ok(found)
    }
}

/// The byte at which `tile` is not zero first, and its words from there.
fn changed(tile: &[u32]) -> Option<(usize, [u32; 4])> {
    let at = tile.iter().position(|&w| w != 0)?;
    Some((at * 4, std::array::from_fn(|i| tile.get(at + i).copied().unwrap_or(0))))
}

/// Once a second.
pub(super) fn second() {
    static WATCH: Mutex<Option<Option<Watch>>> = Mutex::new(None);
    let (Some(Zeros(Some(heap))), Some(host)) = (ZERO_HEAP.get(), crate::host::host()) else { return };
    let mut watch = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    let made = watch.get_or_insert_with(|| {
        Watch::new(&host.device, heap).inspect_err(|e| tracing::warn!(error = %e, "tiles of zeros: not looked at")).ok()
    });
    let Some(w) = made else { return };
    match w.look(Instant::now()) {
        Ok(found) => {
            for (n, at, first) in found {
                // (That tile is there for late writes.)
                if n == 1 {
                    tracing::info!("tiles of zeros: the one for places the card writes was written, from byte {at}: {first:08x?}");
                } else {
                    let of = if n == 0 { "streamed geometry" } else { "ray tracing's positions" };
                    tracing::error!(
                        "tiles of zeros: a write nobody told of reached the tile of {of}, from byte {at}: {first:08x?}; \
                         places without memory read this now (LARP_ZERO_TILE=0 leaves the tiles out)"
                    );
                }
            }
        }
        Err(e) => {
            tracing::warn!(error = %e, "tiles of zeros: not looked at any more");
            *made = None;
        }
    }
}
