use super::*;

#[test]
fn empty_and_mirror_only_queue_keep_event_order() {
    let mut q = Queue::default();
    assert!(q.unread().is_empty() && q.drain_events().is_none());
    q.mirrors = vec![5, 4, 5, 8];
    assert!(q.unread().is_empty());
    let (_, mirrors, _) = q.drain_events().unwrap();
    assert_eq!(mirrors, [5, 4, 5, 8]);
    assert!(q.unread().is_empty() && q.drain_events().is_none());
}

#[test]
#[ignore = "requires D3D12, no title"]
fn reading_upload_delays_the_whole_batch_until_ready_or_dropped() {
    let key = [3, 0, 0, 0, 64, 0, 64, (1 << 16) | 1, 28, 1, 0, 0, 0, 0];
    let shape = handle_shape(&key, 0).unwrap();
    let hosted = Hosted::for_handle(&shape).unwrap();
    let late = Late::new(hosted.clone(), shape, 0);
    let mut q = Queue::default();
    q.uploads.push(Pending {
        late: late.clone(),
        frame: 4,
    });
    q.unbind.push((17, hosted));
    q.bytes = 128;
    for state in [Bytes::Waiting, Bytes::Reading] {
        *late.state() = state;
        let work = q.unread();
        assert_eq!(work.len(), 1);
        assert!(Arc::ptr_eq(&work[0], &late));
        assert_eq!(q.bytes, 128);
        assert_eq!(q.unbind.len(), 1);
    }
    q.mirrors.push(19);
    *late.state() = Bytes::Dropped;
    assert!(q.unread().is_empty());
    let (uploads, mirrors, unbind) = q.drain_events().expect("drained");
    assert_eq!(q.bytes, 0);
    assert_eq!(unbind[0].0, 17);
    assert_eq!(mirrors, [19]);
    assert!(Arc::ptr_eq(&uploads[0].late, &late));
    assert!(q.unread().is_empty() && q.drain_events().is_none());
}

/// Threads that meet at a full arena: one makes the next, the others get buffers of their own at once, and
/// every cut is written by one thread alone. Without the rule each makes an arena.
#[test]
#[ignore = "the software device: LARP_WARP=1; run alone"]
fn one_thread_makes_the_arena_and_no_other_waits() {
    let _one = crate::softdevice::one();
    crate::host::host().expect("D3D12");
    const LEN: u64 = 70_000;
    let full = || with_queue(|q| q.arena.as_mut().unwrap().used = ARENA);
    let counts = || ARENAS.each_ref().map(|c| c.swap(0, Relaxed));
    upload_memory(LEN).unwrap();
    // While one is on its way (as if by another thread): a buffer of its own, and the arena untouched.
    full();
    with_queue(|q| q.making = true);
    counts();
    let (own, at, _) = upload_memory(LEN).unwrap();
    // SAFETY: a plain query of a live buffer.
    assert_eq!((at, unsafe { own.GetDesc() }.Width), (0, LEN.next_multiple_of(PLACEMENT)));
    assert!(with_queue(|q| q.making && q.arena.as_ref().unwrap().used == ARENA));
    assert_eq!(counts(), [0, 0, 1]);
    // One over the arena's most is none of that rule's.
    assert_eq!(unsafe { upload_memory(OWN_UPLOAD + 1).unwrap().0.GetDesc() }.Width, OWN_UPLOAD + 1);
    assert_eq!(counts(), [0; 3]);
    with_queue(|q| q.making = false);
    for once in [true, false] {
        for _ in 0..20 {
            full();
            let gate = std::sync::Barrier::new(8);
            let cuts: Vec<(ID3D12Resource, u64, usize, u8)> = std::thread::scope(|s| {
                let threads: Vec<_> = (1..=8u8)
                    .map(|n| {
                        let gate = &gate;
                        s.spawn(move || {
                            ARENA_ONCE_FOR_TEST.set(Some(once));
                            gate.wait();
                            let (buffer, at, data) = upload_memory(LEN).unwrap();
                            // SAFETY: `LEN` bytes cut for this thread.
                            unsafe { data.write_bytes(n, LEN as usize) };
                            (buffer, at, data as usize, n)
                        })
                    })
                    .collect();
                threads.into_iter().map(|t| t.join().unwrap()).collect()
            });
            for (_, _, data, n) in &cuts {
                // SAFETY: the buffers are held by the cuts.
                assert!(unsafe { std::slice::from_raw_parts(*data as *const u8, LEN as usize) }.iter().all(|b| b == n));
            }
            assert!(with_queue(|q| !q.making));
        }
        let [made, spare, beside] = counts();
        println!("once {once}: made {made}, thrown away {spare}, with a buffer of their own {beside}");
        assert_eq!(made - spare, 20);
        assert!(if once { spare == 0 } else { beside == 0 });
    }
}
