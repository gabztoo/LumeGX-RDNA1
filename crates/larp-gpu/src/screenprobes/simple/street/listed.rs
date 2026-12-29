//! The simple light over the list of the placed probes, as it runs in play, against the same over every slot.
use super::*;

/// `seen` with four slots a tile, as the title has them: the first placed as before, of the others so many in a hundred.
fn with_slots(seen: &mut Seen, placed: u32) {
    let base = seen.records.clone();
    let mut seed = 31u32;
    for _ in 1..4 {
        for record in base.chunks_exact(3) {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seen.records.extend_from_slice(&if (seed >> 8) % 100 < placed { [record[0], record[1], record[2]] } else { [0, (-1.0f32).to_bits(), 0] });
        }
    }
}

/// The house and the street, by day and by night.
const VIEWS: [(&str, f32, fn() -> Scene, (V3, f32)); 3] = [("street by day", 1.0, scene, FACING), ("street by night", 0.0005, scene, FACING), ("room by day", 1.0, house, ([4.0, -3.4, 1.6], 90.0))];

/// What the store and the slots are like when the two forms run.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Case {
    /// The first slot of each tile placed as before, of the others so many in a hundred.
    Placed(u32),
    /// One slot in 20 of all of them.
    Few,
    /// The first frame after a change of light: all that is kept is zeroed (`switch::cleared`), then the frame's other passes run.
    Changed,
}

/// The same mean light, to the bit, and the same flags in every slot, and the same words of what air each has, from the same store. Every slot
/// that holds a probe is written, every one that holds none is left as it was. The list of the frame before is there still, and longer than
/// this frame's where fewer are placed. On the software device.
#[test]
fn over_the_placed_probes_alone_the_light_is_the_same() {
    const TOLD: u64 = 256 + 64 * 64 * 16 + 96 + 64 * 64 * 64 * 6 * 8;
    /// How many the list has (`SIMPLE_HAS`).
    const HAS: u64 = 2048 + 136;
    const SETS: u32 = 4;
    const SLOTS: usize = (PROBES * SETS) as usize;
    const UNLIT: u8 = 0xa5;
    let _one = crate::softdevice::one();
    for (what, day, scene, look) in VIEWS {
        let mut b = Bench::on(Card::software(), Way::Simple, day, scene());
        let mut seen = b.look(look.0, look.1);
        for _ in 0..4 {
            b.go(&seen, false);
        }
        // The frame's passes before the probes'; the probes', a slot a group; and over the list.
        let at = b.passes.iter().position(|p| p.1 == [PROBES, 1, 1]).expect("the probes' pass");
        let ahead = b.passes[..at].to_vec();
        let text = super::super::source();
        let every_slot = vec![(b.card.pso(&text, super::super::ENTRY), [PROBES * SETS, 1, 1], true)];
        // (The entry's own program is not used: the bench knows it by its groups.)
        let over_the_list = vec![(every_slot[0].0.clone(), LISTED, true)];
        let made = super::super::Probes::new(&b.card.device, &b.card.pass.root, &b.card.pass.root_bytes, &text).expect("the simple light");
        b.listed = Some((made, b.card.buffer(&[0u8; 256]), histfill::dispatches(&b.card.device).expect("a dispatch")));
        let whole = seen.records.clone();
        for case in [Case::Placed(100), Case::Placed(30), Case::Placed(0), Case::Few, Case::Changed] {
            seen.records = whole.clone();
            with_slots(&mut seen, match case { Case::Placed(n) => n, Case::Few => 100, Case::Changed => 30 });
            if case == Case::Few {
                seen.records.chunks_exact_mut(3).enumerate().filter(|(i, _)| i % 20 != 7).for_each(|(_, r)| r.copy_from_slice(&[0, (-1.0f32).to_bits(), 0]));
            }
            b.sets = SETS;
            let changed = case == Case::Changed;
            if changed {
                (b.sky, b.occ) = (b.card.buffer(&vec![0u8; SKY_BYTES as usize]), b.card.buffer(&vec![0u8; OCC_BYTES]));
                b.passes = ahead.clone();
                let (means, light) = (b.means.clone(), b.words.clone());
                b.go(&seen, true);
                // (No probe was lit in it: the picture's light is the one from before.)
                (b.means, b.words) = (means, light);
            }
            let (words, occ) = (b.card.read(&b.sky, 0, SKY_BYTES), b.card.read(&b.occ, 0, OCC_BYTES as u64));
            let (frame, before, tint, means, light) = (b.frame, b.before.clone(), b.tint_before.clone(), b.means.clone(), b.words.clone());
            b.unlit = UNLIT;
            let mut run = |passes: &Vec<(ID3D12PipelineState, [u32; 3], bool)>| {
                (b.sky, b.occ) = (b.card.buffer(&words), b.card.buffer(&occ));
                (b.frame, b.before, b.tint_before, b.means, b.words) = (frame, before.clone(), tint.clone(), means.clone(), light.clone());
                b.passes = passes.clone();
                b.go(&seen, changed);
                (b.slots.clone(), b.card.read(&b.sky, TOLD, 4096 * 8), b.card.read(&b.sky, HAS, 4))
            };
            let (every, list) = (run(&every_slot), run(&over_the_list));
            // (The light of the frame before for the next case, without what the empty slots were filled with.)
            (b.unlit, b.means, b.words) = (0, means, light);
            let placed: Vec<bool> = seen.records.chunks_exact(3).map(|r| f32::from_bits(r[1]) >= 0.0).collect();
            assert_eq!((placed.len(), every.0.len(), list.0.len()), (SLOTS, SLOTS * 8, SLOTS * 8));
            let many = placed.iter().filter(|p| **p).count();
            let (mut lit, mut past_the_first) = (0, 0);
            for (i, held) in placed.iter().enumerate() {
                let [was, is] = [&every.0, &list.0].map(|s| u32::from_le_bytes(s[i * 4..i * 4 + 4].try_into().unwrap()));
                assert_eq!(was, is, "{what}, {case:?}: slot {i}, placed {held}: another light over the list");
                assert_eq!(is != u32::from_le_bytes([UNLIT; 4]), *held, "{what}, {case:?}: slot {i}: a probe without light, or an empty slot written");
                if *held && colour_of(is).iter().any(|c| *c > 0.0) {
                    lit += 1;
                    past_the_first += usize::from(i >= PROBES as usize);
                }
            }
            assert!(every.0[SLOTS * 4..] == list.0[SLOTS * 4..], "{what}, {case:?}: other flags over the list");
            assert!(every.1 == list.1, "{what}, {case:?}: other words of the air over the list");
            assert_eq!(list.2, (many as u32).to_le_bytes(), "{what}, {case:?}: the list has another number of probes");
            println!("{what}, {case:?}: {many} of {SLOTS} slots hold a probe, {lit} are lit, {past_the_first} of them past a tile's first");
            // (Right after a change little is known yet but the sky's light by day.)
            let least = if case == Case::Few { 20 } else { 100 };
            assert!(many > least && (lit > least || changed && what != "street by day"), "{what}, {case:?}: dark");
            assert!(case == Case::Placed(0) || past_the_first > least / 2 || changed && what != "street by day", "{what}, {case:?}: only first slots are lit");
        }
    }
}
