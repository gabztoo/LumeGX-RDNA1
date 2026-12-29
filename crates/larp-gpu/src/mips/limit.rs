//! At most so much of a frame for the streamed textures' copies (`LARP_TEX_SEND_MS`; unset: no limit,
//! as before). A cut brings a hundred textures and more in one frame, and the thread that submits
//! records the copies, moves the textures and makes the slots again for all of them: 10 to 60 ms.
//!
//! What is past the limit waits for the next frames as what lacks its texture does ([`super::held`]:
//! the same rule keeps the order, so no copy runs before its source's and no older texture is shown
//! after a newer one). The title is not told: its reads have landed, its count of the pool and its
//! records go on, and a handle whose new texture waits shows the texture before it, as it does until
//! any drain (`crate::texevents::handle_shows`).
//!
//! **What never waits:** the texture of a handle that shows none yet; one shown at once, as every
//! loaded texture is (interface, people's and models' base textures) and what a title object reads;
//! a move of the heaps' compaction; and all these are copied from.
//!
//! **What goes first:** what has waited [`OLD`], then the fewest bytes: levels dropped (card
//! copies only), then small levels, which are those of the coarsest textures. Which texture is in
//! view is not known here. Once one has waited [`OPENS`] the limit is twice as high, at [`ENDS`] it
//! is none: by frames or by the clock, whichever comes first, so that a slow PC shows no coarse
//! texture for longer than a second.
//!
//! **Memory.** What waits holds its upload memory, and the card has both its texture and the one shown
//! meanwhile. Of either at most [`WAITS_MOST`], of the card's no more than half of what is left under
//! the layer's target ([`card_most`]): what is past that goes in the frame, largest first, and the
//! rest still waits. Nothing waits with the card past that target (a sixteenth under its budget),
//! with Windows' commit low, or while a texture is refused.
//!
//! **Once a frame.** The choice among all that waits is made at the first submission of a frame that
//! finds more than fits. Those after it look at what was queued since alone, and send only what may
//! not wait ([`more`]).
//!
//! **The limit is time**, by what a copy took lately (the thread's time from the taking of the
//! copies to the last slot), and a number of bytes for the card's part ([`BYTES_A_US`]).

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::time::Instant;

use super::held::{Fate, Names, fates};
use super::*;

/// How long a texture has waited: frames, and milliseconds.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Age {
    frames: u64,
    ms: u64,
}

impl Age {
    fn is(self, of: Age) -> bool {
        self.frames >= of.frames || self.ms >= of.ms
    }
}

const OLD: Age = Age { frames: 8, ms: 250 };
const OPENS: Age = Age { frames: 15, ms: 500 };
const ENDS: Age = Age { frames: 30, ms: 1_000 };
/// The bytes of upload memory in use by what waits, and of the card's, each.
const WAITS_MOST: u64 = 128 << 20;
/// What a slow slot brings over to the card, 8 GB a second.
const BYTES_A_US: f64 = 8192.0;

/// The limit in microseconds; 0: none.
pub(super) fn limit_us() -> u32 {
    static US: OnceLock<u32> = OnceLock::new();
    *US.get_or_init(|| {
        let ms = std::env::var("LARP_TEX_SEND_MS").ok().and_then(|v| ms_of(&v)).unwrap_or(0);
        if ms != 0 {
            tracing::info!("streamed textures: at most {ms} ms a frame for their copies, the rest in the next frames (LARP_TEX_SEND_MS)");
        }
        ms * 1000
    })
}

fn ms_of(v: &str) -> Option<u32> {
    v.trim().parse::<u32>().ok().filter(|&ms| ms != 0).map(|ms| ms.min(100))
}

/// An op as the choice sees it.
#[derive(Clone, Copy)]
pub(super) struct Ask {
    pub(super) names: Names,
    /// Subresources copied, and the bytes brought from the PC's memory.
    pub(super) copies: u32,
    pub(super) bytes: u64,
    /// What the texture written or shown takes of the card already.
    pub(super) card: u64,
    /// Of a [`Names::Shows`]: another texture stands at the handle meanwhile.
    pub(super) may_wait: bool,
}

#[derive(Clone, Copy, Default)]
struct Cost {
    us: f64,
    bytes: u64,
    card: u64,
}

impl Cost {
    fn add(&mut self, o: Cost) {
        self.us += o.us;
        self.bytes += o.bytes;
        self.card += o.card;
    }
}

/// What the frame's submissions before this one sent.
#[derive(Clone, Copy, Default)]
struct Spent {
    cost: Cost,
    /// Whether any copy was among it.
    any: bool,
}

/// Why what waited, or a send past the limit, went all at once.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(usize)]
pub(super) enum Why {
    Commit,
    Card,
    Refused,
    /// The upload buffers held whole for it.
    Buffers,
    TooLong,
    Order,
}
const WHYS: usize = 6;
const WHY: [&str; WHYS] =
    ["Windows' commit low", "the card near its budget", "a texture refused", "too much upload memory held", "waited too long", "the order asked for it"];

/// The most of the card's memory the textures that wait may take, `left` being what is left under the
/// layer's target; `None`: there are no figures.
fn card_most(left: Option<u64>) -> u64 {
    left.map_or(WAITS_MOST, |left| (left / 2).min(WAITS_MOST))
}

/// What a choice gives.
#[derive(Default)]
struct Pick {
    waits: HashSet<usize>,
    /// Bytes of those: of upload memory, of the card.
    bytes: u64,
    card: u64,
    /// Textures sent past the limit, as too much memory would wait.
    past_cap: u64,
    /// All go, though the limit is passed.
    all: Option<Why>,
}

/// The textures whose ops wait for a later frame. `copy_us`: what one copy takes; `waited`: the frames
/// a texture has waited.
fn pick(ops: &[Ask], limit_us: u32, before: Spent, copy_us: f64, card_most: u64, waited: impl Fn(usize) -> Age) -> Pick {
    let mut order: Vec<usize> = Vec::new();
    let mut costs: HashMap<usize, Cost> = HashMap::new();
    let mut sources: HashMap<usize, Vec<usize>> = HashMap::new();
    for op in ops {
        let texture = match op.names {
            Names::Write(t) | Names::Shows { texture: t, .. } => t,
            Names::Copy { from, into } => {
                sources.entry(into).or_default().push(from);
                into
            }
        };
        let cost = costs.entry(texture).or_insert_with(|| {
            order.push(texture);
            Cost::default()
        });
        cost.add(Cost { us: f64::from(op.copies) * copy_us, bytes: op.bytes, card: 0 });
        cost.card = cost.card.max(op.card);
    }
    // `t` and what it is copied from, as far as those have ops here and do not go yet.
    let with_sources = |t: usize, goes: &HashSet<usize>| {
        let (mut all, mut next) = (Vec::new(), vec![t]);
        while let Some(t) = next.pop() {
            if costs.contains_key(&t) && !goes.contains(&t) && !all.contains(&t) {
                all.push(t);
                next.extend(sources.get(&t).into_iter().flatten());
            }
        }
        all
    };
    let mut goes: HashSet<usize> = HashSet::new();
    let mut spent = before.cost;
    for op in ops {
        if let Names::Shows { texture, .. } = op.names
            && !op.may_wait
        {
            for t in with_sources(texture, &goes) {
                spent.add(costs[&t]);
                goes.insert(t);
            }
        }
    }
    let any = |of: Age| order.iter().any(|&t| waited(t).is(of));
    if any(ENDS) {
        return Pick { all: Some(Why::TooLong), ..Pick::default() };
    }
    let limit = f64::from(limit_us) * if any(OPENS) { 2.0 } else { 1.0 };
    let mut rest: Vec<usize> = order.iter().copied().filter(|t| !goes.contains(t)).collect();
    // (In the order they came where that is the same.)
    rest.sort_by_key(|&t| {
        let old = waited(t);
        (std::cmp::Reverse(if old.is(OLD) { old.ms.max(1) } else { 0 }), costs[&t].bytes)
    });
    for &t in &rest {
        let all = with_sources(t, &goes);
        let mut after = spent;
        for t in &all {
            after.add(costs[t]);
        }
        // (One always goes in a frame, whatever it takes.)
        if (after.us <= limit && after.bytes as f64 <= limit * BYTES_A_US) || (!before.any && goes.is_empty()) {
            spent = after;
            goes.extend(all);
        }
    }
    // What would wait past the memory it may hold goes too, the largest first: few copies free the most.
    let mut picked = Pick::default();
    let held = |goes: &HashSet<usize>| {
        order.iter().filter(|t| !goes.contains(t)).fold((0, 0), |(bytes, card), t| (bytes + costs[t].bytes, card + costs[t].card))
    };
    (picked.bytes, picked.card) = held(&goes);
    rest.sort_by_key(|t| std::cmp::Reverse(costs[t].card.max(costs[t].bytes)));
    for t in rest {
        if picked.bytes <= WAITS_MOST && picked.card <= card_most {
            break;
        }
        for t in with_sources(t, &goes) {
            picked.bytes -= costs[&t].bytes;
            picked.card -= costs[&t].card;
            picked.past_cap += 1;
            goes.insert(t);
        }
    }
    picked.waits = order.iter().copied().filter(|t| !goes.contains(t)).collect();
    // What must go would wait for the order's sake (a texture written or shown again behind a copy
    // out of it that waits): then all go.
    let named: Vec<Names> = ops.iter().map(|o| o.names).collect();
    let held_up = !picked.waits.is_empty()
        && ops
            .iter()
            .zip(fates(&named, |t| picked.waits.contains(&t)))
            .any(|(op, fate)| fate == Fate::Waits && matches!(op.names, Names::Shows { .. }) && !op.may_wait);
    if held_up { Pick { all: Some(Why::Order), ..Pick::default() } } else { picked }
}

/// The frame's part of the limit used so far, what a copy takes, who waits since when, and what is told.
#[derive(Default)]
struct State {
    frame: u64,
    spent: Spent,
    /// The choice of this frame is made: some wait. (`named`, `handles`: what the ops that wait name.)
    chosen: bool,
    named: HashSet<usize>,
    handles: HashSet<u64>,
    /// Bytes that wait: of upload memory, of the card.
    bytes: u64,
    card: u64,
    /// Copies of the take under way.
    copies: u32,
    copy_us: Option<f64>,
    since: HashMap<usize, (u64, Instant)>,
    told: Option<Instant>,
    minute: Told,
}

/// For the line.
#[derive(Default)]
struct Told {
    waited: u64,
    longest: Age,
    bytes: u64,
    card: u64,
    past_cap: u64,
    all: [u64; WHYS],
    longest_send_us: u64,
}

impl State {
    fn age(&self, t: usize, frame: u64, now: Instant) -> Age {
        self.since.get(&t).map_or(Age::default(), |&(f, at)| Age {
            frames: frame.saturating_sub(f),
            ms: now.saturating_duration_since(at).as_millis() as u64,
        })
    }

    /// `more` wait too.
    fn note(&mut self, more: &Pick, frame: u64, now: Instant) {
        for &t in &more.waits {
            if let std::collections::hash_map::Entry::Vacant(e) = self.since.entry(t) {
                e.insert((frame, now));
                self.minute.waited += 1;
            }
        }
        self.bytes += more.bytes;
        self.card += more.card;
        let m = &mut self.minute;
        (m.bytes, m.card) = (m.bytes.max(self.bytes), m.card.max(self.card));
        m.past_cap += more.past_cap;
    }

    fn sends(&mut self, asks: &[Ask], waits: &HashSet<usize>) {
        self.copies = 0;
        for a in asks {
            let (Names::Write(t) | Names::Shows { texture: t, .. } | Names::Copy { into: t, .. }) = a.names;
            if !waits.contains(&t) {
                self.copies += a.copies;
                self.spent.cost.bytes += a.bytes;
            }
        }
        self.spent.any |= self.copies > 0;
    }

    fn nothing_waits(&mut self) {
        self.chosen = false;
        self.named.clear();
        self.handles.clear();
        self.since.clear();
        (self.bytes, self.card) = (0, 0);
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    f(STATE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default())
}

/// What a copy takes before any was timed.
const FIRST_GUESS: f64 = 30.0;

fn asks(ops: &[Op]) -> Vec<Ask> {
    ops.iter()
        .map(|op| {
            let (copies, bytes, into, may_wait) = match op {
                Op::Upload { copies, into, .. } => (copies.len() as u32, copies.iter().map(|(_, f)| crate::host::bytes_of(f)).sum(), into, true),
                Op::Copy { subresources, into, .. } => (subresources.len() as u32, 0, into, true),
                Op::Shows { handle, hosted } => (0, 0, hosted, crate::texevents::waits_behind(*handle, hosted)),
            };
            Ask { names: super::held::names(op), copies, bytes, card: into.bytes().unwrap_or(0), may_wait }
        })
        .collect()
}

/// Why nothing may wait now, or how much of the card's memory may be held for what does.
fn room() -> Result<u64, Why> {
    if crate::commitmem::tight() {
        return Err(Why::Commit);
    }
    let left = crate::cardmem::figures().map(|f| f.target().saturating_sub(f.used));
    if left == Some(0) { Err(Why::Card) } else { Ok(card_most(left)) }
}

/// The textures among `ops`, which are all there are, that wait for a later frame.
pub(super) fn waits(ops: &[Op]) -> HashSet<usize> {
    let limit = limit_us();
    if limit == 0 || ops.is_empty() {
        return HashSet::new();
    }
    let (asks, room) = (asks(ops), room());
    let (frame, now) = (crate::frame::current(), Instant::now());
    with_state(|s| {
        if s.frame != frame {
            (s.frame, s.spent) = (frame, Spent::default());
        }
        let copy_us = s.copy_us.unwrap_or(FIRST_GUESS);
        // (With no room the choice is made all the same, to tell whether it would have held any.)
        let mut picked = pick(&asks, limit, s.spent, copy_us, room.unwrap_or(WAITS_MOST), |t| s.age(t, frame, now));
        if let Err(why) = room
            && (!picked.waits.is_empty() || !s.since.is_empty())
        {
            picked = Pick { all: Some(why), ..Pick::default() };
        }
        for t in s.since.keys() {
            let age = s.age(*t, frame, now);
            let longest = &mut s.minute.longest;
            *longest = Age { frames: longest.frames.max(age.frames), ms: longest.ms.max(age.ms) };
        }
        if let Some(why) = picked.all {
            s.minute.all[why as usize] += 1;
        }
        s.chosen = !picked.waits.is_empty();
        (s.bytes, s.card) = (0, 0);
        s.named.clear();
        s.handles.clear();
        s.since.retain(|t, _| picked.waits.contains(t));
        s.note(&picked, frame, now);
        s.sends(&asks, &picked.waits);
        picked.waits
    })
}

/// These ops wait from now on, by the choice made last.
pub(super) fn held<'a>(ops: impl Iterator<Item = &'a Op>) {
    with_state(|s| {
        for op in ops {
            match super::held::names(op) {
                Names::Write(t) => {
                    s.named.insert(t);
                }
                Names::Copy { from, into } => s.named.extend([from, into]),
                Names::Shows { handle, texture } => {
                    s.named.insert(texture);
                    s.handles.insert(handle);
                }
            }
        }
    });
}

/// Whether the frame's choice stands: what waits is not looked at again in this frame.
pub(super) fn stands() -> bool {
    if limit_us() == 0 {
        return false;
    }
    let (frame, now) = (crate::frame::current(), Instant::now());
    // (With no frame begun for a second the clock ends the waiting.)
    let stands = with_state(|s| s.chosen && s.frame == frame && !s.since.keys().any(|&t| s.age(t, frame, now).ms >= ENDS.ms));
    stands && room().is_ok()
}

/// Whether `asks`, queued since the frame's choice, can be judged without what waits (`named`, `handles`):
/// not if what goes of them needs or passes any of it.
fn apart(asks: &[Ask], waits: &HashSet<usize>, named: &HashSet<usize>, handles: &HashSet<u64>) -> bool {
    asks.iter().all(|a| match a.names {
        Names::Write(t) => waits.contains(&t) || !named.contains(&t),
        Names::Copy { from, into } => waits.contains(&into) || !(named.contains(&from) || named.contains(&into)),
        Names::Shows { handle, texture } => waits.contains(&texture) || !(named.contains(&texture) || handles.contains(&handle)),
    })
}

/// The textures among `ops`, those queued since the frame's choice, that wait with the others: all
/// that may. `None`: the choice has to be made again, among all.
pub(super) fn more(ops: &[Op]) -> Option<HashSet<usize>> {
    let asks = asks(ops);
    let most = room().ok()?;
    let (frame, now) = (crate::frame::current(), Instant::now());
    with_state(|s| {
        let full = Spent { cost: Cost { us: f64::MAX, ..Cost::default() }, any: true };
        let picked = pick(&asks, limit_us(), full, s.copy_us.unwrap_or(FIRST_GUESS), u64::MAX, |_| Age::default());
        if picked.all.is_some()
            || picked.past_cap > 0
            || s.bytes + picked.bytes > WAITS_MOST
            || s.card + picked.card > most
            || !apart(&asks, &picked.waits, &s.named, &s.handles)
        {
            return None;
        }
        s.note(&picked, frame, now);
        s.sends(&asks, &picked.waits);
        Some(picked.waits)
    })
}

/// What was to wait goes all the same.
pub(super) fn none_waits(why: Why) {
    with_state(|s| {
        s.nothing_waits();
        s.minute.all[why as usize] += 1;
    });
}

/// What the ops taken last took the submitting thread, from the taking to the last slot.
pub(crate) fn took(us: u64) {
    if limit_us() == 0 {
        return;
    }
    let told = with_state(|s| {
        s.spent.cost.us += us as f64;
        s.minute.longest_send_us = s.minute.longest_send_us.max(us);
        if s.copies >= 4 {
            let now = (us as f64 / f64::from(s.copies)).clamp(2.0, 500.0);
            // (A tenth of each send: a frame that was held up says little of the next.)
            s.copy_us = Some(s.copy_us.map_or(now, |was| was * 0.9 + now * 0.1));
        }
        s.copies = 0;
        if s.told.get_or_insert_with(Instant::now).elapsed().as_secs() < 30 {
            return None;
        }
        s.told = Some(Instant::now());
        let m = std::mem::take(&mut s.minute);
        (m.waited > 0 || m.all.iter().any(|&n| n > 0)).then(|| line(&m, s.copy_us.unwrap_or(FIRST_GUESS)))
    });
    if let Some(told) = told {
        tracing::info!("{told}");
    }
}

fn line(m: &Told, copy_us: f64) -> String {
    let why: Vec<String> = m.all.iter().zip(WHY).filter(|(n, _)| **n > 0).map(|(n, why)| format!("{why} {n}")).collect();
    format!(
        "streamed textures, the last 30 s: {} waited for a later frame, {} frames and {} ms at most; waiting at once at most {} MB to send and {} MB of the \
         card's; sent past the limit, all at once {} times{}{}, {} textures for the memory they would hold; the longest send {:.1} ms, {copy_us:.0} us a copy",
        m.waited,
        m.longest.frames,
        m.longest.ms,
        m.bytes >> 20,
        m.card >> 20,
        m.all.iter().sum::<u64>(),
        if why.is_empty() { "" } else { ": " },
        why.join(", "),
        m.past_cap,
        m.longest_send_us as f64 / 1e3,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;

    fn upload(t: usize, copies: u32, bytes: u64) -> Ask {
        Ask { names: Names::Write(t), copies, bytes, card: 0, may_wait: true }
    }
    fn copy(from: usize, into: usize) -> Ask {
        Ask { names: Names::Copy { from, into }, copies: 8, bytes: 0, card: 0, may_wait: true }
    }
    fn shows(handle: u64, texture: usize, may_wait: bool) -> Ask {
        Ask { names: Names::Shows { handle, texture }, copies: 0, bytes: 0, card: 0, may_wait }
    }
    /// 4 ms, 100 us a copy, nothing spent, nobody waited.
    fn left(ops: &[Ask]) -> Vec<usize> {
        sorted(pick(ops, 4_000, Spent::default(), 100.0, WAITS_MOST, |_| Age::default()).waits)
    }
    fn sorted(s: HashSet<usize>) -> Vec<usize> {
        let mut v: Vec<usize> = s.into_iter().collect();
        v.sort_unstable();
        v
    }

    #[test]
    fn what_was_asked() {
        assert_eq!(["4", "0", "", "x", " 6 ", "900"].map(ms_of), [Some(4), None, None, None, Some(6), Some(100)]);
    }

    #[test]
    fn under_the_limit_nothing_waits_and_past_it_the_large_ones_do() {
        let few: Vec<Ask> = (1..4).flat_map(|t| [upload(t, 10, MB), shows(t as u64, t, true)]).collect();
        assert!(left(&few).is_empty());
        // Ten of 1 ms each: four go, the smallest.
        let many: Vec<Ask> = (1..11).flat_map(|t| [upload(t, 10, (11 - t as u64) * MB), shows(t as u64, t, true)]).collect();
        assert_eq!(left(&many), [1, 2, 3, 4, 5, 6]);
        // By bytes too: few copies of 10 MB each, 31 MB in 4 ms.
        let large: Vec<Ask> = (1..6).flat_map(|t| [upload(t, 1, 10 * MB), shows(t as u64, t, true)]).collect();
        assert_eq!(left(&large).len(), 2);
    }

    #[test]
    fn a_handles_first_texture_goes_with_all_it_needs() {
        let mut ops: Vec<Ask> = (1..30).flat_map(|t| [upload(t, 10, MB), shows(t as u64, t, true)]).collect();
        // 101 is a copy of 100, which waits for nobody else's sake.
        ops.extend([upload(100, 60, 50 * MB), shows(100, 100, true), copy(100, 101), shows(101, 101, false)]);
        let left = left(&ops);
        assert!(!left.contains(&100) && !left.contains(&101));
        assert_eq!(left.len(), 29, "the rest waits: the limit is spent");
    }

    #[test]
    fn one_goes_in_every_frame_and_none_waits_for_ever() {
        let one = [upload(1, 900, 40 * MB), shows(1, 1, true), upload(2, 901, 41 * MB), shows(2, 2, true)];
        assert_eq!(left(&one), [2]);
        // Not twice in a frame.
        assert_eq!(sorted(pick(&one, 4_000, Spent { cost: Cost { us: 90_000.0, bytes: 0, card: 0 }, any: true }, 100.0, WAITS_MOST, |_| Age::default()).waits), [1, 2]);
        // A submission with nothing to send took its microsecond too: one goes all the same.
        assert_eq!(sorted(pick(&one, 4_000, Spent { cost: Cost { us: 1.0, bytes: 0, card: 0 }, any: false }, 100.0, WAITS_MOST, |_| Age::default()).waits), [2]);
        // The older goes first though it is larger.
        assert_eq!(sorted(pick(&one, 4_000, Spent::default(), 100.0, WAITS_MOST, |t| if t == 2 { OLD } else { Age::default() }).waits), [1]);
        // By frames, and by the clock where frames are few.
        for age in [Age { frames: 30, ms: 200 }, Age { frames: 10, ms: 1_000 }] {
            let all = pick(&one, 4_000, Spent { cost: Cost { us: 90_000.0, ..Cost::default() }, any: true }, 100.0, WAITS_MOST, |_| age);
            assert!(all.waits.is_empty() && all.all == Some(Why::TooLong));
        }
        assert!(Age { frames: 5, ms: 500 }.is(OPENS) && !Age { frames: 14, ms: 499 }.is(OPENS));
    }

    #[test]
    fn a_burst_is_spread_and_done_in_time() {
        // 150 textures of 0.3 ms in one frame, at 4 ms a frame.
        let mut ops: Vec<Ask> = (1..151).flat_map(|t| [upload(t, 3, MB / 2), shows(t as u64, t, true)]).collect();
        let mut frames = 0;
        while !ops.is_empty() {
            let left = pick(&ops, 4_000, Spent::default(), 100.0, WAITS_MOST, |_| Age { frames, ms: 0 }).waits;
            let sent = ops.iter().filter(|a| matches!(a.names, Names::Write(t) if !left.contains(&t))).map(|a| a.copies).sum::<u32>();
            assert!(sent <= 40, "{sent} copies of 0.1 ms in frame {frames}");
            ops.retain(|a| matches!(a.names, Names::Write(t) | Names::Shows { texture: t, .. } if left.contains(&t)));
            frames += 1;
        }
        assert_eq!(frames, 12);
    }

    #[test]
    fn where_the_order_would_hold_up_what_must_go_all_go() {
        // 1 is copied out of (large, waits) and then shown at a handle that shows nothing.
        let ops = [copy(1, 2), upload(2, 900, 90 * MB), shows(2, 2, true), upload(3, 900, 9 * MB), shows(3, 3, true), shows(7, 1, false)];
        assert!(left(&ops).is_empty());
    }

    #[test]
    fn what_waits_holds_no_more_than_it_may_and_only_the_rest_goes() {
        // 60 textures of 4 MB, each with 5 MB on the card; one fits the limit's time (3 ms of 4).
        let ops: Vec<Ask> = (1..61).flat_map(|t| [Ask { card: 5 * MB, ..upload(t, 30, 4 * MB) }, shows(t as u64, t, true)]).collect();
        let at = |card| pick(&ops, 4_000, Spent::default(), 100.0, card, |_| Age::default());
        let p = at(WAITS_MOST);
        assert!(p.card <= WAITS_MOST && p.card > WAITS_MOST - 5 * MB, "{} MB", p.card / MB);
        assert_eq!((p.waits.len(), p.past_cap, p.all), (25, 34, None));
        assert_eq!(at(20 * MB).waits.len(), 4);
        assert_eq!(at(0).waits.len(), 0);
        // Upload memory alone.
        let ops: Vec<Ask> = (1..61).flat_map(|t| [upload(t, 30, 4 * MB), shows(t as u64, t, true)]).collect();
        assert_eq!(pick(&ops, 4_000, Spent::default(), 100.0, 0, |_| Age::default()).waits.len(), 32);
    }

    #[test]
    fn near_the_target_less_of_the_card_may_wait() {
        assert_eq!([None, Some(2_000 * MB), Some(100 * MB), Some(0)].map(card_most), [WAITS_MOST, WAITS_MOST, 50 * MB, 0]);
    }

    #[test]
    fn what_comes_after_the_choice_is_judged_alone_where_it_touches_nothing_that_waits() {
        let (named, handles) = (HashSet::from([1, 2]), HashSet::from([20]));
        let ok = |asks: &[Ask], waits: &[usize]| apart(asks, &waits.iter().copied().collect(), &named, &handles);
        // One that waits too may name what waits.
        assert!(ok(&[copy(2, 3), shows(20, 3, true)], &[3]));
        assert!(ok(&[upload(9, 1, MB), shows(90, 9, false)], &[]));
        // One that goes may not: a copy of it, a write of it, its showing, an older one at the handle.
        assert!(!ok(&[copy(2, 9), shows(90, 9, false)], &[]));
        assert!(!ok(&[upload(1, 1, MB)], &[]) && !ok(&[shows(90, 1, false)], &[]) && !ok(&[shows(20, 9, false)], &[]));
    }

    #[test]
    fn the_line_says_why() {
        let mut m = Told { waited: 7, longest: Age { frames: 9, ms: 400 }, bytes: 90 * MB, card: 120 * MB, past_cap: 3, longest_send_us: 5_200, ..Told::default() };
        (m.all[Why::Card as usize], m.all[Why::TooLong as usize]) = (2, 1);
        let text = line(&m, 40.0);
        assert!(text.contains("at most 90 MB to send and 120 MB of the card's; sent past the limit, all at once 3 times: the card near its budget 2, waited too long 1, 3 textures"), "{text}");
    }
}
