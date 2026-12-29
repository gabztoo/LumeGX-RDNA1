//! Where the card stands while no frame begins, for the report of a card lost a while later
//! (`LARP_LOST_LOOK=1`).
//!
//! A report tells the card's marks ([`crate::cardmarks`]) as they are once the device is gone, 5 to
//! 20 s after the last frame. That does not say whether the card stood at that place all the while (a
//! hang there) or came to it later, nor whether the queue ran work at all: every fence of a lost
//! device reads as reached, so a queue that waited for one looks the same as one that hung. So the
//! stall watcher looks 0.3, 1, 2 and 5 s into a stall and keeps what it saw. The report has it; the
//! log has it by itself only for a stall of 5 s. Nothing is done while frames go on.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// `LARP_LOST_LOOK=1`: the looks, and the programs of a batch of mesh records named in the marks
/// ([`crate::cardmarks::Marks::within`]).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_LOST_LOOK").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!("lost card: the report tells where the card stood from 0.3 s into the stall, and the programs of a batch (LARP_LOST_LOOK=1)");
        }
        on
    })
}

/// How long no frame has begun at each look, in ms.
const AT_MS: [u64; 4] = [300, 1_000, 2_000, 5_000];
/// How long the looks of a stall that ended are kept: the title may begin one more frame before the
/// loss that stopped the last one is noticed.
const KEPT: Duration = Duration::from_secs(2);
/// Lines of the marks a look keeps.
const MOST: usize = 3;

/// The looks into the stall under way, or the last one.
#[derive(Default)]
struct Looks {
    taken: usize,
    /// How long the stall had lasted, and what was seen.
    seen: Vec<(u64, Vec<String>)>,
    /// When a frame began after them.
    ended: Option<Instant>,
}

impl Looks {
    /// `quiet_ms` into a stall, at `now`: whether it is time for a look. A stall younger than the
    /// first look is a new one: the one before has ended, and its looks go at the first look into this.
    fn due(&mut self, quiet_ms: u64, now: Instant) -> bool {
        if quiet_ms < AT_MS[0] {
            if self.taken != 0 {
                self.ended.get_or_insert(now);
            }
            return false;
        }
        if self.ended.is_some() {
            *self = Looks::default();
        }
        let passed = AT_MS.iter().filter(|&&at| at <= quiet_ms).count();
        let due = passed > self.taken;
        self.taken = self.taken.max(passed);
        due
    }

    /// What a report at `now` says of them: nothing [`KEPT`] after the stall ended.
    fn said(&self, now: Instant) -> Vec<String> {
        let ended = self.ended.map(|at| now.saturating_duration_since(at));
        if self.seen.is_empty() || ended.is_some_and(|ago| ago > KEPT) {
            return Vec::new();
        }
        let mut lines = Vec::new();
        let mut before: Option<&Vec<String>> = None;
        for (ms, seen) in &self.seen {
            if before == Some(seen) {
                lines.push(format!("look {ms} ms after the last frame: the card stood where it did at the look before"));
            } else {
                // (One line a look: a crash record takes 60 in all.)
                lines.push(format!("look {ms} ms after the last frame: {}", seen.join("; ")));
            }
            before = Some(seen);
        }
        if let Some(ago) = ended {
            lines.push(format!("looks: that stall ended {} ms before this report, a frame began then", ago.as_millis()));
        }
        lines
    }
}

static LOOKS: Mutex<Looks> = Mutex::new(Looks { taken: 0, seen: Vec::new(), ended: None });

/// The stall watcher's: no frame has begun for `quiet_ms`.
pub(crate) fn look(quiet_ms: u64) {
    if !on() {
        return;
    }
    {
        let mut looks = LOOKS.lock().unwrap_or_else(|e| e.into_inner());
        if !looks.due(quiet_ms, Instant::now()) {
            return;
        }
    }
    let Some(host) = crate::host::host() else { return };
    // (The waits first: a crash record cuts a long line, and they are short.)
    let mut seen = host.waits_said();
    let marks = crate::cardmarks::said();
    seen.extend(marks.iter().filter(|l| !crate::cardmarks::goes_on(l)).take(MOST).map(|l| brief(l)));
    // (Logged with the lock let go: a report that finds it held has no looks.)
    let lines = {
        let mut looks = LOOKS.lock().unwrap_or_else(|e| e.into_inner());
        looks.seen.push((quiet_ms, seen));
        if quiet_ms >= AT_MS[AT_MS.len() - 1] { looks.said(Instant::now()) } else { Vec::new() }
    };
    for line in lines {
        tracing::warn!("{line}");
    }
}

/// A line of the marks without the programs of a batch, which the marks of the end name.
fn brief(line: &str) -> String {
    let line = line.strip_prefix("card marks: ").unwrap_or(line);
    let mut text = String::new();
    let mut rest = line;
    while let Some(at) = rest.find(crate::cardmarks::PROGRAMS) {
        text.push_str(&rest[..at]);
        rest = rest[at..].find(']').map_or("", |end| &rest[at + end + 1..]);
    }
    text + rest
}

/// The looks into the stall the card was lost in, for the report. Empty: there was no stall before it.
pub(crate) fn said() -> Vec<String> {
    if !on() {
        return Vec::new();
    }
    // (A report must not wait for a thread that stopped with a lock; this one is held for a moment.)
    for _ in 0..20 {
        match LOOKS.try_lock() {
            Ok(looks) => return looks.said(Instant::now()),
            Err(std::sync::TryLockError::Poisoned(looks)) => return looks.into_inner().said(Instant::now()),
            Err(std::sync::TryLockError::WouldBlock) => std::thread::sleep(std::time::Duration::from_millis(1)),
        }
    }
    vec!["looks: held by another thread".to_owned()]
}

/// What a queue told to wait for `value` of a fence at `reached` does, by name.
pub(crate) fn wait_said(queue: &str, of: &str, value: u64, reached: u64) -> String {
    match (value, reached) {
        // (Every fence of a lost device.)
        (_, u64::MAX) => format!("{queue} queue: the device was gone at this look"),
        (0, _) => format!("{queue} queue: never told to wait for {of}"),
        (v, r) if r >= v => format!("{queue} queue: its last wait for {of} is over ({v}, reached {r})"),
        (v, r) => format!("{queue} queue: may stand at a wait for {of} ({v}, reached {r})"),
    }
}

/// How far the copy queue came: the last value of its fence `sent`, the one `reached`, whether lists were sent
/// behind the last signal, and its `lists` not finished ([`crate::cardmarks::first_copies`]).
pub(crate) fn copies_said(sent: u64, reached: u64, more: bool, lists: Option<(usize, Option<(u64, bool)>)>) -> String {
    let lists = match lists {
        None => "its lists have no marks".to_owned(),
        Some((_, None)) => "no list of it unfinished".to_owned(),
        Some((n, Some((submission, begun)))) => {
            format!("{n} lists unfinished, the first of submission {submission}, {}", if begun { "begun" } else { "not begun" })
        }
    };
    let done = match reached {
        u64::MAX => "the device was gone at this look".to_owned(),
        r => format!("signal {r} of {sent} reached"),
    };
    format!("copy queue: {done}{}; {lists}", if more { ", lists sent behind the last" } else { "" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stall_is_looked_at_four_times_and_a_new_one_starts_again() {
        let mut looks = Looks::default();
        let mut due = |ms| looks.due(ms, Instant::now());
        let at: Vec<u64> = (0..80).map(|n| n * 100).filter(|&ms| due(ms)).collect();
        assert_eq!(at, AT_MS);
        assert!(!due(100) && due(400) && !due(500));
        // A look that came late counts for those it missed.
        assert!(due(2_100) && !due(2_200) && due(5_000));
    }

    #[test]
    fn a_stalls_looks_outlive_one_more_frame_and_no_more() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut looks = Looks::default();
        assert!(looks.due(300, at(300)));
        looks.seen.push((300, vec!["a".to_owned()]));
        assert_eq!(looks.said(at(400)), ["look 300 ms after the last frame: a"]);
        // Frames go on from 500 ms: the end is the first of them.
        assert!(!looks.due(0, at(500)) && !looks.due(100, at(600)) && !looks.due(0, at(700)));
        let said = looks.said(at(1_500));
        assert!(said.len() == 2 && said[1].contains("ended 1000 ms before"), "{said:?}");
        assert!(looks.said(at(2_501)).is_empty());
        // The next stall's first look puts an end to them, and it is under way.
        assert!(looks.due(300, at(900)) && looks.seen.is_empty() && looks.ended.is_none());
        // With none taken there is nothing to end.
        let mut none = Looks::default();
        assert!(!none.due(0, at(0)) && none.ended.is_none() && none.said(at(1)).is_empty());
    }

    #[test]
    fn a_card_that_stands_still_is_said_so() {
        let at = |s: &str| vec![s.to_owned()];
        let looks = Looks { taken: 3, seen: vec![(300, at("a")), (1_000, at("a")), (2_000, at("b"))], ended: None };
        let lines = looks.said(Instant::now());
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines[0].ends_with("frame: a") && lines[1].contains("the look before") && lines[2].ends_with("frame: b"), "{lines:?}");
    }

    #[test]
    fn a_look_is_one_line_without_a_batchs_programs() {
        let line = format!("card marks: graphics queue, list 1: not finished: batch, draws{}64 in turn: a+b; c] | mesh d", crate::cardmarks::PROGRAMS);
        assert_eq!(brief(&line), "graphics queue, list 1: not finished: batch, draws | mesh d");
        let looks = Looks { taken: 1, seen: vec![(300, vec!["a".into(), "b".into()])], ended: None };
        assert_eq!(looks.said(Instant::now()), ["look 300 ms after the last frame: a; b"]);
    }

    #[test]
    fn the_copy_queue_says_how_far_it_came() {
        let said = copies_said(9, 7, true, Some((3, Some((41, false)))));
        assert_eq!(said, "copy queue: signal 7 of 9 reached, lists sent behind the last; 3 lists unfinished, the first of submission 41, not begun");
        assert_eq!(copies_said(9, 9, false, Some((0, None))), "copy queue: signal 9 of 9 reached; no list of it unfinished");
        assert!(copies_said(9, u64::MAX, false, None).contains("gone"));
    }

    #[test]
    fn a_wait_that_is_not_over_is_told_from_one_that_is() {
        assert!(wait_said("graphics", "the copy queue", 9, 8).contains("may stand at a wait"));
        assert!(wait_said("graphics", "the copy queue", 9, 9).contains("is over"));
        assert!(wait_said("graphics", "the copy queue", 0, 9).contains("never"));
        assert!(wait_said("graphics", "the copy queue", 9, u64::MAX).contains("gone"));
    }
}
