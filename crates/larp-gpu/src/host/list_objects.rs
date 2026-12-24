//! List objects given back when they were sent (`crate::listpool`), on a device whose queue
//! stands: the same few objects record on while the lists they were sent as wait to run, and all
//! of those run whole. On the software device, with the debug layer's word on it:
//! `LARP_WARP=1 LARP_D3D12_DEBUG=1 cargo test --release -p larp-gpu --lib host::list_objects -- --ignored --test-threads=1 --nocapture`

use std::ffi::c_void;

use windows::core::PCSTR;

use super::*;
use crate::hostmem::Pool;
use crate::list::{detach, host_list, reset_written, test_list_on_card};
use crate::object::This;

static SAID: Mutex<Vec<(i32, String)>> = Mutex::new(Vec::new());

unsafe extern "system" fn message(
    _: D3D12_MESSAGE_CATEGORY,
    severity: D3D12_MESSAGE_SEVERITY,
    id: D3D12_MESSAGE_ID,
    text: PCSTR,
    _: *mut c_void,
) {
    if severity.0 <= D3D12_MESSAGE_SEVERITY_ERROR.0 {
        // SAFETY: the layer's text ends in a zero.
        let text = unsafe { text.to_string() }.unwrap_or_default();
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
