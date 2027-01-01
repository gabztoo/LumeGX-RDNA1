//! The quality profiles of the Quality page, and the "recommend for this PC" rules.
//!
//! A profile is a name, a tooltip (both text keys) and the launcher settings it sets, which are in
//! `data/presets.json` with what a card's memory takes off them (the file is told of in [`crate::shared`]). Nothing outside its keys is touched,
//! so frame generation, language, paths, key bindings and every other personal choice stay.
//!
//! Two values depend on the PC, so a row names them by a token that [`resolve`] turns into
//! a value for the host:
//! - `upscaler`: `@<mode>` is that mode of the upscaler available here (DLSS on an NVIDIA card
//!   that has it, or the family already chosen if it still runs; else FSR; else XeSS); with no
//!   upscaler at all the upscaler lines are left out;
//! - `texture_detail`: never fuller than the card's memory allows (a level down under 9 GB,
//!   two under 7 GB, one when unknown).
//!
//! Some cards have values of their own in a profile, the backend, the console and the output among them (the file's `cards`:
//! RX 5000). What this PC takes off every profile is [`limits`], one rule with its numbers in one table: a
//! profile applied and the values shown beforehand both come from [`resolve`]. Which one fits a PC
//! best is [`best_fit`], by the ratings of its parts ([`crate::ratings`]).
//!
//! A profile is not made light by emptying the world. On a card of 8 GB or more neither a profile nor
//! a limit goes below 85% of the draw distance, the people or the cars (`WORLD_FLOOR`, held by a test).
//!
//! A profile is how fast the game runs. How it looks is the console, a choice of its own that no
//! profile touches but on the cards above: Series S, Series X, or [`PS5_PRO`], a Series X with the PS5 Pro graphics
//! preset the title has in its files. Its lamps' shadows are held at the Series X's
//! ([`PS5_PRO_HELD`]), and on a card without ray queries its other ray-traced options too: they
//! go to the title's `settings.ini` and are recorded in the launcher key `title_options`
//! (`key=value;...`), so that leaving that console takes back exactly those (the value `default`)
//! and no other key of the file.
//!
//! For players and maintainers: `docs/launcher-profiles.md`.

use crate::play;
use crate::ratings::{self, Preset, Rating};
use crate::settings::Settings;

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Id {
    Optimized,
    Balanced,
    High,
}

pub struct Profile {
    pub id: Id,
    /// Text keys: the button's label and its tooltip.
    pub name: &'static str,
    pub tip: &'static str,
    /// The icon of the button (Segoe MDL2).
    pub glyph: &'static str,
    pub values: &'static [(&'static str, &'static str)],
}

/// The copy built in of the profiles' values and the cards' limits ([`crate::shared`] says which copy is used).
#[cfg(test)]
const FILE: &str = include_str!("../data/presets.json");

/// Settings by their names, in the order the file has them.
struct Values(Vec<(String, String)>);
impl Values {
    /// Kept for as long as the launcher runs: the file is read once.
    fn kept(self) -> &'static [(&'static str, &'static str)] {
        self.0.into_iter().map(|(k, v)| (&*k.leak(), &*v.leak())).collect::<Vec<_>>().leak()
    }
}
impl<'de> serde::Deserialize<'de> for Values {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Pairs;
        impl<'de> serde::de::Visitor<'de> for Pairs {
            type Value = Values;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("settings and their values")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Values, A::Error> {
                let mut all = vec![];
                while let Some(pair) = map.next_entry()? {
                    all.push(pair);
                }
                Ok(Values(all))
            }
        }
        from.deserialize_map(Pairs)
    }
}
#[derive(serde::Deserialize)]
struct Presets {
    optimized: Values,
    balanced: Values,
    high_quality: Values,
}
impl Presets {
    /// As [`Id`] has them.
    fn each(&self) -> [&Values; 3] {
        [&self.optimized, &self.balanced, &self.high_quality]
    }
}
#[derive(serde::Deserialize)]
struct CardLimit {
    under_vram_gb: f64,
    textures: String,
    set: Option<Values>,
}
/// What some cards have in place of the presets' values.
#[derive(serde::Deserialize)]
struct CardRow {
    /// In capitals: one of them is in the card's name.
    names: Vec<String>,
    from_vram_gb: f64,
    #[serde(flatten)]
    presets: Presets,
}
#[derive(serde::Deserialize)]
struct File {
    format: u32,
    revision: u32,
    presets: Presets,
    #[serde(default)]
    cards: Vec<CardRow>,
    card_limits: Vec<CardLimit>,
}

/// The settings every profile sets.
const SETS: [&str; 11] = [
    "upscaler", "fsr_version", "sharpening", "frame_rate", "texture_detail", "stream_budget", "world_lod", "draw_scale", "crowd_density", "traffic_density", "simple_light",
];

/// The settings a profile can have, which are those a config of the player's has (`configs::KEYS`), with their
/// values as the top of the file lists them: `15 to 60` is any of a range. The others (folders, keys, language,
/// what is sent, the command line) are the player's own, and no file can set them.
#[rustfmt::skip]
const OPTIONS: &[(&str, &str)] = &[
    ("graphics_api", "directx | vulkan"),
    ("frame_rate", "30 | 40 | 60"),
    ("real_frame_cap", "off | 15 to 60"),
    ("upscaler", "@native | @quality | @balanced | @performance | @ultra performance | @33% to @100%"),
    ("frame_generation", "off | fsr 2x | fsr auto 30 | fsr auto 40 | fsr auto 60 | mvfg auto 30 | mvfg auto 40 | mvfg auto 60 | mvfg 1.1x to 4x | dlss 2x | dlss 3x | dlss 4x | xess 2x | xess 3x | xess 4x | helixsr 2x"),
    ("sharpening", "default | off | 0.1 | 0.2 | 0.3 | 0.4 | 0.5 | 0.6 | 0.7 | 0.8 | 0.9 | 1 | 1.25 | 1.5 | 1.75 | 2"),
    ("fsr_version", "newest | 3.1"),
    ("dlss_model", "e | k"),
    ("draw_scale", "keep | 20% | 30% | 40% | 50% | 60% | 70% | 80% | 90% | 100% | 125% | 150%"),
    ("crowd_density", "keep | 0% | 10% | 25% | 40% | 50% | 65% | 75% | 85% | 100% | 125% | 150%"),
    ("traffic_density", "keep | 0% | 10% | 25% | 40% | 50% | 65% | 75% | 85% | 100% | 125% | 150%"),
    ("simple_light", "auto | on | never"),
    ("world_lod", "keep | default | 0.5"),
    ("texture_detail", "full | 1 level down | 2 levels down"),
    ("stream_budget", "auto | default | 3500 | 3000 | 2500 | 2000"),
    ("console", "series-s | series-x | ps5-pro"),
    ("resolution", "default | 3840x2160 | 2560x1440 | 1920x1080 | 1664x936 | 1280x720"),
    ("window_mode", "borderless | fullscreen | windowed"),
    ("exposure", "-2 | -1.5 | -1 | -0.75 | -0.5 | -0.25 | 0 | 0.25 | 0.5 | 0.75 | 1 | 1.5 | 2"),
    ("pipelines_at_menu", "on | off"),
    ("pipeline_wait", "auto | never | 4 | 8 | 16"),
    ("shader_notice", "off | needed | always"),
    ("recording_threads", "auto | 5 | 6 | 7 | 8"),
    ("async_compute", "on | off"),
    ("cpu_reuse", "on | off"),
    ("mesh_defer", "on | off"),
];

/// Whether `value` is one the setting `key` can have from the file.
fn can_be(key: &str, value: &str) -> bool {
    let Some((_, values)) = OPTIONS.iter().find(|(k, _)| *k == key) else { return false };
    values.split(" | ").any(|v| v == value && !v.contains(" to "))
        || match key {
            "real_frame_cap" => play::REAL_CAPS.into_iter().any(|n| n.to_string() == value),
            "upscaler" => value.strip_prefix('@').and_then(mode_percent).is_some_and(|n| *value == format!("@{n}%")),
            "frame_generation" => value.strip_prefix("mvfg ").is_some_and(|rate| play::fg_tenths(rate).is_some()),
            _ => false,
        }
}

/// The whole file, or nothing of it: one from elsewhere sets nothing that is not in [`OPTIONS`], and to nothing it cannot be.
fn parse(text: &str) -> Option<File> {
    let file: File = serde_json::from_str(&crate::shared::data_of(text)).ok()?;
    let fine = |v: &Values| v.0.iter().enumerate().all(|(i, (k, value))| can_be(k, value) && !v.0[..i].iter().any(|(other, _)| other == k));
    let whole = |v: &Values| fine(v) && SETS.iter().all(|set| v.0.iter().any(|(k, _)| k == set));
    let presets = file.presets.each().into_iter().all(whole);
    let keys = |v: &Values| v.0.iter().map(|(k, _)| k.clone()).collect::<std::collections::BTreeSet<_>>();
    // (What one preset alone had of a console or a backend would stay when the player goes on to another.)
    let apart = |v: &Values| keys(v).into_iter().filter(|k| !SETS.contains(&k.as_str())).collect::<Vec<_>>();
    let cards = file.cards.iter().all(|c| {
        let each = c.presets.each();
        !c.names.is_empty() && c.names.iter().all(|n| !n.is_empty() && *n == n.to_uppercase()) && c.from_vram_gb > 0. && each.iter().all(|v| fine(v) && apart(v) == apart(each[0]))
    });
    let limits = file.card_limits.iter().all(|l| l.under_vram_gb > 0. && can_be("texture_detail", &l.textures) && l.set.as_ref().is_none_or(fine));
    let sorted = file.card_limits.windows(2).all(|w| w[0].under_vram_gb < w[1].under_vram_gb);
    (file.format == 1 && presets && cards && limits && sorted).then_some(file)
}

/// The number of a copy of the file, if this launcher can go by it.
pub fn revision_of(text: &str) -> Option<u32> {
    parse(text).map(|f| f.revision)
}

/// A [`CardRow`], its presets as [`Id`] has them.
struct Card {
    names: Vec<String>,
    from_gb: f64,
    values: [&'static [(&'static str, &'static str)]; 3],
}

/// The file's parts as the rest of the launcher takes them.
static READ: std::sync::LazyLock<(Vec<Profile>, Vec<CardTier>, Vec<Card>)> = std::sync::LazyLock::new(|| {
    let File { presets, cards, card_limits, .. } = parse(&crate::shared::PRESETS.text()).expect("the copy built in is tested");
    let profile = |id, name, tip, glyph, values: Values| Profile { id, name, tip, glyph, values: values.kept() };
    let profiles = vec![
        profile(Id::Optimized, "prof_optimized", "prof_optimized_tip", "\u{e945}", presets.optimized),
        profile(Id::Balanced, "prof_balanced", "prof_balanced_tip", "\u{e9d9}", presets.balanced),
        profile(Id::High, "prof_high", "prof_high_tip", "\u{e735}", presets.high_quality),
    ];
    let tier = |l: CardLimit| CardTier { under_gb: l.under_vram_gb, textures: texture_rank(&l.textures), held: l.set.map_or(&[], Values::kept) };
    // (The last fits any card.)
    let tiers = card_limits.into_iter().map(tier).chain([CardTier { under_gb: f64::INFINITY, textures: 0, held: &[] }]).collect();
    let card = |c: CardRow| Card { names: c.names, from_gb: c.from_vram_gb, values: [c.presets.optimized, c.presets.balanced, c.presets.high_quality].map(Values::kept) };
    (profiles, tiers, cards.into_iter().map(card).collect())
});

/// The profiles, the lightest first.
pub fn all() -> &'static [Profile] {
    &READ.0
}
/// The limits by the card's memory, the smallest first.
fn card_tiers() -> &'static [CardTier] {
    &READ.1
}

/// What `id` has of its own for this PC's card; nothing for most, and where the card's memory is not known.
fn for_card(pc: &Pc, id: Id) -> &'static [(&'static str, &'static str)] {
    let name = pc.gpu.to_uppercase();
    let fits = |c: &&Card| knows_memory(pc) && pc.vram_gb >= c.from_gb && c.names.iter().any(|n| name.contains(n.as_str()));
    READ.2.iter().find(fits).map_or(&[], |c| c.values[id as usize])
}

/// The output `resolution` and the upscaler's `mode` on a screen of `lines`: where it has fewer, the largest output that
/// fits it, and the percentage that draws as many lines as before.
fn on_screen(resolution: &'static str, mode: &str, lines: u32) -> (&'static str, String) {
    let tall = |r: &str| r.split_once('x').and_then(|(_, h)| h.parse::<u32>().ok());
    let kept = (resolution, mode.to_owned());
    let (Some(out), Some(percent)) = (tall(resolution), mode_percent(mode)) else { return kept };
    if lines == 0 || out <= lines {
        return kept;
    }
    let sizes = OPTIONS.iter().find(|(k, _)| *k == "resolution").map_or("", |(_, v)| v).split(" | ");
    let Some((less, fits)) = sizes.filter_map(|r| Some((r, tall(r)?))).find(|(_, h)| *h <= lines) else { return kept };
    (less, mode_at((percent * out).div_ceil(fits).min(100)))
}

/// The console value for the title's own PS5 Pro graphics (`larp.exe run --console ps5-pro`).
pub const PS5_PRO: &str = "ps5-pro";
/// What of that preset is held at the Series X's values on every card: the lamps' ray-traced
/// shadows. No Xbox runs them, and this executable's are unfinished (their denoiser sums nine
/// samples without dividing, and the lighting reads its packed result as a plain one: bands and
/// blocks), so the lamps keep their shadow maps, at the quality the Series X gives them.
pub const PS5_PRO_HELD: &[(&str, &str)] = &[("rt_local_shadows", "low"), ("local_shadow_quality", "high")];
/// What else it sets above the Series X's that needs ray queries, at the Series X's values: for a
/// card without them, where those shadows would be missing.
pub const PS5_PRO_NO_RT: &[(&str, &str)] = &[
    ("bvh_quality", "high"),
    ("rt_directional_shadows", "low"),
    ("rt_lod_light_shadows", "off"),
];

pub fn profile(id: Id) -> &'static Profile {
    all().iter().find(|p| p.id == id).expect("every id has a row")
}

/// What the PC can run, as far as a profile cares.
#[derive(Clone, Copy, Debug, Default)]
pub struct Host {
    /// An NVIDIA card is in the PC.
    pub nvidia: bool,
    /// DLSS can run (NVIDIA's DLL, or HelixSR's), FSR's DLLs are there, XeSS's runtime is there.
    pub dlss: bool,
    pub fsr: bool,
    pub xess: bool,
    /// The card's memory in GB; 0 when not known. (The limits read [`Pc`]'s.)
    pub vram_gb: f64,
    /// The card has ray queries (by its name: NVIDIA RTX, AMD RX 6000 and later, Intel Arc B).
    pub rt: bool,
}

/// The upscalers' modes, the lightest last. The layer runs each with DLSS, FSR and XeSS.
pub const MODES: [&str; 5] = ["native", "quality", "balanced", "performance", "ultra performance"];

/// The modes' render sizes in percent of each side, as the slider under the list has them.
pub const MODE_PERCENTS: [u32; 5] = [100, 67, 58, 50, 33];

/// The render sizes there are, in percent.
pub const PERCENTS: std::ops::RangeInclusive<u32> = 33..=100;

/// The percentage of an upscaler's mode: one of [`MODES`], or its own as text (`62%`).
pub fn mode_percent(mode: &str) -> Option<u32> {
    match MODES.iter().position(|m| *m == mode) {
        Some(i) => Some(MODE_PERCENTS[i]),
        None => mode.strip_suffix('%')?.parse().ok().filter(|n| PERCENTS.contains(n)),
    }
}

/// The picture the game puts out: the resolution chosen, else its own as the console it runs as.
pub fn output_size(s: &Settings) -> (u32, u32) {
    let own = if s.get("console") == "series-s" { (1920, 1080) } else { (3840, 2160) };
    s.get("resolution").split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))).unwrap_or(own)
}

/// What an upscaler's choice (`fsr balanced`) draws for a picture of `out`, each side to the nearest 16 lines as
/// LumeGX rounds it (`dlss::render_size` of larp-gpu). The game's own upscaler takes two thirds.
pub fn drawn_size(upscaler: &str, out: (u32, u32)) -> Option<(u32, u32)> {
    let percent = if upscaler == "game taa" { 67 } else { mode_percent(upscaler.split_once(' ')?.1)? };
    // (Two of the modes are thirds.)
    let part = match percent {
        67 => 2. / 3.,
        33 => 1. / 3.,
        n => f64::from(n) / 100.,
    };
    let side = |out: u32| ((f64::from(out) * part / 16. + 0.5).floor() as u32).min(out / 16).max(1) * 16;
    Some((side(out.0), side(out.1)))
}

/// The mode of a percentage as it is saved: by its name where it is one of [`MODES`] (quality is two thirds, not 67%).
pub fn mode_at(percent: u32) -> String {
    MODE_PERCENTS.iter().position(|n| *n == percent).map_or_else(|| format!("{percent}%"), |i| MODES[i].to_owned())
}

/// The mode one lighter, of a percentage the next mode under it; none below performance. Ultra performance draws a third of each side:
/// only a card that needs it is given it (the file's `card_limits`), and never by a step down.
fn step_lighter(mode: &str) -> Option<&'static str> {
    let now = mode_percent(mode)?;
    MODES[..4].iter().zip(MODE_PERCENTS).find(|(_, n)| *n < now).map(|(m, _)| *m)
}

fn family_of(upscaler: &str) -> Option<&'static str> {
    ["dlss", "fsr", "xess"].into_iter().find(|f| upscaler.strip_prefix(f).is_some_and(|r| r.starts_with(' ')))
}

/// The upscaler's next lighter mode (`fsr quality` -> `fsr balanced`); none below performance, and
/// none for the game's own.
pub fn lighter_mode(upscaler: &str) -> Option<String> {
    let (family, mode) = upscaler.split_once(' ')?;
    family_of(upscaler)?;
    let next = step_lighter(mode)?;
    Some(format!("{family} {next}"))
}

fn runs(host: &Host, family: &str) -> bool {
    match family {
        "dlss" => host.dlss,
        "fsr" => host.fsr,
        "xess" => host.xess,
        _ => false,
    }
}

/// The upscaler family a profile uses on this host: DLSS on an NVIDIA card that has it, else
/// the one chosen now if it still runs (a HelixSR DLSS on a Radeon stays), else FSR, else what
/// is left.
pub fn family(s: &Settings, host: &Host) -> Option<&'static str> {
    if host.nvidia && host.dlss {
        return Some("dlss");
    }
    if let Some(f) = family_of(s.get("upscaler")).filter(|f| runs(host, f)) {
        return Some(f);
    }
    ["fsr", "dlss", "xess"].into_iter().find(|f| runs(host, f))
}

pub fn texture_rank(v: &str) -> u8 {
    match v {
        "1 level down" => 1,
        "2 levels down" => 2,
        _ => 0,
    }
}

/// Below this a card is a small one: textures two levels down, also in what a new install starts with
/// (`play::fresh`).
pub const SMALL_CARD_GB: f64 = 7.0;
/// Below this it has less memory than the game needs.
pub const TINY_CARD_GB: f64 = 5.0;
/// What a card of less than `under_gb` holds a profile to.
struct CardTier {
    under_gb: f64,
    /// The least taken off the textures, in levels.
    textures: u8,
    /// Values set over every profile's.
    held: &'static [(&'static str, &'static str)],
}

/// The least of the draw distance, the people and the cars, in percent, on a card of 8 GB or more: held
/// by a test, for the profiles and the limits alike.
#[cfg(test)]
const WORLD_FLOOR: u32 = 85;

/// A card whose memory is not known is taken as one of 8 GB: smaller textures are safe on a bigger
/// card, and full ones are not on a smaller.
const UNKNOWN_CARD_GB: f64 = 8.0;
/// From this many lines on the upscaler is a mode lighter.
const TALL_SCREEN: u32 = 2160;

/// What this PC takes off every profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The least taken off the textures, in levels.
    pub textures: u8,
    /// The upscaler one mode lighter, no lighter than performance.
    pub lighter_upscaler: bool,
    /// Values set over the profile's; an upscaler as `@<mode>`.
    pub held: &'static [(&'static str, &'static str)],
}

/// The one rule that turns the PC into limits, for every profile. There is
/// none here for the frame rate of cards without mesh shaders: it was taken out until there are
/// safe numbers for it.
pub fn limits(pc: &Pc) -> Limits {
    let gb = if knows_memory(pc) { pc.vram_gb } else { UNKNOWN_CARD_GB };
    let tiers = card_tiers();
    let tier = tiers.iter().find(|t| gb < t.under_gb).unwrap_or(&tiers[tiers.len() - 1]);
    Limits { textures: tier.textures, lighter_upscaler: pc.screen_h >= TALL_SCREEN, held: tier.held }
}

pub fn texture_text(rank: u8) -> &'static str {
    ["full", "1 level down", "2 levels down"][rank.min(2) as usize]
}

/// The values `profile` sets on this PC, in the row's order: its own within [`limits`], then what
/// those hold besides. `s` tells which upscaler family is in use now.
pub fn resolve(p: &Profile, s: &Settings, here: &Here) -> Vec<(&'static str, String)> {
    let family = family(s, &here.host);
    let limits = limits(&here.pc);
    let of = |list: &[(&str, &'static str)], key: &str| list.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
    let held = |key: &str| of(limits.held, key);
    let card = for_card(&here.pc, p.id);
    // The card's own resolution and render size go together, and are for any screen already.
    let sized = of(card, "resolution").zip(of(card, "upscaler").and_then(|u| u.strip_prefix('@'))).map(|(r, mode)| on_screen(r, mode, here.pc.screen_h));
    let mut out = Vec::new();
    for &(key, row) in p.values {
        let value = held(key).or(of(card, key)).unwrap_or(row);
        match key {
            "upscaler" => {
                if let (Some(f), Some((_, mode)), None) = (family, &sized, held(key)) {
                    out.push((key, format!("{f} {mode}")));
                } else if let (Some(f), Some(mode)) = (family, value.strip_prefix('@')) {
                    let lighter = if limits.lighter_upscaler { step_lighter(mode) } else { None };
                    out.push((key, format!("{f} {}", lighter.unwrap_or(mode))));
                }
            }
            // FSR's own version choice; DLSS and XeSS have none of it. HelixSR's FSR 4 stays where it
            // is chosen: "newest" is FSR 3.1 on the cards it is for.
            "fsr_version" => {
                if family == Some("fsr") && !s.get("fsr_version").starts_with("helix") {
                    out.push((key, value.to_owned()));
                }
            }
            "sharpening" => {
                if family.is_some() {
                    out.push((key, value.to_owned()));
                }
            }
            "texture_detail" => out.push((key, texture_text(texture_rank(value).max(limits.textures)).to_owned())),
            _ => out.push((key, value.to_owned())),
        }
    }
    let besides = limits.held.iter().filter(|(k, _)| !p.values.iter().any(|(row, _)| row == k));
    out.extend(besides.map(|&(k, v)| (k, v.to_owned())));
    for &(k, v) in card {
        if !out.iter().any(|(has, _)| *has == k) && !SETS.contains(&k) {
            out.push((k, sized.as_ref().filter(|_| k == "resolution").map_or(v, |(r, _)| *r).to_owned()));
        }
    }
    out
}

/// The title's own options a console sets beside its preset.
pub fn console_title(console: &str, host: &Host) -> Vec<(&'static str, &'static str)> {
    let mut out = Vec::new();
    if console == PS5_PRO {
        out.extend(PS5_PRO_HELD);
        if !host.rt {
            out.extend(PS5_PRO_NO_RT);
        }
    }
    out
}

/// Every title option a console sets (the only keys of `settings.ini` this module ever writes).
pub fn title_keys() -> Vec<&'static str> {
    PS5_PRO_HELD.iter().chain(PS5_PRO_NO_RT).map(|(k, _)| *k).collect()
}

/// `key=value;key=value`, the form of the launcher key `title_options`.
pub fn encode(pairs: &[(&str, &str)]) -> String {
    pairs.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(";")
}

pub fn decode(text: &str) -> Vec<(String, String)> {
    text.split(';').filter_map(|p| p.split_once('=')).map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned())).collect()
}

/// The profile whose values `s` holds on this PC, or `None` (Custom).
pub fn detect(s: &Settings, here: &Here) -> Option<Id> {
    all().iter().find(|p| resolve(p, s, here).iter().all(|(k, v)| s.get(k) == v)).map(|p| p.id)
}

/// Sets the profile's values and nothing else. (The window does so by `App::set_choice`.)
#[cfg(test)]
pub fn apply(s: &mut Settings, id: Id, here: &Here) {
    for (k, v) in resolve(profile(id), s, here) {
        s.set(k, v);
    }
}

/// Sets the console and nothing else; returns the title options the one before had set that this
/// one does not (the caller puts `default` back for them in `settings.ini`).
pub fn set_console(s: &mut Settings, console: &str, host: &Host) -> Vec<String> {
    let new = console_title(console, host);
    let gone = decode(s.get("title_options")).into_iter().map(|(k, _)| k).filter(|k| !new.iter().any(|(n, _)| n == k)).collect();
    s.set("console", console);
    s.set("title_options", encode(&new));
    gone
}

/// The card is known now: PS5 Pro was chosen before it was, or on another card. `None` when its
/// options for ray queries are as this card needs them; nothing else is touched, so an option the
/// player changed since stays theirs.
pub fn settle(s: &mut Settings, host: &Host) -> Option<Vec<String>> {
    if s.get("console") != PS5_PRO {
        return None;
    }
    let is_rt = |k: &str| PS5_PRO_NO_RT.iter().any(|(n, _)| *n == k);
    let have = decode(s.get("title_options"));
    if have.iter().any(|(k, _)| is_rt(k)) != host.rt {
        return None;
    }
    let (gone, mut kept): (Vec<_>, Vec<_>) = have.into_iter().partition(|(k, _)| is_rt(k));
    if !host.rt {
        kept.extend(PS5_PRO_NO_RT.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
    }
    let kept: Vec<(&str, &str)> = kept.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    s.set("title_options", encode(&kept));
    Some(gone.into_iter().map(|(k, _)| k).collect())
}

// ---------------------------------------------------------------------------------------------
// The profile that fits this PC best: by the ratings of its parts, not by a benchmark.

/// What is read of the PC; nothing of it known by default.
#[derive(Clone, Debug, Default)]
pub struct Pc {
    pub gpu: String,
    pub vram_gb: f64,
    pub ram_gb: f64,
    pub cpu: String,
    pub screen_h: u32,
    /// The game does not start on the card ([`crate::system::Hardware::cannot_run`]).
    pub refused: bool,
}

impl Pc {
    pub fn of(hw: &crate::system::Hardware) -> Pc {
        let cpu = hw.cpu_name.clone().unwrap_or_default();
        Pc { gpu: hw.gpu.clone(), vram_gb: hw.vram_gb, ram_gb: hw.ram_gb, cpu, screen_h: hw.screen_h, refused: hw.cannot_run().is_some() }
    }

    /// The card, the processor and the memory; `None`: not rated.
    pub fn ratings(&self) -> [Option<Rating>; 3] {
        let card = if self.refused { None } else { ratings::card(&self.gpu, self.vram_gb) };
        let has_ram = self.ram_gb.is_finite() && self.ram_gb > 0.0;
        [card, ratings::processor(&self.cpu), if has_ram { ratings::memory(sold_gb(self.ram_gb)) } else { None }]
    }
}

/// This PC as the profiles see it: what it is, and what it can run.
#[derive(Clone, Debug, Default)]
pub struct Here {
    pub pc: Pc,
    pub host: Host,
}

/// What decided the profile that fits best.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Card,
    Processor,
    Memory,
    /// The card is not rated, and no other part says a lighter one: the middle.
    UnknownCard,
    /// Every part that is rated is good.
    AllGood,
}

/// The profile that fits this PC best, and what decided it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fit {
    pub profile: Id,
    pub by: By,
}

/// The presets list and PC check share the lowest known rating. An unrated card or one below
/// the VRAM threshold caps the recommendation at Balanced. A lower CPU or RAM rating still applies.
/// Return None until the card is known or when the game cannot start on it.
pub fn best_fit(pc: &Pc) -> Option<Fit> {
    if pc.refused || pc.gpu.trim().is_empty() {
        return None;
    }
    let parts = pc.ratings();
    // (Of two as low, the first is named.)
    let lowest = parts.into_iter().zip([By::Card, By::Processor, By::Memory]).filter_map(|(r, by)| Some((r?, by))).min_by_key(|(r, _)| *r);
    let profile = match ratings::preset(lowest.map(|(r, _)| r)) {
        Preset::Optimized => Id::Optimized,
        Preset::Balanced => Id::Balanced,
        Preset::HighQuality => Id::High,
    };
    Some(match lowest {
        Some((_, by)) if profile == Id::Optimized => Fit { profile, by },
        _ if parts[0].is_none() => Fit { profile: Id::Balanced, by: By::UnknownCard },
        // The RX 5700 XT can rate Good while its 8 GB still limits the recommended preset.
        Some(_) if profile == Id::High && pc.vram_gb < HIGH_CARD_GB => Fit { profile: Id::Balanced, by: By::Card },
        Some((_, by)) if profile == Id::Balanced => Fit { profile, by },
        _ => Fit { profile, by: By::AllGood },
    })
}

/// Match the ratings table's rounding for nominal 10 GB cards reported just below 10 GB.
const HIGH_CARD_GB: f64 = 9.5;
/// The card's memory from which the Series X console is suggested.
const BIG_CARD_GB: f64 = 15.0;

/// RAM in GB as it is sold, the one notion of it for the best fit and the PC check: Windows counts what
/// the hardware keeps for itself out of it (15.9 of 16 GB, and 15 where the processor's graphics keep
/// some). Up to a sixteenth under a usual size is that size.
pub fn sold_gb(ram_gb: f64) -> f64 {
    const SIZES: [f64; 15] = [4., 6., 8., 12., 16., 20., 24., 32., 40., 48., 64., 96., 128., 192., 256.];
    SIZES.into_iter().find(|s| ram_gb <= *s && ram_gb >= s * 15. / 16.).unwrap_or_else(|| ram_gb.round())
}

fn knows_memory(pc: &Pc) -> bool {
    pc.vram_gb.is_finite() && pc.vram_gb > 0.0
}

/// The console to look at beside the profile that fits best, which no profile sets: Series X with High
/// Quality on a card of 15 GB or more, else Series S. PS5 Pro is a look, not a matter of specs: never
/// suggested, and left where it was chosen if the card has the memory. `None` too where the profile sets it for this card.
pub fn advised_console(pc: &Pc, s: &Settings) -> Option<&'static str> {
    let is_big = pc.vram_gb >= BIG_CARD_GB;
    let fit = best_fit(pc)?;
    if for_card(pc, fit.profile).iter().any(|(k, _)| *k == "console") {
        return None;
    }
    (s.get("console") != PS5_PRO || !is_big).then_some(if is_big && fit.profile == Id::High { "series-x" } else { "series-s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(vram: f64) -> Host {
        Host { nvidia: false, dlss: false, fsr: true, xess: false, vram_gb: vram, rt: false }
    }

    /// A PC of which only the card's memory and what runs are known.
    fn at(host: Host) -> Here {
        Here { pc: Pc { vram_gb: host.vram_gb, ..Pc::default() }, host }
    }

    const RYZEN_7000: &str = "AMD Ryzen 7 7800X3D 8-Core Processor";
    const RYZEN_5000: &str = "AMD Ryzen 5 5600X 6-Core Processor";
    const RYZEN_2000: &str = "AMD Ryzen 7 2700X Eight-Core Processor";

    fn pc(gpu: &str, vram: f64, ram: f64, cpu: &str, h: u32) -> Pc {
        Pc { gpu: gpu.into(), vram_gb: vram, ram_gb: ram, cpu: cpu.into(), screen_h: h, refused: false }
    }

    /// A value as it is after [`resolve`]: an upscaler with its family.
    fn allowed(key: &str, value: &str) -> bool {
        match (key, value.split_once(' ')) {
            ("upscaler", Some((f, m))) => ["dlss", "fsr", "xess"].contains(&f) && can_be(key, &format!("@{m}")),
            _ => can_be(key, value),
        }
    }

    /// A profile's description has no number and no setting: those are the file's, and shown beside it.
    #[test]
    fn the_descriptions_hold_whatever_the_file_says() {
        use crate::texts::{Lang, text};
        for p in all() {
            for lang in Lang::ALL {
                let tip = text(lang, p.tip);
                assert!(!tip.is_empty() && tip.chars().count() < 70 && !tip.contains(|c: char| c.is_ascii_digit() || c == '{'), "{lang:?} {}: {tip}", p.name);
            }
        }
    }

    /// A copy from elsewhere cannot set what is the player's, nor anything to what it cannot be.
    #[test]
    fn a_presets_file_is_taken_whole_or_not_at_all() {
        assert!(revision_of(FILE).is_some());
        for (from, to) in [
            ("\"format\": 1", "\"format\": 2"), ("\"@balanced\"", "\"@splendid\""), ("\"draw_scale\": \"90%\"", "\"draw_scale\": \"91%\""),
            ("\"stream_budget\": \"auto\"", "\"game_dir\": \"C:/\""), ("\"stream_budget\": \"auto\"", "\"extra\": \"--x\""), ("\"stream_budget\": \"auto\",", ""),
            ("\"sharpening\": \"0.4\"", "\"fsr_version\": \"3.1\""), ("\"under_vram_gb\": 5", "\"under_vram_gb\": 8"), ("\"frame_generation\": \"off\"", "\"share_logs\": \"on\""),
        ] {
            assert!(FILE.contains(from), "{from}");
            assert!(revision_of(&FILE.replacen(from, to, 1)).is_none(), "{to}");
        }
        assert!(revision_of("").is_none() && revision_of("{}").is_none());
        // Any setting of the list can be added.
        for (key, value) in [("console", "ps5-pro"), ("frame_generation", "mvfg 1.5x"), ("real_frame_cap", "45"), ("exposure", "-0.5"), ("window_mode", "borderless"), ("dlss_model", "k")] {
            let more = FILE.replacen("\"stream_budget\"", &format!("\"{key}\": \"{value}\",\n      \"stream_budget\""), 1);
            assert!(revision_of(&more).is_some(), "{key}");
        }
        for (key, value) in [("upscaler", "@62%"), ("upscaler", "@33%"), ("real_frame_cap", "15"), ("frame_generation", "mvfg 4x")] {
            assert!(can_be(key, value), "{key} {value}");
        }
        for (key, value) in [("upscaler", "@20%"), ("upscaler", "@062%"), ("upscaler", "@33% to @100%"), ("real_frame_cap", "15 to 60"), ("real_frame_cap", "61"), ("frame_generation", "mvfg 5x"), ("extra", ""), ("game_dir", "")] {
            assert!(!can_be(key, value), "{key} {value}");
        }
    }

    /// The list at the file's top is what the launcher takes: every setting a config has, with all its values.
    #[test]
    fn the_top_of_the_file_lists_every_setting_and_value() {
        assert_eq!(OPTIONS.iter().map(|(k, _)| *k).collect::<std::collections::BTreeSet<_>>(), crate::configs::KEYS.iter().copied().collect());
        for (key, values) in OPTIONS {
            let line = format!("#   {key:<18} {values}");
            assert!(FILE.lines().any(|l| l.split("   (").next() == Some(line.as_str())), "{line}");
        }
    }

    #[test]
    fn the_next_lighter_mode_stays_with_its_upscaler() {
        assert_eq!(lighter_mode("fsr native").as_deref(), Some("fsr quality"));
        assert_eq!(lighter_mode("dlss balanced").as_deref(), Some("dlss performance"));
        assert_eq!(lighter_mode("fsr 62%").as_deref(), Some("fsr balanced"));
        assert_eq!(lighter_mode("fsr 51%").as_deref(), Some("fsr performance"));
        for none in ["fsr 49%", "xess performance", "fsr ultra performance", "game taa", "taa native", "off", "", "taa quality"] {
            assert_eq!(lighter_mode(none), None, "{none}");
        }
    }

    /// Everyone can read it, and it is read whole: data and what its words mean, no reasons.
    #[test]
    fn the_presets_file_is_as_the_launcher_reads_it() {
        let said: serde_json::Value = serde_json::from_str(&crate::shared::data_of(FILE)).unwrap();
        let keys: Vec<_> = said.as_object().unwrap().keys().map(String::as_str).collect();
        for key in &keys {
            assert!(["name", "format", "revision", "updated", "presets", "cards", "card_limits"].contains(key), "{key}");
        }
        assert_eq!((keys.len(), said["format"].as_u64()), (7, Some(1)));
        assert_eq!(said["presets"].as_object().unwrap().len(), all().len());
        for card in said["cards"].as_array().unwrap() {
            assert!(card.as_object().unwrap().keys().all(|k| ["names", "from_vram_gb", "optimized", "balanced", "high_quality"].contains(&k.as_str())), "{card}");
        }
        for limit in said["card_limits"].as_array().unwrap() {
            assert!(limit.as_object().unwrap().keys().all(|k| ["under_vram_gb", "textures", "set"].contains(&k.as_str())), "{limit}");
            assert!(allowed("texture_detail", limit["textures"].as_str().unwrap()), "{limit}");
        }
        let tiers = card_tiers();
        assert!(tiers.windows(2).all(|w| w[0].under_gb < w[1].under_gb));
        for (key, value) in tiers.iter().flat_map(|t| t.held) {
            let value = if *key == "upscaler" { value.replace('@', "fsr ") } else { (*value).to_owned() };
            assert!(allowed(key, &value), "{key} = {value}");
        }
    }

    #[test]
    fn every_row_names_known_options_with_valid_values() {
        for p in all() {
            let mut seen = Vec::new();
            for &(key, value) in p.values {
                assert!(crate::settings::DEFAULTS.iter().any(|(k, _)| *k == key), "{key} is not a launcher option");
                assert!(!seen.contains(&key), "{key} twice in {}", p.name);
                seen.push(key);
                let ok = if key == "upscaler" {
                    value.starts_with('@') && MODES.contains(&&value[1..])
                } else {
                    allowed(key, value)
                };
                assert!(ok, "{}: {key} = {value}", p.name);
            }
            // Personal choices are never in a profile.
            for key in ["language", "game_dir", "keyboard", "input", "extra", "share_logs"] {
                assert!(!seen.contains(&key), "{key} must stay the player's");
            }
        }
        // Resolved, on every kind of host, the values are valid too.
        for h in [host(0.0), host(6.0), host(8.0), host(12.0), host(16.0), Host { nvidia: true, dlss: true, ..host(24.0) }] {
            for p in all() {
                for (k, v) in resolve(p, &Settings::default(), &at(h)) {
                    assert!(allowed(k, &v), "{}: {k} = {v}", p.name);
                }
            }
        }
    }

    #[test]
    fn applying_a_profile_is_detected_as_that_profile() {
        for h in [host(0.0), host(6.0), host(8.0), host(16.0), Host { nvidia: true, dlss: true, ..host(12.0) }, Host { fsr: false, ..host(8.0) }] {
            // With no upscaler High Quality is what Balanced is: the launcher goes by the one applied.
            for p in all().iter().filter(|p| h.fsr || p.id != Id::High) {
                let mut s = Settings::default();
                apply(&mut s, p.id, &at(h));
                assert_eq!(detect(&s, &at(h)), Some(p.id), "{} on {h:?}", p.name);
            }
        }
    }

    #[test]
    fn the_profiles_differ_from_each_other() {
        let h = host(16.0);
        let sets: Vec<_> = all().iter().map(|p| resolve(p, &Settings::default(), &at(h))).collect();
        for i in 0..sets.len() {
            for j in i + 1..sets.len() {
                assert_ne!(sets[i], sets[j]);
            }
        }
    }

    #[test]
    fn one_changed_value_is_custom() {
        let h = host(16.0);
        for p in all() {
            let want = resolve(p, &Settings::default(), &at(h));
            for (key, _) in &want {
                let mut s = Settings::default();
                apply(&mut s, p.id, &at(h));
                let other = if s.get(key) == "xx" { "yy" } else { "xx" };
                s.set(key, other);
                assert_eq!(detect(&s, &at(h)), None, "{}: {key}", p.name);
            }
        }
        assert_eq!(detect(&Settings::default(), &at(h)), None, "a new file's defaults are no profile");
    }

    #[test]
    fn unrelated_keys_survive() {
        let h = Host { nvidia: true, dlss: true, ..host(16.0) };
        let mut s = Settings::default();
        let personal = [
            ("frame_generation", "mvfg 2x"), ("language", "pt-BR"), ("game_dir", "D:\\Games\\x"), ("keyboard", "modern"),
            ("resolution", "2560x1440"), ("window_mode", "fullscreen"), ("exposure", "0.5"), ("extra", "LARP_X=1"),
            ("recording_threads", "7"), ("dlss_model", "k"), ("mouse_sens", "1.5"),
        ];
        for (k, v) in personal {
            s.set(k, v);
        }
        let before = s.clone();
        for p in all() {
            apply(&mut s, p.id, &at(h));
            for (k, v) in personal {
                assert_eq!(s.get(k), v, "{} changed {k}", p.name);
            }
        }
        // And only the row's keys changed at all.
        let mut t = before.clone();
        apply(&mut t, Id::Optimized, &at(h));
        let keys: Vec<_> = profile(Id::Optimized).values.iter().map(|v| v.0).collect();
        for (k, _) in crate::settings::DEFAULTS {
            if !keys.contains(k) {
                assert_eq!(t.get(k), before.get(k), "{k}");
            }
        }
    }

    #[test]
    fn the_upscaler_follows_what_the_host_has() {
        let mut s = Settings::default();
        // No upscaler runs: its lines are left alone, the rest is applied.
        let none = Host { fsr: false, ..host(8.0) };
        s.set("upscaler", "game taa");
        apply(&mut s, Id::Optimized, &at(none));
        assert_eq!(s.get("upscaler"), "game taa");
        assert_eq!(s.get("sharpening"), "0.2");
        assert_eq!(s.get("draw_scale"), "90%");
        // FSR where no DLSS; DLSS on an NVIDIA card that has it.
        let mut s = Settings::default();
        apply(&mut s, Id::High, &at(host(8.0)));
        assert_eq!(s.get("upscaler"), "fsr quality");
        let mut s = Settings::default();
        apply(&mut s, Id::High, &at(Host { nvidia: true, dlss: true, ..host(8.0) }));
        assert_eq!(s.get("upscaler"), "dlss quality");
        // A HelixSR DLSS chosen on a Radeon stays DLSS; it is not forced to FSR.
        let mut s = Settings::default();
        s.set("upscaler", "dlss quality");
        apply(&mut s, Id::Balanced, &at(Host { dlss: true, ..host(8.0) }));
        assert_eq!(s.get("upscaler"), "dlss balanced");
        // A DLSS choice with no DLSS here becomes FSR.
        let mut s = Settings::default();
        s.set("upscaler", "dlss quality");
        apply(&mut s, Id::Balanced, &at(host(8.0)));
        assert_eq!(s.get("upscaler"), "fsr balanced");
    }

    #[test]
    fn the_host_limits_textures() {
        for (vram, detail) in [(16.0, "full"), (8.0, "1 level down"), (6.0, "2 levels down"), (0.0, "1 level down")] {
            let mut s = Settings::default();
            apply(&mut s, Id::Balanced, &at(host(vram)));
            assert_eq!(s.get("texture_detail"), detail, "{vram} GB");
        }
    }

    /// The console and the profile are two choices: neither changes the other, in any order.
    #[test]
    fn console_and_profile_do_not_touch_each_other() {
        let h = host(16.0);
        for console in ["series-s", "series-x", PS5_PRO] {
            for p in all() {
                let (mut a, mut b) = (Settings::default(), Settings::default());
                set_console(&mut a, console, &h);
                apply(&mut a, p.id, &at(h));
                apply(&mut b, p.id, &at(h));
                set_console(&mut b, console, &h);
                assert_eq!(a, b, "{} and {console}", p.name);
                assert_eq!((a.get("console"), detect(&a, &at(h))), (console, Some(p.id)));
                assert_eq!(a.get("title_options").is_empty(), console != PS5_PRO);
            }
        }
    }

    #[test]
    fn leaving_ps5_pro_takes_back_what_it_set() {
        // A card with ray queries: only the lamps' shadows are held.
        let mut s = Settings::default();
        assert!(set_console(&mut s, PS5_PRO, &host_rt(16.0)).is_empty());
        assert_eq!(s.get("title_options"), encode(PS5_PRO_HELD));
        assert_eq!(set_console(&mut s, "series-x", &host_rt(16.0)).len(), PS5_PRO_HELD.len());
        // One without: the ray-traced options held, and taken back after.
        assert!(set_console(&mut s, PS5_PRO, &host(16.0)).is_empty());
        assert_eq!(decode(s.get("title_options")).len(), title_keys().len());
        // One the player changed since is theirs (no longer in the record) and stays.
        s.set("title_options", encode(&console_title(PS5_PRO, &host(16.0))[1..]));
        let gone = set_console(&mut s, "series-x", &host(16.0));
        assert_eq!((gone.len(), s.get("title_options")), (title_keys().len() - 1, ""));
        assert!(!gone.contains(&PS5_PRO_HELD[0].0.to_owned()));
        assert!(set_console(&mut s, "series-s", &host(16.0)).is_empty());
    }

    #[test]
    fn the_card_known_later_changes_only_what_hangs_on_it() {
        let (rt, no) = (host_rt(16.0), host(16.0));
        // Chosen before the card was known: its ray-traced options are given back.
        let mut s = Settings::default();
        set_console(&mut s, PS5_PRO, &no);
        assert_eq!(settle(&mut s, &no), None);
        assert_eq!(settle(&mut s, &rt).map(|g| g.len()), Some(PS5_PRO_NO_RT.len()));
        assert_eq!(s.get("title_options"), encode(PS5_PRO_HELD));
        assert_eq!(settle(&mut s, &rt), None);
        // The player took the lamps' shadows over in F10: a later start leaves them.
        s.set("title_options", encode(&PS5_PRO_HELD[1..]));
        assert_eq!(settle(&mut s.clone(), &rt), None);
        // Another card without ray queries: held now, and still not the player's.
        assert_eq!(settle(&mut s, &no), Some(Vec::new()));
        assert!(s.get("title_options").contains("bvh_quality=high") && !s.get("title_options").contains("rt_local_shadows"));
        s.set("console", "series-x");
        assert_eq!(settle(&mut s, &rt), None);
    }

    /// What `id` sets on this PC, with FSR.
    fn values(id: Id, pc: &Pc) -> Vec<(&'static str, String)> {
        resolve(profile(id), &Settings::default(), &Here { pc: pc.clone(), host: host(pc.vram_gb) })
    }

    fn value<'a>(v: &'a [(&'static str, String)], key: &str) -> &'a str {
        v.iter().find(|(k, _)| *k == key).map_or("", |(_, v)| v.as_str())
    }

    /// The title's option table of `larp-game`: (choices as text, when).
    fn title_option(key: &str) -> Option<(Vec<String>, String)> {
        let src = include_str!("../../../crates/larp-game/src/settings.rs");
        let at = src.find(&format!("untested(\"{key}\"")).or_else(|| src.find(&format!("key: \"{key}\",")))?;
        let end = src[at..].find("When::").map(|i| at + i)?;
        let def = &src[at..end];
        let when: String = src[end + 6..].chars().take_while(|c| c.is_alphabetic()).collect();
        let choices = if def.contains("QUALITY") {
            ["low", "medium", "high", "ultra"].map(String::from).to_vec()
        } else if def.contains("SWITCH") {
            ["off", "on"].map(String::from).to_vec()
        } else {
            def.split("c(\"").skip(1).filter_map(|s| s.split('"').next()).map(String::from).collect()
        };
        Some((choices, when))
    }

    #[test]
    fn every_title_option_exists_in_the_title_options_with_a_valid_value() {
        for &(key, value) in PS5_PRO_HELD.iter().chain(PS5_PRO_NO_RT) {
            let (choices, _) = title_option(key).unwrap_or_else(|| panic!("{key} is not an option of larp-game"));
            assert!(choices.iter().any(|c| c == value), "{key} = {value} not in {choices:?}");
        }
    }

    fn host_rt(vram: f64) -> Host {
        Host { rt: true, ..host(vram) }
    }

    #[test]
    fn ray_queries_by_the_card_name() {
        for (name, rt) in [
            ("NVIDIA GeForce RTX 4060", true), ("NVIDIA GeForce GTX 1660", false), ("AMD Radeon RX 9070 XT", true),
            ("AMD Radeon RX 6700 XT", true), ("AMD Radeon RX 5700 XT", false), ("AMD Radeon RX 580", false),
            ("AMD Radeon AI PRO R9700", true), ("Intel(R) Arc(TM) B580 Graphics", true), ("Intel(R) Arc(TM) A770", false), ("?", false),
        ] {
            assert_eq!(crate::system::ray_queries(name), rt, "{name}");
        }
    }

    #[test]
    fn the_texture_floor_at_its_tier_edges() {
        let texture_floor = |vram_gb: f64| limits(&Pc { vram_gb, ..Pc::default() }).textures;
        for unknown in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(texture_floor(unknown), 1);
        }
        // Under 7 GB two levels down, under 9 one, 9 and over full; unknown (0, or a nonsense
        // negative) is taken as a small card, never as a big one.
        for (vram, floor) in [(6.0, 2), (6.99, 2), (7.0, 1), (8.0, 1), (8.99, 1), (9.0, 0), (12.0, 0), (16.0, 0), (0.0, 1), (-1.0, 1)] {
            assert_eq!(texture_floor(vram), floor, "{vram} GB");
        }
        assert_eq!((texture_rank("full"), texture_rank("1 level down"), texture_rank("2 levels down"), texture_rank("banana")), (0, 1, 2, 0));
        assert_eq!((texture_text(0), texture_text(1), texture_text(2), texture_text(9)), ("full", "1 level down", "2 levels down", "2 levels down"));
        // A profile's textures are lowered to the card's floor, never raised past the row:
        // Optimized on a big card keeps its level down, Balanced on a 6 GB card takes two.
        let detail = |id: Id, vram: f64| {
            resolve(profile(id), &Settings::default(), &at(host(vram))).into_iter().find(|(k, _)| *k == "texture_detail").map(|(_, v)| v).unwrap()
        };
        assert_eq!(detail(Id::Optimized, 16.0), "1 level down");
        assert_eq!(detail(Id::Balanced, 6.0), "2 levels down");
        assert_eq!(detail(Id::High, 8.0), "1 level down");
        assert_eq!(detail(Id::Balanced, 9.0), "full");
        assert_eq!(detail(Id::High, 0.0), "1 level down");
    }

    #[test]
    fn the_upscaler_family_is_resolved_in_order() {
        let chosen = |upscaler: &str| {
            let mut s = Settings::default();
            s.set("upscaler", upscaler);
            s
        };
        // DLSS on an NVIDIA card that has it, whatever was chosen before.
        assert_eq!(family(&chosen("fsr quality"), &Host { nvidia: true, dlss: true, ..host(8.0) }), Some("dlss"));
        // An NVIDIA card without DLSS here falls through to what runs.
        assert_eq!(family(&chosen("dlss quality"), &Host { nvidia: true, ..host(8.0) }), Some("fsr"));
        // Else the family already chosen, where it still runs: a HelixSR DLSS on a Radeon, an
        // XeSS beside FSR, FSR beside DLSS — none is switched for another that also runs.
        assert_eq!(family(&chosen("dlss quality"), &Host { dlss: true, ..host(8.0) }), Some("dlss"));
        assert_eq!(family(&chosen("xess quality"), &Host { xess: true, ..host(8.0) }), Some("xess"));
        assert_eq!(family(&chosen("fsr quality"), &Host { dlss: true, xess: true, ..host(8.0) }), Some("fsr"));
        // A choice that cannot run here (or the title's own) takes what is left, FSR first.
        assert_eq!(family(&chosen("dlss quality"), &host(8.0)), Some("fsr"));
        assert_eq!(family(&chosen("game taa"), &Host { fsr: false, dlss: true, xess: true, ..host(8.0) }), Some("dlss"));
        assert_eq!(family(&chosen("game taa"), &Host { fsr: false, xess: true, ..host(8.0) }), Some("xess"));
        assert_eq!(family(&chosen("game taa"), &Host { fsr: false, ..host(8.0) }), None);
        // A malformed choice names no family: no mode, a longer word, capitals.
        for bad in ["fsr", "fsrx balanced", "FSR balanced", "dlss", ""] {
            assert_eq!(family_of(bad), None, "{bad}");
            assert_eq!(family(&chosen(bad), &host(8.0)), Some("fsr"), "{bad}");
        }
        assert_eq!(family_of("xess quality"), Some("xess"));
    }

    #[test]
    fn resolving_without_an_upscaler_leaves_its_lines_out() {
        let none = Host { fsr: false, ..host(8.0) };
        let keys: Vec<&str> = resolve(profile(Id::Optimized), &Settings::default(), &at(none)).iter().map(|(k, _)| *k).collect();
        for key in ["upscaler", "fsr_version", "sharpening"] {
            assert!(!keys.contains(&key), "{key} has nothing to set it on");
        }
        for key in ["texture_detail", "draw_scale", "frame_rate"] {
            assert!(keys.contains(&key), "{key} is still the profile's");
        }
        // FSR's version is FSR's alone: DLSS and XeSS resolutions carry no such line, and a
        // chosen HelixSR FSR 4 is not put back to the row's version.
        for h in [Host { nvidia: true, dlss: true, ..host(8.0) }, Host { fsr: false, xess: true, ..host(8.0) }] {
            let keys: Vec<&str> = resolve(profile(Id::Balanced), &Settings::default(), &at(h)).iter().map(|(k, _)| *k).collect();
            assert!(!keys.contains(&"fsr_version"), "{h:?}");
            assert!(keys.contains(&"sharpening"), "{h:?}");
        }
        let mut s = Settings::default();
        s.set("fsr_version", "helix");
        assert!(!resolve(profile(Id::Balanced), &s, &at(host(8.0))).iter().any(|(k, _)| *k == "fsr_version"));
        apply(&mut s, Id::Balanced, &at(host(8.0)));
        assert_eq!(s.get("fsr_version"), "helix");
    }

    #[test]
    fn title_options_encode_and_decode_whole() {
        assert_eq!(encode(&[]), "");
        assert_eq!(decode(""), Vec::<(String, String)>::new());
        assert_eq!(
            decode("a=1;;b = 2 ; stray ;c=x=y"),
            [("a", "1"), ("b", "2"), ("c", "x=y")].map(|(k, v)| (k.to_owned(), v.to_owned()))
        );
        for pairs in [PS5_PRO_HELD, PS5_PRO_NO_RT] {
            let back: Vec<(String, String)> = pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
            assert_eq!(decode(&encode(pairs)), back);
        }
        // Leaving PS5 Pro for a console nobody named still takes back what it set.
        let mut s = Settings::default();
        set_console(&mut s, PS5_PRO, &host(16.0));
        let gone = set_console(&mut s, "series-z", &host(16.0));
        assert_eq!(gone.len(), title_keys().len());
        assert_eq!((s.get("console"), s.get("title_options")), ("series-z", ""));
        // Settling a console already right for the card changes nothing, either way round.
        let mut s = Settings::default();
        set_console(&mut s, PS5_PRO, &host(16.0));
        assert_eq!(settle(&mut s, &host(16.0)), None);
    }

    #[test]
    fn the_limits_are_the_same_for_every_profile() {
        let on = |vram: f64, h: u32| pc("AMD Radeon RX 6700 XT", vram, 32.0, RYZEN_5000, h);
        let of = |pc: &Pc, key: &str| all().iter().map(|p| value(&values(p.id, pc), key).to_owned()).collect::<Vec<_>>();
        // One mode lighter at 2160 lines, and no lighter than performance.
        assert_eq!(of(&on(12.0, 2160), "upscaler"), ["fsr performance", "fsr performance", "fsr balanced"]);
        assert_eq!(of(&on(12.0, 2159), "upscaler"), ["fsr performance", "fsr balanced", "fsr quality"]);
        assert_eq!(of(&on(8.0, 1440), "texture_detail"), ["1 level down"; 3]);
        assert_eq!(of(&on(6.0, 1440), "texture_detail"), ["2 levels down"; 3]);
        for (key, want) in [
            ("upscaler", "fsr ultra performance"), ("draw_scale", "40%"), ("crowd_density", "25%"), ("traffic_density", "25%"), ("frame_rate", "30"),
            ("frame_generation", "off"), ("texture_detail", "2 levels down"),
        ] {
            assert_eq!(of(&on(4.0, 2160), key), [want; 3], "{key}");
        }
        // Nothing twice, and all of it valid.
        let v = values(Id::Optimized, &on(4.0, 1080));
        assert!(v.iter().all(|(k, v)| allowed(k, v)) && v.iter().enumerate().all(|(i, (k, _))| v[..i].iter().all(|(other, _)| other != k)));
        // By the upscaler that is here; with none its lines are left alone.
        for (h, want) in [
            (Host { nvidia: true, dlss: true, ..host(4.0) }, "dlss ultra performance"),
            (Host { fsr: false, xess: true, ..host(4.0) }, "xess ultra performance"),
            (Host { fsr: false, ..host(4.0) }, ""),
        ] {
            assert_eq!(value(&resolve(profile(Id::Optimized), &Settings::default(), &Here { pc: on(4.0, 1080), host: h }), "upscaler"), want);
        }
    }

    /// The owner's values, on a card with room for them.
    #[test]
    fn the_profiles_set_what_was_agreed() {
        let on = pc("AMD Radeon RX 6700 XT", 12.0, 32.0, RYZEN_5000, 1440);
        for (id, upscaler, textures, draw, people, light, rate) in [
            (Id::Optimized, "fsr performance", "1 level down", "90%", "85%", "on", "60"),
            (Id::Balanced, "fsr balanced", "full", "keep", "keep", "auto", "30"),
            (Id::High, "fsr quality", "full", "keep", "keep", "auto", "30"),
        ] {
            let v = values(id, &on);
            for (key, want) in [
                ("upscaler", upscaler), ("texture_detail", textures), ("draw_scale", draw), ("crowd_density", people), ("traffic_density", people), ("simple_light", light),
                ("frame_rate", rate), ("frame_generation", ""),
            ] {
                assert_eq!(value(&v, key), want, "{id:?} {key}");
            }
        }
    }

    /// RX 5000: the backend, the console and the output with the render size, by the card's memory and the screen.
    #[test]
    fn the_rx_5000_have_presets_of_their_own() {
        let on = |gpu: &str, vram: f64, h: u32| pc(gpu, vram, 32.0, RYZEN_5000, h);
        let (xt, small) = ("AMD Radeon RX 5700 XT", "AMD Radeon RX 5600 XT");
        for (card, id, console, output, upscaler, light, textures, drawn) in [
            (on(xt, 7.98, 1440), Id::Balanced, "series-x", "2560x1440", "fsr 60%", "auto", "1 level down", 864),
            // The same lines drawn on a smaller screen, and nothing lighter on a larger one.
            (on(xt, 7.98, 1080), Id::Balanced, "series-x", "1920x1080", "fsr 80%", "auto", "1 level down", 864),
            (on(xt, 7.98, 2160), Id::Balanced, "series-x", "2560x1440", "fsr 60%", "auto", "1 level down", 864),
            (on(xt, 7.98, 0), Id::Balanced, "series-x", "2560x1440", "fsr 60%", "auto", "1 level down", 864),
            (on(xt, 7.98, 1440), Id::Optimized, "series-s", "1920x1080", "fsr quality", "on", "1 level down", 720),
            (on(small, 5.98, 1080), Id::Optimized, "series-s", "1920x1080", "fsr quality", "on", "2 levels down", 720),
            (on(small, 5.98, 1440), Id::Balanced, "series-s", "1920x1080", "fsr 80%", "auto", "2 levels down", 864),
        ] {
            let v = values(id, &card);
            for (key, want) in [("graphics_api", "vulkan"), ("console", console), ("resolution", output), ("upscaler", upscaler), ("simple_light", light), ("texture_detail", textures)] {
                assert_eq!(value(&v, key), want, "{card:?} {id:?} {key}");
            }
            let (w, h) = output.split_once('x').unwrap();
            assert_eq!(drawn_size(upscaler, (w.parse().unwrap(), h.parse().unwrap())).unwrap().1, drawn, "{card:?} {id:?}");
            let mut s = Settings::default();
            apply(&mut s, id, &Here { pc: card.clone(), host: host(card.vram_gb) });
            assert_eq!(detect(&s, &Here { pc: card.clone(), host: host(card.vram_gb) }), Some(id));
        }
        // Too little memory for Vulkan, not known how much, or another card: the presets as they are for all.
        for card in [on("AMD Radeon RX 5500 XT", 3.98, 1080), on(xt, 0.0, 1080), on("AMD Radeon RX 6700 XT", 11.98, 1440), on("AMD Radeon RX 570 Series", 8.0, 1080)] {
            for p in all() {
                assert!(values(p.id, &card).iter().all(|(k, _)| !["graphics_api", "console", "resolution"].contains(k)), "{card:?}");
            }
        }
    }

    #[test]
    fn a_cards_presets_are_checked_as_the_others() {
        for (from, to) in [
            ("\"graphics_api\": \"vulkan\", ", ""), ("\"@60%\"", "\"@20%\""), ("\"from_vram_gb\": 7", "\"from_vram_gb\": 0"), ("[\"RX 5700\"", "[\"rx 5700\""),
        ] {
            assert!(FILE.contains(from), "{from}");
            assert!(revision_of(&FILE.replacen(from, to, 1)).is_none(), "{to}");
        }
    }

    /// The rule, whatever numbers the tables come to have: from 8 GB on (which Windows counts as a
    /// little less) no profile on any PC, and no limit, takes the world below its floor.
    #[test]
    fn the_world_is_not_emptied_on_a_card_of_8_gb_or_more() {
        let is_fine = |v: &str| v == "keep" || v.strip_suffix('%').and_then(|n| n.parse::<u32>().ok()).is_some_and(|n| n >= WORLD_FLOOR);
        assert!(is_fine("85%") && is_fine("keep") && !is_fine("75%") && !is_fine(""));
        let is_world = |k: &str| matches!(k, "draw_scale" | "crowd_density" | "traffic_density");
        for p in all() {
            assert_eq!(p.values.iter().filter(|(k, v)| is_world(k) && is_fine(v)).count(), 3, "{}", p.name);
        }
        for vram in [7.5, 7.98, 8.0, 8.99, 9.0, 10.0, 11.98, 16.0, 24.0, 32.0] {
            for h in [720, 1080, 1440, 2160, 4320] {
                for gpu in ["AMD Radeon RX 5500 XT", "AMD Radeon RX 5700 XT", "NVIDIA GeForce GTX 1070", "AMD Radeon(TM) Graphics", "?"] {
                    let pc = pc(gpu, vram, 7.9, RYZEN_2000, h);
                    assert!(limits(&pc).held.iter().all(|(k, v)| !is_world(k) || is_fine(v)), "{pc:?}");
                    for p in all() {
                        assert!(values(p.id, &pc).iter().all(|(k, v)| !is_world(k) || is_fine(v)), "{} {pc:?}", p.name);
                    }
                }
            }
        }
    }

    #[test]
    fn the_best_fit_goes_by_the_lowest_rating() {
        let fit = |gpu: &str, vram: f64, ram: f64, cpu: &str| best_fit(&pc(gpu, vram, ram, cpu, 1080)).map(|f| (f.profile, f.by));
        let (rx5700, rx9070) = ("AMD Radeon RX 5700 XT", "AMD Radeon RX 9070 XT");
        for (gpu, vram, ram, cpu, want) in [
            (rx9070, 16.0, 31.9, RYZEN_7000, (Id::High, By::AllGood)),
            (rx9070, 16.0, 31.9, RYZEN_5000, (Id::Balanced, By::Processor)),
            (rx9070, 16.0, 23.8, RYZEN_7000, (Id::Balanced, By::Memory)),
            (rx9070, 16.0, 31.9, RYZEN_2000, (Id::Optimized, By::Processor)),
            // Of parts as low as each other the first is named.
            ("AMD Radeon RX 5700", 7.98, 15.9, RYZEN_5000, (Id::Balanced, By::Card)),
            (rx5700, 7.98, 15.9, RYZEN_5000, (Id::Balanced, By::Processor)),
            // Six cores are no reason of their own.
            (rx5700, 7.98, 15.9, "AMD Ryzen 5 5500", (Id::Optimized, By::Processor)),
            ("AMD Radeon RX 5600 XT", 5.98, 31.9, RYZEN_7000, (Id::Optimized, By::Card)),
            ("AMD Radeon RX 5500 XT", 7.98, 31.9, RYZEN_7000, (Id::Optimized, By::Card)),
            // Another part not known: by those that are.
            (rx5700, 7.98, 0.0, "", (Id::Balanced, By::Card)),
            (rx9070, 16.0, 31.9, "Genuine Intel(R) CPU 0000", (Id::High, By::AllGood)),
            (rx5700, 7.98, 7.9, RYZEN_5000, (Id::Balanced, By::Processor)),
        ] {
            assert_eq!(fit(gpu, vram, ram, cpu), Some(want), "{gpu} {ram} {cpu}");
        }
    }

    #[test]
    fn good_ratings_still_require_enough_vram_for_high_quality() {
        for (gpu, vram, profile, by) in [
            ("AMD Radeon RX 5700 XT", 7.98, Id::Balanced, By::Card),
            ("AMD Radeon RX 6700", 9.98, Id::High, By::AllGood),
        ] {
            let system = pc(gpu, vram, 31.9, RYZEN_7000, 1080);
            assert_eq!(system.ratings(), [Some(Rating::Good); 3], "{gpu}");
            assert_eq!(best_fit(&system), Some(Fit { profile, by }), "{gpu}");
        }
    }

    /// A card that is not known is no weak card: the middle, unless another part is known to be low.
    #[test]
    fn a_card_that_is_not_known_gets_the_middle_profile() {
        for (gpu, vram) in [("NVIDIA GeForce RTX 4090", 24.0), ("AMD Radeon 780M Graphics", 4.0), ("Custom GPU 0405", 4.0), ("AMD Radeon RX 7600", 7.98), ("?", 0.0), ("\u{fffd}\u{fffd}", 8.0)] {
            for (ram, cpu, want) in [
                (31.9, RYZEN_7000, (Id::Balanced, By::UnknownCard)),
                (15.9, RYZEN_5000, (Id::Balanced, By::UnknownCard)),
                (0.0, "", (Id::Balanced, By::UnknownCard)),
                (7.9, "", (Id::Balanced, By::UnknownCard)),
                (31.9, RYZEN_2000, (Id::Optimized, By::Processor)),
            ] {
                assert_eq!(best_fit(&pc(gpu, vram, ram, cpu, 1080)).map(|f| (f.profile, f.by)), Some(want), "{gpu} {ram} {cpu}");
            }
        }
        // Not read yet, or refused: nothing is said to fit.
        assert_eq!(best_fit(&Pc::default()), None);
        assert_eq!(best_fit(&Pc { refused: true, ..pc("AMD Radeon RX 580 Series", 8.0, 31.9, RYZEN_7000, 1080) }), None);
    }

    #[test]
    fn the_console_is_suggested_by_the_cards_memory() {
        let s = |console: &str| {
            let mut s = Settings::default();
            s.set("console", console);
            s
        };
        let big = pc("AMD Radeon RX 9070 XT", 15.92, 31.9, RYZEN_7000, 1440);
        assert_eq!(advised_console(&big, &s("series-s")), Some("series-x"));
        assert_eq!(advised_console(&pc("AMD Radeon RX 7700 XT", 11.98, 31.9, RYZEN_7000, 1440), &s("series-x")), Some("series-s"));
        assert_eq!(advised_console(&big, &s(PS5_PRO)), None, "left alone");
        assert_eq!(advised_console(&pc("AMD Radeon RX 6600 XT", 7.98, 31.9, RYZEN_7000, 1440), &s(PS5_PRO)), Some("series-s"));
        assert_eq!(advised_console(&pc("AMD Radeon RX 5700 XT", 7.98, 31.9, RYZEN_7000, 1440), &s("series-s")), None, "the preset sets it");
        assert_eq!(advised_console(&Pc::default(), &s("series-s")), None);
    }

    /// The sizes LumeGX itself comes to (`size_of_part`'s test in larp-gpu has two of them).
    #[test]
    fn an_upscalers_choice_says_what_it_draws() {
        let mut s = Settings::default();
        s.set("console", "series-s");
        s.set("resolution", "default");
        assert_eq!(output_size(&s), (1920, 1080));
        s.set("console", "series-x");
        assert_eq!(output_size(&s), (3840, 2160));
        s.set("resolution", "2560x1440");
        assert_eq!(output_size(&s), (2560, 1440));
        let hd = (1920, 1080);
        for (choice, size) in [("fsr balanced", (1120, 624)), ("dlss quality", (1280, 720)), ("fsr performance", (960, 544)), ("fsr ultra performance", (640, 368)), ("xess 62%", (1184, 672)), ("game taa", (1280, 720)), ("fsr native", (1920, 1072))] {
            assert_eq!(drawn_size(choice, hd), Some(size), "{choice}");
        }
        assert_eq!(drawn_size("off", hd), None);
    }

    #[test]
    fn the_launcher_steps_are_the_titles_choices() {
        use larp_game::settings::SETTINGS;
        let texts = |key: &str| {
            SETTINGS.iter().find(|s| s.key == key).unwrap_or_else(|| panic!("{key}")).choices.iter().map(|c| c.text).collect::<Vec<_>>()
        };
        assert_eq!(texts("draw_scale"), crate::settings::DRAW_STEPS);
        assert_eq!(texts("crowd_density"), crate::settings::DENSITY_STEPS);
        assert_eq!(texts("traffic_density"), crate::settings::DENSITY_STEPS);
        assert_eq!(texts("texture_detail"), ["full", "1 level down", "2 levels down"]);
        // The launcher's modes are the title's option's, all of them.
        let sizes = SETTINGS.iter().find(|s| s.key == "upscaler_mode").unwrap().choices;
        assert_eq!(sizes.iter().filter(|c| larp_game::settings::is_mode(c)).map(|c| c.text).collect::<Vec<_>>(), MODES);
        // And its percentages the slider's.
        assert_eq!(PERCENTS, larp_game::settings::RENDER_PERCENTS);
        for n in PERCENTS {
            let mode = mode_at(n);
            assert_eq!(mode, sizes[larp_game::settings::render_choice(n).unwrap()].text);
            assert_eq!(mode_percent(&mode), Some(n));
        }
        for none in ["32%", "101%", "62", "62.5%", "custom", ""] {
            assert_eq!(mode_percent(none), None, "{none}");
        }
    }
}
