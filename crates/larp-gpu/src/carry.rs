//! The driver's part of the longest recording job, done by another thread (`LARP_NATIVE_CARRY`).
//!
//! The frame waits for the lighting: one phase of the title's, recorded by one thread. What that does falls into three parts:
//! the title's own code; the native recorder's, which reads the title's state as it is at each draw; and the driver's, which is
//! told all it has to know. The last can be told by anybody. The host list of a list the title records in that phase is no list
//! of the driver's but a [`Noted`], which has the same methods: each writes its arguments behind those before ([`tape`]) and
//! comes back, and one thread of ours, the carrier, makes the same calls on the list in the same order. (origin: Mandy, `NOTICE`)
//!
//! **The same is recorded.** Every method of the list's is here. What is given by address is copied at the call. A method
//! nobody uses for such a phase, or one whose arguments no page holds, waits until all before it is done and calls the list
//! itself ([`Noting::now`]): that is slow, never wrong. What a list only names (programs, resources, heaps, tables) has to stay
//! until the card has run it, which is after the call either way. One thing is read during a call and not after: the views of
//! targets, which the layer makes in the same few places again and again. Copies of them go with the note ([`Targets`]).
//!
//! **Who waits.** Whoever sends lists to a queue, until the list is closed in truth ([`Stand::done`],
//! `HostList::carried_through`); whoever resets or releases one; and who needs the list itself, as an upscaler does
//! ([`Stand::plain`]). An allocator takes no other list before that.
//!
//! One list at a time is noted, so that nobody waits for the carrier while it waits for him.

#![allow(clippy::undocumented_unsafe_blocks)] // (Said once, at `ID3D12Object_Impl`.)

use std::cell::Cell;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering::*, fence};
use std::sync::{Condvar, Mutex, OnceLock, PoisonError};
use std::thread::Thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{E_NOTIMPL, RECT};
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::{BOOL, GUID, HRESULT, IUnknown, Interface, PCWSTR, Ref, Result, implement};

use crate::listpool::Faces;

mod tape;
use tape::Tape;

const SWITCH: &str = "LARP_NATIVE_CARRY";
/// The lighting's number among the title's render phases.
const LIGHTING: u32 = 1;
/// On by itself from this many processors: the carrier needs one that the title leaves free.
const FROM: usize = 12;

/// Looks before a thread sleeps: some 20 and some 100 microseconds.
const LOOKS: u32 = 500;
const CARRIERS_LOOKS: u32 = 2_500;
/// Who sleeps looks again by himself after this: a note is written without telling anybody but a carrier that is seen asleep.
const AGAIN: Duration = Duration::from_millis(1);

/// No answer of the driver's.
const OPEN_STILL: i32 = i32::MIN;

/// The most colour targets a call names, and the places for copies of views, of either kind.
const COLOURS: usize = 8;
const VIEWS: u32 = 1024;

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let asked = std::env::var(SWITCH).ok();
        crate::draw::native::on()
            && cfg!(not(feature = "diagnostics"))
            && !crate::host::dred_on()
            && wanted(asked.as_deref(), crate::threadpol::usable_processors())
    })
}

/// As it is `asked`; where nothing is, by the number of processors.
fn wanted(asked: Option<&str>, processors: usize) -> bool {
    match asked.map(str::trim) {
        None | Some("" | "auto") => processors >= FROM,
        Some(value) => value != "0",
    }
}

thread_local! {
    /// The lists this thread begins are noted.
    static HERE: Cell<bool> = const { Cell::new(false) };
    /// The thread is in an object's first bind ([`first`]).
    static FIRST: Cell<bool> = const { Cell::new(false) };
}

/// A list is noted and not closed.
static OPEN: AtomicBool = AtomicBool::new(false);
/// When the phase began whose lists are noted, how long after that the last of them was done, and the same of the one before
/// (microseconds).
static BEGAN: AtomicU64 = AtomicU64::new(0);
static LASTED: AtomicU32 = AtomicU32::new(0);
static LASTED_BEFORE: AtomicU32 = AtomicU32::new(0);

/// Since the last line: phases, lists, bytes of notes, the carrier's time with notes; waits for it (nanoseconds) and their number.
static JOBS: AtomicU64 = AtomicU64::new(0);
static LISTS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static CARRIED: AtomicU64 = AtomicU64::new(0);
static WAITED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Calls that were made on the list itself in between.
static MADE_NOW: AtomicU64 = AtomicU64::new(0);

fn micros() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_micros() as u64
}

/// The calling thread records a phase whose lists are noted, until this goes.
pub struct Job(());

/// It begins render phase `id` of the title's. None: its lists are not noted.
pub fn phase(id: u32) -> Option<Job> {
    if id != LIGHTING || !on() {
        return None;
    }
    LASTED_BEFORE.store(LASTED.swap(0, Relaxed), Relaxed);
    BEGAN.store(micros(), Relaxed);
    JOBS.fetch_add(1, Relaxed);
    HERE.set(true);
    Some(Job(()))
}

impl Drop for Job {
    fn drop(&mut self) {
        HERE.set(false);
    }
}

/// Whether the list the calling thread begins now is to be noted; it is the one that is, then.
#[inline]
pub(crate) fn begins() -> bool {
    HERE.get() && !OPEN.swap(true, AcqRel)
}

/// `bind`, an object's first bind, whose turn is over when this returns: it is made on the list itself.
pub(crate) fn first<R>(bind: impl FnOnce() -> R) -> R {
    FIRST.set(true);
    let bound = bind();
    FIRST.set(false);
    bound
}

struct Carrier {
    thread: Thread,
    /// The lists it has before it, in the order they were begun.
    lists: Mutex<VecDeque<&'static Noting>>,
    /// It sleeps, or is about to.
    asleep: AtomicBool,
}

static CARRIER: OnceLock<Option<Carrier>> = OnceLock::new();
/// Who waits for it: how many, and where.
static WAITING: AtomicU32 = AtomicU32::new(0);
static BELL: (Mutex<()>, Condvar) = (Mutex::new(()), Condvar::new());

fn carrier() -> Option<&'static Carrier> {
    let start = || {
        let made = std::thread::Builder::new().name("list carrier".into()).spawn(|| {
            // (The frame waits for it as it did for the thread that noted.)
            crate::threadpol::highest();
            loop {
                match CARRIER.get() {
                    Some(Some(c)) => c.carry(),
                    _ => std::thread::yield_now(),
                }
            }
        });
        match made {
            Ok(thread) => {
                tracing::info!("native recorder: the driver's part of the lighting's lists is done by a thread of its own ({SWITCH})");
                Some(Carrier { thread: thread.thread().clone(), lists: Mutex::default(), asleep: AtomicBool::new(false) })
            }
            Err(e) => {
                tracing::warn!("native recorder: no thread for the driver's part of the lighting: {e}");
                None
            }
        }
    };
    CARRIER.get_or_init(start).as_ref()
}

fn float_mode() -> u32 {
    let mut mode = 0u32;
    // SAFETY: stores the thread's MXCSR in a local.
    unsafe { std::arch::asm!("stmxcsr [{}]", in(reg) &raw mut mode, options(nostack, preserves_flags)) };
    mode & !0x3f
}

fn set_float_mode(mode: u32) {
    // SAFETY: a value [`float_mode`] read.
    unsafe { std::arch::asm!("ldmxcsr [{}]", in(reg) &raw const mode, options(nostack, readonly, preserves_flags)) };
}

impl Carrier {
    fn next(&self) -> Option<&'static Noting> {
        self.lists.lock().unwrap_or_else(PoisonError::into_inner).pop_front()
    }

    /// It sleeps, unless `there` says that there is something to do.
    fn sleep(&self, there: impl Fn() -> bool) {
        self.asleep.store(true, SeqCst);
        if !there() {
            std::thread::park_timeout(AGAIN);
        }
        self.asleep.store(false, Relaxed);
    }

    /// Does the next list, until it is closed.
    fn carry(&self) {
        let Some(list) = self.next() else {
            // (Between two frames. Whoever puts one there wakes it: the time is only a bound.)
            return self.sleep(|| !self.lists.lock().unwrap_or_else(PoisonError::into_inner).is_empty());
        };
        set_float_mode(list.float.load(Relaxed));
        let mut looks = 0;
        loop {
            // (Read first: what is noted by then is all there is.)
            let closed = list.closed.load(Acquire);
            let began = Instant::now();
            // SAFETY: the list the notes are for, which stays; only this thread reads them.
            let any = unsafe { list.tape.play(list.real.as_raw(), |_| ()) };
            if any {
                CARRIED.fetch_add(began.elapsed().as_nanos() as u64, Relaxed);
                looks = 0;
                ring();
            } else if closed {
                break;
            } else if looks < CARRIERS_LOOKS {
                looks += 1;
                std::hint::spin_loop();
            } else {
                self.sleep(|| list.tape.owes() || list.closed.load(SeqCst));
            }
        }
        LASTED.fetch_max(micros().saturating_sub(BEGAN.load(Relaxed)).min(u64::from(u32::MAX)) as u32, Relaxed);
        list.through.store(true, Release);
        ring();
    }

    /// Whoever sees it asleep wakes it.
    #[inline]
    fn wake(&self) {
        if self.asleep.load(Relaxed) {
            self.thread.unpark();
        }
    }
}

/// Those who wait look again.
fn ring() {
    fence(SeqCst);
    if WAITING.load(Relaxed) != 0 {
        drop(BELL.0.lock().unwrap_or_else(PoisonError::into_inner));
        BELL.1.notify_all();
    }
}

/// Waits until the carrier has come so far.
fn until(there: impl Fn() -> bool) {
    if there() {
        return;
    }
    let began = Instant::now();
    if let Some(Some(c)) = CARRIER.get() {
        c.wake();
    }
    if !(0..LOOKS).any(|_| {
        std::hint::spin_loop();
        there()
    }) {
        WAITING.fetch_add(1, SeqCst);
        let mut lock = BELL.0.lock().unwrap_or_else(PoisonError::into_inner);
        while !there() {
            lock = BELL.1.wait_timeout(lock, AGAIN).unwrap_or_else(PoisonError::into_inner).0;
        }
        drop(lock);
        WAITING.fetch_sub(1, SeqCst);
    }
    WAITED[0].fetch_add(began.elapsed().as_nanos() as u64, Relaxed);
    WAITED[1].fetch_add(1, Relaxed);
}

/// How it went since the last time, for the log.
pub fn line() -> Option<String> {
    let take = |n: &AtomicU64| n.swap(0, Relaxed) as f64;
    let jobs = take(&JOBS);
    let [lists, bytes, carried, waited, waits, now] = [&LISTS, &BYTES, &CARRIED, &WAITED[0], &WAITED[1], &MADE_NOW].map(take);
    (jobs > 0.0).then(|| {
        format!(
            "carried for each lighting: {:.1} lists, {:.0} KiB of calls; the driver's part took {:.2} ms, the last list was done {:.2} ms after the \
             phase began; waits for that {:.2}, {:.2} ms together; {:.2} calls on a list itself",
            lists / jobs,
            bytes / 1024.0 / jobs,
            carried / 1e6 / jobs,
            f64::from(LASTED_BEFORE.load(Relaxed)) / 1e3,
            waits / jobs,
            waited / 1e6 / jobs,
            now / jobs
        )
    })
}

/// Stands for a list of the driver's while a host list has it.
#[implement(ID3D12GraphicsCommandList9)]
struct Noted {
    of: &'static Noting,
}

/// What it notes, and for which list. One thread writes, the one that records the list; the carrier reads.
struct Noting {
    real: ID3D12GraphicsCommandList7,
    real9: Option<ID3D12GraphicsCommandList9>,
    targets: Targets,
    tape: Tape,
    /// Nothing comes any more; and the carrier is done with it.
    closed: AtomicBool,
    through: AtomicBool,
    /// What closing it in truth said; [`OPEN_STILL`]: it was not.
    said: AtomicI32,
    /// The noting thread's way with numbers, which the calls are made with.
    float: AtomicU32,
}

/// Places for copies of views of colour and depth targets, taken in turn.
struct Targets {
    device: ID3D12Device,
    heaps: [ID3D12DescriptorHeap; 2],
    steps: [usize; 2],
    /// (The noting thread's.)
    next: Cell<[usize; 2]>,
    /// How far the tape is once the note that names a place is carried out.
    upto: [[AtomicU64; VIEWS as usize]; 2],
}

// SAFETY: a list of Direct3D's may be used by any thread, one at a time; whose turn it is with the tape's two ends is said above.
unsafe impl Send for Noting {}
// SAFETY: as above.
unsafe impl Sync for Noting {}

/// What stands for a list object, once it was ever noted: for good, as the list objects are.
pub(crate) struct Stand {
    of: &'static Noting,
    faces: Faces,
}

impl Stand {
    /// For the list object `real`. None: there is no memory for it.
    pub(crate) fn of(real: &Faces) -> Option<Stand> {
        let of: &'static Noting = Box::leak(Box::new(Noting::new(&real.list7, real.list9.as_ref())?));
        let list9: ID3D12GraphicsCommandList9 = Noted { of }.into();
        let faces = Faces { list: list9.cast().ok()?, list7: list9.cast().ok()?, list9: real.list9.is_some().then_some(list9) };
        Some(Stand { of, faces })
    }

    /// The list was opened: from here on [`Self::faces`] are recorded into. False: it is not noted. After [`begins`].
    pub(crate) fn begin(&self) -> bool {
        self.of.begin()
    }

    #[inline]
    pub(crate) fn faces(&self) -> &Faces {
        &self.faces
    }

    /// Waits until the list, which was closed, is, and says how that went. None: it was not. (One thrown away before its close
    /// ends here.)
    pub(crate) fn done(&self) -> Option<Result<()>> {
        if !self.of.closed.load(Acquire) {
            self.of.ends();
        }
        until(|| self.of.through.load(Acquire));
        let said = self.of.said.load(Relaxed);
        (said != OPEN_STILL).then(|| HRESULT(said).ok())
    }

    /// The recording thread goes on with the list itself, which has everything noted so far.
    pub(crate) fn plain(&self) {
        self.of.ends();
        until(|| self.of.through.load(Acquire));
    }
}

/// None is to be noted after all: [`begins`] said so.
pub(crate) fn not_begun() {
    OPEN.store(false, Release);
}

/// # Safety
/// As [`tape::Play`], for a note of `A` and `F`.
unsafe fn plays<A: Copy, F: Fn(&ID3D12GraphicsCommandList7, A) + Copy>(list: *const c_void, at: *const u8) -> usize {
    const { assert!(size_of::<F>() == 0) };
    let list = list.cast_mut();
    // SAFETY: the list the note is for; `F` has no bytes, and one was there when it was noted.
    unsafe {
        let f = std::mem::MaybeUninit::<F>::uninit().assume_init();
        if let Some(list) = ID3D12GraphicsCommandList7::from_raw_borrowed(&list) {
            f(list, tape::read(at));
        }
    }
    tape::one::<A>()
}

/// The same for one that has more behind its arguments.
///
/// # Safety
/// As [`plays`].
unsafe fn plays_long<A: Copy, F: Fn(&ID3D12GraphicsCommandList7, A) + Copy>(list: *const c_void, at: *const u8) -> usize {
    const { assert!(size_of::<F>() == 0) };
    let list = list.cast_mut();
    // SAFETY: as in [`plays`].
    unsafe {
        let f = std::mem::MaybeUninit::<F>::uninit().assume_init();
        let (bytes, args) = tape::read_long(at);
        if let Some(list) = ID3D12GraphicsCommandList7::from_raw_borrowed(&list) {
            f(list, args);
        }
        bytes
    }
}

/// An object as a note names it: by its address.
fn raw<T: Interface>(object: &Ref<T>) -> *mut c_void {
    object.as_ref().map_or(std::ptr::null_mut(), |o| o.as_raw())
}

/// It again.
fn object<T: Interface>(raw: &*mut c_void) -> Option<&T> {
    // SAFETY: an object a list names, which stays until the card has run the list.
    unsafe { T::from_raw_borrowed(raw) }
}

/// Where a copy goes or comes from, without the count of references its type keeps.
type Location = [u64; 6];
const _: () = assert!(size_of::<D3D12_TEXTURE_COPY_LOCATION>() == size_of::<Location>());
/// Barriers: a group, and what one of each kind takes.
type Group = [u64; 2];
const GROUPS: usize = 4;
const _: () = assert!(size_of::<D3D12_BARRIER_GROUP>() == size_of::<Group>());
fn barrier_words(kind: D3D12_BARRIER_TYPE) -> Option<usize> {
    match kind {
        D3D12_BARRIER_TYPE_GLOBAL => Some(size_of::<D3D12_GLOBAL_BARRIER>() / 8),
        D3D12_BARRIER_TYPE_TEXTURE => Some(size_of::<D3D12_TEXTURE_BARRIER>() / 8),
        D3D12_BARRIER_TYPE_BUFFER => Some(size_of::<D3D12_BUFFER_BARRIER>() / 8),
        _ => None,
    }
}
const _: () = assert!(size_of::<D3D12_GLOBAL_BARRIER>().is_multiple_of(8) && size_of::<D3D12_TEXTURE_BARRIER>().is_multiple_of(8) && size_of::<D3D12_BUFFER_BARRIER>().is_multiple_of(8));

impl Noting {
    fn new(real: &ID3D12GraphicsCommandList7, real9: Option<&ID3D12GraphicsCommandList9>) -> Option<Noting> {
        let device = crate::shortmem::repeated("a list's targets", || {
            // SAFETY: plain queries and creations.
            unsafe {
                let mut device: Option<ID3D12Device> = None;
                real.GetDevice(&mut device)?;
                let device = device.ok_or_else(crate::shortmem::no_room)?;
                let heap = |kind, count| device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&D3D12_DESCRIPTOR_HEAP_DESC { Type: kind, NumDescriptors: count, ..Default::default() });
                let heaps = [heap(D3D12_DESCRIPTOR_HEAP_TYPE_RTV, VIEWS)?, heap(D3D12_DESCRIPTOR_HEAP_TYPE_DSV, VIEWS)?];
                let steps = [D3D12_DESCRIPTOR_HEAP_TYPE_RTV, D3D12_DESCRIPTOR_HEAP_TYPE_DSV].map(|kind| device.GetDescriptorHandleIncrementSize(kind) as usize);
                Ok(Targets { device, heaps, steps, next: Cell::new([0; 2]), upto: [const { [const { AtomicU64::new(0) }; VIEWS as usize] }; 2] })
            }
        });
        Some(Noting {
            real: real.clone(),
            real9: real9.cloned(),
            targets: device.ok()?,
            tape: Tape::new(),
            closed: AtomicBool::new(true),
            through: AtomicBool::new(true),
            said: AtomicI32::new(0),
            float: AtomicU32::new(0),
        })
    }

    /// Copies of the views of targets a call names, which the card's driver reads at the call: whoever made them makes others in
    /// their place behind it. They stay until the note is carried out. None: more than there are places.
    fn targets(&self, colours: &[D3D12_CPU_DESCRIPTOR_HANDLE], depth: Option<D3D12_CPU_DESCRIPTOR_HANDLE>) -> Option<([D3D12_CPU_DESCRIPTOR_HANDLE; COLOURS], Option<D3D12_CPU_DESCRIPTOR_HANDLE>)> {
        if colours.len() > COLOURS || self.closed.load(Relaxed) {
            return None;
        }
        let t = &self.targets;
        let copy = |kind: usize, from: D3D12_CPU_DESCRIPTOR_HANDLE| {
            let mut next = t.next.get();
            let at = next[kind];
            next[kind] = (at + 1) % VIEWS as usize;
            t.next.set(next);
            // The note that names what lies there, the last time round.
            // (Or all there are: what is counted below is more than that note takes.)
            let upto = t.upto[kind][at].load(Relaxed).min(self.tape.written());
            until(|| self.tape.played() >= upto);
            // (This call's note is not written yet: it ends before this.)
            t.upto[kind][at].store(self.tape.written() + tape::LONGEST, Relaxed);
            // SAFETY: a place of our heap that nobody reads, and a view of the caller's.
            unsafe {
                let mut to = t.heaps[kind].GetCPUDescriptorHandleForHeapStart();
                to.ptr += at * t.steps[kind];
                t.device.CopyDescriptorsSimple(1, to, from, [D3D12_DESCRIPTOR_HEAP_TYPE_RTV, D3D12_DESCRIPTOR_HEAP_TYPE_DSV][kind]);
                to
            }
        };
        let mut to = [D3D12_CPU_DESCRIPTOR_HANDLE::default(); COLOURS];
        for (to, from) in to.iter_mut().zip(colours) {
            *to = copy(0, *from);
        }
        Some((to, depth.map(|from| copy(1, from))))
    }

    /// The list was begun anew, and is noted from here on. `false`: there is no carrier, and it is not.
    fn begin(&'static self) -> bool {
        let Some(c) = carrier() else {
            OPEN.store(false, Release);
            return false;
        };
        debug_assert!(self.through.load(Acquire));
        self.tape.begin();
        self.float.store(float_mode(), Relaxed);
        self.said.store(OPEN_STILL, Relaxed);
        self.closed.store(false, Relaxed);
        self.through.store(false, Relaxed);
        LISTS.fetch_add(1, Relaxed);
        c.lists.lock().unwrap_or_else(PoisonError::into_inner).push_back(self);
        fence(SeqCst);
        c.wake();
        true
    }

    /// Nothing is noted of it any more.
    fn ends(&self) {
        self.closed.store(true, SeqCst);
        fence(SeqCst);
        if let Some(Some(c)) = CARRIER.get() {
            c.wake();
        }
        OPEN.store(false, Release);
    }

    /// The list itself, once all that was noted is done, for the calling thread's next call.
    fn now(&self) -> &ID3D12GraphicsCommandList7 {
        let upto = self.tape.written();
        until(|| self.tape.played() >= upto);
        MADE_NOW.fetch_add(1, Relaxed);
        &self.real
    }

    #[inline]
    fn tell(&self, bytes: usize) {
        // (One thread notes at a time: no need to lock the line for it.)
        BYTES.store(BYTES.load(Relaxed) + bytes as u64, Relaxed);
        if let Some(Some(c)) = CARRIER.get() {
            c.wake();
        }
    }

    #[inline]
    fn note<A: Copy, F: Fn(&ID3D12GraphicsCommandList7, A) + Copy>(&self, args: A, f: F) {
        // (After its end, by somebody who still has what stood for the list.)
        if self.closed.load(Relaxed) {
            return f(self.now(), args);
        }
        self.tape.write(plays::<A, F>, args);
        self.tell(size_of::<A>() + 8);
    }

    /// The same for a method of the newer list, where there is one.
    fn note9<A: Copy, F: Fn(&ID3D12GraphicsCommandList9, A) + Copy>(&self, args: A, f: F) {
        let of = std::ptr::from_ref(self) as usize;
        self.note((of, args, f), |_, (of, args, f)| {
            // SAFETY: it stays for good ([`Stand::of`]).
            if let Some(list) = unsafe { &(*(of as *const Noting)).real9 } {
                f(list, args);
            }
        });
    }

    /// As [`Self::note`] with `count` items behind it; `with` makes the arguments out of where those are. `false`: no page
    /// holds it.
    fn note_with<T: Copy, A: Copy, F: Fn(&ID3D12GraphicsCommandList7, A) + Copy>(&self, items: *const T, count: u32, with: impl FnOnce(*const T) -> A, _: F) -> bool {
        if self.closed.load(Relaxed) {
            return false;
        }
        let kept = tape::all(items, count);
        let Some(mut note) = self.tape.long::<A>(kept) else { return false };
        let items = note.keep(items, count);
        note.done(plays_long::<A, F>, with(items));
        self.tell(size_of::<A>() + 16 + kept);
        true
    }

    fn finish<A: Copy, F: Fn(&ID3D12GraphicsCommandList7, A) + Copy>(&self, note: tape::Long<'_>, args: A, _: F, kept: usize) {
        note.done(plays_long::<A, F>, args);
        self.tell(size_of::<A>() + 16 + kept);
    }
}

/// How many of a number that may stand with nothing.
fn some<T>(at: *const T) -> Option<*const T> {
    (!at.is_null()).then_some(at)
}

/// What a pointer that may be nought shows.
///
/// # Safety
/// It is nought or shows a `T`.
unsafe fn shown<T: Copy>(at: *const T) -> Option<T> {
    // SAFETY: by contract.
    unsafe { at.as_ref() }.copied()
}

impl ID3D12Object_Impl for Noted_Impl {
    fn GetPrivateData(&self, guid: *const GUID, size: *mut u32, data: *mut c_void) -> Result<()> {
        // SAFETY (all of the file from here on): the caller's arguments, on the list they are for, or a copy of them.
        unsafe { self.of.now().GetPrivateData(guid, size, some(data.cast_const()).map(|p| p.cast_mut())) }
    }
    fn SetPrivateData(&self, guid: *const GUID, size: u32, data: *const c_void) -> Result<()> {
        unsafe { self.of.now().SetPrivateData(guid, size, some(data)) }
    }
    fn SetPrivateDataInterface(&self, guid: *const GUID, data: Ref<IUnknown>) -> Result<()> {
        unsafe { self.of.now().SetPrivateDataInterface(guid, data.as_ref()) }
    }
    fn SetName(&self, name: &PCWSTR) -> Result<()> {
        unsafe { self.of.now().SetName(*name) }
    }
}

impl ID3D12DeviceChild_Impl for Noted_Impl {
    fn GetDevice(&self, id: *const GUID, device: *mut *mut c_void) -> Result<()> {
        // (It depends on nothing that was noted.)
        unsafe { (Interface::vtable(&self.of.real).base__.base__.base__.base__.base__.base__.base__.base__.base__.GetDevice)(self.of.real.as_raw(), id, device).ok() }
    }
}

impl ID3D12CommandList_Impl for Noted_Impl {
    fn GetType(&self) -> D3D12_COMMAND_LIST_TYPE {
        unsafe { self.of.real.GetType() }
    }
}

impl ID3D12GraphicsCommandList_Impl for Noted_Impl {
    fn Close(&self) -> Result<()> {
        let of = self.of;
        if of.closed.load(Relaxed) {
            return unsafe { of.now().Close() };
        }
        of.note(std::ptr::from_ref(of) as usize, |l, of: usize| unsafe {
            // SAFETY: it stays for good ([`Noting::of`]).
            let of = &*(of as *const Noting);
            of.said.store(l.Close().err().map_or(0, |e| e.code().0), Relaxed);
        });
        of.ends();
        Ok(())
    }
    fn Reset(&self, _: Ref<ID3D12CommandAllocator>, _: Ref<ID3D12PipelineState>) -> Result<()> {
        // (Who keeps the lists begins them anew, and has them themselves.)
        Err(E_NOTIMPL.into())
    }
    fn ClearState(&self, state: Ref<ID3D12PipelineState>) {
        unsafe { self.of.now().ClearState(state.as_ref()) }
    }
    fn DrawInstanced(&self, a: u32, b: u32, c: u32, d: u32) {
        self.of.note((a, b, c, d), |l, (a, b, c, d)| unsafe { l.DrawInstanced(a, b, c, d) });
    }
    fn DrawIndexedInstanced(&self, a: u32, b: u32, c: u32, d: i32, e: u32) {
        self.of.note((a, b, c, d, e), |l, (a, b, c, d, e)| unsafe { l.DrawIndexedInstanced(a, b, c, d, e) });
    }
    fn Dispatch(&self, x: u32, y: u32, z: u32) {
        self.of.note((x, y, z), |l, (x, y, z)| unsafe { l.Dispatch(x, y, z) });
    }
    fn CopyBufferRegion(&self, to: Ref<ID3D12Resource>, to_at: u64, from: Ref<ID3D12Resource>, from_at: u64, bytes: u64) {
        self.of.note((raw(&to), to_at, raw(&from), from_at, bytes), |l, (to, to_at, from, from_at, bytes)| unsafe {
            l.CopyBufferRegion(object::<ID3D12Resource>(&to), to_at, object::<ID3D12Resource>(&from), from_at, bytes);
        });
    }
    fn CopyTextureRegion(&self, to: *const D3D12_TEXTURE_COPY_LOCATION, x: u32, y: u32, z: u32, from: *const D3D12_TEXTURE_COPY_LOCATION, part: *const D3D12_BOX) {
        let args = unsafe { (to.cast::<Location>().read(), [x, y, z], from.cast::<Location>().read(), shown(part)) };
        self.of.note(args, |l, (to, [x, y, z], from, part)| unsafe {
            l.CopyTextureRegion((&raw const to).cast(), x, y, z, (&raw const from).cast(), part.as_ref().map(std::ptr::from_ref));
        });
    }
    fn CopyResource(&self, to: Ref<ID3D12Resource>, from: Ref<ID3D12Resource>) {
        self.of.note((raw(&to), raw(&from)), |l, (to, from)| unsafe { l.CopyResource(object::<ID3D12Resource>(&to), object::<ID3D12Resource>(&from)) });
    }
    fn CopyTiles(&self, tiled: Ref<ID3D12Resource>, at: *const D3D12_TILED_RESOURCE_COORDINATE, size: *const D3D12_TILE_REGION_SIZE, buffer: Ref<ID3D12Resource>, offset: u64, flags: D3D12_TILE_COPY_FLAGS) {
        unsafe { self.of.now().CopyTiles(tiled.as_ref(), at, size, buffer.as_ref(), offset, flags) }
    }
    fn ResolveSubresource(&self, to: Ref<ID3D12Resource>, to_part: u32, from: Ref<ID3D12Resource>, from_part: u32, format: DXGI_FORMAT) {
        unsafe { self.of.now().ResolveSubresource(to.as_ref(), to_part, from.as_ref(), from_part, format) }
    }
    fn IASetPrimitiveTopology(&self, topology: D3D_PRIMITIVE_TOPOLOGY) {
        self.of.note(topology, |l, topology| unsafe { l.IASetPrimitiveTopology(topology) });
    }
    fn RSSetViewports(&self, count: u32, all: *const D3D12_VIEWPORT) {
        let noted = self.of.note_with(all, count, |all| (all, count), |l, (all, count): (*const D3D12_VIEWPORT, u32)| unsafe { l.RSSetViewports(slice(all, count)) });
        if !noted {
            unsafe { self.of.now().RSSetViewports(slice(all, count)) }
        }
    }
    fn RSSetScissorRects(&self, count: u32, all: *const RECT) {
        let noted = self.of.note_with(all, count, |all| (all, count), |l, (all, count): (*const RECT, u32)| unsafe { l.RSSetScissorRects(slice(all, count)) });
        if !noted {
            unsafe { self.of.now().RSSetScissorRects(slice(all, count)) }
        }
    }
    fn OMSetBlendFactor(&self, factor: *const f32) {
        let factor = unsafe { shown(factor.cast::<[f32; 4]>()) };
        self.of.note(factor, |l, factor| unsafe { l.OMSetBlendFactor(factor.as_ref()) });
    }
    fn OMSetStencilRef(&self, value: u32) {
        self.of.note(value, |l, value| unsafe { l.OMSetStencilRef(value) });
    }
    fn SetPipelineState(&self, state: Ref<ID3D12PipelineState>) {
        // (An object's first bind has its turn while the caller is in it: `crate::pipeline::live`.)
        if FIRST.get() {
            return unsafe { self.of.now().SetPipelineState(state.as_ref()) };
        }
        self.of.note(raw(&state), |l, state| unsafe { l.SetPipelineState(object::<ID3D12PipelineState>(&state)) });
    }
    fn ResourceBarrier(&self, count: u32, all: *const D3D12_RESOURCE_BARRIER) {
        // (As words: without the count of references its type keeps.)
        type Given = (*const [u64; 4], u32);
        const { assert!(size_of::<D3D12_RESOURCE_BARRIER>() == size_of::<[u64; 4]>()) };
        let set = |l: &ID3D12GraphicsCommandList7, (all, count): Given| unsafe { l.ResourceBarrier(slice(all.cast(), count)) };
        if !self.of.note_with(all.cast::<[u64; 4]>(), count, |all| (all, count), set) {
            set(self.of.now(), (all.cast(), count));
        }
    }
    fn ExecuteBundle(&self, list: Ref<ID3D12GraphicsCommandList>) {
        unsafe { self.of.now().ExecuteBundle(list.as_ref()) }
    }
    fn SetDescriptorHeaps(&self, count: u32, all: *const Option<ID3D12DescriptorHeap>) {
        let noted = self.of.note_with(all.cast::<usize>(), count, |all| (all, count), |l, (all, count): (*const usize, u32)| unsafe { l.SetDescriptorHeaps(slice(all.cast(), count)) });
        if !noted {
            unsafe { self.of.now().SetDescriptorHeaps(slice(all, count)) }
        }
    }
    fn SetComputeRootSignature(&self, signature: Ref<ID3D12RootSignature>) {
        self.of.note(raw(&signature), |l, signature| unsafe { l.SetComputeRootSignature(object::<ID3D12RootSignature>(&signature)) });
    }
    fn SetGraphicsRootSignature(&self, signature: Ref<ID3D12RootSignature>) {
        self.of.note(raw(&signature), |l, signature| unsafe { l.SetGraphicsRootSignature(object::<ID3D12RootSignature>(&signature)) });
    }
    fn SetComputeRootDescriptorTable(&self, n: u32, table: &D3D12_GPU_DESCRIPTOR_HANDLE) {
        self.of.note((n, *table), |l, (n, table)| unsafe { l.SetComputeRootDescriptorTable(n, table) });
    }
    fn SetGraphicsRootDescriptorTable(&self, n: u32, table: &D3D12_GPU_DESCRIPTOR_HANDLE) {
        self.of.note((n, *table), |l, (n, table)| unsafe { l.SetGraphicsRootDescriptorTable(n, table) });
    }
    fn SetComputeRoot32BitConstant(&self, n: u32, word: u32, at: u32) {
        self.of.note((n, word, at), |l, (n, word, at)| unsafe { l.SetComputeRoot32BitConstant(n, word, at) });
    }
    fn SetGraphicsRoot32BitConstant(&self, n: u32, word: u32, at: u32) {
        self.of.note((n, word, at), |l, (n, word, at)| unsafe { l.SetGraphicsRoot32BitConstant(n, word, at) });
    }
    fn SetComputeRoot32BitConstants(&self, n: u32, count: u32, words: *const c_void, at: u32) {
        let noted = self.of.note_with(words.cast::<u32>(), count, |words| (n, count, words, at), |l, (n, count, words, at): (u32, u32, *const u32, u32)| unsafe {
            l.SetComputeRoot32BitConstants(n, count, words.cast(), at);
        });
        if !noted {
            unsafe { self.of.now().SetComputeRoot32BitConstants(n, count, words, at) }
        }
    }
    fn SetGraphicsRoot32BitConstants(&self, n: u32, count: u32, words: *const c_void, at: u32) {
        let noted = self.of.note_with(words.cast::<u32>(), count, |words| (n, count, words, at), |l, (n, count, words, at): (u32, u32, *const u32, u32)| unsafe {
            l.SetGraphicsRoot32BitConstants(n, count, words.cast(), at);
        });
        if !noted {
            unsafe { self.of.now().SetGraphicsRoot32BitConstants(n, count, words, at) }
        }
    }
    fn SetComputeRootConstantBufferView(&self, n: u32, at: u64) {
        self.of.note((n, at), |l, (n, at)| unsafe { l.SetComputeRootConstantBufferView(n, at) });
    }
    fn SetGraphicsRootConstantBufferView(&self, n: u32, at: u64) {
        self.of.note((n, at), |l, (n, at)| unsafe { l.SetGraphicsRootConstantBufferView(n, at) });
    }
    fn SetComputeRootShaderResourceView(&self, n: u32, at: u64) {
        self.of.note((n, at), |l, (n, at)| unsafe { l.SetComputeRootShaderResourceView(n, at) });
    }
    fn SetGraphicsRootShaderResourceView(&self, n: u32, at: u64) {
        self.of.note((n, at), |l, (n, at)| unsafe { l.SetGraphicsRootShaderResourceView(n, at) });
    }
    fn SetComputeRootUnorderedAccessView(&self, n: u32, at: u64) {
        self.of.note((n, at), |l, (n, at)| unsafe { l.SetComputeRootUnorderedAccessView(n, at) });
    }
    fn SetGraphicsRootUnorderedAccessView(&self, n: u32, at: u64) {
        self.of.note((n, at), |l, (n, at)| unsafe { l.SetGraphicsRootUnorderedAccessView(n, at) });
    }
    fn IASetIndexBuffer(&self, view: *const D3D12_INDEX_BUFFER_VIEW) {
        let view = unsafe { shown(view) };
        self.of.note(view, |l, view| unsafe { l.IASetIndexBuffer(view.as_ref().map(std::ptr::from_ref)) });
    }
    fn IASetVertexBuffers(&self, first: u32, count: u32, all: *const D3D12_VERTEX_BUFFER_VIEW) {
        type Given = (u32, u32, *const D3D12_VERTEX_BUFFER_VIEW);
        // (By the function itself: without views the slots are emptied, and the count says how many.)
        let set = |l: &ID3D12GraphicsCommandList7, (first, count, all): Given| unsafe {
            (l.vtable().base__.base__.base__.base__.base__.base__.base__.IASetVertexBuffers)(l.as_raw(), first, count, all);
        };
        if !self.of.note_with(all, count, |all| (first, count, all), set) {
            set(self.of.now(), (first, count, all));
        }
    }
    fn SOSetTargets(&self, first: u32, count: u32, all: *const D3D12_STREAM_OUTPUT_BUFFER_VIEW) {
        unsafe { (self.of.now().vtable().base__.base__.base__.base__.base__.base__.base__.SOSetTargets)(self.of.real.as_raw(), first, count, all) }
    }
    fn OMSetRenderTargets(&self, count: u32, targets: *const D3D12_CPU_DESCRIPTOR_HANDLE, in_a_row: BOOL, depth: *const D3D12_CPU_DESCRIPTOR_HANDLE) {
        // (Only one is given of those that lie in a row.)
        let given = if in_a_row.as_bool() { count.min(1) } else { count };
        let depth = unsafe { shown(depth) };
        // (Views that lie in a row: nobody here binds them so.)
        let views = if in_a_row.as_bool() || targets.is_null() && count != 0 { None } else { self.of.targets(unsafe { slice(targets, count) }, depth) };
        let Some((copies, depth)) = views else {
            return unsafe { self.of.now().OMSetRenderTargets(count, some(targets), in_a_row.as_bool(), depth.as_ref().map(std::ptr::from_ref)) };
        };
        let targets = if count == 0 { std::ptr::null() } else { copies.as_ptr() };
        type Given = (u32, *const D3D12_CPU_DESCRIPTOR_HANDLE, bool, Option<D3D12_CPU_DESCRIPTOR_HANDLE>);
        let set = |l: &ID3D12GraphicsCommandList7, (count, targets, in_a_row, depth): Given| unsafe {
            l.OMSetRenderTargets(count, some(targets), in_a_row, depth.as_ref().map(std::ptr::from_ref));
        };
        if !self.of.note_with(targets, given, |targets| (count, targets, in_a_row.as_bool(), depth), set) {
            set(self.of.now(), (count, targets, in_a_row.as_bool(), depth));
        }
    }
    fn ClearDepthStencilView(&self, view: &D3D12_CPU_DESCRIPTOR_HANDLE, flags: D3D12_CLEAR_FLAGS, depth: f32, stencil: u8, count: u32, parts: *const RECT) {
        let Some((_, Some(view))) = self.of.targets(&[], Some(*view)) else {
            return unsafe { self.of.now().ClearDepthStencilView(*view, flags, depth, stencil, some(parts).map(|parts| slice(parts, count))) };
        };
        type Given = (D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_CLEAR_FLAGS, f32, u8, u32, *const RECT);
        let clear = |l: &ID3D12GraphicsCommandList7, (view, flags, depth, stencil, count, parts): Given| unsafe {
            l.ClearDepthStencilView(view, flags, depth, stencil, some(parts).map(|parts| slice(parts, count)));
        };
        if !self.of.note_with(parts, count, |parts| (view, flags, depth, stencil, count, parts), clear) {
            clear(self.of.now(), (view, flags, depth, stencil, count, parts));
        }
    }
    fn ClearRenderTargetView(&self, view: &D3D12_CPU_DESCRIPTOR_HANDLE, colour: *const f32, count: u32, parts: *const RECT) {
        let colour = unsafe { colour.cast::<[f32; 4]>().read() };
        let Some(([view, ..], _)) = self.of.targets(&[*view], None) else {
            return unsafe { self.of.now().ClearRenderTargetView(*view, &colour, some(parts).map(|parts| slice(parts, count))) };
        };
        type Given = (D3D12_CPU_DESCRIPTOR_HANDLE, [f32; 4], u32, *const RECT);
        let clear = |l: &ID3D12GraphicsCommandList7, (view, colour, count, parts): Given| unsafe {
            l.ClearRenderTargetView(view, &colour, some(parts).map(|parts| slice(parts, count)));
        };
        if !self.of.note_with(parts, count, |parts| (view, colour, count, parts), clear) {
            clear(self.of.now(), (view, colour, count, parts));
        }
    }
    fn ClearUnorderedAccessViewUint(&self, gpu: &D3D12_GPU_DESCRIPTOR_HANDLE, cpu: &D3D12_CPU_DESCRIPTOR_HANDLE, resource: Ref<ID3D12Resource>, values: *const u32, count: u32, parts: *const RECT) {
        unsafe { self.of.now().ClearUnorderedAccessViewUint(*gpu, *cpu, resource.as_ref(), &*values.cast(), slice(parts, count)) }
    }
    fn ClearUnorderedAccessViewFloat(&self, gpu: &D3D12_GPU_DESCRIPTOR_HANDLE, cpu: &D3D12_CPU_DESCRIPTOR_HANDLE, resource: Ref<ID3D12Resource>, values: *const f32, count: u32, parts: *const RECT) {
        unsafe { self.of.now().ClearUnorderedAccessViewFloat(*gpu, *cpu, resource.as_ref(), &*values.cast(), slice(parts, count)) }
    }
    fn DiscardResource(&self, resource: Ref<ID3D12Resource>, part: *const D3D12_DISCARD_REGION) {
        unsafe { self.of.now().DiscardResource(resource.as_ref(), some(part)) }
    }
    fn BeginQuery(&self, heap: Ref<ID3D12QueryHeap>, kind: D3D12_QUERY_TYPE, n: u32) {
        self.of.note((raw(&heap), kind, n), |l, (heap, kind, n)| unsafe { l.BeginQuery(object::<ID3D12QueryHeap>(&heap), kind, n) });
    }
    fn EndQuery(&self, heap: Ref<ID3D12QueryHeap>, kind: D3D12_QUERY_TYPE, n: u32) {
        self.of.note((raw(&heap), kind, n), |l, (heap, kind, n)| unsafe { l.EndQuery(object::<ID3D12QueryHeap>(&heap), kind, n) });
    }
    fn ResolveQueryData(&self, heap: Ref<ID3D12QueryHeap>, kind: D3D12_QUERY_TYPE, first: u32, count: u32, to: Ref<ID3D12Resource>, at: u64) {
        self.of.note((raw(&heap), kind, first, count, raw(&to), at), |l, (heap, kind, first, count, to, at)| unsafe {
            l.ResolveQueryData(object::<ID3D12QueryHeap>(&heap), kind, first, count, object::<ID3D12Resource>(&to), at);
        });
    }
    fn SetPredication(&self, buffer: Ref<ID3D12Resource>, at: u64, what: D3D12_PREDICATION_OP) {
        unsafe { self.of.now().SetPredication(buffer.as_ref(), at, what) }
    }
    fn SetMarker(&self, metadata: u32, data: *const c_void, size: u32) {
        unsafe { self.of.now().SetMarker(metadata, some(data), size) }
    }
    fn BeginEvent(&self, metadata: u32, data: *const c_void, size: u32) {
        unsafe { self.of.now().BeginEvent(metadata, some(data), size) }
    }
    fn EndEvent(&self) {
        unsafe { self.of.now().EndEvent() }
    }
    fn ExecuteIndirect(&self, signature: Ref<ID3D12CommandSignature>, most: u32, arguments: Ref<ID3D12Resource>, at: u64, count: Ref<ID3D12Resource>, count_at: u64) {
        self.of.note((raw(&signature), most, raw(&arguments), at, raw(&count), count_at), |l, (signature, most, arguments, at, count, count_at)| unsafe {
            l.ExecuteIndirect(object::<ID3D12CommandSignature>(&signature), most, object::<ID3D12Resource>(&arguments), at, object::<ID3D12Resource>(&count), count_at);
        });
    }
}

/// `count` items there; none for nought.
///
/// # Safety
/// `at` is nought or shows so many, for as long as the slice is used.
unsafe fn slice<'a, T>(at: *const T, count: u32) -> &'a [T] {
    // SAFETY: by contract.
    if at.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(at, count as usize) } }
}

impl ID3D12GraphicsCommandList1_Impl for Noted_Impl {
    fn AtomicCopyBufferUINT(&self, to: Ref<ID3D12Resource>, to_at: u64, from: Ref<ID3D12Resource>, from_at: u64, count: u32, on: *const Option<ID3D12Resource>, parts: *const D3D12_SUBRESOURCE_RANGE_UINT64) {
        unsafe { self.of.now().AtomicCopyBufferUINT(to.as_ref(), to_at, from.as_ref(), from_at, count, on, parts) }
    }
    fn AtomicCopyBufferUINT64(&self, to: Ref<ID3D12Resource>, to_at: u64, from: Ref<ID3D12Resource>, from_at: u64, count: u32, on: *const Option<ID3D12Resource>, parts: *const D3D12_SUBRESOURCE_RANGE_UINT64) {
        unsafe { self.of.now().AtomicCopyBufferUINT64(to.as_ref(), to_at, from.as_ref(), from_at, count, on, parts) }
    }
    fn OMSetDepthBounds(&self, least: f32, most: f32) {
        self.of.note((least, most), |l, (least, most)| unsafe { l.OMSetDepthBounds(least, most) });
    }
    fn SetSamplePositions(&self, a_pixel: u32, pixels: u32, all: *const D3D12_SAMPLE_POSITION) {
        unsafe { self.of.now().SetSamplePositions(a_pixel, pixels, all) }
    }
    fn ResolveSubresourceRegion(&self, to: Ref<ID3D12Resource>, to_part: u32, x: u32, y: u32, from: Ref<ID3D12Resource>, from_part: u32, part: *const RECT, format: DXGI_FORMAT, mode: D3D12_RESOLVE_MODE) {
        unsafe { self.of.now().ResolveSubresourceRegion(to.as_ref(), to_part, x, y, from.as_ref(), from_part, some(part), format, mode) }
    }
    fn SetViewInstanceMask(&self, mask: u32) {
        unsafe { self.of.now().SetViewInstanceMask(mask) }
    }
}

impl ID3D12GraphicsCommandList2_Impl for Noted_Impl {
    fn WriteBufferImmediate(&self, count: u32, all: *const D3D12_WRITEBUFFERIMMEDIATE_PARAMETER, modes: *const D3D12_WRITEBUFFERIMMEDIATE_MODE) {
        if count != 1 || all.is_null() {
            // SAFETY: the caller's.
            return unsafe { self.of.now().WriteBufferImmediate(count, all, some(modes)) };
        }
        // SAFETY: the caller's: one of each, but for the kind that may be left out.
        let (write, mode) = unsafe { (*all, shown(modes)) };
        self.of.note((write, mode), |l, (write, mode)| unsafe { l.WriteBufferImmediate(1, &write, mode.as_ref().map(std::ptr::from_ref)) });
    }
}

impl ID3D12GraphicsCommandList3_Impl for Noted_Impl {
    fn SetProtectedResourceSession(&self, session: Ref<ID3D12ProtectedResourceSession>) {
        unsafe { self.of.now().SetProtectedResourceSession(session.as_ref()) }
    }
}

impl ID3D12GraphicsCommandList4_Impl for Noted_Impl {
    fn BeginRenderPass(&self, count: u32, targets: *const D3D12_RENDER_PASS_RENDER_TARGET_DESC, depth: *const D3D12_RENDER_PASS_DEPTH_STENCIL_DESC, flags: D3D12_RENDER_PASS_FLAGS) {
        unsafe { self.of.now().BeginRenderPass(some(targets).map(|targets| slice(targets, count)), some(depth), flags) }
    }
    fn EndRenderPass(&self) {
        unsafe { self.of.now().EndRenderPass() }
    }
    fn InitializeMetaCommand(&self, command: Ref<ID3D12MetaCommand>, data: *const c_void, bytes: usize) {
        unsafe { self.of.now().InitializeMetaCommand(command.as_ref(), some(data), bytes) }
    }
    fn ExecuteMetaCommand(&self, command: Ref<ID3D12MetaCommand>, data: *const c_void, bytes: usize) {
        unsafe { self.of.now().ExecuteMetaCommand(command.as_ref(), some(data), bytes) }
    }
    fn BuildRaytracingAccelerationStructure(&self, of: *const D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC, count: u32, sizes: *const D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC) {
        unsafe { self.of.now().BuildRaytracingAccelerationStructure(of, some(sizes).map(|sizes| slice(sizes, count))) }
    }
    fn EmitRaytracingAccelerationStructurePostbuildInfo(&self, what: *const D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC, count: u32, of: *const u64) {
        unsafe { self.of.now().EmitRaytracingAccelerationStructurePostbuildInfo(what, slice(of, count)) }
    }
    fn CopyRaytracingAccelerationStructure(&self, to: u64, from: u64, how: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE) {
        self.of.note((to, from, how), |l, (to, from, how)| unsafe { l.CopyRaytracingAccelerationStructure(to, from, how) });
    }
    fn SetPipelineState1(&self, state: Ref<ID3D12StateObject>) {
        unsafe { self.of.now().SetPipelineState1(state.as_ref()) }
    }
    fn DispatchRays(&self, of: *const D3D12_DISPATCH_RAYS_DESC) {
        unsafe { self.of.now().DispatchRays(of) }
    }
}

impl ID3D12GraphicsCommandList5_Impl for Noted_Impl {
    fn RSSetShadingRate(&self, rate: D3D12_SHADING_RATE, combiners: *const D3D12_SHADING_RATE_COMBINER) {
        unsafe { self.of.now().RSSetShadingRate(rate, some(combiners)) }
    }
    fn RSSetShadingRateImage(&self, image: Ref<ID3D12Resource>) {
        unsafe { self.of.now().RSSetShadingRateImage(image.as_ref()) }
    }
}

impl ID3D12GraphicsCommandList6_Impl for Noted_Impl {
    fn DispatchMesh(&self, x: u32, y: u32, z: u32) {
        self.of.note((x, y, z), |l, (x, y, z)| unsafe { l.DispatchMesh(x, y, z) });
    }
}

impl ID3D12GraphicsCommandList7_Impl for Noted_Impl {
    fn Barrier(&self, count: u32, groups: *const D3D12_BARRIER_GROUP) {
        let all = unsafe { slice(groups, count) };
        let its = |g: &D3D12_BARRIER_GROUP| barrier_words(g.Type).map(|words| words * g.NumBarriers as usize);
        // (The three kinds' pointers are one.)
        let at = |g: &D3D12_BARRIER_GROUP| unsafe { g.Anonymous.pGlobalBarriers }.cast::<u64>();
        let kept = all.iter().map(its).try_fold(0usize, |sum, words| Some(sum + words? * 8));
        let note = kept.filter(|_| all.len() <= GROUPS && !self.of.closed.load(Relaxed)).and_then(|kept| self.of.tape.long::<(u32, [Group; GROUPS])>(kept).map(|note| (kept, note)));
        let Some((kept, mut note)) = note else { return unsafe { self.of.now().Barrier(all) } };
        let mut noted = [Group::default(); GROUPS];
        for (g, to) in all.iter().zip(&mut noted) {
            let mut group = unsafe { std::mem::transmute_copy::<D3D12_BARRIER_GROUP, D3D12_BARRIER_GROUP>(g) };
            group.Anonymous.pGlobalBarriers = note.keep(at(g), its(g).unwrap_or(0) as u32).cast();
            *to = unsafe { std::mem::transmute::<D3D12_BARRIER_GROUP, Group>(group) };
        }
        fn put(l: &ID3D12GraphicsCommandList7, (count, groups): (u32, [Group; GROUPS])) {
            unsafe { l.Barrier(slice(groups.as_ptr().cast(), count)) }
        }
        self.of.finish(note, (count, noted), put, kept);
    }
}


impl ID3D12GraphicsCommandList8_Impl for Noted_Impl {
    fn OMSetFrontAndBackStencilRef(&self, front: u32, back: u32) {
        if self.of.real9.is_some() {
            self.of.note9((front, back), |l, (front, back)| unsafe { l.OMSetFrontAndBackStencilRef(front, back) });
        }
    }
}

impl ID3D12GraphicsCommandList9_Impl for Noted_Impl {
    fn RSSetDepthBias(&self, bias: f32, clamp: f32, slope: f32) {
        if self.of.real9.is_some() {
            self.of.note9((bias, clamp, slope), |l, (bias, clamp, slope)| unsafe { l.RSSetDepthBias(bias, clamp, slope) });
        }
    }
    fn IASetIndexBufferStripCutValue(&self, value: D3D12_INDEX_BUFFER_STRIP_CUT_VALUE) {
        if self.of.real9.is_some() {
            self.of.note9(value, |l, value| unsafe { l.IASetIndexBufferStripCutValue(value) });
        }
    }
}

#[cfg(test)]
mod tests;
