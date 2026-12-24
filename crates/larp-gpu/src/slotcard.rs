//! Whether a card is lost when a view slot is written while lists that pick it by its number run, in plain D3D12:
//! nothing of the layer's but its device. Lists read a table of buffers over and over; meanwhile each slot in turn is
//! made to show a buffer in a heap that is newer than the lists under way. One way a process, as a lost card ends the
//! device: `SLOT_WAY`, `SLOT_SECONDS` (15).
//!
//! - `idle`: written with no list under way, none sent until it is done: what the test itself gets wrong would show.
//! - `held`: written once every list sent before has finished, as a streamed texture's slot is
//!   (`crate::texevents::hold`).
//! - `waited`: written at once, with the buffer filled on the copy queue and that waited for: the card has the memory.
//! - `now`: written at once, with nothing asked of the card about the new memory: as a buffer's slot is.
//! - `gone`: planted. The new heap is let go under the slot. The card must be lost, or the test sees nothing.
//!
//! On an RX 5700 XT the card stayed in all but `gone`, which lost it in 0.4 s: 2,964 slots written in 15 s with `now` and
//! 2,046 with `waited`, all with a list under way, and no value read with `waited` was one that no buffer shown holds.
//!
//! In all but `gone` what a slot showed is let go only once the lists sent until then have finished.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{Interface, s};

const SLOTS: usize = 64;
const BYTES: u64 = 16 << 20;
const HEAP: u64 = 32 << 20;
const RING: u64 = 3;
/// What every filled buffer holds. Its top bit is clear ([`SOURCE`]).
const PATTERN: u32 = 0x1234_5678;

/// The slot of each round hangs on what the last one read, so that no compiler takes the views out of the loop.
const SOURCE: &str = "
ByteAddressBuffer views[] : register(t0);
RWByteAddressBuffer seen : register(u0);
cbuffer Of : register(b0) { uint slots, rounds, salt; };
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID, uint3 group : SV_GroupID) {
    uint v = 0, other = 0;
    for (uint i = 0; i < rounds; i++) {
        uint slot = (group.x * 7 + salt + i * 13 + (v >> 31)) % slots;
        v = views[NonUniformResourceIndex(slot)].Load(((id.x * 4099 + i * 977) & 0x3FFFFF) * 4);
        other += v != 0x12345678;
    }
    seen.InterlockedAdd(0, other);
    seen.InterlockedAdd(4, rounds / 64);
}";

fn buffer(size: u64, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    }
}

fn own(d: &ID3D12Device, kind: D3D12_HEAP_TYPE, size: u64, flags: D3D12_RESOURCE_FLAGS, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
    let on = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a plain creation.
    unsafe { d.CreateCommittedResource(&on, D3D12_HEAP_FLAG_NONE, &buffer(size, flags), state, None, &mut made) }.unwrap();
    made.unwrap()
}

/// A heap of its own on the card with a buffer in it.
fn placed(d: &ID3D12Device) -> windows::core::Result<(ID3D12Resource, ID3D12Heap)> {
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: HEAP,
        Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    };
    let (mut heap, mut made) = (None::<ID3D12Heap>, None::<ID3D12Resource>);
    // SAFETY: plain creations.
    unsafe {
        d.CreateHeap(&desc, &mut heap)?;
        let heap = heap.unwrap();
        d.CreatePlacedResource(&heap, 0, &buffer(BYTES, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_COMMON, None, &mut made)?;
        Ok((made.unwrap(), heap))
    }
}

struct Lane {
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    ring: Vec<(ID3D12CommandAllocator, ID3D12GraphicsCommandList)>,
    /// The last list counted, before it is sent.
    started: AtomicU64,
}

impl Lane {
    fn new(d: &ID3D12Device, kind: D3D12_COMMAND_LIST_TYPE) -> Lane {
        // SAFETY: plain creations.
        unsafe {
            Lane {
                queue: d.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: kind, ..Default::default() }).unwrap(),
                fence: d.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap(),
                ring: (0..RING)
                    .map(|_| {
                        let pool: ID3D12CommandAllocator = d.CreateCommandAllocator(kind).unwrap();
                        let list: ID3D12GraphicsCommandList = d.CreateCommandList(0, kind, &pool, None).unwrap();
                        list.Close().unwrap();
                        (pool, list)
                    })
                    .collect(),
                started: AtomicU64::new(0),
            }
        }
    }

    fn finished(&self) -> u64 {
        // SAFETY: a plain query. (A lost card's fences are passed.)
        unsafe { self.fence.GetCompletedValue() }
    }

    fn wait(&self, value: u64) {
        // SAFETY: a live fence; no event: returns once it is passed.
        unsafe { self.fence.SetEventOnCompletion(value, Default::default()) }.unwrap();
    }

    /// Records a list with `f` and sends it.
    fn send(&self, f: impl FnOnce(&ID3D12GraphicsCommandList)) -> u64 {
        let n = self.started.load(SeqCst) + 1;
        let (pool, list) = &self.ring[(n % RING) as usize];
        self.wait(n.saturating_sub(RING));
        // SAFETY: its last use has run; what it names lives until the lane is waited for.
        unsafe {
            pool.Reset().unwrap();
            list.Reset(pool, None).unwrap();
            f(list);
            let closed = list.Close();
            self.started.store(n, SeqCst);
            if closed.is_ok() {
                self.queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            }
            let _ = self.queue.Signal(&self.fence, n);
        }
        n
    }
}

/// The program and its root signature: three constants, the count's view, the table (its views may change at any time
/// but while a list that reads them runs, which is what is tried here).
fn program(d: &ID3D12Device) -> (ID3D12RootSignature, ID3D12PipelineState) {
    let range = D3D12_DESCRIPTOR_RANGE { RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV, NumDescriptors: SLOTS as u32, ..Default::default() };
    let constants = D3D12_ROOT_CONSTANTS { Num32BitValues: 3, ..Default::default() };
    let table = D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 1, pDescriptorRanges: &range };
    let of = |kind, what| D3D12_ROOT_PARAMETER { ParameterType: kind, Anonymous: what, ..Default::default() };
    let parameters = [
        of(D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS, D3D12_ROOT_PARAMETER_0 { Constants: constants }),
        of(D3D12_ROOT_PARAMETER_TYPE_UAV, D3D12_ROOT_PARAMETER_0 { Descriptor: D3D12_ROOT_DESCRIPTOR::default() }),
        of(D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE, D3D12_ROOT_PARAMETER_0 { DescriptorTable: table }),
    ];
    let desc = D3D12_ROOT_SIGNATURE_DESC { NumParameters: 3, pParameters: parameters.as_ptr(), ..Default::default() };
    let source = SOURCE.replace("views[]", &format!("views[{SLOTS}]"));
    let (mut words, mut code, mut said) = (None::<ID3DBlob>, None::<ID3DBlob>, None::<ID3DBlob>);
    // SAFETY: plain calls; the blobs outlive the slices of them.
    unsafe {
        let bytes = |b: &ID3DBlob| std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize());
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut words, None).unwrap();
        let root: ID3D12RootSignature = d.CreateRootSignature(0, bytes(words.as_ref().unwrap())).unwrap();
        let made = D3DCompile(source.as_ptr().cast(), source.len(), None, None, None, s!("main"), s!("cs_5_1"), 0, 0, &mut code, Some(&mut said));
        assert!(made.is_ok(), "{}", said.as_ref().map_or(String::new(), |b| String::from_utf8_lossy(bytes(b)).into_owned()));
        let code = code.unwrap();
        let pso = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.GetBufferPointer(), BytecodeLength: code.GetBufferSize() },
            ..Default::default()
        };
        let pso = d.CreateComputePipelineState(&pso).unwrap();
        (root, pso)
    }
}

#[test]
#[ignore = "a test of the card and its driver, which may lose it; one way a process"]
fn a_slot_written_under_running_lists() {
    let way = std::env::var("SLOT_WAY").unwrap_or_else(|_| "held".into());
    assert!(["idle", "held", "waited", "now", "gone"].contains(&way.as_str()), "SLOT_WAY: {way}?");
    let seconds = std::env::var("SLOT_SECONDS").ok().and_then(|v| v.parse().ok()).unwrap_or(15u64);
    let d = &crate::host::host().expect("a host device").device;
    // SAFETY: a plain query.
    let lost = || unsafe { d.GetDeviceRemovedReason() }.err();
    let (root, pso) = program(d);
    let desc = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        NumDescriptors: SLOTS as u32,
        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
        NodeMask: 0,
    };
    // SAFETY: plain creations and queries.
    let (table, step) = unsafe {
        (d.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&desc).unwrap(), d.GetDescriptorHandleIncrementSize(desc.Type) as usize)
    };
    let show = |slot: usize, b: &ID3D12Resource| {
        let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_SRV { NumElements: (BYTES / 4) as u32, Flags: D3D12_BUFFER_SRV_FLAG_RAW, ..Default::default() },
            },
        };
        // SAFETY: a slot of the table and a live buffer. Lists that read the slot may run: the test.
        unsafe {
            let at = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: table.GetCPUDescriptorHandleForHeapStart().ptr + slot * step };
            d.CreateShaderResourceView(b, Some(&view), at);
        }
    };
    let pattern = own(d, D3D12_HEAP_TYPE_UPLOAD, BYTES, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ);
    let back = own(d, D3D12_HEAP_TYPE_READBACK, 8, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
    let seen = own(d, D3D12_HEAP_TYPE_DEFAULT, 8, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON);
    let mut at = std::ptr::null_mut();
    // SAFETY: the buffer's own bytes, mapped here.
    unsafe {
        pattern.Map(0, None, Some(&mut at)).unwrap();
        std::slice::from_raw_parts_mut(at.cast::<u32>(), (BYTES / 4) as usize).fill(PATTERN);
    }
    let copies = Lane::new(d, D3D12_COMMAND_LIST_TYPE_COPY);
    let fill = |b: &ID3D12Resource| {
        // SAFETY: an open list, live buffers until it is waited for.
        let n = copies.send(|l| unsafe { l.CopyBufferRegion(b, 0, &pattern, 0, BYTES) });
        copies.wait(n);
    };
    let first = placed(d).unwrap();
    fill(&first.0);
    let mut shown: Vec<_> = (0..SLOTS).map(|_| first.clone()).collect();
    (0..SLOTS).for_each(|i| show(i, &first.0));

    let lane = Lane::new(d, D3D12_COMMAND_LIST_TYPE_DIRECT);
    let read = |salt: u32, dispatches: u32| {
        // SAFETY: an open list; all it names lives until the lane is waited for.
        lane.send(|l| unsafe {
            l.SetDescriptorHeaps(&[Some(table.clone())]);
            l.SetComputeRootSignature(&root);
            l.SetPipelineState(&pso);
            l.SetComputeRootUnorderedAccessView(1, seen.GetGPUVirtualAddress());
            l.SetComputeRootDescriptorTable(2, table.GetGPUDescriptorHandleForHeapStart());
            for i in 0..dispatches {
                let words = [SLOTS as u32, 256, salt.wrapping_mul(31).wrapping_add(i)];
                l.SetComputeRoot32BitConstants(0, 3, words.as_ptr().cast(), 0);
                l.Dispatch(256, 1, 1);
            }
        })
    };
    // As many dispatches as make a list some 60 ms long.
    let begun = Instant::now();
    lane.wait(read(0, 4));
    lane.wait(read(1, 4));
    let each = begun.elapsed().as_secs_f64() * 1000.0 / 8.0;
    let dispatches = (60.0 / each).clamp(1.0, 2000.0) as u32;

    let quiet = std::sync::Mutex::new(());
    let (stop, begun) = (AtomicBool::new(false), Instant::now());
    let (mut writes, mut under, mut ended) = (0u64, 0u64, None);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for salt in 2.. {
                if stop.load(SeqCst) || lost().is_some() {
                    break;
                }
                let sending = quiet.lock().unwrap();
                read(salt, dispatches);
                drop(sending);
                // (Time for `idle` to take it.)
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        let mut old: VecDeque<(u64, _)> = VecDeque::new();
        while begun.elapsed() < Duration::from_secs(seconds) && ended.is_none() {
            let slot = writes as usize % SLOTS;
            if let Ok(new) = placed(d) {
                if way != "now" {
                    fill(&new.0);
                }
                let _none_sent = (way == "idle").then(|| quiet.lock().unwrap());
                if way == "held" || way == "idle" {
                    lane.wait(lane.started.load(SeqCst));
                }
                under += u64::from(lane.finished() < lane.started.load(SeqCst));
                show(slot, &new.0);
                writes += 1;
                let before = std::mem::replace(&mut shown[slot], new.clone());
                // (Counted before it is sent: a list counted after the write reads the new view.)
                old.push_back((lane.started.load(SeqCst), before));
                if way == "gone" {
                    // The slot goes on naming it.
                    shown[slot] = first.clone();
                    drop(new);
                }
            }
            while old.front().is_some_and(|(n, _)| *n <= lane.finished()) {
                old.pop_front();
            }
            ended = lost().map(|e| (begun.elapsed(), e));
        }
        stop.store(true, SeqCst);
        lane.wait(lane.started.load(SeqCst));
        drop(old);
    });
    lane.wait(lane.started.load(SeqCst));
    let ended = ended.or_else(|| lost().map(|e| (begun.elapsed(), e)));
    let lists = lane.started.load(SeqCst);
    let mut counts = [0u32; 2];
    if ended.is_none() {
        // SAFETY: an open list and live buffers; the copy has run when the bytes are read.
        unsafe {
            lane.wait(lane.send(|l| l.CopyBufferRegion(&back, 0, &seen, 0, 8)));
            let mut at = std::ptr::null_mut();
            back.Map(0, None, Some(&mut at)).unwrap();
            counts = *at.cast::<[u32; 2]>();
        }
    }
    let end = ended.as_ref().map_or("the card stayed".to_owned(), |(t, e)| format!("LOST after {:.1} s ({e})", t.as_secs_f64()));
    println!(
        "{way}: {end}; {writes} slots written, {under} of them with a list under way; {lists} lists of {dispatches} \
         dispatches, {each:.2} ms each; read {} x 64 values, {} not the pattern",
        counts[1], counts[0]
    );
    if way != "gone" && way != "now" && ended.is_none() {
        assert_eq!(counts[0], 0, "values that are in no buffer shown");
    }
}
