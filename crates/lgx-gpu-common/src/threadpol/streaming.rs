//! The title's two streaming threads on a PC with few processors (`LARP_STREAM_MANAGED`, and the player's `managed_loading`).
//!
//! Its streamer sends every batch of reads and takes every finished one; its loader makes models
//! and textures of them and puts them in place. The console has processors for them alone, so the
//! title gives them the lowest priorities it uses, idle and below normal. Here they share the
//! processors with everything else: with all of them busy the two stood ready without one for half
//! of the time, on six cores.
//!
//! So while loads are overdue ([`lift`], from `pager::needed::managed`), and only up to [`FEW`] processors,
//! the streamer runs above normal and the loader at normal ([`Which::level`]). The loader works in long
//! stretches, so never above. (Raised all the time they brought the world in time and took nearly 5 ms a frame.)
//!
//! **Neither may be raised all the time**, since the loops of both can turn without a wait:
//! - the streamer's waits only when it has nothing to send. With every batch it may have on its way
//!   it asks for the oldest one's status over and over;
//! - the loader's waits only when no load is short of memory or of a read.
//!
//! At their own low priorities that costs nobody anything; raised it would hold a processor for as
//! long as the drive takes. So each gets the title's own priority back once it has turned like that
//! for a moment ([`Which::patience`]), and the layer's storage worker raises both again as the
//! oldest batch is done ([`batch_done`]), which is what they wait for. A wait in the poll itself is
//! no way out: the streamer polls with a lock held that the loader needs.
//!
//! No lock is taken here: a thread that is put off its processor right after its priority went down
//! would keep it from a storage worker, which holds the scheduler's.

use std::cell::Cell;
use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed, Ordering::SeqCst};
use std::time::{Duration, Instant};

/// The most for which `LARP_STREAM_MANAGED` is set up by itself, and the most where it is asked for.
const FEW: usize = 8;
const FEW_ASKED: usize = 11;
/// A look this long after the one before means that the thread paused.
const PAUSE: Duration = Duration::from_micros(200);

/// `LARP_STREAM_MANAGED`, or without it the player's choice (`managed_loading`): `Auto` where that is on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Asked {
    Off,
    Auto,
    On,
}

/// What the variable's text asks for; `None` for one that is none of its values, which leaves it to the
/// setting.
fn managed_asked(value: &str) -> Option<Asked> {
    let is = |words: &[&str]| words.iter().any(|w| value.trim().eq_ignore_ascii_case(w));
    if is(&["auto"]) {
        Some(Asked::Auto)
    } else if is(&["1", "on", "true", "yes"]) {
        Some(Asked::On)
    } else {
        is(&["0", "off", "false", "no"]).then_some(Asked::Off)
    }
}

/// Whether the variable's text turns it on or off, for the settings, whose row it holds.
pub fn managed_by_variable(text: &str) -> Option<bool> {
    managed_asked(text).map(|a| a != Asked::Off)
}

fn manages(asked: Asked, logical: usize) -> bool {
    match asked {
        Asked::Off => false,
        Asked::Auto => logical <= FEW,
        Asked::On => logical <= FEW_ASKED,
    }
}

/// Whether the setting is there to choose: on few of the processors this process may run on.
pub fn managed_offered() -> bool {
    manages(Asked::Auto, super::usable_processors())
}

/// What the start decides, by the variable and the processors.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Setup {
    /// Loading can be managed in this run.
    can: bool,
    /// The variable says whether it is, not the setting.
    fixed: bool,
}

impl Setup {
    fn new(variable: Option<Asked>, logical: usize) -> Setup {
        Setup { can: manages(variable.unwrap_or(Asked::Auto), logical), fixed: variable.is_some() }
    }

    fn managed(self, chosen: bool) -> bool {
        self.can && (self.fixed || chosen)
    }
}

fn setup() -> Setup {
    static SETUP: OnceLock<Setup> = OnceLock::new();
    *SETUP.get_or_init(|| {
        let variable = std::env::var("LARP_STREAM_MANAGED").ok().as_deref().and_then(managed_asked);
        // (The tests raise and lower the two themselves, on whatever processor.)
        let setup = Setup::new(variable, if cfg!(test) { usize::MAX } else { super::usable_processors() });
        if setup.can {
            DOWN.store(true, SeqCst);
        }
        if let Some(asked) = variable.filter(|&a| a != Asked::Off) {
            say(setup.can, format_args!("LARP_STREAM_MANAGED={asked:?}"));
        }
        setup
    })
}

/// How many cores the threads of `mask` (of the first group; `None`: all) lie on; `None` if Windows does not say.
fn cores_allowed(mask: Option<usize>) -> Option<usize> {
    use windows_sys::Win32::System::SystemInformation::{GetLogicalProcessorInformationEx, RelationProcessorCore};
    let mask = mask.filter(|&m| m != 0).map_or(u64::MAX, |m| m as u64);
    let mut len = 0u32;
    // SAFETY: with no buffer the call only gives the length.
    unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, std::ptr::null_mut(), &mut len) };
    // (In 8-byte words: the entries hold 8-byte masks.)
    let mut words = vec![0u64; (len as usize).div_ceil(8)];
    // SAFETY: the buffer holds `len` bytes.
    if unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, words.as_mut_ptr().cast(), &mut len) } == 0 {
        return None;
    }
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).take(len as usize).collect();
    // Each entry: its size at 4, the threads' mask at 32 and their group at 40.
    let (mut rest, mut cores) = (&bytes[..], 0);
    while !rest.is_empty() {
        let size = u32::from_le_bytes(rest.get(4..8)?.try_into().ok()?) as usize;
        let entry = rest.get(..size).filter(|e| e.len() >= 42)?;
        let threads = u64::from_le_bytes(entry[32..40].try_into().ok()?);
        let group = u16::from_le_bytes(entry[40..42].try_into().ok()?);
        cores += usize::from(group != 0 || threads & mask != 0);
        rest = &rest[size..];
    }
    Some(cores)
}

fn say(on: bool, by: std::fmt::Arguments) {
    tracing::info!(
        processors = super::usable_processors(),
        cores = cores_allowed(super::affinity_mask()),
        "late loads: {} ({by}: on {FEW} processors or fewer, with LARP_STREAM_MANAGED=1 on up to {FEW_ASKED})",
        if on { "managed while they are late" } else { "not managed" }
    );
}

/// The player's choice (`managed_loading`).
static CHOSEN: AtomicBool = AtomicBool::new(false);

/// The player chooses, at the start or in play; holds from the title's next hand-over of loads.
pub fn choose_managed(chosen: bool) {
    let setup = setup();
    if CHOSEN.swap(chosen, SeqCst) != chosen && !setup.fixed {
        say(setup.managed(chosen), format_args!("managed_loading = {}", if chosen { "on" } else { "off" }));
    }
}

/// Whether loading is managed now.
pub fn managed() -> bool {
    setup().managed(CHOSEN.load(Relaxed))
}

/// Whether the two threads are followed now. (Also after the player has turned it off, until they are
/// down again.)
pub fn watched() -> bool {
    setup().can && (managed() || !DOWN.load(Relaxed))
}

/// Whether they may be at some time in this run.
pub fn watchable() -> bool {
    setup().can
}

/// The two keep the title's own priority for now: loading can be managed, and is not, or nothing is late.
static DOWN: AtomicBool = AtomicBool::new(false);

/// Loads are late (`up`), or no more.
pub fn lift(up: bool) {
    DOWN.store(!up, SeqCst);
    STREAMER.set();
    LOADER.set();
}

/// How often the loader began a turn; 0 where its turns are not seen.
static LOADER_TURNS: AtomicU64 = AtomicU64::new(0);

pub fn turns() -> u64 {
    LOADER_TURNS.load(Relaxed)
}

/// The processor time the two have had.
pub fn time() -> Duration {
    [&STREAMER, &LOADER].iter().map(|t| time_of(t.handle.load(Relaxed))).sum()
}

fn time_of(handle: usize) -> Duration {
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetThreadTimes};
    let mut t = [FILETIME::default(); 4];
    let [made, ended, kernel, user] = &mut t;
    // SAFETY: a thread's handle of ours and four locals.
    if handle == 0 || unsafe { GetThreadTimes(handle as _, made, ended, kernel, user) } == 0 {
        return Duration::ZERO;
    }
    let ticks = |t: &FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    Duration::from_nanos((ticks(&t[2]) + ticks(&t[3])) * 100)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Which {
    Streamer,
    Loader,
}

impl Which {
    /// The least priority it has while it is raised.
    fn level(self) -> i32 {
        match self {
            Which::Streamer => 1,
            Which::Loader => 0,
        }
    }

    /// How long it may turn without a wait and to no end before it is put back.
    fn patience(self) -> Duration {
        match self {
            Which::Streamer => Duration::from_millis(1),
            // (It is the streamer that sees a read done; the loader's next turn finds it.)
            Which::Loader => Duration::from_millis(2),
        }
    }
}

/// The priority of `which`, for which the title asks `asked`: raised, or `eased`, the title's own.
fn level(which: Which, asked: i32, eased: bool) -> i32 {
    if eased { asked } else { asked.max(which.level()) }
}

/// Where the title starts the two: the start routine of all its threads, whose parameter begins
/// with the function to run, and the two functions.
#[derive(Clone, Copy)]
pub struct Starts {
    pub start: usize,
    pub streamer: usize,
    pub loader: usize,
}

static STARTS: OnceLock<Starts> = OnceLock::new();

/// The title's places, compared by the caller. Before the title runs.
pub fn install(starts: Starts) {
    let _ = STARTS.set(starts);
}

/// Which of the two a new thread of the title's will be, if any.
///
/// # Safety
/// `parameter` is what the title gives a thread that begins at `start`.
unsafe fn which(starts: Option<&Starts>, start: usize, parameter: *const usize) -> Option<Which> {
    let starts = starts.filter(|s| s.start == start && !parameter.is_null())?;
    // SAFETY: the parameter of that routine is a record that begins with the function.
    match unsafe { parameter.read_unaligned() } {
        f if f == starts.streamer => Some(Which::Streamer),
        f if f == starts.loader => Some(Which::Loader),
        _ => None,
    }
}

/// One of the two, once the title has made it.
struct Thread {
    which: Which,
    /// 0: not made yet.
    id: AtomicU32,
    /// A handle of ours, never closed: the thread lives as long as the title.
    handle: AtomicUsize,
    /// What the title asks for it.
    asked: AtomicI32,
    eased: AtomicBool,
    /// How often it was put back.
    eases: AtomicU64,
}

impl Thread {
    const fn new(which: Which) -> Thread {
        Thread {
            which,
            id: AtomicU32::new(0),
            handle: AtomicUsize::new(0),
            asked: AtomicI32::new(0),
            eased: AtomicBool::new(false),
            eases: AtomicU64::new(0),
        }
    }

    fn set(&self) {
        let handle = self.handle.load(Relaxed);
        if handle == 0 {
            return;
        }
        // (Another thread may change what it is to have meanwhile: the last to set it goes by that.)
        let mut given = self.level();
        loop {
            super::set_priority(handle, given);
            let now = self.level();
            if now == given {
                return;
            }
            given = now;
        }
    }

    fn level(&self) -> i32 {
        level(self.which, self.asked.load(Relaxed), self.eased.load(SeqCst) || DOWN.load(SeqCst))
    }

    /// Back up, from any thread.
    fn raise(&self) {
        if self.eased.swap(false, SeqCst) {
            self.set();
        }
    }

    /// Down to what the title asks, on the thread itself, which saw `done` batches before it began to
    /// turn. (One done meanwhile may have looked for a raise before there was one to make.)
    fn ease(&self, done: &AtomicU64, seen: u64) {
        if !self.eased.swap(true, SeqCst) {
            self.eases.fetch_add(1, Relaxed);
        }
        self.set();
        if done.load(SeqCst) != seen {
            self.eased.store(false, SeqCst);
            self.set();
        }
    }
}

static STREAMER: Thread = Thread::new(Which::Streamer);
static LOADER: Thread = Thread::new(Which::Loader);
/// Batches of the streamer's done so far.
static DONE: AtomicU64 = AtomicU64::new(0);

/// A thread the title makes, before it runs.
///
/// # Safety
/// As [`which`]; `thread` is its handle.
#[cfg(windows)]
pub unsafe fn created(start: usize, parameter: *const c_void, thread: *mut c_void) {
    // SAFETY: by the contract.
    if let Some(which) = unsafe { which(STARTS.get(), start, parameter.cast()) } {
        made(which, thread, watched());
    }
}

/// The title has made `which`, a thread with this handle; `on`: it is to be raised.
#[cfg(windows)]
fn made(which: Which, thread: *mut c_void, on: bool) {
    use windows_sys::Win32::System::Threading::{
        GetThreadId, OpenThread, THREAD_QUERY_LIMITED_INFORMATION, THREAD_SET_INFORMATION,
    };
    let known = match which {
        Which::Streamer => &STREAMER,
        Which::Loader => &LOADER,
    };
    // SAFETY: the new thread's handle, and one of ours to it.
    let (id, handle) = unsafe {
        let id = GetThreadId(thread);
        (id, OpenThread(THREAD_SET_INFORMATION | THREAD_QUERY_LIMITED_INFORMATION, 0, id) as usize)
    };
    known.handle.store(handle, Relaxed);
    known.id.store(id, SeqCst);
    if on {
        known.set();
    }
    tracing::info!(thread = id, raised = on && handle != 0, "the title's streaming threads: {which:?}");
}

/// The title asks priority `asked` for thread `id`: what to give it, if it is one of the two and they
/// are raised.
pub(super) fn title_sets(id: u32, asked: i32) -> Option<i32> {
    title_sets_if(watched(), id, asked)
}

fn title_sets_if(on: bool, id: u32, asked: i32) -> Option<i32> {
    /// (More are no levels but the background modes.)
    const TIME_CRITICAL: i32 = 15;
    if id == 0 || asked > TIME_CRITICAL {
        return None;
    }
    let thread = [&STREAMER, &LOADER].into_iter().find(|t| t.id.load(SeqCst) == id)?;
    // (Noted in any case: they may be raised later in the run, and are put back to this.)
    thread.asked.store(asked, Relaxed);
    if !on {
        return None;
    }
    let given = thread.level();
    tracing::info!(thread = id, asked, given, "the title's streaming threads: {:?}", thread.which);
    Some(given)
}

/// How long a thread has turned to no end.
#[derive(Clone, Copy)]
struct Turns {
    since: Instant,
    last: Instant,
    /// [`DONE`] when that began.
    done: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Then {
    Nothing,
    Raise,
    Ease,
}

impl Turns {
    fn new(now: Instant, done: u64) -> Turns {
        Turns { since: now, last: now, done }
    }

    /// The thread came by again: `moved`, it waited or got something done; `pause`, a gap that long
    /// counts as a wait. Past `patience` it is eased, and again after as long: a raise that was on its
    /// way may have come after.
    fn look(&mut self, now: Instant, moved: bool, done: u64, pause: Option<Duration>, patience: Duration) -> Then {
        let paused = pause.is_some_and(|p| now.duration_since(self.last) > p);
        self.last = now;
        if moved || paused || done != self.done {
            (self.since, self.done) = (now, done);
            return if moved { Then::Raise } else { Then::Nothing };
        }
        if now.duration_since(self.since) < patience {
            return Then::Nothing;
        }
        self.since = now;
        Then::Ease
    }
}

impl Thread {
    fn does(&self, then: Then, seen: u64) {
        match then {
            Then::Nothing => {}
            Then::Raise => self.raise(),
            Then::Ease => self.ease(&DONE, seen),
        }
    }
}

/// When the first batch was done that the title has not seen yet, in microseconds since
/// [`began`]; 0: none.
static READY: AtomicU64 = AtomicU64::new(0);
/// Since the last [`taken`]: how many times it saw one, the sum and the longest of what they stood ready.
static TAKEN: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

fn micros() -> u64 {
    static BEGAN: OnceLock<Instant> = OnceLock::new();
    BEGAN.get_or_init(Instant::now).elapsed().as_micros() as u64 + 1
}

/// A storage worker has written the status of the oldest batch the title waits for.
pub fn batch_done() {
    if STREAMER.id.load(Relaxed) == 0 {
        return;
    }
    let _ = READY.compare_exchange(0, micros(), Relaxed, Relaxed);
    DONE.fetch_add(1, SeqCst);
    // (Two loads where neither is eased, as with the switch off always.)
    STREAMER.raise_if_eased();
    LOADER.raise_if_eased();
}

impl Thread {
    fn raise_if_eased(&self) {
        if self.eased.load(SeqCst) {
            self.raise();
        }
    }
}

/// A thread of the title's has asked for a status and was told whether it is `pending`.
#[inline]
pub fn polled(pending: bool) {
    // (Whichever of its threads: those that get memory from the pool look at the batches too.)
    if !pending && READY.load(Relaxed) != 0 {
        let ready = READY.swap(0, Relaxed);
        if ready != 0 {
            let stood = micros().saturating_sub(ready);
            TAKEN[0].fetch_add(1, Relaxed);
            TAKEN[1].fetch_add(stood, Relaxed);
            TAKEN[2].fetch_max(stood, Relaxed);
        }
    }
    let id = STREAMER.id.load(Relaxed);
    // SAFETY: reads the calling thread's own id.
    if id != 0 && id == unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() } && watched() && !DOWN.load(Relaxed) {
        thread_local! {
            static TURNS: Cell<Option<Turns>> = const { Cell::new(None) };
        }
        let (now, done) = (Instant::now(), DONE.load(SeqCst));
        let mut turns = TURNS.get().unwrap_or_else(|| Turns::new(now, done));
        let then = turns.look(now, !pending, done, Some(PAUSE), Which::Streamer.patience());
        TURNS.set(Some(turns));
        STREAMER.does(then, turns.done);
    }
}

/// How the last turn of the title's loader ended, as its object says when the next begins.
#[derive(Clone, Copy)]
pub struct Turn {
    /// The loads in each state and their sizes: the same as at the turn before where it moved none.
    pub states: [u8; STATES],
    /// It waited after it: no load stood where it turns at once.
    pub waited: bool,
}

/// The size of the loader's table of states.
pub const STATES: usize = 0x1A0;

/// The loader begins a turn, on its own thread.
pub fn loader_turns(turn: &Turn) {
    LOADER_TURNS.fetch_add(1, Relaxed);
    if DOWN.load(Relaxed) {
        return;
    }
    thread_local! {
        static TURNS: Cell<Option<Turns>> = const { Cell::new(None) };
        static STATES_BEFORE: Cell<[u8; STATES]> = const { Cell::new([0; STATES]) };
    }
    let (now, done) = (Instant::now(), DONE.load(SeqCst));
    let moved = turn.waited || STATES_BEFORE.replace(turn.states) != turn.states;
    let mut turns = TURNS.get().unwrap_or_else(|| Turns::new(now, done));
    let then = turns.look(now, moved, done, None, Which::Loader.patience());
    TURNS.set(Some(turns));
    LOADER.does(then, turns.done);
}

/// For the storage line of the log, since it was last asked: how long finished batches stood ready
/// before the title took one, and how often its two threads were put back.
pub fn taken() -> String {
    let [taken, sum, most] = [0, 1, 2].map(|i| TAKEN[i].swap(0, Relaxed));
    let mut said = format!(
        "; the game took a finished batch after {:.2} ms, {:.1} at most",
        sum as f64 / taken.max(1) as f64 / 1e3,
        most as f64 / 1e3
    );
    if watched() {
        said += &format!(
            "; its streamer and loader put back {} and {} times",
            STREAMER.eases.swap(0, Relaxed),
            LOADER.eases.swap(0, Relaxed)
        );
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn loading_is_managed_on_few_processors_alone() {
        let of = |asked| [1, 4, 8, 9, 11, 12, 16, 32].map(|n| manages(asked, n));
        assert_eq!(of(Asked::Auto), [true, true, true, false, false, false, false, false]);
        assert_eq!(of(Asked::On), [true, true, true, true, true, false, false, false], "never from 12 on");
        assert_eq!(of(Asked::Off), [false; 8]);
        let read = [" auto ", "1", "on", "0", "off", "", "x"].map(managed_asked);
        assert_eq!(read, [Some(Asked::Auto), Some(Asked::On), Some(Asked::On), Some(Asked::Off), Some(Asked::Off), None, None]);
        assert_eq!(["auto", "1", "0", "x"].map(managed_by_variable), [Some(true), Some(true), Some(false), None]);
        // A process bound to 8 of a large processor's counts 8, one that may use all of them does not.
        assert!(manages(Asked::Auto, super::super::usable_of(12, Some(0xFF))));
        assert!(!manages(Asked::Auto, super::super::usable_of(12, Some(0xFFF))));
    }

    /// Off with nothing set; the player's choice on few processors alone; the variable before it, both ways.
    #[test]
    fn the_player_chooses_where_the_variable_does_not() {
        let of = |variable, chosen| [4, 8, 9, 11, 12, 32].map(|n| Setup::new(variable, n).managed(chosen));
        assert_eq!(of(None, false), [false; 6]);
        assert_eq!(of(None, true), [true, true, false, false, false, false]);
        for chosen in [false, true] {
            assert_eq!(of(Some(Asked::Off), chosen), [false; 6]);
            assert_eq!(of(Some(Asked::Auto), chosen), [true, true, false, false, false, false]);
            assert_eq!(of(Some(Asked::On), chosen), [true, true, true, true, false, false]);
        }
        // Not chosen yet it can be in play; from 9 on, or with the variable at 0, never.
        assert_eq!([4, 8, 9, 12].map(|n| Setup::new(None, n).can), [true, true, false, false]);
        assert!(!Setup::new(Some(Asked::Off), 4).can);
    }

    #[test]
    fn raised_is_a_floor_and_eased_the_titles_own() {
        assert_eq!([-15, -1, 0, 2, 15].map(|p| level(Which::Streamer, p, false)), [1, 1, 1, 2, 15]);
        assert_eq!([-15, -1, 0, 2, 15].map(|p| level(Which::Loader, p, false)), [0, 0, 0, 2, 15]);
        for which in [Which::Streamer, Which::Loader] {
            assert_eq!([-15, -1, 0, 2].map(|p| level(which, p, true)), [-15, -1, 0, 2]);
        }
    }

    #[test]
    fn they_are_known_by_the_routine_and_the_function_alone() {
        let starts = Starts { start: 10, streamer: 20, loader: 30 };
        let is = |start: usize, function: usize| {
            let record = [function, 7];
            // SAFETY: a record of the test's own.
            unsafe { which(Some(&starts), start, record.as_ptr()) }
        };
        assert_eq!([is(10, 20), is(10, 30), is(10, 40), is(11, 20)], [Some(Which::Streamer), Some(Which::Loader), None, None]);
        // Another routine's parameter is no address: it is not looked at.
        // SAFETY: as above.
        unsafe {
            assert_eq!(which(Some(&starts), 11, 3 as *const usize), None);
            assert_eq!(which(Some(&starts), 10, std::ptr::null()), None);
            assert_eq!(which(None, 10, 3 as *const usize), None);
        }
    }

    #[test]
    fn a_thread_that_turns_without_a_wait_is_eased_and_one_that_sleeps_is_not() {
        let start = Instant::now();
        // A pass each millisecond, eight answers in each: it sleeps between them.
        let mut turns = Turns::new(start, 0);
        for n in 0..8000u32 {
            let now = start + MS * (n / 8) + Duration::from_micros(u64::from(n % 8));
            assert_eq!(turns.look(now, false, 0, Some(PAUSE), MS), Then::Nothing);
        }
        // An answer every 5 us without a pause: once a millisecond, not before.
        let mut turns = Turns::new(start, 0);
        let eased: Vec<u32> = (1..=600)
            .filter(|&n| turns.look(start + Duration::from_micros(5) * n, false, 0, Some(PAUSE), MS) == Then::Ease)
            .collect();
        assert_eq!(eased, [200, 400, 600]);
    }

    #[test]
    fn a_batch_that_is_done_gives_it_its_time_anew_and_what_it_takes_raises_it() {
        let start = Instant::now();
        let mut turns = Turns::new(start, 0);
        let at = |us: u64| start + Duration::from_micros(us);
        assert_eq!(turns.look(at(990), false, 0, None, MS), Then::Nothing);
        assert_eq!(turns.look(at(1010), false, 1, None, MS), Then::Nothing, "one done meanwhile");
        assert_eq!(turns.look(at(1990), false, 1, None, MS), Then::Nothing);
        assert_eq!(turns.look(at(2020), false, 1, None, MS), Then::Ease);
        assert_eq!(turns.look(at(2030), true, 1, None, MS), Then::Raise);
        assert_eq!(turns.look(at(3020), false, 1, None, MS), Then::Nothing);
    }

    #[cfg(windows)]
    fn of_this_thread(which: Which, asked: i32) -> (Thread, impl Fn() -> i32) {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, GetCurrentThreadId, GetThreadPriority, OpenThread, THREAD_SET_INFORMATION,
        };
        let thread = Thread::new(which);
        // SAFETY: the calling thread's own id and pseudo-handle.
        let handle = unsafe { OpenThread(THREAD_SET_INFORMATION, 0, GetCurrentThreadId()) as usize };
        thread.handle.store(handle, Relaxed);
        thread.asked.store(asked, Relaxed);
        thread.set();
        (thread, || unsafe { GetThreadPriority(GetCurrentThread()) })
    }

    #[cfg(windows)]
    #[test]
    fn windows_has_the_priority_and_a_batch_done_too_early_is_not_missed() {
        std::thread::spawn(|| {
            let (thread, now) = of_this_thread(Which::Streamer, -15);
            let done = AtomicU64::new(5);
            assert_eq!(now(), 1);
            thread.ease(&done, 5);
            assert_eq!((now(), thread.eased.load(SeqCst)), (-15, true));
            thread.raise();
            assert_eq!((now(), thread.eased.load(SeqCst)), (1, false));
            // One was done between its look and its easing.
            thread.ease(&done, 4);
            assert_eq!((now(), thread.eased.load(SeqCst)), (1, false));
        })
        .join()
        .unwrap();
    }

    /// As the title does it: a thread made suspended, its priority asked for, then let go.
    #[cfg(windows)]
    #[test]
    fn a_thread_the_title_makes_is_known_and_its_priority_a_floor() {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            CREATE_SUSPENDED, CreateThread, GetThreadPriority, ResumeThread, WaitForSingleObject,
        };
        extern "system" fn nothing(_: *mut c_void) -> u32 {
            0
        }
        // SAFETY: a thread of the test's own, let go and waited for.
        unsafe {
            let mut id = 0;
            let thread = CreateThread(std::ptr::null(), 0, Some(nothing), std::ptr::null(), CREATE_SUSPENDED, &mut id);
            assert!(!thread.is_null());
            made(Which::Loader, thread, true);
            assert_eq!(title_sets_if(true, id, -1), Some(0));
            assert_eq!(title_sets_if(false, id, -2), None, "with the switch off the call is Windows' alone");
            assert_eq!(LOADER.asked.load(Relaxed), -2, "and noted, for when it is turned on in play");
            assert_eq!(title_sets_if(true, id, -1), Some(0));
            assert_eq!(title_sets_if(true, id + 1, -1), None);
            assert_eq!(title_sets_if(true, id, 0x1_0000), None, "a background mode is no level");
            LOADER.eased.store(true, SeqCst);
            LOADER.set();
            assert_eq!(GetThreadPriority(thread), -1);
            LOADER.raise();
            assert_eq!(GetThreadPriority(thread), 0);
            ResumeThread(thread);
            WaitForSingleObject(thread, u32::MAX);
            CloseHandle(thread);
        }
    }

    /// Workers say that batches are done while the thread eases itself as fast as it can: whatever the
    /// order, once the last is said it ends raised or sees it at its next look.
    #[cfg(windows)]
    #[test]
    fn no_raise_is_lost_between_two_threads() {
        std::thread::spawn(|| {
            let (thread, now) = of_this_thread(Which::Loader, -1);
            let done = AtomicU64::new(0);
            for _ in 0..300 {
                let seen = done.load(SeqCst);
                std::thread::scope(|s| {
                    s.spawn(|| {
                        done.fetch_add(1, SeqCst);
                        thread.raise_if_eased();
                    });
                    thread.ease(&done, seen);
                });
                assert_eq!((now(), thread.eased.load(SeqCst)), (0, false));
            }
        })
        .join()
        .unwrap();
    }
}
