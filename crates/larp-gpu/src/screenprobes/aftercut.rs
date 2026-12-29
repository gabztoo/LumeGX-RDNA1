//! `LARP_SWRT_SEEN_AGAIN=1`: for some seconds after a camera cut a piece of a room's surfaces whose light is clearly another than what it
//! kept takes it whole, at its first look since the cut and at no other. A piece keeps its light for two minutes out of view and takes a
//! quarter of what is new at each look, a turn of up to 16 frames apart: a wall that a cut brought back had the light of an earlier view, as
//! a dark or bright patch that went over seconds.
//!
//! - The cut is known in its own frame by the title's word (`cutword`), else by what the upscaler is told at the end of it, in the next
//!   (`traced_pass`): a look in the cut's own frame, still by a quarter, is then one from before it here.
//! - Each cut begins anew: in a quick run of them a piece takes its light whole once for each it is looked at after. A sign that stays up
//!   over some frames is one cut, that of its first ([`SAME`]).
//! - A cut nobody tells of, and a fast turn, go over in quarters as before. One told of where there was none costs a piece one look.
//! - Not by how long a piece was not looked at: probes stand on another pixel in every frame, and a far piece in full view can go without a
//!   look for longer than any cut lasts.
//!
//! The program is one of its own; without the switch the one before stays as it was, to the byte.
use super::*;

/// The program it stands in for (`title::CODE`), and it: without and with the near street's surfaces.
pub(super) const OF: usize = 7;
pub(super) static CODE: [&[u8]; 2] = [include_bytes!(concat!(env!("OUT_DIR"), "/cache_settle_title_cut.dxil")), include_bytes!(concat!(env!("OUT_DIR"), "/cache_settle_street_cut.dxil"))];
/// The slot of the second constants with the cut's frame (`cut_frame`, `g4_unused1`).
pub(super) const G4_CUT: u32 = 4;
/// How long after a cut a piece may still have its first look.
const LASTS: std::time::Duration = std::time::Duration::from_secs(4);

pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::swrttitle::on()
        && *ON.get_or_init(|| {
            let on = larp_core::switch::on_or("LARP_SWRT_SEEN_AGAIN", false);
            if on {
                tracing::info!("software rays: after a camera cut a surface whose light is clearly another takes it at its first look (LARP_SWRT_SEEN_AGAIN=0: in steps)");
            }
            on
        })
}

/// So many frames after a sign another is still the same cut. The sign can stay up: where the city is loaded the title gives it in three
/// frames in a row, 45 ms apart or, where the card stalls, 230, so it is frames that count and not time. The next longer distance between
/// two on file is over half a second, 25 frames and more. Four leave room for a frame or two that are not traced between them.
const SAME: u32 = 4;

/// Who told of a cut: the title's reset of the upscaler, a time without a trace, the light switched (the run's first trace too), the
/// title's own word before the frame's light, or a step of the sun.
#[derive(Clone, Copy, Debug)]
pub(super) enum By {
    Picture,
    Gap,
    Light,
    Title,
    Sun,
}
/// The last cut (its first frame, and when) and the last frame with its sign; how many there were, by who told of them first; and the most
/// frames one's sign was up.
pub(super) struct Cuts {
    last: Option<(u32, std::time::Instant)>,
    sign: u32,
    by: [u32; 5],
    longest: u32,
}
impl Cuts {
    pub(super) const NONE: Cuts = Cuts { last: None, sign: 0, by: [0; 5], longest: 0 };
    /// Whether it is a new one.
    pub(super) fn told(&mut self, frame: u32, now: std::time::Instant, by: By) -> bool {
        let new = self.last.is_none() || frame.wrapping_sub(self.sign) > SAME;
        if new {
            self.last = Some((frame, now));
            self.by[by as usize] += 1;
        }
        self.sign = frame;
        self.longest = self.longest.max(self.last.map_or(0, |l| frame.wrapping_sub(l.0) + 1));
        new
    }
    /// The last cut's first frame while it counts, else 0.
    pub(super) fn counts(&self, now: std::time::Instant) -> u32 {
        self.last.filter(|l| now.saturating_duration_since(l.1) < LASTS).map_or(0, |l| l.0)
    }
    fn said(&self) -> String {
        let [picture, gap, light, title, sun] = self.by;
        format!("Camera cuts since the start: {picture} by the picture, {gap} after a time without a trace, {light} as the light was switched, {title} by the title before its light, {sun} by a step of the sun; the sign was up for {} frames at most", self.longest)
    }
}
static CUTS: Mutex<Cuts> = Mutex::new(Cuts::NONE);
/// This frame's trace begins after a cut, with the title's word for the frame. (Counted without the switch too, for the log.)
pub(super) fn cut(by: By, word: Option<cutword::Frame>) {
    let frame = crate::frame::current();
    if CUTS.lock().unwrap_or_else(|e| e.into_inner()).told(frame as u32, std::time::Instant::now(), by) {
        static SAID: AtomicU64 = AtomicU64::new(0);
        if SAID.fetch_add(1, Relaxed) < 200 {
            tracing::info!(frame, ?by, turn = ?word.map(|w| w.turn), sun_step = ?word.map(|w| w.step), clock_set = cutword::hours(), "screen probes: a cut; nothing from before it lights the frame");
        }
    }
}
/// What the pieces' settling is told of it: its frame while it counts, else 0.
pub(super) fn frame() -> u32 {
    if on() { CUTS.lock().unwrap_or_else(|e| e.into_inner()).counts(std::time::Instant::now()) } else { 0 }
}
/// For the title light's line.
pub(super) fn said() -> String {
    format!("{}. {}", CUTS.lock().unwrap_or_else(|e| e.into_inner()).said(), cutword::said())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_counts_for_some_seconds() {
        let t = std::time::Instant::now();
        let after = |ms| t + std::time::Duration::from_millis(ms);
        let mut cuts = Cuts::NONE;
        assert_eq!(cuts.counts(t), 0);
        cuts.told(77, t, By::Picture);
        assert_eq!([0, 3900, 4000].map(|ms| cuts.counts(after(ms))), [77, 77, 0]);
    }
    /// A sign that stays up, or comes back within some frames, is one cut, by who told of it first; two further apart are two.
    #[test]
    fn a_sign_that_stays_up_is_one_cut() {
        let t = std::time::Instant::now();
        let after = |ms| t + std::time::Duration::from_millis(ms);
        let mut cuts = Cuts::NONE;
        cuts.told(10, t, By::Gap);
        for f in [11, 12, 12, 16, 20] {
            cuts.told(f, after(u64::from(f - 10) * 230), By::Picture);
            assert_eq!(cuts.counts(after(3900)), 10, "{f}");
        }
        assert_eq!((cuts.by, cuts.longest), ([0, 1, 0, 0, 0], 11));
        assert_eq!(cuts.counts(after(4000)), 0, "its seconds are from its first frame on");
        cuts.told(25, after(5000), By::Picture);
        assert_eq!((cuts.counts(after(5000)), cuts.by, cuts.longest), (25, [1, 1, 0, 0, 0], 11));
        assert!(cuts.said().contains("1 by the picture, 1 after a time without a trace, 0 as the light was switched, 0 by the title before its light, 0 by a step of the sun; the sign was up for 11 frames"));
    }
    #[test]
    fn its_program_stands_in_for_the_settling_alone() {
        assert!(!on() || std::env::var_os("LARP_SWRT_SEEN_AGAIN").is_some());
        assert!(CODE[0].is_empty() || CODE[0] != title::CODE[OF]);
        assert!([title::CODE[OF], CODE[0]].contains(&title::code(OF, false)));
    }
}
