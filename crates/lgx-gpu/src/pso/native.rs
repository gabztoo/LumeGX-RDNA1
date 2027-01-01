//! The console's own code run by an RX 5700 XT in place of a translation (`lgx_isa::navi10`, `lgx_vk::native`), for the
//! compute programs that convert; ray programs get a node test of our own.
//!
//! `LGX_NATIVE=1`: such a program is not translated at all. `LGX_NATIVE=<dir>`: both are made, and `on.txt` there says
//! which run from the next list recorded on: `compute`, `rays`, `pixels` (or one of these with first digits behind it), or first digits of the shader index's names; `-` before
//! one leaves it out. `state.txt` says how many do, `made.txt` lists what was made or why not. Unset or `0`: off.
//! The driver does not look at the code: a fault in it loses the card.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};

use ash::vk;
use larp_shader::native::console::{self, Console};
use larp_shader::native::{HwStage, StageIo};
use lgx_vk::card::Generation;
use lgx_vk::native::Compute;

use crate::host::Host;

const NATIVE: &str = "LGX_NATIVE";
/// `1`: the card's front end puts the user data into registers; else the program's first instructions load it.
const REGISTERS: &str = "LGX_NATIVE_REGISTERS";

enum Mode {
    Off,
    InPlace,
    Trial(PathBuf),
}

fn mode() -> &'static Mode {
    static M: OnceLock<Mode> = OnceLock::new();
    M.get_or_init(|| match std::env::var_os(NATIVE) {
        None => Mode::Off,
        Some(v) if v.is_empty() || v == "0" => Mode::Off,
        Some(v) if v == "1" => Mode::InPlace,
        Some(v) => Mode::Trial(v.into()),
    })
}

/// Whether the console's code is asked for at all.
pub fn asked() -> bool {
    !matches!(mode(), Mode::Off)
}

/// Whether structured and constant views count elements, as the console's own do. Its code reads them by index, and some of
/// it reads the count; with a constant view without a stride every index is element 0. The programs our translator makes
/// read the second half of a slot, which counts bytes.
pub fn console_views() -> bool {
    asked()
}

/// Whether programs are made more than once, to change between them while the title runs.
pub fn trial() -> bool {
    matches!(mode(), Mode::Trial(_))
}

struct One {
    ours: Result<vk::Pipeline, String>,
    /// One we wrote ([`super::ours`]).
    written: Option<vk::Pipeline>,
    rays: bool,
    /// The driver's pipelines of the program: the title may make one more than once.
    theirs: Vec<vk::Pipeline>,
}

impl One {
    fn kind(&self) -> &'static str {
        if self.rays { "rays" } else { "compute" }
    }
}

static ALL: Mutex<Option<HashMap<u128, One>>> = Mutex::new(None);
/// The driver's pipelines that ours stand for now.
static ON: RwLock<Option<HashMap<vk::Pipeline, vk::Pipeline>>> = RwLock::new(None);
static ANY: AtomicBool = AtomicBool::new(false);

/// The pipeline to bind for `raw`.
pub fn bound(raw: vk::Pipeline) -> vk::Pipeline {
    if !ANY.load(Ordering::Acquire) {
        return raw;
    }
    ON.read().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&raw).copied()).unwrap_or(raw)
}

/// The compute program `cs` as the console has it, with the changes to its work that a translation gets too.
fn console_compute(cs: &[u8]) -> Result<(Console, Vec<u8>), String> {
    let p = console::of(cs, HwStage::Cs).map_err(|e| e.to_string())?;
    let mut code = p.code();
    larp_shader::emit::read_room_cells_together(&mut code);
    larp_shader::emit::cheaper_light(&mut code, super::spirv::cheaper());
    Ok((p, code))
}

/// The pipeline of the console's code of `cs`, and whether it casts rays.
fn make(host: &Host, name: u128, cs: &[u8]) -> Result<(vk::Pipeline, bool), String> {
    // (These count on what the translation adds: memory in order, lanes past the end of a dispatch off.)
    if super::builder::is_one(name) || super::builder::by_threads(name) {
        return Err("a builder of trees".into());
    }
    if super::spirv::is_shadow(name) || super::spirv::by_vector(cs) {
        return Err("a shadow program: scalar loads lost the card".into());
    }
    let (p, code) = console_compute(cs)?;
    let (float_mode, p) = (p.float_mode, &p.program);
    let StageIo::Cs(io) = &p.io else { return Err("no compute program".into()) };
    let code = lgx_isa::navi10::translate(&code, p.wave64, p.vgprs, host.low).map_err(|e| e.to_string())?;
    let registers = std::env::var(REGISTERS).is_ok_and(|v| v == "1");
    let c = Compute { name, code: &code, wave64: p.wave64, rsrc2: io.rsrc2, threads: io.threads, float_mode, registers };
    let raw = lgx_vk::native::compute(&host.dev, &c).map_err(|e| e.to_string())?;
    Ok((raw, code.nodes != 0))
}

/// The pixel programs' names or their first digits that are made too, with commas; `1`: all.
const PIXELS: &str = "LGX_NATIVE_PIXELS";

/// Whether the pixel program `ps` is to have a pipeline of the console's code.
pub(super) fn wanted(host: &Host, ps: &[u8]) -> bool {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    let names = NAMES.get_or_init(|| std::env::var(PIXELS).unwrap_or_default().split(',').map(|n| n.trim().to_ascii_lowercase()).filter(|n| !n.is_empty() && n != "0").collect());
    !names.is_empty() && !matches!(mode(), Mode::Off) && fits(host) && {
        let name = format!("{:032x}", super::admit::index_name(ps));
        names.iter().any(|n| n == "1" || name.starts_with(n.as_str()))
    }
}

/// Pipelines with a pixel program in the console's code: the program's name, the driver's pipeline, ours.
type Drawn = (u128, vk::Pipeline, Result<vk::Pipeline, String>);
static PIXEL: Mutex<Vec<Drawn>> = Mutex::new(Vec::new());

/// `ours` is the pipeline `theirs` with the pixel program `ps` in the console's code.
pub(super) fn beside_pixel(ps: &[u8], theirs: vk::Pipeline, ours: Result<vk::Pipeline, String>) {
    let name = super::admit::index_name(ps);
    if let Err(e) = &ours {
        tracing::info!("lgx native: a pipeline of the pixel program {name:032x} is translated: {e}");
    }
    match (mode(), &ours) {
        (Mode::InPlace, Ok(ours)) => {
            ON.write().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(theirs, *ours);
            ANY.store(true, Ordering::Release);
        }
        (Mode::Trial(dir), _) => start_watch(dir),
        _ => {}
    }
    PIXEL.lock().unwrap_or_else(|e| e.into_inner()).push((name, theirs, ours));
}

fn start_watch(dir: &'static std::path::Path) {
    static WATCH: std::sync::Once = std::sync::Once::new();
    WATCH.call_once(|| {
        let _ = std::fs::create_dir_all(dir);
        let _ = std::thread::Builder::new().name("lgx native".into()).spawn(move || watch(dir));
    });
}

pub(super) fn fits(host: &Host) -> bool {
    (host.dev.caps.amd_driver || host.dev.direct.is_some()) && host.dev.buffer_route.is_some() && host.dev.caps.card.generation == Some(Generation::Gfx10_1) && console_views() && {
        // (Its scalar loads of an address with nothing behind it can lose the card, and it checks none.)
        if let Some(why) = &host.unsafe_reads {
            crate::obj::once!(error, "lgx native: the console's code is not used, all programs are translated (slower): {why}");
        }
        if host.low.is_none() {
            crate::obj::once!(warn, "lgx native: the console's code reads from null pointers unchecked; if one is read, the card can be lost ({}=1)", crate::host::LOW_READS);
        }
        host.unsafe_reads.is_none()
    }
}

/// The pipeline of `cs` from the console's code, if that is what is to run.
pub fn in_place(host: &Host, name: u128, cs: &[u8]) -> Option<vk::Pipeline> {
    if !matches!(mode(), Mode::InPlace) || !fits(host) {
        return None;
    }
    one(host, name, cs, None)
}

/// `raw` is the driver's pipeline of `cs`; the console's code is made ready beside it.
pub fn beside(host: &Host, name: u128, cs: &[u8], raw: vk::Pipeline) {
    let Mode::Trial(dir) = mode() else { return };
    if !fits(host) {
        return;
    }
    one(host, name, cs, Some(raw));
    start_watch(dir);
}

fn one(host: &Host, name: u128, cs: &[u8], raw: Option<vk::Pipeline>) -> Option<vk::Pipeline> {
    let known = |all: &mut HashMap<u128, One>| {
        all.get_mut(&name).map(|o| {
            o.theirs.extend(raw.filter(|r| !o.theirs.contains(r)));
            o.ours.as_ref().ok().copied()
        })
    };
    if let Some(have) = known(ALL.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default()) {
        return have;
    }
    // (Not under the lock: two threads may make one twice, and the first to come stays.)
    let made = make(host, name, cs);
    let written = if trial() { super::ours::compute(host, name) } else { None };
    let written = written.and_then(|p| p.inspect_err(|e| tracing::warn!("lgx ours: {e}")).ok()).map(|p| p.raw);
    if let Err(e) = &made {
        tracing::debug!("lgx native: {name:032x} is translated: {e}");
    }
    let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    let all = all.get_or_insert_default();
    if let Some(have) = known(all) {
        if let Ok((extra, _)) = made {
            // SAFETY: made above and used by nobody.
            unsafe { host.dev.raw.destroy_pipeline(extra, None) };
        }
        return have;
    }
    let rays = made.as_ref().is_ok_and(|m| m.1);
    let ours = made.map(|m| m.0);
    let have = ours.as_ref().ok().copied();
    all.insert(name, One { ours, written, rays, theirs: raw.into_iter().collect() });
    if all.len().is_power_of_two() || all.len().is_multiple_of(256) {
        tracing::info!(programs = all.len(), native = all.values().filter(|o| o.ours.is_ok()).count(), "lgx native: compute programs in the console's code ({NATIVE})");
    }
    have
}

/// Whether the words of `on.txt` take in a program.
fn chosen(words: &[String], name: u128, kind: &str) -> bool {
    let name = format!("{name:032x}");
    let is = |w: &str| w.strip_prefix(kind).is_some_and(|first| name.starts_with(first)) || w.len() >= 4 && name.starts_with(w);
    words.iter().any(|w| is(w)) && !words.iter().filter_map(|w| w.strip_prefix('-')).any(is)
}

fn watch(dir: &std::path::Path) {
    let (mut last, mut listed) = ((Vec::new(), 0), 0);
    loop {
        std::thread::sleep(std::time::Duration::from_millis(250));
        let words: Vec<String> = std::fs::read_to_string(dir.join("on.txt")).unwrap_or_default().split_whitespace().map(str::to_ascii_lowercase).collect();
        let all = ALL.lock().unwrap_or_else(|e| e.into_inner());
        let none = HashMap::new();
        let all = all.as_ref().unwrap_or(&none);
        let pixel = PIXEL.lock().unwrap_or_else(|e| e.into_inner());
        // (Programs and pipelines come later too.)
        let now = (words, all.values().map(|o| o.theirs.len()).sum::<usize>() + pixel.len());
        if all.len() + pixel.len() != listed {
            listed = all.len() + pixel.len();
            let mut s = String::new();
            for (n, o) in all {
                let _ = writeln!(s, "{n:032x} {} {}", o.kind(), o.ours.as_ref().map_or_else(String::as_str, |_| "made"));
                if o.written.is_some() {
                    let _ = writeln!(s, "{n:032x} ours made");
                }
            }
            for (n, _, o) in pixel.iter() {
                let _ = writeln!(s, "{n:032x} pixels {}", o.as_ref().map_or_else(String::as_str, |_| "made"));
            }
            let _ = std::fs::write(dir.join("made.txt"), s);
        }
        if now == last {
            continue;
        }
        let on: Vec<&One> = all.iter().filter(|(n, o)| o.ours.is_ok() && chosen(&now.0, **n, o.kind())).map(|(_, o)| o).collect();
        let mut map: HashMap<_, _> = on.iter().flat_map(|o| o.theirs.iter().filter_map(|t| Some((*t, *o.ours.as_ref().ok()?)))).collect();
        map.extend(all.iter().filter(|(n, _)| chosen(&now.0, **n, "ours")).flat_map(|(_, o)| o.theirs.iter().filter_map(|t| Some((*t, o.written?)))));
        let before = map.len();
        map.extend(pixel.iter().filter(|(n, ..)| chosen(&now.0, *n, "pixels")).filter_map(|(_, t, o)| Some((*t, *o.as_ref().ok()?))));
        let drawn = map.len() - before;
        ANY.store(!map.is_empty(), Ordering::Release);
        *ON.write().unwrap_or_else(|e| e.into_inner()) = Some(map);
        if now.0 != last.0 {
            tracing::warn!("lgx native: {} compute programs and {drawn} pipelines with pixel programs run in the console's code now ({})", on.len(), now.0.join(" "));
        }
        let _ = std::fs::write(dir.join("state.txt"), format!("{} {drawn} {}\n", on.len(), now.0.join(" ")));
        last = now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_choose_programs() {
        let on = |w: &str, kind| chosen(&w.split(' ').map(String::from).collect::<Vec<_>>(), 0xb193_37f7 << 96, kind);
        assert!(on("rays", "rays") && !on("rays", "compute") && on("compute", "compute") && !on("compute pixels", "rays"));
        assert!(on("raysb1", "rays") && !on("raysb2", "rays") && !on("raysb1", "pixels"));
        assert!(on("b19337f7", "pixels") && !on("rays -b19337f7", "rays") && !on("", "rays") && !on("-rays", "rays"));
    }

    /// `LGX_DIRECT_OUT=<file>`: the title's compute and pixel programs as our driver takes them ([`lgx_vk::direct`]), the length
    /// in bytes in front of each, for the driver's own test on no card. (Attribute k at location k, all targets FP16.)
    #[test]
    fn modules_for_our_driver() {
        use lgx_vk::native::{Input, Pixel};
        let Ok(out) = std::env::var("LGX_DIRECT_OUT") else { return };
        let cache = std::fs::read(std::path::Path::new(&std::env::var("LOCALAPPDATA").unwrap()).join(r"larp\cache\pipelines\created-shaders.bin")).unwrap();
        let (mut rest, mut seen, mut all, mut made, mut left) = (cache.strip_prefix(b"VICPSHD1").unwrap(), std::collections::HashSet::new(), Vec::new(), [0; 2], HashMap::new());
        while let Some((n, tail)) = rest.split_first_chunk::<4>() {
            let Some((c, next)) = tail.split_at_checked(u32::from_le_bytes(*n) as usize) else { break };
            rest = next;
            let name = crate::pso::admit::index_name(c);
            let Ok(c) = larp_shader::Container::parse(c) else { continue };
            for p in console::programs(&c).into_iter().flatten().filter(|p| matches!(p.program.stage, HwStage::Cs | HwStage::Ps)) {
                let (console, p) = (&p, &p.program);
                if !seen.insert(blake3::hash(&p.code)) {
                    continue;
                }
                let module = match &p.io {
                    StageIo::Cs(io) => lgx_isa::navi10::translate(&p.code, p.wave64, p.vgprs, None).map_err(|e| e.to_string()).and_then(|code| {
                        let c = Compute { name, code: &code, wave64: p.wave64, rsrc2: io.rsrc2, threads: io.threads, float_mode: console.float_mode, registers: false };
                        lgx_vk::direct::compute_module(&c, lgx_vk::direct::VERSION).map_err(|e| e.to_string())
                    }),
                    StageIo::Ps { inputs, input_addr, db_shader_control, .. } => {
                        let Some(pixel) = &console.pixel else { continue };
                        let count = inputs.iter().map(|i| i.attr + 1).max().unwrap_or(0);
                        let of = |k| inputs.iter().find(|i| i.attr == k);
                        let inputs: Vec<Input> = (0..count).map(|k| Input { location: Some(k.into()), default: 0, flat: of(k).is_some_and(|i| i.flat), half: of(k).is_some_and(|i| i.fp16), second_half: of(k).is_some_and(|i| i.pack2) }).collect();
                        let exports: Vec<_> = pixel.exports.iter().map(|e| (e.mrt, e.offset, &e.forms[..])).collect();
                        let targets = pixel.exports.iter().fold(0, |m, e| m | 1 << e.mrt);
                        let p = Pixel {
                            name, wave64: p.wave64, vgprs: p.vgprs, float_mode: console.float_mode, code: &console.code(), user: console.user_words(), first_word: 32, input_addr: *input_addr, inputs: &inputs, exports: &exports, targets, low: None,
                            db_shader_control: *db_shader_control, per_sample: pixel.per_sample,
                        };
                        lgx_vk::direct::pixel_module(&p, 0x4444_4444, lgx_vk::direct::VERSION).map_err(|e| e.to_string())
                    }
                    _ => continue,
                };
                match module {
                    Ok(w) => {
                        made[usize::from(p.stage == HwStage::Ps)] += 1;
                        all.extend((4 * w.len() as u32).to_le_bytes());
                        all.extend(w.iter().flat_map(|w| w.to_le_bytes()));
                    }
                    Err(e) => *left.entry(format!("{:?} {}", p.stage, e.split("offset").next().unwrap_or(""))).or_insert(0) += 1,
                }
            }
        }
        std::fs::write(out, all).unwrap();
        println!("{} compute and {} pixel programs; left: {left:#?}", made[0], made[1]);
    }

    /// `LGX_PIXELS=<dir>`: `carrier.elf` and `translated.elf` there, the driver's, with each of the title's pixel programs
    /// whose name is in `list.txt` in place of theirs (attribute k at location k), to `<hash>.elf`.
    #[test]
    fn pixel_programs_go_into_the_drivers_binary() {
        use lgx_vk::native::{Input, Pixel, pixel_binary};
        let Ok(dir) = std::env::var("LGX_PIXELS").map(std::path::PathBuf::from) else { return };
        let [carrier, translated] = ["carrier.elf", "translated.elf"].map(|f| std::fs::read(dir.join(f)).unwrap());
        let list = std::fs::read_to_string(dir.join("list.txt")).unwrap();
        let cache = std::fs::read(std::path::Path::new(&std::env::var("LOCALAPPDATA").unwrap()).join(r"larp\cache\pipelines\created-shaders.bin")).unwrap();
        let mut rest = cache.strip_prefix(b"VICPSHD1").unwrap();
        while let Some((n, tail)) = rest.split_first_chunk::<4>() {
            let Some((c, next)) = tail.split_at_checked(u32::from_le_bytes(*n) as usize) else { break };
            rest = next;
            let name = format!("{:032x}", crate::pso::admit::index_name(c));
            if !list.contains(&name) {
                continue;
            }
            let c = larp_shader::Container::parse(c).unwrap();
            for p in console::programs(&c).into_iter().flatten().filter(|p| p.program.stage == HwStage::Ps) {
                let (console, p) = (&p, &p.program);
                let (StageIo::Ps { inputs, input_addr, .. }, Some(pixel)) = (&p.io, &console.pixel) else { continue };
                let count = inputs.iter().map(|i| i.attr + 1).max().unwrap_or(0);
                let inputs: Vec<Input> = (0..count)
                    .map(|k| {
                        let i = inputs.iter().find(|i| i.attr == k);
                        Input { location: Some(k.into()), default: 0, flat: i.is_some_and(|i| i.flat), half: i.is_some_and(|i| i.fp16), second_half: i.is_some_and(|i| i.pack2) }
                    })
                    .collect();
                let exports: Vec<_> = pixel.exports.iter().map(|e| (e.mrt, e.offset, &e.forms[..])).collect();
                let pixel = Pixel { name: 0, wave64: p.wave64, vgprs: p.vgprs, float_mode: 0xC0, code: &console.code(), user: console.user_words(), first_word: 32, input_addr: *input_addr, inputs: &inputs, exports: &exports, targets: 0xFF, low: None, db_shader_control: 0, per_sample: false };
                match pixel_binary(&carrier, &translated, &pixel) {
                    Ok(b) => std::fs::write(dir.join(format!("{name}.elf")), b).unwrap(),
                    Err(e) => println!("{name}: {e}"),
                }
            }
        }
    }
}
