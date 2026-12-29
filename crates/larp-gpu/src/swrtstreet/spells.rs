//! The spells by night in which the street about the camera has none of the rays' light, for the log: how long each was, how fast the camera,
//! and why. Told by the card's counts, a look each sixteen frames, and by every frame of the probes that had none.
use std::sync::Mutex;
use std::time::Instant;

/// Why the street has none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    Simple,
    NoRays,
    Speed,
    NotKnown,
}
impl Why {
    fn text(self) -> &'static str {
        match self {
            Why::Simple => "Simple lighting is drawn",
            Why::NoRays => "our rays do not run (no tree, or not whole about the camera)",
            Why::Speed => "the camera's speed",
            Why::NotKnown => "what came into view is not lit yet",
        }
    }
}
/// What a moment says of the street: nothing (by day, indoors, nothing near), lit, or not and why.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Says {
    Nothing,
    Lit,
    Dark(Why),
}
/// A spell under way.
#[derive(Clone, Copy, Debug)]
struct Dark {
    since: f64,
    /// Seconds of each reason, by [`Why`].
    by: [f64; 4],
    /// The speeds seen: their number, sum and most.
    speeds: [f32; 3],
    said: bool,
}
#[derive(Debug, Default)]
struct Spells {
    /// The last look's counts, when it was, and whether that was by night with a street near.
    last: Option<([u32; 2], f64, bool)>,
    dark: Option<Dark>,
    /// When the last word came, and since when it has been lit again or nothing.
    at: f64,
    over: Option<f64>,
    /// Seconds of a street with the light, and without; the spells that counted.
    sums: [f64; 2],
    spells: u32,
    /// Lines so far.
    told: u32,
}
/// The most lines of a run; the last says so.
const MOST: u32 = 40;
/// A shorter spell is none; and so long there must be light, or no street, until one is over.
const LEAST: f64 = 2.0;
const OVER: f64 = 1.0;
/// One this long is told before it ends: the run may end with it.
const LONG: f64 = 30.0;
/// Looks come more than once a second; without one for so long the rays do not run.
const SILENT: f64 = 1.5;
/// The probes near on a street at the least, in the sixteen frames of a look.
const NEAR: u32 = 16 * 40;
/// Below this speed, in metres a second, the speed takes nothing (`STREET_SLOW` in `swrt_cache.hlsli`).
const SLOW: f32 = 8.0;

impl Spells {
    fn looked(&mut self, now: f64, counts: [u32; 2], [speed, night]: [f32; 2], drives: bool) -> Option<String> {
        let last = self.last.map(|l| l.0);
        let [near, shown] = std::array::from_fn(|k| last.map_or(0, |l| counts[k].wrapping_sub(l[k])));
        let street = night > 0.5 && near >= NEAR;
        self.last = Some((counts, now, street));
        let says = if !street {
            Says::Nothing
        } else if shown >= near / 2 {
            Says::Lit
        } else if !drives && speed > SLOW {
            Says::Dark(Why::Speed)
        } else {
            Says::Dark(Why::NotKnown)
        };
        self.says(now, says, Some(speed))
    }
    /// A frame of the probes whose light is not the rays'.
    fn without(&mut self, now: f64, simple: bool) -> Option<String> {
        // (What the last look saw still stands: a street by night.)
        let (_, at, street) = self.last?;
        if !street || (!simple && now - at < SILENT) {
            return None;
        }
        self.says(now, Says::Dark(if simple { Why::Simple } else { Why::NoRays }), None)
    }
    /// The line, as long as there are not too many of them.
    fn told(&mut self, line: Option<String>) -> Option<String> {
        let line = line.filter(|_| self.told < MOST)?;
        self.told += 1;
        Some(if self.told == MOST { format!("{line}. No more of these lines in this run") } else { line })
    }
    fn says(&mut self, now: f64, says: Says, speed: Option<f32>) -> Option<String> {
        // (A gap is counted with what comes behind it.)
        let took = (now - std::mem::replace(&mut self.at, now)).clamp(0.0, 5.0);
        if let Says::Dark(why) = says {
            self.sums[1] += took;
            self.over = None;
            let d = self.dark.get_or_insert(Dark { since: now - took, by: [0.0; 4], speeds: [0.0; 3], said: false });
            d.by[why as usize] += took;
            if let Some(v) = speed {
                d.speeds = [d.speeds[0] + 1.0, d.speeds[1] + v, d.speeds[2].max(v)];
            }
            if !d.said && now - d.since >= LONG {
                d.said = true;
                return Some(format!("street by night: without the rays' light for {}; it goes on", d.line(now)));
            }
            return None;
        }
        if says == Says::Lit {
            self.sums[0] += took;
        }
        let over = *self.over.get_or_insert(now);
        if now - over < OVER {
            return None;
        }
        let d = self.dark.take()?;
        if over - d.since < LEAST {
            return None;
        }
        self.spells += 1;
        let end = if says == Says::Lit { "it is back" } else { "no street is near now, or it is day" };
        Some(format!(
            "street by night: was without the rays' light for {}; {end}. {} such spells so far, {:.0} s of a street with it and {:.0} s without",
            d.line(over),
            self.spells,
            self.sums[0],
            self.sums[1],
        ))
    }
}
impl Dark {
    fn line(&self, until: f64) -> String {
        let all = [Why::Simple, Why::NoRays, Why::Speed, Why::NotKnown];
        let why = all.into_iter().max_by(|a, b| self.by[*a as usize].total_cmp(&self.by[*b as usize])).unwrap_or(Why::NotKnown);
        let speed = if self.speeds[0] > 0.0 { format!("the camera at {:.0} m/s, at most {:.0}", self.speeds[1] / self.speeds[0], self.speeds[2]) } else { "the camera's speed not known".to_owned() };
        format!("{:.0} s, {speed}, mostly for this: {}", until - self.since, why.text())
    }
}

static SPELLS: Mutex<Option<(Instant, Spells)>> = Mutex::new(None);
fn with(f: impl FnOnce(&mut Spells, f64) -> Option<String>) {
    if !super::on() {
        return;
    }
    let line = {
        let mut all = SPELLS.lock().unwrap_or_else(|e| e.into_inner());
        let (began, s) = all.get_or_insert_with(|| (Instant::now(), Spells::default()));
        let line = f(s, began.elapsed().as_secs_f64());
        s.told(line)
    };
    if let Some(line) = line {
        tracing::info!("{line}");
    }
}
/// The card's counts: probes near on the street and those of them that show the light, both only growing; the speed and the night's share.
pub(crate) fn seen(counts: [u32; 2], now: [f32; 2]) {
    with(|s, at| s.looked(at, counts, now, super::drives() != 0));
}
/// A frame of the probes from the main view: whether the title lit our hits in it, and whether the simple light is drawn.
pub(crate) fn frame(titles: bool, simple: bool) {
    if !titles {
        with(|s, at| s.without(at, simple));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A drive: `(seconds, near, shown of ten, speed, night)`; None for near: no look, the rays do not run.
    fn lines(parts: &[(f64, Option<u32>, u32, f32, f32)], simple: bool) -> Vec<String> {
        let (mut s, mut t, mut c, mut out) = (Spells::default(), 0.0, [0u32; 2], Vec::new());
        for &(long, near, shown, speed, night) in parts {
            let end = t + long;
            while t < end {
                t += 0.25;
                out.extend(match near {
                    Some(n) => {
                        c = [c[0].wrapping_add(n), c[1].wrapping_add(n / 10 * shown)];
                        s.looked(t, c, [speed, night], false)
                    }
                    None => s.without(t, simple),
                });
            }
        }
        out
    }

    #[test]
    fn a_run_has_no_more_than_so_many_lines() {
        let mut s = Spells::default();
        let said: Vec<String> = (0..500).filter_map(|k| s.told((k % 2 == 0).then(|| "a spell".to_owned()))).collect();
        assert_eq!((said.len(), said[38].as_str()), (MOST as usize, "a spell"));
        assert!(said[39].ends_with("No more of these lines in this run"));
    }

    /// The passes behind the title's light find its means bound again, a small buffer of the title's: none of theirs may write to it, and
    /// `keep`, which runs them, binds nothing else there.
    #[test]
    fn what_comes_behind_the_titles_light_leaves_its_means() {
        let of = |text: &'static str, from: &str, to: &str| text.split_once(from).and_then(|t| t.1.split_once(to)).expect("the text").0;
        let lit = of(include_str!("../screenprobes/title.rs"), "pub(super) fn light_rays(", "\n}");
        assert!(lit.trim_end().trim_end_matches("shaded").trim_end().ends_with("SetComputeRootUnorderedAccessView(P_MEANS, f.means) };"));
        assert!(!of(include_str!("../screenprobes/rays.rs"), "fn keep(list: &HostList", "\n}").contains("P_MEANS"));
        for text in [include_str!("../swrt_cache.hlsli"), include_str!("../swrt_figure.hlsli")] {
            for name in ["means.", "hits."] {
                for (k, _) in text.match_indices(name) {
                    let call = &text[k + name.len()..];
                    let alone = !text[..k].ends_with(|c: char| c.is_alphanumeric() || c == '_');
                    assert!(!alone || !(call.starts_with("Store") || call.starts_with("Interlocked")), "{}", &call[..60]);
                }
            }
        }
    }

    #[test]
    fn each_spell_is_told_once_with_its_length_speed_and_cause() {
        let near = Some(8_000);
        let got = lines(&[(10.0, near, 9, 6.0, 1.0), (12.0, near, 0, 20.0, 1.0), (10.0, near, 9, 6.0, 1.0)], false);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0].starts_with("street by night: was without the rays' light for 12 s, the camera at 20 m/s, at most 20, mostly for this: the camera's speed; it is back. 1 such"), "{got:?}");
        // A long one is told while it lasts, and when it ends.
        let got = lines(&[(10.0, near, 9, 6.0, 1.0), (100.0, near, 0, 25.0, 1.0), (10.0, Some(0), 0, 0.0, 1.0)], false);
        assert!(got.len() == 2 && got[0].contains("for 30 s") && got[0].ends_with("it goes on") && got[1].contains("for 100 s") && got[1].contains("no street is near"), "{got:?}");
        // A moment is none, nor are the day, a room, and the start of a run without a look.
        assert!(lines(&[(5.0, near, 9, 6.0, 1.0), (1.0, near, 0, 20.0, 1.0), (5.0, near, 9, 6.0, 1.0)], false).is_empty());
        assert!(lines(&[(50.0, near, 0, 20.0, 0.0), (50.0, Some(100), 0, 20.0, 1.0)], false).is_empty());
        assert!(lines(&[(50.0, None, 0, 0.0, 1.0)], true).is_empty());
    }

    #[test]
    fn the_simple_light_and_rays_away_are_told_apart() {
        let near = Some(8_000);
        for (simple, why) in [(true, "Simple lighting is drawn"), (false, "our rays do not run")] {
            let got = lines(&[(10.0, near, 9, 6.0, 1.0), (8.0, None, 0, 0.0, 1.0), (5.0, near, 9, 6.0, 1.0)], simple);
            assert!(got.len() == 1 && got[0].contains(why), "{got:?}");
        }
        let got = lines(&[(10.0, near, 9, 6.0, 1.0), (8.0, near, 1, 6.0, 1.0), (5.0, near, 9, 6.0, 1.0)], false);
        assert!(got.len() == 1 && got[0].contains("not lit yet"), "{got:?}");
    }
}
