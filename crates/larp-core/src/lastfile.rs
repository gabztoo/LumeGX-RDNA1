//! The game's archive opened last, and the one Windows would not open last, for the crash record: the title stops
//! itself where one of those it needs cannot be used, and does not say which.
//!
//! An open notes a name in fixed memory: no lock, nothing asked of the heap, one count and some forty plain stores beside
//! a call of Windows' that takes many times as long. Two at once: the second is not noted. The record reads that memory and
//! nothing else, as it is written inside an exception handler.
//!
//! The title mounts its archives one at a time and stops at the first it cannot use: one that was not opened is the cause
//! only if none was opened after it. The count both share tells, and the record says so ([`NONE_SINCE`]).
//!
//! The name is the title's own, below its drive: never the folder on this PC.

use std::fmt::Write;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::*, fence};

/// Characters kept of a name: the longest of the game's archives has 54.
const LONGEST: usize = 128;

struct Name {
    /// Odd while it is written.
    turn: AtomicU32,
    error: AtomicU32,
    /// Windows' tick count then.
    at: AtomicU64,
    /// Its place among all the notes, of both kinds.
    order: AtomicU64,
    len: AtomicU32,
    text: [AtomicU64; LONGEST / 8],
}

/// A name as it was read.
struct Kept {
    text: [u8; LONGEST],
    len: usize,
    error: u32,
    at: u64,
    order: u64,
}

impl Name {
    const fn new() -> Name {
        Name {
            turn: AtomicU32::new(0),
            error: AtomicU32::new(0),
            at: AtomicU64::new(0),
            order: AtomicU64::new(0),
            len: AtomicU32::new(0),
            text: [const { AtomicU64::new(0) }; LONGEST / 8],
        }
    }

    fn note(&self, name: impl Iterator<Item = u16>, error: u32, now: u64) {
        let turn = self.turn.load(Relaxed);
        if turn & 1 == 1 || self.turn.compare_exchange(turn, turn | 1, Acquire, Relaxed).is_err() {
            return;
        }
        fence(Release);
        let (mut word, mut len) = (0u64, 0usize);
        for c in name.take(LONGEST) {
            let c = match u8::try_from(c) {
                Ok(b'/') => b'\\',
                Ok(c @ b' '..=b'~') => c,
                _ => b'?',
            };
            word |= u64::from(c) << (len % 8 * 8);
            len += 1;
            if len.is_multiple_of(8) {
                self.text[len / 8 - 1].store(word, Relaxed);
                word = 0;
            }
        }
        if !len.is_multiple_of(8) {
            self.text[len / 8].store(word, Relaxed);
        }
        self.len.store(len as u32, Relaxed);
        self.error.store(error, Relaxed);
        self.at.store(now, Relaxed);
        self.order.store(NOTES.fetch_add(1, Relaxed) + 1, Relaxed);
        self.turn.store((turn | 1).wrapping_add(1), Release);
    }

    /// `None`: none yet, or it is being written.
    fn read(&self) -> Option<Kept> {
        let turn = self.turn.load(Acquire);
        if turn == 0 || turn & 1 == 1 {
            return None;
        }
        let mut text = [0u8; LONGEST];
        for (to, from) in text.chunks_exact_mut(8).zip(&self.text) {
            to.copy_from_slice(&from.load(Relaxed).to_le_bytes());
        }
        let len = (self.len.load(Relaxed) as usize).min(LONGEST);
        let kept = Kept { text, len, error: self.error.load(Relaxed), at: self.at.load(Relaxed), order: self.order.load(Relaxed) };
        fence(Acquire);
        (self.turn.load(Relaxed) == turn).then_some(kept)
    }

    fn said(&self, to: &mut impl Write, start: &str, now: u64, end: &str) {
        let Some(Kept { text, len, error, at, .. }) = self.read() else { return };
        let since = now.saturating_sub(at);
        let _ = write!(to, "{start}{} ", std::str::from_utf8(&text[..len]).unwrap_or("?"));
        let _ = match error {
            0 => write!(to, "("),
            2 | 3 => write!(to, "(Windows' error {error}: it is not there; "),
            5 => write!(to, "(Windows' error {error}: access denied; "),
            32 | 33 => write!(to, "(Windows' error {error}: another program holds it; "),
            _ => write!(to, "(Windows' error {error}; "),
        };
        let _ = writeln!(to, "{}.{} s before{end})", since / 1000, since % 1000 / 100);
    }

    /// Whether this was noted after the last of `other`. No, if that is just being written.
    fn after(&self, other: &Name) -> bool {
        let last = match other.read() {
            Some(kept) => kept.order,
            None if other.turn.load(Relaxed) == 0 => 0,
            None => return false,
        };
        self.read().is_some_and(|kept| kept.order > last)
    }
}

/// How many were noted, of both kinds.
static NOTES: AtomicU64 = AtomicU64::new(0);
static OPENED: Name = Name::new();
static REFUSED: Name = Name::new();

/// What the record's lines start with: the launcher reads both.
pub const OPENED_LINE: &str = "  game archive opened last: ";
pub const REFUSED_LINE: &str = "  game archive not opened: ";
/// What the second ends with if no archive was opened after that one.
pub const NONE_SINCE: &str = "; none opened since)";

fn ticks() -> u64 {
    #[cfg(windows)]
    // SAFETY: a plain call.
    unsafe {
        windows_sys::Win32::System::SystemInformation::GetTickCount64()
    }
    #[cfg(not(windows))]
    0
}

/// The archive `name` (below the title's drive) was opened.
pub fn opened(name: &[u16]) {
    OPENED.note(name.iter().copied(), 0, ticks());
}

/// The archive `name` was not: Windows' `error`.
pub fn refused(name: &[u16], error: u32) {
    REFUSED.note(name.iter().copied(), error, ticks());
}

/// Both, a line each, as far as there is one.
pub fn said(to: &mut impl Write) {
    both(to, &OPENED, &REFUSED, ticks());
}

fn both(to: &mut impl Write, opened: &Name, refused: &Name, now: u64) {
    let last = refused.after(opened);
    opened.said(to, OPENED_LINE, now, "");
    refused.said(to, REFUSED_LINE, now, if last { NONE_SINCE.trim_end_matches(')') } else { "" });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn line(n: &Name, now: u64) -> String {
        let mut s = String::new();
        n.said(&mut s, "x: ", now, "");
        s
    }

    #[test]
    fn a_name_is_kept_whole_and_the_last_one_counts() {
        let n = Name::new();
        assert_eq!(line(&n, 0), "");
        n.note(wide("pack/story000/story000.rpf").into_iter(), 32, 1_000);
        assert_eq!(line(&n, 3_450), "x: pack\\story000\\story000.rpf (Windows' error 32: another program holds it; 2.4 s before)\n");
        n.note(wide("anim.rpf").into_iter(), 0, 4_000);
        assert_eq!(line(&n, 4_000), "x: anim.rpf (0.0 s before)\n");
        for (error, words) in [(2, "2: it is not there;"), (5, "5: access denied;"), (1450, "1450;")] {
            n.note(wide("é.rpf").into_iter(), error, 0);
            assert_eq!(line(&n, 0), format!("x: ?.rpf (Windows' error {words} 0.0 s before)\n"));
        }
        // Longer than there is room for: its start.
        n.note(std::iter::repeat_n(u16::from(b'a'), 500), 0, 0);
        assert_eq!(line(&n, 0), format!("x: {} (0.0 s before)\n", "a".repeat(LONGEST)));
    }

    /// Within one tick as well: the count tells, not the clock.
    #[test]
    fn one_not_opened_is_the_last_only_if_none_was_opened_after_it() {
        let (opened, refused) = (Name::new(), Name::new());
        let said = || {
            let mut s = String::new();
            both(&mut s, &opened, &refused, 0);
            s
        };
        assert_eq!(said(), "");
        refused.note(wide("a.rpf").into_iter(), 2, 0);
        assert!(said().ends_with(&format!("{NONE_SINCE}\n")), "none opened at all: {}", said());
        opened.note(wide("b.rpf").into_iter(), 0, 0);
        assert_eq!(said(), format!("{OPENED_LINE}b.rpf (0.0 s before)\n{REFUSED_LINE}a.rpf (Windows' error 2: it is not there; 0.0 s before)\n"));
        refused.note(wide("c.rpf").into_iter(), 5, 0);
        assert!(said().ends_with(&format!("c.rpf (Windows' error 5: access denied; 0.0 s before{NONE_SINCE}\n")), "{}", said());
        // One is being noted as opened just then: nothing is claimed.
        opened.turn.fetch_add(1, Relaxed);
        assert!(!said().contains(NONE_SINCE));
    }

    /// Of two at once one is left out, and a reader never gets halves of two.
    #[test]
    fn a_name_read_while_it_is_written_is_whole_or_none() {
        let n = Name::new();
        n.turn.store(3, Relaxed);
        n.note(wide("b.rpf").into_iter(), 0, 0);
        assert!(n.read().is_none() && n.turn.load(Relaxed) == 3, "left to the one that writes");
        n.turn.store(0, Relaxed);
        std::thread::scope(|s| {
            for c in *b"abc" {
                let n = &n;
                s.spawn(move || {
                    for i in 0..20_000usize {
                        n.note(std::iter::repeat_n(u16::from(c), 1 + i % LONGEST), 0, 0);
                    }
                });
            }
            for _ in 0..50_000 {
                if let Some(Kept { text, len, .. }) = n.read() {
                    assert!(len > 0 && text[..len].iter().all(|&c| c == text[0]), "{:?}", &text[..len]);
                }
            }
        });
        assert!(n.read().is_some());
    }
}
