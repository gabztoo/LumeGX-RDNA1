// New Year's on Home, in every theme (part of `ui`): when it is on, that it stands at night with fireworks until
// the player moves the time, and how the fireworks go with the dark. What is drawn is in `lumegx_hero::new_year`.

/// On New Year's every theme stands at night, and time does not move. A player can move it all the same: the
/// slider, the small pictures and the clock's switch do what they always do. After this many minutes without
/// another change it is night again. `None`: not before the launcher's next start.
/// (The note over the themes says so, in `eve_note`: a change here is a change there.)
const EVE_BACK: Option<f32> = None;

thread_local! {
    /// The year greeted when it was last looked.
    static EVE_YEAR: std::cell::Cell<Option<i32>> = const { std::cell::Cell::new(None) };
}

/// The place the fireworks go off over, in each theme.
fn eve_place(theme: sky::Theme) -> new_year::Place {
    match theme {
        sky::Theme::Original => new_year::Place::Coast,
        sky::Theme::CyberNoir => new_year::Place::CyberNoir,
        sky::Theme::Icy => new_year::Place::Icy,
    }
}
/// How much of a show the sky is dark enough for at a place in the day, 0 to 1: the first few once the sun is
/// gone and they can be seen, which is earlier where the theme's sky is darker; all of it at night; fewer after
/// midnight, and none from the first light on.
fn eve_show(theme: sky::Theme, u: f32) -> f32 {
    let first = match theme {
        sky::Theme::Original => [(6.2, 0.), (7., 0.25), (8., 0.6)],
        sky::Theme::CyberNoir => [(5.4, 0.), (6., 0.2), (8., 0.7)],
        sky::Theme::Icy => [(5.6, 0.), (6.2, 0.2), (8., 0.65)],
    };
    let late = [(9., 0.9), (9.6, 1.), (10.6, 1.), (sky::LAST, 0.85), (sky::FIRST, 0.4), (12.7, 0.)];
    let mut was = (0., 0.);
    for at in first.into_iter().chain(late) {
        if u < at.0 {
            return was.1 + (at.1 - was.1) * (u - was.0) / (at.0 - was.0);
        }
        was = at;
    }
    0.
}
/// How much of the Original is its New Year's night painting, which stands at night and nowhere else: 0 to 1.
fn eve_painting(theme: sky::Theme, u: f32) -> f32 {
    let x = ((0.5 - (u - sky::NIGHT).abs()) / 0.35).clamp(0., 1.);
    if theme == sky::Theme::Original { x * x * (3. - 2. * x) } else { 0. }
}

impl Sky {
    /// New Year's holds it at night: nothing was moved, or not lately.
    fn eve_holds(&self) -> bool {
        self.eve && self.eve_moved.is_none()
    }
    /// Looks at the date, a few times a minute, and at how long ago the player moved the time. So it begins and
    /// ends while the launcher is open, too.
    fn look_at_eve(&mut self, ctx: &egui::Context, now: f64) {
        if self.eve_seen.is_none_or(|t| now - t >= 10.) {
            let year = new_year::greeting_year();
            if EVE_YEAR.replace(year) != year {
                NEW_YEAR.with_borrow_mut(|n| *n = None);
                self.eve_car = None;
            }
            (self.eve, self.eve_seen) = (year.is_some(), Some(now));
        }
        if !self.eve {
            self.eve_moved = None;
            return;
        }
        // (To see its end with nobody at the PC.)
        ctx.request_repaint_after(std::time::Duration::from_secs(30));
        if let (Some((at, _)), Some(minutes)) = (self.eve_moved, EVE_BACK)
            && now - at >= f64::from(minutes) * 60.
        {
            self.eve_moved = None;
        }
    }
}

impl App {
    /// Whether the PC's clock is followed. Not while New Year's holds the night: what the player had is kept, and
    /// is back when it is over.
    fn clock_on(&self) -> bool {
        self.s.on("sky_clock") && !self.sky.eve_holds()
    }
    /// The player moved the time.
    fn eve_moves(&mut self) {
        let first = self.sky.eve_moved.map_or(self.quick.past.len(), |(_, first)| first);
        self.sky.eve_moved = self.sky.eve.then_some((self.quick.now, first));
    }
    /// A change of the time was taken back: were it the first on New Year's, it is night again.
    fn eve_undone(&mut self, id: &str) {
        if id == "sky" && self.sky.eve_moved.is_some_and(|(_, first)| self.quick.past.len() <= first) {
            self.sky.eve_moved = None;
        }
    }
    /// Home's picture, and round New Year the fireworks over whichever theme it is, for as long as its sky is dark
    /// enough. At night the Original has a painting of its own for them, which comes in over the other one: true
    /// where that is what shows. None were there no picture at all.
    fn eve_coast(&mut self, ui: &egui::Ui, r: Rect, framing: lumegx_hero::Framing, scrims: lumegx_hero::Scrims, live: bool) -> Option<bool> {
        // (The theme of the picture that shows: one looked at before it is chosen, or the one before, while the
        // chosen one's is awaited.)
        let (theme, u, ctx, eve) = (self.sky.drawn.unwrap_or(sky::theme()), self.sky.u, ui.ctx(), self.sky.eve);
        let over = if eve { eve_painting(theme, u) } else { 0. };
        // The night painting hid the scene that was just taken away: it is the painting that fades out, not that.
        let was = std::mem::replace(&mut self.sky.eve_over, over);
        if was > 0. && self.sky.old.as_ref().is_some_and(|(_, at, _)| *at == ctx.input(|i| i.time)) {
            self.sky.eve_leaves = self.sky.old.take().filter(|_| over < was).map(|(_, at, secs)| (at, secs, was));
        }
        let leaves = self.sky.eve_leaves.map_or(0., |(at, secs, was)| was * (1. - blend(since(ctx, at, secs))));
        if leaves <= 0. {
            self.sky.eve_leaves = None;
        }
        if over < 1. {
            if live {
                self.sky.home_live = Some(ctx.cumulative_frame_nr());
                // Asked for the first time, or again (the window is back in front): they go on with the next picture,
                // which nothing else may ask for while the pointer lies still. Once: from then on they ask themselves.
                if self.sky.can_play && !self.sky.plays {
                    ctx.request_repaint();
                }
            }
            if !self.day(ui, r, framing, scrims) {
                return None;
            }
            let much = eve_show(theme, u) * (1. - over);
            if eve && much > 0. && let Some((_, whole)) = self.hero.as_ref().and_then(|h| h.as_ref()?.picture(r)) {
                with_new_year(|n| n.paint_over(ui, r, whole, eve_place(theme), much, live && system::animations()));
            }
        }
        let mut night = false;
        let seen = over.max(leaves);
        if seen > 0. {
            self.paint_eve(ctx, scrims);
            let mut veil = egui::Ui::new(ctx.clone(), ui.scope_id().with("eve"), egui::UiBuilder::new().layer_id(ui.layer_id()).max_rect(r));
            veil.set_clip_rect(ui.clip_rect());
            veil.set_opacity(seen);
            night = with_new_year(|n| n.paint_home(&veil, r, framing, scrims, live)) == Some(true);
            if over >= 1. && !night && !self.day(ui, r, framing, scrims) {
                return None;
            }
        }
        Some(night && over >= 0.5)
    }
}

#[cfg(test)]
mod eve_tests {
    use super::*;

    #[test]
    fn the_fireworks_come_with_the_dark() {
        for theme in sky::Theme::ALL {
            // None by day, on the sunset itself, or once it gets light.
            for u in [0., 1., 2., 3., 4., 5., 13., 14., 15., 15.9] {
                assert_eq!(eve_show(theme, u), 0., "{theme:?} {u}");
            }
            assert_eq!(eve_show(theme, sky::NIGHT), 1.);
            assert!(eve_show(theme, 7.) > 0. && eve_show(theme, 7.) < eve_show(theme, 8.) && eve_show(theme, 8.) < eve_show(theme, 9.));
            assert!(eve_show(theme, sky::FIRST) < eve_show(theme, sky::LAST));
            // And never by a leap.
            let all: Vec<f32> = (0..1600).map(|i| eve_show(theme, i as f32 / 100.)).collect();
            assert!(all.windows(2).all(|w| (w[1] - w[0]).abs() < 0.01), "{theme:?}");
        }
        assert_eq!((eve_painting(sky::Theme::Original, 10.), eve_painting(sky::Theme::Original, 9.5), eve_painting(sky::Theme::Icy, 10.)), (1., 0., 0.));
    }
}
