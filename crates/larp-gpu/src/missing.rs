//! What was refused and is missing still: one line in the log each [`EVERY`]
//! while there is any, one when there is none any more, so that a log shows
//! what a player sees. The first refusals are said where they happen, most of
//! them once; whether the thing came later is said here.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(30);

/// Title textures with no host copy for want of memory: those only read, and
/// those the card writes (targets, depth, unordered access).
static TEXTURES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// A title texture was refused for the first time (`gone`: was made since, or
/// was let go).
pub(crate) fn texture(written: bool, gone: bool) {
    let n = &TEXTURES[usize::from(written)];
    if gone { n.fetch_sub(1, Relaxed) } else { n.fetch_add(1, Relaxed) };
}

/// What is missing now, by the line's order, and what was refused in all.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Now {
    pipelines: u64,
    textures: u64,
    targets: u64,
    /// The alias pool's heap: for so many seconds.
    pool_s: Option<u64>,
    fed_bytes: u64,
    buffers: u64,
    pieces: u64,
    /// Reads of streamed textures' levels, and texture objects' contents.
    levels: u64,
    /// Since the start: depth textures without a twin, chunks of ray tracing's
    /// buffers, lists lost.
    twinless: u64,
    structures: u64,
    lost: u64,
}

impl Now {
    fn read() -> Now {
        Now {
            pipelines: crate::pipeline::lacking(),
            textures: TEXTURES[0].load(Relaxed),
            targets: TEXTURES[1].load(Relaxed),
            pool_s: crate::poolheap::waits_for(),
            fed_bytes: crate::heapfeed::owed(),
            buffers: crate::shadow::owed(),
            pieces: crate::pieces::owed(),
            levels: crate::mips::owed() + crate::texevents::owed::owed(),
            twinless: crate::resource::twinless(),
            structures: crate::sparse::structures_refused(),
            lost: crate::shortmem::times_lost(),
        }
    }

    /// What is asked for again until it is there.
    fn waiting(&self) -> bool {
        self.pool_s.is_some()
            || [self.pipelines, self.textures, self.targets, self.fed_bytes, self.buffers, self.pieces, self.levels].iter().any(|&n| n > 0)
    }

    /// The line's parts that are not nothing.
    fn text(&self) -> String {
        let mut parts = Vec::new();
        if let Some(s) = self.pool_s {
            parts.push(format!("the alias pool's heap (for {s} s: no targets on the card)"));
        }
        for (n, what) in [
            (self.targets, "targets"),
            (self.textures, "textures"),
            (self.pipelines, "pipelines"),
            (self.fed_bytes.div_ceil(1024), "KB of the fed heap"),
            (self.buffers, "buffers' bytes"),
            (self.pieces, "pieces' bytes"),
            (self.levels, "textures' levels"),
            (self.twinless, "depth twins (not asked for again)"),
            (self.structures, "refusals of ray tracing memory since the start"),
            (self.lost, "lists lost since the start"),
        ] {
            if n > 0 {
                parts.push(format!("{n} {what}"));
            }
        }
        parts.join(", ")
    }
}

/// When a line is due.
#[derive(Default)]
struct Lines {
    said: Option<(Instant, Now)>,
}

enum Say {
    Nothing,
    Missing,
    AllThere,
}

impl Lines {
    /// What is said at `now`: what is missing, each [`EVERY`] while something is
    /// waited for or a loss was added; once, that all of it is there.
    fn say(&mut self, now: Instant, is: Now) -> Say {
        let said = self.said.as_ref();
        if !is.waiting() {
            let was = said.map_or(Now::default(), |(_, was)| *was);
            let more = (is.twinless, is.structures, is.lost) != (was.twinless, was.structures, was.lost);
            if !more && !was.waiting() {
                return Say::Nothing;
            }
            self.said = Some((now, is));
            return if more { Say::Missing } else { Say::AllThere };
        }
        if said.is_some_and(|(at, was)| was.waiting() && now.saturating_duration_since(*at) < EVERY) {
            return Say::Nothing;
        }
        self.said = Some((now, is));
        Say::Missing
    }
}

/// Once a second (`crate::hostmem::second`).
pub(crate) fn second() {
    static LINES: Mutex<Lines> = Mutex::new(Lines { said: None });
    let is = Now::read();
    let left = crate::commitmem::left() >> 20;
    match LINES.lock().unwrap_or_else(|e| e.into_inner()).say(Instant::now(), is) {
        Say::Nothing => {}
        Say::AllThere => tracing::info!("refused memory: all that was asked for again is there now; {left} MB of commit left"),
        Say::Missing => {
            let (used, budget) = crate::cardmem::figures().map_or((0, 0), |f| (f.used >> 20, f.budget >> 20));
            tracing::warn!(
                "refused memory: missing now: {}; {left} MB of commit left, the card {used} MB of {budget} MB",
                is.text()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_missing_is_said_each_half_minute_and_once_when_it_is_there() {
        let start = Instant::now();
        let mut lines = Lines::default();
        let mut said = Vec::new();
        for s in 0..200u64 {
            let is = Now { targets: if (10..90).contains(&s) { 3 } else { 0 }, lost: u64::from(s >= 150), ..Now::default() };
            match lines.say(start + Duration::from_secs(s), is) {
                Say::Nothing => {}
                Say::Missing => said.push((s, is.text())),
                Say::AllThere => said.push((s, "all".into())),
            }
        }
        let three = "3 targets".to_owned();
        assert_eq!(
            said,
            [(10, three.clone()), (40, three.clone()), (70, three), (90, "all".into()), (150, "1 lists lost since the start".into())]
        );
    }

    #[test]
    fn the_line_names_only_what_is_missing() {
        let is = Now { pool_s: Some(17), fed_bytes: 1500, pipelines: 2, ..Now::default() };
        assert_eq!(is.text(), "the alias pool's heap (for 17 s: no targets on the card), 2 pipelines, 2 KB of the fed heap");
        assert_eq!(Now::default().text(), "");
    }
}
