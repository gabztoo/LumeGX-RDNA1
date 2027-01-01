//! What is made first, and what the title is held for at its menu (LumeGX 1.0.11's model:
//! `larp-gpu/src/pipeline/make.rs`, `shipped.rs`).
//!
//! A pipeline is of the first lane if its programs are a set play asks for ([`Sets`]: the list shipped with the
//! layer and the sets this PC's own draws and dispatches used). The title gets no input at its menu until the first
//! lane has stood empty for [`HOLD_EMPTY`] ([`Hold`]); the rest is made beside the game by a few workers. With no
//! list everything is of the first lane.
//!
//! One worker at a time compiles a program new to the driver: pipelines of the same program in another state wait
//! aside meanwhile and are quick after it, as the driver keeps the program's code.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

/// The start of a program's `blake3`, as the lists name it.
pub type Name = u64;

pub fn name(hash: &super::key::Hash) -> Name {
    u64::from_be_bytes([hash[0], hash[1], hash[2], hash[3], hash[4], hash[5], hash[6], hash[7]])
}

/// A pipeline's programs: the compute or vertex-side one, and the pixel one (0: none).
pub type Set = [Name; 2];

/// Program sets of a list.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Sets(HashSet<Set>);

impl Sets {
    /// Reads `c <program>` and `g <vertex or mesh program> [<pixel program>]` lines (16 hex digits a program);
    /// comments and lines of another form are left out.
    pub fn read(&mut self, text: &str) {
        for line in text.lines() {
            let mut words = line.split_whitespace();
            let most = match words.next() {
                Some("c") => 1,
                Some("g") => 2,
                _ => continue,
            };
            let names: Option<Vec<Name>> =
                words.map(|w| (w.len() == 16).then(|| Name::from_str_radix(w, 16).ok()).flatten()).collect();
            let Some(names) = names.filter(|n| (1..=most).contains(&n.len())) else { continue };
            self.0.insert([names[0], names.get(1).copied().unwrap_or(0)]);
        }
    }

    pub fn has(&self, set: &Set) -> bool {
        self.0.contains(set)
    }

    /// Whether `set` is new to the list, which then has it.
    pub fn add(&mut self, set: Set) -> bool {
        self.0.insert(set)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// The line of a list for `set`.
pub fn line(compute: bool, set: &Set) -> String {
    match (compute, set[1]) {
        (true, _) => format!("c {:016x}\n", set[0]),
        (false, 0) => format!("g {:016x}\n", set[0]),
        (false, ps) => format!("g {:016x} {ps:016x}\n", set[0]),
    }
}

/// A queued pipeline.
pub struct Entry<J> {
    pub job: J,
    pub set: Set,
    pub first: bool,
}

/// The queue of pipelines to make. A set's programs are `making` from the first of them handed out until
/// [`Queue::done`], and `made` after.
pub struct Queue<J> {
    /// Those a draw or dispatch asked for: ahead of the first lane, which they count in.
    wanted: VecDeque<Entry<J>>,
    first: VecDeque<Entry<J>>,
    rest: VecDeque<Entry<J>>,
    making: HashMap<Name, Vec<Entry<J>>>,
    made: HashSet<Name>,
    /// Those being made, whether each is of the first lane, and when it was begun.
    begun: Vec<(Set, bool, Instant)>,
    pub running: u64,
}

impl<J> Default for Queue<J> {
    fn default() -> Self {
        Self {
            wanted: VecDeque::new(),
            first: VecDeque::new(),
            rest: VecDeque::new(),
            making: HashMap::new(),
            made: HashSet::new(),
            begun: Vec::new(),
            running: 0,
        }
    }
}

impl<J> Queue<J> {
    /// Queues `e`; `wanted`: something waits for it now.
    pub fn push(&mut self, e: Entry<J>, wanted: bool) {
        match (wanted, e.first) {
            (true, _) => self.wanted.push_back(e),
            (_, true) => self.first.push_back(e),
            _ => self.rest.push_back(e),
        }
    }

    /// The next to make: of the first lane, then, if `rest`, of the others. What shares a program another worker is
    /// compiling for the first time is put aside for it.
    pub fn pop(&mut self, rest: bool, now: Instant) -> Option<Entry<J>> {
        loop {
            let e = match self.wanted.pop_front().or_else(|| self.first.pop_front()) {
                Some(e) => e,
                None if rest => self.rest.pop_front()?,
                None => return None,
            };
            if let Some(aside) = e.set.iter().find(|n| self.making.contains_key(n)).and_then(|n| self.making.get_mut(n)) {
                aside.push(e);
                continue;
            }
            for n in e.set.into_iter().filter(|n| *n != 0) {
                if !self.made.contains(&n) {
                    self.making.entry(n).or_default();
                }
            }
            self.begun.push((e.set, e.first, now));
            self.running += 1;
            return Some(e);
        }
    }

    /// The pipeline of `set` handed out by [`Self::pop`] is made (or refused): what waited aside for its programs
    /// goes to the front of its lane.
    pub fn done(&mut self, set: &Set, first: bool) {
        self.running -= 1;
        if let Some(at) = self.begun.iter().position(|(s, f, _)| s == set && *f == first) {
            self.begun.swap_remove(at);
        }
        for n in set.iter().filter(|n| **n != 0) {
            // (a program made before is not in `making`: another pipeline of it runs beside this one)
            let Some(aside) = self.making.remove(n) else { continue };
            self.made.insert(*n);
            for e in aside.into_iter().rev() {
                if e.first {
                    self.first.push_front(e);
                } else {
                    self.rest.push_front(e);
                }
            }
        }
    }

    /// Pipelines of the first lane still to wait for. One that has been in the driver for longer than [`TOO_LONG`]
    /// is waited for no more, nor is what stands aside for its programs, whichever lane it is of.
    pub fn first_waiting(&self, now: Instant) -> usize {
        let running = self.begun.iter().filter(|(_, first, from)| *first && now.duration_since(*from) < TOO_LONG).count();
        let slow: Vec<&Set> = self.stuck(now).collect();
        let aside = self.making.iter().filter(|(n, _)| !slow.iter().any(|s| s.contains(n))).flat_map(|(_, e)| e).filter(|e| e.first).count();
        self.wanted.len() + self.first.len() + running + aside
    }

    /// Queued or being made, of both lanes.
    pub fn waiting(&self) -> usize {
        self.wanted.len() + self.first.len() + self.rest.len() + self.making.values().map(Vec::len).sum::<usize>() + self.running as usize
    }

    /// The sets in the driver for longer than [`TOO_LONG`].
    pub fn stuck(&self, now: Instant) -> impl Iterator<Item = &Set> {
        self.begun.iter().filter(move |(_, _, from)| now.duration_since(*from) >= TOO_LONG).map(|(s, ..)| s)
    }
}

/// The longest the title is held for one pipeline.
pub const TOO_LONG: Duration = Duration::from_secs(90);
/// How long the first lane has to stand empty for the menu to take input: the title creates its menu's pipelines
/// in one stretch, faster than they are made.
pub const HOLD_EMPTY: Duration = Duration::from_secs(3);

/// The menu's hold: from the first pipeline queued until the first lane has stood empty for [`HOLD_EMPTY`]. Once.
#[derive(Debug, Default)]
pub struct Hold {
    began: Option<Instant>,
    empty_from: Option<Instant>,
    over: bool,
}

impl Hold {
    /// A pipeline was queued.
    pub fn begin(&mut self, now: Instant) {
        self.began.get_or_insert(now);
    }

    pub fn held(&self) -> bool {
        self.began.is_some() && !self.over
    }

    pub fn over(&self) -> bool {
        self.over
    }

    /// Looks again with `waiting` pipelines of the first lane left: how long the title was held, when that ends now.
    pub fn look(&mut self, waiting: usize, now: Instant) -> Option<Duration> {
        let began = self.began.filter(|_| !self.over)?;
        if waiting > 0 {
            self.empty_from = None;
            return None;
        }
        let from = *self.empty_from.get_or_insert(now);
        if now.duration_since(from) < HOLD_EMPTY {
            return None;
        }
        self.over = true;
        Some(now.duration_since(began))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(job: u32, set: Set, first: bool) -> Entry<u32> {
        Entry { job, set, first }
    }

    #[test]
    fn a_list_is_read_by_kind_and_written_back() {
        let mut s = Sets::default();
        s.read("# g 0000000000000001\r\nc 0000000000000002\r\ng 0000000000000003 0000000000000004\ng 0000000000000005\nc 1 2\nx 0000000000000006\ng 12\ng\n");
        assert_eq!(s.len(), 3);
        assert!(s.has(&[2, 0]) && s.has(&[3, 4]) && s.has(&[5, 0]));
        let mut again = Sets::default();
        again.read(&[line(true, &[2, 0]), line(false, &[3, 4]), line(false, &[5, 0])].concat());
        assert_eq!(s, again);
        assert!(!s.add([3, 4]) && s.add([3, 5]));
    }

    /// The list in the tree reads whole.
    #[test]
    fn the_shipped_list_reads_whole() {
        let text = larp_game::hot_programs(larp_game::KNOWN_BUILDS[0].blake3);
        let mut s = Sets::default();
        s.read(text);
        assert_eq!(s.len(), text.lines().filter(|l| l.starts_with("c ") || l.starts_with("g ")).count());
        let masked = text.lines().filter_map(|l| l.strip_prefix("q ")).inspect(|k| assert!(blake3::Hash::from_hex(k).is_ok(), "{k}")).count();
        assert_eq!(s.len() + masked, text.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).count());
        assert!(s.len() > 1000);
    }

    /// The first lane goes before the rest, and the rest only to a worker that takes it.
    #[test]
    fn the_first_lane_goes_first() {
        let (mut q, now) = (Queue::default(), Instant::now());
        q.push(entry(1, [1, 0], false), false);
        q.push(entry(2, [2, 0], true), false);
        assert_eq!(q.first_waiting(now), 1);
        assert_eq!(q.pop(false, now).unwrap().job, 2);
        assert_eq!(q.first_waiting(now), 1);
        assert!(q.pop(false, now).is_none());
        q.done(&[2, 0], true);
        assert_eq!((q.first_waiting(now), q.waiting()), (0, 1));
        assert_eq!(q.pop(true, now).unwrap().job, 1);
    }

    /// Pipelines of a program being compiled for the first time wait aside, are counted, and come next, in order.
    #[test]
    fn a_new_program_is_compiled_by_one_worker() {
        let (mut q, now) = (Queue::default(), Instant::now());
        for (job, set) in [(1, [1, 9]), (2, [2, 9]), (3, [3, 9]), (4, [4, 0])] {
            q.push(entry(job, set, true), false);
        }
        assert_eq!(q.pop(true, now).unwrap().job, 1);
        assert_eq!(q.pop(true, now).unwrap().job, 4);
        assert!(q.pop(true, now).is_none());
        assert_eq!((q.first_waiting(now), q.waiting(), q.running), (4, 4, 2));
        q.done(&[1, 9], true);
        // its pixel program is known now: both may be made side by side
        assert_eq!(q.pop(true, now).unwrap().job, 2);
        assert_eq!(q.pop(true, now).unwrap().job, 3);
        for s in [[4, 0], [2, 9], [3, 9]] {
            q.done(&s, true);
        }
        assert_eq!((q.first_waiting(now), q.waiting(), q.running), (0, 0, 0));
    }

    /// What a draw waits for is made next, not after the whole first lane.
    #[test]
    fn what_a_draw_waits_for_goes_ahead() {
        let (mut q, now) = (Queue::default(), Instant::now());
        q.push(entry(1, [1, 0], true), false);
        q.push(entry(2, [2, 0], true), false);
        q.push(entry(3, [3, 0], true), true);
        assert_eq!((q.first_waiting(now), q.waiting()), (3, 3));
        assert_eq!([(); 3].map(|_| q.pop(false, now).unwrap().job), [3, 1, 2]);
    }

    /// A listed pipeline that stands aside for an unlisted one's program does not hold the title for ever either.
    #[test]
    fn a_slow_pipeline_of_the_rest_does_not_hold_for_ever() {
        let (mut q, now) = (Queue::default(), Instant::now());
        q.push(entry(1, [1, 9], false), false);
        q.pop(true, now).unwrap();
        q.push(entry(2, [2, 9], true), false);
        assert!(q.pop(true, now).is_none());
        assert_eq!(q.first_waiting(now + TOO_LONG / 2), 1);
        assert_eq!(q.first_waiting(now + TOO_LONG), 0);
    }

    /// A pipeline that stays in the driver does not hold the title for ever, nor does what waits for its program.
    #[test]
    fn one_slow_pipeline_does_not_hold_for_ever() {
        let (mut q, now) = (Queue::default(), Instant::now());
        q.push(entry(1, [1, 9], true), false);
        q.push(entry(2, [2, 9], true), false);
        q.pop(true, now).unwrap();
        assert!(q.pop(true, now).is_none());
        assert_eq!(q.first_waiting(now + TOO_LONG / 2), 2);
        assert_eq!(q.first_waiting(now + TOO_LONG), 0);
        assert_eq!(q.stuck(now + TOO_LONG).collect::<Vec<_>>(), [&[1, 9]]);
    }

    #[test]
    fn the_hold_ends_once_the_lane_stood_empty() {
        let (mut h, t) = (Hold::default(), Instant::now());
        assert!(!h.held() && h.look(0, t).is_none());
        h.begin(t);
        assert!(h.held() && h.look(5, t).is_none());
        assert!(h.look(0, t + Duration::from_secs(1)).is_none());
        // more came
        assert!(h.look(2, t + Duration::from_secs(2)).is_none());
        assert!(h.look(0, t + Duration::from_secs(3)).is_none());
        assert_eq!(h.look(0, t + Duration::from_secs(6)), Some(Duration::from_secs(6)));
        h.begin(t + Duration::from_secs(9));
        assert!(!h.held() && h.over());
    }
}
