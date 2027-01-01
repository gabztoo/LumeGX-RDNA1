//! Frame generation: a picture between the title's last one and this, made by another library ([`offer`]) in the present's
//! own command buffer, and shown before it ([`super::paced`]).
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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use ash::vk;
use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

use crate::obj::{This, once};
use crate::rec::foreign::{self, Texture};
use crate::tex::CardImage;

/// What the title told its upscaler, as the library's side wants it.
pub type Told = Arc<dyn Any + Send + Sync>;

/// The textures of one generation, all in the GENERAL layout, in which they are to be left.
pub struct Textures {
    pub depth: Texture,
    pub vectors: Texture,
    pub picture: Texture,
    /// Of the picture's size and format, written: one for each moment.
    pub outputs: Vec<Texture>,
    /// The title gives its interface on a plane of its own: `picture` has none of it.
    pub apart: bool,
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
}

/// Who generates, and when.
pub struct Offer {
    /// Makes a generator for a picture.
    pub make: fn(picture: &Texture, told: &Told) -> Result<Box<dyn Generator>, String>,
    /// Whether pictures are asked for now. Read at every present: the presenter goes over at the next one.
    pub asked: fn() -> bool,
    /// None are made for the rest of the run, and why.
    pub gave_up: fn(why: &str),
}

static OFFER: OnceLock<Offer> = OnceLock::new();

/// Frame generation can be had in this run.
pub fn offer(offer: Offer) {
    let _ = OFFER.set(offer);
}

/// Whether it is asked for now.
pub fn on() -> bool {
    OFFER.get().is_some_and(|o| (o.asked)())
}

/// A frame's inputs, from its upscaling to its present.
pub(super) struct Given {
    depth: Arc<CardImage>,
    vectors: Arc<CardImage>,
    told: Told,
    reset: bool,
}

/// Inputs recorded on title lists that were not submitted yet.
static RECORDED: Mutex<Vec<(usize, Given)>> = Mutex::new(Vec::new());
static ANY_RECORDED: AtomicBool = AtomicBool::new(false);
/// The last frame submitted.
static SUBMITTED: Mutex<Option<Given>> = Mutex::new(None);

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
    recorded.push((title_list, Given { depth, vectors, told, reset }));
    ANY_RECORDED.store(true, Ordering::Release);
}

/// The title submits `lists`, in this order, on the thread that presents.
pub(crate) fn submitted(lists: &[This]) {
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

fn put(slot: &mut Option<Given>, mut given: Given) {
    // A frame no present took: its cut still counts.
    given.reset |= slot.as_ref().is_some_and(|earlier| earlier.reset);
    *slot = Some(given);
}

/// The inputs of the frame the title presents now.
pub(super) fn taken() -> Option<Given> {
    // (Turned off in between: the copies go all the same.)
    OFFER.get()?;
    held(&SUBMITTED).take().filter(|_| on())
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
    output: Option<Arc<CardImage>>,
    /// The last present was given to the library.
    follows: bool,
    /// Given up for the run.
    off: bool,
}

impl Between {
    fn give_up(&mut self, why: &str) {
        tracing::warn!("lgx: frame generation is off for the rest of the run: {why}");
        self.off = true;
        self.retire();
        if let Some(offer) = OFFER.get() {
            (offer.gave_up)(why);
        }
    }

    /// Turned off: what it holds on the card goes, and the next picture begins anew. (One still being made is taken when it is
    /// turned on again.)
    pub(super) fn rests(&mut self) {
        self.follows = false;
        self.retire();
    }

    /// Lets go what the card may still use.
    fn retire(&mut self) {
        let gone = (self.generator.take(), self.output.take());
        if gone.0.is_some() || gone.1.is_some() {
            foreign::later(Box::new(move || drop(gone)));
        }
    }

    /// What to do with a present of `picture`, all of which is shown, unconverted. None: it is shown alone.
    pub(super) fn ready(&mut self, picture: &Arc<CardImage>, whole: bool, given: Option<&Given>) -> Option<Step> {
        let step = self.can(picture, whole, given).map(|reset| step(self.follows, reset));
        self.follows = step.is_some();
        step
    }

    /// Whether the library can take this frame, and if so whether the title calls it a cut.
    fn can(&mut self, picture: &Arc<CardImage>, whole: bool, given: Option<&Given>) -> Option<bool> {
        if self.off {
            return None;
        }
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
                    let _ = done.send(make(&as_texture, &told));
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
                    match output(picture) {
                        // (Used from the next frame on, if it still fits.)
                        Ok(output) => (self.generator, self.output) = (Some(made), Some(output)),
                        Err(why) => self.give_up(&why),
                    }
                }
            },
        }
        None
    }

    /// Records the generation, between full barriers. The picture to show before `picture`.
    pub(super) fn record(&mut self, d: &ash::Device, cb: vk::CommandBuffer, picture: &CardImage, given: &Given, step: Step) -> Option<Arc<CardImage>> {
        let (generator, output) = (self.generator.as_mut()?, self.output.clone()?);
        let textures = Textures { depth: foreign::texture(&given.depth), vectors: foreign::texture(&given.vectors), picture: foreign::texture(picture), outputs: vec![foreign::texture(&output)], apart: false };
        crate::tex::image::full_barrier(d, cb);
        let made = generator.generate(ash::vk::Handle::as_raw(cb) as *mut c_void, &textures, &given.told, &[0.5], step.anew);
        crate::tex::image::full_barrier(d, cb);
        match made {
            Ok(()) => step.shows().then_some(output),
            Err(why) => {
                self.give_up(&why);
                None
            }
        }
    }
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
    let made = CardImage::new(&desc).map_err(|e| format!("no texture for the pictures ({e})"))?;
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

    #[test]
    fn hdr_and_other_formats_are_left_alone() {
        assert!(taken_in(vk::Format::R8G8B8A8_UNORM) && taken_in(vk::Format::A2B10G10R10_UNORM_PACK32));
        assert!(!taken_in(vk::Format::R16G16B16A16_SFLOAT) && !taken_in(vk::Format::R8G8B8A8_SRGB));
    }
}
