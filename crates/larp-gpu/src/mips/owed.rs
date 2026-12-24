//! Reads that have landed whole and found no upload memory ([`super::detile`]).
//! Dropped, their levels were lost: the title has them read, as it believes, and
//! does not send them again, so the texture stayed coarse until it next changed
//! its detail, or showed whatever its memory held where nothing whole was shown
//! before.
//!
//! Their bytes are kept and brought up later: a submission that finds it worth
//! asking wakes a thread of the layer's own ([`pay`]), oldest first, until one is
//! refused again. A change with such a read stays open meanwhile, so the handle
//! shows what it showed, and no thread of the title's waits for it
//! ([`super::reads_pending`]). What is kept is bounded ([`most`]): past it the
//! oldest are given up, and their change completes as it did before.

use std::sync::Condvar;
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;

/// The bytes kept at the most: they are commit too, which is what is short.
fn most() -> u64 {
    if crate::commitmem::tight() { 64 << 20 } else { 128 << 20 }
}

/// How many reads wait (asked at every submission); of all since they were last
/// said, those that went up late and those given up.
static WAITING: AtomicU64 = AtomicU64::new(0);
static LATE: AtomicU64 = AtomicU64::new(0);
static GIVEN_UP: AtomicU64 = AtomicU64::new(0);

/// The reads whose bytes have not gone up yet, for want of upload memory.
pub(crate) fn owed() -> u64 {
    WAITING.load(Ordering::Relaxed)
}

fn count(m: &Mips) {
    WAITING.store(m.owed.len() as u64, Ordering::Release);
}

/// The change `read` is of, or the loaded handle's own part, is still there and
/// says it waits from now on (once). Whether it is.
fn waits(m: &mut Mips, read: &mut Read) -> bool {
    let Ok(r) = record_in(&mut m.slots, read.handle) else { return false };
    match read.change {
        Some(id) => {
            let Some(c) = r.changes.iter_mut().find(|c| c.id == id) else { return false };
            c.waits += u32::from(!read.late);
            read.late = true;
            // (A drop behind it may have waited for this one to land.)
            advance(&mut m.store, read.handle, r);
            true
        }
        None => {
            let Some(l) = r.loaded.as_mut() else { return false };
            (l.owed, read.late) = (true, true);
            true
        }
    }
}

/// How many of the oldest go so that the rest holds `most` bytes; the newest
/// stays whatever it holds.
fn over(sizes: impl ExactSizeIterator<Item = u64> + Clone, most: u64) -> usize {
    let (mut held, mut go) = (sizes.clone().sum::<u64>(), 0);
    let all_but_the_newest = sizes.len().saturating_sub(1);
    for bytes in sizes.take(all_but_the_newest) {
        if held <= most {
            break;
        }
        held -= bytes;
        go += 1;
    }
    go
}

/// `read` found no upload memory: it is kept for a later submission.
pub(super) fn owe(read: Read) {
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        tracing::warn!(
            kb = read.memory.len >> 10,
            "mips: no upload memory for texture levels that were read; they are kept and go up with a later submission \
             (said once)"
        );
    });
    let gone = with_mips(|m| keep(m, read, most()));
    if !gone.is_empty() {
        GIVEN_UP.fetch_add(gone.len() as u64, Ordering::Relaxed);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!("mips: texture levels that wait for upload memory are given up: they hold too much memory (said once)");
        });
    }
    payer();
}

/// `read` is the newest of those owed; those given up for it (their bytes are
/// for the caller to free, unlocked).
fn keep(m: &mut Mips, mut read: Read, most: u64) -> Vec<Read> {
    if !waits(m, &mut read) {
        return vec![];
    }
    // (Its change may have been passed by just now.)
    m.owed.push_back(read);
    purge(m);
    let n = over(m.owed.iter().map(|r| r.memory.len as u64), most);
    let gone: Vec<Read> = m.owed.drain(..n).collect();
    for read in &gone {
        give_up(m, read);
    }
    count(m);
    gone
}

/// `read` is not brought up: its change goes on without it.
fn give_up(m: &mut Mips, read: &Read) {
    let Ok(r) = record_in(&mut m.slots, read.handle) else { return };
    match read.change {
        Some(id) => {
            let Some(c) = r.changes.iter_mut().find(|c| c.id == id) else { return };
            c.open -= 1;
            c.waits -= 1;
            advance(&mut m.store, read.handle, r);
        }
        None => {
            if let Some(l) = r.loaded.as_mut() {
                l.owed = false;
            }
        }
    }
}

/// Those whose change or handle is gone go.
fn purge(m: &mut Mips) {
    let Mips { owed, slots, .. } = m;
    owed.retain(|read| {
        record_in(slots, read.handle)
            .is_ok_and(|r| read.change.is_none_or(|id| r.changes.iter().any(|c| c.id == id)))
    });
}

/// `handle` is free: what is owed to it goes.
pub(super) fn released(m: &mut Mips, handle: u64) {
    if !m.owed.is_empty() {
        m.owed.retain(|r| r.handle != handle);
        count(m);
    }
}

/// The bytes of loaded handle `handle`, whose place found no upload memory.
pub(super) fn owe_loaded(handle: u64, shape: Arc<Shape>, hosted: Arc<Hosted>, bytes: &[u8]) {
    let mut copy = Vec::new();
    if copy.try_reserve_exact(bytes.len()).is_err() {
        GIVEN_UP.fetch_add(1, Ordering::Relaxed);
        return;
    }
    copy.extend_from_slice(bytes);
    let at = Box::into_raw(copy.into_boxed_slice()).cast::<u8>();
    let new = (0, shape.layout().desc.mips);
    owe(Read {
        handle,
        change: None,
        shape,
        hosted,
        new,
        offset: 0,
        memory: Arc::new(Memory { at, len: bytes.len() }),
        cpu: false,
        image: None,
        origin: (Kind::Whole, false),
        late: false,
    });
}

/// The bytes of loaded handle `handle` are in upload memory now: they go into
/// the texture it shows, as at its place.
pub(super) fn loaded_up(m: &mut Mips, handle: u64, d: Detiled) {
    let Ok(r) = record_in(&mut m.slots, handle) else { return };
    let (Some(l), Some((_, _, hosted))) = (r.loaded.as_mut(), &r.shown) else { return };
    l.owed = false;
    let Some(Op::Upload { buffer, copies, .. }) = d.upload else { return };
    l.unsent = Some(Unsent { _buffer: buffer.clone(), base: d.base, copies: copies.clone() });
    queue([
        Op::Upload { into: hosted.clone(), buffer, copies },
        // (For what a drain does behind an upload: [`sent`].)
        Op::Shows { handle, hosted: hosted.clone() },
    ]);
}

static WAKE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

/// The thread that brings up what is owed, started at the first refusal;
/// whether there is one.
fn payer() -> bool {
    static RUNS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *RUNS.get_or_init(|| {
        let spawned = std::thread::Builder::new().name("larp-mips-owed".into()).spawn(|| {
            larp_core::stack::commit();
            loop {
                let mut woken = WAKE.0.lock().unwrap_or_else(|e| e.into_inner());
                while !std::mem::take(&mut *woken) {
                    woken = WAKE.1.wait(woken).unwrap_or_else(|e| e.into_inner());
                }
                drop(woken);
                pay();
            }
        });
        if let Err(e) = &spawned {
            tracing::warn!(error = %e, "mips: no thread for texture levels that wait for upload memory; the submissions bring them up");
        }
        spawned.is_ok()
    })
}

/// A PC that rests with less commit left than an ask by the rule leaves
/// ([`crate::shortmem::may_ask`]) is asked this often all the same: the levels'
/// first ask goes by no rule either.
const ANYWAY_MS: u64 = 2_000;

/// A submission is about to start: what is owed is brought up, if it is time to
/// ask for memory again.
pub(super) fn submission() {
    if WAITING.load(Ordering::Acquire) == 0 {
        return;
    }
    let first = with_mips(|m| m.owed.front().map(|r| r.memory.len as u64));
    let Some(first) = first else { return };
    static ASKED: AtomicU64 = AtomicU64::new(0);
    let now = crate::shortmem::now_ms();
    let ask = crate::texevents::upload_ask(first);
    if !crate::shortmem::may_ask(crate::shortmem::Of::Pc, ask) && now < ASKED.load(Ordering::Relaxed) + ANYWAY_MS {
        return;
    }
    ASKED.store(now, Ordering::Relaxed);
    if payer() {
        *WAKE.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
        WAKE.1.notify_one();
    } else {
        pay();
    }
}

/// Brings up what is owed, oldest first, until one is refused again.
pub(super) fn pay() {
    static PAYING: AtomicBool = AtomicBool::new(false);
    if PAYING.swap(true, Ordering::Acquire) {
        return;
    }
    let mut late = 0;
    while let Some(mut read) = with_mips(|m| m.owed.pop_front()) {
        if bring(&mut read) == Brought::Refused {
            with_mips(|m| {
                m.owed.push_front(read);
                purge(m);
            });
            break;
        }
        late += 1;
    }
    let late = LATE.fetch_add(late, Ordering::Relaxed) + late;
    let left = with_mips(|m| {
        count(m);
        m.owed.len()
    });
    if left == 0 && late > 0 {
        LATE.store(0, Ordering::Relaxed);
        let given_up = GIVEN_UP.swap(0, Ordering::Relaxed);
        tracing::info!("mips: texture levels that had no upload memory: {late} reads went up late, {given_up} were given up, none waits");
    }
    PAYING.store(false, Ordering::Release);
}

#[cfg(test)]
mod tests;
