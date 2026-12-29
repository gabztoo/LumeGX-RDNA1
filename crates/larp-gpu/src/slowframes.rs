//! What a slow frame was at (`LARP_SLOW_FRAMES=45`): a line in the log for each frame longer than that
//! many milliseconds, with the time of each part of the layer's work beside what the frames around it
//! took for the same part. Nothing is said of other frames, and nothing is counted without the switch.
//!
//! The parts are what `crate::stutter` counts, the places and stages of a submission
//! (`crate::submitzones`), the waits threads note (`crate::stall::doing`), and the title's lists from
//! their reset to their close with the time the thread was off the processor. They are sums over threads
//! that run beside each other and hold one another, so they do not add up to the frame; what grew against the
//! frames around is what to look at. A frame in which nothing grew was held by the title, the driver
//! or the system. A lock of ours that notes no wait shows only as time off the processor.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// The limit in microseconds; 0: off.
#[inline]
pub(crate) fn limit_us() -> u32 {
    static LIMIT: OnceLock<u32> = OnceLock::new();
    *LIMIT.get_or_init(|| {
        let ms = std::env::var("LARP_SLOW_FRAMES").ok().and_then(|v| limit_of(&v)).unwrap_or(0);
        if ms != 0 {
            tracing::info!("slow frames: one line for each over {ms} ms, with what grew in it (LARP_SLOW_FRAMES)");
        }
        ms * 1000
    })
}

/// The limit `LARP_SLOW_FRAMES` asks for, in milliseconds: `1` is 45.
fn limit_of(v: &str) -> Option<u32> {
    match v.trim().parse::<u32>() {
        Ok(0) | Err(_) => None,
        Ok(1) => Some(45),
        Ok(ms) => Some(ms.clamp(5, 5_000)),
    }
}

#[inline]
pub(crate) fn on() -> bool {
    limit_us() != 0
}

/// Nanoseconds by part, since the run began.
struct Sums<const N: usize>([AtomicU64; N]);

impl<const N: usize> Sums<N> {
    const fn new() -> Self {
        Sums([const { AtomicU64::new(0) }; N])
    }
    fn add(&self, at: usize, n: u64) {
        if let Some(sum) = self.0.get(at) {
            sum.fetch_add(n, Relaxed);
        }
    }
}

const PLACES: usize = 26;
/// `crate::stall::Doing`'s, then [`MAKING`] and [`HEAP_WAIT`].
const WAITS: usize = 17;
const MAKING: u32 = 15;
const HEAP_WAIT: u32 = 16;
static PLACE: Sums<PLACES> = Sums::new();
static WAIT: Sums<WAITS> = Sums::new();
/// Render phases by the title's number: the time in them, and that off the processor.
const PHASES: usize = 256;
static IN_PHASE: Sums<PHASES> = Sums::new();
static OFF_PHASE: Sums<PHASES> = Sums::new();
static BYTES: Sums<2> = Sums::new();
/// Lists closed; ns in them, summed; ns of it off the processor. Resources the title made. Host objects
/// made (`crate::made`, but the lists), and their bytes.
static COUNT: Sums<6> = Sums::new();
const LISTS: usize = 0;
const LIST_NS: usize = 1;
const OFF_NS: usize = 2;
const MADE: usize = 3;
const OBJECTS: usize = 4;
const OBJECT_BYTES: usize = 5;

type Place = &'static std::panic::Location<'static>;

/// What the frame made and brought up to date, by who asked: for the line alone.
#[derive(Clone, Default, Debug)]
struct Who {
    /// Host objects: how many, and their bytes.
    objects: std::collections::BTreeMap<(&'static str, &'static str, u32), (u64, u64)>,
    /// Making memory and objects: how often, and ns.
    making: std::collections::BTreeMap<(&'static str, u32), (u64, u64)>,
    /// Refreshes of copies of title memory: how many, the bytes copied, us, and the one that copied most
    /// (its copy's start and length, the bytes asked about, those copied).
    refreshes: (u64, u64, u64, [u64; 4]),
}

static WHO: Mutex<Who> =
    Mutex::new(Who { objects: std::collections::BTreeMap::new(), making: std::collections::BTreeMap::new(), refreshes: (0, 0, 0, [0; 4]) });

fn who() -> std::sync::MutexGuard<'static, Who> {
    WHO.lock().unwrap_or_else(|e| e.into_inner())
}

impl Who {
    fn say(&self) -> String {
        let file = |f: &'static str| f.rsplit(['/', '\\']).next().unwrap_or("?");
        let mut objects: Vec<_> = self.objects.iter().collect();
        objects.sort_by_key(|o| std::cmp::Reverse(o.1.0));
        let mut making: Vec<_> = self.making.iter().collect();
        making.sort_by_key(|m| std::cmp::Reverse(m.1.1));
        let objects: Vec<String> =
            objects.iter().take(6).map(|((what, f, l), (n, b))| format!("{n} {what} at {}:{l} of {:.1} MB", file(f), *b as f64 / 1048576.0)).collect();
        let making: Vec<String> =
            making.iter().take(5).map(|((f, l), (n, ns))| format!("{}:{l} {:.1} ms in {n}", file(f), *ns as f64 / 1e6)).collect();
        let (n, copied, us, [start, len, asked, most]) = self.refreshes;
        format!(
            "; made: {}; making: {}; {n} copies of title memory looked at, {:.1} MB copied in {:.1} ms, the most {:.2} MB of {start:#x}+{len:#x} ({asked:#x} asked)",
            objects.join(", "), making.join(", "), copied as f64 / 1048576.0, us as f64 / 1e3, most as f64 / 1048576.0
        )
    }
}

/// A host object `what` of `bytes` was made for the caller at `place`.
#[inline]
pub(crate) fn made(what: &'static str, place: Place, bytes: u64) {
    if on() {
        COUNT.add(OBJECTS, 1);
        COUNT.add(OBJECT_BYTES, bytes);
        let mut who = who();
        let o = who.objects.entry((what, place.file(), place.line())).or_default();
        (o.0, o.1) = (o.0 + 1, o.1 + bytes);
    }
}

/// The copy of title memory `span` (start, length) was brought up to date: `copied` of the `asked` bytes, in `us`.
#[inline]
pub(crate) fn refreshed(span: (u64, u64), asked: usize, copied: u64, us: u64) {
    if on() {
        let r = &mut who().refreshes;
        (r.0, r.1, r.2) = (r.0 + 1, r.1 + copied, r.2 + us);
        if copied > r.3[3] {
            r.3 = [span.0, span.1, asked as u64, copied];
        }
    }
}

/// Counts the time to its drop as the making of host memory or a host object, on whichever thread; one inside
/// another is part of it.
pub(crate) struct Made(Option<(u64, Place)>);

#[inline]
#[track_caller]
pub(crate) fn making() -> Made {
    let place = std::panic::Location::caller();
    Made((on() && !IN_MAKING.replace(true)).then(|| (crate::timeline::now(), place)))
}

impl Drop for Made {
    fn drop(&mut self) {
        if let Some((began, place)) = self.0 {
            IN_MAKING.set(false);
            let ns = crate::timeline::now().saturating_sub(began);
            waited(MAKING, ns, false);
            let mut who = who();
            let m = who.making.entry((place.file(), place.line())).or_default();
            (m.0, m.1) = (m.0 + 1, m.1 + ns);
        }
    }
}

/// A thread waited `took` for a heap another one was making (`crate::heaps`).
#[inline]
pub(crate) fn waited_for_a_heap(took: std::time::Duration) {
    if on() {
        waited(HEAP_WAIT, took.as_nanos() as u64, false);
    }
}

/// What went to the card: bytes of streamed textures' levels, of everything else copied there.
#[derive(Clone, Copy)]
pub(crate) enum Sent {
    Textures = 0,
    Buffers = 1,
}

#[inline]
pub(crate) fn sent(what: Sent, bytes: u64) {
    if on() {
        BYTES.add(what as usize, bytes);
    }
}

/// A place or stage of the submit side took `ns` (`crate::submitzones`, by its number).
pub(crate) fn place(arg: u32, ns: u64) {
    PLACE.add(arg as usize, ns);
}

/// A title list as it was recorded.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Longest {
    ns: u64,
    off_ns: u64,
    /// The longest of the waits its thread noted in it, and that wait's kind.
    wait: (u64, u32),
    phase: Option<u32>,
}

static LONGEST: Mutex<Longest> = Mutex::new(Longest { ns: 0, off_ns: 0, wait: (0, 0), phase: None });

thread_local! {
    /// The list this thread has open: the time, the timestamp counter and the thread's cycles at its reset.
    static OPEN: Cell<Option<(u64, u64, u64)>> = const { Cell::new(None) };
    /// The longest wait noted since.
    static WAITED: Cell<(u64, u32)> = const { Cell::new((0, 0)) };
    /// The thread is in a [`making`].
    static IN_MAKING: Cell<bool> = const { Cell::new(false) };
    /// The render phase the thread is in.
    static PHASE: Cell<Option<u32>> = const { Cell::new(None) };
}

/// The thread is in render phase `id` from now on; what it was in before.
pub(crate) fn phase(id: Option<u32>) -> Option<u32> {
    PHASE.replace(id)
}

/// Render phase `id` took `us` on a thread, `off_us` of them off the processor.
pub(crate) fn in_phase(id: u32, us: u64, off_us: u64) {
    IN_PHASE.add(id as usize, us * 1000);
    OFF_PHASE.add(id as usize, off_us * 1000);
}

/// A thread waited `ns` as `what` (`crate::stall::Doing`); `resource`: the title made one in it.
pub(crate) fn waited(what: u32, ns: u64, resource: bool) {
    WAIT.add(what as usize, ns);
    if resource {
        COUNT.add(MADE, 1);
    }
    if ns > WAITED.get().0 {
        WAITED.set((ns, what));
    }
}

/// The calling thread begins a title list (its reset).
#[inline]
pub(crate) fn list_begin() {
    if on() {
        WAITED.set((0, 0));
        OPEN.set(Some((crate::timeline::now(), crate::phases::timestamp(), crate::phases::thread_cycles())));
    }
}

/// It closed the list.
#[inline]
pub(crate) fn list_close() {
    let Some((at, stamp, cycles)) = OPEN.take() else { return };
    let ns = crate::timeline::now().saturating_sub(at);
    let ran = crate::phases::thread_cycles().saturating_sub(cycles);
    let off_ns = crate::phases::not_run_us(ns / 1000, crate::phases::timestamp().saturating_sub(stamp), ran) * 1000;
    COUNT.add(LISTS, 1);
    COUNT.add(LIST_NS, ns);
    COUNT.add(OFF_NS, off_ns);
    let mut longest = LONGEST.lock().unwrap_or_else(|e| e.into_inner());
    if ns > longest.ns {
        *longest = Longest { ns, off_ns, wait: WAITED.get(), phase: PHASE.get() };
    }
}

/// The parts told in milliseconds beside `crate::stutter`'s: places, waits, lists.
const PARTS: usize = PLACES + WAITS + 2;

fn part_name(at: usize) -> String {
    const WAIT_NAMES: [&str; WAITS] = [
        "", "", "wait: guards' lock", "wait: journal's lock", "wait: reading in place", "wait: mapping change",
        "writes to guarded blocks", "wait: the card", "wait: landings", "wait: refresh jobs", "wait: a pipeline",
        "making a pipeline", "title makes a resource, submission or context", "Present or ResizeBuffers", "title reads files",
        "making memory and objects", "wait: a heap another thread makes",
    ];
    match at {
        _ if at < PLACES => format!("submit: {}", crate::submitzones::place_name(at as u32)),
        _ if at < PLACES + WAITS => WAIT_NAMES[at - PLACES].to_owned(),
        _ if at == PLACES + WAITS => "title lists".to_owned(),
        _ => "title lists off the processor".to_owned(),
    }
}

/// What one frame took.
#[derive(Clone, Default, Debug)]
pub(crate) struct Taken {
    /// Microseconds.
    parts: Vec<u32>,
    /// By phase, then those off the processor.
    phases: Vec<u32>,
    bytes: [u64; 2],
    lists: u64,
    made: u64,
    /// Host objects made, and their bytes.
    objects: [u64; 2],
    longest: Longest,
    who: Who,
    /// Page faults of the process, and what its committed memory grew by.
    faults: u64,
    grew: i64,
}

/// The sums as the frame before left them.
#[derive(Default)]
pub(crate) struct Last {
    parts: Vec<u64>,
    phases: Vec<u64>,
    bytes: [u64; 2],
    count: [u64; 4],
    memory: (u32, usize),
}

impl Last {
    /// The frame that ends now: what was added since the last one.
    pub(crate) fn frame(&mut self) -> Taken {
        let sums: Vec<u64> = PLACE.0.iter().chain(&WAIT.0).chain([&COUNT.0[LIST_NS], &COUNT.0[OFF_NS]]).map(|s| s.load(Relaxed)).collect();
        let phases: Vec<u64> = IN_PHASE.0.iter().chain(&OFF_PHASE.0).map(|s| s.load(Relaxed)).collect();
        self.parts.resize(sums.len(), 0);
        self.phases.resize(phases.len(), 0);
        let added = |now: &[u64], was: &[u64]| -> Vec<u32> { now.iter().zip(was).map(|(now, was)| ((now - was) / 1000).min(u64::from(u32::MAX)) as u32).collect() };
        let parts = added(&sums, &self.parts);
        let in_phases = added(&phases, &self.phases);
        let bytes = [0, 1].map(|i| BYTES.0[i].load(Relaxed));
        let count = [LISTS, MADE, OBJECTS, OBJECT_BYTES].map(|i| COUNT.0[i].load(Relaxed));
        let memory = memory();
        let taken = Taken {
            parts,
            phases: in_phases,
            bytes: [bytes[0] - self.bytes[0], bytes[1] - self.bytes[1]],
            lists: count[0] - self.count[0],
            made: count[1] - self.count[1],
            objects: [count[2] - self.count[2], count[3] - self.count[3]],
            longest: std::mem::take(&mut *LONGEST.lock().unwrap_or_else(|e| e.into_inner())),
            who: std::mem::take(&mut *who()),
            // (32 bits, and they come round.)
            faults: u64::from(memory.0.wrapping_sub(self.memory.0)),
            grew: memory.1 as i64 - self.memory.1 as i64,
        };
        *self = Last { parts: sums, phases, bytes, count, memory };
        taken
    }
}

/// The process's page faults so far (soft ones too) and its committed bytes.
fn memory() -> (u32, usize) {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: a structure of numbers, and a plain query of this process that writes it.
    unsafe {
        let mut c: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        c.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb);
        (c.PageFaultCount, c.PagefileUsage)
    }
}

/// A frame for the line: its time, its draws, `crate::stutter`'s work in microseconds, the rest.
pub(crate) struct Seen<'a> {
    pub(crate) us: u32,
    pub(crate) draws: u64,
    pub(crate) work: &'a [u64],
    pub(crate) taken: &'a Taken,
}

fn middle(mut v: Vec<u64>) -> u64 {
    let at = v.len() / 2;
    if v.is_empty() { 0 } else { *v.select_nth_unstable(at).1 }
}

/// The line of `frame`, which ended `at` seconds into the run, among those `around` it.
pub(crate) fn line(at: f64, frame: &Seen<'_>, around: &[Seen<'_>], work_names: &[&str]) -> String {
    use std::fmt::Write as _;
    let usual = |of: &dyn Fn(&Seen<'_>) -> u64| middle(around.iter().map(of).collect());
    let ms = |us: u64| us as f64 / 1e3;
    let mb = |bytes: u64| bytes as f64 / f64::from(1 << 20);
    let mut grew: Vec<(u64, String)> = Vec::new();
    let mut tell = |name: &dyn Fn() -> String, now: u64, was: u64| {
        // (A millisecond or more past the usual.)
        if now >= was + 1_000 {
            grew.push((now - was, format!("{} {:.1} against {:.1}", name(), ms(now), ms(was))));
        }
    };
    for (i, name) in work_names.iter().enumerate() {
        tell(&|| (*name).to_owned(), frame.work[i], usual(&|f| f.work[i]));
    }
    for i in 0..PARTS {
        let of = |f: &Seen<'_>| u64::from(f.taken.parts.get(i).copied().unwrap_or(0));
        tell(&|| part_name(i), of(frame), usual(&of));
    }
    grew.sort_by_key(|g| std::cmp::Reverse(g.0));
    let grew: Vec<String> = grew.into_iter().take(12).map(|g| g.1).collect();
    // The render phases that grew most, each with what of it now is off the processor.
    let mut phases: Vec<(u64, usize, u64, u64)> = (0..PHASES)
        .filter_map(|i| {
            let of = |f: &Seen<'_>| u64::from(f.taken.phases.get(i).copied().unwrap_or(0));
            let now = of(frame);
            // (The middle of the others only for a phase that can matter.)
            let was = if now >= 1_000 { usual(&of) } else { now };
            (now >= was + 1_000).then(|| (now - was, i, now, was))
        })
        .collect();
    phases.sort_by_key(|p| std::cmp::Reverse(p.0));
    let phases: Vec<String> = phases
        .into_iter()
        .take(6)
        .map(|(_, i, now, was)| {
            let off = u64::from(frame.taken.phases.get(PHASES + i).copied().unwrap_or(0));
            format!("{} {:.1} against {:.1} ({:.1} off the processor)", crate::phases::name(i as u32), ms(now), ms(was), ms(off))
        })
        .collect();
    let t = frame.taken;
    let mut s = format!(
        "slow frame: {:.1} ms at {at:.2} s, those around it {:.1}; draws {} against {}; ms that grew: {}",
        ms(frame.us.into()),
        ms(usual(&|f| f.us.into())),
        frame.draws,
        usual(&|f| f.draws),
        if grew.is_empty() { "none of the layer's".to_owned() } else { grew.join(", ") }
    );
    if !phases.is_empty() {
        let _ = write!(s, "; phases that grew: {}", phases.join(", "));
    }
    let l = t.longest;
    let _ = write!(s, "; longest list {:.1} ms", l.ns as f64 / 1e6);
    if let Some(phase) = l.phase {
        let _ = write!(s, " ({})", crate::phases::name(phase));
    }
    let _ = write!(s, ", {:.1} of it off the processor", l.off_ns as f64 / 1e6);
    if l.wait.0 >= 100_000 {
        let _ = write!(s, ", longest wait in it {:.1} ({})", l.wait.0 as f64 / 1e6, part_name(PLACES + l.wait.1 as usize));
    }
    let _ = write!(
        s,
        "; {} lists; sent {:.1} MB of textures against {:.1}, {:.1} MB of buffers against {:.1}; the title made {} resources, the layer {} host objects of {:.1} MB; page faults {} \
         against {}; committed memory {:+.1} MB",
        t.lists,
        mb(t.bytes[0]),
        mb(usual(&|f| f.taken.bytes[0])),
        mb(t.bytes[1]),
        mb(usual(&|f| f.taken.bytes[1])),
        t.made,
        t.objects[0],
        mb(t.objects[1]),
        t.faults,
        usual(&|f| f.taken.faults),
        t.grew as f64 / f64::from(1 << 20),
    );
    s += &t.who.say();
    s
}

/// The slow frames whose lines are not due yet, by their time in ms, each with what can be said of it
/// already: held against the frames before it alone.
static NOT_DUE: Mutex<Vec<(u64, String)>> = Mutex::new(Vec::new());

/// The frame at `at` seconds is slow, and its line comes later, unless the run ends first.
pub(crate) fn not_due(at: f64, line: String) {
    NOT_DUE.lock().unwrap_or_else(|e| e.into_inner()).push(((at * 1e3) as u64, line));
}

/// Its line is due. Whether it is still to be said.
pub(crate) fn due(at: f64) -> bool {
    let mut all = NOT_DUE.lock().unwrap_or_else(|e| e.into_inner());
    let found = all.iter().position(|(t, _)| *t == (at * 1e3) as u64);
    found.map(|i| all.swap_remove(i)).is_some()
}

/// Frames stand still, or the run ends: the lines not due are said now. Takes no lock it would wait for.
pub(crate) fn early() {
    if !on() {
        return;
    }
    let Ok(mut all) = NOT_DUE.try_lock() else { return };
    for (_, line) in std::mem::take(&mut *all) {
        tracing::info!("{line} (told early, against the frames before it alone)");
    }
}

/// Lines a minute at most: a scene that is slow throughout is no news.
const A_MINUTE: u32 = 120;

/// Which slow frames get a line.
#[derive(Default)]
pub(crate) struct Lines {
    minute: u64,
    said: u32,
    left_out: u32,
}

impl Lines {
    pub(crate) const fn new() -> Lines {
        Lines { minute: 0, said: 0, left_out: 0 }
    }

    /// Whether a line may still be said in the minute of `at`.
    pub(crate) fn may(&self, at: f64) -> bool {
        (at / 60.0) as u64 != self.minute || self.said < A_MINUTE
    }

    /// Whether the frame at `at` seconds has one; and the number left out in the minute before, once.
    pub(crate) fn take(&mut self, at: f64) -> (bool, Option<u32>) {
        let minute = (at / 60.0) as u64;
        let mut left = None;
        if minute != self.minute {
            left = (self.left_out > 0).then_some(self.left_out);
            *self = Lines { minute, ..Lines::default() };
        }
        let said = self.said < A_MINUTE;
        if said {
            self.said += 1;
        } else {
            self.left_out += 1;
        }
        (said, left)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// For the tests that take [`LONGEST`].
    static ONE: Mutex<()> = Mutex::new(());

    #[test]
    fn the_limit_is_what_was_asked_and_off_otherwise() {
        assert_eq!(["45", " 1 ", "0", "", "x", "2", "99999"].map(limit_of), [Some(45), Some(45), None, None, None, Some(5), Some(5000)]);
    }

    fn taken(place: usize, us: u32) -> Taken {
        let mut parts = vec![0; PARTS];
        parts[place] = us;
        Taken { parts, lists: 200, faults: 900, ..Taken::default() }
    }

    #[test]
    fn a_line_says_what_grew_and_leaves_out_what_did_not() {
        let (usual, mut slow) = (taken(11, 2_000), taken(11, 15_000));
        slow.bytes[0] = 3 << 20;
        slow.faults = 12_000;
        slow.phases = vec![0; 2 * PHASES];
        (slow.phases[7], slow.phases[PHASES + 7], slow.phases[8]) = (9_000, 4_000, 900);
        slow.longest = Longest { ns: 31_000_000, off_ns: 9_000_000, wait: (8_000_000, 2), phase: Some(9999) };
        let (work, slow_work) = ([5_000, 700], [5_100, 9_700]);
        let around: Vec<Seen> = (0..30).map(|_| Seen { us: 34_000, draws: 1_600, work: &work, taken: &usual }).collect();
        let text = line(12.5, &Seen { us: 60_000, draws: 5_000, work: &slow_work, taken: &slow }, &around, &["pacing", "making"]);
        assert!(text.starts_with("slow frame: 60.0 ms at 12.50 s, those around it 34.0; draws 5000 against 1600; "), "{text}");
        assert!(text.contains("; phases that grew: phase 7 9.0 against 0.0 (4.0 off the processor);"), "{text}");
        // The most first; what is as ever is not there.
        assert!(text.contains("grew: submit: TextureSend 15.0 against 2.0, making 9.7 against 0.7;"), "{text}");
        assert!(!text.contains("pacing"), "{text}");
        assert!(text.contains("longest list 31.0 ms (phase 9999), 9.0 of it off the processor, longest wait in it 8.0 (wait: guards' lock)"), "{text}");
        assert!(text.contains("3.0 MB of textures against 0.0") && text.contains("page faults 12000 against 900"), "{text}");
        let same = line(1.0, &Seen { us: 50_000, draws: 1, work: &work, taken: &usual }, &around, &["pacing", "making"]);
        assert!(same.contains("grew: none of the layer's;"), "{same}");
        // (The first frame of a run has nothing around it.)
        assert!(line(0.0, &Seen { us: 50_000, draws: 1, work: &work, taken: &Taken::default() }, &[], &["a", "b"]).contains("around it 0.0"));
    }

    #[test]
    fn a_frame_has_what_was_added_since_the_one_before() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let mut last = Last::default();
        last.frame();
        place(11, 7_000_000);
        waited(12, 2_000_000, true);
        in_phase(250, 3_000, 1_000);
        in_phase(9_999, 1, 1);
        BYTES.add(Sent::Buffers as usize, 4096);
        let t = last.frame();
        assert!(t.parts[11] >= 7_000 && t.parts[PLACES + 12] >= 2_000 && t.bytes[1] >= 4096 && t.made >= 1, "{t:?}");
        assert_eq!((t.phases[250], t.phases[PHASES + 250]), (3_000, 1_000));
        assert!(t.parts.len() == PARTS && (0..PARTS).all(|i| !part_name(i).is_empty() || i == PLACES || i == PLACES + 1));
        // One making inside another is counted once.
        let outer = Made((!IN_MAKING.replace(true)).then(|| (crate::timeline::now(), std::panic::Location::caller())));
        let inner = Made((!IN_MAKING.replace(true)).then(|| (crate::timeline::now(), std::panic::Location::caller())));
        assert!(outer.0.is_some() && inner.0.is_none());
        std::thread::sleep(std::time::Duration::from_millis(5));
        drop(inner);
        assert!(IN_MAKING.get());
        drop(outer);
        let t = last.frame();
        assert!(!IN_MAKING.get() && t.parts[PLACES + MAKING as usize] >= 5_000, "{t:?}");
        let memory = vec![1u8; 32 << 20];
        std::hint::black_box(&memory);
        assert!(last.frame().faults > 0, "first touch is a page fault");
    }

    /// The thread that slept in its list was off the processor for it, and the longest list is the frame's.
    #[test]
    fn the_longest_list_is_told_with_its_phase_and_the_time_off_the_processor() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        *LONGEST.lock().unwrap() = Longest::default();
        phase(Some(1));
        OPEN.set(Some((crate::timeline::now(), crate::phases::timestamp(), crate::phases::thread_cycles())));
        std::thread::sleep(std::time::Duration::from_millis(40));
        waited(2, 30_000_000, false);
        list_close();
        assert_eq!(OPEN.get(), None);
        let l = *LONGEST.lock().unwrap();
        assert!(l.ns >= 39_000_000 && l.off_ns > l.ns / 2 && l.off_ns <= l.ns, "{l:?}");
        assert_eq!((l.phase, l.wait), (Some(1), (30_000_000, 2)));
        // A close with no reset noted (the switch off) counts nothing.
        list_close();
        assert_eq!(*LONGEST.lock().unwrap(), l);
        phase(None);
    }

    #[test]
    fn a_line_told_early_is_not_told_again() {
        not_due(1.5, "a".into());
        not_due(1.6, "b".into());
        assert!(due(1.5) && !due(1.5));
        std::mem::take(&mut *NOT_DUE.lock().unwrap());
        assert!(!due(1.6));
    }

    #[test]
    fn a_scene_that_is_slow_throughout_fills_no_log() {
        let mut lines = Lines::default();
        let said = (0..1500).filter(|n| lines.take(f64::from(*n) * 0.04).0).count();
        assert_eq!(said, A_MINUTE as usize);
        assert_eq!(lines.take(61.0), (true, Some(1500 - A_MINUTE)));
        assert_eq!(lines.take(61.1), (true, None));
    }
}
