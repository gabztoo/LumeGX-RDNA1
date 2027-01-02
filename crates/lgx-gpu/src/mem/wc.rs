//! Process-lifetime write-combined heap in mapped local memory.
//! Choose the mapping before claiming the rest of the title window on the card.

use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::System::Memory::{
    MEM_FREE, MEM_RELEASE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_NOACCESS, VirtualAlloc, VirtualFree, VirtualQuery,
};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

use super::WINDOW;
use lgx_vk::mem::TitleMemory;

const GRANULE: u64 = 65536;

// Keep the fixed shader tables, code and null pages above the mapped heap.
pub(crate) const END: u64 = WINDOW.end - (16 << 20);
const TITLE_MIB: u64 = 3840;
/// The title asks for its heap in 2 MiB pages. The driver maps to 64 KiB, wherever it finds room.
const ALIGN: u64 = 2 << 20;

/// Hold free ranges outside the title window during startup only. Existing
/// reservations, including the low graphics slot, stay with their owners.
#[derive(Default)]
pub(crate) struct High(Vec<usize>);

impl High {
    pub fn hold(&mut self, mut at: u64, end: u64) {
        while at < end {
            let mut info = MEMORY_BASIC_INFORMATION::default();
            // SAFETY: query our own address space into a local record.
            if unsafe { VirtualQuery(at as _, &mut info, size_of_val(&info)) } == 0 {
                break;
            }
            let next = (info.BaseAddress as u64).saturating_add(info.RegionSize as u64).min(end);
            if next <= at {
                break;
            }
            let lo = at.next_multiple_of(GRANULE);
            let hi = next & !(GRANULE - 1);
            if info.State == MEM_FREE && hi > lo {
                // SAFETY: reserve only. A racing reservation wins or fails without replacing anything.
                let p = unsafe { VirtualAlloc(lo as _, (hi - lo) as usize, MEM_RESERVE, PAGE_NOACCESS) };
                if !p.is_null() {
                    self.0.push(p as usize);
                }
            }
            at = next;
        }
    }
}

impl Drop for High {
    fn drop(&mut self) {
        for &at in &self.0 {
            // SAFETY: exact bases returned by our MEM_RESERVE calls, released once.
            unsafe { VirtualFree(at as _, 0, MEM_RELEASE) };
        }
    }
}

pub(crate) struct Heap {
    pub at: u64,
    pub len: u64,
    taken: AtomicBool,
}

impl Heap {
    pub fn requested(startup: bool) -> Option<u64> {
        if lgx_vk::device::bar_disabled() {
            return None;
        }
        let size = std::env::var("LGX_WC_VRAM_MIB").ok();
        Self::size(size.as_deref(), startup, larp_core::switch::on_or("LGX_HOST_WC", true))
    }

    fn size(size: Option<&str>, startup: bool, ram: bool) -> Option<u64> {
        let mib = match size {
            Some(value) => value.parse::<u64>().ok()?,
            None if startup && !ram => TITLE_MIB,
            None => return None,
        };
        (1..=TITLE_MIB).contains(&mib).then_some(mib << 20)
    }

    pub fn make(memory: &TitleMemory, dev: &lgx_vk::Device, len: u64) -> Option<Self> {
        #[cfg(test)]
        eprintln!("budgets {:?}, maximum buffer {}", dev.heap_budgets(), dev.caps.max_buffer_size);
        // A small host-visible BAR can be a separate heap from the rest of VRAM.
        let ty = dev.caps.rebar_type?;
        let heap = dev.mem_props.memory_types[ty as usize].heap_index as usize;
        let (used, budget, local) = *dev.heap_budgets().get(heap)?;
        let beside = super::heap::plan(super::heap::card_gib()).map_or(8 << 30, |p| p.beside_mapped);
        if !local || budget.saturating_sub(used) < len + beside {
            tracing::error!(used, budget, "lgx: no room on the card for the title's main heap; it stays in RAM and every read of the card crosses the bus (slow)");
            return None;
        }
        let at = memory.alloc_rebar(len, ALIGN).map_err(|e| {
            #[cfg(test)]
            eprintln!("mapped heap unavailable: {e}");
            tracing::error!(error = %e, "lgx: the title's main heap could not be made on the card; it stays in RAM and every read of the card crosses the bus (slow)");
        }).ok()?;
        if !(WINDOW.start..END).contains(&at) || !at.is_multiple_of(GRANULE) || len > END - at {
            #[cfg(test)]
            eprintln!("mapping outside window {at:#x}");
            let _ = memory.free_rebar(at);
            tracing::error!(at = format_args!("{at:#x}"), "lgx: the card's mapped heap lies outside the title window; the title's stays in RAM and every read of the card crosses the bus (slow)");
            return None;
        }
        tracing::info!(at = format_args!("{at:#x}"), len, "lgx: mapped local heap at the same CPU and GPU address");
        Some(Self { at, len, taken: AtomicBool::new(false) })
    }

    pub fn take(&self, len: u64, lo: u64, hi: u64, align: u64) -> Option<u64> {
        if len != self.len || self.at < lo || self.at + len - 1 > hi || !self.at.is_multiple_of(align.max(1)) {
            tracing::error!(at = format_args!("{:#x}", self.at), have = self.len, len, lo = format_args!("{lo:#x}"), hi = format_args!("{hi:#x}"), align,
                "lgx: the mapped heap does not fit what the title asks for; the title's stays in RAM and every read of the card crosses the bus (slow)");
            return None;
        }
        (!self.taken.swap(true, Ordering::AcqRel)).then_some(self.at)
    }
}

/// `LGX_CARD_HEAP_MIB=<MiB>`: the first part of the title's write-combined heap is mapped card memory, the rest is RAM,
/// for cards the whole heap does not fit on. What lies in which part follows from what each allocation is for
/// ([`super::by_class`]). Both sides see the same bytes in either part, so nothing is copied or tracked.
pub const CARD_HEAP: &str = "LGX_CARD_HEAP_MIB";

/// The driver cuts memory of 16 MiB and less from a block it has mapped already, wherever that lies.
const LEAST: u64 = 32 << 20;

/// The card's part is made of allocations of this size. Windows moves whole allocations out of a full card: 736 MiB in one
/// went to RAM with 300 MiB still free (RX 5700 XT), as no other place that large was left, and all of it was read over the bus.
const PIECE: u64 = 64 << 20;

/// `size` bytes in pieces of [`PIECE`], offset and length; the last takes what is left over, none is under [`LEAST`].
fn pieces(size: u64) -> impl Iterator<Item = (u64, u64)> {
    let n = ((size + LEAST) / PIECE).max(1);
    (0..n).map(move |k| (k * PIECE, if k + 1 == n { size - k * PIECE } else { PIECE }))
}

/// The title's heap, of which the first `card` bytes are card memory: its addresses are held from the start on.
pub(crate) struct Mixed {
    at: u64,
    card: u64,
    /// The ray-tracing area has no span in the card's part: nothing reads it, and it lies in RAM.
    unread: bool,
    taken: AtomicBool,
}

/// The bytes [`CARD_HEAP`] names. `None`: no even number of MiB that leaves RAM beside it.
fn card_part(text: &str) -> Option<u64> {
    let mib = text.trim().parse::<u64>().ok()?;
    (mib % 2 == 0 && mib << 20 >= LEAST && mib < TITLE_MIB).then_some(mib << 20)
}

/// Whether `len` bytes for the whole run fit the card beside what else it has to hold: `beside`, or without a plan for the
/// card's size a third of its budget, at most 8 GiB.
fn has_room(len: u64, used: u64, budget: u64, beside: Option<u64>) -> bool {
    budget.saturating_sub(used) >= len.saturating_add(beside.unwrap_or((budget / 3).min(8 << 30)))
}

/// The PC's RAM, bytes; 0 where Windows does not say.
fn installed() -> u64 {
    // SAFETY: plain data, for which zeros are valid.
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: a structure of the length it names.
    if unsafe { GlobalMemoryStatusEx(&mut m) } != 0 { m.ullTotalPhys } else { 0 }
}

/// Whether a PC with `ram` bytes can take the ray-tracing area from the card: 16 GB for the 256 MiB of a Series S, 32 GB for
/// the 512 of a Series X. (Windows reports a little less than is sold.)
fn ram_for(rays: u64, ram: u64) -> bool {
    ram / 60 >= rays
}

impl Mixed {
    /// Holds the heap's addresses and maps card memory into them, before the title runs and before its window is claimed.
    /// `None` where nothing was asked, the card has no room for it, or it did not work out: the heap is RAM as before.
    pub fn make(card: &TitleMemory, dev: &lgx_vk::Device) -> Option<Self> {
        let text = std::env::var(CARD_HEAP).ok().filter(|t| !t.trim().is_empty())?;
        let Some(size) = card_part(&text) else {
            tracing::error!(asked = text, "lgx: {CARD_HEAP} is not an even number of MiB from 32 to under {TITLE_MIB}; the heap stays in RAM");
            return None;
        };
        // (The title's ray-tracing area has a span in it, which nothing reads with the light without rays.)
        let rays = super::by_class::rays_span();
        let unread = size >= rays + LEAST && crate::trees::area_unread(dev) && ram_for(rays, installed());
        let size = if unread { size - rays } else { size };
        let ty = dev.caps.rebar_type?;
        let heap = dev.mem_props.memory_types[ty as usize].heap_index as usize;
        let (used, budget, local) = *dev.heap_budgets().get(heap)?;
        let beside = super::heap::plan(super::heap::card_gib()).map(|p| p.beside_mapped);
        if !local || !has_room(size, used, budget, beside) {
            tracing::error!(mib = size >> 20, used, budget, "lgx: no room on the card for the part of the title's heap asked for; it stays in RAM and every read of the card crosses the bus (slow)");
            return None;
        }
        let started = std::time::Instant::now();
        let len = TITLE_MIB << 20;
        let at = super::sys::reserve_placeholder(len, WINDOW.start, END - 1, ALIGN)
            .inspect_err(|e| tracing::error!("lgx: no addresses for the title's heap, it stays in RAM: {e}"))
            .ok()?;
        for (s, n) in pieces(size) {
            super::sys::split_placeholder(at + s, n);
        }
        let mut made = Vec::new();
        let result = {
            let _rest = super::ring::Held::all();
            pieces(size).try_for_each(|(s, n)| super::ring::put(card, at + s, n).map(|()| made.push(at + s)))
        };
        // The rest becomes a plain reservation, which can be committed in steps; a placeholder cannot.
        let held = result.is_ok() && {
            super::sys::free_placeholder(at + size);
            // SAFETY: reserves address space only, at the address just freed.
            unsafe { VirtualAlloc((at + size) as _, (len - size) as usize, MEM_RESERVE, PAGE_NOACCESS) as u64 == at + size }
        };
        if !held {
            let why = result.err().map_or_else(|| "its addresses were taken".into(), |e| e.to_string());
            tracing::error!("lgx: card memory could not be mapped into the title's heap, it stays in RAM: {why}");
            for at in made {
                card.unmap_card(at);
            }
            // (Reservations and placeholders of ours that are left keep some addresses of the window; there is room beside them.)
            return None;
        }
        tracing::info!(at = format_args!("{at:#x}"), mib = size >> 20, rays_in_ram = unread, pieces = made.len(), ms = started.elapsed().as_millis() as u64, "lgx: the first part of the title's heap is mapped card memory ({CARD_HEAP})");
        Some(Self { at, card: size, unread, taken: AtomicBool::new(false) })
    }

    /// The heap, if this is the request for it. Its card memory is zeros, as fresh pages are.
    pub fn take(&self, len: u64, lo: u64, hi: u64, align: u64) -> Option<u64> {
        if len != TITLE_MIB << 20 || self.at < lo || self.at + len - 1 > hi || !self.at.is_multiple_of(align.max(1)) || self.taken.swap(true, Ordering::AcqRel) {
            return None;
        }
        // SAFETY: mapped card memory nobody else has yet.
        unsafe { std::ptr::write_bytes(self.at as *mut u8, 0, self.card as usize) };
        Some(self.at)
    }
}

fn mixed(at: u64) -> Option<&'static Mixed> {
    let m = crate::host::vk_made()?.wc_parts.as_ref()?;
    (at.wrapping_sub(m.at) < TITLE_MIB << 20 && m.taken.load(Ordering::Acquire)).then_some(m)
}

/// How much of the title's heap at `base` is card memory for [`super::by_class`] to fill, from its start, and whether the
/// ray-tracing area belongs in RAM.
pub(super) fn card_heap(base: u64) -> Option<(u64, bool)> {
    mixed(base).filter(|m| m.at == base).map(|m| (m.card, m.unread))
}

/// Where RAM the system has to commit begins in `[from, to)`: behind the card memory mapped into the title's heap.
pub(super) fn ram_from(from: u64, to: u64) -> u64 {
    mixed(from).map_or(from, |m| (m.at + m.card).clamp(from, to))
}

/// Whether `at` is card memory mapped into the title's heap.
pub(super) fn in_card_part(at: u64) -> bool {
    mixed(at).is_some_and(|m| at - m.at < m.card)
}

/// Whether `at` is in the title's heap, and that is partly mapped card memory: its addresses are never given back.
pub fn is_mixed(at: u64) -> bool {
    mixed(at).is_some()
}

/// The mapped heap stays bound for the process lifetime, including across buffer boundaries.
pub(super) fn covers(at: u64, len: u64) -> bool {
    crate::host::vk_made().and_then(|host| host.wc.as_ref()).is_some_and(|wc| {
        at.wrapping_sub(wc.at) < wc.len && len <= wc.at + wc.len - at && wc.taken.load(Ordering::Acquire)
    })
}

pub(super) fn owns(at: u64) -> bool {
    crate::host::vk_made().and_then(|host| host.wc.as_ref()).is_some_and(|wc| wc.at == at && wc.taken.load(Ordering::Acquire))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_part_is_a_size() {
        assert_eq!(card_part(" 736 "), Some(736 << 20));
        for wrong in ["", "x", "0", "30", "33", "3840", "-2", "256+96"] {
            assert_eq!(card_part(wrong), None, "{wrong}");
        }
    }

    /// The pieces lie end to end, cover the part, and none is so small that the driver would put it elsewhere.
    #[test]
    fn the_card_part_is_made_of_pieces() {
        for mib in (32..TITLE_MIB).step_by(2) {
            let mut at = 0;
            for (s, n) in pieces(mib << 20) {
                assert!(s == at && (LEAST..PIECE + LEAST).contains(&n), "{mib}: {s:#x}+{n:#x}");
                at += n;
            }
            assert_eq!(at, mib << 20);
        }
        assert_eq!(pieces(736 << 20).count(), 12);
    }

    #[test]
    fn a_pc_short_of_ram_keeps_the_area_on_the_card() {
        const M: u64 = 1 << 20;
        let sold = |gb: u64| gb * 1024 * M - 200 * M;
        assert!(ram_for(256 * M, sold(16)) && ram_for(512 * M, sold(32)));
        assert!(!ram_for(256 * M, sold(12)) && !ram_for(512 * M, sold(16)) && !ram_for(256 * M, 0));
    }

    #[test]
    fn parts_leave_the_card_room() {
        const M: u64 = 1 << 20;
        let beside = Some(2560 * M);
        assert!(has_room(352 * M, 700 * M, 7244 * M, beside) && has_room(352 * M, 700 * M, 7244 * M, None));
        assert!(!has_room(TITLE_MIB * M, 1000 * M, 7244 * M, beside), "the whole heap on an 8 GB card");
        assert!(!has_room(352 * M, 6000 * M, 7244 * M, beside) && !has_room(1, 2, 1, beside));
        assert!(has_room(TITLE_MIB * M, 1000 * M, 32000 * M, None));
    }

    /// The heap as the title asks for it: RAM and card memory side by side, and the card reads and the processor writes both.
    #[test]
    #[ignore = "run alone with LGX_CARD_HEAP_MIB=160 LGX_HOST_WC=1 LGX_SPIRV=1 LGX_RING_ON_CARD=1"]
    fn card_memory_lies_inside_the_titles_heap() {
        const M: u64 = 1 << 20;
        let title = crate::mem::title();
        title.reserve_g().unwrap();
        crate::host::Host::prepare();
        let host = crate::host::vk().unwrap();
        assert!(host.wc_parts.is_some(), "not mapped");
        let len = TITLE_MIB << 20;
        let at = title.reserve_heap(len, WINDOW.start, WINDOW.end - 1, ALIGN).unwrap();
        assert!(is_mixed(at) && is_mixed(at + len - 1) && !is_mixed(at + len));
        // Allocations in RAM, in card memory, and over each kind of edge.
        for (s, n) in [(0, M), (60 * M, 8 * M), (150 * M, 20 * M), (500 * M, M), (len - M, M)] {
            assert!(title.handed_out(at + s, n), "{s:#x}");
        }
        let places = [0, M - 4, 64 * M - 4, 64 * M, 160 * M - 4, 160 * M, 500 * M, len - 4];
        let words: Vec<u64> = places.iter().map(|p| at + p).collect();
        for round in 1..4u32 {
            for (k, &w) in words.iter().enumerate() {
                // SAFETY: committed or mapped above.
                unsafe { (w as *mut u32).write_volatile(round * 1000 + k as u32) };
            }
            std::sync::atomic::fence(Ordering::SeqCst);
            let seen = crate::mem::ring::card_words(&words);
            assert_eq!(seen, (0..words.len() as u32).map(|k| round * 1000 + k).collect::<Vec<_>>());
        }
        for (p, card) in [(0, true), (64 * M - 4, true), (64 * M, true), (160 * M - 4, true), (160 * M, false), (500 * M, false)] {
            assert_eq!(host.memory.reads_ram(at + p), Some(!card), "{p:#x}");
            assert_eq!(crate::mem::slow_to_read(at + p, 4), card, "{p:#x}");
        }
    }

    #[test]
    fn automatic_placement_is_startup_only_and_respects_ram() {
        assert_eq!(Heap::size(None, true, false), Some(0xf000_0000));
        assert_eq!(Heap::size(None, false, false), None);
        assert_eq!(Heap::size(None, true, true), None);
        for value in ["0", "3841", "invalid"] {
            assert_eq!(Heap::size(Some(value), true, false), None);
        }
        assert_eq!(Heap::size(Some("256"), true, true), Some(256 << 20));
    }

    #[test]
    fn mapped_heap_requires_an_exact_fit_and_one_owner() {
        let h = Heap { at: WINDOW.start + GRANULE, len: GRANULE, taken: AtomicBool::new(false) };
        assert_eq!(h.take(1, 0, u64::MAX, 0), None);
        assert_eq!(h.take(h.len, 0, h.at + h.len - 2, 0), None);
        assert_eq!(h.take(h.len, 0, u64::MAX, 2 * GRANULE), None);
        assert_eq!(h.take(h.len, h.at, h.at + h.len - 1, 0), Some(h.at));
        assert_eq!(h.take(h.len, h.at, h.at + h.len - 1, 0), None);
    }

    #[test]
    #[ignore = "run alone with LGX_NO_BAR=1 and LGX_HOST_WC=0"]
    fn shader_uses_imported_pages_without_bar() {
        assert!(lgx_vk::device::bar_disabled());
        assert!(Heap::requested(true).is_none());
        let title = crate::mem::title();
        title.reserve_g().unwrap();
        crate::host::Host::prepare();
        let host = crate::host::vk().unwrap();
        assert!(host.wc.is_none() && !host.caps.rebar());
        let _slab = lgx_vk::HostBuffer::new(&host.dev, 256 << 10, ash::vk::BufferUsageFlags::STORAGE_BUFFER, true).unwrap();
        let len = TITLE_MIB << 20;
        let at = title.reserve_heap(len, WINDOW.start, WINDOW.end - 1, GRANULE).unwrap();
        let low = title.reserve_hot(GRANULE).unwrap();
        let high = at + len - 128;
        assert!(title.handed_out(at, GRANULE) && title.handed_out(high, 128));
        assert!(!title.card_holds(at + len / 2, GRANULE));
        for va in [low, at, high] {
            assert_eq!(title.resolve(va), Some(Some(lgx_vk::mem::Placement::Host)));
            let (buf, offset, _) = host.memory.buffer_at(va).unwrap();
            assert_eq!(host.dev.buffer_address(buf) + offset, va);
        }
        check_shader(&host.dev, &host.memory, at, low, high);
        assert_eq!(lgx_vk::device::HOST_BUFFER_BYTES[1].load(Ordering::Relaxed), 0);
        title.release_g(low).unwrap();
        // The lazy arena belongs to this isolated process for its lifetime.
        assert!(!title.serves(at));
        assert!(title.stepped().contains(&(len, 32 << 20)));
    }

    // Run alone so that startup, including the address-space reservation, is exercised.
    #[test]
    #[ignore = "run alone with LGX_HOST_WC=0 and space for the full mapped heap"]
    fn shader_uses_title_pointers_in_both_windows() {
        let title = crate::mem::title();
        title.reserve_g().unwrap();
        crate::host::Host::prepare();
        let host = crate::host::vk().unwrap();
        let dev = &host.dev;
        let len = TITLE_MIB << 20;
        let at = title.take_mapped_heap(len, WINDOW.start, WINDOW.end - 1, 65536).unwrap();
        title.reserved(at, len, 0x2000_3000, 0x283, 0x2404);
        let low = title.reserve_hot(GRANULE).unwrap();
        assert_eq!(title.resolve(low), Some(Some(lgx_vk::mem::Placement::Host)));
        assert!(low < 1 << 32 && at >= WINDOW.start);
        let high = at + len - 128;
        for va in [low, at, high] {
            let (buf, offset, _) = host.memory.buffer_at(va).unwrap();
            assert_eq!(dev.buffer_address(buf) + offset, va);
        }
        assert!(covers(at, len) && covers(high, 128));
        assert!(!covers(high, 129) && !covers(at, u64::MAX));
        assert!(title.handed_out(high, 128));
        check_shader(dev, &host.memory, at, low, high);
        // A linear texture from the title's write-combined heap must use the mapped bytes.
        use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 64,
            Height: 128,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        assert!(crate::tex::image::linear_in_place(at, &desc, 28, false).is_some());
        assert!(crate::tex::image::linear_in_place(at + len - 256, &desc, 28, false).is_none());
        title.release_g(low).unwrap();
        title.release_served(at).unwrap();
    }

    #[test]
    #[ignore = "run alone on a device with at least 14 GiB free local memory"]
    fn shader_spans_six_gib_of_local_memory() {
        let mut high = High::default();
        high.hold(GRANULE, WINDOW.start);
        high.hold(1 << 40, 0x7fff_ffff_0000);
        let dev = lgx_vk::Device::shared().unwrap();
        let memory = TitleMemory::new(&dev).unwrap();
        high.hold(END, 1 << 40);
        let heaps: Vec<_> = (0..3).map(|_| Heap::make(&memory, &dev, 2 << 30).unwrap()).collect();
        drop(high);
        for h in &heaps {
            let (buf, offset, _) = memory.buffer_at(h.at).unwrap();
            assert_eq!(dev.buffer_address(buf) + offset, h.at);
            eprintln!("local mapping {:#x}..{:#x}", h.at, h.at + h.len);
        }
        check_shader(&dev, &memory, heaps[0].at, heaps[1].at, heaps[2].at + heaps[2].len - 128);
    }

    fn check_shader(dev: &std::sync::Arc<lgx_vk::Device>, memory: &TitleMemory, at: u64, low: u64, high: u64) {
        use ash::vk;
        use lgx_vk::records::{Capper, Kind, Pass, Row, head};
        use lgx_vk::submit::{Submitter, barrier};
        let pass = Pass { table: at, out: high + 32, budget: at + 512, stats: at + 1024 };
        let (buf, offset, _) = memory.buffer_at(at).unwrap();
        let cap = Capper::new(dev).unwrap();
        let submit = Submitter::new(dev).unwrap();
        memory.flush_binds().unwrap();
        for n in [7u32, 43] {
            // SAFETY: live coherent ranges. The preceding dispatch has completed.
            unsafe {
                (pass.budget as *mut u32).write(0);
                (pass.stats as *mut u8).write_bytes(0, lgx_vk::records::STATS as usize);
                (at as *mut [u32; 4]).write(head(2));
                for (i, src) in [low, high].into_iter().enumerate() {
                    (src as *mut [u32; 3]).write([n + i as u32, 2, 1]);
                    ((at + 16) as *mut Row).add(i).write(Row { src, count: 0, index: 0, kind: Kind::Dispatch as u32 });
                }
            }
            // No dirty marks, transfer commands or upload prologue.
            let cmd = submit.begin().unwrap();
            cap.record(cmd.cb, (buf, offset), &pass);
            barrier(&dev.raw, cmd.cb, vk::PipelineStageFlags2::COMPUTE_SHADER, vk::AccessFlags2::SHADER_WRITE,
                vk::PipelineStageFlags2::HOST, vk::AccessFlags2::HOST_READ);
            submit.submit_wait(cmd).unwrap();
            // SAFETY: the two records are in the last 128 bytes of the mapping.
            let got = unsafe { (pass.out as *const [[u32; 5]; 2]).read_volatile() };
            assert_eq!(got, [[n, 2, 1, 0, 0], [n + 1, 2, 1, 0, 0]]);
        }
        eprintln!("shader read {low:#x} and {high:#x} through {at:#x}, wrote {:#x}", pass.out);
    }

    #[test]
    fn mapped_heap_round_trip_on_the_presenting_device() {
        use ash::vk;
        use lgx_vk::{HostBuffer, submit::{Submitter, barrier}};
        let Some(len) = Heap::requested(false) else { return };
        let host = crate::host::vk().expect("Vulkan host");
        let wc = host.wc.as_ref().expect("mapped memory in the title window");
        let title = crate::mem::title();
        let at = title.reserve_heap(len, WINDOW.start, WINDOW.end - 1, 65536).unwrap();
        assert_eq!(at, wc.at);
        assert_eq!(title.resolve(at), Some(None));
        assert!(title.card_holds(at, len));
        assert!(!title.card_holds(at + len - 4, 8));
        let dev = &host.dev;
        let (buffer, offset, left) = host.memory.buffer_at(at).unwrap();
        assert_eq!(offset, 0);
        let (last, tail, remaining) = host.memory.buffer_at(at + len - 4).unwrap();
        assert_eq!(remaining, 4);
        assert_eq!(dev.buffer_address(last) + tail, at + len - 4);
        if left < len {
            assert!(title.card_holds(at + left - 4, 8));
            assert_eq!(host.memory.buffer_at(at + left), Some((last, 0, len - left)));
        }
        assert_eq!(dev.buffer_address(buffer), at);
        let submit = Submitter::new(dev).unwrap();
        let read = HostBuffer::new(dev, 65536, vk::BufferUsageFlags::TRANSFER_DST, false).unwrap();
        let cmd = submit.begin().unwrap();
        // SAFETY: newly assigned coherent mapping, both ends in range, submit_wait before the CPU reads.
        unsafe {
            (at as *mut u32).write_volatile(0x12345678);
            dev.raw.cmd_copy_buffer(cmd.cb, buffer, read.buffer, &[vk::BufferCopy { src_offset: 0, dst_offset: 0, size: 4 }]);
            dev.raw.cmd_fill_buffer(cmd.cb, last, tail, 4, 0x11112222);
            if left < len {
                dev.raw.cmd_fill_buffer(cmd.cb, buffer, left - 4, 4, 1);
                dev.raw.cmd_fill_buffer(cmd.cb, last, 0, 4, 2);
            }
        }
        barrier(&dev.raw, cmd.cb, vk::PipelineStageFlags2::ALL_TRANSFER, vk::AccessFlags2::TRANSFER_WRITE,
            vk::PipelineStageFlags2::HOST, vk::AccessFlags2::HOST_READ);
        submit.submit_wait(cmd).unwrap();
        assert_eq!(&read.bytes()[..4], &0x12345678_u32.to_ne_bytes());
        // SAFETY: the completed transfer wrote this word.
        assert_eq!(unsafe { ((at + len - 4) as *const u32).read_volatile() }, 0x11112222);
        eprintln!("{}: {len} bytes at {at:#x}, both directions passed", host.caps.adapter_name);
        if left < len {
            // SAFETY: both words were written by the completed transfers above.
            assert_eq!(unsafe { ((at + left - 4) as *const u32).read_volatile() }, 1);
            assert_eq!(unsafe { ((at + left) as *const u32).read_volatile() }, 2);
        }
        if left >= 16 << 20 {
            let size = 16 << 20;
            let ram = HostBuffer::new(dev, size, vk::BufferUsageFlags::TRANSFER_SRC, false).unwrap();
            let dst = HostBuffer::new(dev, size, vk::BufferUsageFlags::TRANSFER_DST, true).unwrap();
            let mut samples = [[Vec::new(), Vec::new()], [Vec::new(), Vec::new()]];
            for round in 0..8 {
                for i in [round % 2, 1 - round % 2] {
                    let (src, ptr) = [(ram.buffer, ram.ptr), (buffer, at as *mut u8)][i];
                    let value = (2 * round + i) as u8;
                    let start = std::time::Instant::now();
                    // SAFETY: coherent mappings with at least size bytes, no overlapping submissions.
                    unsafe { ptr.write_bytes(value, size as usize) };
                    let cpu = start.elapsed();
                    let cmd = submit.begin().unwrap();
                    unsafe {
                        dev.raw.cmd_copy_buffer(cmd.cb, src, dst.buffer, &[vk::BufferCopy { src_offset: 0, dst_offset: 0, size }]);
                    }
                    barrier(&dev.raw, cmd.cb, vk::PipelineStageFlags2::ALL_TRANSFER, vk::AccessFlags2::TRANSFER_WRITE,
                        vk::PipelineStageFlags2::HOST, vk::AccessFlags2::HOST_READ);
                    let start = std::time::Instant::now();
                    submit.submit_wait(cmd).unwrap();
                    let transfer = start.elapsed();
                    assert_eq!(dst.bytes()[size as usize - 1], value);
                    if round > 0 {
                        samples[i][0].push(cpu.as_micros());
                        samples[i][1].push(transfer.as_micros());
                    }
                }
            }
            for (name, [mut cpu, mut gpu]) in ["RAM", "mapped"].into_iter().zip(samples) {
                cpu.sort_unstable();
                gpu.sort_unstable();
                eprintln!("{name} 16 MiB median fill {} us, submit and wait {} us", cpu[3], gpu[3]);
            }
        }
        title.release_served(at).unwrap();
    }
}
