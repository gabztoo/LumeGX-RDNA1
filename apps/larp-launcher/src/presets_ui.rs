// The presets' pop-up, beside the side panel's first row: the three presets with what they set on
// this PC, the player's own configs and the history of what was changed; and, for the preset or config looked
// at, what it would change, before anything does. What it shows and applies is worked out in
// `interior.rs`, `configs.rs` and `profiles.rs`.
//
// To open it:   open_presets()   the list
//               look_at(named)   what one preset or config would change (the PC check has its own beside it: `pc_fit`)
//               open_best_fit()  the same for the preset that fits this PC best, if one does

/// A row of the list the arrow keys stop at.
#[derive(Clone, Debug, PartialEq)]
enum Spot {
    Preset(profiles::Id),
    /// The settings as they are now, with no name: "Custom, unsaved", and the way to keep them.
    Current,
    Config(String),
    AllConfigs,
    Step(u64),
    AllSteps,
}

/// A name being written under its row: a config's new one, or the first of the settings as they are now.
struct Naming {
    spot: Spot,
    text: String,
    refused: Option<Refused>,
    /// The field is to take the keyboard, with what is in it marked.
    begin: bool,
}

/// Where the pop-up is at.
#[derive(Default)]
struct PresetsPop {
    /// What is looked at; none: the list.
    look: Option<Named>,
    /// The row chosen with the keyboard, and that it is to be brought into sight.
    spot: Option<Spot>,
    show: bool,
    naming: Option<Naming>,
    /// The config asked about before it is deleted, and why it could not be.
    deleting: Option<(String, Option<Refused>)>,
    /// The config asked about before the settings of now take its place, and why they could not.
    overwriting: Option<(String, Option<Refused>)>,
    /// The configs, and the history, are shown whole.
    all_configs: bool,
    all_steps: bool,
}

/// How many configs, and lines of the history, stand there before the rest is asked for.
const SHOWN: usize = 5;
/// From the pop-up's edges to its words, to the middle of its icons, and to the names after those.
const PRE_EDGE: f32 = 24.;
const PRE_ICON: f32 = 34.;
const PRE_NAME: f32 = 57.;

/// How a button of the pop-up looks.
#[derive(Clone, Copy, PartialEq)]
enum Look {
    /// On a row nothing points at.
    Faint,
    Plain,
    /// What the press goes ahead with.
    Main,
    Danger,
}

fn words_wide(p: &egui::Painter, s: &str, font: FontId) -> f32 {
    if s.is_empty() { 0. } else { p.layout_no_wrap(s.to_owned(), font, c::INK()).size().x }
}
fn row_name() -> FontId {
    face("semibold", 14.)
}
fn row_value() -> FontId {
    FontId::new(larger(13.), FontFamily::Proportional)
}
/// Old value, arrow, new value, from the left of `r` or up to its right end; the old one gives way.
fn draw_change(p: &egui::Painter, r: Rect, old: (&str, bool), new: (&str, Color32), right: bool) {
    const ARROW: f32 = 30.;
    let (small, big) = (row_value(), face("semibold", 13.5));
    let whole = r.width() - ARROW;
    let new_wide = (words_wide(p, new.0, big.clone()) + 1.).min(whole * 0.62);
    let old_wide = (words_wide(p, old.0, small.clone()) + 1.).min(whole - new_wide);
    let from = if right { r.right() - new_wide - ARROW - old_wide } else { r.left() };
    let at = cut(p, area(from, r.top(), old_wide, r.height()), Align2::LEFT_CENTER, old.0, small, c::SUB());
    if old.1 {
        p.hline(at.x_range(), r.center().y + 1., Stroke::new(1., c::SUB()));
    }
    center(p, pos2(at.right() + ARROW / 2., r.center().y + 1.), "\u{e72a}", icon(7.5), c::SUB());
    cut(p, area(at.right() + ARROW, r.top(), new_wide, r.height()), Align2::LEFT_CENTER, new.0, big, new.1);
}

impl App {
    // ---- opening, and a level back ----

    /// The presets, beside their row of the side panel.
    fn open_presets(&mut self) {
        self.quick.presets = PresetsPop::default();
        self.reco_new = false;
        self.open_pop(Pop::Presets, Rect::NOTHING);
    }
    /// What a preset or config would change; from there the list is one step back.
    fn look_at(&mut self, named: Named) {
        if self.quick.pop != Some(Pop::Presets) {
            self.open_presets();
        }
        self.quick.presets.spot = Some(match &named {
            Named::Preset(id) => Spot::Preset(*id),
            Named::Config(name) => Spot::Config(name.clone()),
        });
        self.quick.presets.look = Some(named);
    }
    /// The preset that fits this PC best, and what it would change. With none known to, the list.
    fn open_best_fit(&mut self) {
        match self.best_preset() {
            Some(id) => self.look_at(Named::Preset(id)),
            None if self.quick.pop == Some(Pop::Presets) => self.quick.presets.look = None,
            None => self.open_presets(),
        }
    }
    fn best_preset(&self) -> Option<profiles::Id> {
        profiles::best_fit(&self.here().pc).map(|f| f.profile)
    }
    /// The best fit's name, on a new install whose presets were not looked at yet, where it would
    /// change something: the dot on the side panel's row.
    fn best_offer(&self) -> Option<&'static str> {
        let id = self.best_preset().filter(|_| self.reco_new)?;
        (!self.preset_changes(id).is_empty()).then(|| self.t(profiles::profile(id).name))
    }
    /// Escape: out of the name being written, the question, or what is looked at. False: there was
    /// nothing to go back from, and the pop-up closes.
    fn presets_back(&mut self) -> bool {
        let q = &mut self.quick.presets;
        if q.naming.take().is_some() || q.deleting.take().is_some() || q.overwriting.take().is_some() || q.look.take().is_some() {
            q.show = true;
            return true;
        }
        false
    }

    // ---- the pop-up ----

    fn presets(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.y = 0.;
        // (Deleted in another window meanwhile.)
        if matches!(&self.quick.presets.look, Some(Named::Config(name)) if self.quick.shelf.config(name).is_none()) {
            self.quick.presets.look = None;
        }
        match self.quick.presets.look.clone() {
            Some(named) => self.presets_look(ui, &named, false),
            None => self.presets_list(ui),
        }
    }
    /// "RX 5700 XT · Ryzen 7 3700X · 48 GB": all that the presets are chosen by. A part that is not
    /// known is named, and said to be.
    fn pc_line(&self) -> String {
        let Some(hw) = &self.hw else { return self.t("reco_wait").to_owned() };
        let unknown = |part: &str| format!("{part}: {}", self.rating_word(Rating::Unidentified));
        let gpu = hw.gpu.trim();
        let card = if matches!(gpu, "" | "?") { unknown(self.tr("Tarjeta gráfica", "Placa de vídeo", "Graphics card")) } else { crate::pccheck::short_name(gpu) };
        let cpu = hw.cpu_name.as_deref().map_or_else(|| unknown(self.tr("Procesador", "Processador", "Processor")), crate::pccheck::short_name);
        let ram = if hw.ram_gb > 0. { format!("{:.0} GB", profiles::sold_gb(hw.ram_gb)) } else { unknown(self.tr("Memoria", "Memória", "Memory")) };
        [card, cpu, ram].join("  \u{b7}  ")
    }
    /// A button by its words, its right edge's middle at `right`.
    fn presets_button(&self, ui: &egui::Ui, right: Pos2, id: impl std::hash::Hash + std::fmt::Debug, label: &str, look: Look) -> (Rect, bool) {
        let p = ui.painter();
        let size = vec2((words_wide(p, label, face("semibold", 13.)) + 26.).clamp(60., 260.), 31.);
        let r = Rect::from_min_size(pos2(right.x - size.x, right.y - size.y / 2.), size);
        if look == Look::Main {
            return (r, main_button(ui, r, id, label, true).clicked());
        }
        if matches!(look, Look::Plain | Look::Danger) {
            return (r, self.kit_button(ui, r, id, label, look == Look::Danger, true));
        }
        let res = ui.interact(r, ui.scope_id().with(id), Sense::click());
        let over = ease_hover(&res);
        p.rect_filled(r, 8., c::haze((18. * over) as u8));
        p.rect_stroke(r, 8., Stroke::new(1., c::haze(24)), StrokeKind::Inside);
        if res.has_focus() {
            p.rect_stroke(r, 8., Stroke::new(2., c::FOCUS()), StrokeKind::Inside);
        }
        cut(p, r.shrink2(vec2(8., 0.)), Align2::CENTER_CENTER, label, face("semibold", 13.), c::SUB().lerp_to_gamma(c::INK(), over));
        (r, res.clicked())
    }
    /// The "Best fit" tag from `left` at its middle; with the pointer or the keyboard on it, it says
    /// where it comes from. Pressed, it is its row.
    fn best_tag(&self, ui: &egui::Ui, left: Pos2, by: profiles::By) -> bool {
        let word = self.named(words::BEST_FIT);
        let p = ui.painter();
        let r = area(left.x, left.y - 12., words_wide(p, word, face("semibold", 12.5)) + 20., 24.);
        let res = ui.interact(r, ui.scope_id().with("best_fit"), Sense::click());
        p.rect_filled(r, 12., c::haze((16. + 18. * ease_hover(&res)) as u8));
        p.rect_stroke(r, 12., Stroke::new(1., if res.has_focus() { c::FOCUS() } else { c::haze(62) }), StrokeKind::Inside);
        p.text(r.center(), Align2::CENTER_CENTER, word, face("semibold", 12.5), c::INK());
        let why = crate::pccheck::fit_says(by).text(self.lang);
        if res.has_focus() {
            res.show_tooltip_text(why);
        } else {
            tip(res.clone(), &why);
        }
        res.clicked()
    }
    /// A row's ground: orange for what is in use, lighter under the pointer, ringed for the
    /// keyboard's. How far it is lit goes with it, 0 to 1.
    fn presets_row(&self, ui: &mut egui::Ui, spot: &Spot, tall: f32, in_use: bool, pressed: bool) -> (Rect, egui::Response, f32) {
        let r = slot(ui, tall);
        let res = ui.interact(r, ui.scope_id().with(("presets_row", format!("{spot:?}"))), if pressed { Sense::click() } else { Sense::hover() });
        let chosen = self.quick.presets.spot.as_ref() == Some(spot) && self.quick.presets.naming.is_none();
        let p = ui.painter();
        if in_use {
            p.rect_filled(r, 0., c::CORAL().gamma_multiply(0.2));
            p.rect_filled(r.with_max_x(r.left() + 3.), 0., c::CORAL());
        }
        let on = res.contains_pointer() && !scrolled_lately(ui.ctx());
        let lit = ui.ctx().animate_bool_with_time(res.id.with("lit"), on || chosen, 0.12);
        let inner = r.shrink2(vec2(9., 1.));
        p.rect_filled(inner, 9., c::haze((17. * lit) as u8));
        if res.has_focus() {
            p.rect_stroke(inner, 9., Stroke::new(2., c::FOCUS()), StrokeKind::Inside);
        } else if chosen {
            p.rect_stroke(inner, 9., Stroke::new(1., c::CORAL().gamma_multiply(0.75)), StrokeKind::Inside);
        }
        if res.gained_focus() {
            res.scroll_to_me(None);
        }
        (r, res, lit)
    }
    /// The end of a row: a tick for what is in use, else the arrow of what opens.
    fn presets_end(p: &egui::Painter, r: Rect, in_use: bool, lit: f32) {
        let at = pos2(r.right() - PRE_EDGE - 7., r.center().y + 1.);
        if in_use { center(p, at, "\u{e73e}", icon(10.5), c::CORAL()) } else { center(p, at, "\u{e76c}", icon(7.), c::DIM().lerp_to_gamma(c::INK(), lit)) }
    }
    /// A line across, and the name of what is under it.
    fn presets_head(&self, ui: &mut egui::Ui, name: &str, low: bool) {
        let r = slot(ui, if low { 38. } else { 47. });
        ui.painter().hline(r.left() + PRE_EDGE..=r.right() - PRE_EDGE, r.top() + if low { 6. } else { 10. }, Stroke::new(1., c::haze(26)));
        txt(ui.painter(), pos2(r.left() + PRE_EDGE, r.bottom() - 13.), &capitals(name), face("head", 12.5), c::HEAD());
    }
    /// "Show all 25" under a list that is cut short, or the way back to that.
    fn presets_more(&mut self, ui: &mut egui::Ui, spot: &Spot, count: usize, whole: bool) -> bool {
        let (r, res, lit) = self.presets_row(ui, spot, 34., false, true);
        self.presets_show(ui, spot, r);
        let words = if whole { self.tr("Mostrar menos", "Mostrar menos", "Show less").to_owned() } else { fmt(self.tr("Mostrar todo ({0})", "Mostrar tudo ({0})", "Show all {0}"), &[&count.to_string()]) };
        let ink = c::SUB().lerp_to_gamma(c::INK(), lit);
        let at = txt(ui.painter(), pos2(r.left() + PRE_EDGE, r.center().y), &words, face("semibold", 13.), ink);
        center(ui.painter(), pos2(at.right() + 14., r.center().y + 1.), if whole { "\u{e70e}" } else { "\u{e70d}" }, icon(7.), ink);
        res.clicked()
    }

    // ---- the list ----

    fn presets_list(&mut self, ui: &mut egui::Ui) {
        self.pop_title(ui, self.tr("Gestor de perfiles", "Gerenciador de perfis", "Profile manager"), "");
        // The presets are profiles too, the ones the launcher chose: a section as the player's own are, with the
        // PC they were chosen for beside its name.
        let low = ui.ctx().content_rect().height() < 640.;
        let r = slot(ui, if low { 28. } else { 34. });
        let y = r.center().y;
        let name = txt(ui.painter(), pos2(r.left() + PRE_EDGE, y), &capitals(self.named(words::HEADING)), face("head", 12.5), c::HEAD());
        // (Clear of the cross.)
        cut(ui.painter(), Rect::from_min_max(pos2(name.right() + 14., r.top()), pos2(r.right() - 46., r.bottom())), Align2::LEFT_CENTER, &self.pc_line(), face("semibold", 13.), c::INK());
        let tall = if low { 39. } else { 45. };
        let (presets, configs, steps) = (self.preset_rows(), self.config_rows(), self.history_rows());
        let (cut_configs, cut_steps) = (configs.len() > SHOWN + 1, steps.len() > SHOWN + 1);
        let (all_configs, all_steps) = (self.quick.presets.all_configs, self.quick.presets.all_steps);
        // What is in use, and Now, are there however short the lists are.
        let configs: Vec<ConfigRow> = configs.iter().enumerate().filter(|(i, c)| !cut_configs || all_configs || *i < SHOWN || c.in_use).map(|(_, c)| c.clone()).collect();
        let count = (self.quick.shelf.configs().len(), steps.len());
        let steps: Vec<HistoryRow> = steps.into_iter().enumerate().filter(|(i, s)| !cut_steps || all_steps || *i < SHOWN || s.now).map(|(_, s)| s).collect();

        let live = presets.iter().find(|r| r.in_use).map(|r| Spot::Preset(r.id)).or_else(|| configs.iter().find(|r| r.in_use).map(|r| Spot::Config(r.name.clone())));
        // Nothing with a name is in use: the mix of now is "Custom, unsaved", first among the player's own.
        let custom = live.is_none();
        let mut spots: Vec<Spot> = presets.iter().map(|r| Spot::Preset(r.id)).collect();
        spots.extend(custom.then_some(Spot::Current));
        spots.extend(configs.iter().map(|r| Spot::Config(r.name.clone())));
        spots.extend(cut_configs.then_some(Spot::AllConfigs));
        spots.extend(steps.iter().map(|r| Spot::Step(r.id)));
        spots.extend(cut_steps.then_some(Spot::AllSteps));
        self.presets_keys(ui, &spots, live.as_ref().or(custom.then_some(&Spot::Current)));

        egui::ScrollArea::vertical().id_salt("presets_list").max_height(ui.available_height()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            self.preset_lines(ui, &presets, tall);
            let r = slot(ui, 24.);
            cut(ui.painter(), r.shrink2(vec2(PRE_EDGE, 0.)), Align2::LEFT_CENTER, crate::pccheck::texts::BEST_ESTIMATE.get(self.lang), desc(), c::SUB());
            self.presets_head(ui, self.named(words::CONFIGS), low);
            if custom {
                self.custom_line(ui, tall);
            }
            if configs.is_empty() {
                let r = slot(ui, 34.).shrink2(vec2(PRE_EDGE, 0.));
                cut(ui.painter(), r, Align2::LEFT_CENTER, self.named(words::NO_CONFIGS), row_value(), c::SUB());
            }
            let names = configs.iter().map(|r| words_wide(ui.painter(), &r.name, row_name())).fold(100., f32::max).min(290.);
            for row in &configs {
                self.config_line(ui, row, tall, names, custom);
            }
            if cut_configs && self.presets_more(ui, &Spot::AllConfigs, count.0, all_configs) {
                self.quick.presets.all_configs = !all_configs;
            }
            self.presets_head(ui, self.named(words::HISTORY), low);
            self.step_lines(ui, &steps, tall);
            if cut_steps && self.presets_more(ui, &Spot::AllSteps, count.1, all_steps) {
                self.quick.presets.all_steps = !all_steps;
            }
            ui.add_space(4.);
        });
    }
    /// The arrow keys go through the rows, from the one in use; Enter does what a press on the row
    /// would, F2 names it and Delete asks about a config. Not while a name is written or something is
    /// asked, and Enter is a button's own where Tab went to one.
    fn presets_keys(&mut self, ui: &egui::Ui, spots: &[Spot], live: Option<&Spot>) {
        use egui::{Key, Modifiers};
        if self.quick.presets.naming.is_some() || self.quick.presets.deleting.is_some() || self.quick.presets.overwriting.is_some() || spots.is_empty() {
            return;
        }
        let tabbed = ui.memory(|m| m.focused().is_some());
        let (down, up, home, end, enter, name, delete) = ui.input_mut(|i| {
            let mut key = |key: Key| i.consume_key(Modifiers::NONE, key);
            let keys = (key(Key::ArrowDown), key(Key::ArrowUp), key(Key::Home), key(Key::End), key(Key::F2), key(Key::Delete));
            (keys.0, keys.1, keys.2, keys.3, !tabbed && take_enter(i), keys.4, keys.5)
        });
        let at = self.quick.presets.spot.as_ref().and_then(|s| spots.iter().position(|o| o == s));
        if down || up || home || end {
            let n = spots.len();
            let from = at.or_else(|| live.and_then(|l| spots.iter().position(|o| o == l)));
            let to = match from {
                _ if home => 0,
                _ if end => n - 1,
                Some(i) if down => (i + 1) % n,
                Some(i) => (i + n - 1) % n,
                None => if down { 0 } else { n - 1 },
            };
            (self.quick.presets.spot, self.quick.presets.show) = (Some(spots[to].clone()), true);
            // The keyboard is on the row now, not on what Tab had gone to.
            if let Some(id) = ui.memory(|m| m.focused()) {
                ui.memory_mut(|m| m.surrender_focus(id));
            }
            ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            return;
        }
        let Some(spot) = at.map(|i| spots[i].clone()) else { return };
        if enter {
            match spot {
                Spot::Preset(id) => self.look_at(Named::Preset(id)),
                Spot::Config(name) => self.look_at(Named::Config(name)),
                Spot::Current => self.begin_naming(Spot::Current),
                Spot::AllConfigs => self.quick.presets.all_configs ^= true,
                Spot::Step(id) => self.go_back(id),
                Spot::AllSteps => self.quick.presets.all_steps ^= true,
            }
        } else if name && matches!(spot, Spot::Config(_) | Spot::Current) {
            self.begin_naming(spot);
        } else if delete && let Spot::Config(name) = spot {
            self.quick.presets.deleting = Some((name, None));
        }
    }
    /// The chosen row, brought into sight once.
    fn presets_show(&mut self, ui: &egui::Ui, spot: &Spot, r: Rect) {
        if self.quick.presets.show && self.quick.presets.spot.as_ref() == Some(spot) {
            self.quick.presets.show = false;
            ui.scroll_to_rect(r.expand(6.), None);
        }
    }

    /// The three presets, their values under one another; where a language's words are too long for
    /// that, the values stand on a line of their own.
    fn preset_lines(&mut self, ui: &mut egui::Ui, rows: &[PresetRow], tall: f32) {
        let p = ui.painter().clone();
        let values = |r: &PresetRow| [r.rate.clone(), r.upscaler.clone(), r.draw.clone(), r.textures.to_owned()];
        let mut wide = [0f32; 5];
        for r in rows {
            wide[0] = wide[0].max(words_wide(&p, r.name, row_name()));
            for (w, v) in wide[1..].iter_mut().zip(values(r)) {
                *w = w.max(words_wide(&p, &v, row_value()));
            }
        }
        let tag = words_wide(&p, self.named(words::BEST_FIT), face("semibold", 12.5)) + 20.;
        let room = ui.available_width() - PRE_NAME - PRE_EDGE - 26.;
        let gap = (room - tag - wide.iter().sum::<f32>()) / 5.;
        let one = gap >= 9.;
        let gap = gap.min(22.);
        for row in rows {
            let spot = Spot::Preset(row.id);
            let (r, res, lit) = self.presets_row(ui, &spot, if one { tall } else { tall + 17. }, row.in_use, true);
            self.presets_show(ui, &spot, r);
            let y = if one { r.center().y } else { r.center().y - 12. };
            center(&p, pos2(r.left() + PRE_ICON, r.center().y + 1.), row.glyph, icon(12.), if row.in_use { c::CORAL() } else { c::TEXT() });
            let mut x = r.left() + PRE_NAME;
            let name = txt(&p, pos2(x, y), row.name, row_name(), c::INK());
            let mut after = name.right() + 12.;
            if one {
                x += wide[0] + gap;
                for (w, v) in wide[1..].iter().zip(values(row)) {
                    txt(&p, pos2(x, y), &v, row_value(), c::SUB());
                    x += w + gap;
                }
                after = x;
            } else {
                cut(&p, Rect::from_min_max(pos2(x, y + 13.), pos2(r.right() - PRE_EDGE - 26., y + 35.)), Align2::LEFT_CENTER, &values(row).join("  \u{b7}  "), row_value(), c::SUB());
            }
            let tagged = row.best.is_some_and(|by| self.best_tag(ui, pos2(after, y), by));
            Self::presets_end(&p, r, row.in_use, lit);
            if res.clicked() || tagged {
                self.look_at(Named::Preset(row.id));
            }
        }
    }
    /// One of the player's configs: pressed, what it would change; its pencil and its bin.
    /// The settings of now, under no name: said to be so, with the button that keeps them as a config.
    fn custom_line(&mut self, ui: &mut egui::Ui, tall: f32) {
        let spot = Spot::Current;
        let (r, _, _) = self.presets_row(ui, &spot, tall, true, false);
        self.presets_show(ui, &spot, r);
        let p = ui.painter().clone();
        let y = r.center().y;
        center(&p, pos2(r.left() + PRE_ICON, y + 1.), "\u{e70f}", icon(12.), c::CORAL());
        let mut right = r.right() - PRE_EDGE;
        if self.quick.presets.naming.as_ref().is_none_or(|n| n.spot != spot) {
            let (at, pressed) = self.presets_button(ui, pos2(right, y), "save_current", self.named(words::SAVE_AS), Look::Main);
            right = at.left() - 12.;
            if pressed {
                self.begin_naming(spot.clone());
            }
        }
        let name = cut(&p, Rect::from_min_max(pos2(r.left() + PRE_NAME, r.top()), pos2(right, r.bottom())), Align2::LEFT_CENTER, self.named(words::CUSTOM), row_name(), c::INK());
        // What the button keeps: all of it, not the last change alone.
        cut(&p, Rect::from_min_max(pos2(name.right() + 20., r.top()), pos2(right, r.bottom())), Align2::LEFT_CENTER, self.named(words::SAVES_ALL), row_value(), c::SUB());
        self.name_line(ui, &spot, true);
    }
    /// One of the player's configs. `custom`: the settings of now have no name, and can take its place.
    fn config_line(&mut self, ui: &mut egui::Ui, row: &ConfigRow, tall: f32, names: f32, custom: bool) {
        let spot = Spot::Config(row.name.clone());
        if self.quick.presets.deleting.as_ref().is_some_and(|(name, _)| *name == row.name) {
            return self.delete_line(ui, &spot, &row.name, false);
        }
        if self.quick.presets.overwriting.as_ref().is_some_and(|(name, _)| *name == row.name) {
            return self.delete_line(ui, &spot, &row.name, true);
        }
        let (r, res, lit) = self.presets_row(ui, &spot, tall, row.in_use, true);
        self.presets_show(ui, &spot, r);
        let p = ui.painter().clone();
        let y = r.center().y;
        center(&p, pos2(r.left() + PRE_ICON, y + 1.), "\u{e74e}", icon(12.), if row.in_use { c::CORAL() } else { c::TEXT() });
        let name = cut(&p, area(r.left() + PRE_NAME, r.top(), names + 1., r.height()), Align2::LEFT_CENTER, &row.name, row_name(), c::INK());
        let mut right = r.right() - PRE_EDGE - 26.;
        let overwrite = custom.then_some(("\u{e792}", words::OVERWRITE, ""));
        // The name's pencil stands by the name, and only with the pointer on the row: what is at the row's end is
        // about the settings kept under it.
        let by_name = Rect::from_center_size(pos2(name.right() + 15., y), vec2(24., 24.));
        let over = ui.rect_contains_pointer(r);
        for (glyph, word, key) in [("\u{e74d}", words::DELETE, "Del"), ("\u{e70f}", words::RENAME, "F2")].into_iter().chain(overwrite) {
            let renames = key == "F2";
            if renames && !over && lit <= 0. {
                continue;
            }
            let at = if renames { by_name } else { Rect::from_center_size(pos2(right - 16., y), vec2(32., 32.)) };
            let says = if key.is_empty() { self.named(word).to_owned() } else { format!("{}  \u{b7}  {key}", self.named(word)) };
            let own = ui.interact(at, ui.scope_id().with((glyph, &row.name)), Sense::click()).on_hover_text(says);
            p.rect_filled(at, 8., c::haze((30. * ease_hover(&own)) as u8));
            if own.has_focus() {
                p.rect_stroke(at, 8., Stroke::new(2., c::FOCUS()), StrokeKind::Inside);
            }
            center(&p, at.center(), glyph, icon(if renames { 10. } else { 11.5 }), c::SUB().lerp_to_gamma(c::INK(), ease_hover(&own)));
            if own.clicked() {
                self.quick.presets.spot = Some(spot.clone());
                match key {
                    "F2" => self.begin_naming(spot.clone()),
                    "Del" => self.quick.presets.deleting = Some((row.name.clone(), None)),
                    _ => self.quick.presets.overwriting = Some((row.name.clone(), None)),
                }
            }
            if !renames {
                right = at.left() - 4.;
            }
        }
        let from = r.left() + PRE_NAME + names + 34.;
        cut(&p, Rect::from_min_max(pos2(from, r.top()), pos2(right - 6., r.bottom())), Align2::LEFT_CENTER, &row.summary, row_value(), c::SUB());
        Self::presets_end(&p, r, row.in_use, lit);
        if res.clicked() {
            self.look_at(Named::Config(row.name.clone()));
        }
        self.name_line(ui, &spot, row.in_use);
    }
    /// The question in a config's place, before it is deleted, or (`overwrite`) before the settings of now
    /// take its place: answered by its buttons only.
    fn delete_line(&mut self, ui: &mut egui::Ui, spot: &Spot, name: &str, overwrite: bool) {
        let asked = if overwrite { &self.quick.presets.overwriting } else { &self.quick.presets.deleting };
        let refused = asked.as_ref().and_then(|(_, why)| *why);
        let words = refused.map_or_else(|| fmt(self.named(if overwrite { words::OVERWRITE_ASK } else { words::DELETE_ASK }), &[name]), |why| self.refused_says(why));
        let p = ui.painter().clone();
        let (no, yes) = (self.named(words::CANCEL), self.named(if overwrite { words::REPLACE } else { words::DELETE }));
        let buttons = [no, yes].map(|w| (words_wide(&p, w, face("semibold", 13.)) + 26.).clamp(60., 260.)).iter().sum::<f32>() + 8.;
        let text = p.layout(words, row_name(), c::INK(), ui.available_width() - PRE_NAME - PRE_EDGE - buttons - 16.);
        let r = slot(ui, (text.size().y + 20.).max(52.));
        self.presets_show(ui, spot, r);
        p.rect_filled(r.shrink2(vec2(9., 2.)), 9., Mark::Fix.color().gamma_multiply(0.13));
        center(&p, pos2(r.left() + PRE_ICON, r.center().y + 1.), if overwrite { "\u{e792}" } else { "\u{e74d}" }, icon(12.), Mark::Fix.ink());
        p.galley(pos2(r.left() + PRE_NAME, r.center().y - text.size().y / 2.), text, c::INK());
        let (at, delete) = self.presets_button(ui, pos2(r.right() - PRE_EDGE, r.center().y), "delete_yes", yes, Look::Danger);
        let (_, keep) = self.presets_button(ui, pos2(at.left() - 8., r.center().y), "delete_no", no, Look::Plain);
        if delete {
            let done = if overwrite { self.save_current(name, true) } else { self.delete_config(name) };
            let left = done.err().map(|why| (name.to_owned(), Some(why)));
            if overwrite { self.quick.presets.overwriting = left } else { self.quick.presets.deleting = left }
        } else if keep {
            (self.quick.presets.deleting, self.quick.presets.overwriting) = (None, None);
        }
    }

    /// The history of what was changed: a line goes back to how things were then. (Keeping the settings
    /// under a name is "Save current", among the configs.)
    fn step_lines(&mut self, ui: &mut egui::Ui, rows: &[HistoryRow], tall: f32) {
        let p = ui.painter().clone();
        let widest = |of: &dyn Fn(&HistoryRow) -> &str, font: FontId| rows.iter().map(|r| words_wide(&p, of(r), font.clone())).fold(0., f32::max);
        let when = widest(&|r| &r.when, row_value()).clamp(60., 130.) + 22.;
        let what = widest(&|r| &r.what, row_name()).clamp(80., 190.) + 22.;
        let back = self.named(words::GO_BACK);
        for row in rows {
            let spot = Spot::Step(row.id);
            let (r, _, lit) = self.presets_row(ui, &spot, tall, false, false);
            self.presets_show(ui, &spot, r);
            let y = r.center().y;
            let x = r.left() + PRE_EDGE;
            let (font, ink) = if row.now { (row_name(), c::INK()) } else { (row_value(), c::SUB()) };
            cut(&p, area(x, r.top(), when - 12., r.height()), Align2::LEFT_CENTER, &row.when, font, ink);
            // Its buttons are there all the time, and quiet until something points at the row.
            let look = if lit > 0.5 || row.now { Look::Plain } else { Look::Faint };
            let mut left = r.right() - PRE_EDGE;
            if row.now {
                center(&p, pos2(left - 12., y + 1.), "\u{e73e}", icon(10.5), c::CORAL());
                left -= 28.;
            } else if row.differs {
                let (at, gone) = self.presets_button(ui, pos2(left, y), ("go_back", row.id), back, look);
                left = at.left() - 8.;
                if gone {
                    self.go_back(row.id);
                }
            }
            let has_values = !(row.old.is_empty() && row.new.is_empty());
            let name_wide = if has_values { what - 12. } else { left - x - when - 8. };
            let at = cut(&p, area(x + when, r.top(), name_wide, r.height()), Align2::LEFT_CENTER, &row.what, row_name(), c::INK());
            if has_values {
                draw_change(&p, Rect::from_min_max(pos2(x + when + what, r.top()), pos2(left - 6., r.bottom())), (&row.old, false), (&row.new, c::INK()), false);
            }
            // One that several settings changed in says which under the pointer.
            let several = self.quick.shelf.step(row.id).filter(|s| s.changes.len() > 1);
            if let Some(step) = several {
                let lines: Vec<String> = step.changes.iter().map(|c| self.in_words(c)).map(|c| format!("{}:  {}  \u{2192}  {}", c.name, c.old, c.new)).collect();
                ui.interact(at.expand2(vec2(4., 6.)), ui.scope_id().with(("step_says", row.id)), Sense::hover()).on_hover_text(lines.join("\n"));
            }
        }
    }

    // ---- a name ----

    /// The name's field under a row: a config's name to change, a line of the history to keep.
    fn begin_naming(&mut self, spot: Spot) {
        let text = match &spot {
            Spot::Config(name) => name.clone(),
            Spot::Current => String::new(),
            _ => return,
        };
        let q = &mut self.quick.presets;
        (q.spot, q.deleting) = (Some(spot.clone()), None);
        q.naming = Some(Naming { spot, text, refused: None, begin: true });
    }
    /// The field, Cancel and Save, where the row above is the one being named; and why a name was not
    /// taken. Enter saves; it never replaces, which takes its own button.
    fn name_line(&mut self, ui: &mut egui::Ui, spot: &Spot, marked: bool) {
        let Some(mut naming) = self.quick.presets.naming.take_if(|n| n.spot == *spot) else { return };
        let r = slot(ui, if naming.refused.is_some() { 76. } else { 52. });
        let p = ui.painter().clone();
        if marked {
            // On from the row above.
            p.rect_filled(r, 0., c::CORAL().gamma_multiply(0.2));
            p.rect_filled(r.with_max_x(r.left() + 3.), 0., c::CORAL());
        }
        // Before the field takes it.
        let enter = ui.input_mut(take_enter);
        // The settings of now can take the place of a config; a config that is renamed cannot.
        let replace = naming.refused == Some(Refused::Taken) && matches!(spot, Spot::Current);
        let y = r.top() + 22.;
        let (at, saved) = self.presets_button(ui, pos2(r.right() - PRE_EDGE, y), "name_save", self.named(if replace { words::REPLACE } else { words::SAVE }), if replace { Look::Danger } else { Look::Main });
        let (at, cancel) = self.presets_button(ui, pos2(at.left() - 8., y), "name_cancel", self.named(words::CANCEL), Look::Plain);
        let frame = Rect::from_min_max(pos2(r.left() + PRE_NAME, y - 18.), pos2(at.left() - 12., y + 18.));
        let id = egui::Id::unique("presets_name");
        p.rect_filled(frame, 8., c::INPUT());
        p.rect_stroke(frame, 8., Stroke::new(1., if naming.refused.is_some() { c::GOLD() } else { c::CORAL() }), StrokeKind::Inside);
        let field = frame.shrink2(vec2(13., 2.));
        let hint = RichText::new(self.named(words::NAME_HINT)).color(c::DIM());
        let edit = egui::TextEdit::singleline(&mut naming.text).id(id).frame(egui::Frame::NONE).font(row_name()).text_color(c::INK()).hint_text(hint).char_limit(configs::NAME_LEN).align(Align2::LEFT_CENTER).desired_width(field.width());
        let res = ui.put(field, edit);
        // (The next row is under all of this, not under the field.)
        ui.advance_cursor_after_rect(r);
        if std::mem::take(&mut naming.begin) {
            res.request_focus();
            ui.scroll_to_rect(r.expand(8.), None);
            let mut state = egui::text_edit::TextEditState::load(ui.ctx(), id).unwrap_or_default();
            let end = egui::text::CCursor::new(naming.text.chars().count());
            state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), end)));
            state.store(ui.ctx(), id);
        }
        if res.changed() {
            naming.refused = None;
        }
        if let Some(why) = naming.refused {
            let under = Rect::from_min_max(pos2(frame.left() + 2., frame.bottom() + 5.), pos2(r.right() - PRE_EDGE, frame.bottom() + 27.));
            cut(&p, under, Align2::LEFT_CENTER, &self.refused_says(why), row_value(), c::GOLD());
        }
        if cancel {
            return;
        }
        // (Enter on Cancel, reached with Tab, is Cancel's; on Replace it is that button's.)
        let on_cancel = ui.memory(|m| m.has_focus(ui.scope_id().with("name_cancel")));
        let on_save = ui.memory(|m| m.has_focus(ui.scope_id().with("name_save")));
        if enter && on_cancel {
            return;
        }
        if saved || enter {
            let done = match spot {
                Spot::Current => self.save_current(&naming.text, replace && (saved || on_save)),
                Spot::Config(name) => self.rename_config(name, &naming.text),
                _ => return,
            };
            match done {
                Ok(()) => {
                    let name = configs::tidy_name(&naming.text);
                    let far = self.quick.shelf.configs().iter().position(|c| c.name == name).is_some_and(|i| i >= SHOWN);
                    let q = &mut self.quick.presets;
                    q.all_configs |= far;
                    (q.spot, q.show) = (Some(Spot::Config(name)), true);
                    return;
                }
                Err(why) => {
                    (naming.refused, naming.begin) = (Some(why), true);
                }
            }
        }
        self.quick.presets.naming = Some(naming);
    }

    // ---- what it would change ----

    /// (`beside`: beside the PC check, which stays as it is, and with no list to go back to.)
    fn presets_look(&mut self, ui: &mut egui::Ui, named: &Named, beside: bool) {
        let edge = if beside { PRE_EDGE } else { PRE_NAME };
        let (name, changes, best, about) = match named {
            Named::Preset(id) => {
                let about = self.t(profiles::profile(*id).tip);
                let best = profiles::best_fit(&self.here().pc).filter(|f| f.profile == *id).map(|f| f.by);
                (self.t(profiles::profile(*id).name).to_owned(), self.preset_changes(*id), best, about)
            }
            Named::Config(name) => (name.clone(), self.config_changes(name), None, ""),
        };
        let low = ui.ctx().content_rect().height() < 640.;
        let p = ui.painter().clone();

        // Back, the name, and the tag; clear of the x. (Beside the PC check the x is this one's own.)
        let r = slot(ui, 36.);
        let at = Rect::from_center_size(pos2(if beside { r.right() - 28. } else { r.left() + PRE_ICON - 2. }, r.center().y + 2.), vec2(30., 30.));
        let res = hit(ui, at, "presets_back");
        let res = if beside { res } else { res.on_hover_text(format!("{}  \u{b7}  Esc", self.tr("Atrás", "Voltar", "Back"))) };
        p.rect_filled(at, 8., c::haze((if beside { 0. } else { 14. } + 22. * ease_hover(&res)) as u8));
        if res.has_focus() {
            p.rect_stroke(at, 8., Stroke::new(2., c::FOCUS()), StrokeKind::Inside);
        }
        center(&p, at.center(), if beside { "\u{e711}" } else { "\u{e76b}" }, icon(if beside { 10. } else { 8.5 }), c::TEXT().lerp_to_gamma(c::INK(), ease_hover(&res)));
        let mut back = res.clicked();
        let tag = if best.is_some() { words_wide(&p, self.named(words::BEST_FIT), face("semibold", 12.5)) + 34. } else { 0. };
        let title = cut(&p, Rect::from_min_max(pos2(r.left() + edge, at.top()), pos2(r.right() - 48. - tag, at.bottom())), Align2::LEFT_CENTER, &name, face("semibold", 18.), c::INK());
        if let Some(by) = best {
            self.best_tag(ui, pos2(title.right() + 14., at.center().y), by);
        }
        // What it is for, and how much of it would change. (That nothing would is said at the foot.)
        let count = self.changes_say(changes.len());
        for (words, ink) in [(about, c::SUB()), (if changes.is_empty() { "" } else { &count }, c::TEXT())] {
            if words.is_empty() {
                continue;
            }
            let galley = p.layout(words.to_owned(), row_value(), ink, ui.available_width() - edge - PRE_EDGE);
            let r = slot(ui, galley.size().y + 4.);
            p.galley(pos2(r.left() + edge, r.top() + 2.), galley, ink);
        }
        ui.add_space(8.);

        // The console is chosen apart from the presets: where another suits this PC, the way to it.
        let console = best.and_then(|_| {
            let value = profiles::advised_console(&self.here().pc, &self.s).filter(|v| self.s.get("console") != *v)?;
            Some(self.short_value("console", value))
        });
        const FOOT: f32 = 56.;
        let tall = if low { 38. } else { 47. };
        let line = |r: Rect| p.hline(r.left() + PRE_EDGE..=r.right() - PRE_EDGE, r.top(), Stroke::new(1., c::haze(22)));
        let mut to_console = false;
        egui::ScrollArea::vertical().id_salt("presets_look").max_height((ui.available_height() - FOOT).max(tall)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let p = ui.painter().clone();
            for change in &changes {
                let r = slot(ui, tall);
                p.hline(r.left() + PRE_EDGE..=r.right() - PRE_EDGE, r.top(), Stroke::new(1., c::haze(22)));
                center(&p, pos2(r.left() + PRE_ICON, r.center().y + 1.), pin_glyph(&change.key).0, icon(12.), c::CORAL());
                let most = if beside { (r.width() - PRE_NAME - PRE_EDGE - 18.) * 0.5 } else { r.width() * 0.42 - PRE_NAME };
                let at = cut(&p, area(r.left() + PRE_NAME, r.top(), most, r.height()), Align2::LEFT_CENTER, change.name, row_name(), c::INK());
                draw_change(&p, Rect::from_min_max(pos2(at.right() + 18., r.top()), pos2(r.right() - PRE_EDGE, r.bottom())), (&change.old, true), (&change.new, c::CORAL()), true);
            }
            if let Some(value) = &console {
                let note = p.layout(self.tr("No es parte del preajuste. Esta le va bien a tu tarjeta.", "Não faz parte da predefinição. Este combina com a sua placa.", "Not part of the preset. This one suits your card.").to_owned(), desc(), c::SUB(), ui.available_width() - PRE_NAME - PRE_EDGE - 20.);
                let r = slot(ui, note.size().y + 40.);
                let res = hit(ui, r.shrink2(vec2(9., 1.)), "preset_console");
                p.hline(r.left() + PRE_EDGE..=r.right() - PRE_EDGE, r.top(), Stroke::new(1., c::haze(22)));
                p.rect_filled(r.shrink2(vec2(9., 2.)), 9., c::haze((17. * ease_hover(&res)) as u8));
                let y = r.top() + 20.;
                center(&p, pos2(r.left() + PRE_ICON, y + 4.), pin_glyph("console").0, icon(12.), c::SUB());
                txt(&p, pos2(r.left() + PRE_NAME, y), self.entry_name("console"), row_name(), c::INK());
                center(&p, pos2(r.right() - PRE_EDGE - 5., y + 1.), "\u{e76c}", icon(7.), c::SUB().lerp_to_gamma(c::INK(), ease_hover(&res)));
                p.text(pos2(r.right() - PRE_EDGE - 20., y), Align2::RIGHT_CENTER, value, face("semibold", 13.5), c::INK());
                p.galley(pos2(r.left() + PRE_NAME, y + 11.), note, c::SUB());
                to_console = res.clicked();
            }
        });

        // Its buttons, always in sight.
        let r = slot(ui, FOOT);
        line(r);
        let right = pos2(r.right() - PRE_EDGE, r.center().y + 2.);
        let mut apply = false;
        if changes.is_empty() {
            center(&p, pos2(r.left() + PRE_ICON, right.y + 1.), "\u{e73e}", icon(10.5), c::CORAL());
            let (at, pressed) = self.presets_button(ui, right, "presets_same", if beside { self.t("b_card_close") } else { self.tr("Atrás", "Voltar", "Back") }, Look::Plain);
            cut(&p, Rect::from_min_max(pos2(r.left() + PRE_NAME, right.y - 14.), pos2(at.left() - 12., right.y + 14.)), Align2::LEFT_CENTER, &count, row_name(), c::INK());
            back |= pressed;
        } else {
            let (at, pressed) = self.presets_button(ui, right, "presets_apply", &fmt(self.named(words::APPLY), &[&name]), Look::Main);
            back |= self.presets_button(ui, pos2(at.left() - 10., right.y), "presets_keep", self.named(words::KEEP_MINE), Look::Plain).1;
            // Enter is a button's own where Tab went to one.
            // (Beside the PC check, that is another line's where the arrow keys went on to one.)
            let own = !beside || matches!(self.quick.pc.at, None | Some(PcStop::Line(PcLine::BestFit) | PcStop::Button(PcLine::BestFit)));
            apply = pressed || (own && ui.memory(|m| m.focused().is_none()) && ui.input_mut(take_enter));
        }
        if to_console {
            self.go_to("console");
        } else if back && beside {
            self.quick.pc.open = None;
        } else if back {
            self.presets_back();
        } else if apply {
            match named {
                Named::Preset(id) => self.set_profile(*id),
                Named::Config(name) => self.apply_config(name),
            }
            if beside { (self.quick.pc.open, self.quick.pc.at) = (None, None) } else { self.close_pop() }
        }
    }
}

#[cfg(test)]
mod presets_tests {
    use super::*;
    use egui::Key;

    const NONE: egui::Modifiers = egui::Modifiers::NONE;

    /// The launcher on the PC of the pictures, with the presets open.
    fn app(name: &str) -> (App, egui::Context, PathBuf) {
        let dir = std::env::temp_dir().join(format!("lumegx-presets-ui-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(Root::at(&dir), Some("en".into()), None);
        app.news.entered = true;
        app.news.last_try = feed::now();
        app.trophies.steam_look = Some(channel().1);
        app.notice = false;
        app.hw_rx = None;
        app.driver_waits = false;
        app.hw = Some(Hardware { gpu: "AMD Radeon RX 5700 XT".into(), vram_gb: 8., ram_gb: 47.9, cpu_name: Some("AMD Ryzen 7 3700X 8-Core Processor".into()), card_asked: true, screen_w: 2560, screen_h: 1440, card_refused: false, refused: Vec::new(), too_old: None, driver: None });
        let ctx = egui::Context::default();
        fonts(&ctx);
        lumegx_hero::fonts::install_wordmark(&ctx);
        style(&ctx);
        change(&mut app, "upscaler", "game taa", 1.);
        app.open_presets();
        frame(&mut app, &ctx, [1440., 900.], 1., vec![]);
        frame(&mut app, &ctx, [1440., 900.], 1.1, vec![]);
        (app, ctx, dir)
    }
    fn change(app: &mut App, key: &str, value: &str, now: f64) {
        let was = app.s.clone();
        app.set_choice(key, value);
        app.watch_changes(was, now);
    }
    /// One frame, and the texts on it; what changed in it is written down, as the window does.
    fn frame(app: &mut App, ctx: &egui::Context, size: [f32; 2], time: f64, events: Vec<egui::Event>) -> Vec<(String, Rect)> {
        let input = egui::RawInput { screen_rect: Some(area(0., 0., size[0], size[1])), time: Some(time), focused: true, events, ..Default::default() };
        let was = app.s.clone();
        let mut out = ctx.run_ui(input, |ui| {
            assert!(!app.keys(ctx), "Enter in the pop-up is not PLAY");
            app.shell(ui, ctx);
        });
        app.watch_changes(was, time);
        out.textures_delta.clear();
        out.shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                egui::Shape::Text(t) if s.clip_rect.contains(t.visual_bounding_rect().center()) => Some((t.galley.text().to_owned(), t.visual_bounding_rect())),
                _ => None,
            })
            .collect()
    }
    struct Hands<'a>(&'a mut App, &'a egui::Context, f64);
    impl Hands<'_> {
        fn see(&mut self, events: Vec<egui::Event>) -> Vec<(String, Rect)> {
            self.2 += 0.3;
            frame(self.0, self.1, [1440., 900.], self.2, events)
        }
        fn press(&mut self, key: Key) {
            self.see([true, false].map(|pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: NONE }).into());
            self.see(vec![]);
        }
        fn write(&mut self, words: &str) {
            self.see(vec![egui::Event::Text(words.into())]);
        }
        fn click(&mut self, words: &str) {
            let there = self.see(vec![]);
            let at = there.iter().rfind(|(t, _)| t == words).unwrap_or_else(|| panic!("{words}: {there:?}")).1.center();
            self.see(vec![egui::Event::PointerMoved(at)]);
            for pressed in [true, false] {
                self.see(vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: NONE }]);
            }
            self.see(vec![]);
        }
        fn has(&mut self, words: &str) -> bool {
            self.see(vec![]).iter().any(|(t, _)| t == words)
        }
    }

    /// With the arrow keys, Enter and Escape alone: to a preset, what it changes, back, and applied.
    #[test]
    fn the_keyboard_goes_all_the_way() {
        let (mut app, ctx, dir) = app("keys");
        let was = app.s.clone();
        let mut hands = Hands(&mut app, &ctx, 2.);
        assert!(hands.has("PRESETS CHOSEN FOR YOUR PC") && hands.has("Best fit"));
        // (The keys begin at what is in use: the settings of now, which have no name here.)
        hands.press(Key::Home);
        hands.press(Key::ArrowDown);
        hands.press(Key::Enter);
        assert_eq!(hands.0.quick.presets.look, Some(Named::Preset(profiles::Id::Balanced)));
        assert!(hands.has("Apply Balanced") && hands.has("Keep mine"));
        hands.press(Key::Escape);
        assert_eq!((hands.0.quick.pop, hands.0.quick.presets.look.is_none()), (Some(Pop::Presets), true));
        assert_eq!(hands.0.s, was, "looked at, nothing changed");
        hands.press(Key::Enter);
        hands.press(Key::Enter);
        assert_eq!((hands.0.quick.pop, hands.0.in_use_name().as_str()), (None, "Balanced"));
        // In use, it has nothing to apply.
        hands.0.look_at(Named::Preset(profiles::Id::Balanced));
        // (In its first picture a pop-up is only measured.)
        hands.see(vec![]);
        let there = hands.see(vec![]);
        assert!(there.iter().any(|(t, _)| t == "Same settings as now") && !there.iter().any(|(t, _)| t == "Apply Balanced"), "{there:?}");
        hands.press(Key::Enter);
        hands.press(Key::Escape);
        assert_eq!(hands.0.quick.pop, Some(Pop::Presets));
        hands.press(Key::Escape);
        assert_eq!(hands.0.quick.pop, None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The settings of now are named in their place; a name that is taken is replaced only by the
    /// button for it; a config is renamed, takes the settings of now when asked to, and, asked first, is deleted.
    #[test]
    fn a_config_is_named_replaced_renamed_and_deleted() {
        let (mut app, ctx, dir) = app("names");
        let mut hands = Hands(&mut app, &ctx, 2.);
        let names = |app: &App| app.config_rows().into_iter().map(|c| c.name).collect::<Vec<_>>();
        assert!(hands.has("Custom, unsaved") && hands.has("SETTING CHANGE HISTORY"));
        hands.click("Save current");
        assert!(hands.0.quick.presets.naming.is_some());
        hands.press(Key::Escape);
        assert_eq!((hands.0.quick.pop, hands.0.quick.presets.naming.is_none()), (Some(Pop::Presets), true), "only the name");
        // The same by its keys: the row after the three presets.
        hands.press(Key::Home);
        for _ in 0..3 {
            hands.press(Key::ArrowDown);
        }
        assert_eq!(hands.0.quick.presets.spot, Some(Spot::Current));
        hands.press(Key::F2);
        hands.press(Key::Enter);
        assert!(hands.has("Type a name."));
        hands.write("Everyday 60");
        hands.press(Key::Enter);
        assert_eq!((names(hands.0), hands.0.in_use_name().as_str()), (vec!["Everyday 60".to_owned()], "Everyday 60"));
        assert_eq!(hands.0.quick.presets.spot, Some(Spot::Config("Everyday 60".into())));

        change(hands.0, "frame_rate", "40", 20.);
        hands.2 = 21.;
        hands.0.begin_naming(Spot::Current);
        hands.see(vec![]);
        hands.write("everyday 60");
        hands.press(Key::Enter);
        assert!(hands.has("There is already a profile with this name."));
        hands.press(Key::Enter);
        assert_eq!(names(hands.0), ["Everyday 60"], "Enter replaces nothing");
        hands.click("Replace");
        assert_eq!((names(hands.0), hands.0.in_use_name().as_str()), (vec!["everyday 60".to_owned()], "everyday 60"));

        hands.press(Key::F2);
        hands.write("Balanced");
        hands.press(Key::Enter);
        assert!(hands.has("This name belongs to a preset."));
        hands.write("Calm");
        hands.press(Key::Enter);
        assert_eq!(names(hands.0), ["Calm"]);

        // The settings of now take its place by its own button, asked first.
        change(hands.0, "frame_rate", "60", 30.);
        hands.2 = 31.;
        assert_ne!(hands.0.in_use_name().as_str(), "Calm");
        hands.click("\u{e792}");
        assert!(hands.has("Replace “Calm” with the settings you have now?"));
        hands.click("Replace");
        assert_eq!((names(hands.0), hands.0.in_use_name().as_str()), (vec!["Calm".to_owned()], "Calm"));
        hands.0.quick.presets.spot = Some(Spot::Config("Calm".into()));

        hands.press(Key::Delete);
        hands.press(Key::Enter);
        assert_eq!(names(hands.0), ["Calm"], "asked, and Enter is no answer");
        hands.press(Key::Escape);
        assert!(hands.0.quick.presets.deleting.is_none() && hands.0.quick.pop.is_some());
        hands.press(Key::Delete);
        hands.click("Delete");
        assert!(names(hands.0).is_empty() && hands.0.quick.pop.is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Going back is one press, and the list stays open on it.
    #[test]
    fn the_history_is_gone_back_in() {
        let (mut app, ctx, dir) = app("back");
        let mut hands = Hands(&mut app, &ctx, 2.);
        hands.click("Go back");
        assert_eq!((hands.0.s.get("upscaler"), hands.0.quick.pop), (Settings::default().get("upscaler"), Some(Pop::Presets)));
        assert!(hands.0.history_rows()[1].now);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The best fit is one press from the search, has a dot on a new install until the presets were
    /// opened, and without a known PC there is none.
    #[test]
    fn the_best_fit_is_offered_once() {
        let (mut app, _, dir) = app("offer");
        app.close_pop();
        assert_eq!(app.best_offer(), None, "opened already");
        app.reco_new = true;
        assert_eq!(app.best_offer(), Some("Balanced"));
        app.go_to("suggest");
        assert_eq!((app.quick.pop, &app.quick.presets.look), (Some(Pop::Presets), &Some(Named::Preset(profiles::Id::Balanced))));
        assert_eq!(app.best_offer(), None);
        app.close_pop();
        app.hw = None;
        app.reco_new = true;
        assert_eq!(app.best_offer(), None);
        app.go_to("suggest");
        assert_eq!((app.quick.pop, app.quick.presets.look.is_none()), (Some(Pop::Presets), true));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// As many configs and lines as there can be, in every language and at the smallest window: the
    /// pop-up keeps between the bars, its buttons are in sight, and the last row can be got to.
    #[test]
    fn long_lists_scroll_inside_it() {
        let (mut app, ctx, dir) = app("long");
        for i in 0..configs::CONFIGS {
            change(&mut app, "exposure", ["0.1", "0.2", "0.3", "0.4"][i % 4], 10. * i as f64);
            let now = app.history_rows().iter().find(|r| r.now).unwrap().id;
            app.save_as(now, &format!("A config with quite a name {i}"), false).unwrap();
        }
        for i in 0..configs::STEPS {
            change(&mut app, if i % 2 == 0 { "draw_scale" } else { "traffic_density" }, ["40%", "50%", "60%", "80%"][i / 2 % 4], 1000. + 10. * i as f64);
        }
        assert!(app.history_rows().len() > SHOWN + 1);
        crate::rtl::never(&ctx);
        let mut time = 2000.;
        for size in [[1440., 900.], [960., 560.]] {
            for lang in Lang::ALL {
                app.lang = lang;
                for look in [None, Some(Named::Preset(profiles::Id::High))] {
                    app.close_pop();
                    app.open_presets();
                    (app.quick.presets.all_configs, app.quick.presets.all_steps) = (true, true);
                    app.quick.presets.look = look.clone();
                    let end = [true, false].map(|pressed| egui::Event::Key { key: Key::End, physical_key: None, pressed, repeat: false, modifiers: NONE });
                    let mut there = vec![];
                    for i in 0..12 {
                        time += 0.2;
                        there = frame(&mut app, &ctx, size, time, if i == 2 { end.to_vec() } else { vec![] });
                    }
                    let r = egui::AreaState::load(&ctx, egui::Id::unique(("vista_pop", Pop::Presets))).unwrap().rect();
                    assert!(r.top() >= top_height(size[1]) && r.bottom() <= size[1] - bar_height(size[1]) && r.left() >= side_width(size[0]) && r.right() <= size[0], "{lang:?} {size:?} {r:?}");
                    let last = if look.is_some() { fmt(app.named(words::APPLY), &[app.t("prof_high")]) } else { app.tr("Mostrar menos", "Mostrar menos", "Show less").to_owned() };
                    let at = there.iter().rfind(|(t, _)| *t == last).unwrap_or_else(|| panic!("{lang:?} {last}: {there:?}")).1;
                    assert!(r.contains_rect(at), "{lang:?} {size:?} {at:?} in {r:?}");
                }
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
