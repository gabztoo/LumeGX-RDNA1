//! Work of ours whose panic ends that work alone, not the run: it is said by whoever asked for it, and leaves no crash record, by
//! which the launcher would tell the player of a crash that did not end the game.

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

thread_local! {
    /// How many calls of [`run`] this thread is in.
    static INSIDE: Cell<u32> = const { Cell::new(0) };
    static SAID: RefCell<String> = const { RefCell::new(String::new()) };
}

/// `f`'s result, or what its panic said, with the place where the panic hook told it ([`noted`]).
pub fn run<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    INSIDE.set(INSIDE.get() + 1);
    let before = SAID.take();
    let done = catch_unwind(AssertUnwindSafe(f));
    INSIDE.set(INSIDE.get() - 1);
    let said = SAID.replace(before);
    done.map_err(|panic| {
        if !said.is_empty() {
            return said;
        }
        let text = panic.downcast_ref::<&str>().copied();
        text.or_else(|| panic.downcast_ref::<String>().map(String::as_str)).unwrap_or("(no message)").to_owned()
    })
}

/// For the panic hook: whether this thread's panic is caught by [`run`], which then has `said`. Not a second one before the first
/// has been: it comes from what is dropped on the way there and ends the program ([`first`]).
pub fn noted(said: &dyn std::fmt::Display) -> bool {
    // (A thread that is ending has none of these any more: nobody catches its panic.)
    let inside = INSIDE.try_with(Cell::get).unwrap_or(0) != 0;
    inside && first().is_none() && SAID.try_with(|s| *s.borrow_mut() = said.to_string()).is_ok()
}

/// What this thread's panic said that is on its way to [`run`] and not there yet: it belongs to the record of one that comes now.
pub fn first() -> Option<String> {
    SAID.try_with(|s| s.borrow().clone()).ok().filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_caught_panic_is_told_and_only_there() {
        assert_eq!(run(|| 5), Ok(5));
        assert!(!noted(&"nobody's"));
        assert_eq!(run(|| -> () { panic!("own {}", 7) }), Err("own 7".to_owned()));
        assert_eq!(run(|| -> () { assert!(noted(&"at a line")); panic!("own") }), Err("at a line".to_owned()));
        // One inside another, and none left behind.
        assert_eq!(run(|| { let _ = run(|| -> () { panic!("inner") }); noted(&"outer") }), Ok(true));
        assert!(!noted(&"nobody's"));
        // A second before the first was caught is not kept silent, and says which was the first; the next work begins anew.
        let said = run(|| -> () {
            assert!(noted(&"first") && !noted(&"second"));
            // (What a drop on the way asks to be caught is its own.)
            assert_eq!(run(|| -> () { assert!(noted(&"in a drop")); panic!() }), Err("in a drop".to_owned()));
            assert_eq!(first().as_deref(), Some("first"));
            panic!()
        });
        assert_eq!((said, first()), (Err("first".to_owned()), None));
        assert_eq!(run(|| noted(&"later")), Ok(true));
    }
}
