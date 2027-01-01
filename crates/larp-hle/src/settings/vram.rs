//! What a change of an option does to the card's memory, measured on this PC as the player makes it in the
//! `F10` menu: the memory before, the memory once it stands still after, and the difference kept in
//! `vram_measured.ini` beside the settings. No figure here comes from anywhere else.
//!
//! What streams in and out with the place (`larp_gpu::steady_card_bytes` leaves it out) would drown the
//! difference, so options that act on just that have no figure ([`streamed`]). A measurement is dropped, not
//! guessed at, where the memory did not stand still before or after, the menu was closed, another option was
//! changed meanwhile, the card was past its budget or textures were taken off for it.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, Once};
use std::time::{Duration, Instant};

use larp_game::settings::When;

use super::{Opt, Pick, State};

/// How often the memory is looked at while the menu is open.
const EVERY: Duration = Duration::from_millis(500);
/// The looks that must agree before a change and after it, and by how much (MB).
const BEFORE: usize = 6;
const AFTER: usize = 8;
const AGREE: f64 = 4.0;
/// Seconds after a change was taken before it is looked at, and when it is given up.
const SETTLE: f64 = 5.0;
const GIVE_UP: f64 = 45.0;
/// Measurements kept of one change.
const KEPT: usize = 5;

/// One look at the memory, in MB.
#[derive(Clone, Copy)]
struct Look {
    account: f64,
    /// The system's count and what is left of the budget.
    system: Option<[f64; 2]>,
    texture_drop: u32,
}

struct Run {
    context: String,
    key: &'static str,
    from: String,
    to: String,
    /// The memory before; none where this change cannot be told (it is waited out all the same).
    before: Option<f64>,
    texture_drop: u32,
    began: f64,
    taken: f64,
}

/// A change of an option, as the menu makes it.
struct Change {
    context: String,
    key: &'static str,
    from: Option<String>,
    to: Option<String>,
    reset: bool,
}

#[derive(Default)]
struct Vram {
    path: Option<PathBuf>,
    looks: VecDeque<Look>,
    run: Option<Run>,
    /// The option whose last measurement was dropped.
    dropped: Option<&'static str>,
    /// A frame reset was gone through in this run. The first makes 36 MB of the layer's own that stay
    /// (`LARP_POOL_CHECK_KEEP`), which the system counts.
    was_reset: bool,
    /// By `context|key|from|to`, `from` before `to` in the alphabet: the differences measured.
    known: BTreeMap<String, Vec<i32>>,
}

static VRAM: Mutex<Vram> = Mutex::new(Vram {
    path: None,
    looks: VecDeque::new(),
    run: None,
    dropped: None,
    was_reset: false,
    known: BTreeMap::new(),
});

fn vram() -> MutexGuard<'static, Vram> {
    VRAM.lock().unwrap_or_else(|e| e.into_inner())
}

/// Options whose upscaler or frame generation takes memory the layer's account does not see: by the
/// system's count.
fn by_system(key: &str) -> bool {
    matches!(key, "upscaler" | "upscaler_mode" | "scaling_mode" | "taa" | "frame_generation" | "frame_generator")
}

/// Options that act on what streams in and out: their memory goes by the place, and no one figure is true.
pub(super) fn streamed(key: &str) -> bool {
    key.contains("texture") && key != "decoration_resolution_shift"
        || key.starts_with("tex_")
        || key.contains("lod")
        || key.contains("density")
        || matches!(
            key,
            "draw_scale" | "field_of_view" | "small_cull_threshold" | "max_tex_upgrades_per_frame" | "manual_mip_bias" | "vehicle_hd_count" | "first_person"
                | "tree_quality" | "imposter_quality" | "damage_models_enabled"
        )
}

/// The value an option has with `pick`, by its text in the file; none where that is not known.
pub(super) fn name(opt: &Opt, pick: Pick) -> Option<String> {
    if let Some(i) = pick {
        return Some(opt.def.choices[i].text.to_owned());
    }
    // (The title's own TAA goes with the upscaler, not by the value read from its settings.)
    if opt.def.key == "taa" {
        return None;
    }
    super::look::default_choice(opt).map(|i| opt.def.choices[i].text.to_owned()).or_else(|| opt.title.map(|v| opt.number(v)))
}

/// What a figure of `key` holds for: the picture's sizes and what makes them, the console, the card, the build.
pub(super) fn context(s: &State, key: &str) -> String {
    let mut parts = vec![
        env!("CARGO_PKG_VERSION").to_owned(),
        format!("{} MB", larp_gpu::card_memory_mb()),
        format!("{:?}", crate::console::current()),
    ];
    for k in ["resolution", "upscaler", "upscaler_mode", "scaling_mode", "frame_generator"] {
        if k != key && (k != "frame_generator" || key == "frame_generation") {
            let value = s.opts.iter().find(|o| o.def.key == k).and_then(|o| match &o.env {
                Some((text, _)) => Some(text.clone()),
                None => name(o, if matches!(o.def.when, When::Start(_)) { o.running } else { o.wanted }),
            });
            parts.push(value.unwrap_or_else(|| "own".to_owned()));
        }
    }
    parts.join(", ").replace(['|', '='], " ")
}

impl Vram {
    /// The mean of the last `n` looks where they agree, by the count `key` goes by.
    fn still(&self, key: &str, n: usize) -> Option<f64> {
        if self.looks.len() < n {
            return None;
        }
        let of = |l: &Look| if by_system(key) { l.system.map(|s| s[0]) } else { Some(l.account) };
        let last: Vec<f64> = self.looks.iter().rev().take(n).map(of).collect::<Option<_>>()?;
        let (lo, hi) = last.iter().fold((f64::MAX, f64::MIN), |(lo, hi), &v| (lo.min(v), hi.max(v)));
        (hi - lo <= AGREE).then(|| last.iter().sum::<f64>() / n as f64)
    }

    fn change(&mut self, c: Change, now: f64) {
        self.dropped = None;
        let old = self.run.take();
        let same = old.as_ref().is_some_and(|r| r.key == c.key && r.context == c.context);
        // The same option again before the last was measured: from where it began. Another one: not told apart.
        let (from, before, texture_drop) = match old {
            Some(r) if same => (Some(r.from), r.before, r.texture_drop),
            Some(_) => (c.from, None, 0),
            None => {
                let before = if c.reset && by_system(c.key) && !self.was_reset { None } else { self.still(c.key, BEFORE) };
                (c.from, before, self.looks.back().map_or(0, |l| l.texture_drop))
            }
        };
        self.was_reset |= c.reset;
        self.looks.clear();
        let known = from.is_some() && c.to.is_some() && !streamed(c.key);
        self.run = Some(Run {
            context: c.context,
            key: c.key,
            from: from.unwrap_or_default(),
            to: c.to.unwrap_or_default(),
            before: before.filter(|_| known),
            texture_drop,
            began: now,
            taken: now,
        });
    }

    /// The menu is closed: the player moves on, and so does the memory.
    fn closed(&mut self) {
        self.looks.clear();
        if let Some(r) = self.run.take() {
            self.dropped = Some(r.key);
        }
    }

    /// One look more; `waits` while a change is not taken by the title yet. Whether there is news to show.
    fn look(&mut self, look: Look, waits: bool, now: f64) -> bool {
        if waits {
            self.looks.clear();
            if let Some(r) = &mut self.run {
                r.taken = now;
            }
            return false;
        }
        self.looks.push_back(look);
        if self.looks.len() > AFTER {
            self.looks.pop_front();
        }
        let Some(r) = &mut self.run else { return false };
        // Past the budget, or with textures taken off meanwhile, the system's count says something else.
        if by_system(r.key) && (look.texture_drop != r.texture_drop || look.system.is_none_or(|s| s[1] <= 0.0)) {
            r.before = None;
        }
        if now - r.taken < SETTLE {
            return false;
        }
        let key = r.key;
        let after = self.still(key, AFTER);
        if after.is_none() && now - self.run.as_ref().map_or(now, |r| r.began) < GIVE_UP {
            return false;
        }
        let Some(r) = self.run.take() else { return false };
        match (r.before, after) {
            _ if r.from == r.to => {}
            (Some(before), Some(after)) => self.learn(&r, (after - before).round() as i32),
            _ => self.dropped = Some(r.key),
        }
        true
    }

    fn learn(&mut self, r: &Run, mb: i32) {
        tracing::info!("settings: card memory measured: {} {} -> {}: {mb:+} MB ({})", r.key, r.from, r.to, r.context);
        let (a, b, mb) = if r.from <= r.to { (&r.from, &r.to, mb) } else { (&r.to, &r.from, -mb) };
        let all = self.known.entry(format!("{}|{}|{a}|{b}", r.context, r.key)).or_default();
        all.push(mb);
        if all.len() > KEPT {
            all.remove(0);
        }
        if let Some(path) = &self.path
            && let Err(e) = super::save(path, &written(&self.known))
        {
            tracing::warn!("settings: {} not written ({e})", path.display());
        }
    }

    /// What `to` takes more than `from`, the least and the most measured; over other values of the option
    /// where the two were never changed for one another.
    fn figure(&self, context: &str, key: &str, from: &str, to: &str) -> Option<(i32, i32)> {
        let start = format!("{context}|{key}|");
        let steps: Vec<(&str, &str, i32, i32)> = self
            .known
            .range(start.clone()..)
            .take_while(|(k, _)| k.starts_with(&start))
            .filter_map(|(k, v)| {
                let (a, b) = k[start.len()..].split_once('|')?;
                Some((a, b, *v.iter().min()?, *v.iter().max()?))
            })
            .collect();
        let mut reached = vec![(from, 0, 0)];
        let mut at = 0;
        while let Some(&(value, lo, hi)) = reached.get(at) {
            if value == to {
                return Some((lo, hi));
            }
            for &(a, b, least, most) in &steps {
                let next = if a == value { (b, lo + least, hi + most) } else if b == value { (a, lo - most, hi - least) } else { continue };
                if reached.iter().all(|r| r.0 != next.0) {
                    reached.push(next);
                }
            }
            at += 1;
        }
        None
    }
}

fn written(known: &BTreeMap<String, Vec<i32>>) -> String {
    let mut text = "; What changes of options in the F10 menu did to the graphics card's memory, in MB, measured on this PC.\n; build, card, console, picture | option | from | to = each measurement\n".to_owned();
    for (k, v) in known {
        let v: Vec<String> = v.iter().map(i32::to_string).collect();
        text += &format!("{k} = {}\n", v.join(", "));
    }
    text
}

fn read(text: &str) -> BTreeMap<String, Vec<i32>> {
    text.lines()
        .filter(|l| !l.starts_with(';'))
        .filter_map(|l| {
            let (k, v) = l.split_once(" = ")?;
            let v: Vec<i32> = v.split(',').map(|n| n.trim().parse().ok()).collect::<Option<_>>()?;
            (k.split('|').count() == 4 && !v.is_empty()).then(|| (k.to_owned(), v))
        })
        .collect()
}

/// Seconds since the first call.
fn seconds() -> f64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// Option `o` goes from what it has to `to` in this run.
pub(super) fn changed(s: &State, o: usize, to: Pick, reset: bool) {
    let opt = &s.opts[o];
    // Changed with the menu closed (on the title's own page, `crate::pausepage`): the memory is looked at
    // while the menu is open only, so no measurement is begun, and none is said to have failed.
    if !super::menu_open() {
        let mut v = vram();
        v.looks.clear();
        v.run = None;
        if v.dropped == Some(opt.def.key) {
            v.dropped = None;
        }
        v.was_reset |= reset;
        return;
    }
    let c = Change { context: context(s, opt.def.key), key: opt.def.key, from: name(opt, opt.wanted), to: name(opt, to), reset };
    vram().change(c, seconds());
}

/// What `to` takes more than `from` in MB, the least and the most measured.
pub(super) fn figure(context: &str, key: &str, from: &str, to: &str) -> Option<(i32, i32)> {
    vram().figure(context, key, from, to)
}

/// Whether a change of `key` is being measured, and whether its last measurement was dropped.
pub(super) fn under_way(key: &str) -> (bool, bool) {
    let v = vram();
    (v.run.as_ref().is_some_and(|r| r.key == key && r.before.is_some()), v.dropped == Some(key) || v.run.as_ref().is_some_and(|r| r.key == key && r.before.is_none()))
}

/// Reads what was measured before beside `settings`, and from now on looks at the memory while the menu is open.
pub(super) fn start(settings: &std::path::Path) {
    static ONCE: Once = Once::new();
    let path = settings.with_file_name("vram_measured.ini");
    ONCE.call_once(|| {
        let mut v = vram();
        v.known = read(&std::fs::read_to_string(&path).unwrap_or_default());
        v.path = Some(path);
        drop(v);
        let spawned = std::thread::Builder::new().name("menu memory".into()).spawn(|| {
            loop {
                std::thread::sleep(EVERY);
                if !super::menu_open() {
                    vram().closed();
                    continue;
                }
                let mb = |bytes: u64| bytes as f64 / (1 << 20) as f64;
                let look = Look {
                    account: mb(larp_gpu::steady_card_bytes()),
                    // (Asked of the D3D12 layer's device, which must not be made for this where another layer draws.)
                    system: if crate::lgx::on() { None } else { larp_gpu::steady_card_use().map(|s| s.map(mb)) },
                    texture_drop: larp_gpu::cardmem::texture_drop(),
                };
                let waits = super::QUEUED.load(std::sync::atomic::Ordering::Acquire) || larp_gpu::dlss::reset_waits();
                let news = vram().look(look, waits, seconds());
                // (The menu's state is locked before this one's everywhere else: not both here.)
                if news {
                    super::menu::show_again();
                }
            }
        });
        if let Err(e) = spawned {
            tracing::warn!("settings: the card's memory is not measured ({e})");
        }
    });
}

/// `figure` as the menu has it: `+180 MB`, or both ends where the measurements are apart.
pub(super) fn text((lo, hi): (i32, i32)) -> String {
    let five = |v: i32| (v as f32 / 5.0).round() as i32 * 5;
    let one = |v: i32| if v == 0 { "±0".to_owned() } else { format!("{v:+}").replace('-', "−") };
    if hi - lo <= 20 { format!("{} MB", one(five((lo + hi) / 2))) } else { format!("{} … {} MB", one(five(lo)), one(five(hi))) }
}

#[cfg(test)]
pub(super) fn know_for_test(context: &str, key: &str, a: &str, b: &str, mb: &[i32]) {
    assert!(a <= b);
    vram().known.insert(format!("{context}|{key}|{a}|{b}"), mb.to_vec());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(account: f64, system: f64) -> Look {
        Look { account, system: Some([system, 500.0]), texture_drop: 0 }
    }

    fn change(key: &'static str, from: &str, to: &str, reset: bool) -> Change {
        Change { context: "c".into(), key, from: Some(from.into()), to: Some(to.into()), reset }
    }

    /// `n` looks half a second apart from `*t` on.
    fn looks(v: &mut Vram, t: &mut f64, n: usize, look: Look) {
        for _ in 0..n {
            *t += 0.5;
            v.look(look, false, *t);
        }
    }

    #[test]
    fn a_change_is_measured_and_goes_both_ways_and_over_a_third() {
        let (mut v, mut t) = (Vram::default(), 0.0);
        looks(&mut v, &mut t, 8, at(4000.0, 0.0));
        v.change(change("mirror_quality", "low", "medium", true), t);
        // Not taken yet, then both sets of targets for a while, then the new one alone.
        for _ in 0..4 {
            t += 0.5;
            v.look(at(4000.0, 0.0), true, t);
        }
        looks(&mut v, &mut t, 6, at(4900.0, 0.0));
        assert!(v.run.is_some());
        looks(&mut v, &mut t, 12, at(4300.0, 0.0));
        assert_eq!(v.figure("c", "mirror_quality", "low", "medium"), Some((300, 300)));
        v.change(change("mirror_quality", "medium", "high", true), t);
        looks(&mut v, &mut t, 20, at(4500.0, 0.0));
        assert_eq!(v.figure("c", "mirror_quality", "high", "low"), Some((-500, -500)));
        assert_eq!(v.figure("c", "mirror_quality", "low", "ultra"), None);
        assert_eq!(v.figure("another picture", "mirror_quality", "low", "high"), None);
        assert_eq!(read(&written(&v.known)), v.known);
    }

    #[test]
    fn what_cannot_be_told_is_no_figure() {
        let none = |v: &Vram| v.known.is_empty() && v.run.is_none();
        // No steady memory before.
        let (mut v, mut t) = (Vram::default(), 0.0);
        looks(&mut v, &mut t, 2, at(4000.0, 0.0));
        v.change(change("mirror_quality", "low", "high", true), t);
        looks(&mut v, &mut t, 30, at(4300.0, 0.0));
        assert!(none(&v) && v.dropped == Some("mirror_quality"));
        // Two options at once.
        v.change(change("mirror_quality", "high", "low", true), t);
        v.change(change("water_quality", "high", "low", false), t);
        looks(&mut v, &mut t, 30, at(3900.0, 0.0));
        assert!(none(&v));
        // It does not stand still after.
        v.change(change("mirror_quality", "low", "high", true), t);
        for n in 0..100 {
            looks(&mut v, &mut t, 1, at(4300.0 + 6.0 * f64::from(n % 2), 0.0));
        }
        assert!(none(&v));
        // The menu is closed.
        looks(&mut v, &mut t, 8, at(4000.0, 0.0));
        v.change(change("mirror_quality", "high", "low", true), t);
        v.closed();
        looks(&mut v, &mut t, 30, at(3900.0, 0.0));
        assert!(none(&v));
        // What streams.
        v.change(change("texture_detail", "full", "1 level down", false), t);
        looks(&mut v, &mut t, 30, at(3900.0, 0.0));
        assert!(none(&v));
        // There and back again before it was measured.
        v.change(change("mirror_quality", "low", "high", true), t);
        v.change(change("mirror_quality", "high", "low", true), t);
        looks(&mut v, &mut t, 30, at(3900.0, 0.0));
        assert!(none(&v) && v.dropped.is_none());
    }

    /// The upscaler's own memory counts; not the first reset's own, a full card's or with textures taken off.
    #[test]
    fn the_upscaler_goes_by_the_systems_count() {
        let (mut v, mut t) = (Vram::default(), 0.0);
        looks(&mut v, &mut t, 8, at(4000.0, 5000.0));
        v.change(change("upscaler_mode", "native", "quality", true), t);
        looks(&mut v, &mut t, 20, at(3700.0, 4640.0));
        assert!(v.known.is_empty(), "the run's first reset");
        v.change(change("upscaler_mode", "quality", "native", true), t);
        looks(&mut v, &mut t, 20, at(4000.0, 5010.0));
        assert_eq!(v.figure("c", "upscaler_mode", "quality", "native"), Some((370, 370)));
        for bad in [Look { texture_drop: 1, ..at(3700.0, 4000.0) }, Look { system: Some([4000.0, 0.0]), ..at(3700.0, 0.0) }] {
            let (mut v, mut t) = (Vram { was_reset: true, ..Vram::default() }, 0.0);
            looks(&mut v, &mut t, 8, at(4000.0, 5000.0));
            v.change(change("upscaler_mode", "native", "quality", true), t);
            looks(&mut v, &mut t, 1, bad);
            looks(&mut v, &mut t, 20, at(3700.0, 4640.0));
            assert!(v.known.is_empty());
        }
    }

    #[test]
    fn figures_as_text() {
        assert_eq!(text((198, 203)), "+200 MB");
        assert_eq!(text((-303, -303)), "−305 MB");
        assert_eq!(text((-2, 1)), "±0 MB");
        assert_eq!(text((180, 231)), "+180 … +230 MB");
    }
}
