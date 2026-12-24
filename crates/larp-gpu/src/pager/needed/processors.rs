//! The loan for what only the processor reads.
//!
//! The title counts every chunk of its streamed pool alike: those the card reads (a resource map's
//! physical chunks) and those only the processor does (its virtual ones: animations, collision, the
//! descriptions of models). A console has one memory for both. On a PC the budget is lowered for
//! the card's sake, and the processor's part, which takes nothing of the card, fills it as well.
//!
//! So a load refused by the lowered budget that has no physical chunk at all is lent for past the
//! bounds of [`super`], for as much as the processor's part comes to ([`SHARE_OF`]), never past the
//! title's own budget, and only with Windows' memory to spare, of the commit and of the PC's own
//! ([`by_memory`]). The two are told
//! apart by the map's header, which is there before anything is handed out or drawn.
//!
//! **The card gets nothing of it.** What is lent is counted ([`lent`]) and taken as if the lowered
//! budget were that much higher ([`super::lowered`]): what has a part for the card, and the detail
//! of textures, find the room they would have found without the loan, not less and not more. Only
//! what a map without a physical chunk gives back repays it, so the turnover of such maps cannot
//! make it room for the card.
//!
//! Only with `LARP_POOL_LEND_PROCESSOR=1`: in a run with a full pool some 40 MB at the most were lent
//! and nothing came in sooner, as most of what waits has a part for the card. Nor where loads are not
//! (`LARP_STREAM_LOAN_NEEDED`).

use super::*;

/// Of the processor's part without what is lent for it, in hundredths: the most that is lent.
const SHARE_OF: u64 = 85;
/// Commit that stays left whatever is lent: where the layer's caches come back after a shortage
/// (`crate::commitmem::TIGHT_LEFT`), a gigabyte over where they are let go. With less, the loan
/// would take what brings the shortage about.
const COMMIT_LEFT: u64 = crate::commitmem::TIGHT_LEFT;
/// Physical memory that stays free whatever is lent. A PC of 16 GB with a large page file has
/// commit to spare with none of it in memory: the loan would be written out and read in again.
const FREE_LEFT: u64 = 2 << 30;

/// The processor's part of the pool, what is lent for it, and what Windows' memory lets be lent,
/// with the second at which it was asked.
const HELD: usize = 0;
const LENT: usize = 1;
const MEMORY: usize = 2;
const SECOND: usize = 3;

#[cfg(not(test))]
mod cells {
    use super::*;
    static CELLS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
    pub(super) fn get(i: usize) -> u64 {
        CELLS[i].load(Relaxed)
    }
    /// The first two under the title's lock.
    pub(super) fn set(i: usize, v: u64) {
        CELLS[i].store(v, Relaxed);
    }
}

/// A test's own: other tests' arenas come and go meanwhile.
#[cfg(test)]
mod cells {
    use std::cell::Cell;
    thread_local! {
        static CELLS: [Cell<u64>; 4] = const { [const { Cell::new(0) }; 4] };
    }
    pub(super) fn get(i: usize) -> u64 {
        CELLS.with(|c| c[i].get())
    }
    pub(super) fn set(i: usize, v: u64) {
        CELLS.with(|c| c[i].set(v));
    }
}

use cells::{get, set};

thread_local! {
    /// The load this thread is at has no physical chunk and may be lent for here.
    static ALONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
thread_local! {
    pub(in super::super) static ON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// [`free`] as this thread's test has it.
    static FREE: std::cell::Cell<u64> = const { std::cell::Cell::new(32 << 30) };
    /// [`second`], the same way.
    static NOW: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
}

/// Off unless asked for.
fn asked(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1" || v.trim().eq_ignore_ascii_case("on"))
}

fn on() -> bool {
    #[cfg(test)]
    {
        ON.get()
    }
    #[cfg(not(test))]
    {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| asked(std::env::var("LARP_POOL_LEND_PROCESSOR").ok().as_deref()))
    }
}

/// A block or a small page of the processor's was handed out, or went back.
pub(in super::super) fn took(bytes: u64) {
    set(HELD, get(HELD) + bytes);
}

pub(in super::super) fn gave_back(bytes: u64) {
    set(HELD, get(HELD).saturating_sub(bytes));
}

#[cfg(test)]
pub(in super::super) fn held() -> u64 {
    get(HELD)
}

/// A load begins on this thread: whether it may be lent for (`may`), and whether it has nothing for
/// the card (`alone`). Windows is asked once a second.
pub(super) fn load_begins(may: bool, alone: bool) {
    let lends = may && alone && on();
    ALONE.set(lends);
    let second = second();
    if lends && get(SECOND) != second {
        set(SECOND, second);
        let left = if crate::commitmem::watched() { crate::commitmem::left() } else { 0 };
        set(MEMORY, by_memory(left, free(), get(LENT)));
    }
}

pub(super) fn load_ends() {
    ALONE.set(false);
}

/// The second it is, from 1: with none asked in yet the first is another.
fn second() -> u64 {
    #[cfg(test)]
    {
        NOW.get()
    }
    #[cfg(not(test))]
    {
        crate::host::now_us() / 1_000_000 + 1
    }
}

/// The PC's physical memory free now, in bytes; 0 where it is not known.
fn free() -> u64 {
    #[cfg(test)]
    {
        FREE.get()
    }
    #[cfg(not(test))]
    {
        crate::host::available_physical_ram().unwrap_or(0)
    }
}

/// What may be lent with `left` bytes of commit left and `free` of physical memory, `lent` lent
/// already: half of what is over [`COMMIT_LEFT`] and over [`FREE_LEFT`], the less of the two, as the
/// game's other memory grows as well. (With what is lent added, or the loan itself would end it.)
/// It falls by half of what the rest of the PC takes, so it ends by and by and not at once.
fn by_memory(left: u64, free: u64, lent: u64) -> u64 {
    let over = |have: u64, stays: u64| have.saturating_add(lent).saturating_sub(stays) / 2;
    over(left, COMMIT_LEFT).min(over(free, FREE_LEFT))
}

/// The most that may be lent now.
fn most() -> u64 {
    (get(HELD).saturating_sub(get(LENT)) / 100 * SHARE_OF).min(get(MEMORY))
}

/// What is lent, by which the lowered budget counts as higher. Less than was lent where the
/// processor's part or Windows' memory went down since: the pool is then over its budget, and what
/// goes is not replaced until it fits.
pub(in super::super) fn lent() -> u64 {
    match get(LENT) {
        0 => 0,
        lent => lent.min(most()) & !0xFFFF,
    }
}

/// Whether `more` may be lent for the load this thread is at.
pub(super) fn may_lend(more: u64) -> bool {
    ALONE.get() && get(LENT).saturating_add(more) <= most()
}

/// `more` is lent, under the title's lock.
pub(super) fn lend(more: u64) {
    if more != 0 {
        set(LENT, get(LENT) + more);
    }
}

/// A map without a physical chunk gave `bytes` back.
pub(in super::super) fn repaid(bytes: u64) {
    if get(LENT) != 0 {
        set(LENT, get(LENT).saturating_sub(bytes));
    }
}

/// All that was lent, and that again after a hand-out that was refused in the end.
pub(in super::super) fn lent_so_far() -> u64 {
    get(LENT)
}

pub(in super::super) fn lent_again(lent: u64) {
    if get(LENT) != lent {
        set(LENT, lent);
    }
}

/// The processor's part and what is lent for it, in MB, for the log.
pub(in super::super) fn figures() -> [u64; 2] {
    [get(HELD) >> 20, lent() >> 20]
}

/// Nothing of another test on this thread.
#[cfg(test)]
pub(in super::super) fn clear() {
    (0..4).for_each(|i| set(i, 0));
    ALONE.set(false);
    ON.set(false);
    FREE.set(32 << 30);
    crate::commitmem::left_for_test(None);
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::{MIB, map_of_kinds, title_of_statics};
    use super::super::tests::{forget, set_detail};
    use super::*;

    /// A pool as in a log line: its use, the lowered budget, the detail and its share, the
    /// processor's part and the commit left, in MB, with no room on the card.
    fn pool(used: u64, lowered: u64, detail: u64, share: u64, held: u64, left: u64) -> std::sync::MutexGuard<'static, ()> {
        let serial = title_of_statics(used * MIB, lowered * MIB);
        forget();
        super::super::tests::WHOSE.set(Lent::All);
        LOADING.set(None);
        IN_HEAPS.set(false);
        set_detail(detail * MIB);
        SHARE.store(share * MIB, Relaxed);
        crate::cardmem::set_room(Some(0));
        crate::commitmem::left_for_test(Some(left * MIB));
        took(held * MIB);
        ON.set(true);
        serial
    }

    /// A second later, with a new look at the card.
    fn a_second_later() {
        NOW.set(NOW.get() + 1);
        crate::cardmem::set_room(Some(0));
    }

    /// The title's loader asks once for a map of these MB; what it holds counts as in use.
    fn try_load(id: u32, processor: u64, card: u64) -> bool {
        let kinds = |mb: u64| if mb == 0 { vec![] } else { vec![mb * MIB] };
        let mut map = map_of_kinds(&kinds(processor), &kinds(card));
        let size = (processor + card) * MIB;
        // SAFETY: a map of the title's shape, the test's own for the call.
        let done = unsafe {
            load(id, 1, map.as_mut_ptr(), || {
                let t = Locked::take();
                t.settle();
                let fits = t.used() + size <= t.budget() || t.lend(size);
                if fits {
                    t.set_used(t.used() + size);
                    took(processor * MIB);
                } else {
                    refused_here();
                    t.starve();
                }
                t.settle();
                u8::from(fits)
            })
        };
        done != 0
    }

    /// The release of such a map.
    fn give(processor: u64, card: u64) {
        let t = Locked::take();
        t.set_used(t.used() - (processor + card) * MIB);
        gave_back(processor * MIB);
        if card == 0 {
            repaid(processor * MIB);
        }
        t.settle();
    }

    /// MB of loads of `one` MB each, for the processor alone, let in before the first refused.
    fn served(one: u64) -> u64 {
        (0..10_000).take_while(|&n| try_load(n, one, 0)).count() as u64 * one
    }

    /// The middle figures of the waits over 2 s in players' logs, on 6 and on 8 GB cards: today not
    /// one more load comes in. The logs do not tell the processor's part: here a small and a
    /// large one of what they leave open.
    #[test]
    fn a_full_pool_of_the_logs_serves_what_the_card_does_not_read() {
        for (used, lowered, detail, share) in [(2603, 2500, 525, 924), (2986, 3000, 644, 1100)] {
            for held in [0, 400, 1160] {
                let _serial = pool(used, lowered, detail, share, held, 12 * 1024);
                // What is free under the bound comes first.
                let free = (bound(used * MIB).ceiling >> 20).saturating_sub(used);
                ON.set(false);
                assert_eq!(served(4), free / 4 * 4);
                drop(_serial);
                let _serial = pool(used, lowered, detail, share, held, 12 * 1024);
                let got = served(4);
                // (What came in under the bound is the processor's as well. The title's own budget ends it.)
                let lent = (held + free) * 85 / 100;
                let all = (lent + free).min(3977 - used);
                assert!(got.abs_diff(all) <= 8, "{lowered} {held}: {got} of {all}");
                assert!(!try_load(20_000, 0, 1) && !try_load(20_001, 1, 1), "nothing for the card");
            }
        }
    }

    /// The card's loads and the texture detail find the room they would have found without the
    /// loan, and no turnover of the processor's makes them more.
    #[test]
    fn the_cards_part_is_what_it_would_be_without_the_loan() {
        let _serial = pool(2500, 2500, 0, 924, 1000, 12 * 1024);
        assert!(try_load(1, 200, 0));
        let t = title();
        assert_eq!((t.used(), t.budget(), lent()), (2700 * MIB, 2700 * MIB, 200 * MIB));
        assert!(!try_load(2, 1, 9));
        // An object goes and another of its size comes, as without the loan.
        give(1, 9);
        assert_eq!(t.budget(), 2700 * MIB);
        assert!(try_load(3, 1, 9));
        // The processor's go and come: never room for the card.
        for n in 0..50 {
            give(20, 0);
            assert!(!try_load(100 + n, 0, 1), "round {n}");
            assert!(try_load(200 + n, 20, 0));
        }
        // All of it back: the budget is the lowered one again.
        give(200, 0);
        assert_eq!((lent(), t.used(), t.budget()), (0, 2500 * MIB, 2500 * MIB));
    }

    #[test]
    fn it_is_off_unless_asked_for() {
        assert_eq!([None, Some("0"), Some(""), Some("1"), Some(" on ")].map(asked), [false, false, false, true, true]);
    }

    #[test]
    fn a_loan_for_the_processors_part_does_not_have_the_title_throw_things_out() {
        // More detail than the textures keep on a full card: another loan tells the title.
        let _serial = pool(2500, 2500, 470, 924, 1000, 12 * 1024);
        assert!(try_load(1, 100, 0));
        assert!(!Locked::take().starved());
    }

    #[test]
    fn with_little_commit_left_less_is_lent_and_then_nothing() {
        let much = 32 << 30;
        assert_eq!(by_memory(COMMIT_LEFT, much, 0), 0);
        assert_eq!(by_memory(COMMIT_LEFT - 1, much, 0), 0);
        for (left, lent) in [(2048, 0), (3072, 0), (3472, 200), (4072, 500), (8192, 850)] {
            let _serial = pool(2500, 2500, 0, 924, 1000, left);
            let got = served(4);
            assert!(got <= lent && got + 4 > lent, "{left}: {got} of {lent}");
        }
        // The loan does not end itself, and it falls as others take the commit.
        assert_eq!(by_memory(4072 * MIB, much, 0), by_memory((4072 - 300) * MIB, much, 300 * MIB));
        let _serial = pool(2500, 2500, 0, 924, 1000, 8192);
        assert!(try_load(1, 400, 0));
        crate::commitmem::set_left_for_test(3000 * MIB);
        a_second_later();
        assert!(!try_load(2, 4, 0));
        assert_eq!(lent(), 164 * MIB);
        // What goes is not replaced before the pool fits again; nothing in it is taken.
        assert_eq!(title().budget(), 2900 * MIB);
        give(1, 99);
        assert_eq!(title().budget(), 2800 * MIB);
    }

    /// A PC of 16 GB whose page file leaves commit enough: by the physical memory alone.
    #[test]
    fn with_little_physical_memory_free_less_is_lent_and_then_nothing() {
        for (free, lent) in [(500, 0), (2048, 0), (2448, 200), (3048, 500), (8192, 850)] {
            let _serial = pool(2500, 2500, 0, 924, 1000, 24 * 1024);
            FREE.set(free * MIB);
            let got = served(4);
            assert!(got <= lent && got + 4 > lent, "{free}: {got} of {lent}");
        }
        let _serial = pool(2500, 2500, 0, 924, 1000, 24 * 1024);
        FREE.set(4096 * MIB);
        assert!(try_load(1, 400, 0));
        // Another program takes some: the loan falls by half of what is gone, not to nothing.
        FREE.set(2000 * MIB);
        assert_eq!(lent(), 400 * MIB, "asked once a second");
        a_second_later();
        assert!(!try_load(2, 4, 0));
        assert_eq!(lent(), 176 * MIB);
    }

    #[test]
    fn never_past_the_titles_own_budget_nor_with_loans_off() {
        let _serial = pool(3900, 3900, 0, 924, 2000, 32 * 1024);
        assert_eq!(served(4), 76);
        assert!(title().budget() <= 3977 * MIB);
        drop(_serial);
        for whose in [Lent::Nobody, Lent::Scripts] {
            let _serial = pool(2500, 2500, 0, 924, 1000, 12 * 1024);
            super::super::tests::WHOSE.set(whose);
            assert!(!try_load(1, 4, 0));
            super::super::tests::WHOSE.set(Lent::All);
        }
    }

    /// The answer without the title's lock is the one under it.
    #[test]
    fn a_retry_without_the_lock_is_let_in_as_soon_as_it_may_be() {
        let _serial = pool(2500, 2500, 0, 924, 1000, 2048);
        assert!(!try_load(1, 4, 0));
        LOADING.set(Some(Who::Other));
        load_begins(true, true);
        assert!(stays_refused(title(), 4 * MIB));
        crate::commitmem::set_left_for_test(8192 * MIB);
        a_second_later();
        load_begins(true, true);
        assert!(!stays_refused(title(), 4 * MIB));
        load_begins(true, false);
        assert!(stays_refused(title(), 4 * MIB));
        LOADING.set(None);
        load_ends();
        assert!(try_load(1, 4, 0), "with the load's own way too");
    }
}
