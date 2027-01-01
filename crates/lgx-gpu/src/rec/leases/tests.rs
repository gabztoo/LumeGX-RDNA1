use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU32};

use lgx_vk::HostBuffer;

use super::*;
use crate::obj::list::{self, state, tables};
use crate::obj::{IID_UNKNOWN, This};
use crate::rec::gate::Segment;
use crate::tex::on_card::Card;

type Fake = Model<u32, u32>;

/// Opens without a driver: pools and command buffers are numbered as they are made, a buffer's pool in its hundreds.
#[derive(Default)]
struct Driver {
    pools: u32,
    buffers: u32,
}

impl Driver {
    fn open(&mut self, m: &mut Fake, owner: u64, first: bool) -> u32 {
        let (pools, buffers) = (&mut self.pools, &mut self.buffers);
        let make = || {
            *pools += 1;
            Some(*pools)
        };
        let more = |pool| {
            *buffers += 1;
            Some(pool * 1000 + *buffers)
        };
        m.open(owner, first, make, more).unwrap()
    }
}

fn pool(c: u32) -> u32 {
    c / 1000
}

fn finish(m: &mut Fake, empty: impl IntoIterator<Item = (usize, u32)>) -> Vec<u32> {
    empty.into_iter().map(|(slot, p)| (m.reset(slot, Instant::now()), p).1).collect()
}

#[test]
fn a_pool_has_one_list_open_at_a_time() {
    let (mut m, mut d) = (Fake::new(8), Driver::default());
    let (a, b) = (d.open(&mut m, 1, false), d.open(&mut m, 2, false));
    assert_ne!(pool(a), pool(b), "both are open");
    let batch = d.open(&mut m, 1, false);
    assert_eq!(pool(batch), pool(a), "a list's second one is recorded by the same thread");
    assert!(m.close(a).is_none());
    let c = d.open(&mut m, 3, false);
    assert!(pool(c) != pool(a) && pool(c) != pool(b), "the batch is open still");
    assert!(m.close(batch).is_none());
    assert_eq!(pool(d.open(&mut m, 4, false)), pool(a), "closed: the next list goes there");
    assert!(m.close(a).is_none(), "closed twice: nothing");
}

#[test]
fn a_pool_is_reset_only_when_every_lease_is_back() {
    let (mut m, mut d) = (Fake::new(3), Driver::default());
    let all: Vec<u32> = (1..=4).map(|owner| {
        let c = d.open(&mut m, owner, false);
        assert!(m.close(c).is_none());
        c
    }).collect();
    assert!(all[..3].iter().all(|&c| pool(c) == pool(all[0])) && pool(all[3]) != pool(all[0]), "three to a pool: {all:?}");
    assert!(m.give_back(1).is_empty());
    assert!(m.give_back(3).is_empty());
    // (The second owner's list may be executed again until its allocator is reset: nobody gets what it is in.)
    for owner in 10..30 {
        let c = d.open(&mut m, owner, false);
        assert_ne!(c, all[1]);
        assert!(m.close(c).is_none());
        let empty = m.give_back(owner);
        finish(&mut m, empty);
    }
    let empty = m.give_back(2);
    assert_eq!(finish(&mut m, empty), [pool(all[0])]);
    assert_eq!(d.open(&mut m, 40, false), all[0], "its command buffers go round");
    assert!(m.give_back(99).is_empty(), "an owner that had no list");
}

/// The title resets or frees an allocator with a list of it still open: the pool stays that list's until it is closed.
#[test]
fn a_list_left_open_keeps_its_pool() {
    let (mut m, mut d) = (Fake::new(8), Driver::default());
    let left = d.open(&mut m, 1, false);
    assert!(m.give_back(1).is_empty(), "open still");
    // The same allocator after its reset, and another.
    for owner in [2, 3] {
        assert_ne!(pool(d.open(&mut m, owner, false)), pool(left));
    }
    let empty = m.close(left);
    assert_eq!(finish(&mut m, empty), [pool(left)]);
    assert_eq!(d.open(&mut m, 4, false), left);
}

#[test]
fn allocators_never_reset_have_pools_of_their_own() {
    let (mut m, mut d) = (Fake::new(8), Driver::default());
    let kept = d.open(&mut m, 1, true);
    assert!(m.close(kept).is_none());
    let usual = d.open(&mut m, 2, false);
    assert!(m.close(usual).is_none());
    assert_ne!(pool(usual), pool(kept));
    let another = d.open(&mut m, 3, true);
    assert_eq!(pool(another), pool(kept));
    // A free pool serves either kind.
    let empty = m.give_back(2);
    finish(&mut m, empty);
    let next = d.open(&mut m, 4, true);
    assert_eq!(pool(next), pool(usual), "the other of its kind is open");
}

#[test]
fn pools_nobody_needed_for_long_go() {
    let (mut m, mut d) = (Fake::new(1), Driver::default());
    let owners = 1..=SPARE as u64 + 3;
    for owner in owners.clone() {
        let c = d.open(&mut m, owner, false);
        assert!(m.close(c).is_none());
    }
    for owner in owners {
        let empty = m.give_back(owner);
        finish(&mut m, empty);
    }
    let now = Instant::now();
    assert!(m.idle(now).is_none(), "not for long");
    let last = d.open(&mut m, 50, false);
    assert_eq!(pool(last), SPARE as u32 + 3, "the last one freed is taken first");
    let gone: Vec<_> = std::iter::from_fn(|| m.idle(now + IDLE)).collect();
    assert_eq!(gone, [(1, 1), (2, 1)], "the first ones freed, with their command buffers");
    assert_eq!(m.free.len(), SPARE);
    // A place that is empty now is used again.
    (0..SPARE as u64 + 1).for_each(|k| _ = d.open(&mut m, 60 + k, false));
    assert_eq!(m.pools.len(), SPARE + 3);
}

#[test]
fn a_refused_pool_or_command_buffer_leaves_nothing_behind() {
    let (mut m, mut d) = (Fake::new(8), Driver::default());
    assert!(m.open(1, false, || None, |_| Some(1)).is_none());
    assert!(m.pools.is_empty() && m.closed.is_empty());
    assert!(m.open(1, false, || Some(7), |_| None).is_none());
    assert_eq!((m.free.len(), m.open.len()), (1, 0), "the pool is there for the next");
    assert_eq!(pool(d.open(&mut m, 2, false)), 7, "taken with its first command buffer");
    assert_eq!((d.pools, d.buffers), (0, 1));
}

/// Threads that record, submit and reset as they please: no pool has two threads in it, none is reset with a command
/// buffer in it that is not done, and no command buffer is handed out while somebody has it.
#[test]
fn threads_never_meet_in_a_pool() {
    const THREADS: u64 = 6;
    let m = Mutex::new(Fake::new(4));
    let (pools, buffers) = (AtomicU32::new(0), AtomicU32::new(0));
    let recording: Vec<AtomicBool> = (0..500).map(|_| AtomicBool::new(false)).collect();
    let live = Mutex::new(HashSet::new());
    let next = AtomicU64::new(1);
    let reset = |empty: Vec<(usize, u32)>| {
        for (slot, p) in empty {
            assert!(!recording[p as usize].swap(true, Ordering::AcqRel), "reset while a thread records in it");
            assert!(!live.lock().unwrap().iter().any(|&c| pool(c) == p), "reset with a command buffer still in use");
            recording[p as usize].store(false, Ordering::Release);
            m.lock().unwrap().reset(slot, Instant::now());
        }
    };
    std::thread::scope(|s| {
        for t in 0..THREADS {
            let (m, live, recording, next, reset, pools, buffers) = (&m, &live, &recording, &next, &reset, &pools, &buffers);
            s.spawn(move || {
                let mut seed = t + 1;
                let mut random = |n: u64| {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    (seed >> 33) % n
                };
                let make = || Some(pools.fetch_add(1, Ordering::Relaxed) + 1);
                let more = |p: u32| Some(p * 1000 + buffers.fetch_add(1, Ordering::Relaxed) % 1000);
                // A ring of allocators: the name of each until its reset, and its command buffers.
                let mut ring: Vec<(u64, Vec<u32>)> = (0..12).map(|_| (next.fetch_add(1, Ordering::Relaxed), Vec::new())).collect();
                for round in 0..6000 {
                    let at = round % ring.len();
                    let (owner, held) = &mut ring[at];
                    // (One in eight stays as it is for now, as a list that is executed again.)
                    if random(8) != 0 {
                        live.lock().unwrap().retain(|c| !held.contains(c));
                        held.clear();
                        let old = std::mem::replace(owner, next.fetch_add(1, Ordering::Relaxed));
                        let empty = m.lock().unwrap().give_back(old);
                        reset(empty);
                    }
                    let open: Vec<u32> = (0..1 + random(2)).map(|_| m.lock().unwrap().open(*owner, false, make, more).unwrap()).collect();
                    let p = pool(open[0]) as usize;
                    assert!(open.iter().all(|&c| pool(c) as usize == p));
                    assert!(!recording[p].swap(true, Ordering::AcqRel), "two threads in pool {p}");
                    for &c in &open {
                        assert!(live.lock().unwrap().insert(c), "{c} is somebody's");
                        held.push(c);
                    }
                    if random(16) == 0 {
                        std::thread::yield_now();
                    }
                    recording[p].store(false, Ordering::Release);
                    for &c in &open {
                        assert!(m.lock().unwrap().close(c).is_none());
                    }
                }
                for (owner, held) in ring {
                    live.lock().unwrap().retain(|c| !held.contains(c));
                    let empty = m.lock().unwrap().give_back(owner);
                    reset(empty);
                }
            });
        }
    });
    let m = m.into_inner().unwrap();
    assert!(m.open.is_empty() && m.closed.is_empty() && m.free.len() == m.pools.len(), "all came back");
    println!("{} pools for {} allocators", m.pools.len(), THREADS * 12);
}

/// One of the title's allocators or lists, called as the title does.
struct Object(This);

impl Object {
    fn allocator() -> Object {
        let mut out: This = std::ptr::null();
        assert_eq!(list::create_allocator(std::ptr::null(), 0, &IID_UNKNOWN, &mut out), 0);
        Object(out)
    }

    /// A closed list.
    fn list(on: &Object) -> Object {
        let l = Object::open_list(on);
        l.close();
        l
    }

    fn open_list(on: &Object) -> Object {
        let mut out: This = std::ptr::null();
        assert_eq!(list::create_list(std::ptr::null(), 0, 0, on.0, std::ptr::null(), &IID_UNKNOWN, &mut out), 0);
        Object(out)
    }

    fn close(&self) {
        // SAFETY: slot 9 of a list is `Close(this)`.
        let f: extern "system" fn(This) -> i32 = unsafe { std::mem::transmute(tables().0.0[9]) };
        assert_eq!(f(self.0), 0);
    }

    fn open_on(&self, allocator: &Object) {
        // SAFETY: slot 10 of a list is `Reset(this, allocator, pipeline)`.
        let f: extern "system" fn(This, This, This) -> i32 = unsafe { std::mem::transmute(tables().0.0[10]) };
        assert_eq!(f(self.0, allocator.0, std::ptr::null()), 0);
    }

    fn reset_allocator(&self) {
        // SAFETY: slot 8 of an allocator is `Reset(this)`.
        let f: extern "system" fn(This) -> i32 = unsafe { std::mem::transmute(tables().2.0[8]) };
        assert_eq!(f(self.0), 0);
    }

    fn free(self, allocator: bool) {
        let slot = if allocator { tables().2.0[2] } else { tables().0.0[2] };
        // SAFETY: slot 2 of both is `Release(this)`.
        let f: extern "system" fn(This) -> u32 = unsafe { std::mem::transmute(slot) };
        assert_eq!(f(self.0), 0);
    }

    /// The command buffer of an open list, with work to come.
    fn records(&self) -> vk::CommandBuffer {
        let s = state(self.0);
        s.work = true;
        s.recording().unwrap()
    }
}

fn wait_all() {
    let q = crate::sub::queues().unwrap();
    for (queue, point) in q.tails() {
        assert!(q.wait_point(queue, point, Duration::from_secs(10)));
    }
}

/// Three threads record thousands of the title's lists on allocators they use in turn, and submit them to two queues;
/// some lists have two command buffers open at once, one a thread is recorded once and executed again and again, and some
/// are left open. Every list's own words arrive.
#[test]
fn lists_from_three_threads_do_what_they_were_recorded_for() {
    const ROUNDS: usize = 1500;
    const RING: usize = 24;
    let Some(card) = Card::get() else { return };
    let title = crate::obj::host().unwrap();
    let compute = title.open_queue(crate::sub::COMPUTE).unwrap();
    let buffer = |words: usize| {
        let b = HostBuffer::new(&card.host.dev, words as u64 * 4, vk::BufferUsageFlags::TRANSFER_DST | vk::BufferUsageFlags::TRANSFER_SRC, false).unwrap();
        // SAFETY: the buffer's words, before the card runs.
        unsafe { b.ptr.write_bytes(0, words * 4) };
        b
    };
    // Three words a list, and one a thread that the list executed again sets.
    let (out, marks) = (buffer(3 * ROUNDS * 3), buffer(3));
    let raw = (out.buffer, marks.buffer);
    let d = &card.host.dev.raw;
    let left = Mutex::new(Vec::new());
    let most = AtomicUsize::new(0);
    let value = |t: usize, k: usize, w: usize| (0x1000_0000 * (t + 1) + 4 * k + w) as u32;
    std::thread::scope(|s| {
        for t in 0..3 {
            let (left, most) = (&left, &most);
            s.spawn(move || {
                let queue = if t == 2 { compute } else { 0 };
                // SAFETY: recording command buffers of lists of this thread; words inside live buffers.
                let fill = |cb, b, word: usize, v| unsafe { d.cmd_fill_buffer(cb, b, word as u64 * 4, 4, v) };
                let barrier = |cb| crate::tex::image::full_barrier(d, cb);
                let own = Object::allocator();
                let again = Object::list(&own);
                again.open_on(&own);
                let cb = again.records();
                barrier(cb);
                fill(cb, raw.1, t, 0xA000 + t as u32);
                barrier(cb);
                again.close();
                let ring: Vec<(Object, Object)> = (0..RING).map(|_| {
                    let a = Object::allocator();
                    let l = Object::list(&a);
                    (a, l)
                }).collect();
                for k in 0..ROUNDS {
                    let (a, l) = &ring[k % RING];
                    a.reset_allocator();
                    l.open_on(a);
                    let at = 3 * (t * ROUNDS + k);
                    let mut cb = l.records();
                    fill(cb, raw.0, at, value(t, k, 0));
                    if k % 3 == 0 {
                        // As a mesh stream cuts a list: the part before, a batch, and the part behind recorded beside it.
                        let s = state(l.0);
                        let old = s.take_recording().unwrap();
                        assert!(crate::rec::close_host_list(old));
                        let alloc = list::allocator_of(l.0);
                        let (batch, new) = (crate::rec::open_host_list(0, alloc).unwrap(), crate::rec::open_host_list(0, alloc));
                        s.record_into(new);
                        s.segs.extend([old, batch].map(|list| Segment { list, gates: Vec::new(), marks: Vec::new(), ends: false }));
                        cb = l.records();
                        fill(cb, raw.0, at + 1, value(t, k, 1));
                        fill(batch, raw.0, at + 2, value(t, k, 2));
                        assert!(crate::rec::close_host_list(batch));
                    } else {
                        fill(cb, raw.0, at + 1, value(t, k, 1));
                    }
                    let marked = k % 8 == 1;
                    if marked {
                        // SAFETY: as `fill`.
                        unsafe { d.cmd_copy_buffer(cb, raw.1, raw.0, &[vk::BufferCopy { src_offset: t as u64 * 4, dst_offset: (at as u64 + 2) * 4, size: 4 }]) };
                        barrier(cb);
                        fill(cb, raw.1, t, 0);
                    }
                    l.close();
                    if marked && k % 3 != 0 {
                        title.execute(queue, &[again.0, l.0]);
                    } else {
                        title.execute(queue, &[l.0]);
                    }
                    if k % 50 == 7 {
                        // Left open: freed so, or opened anew once its allocator was reset, and that freed.
                        let a = Object::allocator();
                        let x = Object::open_list(&a);
                        left.lock().unwrap().push(x.records());
                        x.free(false);
                        // (An allocator with a pool of its own takes the open command buffer with it: no such list there.)
                        if on() {
                            let b = Object::allocator();
                            let y = Object::open_list(&b);
                            left.lock().unwrap().push(y.records());
                            b.reset_allocator();
                            b.free(true);
                            y.open_on(&a);
                            y.close();
                            y.free(false);
                        }
                        a.free(true);
                    }
                    most.fetch_max(POOLS.load(Ordering::Relaxed), Ordering::Relaxed);
                }
                // (The card may still run them.)
                wait_all();
                ring.into_iter().chain([(own, again)]).for_each(|(a, l)| {
                    l.free(false);
                    a.free(true);
                });
            });
        }
    });
    // SAFETY: the buffer's words; the card is done with them.
    let got = unsafe { std::slice::from_raw_parts(out.ptr.cast::<u32>(), 3 * ROUNDS * 3) };
    for (k, words) in got.chunks_exact(3).enumerate() {
        let (t, k) = (k / ROUNDS, k % ROUNDS);
        let third = match (k % 3 == 0, k % 8 == 1) {
            (true, false) => Some(value(t, k, 2)),
            (false, true) => Some(0xA000 + t as u32),
            (false, false) => Some(0),
            (true, true) => None,
        };
        assert_eq!(words[..2], [value(t, k, 0), value(t, k, 1)], "list {k} of thread {t}");
        assert!(third.is_none_or(|v| v == words[2]), "list {k} of thread {t}: {words:x?}");
    }
    if on() {
        let left = left.lock().unwrap();
        assert!([0, 1].iter().all(|&card| left.iter().all(|cb| !shared(card).open.contains_key(cb))), "lists left open gave their pools back");
    }
    println!("shared {}: at most {} pools alive for {} allocators", on(), most.into_inner(), 3 * (RING + 1));
}

/// The card memory the driver takes for 432 allocators used in turn, a frame's work at a time: run once with
/// `LGX_SHARED_POOLS=0` and once with 1, `-- --ignored --nocapture`, on an idle machine.
#[test]
#[ignore = "a measurement"]
fn command_memory() {
    const ALLOCATORS: usize = 432;
    /// Of a frame: lists, the command buffers of each, and the steps in each of those.
    const FRAME: [usize; 3] = [100, 5, 16];
    let Some(card) = Card::get() else { return };
    let host = card.host;
    let title = crate::obj::host().unwrap();
    let Some(heap) = host.dev.heap.as_ref() else { return println!("skipped: no descriptor heaps") };
    let src = "#version 460\nlayout(local_size_x = 1) in;\nlayout(push_constant) uniform P { uint w[48]; } p;\nvoid main() { if (p.w[47] == 77u) barrier(); }".to_owned();
    let step = crate::rec::on_card::pipeline(host, &[(vk::ShaderStageFlags::COMPUTE, "comp", src)]);
    let used = || host.dev.heap_budgets().iter().filter(|h| h.2).map(|h| h.0 >> 20).sum::<u64>();
    let base = used();
    let say = |what: &str| println!("shared {}: {what}: {} MiB more on the card, {} pools, {} command buffers", on(), used() as i64 - base as i64, POOLS.load(Ordering::Relaxed), BUFFERS.load(Ordering::Relaxed));
    let ring: Vec<(Object, Object)> = (0..ALLOCATORS).map(|_| {
        let a = Object::allocator();
        let l = Object::list(&a);
        (a, l)
    }).collect();
    say("allocators made");
    let mut at = 0;
    let mut cpu = Duration::ZERO;
    let mut frame = |k: usize| {
        for n in 0..FRAME[0] {
            let (a, l) = &ring[at % ALLOCATORS];
            at += 1;
            a.reset_allocator();
            l.open_on(a);
            // (Some lists are much longer than others.)
            let steps = FRAME[2] * if (k * FRAME[0] + n) % 23 == 0 { 20 } else { 1 };
            for part in 0..FRAME[1] {
                let mut words = [part as u32; 48];
                let cb = l.records();
                for i in 0..steps {
                    words[0] = i as u32;
                    // SAFETY: a recording command buffer; a compute pipeline whose words are pushed.
                    unsafe {
                        host.dev.raw.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, step.raw);
                        lgx_vk::spirv::push(heap, cb, &words);
                        host.dev.raw.cmd_dispatch(cb, 1, 1, 1);
                    }
                }
                if part + 1 < FRAME[1] {
                    let s = state(l.0);
                    let old = s.take_recording().unwrap();
                    assert!(crate::rec::close_host_list(old));
                    s.segs.push(Segment { list: old, gates: Vec::new(), marks: Vec::new(), ends: false });
                    let new = crate::rec::open_host_list(0, list::allocator_of(l.0));
                    s.record_into(new);
                }
            }
            l.close();
            title.execute(0, &[l.0]);
        }
    };
    for k in 0..60 {
        let from = Instant::now();
        frame(k);
        if k >= 20 {
            cpu += from.elapsed();
        }
        if [0, 4, 19, 59].contains(&k) {
            say(&format!("frame {}", k + 1));
        }
    }
    println!("{:.2} ms of the CPU a frame", cpu.as_secs_f64() * 1e3 / 40.0);
    wait_all();
    std::thread::sleep(IDLE + Duration::from_secs(1));
    // (Two rounds of the ring, at a slower pace: pools that were needed only for the load go.)
    (60..70).for_each(|k| {
        frame(k);
        wait_all();
    });
    say("after a rest");
    wait_all();
    ring.into_iter().for_each(|(a, l)| {
        l.free(false);
        a.free(true);
    });
    say("allocators freed");
}
