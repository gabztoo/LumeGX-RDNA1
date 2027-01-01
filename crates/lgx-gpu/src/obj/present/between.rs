//! Pictures between two of the title's frames, made in the present's own command buffer ([`offer`])
//! and shown in their time ([`super::paced`]).
//!
//! What it goes by is copied where the title's upscaler ran ([`upscaled`]): depth and motion vectors, which later passes
//! may write again, and what the title told of the frame. It belongs to the next present behind the submission of that
//! list ([`submitted`], [`taken`]). One set of copies is enough: the copy of a frame, its present and the copy of the next
//! follow each other on the one graphics queue.
//!
//! No picture is shown between two frames that do not belong together (the first, a cut, a frame that came without its
//! inputs): the title's own is, and the library starts anew with it. An interface that the title gives on a plane of its
//! own is laid over each picture behind the generation.

use std::any::Any;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use ash::vk;
use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

use super::bars::Bars;
use crate::obj::{This, once};
use crate::rec::foreign::{self, Texture, Viewed};
use crate::tex::CardImage;

/// What the title told its upscaler, as the library's side wants it.
pub type Told = Arc<dyn Any + Send + Sync>;

/// The textures of one generation, all in the GENERAL layout, in which they are to be left.
pub struct Textures {
    pub depth: Viewed,
    pub vectors: Viewed,
    pub picture: Viewed,
    /// Of the picture's size and format, written: one for each moment.
    pub outputs: Vec<Viewed>,
    /// The title gives its interface on a plane of its own: `picture` has none of it.
    pub apart: bool,
    /// The rows of the title's black bar at the top of the picture, and of that at the bottom.
    pub bars: u32,
}

/// A library's context for pictures of one size and format. It is let go once the card is done with what it recorded.
pub trait Generator: Send {
    /// Whether it is for this picture and these inputs.
    fn takes(&self, picture: &Texture, told: &Told) -> bool;
    /// The most pictures it makes between two frames.
    fn most(&self) -> usize {
        1
    }
    /// Records the pictures between the last frame's (0) and this one's (1) into the raw `VkCommandBuffer`, one for each of
    /// `moments`, which rise, into the output of the same place. Without one the frame is only kept for the next. With
    /// `reset` there is none before, and what is made is not shown.
    fn generate(&mut self, commands: *mut c_void, textures: &Textures, told: &Told, moments: &[f32], reset: bool) -> Result<(), String>;
    /// Whether it goes by [`Textures::bars`]. Else it gets a picture with the scene beside each bar once more in its place,
    /// and the bars are put over what it makes.
    fn knows_bars(&self) -> bool {
        false
    }
    /// Whether it can make its pictures on a compute queue beside the title's work: [`Generator::keep`] and then
    /// [`Generator::make`] in place of [`Generator::generate`].
    fn runs_beside(&self) -> bool {
        false
    }
    /// Keeps the frame, in the present's command buffer. `textures` has no outputs. The card is done with the last `make`.
    fn keep(&mut self, _commands: *mut c_void, _textures: &Textures, _told: &Told, _moments: &[f32], _reset: bool) -> Result<(), String> {
        Err("it makes nothing beside the title's work".to_owned())
    }
    /// Records the pictures of the frame last kept into a command buffer of the other queue.
    fn make(&mut self, _commands: *mut c_void, _outputs: &[Viewed]) -> Result<(), String> {
        Err("it makes nothing beside the title's work".to_owned())
    }
}

/// Which generator a present belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Fsr,
    Mvfg,
}

/// The moments to show (1 for the title's own), the moment at which the card finishes the frame, and how long the frame is
/// shown for if its moments were chosen by that (zero: as long as the frames take on the card).
pub type Planner = Box<dyn FnMut(Duration, bool) -> (Vec<f32>, f32, Duration) + Send>;

/// Who generates, and when.
pub struct Offer {
    /// Makes a generator for a picture.
    pub make: fn(kind: Kind, picture: &Texture, told: &Told) -> Result<Box<dyn Generator>, String>,
    /// Whether pictures are asked for now. Read at every present: the presenter goes over at the next one.
    pub asked: fn() -> Option<(Kind, u32)>,
    /// The moments of each frame, from the time between presents and whether this is a cut.
    pub plan: fn(Kind) -> Planner,
    /// The pictures besides the one counted for every present.
    pub extra: fn(Kind, usize),
    /// This generator is given up for the rest of the run, and why.
    pub gave_up: fn(kind: Kind, why: &str),
}

static OFFER: OnceLock<Offer> = OnceLock::new();

/// Frame generation can be had in this run.
pub fn offer(offer: Offer) {
    let _ = OFFER.set(offer);
}

/// Whether it is asked for now.
pub fn on() -> bool {
    asked().is_some()
}

pub(super) fn asked() -> Option<(Kind, u32)> {
    (OFFER.get()?.asked)()
}

/// A frame's inputs, from its upscaling to its present.
pub(super) struct Given {
    depth: Arc<CardImage>,
    vectors: Arc<CardImage>,
    told: Told,
    reset: bool,
    bars: Bars,
}

/// Inputs recorded on title lists that were not submitted yet.
static RECORDED: Mutex<Vec<(usize, Given)>> = Mutex::new(Vec::new());
static ANY_RECORDED: AtomicBool = AtomicBool::new(false);
/// The last frame submitted.
static SUBMITTED: Mutex<Option<Given>> = Mutex::new(None);
/// The bars of the last composite submitted, until a present takes them.
static BARS: AtomicU32 = AtomicU32::new(0);

fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The title's upscaler ran on `title_list`: its depth and motion vectors are copied there. `reset`: what was before does
/// not belong to this frame.
pub fn upscaled(title_list: usize, depth_and_vectors: [usize; 2], told: Told, reset: bool) {
    let [depth, vectors] = match foreign::copies(title_list, depth_and_vectors) {
        Ok(copies) => copies,
        Err(why) => {
            once!(warn, "lgx: frame generation: a frame goes without its inputs: {why}");
            return;
        }
    };
    let mut recorded = held(&RECORDED);
    // (Recorded again without a submission, or lists the title threw away.)
    recorded.retain(|(list, _)| *list != title_list);
    if recorded.len() >= 8 {
        recorded.remove(0);
    }
    recorded.push((title_list, Given { depth, vectors, told, reset, bars: Bars::default() }));
    ANY_RECORDED.store(true, Ordering::Release);
}

/// The title submits `lists`, in this order, on the thread that presents.
pub(crate) fn submitted(lists: &[This]) {
    if on() && let Some(bars) = lists.iter().rev().find_map(|&l| crate::obj::list::state(l).bars) {
        BARS.store(bars.0, Ordering::Relaxed);
    }
    if !ANY_RECORDED.load(Ordering::Acquire) {
        return;
    }
    let mut recorded = held(&RECORDED);
    for &list in lists {
        if let Some(i) = recorded.iter().position(|(l, _)| *l == list as usize) {
            let (_, given) = recorded.remove(i);
            put(&mut held(&SUBMITTED), given);
        }
    }
    ANY_RECORDED.store(!recorded.is_empty(), Ordering::Release);
}

/// `title_list` begins anew, or its frame is to go without pictures: what was recorded on it before is not this frame's.
pub fn forget(title_list: usize) {
    if ANY_RECORDED.load(Ordering::Acquire) {
        held(&RECORDED).retain(|(list, _)| *list != title_list);
    }
}

fn put(slot: &mut Option<Given>, mut given: Given) {
    // A frame no present took: its cut still counts.
    given.reset |= slot.as_ref().is_some_and(|earlier| earlier.reset);
    *slot = Some(given);
}

/// The inputs of the frame the title presents now.
pub(super) fn taken() -> Option<Given> {
    // (Turned off in between: the copies go all the same.)
    OFFER.get()?;
    let bars = Bars(BARS.swap(0, Ordering::Relaxed));
    if bars.rows(1080) != 0 {
        once!(info, rows = bars.rows(1080), of = 1080, "lgx: frame generation: the title's black bars are no part of the scene");
    }
    held(&SUBMITTED).take().filter(|_| on()).map(|given| Given { bars, ..given })
}

#[cfg(test)]
impl Given {
    pub(super) fn of(depth: Arc<CardImage>, vectors: Arc<CardImage>) -> Given {
        Given { depth, vectors, told: Arc::new(()), reset: false, bars: Bars::default() }
    }
}

/// What a present does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Step {
    /// The library is given the frame, started anew.
    pub anew: bool,
}

impl Step {
    /// Whether the picture it makes lies between two frames.
    pub(super) fn shows(self) -> bool {
        !self.anew
    }
}

/// `follows`: the last present was given to the library too.
fn step(follows: bool, reset: bool) -> Step {
    Step { anew: reset || !follows }
}

/// The formats a picture may have: of the cards' storage formats, and values as the display takes them.
fn taken_in(format: vk::Format) -> bool {
    matches!(format, vk::Format::R8G8B8A8_UNORM | vk::Format::A2B10G10R10_UNORM_PACK32)
}

/// The presenter's side.
#[derive(Default)]
pub(super) struct Between {
    generator: Option<Box<dyn Generator>>,
    making: Option<Receiver<Result<Box<dyn Generator>, String>>>,
    outputs: Vec<Arc<CardImage>>,
    /// The picture with the scene in the place of the title's bars, for a generator that cannot be told of them.
    filled: Option<Arc<CardImage>>,
    kind: Option<Kind>,
    plan: Option<Planner>,
    last: Option<Instant>,
    /// The last present was given to the library.
    follows: bool,
}

impl Between {
    fn give_up(&mut self, why: &str) {
        tracing::warn!("lgx: frame generation is off for the rest of the run: {why}");
        self.making = None;
        self.retire();
        if let Some(offer) = OFFER.get() {
            (offer.gave_up)(self.kind.unwrap(), why);
        }
    }

    pub(super) fn choose(&mut self, kind: Option<Kind>) {
        if self.kind != kind {
            self.retire();
            self.making = None;
            self.follows = false;
            self.last = None;
            self.kind = kind;
            self.plan = kind.map(|k| (OFFER.get().unwrap().plan)(k));
        }
    }

    /// Lets go what the card may still use.
    fn retire(&mut self) {
        let gone = (self.generator.take(), std::mem::take(&mut self.outputs), self.filled.take());
        if gone.0.is_some() || !gone.1.is_empty() {
            foreign::later(Box::new(move || drop(gone)));
        }
    }

    /// What to do with a present of `picture`, all of which is shown, unconverted. None: it is shown alone.
    pub(super) fn ready(&mut self, picture: &Arc<CardImage>, whole: bool, given: Option<&Given>, now: Instant) -> (Option<Step>, Vec<f32>, f32, Duration) {
        let gap = self.last.replace(now).map_or(Duration::ZERO, |last| now.saturating_duration_since(last));
        let step = self.can(picture, whole, given).map(|reset| step(self.follows, reset));
        self.follows = step.is_some();
        let (moments, start, long) = match (step, &mut self.plan) {
            (Some(step), Some(plan)) => plan(gap, step.anew),
            _ => (vec![1.0], 1.0, Duration::ZERO),
        };
        if moments.is_empty() {
            return (step, vec![1.0], 1.0, Duration::ZERO);
        }
        (step, moments, start, long)
    }

    /// Whether the library can take this frame, and if so whether the title calls it a cut.
    fn can(&mut self, picture: &Arc<CardImage>, whole: bool, given: Option<&Given>) -> Option<bool> {
        let kind = self.kind?;
        let given = given?;
        if !whole || !taken_in(picture.format) {
            once!(warn, format = ?picture.format, whole, "lgx: frame generation: not for this kind of picture (HDR, a part of a texture, or another format)");
            return None;
        }
        let as_texture = foreign::texture(picture);
        if self.generator.as_ref().is_some_and(|g| g.takes(&as_texture, &given.told)) {
            return Some(given.reset);
        }
        // Another size or render size: the old one goes, and a new one is made beside the run.
        self.retire();
        match &self.making {
            None => {
                let (done, making) = channel();
                let (make, told) = (OFFER.get()?.make, given.told.clone());
                let started = std::thread::Builder::new().name("lgx frame generation".to_owned()).spawn(move || {
                    let _ = done.send(make(kind, &as_texture, &told));
                });
                match started {
                    Ok(_) => self.making = Some(making),
                    Err(e) => self.give_up(&format!("no thread ({e})")),
                }
            }
            Some(making) => match making.try_recv() {
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.give_up("its library ended the thread that made it"),
                Ok(Err(why)) => self.give_up(&why),
                Ok(Ok(made)) => {
                    self.making = None;
                    // (Used from the next frame on, if it still fits.)
                    self.generator = Some(made);
                }
            },
        }
        None
    }

    /// Whether the pictures may be made on a queue beside the title's work.
    pub(super) fn runs_beside(&self) -> bool {
        self.generator.as_ref().is_some_and(|g| g.runs_beside())
    }

    /// Keeps the frame for [`Between::make`]. False: no pictures come of it.
    pub(super) fn keep(&mut self, d: &ash::Device, cb: vk::CommandBuffer, picture: &Arc<CardImage>, given: &Given, step: Step, moments: &[f32], apart: bool) -> bool {
        let textures = || Some(Textures { depth: viewed(&given.depth)?, vectors: viewed(&given.vectors)?, picture: viewed(picture)?, outputs: Vec::new(), apart, bars: given.bars.rows(picture.extent.height) });
        let Some(textures) = textures() else {
            self.give_up("no view of a texture");
            return false;
        };
        crate::tex::image::full_barrier(d, cb);
        let kept = self.generator.as_mut().unwrap().keep(ash::vk::Handle::as_raw(cb) as *mut c_void, &textures, &given.told, moments, step.anew);
        crate::tex::image::full_barrier(d, cb);
        if let Err(why) = &kept {
            self.give_up(why);
        }
        kept.is_ok() && step.shows() && !moments.is_empty()
    }

    /// Records the pictures of the frame last kept, on the queue beside the title's.
    pub(super) fn make(&mut self, cb: vk::CommandBuffer, outputs: &[Viewed]) -> Result<(), String> {
        self.generator.as_mut().ok_or("no generator")?.make(ash::vk::Handle::as_raw(cb) as *mut c_void, outputs)
    }

    /// Records all the pictures of a frame between full barriers.
    pub(super) fn record(&mut self, d: &ash::Device, cb: vk::CommandBuffer, picture: &Arc<CardImage>, given: &Given, step: Step, moments: &[f32], apart: bool) -> Vec<Arc<CardImage>> {
        // (Made in this very command buffer's time: their first layout is set here.)
        let begin = |image: &CardImage| {
            use vk::{AccessFlags2 as A, ImageLayout as L, PipelineStageFlags2 as S};
            lgx_vk::submit::image_barrier(d, cb, image.image, vk::ImageAspectFlags::COLOR, (L::UNDEFINED, S::ALL_COMMANDS, A::NONE), (L::GENERAL, S::ALL_COMMANDS, A::MEMORY_READ | A::MEMORY_WRITE));
        };
        if self.outputs.is_empty() {
            let most = self.generator.as_ref().unwrap().most();
            match (0..most).map(|_| output(picture)).collect::<Result<Vec<_>, _>>() {
                Ok(outputs) => {
                    outputs.iter().for_each(|o| begin(o));
                    self.outputs = outputs;
                }
                Err(why) => {
                    self.give_up(&why);
                    return Vec::new();
                }
            }
        }
        let bars = given.bars.rows(picture.extent.height);
        let fills = bars != 0 && !self.generator.as_ref().unwrap().knows_bars();
        if fills && self.filled.is_none() {
            self.filled = output(picture).ok();
            self.filled.iter().for_each(|f| begin(f));
        }
        let filled = self.filled.clone().filter(|_| fills);
        let textures = || Some(Textures {
            depth: viewed(&given.depth)?,
            vectors: viewed(&given.vectors)?,
            picture: viewed(filled.as_ref().unwrap_or(picture))?,
            outputs: self.outputs.iter().map(viewed).collect::<Option<_>>()?,
            apart,
            bars,
        });
        let Some(textures) = textures() else {
            self.give_up("no view of a texture");
            return Vec::new();
        };
        crate::tex::image::full_barrier(d, cb);
        let height = picture.extent.height;
        if let Some(filled) = &filled {
            rows(d, cb, picture, filled, [(0, 0, height)]);
            crate::tex::image::full_barrier(d, cb);
            rows(d, cb, picture, filled, [(bars, 0, bars), (height - 2 * bars, height - bars, bars)]);
            crate::tex::image::full_barrier(d, cb);
        }
        let made = self.generator.as_mut().unwrap().generate(ash::vk::Handle::as_raw(cb) as *mut c_void, &textures, &given.told, moments, step.anew);
        crate::tex::image::full_barrier(d, cb);
        if filled.is_some() && made.is_ok() {
            for made in &self.outputs[..moments.len()] {
                rows(d, cb, picture, made, [(0, 0, bars), (height - bars, height - bars, bars)]);
            }
            crate::tex::image::full_barrier(d, cb);
        }
        match made {
            Ok(()) if step.shows() => self.outputs[..moments.len()].to_vec(),
            Ok(()) => Vec::new(),
            Err(why) => {
                self.give_up(&why);
                Vec::new()
            }
        }
    }

    /// What was last recorded did not reach the card: the generator goes by frames that are not there. Another is made.
    pub(super) fn broken(&mut self) {
        self.retire();
        self.follows = false;
    }

    pub(super) fn extra(&self, count: usize) {
        if let Some(kind) = self.kind && self.generator.is_some() {
            (OFFER.get().unwrap().extra)(kind, count);
        }
    }
}

/// Copies rows of one picture to another of its size and format, both GENERAL: from, to, how many.
fn rows<const N: usize>(d: &ash::Device, cb: vk::CommandBuffer, from: &CardImage, to: &CardImage, parts: [(u32, u32, u32); N]) {
    let layers = vk::ImageSubresourceLayers { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, base_array_layer: 0, layer_count: 1 };
    let at = |y: u32| vk::Offset3D { x: 0, y: y as i32, z: 0 };
    let parts = parts.map(|(src, dst, height)| vk::ImageCopy { src_subresource: layers, src_offset: at(src), dst_subresource: layers, dst_offset: at(dst), extent: vk::Extent3D { width: from.extent.width, height, depth: 1 } });
    // SAFETY: a recording command buffer outside a pass, between full barriers; the rows lie in both pictures, which live
    // until the card is done.
    unsafe { d.cmd_copy_image(cb, from.image, vk::ImageLayout::GENERAL, to.image, vk::ImageLayout::GENERAL, &parts) };
}

pub(crate) fn viewed(image: &Arc<CardImage>) -> Option<Viewed> {
    use ash::vk::Handle;
    let key = crate::tex::image::ViewKey { format: vk::Format::UNDEFINED, view_type: vk::ImageViewType::TYPE_2D, mip: 0, mips: 1, layer: 0, layers: 1, depth_only: true, stencil: false };
    Some(Viewed { view: image.view(key)?.as_raw(), texture: foreign::texture(image) })
}

/// A texture the library writes the picture into.
fn output(picture: &CardImage) -> Result<Arc<CardImage>, String> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(picture.extent.width),
        Height: picture.extent.height,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: picture.desc.Format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let made = CardImage::streamed(&desc).map_err(|e| format!("no texture for the pictures ({e})"))?;
    if made.format != picture.format || !made.storage {
        return Err(format!("no texture of {:?} that programs write", picture.format));
    }
    Ok(made)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_shown_only_between_two_frames_that_belong_together() {
        assert!(step(true, false).shows());
        assert!(!step(false, false).shows(), "the first, or one behind a frame without inputs");
        assert!(!step(true, true).shows(), "a cut");
    }

    /// A generator that is not told of the bars sees the scene in their place, and what it makes has them again.
    #[test]
    fn bars_are_filled_for_the_generator_and_put_back() {
        use lgx_vk::HostBuffer;
        use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;
        /// Copies the picture it is given.
        struct Copies;
        impl Generator for Copies {
            fn takes(&self, _: &Texture, _: &Told) -> bool {
                true
            }
            fn generate(&mut self, cb: *mut c_void, t: &Textures, _: &Told, _: &[f32], _: bool) -> Result<(), String> {
                use ash::vk::Handle;
                let d = &crate::host::vk().unwrap().dev.raw;
                let layers = vk::ImageSubresourceLayers { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, base_array_layer: 0, layer_count: 1 };
                let all = vk::ImageCopy { src_subresource: layers, dst_subresource: layers, extent: vk::Extent3D { width: 64, height: 80, depth: 1 }, ..Default::default() };
                let of = |v: &Viewed| vk::Image::from_raw(v.texture.image);
                // SAFETY: the test's own images and command buffer.
                unsafe { d.cmd_copy_image(vk::CommandBuffer::from_raw(cb as u64), of(&t.picture), vk::ImageLayout::GENERAL, of(&t.outputs[0]), vk::ImageLayout::GENERAL, &[all]) };
                // (Kept for the test: what it saw.)
                SAW.store(t.picture.texture.image, Ordering::Relaxed);
                Ok(())
            }
        }
        static SAW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let Some(host) = crate::host::vk() else { return println!("skipped: no Vulkan card") };
        let (dev, d) = (&host.dev, &host.dev.raw);
        let desc = D3D12_RESOURCE_DESC { Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D, Width: 64, Height: 80, DepthOrArraySize: 1, MipLevels: 1, Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, ..Default::default() };
        let image = || CardImage::new(&desc).unwrap();
        let (picture, depth, vectors) = (image(), image(), image());
        let buffer = |usage| HostBuffer::new(dev, 64 * 80 * 4, usage, false).unwrap();
        let (mut up, made, saw) = (buffer(vk::BufferUsageFlags::TRANSFER_SRC), buffer(vk::BufferUsageFlags::TRANSFER_DST), buffer(vk::BufferUsageFlags::TRANSFER_DST));
        // Bars of 20 rows; each row of the scene has its number.
        for (i, px) in up.bytes_mut().chunks_exact_mut(4).take(64 * 80).enumerate() {
            let y = i / 64;
            px.fill(if (20..60).contains(&y) { y as u8 } else { 0 });
        }
        let card = crate::tex::on_card::Card::get().expect("a card");
        let mut between = Between { generator: Some(Box::new(Copies)), kind: Some(Kind::Fsr), ..Default::default() };
        let given = Given { bars: Bars(20 << 16 | 80), ..Given::of(depth.clone(), vectors.clone()) };
        card.run(|cb| {
            let all = vk::BufferImageCopy { image_subresource: vk::ImageSubresourceLayers { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, base_array_layer: 0, layer_count: 1 },
                image_extent: vk::Extent3D { width: 64, height: 80, depth: 1 }, ..Default::default() };
            use ash::vk::Handle;
            // SAFETY: the test's own images and buffers, alive until the card is done.
            unsafe { d.cmd_copy_buffer_to_image(cb, up.buffer, picture.image, vk::ImageLayout::GENERAL, &[all]) };
            let out = between.record(d, cb, &picture, &given, Step { anew: false }, &[0.5], false);
            // SAFETY: as above.
            unsafe {
                d.cmd_copy_image_to_buffer(cb, out[0].image, vk::ImageLayout::GENERAL, made.buffer, &[all]);
                d.cmd_copy_image_to_buffer(cb, vk::Image::from_raw(SAW.load(Ordering::Relaxed)), vk::ImageLayout::GENERAL, saw.buffer, &[all]);
            }
        });
        let of = |b: &HostBuffer| (0..80).map(|y| b.bytes()[y * 64 * 4]).collect::<Vec<_>>();
        let scene = |y: usize| match y { 0..20 => y + 20, 60.. => y - 20, _ => y } as u8;
        assert_eq!(of(&saw), (0..80).map(scene).collect::<Vec<_>>(), "the scene in their place");
        assert_eq!(of(&made), (0..80).map(|y| if (20..60).contains(&y) { y as u8 } else { 0 }).collect::<Vec<_>>(), "the bars again");
    }

    #[test]
    fn hdr_and_other_formats_are_left_alone() {
        assert!(taken_in(vk::Format::R8G8B8A8_UNORM) && taken_in(vk::Format::A2B10G10R10_UNORM_PACK32));
        assert!(!taken_in(vk::Format::R16G16B16A16_SFLOAT) && !taken_in(vk::Format::R8G8B8A8_SRGB));
    }
}
