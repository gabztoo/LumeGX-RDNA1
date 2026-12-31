// The bar along the bottom, the same on every page: PLAY in the middle, what it starts at its left,
// and at its right the light that says whether it will, the version, and what there is to update to.

impl App {
    /// How far an update is, 0 to 1, by what its worker last said ("12 / 84 MB"): nothing known
    /// before the first bytes, all once it is checked and put in place.
    fn update_share(&self) -> Option<f32> {
        let said = self.task.as_ref().filter(|t| matches!(t.work, Work::Update(_)))?.progress.lock().ok()?.clone();
        if said.is_empty() {
            return None;
        }
        let Some((done, all)) = said.split_once(" / ") else { return Some(1.) };
        let all: f32 = all.split(' ').next()?.parse().ok()?;
        (all > 0.).then(|| (done.trim().parse::<f32>().unwrap_or(0.) / all).clamp(0., 1.))
    }
    /// What PLAY starts, in two rows: the profile first, then what the game is set to. What is off, or left to the
    /// game, is not named: "Off" and "Game default" say nothing without their names.
    fn play_rows(&self) -> [Vec<String>; 2] {
        let has = |key: &'static str, none: &str| Some(self.s.get(key)).filter(|v| *v != none).map(|v| self.short_value(key, v));
        let of = |key: &'static str| Some(self.short_value(key, self.s.get(key)));
        [
            [Some(self.preset_name()), of("frame_rate"), has("resolution", "default")].into_iter().flatten().collect(),
            [of("upscaler"), has("frame_generation", "off"), of("console")].into_iter().flatten().collect(),
        ]
    }

    /// PLAY, set into the leather: a key of the side panel's brushed metal in a stitched recess, the sunset
    /// as its one lit edge, that sinks as it is pressed. Where something is missing, the button that puts
    /// it right, by its name.
    fn play_cta(&mut self, ui: &egui::Ui, r: Rect, state: &pccheck::Light) {
        let p = ui.painter();
        let (lack, running, updating) = (lack_of(state.button), state.button == pccheck::Button::Running, self.updating());
        let refused = state.button == pccheck::Button::Unavailable;
        // (The game's folder can be chosen while something is fetched: none of that goes into it.)
        let enabled = (self.task.is_none() || matches!(lack, Some(Lack::Folder(_)))) && self.share_rx.is_none() && self.folder_rx.is_none();
        let response = hit(ui, r, "play");
        tip_over(ui, &response, &if lack.is_some() || refused { state.words.text(self.lang) } else { self.t("play_tip").to_owned() });
        // Grey where it would not start, or runs already; pressed then, it still says why and what to do.
        let live = enabled && !running && !refused;
        let f = if enabled { ease_hover(&response) } else { 0. };
        let down = enabled && response.is_pointer_button_down_on();
        // The recess, its lower lip lit, and the thread round it.
        let hole = r.expand2(vec2(9., 7.)).translate(vec2(0., 2.));
        p.rect_filled(hole, 13., Color32::from_black_alpha(235));
        p.rect_stroke(hole, 13., Stroke::new(1., Color32::from_white_alpha(18)), StrokeKind::Outside);
        let foot = p.with_clip_rect(hole.expand(1.5).with_min_y(hole.bottom() - 12.));
        foot.rect_stroke(hole, 13., Stroke::new(1., Color32::from_white_alpha(44)), StrokeKind::Outside);
        // (The thread holds it in; it is not there to be looked at.)
        dashed_box(p, hole.expand2(vec2(5.5, 4.)), 15., Stroke::new(1.3, Color32::from_white_alpha(38)), 6., 4.);
        let rgb = Color32::from_rgb;
        // While the game runs PLAY stays pushed in, as the key of an open tab does; it goes there over a moment.
        let runs = p.ctx().animate_bool_with_time(egui::Id::unique("play_runs"), running, span(0.30));
        let lit = if running || live { 1. - blend(runs) } else { 0. };
        if running && !p.ctx().data_mut(|d| std::mem::replace(d.get_temp_mut_or_default::<bool>(egui::Id::unique("play_ran")), running)) {
            self.quick.sweep = Some(p.ctx().input(|i| i.time));
        } else if !running {
            p.ctx().data_mut(|d| d.insert_temp(egui::Id::unique("play_ran"), false));
        }
        let face_r = if down && live { r.translate(vec2(0., 2.)) } else { r.translate(vec2(0., 2. * blend(runs))) };
        if lit < 1. {
            let (top, foot) = (rgb(50, 46, 50).lerp_to_gamma(rgb(30, 27, 30), runs), rgb(33, 30, 34).lerp_to_gamma(rgb(38, 35, 39), runs));
            shaded_box(p, face_r, 9., top.lerp_to_gamma(c::WHITE, 0.10 * f), foot.lerp_to_gamma(c::WHITE, 0.06 * f));
            p.hline(face_r.left() + 8.0..=face_r.right() - 8., face_r.top() + 1., Stroke::new(1., Color32::from_white_alpha(26)));
            if runs > 0. {
                // Its light stays on, low.
                let edge = p.with_clip_rect(face_r.with_min_y(face_r.bottom() - 3.).intersect(p.clip_rect()));
                edge.rect_filled(face_r, 9., c::tint(rgb(255, 120, 96)).gamma_multiply(0.45 * runs));
            }
        }
        if lit > 0. {
            let mut bright = p.clone();
            bright.set_opacity(lit);
            let p = &bright;
            let lift = if down { 0. } else { f };
            let (top, foot) = if down { (rgb(40, 36, 40), rgb(30, 27, 31)) } else { (rgb(74, 68, 72).lerp_to_gamma(c::WHITE, 0.10 * lift), rgb(44, 39, 43).lerp_to_gamma(c::WHITE, 0.05 * lift)) };
            // (Beside a painted car it has the side panel's metal.)
            let [top, foot] = self.sky.dash(ui.ctx()).map_or([top, foot], |d| [top, foot].map(|t| rgb_of(d.metal.map(|v| (f32::from(v) * 1.18 * f32::from(t.r()) / 74.).min(255.) as u8))));
            shaded_box(p, face_r, 9., top, foot);
            // Brushed: fine upright lines, each a little lighter or darker than the metal.
            let grain = p.with_clip_rect(face_r.shrink2(vec2(3., 2.)).intersect(p.clip_rect()));
            let mut x = face_r.left() + 3.;
            while x < face_r.right() - 3. {
                let k = (x * 12.9898).sin() * 43758.547;
                let k = k - k.floor();
                grain.vline(x, face_r.y_range(), Stroke::new(1., if k > 0.5 { Color32::from_white_alpha(((k - 0.5) * 13.) as u8) } else { Color32::from_black_alpha(((0.5 - k) * 20.) as u8) }));
                x += 1.5;
            }
            // The sunset's glow up from its lower edge, and the edge itself.
            // (Inside the rounded corners: a gradient has none of its own.)
            let warm = face_r.shrink2(vec2(9., 0.)).with_min_y(face_r.bottom() - face_r.height() * (0.45 + 0.25 * lift)).with_max_y(face_r.bottom() - 2.);
            linear(p, warm, Color32::TRANSPARENT, c::tint(rgb(255, 120, 84)).gamma_multiply(if down { 0.16 } else { 0.24 + 0.2 * lift }), true);
            let edge = p.with_clip_rect(face_r.with_min_y(face_r.bottom() - 3.).intersect(p.clip_rect()));
            edge.rect_filled(face_r, 9., c::tint(rgb(255, 120, 96)));
            linear(&edge, face_r.shrink2(vec2(6., 0.)).with_min_y(face_r.bottom() - 3.), c::tint(rgb(255, 86, 122)), c::tint(rgb(255, 176, 84)), false);
            p.rect_stroke(face_r, 9., Stroke::new(1., Color32::from_white_alpha(if down { 30 } else { 62 + (40. * lift) as u8 })), StrokeKind::Inside);
            if down {
                linear(p, face_r.shrink2(vec2(9., 1.)).with_max_y(face_r.top() + 12.), Color32::from_black_alpha(80), Color32::TRANSPARENT, true);
            }
        }
        // A light runs once along its lower edge: when the launcher has opened, and when the game starts.
        if let Some(at) = self.quick.sweep.filter(|_| live || running) {
            let x = ((p.ctx().input(|i| i.time) - at) / 0.8) as f32;
            if x < 1. && span(1.) > 0. {
                p.ctx().request_repaint();
                if x > 0. {
                    let (mid, half) = (face_r.left() - 60. + (face_r.width() + 120.) * blend(x), 60.);
                    let inside = p.with_clip_rect(face_r.shrink2(vec2(5., 1.)).intersect(p.clip_rect()));
                    let tone = c::tint(rgb(255, 226, 196));
                    let band = Rect::from_min_max(pos2(mid - half, face_r.bottom() - 3.), pos2(mid + half, face_r.bottom()));
                    linear(&inside, band.with_max_x(mid), Color32::TRANSPARENT, tone, false);
                    linear(&inside, band.with_min_x(mid), tone, Color32::TRANSPARENT, false);
                    // And a little of it on the metal over it.
                    let mut halo = egui::Mesh::default();
                    halo.colored_vertex(pos2(mid, face_r.bottom() - 2.), tone.gamma_multiply(0.22));
                    for i in 0..=24_u32 {
                        halo.colored_vertex(pos2(mid, face_r.bottom() - 2.) + egui::Vec2::angled(std::f32::consts::PI * (1. + i as f32 / 24.)) * vec2(half, 20.), Color32::TRANSPARENT);
                        if i > 0 {
                            halo.add_triangle(0, i, i + 1);
                        }
                    }
                    inside.add(halo);
                }
            } else {
                self.quick.sweep = None;
            }
        }
        let ink = if live { c::tint(rgb(255, 180, 150)).lerp_to_gamma(c::WHITE, if down { 0. } else { 0.35 * f }) } else { c::DIM() };
        let mid = face_r.center();
        let font = face("cond", if face_r.height() < 40. { 18. } else { 20. });
        // Its sign and its word, together in the middle.
        let pair = |word: &str, sign: &dyn Fn(Pos2)| {
            let wide = p.layout_no_wrap(word.to_owned(), font.clone(), ink).size().x;
            let x = mid.x - (wide + 26.) / 2.;
            sign(pos2(x + 7., mid.y));
            txt(p, pos2(x + 26., mid.y - 1.), word, font.clone(), ink);
        };
        if updating {
            let share = self.update_share();
            let word = share.map_or_else(|| "\u{2026}".to_owned(), |s| format!("{:.0} %", s * 100.));
            pair(&word, &|at| center(p, at, "\u{e896}", icon(13.), ink));
            // The button's lower edge fills up.
            let edge = p.with_clip_rect(face_r.with_min_y(face_r.bottom() - 4.).with_max_x(face_r.left() + face_r.width() * share.unwrap_or(0.)));
            edge.rect_filled(face_r, 9., c::CORAL());
        } else if running {
            // PLAY goes, then the new word comes: never one over the other.
            let mut fades = p.clone();
            fades.set_opacity(blend(runs * 2. - 1.));
            center(&fades, mid - vec2(0., 1.), &capitals(self.tr("En marcha", "Em execução", "Running")), font.clone(), c::tint(rgb(255, 180, 150)).gamma_multiply(0.75));
            if runs < 0.5 {
                fades.set_opacity(1. - blend(runs * 2.));
                let (word, ink) = (capitals(self.t("play")), c::tint(rgb(255, 180, 150)));
                let x = mid.x - (p.layout_no_wrap(word.clone(), font.clone(), ink).size().x + 26.) / 2.;
                fades.add(egui::Shape::convex_polygon(vec![pos2(x, mid.y - 8.), pos2(x + 14., mid.y), pos2(x, mid.y + 8.)], ink, Stroke::NONE));
                txt(&fades, pos2(x + 26., mid.y - 1.), &word, font.clone(), ink);
            }
        } else if let Some(lack) = lack {
            let word = capitals(&self.lack_button(lack));
            let font = face("cond", 16.5);
            let wide = p.layout_no_wrap(word.clone(), font.clone(), ink).size().x;
            let sign = if matches!(lack, Lack::Folder(_)) { "\u{e8b7}" } else { "\u{e896}" };
            if wide + 30. <= face_r.width() - 24. {
                let x = mid.x - wide / 2.;
                center(p, pos2(x - 4., mid.y), sign, icon(12.5), ink);
                p.text(pos2(x + 14., mid.y - 1.), Align2::LEFT_CENTER, &word, font, ink);
            } else {
                fit(p, face_r.shrink2(vec2(12., 0.)), Align2::CENTER_CENTER, &word, font, ink);
            }
        } else {
            pair(&capitals(self.t("play")), &|at| {
                p.add(egui::Shape::convex_polygon(vec![pos2(at.x - 7., at.y - 8.), pos2(at.x + 7., at.y), pos2(at.x - 7., at.y + 8.)], ink, Stroke::NONE));
            });
        }
        if enabled && response.clicked() {
            match lack {
                Some(lack) => self.put_right(lack),
                None => self.play(ui.ctx(), 0),
            }
        }
    }

    /// The bar's contents, on the leather already drawn.
    fn bottom(&mut self, ui: &mut egui::Ui) {
        let r = ui.max_rect();
        // All of it stands under the bar's seam, which takes its first 18 points; PLAY is lower in a low bar.
        let cy = r.top() + (r.height() + 6.) / 2.;
        let play = Rect::from_center_size(pos2(r.center().x, cy), vec2(220., if r.height() < 80. { 34. } else { 42. }));
        let state = self.start_state();
        let refused = state.color == pccheck::Color::Red;
        self.play_cta(ui, play, &state);
        let p = ui.painter();
        let (up, low) = (cy - 10., cy + 10.);

        // At its left, what it starts, the profile in a color of its own; while the game runs, what that was started with.
        let left = Rect::from_min_max(pos2(r.left() + 22., r.top()), pos2(play.left() - 28., r.bottom()));
        let started = self.quick.started_with.clone().filter(|_| self.game_was_running);
        let was = started.is_some();
        let mut rows = started.unwrap_or_else(|| self.play_rows());
        let all = rows.concat().join(" ");
        let free = !self.game_was_running && !self.updating();
        let end = left.right() - if free { 16. } else { 0. };
        let (font, gap) = (face("semibold", 13.5), 17.);
        let wide = |s: &str| p.layout_no_wrap(s.to_owned(), font.clone(), c::WHITE).size().x;
        let long = |row: &[String]| row.iter().map(|s| wide(s)).sum::<f32>() + gap * row.len().saturating_sub(1) as f32;
        // (Where there is no room for all of them, those named last go first.)
        for row in &mut rows {
            while row.len() > 1 && long(row) > end - left.left() - 10. {
                row.pop();
            }
        }
        let most = long(&rows[0]).max(long(&rows[1])).min(end - left.left());
        // A press on it is the way to another preset; what has just changed in it is lit for a moment.
        let whole = Rect::from_min_max(pos2(end - most - 10., up - 12.), pos2(left.right() + 6., low + 12.));
        let res = hit(ui, whole, "play_line");
        let res = if free { res.on_hover_cursor(egui::CursorIcon::PointingHand) } else { res };
        let over_it = if free { ease_hover(&res) } else { 0. };
        p.rect_filled(whole, 9., Color32::from_white_alpha((16. * over_it) as u8));
        let lit = just_changed(p.ctx(), egui::Id::unique("play_line"), &all);
        let quiet = refused || self.updating();
        for (n, (row, y)) in rows.iter().zip([up, low]).enumerate() {
            let mut to = end;
            for (i, word) in row.iter().enumerate().rev() {
                let ink = match (quiet, n + i) {
                    (true, 0) => c::DIM().lerp_to_gamma(c::HEAD(), 0.6),
                    (true, _) => c::DIM(),
                    (_, 0) => c::HEAD(),
                    _ => c::WHITE.lerp_to_gamma(c::CORAL(), lit),
                };
                let at = Rect::from_min_max(pos2(left.left(), y - 10.), pos2(to, y + 10.));
                to = cut(p, at, Align2::RIGHT_CENTER, word, font.clone(), ink).left();
                if i > 0 {
                    p.circle_filled(pos2(to - gap / 2., y + 1.), 1.4, c::SUB());
                    to -= gap;
                }
            }
        }
        if free {
            center(p, pos2(left.right() - 5. + 2.5 * settle(over_it), cy + 1.), "\u{e76c}", icon(6.5), c::SUB().lerp_to_gamma(c::WHITE, over_it));
        }
        if was {
            res.on_hover_text(self.tr("Iniciado con", "Iniciado com", "Started with"));
        } else if free && res.clicked() {
            self.open_presets();
        }

        // At its right, whether it will start.
        let room = Rect::from_min_max(pos2(play.right() + 28., r.top()), pos2(r.right() - 22., r.bottom()));
        if self.updating() {
            self.bar_update(ui, room, up, low);
        } else {
            self.bar_state(ui, room, up, low, state);
        }
    }
    /// The light and its words, the version under them, and what there is to update to.
    fn bar_state(&mut self, ui: &egui::Ui, room: Rect, up: f32, low: f32, state: pccheck::Light) {
        let p = ui.painter();
        let strip = |y: f32, from: f32, to: f32| Rect::from_min_max(pos2(from, y - 10.), pos2(to, y + 10.));
        let wide = |s: &str, f: FontId| p.layout_no_wrap(s.to_owned(), f, c::SUB()).size().x;
        let (big, small) = (face("semibold", 14.), strong());

        let lack = lack_of(state.button);
        let line = state.words.text(self.lang);
        let says = strip(up, room.left(), (room.left() + 19. + wide(&line, big.clone())).min(room.right()));
        let whole = hit(ui, says.expand2(vec2(5., 0.)), "game_state").on_hover_text(match (lack, state.lead) {
            (Some(lack), _) => self.lack_button(lack),
            (None, Some(lead)) => lead.word().get(self.lang),
            (None, None) => self.s.get("game_dir"),
        });
        light_dot(p, pos2(says.left() + 5., up + 1.5), state.color.into());
        let words = cut(p, says.with_min_x(says.left() + 19.), Align2::LEFT_CENTER, &line, big, c::TEXT().lerp_to_gamma(c::WHITE, ease_hover(&whole)));

        // The version installed, or the one there is to get where none is; what is being fetched, in its place, while it is.
        let fetching = self.task.as_ref().filter(|t| matches!(t.work, Work::Deps(_))).and_then(|t| Some(format!("\u{2026} {}", t.progress.lock().ok()?)));
        let offer = if fetching.is_none() { self.offers().into_iter().next() } else { None };
        let version = fetching.unwrap_or_else(|| match self.root.layer {
            Some(_) => self.root.installed(),
            None => Some(self.layer_brings()).filter(|b| !b.is_empty() && self.root.packaged).unwrap_or_else(|| "LumeGX".to_owned()),
        });
        let under = strip(low, room.left(), (room.left() + wide(&version, small.clone())).min(room.right()));
        let ver = hit(ui, under, "ver").on_hover_text(self.t("t_update"));
        cut(p, under, Align2::LEFT_CENTER, &version, small.clone(), c::SUB().lerp_to_gamma(c::WHITE, ease_hover(&ver)));
        let mut end = under.right();
        // A link at the end of that line: in orange, with its arrow.
        let link = |end: &mut f32, id: &str, text: &str, to: f32| {
            let most = (to - *end - 34.).min(wide(text, small.clone()));
            if most < 40. {
                return None;
            }
            p.circle_filled(pos2(*end + 9., low), 1.4, c::SUB());
            let at = strip(low, *end + 18., *end + 18. + most + 14.);
            let res = hit(ui, at, ("bar_link", id)).on_hover_cursor(egui::CursorIcon::PointingHand);
            let ink = c::CORAL().lerp_to_gamma(c::WHITE, ease_hover(&res) * 0.6);
            let t = cut(p, at.with_max_x(at.right() - 13.), Align2::LEFT_CENTER, text, small.clone(), ink);
            center(p, pos2(t.right() + 8., low + 1.), "\u{e76c}", icon(6.), ink);
            *end = at.right();
            Some((res, at))
        };
        let lead = state.lead.filter(|lead| link(&mut end, "lead", lead.word().get(self.lang), room.right()).is_some_and(|(res, _)| res.clicked()) || whole.clicked());

        // The update: a pill beside both lines, or a link in the lower one where there is no room.
        let mut update = None;
        if let Some(offer) = &offer {
            let from = words.right().max(end) + 22.;
            let size = vec2(wide(offer, small.clone()) + 42., 30.);
            if from + size.x <= room.right() {
                let pill = Rect::from_min_size(pos2(from, (up + low) / 2. - 15.), size);
                let res = hit(ui, pill, ("bar_link", "update"));
                let open = self.quick.pop == Some(Pop::Update);
                p.rect_filled(pill, 15., Color32::from_white_alpha((16. + 22. * ease_hover(&res)) as u8));
                p.rect_stroke(pill, 15., Stroke::new(1., if open { c::CORAL() } else { Color32::from_white_alpha(56) }), StrokeKind::Inside);
                txt(p, pos2(pill.left() + 14., pill.center().y), offer, small.clone(), c::WHITE);
                center(p, pos2(pill.right() - 15., pill.center().y), "\u{e76c}", icon(6.5), c::CORAL());
                update = Some((res, pill));
            } else {
                update = link(&mut end, "update", offer, room.right());
            }
        }

        // The line itself leads there too.
        if let Some(lead) = lead {
            self.follow(lead, state.reason);
        } else if whole.clicked() && state.reason == pccheck::Reason::Checking {
            self.open_pc_check();
        } else if whole.clicked() && lack.is_none() && !self.game_was_running {
            self.open_pop(Pop::State, says);
        } else if whole.clicked() {
            self.page = 0;
            // A warning is put right at once, as by the button; the folder's box is shown first.
            match lack {
                Some(Lack::Folder(_)) => self.beckon = Some(Beckon { since: ui.input(|i| i.time), opened: false, leaving: None }),
                Some(lack) => self.put_right(lack),
                None => {}
            }
        }
        // Something to update to, or an update that failed: said over the notice, with its button.
        // With neither, the update centre.
        match update {
            Some((res, at)) if res.clicked() || ver.clicked() => self.open_pop(Pop::Update, at),
            None if ver.clicked() && (self.hub.failed.is_some() || offer.is_some()) => self.open_pop(Pop::Update, under),
            // What is being fetched is stopped from its row.
            None if ver.clicked() && matches!(self.task.as_ref().map(|t| &t.work), Some(Work::Deps(_))) => {
                if let Some(Work::Deps(sets)) = self.task.as_ref().map(|t| &t.work)
                    && let Some(set) = sets.first().copied()
                {
                    self.open_game_files(set_key(set));
                }
            }
            None if ver.clicked() => (self.page, self.hub.jump) = (0, true),
            _ => {}
        }
        if self.quick.pop == Some(Pop::State) {
            self.quick.anchor = Some(says);
        }
    }
    /// While LumeGX or the launcher is updated: to what, and the way to stop it.
    fn bar_update(&mut self, ui: &egui::Ui, room: Rect, up: f32, low: f32) {
        let p = ui.painter();
        let Some(Work::Update(release)) = self.task.as_ref().map(|t| &t.work) else { return };
        let name = if release.vista { format!("{} {}", self.launcher_word(), release.version_text()) } else { release.version_text() };
        let strip = |y: f32, to: f32| Rect::from_min_max(pos2(room.left(), y - 10.), pos2(to, y + 10.));
        cut(p, strip(up, room.right()), Align2::LEFT_CENTER, &if self.root.layer.is_none() && !release.vista { self.getting_layer(release) } else { fmt(self.tr("Actualizando a {0}", "Atualizando para {0}", "Updating to {0}"), &[&name]) }, face("semibold", 14.), c::WHITE);
        // Once it moves files it has to end.
        let open = !crate::recovery::moving() && !crate::recovery::cancelled();
        let stop = self.tr("Cancelar", "Cancelar", "Cancel");
        let take = if open { p.layout_no_wrap(stop.to_owned(), face("semibold", 13.), c::WHITE).size().x + 28. } else { 0. };
        let back = cut(p, strip(low, room.right() - take - 14.), Align2::LEFT_CENTER, self.tr("JUGAR vuelve cuando termine", "JOGAR volta quando terminar", "PLAY comes back when it is done"), strong(), c::SUB());
        if open && self.kit_button(ui, area(back.right() + 14., low - 13., take, 26.), "update_stop", stop, false, true) {
            crate::recovery::cancel();
        }
    }
}
