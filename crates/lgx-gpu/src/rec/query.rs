//! Queries, predication and timestamps. Occlusion queries are the card's with a switch ([`occlusion`]); without
//! it, and for statistics queries and predication, they are counted and skipped, and a resolve of occlusion queries says
//! "visible", so that nothing is left out by a count that was never written. A timestamp (flags bit 0 of the 64-bit
//! write) is stored as a title write of the CPU's performance counter, scaled to the card's tick.

use super::occlusion;
use crate::counters::{Counter, bump};
use crate::obj::list::state;
use crate::obj::{This, once};

fn skipped(this: This, what: &'static str) {
    let s = state(this);
    s.stats.calls += 1;
    s.stats.queries += 1;
    bump(Counter::QueriesSkipped);
    once!(info, "lgx: {what} is not recorded on the card yet");
}

/// `BeginQuery(heap, kind, index)`.
pub(crate) extern "system" fn begin(this: This, h: This, kind: u32, index: u32) {
    if occlusion::on() && kind == 0 && crate::obj::query::heap(h).is_some_and(|q| q.ty == 0 && index < q.count) {
        let s = state(this);
        s.stats.calls += 1;
        s.stats.queries += 1;
        return s.begin_query(h as usize, index);
    }
    skipped(this, "a query");
}

/// `EndQuery(heap, kind, index)`.
pub(crate) extern "system" fn end(this: This, h: This, kind: u32, index: u32) {
    if occlusion::on() && kind == 0
        && let Some(q) = crate::obj::query::heap(h).filter(|q| q.ty == 0)
    {
        let s = state(this);
        s.stats.calls += 1;
        s.stats.queries += 1;
        return s.end_query(h as usize, index, &q.answers);
    }
    skipped(this, "a query");
}

/// `ResolveQueryData(heap, kind, first, count, dst, offset)`.
pub(crate) extern "system" fn resolve(this: This, h: This, kind: u32, first: u32, count: u32, dst: This, offset: u64) {
    state(this).stats.resolves += 1;
    // Occlusion (samples) and its yes or no.
    let visible = match kind {
        0 => occlusion::SEEN,
        1 => 1,
        _ => return skipped(this, "a query resolve"),
    };
    let Some((va, len)) = crate::obj::resource::buffer(dst) else { return skipped(this, "a query resolve") };
    let count = u64::from(count).min(len.saturating_sub(offset) / 8);
    if occlusion::on() && kind == 0
        && let Some(q) = crate::obj::query::heap(h).filter(|q| q.ty == 0)
    {
        let answers: Vec<_> = {
            let mut all = q.answers.lock().unwrap_or_else(|e| e.into_inner());
            (0..count).map(|k| all.get_mut(first as usize + k as usize).and_then(Option::take)).collect()
        };
        if state(this).resolve_queries(va + offset, &answers) {
            occlusion::look(va + offset, answers.len(), answers.iter().flatten().count());
            return;
        }
        once!(warn, "lgx: the answers of occlusion queries lie where the card cannot write them: all is seen");
    }
    skipped(this, "a query resolve");
    for k in 0..count {
        super::gate::write64(this, va + offset + 8 * k, visible, 0);
    }
}

/// `SetPredication(buffer, offset, op)`.
pub(crate) extern "system" fn set_predication(this: This, _buffer: This, _offset: u64, _op: u32) {
    state(this).stats.predications += 1;
    skipped(this, "predication");
}

/// +0x240 newer (older slot 70, 0x230) `(addr, value, flush, flags)`: flags bit 0 writes a timestamp to `addr`, else
/// `value` is stored there as `write32` stores a word ([`super::gate`]).
pub(crate) extern "system" fn write64(this: This, va: u64, value: u64, flush: u32, flags: u32) {
    if flags & 1 == 0 {
        super::gate::write64(this, va, value, flush);
        return;
    }
    let mut now = 0i64;
    let mut freq = 1i64;
    // SAFETY: plain out parameters.
    unsafe {
        windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut now);
        windows_sys::Win32::System::Performance::QueryPerformanceFrequency(&mut freq);
    }
    let ticks = crate::obj::host().ok().and_then(|h| h.timestamp_frequency(0)).unwrap_or(100_000_000);
    let t = (now as u128 * u128::from(ticks) / freq.max(1) as u128) as u64;
    state(this).stats.timestamps += 1;
    super::gate::write64(this, va, t, flush);
}
