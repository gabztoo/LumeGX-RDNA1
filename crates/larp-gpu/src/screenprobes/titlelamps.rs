//! For the log of the title's light (`LARP_SWRT_LIGHT_LOG=1`): the lamps its program for our hits goes through, how many of them have a
//! shadow map, and whether that map is there and was drawn; and what recording our passes costs the processor.
use super::rays::{readback, wait};
use super::*;

/// The program's lamps (512 bytes each) and its records of shadow maps (136), in its global table.
const LAMPS: u32 = 25;
const SHADOWS: u32 = 0;
const LAMP: usize = 128;
const SHADOW: usize = 34;
/// Lamp word 4, bits 9 to 17: none.
const NO_MAP: u32 = 511;
const MOST: [u64; 2] = [512 * 512, 512 * 136];

/// The depth textures drawn to, by their host copies and first slices, with the frame they were last set in.
static DRAWN: Mutex<std::collections::BTreeMap<(usize, u32), u64>> = Mutex::new(std::collections::BTreeMap::new());
pub(crate) fn depth_set(record: &crate::descriptor::RtvRecord) {
    let Some(host) = crate::resource::host_copy_made(record.resource) else { return };
    let slice = record.depth_desc().map_or(0, |d| {
        if d.ViewDimension == D3D12_DSV_DIMENSION_TEXTURE2DARRAY {
            // SAFETY: the dimension says which of the views it is.
            unsafe { d.Anonymous.Texture2DArray.FirstArraySlice }
        } else {
            0
        }
    });
    DRAWN.lock().unwrap_or_else(|e| e.into_inner()).insert((Arc::as_ptr(&host) as usize, slice), crate::frame::current());
}

#[derive(Default, Debug, PartialEq, Clone, Copy)]
struct Count {
    lamps: usize,
    with_map: usize,
    in_rooms: usize,
    in_rooms_with_map: usize,
    recorded: usize,
    there: usize,
    drawn: usize,
}
/// What the lamps' and the shadow records' words say; `map`: whether the picture with a number is there, and was drawn.
fn count(lamps: &[u32], shadows: &[u32], map: &mut dyn FnMut(u32) -> (bool, bool)) -> Count {
    let mut n = Count::default();
    for lamp in lamps.chunks_exact(LAMP).filter(|l| l.iter().any(|w| *w != 0)) {
        let (nth, room) = (lamp[4] >> 9 & NO_MAP, lamp[26] >> 16);
        let numbered = room != 0 && room < crate::swrttitle::NO_ROOM;
        n.lamps += 1;
        n.in_rooms += usize::from(numbered);
        if nth == NO_MAP {
            continue;
        }
        n.with_map += 1;
        n.in_rooms_with_map += usize::from(numbered);
        let Some(record) = shadows.chunks_exact(SHADOW).nth(nth as usize).filter(|r| r[0] & 0x80 != 0) else { continue };
        n.recorded += 1;
        let (there, drawn) = map(record[1]);
        n.there += usize::from(there);
        n.drawn += usize::from(there && drawn);
    }
    n
}

struct Looked {
    back: ID3D12Resource,
    len: [u64; 2],
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Looked {}
impl Drop for Looked {
    fn drop(&mut self) {
        let len = (self.len[0] + self.len[1]) as usize;
        // SAFETY: our readback buffer of so many bytes, which nothing writes any more.
        let words: Vec<u32> = unsafe {
            let mut data = std::ptr::null_mut();
            if self.back.Map(0, Some(&D3D12_RANGE { Begin: 0, End: len }), Some(&mut data)).is_err() || data.is_null() {
                return;
            }
            let words = std::slice::from_raw_parts(data.cast::<u32>(), len / 4).to_vec();
            self.back.Unmap(0, Some(&D3D12_RANGE::default()));
            words
        };
        let (lamps, shadows) = words.split_at(self.len[0] as usize / 4);
        let mut without: Vec<u32> = Vec::new();
        let n = count(lamps, shadows, &mut |nth| {
            let host = crate::descriptor::picked_heap()
                .and_then(|h| h.handle(nth))
                .and_then(crate::descriptor::view)
                .and_then(|v| texture_of(&v));
            let Some((_, host)) = host else {
                without.push(nth);
                return (false, false);
            };
            let key = Arc::as_ptr(&host) as usize;
            let drawn = DRAWN.lock().unwrap_or_else(|e| e.into_inner()).range((key, 0)..=(key, u32::MAX)).next().is_some();
            if !drawn {
                without.push(nth);
            }
            (true, drawn)
        });
        without.truncate(8);
        tracing::info!(
            "title light: of {} lamps its program goes through {} have a shadow map ({} of {} in rooms); {} of those maps have a record in use, {} of them a picture that is there, {} of these were drawn to since the start; the first others' pictures: {without:x?}",
            n.lamps, n.with_map, n.in_rooms_with_map, n.in_rooms, n.recorded, n.there, n.drawn,
        );
    }
}

/// The title has just lit its cache with `views` bound: its lamps are looked at every few seconds.
pub(crate) fn look(list: &HostList, views: &Views) {
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    if !super::title::due(&LAST, 10) {
        return;
    }
    let Some(host) = crate::host::host() else { return };
    let (Some(lamps), Some(shadows)) = (words(views, 0, LAMPS, false), words(views, 0, SHADOWS, false)) else {
        tracing::info!("title light: its lamps or their shadow records are not bound as known: not looked at");
        return;
    };
    let len = [lamps.len.min(MOST[0]) / 512 * 512, shadows.len.min(MOST[1]) / 136 * 136];
    let Some(back) = readback(&host.device, len[0] + len[1]) else { return };
    let Ok(list7) = list.list().cast::<ID3D12GraphicsCommandList7>() else { return };
    const ALL: (D3D12_BARRIER_SYNC, D3D12_BARRIER_ACCESS) = (D3D12_BARRIER_SYNC_ALL, D3D12_BARRIER_ACCESS_COMMON);
    wait(&list7, ALL, ALL);
    // SAFETY: an open list; live buffers, the ranges inside them.
    unsafe {
        list.list().CopyBufferRegion(&back, 0, &lamps.shadow.buffer, lamps.shadow.offset(lamps.address), len[0]);
        list.list().CopyBufferRegion(&back, len[0], &shadows.shadow.buffer, shadows.shadow.offset(shadows.address), len[1]);
    }
    wait(&list7, ALL, ALL);
    list.hold_copy(&lamps.shadow);
    list.hold_copy(&shadows.shadow);
    list.hold(Box::new(Looked { back, len }));
}

/// The parts of recording that are timed, and their names.
#[derive(Clone, Copy)]
pub(crate) enum Part {
    Pick,
    Rays,
    Shade,
    Bounce,
    World,
}
const NAMES: [&str; 5] = ["picks", "rays and pieces", "of which the title's program bound anew", "the cache's rays and rooms", "the world probes' rays, rooms and pictures"];
static SPENT: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
pub(crate) struct Span(Option<(Part, std::time::Instant)>);
/// From here to its end counts for `part`, where the log is on.
pub(crate) fn span(part: Part) -> Span {
    Span(crate::swrttitle::summed().then(|| (part, std::time::Instant::now())))
}
impl Drop for Span {
    fn drop(&mut self) {
        if let Some((part, since)) = self.0 {
            SPENT[part as usize].fetch_add(since.elapsed().as_nanos() as u64, Relaxed);
        }
    }
}
/// What recording took since this was last asked, of `frames`, in microseconds a frame.
pub(super) fn spent(frames: u64) -> String {
    let each = |k: usize| format!("{} {:.0}", NAMES[k], SPENT[k].swap(0, Relaxed) as f64 / 1e3 / frames.max(1) as f64);
    (0..NAMES.len()).map(each).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lamps_are_counted_by_what_their_words_say() {
        let lamp = |record: u32, room: u32| {
            let mut w = vec![0u32; LAMP];
            (w[4], w[26]) = (record << 9 | 5, room << 16);
            w
        };
        let shadow = |used: bool, picture: u32| {
            let mut w = vec![0u32; SHADOW];
            (w[0], w[1]) = (u32::from(used) << 7, picture);
            w
        };
        let lamps = [lamp(NO_MAP, 0), lamp(0, 0x101), lamp(1, 0x101), lamp(2, 0x1ffd), lamp(9, 7), vec![0; LAMP]].concat();
        let shadows = [shadow(true, 40), shadow(false, 41), shadow(true, 42)].concat();
        let n = count(&lamps, &shadows, &mut |nth| (true, nth == 40));
        assert_eq!(n, Count { lamps: 5, with_map: 4, in_rooms: 3, in_rooms_with_map: 3, recorded: 2, there: 2, drawn: 1 });
    }
}
