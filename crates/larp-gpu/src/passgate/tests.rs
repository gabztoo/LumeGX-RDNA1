use super::*;

/// The next of a row of numbers with no pattern to speak of.
fn some(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

/// A list as the title queues it, and what the model knows of it.
#[derive(Default)]
struct Listed {
    mark: Mark,
    asks: bool,
}

/// What a run of [`play`] came to.
#[derive(Default, Debug)]
struct Seen {
    /// Lists that read the buffers of a frame before theirs, or a copy never filled.
    stale: usize,
    /// Passes made by lists as they were recorded, and at submissions.
    recorded: usize,
    again: usize,
}

/// How the recording threads take a frame's lists.
#[derive(Clone, Copy, PartialEq)]
enum Taken {
    /// In the title's order, each ending when it likes.
    InTurn,
    /// Any next (long phases begun early, lists written down and recorded by a pool).
    AnyOrder,
}

/// `frames` frames of lists, recorded by `threads` threads in the order `taken` says and
/// submitted in the title's order, some to a submission. The submitting thread moves the frame's
/// number on in front of a frame's first submission, and is any distance behind the recording
/// threads (`behind`: no more than so many lists are recorded ahead of it). With `mend` the
/// submission has the last word, as in `Host::submit`; without it the list that took the pass alone.
///
/// The title writes the buffers of frame `f` before its lists are recorded, and makes a new copy of
/// one: a list of `f` that asks has to read what was refreshed at a submission in `f`'s number.
fn play(seed: &mut u64, frames: u64, threads: usize, taken: Taken, behind: usize, mend: bool) -> Seen {
    let gate = Gate::new();
    let mut seen = Seen::default();
    // Every list of the run, in the order of submission, with its frame; the submissions' ends.
    let mut lists: Vec<(u64, Listed)> = Vec::new();
    let mut ends: Vec<usize> = Vec::new();
    for f in 1..=frames {
        let n = 3 + some(seed) as usize % 30;
        for i in 0..n {
            lists.push((f, Listed { asks: some(seed) % 3 == 0, ..Default::default() }));
            if i + 1 == n || some(seed) % 5 == 0 {
                ends.push(lists.len());
            }
        }
    }
    let mut number = 0;
    // The number the buffers were last brought up to date in.
    let mut fresh = 0;
    let mut recorded = vec![false; lists.len()];
    let mut running: Vec<usize> = Vec::new();
    let mut submission = 0;
    while submission < ends.len() {
        let from = if submission == 0 { 0 } else { ends[submission - 1] };
        let to = ends[submission];
        let ready = recorded[from..to].iter().all(|r| *r);
        // The render frame of a list begins once the lists of the frame before are recorded.
        let open = (0..lists.len()).find(|&i| !recorded[i]).map(|i| lists[i].0);
        let next: Vec<usize> = (0..lists.len())
            .filter(|&i| !recorded[i] && !running.contains(&i) && Some(lists[i].0) == open && i < from + behind.max(to - from))
            .collect();
        match some(seed) % 3 {
            0 if running.len() < threads && !next.is_empty() => {
                let i = if taken == Taken::InTurn { 0 } else { some(seed) as usize % next.len() };
                running.push(next[i]);
            }
            1 if !running.is_empty() => {
                // Somewhere in its recording the list asks; it is over right after.
                let i = running.swap_remove(some(seed) as usize % running.len());
                if lists[i].1.asks {
                    lists[i].1.mark.asks();
                    if gate.take(number) {
                        lists[i].1.mark.carries();
                        seen.recorded += 1;
                    }
                }
                recorded[i] = true;
            }
            // The frame's begin on the submitting thread, which does not wait for its lists.
            2 if number < lists[from].0 => number = lists[from].0,
            2 if ready => {
                let run = &lists[from..to];
                let marks = || run.iter().map(|(_, l)| &l.mark);
                if mend && let Some(first) = gate.missing(number, marks()) {
                    assert!(run[first].1.asks);
                    gate.take(number);
                    run[first].1.mark.carries();
                    seen.again += 1;
                }
                gate.submitted(number, marks());
                // All refreshes of a submission are done ahead of its lists.
                if marks().any(|m| m.0.load(Relaxed) & CARRIES != 0) {
                    fresh = number;
                }
                seen.stale += run.iter().filter(|(f, l)| l.asks && fresh < *f).count();
                run.iter().for_each(|(_, l)| l.mark.clear());
                submission += 1;
            }
            _ => {}
        }
    }
    seen
}

#[test]
fn every_list_that_asks_reads_its_own_frame_s_buffers_in_any_order() {
    let mut seed = 0x9E37_79B9_7F4A_7C15;
    let (mut again, mut without) = (0, 0);
    for round in 0..600 {
        let threads = 1 + round % 8;
        let taken = if round % 2 == 0 { Taken::InTurn } else { Taken::AnyOrder };
        let behind = [1, 10, 40, 1000][round / 2 % 4];
        let seen = play(&mut seed, 12, threads, taken, behind, true);
        assert_eq!(seen.stale, 0, "round {round}: {seen:?}");
        // Never more than one a frame each way.
        assert!(seen.recorded <= 13 && seen.again <= 12, "round {round}: {seen:?}");
        again += seen.again;
        without += play(&mut seed, 12, threads, taken, behind, false).stale;
    }
    // The orders tried do hold the fault: by the first list recorded alone, many read old buffers.
    assert!(again > 100 && without > 1000, "{again} {without}");
}

#[test]
fn a_submitting_thread_that_is_behind_was_enough() {
    // The title's own order on one recording thread: only the number moves late.
    let mut seed = 0x2545_F491_4F6C_DD1D;
    let old: usize = (0..50).map(|_| play(&mut seed, 12, 1, Taken::InTurn, 1000, false).stale).sum();
    assert!(old > 50, "{old}");
}

#[test]
fn in_the_usual_order_nothing_is_done_at_a_submission() {
    let gate = Gate::new();
    for frame in 1..100 {
        let lists: [Mark; 6] = Default::default();
        for (i, list) in lists.iter().enumerate().filter(|(i, _)| i % 2 == 1) {
            list.asks();
            if gate.take(frame) {
                assert_eq!(i, 1);
                list.carries();
            }
        }
        // The first submission holds the list that carries it, not as its first that asks.
        for part in [&lists[..4], &lists[4..]] {
            assert_eq!(gate.missing(frame, part.iter()), None);
            gate.submitted(frame, part.iter());
        }
    }
}

#[test]
fn a_submission_without_the_pass_is_given_it_once() {
    let gate = Gate::new();
    let lists: [Mark; 4] = Default::default();
    lists[1].asks();
    lists[2].asks();
    lists[3].asks();
    // The list recorded first is submitted last.
    assert!(gate.take(7) && !gate.take(7));
    lists[3].carries();
    assert_eq!(gate.missing(7, lists[..1].iter()), None, "asks for nothing");
    assert_eq!(gate.missing(7, lists[..3].iter()), Some(1));
    lists[1].carries();
    gate.submitted(7, lists[..3].iter());
    assert_eq!(gate.missing(7, lists[2..3].iter()), None);
    // The next frame starts anew, and a list that was reset has nothing to do with it.
    lists[1].clear();
    assert_eq!(gate.missing(8, lists[1..2].iter()), None);
    assert_eq!(gate.missing(8, lists[2..3].iter()), Some(0));
}

#[test]
fn a_pass_made_at_a_submission_is_the_frame_s() {
    let gate = Gate::new();
    let list = Mark::default();
    list.asks();
    assert_eq!(gate.missing(3, [&list].into_iter()), Some(0));
    assert!(gate.take(3));
    // Lists recorded from then on in the frame do without.
    assert!(!gate.take(3));
    assert_eq!(gate.last(), Some(3));
}

#[test]
fn a_thread_that_comes_with_an_older_number_sets_nothing_back() {
    let gate = Gate::new();
    assert_eq!(gate.last(), None);
    assert!(gate.take(0) && !gate.take(0));
    let (old, new) = (Mark::default(), Mark::default());
    old.asks();
    new.asks();
    // Two submitters: the first reads frame 5, the second comes past it with frame 6.
    assert_eq!(gate.missing(5, [&old].into_iter()), Some(0));
    assert_eq!(gate.missing(6, [&new].into_iter()), Some(0));
    assert!(gate.take(6));
    new.carries();
    gate.submitted(6, [&new].into_iter());
    assert!(!gate.take(5), "frame 6 was taken");
    old.carries();
    gate.submitted(5, [&old].into_iter());
    // Frame 6 stands: nobody takes its pass again, nor is one made at a submission.
    assert!(!gate.take(6) && !gate.take(5));
    assert_eq!(gate.last(), Some(6));
    let late = Mark::default();
    late.asks();
    assert_eq!(gate.missing(6, [&late].into_iter()), None);
    // What was refreshed in frame 6 will do for a list of frame 5.
    assert_eq!(gate.missing(5, [&late].into_iter()), None);
    assert!(gate.take(7));
}

#[test]
fn a_frame_s_pass_is_taken_once_by_many_threads_that_read_the_number_at_any_time() {
    let gate = Gate::new();
    let number = AtomicU64::new(1);
    let taken: Vec<AtomicU64> = (0..2000).map(|_| AtomicU64::new(0)).collect();
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let frame = number.load(Relaxed);
                    if frame >= 2000 {
                        break;
                    }
                    std::hint::spin_loop();
                    if gate.take(frame) {
                        taken[frame as usize].fetch_add(1, Relaxed);
                        number.fetch_max(frame + 1, Relaxed);
                    }
                }
            });
        }
    });
    assert!(taken[1..].iter().all(|n| n.load(Relaxed) == 1));
}

#[test]
fn the_first_seconds_are_told_once_and_early_at_a_lost_card() {
    let early = Early::new();
    assert!(!early.now() && early.text(true).is_none(), "no world yet");
    early.begin();
    assert!(early.now() && early.text(false).is_none(), "not over");
    early.met(3, Some(0), 7);
    early.met(2, Some(5), 9);
    early.met(4, None, 0);
    let counts: Vec<u64> = early.counts.iter().map(|c| c.load(Relaxed)).collect();
    assert_eq!(counts, [3, 1, 2, 5, 9, 1]);
    assert!(early.text(true).is_some());
    assert!(early.text(true).is_none() && early.text(false).is_none());
}
