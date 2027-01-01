//! The calls noted on a list, one behind the other in pages: written by the thread that records the list, read by the one
//! that carries it out, both at once. (origin: Mandy, `NOTICE`)
//!
//! A note is the function that carries it out, then its arguments, and behind them what the title handed over by an
//! address. A page ends with an empty function, and names the next. The reader never passes [`Tape::written`], which the
//! writer moves on when a note is whole; so neither waits for the other.

use std::cell::Cell;
use std::ffi::c_void;
use std::mem::MaybeUninit;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

const PAGE: usize = 16 << 10;
const EDGE: usize = 64;
/// No note is longer, with the end of the page before it.
pub(super) const LONGEST: u64 = 2 * PAGE as u64;
/// The bytes of a page that hold notes.
pub(super) const ROOM: usize = PAGE - EDGE;
const WORD: usize = 8;
/// Pages kept for lists to come: 32 MiB at most, some ten frames of the longest phase's calls.
const KEPT: usize = 2048;

/// Carries a note out on `list`, whose arguments are at the address: the bytes they take, a whole number of words.
pub(super) type Play = unsafe fn(list: *const c_void, at: *const u8) -> usize;

const _: () = assert!(size_of::<Option<Play>>() == WORD);

#[repr(C, align(64))]
struct Page {
    next: *mut Page,
    _edge: [u8; EDGE - WORD],
    notes: [MaybeUninit<u64>; ROOM / WORD],
}

const _: () = assert!(size_of::<Page>() == PAGE);

struct Blank(*mut Page);

// SAFETY: a page nobody writes or reads.
unsafe impl Send for Blank {}

static BLANK: Mutex<Vec<Blank>> = Mutex::new(Vec::new());

impl Page {
    fn taken() -> *mut Page {
        let blank = BLANK.lock().unwrap_or_else(|e| e.into_inner()).pop();
        blank.map_or_else(|| Box::into_raw(Box::<Page>::new_uninit()).cast(), |page| page.0)
    }

    fn given_back(page: *mut Page) {
        let mut blank = BLANK.lock().unwrap_or_else(|e| e.into_inner());
        if blank.len() < KEPT {
            blank.push(Blank(page));
            return;
        }
        drop(blank);
        // SAFETY: a page of `taken`'s, which nobody has any more.
        drop(unsafe { Box::from_raw(page.cast::<MaybeUninit<Page>>()) });
    }

    /// # Safety
    /// `page` is one of [`Page::taken`]'s and `byte` is below [`ROOM`].
    unsafe fn at(page: *mut Page, byte: usize) -> *mut u8 {
        // SAFETY: as this function's contract.
        unsafe { (&raw mut (*page).notes).cast::<u8>().add(byte) }
    }
}

/// The bytes a note's arguments of this kind take.
pub(super) const fn one<A>() -> usize {
    size_of::<A>().next_multiple_of(WORD)
}

/// The bytes `count` items at `items` take behind a note's arguments: none for no items. (More than a page holds is said as
/// a page and more.)
pub(super) fn all<T>(items: *const T, count: u32) -> usize {
    if items.is_null() { 0 } else { (count as usize).saturating_mul(size_of::<T>()).min(PAGE).next_multiple_of(WORD) }
}

/// Where one of the two threads is: its page, the byte in it, and the bytes of the pages before.
#[repr(align(64))]
struct Place {
    page: Cell<*mut Page>,
    at: Cell<usize>,
    before: Cell<u64>,
    /// How far it is in all, told to the other.
    all: AtomicU64,
}

impl Place {
    const fn new() -> Self {
        Self { page: Cell::new(std::ptr::null_mut()), at: Cell::new(0), before: Cell::new(0), all: AtomicU64::new(0) }
    }

    fn begin(&self, page: *mut Page, from: u64) {
        self.page.set(page);
        self.at.set(0);
        self.before.set(from);
    }
}

pub(super) struct Tape {
    writer: Place,
    reader: Place,
}

/// A note being written that has what the title handed over by an address behind its arguments.
pub(super) struct Long<'a> {
    tape: &'a Tape,
    note: *mut u8,
    bytes: usize,
    kept: usize,
}

// One thread writes and one reads at a time, whoever they are: the module above says who.
impl Tape {
    pub(super) const fn new() -> Self {
        Tape { writer: Place::new(), reader: Place::new() }
    }

    /// The bytes noted since the tape was made.
    pub(super) fn written(&self) -> u64 {
        self.writer.all.load(Ordering::Acquire)
    }

    /// Those carried out.
    pub(super) fn played(&self) -> u64 {
        self.reader.all.load(Ordering::Acquire)
    }

    /// Whether notes are still to be carried out.
    pub(super) fn owes(&self) -> bool {
        self.played() != self.written()
    }

    /// A list begins, with nothing owed of the one before. Neither thread is at the tape.
    pub(super) fn begin(&self) {
        self.end();
        let (page, from) = (Page::taken(), self.written());
        self.writer.begin(page, from);
        self.reader.begin(page, from);
    }

    /// The list is over: its last page goes. As [`Tape::begin`].
    pub(super) fn end(&self) {
        let page = self.reader.page.replace(std::ptr::null_mut());
        if !page.is_null() {
            Page::given_back(page);
        }
    }

    fn room(&self, bytes: usize) -> *mut u8 {
        let writer = &self.writer;
        if writer.at.get() + bytes + WORD > ROOM {
            let next = Page::taken();
            let page = writer.page.replace(next);
            // SAFETY: the writer's page, whose last word is kept free for this; the reader does not come here before the
            // note behind it is written.
            unsafe {
                (*page).next = next;
                Page::at(page, writer.at.get()).cast::<Option<Play>>().write(None);
            }
            writer.before.set(writer.before.get() + ROOM as u64);
            writer.at.set(0);
        }
        // SAFETY: the writer's page has that much left.
        unsafe { Page::at(writer.page.get(), writer.at.get()) }
    }

    fn wrote(&self, bytes: usize) {
        let writer = &self.writer;
        writer.at.set(writer.at.get() + bytes);
        writer.all.store(writer.before.get() + writer.at.get() as u64, Ordering::Release);
    }

    /// Notes `play` with `args`.
    #[inline]
    pub(super) fn write<A: Copy>(&self, play: Play, args: A) {
        const { assert!(align_of::<A>() <= WORD && one::<A>() + 2 * WORD <= ROOM) };
        let bytes = WORD + one::<A>();
        let note = self.room(bytes);
        // SAFETY: `bytes` of the writer's page.
        unsafe {
            note.cast::<Option<Play>>().write(Some(play));
            note.add(WORD).cast::<A>().write(args);
        }
        self.wrote(bytes);
    }

    /// A note with `kept` bytes behind its arguments; none if a page does not hold it.
    pub(super) fn long<A: Copy>(&self, kept: usize) -> Option<Long<'_>> {
        const { assert!(align_of::<A>() <= WORD) };
        let head = 2 * WORD + one::<A>();
        let bytes = head + kept;
        (bytes + WORD <= ROOM).then(|| Long { tape: self, note: self.room(bytes), bytes, kept: head })
    }

    /// Carries out on `list` what is noted by now, telling `passed` how far it is behind each note. False: nothing was.
    ///
    /// # Safety
    /// `list` is the list the notes were written for, alive, and no other thread reads the tape.
    pub(super) unsafe fn play(&self, list: *const c_void, passed: impl Fn(u64)) -> bool {
        let reader = &self.reader;
        let upto = self.written();
        let (mut page, mut at, mut before) = (reader.page.get(), reader.at.get(), reader.before.get());
        if before + at as u64 >= upto {
            return false;
        }
        while before + (at as u64) < upto {
            // SAFETY: below `upto` every note is whole, and a page's end names the next one.
            unsafe {
                let note = Page::at(page, at);
                match note.cast::<Option<Play>>().read() {
                    Some(play) => {
                        at += WORD + play(list, note.add(WORD));
                        let played = before + at as u64;
                        reader.all.store(played, Ordering::Release);
                        passed(played);
                    }
                    None => {
                        let next = (*page).next;
                        Page::given_back(page);
                        page = next;
                        before += ROOM as u64;
                        at = 0;
                    }
                }
            }
        }
        reader.begin(page, before);
        reader.at.set(at);
        true
    }
}

impl Drop for Tape {
    fn drop(&mut self) {
        self.end();
    }
}

impl Long<'_> {
    /// Copies `count` items behind the arguments: where they are now. Null stays null.
    pub(super) fn keep<T: Copy>(&mut self, items: *const T, count: u32) -> *const T {
        const { assert!(align_of::<T>() <= WORD) };
        if items.is_null() {
            return items;
        }
        let bytes = all(items, count);
        assert!(self.kept + bytes <= self.bytes);
        // SAFETY: that much of the note is left; the title handed over `count` items.
        let at = unsafe { self.note.add(self.kept) };
        // SAFETY: as above.
        unsafe { at.copy_from_nonoverlapping(items.cast(), count as usize * size_of::<T>()) };
        self.kept += bytes;
        at.cast()
    }

    pub(super) fn done<A: Copy>(self, play: Play, args: A) {
        assert!(self.kept == self.bytes);
        // SAFETY: the note's own bytes; its length stands before the arguments.
        unsafe {
            self.note.cast::<Option<Play>>().write(Some(play));
            self.note.add(WORD).cast::<usize>().write(self.bytes - WORD);
            self.note.add(2 * WORD).cast::<A>().write(args);
        }
        self.tape.wrote(self.bytes);
    }
}

/// A note's arguments.
///
/// # Safety
/// `at` is what [`Play`] is given for a note written with [`Tape::write`] and an `A`.
pub(super) unsafe fn read<A: Copy>(at: *const u8) -> A {
    // SAFETY: as this function's contract.
    unsafe { at.cast::<A>().read() }
}

/// A long note's bytes and arguments.
///
/// # Safety
/// As [`read`], for [`Long::done`].
pub(super) unsafe fn read_long<A: Copy>(at: *const u8) -> (usize, A) {
    // SAFETY: as this function's contract.
    unsafe { (at.cast::<usize>().read(), at.add(WORD).cast::<A>().read()) }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    thread_local! {
        static HEARD: RefCell<Vec<Vec<u32>>> = const { RefCell::new(Vec::new()) };
    }

    unsafe fn hears(_: *const c_void, at: *const u8) -> usize {
        let word: u32 = unsafe { read(at) };
        HEARD.with_borrow_mut(|heard| heard.push(vec![word]));
        one::<u32>()
    }

    unsafe fn hears_all(_: *const c_void, at: *const u8) -> usize {
        let (bytes, (items, count)): (usize, (*const u32, u32)) = unsafe { read_long(at) };
        let items = if items.is_null() { Vec::new() } else { unsafe { std::slice::from_raw_parts(items, count as usize) }.to_vec() };
        HEARD.with_borrow_mut(|heard| heard.push(items));
        bytes
    }

    /// Notes of every length, over many pages, are carried out once each and in order, with what the title's memory held
    /// when they were noted, however often the reader stops in between.
    #[test]
    fn notes_are_carried_out_once_and_in_order_with_what_they_were_given() {
        let tape = Tape::new();
        let mut dice = 0x9E37_79B9_7F4A_7C15_u64;
        let mut below = move |n: u64| {
            dice ^= dice << 13;
            dice ^= dice >> 7;
            dice ^= dice << 17;
            dice % n
        };
        for _ in 0..3 {
            let mut told = Vec::new();
            tape.begin();
            assert!(!tape.owes() && !unsafe { tape.play(std::ptr::null(), |_| ()) });
            for n in 0..20_000u32 {
                if below(4) == 0 {
                    let mut title: Vec<u32> = (0..below(900) as u32).map(|k| n ^ k << 16).collect();
                    let count = title.len() as u32;
                    let mut note = tape.long::<(*const u32, u32)>(all(title.as_ptr(), count)).expect("a page holds it");
                    let items = note.keep(title.as_ptr(), count);
                    note.done(hears_all, (items, count));
                    told.push(title.clone());
                    // The title's memory is its own again.
                    title.fill(u32::MAX);
                } else {
                    tape.write(hears, n);
                    told.push(vec![n]);
                }
                if below(50) == 0 {
                    let mut last = 0;
                    assert!(unsafe { tape.play(std::ptr::null(), |upto| assert!(upto > std::hint::black_box(last))) });
                    last = tape.played();
                    assert_eq!(last, tape.written());
                }
            }
            unsafe { tape.play(std::ptr::null(), |_| ()) };
            assert!(!tape.owes());
            assert!(HEARD.take() == told);
        }
    }

    #[test]
    fn a_note_a_page_does_not_hold_is_not_written() {
        let tape = Tape::new();
        tape.begin();
        let items = vec![0u32; 8192];
        assert!(tape.long::<(*const u32, u32)>(all(items.as_ptr(), 8192)).is_none());
        assert!(tape.long::<(*const u32, u32)>(all(items.as_ptr(), u32::MAX)).is_none());
        assert!(!tape.owes());
        assert_eq!((all(items.as_ptr(), 0), all(std::ptr::null::<u32>(), 9), all(items.as_ptr(), 3)), (0, 0, 16));
    }
}
