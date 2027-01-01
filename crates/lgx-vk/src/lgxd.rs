//! What our own Vulkan driver for the RX 5000 cards says it has beside Vulkan (its `lgxd.h`). Every other driver has none
//! of these functions. Its finished machine code is asked for in [`crate::direct`], its zeros in [`crate::mem`].

use std::ffi::{CStr, c_char};

use ash::vk;

/// `LGXD_FEATURE_ALU`, `LGXD_FEATURE_PROGRAM_MARKERS`.
const ALU: u64 = 1 << 1;
const MARKERS: u64 = 1 << 49;

type InfoFn = unsafe extern "system" fn(vk::Device, *mut Info) -> vk::Result;
type ProgramsFn = unsafe extern "system" fn(vk::Device, *mut [Queue; 2]) -> vk::Result;

/// `LgxdDriverInfo`.
#[repr(C)]
struct Info {
    bytes: u32,
    version: u32,
    features: u64,
    build: [c_char; 48],
}

/// `LgxdProgram`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Program {
    address: u64,
    /// As [`name_words`] has it; 0 for programs the driver compiled.
    title: [u32; 4],
    driver: [u32; 2],
    stage: u32,
    native: u32,
}

/// `LgxdQueuePrograms`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Queue {
    oldest: Program,
    newest: Program,
}

/// The name of a title program as the driver keeps it, and gives it back after a loss.
pub(crate) fn name_words(name: u128) -> [u32; 4] {
    [name >> 96, name >> 64, name >> 32, name].map(|w| w as u32)
}

/// What our driver has. None with any other.
#[derive(Clone)]
pub struct Lgxd {
    pub build: String,
    /// The instruction set `RADV.alu`, operations 1 to 10.
    pub alu: bool,
    /// The driver notes which programs run (`LGXD_PROGRAM_MARKERS=1`).
    markers: bool,
    programs: Option<ProgramsFn>,
}

impl Lgxd {
    /// # Safety
    /// `device` is a live device of `instance`.
    pub unsafe fn of(instance: &ash::Instance, device: vk::Device) -> Option<Lgxd> {
        // SAFETY: per the caller; the types are those of the driver's headers, and the struct says its size.
        unsafe {
            let load = |n: &CStr| instance.get_device_proc_addr(device, n.as_ptr());
            let info = std::mem::transmute::<unsafe extern "system" fn(), InfoFn>(load(c"vkGetDriverInfoLGXD")?);
            let mut i = Info { bytes: size_of::<Info>() as u32, version: 0, features: 0, build: [0; 48] };
            if info(device, &mut i) != vk::Result::SUCCESS {
                return None;
            }
            let build = CStr::from_bytes_until_nul(&i.build.map(|c| c as u8)).map(|c| c.to_string_lossy().into_owned()).unwrap_or_default();
            let programs = load(c"vkGetLastProgramsLGXD").map(|f| std::mem::transmute::<unsafe extern "system" fn(), ProgramsFn>(f));
            let found = Lgxd { build, alu: i.features & ALU != 0, markers: i.features & MARKERS != 0, programs };
            tracing::info!(build = found.build, version = i.version, features = format!("{:#x}", i.features), alu = found.alu, markers = found.markers, "lgx vk: our own driver");
            Some(found)
        }
    }

    /// After a loss: between which programs each queue was. None where the driver took no notes.
    pub(crate) fn last_programs(&self, device: vk::Device) -> Option<Vec<String>> {
        let ask = self.programs.filter(|_| self.markers)?;
        let mut queues = [Queue::default(); 2];
        // SAFETY: a device of this driver, lost or not; the function writes two of these.
        let r = unsafe { ask(device, &mut queues) };
        (r == vk::Result::SUCCESS).then(|| ["graphics", "compute"].into_iter().zip(&queues).map(|(n, q)| told(n, q)).collect())
    }
}

fn told(queue: &str, q: &Queue) -> String {
    let one = |p: &Program| {
        if p.address == 0 {
            return "none".to_owned();
        }
        let [a, b, c, d] = p.title;
        let title = if p.title == [0; 4] { "compiled by the driver".to_owned() } else { format!("the title's {a:08x}{b:08x}{c:08x}{d:08x}") };
        let how = if p.native != 0 { ", finished code" } else { "" };
        format!("{title}{how} (stage {:#x}, the driver's {:08x}{:08x}, at {:#x})", p.stage, p.driver[0], p.driver[1], p.address)
    };
    format!("the {queue} queue's programs, from the oldest that may have been running: {}; to the newest: {}", one(&q.oldest), one(&q.newest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_structures_are_the_drivers() {
        assert_eq!((size_of::<Info>(), size_of::<Program>(), size_of::<[Queue; 2]>()), (64, 40, 160));
        assert_eq!((std::mem::offset_of!(Program, title), std::mem::offset_of!(Program, stage)), (8, 32));
    }

    #[test]
    fn a_name_comes_back_as_it_was_given() {
        let name = 0x0123_4567_89ab_cdef_0011_2233_4455_6677_u128;
        let p = Program { address: 0x1000, title: name_words(name), stage: 0x20, native: 1, ..Program::default() };
        let said = told("compute", &Queue { oldest: Program::default(), newest: p });
        assert!(said.contains("running: none;") && said.contains(&format!("the title's {name:032x}, finished code")), "{said}");
    }
}
