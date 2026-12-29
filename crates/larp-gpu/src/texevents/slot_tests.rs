//! The books of the slots (`super::slotmap`), and the slots left as they are.
use super::*;
use super::slotmap::LEFT;
use crate::descriptor::host::{By, HostHeap};

const KEY: [u32; 14] = [3, 0, 0, 0, 64, 0, 64, (1 << 16) | 1, 28, 1, 0, 0, 0, 0];

/// A 2D view of the texture of [`KEY`] at `address`, `mapping` its component mapping.
fn view(address: u64, mapping: u32) -> View {
    let mut desc = [0; 16];
    desc[..6].copy_from_slice(&[28, 4, mapping, 0, 0, 1]);
    (desc[10], desc[11]) = (address as u32, (address >> 32) as u32);
    View::Placed(false, KEY, desc)
}
const MAPPING: u32 = 0x1688;

fn entry() -> Entry {
    let shape = handle_shape(&KEY, 0).unwrap();
    let hosted = Arc::new(Hosted::described(&shape, NEW).unwrap());
    Entry {
        key: crate::resource::placed_desc_key(&KEY),
        first: 0,
        serial: 1,
        kind: NEW,
        shape,
        hosted,
        hash: None,
        frame: 0,
        #[cfg(feature = "diagnostics")]
        chain: Default::default(),
    }
}

/// Another record for the very view the slot holds (levels the texture no longer has are named, then
/// not): left with the short books, made again without, and
/// never left when the slot was made null meanwhile or is to hold something else.
#[test]
fn a_slot_that_holds_its_view_is_left() {
    use windows::core::Interface;
    if crate::host::host().is_none() {
        return;
    }
    let heap = HostHeap::new(false, 128).expect("a host view heap");
    let at = 0x12_3470_0000;
    let mut record = [0u32; 8];
    let handle = record.as_mut_ptr() as u64;
    // Three levels, held from the second on: a view from the first shows the second and those after it.
    let mut key = KEY;
    key[7] = (3 << 16) | 1;
    let held = || {
        let shape = handle_shape(&key, 1).unwrap();
        assert_eq!(shape.held, 1);
        let hosted = Arc::new(Hosted::described(&shape, NEW).unwrap());
        assert!(hosted.texture(Maker::Drain).is_some());
        hosted.set_sent(1);
        Entry { key: crate::resource::placed_desc_key(&key), first: 1, shape, hosted, ..entry() }
    };
    let drain = |mapping: u32, first: u32| {
        let View::Placed(_, _, mut desc) = view(at, mapping) else { unreachable!() };
        (desc[4], desc[5]) = (first, u32::MAX);
        crate::descriptor::write_mip_view(handle, View::Placed(false, key, desc));
        let before = LEFT.get();
        assert!(heap.mirror_by(5, handle, By::Drain).is_some());
        LEFT.get() - before
    };
    let short = u32::from(slotmap::on());
    let e = held();
    let texture = e.hosted.made().unwrap().clone();
    with_registry(|r| r.entries.insert(at, e));
    assert_eq!(drain(MAPPING, 0), 0, "from nothing");
    assert_eq!(drain(MAPPING, 1), short);
    assert_eq!(drain(0x1689, 1), 0, "other words");
    assert_eq!(drain(0x1689, 0), short);
    assert!(heap.shown(5).as_ref() == Some(&texture));
    // Made null behind the registry's back.
    assert_eq!(heap.unmake_showing(&[texture.as_raw() as usize].into()), 1);
    assert!(heap.shown(5).is_none());
    assert_eq!(drain(0x1689, 1), 0);
    assert!(heap.shown(5).as_ref() == Some(&texture), "made again");
    // Another texture at the address.
    let second = held();
    let other = second.hosted.made().unwrap().clone();
    with_registry(|r| r.entries.insert(at, second));
    assert_eq!(drain(0x1689, 0), 0);
    assert!(heap.shown(5) == Some(other));
    assert_eq!(drain(0x1689, 1), short);
    with_registry(|r| r.remove_entry(at));
    not_shown(handle);
}

/// Slots shown, moved, forgotten and their textures released in no order: the books agree with a plain
/// list of who shows what, and a release finds every slot of its range.
#[test]
fn the_books_of_the_slots_agree() {
    let mut r = Registry::default();
    let mut plain: BTreeMap<u64, (u64, usize)> = BTreeMap::new();
    let mut seed = 7u64;
    let mut next = |n: u64| {
        seed = seed.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(0x1405_7B7E_F767_814F);
        (seed >> 33) % n
    };
    let name = |h: &Arc<Hosted>| Arc::as_ptr(h) as usize;
    let mut kept = Vec::new();
    for _ in 0..20_000 {
        let (at, handle) = (0x1000 * (1 + next(40)), next(200));
        match next(10) {
            0 | 1 => {
                let e = entry();
                kept.push(e.hosted.clone());
                e.hosted.enter();
                if let Some(old) = r.entries.insert(at, e) {
                    old.hosted.leave();
                }
            }
            2..=6 => {
                let v = view(at, MAPPING);
                let found = find(&r, &v);
                r.show(handle, &v, &found);
                match r.entries.get(&at) {
                    Some(e) => plain.insert(handle, (at, name(&e.hosted))),
                    None => plain.remove(&handle),
                };
            }
            7 => {
                r.forget_slot(handle);
                plain.remove(&handle);
            }
            8 => r.remove_entry(at),
            _ => {
                let end = at + 0x1000 * next(6);
                let gone: Vec<u64> = r.entries.range(at..end).map(|(a, _)| *a).collect();
                gone.iter().for_each(|a| r.remove_entry(*a));
                let mut found = Vec::new();
                for a in r.shown_in(at, end, &gone) {
                    for (handle, hosted) in r.by_address.remove(&a).unwrap_or_default() {
                        r.by_handle.remove(&handle);
                        found.push((handle, (a, name(&hosted))));
                    }
                }
                found.sort_unstable();
                let is: Vec<_> = plain.iter().filter(|(_, s)| (at..end).contains(&s.0)).map(|(h, s)| (*h, *s)).collect();
                assert_eq!(found, is, "of the range {at:#x} to {end:#x}");
                plain.retain(|_, s| !(at..end).contains(&s.0));
            }
        }
        assert_eq!(r.by_handle.len(), plain.len());
        if let Some(&(a, texture)) = plain.get(&handle) {
            assert_eq!(r.by_handle.get(&handle).map(|s| s.address), Some(a));
            let its: Vec<_> = r.by_address.get(&a).unwrap().iter().filter(|(h, _)| *h == handle).map(|(_, h)| name(h)).collect();
            assert_eq!(its, [texture]);
        }
    }
}
