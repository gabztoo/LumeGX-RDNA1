//! The light kept by its place in the world (`screenprobes_kept.hlsli`): what the camera saw lit stays with the surface it
//! was seen on, off screen too, and places in the air about the camera gather it from all sides through the occupancy grid.
//! The simple light takes all of its light from there, but for the sky by day ([`super::simple`]). The trace takes it for
//! the rays that reach nothing on screen, inside and by night outside (`LARP_PROBE_KEPT_LIGHT=0` leaves it out there): most
//! of a room's rays end behind the camera, and with the light of what is there unknown a view of a room that did not show
//! what lights it was black.

use super::*;

const SOURCE: &str = include_str!("../screenprobes_kept.hlsli");
/// The trace's hygiene bit: the light is kept (the shader's `HY_KEPT`).
pub(super) const HY_KEPT: u32 = 1 << 27;
/// And the one that says that our own rays light the rooms in this frame (`HY_ROOMS_OURS`).
pub(super) const HY_ROOMS_OURS: u32 = 1 << 18;
/// The light kept, in the sky's buffer past the lamps' level: 8 bytes for each of the six sides of the occupancy grid's
/// cells, then for each of 4,096 probes, then 32 for each place of the air (the shader's `KEPT_SLOTS`, `KEPT_PROBES`,
/// `AIR_PLACES`).
pub(super) const BYTES: u64 = (64 * 64 * 64 * 6 + 4096) * 8 + AIR_PLACES as u64 * 32;
/// The places of the air's two grids, and one in how many looks round in a frame (all after a cut; the shader's
/// `AIR_EVERY`).
pub(super) const AIR_PLACES: u32 = 2 * 32 * 32 * 16;
pub(super) const AIR_EVERY: u32 = 4;
/// The side in pixels of a group of `kept_find`: 8 x 8 threads, a pixel of every 16 x 16 each.
pub(super) const FIND_GROUP: u32 = 128;

/// Whether `value` of the switch leaves it on: all but `0`.
fn asked(value: Option<&str>) -> bool {
    value.is_none_or(|v| v.trim() != "0")
}

/// Whether the trace takes it (the simple light always does).
fn traced() -> bool {
    static ON: PerLight<bool> = PerLight::new();
    *ON.get_or_init(|| {
        let on = light_set() && asked(std::env::var("LARP_PROBE_KEPT_LIGHT").ok().as_deref());
        if on {
            tracing::info!("screen probes: rays that reach nothing on screen take the light kept by its place, not the view's (LARP_PROBE_KEPT_LIGHT=0 leaves it out)");
        }
        on
    })
}
pub(super) fn on() -> bool {
    (simple::on() && !simple::flat::asked()) || traced()
}

/// The shader's name of [`glow_held`].
pub(super) const GLOW_HELD: &str = "GLOW_HELD";
/// Whether what glows is kept for as much as it fills of the half metre it stands in, in a street and in a room, by the traced
/// light and the simple one. A lamp's head or glass is up to thousands of times brighter than what is about it: kept as it is in
/// the picture for all of that half metre, each place in the air within 16 m was lit by it or not as its ways happened to meet
/// it, and the light came and went in patches of metres. What is wider than that (a neon sign, a patch of sun) keeps its light.
pub(super) fn glow_held() -> bool {
    static ON: PerLight<bool> = PerLight::new();
    *ON.get_or_init(|| {
        let on = on() && asked(std::env::var("LARP_PROBE_GLOW_HELD").ok().as_deref());
        if on {
            tracing::info!("screen probes, the light kept: what glows counts for as much as it fills of its half metre (LARP_PROBE_GLOW_HELD=0 leaves it out)");
        }
        on
    })
}

/// Whether `value` of a switch on trial turns it on: `1` alone.
fn trial_asked(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}
/// The parts of the text on trial, off unless their switch is `1`: its name, the shader's and what it does, for the log. Both
/// lights read the same store and the same air.
const TRIALS: [(&str, &str, &str); 2] = [
    ("LARP_KEPT_REST", "KEPT_REST", "the light in the air rests while nothing changes"),
    ("LARP_KEPT_OWN", "KEPT_OWN", "a place that knows its own room does not take the light of the one in view"),
];
/// The shader's names of those asked for.
pub(super) fn trials() -> impl Iterator<Item = &'static str> {
    static ON: OnceLock<[bool; TRIALS.len()]> = OnceLock::new();
    let on = ON.get_or_init(|| {
        TRIALS.map(|(name, _, what)| {
            let on = trial_asked(std::env::var(name).ok().as_deref());
            if on {
                tracing::info!("screen probes, the light kept: {what} ({name})");
            }
            on
        })
    });
    TRIALS.iter().zip(on).filter_map(|((_, define, _), on)| on.then_some(*define))
}

/// What the normal light's passes hold as the simple light's do (its `SIMPLE_FORGET` and `SIMPLE_SIGNS`): by night the street takes no
/// light from a room seen before, nothing kept from before a skipped hour is read, and a sign counts for no more than a lit surface.
const NIGHTS: &str = "#define SIMPLE_FORGET 1\r\n#define SIMPLE_SIGNS 1\r\n";
/// Those lines, or none with `LARP_PROBE_KEPT_NIGHT=0`. For the passes that keep the light, not for the trace, whose text is as without.
pub(super) fn nights() -> &'static str {
    static ON: PerLight<bool> = PerLight::new();
    let on = *ON.get_or_init(|| {
        let on = traced() && asked(std::env::var("LARP_PROBE_KEPT_NIGHT").ok().as_deref());
        if on {
            tracing::info!("screen probes, the light kept: by night no room seen before lights the street, a skipped hour leaves none, and what glows outside counts as a lit surface (LARP_PROBE_KEPT_NIGHT=0 leaves it out)");
        }
        on
    });
    if on { NIGHTS } else { "" }
}

/// The pass's text with this part at its end.
pub(super) fn with(text: &mut String) {
    text.push_str(SOURCE);
}

/// The picture's light into its places, the held means and the sky's levels, the air.
pub(super) struct Kept {
    by: [ID3D12PipelineState; 3],
    /// How many of the air's places are looked at in this frame, which the card itself knows: none by full day outside, once those
    /// there were are let go (`kept_groups`).
    asks: ID3D12PipelineState,
    args: ID3D12Resource,
    dispatch: ID3D12CommandSignature,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Kept {}
// SAFETY: as above.
unsafe impl Sync for Kept {}

impl Kept {
    /// The passes with their groups for a picture of `size`; after a cut every place of the air looks round.
    pub(in crate::screenprobes) fn groups((w, h): (u32, u32), cut: bool) -> [(u32, u32); 3] {
        [(w.div_ceil(FIND_GROUP), h.div_ceil(FIND_GROUP)), (1, 1), (if cut { AIR_PLACES } else { AIR_PLACES / AIR_EVERY }, 1)]
    }

    /// The passes, after the placement and the occupancy grid and before the probes, with the trace's bindings set (`words` what
    /// lies at u0); a barrier after each.
    pub(super) fn record(&self, l: &ID3D12GraphicsCommandList, list7: &ID3D12GraphicsCommandList7, size: (u32, u32), cut: bool, air: bool, words: u64, barrier: impl Fn()) {
        // (The picture's light and the means go on without the air: they tell a light switched, and the clock of all that is kept.)
        for (step, (x, y)) in self.by.iter().zip(Self::groups(size, cut)).take(2) {
            // SAFETY: an open list with our root signature and views bound; our live pipelines.
            unsafe {
                l.SetPipelineState(step);
                l.Dispatch(x, y, 1);
            }
            barrier();
        }
        if !air {
            return;
        }
        histfill::use_list(list7, &self.args, false);
        // SAFETY: as above; our live buffer of one dispatch, written by the pass before and waited for.
        unsafe {
            l.SetComputeRootUnorderedAccessView(P_WORDS, self.args.GetGPUVirtualAddress());
            l.SetPipelineState(&self.asks);
            l.Dispatch(1, 1, 1);
            histfill::use_list(list7, &self.args, true);
            barrier();
            l.SetComputeRootUnorderedAccessView(P_WORDS, words);
            l.SetPipelineState(&self.by[2]);
            l.ExecuteIndirect(&self.dispatch, 1, &self.args, 0, None, 0);
        }
        barrier();
    }
}

const ENTRIES: [windows::core::PCSTR; 3] = [windows::core::s!("kept_find"), windows::core::s!("kept_means"), windows::core::s!("kept_air")];
const ASKS: windows::core::PCSTR = windows::core::s!("kept_groups");

/// The programs, where [`on`].
pub(super) fn made(device: &ID3D12Device, root: &ID3D12RootSignature, root_bytes: &[u8]) -> Option<Kept> {
    if !on() {
        return None;
    }
    // (The simple light's own text, which holds what glows and may hold its mends; the trace's with the same where asked.)
    let own = if simple::on() { simple::source() } else { format!("{}{}", nights(), source()) };
    let codes = crate::ours::codes(&own, &[ENTRIES[0], ENTRIES[1], ENTRIES[2], ASKS], windows::core::s!("cs_5_1"));
    codes
        .and_then(|c| {
            let make = |i: usize| crate::pipeline::ours_compute(device, root, root_bytes, &c[i]);
            Ok(Kept { by: [make(0)?, make(1)?, make(2)?], asks: make(3)?, args: buffer_for(device, "the air's dispatch", 256)?, dispatch: histfill::dispatches(device)? })
        })
        .map_err(|e| tracing::error!("screen probes: the light kept by place could not be made ({e}); the level is the view's"))
        .ok()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// The passes as in play, for the benches, each with its groups.
    pub(in crate::screenprobes) fn steps(card: &super::super::worldcache::tests::Card, text: &str, size: (u32, u32)) -> [(ID3D12PipelineState, [u32; 3]); 3] {
        let groups = Kept::groups(size, false);
        std::array::from_fn(|i| (card.pso(text, ENTRIES[i]), [groups[i].0, groups[i].1, 1]))
    }
    /// What asks for the last of them in play, its buffer and the dispatch it writes.
    pub(in crate::screenprobes) fn asks(card: &super::super::worldcache::tests::Card, text: &str) -> (ID3D12PipelineState, ID3D12Resource, ID3D12CommandSignature) {
        (card.pso(text, ASKS), card.buffer(&[0u8; 256]), histfill::dispatches(&card.device).expect("a dispatch"))
    }

    #[test]
    fn on_unless_left_out_and_its_programs_compile() {
        assert!(!asked(Some("0")) && !asked(Some(" 0 ")));
        for v in [None, Some(""), Some("1")] {
            assert!(asked(v), "{v:?}");
        }
        let code = |text: &str, entry| crate::host::compile(text, entry, windows::core::s!("cs_5_1")).unwrap_or_else(|e| panic!("{e}"));
        let (off, with) = (source_with(true, false, &["WORLD_CACHE"]), source_with(true, false, &["WORLD_CACHE", "KEPT_LIGHT"]));
        assert!(!off.contains("void kept_find"));
        for entry in ENTRIES {
            code(&with, entry);
        }
        for entry in [windows::core::s!("filter"), windows::core::s!("place"), windows::core::s!("sky_mean")] {
            assert!(code(&off, entry) == code(&with, entry), "a program that does not change changed");
        }
        // The trace with every other part beside it.
        code(&source_with(true, true, &["WORLD_CACHE", "PROBE_TERMS", "OCC_OWN", "OCC_START", "OCC_THIN", "OCC_NO_BODIES", "CAR_SHADE", "KEPT_LIGHT", "STREET_LIGHT"]), windows::core::s!("trace"));
    }

    /// `text` without what stands under `#ifdef` of one of [`TRIALS`], with what its `#else` holds.
    fn without_trials(text: &str) -> String {
        // An open `#if` each: whether it is one of these, and whether its lines are left out now.
        let (mut out, mut open) = (String::new(), Vec::new());
        for line in text.lines() {
            let word = line.trim();
            let last = open.last().copied().unwrap_or((false, false));
            if word.starts_with("#if") {
                let own = TRIALS.iter().any(|(_, define, _)| word.strip_prefix("#ifdef ") == Some(define));
                open.push((own, own));
                if own {
                    continue;
                }
            } else if word.starts_with("#else") && last.0 {
                *open.last_mut().expect("one is open") = (true, false);
                continue;
            } else if word.starts_with("#endif") && open.pop().expect("one is open").0 {
                continue;
            }
            if !open.iter().any(|o| o.1) {
                out.push_str(line);
                out.push('\n');
            }
        }
        assert!(open.is_empty());
        out
    }

    /// Off unless asked for; without them each program is, to the byte, that of the text without their lines, in the normal
    /// light's text and in the simple light's; with them the light is found and its means are taken as before.
    #[test]
    fn the_airs_trials_are_only_where_asked() {
        assert!(trial_asked(Some(" 1 ")) && [None, Some(""), Some("0"), Some("on")].into_iter().all(|v| !trial_asked(v)));
        let code = |text: &str, entry| crate::host::compile(text, entry, windows::core::s!("cs_5_1")).unwrap_or_else(|e| panic!("{e}"));
        let normal = source_with(true, false, &["WORLD_CACHE", "KEPT_LIGHT", "STREET_LIGHT"]);
        let simple = format!("#define SIMPLE_FORGET 1\r\n#define SIMPLE_SIGNS 1\r\n{normal}\r\n{}", include_str!("../screenprobes_simple.hlsl"));
        for (text, probes) in [(normal, windows::core::s!("trace")), (simple, windows::core::s!("simple_probes"))] {
            let bare = without_trials(&text);
            assert!(TRIALS.iter().all(|(_, define, _)| !bare.contains(&format!("#ifdef {define}"))) && bare.contains("float2 u = ray_offset(id);") && bare.contains("lerp(0.35, 1,"));
            let entries = [ENTRIES[0], ENTRIES[1], ENTRIES[2], probes];
            let off = entries.map(|e| code(&text, e));
            for (entry, off) in entries.into_iter().zip(&off) {
                assert!(*off == code(&bare, entry), "it shows without its switch");
            }
            // What it changes of the light's finding, its means and the air; then with the probes.
            let on = |names: &[&str]| names.iter().map(|n| format!("#define {n} 1\r\n")).collect::<String>() + &text;
            // (Of the light's finding and its means by the text: the compiler orders them by what else is named in it.)
            let means = SOURCE.split("// The light in the air (behind").next().expect("the text before the air");
            assert!(means.contains("void kept_means(") && !means.contains("void kept_air("));
            for name in ["KEPT_REST", "KEPT_OWN"] {
                assert!(!means.contains(&format!("#ifdef {name}")) && code(&on(&[name]), ENTRIES[2]) != off[2], "{name}");
            }
            let all = on(&TRIALS.map(|(_, define, _)| define));
            for entry in entries {
                code(&all, entry);
            }
        }
        assert!(TRIALS.iter().all(|(_, define, _)| !source().contains(&format!("#define {define} "))));
    }

    /// What glows is held where the light is found and nowhere else, in both lights; the simple light's own
    /// hold on what glows outside comes on top.
    #[test]
    fn what_glows_is_held_where_the_light_is_found() {
        let code = |text: &str, entry| crate::host::compile(text, entry, windows::core::s!("cs_5_1")).unwrap_or_else(|e| panic!("{e}"));
        let of = |more: &[&str]| source_with(true, false, &[&["WORLD_CACHE", "KEPT_LIGHT", "STREET_LIGHT"], more].concat());
        let (off, on) = (of(&[]), of(&[GLOW_HELD]));
        assert_eq!(ENTRIES.map(|e| code(&off, e) != code(&on, e)), [true, false, false]);
        assert!(code(&on, ENTRIES[0]) != code(&format!("#define SIMPLE_SIGNS 1\r\n{on}"), ENTRIES[0]), "the simple light's hold is lost");
    }

    /// The normal light's passes have both, each where it acts, and `0` alone leaves them out; the trace's text has neither.
    #[test]
    fn the_street_by_night_is_mended_for_the_normal_light_too() {
        let code = |text: &str, entry| crate::host::compile(text, entry, windows::core::s!("cs_5_1")).unwrap_or_else(|e| panic!("{e}"));
        let off = source_with(true, false, &["WORLD_CACHE", "KEPT_LIGHT", "STREET_LIGHT", GLOW_HELD]);
        let on = format!("{NIGHTS}{off}");
        assert_eq!(ENTRIES.map(|e| code(&off, e) != code(&on, e)), [true; 3]);
        assert!(!source().contains("#define SIMPLE_"));
    }

    /// What the sets of ways saw fits its word, whatever it was.
    #[test]
    fn the_sets_light_fits_its_word() {
        let number = |name: &str| -> u64 { SOURCE.split(&format!("static const uint {name} = ")).nth(1).and_then(|t| t.split(';').next()).and_then(|t| t.parse().ok()).expect("a number") };
        let (sets, levels) = (number("REST_SETS"), number("REST_LEVELS"));
        assert_eq!((sets, levels), (4, 194));
        assert!(2 * levels.pow(4) + (levels - 1) * (1 + levels + levels.pow(2) + levels.pow(3)) <= u64::from(u32::MAX));
        assert!(SOURCE.contains("REST_POWERS[5] = { 1, 194, 194 * 194, 194 * 194 * 194, 194u * 194 * 194 * 194 };"));
    }

    /// What is too old is taken out of every slot before the slots' clock comes round to it, at the longest step a frame can have.
    #[test]
    fn the_slots_are_swept_before_their_clock_comes_round() {
        assert!(SOURCE.contains("KEPT_ROUND = 2047;") && SOURCE.contains("KEPT_LIFE = 450;") && SOURCE.contains("turn % (KEPT_SLOTS / 1024)") && SOURCE.contains("i < 16; i++) {\r\n        uint at = KEPT_AT"));
        let (slots, steps_most, ticks_a_step) = (64 * 64 * 64 * 6, 8, 8);
        assert!(slots / 1024 * steps_most < (2047 - 450) * ticks_a_step);
        // (The mark, the room's bit and the clock share the word.)
        assert!(SOURCE.contains("KEPT_MARK = 0xfffff;") && SOURCE.contains("KEPT_INSIDE = 1u << 20;") && SOURCE.contains("(clock % KEPT_ROUND + 1) << 21"));
    }

    /// Its words lie past the light store's in `sky` and below the lamps' level, and the store past that.
    #[test]
    fn its_words_are_its_own() {
        let at: u64 = SOURCE.split("static const uint KEPT_STATE = ").nth(1).and_then(|t| t.split(';').next()).and_then(|t| t.trim().parse().ok()).expect("KEPT_STATE");
        assert!(at >= worldcache::EMITTED_AT + 512, "the words over the emitters' light: {at}");
        assert!(at + 124 <= 256 + 64 * 64 * 16, "the words past the lamps' level: {at}");
        assert!(SOURCE.contains("static const uint KEPT_AT = LAMP_AT + 96;"));
    }
}
