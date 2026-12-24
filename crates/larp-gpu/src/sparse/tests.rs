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
            let heap = make_zero_heap(&device).unwrap();
            let mut made: Option<ID3D12Resource> = None;
            device.CreatePlacedResource(&heap, 0, &desc(ZERO_TILES * TILE, uav), D3D12_RESOURCE_STATE_COMMON, None, &mut made).unwrap();
            let marks = Arc::new(Marks::new(WIDTH / CHUNK));
            let entry = Entry {
                resource: buffer.clone(),
                chunk: CHUNK,
                width: WIDTH,
                class: Class::Geometry,
                chunks: BTreeMap::new(),
                dead: false,
                gpu: buffer.GetGPUVirtualAddress(),
                marks: marks.clone(),
                zeros: zeros.then_some(heap),
            };
            let r = Registry {
                buffers: BTreeMap::from([(0, entry)]),
                next: 1,
                to_map: BTreeSet::new(),
                idle: VecDeque::new(),
                dead: Vec::new(),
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
        let mut plan = plan(&mut self.r, now, IDLE_US);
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
        let tiles = crate::heaps::tiles(&self.device, crate::heaps::Kind::Card, crate::hostmem::Pool::Geometry, CHUNK).unwrap();
        self.r.buffers.get_mut(&0).unwrap().chunks.insert(c, Chunk { users: 1, tiles, mapped: false, idle_at: None });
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
    let mut b = Bench::new(device, false);
    b.send(0);
    assert_eq!(b.copied(5 * CHUNK), [0; 4]);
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
