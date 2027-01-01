//! The card's compute queue (`LGX_COMPUTE_QUEUE`), beside its graphics queue: what the title sends to compute queues runs
//! there, at the same time as its drawing.
//!
//! - Whatever both queues may use is shared by their families from its creation ([`Shared`]), so nothing is ever handed
//!   over from one to the other.
//! - A command buffer of the compute family may name none of the drawing stages in a barrier. Which ones those are is known
//!   here ([`own`]), and the barriers of [`crate::submit`] leave the drawing out for them ([`fit`]): a barrier only orders
//!   work of its own queue, where nothing is drawn. What the other queue did is waited for by semaphores, which take in all
//!   of memory.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, RwLock};

use ash::vk;

/// Whether the run asks for the compute queue.
pub fn asked() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| std::env::var("LGX_COMPUTE_QUEUE").is_ok_and(|v| v.trim() == "1"))
}

/// The families that share what is made, once a device has more than one.
static FAMILIES: OnceLock<[u32; 2]> = OnceLock::new();

/// From here on buffers and images are shared by these two families.
pub(crate) fn share(graphics: u32, compute: u32) {
    let _ = FAMILIES.set([graphics, compute]);
}

/// A description of a buffer or an image, for all queues that are in use.
pub trait Shared {
    fn shared(self) -> Self;
}

impl Shared for vk::BufferCreateInfo<'_> {
    fn shared(self) -> Self {
        match FAMILIES.get() {
            Some(both) => self.sharing_mode(vk::SharingMode::CONCURRENT).queue_family_indices(both),
            None => self,
        }
    }
}

impl Shared for vk::ImageCreateInfo<'_> {
    fn shared(self) -> Self {
        match FAMILIES.get() {
            Some(both) => self.sharing_mode(vk::SharingMode::CONCURRENT).queue_family_indices(both),
            None => self,
        }
    }
}

/// The command buffers of the compute family, with their pools.
static OWN: RwLock<Option<HashMap<vk::CommandBuffer, vk::CommandPool>>> = RwLock::new(None);
/// Whether there ever was one: most runs, and most barriers, need look no further.
static ANY: AtomicBool = AtomicBool::new(false);

/// `cb` is of `pool`, which is on the compute family.
pub fn own(pool: vk::CommandPool, cb: vk::CommandBuffer) {
    ANY.store(true, Ordering::Release);
    OWN.write().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(cb, pool);
}

/// `pool` is about to be destroyed with its command buffers: the driver may give their names to others.
pub fn forget(pool: vk::CommandPool) {
    if ANY.load(Ordering::Acquire)
        && let Some(own) = OWN.write().unwrap_or_else(|e| e.into_inner()).as_mut()
    {
        own.retain(|_, of| *of != pool);
    }
}

/// Whether `cb` goes to the compute queue: nothing can be drawn in it.
pub fn is_compute(cb: vk::CommandBuffer) -> bool {
    ANY.load(Ordering::Acquire) && OWN.read().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|own| own.contains_key(&cb))
}

/// One side of a barrier in `cb`: as it is, or what of it the compute queue has.
pub(crate) fn fit(cb: vk::CommandBuffer, side: (vk::PipelineStageFlags2, vk::AccessFlags2)) -> (vk::PipelineStageFlags2, vk::AccessFlags2) {
    if is_compute(cb) { undrawn(side) } else { side }
}

/// The part of `stages` and `access` that is not about drawing.
fn undrawn((stages, access): (vk::PipelineStageFlags2, vk::AccessFlags2)) -> (vk::PipelineStageFlags2, vk::AccessFlags2) {
    use vk::{AccessFlags2 as A, PipelineStageFlags2 as S};
    const ALL: S = S::from_raw(S::ALL_COMMANDS.as_raw() | S::BOTTOM_OF_PIPE.as_raw() | S::TOP_OF_PIPE.as_raw());
    const SHADERS: S = S::from_raw(S::COMPUTE_SHADER.as_raw() | S::ACCELERATION_STRUCTURE_BUILD_KHR.as_raw() | S::RAY_TRACING_SHADER_KHR.as_raw());
    const COPIES: S = S::from_raw(S::ALL_TRANSFER.as_raw() | S::COPY.as_raw() | S::CLEAR.as_raw());
    const REST: S = S::from_raw(S::DRAW_INDIRECT.as_raw() | S::HOST.as_raw() | S::ACCELERATION_STRUCTURE_COPY_KHR.as_raw() | S::CONDITIONAL_RENDERING_EXT.as_raw());
    const DRAWN: A = A::from_raw(
        A::COLOR_ATTACHMENT_READ.as_raw()
            | A::COLOR_ATTACHMENT_WRITE.as_raw()
            | A::DEPTH_STENCIL_ATTACHMENT_READ.as_raw()
            | A::DEPTH_STENCIL_ATTACHMENT_WRITE.as_raw()
            | A::INPUT_ATTACHMENT_READ.as_raw()
            | A::INDEX_READ.as_raw()
            | A::VERTEX_ATTRIBUTE_READ.as_raw(),
    );
    const SHADED: A = A::from_raw(A::SHADER_READ.as_raw() | A::SHADER_WRITE.as_raw() | A::SHADER_SAMPLED_READ.as_raw() | A::SHADER_STORAGE_READ.as_raw() | A::SHADER_STORAGE_WRITE.as_raw() | A::UNIFORM_READ.as_raw());
    const COPIED: A = A::from_raw(A::TRANSFER_READ.as_raw() | A::TRANSFER_WRITE.as_raw());
    let stages = stages & (ALL | SHADERS | COPIES | REST);
    if stages.is_empty() {
        return (S::NONE, A::NONE);
    }
    let mut access = access & !DRAWN;
    if !stages.intersects(ALL) {
        // (An access whose stages went with the drawing.)
        if !stages.intersects(SHADERS) {
            access &= !SHADED;
        }
        if !stages.intersects(COPIES | S::ACCELERATION_STRUCTURE_BUILD_KHR | S::ACCELERATION_STRUCTURE_COPY_KHR) {
            access &= !COPIED;
        }
        if !stages.intersects(S::DRAW_INDIRECT | S::ACCELERATION_STRUCTURE_BUILD_KHR) {
            access &= !A::INDIRECT_COMMAND_READ;
        }
    }
    (stages, access)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ash::vk::Handle;
    use vk::{AccessFlags2 as A, PipelineStageFlags2 as S};

    #[test]
    fn nothing_of_drawing_is_left_in_a_compute_barrier() {
        let any = (S::ALL_COMMANDS, A::MEMORY_READ | A::MEMORY_WRITE);
        assert_eq!(undrawn(any), any);
        assert_eq!(undrawn((S::COLOR_ATTACHMENT_OUTPUT | S::EARLY_FRAGMENT_TESTS, A::COLOR_ATTACHMENT_WRITE)), (S::NONE, A::NONE));
        assert_eq!(undrawn((S::FRAGMENT_SHADER | S::COMPUTE_SHADER, A::SHADER_READ)), (S::COMPUTE_SHADER, A::SHADER_READ));
        // What only a drawing stage read goes with it, also where another stage stays.
        assert_eq!(undrawn((S::FRAGMENT_SHADER | S::DRAW_INDIRECT, A::SHADER_READ | A::INDIRECT_COMMAND_READ)), (S::DRAW_INDIRECT, A::INDIRECT_COMMAND_READ));
        assert_eq!(undrawn((S::ALL_COMMANDS, A::SHADER_READ | A::COLOR_ATTACHMENT_READ)), (S::ALL_COMMANDS, A::SHADER_READ));
        assert_eq!(undrawn((S::COMPUTE_SHADER | S::ALL_TRANSFER, A::SHADER_WRITE | A::TRANSFER_WRITE)), (S::COMPUTE_SHADER | S::ALL_TRANSFER, A::SHADER_WRITE | A::TRANSFER_WRITE));
    }

    #[test]
    fn a_command_buffer_is_known_until_its_pool_goes() {
        let (pool, other) = (vk::CommandPool::from_raw(0x71), vk::CommandPool::from_raw(0x72));
        let [a, b, c] = [0x7101, 0x7201, 0x7301].map(vk::CommandBuffer::from_raw);
        own(pool, a);
        own(other, b);
        assert_eq!([a, b, c].map(is_compute), [true, true, false]);
        forget(pool);
        assert_eq!([a, b, c].map(is_compute), [false, true, false]);
        forget(other);
        assert!(!is_compute(b));
    }
}
