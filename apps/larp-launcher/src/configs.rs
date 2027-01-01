//! The player's own configs, the history of the settings before they were given a name, and which
//! preset or config is in use. No window here: `interior.rs` applies what this keeps.
//!
//! Two files beside `launcher.ini`, both the player's (an update leaves every `LumeVista.*` alone):
//! - `LumeVista.configs`: the named configs, what was applied last, and what an upload of the logs says
//!   of the presets ([`Shelf::said`]);
//! - `LumeVista.history`: the last [`STEPS`] states of the settings, and the one they are in.
//!
//! A state is the settings of [`KEYS`]: how the game looks and runs. The language, folders, keys,
//! the pad and the launcher's own options are the player's whatever config is in use, and are in
//! none of this; Ctrl+Z still takes a change of those back.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::profiles::Id;
use crate::settings::Settings;

/// The settings a config holds, in the order their changes are listed. Not `fg_queue`, which is
/// only turned on after its question, nor `title_options`, which comes with the console.
pub const KEYS: &[&str] = &[
    "graphics_api", "frame_rate", "real_frame_cap", "upscaler", "frame_generation", "sharpening", "fsr_version", "dlss_model",
    "draw_scale", "crowd_density", "traffic_density", "simple_light", "world_lod", "texture_detail", "stream_budget",
    "console", "resolution", "window_mode", "exposure",
    "pipelines_at_menu", "pipeline_wait", "shader_notice", "recording_threads", "async_compute", "cpu_reuse", "mesh_defer",
];

/// How many states the history keeps, the present one among them.
pub const STEPS: usize = 25;
/// How many configs there can be, and how long a name, in letters.
pub const CONFIGS: usize = 30;
pub const NAME_LEN: usize = 32;
/// A setting changed again within so many seconds is one change, from where it began: a slider
/// dragged, the wheel turned over a row.
const SWEEP: i64 = 2;

const CONFIGS_FILE: &str = "LumeVista.configs";
const HISTORY_FILE: &str = "LumeVista.history";

/// Settings by their keys.
pub type Values = BTreeMap<String, String>;

/// What the settings go by: a preset, or one of the player's configs. None of them is Custom.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Named {
    Preset(Id),
    Config(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    pub name: String,
    pub values: Values,
}

/// What was applied last. A preset with the values it had here then: with other numbers in a later
/// launcher, or while the card is not read yet, it is still what the player has.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Used {
    what: Named,
    #[serde(default)]
    values: Values,
}

/// The first preset applied on this PC: written once, and never again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct First {
    preset: Id,
    /// When, as a Unix time, and with which LumeGX.
    at: i64,
    version: String,
}

/// One setting that changed: its key, its value before and after.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Changed {
    pub key: String,
    pub old: String,
    pub new: String,
}

/// A state the settings were in, and the change that led to it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub id: u64,
    /// When, as a Unix time.
    pub at: i64,
    /// None: the state the history began with.
    #[serde(default)]
    pub changes: Vec<Changed>,
    /// What was in use before and after.
    #[serde(default)]
    pub from: Option<Named>,
    #[serde(default)]
    pub to: Option<Named>,
    pub values: Values,
}

/// Why a name was not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    Empty,
    /// Another config has it: it can be replaced.
    Taken,
    /// A preset's, or "Custom", in one of the launcher's languages.
    Preset,
    /// There are [`CONFIGS`] already.
    Full,
    /// What was to be saved or changed is no longer there.
    Gone,
    /// The file could not be read or written; nothing was changed.
    Disk,
}

/// The state `s` is in.
pub fn values_of(s: &Settings) -> Values {
    KEYS.iter().map(|k| ((*k).to_owned(), s.get(k).to_owned())).collect()
}

/// Whether `s` has all of `values` (what is not in [`KEYS`] any more does not count).
fn holds(s: &Settings, values: &Values) -> bool {
    values.iter().all(|(k, v)| !KEYS.contains(&k.as_str()) || s.get(k) == v)
}

/// What `values` would change in `s`, in the order of [`KEYS`]. Nothing else is ever changed by
/// them, whatever a file names.
pub fn diff(s: &Settings, values: &Values) -> Vec<Changed> {
    let changed = |k: &&str| values.get(*k).filter(|v| s.get(k) != *v).map(|v| Changed { key: (*k).to_owned(), old: s.get(k).to_owned(), new: v.clone() });
    KEYS.iter().filter_map(changed).collect()
}

/// A name as it is kept: one line, no spaces around it, [`NAME_LEN`] letters at most.
pub fn tidy_name(name: &str) -> String {
    let words = name.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    words.chars().take(NAME_LEN).collect::<String>().trim_end().to_owned()
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Whether the name would be taken for a preset's, whatever language the launcher is in later.
fn reserved(name: &str) -> bool {
    let theirs = crate::profiles::all().iter().map(|p| p.name).chain(["prof_custom"]);
    theirs.into_iter().any(|key| crate::texts::Lang::ALL.iter().any(|l| same_name(name, crate::texts::text(*l, key))))
}

/// The file's JSON; none where there is none yet. One that makes no sense is set aside, not lost.
fn read(path: &Path) -> io::Result<Option<Value>> {
    match std::fs::read(path) {
        Ok(bytes) => {
            let value = serde_json::from_slice::<Value>(&bytes).ok().filter(Value::is_object);
            if value.is_none() {
                let mut aside = path.as_os_str().to_owned();
                aside.push(".bad");
                std::fs::rename(path, aside)?;
            }
            Ok(value)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// The parts of a list that can be read: one that cannot does not take the others with it.
fn each<T: serde::de::DeserializeOwned>(list: &Value) -> Vec<T> {
    list.as_array().into_iter().flatten().filter_map(|v| T::deserialize(v).ok()).collect()
}

/// The day of a Unix time in UTC: "2026-12-29".
fn day_of(at: i64) -> String {
    // (The civil calendar, in years that start in March.)
    let days = at.div_euclid(86_400) + 719_468;
    let (era, day) = (days.div_euclid(146_097), days.rem_euclid(146_097));
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let in_year = day - (365 * year + year / 4 - year / 100);
    let month = (5 * in_year + 2) / 153;
    let (d, m) = (in_year - (153 * month + 2) / 5 + 1, if month < 10 { month + 3 } else { month - 9 });
    format!("{:04}-{m:02}-{d:02}", year + era * 400 + i64::from(m <= 2))
}

/// The configs, the history, and what is in use.
#[derive(Default)]
pub struct Shelf {
    /// The launcher's folder; none until it is opened.
    dir: Option<PathBuf>,
    configs: Vec<Config>,
    used: Option<Used>,
    first: Option<First>,
    /// What the preset applied last had set here. (`used` is another's once a config is applied or saved.)
    preset: Option<Values>,
    /// The settings are an earlier release's, and nothing was applied since; none until that is known.
    kept: Option<bool>,
    /// There was a `launcher.ini` before this start.
    had_settings: bool,
    /// The oldest first.
    steps: Vec<Step>,
    /// The state the settings were last seen in, and what was in use then.
    now: Values,
    name: Option<Named>,
    /// A preset or config was just applied: the change of it stands by itself.
    whole: bool,
    /// A sweep's last value is not in the file yet.
    unsaved: bool,
}

impl Shelf {
    // ---- the files ----

    /// `had_settings`: the launcher found a `launcher.ini` as it started, before it wrote any.
    pub fn new(had_settings: bool) -> Shelf {
        Shelf { had_settings, ..Shelf::default() }
    }
    /// Reads what is kept in the launcher's folder, once; the settings are `s` now.
    pub fn open(&mut self, dir: &Path, s: &Settings, at: i64) {
        if self.dir.is_some() {
            return;
        }
        self.dir = Some(dir.to_owned());
        // (Not to be read now: looked at again before anything is written.)
        if self.read_configs().is_ok() && self.kept.is_none() {
            // The first start of a release that writes this down.
            self.kept = Some(self.had_settings && self.used.is_none());
            let _ = self.write_configs();
        }
        let _ = self.read_steps();
        if self.steps.is_empty() {
            self.now = values_of(s);
            self.name = self.in_use(s, None);
            self.push(Vec::new(), None, self.name.clone(), at);
            let _ = self.write_steps();
        } else {
            // As the last window left them; what changed since (in F10, say) is a change like any other.
            let mut then = s.clone();
            for (k, v) in &self.now {
                then.set(k, v.as_str());
            }
            self.name = self.in_use(&then, None);
        }
    }
    fn file(&self, name: &str) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join(name))
    }
    fn read_configs(&mut self) -> io::Result<()> {
        let Some(path) = self.file(CONFIGS_FILE) else { return Ok(()) };
        let kept = read(&path)?.unwrap_or_default();
        self.configs = each(&kept["configs"]);
        self.used = Used::deserialize(&kept["used"]).ok();
        // (What is known here is not forgotten with a file that was taken away.)
        self.first = First::deserialize(&kept["first"]).ok().or(self.first.take());
        self.preset = Values::deserialize(&kept["preset"]).ok().or(self.preset.take());
        self.kept = kept["kept"].as_bool().or(self.kept);
        Ok(())
    }
    fn write_configs(&self) -> io::Result<()> {
        let Some(path) = self.file(CONFIGS_FILE) else { return Ok(()) };
        let text = serde_json::to_vec_pretty(&json!({ "configs": self.configs, "used": self.used, "first": self.first, "preset": self.preset, "kept": self.kept }))?;
        crate::paths::write_whole(&path, text)
    }
    fn read_steps(&mut self) -> io::Result<()> {
        let Some(path) = self.file(HISTORY_FILE) else { return Ok(()) };
        let kept = read(&path)?.unwrap_or_default();
        let (steps, now) = (each::<Step>(&kept["steps"]), Values::deserialize(&kept["now"]).ok());
        if let Some(now) = now.or_else(|| steps.last().map(|s| s.values.clone())) {
            (self.steps, self.now) = (steps, now);
        }
        Ok(())
    }
    fn write_steps(&mut self) -> io::Result<()> {
        self.unsaved = false;
        let Some(path) = self.file(HISTORY_FILE) else { return Ok(()) };
        crate::paths::write_whole(&path, serde_json::to_vec(&json!({ "now": self.now, "steps": self.steps }))?)
    }
    /// Changes the configs as the file has them now, which another window may have written to. Where
    /// it cannot be read or written, they stay as they were.
    fn change<T>(&mut self, by: impl FnOnce(&mut Self) -> Result<T, Refused>) -> Result<T, Refused> {
        self.read_configs().map_err(|_| Refused::Disk)?;
        let was = (self.configs.clone(), self.used.clone(), self.first.clone(), self.preset.clone(), self.kept);
        let done = by(self)?;
        if self.write_configs().is_err() {
            (self.configs, self.used, self.first, self.preset, self.kept) = was;
            return Err(Refused::Disk);
        }
        Ok(done)
    }

    // ---- what is in use ----

    /// What `s` goes by: what was applied last while its values are all there, else the preset they
    /// happen to be (`preset`, by [`crate::profiles::detect`]), else a config they are; or Custom.
    pub fn in_use(&self, s: &Settings, preset: Option<Id>) -> Option<Named> {
        let used = self.used.as_ref().filter(|u| match &u.what {
            Named::Preset(_) => !u.values.is_empty() && holds(s, &u.values),
            Named::Config(name) => self.config(name).is_some_and(|c| holds(s, &c.values)),
        });
        used.map(|u| u.what.clone())
            .or_else(|| preset.map(Named::Preset))
            .or_else(|| self.configs.iter().find(|c| holds(s, &c.values)).map(|c| Named::Config(c.name.clone())))
    }
    /// `what` was applied at `at` by LumeGX `version`, and set `values`. Said before the settings are
    /// looked at again.
    pub fn using(&mut self, what: Named, values: Values, at: i64, version: &str) {
        self.whole = true;
        let _ = self.change(|shelf| {
            shelf.kept = Some(false);
            if let Named::Preset(preset) = what {
                shelf.first.get_or_insert_with(|| First { preset, at, version: version.to_owned() });
                shelf.preset = Some(values.clone());
            }
            shelf.used = Some(Used { what, values });
            Ok(())
        });
    }

    /// What an upload of the logs says of the presets: which is in use, which was the first, and which
    /// settings (their keys alone) are not as the preset applied last had them. No config's name, no value.
    pub fn said(&self, s: &Settings, preset: Option<Id>) -> crate::support::Presets {
        let word = |id: Id| match id {
            Id::Optimized => "optimized",
            Id::Balanced => "balanced",
            Id::High => "high quality",
        };
        let in_use = match self.in_use(s, preset) {
            _ if self.kept == Some(true) => "kept from before",
            Some(Named::Preset(id)) => word(id),
            Some(Named::Config(_)) | None => "custom",
        };
        // (Of a file anyone can write into: no more than a version can be.)
        let version = |v: &str| v.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-')).take(24).collect::<String>();
        let first = self.first.as_ref().map(|f| format!("{}, {}, {}", word(f.preset), day_of(f.at), version(&f.version)));
        let changed = self.preset.as_ref().map(|values| diff(s, values)).unwrap_or_default();
        let changed: Vec<String> = changed.into_iter().map(|c| c.key).collect();
        // Whether a preset that was applied is still as it was; nothing to say where none was, or the settings are from before.
        let kept = self.preset.as_ref().filter(|_| self.kept != Some(true)).map(|_| changed.is_empty());
        // What was changed first after the preset applied last, of what it sets, and how many minutes after: as
        // far as the history, which keeps the last [`STEPS`] changes, still has both.
        let first_change = self.preset.as_ref().filter(|_| kept == Some(false)).and_then(|preset| {
            // (A change of what the preset does not set leaves it in use: the step that led into it is the one.)
            let applied = self.steps.iter().rposition(|step| matches!(step.to, Some(Named::Preset(_))) && step.from != step.to)?;
            let after = self.steps[applied + 1..].iter().find_map(|step| Some((step.changes.iter().find(|c| preset.contains_key(&c.key))?, step.at)))?;
            Some((after.0.key.clone(), (after.1 - self.steps[applied].at).max(0) / 60))
        });
        crate::support::Presets { in_use, first, changed, ratings: crate::ratings::revision(), kept, first_change }
    }

    // ---- the configs ----

    pub fn configs(&self) -> &[Config] {
        &self.configs
    }
    pub fn config(&self, name: &str) -> Option<&Config> {
        self.configs.iter().find(|c| same_name(&c.name, name))
    }
    /// Whether a config can be called `name` (`but`: the one that is being renamed). The name as it
    /// is kept.
    pub fn check_name(&self, name: &str, but: Option<&str>) -> Result<String, Refused> {
        let name = tidy_name(name);
        if name.is_empty() {
            return Err(Refused::Empty);
        }
        if reserved(&name) {
            return Err(Refused::Preset);
        }
        if self.config(&name).is_some_and(|c| !but.is_some_and(|b| same_name(b, &c.name))) {
            return Err(Refused::Taken);
        }
        Ok(name)
    }
    /// Keeps the state of a line of the history as a config; `replace` one of that name. The
    /// present state goes by that name from here on.
    #[cfg(test)]
    pub fn save_as(&mut self, step: u64, name: &str, replace: bool) -> Result<(), Refused> {
        let values = self.step(step).ok_or(Refused::Gone)?.values.clone();
        self.keep(values, name, replace)
    }
    /// Keeps the settings as they are now as a config, every one of them; `replace` one of that name.
    /// (They need no line of the history: a new install has none.)
    pub fn save_now(&mut self, name: &str, replace: bool) -> Result<(), Refused> {
        if self.now.is_empty() {
            return Err(Refused::Gone);
        }
        self.keep(self.now.clone(), name, replace)
    }
    fn keep(&mut self, values: Values, name: &str, replace: bool) -> Result<(), Refused> {
        let present = values == self.now;
        self.change(|shelf| {
            let name = match shelf.check_name(name, None) {
                Err(Refused::Taken) if replace => tidy_name(name),
                name => name?,
            };
            let full = shelf.configs.len() >= CONFIGS;
            match shelf.configs.iter_mut().find(|c| same_name(&c.name, &name)) {
                Some(c) => *c = Config { name: name.clone(), values },
                None if full => return Err(Refused::Full),
                None => shelf.configs.push(Config { name: name.clone(), values }),
            }
            if present {
                shelf.used = Some(Used { what: Named::Config(name.clone()), values: Values::new() });
                shelf.name = Some(Named::Config(name));
            }
            Ok(())
        })
    }
    pub fn rename(&mut self, old: &str, new: &str) -> Result<(), Refused> {
        self.change(|shelf| {
            let new = shelf.check_name(new, Some(old))?;
            let config = shelf.configs.iter_mut().find(|c| same_name(&c.name, old)).ok_or(Refused::Gone)?;
            config.name.clone_from(&new);
            for named in [shelf.used.as_mut().map(|u| &mut u.what), shelf.name.as_mut()].into_iter().flatten() {
                if matches!(named, Named::Config(n) if same_name(n, old)) {
                    *named = Named::Config(new.clone());
                }
            }
            Ok(())
        })
    }
    /// The settings stay as they are.
    pub fn delete(&mut self, name: &str) -> Result<(), Refused> {
        self.change(|shelf| {
            let at = shelf.configs.iter().position(|c| same_name(&c.name, name)).ok_or(Refused::Gone)?;
            shelf.configs.remove(at);
            let its = |named: &Named| matches!(named, Named::Config(n) if same_name(n, name));
            shelf.used.take_if(|u| its(&u.what));
            shelf.name.take_if(|n| its(n));
            Ok(())
        })
    }

    // ---- the history ----

    /// The newest first.
    pub fn steps(&self) -> impl Iterator<Item = &Step> {
        self.steps.iter().rev()
    }
    pub fn step(&self, id: u64) -> Option<&Step> {
        self.steps.iter().find(|s| s.id == id)
    }
    /// The line the settings are at. After going back it is not the newest: what came after stays,
    /// until it is too old, and can be gone to again.
    pub fn present(&self) -> Option<u64> {
        self.steps().find(|s| s.values == self.now).map(|s| s.id)
    }
    /// Whether [`Shelf::look`] has something to write down: `s` is in another state than when it
    /// was last seen, or something was applied.
    pub fn differs(&self, s: &Settings) -> bool {
        self.whole || KEYS.iter().any(|k| self.now.get(*k).map(String::as_str) != Some(s.get(k)))
    }
    fn push(&mut self, changes: Vec<Changed>, from: Option<Named>, to: Option<Named>, at: i64) {
        let id = self.steps.iter().map(|s| s.id).max().unwrap_or(0) + 1;
        self.steps.push(Step { id, at, changes, from, to, values: self.now.clone() });
    }
    /// The settings changed to `s` (`preset`: the one these values are): a line more, and the state
    /// before it is in the history too, whatever it was.
    pub fn look(&mut self, s: &Settings, preset: Option<Id>, at: i64) {
        let whole = std::mem::take(&mut self.whole);
        let to = self.in_use(s, preset);
        if !self.differs(s) {
            self.name = to;
            return;
        }
        let new = values_of(s);
        if !self.unsaved {
            let (before, name) = (self.now.clone(), self.name.clone());
            // Another window may have written the same change down.
            if self.read_steps().is_ok() && self.now == new && self.present().is_some() {
                self.name = to;
                return;
            }
            (self.now, self.name) = (before, name);
        }
        if self.present().is_none() {
            self.push(Vec::new(), None, self.name.clone(), at);
        }
        let changes: Vec<Changed> = KEYS
            .iter()
            .filter(|k| self.now.get(**k) != new.get(**k))
            .map(|k| Changed { key: (*k).to_owned(), old: self.now.get(*k).cloned().unwrap_or_default(), new: new[*k].clone() })
            .collect();
        let before = std::mem::replace(&mut self.now, new);
        let from = std::mem::replace(&mut self.name, to.clone());
        // On from the last change, of the same setting, a moment ago.
        if let ([change], Some(last)) = (changes.as_slice(), self.steps.last_mut())
            && let [was] = last.changes.as_mut_slice()
            && !whole && last.to.is_none() && was.key == change.key && last.values == before && (0..=SWEEP).contains(&(at - last.at))
        {
            if was.old == change.new {
                self.steps.pop();
            } else {
                was.new.clone_from(&change.new);
                (last.at, last.to) = (at, to);
                last.values.clone_from(&self.now);
            }
            self.unsaved = true;
            return;
        }
        self.push(changes, from, to, at);
        // The oldest make way, but for the state just left.
        while self.steps.len() > STEPS {
            let at = self.steps.iter().position(|s| s.values != before).unwrap_or(0);
            self.steps.remove(at);
        }
        let _ = self.write_steps();
    }
    /// The settings were put to a state they had before (undone, done again, gone back to): that is
    /// no change of its own. One that is not in the history is.
    pub fn moved(&mut self, s: &Settings, preset: Option<Id>, at: i64) {
        let new = values_of(s);
        if !self.steps.iter().any(|step| step.values == new) {
            return self.look(s, preset, at);
        }
        self.name = self.in_use(s, preset);
        if self.now != new {
            self.now = new;
            let _ = self.write_steps();
        }
    }
    /// Writes down where a slider came to rest. Nearly always nothing to do.
    pub fn settle(&mut self, at: i64) {
        if self.unsaved && self.steps.last().is_none_or(|s| at - s.at > SWEEP) {
            let _ = self.write_steps();
        }
    }
}

/// The words of the presets' pop-up and of the line that names what is in use, in Spanish,
/// Portuguese and English; the other languages are in `texts_more.rs`. Shown by `App::named`.
pub mod words {
    use crate::finder::Name::{self, Own};

    pub const HEADING: Name = Own("Preajustes elegidos para tu PC", "Predefinições escolhidas para o seu PC", "Presets chosen for your PC");
    pub const PRESET: Name = Own("Preajuste", "Predefinição", "Preset");
    pub const BEST_FIT: Name = Own("El más adecuado", "Mais adequada", "Best fit");
    /// The two columns of a preset's line: `{0}` is "60%".
    pub const DRAW: Name = Own("distancia de dibujo {0}", "distância de desenho {0}", "draw distance {0}");
    pub const TEXTURES: [Name; 3] = [
        Own("texturas completas", "texturas completas", "full textures"),
        Own("texturas 1 menos", "texturas 1 abaixo", "textures 1 lower"),
        Own("texturas 2 menos", "texturas 2 abaixo", "textures 2 lower"),
    ];
    pub const NO_CHANGE: Name = Own("Igual que ahora", "Igual a agora", "Same settings as now");
    pub const ONE_CHANGES: Name = Own(
        "Cambia 1 ajuste. Nada cambia hasta que lo apliques.",
        "1 ajuste muda. Nada muda até você aplicar.",
        "1 setting changes. Nothing changes until you apply it.",
    );
    pub const SOME_CHANGE: Name = Own(
        "Cambian {0} ajustes. Nada cambia hasta que lo apliques.",
        "{0} ajustes mudam. Nada muda até você aplicar.",
        "{0} settings change. Nothing changes until you apply it.",
    );
    pub const KEEP_MINE: Name = Own("Dejar lo mío", "Manter os meus", "Keep mine");
    /// `{0}` is the preset's or config's name.
    pub const APPLY: Name = Own("Aplicar {0}", "Aplicar {0}", "Apply {0}");
    pub const CONFIGS: Name = Own("Tus perfiles", "Seus perfis", "Your profiles");
    pub const NO_CONFIGS: Name = Own(
        "Todavía ninguna. «Guardar actual» pone nombre a lo que tienes ahora.",
        "Nenhuma ainda. “Salvar atual” dá um nome ao que você tem agora.",
        "None yet. “Save current” gives the settings you have now a name.",
    );
    pub const RENAME: Name = Own("Cambiar nombre", "Renomear", "Rename");
    pub const DELETE: Name = Own("Eliminar", "Excluir", "Delete");
    pub const DELETE_ASK: Name = Own(
        "¿Eliminar «{0}»? Tus ajustes actuales no cambian.",
        "Excluir “{0}”? Os ajustes atuais não mudam.",
        "Delete “{0}”? The settings you have now stay.",
    );
    pub const HISTORY: Name = Own("Historial de cambios de ajustes", "Histórico de alterações de ajustes", "Setting change history");
    pub const NOW: Name = Own("Ahora", "Agora", "Now");
    pub const GO_BACK: Name = Own("Volver", "Voltar", "Go back");
    pub const SAVE_AS: Name = Own("Guardar actual", "Salvar atual", "Save current");
    /// The settings of now, where no preset and no config has them; and what "Save current" keeps.
    pub const CUSTOM: Name = Own("Personalizado, sin guardar", "Personalizado, não salvo", "Custom, unsaved");
    pub const SAVES_ALL: Name = Own("Todos los ajustes, como están ahora", "Todos os ajustes, como estão agora", "Every setting, as it is now");
    pub const OVERWRITE: Name = Own("Sobrescribir con los ajustes actuales", "Sobrescrever com os ajustes atuais", "Overwrite with current settings");
    /// `{0}` is the config's name.
    pub const OVERWRITE_ASK: Name = Own("¿Reemplazar «{0}» por los ajustes que tienes ahora?", "Substituir “{0}” pelos ajustes que você tem agora?", "Replace “{0}” with the settings you have now?");
    pub const SAVE: Name = Own("Guardar", "Salvar", "Save");
    pub const REPLACE: Name = Own("Reemplazar", "Substituir", "Replace");
    pub const CANCEL: Name = Own("Cancelar", "Cancelar", "Cancel");
    pub const NAME_HINT: Name = Own("Nombre del perfil", "Nome do perfil", "Name of the profile");
    /// A line of the history that several settings changed in, and the one it began with.
    pub const SEVERAL: Name = Own("{0} ajustes", "{0} ajustes", "{0} settings");
    pub const BEGAN: Name = Own("Punto de partida", "Ponto de partida", "Starting point");
    pub const TAKEN: Name = Own("Ya hay un perfil con ese nombre.", "Já existe um perfil com esse nome.", "There is already a profile with this name.");
    pub const PRESETS_NAME: Name = Own("Ese nombre es de un preajuste.", "Esse nome é de uma predefinição.", "This name belongs to a preset.");
    pub const EMPTY: Name = Own("Escribe un nombre.", "Digite um nome.", "Type a name.");
    pub const FULL: Name = Own("Caben {0} perfiles. Elimina uno antes.", "Cabem {0} perfis. Exclua um antes.", "There is room for {0} profiles. Delete one first.");
    pub const GONE: Name = Own("Ya no está.", "Não está mais aqui.", "It is no longer there.");
    pub const DISK: Name = Own("No se pudo guardar. No cambió nada.", "Não foi possível salvar. Nada mudou.", "It could not be saved. Nothing was changed.");

    #[cfg(test)]
    pub const ALL: &[Name] = &[
        HEADING, PRESET, BEST_FIT, DRAW, TEXTURES[0], TEXTURES[1], TEXTURES[2], NO_CHANGE, ONE_CHANGES,
        SOME_CHANGE, KEEP_MINE, APPLY, CONFIGS, NO_CONFIGS, RENAME, DELETE, DELETE_ASK, HISTORY, NOW, GO_BACK, SAVE_AS, CUSTOM, SAVES_ALL, OVERWRITE, OVERWRITE_ASK, SAVE, REPLACE, CANCEL,
        NAME_HINT, SEVERAL, BEGAN, TAKEN, PRESETS_NAME, EMPTY, FULL, GONE, DISK,
    ];
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lumegx-configs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
    fn opened(dir: &Path, s: &Settings, at: i64) -> Shelf {
        let mut shelf = Shelf::default();
        shelf.open(dir, s, at);
        shelf
    }
    /// Changes a setting, and has it looked at.
    fn set(shelf: &mut Shelf, s: &mut Settings, key: &str, value: &str, at: i64) {
        s.set(key, value);
        shelf.look(s, None, at);
    }
    /// The settings as a line of the history has them.
    fn back(shelf: &mut Shelf, s: &mut Settings, id: u64, at: i64) {
        for c in diff(s, &shelf.step(id).unwrap().values.clone()) {
            s.set(&c.key, c.new);
        }
        shelf.moved(s, None, at);
    }
    fn preset(shelf: &mut Shelf, s: &mut Settings, id: Id, at: i64) {
        let here = crate::profiles::Here::default();
        let values = crate::profiles::resolve(crate::profiles::profile(id), s, &here);
        crate::profiles::apply(s, id, &here);
        shelf.using(Named::Preset(id), values.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(), at, "1.0.17");
        shelf.look(s, None, at);
    }

    #[test]
    fn a_state_holds_the_games_settings_and_nothing_personal() {
        for key in KEYS {
            assert!(crate::settings::DEFAULTS.iter().any(|(k, _)| k == key), "{key}");
        }
        for key in ["language", "game_dir", "keyboard", "input", "extra", "share_logs", "fg_queue", "discord", "title_options", "theme"] {
            assert!(!KEYS.contains(&key), "{key}");
        }
        for p in crate::profiles::all() {
            assert!(p.values.iter().all(|(k, _)| KEYS.contains(k)), "{}", p.name);
        }
        // A file that names something else changes nothing of it.
        let values = Values::from([("extra".to_owned(), "LARP_X=1".to_owned()), ("frame_rate".to_owned(), "30".to_owned())]);
        let changes = diff(&Settings::default(), &values);
        assert_eq!(changes, [Changed { key: "frame_rate".into(), old: "60".into(), new: "30".into() }]);
    }

    #[test]
    fn what_is_in_use_goes_with_the_values() {
        let dir = folder("in-use");
        let mut s = Settings::default();
        let mut shelf = opened(&dir, &s, 100);
        assert_eq!(shelf.in_use(&s, None), None, "Custom");
        preset(&mut shelf, &mut s, Id::Balanced, 110);
        let balanced = Some(Named::Preset(Id::Balanced));
        assert_eq!(shelf.in_use(&s, None), balanced);
        // One change is Custom; changed back it is the preset again. What it does not set is no matter.
        let rate = s.get("frame_rate").to_owned();
        set(&mut shelf, &mut s, "frame_rate", "40", 120);
        assert_eq!(shelf.in_use(&s, None), None);
        set(&mut shelf, &mut s, "frame_rate", &rate, 130);
        assert_eq!(shelf.in_use(&s, None), balanced);
        set(&mut shelf, &mut s, "resolution", "1920x1080", 140);
        assert_eq!(shelf.in_use(&s, None), balanced);
        // Kept for the next start, where the card is not read yet.
        assert_eq!(opened(&dir, &s, 150).in_use(&s, None), balanced);
        // A config is its every value.
        let now = shelf.present().unwrap();
        shelf.save_as(now, "Everyday", false).unwrap();
        assert_eq!(shelf.in_use(&s, None), Some(Named::Config("Everyday".into())));
        set(&mut shelf, &mut s, "resolution", "2560x1440", 160);
        assert_eq!(shelf.in_use(&s, None), None);
        assert_eq!(shelf.in_use(&s, Some(Id::Balanced)), balanced, "still what the preset sets");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_day_is_written_as_the_calendar_has_it() {
        for (at, day) in [(0, "1970-01-01"), (951_782_400, "2000-02-29"), (1_798_502_399, "2026-12-28"), (1_798_502_400, "2026-12-29"), (1_798_761_600, "2027-01-01"), (-1, "1969-12-31")] {
            assert_eq!(day_of(at), day, "{at}");
        }
    }

    /// What an upload says of the presets, from the first start after an update on.
    #[test]
    fn an_upload_knows_the_preset_in_use_the_first_one_and_what_changed_since() {
        const DAY: i64 = 1_798_502_400;
        let dir = folder("said");
        let open = |s: &Settings, had: bool| {
            let mut shelf = Shelf::new(had);
            shelf.open(&dir, s, DAY);
            shelf
        };
        let of = |shelf: &Shelf, s: &Settings| {
            let p = shelf.said(s, None);
            (p.in_use, p.first.unwrap_or_default(), p.changed.join(" "))
        };
        let said = |in_use, first: &str, changed: &str| (in_use, first.to_owned(), changed.to_owned());
        // An update: the settings are the player's from before, also once one was changed by hand or they got a name.
        let mut s = Settings::default();
        s.set("draw_scale", "60%");
        let mut shelf = open(&s, true);
        assert_eq!(of(&shelf, &s), said("kept from before", "", ""));
        assert_eq!(shelf.said(&s, None).kept, None);
        set(&mut shelf, &mut s, "frame_rate", "40", DAY);
        let now = shelf.present().unwrap();
        shelf.save_as(now, "Maria's own", false).unwrap();
        let mut shelf = open(&s, true);
        assert_eq!(of(&shelf, &s), said("kept from before", "", ""));
        // A preset, then two settings of it and one it does not set.
        preset(&mut shelf, &mut s, Id::Optimized, DAY);
        const FIRST: &str = "optimized, 2026-12-29, 1.0.17";
        assert_eq!(of(&shelf, &s), said("optimized", FIRST, ""));
        assert_eq!((shelf.said(&s, None).kept, shelf.said(&s, None).first_change), (Some(true), None));
        // (The one it does not set comes first, and is not the first change of the preset.)
        set(&mut shelf, &mut s, "resolution", "1920x1080", DAY + 300);
        set(&mut shelf, &mut s, "traffic_density", "50%", DAY + 610);
        set(&mut shelf, &mut s, "sharpening", "0.6", DAY + 620);
        assert_eq!((shelf.said(&s, None).kept, shelf.said(&s, None).first_change), (Some(false), Some(("traffic_density".to_owned(), 10))));
        // (With no upscaler on this made-up PC the sharpening is not the preset's.)
        assert_eq!(of(&shelf, &s), said("custom", FIRST, "traffic_density"));
        // Kept over a restart, and by a state that got a name: which is never told.
        let now = shelf.present().unwrap();
        shelf.save_as(now, "Maria's evening", false).unwrap();
        let mut shelf = open(&s, true);
        assert_eq!(shelf.in_use(&s, None), Some(Named::Config("Maria's evening".into())));
        assert_eq!(of(&shelf, &s), said("custom", FIRST, "traffic_density"));
        assert_eq!((shelf.said(&s, None).kept, shelf.said(&s, None).first_change), (Some(false), Some(("traffic_density".to_owned(), 10))), "over a restart too");
        // Another preset later: the first stays the first.
        preset(&mut shelf, &mut s, Id::High, DAY + 90_000);
        assert_eq!(of(&open(&s, true), &s), said("high quality", FIRST, ""));
        assert_eq!((shelf.said(&s, None).kept, shelf.said(&s, None).first_change), (Some(true), None), "of the preset applied last");
        assert_eq!(shelf.said(&s, None).ratings, crate::ratings::revision());
        assert!(!format!("{:?}", shelf.said(&s, None)).contains("Maria"));
        std::fs::remove_dir_all(&dir).unwrap();

        // A new install: nothing is from before, and nothing was applied.
        std::fs::create_dir_all(&dir).unwrap();
        let s = Settings::default();
        assert_eq!(of(&open(&s, false), &s), said("custom", "", ""));
        assert_eq!(open(&s, false).said(&s, None).kept, None, "no preset was applied: nothing to keep");
        assert_eq!(of(&open(&s, true), &s), said("custom", "", ""), "asked once, at the first start");
        // A config applied is the player's choice too.
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let mut shelf = open(&s, true);
        shelf.using(Named::Config("x".into()), Values::new(), DAY, "1.0.17");
        assert_eq!(of(&open(&s, true), &s), said("custom", "", ""));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn configs_are_saved_renamed_applied_and_deleted_in_the_file() {
        let dir = folder("configs");
        let mut s = Settings::default();
        s.set("resolution", "1920x1080");
        let mut shelf = opened(&dir, &s, 100);
        let first = shelf.present().unwrap();
        shelf.save_as(first, "  Smooth \n driving ", false).unwrap();
        set(&mut shelf, &mut s, "frame_rate", "30", 200);
        let second = shelf.present().unwrap();
        // One name, one config, however it is written; and none of a preset's.
        assert_eq!(shelf.save_as(second, "smooth DRIVING", false), Err(Refused::Taken));
        assert_eq!(shelf.save_as(second, " \t ", false), Err(Refused::Empty));
        for theirs in ["balanced", "Custom", "Hohe Qualität", "自定义"] {
            assert_eq!(shelf.save_as(second, theirs, true), Err(Refused::Preset), "{theirs}");
        }
        assert_eq!(shelf.save_as(999, "x", false), Err(Refused::Gone));
        shelf.save_as(second, "Best picture", false).unwrap();
        shelf.rename("best picture", "Best Picture").unwrap();
        assert_eq!(shelf.rename("Best Picture", "Smooth driving"), Err(Refused::Taken));
        shelf.rename("Best Picture", "Calm").unwrap();
        assert_eq!(shelf.in_use(&s, None), Some(Named::Config("Calm".into())), "the name goes along");
        // The next window has them, and applying one gives back every value.
        let mut again = opened(&dir, &s, 300);
        assert_eq!(again.configs().iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Smooth driving", "Calm"]);
        let values = again.config("Smooth driving").unwrap().values.clone();
        assert_eq!(diff(&s, &values).len(), 1);
        for c in diff(&s, &values) {
            s.set(&c.key, c.new);
        }
        assert_eq!((s.get("frame_rate"), s.get("resolution")), ("60", "1920x1080"));
        again.using(Named::Config("Smooth driving".into()), Values::new(), 310, "1.0.17");
        again.look(&s, None, 310);
        assert_eq!(again.in_use(&s, None), Some(Named::Config("Smooth driving".into())));
        // Two windows: what the other one deleted is not brought back by this one's next save.
        shelf.delete("Calm").unwrap();
        assert_eq!(shelf.delete("Calm"), Err(Refused::Gone));
        let at = again.present().unwrap();
        again.save_as(at, "Third", false).unwrap();
        assert_eq!(again.configs().iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Smooth driving", "Third"]);
        // Saved over, on being asked.
        again.save_as(second, "third", true).unwrap();
        assert_eq!(again.config("Third").unwrap().values["frame_rate"], "30");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn names_and_configs_have_an_end() {
        let dir = folder("limits");
        let mut shelf = opened(&dir, &Settings::default(), 1);
        let now = shelf.present().unwrap();
        assert_eq!(tidy_name(&"é".repeat(50)).chars().count(), NAME_LEN);
        for n in 0..CONFIGS {
            shelf.save_as(now, &format!("n {n}"), false).unwrap();
        }
        assert_eq!(shelf.save_as(now, "one more", false), Err(Refused::Full));
        shelf.save_as(now, "n 3", true).unwrap();
        assert_eq!(shelf.configs().len(), CONFIGS);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_that_makes_no_sense_is_set_aside_and_a_bad_config_leaves_the_others() {
        let dir = folder("bad");
        let path = dir.join(CONFIGS_FILE);
        std::fs::write(&path, r#"{"configs":[{"name":"A","values":{"frame_rate":"30"}},{"name":7}],"used":{"what":{"preset":"newer"}}}"#).unwrap();
        let shelf = opened(&dir, &Settings::default(), 1);
        assert_eq!((shelf.configs().len(), shelf.used.is_none()), (1, true));
        std::fs::write(&path, "half of a fi").unwrap();
        let mut shelf = opened(&dir, &Settings::default(), 2);
        let now = shelf.present().unwrap();
        shelf.save_as(now, "B", false).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("LumeVista.configs.bad")).unwrap(), "half of a fi");
        assert_eq!(opened(&dir, &Settings::default(), 3).configs().len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_history_goes_back_and_forth_and_over_restarts() {
        let dir = folder("history");
        let mut s = Settings::default();
        let mut shelf = opened(&dir, &s, 100);
        let start = s.clone();
        set(&mut shelf, &mut s, "texture_detail", "1 level down", 200);
        let lower = s.clone();
        set(&mut shelf, &mut s, "frame_rate", "30", 300);
        // (Not one of the game's: no line.)
        set(&mut shelf, &mut s, "language", "fr", 310);
        let lines: Vec<(u64, i64, Vec<Changed>)> = shelf.steps().map(|s| (s.id, s.at, s.changes.clone())).collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].1, 300);
        assert_eq!(lines[0].2, [Changed { key: "frame_rate".into(), old: "60".into(), new: "30".into() }]);
        assert!(lines[2].2.is_empty(), "what it began with");
        assert_eq!(shelf.present(), Some(lines[0].0));
        // Back: as it was at that line, with no line more, and what came after can be gone to again.
        back(&mut shelf, &mut s, lines[1].0, 400);
        assert_eq!(values_of(&s), values_of(&lower));
        assert_eq!((shelf.steps().count(), shelf.present()), (3, Some(lines[1].0)));
        assert_eq!(s.get("language"), "fr");
        back(&mut shelf, &mut s, lines[2].0, 410);
        assert_eq!(values_of(&s), values_of(&start));
        back(&mut shelf, &mut s, lines[0].0, 420);
        assert_eq!(s.get("frame_rate"), "30");
        // The next start: the same, and a change made meanwhile (in F10) is a line.
        let mut again = opened(&dir, &s, 500);
        assert_eq!((again.steps().count(), again.present()), (3, Some(lines[0].0)));
        assert!(!again.differs(&s));
        s.set("draw_scale", "80%");
        assert!(again.differs(&s));
        again.look(&s, None, 510);
        assert_eq!(again.steps().next().unwrap().changes[0].key, "draw_scale");
        // The other window sees the change too, and does not write it twice.
        shelf.look(&s, None, 520);
        assert_eq!(shelf.steps().count(), 4);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_mix_before_a_preset_is_in_the_history() {
        let dir = folder("mix");
        let mut s = Settings::default();
        s.set("sharpening", "0.8");
        s.set("draw_scale", "150%");
        let mix = values_of(&s);
        let mut shelf = opened(&dir, &s, 100);
        preset(&mut shelf, &mut s, Id::Optimized, 100);
        let top = shelf.steps().next().unwrap().clone();
        assert_eq!((top.from, top.to), (None, Some(Named::Preset(Id::Optimized))));
        assert!(top.changes.len() > 1);
        let before = shelf.steps().nth(1).unwrap().clone();
        assert_eq!(before.values, mix);
        back(&mut shelf, &mut s, before.id, 110);
        assert_eq!((values_of(&s), shelf.in_use(&s, None)), (mix, None));
        // Changed and at once replaced, by a preset that changes the same setting back: both lines are there.
        preset(&mut shelf, &mut s, Id::Optimized, 200);
        set(&mut shelf, &mut s, "frame_rate", "40", 210);
        let mix = values_of(&s);
        preset(&mut shelf, &mut s, Id::Optimized, 210);
        assert_eq!(shelf.steps().nth(1).unwrap().values, mix);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_history_keeps_its_cap_and_the_state_just_left() {
        let dir = folder("cap");
        let mut s = Settings::default();
        let mut shelf = opened(&dir, &s, 0);
        for n in 0..40 {
            set(&mut shelf, &mut s, "exposure", &format!("{n}.5"), 100 + n * 10);
        }
        assert_eq!(shelf.steps().count(), STEPS);
        assert_eq!(opened(&dir, &s, 900).steps().count(), STEPS);
        // Gone back to the oldest, and on from there: that one stays, the next oldest makes way.
        let oldest = shelf.steps().last().unwrap().clone();
        back(&mut shelf, &mut s, oldest.id, 1000);
        set(&mut shelf, &mut s, "frame_rate", "30", 1010);
        assert_eq!(shelf.steps().count(), STEPS);
        assert!(shelf.step(oldest.id).is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_slider_dragged_is_one_line() {
        let dir = folder("sweep");
        let mut s = Settings::default();
        let mut shelf = opened(&dir, &s, 0);
        for (n, ev) in ["0.10", "0.20", "0.30"].into_iter().enumerate() {
            set(&mut shelf, &mut s, "exposure", ev, 100 + n as i64);
        }
        assert_eq!(shelf.steps().count(), 2);
        assert_eq!(shelf.steps().next().unwrap().changes, [Changed { key: "exposure".into(), old: "0".into(), new: "0.30".into() }]);
        shelf.settle(103);
        assert!(shelf.unsaved, "it may still move");
        shelf.settle(110);
        assert_eq!(opened(&dir, &s, 120).steps().next().unwrap().values["exposure"], "0.30");
        // Back to where it began, at once: nothing happened.
        set(&mut shelf, &mut s, "draw_scale", "80%", 200);
        set(&mut shelf, &mut s, "draw_scale", "keep", 201);
        assert_eq!((shelf.steps().count(), shelf.present()), (2, shelf.steps().next().map(|s| s.id)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn every_word_is_there_in_every_language() {
        use crate::texts::{Lang, inline};
        assert_eq!(words::HEADING, crate::finder::Name::Own("Preajustes elegidos para tu PC", "Predefinições escolhidas para o seu PC", "Presets chosen for your PC"));
        for word in words::ALL {
            let crate::finder::Name::Own(es, pt, en) = *word else { panic!("{word:?}") };
            assert_eq!([es, pt].map(|t| t.contains("{0}")), [en.contains("{0}"); 2], "{en}");
            for lang in [Lang::Fr, Lang::Pl, Lang::Ru, Lang::De, Lang::Tr, Lang::ZhCn, Lang::ZhTw] {
                assert_ne!(inline(lang, en), en, "{lang:?}");
            }
        }
    }
}
