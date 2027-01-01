//! Alias placement. The caller fixes sizes, alignment, heap tier and which
//! member pairs may overlap. This changes only the order members are placed
//! in ([`pack`]) and how the first legal offset is found ([`place`]); no
//! ranges are shrunk or reused early.

/// Insert into the spans sorted by start. For a conflicting span [from,to),
/// any later aligned start below `to` still collides, so jump to the first
/// aligned start at or after `to`. Once the next span starts beyond our end,
/// none of the remaining spans can conflict. This visits each prior span
/// at most once, rather than rescanning the spans for every candidate end.
pub(super) fn place(
    spans: &mut Vec<(u64, u64, usize)>,
    shares: &[bool],
    member: usize,
    size: u64,
    alignment: u64,
) -> Option<u64> {
    if alignment == 0 || size == 0 {
        return None;
    }
    let mut at = 0;
    let mut end = size;
    for &(from, to, other) in spans.iter() {
        if from >= end {
            break;
        }
        if to > at && !shares[other] {
            at = to.checked_next_multiple_of(alignment)?;
            end = at.checked_add(size)?;
        }
    }
    let idx = spans.partition_point(|span| span.0 <= at);
    spans.insert(idx, (at, end, member));
    Some(at)
}

/// Takes the members in `alone` out of `shares`: they overlap nothing.
pub(super) fn keep_apart(shares: &mut [Vec<bool>], alone: &[bool]) {
    for (i, with) in shares.iter_mut().enumerate() {
        for (j, shared) in with.iter_mut().enumerate() {
            *shared &= !alone[i] && !alone[j];
        }
    }
}

/// What a member takes in its heap.
#[derive(Clone, Copy, Debug)]
pub(super) struct Item {
    pub(super) size: u64,
    pub(super) alignment: u64,
}

/// A heap's members packed ([`pack`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Packed {
    /// The members' offsets, as `items` was given.
    pub(super) offsets: Vec<u64>,
    /// The end of the last of them.
    pub(super) top: u64,
    /// The end with the members placed largest first, the order that was the only one before.
    pub(super) largest_first: u64,
}

/// The orders tried for a heap at the most. By count and not by time, so
/// that the same members always lie the same.
const TRIES: u32 = 400;

/// Members placed in one order.
struct Pass {
    order: Vec<usize>,
    /// Where each member stands in `order`.
    turn: Vec<usize>,
    spans: Vec<(u64, u64, usize)>,
    top: u64,
    /// The first in the order of those that end at `top`.
    last: usize,
}

/// The members in `order`, each at its first legal offset. The first `kept` of them lie as in
/// `from`, whose order starts with the same. `None` once one ends past `most`, or has no offset.
fn pass(
    items: &[Item],
    shares: &[Vec<bool>],
    order: Vec<usize>,
    from: Option<(&Pass, usize)>,
    most: u64,
) -> Option<Pass> {
    let mut spans = Vec::with_capacity(order.len());
    let kept = from.map_or(0, |(before, kept)| {
        spans.extend(
            before
                .spans
                .iter()
                .copied()
                .filter(|span| before.turn[span.2] < kept),
        );
        kept
    });
    for &i in &order[kept..] {
        let at = place(&mut spans, &shares[i], i, items[i].size, items[i].alignment)?;
        if at + items[i].size > most {
            return None;
        }
    }
    let mut turn = vec![0; items.len()];
    for (n, &i) in order.iter().enumerate() {
        turn[i] = n;
    }
    let top = spans.iter().map(|span| span.1).max().unwrap_or(0);
    let last = spans
        .iter()
        .filter(|span| span.1 == top)
        .map(|span| span.2)
        .min_by_key(|&i| turn[i])
        .unwrap_or(0);
    Some(Pass {
        order,
        turn,
        spans,
        top,
        last,
    })
}

/// Offsets for one heap's `items`, of which two overlap only where `shares`
/// says they may. `None`: sizes no heap has.
///
/// The first legal offset depends on what was placed before, so several
/// orders are tried and the one that ends lowest is kept: largest first, by
/// the bytes a member may not overlap, and by both; then, from the best of
/// them, the member that ends highest is placed earlier, over and over
/// ([`TRIES`]), an order a little worse than the last being gone on from
/// too. Never worse than largest first.
pub(super) fn pack(items: &[Item], shares: &[Vec<bool>]) -> Option<Packed> {
    if items.is_empty() {
        return Some(Packed {
            offsets: Vec::new(),
            top: 0,
            largest_first: 0,
        });
    }
    let apart: Vec<u128> = (0..items.len())
        .map(|i| {
            (0..items.len())
                .filter(|&j| j != i && !shares[i][j])
                .map(|j| u128::from(items[j].size))
                .sum()
        })
        .collect();
    let by = |key: &dyn Fn(usize) -> u128| {
        let mut order: Vec<usize> = (0..items.len()).collect();
        order.sort_by_key(|&i| (std::cmp::Reverse(key(i)), i));
        order
    };
    let size = |i: usize| u128::from(items[i].size);
    let mut now = pass(items, shares, by(&size), None, u64::MAX)?;
    let largest_first = now.top;
    for order in [by(&|i| apart[i]), by(&|i| size(i).saturating_mul(apart[i]))] {
        if let Some(other) =
            pass(items, shares, order, None, now.top).filter(|other| other.top < now.top)
        {
            now = other;
        }
    }
    let offsets = |pass: &Pass| {
        let mut offsets = vec![0; items.len()];
        for &(at, _, i) in &pass.spans {
            offsets[i] = at;
        }
        offsets
    };
    let mut best = (now.top, offsets(&now));
    // (Any numbers do, the same every time.)
    let mut random = 0x9e37_79b9_7f4a_7c15_u64;
    for _ in 3..TRIES {
        let turn = now.turn[now.last];
        if turn == 0 {
            break;
        }
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        let to = ((random >> 16) % turn as u64) as usize;
        let mut order = now.order.clone();
        order[to..=turn].rotate_right(1);
        if let Some(next) = pass(
            items,
            shares,
            order,
            Some((&now, to)),
            now.top + (now.top >> 9),
        ) {
            now = next;
            if now.top < best.0 {
                best = (now.top, offsets(&now));
            }
        }
    }
    Some(Packed {
        top: best.0,
        offsets: best.1,
        largest_first,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION, D3D12_RESOURCE_FLAGS};
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

    // Independent reference: original policy tries 0 and the sorted ends
    // of *all* placed members, aligning each candidate and checking all
    // incompatible overlaps. Offsets must match, not just total bytes.
    fn reference(spans: &[(u64, u64, usize)], shares: &[bool], size: u64, alignment: u64) -> u64 {
        let mut ends = vec![0];
        ends.extend(spans.iter().map(|s| s.1));
        ends.sort_unstable();
        ends.dedup();
        ends.into_iter()
            .map(|e| e.next_multiple_of(alignment))
            .find(|&at| {
                spans
                    .iter()
                    .all(|&(a, b, j)| b <= at || a >= at + size || shares[j])
            })
            .unwrap()
    }

    #[test]
    fn offsets_match_even_with_holes_aliases_ties_and_different_alignments() {
        let mut rng = 0x11c0ffeeu32;
        let mut next = || {
            rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
            rng
        };
        for share_pc in [0, 10, 50, 90, 100] {
            for tiers in [1, 3] {
                for _ in 0..20 {
                    let mut heaps = vec![Vec::new(); tiers];
                    let mut reference_heaps = heaps.clone();
                    for i in 0..64 {
                        let heap = next() as usize % tiers;
                        let alignment = 1 << ((next() >> 24) % 6);
                        let size = u64::from(1 + ((next() >> 8) % 200));
                        let shares: Vec<_> =
                            (0..i).map(|_| (next() >> 8) % 100 < share_pc).collect();
                        let expected = reference(&reference_heaps[heap], &shares, size, alignment);
                        let actual = place(&mut heaps[heap], &shares, i, size, alignment);
                        assert_eq!(actual, Some(expected));
                        reference_heaps[heap].push((expected, expected + size, i));
                    }
                }
            }
        }
    }

    #[test]
    fn unrepresentable_offsets_fail_without_reserving_a_range() {
        let mut spans = vec![(0, u64::MAX - 1, 0)];
        let initial = spans.clone();
        assert_eq!(place(&mut spans, &[false], 1, 1, 64), None); // align overflows
        assert_eq!(place(&mut spans, &[false], 1, 4, 1), None); // end overflows
        assert_eq!(place(&mut spans, &[true], 1, 1, 0), None);
        assert_eq!(place(&mut spans, &[true], 1, 0, 1), None);
        assert_eq!(spans, initial);
        assert_eq!(place(&mut spans, &[true], 1, 4, 64), Some(0)); // alias fits
    }

    const PAGE: u64 = 64 << 10;

    /// Members as the title lays its pool: pass by pass, each takes the next free pages after the
    /// last taken, all round a pool as large as the most in use at once, and gives them back after
    /// its last pass. Two share where one page was both's. Also the pool's bytes.
    fn a_titles_pool(seed: u32, members: usize) -> (Vec<Item>, Vec<Vec<bool>>, u64) {
        const PASSES: usize = 250;
        let mut rng = seed;
        let mut next = |most: usize| {
            rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
            (rng >> 8) as usize % most
        };
        // (Pages, first and last pass: one in four lives for a good part of the frame.)
        let all: Vec<(usize, usize, usize)> = (0..members)
            .map(|_| {
                let pages = [1 + next(16), 16 + next(48), 64 + next(128)][next(3)];
                let first = next(PASSES);
                let life = if next(4) == 0 {
                    60 + next(190)
                } else {
                    next(25)
                };
                (pages, first, (first + life).min(PASSES - 1))
            })
            .collect();
        let used = |pass| {
            all.iter()
                .filter(|m| m.1 <= pass && pass <= m.2)
                .map(|m| m.0)
                .sum::<usize>()
        };
        let pool = (0..PASSES).map(used).max().unwrap_or(0);
        let (mut taken, mut cursor) = (vec![false; pool], 0);
        let mut under = vec![Vec::new(); pool];
        let mut has = vec![Vec::new(); members];
        for pass in 0..PASSES {
            for i in (0..members).filter(|&i| all[i].1 == pass) {
                for _ in 0..all[i].0 {
                    let page = (0..pool)
                        .map(|n| (cursor + n) % pool)
                        .find(|&page| !taken[page])
                        .unwrap();
                    taken[page] = true;
                    cursor = (page + 1) % pool;
                    under[page].push(i);
                    has[i].push(page);
                }
            }
            for i in (0..members).filter(|&i| all[i].2 == pass) {
                has[i].iter().for_each(|&page| taken[page] = false);
            }
        }
        let mut shares = vec![vec![false; members]; members];
        for there in &under {
            for &i in there {
                for &j in there {
                    shares[i][j] = i != j;
                }
            }
        }
        // (The host's sizes: a tenth more than the title's here and there.)
        let items = all
            .iter()
            .map(|m| Item {
                size: (m.0 + m.0 / 10) as u64 * PAGE,
                alignment: PAGE,
            })
            .collect();
        (items, shares, pool as u64 * PAGE)
    }

    fn legal(items: &[Item], shares: &[Vec<bool>], packed: &Packed) {
        let span = |i: usize| (packed.offsets[i], packed.offsets[i] + items[i].size);
        for i in 0..items.len() {
            assert_eq!(packed.offsets[i] % items[i].alignment, 0);
            assert!(span(i).1 <= packed.top);
            for j in 0..i {
                let apart = span(i).1 <= span(j).0 || span(j).1 <= span(i).0;
                assert!(
                    apart || shares[i][j],
                    "{i} and {j} overlap and share no page"
                );
            }
        }
    }

    #[test]
    fn several_orders_are_never_worse_than_one_and_keep_the_rule() {
        let (mut before, mut now) = (0, 0);
        for seed in 1..=4 {
            let (items, shares, pool) = a_titles_pool(seed * 7919, 400);
            let packed = pack(&items, &shares).unwrap();
            legal(&items, &shares, &packed);
            assert!(packed.top <= packed.largest_first && packed.top >= pool);
            // The same members lie the same, at every start and every reset.
            assert_eq!(pack(&items, &shares).unwrap(), packed);
            before += packed.largest_first;
            now += packed.top;
        }
        assert!(now < before, "{now} against {before}");
    }

    #[test]
    fn largest_first_is_the_order_there_was() {
        let (items, shares, _) = a_titles_pool(77, 200);
        let mut order: Vec<usize> = (0..items.len()).collect();
        order.sort_by_key(|&i| (std::cmp::Reverse(items[i].size), i));
        let mut spans = Vec::new();
        for i in order {
            place(&mut spans, &shares[i], i, items[i].size, items[i].alignment).unwrap();
        }
        let top = spans.iter().map(|span| span.1).max().unwrap();
        assert_eq!(pack(&items, &shares).unwrap().largest_first, top);
    }

    #[test]
    fn a_member_on_4_mib_and_heaps_of_none_and_one() {
        let of = |size: u64, alignment: u64| Item {
            size: size * PAGE,
            alignment: alignment * PAGE,
        };
        let none = pack(&[], &[]).unwrap();
        assert_eq!((none.top, none.offsets.len()), (0, 0));
        assert_eq!(pack(&[of(3, 1)], &[vec![false]]).unwrap().offsets, [0]);
        // The member on 4 MiB fits after the small one only on its own step, before it with no hole.
        let items = [of(3, 1), of(2, 64), of(70, 1)];
        let packed = pack(&items, &vec![vec![false; 3]; 3]).unwrap();
        legal(&items, &vec![vec![false; 3]; 3], &packed);
        assert!(packed.top <= 75 * PAGE);
        // Sizes no heap has.
        let huge = Item {
            size: u64::MAX - PAGE,
            alignment: PAGE,
        };
        assert!(pack(&[huge, huge], &[vec![false; 2], vec![false; 2]]).is_none());
    }

    #[test]
    fn a_member_kept_apart_overlaps_nothing_and_the_others_as_before() {
        let (items, mut shares, _) = a_titles_pool(5, 200);
        let with = pack(&items, &shares).unwrap();
        let one = (0..items.len()).max_by_key(|&i| shares[i].iter().filter(|s| **s).count()).unwrap();
        let alone: Vec<bool> = (0..items.len()).map(|i| i == one).collect();
        let others = |shares: &[Vec<bool>]| {
            shares.iter().enumerate().filter(|(i, _)| *i != one).map(|(_, s)| [&s[..one], &s[one + 1..]].concat()).collect::<Vec<_>>()
        };
        let before = others(&shares);
        keep_apart(&mut shares, &alone);
        assert_eq!(others(&shares), before);
        assert!(!shares[one].contains(&true));
        let packed = pack(&items, &shares).unwrap();
        // (`legal`: what overlaps shares, and it shares nothing.)
        legal(&items, &shares, &packed);
        assert!(packed.top <= with.top + 2 * items[one].size);
    }

    /// A log of a run with `LARP_ALIAS_POOL_DUMP=1` (its file in `LARP_TEST_POOL_LOG`) packed again:
    /// what the heap comes to, what of it is not the packer's, and the pairs that overlap.
    #[test]
    #[ignore = "requires a log of a run"]
    fn a_dumped_pool_packed_again() {
        let log = std::fs::read(std::env::var("LARP_TEST_POOL_LOG").expect("LARP_TEST_POOL_LOG"))
            .unwrap();
        let log = String::from_utf8_lossy(&log);
        let mut items = Vec::new();
        let mut title = Vec::new();
        let mut descs = Vec::new();
        let mut on: std::collections::BTreeMap<usize, Vec<usize>> = Default::default();
        for line in log
            .lines()
            .filter_map(|l| l.split_once(super::super::MEMBER_LINE))
            .map(|l| l.1)
        {
            let words: Vec<&str> = line.split_whitespace().collect();
            let after = |name: &str| {
                words
                    .iter()
                    .position(|w| *w == name)
                    .map(|at| words[at + 1])
                    .unwrap()
            };
            let number = |name: &str| after(name).parse::<u64>().unwrap();
            for run in after("pages").split(',') {
                let (a, b) = run.split_once('-').unwrap_or((run, run));
                for page in a.parse::<usize>().unwrap()..=b.parse().unwrap() {
                    on.entry(page).or_default().push(items.len());
                }
            }
            items.push(Item {
                size: number("host"),
                alignment: number("on"),
            });
            title.push(number("title"));
            let size: Vec<u32> = words[0].split('x').map(|n| n.parse().unwrap()).collect();
            descs.push(D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION(number("dim") as i32),
                Width: size[0].into(),
                Height: size[1],
                DepthOrArraySize: size[2] as u16,
                MipLevels: number("mips") as u16,
                Format: DXGI_FORMAT(words.iter().find_map(|w| w.strip_prefix('f')?.parse().ok()).unwrap()),
                Flags: D3D12_RESOURCE_FLAGS(i32::from_str_radix(&after("flags")[2..], 16).unwrap()),
                ..Default::default()
            });
        }
        let mut shares = vec![vec![false; items.len()]; items.len()];
        for there in on.values() {
            for &i in there {
                for &j in there {
                    shares[i][j] = i != j;
                }
            }
        }
        let mb = |bytes: u64| bytes >> 20;
        let start = std::time::Instant::now();
        let packed = pack(&items, &shares).unwrap();
        let took = start.elapsed();
        legal(&items, &shares, &packed);
        // With the copy of the scene the next frame reads kept apart, as it is laid out.
        let alone = super::super::read_next_frame(&descs);
        let mut apart = shares.clone();
        keep_apart(&mut apart, &alone);
        let kept = pack(&items, &apart).unwrap();
        legal(&items, &apart, &kept);
        // With a list of `LARP_POOL_USED` (`LARP_TEST_POOL_USED`: such a file, its first layout): what leaving out the others
        // saves, and how much of it is left where their own memory, all of it wanted at once, must fit in what is saved and `room`.
        if let Ok(list) = std::env::var("LARP_TEST_POOL_USED") {
            let text = std::fs::read_to_string(list).unwrap();
            let used: std::collections::HashSet<u64> = text.lines().nth(1).unwrap().split(' ').nth(3).unwrap().split(',')
                .map(|u| u64::from_str_radix(&u[..16], 16).unwrap()).collect();
            let kinds: Vec<u64> = descs.iter().zip(&items).map(|(d, i)| {
                let mut d = *d;
                d.SampleDesc.Count = 1;
                super::super::used::kind(&d, i.size)
            }).collect();
            let top = |out: &[usize]| {
                let ones: Vec<usize> = (0..items.len()).filter(|i| !out.contains(i)).collect();
                let of: Vec<Item> = ones.iter().map(|&i| Item { ..items[i] }).collect();
                let near: Vec<Vec<bool>> = ones.iter().map(|&i| ones.iter().map(|&j| apart[i][j]).collect()).collect();
                pack(&of, &near).unwrap().top
            };
            let whole = top(&[]);
            let unused = |i: &usize| descs[*i].Dimension.0 != 1 && !used.contains(&kinds[*i]);
            let all: Vec<usize> = (0..items.len()).filter(unused).collect();
            for room in [None, Some(0), Some(64), Some(128), Some(256)] {
                let (mut out, mut saved) = (all.clone(), whole - top(&all));
                let own = |out: &[usize]| out.iter().map(|&i| items[i].size).sum::<u64>();
                while let Some(room) = room && own(&out) > saved + (room << 20) {
                    // The one of the largest whose place costs the least of the saving for what it takes off the risk.
                    out.sort_by_key(|&i| std::cmp::Reverse(items[i].size));
                    let (n, left) = (0..out.len().min(10)).map(|n| {
                        let mut some = out.clone();
                        some.remove(n);
                        (n, whole.saturating_sub(top(&some)))
                    }).max_by_key(|&(n, left)| left + items[out[n]].size).unwrap();
                    out.remove(n);
                    saved = left;
                }
                println!("room {room:?} MB: {} of {} left out, {} MB saved of a heap of {}, their own {} MB", out.len(), all.len(), mb(saved), mb(whole), mb(own(&out)));
            }
        }
        // (The order that was the only one before 1.0.14: what overlaps now and did not then is new.)
        let largest_first = {
            let mut order: Vec<usize> = (0..items.len()).collect();
            order.sort_by_key(|&i| (std::cmp::Reverse(items[i].size), i));
            let (mut spans, mut at) = (Vec::new(), vec![0; items.len()]);
            for i in order {
                at[i] = place(&mut spans, &shares[i], i, items[i].size, items[i].alignment).unwrap();
            }
            at
        };
        let pairs = |at: &[u64], of: &dyn Fn(usize) -> bool| {
            let over = |i: usize, j: usize| at[i] < at[j] + items[j].size && at[j] < at[i] + items[i].size;
            (0..items.len())
                .flat_map(|i| (0..i).map(move |j| (i, j)))
                .filter(|&(i, j)| (of(i) || of(j)) && over(i, j))
                .collect::<Vec<_>>()
        };
        for (name, at) in [("largest first", &largest_first), ("packed", &packed.offsets), ("kept apart", &kept.offsets)] {
            let all = pairs(at, &|_| true);
            let new = all.iter().filter(|p| !pairs(&largest_first, &|_| true).contains(p)).count();
            println!("{name}: {} pairs overlap, {new} new, {} with the copy", all.len(), pairs(at, &|i| alone[i]).len());
        }
        println!("the heap {} MB, with the copy apart {} MB", mb(packed.top), mb(kept.top));
        for i in (0..items.len()).filter(|&i| alone[i]) {
            println!("  the copy: {}x{} mips {}, {} KB", descs[i].Width, descs[i].Height, descs[i].MipLevels, items[i].size >> 10);
        }
        assert_eq!(alone.iter().filter(|a| **a).count(), 1);
        assert!(pairs(&kept.offsets, &|i| alone[i]).is_empty());
        // With all buffers and part of the textures, picked by chance, as many as plays were seen to use of 516
        // (`super::super::used`): which those are no log says.
        let mut chance = 0x5EED_u64;
        for used in [352, 377, 403] {
            let mut tops = Vec::new();
            for _ in 0..8 {
                let mut textures: Vec<usize> = (0..items.len()).filter(|&i| descs[i].Dimension.0 != 1).collect();
                for k in 0..used.min(textures.len()) {
                    chance = chance.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(0x1405_7B7E_F767_814F);
                    let other = k + (chance >> 33) as usize % (textures.len() - k);
                    textures.swap(k, other);
                }
                textures.truncate(used);
                let mut here: Vec<usize> = (0..items.len()).filter(|&i| descs[i].Dimension.0 == 1).chain(textures).collect();
                here.sort_unstable();
                let (some, among): (Vec<Item>, Vec<Vec<bool>>) =
                    here.iter().map(|&i| (items[i], here.iter().map(|&j| apart[i][j]).collect())).unzip();
                let packed = pack(&some, &among).unwrap();
                legal(&some, &among, &packed);
                tops.push(mb(packed.top));
            }
            tops.sort_unstable();
            println!("{used} textures used: {tops:?} MB");
        }
        // The same with the title's sizes: the rest is the host's formats.
        let titles: Vec<Item> = title
            .iter()
            .map(|&bytes| Item {
                size: bytes.next_multiple_of(PAGE),
                alignment: PAGE,
            })
            .collect();
        let bare = pack(&titles, &shares).unwrap();
        println!(
            "{} members, {} MB of pages: largest first {} MB, now {} MB in {took:?}; with the title's sizes {} and {} MB",
            items.len(),
            mb(on.len() as u64 * PAGE),
            mb(packed.largest_first),
            mb(packed.top),
            mb(bare.largest_first),
            mb(bare.top),
        );
        let mut larger: Vec<(u64, usize)> = (0..items.len())
            .map(|i| (items[i].size.saturating_sub(title[i]), i))
            .collect();
        larger.sort_unstable_by(|a, b| b.cmp(a));
        for &(more, i) in larger.iter().take(20) {
            println!(
                "  member {i}: {} KB on the host, {} KB more than the title's",
                items[i].size >> 10,
                more >> 10
            );
        }
    }
}
