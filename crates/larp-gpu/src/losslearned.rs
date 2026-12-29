//! A switch made for one place where cards are lost turns itself on after losses there, on that PC
//! alone (`LARP_LOSS_LEARNED=0`: never). A guard for every card would cost every card; the players
//! cannot be asked to try switches.
//!
//! | Place, by the card's marks ([`crate::cardmarks::place`]) | On after | Switches |
//! |---|---|---|
//! | nothing begun, the copy queue's list the first in line | one loss up to [`EARLY_S`] into the world, else two in a row | `LARP_COPY_ON_GRAPHICS` |
//! | the works around the distant windows' draw (not RX 5000: on there from the start) | two in a row | `LARP_WINDOWS_BOUND` |
//! | a draw of the tiled light (RX 5000) | two in a row | `LARP_LIGHT_WALK`, `LARP_LIGHT_WALKS` |
//!
//! On AMD's cards alone: no other has been lost at one of these places. Only a hang counts: a page fault's
//! marks name what ran, not what read the address, and a card removed or reset from outside names nothing;
//! with a switch on such a loss says nothing about it. The marks name where the card stood, which need not be the cause; so what was learned is given up when it does not
//! help, and tried without after a while when it seems to:
//! - after [`CLEAN_S`] of runs that ended in order the next start is as usual; lost there again, the
//!   switch is back at once, for five times as long;
//! - lost at the same place with the switch on, it did not help. The lights' and the windows' goes off for
//!   good. The copy queue's stays until Windows was restarted (what a loss leaves behind there outlives
//!   the game: every start after it was lost in the logs known, 15 of 15), then the usual way is tried;
//!   lost with the switch on a second time, it goes off for good too;
//! - two losses in a row elsewhere with a switch on: the usual way again, as the switch may be what loses the
//!   card; the next loss at the place counts as the first one did.
//!
//! "For good" is until the card or its driver is another. [`FILE`] beside `crashes.log` has what was learned
//! until the last start in its first line, and behind it the last runs, a line each start, orderly end and
//! loss; the last start's end is counted in at the next one ([`Book::count`]).

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// The runs' file, beside `crashes.log`.
pub const FILE: &str = "lost-places.txt";
/// The lines of runs it keeps, for whoever reads it.
const KEPT: usize = 120;
/// A loss up to so long after the world's render phases were built came at the world's start (the known
/// ones: 12 to 18 s; the one in play: 46 min).
const EARLY_S: u64 = 60;
/// So long with the switch on, in runs that ended in order, and the next start is tried without.
const CLEAN_S: u64 = 10 * 3600;
/// A run without a loss for so long ends a row of losses; a shorter one says nothing.
const ROW_ENDS_S: u64 = 30 * 60;
/// Two boot times this near are one start of Windows (it is counted back from a tick count).
const SAME_BOOT_S: u64 = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Copies,
    Windows,
    Light,
}

const PLACES: [Place; 3] = [Place::Copies, Place::Windows, Place::Light];

impl Place {
    fn word(self) -> &'static str {
        ["copies", "windows", "light"][self as usize]
    }

    fn switches(self) -> &'static [&'static str] {
        match self {
            Place::Copies => &["LARP_COPY_ON_GRAPHICS"],
            Place::Windows => &["LARP_WINDOWS_BOUND"],
            Place::Light => &["LARP_LIGHT_WALK", "LARP_LIGHT_WALKS"],
        }
    }

    fn said(self) -> &'static str {
        match self {
            Place::Copies => "at the copies from upload memory",
            Place::Windows => "at the distant windows' list",
            Place::Light => "at a draw of the tiled light",
        }
    }
}

/// How a run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    /// Not told: ended by the player's hand, another crash, a PC that went down.
    Unknown,
    /// In order, after so many seconds.
    Clean(u64),
    /// The card hung, here if it is a place known, and at the world's start.
    Lost(Option<Place>, bool),
    /// The card was lost by a page fault or from outside.
    Fault,
}

#[derive(Clone, Debug, PartialEq)]
struct Run {
    boot: u64,
    /// By [`Place`]: its switches were on by this file.
    on: [bool; 3],
    /// By [`Place`]: they were set by hand, or are on for such a card anyway, so the run says nothing of it.
    hand: [bool; 3],
    end: End,
}

/// Why a place's switches are as they are for the next start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// The usual way; so many losses in a row there.
    Usual(u32),
    /// On; so many seconds without a loss yet.
    On(u64),
    /// On, and lost there all the same, in this start of Windows: it is to be restarted.
    Restart(u64),
    /// Off, tried after enough time without a loss.
    Tried,
    /// Off for good: it did not help.
    Failed,
}

impl State {
    fn on(self) -> bool {
        matches!(self, State::On(_) | State::Restart(_))
    }
}

/// What is known of a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Book {
    state: State,
    /// Seconds without a loss until it is tried without.
    need: u64,
    /// Losses there with the switch on, since it was last tried without.
    failed: u64,
    /// Losses elsewhere in a row with the switch on.
    elsewhere: u64,
}

impl Book {
    const NEW: Book = Book { state: State::Usual(0), need: CLEAN_S, failed: 0, elsewhere: 0 };

    /// Counts `run` in.
    fn count(&mut self, run: &Run, place: Place) {
        let k = place as usize;
        if run.hand[k] {
            return;
        }
        let state = self.state;
        self.state = match (run.on[k], run.end) {
            (_, End::Unknown) | (true, End::Fault) => state,
            (true, End::Clean(s)) => {
                self.elsewhere = 0;
                let clean = match state {
                    State::On(had) => had + s,
                    _ => s,
                };
                if clean >= self.need {
                    self.failed = 0;
                    State::Tried
                } else {
                    State::On(clean)
                }
            }
            (true, End::Lost(at, _)) if at == Some(place) => {
                self.failed += 1;
                if place == Place::Copies && self.failed < 2 { State::Restart(run.boot) } else { State::Failed }
            }
            (true, End::Lost(..)) => {
                self.elsewhere += 1;
                if self.elsewhere >= 2 {
                    self.elsewhere = 0;
                    State::Usual(0)
                } else {
                    state
                }
            }
            (false, _) if state == State::Failed => state,
            (false, End::Lost(at, early)) if at == Some(place) => {
                let row = if let State::Usual(n) = state { n + 1 } else { 1 };
                if state == State::Tried {
                    self.need = 5 * CLEAN_S;
                }
                self.elsewhere = 0;
                if state == State::Tried || row >= 2 || place == Place::Copies && early { State::On(0) } else { State::Usual(row) }
            }
            // (Tried without and lost elsewhere: it stays as it is.)
            (false, End::Lost(..) | End::Fault) => if state == State::Tried { state } else { State::Usual(0) },
            (false, End::Clean(s)) if s >= ROW_ENDS_S => State::Usual(0),
            (false, End::Clean(_)) => state,
        };
    }

    /// The state for a start of the game in Windows' start at `boot`.
    fn now(&self, boot: u64) -> State {
        match self.state {
            // (Windows was restarted since: the usual way again, which shows whether that cleared it.)
            State::Restart(at) if at.abs_diff(boot) > SAME_BOOT_S => State::Usual(0),
            state => state,
        }
    }

    fn written(&self) -> String {
        let (word, n) = match self.state {
            State::Usual(n) => ("usual", n.into()),
            State::On(s) => ("on", s),
            State::Restart(boot) => ("restart", boot),
            State::Tried => ("tried", 0),
            State::Failed => ("failed", 0),
        };
        format!("{word}:{n}:{}:{}:{}", self.need, self.failed, self.elsewhere)
    }

    fn read(text: &str) -> Option<Book> {
        let (word, rest) = text.split_once(':')?;
        let numbers: Vec<u64> = rest.split(':').map(|n| n.parse().ok()).collect::<Option<_>>()?;
        let &[n, need, failed, elsewhere] = numbers.as_slice() else { return None };
        let state = match word {
            "usual" => State::Usual(n.try_into().ok()?),
            "on" => State::On(n),
            "restart" => State::Restart(n),
            "tried" => State::Tried,
            "failed" => State::Failed,
            _ => return None,
        };
        Some(Book { state, need, failed, elsewhere })
    }
}

/// The first line of the file: what was learned until the last start on `card`.
fn books_line(books: &[Book; 3], card: &str) -> String {
    PLACES.iter().fold(format!("learned card={card}"), |line, &p| format!("{line} {}={}", p.word(), books[p as usize].written()))
}

fn read_books(text: &str, card: &str) -> [Book; 3] {
    let line = text.lines().next().filter(|l| l.starts_with("learned ")).unwrap_or_default();
    let field = |name: &str| line.split_whitespace().find_map(|w| w.strip_prefix(name)?.strip_prefix('='));
    if field("card") != Some(card) {
        return [Book::NEW; 3];
    }
    PLACES.map(|p| field(p.word()).and_then(Book::read).unwrap_or(Book::NEW))
}

/// The runs of the file's `text`, those of the card and driver `card` since it last changed.
fn read(text: &str, card: &str) -> Vec<Run> {
    let mut runs: Vec<(u64, Run)> = Vec::new();
    let bits = |s: Option<&str>| PLACES.map(|p| s.is_some_and(|s| s.split(',').any(|w| w == p.word())));
    for line in text.lines() {
        let mut words = line.split_whitespace();
        let (Some(kind), Some(at)) = (words.next(), words.next().and_then(|t| t.parse::<u64>().ok())) else { continue };
        let words: Vec<&str> = words.collect();
        let field = |name: &str| words.iter().find_map(|w| w.strip_prefix(name)?.strip_prefix('='));
        match kind {
            "start" => {
                if field("card") != Some(card) {
                    runs.clear();
                    continue;
                }
                let Some(boot) = field("boot").and_then(|b| b.parse().ok()) else { continue };
                runs.push((at, Run { boot, on: bits(field("on")), hand: bits(field("hand")), end: End::Unknown }));
            }
            "ended" | "lost" => {
                let Some((started, run)) = runs.last_mut().filter(|r| r.1.end == End::Unknown) else { continue };
                run.end = if kind == "ended" {
                    End::Clean(at.saturating_sub(*started))
                } else if words.first() == Some(&"fault") {
                    End::Fault
                } else {
                    End::Lost(PLACES.into_iter().find(|p| words.first() == Some(&p.word())), words.get(1) == Some(&"early"))
                };
            }
            _ => {}
        }
    }
    runs.into_iter().map(|r| r.1).collect()
}

/// `text` with the orderly end at `ended`, if it is the last start's.
fn with_end(text: &str, ended: Option<u64>) -> String {
    let mut text = text.to_owned();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    let started = text.lines().last().and_then(|l| l.strip_prefix("start ")?.split_whitespace().next()?.parse::<u64>().ok());
    if let (Some(started), Some(ended)) = (started, ended) && ended >= started {
        text.push_str(&format!("ended {ended}\n"));
    }
    text
}

struct Notes {
    file: PathBuf,
    /// What was learned until this start, and its own line.
    books: [Book; 3],
    start: String,
    card: String,
    boot: u64,
    rdna1: bool,
}

static FILE_AT: OnceLock<(PathBuf, Option<u64>)> = OnceLock::new();
static NOTES: Mutex<Option<Notes>> = Mutex::new(None);
/// The places whose switches are on, a bit each.
static ON: AtomicU32 = AtomicU32::new(0);
static WORLD: OnceLock<Instant> = OnceLock::new();

/// The runs are kept in `file`; `ended`: when a run last ended in order. At the start, before the
/// host device is made.
pub fn use_file(file: PathBuf, ended: Option<u64>) {
    if std::env::var("LARP_LOSS_LEARNED").is_ok_and(|v| matches!(v.trim(), "0" | "off" | "false" | "no")) {
        tracing::info!("lost card: no switch turns itself on after a loss (LARP_LOSS_LEARNED=0)");
        return;
    }
    let _ = FILE_AT.set((file, ended));
}

/// Whether the switches of `place` are on by what was learned.
pub(crate) fn on(place: Place) -> bool {
    ON.load(Relaxed) & 1 << place as u32 != 0
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Whether the switches of `place` are on for such a card without anything learned.
fn set_anyway(place: Place, rdna1: bool) -> bool {
    place == Place::Windows && rdna1
}

/// Counts the last start in and turns on what was learned, once the card (`ids`, its `driver`) is known and
/// before anything reads one of the switches. `rdna1`: the tiled light's do something on this card, and the
/// windows' is on without a loss (`crate::indirect`), so there is nothing to learn of it.
pub(crate) fn decide(ids: Option<(u32, u32)>, driver: Option<i64>, rdna1: bool) {
    let Some((file, ended)) = FILE_AT.get() else { return };
    let Some((0x1002, id)) = ids else { return };
    let card = format!("1002:{id:04x}/{}", driver.map_or_else(|| "?".to_owned(), crate::amdgen::driver_version));
    // SAFETY: no arguments.
    let up = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() } / 1000;
    let (now, boot) = (now(), now().saturating_sub(up));
    let text = with_end(&std::fs::read_to_string(file).unwrap_or_default(), *ended);
    let mut books = read_books(&text, &card);
    let last = read(&text, &card).pop();
    let hand = PLACES.map(|p| set_anyway(p, rdna1) || p.switches().iter().any(|s| std::env::var_os(s).is_some()));
    let mut on = [false; 3];
    for place in PLACES {
        let k = place as usize;
        if let Some(last) = &last {
            books[k].count(last, place);
        }
        let state = books[k].now(boot);
        on[k] = state.on() && !hand[k] && (place != Place::Light || rdna1);
        // (Where the card has the switch anyway, what an older start learned of it is no longer true.)
        if !set_anyway(place, rdna1) {
            say(place, state, books[k].need, on[k], hand[k], last.as_ref());
        }
        if on[k] {
            ON.fetch_or(1 << k, Relaxed);
            for switch in place.switches() {
                larp_shader::emit::parts::turn_on(switch);
            }
        }
    }
    let list = |of: [bool; 3]| PLACES.iter().filter(|&&p| of[p as usize]).map(|p| p.word()).collect::<Vec<_>>().join(",");
    let start = format!("start {now} boot={boot} card={card} on={} hand={}", list(on), list(hand));
    if let Err(e) = write_whole(file, &whole(&books, &card, &text, &start)) {
        tracing::warn!(error = %e, "lost card: this start could not be noted ({FILE})");
    }
    *NOTES.lock().unwrap_or_else(|e| e.into_inner()) = Some(Notes { file: file.clone(), books, start, card, boot, rdna1 });
}

/// The file's text at a start: what was learned, the last runs of `text`, the start's line.
fn whole(books: &[Book; 3], card: &str, text: &str, start: &str) -> String {
    let runs: Vec<&str> = text.lines().filter(|l| !l.starts_with("learned ")).chain([start]).collect();
    let runs = &runs[runs.len().saturating_sub(KEPT)..];
    std::iter::once(books_line(books, card).as_str()).chain(runs.iter().copied()).map(|l| format!("{l}\n")).collect()
}

/// Whole or not at all: a start that is cut off leaves the file before it.
fn write_whole(file: &std::path::Path, text: &str) -> std::io::Result<()> {
    let new = file.with_extension("new");
    std::fs::write(&new, text)?;
    std::fs::rename(&new, file)
}

/// Says what was learned of `place` and what the start before came to; nothing where nothing was.
fn say(place: Place, state: State, need: u64, on: bool, hand: bool, last: Option<&Run>) {
    let why = match state {
        State::Usual(0) => return,
        State::Usual(_) => "one loss there: on after a second in a row".to_owned(),
        State::On(clean) => format!("{} min without a loss since; tried without after {} h", clean / 60, need / 3600),
        State::Restart(_) => "lost there with it on as well, and Windows was not restarted since: a restart may help".to_owned(),
        State::Tried => "long enough without a loss: tried without now".to_owned(),
        State::Failed => "it did not help on this PC: off until the card's driver is another".to_owned(),
    };
    let before = match last.map(|r| r.end) {
        None | Some(End::Unknown) => "its end is not known".to_owned(),
        Some(End::Clean(s)) => format!("it ended in order after {} min", s / 60),
        Some(End::Fault) => "it lost the card by a page fault or from outside".to_owned(),
        Some(End::Lost(at, early)) => {
            format!("it lost the card {}{}", at.map_or("elsewhere", Place::said), if early { ", at the world's start" } else { "" })
        }
    };
    tracing::warn!(
        place = place.word(),
        switches = %place.switches().join(","),
        on,
        set_by_hand = hand,
        why,
        the_start_before = before,
        its_switches_were_on = last.is_some_and(|r| r.on[place as usize]),
        "lost card: learned from losses at one place (LARP_LOSS_LEARNED=0: never)"
    );
}

/// The world's render phases are built.
pub(crate) fn world() {
    let _ = WORLD.set(Instant::now());
}

/// Notes a lost card for the next start, before the report asks more of the driver: at `place` by the
/// marks, `hang` if it was no page fault. What the crash record says of the next start, if it differs.
pub(crate) fn note_loss(place: Option<Place>, hang: bool) -> Option<String> {
    let mut notes = crate::lastword::try_for(&NOTES)?;
    let notes = notes.as_mut()?;
    let early = WORLD.get().is_none_or(|w| w.elapsed().as_secs() <= EARLY_S);
    let place = place.filter(|&p| hang && (p != Place::Light || notes.rdna1));
    let word = place.map_or(if hang { "elsewhere" } else { "fault" }, Place::word);
    let line = format!("lost {} {word} {}\n", now(), if early { "early" } else { "late" });
    if let Err(e) = std::fs::OpenOptions::new().append(true).open(&notes.file).and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes())) {
        tracing::warn!(error = %e, "lost card: the loss could not be noted ({FILE})");
        return None;
    }
    let place = place?;
    let run = read(&format!("{}\n{line}", notes.start), &notes.card).pop()?;
    let mut book = notes.books[place as usize];
    book.count(&run, place);
    next_start(book.now(notes.boot), place)
}

/// The record's line of the next start. The launcher tells the player by its second word (`services.rs`).
fn next_start(state: State, place: Place) -> Option<String> {
    let said = match (state, place) {
        (State::On(_), Place::Copies) => "copies: LumeGX copies in another way (LARP_COPY_ON_GRAPHICS); if the card is lost there again, try restarting Windows",
        (State::On(_), Place::Windows) => "windows: the distant windows are drawn in another way (LARP_WINDOWS_BOUND)",
        (State::On(_), Place::Light) => "light: the tiled light is drawn in another way (LARP_LIGHT_WALK, LARP_LIGHT_WALKS); the start takes longer, once",
        (State::Restart(_), _) => "restart: the other way of copying did not help; try restarting Windows, it may help",
        _ => return None,
    };
    Some(format!("next start: {said}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 3600;

    fn run(place: Place, on: bool, end: End) -> Run {
        let mut run = Run { boot: 1000, on: [false; 3], hand: [false; 3], end };
        run.on[place as usize] = on;
        run
    }

    fn replay(runs: &[Run], place: Place, boot: u64) -> State {
        let mut book = Book::NEW;
        for run in runs {
            book.count(run, place);
            assert_eq!(Book::read(&book.written()), Some(book), "it is kept in the file");
        }
        book.now(boot)
    }

    /// The state after runs that each had the switch as the runs before them asked.
    fn after(place: Place, boot: u64, ends: &[End]) -> State {
        let mut runs = Vec::new();
        for &end in ends {
            let on = replay(&runs, place, 1000).on();
            runs.push(run(place, on, end));
        }
        replay(&runs, place, boot)
    }

    #[test]
    fn the_copies_switch_comes_after_one_loss_at_the_worlds_start() {
        let (early, late) = (End::Lost(Some(Place::Copies), true), End::Lost(Some(Place::Copies), false));
        assert_eq!(after(Place::Copies, 1000, &[early]), State::On(0));
        assert_eq!(after(Place::Copies, 1000, &[late]), State::Usual(1));
        assert_eq!(after(Place::Copies, 1000, &[late, late]), State::On(0));
        // It did not help: until Windows was restarted, then the usual way; and a second time, for good.
        assert_eq!(after(Place::Copies, 1030, &[early, early]), State::Restart(1000));
        assert_eq!(after(Place::Copies, 9000, &[early, early]), State::Usual(0));
        assert_eq!(after(Place::Copies, 9000, &[early, early, early]), State::Failed);
        assert_eq!(after(Place::Copies, 1000, &[early, early, early, early]), State::Failed);
        // Only its own place.
        assert_eq!(after(Place::Light, 1000, &[early, early]), State::Usual(0));
    }

    #[test]
    fn the_others_come_after_two_losses_in_a_row_there() {
        let (here, other) = (End::Lost(Some(Place::Light), true), End::Lost(None, false));
        assert_eq!(after(Place::Light, 1000, &[here]), State::Usual(1));
        assert_eq!(after(Place::Light, 1000, &[here, here]), State::On(0));
        assert_eq!(after(Place::Light, 1000, &[here, other, here]), State::Usual(1));
        assert_eq!(after(Place::Light, 1000, &[here, End::Clean(HOUR), here]), State::Usual(1));
        // A short run or one whose end is not known says nothing.
        assert_eq!(after(Place::Light, 1000, &[here, End::Clean(300), End::Unknown, here]), State::On(0));
        assert_eq!(after(Place::Light, 1000, &[here, here, here]), State::Failed);
        assert_eq!(after(Place::Light, 1000, &[here, here, here, here, here]), State::Failed);
    }

    #[test]
    fn it_is_tried_without_after_a_while_and_back_at_once_if_that_fails() {
        let here = End::Lost(Some(Place::Windows), false);
        let mut ends = vec![here, here, End::Clean(6 * HOUR)];
        assert_eq!(after(Place::Windows, 1000, &ends), State::On(6 * HOUR));
        ends.push(End::Clean(5 * HOUR));
        assert_eq!(after(Place::Windows, 1000, &ends), State::Tried);
        let mut well = ends.clone();
        well.push(End::Clean(2 * HOUR));
        assert_eq!(after(Place::Windows, 1000, &well), State::Usual(0));
        ends.extend([here, End::Clean(20 * HOUR)]);
        assert_eq!(after(Place::Windows, 1000, &ends), State::On(20 * HOUR), "five times as long");
        ends.push(End::Clean(30 * HOUR));
        assert_eq!(after(Place::Windows, 1000, &ends), State::Tried);
    }

    #[test]
    fn two_losses_elsewhere_bring_the_usual_way_back_and_not_for_good() {
        let (early, other) = (End::Lost(Some(Place::Copies), true), End::Lost(None, true));
        assert_eq!(after(Place::Copies, 1000, &[early, other]), State::On(0));
        assert_eq!(after(Place::Copies, 1000, &[early, other, other]), State::Usual(0));
        // A PC that then hangs at the copies at every start has the way that works again after one.
        assert_eq!(after(Place::Copies, 1000, &[early, other, other, early]), State::On(0));
        assert_eq!(after(Place::Copies, 1000, &[early, other, other, early, other, other, early]), State::On(0));
        let here = End::Lost(Some(Place::Light), false);
        assert_eq!(after(Place::Light, 1000, &[here, here, other, other, here, here]), State::On(0));
        // Page faults, and a card removed from outside, say nothing about it; without it they end a row.
        assert_eq!(after(Place::Copies, 1000, &[early, End::Fault, End::Fault, End::Fault, End::Fault]), State::On(0));
        assert_eq!(after(Place::Copies, 1000, &[early, other, End::Fault, other]), State::Usual(0));
        assert_eq!(after(Place::Light, 1000, &[here, End::Fault, here]), State::Usual(1));
        assert_eq!(after(Place::Copies, 1000, &[early, other, End::Clean(HOUR), other]), State::On(HOUR));
    }

    #[test]
    fn a_switch_set_by_hand_is_left_out() {
        let mut runs = vec![run(Place::Copies, false, End::Lost(Some(Place::Copies), true))];
        runs[0].hand[0] = true;
        assert_eq!(replay(&runs, Place::Copies, 1000), State::Usual(0));
    }

    #[test]
    fn nothing_is_learned_of_the_windows_where_the_card_has_the_switch() {
        assert_eq!(PLACES.map(|p| set_anyway(p, true)), [false, true, false]);
        assert_eq!(PLACES.map(|p| set_anyway(p, false)), [false; 3]);
        let mut runs = vec![run(Place::Windows, false, End::Lost(Some(Place::Windows), false)); 2];
        runs.iter_mut().for_each(|r| r.hand[Place::Windows as usize] = true);
        assert_eq!(replay(&runs, Place::Windows, 1000), State::Usual(0));
    }

    #[test]
    fn the_file_is_read_as_it_is_written() {
        let text = "start 100 boot=10 card=1002:731f/1.2 on= hand=\nlost 150 copies early\nstart 200 boot=10 card=1002:731f/1.2 on=copies hand=light\n";
        let text = with_end(text, Some(4200));
        assert!(text.ends_with("\nended 4200\n"), "{text}");
        let runs = read(&text, "1002:731f/1.2");
        assert_eq!(runs.len(), 2);
        assert_eq!((runs[0].end, runs[0].on), (End::Lost(Some(Place::Copies), true), [false; 3]));
        assert_eq!((runs[1].end, runs[1].on, runs[1].hand), (End::Clean(4000), [true, false, false], [false, false, true]));
        // Another driver: nothing of the old one counts.
        assert!(read(&text, "1002:731f/1.3").is_empty());
        let later = format!("{text}start 5000 boot=10 card=1002:731f/1.3 on= hand=\n");
        assert_eq!(read(&later, "1002:731f/1.3").len(), 1);
        // An end before the last start is another run's, and a loss has its own.
        assert_eq!(with_end("start 100 boot=1 card=c on= hand=\n", Some(90)).lines().count(), 1);
        assert_eq!(with_end("start 100 boot=1 card=c on= hand=\nlost 120 fault late\n", Some(130)).lines().count(), 2);
        assert_eq!(read("lost 120 copies early\nnonsense\nstart x\n", "c"), []);
        assert_eq!(read("start 1 boot=1 card=c on= hand=\nlost 2 fault late\n", "c")[0].end, End::Fault);
        assert_eq!(read("start 1 boot=1 card=c on= hand=\nlost 2 elsewhere late\n", "c")[0].end, End::Lost(None, false));
    }

    /// Starts one after the other through the file's text, as [`decide`] makes them.
    #[test]
    fn what_was_learned_outlives_the_lines_of_the_runs() {
        let start = |text: &str, card: &str, at: u64, on: &str| {
            let mut books = read_books(text, card);
            if let Some(last) = read(text, card).pop() {
                PLACES.iter().for_each(|&p| books[p as usize].count(&last, p));
            }
            (books, whole(&books, card, text, &format!("start {at} boot=10 card={card} on={on} hand=")))
        };
        let mut text = start("", "c", 100, "").1;
        for (at, on) in [(200, "light"), (300, "light")] {
            // (Twice at the light, then with the switch on: for good.)
            text = start(&format!("{text}lost {} light late\n", at - 50), "c", at, if at == 200 { "" } else { on }).1;
        }
        let (books, mut text) = start(&format!("{text}lost 350 light late\n"), "c", 400, "");
        assert_eq!(books[Place::Light as usize].state, State::Failed);
        for n in 0..300 {
            text = start(&format!("{text}ended {}\n", 500 + n * 10_000), "c", 1000 + n * 10_000, "").1;
        }
        assert_eq!(text.lines().count(), KEPT + 1);
        assert_eq!(text.lines().filter(|l| l.starts_with("learned ")).count(), 1);
        assert_eq!(read_books(&text, "c")[Place::Light as usize].state, State::Failed);
        assert_eq!(read_books(&text, "another"), [Book::NEW; 3]);
        assert_eq!(read_books("learned card=c copies=on:x light=failed:0:1:1:0", "c")[0], Book::NEW, "a line that cannot be read");
    }

    #[test]
    fn the_record_says_what_the_next_start_does() {
        assert!(next_start(State::On(0), Place::Copies).unwrap().starts_with("next start: copies: "));
        assert!(next_start(State::Restart(1), Place::Copies).unwrap().starts_with("next start: restart: "));
        assert!(next_start(State::On(0), Place::Light).unwrap().starts_with("next start: light: "));
        assert_eq!(next_start(State::Usual(1), Place::Light), None);
        assert_eq!(next_start(State::Failed, Place::Copies), None);
    }
}
