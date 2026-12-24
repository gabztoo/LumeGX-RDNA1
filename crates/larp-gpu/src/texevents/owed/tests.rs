use super::*;

/// A texture object the title filled, whose upload was refused memory: it goes
/// up ahead of a later submission, once, with what its memory holds then.
#[test]
#[ignore = "requires a hardware D3D12 adapter, no title; alone, as it has upload memory refused"]
fn a_texture_the_title_wrote_goes_up_later() {
    crate::host::host().expect("a device");
    // 64 x 64, R8G8B8A8, one level; at 64 KiB as the title's.
    let words: [u32; 14] = [3, 0, 0, 0, 64, 0, 64, 1 << 16 | 1, 28, 1, 0, 0, 0, 0];
    let mut memory = vec![0u8; 3 << 16];
    let at = (memory.as_ptr() as usize).next_multiple_of(1 << 16) - memory.as_ptr() as usize;
    let address = memory.as_ptr() as u64 + at as u64;
    let mut fill = |with: u8| {
        for (i, b) in memory[at..at + (1 << 16)].iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(7) ^ with;
        }
    };
    fill(0);
    let mut resource = std::ptr::null();
    let made = crate::resource::create_at_address(
        1 as crate::object::This,
        address,
        words.as_ptr().cast(),
        0,
        std::ptr::null(),
        &crate::resource::RESOURCE_IIDS[0],
        &mut resource,
    );
    assert_eq!(made, 0);
    let host = crate::resource::host_copy(resource).expect("a host copy");
    let event = || feed(address, crate::resource::textures_at(address), Fill::Unmap, &UNMAP_COUNTS, 0);
    let bytes = |u: &ObjectUpload| {
        let f = u.copies[0].1;
        let mut at = std::ptr::null_mut();
        // SAFETY: a live upload buffer, whose footprint is in it.
        unsafe {
            u.buffer.Map(0, None, Some(&mut at)).unwrap();
            let from = at.cast::<u8>().add(f.Offset as usize);
            std::slice::from_raw_parts(from, f.Footprint.RowPitch as usize * 64).to_vec()
        }
    };
    let _ = take_objects();
    assert_eq!(event(), 1);
    let first = bytes(&take_objects()[0]);

    fill(0x55);
    assert_eq!(event(), 1);
    let want = bytes(&take_objects()[0]);
    assert!(first != want);

    // Refused: owed, and there with the next submission.
    refusals::set(1);
    assert_eq!(event(), 0);
    let late = take_objects();
    assert_eq!((late.len(), owed()), (1, 0), "the title's write was lost");
    assert!(std::sync::Arc::ptr_eq(&late[0].host, &host) && bytes(&late[0]) == want);
    assert!(take_objects().is_empty());

    // Refused twice: once in the list. A later event that goes up settles it.
    refusals::set(2);
    assert_eq!((event(), event(), owed()), (0, 0, 1));
    assert_eq!((event(), owed()), (1, 0));
    assert_eq!(take_objects().len(), 1);

    // Refused, and written by a copy on the card since: it is the card's.
    refusals::set(1);
    assert_eq!((event(), owed()), (0, 1));
    crate::texture::host_written(resource);
    assert_eq!(owed(), 0);
    assert!(take_objects().is_empty());
}
