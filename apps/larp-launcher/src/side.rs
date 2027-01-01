// The side panel, the same on every page: the preset in use, the pinned settings, this PC, the
// launcher's language and its music. A press opens what it is about beside it; a switch just turns.

/// How wide it is, its carbon fibre with it; folded to its icons; and the window under which it
/// folds, so that a page beside it never has less than the smallest window used to give it.
const SIDE: f32 = 290.;
const SIDE_FOLDED: f32 = 66.;
const SIDE_ROOM: f32 = 1180.;
fn side_width(window: f32) -> f32 {
    if window >= SIDE_ROOM { SIDE } else { SIDE_FOLDED }
}

/// Where the parts of the side panel stand on its metal `r`.
struct SidePlaces {
    preset: Rect,
    /// The heading over the pins; folded, the line in its place.
    head: Rect,
    /// The first pin's row; each next one is a row's height lower.
    pins: Rect,
    /// The game's files, over this PC.
    files: Rect,
    pc: Rect,
    lang: Rect,
    /// The time of day's button, beside the speaker's; folded, over it.
    sky: Rect,
    speaker: Rect,
}

impl SidePlaces {
    fn on(r: Rect, folded: bool) -> SidePlaces {
        // In a low window everything moves closer together.
        let low = r.height() < 520.;
        let (top, tall) = if low { (4., 42.) } else { (15., 48.) };
        let row = |y: f32, h: f32| area(r.left(), y, r.width(), h);
        let preset = row(r.top() + top, tall);
        let head = row(preset.bottom() + if low { 4. } else { 14. }, if low { 24. } else { 30. });
        // Folded, the time of day and the speaker have a row each under the language.
        let foot = if low { 38. } else { 46. };
        let speaker = if folded { row(r.bottom() - foot - 2., foot) } else { area(r.right() - 48., r.bottom() - foot - 9., 40., foot) };
        let sky = if folded { speaker.translate(vec2(0., -foot)) } else { area(speaker.left() - 34., speaker.top(), 34., foot) };
        let lang = if folded { row(sky.top() - foot, foot) } else { row(r.bottom() - foot - 9., foot).with_max_x(sky.left()) };
        let pc = row(lang.top() - foot - 4., foot);
        let files = row(pc.top() - foot, foot);
        let step = ((files.top() - 8. - head.bottom()) / PINS as f32).clamp(24., 36.);
        SidePlaces { preset, head, pins: row(head.bottom(), step), files, pc, lang, sky, speaker }
    }
}

impl App {
    // ---- what the side panel opens ----

    /// The name of the preset or of the player's own config in use; "Custom" for any other mix.
    fn preset_name(&self) -> String {
        self.in_use_name()
    }

    // ---- the panel ----

    /// A row's ground: lit while what it opened stands open, and a little with the pointer on it.
    fn side_ground(p: &egui::Painter, r: Rect, res: &egui::Response, open: bool) {
        if open {
            linear(p, r, c::CORAL().gamma_multiply(0.42), c::CORAL().gamma_multiply(0.16), false);
            p.rect_filled(r.with_max_x(r.left() + 3.), 0., c::CORAL());
        } else {
            linear(p, r, Color32::from_white_alpha((22. * ease_hover(res)) as u8), Color32::from_white_alpha((8. * ease_hover(res)) as u8), false);
        }
    }

    /// `id` put at the place `to` of the pins.
    fn put_pin(&mut self, id: &'static str, to: usize) {
        let mut pins = self.pins();
        let Some(from) = pins.iter().position(|p| *p == id) else { return };
        pins.remove(from);
        pins.insert(to.min(pins.len()), id);
        self.s.set("pins", pins.join(" "));
    }

    /// The pins on their way to their places in `pins`, which is put in the order there would be with the one held
    /// let go where it is. Gives that one's place, and whether one is held.
    fn move_pins(&mut self, ui: &egui::Ui, pins: &mut Vec<&'static str>, list: Rect, step: f32, over: f32) -> (Option<usize>, bool) {
        let ctx = ui.ctx();
        let dt = ui.input(|i| i.stable_dt).min(0.05);
        let mut landing = None;
        if let Some((id, grab)) = self.quick.pin_drag {
            let from = pins.iter().position(|p| *p == id);
            let (pointer, down) = ui.input(|i| (i.pointer.latest_pos(), i.pointer.primary_down()));
            // Escape leaves them as they were.
            let stop = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
            match (from, pointer) {
                (Some(from), Some(pointer)) if !stop => {
                    // Held at the list's end, where there are more than it shows: it runs on.
                    let run = if pointer.y < list.top() + 14. { -1. } else if pointer.y > list.bottom() - 14. { 1. } else { 0. };
                    if over > 0. && run != 0. {
                        self.quick.pin_scroll = (self.quick.pin_scroll + run * 260. * dt).clamp(0., over);
                        ctx.request_repaint();
                    }
                    let at = ((pointer.y - grab - list.top() + self.quick.pin_scroll) / step).clamp(0., (pins.len() - 1) as f32);
                    let to = at.round() as usize;
                    pins.remove(from);
                    pins.insert(to, id);
                    self.quick.pin_at.insert(id, at);
                    if down {
                        landing = Some(to);
                        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                    } else {
                        self.put_pin(id, to);
                        self.quick.pin_drag = None;
                    }
                }
                _ => self.quick.pin_drag = None,
            }
        }
        self.quick.pin_at.retain(|id, _| pins.contains(id));
        for (i, id) in pins.iter().enumerate() {
            let want = i as f32;
            let at = self.quick.pin_at.entry(id).or_insert(want);
            if Some(i) == landing || *at == want {
                continue;
            }
            *at += (want - *at) * (1. - (-dt * 16.).exp());
            if (want - *at).abs() < 0.02 {
                *at = want;
            }
            ctx.request_repaint();
        }
        (landing, landing.is_some())
    }

    /// The side panel, in the place its `plate` leaves it.
    fn side(&mut self, ui: &mut egui::Ui, case: Case) {
        let ctx = ui.ctx().clone();
        let plate = case.plate();
        let r = plate.with_max_x(plate.right() - carbon_width(case.side));
        let folded = case.side < SIDE;
        let at = SidePlaces::on(r, folded);
        let p = ui.painter().clone();
        // From the window's edge to the icons, and from the end of the words to the metal's.
        let (left, right) = (case.win.left() + 22., r.right() - 18.);
        let icon_x = if folded { r.center().x } else { left + 8. };
        let words = left + 25.;
        // What a row opened beside it, while that is open.
        let mut from = None;

        // The preset in use.
        let name = self.preset_name();
        let label = self.tr("Perfil", "Perfil", "Profile");
        // On a new install, the one that fits this PC is worth a look: a dot until the presets were opened.
        let offer = self.best_offer();
        let res = hit(ui, at.preset, "side_preset").on_hover_text(match offer {
            Some(best) => format!("{}: {best}", self.named(words::BEST_FIT)),
            None if folded => format!("{label}: {name}"),
            None => self.t("prof_note").to_owned(),
        });
        let open = self.quick.pop == Some(Pop::Presets);
        Self::side_ground(&p, at.preset, &res, open);
        let y = at.preset.center().y;
        center(&p, pos2(icon_x, y + 1.), BRANCH, icon(12.), if open { c::CORAL() } else { c::TEXT() });
        if offer.is_some() {
            p.circle_filled(pos2(icon_x + 9., y - 8.), 3.5, c::CORAL());
        }
        if !folded {
            center(&p, pos2(right - 5., y + 1.5), "\u{e76c}", icon(7.), c::SUB());
            self.side_pair(&p, Rect::from_min_max(pos2(words, at.preset.top()), pos2(right - 20., at.preset.bottom())), label, &name, c::WHITE);
        }
        if res.clicked() {
            self.open_presets();
        }
        if self.quick.pop == Some(Pop::Presets) {
            from = Some(at.preset);
        }

        // The pinned settings.
        let mut pins = self.pins();
        let line = Stroke::new(1., Color32::from_white_alpha(26));
        let y = at.head.center().y;
        let edges = if folded { r.left() + 12.0..=r.right() - 12. } else { left..=right };
        if folded {
            p.hline(edges.clone(), y, line);
        } else {
            p.hline(edges.clone(), at.preset.bottom() + if at.head.height() < 30. { 1. } else { 7. }, line);
            let y = y + if at.head.height() < 30. { 0. } else { 3. };
            let title = capitals(self.tr("Ajustes fijados", "Ajustes fixados", "Pinned settings"));
            let title = cut(&p, Rect::from_min_max(pos2(left, y - 10.), pos2(right, y + 10.)), Align2::LEFT_CENTER, &title, face("head", 12.5), c::HEAD());
            if pins.len() > 1 {
                ui.interact(title, egui::Id::unique("pins_title"), Sense::hover()).on_hover_text(self.tr(
                    "Mantén pulsado un ajuste y arrástralo para cambiar el orden.",
                    "Segure um ajuste e arraste-o para mudar a ordem.",
                    "Hold a setting and drag it to change the order.",
                ));
            }
        }
        if pins.is_empty() && !folded {
            let none = self.tr("Busca un ajuste y pulsa su chincheta.", "Procure um ajuste e clique no alfinete.", "Find a setting and press its pin.");
            let galley = p.layout(none.to_owned(), desc(), c::SUB(), right - left);
            p.galley(pos2(left, at.pins.top() + 6.), galley, c::SUB());
        }
        let focus = self.quick.pin_focus.take();
        // More than six stand closer together; more than there is room for, and the wheel moves the list.
        let room = at.files.top() - 8. - at.pins.top();
        let step = (room / pins.len().max(PINS) as f32).clamp(24., 36.);
        let over = (pins.len() as f32 * step - room).max(0.);
        let list = at.pins.with_max_y(at.pins.top() + room);
        if over > 0. && !folded && ui.rect_contains_pointer(list) {
            self.quick.pin_scroll -= ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta).y);
        }
        if let Some(i) = focus {
            self.quick.pin_scroll = self.quick.pin_scroll.clamp((i + 1) as f32 * step - room, i as f32 * step);
        }
        self.quick.pin_scroll = self.quick.pin_scroll.clamp(0., over);
        let (whole, p) = (p.clone(), p.with_clip_rect(p.clip_rect().intersect(list)));
        if over > 0. && !folded {
            let tall = list.height() * room / (room + over);
            let bar = area(r.right() - 5., list.top() + (list.height() - tall) * self.quick.pin_scroll / over, 2., tall);
            p.rect_filled(bar, 1., Color32::from_white_alpha(60));
        }
        // One held is drawn where the pointer has it, and the others stand as they would with it let go there.
        let (landing, moving) = self.move_pins(ui, &mut pins, list, step, over);
        let mut rows: Vec<(usize, &'static str)> = pins.into_iter().enumerate().collect();
        // (Over the others.)
        rows.sort_by_key(|(i, _)| Some(*i) == landing);
        for (i, id) in rows {
            let Some(e) = finder::entry(id) else { continue };
            let lifted = Some(i) == landing;
            let row = at.pins.with_max_y(at.pins.top() + step).translate(vec2(0., self.quick.pin_at.get(id).map_or(i as f32, |at| *at) * step - self.quick.pin_scroll));
            if !row.intersects(list) {
                continue;
            }
            let seen = row.intersect(list);
            // (What its row on the page is not even there for.)
            let idle = e.kind != Way::Pick && !self.applies(id);
            let held = self.held(id).or_else(|| idle.then(|| self.tr("No se usa ahora", "Sem uso agora", "Not used right now")));
            let rdn = id == "rdn" && self.display_files().rdnative.is_some();
            let flip = e.kind == Way::Flip || rdn;
            // (By its short name: a render size of its own is told by its number.)
            let value = if e.kind == Way::Pick { self.short_value(id, self.s.get(id)) } else if idle { String::new() } else if rdn { self.t(if self.is_on(id) { "on" } else { "off" }).to_owned() } else { self.value_of(e) };
            let value = if value.is_empty() { "\u{2013}" } else { value.as_str() };
            // (Without what stands in brackets after it: there is no room for that.)
            let name = Self::pill_name(self.named(e.name));
            // Why it cannot be changed now; else all that its row in the menu says of it, under it and at its tooltip.
            let says = held.map_or_else(|| self.pin_says(e), str::to_owned);
            let says = if held.is_some() { format!("{WANTS}{says}") } else { says };
            let says = if folded { titled(&format!("{name}: {value}"), if says.is_empty() { " " } else { &says }) } else { titled(name, &says) };
            let res = hit_as(ui, seen, ("pin", id), Sense::click_and_drag());
            let res = if moving { res } else { tip(res, &says) };
            if res.drag_started_by(egui::PointerButton::Primary) && !moving
                && let Some(from) = ui.input(|i| i.pointer.press_origin())
            {
                self.quick.pin_drag = Some((id, from.y - row.top()));
                self.close_pop();
                ctx.request_repaint();
            }
            // With the keys: Alt and an arrow.
            if res.has_focus() {
                let step_to = ui.input_mut(|k| {
                    if k.consume_key(egui::Modifiers::ALT, egui::Key::ArrowUp) { -1 } else { i32::from(k.consume_key(egui::Modifiers::ALT, egui::Key::ArrowDown)) }
                });
                if step_to != 0 {
                    self.put_pin(id, i.saturating_add_signed(step_to as isize));
                    ctx.request_repaint();
                }
            }
            if focus == Some(i) {
                res.request_focus();
            }
            // (Where the wheel moves the list it does not turn a pin too.)
            if over == 0. && !moving {
                self.wheel(ui, &res, id);
            }
            let open = self.quick.pop == Some(Pop::One(id));
            if lifted {
                let card = row.shrink2(vec2(5., 1.));
                p.add(egui::Shadow { offset: [0, 5], blur: 16, spread: 0, color: Color32::from_black_alpha(150) }.as_shape(card, 8));
                p.rect_filled(card, 8., Color32::from_rgb(52, 50, 55));
                p.rect_stroke(card, 8., Stroke::new(1., c::CORAL().gamma_multiply(0.7)), StrokeKind::Inside);
            } else if !moving {
                Self::side_ground(&p, row, &res, open);
            }
            let y = row.center().y;
            let on = self.is_on(id) && held.is_none();
            let (glyph, tone) = pin_glyph(id);
            // Its own icon; with the pointer on it, the way to take it off the panel.
            let key = Rect::from_center_size(pos2(icon_x, y), vec2(24., 24.));
            let un = if folded || moving || !list.contains_rect(key) { None } else { Some(hit(ui, key, ("unpin", id))) };
            if let Some(un) = un.filter(|un| un.contains_pointer() || un.has_focus()) {
                let un = un.on_hover_text(self.pin_words(true));
                p.rect_filled(key, 6., Color32::from_white_alpha((14. + 22. * ease_hover(&un)) as u8));
                center(&p, key.center(), "\u{e711}", icon(9.), c::WHITE);
                if un.clicked() {
                    self.pin(id);
                    continue;
                }
            } else {
                let tone = if held.is_some() || (flip && !on) { c::DIM() } else { tone.lerp_to_gamma(c::SUB(), 0.3) };
                center(&p, key.center() + vec2(0., 1.), glyph, icon(11.5), tone);
            }
            if !folded {
                if flip {
                    let sw = draw_switch(&p, res.id, pos2(right - 18., y), on, held.is_some(), ease_hover(&res));
                    cut(&p, Rect::from_min_max(pos2(words, row.top()), pos2(sw.left() - 8., row.bottom())), Align2::LEFT_CENTER, name, face("semibold", 13.), c::TEXT());
                } else {
                    self.side_pair(&p, Rect::from_min_max(pos2(words, row.top()), pos2(right, row.bottom())), name, value, if held.is_some() { c::DIM() } else { c::WHITE });
                }
            }
            // A switch is flipped by the switch itself (and by Enter, and by its icon where the panel is folded); its name
            // opens it as any other pin's does, with the way off the panel in it. So does the right button, on them all.
            let at_name = !folded && res.interact_pointer_pos().is_some_and(|at| at.x < right - 44.);
            if res.secondary_clicked() || (res.clicked() && (at_name || !flip || held.is_some())) {
                // One that cannot be changed now says why there.
                self.open_pop(Pop::One(id), row);
            } else if res.clicked() {
                self.turn(id);
            }
            if self.quick.pop == Some(Pop::One(id)) {
                from = Some(row);
            }
        }

        // Where the one held will land.
        if let Some(i) = landing {
            let y = (list.top() + i as f32 * step - self.quick.pin_scroll).clamp(list.top() + 2., list.bottom() - 2.);
            p.hline(*edges.start()..=*edges.end(), y, Stroke::new(2., c::CORAL()));
            p.circle_filled(pos2(*edges.start(), y), 3.5, c::CORAL());
            p.circle_filled(pos2(*edges.end(), y), 3.5, c::CORAL());
        }

        let p = whole;

        // The game's files: how many of them are here, red only while one the game cannot start without is not.
        p.hline(edges.clone(), at.files.top() - 2., line);
        let files = self.game_files();
        let (here, lacks) = (files.iter().filter(|f| f.is == FileIs::Here).count(), files.iter().any(|f| f.is == FileIs::Missing));
        let (label, count) = (self.t("grp_status"), format!("{here}/{}", files.len()));
        let open = self.quick.pop == Some(Pop::More(More::Files));
        let res = hit(ui, at.files, "side_files");
        self.quick.files_at = Some(at.files);
        let res = if folded { res.on_hover_text(format!("{label}: {count}")) } else { res };
        Self::side_ground(&p, at.files, &res, open);
        if self.told_by_files() && self.first_lacks() {
            let r = at.files.shrink2(vec2(if folded { 4. } else { 10. }, 2.));
            p.rect_filled(r, 9., Mark::Fix.ink().gamma_multiply(0.1));
            p.rect_stroke(r, 9., Stroke::new(1., Mark::Fix.ink().gamma_multiply(0.4)), StrokeKind::Inside);
        }
        let y = at.files.center().y;
        if lacks {
            draw_mark(&p, pos2(icon_x, y), Mark::Fix);
        } else {
            center(&p, pos2(icon_x, y + 1.), "\u{e7b8}", icon(12.), if open { c::CORAL() } else { c::TEXT() });
        }
        if !folded {
            center(&p, pos2(right - 5., y + 1.5), "\u{e76c}", icon(7.), c::SUB());
            // What the game needs is here, or it is not. How many of all there are stands beside that either way, quietly:
            // there may be more to get.
            let mark = files.iter().filter_map(|f| f.is.mark()).next().unwrap_or(Mark::Fine);
            if !lacks {
                draw_mark(&p, pos2(right - 32., y), mark);
                let count = p.text(pos2(right - 48., y), Align2::RIGHT_CENTER, count, face("semibold", 12.5), c::SUB());
                cut(&p, Rect::from_min_max(pos2(words, at.files.top()), pos2(count.left() - 6., at.files.bottom())), Align2::LEFT_CENTER, label, face("semibold", 13.), c::TEXT());
            } else {
            let ink = Mark::Fix.ink();
            let words_of = p.layout_no_wrap(count, face("semibold", 12.5), ink);
            let pill = Rect::from_min_size(pos2(right - 20. - words_of.size().x - 19., y - 11.5), vec2(words_of.size().x + 19., 23.));
            p.rect_filled(pill, 11.5, ink.gamma_multiply(0.15));
            p.rect_stroke(pill, 11.5, Stroke::new(1., ink.gamma_multiply(0.55)), StrokeKind::Inside);
            p.galley(pill.center() - words_of.size() / 2., words_of, ink);
            cut(&p, Rect::from_min_max(pos2(words, at.files.top()), pos2(pill.left() - 6., at.files.bottom())), Align2::LEFT_CENTER, label, face("semibold", 13.), c::TEXT());
            }
        }
        if res.clicked() {
            self.open_pop(Pop::More(More::Files), at.files);
            self.quick.from_side = self.quick.pop.is_some();
        }
        if open && self.quick.anchor == Some(at.files) {
            from = Some(at.files);
        }

        // This PC.
        p.hline(edges.clone(), at.pc.top() - 2., line);
        let (rating, fix) = self.pc_rating();
        let (label, word) = (pccheck::texts::YOUR_PC.get(self.lang), self.rating_word(rating));
        let res = hit(ui, at.pc, "side_pc");
        let res = if folded { res.on_hover_text(format!("{label}: {word}")) } else { res };
        Self::side_ground(&p, at.pc, &res, self.quick.pop == Some(Pop::PcCheck));
        let y = at.pc.center().y;
        center(&p, pos2(icon_x, y + 1.), PULSE, icon(SIGN), if folded { rating.color() } else { c::TEXT() });
        if fix {
            // The rating is the parts'; that there is something to set right is a dot of its own, in the color of the light beside PLAY.
            p.circle_filled(pos2(icon_x + 9., y - 8.), 5., Color32::from_rgb(30, 29, 32));
            p.circle_filled(pos2(icon_x + 9., y - 8.), 3.5, Mark::Better.color());
        }
        if !folded {
            center(&p, pos2(right - 5., y + 1.5), "\u{e76c}", icon(7.), c::SUB());
            let pill = rating_pill(&p, pos2(right - 20., y), rating, word);
            cut(&p, Rect::from_min_max(pos2(words, at.pc.top()), pos2(pill.left() - 6., at.pc.bottom())), Align2::LEFT_CENTER, label, face("semibold", 13.), c::TEXT());
        }
        if res.clicked() {
            self.open_pc_check();
        }
        if self.quick.pop == Some(Pop::PcCheck) {
            from = Some(at.pc);
        }

        // The launcher's language and the music.
        if self.lang.own_script() {
            self.want_chinese(&ctx);
        }
        p.hline(edges, at.lang.top() - 2., line);
        let res = hit(ui, at.lang, "language").on_hover_text(if folded { format!("{}: {}", self.t("lang_tip"), self.lang.name()) } else { self.t("lang_tip").to_owned() });
        Self::side_ground(&p, at.lang, &res, self.quick.pop == Some(Pop::Language));
        let y = at.lang.center().y;
        flag(&p, area(if folded { icon_x - 11. } else { left }, y - 6.5, 22., 15.), self.lang);
        if !folded {
            let name = cut(&p, Rect::from_min_max(pos2(left + 31., y - 12.), pos2(at.lang.right() - 18., y + 12.)), Align2::LEFT_CENTER, self.lang.name(), face("semibold", 13.5), c::WHITE);
            center(&p, pos2(name.right() + 14., y + 1.5), "\u{e76c}", icon(7.), c::SUB());
        }
        if res.clicked() {
            self.open_pop(Pop::Language, at.lang);
        }
        if self.quick.pop == Some(Pop::Language) {
            from = Some(at.lang);
        }
        // The time of day: a small slider beside the panel.
        if self.sky_button(ui, Rect::from_center_size(at.sky.center(), vec2(30., 30.))) {
            self.open_pop(Pop::Sky, at.sky);
        }
        if self.quick.pop == Some(Pop::Sky) {
            from = Some(at.sky);
        }
        // With the pointer on it the music's card shows, and leaves with the pointer; a press keeps the card
        // open, and another puts it away. One that has shown for a second goes with the first press: before that the
        // press may have been meant to open it. The button alone says whether the music is on.
        let note = Rect::from_center_size(if folded { at.speaker.center() } else { pos2(right - 8., at.speaker.center().y) }, vec2(30., 30.));
        let music = hit(ui, note, "music_switch");
        self.quick.speaker = Some(at.speaker);
        let stays = self.quick.pop == Some(Pop::Sound);
        if music.clicked() {
            let shown = Self::music_shown(&ctx);
            if stays || shown.is_some_and(|for_s| for_s >= 1.) {
                self.close_pop();
                Self::music_away(&ctx);
            } else {
                self.open_pop(Pop::Sound, at.speaker);
                self.quick.songs_open = false;
                if shown.is_some() {
                    // (It is there already: it does not come in again.)
                    let now = ctx.input(|i| i.time);
                    (self.quick.pop_at, self.quick.dim_at) = (Some((Pop::Sound, now - 1.)), Some(now));
                }
            }
        }
        self.volume_slider(ui, note, &music);
        let on = self.s.on("music");
        // Gold while its card is open, as the theme's button is.
        p.rect_filled(note, 8., Color32::from_white_alpha(if stays { 0 } else { (24. * ease_hover(&music)) as u8 }));
        speaker_sign(&p, note.center(), on, if stays { OPEN_GOLD } else if on { c::TEXT().lerp_to_gamma(c::WHITE, ease_hover(&music)) } else { c::DIM() });
        if self.quick.pop == Some(Pop::Sound) {
            from = Some(at.speaker);
        }
        // What a row opened stands beside it; the rest of the panel steps back meanwhile.
        if let Some(row) = from {
            self.quick.anchor = Some(row);
            self.quick.leaving.side = Some(row);
            self.side_dim(&p, r, plate, case, row, self.page_back(&ctx));
        } else if let (Some(row), Some(at)) = (self.quick.leaving.side, self.quick.leaving.at) {
            self.side_dim(&p, r, plate, case, row, 1. - settle(since(&ctx, at, Leaving::PAGE)));
        }
    }
    /// The panel but for one of its rows, stepped back by `t`.
    fn side_dim(&self, p: &egui::Painter, r: Rect, plate: Rect, case: Case, row: Rect, t: f32) {
        {
            let dark = Color32::from_black_alpha((48. * t) as u8);
            let under = plate.expand2(vec2(0., if case.round { ROUND_IN } else { 0. }));
            let p = p.with_clip_rect(plate);
            p.rect_filled(under.with_max_y(row.top()), 0., dark);
            p.rect_filled(under.with_min_y(row.bottom()), 0., dark);
            p.rect_filled(Rect::from_x_y_ranges(r.right()..=plate.right(), row.y_range()), 0., dark);
        }
    }
    /// A name at the left of `r` and its value at the right; the name gives way.
    fn side_pair(&self, p: &egui::Painter, r: Rect, name: &str, value: &str, ink: Color32) {
        // (A size under the rows of the pages: a name and its value share a narrow line.)
        let font = face("semibold", 12.);
        let need = p.layout_no_wrap(name.to_owned(), font.clone(), ink).size().x;
        let most = (r.width() - need - 8.).max(r.width() * 0.45);
        let lit = just_changed(p.ctx(), egui::Id::unique(("side_value", name)), value);
        let value = cut(p, r.with_min_x(r.right() - most), Align2::RIGHT_CENTER, value, font.clone(), ink.lerp_to_gamma(c::CORAL(), lit));
        cut(p, r.with_max_x(value.left() - 8.), Align2::LEFT_CENTER, name, font, c::TEXT());
    }
    /// The launcher's languages, each by its flag and its own name.
    fn languages(&mut self, ui: &mut egui::Ui) {
        // The list names the Chinese languages in Chinese.
        self.want_chinese(ui.ctx());
        let items: Vec<KitChoice> = Lang::ALL.iter().map(|&lang| KitChoice { name: lang.name(), on: lang == self.lang, there: true, flag: Some(lang), ..KitChoice::default() }).collect();
        if let Some(n) = kit_list(ui, "language", &items, true) {
            self.lang = Lang::ALL[n];
            if let Err(e) = std::fs::write(self.root.dir.join("LumeVista.lang"), self.lang.code()) {
                self.say(e.to_string(), Kind::Warning);
            }
            self.close_pop();
            ui.ctx().request_repaint();
        }
    }
}
