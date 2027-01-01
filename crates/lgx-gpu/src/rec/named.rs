//! Barriers that name memory (`LGX_NAMED_BARRIERS`).
//!
//! On RDNA1 AMD's driver empties the card's whole L2 cache at every barrier for all memory behind a write, thousands of
//! times a frame, and does not where the memory is named ([`lgx_vk::submit::barrier_on`]).
//!
//! - 0, the default: every barrier is for all memory.
//! - 1: the layer's own barriers name what they are about: the stream of the mesh programs, capped records, the order of
//!   passes on one target. This is plain Vulkan and holds on any driver.
//! - 2: the title's too. Its programs reach all of its memory by address, so its barriers name every buffer over title
//!   memory ([`lgx_vk::mem::TitleMemory::buffers`]: the pieces of the claimed windows, some dozens, never destroyed), whole,
//!   and the images they are about: those of the title's own texture barriers, those drawn into, and those only views by
//!   address know ([`loose`]). Where one may be about images nothing names (work of programs that store to images, then a
//!   global barrier from unordered to unordered access; copies of images), it stays for all memory. This is plain Vulkan
//!   too: a buffer's or an image's barrier holds for all accesses to the memory it names, by address or not.
//!
//! What the CPU may read has to leave the L2: barriers ahead of a word for the CPU stay for all memory, and each submission
//! ends with one ([`kept_in_cache`]).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use ash::vk;
use lgx_vk::submit::NamedImage;
use vk::AccessFlags2 as A;

use crate::tex::CardImage;

pub const NAMED: &str = "LGX_NAMED_BARRIERS";

/// `f` for `img` and the twins its unordered access views are of.
pub fn each(img: &CardImage, mut f: impl FnMut(vk::Image, vk::ImageAspectFlags)) {
    f(img.image, img.aspect());
    if let Some(t) = &img.twins {
        for twin in std::iter::once(&t.depth).chain(&t.stencil) {
            f(twin.image, twin.aspect());
        }
    }
}

/// Images that programs may write through a view by address, of another shape or format than the title's texture there:
/// no texture barrier names them.
static LOOSE: Mutex<Vec<Weak<CardImage>>> = Mutex::new(Vec::new());
static ANY_LOOSE: AtomicBool = AtomicBool::new(false);
/// More than this many are not named one by one.
const MOST_LOOSE: usize = 16;

/// Programs may write `img`, which no title texture stands for.
pub fn loose(img: &Arc<CardImage>) {
    let mut all = LOOSE.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|i| i.strong_count() > 0);
    if all.iter().any(|i| std::ptr::eq(i.as_ptr(), Arc::as_ptr(img))) {
        return;
    }
    all.push(Arc::downgrade(img));
    ANY_LOOSE.store(true, Ordering::Release);
    let n = all.len();
    drop(all);
    if n.is_power_of_two() {
        tracing::info!(n, most = MOST_LOOSE, width = img.extent.width, height = img.extent.height, "lgx: programs write images that only views by address know; barriers name them, or all memory past the most");
    }
}

/// The [`loose`] images: a list that names one keeps it, also to run again. `None`: there are too many.
pub fn all_loose() -> Option<Vec<Arc<CardImage>>> {
    if !ANY_LOOSE.load(Ordering::Acquire) {
        return Some(Vec::new());
    }
    // (Out of the lock before any is let go.)
    let all: Vec<_> = LOOSE.lock().unwrap_or_else(|e| e.into_inner()).iter().filter_map(Weak::upgrade).collect();
    (all.len() <= MOST_LOOSE).then_some(all)
}

/// The level the switch asks for (read once).
fn asked() -> u8 {
    static ASKED: OnceLock<u8> = OnceLock::new();
    *ASKED.get_or_init(|| {
        let level = std::env::var(NAMED).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0u8).min(2);
        if level != 0 {
            tracing::info!(level, "lgx: barriers name memory");
        }
        level
    })
}

#[cfg(test)]
thread_local! {
    static FORCED: std::cell::Cell<Option<u8>> = const { std::cell::Cell::new(None) };
}

/// `f` with the level `level` on this thread.
#[cfg(test)]
pub fn at_level<T>(level: u8, f: impl FnOnce() -> T) -> T {
    let before = FORCED.replace(Some(level));
    let done = f();
    FORCED.set(before);
    done
}

/// The level a test forces on this thread.
#[cfg(test)]
pub fn forced() -> Option<u8> {
    FORCED.get()
}

pub fn level() -> u8 {
    #[cfg(test)]
    if let Some(level) = FORCED.get() {
        return level;
    }
    asked()
}

/// Whether what the title's work wrote may stay in the L2 behind its barriers: each submission then ends with a barrier for
/// all memory, so that the CPU finds it all once the submission is done.
pub fn kept_in_cache() -> bool {
    asked() == 2
}

/// `buffer`, if a barrier of the layer's own is to name it.
pub fn name(buffer: vk::Buffer) -> Option<vk::Buffer> {
    (level() > 0).then_some(buffer)
}

const TARGETS: [A; 2] = [
    A::from_raw(A::COLOR_ATTACHMENT_READ.as_raw() | A::COLOR_ATTACHMENT_WRITE.as_raw()),
    A::from_raw(A::DEPTH_STENCIL_ATTACHMENT_READ.as_raw() | A::DEPTH_STENCIL_ATTACHMENT_WRITE.as_raw()),
];
const TARGET_STAGES: vk::PipelineStageFlags2 = vk::PipelineStageFlags2::from_raw(
    vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT.as_raw() | vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS.as_raw() | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS.as_raw(),
);
const SHADERS: A = A::from_raw(A::SHADER_READ.as_raw() | A::SHADER_WRITE.as_raw());
const COPIES: A = A::from_raw(A::TRANSFER_READ.as_raw() | A::TRANSFER_WRITE.as_raw());
/// What can be done with a buffer.
const BUFFER: A = A::from_raw(SHADERS.as_raw() | COPIES.as_raw() | A::UNIFORM_READ.as_raw() | A::INDIRECT_COMMAND_READ.as_raw() | A::INDEX_READ.as_raw());

/// Those of `asked` among `can`, `MEMORY_*` standing for all of them that write, or read.
fn part(asked: A, can: A) -> A {
    let writes = A::SHADER_WRITE | A::TRANSFER_WRITE | A::COLOR_ATTACHMENT_WRITE | A::DEPTH_STENCIL_ATTACHMENT_WRITE;
    let mut all = asked & can;
    if asked.contains(A::MEMORY_WRITE) {
        all |= can & writes;
    }
    if asked.contains(A::MEMORY_READ) {
        all |= can & !writes;
    }
    all
}

/// The part of a barrier from `before` to `after` that is about an image with `planes`.
pub fn image((image, planes): (vk::Image, vk::ImageAspectFlags), before: A, after: A) -> NamedImage {
    let can = TARGETS[usize::from(!planes.contains(vk::ImageAspectFlags::COLOR))] | SHADERS | COPIES;
    NamedImage { image, planes, before: part(before, can), after: part(after, can) }
}

/// Every buffer over title memory.
fn title() -> Option<Arc<[vk::Buffer]>> {
    #[cfg(test)]
    if super::pass::tests::stub().is_some() {
        let one: Arc<[vk::Buffer]> = vec![vk::Handle::from_raw(1)].into();
        return Some(one);
    }
    let all = crate::host::vk()?.memory.buffers();
    if all.is_none() {
        crate::obj::once!(warn, "lgx: title memory outside the claimed windows: the title's barriers are for all memory while it is there");
    }
    all
}

/// Records a title barrier as one for title memory and `images`. False: not recorded, title memory cannot be named.
pub(super) fn barrier(d: &ash::Device, cb: vk::CommandBuffer, images: &[(vk::Image, vk::ImageAspectFlags)], from: (vk::PipelineStageFlags2, A), to: (vk::PipelineStageFlags2, A)) -> bool {
    let (before, after) = (part(from.1, BUFFER), part(to.1, BUFFER));
    let images: Vec<_> = images.iter().map(|&i| image(i, from.1, to.1)).collect();
    // (Behind targets alone nothing of title memory was written, and the images carry the stages. Behind reads too the
    // buffers are named, if the next uses are of any: what was written before those reads is made visible to them here,
    // and nowhere else.)
    if before.is_empty() && !images.is_empty() && (TARGET_STAGES.contains(from.0) || after.is_empty()) {
        lgx_vk::submit::barrier_on(d, cb, &[], &images, (from.0, before), (to.0, after));
        return true;
    }
    let Some(buffers) = title() else { return false };
    lgx_vk::submit::barrier_on(d, cb, &buffers, &images, (from.0, before), (to.0, after));
    true
}
