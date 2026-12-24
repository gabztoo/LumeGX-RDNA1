use super::*;
use crate::texevents::refusals;

const MB: u64 = 1 << 20;

#[test]
fn the_oldest_go_past_the_bound_and_the_newest_stays() {
    let over = |mb: &[u64], most| super::over(mb.iter().map(|n| n * MB), most * MB);
    assert_eq!(over(&[], 0), 0);
    assert_eq!(over(&[20, 20, 20], 60), 0);
    assert_eq!(over(&[20, 20, 20], 59), 1);
    assert_eq!(over(&[20, 20, 90], 64), 2);
    assert_eq!(over(&[300], 64), 0);
}

/// 256 x 256, BC7, all its levels.
const DESC: [u32; 14] = [3, 0, 0, 0, 256, 0, 256, 9 << 16 | 1, 98, 1, 0, 0, 0, 0];

fn shape() -> Arc<Shape> {
    crate::texevents::handle_shape(&crate::resource::placed_desc_key(&DESC), 0).expect("a layout")
}

fn noise(len: usize) -> Vec<u8> {
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    let step = |_| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x as u8
    };
    (0..len).map(step).collect()
}

/// The title's read of levels `[from, to)` of the handle's image lands.
fn read(handle: u64, image: &[u8], from: u32, to: u32) {
    let shape = shape();
    let places = (from..to).map(|l| place(shape.layout(), l, 0));
    let (start, end) = places.fold((u64::MAX, 0), |(a, b), (s, e)| (a.min(s), b.max(e)));
    let into = read_into(handle, start, end - start);
    let bytes = &image[start as usize..end as usize];
    let landing = destination(into as usize, bytes.len());
    // SAFETY: the read's memory, of that many bytes.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), into, bytes.len()) };
    landed(landing, true);
}

fn shown(handle: u64) -> Option<(u32, Arc<Hosted>)> {
    with_mips(|m| record_in(&mut m.slots, handle).unwrap().shown.as_ref().map(|s| (s.0, s.2.clone())))
}

/// The levels of `from`, a texture that has every one of them, as the card has them.
fn levels(from: &Arc<Hosted>) -> Vec<Vec<u8>> {
    let host = crate::host::host().unwrap();
    let shape = shape();
    let into = Hosted::for_loaded(&shape).unwrap();
    let n = shape.layout().desc.mips;
    queue([
        Op::Copy { from: from.clone(), into: into.clone(), subresources: (0..n).map(|i| (i, i)).collect() },
        Op::Shows { handle: HANDLE, hosted: into.clone() },
    ]);
    host.execute(&[]);
    (0..n)
        .map(|l| {
            let plan = plan(&shape, &into, l).unwrap();
            let bytes = host.read_now(into.made().unwrap(), &plan.parts, plan.total).unwrap();
            // SAFETY: the read-back bytes hold each footprint.
            unsafe { tight(bytes.as_ptr(), &plan.parts, plan.rows, plan.row_bytes) }
        })
        .collect()
}

/// Submissions until nothing is owed.
fn until_paid() {
    let host = crate::host::host().unwrap();
    for _ in 0..500 {
        host.execute(&[]);
        if owed() == 0 && with_mips(|m| m.owed.is_empty()) {
            // (The last one may be on its way still.)
            std::thread::sleep(std::time::Duration::from_millis(50));
            host.execute(&[]);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("still owed after 500 submissions");
}

fn range(texinfo: usize, first: u32) -> Range {
    Range {
        kind: Kind::InPlace,
        texinfo,
        class: 1,
        desc: DESC,
        first,
        size: shape().layout().size,
        cpu_read: false,
        shifted: false,
        content: None,
    }
}

/// Upload memory refused once: the finer levels come all the same, the handle
/// shows the coarser ones until then, and nothing of the title's waits for it.
#[test]
#[ignore = "requires a hardware D3D12 adapter, no title; alone, as it has upload memory refused"]
fn levels_refused_upload_memory_go_up_later() {
    let host = crate::host::host().expect("a device");
    let size = shape().layout().size;
    let image = noise(size as usize);
    // One never refused, to compare with.
    let control = hand_out(&range(0x1000, 0));
    read(control, &image, 0, 9);
    issued(control);
    host.execute(&[]);
    let want = levels(&shown(control).unwrap().1);
    assert!(want[0].iter().any(|b| *b != want[0][0]));

    let handle = hand_out(&range(0x1000, 2));
    read(handle, &image, 2, 9);
    issued(handle);
    host.execute(&[]);
    assert_eq!(shown(handle).unwrap().0, 2);

    // One of the two reads of the finer levels is refused.
    set_levels(handle, 0);
    refusals::set(1);
    read(handle, &image, 0, 1);
    read(handle, &image, 1, 2);
    issued(handle);
    assert_eq!(shown(handle).unwrap().0, 2, "what it showed stays");
    assert!(!reads_pending(handle), "the title waits for our memory");
    until_paid();
    let (first, texture) = shown(handle).unwrap();
    assert_eq!(first, 0, "the levels were lost");
    assert!(levels(&texture) == want);

    // The first levels of a handle that shows nothing yet.
    let new = hand_out(&range(0x1000, 0));
    refusals::set(1);
    read(new, &image, 0, 9);
    issued(new);
    assert_eq!(owed(), 1);
    assert!(shown(new).is_none(), "a texture with nothing in it is shown");
    until_paid();
    assert!(levels(&shown(new).unwrap().1) == want);
    release(new);

    // A drop does not wait for levels it takes away again.
    set_levels(handle, 3);
    issued(handle);
    set_levels(handle, 0);
    refusals::set(1);
    read(handle, &image, 0, 3);
    issued(handle);
    assert_eq!((shown(handle).unwrap().0, owed()), (3, 1));
    set_levels(handle, 4);
    issued(handle);
    assert_eq!(shown(handle).unwrap().0, 4);

    // A handle released takes what is owed to it along.
    set_levels(handle, 0);
    refusals::set(1);
    read(handle, &image, 0, 4);
    issued(handle);
    assert!(owed() > 0);
    release(handle);
    assert_eq!(owed(), 0);

    // A loaded texture, whose bytes the title gives up at the end of its place.
    let mut memory = image.clone();
    refusals::set(1);
    let loaded = hand_out_loaded(&Loaded { texture: 0x2000, desc: DESC, memory: memory.as_ptr() as usize, size });
    memory.fill(0);
    field_names(loaded, true);
    assert_eq!(owed(), 1);
    assert!(level_image(loaded, 0).is_none());
    until_paid();
    let have: Vec<Vec<u8>> = (0..9).map(|l| level_image(loaded, l).expect("a level").bytes.to_vec()).collect();
    assert!(have == want);
    field_names(loaded, false);
    release(control);
    host.execute(&[]);
    assert!(!host.checked().1, "device removed");
    assert_eq!(host.log_messages(), None);
}

/// Past the bound the oldest is given up, and its change ends as one with
/// pieces missing: what was shown stays, and later changes go on.
#[test]
#[ignore = "requires a hardware D3D12 adapter, no title; alone, as it has upload memory refused"]
fn levels_given_up_leave_no_change_open() {
    let host = crate::host::host().expect("a device");
    let image = noise(shape().layout().size as usize);
    let [one, two] = [0x3000, 0x4000].map(|texinfo| {
        let h = hand_out(&range(texinfo, 2));
        read(h, &image, 2, 9);
        issued(h);
        h
    });
    host.execute(&[]);
    for h in [one, two] {
        set_levels(h, 0);
        refusals::set(1);
        read(h, &image, 0, 2);
        issued(h);
    }
    let gone = with_mips(|m| {
        let last = m.owed.pop_back().unwrap();
        keep(m, last, 1)
    });
    assert_eq!(gone.iter().map(|r| r.handle).collect::<Vec<_>>(), [one]);
    let changes = |h| with_mips(|m| record_in(&mut m.slots, h).unwrap().changes.len());
    assert_eq!((changes(one), changes(two)), (0, 1));
    assert_eq!((shown(one).unwrap().0, shown(two).unwrap().0), (2, 2));
    until_paid();
    assert_eq!((changes(two), shown(two).unwrap().0), (0, 0));
    release(one);
    release(two);
}
