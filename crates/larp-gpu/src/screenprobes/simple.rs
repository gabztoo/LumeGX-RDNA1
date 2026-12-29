//! `LARP_SCREEN_PROBES_LIGHT=simple`: in place of the trace, each probe looks round through the occupancy grid. Outside
//! by day it is lit from the title's sky cube where a way is open; in rooms and by night from the light last kept for the
//! surface a way ends on, by its place in the world, on screen or not (`screenprobes_simple.hlsl`). The lighting set is
//! off with it ([`super::light_set`]) but for the sky term ([`super::sky::sky_term`]); the placement and the kept colour
//! are the pass's own. It has its own programs, so the trace's text and pipelines are as without it (`crate::lighting`).

use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::*;

use super::{P_WORDS, Pass, histfill};
use crate::lighting::Light;

const SOURCE: &str = include_str!("../screenprobes_simple.hlsl");
const ENTRY: windows::core::PCSTR = windows::core::s!("simple_probes");

/// Whether the probes are lit this way: the light held (`crate::lighting`), and only where our pass runs in place of the
/// title's rays (no ray queries, [`super::fast`]). With ray queries the variable does nothing, so the lighting set's parts that other passes
/// read (the openings, the robustness rules, the exits) stay as without it.
pub(crate) fn on() -> bool {
    wanted(crate::lighting::now(), super::fast(), super::trace())
}

/// The simple light where `light` is chosen, with our pass on (`fast`) and tracing (`trace`).
fn wanted(light: Light, fast: bool, trace: bool) -> bool {
    light == Light::Simple && fast && trace
}

/// The mends of the simple light's text: the switch of each, its name there and whether it is on without a word;
/// `LARP_SIMPLE_MEND` (`0`, `1`) is for all that have no value of their own. A room's light is less coloured; the light of an hour skipped and, by night in a street, of a room
/// left is forgotten. (What glows is held without being asked for: [`signs`].)
const MENDS: [(&str, &str, bool); 2] = [
    ("LARP_SIMPLE_COLOUR", "SIMPLE_COLOUR", false),
    ("LARP_SIMPLE_FORGET", "SIMPLE_FORGET", true),
];
fn mends(value: impl Fn(&str) -> Option<String>) -> String {
    let on = |name: &str| value(name).and_then(|v| match v.trim() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    });
    MENDS.iter().filter(|(name, _, with)| on(name).or(on("LARP_SIMPLE_MEND")).unwrap_or(*with)).map(|(_, define, _)| format!("#define {define} 1\r\n")).collect()
}
fn mended() -> &'static str {
    static TEXT: OnceLock<String> = OnceLock::new();
    TEXT.get_or_init(|| {
        let mut mends = mends(|name| std::env::var(name).ok());
        if !mends.is_empty() {
            let key = std::env::var("LARP_SIMPLE_MEND_KEY").is_ok_and(|v| v.trim() == "1");
            tracing::info!(colour = mends.contains("COLOUR"), forget = mends.contains("FORGET"), key, "screen probes: the simple light's mends (LARP_SIMPLE_COLOUR, LARP_SIMPLE_FORGET, LARP_SIMPLE_MEND)");
            if key {
                mends.push_str("#define SIMPLE_MEND_KEY 1\r\n");
            }
        }
        let more = carried(|name| std::env::var(name).ok());
        tracing::info!(again = more.contains("AGAIN"), far = more.contains("FAR"), dusk = more.contains("DUSK"), "screen probes: the simple light looks round twice after a cut, what is far off has its own light, and a street at dusk all of its sky (LARP_SIMPLE_AGAIN, LARP_PROBE_FAR, LARP_SIMPLE_DUSK; 0 leaves one out)");
        mends + &rest(|name| std::env::var(name).ok()) + &more
    })
}

/// The simple light's picture is at rest without being asked: its light in the air stays while nothing changes, a place
/// that knows its own room does not take the light of the one in view, and a level way that soon leaves what is known of
/// the world is no open sky (the shader's `KEPT_REST`, `KEPT_OWN`, `KEPT_EDGE`). `0` for a switch leaves it out. The
/// normal light asks for the first two with `1` (`kept::trials`) and has no third.
const REST: [(&str, &str); 3] = [("LARP_KEPT_REST", "KEPT_REST"), ("LARP_KEPT_OWN", "KEPT_OWN"), ("LARP_KEPT_EDGE", "KEPT_EDGE")];
fn rest(value: impl Fn(&str) -> Option<String>) -> String {
    let on: String = REST.iter().filter(|(name, _)| value(name).is_none_or(|v| v.trim() != "0")).map(|(_, define)| format!("#define {define} 1\r\n")).collect();
    if !on.is_empty() {
        tracing::info!(rest = on.contains("KEPT_REST"), own = on.contains("KEPT_OWN"), edge = on.contains("KEPT_EDGE"), "screen probes: the simple light at rest (LARP_KEPT_REST, LARP_KEPT_OWN, LARP_KEPT_EDGE; 0 leaves one out)");
    }
    on
}

/// What the simple light has of the mends for the cut and the distance: every place of the air looks round again in the first frame with a
/// picture after a cut that was known in its own (`LARP_SIMPLE_AGAIN`), and what is far off has a light of its own (`LARP_PROBE_FAR`,
/// the normal light's switch too, `street::far_on`); and at dusk a street has all of its sky, not a window's part (`LARP_SIMPLE_DUSK`). `0`
/// leaves one out.
const CARRIED: [(&str, &str); 3] = [("LARP_SIMPLE_AGAIN", "SIMPLE_AGAIN"), ("LARP_PROBE_FAR", "SIMPLE_FAR"), ("LARP_SIMPLE_DUSK", "SIMPLE_DUSK")];
fn carried(value: impl Fn(&str) -> Option<String>) -> String {
    CARRIED.iter().filter(|(name, _)| value(name).is_none_or(|v| v.trim() != "0")).map(|(_, define)| format!("#define {define} 1\r\n")).collect()
}
/// The hygiene bit of that frame (the shader's `air_anew`).
const HY_AGAIN: u32 = 1 << 31;
/// It, in the first trace that has a `picture` of the frame before after one that had none: a cut known in its own frame, a load, the run's first.
/// (`hold`: a trace away from the main view, which looks at nothing kept.)
pub(super) fn looks_again(picture: bool, hold: bool) -> u32 {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    static BLIND: AtomicBool = AtomicBool::new(true);
    if on() && !hold && BLIND.swap(!picture, Relaxed) && picture { HY_AGAIN } else { 0 }
}

/// The hygiene bit of the mends at work (the shader's `mend_on`), read only with `LARP_SIMPLE_MEND_KEY=1`.
const HY_MEND: u32 = 1 << 29;
const KEY: i32 = 0x71; // F2

/// Whether it lights the picture and a room has a settled level of its own (`LARP_SIMPLE_ROOM`).
pub(super) fn settles_rooms() -> bool {
    on() && room::own().is_some()
}

/// For a look at both in play (`LARP_SIMPLE_MEND_KEY=1`): F2 turns the mends asked for off and on again, once a press (F5 to
/// F10 are the layer's own). Asked once a frame.
pub(super) fn mend_bit() -> u32 {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetAsyncKeyState(key: i32) -> i16;
    }
    static OFF: AtomicBool = AtomicBool::new(false);
    static DOWN: AtomicBool = AtomicBool::new(false);
    if !on() || !mended().contains("SIMPLE_MEND_KEY") {
        return 0;
    }
    // SAFETY: a plain query of a key.
    let down = unsafe { GetAsyncKeyState(KEY) } < 0;
    if down && !DOWN.swap(down, Relaxed) {
        let off = !OFF.fetch_xor(true, Relaxed);
        tracing::info!("screen probes: the simple light's mends {} (F2)", if off { "off" } else { "on" });
    }
    DOWN.store(down, Relaxed);
    if OFF.load(Relaxed) { 0 } else { HY_MEND }
}

/// Whether what glows outside (a sign, a lamp's glass) is kept as no more than a lit surface: all but `0`.
fn signs_asked(value: Option<&str>) -> bool {
    value.is_none_or(|v| v.trim() != "0")
}
fn signs() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = signs_asked(std::env::var("LARP_SIMPLE_SIGNS").ok().as_deref());
        tracing::info!(on, "screen probes: the simple light keeps what glows outside as no more than a lit surface (LARP_SIMPLE_SIGNS)");
        on
    })
}

/// Where the shader counts how often an hour was skipped and what was kept dropped (`KEPT_DROPPED`).
const DROPPED: u64 = 2048 + 120;
/// After the probes, where that is forgotten (with either light): the count copied back every second or so, and a line when it has grown, at most
/// one a minute.
pub(super) fn after(list: &crate::host::HostList, device: &ID3D12Device, pass: &Pass, list7: &ID3D12GraphicsCommandList7) {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    const EVERY: u64 = 30;
    const COPIES: u64 = 4;
    static FRAME: AtomicU64 = AtomicU64::new(0);
    static BACK: OnceLock<Option<ID3D12Resource>> = OnceLock::new();
    static SAID: std::sync::Mutex<(u32, Option<std::time::Instant>)> = std::sync::Mutex::new((0, None));
    /// Which light each of the copies is of: another may be on by the time it is read.
    static SIMPLE: AtomicU64 = AtomicU64::new(0);
    if !(if on() { mended() } else { super::kept::nights() }).contains("SIMPLE_FORGET") {
        return;
    }
    let frame = FRAME.fetch_add(1, Relaxed);
    if frame % EVERY != 0 {
        return;
    }
    let Some(back) = BACK.get_or_init(|| super::sky::readback(device, COPIES * 4).ok()).as_ref() else { return };
    let nth = frame / EVERY;
    let at = nth % COPIES * 4;
    if nth >= COPIES {
        let mut count = 0u32;
        // SAFETY: our readback buffer, this word of it copied to `EVERY * COPIES` traces ago.
        unsafe {
            let mut data = std::ptr::null_mut();
            let range = D3D12_RANGE { Begin: at as usize, End: at as usize + 4 };
            if back.Map(0, Some(&range), Some(&mut data)).is_ok() && !data.is_null() {
                count = data.cast::<u8>().add(at as usize).cast::<u32>().read_unaligned();
                back.Unmap(0, Some(&D3D12_RANGE::default()));
            }
        }
        let name = if SIMPLE.load(Relaxed) >> (nth % COPIES) & 1 != 0 { "LARP_SIMPLE_FORGET" } else { "LARP_PROBE_KEPT_NIGHT" };
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        // (The count begins anew where the light is changed.)
        said.0 = said.0.min(count);
        if to_say(count, said.0, said.1.map(|t| t.elapsed())) {
            tracing::info!(times = count, "screen probes: the hour was skipped, the light kept from before it is dropped ({name}=0 keeps it)");
            *said = (count, Some(std::time::Instant::now()));
        }
    }
    let bit = 1 << (nth % COPIES);
    if on() { SIMPLE.fetch_or(bit, Relaxed) } else { SIMPLE.fetch_and(!bit, Relaxed) };
    steady::copied_back(list, pass, list7, back, at, DROPPED, 4);
}
/// Whether a `count` is said: it has grown since the one said last, over a minute ago or never.
fn to_say(count: u32, said: u32, ago: Option<std::time::Duration>) -> bool {
    count > said && ago.is_none_or(|t| t.as_secs() >= 60)
}

/// The level of rooms, and how the street looks at the sky.
fn levels(left: bool) -> String {
    room::define(room::own(), left) + solid::text()
}
/// The simple light's text, that of the light it keeps by place among it.
pub(super) fn source() -> String {
    format!("{}{}{}{}", mended(), glare::define(glare::on()), levels(room::left()), text(signs(), steady::on(), steady::log()))
}
#[cfg(test)]
pub(super) fn steady_text() -> String {
    text(true, true, true)
}
/// The same without the mends: with [`signs`], with [`steady`]'s part, with its count of the levels.
fn text(signs: bool, on: bool, log: bool) -> String {
    let [before, between] = steady::text(on, log);
    let signs = if signs { "#define SIMPLE_SIGNS 1\r\n" } else { "" };
    format!("{signs}{before}{}{between}\r\n{SOURCE}", super::source())
}

/// The probes' programs: two make the list of the placed ones and start the third over it. (About four slots in ten hold a probe in play.)
pub(super) struct Probes {
    probes: ID3D12PipelineState,
    lists: [ID3D12PipelineState; 2],
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Probes {}
// SAFETY: as above.
unsafe impl Sync for Probes {}
const LISTS: [windows::core::PCSTR; 2] = [windows::core::s!("simple_lists"), windows::core::s!("simple_groups")];
/// `text` for the list, as it runs in play. (Without it `simple_probes` takes a slot a group, as most benches start it.)
pub(super) fn listed(text: &str) -> String {
    format!("#define SIMPLE_LISTED 1\r\n{text}")
}

impl Probes {
    pub(super) fn new(device: &ID3D12Device, root: &ID3D12RootSignature, root_bytes: &[u8], text: &str) -> windows::core::Result<Probes> {
        let codes = crate::ours::codes(&listed(text), &[ENTRY, LISTS[0], LISTS[1]], windows::core::s!("cs_5_1"))?;
        let made = |i: usize| crate::pipeline::ours_compute(device, root, root_bytes, &codes[i]);
        Ok(Probes { probes: made(0)?, lists: [made(1)?, made(2)?] })
    }

    /// Each probe's light. `args`: the buffer of the trace's dispatches, which does not run, and the dispatch; `words`: what lies at u0.
    ///
    /// # Safety
    /// An open list with our heap, root signature and live resources bound; the caller waits for the last pass.
    pub(super) unsafe fn record(&self, l: &ID3D12GraphicsCommandList, list7: &ID3D12GraphicsCommandList7, probes: u64, (args, dispatch): (&ID3D12Resource, &ID3D12CommandSignature), words: u64, wait: impl Fn()) {
        // SAFETY: the function's.
        unsafe {
            let [lists, groups] = &self.lists;
            l.SetPipelineState(lists);
            l.Dispatch(probes.div_ceil(64) as u32, 1, 1);
            wait();
            histfill::use_list(list7, args, false);
            l.SetComputeRootUnorderedAccessView(P_WORDS, args.GetGPUVirtualAddress());
            l.SetPipelineState(groups);
            l.Dispatch(1, 1, 1);
            histfill::use_list(list7, args, true);
            wait();
            l.SetComputeRootUnorderedAccessView(P_WORDS, words);
            l.SetPipelineState(&self.probes);
            l.ExecuteIndirect(dispatch, 1, args, 0, None, 0);
        }
    }
}

/// The probes' programs, where [`on`]; none if they or the light kept by place could not be made (the trace runs then,
/// without the lighting set).
pub(super) fn pipe(device: &ID3D12Device, pass: &Pass) -> Option<&'static Probes> {
    pass.kept.as_ref().filter(|_| on())?;
    static PIPE: OnceLock<Option<Probes>> = OnceLock::new();
    PIPE.get_or_init(|| {
        Probes::new(device, &pass.root, &pass.root_bytes, &source())
            .map_err(|e| tracing::error!("screen probes: the simple light's pipeline could not be made ({e})"))
            .ok()
    })
    .as_ref()
}

pub(crate) mod flat;
pub(super) mod glare;
mod room;
pub(super) mod solid;
pub(super) mod steady;

#[cfg(test)]
mod street;

#[cfg(test)]
mod tests {
    use windows::core::s;

    /// With ray queries (our pass off) or without the trace, asking for it does nothing.
    #[test]
    fn it_is_only_for_our_pass_without_ray_queries() {
        use super::Light;
        assert!(super::wanted(Light::Simple, true, true));
        assert!(!super::wanted(Light::Simple, false, true), "ray queries on");
        assert!(!super::wanted(Light::Simple, true, false), "no trace");
        assert!(!super::wanted(Light::Normal, true, true));
    }

    /// The simple light rests and each room keeps its own light unless `0` says otherwise, in all of its programs.
    #[test]
    fn it_is_at_rest_unless_left_out() {
        let asked = |set: &[(&str, &str)]| super::rest(|name| set.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string()));
        assert_eq!(asked(&[]), "#define KEPT_REST 1\r\n#define KEPT_OWN 1\r\n#define KEPT_EDGE 1\r\n");
        assert_eq!(asked(&[("LARP_KEPT_REST", "0")]), "#define KEPT_OWN 1\r\n#define KEPT_EDGE 1\r\n");
        assert!(asked(&[("LARP_KEPT_REST", " 0 "), ("LARP_KEPT_OWN", "0"), ("LARP_KEPT_EDGE", "0")]).is_empty());
        let text = format!("{}{}", asked(&[]), super::text(true, false, false));
        for entry in [s!("kept_find"), s!("kept_means"), s!("kept_air"), super::ENTRY] {
            crate::host::compile(&text, entry, s!("cs_5_1")).unwrap_or_else(|e| panic!("{e}"));
        }
    }

    /// Without it the pass's text is the pass's own (none of the simple light's is in it, so the default programs are
    /// as without the simple light).
    #[test]
    fn the_default_pass_is_untouched() {
        let own = super::super::source();
        assert!(!own.contains("simple_probes") && !own.contains("simple_steps"));
        assert!(super::text(false, false, false).starts_with(own) && super::source().contains("void simple_probes"));
        // More probes than one side of a dispatch takes come in rows, as the trace's.
        assert!(super::SOURCE.contains("uint p = probe_of(gid);"));
    }

    /// A line when the count has grown, one a minute; the word read is the one the shader counts in.
    #[test]
    fn a_skipped_hour_is_said_once_a_minute() {
        let ago = |s| Some(std::time::Duration::from_secs(s));
        assert!(super::to_say(1, 0, None) && !super::to_say(0, 0, None) && !super::to_say(2, 2, ago(90)));
        assert!(!super::to_say(3, 2, ago(59)) && super::to_say(3, 2, ago(60)));
        let text = super::text(true, false, false);
        assert!(text.contains("KEPT_STATE = 2048;") && text.contains("KEPT_DROPPED = KEPT_STATE + 120;") && super::DROPPED == 2048 + 120);
    }

    /// Each mend goes by its own switch, else by the joint one, else as the list says, and their programs compile, with the steady level and with
    /// the key too.
    #[test]
    fn its_mends_are_asked_for_one_by_one() {
        let asked = |set: &[(&str, &str)]| super::mends(|name| set.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string()));
        assert!(asked(&[("LARP_SIMPLE_MEND", "0"), ("LARP_SIMPLE_SIGNS", "1")]).is_empty() && !asked(&[]).contains("COLOUR"));
        assert_eq!(asked(&[]), asked(&[("LARP_SIMPLE_MEND", "")]));
        let [colour, forget] = super::MENDS.map(|(name, ..)| asked(&[("LARP_SIMPLE_MEND", "0"), (name, " 1 ")]));
        assert_eq!((colour.as_str(), forget.as_str()), ("#define SIMPLE_COLOUR 1\r\n", "#define SIMPLE_FORGET 1\r\n"));
        assert_eq!(asked(&[]), forget, "with nothing set the old room and the skipped hour are forgotten, and no more");
        assert!(asked(&[("LARP_SIMPLE_FORGET", "0")]).is_empty(), "0: the light as before");
        let all = asked(&[("LARP_SIMPLE_MEND", "1")]);
        assert_eq!(all, format!("{colour}{forget}"));
        assert_eq!(asked(&[("LARP_SIMPLE_MEND", "1"), ("LARP_SIMPLE_COLOUR", "0")]), forget);
        let key = format!("{all}#define SIMPLE_MEND_KEY 1\r\n");
        for (mends, steady) in [(colour, false), (forget, false), (all.clone(), false), (all, true), (key, false)] {
            let text = format!("{mends}{}", super::text(true, steady, steady));
            for entry in [s!("kept_find"), s!("kept_means"), s!("kept_air"), super::ENTRY] {
                crate::host::compile(&text, entry, s!("cs_5_1")).unwrap_or_else(|e| panic!("{mends}: {e}"));
            }
        }
    }

    /// The mends for the cut and the distance are on unless `0`; each changes its own programs and no other, and they compile together.
    #[test]
    fn the_cut_and_the_distance_are_mended_unless_left_out() {
        let asked = |set: &[(&str, &str)]| super::carried(|name| set.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string()));
        assert_eq!(asked(&[]), "#define SIMPLE_AGAIN 1\r\n#define SIMPLE_FAR 1\r\n#define SIMPLE_DUSK 1\r\n");
        assert_eq!(asked(&[("LARP_PROBE_FAR", " 0 "), ("LARP_SIMPLE_DUSK", "0")]), "#define SIMPLE_AGAIN 1\r\n");
        assert_eq!(asked(&[("LARP_SIMPLE_AGAIN", "0"), ("LARP_SIMPLE_DUSK", "0")]), "#define SIMPLE_FAR 1\r\n");
        let entries = [s!("kept_find"), s!("kept_means"), s!("kept_groups"), s!("kept_air"), super::ENTRY];
        let code = |text: &str| entries.map(|e| crate::host::compile(text, e, s!("cs_5_1")).unwrap_or_else(|e| panic!("{e}")));
        let off = format!("#define SIMPLE_FORGET 1\r\n{}", super::text(true, false, false));
        let before = code(&off);
        for (name, changed) in [("SIMPLE_AGAIN", [false, false, true, true, false]), ("SIMPLE_FAR", [false, false, false, false, true]), ("SIMPLE_DUSK", [false, false, false, true, false])] {
            let on = code(&format!("#define {name} 1\r\n{off}"));
            assert_eq!(std::array::from_fn::<bool, 5, _>(|i| on[i] != before[i]), changed, "{name}");
        }
        code(&format!("{}{}{}", asked(&[]), super::glare::define(true), super::text(true, true, true)));
        assert_eq!(super::HY_AGAIN, 1 << 31);
    }

    /// `text` without what stands between `#ifdef` (or `#if`) of a mend's name alone and its `#endif`.
    fn without_mends(text: &str) -> String {
        let (mut out, mut open) = (String::new(), Vec::new());
        for line in text.lines() {
            let word = line.trim_start();
            if word.starts_with("#if") {
                let own = !word.contains("SIMPLE_STEADY") && super::MENDS.iter().any(|(_, define, _)| word.contains(define));
                open.push(own);
                if own {
                    continue;
                }
            } else if word.starts_with("#endif") && open.pop() == Some(true) {
                continue;
            }
            if !open.contains(&true) {
                out.push_str(line);
                out.push('\n');
            }
        }
        assert!(open.is_empty());
        out
    }
    /// With every switch off each program is, to the byte, the one of the text that has no mends in it; and a mend changes the
    /// programs it is for and no other.
    #[test]
    fn without_its_mends_the_light_is_as_before() {
        let entries = [s!("kept_find"), s!("kept_means"), s!("kept_air"), super::ENTRY];
        let code = |text: &str| entries.map(|e| crate::host::compile(text, e, s!("cs_5_1")).unwrap_or_else(|e| panic!("{e}")));
        let off = super::text(true, false, false);
        let bare = without_mends(&off);
        assert!(bare.len() < off.len() && !bare.contains("less_coloured") && !bare.contains("KEPT_OUTSIDE, "));
        let before = code(&bare);
        assert!(code(&off) == before, "a mend shows without its switch");
        for (name, changed) in [("SIMPLE_COLOUR", [false, false, false, true]), ("SIMPLE_FORGET", [false, true, true, false])] {
            let on = code(&format!("#define {name} 1\r\n{off}"));
            assert_eq!(std::array::from_fn::<bool, 4, _>(|i| on[i] != before[i]), changed, "{name}");
        }
    }

    /// What glows is held unless `0` leaves it out, apart from the light held steady and with it; the passes compile, and
    /// only the one that keeps the picture's light differs.
    #[test]
    fn what_glows_is_held_unless_left_out() {
        assert!([None, Some(""), Some("1")].into_iter().all(super::signs_asked) && !super::signs_asked(Some(" 0 ")));
        let code = |signs, steady, entry| crate::host::compile(&super::text(signs, steady, false), entry, s!("cs_5_1")).unwrap_or_else(|e| panic!("{signs} {steady}: {e}"));
        for steady in [false, true] {
            assert!(code(true, steady, s!("kept_find")) != code(false, steady, s!("kept_find")));
            for entry in [s!("kept_means"), s!("kept_air"), super::ENTRY] {
                assert!(code(true, steady, entry) == code(false, steady, entry), "a pass that does not keep the picture's light changed");
            }
        }
        assert!(code(true, false, s!("kept_find")) == code(true, true, s!("kept_find")));
        assert!(!super::super::source().contains("#define SIMPLE_SIGNS"));
    }

    /// It compiles (one that does not leaves the run without the light, only in a game).
    #[test]
    fn the_simple_lights_entries_compile() {
        let code = crate::host::compile(&super::source(), super::ENTRY, s!("cs_5_1")).unwrap_or_else(|e| panic!("{e}"));
        assert!(!code.is_empty());
    }

    /// The programs build into pipelines under the pass's root signature.
    #[test]
    #[ignore = "needs a Direct3D 12 device"]
    fn the_simple_lights_pipelines_are_made() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Direct3D12::{D3D12CreateDevice, ID3D12Device};
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain device creation on the default adapter.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.expect("a device");
        let device = device.expect("a device");
        let pass = super::Pass::new(&device).expect("the pass");
        let codes = crate::ours::codes(&super::source(), &[super::ENTRY], s!("cs_5_1")).expect("the entries compile");
        for code in codes {
            crate::pipeline::ours_compute(&device, &pass.root, &pass.root_bytes, &code).expect("a pipeline");
        }
    }
}
