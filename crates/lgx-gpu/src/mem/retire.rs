//! Card objects let go, destroyed once the card is past every list that may name them.
//!
//! A list may name a thing from the moment it is opened, and reaches the card later: it is still being recorded, or
//! closed, or held behind a fence. So a thing let go first waits until every list opened before that moment
//! ([`Recording`]) was sent or given up. Only then are the last points of all submission lanes (a host queue's
//! timeline, the presenter's; told to [`submitted`] ahead of each submission) noted for it, and it goes once the card
//! has passed them. [`collect`] does both, in each submission's prologue. Out of order across lanes.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ash::vk;

/// Lanes: the host queues, then the presenter.
pub const LANES: usize = crate::sub::MAX_QUEUES + 1;
pub const PRESENT_LANE: usize = crate::sub::MAX_QUEUES;

/// A list opened this long ago and not executed since is taken for abandoned: nothing waits for it any more.
const ABANDONED: Duration = Duration::from_secs(10);
/// Each lane's timeline semaphore (raw handle; 0: the lane is not open).
static SEMS: [AtomicU64; LANES] = [const { AtomicU64::new(0) }; LANES];

/// Card bytes of images let go and not yet destroyed.
pub static RETIRING_BYTES: AtomicU64 = AtomicU64::new(0);
pub static RETIRED: AtomicU64 = AtomicU64::new(0);
pub static DESTROYED: AtomicU64 = AtomicU64::new(0);

/// A thing to destroy.
pub enum Thing {
    /// An image, its views and its place in card memory (`crate::mem::heap`).
    Image { image: vk::Image, place: Option<crate::mem::heap::Place>, views: Vec<vk::ImageView>, bytes: u64 },
    /// Anything else: run with the device once the card is past.
    Run(Box<dyn FnOnce(&ash::Device) + Send>),
}

// SAFETY: Vulkan handles, destroyed once, by the collector.
unsafe impl Send for Thing {}

impl Thing {
    fn bytes(&self) -> u64 {
        match self {
            Thing::Image { bytes, .. } => *bytes,
            Thing::Run(_) => 0,
        }
    }

    /// # Safety
    /// The card is past every use of the thing; nothing names it any more.
    unsafe fn destroy(self, d: &ash::Device) {
        match self {
            // SAFETY: the caller's.
            Thing::Image { image, place, views, .. } => {
                // SAFETY: the caller's.
                unsafe {
                    for v in views {
                        d.destroy_image_view(v, None);
                    }
                    d.destroy_image(image, None);
                }
                if let Some(p) = place {
                    crate::mem::heap::give(d, p);
                }
            }
            Thing::Run(f) => f(d),
        }
    }
}

type Points = [u64; LANES];

/// What a thing let go waits for.
enum Behind {
    /// Every list opened before this one was, by serial.
    Lists(u64),
    /// The card, on each lane (0: nothing there).
    Card(Points),
}

struct Item {
    behind: Behind,
    thing: Thing,
}

/// The lists opened and not yet sent or given up.
struct Lists {
    /// The serial of the next list opened.
    next: u64,
    /// By serial, with when it was opened; no time once it is part of a submission, which goes out however long it is
    /// held.
    open: BTreeMap<u64, Option<Instant>>,
}

/// The things let go and what they wait for.
struct Line {
    /// The last point submitted on each lane (0: none yet).
    submitted: [AtomicU64; LANES],
    lists: Mutex<Lists>,
    pending: Mutex<Vec<Item>>,
}

static LINE: Line = Line::new();

fn held<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Line {
    const fn new() -> Line {
        Line {
            submitted: [const { AtomicU64::new(0) }; LANES],
            lists: Mutex::new(Lists { next: 1, open: BTreeMap::new() }),
            pending: Mutex::new(Vec::new()),
        }
    }

    fn open(&self, at: Option<Instant>) -> u64 {
        let mut l = held(&self.lists);
        let serial = l.next;
        l.next += 1;
        l.open.insert(serial, at);
        serial
    }

    fn points(&self) -> Points {
        std::array::from_fn(|i| self.submitted[i].load(Ordering::Acquire))
    }

    fn retire(&self, thing: Thing) {
        let before = {
            let l = held(&self.lists);
            (!l.open.is_empty()).then_some(l.next)
        };
        // (A list leaves `lists` after its points were told, so the points read here hold those of all that left.)
        let behind = before.map_or_else(|| Behind::Card(self.points()), Behind::Lists);
        held(&self.pending).push(Item { behind, thing });
    }

    /// Takes the things nothing can name any more, `completed(lane)` being what the card has passed.
    fn take_passed(&self, now: Instant, mut completed: impl FnMut(usize) -> u64) -> Vec<Thing> {
        // (Held from before the look at the lists: a thing let go after it may wait for a list opened after it, which
        // that look does not know.)
        let mut p = held(&self.pending);
        // The oldest list still to be sent.
        let oldest = {
            let mut l = held(&self.lists);
            while let Some((&serial, &Some(at))) = l.open.first_key_value()
                && now.saturating_duration_since(at) > ABANDONED
            {
                l.open.remove(&serial);
                crate::obj::once!(info, "lgx: a list was opened over 10 s ago and not executed; card objects no longer wait for it");
            }
            l.open.first_key_value().map_or(u64::MAX, |(&serial, _)| serial)
        };
        let points = self.points();
        let mut gone = Vec::new();
        let mut i = 0;
        while i < p.len() {
            if matches!(p[i].behind, Behind::Lists(before) if oldest >= before) {
                p[i].behind = Behind::Card(points);
            }
            let passed = match &p[i].behind {
                Behind::Lists(_) => false,
                Behind::Card(points) => points.iter().enumerate().all(|(lane, &pt)| pt == 0 || completed(lane) >= pt),
            };
            if passed {
                gone.push(p.swap_remove(i).thing);
            } else {
                i += 1;
            }
        }
        gone
    }
}

/// A list opened and not yet sent: what is let go meanwhile stays until this is dropped, after the submission that
/// takes the list told its last point, or when the list is given up.
pub struct Recording(u64);

impl Recording {
    /// A list is opened.
    pub fn open() -> Recording {
        Recording(LINE.open(Some(Instant::now())))
    }

    /// A closed list is executed again.
    pub fn again() -> Recording {
        Recording(LINE.open(None))
    }

    /// The list is part of a submission.
    pub fn taken(self) -> Recording {
        // (Also where it was taken for abandoned: what is let go from here on waits for it again.)
        held(&LINE.lists).open.insert(self.0, None);
        self
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        held(&LINE.lists).open.remove(&self.0);
    }
}

/// Things let go and not yet destroyed.
pub fn pending_count() -> usize {
    held(&LINE.pending).len()
}

/// Lane `lane` is open, with its timeline semaphore.
pub fn lane(lane: usize, sem: vk::Semaphore) {
    SEMS[lane].store(ash::vk::Handle::as_raw(sem), Ordering::Release);
}

/// Lane `lane` is about to submit work that signals `point`. Told ahead of the submission, so that nothing let go on
/// another thread just then misses it.
pub fn submitted(lane: usize, point: u64) {
    LINE.submitted[lane].fetch_max(point, Ordering::AcqRel);
}

/// `thing` is let go: destroyed once every list opened so far was sent or given up and the card is past them.
pub fn retire(thing: Thing) {
    RETIRING_BYTES.fetch_add(thing.bytes(), Ordering::Relaxed);
    RETIRED.fetch_add(1, Ordering::Relaxed);
    LINE.retire(thing);
}

/// `thing` is used by lane `lane` only, up to `point`: destroyed once that lane passes it, whatever the other lanes
/// hold (a staging slice its own queue's prologue copied from; another queue's submission held behind a title fence
/// does not keep it).
pub fn retire_on(lane: usize, point: u64, thing: Thing) {
    let mut points: Points = [0; LANES];
    points[lane] = point;
    RETIRING_BYTES.fetch_add(thing.bytes(), Ordering::Relaxed);
    RETIRED.fetch_add(1, Ordering::Relaxed);
    held(&LINE.pending).push(Item { behind: Behind::Card(points), thing });
}

/// Destroys the things the card is past (each lane's completed value read once). From a submission's prologue.
pub fn collect(d: &ash::Device) {
    let mut done: Points = [u64::MAX; LANES];
    let mut read = [false; LANES];
    let completed = |i: usize, done: &mut Points, read: &mut [bool; LANES]| {
        if !read[i] {
            read[i] = true;
            let sem = SEMS[i].load(Ordering::Acquire);
            // SAFETY: a live timeline semaphore of this device (lanes live as long as the process).
            let at = if sem == 0 { 0 } else { unsafe { d.get_semaphore_counter_value(ash::vk::Handle::from_raw(sem)) }.unwrap_or(0) };
            // (A lost card has finished nothing, whichever way its driver says so.)
            done[i] = if at == lgx_vk::submit::LOST { 0 } else { at };
        }
        done[i]
    };
    let gone = LINE.take_passed(Instant::now(), |i| completed(i, &mut done, &mut read));
    for thing in gone {
        RETIRING_BYTES.fetch_sub(thing.bytes(), Ordering::Relaxed);
        DESTROYED.fetch_add(1, Ordering::Relaxed);
        // SAFETY: every list that could name the thing was sent and the card is past it; nothing opened later does.
        unsafe { thing.destroy(d) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    /// Counts a thing's end: dropped with its closure, run or not.
    struct Count(Arc<AtomicUsize>);
    impl Drop for Count {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn counted(n: &Arc<AtomicUsize>) -> Thing {
        let c = Count(n.clone());
        Thing::Run(Box::new(move |_| drop(c)))
    }

    fn count(n: &Arc<AtomicUsize>) -> usize {
        n.load(Ordering::Relaxed)
    }

    /// Lets the things go that may, the card being at `c`.
    fn run(line: &Line, c: [u64; 2]) {
        drop(line.take_passed(Instant::now(), |l| if l < 2 { c[l] } else { 0 }));
    }

    fn told(line: &Line, lane: usize, point: u64) {
        line.submitted[lane].fetch_max(point, Ordering::AcqRel);
    }

    /// An item goes only once every lane it saw is past; items go out of order across lanes.
    #[test]
    fn retire_after_every_lane() {
        let line = Line::new();
        let [n, late] = [0; 2].map(|_| Arc::new(AtomicUsize::new(0)));
        told(&line, 0, 10);
        told(&line, 1, 5);
        line.retire(counted(&n)); // needs lane 0 >= 10 and lane 1 >= 5
        told(&line, 1, 7);
        line.retire(counted(&late)); // needs 10 and 7
        run(&line, [9, 7]);
        assert_eq!((count(&n), count(&late)), (0, 0));
        run(&line, [10, 6]);
        assert_eq!((count(&n), count(&late)), (1, 0));
        run(&line, [10, 7]);
        assert_eq!((count(&n), count(&late)), (1, 1));
    }

    /// A list open when a thing is let go may name it: it stays until the list was sent and the card is past that.
    #[test]
    fn retire_after_the_lists_open_then() {
        let line = Line::new();
        let n = Arc::new(AtomicUsize::new(0));
        told(&line, 0, 3);
        let list = line.open(Some(Instant::now()));
        line.retire(counted(&n));
        let later = line.open(Some(Instant::now()));
        run(&line, [3, 0]);
        assert_eq!(count(&n), 0, "the list is not sent");
        told(&line, 0, 4);
        held(&line.lists).open.remove(&list);
        run(&line, [3, 0]);
        assert_eq!(count(&n), 0, "the card is not past the list");
        told(&line, 0, 9);
        run(&line, [4, 0]);
        assert_eq!(count(&n), 1, "neither the later list nor later work keeps it");
        held(&line.lists).open.remove(&later);
    }

    /// A list nobody executes keeps things for a while only; one held in a submission keeps them however long.
    #[test]
    fn an_abandoned_list_does_not_keep_things() {
        let line = Line::new();
        let long_ago = Instant::now();
        let now = long_ago + 2 * ABANDONED;
        let n = Arc::new(AtomicUsize::new(0));
        let sent = line.open(None);
        line.open(Some(long_ago));
        line.retire(counted(&n));
        drop(line.take_passed(now, |_| 0));
        assert_eq!(count(&n), 0, "the held submission");
        held(&line.lists).open.remove(&sent);
        drop(line.take_passed(now, |_| 0));
        assert_eq!(count(&n), 1);
    }
}
