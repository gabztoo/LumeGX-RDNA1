//! The ledger of what the card reads over the bus: for a few frames, every buffer, texture, table, index range and
//! indirect argument a draw or dispatch names is looked up in the card's page table, and those that lie in the title's
//! RAM are listed by region, with the programs that read them. The rule it checks: what the card reads each frame lies in
//! card memory. It follows names, not reads, so an empty list is a proof and a full one says where to look.
//!
//! Asked for by a file `ledger` in the folder of `LGX_LOOK`; written there as `ledger-<n>.txt`. Not seen: what a program
//! picks from a bound view heap by number (every buffer view in the heap is listed instead, under its own heading), and
//! addresses it takes out of a buffer.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use lgx_vk::mem::PAGE;

use crate::pso::key::Hash;
use crate::pso::table::Made;

/// Presents looked at: a list may be recorded a frame before it is sent.
const FRAMES: u32 = 3;
/// Programs named for a region.
const NAMED: usize = 12;

/// How a range was named.
type How = &'static str;
/// Who read a range: the call and its programs.
type Who = (&'static str, [Hash; 2]);
type Seen = HashMap<(u64, u64, How), HashMap<Who, u64>>;

static ON: AtomicBool = AtomicBool::new(false);
static SEEN: Mutex<Option<Seen>> = Mutex::new(None);
/// Presents left of the ledger being kept, and how many were written.
static AT: Mutex<(u32, u32)> = Mutex::new((0, 0));

fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

fn put(all: &mut Seen, at: u64, len: u64, how: How, who: Who) {
    if at != 0 && len != 0 {
        *all.entry((at, len, how)).or_default().entry(who).or_default() += 1;
    }
}

/// A draw or dispatch with `made` is recorded, with the user data `user`.
pub fn note(what: &'static str, made: &Made, user: &[u32]) {
    if !on() && !crate::mem::uses_wanted() {
        return;
    }
    let word = |d: u8| user.get(usize::from(d)).copied().map(u64::from);
    let who = (what, made.names);
    let mut found: Vec<(u64, u64, How)> = Vec::new();
    for &(dword, offset) in &made.buffers {
        let Some(at) = word(dword).map(|t| t + 4 * u64::from(offset)) else { continue };
        found.push((at, 16, "table"));
        if let Some((start, bytes)) = crate::mem::peek::<4>(at).and_then(|w| super::tables::covers(&w)) {
            found.push((start, bytes, "buffer"));
        }
    }
    for &(dword, offset, _) in &made.images {
        let Some(at) = word(dword).map(|t| t + 4 * u64::from(offset)) else { continue };
        found.push((at, 32, "table"));
        if let Some(w) = crate::mem::peek::<8>(at).filter(|w| w[3] >> 31 == 1) {
            // (Its size is not worked out: where it starts says which memory it is in.)
            let bytes: Vec<u8> = w.iter().flat_map(|w| w.to_le_bytes()).collect();
            found.push((lgx_vk::desc::image_base(&bytes), 256, "texture"));
        }
    }
    for &(dword, n) in &made.pointers {
        let Some(low) = word(dword) else { continue };
        match n {
            2 => found.push((low | word(dword + 1).unwrap_or(0) << 32, 256, "root buffer")),
            _ => found.push((low, 16, "table")),
        }
    }
    found.iter().for_each(|&(at, len, _)| crate::mem::used(at, len));
    if !on() {
        return;
    }
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(all) = seen.as_mut() {
        found.into_iter().for_each(|(at, len, how)| put(all, at, len, how, who));
    }
}

/// The card is to read `[at, at + len)` for something that is not a program's: indices, indirect arguments.
pub fn range(how: How, at: u64, len: u64) {
    if crate::mem::uses_wanted() {
        crate::mem::used(at, len);
    }
    crate::mem::apart::viewed(at, len);
    if !on() {
        return;
    }
    if let Some(all) = SEEN.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        put(all, at, len, how, ("-", [[0; 32]; 2]));
    }
}

/// The pages of `[at, at + len)` that `in_ram` says lie in RAM, as runs.
fn ram_runs(at: u64, len: u64, in_ram: &mut dyn FnMut(u64) -> bool) -> Vec<(u64, u64)> {
    let mut runs: Vec<(u64, u64)> = Vec::new();
    let mut page = at & !(PAGE - 1);
    while page < at.saturating_add(len) {
        if in_ram(page) {
            match runs.last_mut() {
                Some(r) if r.0 + r.1 == page => r.1 += PAGE,
                _ => runs.push((page, PAGE)),
            }
        }
        page += PAGE;
    }
    runs
}

/// What is known of a region of RAM: its pages, and who named them.
#[derive(Default)]
struct Region {
    pages: std::collections::BTreeSet<u64>,
    calls: BTreeMap<How, u64>,
    who: HashMap<Who, (u64, u64)>,
}

/// The list. `in_ram`: whether what the card reads at a page lies in RAM; `region`: the name of the region a page is in.
fn table(seen: &Seen, slots: &[(u64, u64)], in_ram: &mut dyn FnMut(u64) -> Option<bool>, region: &dyn Fn(u64) -> String) -> String {
    let mut known: HashMap<u64, Option<bool>> = HashMap::new();
    let mut look = |p: u64| *known.entry(p).or_insert_with(|| in_ram(p));
    let mut regions: BTreeMap<String, Region> = BTreeMap::new();
    let (mut ranges, mut card, mut unknown) = (0u64, 0u64, 0u64);
    for (&(at, len, how), who) in seen {
        ranges += 1;
        if look(at & !(PAGE - 1)).is_none() {
            unknown += 1;
        }
        let runs = ram_runs(at, len, &mut |p| look(p) == Some(true));
        if runs.is_empty() {
            card += 1;
            continue;
        }
        for (s, n) in runs {
            for p in (s..s + n).step_by(PAGE as usize) {
                let r = regions.entry(region(p)).or_default();
                r.pages.insert(p);
            }
            let r = regions.entry(region(s)).or_default();
            for (w, calls) in who {
                *r.calls.entry(how).or_default() += calls;
                let e = r.who.entry(*w).or_default();
                e.0 += calls;
                e.1 = e.1.max(n.min(len));
            }
        }
    }
    let mut out = String::new();
    let pages: usize = regions.values().map(|r| r.pages.len()).sum();
    let _ = writeln!(out, "ranges named {ranges}, wholly on the card {card} (of these {unknown} not in title memory: the layer's own)");
    let _ = writeln!(out, "RAM the card can reach by them: {pages} pages, {:.1} MiB", pages as f64 / 16.0);
    let name = |h: &Hash| crate::pso::admit::name_of(h).unwrap_or_else(|| "-".into());
    let mut by_size: Vec<_> = regions.iter().collect();
    by_size.sort_by_key(|(_, r)| std::cmp::Reverse(r.pages.len()));
    for (what, r) in by_size {
        let calls: Vec<String> = r.calls.iter().map(|(h, n)| format!("{h} {n}")).collect();
        let _ = writeln!(out, "\n{what}: {:.1} MiB; {}", r.pages.len() as f64 / 16.0, calls.join(", "));
        let mut who: Vec<_> = r.who.iter().collect();
        who.sort_by_key(|(_, e)| std::cmp::Reverse(e.0));
        for ((call, names), (n, most)) in who.iter().take(NAMED) {
            let _ = writeln!(out, "  {n:>7} {call} {} {} (up to {most:#x} bytes)", name(&names[0]), name(&names[1]));
        }
    }
    let mut views: BTreeMap<String, (u64, std::collections::BTreeSet<u64>)> = BTreeMap::new();
    for &(at, len) in slots {
        for (s, n) in ram_runs(at, len, &mut |p| look(p) == Some(true)) {
            let e = views.entry(region(s)).or_default();
            e.0 += 1;
            e.1.extend((s..s + n).step_by(PAGE as usize));
        }
    }
    let _ = writeln!(out, "\nbuffer views in the bound heap: {}; those that reach RAM:", slots.len());
    for (what, (n, pages)) in views {
        let _ = writeln!(out, "  {what}: {n} views, {:.1} MiB", pages.len() as f64 / 16.0);
    }
    out
}

/// The region of title memory `page` is in, by name.
fn region(page: u64) -> String {
    if let Some(why) = crate::mem::moved::left_at(page) {
        return why;
    }
    let base = crate::host::vk().and_then(|h| h.memory.resolve(page)).map_or(page, |r| r.0);
    // (The parts of the 32-bit block are told apart by the MiB.)
    let part = if crate::mem::ring::owns(page) { format!(" + {} MiB", (page - base) >> 20) } else { String::new() };
    format!("{base:#x}{part} {:?}", crate::mem::title().class_at(page))
}

/// The buffers the title's view heap names in slots that are in use: (start, bytes).
fn heap_views() -> Vec<(u64, u64)> {
    let Some((first, n)) = crate::desc::slots::extent() else { return Vec::new() };
    (0..n)
        .map(|i| first + 32 * i)
        .filter(|&at| !crate::desc::slots::is_free(at))
        .filter_map(|at| crate::mem::peek::<4>(at).and_then(|w| super::tables::covers(&w)))
        .collect()
}

/// At a present: begins if asked for, or ends and writes.
pub fn present(dir: &Path) {
    let mut at = AT.lock().unwrap_or_else(|e| e.into_inner());
    if at.0 == 0 {
        let ask = dir.join("ledger");
        if !ask.exists() {
            return;
        }
        let _ = std::fs::remove_file(ask);
        *SEEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(Seen::new());
        at.0 = FRAMES;
        ON.store(true, Ordering::Release);
        return;
    }
    at.0 -= 1;
    if at.0 > 0 {
        return;
    }
    ON.store(false, Ordering::Release);
    let seen = SEEN.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
    let n = at.1;
    at.1 += 1;
    let Some(host) = crate::host::vk() else { return };
    // (On a thread of its own: the view heap has some hundred thousand slots.)
    let to = dir.join(format!("ledger-{n}.txt"));
    let _ = std::thread::Builder::new().name("lgx ledger".into()).spawn(move || {
        let text = table(&seen, &heap_views(), &mut |p| host.memory.reads_ram(p), &region);
        let second = text.lines().nth(1).unwrap_or_default().to_owned();
        match std::fs::write(&to, text) {
            Ok(()) => tracing::info!(n, "lgx ledger: {second}"),
            Err(e) => tracing::warn!(n, error = %e, "lgx ledger: not kept"),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Who = ("draw", [[1; 32], [2; 32]]);

    #[test]
    fn ram_is_listed_by_region_and_card_memory_is_not() {
        let mut seen = Seen::new();
        // Two pages, the second in RAM; then one wholly on the card, and one the title does not own.
        put(&mut seen, PAGE - 8, 16, "buffer", A);
        put(&mut seen, PAGE - 8, 16, "buffer", A);
        put(&mut seen, 0x100, 16, "table", A);
        put(&mut seen, 100 * PAGE, 16, "table", A);
        put(&mut seen, 0, 16, "table", A);
        let mut place = |p: u64| (p < 100 * PAGE).then_some(p == PAGE);
        let text = table(&seen, &[(PAGE, 3 * PAGE), (0, PAGE)], &mut place, &|p| format!("region {p:#x}"));
        assert!(text.starts_with("ranges named 3, wholly on the card 2 (of these 1 not in title memory"), "{text}");
        assert!(text.contains("reach by them: 1 pages"), "{text}");
        assert!(text.contains("region 0x10000: 0.1 MiB; buffer 2"), "{text}");
        assert!(text.contains("buffer views in the bound heap: 2;"), "{text}");
        assert!(text.contains("  region 0x10000: 1 views, 0.1 MiB"), "{text}");
    }

    #[test]
    fn runs_join_pages_side_by_side() {
        let mut odd = |p: u64| p / PAGE != 2;
        assert_eq!(ram_runs(5, 4 * PAGE, &mut odd), vec![(0, 2 * PAGE), (3 * PAGE, 2 * PAGE)]);
        assert_eq!(ram_runs(5, 0, &mut odd), vec![(0, PAGE)]);
    }
}
