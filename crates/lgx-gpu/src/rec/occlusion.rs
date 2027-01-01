//! The title's occlusion queries on the card (`LGX_OCCLUSION`): how many pixels of a thing pass the depth test, which the
//! title divides by the pixels it would have in the open: how much of it is seen.
//!
//! The title draws one box for each thing asked about, a query around each, and one more query around everything that
//! is not a box; it reads no answer of that one. So a query here is one card query around the draws between its `Begin`
//! and its `End`, inside one pass. One that another interrupts, that goes over several passes, or that had a draw left
//! out has no answer of its own, and says "all of it is seen", as every query does without the switch.
//!
//! Card queries come in chunks. A list takes one at its first query, resets it in its own command buffer (so a list
//! run again is sound), and its allocator holds it until the card is past the list.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use ash::vk;

use super::state::ListState;
use crate::counters::{Counter, bump};
use crate::obj::once;

pub const OCCLUSION: &str = "LGX_OCCLUSION";

/// Queries of a chunk.
const SLOTS: u32 = 256;
/// The most a list's one update of a buffer may write, in answers.
const MOST: u32 = 65536 / 8;
/// What a query without an answer says: a million pixels, all there are to any test of the title's.
pub(super) const SEEN: u64 = 1 << 20;

/// Whether queries are counted in this run.
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(OCCLUSION))
}

static FREE: Mutex<Vec<vk::QueryPool>> = Mutex::new(Vec::new());

/// [`SLOTS`] card queries, given back with the last who names them.
#[derive(Debug)]
pub struct Chunk(vk::QueryPool);

impl Chunk {
    fn take(d: &ash::Device) -> Option<Arc<Chunk>> {
        let free = FREE.lock().unwrap_or_else(|e| e.into_inner()).pop();
        let info = vk::QueryPoolCreateInfo::default().query_type(vk::QueryType::OCCLUSION).query_count(SLOTS);
        // SAFETY: plain creation on a live device.
        let pool = free.or_else(|| unsafe { d.create_query_pool(&info, None) }.map_err(|e| tracing::error!(error = %e, "lgx: vkCreateQueryPool")).ok())?;
        Some(Arc::new(Chunk(pool)))
    }
}

impl Drop for Chunk {
    fn drop(&mut self) {
        FREE.lock().unwrap_or_else(|e| e.into_inner()).push(self.0);
    }
}

/// Where the card counts, or counted, one query.
#[derive(Debug, Clone)]
pub struct Counted {
    chunk: Arc<Chunk>,
    slot: u32,
    /// The recording that counts it.
    by: u64,
}

/// The answers of a title heap by index: none for a query that was not counted.
pub type Answers = Mutex<Vec<Option<Counted>>>;

/// A title query between its `Begin` and its `End`.
#[derive(Debug)]
struct Open {
    /// The title's heap and the index in it.
    of: (usize, u32),
    at: Counted,
    /// Card counting has begun.
    begun: bool,
    /// It has no answer of its own.
    lost: bool,
}

/// The queries of a list. Only the last one open can be counting.
#[derive(Debug, Default)]
pub struct Queries {
    open: Vec<Open>,
    chunk: Option<(Arc<Chunk>, u32)>,
    counting: bool,
    by: u64,
}

impl Queries {
    /// A draw is left out: the query open now would miss its pixels.
    pub(super) fn missed(&mut self) {
        if let Some(q) = self.open.last_mut() {
            q.lost = true;
        }
    }
}

impl ListState {
    /// A card query for a title query to come.
    fn new_count(&mut self) -> Option<Counted> {
        if self.queries.chunk.as_ref().is_none_or(|c| c.1 == SLOTS) {
            let d = super::pass::card()?;
            let chunk = Chunk::take(d)?;
            // (A reset is outside a pass: once a list, before its first query.)
            let cb = self.outside()?;
            // SAFETY: the card is past the last lists that named the chunk; a recording command buffer, outside a pass.
            unsafe { d.cmd_reset_query_pool(cb, chunk.0, 0, SLOTS) };
            self.keep(&chunk);
            self.queries.chunk = Some((chunk, 0));
        }
        if self.queries.by == 0 {
            static NEXT: AtomicU64 = AtomicU64::new(1);
            self.queries.by = NEXT.fetch_add(1, Ordering::Relaxed);
        }
        let (chunk, next) = self.queries.chunk.as_mut()?;
        *next += 1;
        Some(Counted { chunk: chunk.clone(), slot: *next - 1, by: self.queries.by })
    }

    /// `chunk` stays until the card is past this list.
    fn keep(&self, chunk: &Arc<Chunk>) {
        if let Some(a) = self.allocator {
            // SAFETY: alive while this list records.
            unsafe { a.as_ref() }.hold(Box::new(chunk.clone()));
        }
    }

    /// `Begin` of query `index` of the title's heap `heap`.
    pub(super) fn begin_query(&mut self, heap: usize, index: u32) {
        self.queries.missed();
        self.stop_counting();
        self.queries.open.retain(|q| q.of != (heap, index));
        if let Some(at) = self.new_count() {
            self.queries.open.push(Open { of: (heap, index), at, begun: false, lost: false });
        }
    }

    /// A draw comes next, its pass open in `cb`: the query open now counts it.
    pub(super) fn count_from_here(&mut self, d: &ash::Device, cb: vk::CommandBuffer) {
        if self.queries.counting {
            return;
        }
        let Some(q) = self.queries.open.last_mut().filter(|q| !q.lost) else { return };
        if q.begun {
            q.lost = true;
            return;
        }
        // SAFETY: a recording command buffer of this thread, inside a pass; the slot was reset in this list, is used
        // once, and no other query counts. The device has every feature the card offers, the exact count among them.
        unsafe { d.cmd_begin_query(cb, q.at.chunk.0, q.at.slot, vk::QueryControlFlags::PRECISE) };
        q.begun = true;
        self.queries.counting = true;
    }

    /// Ends the card's count, if one runs: before its pass ends, and at the title's `End` or next `Begin`.
    pub(super) fn stop_counting(&mut self) {
        if !self.queries.counting {
            return;
        }
        let (Some(cb), Some(d)) = (self.recording(), super::pass::card()) else { return };
        self.queries.counting = false;
        if let Some(q) = self.queries.open.last() {
            // SAFETY: begun in this command buffer, in the pass still open.
            unsafe { d.cmd_end_query(cb, q.at.chunk.0, q.at.slot) };
        }
    }

    /// `End` of query `index` of `heap`, whose answers are `answers`.
    pub(super) fn end_query(&mut self, heap: usize, index: u32, answers: &Answers) {
        self.stop_counting();
        let at = self.queries.open.iter().position(|q| q.of == (heap, index));
        let ended = at.map(|at| self.queries.open.remove(at)).filter(|q| q.begun && !q.lost).map(|q| q.at);
        let mut all = answers.lock().unwrap_or_else(|e| e.into_inner());
        let old = all.get_mut(index as usize).map(|a| std::mem::replace(a, ended));
        drop(all);
        drop(old);
    }

    /// Has the card write `answers` to the title's words at `va`. `false`: it cannot reach them.
    pub(super) fn resolve_queries(&mut self, va: u64, answers: &[Option<Counted>]) -> bool {
        use vk::{AccessFlags2 as A, PipelineStageFlags2 as S};
        if answers.is_empty() || answers.len() > MOST as usize || !va.is_multiple_of(8) || !super::gate::in_place(va) {
            return false;
        }
        self.close_records();
        let (Some(d), Some(cb), Some((buffer, offset, _))) = (super::pass::card(), self.outside(), super::pass::card_buffer(va)) else {
            return false;
        };
        // All seen at first; what was counted goes over it.
        let words: Vec<u32> = answers.iter().flat_map(|_| [SEEN as u32, (SEEN >> 32) as u32]).collect();
        if !offset.is_multiple_of(8) || !super::gate::write_words(cb, va, &words, true) {
            return false;
        }
        let mut k = 0;
        while k < answers.len() {
            let Some(first) = &answers[k] else {
                k += 1;
                continue;
            };
            let follows = |(n, a): (usize, &Option<Counted>)| {
                a.as_ref().is_some_and(|a| Arc::ptr_eq(&a.chunk, &first.chunk) && a.slot == first.slot + n as u32 && a.by == first.by)
            };
            let n = answers[k..].iter().enumerate().take_while(|&x| follows(x)).count();
            // Counted by this list: the card waits for the count. By another: the barrier above is behind it if it ran
            // before, and a wait would never end if it does not run; then "seen" stays.
            let own = first.by == self.queries.by;
            if !own {
                once!(info, "lgx: a list resolves queries another one counted");
                self.keep(&first.chunk);
            }
            let flags = vk::QueryResultFlags::TYPE_64 | if own { vk::QueryResultFlags::WAIT } else { vk::QueryResultFlags::empty() };
            // SAFETY: outside a pass; the buffer holds the range (`write_words` looked); the slots were reset and counted.
            unsafe { d.cmd_copy_query_pool_results(cb, first.chunk.0, first.slot, n as u32, buffer, offset + 8 * k as u64, 8, flags) };
            k += n;
        }
        lgx_vk::submit::barrier(d, cb, S::ALL_TRANSFER, A::TRANSFER_WRITE, S::ALL_COMMANDS | S::HOST, A::MEMORY_READ | A::MEMORY_WRITE);
        self.stats.host_calls += 1;
        self.work = true;
        bump(Counter::QueriesAnswered);
        true
    }
}

/// Now and then, before `n` answers at `va` are written again: how many of the last ones there say "nothing is seen",
/// for the log.
pub(super) fn look(va: u64, n: usize, counted: usize) {
    static TURN: AtomicU64 = AtomicU64::new(0);
    if !TURN.fetch_add(1, Ordering::Relaxed).is_multiple_of(512) {
        return;
    }
    // SAFETY: the title's own words, which it has the layer write now; read as another thread may.
    let hidden = (0..n).filter(|&k| unsafe { (*((va + 8 * k as u64) as *const AtomicU64)).load(Ordering::Relaxed) } == 0).count();
    tracing::info!(queries = n, counted, hidden, "lgx: occlusion queries (hidden: of the last answers at this place)");
}
