//! The short New Year's opening: every start after the surprise one, until the season ends.
//!
//! It is the everyday opening (same length, same times, same sound: the sun opens at 0.85 s, the
//! dark lifts from 2.34 s, the launcher is in at 2.87 s), with a few small fireworks far out to the
//! sides and the greeting coming in softly under the logo. It uses the surprise's own fireworks,
//! lettering and languages, so it is a child of `new_year`.

use super::*;

/// Which opening plays at a start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opening {
    /// The surprise: the first start of the season (or `LUMEGX_NEW_YEAR`).
    Surprise,
    /// Every later start in the season.
    Short,
    /// The rest of the year.
    Everyday,
}

/// `due`: what [`splash_due`] gave; `season`: what [`greeting_year`] gave.
pub fn opening(due: Option<i32>, season: Option<i32>) -> Opening {
    if short_preview() && season.is_some() {
        Opening::Short
    } else if due.is_some() {
        Opening::Surprise
    } else if season.is_some() {
        Opening::Short
    } else {
        Opening::Everyday
    }
}

/// `LUMEGX_NEW_YEAR_SHORT=1` (with `LUMEGX_NEW_YEAR=2027`) plays the short one on every start.
fn short_preview() -> bool {
    std::env::var("LUMEGX_NEW_YEAR_SHORT").is_ok_and(|v| !v.trim().is_empty() && v.trim() != "0")
}

/// The everyday opening's times, which the short one keeps.
const LIFT: f32 = 2.34;
const END: f32 = 2.87;

/// Everything leaves with the logo as the dark opens.
fn going(t: f32) -> f32 {
    1.0 - sm((t - LIFT) / (0.62 * (END - LIFT)))
}

/// The small fireworks: far out to the sides and up high, away from the words.
fn short_show() -> Vec<Show> {
    use Kind::{Chrys, Peony};
    // seconds into the opening, place on the 1140 x 702 page, size, kind, colours, brightness
    const LIST: [(f32, f32, f32, f32, Kind, Rgb, Rgb, f32); 5] = [
        (1.00, 176.0, 150.0, 70.0, Peony, GOLD, CORAL, 0.55),
        (1.28, 968.0, 128.0, 82.0, Chrys, PINK, VIOLET, 0.55),
        (1.62, 836.0, 76.0, 56.0, Peony, AQUA, CREAM, 0.42),
        (1.88, 110.0, 296.0, 64.0, Peony, GOLD, WHITE, 0.45),
        (2.10, 1040.0, 318.0, 70.0, Peony, CORAL, GOLD, 0.5),
    ];
    LIST.iter()
        .enumerate()
        .map(|(i, &(t, x, y, r, kind, c, c2, a))| {
            let i = i as u32;
            let n = (near(kind).n as f32 * if r < 90.0 { 0.45 } else { 0.8 }).round() as usize;
            Show { t, at: pos2(x, y), r, kind, c, c2, a, haze: mixc(c2, [150.0, 96.0, 190.0], 0.7), sway: (Rng::new(71 + i * 13).next() - 0.5) * 60.0, stars: stars(kind, n, 1700 + i * 37) }
        })
        .collect()
}

/// The fireworks, made once and kept.
fn shows() -> &'static [Show] {
    static SHOW: std::sync::OnceLock<Vec<Show>> = std::sync::OnceLock::new();
    SHOW.get_or_init(short_show)
}

impl NewYear {
    /// Under the logo: the small fireworks. `t`: seconds into the opening.
    pub fn paint_short_behind(&self, painter: &Painter, screen: Rect, t: f32) {
        let ctx = painter.ctx();
        let v = View::new(screen);
        let mut ink = Ink::new(brush(ctx), ctx);
        paint_show(&mut ink, shows(), &v, t, screen.bottom(), going(t));
        painter.add(ink.mesh);
    }

    /// Over the logo: the greeting, small, under it: the first line a word at a time, then the
    /// quiet one, in the language set with [`NewYear::greet_in`].
    pub fn paint_short_front(&self, painter: &Painter, screen: Rect, t: f32) {
        let ctx = painter.ctx();
        let v = View::new(screen);
        let dim = going(t);
        let words = self.words;
        // (the two lines keep the sizes they have to each other in the surprise)
        let k = 34.0 / words.happy_at.0;
        let mut ink = Ink::new(brush(ctx), ctx);
        short_line(&mut ink, &v, words.happy, words.happy_x, (34.0, 570.0, 440.0), [1.05, 1.11, 1.17, 1.23], t, dim);
        short_line(&mut ink, &v, std::slice::from_ref(words.peace), words.peace_x, (words.peace_at.0 * k, 570.0, 482.0), [1.42], t, dim * 0.92);
        painter.add(ink.mesh);
    }
}

/// A line of the greeting at (size, middle, baseline) on the 1140 x 702 page, in pieces that each
/// come in at its time: rising a little into place and fading in, warm white, a touch of gold at first.
#[allow(clippy::too_many_arguments)]
fn short_line(ink: &mut Ink, v: &View, pieces: &[Outline], x: [f32; 2], (fs, cx, base): (f32, f32, f32), from: impl IntoIterator<Item = f32>, t: f32, dim: f32) {
    let x0 = cx - (x[0] + x[1]) / 2.0 * fs;
    for (o, at) in pieces.iter().zip(from) {
        let q = t - at;
        if q <= 0.0 {
            continue;
        }
        let a = sm(q / 0.32) * dim;
        if a <= 0.0 {
            continue;
        }
        let up = 7.0 * (1.0 - sm(q / 0.42));
        let warm = 0.6 * (-q * 3.0).exp();
        ink.fill(o, |g| {
            let p = v.at(pos2(x0 + g[0] * fs, base + g[1] * fs + up));
            let c = mixc([255.0, 252.0, 246.0], [255.0, 224.0, 192.0], ((g[1] + 0.62) / 0.75).clamp(0.0, 1.0));
            (p, over(mixc(c, GOLD, warm), a))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The launcher's own sequence, start by start, with the date set: `splash_due`'s rule (the
    /// season, and the year in the marker) and `vista.rs` writing the marker as the surprise
    /// starts, so a skipped surprise counts as seen.
    #[test]
    fn surprise_once_then_short_until_the_season_ends() {
        let mut marker: Option<i32> = None;
        let mut start = |day: (i32, u32, u32), hour: u32| {
            let season = season_at(day, hour);
            let due = season.filter(|&y| marker != Some(y));
            let o = opening(due, season);
            if o == Opening::Surprise {
                marker = due;
            }
            o
        };
        assert_eq!(start((2026, 12, 30), 23), Opening::Everyday);
        assert_eq!(start((2026, 12, 31), 11), Opening::Everyday);
        assert_eq!(start((2026, 12, 31), 12), Opening::Surprise);
        assert_eq!(start((2026, 12, 31), 12), Opening::Short); // (it was skipped: still seen)
        assert_eq!(start((2026, 12, 31), 23), Opening::Short);
        assert_eq!(start((2027, 1, 1), 0), Opening::Short);
        assert_eq!(start((2027, 1, 1), 23), Opening::Short);
        assert_eq!(start((2027, 1, 2), 23), Opening::Short);
        assert_eq!(start((2027, 1, 3), 0), Opening::Everyday);
        // first start of the season on Jan 1: the surprise then
        let mut marker2: Option<i32> = None;
        let mut start2 = |day: (i32, u32, u32), hour: u32| {
            let season = season_at(day, hour);
            let due = season.filter(|&y| marker2 != Some(y));
            let o = opening(due, season);
            if o == Opening::Surprise {
                marker2 = due;
            }
            o
        };
        assert_eq!(start2((2027, 1, 1), 9), Opening::Surprise);
        assert_eq!(start2((2027, 1, 1), 10), Opening::Short);
        // a year on, the surprise again
        assert_eq!(start((2027, 12, 31), 12), Opening::Surprise);
        assert_eq!(start((2027, 12, 31), 13), Opening::Short);
    }

    #[test]
    fn the_greeting_fits_under_the_logo() {
        // the first line, in English, about as wide as the logo
        let w = (Greeting::ENGLISH.happy_x[1] - Greeting::ENGLISH.happy_x[0]) * 34.0;
        assert!(w > 100.0 && w < 700.0, "{w}");
    }
}
