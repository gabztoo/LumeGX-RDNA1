//! The capped copies of a list's indirect records ([`lgx_vk::records`]): no indirect call reads the title's record
//! itself, as nothing on the CPU can tell what it will hold when the card gets there.
//!
//! The title's compute writes records earlier in the same list, with a barrier between, so they are copied after that
//! barrier: at the first indirect call after it, one pass is recorded, and every call up to the next barrier adds its
//! records to the pass's table ([`add`]). The table is memory the CPU writes and the card reads once the list is
//! submitted, so rows may follow the pass's recording. At the next title barrier (or a copy or write of the title's,
//! which have barriers of their own) the pass takes no more ([`Capped::close`]).
//!
//! Both sides of a pass live in the allocator's slabs until its reset: the table with the CPU's blocks, the copies and
//! the list's budget word in a cursor of their own, as the card writes them. A closed list executed again caps again,
//! into the same places (it waits for its earlier execution).

use std::sync::{Mutex, OnceLock};

use ash::vk;
use lgx_vk::HostBuffer;
use lgx_vk::records::{Capper, HEAD, KINDS, Kind, Pass, RECORD, ROW, Row, STATS, Stats, head};

use super::slab::Block;
use super::{AllocState, ListState};
use crate::counters::{Counter, bump};
use crate::host::Host;

/// Rows of a stretch's first pass, and of those after one that filled up.
const FEW: u32 = 64;
const MANY: u32 = 256;
/// The most records of one call.
pub const MOST: u32 = MANY;

/// A recorded pass that takes rows.
struct Open {
    table: Block,
    out: Block,
    rows: u32,
    most: u32,
}

/// A list's capping state.
#[derive(Default)]
pub struct Capped {
    open: Option<Open>,
    single: bool,
    /// The budget word of the command buffer recording now, once it is zeroed in it.
    budget: Option<u64>,
    /// The records of the call being prepared and the address of the list's [`AllocState`] ([`with`]); then their copies.
    asked: Option<(Records, usize)>,
    got: Option<(vk::Buffer, u64)>,
    /// Where the CPU sees the copies made last, for the trail.
    pub(super) seen: u64,
}

impl Capped {
    /// Records written from here on may not be seen by the open pass: the next call starts another.
    pub fn close(&mut self) {
        if let Some(o) = self.open.take() {
            // Publish once, after the last row. The allocator is still recording and
            // the dispatch cannot read the table until the list is submitted.
            // SAFETY: open allocated HEAD bytes before the rows, owned by this list.
            unsafe { o.table.write(&head(o.rows)) };
        }
    }
}

/// The records of one indirect call: `max` of them from `va`, `stride` bytes apart; the address of the call's count, or
/// 0. Only made for memory the card can read, as the program that caps them follows the addresses.
#[derive(Debug, Clone, Copy)]
pub struct Records {
    kind: Kind,
    va: u64,
    stride: u32,
    max: u32,
    count: u64,
}

impl Records {
    /// `None`: the card cannot read all the records, or the count.
    pub fn new(host: &Host, kind: Kind, va: u64, stride: u32, max: u32, count: Option<u64>) -> Option<Records> {
        let bytes = u64::from(max.checked_sub(1)?) * u64::from(stride) + 4 * kind.words() as u64;
        let readable = card_reads(host, va, bytes) && count.is_none_or(|c| card_reads(host, c, 4));
        readable.then_some(Records { kind, va, stride, max, count: count.unwrap_or(0) })
    }
}

impl Records {
    pub(super) fn max(&self) -> u32 {
        self.max
    }

    pub(super) fn count(&self) -> u64 {
        self.count
    }

    /// The address of record `k`.
    pub(super) fn at(&self, k: u32) -> u64 {
        self.va + u64::from(k) * u64::from(self.stride)
    }
}

/// Whether the card can read `len` bytes at `va`: in one card buffer, on memory the card holds.
fn card_reads(host: &Host, va: u64, len: u64) -> bool {
    host.memory.buffer_at(va).is_some_and(|(_, _, room)| room >= len) && crate::mem::title().card_holds(va, len)
}

/// Has `prepare` record all of an indirect call but the call itself, and `r` capped on the way: once nothing can refuse
/// the call any more, and before its render pass begins ([`now`]). So a refused call (its pipeline is not ready, most
/// often) caps nothing and leaves the open pass alone. What `prepare` gave, `None` for a refusal; and the copies'
/// place as [`add`] has it.
pub fn with<T>(s: &mut ListState, alloc: &AllocState, r: Records, prepare: impl FnOnce(&mut ListState) -> Option<T>) -> Option<(T, Option<(vk::Buffer, u64)>)> {
    s.capped.asked = Some((r, std::ptr::from_ref(alloc) as usize));
    let done = prepare(s);
    s.capped.asked = None;
    let got = s.capped.got.take();
    done.map(|t| (t, got))
}

/// Caps the records [`with`] asks for, if any. Called where work of any kind is about to be recorded.
pub(super) fn now(s: &mut ListState) {
    let Some((r, alloc)) = s.capped.asked.take() else { return };
    let (Some(cb), Some(host)) = (s.recording(), crate::host::vk()) else { return };
    // SAFETY: borrowed by the `with` this call is inside of.
    let alloc = unsafe { &*(alloc as *const AllocState) };
    s.capped.single = r.kind == Kind::Mesh && r.max == 1;
    s.capped.got = add(s, alloc, host, cb, &r);
}

/// The program, and what it counts.
struct Shared {
    capper: Capper,
    stats: HostBuffer,
}

static SHARED: OnceLock<Option<Shared>> = OnceLock::new();

fn shared(host: &Host) -> Option<&'static Shared> {
    SHARED
        .get_or_init(|| {
            let make = || -> lgx_vk::Result<Shared> {
                let stats = HostBuffer::new(&host.dev, STATS, vk::BufferUsageFlags::STORAGE_BUFFER, true)?;
                // SAFETY: a new buffer's mapped bytes.
                unsafe { stats.ptr.write_bytes(0, STATS as usize) };
                Ok(Shared { capper: Capper::new(&host.dev)?, stats })
            };
            make().map_err(|e| tracing::error!(error = %e, "lgx: no program to cap indirect records; indirect calls are refused")).ok()
        })
        .as_ref()
}

/// A pass of `most` rows recorded into `cb`.
fn open(s: &mut ListState, alloc: &AllocState, host: &Host, cb: vk::CommandBuffer, most: u32) -> Option<Open> {
    let shared = shared(host)?;
    if s.in_pass() {
        bump(Counter::PassesCapped);
    }
    s.outside_to_cap();
    // SAFETY: the thread recording on the allocator; the references end with each call.
    let table = unsafe { alloc.slabs() }.alloc(&host.dev, HEAD + ROW * most as usize, 16)?;
    // SAFETY: as above.
    let out = unsafe { alloc.written() }.alloc(&host.dev, (RECORD * most) as usize, 16)?;
    let budget = match s.capped.budget {
        Some(at) => at,
        None => {
            // SAFETY: as above.
            let word = unsafe { alloc.written() }.alloc(&host.dev, 4, 4)?;
            // (The title's records: a barrier of the title's to INDIRECT_ARGUMENT shows them to compute programs too
            // ([`super::scope::uses`]), and every command buffer pays what it owes before it ends; what earlier
            // submissions wrote is behind the full barrier each ends with. The table is written by the CPU, the
            // counts are only ever added to, and the copies' block is new.)
            shared.capper.budget(cb, word.buffer, word.offset, super::named::level() >= 2);
            s.stats.host_barriers += 1;
            s.stats.host_calls += 2;
            *s.capped.budget.insert(word.gpu)
        }
    };
    static DIRECT: OnceLock<bool> = OnceLock::new();
    let pass = Pass { table: table.gpu, out: out.gpu, budget, stats: shared.stats.addr };
    if *DIRECT.get_or_init(|| larp_core::switch::on("LGX_DIRECT_CAP")) {
        shared.capper.launch(cb, &pass, None, most, super::named::name(out.buffer));
    } else {
        shared.capper.launch(cb, &pass, Some((table.buffer, table.offset)), 0, super::named::name(out.buffer));
    }
    s.stats.host_barriers += 1;
    s.batch.cap_passes += 1;
    s.stats.host_calls += 4;
    bump(Counter::HostCalls);
    // The list's compute pipeline and user data are gone.
    s.c.resend();
    // Its push constants end the heaps' bindings.
    s.heaps_set = false;
    Some(Open { table, out, rows: 0, most })
}

/// Has the records of a call capped before it: the buffer and offset of its first copy, the rest following
/// [`RECORD`] bytes apart. `None` without memory or the program, or for more than [`MOST`] records. An open render
/// pass ends if a new capping pass is needed; the caller binds its compute pipeline and user data after it.
fn add(s: &mut ListState, alloc: &AllocState, host: &Host, cb: vk::CommandBuffer, r: &Records) -> Option<(vk::Buffer, u64)> {
    if r.max > MOST {
        return None;
    }
    let most = match &s.capped.open {
        Some(o) if o.rows + r.max <= o.most => None,
        Some(_) => Some(MANY),
        None => Some(FEW.max(r.max.next_power_of_two())),
    };
    if let Some(most) = most {
        s.capped.close();
        s.capped.open = Some(open(s, alloc, host, cb, most)?);
    }
    let o = s.capped.open.as_mut()?;
    let first = o.rows;
    for index in 0..r.max {
        let row = Row { src: r.va + u64::from(index) * u64::from(r.stride), count: r.count, index, kind: r.kind as u32 };
        // SAFETY: row `first + index` is under `most`, inside the block; the list is not submitted yet.
        unsafe { o.table.cpu.add(HEAD + ROW * (first + index) as usize).cast::<Row>().write_unaligned(row) };
    }
    o.rows += r.max;
    // SAFETY: inside the block of copies.
    s.capped.seen = unsafe { o.out.cpu.add((RECORD * first) as usize) }.as_ptr() as u64;
    s.batch.cap_rows += u64::from(r.max);
    s.stats.indirect_records += 1;
    Some((o.out.buffer, o.out.offset + u64::from(RECORD) * u64::from(first)))
}

/// Logs what the capping found, if it did anything since the last report.
pub fn report() {
    static LAST: Mutex<[Stats; KINDS]> = Mutex::new([Stats { run: 0, over: 0, spent: 0, last_at: 0, last: [0; 5] }; KINDS]);
    let Some(shared) = SHARED.get().and_then(Option::as_ref) else { return };
    // SAFETY: the counters' mapped memory.
    let now = unsafe { Stats::read(shared.stats.ptr) };
    let before = std::mem::replace(&mut *LAST.lock().unwrap_or_else(|e| e.into_inner()), now);
    for ((kind, n), b) in Kind::ALL.into_iter().zip(now).zip(before) {
        let (run, over, spent) = (n.run.wrapping_sub(b.run), n.over.wrapping_sub(b.over), n.spent.wrapping_sub(b.spent));
        if (run, over, spent) != (0, 0, 0) {
            tracing::info!(
                kind = kind.name(),
                run,
                over_a_limit = over,
                past_the_budget = spent,
                last_refused = format_args!("{:x?} at {:#x}", n.last, n.last_at),
                "lgx: indirect records since the last report"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::Class;
    use lgx_vk::submit::{Submitter, barrier};

    /// Synthetic heavy-frame validation load. No game, intervening draws or streaming.
    #[test]
    #[ignore = "isolated Vulkan timing"]
    fn compare_validation_launches() {
        let host = crate::host::vk().unwrap();
        let dev = &host.dev;
        let submit = Submitter::new(dev).unwrap();
        let cap = Capper::new(dev).unwrap();
        let usage = vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::INDIRECT_BUFFER;
        let buf = HostBuffer::new(dev, 2 << 20, usage, true).unwrap();
        let raw = &dev.raw;
        // SAFETY: the device is live and each query pair is read after submit_wait.
        let (pool, tick) = unsafe {
            let info = vk::QueryPoolCreateInfo::default().query_type(vk::QueryType::TIMESTAMP).query_count(2);
            (raw.create_query_pool(&info, None).unwrap(), dev.instance.get_physical_device_properties(dev.pd).limits.timestamp_period)
        };
        // 181 passes, 6219 rows. Include partially full large batches and short ones.
        let mut passes = Vec::new();
        for i in 0..181u64 {
            let (rows, capacity) = match i { 0..=19 => (200, MANY), 20 => (139, MANY), _ => (13, FEW) };
            let offset = i * 11264;
            let table = buf.addr + offset;
            let src = table + 6144;
            // SAFETY: each 11 KiB region holds the input table, source, and output without overlap.
            unsafe {
                let ptr = buf.ptr.add(offset as usize);
                ptr.cast::<[u32; 4]>().write(head(rows));
                ptr.add(6144).cast::<[u32; 5]>().write([1, 1, 1, 0, 0]);
                for j in 0..rows {
                    ptr.add(HEAD).cast::<Row>().add(j as usize).write(Row { src, count: 0, index: 0, kind: Kind::Mesh as u32 });
                }
            }
            passes.push((offset, capacity, Pass { table, out: table + 6176, stats: buf.addr + 2_050_000, budget: buf.addr + 2_051_024 }));
        }
        let mut times = [Vec::new(), Vec::new()];
        for i in 0..88 {
            let direct = matches!(i % 4, 1 | 2);
            let cmd = submit.begin().unwrap();
            let cb = cmd.cb;
            // SAFETY: the last submission is complete. These words are disjoint from the tables.
            unsafe {
                raw.reset_query_pool(pool, 0, 2);
                buf.ptr.add(2_050_000).write_bytes(0, 2048);
                raw.cmd_write_timestamp2(cb, vk::PipelineStageFlags2::TOP_OF_PIPE, pool, 0);
            }
            for &(offset, capacity, ref pass) in &passes {
                if direct {
                    cap.record_direct(cb, capacity, pass);
                } else {
                    cap.record(cb, (buf.buffer, offset), pass);
                }
            }
            // SAFETY: the pool slot was reset above and this buffer is recording.
            unsafe { raw.cmd_write_timestamp2(cb, vk::PipelineStageFlags2::ALL_COMMANDS, pool, 1) };
            barrier(raw, cb, vk::PipelineStageFlags2::COMPUTE_SHADER, vk::AccessFlags2::SHADER_WRITE,
                vk::PipelineStageFlags2::HOST, vk::AccessFlags2::HOST_READ);
            submit.submit_wait(cmd).unwrap();
            let mut stamps = [0u64; 2];
            // SAFETY: the GPU has finished writing the counter and timestamps.
            unsafe {
                raw.get_query_pool_results(pool, 0, &mut stamps, vk::QueryResultFlags::TYPE_64).unwrap();
                assert_eq!(buf.ptr.add(2_051_024).cast::<u32>().read_volatile(), 6219);
            }
            if i >= 8 {
                times[usize::from(direct)].push((stamps[1] - stamps[0]) as f64 * f64::from(tick) / 1000.);
            }
        }
        // SAFETY: all submissions are complete.
        unsafe { raw.destroy_query_pool(pool, None) };
        for (name, mut samples) in ["indirect", "direct"].into_iter().zip(times) {
            samples.sort_by(f64::total_cmp);
            eprintln!("{name} GPU us p10/median/p90 {:.2}/{:.2}/{:.2}", samples[4], samples[20], samples[36]);
        }
    }

    const UNTOUCHED: [u32; 5] = [0xDEAD_BEEF; 5];

    /// The copy an indirect call would read, as the CPU sees it.
    fn copy_at(alloc: &AllocState, (buffer, offset): (vk::Buffer, u64)) -> *mut [u32; 5] {
        // SAFETY: this thread alone uses the allocator.
        let (cpu, at) = unsafe { alloc.written() }.find(buffer, offset).unwrap();
        assert_eq!(at % 4, 0);
        cpu.as_ptr().cast()
    }

    /// A list in the title's manner, on title memory: records the CPU wrote, records an earlier write of the same list
    /// makes behind a barrier, a refused call, more calls than a pass holds, garbage.
    #[test]
    fn a_lists_calls_get_capped_copies() {
        let Some(host) = crate::host::vk() else {
            eprintln!("skipped: no Vulkan card");
            return;
        };
        let title = crate::mem::title();
        let base = title.reserve_served(1 << 20, Class::Cached, 1 << 32, (1 << 40) - 1, 0).unwrap();
        assert!(title.card_holds(base, 1 << 20));
        title.flush_remaps();
        // SAFETY: committed title memory of this test.
        let put = |at: u64, w: [u32; 5]| unsafe { ((base + at) as *mut [u32; 5]).write_volatile(w) };
        let call = |kind, at: u64, max| Records::new(host, kind, base + at, 32, max, None).unwrap();
        assert!(Records::new(host, Kind::Draw, 0x1000, 32, 1, None).is_none(), "an address the card has nothing at");
        assert!(Records::new(host, Kind::Draw, base, 32, 1, Some(0x1000)).is_none(), "and one of a count");
        assert!(Records::new(host, Kind::Draw, base, 32, 0, None).is_none());

        let sub = Submitter::new(&host.dev).unwrap();
        let alloc = AllocState::new(0);
        let mut s = ListState::new(0);
        let cmd = sub.begin().unwrap();
        s.record_into(Some(cmd.cb));
        let want: std::cell::RefCell<Vec<((vk::Buffer, u64), [u32; 5])>> = Default::default();
        let add = |s: &mut ListState, r: &Records, out: &[[u32; 5]]| {
            let (buffer, first) = super::add(s, &alloc, host, cmd.cb, r).unwrap();
            for (k, w) in out.iter().enumerate() {
                let at = (buffer, first + 20 * k as u64);
                // SAFETY: a copy's place, before the list runs.
                unsafe { copy_at(&alloc, at).write_volatile(UNTOUCHED) };
                want.borrow_mut().push((at, *w));
            }
        };

        // Written by the CPU; garbage beside good ones.
        put(0, [6, 2, 1, 0, 9]);
        put(32, [u32::MAX; 5]);
        put(64, [9, 1, 3, 0, 0]);
        put(96, [40, 0, 0, 0, 0]);
        s.c.applied = 7;
        add(&mut s, &call(Kind::Draw, 0, 1), &[[6, 2, 1, 0, 0]]);
        assert_eq!(s.c.applied, 0, "the title's compute pipeline is bound again after a pass");
        add(&mut s, &call(Kind::DrawIndexed, 32, 1), &[[0; 5]]);
        add(&mut s, &call(Kind::Rects, 64, 1), &[[18, 1, 3, 0, 0]]);
        // A refused call takes no row.
        let rows = |s: &ListState| s.capped.open.as_ref().unwrap().rows;
        assert!(with(&mut s, &alloc, call(Kind::Draw, 0, 1), |_| None::<()>).is_none());
        assert_eq!(rows(&s), 3);
        assert!(s.capped.asked.is_none());
        add(&mut s, &call(Kind::Mesh, 96, 1), &[[40, 1, 1, 0, 0]]);
        assert_eq!(s.stats.host_barriers, 2, "one pass so far, and the list's first barrier");

        // The list itself writes a record over garbage, with barriers around it; a call after it sees the new one.
        put(128, [u32::MAX; 5]);
        put(160, [u32::MAX; 5]);
        s.capped.close();
        let (buffer, offset, _) = host.memory.buffer_at(base + 128).unwrap();
        let d = &host.dev.raw;
        let bytes: Vec<u8> = [8u32, 4, 2].iter().flat_map(|w| w.to_le_bytes()).collect();
        // SAFETY: a recording command buffer; the title buffer holds the range.
        unsafe { d.cmd_update_buffer(cmd.cb, buffer, offset, &bytes) };
        barrier(d, cmd.cb, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_WRITE, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE);
        add(&mut s, &call(Kind::Dispatch, 128, 2), &[[8, 4, 2, 0, 0], [0; 5]]);
        assert_eq!(s.stats.host_barriers, 3);

        // More calls than two passes hold, then the most records one call has, and one more than that.
        for i in 0..400u32 {
            let at = 0x1000 + 32 * u64::from(i);
            let bad = i % 7 == 3;
            put(at, if bad { [0x3F80_0000; 5] } else { [i + 1, 1, 1, 0, 0] });
            add(&mut s, &call(Kind::Dispatch, at, 1), &[if bad { [0; 5] } else { [i + 1, 1, 1, 0, 0] }]);
        }
        assert_eq!(s.stats.host_barriers, 5, "62 rows left in the open pass, then two passes of 256");
        let copies: Vec<_> = (0..MOST).map(|i| if i % 7 == 3 { [0; 5] } else { [i + 1, 1, 1, 0, 0] }).collect();
        add(&mut s, &call(Kind::Mesh, 0x1000, MOST), &copies);
        assert!(super::add(&mut s, &alloc, host, cmd.cb, &call(Kind::Mesh, 0x1000, MOST + 1)).is_none());

        assert_eq!(s.take_recording(), Some(cmd.cb));
        assert!(s.capped.open.is_none());
        barrier(d, cmd.cb, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_WRITE, vk::PipelineStageFlags2::HOST, vk::AccessFlags2::HOST_READ);
        sub.submit_wait(cmd).unwrap();
        for (i, (at, w)) in want.borrow().iter().enumerate() {
            // SAFETY: the card is done with the copy.
            assert_eq!(unsafe { copy_at(&alloc, *at).read_volatile() }, *w, "copy {i}");
        }
        report();
        println!("{} copies as wanted, {} barriers", want.borrow().len(), s.stats.host_barriers);
        s.rebaseline();
        assert!(s.capped.open.is_none() && s.capped.budget.is_none(), "a new command buffer starts over");
    }
}
