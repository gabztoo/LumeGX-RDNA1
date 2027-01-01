//! Switches that can take turns inside one run: `LARP_NAME=turns` has the switch on for some frames
//! and off for the next, again and again, so that both ways meet the same scene, card and heat.
//! Between two whole runs a difference under about a millisecond is lost in what else differs.
//! (That one switch by turns inside one run shows what two runs cannot is known from Mandy.)
//!
//! **When it changes.** Only at a frame's end ([`frame_ended`], the present), in blocks of frames.
//! Four blocks of one length make a round, on off off on or off on on off, by chance: what rises
//! or falls evenly over a round then weighs on both sides alike. The length is drawn anew for each
//! round ([`SHORTEST`] to twice that), so the turns fall in step with nothing the title does every
//! so many frames. Each switch has turns of its own, so several may take turns in one run. The
//! chance begins at `LARP_TURNS_SEED`, else at the clock, and the log says where.
//!
//! **Who reads it.** `LARP_STUTTER=<file>` writes a column for each such switch: the number of its
//! block in that frame, above 0 with the switch on, below with it off, 0 while no code has asked it.
//! A frame is recorded while the one before is still on the card, so the first frames of a block
//! hold some of the block before: a reader leaves them out.
//!
//! **What may take turns.** Only a way of doing something that can change between any two commands
//! with nothing made anew. A switch that shapes shaders, pipelines, layouts, memory or threads at
//! the start is [`Switch::still`], for which `turns` is no word.
//!
//! `LARP_TURNS_NULL=turns` takes turns and changes nothing: what is read for it is the error of the method.

use std::sync::atomic::{AtomicI32, AtomicU8, AtomicU32, Ordering::*};
use std::sync::{Mutex, OnceLock};

const OFF: u8 = 0;
const ON: u8 = 1;
const UNREAD: u8 = 2;

/// An on/off switch of the environment that may take turns (see the module): `0` and `1` as
/// `crate::switch` reads them, unset its default. A number other than 0 is on, for a switch that also
/// says how much.
pub struct Switch {
    name: &'static str,
    default: fn() -> bool,
    turns: bool,
    state: AtomicU8,
}

impl Switch {
    pub const fn new(name: &'static str, default: bool) -> Switch {
        Switch::by(name, if default { || true } else { || false })
    }

    /// With a default only known at the first question, by the card or the processor.
    pub const fn by(name: &'static str, default: fn() -> bool) -> Switch {
        Switch { name, default, turns: true, state: AtomicU8::new(UNREAD) }
    }

    /// One that cannot take turns: what it changes is made once.
    pub const fn still(name: &'static str, default: bool) -> Switch {
        Switch { turns: false, ..Switch::new(name, default) }
    }

    /// [`Switch::still`] with a default as [`Switch::by`] has it.
    pub const fn still_by(name: &'static str, default: fn() -> bool) -> Switch {
        Switch { turns: false, ..Switch::by(name, default) }
    }

    /// Whether it is on now. With turns the answer may be another at the next question, but only
    /// across a frame's end: what must be the same twice asks once.
    #[inline]
    pub fn on(&'static self) -> bool {
        match self.state.load(Relaxed) {
            OFF => false,
            ON => true,
            _ => self.read(),
        }
    }

    /// Whether it is on at any time of this run: on, or taking turns. For what has to be kept in
    /// both states, for the on one to use.
    pub fn ever(&'static self) -> bool {
        self.on() || self.takes_turns()
    }

    /// Whether it takes turns in this run.
    pub fn takes_turns(&self) -> bool {
        self.turns && lock().iter().any(|t| t.name == self.name)
    }

    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// Tests: on or off from here on, whatever the environment says.
    pub fn set(&self, on: bool) {
        self.state.store(u8::from(on), Relaxed);
    }

    #[cold]
    fn read(&'static self) -> bool {
        let value = std::env::var(self.name).ok();
        if value.as_deref().is_some_and(asks_turns) {
            if self.turns {
                let mut all = lock();
                if let Some(at) = all.iter().position(|t| t.name == self.name) {
                    let turning = &mut all[at];
                    turning.switches.push(self);
                    // (Under the lock, as at a frame's end: the two cannot pass each other.)
                    self.set(turning.order.on);
                    BLOCKS[at].store(turning.order.said(), Relaxed);
                    return turning.order.on;
                }
                tracing::warn!("{}: more than {MOST} switches take turns; this one is as if not set", self.name);
            } else {
                tracing::warn!("{}: cannot take turns; it is as if not set", self.name);
            }
            let on = (self.default)();
            self.set(on);
            return on;
        }
        let on = match value.as_deref().and_then(|v| v.trim().parse::<u32>().ok()) {
            Some(number) => number != 0,
            None if value.is_none() => (self.default)(),
            None => crate::switch::on(self.name),
        };
        self.set(on);
        on
    }
}

/// Whether a value asks for turns: `turns`, or `turns:` and what the switch reads for itself.
fn asks_turns(value: &str) -> bool {
    value.trim().split(':').next().is_some_and(|word| word.trim().eq_ignore_ascii_case("turns"))
}

/// Switches that take turns at once.
pub const MOST: usize = 8;
/// The frames of the shortest block (`LARP_TURNS_FRAMES`); the longest has twice as many. Of the
/// lengths tried on recorded frame times this told the smallest difference.
const SHORTEST: u32 = 8;

/// The turns of one switch.
struct Order {
    chance: u64,
    shortest: u32,
    /// The block now, from 1, its state and the frames left in it.
    block: i32,
    on: bool,
    left: u32,
    /// Of its round: the blocks' length and the first one's state.
    length: u32,
    first: bool,
}

impl Order {
    fn new(seed: u64, shortest: u32) -> Order {
        let mut order = Order { chance: seed, shortest, block: 0, on: false, left: 0, length: 0, first: false };
        order.next_block();
        order
    }

    /// splitmix64.
    fn draw(&mut self) -> u64 {
        self.chance = self.chance.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.chance;
        z = (z ^ z >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ z >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ z >> 31
    }

    fn next_block(&mut self) {
        let of_round = self.block % 4;
        if of_round == 0 {
            let drawn = self.draw();
            self.first = drawn >> 63 == 1;
            self.length = self.shortest + (drawn as u32) % (self.shortest + 1);
        }
        self.on = self.first ^ matches!(of_round, 1 | 2);
        self.left = self.length;
        self.block += 1;
    }

    /// A frame ended: whether the state is another now.
    fn frame(&mut self) -> bool {
        self.left -= 1;
        let was = self.on;
        if self.left == 0 {
            self.next_block();
        }
        self.on != was
    }

    fn said(&self) -> i32 {
        if self.on { self.block } else { -self.block }
    }
}

struct Turning {
    name: String,
    order: Order,
    /// Those of this name that were asked: more than one where two places read it.
    switches: Vec<&'static Switch>,
}

static TURNING: OnceLock<Mutex<Vec<Turning>>> = OnceLock::new();
/// [`Order::said`] by place in [`TURNING`]; 0 while no switch of that name was asked.
static BLOCKS: [AtomicI32; MOST] = [const { AtomicI32::new(0) }; MOST];
static FRAMES: AtomicU32 = AtomicU32::new(0);

fn turning() -> &'static Mutex<Vec<Turning>> {
    TURNING.get_or_init(|| {
        let mut names: Vec<String> = std::env::vars_os()
            .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
            .filter(|(name, value)| name.starts_with("LARP_") && asks_turns(value))
            .map(|(name, _)| name)
            .collect();
        names.sort_unstable();
        names.truncate(MOST);
        let number = |name| std::env::var(name).ok().and_then(|v| v.trim().parse::<u64>().ok());
        let clock = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_micros() as u64 % 1_000_000_007);
        let seed = number("LARP_TURNS_SEED").unwrap_or_else(clock);
        let shortest = number("LARP_TURNS_FRAMES").map_or(SHORTEST, |n| n.clamp(4, 600) as u32);
        if !names.is_empty() {
            tracing::info!(
                "turns: {} on and off inside this run, in blocks of {shortest} to {} frames (LARP_TURNS_SEED={seed} makes the same turns \
                 again; LARP_STUTTER=<file> has them by frame)",
                names.join(", "),
                2 * shortest
            );
        }
        Mutex::new(names.into_iter().map(|name| of(name, seed, shortest)).collect())
    })
}

fn of(name: String, seed: u64, shortest: u32) -> Turning {
    // (By the name: the same seed makes other turns for another switch.)
    let own = name.bytes().fold(0xCBF2_9CE4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01B3));
    Turning { name, order: Order::new(seed ^ own, shortest), switches: Vec::new() }
}

fn lock() -> std::sync::MutexGuard<'static, Vec<Turning>> {
    turning().lock().unwrap_or_else(|e| e.into_inner())
}

static NULL: Switch = Switch::new("LARP_TURNS_NULL", false);

/// The names that take turns, in the order of [`blocks`].
pub fn names() -> Vec<String> {
    lock().iter().map(|t| t.name.clone()).collect()
}

/// The blocks of the frame being made (see the module), by [`names`].
#[inline]
pub fn blocks() -> [i32; MOST] {
    BLOCKS.each_ref().map(|b| b.load(Relaxed))
}

/// The frame being made, by the count of those that ended.
#[inline]
pub fn frame() -> u32 {
    FRAMES.load(Relaxed)
}

/// The title's frame was presented, and what is kept of it is taken: the next begins. By the one
/// thread that presents.
pub fn frame_ended() {
    let frame = FRAMES.fetch_add(1, Relaxed) + 1;
    static NONE: OnceLock<bool> = OnceLock::new();
    if *NONE.get_or_init(|| {
        NULL.on();
        lock().is_empty()
    }) {
        return;
    }
    let mut all = lock();
    for (turning, said) in all.iter_mut().zip(&BLOCKS) {
        if turning.order.frame() {
            turning.switches.iter().for_each(|s| s.set(turning.order.on));
        }
        if !turning.switches.is_empty() {
            said.store(turning.order.said(), Relaxed);
        }
    }
    if frame == 6000 {
        for t in all.iter().filter(|t| t.switches.is_empty()) {
            tracing::warn!("turns: nothing asked {} in {frame} frames: it takes no turns here, or keeps its own", t.name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_round_has_both_sides_twice_and_evenly_placed() {
        let (mut firsts, mut lengths) = ([0; 2], std::collections::BTreeSet::new());
        let mut order = Order::new(7, 8);
        for _ in 0..500 {
            let mut round = Vec::new();
            for _ in 0..4 {
                let (block, on, length) = (order.block, order.on, order.left);
                assert_eq!(order.said().unsigned_abs() as i32, block);
                assert_eq!(order.said() > 0, on);
                for k in 1..=length {
                    let changed = order.frame();
                    assert_eq!(order.block != block, k == length, "a block ends only at its length");
                    assert!(!changed || k == length);
                }
                round.push((on, length));
            }
            let first = round[0].0;
            assert_eq!(round.iter().map(|b| b.0).collect::<Vec<_>>(), [first, !first, !first, first]);
            assert!(round.iter().all(|b| b.1 == round[0].1) && (8..=16).contains(&round[0].1));
            firsts[usize::from(first)] += 1;
            lengths.insert(round[0].1);
        }
        assert!(firsts.iter().all(|n| *n > 180), "{firsts:?}");
        assert_eq!(lengths.len(), 9);
    }

    #[test]
    fn turns_are_made_again_by_the_seed_and_differ_by_the_name() {
        let turns = |name: &str, seed| {
            let mut o = of(name.to_owned(), seed, 8).order;
            (0..2000).map(|_| (o.frame(), o.on).1).collect::<Vec<bool>>()
        };
        assert_eq!(turns("LARP_A", 5), turns("LARP_A", 5));
        assert_ne!(turns("LARP_A", 5), turns("LARP_A", 6));
        // Two switches agree in about half the frames.
        let same = turns("LARP_A", 5).iter().zip(turns("LARP_B", 5)).filter(|(a, b)| **a == *b).count();
        assert!((800..1200).contains(&same), "{same}");
    }

    #[test]
    fn values() {
        for value in ["turns", " Turns ", "turns:96"] {
            assert!(asks_turns(value), "{value}");
        }
        for value in ["", "0", "1", "turn", "96", "turnstile"] {
            assert!(!asks_turns(value), "{value}");
        }
    }

    #[test]
    fn with_nothing_set_a_switch_is_its_default() {
        static A: Switch = Switch::new("LARP_TEST_NEVER_SET", true);
        static B: Switch = Switch::by("LARP_TEST_NEVER_SET", || false);
        static C: Switch = Switch::still("LARP_TEST_NEVER_SET", true);
        assert!(A.on() && !B.on() && C.on());
        B.set(true);
        assert!(B.on());
    }

    /// The whole way, in a process of its own: its environment is set.
    #[test]
    fn a_switch_takes_its_turns_at_frames_ends_only() {
        const CHILD: &str = "LARP_TURNS_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "turns::tests::a_switch_takes_its_turns_at_frames_ends_only", "--nocapture"])
                .envs([(CHILD, "1"), ("LARP_TEST_A", "turns:96"), ("LARP_TEST_B", "turns"), ("LARP_TEST_C", "turns"), ("LARP_TEST_D", "64"), ("LARP_TURNS_SEED", "3")])
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
            return;
        }
        static A: Switch = Switch::new("LARP_TEST_A", false);
        static A_TOO: Switch = Switch::new("LARP_TEST_A", false);
        static C: Switch = Switch::still("LARP_TEST_C", true);
        static D: Switch = Switch::new("LARP_TEST_D", false);
        assert_eq!(names(), ["LARP_TEST_A", "LARP_TEST_B", "LARP_TEST_C"]);
        assert!(C.on() && D.on() && A.takes_turns() && !C.takes_turns() && !D.takes_turns());
        let mut on = 0;
        for k in 0..2000 {
            if k == 100 {
                assert_eq!(blocks()[0], 0, "not asked yet");
            }
            if k >= 100 {
                let now = A.on();
                assert!(now == A_TOO.on() && now == (blocks()[0] > 0) && blocks()[0] != 0);
                on += usize::from(now);
            }
            assert_eq!(blocks()[1..3], [0, 0], "nothing asks B, and C takes none");
            assert_eq!(frame(), k);
            frame_ended();
        }
        assert!((850..1050).contains(&on), "{on} of 1900");
        assert!(A.ever() && C.ever());
    }
}
