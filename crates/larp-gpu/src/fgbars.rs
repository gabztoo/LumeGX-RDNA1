//! The title's black bars and frame generation: where they are, and that a generator does not take them for a part of
//! the scene.
//!
//! In a cutscene and with the idle camera the title draws bars into its picture, and once more into its interface. The
//! depth and the motion vectors go on under them. A generator that is told nothing follows the motion from the scene
//! into a bar and brings a piece of it back: a black strip in the middle of the generated picture.
//!
//! **Where they are.** The title draws the scene's last composite only between its bars, by the scissor, which it
//! leaves [`SPARE`] rows wider at each of them (`max(share - 16 / height, 0)`, version 1.0.2.1; the same rule at every
//! size). [`drawn`] reads it at that draw, the list carries it ([`HostList::mark_bars`]), and the present after the
//! list's submission takes it ([`take`]). So it is each frame's own, also while the bars slide. A bar of up to
//! [`SPARE`] rows leaves the scissor whole and is not seen: for the first and last moments of the slide all is as
//! without this. A scissor of any other kind is no pair of bars.
//!
//! **What is done.** MVFG (`mvfg.hlsl`) is given the rows of both its pictures: a sample under a bar counts as outside
//! the picture. FSR has an input for the part of the picture without bars, but it takes the depth and the motion vectors to
//! cover that part alone (`ffx_frameinterpolation.h` `computeInterpolatedColor`), and the title's cover the whole:
//! every motion would be off. So FSR is given the picture with the rows beside the bars repeated in their place
//! ([`Filled`]), and the bars of the title's picture are put over what it made ([`restore`]). DLSS is given what it was.
//!
//! Without bars nothing is made, copied or changed. `LARP_FG_BARS=0`: as before.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;

use crate::host::{HostList, transition};
use crate::pipeline::host::HostPipeline;

/// The rows by which the title's scissor reaches under each bar.
const SPARE: u32 = 16;

/// The scene's last composite, by its pixel programs (`PS_Composite*`): with and without motion blur, grain, and the two
/// kinds of colour tables.
const COMPOSITES: [&str; 12] = [
    "7c649c422f6208e4",
    "6318f669e4f17d65",
    "21da915f3071c7a5",
    "5970ee6dbc47ec61",
    "bfd618d6a92d6fbd",
    "04162eaed327d750",
    "0d516ef9c316e80e",
    "edc1d860ca8cdb6f",
    "be9c4e3519c1360a",
    "31d25b75128c30a0",
    "7e423c68e6346a24",
    "7a5b7c591df68abf",
];

/// Whether the composite's draw is looked for: with our frame generation on, unless `LARP_FG_BARS=0`.
#[inline]
pub(crate) fn wanted() -> bool {
    crate::dlssfg::generated_each() != 0 && {
        static ON: OnceLock<bool> = OnceLock::new();
        crate::perf_flags::env_bool(&ON, "LARP_FG_BARS", "frame generation: the game's black bars are no part of the scene")
    }
}

/// The rows of a bar in a picture of a height, in one word: 0 where nothing is known.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) struct Bars(u32);

impl Bars {
    /// Of a target's size and the composite's scissor.
    fn of([width, height]: [u32; 2], scissor: &RECT) -> Bars {
        let (top, bottom) = (scissor.top.max(0) as u32, height.saturating_sub(scissor.bottom.max(0) as u32));
        let across = scissor.left <= 0 && scissor.right >= width as i32;
        let rows = if across && top > 0 && top == bottom && top + SPARE <= height / 4 { top + SPARE } else { 0 };
        Bars(rows << 16 | height.min(0xFFFF))
    }

    pub(crate) fn from_word(word: u32) -> Bars {
        Bars(word)
    }

    /// The rows of each bar in the same picture at `height` rows.
    pub(crate) fn rows(self, height: u32) -> u32 {
        let (rows, of) = (self.0 >> 16, self.0 & 0xFFFF);
        if of == 0 { 0 } else { (rows * height).div_ceil(of).min(height / 4) }
    }
}

/// The last submitted composite's, until a present takes it.
static SUBMITTED: AtomicU32 = AtomicU32::new(0);

/// Before a draw of `pipeline` into `target` alone, without depth: the bars, if it is the scene's composite.
pub(crate) fn drawn(list: &HostList, target: crate::object::This, pipeline: &HostPipeline, scissor: Option<&RECT>) {
    if !pipeline.stages.iter().any(|s| COMPOSITES.contains(&s.shader.hash.as_str())) {
        return;
    }
    let (Some(texture), Some(scissor)) = (crate::resource::host_resource(target), scissor) else { return };
    // SAFETY: a live texture.
    let desc = unsafe { texture.GetDesc() };
    list.mark_bars(Bars::of([desc.Width as u32, desc.Height], scissor).0);
}

/// A host list that recorded the composite is submitted, in submission order.
pub(crate) fn submitted(word: u32) {
    if word != 0 {
        SUBMITTED.store(word, Relaxed);
    }
}

/// The bars of the frame presented now; none where its composite was not seen.
pub(crate) fn take() -> Bars {
    Bars::from_word(SUBMITTED.swap(0, Relaxed))
}

/// A generator was given the bars of `rows` rows in a picture of `of`: said once. Not for those that are told nothing of
/// them (DLSS, HelixSR, AMD's own swap chain).
pub(crate) fn left_out(rows: u32, of: u32) {
    static SAID: std::sync::Once = std::sync::Once::new();
    if rows != 0 {
        SAID.call_once(|| tracing::info!(rows, of, "frame generation: the game's black bars are left out of the generation (first time)"));
    }
}

/// Copies of pictures with the scene in the place of the bars, for a generator that cannot be told of them: one for the
/// picture and one for that without the interface. Made with the first bars, and kept.
#[derive(Default)]
pub(crate) struct Filled([Option<ID3D12Resource>; 2]);

const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;

impl Filled {
    /// Records the copy `n` of `from` with its bars of `rows` rows filled. Both are in the state of a shader's read
    /// outside the pixel stage, and left in it. A copy of another size goes to `retired`. `None`: none could be made.
    pub(crate) fn fill(
        &mut self,
        n: usize,
        list: &ID3D12GraphicsCommandList,
        from: &ID3D12Resource,
        rows: u32,
        retired: &mut Vec<ID3D12Resource>,
    ) -> Option<ID3D12Resource> {
        // SAFETY: a live texture.
        let mut desc = unsafe { from.GetDesc() };
        let like = |t: &ID3D12Resource| {
            // SAFETY: as above.
            let d = unsafe { t.GetDesc() };
            (d.Width, d.Height, d.Format) == (desc.Width, desc.Height, desc.Format)
        };
        if !self.0[n].as_ref().is_some_and(like) {
            retired.extend(self.0[n].take());
            desc.Flags = D3D12_RESOURCE_FLAG_NONE;
            desc.Alignment = 0;
            self.0[n] = Some(crate::dlssfg::texture(&desc, READ)?);
        }
        let to = self.0[n].clone()?;
        record_fill(list, from, &to, [desc.Width as u32, desc.Height], rows);
        Some(to)
    }
}

fn copy_rows(list: &ID3D12GraphicsCommandList, from: &ID3D12Resource, to: &ID3D12Resource, width: u32, rows: std::ops::Range<u32>, at: u32) {
    let place = |t: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: a borrowed pointer, which the location never releases.
        pResource: unsafe { std::mem::transmute_copy(t) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
    };
    let part = D3D12_BOX { left: 0, top: rows.start, front: 0, right: width, bottom: rows.end, back: 1 };
    // SAFETY: an open list, live textures in the states of a copy, and rows within both.
    unsafe { list.CopyTextureRegion(&place(to), 0, at, 0, &place(from), Some(&part)) };
}

fn record_fill(list: &ID3D12GraphicsCommandList, from: &ID3D12Resource, to: &ID3D12Resource, [width, height]: [u32; 2], rows: u32) {
    // SAFETY: an open list; the textures are in the states named.
    unsafe {
        list.ResourceBarrier(&[
            transition(from, READ, D3D12_RESOURCE_STATE_COPY_SOURCE),
            transition(to, READ, D3D12_RESOURCE_STATE_COPY_DEST),
        ]);
        list.CopyResource(to, from);
    }
    // (The scene beside each bar once more in its place: at most half of the picture, [`Bars::rows`].)
    copy_rows(list, from, to, width, rows..2 * rows, 0);
    copy_rows(list, from, to, width, height - 2 * rows..height - rows, height - rows);
    // SAFETY: as above.
    unsafe {
        list.ResourceBarrier(&[
            transition(from, D3D12_RESOURCE_STATE_COPY_SOURCE, READ),
            transition(to, D3D12_RESOURCE_STATE_COPY_DEST, READ),
        ]);
    }
}

/// Puts the bars of the title's picture `kept` (in the state of a shader's read outside the pixel stage) over a
/// `generated` one (in that of unordered access). Both are left as they were.
pub(crate) fn restore(list: &ID3D12GraphicsCommandList, kept: &ID3D12Resource, generated: &ID3D12Resource, [width, height]: [u32; 2], rows: u32) {
    let (uav, to) = (D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_DEST);
    // SAFETY: an open list; the textures are in the states named.
    unsafe {
        list.ResourceBarrier(&[transition(kept, READ, D3D12_RESOURCE_STATE_COPY_SOURCE), transition(generated, uav, to)]);
    }
    copy_rows(list, kept, generated, width, 0..rows, 0);
    copy_rows(list, kept, generated, width, height - rows..height, height - rows);
    // SAFETY: as above.
    unsafe {
        list.ResourceBarrier(&[transition(kept, D3D12_RESOURCE_STATE_COPY_SOURCE, READ), transition(generated, to, uav)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scissor(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    /// The title's rule at each output size: the scissor ends 16 rows inside the bar.
    #[test]
    fn the_bars_are_read_from_the_titles_scissor() {
        // (As the title works it out, version 1.0.2.1.)
        let title = |share: f32, [w, h]: [i32; 2]| {
            let y = ((share + -16.0 / h as f32).clamp(0.0, 1.0) * h as f32 + 0.5) as i32;
            scissor(0, y, w, h - y)
        };
        for size in [[1280, 720], [1920, 1080], [2560, 1440], [3440, 1440], [3840, 2160]] {
            for share in [0.03f32, 0.0556, 0.1, 0.128] {
                let bar = (share * size[1] as f32).round() as u32;
                let found = Bars::of(size.map(|s| s as u32), &title(share, size)).rows(size[1] as u32);
                if bar > SPARE + 1 {
                    assert!(found.abs_diff(bar) <= 1, "{size:?} {share}: {found} for {bar}");
                }
            }
            // None, and as they begin to slide in.
            for share in [0.0, 8.0 / size[1] as f32] {
                assert_eq!(Bars::of(size.map(|s| s as u32), &title(share, size)).rows(size[1] as u32), 0);
            }
        }
        // As a capture has it: 80 rows of 1440.
        let seen = Bars::of([2560, 1440], &scissor(0, 64, 2560, 1376));
        assert_eq!((seen.rows(1440), seen.rows(1080), seen.rows(2160)), (80, 60, 120));
    }

    #[test]
    fn another_scissor_is_no_pair_of_bars() {
        for other in [
            scissor(0, 0, 1920, 1080),
            scissor(0, 0, 8192, 8192),
            scissor(100, 44, 1820, 1036),
            scissor(0, 44, 1920, 1080),
            scissor(0, 500, 1920, 580),
        ] {
            assert_eq!(Bars::of([1920, 1080], &other).rows(1080), 0, "{other:?}");
        }
        assert_eq!(Bars::default().rows(1080), 0);
    }

    /// The copy for FSR has the scene in the place of the bars and is the picture elsewhere, and the bars are put back
    /// over what is generated, whose scene stays.
    #[test]
    #[ignore = "requires D3D12, no title (LARP_WARP=1: the software device)"]
    fn a_picture_is_filled_and_gets_its_bars_back() {
        use windows::Win32::Graphics::Dxgi::Common::*;
        use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
        const W: u32 = 64;
        const H: u32 = 80;
        const BAR: u32 = 12;
        const PITCH: usize = 256;
        let device = &crate::host::host().expect("a device").device;
        let buffer = |kind, state| {
            let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: (PITCH * H as usize) as u64,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: plain creation.
            unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made) }.unwrap();
            made.unwrap()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(W),
            Height: H,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let copy = |list: &ID3D12GraphicsCommandList, tex: &ID3D12Resource, buf: &ID3D12Resource, up: bool| {
            // SAFETY: borrowed pointers, which the locations never release; live resources in copy states.
            unsafe {
                let t = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(tex),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                };
                let b = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(buf),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: 0,
                            Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: desc.Format, Width: W, Height: H, Depth: 1, RowPitch: PITCH as u32 },
                        },
                    },
                };
                if up { list.CopyTextureRegion(&t, 0, 0, 0, &b, None) } else { list.CopyTextureRegion(&b, 0, 0, 0, &t, None) }
            }
        };
        let row = |y: u32| if y < BAR || y >= H - BAR { 0u8 } else { 100 + y as u8 };
        let put = |value: &dyn Fn(u32) -> u8| {
            let buf = buffer(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
            let mut p = std::ptr::null_mut();
            // SAFETY: an upload buffer of H rows of PITCH bytes.
            unsafe {
                buf.Map(0, None, Some(&mut p)).unwrap();
                let bytes = std::slice::from_raw_parts_mut(p.cast::<u8>(), PITCH * H as usize);
                bytes.iter_mut().enumerate().for_each(|(i, b)| *b = value((i / PITCH) as u32));
                buf.Unmap(0, None);
            }
            buf
        };
        let got = |buf: &ID3D12Resource| -> Vec<u8> {
            let mut p = std::ptr::null_mut();
            // SAFETY: a readback buffer of H rows, its copy done.
            unsafe {
                buf.Map(0, None, Some(&mut p)).unwrap();
                let bytes = std::slice::from_raw_parts(p.cast::<u8>(), PITCH * H as usize);
                bytes.chunks_exact(PITCH).inspect(|r| assert!(r.iter().all(|v| *v == r[0]))).map(|r| r[0]).collect()
            }
        };
        let (down, source, uav) = (D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        let [picture, generated] = [0; 2].map(|_| crate::dlssfg::texture(&desc, down).unwrap());
        let ups = [put(&row), put(&|_| 7)];
        let backs = [0; 2].map(|_| buffer(D3D12_HEAP_TYPE_READBACK, down));
        let (mut filled, mut retired) = (Filled::default(), Vec::new());
        // SAFETY: a list recorded, closed, run and waited for before anything of it is let go.
        unsafe {
            let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).unwrap();
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind).unwrap();
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, kind, &allocator, None).unwrap();
            copy(&list, &picture, &ups[0], true);
            copy(&list, &generated, &ups[1], true);
            list.ResourceBarrier(&[transition(&picture, down, READ), transition(&generated, down, uav)]);
            let full = filled.fill(0, &list, &picture, BAR, &mut retired).unwrap();
            assert_eq!(filled.fill(0, &list, &picture, BAR, &mut retired).unwrap(), full, "one copy, kept");
            restore(&list, &picture, &generated, [W, H], BAR);
            list.ResourceBarrier(&[transition(&full, READ, source), transition(&generated, uav, source)]);
            copy(&list, &full, &backs[0], false);
            copy(&list, &generated, &backs[1], false);
            list.Close().unwrap();
            queue.ExecuteCommandLists(&[Some(windows::core::Interface::cast(&list).unwrap())]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            let event = CreateEventW(None, false, false, None).unwrap();
            queue.Signal(&fence, 1).unwrap();
            fence.SetEventOnCompletion(1, event).unwrap();
            WaitForSingleObject(event, INFINITE);
            device.GetDeviceRemovedReason().unwrap();
        }
        assert!(retired.is_empty());
        let (full, made) = (got(&backs[0]), got(&backs[1]));
        for y in 0..H {
            let from = if y < BAR { y + BAR } else if y >= H - BAR { y - BAR } else { y };
            assert_eq!(full[y as usize], row(from), "row {y} of the copy");
            assert_eq!(made[y as usize], if row(y) == 0 { 0 } else { 7 }, "row {y} of the generated picture");
        }
    }
}
