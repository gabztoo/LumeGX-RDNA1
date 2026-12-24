//! The twins of depth textures ([`crate::resource::Twin`]) take the card's
//! memory only while shaders write them.
//!
//! The title makes every shadow map a depth texture it may also write as
//! unordered access, and writes the view for that as it makes the texture. So
//! each has a twin from its first use on: about 315 in play, 200 MB, of which a
//! frame writes some ten.
//!
//! The twin's host object is made as before, and the views made of it stay right
//! for as long as it lives. Only its memory comes and goes: it is made **not
//! resident**, which takes none of the card's, is made resident ahead of the
//! first submission with a list that names it ([`needed`]), and is evicted once
//! it was named by none for some seconds and the card is short of memory ([`frame`]). What it holds is the
//! system's to keep meanwhile, so a twin that comes back holds what it did.
//!
//! **No list runs that uses a twin which is away.** A list says which twins it
//! uses where it records them: a copy, a barrier into or out of unordered
//! access, an unordered view that is bound (`HostList::holds_twin`). A shader
//! may also pick such a view from the heap by an index, which no list can say;
//! the title has the texture in the unordered access layout then, so a twin
//! whose texture the lists sent so far leave there stays ([`Stay::open`]).
//! And a twin goes only once every submission that named it has finished
//! (frame generation's queue reads none). All of it is done under [`TWINS`]'
//! lock: a submission counts itself before it asks for its twins, so an evicting
//! thread sees it or comes first. Where the system refuses to bring one in, the submission stands
//! under that lock and asks again, as for the streamed textures' heaps (`crate::seat`): for up to a
//! minute, said every 5 s, and then the run ends with the reason.
//!
//! What goes is the card's memory alone: Windows' commit for a twin stays as it is.
//!
//! **Off: twins are resident from their making to their end** unless it is asked for. The card
//! test `the_card_stays_as_twins_come_and_go` lost an RX 5700 XT (0x887A0007) both times it was
//! run there, once with room and once nearly full, as soon as twins went away while the queues
//! worked; as long as they only came it stood. No list named one that was away.
//!
//! `LARP_TWIN_AWAY`: seconds: they go that long after their last use, on every card; `short`: after
//! 5, only while the card is short of memory (`crate::cardmem::short`); unset or `0`: never.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError, Weak};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use crate::resource::Twin;

/// How long a twin stays after the last submission that named it; `None`: for good.
fn idle() -> Option<Duration> {
    static IDLE: OnceLock<Option<Duration>> = OnceLock::new();
    *IDLE.get_or_init(|| {
        let asked = std::env::var("LARP_TWIN_AWAY").ok();
        let idle = seconds(asked.as_deref());
        match idle {
            Some(idle) => tracing::info!(
                seconds = idle.as_secs(),
                "depth twins: out of the card's memory while no list writes them (LARP_TWIN_AWAY)"
            ),
            None => tracing::info!("depth twins: they stay in the card's memory (LARP_TWIN_AWAY)"),
        }
        idle
    })
}

/// Whether twins go now, asked to: always with seconds, else while the card is `short`.
fn goes(asked: Option<&str>, short: impl FnOnce() -> bool) -> bool {
    asked.is_some_and(|s| s.trim() != "short") || short()
}

fn seconds(asked: Option<&str>) -> Option<Duration> {
    const DEFAULT: u64 = 5;
    let seconds = match asked.map(str::trim) {
        None | Some("" | "off") => 0,
        Some("short") => DEFAULT,
        Some(s) => s.parse().unwrap_or(0),
    };
    // (Not below what a paused title may leave between two frames of a pass.)
    (seconds > 0).then(|| Duration::from_secs(seconds.clamp(1, 3600)))
}

/// The heap flag a twin is made with.
pub(crate) fn heap_flags() -> D3D12_HEAP_FLAGS {
    if idle().is_some() {
        D3D12_HEAP_FLAG_CREATE_NOT_RESIDENT
    } else {
        D3D12_HEAP_FLAG_NONE
    }
}

/// Whether a twin is in the card's memory, and what says when it may go: read and written under
/// [`TWINS`]' lock.
#[derive(Default)]
pub(crate) struct Stay {
    here: AtomicBool,
    /// The last submission that named it (`crate::host`'s count), and when, on [`now_ms`].
    used: AtomicU64,
    at: AtomicU64,
    /// The subresources of the depth texture ([`bits`]) that the lists sent so far leave in the
    /// unordered access layout.
    open: AtomicU64,
}

impl Stay {
    /// Of a twin just made with [`heap_flags`], its depth texture made in the unordered access
    /// layout (`open`) or not.
    pub(crate) fn new(open: bool) -> Stay {
        Stay {
            here: AtomicBool::new(idle().is_none()),
            open: AtomicU64::new(if open { u64::MAX } else { 0 }),
            ..Stay::default()
        }
    }

    fn may_go(&self, finished: u64, now: u64, idle: Duration) -> bool {
        self.here.load(Relaxed)
            && self.open.load(Relaxed) == 0
            && self.used.load(Relaxed) <= finished
            && now.saturating_sub(self.at.load(Relaxed)) >= idle.as_millis() as u64
    }
}

/// The subresources of a texture of `shape` that range `sub` names, a bit each: mip and slice,
/// whatever the plane; the last bit stands for all from the 64th on.
pub(crate) fn bits(sub: [u32; 6], shape: [u32; 3]) -> u64 {
    if sub == crate::barriers::WHOLE {
        return u64::MAX;
    }
    let [mips, slices, planes] = shape;
    let each = mips * slices;
    (0..each * planes)
        .filter(|&i| crate::barriers::names(sub, shape, i))
        .fold(0, |bits, i| bits | 1 << (i % each).min(63))
}

/// What a list's barriers leave of a depth texture in the unordered access layout, and what they
/// take out of it ([`bits`]).
#[derive(Default, Clone, Copy, PartialEq, Debug)]
pub(crate) struct Left {
    open: u64,
    shut: u64,
}

impl Left {
    /// The list's next entry takes `sub` of a texture of `shape` into that layout or out of it.
    pub(crate) fn entry(&mut self, into: bool, sub: [u32; 6], shape: [u32; 3]) {
        let mut bits = bits(sub, shape);
        if into {
            self.open |= bits;
            self.shut &= !bits;
            return;
        }
        if sub != crate::barriers::WHOLE {
            // (A plane alone, or one of those that share the last bit, does not empty the rest.)
            bits = if shape[2] > 1 { 0 } else { bits & !(1 << 63) };
        }
        self.shut |= bits;
        self.open &= !bits;
    }

    fn after(self, before: u64) -> u64 {
        before & !self.shut | self.open
    }
}

/// All twins alive that may go.
static TWINS: Mutex<Vec<Weak<Twin>>> = Mutex::new(Vec::new());

fn twins() -> MutexGuard<'static, Vec<Weak<Twin>>> {
    TWINS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Since the start: twins brought in and sent away, the bytes of each, the microseconds the
/// submissions waited for the first and the most one did, and those of the frames for the second.
static BROUGHT: AtomicU64 = AtomicU64::new(0);
static SENT: AtomicU64 = AtomicU64::new(0);
static BROUGHT_BYTES: AtomicU64 = AtomicU64::new(0);
static SENT_BYTES: AtomicU64 = AtomicU64::new(0);
static BROUGHT_US: AtomicU64 = AtomicU64::new(0);
static BROUGHT_MOST_US: AtomicU64 = AtomicU64::new(0);
static SENT_MOST_US: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// A twin was made.
pub(crate) fn made(twin: &Arc<Twin>) {
    if idle().is_none() {
        return;
    }
    twin.bytes()
        .for_each(|b| crate::hostmem::away(crate::hostmem::Pool::Textures, b, true));
    twins().push(Arc::downgrade(twin));
}

/// The last holder lets a twin go: its bytes are counted again, for the count's end with its
/// objects.
pub(crate) fn ends(twin: &Twin) {
    if !twin.stay.here.load(Relaxed) {
        twin.bytes()
            .for_each(|b| crate::hostmem::away(crate::hostmem::Pool::Textures, b, false));
    }
}

/// Ahead of the lists of submission `submission` (counted as started), one of which names `named`:
/// those that are away are resident when this returns, or the card is lost.
pub(crate) fn needed<'a>(
    device: &ID3D12Device,
    named: impl Iterator<Item = (&'a Arc<Twin>, Left)>,
    submission: u64,
) {
    if idle().is_none() {
        return;
    }
    let held = twins();
    let now = now_ms();
    let mut come: Vec<&Arc<Twin>> = Vec::new();
    for (twin, left) in named {
        let stay = &twin.stay;
        stay.used.fetch_max(submission, Relaxed);
        stay.at.store(now, Relaxed);
        stay.open
            .store(left.after(stay.open.load(Relaxed)), Relaxed);
        if !stay.here.load(Relaxed) {
            come.push(twin);
        }
    }
    if come.is_empty() {
        return;
    }
    let start = Instant::now();
    let brought = crate::seat::made_resident(
        device,
        come.clone(),
        |twins| twins.iter().flat_map(|t| t.objects()).collect(),
        |twins| twins.iter().flat_map(|t| t.bytes()).sum(),
        "depth twins",
        crate::shortmem::twins_refused_for(),
    );
    if let Err((away, why)) = brought {
        let (n, bytes) = (away.len(), away.iter().flat_map(|t| t.bytes()).sum::<u64>());
        // (None counts as here: another submission asks for them again. The end's own lines may
        // want the lock.)
        drop(held);
        // SAFETY: a plain query.
        if unsafe { device.GetDeviceRemovedReason() }.is_err() {
            // (Whoever sends the lists finds the card lost and says why.)
            tracing::error!(error = %why, "depth twins: not made resident: the card is lost");
            return;
        }
        let left = crate::commitmem::left() >> 20;
        let text = not_back(start.elapsed().as_secs(), n, bytes >> 20, left, &why);
        crate::host::fail(format_args!("{text}"));
    }
    let us = start.elapsed().as_micros() as u64;
    BROUGHT.fetch_add(come.len() as u64, Relaxed);
    BROUGHT_US.fetch_add(us, Relaxed);
    BROUGHT_MOST_US.fetch_max(us, Relaxed);
    for twin in come {
        twin.stay.here.store(true, Relaxed);
        // (Its idle time is not the wait for it.)
        twin.stay.at.store(now_ms(), Relaxed);
        for b in twin.bytes() {
            BROUGHT_BYTES.fetch_add(b, Relaxed);
            crate::hostmem::away(crate::hostmem::Pool::Textures, b, false);
        }
    }
}

/// Why the run ends with `n` twins of `mb` MB away still after `seconds`. (The launcher shows the
/// first 300 characters: what happened and what helps come first.)
fn not_back(seconds: u64, n: usize, mb: u64, left: u64, why: &windows::core::Error) -> String {
    format!(
        "out of memory: Windows did not give the shadow maps' memory back for {seconds} s, and nothing can be drawn without \
         it. Closing other programs, a larger page file or lower settings prevent it. ({n} depth twins, {mb} MB, not \
         resident; {left} MB of commit left; {why}; LARP_TWIN_AWAY=0: they stay in the card's memory)"
    )
}

/// A frame was presented: a few times a second, some of the twins no list named for long go.
pub(crate) fn frame() {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    const EVERY_MS: u64 = 250;
    let Some(idle) = idle() else { return };
    let now = now_ms();
    if now < NEXT.load(Relaxed) {
        return;
    }
    NEXT.store(now + EVERY_MS, Relaxed);
    static ASKED: OnceLock<Option<String>> = OnceLock::new();
    let asked = ASKED.get_or_init(|| std::env::var("LARP_TWIN_AWAY").ok());
    if goes(asked.as_deref(), crate::cardmem::short)
        && let Some(host) = crate::host::host()
    {
        go(&host.device, now, idle, crate::host::finished());
    }
}

/// How many twins go at once, for the time it takes the frame.
const AT_ONCE: usize = 8;

fn go(device: &ID3D12Device, now: u64, idle: Duration, finished: u64) -> usize {
    // (A submission has it: at a later frame.)
    let mut all = match TWINS.try_lock() {
        Ok(all) => all,
        Err(TryLockError::Poisoned(e)) => e.into_inner(),
        Err(TryLockError::WouldBlock) => return 0,
    };
    // (A twin whose last holder is here ends as `going` goes, behind the lock.)
    let mut going: Vec<Arc<Twin>> = Vec::new();
    all.retain(|twin| {
        let Some(twin) = (if going.len() < AT_ONCE {
            twin.upgrade()
        } else {
            None
        }) else {
            return twin.strong_count() > 0;
        };
        if twin.stay.may_go(finished, now, idle) {
            going.push(twin);
        }
        true
    });
    if going.is_empty() {
        return 0;
    }
    let start = Instant::now();
    let pages: Vec<_> = going.iter().flat_map(|t| t.objects()).collect();
    // SAFETY: live objects, resident, that no submission under way names (their counts), and none
    // to come before it has this lock.
    if let Err(e) = unsafe { device.Evict(&pages) } {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::warn!(error = %e, "depth twins: not evicted (said once)"));
        return 0;
    }
    SENT_MOST_US.fetch_max(start.elapsed().as_micros() as u64, Relaxed);
    SENT.fetch_add(going.len() as u64, Relaxed);
    crate::lastchanges::note(crate::lastchanges::Kind::Evicted, going.iter().flat_map(|t| t.bytes()).sum::<u64>() >> 10);
    for twin in &going {
        twin.stay.here.store(false, Relaxed);
        for b in twin.bytes() {
            SENT_BYTES.fetch_add(b, Relaxed);
            crate::hostmem::away(crate::hostmem::Pool::Textures, b, true);
        }
    }
    drop(all);
    going.len()
}

/// For the card's memory line: how many twins there are and are here, and what coming and going
/// took. `None`: they all stay, or there are none.
pub(crate) fn line() -> Option<String> {
    idle()?;
    // (Ended behind the lock: `alive` goes last.)
    let alive: Vec<Arc<Twin>> = twins().iter().filter_map(Weak::upgrade).collect();
    if alive.is_empty() {
        return None;
    }
    let mb = |b: u64| b as f64 / f64::from(1 << 20);
    let sum = |of: &dyn Fn(&Twin) -> bool| {
        let some = alive.iter().filter(|t| of(t));
        some.fold((0, 0), |(n, b), t| (n + 1, b + t.bytes().sum::<u64>()))
    };
    let (n, bytes) = sum(&|_| true);
    let (here, here_bytes) = sum(&|t| t.stay.here.load(Relaxed));
    let (open, _) = sum(&|t| t.stay.open.load(Relaxed) != 0);
    let brought = BROUGHT.load(Relaxed);
    Some(format!(
        "depth twins: {here} of {n} in the card's memory, {:.0} of {:.0} MB ({open} for their layout); since the start brought in \
         {brought} ({:.0} MB; {:.2} ms each, a submission waited {:.1} ms at the most), sent away {} ({:.0} MB; {:.1} ms at the most)",
        mb(here_bytes),
        mb(bytes),
        mb(BROUGHT_BYTES.load(Relaxed)),
        BROUGHT_US.load(Relaxed) as f64 / 1e3 / brought.max(1) as f64,
        BROUGHT_MOST_US.load(Relaxed) as f64 / 1e3,
        SENT.load(Relaxed),
        mb(SENT_BYTES.load(Relaxed)),
        SENT_MOST_US.load(Relaxed) as f64 / 1e3,
    ))
}

/// `objects` as what residency calls take.
pub(crate) fn pageable<T: Interface>(object: &T) -> Option<ID3D12Pageable> {
    object.cast().ok()
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use tests::card::{hear as debug_hear_for_test, said as debug_said_for_test};
