//! How long animations take from their request to their place, for the log.
//!
//! What a character does waits for its animations. The title makes such a request again at every
//! update until its loader takes it, and drops it where the loader is full: no load of ours is
//! refused then, and no other line tells that wait. So the requests are looked at as they are about
//! to be handed over, and those followed are looked up in the title's own map of loads until they
//! are in.
//!
//! What a request waits for before that is not in it: the title asks for what an animation depends
//! on first, each a request of its own here.
//!
//! At most [`FOLLOWED`] are followed at once, and looked up every [`LOOK`]: three small reads each, and
//! one more for every further [`PART`] loads in its list, [`PARTS`] at the most. On every other
//! hand-over one walk over the requests.

use super::*;

/// The most requests followed at once.
const FOLLOWED: usize = 64;
/// How often those are looked up: what the times are good to.
const LOOK: Duration = Duration::from_millis(100);
/// The title's map of its loads, in its request manager: which of each list's two sides counts, and
/// the lists of the numbers with the same rest by [`LISTS_OF_LOADS`], 160 bytes apart: how many at +4 of
/// a side, their address at +8.
const SIDE: usize = 20;
const LOADS_AT: usize = 32;
const LISTS_OF_LOADS: u32 = 503;
const LIST_OF_LOADS: usize = 160;
/// A load there: its number, and what became of it in four bits from the fifth on at +26.
const LOAD: usize = 28;
const LOAD_STATE: usize = 26;
/// How many of a list are read at once, and how many such parts of one at the most: 1,024 loads, where
/// the title's lists hold some tens (it has 503 of them).
const PART: usize = 64;
const PARTS: usize = 16;
/// A request that could not be looked up, and was not made again either, is given up after this long.
const LOST: Duration = Duration::from_secs(120);
/// What became of it: ready to be handed over, with the loader (the next), in its place (and up).
const READY: u16 = 3;
const PLACED: u16 = 5;

/// A request that is followed.
struct Clip {
    id: u32,
    since: Instant,
    /// How long it stood with the loader full.
    full: Duration,
    /// How long it took until the loader had it.
    handed: Option<Duration>,
    /// How long the pool refused it.
    refused: Duration,
    /// When it was last found, by either of the title's lists.
    found: Instant,
    /// The look before did not find it.
    missed: bool,
}

/// What a look for a load finds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Found {
    /// What became of it.
    State(u16),
    /// The whole list was read, and it is not in it.
    Gone,
    /// The list could not be read, or not all of it.
    Unknown,
}

/// The parts of a wait, in the order of the line: all of it, until the loader took it, of that with
/// the loader full, refused by the pool.
type Parts = [Duration; 4];

/// What came in since the last line.
#[derive(Default)]
struct Minute {
    placed: u64,
    /// Of these over 1, 5 and 30 seconds.
    over: [u64; 3],
    /// Not wanted any more before they were in.
    gone: u64,
    /// Given up ([`LOST`]).
    lost: u64,
    /// Stood with the loader full.
    met_full: u64,
    longest: Parts,
}

struct Clips {
    followed: Vec<Clip>,
    looked: Option<Instant>,
    said: Option<Instant>,
    /// A list longer than [`PART`] was said.
    long_said: bool,
    minute: Minute,
}

static CLIPS: Mutex<Clips> = Mutex::new(Clips {
    followed: Vec::new(),
    looked: None,
    said: None,
    long_said: false,
    minute: Minute { placed: 0, over: [0; 3], gone: 0, lost: 0, met_full: 0, longest: [Duration::ZERO; 4] },
});

fn clips() -> std::sync::MutexGuard<'static, Clips> {
    CLIPS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The title is about to hand its requests over at `now`, its loader `full` or not.
///
/// # Safety
/// As [`before_issue`].
pub(super) unsafe fn before_issue(manager: *const u8, full: bool, now: Instant) {
    let mut c = clips();
    // SAFETY: by the contract.
    unsafe { c.follow(manager, now) };
    let held_long = held::any_long();
    if c.followed.is_empty() && c.minute.placed + c.minute.gone + c.minute.lost == 0 && !held_long {
        return;
    }
    if c.looked.is_none_or(|at| now.duration_since(at) >= LOOK) {
        let mut longest = 0;
        c.look(full, now, |id| state_of(manager as usize, id, &mut longest));
        if longest > PART && !std::mem::replace(&mut c.long_said, true) {
            tracing::info!(
                loads = longest,
                read_at_most = PART * PARTS,
                "animations: one of the game's lists of loads is longer than {PART} (said once); those looked for are \
                 followed all the same"
            );
        }
    }
    if c.said.is_some_and(|at| now.duration_since(at) < SAY) {
        return;
    }
    // (The first minute is one too.)
    let first = c.said.replace(now).is_none();
    let oldest = c.followed.iter().map(|f| now.duration_since(f.since)).max().unwrap_or_default();
    if first || !each() && c.minute.longest[0].max(oldest) < LATE && c.minute.met_full == 0 && !held_long {
        if !first {
            c.minute = Minute::default();
            held::recent();
        }
        return;
    }
    let (m, waiting) = (std::mem::take(&mut c.minute), c.followed.len());
    drop(c);
    let h = held::recent();
    let held_longest_kind = if h.longest_s == 0.0 { String::new() } else { index_name(h.store) };
    let [all, handed, full, refused] = m.longest.map(|d| (d.as_secs_f64() * 10.0).round() / 10.0);
    tracing::info!(
        placed = m.placed,
        over_1_s = m.over[0],
        over_5_s = m.over[1],
        over_30_s = m.over[2],
        not_wanted = m.gone,
        lost_sight_of = m.lost,
        met_full_loader = m.met_full,
        held_back = h.held,
        held_back_over_1_s = h.long,
        held_back_longest_s = h.longest_s,
        held_longest_kind,
        held_back_animation_s = h.animation_s,
        waiting,
        oldest_s = (oldest.as_secs_f64() * 10.0).round() / 10.0,
        "animations: the slowest of the last minute was in {all} s after the game asked: {handed} s until its loader took \
         it ({full} s of that with the loader full), {refused} s refused by the full pool, the rest read from the drive and \
         put in place (at most {FOLLOWED} followed at once; held_back: loads of all kinds asked for with the loader full, \
         until their first try)"
    );
}

/// `LARP_TEST_ANIMATION_LINES=1`: a line for each animation that comes in, and the minute's line whatever
/// it holds. For tests: there are many.
fn each() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_TEST_ANIMATION_LINES").is_ok_and(|v| v.trim() == "1"))
}

/// The load `id` got its memory after the pool refused it for `long`.
pub(super) fn had_memory(id: u32, long: Duration) {
    let mut c = clips();
    if let Some(f) = c.followed.iter_mut().find(|f| f.id == id & NUMBER) {
        f.refused += long;
    }
}

impl Clip {
    fn new(id: u32, now: Instant) -> Clip {
        let none = Duration::ZERO;
        Clip { id, since: now, full: none, handed: None, refused: none, found: now, missed: false }
    }
}

/// The bits of a load's number.
pub(super) const NUMBER: u32 = 0x0FFF_FFFF;

impl Clips {
    /// Follows the requests for animations that are not followed yet.
    ///
    /// # Safety
    /// As [`before_issue`].
    unsafe fn follow(&mut self, manager: *const u8, now: Instant) {
        // SAFETY: the lists the title is about to read, on this thread, as in [`keep_needed`].
        unsafe {
            let lists = manager.add(LISTS).cast::<u32>().read_unaligned() as usize;
            let first = manager.add(LIST_AT).cast::<*const u8>().read_unaligned();
            for i in 0..lists {
                let list = first.add(i * LIST_SIZE);
                let n = list.add(LIST_COUNT).cast::<u32>().read_unaligned() as usize;
                if n == 0 {
                    continue;
                }
                let requests = list.add(LIST_REQUESTS).cast::<*const u8>().read_unaligned();
                for r in (0..n).map(|r| requests.add(r * REQUEST)) {
                    if !ANIMATIONS.contains(&r.add(REQUEST_SOURCE).cast::<u16>().read_unaligned()) {
                        continue;
                    }
                    let id = r.cast::<u32>().read_unaligned() & NUMBER;
                    if let Some(f) = self.followed.iter_mut().find(|f| f.id == id) {
                        // Asked for again: wanted, whatever the look before found.
                        (f.found, f.missed) = (now, false);
                    } else if self.followed.len() < FOLLOWED {
                        self.followed.push(Clip::new(id, now));
                    }
                }
            }
        }
    }

    /// Looks up what became of those followed (`state`). One is not wanted any more where two looks in a
    /// row read its whole list without it, and it was not asked for between them: the title can move
    /// the loads of a list while it is read. One that cannot be looked up is followed on.
    fn look(&mut self, full: bool, now: Instant, mut state: impl FnMut(u32) -> Found) {
        let since = self.looked.replace(now);
        let m = &mut self.minute;
        self.followed.retain_mut(|f| {
            let all = now.duration_since(f.since);
            let state = match state(f.id) {
                Found::State(s) if s >= READY => s,
                Found::Unknown => {
                    let lost = now.duration_since(f.found) >= LOST;
                    m.lost += u64::from(lost);
                    return !lost;
                }
                Found::Gone if !f.missed => {
                    f.missed = true;
                    return true;
                }
                Found::State(_) | Found::Gone => {
                    m.gone += 1;
                    return false;
                }
            };
            (f.found, f.missed) = (now, false);
            if state == READY {
                if full {
                    m.met_full += u64::from(f.full.is_zero());
                    // (Not a time before it was asked for, nor nothing at the look that finds it.)
                    let step = since.map_or(LOOK, |at| now.duration_since(at)).min(all);
                    f.full += step.max(Duration::from_millis(1));
                }
                return true;
            }
            f.handed.get_or_insert(all);
            if state < PLACED {
                return true;
            }
            m.placed += 1;
            for (n, over) in m.over.iter_mut().zip([1, 5, 30]) {
                *n += u64::from(all.as_secs() >= over);
            }
            let parts = [all, f.handed.unwrap_or(all), f.full, f.refused];
            if all > m.longest[0] {
                m.longest = parts;
            }
            if each() {
                let [all_ms, handed_ms, full_ms, refused_ms] = parts.map(|d| d.as_millis() as u64);
                tracing::info!(id = f.id, all_ms, handed_ms, full_ms, refused_ms, "animations: one is in");
            }
            false
        });
    }
}

/// What became of the load `id` by the title's map, and in `longest` the length of its list where that
/// is more. The map can change meanwhile on another thread: what is read is checked against the number.
/// Read from the end, where the title adds new ones.
fn state_of(manager: usize, id: u32, longest: &mut usize) -> Found {
    let list = || {
        let side = u32::from_le_bytes(peek(manager + SIDE)?) as usize & 1;
        let list = manager + LOADS_AT + LIST_OF_LOADS * (id % LISTS_OF_LOADS) as usize + 16 * side;
        let of = peek::<16>(list)?;
        let n = u32::from_le_bytes(of[4..8].try_into().ok()?) as usize;
        Some((u64::from_le_bytes(of[8..].try_into().ok()?) as usize, n))
    };
    let Some((at, n)) = list() else { return Found::Unknown };
    *longest = n.max(*longest);
    let mut loads = [0u8; LOAD * PART];
    let mut end = n;
    for _ in 0..PARTS {
        if end == 0 {
            break;
        }
        let first = end.saturating_sub(PART);
        let loads = &mut loads[..LOAD * (end - first)];
        if !peek_into(at + LOAD * first, loads) {
            return Found::Unknown;
        }
        let load = loads.chunks_exact(LOAD).find(|l| u32::from_le_bytes([l[0], l[1], l[2], l[3]]) & NUMBER == id);
        if let Some(l) = load {
            return Found::State(u16::from_le_bytes([l[LOAD_STATE], l[LOAD_STATE + 1]]) >> 5 & 0xF);
        }
        end = first;
    }
    if end == 0 { Found::Gone } else { Found::Unknown }
}

/// Nothing followed by another test.
#[cfg(test)]
pub(super) fn clear() {
    let mut c = clips();
    c.followed.clear();
    (c.looked, c.said, c.long_said, c.minute) = (None, None, false, Minute::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new() -> Clips {
        Clips { followed: Vec::new(), looked: None, said: None, long_said: false, minute: Minute::default() }
    }

    #[test]
    fn a_wait_is_told_in_its_parts() {
        let start = Instant::now();
        let at = |tenths: u32| start + LOOK * tenths;
        let mut c = new();
        c.followed.push(Clip::new(7, start));
        // Two seconds at a full loader, one more at one with room, then with the loader, then in.
        for t in 1..=20 {
            c.look(true, at(t), |_| Found::State(READY));
        }
        for t in 21..=30 {
            c.look(false, at(t), |_| Found::State(READY));
        }
        c.look(false, at(31), |_| Found::State(READY + 1));
        c.followed[0].refused += LOOK * 5;
        c.look(true, at(60), |_| Found::State(READY + 1));
        assert_eq!((c.followed.len(), c.minute.placed), (1, 0));
        c.look(false, at(61), |_| Found::State(PLACED));
        let m = &c.minute;
        assert_eq!((c.followed.len(), m.placed, m.over, m.gone, m.met_full), (0, 1, [1, 1, 0], 0, 1));
        assert_eq!(m.longest, [LOOK * 61, LOOK * 31, LOOK * 20, LOOK * 5]);
    }

    #[test]
    fn what_is_not_wanted_any_more_is_no_wait() {
        let start = Instant::now();
        let mut c = new();
        c.followed.extend([1, 2].map(|id| Clip::new(id, start)));
        let found = |id| if id == 1 { Found::State(1) } else { Found::Gone };
        c.look(true, start + LOOK * 89, found);
        assert_eq!((c.followed.len(), c.minute.gone), (1, 1), "missed once, the title may be moving it");
        c.look(true, start + LOOK * 90, found);
        assert_eq!((c.followed.len(), c.minute.gone, c.minute.placed), (0, 2, 0));
        assert_eq!((c.minute.longest[0], c.minute.met_full), (Duration::ZERO, 0));
    }

    /// A manager of the title's shape whose list of the numbers that end like `rest` is `loads`, each a
    /// number and four bits, on side 1; its lists of requests are empty.
    fn map(rest: u32, loads: &[(u32, u16)]) -> (Vec<u8>, Vec<u8>) {
        let mut bytes = Vec::new();
        for (id, state) in loads {
            let mut l = [0xFFu8; LOAD];
            l[..4].copy_from_slice(&id.to_le_bytes());
            l[LOAD_STATE..].copy_from_slice(&(0xFE1F | state << 5).to_le_bytes());
            bytes.extend_from_slice(&l);
        }
        let mut m = vec![0u8; LIST_AT + 8];
        m[SIDE] = 1;
        let list = LOADS_AT + LIST_OF_LOADS * rest as usize + 16;
        m[list + 4..list + 8].copy_from_slice(&(loads.len() as u32).to_le_bytes());
        m[list + 8..list + 16].copy_from_slice(&(bytes.as_ptr() as u64).to_le_bytes());
        (m, bytes)
    }

    /// A list longer than one read: the one added last is found, and so are the first and the ones where
    /// two reads meet. One longer than is read at all says so, and is not taken for one without it.
    #[test]
    fn a_long_list_loses_none_of_its_loads() {
        let id = |n: usize| 5 + n as u32 * LISTS_OF_LOADS;
        for n in [PART, PART + 1, 3 * PART, PART * PARTS, PART * PARTS + 1] {
            let mut loads: Vec<_> = (0..n).map(|i| (id(i), PLACED)).collect();
            loads[n - 1].1 = READY;
            let (m, _bytes) = map(5, &loads);
            let (at, mut longest) = (m.as_ptr() as usize, 0);
            assert_eq!(state_of(at, id(n - 1), &mut longest), Found::State(READY), "the last of {n}");
            for i in [n - PART, n - PART + 1, n / 2] {
                assert_ne!(state_of(at, id(i), &mut longest), Found::Gone, "{i} of {n}");
            }
            let all = n <= PART * PARTS;
            assert_eq!(state_of(at, id(0), &mut longest), if all { Found::State(PLACED) } else { Found::Unknown });
            assert_eq!(state_of(at, id(n), &mut longest), if all { Found::Gone } else { Found::Unknown });
            assert_eq!(longest, n);
        }
    }

    /// A wait goes on from where it began in a list of 65 with the wanted one last, and where the list
    /// cannot be read or is longer than is read.
    #[test]
    fn a_wait_never_starts_again_for_its_list() {
        let start = Instant::now();
        let id = 5 + PART as u32 * LISTS_OF_LOADS;
        let mut loads: Vec<_> = (0..PART as u32).map(|i| (5 + i * LISTS_OF_LOADS, PLACED)).collect();
        loads.push((id, READY));
        let (m, _bytes) = map(5, &loads);
        let mut c = new();
        c.followed.push(Clip::new(id, start));
        for t in 1..=300 {
            c.look(true, start + LOOK * t, |id| state_of(m.as_ptr() as usize, id, &mut 0));
        }
        for t in 301..=310 {
            c.look(true, start + LOOK * t, |_| Found::Unknown);
        }
        assert_eq!((c.followed.len(), c.minute.gone, c.minute.lost), (1, 0, 0));
        c.look(true, start + LOOK * 311, |_| Found::State(PLACED));
        assert_eq!((c.minute.longest[0], c.minute.over), (LOOK * 311, [1, 1, 1]));
    }

    #[test]
    fn one_missed_once_or_asked_for_again_is_followed_on() {
        let start = Instant::now();
        let mut c = new();
        c.followed.push(Clip::new(1, start));
        c.look(false, start + LOOK, |_| Found::Gone);
        c.look(false, start + LOOK * 2, |_| Found::State(READY));
        c.look(false, start + LOOK * 3, |_| Found::Gone);
        assert_eq!((c.followed.len(), c.followed[0].since), (1, start));
        // Never found again: given up in the end, and told as that.
        c.followed[0].missed = false;
        c.look(false, start + LOST, |_| Found::Unknown);
        assert_eq!(c.followed.len(), 1);
        c.look(false, start + LOST + LOOK * 2, |_| Found::Unknown);
        assert_eq!((c.followed.len(), c.minute.lost, c.minute.gone), (0, 1, 0));
    }

    /// The title's map: the list by the number's rest, the side that counts, the number, four bits.
    #[test]
    fn a_loads_state_is_found_in_the_titles_map() {
        let (mut m, _bytes) = map(5, &[(5 | 0x3000_0000, 2), (5 + LISTS_OF_LOADS, 4)]);
        let at = m.as_ptr() as usize;
        let of = [5, 5 + LISTS_OF_LOADS, 5 + 2 * LISTS_OF_LOADS, 6].map(|id| state_of(at, id, &mut 0));
        assert_eq!(of, [Found::State(2), Found::State(4), Found::Gone, Found::Gone]);
        m[SIDE] = 0;
        assert_eq!(state_of(m.as_ptr() as usize, 5, &mut 0), Found::Gone);
        m[SIDE] = 1;
        let list = LOADS_AT + LIST_OF_LOADS * 5 + 16;
        m[list + 8..list + 16].copy_from_slice(&8u64.to_le_bytes());
        assert_eq!(state_of(m.as_ptr() as usize, 5, &mut 0), Found::Unknown, "what is not mapped is not read");
    }
}
