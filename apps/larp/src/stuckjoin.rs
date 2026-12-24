//! What a thread of the title waits for in the join of a job graph, read as it stands.
//!
//! Much of a frame of the title's is a graph of jobs: started, then joined by the thread that
//! started it. A job that is never finished leaves that thread waiting for good, and the title's
//! watchdog ends the game after some thirty seconds; the log then had the thread that waits and
//! nothing of what for. [`lines`] finds the threads in such a join by their stacks, and the jobs
//! still open in the graph's own words.
//!
//! Only read, through the system (no fault where memory has gone meanwhile), and only in a stall
//! of ten seconds and more: otherwise it costs nothing.
//!
//! The graph (the 1.0.2.1 build; `0x14509B3E0` starts one, `0x144E53A50` counts a job off,
//! `0x140063CD0` runs one):
//! - `+0x3C` its jobs' count, `+0x40` the table of them, `+0xB0` how many are not finished;
//! - `+0x48` how many things the join waits for, the top bit set by the thread that waits.
//!
//! A job: `+0x50` its function, `+0x80` its graph, `+0xCB` how many jobs it still waits for, `+0xF0`
//! how far it is (0: finished or not begun, 2: ready, 3: left out, being counted off, 4 and more:
//! begun).

use larp_game::hooks::JobJoin;

const JOBS: usize = 0x3C;
const TABLE: usize = 0x40;
const WAITS: usize = 0x48;
const LEFT: usize = 0xB0;
const GRAPH: usize = 0xC0;

const FUNCTION: usize = 0x50;
const OF: usize = 0x80;
const BEFORE: usize = 0xCB;
const STATE: usize = 0xF0;
const JOB: usize = 0xF4;

/// More jobs than any graph of the title's has.
const MOST_JOBS: u32 = 8192;
/// The open jobs named in a line; the others are counted.
const NAMED: usize = 12;

type Read<'a> = &'a dyn Fn(usize, &mut [u8]) -> bool;

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().expect("four bytes"))
}

fn u64_at(b: &[u8], at: usize) -> usize {
    u64::from_le_bytes(b[at..at + 8].try_into().expect("eight bytes")) as usize
}

/// A graph a thread waits for.
#[derive(Debug, PartialEq, Eq)]
struct Graph {
    /// Its table of virtual functions: which graph it is.
    kind: usize,
    jobs: u32,
    left: u32,
    waits: u32,
    /// Each job begun or ready, by its function: `true` for begun.
    open: Vec<(bool, usize)>,
    /// Jobs that wait for others.
    behind: u32,
}

/// The graph at `at`, if that is one with a thread waiting for it.
fn graph(at: usize, read: Read) -> Option<Graph> {
    if at < 0x1_0000 || at % 8 != 0 {
        return None;
    }
    let mut g = [0u8; GRAPH];
    if !read(at, &mut g) {
        return None;
    }
    let (jobs, waits, left) = (u32_at(&g, JOBS), u32_at(&g, WAITS), u32_at(&g, LEFT));
    if waits & 0x8000_0000 == 0 || waits & 0xFFFF == 0 || !(1..=MOST_JOBS).contains(&jobs) || left > jobs {
        return None;
    }
    let mut table = vec![0u8; jobs as usize * 8];
    if !read(u64_at(&g, TABLE), &mut table) {
        return None;
    }
    let (mut open, mut behind) = (Vec::new(), 0);
    for job in table.chunks_exact(8) {
        let mut j = [0u8; JOB];
        // (Each job names its graph: what else has such words is none.)
        if !read(u64_at(job, 0), &mut j) || u64_at(&j, OF) != at {
            return None;
        }
        match u32_at(&j, STATE) {
            0 | 3 if j[BEFORE] != 0 => behind += 1,
            0 | 3 => {}
            state => open.push((state != 2, u64_at(&j, FUNCTION))),
        }
    }
    open.sort_by_key(|&(begun, _)| !begun);
    Some(Graph { kind: u64_at(&g, 0), jobs, left, waits: waits & 0x7FFF_FFFF, open, behind })
}

impl Graph {
    fn say(&self, title: &std::ops::Range<usize>) -> String {
        let place = |at: usize| if title.contains(&at) { format!("title+{:#x}", at - title.start) } else { format!("{at:#x}") };
        let mut said = format!("graph {}: {} of {} jobs not finished", place(self.kind), self.left, self.jobs);
        if self.left == 0 {
            said += &format!(" (it waits for {} of its followers)", self.waits);
        }
        for (i, &(begun, function)) in self.open.iter().take(NAMED).enumerate() {
            said += if i == 0 { ": " } else { ", " };
            said += &format!("{} {}", place(function), if begun { "begun" } else { "ready" });
        }
        if self.open.len() > NAMED {
            said += &format!(" and {} more begun or ready", self.open.len() - NAMED);
        }
        if self.behind != 0 {
            said += &format!("; {} wait for others", self.behind);
        }
        said
    }
}

/// A line for each thread that waits in a join of the title's in `title`.
pub fn lines(title: &std::ops::Range<usize>, join: &JobJoin) -> Vec<String> {
    let waits = join.waits.map(|rva| title.start + rva);
    larp_loader::waiting_in(&waits)
        .into_iter()
        .map(|w| {
            let found = w.held.iter().find_map(|&at| graph(at as usize, &larp_loader::read_memory));
            let what = found.map_or_else(|| "a graph that could not be read".to_owned(), |g| g.say(title));
            format!("thread {} \"{}\" waits in a join of the title's jobs (title+{:#x}): {what}", w.thread, w.name, w.at - title.start)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Made {
        graph: Vec<u64>,
        _jobs: Vec<Vec<u64>>,
        _table: Vec<u64>,
    }

    fn put(b: &mut [u64], at: usize, bytes: &[u8]) {
        // SAFETY: words as bytes, within them.
        let b = unsafe { std::slice::from_raw_parts_mut(b.as_mut_ptr().cast::<u8>(), b.len() * 8) };
        b[at..at + bytes.len()].copy_from_slice(bytes);
    }

    /// A graph with jobs of (function, state, jobs before it).
    fn made(jobs: &[(usize, u32, u8)], waits: u32) -> Made {
        let mut graph = vec![0u64; GRAPH / 8];
        let at = graph.as_ptr() as usize;
        let made: Vec<Vec<u64>> = jobs
            .iter()
            .map(|&(function, state, before)| {
                let mut j = vec![0u64; JOB / 8 + 1];
                put(&mut j, FUNCTION, &function.to_le_bytes());
                put(&mut j, OF, &at.to_le_bytes());
                put(&mut j, BEFORE, &[before]);
                put(&mut j, STATE, &state.to_le_bytes());
                j
            })
            .collect();
        let table: Vec<u64> = made.iter().map(|j| j.as_ptr() as u64).collect();
        let left = jobs.iter().filter(|j| j.1 != 0 || j.2 != 0).count() as u32;
        put(&mut graph, 0, &0x14_0001_0000usize.to_le_bytes());
        put(&mut graph, JOBS, &(jobs.len() as u32).to_le_bytes());
        put(&mut graph, TABLE, &(table.as_ptr() as usize).to_le_bytes());
        put(&mut graph, WAITS, &waits.to_le_bytes());
        put(&mut graph, LEFT, &left.to_le_bytes());
        Made { graph, _jobs: made, _table: table }
    }

    const TITLE: std::ops::Range<usize> = 0x14_0000_0000..0x14_1000_0000;

    #[test]
    fn the_jobs_a_join_waits_for_are_named() {
        let m = made(&[(0x14_0000_1000, 0, 0), (0x14_0000_2000, 2, 0), (0x14_0000_3000, 4, 0), (0x14_0000_4000, 0, 2)], 0x8000_0001);
        let at = m.graph.as_ptr() as usize;
        let g = graph(at, &larp_loader::read_memory).expect("the graph made");
        assert_eq!((g.jobs, g.left, g.behind), (4, 3, 1));
        assert_eq!(
            g.say(&TITLE),
            "graph title+0x10000: 3 of 4 jobs not finished: title+0x3000 begun, title+0x2000 ready; 1 wait for others"
        );
        assert_eq!(graph(at + 8, &larp_loader::read_memory), None, "not where one begins");
        assert_eq!(graph(0x7FFF_0000_0000, &larp_loader::read_memory), None, "no memory there");
        // One nobody waits for is not the one.
        let m = made(&[(0x14_0000_2000, 2, 0)], 1);
        assert_eq!(graph(m.graph.as_ptr() as usize, &larp_loader::read_memory), None);
    }

    #[test]
    fn a_long_list_is_cut() {
        let m = made(&[(0x14_0000_2000, 4, 0); 20], 0x8000_0001);
        let said = graph(m.graph.as_ptr() as usize, &larp_loader::read_memory).expect("the graph made").say(&TITLE);
        assert_eq!(said.matches(" begun").count(), NAMED + 1);
        assert!(said.ends_with("and 8 more begun or ready"), "{said}");
    }

    /// A thread that waits is found by a return address on its stack, with what its caller held,
    /// and goes on.
    #[test]
    fn a_waiting_thread_is_found_by_its_stack() {
        let m = made(&[(0x14_0000_2000, 4, 0)], 0x8000_0001);
        let at = m.graph.as_ptr() as usize;
        // (No address of anything: a number only this test has on a stack.)
        const MARK: usize = 0x5EED_0FA5_7AC0;
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let (ready, is_ready) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("a join".into())
            .spawn(move || {
                let kept = std::hint::black_box([at, MARK]);
                ready.send(()).unwrap();
                wait.recv().unwrap();
                std::hint::black_box(&kept);
            })
            .unwrap();
        is_ready.recv().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        let found = larp_loader::waiting_in(&[MARK]);
        let found = found.iter().find(|w| w.name == "a join").expect("the thread");
        assert!(found.held.iter().any(|&h| graph(h as usize, &larp_loader::read_memory).is_some()));
        go.send(()).unwrap();
        thread.join().unwrap();
    }
}
