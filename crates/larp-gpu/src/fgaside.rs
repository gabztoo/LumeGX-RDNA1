//! FSR frame generation's context made on a thread of ours (`LARP_FG_MAKE_ASIDE`, off unless set).
//!
//! AMD's runtime makes its pipelines as it makes the context, inside the title's present, on the
//! thread that submits the title's lists: 12 to 24 s in players' logs where the driver had not
//! compiled them before. With this the title's frames are presented as they are until the
//! context is there, and the generated pictures start then.
//!
//! What stays as it was: the context is taken by the presenting side ([`crate::dlssfg`]) at a
//! present, put in the old one's place there, and the old one is let go once our lists have
//! run. The thread touches no list and no queue of ours, and only one call that makes or
//! destroys a context of that library is under way at a time ([`library`]). A context nobody
//! asks for any more when it is done was never named by a list; it is destroyed at once.
//!
//! Off by default: a card was lost where frame generation went off and on at the title's
//! frame reset, and until that is explained nothing is to be made beside the reset.

use std::sync::{Mutex, MutexGuard, OnceLock};

pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_opt_in(&ON, "LARP_FG_MAKE_ASIDE", "FSR frame generation's context made on a thread of its own")
}

static LIBRARY: Mutex<()> = Mutex::new(());

/// Held around each call that makes or destroys a context of AMD's frame generation.
pub(crate) fn library() -> MutexGuard<'static, ()> {
    LIBRARY.lock().unwrap_or_else(|e| e.into_inner())
}

enum State<K, V> {
    Idle,
    /// Being made, and whether it is still wanted.
    Making(K, bool),
    Ready(K, Option<V>),
}

/// What [`Aside::ask`] has.
#[derive(Debug, PartialEq)]
pub(crate) enum Asked<V> {
    /// It is being made.
    Later,
    /// It is made, or could not be.
    Done(Option<V>),
}

/// One thing at a time, made for a `K` on a thread of its own.
pub(crate) struct Aside<K, V>(Mutex<State<K, V>>);

impl<K: PartialEq + Copy + Send + 'static, V: Send + 'static> Aside<K, V> {
    pub(crate) const fn new() -> Self {
        Aside(Mutex::new(State::Idle))
    }

    fn state(&self) -> MutexGuard<'_, State<K, V>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What was made for `what`, once; begun with `make` where it is not under way. One made for
    /// something else is let go here.
    pub(crate) fn ask(&'static self, what: K, make: impl FnOnce() -> Option<V> + Send + 'static) -> Asked<V> {
        let mut state = self.state();
        if let State::Making(of, wanted) = &mut *state {
            // (Another is waited for and then let go: one at a time.)
            *wanted = *of == what;
            return Asked::Later;
        }
        let old = std::mem::replace(&mut *state, State::Making(what, true));
        if let State::Ready(of, made) = old {
            if of == what {
                *state = State::Idle;
                return Asked::Done(made);
            }
            drop(state);
            drop(made);
        } else {
            drop(state);
        }
        /// However the thread ends, the state says so.
        struct Ends<K: PartialEq + Copy + Send + 'static, V: Send + 'static>(&'static Aside<K, V>, K, Option<V>);
        impl<K: PartialEq + Copy + Send + 'static, V: Send + 'static> Drop for Ends<K, V> {
            fn drop(&mut self) {
                let mut state = self.0.state();
                let made = self.2.take();
                if matches!(*state, State::Making(_, true)) {
                    *state = State::Ready(self.1, made);
                } else {
                    *state = State::Idle;
                    drop(state);
                    drop(made);
                }
            }
        }
        let ends = Ends(self, what, None);
        // (A thread refused drops the closure, and `ends` with it.)
        let _ = std::thread::Builder::new().name("larp-fg-make".into()).spawn(move || {
            let mut ends = ends;
            ends.2 = make();
        });
        Asked::Later
    }

    /// Nothing is asked for now: what is made is let go, what is being made once it is done,
    /// unless it is asked for again before.
    pub(crate) fn leave(&self) {
        let mut state = self.state();
        match &mut *state {
            State::Making(_, wanted) => *wanted = false,
            State::Ready(..) => {
                let made = std::mem::replace(&mut *state, State::Idle);
                drop(state);
                drop(made);
            }
            State::Idle => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::{Duration, Instant};

    type Held = Aside<u32, Arc<u32>>;

    fn new() -> &'static Held {
        Box::leak(Box::new(Aside::new()))
    }

    fn done(aside: &'static Held, what: u32) -> Option<Arc<u32>> {
        let start = Instant::now();
        loop {
            match aside.ask(what, || panic!("begun again")) {
                Asked::Done(made) => return made,
                Asked::Later => {
                    assert!(start.elapsed() < Duration::from_secs(20));
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }

    fn gate() -> (Sender<()>, Receiver<()>) {
        channel()
    }

    fn until(what: impl Fn() -> bool) {
        let start = Instant::now();
        while !what() {
            assert!(start.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn frames_go_on_until_it_is_there() {
        let aside = new();
        let (go, wait) = gate();
        let make = move || {
            wait.recv().ok()?;
            Some(Arc::new(7))
        };
        assert_eq!(aside.ask(1, make), Asked::Later);
        assert_eq!(aside.ask(1, || panic!("begun again")), Asked::Later);
        go.send(()).unwrap();
        assert_eq!(done(aside, 1).as_deref(), Some(&7));
        assert!(matches!(*aside.state(), State::Idle), "handed over once");
    }

    /// Off and on again while it is being made (a frame reset): the same one is taken. Off for
    /// good: it is let go by the thread that made it.
    #[test]
    fn one_nobody_wants_any_more_is_let_go() {
        for back in [true, false] {
            let aside = new();
            let (go, wait) = gate();
            let value = Arc::new(7);
            let given = value.clone();
            let _ = aside.ask(1, move || {
                wait.recv().ok()?;
                Some(given)
            });
            aside.leave();
            if back {
                assert_eq!(aside.ask(1, || panic!("begun again")), Asked::Later);
            }
            go.send(()).unwrap();
            if back {
                assert_eq!(done(aside, 1).as_deref(), Some(&7));
            }
            until(|| Arc::strong_count(&value) == 1);
        }
    }

    #[test]
    fn one_made_for_other_sizes_is_let_go_before_the_next_is_begun() {
        let aside = new();
        let value = Arc::new(7);
        let given = value.clone();
        let _ = aside.ask(1, move || Some(given));
        until(|| matches!(*aside.state(), State::Ready(..)));
        let seen = value.clone();
        assert_eq!(aside.ask(2, move || Some(Arc::new(Arc::strong_count(&seen) as u32))), Asked::Later);
        assert_eq!(done(aside, 2).as_deref(), Some(&2), "the test's own two only");
        // Ready and left.
        let given = value.clone();
        let _ = aside.ask(1, move || Some(given));
        until(|| matches!(*aside.state(), State::Ready(..)));
        aside.leave();
        assert_eq!(Arc::strong_count(&value), 1);
    }

    #[test]
    fn a_thread_that_fails_is_an_answer() {
        let aside = new();
        let _ = aside.ask(1, || None);
        assert_eq!(done(aside, 1), None);
        let _ = aside.ask(1, || panic!("in make"));
        assert_eq!(done(aside, 1), None);
    }
}
