//! What each option weighs on performance: how much, on what, and which end of its choices is the
//! faster one. For the `F10` menu's meter.
//!
//! An estimate from what this repository says and has measured, not a benchmark. The weights:
//! - high: named as one of the largest levers, or it changes the number of pixels drawn many times over;
//! - medium: named as a way to take load off, with no large figure for it;
//! - low: a small cost is stated or measured;
//! - none: nothing in the title reads it;
//! - not measured: no evidence here for how much. What it loads and which end is the faster one are
//!   still said where that much is known.
//!
//! "Players' logs" below: 1691 logs of 1.0.14 (497 PCs, most with an RX 5000 card, so nothing here speaks for
//! ray tracing), read on 24 December 2026. The card's busy time per frame in the 15 s before and after a change
//! in the `F10` menu, at like draw counts, all options fitted together; the range is that of 90 % of resamples of
//! the PCs. Low there: at least 8 PCs and the whole range within 6 % from the lowest choice to the highest.
//! Changes put back came out at -0.3 %. It does not see the processor's time, and options that only cost near
//! water or a mirror are left as not measured.
//!
//! No figure is shown to the player. An option of the title's graphics with no line here counts as
//! not measured ([`UNKNOWN`]).

use std::cmp::Ordering;

/// How much an option weighs over the range of its choices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    Unmeasured,
    None,
    Low,
    Medium,
    High,
}

impl Weight {
    /// The segments of the meter that are filled, of three.
    pub fn bars(self) -> usize {
        match self {
            Weight::Unmeasured | Weight::None => 0,
            Weight::Low => 1,
            Weight::Medium => 2,
            Weight::High => 3,
        }
    }
}

/// Which of an option's choices is the heavier one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Order {
    Unknown,
    /// The larger number.
    Rising,
    /// The smaller number.
    Falling,
    /// The later one here (all the choices, the lightest first).
    Listed(&'static [&'static str]),
    /// Every other one than this; how those compare is not known.
    Least(&'static str),
    /// Those above this number; up to it they weigh the same.
    Above(f64),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Impact {
    pub key: &'static str,
    pub weight: Weight,
    /// What it mainly loads: `GPU`, `CPU`, `VRAM`.
    pub loads: &'static [&'static str],
    pub order: Order,
}

const fn i(key: &'static str, weight: Weight, loads: &'static [&'static str], order: Order) -> Impact {
    Impact { key, weight, loads, order }
}

/// A graphics option there is no evidence for.
pub const UNKNOWN: Impact = i("", Weight::Unmeasured, &[], Order::Unknown);

const GPU: &[&str] = &["GPU"];
const VRAM: &[&str] = &["VRAM"];
const CPU: &[&str] = &["CPU"];
const GPU_VRAM: &[&str] = &["GPU", "VRAM"];
const CPU_GPU: &[&str] = &["CPU", "GPU"];
/// The title's quality levels.
const QUALITY: &[&str] = &["low", "medium", "high", "ultra"];

use Order::*;
use Weight::*;

/// The options of [`crate::settings::SETTINGS`], each with where its line comes from.
pub const IMPACTS: &[Impact] = &[
    // Its `about` (the targets are sized from it); docs/faq.md 6 and docs/troubleshooting-and-crashes.md
    // (a lower resolution for a full card); docs/environment-variables.md, LARP_RESOLUTION (less VRAM below 4K).
    i("resolution", High, GPU_VRAM, Listed(&["1280x720", "1664x936", "1920x1080", "2560x1440", "3840x2160"])),
    // locales, setting.upscaler_mode.about: "Larger is sharper and uses more graphics memory; smaller is
    // faster"; docs/launcher-profiles.md (what the profiles change first). High for its range, 9 times the pixels
    // from end to end. One step is little where draws are the limit: docs/plano-fps-i3-10105-rx5700xt.md,
    // "Quality e Balanced", 3 to 5 % of a frame at like draw counts, in scenes that were not the same.
    i("upscaler_mode", High, GPU_VRAM, Listed(&["ultra performance", "performance", "balanced", "quality", "native"])),
    // locales, setting.scaling_mode.about: "Lower is faster and softer"; the render size, as above.
    i("scaling_mode", High, GPU, Rising),
    // docs/environment-variables.md, LARP_SHARPENING: above 1 a second pass takes a copy of the picture and "a
    // little time of the card". Nothing is said of off against up to 1.
    i("upscaler_sharpening", Low, GPU, Above(1.0)),
    // CHANGELOG, "Crowd, traffic and draw distance in F10": on the RX 5700 XT the frame grows some 10 ms
    // per thousand draws "on the CPU and the card alike", so fewer things on screen is "the largest lever left".
    i("draw_scale", High, CPU_GPU, Rising),
    // Their `about` ("to reduce AI, skinning, and draw CPU load in busy areas"; "simulation and draw CPU load") and
    // the same CHANGELOG entry. Medium: only where people or cars are, and docs/analise-rx5700xt-interiores.md,
    // "Densidade na copia do save", has no like for like measurement.
    i("crowd_density", Medium, CPU, Rising),
    i("traffic_density", Medium, CPU, Rising),
    // Its `about`: a level down takes some three quarters off the nearest textures' memory; docs/faq.md 6;
    // docs/environment-variables.md, LARP_TEXTURE_AUTO (past the card's memory, frames take many times longer).
    i("texture_detail", High, VRAM, Listed(&["2 levels down", "1 level down", "full"])),
    // Its `about` (a limit for the textures' memory). Not offered now.
    i("texture_memory", Unmeasured, VRAM, Unknown),
    // docs/faq.md 6 (off for a full card); crates/larp-gpu/src/dlssfg.rs, `stay_through_reset` (some 200 MB at
    // 1920x1080); CHANGELOG, "Frame generation holds the game up less" (it did cost the game's own frames time).
    // How two rates compare is not measured.
    i("frame_generation", Medium, GPU_VRAM, Least("off")),
    // CHANGELOG, "Simple lighting": in place of the probes' trace and the lighting set. Players' logs: 0.5 % of the
    // card's time (-1.1 to 2.0, 21 PCs).
    i("lighting", Low, GPU, Listed(&["simple", "normal"])),
    // docs/plano-fps-i3-10105-rx5700xt.md, "CompararAntiLag": 0.0025 ms a frame for the call itself; what the driver
    // does besides was not told apart, so no end is called the faster one.
    i("antilag2", Low, CPU, Unknown),
    // The distance `draw_scale` scales. docs/plano-fps-i3-10105-rx5700xt.md, "Duas rodadas de LOD": 0.5 to 0.25 took
    // some 380 of 5650 draws and 0.7 ms off, so not high.
    i("lod_scale", Medium, CPU_GPU, Rising),
    // Its `about` and docs/environment-variables.md, LARP_FIELD_OF_VIEW: "A wider view draws more and costs frame
    // rate". Not how much.
    i("field_of_view", Unmeasured, CPU_GPU, Rising),
    // docs/environment-variables.md, LARP_DRAW_SCALE: the grass distance and the small object cull size are parts of
    // it, for fewer draws. Each by itself was not measured.
    i("grass_lod", Unmeasured, CPU_GPU, Rising),
    i("small_cull_threshold", Unmeasured, CPU_GPU, Falling),
    // Graphics options of the first page that nothing here says a cost of.
    i("reflex", Unmeasured, &[], Unknown),
    i("frame_rate", Unmeasured, &[], Unknown),
    i("exposure", Unmeasured, &[], Unknown),
    i("gamma", Unmeasured, &[], Unknown),
    i("motion_blur_limit", Unmeasured, &[], Unknown),
    i("motion_blur_scale", Unmeasured, &[], Unknown),
    // Players' logs: off takes some 8 % of the card's time off against FSR (20 PCs) and 14 % against DLSS (11 PCs).
    i("upscaler", Medium, GPU, Least("off")),
    // Players' logs: MVFG against HelixSR 1 % (-5.3 to 3.1, 10 PCs), some 40 MB more for MVFG than for FSR.
    i("frame_generator", Low, GPU_VRAM, Unknown),
    // Players' logs, the ultra end against the low one: 7.7 % (1.1 to 16.1, 25 PCs) and 148 MB (65 to 217).
    i("global_illumination_quality", Medium, GPU_VRAM, Listed(QUALITY)),
    // The same: 369 MB (141 to 693, 10 PCs); the card's time 7.2 % but not settled (-0.5 to 26.3, 18 PCs).
    i("local_shadow_quality", Medium, GPU_VRAM, Listed(QUALITY)),
    // The same: 156 MB (8 to 347, 20 PCs); the card's time 4.1 % but not settled (-0.3 to 13.9, 25 PCs).
    i("directional_shadow_quality", Medium, GPU_VRAM, Listed(QUALITY)),
    // Players' logs, low by the rule above; which end is the faster one is within the noise.
    i("taa", Low, GPU, Unknown),
    i("motion_blur", Low, GPU, Unknown),
    i("vignette", Low, GPU, Unknown),
    i("film_grain", Low, GPU, Unknown),
    i("lens_flares", Low, GPU, Unknown),
    i("manual_mip_bias", Low, GPU, Unknown),
    i("reflection_quality", Low, GPU, Unknown),
    i("shadow_soft_shadows", Low, GPU, Unknown),
    i("subsurface_scatter_quality", Low, GPU, Unknown),
    i("alpha_transmission", Low, GPU, Unknown),
    i("deepsurface_quality", Low, GPU, Unknown),
    i("tessellation", Low, GPU, Unknown),
    // Their `about`: "no reader of it was found".
    i("desired_fps", None, &[], Unknown),
    i("graphics_quality_preset", None, &[], Unknown),
    i("texture_quality", None, &[], Unknown),
    i("sharpen_intensity", None, &[], Unknown),
];

/// Rows of the `F10` menu that are not in the settings file, by the menu's own names.
pub const START_IMPACTS: &[Impact] = &[
    // apps/larp-launcher, `console_note`: "Series S: less memory, lower settings"; docs/troubleshooting-and-crashes.md
    // (`series-s.cmd` first for a full card); docs/launcher-profiles.md (Series X with High Quality only).
    i("console", High, GPU_VRAM, Listed(&["series-s", "series-x"])),
    // docs/faq.md 6: "VRAM falls by only part of what is taken away". The default goes by the card, so no end is said.
    i("stream_budget", Medium, VRAM, Rising),
    i("card_budget", Unmeasured, VRAM, Rising),
    // docs/environment-variables.md, LARP_FG_PRESENT_QUEUE: 32 MB more at 1080p, about 50 at 4K.
    i("fg_present_queue", Low, VRAM, Rising),
    // CHANGELOG, "An open F10 menu costs almost nothing": about 0.1 ms at 4K, the full panel the same way.
    i("perf_overlay", Low, GPU, Least("0")),
];

/// Lines that differ on a card whose rays are traced: the players' logs behind [`IMPACTS`] are nearly all of cards
/// that trace none (20 PCs of such cards, 12 with any change made), and these options are the ones rays do work for.
const TRACED: &[Impact] = &[
    // As before those logs: in place of the probes' trace and the lighting set.
    i("lighting", Medium, GPU, Listed(&["simple", "normal"])),
    i("global_illumination_quality", Unmeasured, GPU_VRAM, Listed(QUALITY)),
    i("reflection_quality", Unmeasured, GPU, Unknown),
];

/// What the option `key` of the settings file weighs, where it is one of graphics; `traced`: on a card whose rays
/// are traced.
pub fn of(key: &str, traced: bool) -> Option<&'static Impact> {
    let own = if traced { TRACED } else { &[] };
    own.iter().chain(IMPACTS).find(|x| x.key == key)
}

/// What the menu's row `key` weighs ([`START_IMPACTS`]).
pub fn of_start(key: &str) -> Option<&'static Impact> {
    START_IMPACTS.iter().find(|x| x.key == key)
}

/// The number a choice's text begins with: `80%`, `2000 MB`, `0.5`, `off` (0), or a part such as `2/3`.
fn number(text: &str) -> Option<f64> {
    if text == "off" {
        return Some(0.0);
    }
    if let Some((a, b)) = text.split_once('/') {
        return Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok()?);
    }
    text.trim_end_matches(" MB").trim_end_matches('%').parse().ok()
}

impl Impact {
    /// How the choice `now` compares with `other`: greater is heavier. None where that is not known.
    pub fn compare(&self, now: &str, other: &str) -> Option<Ordering> {
        if now == other && self.order != Unknown {
            return Some(Ordering::Equal);
        }
        let numbers = || Some((number(now)?, number(other)?));
        match self.order {
            Unknown => Option::None,
            Rising => numbers().and_then(|(a, b)| a.partial_cmp(&b)),
            Falling => numbers().and_then(|(a, b)| b.partial_cmp(&a)),
            Above(limit) => numbers().map(|(a, b)| (a > limit).cmp(&(b > limit))),
            Listed(list) => {
                let at = |text| list.iter().position(|t| *t == text);
                Some(at(now)?.cmp(&at(other)?))
            }
            Least(least) if other == least => Some(Ordering::Greater),
            Least(least) if now == least => Some(Ordering::Less),
            Least(_) => Option::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{Page, SETTINGS};

    #[test]
    fn every_line_is_an_option_and_its_order_knows_every_choice() {
        for (n, x) in IMPACTS.iter().enumerate() {
            let def = SETTINGS.iter().find(|s| s.key == x.key).unwrap_or_else(|| panic!("{} is no option", x.key));
            assert!(IMPACTS[n + 1..].iter().all(|y| y.key != x.key), "{} twice", x.key);
            if let Listed(list) = x.order {
                let (mut a, mut b) = (list.to_vec(), def.choices.iter().map(|c| c.text).collect::<Vec<_>>());
                a.sort_unstable();
                b.sort_unstable();
                assert_eq!(a, b, "{}", x.key);
            }
            if let Least(least) = x.order {
                assert!(def.choices.iter().any(|c| c.text == least), "{}", x.key);
            }
            if matches!(x.order, Rising | Falling | Above(_)) {
                for c in def.choices {
                    assert!(number(c.text).is_some(), "{}: {}", x.key, c.text);
                }
            }
        }
    }

    /// Every option of the first page has a line, or is not one of graphics; an untested one needs none.
    #[test]
    fn no_graphics_option_is_forgotten() {
        const NOT_GRAPHICS: [&str; 6] = ["language", "borderless", "first_person", "darner_mouse", "shader_notice", "sync_interval"];
        for s in SETTINGS.iter().filter(|s| s.page == Page::Picture) {
            assert_ne!(of(s.key, false).is_some(), NOT_GRAPHICS.contains(&s.key), "{}", s.key);
        }
    }

    #[test]
    fn a_card_that_traces_rays_has_its_own_lines() {
        for (key, plain, traced) in [("lighting", Low, Medium), ("global_illumination_quality", Medium, Unmeasured), ("reflection_quality", Low, Unmeasured), ("upscaler", Medium, Medium)] {
            assert_eq!((of(key, false).unwrap().weight, of(key, true).unwrap().weight), (plain, traced), "{key}");
        }
        assert!(TRACED.iter().all(|x| IMPACTS.iter().any(|y| y.key == x.key)));
    }

    #[test]
    fn the_faster_end_is_the_right_one() {
        use Ordering::*;
        let cmp = |key: &str, a, b| of(key, false).unwrap().compare(a, b);
        assert_eq!(cmp("resolution", "1280x720", "1920x1080"), Some(Less));
        assert_eq!(cmp("upscaler_mode", "native", "performance"), Some(Greater));
        assert_eq!(cmp("scaling_mode", "1/2", "2/3"), Some(Less));
        assert_eq!(cmp("draw_scale", "90%", "100%"), Some(Less));
        assert_eq!(cmp("texture_detail", "1 level down", "full"), Some(Less));
        assert_eq!(cmp("lighting", "simple", "normal"), Some(Less));
        assert_eq!(cmp("small_cull_threshold", "4", "1"), Some(Less));
        assert_eq!(cmp("upscaler_sharpening", "0.4", "off"), Some(Equal));
        assert_eq!(cmp("upscaler_sharpening", "1.5", "off"), Some(Greater));
        assert_eq!(cmp("frame_generation", "auto 30", "off"), Some(Greater));
        assert_eq!(cmp("frame_generation", "auto 30", "2x"), Option::None);
        assert_eq!(cmp("taa", "1", "0"), Option::None);
        assert_eq!(cmp("resolution", "800x600", "1920x1080"), Option::None);
    }
}
