//! One host pipeline object for equal ones.
//!
//! Many of the title's pipelines come out equal on the host: the compute half of a mesh pipeline
//! run as records depends on its mesh program alone, and different programs of the title translate
//! to the same code. Each had an object of its own, with the driver's memory for it. Now the
//! second one asked for gets the first one's object while that lives.
//!
//! - Equal is by the name of its file on disk (`super::blobs::name`): 128 bits of a BLAKE3 hash of
//!   all the host is told of it, root signature, code of every stage and state, each with its
//!   length. The files have been found by it alone from the start, and two of 100,000 pipelines
//!   meet by chance once in 10^28; so the parts are not kept to be compared again.
//! - An object lives as long as a pipeline of the title's that uses it ([`Held`]). A list that
//!   recorded with it holds the host's object itself (`HostList::keep`) until the card is done with
//!   it, as before: one asked for again after its last user went is another object.
//! - Threads that ask for one at the same time make it once: the others wait for the first.
//!   The one that makes it may be a worker at the lowest priority with a draw behind it: whoever
//!   waits raises it first ([`Slot`]). One that was refused is not remembered, whoever asks next tries again.
//! - On an NVIDIA card its first bind is made by one thread at a time ([`FirstBind`]).
//! - With one NVIDIA driver it is let go only outside of a present ([`Apart`]).
//! - The root signature stays with it: what a list compares by the pipeline's address holds for its
//!   root signature too.

use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Acquire, Ordering::Relaxed, Ordering::Release, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};

use windows::Win32::Graphics::Direct3D12::{ID3D12PipelineState, ID3D12RootSignature};

/// What an object is for, for the counts.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Of {
    /// A compute program of the title's.
    Compute,
    /// A mesh program writing records (`super::host::MeshRecords`).
    Records,
    /// Draws.
    Draws,
}

/// Counts of one [`Of`].
#[derive(Default)]
struct Counts {
    asked: AtomicU64,
    shared: AtomicU64,
    /// Now: objects, and the pipelines that use them.
    alive: AtomicU64,
    users: AtomicU64,
}

/// The turn of an object's first `SetPipelineState`. NVIDIA's driver has crashed other layers like
/// this one where two threads bound a new pipeline for the first time at once (two threads at one
/// instruction of `nvwgf2umx.dll`, reading through a null pointer; first seen and kept apart in
/// vodka, 42d8d128): it seems to finish a part of the pipeline there. With one object for many of
/// the title's pipelines two threads meet at it more easily, so the turn is the object's. Once a
/// first bind is over, one load a bind; on other cards nothing.
#[derive(Clone, Default)]
pub(crate) struct FirstBind(Option<Arc<Turn>>);

#[derive(Default)]
struct Turn {
    over: AtomicBool,
    one: Mutex<()>,
}

impl FirstBind {
    fn new(turns: bool) -> FirstBind {
        FirstBind(turns.then(Arc::default))
    }

    /// `bind`, a call of `SetPipelineState` with the object.
    #[inline]
    pub(crate) fn run<R>(&self, bind: impl FnOnce() -> R) -> R {
        match &self.0 {
            Some(turn) if !turn.over.load(Acquire) => turn.take(bind),
            _ => bind(),
        }
    }
}

impl Turn {
    #[cold]
    fn take<R>(&self, bind: impl FnOnce() -> R) -> R {
        let _one = lock(&self.one);
        let bound = crate::carry::first(bind);
        self.over.store(true, Release);
        bound
    }
}

/// Whether the card is NVIDIA's with its driver for Windows.
fn nvidia() -> bool {
    static NVIDIA: OnceLock<bool> = OnceLock::new();
    *NVIDIA.get_or_init(|| {
        crate::host::host().is_some_and(|h| h.adapter_ids().is_some_and(|ids| ids.0 == 0x10de)) && !crate::host::on_wine()
    })
}

thread_local! {
    /// The number of this thread as a worker that makes a pipeline at the lowest priority
    /// ([`at_lowest`]); 0: it is none, or not now.
    static LOWEST: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// This thread makes its next pipelines as worker `number` at the lowest priority (0: at another).
pub(super) fn at_lowest(number: usize) {
    LOWEST.set(number);
}

/// Keeps the last release of a pipeline and a present apart, where the driver needs it. NVIDIA's
/// 610.74 can stand still for good: a present holds the driver's list of compile jobs and waits
/// for one, while the release of a pipeline has that job and waits for the list (found by larp,
/// 86b6f70cb, with unasked pipelines a worker lets go). Here every last release of ours is kept
/// apart, whichever thread it is on; a list that still holds the object lets it go on its own.
/// Nothing else is taken with the turn in hand, so it stands in nobody's way but these two.
struct Apart(Option<Mutex<()>>);

impl Apart {
    fn new(driver: Option<u32>) -> Apart {
        Apart((driver == Some(61_074)).then(Mutex::default))
    }

    fn turn(&self) -> Option<MutexGuard<'_, ()>> {
        self.0.as_ref().map(lock)
    }
}

/// NVIDIA's own number of its driver (61074: 610.74), from the version Windows has (32.0.16.1074):
/// its last five digits.
fn nvidia_driver(version: i64) -> u32 {
    let part = |shift: u32| (version >> shift & 0xffff) as u32;
    part(16) % 10 * 10_000 + part(0)
}

fn apart() -> &'static Apart {
    static APART: OnceLock<Apart> = OnceLock::new();
    APART.get_or_init(|| {
        let version = crate::host::host().filter(|_| nvidia()).and_then(|h| h.caps.driver);
        Apart::new(version.map(nvidia_driver))
    })
}

/// To hold over a present of a swap chain ([`Apart`]); None where it is not needed.
pub(crate) fn present_turn() -> Option<MutexGuard<'static, ()>> {
    apart().turn()
}

/// The place of one name. A draw's thread raises the worker that makes the pipeline it waits for
/// (`super::make::raise_maker`), but that one may stand here behind another worker that makes an
/// equal one, and nobody would raise the other. So a place says who makes its object and how many
/// wait. Each side writes its own and then reads the other's, so that one of the two always sees
/// the other: the one that waits raises the maker, or the maker itself.
struct Slot<T: 'static> {
    /// Locked while its object is being made.
    object: Mutex<Weak<Live<T>>>,
    /// The worker that makes it at the lowest priority ([`LOWEST`]).
    maker: AtomicUsize,
    waiting: AtomicUsize,
}

impl<T> Slot<T> {
    fn new() -> Slot<T> {
        Slot { object: Mutex::new(Weak::new()), maker: AtomicUsize::new(0), waiting: AtomicUsize::new(0) }
    }

    /// The place in hand, its maker raised with `raise` if one has it.
    fn take(&self, raise: fn(usize)) -> MutexGuard<'_, Weak<Live<T>>> {
        match self.object.try_lock() {
            Ok(place) => return place,
            Err(std::sync::TryLockError::Poisoned(e)) => return e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {}
        }
        self.waiting.fetch_add(1, SeqCst);
        let maker = self.maker.load(SeqCst);
        if maker != 0 {
            raise(maker);
        }
        let place = lock(&self.object);
        self.waiting.fetch_sub(1, SeqCst);
        place
    }

    /// `make`, with the place in hand.
    fn make<R>(&self, raise: fn(usize), make: impl FnOnce() -> R) -> R {
        /// However it ends.
        struct Done<'a>(&'a AtomicUsize);
        impl Drop for Done<'_> {
            fn drop(&mut self) {
                self.0.store(0, SeqCst);
            }
        }
        let me = LOWEST.get();
        let _done = Done(&self.maker);
        self.maker.store(me, SeqCst);
        if me != 0 && self.waiting.load(SeqCst) != 0 {
            raise(me);
        }
        make()
    }
}

/// The live objects by name.
struct Table<T: 'static> {
    slots: Mutex<HashMap<String, Arc<Slot<T>>>>,
    counts: [Counts; 3],
    /// Its objects' first binds are made in turn.
    turns: bool,
    /// Raises a worker, by its number, to the priority of the title's own threads.
    raise: fn(usize),
    /// What an object is let go with ([`present_turn`]).
    release: fn() -> Option<MutexGuard<'static, ()>>,
}

/// An object, and where it stands.
struct Live<T: 'static> {
    object: ManuallyDrop<T>,
    name: String,
    of: Of,
    first: FirstBind,
    table: &'static Table<T>,
}

/// A user's hold on an object.
pub(super) struct Held<T: 'static>(Arc<Live<T>>);

/// A host pipeline with its root signature.
pub(super) type HeldPipeline = Held<(ID3D12PipelineState, ID3D12RootSignature)>;

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(|e| e.into_inner())
}

impl<T> Held<T> {
    /// The turn of the object's first bind.
    pub(super) fn first(&self) -> &FirstBind {
        &self.0.first
    }
}

impl<T> std::ops::Deref for Held<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0.object
    }
}

impl<T> Drop for Held<T> {
    fn drop(&mut self) {
        self.0.table.counts[self.0.of as usize].users.fetch_sub(1, Relaxed);
    }
}

impl<T> Drop for Live<T> {
    fn drop(&mut self) {
        {
            let _turn = (self.table.release)();
            // SAFETY: once, here, and it is not used after.
            unsafe { ManuallyDrop::drop(&mut self.object) };
        }
        self.table.counts[self.of as usize].alive.fetch_sub(1, Relaxed);
        self.table.tidy(&self.name);
    }
}

impl<T> Table<T> {
    fn new(turns: bool, raise: fn(usize), release: fn() -> Option<MutexGuard<'static, ()>>) -> Table<T> {
        Table { slots: Mutex::default(), counts: Default::default(), turns, raise, release }
    }

    /// The object named `name`: the live one, else `make`'s; and whether it was there.
    fn ask<E>(&'static self, name: &str, of: Of, make: impl FnOnce() -> Result<T, E>) -> Result<(Held<T>, bool), E> {
        let counts = &self.counts[of as usize];
        counts.asked.fetch_add(1, Relaxed);
        let slot = lock(&self.slots).entry(name.to_owned()).or_insert_with(|| Arc::new(Slot::new())).clone();
        let answer = {
            let mut place = slot.take(self.raise);
            match place.upgrade() {
                Some(live) => {
                    counts.shared.fetch_add(1, Relaxed);
                    Ok((live, true))
                }
                None => slot.make(self.raise, make).map(|object| {
                    let live = Arc::new(Live { object: ManuallyDrop::new(object), name: name.to_owned(), of, first: FirstBind::new(self.turns), table: self });
                    counts.alive.fetch_add(1, Relaxed);
                    *place = Arc::downgrade(&live);
                    (live, false)
                }),
            }
        };
        drop(slot);
        if answer.is_err() {
            self.tidy(name);
        }
        answer.map(|(live, shared)| {
            self.counts[live.of as usize].users.fetch_add(1, Relaxed);
            (Held(live), shared)
        })
    }

    /// Takes the place of `name` away if it has no object and nobody is asking for one.
    fn tidy(&self, name: &str) {
        let mut slots = lock(&self.slots);
        // (A place is taken in hand under this lock only: with one owner its own lock is free.)
        if slots.get(name).is_some_and(|slot| Arc::strong_count(slot) == 1 && lock(&slot.object).strong_count() == 0) {
            slots.remove(name);
        }
    }

    fn text(&self) -> String {
        [Of::Compute, Of::Records, Of::Draws]
            .map(|of| {
                let c = &self.counts[of as usize];
                let n = |n: &AtomicU64| n.load(Relaxed);
                let of = match of {
                    Of::Compute => "compute",
                    Of::Records => "mesh records' compute",
                    Of::Draws => "draws",
                };
                format!(
                    "{of} {} alive for {} pipelines ({} asked for, {} of them shared)",
                    n(&c.alive),
                    n(&c.users),
                    n(&c.asked),
                    n(&c.shared)
                )
            })
            .join("; ")
    }
}

fn table() -> &'static Table<(ID3D12PipelineState, ID3D12RootSignature)> {
    static TABLE: OnceLock<Table<(ID3D12PipelineState, ID3D12RootSignature)>> = OnceLock::new();
    TABLE.get_or_init(|| Table::new(nvidia(), super::make::raise_worker, present_turn))
}

/// The host pipeline named `name` (`super::blobs::name`), made with `root` by `make` unless an
/// equal one is alive.
pub(super) fn pipeline(
    name: &str,
    of: Of,
    root: &ID3D12RootSignature,
    make: impl FnOnce() -> windows::core::Result<ID3D12PipelineState>,
) -> windows::core::Result<HeldPipeline> {
    super::madelist::named(name);
    let (held, shared) = table().ask(name, of, || Ok::<_, windows::core::Error>((make()?, root.clone()))).inspect_err(|e| {
        // (by its code: the other half may have been passed over before this one was refused)
        if e.code() != windows::Win32::Foundation::E_ABORT || !super::blobs::passed_over() {
            super::madelist::unlisted();
        }
    })?;
    if shared {
        super::lost::shared();
    }
    Ok(held)
}

/// Host pipeline objects alive, the pipelines using them, asked for and shared since the start.
pub(crate) fn text() -> String {
    table().text()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new() -> &'static Table<u32> {
        Box::leak(Box::new(Table::new(true, |_| {}, || None)))
    }

    fn counts(t: &Table<u32>, of: Of) -> [u64; 4] {
        let c = &t.counts[of as usize];
        [&c.asked, &c.shared, &c.alive, &c.users].map(|n| n.load(Relaxed))
    }

    fn ok(n: u32) -> Result<u32, ()> {
        Ok(n)
    }

    #[test]
    fn equal_ones_are_one_object_and_others_are_not() {
        let t = new();
        let (a, first) = t.ask("a", Of::Records, || ok(1)).unwrap();
        let (b, second) = t.ask("a", Of::Records, || -> Result<u32, ()> { panic!("made twice") }).unwrap();
        let (c, _) = t.ask("c", Of::Draws, || ok(3)).unwrap();
        assert!(!first && second && Arc::ptr_eq(&a.0, &b.0));
        assert_eq!((*a, *b, *c), (1, 1, 3));
        assert_eq!(counts(t, Of::Records), [2, 1, 1, 2]);
        assert_eq!(counts(t, Of::Draws), [1, 0, 1, 1]);
    }

    #[test]
    fn it_lives_as_long_as_its_last_user_and_leaves_nothing_behind() {
        let t = new();
        let (a, _) = t.ask("a", Of::Records, || ok(1)).unwrap();
        let (b, _) = t.ask("a", Of::Records, || ok(2)).unwrap();
        drop(a);
        assert_eq!(counts(t, Of::Records), [2, 1, 1, 1]);
        let (c, shared) = t.ask("a", Of::Records, || ok(3)).unwrap();
        assert!(shared && *c == 1);
        drop((b, c));
        assert_eq!(counts(t, Of::Records), [3, 2, 0, 0]);
        assert!(lock(&t.slots).is_empty());
        let (d, shared) = t.ask("a", Of::Records, || ok(4)).unwrap();
        assert!(!shared && *d == 4);
    }

    #[test]
    fn a_refused_one_is_asked_for_again() {
        let t = new();
        assert_eq!(t.ask("a", Of::Draws, || Err::<u32, _>("no")).err(), Some("no"));
        assert!(lock(&t.slots).is_empty());
        let (a, shared) = t.ask("a", Of::Draws, || Ok::<_, &str>(2)).unwrap();
        assert!(!shared && *a == 2);
        assert_eq!(counts(t, Of::Draws), [2, 0, 1, 1]);
    }

    #[test]
    fn a_panic_while_making_one_does_not_close_its_place() {
        let t = new();
        let _ = std::panic::catch_unwind(|| t.ask("a", Of::Draws, || -> Result<u32, ()> { panic!("in the driver") }));
        assert_eq!(*t.ask("a", Of::Draws, || ok(2)).unwrap().0, 2);
        assert!(lock(&t.slots).is_empty());
    }

    #[test]
    fn threads_asking_at_once_make_it_once() {
        let t = new();
        let made = AtomicUsize::new(0);
        let start = std::sync::Barrier::new(8);
        let held: Vec<Held<u32>> = std::thread::scope(|s| {
            let ask = || {
                start.wait();
                let make = || {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    ok(made.fetch_add(1, Relaxed) as u32)
                };
                t.ask("a", Of::Records, make).unwrap().0
            };
            let all: Vec<_> = (0..8).map(|_| s.spawn(ask)).collect();
            all.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(made.load(Relaxed), 1);
        assert_eq!(counts(t, Of::Records), [8, 7, 1, 8]);
        drop(held);
        // Coming and going on many threads: never two at once, and nothing left.
        let now = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    for _ in 0..2000 {
                        let (held, _) = t.ask("b", Of::Draws, || ok(now.fetch_add(1, Relaxed) as u32)).unwrap();
                        assert!(counts(t, Of::Draws)[3] >= 1 && *held < 16000);
                    }
                });
            }
        });
        assert!(lock(&t.slots).is_empty());
        assert_eq!(counts(t, Of::Draws)[2..], [0, 0]);
    }

    /// A draw that waits for an object raises the worker that makes it at the lowest priority, also
    /// where that one had not said yet who it is; other makers are left as they are.
    #[test]
    fn who_waits_raises_the_worker_that_makes_it() {
        static RAISED: Mutex<Vec<usize>> = Mutex::new(Vec::new());
        let t: &'static Table<u32> = Box::leak(Box::new(Table::new(false, |n| lock(&RAISED).push(n), || None)));
        // Asked by two threads, the second while the first, worker `number`, makes it.
        let raised = |number: usize| {
            let (inside, wait) = std::sync::mpsc::channel();
            std::thread::scope(|s| {
                s.spawn(move || {
                    at_lowest(number);
                    let make = || {
                        inside.send(()).unwrap();
                        // Until the other waits.
                        let slot = lock(&t.slots)["a"].clone();
                        while slot.waiting.load(SeqCst) == 0 {
                            std::thread::yield_now();
                        }
                        // (it has the maker's number, or none, right after)
                        std::thread::sleep(std::time::Duration::from_millis(50));
                        ok(1)
                    };
                    drop(t.ask("a", Of::Draws, make).unwrap());
                });
                wait.recv().unwrap();
                drop(t.ask("a", Of::Draws, || ok(2)).unwrap());
            });
            std::mem::take(&mut *lock(&RAISED))
        };
        assert_eq!(raised(3), [3]);
        assert_eq!(raised(0), [0usize; 0]);
        assert!(lock(&t.slots).is_empty());

        // One waits already as the maker says who it is: it raises itself.
        let slot = Slot::<u32>::new();
        slot.waiting.store(1, SeqCst);
        at_lowest(5);
        slot.make(|n| lock(&RAISED).push(n), || assert_eq!(slot.maker.load(SeqCst), 5));
        assert_eq!(*lock(&RAISED), [5]);
        assert_eq!(slot.maker.load(SeqCst), 0);
        // With nobody there, nobody is raised.
        slot.waiting.store(0, SeqCst);
        slot.make(|n| lock(&RAISED).push(n), || ());
        assert_eq!(*lock(&RAISED), [5]);
        at_lowest(0);
    }

    #[test]
    fn a_last_release_waits_for_a_present_with_the_one_driver_that_needs_it() {
        let version = |c: i64, d: i64| 32i64 << 48 | c << 16 | d;
        assert_eq!(nvidia_driver(version(16, 1074)), 61074);
        assert_eq!(nvidia_driver(version(15, 9186)), 59186);
        for other in [None, Some(61073), Some(61075)] {
            assert!(Apart::new(other).turn().is_none());
        }

        static APART: OnceLock<Apart> = OnceLock::new();
        let turn = || APART.get_or_init(|| Apart::new(Some(61074))).turn();
        struct Gone(std::sync::mpsc::Sender<()>);
        impl Drop for Gone {
            fn drop(&mut self) {
                let _ = self.0.send(());
            }
        }
        let t: &'static Table<Gone> = Box::leak(Box::new(Table::new(true, |_| {}, || APART.get().unwrap().turn())));
        let presenting = turn().expect("this driver has a turn");
        let (gone, told) = std::sync::mpsc::channel();
        let ask = || t.ask("a", Of::Draws, || Ok::<_, ()>(Gone(gone.clone()))).unwrap().0;
        let (a, b) = (ask(), ask());
        // (not the last user: nothing is released, and nothing waits)
        drop(a);
        std::thread::scope(|s| {
            let release = s.spawn(move || drop(b));
            assert!(told.recv_timeout(std::time::Duration::from_millis(100)).is_err() && !release.is_finished());
            // An equal one can be asked for meanwhile: the names are not held.
            drop(lock(&t.slots));
            drop(presenting);
            told.recv_timeout(std::time::Duration::from_secs(10)).expect("released after the present");
        });
        assert!(lock(&t.slots).is_empty());
    }

    #[test]
    fn first_binds_of_one_object_never_overlap_whoever_uses_it() {
        let t = new();
        let users: Vec<Held<u32>> = (0..8).map(|_| t.ask("a", Of::Draws, || ok(1)).unwrap().0).collect();
        let (inside, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let start = std::sync::Barrier::new(users.len());
        std::thread::scope(|s| {
            for user in &users {
                s.spawn(|| {
                    start.wait();
                    // (as a mesh batch does, by a hold of its own)
                    user.first().clone().run(|| {
                        most.fetch_max(inside.fetch_add(1, Relaxed) + 1, Relaxed);
                        std::thread::sleep(std::time::Duration::from_millis(5));
                        inside.fetch_sub(1, Relaxed);
                    });
                });
            }
        });
        assert_eq!(most.load(Relaxed), 1);
        // Later ones ask for no turn, and other objects have their own.
        let turn = users[0].first().0.clone().unwrap();
        let _taken = lock(&turn.one);
        assert_eq!(users[1].first().run(|| 7), 7);
        assert_eq!(t.ask("b", Of::Draws, || ok(2)).unwrap().0.first().run(|| 8), 8);
    }

    #[test]
    fn other_cards_bind_without_a_turn() {
        assert!(FirstBind::new(false).0.is_none() && FirstBind::default().0.is_none());
        assert_eq!(FirstBind::new(false).run(|| 7), 7);
    }

    /// On the software device: the host's object goes with its last user, and not before a list's
    /// own hold on it.
    #[test]
    fn a_list_keeps_the_host_object_after_its_last_user() {
        let _one = crate::softdevice::one();
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
        use windows::core::Interface;
        // SAFETY: plain creations on the software adapter.
        let root: ID3D12RootSignature = unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
            let adapter: IDXGIAdapter = factory.EnumWarpAdapter().expect("the software adapter");
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device");
            let mut blob = None;
            D3D12SerializeRootSignature(&D3D12_ROOT_SIGNATURE_DESC::default(), D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)
                .expect("a root signature");
            let blob = blob.expect("a root signature");
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize());
            device.expect("a device").CreateRootSignature(0, bytes).expect("a root signature")
        };
        // (a root signature stands for the pipeline: the count of holds is what is looked at)
        let holds = |o: &ID3D12RootSignature| {
            let raw = o.as_raw();
            // SAFETY: a live object; one hold more, given back at once.
            unsafe {
                let v = &**raw.cast::<*const windows::core::IUnknown_Vtbl>();
                (v.AddRef)(raw);
                (v.Release)(raw)
            }
        };
        let t: &'static Table<ID3D12RootSignature> =
            Box::leak(Box::new(Table::new(true, |_| {}, || None)));
        let before = holds(&root);
        let ask = || t.ask("a", Of::Draws, || Ok::<_, ()>(root.clone())).unwrap().0;
        let (a, b) = (ask(), ask());
        assert_eq!(holds(&root), before + 1, "one object for two users");
        let list = (*a).clone();
        drop(a);
        assert_eq!(holds(&root), before + 2);
        drop(b);
        assert_eq!(holds(&root), before + 1, "the list's own hold");
        drop(list);
        assert_eq!(holds(&root), before);
    }
}
