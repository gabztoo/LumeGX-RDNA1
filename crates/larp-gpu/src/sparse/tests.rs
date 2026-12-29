use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIAdapter1, IDXGIFactory4};

use super::*;
use crate::amdgen::AmdGen;

#[test]
fn zeros_are_for_amd_cards_from_the_rx_6000_on() {
    for (generation, on) in [
        (Some(AmdGen::Rdna1), false),
        (Some(AmdGen::Rdna2), true),
        (Some(AmdGen::Rdna3), true),
        (Some(AmdGen::Rdna4), true),
        (None, true),
    ] {
        assert_eq!(zeros_wanted(None, true, generation), on);
        assert_eq!(zeros_wanted(Some("auto"), true, generation), on);
        assert!(zeros_wanted(Some(" 1 "), true, generation) && !zeros_wanted(Some("0"), true, generation));
    }
    assert!(!zeros_wanted(None, false, None) && zeros_wanted(Some("1"), false, None));
}

#[test]
fn a_chunk_is_marked_once() {
    let marks = Marks::new(65);
    assert!(!marks.has(64) && marks.set(64) && marks.has(64) && !marks.set(64) && !marks.has(0));
    // (None at all where tiles without memory are NULL.)
    let none = Marks::new(0);
    assert!(!none.set(0) && !none.has(0));
}

#[test]
fn ray_tracings_memory_stays_on_amd_cards_with_ray_queries_alone() {
    use crate::caps::Switch;
    for (amd, queries) in [(false, false), (false, true), (true, false)] {
        assert!([Switch::Auto, Switch::On, Switch::Off].iter().all(|&s| !rays_stay(s, amd, queries)));
    }
    assert_eq!([Switch::Auto, Switch::On, Switch::Off].map(|s| rays_stay(s, true, true)), [RAYS_STAY, true, false]);
}

#[test]
fn only_ray_tracings_chunks_are_kept_and_not_on_a_short_card() {
    let classes = [Class::Positions, Class::Structures, Class::Geometry];
    let (off, on) = (Rays::default(), Rays { stay: true, ..Default::default() });
    assert_eq!(classes.map(|c| off.keeps(c)), [false; 3]);
    assert_eq!(classes.map(|c| on.keeps(c)), [true, true, false]);
    assert_eq!(classes.map(|c| Rays { short: true, ..on }.keeps(c)), [false; 3]);
}

#[test]
fn an_ended_buffers_chunks_wait_for_its_submissions_and_a_while() {
    let end = End { after: 10, at: 50, frame: 0 };
    let may = |finished, short, now| Rays { stay: true, short, finished }.may_end(Class::Structures, &end, now);
    assert!(!may(9, false, 50 + ENDED_US) && !may(9, true, 50 + ENDED_US), "a submission started before its end runs");
    assert!(!may(10, false, 49 + ENDED_US) && may(10, false, 50 + ENDED_US));
    assert!(may(10, true, 50), "no while on a short card");
    // As ever: the streamed geometry's, and all without the switch.
    assert!(Rays { stay: true, ..Default::default() }.may_end(Class::Geometry, &end, 50));
    assert!(Rays::default().may_end(Class::Structures, &end, 50));
}

#[test]
fn the_last_buffers_gone_are_remembered() {
    let mut gone = VecDeque::new();
    for i in 0..3u64 {
        // (The same addresses again: the latest is told.)
        gone.push_back(Gone { gpu: 0x1000_0000, width: 0x10_0000, class: Class::Structures, ended: 10 * i, left: 10 * i + 3 });
    }
    let r = Registry {
        buffers: BTreeMap::new(),
        next: 0,
        to_map: BTreeSet::new(),
        idle: VecDeque::new(),
        dead: Vec::new(),
        kept: BTreeSet::new(),
        moved: Vec::new(),
        late: Vec::new(),
        gone,
        fresh: Vec::new(),
        marked: Vec::new(),
    };
    assert!(r.had(0xfff_ffff).is_none() && r.had(0x1010_0000).is_none());
    let g = r.had(0x100f_f000).unwrap();
    let line = had_line(g, 0x100f_f000, 30);
    assert_eq!(
        line,
        "; the address was in a reserved buffer of ray tracing's structures of 1024 KB, byte 0xff000, which ended 10 frames ago and had \
         its memory taken out 7 frames ago"
    );
}

#[test]
fn the_memory_line_tells_what_is_kept() {
    assert_eq!(kept_line([0; 2], 0, 0), "");
    let line = kept_line([4 << 20, 12 << 20], 40 << 20, 8 << 20);
    assert!(line.contains("16 MB (structures 12, positions 4), at most 40, given back for a short card 8 since"), "{line}");
}

const CHUNK: u64 = 4 << 20;
const WIDTH: u64 = 64 << 20;

/// A buffer of the pieces' with its registry apart from the layer's, on `device`, mapped by [`plan`] and [`update`] as
/// [`send`] does it.
struct Bench {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    turn: u64,
    r: Registry,
    buffer: ID3D12Resource,
    marks: Arc<Marks>,
    /// What [`plan`] goes by for a buffer of ray tracing's.
    rays: Rays,
    /// Its chunks' bytes, and whose heaps they are cut from.
    chunk: u64,
    kind: crate::heaps::Kind,
    /// Over the heap of the tiles of zeros.
    over: ID3D12Resource,
    up: ID3D12Resource,
    up_at: *mut u32,
    out: ID3D12Resource,
    back: ID3D12Resource,
    views: ID3D12DescriptorHeap,
}

fn desc(bytes: u64, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    }
}

impl Bench {
    fn new(device: ID3D12Device, zeros: bool) -> Bench {
        Bench::of(device, zeros, CHUNK, crate::heaps::Kind::Card)
    }

    fn of(device: ID3D12Device, zeros: bool, chunk: u64, kind: crate::heaps::Kind) -> Bench {
        // SAFETY: plain creations.
        unsafe {
            let own = |kind, bytes, flags, state| {
                let mut made: Option<ID3D12Resource> = None;
                let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
                device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc(bytes, flags), state, None, &mut made).unwrap();
                made.unwrap()
            };
            let uav = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
            let up = own(D3D12_HEAP_TYPE_UPLOAD, TILE, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ);
            let out = own(D3D12_HEAP_TYPE_DEFAULT, 4096, uav, D3D12_RESOURCE_STATE_COMMON);
            let back = own(D3D12_HEAP_TYPE_READBACK, 4096, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
            let mut at = std::ptr::null_mut();
            up.Map(0, None, Some(&mut at)).unwrap();
            let mut made: Option<ID3D12Resource> = None;
            device.CreateReservedResource(&desc(WIDTH, uav), D3D12_RESOURCE_STATE_COMMON, None, &mut made).unwrap();
            let buffer = made.unwrap();
            let heap = make_zero_heap(&device, ZERO_TILES * TILE).unwrap();
            let mut made: Option<ID3D12Resource> = None;
            device.CreatePlacedResource(&heap, 0, &desc(ZERO_TILES * TILE, uav), D3D12_RESOURCE_STATE_COMMON, None, &mut made).unwrap();
            let marks = Arc::new(Marks::new(WIDTH / chunk));
            let entry = Entry {
                resource: buffer.clone(),
                chunk,
                width: WIDTH,
                class: Class::Geometry,
                chunks: BTreeMap::new(),
                dead: false,
                gpu: buffer.GetGPUVirtualAddress(),
                marks: marks.clone(),
                zeros: zeros.then_some(heap),
                run: None,
            };
            let r = Registry {
                buffers: BTreeMap::from([(0, entry)]),
                next: 1,
                to_map: BTreeSet::new(),
                idle: VecDeque::new(),
                dead: Vec::new(),
                kept: BTreeSet::new(),
                moved: Vec::new(),
                late: Vec::new(),
                gone: VecDeque::new(),
                fresh: vec![0],
                marked: Vec::new(),
            };
            let views: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 1,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    ..Default::default()
                })
                .unwrap();
            let srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV { NumElements: (WIDTH / 4) as u32, Flags: D3D12_BUFFER_SRV_FLAG_RAW, ..Default::default() },
                },
            };
            device.CreateShaderResourceView(&buffer, Some(&srv), views.GetCPUDescriptorHandleForHeapStart());
            Bench {
                queue: device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).unwrap(),
                fence: device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap(),
                turn: 0,
                r,
                buffer,
                marks,
                rays: Rays::default(),
                chunk,
                kind,
                over: made.unwrap(),
                up,
                up_at: at.cast(),
                out,
                back,
                views,
                device,
            }
        }
    }

    /// The registry's work at `now`, on the queue.
    fn send(&mut self, now: u64) {
        let mut plan = plan(&mut self.r, now, IDLE_US, self.rays);
        for ops in [&mut plan.fresh, &mut plan.unmaps, &mut plan.maps] {
            update(&self.queue, ops);
        }
        self.run(|_| ());
    }

    fn run(&mut self, record: impl FnOnce(&ID3D12GraphicsCommandList)) {
        // SAFETY: one list at a time, waited for before anything it names goes.
        unsafe {
            let pool: ID3D12CommandAllocator = self.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList = self.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &pool, None).unwrap();
            record(&list);
            list.Close().unwrap();
            self.queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            self.turn += 1;
            self.queue.Signal(&self.fence, self.turn).unwrap();
            while self.fence.GetCompletedValue() < self.turn {
                std::thread::yield_now();
            }
            if let Err(e) = self.device.GetDeviceRemovedReason() {
                panic!("THE CARD WAS LOST (the line above says at which read): {e}");
            }
        }
    }

    /// A tile of `value` goes to byte `at` of `to`.
    fn fill(&mut self, to: &ID3D12Resource, at: u64, value: u32) {
        let up = self.up.clone();
        // SAFETY: the upload buffer's mapping; no list runs.
        unsafe { std::slice::from_raw_parts_mut(self.up_at, TILE as usize / 4) }.fill(value);
        // SAFETY: live buffers and ranges inside them.
        self.run(|l| unsafe { l.CopyBufferRegion(to, at, &up, 0, TILE) });
    }

    /// The four words at byte `at` as a copy reads them.
    fn copied(&mut self, at: u64) -> [u32; 4] {
        let (from, back) = (self.buffer.clone(), self.back.clone());
        // SAFETY: as above.
        self.run(|l| unsafe { l.CopyBufferRegion(&back, 0, &from, at, 16) });
        self.words()
    }

    fn words(&self) -> [u32; 4] {
        let mut at = std::ptr::null_mut();
        // SAFETY: a mapping of 4096 bytes; the copy into it has run.
        unsafe {
            self.back.Map(0, None, Some(&mut at)).unwrap();
            let words = at.cast::<[u32; 4]>().read_volatile();
            self.back.Unmap(0, None);
            words
        }
    }

    /// The four words at byte `at` as a form of `crate::nulltiles`' program reads them.
    fn read(&mut self, form: usize, at: u64) -> [u32; 4] {
        let code = crate::nulltiles::dxil(form);
        let (views, out, back, buffer) = (self.views.clone(), self.out.clone(), self.back.clone(), self.buffer.clone());
        // SAFETY: the program, its root signature and what it names live until the list has run.
        unsafe {
            let root: ID3D12RootSignature = self.device.CreateRootSignature(0, &code).unwrap();
            let pso = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            };
            let state: ID3D12PipelineState = self.device.CreateComputePipelineState(&pso).unwrap();
            self.run(|l| {
                l.SetDescriptorHeaps(&[Some(views)]);
                l.SetComputeRootSignature(&root);
                l.SetPipelineState(&state);
                let words = [at as u32, 0, 0, 0, 0, 0];
                l.SetComputeRoot32BitConstants(0, 6, words.as_ptr().cast(), 0);
                l.SetComputeRootShaderResourceView(1, buffer.GetGPUVirtualAddress());
                l.SetComputeRootUnorderedAccessView(2, out.GetGPUVirtualAddress());
                l.Dispatch(1, 1, 1);
                l.ResourceBarrier(&[crate::host::transition(&out, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                l.CopyBufferRegion(&back, 0, &out, 0, 4096);
            });
        }
        self.words()
    }

    /// Chunk `c` takes memory, as [`Sparse::span`] does it.
    fn take(&mut self, c: u32) {
        let tiles = crate::heaps::tiles(&self.device, self.kind, crate::hostmem::Pool::Geometry, self.chunk).unwrap();
        self.r.buffers.get_mut(&0).unwrap().chunks.insert(c, Chunk { users: 1, tiles, mapped: false, moved: false, idle_at: None });
        self.r.to_map.insert((0, c));
    }

    /// Its last user goes at `now`, as [`release`] does it.
    fn leave(&mut self, c: u32, now: u64) {
        let k = self.r.buffers.get_mut(&0).unwrap().chunks.get_mut(&c).unwrap();
        (k.users, k.idle_at) = (0, Some(now));
        self.r.idle.push_back((now, 0, c));
    }
}

#[test]
#[ignore = "the software device; run alone, as it takes from the layer's heaps"]
fn places_without_memory_show_the_tile_they_should() {
    crate::softdevice::layer();
    // SAFETY: plain creations.
    let device = unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
        let adapter: IDXGIAdapter = factory.EnumWarpAdapter().unwrap();
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).unwrap();
        device.unwrap()
    };
    let mut b = Bench::new(device.clone(), true);
    let (buffer, over) = (b.buffer.clone(), b.over.clone());
    // Made as zeros, before anything is written to the heap; then with a pattern in each tile, to tell them apart.
    b.send(0);
    assert_eq!([0, 5 * CHUNK + 4096, WIDTH - 16].map(|at| b.copied(at)), [[0; 4]; 3]);
    b.fill(&over, 0, 0xaaaa_0000);
    b.fill(&over, TILE, 0xbbbb_0000);
    // The last tile of each chunk too: one tile for them all.
    assert!((0..WIDTH / TILE).step_by(37).chain([WIDTH / TILE - 1]).all(|t| b.copied(t * TILE) == [0xaaaa_0000; 4]));
    // A chunk with memory shows that, its neighbours the tile; let go, not before its time, it shows the tile again.
    b.take(5);
    b.send(1);
    b.fill(&buffer, 5 * CHUNK, 0x600d_600d);
    assert_eq!([4, 5, 6].map(|c| b.copied(c * CHUNK)[0]), [0xaaaa_0000, 0x600d_600d, 0xaaaa_0000]);
    b.leave(5, 10);
    b.send(10 + IDLE_US - 1);
    assert_eq!(b.copied(5 * CHUNK), [0x600d_600d; 4]);
    b.send(10 + IDLE_US);
    assert_eq!(b.copied(5 * CHUNK), [0xaaaa_0000; 4]);
    // Declared written: the other tile, at once for one without memory, after its memory for one with it.
    b.take(7);
    b.send(20);
    for c in [3, 7] {
        assert!(b.marks.set(c));
        b.r.marked.push((0, c));
    }
    b.fill(&buffer, 7 * CHUNK, 0x7777_7777);
    b.send(30);
    assert_eq!([2, 3, 4, 7].map(|c| b.copied(c * CHUNK)[0]), [0xaaaa_0000, 0xbbbb_0000, 0xaaaa_0000, 0x7777_7777]);
    b.leave(7, 40);
    b.send(40 + IDLE_US);
    assert_eq!(b.copied(7 * CHUNK), [0xbbbb_0000; 4]);
    // What a late write does: to the other tile alone.
    b.fill(&buffer, 3 * CHUNK, 0x0bad_0bad);
    assert_eq!([2, 3, 7].map(|c| b.copied(c * CHUNK)[0]), [0xaaaa_0000, 0x0bad_0bad, 0x0bad_0bad]);
    // The look at the tiles: says each that changed, once.
    let heap = b.r.buffers[&0].zeros.clone().unwrap();
    let mut w = super::watch::Watch::new(&device, &heap).unwrap();
    let start = std::time::Instant::now();
    let mut look = |after: u64| {
        w.look(start + std::time::Duration::from_secs(after)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(100));
        w.look(start + std::time::Duration::from_secs(after)).unwrap()
    };
    b.fill(&over, 0, 0);
    assert_eq!(look(0), [(1, 0, [0x0bad_0bad; 4])]);
    assert_eq!(look(60), []);
    b.fill(&over, 2 * TILE, 5);
    assert_eq!(look(119), []);
    assert_eq!(look(120), [(2, 0, [5; 4])]);
    // Without the tiles: nothing, as before.
    let mut b = Bench::new(device.clone(), false);
    b.send(0);
    assert_eq!(b.copied(5 * CHUNK), [0; 4]);
    assert_eq!(crate::softdevice::said(&device), [""; 0]);
}

/// A chunk of the structures' stays mapped past its time, through another use too, and goes when the card is short; an ended
/// buffer's chunks go once its submissions have finished.
#[test]
#[ignore = "the software device; run alone, as it takes from the layer's heaps"]
fn ray_tracings_chunks_stay_until_the_card_is_short() {
    crate::softdevice::layer();
    // SAFETY: plain creations.
    let device = unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
        let adapter: IDXGIAdapter = factory.EnumWarpAdapter().unwrap();
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).unwrap();
        device.unwrap()
    };
    let mut b = Bench::new(device.clone(), false);
    b.r.buffers.get_mut(&0).unwrap().class = Class::Structures;
    b.rays.stay = true;
    let buffer = b.buffer.clone();
    b.take(5);
    b.take(6);
    b.send(1);
    b.fill(&buffer, 5 * CHUNK, 0x5555_5555);
    b.fill(&buffer, 6 * CHUNK, 0x6666_6666);
    b.leave(5, 10);
    b.leave(6, 10);
    b.send(10 + IDLE_US);
    assert_eq!([5, 6].map(|c| b.copied(c * CHUNK)[0]), [0x5555_5555, 0x6666_6666]);
    assert_eq!(b.r.kept_bytes(), [0, 2 * CHUNK]);
    // Used again: not among the kept, whatever the card says.
    let k = b.r.buffers.get_mut(&0).unwrap().chunks.get_mut(&5).unwrap();
    (k.users, k.idle_at) = (1, None);
    assert_eq!(b.r.kept_bytes(), [0, CHUNK]);
    b.rays.short = true;
    b.send(20 + IDLE_US);
    assert_eq!([5, 6].map(|c| b.copied(c * CHUNK)[0]), [0x5555_5555, 0]);
    // Idle again on the short card: after its time, as ever.
    b.leave(5, 30 + IDLE_US);
    b.send(29 + 2 * IDLE_US);
    assert_eq!(b.copied(5 * CHUNK)[0], 0x5555_5555);
    b.send(30 + 2 * IDLE_US);
    assert_eq!(b.copied(5 * CHUNK)[0], 0);
    // Its end.
    b.rays = Rays { stay: true, short: false, finished: 6 };
    b.take(7);
    b.send(40 + 2 * IDLE_US);
    b.r.buffers.get_mut(&0).unwrap().dead = true;
    b.r.dead.push((0, End { after: 7, at: 0, frame: 0 }));
    b.send(50 + 2 * IDLE_US);
    assert!(b.r.buffers.contains_key(&0) && b.r.gone.is_empty());
    b.rays.finished = 7;
    b.send(60 + 2 * IDLE_US);
    assert!(b.r.buffers.is_empty() && b.r.dead.is_empty() && b.r.gone.len() == 1);
    assert_eq!(crate::softdevice::said(&device), [""; 0]);
}

/// On a short card the kept chunks go some at a time. One that no heap has memory for gets a kept one's, in one send with that
/// one's unmapping; and if its taker goes before that, the piece goes back only behind it.
#[test]
#[ignore = "the software device; run alone, as it takes from the layer's heaps"]
fn kept_memory_goes_a_few_chunks_at_a_time_or_to_who_needs_it() {
    crate::softdevice::layer();
    // SAFETY: plain creations.
    let device = unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
        let adapter: IDXGIAdapter = factory.EnumWarpAdapter().unwrap();
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).unwrap();
        device.unwrap()
    };
    let mut b = Bench::new(device.clone(), false);
    b.r.buffers.get_mut(&0).unwrap().class = Class::Structures;
    b.rays.stay = true;
    let buffer = b.buffer.clone();
    let most = AT_ONCE as u32 + 3;
    (0..most).for_each(|c| b.take(c));
    b.send(1);
    (0..most).for_each(|c| b.fill(&buffer, u64::from(c) * CHUNK, 0x1000 + c));
    (0..most).for_each(|c| b.leave(c, 10));
    b.send(10 + IDLE_US);
    assert_eq!(b.r.kept.len(), most as usize);
    // Not another class's or size's.
    assert!(b.r.take_kept(Class::Positions, CHUNK).is_none() && b.r.take_kept(Class::Structures, TILE).is_none());
    // The first kept one's memory at another place: what is there stays, the old place is empty.
    let tiles = b.r.take_kept(Class::Structures, CHUNK).unwrap();
    let chunk = Chunk { users: 1, tiles, mapped: false, moved: true, idle_at: None };
    b.r.buffers.get_mut(&0).unwrap().chunks.insert(15, chunk);
    b.r.to_map.insert((0, 15));
    b.send(20 + IDLE_US);
    assert_eq!([0, 1, 15].map(|c| b.copied(c * CHUNK)[0]), [0, 0x1001, 0x1000]);
    // Taken and let go before a send: the piece waits for the unmapping, and nothing is mapped.
    let tiles = b.r.take_kept(Class::Structures, CHUNK).unwrap();
    let chunk = Chunk { users: 1, tiles, mapped: false, moved: true, idle_at: None };
    b.r.buffers.get_mut(&0).unwrap().chunks.insert(14, chunk);
    b.r.to_map.insert((0, 14));
    release(&mut b.r, 0, 14, 14);
    assert_eq!((b.r.late.len(), b.r.moved.len(), b.r.to_map.len()), (1, 1, 0));
    let plan = plan(&mut b.r, 30 + IDLE_US, IDLE_US, b.rays);
    assert_eq!((plan.unmaps.len(), plan.maps.len(), plan.back.len()), (1, 0, 1));
    let mut plan = plan;
    update(&b.queue, &mut plan.unmaps);
    b.run(|_| ());
    drop(plan);
    assert_eq!([1, 14].map(|c| b.copied(c * CHUNK)[0]), [0, 0]);
    // The card is short: as many as may at once, then the rest.
    b.rays.short = true;
    let left = |b: &Bench| b.r.buffers[&0].chunks.len();
    assert_eq!((left(&b), b.r.kept.len()), (AT_ONCE + 2, AT_ONCE + 1));
    b.send(40 + IDLE_US);
    assert_eq!((left(&b), b.r.kept.len()), (2, 1));
    b.send(50 + IDLE_US);
    assert_eq!((left(&b), b.r.kept.len()), (1, 0));
    assert_eq!([2, 15].map(|c| b.copied(c * CHUNK)[0]), [0, 0x1000]);
    assert_eq!(crate::softdevice::said(&device), [""; 0]);
}

/// Chunks of streamed models get memory from heaps of the models' own (`LARP_MODEL_HEAPS`), are written, read by a copy and
/// by a program, let go and unmapped; the heap goes back to the system at once, no spare and no rest; and all again. Harder
/// than play, where one rests. `LARP_MODEL_HEAPS_ROUNDS`: how often (10,000). `LARP_WARP`: on the software device.
/// Reads of places without memory are of the kind each lane has its own address for, which no card was lost by.
#[test]
#[ignore = "a check of the card and its driver: LARP_D3D12_DEBUG=1; run alone"]
fn models_memory_comes_and_goes_with_its_heap() {
    use crate::heaps::{Kind, let_model_heaps_go};
    crate::softdevice::layer();
    let device = if std::env::var_os("LARP_WARP").is_some() {
        // SAFETY: plain creations.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
            let adapter: IDXGIAdapter = factory.EnumWarpAdapter().unwrap();
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).unwrap();
            device.unwrap()
        }
    } else {
        crate::softdevice::card()
    };
    let rounds: u32 = std::env::var("LARP_MODEL_HEAPS_ROUNDS").map_or(10_000, |v| v.trim().parse().unwrap());
    const VECTOR: usize = 0;
    for (chunk, rounds) in [(2 << 20, rounds), (1 << 20, rounds / 4), (4 << 20, rounds / 4)] {
        let mut b = Bench::of(device.clone(), true, chunk, Kind::Models);
        let buffer = b.buffer.clone();
        b.send(0);
        let started = std::time::Instant::now();
        let all = (WIDTH / chunk) as u32;
        for round in 0..rounds {
            let now = u64::from(round + 1) * 2 * IDLE_US;
            // Three chunks, elsewhere each round; none of them twice.
            let chunks = [0, 1, 2].map(|k| (round * 5 + k * (all / 3)) % all);
            chunks.iter().for_each(|&c| b.take(c));
            b.send(now);
            for (k, &c) in chunks.iter().enumerate() {
                // At its start and at its end, which nothing but this chunk's memory may hold.
                b.fill(&buffer, u64::from(c) * chunk, round * 8 + k as u32 + 1);
                b.fill(&buffer, u64::from(c + 1) * chunk - TILE, !(round * 8 + k as u32));
            }
            for (k, &c) in chunks.iter().enumerate() {
                let (at, last) = (u64::from(c) * chunk, u64::from(c + 1) * chunk - TILE);
                assert_eq!([b.copied(at), b.copied(last)], [[round * 8 + k as u32 + 1; 4], [!(round * 8 + k as u32); 4]], "round {round}");
            }
            if round % 16 == 0 {
                assert_eq!(b.read(VECTOR, u64::from(chunks[1]) * chunk), [round * 8 + 2; 4], "round {round}");
            }
            chunks.iter().for_each(|&c| b.leave(c, now));
            // Unmapped, that has run ([`Bench::send`] waits), and what the plan gave back went; so do the heaps.
            b.send(now + IDLE_US);
            let_model_heaps_go();
            assert_eq!(b.copied(u64::from(chunks[0]) * chunk), [0; 4], "round {round}: no memory shows zeros");
            if round % 16 == 0 {
                assert_eq!(b.read(VECTOR, u64::from(chunks[2]) * chunk), [0; 4], "round {round}");
            }
        }
        println!("chunks of {} KB: {rounds} rounds of 3 in {:.1} s; {}", chunk >> 10, started.elapsed().as_secs_f32(), crate::heaps::line());
        assert_eq!(crate::softdevice::said(&device), [""; 0]);
    }
}

/// The one read that lost an RX 9000 card, of places that show zeros: `LARP_ZERO_TILE_CARD=1`, on the AMD card alone.
#[test]
#[ignore = "a test of the card and its driver: may lose the device"]
fn one_address_for_all_lanes_reads_zeros_on_the_card() {
    assert!(std::env::var("LARP_ZERO_TILE_CARD").is_ok_and(|v| v == "1"), "LARP_ZERO_TILE_CARD=1 where the card may be lost");
    let warp = std::env::var_os("LARP_NULL_TILES_WARP").is_some();
    // SAFETY: plain creations and queries.
    let device = unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
        let adapter: IDXGIAdapter1 = if warp {
            factory.EnumWarpAdapter().unwrap()
        } else {
            (0..).map_while(|i| factory.EnumAdapters1(i).ok()).find(|a| a.GetDesc1().is_ok_and(|d| d.VendorId == 0x1002)).expect("an AMD card")
        };
        let said = adapter.GetDesc1().unwrap();
        println!("{} {:#x}:{:#x}", String::from_utf16_lossy(&said.Description).trim_end_matches('\0'), said.VendorId, said.DeviceId);
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).unwrap();
        device.unwrap()
    };
    const VECTOR: usize = 0;
    const SCALAR: usize = 2;
    let mut b = Bench::new(device, true);
    let (buffer, over) = (b.buffer.clone(), b.over.clone());
    let mut look = |b: &mut Bench, what: &str, form: usize, at: u64, want: u32| {
        println!("{what}");
        let words = b.read(form, at);
        println!("    {words:x?}");
        assert_eq!(words, [want; 4], "{what}");
    };
    b.send(0);
    b.fill(&over, 0, 0x7e57_7e57);
    look(&mut b, "each lane's address, never with memory, a pattern in the shared tile", VECTOR, 8 * CHUNK, 0x7e57_7e57);
    b.take(12);
    b.send(1);
    b.fill(&buffer, 12 * CHUNK, 0x600d_600d);
    look(&mut b, "each lane's address, with memory", VECTOR, 12 * CHUNK, 0x600d_600d);
    b.leave(12, 2);
    b.send(2 + IDLE_US);
    look(&mut b, "each lane's address, its memory taken away, the pattern", VECTOR, 12 * CHUNK, 0x7e57_7e57);
    b.fill(&over, 0, 0);
    look(&mut b, "each lane's address, never with memory, zeros in the shared tile", VECTOR, 8 * CHUNK, 0);
    look(&mut b, "ONE ADDRESS FOR ALL, never with memory", SCALAR, 8 * CHUNK, 0);
    look(&mut b, "ONE ADDRESS FOR ALL, its memory taken away", SCALAR, 12 * CHUNK, 0);
    println!("the card stayed");
}

/// A wide buffer is made to show zeros by runs of the wide heap from its first tile on, each tile once, the last
/// run cut at the buffer's end; without that heap by the one tile, in one range.
#[test]
fn a_wide_buffer_shows_zeros_by_runs() {
    let Some(host) = crate::host::host() else { return };
    let mut b = Bench::new(host.device.clone(), true);
    let e = b.r.buffers.get_mut(&0).unwrap();
    assert!(matches!(e.without_all()[..], [Op { tile: 0, to: To::Zeros(..), .. }]));
    let each = (ZERO_RUN / TILE) as u32;
    e.width = 5 * ZERO_RUN / 2;
    e.run = Some(make_zero_heap(&host.device, ZERO_RUN).unwrap());
    let ops = e.without_all();
    let ranges: Vec<(u32, u32)> = ops.iter().map(|o| (o.tile, o.tiles)).collect();
    assert_eq!(ranges, [(0, each), (each, each), (2 * each, each / 2)]);
    assert!(ops.iter().all(|o| matches!(o.to, To::Memory(_, 0))));
}
