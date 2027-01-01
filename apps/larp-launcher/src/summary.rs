//! What one session's log says, as a small JSON text ([`NAME`] in an upload's zip, and sent with the question
//! whether the zip is wanted): the run, the card, the settings that are not the default, how fast it ran under
//! each group of settings, the commonest warnings and, of a crash, its kind and place. Worked out in one pass
//! over `play.log`, a line at a time, so that a log is sorted and counted without being opened.
//!
//! Only facts: no path, no user or computer name and nothing the player wrote. A value that could hold one
//! is left out or cut ([`plain`], [`kind`]), and the names of this PC are taken out of the rest ([`Names`]).
//! A fact that is not found is left out and named in `missing`; a summary never fails an upload.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::BufRead;

use serde_json::{Map, Value, json};

/// The summary's name in an upload's zip.
pub const NAME: &str = "summary.json";

/// The most a summary may be: what is asked with it takes no more.
pub const MOST: usize = 8 << 10;

/// The most minutes a log is said to have waited: a year.
const WAITED_MOST: i64 = 525_600;

/// How many lines are read between two looks at `stop` and at the limits.
const LOOK: usize = 4096;

/// The most of a log that is read, and the longest it may take: the summary is then of that much of it
/// (`cut`). A slow disk or a huge log must not make this minutes of work.
const SIZE: u64 = 300 << 20;
const TIME: std::time::Duration = std::time::Duration::from_secs(10);

/// What is known of the session besides its log.
pub struct Given<'a> {
    /// As in `about.txt`.
    pub reason: &'a str,
    pub ended: &'a str,
    /// The system line of `about.txt`: processor, RAM, Windows.
    pub system: &'a str,
    pub preset: &'a str,
    /// The ratings file's version, whether the preset applied last is still as it set things, and the setting of
    /// it that was changed first with the minutes after it was applied ([`crate::support::Presets`]).
    pub preset_ratings: u32,
    pub preset_kept: Option<bool>,
    pub preset_first_change: Option<(&'a str, i64)>,
    /// Whole minutes from the session's end to now; below 0 it is not said.
    pub waited_min: Option<i64>,
    /// More of the PC, each fact by the name it is sent with ([`crate::support::About::pc`]): taken as they are,
    /// but for one that has the name of a fact of the log's.
    pub pc: &'a Map<String, Value>,
    /// The text of the game's `settings.ini` as it is now: for a log that does not say what it was at the start.
    pub settings: &'a str,
    /// The text of `crashes.log`.
    pub crashes: &'a str,
}

/// The game's settings, and the words their choices are made of: `settings.ini` is a text file, and what else is written in
/// it is the player's own and not for a summary.
const SETTINGS: &[&str] = &[
    "language", "resolution", "frame_rate", "real_frame_cap", "upscaler", "upscaler_mode", "upscaler_sharpening",
    "exposure", "borderless", "frame_generation", "frame_generator", "reflex", "antilag2", "managed_loading", "texture_detail", "texture_memory",
    "first_person", "field_of_view", "darner_mouse", "shader_notice", "lighting", "draw_scale", "crowd_density",
    "traffic_density", "scaling_mode", "taa", "motion_blur", "motion_blur_limit", "motion_blur_scale", "vignette",
    "film_grain", "lens_flares", "gamma", "sync_interval", "camera_reprojection", "turning_rate", "small_turns", "late_start", "desired_fps", "directional_shadow_quality", "global_illumination_quality",
    "graphics_quality_preset", "lighting_quality", "local_shadow_quality", "mirror_quality", "particle_quality",
    "reflection_quality", "subsurface_scatter_quality", "tessellation", "texture_quality", "volumetrics_quality",
    "water_quality", "async_compute_enabled", "alpha_transmission", "bvh_quality", "damage_models_enabled", "decal_quality",
    "decoration_resolution_shift", "deepsurface_quality", "directional_screen_space_shadow_quality", "fur_display_quality",
    "grass_lod", "hair_gpu_memory_budget", "hair_simulation_quality", "lod_scale", "tex_lod_scale_global", "tex_lod_scale_mat_high",
    "tex_lod_scale_mat_med", "tex_lod_scale_mat_low", "tex_lod_scale_buildings", "tex_lod_scale_objects", "tex_lod_scale_hd",
    "tex_lod_scale_orphan_hd", "tex_lod_scale_lod", "tex_lod_scale_slod1", "tex_lod_scale_slod2", "tex_lod_scale_slod3",
    "tex_lod_scale_slod4", "small_cull_threshold", "max_tex_upgrades_per_frame", "texture_streaming_quality", "lens_flares_screen_res_div_exponent",
    "ped_max_texture_quality", "ped_prop_max_texture_quality", "pom_quality", "rt_directional_shadows", "rt_local_shadows",
    "rt_lod_light_shadows", "rt_dynamic_shadows", "shadow_alpha_shadow_quality", "shadow_alpha_tinted_shadows", "shadow_grass_shadows",
    "shadow_long_shadows", "shadow_particle_shadows", "shadow_soft_shadows", "sharpen_intensity", "ssro_sample_count",
    "transfer_queues_enabled", "tree_quality", "tree_tessellation_enabled", "imposter_quality", "vehicle_lod_bias",
    "vehicle_max_texture_quality", "vehicle_hd_count", "volumetrics_lighting_quality", "volumetrics_raymarch_resolution_unclamped",
    "water_lighting_quality", "water_reflection_res_x", "water_reflection_res_y", "water_reflection_ssr", "water_simulation_quality",
    "water_surface_wave_sim_quality", "water_tessellation_quality", "weapon_max_texture_quality", "world_height_shadow_quality",
    "map_msaa", "vrs_enabled", "timecycle_quality", "manual_mip_bias",
];
const WORDS: &[&str] = &[
    "MB", "always", "auto", "balanced", "boost", "de", "dlss", "down", "en", "es", "fr", "fsr", "full", "helixsr",
    "high", "level", "levels", "low", "medium", "mvfg", "native", "needed", "normal", "off", "on", "performance",
    "pl", "pt-BR", "quality", "simple", "taa", "tr", "ultra", "xess", "zh-CN", "zh-TW",
];

/// `key` where it is a setting of the game's.
fn setting(key: &str) -> Option<String> {
    let key = key.trim().to_ascii_lowercase();
    SETTINGS.contains(&key.as_str()).then_some(key)
}

/// A setting's value where it can be one of its choices (known words, numbers and sizes), else `other`.
fn choice(value: &str) -> String {
    let number = |w: &str| w.len() <= 12 && w.bytes().any(|b| b.is_ascii_digit()) && w.bytes().all(|b| b.is_ascii_digit() || b"+-./x%".contains(&b));
    let value = value.trim();
    let known = value.split(' ').count() <= 4 && value.split(' ').all(|w| number(w) || WORDS.iter().any(|known| known.eq_ignore_ascii_case(w)));
    if known { value.to_owned() } else { "other".to_owned() }
}

/// The settings of a `settings.ini` that are not the default, each one of its choices or `other`.
fn settings_said(text: &str) -> Map<String, Value> {
    text.lines()
        .filter(|l| !l.trim_start().starts_with([';', '#', '[']))
        .filter_map(|l| l.split_once('='))
        .filter_map(|(key, value)| Some((setting(key)?, value.split([';', '#']).next().unwrap_or_default().trim())))
        .filter(|(_, value)| !value.is_empty() && *value != "default")
        .map(|(key, value)| (key, choice(value).into()))
        .collect()
}

/// The head of `play.log` says with what the game was started: by the time a log is sent, F10 or the player may have
/// changed it.
const SETTINGS_AT: &str = "launcher       settings at the start: ";
const PRESET_AT: &str = "launcher       preset at the start: ";

/// Both lines, of what `settings.ini` holds now (`settings`) and the presets, where the caller knows of them.
pub fn at_the_start(settings: &str, presets: Option<&crate::support::Presets>, names: &Names) -> String {
    let all: Vec<String> = settings_said(settings).iter().map(|(key, value)| format!("{key}={}", value.as_str().unwrap_or_default())).collect();
    let mut preset = vec![presets.map_or("not known", |p| p.in_use).to_owned(), format!("ratings {}", crate::ratings::revision())];
    if let Some(p) = presets {
        preset.extend(p.kept.map(|kept| format!("kept {}", if kept { "yes" } else { "no" })));
        preset.extend(p.first_change.as_ref().and_then(|(key, minutes)| Some(format!("first change {} after {} min", plain(key)?, minutes.max(&0)))));
    }
    names.strip(&format!("{SETTINGS_AT}{}\n{PRESET_AT}{}", if all.is_empty() { "none".to_owned() } else { all.join("; ") }, preset.join(", ")))
}

/// The settings that line has.
fn settings_from(said: &str) -> Map<String, Value> {
    said.split("; ").filter_map(|one| one.split_once('=')).filter_map(|(key, value)| Some((setting(key)?, choice(value).into()))).collect()
}

/// The preset at the start, as its line has it.
#[derive(Default)]
struct PresetThen {
    in_use: Option<String>,
    ratings: Option<u32>,
    kept: Option<bool>,
    first_change: Option<(String, i64)>,
}

impl PresetThen {
    fn read(said: &str) -> PresetThen {
        let mut parts = said.trim_end().split(", ");
        let mut then = PresetThen { in_use: parts.next().filter(|p| *p != "not known").and_then(plain), ..PresetThen::default() };
        for part in parts {
            if let Some(n) = part.strip_prefix("ratings ") {
                then.ratings = n.parse().ok();
            } else if let Some(kept) = part.strip_prefix("kept ") {
                then.kept = Some(kept == "yes");
            } else if let Some((key, minutes)) = part.strip_prefix("first change ").and_then(|rest| rest.split_once(" after ")) {
                then.first_change = plain(key).zip(number(minutes).map(|n| n as i64));
            }
        }
        then
    }
}

/// The names of this PC that no summary may hold: the Windows user, the profile folder and the computer.
pub struct Names(Vec<(String, &'static str)>);

impl Names {
    pub fn of_this_pc() -> Names {
        let profile = std::env::var("USERPROFILE").ok().and_then(|p| std::path::Path::new(&p).file_name().map(|n| n.to_string_lossy().into_owned()));
        Names::of(&[(std::env::var("USERNAME").ok(), "<user>"), (profile, "<user>"), (std::env::var("COMPUTERNAME").ok(), "<computer>")])
    }

    /// (One letter is no name to tell by.)
    fn of(names: &[(Option<String>, &'static str)]) -> Names {
        let mut found: Vec<(String, &'static str)> = names.iter().filter_map(|(n, instead)| Some((n.clone()?.to_lowercase(), *instead))).filter(|(n, _)| n.chars().count() >= 2).collect();
        found.sort_by_key(|(n, _)| std::cmp::Reverse(n.len()));
        found.dedup();
        Names(found)
    }

    /// `text` without those names, in any case, where one stands as a word of its own.
    fn strip(&self, text: &str) -> String {
        let same = |a: &char, b: &char| a.to_lowercase().eq(b.to_lowercase());
        let word = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric() || *c == '_');
        let mut out = text.to_owned();
        for (name, instead) in &self.0 {
            let (chars, name): (Vec<char>, Vec<char>) = (out.chars().collect(), name.chars().collect());
            let (mut done, mut i) = (String::new(), 0);
            while i < chars.len() {
                let here = chars.len() - i >= name.len() && name.iter().zip(&chars[i..]).all(|(a, b)| same(a, b));
                if here && !word(i.checked_sub(1).and_then(|before| chars.get(before))) && !word(chars.get(i + name.len())) {
                    done.push_str(instead);
                    i += name.len();
                } else {
                    done.push(chars[i]);
                    i += 1;
                }
            }
            out = done;
        }
        out
    }

    fn strip_all(&self, value: &mut Value) {
        match value {
            Value::String(s) => *s = self.strip(s),
            Value::Array(all) => all.iter_mut().for_each(|v| self.strip_all(v)),
            Value::Object(all) => all.values_mut().for_each(|v| self.strip_all(v)),
            _ => {}
        }
    }
}

/// `line` without the colour codes larp writes into it.
fn uncoloured(line: &str) -> std::borrow::Cow<'_, str> {
    if !line.contains('\u{1b}') {
        return line.into();
    }
    let (mut out, mut rest) = (String::with_capacity(line.len()), line);
    while let Some(at) = rest.find("\u{1b}[") {
        out.push_str(&rest[..at]);
        let code = &rest[at + 2..];
        let end = code.find(|c: char| !(c.is_ascii_digit() || c == ';')).unwrap_or(code.len());
        // (Not a colour: left as it is.)
        if code[end..].starts_with('m') {
            rest = &code[end + 1..];
        } else {
            out.push_str(&rest[at..at + 2]);
            rest = code;
        }
    }
    out.push_str(rest);
    out.into()
}

/// What follows `before` in `text`.
fn after<'a>(text: &'a str, before: &str) -> Option<&'a str> {
    text.find(before).map(|at| &text[at + before.len()..])
}

/// The number `text` starts with (digits, with a point or not).
fn number(text: &str) -> Option<f64> {
    let end = text.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(text.len());
    text[..end].parse().ok()
}

/// The first word of `text`.
fn word(text: &str) -> &str {
    text.split_whitespace().next().unwrap_or_default()
}

/// The mod's name that `said` of a mod starts with: it can have spaces, and its version or its path follows.
fn mod_name(said: &str) -> &str {
    let end = [" version=", " path="].into_iter().filter_map(|next| said.find(next)).min();
    &said[..end.unwrap_or(said.len())]
}

/// The files in the game's own line of other programs' modules (`a.dll, b.dll (beside LumeGX, ReShade) and 3 more`), without
/// those beside LumeGX, which the zip names where they matter.
fn programs(said: &str) -> Vec<String> {
    let said = said.rsplit_once(" and ").filter(|(_, more)| more.ends_with(" more")).map_or(said, |(names, _)| names);
    let mut found = Vec::new();
    let mut rest = said;
    while !rest.is_empty() {
        // (A product's name can have a comma or a bracket in it.)
        let beside = rest.find(" (beside LumeGX, ").filter(|at| !rest[..*at].contains(", "));
        let end = match beside {
            Some(at) => rest[at..].find("), ").map(|end| at + end + 1),
            None => rest.find(", "),
        }
        .unwrap_or(rest.len());
        if beside.is_none() {
            let file = |name: &String| [".dll", ".asi", ".exe"].iter().any(|kind| name.ends_with(kind));
            found.extend(plain(&rest[..end]).filter(file));
        }
        rest = rest[end..].trim_start_matches(", ");
    }
    found
}

/// `value` where it is a plain word or number, as a choice of a setting or a version is: short, and with
/// nothing a folder's or a person's name needs to be written. None for anything else.
fn plain(value: &str) -> Option<String> {
    let value = value.trim();
    let fits = !value.is_empty() && value.chars().count() <= 48 && value.chars().all(|c| c.is_ascii_alphanumeric() || " ._+-%(),".contains(c));
    fits.then(|| value.to_owned())
}

/// A message as its kind: cut where a folder is named (the rest of it could be anyone's), and each number,
/// address and long hex word a `#`, so that the same message of two PCs is the same text. At most `most` characters.
fn kind(said: &str, most: usize) -> String {
    let b = said.as_bytes();
    let path = (0..b.len()).find(|&i| {
        let drive = b[i].is_ascii_alphabetic() && b.get(i + 1) == Some(&b':') && matches!(b.get(i + 2), Some(b'\\' | b'/')) && (i == 0 || !b[i - 1].is_ascii_alphanumeric());
        drive || (b[i] == b'\\' && b.get(i + 1) == Some(&b'\\'))
    });
    let said = &said[..path.unwrap_or(said.len())];
    let b = said.as_bytes();
    let hex = |c: u8| c.is_ascii_digit() || (b'a'..=b'f').contains(&c);
    let run = |from: usize, of: &dyn Fn(u8) -> bool| (from..b.len()).take_while(|&i| of(b[i])).count();
    let (mut out, mut i) = (String::new(), 0);
    while i < b.len() {
        let taken = if b[i] == b'0' && b.get(i + 1) == Some(&b'x') && run(i + 2, &hex) > 0 {
            2 + run(i + 2, &hex)
        } else if run(i, &hex) >= 12 {
            run(i, &hex)
        } else if b[i].is_ascii_digit() {
            let whole = run(i, &|c| c.is_ascii_digit());
            let part = if b.get(i + whole) == Some(&b'.') { run(i + whole + 1, &|c| c.is_ascii_digit()) } else { 0 };
            whole + if part > 0 { part + 1 } else { 0 }
        } else {
            0
        };
        if taken > 0 {
            out.push('#');
            i += taken;
        } else {
            let c = said[i..].chars().next().unwrap_or(' ');
            out.push(c);
            i += c.len_utf8();
        }
    }
    let mut out: String = out.trim().chars().take(most).collect();
    if path.is_some() {
        out.push_str(" <path>");
    }
    out
}

/// The first `0x` with eight hex digits in `text`, in lower case: an error code of Windows.
fn code(text: &str) -> Option<String> {
    let b = text.as_bytes();
    (0..b.len().saturating_sub(9)).find_map(|i| {
        let digits = text.get(i + 2..i + 10)?;
        let whole = text.get(i..i + 2) == Some("0x") && digits.bytes().all(|c| c.is_ascii_hexdigit()) && !b.get(i + 10).is_some_and(u8::is_ascii_hexdigit);
        whole.then(|| format!("0x{}", digits.to_lowercase()))
    })
}

/// One reading of the speed: the frame's time, the draws in it, how much of it the card was idle, and how evenly the
/// frames came.
type Reading = (f64, u32, Option<f64>, Option<Times>);

/// The game's line of the times between its frames over the same seconds, in ms: an average speed hides the hitches.
#[derive(Clone, Copy)]
struct Times {
    p99: f64,
    longest: f64,
    /// Those over 50 ms, of so many frames.
    hitches: u64,
    frames: u64,
}

impl Times {
    /// `said`: what follows "times between presents over ". All of it or nothing.
    fn read(said: &str) -> Option<Times> {
        let hitches = said.rsplit("; ").next().filter(|last| last.contains(" over 50 ms")).and_then(number)?;
        Some(Times { p99: number(after(said, "99th ")?)?, longest: number(after(said, "longest ")?)?, hitches: hitches as u64, frames: number(said)? as u64 })
    }
}

/// What the lines read so far say.
#[derive(Default)]
struct Read {
    run: Option<String>,
    game: Option<String>,
    commit: Option<String>,
    card: Option<String>,
    driver: Option<String>,
    vram_mb: Option<u64>,
    /// The game's process, as the launcher wrote it into the log: a crash record without a run is told by it.
    process: Option<String>,
    /// The RAM taken before the game started, in GB, and for how many hours Windows ran then.
    used: Option<f64>,
    up_h: Option<f64>,
    /// What the game was started with ([`at_the_start`]). F10's restart goes on in the same log: the first start's.
    settings: Option<Map<String, Value>>,
    preset: Option<PresetThen>,
    mods: BTreeSet<String>,
    /// The mods that did not load, each with Windows' error; the version of each loaded one that has one; the files of the
    /// loaded ones by name; and what else was in the game's process that is neither Windows' nor LumeGX's.
    mods_failed: BTreeSet<String>,
    mod_versions: BTreeSet<String>,
    mod_files: BTreeSet<String>,
    programs: BTreeSet<String>,
    first: Option<i64>,
    last: Option<i64>,
    input: Option<i64>,
    /// The settings changed in the menu since the start, with what each was at first, and until when the
    /// readings after a change are left out.
    now: BTreeMap<String, String>,
    was: HashMap<String, String>,
    wait: i64,
    parts: HashMap<Vec<(String, String)>, Vec<Reading>>,
    /// Read, and when: the game writes it just before the speed of the same seconds, and it goes with that one or not at all.
    times: Option<(i64, Times)>,
    /// What the picture was made of, each with how many lines in a row said so.
    pictures: Vec<(String, u32)>,
    card_mem: Option<u64>,
    warnings: HashMap<String, u32>,
    cut: bool,
}

/// Draws in a frame above which the game is in its world: a menu or a loading screen says nothing of the settings.
const WORLD_DRAWS: u32 = 500;
/// The seconds after a change of settings whose readings are left out.
const SETTLE: i64 = 15;

impl Read {
    fn line(&mut self, raw: &str) {
        let line = uncoloured(raw.trim_end_matches(['\r', '\n']));
        if let Some(rest) = line.strip_prefix("run: started ") {
            if self.run.is_none() {
                let (run, build) = rest.split_once(", ").unwrap_or((rest, ""));
                self.run = Some(run.to_owned()).filter(|r| larp_core::runlog::valid(r));
                self.game = after(build, "LumeGX ").and_then(|v| plain(word(v)));
                self.commit = after(build, "(commit ").map(|c| c.chars().take_while(char::is_ascii_hexdigit).collect::<String>()).filter(|c| c.len() >= 7);
            }
            return;
        }
        if line.starts_with("launcher ") && let Some(said) = after(&line, "before the start: ") {
            (self.used, self.up_h) = (number(said), after(said, "Windows up ").and_then(number));
        }
        if self.settings.is_none() && let Some(said) = line.strip_prefix(SETTINGS_AT) {
            self.settings = Some(settings_from(said));
        } else if self.preset.is_none() && let Some(said) = line.strip_prefix(PRESET_AT) {
            self.preset = Some(PresetThen::read(said));
        }
        if self.process.is_none()
            && let Some(id) = after(&line, "the game's process ")
        {
            self.process = Some(id.chars().take_while(char::is_ascii_digit).collect::<String>()).filter(|id| !id.is_empty());
        }
        let Some(at) = crate::support::line_time(&line) else { return };
        self.first.get_or_insert(at);
        self.last = Some(at);
        let rest = line.split_once(' ').map_or("", |(_, rest)| rest.trim_start());
        let (level, said) = rest.split_once(' ').unwrap_or((rest, ""));
        if matches!(level, "WARN" | "ERROR") {
            // (Past the module's name, which the kind keeps.)
            let kind = kind(said, 90);
            if self.warnings.len() < 4000 || self.warnings.contains_key(&kind) {
                *self.warnings.entry(kind).or_default() += 1;
            }
        }
        if let Some(v) = after(said, "host can: adapter: ") {
            let ids = word(v);
            self.card = Some(ids.to_owned()).filter(|_| ids.len() == 9 && ids.bytes().enumerate().all(|(i, c)| if i == 4 { c == b':' } else { c.is_ascii_hexdigit() }));
        } else if let Some(v) = after(said, "host can: driver: ") {
            self.driver = plain(word(v));
        } else if let Some(v) = after(said, "host can: dedicated memory: ") {
            self.vram_mb = number(v).map(|mb| mb as u64);
        } else if let Some(v) = after(said, "mod loaded mod_name=") {
            self.mods.extend(plain(word(v)));
            let name = mod_name(v);
            self.mod_files.insert(name.to_lowercase());
            let version = v[name.len()..].strip_prefix(" version=").and_then(|v| plain(word(v)));
            self.mod_versions.extend(plain(name).zip(version).map(|(name, version)| format!("{name} {version}")).filter(|said| said.chars().count() <= 80));
        } else if let Some(v) = after(said, "mod failed to load mod_name=") {
            let error = v.rsplit_once(" error=").and_then(|(_, error)| plain(word(error)));
            self.mods_failed.extend(plain(mod_name(v)).zip(error).map(|(name, error)| format!("{name} {error}")));
        } else if let Some(v) = after(said, "; other programs' modules: ") {
            self.programs.extend(programs(v));
        } else if let Some(rest) = after(said, "settings: menu: ") {
            self.changed(rest, at);
        } else if let Some(v) = after(said, "the card's own ") {
            let mb = number(v).filter(|_| v.trim_start_matches(|c: char| c.is_ascii_digit()).starts_with(" MB in use"));
            self.card_mem = self.card_mem.max(mb.map(|mb| mb as u64));
        } else if let Some(v) = after(said, "times between presents over ") {
            self.times = Times::read(v).map(|times| (at, times));
        } else if let Some(fps) = said.find(" fps, ") {
            // (Taken whether this speed counts or not: a loading screen's must not go to a later one.)
            let times = self.times.take().filter(|(then, _)| at - then <= 2).map(|(_, times)| times);
            let ms = number(&said[fps + 6..]).filter(|_| after(&said[fps..], " ms/frame").is_some());
            let draws = said.find(" draws/frame").and_then(|end| said[..end].rsplit(' ').next()?.parse::<u32>().ok());
            if let (Some(ms), Some(draws)) = (ms, draws)
                && draws > WORLD_DRAWS
                && at >= self.wait
            {
                self.parts.entry(self.now.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).or_default().push((ms, draws, None, times));
            }
        } else if let Some(limits) = after(said, "frame limits: ") {
            if let (Some(frame), Some(idle)) = (number(limits), after(limits, "idle ").and_then(number))
                && frame > 0.
                && let Some(last) = self.parts.get_mut(&self.now.iter().map(|(k, v)| (k.clone(), v.clone())).collect::<Vec<_>>()).and_then(|p| p.last_mut())
                && last.2.is_none()
            {
                last.2 = Some(idle / frame);
            }
            if let Some(picture) = after(limits, "; picture ") {
                let picture: String = picture.chars().take(120).collect();
                match self.pictures.last_mut() {
                    Some((last, lines)) if *last == picture => *lines += 1,
                    _ => self.pictures.push((picture, 1)),
                }
            }
        }
        if self.input.is_none() && said.contains("at=\"the title's input\"") {
            self.input = Some(at);
        }
    }

    /// A line of the game's menu: `key was -> now, when`. A change for the next start changes nothing of this run.
    fn changed(&mut self, rest: &str, at: i64) {
        let Some((key, rest)) = rest.split_once(' ') else { return };
        let Some((was, rest)) = rest.split_once(" -> ") else { return };
        let Some((now, when)) = rest.split_once(", ") else { return };
        if when.contains("next start") {
            return;
        }
        let Some(key) = plain(key) else { return };
        let value = |v: &str| plain(v).unwrap_or_else(|| "other".to_owned());
        let first = self.was.entry(key.clone()).or_insert_with(|| value(was)).clone();
        if value(now) == first {
            self.now.remove(&key);
        } else {
            self.now.insert(key, value(now));
        }
        self.wait = at + SETTLE;
    }

    /// The speed under each group of settings, the most read first: at most twelve, and none of fewer than eight readings.
    fn parts(&self) -> Vec<Value> {
        let mut all: Vec<_> = self.parts.iter().filter(|(_, readings)| readings.len() >= 8).collect();
        all.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(b.0)));
        let median = |sorted: &[f64]| (sorted[(sorted.len() - 1) / 2] + sorted[sorted.len() / 2]) / 2.;
        let tenth = |v: f64| (v * 10.).round() / 10.;
        let all = all.into_iter().take(12).map(|(changed, readings)| {
            let mut ms: Vec<f64> = readings.iter().map(|r| r.0).collect();
            let mut draws: Vec<f64> = readings.iter().map(|r| f64::from(r.1)).collect();
            ms.sort_by(f64::total_cmp);
            draws.sort_by(f64::total_cmp);
            let idle: Vec<f64> = readings.iter().filter_map(|r| r.2).collect();
            let share = |of: &dyn Fn(f64) -> bool| ((idle.iter().filter(|&&i| of(i)).count() as f64 / idle.len() as f64) * 100.).round() / 100.;
            let mut part = Map::new();
            part.insert("changed".into(), changed.iter().map(|(k, v)| (k.clone(), Value::from(v.clone()))).collect::<Map<_, _>>().into());
            part.insert("readings".into(), readings.len().into());
            part.insert("ms".into(), tenth(median(&ms)).into());
            part.insert("ms95".into(), tenth(ms[(ms.len() * 95 / 100).min(ms.len() - 1)]).into());
            part.insert("draws".into(), (median(&draws) as u64).into());
            if !idle.is_empty() {
                // The card the limit: idle 8% of the frame or less. The processor: 20% or more.
                part.insert("card_limit".into(), share(&|i| i <= 0.08).into());
                part.insert("cpu_limit".into(), share(&|i| i >= 0.2).into());
            }
            let times: Vec<Times> = readings.iter().filter_map(|r| r.3).collect();
            // (Without such a line nothing is said: 0 would say "no hitches".)
            if !times.is_empty() {
                let mut p99: Vec<f64> = times.iter().map(|t| t.p99).collect();
                p99.sort_by(f64::total_cmp);
                part.insert("ms99".into(), tenth(median(&p99)).into());
                part.insert("longest".into(), tenth(times.iter().map(|t| t.longest).fold(0., f64::max)).into());
                part.insert("hitches".into(), times.iter().map(|t| t.hitches).sum::<u64>().into());
                part.insert("frames".into(), times.iter().map(|t| t.frames).sum::<u64>().into());
            }
            Value::Object(part)
        });
        all.collect()
    }

    /// The picture's line from the middle of the run.
    fn picture(&self) -> Option<&str> {
        let mut middle = self.pictures.iter().map(|(_, lines)| lines).sum::<u32>() / 2;
        self.pictures.iter().find_map(|(picture, lines)| {
            let here = middle < *lines;
            middle = middle.saturating_sub(*lines);
            here.then_some(picture.as_str())
        })
    }

    /// This run's crash, as its record in `crashes` says it: the record that names the run, or, where none
    /// does (an older game), the game's process. Never another run's: Windows gives a process's number out again, so
    /// a record from before this run began is not its own.
    fn crash(&self, crashes: &str) -> Option<Value> {
        let crashes = crashes.replace("\r\n", "\n");
        let records = crashes.split("\n\n").map(str::trim_start).filter(|r| !r.is_empty());
        let head = |r: &str| r.lines().next().unwrap_or_default().to_owned();
        let named = |r: &&str, what: &str| after(&head(r), what).is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_alphanumeric()));
        let by_run = self.run.as_ref().and_then(|run| records.clone().filter(|r| named(r, &format!("run {run}"))).last());
        let record = by_run.or_else(|| {
            let id = self.process.as_ref()?;
            // Its first line with a time, or its name, which is the time it began (UTC). With neither, no record is.
            let began = self.first.or_else(|| {
                let run = self.run.as_deref()?;
                let part = |at: std::ops::Range<usize>| run.get(at);
                crate::support::line_time(&format!("{}-{}-{}T{}:{}:{}Z ", part(0..4)?, part(4..6)?, part(6..8)?, part(9..11)?, part(11..13)?, part(13..15)?))
            })?;
            let since = |r: &str| after(&head(r), "unix time ").and_then(|t| t.split(',').next()?.trim().parse::<i64>().ok()).is_some_and(|at| at >= began);
            records.clone().filter(|r| named(r, &format!("process {id}")) && !head(r).contains(", run ") && since(r)).last()
        })?;
        let said = record.lines().find_map(|l| l.strip_prefix("larp: ")).unwrap_or_default();
        // A lost card is noticed anywhere: one word for its kind, and the driver's reason for its code.
        let lost = said.contains("device removed") || said.contains("host GPU failure");
        let what = if lost { "card lost".to_owned() } else { kind(said.split([';', '(']).next().unwrap_or_default().split(" at ").next().unwrap_or_default(), 80) };
        let code = if lost { after(said, "device removed: ").and_then(code).or_else(|| code(said)) } else { code(said) };
        let place = |token: &str| {
            let token = token.rsplit(['\\', '/']).next().unwrap_or_default().trim_end_matches(|c: char| !c.is_ascii_hexdigit());
            (token.contains("+0x") && token.chars().count() <= 80).then(|| token.to_owned())
        };
        let at = if lost { None } else { after(said, " at ").and_then(|rest| place(word(rest))) };
        let frames: Vec<String> = record.lines().filter_map(|l| l.trim_start().strip_prefix('#')).filter_map(|l| place(word(l.trim_start_matches(|c: char| c.is_ascii_digit())))).take(5).collect();
        // The place without what differs between builds of the same code: the image's own number.
        let same = |at: &str| {
            let b = at.as_bytes();
            let number = (0..b.len()).find(|&i| b[i] == b'-' && b.len() >= i + 17 && b[i + 1..i + 17].iter().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c)));
            number.map_or_else(|| at.to_owned(), |i| format!("{}{}", &at[..i], &at[i + 17..]))
        };
        let key = format!("{what}|{}|{}", code.as_deref().unwrap_or_default(), at.as_deref().map(same).unwrap_or_default());
        let mut crash = Map::new();
        crash.insert("what".into(), what.into());
        crash.extend(code.map(|c| ("code".to_owned(), c.into())));
        crash.extend(at.map(|a| ("at".to_owned(), a.into())));
        if !frames.is_empty() {
            crash.insert("frames".into(), frames.into());
        }
        crash.insert("key".into(), key.into());
        Some(Value::Object(crash))
    }

    fn summary(&self, given: &Given, names: &Names) -> String {
        let mut o = Map::new();
        let mut put = |name: &str, value: Option<Value>| o.extend(value.map(|v| (name.to_owned(), v)));
        let text = |s: &Option<String>| s.clone().map(Value::from);
        put("v", Some(1.into()));
        put("reason", plain(given.reason).map(Value::from));
        put("ended", plain(given.ended).map(Value::from));
        put("run", text(&self.run));
        put("game", text(&self.game));
        put("commit", text(&self.commit));
        put("card", text(&self.card));
        put("driver", text(&self.driver));
        put("vram_mb", self.vram_mb.map(Value::from));
        let system: Vec<&str> = given.system.split(',').map(str::trim).collect();
        // (The processor's own name, as Windows has it: `Intel(R) Core(TM) i7-9700K CPU @ 3.60GHz`.)
        put("cpu", system.first().filter(|cpu| !cpu.is_empty()).map(|cpu| cpu.chars().take(64).collect::<String>().into()));
        put("ram", system.iter().find_map(|part| part.strip_suffix(" GB")?.parse::<u32>().ok()).map(Value::from));
        put("ram_used_gb", self.used.map(Value::from));
        put("up_h", self.up_h.map(|h| Value::from(h as u64)));
        let windows = given.system.rsplit('(').find_map(|rest| rest.split_once(')').map(|(build, _)| build).filter(|b| b.len() == 5 && b.bytes().all(|c| c.is_ascii_digit())));
        put("windows", windows.map(Value::from));
        // As the game was started, where its log says so; else as they are now.
        let settings = self.settings.clone().unwrap_or_else(|| settings_said(given.settings));
        put("settings", (!settings.is_empty()).then(|| settings.into()));
        put("settings_at", Some(if self.settings.is_some() { "start" } else { "sent" }.into()));
        let now = || PresetThen {
            in_use: plain(given.preset),
            ratings: Some(given.preset_ratings),
            kept: given.preset_kept,
            first_change: given.preset_first_change.and_then(|(setting, minutes)| Some((plain(setting)?, minutes.max(0)))),
        };
        let now = if self.preset.is_none() { now() } else { PresetThen::default() };
        let preset = self.preset.as_ref().unwrap_or(&now);
        put("preset", text(&preset.in_use));
        put("preset_ratings", preset.ratings.map(Value::from));
        put("preset_kept", preset.kept.map(Value::from));
        put("preset_first_change", preset.first_change.as_ref().map(|(setting, minutes)| json!({"setting": setting, "minutes": minutes})));
        put("waited_min", given.waited_min.filter(|m| *m >= 0).map(|m| m.min(WAITED_MOST).into()));
        let list = |all: &mut dyn Iterator<Item = &String>, most: usize| Some(all.take(most).cloned().collect::<Vec<_>>()).filter(|l| !l.is_empty()).map(Value::from);
        put("mods_failed", list(&mut self.mods_failed.iter(), 40));
        put("mod_versions", list(&mut self.mod_versions.iter(), 40));
        // (After a crash alone, where one of them can have to do with it. Of a mod's file its own name is said already.)
        let crash = self.crash(given.crashes);
        let of_a_mod = |file: &str| file.rsplit_once('.').is_some_and(|(name, _)| self.mod_files.contains(name));
        if crash.is_some() || given.reason == "crash" {
            put("programs", list(&mut self.programs.iter().filter(|file| !of_a_mod(file)), 20));
        }
        put("mods", (!self.mods.is_empty()).then(|| self.mods.iter().take(30).cloned().collect::<Vec<_>>().into()));
        put("seconds", self.first.zip(self.last).map(|(first, last)| (last - first).max(0).into()));
        put("to_input_s", self.first.zip(self.input).map(|(first, input)| (input - first).max(0).into()));
        let parts = self.parts();
        put("parts", (!parts.is_empty()).then(|| parts.into()));
        put("picture", self.picture().map(Value::from));
        put("card_mem_max_mb", self.card_mem.map(Value::from));
        let mut warnings: Vec<_> = self.warnings.iter().collect();
        warnings.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
        put("warnings", (!warnings.is_empty()).then(|| warnings.into_iter().take(8).map(|(kind, count)| json!([kind, count])).collect::<Vec<_>>().into()));
        put("crash", crash);
        put("cut", self.cut.then_some(true.into()));
        for (name, fact) in given.pc {
            o.entry(name.clone()).or_insert_with(|| fact.clone());
        }
        // What a whole log always says: one of these not found means a line was reworded.
        let missing: Vec<&str> = ["run", "game", "commit", "card", "driver", "vram_mb"].into_iter().filter(|name| !o.contains_key(*name)).collect();
        if !missing.is_empty() {
            o.insert("missing".into(), missing.into());
        }
        let mut whole = Value::Object(o);
        names.strip_all(&mut whole);
        // Too large: the warnings go first, then the parts with the fewest readings, then the lists.
        let mut out = whole.to_string();
        let mut others = ["mod_versions", "programs", "mods", "mods_failed", "settings", "picture", "cards", "beside", "ram_slots", "crash", "parts"].into_iter();
        while out.len() > MOST {
            let Some(o) = whole.as_object_mut() else { break };
            if o.remove("warnings").is_none() {
                match o.get_mut("parts").and_then(Value::as_array_mut) {
                    Some(parts) if parts.len() > 1 => drop(parts.pop()),
                    _ => match others.next() {
                        Some(other) => drop(o.remove(other)),
                        None => break,
                    },
                }
            }
            out = whole.to_string();
        }
        out
    }
}

/// The summary of the session whose log is read from `log`, or none where `stop` said to stop (it is asked
/// every few thousand lines). A log larger than the limit, or slower to read than it allows, is summed up as
/// far as it was read, and says so (`cut`).
pub fn of(log: &mut dyn BufRead, given: &Given, names: &Names, stop: &dyn Fn() -> bool) -> Option<String> {
    let began = std::time::Instant::now();
    let (mut read, mut line, mut size) = (Read::default(), Vec::new(), 0u64);
    for count in 1usize.. {
        line.clear();
        match log.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(n) => size += n as u64,
        }
        read.line(&String::from_utf8_lossy(&line));
        if count % LOOK == 0 {
            if stop() {
                return None;
            }
            if size > SIZE || began.elapsed() > TIME {
                read.cut = true;
                break;
            }
        }
    }
    (!stop()).then(|| read.summary(given, names))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARD: &str = "2026-12-28T07:20:03.700393Z  INFO larp_gpu::caps: host can: adapter: 1002:731f\n\
        2026-12-28T07:20:03.700402Z  INFO larp_gpu::caps: host can: driver: 32.0.21045.35002\n\
        2026-12-28T07:20:03.700403Z  INFO larp_gpu::caps: host can: dedicated memory: 8150 MB\n";

    fn start(run: &str) -> String {
        format!(
            "launcher plan: resolution=\"2560x1440\"\n\
             Mod FreeCamera loaded (C:\\Users\\Maria Silva\\Games\\LumeGX\\mods\\FreeCamera.asi).\n\
             \u{1b}[2m2026-12-28T07:20:01.807063Z\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m \u{1b}[2mlarp::mods\u{1b}[0m\u{1b}[2m:\u{1b}[0m mod loaded mod_name=FreeCamera path=C:\\Users\\Maria Silva\\Games\\LumeGX\\mods\\FreeCamera.asi\n\
             run: started {run}, LumeGX 1.0.16 (commit 4770880b0f5c)\n\
             LumeGX         Copyright (C) 2026 the LumeGX contributors\n{CARD}"
        )
    }

    /// A second of play at `at` (seconds past 07:21:00): its speed, the limits and the card's memory.
    fn second(at: u32, ms: f64, draws: u32, idle: f64, mb: u32) -> String {
        let time = format!("2026-12-28T07:{:02}:{:02}.000000Z", 21 + at / 60, at % 60);
        format!(
            "{time}  INFO larp_gpu::host: {:.1} fps, {ms:.1} ms/frame (1.2 ms preparing: copies 0.0 ms 0.0 MB; 0.0 ms on the GPU), {draws} draws/frame; dropped per frame: 0 without a host pipeline (80430 being made)\n\
             {time}  INFO larp_gpu::host: frame limits: {ms:.1} ms a frame: card busy 8.3, idle {idle:.1} (1.0 of it behind our submitting thread); that thread waited for the card 0.0; picture FSR 3 from 1280x720, frame generation off, cap 60\n\
             {time}  INFO larp_gpu::hostmem: card memory: the card's own {mb} MB in use of a budget of 7294 MB; the PC's shared with the card 242 MB in use\n",
            1000. / ms
        )
    }

    fn given<'a>(reason: &'a str, ended: &'a str, crashes: &'a str) -> Given<'a> {
        static NONE: std::sync::LazyLock<Map<String, Value>> = std::sync::LazyLock::new(Map::new);
        Given {
            pc: &NONE,
            waited_min: None,
            reason,
            ended,
            system: "AMD Ryzen 7 5800X, 32 GB,Windows 10 Pro 21H2 (19044)",
            preset: "balanced",
            preset_ratings: 8,
            preset_kept: Some(false),
            preset_first_change: Some(("upscaler", 12)),
            settings: "; the game's choices\nupscaler = fsr\ndraw_scale = default\nframe_rate=60\ngamma = C:\\Users\\Maria Silva\\shaders\nnote = for maria\n",
            crashes,
        }
    }

    /// Only the game's settings with values of theirs: a note, a key of the player's or a value that is none is not sent.
    #[test]
    fn what_a_player_writes_into_the_settings_stays_here() {
        use larp_game::settings;
        assert_eq!(SETTINGS, settings::SETTINGS.iter().map(|s| s.key).collect::<Vec<_>>());
        for s in settings::SETTINGS {
            for c in s.choices {
                assert_eq!(choice(c.text), c.text, "{}", s.key);
            }
        }
        let names = Names::of(&[(Some("Jo".into()), "<user>")]);
        let mut facts = given("session", "closed", "");
        facts.settings = "note = Jo test build\nframe_rate = 60 ; Jo likes it\nupscaler = for my sister\nJo = on\n";
        for log in [format!("{}\n{CARD}", at_the_start(facts.settings, None, &names)), CARD.to_owned()] {
            let text = of(&mut log.as_bytes(), &facts, &names, &|| false).unwrap();
            let all: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(all["settings"], json!({"frame_rate": "60", "upscaler": "other"}));
            assert!(!text.contains("Jo") && !text.contains("sister"), "{text}");
        }
    }

    fn names() -> Names {
        Names::of(&[(Some("Maria".into()), "<user>"), (Some("Maria Silva".into()), "<user>"), (Some("DESKTOP-7Q2K9".into()), "<computer>")])
    }

    fn sum(log: &str, given: &Given) -> Value {
        let text = of(&mut log.as_bytes(), given, &names(), &|| false).unwrap();
        assert!(text.len() <= MOST);
        for private in ["Maria", "maria", "Silva", "DESKTOP", "Users", ":\\\\", "Games"] {
            assert!(!text.contains(private), "{private} in {text}");
        }
        serde_json::from_str(&text).unwrap()
    }

    #[test]
    fn a_normal_run_says_what_it_ran_on_and_how_fast() {
        let mut log = start("20261228-072001");
        log += "2026-12-28T07:20:30.382323Z  INFO larp_gpu::pipeline::make: pipelines: listed and made at=\"the title's input\" listed=79754\n";
        log += &second(0, 50., 1, 40., 900);
        for at in 1..=20 {
            log += &second(at, 16.7, 2400, if at <= 15 { 0.5 } else { 6. }, 4000 + at);
        }
        log += "2026-12-28T07:21:30.000000Z  INFO larp_hle::settings::menu: settings: menu: upscaler fsr -> dlss, now\n";
        log += "2026-12-28T07:21:31.000000Z  INFO larp_hle::settings::menu: settings: menu: language en -> de, at the next start\n";
        for at in 31..=60 {
            log += &second(at, if at < 45 { 30. } else { 11.1 }, 2600, 0.2, 3000);
        }
        log += "2026-12-28T07:22:10.000000Z  WARN larp_hle::settings: settings: C:\\Users\\Maria Silva\\Games\\LumeGX\\data\\settings.ini line 41: texture_memory = auto is not used\n";
        for n in 0..3 {
            log += &format!("2026-12-28T07:22:1{n}.000000Z ERROR larp_gpu::host: draw {n} of list 0x1f{n} left out after 12.5 ms on MARIA's card\n");
        }
        log += "2026-12-28T07:22:20.000000Z  INFO larp_hle::modules::lifecycle: title: ending (suspended)\n";
        let s = sum(&log, &given("session", "closed", ""));
        let expected = json!({
            "v": 1, "reason": "session", "ended": "closed", "run": "20261228-072001", "game": "1.0.16", "commit": "4770880b0f5c",
            "card": "1002:731f", "driver": "32.0.21045.35002", "vram_mb": 8150, "cpu": "AMD Ryzen 7 5800X", "ram": 32, "windows": "19044",
            "settings": {"upscaler": "fsr", "frame_rate": "60", "gamma": "other"}, "settings_at": "sent",
            "preset": "balanced", "preset_ratings": 8, "preset_kept": false, "preset_first_change": {"setting": "upscaler", "minutes": 12}, "mods": ["FreeCamera"], "seconds": 139, "to_input_s": 29,
            "parts": [
                {"changed": {}, "readings": 20, "ms": 16.7, "ms95": 16.7, "draws": 2400, "card_limit": 0.75, "cpu_limit": 0.25},
                {"changed": {"upscaler": "dlss"}, "readings": 16, "ms": 11.1, "ms95": 11.1, "draws": 2600, "card_limit": 1.0, "cpu_limit": 0.0},
            ],
            "picture": "FSR 3 from 1280x720, frame generation off, cap 60", "card_mem_max_mb": 4020,
            "warnings": [["larp_gpu::host: draw # of list # left out after # ms on <user>'s card", 3], ["larp_hle::settings: settings: <path>", 1]],
        });
        assert_eq!(s, expected, "the menu and the first seconds after a change are not speeds of the settings");
    }

    /// Windows gave this run's game the number that one that crashed days before had.
    #[test]
    fn an_older_crash_of_the_same_process_number_is_not_this_runs() {
        let run = start("20261228-072001") + "run: the game's process 16792 ended with code 0\n";
        let json = sum(&run, &given("session", "closed", CRASH));
        assert_eq!(json["crash"], Value::Null);
    }
    /// So where the game ended before it wrote a line with a time: the run's name says when it began.
    #[test]
    fn an_older_crash_is_not_that_of_a_run_without_a_dated_line() {
        let run = "run: started 20261228-072001, LumeGX 1.0.16 (commit 4770880b0f5c)\nrun: the game's process 16792 ended with code 0\n";
        let json = sum(run, &given("session", "closed", CRASH));
        assert_eq!(json["crash"], Value::Null);
        let own = CRASH.replace("unix time 1797514366", "unix time 1798442458");
        assert!(sum(run, &given("crash", "crashed", &own))["crash"].is_object(), "its own is");
    }

    const CRASH: &str = "unix time 1797514366, process 16792\n\
        larp: unhandled exception 0xc0000005 at larp-image-b99f876b74d4a77f.dll+0x111 (read 0x8: nothing mapped there)\n\
        \x20 #0  larp-image-b99f876b74d4a77f.dll+0x111\n\n";

    fn crash(run: &str, image: &str, reads: &str) -> String {
        format!(
            "unix time 1798229458, process 2848, LumeGX 1.0.16 (commit 4770880b0f5c), run {run}, play log play-{run}.log, AMD Radeon RX 5700 XT (1002:731f), driver 32.0.21045.35002\r\n\
             larp: unhandled exception 0xc0000005 at larp-image-{image}.dll+0x7b5799 (read {reads}: nothing mapped there)\r\n\
             \x20 in C:\\Users\\Maria Silva\\Games\\LumeGX\\bin\r\n\
             \x20 #0  larp-image-{image}.dll+0x7b5799\r\n  #1  larp-image-{image}.dll+0x7b5238\r\n  #2  KERNEL32.DLL+0x17124\r\n  #3  ntdll.dll+0x4cc91\r\n  #4  a.dll+0x1\r\n  #5  b.dll+0x2\r\n\r\n"
        )
    }

    /// The same crash on two runs, of two builds: one key. Each summary is of its own run's crash only.
    #[test]
    fn a_crash_has_a_key_that_is_the_same_for_the_same_crash() {
        let (first, second) = ("20261225-201010", "20261225-234057");
        let crashes = format!("{CRASH}{}{}", crash(first, "b99f876b74d4a77f", "0x8"), crash(second, "0123456789abcdef", "0x10"));
        let of_run = |run: &str| sum(&start(run), &given("crash", "crashed", &crashes))["crash"].clone();
        let expected = json!({
            "what": "unhandled exception #", "code": "0xc0000005", "at": "larp-image-b99f876b74d4a77f.dll+0x7b5799",
            "frames": ["larp-image-b99f876b74d4a77f.dll+0x7b5799", "larp-image-b99f876b74d4a77f.dll+0x7b5238", "KERNEL32.DLL+0x17124", "ntdll.dll+0x4cc91", "a.dll+0x1"],
            "key": "unhandled exception #|0xc0000005|larp-image.dll+0x7b5799",
        });
        assert_eq!(of_run(first), expected);
        assert_eq!(of_run(second)["key"], expected["key"]);
        assert_eq!(of_run(second)["at"], "larp-image-0123456789abcdef.dll+0x7b5799", "its own record, not the first one's");
        // A run that did not crash, after one that did: no crash is said of it.
        assert_eq!(of_run("20261226-101010"), Value::Null);
        // A record of an older game names no run: told by the game's process, as the launcher wrote it into the log.
        let crashes = crashes.replace("unix time 1797514366", "unix time 1798442458");
        let old = start("20261220-101010") + "run: the game's process 16792 ended with code -1073741819\n";
        assert_eq!(sum(&old, &given("crash", "crashed", &crashes))["crash"]["key"], "unhandled exception #|0xc0000005|larp-image.dll+0x111");
        let other = start("20261220-101010") + "run: the game's process 1679 ended with code 0\n";
        assert_eq!(sum(&other, &given("session", "closed", &crashes))["crash"], Value::Null);
    }

    /// The mods that failed and the versions of those that loaded, always; other programs' files after a crash alone.
    #[test]
    fn mods_are_told_with_their_versions_and_errors() {
        let mut log = start("20261228-072001");
        log += "2026-12-28T07:20:01.900000Z  INFO larp::mods: mod loaded mod_name=Vi Body version=1.2.0 path=C:\\Users\\Maria Silva\\Games\\mods\\Vi Body.dll\n";
        log += "2026-12-28T07:20:01.950000Z  WARN larp::mods: mod failed to load mod_name=Kerosene path=C:\\Users\\Maria Silva\\error=5\\Kerosene.asi error=126\n";
        log += "2026-12-28T07:20:04.306951Z  INFO larp_gpu::guests: swap chain: presents from the graphics queue; direct queues of LumeGX: graphics; other programs' modules: d3d11.dll (beside LumeGX, Some, Thing (R)), discordhook64.dll, dxgi.dll (beside LumeGX, ReShade), freecamera.asi, rtsshooks64.dll, vi body.dll and 3 more\n";
        let s = sum(&log, &given("session", "closed", ""));
        assert_eq!((&s["mods_failed"], &s["mod_versions"]), (&json!(["Kerosene 126"]), &json!(["Vi Body 1.2.0"])));
        assert_eq!((&s["mods"], &s["programs"]), (&json!(["FreeCamera", "Vi"]), &Value::Null));
        for (reason, crashes) in [("crash", String::new()), ("session", crash("20261228-072001", "b99f876b74d4a77f", "0x8"))] {
            assert_eq!(sum(&log, &given(reason, "crashed", &crashes))["programs"], json!(["discordhook64.dll", "rtsshooks64.dll"]));
        }
        let s = sum(&start("20261228-072001"), &given("crash", "crashed", ""));
        assert!(["mods_failed", "mod_versions", "programs"].iter().all(|name| s[*name].is_null()));
        assert!(programs("none").is_empty() && programs("").is_empty());
        // The longest lists: of the four the failed ones go last.
        let mut log = start("20261228-072001") + "2026-12-28T07:20:04.306951Z  INFO larp_gpu::guests: swap chain: a; other programs' modules: rtsshooks64.dll\n";
        for n in 0..60 {
            let name = format!("{:a>44}{n:03}", "m");
            log += &format!("2026-12-28T07:20:01.900000Z  INFO larp::mods: mod loaded mod_name={name} version=1.{n}.0 path=C:\\m\\{name}.dll\n");
            log += &format!("2026-12-28T07:20:01.900000Z  WARN larp::mods: mod failed to load mod_name={name} path=C:\\m\\{name}.dll error=126\n");
        }
        let s = sum(&log, &given("crash", "crashed", ""));
        let there = |name: &str| s[name].as_array().map(Vec::len);
        assert_eq!((there("mods_failed"), there("mods"), there("mod_versions"), there("programs")), (Some(40), Some(30), Some(40), Some(1)));
        let long = Map::from_iter([("cards".to_owned(), Value::from("x".repeat(3_500)))]);
        let s = sum(&log, &Given { pc: &long, ..given("crash", "crashed", "") });
        assert!(s["mods_failed"].is_array() && s["mod_versions"].is_null() && s["cards"].is_string(), "{s}");
    }

    /// A lost card is noticed wherever the game happens to be: one kind, and the driver's reason.
    #[test]
    fn a_lost_card_is_one_kind_with_the_drivers_reason() {
        let run = "20261225-201010";
        let record = |sent: u32, reason: &str| {
            format!(
                "unix time 1798229458, process 2848, LumeGX 1.0.16 (commit 4770880b0f5c), run {run}, play log play-{run}.log\n\
                 larp: host GPU failure: host GPU device removed after {sent} submissions sent ahead of 236 lists; no breadcrumbs (not supported on this system. (0x887A0004)); device removed: The GPU device instance has been suspended. ({reason}); no device-removed data\n\
                 \x20 card marks: graphics queue: 83 lists sent and not finished\n\n"
            )
        };
        let lost = |sent, reason| sum(&start(run), &given("crash", "crashed", &record(sent, reason)))["crash"].clone();
        assert_eq!(lost(12, "0x887A0005"), json!({"what": "card lost", "code": "0x887a0005", "key": "card lost|0x887a0005|"}));
        assert_eq!(lost(1, "0x887A0005"), lost(12, "0x887A0005"));
        assert_eq!(lost(12, "0x887A0006")["key"], "card lost|0x887a0006|");
    }

    /// A game that froze, and one that never got to its menu: what there is, and what is not there is not made up.
    #[test]
    fn a_freeze_and_a_start_that_got_nowhere() {
        let mut frozen = start("20261228-072001");
        for at in 0..10 {
            frozen += &second(at, 16.7, 2400, 0.5, 4000);
        }
        let s = sum(&frozen, &given("crash", "stopped", CRASH));
        assert_eq!((&s["ended"], &s["crash"], &s["to_input_s"], &s["missing"]), (&json!("stopped"), &Value::Null, &Value::Null, &Value::Null));
        assert_eq!(s["parts"][0]["readings"], 10);

        let early = "launcher plan: resolution=\"2560x1440\"\nrun: started 20261228-072001, LumeGX 1.0.16 (commit 4770880b0f5c)\n\
            2026-12-28T07:20:01.906231Z  INFO larp::run: run: Windows up 3.1 h at the run's start\n\
            2026-12-28T07:20:02.906231Z ERROR larp_gpu::host: host device: no D3D12 device; command lists will not run\n";
        let s = sum(early, &given("session", "card refused", ""));
        assert_eq!(s["missing"], json!(["card", "driver", "vram_mb"]));
        assert_eq!((&s["seconds"], &s["parts"], &s["picture"], &s["card_mem_max_mb"]), (&json!(1), &Value::Null, &Value::Null, &Value::Null));
        // Nothing at all: still a summary, which says what it lacks.
        let s = sum("", &given("session", "stopped", ""));
        assert_eq!(s["missing"], json!(["run", "game", "commit", "card", "driver", "vram_mb"]));
        assert_eq!(s["v"], 1);
        // More of the PC goes in as it is given, names of the PC taken out, and never over a fact of the log's.
        let pc = json!({"ram_mts": 2133, "ram_rated": 3200, "ram_sticks": 1, "rebar": false, "rebar_why": "other_dll", "beside": ["dxgi.dll"], "advice": ["rebar", "pagefile"], "cards": ["Radeon of MARIA"], "laptop": false, "run": "another"});
        let s = sum(&start("20261228-072001"), &Given { pc: pc.as_object().unwrap(), ..given("session", "closed", "") });
        assert_eq!((&s["ram_mts"], &s["rebar_why"], &s["beside"], &s["advice"], &s["laptop"]), (&json!(2133), &json!("other_dll"), &json!(["dxgi.dll"]), &json!(["rebar", "pagefile"]), &json!(false)));
        assert_eq!((&s["cards"], &s["run"]), (&json!(["Radeon of <user>"]), &json!("20261228-072001")));
        // No preset was applied: its ratings are still said, and nothing of keeping it.
        let none = Given { preset: "kept from before", preset_kept: None, preset_first_change: None, ..given("session", "closed", "") };
        let s = sum("", &none);
        assert_eq!((&s["preset"], &s["preset_ratings"], &s["preset_kept"], &s["preset_first_change"]), (&json!("kept from before"), &json!(8), &Value::Null, &Value::Null));
    }

    /// What other programs held of the memory before the game started, as PLAY notes it.
    #[test]
    fn the_memory_in_use_before_the_start_is_said() {
        let now = crate::system::InUse { ram_gb: 31.9, free_gb: 22.75, up_h: 76.9 };
        let log = format!("{}\n{}", crate::system::before_the_start(now), start("20261228-072001"));
        let s = sum(&log, &given("session", "closed", ""));
        assert!((s["ram_used_gb"].as_f64().unwrap() - 9.15).abs() < 0.06 && s["up_h"] == json!(76), "{s}");
        let s = sum(&start("20261228-072001"), &given("session", "closed", ""));
        assert_eq!((&s["ram_used_gb"], &s["up_h"]), (&Value::Null, &Value::Null));
    }

    /// The times between frames, written just before the speed of the same seconds, count where that speed does.
    #[test]
    fn hitches_are_counted_with_the_speed_they_belong_to() {
        assert!(include_str!("../../../crates/larp-gpu/src/host.rs").contains("\"times between presents over {} frames: shortest {:.1} ms, median {:.1}, 95th percentile {:.1}, 99th \\"));
        let times = |at: u32, p99: f64, longest: f64, hitches: u32| {
            format!(
                "2026-12-28T07:{:02}:{:02}.000000Z  INFO larp_gpu::host: times between presents over 161 frames: shortest 12.6 ms, median 29.4, 95th percentile 51.7, 99th {p99:.1}, longest {longest:.1}; change from one to the next: median 6.3 ms, 95th percentile 26.2, largest 35.1; {hitches} over 50 ms\n",
                21 + at / 60, at % 60
            )
        };
        let mut log = start("20261228-072001");
        // A loading screen's: not counted, and not given to the speed after it, which has none of its own.
        log += &times(0, 900., 4000., 99);
        log += &second(0, 50., 1, 40., 900);
        log += &second(1, 16.7, 2400, 0.5, 4000);
        for at in 2..=10 {
            log += &times(at, 50. + f64::from(at), 60. + f64::from(at), 2);
            log += &second(at, 16.7, 2400, 0.5, 4000);
        }
        // One whose speed never came, long before the next: not that one's.
        log += &times(11, 800., 3000., 50);
        log += &second(20, 16.7, 2400, 0.5, 4000);
        log += "2026-12-28T07:21:30.000000Z  INFO larp_hle::settings::menu: settings: menu: upscaler fsr -> dlss, now\n";
        // Within 15 seconds after a change: not counted.
        log += &times(35, 700., 2000., 40);
        log += &second(35, 30., 2600, 0.2, 3000);
        for at in 46..=55 {
            log += &second(at, 11.1, 2600, 0.2, 3000);
        }
        let s = sum(&log, &given("session", "closed", ""));
        let part = &s["parts"][0];
        assert_eq!((&part["readings"], &part["ms99"], &part["longest"], &part["hitches"], &part["frames"]), (&json!(11), &json!(56.0), &json!(70.0), &json!(18), &json!(9 * 161)));
        // No such line: none of the four, and no zero.
        let part = s["parts"][1].as_object().unwrap();
        assert_eq!(part["readings"], 10);
        assert!(["ms99", "longest", "hitches", "frames"].iter().all(|name| !part.contains_key(*name)), "{part:?}");
        // One cut short is not read by halves.
        for cut in ["", "161 frames: shortest 12.6 ms, median 29.4", "161 frames: shortest 12.6 ms, 99th 56.6, longest 64.0; change from one"] {
            assert!(Times::read(cut).is_none(), "{cut}");
        }
    }

    fn presets() -> crate::support::Presets {
        crate::support::Presets { in_use: "high quality", kept: Some(false), first_change: Some(("draw_scale".into(), 7)), ..Default::default() }
    }

    /// The log's own settings and preset count, not those of the day it is sent on; F10's go to the part they made.
    #[test]
    fn the_settings_and_the_preset_are_those_of_the_start() {
        let head = at_the_start("; mine\n[video]\nupscaler = fsr\ndraw_scale = default\nframe_rate=60\ngamma = C:\\Users\\Maria Silva\\shaders\nnote = for maria\nhost = desktop-7q2k9\n", Some(&presets()), &names());
        assert_eq!(head.lines().count(), 2);
        for private in ["aria", "Silva", "7q2k9", "Users", ":\\", "/"] {
            assert!(!head.contains(private), "{private} in {head}");
        }
        assert!(head.ends_with(&format!("preset at the start: high quality, ratings {}, kept no, first change draw_scale after 7 min", crate::ratings::revision())), "{head}");
        let mut log = format!("launcher plan: x\n{head}\n{}", start("20261228-072001"));
        for at in 1..=10 {
            log += &second(at, 16.7, 2400, 0.5, 4000);
        }
        log += "2026-12-28T07:21:30.000000Z  INFO larp_hle::settings::menu: settings: menu: upscaler fsr -> dlss, now\n";
        for at in 46..=55 {
            log += &second(at, 11.1, 2600, 0.2, 3000);
        }
        // F10's restart, with a head of its own as it might have: the first start's counts.
        log += &format!("{}\n", at_the_start("upscaler = xess\n", None, &names()));
        // By now: another upscaler, another preset.
        let sent = Given { settings: "upscaler = dlss\nframe_rate = 30\n", preset: "optimized", preset_kept: Some(true), preset_first_change: None, waited_min: Some(1441), ..given("crash", "crashed", "") };
        let s = sum(&log, &sent);
        assert_eq!(s["settings"], json!({"upscaler": "fsr", "frame_rate": "60", "gamma": "other"}));
        assert_eq!((&s["settings_at"], &s["preset"], &s["preset_ratings"]), (&json!("start"), &json!("high quality"), &json!(crate::ratings::revision())));
        assert_eq!((&s["preset_kept"], &s["preset_first_change"]), (&json!(false), &json!({"setting": "draw_scale", "minutes": 7})));
        assert_eq!((&s["parts"][0]["changed"], &s["parts"][1]["changed"], &s["waited_min"]), (&json!({}), &json!({"upscaler": "dlss"}), &json!(1441)));
        // Without the lines: as it is now, and said so.
        let s = sum(&start("20261228-072001"), &Given { waited_min: Some(-1), ..sent });
        assert_eq!((&s["settings"], &s["settings_at"], &s["preset"], &s["preset_kept"]), (&json!({"upscaler": "dlss", "frame_rate": "30"}), &json!("sent"), &json!("optimized"), &json!(true)));
        assert_eq!(s["waited_min"], Value::Null, "a clock put back says nothing");
        // All default is told from not known; and a start that did not know its preset does not lend the one of now.
        let s = sum(&format!("{}\n", at_the_start("upscaler = default\n", None, &names())), &sent);
        assert_eq!((&s["settings"], &s["settings_at"], &s["preset"], &s["preset_kept"]), (&Value::Null, &json!("start"), &Value::Null, &Value::Null));
        for (waited, said) in [(0, json!(0)), (9_999_999, json!(525_600))] {
            assert_eq!(sum("", &Given { waited_min: Some(waited), ..given("session", "closed", "") })["waited_min"], said);
        }
    }

    #[test]
    fn a_summary_fits_whatever_the_log_holds() {
        let mut log = start("20261228-072001");
        // Hundreds of warnings of their own kind, and many groups of settings.
        for n in 0..400u32 {
            let letters: String = (0..40).map(|i| char::from(b'g' + ((n >> (i % 9)) & 1) as u8 * 3 + (i % 7) as u8)).collect();
            log += &format!("2026-12-28T07:20:05.000000Z  WARN larp_gpu::host: {letters} {n:b} gave way\n");
        }
        for group in 0..38u32 {
            let from = 21 + group;
            log += &format!("2026-12-28T08:{from:02}:00.000000Z  INFO larp_hle::settings::menu: settings: menu: a_rather_long_setting_name_{group} off -> a rather long choice of it, now\n");
            for at in 20..40 {
                log += &second(0, 16.7, 2400, 0.5, 4000).replace("T07:21:00", &format!("T08:{from:02}:{at}"));
            }
        }
        let s = sum(&log, &given("session", "closed", ""));
        assert_eq!(s["warnings"], Value::Null, "the warnings go first");
        let parts = s["parts"].as_array().unwrap().len();
        assert!((1..12).contains(&parts), "{parts}");
        assert_eq!(s["run"], "20261228-072001");
    }

    #[test]
    fn it_stops_when_told_and_reads_a_log_cut_anywhere() {
        let mut log = start("20261228-072001");
        for at in 0..3000 {
            log += &second(at % 60, 16.7, 2400, 0.5, 4000);
        }
        let asked = std::cell::Cell::new(0);
        let stop = || {
            asked.set(asked.get() + 1);
            asked.get() >= 2
        };
        assert!(of(&mut log.as_bytes(), &given("session", "closed", ""), &names(), &stop).is_none());
        assert_eq!(asked.get(), 2, "asked every few thousand lines, not once at the end");
        // Cut in the middle of a line, of a colour code or of a character: no panic, and what was whole counts.
        let coloured = "\u{1b}[2m2026-12-28T07:20:03.700393Z\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m larp_gpu::caps: host can: adapter: 1002:731f é\n".repeat(3);
        for end in 0..coloured.len() {
            let _ = of(&mut &coloured.as_bytes()[..end], &given("session", "closed", ""), &names(), &|| false).unwrap();
        }
        assert_eq!(sum(&coloured, &given("session", "closed", ""))["card"], "1002:731f");
    }

    #[test]
    fn names_and_folders_are_taken_out() {
        let n = names();
        assert_eq!(n.strip("on MARIA's card, for maria silva; mariana stays"), "on <user>'s card, for <user>; mariana stays");
        assert_eq!(n.strip("pc desktop-7q2k9 up"), "pc <computer> up");
        assert_eq!(n.strip("é Maria é"), "é <user> é");
        assert_eq!(Names::of(&[(Some("al".into()), "<user>")]).strip("all is well, al"), "all is well, <user>");
        assert_eq!(Names::of(&[(Some("a".into()), "<user>")]).strip("a list"), "a list");
        assert_eq!(kind("no file C:\\Users\\Maria Silva\\game\\a.rpf was found", 90), "no file <path>");
        assert_eq!(kind("share \\\\nas\\maria\\x", 90), "share <path>");
        assert_eq!(kind("took 12.5 ms at 0x7ff6a1b2, id 0123456789abcdef, 3 of 40", 90), "took # ms at #, id #, # of #");
        assert_eq!(kind("ratio 16:9 kept", 90), "ratio #:# kept");
        for not in ["C:\\Users\\Maria", "a/b", "x: y", "for \"maria\"", "", &"x".repeat(49)] {
            assert_eq!(plain(not), None, "{not}");
        }
        assert_eq!(plain(" 1.0.15-beta-ab1 ").as_deref(), Some("1.0.15-beta-ab1"));
    }
}
