use super::*;

const WHOLE: [u32; 6] = crate::barriers::WHOLE;

#[test]
fn the_seconds_are_read_as_said() {
    let s = |v| seconds(v).map(|d| d.as_secs());
    assert_eq!(
        [s(None), s(Some("")), s(Some("x")), s(Some("short")), s(Some(" 12 "))],
        [None, None, None, Some(5), Some(12)]
    );
    assert_eq!([s(Some("0")), s(Some("off"))], [None, None]);
}

#[test]
fn twins_go_on_a_card_with_room_only_if_seconds_are_asked_for() {
    assert_eq!([goes(Some("short"), || false), goes(Some(" short "), || true)], [false, true]);
    assert_eq!([goes(Some("5"), || false), goes(Some("5"), || true)], [true, true]);
}

#[test]
fn the_end_says_what_helps_within_what_the_launcher_shows() {
    let text = format!(
        "larp: host GPU failure: {}",
        not_back(60, 312, 199, 40, &crate::shortmem::no_room())
    );
    let shown: String = text.chars().take(300).collect();
    assert!(
        shown.contains("page file or lower settings prevent it."),
        "{shown}"
    );
}

#[test]
fn a_range_names_its_mips_and_slices() {
    // Six slices of one mip, by index and by range; a stencil plane's are the depth plane's.
    assert_eq!(bits([2, 0, 0, 0, 0, 0], [1, 6, 1]), 1 << 2);
    assert_eq!(bits([0, 1, 1, 3, 0, 1], [1, 6, 1]), 0b1110);
    assert_eq!(bits([1, 0, 0, 0, 0, 0], [1, 1, 2]), 1);
    assert_eq!(bits(WHOLE, [1, 6, 1]), u64::MAX);
    assert_eq!(bits([90, 0, 0, 0, 0, 0], [1, 100, 1]), 1 << 63);
}

#[test]
fn a_texture_is_open_until_all_of_it_left_unordered_access() {
    let cube = [1, 6, 1];
    let face = |i| [i, 0, 0, 0, 0, 0];
    let mut into = Left::default();
    (0..6).for_each(|i| into.entry(true, face(i), cube));
    let before = into.after(0);
    assert_eq!(before, 0b11_1111);
    let mut most = Left::default();
    (0..5).for_each(|i| most.entry(false, face(i), cube));
    assert_eq!(most.after(before), 1 << 5);
    let mut last = Left::default();
    last.entry(false, face(5), cube);
    assert_eq!(last.after(most.after(before)), 0);
    // In and out in one list, and out and in.
    let mut both = Left::default();
    both.entry(true, WHOLE, cube);
    both.entry(false, WHOLE, cube);
    assert_eq!(both.after(0), 0);
    both.entry(true, face(1), cube);
    assert_eq!(both.after(0), 1 << 1);
    // One plane out of two leaves the texture open; so does one slice of those past the 63rd.
    let mut plane = Left::default();
    plane.entry(false, [1, 0, 0, 0, 0, 0], [1, 1, 2]);
    assert_eq!(plane.after(1), 1);
    let mut far = Left::default();
    far.entry(false, [90, 0, 0, 0, 0, 0], [1, 100, 1]);
    assert_eq!(far.after(1 << 63), 1 << 63);
}

#[test]
fn a_twin_goes_only_idle_finished_and_closed() {
    let idle = Duration::from_secs(5);
    let stay = Stay::default();
    assert!(!stay.may_go(9, 60_000, idle), "it is away");
    stay.here.store(true, Relaxed);
    stay.used.store(7, Relaxed);
    stay.at.store(10_000, Relaxed);
    assert!(stay.may_go(7, 15_000, idle));
    assert!(
        !stay.may_go(6, 15_000, idle),
        "a submission that names it runs"
    );
    assert!(!stay.may_go(7, 14_999, idle));
    stay.open.store(1, Relaxed);
    assert!(
        !stay.may_go(7, 60_000, idle),
        "a shader may write it through the heap"
    );
}

pub(super) mod card {
    use super::*;
    use crate::barriers::title_entry_for_test as entry;
    use crate::host::{Host, HostList};
    use crate::object::This;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::core::IUnknown;

    /// (sync, access, layout): shaders' reads, unordered access.
    const READ: (u32, u32, u32) = (0x1000, 0x80, 6);
    const WRITE: (u32, u32, u32) = (0x80, 0x10, 3);
    const COMMON: (u32, u32, u32) = (1, 0, 0);

    const UNORDERED: i32 = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0;

    /// Later than anything a test does, on the clock of [`now_ms`].
    fn later() -> u64 {
        now_ms() + 3_600_000
    }

    fn desc(width: u64, height: u32, slices: u16) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: width,
            Height: height,
            DepthOrArraySize: slices,
            MipLevels: 1,
            Format: DXGI_FORMAT_R16_TYPELESS,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL
                | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        }
    }

    /// One of the title's shadow maps.
    fn shadow_map(desc: &D3D12_RESOURCE_DESC) -> IUnknown {
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            CreationNodeMask: 1,
            VisibleNodeMask: 1,
            ..Default::default()
        };
        let mut made: This = std::ptr::null();
        crate::resource::create_committed(
            std::ptr::null(),
            std::ptr::from_ref(&heap).cast(),
            0,
            std::ptr::from_ref(desc).cast(),
            0,
            std::ptr::null(),
            &crate::resource::PAGEABLE_IIDS[0],
            &mut made,
        );
        assert!(!made.is_null());
        // SAFETY: a title object, whose one reference this takes.
        unsafe { IUnknown::from_raw(made.cast_mut().cast()) }
    }

    /// Writes `value` to all of the twin of `map` on `list`, as a dispatch with a view of it does.
    fn write(host: &Host, list: &HostList, map: This, value: f32) -> Vec<ID3D12DescriptorHeap> {
        let (copy, twin) = crate::resource::host_side(map).unwrap();
        let twin = twin.unwrap();
        list.uses(map, &copy, 0x8);
        list.holds_twin(&twin);
        list.twin_wrote(&copy, 1);
        let of = &twin.colour.texture;
        // SAFETY: plain creation; an open list; the heaps are kept by the caller until it has run.
        unsafe {
            let desc = of.GetDesc();
            let view = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_R16_UNORM,
                ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2DARRAY,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                    Texture2DArray: D3D12_TEX2D_ARRAY_UAV {
                        ArraySize: u32::from(desc.DepthOrArraySize),
                        ..Default::default()
                    },
                },
            };
            let heaps = [
                D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
            ]
            .map(|flags| {
                let heap: ID3D12DescriptorHeap = host
                    .device
                    .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                        NumDescriptors: 1,
                        Flags: flags,
                        NodeMask: 0,
                    })
                    .unwrap();
                host.device.CreateUnorderedAccessView(
                    of,
                    None,
                    Some(&view),
                    heap.GetCPUDescriptorHandleForHeapStart(),
                );
                heap
            });
            let l = list.list();
            l.SetDescriptorHeaps(&[Some(heaps[0].clone())]);
            l.ClearUnorderedAccessViewFloat(
                heaps[0].GetGPUDescriptorHandleForHeapStart(),
                heaps[1].GetCPUDescriptorHandleForHeapStart(),
                of,
                &[value; 4],
                &[],
            );
            heaps.into()
        }
    }

    /// The first texel of depth texture `map`, left readable.
    fn read(host: &Host, map: &IUnknown) -> u16 {
        let (copy, _) = crate::resource::host_side(map.as_raw().cast_const().cast()).unwrap();
        let list = host.new_list().unwrap();
        let (there, back) = crate::barriers::bracket(&copy, crate::barriers::ACCESS_COPY_SOURCE);
        crate::barriers::record_textures(&list.list(), &there);
        let (buffer, _) =
            crate::capture::read_back(&host.device, &list.list(), &copy.texture).unwrap();
        crate::barriers::record_textures(&list.list(), &back);
        list.close();
        host.execute(&[&list]);
        let mut at = std::ptr::null_mut();
        // SAFETY: a read-back buffer the list wrote and is done with.
        unsafe {
            buffer.Map(0, None, Some(&mut at)).unwrap();
            let value = at.cast::<u16>().read_unaligned();
            buffer.Unmap(0, None);
            value
        }
    }

    fn here(twin: &Twin) -> bool {
        twin.stay.here.load(Relaxed)
    }

    /// Alone: a sweep takes the twins of other tests too. With `LARP_D3D12_DEBUG=1` the debug layer
    /// says a use of what is not resident.
    #[test]
    #[ignore = "a test of the card and its driver; run alone"]
    fn a_twin_is_here_for_its_lists_and_holds_what_it_did() {
        let host = crate::host::host().expect("a host device");
        hear(host);
        let idle = Duration::from_secs(5);
        let sweep = || go(&host.device, later(), idle, crate::host::finished());
        let map = shadow_map(&desc(512, 384, 1));
        let raw = map.as_raw() as usize;
        let (copy, twin) = crate::resource::host_side(raw as This).unwrap();
        let twin = twin.expect("a shadow map has a twin");
        assert!(!here(&twin), "made for nothing yet");
        let run = |record: &dyn Fn(&HostList) -> Vec<ID3D12DescriptorHeap>| {
            let list = host.new_list().unwrap();
            let heaps = record(&list);
            list.close();
            host.execute(&[&list]);
            drop(heaps);
        };

        // Written and copied out.
        run(&|list| {
            entry(list, raw, COMMON, WRITE);
            let heaps = write(host, list, raw as This, 0.25);
            entry(list, raw, WRITE, READ);
            heaps
        });
        assert!(here(&twin));
        assert_eq!(read(host, &map), 0x4000);
        assert_eq!(
            go(&host.device, now_ms(), idle, crate::host::finished()),
            0,
            "just used"
        );
        assert_eq!(
            go(
                &host.device,
                later(),
                idle,
                twin.stay.used.load(Relaxed) - 1
            ),
            0,
            "its submission runs"
        );
        assert_eq!(sweep(), 1);
        assert!(!here(&twin));
        assert_eq!(read(host, &map), 0x4000);

        // Left in unordered access by one list, for a later one that may write it unnamed.
        run(&|list| {
            entry(list, raw, READ, WRITE);
            Vec::new()
        });
        assert!(here(&twin));
        assert_eq!(sweep(), 0, "open");
        // It was given what the texture held as it came back, so nothing changes here.
        run(&|list| {
            entry(list, raw, WRITE, READ);
            Vec::new()
        });
        assert_eq!(read(host, &map), 0x4000);
        assert_eq!(sweep(), 1);

        // What it holds outlives its time away: named by a view alone, then copied out unwritten.
        run(&|list| write(host, list, raw as This, 0.5));
        assert_eq!(sweep(), 1);
        run(&|list| {
            entry(list, raw, READ, COMMON);
            list.twin_out(&copy, &twin, WHOLE, crate::barriers::LAYOUT_SHADER_RESOURCE);
            entry(list, raw, COMMON, READ);
            Vec::new()
        });
        assert_eq!(read(host, &map), 0x8000);

        // It ends away and here, and the count of its bytes with it.
        assert_eq!(sweep(), 1);
        let counted = || crate::hostmem::now().pools[crate::hostmem::Pool::Textures as usize][0];
        // SAFETY: a plain query.
        let own = unsafe {
            host.device
                .GetResourceAllocationInfo(0, &[copy.texture.GetDesc()])
        }
        .SizeInBytes;
        let before = counted();
        drop((copy, twin, map));
        assert_eq!(before - counted(), own);
        // SAFETY: a plain query.
        unsafe { host.device.GetDeviceRemovedReason() }.unwrap();
        let said = said(host);
        assert!(said.as_ref().is_none_or(Vec::is_empty), "{said:#?}");
        eprintln!(
            "debug layer: {}",
            if said.is_some() {
                "nothing said"
            } else {
                "not there"
            }
        );
    }

    static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());

    unsafe extern "system" fn hears(
        _: D3D12_MESSAGE_CATEGORY,
        severity: D3D12_MESSAGE_SEVERITY,
        id: D3D12_MESSAGE_ID,
        text: windows::core::PCSTR,
        _: *mut std::ffi::c_void,
    ) {
        // (Not the runtime's advice to ask for features another way, 989, nor that a read-back buffer's
        // first state is not taken, 1328.)
        if severity.0 <= D3D12_MESSAGE_SEVERITY_WARNING.0 && ![989, 1328].contains(&id.0) {
            // SAFETY: the runtime's string, for the call.
            let text = unsafe { text.to_string() }.unwrap_or_default();
            SAID.lock().unwrap_or_else(|e| e.into_inner()).push(format!("{}: {text}", id.0));
        }
    }

    /// From here on the errors and warnings of the debug layer are kept for [`said`]. (The layer's own
    /// log takes the stored ones at each submission: read from there none was ever found.)
    pub(crate) fn hear(host: &Host) {
        if let Ok(queue) = host.device.cast::<ID3D12InfoQueue1>() {
            let mut cookie = 0;
            // SAFETY: a function that lives as long as the program.
            let to = unsafe {
                queue.RegisterMessageCallback(
                    Some(hears),
                    D3D12_MESSAGE_CALLBACK_FLAG_NONE,
                    std::ptr::null_mut(),
                    &mut cookie,
                )
            };
            to.expect("the debug layer calls back");
        }
    }

    /// The errors and warnings of the debug layer since [`hear`], where there is one.
    pub(crate) fn said(host: &Host) -> Option<Vec<String>> {
        host.device.cast::<ID3D12InfoQueue1>().ok()?;
        Some(SAID.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }

    /// The sizes of the title's shadow maps, as counted in play.
    const MAPS: [(u64, u32, u16, usize); 8] = [
        (256, 256, 3, 100),
        (512, 384, 1, 76),
        (128, 128, 6, 76),
        (768, 768, 1, 24),
        (256, 256, 6, 24),
        (768, 768, 3, 4),
        (512, 512, 6, 4),
        (1536, 1536, 1, 4),
    ];

    /// Clears its own two textures over and over on a queue of its own, with `heap` bound (`cpu`: the
    /// same views where the processor reads them), whose views from `at` on are of those textures and
    /// the others of twins that come and go: until `stop`. Gives back its lists' count.
    fn load(
        host: &Host,
        kind: D3D12_COMMAND_LIST_TYPE,
        [heap, cpu]: [&ID3D12DescriptorHeap; 2],
        at: u32,
        stop: &AtomicBool,
    ) -> u64 {
        const RING: u64 = 3;
        let d = &host.device;
        // SAFETY: plain creations; each allocator is waited for before it is used again, and all of it
        // before anything goes.
        unsafe {
            let queue: ID3D12CommandQueue = d
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: kind,
                    ..Default::default()
                })
                .unwrap();
            let fence: ID3D12Fence = d.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            let ring: Vec<(ID3D12CommandAllocator, ID3D12GraphicsCommandList)> = (0..RING)
                .map(|_| {
                    let pool: ID3D12CommandAllocator = d.CreateCommandAllocator(kind).unwrap();
                    let list: ID3D12GraphicsCommandList =
                        d.CreateCommandList(0, kind, &pool, None).unwrap();
                    list.Close().unwrap();
                    (pool, list)
                })
                .collect();
            let step = d.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
            let own: Vec<ID3D12Resource> = (0..2)
                .map(|i| {
                    let mut desc = desc(2048, 2048, 1);
                    desc.Flags = D3D12_RESOURCE_FLAGS(UNORDERED);
                    let mut made: Option<ID3D12Resource> = None;
                    let on_card = D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_DEFAULT,
                        ..Default::default()
                    };
                    d.CreateCommittedResource(
                        &on_card,
                        D3D12_HEAP_FLAG_NONE,
                        &desc,
                        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                        None,
                        &mut made,
                    )
                    .unwrap();
                    let made = made.unwrap();
                    for heap in [heap, cpu] {
                        let first = heap.GetCPUDescriptorHandleForHeapStart().ptr;
                        let place = D3D12_CPU_DESCRIPTOR_HANDLE {
                            ptr: first + ((at + i) * step) as usize,
                        };
                        d.CreateUnorderedAccessView(&made, None, Some(&view_of(&made)), place);
                    }
                    made
                })
                .collect();
            let mut sent = 0u64;
            while !stop.load(Relaxed) && d.GetDeviceRemovedReason().is_ok() {
                let (pool, list) = &ring[(sent % RING) as usize];
                if sent >= RING {
                    fence.SetEventOnCompletion(sent + 1 - RING, Default::default()).unwrap();
                }
                pool.Reset().unwrap();
                list.Reset(pool, None).unwrap();
                list.SetDescriptorHeaps(&[Some(heap.clone())]);
                for k in 0..16 {
                    let i = k % 2;
                    let offset = (at + i) * step;
                    list.ClearUnorderedAccessViewFloat(
                        D3D12_GPU_DESCRIPTOR_HANDLE {
                            ptr: heap.GetGPUDescriptorHandleForHeapStart().ptr + u64::from(offset),
                        },
                        D3D12_CPU_DESCRIPTOR_HANDLE {
                            ptr: cpu.GetCPUDescriptorHandleForHeapStart().ptr + offset as usize,
                        },
                        &own[i as usize],
                        &[0.5; 4],
                        &[],
                    );
                }
                list.Close().unwrap();
                queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
                sent += 1;
                queue.Signal(&fence, sent).unwrap();
            }
            if d.GetDeviceRemovedReason().is_ok() {
                fence.SetEventOnCompletion(sent, Default::default()).unwrap();
            }
            sent
        }
    }

    fn view_of(texture: &ID3D12Resource) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
        D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_R16_UNORM,
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2DARRAY,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Texture2DArray: D3D12_TEX2D_ARRAY_UAV {
                    // SAFETY: a live resource.
                    ArraySize: u32::from(unsafe { texture.GetDesc() }.DepthOrArraySize),
                    ..Default::default()
                },
            },
        }
    }

    /// Whether the card stays while the twins of all the title's shadow maps come and go as fast as the
    /// code can send them, a graphics and a compute queue at work all the while with the heap bound that
    /// holds their views; and whether each holds what was last written. `TWIN_SECONDS` (10) without
    /// their going and as long with it. `LARP_TEST_CARD_HELD`: on a card nearly full. To find what loses a
    /// card: `TWIN_LOADS=none|graphics|compute`, `TWIN_COPIES=0` (no barriers, so nothing copied between
    /// twin and depth texture), `TWIN_STAY=0` (no time without their going), `TWIN_GO=0` (none with it),
    /// `TWIN_HALVES` (sg): the parts in turn, s staying, g going, m the one and then the other;
    /// each has load queues of its own, let go at its end. `TWIN_FRAMES=0`: no frame passes, so one command
    /// allocator grows by 130 KB a submission; that lost an RX 5700 XT after 50 s, twins going or not.
    #[test]
    #[ignore = "a test of the card and its driver: some seconds of full work; run alone"]
    fn the_card_stays_as_twins_come_and_go() {
        let host = crate::host::host().expect("a host device");
        hear(host);
        let d = &host.device;
        let seconds = std::env::var("TWIN_SECONDS").ok().and_then(|v| v.parse().ok()).unwrap_or(10);
        let maps: Vec<IUnknown> = MAPS
            .iter()
            .flat_map(|&(w, h, slices, count)| (0..count).map(move |_| shadow_map(&desc(w, h, slices))))
            .collect();
        let raw = |i: usize| maps[i].as_raw() as usize;
        let sides: Vec<_> = (0..maps.len())
            .map(|i| crate::resource::host_side(raw(i) as This).unwrap())
            .map(|(copy, twin)| (copy, twin.expect("a shadow map has a twin")))
            .collect();
        let n = maps.len() as u32;
        // SAFETY: plain creations; the heaps outlive every list that has them bound.
        let (heaps, step) = unsafe {
            let heaps = [D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, D3D12_DESCRIPTOR_HEAP_FLAG_NONE]
                .map(|flags| {
                    let desc = D3D12_DESCRIPTOR_HEAP_DESC {
                        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                        NumDescriptors: n + 4,
                        Flags: flags,
                        NodeMask: 0,
                    };
                    let heap: ID3D12DescriptorHeap = d.CreateDescriptorHeap(&desc).unwrap();
                    heap
                });
            (heaps, d.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV))
        };
        for (i, (_, twin)) in sides.iter().enumerate() {
            let of = &twin.colour.texture;
            for heap in &heaps {
                // SAFETY: a slot of a heap no list has bound yet.
                unsafe {
                    let ptr = heap.GetCPUDescriptorHandleForHeapStart().ptr + i * step as usize;
                    let at = D3D12_CPU_DESCRIPTOR_HANDLE { ptr };
                    d.CreateUnorderedAccessView(of, None, Some(&view_of(of)), at);
                }
            }
        }
        let clear = |list: &HostList, i: usize, value: f32| {
            let (copy, twin) = &sides[i];
            list.uses(raw(i) as This, copy, 0x8);
            list.holds_twin(twin);
            list.twin_wrote(copy, 1);
            let l = list.list();
            // SAFETY: an open list; views of a live texture in both heaps.
            unsafe {
                l.SetDescriptorHeaps(&[Some(heaps[0].clone())]);
                l.ClearUnorderedAccessViewFloat(
                    D3D12_GPU_DESCRIPTOR_HANDLE {
                        ptr: heaps[0].GetGPUDescriptorHandleForHeapStart().ptr + (i as u32 * step) as u64,
                    },
                    D3D12_CPU_DESCRIPTOR_HANDLE {
                        ptr: heaps[1].GetCPUDescriptorHandleForHeapStart().ptr + i * step as usize,
                    },
                    &twin.colour.texture,
                    &[value; 4],
                    &[],
                );
            }
        };
        let is = |name: &str, value: &str| std::env::var(name).is_ok_and(|v| v.trim() == value);
        let copies = !is("TWIN_COPIES", "0");
        let frames = !is("TWIN_FRAMES", "0");
        let mut wrote: Vec<Option<u16>> = vec![None; maps.len()];
        let mut wrong = 0;
        let mut next = 0usize;
        let halves = std::env::var("TWIN_HALVES").unwrap_or_else(|_| "sg".into());
        for half in halves.trim().chars() {
            // Both in one part, with the load queues kept.
            let both = half == 'm';
            let goes = both || half == 'g';
            if is(if goes { "TWIN_GO" } else { "TWIN_STAY" }, "0") {
                continue;
            }
            let stop = AtomicBool::new(false);
            let sent_before = [BROUGHT.load(Relaxed), SENT.load(Relaxed)];
            let (rounds, lists) = std::thread::scope(|s| {
                let [bound, cpu] = &heaps;
                let stop = &stop;
                let loads = [("compute", D3D12_COMMAND_LIST_TYPE_DIRECT, n), ("graphics", D3D12_COMMAND_LIST_TYPE_COMPUTE, n + 2)]
                    .into_iter()
                    .filter(|(other, ..)| !is("TWIN_LOADS", "none") && !is("TWIN_LOADS", other))
                    .map(|(_, kind, at)| s.spawn(move || load(host, kind, [bound, cpu], at, stop)))
                    .collect::<Vec<_>>();
                let start = Instant::now();
                let mut rounds = 0u32;
                // SAFETY: a plain query.
                while start.elapsed().as_secs() < seconds * (1 + u64::from(both)) && unsafe { d.GetDeviceRemovedReason() }.is_ok() {
                    let value = (rounds % 200 + 1) as f32 / 256.0;
                    let list = host.new_list().unwrap();
                    let some: Vec<usize> = (0..AT_ONCE).map(|k| (next + k * 7) % maps.len()).collect();
                    next += 5;
                    for &i in &some {
                        if copies {
                            entry(&list, raw(i), if wrote[i].is_some() { READ } else { COMMON }, WRITE);
                        }
                        clear(&list, i, value);
                        if copies {
                            entry(&list, raw(i), WRITE, READ);
                            wrote[i] = Some((value * 65535.0).round() as u16);
                        }
                    }
                    list.close();
                    host.execute(&[&list]);
                    drop(list);
                    if goes && (!both || start.elapsed().as_secs() >= seconds) {
                        go(d, later(), Duration::ZERO, crate::host::finished());
                    }
                    rounds += 1;
                    if frames && rounds % 8 == 0 {
                        crate::queue::a_frame_for_test();
                    }
                    if rounds.is_power_of_two() {
                        eprintln!("  going {goes}, round {rounds}, {:.2} s", start.elapsed().as_secs_f64());
                    }
                    if rounds % 32 == 0 {
                        // One of long ago, its twin away and back since.
                        let i = (next + maps.len() / 2) % maps.len();
                        if let Some(value) = wrote[i] {
                            wrong += u32::from(read(host, &maps[i]) != value);
                        }
                    }
                }
                eprintln!("  going {goes}: ended at round {rounds}, {:.2} s", start.elapsed().as_secs_f64());
                stop.store(true, Relaxed);
                (rounds, loads.into_iter().map(|l| l.join().unwrap()).collect::<Vec<_>>())
            });
            let [brought, sent] = [BROUGHT.load(Relaxed) - sent_before[0], SENT.load(Relaxed) - sent_before[1]];
            // SAFETY: a plain query.
            let card = unsafe { d.GetDeviceRemovedReason() };
            eprintln!(
                "going {goes}: {rounds} submissions, {brought} twins brought in and {sent} sent away beside {lists:?} lists; the card: {card:?}, {wrong} wrong"
            );
            if let Some(line) = line() {
                eprintln!("  {line}");
            }
            assert!(card.is_ok(), "{}", host.removal_data(&[]));
        }
        // (With late copies the depth textures get theirs at the title's next use, which this read is not.)
        assert!(wrong == 0 || is("LARP_TWIN_LATE", "1"));
        let said = said(host);
        assert!(said.as_ref().is_none_or(Vec::is_empty), "{:?}", said.map(|s| s.into_iter().take(6).collect::<Vec<_>>()));
    }

    /// The sizes of the title's shadow maps, as counted in play, and what their twins take of the
    /// card: the system's count, the time to bring one in, and to send eight away.
    #[test]
    #[ignore = "a test of the card and its driver; run alone"]
    fn what_the_twins_of_the_shadow_maps_cost() {
        let host = crate::host::host().expect("a host device");
        let mb = |b: u64| b >> 20;
        let used = || {
            host.video_memory_groups()
                .map_or([0, 0], |[own, shared]| [mb(own[1]), mb(shared[1])])
        };
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let start = [used(), commit()];
        let mut of: Vec<(ID3D12Resource, u64)> = Vec::new();
        let making = Instant::now();
        for (width, height, slices, count) in MAPS {
            let mut desc = desc(width, height, slices);
            desc.Flags = D3D12_RESOURCE_FLAGS(UNORDERED);
            for _ in 0..count {
                let mut made: Option<ID3D12Resource> = None;
                // SAFETY: plain creation and a plain query.
                unsafe {
                    host.device
                        .CreateCommittedResource(
                            &heap,
                            D3D12_HEAP_FLAG_CREATE_NOT_RESIDENT,
                            &desc,
                            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                            None,
                            &mut made,
                        )
                        .unwrap();
                    of.push((
                        made.unwrap(),
                        host.device
                            .GetResourceAllocationInfo(0, &[desc])
                            .SizeInBytes,
                    ));
                }
            }
        }
        let made = making.elapsed();
        let bytes: u64 = of.iter().map(|(_, b)| b).sum();
        eprintln!(
            "{} twins, {} MB, made in {made:?}; card and shared, commit of the PC and ours, MB: {start:?}, made {:?}",
            of.len(),
            mb(bytes),
            [used(), commit()]
        );
        let pages: Vec<_> = of.iter().map(|(t, _)| pageable(t)).collect();
        for round in 0..3 {
            let mut each: Vec<u128> = Vec::new();
            for page in pages.chunks(1) {
                let start = Instant::now();
                // SAFETY: a live object, away.
                unsafe { host.device.MakeResident(page) }.unwrap();
                each.push(start.elapsed().as_micros());
            }
            let all: u128 = each.iter().sum();
            each.sort_unstable();
            eprintln!(
                "round {round}: brought in one by one, us: median {}, p95 {}, most {}, all {all}; {:?}",
                each[each.len() / 2],
                each[each.len() * 95 / 100],
                each[each.len() - 1],
                [used(), commit()]
            );
            let mut away: Vec<u128> = Vec::new();
            for pages in pages.chunks(AT_ONCE) {
                let start = Instant::now();
                // SAFETY: live objects no list names.
                unsafe { host.device.Evict(pages) }.unwrap();
                away.push(start.elapsed().as_micros());
            }
            away.sort_unstable();
            eprintln!(
                "round {round}: sent away {AT_ONCE} at a time, us: median {}, most {}; {:?}",
                away[away.len() / 2],
                away[away.len() - 1],
                [used(), commit()]
            );
            std::thread::sleep(Duration::from_millis(500));
        }
        let now = used();
        assert!(now[0] <= start[0][0] + 16, "{now:?} against {start:?}");
    }

    /// MB of commit of the PC and of this process.
    fn commit() -> [u64; 2] {
        use windows_sys::Win32::System::ProcessStatus::*;
        // SAFETY: plain structures the calls fill in.
        unsafe {
            let mut p: PERFORMANCE_INFORMATION = std::mem::zeroed();
            GetPerformanceInfo(&mut p, size_of_val(&p) as u32);
            let mut m: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
            GetProcessMemoryInfo(
                windows_sys::Win32::System::Threading::GetCurrentProcess(),
                (&raw mut m).cast(),
                size_of_val(&m) as u32,
            );
            [
                (p.CommitTotal * p.PageSize >> 20) as u64,
                (m.PrivateUsage >> 20) as u64,
            ]
        }
    }
}
