//! Which part of evicting a depth texture's twin a card is lost at, in plain D3D12: textures, flags, layouts,
//! barriers and copies as the twins' (`crate::twinaway`), but no list, title object or twin of the layer's
//! (only its device). One way a process, as a lost card ends the device: `EVICT_WAY` ([`way`]),
//! `EVICT_SECONDS` (25). With `LARP_D3D12_DRED=1` a loss says where.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

const TEXTURES: usize = 312;
const AT_ONCE: usize = 8;
const RING: u64 = 3;
/// Versions of the bound heap, for the ways that change its views.
const VERSIONS: usize = 4;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Views {
    /// In the heap the loads have bound, all the while.
    Bound,
    /// There too, but null (in another version of the heap, bound by all) before the texture goes.
    Nulled,
    /// Only in a heap of the main queue's own.
    Apart,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Going {
    Never,
    /// As its last list's fence is passed.
    AtOnce,
    /// That many ms after.
    After(u64),
    /// With every queue drained and no list sent until it is back, as `crate::seat`.
    Drained,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Copies {
    None,
    /// From the depth texture ahead of the write and back behind it, in the same list.
    Both,
    /// As `LARP_TWIN_LATE`: back in a list ahead of the next round's.
    Late,
}

#[derive(Clone, Copy, Debug)]
struct Way {
    views: Views,
    graphics: bool,
    compute: bool,
    going: Going,
    copies: Copies,
    /// Placed, each in a heap of its own, and the heap goes.
    placed: bool,
    /// The main queue writes the ones it brought in. Else they only come and go.
    used: bool,
    /// More than the card holds, written in turn: Windows moves memory by itself.
    over: bool,
    /// Upload memory made, filled and read by the copy queue at once, while heaps on the card are made and let go.
    fresh: bool,
}

fn way(name: &str) -> Way {
    let a = Way {
        views: Views::Bound,
        graphics: true,
        compute: true,
        going: Going::AtOnce,
        copies: Copies::Both,
        placed: false,
        used: true,
        over: false,
        fresh: false,
    };
    match name {
        "stay" => Way { going: Going::Never, ..a },
        "a" => a,
        "b" => Way { views: Views::Nulled, ..a },
        "c" => Way { views: Views::Apart, ..a },
        "d" => Way { graphics: false, compute: false, ..a },
        "e" => Way { compute: false, ..a },
        "f" => Way { graphics: false, ..a },
        "g" => Way { going: Going::After(100), ..a },
        "h" => Way { placed: true, ..a },
        "i" => Way { placed: true, going: Going::Drained, ..a },
        // As `i`, committed: the drain alone against `a`.
        "j" => Way { going: Going::Drained, ..a },
        // No list ever names them.
        "k" => Way { used: false, ..a },
        // The write alone: no depth texture.
        "l" => Way { copies: Copies::None, ..a },
        "late" => Way { going: Going::Never, copies: Copies::Late, ..a },
        "over" => Way { going: Going::Never, over: true, ..a },
        // A load's upload memory, with nothing evicted.
        "fresh" => Way { going: Going::Never, fresh: true, ..a },
        _ => panic!("EVICT_WAY: {name}?"),
    }
}

fn texture_desc() -> [D3D12_RESOURCE_DESC; 3] {
    [(256, 256, 3), (512, 384, 1), (768, 768, 1)].map(|(w, h, slices)| D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: w,
        Height: h,
        DepthOrArraySize: slices,
        MipLevels: 1,
        Format: DXGI_FORMAT_R16_TYPELESS,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    })
}

fn view_of(slices: u16) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R16_UNORM,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2DARRAY,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Texture2DArray: D3D12_TEX2D_ARRAY_UAV { ArraySize: u32::from(slices), ..Default::default() },
        },
    }
}

/// A texture that comes and goes: what holds its memory, and it.
struct Thing {
    texture: ID3D12Resource,
    page: ID3D12Pageable,
    desc: D3D12_RESOURCE_DESC,
}

const ON_CARD: D3D12_HEAP_PROPERTIES = D3D12_HEAP_PROPERTIES {
    Type: D3D12_HEAP_TYPE_DEFAULT,
    CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_UNKNOWN,
    MemoryPoolPreference: D3D12_MEMORY_POOL_UNKNOWN,
    CreationNodeMask: 0,
    VisibleNodeMask: 0,
};

fn named(object: &impl Interface, name: &str) {
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    if let Ok(object) = object.cast::<ID3D12Object>() {
        // SAFETY: a live object and a string with its end.
        let _ = unsafe { object.SetName(windows::core::PCWSTR(wide.as_ptr())) };
    }
}

/// Made resident, or `away`.
fn thing(d: &ID3D12Device, desc: D3D12_RESOURCE_DESC, placed: bool, away: bool, name: &str) -> Thing {
    let state = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    let flags = if away { D3D12_HEAP_FLAG_CREATE_NOT_RESIDENT } else { D3D12_HEAP_FLAG_NONE };
    let mut texture: Option<ID3D12Resource> = None;
    // SAFETY: plain creations.
    unsafe {
        let page: ID3D12Pageable = if placed {
            let info = d.GetResourceAllocationInfo(0, &[desc]);
            let heap_desc = D3D12_HEAP_DESC {
                SizeInBytes: info.SizeInBytes,
                Properties: ON_CARD,
                Alignment: info.Alignment,
                Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES | flags,
            };
            let mut heap: Option<ID3D12Heap> = None;
            d.CreateHeap(&heap_desc, &mut heap).unwrap();
            let heap = heap.unwrap();
            d.CreatePlacedResource(&heap, 0, &desc, state, None, &mut texture).unwrap();
            heap.cast().unwrap()
        } else {
            d.CreateCommittedResource(&ON_CARD, flags, &desc, state, None, &mut texture).unwrap();
            texture.as_ref().unwrap().cast().unwrap()
        };
        let texture = texture.unwrap();
        named(&texture, name);
        named(&page, name);
        Thing { texture, page, desc }
    }
}

/// The depth texture of a twin of `desc`.
fn depth(d: &ID3D12Device, mut desc: D3D12_RESOURCE_DESC, name: &str) -> ID3D12Resource {
    desc.Flags = D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
    let mut texture: Option<ID3D12Resource> = None;
    let state = D3D12_RESOURCE_STATE_COMMON;
    // SAFETY: a plain creation.
    unsafe { d.CreateCommittedResource(&ON_CARD, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut texture) }.unwrap();
    let texture = texture.unwrap();
    named(&texture, name);
    texture
}

const COMMON: (D3D12_BARRIER_SYNC, D3D12_BARRIER_ACCESS, D3D12_BARRIER_LAYOUT) =
    (D3D12_BARRIER_SYNC_ALL, D3D12_BARRIER_ACCESS_COMMON, D3D12_BARRIER_LAYOUT_COMMON);
const READ: (D3D12_BARRIER_SYNC, D3D12_BARRIER_ACCESS, D3D12_BARRIER_LAYOUT) = (
    D3D12_BARRIER_SYNC_ALL_SHADING,
    D3D12_BARRIER_ACCESS_SHADER_RESOURCE,
    D3D12_BARRIER_LAYOUT_SHADER_RESOURCE,
);
const DEST: (D3D12_BARRIER_SYNC, D3D12_BARRIER_ACCESS, D3D12_BARRIER_LAYOUT) =
    (D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_ACCESS_COPY_DEST, D3D12_BARRIER_LAYOUT_COPY_DEST);

/// The depth texture from one use to another, as the title's barrier on it is recorded.
fn depth_barrier(
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
    from: (D3D12_BARRIER_SYNC, D3D12_BARRIER_ACCESS, D3D12_BARRIER_LAYOUT),
    to: (D3D12_BARRIER_SYNC, D3D12_BARRIER_ACCESS, D3D12_BARRIER_LAYOUT),
) {
    let entry = D3D12_TEXTURE_BARRIER {
        SyncBefore: from.0,
        SyncAfter: to.0,
        AccessBefore: from.1,
        AccessAfter: to.1,
        LayoutBefore: from.2,
        LayoutAfter: to.2,
        // SAFETY: borrowed for the call below.
        pResource: unsafe { std::mem::transmute_copy(texture) },
        Subresources: D3D12_BARRIER_SUBRESOURCE_RANGE { IndexOrFirstMipLevel: u32::MAX, ..Default::default() },
        Flags: D3D12_TEXTURE_BARRIER_FLAG_NONE,
    };
    let group = D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_TEXTURE,
        NumBarriers: 1,
        Anonymous: D3D12_BARRIER_GROUP_0 { pTextureBarriers: &entry },
    };
    // SAFETY: an open list, a live texture.
    unsafe { list.cast::<ID3D12GraphicsCommandList7>().unwrap().Barrier(&[group]) };
}

/// Twin `t` out of unordered access for a copy (`to`) or back, as the layer's own textures move.
fn twin_barrier(list: &ID3D12GraphicsCommandList, t: &Thing, from: D3D12_RESOURCE_STATES, to: D3D12_RESOURCE_STATES) {
    let barrier = D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                // SAFETY: borrowed for the call below.
                pResource: unsafe { std::mem::transmute_copy(&t.texture) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: from,
                StateAfter: to,
            }),
        },
    };
    // SAFETY: an open list, a live texture.
    unsafe { list.ResourceBarrier(&[barrier]) };
}

const UNORDERED: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;

/// The twin gets what the depth texture (in the common layout) holds, or gives it what it has.
fn twin_copy(list: &ID3D12GraphicsCommandList, depth: &ID3D12Resource, t: &Thing, into_twin: bool) {
    let state = if into_twin { D3D12_RESOURCE_STATE_COPY_DEST } else { D3D12_RESOURCE_STATE_COPY_SOURCE };
    twin_barrier(list, t, UNORDERED, state);
    // SAFETY: an open list, two live textures of one shape.
    unsafe {
        if into_twin {
            list.CopyResource(&t.texture, depth);
        } else {
            list.CopyResource(depth, &t.texture);
        }
    }
    twin_barrier(list, t, state, UNORDERED);
}

/// A queue with its lists, each waited for before it is used again.
struct Lane {
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    ring: Vec<(ID3D12CommandAllocator, ID3D12GraphicsCommandList)>,
    sent: AtomicU64,
}

impl Lane {
    fn new(d: &ID3D12Device, kind: D3D12_COMMAND_LIST_TYPE, name: &str) -> Lane {
        // SAFETY: plain creations.
        unsafe {
            let lane = Lane {
                queue: d
                    .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: kind, ..Default::default() })
                    .unwrap(),
                fence: d.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap(),
                ring: (0..RING)
                    .map(|i| {
                        let pool: ID3D12CommandAllocator = d.CreateCommandAllocator(kind).unwrap();
                        let list: ID3D12GraphicsCommandList = d.CreateCommandList(0, kind, &pool, None).unwrap();
                        list.Close().unwrap();
                        named(&list, &format!("{name} {i}"));
                        (pool, list)
                    })
                    .collect(),
                sent: AtomicU64::new(0),
            };
            named(&lane.queue, name);
            lane
        }
    }

    /// (A lost card's fences are passed.)
    fn wait(&self, value: u64) {
        // SAFETY: a live fence; no event: returns once it is passed.
        unsafe { self.fence.SetEventOnCompletion(value, Default::default()) }.unwrap();
    }

    /// The next list, open.
    fn open(&self) -> &ID3D12GraphicsCommandList {
        let sent = self.sent.load(SeqCst);
        let (pool, list) = &self.ring[(sent % RING) as usize];
        if sent >= RING {
            self.wait(sent + 1 - RING);
        }
        // SAFETY: its last use has run.
        unsafe {
            pool.Reset().unwrap();
            list.Reset(pool, None).unwrap();
        }
        list
    }

    fn send(&self, list: &ID3D12GraphicsCommandList) -> u64 {
        // SAFETY: an open list of this lane, whose resources live until the lane is waited for.
        unsafe {
            if let Err(e) = list.Close() {
                eprintln!("a list did not close: {e}");
            }
            self.queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            let sent = self.sent.fetch_add(1, SeqCst) + 1;
            let _ = self.queue.Signal(&self.fence, sent);
            sent
        }
    }
}

/// A heap of 32 MB and a buffer of 16 MB in it.
fn heap_and_buffer(d: &ID3D12Device, kind: D3D12_HEAP_TYPE, state: D3D12_RESOURCE_STATES) -> windows::core::Result<(ID3D12Heap, ID3D12Resource)> {
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: 32 << 20,
        Properties: D3D12_HEAP_PROPERTIES { Type: kind, ..ON_CARD },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    };
    let whole = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: 16 << 20,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let (mut heap, mut buffer) = (None::<ID3D12Heap>, None::<ID3D12Resource>);
    // SAFETY: plain creations.
    unsafe {
        d.CreateHeap(&desc, &mut heap)?;
        let heap = heap.unwrap();
        d.CreatePlacedResource(&heap, 0, &whole, state, None, &mut buffer)?;
        let buffer = buffer.unwrap();
        named(&buffer, if kind == D3D12_HEAP_TYPE_UPLOAD { "fresh upload memory" } else { "a copy's target" });
        Ok((heap, buffer))
    }
}

/// Upload memory is made, filled and read by the copy queue at once, over and over; let go once it was read. How often.
fn fresh_uploads(d: &ID3D12Device, stop: &AtomicBool) -> u64 {
    let lane = Lane::new(d, D3D12_COMMAND_LIST_TYPE_COPY, "copy list");
    let target = heap_and_buffer(d, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON).unwrap();
    let mut kept = std::collections::VecDeque::new();
    while !stop.load(SeqCst) {
        let Ok(from) = heap_and_buffer(d, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ) else { break };
        let mut at = std::ptr::null_mut();
        // SAFETY: the buffer's own 16 MB, mapped here; an open list, live buffers kept until it has run.
        unsafe {
            if from.1.Map(0, None, Some(&mut at)).is_err() {
                break;
            }
            std::ptr::write_bytes(at.cast::<u8>(), 0x5A, 16 << 20);
            let list = lane.open();
            list.CopyBufferRegion(&target.1, 0, &from.1, 0, 16 << 20);
            kept.push_back((lane.send(list), from));
        }
        while kept.len() > 4 {
            let (sent, gone) = kept.pop_front().unwrap();
            lane.wait(sent);
            drop(gone);
        }
    }
    lane.wait(lane.sent.load(SeqCst));
    lane.sent.load(SeqCst)
}

struct Heap {
    seen: ID3D12DescriptorHeap,
    cpu: ID3D12DescriptorHeap,
    step: usize,
}

impl Heap {
    fn new(d: &ID3D12Device) -> Heap {
        let make = |flags| {
            let desc = D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: TEXTURES as u32 + 4,
                Flags: flags,
                NodeMask: 0,
            };
            // SAFETY: a plain creation.
            unsafe { d.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&desc) }.unwrap()
        };
        let heap = Heap {
            seen: make(D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE),
            cpu: make(D3D12_DESCRIPTOR_HEAP_FLAG_NONE),
            // SAFETY: a plain query.
            step: unsafe { d.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) } as usize,
        };
        for i in 0..TEXTURES + 4 {
            heap.show(d, i, None);
        }
        heap
    }

    fn at(&self, heap: &ID3D12DescriptorHeap, i: usize) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        // SAFETY: a plain query.
        D3D12_CPU_DESCRIPTOR_HANDLE { ptr: unsafe { heap.GetCPUDescriptorHandleForHeapStart() }.ptr + i * self.step }
    }

    /// Slot `i` shows `texture`, or nothing. No list that has this heap bound is under way.
    fn show(&self, d: &ID3D12Device, i: usize, texture: Option<&Thing>) {
        let view = view_of(texture.map_or(1, |t| t.desc.DepthOrArraySize));
        for heap in [&self.seen, &self.cpu] {
            // SAFETY: the caller's; a live texture or none.
            unsafe { d.CreateUnorderedAccessView(texture.map(|t| &t.texture), None, Some(&view), self.at(heap, i)) };
        }
    }

    fn bind(&self, list: &ID3D12GraphicsCommandList) {
        // SAFETY: an open list, a live heap.
        unsafe { list.SetDescriptorHeaps(&[Some(self.seen.clone())]) };
    }

    fn clear(&self, list: &ID3D12GraphicsCommandList, i: usize, texture: &ID3D12Resource, value: f32) {
        // SAFETY: an open list; both views show the texture, which is in unordered access.
        unsafe {
            let gpu = D3D12_GPU_DESCRIPTOR_HANDLE {
                ptr: self.seen.GetGPUDescriptorHandleForHeapStart().ptr + (i * self.step) as u64,
            };
            list.ClearUnorderedAccessViewFloat(gpu, self.at(&self.cpu, i), texture, &[value; 4], &[]);
        }
    }
}

#[test]
#[ignore = "a test of the card and its driver, which may lose it; one way a process"]
fn evicting_and_the_card() {
    let name = std::env::var("EVICT_WAY").unwrap_or_else(|_| "a".into());
    let seconds = std::env::var("EVICT_SECONDS").ok().and_then(|v| v.parse().ok()).unwrap_or(25u64);
    let way = way(&name);
    let host = crate::host::host().expect("a host device");
    crate::twinaway::debug_hear_for_test(host);
    let d = &host.device;
    // SAFETY: a plain query.
    let lost = || unsafe { d.GetDeviceRemovedReason() }.err();
    let descs = texture_desc();
    let goes = way.going != Going::Never;
    let whole = way.going == Going::Drained;
    let things: Vec<Thing> = (0..TEXTURES)
        .map(|i| thing(d, descs[i % 3], way.placed, goes && !whole, &format!("comes and goes {i}")))
        .collect();
    let depths: Vec<ID3D12Resource> = if way.copies == Copies::None {
        Vec::new()
    } else {
        (0..TEXTURES).map(|i| depth(d, descs[i % 3], &format!("depth texture {i}"))).collect()
    };
    let mut own_desc = descs[0];
    (own_desc.Width, own_desc.Height, own_desc.DepthOrArraySize) = (2048, 2048, 1);
    let own: Vec<Thing> = (0..4).map(|i| thing(d, own_desc, false, false, &format!("a load's own {i}"))).collect();
    let versions: Vec<Heap> = (0..VERSIONS).map(|_| Heap::new(d)).collect();
    let apart = Heap::new(d);
    for heap in versions.iter().chain([&apart]) {
        for (i, t) in own.iter().enumerate() {
            heap.show(d, TEXTURES + i, Some(t));
        }
        for (i, t) in things.iter().enumerate() {
            if way.views == Views::Bound || way.views == Views::Apart && std::ptr::eq(heap, &apart) {
                heap.show(d, i, Some(t));
            }
        }
    }
    // More than the card has: what is written in turn cannot all be there.
    let mut ballast: Vec<Thing> = Vec::new();
    if way.over {
        let budget = host.video_memory_groups().expect("the card's figures")[0][0];
        let mut desc = descs[0];
        (desc.Width, desc.Height, desc.DepthOrArraySize) = (4096, 4096, 8); // 256 MB
        for i in 0..(budget / 10 * 12) >> 28 {
            ballast.push(thing(d, desc, false, false, &format!("ballast {i}")));
        }
    }
    let over_heap = Heap::new(d);
    for (i, t) in ballast.iter().enumerate() {
        over_heap.show(d, i, Some(t));
    }

    let bound = Mutex::new(0usize);
    let gate = RwLock::new(());
    let stop = AtomicBool::new(false);
    let main = Lane::new(d, D3D12_COMMAND_LIST_TYPE_DIRECT, "main list");
    let loads: Vec<(Lane, usize)> = [
        (way.graphics, D3D12_COMMAND_LIST_TYPE_DIRECT, "graphics load list", TEXTURES),
        (way.compute, D3D12_COMMAND_LIST_TYPE_COMPUTE, "compute load list", TEXTURES + 2),
    ]
    .into_iter()
    .filter(|l| l.0)
    .map(|(_, kind, name, at)| (Lane::new(d, kind, name), at))
    .collect();
    let (mut rounds, mut gone, mut back) = (0u64, 0u64, 0u64);
    let start = Instant::now();
    let mut ended = None;
    let mut shared_most = 0;
    let fresh = AtomicU64::new(0);
    std::thread::scope(|s| {
        if way.fresh {
            s.spawn(|| fresh.store(fresh_uploads(d, &stop), SeqCst));
            // Nothing names these: they may go at any time.
            s.spawn(|| {
                while !stop.load(SeqCst) && heap_and_buffer(d, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON).is_ok() {
                    std::thread::sleep(Duration::from_millis(2));
                }
            });
        }
        for (lane, at) in &loads {
            let (versions, own, bound, gate, stop) = (&versions, &own, &bound, &gate, &stop);
            s.spawn(move || {
                while !stop.load(SeqCst) {
                    let list = lane.open();
                    let _open = gate.read().unwrap();
                    let heap = &versions[*bound.lock().unwrap()];
                    heap.bind(list);
                    for k in 0..16 {
                        heap.clear(list, at + k % 2, &own[at - TEXTURES + k % 2].texture, 0.5);
                    }
                    lane.send(list);
                }
                lane.wait(lane.sent.load(SeqCst));
            });
        }
        // All queues bind the next version from here, which shows of `things` those of `here`; what had
        // an earlier one bound has run when this returns.
        let turn = |here: &[usize]| {
            let next = (*bound.lock().unwrap() + 1) % VERSIONS;
            for (i, t) in things.iter().enumerate() {
                versions[next].show(d, i, here.contains(&i).then_some(t));
            }
            let shut = gate.write().unwrap();
            *bound.lock().unwrap() = next;
            let sent: Vec<u64> = loads.iter().map(|(l, _)| l.sent.load(SeqCst)).collect();
            drop(shut);
            loads.iter().zip(sent).for_each(|((l, _), at)| l.wait(at));
        };
        let pages = |some: &[usize]| -> Vec<Option<ID3D12Pageable>> {
            some.iter().map(|&i| Some(things[i].page.clone())).collect()
        };
        // SAFETY: live, resident, and every list that named one has run.
        let evict = |some: &[usize]| unsafe { d.Evict(&pages(some)) };
        // SAFETY: live, each evicted (or made away) once before.
        let bring = |some: &[usize]| unsafe { d.MakeResident(&pages(some)) };
        let all: Vec<usize> = (0..TEXTURES).collect();
        let mut waiting: std::collections::VecDeque<(Instant, Vec<usize>)> = Default::default();
        let mut away = vec![goes && !whole; TEXTURES];
        let mut wrote = vec![false; TEXTURES];
        let mut late: Vec<usize> = Vec::new();
        while start.elapsed().as_secs() < seconds {
            if let Some(e) = lost() {
                ended = Some((start.elapsed(), e));
                break;
            }
            // (Those that go later one after another, so that none is wanted again before it went.)
            let some: Vec<usize> = (0..AT_ONCE)
                .map(|k| match way.going {
                    Going::After(_) => (rounds as usize * AT_ONCE + k) % TEXTURES,
                    _ => (rounds as usize * 5 + k * 7) % TEXTURES,
                })
                .collect();
            let come: Vec<usize> = some.iter().copied().filter(|&i| away[i]).collect();
            if !come.is_empty() {
                if let Err(e) = bring(&come) {
                    eprintln!("MakeResident: {e}");
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                back += come.len() as u64;
                come.iter().for_each(|&i| away[i] = false);
            }
            if way.views == Views::Nulled {
                turn(&some);
            }
            if way.used {
                let list = main.open();
                // The copies the last round left out.
                for i in late.drain(..) {
                    depth_barrier(list, &depths[i], READ, DEST);
                    twin_copy(list, &depths[i], &things[i], false);
                    depth_barrier(list, &depths[i], DEST, READ);
                }
                let heap = if way.views == Views::Apart { &apart } else { &versions[*bound.lock().unwrap()] };
                heap.bind(list);
                for &i in &some {
                    let copies = way.copies != Copies::None;
                    if copies {
                        depth_barrier(list, &depths[i], if wrote[i] { READ } else { COMMON }, COMMON);
                        twin_copy(list, &depths[i], &things[i], true);
                    }
                    heap.clear(list, i, &things[i].texture, 0.25);
                    if way.copies == Copies::Both {
                        twin_copy(list, &depths[i], &things[i], false);
                    }
                    if copies {
                        depth_barrier(list, &depths[i], COMMON, READ);
                    }
                    wrote[i] = true;
                }
                if way.copies == Copies::Late {
                    late.extend(&some);
                }
                if way.over {
                    over_heap.bind(list);
                    let i = rounds as usize % ballast.len();
                    over_heap.clear(list, i, &ballast[i].texture, 0.25);
                }
                main.wait(main.send(list));
            }
            match way.going {
                Going::Never => {}
                Going::AtOnce | Going::After(_) => {
                    if way.views == Views::Nulled {
                        turn(&[]);
                    }
                    waiting.push_back((Instant::now(), some));
                    let after = if let Going::After(ms) = way.going { ms } else { 0 };
                    let full = waiting.len() >= TEXTURES / AT_ONCE - 1;
                    while let Some((at, _)) = waiting.front() {
                        let rest = Duration::from_millis(after).saturating_sub(at.elapsed());
                        if !rest.is_zero() && !full {
                            break;
                        }
                        std::thread::sleep(rest);
                        let (_, some) = waiting.pop_front().unwrap();
                        if evict(&some).is_ok() {
                            gone += some.len() as u64;
                            some.iter().for_each(|&i| away[i] = true);
                        }
                    }
                }
                Going::Drained => {
                    let _shut = gate.write().unwrap();
                    loads.iter().for_each(|(l, _)| l.wait(l.sent.load(SeqCst)));
                    if evict(&all).is_ok() {
                        gone += TEXTURES as u64;
                        std::thread::sleep(Duration::from_millis(2));
                        while let Err(e) = bring(&all) {
                            eprintln!("MakeResident: {e}");
                            if lost().is_some() {
                                break;
                            }
                        }
                        back += TEXTURES as u64;
                    }
                }
            }
            rounds += 1;
            if way.over && rounds % 8 == 0 {
                shared_most = shared_most.max(host.video_memory_groups().map_or(0, |g| g[1][1]));
            }
        }
        stop.store(true, SeqCst);
    });
    let ran: Vec<u64> = loads.iter().map(|(l, _)| l.sent.load(SeqCst)).collect();
    let (ended, card) = match ended.or_else(|| lost().map(|e| (start.elapsed(), e))) {
        Some((at, e)) => {
            (true, format!("LOST after {:.2} s, {:#010x}{}", at.as_secs_f64(), e.code().0, host.removal_data(&[])))
        }
        None => (false, "stays".to_owned()),
    };
    eprintln!(
        "\nway {name}: {way:?}\nway {name}: {rounds} rounds, {gone} evicted, {back} brought back, loads {ran:?}, fresh uploads {}, \
         shared memory at most {} MB: the card {card}",
        fresh.load(SeqCst),
        shared_most >> 20
    );
    if let Some(said) = crate::twinaway::debug_said_for_test(host) {
        eprintln!("way {name}: debug layer said {}: {:?}", said.len(), said.iter().take(4).collect::<Vec<_>>());
        assert!(said.is_empty());
    }
    assert!(!ended, "the card is lost");
}
