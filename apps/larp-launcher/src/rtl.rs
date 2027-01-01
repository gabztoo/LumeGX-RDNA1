//! Arabic, Farsi, Hebrew and Urdu: the window as in a mirror, its words put in their order.
//!
//! The window is laid out from left to right in every language. In these four, what a frame has drawn is turned
//! over from right to left as the frame ends, and the pointer with it as the next begins: no page knows of it.
//! Words are not mirrored: each text is broken into lines and put in the order it is read in (the text engine
//! joins the letters, but has no notion of a line that runs both ways). What must keep its left and right (Home's
//! picture, the logo, a flag, a keyboard) is marked as it is drawn, with [`mark`] and [`keep`], and only moved.
//! Every other language: one look at a flag a frame, and nothing else.

use eframe::egui;
use egui::epaint::{Galley, Shape};
use egui::epaint::text::{ByteIndex, ByteRangeExt};
use egui::text::{LayoutJob, LayoutSection, TextWrapping};
use egui::{pos2, Align, Event, Id, Key, LayerId, Pos2, Rect};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use unicode_bidi::{bidi_class, BidiClass, BidiInfo, Level};

#[derive(Clone, Copy)]
struct Kept {
    layer: LayerId,
    from: usize,
    to: usize,
    rect: Rect,
    /// The pointer works in it: it is not turned over there either.
    live: bool,
}

fn on_id() -> Id {
    Id::unique("rtl on")
}
fn kept_id() -> Id {
    Id::unique("rtl kept")
}

/// Whether the window reads from right to left.
pub fn on(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(on_id())).unwrap_or(false)
}
/// For a test that looks for things where the pages put them: the window is not turned over.
#[cfg(test)]
pub fn never(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(Id::unique("rtl never"), true));
}
/// Said by the window as each frame begins.
pub fn set(ctx: &egui::Context, rtl: bool) {
    #[cfg(test)]
    let rtl = rtl && !ctx.data(|d| d.get_temp(Id::unique("rtl never"))).unwrap_or(false);
    if on(ctx) != rtl {
        ctx.data_mut(|d| d.insert_temp(on_id(), rtl));
        ctx.request_repaint();
    }
}
/// Where on the screen a place of the pages is, or the other way round: for what is said to Windows, which knows of no
/// mirror.
pub fn real(ctx: &egui::Context, at: Pos2) -> Pos2 {
    if on(ctx) { pos2(ctx.content_rect().center().x * 2. - at.x, at.y) } else { at }
}
/// Where `p` is in its drawing: what follows, up to [`keep`], keeps its left and right.
pub fn mark(p: &egui::Painter) -> usize {
    if on(p.ctx()) { p.ctx().graphics(|g| g.get(p.layer_id()).map_or(0, |l| l.next_idx().0)) } else { 0 }
}
/// What was drawn with `p` since `from`, all of it within `rect`, is moved to `rect`'s place in the mirror and not
/// turned over. `live`: the pointer works in it.
pub fn keep(p: &egui::Painter, from: usize, rect: Rect, live: bool) {
    if !on(p.ctx()) {
        return;
    }
    let (layer, to) = (p.layer_id(), mark(p));
    p.ctx().data_mut(|d| d.get_temp_mut_or_default::<Vec<Kept>>(kept_id()).push(Kept { layer, from, to, rect, live }));
}

/// Where a picture kept in `rect` lies (`whole`) for what is turned over beside it: glass over the picture's edge shows
/// the edge it is over. The other way round, the same again.
pub fn behind(ctx: &egui::Context, whole: Rect, rect: Rect) -> Rect {
    if on(ctx) {
        let twice = rect.left() + rect.right();
        Rect::from_min_max(pos2(twice - whole.left(), whole.top()), pos2(twice - whole.right(), whole.bottom()))
    } else {
        whole
    }
}

/// `line`, a text on one line, as it will be seen: to be measured before it is placed. (As it comes from the text engine,
/// one that begins with a Latin word has its Arabic letters unjoined, and is wider.)
pub fn as_seen(ctx: &egui::Context, line: Arc<Galley>) -> Arc<Galley> {
    if !on(ctx) || line.rows.len() > 1 || !line.job.text.chars().any(rtl_letter) {
        return line;
    }
    ctx.with_plugin(|m: &mut Mirror| {
        let frame = m.frame;
        let key = Arc::as_ptr(&line) as usize;
        let made = m.lines.entry(key).or_insert_with(|| {
            let made = in_order(ctx, &line);
            let mut job = (*made.job).clone();
            job.halign = Align::LEFT;
            Done { of: line.clone(), made: Some(ctx.fonts_mut(|f| f.layout_job(job))), seen: frame }
        });
        made.seen = frame;
        let made = made.made.clone().unwrap();
        // In its order already: only moved.
        m.done.insert(Arc::as_ptr(&made) as usize, Done { of: made.clone(), made: None, seen: frame });
        made
    })
    .unwrap_or(line)
}

/// `add`'s part of `ui`, words that read from the left (a release's notes, in English), stays as it is.
pub fn as_written(ui: &mut egui::Ui, text: &str, add: impl FnOnce(&mut egui::Ui)) {
    if !on(ui.ctx()) || text.chars().any(rtl_letter) {
        return add(ui);
    }
    let from = mark(ui.painter());
    let whole = ui.max_rect().x_range();
    let done = ui.scope(add).response.rect;
    let seen = done.y_range().intersection(ui.clip_rect().y_range());
    keep(ui.painter(), from, Rect::from_x_y_ranges(whole, seen), true);
}

pub fn install(ctx: &egui::Context) {
    ctx.add_plugin(Mirror::default());
}

#[derive(Default)]
struct Mirror {
    /// Texts already put in order, by the address of the one they were made from (held here, so that it stays its own).
    done: HashMap<usize, Done>,
    /// The ones measured before they were placed, the same way.
    lines: HashMap<usize, Done>,
    frame: u64,
}
struct Done {
    of: Arc<Galley>,
    made: Option<Arc<Galley>>,
    seen: u64,
}

fn turned(r: Rect, twice: f32) -> Rect {
    Rect::from_min_max(pos2(twice - r.right(), r.top()), pos2(twice - r.left(), r.bottom()))
}

impl egui::Plugin for Mirror {
    fn debug_name(&self) -> &'static str {
        "right to left"
    }
    fn on_begin_pass(&mut self, ui: &mut egui::Ui) {
        if on(ui.ctx()) {
            ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<Vec<Kept>>(kept_id()).clear());
        }
    }
    fn on_end_pass(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if !on(&ctx) {
            self.done.clear();
            self.lines.clear();
            return;
        }
        self.frame += 1;
        let twice = ctx.content_rect().center().x * 2.;
        let kept: Vec<Kept> = ctx.data(|d| d.get_temp(kept_id())).unwrap_or_default();
        let mut layers: Vec<LayerId> = ctx.memory(|m| m.layer_ids().collect());
        layers.extend([LayerId::background(), LayerId::debug()]);
        layers.sort_by_key(|l| (l.order, l.id.value()));
        layers.dedup();
        for layer in layers {
            // Taken out, for a text is laid out with the same context the list is in.
            let mut all: Vec<egui::epaint::ClippedShape> = ctx.graphics(|g| g.get(layer).map(|l| l.all_entries().cloned().collect())).unwrap_or_default();
            for (i, one) in all.iter_mut().enumerate() {
                // (The outermost, which closes last: an icon on a kept picture goes with the picture.)
                let held = kept.iter().rfind(|k| k.layer == layer && (k.from..k.to).contains(&i));
                let by = held.map(|k| turned(k.rect, twice).left() - k.rect.left());
                one.clip_rect = match by {
                    Some(by) => Rect::from_min_max(one.clip_rect.min + egui::vec2(by, 0.), one.clip_rect.max + egui::vec2(by, 0.)),
                    None => turned(one.clip_rect, twice),
                };
                self.turn(&ctx, &mut one.shape, twice, by);
            }
            ctx.graphics_mut(|g| {
                if let Some(list) = g.get_mut(layer) {
                    for (i, one) in all.into_iter().enumerate() {
                        list.mutate_shape(egui::layers::ShapeIdx(i), |s| *s = one);
                    }
                }
            });
        }
        let frame = self.frame;
        self.done.retain(|_, d| frame - d.seen < 60);
        self.lines.retain(|_, d| frame - d.seen < 60);
    }
    fn input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        if !on(ctx) {
            return;
        }
        let twice = ctx.content_rect().center().x * 2.;
        let kept: Vec<Kept> = ctx.data(|d| d.get_temp(kept_id())).unwrap_or_default();
        let there = |at: Pos2| {
            let over = pos2(twice - at.x, at.y);
            let held = kept.iter().find(|k| k.live && turned(k.rect, twice).contains(at) && ctx.layer_id_at(over).is_none_or(|l| l == k.layer));
            held.map_or(over, |k| pos2(at.x - turned(k.rect, twice).left() + k.rect.left(), at.y))
        };
        // In a field the arrows go through its letters.
        let typing = ctx.text_edit_focused();
        for ev in &mut input.events {
            match ev {
                Event::PointerMoved(at) => *at = there(*at),
                Event::PointerButton { pos, .. } | Event::Touch { pos, .. } => *pos = there(*pos),
                Event::MouseWheel { delta, .. } => delta.x = -delta.x,
                Event::Key { key, .. } if !typing => {
                    *key = match *key {
                        Key::ArrowLeft => Key::ArrowRight,
                        Key::ArrowRight => Key::ArrowLeft,
                        other => other,
                    }
                }
                _ => {}
            }
        }
    }
    fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        if !on(ctx) {
            return;
        }
        use egui::viewport::ResizeDirection as Dir;
        use egui::CursorIcon as Cur;
        let icon = &mut output.platform_output.cursor_icon;
        *icon = match *icon {
            Cur::ResizeNwSe => Cur::ResizeNeSw,
            Cur::ResizeNeSw => Cur::ResizeNwSe,
            other => other,
        };
        let twice = ctx.content_rect().center().x * 2.;
        if let Some(ime) = &mut output.platform_output.ime {
            (ime.rect, ime.cursor_rect) = (turned(ime.rect, twice), turned(ime.cursor_rect, twice));
        }
        // The window's edges are the real ones.
        for asked in output.viewport_output.values_mut().flat_map(|v| &mut v.commands) {
            if let egui::ViewportCommand::BeginResize(dir) = asked {
                *dir = match *dir {
                    Dir::East => Dir::West,
                    Dir::West => Dir::East,
                    Dir::NorthEast => Dir::NorthWest,
                    Dir::NorthWest => Dir::NorthEast,
                    Dir::SouthEast => Dir::SouthWest,
                    Dir::SouthWest => Dir::SouthEast,
                    other => other,
                };
            }
        }
    }
}

impl Mirror {
    /// `shape` in the mirror, or only moved `by` so much.
    fn turn(&mut self, ctx: &egui::Context, shape: &mut Shape, twice: f32, by: Option<f32>) {
        let x = |p: &mut Pos2| p.x = by.map_or(twice - p.x, |by| p.x + by);
        match shape {
            Shape::Vec(all) => {
                for s in all {
                    self.turn(ctx, s, twice, by);
                }
            }
            Shape::Circle(s) => x(&mut s.center),
            Shape::Ellipse(s) => x(&mut s.center),
            Shape::LineSegment { points, .. } => points.iter_mut().for_each(x),
            Shape::Path(s) => s.points.iter_mut().for_each(x),
            Shape::QuadraticBezier(s) => s.points.iter_mut().for_each(x),
            Shape::CubicBezier(s) => s.points.iter_mut().for_each(x),
            Shape::Rect(s) => match by {
                Some(by) => s.rect = s.rect.translate(egui::vec2(by, 0.)),
                None => {
                    s.rect = turned(s.rect, twice);
                    s.angle = -s.angle;
                    let c = &mut s.corner_radius;
                    (c.nw, c.ne, c.sw, c.se) = (c.ne, c.nw, c.se, c.sw);
                    if let Some(brush) = &mut s.brush {
                        let uv = &mut Arc::make_mut(brush).uv;
                        (uv.min.x, uv.max.x) = (uv.max.x, uv.min.x);
                    }
                }
            },
            Shape::Mesh(m) => Arc::make_mut(m).vertices.iter_mut().for_each(|v| x(&mut v.pos)),
            Shape::Text(t) => {
                let was = t.galley.rect.translate(t.pos.to_vec2());
                let to = by.map_or_else(|| turned(was, twice), |by| was.translate(egui::vec2(by, 0.)));
                // (A label that goes on in a row begins where the last one ended: from the right, whatever its letters.)
                let goes_on = by.is_none() && t.galley.job.sections.first().is_some_and(|s| s.leading_space > 0.);
                match self.ordered(ctx, &t.galley, goes_on) {
                    Some(made) => {
                        // Lines end where they began; one line keeps its middle, whatever it is measured from.
                        let end = if made.rows.len() == 1 { to.center().x + made.rect.width() / 2. } else { to.right() };
                        t.pos.x = end - made.rect.right();
                        t.galley = made;
                    }
                    None => t.pos.x += to.left() - was.left(),
                }
            }
            // (Only the card's own turn at the live scenes, which draws beside the window.)
            Shape::Noop | Shape::Callback(_) | Shape::Clear(_) => {}
            #[allow(unreachable_patterns)]
            _ => {}
        }
    }
    fn ordered(&mut self, ctx: &egui::Context, of: &Arc<Galley>, goes_on: bool) -> Option<Arc<Galley>> {
        if !goes_on && !of.job.text.chars().any(rtl_letter) {
            return None;
        }
        let frame = self.frame;
        let d = self.done.entry(Arc::as_ptr(of) as usize).or_insert_with(|| Done { of: of.clone(), made: Some(in_order(ctx, of)), seen: frame });
        debug_assert!(Arc::ptr_eq(&d.of, of));
        d.seen = frame;
        d.made.clone()
    }
}

fn rtl_letter(c: char) -> bool {
    matches!(bidi_class(c), BidiClass::R | BidiClass::AL)
}

/// `of`, laid out again line by line, each line's parts in the order the eye meets them.
fn in_order(ctx: &egui::Context, of: &Galley) -> Arc<Galley> {
    let job = &*of.job;
    let wide = |range: Range<usize>| {
        let part = pieces(job, [range]);
        ctx.fonts_mut(|f| f.layout_job(part)).rect.width()
    };
    let most_rows = job.wrap.max_rows.max(1);
    // Where it goes on from another label in a row, its first line begins that far in: from the right.
    let indent = job.sections.first().map_or(0., |s| s.leading_space);
    let one = of.rows.len() <= 1 && !of.elided;
    let mut width = if one { f32::INFINITY } else { job.wrap.max_width + 0.5 };
    let (mut lines, mut cut);
    let mut tries = 0;
    loop {
        (lines, cut) = broken(&job.text, (width, indent), most_rows, &wide);
        // A line more than there is room for: a hair wider rather.
        if lines.len() <= of.rows.len() || tries == 4 {
            break;
        }
        (width, tries) = (width * 1.02, tries + 1);
    }
    let mut out = LayoutJob { halign: if job.halign == Align::Center { Align::Center } else { Align::RIGHT }, first_row_min_height: job.first_row_min_height, wrap: TextWrapping { max_width: f32::INFINITY, ..Default::default() }, ..LayoutJob::default() };
    let last = lines.len() - 1;
    for (n, line) in lines.into_iter().enumerate() {
        // What is left out is left out where the line ends: at its left.
        if n == last && cut {
            let format = format_at(job, line.end.saturating_sub(1));
            add(&mut out, "\u{2026}", format);
        }
        for part in visual(&job.text[line.clone()]) {
            match part {
                Part::As(r) => {
                    for (r, f) in split(job, line.start + r.start..line.start + r.end) {
                        add(&mut out, &job.text[r], f);
                    }
                }
                Part::Turned(r) => {
                    let text: String = job.text[line.start + r.start..line.start + r.end].chars().rev().map(other_way).collect();
                    add(&mut out, &text, format_at(job, line.start + r.start));
                }
            }
        }
        if n == 0 && indent > 0. {
            add(&mut out, "\u{200b}", format_at(job, line.start));
            out.sections.last_mut().unwrap().leading_space = indent;
        }
        if n < last {
            add(&mut out, "\n", format_at(job, line.start));
        }
    }
    ctx.fonts_mut(|f| f.layout_job(out))
}

fn add(out: &mut LayoutJob, text: &str, format: egui::TextFormat) {
    let from = out.text.len();
    out.text.push_str(text);
    out.sections.push(LayoutSection { leading_space: 0., wrap_indent: 0., byte_range: ByteIndex(from)..ByteIndex(out.text.len()), format });
}
fn split(job: &LayoutJob, range: Range<usize>) -> Vec<(Range<usize>, egui::TextFormat)> {
    job.sections
        .iter()
        .filter_map(|s| {
            let own = s.byte_range.as_usize();
            let (a, b) = (own.start.max(range.start), own.end.min(range.end));
            (a < b).then(|| (a..b, s.format.clone()))
        })
        .collect()
}
fn format_at(job: &LayoutJob, at: usize) -> egui::TextFormat {
    job.sections.iter().find(|s| s.byte_range.as_usize().contains(&at)).or(job.sections.last()).map(|s| s.format.clone()).unwrap_or_default()
}
fn pieces(job: &LayoutJob, ranges: impl IntoIterator<Item = Range<usize>>) -> LayoutJob {
    let mut out = LayoutJob { wrap: TextWrapping { max_width: f32::INFINITY, ..Default::default() }, ..LayoutJob::default() };
    for (r, f) in ranges.into_iter().flat_map(|r| split(job, r)) {
        add(&mut out, &job.text[r], f);
    }
    out
}

/// `text`'s lines, at most `most` of them, none wider than `width` where a space allows; and whether some of it is left
/// out, the last line then being short enough for "…". The first has `indent` less.
fn broken(text: &str, (width, indent): (f32, f32), most: usize, wide: &impl Fn(Range<usize>) -> f32) -> (Vec<Range<usize>>, bool) {
    let mut lines: Vec<Range<usize>> = Vec::new();
    let mut from = 0;
    for paragraph in text.split('\n') {
        let end = from + paragraph.len();
        if !width.is_finite() {
            lines.push(from..end);
        } else {
            let (mut start, mut at, mut so_far) = (from, from, if from == 0 { indent } else { 0. });
            for word in paragraph.split_inclusive(' ') {
                let bare = word.trim_end_matches(' ').len();
                let own = if bare == 0 { 0. } else { wide(at..at + bare) };
                if at > start && so_far + own > width {
                    lines.push(start..start + text[start..at].trim_end_matches(' ').len());
                    (start, so_far) = (at, 0.);
                }
                so_far += if bare == word.len() { own } else { wide(at..at + word.len()).max(own) };
                at += word.len();
            }
            lines.push(start..end);
        }
        from = end + 1;
    }
    let fits = |r: &Range<usize>| !width.is_finite() || wide(r.clone()) <= width + 0.5;
    if lines.len() <= most && (most > 1 || lines.iter().all(fits)) {
        return (lines, false);
    }
    // Cut: the last line that shows takes in all it can.
    lines.truncate(most);
    let last = lines.last_mut().unwrap();
    let whole = text[last.start..].split('\n').next().unwrap_or("");
    let ends: Vec<usize> = whole.char_indices().map(|(i, _)| i).collect();
    let n = ends.partition_point(|&i| i == 0 || wide(last.start..last.start + i) + 10. <= width);
    last.end = last.start + whole[..ends.get(n.saturating_sub(1)).copied().unwrap_or(0)].trim_end().len();
    (lines, true)
}

#[derive(Debug, PartialEq)]
enum Part {
    /// To be laid out as it stands: one stretch of letters, which the text engine puts in their own order.
    As(Range<usize>),
    /// Signs and spaces read from the right: backwards, and brackets the other way round.
    Turned(Range<usize>),
}

/// A line's parts from left to right, the line itself being read from the right.
fn visual(line: &str) -> Vec<Part> {
    let weighed = as_meant(line);
    let info = BidiInfo::new(&weighed, Some(Level::rtl()));
    let Some(paragraph) = info.paragraphs.first() else { return Vec::new() };
    let (levels, runs) = info.visual_runs(paragraph, paragraph.range.clone());
    let mut out = Vec::new();
    for run in runs {
        if levels[run.start].is_ltr() {
            out.push(Part::As(run));
            continue;
        }
        // Word by word: a font that lacks the letters gives them to another, and what stands in two fonts is
        // laid out one after the other from the left.
        let mut parts: Vec<Part> = Vec::new();
        for (i, c) in line[run.clone()].char_indices() {
            let r = run.start + i..run.start + i + c.len_utf8();
            let letter = rtl_letter(c) || matches!(bidi_class(c), BidiClass::NSM | BidiClass::BN);
            match parts.last_mut() {
                Some(Part::As(last)) if letter => last.end = r.end,
                Some(Part::Turned(last)) if !letter => last.end = r.end,
                _ => parts.push(if letter { Part::As(r) } else { Part::Turned(r) }),
            }
        }
        out.extend(parts.into_iter().rev());
    }
    out
}
/// `line` as its order is to be found, byte for byte as long. By the letter of the rules "30 FPS" among Arabic words is
/// "FPS 30" and ".ini" is "ini.": a number goes with the Latin word after it, and a dot with the one it begins. What
/// stands on either side of a "·" are things of their own.
fn as_meant(line: &str) -> String {
    let all: Vec<char> = line.chars().collect();
    let latin = |c: Option<&char>| c.is_some_and(char::is_ascii_alphabetic);
    let mut out = String::with_capacity(line.len());
    for (i, &c) in all.iter().enumerate() {
        // A size, "2560 × 1440", is one thing.
        let times = |i: usize| all.get(i) == Some(&' ') && all.get(i + 1) == Some(&'\u{d7}') && all.get(i + 2) == Some(&' ');
        let digits = |c: &char| c.is_ascii_digit();
        out.push(match c {
            '\u{b7}' => '\u{5d0}',
            // (And so is a rate, "2×".)
            '\u{d7}' if (i > 1 && digits(&all[i - 2])) || (i > 0 && digits(&all[i - 1])) => '\u{e9}',
            '0'..='9' if times(i + all[i..].iter().take_while(|c| digits(c)).count()) || {
                let back = all[..i].iter().rev().take_while(|c| digits(c)).count();
                i >= back + 3 && times(i - back - 3)
            } => 'a',
            '0'..='9' => {
                let after = all[i..].iter().position(|c| !(c.is_ascii_digit() || matches!(c, '.' | ','))).map_or(all.len(), |n| i + n);
                if latin(all.get(after)) || all.get(after) == Some(&'\u{d7}') || (all.get(after) == Some(&' ') && latin(all.get(after + 1))) { 'a' } else { c }
            }
            '.' if latin(all.get(i + 1)) && (i == 0 || all[i - 1] == ' ') => 'a',
            other => other,
        });
    }
    debug_assert_eq!(out.len(), line.len());
    out
}
fn other_way(c: char) -> char {
    match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '<' => '>',
        '>' => '<',
        '\u{ab}' => '\u{bb}',
        '\u{bb}' => '\u{ab}',
        '\u{2039}' => '\u{203a}',
        '\u{203a}' => '\u{2039}',
        '\u{2192}' => '\u{2190}',
        '\u{2190}' => '\u{2192}',
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(line: &str) -> String {
        visual(line)
            .into_iter()
            .map(|p| match p {
                // (Letters from the right are put in their order by the text engine: here by hand.)
                Part::As(r) if line[r.clone()].chars().any(rtl_letter) => line[r].chars().rev().collect::<String>(),
                Part::As(r) => line[r].to_owned(),
                Part::Turned(r) => line[r].chars().rev().map(other_way).collect(),
            })
            .collect()
    }

    #[test]
    fn a_line_that_runs_both_ways_is_put_in_the_order_it_is_read_in() {
        assert_eq!(seen("אבג"), "גבא");
        assert_eq!(seen("אב FSR 3.1 גד"), "דג FSR 3.1 בא");
        assert_eq!(seen("FSR (אב), גד"), "דג ,(בא) FSR");
        assert_eq!(seen("אב: 50%."), ".50% :בא");
        assert_eq!(seen("Steam Deck"), "Steam Deck");
        // A number and its unit, a file's ending, and things set side by side.
        assert_eq!(seen("אב 8 GB גד"), "דג 8 GB בא");
        assert_eq!(seen("אב · 2560 × 1440"), "2560 × 1440 · בא");
        assert_eq!(seen("אב .ini גד"), "דג .ini בא");
        assert_eq!(seen("HelixSR 2× (אב)"), "(בא) HelixSR 2×");
        assert_eq!(seen("אב 1.1× גד"), "דג 1.1× בא");
        assert_eq!(seen("אב · 30 FPS · FSR גד"), "דג FSR · 30 FPS · בא");
    }

    #[test]
    fn lines_break_at_spaces_in_the_order_of_reading() {
        let wide = |r: Range<usize>| r.len() as f32;
        let text = "aaaa bbbb cccc\n\ndd";
        let (lines, cut) = broken(text, (9., 0.), usize::MAX, &wide);
        assert_eq!((lines.iter().map(|r| &text[r.clone()]).collect::<Vec<_>>(), cut), (vec!["aaaa bbbb", "cccc", "", "dd"], false));
        let (lines, cut) = broken("aaaa bbbb cccc dddd eeee", (15., 0.), 1, &wide);
        assert!(cut && lines.len() == 1 && lines[0].end <= 5, "{lines:?}");
    }

    /// In a field the cursor stands at the left of a word read from the right, where the next letter goes.
    #[test]
    fn the_cursor_stands_where_the_next_letter_goes() {
        let ctx = egui::Context::default();
        crate::ui::fonts(&ctx);
        let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(1000., 500.));
        for word in ["\u{5e9}\u{5dc}\u{5d5}\u{5dd}", "\u{645}\u{631}\u{62d}\u{628}\u{627}"] {
            let mut text = String::new();
            let mut seen = Vec::new();
            for i in 0..6 {
                let events = if i == 3 { vec![Event::Text(word.to_owned())] } else { vec![] };
                let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), focused: true, events, ..Default::default() }, |ui| {
                    set(ui.ctx(), true);
                    ui.put(Rect::from_min_size(pos2(100., 100.), egui::vec2(300., 30.)), egui::TextEdit::singleline(&mut text).id(Id::unique("field"))).request_focus();
                });
                out.textures_delta.clear();
                let words = out.shapes.iter().find_map(|s| match &s.shape { Shape::Text(t) if t.galley.text().chars().any(rtl_letter) => Some(t.galley.rect.translate(t.pos.to_vec2())), _ => None });
                seen.push((out.platform_output.ime.map(|i| i.cursor_rect.center().x), words));
            }
            let (Some(cursor), Some(words)) = seen.pop().unwrap() else { panic!("{text}") };
            assert!((cursor - words.left()).abs() < 3., "{word}: the cursor at {cursor}, the word at {words:?}");
        }
    }

    /// What is drawn at the left is shown at the right, and pressed there; what is kept is moved and not turned over.
    #[test]
    fn the_window_is_turned_over_and_the_pointer_with_it() {
        let ctx = egui::Context::default();
        install(&ctx);
        let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(1000., 500.));
        let mut pressed = (0, 0);
        let frame = |events: Vec<Event>, pressed: &mut (i32, i32)| {
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                set(ui.ctx(), true);
                let at = Rect::from_min_size(pos2(10., 10.), egui::vec2(100., 40.));
                pressed.0 += ui.interact(at, Id::unique("a"), egui::Sense::click()).clicked() as i32;
                ui.painter().rect_filled(at, 0., egui::Color32::RED);
                let whole = Rect::from_min_size(pos2(0., 100.), egui::vec2(400., 100.));
                let from = mark(ui.painter());
                let left = Rect::from_min_size(pos2(20., 110.), egui::vec2(50., 50.));
                pressed.1 += ui.interact(left, Id::unique("b"), egui::Sense::click()).clicked() as i32;
                ui.painter().rect_filled(left, 0., egui::Color32::BLUE);
                keep(ui.painter(), from, whole, true);
            });
            out.textures_delta.clear();
            out
        };
        frame(vec![], &mut pressed);
        let out = frame(vec![], &mut pressed);
        let of = |color| out.shapes.iter().find_map(|s| match &s.shape { Shape::Rect(r) if r.fill == color => Some(r.rect.left()), _ => None });
        assert_eq!((of(egui::Color32::RED), of(egui::Color32::BLUE)), (Some(890.), Some(620.)));
        for at in [pos2(940., 30.), pos2(640., 130.)] {
            let button = |down| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: down, modifiers: Default::default() };
            frame(vec![Event::PointerMoved(at)], &mut pressed);
            frame(vec![button(true)], &mut pressed);
            frame(vec![button(false)], &mut pressed);
        }
        assert_eq!(pressed, (1, 1));
    }
}
