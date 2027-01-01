//! Who last had a texture that is gone, for the report of a lost card
//! (`Host::removal_data`). A page fault inside a freed texture says that
//! something the card ran still read it, and nothing of who let it go or
//! where it was last to be seen. With host objects named
//! ([`crate::host::names_on`]: device-removed data, on by itself after a crash
//! of the card) each texture has a number at the end of its name, and under
//! that number stand
//!
//! * the view slot that held it last, noted as the slot takes something else,
//! * the title's command list that named it last, noted as the list is reset
//!   (all its submissions are done then), with its submission: kept with the
//!   texture ([`LastList`]) and written here once, when its owner lets it go,
//!   which is after every list that named it (they hold it). `LARP_FREED_LISTS=0`:
//!   written here for each texture at each reset, some 2 ms a frame in a city,
//! * when its owner let it go.
//!
//! Each with the frame and the submissions started and finished then. Nothing
//! is noted at a draw or a bind, and without names nothing at all.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DIMENSION_BUFFER, ID3D12Resource};
use windows::core::GUID;

/// The texture's private data that holds its number.
const NUMBER: GUID = GUID::from_u128(0x5c1f_2a37_90d4_4be1_a6c3_77d0_21e8_4f9b);

/// The most textures and lists told of; those nothing was noted of for the longest go first.
const MOST: usize = 1 << 16;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct When {
    frame: u64,
    started: u64,
    finished: u64,
}

impl When {
    fn now() -> When {
        When { frame: crate::frame::current(), started: crate::host::started(), finished: crate::host::finished() }
    }
}

impl std::fmt::Display for When {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "in frame {}, submissions started {}, finished {}", self.frame, self.started, self.finished)
    }
}

#[derive(Default)]
struct Row {
    /// Its last note's place in [`Book::notes`].
    noted: u64,
    /// The slot, and when it took something else.
    slot: Option<(u32, When)>,
    /// The list, its submission (0: not known), and when it was reset.
    list: Option<(u64, u64, When)>,
    let_go: Option<When>,
}

struct Book {
    rows: BTreeMap<u64, Row>,
    /// The numbers of [`Book::rows`] by their last note. (By number a texture made long ago lost its row at the next
    /// note of any other, and the report of a loss said its owner had not let it go.)
    notes: BTreeMap<u64, u64>,
    next: u64,
    /// The submission each list went in, until it is reset.
    sent: BTreeMap<u64, u64>,
}

impl Book {
    const fn new() -> Book {
        Book { rows: BTreeMap::new(), notes: BTreeMap::new(), next: 0, sent: BTreeMap::new() }
    }

    fn row(&mut self, number: u64) -> &mut Row {
        while self.rows.len() > MOST {
            let Some((_, oldest)) = self.notes.pop_first() else { break };
            self.rows.remove(&oldest);
        }
        self.next += 1;
        let row = self.rows.entry(number).or_default();
        self.notes.remove(&row.noted);
        row.noted = self.next;
        self.notes.insert(self.next, number);
        row
    }

    fn sent(&mut self, list: u64, submission: u64) {
        while self.sent.len() > MOST {
            self.sent.pop_first();
        }
        self.sent.insert(list, submission);
    }

    /// `let_go` of the texture `number`; `slot`, `list`: the last of each it had, where it knows.
    fn owner(&mut self, number: u64, slot: Option<(u32, When)>, list: Option<(u64, u64, When)>, when: When) {
        let row = self.row(number);
        row.let_go = Some(when);
        row.slot = slot.or(row.slot);
        // (Another owner of the same texture may have told of a later one.)
        let age = |l: &(u64, u64, When)| (l.2.frame, l.2.started, l.2.finished);
        row.list = row.list.into_iter().chain(list).max_by_key(age);
    }

    fn reset(&mut self, list: u64, textures: impl Iterator<Item = u64>, when: When) {
        let submission = self.sent.remove(&list).unwrap_or(0);
        for number in textures {
            self.row(number).list = Some((list, submission, when));
        }
    }

    /// What is known of the texture an object of `name` was; nothing for one without a number.
    fn said(&self, name: &str) -> Option<String> {
        let number: u64 = name.rsplit_once(" #")?.1.parse().ok()?;
        let row = self.rows.get(&number);
        let slot = match row.and_then(|r| r.slot) {
            Some((slot, when)) => format!("last view slot {slot}, which let it go {when}"),
            None => "no view slot noted".to_owned(),
        };
        let list = match row.and_then(|r| r.list) {
            Some((list, 0, when)) => format!("last list that named it {list:#x}, not submitted, reset {when}"),
            Some((list, submission, when)) => {
                format!("last list that named it {list:#x} of submission {submission}, reset {when}")
            }
            None => "no reset list noted".to_owned(),
        };
        let owner = match row.and_then(|r| r.let_go) {
            Some(when) => format!("its owner let it go {when}"),
            None => "its owner's letting go not noted (buffers never are)".to_owned(),
        };
        Some(format!("#{number}: {slot}; {list}; {owner}"))
    }
}

static BOOK: Mutex<Book> = Mutex::new(Book::new());

fn book() -> std::sync::MutexGuard<'static, Book> {
    BOOK.lock().unwrap_or_else(|e| e.into_inner())
}

fn on() -> bool {
    crate::host::names_on()
}

fn number_of(texture: &ID3D12Resource) -> Option<u64> {
    let (mut number, mut size) = (0u64, 8u32);
    // SAFETY: a live object; at most `size` bytes are written.
    unsafe { texture.GetPrivateData(&NUMBER, &mut size, Some((&raw mut number).cast())) }.ok()?;
    (size == 8 && number != 0).then_some(number)
}

/// The number of `resource`, given now if it has none; none for a buffer. For its name.
pub(crate) fn number(resource: &ID3D12Resource) -> Option<u64> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    // SAFETY: a plain query of a live object.
    if unsafe { resource.GetDesc() }.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
        return None;
    }
    number_of(resource).or_else(|| {
        let number = NEXT.fetch_add(1, Relaxed);
        // SAFETY: the 8 bytes are copied.
        unsafe { resource.SetPrivateData(&NUMBER, 8, Some((&raw const number).cast())) }.ok()?;
        Some(number)
    })
}

/// The last view slot that held a texture, kept with the texture while its owner has it: a slot that takes
/// something else writes it here, not in the book, which hears of it once, from the owner's letting go.
#[derive(Default)]
pub(crate) struct LastSlot {
    /// The slot, and one; 0: none.
    slot: AtomicU64,
    when: [AtomicU64; 3],
    /// The owner has let go: from here on the book is told.
    over: std::sync::atomic::AtomicBool,
}

impl LastSlot {
    /// False: the owner has let go. (One that lets go in the same moment may miss this slot in its report.)
    fn note(&self, slot: u32, when: When) -> bool {
        if self.over.load(std::sync::atomic::Ordering::Acquire) {
            return false;
        }
        for (to, n) in self.when.iter().zip([when.frame, when.started, when.finished]) {
            to.store(n, Relaxed);
        }
        self.slot.store(u64::from(slot) + 1, std::sync::atomic::Ordering::Release);
        true
    }

    fn end(&self) -> Option<(u32, When)> {
        self.over.store(true, std::sync::atomic::Ordering::Release);
        let slot = self.slot.load(std::sync::atomic::Ordering::Acquire).checked_sub(1)?;
        let [frame, started, finished] = self.when.each_ref().map(|n| n.load(Relaxed));
        Some((slot as u32, When { frame, started, finished }))
    }
}

/// View slot `slot` takes something else than `old`; `last`: the note the texture has with it.
pub(crate) fn slot_let_go(slot: u32, old: &ID3D12Resource, last: Option<&LastSlot>) {
    if on()
        && !last.is_some_and(|last| last.note(slot, When::now()))
        && let Some(number) = number_of(old)
    {
        book().row(number).slot = Some((slot, When::now()));
    }
}

/// `texture`'s owner has no more use for it; `last`, `list`: its notes of the last slot and list.
pub(crate) fn owner_let_go(texture: &ID3D12Resource, last: Option<&LastSlot>, list: Option<&LastList>) {
    if on()
        && let Some(number) = number_of(texture)
    {
        let slot = last.and_then(LastSlot::end);
        let list = list.and_then(LastList::told);
        book().owner(number, slot, list, When::now());
    }
}

/// List `list` goes in submission `submission`.
pub(crate) fn sent(list: u64, submission: u64) {
    if on() {
        book().sent(list, submission);
    }
}

/// The last list that named a texture and was reset, kept with it while its owner has it.
#[derive(Default)]
pub(crate) struct LastList(Mutex<Option<(u64, u64, When)>>);

impl LastList {
    fn note(&self, list: u64, submission: u64, when: When) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some((list, submission, when));
    }

    fn told(&self) -> Option<(u64, u64, When)> {
        *self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// `LARP_FREED_LISTS`, on unless `0`.
fn with_texture() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::perf_flags::speed_on("LARP_FREED_LISTS"))
}

/// List `list`, which named `textures` (each with its note), is reset.
pub(crate) fn list_reset<'a>(list: u64, textures: impl Iterator<Item = (&'a ID3D12Resource, &'a LastList)>) {
    if !on() {
        return;
    }
    if with_texture() {
        let submission = book().sent.remove(&list).unwrap_or(0);
        let when = When::now();
        for (_, last) in textures {
            last.note(list, submission, when);
        }
    } else {
        let numbers: Vec<u64> = textures.filter_map(|(texture, _)| number_of(texture)).collect();
        book().reset(list, numbers.into_iter(), When::now());
    }
}

/// For the report: what is known of the freed objects of `names`, and where the run stands.
pub(crate) fn said<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let said: Vec<String> = {
        // (A report must not wait for a thread that stopped with the lock.)
        let Ok(book) = BOOK.try_lock() else { return String::new() };
        names.filter_map(|n| book.said(n)).collect()
    };
    if said.is_empty() {
        return String::new();
    }
    format!("; the freed texture {} (now {})", said.join("; "), When::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(frame: u64) -> When {
        When { frame, started: frame * 10 + 2, finished: frame * 10 }
    }

    #[test]
    fn a_freed_texture_is_told_of_by_its_number() {
        let mut b = Book::new();
        b.row(7).slot = Some((40, at(1)));
        b.row(7).slot = Some((41, at(3)));
        b.row(7).let_go = Some(at(2));
        b.sent(0x99, 21);
        b.reset(0x99, [7, 8].into_iter(), at(4));
        b.reset(0x9a, [8].into_iter(), at(5));
        assert_eq!(
            b.said("texture 2048x2048 f71 flags 0x0 #7").unwrap(),
            "#7: last view slot 41, which let it go in frame 3, submissions started 32, finished 30; last list that named it \
             0x99 of submission 21, reset in frame 4, submissions started 42, finished 40; its owner let it go in frame 2, \
             submissions started 22, finished 20"
        );
        assert!(b.said("texture #8").unwrap().contains("0x9a, not submitted"));
        assert!(b.said("texture #9").unwrap().starts_with("#9: no view slot noted; no reset list noted;"));
        assert_eq!(b.said("a heap"), None);
        assert_eq!(b.said("unnamed"), None);
        assert!(b.sent.is_empty(), "a reset list is forgotten");
    }

    #[test]
    fn the_last_slot_is_kept_with_the_texture_until_its_owner_lets_go() {
        let last = LastSlot::default();
        assert_eq!(LastSlot::default().end(), None, "in no slot");
        assert!(last.note(0, at(1)) && last.note(41, at(3)));
        assert_eq!(last.end(), Some((41, at(3))));
        assert!(!last.note(42, at(4)), "after its owner the book is told");
    }

    #[test]
    fn a_list_kept_with_the_texture_is_told_of_as_one_in_the_book() {
        // The same life of two textures, each way: named by three lists, one of them never sent.
        let (mut each, mut once) = (Book::new(), Book::new());
        let notes = [LastList::default(), LastList::default()];
        for (list, sent, named, at_) in [(0x90, Some(20), &[7u64, 8][..], 3), (0x91, Some(21), &[8], 4), (0x92, None, &[7], 5)] {
            for b in [&mut each, &mut once] {
                if let Some(submission) = sent {
                    b.sent(list, submission);
                }
            }
            each.reset(list, named.iter().copied(), at(at_));
            let submission = once.sent.remove(&list).unwrap_or(0);
            for n in named {
                notes[*n as usize - 7].note(list, submission, at(at_));
            }
        }
        for n in [7, 8] {
            each.owner(n, None, None, at(6));
            once.owner(n, None, notes[n as usize - 7].told(), at(6));
            let name = format!("texture #{n}");
            assert_eq!(each.said(&name), once.said(&name));
        }
        assert!(once.said("#7 #7").unwrap().contains("0x92, not submitted, reset in frame 5"));
        assert!(once.said("#8 #8").unwrap().contains("0x91 of submission 21"));
        assert!(once.sent.is_empty());
        // A second owner of the texture knows of an older list, then one of none: the later one stays.
        once.owner(7, None, Some((0x80, 9, at(1))), at(7));
        once.owner(7, None, None, at(8));
        assert!(once.said("#7 #7").unwrap().contains("0x92"));
    }

    #[test]
    fn the_book_stays_small() {
        let mut b = Book::new();
        for n in 0..MOST as u64 + 100 {
            b.row(n).let_go = Some(at(n));
            b.sent(n, n);
        }
        assert!(b.rows.len() <= MOST + 1 && b.sent.len() <= MOST + 1);
        assert!(b.rows.contains_key(&(MOST as u64 + 99)) && !b.rows.contains_key(&0));
        assert_eq!(b.rows.len(), b.notes.len());
    }

    #[test]
    fn a_texture_made_long_ago_is_told_of_too() {
        let mut b = Book::new();
        for n in 100..100 + MOST as u64 {
            b.row(n).let_go = Some(at(n));
        }
        b.row(1).let_go = Some(at(7));
        for n in 0..50 {
            b.row(1 << 40 | n).let_go = Some(at(n));
        }
        assert!(b.said("texture #1").unwrap().contains("let it go in frame 7"));
    }
}
