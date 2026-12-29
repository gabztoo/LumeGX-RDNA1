//! When the card finished each frame's picture, and when Windows had it on the screen, for the
//! rows and the line of `LARP_STUTTER` (`crate::stutter`). Without that switch nothing here runs.
//!
//! The rows' own time is that of the present *call*. The card is then still at work on lists sent
//! before it, so a call that comes a little late need not move the picture. Here the present's own
//! list writes the card's clock behind the picture, at its end ([`Pictures::mark`]). Of that clock
//! only the time from one picture to the next is taken: a driver's calibration of it can be off by
//! many milliseconds (`crate::fgclock`), and is not asked for.
//!
//! **Nobody waits for it.** A stamp is read when the frame is judged, 15 frames later, and only if
//! the submission that wrote it is known to have run by then; else the row has no time. The present
//! list gets one stamp and its copy; no fence, flush or call on the queue is added.
//!
//! The screen's time is what the swap chain says of the last picture shown
//! (`IDXGISwapChain::GetFrameStatistics`), asked once behind each present. A picture that another
//! followed within one refresh has none. If the call is slow a few times, or says nothing for long,
//! it is not asked again ([`Asks`]).
//!
//! With the layer's own frame generation (DLSS, FSR, MVFG) the title's picture is not presented
//! here: these frames have no times, and the evenness of all pictures, made and generated, by the
//! same clock is in the line `frame generation: pictures shown`. With Intel's or AMD's own swap
//! chain the card's time is when the title's picture was handed to it, and the screen is not asked.

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::Graphics::Dxgi::{DXGI_FRAME_STATISTICS, IDXGISwapChain3};

/// Pictures noted at once. A row is written [`crate::stutter`]'s 15 frames later.
const SLOTS: usize = 64;

/// A picture presented: its number, counted from 1.
#[derive(Clone, Copy, Default, Debug)]
struct Slot {
    number: u64,
    /// The submission its list went in (`None`: not sent, no stamp to read).
    flown: Option<u64>,
    /// The swap chain's count of presents with it, and the time it was on the screen (the
    /// performance counter's).
    count: Option<u32>,
    screen: Option<i64>,
}

/// The pictures noted, without the card's part.
struct Ring {
    slots: [Slot; SLOTS],
    last: u64,
    /// The picture of the present under way, for the frame's row.
    now: Option<u64>,
}

impl Ring {
    fn new() -> Ring {
        Ring { slots: [Slot::default(); SLOTS], last: 0, now: None }
    }

    /// A picture's number and place for its stamp; `None` while the picture that had the place is
    /// not known to have run (`finished`: the submissions that have).
    fn begin(&mut self, finished: u64) -> Option<(u64, usize)> {
        let number = self.last + 1;
        let at = number as usize % SLOTS;
        if self.slots[at].flown.is_some_and(|flown| flown > finished) {
            return None;
        }
        self.slots[at] = Slot { number, ..Slot::default() };
        self.last = number;
        Some((number, at))
    }

    fn slot(&mut self, number: u64) -> Option<&mut Slot> {
        self.slots.get_mut(number as usize % SLOTS).filter(|s| s.number == number)
    }

    /// The swap chain says that its present `count` came to the screen at `at`.
    fn on_screen(&mut self, count: u32, at: i64) {
        if let Some(s) = self.slots.iter_mut().find(|s| s.number != 0 && s.count == Some(count)) {
            s.screen.get_or_insert(at);
        }
    }

    /// The place to read of picture `number`, if its list has run.
    fn run(&mut self, number: u64, finished: u64) -> Option<usize> {
        self.slot(number)?.flown.filter(|&flown| flown <= finished).map(|_| number as usize % SLOTS)
    }
}

/// Whether the swap chain is still asked for its statistics.
#[derive(Default)]
pub(crate) struct Asks {
    slow: u32,
    silent: u32,
    pub(crate) over: bool,
}

/// A call longer than this is slow; after so many the swap chain is not asked again.
const SLOW: std::time::Duration = std::time::Duration::from_micros(200);
const SLOW_MOST: u32 = 5;
/// Nor after so many calls in a row that said nothing.
const SILENT_MOST: u32 = 600;

impl Asks {
    /// One call took `took` and said something or not; why it was the last one, if it was.
    pub(crate) fn asked(&mut self, took: std::time::Duration, said: bool) -> Option<&'static str> {
        self.slow += u32::from(took > SLOW);
        self.silent = if said { 0 } else { self.silent + 1 };
        let why = if self.slow >= SLOW_MOST {
            "the call is slow here"
        } else if self.silent >= SILENT_MOST {
            "it says nothing"
        } else {
            return None;
        };
        self.over = true;
        Some(why)
    }
}

/// The stamps on the card.
struct Card {
    stamps: ID3D12QueryHeap,
    back: ID3D12Resource,
    read: *const u64,
    ticks_a_us: f64,
}

// SAFETY: free-threaded objects, and a mapping used by whoever holds it.
unsafe impl Send for Card {}

impl Card {
    fn new(device: &ID3D12Device, queue: &ID3D12CommandQueue) -> Option<Card> {
        let mut stamps: Option<ID3D12QueryHeap> = None;
        let mut back: Option<ID3D12Resource> = None;
        let mut read = std::ptr::null_mut();
        // SAFETY: plain creations; the read-back buffer stays mapped as long as it lives.
        unsafe {
            let heap = D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: SLOTS as u32, NodeMask: 0 };
            device.CreateQueryHeap(&heap, &mut stamps).ok()?;
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: SLOTS as u64 * 8,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
            device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut back).ok()?;
            crate::bufferbook::made(back.as_ref()?, String::new);
            crate::host::name_kind(back.as_ref()?, || "the pictures' clock readback".to_owned());
            back.as_ref()?.Map(0, None, Some(&mut read)).ok()?;
            let ticks = queue.GetTimestampFrequency().ok().filter(|&t| t != 0)?;
            Some(Card { stamps: stamps?, back: back?, read: read.cast(), ticks_a_us: ticks as f64 / 1e6 })
        }
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        // (A present's list may still write them.)
        crate::host::retire((self.stamps.clone(), self.back.clone()));
    }
}

/// The pictures of one window's presents.
pub(crate) struct Pictures {
    ring: Ring,
    card: Option<Card>,
    refused: bool,
    asks: Asks,
    /// The performance counter's ticks a microsecond.
    counter: f64,
}

/// When a picture was finished on the card and when it was on the screen, in microseconds of two
/// clocks that have nothing to do with each other.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(crate) struct Times {
    pub(crate) card: Option<f64>,
    pub(crate) screen: Option<f64>,
}

/// The performance counter's ticks a microsecond.
pub(crate) fn counter_ticks_a_us() -> f64 {
    let mut ticks = 0i64;
    // SAFETY: a local to write.
    unsafe { windows_sys::Win32::System::Performance::QueryPerformanceFrequency(&mut ticks) };
    ticks.max(1) as f64 / 1e6
}

impl Pictures {
    pub(crate) fn new() -> Pictures {
        Pictures { ring: Ring::new(), card: None, refused: false, asks: Asks::default(), counter: counter_ticks_a_us() }
    }

    /// At the end of the open list that writes a frame's picture: the card's clock behind it. The
    /// picture's number, for [`Pictures::sent`]. Nothing without `LARP_STUTTER`.
    pub(crate) fn mark(&mut self, device: &ID3D12Device, queue: &ID3D12CommandQueue, list: &ID3D12GraphicsCommandList) -> Option<u64> {
        self.ring.now = None;
        if !crate::stutter::rows() || self.refused {
            return None;
        }
        if self.card.is_none() {
            self.card = Card::new(device, queue);
            self.refused = self.card.is_none();
        }
        let card = self.card.as_ref()?;
        let (number, at) = self.ring.begin(crate::host::finished())?;
        // SAFETY: an open list, our heap and buffer.
        unsafe {
            list.EndQuery(&card.stamps, D3D12_QUERY_TYPE_TIMESTAMP, at as u32);
            list.ResolveQueryData(&card.stamps, D3D12_QUERY_TYPE_TIMESTAMP, at as u32, 1, &card.back, at as u64 * 8);
        }
        Some(number)
    }

    /// The list of picture `number` went in submission `flown` (0: it has run already).
    pub(crate) fn sent(&mut self, number: Option<u64>, flown: u64) {
        let Some(number) = number else { return };
        if let Some(slot) = self.ring.slot(number) {
            slot.flown = Some(flown);
        }
        self.ring.now = Some(number);
    }

    /// It was presented by `chain`: its count there, and what the swap chain says of those before.
    pub(crate) fn presented(&mut self, chain: &IDXGISwapChain3) {
        let Some(number) = self.ring.now.filter(|_| !self.asks.over) else { return };
        let began = std::time::Instant::now();
        let mut said = DXGI_FRAME_STATISTICS::default();
        // SAFETY: our swap chain and a local to write; neither call waits for the card or the screen.
        let (count, told) = unsafe { (chain.GetLastPresentCount(), chain.GetFrameStatistics(&mut said)) };
        let took = began.elapsed();
        if let (Ok(count), Some(slot)) = (count, self.ring.slot(number)) {
            slot.count = Some(count);
        }
        let told = told.is_ok() && said.SyncQPCTime != 0;
        if told {
            self.ring.on_screen(said.PresentCount, said.SyncQPCTime);
        }
        if let Some(why) = self.asks.asked(took, told) {
            tracing::info!(took_us = took.as_micros() as u64, "stutter: the swap chain is not asked any more when a picture was on the screen: {why}");
        }
    }

    /// The picture of the present that just returned, if it is noted.
    pub(crate) fn take(&mut self) -> Option<u64> {
        self.ring.now.take()
    }

    /// The times of picture `number` that are known by now.
    pub(crate) fn times(&mut self, number: u64) -> Times {
        let run = self.ring.run(number, crate::host::finished());
        // SAFETY: the buffer is mapped, and the submission that wrote this part has run.
        let card = run.zip(self.card.as_ref()).map(|(at, card)| unsafe { card.read.add(at).read_volatile() } as f64 / card.ticks_a_us);
        let screen = self.ring.slot(number).and_then(|s| s.screen).map(|at| at as f64 / self.counter);
        Times { card: card.filter(|&us| us > 0.0), screen }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_stamp_is_read_only_once_its_submission_has_run() {
        let mut ring = Ring::new();
        let (n, at) = ring.begin(0).unwrap();
        assert_eq!((n, at), (1, 1));
        assert_eq!(ring.run(n, 100), None, "not sent");
        ring.slot(n).unwrap().flown = Some(7);
        assert_eq!(ring.run(n, 6), None, "still at work: no time, and nobody waits");
        assert_eq!(ring.run(n, 7), Some(at));
        // One sent and waited for at once.
        let (n, at) = ring.begin(0).unwrap();
        ring.slot(n).unwrap().flown = Some(0);
        assert_eq!(ring.run(n, 0), Some(at));
    }

    #[test]
    fn a_place_is_not_written_again_under_a_list_that_has_not_run() {
        let mut ring = Ring::new();
        for k in 1..=SLOTS as u64 {
            let (n, _) = ring.begin(0).unwrap();
            assert_eq!(n, k);
            ring.slot(n).unwrap().flown = Some(k);
        }
        assert!(ring.begin(0).is_none(), "the first one's list may still write there");
        assert!(ring.begin(0).is_none(), "and asking again takes nothing");
        assert_eq!(ring.begin(1).unwrap().0, SLOTS as u64 + 1);
        assert_eq!(ring.run(1, 1000), None, "the first one is no more known");
        assert_eq!(ring.run(2, 1000), Some(2));
    }

    #[test]
    fn the_screens_time_goes_to_the_picture_with_that_count_once() {
        let mut ring = Ring::new();
        for count in [40, 41, 42] {
            let (n, _) = ring.begin(0).unwrap();
            ring.slot(n).unwrap().count = Some(count);
        }
        ring.on_screen(40, 1000);
        ring.on_screen(42, 3000);
        ring.on_screen(42, 9000);
        ring.on_screen(39, 5);
        let seen: Vec<_> = (1..=3).map(|n| ring.slot(n).unwrap().screen).collect();
        assert_eq!(seen, [Some(1000), None, Some(3000)], "the second was replaced before a refresh");
    }

    #[test]
    fn a_slow_or_silent_swap_chain_is_left_alone() {
        let (quick, slow) = (Duration::from_micros(3), Duration::from_millis(1));
        let mut a = Asks::default();
        assert!((0..5000).all(|_| a.asked(quick, true).is_none()));
        assert!((1..SLOW_MOST).all(|_| a.asked(slow, true).is_none()));
        assert!(a.asked(slow, true).is_some() && a.over);
        let mut a = Asks::default();
        assert!((1..SILENT_MOST).all(|_| a.asked(quick, false).is_none()));
        assert!(a.asked(quick, true).is_none());
        assert!((1..SILENT_MOST).all(|_| a.asked(quick, false).is_none()));
        assert!(a.asked(quick, false).is_some() && a.over);
    }
}
