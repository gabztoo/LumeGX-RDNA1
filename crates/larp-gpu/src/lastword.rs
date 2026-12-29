//! Who reports the end of the host GPU, and by when.
//!
//! A card that is lost fails many threads within a few milliseconds: a list does not close, a
//! fence takes no signal, a wait ends. Each of them ends the run ([`crate::host::fail`]), and
//! before this the first one through wrote the record and ended the process, while the thread that
//! knew what ran on the card was still asking the driver. So:
//! - the first thread to find it **owns** the report ([`claim`]). The others stand where they are
//!   ([`stand`]) and add nothing. They may stand with locks held: whatever a report reads it may
//!   only try for ([`try_for`], [`try_lock`]);
//! - what the layer itself knows is put down first, before the driver is asked anything ([`keep`]):
//!   the card's marks, the lists that were on the card and their programs;
//! - the driver can keep whoever asks it about a lost card, for seconds or for good. A thread made
//!   before there was anything to report ([`start`]) ends the run after [`LIMIT`] with what was put
//!   down until then, and says what the report stood at.
//!
//! **A card nobody asks about.** With every thread of the title's in a call of the driver's no wait
//! of ours ends, and the title's watchdog is fed for a slow frame. The watcher for stalls
//! (`crate::stall`) asks from [`ASK_AFTER_MS`] on, once a second ([`ask`]), by the fences (a
//! removed device's read `u64::MAX`, which asks the driver nothing) and then by the removal's
//! reason, on a thread of its own, as the question can stand as well ([`unanswered`]).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, TryLockError};
use std::time::{Duration, Instant};

/// How long a report may take before the run is ended with what there is of it.
const LIMIT: Duration = Duration::from_secs(12);
/// How much longer the writing of a record may take, before the process is ended without it.
const WRITING: Duration = Duration::from_secs(5);
/// The most lines and characters a line that a record takes of what the layer knows.
const LINES: usize = 60;
const LINE: usize = 1_500;

/// Where the lists the card had are in the report: by the driver's object of each its submission
/// and its number there, as the lines about them say both. Read once, whoever reports, from what the
/// threads that sent and land them show; so the runtime's data, which knows a list by its object
/// alone, is told of by the same numbers.
#[derive(Clone, Default, Debug)]
pub(crate) struct Places {
    of: Vec<(usize, u64, usize)>,
    /// What could not be read, as another thread stood with its lock.
    held: Vec<&'static str>,
}

impl Places {
    /// Adds the lists that `shown` has, by `read`, if its lock can be had.
    pub(crate) fn read<T, R>(
        &mut self,
        shown: &Mutex<T>,
        what: &'static str,
        read: impl FnOnce(&T, &mut Vec<(usize, u64, usize)>) -> R,
    ) -> Option<R> {
        match try_for(shown) {
            Some(shown) => Some(read(&shown, &mut self.of)),
            None => {
                self.held.push(what);
                None
            }
        }
    }

    /// The submission of the list whose object is at `object`, and its number in it.
    pub(crate) fn of(&self, object: usize) -> Option<(u64, usize)> {
        self.of.iter().find(|p| p.0 == object).map(|p| (p.1, p.2))
    }

    /// The runtime's marks, (done, count, the list's object) each: `done/count submission:list`,
    /// with `None` for a list that is in no line of the report; and what is missing for it.
    pub(crate) fn breadcrumbs(&self, marks: &[(u32, u32, Option<usize>)]) -> String {
        let said: Vec<String> = marks
            .iter()
            .map(|&(done, count, object)| match object.and_then(|o| self.of(o)) {
                Some((submission, list)) => format!("{done}/{count} {submission}:{list}"),
                None => format!("{done}/{count} None"),
            })
            .collect();
        let mut text = format!("; breadcrumbs (done/count, submission:list) {said:?}");
        if !self.held.is_empty() {
            text.push_str(&format!(" (another thread held the lock of: {}; lists of it are None here)", self.held.join(", ")));
        }
        text
    }
}

/// A report under way.
struct Report {
    owner: AtomicU32,
    /// The record is being written: by the owner, or by the thread that ends a report at its limit.
    written: AtomicBool,
    known: Mutex<Known>,
    begun: Condvar,
}

struct Known {
    until: Option<Instant>,
    /// What the record says first; the lines after it; what the report is at.
    head: String,
    lines: Vec<String>,
    places: Places,
    at: &'static str,
    code: u32,
}

/// What a thread that found the failure is to do.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Claim {
    /// It reports.
    Mine,
    /// Another thread does.
    Others,
    /// It does already, and failed at that: the run ends with what there is.
    Again,
}

impl Report {
    const fn new() -> Report {
        Report {
            owner: AtomicU32::new(0),
            written: AtomicBool::new(false),
            known: Mutex::new(Known { until: None, head: String::new(), lines: Vec::new(), places: Places { of: Vec::new(), held: Vec::new() }, at: "its begin", code: 0 }),
            begun: Condvar::new(),
        }
    }

    /// (Held for a few moves of strings only.)
    fn known(&self) -> MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn claim(&self, thread: u32, what: &str, code: u32, now: Instant) -> Claim {
        match self.owner.compare_exchange(0, thread, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => {
                let mut k = self.known();
                k.until = Some(now + LIMIT);
                k.head = what.to_owned();
                k.code = code;
                drop(k);
                self.begun.notify_all();
                Claim::Mine
            }
            Err(owner) if owner == thread => Claim::Again,
            Err(_) => Claim::Others,
        }
    }

    /// Whether the caller writes the record: one thread does.
    fn writes(&self) -> bool {
        !self.written.swap(true, Ordering::AcqRel)
    }

    /// The record with what there is at the limit.
    fn cut(&self) -> (String, u32) {
        let k = self.known();
        let head = format!(
            "{}; this report did not end in {} s and is cut off here (it stood at {})",
            k.head,
            LIMIT.as_secs(),
            k.at
        );
        (record(&head, &k.lines), k.code)
    }

    /// The record as it stands: its first line is the whole one's.
    fn so_far(&self) -> String {
        let k = self.known();
        format!("{}\n  (written ahead: this report had come to {})", record(&k.head, &k.lines), k.at)
    }

    /// Until the limit of the report under way, which may move meanwhile.
    fn wait_limit(&self) {
        let mut k = self.known();
        loop {
            let left = k.until.map(|u| u.saturating_duration_since(Instant::now()));
            k = match left {
                None => self.begun.wait(k).unwrap_or_else(|e| e.into_inner()),
                Some(Duration::ZERO) => return,
                Some(left) => self.begun.wait_timeout(k, left).unwrap_or_else(|e| e.into_inner()).0,
            };
        }
    }
}

/// The record's text: what failed on its first line, by which the launcher and the tools know it,
/// then what the layer knows, a line each.
fn record(head: &str, lines: &[String]) -> String {
    let mut text = head.to_owned();
    for line in lines.iter().take(LINES) {
        text.push_str("\n  ");
        text.extend(line.chars().take(LINE));
    }
    if lines.len() > LINES {
        text.push_str(&format!("\n  ({} more lines are in the play log)", lines.len() - LINES));
    }
    text
}

/// What failed, by the thread that met it first: a card that is lost is said before what the
/// thread was at, which is most often a mere effect of it.
pub(crate) fn headline(what: &str, lost: bool, thread: u32, name: &str) -> String {
    if !lost || what.starts_with("host GPU device removed") {
        return what.to_owned();
    }
    format!("host GPU device removed, first met by thread {thread} \"{name}\", where {what}")
}

static REPORT: Report = Report::new();

/// This thread found that the host GPU failed: whether it reports.
pub(crate) fn claim(what: &str, code: u32) -> Claim {
    REPORT.claim(crate::host::thread_id(), what, code, Instant::now())
}

/// What the layer knows without the driver, for the record.
pub(crate) fn keep(lines: Vec<String>, places: Places) {
    let mut k = REPORT.known();
    (k.lines, k.places) = (lines, places);
}

/// A line of the record before those of [`keep`].
pub(crate) fn add_first(line: String) {
    REPORT.known().lines.insert(0, line);
}

/// Where the card's lists are in the report under way.
pub(crate) fn places() -> Places {
    REPORT.known().places.clone()
}

/// What the record says first from now on, and the code the process ends with.
pub(crate) fn head(text: &str, code: u32) {
    let mut k = REPORT.known();
    (k.head, k.code) = (text.to_owned(), code);
}

/// What the report is at from now on.
pub(crate) fn at(what: &'static str) {
    REPORT.known().at = what;
}

/// The record with what there is so far goes to the disk, in the place of an earlier one; the whole one takes its place.
pub(crate) fn ahead() {
    if REPORT.written.load(Ordering::Acquire) {
        return;
    }
    let text = REPORT.so_far();
    crate::host::keep_ahead(&text);
}

/// The report waits for something that takes up to `more`.
pub(crate) fn allow(more: Duration) {
    if let Some(until) = &mut REPORT.known().until {
        *until += more;
    }
    REPORT.begun.notify_all();
}

/// The report is whole: its record is written and the process ends.
pub(crate) fn finish(lost: bool) -> ! {
    at("the writing of the record");
    if !REPORT.writes() {
        stand();
    }
    let (text, code) = {
        let k = REPORT.known();
        // (What was on the card is no news of a failure without a loss.)
        (record(&k.head, if lost { &k.lines } else { &[] }), k.code)
    };
    crate::host::end_with(&text, code)
}

/// Ends the run with what there is of the report, if nobody does.
pub(crate) fn finish_cut() -> ! {
    if !REPORT.writes() {
        stand();
    }
    let (text, code) = REPORT.cut();
    crate::host::end_with(&text, code)
}

/// Another thread reports: this one goes no further. It ends the process itself where neither the
/// report nor the thread that is to end it at its limit does.
pub(crate) fn stand() -> ! {
    REPORT.wait_limit();
    std::thread::sleep(2 * WRITING);
    kill(REPORT.known().code)
}

fn kill(code: u32) -> ! {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
    // SAFETY: ends our own process.
    unsafe { TerminateProcess(GetCurrentProcess(), code) };
    std::process::abort()
}

/// The host device is made: the thread that ends a report at its limit, once. (Not at the failure:
/// a thread may not be had then.)
pub(crate) fn start(device: &windows::Win32::Graphics::Direct3D12::ID3D12Device) {
    let ends = || {
        larp_core::stack::commit();
        REPORT.wait_limit();
        if REPORT.writes() {
            let (text, code) = REPORT.cut();
            // (Should the writing stand as well, a thread in `stand` ends the process; where there is none:)
            let _ = std::thread::Builder::new().spawn(move || {
                std::thread::sleep(WRITING);
                kill(code)
            });
            crate::host::end_with(&text, code)
        }
        std::thread::sleep(WRITING);
        kill(REPORT.known().code)
    };
    if let Err(e) = std::thread::Builder::new().name("larp-last-word".into()).spawn(ends) {
        tracing::warn!(error = %e, "a lost card's report: no thread to end one that hangs");
    }
    remove_for_test(device);
}

/// `LARP_TEST_REMOVE_DEVICE` (seconds), for tests of the report: the device is removed that long
/// after it was made.
fn remove_for_test(device: &windows::Win32::Graphics::Direct3D12::ID3D12Device) {
    use windows::Win32::Graphics::Direct3D12::ID3D12Device5;
    use windows::core::Interface;
    let Some(s) = std::env::var("LARP_TEST_REMOVE_DEVICE").ok().and_then(|v| v.trim().parse::<u64>().ok()) else { return };
    let Ok(device) = device.cast::<ID3D12Device5>() else { return };
    struct Removed(ID3D12Device5);
    // SAFETY: a device is used by any thread.
    unsafe impl Send for Removed {}
    impl Removed {
        fn now(self) {
            // SAFETY: a plain call on a live device.
            unsafe { self.0.RemoveDevice() };
        }
    }
    let device = Removed(device);
    let _ = std::thread::Builder::new().name("larp-test-remove".into()).spawn(move || {
        std::thread::sleep(Duration::from_secs(s));
        tracing::warn!("test: the host device is removed now (LARP_TEST_REMOVE_DEVICE)");
        device.now();
    });
}

/// `m`, for a report: a thread that stands may have it for good.
pub(crate) fn try_for<T>(m: &Mutex<T>) -> Option<MutexGuard<'_, T>> {
    for wait in [0, 1, 5, 20, 50] {
        std::thread::sleep(Duration::from_millis(wait));
        if let Some(guard) = try_lock(m) {
            return Some(guard);
        }
    }
    None
}

/// `m` if nobody has it now.
pub(crate) fn try_lock<T>(m: &Mutex<T>) -> Option<MutexGuard<'_, T>> {
    match m.try_lock() {
        Ok(guard) => Some(guard),
        Err(TryLockError::Poisoned(e)) => Some(e.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

/// How long no frame begins before the card is asked about.
pub(crate) const ASK_AFTER_MS: u64 = 5_000;
/// A question that stands for this long: nothing speaks for a slow frame any more.
const UNANSWERED_MS: u64 = 10_000;

/// When the question under way was put ([`crate::host::now_us`], in ms, from 1); 0: none is.
static ASKED: AtomicU64 = AtomicU64::new(0);

/// Whether a question put at `asked` stands at `now` for so long that it counts as one the driver
/// does not answer.
fn stands(asked: u64, now: u64) -> bool {
    asked != 0 && now.saturating_sub(asked) >= UNANSWERED_MS
}

fn now_ms() -> u64 {
    crate::host::now_us() / 1_000 + 1
}

/// Whether the driver leaves the question whether the card is lost without an answer.
pub(crate) fn unanswered() -> bool {
    stands(ASKED.load(Ordering::Relaxed), now_ms())
}

/// When a stall is `quiet_ms` old: whether the card is asked about, once a second.
pub(crate) fn asks(quiet_ms: u64, last_ms: &mut u64) -> bool {
    if quiet_ms < ASK_AFTER_MS {
        *last_ms = 0;
        return false;
    }
    let due = *last_ms == 0 || quiet_ms >= *last_ms + 1_000;
    if due {
        *last_ms = quiet_ms;
    }
    due
}

/// Asks whether the card is lost, on a thread of its own, and ends the run if so. No frame has
/// begun for `quiet_ms`.
pub(crate) fn ask(quiet_ms: u64) {
    static ASKS: OnceLock<Option<std::sync::mpsc::SyncSender<u64>>> = OnceLock::new();
    // (Nothing to ask while the device is being made.)
    if !crate::host::is_made() {
        return;
    }
    let asks = ASKS.get_or_init(|| {
        let (to, from) = std::sync::mpsc::sync_channel::<u64>(1);
        let asks = move || {
            larp_core::stack::commit();
            for quiet_ms in from {
                ASKED.store(now_ms(), Ordering::Relaxed);
                let lost = crate::host::is_lost();
                ASKED.store(0, Ordering::Relaxed);
                if lost {
                    crate::host::fail(format_args!("no frame had begun for {:.1} s", quiet_ms as f64 / 1e3));
                }
            }
        };
        std::thread::Builder::new().name("larp-card-asked".into()).spawn(asks).ok().map(|_| to)
    });
    if let Some(asks) = asks {
        // (Full: the question before it stands.)
        let _ = asks.try_send(quiet_ms);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn the_first_thread_reports_and_one_record_is_written() {
        let report = Arc::new(Report::new());
        let threads: Vec<_> = (1..=8u32)
            .map(|n| {
                let report = report.clone();
                std::thread::spawn(move || {
                    let mine = report.claim(n, &format!("thread {n}"), n, Instant::now()) == Claim::Mine;
                    (n, mine, report.writes())
                })
            })
            .collect();
        let done: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        let mine: Vec<u32> = done.iter().filter(|d| d.1).map(|d| d.0).collect();
        assert_eq!(mine.len(), 1);
        assert_eq!(done.iter().filter(|d| d.2).count(), 1);
        assert_eq!(report.known().head, format!("thread {}", mine[0]), "the others add nothing");
        assert_eq!(report.claim(mine[0], "again", 0, Instant::now()), Claim::Again);
        assert_eq!(report.claim(99, "late", 0, Instant::now()), Claim::Others);
    }

    /// The thread that presents, with the presenter in its hand, and a submission find the loss at
    /// once: one record, by whichever came first, and neither waits for the other.
    #[test]
    fn a_present_and_a_submission_that_meet_the_loss_give_one_record() {
        for _ in 0..64 {
            let (report, presenter, go) = (Report::new(), Mutex::new(()), std::sync::Barrier::new(2));
            let says = |n: u32, what: &str| {
                go.wait();
                let mine = report.claim(n, what, 0x887A_0005, Instant::now()) == Claim::Mine;
                (mine, mine && report.writes())
            };
            let begun = Instant::now();
            let done = std::thread::scope(|s| {
                let presents = s.spawn(|| {
                    let _held = presenter.lock().unwrap();
                    says(1, "the swap chain's Present said 0x887a0005")
                });
                let submits = s.spawn(|| says(2, "host GPU device removed after a submission of 3 lists"));
                [presents.join().unwrap(), submits.join().unwrap()]
            });
            assert!(begun.elapsed() < Duration::from_secs(2));
            assert_eq!(done.iter().filter(|d| d.0).count(), 1);
            assert_eq!(done.iter().filter(|d| d.1).count(), 1);
            let present = done[0].0;
            assert_eq!(report.known().head.starts_with("the swap chain's Present"), present, "the first one's words");
        }
        let said = headline("the swap chain's Present said 0x887a0005", true, 7, "render");
        assert_eq!(said, "host GPU device removed, first met by thread 7 \"render\", where the swap chain's Present said 0x887a0005");
    }

    /// The owner hangs in the driver: the record has what was known before, and where it stood.
    #[test]
    fn a_report_that_hangs_is_cut_with_what_was_known() {
        let report = Report::new();
        assert_eq!(report.claim(1, "a host command list did not close (0x887A0005)", 0x887A_0005, Instant::now()), Claim::Mine);
        {
            let mut k = report.known();
            k.lines = vec!["card marks: compute queue: 2 lists sent and not finished, 1 of them begun".into()];
            k.at = "the driver's reason";
        }
        let (text, code) = report.cut();
        assert_eq!(code, 0x887A_0005);
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].starts_with("a host command list did not close"), "{text}");
        assert!(lines[0].ends_with("(it stood at the driver's reason)"), "{text}");
        assert!(lines[1].starts_with("  card marks: compute queue"), "{text}");
    }

    /// The thread that lands the lists stands in the driver; another finds the loss and names them.
    #[test]
    fn a_loss_found_by_another_thread_has_the_lists_of_its_breadcrumbs() {
        // (Object, submission, list, program.)
        type Lists = Vec<(usize, u64, usize, &'static str)>;
        static LANDING: Mutex<Lists> = Mutex::new(Vec::new());
        let what = "landing at the removal";
        let lands = std::thread::spawn(|| {
            *LANDING.lock().unwrap() = vec![(0xA0, 5121, 0, "0a5ecfee6b79e13b"), (0xB0, 5121, 1, "5cf00dc39042edaf"), (0xC0, 5122, 0, "-")];
        });
        lands.join().unwrap();
        let finds = |held: bool| {
            let mut places = Places::default();
            let _stuck = held.then(|| LANDING.lock().unwrap());
            std::thread::scope(|s| {
                s.spawn(|| {
                    let lines = places.read(&LANDING, what, |lists, of| {
                        of.extend(lists.iter().map(|l| (l.0, l.1, l.2)));
                        lists
                            .iter()
                            .map(|l| format!("{what}, submission {} (compute queue, fence 9), list {} (1 of 2 as they run): pipelines {{\"{}\"}}", l.1, l.2, l.3))
                            .collect::<Vec<_>>()
                    });
                    let marks = [(7, 7, Some(0xA0)), (3, 9, Some(0xB0)), (0, 4, Some(0xC0)), (2, 2, Some(0xD0)), (1, 1, None)];
                    let what = headline("a fence could not be signalled", true, 81, "title");
                    record(&format!("larp: host GPU failure: {what}{}", places.breadcrumbs(&marks)), &lines.unwrap_or_default())
                })
                .join()
                .unwrap()
            })
        };
        let text = finds(false);
        println!("{text}");
        assert!(text.contains(r#"["7/7 5121:0", "3/9 5121:1", "0/4 5122:0", "2/2 None", "1/1 None"]"#), "{text}");
        assert!(text.contains("submission 5121 (compute queue, fence 9), list 1 "), "{text}");
        let begun = Instant::now();
        let text = finds(true);
        assert!(begun.elapsed() < Duration::from_secs(2), "it waits for nobody");
        assert!(text.contains(r#""3/9 None""#) && text.contains("held the lock of: landing at the removal"), "{text}");
    }

    #[test]
    fn the_limit_is_waited_for_from_the_claim_on() {
        let report = Arc::new(Report::new());
        let waits = {
            let report = report.clone();
            std::thread::spawn(move || {
                report.wait_limit();
                Instant::now()
            })
        };
        // Claimed as if all but 0.2 s of the limit were over.
        std::thread::sleep(Duration::from_millis(50));
        let begun = Instant::now();
        let Some(past) = begun.checked_sub(LIMIT - Duration::from_millis(200)) else { return };
        report.claim(1, "x", 0, past);
        let ended = waits.join().unwrap();
        assert!(ended >= begun + Duration::from_millis(190), "{:?}", ended - begun);
    }

    #[test]
    fn the_loss_is_said_before_its_effect() {
        let said = headline("a host command list did not reset (0x887A0005)", true, 7, "render");
        assert_eq!(said, "host GPU device removed, first met by thread 7 \"render\", where a host command list did not reset (0x887A0005)");
        let own = "host GPU device removed after 3 submissions sent ahead of 9 lists";
        assert_eq!(headline(own, true, 7, "relay"), own);
        assert_eq!(headline("no memory", false, 7, "x"), "no memory");
    }

    #[test]
    fn a_record_is_bounded() {
        let lines: Vec<String> = (0..100).map(|n| format!("{n}{}", "x".repeat(5_000))).collect();
        let text = record("head", &lines);
        assert_eq!(text.lines().count(), 1 + LINES + 1);
        assert!(text.len() < (LINES + 2) * (LINE + 80));
        assert_eq!(record("head", &[]), "head");
    }

    #[test]
    fn the_card_is_asked_about_once_a_second_from_five_on() {
        let mut last = 0;
        let asked: Vec<u64> = (0..80).map(|n| n * 100).filter(|&ms| asks(ms, &mut last)).collect();
        assert_eq!(asked, [5_000, 6_000, 7_000]);
        assert!(!asks(100, &mut last));
        assert!(asks(5_000, &mut last), "the next stall anew");
    }

    #[test]
    fn a_question_without_an_answer_feeds_no_longer() {
        assert!(!stands(0, 99_000), "none is put");
        assert!(!stands(1_000, 10_900));
        assert!(stands(1_000, 11_000));
    }

    #[test]
    fn a_lock_that_stays_taken_does_not_hold_a_report() {
        let m = Mutex::new(1);
        let held = m.lock().unwrap();
        let begun = Instant::now();
        assert!(try_for(&m).is_none());
        assert!(begun.elapsed() < Duration::from_secs(2));
        drop(held);
        assert_eq!(try_for(&m).map(|g| *g), Some(1));
    }
}
