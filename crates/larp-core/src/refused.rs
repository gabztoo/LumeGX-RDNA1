//! Memory Windows refused, for the crash record: what comes of it ends the game
//! with an address that says nothing of memory. Of pages it did not commit
//! again ([`note`]), and of any memory shortly before the end ([`memory`]).
//! Written inside an exception handler, so plain numbers without a lock.

use std::fmt::Write;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};

static TIMES: AtomicU64 = AtomicU64::new(0);
static AT: AtomicUsize = AtomicUsize::new(0);
static ERROR: AtomicU32 = AtomicU32::new(0);
static LEFT_MB: AtomicU64 = AtomicU64::new(0);

/// The page at `at` stays uncommitted: Windows' `error`, with `left` bytes of
/// commit left. How many there were with it.
pub fn note(at: usize, error: u32, left: u64) -> u64 {
    memory(0, left);
    AT.store(at, Relaxed);
    ERROR.store(error, Relaxed);
    LEFT_MB.store(left >> 20, Relaxed);
    TIMES.fetch_add(1, Relaxed) + 1
}

/// The line of a crash record; nothing where none was refused.
pub fn line() -> String {
    said(TIMES.load(Relaxed), AT.load(Relaxed), ERROR.load(Relaxed), LEFT_MB.load(Relaxed))
}

/// When Windows last refused memory for want of commit (its tick count, never 0; 0: not yet), and the
/// commit left then.
static MEMORY_AT: AtomicU64 = AtomicU64::new(0);
static MEMORY_LEFT_MB: AtomicU64 = AtomicU64::new(0);

/// The most commit left over an ask at which its refusal is put down to the commit, and not to the
/// card's memory: drivers commit more than they are asked for.
const OVER: u64 = 256 << 20;
/// A record names a refusal this soon before it (ms) in any case,
const AT_ONCE: u64 = 2_000;
/// and one as long before as this only if still under [`STILL_SHORT`] is left. The title's own watchdog
/// takes some 30 s to end a game that stands still for want of memory. One that the game got over is
/// not named for a later crash of another cause.
const SHORTLY: u64 = 60_000;
const STILL_SHORT: u64 = 1 << 30;

/// What a record's line about it starts with: the launcher tells the player by it, and by [`MEMORY_LIMIT`]
/// and the number behind that.
pub const MEMORY_LINE: &str = "  Windows was out of memory: ";
pub const MEMORY_LIMIT: &str = "of a limit of ";

/// `size` bytes were refused with `left` bytes of commit left. Allocates nothing.
pub fn memory(size: u64, left: u64) {
    if left < size.saturating_add(OVER) {
        MEMORY_LEFT_MB.store(left >> 20, Relaxed);
        MEMORY_AT.store(ticks().max(1), Relaxed);
    }
}

#[cfg(windows)]
fn ticks() -> u64 {
    // SAFETY: a plain call.
    unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() }
}

#[cfg(not(windows))]
fn ticks() -> u64 {
    0
}

/// The commit left and its limit, in bytes; none where Windows does not say, or under Wine, whose figures
/// are not Windows'.
#[cfg(windows)]
fn commit() -> Option<[u64; 2]> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    if crate::wine::on_wine() {
        return None;
    }
    // SAFETY: plain data the call fills in.
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: a sized structure.
    let read = unsafe { GlobalMemoryStatusEx(&mut m) } != 0;
    read.then_some([m.ullAvailPageFile, m.ullTotalPageFile])
}

#[cfg(not(windows))]
fn commit() -> Option<[u64; 2]> {
    None
}

/// Whether a refusal `since` ms ago is named with `left` bytes of commit left now.
fn is_named(since: u64, left: u64) -> bool {
    since <= AT_ONCE || since <= SHORTLY && left < STILL_SHORT
}

/// A line made in place: nothing is asked of the heap in a crash for want of memory.
pub struct Line {
    text: [u8; 224],
    len: usize,
}

impl Line {
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.text[..self.len]).unwrap_or("")
    }
}

impl Write for Line {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let to = self.text.get_mut(self.len..self.len + s.len()).ok_or(std::fmt::Error)?;
        to.copy_from_slice(s.as_bytes());
        self.len += s.len();
        Ok(())
    }
}

/// The line of a crash record where Windows refused memory shortly before; else empty.
pub fn memory_line() -> Line {
    let at = MEMORY_AT.load(Relaxed);
    if at == 0 {
        return Line { text: [0; 224], len: 0 };
    }
    let now = commit();
    memory_said(now, ticks().saturating_sub(at), MEMORY_LEFT_MB.load(Relaxed))
}

/// `now`: the commit left and the limit, in bytes.
fn memory_said(now: Option<[u64; 2]>, since: u64, left_mb: u64) -> Line {
    let mut line = Line { text: [0; 224], len: 0 };
    if let Some([left, limit]) = now
        && is_named(since, left)
    {
        let _ = writeln!(
            line,
            "{MEMORY_LINE}it refused some {}.{} s before, with {left_mb} MB of commit left; now {} MB {MEMORY_LIMIT}{} MB (RAM and page file)",
            since / 1000,
            since % 1000 / 100,
            left >> 20,
            limit >> 20
        );
    }
    line
}

fn said(times: u64, at: usize, error: u32, left_mb: u64) -> String {
    if times == 0 {
        return String::new();
    }
    format!(
        "  out of memory: Windows refused {times} times to commit a page of emptied texture memory again \
         (LARP_ARENA_DECOMMIT), the last at {at:#x} (error {error}, {left_mb} MB of commit left)\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_refused_shortly_before_is_named_and_one_got_over_is_not() {
        const MB: u64 = 1 << 20;
        let said = |since, left| memory_said(Some([left, 16_306 * MB]), since, 7).as_str().to_owned();
        // A player's run: refused 41.4 s before the title's watchdog ended it, still short.
        assert_eq!(
            said(41_400, 89 * MB),
            "  Windows was out of memory: it refused some 41.4 s before, with 7 MB of commit left; now 89 MB of a limit of 16306 MB (RAM and page file)\n"
        );
        // At once, whatever is left by now; then only while it is short; then no more.
        assert!(!said(300, 9_000 * MB).is_empty());
        assert_eq!(said(10_000, 9_000 * MB), "", "got over");
        assert!(!said(60_000, 1_000 * MB).is_empty());
        assert_eq!(said(60_001, 0), "", "long ago");
        assert_eq!(memory_said(None, 0, 0).as_str(), "", "nothing read");
        // The largest numbers have room.
        assert!(memory_said(Some([0, u64::MAX]), SHORTLY, u64::MAX >> 20).as_str().ends_with(" MB (RAM and page file)\n"));
    }

    /// Alone in using the counts of the process: one test, in this order.
    #[cfg(windows)]
    #[test]
    fn a_refusal_with_commit_enough_left_is_the_cards() {
        const GIB: u64 = 1 << 30;
        assert_eq!(memory_line().as_str(), "");
        memory(64 << 20, GIB);
        assert_eq!(memory_line().as_str(), "", "the card's memory");
        memory(GIB, GIB);
        let line = memory_line();
        assert!(line.as_str().starts_with(MEMORY_LINE) && line.as_str().contains("1024 MB of commit left; now "), "{}", line.as_str());
        assert!(line.as_str().split_once(MEMORY_LIMIT).is_some_and(|(_, l)| l.split(' ').next().unwrap().parse::<u64>().unwrap() > 0));
    }

    #[test]
    fn a_record_names_the_page_and_the_error() {
        assert_eq!(super::said(0, 0, 0, 0), "");
        let line = super::said(2, 0x1234000, 1455, 12);
        assert!(line.contains("2 times") && line.contains("0x1234000 (error 1455, 12 MB"), "{line}");
        assert!(line.starts_with("  ") && line.ends_with(")\n"));
    }
}
