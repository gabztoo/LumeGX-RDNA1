//! `LGX_TARGET_POOL_CHECK=1`: follows the lives of the textures that share memory, in the order the lists that record
//! them are submitted, and tells of every use of one outside its life and of every life that starts over another's.
//!
//! What is seen: barriers, targets of draws, clears and copies. Reads through descriptors are not, but the title takes a
//! texture into a layout to be read first, and that barrier is.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use ash::vk::Handle;

use crate::tex::CardImage;

const CHECK: &str = "LGX_TARGET_POOL_CHECK";

pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(CHECK))
}

/// What a list does with an image that shares memory, by [`id`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Event {
    Use(u64, &'static str),
    End(u64),
    Start(u64),
}

impl Event {
    /// The order within one barrier call, which ends the lives of some for others to start.
    pub(crate) fn turn(&self) -> u8 {
        match self {
            Event::Use(..) => 0,
            Event::End(_) => 1,
            Event::Start(_) => 2,
        }
    }
}

pub(crate) fn id(img: &CardImage) -> u64 {
    img.image.as_raw()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// It had no life yet.
    New,
    Alive,
    Ended,
    /// Another started over it, whether or not it had ended.
    Taken(u64),
}

struct One {
    name: String,
    partners: Vec<u64>,
    state: State,
}

/// What is wrong with an [`Event`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Fault {
    /// Used in this way before its first life, after one, or once another had its memory.
    BeforeLife(&'static str),
    AfterLife(&'static str),
    TakenBy(u64, &'static str),
    /// Its life starts while that one's goes on.
    Over(u64),
}

#[derive(Default)]
struct Lives(HashMap<u64, One>);

impl Lives {
    fn laid(&mut self, id: u64, name: String, partners: Vec<u64>) {
        self.0.insert(id, One { name, partners, state: State::New });
    }

    fn take(&mut self, e: Event) -> Vec<Fault> {
        match e {
            Event::Use(id, what) => match self.0.get(&id).map(|o| o.state) {
                None | Some(State::Alive) => Vec::new(),
                Some(State::New) => vec![Fault::BeforeLife(what)],
                Some(State::Ended) => vec![Fault::AfterLife(what)],
                Some(State::Taken(by)) => vec![Fault::TakenBy(by, what)],
            },
            Event::End(id) => {
                if let Some(o) = self.0.get_mut(&id).filter(|o| o.state == State::Alive) {
                    o.state = State::Ended;
                }
                Vec::new()
            }
            Event::Start(id) => {
                let Some(o) = self.0.get_mut(&id) else { return Vec::new() };
                o.state = State::Alive;
                let partners = o.partners.clone();
                let mut faults = Vec::new();
                for p in partners {
                    if let Some(o) = self.0.get_mut(&p) {
                        if o.state == State::Alive {
                            faults.push(Fault::Over(p));
                        }
                        if o.state != State::New {
                            o.state = State::Taken(id);
                        }
                    }
                }
                faults
            }
        }
    }

    fn name(&self, id: u64) -> &str {
        self.0.get(&id).map_or("one that is gone", |o| &o.name)
    }

    fn say(&self, id: u64, f: Fault) -> String {
        let what = match f {
            Fault::BeforeLife(what) => format!("{what} before its first life"),
            Fault::AfterLife(what) => format!("{what} after its life"),
            Fault::TakenBy(by, what) => format!("{what} after {} took its memory", self.name(by)),
            Fault::Over(other) => format!("starts while {} lives", self.name(other)),
        };
        format!("{}: {what}", self.name(id))
    }
}

#[derive(Default)]
struct Checker {
    lives: Lives,
    told: HashMap<(u64, Fault), u64>,
    events: u64,
    faults: u64,
}

static CHECKER: Mutex<Option<Checker>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Checker) -> R) -> R {
    f(CHECKER.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default))
}

/// `img`, the title's texture at `at`, lies over `partners`.
pub(super) fn laid<'a>(img: &CardImage, at: u64, partners: impl Iterator<Item = &'a CardImage>) {
    let e = img.extent;
    let name = format!("{at:#x} ({}x{}x{} mips {} layers {} f{} flags {:#x})", e.width, e.height, e.depth, img.mips, img.layers, img.desc.Format.0, img.desc.Flags.0);
    let partners = partners.map(id).collect();
    with(|c| c.lives.laid(id(img), name, partners));
}

/// A list with `events` is submitted. (The same fault of the same texture is told at every power of two.)
pub(crate) fn sent(events: Vec<Event>) {
    with(|c| {
        for e in events {
            c.events += 1;
            let (Event::Use(id, _) | Event::End(id) | Event::Start(id)) = e;
            for f in c.lives.take(e) {
                c.faults += 1;
                let n = c.told.entry((id, f)).or_default();
                *n += 1;
                if n.is_power_of_two() {
                    let n = *n;
                    tracing::warn!(n, "lgx target pool: {}", c.lives.say(id, f));
                }
            }
        }
    });
}

pub(super) fn report() {
    if on() {
        with(|c| {
            // (Those that never lived need no place in the shared memory.)
            let unused = c.lives.0.values().filter(|o| o.state == State::New).count();
            tracing::info!(events = c.events, faults = c.faults, kinds = c.told.len(), members = c.lives.0.len(), unused, "lgx target pool: lives checked");
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 and 2 share memory, 2 and 3 do, 1 and 3 do not.
    fn three() -> Lives {
        let mut l = Lives::default();
        l.laid(1, "a".into(), vec![2]);
        l.laid(2, "b".into(), vec![1, 3]);
        l.laid(3, "c".into(), vec![2]);
        l
    }

    #[test]
    fn lives_in_turn_are_right() {
        let mut l = three();
        for _ in 0..3 {
            for e in [Event::Start(1), Event::Start(3), Event::Use(1, "x"), Event::Use(3, "x"), Event::End(1), Event::End(3), Event::Start(2), Event::Use(2, "x"), Event::End(2)] {
                assert!(l.take(e).is_empty(), "{e:?}");
            }
        }
        // One that no other has taken lives on, and may start again as it is.
        assert!([Event::Start(1), Event::Use(1, "x"), Event::Start(1), Event::Start(3)].into_iter().all(|e| l.take(e).is_empty()));
        assert!(l.take(Event::Use(9, "x")).is_empty(), "one that shares nothing");
    }

    #[test]
    fn uses_outside_a_life_are_told() {
        let mut l = three();
        assert_eq!(l.take(Event::Use(1, "x")), [Fault::BeforeLife("x")]);
        l.take(Event::Start(1));
        l.take(Event::End(1));
        assert_eq!(l.take(Event::Use(1, "x")), [Fault::AfterLife("x")]);
        l.take(Event::Start(2));
        assert_eq!(l.take(Event::Use(1, "x")), [Fault::TakenBy(2, "x")]);
        assert_eq!(l.take(Event::Use(3, "x")), [Fault::BeforeLife("x")]);
        l.take(Event::End(2));
        l.take(Event::Start(1));
        assert!(l.take(Event::Use(1, "x")).is_empty());
        assert_eq!(l.say(1, Fault::TakenBy(2, "read")), "a: read after b took its memory");
    }

    #[test]
    fn a_start_over_a_life_is_told_once() {
        let mut l = three();
        l.take(Event::Start(1));
        l.take(Event::Start(3));
        assert_eq!(l.take(Event::Start(2)), [Fault::Over(1), Fault::Over(3)]);
        assert_eq!(l.take(Event::Use(1, "x")), [Fault::TakenBy(2, "x")]);
        l.take(Event::End(1));
        assert_eq!(l.take(Event::Use(1, "x")), [Fault::TakenBy(2, "x")], "its end changes nothing any more");
    }

    #[test]
    fn a_barrier_call_ends_before_it_starts() {
        let mut e = [Event::Start(1), Event::End(2), Event::Use(3, "x")];
        e.sort_by_key(Event::turn);
        assert_eq!(e, [Event::Use(3, "x"), Event::End(2), Event::Start(1)]);
    }
}
