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
    p.with_clip_rect(rect).text(pt, anchor, label, font, color);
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
    let h = p.ctx().animate_bool_with_time(key, hover, 0.2);
    p.rect_filled(r, 11., c::CARD().lerp_to_gamma(c::FIELD(), h));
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
fn monitor(p: &egui::Painter, pt: Pos2, mode: usize, tone: Color32) {
    let r = Rect::from_center_size(pt, vec2(42., 26.));
    p.rect_stroke(r, 4., Stroke::new(1.6, tone), StrokeKind::Inside);
    p.line_segment(
        [pt + vec2(0., 13.), pt + vec2(0., 17.)],
        Stroke::new(2., tone),
    );
    p.line_segment(
        [pt + vec2(-8., 17.), pt + vec2(8., 17.)],
        Stroke::new(2., tone),
    );
    let rect = if mode == 0 {
        r.shrink(4.)
    } else if mode == 1 {
        r.shrink(2.)
    } else {
        r.shrink2(vec2(9., 6.))
    };
    linear(
        p,
        rect,
        tone.gamma_multiply(0.22),
        tone.gamma_multiply(0.7),
        false,
    );
    if mode == 2 {
        p.rect_stroke(rect, 1., Stroke::new(1., tone), StrokeKind::Inside);
        p.hline(rect.x_range(), rect.top() + 3., Stroke::new(1., tone));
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
        let card = |vram_gb| Hardware { gpu: "AMD Radeon RX 5600 XT".into(), vram_gb, screen_w: 1920, screen_h: 1080, hz: 60, ram_gb: 16., cpu_cores: 8, cpu_threads: 16, card_refused: false, refused: Vec::new(), too_old: None, driver: None };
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
        for key in ["small_card_upscaler", "small_card_framegen", "rec_small_card"] {
            let all: std::collections::HashSet<_> = Lang::ALL.iter().map(|&l| text(l, key)).collect();
            assert_eq!(all.len(), Lang::ALL.len(), "{key}");
            assert!(!all.contains(key));
        }
    }
}

#[cfg(test)]
mod rebar_check {
    use super::*;

    /// Status says how ReBAR stands, with what to do about it above; the button is Developer Mode's alone.
    #[test]
    fn it_is_told_in_status_with_what_to_do() {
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
                    app.rebar_hint(ui);
                    app.status(ui);
                });
                out.textures_delta.clear();
                texts = out.shapes.into_iter().filter_map(|s| if let egui::Shape::Text(t) = s.shape { Some(t.galley.text().to_owned()) } else { None }).collect();
            }
            let shown = |t: &str| texts.iter().any(|x| x == t);
            assert_eq!(shown(app.t("st_rebar")), told.is_some(), "{told:?}");
            assert_eq!(shown(app.t("b_open")), told == Some(Rebar::DeveloperMode), "{told:?}");
            assert_eq!(shown(app.t("rebar_unchecked")), told == Some(Rebar::Unchecked), "{told:?}");
            if let Some(advice) = told.as_ref().and_then(|t| t.advice(Lang::En)) {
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
            app.cache_hint(ui);
            app.status(ui);
        });
        out.textures_delta.clear();
        out.shapes.into_iter().filter_map(|s| if let egui::Shape::Text(t) = s.shape { Some((t.galley.text().to_owned(), t.pos)) } else { None }).collect()
    }

    /// The line is there only for a large cache, says what is old, and its button asks: the old ones
    /// first, all of them only by its own question. No look runs in the window's own thread.
    #[test]
    fn a_large_cache_has_a_line_with_a_question_and_nothing_goes_by_itself() {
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
            (Size { all: 3 * GB, old: GB }, None, true),
            (Size { all: 9 * GB, old: 0 }, Some("Shader cache: about 9.0 GB"), false),
            (Size { all: 5 * GB, old: 3 * GB }, Some("Shader cache: about 5.0 GB, of which about 3.0 GB are no longer needed"), true),
        ] {
            app.dialogs.clear();
            app.cache = Some(services::CacheLook { filled: true, size: Some(size), free: None });
            texts(&ctx, &mut app, None);
            let shown = texts(&ctx, &mut app, None);
            assert_eq!(shown.iter().find(|(t, _)| t.contains("GB")).map(|(t, _)| t.as_str()), line);
            assert!(app.cache_rx.is_none(), "known: not looked at again");
            let button = shown.iter().find(|(t, _)| t == app.t("b_clear")).map(|&(_, pos)| pos);
            assert_eq!(button.is_some(), line.is_some());
            if let Some(pos) = button {
                texts(&ctx, &mut app, Some(pos + vec2(4., 4.)));
                assert_eq!(app.dialogs.len(), 1, "the button asks");
                assert!(app.task.is_none(), "and nothing goes before the answer");
                app.dialogs.clear();
            }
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
            ctx.run_ui(input, |ui| app.rate_slider(ui, area(20., 20., 708., 64.))).textures_delta.clear();
        };
        let button = |x: f32, pressed| egui::Event::PointerButton { pos: pos2(x, 50.), button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let moved = |x: f32| egui::Event::PointerMoved(pos2(x, 50.));
        frame(&mut app, vec![]);
        assert_eq!(app.s.get("frame_generation"), "off", "drawn, not changed");
        // "Auto 30", the first button: from 182 on, 66 wide.
        frame(&mut app, vec![moved(215.)]);
        frame(&mut app, vec![button(215., true)]);
        frame(&mut app, vec![button(215., false)]);
        assert_eq!(app.s.get("frame_generation"), "mvfg auto 30");
        // The track: held at its start, dragged past its end.
        frame(&mut app, vec![moved(424.)]);
        frame(&mut app, vec![button(424., true)]);
        frame(&mut app, vec![moved(440.)]);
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
            ctx.run_ui(input, |ui| app.cap_slider(ui, area(20., 20., 708., 64.))).textures_delta.clear();
        };
        let button = |x: f32, pressed| egui::Event::PointerButton { pos: pos2(x, 50.), button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let moved = |x: f32| egui::Event::PointerMoved(pos2(x, 50.));
        // (A held key comes as presses that repeat.)
        let key = |key, repeat| egui::Event::Key { key, physical_key: None, pressed: true, repeat, modifiers: Default::default() };
        frame(&mut app, vec![]);
        assert_eq!(app.s.get("real_frame_cap"), "off", "drawn, not changed");
        // The track: from 282 to 702. Held at its start, dragged past its end and back.
        frame(&mut app, vec![moved(284.)]);
        frame(&mut app, vec![button(284., true)]);
        frame(&mut app, vec![moved(790.)]);
        assert_eq!(app.s.get("real_frame_cap"), "60");
        frame(&mut app, vec![moved(200.)]);
        assert_eq!(app.s.get("real_frame_cap"), "off");
        frame(&mut app, vec![button(200., false)]);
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
        assert_eq!(seen.iter().filter(|(t, _)| t == "67%").count(), 2, "its value and its mark: {seen:?}");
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
            let all: std::collections::HashSet<_> = Lang::ALL.iter().map(|&l| text(l, key)).collect();
            assert_eq!(all.len(), Lang::ALL.len(), "{key}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
/// What a slider over a row of places is ([`App::track`]).
struct Track {
    id: &'static str,
    /// The keys of its name and of the text beside the mouse.
    label: &'static str,
    note: &'static str,
    glyph: &'static str,
    /// The last place; the first is 0.
    end: u32,
    /// The first place is off.
    off: bool,
    /// The places marked under the track, and their names.
    marks: Vec<(u32, String)>,
}
impl App {
    /// The one accent of every settings page.
    fn color(&self) -> Color32 {
        c::CORAL()
    }
    fn group(&self, ui: &mut egui::Ui, name: &str) {
        let r = slot(ui, 28.);
        let p = ui.painter();
        let a = self.color();
        let t = txt(
            p,
            r.left_center(),
            &name.to_uppercase(),
            face("head", 13.),
            a,
        );
        p.hline(
            t.right() + 14.0..=r.right(),
            r.center().y,
            Stroke::new(1., c::LINE()),
        );
    }
    fn pad(&self, ui: &mut egui::Ui) {
        ui.add_space(7.);
    }
    /// MVFG's rate: the frame rates to reach as buttons, and every multiplier from 1.1x to 4x on a track.
    fn rate_slider(&mut self, ui: &egui::Ui, r: Rect) {
        let tone = self.color();
        let p = ui.painter();
        // (Empty with frame generation off: then the first press here turns it on.)
        let mut rate = self.s.get("frame_generation").strip_prefix("mvfg ").unwrap_or_default().to_owned();
        let whole = ui.interact(r, ui.scope_id().with("fg_rate"), Sense::hover());
        panel(p, r, tone, false, whole.contains_pointer());
        whole.on_hover_text(self.t("fg_rate_note"));
        let cy = r.center().y;
        center(p, pos2(r.left() + 26., cy), "\u{e9e9}", icon(15.), tone);
        let x = r.left() + 50.;
        fit(p, area(x, cy - 21., 104., 18.), Align2::LEFT_CENTER, self.t("fg_rate"), face("semibold", 12.5), c::SUB());
        let value = area(x, cy - 2., 104., 24.);
        let mut left = x + 112.;
        for fps in play::FG_TARGETS {
            let chip = area(left, cy - 15., 66., 30.);
            left = chip.right() + 7.;
            let res = hit(ui, chip, ("fg_target", fps));
            let to = format!("auto {fps}");
            if res.clicked() {
                rate.clone_from(&to);
            }
            let on = rate == to;
            p.rect_filled(chip, 15., if on { tone } else { c::FIELD().lerp_to_gamma(tone, 0.25 * ease_hover(&res)) });
            fit(p, chip.shrink2(vec2(6., 0.)), Align2::CENTER_CENTER, &format!("Auto {fps}"), face("semibold", 12.5), if on { c::BASE() } else { c::WHITE });
        }
        let track = Rect::from_min_max(pos2(left + 20., cy - 7.), pos2(r.right() - 26., cy - 2.));
        let (first, last) = (*play::FG_TENTHS.start(), *play::FG_TENTHS.end());
        let place = |n: u32| track.left() + track.width() * (n - first) as f32 / (last - first) as f32;
        let grab = ui.interact(track.expand2(vec2(12., 18.)), ui.scope_id().with("fg_times"), Sense::click_and_drag());
        if (grab.dragged() || grab.clicked()) && let Some(at) = grab.interact_pointer_pos() {
            let share = ((at.x - track.left()) / track.width()).clamp(0., 1.);
            rate = play::fg_times(first + (share * (last - first) as f32).round() as u32);
        }
        let grab = grab.on_hover_cursor(egui::CursorIcon::PointingHand);
        let f = ease_hover(&grab);
        let times = play::fg_tenths(&rate);
        p.rect_filled(track, 2.5, c::OFF());
        // The whole multipliers and the least one marked under the track.
        for n in [first, 20, 30, last] {
            let on = times == Some(n);
            center(p, pos2(place(n), track.bottom() + 15.), &play::fg_times(n).replace('x', "\u{d7}"), face("semibold", 11.), if on { c::WHITE } else { c::SUB() });
        }
        // With a target the track waits: a grey knob at its start.
        let at = place(times.unwrap_or(first));
        if times.is_some() {
            p.rect_filled(Rect::from_min_max(track.min, pos2(at, track.bottom())), 2.5, tone);
        }
        let knob = pos2(at, track.center().y);
        p.circle_filled(knob, 8. + 1.5 * f, if times.is_some() { tone } else { c::OFF() });
        p.circle_filled(knob, 5.5 + 1.5 * f, if times.is_some() { c::WHITE } else { c::SUB() });
        let shown = if rate.is_empty() { self.t("v_off_f").to_owned() } else { rate.replace('x', "\u{d7}").replace("auto", "Auto") };
        fit(p, value, Align2::LEFT_CENTER, &shown, face("head", 16.), c::WHITE);
        let choice = format!("mvfg {rate}");
        if !rate.is_empty() && choice != self.s.get("frame_generation") {
            self.s.set("frame_generation", &choice);
        }
    }
    /// The real frame cap: off at the track's start, then every rate from 15 to 60.
    fn cap_slider(&mut self, ui: &egui::Ui, r: Rect) {
        const KEY: &str = "real_frame_cap";
        // Its place on the track, 0 for off.
        let (first, last) = (*play::REAL_CAPS.start(), *play::REAL_CAPS.end());
        let was = self.s.get(KEY).parse::<u32>().map_or(0, |n| n.clamp(first, last) - first + 1);
        let off = self.t("v_off_f");
        let mut marks = vec![(0, off.to_owned())];
        marks.extend([20, 30, 40, 50, 60].map(|n| (n - first + 1, n.to_string())));
        let track = Track { id: "real_cap", label: "real_cap", note: "real_cap_note", glyph: "\u{e9d9}", end: last - first + 1, off: true, marks };
        let shown = |at| if at == 0 { off.to_owned() } else { format!("{} FPS", first + at - 1) };
        let at = self.track(ui, r, &track, was, shown);
        if at != was {
            self.s.set(KEY, if at == 0 { "off".to_owned() } else { (first + at - 1).to_string() });
        }
    }
    /// The upscaler's render size in percent, the same value as the list over it has: a mode moves the slider, and off
    /// the modes' marks the list reads custom. Not there with the game's own anti-aliasing.
    fn size_slider(&mut self, ui: &mut egui::Ui) {
        let Some((kind, percent)) = self.s.get("upscaler").split_once(' ').and_then(|(kind, mode)| Some((kind.to_owned(), profiles::mode_percent(mode)?))) else {
            return;
        };
        let r = slot(ui, 64.);
        let (first, last) = (*profiles::PERCENTS.start(), *profiles::PERCENTS.end());
        let marks = profiles::MODE_PERCENTS.map(|n| (n - first, format!("{n}%"))).to_vec();
        let track = Track { id: "render_size", label: "render_size", note: "render_size_note", glyph: "\u{e740}", end: last - first, off: false, marks };
        let at = self.track(ui, r, &track, percent - first, |at| format!("{}%", first + at));
        if at + first != percent {
            self.s.set("upscaler", format!("{kind} {}", profiles::mode_at(first + at)));
        }
    }
    /// A slider with a place for every value, `was` the one it has; the one it is moved to. Dragged or pressed with
    /// the mouse, and one step at a time by the arrow keys, which repeat while held.
    fn track(&self, ui: &egui::Ui, r: Rect, of: &Track, was: u32, shown: impl Fn(u32) -> String) -> u32 {
        let tone = self.color();
        let p = ui.painter();
        let end = of.end;
        let mut at = was;
        let whole = ui.interact(r, ui.scope_id().with(of.id), Sense::hover());
        panel(p, r, tone, false, whole.contains_pointer());
        whole.on_hover_text(self.t(of.note));
        let cy = r.center().y;
        center(p, pos2(r.left() + 26., cy), of.glyph, icon(15.), tone);
        let x = r.left() + 50.;
        fit(p, area(x, cy - 21., 190., 18.), Align2::LEFT_CENTER, self.t(of.label), face("semibold", 12.5), c::SUB());
        let track = Rect::from_min_max(pos2(x + 212., cy - 7.), pos2(r.right() - 26., cy - 2.));
        let place = |n: u32| track.left() + track.width() * n as f32 / end as f32;
        let grab = ui
            .interact(track.expand2(vec2(12., 18.)), ui.scope_id().with((of.id, "track")), Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if grab.dragged() || grab.clicked() {
            grab.request_focus();
            if let Some(to) = grab.interact_pointer_pos() {
                at = (((to.x - track.left()) / track.width()).clamp(0., 1.) * end as f32).round() as u32;
            }
        }
        if grab.has_focus() {
            // Else the arrows would go on to the next control.
            ui.memory_mut(|m| m.set_focus_lock_filter(grab.id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
            let (up, down) = ui.input(|i| (i.num_presses(egui::Key::ArrowRight) as u32, i.num_presses(egui::Key::ArrowLeft) as u32));
            at = (at + up).saturating_sub(down).min(end);
        }
        p.rect_filled(track, 2.5, c::OFF());
        for (n, name) in &of.marks {
            center(p, pos2(place(*n), track.bottom() + 15.), name, face("semibold", 11.), if at == *n { c::WHITE } else { c::SUB() });
        }
        let lit = at > 0 || !of.off;
        let knob = pos2(place(at), track.center().y);
        p.rect_filled(Rect::from_min_max(track.min, pos2(knob.x, track.bottom())), 2.5, tone);
        let f = ease_hover(&grab).max(if grab.has_focus() { 1. } else { 0. });
        p.circle_filled(knob, 8. + 1.5 * f, if lit { tone } else { c::OFF() });
        p.circle_filled(knob, 5.5 + 1.5 * f, if lit { c::WHITE } else { c::SUB() });
        fit(p, area(x, cy - 2., 190., 24.), Align2::LEFT_CENTER, &shown(at), face("head", 16.), c::WHITE);
        at
    }
    fn choose(
        &mut self,
        ui: &egui::Ui,
        r: Rect,
        key: &str,
        (label, note): (&str, &str),
        gl: &str,
        enabled: bool,
    ) {
        let tone = self.color();
        let p = ui.painter();
        let val = self.label_of(key, self.s.get(key));
        let res = if enabled {
            hit(ui, r, ("choose", key))
        } else {
            ui.interact(r, ui.scope_id().with(key), Sense::hover())
        };
        let popup = egui::Popup::menu(&res).width(r.width().max(245.));
        panel(
            p,
            r,
            tone,
            false,
            enabled && (res.hovered() || popup.is_open()),
        );
        let cy = r.center().y;
        center(
            p,
            pos2(r.left() + 26., cy),
            gl,
            icon(15.),
            if enabled { tone } else { c::DIM() },
        );
        let x = r.left() + 50.;
        let w = r.width() - x + r.left() - 32.;
        fit(
            p,
            area(x, cy - 21., w + 17., 18.),
            Align2::LEFT_CENTER,
            self.t(label),
            face("semibold", 12.5),
            c::SUB(),
        );
        fit(
            p,
            area(x, cy - 2., w, 24.),
            Align2::LEFT_CENTER,
            &val,
            face("head", 16.),
            if enabled { c::WHITE } else { c::DIM() },
        );
        center(p, pos2(r.right() - 18., cy), "\u{e70d}", icon(8.), c::SUB());
        if !note.is_empty() {
            res.clone().on_hover_text(self.t(note));
        }
        if enabled {
            popup.show(|ui| self.choice_list(ui, key, (r.width() - 16.).max(230.)));
        }
    }
    /// The choices of `key` as a popup lists them: a press takes one.
    fn choice_list(&mut self, ui: &mut egui::Ui, key: &str, wide: f32) {
        let choices = self.choices(key);
        ui.set_min_width(wide);
        ui.spacing_mut().button_padding = vec2(10., 6.);
        egui::ScrollArea::vertical().max_height(275.).show(ui, |ui| {
            for (v, n) in choices.0.iter().zip(choices.1.iter()) {
                // (Its name says where to get it.)
                let there = !(key == "frame_generation" && v == play::HELIX_FG) || play::has_helix_fg(self.root.layer.as_ref());
                let row = ui.add_enabled_ui(there, |ui| ui.selectable_label(v == self.s.get(key), RichText::new(n).font(body())));
                if row.inner.clicked() {
                    self.set_choice(key, v);
                    if v == play::HELIX_FG {
                        play::helix_fg_anew(&self.s, self.root.layer.as_ref());
                    }
                    ui.close();
                    ui.ctx().request_repaint();
                }
            }
        });
    }
    fn switch(&mut self, ui: &egui::Ui, r: Rect, key: &str, title: &str, note: &str, gl: &str) {
        let on = self.s.on(key);
        self.switch_value(ui, r, key, title, note, gl, on);
    }

    /// [`Self::switch`] showing `on`, which may differ from the choice kept: only a click changes that.
    fn switch_value(&mut self, ui: &egui::Ui, r: Rect, key: &str, title: &str, note: &str, gl: &str, mut on: bool) {
        let p = ui.painter();
        let a = self.color();
        let feature = self.highlights.find(self.page, key);
        // Keep dismissal and the toggle in separate hit targets.
        let mut main = r;
        let mut toggle_clicked = false;
        let mut toggle_hovered = false;
        if let Some(f) = feature {
            let badge = f.badge(r, self.lang);
            main.max.x = badge.left() - 5.;
            let mut right = r;
            right.min.x = badge.right() + 5.;
            let toggle = hit(ui, right, ("toggle", key)).on_hover_text(self.t(note));
            toggle_clicked = toggle.clicked();
            toggle_hovered = toggle.hovered();
        }
        let res = hit(ui, main, ("switch", key)).on_hover_text(self.t(note)).on_disabled_hover_text(self.t(note));
        if res.clicked() || toggle_clicked {
            on = !on;
            self.s.set(key, if on { "on" } else { "off" });
        }
        panel(p, r, a, false, res.hovered() || toggle_hovered);
        let cy = r.center().y;
        center(
            p,
            pos2(r.left() + 25., cy),
            gl,
            icon(15.),
            if on { a } else { c::SUB() },
        );
        let title_width = if feature.is_some() { main.width() - 54. } else { r.width() - 116. };
        if p.layout_no_wrap(self.t(title).into(), face("semibold", 12.), c::WHITE)
            .size()
            .x
            > title_width
        {
            let galley = p.layout(
                self.t(title).into(),
                face("semibold", 12.5),
                c::WHITE,
                title_width,
            );
            p.galley(
                pos2(r.left() + 48., cy - galley.size().y / 2.),
                galley,
                c::WHITE,
            );
        } else {
            fit(
                p,
                area(r.left() + 48., cy - 18., title_width, 21.),
                Align2::LEFT_CENTER,
                self.t(title),
                face("semibold", 14.5),
                c::WHITE,
            );
            txt(
                p,
                pos2(r.left() + 48., cy + 11.),
                if on { self.t("on") } else { self.t("off") },
                desc(),
                if on { a } else { c::SUB() },
            );
        }
        let sw = area(r.right() - 53., cy - 10., 38., 20.);
        p.rect_filled(sw, 10., if on { a } else { c::FIELD_LINE() });
        p.circle_filled(
            pos2(
                if on {
                    sw.right() - 10.
                } else {
                    sw.left() + 10.
                },
                cy,
            ),
            7.,
            if on { c::BASE() } else { c::WHITE },
        );
        if let Some(feature) = feature {
            self.show_feature(ui, r, feature);
        }
    }
    fn action(
        &self,
        ui: &egui::Ui,
        r: Rect,
        id: &str,
        (name, desc): (&str, &str),
        gl: &str,
        ready: bool,
    ) -> bool {
        let p = ui.painter();
        let tone = self.color();
        let hit = if ready {
            hit(ui, r, ("action", id))
        } else {
            ui.interact(r, ui.scope_id().with(id), Sense::hover())
        };
        let h = hit.hovered() && ready;
        panel(p, r, tone, false, h);
        let at = pos2(r.left() + 28., r.center().y);
        p.rect_filled(
            Rect::from_center_size(at, vec2(34., 34.)),
            9.,
            tone.gamma_multiply(0.10),
        );
        center(p, at, gl, icon(14.), if ready { tone } else { c::DIM() });
        let x = r.left() + 57.;
        fit(
            p,
            area(x, at.y - 21., r.width() - 87., 24.),
            Align2::LEFT_CENTER,
            name,
            face("semibold", 15.5),
            if ready { c::WHITE } else { c::SUB() },
        );
        let short = if id == "suggest"
            && let Some(h) = &self.hw
        {
            format!(
                "{}   ·   {:.0} GB   ·   {} × {}   ·   {} Hz",
                h.gpu, h.vram_gb, h.screen_w, h.screen_h, h.hz
            )
        } else {
            desc.to_string()
        };
        fit(
            p,
            area(x, at.y + 2., r.width() - 87., 20.),
            Align2::LEFT_CENTER,
            &short,
            face("semibold", 12.),
            c::SUB(),
        );
        center(
            p,
            pos2(r.right() - 18., at.y),
            "\u{e76c}",
            icon(9.),
            if h { tone } else { c::SUB() },
        );
        hit.on_hover_text(desc).clicked() && ready
    }
    /// What PS5 Pro is, and that its ray-traced shadows are left out where they are.
    fn ps5_tip(&self) -> String {
        let tip = self.t("prof_ps5pro_tip");
        if self.profile_host().rt { tip.to_owned() } else { format!("{tip}\n\n{}", self.t("prof_no_rt")) }
    }
    /// Draw the console illustration without changing the card's hit area or selection tint.
    fn console_art(&mut self, p: &egui::Painter, pt: Pos2, value: &str, tone: Color32) {
        let column = match value {
            "series-s" => 0.,
            "series-x" => 1.,
            profiles::PS5_PRO => 2.,
            _ => return,
        };
        // The three 64-point SVGs are exported at 2× into one transparent PNG (S, X, Pro).
        let sheet = self.console_icons.get_or_insert_with(|| {
            let im = image::load_from_memory(include_bytes!("../assets/console/picker.png"))
                .expect("embedded console illustrations")
                .into_rgba8();
            p.ctx().load_texture(
                "console picker",
                egui::ColorImage::from_rgba_unmultiplied(
                    [im.width() as usize, im.height() as usize],
                    im.as_raw(),
                ),
                egui::TextureOptions::LINEAR,
            )
        });
        p.circle_filled(pt, 35., tone.gamma_multiply(0.08));
        p.image(
            sheet.id(),
            Rect::from_center_size(pt, vec2(64., 64.)),
            Rect::from_min_max(pos2(column / 3., 0.), pos2((column + 1.) / 3., 1.)),
            Color32::WHITE,
        );
    }
    fn options(&mut self, ui: &mut egui::Ui, key: &str, items: &[(&str, &str, &str)], tip: &str) {
        let wide = key == "console";
        let r = slot(
            ui,
            if wide {
                98.
            } else if key == "frame_rate" {
                62.
            } else {
                92.
            },
        );
        let a = self.color();
        for (i, (value, label, sub)) in items.iter().enumerate() {
            let tile = cell(r, i, items.len());
            let p = ui.painter();
            let ps5 = *value == profiles::PS5_PRO;
            let res = hit(ui, tile, (key, i)).on_hover_text(if ps5 { self.ps5_tip() } else { tip.to_owned() });
            if res.clicked() {
                self.set_choice(key, value);
            }
            let on = self.s.get(key) == *value;
            let col = if on { a } else { c::SUB() };
            let pt = tile.center();
            panel(p, tile, a, on, res.hovered());
            if wide {
                // Three across: in a small window the picture keeps its room and the texts shrink.
                let art = (tile.width() * 0.16).max(35.);
                self.console_art(
                    &p.with_clip_rect(tile.intersect(p.clip_rect())),
                    pos2(tile.left() + art, pt.y + 2.),
                    value,
                    col,
                );
                let x = tile.left() + (tile.width() * 0.31).max(art + 27.);
                fit(
                    p,
                    area(x, pt.y - 27., tile.right() - x - 19., 33.),
                    Align2::LEFT_CENTER,
                    label,
                    face("head", if tile.width() < 200. { 14. } else { 20. }),
                    c::WHITE,
                );
                fit(
                    p,
                    area(x, pt.y + 6., tile.right() - x - 9., 19.),
                    Align2::LEFT_CENTER,
                    sub,
                    face("semibold", 13.),
                    col,
                );
            } else if key == "frame_rate" {
                let base = pt + vec2(-47., 9.);
                for j in 0..5 {
                    let bh = (j + 1) as f32 * 4.;
                    p.rect_filled(
                        area(base.x + j as f32 * 5., base.y - bh, 3., bh),
                        1.,
                        if j <= i + 2 { col } else { c::FIELD_LINE() },
                    );
                }
                txt(p, pos2(pt.x - 14., pt.y), label, face("head", 18.), c::TEXT());
            } else {
                let at = pt - vec2(0., 14.);
                if key == "window_mode" {
                    monitor(p, at, i, col);
                } else {
                    center(p, at, sub, icon(21.), col);
                }
                fit(
                    p,
                    area(tile.left() + 9., pt.y + 8., tile.width() - 18., 26.),
                    Align2::CENTER_CENTER,
                    label,
                    face("semibold", 15.),
                    c::WHITE,
                );
            }
        }
        self.pad(ui);
    }
    fn page_game(&mut self, ui: &mut egui::Ui) {
        if let Check::New(r) = &self.check {
            let tag = fmt(self.t("home_upd"), &[&r.version_text()]);
            let rect = slot(ui, 64.);
            if self.action(
                ui,
                rect,
                "upd",
                (&tag,
                self.t("home_upd_note")),
                "\u{e895}",
                self.task.is_none(),
            ) {
                self.on_update();
            }
        }
        self.group(ui, self.t("game_folder"));
        let mut dir = self.s.get("game_dir").to_owned();
        let row = slot(ui, 48.);
        let p = ui.painter();
        panel(p, row, self.color(), false, false);
        center(
            p,
            pos2(row.left() + 24., row.center().y),
            "\u{e8b7}",
            icon(14.),
            self.color(),
        );
        let browse_rect = area(row.right() - 117., row.top() + 6., 110., 36.);
        let res = hit(ui, browse_rect, "browse").on_hover_text(self.t("browse_desc"));
        p.rect_filled(
            browse_rect,
            7.,
            if res.hovered() {
                c::FIELD_HOVER()
            } else {
                c::FIELD()
            },
        );
        center(
            p,
            browse_rect.center(),
            self.t("browse"),
            face("semibold", 13.),
            c::TEXT(),
        );
        let browse = res.clicked();
        ui.put(
            area(row.left() + 46., row.top() + 7., row.width() - 173., 34.),
            egui::TextEdit::singleline(&mut dir)
                .frame(egui::Frame::NONE)
                .align(Align2::LEFT_CENTER)
                .font(body())
                .desired_width(row.width() - 173.),
        );
        if dir != self.s.get("game_dir") {
            // As typed: a `\` taken off its end could never be typed on from.
            self.s.set("game_dir", dir.replace(['\r', '\n', '\0'], ""));
        }
        if browse {
            self.pick_game_folder();
        }
        self.pad(ui);
        self.group(ui, self.t("grp_status"));
        self.rebar_hint(ui);
        self.cache_hint(ui);
        self.status(ui);
        if let Some(found) = self.hw.as_ref().and_then(|hw| hw.driver.clone()) {
            ui.add_space(8.);
            let word = match found.level {
                drivers::Level::TooOld => self.t("drv_too_old"),
                drivers::Level::Old => self.t("drv_old"),
                drivers::Level::Recent => self.t("drv_recent"),
                drivers::Level::Unknown => "",
            };
            let line = [found.driver.maker.name(), &found.version(), word].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("   ·   ");
            let row = slot(ui, 65.);
            if self.action(ui, row, "driver", (self.t("drv_name"), &line), "\u{e7f4}", true) {
                paths::open(found.driver.maker.page());
            }
        }
        self.pad(ui);
        self.group(ui, self.t("console"));
        self.options(
            ui,
            "console",
            &[
                (
                    "series-s",
                    "Xbox Series S",
                    self.tr(
                        "Menor consumo de memoria",
                        "Menor uso de memória",
                        "Lower memory use",
                    ),
                ),
                (
                    "series-x",
                    "Xbox Series X",
                    self.tr(
                        "Mayor detalle gráfico",
                        "Mais detalhes gráficos",
                        "Higher visual detail",
                    ),
                ),
                (
                    profiles::PS5_PRO,
                    "PS5 Pro",
                    self.tr("Sombras trazadas", "Sombras com ray tracing", "Ray-traced shadows"),
                ),
            ],
            self.t("console_note"),
        );
        let row = slot(ui, 70.);
        self.choose(ui, row, "language", ("game_language", "game_language_note"), "\u{e774}", true);
    }
    /// A quiet line above Status with what there is to say, and a button where `button` names one:
    /// whether it was clicked.
    fn quiet_line(&self, ui: &mut egui::Ui, text: String, button: Option<(&str, &str, f32)>) -> Option<egui::Response> {
        let wide = button.map_or(0., |b| b.2);
        let galley = ui.painter().layout(text, desc(), c::BANNER_TEXT(), ui.available_width() - 44. - wide - 24.);
        let r = slot(ui, (galley.size().y + 22.).max(48.));
        let p = ui.painter();
        panel(p, r, self.color(), false, false);
        center(p, pos2(r.left() + 20., r.center().y), "\u{e946}", icon(12.), c::SUB());
        p.galley(pos2(r.left() + 39., r.center().y - galley.size().y / 2.), galley, c::BANNER_TEXT());
        let (id, label, wide) = button?;
        let open = area(r.right() - wide - 7., r.center().y - 17., wide, 34.);
        let res = hit(ui, open, id);
        p.rect_filled(open, 7., if res.hovered() { c::FIELD_HOVER() } else { c::FIELD() });
        center(p, open.center(), label, face("semibold", 13.), c::TEXT());
        Some(res)
    }
    /// A quiet line where the shader cache has become large, with the button that asks what to delete.
    /// Nothing is deleted by itself. Takes no room elsewhere.
    fn cache_hint(&mut self, ui: &mut egui::Ui) {
        self.look_at_cache(ui.ctx());
        let Some(look) = self.cache.filter(|_| self.task.is_none()) else { return };
        let Some(size) = look.size.filter(|s| s.worth_a_word(look.free)) else { return };
        let text = format!("{}: {}", self.t("st_cache"), self.cache_words(&size));
        if self.quiet_line(ui, text, Some(("clear_cache", self.t("b_clear"), 104.))).is_some_and(|res| res.clicked()) {
            self.ask_clear();
        }
    }
    /// A quiet line where ReBAR is not in use, with what to do about it; where that is Windows' Developer
    /// Mode, a button to Windows' own page for it (see `system::rebar`). Takes no room elsewhere.
    fn rebar_hint(&mut self, ui: &mut egui::Ui) {
        let back = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::WindowFocused(true))));
        let extra = self.s.get("extra");
        // (The card is read on a thread of its own, and may be known only later.)
        let card = self.hw.as_ref().map_or("", |h| h.gpu.as_str());
        let by = format!("{extra}\n{card}");
        if back || self.rebar.as_ref().is_none_or(|(_, was)| *was != by) {
            let log = self.root.layer.as_ref().and_then(services::log_head);
            self.rebar = Some((system::rebar(log.as_deref(), extra, card), by));
        }
        let Some((Some(rebar), _)) = &self.rebar else { return };
        let Some(advice) = rebar.advice(self.lang) else { return };
        let button = (*rebar == system::Rebar::DeveloperMode).then(|| ("developer_mode", self.t("b_open"), 84.));
        let res = self.quiet_line(ui, advice, button).map(|res| res.on_hover_text("ms-settings:developers"));
        if res.is_some_and(|res| res.clicked()) {
            paths::open("ms-settings:developers");
        }
    }
    fn status(&mut self, ui: &mut egui::Ui) {
        let layer = self.root.layer.clone();
        let l = layer.as_ref();
        self.look_at_cache(ui.ctx());
        #[derive(Clone, Copy, PartialEq)]
        enum Dot {
            Good,
            /// Not here, and nothing chosen needs it: an offer, not a problem.
            Offer,
            Warn,
            Bad,
        }
        // A set that is not here: a warning only when a choice asks for it.
        let absent = |needed: bool| if needed { Dot::Warn } else { Dot::Offer };
        let upscaler = play::missing_upscaler(&self.s, l);
        let dlss_chosen = self.s.get("upscaler").starts_with("dlss ");
        let mut rows: Vec<(&str, Dot, String, String, Option<deps::Set>)> = Vec::new();
        let found = self.t("found").to_owned();
        // A set that is there: found, or, when its DLLs are not the ones fetched (see
        // `deps::swapped`), which files differ and a click to put the checked ones back.
        let there = |key: &'static str, set: deps::Set, path: String| match self.swaps.iter().find(|(s, _)| *s == set) {
            None => (key, Dot::Good, found.clone(), path, None),
            Some((_, w)) => (
                key,
                Dot::Warn,
                self.t(if w.publisher { "dll_other_version" } else { "dll_replaced" }).to_owned(),
                format!("{}\n{path}", w.files.join(", ")),
                Some(set),
            ),
        };
        match l {
            Some(layer) => rows.push((
                "st_layer",
                Dot::Good,
                found.clone(),
                layer.exe.display().to_string(),
                None,
            )),
            None => rows.push((
                "st_layer",
                Dot::Bad,
                self.t("not_found").to_owned(),
                String::new(),
                None,
            )),
        }
        // Not Windows: said near the top, as what fails there is another matter.
        if let Some(wine) = larp_core::wine::mark() {
            rows.push(("st_wine", Dot::Good, wine.to_owned(), wine.to_owned(), None));
        }
        if play::has_agility(l) {
            rows.push(there(
                "st_agility",
                deps::Set::Agility,
                l.map(|l| {
                    l.bin
                        .join("D3D12")
                        .join("D3D12Core.dll")
                        .display()
                        .to_string()
                })
                .unwrap_or_default(),
            ));
        } else {
            rows.push((
                "st_agility",
                Dot::Bad,
                self.t("agility_missing").to_owned(),
                String::new(),
                Some(deps::Set::Agility),
            ));
        }
        if play::has_fsr(l) {
            rows.push(there(
                "st_fsr",
                deps::Set::Fsr,
                l.map(|l| l.bin.join("fsr").display().to_string())
                    .unwrap_or_default(),
            ));
        } else {
            rows.push((
                "st_fsr",
                absent(upscaler.is_some() || self.s.get("frame_generation").starts_with("fsr ")),
                self.t("fsr_missing").to_owned(),
                String::new(),
                Some(deps::Set::Fsr),
            ));
        }
        if self.has_rtx {
            if play::has_dlss(l) {
                rows.push(there(
                    "st_dlss",
                    deps::Set::Dlss,
                    l.map(|l| l.bin.join("dlss").display().to_string())
                        .unwrap_or_default(),
                ));
            } else {
                rows.push((
                    "st_dlss",
                    absent(upscaler == Some("DLSS")),
                    self.t("dlss_missing").to_owned(),
                    String::new(),
                    Some(deps::Set::Dlss),
                ));
            }
        } else {
            // DLSS on another card: HelixSR's, built on this PC when asked.
            match play::helixsr_dll(l) {
                // It works; only its frame generation is not there yet.
                Some(dll) if play::helix_fg_missing(l) => rows.push((
                    "st_helixsr",
                    Dot::Offer,
                    self.t("helixsr_fg_missing").to_owned(),
                    dll.display().to_string(),
                    Some(deps::Set::Helixsr),
                )),
                Some(dll) => rows.push((
                    "st_helixsr",
                    Dot::Good,
                    found.clone(),
                    dll.display().to_string(),
                    None,
                )),
                None => rows.push((
                    "st_helixsr",
                    absent(upscaler == Some("DLSS")),
                    self.t("helixsr_missing").to_owned(),
                    String::new(),
                    Some(deps::Set::Helixsr),
                )),
            }
            // HelixSR's FSR 4, beside AMD's files.
            if play::has_fsr(l) {
                match play::helix_fsr_dir(l) {
                    Some(dir) => rows.push(("st_helixfsr", Dot::Good, found.clone(), dir.display().to_string(), None)),
                    None => rows.push((
                        "st_helixfsr",
                        absent(self.s.get("fsr_version") == "helix"),
                        self.t("helixfsr_missing").to_owned(),
                        String::new(),
                        Some(deps::Set::HelixFsr),
                    )),
                }
            }
            // Its optional Preset K network, once HelixSR is there.
            if play::helixsr_dll(l).is_some() {
                match play::helixsr_k_dll(l) {
                    Some(dll) => rows.push((
                        "st_presetk",
                        Dot::Good,
                        found.clone(),
                        dll.display().to_string(),
                        None,
                    )),
                    None => rows.push((
                        "st_presetk",
                        absent(dlss_chosen && self.s.get("dlss_model") == "k"),
                        self.t("presetk_missing").to_owned(),
                        String::new(),
                        Some(deps::Set::PresetK),
                    )),
                }
            }
        }
        if play::has_xess(l) && play::has_xess_sr(l) {
            rows.push(there(
                "st_xess",
                deps::Set::Xess,
                l.map(|l| l.bin.join("xess").display().to_string())
                    .unwrap_or_default(),
            ));
        } else {
            rows.push((
                "st_xess",
                absent(upscaler == Some("XeSS")),
                self.t("xess_missing").to_owned(),
                String::new(),
                Some(deps::Set::Xess),
            ));
        }
        if self.extension_tier().is_some() {
            rows.push(match l.and_then(|l| rdnative::installed(&l.bin)) {
                Some(have) => ("rdn_name", Dot::Good, format!("{}  ·  {}", have.version, self.t(if self.s.on("rdnative") { "on" } else { "off" })), self.t("rdn_note").to_owned(), None),
                None => ("rdn_name", Dot::Offer, self.t("rdn_missing").to_owned(), String::new(), Some(deps::Set::RdNative)),
            });
        }
        if let Some((Some(rebar), _)) = &self.rebar {
            let (dot, value) = match rebar {
                system::Rebar::On => (Dot::Good, "on"),
                system::Rebar::Unchecked => (Dot::Offer, "rebar_unchecked"),
                _ => (Dot::Offer, "off"),
            };
            rows.push(("st_rebar", dot, self.t(value).to_owned(), rebar.advice(self.lang).unwrap_or_default(), None));
        }
        let dir = self.s.get("game_dir").trim().to_owned();
        let game = match self.game_state() {
            GameExe::Ok => (Dot::Good, self.t("game_ok").to_owned()),
            GameExe::Empty(n) => (
                Dot::Bad,
                fmt(self.t("game_empty"), &[&paths::format_bytes(n)]),
            ),
            GameExe::Cloud => (Dot::Bad, self.t("game_cloud").to_owned()),
            GameExe::Missing => (
                Dot::Bad,
                if dir.is_empty() {
                    self.t("game_none")
                } else {
                    self.t("game_wrong")
                }
                .to_owned(),
            ),
        };
        rows.push(("st_game", game.0, game.1, dir, None));
        match (l, self.cache) {
            (Some(layer), look) => {
                let size = look.and_then(|c| c.size).map(|s| self.cache_words(&s));
                let value = self.clearing().unwrap_or_else(|| match look {
                    None => "…".to_owned(),
                    Some(c) => self.t(if c.filled { "cache_ready" } else { "cache_empty" }).to_owned(),
                });
                let place = layer.home.join("cache").display().to_string();
                let tip = size.map_or_else(|| place.clone(), |size| format!("{size}\n{place}"));
                rows.push(("st_cache", Dot::Good, value, tip, None));
            }
            _ => rows.push(("st_cache", Dot::Bad, "-".to_owned(), String::new(), None)),
        }
        let busy = self.task.is_some();
        let mut get: Option<deps::Set> = None;

        // Nothing here needs the player: one line, which opens to the rest.
        if rows.iter().all(|(_, dot, ..)| matches!(dot, Dot::Good | Dot::Offer)) {
            let offers = rows.iter().filter(|(_, dot, ..)| *dot == Dot::Offer).count();
            let r = slot(ui, 48.);
            let res = hit(ui, r, "status_line");
            if res.clicked() {
                self.status_open = !self.status_open;
            }
            let p = ui.painter();
            panel(p, r, c::GOOD(), false, res.hovered());
            let cy = r.center().y;
            p.circle_filled(pos2(r.left() + 24., cy), 10., c::GOOD().gamma_multiply(0.13));
            center(p, pos2(r.left() + 24., cy), "\u{e73e}", icon(9.), c::GOOD());
            let mut text = self.tr("Todo listo", "Tudo pronto", "Everything the game needs is here").to_owned();
            if offers > 0 {
                text += &format!("   \u{b7}   {}", fmt(self.tr("Descargas opcionales: {0}", "Downloads opcionais: {0}", "Optional downloads: {0}"), &[&offers.to_string()]));
            }
            fit(p, Rect::from_min_max(pos2(r.left() + 46., r.top()), r.max - vec2(40., 0.)), Align2::LEFT_CENTER, &text, face("semibold", 14.), c::TEXT());
            center(p, pos2(r.right() - 20., cy), if self.status_open { "\u{e70e}" } else { "\u{e70d}" }, icon(9.), c::SUB());
            if !self.status_open {
                rows.clear();
            }
        }
        let cols = if ui.available_width() >= 645. { 3 } else { 2 };
        for pair in rows.chunks(cols) {
            let row = slot(ui, if pair.len() == 1 { 38. } else { 53. });
            for (i, (key, dot, value, tip, set)) in pair.iter().enumerate() {
                let r = cell(row, i, pair.len());
                let p = ui.painter();
                let tone = match dot {
                    Dot::Good => c::GOOD(),
                    Dot::Offer => c::SUB(),
                    Dot::Warn => c::GOLD(),
                    Dot::Bad => c::BAD(),
                };
                let can = set.is_some() && !busy && l.is_some();
                let res = if can {
                    hit(ui, r, key)
                } else {
                    ui.interact(r, ui.scope_id().with(key), Sense::hover())
                };
                panel(p, r, tone, false, can && res.hovered());
                let pt = pos2(r.left() + 20., r.center().y);
                p.circle_filled(pt, 9., tone.gamma_multiply(0.13));
                center(
                    p,
                    pt,
                    match dot {
                        Dot::Good => "\u{e73e}",
                        Dot::Offer => "+",
                        Dot::Warn | Dot::Bad => "!",
                    },
                    if *dot == Dot::Good {
                        icon(8.)
                    } else {
                        strong()
                    },
                    tone,
                );
                let width = r.width() - 46.;
                let last = pair.len() == 1;
                fit(
                    p,
                    area(
                        r.left() + 39.,
                        pt.y - if last { 11. } else { 21. },
                        width,
                        22.,
                    ),
                    Align2::LEFT_CENTER,
                    self.t(key),
                    face("semibold", 13.5),
                    c::TEXT(),
                );
                // A set that is there but not as fetched: its state shown, a click puts it back.
                let replaced = set.is_some_and(|s| self.swaps.iter().any(|(x, _)| *x == s)) && *dot == Dot::Warn;
                let tipfull = if let Some(source) = set {
                    let url = match source {
                        deps::Set::Agility => paths::AGILITY_PAGE,
                        deps::Set::Fsr => paths::FSR_PAGE,
                        deps::Set::Dlss => paths::DLSS_PAGE,
                        deps::Set::Xess => paths::XESS_PAGE,
                        deps::Set::Helixsr | deps::Set::PresetK | deps::Set::HelixFsr => paths::HELIXSR_PAGE,
                        deps::Set::RdNative => rdnative::PAGE,
                    };
                    if can && res.clicked() {
                        get = Some(*source);
                    }
                    if replaced {
                        format!("{value}\n{tip}\n{}\n{url}", self.t("dll_swap_tip"))
                    } else {
                        format!(
                            "{value}\n{}\n{url}",
                            self.t(match source {
                                deps::Set::Helixsr if play::helix_fg_missing(l) => "get_it_tip",
                                deps::Set::Helixsr => "helixsr_tip",
                                deps::Set::PresetK => "presetk_tip",
                                deps::Set::RdNative => "rdn_note",
                                _ => "get_it_tip",
                            })
                        )
                    }
                } else {
                    format!("{value}\n{tip}")
                };
                let label = if replaced {
                    value.clone()
                } else if set.is_some() {
                    format!("{}  →", self.t("get_it"))
                } else if *key == "st_game" && *dot == Dot::Good {
                    found.clone()
                } else {
                    value.clone()
                };
                fit(
                    p,
                    if last {
                        area(r.left() + 33., pt.y - 10., width, 20.)
                    } else {
                        area(r.left() + 39., pt.y + 2., width, 19.)
                    },
                    if last {
                        Align2::RIGHT_CENTER
                    } else {
                        Align2::LEFT_CENTER
                    },
                    &label,
                    face("semibold", 12.),
                    tone,
                );
                res.on_hover_text(tipfull);
            }
        }
        if let Some(task) = &self.task
            && let Work::Deps(_) = task.work
        {
            let p = task.progress.lock().map(|p| p.clone()).unwrap_or_default();
            banner(ui, &format!("… {p}"), false);
        }
        if let Some(set) = get {
            if set == deps::Set::Helixsr && play::helix_fg_missing(self.root.layer.as_ref()) {
                // Nothing is built: a file of a program the player has agreed to already.
                self.start_task(Work::Deps(vec![set]));
            } else if set == deps::Set::RdNative {
                self.get_extension();
            } else if set == deps::Set::Helixsr || set == deps::Set::PresetK {
                // Someone else's program, NVIDIA's DLL under NVIDIA's license, a long build: asked first.
                let key = if set == deps::Set::PresetK { "m_presetk" } else { "m_helixsr" };
                self.ask(self.t(key), Kind::Question, Then::Deps(vec![set]));
            } else if self.swaps.iter().any(|(s, _)| *s == set) {
                // Files the player may have put there.
                let text = self.tr(
                    "Estos archivos no son los que descarga el launcher. ¿Cambiarlos por los originales?\n\nLos actuales se guardan al lado, con .before en el nombre.",
                    "Estes arquivos não são os que o launcher baixa. Trocar pelos originais?\n\nOs atuais ficam guardados ao lado, com .before no nome.",
                    "These files are not the ones the launcher fetches. Replace them with the originals?\n\nThe present ones are kept beside them, with .before in the name.",
                );
                self.ask(text, Kind::Question, Then::Deps(vec![set]));
            } else {
                self.start_task(Work::Deps(vec![set]));
            }
        }
    }

    fn page_display(&mut self, ui: &mut egui::Ui) {
        self.group(ui, self.t("window"));
        self.options(
            ui,
            "window_mode",
            &[
                ("borderless", self.t("v_borderless"), ""),
                ("fullscreen", self.t("v_fullscreen"), ""),
                ("windowed", self.t("v_windowed"), ""),
            ],
            self.t("window_note"),
        );
        let r = slot(ui, 72.);
        self.choose(
            ui,
            cell(r, 0, 2),
            "resolution",
            ("resolution",
            "resolution_note"),
            "\u{e7f4}",
            true,
        );
        let right = cell(r, 1, 2);
        let p = ui.painter();
        let a = self.color();
        panel(p, right, a, false, false);
        let pos = right.left_center() + vec2(30., 0.);
        monitor(p, pos, 0, a);
        txt(
            p,
            pos + vec2(34., -12.),
            self.tr("Monitor", "Monitor", "Monitor"),
            desc(),
            c::SUB(),
        );
        if let Some(hw) = &self.hw {
            fit(
                p,
                area(pos.x + 34., pos.y - 2., right.width() - 79., 24.),
                Align2::LEFT_CENTER,
                &format!("{} × {}   ·   {} Hz", hw.screen_w, hw.screen_h, hw.hz),
                face("head", 16.),
                c::WHITE,
            );
        }
        self.pad(ui);
        self.group(ui, self.t("rate"));
        self.options(
            ui,
            "frame_rate",
            &[
                ("30", "30 FPS", ""),
                ("40", "40 FPS", ""),
                ("60", "60 FPS", ""),
            ],
            self.t("rate_note"),
        );
        let row = slot(ui, 64.);
        self.cap_slider(ui, row);
        self.pad(ui);
        self.group(ui, self.t("exposure"));
        let mut step = (self.s.get("exposure").parse::<f32>().unwrap_or(0.) * 10.).round() as i32;
        let r = slot(ui, 82.);
        let bar = area(r.left() + 49., r.center().y - 3., r.width() - 182., 6.);
        let res = ui
            .interact(
                bar.expand2(vec2(9., 19.)),
                ui.scope_id().with("ev"),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal)
            .on_hover_text(self.t("exposure_note"));
        let old = step;
        if res.double_clicked() {
            step = 0;
        } else if (res.clicked() || res.dragged())
            && let Some(pt) = res.interact_pointer_pos()
        {
            step = (((pt.x - bar.left()) / bar.width() * 40.).round() as i32 - 20).clamp(-20, 20);
        }
        if res.has_focus() {
            step = (step
                + ui.input(|i| {
                    i.key_pressed(egui::Key::ArrowRight) as i32
                        - i.key_pressed(egui::Key::ArrowLeft) as i32
                }))
            .clamp(-20, 20);
        }
        if step != old {
            self.s.set(
                "exposure",
                if step == 0 {
                    "0".into()
                } else {
                    format!("{:.1}", step as f32 / 10.)
                },
            );
        }
        let p = ui.painter();
        panel(p, r, a, false, false);
        center(
            p,
            r.left_center() + vec2(24., 0.),
            "\u{e708}",
            icon(14.),
            c::SUB(),
        );
        center(
            p,
            bar.right_center() + vec2(25., 0.),
            "\u{e706}",
            icon(16.),
            a,
        );
        for i in 0..=8 {
            let x = bar.left() + bar.width() * i as f32 / 8.;
            p.vline(
                x,
                bar.top() - 9.0..=bar.top() - 4.,
                Stroke::new(1., c::FIELD_LINE()),
            );
        }
        let f = (step as f32 + 20.) / 40.;
        p.rect_filled(bar, 3., c::FIELD_LINE());
        if f > 0. {
            p.rect_filled(area(bar.left(), bar.top(), bar.width() * f, 6.), 3., a);
        }
        let at = pos2(bar.left() + f * bar.width(), bar.center().y);
        p.circle_filled(at, 9., c::WHITE);
        p.circle_filled(at, 5., a);
        let reset = area(r.right() - 84., r.center().y - 18., 71., 36.);
        p.rect_filled(reset, 7., c::FIELD());
        center(
            p,
            reset.center(),
            &format!("{} EV", self.num(&format!("{:.1}", step as f32 / 10.))),
            face("head", 13.),
            c::WHITE,
        );
        if hit(ui, reset, "ev_reset")
            .on_hover_text(self.t("exposure_note"))
            .clicked()
        {
            self.s.set("exposure", "0");
        }
        self.pad(ui);
        banner(ui, self.t("live_note"), false);
    }
    pub(crate) fn set_profile(&mut self, id: profiles::Id) {
        let host = self.profile_host();
        profiles::apply(&mut self.s, id, &host);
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

    fn page_quality(&mut self, ui: &mut egui::Ui) {
        let fsr = play::has_fsr(self.root.layer.as_ref());
        let host = self.profile_host();
        let now = profiles::detect(&self.s, &host);
        let title = if now.is_none() {
            format!("{}  \u{b7}  {}", self.t("profiles"), self.t("prof_custom"))
        } else {
            self.t("profiles").to_owned()
        };
        self.group(ui, &title);
        let row = slot(ui, 80.);
        let count = profiles::PROFILES.len();
        for (i, prof) in profiles::PROFILES.iter().enumerate() {
            let r = cell(row, i, count);
            let tone = self.color();
            let tip = format!("{}\n\n{}", self.t(prof.tip), self.t("prof_note"));
            let res = hit(ui, r, prof.name).on_hover_text(tip);
            if res.clicked() {
                self.set_profile(prof.id);
            }
            let p = ui.painter();
            panel(p, r, tone, now == Some(prof.id), res.hovered());
            center(p, r.center() - vec2(0., 14.), prof.glyph, icon(18.), tone);
            fit(
                p,
                area(r.left() + 6., r.center().y + 4., r.width() - 12., 25.),
                Align2::CENTER_CENTER,
                self.t(prof.name),
                face("head", 15.),
                c::WHITE,
            );
        }
        ui.add_space(6.);
        let rr = slot(ui, 65.);
        if self.action(ui, rr, "suggest", (self.t("reco"), self.t("prof_reco_note")), "\u{e945}", self.hw.is_some()) {
            self.recommend(false);
        }
        self.pad(ui);
        self.group(ui, self.t("grp_aa"));
        let uses_fsr = fsr && self.s.get("upscaler") != "game taa";
        let note = if !self.has_rtx && play::helixsr_dll(self.root.layer.as_ref()).is_none() {
            "upscaler_note_hx"
        } else {
            "upscaler_note"
        };
        let row = slot(ui, 64.);
        self.choose(
            ui,
            cell(row, 0, 2),
            "upscaler",
            ("upscaler",
            note),
            "\u{e740}",
            true,
        );
        self.choose(
            ui,
            cell(row, 1, 2),
            "frame_generation",
            ("framegen",
            "framegen_note"),
            "\u{e9d9}",
            uses_fsr,
        );
        self.size_slider(ui);
        if self.small_card() {
            banner(ui, self.t("small_card_upscaler"), false);
        }
        if self.small_card() {
            banner(ui, self.t("small_card_framegen"), false);
        }
        // With frame generation off too, so that it is found; another generator has its rate in its name.
        if uses_fsr && (self.s.get("frame_generation") == "off" || self.s.get("frame_generation").starts_with("mvfg ")) {
            let row = slot(ui, 64.);
            self.rate_slider(ui, row);
        }
        // (Not of FSR's where AMD's DLL runs FSR 4's: a rate kept from another card is 2x there.)
        let whole = self.hw.as_ref().is_some_and(|hw| crate::system::fsr4_frames(&hw.gpu));
        if uses_fsr && let Some((by @ ("mvfg" | "fsr"), fps)) = self.s.get("frame_generation").split_once(" auto ") && !(by == "fsr" && whole) {
            banner(ui, &fmt(self.t("fg_rate_auto"), &[fps]), false);
        }
        if !self.has_rtx && play::helixsr_k_dll(self.root.layer.as_ref()).is_some() {
            if self.s.get("upscaler").starts_with("dlss ") {
                let r = slot(ui, 65.);
                self.choose(ui, r, "dlss_model", ("dlss_model", "dlss_model_note"), "\u{e7f4}", true);
            }
        } else if !self.has_rtx && play::helixsr_dll(self.root.layer.as_ref()).is_some() {
            // HelixSR is there, its Preset K is not: where it is got.
            banner(ui, self.t("presetk_hint"), false);
        }
        if uses_fsr {
            let row = slot(ui, 64.);
            // The version is FSR's upscaler's: DLSS and XeSS run without it.
            let versions = self.s.get("upscaler").starts_with("fsr ");
            let n = if versions { 2 } else { 1 };
            self.choose(ui, cell(row, 0, n), "sharpening", ("sharpening", "sharpening_note"), "\u{e71e}", true);
            if versions {
                self.choose(ui, cell(row, 1, n), "fsr_version", ("fsr_version", "fsr_version_note"), "\u{e8b1}", true);
            }
        }
        if rdnative::on(&self.s, self.root.layer.as_ref()) {
            banner(ui, self.t("rdn_native"), false);
        }
        if play::helix_fg_refused(&self.s, self.root.layer.as_ref()) {
            banner(ui, self.t("helixsr_fg_refused"), true);
        }
        // Only where it does something: the layer's own frame generation, as it runs here.
        let runs = play::fg_actual(
            self.s.get("frame_generation"),
            self.has_rtx,
            self.hw.as_ref().map(Hardware::is_intel),
            play::has_xess(self.root.layer.as_ref()),
            uses_fsr,
            play::has_helix_fg(self.root.layer.as_ref()),
        );
        if play::fg_queue_applies(&runs.0) {
            let row = slot(ui, 64.);
            let was = self.s.on("fg_queue");
            self.switch(ui, row, "fg_queue", "fg_queue", "fg_queue_note", "\u{e9d9}");
            if !was && self.s.on("fg_queue") {
                // On with the answer to its warning.
                self.s.set("fg_queue", "off");
                self.ask(fmt(self.t("m_fg_queue"), &[self.t("fg_queue_warn")]), Kind::Warning, Then::FgQueue);
            }
            banner(ui, self.t("fg_queue_warn"), true);
            if let Some(dll) = play::other_dxgi(self.root.layer.as_ref()) {
                banner(ui, &fmt(self.t("fg_queue_dxgi"), &[dll]), true);
            }
        }
        // Simple lighting: with nothing chosen a card with little memory has it.
        let row = slot(ui, 64.);
        let on = self.light_is_simple(self.s.get("simple_light"));
        self.switch_value(ui, cell(row, 0, 2), "simple_light", "simple_light", "simple_light_note", "\u{e706}", on);
        if self.s.get("simple_light") == "off" {
            let vram = self.hw.as_ref().map(|h| h.vram_gb);
            self.s.set("simple_light", play::no_simple_light(vram));
        }
        self.choose(
            ui,
            cell(row, 1, 2),
            "world_lod",
            ("beta_lod",
            "beta_lod_note"),
            "\u{e774}",
            true,
        );
        let row = slot(ui, 64.);
        for (i, (key, label, note)) in [
            ("draw_scale", "world_draw", "world_draw_note"),
            ("crowd_density", "world_crowd", "world_crowd_note"),
            ("traffic_density", "world_traffic", "world_traffic_note"),
        ]
        .into_iter()
        .enumerate()
        {
            self.choose(ui, cell(row, i, 3), key, (label, note), "\u{e774}", true);
        }
        if !fsr {
            banner(ui, self.t("no_fsr"), true);
        } else if uses_fsr && !self.s.get("upscaler").ends_with(" native") {
            banner(ui, self.t("upscaling_note"), false);
        }
        self.pad(ui);
        self.group(ui, self.t("grp_memory"));
        let row = slot(ui, 64.);
        self.choose(
            ui,
            cell(row, 0, 2),
            "texture_detail",
            ("texture",
            "texture_note"),
            "\u{e91b}",
            true,
        );
        self.choose(
            ui,
            cell(row, 1, 2),
            "stream_budget",
            ("budget",
            "budget_note"),
            "\u{e950}",
            true,
        );
        if !play::hidden("texture_memory") {
            let row = slot(ui, 64.);
            self.choose(ui, cell(row, 0, 2), "texture_memory", ("texture_memory", "texture_memory_note"), "\u{e950}", true);
        }
        let r = slot(ui, 56.);
        if self.action(
            ui,
            r,
            "16gb",
            (self.t("beta_profile"),
            self.t("beta_apply")),
            "\u{e713}",
            true,
        ) {
            self.ask(
                self.t("beta_profile_note").to_string() + "\n\n" + self.t("beta_apply") + "?",
                Kind::Question,
                Then::Profile16,
            );
        }
    }
    /// Where the game reads the layouts from: beside the `controls.ini` it is started with.
    fn controls_dir(&self) -> PathBuf {
        self.root.layer.as_ref().and_then(|l| Some(play::controls_ini(l).parent()?.to_path_buf())).unwrap_or_else(|| self.root.dir.clone())
    }
    fn page_controls(&mut self, ui: &mut egui::Ui) {
        let dir = self.controls_dir();
        if !self.deck.show(ui, &dir, &mut self.s, self.lang, self.game_was_running) {
            return;
        }
        self.group(ui, self.t("grp_input"));
        self.options(
            ui,
            "input",
            &[
                ("auto", self.t("v_auto"), "\u{e895}"),
                ("pad", self.t("v_pad"), "\u{e7fc}"),
                ("mnk", self.t("v_mnk"), "\u{e765}"),
            ],
            self.t("input_note"),
        );
        let row = slot(ui, 70.);
        self.choose(
            ui,
            cell(row, 0, 2),
            "keyboard",
            ("keyboard",
            "keyboard_note"),
            "\u{e765}",
            true,
        );
        self.switch(
            ui,
            cell(row, 1, 2),
            "first_person",
            "first_person",
            "first_person_note",
            "\u{e7b3}",
        );
        self.pad(ui);
        self.group(ui, self.t("grp_mouse"));
        let row = slot(ui, 70.);
        self.choose(
            ui,
            cell(row, 0, 2),
            "mouse_sens",
            ("sens",
            ""),
            "\u{e962}",
            true,
        );
        self.switch(
            ui,
            cell(row, 1, 2),
            "invert_y",
            "invert",
            "invert_note",
            "\u{e74a}",
        );
        self.pad(ui);
        self.group(ui, self.t("grp_pad"));
        let row = slot(ui, 70.);
        self.choose(
            ui,
            cell(row, 0, 2),
            "prompts",
            ("prompts",
            "prompts_note"),
            "\u{e7fc}",
            true,
        );
        self.switch(
            ui,
            cell(row, 1, 2),
            "ds_triggers",
            "triggers",
            "triggers_note",
            "\u{e7fc}",
        );
        self.pad(ui);
        banner(ui, self.t("pad_note"), false);
    }
    fn page_advanced(&mut self, ui: &mut egui::Ui) {
        self.group(ui, self.t("grp_draws"));
        let row = slot(ui, 70.);
        self.choose(ui, cell(row, 0, 2), "recording_threads", ("beta_workers", "beta_workers_note"), "\u{e950}", true);
        // The game's async compute runs only with its own five threads: shown off and dimmed with more,
        // and with automatic, which is never five. The choice itself is kept, and is there again with five.
        let mut side = ui.new_child(egui::UiBuilder::new().max_rect(cell(row, 1, 2)));
        let five = self.s.get("recording_threads") == "5";
        let note = if five {
            "async_compute_note"
        } else {
            side.disable();
            "async_compute_five"
        };
        let on = five && self.s.on("async_compute");
        self.switch_value(&side, cell(row, 1, 2), "async_compute", "async_compute", note, "\u{e945}", on);
        let row = slot(ui, 70.);
        self.switch(ui, cell(row, 0, 2), "cpu_reuse", "beta_reuse", "beta_reuse_note", "\u{e895}");
        self.switch(ui, cell(row, 1, 2), "mesh_defer", "beta_defer", "beta_defer_note", "\u{e8b1}");
        self.pad(ui);
        self.group(ui, self.t("grp_pipelines"));
        let row = slot(ui, 70.);
        self.switch(
            ui,
            cell(row, 0, 2),
            "pipelines_at_menu",
            "all_pipes",
            "all_pipes_note",
            "\u{e713}",
        );
        self.choose(
            ui,
            cell(row, 1, 2),
            "pipeline_wait",
            ("wait",
            "wait_note"),
            "\u{e916}",
            true,
        );
        self.pad(ui);
        self.group(
            ui,
            &format!("{}  /  {}", self.t("grp_debug"), self.t("grp_audio")),
        );
        let row = slot(ui, 70.);
        self.choose(
            ui,
            cell(row, 0, 2),
            "perf_panel",
            ("perf", "perf_note"),
            "\u{e9d9}",
            true,
        );
        self.choose(
            ui,
            cell(row, 1, 2),
            "audio_lock",
            ("audio_lock",
            "audio_lock_note"),
            "\u{e767}",
            true,
        );
        let row = slot(ui, 70.);
        self.choose(ui, cell(row, 0, 2), "shader_notice", ("shader_notice", "shader_notice_note"), "\u{e7e7}", true);
        self.pad(ui);
        self.group(ui, self.t("extra_title"));
        let row = slot(ui, 54.);
        self.extra_field(ui, row);
        ui.label(RichText::new(self.t("extra")).font(desc()).color(c::SUB()));
    }

    /// RDNative: its download, then its switch and what else there is to do with it. Nothing on a card it is not offered on.
    fn extension_group(&mut self, ui: &mut egui::Ui) {
        let (Some(tier), Some(layer)) = (self.extension_tier(), self.root.layer.clone()) else { return };
        self.pad(ui);
        self.group(ui, self.t("rdn_name"));
        let (checking, free) = (self.extension_rx.is_some(), self.task.is_none() && self.extension_rx.is_none());
        if let Some(have) = rdnative::installed(&layer.bin) {
            self.look_for_extension(true);
            let row = slot(ui, 70.);
            let was = self.s.on("rdnative");
            self.switch(ui, cell(row, 0, 2), "rdnative", "rdn_use", "rdn_note", "\u{e950}");
            if !was && self.s.on("rdnative") {
                // On with its caution accepted and its check's yes.
                self.s.set("rdnative", "off");
                if free {
                    self.turn_extension_on();
                }
            }
            if self.action(ui, cell(row, 1, 2), "rdn_remove", (self.t("rdn_remove"), self.t("rdn_remove_note")), "\u{e74d}", free) {
                self.ask(self.t("m_rdn_remove"), Kind::Question, Then::ExtensionRemove);
            }
            let row = slot(ui, 65.);
            let version = format!("RDNative {}", have.version);
            // (Taken only by a click.)
            let newer = rdnative::newer(self.s.get("rdnative_newest"), &have).map(str::to_owned);
            let name = newer.as_ref().map_or_else(|| self.t("rdn_update").to_owned(), |to| fmt(self.t("rdn_update_to"), &[to]));
            if self.action(ui, cell(row, 0, 2), "rdn_update", (&name, &version), "\u{e895}", free && self.extension_look.is_none()) {
                if newer.is_some() { self.get_extension() } else { self.look_for_extension(false) }
            }
            let licence = rdnative::licence(&layer);
            if self.action(ui, cell(row, 1, 2), "rdn_licence", (self.t("rdn_licence"), self.t("rdn_licence_note")), "\u{e8a5}", licence.is_some())
                && let Some(file) = licence
            {
                paths::open(&file.display().to_string());
            }
            if let Some(to) = newer {
                banner(ui, &fmt(self.t("rdn_newer"), &[&to, &have.version]), false);
            }
        } else {
            let row = slot(ui, 65.);
            if self.action(ui, row, "rdn_get", (self.t("get_it"), self.t("rdn_missing")), "\u{e896}", free) {
                self.get_extension();
            }
        }
        if checking {
            banner(ui, self.t("rdn_checking"), false);
        } else if self.extension_busy()
            && let Some(task) = &self.task
        {
            let p = task.progress.lock().map(|p| p.clone()).unwrap_or_default();
            banner(ui, &format!("… {p}"), false);
        }
        banner(ui, self.t(if tier == rdnative::Tier::Tried { "rdn_tried" } else { "rdn_untested" }), tier == rdnative::Tier::Untested);
        if rdnative::on(&self.s, Some(&layer)) {
            let own = rdnative::overridden(&self.s);
            if !own.is_empty() {
                banner(ui, &fmt(self.t("rdn_vars"), &[&own.join("; ")]), true);
            }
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
        center(&p, paste.center(), "Ctrl+V", face("semibold", 12.), c::WHITE);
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
    }
    /// What is set once about this window: its music, whether it hides, and Discord.
    fn launcher_options(&mut self, ui: &mut egui::Ui) {
        let row = slot(ui, 70.);
        self.switch(ui, cell(row, 0, 2), "hide_on_play", "hide_on_play", "hide_on_play", "\u{e7f4}");
        self.switch(ui, cell(row, 1, 2), "discord", "discord", "discord_note", "\u{e8bd}");
        let row = slot(ui, 70.);
        let was = self.s.on("music");
        self.switch(ui, cell(row, 0, 2), "music", "music_toggle", "music_toggle", "\u{e767}");
        if self.s.on("music") != was {
            self.music_switched();
        }
        self.volume(ui, cell(row, 1, 2));
    }
    /// The music's level, remembered (launcher.ini).
    fn volume(&mut self, ui: &egui::Ui, r: Rect) {
        let p = ui.painter();
        let track = Rect::from_min_max(pos2(r.left() + 50., r.center().y - 2.), pos2(r.right() - 74., r.center().y + 2.));
        let grab = ui.interact(track.expand2(vec2(10., 16.)), ui.scope_id().with("music_volume"), Sense::click_and_drag());
        let mut level = self.s.get("music_volume").parse::<f32>().unwrap_or(60.).clamp(0., 100.);
        if (grab.dragged() || grab.clicked()) && let Some(at) = grab.interact_pointer_pos() {
            level = (((at.x - track.left()) / track.width()) * 100.).clamp(0., 100.).round();
            self.s.set("music_volume", &format!("{level:.0}"));
            let gain = music_gain(&self.s);
            let playing = self.s.on("music") && !self.game_was_running;
            if let Some(audio) = self.audio.as_mut() {
                audio.set_music_volume(gain, playing);
                audio.set_intro_volume(intro_gain(&self.s));
            }
        }
        panel(p, r, self.color(), false, grab.hovered());
        let lit = if self.s.on("music") { c::CORAL() } else { c::OFF() };
        center(p, pos2(r.left() + 25., r.center().y), "\u{e767}", icon(15.), if self.s.on("music") { c::CORAL() } else { c::SUB() });
        p.rect_filled(track, 2., c::OFF());
        let fill = area(track.left(), track.top(), track.width() * level / 100., track.height());
        p.rect_filled(fill, 2., lit);
        p.circle_filled(pos2(fill.right(), track.center().y), 6. + 1.5 * ease_hover(&grab), c::WHITE);
        p.text(pos2(r.right() - 16., r.center().y), Align2::RIGHT_CENTER, format!("{level:.0} %"), face("semibold", 14.), c::TEXT());
    }
    /// The music's switch was turned.
    fn music_switched(&mut self) {
        let on = self.s.on("music");
        if let Some(audio) = self.audio.as_mut() {
            audio.set_music(on);
            audio.set_intro_volume(intro_gain(&self.s));
        }
    }
    /// While the cache is being cleared: the files removed so far.
    fn clearing(&self) -> Option<String> {
        let t = self.task.as_ref().filter(|t| matches!(t.work, Work::ClearCache | Work::ClearOld))?;
        let n = t.progress.lock().map(|p| p.clone()).unwrap_or_default();
        let text = fmt(self.t("b_clearing"), &[if n.is_empty() { "0" } else { &n }]);
        Some(if matches!(t.work, Work::ClearOld) { format!("{text} {}", self.t("b_clear_stop")) } else { text })
    }

    /// The cache's size as Status says it.
    fn cache_words(&self, size: &crate::cachesize::Size) -> String {
        let [all, old] = [size.all, size.old].map(crate::cachesize::gb);
        if size.has_old() { fmt(self.t("cache_size_old"), &[&all, &old]) } else { fmt(self.t("cache_size"), &[&all]) }
    }

    fn page_tools(&mut self, ui: &mut egui::Ui) {
        self.look_at_cache(ui.ctx());
        let layer = self.root.layer.clone();
        let mut act = "";
        let sharing = self.share_rx.is_some();
        let checking = self.check_rx.is_some() || self.check_fix_rx.is_some();
        let busy = self.task.is_some();
        let clearing = self.clearing();
        // (Only the old shaders' removal is stopped by a click: what is left is a whole cache at any time.)
        let stops = matches!(self.task.as_ref().map(|t| &t.work), Some(Work::ClearOld));
        let items = [
            ("saves", "t_saves", "b_open", "\u{e74e}"),
            ("logs", "t_logs", "b_open", "\u{e8a5}"),
            ("zip", "t_zip", "b_zip", "\u{e8b7}"),
            ("cache", "t_cache", "b_clear", "\u{e74d}"),
            ("export", "t_export", "b_export", "\u{e898}"),
            ("import", "t_import", "b_import", "\u{e896}"),
            ("check", "t_chk", "b_chk", "\u{e73e}"),
            ("page", "t_page", "b_open", "\u{e774}"),
            ("reset", "t_reset", "b_reset", "\u{e777}"),
        ];
        // Saves and logs, the zip and the cache, the settings' three (export, import, check), the page and the reset.
        for (i, pair) in [&items[0..2], &items[2..4], &items[4..7], &items[7..9]].into_iter().enumerate() {
            // After the player's own files, which are looked for more often.
            if i == 2 {
                self.pad(ui);
                self.update_center(ui);
                self.extension_group(ui);
                self.pad(ui);
            }
            if i != 1 {
                self.group(
                    ui,
                    self.t(["grp_files", "", "grp_share", "grp_launcher"][i]),
                );
            }
            if i == 3 {
                self.launcher_options(ui);
            }
            let row = slot(ui, 74.);
            for (j, &(op, key, button, gl)) in pair.iter().enumerate() {
                let r = cell(row, j, pair.len());
                let note = self.t(&format!("{key}_note"));
                let ready = (i != 2 || !(sharing || checking)) && (op != "cache" || (!busy && self.cache_rx.is_none()) || stops);
                let resp = if ready {
                    hit(ui, r, op)
                } else {
                    ui.interact(r, ui.scope_id().with(op), Sense::hover())
                };
                let p = ui.painter();
                let a = if op == "reset" || op == "cache" {
                    c::CORAL()
                } else {
                    self.color()
                };
                panel(p, r, a, false, resp.hovered() && ready);
                center(
                    p,
                    r.left_center() + vec2(30., 0.),
                    gl,
                    icon(18.),
                    if ready { a } else { c::DIM() },
                );
                fit(
                    p,
                    area(r.left() + 56., r.center().y - 24., r.width() - 72., 26.),
                    Align2::LEFT_CENTER,
                    self.t(key),
                    face("semibold", 15.5),
                    c::WHITE,
                );
                txt(
                    p,
                    r.left_center() + vec2(56., 12.),
                    match &clearing {
                        Some(text) if op == "cache" => text.as_str(),
                        _ => self.t(button).trim_end_matches(['.', '…']),
                    },
                    strong(),
                    a,
                );
                center(
                    p,
                    r.right_center() - vec2(20., -12.),
                    "\u{e72a}",
                    icon(10.),
                    a,
                );
                if resp.on_hover_text(note).clicked() && ready {
                    act = op;
                }
            }
        }
        // Automated logs (hidden only in a build made with no intake): off until the player says yes,
        // here or on Home's card; this switch is an answer too.
        if crate::support::URL.is_some() {
            self.group(ui, self.t("grp_support"));
            let row = slot(ui, 70.);
            let was = self.s.on("share_logs");
            self.switch(ui, row, "share_logs", "share_logs", "share_logs_note", "\u{eb51}");
            let now = self.s.on("share_logs");
            if now != was {
                self.answer_logs(now);
            }
            if !now {
                self.pad(ui);
                let row = slot(ui, 70.);
                self.switch(ui, row, "crash_ask", "crash_ask", "crash_ask_note", "\u{e7ba}");
            }
        }
        if matches!(
            act,
            "logs" | "saves" | "zip" | "cache" | "export" | "import" | "check"
        ) && layer.is_none()
        {
            self.say(self.t("m_no_layer"), Kind::Warning);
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
            "cache" => {
                if stops {
                    self.cache_stop.store(true, std::sync::atomic::Ordering::Relaxed);
                } else if layer.is_some() {
                    self.ask_clear();
                }
            }
            // A game that runs would write its files again.
            "reset" if paths::game_running() => self.say(self.t("m_close_game"), Kind::Warning),
            "reset" => self.ask(self.t("m_reset"), Kind::Question, Then::Reset),
            "export" | "import" => self.start_share(act == "export"),
            "check" => self.start_files_check(true),
            "page" => paths::open(paths::REPO_URL),
            _ => {}
        }
    }
}

#[cfg(test)]
mod paste_tests {
    use super::*;
    #[test]
    fn paste_button_requests_native_paste_and_field_accepts_text() {
        let dir = std::env::temp_dir().join(format!("vista-test-paste-{}", std::process::id()));
        let mut app = App::new(Root::at(&dir), Some("es".into()), Some(4));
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
        assert!(app.highlights.find(4, "extra").is_some());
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

#[cfg(test)]
mod advanced_tests {
    use super::*;
    #[test]
    fn tab_goes_through_the_advanced_page_row_by_row() {
        let dir = std::env::temp_dir().join(format!("vista-test-advanced-{}", std::process::id()));
        let mut app = App::new(Root::at(&dir), Some("en".into()), Some(4));
        // With five threads the async compute switch can be reached too.
        app.s.set("recording_threads", "5");
        let ctx = egui::Context::default();
        fonts(&ctx);
        style(&ctx);
        let mut stops: Vec<Rect> = Vec::new();
        for frame in 0..10 {
            let mut input = egui::RawInput { screen_rect: Some(area(0., 0., 560., 700.)), ..Default::default() };
            if frame > 0 {
                input.events.push(egui::Event::Key {
                    key: egui::Key::Tab,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            ctx.run_ui(input, |ui| app.page_advanced(ui)).textures_delta.clear();
            if let Some(r) = ctx.memory(|m| m.focused()).and_then(|id| ctx.read_response(id)) {
                stops.push(r.rect);
            }
        }
        // Threads and async compute, reuse and defer, at the menu and the wait, panel and audio, variables.
        assert_eq!(stops.len(), 9, "{stops:?}");
        for pair in stops[..8].chunks(2) {
            assert!(pair[0].right() < pair[1].left() && (pair[0].center().y - pair[1].center().y).abs() < 30., "{pair:?}");
        }
        for (a, b) in stops.iter().step_by(2).zip(stops.iter().skip(2).step_by(2)) {
            assert!(a.bottom() < b.top(), "{a:?} {b:?}");
        }
    }
}
