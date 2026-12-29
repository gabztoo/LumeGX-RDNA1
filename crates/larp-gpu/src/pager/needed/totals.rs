//! All the loads that waited for the full pool since the start, by kind, for tests.
//!
//! The line of refusals tells the last minute from whatever moment it came at, so two short runs
//! cannot be compared by it. `LARP_TEST_POOL_TOTALS=5` says every five seconds what has waited since the
//! start, refused or not in between: one line less another is the stretch between them.

use super::*;

/// A wait of this long or more is counted apart.
const LONG_WAIT: Duration = Duration::from_secs(1);

/// Of one kind of load: how many waited, how many of them for [`LONG_WAIT`], the longest, and all
/// their waits together (of those that came in).
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(super) struct Total {
    pub(super) waited: u64,
    pub(super) long: u64,
    pub(super) longest: Duration,
    pub(super) all: Duration,
}

static TOTALS: Mutex<BTreeMap<u8, Total>> = Mutex::new(BTreeMap::new());

fn totals() -> std::sync::MutexGuard<'static, BTreeMap<u8, Total>> {
    TOTALS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The seconds between two lines; 0: none.
fn every() -> u64 {
    static EVERY: OnceLock<u64> = OnceLock::new();
    *EVERY.get_or_init(|| {
        let asked = std::env::var("LARP_TEST_POOL_TOTALS").ok();
        asked.and_then(|v| v.trim().parse().ok()).unwrap_or(0)
    })
}

impl Total {
    /// One was refused `before` after its first refusal, the last time, and is now again after
    /// `long`, or `came_in`.
    pub(super) fn goes_on(&mut self, before: Duration, long: Duration, came_in: bool) {
        self.long += u64::from(before < LONG_WAIT && long >= LONG_WAIT);
        self.longest = self.longest.max(long);
        if came_in {
            self.all += long;
        }
    }
}

/// A load of the store `store` begins to wait.
pub(super) fn begins(store: u8) {
    if every() != 0 {
        totals().entry(store).or_default().waited += 1;
    }
}

/// It is refused again at `now`, or `came_in`; its last try is still in `w`.
pub(super) fn goes_on(w: &Wait, now: Instant, came_in: bool) {
    if every() != 0 {
        let (before, long) = (w.tried.duration_since(w.since), now.duration_since(w.since));
        totals().entry(w.store).or_default().goes_on(before, long, came_in);
    }
}

/// Once a second.
pub(super) fn second() {
    static SECONDS: AtomicU64 = AtomicU64::new(0);
    let every = every();
    if every == 0 || !(SECONDS.fetch_add(1, Relaxed) + 1).is_multiple_of(every) {
        return;
    }
    let mut waiting = BTreeMap::<u8, u64>::new();
    let now = Instant::now();
    for w in known().waits.values().filter(|w| now.duration_since(w.tried) < GONE) {
        *waiting.entry(w.store).or_default() += 1;
    }
    let all = totals().clone();
    let ranges = ranges();
    let kinds = all.iter().map(|(store, t)| {
        let name = ranges.iter().find(|r| r.2 == *store).and_then(|r| name_at(r.0));
        format!(
            "{} {}/{}/{:.2}/{:.1}/{}",
            name.unwrap_or_else(|| format!("store{store}")),
            t.waited,
            t.long,
            t.longest.as_secs_f64(),
            t.all.as_secs_f64(),
            waiting.get(store).unwrap_or(&0)
        )
    });
    let kinds = kinds.collect::<Vec<_>>().join(", ");
    let t = title();
    tracing::info!(
        in_use_mb = t.used() >> 20,
        budget_mb = t.budget() >> 20,
        tries = TRIES.load(Relaxed),
        loans = LOANS.load(Relaxed),
        kinds,
        "streamed memory: what the full pool refused since the start (kinds: how many waited, how many of them a second or \
         more, the longest and all their waits in seconds, how many wait now; LARP_TEST_POOL_TOTALS={every})"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A wait counts once as long, when it gets so, also where the load never comes in.
    #[test]
    fn a_long_wait_counts_once() {
        let ms = Duration::from_millis;
        let mut t = Total::default();
        for (before, long) in [(0, 300), (300, 999), (999, 1000), (1000, 2500)] {
            t.goes_on(ms(before), ms(long), false);
        }
        assert_eq!((t.long, t.longest, t.all), (1, ms(2500), Duration::ZERO));
        t.goes_on(ms(2500), ms(2600), true);
        t.goes_on(ms(0), ms(1200), true);
        t.goes_on(ms(0), ms(100), true);
        assert_eq!((t.long, t.longest, t.all), (2, ms(2600), ms(3900)));
    }
}
