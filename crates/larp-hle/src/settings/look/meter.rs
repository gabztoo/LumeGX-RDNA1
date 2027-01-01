//! What a row weighs on performance (`larp_game::impact`, an estimate): a small mark of three bars beside
//! its name, and in the help at the right a meter with what it loads and whether the value it has, or the one
//! the cursor is on, is lighter or heavier than the default.

use std::cmp::Ordering;

use larp_game::impact::{self, Impact, Weight};
use larp_game::settings::Page;

use super::*;
use crate::settings::vram;

/// The colour of what is lighter than the default (the launcher's `GOOD`).
pub(super) const LIGHTER: Rgb = (86, 224, 176);
/// Of what is heavier.
const HEAVIER: Rgb = NOTE;

/// The width of a row's mark with the gap before it, in the reference's pixels.
const MARK: f32 = 38.0;

#[derive(Clone, Default)]
pub(super) struct Impacts {
    /// For each line of the list, what it weighs, where it is a row of graphics.
    rows: Vec<Option<Weight>>,
    /// The row picked.
    picked: Option<Meter>,
}

#[derive(Clone)]
struct Meter {
    impact: Impact,
    /// How each of its values compares with the default, in the order the help lists them.
    values: Vec<Option<Ordering>>,
    now: usize,
    memory: Memory,
}

/// What a value takes more or less than another: the card's time, its memory, and which way that goes.
#[derive(Clone, Debug, PartialEq)]
struct Cost {
    gpu: Option<String>,
    vram: Option<String>,
    memory_order: Ordering,
}

/// What is known of the card's memory for the row picked (`crate::settings::vram`).
#[derive(Clone, Default)]
struct Memory {
    /// The line under the meter: its text's key; for a slider the figure of each value against the default.
    line: Option<&'static str>,
    totals: Vec<Option<String>>,
    /// Beside each value listed, what it takes more or less than the value the option has.
    figures: Vec<Option<Cost>>,
    /// What players' logs of PCs like this one say of the row (`larp_game::impact::logged`), a line under the meter.
    logged: Option<String>,
}

fn memory(s: &State, item: &Item) -> Memory {
    let &Item::Opt(o) = item else { return Memory::default() };
    let opt = &s.opts[o];
    let key = opt.def.key;
    if opt.env.is_some() || matches!(opt.when(s.live), When::Start(_)) || vram::streamed(key) {
        return Memory::default();
    }
    let context = vram::context(s, key);
    let names: Vec<Option<String>> = picks(opt).iter().map(|&p| vram::name(opt, p)).collect();
    // A slider has no list to stand beside: its line has the value against the first, off.
    let slider = is_slider(opt);
    let from = if slider { names.first().cloned().flatten() } else { vram::name(opt, opt.wanted) };
    let known: Vec<Option<(i32, i32)>> = names
        .iter()
        .map(|to| match (&from, to) {
            (Some(from), Some(to)) if from != to => vram::figure(&context, key, from, to),
            _ => None,
        })
        .collect();
    let (measuring, dropped) = vram::under_way(key);
    let any = known.iter().any(Option::is_some);
    let line = match () {
        () if measuring => Some("look.vram.measuring"),
        () if dropped => Some("look.vram.again"),
        () if any && !slider => Some("look.vram.known"),
        () => None,
    };
    if slider {
        let totals = known.iter().map(|f| f.map(memory_text)).collect();
        return Memory { line, totals, ..Memory::default() };
    }
    let figures = known.into_iter().map(|f| f.map(memory_cost)).collect();
    Memory { line, figures, ..Memory::default() }
}

fn memory_text(range: (i32, i32)) -> String {
    let text = vram::text(range);
    if larp_core::i18n::language() == "fr" { text.replace(" MB", " Mo") } else { text }
}

fn memory_cost((lo, hi): (i32, i32)) -> Cost {
    // Neither a range spanning zero nor a difference rounded to zero has a direction.
    let memory_order = if lo >= 3 { Ordering::Greater } else if hi <= -3 { Ordering::Less } else { Ordering::Equal };
    Cost { gpu: None, vram: Some(memory_text((lo, hi))), memory_order }
}

fn percent(gpu: i32) -> String {
    let sign = if gpu < 0 { "−" } else { "+" };
    let n = gpu.unsigned_abs();
    match larp_core::i18n::language() {
        "tr" => format!("{sign}%{n}"),
        "de" | "fr" | "es" => format!("{sign}{n} %"),
        _ => format!("{sign}{n}%"),
    }
}

fn beside(own: Option<Cost>, gpu: Option<i32>, mb: Option<i32>) -> Option<Cost> {
    let own = own.or_else(|| mb.map(|v| memory_cost((v, v))));
    let Some(gpu) = gpu else { return own };
    Some(Cost { gpu: Some(percent(gpu)), ..own.unwrap_or(Cost { gpu: None, vram: None, memory_order: Ordering::Equal }) })
}

/// Estimate only a configuration that can use the measured option. A resolution awaiting a
/// restart is irrelevant, as is a generator that was requested but cannot deliver this rate.
fn costs(s: &State, item: &Item) -> Memory {
    let m = memory(s, item);
    let &(Item::Opt(o) | Item::Size(o)) = item else { return m };
    let opt = &s.opts[o];
    let Some(rx5000) = larp_gpu::card_is_rx5000() else { return m };
    if opt.env.is_some() || (output_size(s) == (2560, 1440) && larp_gpu::card_vendor() != Some(0x1002)) {
        return m;
    }
    let key = opt.def.key;
    if !matches!(key, "upscaler_mode" | "upscaler" | "frame_generation" | "local_shadow_quality" | "lighting") {
        return m;
    }
    let series_s = crate::console::current() == crate::console::Console::SeriesS;
    let mut default_fsr = false;
    let shadows = key == "local_shadow_quality";
    if shadows && (s.manager.is_none() || matches!(opt.when(s.live), When::Start(_))) {
        return m;
    }
    if !shadows && key != "lighting" {
        use larp_gpu::{dlss, dlssfg};
        let Some((kind, [rw, rh, w, h])) = dlss::upscaled_picture() else { return m };
        if !upscaler_on(s) || (w, h) != output_size(s) {
            return m;
        }
        if matches!(item, Item::Size(_)) {
            return render_size(s, opt, rx5000, series_s);
        }
        if key == "upscaler_mode" {
            let scale = value_of(opt).unwrap_or(0.5);
            if (rw, rh) != dlss::size_of_part(scale, w, h) {
                return m;
            }
        }
        if key == "upscaler" {
            if !larp_gpu::fsr::ready() || !larp_gpu::xess::loaded() || value_of(opt).is_some_and(|v| v != f64::from(kind)) {
                return m;
            }
            default_fsr = kind == dlss::FSR;
        }
        if key == "frame_generation" && !dlssfg::estimates_available() {
            return m;
        }
    }
    with_logs(s, opt, m, rx5000, series_s, default_fsr)
}

/// The size slider and the mode list use the same setting, but the slider is in reverse
/// order and has no columns. Give the selected size against Native even during a preview.
fn render_size(s: &State, opt: &super::super::Opt, rx5000: bool, series_s: bool) -> Memory {
    let at = s.menu.look.choosing.unwrap_or_else(|| size_at(opt));
    let Some(i) = sizes().nth(at) else { return Memory::default() };
    let to = opt.def.choices[i].text;
    let key = opt.def.key;
    let mut m = Memory::default();
    if to == "native" {
        return m;
    }
    let (gpu, mb) = impact::logged(key, to, "native", output_size(s), rx5000);
    let own = vram::figure(&vram::context(s, key), key, "native", to);
    let mut parts = Vec::new();
    if let Some(gpu) = gpu {
        parts.push(format!("{} {}", t("look.impact.gpu"), percent(gpu)));
    }
    if let Some(range) = own {
        parts.push(format!("VRAM {}*", memory_text(range)));
    } else if let Some(mb) = mb.filter(|_| series_s) {
        parts.push(format!("VRAM {}", memory_text((mb, mb))));
    }
    if !parts.is_empty() {
        let source = if own.is_some() { "look.impact.native_local" } else { "look.impact.logged_native" };
        m.logged = Some(larp_core::i18n::format(source, &[&parts.join(", ")]));
    }
    let (measuring, dropped) = vram::under_way(key);
    m.line = if measuring { Some("look.vram.measuring") } else if dropped { Some("look.vram.again") } else { None };
    m
}

/// Compare with the value set, including a pending change. Moving the highlight does not
/// change that baseline. The slider has no list, so it always compares its preview with Off.
fn with_logs(s: &State, opt: &super::super::Opt, mut m: Memory, rx5000: bool, series_s: bool, default_fsr: bool) -> Memory {
    let output = output_size(s);
    let against = |to: &str, from: &str| {
        let mvfg = is_slider(opt) && larp_gpu::dlssfg::makes_any_rate();
        let key = if mvfg { "mvfg" } else { opt.def.key };
        let (gpu, mb) = impact::logged(key, to, from, output, rx5000);
        (gpu, mb.filter(|_| series_s || mvfg))
    };
    let picks = picks(opt);
    if is_slider(opt) {
        let at = s.menu.look.choosing.unwrap_or_else(|| picked_of(opt, &picks));
        if let Some(to) = picks.get(at).and_then(|&p| vram::name(opt, p)) {
            // A saved Auto target stays visible even with a generator that cannot run it.
            if to.starts_with("auto ") && !picks[at].is_some_and(|i| super::super::offered(opt.def, i)) {
                return m;
            }
            let (gpu, mb) = against(&to, "off");
            let local = m.totals.get(at).is_some_and(Option::is_some);
            let mut parts = Vec::new();
            if let Some(gpu) = gpu {
                parts.push(format!("{} {}", t("look.impact.gpu"), percent(gpu)));
            }
            if let Some(mb) = mb.filter(|_| !local) {
                parts.push(format!("VRAM {}", memory_text((mb, mb))));
            }
            if !parts.is_empty() {
                let text = parts.join(", ");
                m.logged = Some(larp_core::i18n::format("look.impact.logged_off", &[&text]));
            }
        }
        return m;
    }
    let now = vram::name(opt, opt.wanted).or_else(|| default_fsr.then(|| "fsr".to_owned()));
    let Some(now) = now else { return m };
    let mut any = false;
    let mut local = Vec::new();
    m.figures.resize(picks.len(), None);
    for (n, (&p, slot)) in picks.iter().zip(&mut m.figures).enumerate() {
        let Some(to) = vram::name(opt, p) else { continue };
        let (gpu, mb) = against(&to, &now);
        any |= gpu.is_some() || (mb.is_some() && slot.is_none());
        if slot.is_some() {
            local.push(n);
        }
        *slot = beside(slot.take(), gpu, mb);
    }
    if any {
        // A mark distinguishes the local readings even when the same column mixes sources.
        let mixed = !local.is_empty();
        if mixed {
            for n in local {
                if let Some(text) = m.figures[n].as_mut().and_then(|c| c.vram.as_mut()) {
                    text.push('*');
                }
            }
            if m.line == Some("look.vram.known") {
                m.line = None;
            }
        }
        m.logged = Some(t(if mixed { "look.impact.mixed" } else { "look.impact.logged" }).to_owned());
    }
    m
}

fn impact_of(s: &State, item: &Item) -> Option<&'static Impact> {
    match *item {
        Item::Opt(o) | Item::Size(o) => {
            let def = s.opts[o].def;
            // (The lights are told apart by whether the card itself traces; the game's rays also run without that.)
            let traced = if def.target == larp_game::settings::Target::Lighting { larp_gpu::rays_traced() } else { !larp_gpu::probes_lit_here() };
            impact::of(def.key, traced).or((def.page == Page::Untested).then_some(&impact::UNKNOWN))
        }
        Item::Start(i) => impact::of_start(crate::settings::extra::STARTS[i].key),
        Item::Console => impact::of_start("console"),
        _ => None,
    }
}

/// The texts of the item's values as the settings file has them, and its default's where that is known.
fn texts(s: &State, item: &Item) -> (Vec<String>, Option<String>) {
    match *item {
        Item::Opt(o) => {
            let opt = &s.opts[o];
            let default = default_choice(opt).map(|i| opt.def.choices[i].text.to_owned()).or_else(|| opt.title.map(|v| opt.number(v)));
            let values = match &opt.env {
                Some((text, _)) => vec![text.clone()],
                None => picks(opt).iter().map(|p| p.map_or_else(|| default.clone().unwrap_or_default(), |i| opt.def.choices[i].text.to_owned())).collect(),
            };
            (values, default)
        }
        Item::Size(o) => {
            let opt = &s.opts[o];
            let text = |i: usize| opt.def.choices[i].text.to_owned();
            (super::sizes().map(text).collect(), default_choice(opt).map(text))
        }
        Item::Start(i) => {
            let values = crate::settings::extra::STARTS[i].values;
            (crate::settings::extra::listed(s, i).iter().map(|&j| values[j].0.to_owned()).collect(), Some(values[0].0.to_owned()))
        }
        // (The console's default is not the same with every launcher: nothing to compare with.)
        _ => (Vec::new(), None),
    }
}

/// The marks of a tab's lines and the meter of its row `at`.
pub(super) fn of(s: &State, tab: &Tab, at: usize) -> Impacts {
    let rows = tab
        .sections
        .iter()
        .flat_map(|section| std::iter::once(None).chain(section.items.iter().map(|i| impact_of(s, i).map(|x| x.weight))))
        .collect();
    let picked = super::rows(tab).get(at).and_then(|item| {
        let impact = *impact_of(s, item)?;
        let (values, default) = texts(s, item);
        let values = values.iter().map(|v| default.as_ref().filter(|d| !d.is_empty()).and_then(|d| impact.compare(v, d))).collect();
        Some(Meter { impact, values, now: values_of(s, item).map_or(0, |v| v.1), memory: if impact.weight == Weight::None { Memory::default() } else { costs(s, item) } })
    });
    Impacts { rows, picked }
}

/// A small arrow at `(x, y)`: down and green for lighter, up and warm for heavier, nothing for the same.
fn arrow(c: &mut Canvas, geo: Geo, x: f32, y: f32, than_default: Ordering) {
    let (dy, rgb) = match than_default {
        Ordering::Less => (geo.s(3.0), LIGHTER),
        Ordering::Greater => (-geo.s(3.0), HEAVIER),
        Ordering::Equal => return,
    };
    let (w, t) = (geo.s(5.0), geo.s(2.4).max(1.2));
    c.line((x - w, y - dy), (x, y + dy), t, rgb);
    c.line((x, y + dy), (x + w, y - dy), t, rgb);
}

/// `text`'s font at `px` of the reference, smaller where `room` asks for it.
fn font_for(c: &mut Canvas, geo: Geo, text: &str, px: f32, room: f32) -> Font {
    c.fit_font(text, (BODY_FACE, geo.px(px), 400), room)
}

impl Impacts {
    /// Whether nothing at all is known of what the row picked costs.
    pub(super) fn unmeasured(&self) -> bool {
        self.picked.as_ref().is_some_and(|m| m.impact.weight == Weight::Unmeasured)
    }

    #[cfg(test)]
    pub(super) fn has_meter(&self) -> bool {
        self.picked.is_some()
    }

    /// The mark of the list's line `line` after its name, which ends at `x`, where there is room for it before
    /// `end`. Where the name and its mark end.
    pub(super) fn draw_mark(&self, c: &mut Canvas, geo: Geo, line: usize, x: f32, mid: f32, end: f32) -> f32 {
        let bars = self.rows.get(line).copied().flatten().map_or(0, Weight::bars);
        if bars == 0 || x + geo.s(MARK) > end {
            return x;
        }
        for n in 0..3 {
            let (left, height) = (x + geo.s(16.0 + 7.0 * n as f32), geo.s(7.0 + 5.0 * n as f32));
            let foot = mid + geo.s(8.0);
            c.rect(left, foot - height, left + geo.s(4.0), foot, if n < bars { ACCENT } else { SWITCH_OFF }, 1.0, true);
        }
        x + geo.s(MARK)
    }

    /// The meter of the row picked, from `y` down between `x0` and `x1` (the reference's pixels), with the value
    /// `choosing` in place of the row's own. How high it is.
    pub(super) fn draw_meter(&self, c: &mut Canvas, geo: Geo, (x0, x1): (f32, f32), y: f32, choosing: Option<usize>) -> f32 {
        let Some(m) = &self.picked else { return 0.0 };
        // Without a rating there is nothing to say of it, only what was measured of the memory here.
        let rated = m.impact.weight.bars() > 0;
        if rated {
            self.draw_rating(c, geo, (x0, x1), y, choosing);
        }
        let mut high = if rated { 78.0 } else { 0.0 };
        if let Some(text) = &m.memory.logged {
            let font = (BODY_FACE, geo.px(21.0), 400);
            for l in c.wrap(text, font, geo.s(x1 - x0)) {
                c.text(geo.x(x0), geo.y(y + high), &l, font, SUB);
                high += (27.0 * geo.text).max(28.0);
            }
        }
        let total = m.memory.totals.get(choosing.unwrap_or(m.now)).and_then(Option::as_ref);
        let text = total.map(|mb| larp_core::i18n::format("look.vram.total", &[&format!("{mb}*")])).or_else(|| m.memory.line.map(|key| t(key).to_owned()));
        if let Some(text) = text {
            let font = (BODY_FACE, geo.px(21.0), 400);
            for l in c.wrap(&text, font, geo.s(x1 - x0)) {
                c.text(geo.x(x0), geo.y(y + high), &l, font, if total.is_some() { TEXT } else { SUB });
                high += (27.0 * geo.text).max(28.0);
            }
        }
        if high > 0.0 { high + 10.0 } else { 0.0 }
    }

    /// The bars and their word, with what the row loads and how the value compares with the default.
    fn draw_rating(&self, c: &mut Canvas, geo: Geo, (x0, x1): (f32, f32), y: f32, choosing: Option<usize>) {
        let Some(m) = &self.picked else { return };
        // What it is, and at the right what it loads, each in a frame.
        let mid = geo.y(y);
        let mut right = geo.x(x1);
        let tag = (HEAD_FACE, geo.px_head(19.0), 400);
        for load in m.impact.loads.iter().rev() {
            let left = right - c.width(load, tag) - geo.s(18.0);
            c.outline(left, mid - geo.s(13.0), right, mid + geo.s(13.0), geo.s(1.5).max(1.0), SWITCH_OFF, 1.0);
            c.text(left + geo.s(9.0), mid, load, tag, SUB);
            right = left - geo.s(8.0);
        }
        let title = t("look.impact.title");
        let font = font_for(c, geo, title, 21.0, right - geo.x(x0) - geo.s(8.0));
        c.text(geo.x(x0), mid, title, font, SUB);
        // The meter and its word, and at the right how the value compares.
        let mid = geo.y(y + 41.0);
        let (step, thick) = (58.0, geo.s(10.0));
        for n in 0..3 {
            let rgb = if n < m.impact.weight.bars() { ACCENT } else { SWITCH_OFF };
            c.capsule(geo.x(x0 + step * n as f32), mid - thick / 2.0, geo.s(step - 6.0), thick, rgb);
        }
        let word = t(match m.impact.weight {
            Weight::Unmeasured | Weight::None => return,
            Weight::Low => "look.impact.low",
            Weight::Medium => "look.impact.medium",
            Weight::High => "look.impact.high",
        });
        let left = geo.x(x0 + step * 3.0 + 10.0);
        let comparison = m.values.get(choosing.unwrap_or(m.now)).copied().flatten();
        let mut strong = (BODY_FACE, geo.px(23.0), 600);
        if comparison.is_some() {
            // Leave half the remaining line for the comparison and its arrow.
            strong = c.fit_font(word, strong, (geo.x(x1) - left - geo.s(44.0)) / 2.0);
        }
        c.text(left, mid, word, strong, TEXT);
        if let Some(than) = comparison {
            let text = t(match than {
                Ordering::Less => "look.impact.lighter",
                Ordering::Greater => "look.impact.heavier",
                Ordering::Equal => "look.impact.same",
            });
            let from = left + c.width(word, strong) + geo.s(44.0);
            let font = font_for(c, geo, text, 21.0, geo.x(x1) - from);
            let at = geo.x(x1) - c.width(text, font);
            let rgb = match than {
                Ordering::Less => LIGHTER,
                Ordering::Greater => HEAVIER,
                Ordering::Equal => SUB,
            };
            c.text(at, mid, text, font, rgb);
            arrow(c, geo, at - geo.s(16.0), mid, than);
        }
    }

    /// The widths of the two columns beside the help's list of values, the card's time and its memory (0: none), with
    /// their font.
    pub(super) fn columns(&self, c: &mut Canvas, geo: Geo, body: u32) -> Columns {
        let Some(m) = &self.picked else { return Columns { gpu: 0.0, vram: 0.0, font: (BODY_FACE, geo.px(21.0), 600) } };
        let mut font = (BODY_FACE, geo.px_head(21.0).min(body), 600);
        loop {
            let mut widest = |of: fn(&Cost) -> Option<&String>, head: &str| {
                let w = m.memory.figures.iter().flatten().filter_map(of).map(|t| c.width(t, font)).fold(0.0, f32::max);
                if w > 0.0 { w.max(c.width(head, font)) + geo.s(20.0) } else { 0.0 }
            };
            let (gpu, vram) = (widest(|f| f.gpu.as_ref(), t("look.impact.gpu")), widest(|f| f.vram.as_ref(), "VRAM"));
            // At most half the line: the name of the value has the rest.
            if gpu + vram <= geo.s(330.0) || font.1 <= 8 {
                return Columns { gpu, vram, font };
            }
            font.1 -= 1;
        }
    }

    /// Reserve only the space occupied on this line, including the gap after the label.
    pub(super) fn figure_width(&self, c: &mut Canvas, geo: Geo, value: usize, columns: Columns) -> f32 {
        let Some(cost) = self.picked.as_ref().and_then(|m| m.memory.figures.get(value)?.as_ref()) else { return 0.0 };
        if let Some(text) = &cost.gpu {
            columns.vram + c.width(text, columns.font) + geo.s(28.0)
        } else {
            columns.vram + geo.s(8.0)
        }
    }

    /// In those columns, what a value takes more or less than the value the option has.
    pub(super) fn draw_figure(&self, c: &mut Canvas, geo: Geo, value: usize, x1: f32, mid: f32, columns: Columns) {
        let Some(cost) = self.picked.as_ref().and_then(|m| m.memory.figures.get(value)?.as_ref()) else { return };
        let Columns { vram, font, .. } = columns;
        let right = geo.x(x1) - geo.s(8.0);
        if let Some(text) = &cost.gpu {
            let rgb = if text.starts_with('−') { LIGHTER } else { HEAVIER };
            c.text_right(right - vram, mid, text, font, rgb);
        }
        if let Some(text) = &cost.vram {
            let rgb = match cost.memory_order {
                Ordering::Less => LIGHTER,
                Ordering::Greater => HEAVIER,
                Ordering::Equal => SUB,
            };
            c.text_right(right, mid, text, font, rgb);
        }
    }

    /// Beside a value in the help's list, whether it is lighter or heavier than the default.
    pub(super) fn draw_value(&self, c: &mut Canvas, geo: Geo, value: usize, x: f32, mid: f32) {
        // Figures are against the set value. A default arrow can point the opposite way.
        if let Some(m) = &self.picked
            && m.memory.figures.iter().all(Option::is_none)
            && let Some(than) = m.values.get(value).copied().flatten()
        {
            arrow(c, geo, x, mid, than);
        }
    }

    /// The meter of the row picked in words, for a page that has only text (`crate::pausepage`): lines of parts,
    /// each with how it reads. The rating's title with what it loads; its bars and word with how the value
    /// compares with the default; then what players' logs and this PC's own measure say. As [`Self::draw_meter`]
    /// shows them.
    pub(super) fn words(&self) -> Vec<Vec<(Tone, String)>> {
        let Some(m) = &self.picked else { return Vec::new() };
        let mut out = Vec::new();
        let rating = match m.impact.weight {
            Weight::Unmeasured | Weight::None => None,
            Weight::Low => Some("look.impact.low"),
            Weight::Medium => Some("look.impact.medium"),
            Weight::High => Some("look.impact.high"),
        };
        if let Some(rating) = rating {
            let mut title = t("look.impact.title").to_owned();
            for load in m.impact.loads {
                title.push_str(" · ");
                title.push_str(load);
            }
            out.push(vec![(Tone::Quiet, title)]);
            let bars = m.impact.weight.bars().min(3);
            let mut line = vec![(Tone::Accent, vec![BAR; bars].join(" "))];
            if bars < 3 {
                line.push((Tone::Off, format!(" {}", vec![BAR; 3 - bars].join(" "))));
            }
            line.push((Tone::Strong, format!("  {}", t(rating))));
            if let Some(than) = m.values.get(m.now).copied().flatten() {
                let (tone, text) = match than {
                    Ordering::Less => (Tone::Lighter, format!("↓ {}", t("look.impact.lighter"))),
                    Ordering::Greater => (Tone::Heavier, format!("↑ {}", t("look.impact.heavier"))),
                    Ordering::Equal => (Tone::Quiet, t("look.impact.same").to_owned()),
                };
                line.push((tone, format!("   {text}")));
            }
            out.push(line);
        }
        if let Some(text) = &m.memory.logged {
            out.push(vec![(Tone::Quiet, text.clone())]);
        }
        match m.memory.totals.get(m.now).and_then(Option::as_ref) {
            Some(mb) => out.push(vec![(Tone::Plain, larp_core::i18n::format("look.vram.total", &[mb]))]),
            // (Of the memory only what is known: none is measured on that page, where a change waits for the
            // page to be left, so nothing there is being measured or is to be tried again.)
            None => out.extend(m.memory.line.filter(|&key| key == "look.vram.known").map(|key| vec![(Tone::Quiet, t(key).to_owned())])),
        }
        out
    }

    /// The heads of what [`Self::figure_words`] says beside the values: the card's time, its memory, or both.
    pub(super) fn figure_heads(&self) -> Option<String> {
        let figures = || self.picked.iter().flat_map(|m| m.memory.figures.iter().flatten());
        let gpu = figures().any(|cost| cost.gpu.is_some()).then(|| t("look.impact.gpu"));
        let vram = figures().any(|cost| cost.vram.is_some()).then_some("VRAM");
        let heads: Vec<&str> = gpu.into_iter().chain(vram).collect();
        (!heads.is_empty()).then(|| heads.join(" · "))
    }

    /// Beside value `value` of the help's list, in words: what it takes more or less of the card's time and of
    /// its memory than the value the option has ([`Self::draw_figure`]), or where no value has a figure, which
    /// way it goes from the default ([`Self::draw_value`]).
    pub(super) fn figure_words(&self, value: usize) -> Vec<(Tone, String)> {
        let Some(m) = &self.picked else { return Vec::new() };
        let tone = |than: Ordering| match than {
            Ordering::Less => Tone::Lighter,
            Ordering::Greater => Tone::Heavier,
            Ordering::Equal => Tone::Quiet,
        };
        if m.memory.figures.iter().all(Option::is_none) {
            return match m.values.get(value).copied().flatten() {
                Some(Ordering::Less) => vec![(Tone::Lighter, "↓".to_owned())],
                Some(Ordering::Greater) => vec![(Tone::Heavier, "↑".to_owned())],
                _ => Vec::new(),
            };
        }
        let Some(cost) = m.memory.figures.get(value).and_then(Option::as_ref) else { return Vec::new() };
        let gpu = cost.gpu.iter().map(|text| (if text.starts_with('−') { Tone::Lighter } else { Tone::Heavier }, text.clone()));
        let vram = cost.vram.iter().map(|text| (tone(cost.memory_order), text.clone()));
        gpu.chain(vram).collect()
    }
}

/// A bar of the meter in words.
const BAR: &str = "—";

#[derive(Clone, Copy)]
pub(super) struct Columns {
    gpu: f32,
    vram: f32,
    font: Font,
}

impl Columns {
    /// The columns' heads at the right of the list's own, which ends at `x1`. How much room the columns take.
    pub(super) fn draw_heads(&self, c: &mut Canvas, geo: Geo, x1: f32, mid: f32) -> f32 {
        let Self { gpu, vram, font } = *self;
        let right = geo.x(x1) - geo.s(8.0);
        for (text, width, x) in [(t("look.impact.gpu"), gpu, right - vram), ("VRAM", vram, right)] {
            if width > 0.0 {
                let w = c.width(text, font);
                c.text(x - w, mid, text, font, SUB);
            }
        }
        if gpu + vram > 0.0 { gpu + vram + geo.s(8.0) } else { 0.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{RATES, layout_faults};
    use super::*;

    /// The state with the option `key` at `choice` (none: its default) and its row picked.
    fn picked(key: &str, choice: Option<&str>, text: &str) -> State {
        let mut s = crate::settings::test_state();
        s.menu.values = Some([("text".to_owned(), text.to_owned())].into());
        let o = s.opts.iter().position(|o| o.def.key == key).expect(key);
        s.opts[o].wanted = choice.map(|c| s.opts[o].def.choices.iter().position(|x| x.text == c).expect(c));
        let tabs = tabs(&s);
        let (tab, row) = tabs.iter().enumerate().find_map(|(i, t)| Some((i, rows(t).iter().position(|r| *r == Item::Opt(o))?))).expect(key);
        s.menu.look.row = vec![0; tabs.len()];
        (s.menu.look.tab, s.menu.look.row[tab]) = (tab, row);
        s
    }

    #[test]
    fn the_meter_says_which_way_the_value_goes() {
        let than = |key: &str, choice: Option<&str>| {
            let m = view(&picked(key, choice, "small")).impact.picked.expect(key);
            (m.impact.weight, m.values[m.now])
        };
        assert_eq!(than("draw_scale", None), (Weight::High, Some(Ordering::Equal)));
        assert_eq!(than("draw_scale", Some("60%")), (Weight::High, Some(Ordering::Less)));
        assert_eq!(than("draw_scale", Some("125%")), (Weight::High, Some(Ordering::Greater)));
        assert_eq!(than("texture_detail", Some("1 level down")), (Weight::Medium, Some(Ordering::Less)));
        assert_eq!(than("lighting", Some("simple")), (Weight::Medium, Some(Ordering::Less)));
        // Not known what the title has, or nothing known of the option: nothing said.
        assert_eq!(than("lod_scale", Some("0.5")), (Weight::Medium, None));
        assert_eq!(than("particle_quality", Some("low")), (Weight::Unmeasured, None));
        // The title's own value once it is known.
        let mut s = picked("lod_scale", Some("0.5"), "small");
        s.opts.iter_mut().find(|o| o.def.key == "lod_scale").unwrap().title = Some(1.0);
        let m = view(&s).impact.picked.unwrap();
        assert_eq!(m.values[m.now], Some(Ordering::Less));
    }

    /// Only a row nobody measured is called untested, and the word stands alone.
    #[test]
    fn untested_is_only_said_of_what_was_not_measured() {
        let _one = RATES.lock().unwrap_or_else(|e| e.into_inner());
        larp_core::i18n::initialize(Some("en"));
        let says = |key: &str| view(&picked(key, None, "small")).notes.iter().any(|n| n.trim() == "Untested");
        assert!(says("tree_quality") && says("water_quality"));
        assert!(!says("local_shadow_quality") && !says("draw_scale"));
    }

    /// The marks stand on their own lines, and an option that is not one of graphics has neither mark nor meter.
    #[test]
    fn the_marks_are_on_their_rows() {
        let v = view(&picked("draw_scale", None, "small"));
        assert_eq!(v.impact.rows.len(), v.lines.len());
        assert_eq!(v.impact.rows[v.picked], Some(Weight::High));
        assert!(v.lines.iter().zip(&v.impact.rows).all(|(l, w)| w.is_none() || matches!(l, Line::Row { .. })));
        assert!(view(&picked("borderless", None, "small")).impact.picked.is_none());
        for x in impact::START_IMPACTS.iter().filter(|x| x.key != "console") {
            let start = &crate::settings::extra::STARTS[crate::settings::extra::start(x.key).expect(x.key)];
            if let impact::Order::Least(least) = x.order {
                assert!(start.values.iter().any(|v| v.0 == least), "{}", x.key);
            }
        }
    }

    /// Every row with a meter, in every language: no text past an edge or over another.
    #[test]
    fn the_meter_holds_in_every_language() {
        let _one = RATES.lock().unwrap_or_else(|e| e.into_inner());
        let mut faults = Vec::new();
        for lang in ["en", "de", "es", "fr", "pl", "pt-BR", "tr", "zh-CN", "zh-TW"] {
            larp_core::i18n::initialize(Some(lang));
            for text in ["small", "xlarge"] {
                let mut s = on(measured(text), "1920x1080");
                let tabs = tabs(&s);
                for (tab, page) in tabs.iter().enumerate() {
                    for (at, item) in rows(page).iter().enumerate() {
                        let Some(impact) = impact_of(&s, item) else { continue };
                        let key = match *item {
                            Item::Opt(o) => s.opts[o].def.key,
                            _ => impact.key,
                        };
                        s.menu.look.tab = tab;
                        s.menu.look.row[tab] = at;
                        for choosing in [None, Some(0)] {
                            if choosing.is_some() && impact.order == impact::Order::Unknown {
                                continue;
                            }
                            s.menu.look.choosing = choosing;
                            let v = sample_view(&s, key);
                            for (w, h) in [(1024, 768), (1280, 720), (1920, 1080), (3440, 1440)] {
                                // (The buttons at the foot are not the meter's.)
                                let foot = |f: &String| v.words.buttons.iter().any(|(word, _)| f.contains(word.as_str()));
                                faults.extend(layout_faults(&v, w, h).into_iter().filter(|f| !foot(f)).map(|f| format!("{lang} {text} {w}x{h} {key}: {f}")));
                            }
                        }
                    }
                }
            }
        }
        larp_core::i18n::initialize(Some("en"));
        assert!(faults.is_empty(), "{} faults, first: {:#?}", faults.len(), &faults[..faults.len().min(20)]);
    }

    /// `local_shadow_quality` with the title's own known and what was measured of it here.
    fn measured(text: &str) -> State {
        let mut s = picked("local_shadow_quality", Some("medium"), text);
        s.live = true;
        let context = vram::context(&s, "local_shadow_quality");
        vram::know_for_test(&context, "local_shadow_quality", "low", "medium", &[101, 99]);
        vram::know_for_test(&context, "local_shadow_quality", "high", "medium", &[-198, -201, -240]);
        s
    }

    /// Only what was measured has a figure, against the value the option has; idle rows have no memory line.
    #[test]
    fn the_memory_is_what_was_measured() {
        let memory = |s: &State| view(s).impact.picked.unwrap().memory;
        let m = memory(&measured("small"));
        let texts: Vec<Option<&str>> = m.figures.iter().map(|f| f.as_ref().and_then(|f| f.vram.as_deref())).collect();
        assert_eq!(texts, [None, Some("−100 MB"), None, Some("+200 … +240 MB"), None]);
        assert_eq!(m.line, Some("look.vram.known"));
        let line = |key: &str, live: bool| {
            let mut s = picked(key, None, "small");
            s.live = live;
            let m = memory(&s);
            assert!(m.figures.iter().all(Option::is_none), "{key}");
            m.line
        };
        assert_eq!(line("resolution", true), None);
        assert_eq!(line("water_quality", true), None);
        assert_eq!(line("water_quality", false), None);
    }

    /// `s` on a screen of this size.
    fn on(mut s: State, size: &str) -> State {
        let o = s.opts.iter().position(|o| o.def.key == "resolution").unwrap();
        s.opts[o].wanted = s.opts[o].def.choices.iter().position(|c| c.text == size);
        s.opts[o].running = s.opts[o].wanted;
        s
    }

    // No D3D12 device in these tests. Exercise the same comparisons as a Series S run on
    // RX 5000 with FSR available, retaining local readings and the actual menu selection.
    fn sample_view(s: &State, key: &str) -> View {
        let mut v = view(s);
        if let Some(opt) = opt_of(s, key)
            && opt.env.is_none()
            && let Some(m) = v.impact.picked.as_mut()
        {
            m.memory = if key == "upscaler_mode" && v.options.is_empty() {
                render_size(s, opt, true, true)
            } else {
                with_logs(s, opt, std::mem::take(&mut m.memory), true, true, key == "upscaler")
            };
            if let Some(plain) = impact::of(key, false) {
                m.impact = *plain;
            }
        }
        v
    }

    #[test]
    fn estimates_follow_the_set_value_and_the_running_output() {
        let _one = RATES.lock().unwrap_or_else(|e| e.into_inner());
        larp_core::i18n::initialize(Some("en"));
        let key = "upscaler_mode";
        let mut s = on(picked(key, Some("quality"), "small"), "1920x1080");
        let opt = s.opts.iter_mut().find(|o| o.def.key == "resolution").unwrap();
        opt.wanted = opt.def.choices.iter().position(|c| c.text == "3840x2160");
        assert_eq!(output_size(&s), (1920, 1080));
        s.menu.look.choosing = Some(2);
        let m = sample_view(&s, key).impact.picked.unwrap().memory;
        let native = m.figures[0].as_ref().unwrap();
        assert_eq!(native.gpu.as_deref(), Some("+23%"));
        assert_eq!(native.vram.as_deref(), Some("+470 MB"));
        assert!(m.figures[1].is_none());
        assert_eq!(m.figures[2].as_ref().unwrap().gpu.as_deref(), Some("−4%"));
        let mut s = on(s, "3840x2160");
        assert!(sample_view(&s, key).impact.picked.unwrap().memory.figures.iter().all(Option::is_none));
        s.opts.iter_mut().find(|o| o.def.key == key).unwrap().env = Some(("0.6".into(), 0.6));
        s.menu.look.choosing = None;
        let v = view(&s);
        assert!(!v.pressable && v.options.is_empty());
        assert!(v.impact.picked.unwrap().memory.logged.is_none());
    }

    #[test]
    fn render_size_uses_native_and_the_same_local_reading_as_modes() {
        let _one = RATES.lock().unwrap_or_else(|e| e.into_inner());
        larp_core::i18n::initialize(Some("en"));
        let mut s = on(picked("upscaler_mode", Some("80%"), "small"), "1920x1080");
        let line = |s: &State| render_size(s, opt_of(s, "upscaler_mode").unwrap(), true, true).logged;
        let size = line(&s).unwrap();
        assert!(size.contains("−12%") && !size.contains("MB"));
        s.menu.look.choosing = Some(67);
        assert!(line(&s).is_none());
        s.menu.look.choosing = Some(67 - 33);
        assert!(line(&s).unwrap().contains("−470 MB"));
        s = on(s, "2560x1440");
        s.menu.look.choosing = Some(58 - 33);
        let context = vram::context(&s, "upscaler_mode");
        vram::know_for_test(&context, "upscaler_mode", "balanced", "native", &[435]);
        let local = line(&s).unwrap();
        assert!(local.contains("−435 MB*") && !local.contains("1030"));
    }

    #[test]
    fn local_memory_wins_and_has_its_own_colour_and_source() {
        let _one = RATES.lock().unwrap_or_else(|e| e.into_inner());
        larp_core::i18n::initialize(Some("en"));
        let s = on(picked("upscaler_mode", Some("quality"), "small"), "1920x1080");
        let opt = opt_of(&s, "upscaler_mode").unwrap();
        let own = Memory { figures: vec![Some(memory_cost((-65, -65)))], line: Some("look.vram.known"), ..Memory::default() };
        let m = with_logs(&s, opt, own, true, true, false);
        let native = m.figures[0].as_ref().unwrap();
        assert_eq!(native.gpu.as_deref(), Some("+23%"));
        assert_eq!(native.vram.as_deref(), Some("−65 MB*"));
        assert_eq!(native.memory_order, Ordering::Less);
        assert_eq!(m.figures[2].as_ref().unwrap().vram.as_deref(), Some("−45 MB"));
        assert_eq!(m.logged.as_deref(), Some(t("look.impact.mixed")));
        assert!(m.line.is_none());
        assert_eq!(memory_cost((-30, 55)).memory_order, Ordering::Equal);
        let m = with_logs(&s, opt, Memory::default(), true, false, false);
        assert!(m.figures.iter().flatten().all(|f| f.vram.is_none()));
    }

    #[test]
    fn slider_preview_uses_off_and_never_shows_two_memory_numbers() {
        let _one = RATES.lock().unwrap_or_else(|e| e.into_inner());
        larp_core::i18n::initialize(Some("en"));
        let mut s = on(picked("frame_generation", None, "small"), "1920x1080");
        let opt = opt_of(&s, "frame_generation").unwrap();
        let at = picks(opt).iter().position(|&p| vram::name(opt, p).as_deref() == Some("2x")).unwrap();
        assert!(with_logs(&s, opt, Memory::default(), true, true, false).logged.is_none());
        s.menu.look.choosing = Some(at);
        let opt = opt_of(&s, "frame_generation").unwrap();
        let line = with_logs(&s, opt, Memory::default(), true, true, false).logged.unwrap();
        assert!(line.contains("+13%") && line.contains("+215 MB"));
        let mut own = Memory { totals: vec![None; at + 1], ..Memory::default() };
        own.totals[at] = Some("+165 MB".into());
        let m = with_logs(&s, opt, own, true, true, false);
        assert_eq!(m.totals[at].as_deref(), Some("+165 MB"));
        assert!(!m.logged.unwrap().contains("MB"));
    }

    #[test]
    fn the_meter_in_words_says_what_the_meter_draws() {
        let _one = RATES.lock().unwrap_or_else(|e| e.into_inner());
        larp_core::i18n::initialize(Some("en"));
        let key = "local_shadow_quality";
        let mut s = on(picked(key, None, "small"), "1920x1080");
        let opt = s.opts.iter_mut().find(|o| o.def.key == key).unwrap();
        opt.title = Some(opt.def.choices.iter().find(|c| c.text == "low").unwrap().value);
        let impact = sample_view(&s, key).impact;
        let words = impact.words();
        // Its title with what it loads, then three bars and the rating's word.
        assert_eq!(words[0][0].0, Tone::Quiet);
        assert!(words[0][0].1.starts_with(t("look.impact.title")), "{:?}", words[0]);
        let bars: String = words[1].iter().filter(|part| matches!(part.0, Tone::Accent | Tone::Off)).map(|part| part.1.as_str()).collect();
        assert_eq!(bars.matches(BAR).count(), 3, "{:?}", words[1]);
        assert!(words[1].iter().any(|part| part.0 == Tone::Strong && !part.1.trim().is_empty()));
        // Beside a value, what it takes more than the value set, under the heads of what is said.
        assert!(impact.figure_heads().is_some_and(|heads| heads.contains("VRAM")));
        assert!(impact.figure_words(2).contains(&(Tone::Heavier, "+205 MB".to_owned())), "{:?}", impact.figure_words(2));
        // Nothing is said of a row that has no meter.
        let none = Impacts::default();
        assert!(none.words().is_empty() && none.figure_heads().is_none() && none.figure_words(0).is_empty());
    }

    #[test]
    fn title_values_and_localised_figures() {
        let _one = RATES.lock().unwrap_or_else(|e| e.into_inner());
        larp_core::i18n::initialize(Some("en"));
        let key = "local_shadow_quality";
        let mut s = on(picked(key, None, "small"), "1920x1080");
        let opt = s.opts.iter_mut().find(|o| o.def.key == key).unwrap();
        opt.title = Some(opt.def.choices.iter().find(|c| c.text == "low").unwrap().value);
        let m = sample_view(&s, key).impact.picked.unwrap().memory;
        assert_eq!(m.figures[2].as_ref().unwrap().vram.as_deref(), Some("+205 MB"));
        for (lang, expected) in [("de", "−7 %"), ("fr", "−7 %"), ("es", "−7 %"), ("tr", "−%7"), ("zh-CN", "−7%")] {
            larp_core::i18n::initialize(Some(lang));
            assert_eq!(percent(-7), expected);
            assert_eq!(t("look.impact.logged_off").matches("{0}").count(), 1);
        }
        larp_core::i18n::initialize(Some("en"));
    }

    /// Pictures of rows with a meter, as .ppm files in the folder `LARP_MENU_METERS`.
    #[test]
    #[ignore = "writes pictures; run with LARP_MENU_METERS"]
    fn meter_pictures() {
        let Some(dir) = std::env::var_os("LARP_MENU_METERS") else { return };
        let _one = RATES.lock().unwrap_or_else(|e| e.into_inner());
        for lang in ["en", "de", "pl", "zh-CN"] {
            larp_core::i18n::initialize(Some(lang));
            for text in ["small", "xlarge"] {
                for (key, choice, size) in [
                    ("upscaler_mode", "quality", "1920x1080"),
                    ("upscaler_mode", "quality", "2560x1440"),
                    ("upscaler_mode", "quality", "3840x2160"),
                    ("upscaler_mode", "native", "1920x1080"),
                    ("upscaler_mode", "80%", "1920x1080"),
                    ("real_frame_cap", "20", "1920x1080"),
                    ("rt_directional_shadows", "low", "1920x1080"),
                    ("frame_generation", "2x", "1920x1080"),
                    ("texture_detail", "1 level down", "1920x1080"),
                    ("upscaler", "xess", "1920x1080"),
                    ("field_of_view", "90", "1920x1080"),
                    ("lighting", "normal", "1920x1080"),
                    ("local_shadow_quality", "medium", "1920x1080"),
                    ("directional_shadow_quality", "low", "1920x1080"),
                    ("particle_quality", "low", "1920x1080"),
                ] {
                    let mut s = on(picked(key, Some(choice), text), size);
                    s.live = true;
                    s.manager = larp_game::hooks::hooks(larp_game::KNOWN_BUILDS[0].blake3).unwrap().settings.as_ref();
                    s.menu.values.as_mut().unwrap().insert("console".into(), "series-s".into());
                    for opt in &mut s.opts {
                        opt.running = opt.wanted;
                    }
                    if choice == "80%" {
                        s.menu.look.row[s.menu.look.tab] += 1;
                    }
                    let (w, h, px) = paint(&sample_view(&s, key), 1920, 1080).unwrap();
                    let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
                    px.iter().for_each(|p| ppm.extend_from_slice(&p[..3]));
                    let file = format!("{key}-{choice}-{size}-{lang}-{text}.ppm").replace(' ', "-");
                    std::fs::write(std::path::Path::new(&dir).join(file), ppm).unwrap();
                }
            }
        }
        larp_core::i18n::initialize(Some("en"));
    }
}
