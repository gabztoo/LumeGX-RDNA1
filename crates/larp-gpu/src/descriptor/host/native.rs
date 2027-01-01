//! The two tables the console's own code reads (`crate::native_cs`): their views in the title's order, made anew in
//! slots of the view heap at each dispatch. Slot `n` of a block is the table's bytes `32 n` on: a slot is 32 bytes on
//! the card this is for.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS;

use super::{HostHeap, Kept, View, make, null_buffer_view};

/// A block holds both tables: the first from slot 0, the second from slot [`SECOND`].
const BLOCK: u32 = 128;
const SECOND: u32 = 96;
/// Blocks in turn: far more than the dispatches that can be in flight.
const BLOCKS: u32 = 64;
/// The slots of them all.
pub(super) const RING: u32 = BLOCKS * BLOCK;

/// What the ring's slots show, held until a slot is made again.
static HELD: Mutex<Vec<Kept>> = Mutex::new(Vec::new());
static TURN: AtomicU32 = AtomicU32::new(0);

impl HostHeap {
    /// The card's addresses of the two tables, made from the title's tables at `titles` in the next block of slots.
    /// The error: why not (no ring in this heap, or a view that cannot be shown to the console's code as it is).
    pub(crate) fn native_tables(&self, titles: [u64; 2]) -> Result<[u64; 2], String> {
        let ring = self.native_ring.ok_or("the view heap keeps no slots for it")?;
        if self.step != 32 {
            return Err(format!("view slots of {} bytes, not 32", self.step));
        }
        let block = TURN.fetch_add(1, Relaxed) % BLOCKS;
        let first = ring + block * BLOCK;
        let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
        held.resize(RING as usize, None);
        for (table, (&title, offsets)) in titles.iter().zip(crate::native_cs::TABLES).enumerate() {
            for &offset in offsets {
                let slot = table as u32 * SECOND + offset / 32;
                let at = self.cpu(first + slot);
                let kept = match crate::descriptor::view(title + u64::from(offset)) {
                    // Nothing there: reads of it give zeros.
                    None => {
                        null_buffer_view(at);
                        None
                    }
                    Some(View::Constant(address, size)) => raw(address, size, at)
                        .ok_or_else(|| format!("table {table} byte {offset:#x}: constants with no 16-byte copy"))?,
                    Some(view) => {
                        let (kept, shift) = make(&view, at)
                            .ok_or_else(|| format!("table {table} byte {offset:#x}: no view of {view:?}"))?;
                        // (A view of ours whose early bytes a translated shader adds.)
                        if shift != 0 {
                            return Err(format!("table {table} byte {offset:#x}: a view {shift} bytes early"));
                        }
                        kept
                    }
                };
                held[(block * BLOCK + slot) as usize] = kept;
            }
        }
        let address = |slot: u32| self.gpu_handle(slot).ptr;
        let (a, b) = (address(first), address(first + SECOND));
        if a >> 32 != b >> 32 {
            return Err("the two tables' addresses differ in their high half".to_owned());
        }
        Ok([a, b])
    }
}

/// A raw view of the constants at the title's `address`: the console's code reads them as a buffer, wherever a
/// constant view could not lie (not on 256 bytes).
fn raw(address: u64, size: u32, at: D3D12_CPU_DESCRIPTOR_HANDLE) -> Option<Kept> {
    let host = super::host()?;
    let shadow = crate::shadow::find(address, u64::from(size))?;
    // SAFETY: a live buffer.
    let into = shadow.gpu(address).checked_sub(unsafe { shadow.buffer.GetGPUVirtualAddress() })?;
    if into % 16 != 0 {
        return None;
    }
    let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_SRV {
                FirstElement: into / 4,
                NumElements: size.div_ceil(4),
                StructureByteStride: 0,
                Flags: D3D12_BUFFER_SRV_FLAG_RAW,
            },
        },
    };
    // SAFETY: a slot of our heap; the range lies in the host copy.
    unsafe { host.device.CreateShaderResourceView(&shadow.buffer, Some(&desc), at) };
    Some(Some(shadow.shown()))
}
