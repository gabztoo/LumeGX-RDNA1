//! Diagnostics builds: what the storage requests are and where their time
//! goes, printed with the GPU side's report every five seconds
//! (`larp_gpu::on_report`). Requests by kind (zlib, BCPack by BC format,
//! both, plain) with their destination bytes, destination sizes, the
//! sources (file or memory), each request's time by phase (exclusive:
//! the phase a stretch is in when it ends is charged it alone), the waits
//! (in the queue before a worker takes the request; from the title's
//! Submit to the status entry it polls), the queue's depth, the staging
//! refusals and the decoded-result store's counts. A release build keeps
//! the same calls, which do nothing.
//!
//! Every build says one line a minute while requests run ([`minute`]): how
//! long they waited for a worker, how long they ran, and how much of that the
//! workers had a processor or waited for a drive, how much zlib data they
//! unpacked in what time, and how much of it had been unpacked shortly before.

use std::time::{Duration, Instant};

/// Where a worker's time goes while it runs a request.
#[derive(Clone, Copy)]
pub(super) enum Phase {
    /// Reading the source file (or a memory source into a buffer).
    Read,
    Inflate,
    /// BCPack.
    Unpack,
    /// Writing the destination: everything in `into_destination` outside
    /// the decode it runs (page arrays, views, a buffer's copy).
    Write,
    /// Looking up and reading the decoded-result store, and copying a
    /// decoded result for it.
    Store,
}

/// How a request was served.
#[derive(Clone, Copy)]
pub(super) enum Served {
    /// No decoding: read (or copied) into the destination.
    Plain,
    /// Inflated and/or unpacked.
    Decoded,
    /// Its decoded bytes came from the store.
    Stored,
    Failed,
}

/// When a request or status entry was submitted.
#[derive(Clone, Copy)]
pub(super) struct Stamp(Instant);

impl Stamp {
    pub(super) fn now() -> Stamp {
        Stamp(Instant::now())
    }

    /// The time since the stamp.
    pub(super) fn elapsed(self) -> Duration {
        self.0.elapsed()
    }
}

pub(super) use minute::{Drive, batch, drive, inflating, opened, processor, served, unpacking, worker};

/// The line every build says.
mod minute {
    use super::super::{HRESULT, Request, file_id, is_packed};
    use super::{Duration, Instant, Served};
    use std::cell::Cell;
    use std::collections::{HashMap, VecDeque};
    use std::sync::Mutex;

    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

    /// From a line's first request to the line.
    const EVERY: Duration = Duration::from_secs(60);
    /// A wait for a worker this long is counted apart.
    const LONG: Duration = Duration::from_millis(100);
    /// Unpacked bytes a cache of zlib data might hold: a block read again within so many counts.
    const WINDOWS: [u64; 2] = [256 << 20, 512 << 20];

    /// What a request may wait for a drive for.
    #[derive(Clone, Copy)]
    pub(crate) enum Drive {
        Game,
        Store,
    }

    #[derive(Default)]
    struct Sums {
        since: Option<Instant>,
        reads: u64,
        bytes: u64,
        /// For a worker, and those over [`LONG`].
        waited: Duration,
        waited_most: Duration,
        long: u64,
        ran: Duration,
        ran_most: Duration,
        /// By [`Drive`].
        drive: [Duration; 2],
        /// BCPack requests the store did not have.
        unpacked: u64,
        unpacked_bytes: u64,
        unpacking: Duration,
        /// The streamer's batches, and the time from Submit until the title could take one: its own
        /// reads and those of every batch before it are in.
        batches: u64,
        usable: Duration,
        usable_most: Duration,
        /// Zlib data unpacked, and in what time.
        inflated_bytes: u64,
        inflating: Duration,
        /// Of it what had been unpacked within the last [`WINDOWS`].
        again_bytes: [u64; 2],
        /// The workers' processor time when the line began.
        processor: Duration,
    }

    static SUMS: Mutex<Option<Sums>> = Mutex::new(None);
    static BLOCKS: Mutex<Option<Blocks>> = Mutex::new(None);

    /// A block of zlib data: its file, where it lies there and its packed size.
    type Block = (u64, u64, u32);

    /// The blocks unpacked last, as many as the larger of [`WINDOWS`] holds.
    #[derive(Default)]
    struct Blocks {
        /// All bytes unpacked so far.
        at: u64,
        /// Where in that count a block began last.
        last: HashMap<Block, u64>,
        order: VecDeque<(Block, u64)>,
    }

    impl Blocks {
        /// `block` is unpacked, `bytes` long: for each of [`WINDOWS`] whether so much memory would still
        /// have held it, from the last time.
        fn unpacked(&mut self, block: Block, bytes: u64) -> [bool; 2] {
            let back = self.last.insert(block, self.at).map(|from| self.at - from);
            self.order.push_back((block, self.at));
            self.at += bytes;
            while let Some(&(old, from)) = self.order.front()
                && from + WINDOWS[1] < self.at
            {
                self.order.pop_front();
                if self.last.get(&old) == Some(&from) {
                    self.last.remove(&old);
                }
            }
            WINDOWS.map(|window| back.is_some_and(|back| back <= window))
        }
    }
    /// The workers' handles.
    static WORKERS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

    thread_local! {
        /// This worker's waits for a drive in the request it runs, in nanoseconds.
        static DRIVE: Cell<[u64; 2]> = const { Cell::new([0; 2]) };
        /// Its unpacking of a texture for it, in nanoseconds.
        static UNPACKED: Cell<u64> = const { Cell::new(0) };
        static INFLATED: Cell<[u64; 2]> = const { Cell::new([0; 2]) };
    }

    /// The calling thread is a worker.
    pub(crate) fn worker() {
        use windows_sys::Win32::System::Threading::{GetCurrentThreadId, OpenThread, THREAD_QUERY_LIMITED_INFORMATION};
        // SAFETY: a handle of the calling thread's own, kept for the process's life.
        let handle = unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, GetCurrentThreadId()) };
        if !handle.is_null() {
            WORKERS.lock().unwrap_or_else(|e| e.into_inner()).push(handle as usize);
        }
    }

    /// The processor time all workers have had.
    pub(crate) fn processor() -> Duration {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::GetThreadTimes;
        let mut sum = 0u64;
        for &worker in WORKERS.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            let mut t = [FILETIME::default(); 4];
            let [made, ended, kernel, user] = &mut t;
            // SAFETY: a thread's handle of ours ([`worker`]) and four locals.
            if unsafe { GetThreadTimes(worker as _, made, ended, kernel, user) } != 0 {
                sum += [t[2], t[3]].iter().map(|t| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime)).sum::<u64>();
            }
        }
        Duration::from_nanos(sum * 100)
    }

    /// Runs `f`, which reads from a drive for the request this worker runs.
    pub(crate) fn drive<T>(what: Drive, f: impl FnOnce() -> T) -> T {
        let began = Instant::now();
        let result = f();
        let mut spent = DRIVE.get();
        spent[what as usize] += began.elapsed().as_nanos() as u64;
        DRIVE.set(spent);
        result
    }

    /// Game files opened on a drive that pays for seeks, and where the host can't tell.
    static SEEKS: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

    /// A game file was opened.
    pub(crate) fn opened(seeks: Option<bool>) {
        match seeks {
            Some(false) => return,
            Some(true) => &SEEKS[0],
            None => &SEEKS[1],
        }
        .fetch_add(1, Relaxed);
    }

    /// The title could take one of its streamer's batches so long after its Submit.
    pub(crate) fn batch(after: Duration) {
        let mut held = SUMS.lock().unwrap_or_else(|e| e.into_inner());
        let sums = held.get_or_insert_default();
        sums.batches += 1;
        sums.usable += after;
        sums.usable_most = sums.usable_most.max(after);
    }

    /// Runs `f`, which unpacks a texture for the request this worker runs.
    pub(crate) fn unpacking<T>(f: impl FnOnce() -> T) -> T {
        let began = Instant::now();
        let result = f();
        UNPACKED.set(UNPACKED.get() + began.elapsed().as_nanos() as u64);
        result
    }

    /// Runs `f`, which unpacks zlib data for the request this worker runs and returns its length.
    pub(crate) fn inflating(f: impl FnOnce() -> Result<usize, HRESULT>) -> Result<usize, HRESULT> {
        let began = Instant::now();
        let result = f();
        let [bytes, ns] = INFLATED.get();
        INFLATED.set([bytes + result.map_or(0, |n| n as u64), ns + began.elapsed().as_nanos() as u64]);
        result
    }

    /// The calling worker has run `request`, which waited `waited` for it and took it `ran`.
    /// Says the line when it is time. The time it took by what for: the game's file, the store, zlib,
    /// textures.
    pub(crate) fn served(request: &Request, how: Served, waited: Duration, ran: Duration) -> [Duration; 4] {
        let drive = DRIVE.replace([0; 2]);
        let [inflated, inflating] = INFLATED.replace([0; 2]);
        let unpacking = UNPACKED.replace(0);
        let spent = [drive[0], drive[1], inflating, unpacking].map(Duration::from_nanos);
        let block = file_id(request).filter(|_| inflated != 0).map(|id| (id.path_hash(), request.offset, request.source_size));
        let again = block.map_or([false; 2], |block| {
            BLOCKS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().unpacked(block, inflated)
        });
        let mut held = SUMS.lock().unwrap_or_else(|e| e.into_inner());
        let sums = held.get_or_insert_default();
        let since = *sums.since.get_or_insert_with(|| Instant::now() - ran);
        let bytes = u64::from(request.destination_size);
        sums.reads += 1;
        sums.bytes += bytes;
        sums.waited += waited;
        sums.waited_most = sums.waited_most.max(waited);
        sums.long += u64::from(waited >= LONG);
        sums.ran += ran;
        sums.ran_most = sums.ran_most.max(ran);
        for (sum, ns) in sums.drive.iter_mut().zip(drive) {
            *sum += Duration::from_nanos(ns);
        }
        sums.unpacking += Duration::from_nanos(unpacking);
        sums.inflated_bytes += inflated;
        sums.inflating += Duration::from_nanos(inflating);
        for (sum, again) in sums.again_bytes.iter_mut().zip(again) {
            *sum += if again { inflated } else { 0 };
        }
        if is_packed(request) && matches!(how, Served::Decoded) {
            sums.unpacked += 1;
            sums.unpacked_bytes += bytes;
        }
        let seconds = since.elapsed();
        if seconds < EVERY {
            return spent;
        }
        let had = processor();
        let sums = std::mem::replace(sums, Sums { processor: had, ..Sums::default() });
        drop(held);
        tracing::info!("dstorage: {}{}{}", line(&sums, seconds, had), larp_gpu::threadpol::streaming::taken(), super::super::give_way::said());
        super::super::trace::minute();
        spent
    }

    fn line(s: &Sums, seconds: Duration, processor: Duration) -> String {
        let ms = |d: Duration| d.as_secs_f64() * 1e3;
        let mb = |bytes: u64| bytes as f64 / 1e6;
        let each = |d: Duration| ms(d) / s.reads.max(1) as f64;
        format!(
            "{} reads ({:.0} MB) in {:.0} s; waited for a worker {:.2} ms each, {:.0} at most, {} over {} ms; ran {:.2} ms each, \
             {:.0} at most; of the workers' {:.1} s: {:.1} on a processor, {:.1} reading the game's files, {:.1} reading unpacked \
             textures; textures unpacked: {} ({:.0} MB); zlib data unpacked: {:.0} MB in {:.1} s, {:.0} MB of it again within \
             256 MB and {:.0} within 512; textures unpacked in {:.1} s; batches: {}, of use to the game {:.1} ms after it \
             asked, {:.0} at most; files on a drive that seeks: {}, not known: {}",
            s.reads,
            mb(s.bytes),
            seconds.as_secs_f64(),
            each(s.waited),
            ms(s.waited_most),
            s.long,
            LONG.as_millis(),
            each(s.ran),
            ms(s.ran_most),
            s.ran.as_secs_f64(),
            processor.saturating_sub(s.processor).as_secs_f64(),
            s.drive[Drive::Game as usize].as_secs_f64(),
            s.drive[Drive::Store as usize].as_secs_f64(),
            s.unpacked,
            mb(s.unpacked_bytes),
            mb(s.inflated_bytes),
            s.inflating.as_secs_f64(),
            mb(s.again_bytes[0]),
            mb(s.again_bytes[1]),
            s.unpacking.as_secs_f64(),
            s.batches,
            ms(s.usable) / s.batches.max(1) as f64,
            ms(s.usable_most),
            SEEKS[0].load(Relaxed),
            SEEKS[1].load(Relaxed),
        )
    }

    #[cfg(test)]
    #[test]
    fn the_line_says_waits_runs_and_what_the_runs_were() {
        let of = |ms| Duration::from_millis(ms);
        let sums = Sums {
            reads: 4,
            bytes: 8_000_000,
            waited: of(100),
            waited_most: of(90),
            ran: of(2000),
            ran_most: of(900),
            drive: [of(300), of(200)],
            unpacked: 1,
            unpacked_bytes: 2_000_000,
            inflated_bytes: 6_000_000,
            inflating: of(700),
            again_bytes: [1_000_000, 3_000_000],
            unpacking: of(1500),
            batches: 2,
            usable: of(500),
            usable_most: of(400),
            processor: of(5000),
            ..Sums::default()
        };
        let line = line(&sums, of(60_000), of(6200));
        // (What other tests opened counts too.)
        assert_eq!(
            line.split("; files on").next().unwrap(),
            "4 reads (8 MB) in 60 s; waited for a worker 25.00 ms each, 90 at most, 0 over 100 ms; ran 500.00 ms each, 900 at \
             most; of the workers' 2.0 s: 1.2 on a processor, 0.3 reading the game's files, 0.2 reading unpacked textures; \
             textures unpacked: 1 (2 MB); zlib data unpacked: 6 MB in 0.7 s, 1 MB of it again within 256 MB and 3 within 512; \
             textures unpacked in 1.5 s; batches: 2, of use to the game 250.0 ms after it asked, 400 at most"
        );
    }

    #[cfg(test)]
    #[test]
    fn a_block_counts_as_read_again_while_a_cache_would_hold_it() {
        const MB: u64 = 1 << 20;
        let mut blocks = Blocks::default();
        let block = |n: u64| (1, n, 10);
        assert_eq!(blocks.unpacked(block(0), 6 * MB), [false; 2]);
        assert_eq!(blocks.unpacked(block(0), 6 * MB), [true; 2]);
        assert_eq!(blocks.unpacked((2, 0, 10), 100 * MB), [false; 2], "another file");
        assert_eq!(blocks.unpacked(block(1), 144 * MB), [false; 2]);
        // (From its start at 6 MB on: 256.)
        assert_eq!(blocks.unpacked(block(2), 6 * MB), [false; 2]);
        assert_eq!(blocks.unpacked(block(0), 6 * MB), [true; 2], "256 MB hold it to the byte");
        assert_eq!(blocks.unpacked(block(3), 300 * MB), [false; 2]);
        assert_eq!(blocks.unpacked(block(0), 6 * MB), [false, true]);
        assert_eq!(blocks.unpacked(block(4), 600 * MB), [false; 2]);
        assert_eq!((blocks.last.len(), blocks.order.len()), (0, 0), "what is too old is forgotten");
        assert_eq!(blocks.unpacked(block(0), 6 * MB), [false; 2]);
    }
}

#[cfg(feature = "diagnostics")]
pub(super) use on::*;

#[cfg(not(feature = "diagnostics"))]
pub(super) use off::*;

#[cfg(not(feature = "diagnostics"))]
mod off {
    use super::{Phase, Served, Stamp};

    pub(crate) fn timed<T>(_: Phase, f: impl FnOnce() -> T) -> T {
        f()
    }
    pub(crate) fn started(_: Stamp) {}
    pub(crate) fn finished(_: &super::super::Request, _: Served) {}
    pub(crate) fn status_written(_: Stamp) {}
    pub(crate) fn depth(_: usize) {}
    pub(crate) fn refused() {}
}

#[cfg(feature = "diagnostics")]
mod on {
    use std::cell::Cell;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    use std::time::Instant;

    use super::super::{BCPACK, MEMORY_SOURCE, Request, ZLIB, store};
    use super::{Phase, Served, Stamp};

    const PHASES: usize = 5;
    /// Plain, decoded, stored (failed requests are counted, not timed).
    const SERVED: usize = 3;
    /// Kinds: plain, zlib, BCPack by BC format (2 + format), zlib then
    /// BCPack (18 + format).
    const KINDS: usize = 34;
    /// Destination sizes: up to 4 KiB, 16, 64, 256 KiB, 1, 4, 16 MiB, more.
    const SIZES: usize = 8;

    static REQUESTS: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];
    static BYTES: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];
    static BY_SIZE: [AtomicU64; SIZES] = [const { AtomicU64::new(0) }; SIZES];
    /// File and memory sources.
    static SOURCES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    static FAILED: AtomicU64 = AtomicU64::new(0);
    static SERVED_N: [AtomicU64; SERVED] = [const { AtomicU64::new(0) }; SERVED];
    static SERVED_BYTES: [AtomicU64; SERVED] = [const { AtomicU64::new(0) }; SERVED];
    static PHASE_NS: [[AtomicU64; PHASES]; SERVED] =
        [const { [const { AtomicU64::new(0) }; PHASES] }; SERVED];
    static REFUSED: AtomicU64 = AtomicU64::new(0);
    static DEPTH: AtomicU64 = AtomicU64::new(0);
    /// Microseconds: each request's wait in the queue, each status entry's
    /// from its Submit.
    static QUEUE_US: Mutex<Vec<u32>> = Mutex::new(Vec::new());
    static STATUS_US: Mutex<Vec<u32>> = Mutex::new(Vec::new());
    static SINCE: Mutex<Option<Instant>> = Mutex::new(None);

    thread_local! {
        /// The phase this worker is in and since when, and the nanoseconds
        /// charged to each phase of its request so far.
        static NOW: Cell<(Option<Phase>, Option<Instant>)> = const { Cell::new((None, None)) };
        static SPENT: Cell<[u64; PHASES]> = const { Cell::new([0; PHASES]) };
    }

    /// Charges the stretch since the last boundary to the phase it was in;
    /// `next` is the phase from now.
    fn boundary(next: Option<Phase>) -> Option<Phase> {
        let now = Instant::now();
        let (phase, since) = NOW.get();
        if let (Some(phase), Some(since)) = (phase, since) {
            let mut spent = SPENT.get();
            spent[phase as usize] += now.duration_since(since).as_nanos() as u64;
            SPENT.set(spent);
        }
        NOW.set((next, Some(now)));
        phase
    }

    /// Runs `f` in `phase`; a phase inside it takes its own stretch.
    pub(crate) fn timed<T>(phase: Phase, f: impl FnOnce() -> T) -> T {
        let outer = boundary(Some(phase));
        let result = f();
        boundary(outer);
        result
    }

    /// A worker takes a request submitted at `queued`.
    pub(crate) fn started(queued: Stamp) {
        push(&QUEUE_US, queued.0.elapsed().as_micros());
        SINCE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Instant::now);
    }

    fn push(list: &Mutex<Vec<u32>>, us: u128) {
        list.lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(us.min(u128::from(u32::MAX)) as u32);
    }

    /// A worker has run `request`.
    pub(crate) fn finished(request: &Request, served: Served) {
        boundary(None);
        let spent = SPENT.replace([0; PHASES]);
        let options = request.options;
        let bc = ((options & BCPACK) >> 1) as usize;
        let kind = match (options & ZLIB != 0, bc) {
            (false, 0) => 0,
            (true, 0) => 1,
            (false, bc) => 2 + bc,
            (true, bc) => 18 + bc,
        };
        let bytes = u64::from(request.destination_size);
        REQUESTS[kind].fetch_add(1, Relaxed);
        BYTES[kind].fetch_add(bytes, Relaxed);
        let size = (bytes.saturating_sub(1).max(1).ilog2().saturating_sub(10) as usize / 2).min(SIZES - 1);
        BY_SIZE[size].fetch_add(1, Relaxed);
        SOURCES[usize::from(options & MEMORY_SOURCE != 0)].fetch_add(1, Relaxed);
        let served = match served {
            Served::Plain => 0,
            Served::Decoded => 1,
            Served::Stored => 2,
            Served::Failed => {
                FAILED.fetch_add(1, Relaxed);
                return;
            }
        };
        SERVED_N[served].fetch_add(1, Relaxed);
        SERVED_BYTES[served].fetch_add(bytes, Relaxed);
        for (sum, ns) in PHASE_NS[served].iter().zip(spent) {
            sum.fetch_add(ns, Relaxed);
        }
    }

    pub(crate) fn status_written(submitted: Stamp) {
        push(&STATUS_US, submitted.0.elapsed().as_micros());
    }

    /// Requests waiting for a worker after a submission.
    pub(crate) fn depth(waiting: usize) {
        DEPTH.fetch_max(waiting as u64, Relaxed);
    }

    /// A start waited for staging space.
    pub(crate) fn refused() {
        REFUSED.fetch_add(1, Relaxed);
    }

    fn take(a: &AtomicU64) -> u64 {
        a.swap(0, Relaxed)
    }

    fn mb(bytes: u64) -> f64 {
        bytes as f64 / 1e6
    }

    /// Median, 99th percentile and worst, in ms, and how many.
    fn spread(list: &Mutex<Vec<u32>>) -> String {
        let mut us = std::mem::take(&mut *list.lock().unwrap_or_else(|e| e.into_inner()));
        if us.is_empty() {
            return "none".into();
        }
        us.sort_unstable();
        let at = |q: f64| f64::from(us[((us.len() - 1) as f64 * q) as usize]) / 1e3;
        format!(
            "median {:.2} ms, 99% {:.1}, worst {:.1} ({})",
            at(0.5),
            at(0.99),
            at(1.0),
            us.len()
        )
    }

    /// The lines, every five seconds while requests run. An interval
    /// starts at the first request after an idle one, else at the last
    /// report.
    pub(crate) fn report() {
        let mut interval = SINCE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(since) = interval.take() else {
            return;
        };
        let requests: [u64; KINDS] = std::array::from_fn(|k| take(&REQUESTS[k]));
        if requests.iter().sum::<u64>() > 0 {
            *interval = Some(Instant::now());
        }
        drop(interval);
        let seconds = since.elapsed().as_secs_f64();
        let bytes: [u64; KINDS] = std::array::from_fn(|k| take(&BYTES[k]));
        let name = |k: usize| match k {
            0 => "plain".to_string(),
            1 => "zlib".to_string(),
            2..18 => format!("BC{}", k - 2),
            _ => format!("zlib+BC{}", k - 18),
        };
        let kinds: Vec<String> = (0..KINDS)
            .filter(|&k| requests[k] > 0)
            .map(|k| format!("{} {} ({:.1} MB)", name(k), requests[k], mb(bytes[k])))
            .collect();
        let sources = SOURCES.each_ref().map(take);
        tracing::debug!(
            "dstorage requests, last {seconds:.1} s: {} ({:.1} MB of destination; file sources {}, memory {}), \
             failed {}; by kind: {}",
            requests.iter().sum::<u64>(),
            mb(bytes.iter().sum()),
            sources[0],
            sources[1],
            take(&FAILED),
            kinds.join(", ")
        );
        let sizes = BY_SIZE.each_ref().map(take);
        tracing::debug!(
            "dstorage destination sizes: to 4 KiB {}, 4-16 KiB {}, 16-64 KiB {}, 64-256 KiB {}, 256 KiB-1 MiB {}, \
             1-4 MiB {}, 4-16 MiB {}, over 16 MiB {}",
            sizes[0], sizes[1], sizes[2], sizes[3], sizes[4], sizes[5], sizes[6], sizes[7]
        );
        let mut busy = 0;
        let served: Vec<String> = ["plain", "decoded", "from the store"]
            .iter()
            .enumerate()
            .map(|(s, what)| {
                let n = take(&SERVED_N[s]);
                let b = take(&SERVED_BYTES[s]);
                let ns = PHASE_NS[s].each_ref().map(take);
                busy += ns.iter().sum::<u64>();
                let per = |p: usize| ns[p] as f64 / 1e6 / n.max(1) as f64;
                format!(
                    "{what} {n} ({:.1} MB): read {:.2}, inflate {:.2}, unpack {:.2}, write {:.2}, store {:.2} \
                     ({:.1} s in all)",
                    mb(b),
                    per(0),
                    per(1),
                    per(2),
                    per(3),
                    per(4),
                    ns.iter().sum::<u64>() as f64 / 1e9
                )
            })
            .collect();
        tracing::debug!(
            "dstorage time per request, ms by phase (workers busy on average {:.2}): {}",
            busy as f64 / 1e9 / seconds,
            served.join("; ")
        );
        let (waiting, running) = super::super::depth_now();
        tracing::debug!(
            "dstorage waits: in the queue {}; Submit to status entry {}; queue now {waiting} waiting, {running} \
             running, most waiting after a Submit {}; staging refusals {}",
            spread(&QUEUE_US),
            spread(&STATUS_US),
            take(&DEPTH),
            take(&REFUSED)
        );
        store::report();
    }
}
