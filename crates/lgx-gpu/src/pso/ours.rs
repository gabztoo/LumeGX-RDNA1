//! Programs of our own in place of the title's, for a Radeon RX 5000 card (`LGX_OURS`, off by default).
//!
//! Each does what the title's program of that name does, with the title's own tables, user words and group counts, in a
//! form that costs this card less. The sources are GLSL in `ours/`, with what they share in `ours/title.glsl`; the
//! modules beside them are compiled from those (`ours/build.py`) and listed in `ours/list.rs`. A compute program also has
//! its code for this card, finished ahead of time (`.aco`) by a compiler that makes shorter programs than the driver's: that is
//! what runs, and the driver compiles the module only where the finished one is not taken.
//!
//! `LGX_OURS=1`: all of them. First digits of names with commas: those alone; one with `-` before it is left out.
//! With `LGX_NATIVE=<dir>` a compute program of ours is made beside the console's, and the word `ours` in `on.txt` there
//! (or `ours` with first digits) puts it in that one's place.

use std::sync::OnceLock;

use ash::vk;
use lgx_vk::card::Generation;
use lgx_vk::pipeline::Pipeline;
use lgx_vk::spirv::Module;

use crate::host::Host;

pub const OURS: &str = "LGX_OURS";

/// A program of ours: the shader index's name of the title's, whether its waves have 64 lanes, and the module.
pub struct Program {
    pub name: u128,
    pub when: When,
    pub wave64: bool,
    pub code: &'static [u8],
    /// The finished code, or nothing.
    pub made: &'static [u8],
    /// Samplers the program has of its own (the console's words). In the module sampler k is the constant [`SAMPLER`] + k
    /// until its slot is known.
    pub samplers: &'static [[u32; 4]],
}

/// The settings of the title's light a program of ours is written for. With others the title's own runs, changed as they say.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum When {
    /// The settings do not touch the title's program.
    Any,
    /// The final gather for every pixel, or for every second one (`LGX_GATHER_HALF`).
    GatherHalf(bool),
    /// The fog's least step in thousandths of the distance (`LGX_FOG_STEPS`; 0: the title's own).
    FogSteps(u32),
    /// The simple light is drawn ([`super::simple`]): instead of any other for this name, whatever `LGX_OURS` says.
    Flat(bool),
}

impl When {
    fn holds(self, light: larp_shader::emit::Cheaper) -> bool {
        match self {
            When::Any => true,
            When::GatherHalf(half) => half == light.gather_half,
            When::FogSteps(steps) => steps == light.fog_steps,
            When::Flat(_) => false,
        }
    }
}

const SAMPLER: u32 = 0x5EED_0000;

include!("ours/list.rs");

fn listed(words: &str, name: u128) -> bool {
    let name = format!("{name:032x}");
    let is = |w: &str| w.len() >= 4 && name.starts_with(w);
    let words = || words.split(',').map(str::trim);
    words().any(|w| w == "1" || is(w)) && !words().filter_map(|w| w.strip_prefix('-')).any(is)
}

fn asked() -> &'static str {
    static WORDS: OnceLock<String> = OnceLock::new();
    WORDS.get_or_init(|| std::env::var(OURS).unwrap_or_default().to_ascii_lowercase())
}

/// The program that stands for the title's `name`, if this card is to run it.
pub fn of(host: &Host, name: u128) -> Option<&'static Program> {
    if host.dev.buffer_route.is_none() || host.dev.caps.card.generation != Some(Generation::Gfx10_1) {
        return None;
    }
    if let Some(flat) = PROGRAMS.iter().find(|p| p.name == name && p.when == When::Flat(true)).filter(|_| super::simple::on()) {
        return Some(flat);
    }
    if matches!(asked(), "" | "0") {
        return None;
    }
    PROGRAMS.iter().find(|p| p.name == name && p.when.holds(super::spirv::cheaper())).filter(|_| listed(asked(), name))
}

/// The words of `p`'s module, with the slots of its own samplers in it.
pub fn words(host: &Host, p: &Program) -> Result<Vec<u32>, String> {
    let slots: Option<Vec<u32>> = p.samplers.iter().map(|&s| super::spirv::literal(host, s)).collect();
    Ok(placed(p.code, &slots.ok_or("no slot for a sampler")?))
}

fn placed(code: &[u8], slots: &[u32]) -> Vec<u32> {
    const CONSTANT: u32 = 4 << 16 | 43;
    let mut words: Vec<u32> = code.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    let mut at = 5;
    while at < words.len() {
        if words[at] == CONSTANT && let Some(slot) = words[at + 3].checked_sub(SAMPLER).and_then(|k| slots.get(k as usize)) {
            words[at + 3] = *slot;
        }
        at += (words[at] >> 16).max(1) as usize;
    }
    words
}

/// The group's size in a module.
fn threads(words: &[u32]) -> Option<[u32; 3]> {
    const EXECUTION_MODE: u32 = 6 << 16 | 16;
    const LOCAL_SIZE: u32 = 17;
    let mut at = 5;
    while at + 5 < words.len() {
        if words[at] == EXECUTION_MODE && words[at + 2] == LOCAL_SIZE {
            return Some([words[at + 3], words[at + 4], words[at + 5]]);
        }
        at += (words[at] >> 16).max(1) as usize;
    }
    None
}

/// A sampler's slot in finished code: its byte offset among the samplers.
fn sampler_offset(slot: u32) -> u32 {
    slot.wrapping_mul(16)
}

/// The pipeline of `p`'s finished code; `None` where there is none or this driver is not known to take it.
fn finished(host: &Host, p: &Program, words: &[u32]) -> Option<Result<vk::Pipeline, String>> {
    // (Our own driver's compiler is the one that finished them: it gets the module.)
    if p.made.is_empty() || host.dev.direct.is_some() || !super::native::fits(host) {
        return None;
    }
    let high = (host.memory.heap()?.address >> 32) as u32;
    let slots: Vec<(u32, u32)> = p.samplers.iter().enumerate().map(|(k, &s)| Some((sampler_offset(SAMPLER + k as u32), sampler_offset(super::spirv::literal(host, s)?)))).collect::<Option<_>>()?;
    let f = lgx_vk::native::Finished { made: p.made, wave64: p.wave64, threads: threads(words)? };
    Some(lgx_vk::native::finished(&host.dev, &f, high, &slots).map_err(|e| e.to_string()))
}

/// The pipeline of ours for the title's compute program `name`.
pub fn compute(host: &Host, name: u128) -> Option<Result<Pipeline, String>> {
    let p = of(host, name)?;
    let made = words(host, p).and_then(|words| {
        match finished(host, p, &words) {
            Some(Ok(raw)) => return Ok(lgx_vk::spirv::of_raw(raw, true)),
            Some(Err(e)) => tracing::warn!("lgx ours: {name:032x} goes through the driver's compiler: {e}"),
            None => {}
        }
        let module = Module { stage: vk::ShaderStageFlags::COMPUTE, words: &words, wave64: p.wave64 };
        lgx_vk::spirv::pipeline(&host.dev, &[module], None).map_err(|e| e.to_string())
    });
    Some(made.map_err(|e| format!("our {name:032x}: {e}")))
}

/// What a kept pipeline's key has to tell of them: nothing while they are off.
pub fn key() -> Option<String> {
    (!matches!(asked(), "" | "0")).then(|| {
        let mut all = blake3::Hasher::new();
        // (Those of the simple light are never kept.)
        for p in PROGRAMS.iter().filter(|p| p.when != When::Flat(true)) {
            all.update(&p.name.to_le_bytes()).update(format!("{:?}", p.when).as_bytes()).update(&[u8::from(p.wave64)]).update(p.code).update(p.made).update(format!("{:?}", p.samplers).as_bytes());
        }
        format!("{} {}", asked(), all.finalize().to_hex())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_choose_programs() {
        let name = 0xb193_37f7 << 96;
        assert!(listed("1", name) && listed("b193", name) && listed("1234, b19337", name));
        assert!(!listed("1,-b19337f7", name) && !listed("", name) && !listed("b2", name) && !listed("b1", name));
    }

    #[test]
    fn a_program_runs_only_with_the_settings_it_is_written_for() {
        let light = |gather_half, fog_steps| larp_shader::emit::Cheaper { gather_half, fog_steps, near_rays: false };
        let chosen = |of: fn(When) -> bool, light| {
            let mut names: Vec<u128> = PROGRAMS.iter().filter(|p| of(p.when)).map(|p| p.name).collect();
            names.dedup();
            names.iter().map(|n| PROGRAMS.iter().filter(|p| p.name == *n && p.when.holds(light)).count()).collect::<Vec<_>>()
        };
        let (gather, fog): (fn(When) -> bool, fn(When) -> bool) = (|w| matches!(w, When::GatherHalf(_)), |w| matches!(w, When::FogSteps(_)));
        for half in [false, true] {
            assert!(chosen(gather, light(half, 7)).iter().all(|&n| n == 1), "each form of the gather stands for one setting");
        }
        assert!([0, 20].iter().all(|&steps| chosen(fog, light(false, steps)).iter().all(|&n| n == 1)));
        assert!(chosen(fog, light(false, 35)).iter().all(|&n| n == 0), "steps nobody wrote: the title's own");
    }

    #[test]
    fn the_simple_light_has_its_five_programs() {
        let flat: Vec<_> = PROGRAMS.iter().filter(|p| matches!(p.when, When::Flat(_))).collect();
        assert!(flat.len() == 5 && flat.iter().all(|p| p.when == When::Flat(true) && !p.made.is_empty()));
        assert!(flat.iter().all(|p| !p.when.holds(Default::default())), "never by the settings alone");
    }

    #[test]
    fn samplers_get_their_slots() {
        let head = [0x0723_0203u32, 0, 0, 9, 0];
        let code = [&head[..], &[4 << 16 | 43, 1, 2, SAMPLER + 1, 4 << 16 | 43, 1, 3, 7, 3 << 16 | 62, 1, SAMPLER]].concat();
        let bytes: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
        let out = placed(&bytes, &[40, 41]);
        assert_eq!((out[8], out[12], out[15]), (41, 7, SAMPLER));
    }

    #[test]
    fn no_array_is_as_long_as_a_samplers_stand_in() {
        const ARRAY: u32 = 4 << 16 | 28;
        for p in PROGRAMS {
            let words = placed(p.code, &[]);
            let (mut constants, mut at) = (std::collections::HashMap::new(), 5);
            while at < words.len() {
                match words[at] {
                    w if w == 4 << 16 | 43 => _ = constants.insert(words[at + 2], words[at + 3]),
                    ARRAY => assert!(constants.get(&words[at + 3]).is_some_and(|&n| n <= 1 << 16), "{:032x}: an array's length", p.name),
                    _ => {}
                }
                at += (words[at] >> 16).max(1) as usize;
            }
        }
    }

    #[test]
    fn programs_are_modules_named_once() {
        for (k, p) in PROGRAMS.iter().enumerate() {
            assert!(PROGRAMS[..k].iter().all(|q| q.name != p.name || q.when != p.when && (![p.when, q.when].contains(&When::Any) || [p.when, q.when].contains(&When::Flat(true)))), "{:032x} is listed twice", p.name);
            assert!(p.code.len() % 4 == 0 && p.code[..4] == [3, 2, 0x23, 7], "{:032x} is no module", p.name);
            assert!(p.made.is_empty() || threads(&placed(p.code, &[])).is_some(), "{:032x} has no group", p.name);
            // (Each sampler of its own is found in the finished code, or it would keep a slot that is none.)
            let held = |w: u32| p.made.windows(4).any(|b| b == w.to_le_bytes());
            assert!(p.made.is_empty() || (0..p.samplers.len() as u32).all(|k| held(sampler_offset(SAMPLER + k))), "{:032x}: a sampler", p.name);
        }
    }
}
