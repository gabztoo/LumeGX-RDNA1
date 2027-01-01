// The settings pages. The original LumeGX settings, actions and dialogs are reused.
fn fit(
    p: &egui::Painter,
    rect: Rect,
    anchor: Align2,
    label: &str,
    mut font: FontId,
    color: Color32,
) {
    let dims = p
        .layout_no_wrap(label.to_string(), font.clone(), color)
        .size();
    if dims.x > rect.width() {
        font.size = (font.size * rect.width() / dims.x - 0.25).max(10.);
    }
    let pt = if anchor == Align2::RIGHT_CENTER {
        rect.right_center()
    } else if anchor == Align2::LEFT_CENTER {
        rect.left_center()
    } else {
        rect.center()
    };
    // (Cut at its sides, and there not to the pixel: the letters of some languages reach further up or down than a
    // row is high, and a Greek capital's accent stands before it.)
    p.with_clip_rect(rect.expand2(vec2(4., 6.))).text(pt, anchor, label, font, color);
}
fn slot(ui: &mut egui::Ui, h: f32) -> Rect {
    let w = ui.available_width();
    ui.allocate_exact_size(vec2(w, h), Sense::hover()).0
}
fn cell(r: Rect, i: usize, n: usize) -> Rect {
    let step = (r.width() + 12.) / n as f32;
    area(r.left() + i as f32 * step, r.top(), step - 12., r.height())
}
fn panel(p: &egui::Painter, r: Rect, tone: Color32, sel: bool, hover: bool) {
    // The hover look fades in and out (keyed by the card's place: the same card next frame).
    let key = egui::Id::unique(("panel_fade", r.min.x as i32, r.min.y as i32, r.max.x as i32, r.max.y as i32));
    let h = p.ctx().animate_bool_with_time(key, hover && !scrolled_lately(p.ctx()), 0.2);
    ground(p, r, 11., c::CARD());
    if h > 0. {
        p.rect_filled(r, 11., c::FIELD().gamma_multiply(0.5 * h));
    }
    if sel {
        p.rect_filled(r, 11., tone.gamma_multiply(0.13));
    }
    p.rect_stroke(
        r,
        11.,
        Stroke::new(
            if sel { 1.6 } else { 1. },
            if sel {
                tone
            } else {
                c::CARD_LINE().lerp_to_gamma(tone.gamma_multiply(0.8), h)
            },
        ),
        StrokeKind::Inside,
    );
    if sel {
        let at = r.right_top() + vec2(-17., 17.);
        p.circle_filled(at, 8., tone);
        p.add(egui::Shape::line(
            vec![at + vec2(-3.8, 0.), at + vec2(-1., 2.8), at + vec2(4., -3.)],
            Stroke::new(1.7, c::BASE()),
        ));
    }
}
#[cfg(test)]
mod small_card_advice {
    use super::*;

    /// What takes a small card's memory is told of beside its choices, on such a card alone, and nothing is changed.
    #[test]
    fn it_is_shown_only_on_a_card_known_to_be_small() {
        let dir = std::env::temp_dir().join(format!("larp-small-card-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = egui::Context::default();
        fonts(&ctx);
        style(&ctx);
        let mut app = App::new(Root::at(&dir), Some("en".into()), None);
        app.hw_rx = None;
        let card = |vram_gb| Hardware { gpu: "AMD Radeon RX 5600 XT".into(), vram_gb, screen_w: 1920, screen_h: 1080, ram_gb: 16., cpu_name: None, card_asked: true, card_refused: false, refused: Vec::new(), too_old: None, driver: None };
        app.s.set("frame_generation", "mvfg 2x");
        app.s.set("upscaler", "fsr native");
        for (hw, told) in [(Some(card(6.)), true), (Some(card(4.)), true), (Some(card(8.)), false), (Some(card(0.)), false), (None, false)] {
            app.hw = hw;
            let mut texts = Vec::new();
            for _ in 0..3 {
                let input = egui::RawInput { screen_rect: Some(area(0., 0., 1200., 4000.)), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| app.page_quality(ui));
                out.textures_delta.clear();
                texts = out.shapes.into_iter().filter_map(|s| if let egui::Shape::Text(t) = s.shape { Some(t.galley.text().to_owned()) } else { None }).collect();
            }
            for key in ["small_card_upscaler", "small_card_framegen"] {
                assert_eq!(texts.iter().any(|t| t == app.t(key)), told, "{key}, {:?} GB", app.hw.as_ref().map(|h| h.vram_gb));
            }
            assert_eq!((app.s.get("frame_generation"), app.s.get("upscaler")), ("mvfg 2x", "fsr native"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// In every language's own table, not only in English behind it.
    #[test]
    fn it_is_there_in_every_language() {
        for key in ["small_card_upscaler", "small_card_framegen"] {
            let all: std::collections::HashSet<_> = Lang::FIRST.iter().map(|&l| text(l, key)).collect();
            assert_eq!(all.len(), Lang::FIRST.len(), "{key}");
            assert!(!all.contains(key));
        }
    }
}

#[cfg(test)]
mod rebar_check {
    use super::*;

    /// Game has a row for it only where there is something to do about it; the button is Developer Mode's alone.
    #[test]
    fn it_is_told_on_game_with_what_to_do() {
        use system::Rebar;
        let dir = std::env::temp_dir().join(format!("larp-rebar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = egui::Context::default();
        fonts(&ctx);
        style(&ctx);
        let mut app = App::new(Root::at(&dir), Some("en".into()), None);
        (app.hw, app.hw_rx) = (None, None);
        let states = [Rebar::On, Rebar::Unchecked, Rebar::Off, Rebar::DeveloperMode, Rebar::Bios, Rebar::Rx5000, Rebar::OldCard, Rebar::OtherDll("dxgi.dll".into())];
        for told in states.into_iter().map(Some).chain([None]) {
            app.rebar = Some((told.clone(), format!("{}\n", app.s.get("extra"))));
            let mut texts = Vec::new();
            for _ in 0..3 {
                let input = egui::RawInput { screen_rect: Some(area(0., 0., 1200., 4000.)), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    app.rebar_row(ui);
                });
                out.textures_delta.clear();
                texts = out.shapes.into_iter().filter_map(|s| if let egui::Shape::Text(t) = s.shape { Some(t.galley.text().to_owned()) } else { None }).collect();
            }
            let shown = |t: &str| texts.iter().any(|x| x == t);
            let advice = told.as_ref().and_then(|t| t.advice(Lang::En));
            assert_eq!(shown(app.t("st_rebar")), advice.is_some(), "{told:?}");
            assert_eq!(app.applies("rebar"), advice.is_some(), "found by the search where it is there: {told:?}");
            assert_eq!(shown(app.t("b_open")), told == Some(Rebar::DeveloperMode), "{told:?}");
            if let Some(advice) = advice {
                assert!(shown(&advice), "{told:?}");
            }
            assert_eq!(app.rebar.as_ref().map(|(t, _)| t), Some(&told), "not looked at again");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod cache_line {
    use super::*;
    use crate::cachesize::Size;

    const GB: u64 = 1 << 30;

    fn texts(ctx: &egui::Context, app: &mut App, click: Option<Pos2>) -> Vec<(String, Pos2)> {
        let events = click.map_or(vec![], |pos| {
            let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            vec![egui::Event::PointerMoved(pos), button(true), button(false)]
        });
        let input = egui::RawInput { screen_rect: Some(area(0., 0., 1200., 4000.)), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            app.look_at_cache(ui.ctx());
            app.kit_setting(ui, "cache");
        });
        out.textures_delta.clear();
        out.shapes.into_iter().filter_map(|s| if let egui::Shape::Text(t) = s.shape { Some((t.galley.text().to_owned(), t.pos)) } else { None }).collect()
    }

    /// The row says how large the cache is, and of a large one what is old, and its button asks: the old ones
    /// first, all of them only by its own question. No look runs in the window's own thread.
    #[test]
    fn a_large_cache_is_told_of_with_a_question_and_nothing_goes_by_itself() {
        let dir = std::env::temp_dir().join(format!("larp-cache-line-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = egui::Context::default();
        fonts(&ctx);
        style(&ctx);
        let mut app = App::new(Root::at(&dir), Some("en".into()), None);
        (app.hw, app.hw_rx) = (None, None);
        app.root.layer = Some(paths::Layer { exe: dir.join("larp.exe"), bin: dir.clone(), replace: None, home: dir.clone() });
        for (size, line, old) in [
            (Size { all: 3 * GB, old: GB }, "about 3.0 GB", true),
            (Size { all: 9 * GB, old: 0 }, "It has become large: about 9.0 GB.", false),
            (Size { all: 5 * GB, old: 3 * GB }, "It has become large: about 5.0 GB, of which about 3.0 GB are no longer needed.", true),
        ] {
            app.dialogs.clear();
            app.cache = Some(services::CacheLook { filled: true, size: Some(size), free: None });
            texts(&ctx, &mut app, None);
            let shown = texts(&ctx, &mut app, None);
            assert_eq!(shown.iter().filter(|(t, _)| t.contains("GB")).map(|(t, _)| t.as_str()).collect::<Vec<_>>(), [line]);
            assert!(app.cache_rx.is_none(), "known: not looked at again");
            let button = shown.iter().find(|(t, _)| t == app.t("b_clear").trim_end_matches('.')).unwrap().1;
            texts(&ctx, &mut app, Some(button + vec2(4., 4.)));
            assert_eq!(app.dialogs.len(), 1, "the button asks");
            assert!(app.task.is_none(), "and nothing goes before the answer");
            app.dialogs.clear();
            app.ask_clear();
            let d = app.dialogs.pop_front().unwrap();
            if paths::game_running() {
                continue;
            }
            assert_eq!(matches!(d.yes, Then::ClearOld), old);
            assert_eq!(matches!(d.three, Some((_, Then::AskClear))), old);
            assert_eq!(matches!(d.yes, Then::ClearCache), !old);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_look_goes_on_beside_a_game() {
        let dir = std::env::temp_dir().join(format!("larp-cache-game-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = egui::Context::default();
        let mut app = App::new(Root::at(&dir), Some("en".into()), None);
        app.root.layer = Some(paths::Layer { exe: dir.join("larp.exe"), bin: dir.clone(), replace: None, home: dir.clone() });
        let stopped = |app: &App| app.cache_stop.load(std::sync::atomic::Ordering::Relaxed);
        // One found running, and one just started from here.
        for own in [false, true] {
            app.forget_cache();
            (app.game_was_running, app.game_rx) = (false, None);
            app.look_at_cache(&ctx);
            assert!(app.cache_rx.is_some() && !stopped(&app), "no game: looked at");
            let (_game, rx) = channel();
            if own { app.game_rx = Some(rx) } else { app.game_was_running = true }
            app.look_at_cache(&ctx);
            assert!(app.cache_rx.is_none() && stopped(&app), "ended with the game's start");
            app.look_at_cache(&ctx);
            assert!(app.cache_rx.is_none(), "and none begun beside it");
        }
        // What was known stays shown while it runs.
        app.cache = Some(services::CacheLook { filled: true, size: None, free: None });
        app.end_cache_look();
        app.look_at_cache(&ctx);
        assert!(app.cache.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn its_words_are_in_every_language() {
        for key in ["b_clear_all", "b_clear_old", "b_clear_stop", "cache_size", "cache_size_old", "m_clear_old", "m_clear_old_done"] {
            let all: std::collections::HashSet<_> = Lang::ALL.iter().map(|&l| text(l, key)).collect();
            // (The two Chinese may share a word, and German and Spanish a number's.)
            assert!(all.len() >= 8 && !all.contains(key), "{key}: {all:?}");
        }
    }
}

#[cfg(test)]
mod rate_slider {
    use super::*;

    /// How low the track of a row at 20 stands: under its name and a one line note.
    const Y: f32 = 20. + 93.6 - 27.5;

    /// The mouse on MVFG's rate: a button takes its target, the track the multiplier under it, dragged too.
    #[test]
    fn mvfgs_rate_is_set_by_its_buttons_and_its_track() {
        let dir = std::env::temp_dir().join(format!("larp-rate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(Root::at(&dir), Some("en".into()), None);
        let ctx = egui::Context::default();
        fonts(&ctx);
        app.s.set("frame_generation", "off");
        let mut time = 0.;
        let mut frame = |app: &mut App, events: Vec<egui::Event>| {
            time += 0.05;
            let input = egui::RawInput { time: Some(time), screen_rect: Some(area(0., 0., 800., 200.)), events, ..Default::default() };
            ctx.run_ui(input, |ui| { ui.scope_builder(egui::UiBuilder::new().max_rect(area(20., 20., 708., 100.)), |ui| app.rate_slider(ui)); }).textures_delta.clear();
        };
        let button = |x: f32, pressed| egui::Event::PointerButton { pos: pos2(x, Y), button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let moved = |x: f32| egui::Event::PointerMoved(pos2(x, Y));
        frame(&mut app, vec![]);
        assert_eq!(app.s.get("frame_generation"), "off", "drawn, not changed");
        // "Auto 30", the first button: from 74 on, 62 wide.
        frame(&mut app, vec![moved(105.)]);
        frame(&mut app, vec![button(105., true)]);
        frame(&mut app, vec![button(105., false)]);
        assert_eq!(app.s.get("frame_generation"), "mvfg auto 30");
        // The track: held at its start, dragged past its end.
        // (From 294 to 702.)
        frame(&mut app, vec![moved(296.)]);
        frame(&mut app, vec![button(296., true)]);
        frame(&mut app, vec![moved(323.)]);
        assert_eq!(app.s.get("frame_generation"), "mvfg 1.3x");
        frame(&mut app, vec![moved(790.)]);
        assert_eq!(app.s.get("frame_generation"), "mvfg 4x");
        frame(&mut app, vec![button(790., false)]);
        frame(&mut app, vec![moved(500.)]);
        assert_eq!(app.s.get("frame_generation"), "mvfg 4x", "let go");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The real frame cap by the mouse and by the arrow keys: every rate, and off at the start.
    #[test]
    fn the_real_frame_cap_takes_every_rate() {
        let dir = std::env::temp_dir().join(format!("larp-realcap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(Root::at(&dir), Some("en".into()), None);
        let ctx = egui::Context::default();
        fonts(&ctx);
        let mut time = 0.;
        let mut frame = |app: &mut App, events: Vec<egui::Event>| {
            time += 0.05;
            let input = egui::RawInput { time: Some(time), screen_rect: Some(area(0., 0., 800., 200.)), events, ..Default::default() };
            ctx.run_ui(input, |ui| { ui.scope_builder(egui::UiBuilder::new().max_rect(area(20., 20., 708., 100.)), |ui| app.cap_slider(ui)); }).textures_delta.clear();
        };
        let button = |x: f32, pressed| egui::Event::PointerButton { pos: pos2(x, Y), button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let moved = |x: f32| egui::Event::PointerMoved(pos2(x, Y));
        // (A held key comes as presses that repeat.)
        let key = |key, repeat| egui::Event::Key { key, physical_key: None, pressed: true, repeat, modifiers: Default::default() };
        frame(&mut app, vec![]);
        assert_eq!(app.s.get("real_frame_cap"), "off", "drawn, not changed");
        // The track: from 74 to 702. Held at its start, dragged past its end and back.
        frame(&mut app, vec![moved(76.)]);
        frame(&mut app, vec![button(76., true)]);
        frame(&mut app, vec![moved(790.)]);
        assert_eq!(app.s.get("real_frame_cap"), "60");
        frame(&mut app, vec![moved(60.)]);
        assert_eq!(app.s.get("real_frame_cap"), "off");
        frame(&mut app, vec![button(60., false)]);
        frame(&mut app, vec![]);
        for want in play::REAL_CAPS {
            frame(&mut app, vec![key(egui::Key::ArrowRight, want > 15)]);
            assert_eq!(app.s.get("real_frame_cap"), want.to_string());
        }
        frame(&mut app, vec![key(egui::Key::ArrowRight, true)]);
        assert_eq!(app.s.get("real_frame_cap"), "60", "its end");
        for want in play::REAL_CAPS.rev().skip(1) {
            frame(&mut app, vec![key(egui::Key::ArrowLeft, true)]);
            assert_eq!(app.s.get("real_frame_cap"), want.to_string());
        }
        frame(&mut app, vec![key(egui::Key::ArrowLeft, true)]);
        frame(&mut app, vec![key(egui::Key::ArrowLeft, true)]);
        assert_eq!(app.s.get("real_frame_cap"), "off");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The render size's slider and the upscaler's list are one value: a mode's percentage is the mode by its name, the
    /// upscaler stays, and with the game's own anti-aliasing there is no slider.
    #[test]
    fn the_render_size_is_the_upscalers_mode_or_its_own() {
        let dir = std::env::temp_dir().join(format!("larp-rendersize-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(Root::at(&dir), Some("en".into()), None);
        let ctx = egui::Context::default();
        fonts(&ctx);
        let mut time = 0.;
        let mut frame = |app: &mut App, events: Vec<egui::Event>| {
            time += 0.05;
            let input = egui::RawInput { time: Some(time), screen_rect: Some(area(0., 0., 800., 200.)), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.size_slider(ui));
            out.textures_delta.clear();
            out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some((t.galley.text().to_owned(), t.visual_bounding_rect())) } else { None }).collect::<Vec<_>>()
        };
        app.s.set("upscaler", "game taa");
        assert!(frame(&mut app, vec![]).is_empty());
        app.s.set("upscaler", "xess quality");
        let seen = frame(&mut app, vec![]);
        assert_eq!(app.s.get("upscaler"), "xess quality", "drawn, not changed");
        assert!(seen.iter().any(|(t, _)| t == "67%") && seen.iter().any(|(t, _)| t.ends_with(" \u{b7}  67%") && t.contains(" \u{d7} ")), "its mark, and its value with what is drawn: {seen:?}");
        // Pressed on a mark: the mode of that name.
        let mark = seen.iter().find(|(t, _)| t == "58%").unwrap().1.center() - vec2(0., 17.);
        frame(&mut app, vec![egui::Event::PointerMoved(mark)]);
        for pressed in [true, false] {
            frame(&mut app, vec![egui::Event::PointerButton { pos: mark, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]);
        }
        frame(&mut app, vec![]);
        assert_eq!(app.s.get("upscaler"), "xess balanced");
        // And tuned from there by the arrows, through every size to both ends.
        let key = |key| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        for n in 59..=100 {
            frame(&mut app, vec![key(egui::Key::ArrowRight)]);
            assert_eq!(app.s.get("upscaler"), format!("xess {}", crate::profiles::mode_at(n)));
        }
        for n in (33..100).rev().chain([33]) {
            frame(&mut app, vec![key(egui::Key::ArrowLeft)]);
            assert_eq!(app.s.get("upscaler"), format!("xess {}", crate::profiles::mode_at(n)));
        }
        for key in ["render_size", "render_size_note"] {
            let all: std::collections::HashSet<_> = Lang::FIRST.iter().map(|&l| text(l, key)).collect();
            assert_eq!(all.len(), Lang::FIRST.len(), "{key}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
impl App {
    /// The one accent of every settings page.
    fn color(&self) -> Color32 {
        c::CORAL()
    }
    /// MVFG's rate: the frame rates to reach as buttons, and every multiplier from 1.1x to 4x on a track.
    fn rate_slider(&mut self, ui: &mut egui::Ui) {
        // (Empty with frame generation off: then the first press here turns it on.)
        let mut rate = self.s.get("frame_generation").strip_prefix("mvfg ").unwrap_or_default().to_owned();
        let shown = if rate.is_empty() { self.t("v_off_f").to_owned() } else { rate.replace('x', "\u{d7}").replace("auto", "Auto") };
        let row = KitRow { id: "fg_rate", glyph: "\u{e9e9}", name: self.t("fg_rate"), note: self.short_note("fg_rate"), value: &shown, ctl: Ctl::Track, pin: Some("fg_rate"), ..KitRow::default() };
        let bar = self.kit_row(ui, row).track;
        // (Beside the buttons.)
        let track = Rect::from_min_max(pos2(bar.left() + 68. * play::FG_TARGETS.len() as f32 + 16., bar.top()), pos2(bar.right() - 8., bar.bottom()));
        self.rate_controls(ui, "row", bar.left_center(), track, &mut rate);
        let choice = format!("mvfg {rate}");
        if !rate.is_empty() && choice != self.s.get("frame_generation") {
            self.s.set("frame_generation", &choice);
        }
    }
    /// The buttons from `at` on and the track of MVFG's `rate`, which they change. `id`: whose they are.
    fn rate_controls(&self, ui: &egui::Ui, id: &str, at: Pos2, track: Rect, rate: &mut String) {
        let (p, tone) = (ui.painter(), self.color());
        let mut left = at.x;
        for fps in play::FG_TARGETS {
            let chip = area(left, at.y - 13., 62., 26.);
            left = chip.right() + 6.;
            let res = hit(ui, chip, ("fg_target", id, fps));
            let to = format!("auto {fps}");
            if res.clicked() {
                rate.clone_from(&to);
            }
            let on = *rate == to;
            p.rect_filled(chip, 13., if on { tone } else { c::FIELD().lerp_to_gamma(tone, 0.25 * ease_hover(&res)) });
            fit(p, chip.shrink2(vec2(6., 0.)), Align2::CENTER_CENTER, &format!("Auto {fps}"), face("semibold", 12.), if on { c::BASE() } else { c::INK() });
        }
        let (first, last) = (*play::FG_TENTHS.start(), *play::FG_TENTHS.end());
        let times = play::fg_tenths(rate);
        // With a target the track waits, its knob at its start.
        if let Some(to) = kit_track(ui, ("fg_times", id), track, last - first, times.map_or(0, |n| n - first), None) {
            *rate = play::fg_times(first + to);
        }
        // The whole multipliers and the least one marked under the track.
        for n in [first, 20, 30, last] {
            let x = track.left() + track.width() * (n - first) as f32 / (last - first) as f32;
            center(p, pos2(x, track.bottom() + 15.), &play::fg_times(n).replace('x', "\u{d7}"), face("semibold", 11.), if times == Some(n) { c::INK() } else { c::SUB() });
        }
    }
    /// The real frame cap: off at the track's start, then every rate from 15 to 60. Dragged or pressed with the
    /// mouse, and one step at a time by the arrow keys, which repeat while held.
    fn cap_slider(&mut self, ui: &mut egui::Ui) {
        const KEY: &str = "real_frame_cap";
        // Its place on the track, 0 for off.
        let (first, last) = (*play::REAL_CAPS.start(), *play::REAL_CAPS.end());
        let end = last - first + 1;
        let was = self.s.get(KEY).parse::<u32>().map_or(0, |n| n.clamp(first, last) - first + 1);
        let shown = if was == 0 { self.t("v_off_f").to_owned() } else { format!("{} FPS", first + was - 1) };
        let done = self.kit_row(ui, KitRow { id: KEY, glyph: "\u{e9d9}", name: self.t("real_cap"), note: self.short_note(KEY), value: &shown, ctl: Ctl::Track, pin: Some(KEY), ..KitRow::default() });
        let says = titled(self.t("real_cap"), &self.long_note(finder::entry(KEY).unwrap()));
        row_tips(ui, &done, "real_cap", &says);
        // (After the pin.)
        why_mark(ui, pos2(done.named.right() + 36., done.named.center().y), "real_cap", &says);
        let track = done.track.with_max_x(done.track.right() - 8.);
        let to = kit_track(ui, KEY, track, end, was, None);
        let at = to.unwrap_or(was);
        for n in [0, 20, 30, 40, 50, 60] {
            let (n, name) = if n == 0 { (0, self.t("v_off_f").to_owned()) } else { (n - first + 1, n.to_string()) };
            let x = track.left() + track.width() * n as f32 / end as f32;
            center(ui.painter(), pos2(x, track.bottom() + 15.), &name, face("semibold", 11.), if at == n { c::INK() } else { c::SUB() });
        }
        // Room under the numbers, before the card's edge.
        ui.add_space(8.);
        if let Some(at) = to {
            self.s.set(KEY, if at == 0 { "off".to_owned() } else { (first + at - 1).to_string() });
        }
    }
    /// The upscaler's render size in percent of each side, where it has one: not the game's own anti-aliasing.
    fn render_size(&self) -> Option<(&str, u32)> {
        let (kind, mode) = self.s.get("upscaler").split_once(' ')?;
        Some((kind, profiles::mode_percent(mode)?))
    }
    /// That size on a track, the same value as the list over it has: a mode moves the knob, and off the modes'
    /// marks the list reads custom.
    fn size_slider(&mut self, ui: &mut egui::Ui) {
        const ID: &str = "render_size";
        let Some((kind, percent)) = self.render_size().map(|(kind, n)| (kind.to_owned(), n)) else { return };
        let shown = format!("{}  \u{b7}  {percent}%", self.drawn_words(self.s.get("upscaler"), false));
        let done = self.kit_row(ui, KitRow { id: ID, glyph: pin_glyph(ID).0, name: self.t(ID), note: self.short_note(ID), value: &shown, ctl: Ctl::Track, pin: Some(ID), ..KitRow::default() });
        row_tips(ui, &done, (ID, "tip"), &titled(self.t("render_size"), self.t("render_size_note")));
        let track = done.track.with_max_x(done.track.right() - 8.);
        let to = size_track(ui, ID, track, percent);
        ui.add_space(8.);
        if let Some(now) = to {
            self.s.set("upscaler", format!("{kind} {}", profiles::mode_at(now)));
        }
    }
    /// Whether a switch is on: the choice kept, but for Simple lighting, which a card with little memory has
    /// with nothing chosen.
    fn is_on(&self, id: &str) -> bool {
        match id {
            "simple_light" => self.light_is_simple(self.s.get(id)),
            "rdn" => self.s.on("rdnative"),
            _ => self.s.on(id),
        }
    }
    /// What the PS5 Pro is among the consoles, where no preset is spoken of.
    fn ps5_says(&self) -> String {
        let says = crate::pccheck::texts::CONSOLE_PS5.get(self.lang);
        if self.profile_host().rt { says.to_owned() } else { format!("{says}\n\n{}", self.t("prof_no_rt")) }
    }
    /// Whether this card lacks something of what the PS5 Pro's picture asks for.
    fn short_of_ps5(&self) -> bool {
        let host = self.profile_host();
        !host.rt || (host.vram_gb > 0. && host.vram_gb < 15.)
    }
    /// A choice as its list names it: a console with what it gives.
    fn choice_says(&self, id: &str, value: &str, name: &str) -> String {
        let more = match (id, value) {
            ("console", "series-s") => self.tr("Menor consumo de memoria", "Menor uso de memória", "Lower memory use"),
            ("console", "series-x") => self.tr("Mayor detalle gráfico", "Mais detalhes gráficos", "Higher visual detail"),
            // What this card cannot give of it is said beside it, not only in the words over the list.
            ("console", _) if self.short_of_ps5() => self.tr("Requiere trazado de rayos y 16 GB", "Requer ray tracing e 16 GB", "Needs ray tracing and 16 GB"),
            ("console", _) => self.tr("Sombras trazadas", "Sombras com ray tracing", "Ray-traced shadows"),
            _ => return name.to_owned(),
        };
        format!("{name}{BESIDE}{more}")
    }
    /// Come here for the folder: its box lights up, then the window to choose it opens. The light
    /// stays while that is open, and goes out after it.
    fn beckon_folder(&mut self, ui: &egui::Ui, row: Rect) {
        const RISE: f64 = 0.3;
        const OPENS: f64 = 0.6;
        const FADE: f64 = 0.45;
        let Some(mut b) = self.beckon else { return };
        let now = ui.input(|i| i.time);
        if now <= b.since {
            ui.scroll_to_rect(row.expand(40.), None);
        }
        if !b.opened && now - b.since >= OPENS {
            self.pick_game_folder();
            b.opened = true;
        } else if b.opened && b.leaving.is_none() && self.folder_rx.is_none() && self.browser.is_none() {
            b.leaving = Some(now);
        }
        let rise = ((now - b.since) / RISE).clamp(0., 1.);
        let left = b.leaving.map_or(1., |at| 1. - ((now - at) / FADE).clamp(0., 1.));
        self.beckon = (left > 0.).then_some(b);
        let k = (1. - (1. - rise).powi(3)) * left;
        let p = ui.painter();
        // A soft halo outside the ring, thinner the further out.
        for i in 1..=5u8 {
            let out = f32::from(i) * 2.;
            p.rect_stroke(row.expand(out), 11. + out, Stroke::new(2., c::CORAL().gamma_multiply(k as f32 * 0.26 / f32::from(i))), StrokeKind::Middle);
        }
        p.rect_stroke(row, 11., Stroke::new(2., c::CORAL().gamma_multiply(k as f32)), StrokeKind::Inside);
        // Moving, or about to open; while the window is open it stands still, and `poll` looks.
        if !b.opened || b.leaving.is_some() {
            ui.ctx().request_repaint();
        }
    }
    /// Game: how it starts and its folders at the left, what is installed and its updates at the right.
    /// (A new version is told of on the bottom bar too, on every page.)
    fn page_game(&mut self, ui: &mut egui::Ui) {
        if self.s.get("language").starts_with("zh") {
            self.want_chinese(ui.ctx());
        }
        self.look_at_cache(ui.ctx());
        self.kit_columns(
            ui,
            |app, ui| {
                app.kit_section(ui, app.named(Group::Start.name()), |app, ui| {
                    for id in ["console", "skip_intro", "first_person", "perf_panel", "language", "audio_lock", "discord"] {
                        app.kit_setting(ui, id);
                    }
                });
                app.kit_section(ui, app.named(Group::Folders.name()), |app, ui| {
                    for id in ["saves", "cache", "port"] {
                        app.kit_setting(ui, id);
                    }
                });
            },
            |app, ui| {
                app.kit_section(ui, app.named(Group::Install.name()), |app, ui| {
                    app.folder_row(ui);
                    app.files_row(ui);
                    app.driver_row(ui);
                    app.rebar_row(ui);
                });
                app.updates_part(ui);
            },
        );
    }
    /// The game's folder: typed or pasted in the row, or chosen by its button; and whether the game is in it.
    fn folder_row(&mut self, ui: &mut egui::Ui) {
        let browse = self.t("browse").trim_end_matches(['.', '…']);
        let done = self.kit_row(ui, KitRow { id: "folder", glyph: "\u{e8b7}", name: self.t("game_folder"), note: "\u{a0}", ctl: Ctl::Button(browse), ..KitRow::default() });
        let (r, button) = (done.rect, done.track);
        let mut dir = self.s.get("game_dir").to_owned();
        let field = area(r.left() + 54., r.top() + 26., button.left() - 14. - r.left() - 54., 20.);
        let hint = RichText::new(self.t("browse_desc")).font(desc()).color(c::DIM());
        let typed = ui.put(field, egui::TextEdit::singleline(&mut dir).id_salt("game_dir").frame(egui::Frame::NONE).margin(egui::Margin::ZERO).align(Align2::LEFT_CENTER).font(desc()).text_color(c::SUB()).hint_text(hint).desired_width(field.width()));
        if typed.has_focus() {
            ui.painter().hline(field.x_range(), field.bottom() + 1., Stroke::new(1., c::CORAL()));
        }
        if dir != self.s.get("game_dir") {
            // As typed: a `\` taken off its end could never be typed on from.
            self.s.set("game_dir", dir.replace(['\r', '\n', '\0'], ""));
        }
        // Whether the game is there, in the words the folder's own window has for it.
        let p = ui.painter();
        let from = r.left() + 54. + p.layout_no_wrap(self.t("game_folder").to_owned(), face("semibold", 14.), c::INK()).size().x + 40.;
        let game = self.display_files().game;
        let (words, mark) = match game {
            GameExe::Ok => (self.tr("El juego está aquí", "O jogo está aqui", "The game is here").to_owned(), Mark::Fine),
            GameExe::Empty(n) => (fmt(self.t("game_empty"), &[&paths::format_bytes(n)]), Mark::Fix),
            GameExe::Cloud => (self.t("game_cloud").to_owned(), Mark::Fix),
            GameExe::Missing if self.s.get("game_dir").trim().is_empty() => (self.tr("Elige la carpeta del juego", "Escolha a pasta do jogo", "Choose the game folder").to_owned(), Mark::Fix),
            GameExe::Missing => (self.tr("El juego no está en esta carpeta", "O jogo não está nesta pasta", "The game is not in this folder").to_owned(), Mark::Fix),
        };
        let line = r.top() + 21.;
        let said = cut(p, Rect::from_min_max(pos2(from, line - 11.), pos2(button.left() - 14., line + 11.)), Align2::RIGHT_CENTER, &words, face("semibold", 13.), mark.ink());
        center(p, pos2(said.left() - 12., line + 1.), if game == GameExe::Ok { "\u{e73e}" } else { "\u{e7ba}" }, icon(10.), mark.ink());
        if done.clicked {
            self.pick_game_folder();
        }
        self.beckon_folder(ui, r.shrink(1.));
    }
    /// The graphics driver as this PC has it, and its maker's page for a newer one.
    fn driver_row(&mut self, ui: &mut egui::Ui) {
        let Some(found) = self.hw.as_ref().and_then(|hw| hw.driver.clone()) else { return };
        let word = match found.level {
            drivers::Level::TooOld => self.t("drv_too_old"),
            drivers::Level::Old => self.t("drv_old"),
            drivers::Level::Recent => self.t("drv_recent"),
            drivers::Level::Unknown => "",
        };
        let line = [found.driver.maker.name(), &found.version(), word].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("  \u{b7}  ");
        if self.kit_row(ui, KitRow { id: "driver", glyph: "\u{e7f4}", name: self.t("drv_name"), note: &line, ctl: Ctl::Button(&web(self.t("b_open"))), ..KitRow::default() }).clicked {
            paths::open(found.driver.maker.page());
        }
    }
    /// Looks at whether ReBAR is in use, where that is not known by the variables and the card there are now.
    /// (It is forgotten as the window comes back to the front: something may have been changed in Windows.)
    fn look_at_rebar(&mut self) {
        let extra = self.s.get("extra");
        // (The card is read on a thread of its own, and may be known only later.)
        let card = self.hw.as_ref().map_or("", |h| h.gpu.as_str());
        let by = format!("{extra}\n{card}");
        if self.rebar.as_ref().is_none_or(|(_, was)| *was != by) {
            let log = self.root.layer.as_ref().and_then(services::log_head);
            self.rebar = Some((system::rebar(log.as_deref(), extra, card), by));
        }
    }
    /// What to do about ReBAR, where it is not in use.
    fn rebar_advice(&self) -> Option<String> {
        self.rebar.as_ref()?.0.as_ref()?.advice(self.lang)
    }
    /// A row where ReBAR is not in use, with what to do about it; where that is Windows' Developer Mode, the way
    /// to Windows' own page for it (see `system::rebar`). Takes no room elsewhere: the PC check says how it stands.
    fn rebar_row(&mut self, ui: &mut egui::Ui) {
        self.look_at_rebar();
        let Some(advice) = self.rebar_advice() else { return };
        let windows = matches!(self.rebar, Some((Some(system::Rebar::DeveloperMode), _)));
        let ctl = if windows { Ctl::Button(self.t("b_open")) } else { Ctl::Plain };
        let done = self.kit_row(ui, KitRow { id: "rebar", glyph: "\u{e946}", name: self.t("st_rebar"), note: &advice, value: self.t("off"), ctl, ..KitRow::default() });
        if done.clicked {
            paths::open(system::DEVELOPER_MODE);
        }
    }

    // ---- the game's files ----

    /// A part's name without the "optional" that follows it: the pop-up says that of them all.
    fn part_name(&self, key: &str) -> String {
        self.t(key).split([',', '\u{ff0c}', '\u{60c}', '\u{3001}', '\u{b7}']).next().unwrap_or_default().trim().to_owned()
    }
    /// The parts that go with the game, each with how it is here.
    fn game_files(&self) -> Vec<FilePart> {
        let layer = self.root.layer.as_ref();
        let files = self.display_files();
        let upscaler = play::missing_upscaler(&self.s, &self.profile_host());
        let at = |sub: &str| layer.map(|l| l.bin.join(sub).display().to_string()).unwrap_or_default();
        let name = |key: &str| self.part_name(key);
        // A set that is not here: marked only where a choice asks for it.
        let absent = |needed: bool| if needed { FileIs::Wanted } else { FileIs::Offered };
        // A set that is there: found, or, when its DLLs are not the ones fetched (see
        // `deps::swapped`), which files differ and a button to put the checked ones back.
        let set = |key: &'static str, what: &str, set: deps::Set, here: Option<String>, else_is: FileIs, size: &str| match (here, self.swaps.iter().find(|(s, _)| *s == set)) {
            (Some(path), Some((_, w))) => FilePart { key, name: name(key), note: format!("{}: {}", self.t(if w.publisher { "dll_other_version" } else { "dll_replaced" }), w.files.join(", ")), is: FileIs::Changed, get: Some(set), tip: format!("{path}\n{}", self.t("dll_swap_tip")) },
            (Some(path), None) => FilePart { key, name: name(key), note: what.to_owned(), is: FileIs::Here, get: None, tip: path },
            (None, _) => {
                let (page, how) = match set {
                    deps::Set::Agility => (paths::AGILITY_PAGE, "get_it_tip"),
                    deps::Set::Fsr => (paths::FSR_PAGE, "get_it_tip"),
                    deps::Set::Dlss => (paths::DLSS_PAGE, "get_it_tip"),
                    deps::Set::Xess => (paths::XESS_PAGE, "get_it_tip"),
                    // (HelixSR's are not signed: nothing is said of a signature.)
                    deps::Set::Helixsr if files.helix.is_some() => (paths::HELIXSR_PAGE, ""),
                    deps::Set::Helixsr => (paths::HELIXSR_PAGE, ""),
                    deps::Set::PresetK => (paths::HELIXSR_PAGE, ""),
                    deps::Set::HelixFsr => (paths::HELIXSR_PAGE, ""),
                    deps::Set::RdNative => (rdnative::PAGE, "rdn_note"),
                };
                // (What it weighs is at its "?": a row says what it is.)
                let tip = [size, if how.is_empty() { "" } else { self.t(how) }, page].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
                FilePart { key, name: name(key), note: what.to_owned(), is: else_is, get: Some(set), tip }
            }
        };
        // First where the game is: here whether all is well with it or not, with a button to choose another.
        let dir = self.s.get("game_dir").trim();
        let (note, is) = match files.game {
            GameExe::Ok => (dir.to_owned(), FileIs::Here),
            GameExe::Empty(n) => (fmt(self.t("game_empty"), &[&paths::format_bytes(n)]), FileIs::Missing),
            GameExe::Cloud => (self.t("game_cloud").to_owned(), FileIs::Missing),
            GameExe::Missing => (self.t(if dir.is_empty() { "game_none" } else { "game_wrong" }).to_owned(), FileIs::Missing),
        };
        let mut all = vec![FilePart { key: "st_game", name: crate::pccheck::texts::TITLE_LOCATION.get(self.lang).to_owned(), note, is, get: None, tip: dir.to_owned() }];
        all.push(match layer {
            Some(l) => FilePart { key: "st_layer", name: "LumeGX (larp.exe)".into(), note: self.root.version.replace("-beta.", " beta "), is: FileIs::Here, get: None, tip: l.exe.display().to_string() },
            None => FilePart { key: "st_layer", name: "LumeGX (larp.exe)".into(), note: self.t("m_no_layer").to_owned(), is: FileIs::Missing, get: None, tip: String::new() },
        });
        // Not Windows: said near the top, as what fails there is another matter.
        if let Some(wine) = larp_core::wine::mark() {
            all.push(FilePart { key: "st_wine", name: name("st_wine"), note: wine.to_owned(), is: FileIs::Here, get: None, tip: String::new() });
        }
        // The game's own data, cut short or not all copied: what the light beside PLAY warns of.
        if files.game == GameExe::Ok && self.quick.pc.checker.check().is_some_and(|c| c.lacks_files(self.s.get("game_dir").trim(), self.s.get("files_seen"), self.quick.pc.stopped())) {
            let bad = crate::gamefiles::bad(self.s.get("game_dir"));
            all.push(FilePart {
                key: "st_data",
                name: self.tr("Archivos propios del juego", "Arquivos do próprio jogo", "The game's own files").to_owned(),
                note: self.tr("Algunos faltan o están incompletos. Cópialos de nuevo.", "Alguns faltam ou estão incompletos. Copie-os de novo.", "Some are missing or cut short. Copy them again.").to_owned(),
                is: FileIs::Wanted,
                get: None,
                tip: crate::gamefiles::list(&bad, self.tr("falta", "falta", "missing")),
            });
        }
        all.push(set("st_agility", self.tr("De Microsoft. LumeGX no arranca sin él.", "Da Microsoft. O LumeGX não abre sem ele.", "Microsoft's. LumeGX can't start without it."), deps::Set::Agility, files.agility.then(|| at(r"D3D12\D3D12Core.dll")), FileIs::Missing, ""));
        let sharper = self.tr("Una imagen reescalada más nítida.", "Uma imagem com upscaling mais nítida.", "A sharper upscaled picture.");
        all.push(set("st_fsr", sharper, deps::Set::Fsr, files.fsr.then(|| at("fsr")), absent(upscaler.is_some() || self.s.get("frame_generation").starts_with("fsr ")), ""));
        if self.has_rtx {
            all.push(set("st_dlss", self.tr("El reescalado de NVIDIA para tarjetas RTX.", "O upscaler da NVIDIA para placas RTX.", "NVIDIA's upscaler for RTX cards."), deps::Set::Dlss, files.dlss.then(|| at("dlss")), absent(upscaler == Some("DLSS")), ""));
        } else {
            // DLSS on another card: HelixSR's, built on this PC when asked.
            let what = self.tr("El reescalado de NVIDIA en tarjetas sin él.", "O upscaler da NVIDIA em placas sem ele.", "NVIDIA's upscaler on cards without it.");
            let path = files.helix.as_ref().map(|dll| dll.display().to_string());
            if path.is_some() && !files.helix_fg {
                // It works; only its frame generation is not there yet.
                all.push(FilePart { key: "st_helixsr", name: name("st_helixsr"), note: self.t("helixsr_fg_missing").to_owned(), is: FileIs::Offered, get: Some(deps::Set::Helixsr), tip: paths::HELIXSR_PAGE.to_owned() });
            } else {
                all.push(set("st_helixsr", what, deps::Set::Helixsr, path, absent(upscaler == Some("DLSS")), ""));
            }
            // HelixSR's FSR 4, beside AMD's files. (Not where the card has AMD's own.)
            if files.helix_fsr.is_some() || !self.own_fsr4() {
                let what = self.tr("Port de la comunidad de FSR 4.1 para tarjetas anteriores. Más nítido, pero más exigente.", "Port da comunidade do FSR 4.1 para placas mais antigas. Mais nítido, mas mais exigente.", "Community port of FSR 4.1 to older cards. Sharper, but more demanding.");
                if files.helix_fsr.is_some() && files.helix_fsr_full.is_none() && self.full_fsr4() {
                    // One of the two is there; the other comes from the same release.
                    let is = if self.s.get("fsr_version") == "helix-full" { FileIs::Wanted } else { FileIs::Offered };
                    all.push(FilePart { key: "st_helixfsr", name: name("st_helixfsr"), note: self.tr("4.1 Lite está instalada. Se puede añadir 4.1 Full (281 MB).", "A 4.1 Lite está instalada. A 4.1 Full pode ser adicionada (281 MB).", "4.1 Lite is here. 4.1 Full can be added (281 MB).").to_owned(), is, get: Some(deps::Set::HelixFsr), tip: String::new() });
                } else {
                    all.push(set("st_helixfsr", what, deps::Set::HelixFsr, files.helix_fsr.as_ref().map(|dir| dir.display().to_string()), absent(self.s.get("fsr_version").starts_with("helix")), "281 MB"));
                }
            }
            // Its optional Preset K network, built from what HelixSR's own is.
            {
                let asked = self.s.get("upscaler").starts_with("dlss ") && self.s.get("dlss_model") == "k";
                let what = self.tr("Una red de DLSS más nítida, pero más exigente.", "Uma rede do DLSS mais nítida, mas mais exigente.", "A sharper DLSS network, but more demanding.");
                all.push(set("st_presetk", what, deps::Set::PresetK, files.helix_k.as_ref().map(|dll| dll.display().to_string()), absent(asked), ""));
            }
        }
        let what = self.tr("Reescalado y generación de fotogramas para cualquier tarjeta.", "Upscaling e geração de quadros para qualquer placa.", "Upscaling and frame generation for any card.");
        all.push(set("st_xess", what, deps::Set::Xess, (files.xess_fg && files.xess_sr).then(|| at("xess")), absent(upscaler == Some("XeSS")), "73 MB"));
        if self.extension_tier().is_some() {
            let here = files.rdnative.as_ref().map(|have| format!("{}  \u{b7}  {}", have.version, self.t(if self.s.on("rdnative") { "on" } else { "off" })));
            let note = here.clone().unwrap_or_else(|| crate::pccheck::texts::FILE_RDNATIVE.get(self.lang).to_owned());
            all.push(FilePart { key: "rdn_name", name: self.t("rdn_name").to_owned(), note, is: if here.is_some() { FileIs::Here } else { FileIs::Offered }, get: here.is_none().then_some(deps::Set::RdNative), tip: self.t("rdn_note").to_owned() });
        }
        // What each is comes first at its "?"; under that where it is, and where it is had from, there or not.
        for f in &mut all {
            use crate::pccheck::texts as words;
            let from = match f.key {
                "st_layer" => paths::REPO_URL,
                "st_agility" => paths::AGILITY_PAGE,
                "st_fsr" => paths::FSR_PAGE,
                "st_dlss" => paths::DLSS_PAGE,
                "st_xess" => paths::XESS_PAGE,
                "st_helixsr" | "st_presetk" | "st_helixfsr" => paths::HELIXSR_PAGE,
                "rdn_name" => rdnative::PAGE,
                _ => "",
            };
            let from = if f.tip.contains(from) { "" } else { from };
            let what = match f.key {
                "rdn_name" => {
                    // (Its own words say what it is.)
                    let at = if f.is == FileIs::Here { at("RDNative") } else { String::new() };
                    let size = if f.is == FileIs::Here { "" } else { "12 MB" };
                    f.tip = [f.tip.as_str(), words::FILE_RDNATIVE.get(self.lang), size, &at, from].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n");
                    continue;
                }
                "st_game" => &words::FILE_TITLE,
                "st_layer" => &words::FILE_LAYER,
                "st_agility" => &words::FILE_AGILITY,
                "st_fsr" => &words::FILE_FSR,
                "st_dlss" => &words::FILE_DLSS,
                "st_helixsr" => &words::FILE_HELIX,
                "st_presetk" => &words::FILE_PRESET_K,
                "st_helixfsr" => &words::FILE_HELIX_FSR,
                "st_xess" => &words::FILE_XESS,
                _ => continue,
            };
            // (Of the second network, what it costs too, before it is fetched.)
            let costs = if f.key == "st_presetk" { words::TWO_NETWORKS.get(self.lang).split_once("\n\n").map_or("", |(_, k)| k) } else { "" };
            let before = self.before_it_is_got(f);
            f.tip = [what.get(self.lang), costs, before.as_str(), f.tip.as_str(), from].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n");
        }
        all
    }
    /// The files being fetched now: how far that is.
    fn fetching(&self) -> Option<String> {
        let task = self.task.as_ref().filter(|t| matches!(t.work, Work::Deps(_)))?;
        let p = task.progress.lock().map(|p| p.clone()).unwrap_or_default();
        // From the press on: before the first bytes come, that it is being reached.
        Some(if p.trim().is_empty() { self.tr("Conectando…", "Conectando…", "Connecting…").to_owned() } else { format!("… {p}") })
    }
    /// The files in one line: all there, or the first that is not; the rest is a press away.
    fn files_row(&mut self, ui: &mut egui::Ui) {
        let all = self.game_files();
        let wrong = all.iter().filter(|f| f.is.mark().is_some()).min_by_key(|f| f.is != FileIs::Missing);
        let offers = all.iter().filter(|f| f.is == FileIs::Offered).count();
        let (id, _, name, fine) = self.more_says(More::Files);
        let note = match (self.fetching(), wrong) {
            (Some(p), _) => p,
            (None, Some(f)) => format!("{}: {}", f.name.trim_end_matches([':', '\u{ff1a}', ' ']), f.note),
            (None, None) => fine.to_owned(),
        };
        let value = match wrong.and_then(|f| f.is.mark()) {
            Some(mark) => self.mark_word(mark).to_owned(),
            None if offers > 0 => fmt(self.tr("Descargas opcionales: {0}", "Downloads opcionais: {0}", "Optional downloads: {0}"), &[&offers.to_string()]),
            None => String::new(),
        };
        let (glyph, tone) = wrong.map_or(("\u{e73e}", Mark::Fine.ink()), |f| f.is.sign());
        self.pop_row(ui, More::Files, KitRow { id, glyph, tone: Some(tone), name, note: &note, value: &value, ..KitRow::default() });
    }
    /// Every one of them: what is here, what is optional, and the button that gets it.
    fn files_pop(&mut self, ui: &mut egui::Ui) {
        let all = self.game_files();
        let says = if all.iter().any(|f| f.is == FileIs::Missing) {
            self.tr("Lo marcado en rojo hace falta para jugar. El resto es opcional.", "O que está em vermelho é necessário para jogar. O resto é opcional.", "What is marked red is needed to play. The rest is optional.")
        } else if all.iter().any(|f| f.key == "st_data") {
            self.tr("El juego arranca, pero le faltan datos.", "O jogo abre, mas faltam dados.", "The game starts, but some of its data is missing.")
        } else {
            self.tr("El juego tiene todo lo que necesita. El resto es opcional.", "O jogo tem tudo de que precisa. O resto é opcional.", "Everything the game needs is here. The rest is optional.")
        };
        self.pop_title(ui, self.t("grp_status"), says);
        self.quick.first_row = false;
        let wait = self.task.is_some() || self.root.layer.is_none();
        let (mut get, mut browse, mut layer) = (None, false, false);
        // What is under way is told in its own row, with the way to stop it. (RDNative's few MB are there in a moment.)
        let fetching = self.fetching();
        let under_way = match self.task.as_ref().map(|t| &t.work) {
            Some(Work::Deps(sets)) => all.iter().find(|f| f.get.is_some_and(|s| s != deps::Set::RdNative && sets.contains(&s))).map(|f| f.key),
            _ => None,
        };
        // Gone (an antivirus took it): the release that brings it back, and what it weighs.
        let brings = self.layer_brings();
        for f in &all {
            let (glyph, tone) = f.is.sign();
            let label = if f.is == FileIs::Changed { self.tr("Reponer", "Repor", "Put back") } else { self.t("get_it") };
            // A light for each: on where it is here, not lit where it is only offered. What is wrong keeps its sign.
            let light = match f.is {
                FileIs::Here => Some(true),
                FileIs::Offered => Some(false),
                _ => None,
            };
            let row = KitRow { id: f.key, glyph, light, tone: Some(tone), name: &f.name, note: &f.note, wait, ..KitRow::default() };
            let stops = under_way == Some(f.key);
            let done = self.kit_row(ui, match f.get {
                Some(_) if stops => KitRow { ctl: Ctl::Button(self.tr("Cancelar", "Cancelar", "Cancel")), note: fetching.as_deref().unwrap_or_default(), wait: deps::cancelled(), ..row },
                // The folder is chosen from here, in the launcher's own browser.
                // (Also while something is fetched: none of that goes into the game's folder.)
                None if f.key == "st_game" && f.is == FileIs::Here => KitRow { ctl: Ctl::Button(crate::pccheck::texts::CHANGE.get(self.lang)), wait: false, ..row },
                None if f.key == "st_game" => KitRow { ctl: Ctl::Main(self.t("browse")), wait: false, ..row },
                None if f.key == "st_layer" && f.is == FileIs::Missing && self.root.packaged => {
                    KitRow { ctl: Ctl::Main(self.t("get_it")), also: (&brings, false), wait: self.task.is_some() || self.hub.layer_wanted, ..row }
                }
                Some(_) if f.is == FileIs::Missing => KitRow { ctl: Ctl::Main(label), ..row },
                Some(_) => KitRow { ctl: Ctl::Button(label), ..row },
                None if f.is == FileIs::Here => KitRow { value: self.tr("Instalado", "Instalado", "Installed"), ..row },
                None => row,
            });
            // (Come here for this one: in sight, for the first frames.)
            if self.quick.hot == Some(f.key) && self.quick.hot_show > 0 {
                self.quick.hot_show -= 1;
                ui.scroll_to_rect(done.rect, Some(Align::Center));
                ui.ctx().request_repaint();
            }
            if !f.tip.is_empty() {
                let says = titled(&f.name, &f.tip);
                row_tips(ui, &done, ("file", f.key), &says);
                why_mark(ui, pos2(done.named.right() + 13., done.named.center().y), f.key, &says);
            }
            if stops && done.clicked {
                deps::cancel();
            }
            get = get.or(f.get.filter(|_| done.clicked && !stops));
            browse |= done.clicked && f.key == "st_game";
            layer |= done.clicked && f.key == "st_layer";
        }
        if let Some(p) = fetching.filter(|_| under_way.is_none()) {
            ui.add_space(4.);
            egui::Frame::new().inner_margin(egui::Margin::symmetric(18, 0)).show(ui, |ui| banner(ui, &p, false));
        }
        if let Some(set) = get {
            self.get_part(set);
        }
        if browse {
            self.close_pop();
            self.pick_game_folder();
        }
        if layer {
            self.get_layer();
        }
    }
    /// What there is to know before HelixSR's networks are fetched, at their "?": whose they are, what they weigh, how
    /// long they take, and the licenses.
    fn before_it_is_got(&self, f: &FilePart) -> String {
        let (short, whole) = match f.key {
            "st_presetk" => ("m_presetk_ask", "m_presetk"),
            "st_helixsr" if self.display_files().helix.is_none() => ("m_helixsr_ask", "m_helixsr"),
            _ => return String::new(),
        };
        if !matches!(f.is, FileIs::Offered | FileIs::Wanted) {
            return String::new();
        }
        // (Without the questions they begin with.)
        let says = self.t(short).split_once("\n\n").map_or("", |(_, s)| s);
        // (What Preset K costs in the game is said over it already.)
        let says = if f.key == "st_presetk" { sentences(says).get(1).and_then(|s| says.find(s)).map_or(says, |at| &says[at..]) } else { says };
        // That what is built is for this PC only. (Thai has no full stops to find it by: there it is at the "?" alone.)
        let ends = sentences(self.t(whole).rsplit("\n\n").next().unwrap_or_default());
        let own = if ends.len() > 1 { ends[ends.len() - 1] } else { "" };
        let gap = if matches!(self.lang.code(), "zh-CN" | "zh-TW" | "ja") { "" } else { " " };
        [says, own].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(gap)
    }
    /// Fetches one of them; what the player should know of it first is asked, or was in its row ([`Self::before_it_is_got`]).
    fn get_part(&mut self, set: deps::Set) {
        if set == deps::Set::Helixsr && play::helix_fg_missing(self.root.layer.as_ref()) {
            // Nothing is built: a file of a program the player has agreed to already.
            self.start_task(Work::Deps(vec![set]));
        } else if set == deps::Set::RdNative {
            self.get_extension();
        } else if self.swaps.iter().any(|(s, _)| *s == set) {
            // Files the player may have put there.
            let text = self.tr(
                "¿Reponer los archivos originales?\n\nLos tuyos se conservan, con .before en el nombre.",
                "Repor os arquivos originais?\n\nOs seus ficam guardados, com .before no nome.",
                "Put the original files back?\n\nYours are kept, with .before in the name.",
            );
            self.ask(text, Kind::Question, Then::Deps(vec![set]));
            let (yes, no) = (self.tr("Reponer", "Repor", "Put back"), self.t("b_not_now"));
            self.answers(yes, Some(no), false);
        } else {
            self.start_task(Work::Deps(self.with_needs(&[set])));
        }
    }

    pub(crate) fn set_profile(&mut self, id: profiles::Id) {
        let here = self.here();
        let was = self.s.clone();
        self.open_shelf(&was);
        let values = profiles::resolve(profiles::profile(id), &self.s, &here);
        let values: configs::Values = values.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
        self.set_values(&values);
        self.quick.shelf.using(Named::Preset(id), values, paths::unix_now(), &self.root.version);
        // One change, named by the profile and taken back as one, however few values it moved.
        if self.s != was {
            self.record("profile", was, self.quick.now);
            self.quick.replayed = Some(self.s.clone());
        }
    }
    /// Sets one picker's value; the console brings its own title options (PS5 Pro).
    pub(crate) fn set_choice(&mut self, key: &str, value: &str) {
        if key == "console" {
            let host = self.profile_host();
            let gone = profiles::set_console(&mut self.s, value, &host);
            self.write_title_options(&gone);
        } else {
            self.s.set(key, value);
        }
    }
    /// Whether the card is known to have little memory: what takes some of it is told of beside its choice.
    fn small_card(&self) -> bool {
        self.hw.as_ref().is_some_and(|h| h.vram_gb > 0. && h.vram_gb < profiles::SMALL_CARD_GB)
    }
    /// Whether the game runs with simple lighting where the choice is `value`.
    pub(crate) fn light_is_simple(&self, value: &str) -> bool {
        value == "on" || value == "auto" && self.small_card()
    }
    /// Graphics: speed first, at the left, with the PC's parts under it; the screen and the world at the right. (The
    /// presets are on the side panel.)
    fn page_quality(&mut self, ui: &mut egui::Ui) {
        self.kit_columns(
            ui,
            |app, ui| {
                app.kit_section(ui, app.named(Group::Speed.name()), |app, ui| {
                    // The finer ones are there only while they do something with what is chosen.
                    for id in ["frame_rate", "upscaler", "render_size", "sharpening", "fsr_version", "dlss_model", "frame_generation", "fg_rate", "fg_queue", "real_frame_cap"] {
                        app.kit_setting(ui, id);
                    }
                });
                app.kit_section(ui, app.named(Group::Card.name()), Self::card_tiles);
                // (Under both lists: nothing is pushed down as they come and go.)
                app.speed_notes(ui);
            },
            |app, ui| {
                app.kit_section(ui, app.named(Group::Screen.name()), |app, ui| {
                    for id in ["window_mode", "resolution", "exposure"] {
                        app.kit_setting(ui, id);
                    }
                });
                app.kit_section(ui, app.named(Group::World.name()), |app, ui| {
                    for id in ["draw_scale", "crowd_density", "traffic_density", "simple_light", "world_lod"] {
                        app.kit_setting(ui, id);
                    }
                });
            },
        );
        ui.add(egui::Label::new(RichText::new(self.t("live_note")).font(desc()).color(c::SUB())).wrap());
    }
    /// The card's and the processor's settings, two beside each other where there is room; an odd last one is a row.
    fn card_tiles(&mut self, ui: &mut egui::Ui) {
        const LEAST: f32 = 480.;
        let settings = ["texture_detail", "stream_budget", "texture_memory"].into_iter().filter(|id| self.applies(id)).map(Ok);
        let all: Vec<Result<&'static str, More>> = settings.chain([Err(More::Stutter), Err(More::Fine)]).collect();
        let add = |app: &mut Self, ui: &mut egui::Ui, one: Result<&'static str, More>| match one {
            Ok(id) => app.kit_setting(ui, id),
            Err(more) => app.more_row(ui, more),
        };
        let wide = ui.available_width();
        for (n, pair) in all.chunks(if wide < LEAST { 1 } else { 2 }).enumerate() {
            if let [one] = *pair {
                add(self, ui, one);
                continue;
            }
            let top = ui.cursor().min;
            let mut foot = top.y;
            for (i, one) in pair.iter().enumerate() {
                let at = area(top.x + wide / 2. * i as f32, top.y, wide / 2., ui.available_height());
                (self.quick.first_row, self.quick.tile) = (n == 0, true);
                let shown = ui.scope_builder(egui::UiBuilder::new().max_rect(at).layout(Layout::top_down(Align::Min)), |ui| {
                    ui.set_width(wide / 2.);
                    add(self, ui, *one);
                });
                foot = foot.max(shown.response.rect.bottom());
            }
            self.quick.tile = false;
            ui.advance_cursor_after_rect(Rect::from_min_max(top, pos2(top.x + wide, foot)));
        }
    }
    /// What there is to know of the choices made under Speed and sharpness.
    fn speed_notes(&mut self, ui: &mut egui::Ui) {
        let files = self.display_files();
        // On a card with little memory, what takes much of it (their lists say so whatever is chosen).
        if self.small_card() && self.render_size().is_some_and(|(_, percent)| percent >= profiles::MODE_PERCENTS[1]) {
            banner(ui, self.t("small_card_upscaler"), false);
        }
        if self.small_card() && self.s.get("frame_generation") != "off" {
            banner(ui, self.t("small_card_framegen"), false);
        }
        if rdnative::requested(&self.s) && files.rdnative.is_some() {
            banner(ui, self.t("rdn_native"), false);
        }
        if play::helix_fg_refused(&self.s, self.root.layer.as_ref()) {
            banner(ui, self.t("helixsr_fg_refused"), true);
        }
        if self.applies("fg_queue") {
            if self.s.on("fg_queue") {
                banner(ui, self.t("fg_queue_warn"), true);
            }
            if let Some(dll) = files.other_dxgi {
                banner(ui, &fmt(self.t("fg_queue_dxgi"), &[dll]), true);
            }
        }
        if !files.fsr {
            banner(ui, self.t("no_fsr"), true);
        }
    }
    /// Where the game reads the layouts from: beside the `controls.ini` it is started with.
    fn controls_dir(&self) -> PathBuf {
        self.root.layer.as_ref().and_then(|l| Some(play::controls_ini(l).parent()?.to_path_buf())).unwrap_or_else(|| self.root.dir.clone())
    }
    /// Controls: what is played with and the keys at the left, the controller at the right. The keys and
    /// the buttons are changed in editors of their own (`deck.rs`), which their rows open.
    fn page_controls(&mut self, ui: &mut egui::Ui) {
        let dir = self.controls_dir();
        if let Some(keys) = self.deck.tend(ui.ctx(), &dir, &self.s, self.lang) {
            self.open_editor(keys, Rect::NOTHING);
        }
        let input = self.s.get("input").to_owned();
        self.kit_columns(
            ui,
            |app, ui| {
                app.kit_section(ui, app.named(Group::PlayWith.name()), |app, ui| app.kit_setting_side(ui, "input"));
                app.controls_part(ui, app.named(Group::Keys.name()), input == "pad", |app, ui| {
                    let note = app.tr("Cada tecla y botón del ratón, en una imagen.", "Cada tecla e botão do mouse, em uma imagem.", "Every key and mouse button, on a picture.");
                    app.editor_row(ui, "keys", note, "", Pop::Keys);
                    app.kit_setting(ui, "keyboard");
                    app.kit_setting_side(ui, "mouse_sens");
                    app.kit_setting(ui, "invert_y");
                });
            },
            |app, ui| {
                app.controls_part(ui, app.t("grp_pad"), input == "mnk", |app, ui| {
                    let there = app.deck.connected();
                    app.editor_row(ui, "buttons", "Xbox  \u{b7}  PS5 / DualSense", there, Pop::Pad);
                    app.kit_setting(ui, "prompts");
                    app.kit_setting(ui, "ds_triggers");
                    app.kit_setting(ui, "pad_invert");
                });
                ui.add(egui::Label::new(RichText::new(app.t("pad_note")).font(desc()).color(c::SUB())).wrap());
            },
        );
    }
    /// A section of Controls; `idle`: what is played with does not use it. It is dimmed then and says
    /// so, and can still be set.
    fn controls_part(&mut self, ui: &mut egui::Ui, name: &str, idle: bool, add: impl FnOnce(&mut Self, &mut egui::Ui)) {
        self.kit_heading(ui, name, if idle { self.tr("No se usa ahora", "Sem uso agora", "Not used right now") } else { "" });
        let was = ui.opacity();
        if idle {
            ui.set_opacity(was * 0.55);
        }
        self.kit_card(ui, add);
        ui.set_opacity(was);
        ui.add_space(13.);
    }
    /// The row that opens an editor, which stays sharp while that is open.
    fn editor_row(&mut self, ui: &mut egui::Ui, id: &'static str, note: &str, value: &str, pop: Pop) {
        let done = self.kit_row(ui, KitRow { id, glyph: pin_glyph(id).0, name: self.entry_name(id), note, value, ctl: Ctl::Right, ..KitRow::default() });
        if done.clicked {
            self.open_editor(pop == Pop::Keys, done.rect);
        } else {
            self.opens(done, pop);
        }
    }
    fn extra_field(&mut self, ui: &mut egui::Ui, row: Rect) {
        let marker = self.highlights.find(self.page, "extra");
        let p = ui.painter().clone();
        let paste = area(row.right() - 61., row.top() + 9., 51., 36.);
        let edge = marker.map_or(paste.left(), |f| f.badge(row, self.lang).left());
        let field = area(row.left() + 12., row.top() + 7., edge - row.left() - 22., 40.);
        let mut extra = self.s.get("extra").to_owned();
        panel(&p, row, self.color(), false, false);
        let input = ui.put(
            field,
            egui::TextEdit::singleline(&mut extra)
                .id_salt("vista-extra")
                .frame(egui::Frame::NONE)
                .desired_width(field.width())
                .hint_text("LARP_…")
                .font(body())
                .align(Align2::LEFT_CENTER),
        );
        let copy = hit(ui, paste, "paste_extra").on_hover_text(
            self.tr("Pegar desde el portapapeles", "Colar da área de transferência", "Paste from clipboard")
        );
        p.rect_filled(paste, 7., if copy.hovered() { c::FIELD_HOVER() } else { c::FIELD() });
        center(&p, paste.center(), "Ctrl+V", face("semibold", 12.), c::INK());
        if copy.clicked() {
            input.request_focus();
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
        }
        if input.changed() {
            self.s.set("extra", extra.replace(['\r', '\n', '\0'], ""));
        }
        if let Some(feature) = marker {
            self.show_feature(ui, row, feature);
        }
        self.flash(ui, "extra", row);
    }
    /// Whether the old shaders are being removed: that is stopped by a press, as what is left is a whole cache
    /// at any time.
    fn stops_clearing(&self) -> bool {
        matches!(self.task.as_ref().map(|t| &t.work), Some(Work::ClearOld))
    }
    /// The cache's size in words, and of it what is no longer needed.
    fn cache_words(&self, size: &crate::cachesize::Size) -> String {
        let [all, old] = [size.all, size.old].map(crate::cachesize::gb);
        if size.has_old() { fmt(self.t("cache_size_old"), &[&all, &old]) } else { fmt(self.t("cache_size"), &[&all]) }
    }
    /// What its row says where it has become large. Nothing is deleted by itself.
    fn cache_large(&self) -> Option<String> {
        let look = self.cache?;
        let size = look.size.filter(|s| s.worth_a_word(look.free))?;
        Some(fmt(self.tr("Ha crecido mucho: {0}.", "Ficou grande: {0}.", "It has become large: {0}."), &[&self.cache_words(&size)]))
    }
    /// The music's level was changed: what plays follows it.
    fn set_volume(&mut self) {
        let gain = music_gain(&self.s);
        let playing = self.s.on("music") && !self.game_was_running;
        if let Some(audio) = self.audio.as_mut() {
            audio.set_music_volume(gain, playing);
            audio.set_intro_volume(intro_gain(&self.s));
        }
    }
    /// The music's switch was turned.
    fn music_switched(&mut self) {
        let on = self.s.on("music");
        if let Some(audio) = self.audio.as_mut() {
            // Not over a game: it comes back when the game is over (`music_after_game`).
            if !(on && self.game_was_running) {
                audio.set_music(on);
            }
            audio.set_intro_volume(intro_gain(&self.s));
        }
    }
    /// Tools: what helps when something is wrong, and what is shared, at the left; the launcher itself and
    /// what is experimental at the right.
    fn page_tools(&mut self, ui: &mut egui::Ui) {
        self.kit_columns(
            ui,
            |app, ui| {
                app.kit_section(ui, app.named(Group::Wrong.name()), |app, ui| {
                    for id in ["zip", "logs", "check", "reset"] {
                        app.kit_setting(ui, id);
                    }
                    app.past_notes_row(ui);
                });
                app.kit_section(ui, app.named(Group::Share.name()), |app, ui| {
                    // Automated logs (hidden only in a build made with no intake): off until the player says
                    // yes, here or on Home's card; this switch is an answer too.
                    for id in ["export", "import", "share_logs", "crash_ask"] {
                        app.kit_setting(ui, id);
                    }
                });
                // In the shorter column: under the themes it was out of sight.
                app.kit_section(ui, app.named(Group::Testers.name()), |app, ui| {
                    app.extension_rows(ui);
                    app.more_row(ui, More::Testers);
                    app.kit_setting(ui, "page");
                });
                app.extension_notes(ui);
            },
            |app, ui| {
                app.kit_section(ui, app.named(Group::Launcher.name()), |app, ui| {
                    app.sky_card(ui);
                    app.zoom_row(ui);
                    app.kit_setting(ui, "hide_on_play");
                });
            },
        );
    }
    /// The notes that have been and gone, to read again; not there before the first.
    fn past_notes_row(&mut self, ui: &mut egui::Ui) {
        let Some((at, _)) = self.quick.told.last() else { return };
        let (name, last) = (self.tr("Avisos recientes", "Avisos recentes", "Recent messages").to_owned(), paths::local_time(*at));
        let row = KitRow { id: "past_notes", glyph: "\u{e8bd}", name: &name, note: crate::pccheck::texts::PAST_NOTES.get(self.lang), value: &last, ctl: Ctl::Right, ..KitRow::default() };
        if self.kit_row(ui, row).clicked {
            let all: Vec<String> = self.quick.told.iter().rev().map(|(at, said)| format!("{}\n{said}", paths::local_time(*at))).collect();
            self.reading = Some((name, all.join("\n\n")));
        }
    }
    /// The launcher's scale, on a track. It is put on when the track is let go of: what is under the pointer does not
    /// change its size while it is held.
    fn zoom_row(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let (now, last) = (step_of(self.zoom_now(&ctx)), self.zoom_steps(&ctx));
        let at = self.zoom_held.unwrap_or(now).min(last);
        let percent = |step: u32| format!("{} %", SCALE_LEAST + step * SCALE_STEP);
        let done = self.kit_row(ui, KitRow { id: "zoom", glyph: "\u{e740}", name: self.entry_name("zoom"), value: &percent(at), ctl: Ctl::Track, ..KitRow::default() });
        let track = done.track.with_max_x(done.track.right() - 8.);
        if let Some(to) = kit_track(ui, "zoom", track, last, at, Some(step_of(1.))) {
            self.zoom_held = Some(to);
        }
        for step in [0, step_of(1.), step_of(1.25), step_of(1.5)].into_iter().filter(|s| *s <= last) {
            let x = track.left() + track.width() * step as f32 / last as f32;
            center(ui.painter(), pos2(x, track.bottom() + 15.), &percent(step), face("semibold", 11.), if at == step { c::INK() } else { c::SUB() });
        }
        ui.add_space(8.);
        if let Some(to) = self.zoom_held.filter(|_| !ui.input(|i| i.pointer.any_down())) {
            self.zoom_held = None;
            if to != now {
                self.change_zoom(&ctx, to);
            }
        }
    }
    /// Whether what a row does can be done at this moment.
    fn can_do(&self, id: &str) -> bool {
        match id {
            "cache" => self.stops_clearing() || (self.task.is_none() && self.cache_rx.is_none()),
            "export" | "import" | "check" => self.share_rx.is_none() && self.check_rx.is_none() && self.check_fix_rx.is_none(),
            _ => true,
        }
    }
    /// What a row is doing, in its note's place, while it does it.
    fn doing(&self, id: &str) -> Option<String> {
        let task = self.task.as_ref().filter(|t| id == "cache" && matches!(t.work, Work::ClearCache | Work::ClearOld))?;
        // The files removed so far.
        let n = task.progress.lock().map(|p| p.clone()).unwrap_or_default();
        Some(fmt(self.t("b_clearing"), &[if n.is_empty() { "0" } else { &n }]))
    }
    /// What the experimental driver is, in one line.
    fn rdnative_says(&self) -> String {
        format!("{} 12 MB.", self.tr("Una API gráfica que se usa en lugar de Direct3D de AMD, solo para este juego.", "Uma API gráfica usada no lugar do Direct3D da AMD, só para este jogo.", "A graphics API used in place of AMD's Direct3D, for this game only."))
    }
    /// The experimental driver extension, where this PC's card has a use for it: got by its button, then
    /// its switch, its versions, its terms and the way to be rid of it.
    fn extension_rows(&mut self, ui: &mut egui::Ui) {
        let (Some(tier), Some(layer)) = (self.extension_tier(), self.root.layer.clone()) else { return };
        let free = self.task.is_none() && self.extension_rx.is_none();
        let note = self.rdnative_says();
        // (On which card it was tried is said of it alone, not of what stands under it.)
        let also = (self.t(if tier == rdnative::Tier::Tried { "rdn_tried" } else { "rdn_untested" }), tier == rdnative::Tier::Untested);
        let title = self.t("rdn_name");
        let whole = |ui: &egui::Ui, done: &KitDone, words: &str| row_tips(ui, done, "rdn_whole", &titled(title, words));
        let Some(have) = rdnative::installed(&layer.bin) else {
            let state = if self.extension_busy() && self.task.is_some() { self.fetching().unwrap_or_default() } else { note };
            let done = self.kit_row(ui, KitRow { id: "rdn", glyph: "\u{e896}", name: self.t("rdn_name"), note: &state, also, ctl: Ctl::Button(self.t("get_it")), wait: !free, ..KitRow::default() });
            whole(ui, &done, self.t("rdn_note"));
            if done.clicked {
                self.get_extension();
            }
            return;
        };
        self.look_for_extension(true);
        let on = self.s.on("rdnative");
        let done = self.kit_row(ui, KitRow { id: "rdn", glyph: "\u{e950}", name: self.t("rdn_use"), note: note.trim_end_matches(" 12 MB."), also, ctl: Ctl::Switch(on), pin: Some("rdn"), ..KitRow::default() });
        whole(ui, &done, self.t("rdn_note"));
        if done.clicked {
            self.turn("rdn");
        }
        // (A newer one is taken only by a click.)
        let newer = rdnative::newer(self.s.get("rdnative_newest"), &have).map(str::to_owned);
        let (name, note) = match &newer {
            Some(to) => (fmt(self.t("rdn_update_to"), &[to]), fmt(self.t("rdn_newer"), &[to, &have.version])),
            None => (self.t("rdn_update").to_owned(), format!("RDNative {}", have.version)),
        };
        let note = if self.extension_busy() { self.fetching().unwrap_or(note) } else { note };
        let label = if newer.is_some() { self.tr("Actualizar ahora", "Atualizar agora", "Update now") } else { self.t("b_check") };
        if self.kit_row(ui, KitRow { id: "rdn_update", glyph: "\u{e895}", name: &name, note: &note, ctl: Ctl::Button(label), wait: !free || self.extension_look.is_some(), ..KitRow::default() }).clicked {
            if newer.is_some() { self.get_extension() } else { self.look_for_extension(false) }
        }
        let licence = rdnative::licence(&layer);
        if self.kit_row(ui, KitRow { id: "rdn_licence", glyph: "\u{e8a5}", name: self.t("rdn_licence"), note: self.t("rdn_licence_note"), ctl: Ctl::Button(self.t("b_open")), wait: licence.is_none(), ..KitRow::default() }).clicked
            && let Some(file) = licence
        {
            // Read here, in the launcher's own window; Notepad only where it cannot be read.
            match std::fs::read_to_string(&file) {
                Ok(words) => self.reading = Some((self.t("rdn_licence").to_owned(), words)),
                Err(_) => paths::open(&file.display().to_string()),
            }
        }
        let name = self.tr("Quitar RDNative", "Remover o RDNative", "Remove RDNative");
        if self.kit_row(ui, KitRow { id: "rdn_remove", glyph: "\u{e74d}", name, note: self.t("rdn_remove_note"), ctl: Ctl::Danger(self.t("rdn_remove")), wait: !free, ..KitRow::default() }).clicked {
            // What goes to the team with it is said before the answer.
            let shares = if self.shares_a_removal() {
                format!(" {}", self.tr(
                    "Se comparten los registros de la última sesión, con una nota de que se quitó RDNative.",
                    "Os logs da última sessão são compartilhados, com uma nota de que o RDNative foi removido.",
                    "The last session's logs are shared, with a note that RDNative was removed.",
                ))
            } else {
                String::new()
            };
            self.ask(format!("{}{shares}", self.t("m_rdn_remove_ask")), Kind::Question, Then::ExtensionRemove);
            self.with_more(self.tr("Leer más", "Ler mais", "Read more"), self.t("m_rdn_remove"));
        }
    }
    /// What there is to know of it, under its rows.
    fn extension_notes(&mut self, ui: &mut egui::Ui) {
        let (Some(_), Some(layer)) = (self.extension_tier(), self.root.layer.clone()) else { return };
        if self.extension_rx.is_some() {
            banner(ui, self.t("rdn_checking"), false);
        }
        if rdnative::on(&self.s, Some(&layer)) {
            let own = rdnative::overridden(&self.s);
            if !own.is_empty() {
                banner(ui, &fmt(self.t("rdn_vars"), &[&own.join("; ")]), true);
            }
        }
    }
    /// For testers: the environment variables the game is started with.
    fn testers_pop(&mut self, ui: &mut egui::Ui) {
        let (_, _, title, _) = self.more_says(More::Testers);
        self.pop_title(ui, title, "");
        self.extra_part(ui);
    }
    fn extra_part(&mut self, ui: &mut egui::Ui) {
        egui::Frame::new().inner_margin(egui::Margin::symmetric(24, 0)).show(ui, |ui| {
            let row = slot(ui, 54.);
            self.extra_field(ui, row);
            ui.add_space(4.);
            ui.add(egui::Label::new(RichText::new(self.t("extra")).font(desc()).color(c::SUB())).wrap());
            ui.add_space(8.);
        });
    }
    /// The launcher's tools, by name.
    fn tool(&mut self, act: &str) {
        let layer = self.root.layer.clone();
        if matches!(act, "logs" | "saves" | "zip" | "cache" | "export" | "import" | "check") && layer.is_none() {
            self.say_with(self.t("m_no_layer"), Kind::Warning, self.tr("Reparar", "Reparar", "Repair"), Then::Repair);
            return;
        }
        match act {
            "logs" | "saves" => {
                if let Some(l) = layer {
                    let d = l.home.join(if act == "logs" { "logs" } else { "data" });
                    let _ = std::fs::create_dir_all(&d);
                    paths::open(&d.display().to_string());
                }
            }
            "zip" => self.save_zip(),
            "cache" if self.stops_clearing() => self.cache_stop.store(true, std::sync::atomic::Ordering::Relaxed),
            // (Asked for from the search too: one thing at a time.)
            "cache" if self.task.is_some() => {}
            "cache" => self.ask_clear(),
            // A game that runs would write its files again.
            "reset" if paths::game_running() => self.say(self.t("m_close_game"), Kind::Warning),
            "reset" => {
                self.ask(self.t("m_reset"), Kind::Warning, Then::Reset);
                let (yes, no) = (self.t("b_reset").trim_end_matches(['.', '…']), self.t("b_not_now"));
                self.answers(yes, Some(no), true);
            }
            "export" | "import" | "check" if self.share_rx.is_some() || self.check_rx.is_some() || self.check_fix_rx.is_some() => {}
            "export" | "import" => self.start_share(act == "export"),
            "check" => self.start_files_check(true),
            "page" => paths::open(paths::REPO_URL),
            _ => {}
        }
    }
}

/// How one of the game's files is here.
#[derive(Clone, Copy, PartialEq, Debug)]
enum FileIs {
    Here,
    /// Not here, and nothing chosen needs it: an offer, not a problem.
    Offered,
    /// Not here, and a choice asks for it.
    Wanted,
    /// Here, but not the file the launcher fetches.
    Changed,
    /// Not here, and the game does not start without it.
    Missing,
}
impl FileIs {
    /// Its mark, where something is to be done.
    fn mark(self) -> Option<Mark> {
        match self {
            Self::Here | Self::Offered => None,
            Self::Wanted | Self::Changed => Some(Mark::Better),
            Self::Missing => Some(Mark::Fix),
        }
    }
    /// Its icon and that one's colour.
    fn sign(self) -> (&'static str, Color32) {
        match self {
            Self::Here => ("\u{e73e}", Mark::Fine.ink()),
            Self::Offered => ("\u{e710}", c::SUB()),
            _ => ("\u{e7ba}", self.mark().unwrap_or(Mark::Fix).ink()),
        }
    }
}
/// The key of a set's name in "Components".
fn set_key(set: deps::Set) -> &'static str {
    match set {
        deps::Set::Agility => "st_agility",
        deps::Set::Fsr => "st_fsr",
        deps::Set::Dlss => "st_dlss",
        deps::Set::Xess => "st_xess",
        deps::Set::Helixsr => "st_helixsr",
        deps::Set::PresetK => "st_presetk",
        deps::Set::HelixFsr => "st_helixfsr",
        deps::Set::RdNative => "rdn_name",
    }
}
/// One of the game's files, as its pop-up lists it.
struct FilePart {
    key: &'static str,
    name: String,
    note: String,
    is: FileIs,
    /// What gets it, or puts it back.
    get: Option<deps::Set>,
    /// Where it is, or where it comes from: under the pointer.
    tip: String,
}

/// A preset's line in the pop-up, with what it really sets here.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PresetRow {
    id: profiles::Id,
    name: &'static str,
    glyph: &'static str,
    /// "30 FPS", "FSR Balanced", "draw distance 90%" (or the world as the game has it), "textures 1 lower".
    rate: String,
    upscaler: String,
    draw: String,
    textures: &'static str,
    /// It fits this PC best, and what decided that.
    best: Option<profiles::By>,
    in_use: bool,
}
/// A setting that would change, in words: its key (for the icon), its name, now and then.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Change {
    key: String,
    name: &'static str,
    old: String,
    new: String,
}
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ConfigRow {
    name: String,
    /// "60 FPS · 1920 × 1080".
    summary: String,
    in_use: bool,
}
/// A line of the unsaved history: "15:20  Texture detail  Full → 1 level lower".
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HistoryRow {
    id: u64,
    /// "Now" for the state the settings are in, else the time, with the day if it was not today.
    when: String,
    what: String,
    /// Both empty where several settings changed with no name to it, and at the first line.
    old: String,
    new: String,
    /// The state the settings are in.
    now: bool,
    /// Going back to it would change something.
    differs: bool,
}

/// The presets, the player's configs and the history, as the pop-up shows and applies them.
// (Drawn by `presets_ui.rs`.)
impl App {
    /// This PC, as the presets and their limits see it.
    pub(crate) fn here(&self) -> profiles::Here {
        profiles::Here { pc: self.hw.as_ref().map(profiles::Pc::of).unwrap_or_default(), host: self.profile_host() }
    }
    /// The preset or config the settings go by now; none is Custom.
    pub(crate) fn in_use(&self) -> Option<Named> {
        self.quick.shelf.in_use(&self.s, profiles::detect(&self.s, &self.here()))
    }
    pub(crate) fn preset_in_use(&self) -> Option<profiles::Id> {
        match self.in_use() {
            Some(Named::Preset(id)) => Some(id),
            _ => None,
        }
    }
    fn name_in_use(&self, named: Option<&Named>) -> String {
        match named {
            Some(Named::Preset(id)) => self.t(profiles::profile(*id).name).to_owned(),
            Some(Named::Config(name)) => name.clone(),
            None => self.t("prof_custom").to_owned(),
        }
    }
    /// Its name, for the side panel's row and the bottom bar's line.
    pub(crate) fn in_use_name(&self) -> String {
        self.name_in_use(self.in_use().as_ref())
    }

    /// The three presets with their values on this PC.
    pub(crate) fn preset_rows(&self) -> Vec<PresetRow> {
        let (here, live) = (self.here(), self.preset_in_use());
        let best = profiles::best_fit(&here.pc);
        let row = |p: &'static profiles::Profile| {
            let values = profiles::resolve(p, &self.s, &here);
            // (With no upscaler here it stays as it is.)
            let of = |key: &'static str| values.iter().find(|(k, _)| *k == key).map_or(self.s.get(key), |(_, v)| v.as_str());
            PresetRow {
                id: p.id,
                name: self.t(p.name),
                glyph: p.glyph,
                rate: self.short_value("frame_rate", of("frame_rate")),
                upscaler: self.short_value("upscaler", of("upscaler")),
                draw: match of("draw_scale") {
                    "keep" => crate::pccheck::texts::WORLD_AS_SET.get(self.lang).to_owned(),
                    v => fmt(self.named(words::DRAW), &[&self.short_value("draw_scale", v)]),
                },
                textures: self.named(words::TEXTURES[profiles::texture_rank(of("texture_detail")) as usize]),
                best: best.filter(|b| b.profile == p.id).map(|b| b.by),
                in_use: live == Some(p.id),
            }
        };
        profiles::all().iter().map(row).collect()
    }
    /// What an upload of the logs says of the presets.
    pub(crate) fn presets_said(&mut self) -> crate::support::Presets {
        self.open_shelf(&self.s.clone());
        self.quick.shelf.said(&self.s, profiles::detect(&self.s, &self.here()))
    }
    fn setting_name(&self, key: &str) -> &'static str {
        if key == "real_frame_cap" { self.t("real_cap") } else { self.entry_name(key) }
    }
    fn setting_value(&self, key: &str, v: &str) -> String {
        match key {
            "real_frame_cap" if v == "off" => self.t("v_off_f").to_owned(),
            "real_frame_cap" => format!("{v} FPS"),
            "exposure" => format!("{} EV", self.num(&format!("{:.1}", v.parse::<f32>().unwrap_or(0.)))),
            _ => self.short_value(key, v),
        }
    }
    fn in_words(&self, c: &configs::Changed) -> Change {
        Change { key: c.key.clone(), name: self.setting_name(&c.key), old: self.setting_value(&c.key, &c.old), new: self.setting_value(&c.key, &c.new) }
    }
    /// What a preset would change now: exactly what [`App::set_profile`] sets.
    pub(crate) fn preset_changes(&self, id: profiles::Id) -> Vec<Change> {
        let values = profiles::resolve(profiles::profile(id), &self.s, &self.here()).into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
        configs::diff(&self.s, &values).iter().map(|c| self.in_words_now(c)).collect()
    }
    /// [`Self::in_words`] of a change from what is chosen now: "F10 menu setting" with what that is.
    fn in_words_now(&self, c: &configs::Changed) -> Change {
        let said = self.in_words(c);
        if c.old == "keep" { Change { old: self.label_of(&c.key, "keep"), ..said } } else { said }
    }
    /// What a config would change now.
    pub(crate) fn config_changes(&self, name: &str) -> Vec<Change> {
        self.quick.shelf.config(name).map_or_else(Vec::new, |c| configs::diff(&self.s, &c.values).iter().map(|c| self.in_words_now(c)).collect())
    }
    /// "5 settings change. Nothing changes until you apply it."
    pub(crate) fn changes_say(&self, count: usize) -> String {
        match count {
            0 => self.named(words::NO_CHANGE).to_owned(),
            1 => self.named(words::ONE_CHANGES).to_owned(),
            n => fmt(self.named(words::SOME_CHANGE), &[&n.to_string()]),
        }
    }

    pub(crate) fn config_rows(&self) -> Vec<ConfigRow> {
        let live = self.in_use();
        let row = |c: &configs::Config| {
            let of = |key: &str| self.short_value(key, c.values.get(key).map_or(self.s.get(key), String::as_str));
            let in_use = matches!(&live, Some(Named::Config(name)) if *name == c.name);
            ConfigRow { name: c.name.clone(), summary: format!("{}  \u{b7}  {}", of("frame_rate"), of("resolution")), in_use }
        };
        self.quick.shelf.configs().iter().map(row).collect()
    }
    /// Sets these values, each by the way that changes it.
    fn set_values(&mut self, values: &configs::Values) {
        for c in configs::diff(&self.s, values) {
            self.set_choice(&c.key, &c.new);
        }
    }
    /// Sets a config's values: one change, that Ctrl+Z takes back.
    pub(crate) fn apply_config(&mut self, name: &str) {
        let was = self.s.clone();
        self.open_shelf(&was);
        let Some(config) = self.quick.shelf.config(name).cloned() else { return };
        self.set_values(&config.values);
        self.quick.shelf.using(Named::Config(config.name), configs::Values::new(), paths::unix_now(), &self.root.version);
        if self.s != was {
            self.record("profile", was, self.quick.now);
            self.quick.replayed = Some(self.s.clone());
        }
    }
    pub(crate) fn rename_config(&mut self, old: &str, new: &str) -> Result<(), Refused> {
        self.quick.shelf.rename(old, new)
    }
    pub(crate) fn delete_config(&mut self, name: &str) -> Result<(), Refused> {
        self.quick.shelf.delete(name)
    }

    /// The history, the newest first. There is always a line with `now`.
    pub(crate) fn history_rows(&self) -> Vec<HistoryRow> {
        let shelf = &self.quick.shelf;
        let (present, state, today) = (shelf.present(), configs::values_of(&self.s), paths::unix_now());
        let row = |step: &configs::Step| {
            let (what, old, new) = match step.changes.as_slice() {
                [] => (self.named(words::BEGAN).to_owned(), String::new(), String::new()),
                [one] => {
                    let c = self.in_words(one);
                    (c.name.to_owned(), c.old, c.new)
                }
                _ if step.to.is_some() => (self.named(words::PRESET).to_owned(), self.name_in_use(step.from.as_ref()), self.name_in_use(step.to.as_ref())),
                several => (fmt(self.named(words::SEVERAL), &[&several.len().to_string()]), String::new(), String::new()),
            };
            let now = present == Some(step.id);
            let when = if now { self.named(words::NOW).to_owned() } else { short_time(step.at, today) };
            HistoryRow { id: step.id, when, what, old, new, now, differs: step.values != state }
        };
        shelf.steps().map(row).collect()
    }
    /// The settings as they were at that line. No line of its own; Ctrl+Z takes it back too.
    pub(crate) fn go_back(&mut self, id: u64) {
        let was = self.s.clone();
        self.open_shelf(&was);
        let Some(values) = self.quick.shelf.step(id).map(|s| s.values.clone()) else { return };
        self.set_values(&values);
        if self.s != was {
            // Before it is written down as a change: it is none in the history.
            self.keep_history(true);
            self.record("profile", was, self.quick.now);
            self.quick.replayed = Some(self.s.clone());
        }
    }
    /// Keeps a line's settings as a config; `replace` the one there is of that name.
    #[cfg(test)]
    pub(crate) fn save_as(&mut self, id: u64, name: &str, replace: bool) -> Result<(), Refused> {
        self.quick.shelf.save_as(id, name, replace)
    }
    /// Keeps the settings as they are now as a config; `replace` the one there is of that name.
    pub(crate) fn save_current(&mut self, name: &str, replace: bool) -> Result<(), Refused> {
        self.keep_history(false);
        self.quick.shelf.save_now(name, replace)
    }
    pub(crate) fn refused_says(&self, why: Refused) -> String {
        let word = match why {
            Refused::Empty => words::EMPTY,
            Refused::Taken => words::TAKEN,
            Refused::Preset => words::PRESETS_NAME,
            Refused::Full => words::FULL,
            Refused::Gone => words::GONE,
            Refused::Disk => words::DISK,
        };
        fmt(self.named(word), &[&configs::CONFIGS.to_string()])
    }

    /// Reads the configs and the history, once, before the first change is looked at.
    fn open_shelf(&mut self, s: &Settings) {
        self.quick.shelf.open(&self.root.dir, s, paths::unix_now());
    }
    /// Writes down what changed since the last look; `moved`: by a step back or forth.
    fn keep_history(&mut self, moved: bool) {
        let at = paths::unix_now();
        if self.quick.shelf.differs(&self.s) {
            let preset = profiles::detect(&self.s, &self.here());
            if moved {
                self.quick.shelf.moved(&self.s, preset, at);
            } else {
                self.quick.shelf.look(&self.s, preset, at);
            }
        }
        self.quick.shelf.settle(at);
    }
}

/// The time of a line: "15:20" today, "27/12  21:12" earlier this year, by the user's own formats.
fn short_time(at: i64, now: i64) -> String {
    let Some((date, time)) = paths::local_date_time(at) else { return String::new() };
    let year = |date: &str| date.split(|c: char| !c.is_ascii_digit()).find(|n| n.len() == 4).map(str::to_owned);
    match paths::local_date_time(now) {
        Some((today, _)) if today == date => time,
        Some((today, _)) => match year(&date).filter(|y| year(&today).as_ref() == Some(y)) {
            Some(y) => format!("{}  {time}", date.replacen(&y, "", 1).trim_matches(|c: char| !c.is_alphanumeric() || c == '\u{5e74}')),
            None => format!("{date}  {time}"),
        },
        None => time,
    }
}

#[cfg(test)]
mod preset_tests {
    use super::*;

    fn app(name: &str) -> (App, PathBuf) {
        let dir = std::env::temp_dir().join(format!("lumegx-presets-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        (App::new(Root::at(&dir), Some("en".into()), None), dir)
    }
    /// The PC of the pictures.
    fn known(app: &mut App) {
        app.hw = Some(Hardware { gpu: "AMD Radeon RX 5700 XT".into(), vram_gb: 8., ram_gb: 47.9, cpu_name: Some("AMD Ryzen 7 3700X 8-Core Processor".into()), card_asked: true, screen_w: 2560, screen_h: 1440, card_refused: false, refused: Vec::new(), too_old: None, driver: None });
    }

    /// What is shown beforehand is what applying sets, and nothing else; then the preset is in use
    /// by its name, until a value of it changes, and again once that is back.
    #[test]
    fn a_preset_sets_what_it_showed_and_is_in_use_after() {
        for id in [profiles::Id::Optimized, profiles::Id::Balanced, profiles::Id::High] {
            let (mut app, dir) = app("applied");
            known(&mut app);
            app.s.set("frame_rate", "40");
            let was = app.s.clone();
            assert_eq!(app.in_use_name(), "Custom");
            let shown = app.preset_changes(id);
            app.set_profile(id);
            for (key, _) in crate::settings::DEFAULTS {
                assert_eq!(app.s.get(key) != was.get(key), shown.iter().any(|c| c.key == *key), "{key}");
            }
            assert!(app.preset_changes(id).is_empty());
            let name = app.t(profiles::profile(id).name);
            assert_eq!((app.in_use(), app.in_use_name().as_str()), (Some(Named::Preset(id)), name));
            assert_eq!(app.preset_rows().iter().filter(|r| r.in_use).map(|r| r.id).collect::<Vec<_>>(), [id]);
            let before = app.s.clone();
            app.s.set("frame_rate", "40");
            app.watch_changes(before.clone(), 1.);
            assert_eq!(app.in_use_name(), "Custom");
            app.s.set("frame_rate", before.get("frame_rate"));
            assert_eq!(app.in_use_name(), name);
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    /// The best fit for the card of the video, applied: it said Custom after it.
    #[test]
    fn the_best_fit_applied_is_in_use_by_its_presets_name() {
        let (mut app, dir) = app("suggested");
        known(&mut app);
        app.s.set("frame_rate", "40");
        let fit = profiles::best_fit(&app.here().pc).unwrap();
        app.set_profile(fit.profile);
        app.watch_changes(app.s.clone(), 1.);
        assert_eq!((fit.profile, app.in_use_name().as_str()), (profiles::Id::Balanced, "Balanced"));
        let line = app.history_rows().remove(0);
        assert_eq!((line.what.as_str(), line.old.as_str(), line.new.as_str(), line.when.as_str()), ("Preset", "Custom", "Balanced", "Now"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// "Automatic" and what a choice goes by are said with what they come to, and follow the setting they go by.
    #[test]
    fn a_choice_says_what_it_comes_to() {
        let (mut app, dir) = app("comes_to");
        app.s.set("console", "series-s");
        assert_eq!(app.label_of("resolution", "default"), "Automatic (1080p)");
        assert_eq!(app.short_value("resolution", "default"), "1920 \u{d7} 1080");
        assert_eq!(app.label_of("stream_budget", "default"), "The game's own (3977 MB)");
        for console in ["series-x", "ps5-pro"] {
            app.s.set("console", console);
            assert_eq!(app.label_of("resolution", "default"), "Automatic (4K)", "{console}");
            assert_eq!(app.label_of("stream_budget", "default"), "The game's own (6236 MB)", "{console}");
        }
        app.s.set("draw_scale", "80%");
        assert_eq!(app.label_of("world_lod", "default"), "Same as \u{201c}Draw distance\u{201d} (80%)");
        app.s.set("draw_scale", "keep");
        assert_eq!(app.label_of("world_lod", "default"), "Same as \u{201c}Draw distance\u{201d} (100%)");
        assert_eq!(app.label_of("crowd_density", "keep"), "F10 menu setting (100%)");
        // One "Off", for either of the two values that are it.
        for kept in ["default", "off"] {
            app.s.set("sharpening", kept);
            assert_eq!(app.label_of("sharpening", kept), "Off");
            assert_eq!(app.choices("sharpening").1.iter().filter(|l| *l == "Off").count(), 1);
            assert!(app.choices("sharpening").0.iter().any(|v| v == kept));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_presets_lines_say_what_they_set_here() {
        let (mut app, dir) = app("lines");
        known(&mut app);
        let rows = app.preset_rows();
        assert_eq!(rows.iter().map(|r| r.name).collect::<Vec<_>>(), ["Optimized", "Balanced", "High Quality"]);
        assert_eq!(rows.iter().map(|r| r.rate.as_str()).collect::<Vec<_>>(), ["60 FPS", "30 FPS", "30 FPS"]);
        assert!(rows.iter().all(|r| r.textures == "textures 1 lower"), "{rows:?}");
        assert_eq!(rows.iter().map(|r| r.draw.as_str()).collect::<Vec<_>>(), ["draw distance 90%", "world as set in the F10 menu", "world as set in the F10 menu"]);
        assert_eq!(rows.iter().map(|r| r.best).collect::<Vec<_>>(), [None, Some(profiles::By::Processor), None]);
        app.hw = None;
        assert!(app.preset_rows().iter().all(|r| r.best.is_none()));
        app.s = Settings::default();
        let changes = app.preset_changes(profiles::Id::Optimized);
        assert!(changes.contains(&Change { key: "draw_scale".into(), name: "Draw distance", old: "F10 menu setting (100%)".into(), new: "90%".into() }), "{changes:?}");
        assert_eq!(app.changes_say(5), "5 settings change. Nothing changes until you apply it.");
        assert_eq!(app.changes_say(1), "1 setting changes. Nothing changes until you apply it.");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn configs_and_the_history_put_the_settings_back() {
        let (mut app, dir) = app("history");
        known(&mut app);
        for (key, value) in [("resolution", "1920x1080"), ("frame_rate", "60"), ("console", profiles::PS5_PRO), ("language", "pt-BR")] {
            app.set_choice(key, value);
        }
        app.watch_changes(app.s.clone(), 1.);
        let mix = app.s.clone();
        let now = app.history_rows()[0].clone();
        assert!(now.now && !now.differs && now.when == "Now");
        app.save_as(now.id, "Smooth driving", false).unwrap();
        assert_eq!(app.in_use_name(), "Smooth driving");
        assert_eq!(app.config_rows(), [ConfigRow { name: "Smooth driving".into(), summary: "60 FPS  \u{b7}  1920 \u{d7} 1080".into(), in_use: true }]);
        // A preset over it: the mix is a line to go back to.
        app.set_choice("console", "series-s");
        app.watch_changes(mix.clone(), 2.);
        app.set_profile(profiles::Id::High);
        app.watch_changes(app.s.clone(), 3.);
        let high = app.s.clone();
        let rows = app.history_rows();
        assert_eq!((rows.len(), rows[0].what.as_str(), rows[0].new.as_str()), (3, "Preset", "High Quality"));
        assert_eq!((rows[1].what.as_str(), rows[1].old.as_str(), rows[1].new.as_str()), ("Console", "PS5 Pro", "Xbox Series S"));
        app.go_back(rows[2].id);
        app.watch_changes(app.s.clone(), 4.);
        assert_eq!(app.s, mix, "with what the console holds, and nothing else touched");
        let rows = app.history_rows();
        assert_eq!(rows.iter().map(|r| r.now).collect::<Vec<_>>(), [false, false, true]);
        assert_eq!(app.in_use_name(), "Smooth driving");
        // Ctrl+Z and the history go to the same states: neither adds a line for the other.
        app.undo();
        app.watch_changes(app.s.clone(), 5.);
        assert_eq!(app.s, high);
        let rows = app.history_rows();
        assert_eq!((rows.len(), rows[0].now), (3, true));
        assert_eq!(app.in_use_name(), "High Quality");
        app.undo();
        app.watch_changes(app.s.clone(), 6.);
        assert!(app.history_rows()[1].now);
        // The config, applied: the same as gone back to.
        assert_eq!(app.config_changes("Smooth driving").len(), 1);
        app.apply_config("smooth driving");
        assert_eq!((&app.s, app.in_use_name().as_str()), (&mix, "Smooth driving"));
        app.rename_config("Smooth driving", "Calm").unwrap();
        assert_eq!(app.in_use_name(), "Calm");
        app.delete_config("Calm").unwrap();
        assert_eq!((app.in_use_name().as_str(), &app.s), ("Custom", &mix));
        assert_eq!(app.refused_says(Refused::Full), "There is room for 30 profiles. Delete one first.");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// An update, on a PC with settings of its own: nothing is applied before the player asks for it, whatever is
    /// learned of the PC, and with the best fit looked at. Nor on a new install.
    #[test]
    fn nothing_is_applied_without_a_click() {
        let settle = |app: &mut App| {
            app.news.entered = true;
            app.news.last_try = feed::now();
            app.trophies.steam_look = Some(channel().1);
            let ctx = egui::Context::default();
            fonts(&ctx);
            lumegx_hero::fonts::install_wordmark(&ctx);
            style(&ctx);
            let mut time = 0.;
            let mut frames = |app: &mut App, n: usize| {
                for _ in 0..n {
                    time += 0.3;
                    let was = app.s.clone();
                    let input = egui::RawInput { screen_rect: Some(area(0., 0., 1440., 900.)), time: Some(time), focused: true, ..Default::default() };
                    let mut out = ctx.run_ui(input, |ui| {
                        app.poll(&ctx);
                        app.shell(ui, &ctx);
                    });
                    out.textures_delta.clear();
                    app.watch_changes(was, time);
                }
            };
            for _ in 0..200 {
                frames(app, 1);
                if app.hw.is_some() && app.quick.pc.checker.check().is_some() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            assert!(app.hw.is_some(), "this PC was read");
            // And as if it were each of these.
            for gpu in ["AMD Radeon RX 5500 XT", "AMD Radeon RX 9070 XT", "NVIDIA GeForce RTX 4060"] {
                let hw = Hardware { gpu: gpu.into(), vram_gb: 8., driver: None, ..app.hw.clone().unwrap() };
                let (tx, rx) = channel();
                tx.send(hw).unwrap();
                app.hw_rx = Some(rx);
                frames(app, 3);
                assert_eq!(app.hw.as_ref().unwrap().gpu, gpu);
                app.open_best_fit();
                frames(app, 3);
                app.open_pc_check();
                frames(app, 3);
                app.close_pop();
            }
        };
        let (app, dir) = app("untouched");
        drop(app);
        let ini = dir.join("launcher.ini");
        let own = "console = series-x\r\nframe_rate = 60\r\nupscaler = fsr native\r\ntexture_detail = full\r\ndraw_scale = 60%\r\ncrowd_density = 125%\r\ntexture_step = done\r\nfuture_9 = kept\r\n";
        std::fs::write(&ini, own).unwrap();
        let before = Settings::load(&ini);
        let mut app = App::new(Root::at(&dir), Some("en".into()), None);
        settle(&mut app);
        assert_eq!(configs::values_of(&app.s), configs::values_of(&before));
        assert_eq!(std::fs::read_to_string(&ini).unwrap(), own, "the file itself is as it was");
        assert_eq!((app.in_use_name(), app.presets_said().in_use), ("Custom".to_owned(), "kept from before"));
        // The click, then.
        app.set_profile(profiles::Id::Balanced);
        assert_eq!(app.presets_said().in_use, "balanced");
        assert_eq!((app.s.get("draw_scale"), app.s.get("console")), ("keep", "series-x"));
        std::fs::remove_dir_all(&dir).unwrap();

        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(Root::at(&dir), Some("en".into()), None);
        let fresh = configs::values_of(&play::fresh(None));
        assert_eq!(configs::values_of(&app.s), fresh);
        settle(&mut app);
        assert_eq!(configs::values_of(&app.s), fresh);
        assert_eq!(app.presets_said().in_use, "custom");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_lines_time_is_short() {
        let now = 1_798_000_000;
        assert!(!short_time(now - 60, now).contains("  "), "today: the time alone");
        let earlier = short_time(now - 40 * 86_400, now);
        assert!(earlier.contains("  ") && !earlier.contains("2026"), "{earlier}");
        assert!(short_time(now - 400 * 86_400, now).contains("25"), "another year is said");
    }
}

#[cfg(test)]
mod paste_tests {
    use super::*;
    #[test]
    fn paste_button_requests_native_paste_and_field_accepts_text() {
        let dir = std::env::temp_dir().join(format!("vista-test-paste-{}", std::process::id()));
        let mut app = App::new(Root::at(&dir), Some("es".into()), Some(5));
        // The row's layout with its mark beside it (marks no longer show on a first open).
        app.highlights = Highlights::default();
        let ctx = egui::Context::default();
        fonts(&ctx);
        style(&ctx);
        let row = area(15., 25., 510., 54.);
        let pos = row.right_center() - vec2(34., 0.);
        let mut requested = false;
        for pressed in [None, Some(true), Some(false)] {
            let mut input = egui::RawInput::default();
            input.events.push(egui::Event::PointerMoved(pos));
            if let Some(pressed) = pressed {
                input.events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let mut out = ctx.run_ui(input, |ui| app.extra_field(ui, row));
            out.textures_delta.clear();
            requested |= out.viewport_output.values().any(|vp| {
                vp.commands
                    .iter()
                    .any(|cmd| matches!(cmd, egui::ViewportCommand::RequestPaste))
            });
        }
        assert!(requested);
        assert!(app.highlights.find(5, "extra").is_some());
        let mut input = egui::RawInput::default();
        let data = "LARP_MESH_SKIP_BINDS=0; LARP_CARD_TIMES=1";
        input.events.push(egui::Event::Paste(data.to_owned()));
        ctx.run_ui(input, |ui| app.extra_field(ui, row)).textures_delta.clear();
        assert_eq!(app.s.get("extra"), data);
    }
}

#[cfg(test)]
mod hidden_tests {
    use super::*;

    /// The quality page, drawn whole, does not show a hidden option in any language; its neighbour is there.
    #[test]
    fn a_hidden_option_is_not_on_the_page_in_any_language() {
        let dir = std::env::temp_dir().join(format!("vista-test-hidden-{}", std::process::id()));
        let mut app = App::new(Root::at(&dir), Some("en".into()), Some(3));
        app.highlights = Highlights::default();
        app.s.set("texture_memory", "800 MB");
        let ctx = egui::Context::default();
        fonts(&ctx);
        style(&ctx);
        for lang in [Lang::Es, Lang::En, Lang::Pt, Lang::Fr, Lang::Pl, Lang::Ru, Lang::De, Lang::Tr, Lang::ZhCn, Lang::ZhTw] {
            app.lang = lang;
            let mut texts = Vec::new();
            for _ in 0..3 {
                let input = egui::RawInput { screen_rect: Some(area(0., 0., 1200., 4000.)), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| app.page_quality(ui));
                out.textures_delta.clear();
                texts = out
                    .shapes
                    .into_iter()
                    .filter_map(|s| if let egui::Shape::Text(t) = s.shape { Some(t.galley.text().to_owned()) } else { None })
                    .collect();
            }
            assert!(texts.iter().any(|t| t == app.t("budget")), "{lang:?}: {texts:?}");
            assert!(!texts.iter().any(|t| t == app.t("texture_memory") || t == "800 MB"), "{lang:?}");
        }
    }
}
