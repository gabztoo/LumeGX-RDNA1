//! MVFG on the Vulkan layer: the passes of `larp_gpu::mvfg_vulkan`, run by `lgx_gpu::rec::foreign::mvfg` in the present.

use larp_gpu::fsrfg_vulkan as fsr;
use larp_gpu::mvfg_vulkan::{PROGRAMS, Plan};
use lgx_gpu::obj::present::between;
use lgx_gpu::rec::foreign::Texture;
use lgx_gpu::rec::foreign::mvfg::{Engine, Given, Work};

/// The most pictures between two of the title's (4x).
const MOST: usize = 4;

/// A generator for pictures like `picture`.
pub fn make(picture: &Texture, told: &between::Told) -> Result<Box<dyn between::Generator>, String> {
    let told = told.downcast_ref::<fsr::Told>().ok_or("the frame's values are not the upscaler's")?;
    let dev = &lgx_gpu::host::vk().ok_or("no Vulkan device")?.dev;
    let started = std::time::Instant::now();
    let plan = Plan::new(picture.extent, told);
    let sizes = plan.sizes();
    let engine = Engine::make(dev, &PROGRAMS, &sizes.levels, sizes.keys)?;
    tracing::info!(ms = started.elapsed().as_millis() as u64, picture = ?picture.extent, render = ?told.render, "MVFG frame generation: made for Vulkan");
    Ok(Box::new(Ours { format: picture.format, plan, engine }))
}

struct Ours {
    format: i32,
    plan: Plan,
    engine: Engine,
}

impl between::Generator for Ours {
    fn takes(&self, picture: &Texture, told: &between::Told) -> bool {
        self.format == picture.format && told.downcast_ref::<fsr::Told>().is_some_and(|told| self.plan.takes(picture.extent, told))
    }

    fn most(&self) -> usize {
        MOST
    }

    fn generate(&mut self, commands: *mut std::ffi::c_void, t: &between::Textures, told: &between::Told, moments: &[f32], reset: bool) -> Result<(), String> {
        let told = told.downcast_ref::<fsr::Told>().ok_or("the frame's values are not the upscaler's")?;
        let given = Given { depth: &t.depth, vectors: &t.vectors, picture: &t.picture, outputs: &t.outputs };
        let follows = self.engine.follows(&given)?;
        let works = self.plan.frame(told, moments, t.apart, reset || !follows);
        let works: Vec<_> = works.iter().map(|w| Work { pass: w.pass, picture: w.picture, constants: &w.constants, groups: w.groups }).collect();
        // SAFETY: the present's recording command buffer, outside a pass and between full barriers; the layer keeps the
        // textures until the card is done with it.
        unsafe { self.engine.record(commands, &given, &works) }
    }
}
