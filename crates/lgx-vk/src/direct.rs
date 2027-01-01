//! The console's own code as pipelines of our Vulkan driver for the RX 5000 cards. It takes finished machine code as a shader
//! module, a header in front of it, and has the card's front end put the user data into registers: no carrier,
//! no opening, no binary to take apart ([`crate::native`] is the way with AMD's driver).
//!
//! The header is the driver's `lgxd_native.h`: version 2, which has the title's name of the program, or 1 where the driver
//! knows no more. The driver looks at the code and refuses what this card cannot run;
//! such a program is translated.

use std::ffi::{CStr, c_char};
use std::sync::Arc;

use ash::vk;

use crate::native::{Compute, Input, Pixel};
use crate::pipeline::{GraphicsState, with_graphics_ci};
use crate::spirv::{Module, Place, pipeline_keyed, unkept_of};
use crate::{Device, Error, Result};

const MAGIC: u32 = 0x4E58_474C;
/// The newest version of the header that is made here.
pub const VERSION: u32 = 2;
const GFX10_1: u32 = 0x000A_0100;
/// Words of the header's first version, and of the second.
const HEAD: usize = 64;
const HEAD_2: usize = 72;
/// Compute and pixel programs, a bit each.
const STAGES: u32 = 3;

type CapsFn = unsafe extern "system" fn(vk::Device, *mut Caps) -> vk::Result;
type ReasonFn = unsafe extern "system" fn(vk::Device) -> *const c_char;
type FormatsFn = unsafe extern "system" fn(vk::Device, *const vk::GraphicsPipelineCreateInfo, *mut u32) -> vk::Result;

/// `LgxdNativeCaps`.
#[repr(C)]
#[derive(Default)]
struct Caps {
    bytes: u32,
    version: u32,
    target: u32,
    stages: u32,
    /// Most user registers of compute and of pixel programs, bytes of group memory, threads of a group.
    most: [u32; 4],
}

/// The driver's functions for finished code.
pub struct Direct {
    reason: ReasonFn,
    formats: FormatsFn,
    /// Of the header it is given.
    pub version: u32,
}

impl Direct {
    /// Those of `device`'s driver; none with any other driver, or on a card it takes no code for.
    ///
    /// # Safety
    /// `device` is a live device of `instance`.
    pub unsafe fn of(instance: &ash::Instance, device: vk::Device) -> Option<Direct> {
        // SAFETY: per the caller; the types are those of the driver's header.
        unsafe {
            let load = |n: &CStr| instance.get_device_proc_addr(device, n.as_ptr());
            let caps = std::mem::transmute::<unsafe extern "system" fn(), CapsFn>(load(c"vkGetNativeCodeCapsLGXD")?);
            let reason = std::mem::transmute::<unsafe extern "system" fn(), ReasonFn>(load(c"vkGetNativeCodeReasonLGXD")?);
            let formats = std::mem::transmute::<unsafe extern "system" fn(), FormatsFn>(load(c"vkGetNativeExportFormatsLGXD")?);
            let mut c = Caps { bytes: size_of::<Caps>() as u32, ..Caps::default() };
            let fits = caps(device, &mut c) == vk::Result::SUCCESS && c.version >= 1 && c.target == GFX10_1 && c.stages & STAGES == STAGES;
            tracing::info!(version = c.version, target = format!("{:#x}", c.target), stages = c.stages, used = fits, "lgx vk: the driver takes finished machine code");
            fits.then_some(Direct { reason, formats, version: c.version.min(VERSION) })
        }
    }

    /// `e`, with what the driver says of this thread's last module.
    fn refused(&self, dev: &Device, e: Error) -> Error {
        // SAFETY: a live device; the text stands until this thread's next module.
        let why = unsafe {
            let p = (self.reason)(dev.raw.handle());
            if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
        };
        if why.is_empty() { e } else { Error::Pipeline(format!("the driver refuses it: {why}")) }
    }

    /// The export format of each target a pipeline of `state` writes, four bits a target.
    fn formats(&self, dev: &Device, state: &GraphicsState) -> Result<u32> {
        let layout = dev.buffer_route.as_ref().map_or(vk::PipelineLayout::null(), |l| l.pipeline);
        let mut formats = 0;
        // SAFETY: a live device; what the create info points to lives in the call, and the function reads no stage of it.
        let r = with_graphics_ci(&dev.caps, state, &[], layout, false, std::ptr::null(), |ci| unsafe { (self.formats)(dev.raw.handle(), ci, &mut formats) });
        r.result().map_err(Error::from)?;
        Ok(formats)
    }

    pub(crate) fn compute(&self, dev: &Arc<Device>, c: &Compute) -> Result<vk::Pipeline> {
        let words = compute_module(c, self.version)?;
        let module = Module { stage: vk::ShaderStageFlags::COMPUTE, words: &words, wave64: c.wave64 };
        unkept_of(dev, &[module], None).map_err(|e| self.refused(dev, e))
    }

    /// The pipeline of the stages `before` and the pixel program `p`, and where the store has it. (The driver compiles
    /// those before it each time it is not kept, which takes as long as for any pipeline.)
    pub(crate) fn graphics(&self, dev: &Arc<Device>, before: &[Module], state: &GraphicsState, p: &Pixel) -> Result<(vk::Pipeline, Option<Place>)> {
        let words = pixel_module(p, self.formats(dev, state)?, self.version)?;
        let mut modules = before.to_vec();
        modules.push(Module { stage: vk::ShaderStageFlags::FRAGMENT, words: &words, wave64: p.wave64 });
        pipeline_keyed(dev, &modules, Some(state), 0).map(|(p, place)| (p.raw, place)).map_err(|e| self.refused(dev, e))
    }
}

/// What the headers of both stages say, and the code behind.
struct Start {
    version: u32,
    name: u128,
    stage: u32,
    wave64: bool,
    vgprs: u32,
    user: u32,
    first_word: u32,
    float_mode: u8,
    flags: u32,
}

fn module(s: &Start, own: &[u32], code: &[u32]) -> Vec<u32> {
    // (s_inst_prefetch 3 first, as AMD's compiler begins.)
    let bytes = 4 * (code.len() as u32 + 1);
    let head = if s.version >= 2 { HEAD_2 } else { HEAD };
    let mut w = vec![
        MAGIC, s.version, 4 * head as u32, GFX10_1, s.stage, if s.wave64 { 64 } else { 32 }, bytes, bytes, s.vgprs, 106, s.user, s.first_word, s.float_mode.into(), s.flags, 0, 0,
    ];
    w.extend_from_slice(own);
    w.resize(HEAD, 0);
    if s.version >= 2 {
        // (No program has more user words than registers: no address of the pushed ones behind it.)
        w.extend(crate::lgxd::name_words(s.name));
        w.resize(HEAD_2, 0);
    }
    w.push(0xBFA0_0003);
    w.extend_from_slice(code);
    w
}

/// The module of a compute program, with a header of `version`.
pub fn compute_module(c: &Compute, version: u32) -> Result<Vec<u32>> {
    let user = c.rsrc2 >> 1 & 0x1F;
    if c.rsrc2 & 1 != 0 || user > 16 {
        return Err(Error::Pipeline("a compute program that starts in a way not known here".into()));
    }
    let components = (c.rsrc2 >> 11 & 3) + 1;
    let [x, y, z] = c.threads;
    let own = [x, y, z, (c.rsrc2 >> 15 & 0x1FF) * 512, c.rsrc2 >> 7 & 0xF, components];
    let s = Start { version, name: c.name, stage: 0, wave64: c.wave64, vgprs: u32::from(c.code.vgprs).max(components), user, first_word: 0, float_mode: c.float_mode, flags: 0 };
    Ok(module(&s, &own, &c.code.words))
}

fn input(i: &Input) -> u32 {
    let from = i.location.unwrap_or(0xFF | u32::from(i.default & 3) << 8);
    from | u32::from(i.flat) << 16 | u32::from(i.half) << 17 | u32::from(i.half && i.second_half) << 18
}

/// The module of a pixel program for targets that take `formats`, four bits each.
pub fn pixel_module(p: &Pixel, formats: u32, version: u32) -> Result<Vec<u32>> {
    // (Exports are numbered without the targets that take none.)
    let format = |k: u8| if p.targets >> k & 1 != 0 { formats >> (4 * k) & 0xF } else { 0 };
    let code = p.finished(|k| Ok(((0..k).filter(|&j| format(j) != 0).count() as u8, format(k) as usize)))?;
    if (0..8).any(|k| format(k) != 0 && !p.exports.iter().any(|e| e.0 == k)) {
        return Err(Error::Pipeline("a target the program does not write".into()));
    }
    if p.inputs.len() > 32 || p.inputs.iter().any(|i| i.location.is_some_and(|l| l >= 32)) {
        return Err(Error::Pipeline("inputs past the last place".into()));
    }
    let taken = (0..8).fold(0, |m, k| m | format(k) << (4 * k));
    // Of DB_SHADER_CONTROL what the program does itself: depth, stencil and mask exports, discard, early and conservative depth.
    let mut own = vec![p.input_addr, p.input_addr, p.db_shader_control & 0x7143, taken, p.inputs.len() as u32];
    own.resize(16, 0);
    own.extend(p.inputs.iter().map(input));
    let s = Start { version, name: p.name, stage: 1, wave64: p.wave64, vgprs: code.vgprs.max(1).into(), user: p.user, first_word: p.first_word, float_mode: p.float_mode, flags: u32::from(p.per_sample) << 1 };
    Ok(module(&s, &own, &code.words))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lgx_isa::navi10::translate;

    const END: u32 = 0xBF81_0000;

    fn code(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    #[test]
    fn a_compute_module_says_how_it_starts() {
        let c = translate(&code(&[END]), true, 2, None).unwrap();
        // 7 user registers, group numbers x and z, two thread numbers, 1,024 bytes of group memory.
        let rsrc2 = 7 << 1 | 1 << 7 | 1 << 9 | 1 << 11 | 2 << 15;
        let name = 0x0123_4567_89ab_cdef_0011_2233_4455_6677;
        let of = |rsrc2| Compute { name, code: &c, wave64: true, rsrc2, threads: [8, 4, 1], float_mode: 0xC0, registers: false };
        let m = compute_module(&of(rsrc2), 1).unwrap();
        assert_eq!(m[..HEAD / 4], [MAGIC, 1, 256, GFX10_1, 0, 64, 8, 8, 2, 106, 7, 0, 0xC0, 0, 0, 0]);
        assert_eq!(m[16..23], [8, 4, 1, 1024, 5, 2, 0]);
        assert_eq!(m[HEAD..], [0xBFA0_0003, END]);
        // The second version: the same, longer by the name and four words of nothing.
        let n = compute_module(&of(rsrc2), 2).unwrap();
        assert_eq!(n[1..3], [2, 288]);
        assert_eq!((n[0], &n[3..HEAD]), (m[0], &m[3..HEAD]));
        assert_eq!(n[HEAD..HEAD_2], [0x0123_4567, 0x89ab_cdef, 0x0011_2233, 0x4455_6677, 0, 0, 0, 0]);
        assert_eq!(n[HEAD_2..], m[HEAD..]);
        assert!(compute_module(&of(rsrc2 | 1), 2).is_err());
    }

    #[test]
    fn a_pixel_module_numbers_its_exports_without_gaps() {
        // Two targets, 0 and 2, of a pipeline that writes 2 alone. (exp mrt<k> v0, v0, v0, v0; nops for no export.)
        let export = |k: u32| vec![0xF800_000F | k << 4, 0];
        let nops = vec![0xBF80_0000; 2];
        let forms = |k| (0..10).map(|f| if f == 0 { nops.clone() } else { export(k) }).collect::<Vec<_>>();
        let (a, b) = (forms(0), forms(1));
        let title = code(&[export(0), export(1), vec![END]].concat());
        let inputs = [Input { location: Some(3), default: 0, flat: false, half: true, second_half: true }, Input { location: None, default: 1, flat: true, half: false, second_half: false }];
        let exports = [(0, 0, &a[..]), (2, 2, &b[..])];
        let p = Pixel {
            name: 7, wave64: false, vgprs: 4, float_mode: 0xC0, code: &title, user: 2, first_word: 32, input_addr: 2, inputs: &inputs, exports: &exports, targets: 4, low: None,
            db_shader_control: 0x10 | 0x40, per_sample: true,
        };
        let m = pixel_module(&p, 0x404, 1).unwrap();
        assert_eq!((m[4], m[10], m[11], m[13]), (1, 2, 32, 2));
        assert_eq!(m[16..21], [2, 2, 0x40, 0x400, 2]);
        assert_eq!(m[32..35], [3 | 3 << 17, 0xFF | 1 << 8 | 1 << 16, 0]);
        // Nothing for target 0; that for target 2 is the first export.
        assert_eq!(m[HEAD + 1..], [nops, export(0), vec![END]].concat());
        assert_eq!(pixel_module(&p, 0x404, 2).unwrap()[HEAD..HEAD_2], [0, 0, 0, 7, 0, 0, 0, 0]);
        assert!(pixel_module(&Pixel { exports: &exports[..1], ..p }, 0x404, 1).is_err());
    }
}
