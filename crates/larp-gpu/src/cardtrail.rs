//! What the card's memory held in the last seconds, for the report of a lost card: its own memory in
//! use against the budget Windows gives, and the PC's memory shared with the card, where Windows
//! moves what does not fit. Kept from the looks the layer takes anyway (`Host::video_memory`), so
//! that a lost card is asked nothing, and without a lock, as a stuck thread may hold any.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Looks kept beside the last, and the least time between two of them.
const KEPT: usize = 8;
const APART_MS: u64 = 1_000;

/// One look: when (ms since the first, plus one; 0: none), then use, budget and shared in MB.
struct Slot([AtomicU64; 4]);

impl Slot {
    const fn new() -> Self {
        Self([const { AtomicU64::new(0) }; 4])
    }

    fn write(&self, look: [u64; 4]) {
        for (to, v) in self.0.iter().zip(look) {
            to.store(v, Relaxed);
        }
    }

    fn read(&self) -> Option<[u64; 4]> {
        let look = self.0.each_ref().map(|v| v.load(Relaxed));
        (look[0] != 0).then_some(look)
    }
}

/// The last look, and one a second before it. (A look read while it is written may mix two: they are
/// MB of the same second.)
struct Trail {
    last: Slot,
    kept: [Slot; KEPT],
    next: AtomicU64,
    /// When a look was kept last.
    at: AtomicU64,
}

impl Trail {
    const fn new() -> Self {
        Self {
            last: Slot::new(),
            kept: [const { Slot::new() }; KEPT],
            next: AtomicU64::new(0),
            at: AtomicU64::new(0),
        }
    }

    fn seen(&self, ms: u64, [used, budget, shared]: [u64; 3]) {
        let look = [ms + 1, used >> 20, budget >> 20, shared >> 20];
        self.last.write(look);
        let at = self.at.load(Relaxed);
        if (at == 0 || look[0] >= at + APART_MS)
            && self
                .at
                .compare_exchange(at, look[0], Relaxed, Relaxed)
                .is_ok()
        {
            self.kept[self.next.fetch_add(1, Relaxed) as usize % KEPT].write(look);
        }
    }

    fn line(&self, ms: u64) -> String {
        let ago = |at: u64| (ms + 1).saturating_sub(at) as f64 / 1e3;
        let Some([at, used, budget, shared]) = self.last.read() else {
            return "the card's memory was never looked at".to_owned();
        };
        let mut before: Vec<_> = self
            .kept
            .iter()
            .filter_map(Slot::read)
            .filter(|l| l[0] < at)
            .collect();
        before.sort_unstable();
        let over = if used > budget {
            format!(", {} MB OVER", used - budget)
        } else {
            String::new()
        };
        let mut text = format!(
            "the card's own memory in use {used} MB of a budget of {budget} MB{over}, the PC's shared with the card {shared} MB, \
             at the last look, {:.1} s before",
            ago(at)
        );
        if !before.is_empty() {
            text.push_str("; earlier (s before: in use/budget, shared):");
            for (n, [at, used, budget, shared]) in before.into_iter().enumerate() {
                text.push_str(&format!(
                    "{} {:.1}: {used}/{budget}, {shared}",
                    if n == 0 { "" } else { ";" },
                    ago(at)
                ));
            }
        }
        text
    }
}

static TRAIL: Trail = Trail::new();

fn now() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
}

/// A look was taken: the card's own memory in use, its budget, the PC's shared in use, in bytes.
pub(crate) fn seen(look: [u64; 3]) {
    TRAIL.seen(now(), look);
}

/// The looks in words, for the report of a lost card.
pub(crate) fn line() -> String {
    TRAIL.line(now())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;

    #[test]
    fn a_report_has_the_last_look_and_one_a_second_before_it() {
        let trail = Trail::new();
        assert_eq!(trail.line(5), "the card's memory was never looked at");
        // Sixty looks a second for twenty seconds, the shared part growing 10 MB a second.
        for k in 0..1_200u64 {
            let ms = k * 1_000 / 60;
            trail.seen(ms, [6_000 * MB, 7_000 * MB, (200 + ms / 100) * MB]);
        }
        let text = trail.line(22_000);
        assert!(text.starts_with("the card's own memory in use 6000 MB of a budget of 7000 MB, the PC's shared with the card 399 MB"), "{text}");
        assert!(text.contains("2.0 s before;"), "{text}");
        let earlier = text.split("shared):").nth(1).unwrap();
        let shared: Vec<u64> = earlier
            .split(';')
            .map(|l| l.rsplit(' ').next().unwrap().parse().unwrap())
            .collect();
        assert_eq!(shared.len(), KEPT, "{text}");
        assert!(
            shared
                .windows(2)
                .all(|w| (10..=11).contains(&(w[1] - w[0]))),
            "oldest first, a second apart: {text}"
        );
    }

    #[test]
    fn use_past_the_budget_is_said() {
        let trail = Trail::new();
        trail.seen(0, [7_100 * MB, 7_000 * MB, 0]);
        let text = trail.line(100);
        assert!(text.contains("100 MB OVER"), "{text}");
        assert!(
            !text.contains("earlier"),
            "the only look is not said twice: {text}"
        );
    }
}
