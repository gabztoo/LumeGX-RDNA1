//! The card's own clock on frame generation's lists ([`crate::dlssfg`]): when
//! each picture was in its swap chain buffer, how long generating one took and
//! how long it then waited for its buffer. The times our Present calls return
//! say none of it: the card is still at work then, and a call for a generated
//! picture comes with the title's present, some 15 to 25 ms before the picture.
//! (When the screen changes is the next refresh after that, or none where
//! another picture follows within the same one.)

use std::collections::VecDeque;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

use crate::fgdrain;
use crate::fgplace::{Pairs, Places, Sent, Way};

/// Lists noted at once at most; one more is not timed.
const SLOTS: u32 = 64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum What {
    /// The list that generates.
    Made,
    /// What of that keeps a frame and fills a picture from those kept ([`crate::seen`]).
    Filled,
    /// And what of it brings those to the light of now.
    Matched,
    /// A picture's list, of those shown the first generated one or not.
    Shown { first: bool },
}

struct Noted {
    /// The frame it is of, and how it was sent if a picture that waited.
    frame: u64,
    place: Option<Sent>,
    /// How it was sent, if a picture.
    way: Option<Way>,
    fence: ID3D12Fence,
    value: u64,
    slot: u32,
    what: What,
    /// The card's clock as the list was sent.
    sent: Option<u64>,
}

/// What of a clock a test keeps ([`Clock::leak`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ClockPart {
    Readback,
    Queries,
}

pub(crate) struct Clock {
    queue: ID3D12CommandQueue,
    stamps: ID3D12QueryHeap,
    back: ID3D12Resource,
    read: *const u64,
    next: u32,
    noted: VecDeque<Noted>,
    counts: Counts,
    places: Places,
    pairs: Pairs,
}

// SAFETY: free-threaded objects, and a mapping used by whoever holds it.
unsafe impl Send for Clock {}

/// What the stamps read so far say, since [`Counts::take`].
#[derive(Default, Debug)]
pub(crate) struct Counts {
    ticks_a_ms: f64,
    /// The end of the last generation whose first picture is still to come.
    made: Option<u64>,
    shown: Option<u64>,
    /// The last frame with its first picture on the screen, and when it was.
    first: Option<(u64, u64)>,
    /// Between two pictures, milliseconds.
    pub(crate) steps: Vec<f64>,
    /// Generating, and the wait of its first picture: summed, the longest, how many.
    pub(crate) making: (f64, f64, u32),
    pub(crate) waited: (f64, f64, u32),
    /// Filling pictures from frames kept.
    pub(crate) filling: (f64, f64, u32),
    pub(crate) matching: (f64, f64, u32),
    /// The same of the other pictures, from when their lists were sent: the card
    /// was at the title's work, or the buffer was not free. Above the shortest seen:
    /// a driver's clock for this can be off from its stamps (15 ms on an RDNA4 card).
    pub(crate) waited_later: (f64, f64, u32),
    shortest: Option<f64>,
}

fn add(to: &mut (f64, f64, u32), ms: f64) {
    *to = (to.0 + ms, to.1.max(ms), to.2 + 1);
}

impl Counts {
    /// A picture of `frame` was in its buffer at `at`, in the order they were sent:
    /// what it says of the title's lists before it.
    fn place(&mut self, frame: u64, first: bool, place: Option<Sent>, at: u64, places: &mut Places) {
        let ms = |since: u64| at.saturating_sub(since) as f64 / self.ticks_a_ms;
        if first {
            if let Some((_, before)) = self.first.replace((frame, at)) {
                places.interval(ms(before));
            }
        } else if let (Some(sent), Some((_, since))) = (place, self.first.filter(|f| f.0 == frame)) {
            places.landed(sent, ms(since));
        }
    }

    /// A list of ours ran from `from` to `to`, in ticks; in the order they were sent.
    fn note(&mut self, what: What, sent: Option<u64>, from: u64, to: u64) {
        let ms = |a: u64, b: u64| b.saturating_sub(a) as f64 / self.ticks_a_ms;
        match what {
            What::Made => {
                let took = ms(from, to);
                add(&mut self.making, took);
                self.made = Some(to);
            }
            What::Filled => {
                crate::betweens::filling_took(ms(from, to));
                add(&mut self.filling, ms(from, to))
            }
            What::Matched => add(&mut self.matching, ms(from, to)),
            What::Shown { first } => {
                if let Some(made) = self.made.take_if(|_| first) {
                    let waited = ms(made, from);
                    add(&mut self.waited, waited);
                }
                if let Some(sent) = sent.filter(|_| !first) {
                    let waited = from.wrapping_sub(sent) as i64 as f64 / self.ticks_a_ms;
                    let shortest = self.shortest.map_or(waited, |s| s.min(waited));
                    self.shortest = Some(shortest);
                    add(&mut self.waited_later, waited - shortest);
                }
                if let Some(last) = self.shown.replace(to) {
                    self.steps.push(ms(last, to));
                }
            }
        }
    }

    pub(crate) fn take(&mut self) -> Counts {
        let next = Counts { ticks_a_ms: self.ticks_a_ms, made: self.made, shown: self.shown, first: self.first, shortest: self.shortest, ..Counts::default() };
        std::mem::replace(self, next)
    }
}

impl Clock {
    pub(crate) fn new(device: &ID3D12Device, queue: &ID3D12CommandQueue) -> Option<Clock> {
        let mut stamps: Option<ID3D12QueryHeap> = None;
        let mut back: Option<ID3D12Resource> = None;
        let mut read = std::ptr::null_mut();
        // SAFETY: plain creations; the read-back buffer stays mapped as long as it lives.
        unsafe {
            let heap = D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: SLOTS * 2, NodeMask: 0 };
            device.CreateQueryHeap(&heap, &mut stamps).ok()?;
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: u64::from(SLOTS) * 16,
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
            crate::host::name_kind(back.as_ref()?, || "frame generation's clock readback".to_owned());
            back.as_ref()?.Map(0, None, Some(&mut read)).ok()?;
            let ticks = queue.GetTimestampFrequency().ok()?;
            Some(Clock {
                queue: queue.clone(),
                stamps: stamps?,
                back: back?,
                read: read.cast(),
                next: 0,
                noted: VecDeque::new(),
                places: Places::default(),
                pairs: Pairs::default(),
                counts: Counts { ticks_a_ms: ticks as f64 / 1e3, ..Counts::default() },
            })
        }
    }

    /// For a test: `part` is never let go.
    pub(crate) fn leak(&self, part: ClockPart) {
        match part {
            ClockPart::Readback => std::mem::forget(self.back.clone()),
            ClockPart::Queries => std::mem::forget(self.stamps.clone()),
        }
    }

    /// Every list has run and nothing is told of them: as new, with the same heap and buffer.
    pub(crate) fn anew(&mut self) {
        self.noted.clear();
        self.places = Places::default();
        self.counts = Counts { ticks_a_ms: self.counts.ticks_a_ms, ..Counts::default() };
    }

    /// At the start of an open list: the place of its two stamps, if one is free.
    pub(crate) fn start(&mut self, list: &ID3D12GraphicsCommandList) -> Option<u32> {
        if self.noted.len() as u32 >= SLOTS - 1 {
            return None;
        }
        let slot = self.next;
        self.next = (slot + 1) % SLOTS;
        // SAFETY: an open list and our heap.
        unsafe { list.EndQuery(&self.stamps, D3D12_QUERY_TYPE_TIMESTAMP, slot * 2) };
        Some(slot)
    }

    /// At the end of it.
    pub(crate) fn end(&self, list: &ID3D12GraphicsCommandList, slot: Option<u32>) {
        let Some(slot) = slot else { return };
        // SAFETY: an open list, our heap and buffer.
        unsafe {
            list.EndQuery(&self.stamps, D3D12_QUERY_TYPE_TIMESTAMP, slot * 2 + 1);
            list.ResolveQueryData(&self.stamps, D3D12_QUERY_TYPE_TIMESTAMP, slot * 2, 2, &self.back, u64::from(slot) * 16);
        }
    }

    /// The list was sent, with `value` signalled on `fence` behind it.
    pub(crate) fn sent(&mut self, slot: Option<u32>, what: What, fence: &ID3D12Fence, value: u64) {
        self.sent_of(slot, what, fence, value, 0, None, None);
    }

    /// [`Clock::sent`] for a picture of `frame`, and how one that waited was sent.
    pub(crate) fn sent_of(
        &mut self,
        slot: Option<u32>,
        what: What,
        fence: &ID3D12Fence,
        value: u64,
        frame: u64,
        place: Option<Sent>,
        way: Option<Way>,
    ) {
        let Some(slot) = slot else { return };
        let sent = (what == What::Shown { first: false })
            .then(|| {
                let (mut card, mut ours) = (0, 0);
                // SAFETY: a live queue and places for the two values.
                unsafe { self.queue.GetClockCalibration(&mut card, &mut ours) }.ok().map(|()| card)
            })
            .flatten();
        self.noted.push_back(Noted { frame, place, way, fence: fence.clone(), value, slot, what, sent });
    }

    /// What the lists run by now say.
    pub(crate) fn counts(&mut self) -> &mut Counts {
        while let Some(n) = self.noted.front() {
            // SAFETY: our fence; the buffer is mapped and the card is done with this part.
            unsafe {
                if !fgdrain::reached(n.fence.GetCompletedValue(), n.value) {
                    break;
                }
                let at = self.read.add(n.slot as usize * 2);
                let (from, to) = (at.read_volatile(), at.add(1).read_volatile());
                let steps = self.counts.steps.len();
                self.counts.note(n.what, n.sent, from, to);
                if let Some(way) = n.way {
                    self.pairs.shown(way, self.counts.steps.get(steps).copied());
                }
                match n.what {
                    What::Shown { first } => self.counts.place(n.frame, first, n.place, to, &mut self.places),
                    // (A frame whose pictures are all timed from when it was made.)
                    What::Made if n.frame != 0 => self.counts.place(n.frame, true, None, to, &mut self.places),
                    What::Made | What::Filled | What::Matched => {}
                }
            }
            self.noted.pop_front();
        }
        &mut self.counts
    }
}

impl Clock {
    /// How the pictures in close pairs were sent, since the last call.
    pub(crate) fn pairs(&mut self) -> Pairs {
        self.counts();
        self.pairs.take()
    }

    /// Where the pictures that wait go among the title's lists, by the lists run by now.
    pub(crate) fn places(&mut self) -> &Places {
        self.counts();
        &self.places
    }
}

/// For card tests: `record` run alone on the graphics queue, and the card's time of it in ms.
#[cfg(test)]
pub(crate) fn timed(host: &crate::host::Host, record: impl FnOnce(&ID3D12GraphicsCommandList)) -> f64 {
    // SAFETY: plain creations and a list of ours, waited for.
    unsafe {
        let queue = host.graphics_queue();
        let mut clock = Clock::new(&host.device, queue).expect("a clock");
        let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
        let allocator: ID3D12CommandAllocator =
            host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
        let list: ID3D12GraphicsCommandList =
            host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).expect("a list");
        let slot = clock.start(&list);
        record(&list);
        clock.end(&list, slot);
        list.Close().expect("closed");
        host.run_own(&list, &fence, 1).expect("run");
        clock.sent(slot, What::Made, &fence, 1);
        while fence.GetCompletedValue() < 1 {
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
        clock.counts().making.0
    }
}

/// For card tests: the rows of `texture`, four bytes a pixel, at rest in `state`.
#[cfg(test)]
pub(crate) fn read(host: &crate::host::Host, texture: &ID3D12Resource, state: D3D12_RESOURCE_STATES) -> Vec<u8> {
    // SAFETY: plain creations and a list of ours, waited for.
    unsafe {
        let desc = texture.GetDesc();
        let (mut at, mut size) = (D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(), 0);
        host.device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut at), None, None, Some(&mut size));
        let mut back: Option<ID3D12Resource> = None;
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
        let buffer = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: size,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        host.device
            .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &buffer, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut back)
            .expect("a buffer");
        let back = back.expect("a buffer");
        timed(host, |list| {
            if state != D3D12_RESOURCE_STATE_COPY_SOURCE {
                list.ResourceBarrier(&[crate::host::transition(texture, state, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            }
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(texture),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&back),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: at },
            };
            list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            if state != D3D12_RESOURCE_STATE_COPY_SOURCE {
                list.ResourceBarrier(&[crate::host::transition(texture, D3D12_RESOURCE_STATE_COPY_SOURCE, state)]);
            }
        });
        let mut data = std::ptr::null_mut();
        back.Map(0, None, Some(&mut data)).expect("mapped");
        std::slice::from_raw_parts(data as *const u8, size as usize).to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_pictures_wait_is_apart_from_the_steps() {
        let mut c = Counts { ticks_a_ms: 10.0, ..Counts::default() };
        c.note(What::Made, None, 0, 30);
        c.note(What::Shown { first: true }, None, 190, 200);
        c.note(What::Shown { first: false }, Some(310), 360, 370);
        c.note(What::Made, None, 400, 440);
        c.note(What::Shown { first: true }, None, 440, 450);
        assert_eq!(c.making, (7.0, 4.0, 2));
        assert_eq!(c.waited, (16.0, 16.0, 2));
        assert_eq!(c.steps, [17.0, 8.0]);
        assert_eq!(c.take().steps.len(), 2);
        c.note(What::Shown { first: false }, None, 540, 550);
        assert_eq!((c.steps.as_slice(), c.waited.2), ([10.0].as_slice(), 0));
        // The clock read as a list was sent may be off, either way.
        for off in [-150, 150_i64] {
            let mut c = Counts { ticks_a_ms: 10.0, ..Counts::default() };
            for (sent, from) in [(1000, 1000), (2000, 2050), (3000, 3000)] {
                c.note(What::Shown { first: false }, Some((sent + off) as u64), from, from + 1);
                assert_eq!(c.take().waited_later.0, (from as i64 - sent) as f64 / 10.0);
            }
        }
    }
}
