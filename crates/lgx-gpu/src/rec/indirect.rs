//! `ExecuteIndirect`, behind `LGX_INDIRECT` (off by default): argument records and counts are title memory,
//! most of it written by the title's own compute while the list runs. A record nobody wrote holds whatever the memory
//! held, and a count of billions hangs the card, so no call reads the title's record: a pass on the card copies each
//! one under limits first ([`super::capped`]), and the call (`vkCmdDrawIndirect`, `vkCmdDrawIndexedIndirect`,
//! `vkCmdDispatchIndirect`, `vkCmdDrawMeshTasksIndirectEXT`) reads the copy. A record over a limit, or past the call's
//! count, runs nothing. What cannot run is refused, each reason with its counter ([`Refused`]); every call is counted
//! by its kind, run or not.
//!
//! The title: five signatures of one argument, made in 0x142478440 with no root signature (they change no state):
//! draw 16 bytes, indexed draw 20, dispatch 12, mesh dispatch 12, and the console's single dispatch (type 105, flags
//! 0) 12. All ten call sites (0x14248CA90 to 0x14248D500, 0x140094360, 0x144E33E10, 0x14555E800) pass one record and
//! no count buffer.
//!
//! The copy also puts a record in the card's terms: a rectangle list draws 6 vertices where the record says 3, and a
//! mesh dispatch runs its x groups whatever y and z hold, as on the console.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use ash::vk;
use lgx_vk::records::{Kind, RECORD};

use super::state::ListState;
use super::{AllocState, capped, dispatch, draw};
use crate::counters::{Counter, bump};
use crate::obj::list::{allocator_of, state};
use crate::obj::list_signature::{DISPATCH_SINGLE, Form, signature};
use crate::obj::{This, resource};

pub const INDIRECT: &str = "LGX_INDIRECT";

/// Whether indirect calls run (read once).
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(INDIRECT))
}

/// Why an indirect call is not run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// `LGX_INDIRECT` is off.
    Off,
    /// Not a signature of ours, or one with several arguments or a state change.
    Signature,
    /// A single dispatch counted in threads.
    Threads,
    /// A mesh dispatch on a card without mesh shaders.
    Mesh,
    /// An argument or count resource that is not a title buffer, or a record past its end.
    Buffers,
    /// A record address, stride or count address the card cannot read in place.
    Layout,
    /// More records than one pass caps ([`capped::MOST`]).
    Records,
    /// The card holds no memory at the records or the count, or they cross two card buffers; or there is no memory for
    /// the copies.
    Memory,
    /// An indexed draw of a rectangle list.
    Rects,
    /// An indexed draw without an index buffer the card can read.
    IndexBuffer,
    /// The pipeline has no card pipeline.
    Pipeline,
    /// Any other refusal of the direct draw or dispatch path (`ListState::skip` says which).
    Path,
}

impl Refused {
    const ALL: [Refused; 12] = [
        Refused::Off,
        Refused::Signature,
        Refused::Threads,
        Refused::Mesh,
        Refused::Buffers,
        Refused::Layout,
        Refused::Records,
        Refused::Memory,
        Refused::Rects,
        Refused::IndexBuffer,
        Refused::Pipeline,
        Refused::Path,
    ];

    pub fn text(self) -> &'static str {
        match self {
            Refused::Off => "indirect (LGX_INDIRECT is off)",
            Refused::Signature => "indirect: a signature with several arguments or a state change",
            Refused::Threads => "indirect: a dispatch counted in threads",
            Refused::Mesh => "indirect: a mesh dispatch without mesh shaders",
            Refused::Buffers => "indirect: arguments outside a title buffer",
            Refused::Layout => "indirect: a misaligned address or stride",
            Refused::Records => "indirect: too many records in one call",
            Refused::Memory => "indirect: arguments the card holds no memory for",
            Refused::Rects => "indirect: an indexed rectangle list",
            Refused::IndexBuffer => "indirect: no index buffer the card can read",
            Refused::Pipeline => "indirect: no card pipeline",
            Refused::Path => "indirect: refused by the draw path",
        }
    }

    fn counter(self) -> Counter {
        match self {
            Refused::Off => Counter::IndirectOff,
            Refused::Signature => Counter::IndirectSignature,
            Refused::Threads => Counter::IndirectThreads,
            Refused::Mesh => Counter::IndirectMeshRefused,
            Refused::Buffers => Counter::IndirectBuffers,
            Refused::Layout => Counter::IndirectLayout,
            Refused::Records => Counter::IndirectRecords,
            Refused::Memory => Counter::IndirectMemory,
            Refused::Rects => Counter::IndirectRects,
            Refused::IndexBuffer => Counter::IndirectIndexBuffer,
            Refused::Pipeline => Counter::IndirectPipeline,
            Refused::Path => Counter::IndirectPath,
        }
    }

    /// The direct path refused it, and wrote its own reason and skip counts.
    fn by_path(self) -> bool {
        matches!(self, Refused::Pipeline | Refused::Path)
    }
}

/// The counter of a call's kind.
fn kind_counter(form: Option<Form>) -> Counter {
    match form {
        Some(Form::Draw) => Counter::IndirectDraws,
        Some(Form::DrawIndexed) => Counter::IndirectIndexed,
        Some(Form::Dispatch) => Counter::IndirectDispatches,
        Some(Form::DispatchMesh) => Counter::IndirectMesh,
        Some(Form::Other(_)) | None => Counter::IndirectOther,
    }
}

/// A title buffer (address, bytes) and an offset in it; `buffer` is `None` for a resource that is not a buffer.
#[derive(Debug, Clone, Copy)]
struct Place {
    buffer: Option<(u64, u64)>,
    offset: u64,
}

impl Place {
    fn of(resource: This, offset: u64) -> Place {
        Place { buffer: resource::buffer(resource), offset }
    }

    /// The address of `len` bytes at the place, if they are inside the buffer.
    fn at(&self, len: u64) -> Option<u64> {
        let (va, width) = self.buffer.filter(|b| b.0 != 0)?;
        let end = self.offset.checked_add(len)?;
        if end > width {
            return None;
        }
        va.checked_add(self.offset)
    }
}

/// What the card is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Work {
    Draw { indexed: bool },
    Dispatch,
    Mesh,
}

/// An indirect call whose records the card can read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Plan {
    work: Work,
    /// The first record's address, the bytes from one to the next, and how many.
    va: u64,
    stride: u32,
    max: u32,
    /// The count's address.
    count: Option<u64>,
}

/// Whether a call of `form` can run, and how (the rule of the console layout: one argument, records
/// and counts on 4 bytes, a stride that holds the record).
fn plan(form: Form, stride: u32, max: u32, args: Place, count: Option<Place>) -> Result<Plan, Refused> {
    let work = match form {
        Form::Draw => Work::Draw { indexed: false },
        Form::DrawIndexed => Work::Draw { indexed: true },
        Form::Dispatch => Work::Dispatch,
        Form::DispatchMesh => Work::Mesh,
        Form::Other(DISPATCH_SINGLE) => return Err(Refused::Threads),
        Form::Other(_) => return Err(Refused::Signature),
    };
    if !stride.is_multiple_of(4) || u64::from(stride) < form.size() {
        return Err(Refused::Layout);
    }
    // At most 2^32 records of 2^32 bytes: no overflow.
    let span = u64::from(max.saturating_sub(1)) * u64::from(stride) + form.size();
    let va = args.at(span).ok_or(Refused::Buffers)?;
    let count = match count {
        Some(c) => Some(c.at(4).ok_or(Refused::Buffers)?),
        None => None,
    };
    if !va.is_multiple_of(4) || count.is_some_and(|c| !c.is_multiple_of(4)) {
        return Err(Refused::Layout);
    }
    if max > capped::MOST {
        return Err(Refused::Records);
    }
    Ok(Plan { work, va, stride, max, count })
}

/// The bytes of an index buffer view the card may read: whole indices, inside the view and the `room` left in the
/// card buffer; `None` for an address off the index size or an empty view.
pub(super) fn index_bytes(va: u64, size: u32, room: u64, ty: vk::IndexType) -> Option<u64> {
    let each = if ty == vk::IndexType::UINT16 { 2 } else { 4 };
    let bytes = u64::from(size).min(room) / each * each;
    (va != 0 && va.is_multiple_of(each) && bytes != 0).then_some(bytes)
}

/// The reason behind a refusal of the direct path, which wrote it to `skip`.
fn path_reason(s: &ListState) -> Refused {
    if [draw::NO_PIPELINE, draw::NOT_YET].contains(&s.skip) { Refused::Pipeline } else { Refused::Path }
}

/// Records `p` on a list of `alloc`.
fn run(s: &mut ListState, alloc: &AllocState, p: &Plan) -> Result<(), Refused> {
    s.skip = "";
    let (Some(_), Some(host)) = (s.recording(), crate::host::vk()) else {
        s.skip = "no command buffer";
        s.stats.skipped += 1;
        return Err(Refused::Path);
    };
    let rects = s.topology == draw::RECT_LIST;
    let whole = crate::pso::spirv::on();
    let kind = match p.work {
        Work::Dispatch => Kind::Dispatch,
        Work::Mesh => Kind::Mesh,
        Work::Draw { indexed: true } => Kind::DrawIndexed,
        Work::Draw { indexed: false } if rects && !whole => Kind::Rects,
        Work::Draw { indexed: false } => Kind::Draw,
    };
    super::ledger::range("indirect arguments", p.va, u64::from(p.max.max(1)) * u64::from(p.stride));
    let records = capped::Records::new(host, kind, p.va, p.stride, p.max, p.count).ok_or(Refused::Memory)?;
    let d = &host.dev.raw;
    match p.work {
        Work::Dispatch => {
            let Some((cb, host, made)) = dispatch::ready(s) else { return Err(path_reason(s)) };
            let bound = capped::with(s, alloc, records, |s| dispatch::bind(s, cb, host, &made));
            let Some((user, copies)) = bound else { return Err(path_reason(s)) };
            let (args, at) = copies.ok_or(Refused::Memory)?;
            crate::rec::trail::note_other(cb, "indirect dispatch (records, copy)", p.va, s.capped.seen);
            super::program_time::dispatch_stamp(cb, s.kind, made.names, true);
            super::inputs::groups(cb, host, &made, args, at);
            // (Vulkan has no dispatch of many records)
            s.batch.dispatch_commands += u64::from(p.max);
            for k in 0..p.max {
                // SAFETY: a recording command buffer of this thread, its compute pipeline and user data just bound;
                // the record is a capped copy in a slab (INDIRECT_BUFFER usage), on 4 bytes.
                unsafe { d.cmd_dispatch_indirect(cb, args, at + u64::from(k) * u64::from(RECORD)) };
            }
            dispatch::finish(s, cb, &made, &user);
        }
        Work::Draw { indexed } => {
            if rects && indexed && !whole {
                return Err(Refused::Rects);
            }
            // The record's index range is the card's to choose: the view goes with its size, so the card stops at its
            // end (the hardware's index limit) and reads no memory it may not hold.
            let ib = if indexed {
                let ty = draw::index_type(s.ib.format);
                let (buffer, offset, room) = host.memory.buffer_at(s.ib.va).ok_or(Refused::IndexBuffer)?;
                let bytes = index_bytes(s.ib.va, s.ib.size, room, ty).ok_or(Refused::IndexBuffer)?;
                if !crate::mem::title().card_holds(s.ib.va, bytes) {
                    return Err(Refused::IndexBuffer);
                }
                Some(super::held::IndexPlace { of: s.ib, buffer, offset, bytes, ty })
            } else {
                None
            };
            let ready = capped::with(s, alloc, records, |s| draw::prepare(s, indexed));
            let Some(((cb, _), copies)) = ready else { return Err(path_reason(s)) };
            let Some((args, at)) = copies else {
                s.drawn();
                return Err(Refused::Memory);
            };
            crate::rec::trail::note_other(cb, "indirect draw (records, count)", p.va, u64::from(p.max));
            if let Some(place) = ib {
                s.bind_index(&mut super::held::Card(host, cb), place);
            }
            // SAFETY: inside the pass `prepare` began; the records are capped copies in a slab (INDIRECT_BUFFER usage),
            // on 4 bytes; the indices are in a card buffer of title memory, on bound memory; the device has every draw
            // feature the card offers enabled.
            unsafe {
                if ib.is_some() {
                    d.cmd_draw_indexed_indirect(cb, args, at, p.max, RECORD);
                } else {
                    d.cmd_draw_indirect(cb, args, at, p.max, RECORD);
                }
            }
            draw::finish(s);
        }
        Work::Mesh if super::stream::on(host) => {
            if !super::stream::run(s, alloc, super::stream::Ask::Records(records)) {
                return Err(path_reason(s));
            }
        }
        Work::Mesh => {
            let mesh = host.dev.mesh.as_ref().ok_or(Refused::Mesh)?;
            let ready = capped::with(s, alloc, records, |s| draw::prepare_as(s, false, true));
            let Some(((cb, _), copies)) = ready else { return Err(path_reason(s)) };
            let Some((args, at)) = copies else {
                s.drawn();
                return Err(Refused::Memory);
            };
            crate::rec::trail::note_other(cb, "indirect mesh dispatch (records, count)", p.va, u64::from(p.max));
            if crate::counters::batch_stats() {
                s.batch.mesh(&s.stats, args, at, u64::from(p.max) * u64::from(RECORD));
            }
            // SAFETY: inside the pass `prepare_as` began, with a mesh pipeline bound; the records as above.
            unsafe { mesh.cmd_draw_mesh_tasks_indirect(cb, args, at, p.max, RECORD) };
            draw::finish(s);
        }
    }
    s.stats.indirect += 1;
    bump(Counter::IndirectRun);
    Ok(())
}

fn refuse(s: &mut ListState, why: Refused, form: Option<Form>, max: u32) {
    s.queries.missed();
    s.stats.indirect_refused += 1;
    bump(Counter::IndirectRefused);
    bump(why.counter());
    if !why.by_path() {
        s.stats.skipped += 1;
        s.skip = why.text();
        super::skips::count("indirect", why.text());
    }
    static SAID: [AtomicBool; Refused::ALL.len()] = [const { AtomicBool::new(false) }; Refused::ALL.len()];
    if !SAID[why as usize].swap(true, Ordering::Relaxed) {
        tracing::info!(reason = why.text(), path = s.skip, ?form, max, "lgx: ExecuteIndirect refused (first for this reason)");
    }
}

/// +0x1e8 newer (older slot 59, 0x1d8) `ExecuteIndirect(signature, max, args, args_offset, count, count_offset)`.
pub(crate) extern "system" fn execute_indirect(this: This, sig: This, max: u32, args: This, args_offset: u64, count: This, count_offset: u64) {
    let s = state(this);
    s.stats.calls += 1;
    if max == 0 {
        return;
    }
    let sig = signature(sig);
    let form = sig.map(|g| g.form);
    bump(kind_counter(form));
    let done = match sig {
        _ if !on() => Err(Refused::Off),
        None => Err(Refused::Signature),
        Some(g) => {
            let count = (!count.is_null()).then(|| Place::of(count, count_offset));
            plan(g.form, g.stride, max, Place::of(args, args_offset), count).and_then(|p| run(s, allocator_of(this), &p))
        }
    };
    if let Err(why) = done {
        refuse(s, why, form, max);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const VA: u64 = 0x40_0001_0000;

    pub(crate) fn mesh_record(s: &mut ListState, alloc: &AllocState, va: u64) {
        let p = Plan { work: Work::Mesh, va, stride: 12, max: 1, count: None };
        run(s, alloc, &p).unwrap();
    }

    fn place(offset: u64) -> Place {
        Place { buffer: Some((VA, 0x1000)), offset }
    }

    fn one(form: Form, offset: u64) -> Result<Plan, Refused> {
        plan(form, form.size() as u32, 1, place(offset), None)
    }

    /// The title's calls: one record, no count buffer, a stride of the record's size.
    #[test]
    fn the_titles_signatures() {
        let p = one(Form::Draw, 0x20).unwrap();
        assert_eq!(p, Plan { work: Work::Draw { indexed: false }, va: VA + 0x20, stride: 16, max: 1, count: None });
        let p = one(Form::DrawIndexed, 0x14).unwrap();
        assert_eq!((p.work, p.va, p.stride), (Work::Draw { indexed: true }, VA + 0x14, 20));
        let p = one(Form::Dispatch, 0xc).unwrap();
        assert_eq!((p.work, p.va, p.stride), (Work::Dispatch, VA + 0xc, 12));
        let p = one(Form::DispatchMesh, 0x30).unwrap();
        assert_eq!((p.work, p.va, p.stride), (Work::Mesh, VA + 0x30, 12));
        assert_eq!(one(Form::Other(DISPATCH_SINGLE), 0), Err(Refused::Threads));
        assert_eq!(one(Form::Other(5), 0), Err(Refused::Signature), "a state change");
        assert_eq!(one(Form::Other(-2), 0), Err(Refused::Signature), "two arguments");
    }

    #[test]
    fn records_stay_inside_their_buffer() {
        assert!(one(Form::Draw, 0x1000 - 16).is_ok());
        assert_eq!(one(Form::Draw, 0x1000 - 12), Err(Refused::Buffers));
        assert_eq!(one(Form::Draw, u64::MAX - 3), Err(Refused::Buffers), "no wrap");
        assert_eq!(plan(Form::Draw, 16, 1, Place { buffer: None, offset: 0 }, None), Err(Refused::Buffers));
        assert_eq!(plan(Form::Draw, 16, 1, Place { buffer: Some((0, 0x1000)), offset: 0 }, None), Err(Refused::Buffers));
        // The last record needs its own bytes only, not a whole stride.
        assert!(plan(Form::Draw, 32, 128, place(16), None).is_ok());
        assert_eq!(plan(Form::Draw, 32, 128, place(20), None), Err(Refused::Buffers));
        assert_eq!(plan(Form::Draw, u32::MAX - 3, u32::MAX, place(0), None), Err(Refused::Buffers));
    }

    #[test]
    fn addresses_and_strides_the_card_reads() {
        for form in [Form::Draw, Form::DrawIndexed, Form::Dispatch, Form::DispatchMesh] {
            assert_eq!(one(form, 2), Err(Refused::Layout));
            let size = form.size() as u32;
            assert_eq!(plan(form, size - 4, 1, place(0), None), Err(Refused::Layout));
            assert_eq!(plan(form, size + 2, 1, place(0), None), Err(Refused::Layout));
            assert_eq!(plan(form, 0, 1, place(0), None), Err(Refused::Layout));
            assert!(plan(form, size + 4, 2, place(0), None).is_ok());
        }
    }

    #[test]
    fn counts_and_calls_of_many_records() {
        let p = plan(Form::DrawIndexed, 20, 8, place(0), Some(place(0x800))).unwrap();
        assert_eq!((p.count, p.max), (Some(VA + 0x800), 8));
        assert_eq!(plan(Form::Draw, 16, 8, place(0), Some(place(0x802))), Err(Refused::Layout));
        assert_eq!(plan(Form::Draw, 16, 8, place(0), Some(place(0xffe))), Err(Refused::Buffers));
        assert_eq!(plan(Form::Draw, 16, 8, place(0), Some(Place { buffer: None, offset: 0 })), Err(Refused::Buffers));
        assert_eq!(plan(Form::Dispatch, 12, 1, place(0), Some(place(0x800))).unwrap().count, Some(VA + 0x800));
        assert!(plan(Form::Dispatch, 12, capped::MOST, place(0), None).is_ok());
        assert_eq!(plan(Form::Dispatch, 12, capped::MOST + 1, place(0), None), Err(Refused::Records));
    }

    #[test]
    fn index_views_are_cut_to_whole_indices_the_card_has() {
        use vk::IndexType as T;
        assert_eq!(index_bytes(VA, 100, 1 << 20, T::UINT16), Some(100));
        assert_eq!(index_bytes(VA, 102, 1 << 20, T::UINT32), Some(100));
        assert_eq!(index_bytes(VA + 2, 100, 1 << 20, T::UINT16), Some(100));
        assert_eq!(index_bytes(VA + 2, 100, 1 << 20, T::UINT32), None, "off the index size");
        assert_eq!(index_bytes(VA, 100, 40, T::UINT32), Some(40), "the card buffer ends first");
        assert_eq!(index_bytes(VA, 3, 1 << 20, T::UINT32), None);
        assert_eq!(index_bytes(0, 100, 1 << 20, T::UINT32), None);
    }

    /// Isolate placement with the same cached shader, dispatch size and descriptor table.
    /// Run alone with LGX_SPIRV=1 LGX_WC_VRAM_MIB=3840.
    #[test]
    #[ignore = "requires the title cache and mapped local memory"]
    fn bin_placement() {
        use windows::Win32::Graphics::Direct3D12::{D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_SHADER_BYTECODE};
        use crate::mem::WINDOW;
        use crate::desc::create::{card_buffer, v_slot};
        use lgx_vk::desc::BufferKind;
        let title = crate::mem::title();
        title.reserve_g().unwrap();
        crate::host::Host::prepare();
        let host = crate::host::vk().unwrap();
        let dev = &host.dev;
        let d = &dev.raw;
        // Match the startup mapping. Small allocations may land in a driver arena outside WINDOW.
        let len = 3840u64 << 20;
        let local = title.take_mapped_heap(len, WINDOW.start, WINDOW.end - 1, 65536).unwrap();
        title.reserved(local, len, 0x2000_3000, 0x283, 0x2404);
        let ram = title.reserve_hot(16 << 20).unwrap();
        assert!(ram + (16 << 20) <= 1 << 32);
        assert_eq!(title.resolve(ram), Some(Some(lgx_vk::mem::Placement::Host)));
        title.flush_remaps();
        host.memory.show(ram, 16 << 20).unwrap();
        eprintln!("ram {ram:#x}, local {local:#x}");
        host.memory.flush_binds().unwrap();
        crate::setup::install().unwrap();
        let code = container("8dd8d739047fe557").unwrap();
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC { CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() }, ..Default::default() };
        let mut pso: This = std::ptr::null();
        assert_eq!(crate::obj::pso::create_compute(std::ptr::null(), &desc, &crate::obj::IID_UNKNOWN, &mut pso), 0);
        let sub = lgx_vk::submit::Submitter::new(dev).unwrap();
        // SAFETY: private pool on the device, reset only after synchronous completion.
        let (pool, period) = unsafe {
            let info = vk::QueryPoolCreateInfo::default().query_type(vk::QueryType::TIMESTAMP).query_count(2);
            (d.create_query_pool(&info, None).unwrap(), dev.instance.get_physical_device_properties(dev.pd).limits.timestamp_period)
        };
        const SLOT: u64 = 1 << 20;
        let table = ram + 0xc01000;
        let extra = ram + 0xc02000;
        // Two input counts, two wave totals, the two sets of per-class counters and four output arrays.
        let slots = [0, 1, 2, 3, 4, 5, 6, 7, 8, 36];
        for groups in [1u32, 16, 128] {
            let n = groups * 64;
            let mut timings = [const { Vec::new() }; 8];
            for round in 0..24 {
                for j in 0..8 {
                    let mask = (round + j) % 8;
                    // Mask bits select local inputs (1), counters (2) and outputs (4).
                    let addr = |i: usize| {
                        let bit = match i { 0 | 1 | 36 => 1, 2..=4 => 2, _ => 4 };
                        (if mask & bit == 0 { ram } else { local }) + SLOT * (i.min(9) as u64 + 1)
                    };
                    for i in slots {
                        let a = addr(i);
                        let view = if matches!(i, 0 | 1 | 5 | 6 | 7 | 8) {
                            let f = if i < 2 { vk::Format::R32_UINT } else { vk::Format::R32G32B32A32_UINT };
                            host.desc.texel(a, SLOT, f, i >= 2)
                        } else {
                            card_buffer(a, SLOT, 4, BufferKind::Storage).unwrap()
                        };

                        let slot = if i == 36 { extra + 0x480 } else { table + 32 * i as u64 };
                        // SAFETY: distinct coherent slots in these two heaps, previous dispatch complete.
                        unsafe {
                            (slot as *mut [u8; 32]).write(v_slot(view));
                            (a as *mut u32).write_bytes(0, if (2..=4).contains(&i) { 64 } else { n as usize * 8 });
                            if i < 2 {
                                for k in 0..n { (a as *mut u32).add(k as usize).write(1); }
                            }
                        }
                    }
                    let mut s = ListState::new(0);
                    let cmd = sub.begin().unwrap();
                    s.record_into(Some(cmd.cb));
                    // SAFETY: the created compute object lives throughout this test.
                    s.c.packet = unsafe { pso.cast::<u8>().add(0x10).cast::<crate::obj::pso::Packet>().read() };
                    s.c.user[..15].fill(table as u32);
                    s.c.user[4..10].copy_from_slice(&[extra as u32, table as u32, 3, 64, 1, n]);
                    let (cb, _, made) = dispatch::ready(&mut s).unwrap();
                    dispatch::bind(&mut s, cb, host, made).unwrap();

                    // SAFETY: private reset queries and a bounded dispatch on the pipeline above.
                    unsafe {
                        d.reset_query_pool(pool, 0, 2);
                        d.cmd_write_timestamp2(cb, vk::PipelineStageFlags2::TOP_OF_PIPE, pool, 0);
                        d.cmd_dispatch(cb, groups, 1, 1);
                        d.cmd_write_timestamp2(cb, vk::PipelineStageFlags2::ALL_COMMANDS, pool, 1);
                    }
                    lgx_vk::submit::barrier(d, cb, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_WRITE,
                        vk::PipelineStageFlags2::HOST, vk::AccessFlags2::HOST_READ);
                    s.take_recording();
                    sub.submit_wait(cmd).unwrap();
                    let mut ticks = [0u64; 2];
                    // SAFETY: queue complete, both queries and the coherent result words are available.
                    unsafe {
                        d.get_query_pool_results(pool, 0, &mut ticks, vk::QueryResultFlags::TYPE_64).unwrap();
                        let totals = (addr(2) as *const [u32; 2]).read_volatile();

                        assert_eq!(totals, [n, n], "mask {mask}");
                        // Workgroups can acquire their runs of offsets in either order.
                        // Each of the two scans must still cover every offset exactly once.
                        if round == 0 {
                            for i in [5, 7] {
                                let mut offsets = std::slice::from_raw_parts(addr(i) as *const [u32; 4], n as usize).to_vec();
                                offsets.sort_unstable();
                                for (k, words) in offsets.iter().enumerate() {
                                    assert_eq!(*words, [k as u32; 4], "mask {mask}, slot {i}");
                                }
                            }
                        }
                    }
                    if round >= 4 { timings[mask].push(ticks[1] - ticks[0]); }
                }
            }
            for (mask, mut times) in timings.into_iter().enumerate() {
                times.sort_unstable();
                println!("{groups} groups, local mask {mask}, median {} ns", times[10] as f64 * period as f64);
            }
        }
        // SAFETY: the last submission completed.
        unsafe { d.destroy_query_pool(pool, None) };
    }

    /// The container whose blake3 starts with `id`, from the title's pipeline cache.
    pub(crate) fn container(id: &str) -> Option<Vec<u8>> {
        let path = std::path::Path::new(&std::env::var("LOCALAPPDATA").ok()?).join(r"larp\cache\pipelines\created-shaders.bin");
        let bytes = std::fs::read(path).ok()?;
        let mut rest = bytes.strip_prefix(b"VICPSHD1")?;
        while let Some((n, tail)) = rest.split_first_chunk::<4>() {
            let (c, next) = tail.split_at_checked(u32::from_le_bytes(*n) as usize)?;
            if blake3::hash(c).to_hex().starts_with(id) {
                return Some(c.to_vec());
            }
            rest = next;
        }
        None
    }

    /// The whole way of a title dispatch, on the card: a compute pipeline of the title's (ClearLuminanceFromHDRBinkCS:
    /// one group clears 3 elements of the buffer in its table), its record in title memory. A good record clears, an
    /// unfilled one and one past the count do nothing, and the next good one still runs.
    #[test]
    fn a_title_dispatch_runs_from_its_capped_record() {
        use windows::Win32::Graphics::Direct3D12::{D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_SHADER_BYTECODE};
        let Some(host) = crate::host::vk() else { return println!("skipped: no Vulkan card") };
        let Some(code) = container("9d3ff491fc2f5d84") else { return println!("skipped: no pipeline cache") };
        crate::setup::install().unwrap();
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC { CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() }, ..Default::default() };
        let mut pso: This = std::ptr::null();
        assert_eq!(crate::obj::pso::create_compute(std::ptr::null(), &desc, &crate::obj::IID_UNKNOWN, &mut pso), 0);

        // A page of the 32-bit range a call (not the first: its low address is 0): its table, its record, its count, its output.
        let title = crate::mem::title();
        title.reserve_g().unwrap();
        let base = title.reserve_served(1 << 20, crate::mem::Class::Graphics32, 0, 0, 0).unwrap();
        title.flush_remaps();
        if crate::pso::spirv::on() {
            host.memory.show(base, 1 << 20).unwrap();
        }
        let word = |at: u64| (base + at) as *mut u32;
        let calls: [([u32; 3], Option<u32>, bool); 5] = [([1, 1, 1], None, true), ([u32::MAX; 3], None, false), ([1, 1, 1], Some(0), false), ([0x3F80_0000; 3], Some(9), false), ([1, 1, 1], Some(1), true)];

        let sub = lgx_vk::submit::Submitter::new(&host.dev).unwrap();
        let alloc = AllocState::new(0);
        let mut s = ListState::new(0);
        let cmd = sub.begin().unwrap();
        s.record_into(Some(cmd.cb));
        // SAFETY: the pipeline just made, alive to the end of the test.
        s.c.packet = unsafe { pso.cast::<u8>().add(0x10).cast::<crate::obj::pso::Packet>().read() };
        // One refused by the direct path (zero addresses) caps nothing.
        let zero = plan(Form::Dispatch, 12, 1, Place { buffer: Some((base, 1 << 20)), offset: 0x1100 }, None).unwrap();
        s.c.user[..15].fill(0);
        assert_eq!(run(&mut s, &alloc, &zero), Err(Refused::Path));
        assert_eq!((s.stats.indirect_records, s.stats.host_barriers), (0, 0));
        for (i, (record, count, _)) in calls.iter().enumerate() {
            let page = 0x1000 * (i as u64 + 1);
            let table = crate::desc::create::words(host.desc.texel(base + page + 0x800, 48, vk::Format::R32G32B32A32_UINT, true));
            // SAFETY: committed title memory of this test.
            unsafe {
                word(page).cast::<[u32; 4]>().write_volatile(table);
                word(page + 0x100).cast::<[u32; 3]>().write_volatile(*record);
                word(page + 0x200).write_volatile(count.unwrap_or(0));
                word(page + 0x800).cast::<[u32; 16]>().write_volatile([0xDEAD_BEEF; 16]);
            }
            // (dword 5 is what it reads; its root signature names others, which must not be 0)
            s.c.user[..15].fill((base + page) as u32);
            let at = |offset| Place { buffer: Some((base, 1 << 20)), offset };
            let p = plan(Form::Dispatch, 12, 1, at(page + 0x100), count.map(|_| at(page + 0x200))).unwrap();
            assert_eq!(run(&mut s, &alloc, &p), Ok(()), "{}", s.skip);
        }
        assert_eq!((s.stats.indirect, s.stats.dispatches, s.stats.host_barriers), (5, 5, 2), "one pass for all");
        // And no row either where there is a capping pass.
        s.c.user[..15].fill(0);
        assert_eq!(run(&mut s, &alloc, &zero), Err(Refused::Path));
        assert_eq!(s.stats.indirect_records, 5);
        assert_eq!(s.take_recording(), Some(cmd.cb));

        lgx_vk::submit::barrier(&host.dev.raw, cmd.cb, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_WRITE, vk::PipelineStageFlags2::HOST, vk::AccessFlags2::HOST_READ);
        sub.submit_wait(cmd).unwrap();
        for (i, (record, count, runs)) in calls.iter().enumerate() {
            // SAFETY: as above; the card is done.
            let got = unsafe { word(0x1000 * (i as u64 + 1) + 0x800).cast::<[[u32; 4]; 4]>().read_volatile() };
            let want = if *runs { [[0; 4], [0; 4], [!0; 4], [0xDEAD_BEEF; 4]] } else { [[0xDEAD_BEEF; 4]; 4] };
            assert_eq!(got, want, "{record:x?}, count {count:?}");
        }
        println!("5 records: 2 ran, 3 did nothing");
    }

    /// `refuse` indexes by `as usize`; each reason has a counter and a text of its own.
    #[test]
    fn every_reason_is_counted_apart() {
        for (i, a) in Refused::ALL.into_iter().enumerate() {
            assert_eq!(a as usize, i);
            for b in &Refused::ALL[..i] {
                assert_ne!(a.counter(), b.counter());
                assert_ne!(a.text(), b.text());
            }
        }
        let kinds = [Some(Form::Draw), Some(Form::DrawIndexed), Some(Form::Dispatch), Some(Form::DispatchMesh), None].map(kind_counter);
        for (i, a) in kinds.iter().enumerate() {
            assert!(!kinds[..i].contains(a));
        }
        assert_eq!(kind_counter(Some(Form::Other(105))), Counter::IndirectOther);
    }

    #[test]
    fn the_direct_paths_refusal_is_told_apart() {
        let mut s = ListState::new(0);
        s.skip = draw::NO_PIPELINE;
        assert_eq!(path_reason(&s), Refused::Pipeline);
        s.skip = "a zero address in user data";
        assert_eq!(path_reason(&s), Refused::Path);
        refuse(&mut s, Refused::Path, Some(Form::Draw), 1);
        assert_eq!((s.stats.indirect_refused, s.stats.skipped, s.skip), (1, 0, "a zero address in user data"));
        refuse(&mut s, Refused::Mesh, Some(Form::DispatchMesh), 1);
        assert_eq!((s.stats.indirect_refused, s.stats.skipped, s.skip), (2, 1, Refused::Mesh.text()));
    }
}
