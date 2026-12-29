//! List objects given back when they were sent (`crate::listpool`), on a device whose queue
//! stands: the same few objects record on while the lists they were sent as wait to run, and all
//! of those run whole. On the software device, with the debug layer's word on it:
//! `LARP_WARP=1 LARP_D3D12_DEBUG=1 cargo test --release -p larp-gpu --lib host::list_objects -- --ignored --test-threads=1 --nocapture`

use std::ffi::c_void;

use windows::core::PCSTR;

use super::*;
use crate::hostmem::Pool;
use crate::list::{detach, host_list, reset_written, test_compute_list_on_card, test_list_on_card};
use crate::object::This;

static SAID: Mutex<Vec<(i32, String)>> = Mutex::new(Vec::new());

unsafe extern "system" fn message(
    _: D3D12_MESSAGE_CATEGORY,
    severity: D3D12_MESSAGE_SEVERITY,
    id: D3D12_MESSAGE_ID,
    text: PCSTR,
    _: *mut c_void,
) {
    if severity.0 <= D3D12_MESSAGE_SEVERITY_WARNING.0 {
        // SAFETY: the layer's text ends in a zero.
        let text = unsafe { text.to_string() }.unwrap_or_default();
        if severity.0 > D3D12_MESSAGE_SEVERITY_ERROR.0 {
            eprintln!("debug layer, a warning: {}: {text}", id.0);
            return;
        }
        SAID.lock().unwrap_or_else(|e| e.into_inner()).push((id.0, text));
    }
}

/// The debug layer's errors since the last call.
fn said() -> Vec<(i32, String)> {
    std::mem::take(&mut *SAID.lock().unwrap_or_else(|e| e.into_inner()))
}

/// The host with the debug layer's errors listened to.
fn listened() -> &'static Host {
    let host = host().expect("a host device");
    let queue: ID3D12InfoQueue1 = host.device.cast().expect("the debug layer (LARP_D3D12_DEBUG=1)");
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let mut cookie = 0;
        // SAFETY: the callback touches only a static.
        unsafe { queue.RegisterMessageCallback(Some(message), D3D12_MESSAGE_CALLBACK_FLAG_NONE, std::ptr::null_mut(), &mut cookie) }.unwrap();
    });
    host
}

/// The graphics queue stands until this is let go.
struct Gate(ID3D12Fence);

impl Gate {
    fn shut(host: &Host) -> Gate {
        // SAFETY: a fence of ours on our queue.
        unsafe {
            let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            host.graphics_queue().Wait(&fence, 1).unwrap();
            Gate(fence)
        }
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        // SAFETY: a fence of ours.
        unsafe { self.0.Signal(1) }.unwrap();
    }
}

/// A buffer of numbers, 0 first, and one they are copied back into.
struct Words {
    from: ID3D12Resource,
    back: ID3D12Resource,
}

const COUNT: usize = 256;

impl Words {
    fn new(host: &Host) -> Words {
        let bytes = 4 * COUNT as u64;
        let (from, data) = host.upload_buffer(Pool::Bind, bytes).unwrap();
        for i in 0..COUNT {
            // SAFETY: inside the mapped buffer.
            unsafe { data.cast::<u32>().add(i).write(0xC0DE_0000 + i as u32) };
        }
        let back = host.read_back_buffer(Pool::Bind, bytes).unwrap();
        // (Its memory may be that of an earlier test's.)
        let mut data = std::ptr::null_mut();
        // SAFETY: a read-back buffer of that size, which no list has.
        unsafe {
            back.Map(0, None, Some(&mut data)).unwrap();
            data.cast::<u8>().write_bytes(0, bytes as usize);
            back.Unmap(0, None);
        }
        Words { from, back }
    }

    /// Word `i` copied into its place, on `list`.
    fn copy(&self, list: &ID3D12GraphicsCommandList, i: usize) {
        // SAFETY: an open list and live buffers.
        unsafe { list.CopyBufferRegion(&self.back, 4 * i as u64, &self.from, 4 * i as u64, 4) };
    }

    /// Whether word `i` arrived.
    fn there(&self) -> Vec<bool> {
        let mut data = std::ptr::null_mut();
        // SAFETY: a read-back buffer, its lists waited for.
        unsafe {
            self.back.Map(0, None, Some(&mut data)).unwrap();
            let there = (0..COUNT).map(|i| data.cast::<u32>().add(i).read() == 0xC0DE_0000 + i as u32).collect();
            self.back.Unmap(0, None);
            there
        }
    }
}

/// Title list `list` reset, given word `i`'s copy and closed.
fn record(words: &Words, list: This, i: usize) {
    reset_written(list, std::ptr::null(), std::ptr::null());
    let host = host_list(list).unwrap();
    assert!(host.sent_as().is_none(), "a list that was reset has an object before it needs one");
    host.noted_barrier();
    words.copy(host.list(), i);
    host.close();
}

fn send(host: &Host, lists: &[This]) {
    let (taken, order) = detach(lists);
    host.execute_late(taken, order, crate::queues::GRAPHICS, [0; 2]);
}

#[test]
#[ignore = "the software device and the debug layer: LARP_WARP=1 LARP_D3D12_DEBUG=1; run alone"]
fn sent_lists_run_whole_while_their_objects_record_on() {
    let host = listened();
    let words = Words::new(host);
    let titles: Vec<This> = (0..6).map(|_| test_list_on_card()).collect();
    for &t in &titles {
        host_list(t).unwrap().close();
    }
    let mut next = 0;
    let gate = Gate::shut(host);
    let mut alive = Vec::new();
    for round in 0..8 {
        for &t in &titles {
            record(&words, t, next);
            next += 1;
        }
        send(host, &titles);
        for &t in &titles {
            assert!(host_list(t).unwrap().sent_as().is_none(), "a list that was sent keeps an object");
        }
        // Sent again with no reset: it holds nothing now, and that is not run.
        if round == 3 {
            send(host, &titles[..1]);
        }
        alive.push(crate::listpool::counts());
    }
    let [flights, ..] = lists_out();
    assert!(flights >= 48, "all of them are in flight: {flights}");
    // One object a list recorded at once, however many of them wait to run.
    eprintln!("list objects alive and idle after each round: {alive:?}; {flights} lists in flight; {}", crate::listpool::line());
    assert_eq!(alive[1..].iter().map(|a| a[0]).max(), Some(alive[0][0]), "{alive:?}");
    assert!(!words.there().iter().any(|&there| there), "nothing ran yet");
    drop(gate);
    settle_now(WHY_MOST);
    let there = words.there();
    assert!(there[..next].iter().all(|&there| there) && !there[next..].iter().any(|&there| there), "{there:?}");
    // SAFETY: a plain query.
    unsafe { host.device.GetDeviceRemovedReason() }.expect("the device is still there");
    assert_eq!(said(), []);
}

/// The lander stands with a flight in hand: the lists that land go back on the thread that submits,
/// once too many wait, and never those the card has not run.
#[test]
#[ignore = "the software device and the debug layer: LARP_WARP=1 LARP_D3D12_DEBUG=1; run alone"]
fn the_submitting_thread_works_off_what_a_stalled_lander_leaves() {
    let host = listened();
    let words = Words::new(host);
    let titles: Vec<This> = (0..32).map(|_| test_list_on_card()).collect();
    for &t in &titles {
        host_list(t).unwrap().close();
    }
    let round = |n: usize| {
        for (i, &t) in titles.iter().enumerate() {
            record(&words, t, (32 * n + i) % COUNT);
        }
        send(host, &titles);
    };
    LANDER_HELD.store(true, Ordering::Relaxed);
    let before = helped();
    let mut most = 0;
    for n in 0..80 {
        round(n);
        settle_now(WHY_MOST);
        help_land();
        most = most.max(lists_out()[1]);
    }
    eprintln!("80 submissions of 32 lists with the lander stalled: at most {most} waited; {}", crate::listpool::line());
    assert!((512..=1100).contains(&most), "{most}");
    let given = helped() - before;
    assert!(given >= 80 * 32 - 1100, "{given}");
    assert!(words.there().iter().all(|&there| there));
    // What the card has not run is in the air, not in the pile, and stays there.
    let gate = Gate::shut(host);
    let [_, landed, ..] = lists_out();
    for n in 0..4 {
        round(n);
        help_land();
        help_land();
    }
    let [flights, left, ..] = lists_out();
    assert_eq!(flights, 4 * 32);
    assert!(left <= landed && helped() - before - given <= landed, "{landed} waited, {left} are left");
    drop(gate);
    settle_now(WHY_MOST);
    assert!(!landed_let_go(std::time::Duration::from_millis(50)), "the lander still has a flight in hand");
    LANDER_HELD.store(false, Ordering::Relaxed);
    assert!(landed_let_go(std::time::Duration::from_secs(20)));
    assert_eq!(lists_out()[..2], [0, 0]);
    // SAFETY: a plain query.
    unsafe { host.device.GetDeviceRemovedReason() }.expect("the device is still there");
    assert_eq!(said(), []);
}

/// A list its submission names twice runs twice from the one object, which goes back after both.
/// (The debug layer objects to the naming, as D3D12 has no list on the card twice; nothing else.)
#[test]
#[ignore = "the software device and the debug layer: LARP_WARP=1 LARP_D3D12_DEBUG=1; run alone"]
fn a_list_named_twice_keeps_its_object_for_both() {
    let host = listened();
    let words = Words::new(host);
    let titles = [test_list_on_card(), test_list_on_card()];
    for &t in &titles {
        host_list(t).unwrap().close();
    }
    let gate = Gate::shut(host);
    for round in 0..4 {
        record(&words, titles[0], 2 * round);
        record(&words, titles[1], 2 * round + 1);
        send(host, &[titles[0], titles[1], titles[0]]);
        assert!(titles.iter().all(|&t| host_list(t).unwrap().sent_as().is_none()));
    }
    drop(gate);
    settle_now(WHY_MOST);
    let there = words.there();
    assert!(there[..8].iter().all(|&there| there) && !there[8..].iter().any(|&there| there), "{there:?}");
    let said: Vec<i32> = said().into_iter().map(|(id, _)| id).collect();
    assert_eq!(said, [D3D12_MESSAGE_ID_COMMAND_LIST_SYNC.0; 4]);
}

/// Given back whole, a closed list's object is for the next list; one still open goes, and what
/// the next list takes opens.
#[test]
#[ignore = "the software device and the debug layer: LARP_WARP=1 LARP_D3D12_DEBUG=1; run alone"]
fn an_open_list_given_back_is_not_for_others() {
    let host = listened();
    let words = Words::new(host);
    for closed in [true, false] {
        let mut list = host.new_list().unwrap();
        words.copy(list.list(), 0);
        if closed {
            list.close();
        }
        let [alive, idle] = crate::listpool::counts();
        list.release_whole();
        assert!(list.sent_as().is_none() && list.released());
        let now = if closed { [alive, idle + 1] } else { [alive - 1, idle] };
        assert_eq!(crate::listpool::counts(), now, "closed: {closed}");
        let next = host.new_list().unwrap();
        words.copy(next.list(), 1);
        next.close();
    }
    assert_eq!(said(), []);
}

/// The lists beside a host list (what runs before it, behind it, and its late copies) go with it.
#[test]
#[ignore = "the software device and the debug layer: LARP_WARP=1 LARP_D3D12_DEBUG=1; run alone"]
fn the_lists_beside_a_sent_list_run_whole_while_their_objects_record_on() {
    let host = listened();
    let words = Words::new(host);
    // SAFETY: closed lists of ours on a queue of their type; the fence is waited for.
    let queue: ID3D12CommandQueue = unsafe {
        host.device
            .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
            .unwrap()
    };
    // SAFETY: as above.
    let fence: ID3D12Fence = unsafe { host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap() };
    unsafe { queue.Wait(&fence, 1) }.unwrap();
    let mut flights = Vec::new();
    let mut alive = Vec::new();
    for round in 0..6 {
        let mut list = host.new_list().unwrap();
        words.copy(list.list(), 4 * round);
        list.close();
        let sides: Vec<Option<ID3D12CommandList>> = [LEASE_PRELUDE, LEASE_LATE, LEASE_BEHIND]
            .iter()
            .enumerate()
            .map(|(n, &side)| list.record_side(side, "a test's", |l| words.copy(l, 4 * round + n + 1)).unwrap().cast().ok())
            .collect();
        let [before, late, behind] = sides.try_into().unwrap();
        // SAFETY: as above.
        unsafe { queue.ExecuteCommandLists(&[before, late, list.object().cast().ok(), behind]) };
        list.give_objects();
        assert!(list.sent_as().is_none() && !list.released(), "its allocators stay with it");
        flights.push(list);
        alive.push(crate::listpool::counts()[0]);
    }
    assert!(alive.iter().all(|&a| a == alive[0]), "{alive:?}");
    // SAFETY: as above.
    unsafe {
        fence.Signal(1).unwrap();
        queue.Signal(&fence, 2).unwrap();
        fence.SetEventOnCompletion(2, HANDLE::default()).unwrap();
    }
    let there = words.there();
    assert!(there[..24].iter().all(|&there| there) && !there[24..].iter().any(|&there| there), "{there:?}");
    assert_eq!(said(), []);
    // And the layer does say so of an allocator that is reset too early.
    // SAFETY: as above; the software device takes the early reset.
    unsafe {
        queue.Wait(&fence, 3).unwrap();
        let (allocator, list) = host.own_pair().unwrap();
        allocator.Reset().unwrap();
        list.Reset(&allocator, None).unwrap();
        words.copy(&list, 100);
        list.Close().unwrap();
        queue.ExecuteCommandLists(&[list.cast().ok()]);
        let early = allocator.Reset();
        fence.Signal(3).unwrap();
        queue.Signal(&fence, 4).unwrap();
        fence.SetEventOnCompletion(4, HANDLE::default()).unwrap();
        let said = said();
        eprintln!("an allocator reset too early: {early:?}, {said:?}");
        assert!(said.iter().any(|(_, text)| text.contains("allocator")), "{said:?}");
    }
}

/// What a list of [`buffers_go_from_list_to_list_across_the_queues`] writes: its budget's words, added to; arguments, and
/// how many groups ran by them; and all of it where the CPU reads it.
const BUFFERS_BACK: &str = "
    RWByteAddressBuffer budget : register(u0);
    RWByteAddressBuffer args : register(u1);
    RWByteAddressBuffer told : register(u2);
    cbuffer k : register(b0) { uint words; uint mark; uint step; uint at; }
    [numthreads(1, 1, 1)] void main(uint3 g : SV_GroupID) {
        uint was;
        if (step == 0) {
            for (uint i = 0; i < words; i++) budget.InterlockedAdd(4 * i, mark + i);
            args.Store3(at, uint3(mark % 7 + 1, 1, 1));
        } else if (step == 1) {
            told.InterlockedAdd(4 * words, 1, was);
        } else {
            for (uint i = 0; i < words; i++) told.Store(4 * i, budget.Load(4 * i));
            told.Store3(4 * words + 4, args.Load3(at));
        }
    }";

/// Lists that ran hand their indirect budget and argument buffers on, from the graphics queue to the compute queue and
/// back, by the layer's own sending and landing. The graphics queue stands for [`HELD`] rounds at a time, so that lists wait to
/// run, holding theirs, while others record: each list finds its words zeroed, its
/// arguments its own, also where it outgrew its first buffer.
#[test]
#[ignore = "a check of the card, or the software device with LARP_WARP=1; the debug layer: LARP_D3D12_DEBUG=1; run alone"]
fn buffers_go_from_list_to_list_across_the_queues() {
    use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
    use windows::core::s;
    const WORDS: usize = crate::indirect::BUDGET_WORDS;
    let host = listened();
    println!("on {}", crate::softdevice::name(&host.device));
    // SAFETY: plain creations.
    let (root, pipeline, signature) = unsafe {
        let uav = |n| D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_UAV,
            Anonymous: D3D12_ROOT_PARAMETER_0 { Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: n, RegisterSpace: 0 } },
            ..Default::default()
        };
        let constants = D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER_0 { Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: 0, Num32BitValues: 4 } },
            ..Default::default()
        };
        let params = [uav(0), uav(1), uav(2), constants];
        let desc = D3D12_ROOT_SIGNATURE_DESC { NumParameters: 4, pParameters: params.as_ptr(), ..Default::default() };
        let mut blob = None;
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None).unwrap();
        let blob = blob.unwrap();
        let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
        let root: ID3D12RootSignature = host.device.CreateRootSignature(0, bytes).unwrap();
        let mut code = None;
        D3DCompile(BUFFERS_BACK.as_ptr().cast(), BUFFERS_BACK.len(), None, None, None, s!("main"), s!("cs_5_1"), 0, 0, &mut code, None).unwrap();
        let code = code.unwrap();
        let mut pso = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::ManuallyDrop::new(Some(root.clone())),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.GetBufferPointer(), BytecodeLength: code.GetBufferSize() },
            ..Default::default()
        };
        let pipeline: ID3D12PipelineState = host.device.CreateComputePipelineState(&pso).unwrap();
        std::mem::ManuallyDrop::drop(&mut pso.pRootSignature);
        let dispatch = D3D12_INDIRECT_ARGUMENT_DESC { Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH, ..Default::default() };
        let desc = D3D12_COMMAND_SIGNATURE_DESC { ByteStride: 12, NumArgumentDescs: 1, pArgumentDescs: &dispatch, NodeMask: 0 };
        let mut signature: Option<ID3D12CommandSignature> = None;
        host.device.CreateCommandSignature(&desc, None, &mut signature).unwrap();
        (root, pipeline, signature.unwrap())
    };
    let bytes = 4 * (WORDS as u64 + 4);
    // (Of the host's queues, the one the title's compute lists run on: the graphics queue where the host has but one for all.)
    let compute = crate::queues::for_kind(2);
    println!("the title's compute lists run on the {} queue", crate::queues::name(compute));
    let titles: Vec<This> = (0..3).map(|n| if n == 1 { test_compute_list_on_card() } else { test_list_on_card() }).collect();
    titles.iter().for_each(|&t| host_list(t).unwrap().close());
    let (mut told, mut budgets, mut arguments) = (Vec::new(), std::collections::BTreeSet::new(), std::collections::BTreeSet::new());
    /// Rounds of three lists each.
    const HELD: u32 = 40;
    let (mut gate, mut most) = (None, 0);
    for round in 0..10 * HELD {
        gate.get_or_insert_with(|| Gate::shut(host));
        // Graphics, compute, graphics: three lists of the title's, a submission each.
        for (n, &t) in titles.iter().enumerate() {
            let mark = (round * 3 + n as u32 + 1) * 1000;
            reset_written(t, std::ptr::null(), std::ptr::null());
            let list = host_list(t).unwrap();
            let out = host.uav_buffer(Pool::Bind, bytes).unwrap();
            let back = host.read_back_buffer(Pool::Bind, bytes).unwrap();
            let budget = list.budget().expect("a budget");
            // In every fourth round one outgrows its first buffer, which its executions still fetch from.
            let mut places = vec![list.indirect_slot(256).expect("a place")];
            // SAFETY: a plain query.
            let whole = unsafe { places[0].0.GetDesc() }.Width;
            if round % 4 == 0 && whole < 1 << 20 {
                places.push(list.indirect_slot(whole).expect("a larger buffer"));
                assert_ne!(places[0].0.as_raw(), places[1].0.as_raw());
            }
            budgets.insert(budget);
            list.noted_barrier();
            // SAFETY: an open list; its own buffers, kept by it or here until all has run.
            unsafe {
                let l = list.list7();
                let state = |b: &ID3D12Resource, from, to| l.ResourceBarrier(&[transition(b, from, to)]);
                let (uav, fetch, src) =
                    (D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT, D3D12_RESOURCE_STATE_COPY_SOURCE);
                l.SetComputeRootSignature(&root);
                l.SetPipelineState(&pipeline);
                l.SetComputeRootUnorderedAccessView(0, budget);
                l.SetComputeRootUnorderedAccessView(2, out.GetGPUVirtualAddress());
                let step = |step: u32, at: u64| {
                    let k = [WORDS as u32, mark, step, at as u32];
                    l.SetComputeRoot32BitConstants(3, 4, k.as_ptr().cast(), 0);
                };
                let all = D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() };
                for (args, at) in &places {
                    arguments.insert(args.GetGPUVirtualAddress());
                    l.SetComputeRootUnorderedAccessView(1, args.GetGPUVirtualAddress());
                    step(0, *at);
                    l.Dispatch(1, 1, 1);
                    l.ResourceBarrier(&[all.clone()]);
                }
                for (args, at) in &places {
                    state(args, uav, fetch);
                    // (The program names no arguments in this step; the view stays off the buffer it fetches from.)
                    l.SetComputeRootUnorderedAccessView(1, budget);
                    step(1, 0);
                    l.ExecuteIndirect(&signature, 1, args, *at, None, 0);
                    state(args, fetch, uav);
                }
                l.ResourceBarrier(&[all]);
                let (args, at) = &places[places.len() - 1];
                l.SetComputeRootUnorderedAccessView(1, args.GetGPUVirtualAddress());
                step(2, *at);
                l.Dispatch(1, 1, 1);
                state(&out, uav, src);
                l.CopyBufferRegion(&back, 0, &out, 0, bytes);
            }
            list.close();
            told.push((mark, places.len() as u32, out, back));
            let (taken, order) = detach(&[t]);
            host.execute_late(taken, order, if n == 1 { compute } else { crate::queues::GRAPHICS }, [0; 2]);
        }
        most = most.max(lists_out()[0]);
        if round % HELD == HELD - 1 {
            drop(gate.take());
            // (Every other time the next lists record while these run.)
            if round % (2 * HELD) == 2 * HELD - 1 {
                settle_now(WHY_MOST);
            }
        }
    }
    drop(gate);
    settle_now(WHY_MOST);
    // SAFETY: a plain query.
    unsafe { host.device.GetDeviceRemovedReason() }.expect("the device is still there");
    for (mark, places, _, back) in &told {
        let mut data = std::ptr::null_mut();
        // SAFETY: a read-back buffer of that size, its list waited for.
        let words = unsafe {
            back.Map(0, None, Some(&mut data)).unwrap();
            let words = std::slice::from_raw_parts(data.cast::<u32>(), WORDS + 4).to_vec();
            back.Unmap(0, None);
            words
        };
        let groups = mark % 7 + 1;
        for (i, &word) in words[..WORDS].iter().enumerate() {
            assert_eq!(word, places * (mark + i as u32), "list {mark}, word {i}: not zeroed, or another's");
        }
        assert_eq!(words[WORDS..], [places * groups, groups, 1, 1], "list {mark}: groups that ran, and its arguments");
    }
    assert!(most >= 100, "lists waited to run: {most}");
    println!("{} lists on two queues, {most} in flight at most: {} budgets, {} argument buffers; {}", told.len(), budgets.len(), arguments.len(), crate::budgets::line());
    if crate::budgets::back() {
        // (Twice as many as wait may be out: every other time the next record while those run.)
        assert!(budgets.len() as u64 <= 2 * most + 64 && budgets.len() * 3 < told.len(), "they were handed on");
    }
    // (The words copied out for the CPU too are of a buffer that one queue alone writes: message 1047 else.)
    let said = said();
    let by_two = said.iter().filter(|(id, _)| *id == 1047).count();
    println!("debug layer: {by_two} times a buffer written by two queues, {} other errors", said.len() - by_two);
    assert!(said.is_empty(), "{:?}", &said[..said.len().min(3)]);
}
