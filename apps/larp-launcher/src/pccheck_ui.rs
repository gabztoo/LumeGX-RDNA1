// The PC check in the window: its pop-up beside "Your PC" of the side panel, when it is made anew, and
// what the light beside PLAY leads to. What is judged, and every limit, is `pccheck`'s.
use crate::pccheck::{self, LineKind, PartKind, texts as pc_words};

// ---- what the check says, as the kit draws it ----

impl From<Option<pccheck::Rating>> for Rating {
    fn from(rating: Option<pccheck::Rating>) -> Rating {
        match rating {
            Some(pccheck::Rating::Good) => Rating::Good,
            Some(pccheck::Rating::Okay) => Rating::Okay,
            Some(pccheck::Rating::Borderline) => Rating::Borderline,
            Some(pccheck::Rating::Degraded) => Rating::Degraded,
            Some(pccheck::Rating::Underpowered) => Rating::Underpowered,
            None => Rating::Unidentified,
        }
    }
}

impl From<&pccheck::Line> for Mark {
    fn from(line: &pccheck::Line) -> Mark {
        use pccheck::State;
        match line.state {
            State::Fix => Mark::Fix,
            State::Better => Mark::Better,
            State::Waiting => Mark::Waiting,
            State::Ok => Mark::Fine,
            State::Unidentified => Mark::Unknown,
            State::Told | State::Optional => Mark::Know,
        }
    }
}

impl From<pccheck::Color> for Light {
    fn from(color: pccheck::Color) -> Light {
        match color {
            pccheck::Color::Green => Light::Green,
            pccheck::Color::Yellow => Light::Yellow,
            pccheck::Color::Red => Light::Red,
            pccheck::Color::Gray => Light::Gray,
        }
    }
}

/// What the button in PLAY's place puts right; none while PLAY itself stands there.
fn lack_of(button: pccheck::Button) -> Option<Lack> {
    match button {
        pccheck::Button::ChooseFolder => Some(Lack::Folder(GameExe::Missing)),
        pccheck::Button::UpdateCenter => Some(Lack::Layer),
        pccheck::Button::GetSdk => Some(Lack::Agility),
        pccheck::Button::Play | pccheck::Button::Unavailable | pccheck::Button::Running => None,
    }
}

// ---- its state ----

/// A line of the pop-up that can be opened.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum PcLine {
    Part(PartKind),
    BestFit,
    Setup(LineKind),
}
/// Where the arrow keys stand: on a line, or on its button.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PcStop {
    Line(PcLine),
    Button(PcLine),
}
#[derive(Clone)]
enum PcAct {
    Do(pccheck::Action),
    Use,
}

/// What a start would find, as last looked at, and what that was judged by.
struct StartKept {
    looked: std::time::Instant,
    s: Settings,
    start: pccheck::Start,
}

#[derive(Default)]
struct PcUi {
    checker: pccheck::Checker,
    /// The game folder as it stands in the settings, and since when.
    dir: Option<(String, std::time::Instant)>,
    /// The one the last check was started for, and when.
    asked: Option<(String, std::time::Instant)>,
    /// The check under way reads the card and its driver too: they become the window's.
    anew: bool,
    /// A page was opened from here to change something: looked at again once the player is back, with the
    /// driver (true) or without.
    away: Option<bool>,
    /// The running game would not close.
    stuck: bool,
    start: std::cell::RefCell<Option<StartKept>>,
    /// The line unfolded, one at a time; where the keys stand; and for how many frames yet it is brought into
    /// sight (its place is known only once it is drawn).
    open: Option<PcLine>,
    at: Option<PcStop>,
    reveal: u8,
    /// Where the best fit's line stands: what it would change is shown beside it while it is open.
    fit_at: Option<Rect>,
    /// When a name was copied.
    copied: Option<f64>,
}

/// One line of the pop-up, in the window's language.
struct PcRow {
    line: PcLine,
    /// Its mark; none: `glyph`.
    mark: Option<Mark>,
    glyph: &'static str,
    /// Lit: the glyph in orange, or the words in white.
    lit: bool,
    name: String,
    value: String,
    /// One small line under the value.
    note: &'static str,
    /// Five bars and their word.
    rating: Option<Rating>,
    word: &'static str,
    tone: Color32,
    text: Vec<String>,
    /// What its "?" says; empty: it has none.
    why: String,
    button: Option<(String, PcAct)>,
    /// Its button is there unopened too, and is the way ahead.
    main: bool,
}

/// How tall the head and a line are, and where the bars, the words at the right and the arrow stand, from the
/// left and from the right edge.
const PC_HEAD: f32 = 46.;
const PC_ROW: f32 = 43.;
const PC_BARS: f32 = 426.;
const PC_WORDS: f32 = 50.;
const PC_ARROW: f32 = 30.;
/// The room the "?" takes behind the longest name.
const PC_WHY: f32 = 16.;
const REVEAL: u8 = 4;

impl PcUi {
    /// The game stopped itself for want of a file since the player last chose to start without it.
    fn stopped(&self) -> bool {
        self.start.borrow().as_ref().is_some_and(|k| k.start.files_stopped)
    }
}

impl App {
    // ---- when it is made ----

    /// Once a frame: what came of the check, and one started where there is none yet or the game folder changed.
    fn poll_pc(&mut self, ctx: &egui::Context) {
        let pc = &mut self.quick.pc;
        if pc.checker.poll() && std::mem::take(&mut pc.anew) {
            self.hw = pc.checker.check().map(|c| c.read.hw.clone());
        }
        pc.stuck &= self.game_was_running;
        // The card is being read since the launcher opened: not twice.
        if self.hw_rx.is_some() {
            return;
        }
        let dir = self.s.get("game_dir").trim();
        let since = match &pc.dir {
            Some((d, since)) if d == dir => *since,
            _ => pc.dir.insert((dir.to_owned(), std::time::Instant::now())).1,
        };
        // (A folder being typed is waited for.)
        const SETTLED: std::time::Duration = std::time::Duration::from_millis(500);
        match &pc.asked {
            Some((asked, _)) if asked == dir => {}
            Some(_) if since.elapsed() < SETTLED => ctx.request_repaint_after(SETTLED),
            _ => self.check_pc(ctx, false),
        }
    }
    /// Checks this PC on a thread of its own; `anew`: the card and its driver too, which takes longer.
    fn check_pc(&mut self, ctx: &egui::Context, anew: bool) {
        let hw = if anew { None } else { self.hw.clone() };
        let dir = self.s.get("game_dir").trim().to_owned();
        let wake = ctx.clone();
        let pc = &mut self.quick.pc;
        pc.anew = hw.is_none();
        pc.checker.start(&self.root, &dir, self.s.get("extra"), hw, move || wake.request_repaint());
        pc.asked = Some((dir, std::time::Instant::now()));
    }
    /// The window is in front again: what was changed in Windows, or copied into the game's folder, shows.
    fn pc_seen_again(&mut self, ctx: &egui::Context) {
        const OLD: std::time::Duration = std::time::Duration::from_secs(20);
        let is_old = self.quick.pc.asked.as_ref().is_some_and(|(_, at)| at.elapsed() > OLD);
        if self.quick.pc.asked.is_none() || self.quick.pc.checker.busy() || self.game_was_running {
            return;
        }
        match self.quick.pc.away.take() {
            Some(anew) => self.check_pc(ctx, anew),
            None if is_old => self.check_pc(ctx, false),
            None => {}
        }
    }

    // ---- what is known ----

    /// How this PC is rated as a whole, and whether something of its setup needs fixing.
    fn pc_rating(&self) -> (Rating, bool) {
        self.quick.pc.checker.check().map_or((Rating::Unidentified, false), |c| (c.rating.into(), c.needs_fixing()))
    }
    /// The light beside PLAY, and what stands in PLAY's place. The files are looked at once a second, and at once
    /// after a choice.
    fn start_state(&self) -> pccheck::Light {
        use pccheck::Running;
        let running = match (self.game_was_running, self.quick.pc.stuck) {
            (false, _) => Running::No,
            (true, false) => Running::Yes,
            (true, true) => Running::Stuck,
        };
        let host = self.profile_host();
        let mut kept = self.quick.pc.start.borrow_mut();
        let good = kept.take().filter(|k| k.looked.elapsed() < std::time::Duration::from_secs(1) && k.start.running == running && k.s == self.s && k.start.has_layer == self.root.layer.is_some());
        let k = kept.insert(good.unwrap_or_else(|| StartKept {
            looked: std::time::Instant::now(),
            s: self.s.clone(),
            start: pccheck::Start::look(&self.root, &self.s, &host, running, self.mixed_ok),
        }));
        pccheck::light(self.quick.pc.checker.check(), &k.start)
    }

    /// What a start would find, changed for a test; it holds as long as the settings stay as they are.
    #[cfg(test)]
    fn pretend_start(&mut self, change: impl FnOnce(&mut pccheck::Start)) {
        self.quick.pc.start.take();
        self.start_state();
        if let Some(k) = self.quick.pc.start.get_mut() {
            k.looked += std::time::Duration::from_secs(600);
            change(&mut k.start);
        }
    }

    // ---- what the light leads to ----

    fn follow(&mut self, lead: pccheck::Lead, reason: pccheck::Reason) {
        match lead {
            pccheck::Lead::PcCheck(line) => {
                if self.quick.pop != Some(Pop::PcCheck) {
                    self.open_pc_check();
                }
                // What the light named is open already.
                (self.quick.pc.open, self.quick.pc.reveal) = (Some(PcLine::Setup(line)), REVEAL);
            }
            pccheck::Lead::Fix | pccheck::Lead::Why => self.show_fix(reason),
            pccheck::Lead::Files => self.go_to("parts"),
            pccheck::Lead::Setting(id) => self.go_to(id),
        }
    }
    /// What PLAY says of this reason, without PLAY: the game starts only from an answer that says so.
    fn show_fix(&mut self, reason: pccheck::Reason) {
        use pccheck::Reason;
        // It may have been put right a moment ago.
        self.quick.pc.start.take();
        let Some(layer) = self.root.layer.clone() else { return };
        match reason {
            Reason::InCloud | Reason::CutShort => {
                self.game_in_the_way();
            }
            Reason::Mixed => {
                self.releases_in_the_way();
            }
            Reason::Stuck => self.say_with(self.t("m_running_stuck"), Kind::Error, self.tr("Abrir el Administrador de tareas", "Abrir o Gerenciador de Tarefas", "Open Task Manager"), Then::TaskManager),
            Reason::CardTooOld | Reason::DriverTooOld | Reason::CardLacks => {
                if let Some(hw) = self.quick.pc.checker.check().map(|c| c.read.hw.clone()) {
                    self.tell_refused(&hw.refused, hw.too_old, false);
                }
            }
            Reason::MemoryLeft => {
                if let Some(w) = system::left_warning(self.lang) {
                    self.ask(w, Kind::Warning, Then::Play(2));
                }
            }
            Reason::AgilityOnWine => self.ask(self.t("m_agility"), Kind::Warning, Then::Play(3)),
            Reason::Mfg => {
                if let Some(folder) = play::mfg_missing(&self.s, &layer) {
                    self.ask(fmt(self.t("m_mfg_missing"), &[&folder.display().to_string()]), Kind::Warning, Then::Play(1));
                }
            }
            _ => {}
        }
    }

    // ---- the pop-up ----

    /// The check of this PC, beside its row of the side panel.
    fn open_pc_check(&mut self) {
        (self.quick.pc.open, self.quick.pc.at) = (None, None);
        // (A made-up PC stays the one it is.)
        if !cfg!(test) {
            self.quick.pc.checker.look_again(system::in_use());
        }
        self.open_pop(Pop::PcCheck, Rect::NOTHING);
    }
    fn do_pc(&mut self, act: PcAct, ctx: &egui::Context) {
        use pccheck::Action;
        match act {
            // What it would change is shown first, beside this: nothing is applied by the first press.
            PcAct::Use => self.quick.pc.open = Some(PcLine::BestFit),
            PcAct::Do(Action::Setting(page)) => {
                self.quick.pc.away = Some(false);
                paths::open(page);
            }
            PcAct::Do(Action::DriverPage(maker)) => {
                self.quick.pc.away = Some(true);
                paths::open(maker.page());
            }
            PcAct::Do(Action::Copy(name)) => {
                ctx.copy_text(name);
                self.quick.pc.copied = Some(ctx.input(|i| i.time));
            }
        }
    }

    /// Its head, which stays while the rest is scrolled: the PC's rating, what is not in it, and "Check again".
    fn pc_head(&mut self, ui: &mut egui::Ui) {
        let r = slot(ui, PC_HEAD);
        let p = ui.painter().clone();
        let lang = self.lang;
        let y = r.top() + 16.;
        let title = txt(&p, pos2(r.left() + 24., y), pc_words::YOUR_PC.get(lang), face("semibold", 17.), c::INK());
        p.hline(r.left() + 24.0..=r.right() - 24., r.bottom() - 5., Stroke::new(1., c::haze(26)));
        let Some((rating, missing, refused)) = self.quick.pc.checker.check().map(|c| (Rating::from(c.rating), c.missing(), c.refused())) else { return };

        let busy = self.quick.pc.checker.busy();
        let words = if busy { &pc_words::CHECKING } else { &pc_words::CHECK_AGAIN }.get(lang);
        let font = face("semibold", 13.);
        let wide = p.layout_no_wrap(words.to_owned(), font.clone(), c::TEXT()).size().x + 42.;
        // (Clear of the x.)
        let b = area(r.right() - 50. - wide, y - 15., wide, 30.);
        if busy {
            pc_working(&p, pos2(b.left() + 17., y));
            txt(&p, pos2(b.left() + 31., y), words, font, c::SUB());
        } else {
            let res = hit(ui, b, "pc_again");
            p.rect_filled(b, 8., c::haze((22. * ease_hover(&res)) as u8));
            if res.has_focus() {
                p.rect_stroke(b, 8., Stroke::new(2., c::FOCUS()), StrokeKind::Inside);
            }
            center(&p, pos2(b.left() + 17., y + 0.5), "\u{e895}", icon(10.5), c::TEXT());
            txt(&p, pos2(b.left() + 31., y), words, font, c::TEXT().lerp_to_gamma(c::INK(), ease_hover(&res)));
            if res.clicked() {
                self.check_pc(ui.ctx(), true);
            }
        }

        if refused {
            // No rating: the card's line and the light say why.
            return;
        }
        let word = self.rating_word(rating);
        let wide = p.layout_no_wrap(word.to_owned(), face("semibold", 12.5), c::TEXT()).size().x + 19.;
        let pill = rating_pill(&p, pos2(title.right() + 14. + wide, y), rating, word);
        if let Some(missing) = missing {
            cut(&p, Rect::from_min_max(pos2(pill.right() + 12., y - 11.), pos2(b.left() - 8., y + 11.)), Align2::LEFT_CENTER, &missing.text(lang), body(), c::SUB());
        }
    }

    /// The card, the processor and the memory; the best fit; the setup's lines; the optional ones. (`rows`: which
    /// of them these are.)
    fn pc_rows(&self, check: &pccheck::Check) -> [Vec<PcRow>; 4] {
        let lang = self.lang;
        let said = |all: &[pccheck::Words]| all.iter().map(|w| w.text(lang)).collect::<Vec<_>>();
        let button = |a: &Option<pccheck::Action>| a.as_ref().map(|a| {
            let label = a.label().text(lang);
            (if matches!(a, pccheck::Action::DriverPage(_)) { web(&label) } else { label }, PcAct::Do(a.clone()))
        });
        let parts = check.parts.iter().map(|part| {
            let known = part.rating.is_some();
            let glyph = match part.kind {
                PartKind::Card => "\u{e7f4}",
                PartKind::Processor => "\u{e950}",
                PartKind::Memory => MEMORY,
            };
            let rating = Rating::from(part.rating);
            PcRow {
                line: PcLine::Part(part.kind),
                mark: if part.refused { Some(Mark::Fix) } else { (!known).then_some(Mark::Unknown) },
                glyph,
                lit: true,
                name: part.kind.name().get(lang).to_owned(),
                value: part.value.text(lang),
                note: "",
                rating: known.then_some(rating),
                word: if known { self.rating_word(rating) } else { "" },
                tone: rating.ink(),
                text: said(&part.text),
                why: String::new(),
                button: button(&part.action),
                main: false,
            }
        });
        let used = check.fit.as_ref().is_some_and(|f| self.preset_in_use() == Some(f.profile));
        let fit = PcRow {
            line: PcLine::BestFit,
            mark: None,
            glyph: SPARK,
            lit: check.fit.is_some(),
            name: pc_words::BEST_FIT.get(lang).to_owned(),
            value: check.fit_words().text(lang),
            note: if check.fit.is_some() { pc_words::BEST_ESTIMATE.get(lang) } else { "" },
            rating: None,
            word: if used { pc_words::IN_USE.get(lang) } else { "" },
            tone: c::SUB(),
            text: Vec::new(),
            why: check.fit.as_ref().map(|f| pccheck::fit_says(f.by).text(lang)).unwrap_or_default(),
            button: check.fit.as_ref().filter(|_| !used).map(|_| (pc_words::USE_IT.get(lang).to_owned(), PcAct::Use)),
            main: true,
        };
        let line = |l: &pccheck::Line| {
            let mark = Mark::from(l);
            let says = matches!(l.state, pccheck::State::Fix | pccheck::State::Better | pccheck::State::Waiting | pccheck::State::Optional);
            PcRow {
                line: PcLine::Setup(l.kind),
                mark: Some(mark),
                glyph: "",
                lit: matches!(l.state, pccheck::State::Fix | pccheck::State::Better),
                name: l.name.text(lang),
                value: l.value.text(lang),
                note: "",
                rating: None,
                word: if says { self.mark_word(mark) } else { "" },
                tone: mark.ink(),
                text: said(&l.text),
                why: l.why(lang),
                button: button(&l.action),
                main: false,
            }
        };
        [parts.collect(), vec![fit], check.setup.iter().map(line).collect(), check.optional.iter().map(line).collect()]
    }

    fn pc_check(&mut self, ui: &mut egui::Ui) {
        let Some(check) = self.quick.pc.checker.check() else {
            let r = slot(ui, 120.);
            let words = ui.painter().layout_no_wrap(pc_words::CHECKING.get(self.lang).to_owned(), body(), c::SUB());
            let x = r.center().x - (words.size().x + 24.) / 2.;
            pc_working(ui.painter(), pos2(x + 7., r.center().y));
            ui.painter().galley(pos2(x + 24., r.center().y - words.size().y / 2.), words, c::SUB());
            return;
        };
        let lang = self.lang;
        let groups = self.pc_rows(check);
        let (done, of) = check.done();
        let done_words = check.done_words().map(|w| w.text(lang)).unwrap_or_default();
        self.pc_keys(ui, &groups);

        ui.spacing_mut().item_spacing.y = 0.;
        // The values stand in one column, past the longest name.
        let p = ui.painter().clone();
        let name = |row: &PcRow| p.layout_no_wrap(row.name.clone(), face("semibold", 14.), c::INK()).size().x;
        let value_x = groups.iter().flatten().map(name).fold(0., f32::max).clamp(142., 170.) + 72. + PC_WHY;
        let line = |ui: &mut egui::Ui| {
            let r = slot(ui, 9.);
            ui.painter().hline(r.left() + 24.0..=r.right() - 24., r.center().y, Stroke::new(1., c::haze(26)));
        };
        let heading = |ui: &mut egui::Ui, name: &str, says: &str, tone: Color32| {
            let r = slot(ui, 30.);
            let at = r.center().y + 2.;
            txt(ui.painter(), pos2(r.left() + 24., at), &capitals(name), face("head", 12.5), c::HEAD());
            ui.painter().text(pos2(r.right() - 26., at), Align2::RIGHT_CENTER, says, face("semibold", 13.), tone);
        };
        let mut act = None;
        let [parts, fit, setup, optional] = groups;
        heading(ui, pc_words::PARTS.get(lang), "", c::SUB());
        for row in &parts {
            act = self.pc_row(ui, row, value_x).or(act);
        }
        line(ui);
        for row in &fit {
            act = self.pc_row(ui, row, value_x).or(act);
        }
        line(ui);
        heading(ui, pc_words::SETUP.get(lang), &done_words, if done == of { Mark::Fine.ink() } else { c::INK() });
        for row in &setup {
            act = self.pc_row(ui, row, value_x).or(act);
        }
        line(ui);
        for row in &optional {
            act = self.pc_row(ui, row, value_x).or(act);
        }
        ui.add_space(8.);
        if self.quick.pc.reveal > 0 {
            self.quick.pc.reveal -= 1;
            ui.ctx().request_repaint();
        }
        if let Some(act) = act {
            self.do_pc(act, &ui.ctx().clone());
        }
    }

    /// What the best fit would change, beside its line and with the PC check still there: from here it is applied. Where
    /// the window has no room beside it, over its right half. Its layer and place, while it is open.
    fn pc_fit(&mut self, ctx: &egui::Context, check: Rect, room: Rect, come: f32) -> Option<(egui::LayerId, Rect)> {
        let id = self.quick.pc.checker.check()?.fit?.profile;
        let line = self.quick.pc.fit_at.filter(|_| self.quick.pc.open == Some(PcLine::BestFit))?;
        const GAP: f32 = 12.;
        let left = room.right() - check.right() - GAP;
        let beside = left >= 330.;
        let wide = if beside { left.min(480.) } else { 440f32.min(room.width()) };
        let x = if beside { check.right() + GAP } else { room.right() - wide };
        let area_id = egui::Id::unique("vista_pc_fit");
        let was = egui::AreaState::load(ctx, area_id).and_then(|a| a.size).map_or(0., |s| s.y);
        // Level with its line, which may be scrolled away; no lower than it has room for.
        let y = (line.top() - 6.).min(room.bottom() - was).max(room.top());
        let shown = egui::Area::new(area_id).order(egui::Order::Foreground).default_size(vec2(wide, room.height())).fixed_pos(pos2(x, y)).constrain_to(room).show(ctx, |ui| {
            ui.set_max_size(vec2(wide, room.height()));
            ui.set_opacity(come);
            pop_frame().inner_margin(egui::Margin::symmetric(0, 10)).show(ui, |ui| {
                page_words(ui, come);
                ui.set_width(wide - 2.);
                ui.set_max_height(room.height() - 22.);
                ui.spacing_mut().item_spacing.y = 0.;
                self.presets_look(ui, &Named::Preset(id), true);
            });
        });
        let (layer, r) = (shown.response.layer_id, shown.response.rect);
        ctx.move_to_top(layer);
        if beside {
            let y = line.center().y.clamp(r.top() + 22., (r.bottom() - 22.).max(r.top() + 22.));
            pop_point(&ctx.layer_painter(layer), pos2(r.left(), y), false, come);
        }
        Some((layer, r))
    }

    /// Where there is more below than the window has room for: it fades out there, with an arrow.
    fn pc_more(ui: &egui::Ui, rows: &egui::scroll_area::ScrollAreaOutput<()>) {
        let below = rows.content_size.y - rows.state.clamped_offset().y - rows.inner_rect.height();
        let t = (below / 24.).clamp(0., 1.);
        if t > 0. {
            let ink = pop_frame().fill;
            let r = rows.inner_rect.with_min_y(rows.inner_rect.bottom() - 34.).shrink2(vec2(2., 0.));
            linear(ui.painter(), r, Color32::TRANSPARENT, ink.gamma_multiply(t), true);
            center(ui.painter(), r.center_bottom() - vec2(0., 6.), "\u{e70d}", icon(8.), c::TEXT().gamma_multiply(t));
        }
    }

    /// The arrow keys go from line to line and to a line's button; Enter unfolds the one or presses the other.
    fn pc_keys(&mut self, ui: &egui::Ui, groups: &[Vec<PcRow>; 4]) {
        let pc = &mut self.quick.pc;
        let mut stops = Vec::new();
        for row in groups.iter().flatten() {
            if row.opens() {
                stops.push(PcStop::Line(row.line));
            }
            if row.button.is_some() && (row.main || pc.open == Some(row.line)) {
                stops.push(PcStop::Button(row.line));
            }
        }
        if stops.is_empty() {
            return;
        }
        let (down, up, tab) = ui.input_mut(|i| {
            let none = egui::Modifiers::NONE;
            (i.consume_key(none, egui::Key::ArrowDown), i.consume_key(none, egui::Key::ArrowUp), i.key_pressed(egui::Key::Tab))
        });
        if tab {
            pc.at = None;
        }
        if down || up {
            let from = pc.at.or(pc.open.map(PcStop::Line)).and_then(|at| stops.iter().position(|s| *s == at));
            let to = match from {
                Some(n) if down => (n + 1) % stops.len(),
                Some(n) => (n + stops.len() - 1) % stops.len(),
                None if down => 0,
                None => stops.len() - 1,
            };
            (pc.at, pc.reveal) = (Some(stops[to]), REVEAL);
            // One place has the keyboard, not two.
            ui.memory_mut(|m| if let Some(id) = m.focused() { m.surrender_focus(id) });
        }
    }

    /// One line, and under it what it says while it is open. What was pressed of it.
    fn pc_row(&mut self, ui: &mut egui::Ui, row: &PcRow, value_x: f32) -> Option<PcAct> {
        let p = ui.painter().clone();
        let opens = row.opens();
        let open = opens && self.quick.pc.open == Some(row.line);
        // (The best fit's opens beside this, and has the keyboard's Enter while it is open.)
        let beside_it = open && row.main;
        if row.main {
            self.quick.pc.fit_at = None;
        }
        let (left, right) = (ui.max_rect().left(), ui.max_rect().left() + ui.available_width());
        let words_font = face("semibold", 13.5);
        let wide = |s: &str, f: FontId| if s.is_empty() { 0. } else { p.layout_no_wrap(s.to_owned(), f, c::TEXT()).size().x };

        // Its button: at the line's end, or under the text where the line has no room for it.
        let mut button = row.button.clone().filter(|_| open || row.main);
        if let Some((label, PcAct::Do(pccheck::Action::Copy(_)))) = &mut button {
            let now = ui.input(|i| i.time);
            if self.quick.pc.copied.is_some_and(|at| now - at < 2.) {
                *label = pc_words::COPIED.get(self.lang).to_owned();
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
            }
        }
        let button_wide = button.as_ref().map_or(0., |(label, _)| (wide(label, face("semibold", 13.)) + 26.).max(60.));
        let word_wide = wide(row.word, words_font.clone());
        let value_wide = wide(&row.value, body());
        let end = right - PC_WORDS;
        let beside = button.is_some() && (row.main || left + value_x + value_wide + 16. + word_wide + 14. + button_wide <= end);
        let under = button.is_some() && !beside;

        let text_wide = right - 58. - left - value_x;
        let text: Vec<_> = row.text.iter().filter(|_| open).map(|t| p.layout(t.clone(), desc(), c::TEXT(), text_wide)).collect();
        let text_tall = text.iter().map(|g| g.size().y + 7.).sum::<f32>();
        let row_tall = PC_ROW + if row.note.is_empty() { 0. } else { 14. };
        let r = slot(ui, row_tall + if open && !row.main { text_tall + if under { 38. } else { 0. } + 5. } else { 0. });
        let whole = r.with_max_y(r.top() + row_tall);
        if row.main {
            self.quick.pc.fit_at = Some(whole);
        }
        let y = whole.center().y;
        // (Its name and value stand higher where a line is under them.)
        let line = if row.note.is_empty() { y } else { y - 9. };

        if open {
            p.rect_filled(r.shrink2(vec2(10., 0.)), 9., c::haze(15));
        }
        let at = self.quick.pc.at;
        if opens {
            let res = hit(ui, whole.shrink2(vec2(10., 0.)), ("pc_line", row.line));
            p.rect_filled(res.rect.shrink2(vec2(0., 1.)), 9., c::haze((14. * ease_hover(&res)) as u8));
            let here = at == Some(PcStop::Line(row.line));
            if here || res.has_focus() {
                p.rect_stroke(res.rect.shrink2(vec2(1., 2.)), 9., Stroke::new(2., c::FOCUS()), StrokeKind::Inside);
            }
            if res.clicked() || (here && !beside_it && ui.input_mut(take_enter)) {
                let pc = &mut self.quick.pc;
                pc.open = if open { None } else { Some(row.line) };
                // (By the mouse the keys go on from here, with no ring.)
                pc.at = here.then_some(PcStop::Line(row.line));
                pc.reveal = REVEAL;
                ui.ctx().request_repaint();
            } else if self.quick.pc.reveal > 0 && (here || (open && at.is_none())) {
                ui.scroll_to_rect(r, None);
            }
            center(&p, pos2(right - PC_ARROW, y + 1.), if open && !row.main { "\u{e70d}" } else { "\u{e76c}" }, icon(7.), c::SUB().lerp_to_gamma(c::INK(), ease_hover(&res)));
        }

        // Its sign and its name.
        let sign = pos2(left + 35., line);
        match row.mark {
            Some(mark) => draw_mark(&p, sign, mark),
            None => center(&p, sign + vec2(0., 0.5), row.glyph, icon(12.5), if row.main && row.lit { c::CORAL() } else { c::TEXT() }),
        }
        let ink = if row.lit { c::INK() } else { c::TEXT().lerp_to_gamma(c::SUB(), 0.5) };
        let named = cut(&p, Rect::from_min_max(pos2(left + 58., line - 11.), pos2(left + value_x - 8. - PC_WHY, line + 11.)), Align2::LEFT_CENTER, &row.name, face("semibold", 14.), ink);
        // Why it is looked at: a small "?" right behind the name. (A press on it is its own: the line does not open by it.)
        if !row.why.is_empty() {
            // (Much smaller than the marks and the ratings, and dim: it is not one of them.)
            why_mark(ui, pos2(named.right() + 13., line + 0.5), row.line, &titled(&row.name, &row.why));
        }

        // From the right: the button, the word, the bars; the value has what is left.
        let mut act = None;
        let mut edge = end;
        if let Some((label, does)) = button {
            let b = if beside { area(end + 4. - button_wide, y - 15.5, button_wide, 31.) } else { area(left + value_x, r.bottom() - 41., button_wide, 31.) };
            let here = at == Some(PcStop::Button(row.line));
            let pressed = if row.main { main_button(ui, b, "pc_use_it", &label, true).clicked() } else { self.kit_button(ui, b, ("pc_button", row.line), &label, false, true) };
            if here {
                p.rect_stroke(b.expand(2.), 9., Stroke::new(2., c::FOCUS()), StrokeKind::Outside);
                if self.quick.pc.reveal > 0 {
                    ui.scroll_to_rect(r, None);
                }
            }
            if pressed || (here && !beside_it && ui.input_mut(take_enter)) {
                act = Some(does);
            }
            if beside {
                edge = b.left() - 14.;
            }
        }
        if !row.word.is_empty() {
            edge = p.text(pos2(edge, y), Align2::RIGHT_CENTER, row.word, words_font, row.tone).left() - 16.;
        }
        if let Some(rating) = row.rating {
            edge = rating_bars(&p, pos2(left + PC_BARS, y), rating).left() - 12.;
        }
        let ink = if row.main && row.lit { c::INK() } else if row.lit { c::TEXT() } else { c::SUB() };
        let font = if row.main && row.lit { face("semibold", 14.) } else { body() };
        let room = edge - left - value_x;
        if row.main && value_wide > room {
            // A sentence, where nothing fits best: on two lines if need be.
            let words = p.layout(row.value.clone(), desc(), ink, room);
            p.galley(pos2(left + value_x, y - words.size().y / 2.), words, ink);
        } else {
            cut(&p, Rect::from_min_max(pos2(left + value_x, line - 11.), pos2(edge, line + 11.)), Align2::LEFT_CENTER, &row.value, font, ink);
        }
        if !row.note.is_empty() {
            cut(&p, Rect::from_min_max(pos2(left + value_x, y), pos2(edge, y + 20.)), Align2::LEFT_CENTER, row.note, desc(), c::SUB());
        }
        let mut top = whole.bottom() - 3.;
        for words in text {
            let tall = words.size().y;
            p.galley(pos2(left + value_x, top), words, c::TEXT());
            top += tall + 7.;
        }
        act
    }
}

impl PcRow {
    /// Whether there is anything to unfold.
    fn opens(&self) -> bool {
        if self.main { self.lit } else { !self.text.is_empty() || self.button.is_some() }
    }
}

/// Something under way beside its words.
fn pc_working(p: &egui::Painter, at: Pos2) {
    turning(p, at, 11., c::SUB(), p.ctx().input(|i| i.time));
    if system::animations() {
        p.ctx().request_repaint();
    }
}

#[cfg(test)]
mod pc_tests {
    use super::*;
    use crate::pccheck::samples;

    fn app(name: &str) -> (App, egui::Context, PathBuf) {
        let dir = std::env::temp_dir().join(format!("lumegx-pc-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(Root::at(&dir), Some("en".into()), None);
        app.news.entered = true;
        app.news.last_try = feed::now();
        app.trophies.steam_look = Some(channel().1);
        app.notice = false;
        let ctx = egui::Context::default();
        fonts(&ctx);
        lumegx_hero::fonts::install_wordmark(&ctx);
        style(&ctx);
        (app, ctx, dir)
    }
    /// The PC of the pictures: a small page file and a driver a little old.
    fn known(app: &mut App) {
        let check = samples::with(|r| {
            r.page_file = Some(samples::file(15.9, 2., &[]));
            (r.hw.gpu, r.hw.vram_gb, r.hw.cpu_name, r.hw.ram_gb) = ("AMD Radeon RX 5600 XT".into(), 5.98, Some("AMD Ryzen 5 3600 6-Core Processor".into()), 15.9);
            r.hw.driver = Some(drivers::Found::of(samples::amd("26.9.1", ""), false));
        });
        app.hw = Some(check.read.hw.clone());
        app.quick.pc.checker = pccheck::Checker::holding(check);
    }
    fn frame(app: &mut App, ctx: &egui::Context, size: [f32; 2], time: f64, keys: &[egui::Key]) -> (Vec<(String, Rect)>, Vec<egui::OutputCommand>) {
        let events = keys.iter().flat_map(|key| [true, false].map(|pressed| egui::Event::Key { key: *key, physical_key: None, pressed, repeat: false, modifiers: Default::default() })).collect();
        let input = egui::RawInput { screen_rect: Some(area(0., 0., size[0], size[1])), time: Some(time), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            app.keys(ctx);
            app.shell(ui, ctx);
        });
        out.textures_delta.clear();
        let text = |s: egui::epaint::ClippedShape| match s.shape {
            egui::Shape::Text(t) if s.clip_rect.contains(t.visual_bounding_rect().center()) => Some((t.galley.text().to_owned(), t.visual_bounding_rect())),
            _ => None,
        };
        (out.shapes.into_iter().filter_map(text).collect(), out.platform_output.commands)
    }

    /// Each line of the setup has a "?" that says, once the pointer rests on it, why it is looked at; the list grows no
    /// longer by it.
    #[test]
    fn every_line_says_why_it_is_looked_at() {
        let (mut app, ctx, dir) = app("why");
        app.quick.pc.checker = pccheck::Checker::holding(samples::with(|r| r.in_use = Some(system::InUse { ram_gb: 31.9, free_gb: 20., up_h: 3. })));
        app.open_pc_check();
        let size = [1440., 1000.];
        let mut time = 10.;
        let mut seen = vec![];
        for _ in 0..12 {
            time += 0.1;
            seen = frame(&mut app, &ctx, size, time, &[]).0;
        }
        let check = app.quick.pc.checker.check().unwrap();
        let lines: Vec<_> = check.setup.iter().chain(&check.optional).map(|l| (l.name.text(Lang::En), l.kind)).collect();
        let first = |kind: pccheck::LineKind| sentences(kind.why().get(Lang::En))[0].replace('*', "");
        let says: Vec<_> = lines.iter().map(|(_, kind)| first(*kind)).collect();
        let marks: Vec<Rect> = seen.iter().filter(|(t, _)| t == "?").map(|(_, r)| *r).collect();
        assert!(lines.len() >= 8 && marks.len() == lines.len() + 1, "the best fit has one too: {} of {}", marks.len(), lines.len());
        for (name, kind) in lines {
            let row = seen.iter().find(|(t, _)| *t == name).unwrap_or_else(|| panic!("{name}")).1;
            let mark = marks.iter().find(|m| (m.center().y - row.center().y).abs() < 6.).unwrap_or_else(|| panic!("{name}: no mark"));
            assert!(mark.left() > row.right() && mark.height() < row.height(), "{name}");
            let mut told = false;
            for i in 0..14 {
                time += 0.1;
                let events = if i == 0 { vec![egui::Event::PointerMoved(mark.center())] } else { vec![] };
                let input = egui::RawInput { screen_rect: Some(area(0., 0., size[0], size[1])), time: Some(time), events, ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| app.shell(ui, &ctx));
                out.textures_delta.clear();
                told |= out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == first(kind)));
            }
            assert!(told, "{name}");
        }
        // Pressed, it goes; pressed again, it is back, and so on; and come back to, it speaks as if never pressed.
        let mark = marks.iter().max_by(|a, b| a.top().total_cmp(&b.top())).unwrap().center();
        let mut rest = |app: &mut App, first: Vec<egui::Event>, frames: usize| {
            let mut there = false;
            for i in 0..frames {
                time += 0.1;
                let events = if i == 0 { first.clone() } else { vec![] };
                let input = egui::RawInput { screen_rect: Some(area(0., 0., size[0], size[1])), time: Some(time), events, ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| app.shell(ui, &ctx));
                out.textures_delta.clear();
                there = out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if says.iter().any(|s| s == t.galley.text())));
            }
            there
        };
        let button = |pressed| egui::Event::PointerButton { pos: mark, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        assert!(rest(&mut app, vec![egui::Event::PointerMoved(mark)], 14));
        for back in [false, true, false, true, false] {
            rest(&mut app, vec![button(true)], 1);
            assert_eq!(rest(&mut app, vec![button(false)], 6), back);
        }
        assert!(!rest(&mut app, vec![egui::Event::PointerMoved(pos2(4., 4.))], 14));
        assert!(rest(&mut app, vec![egui::Event::PointerMoved(mark)], 14));
        assert_eq!(app.quick.pc.open, None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The arrow keys, Enter and Escape are enough for all of it; nothing of the settings is touched.
    #[test]
    fn the_pc_check_is_gone_through_with_the_keyboard() {
        use egui::Key::{ArrowDown, ArrowUp, Enter, Escape};
        let (mut app, ctx, dir) = app("keys");
        known(&mut app);
        let was = app.s.clone();
        assert_eq!(app.pc_rating(), (Rating::Borderline, true));
        app.open_pc_check();
        let mut time = 1.;
        let mut press = |app: &mut App, keys: &[egui::Key]| {
            time += 0.1;
            frame(app, &ctx, [1440., 900.], time, keys);
            time += 0.1;
            frame(app, &ctx, [1440., 900.], time, &[]).0
        };
        let has = |there: &[(String, Rect)], words: &str| there.iter().any(|(t, _)| t.starts_with(words));
        let there = press(&mut app, &[]);
        for words in ["Your PC", "Borderline", "RX 5600 XT", "Best fit", "Use it", "2 of 4 done", "2 GB, fixed", "Needs fixing", "Could be better", "Optional"] {
            assert!(has(&there, words), "{words}: {there:?}");
        }
        press(&mut app, &[ArrowDown]);
        assert_eq!(app.quick.pc.at, Some(PcStop::Line(PcLine::BestFit)));
        // To the page file: past the button of the best fit. (A rated part has nothing to open.)
        press(&mut app, &[ArrowDown]);
        press(&mut app, &[ArrowDown]);
        assert_eq!(app.quick.pc.at, Some(PcStop::Line(PcLine::Setup(LineKind::PageFile))));
        let there = press(&mut app, &[Enter]);
        assert_eq!(app.quick.pc.open, Some(PcLine::Setup(LineKind::PageFile)));
        assert!(has(&there, "Memory and pagefile give about 18 GB") && has(&there, "Open setting"), "{there:?}");
        press(&mut app, &[ArrowDown]);
        assert_eq!(app.quick.pc.at, Some(PcStop::Button(PcLine::Setup(LineKind::PageFile))));
        press(&mut app, &[ArrowUp]);
        press(&mut app, &[Enter]);
        assert_eq!((app.quick.pop, app.quick.pc.open), (Some(Pop::PcCheck), None), "folded again");
        // Up to "Use it": what it would change is shown, and nothing changes.
        press(&mut app, &[ArrowUp]);
        assert_eq!(app.quick.pc.at, Some(PcStop::Button(PcLine::BestFit)));
        press(&mut app, &[Enter]);
        assert_eq!((app.quick.pop, app.quick.pc.open), (Some(Pop::PcCheck), Some(PcLine::BestFit)), "beside it, with the check still there");
        assert!(app.s == was);
        let there = press(&mut app, &[]);
        assert!(has(&there, "Your PC") && has(&there, "Apply Optimized") && has(&there, "Keep mine"), "{there:?}");
        press(&mut app, &[Escape]);
        assert_eq!((app.quick.pop, app.quick.pc.open), (Some(Pop::PcCheck), None), "the changes first");
        assert!(app.s == was);
        // Enter once more applies it, and the check stays.
        press(&mut app, &[Enter]);
        press(&mut app, &[Enter]);
        assert_eq!((app.quick.pop, app.quick.pc.open, app.preset_in_use()), (Some(Pop::PcCheck), None, Some(profiles::Id::Optimized)));
        assert!(app.s != was && has(&press(&mut app, &[]), "In use"));
        press(&mut app, &[Escape]);
        assert_eq!(app.quick.pop, None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// What the light names is open and in sight at once, in the smallest window too.
    #[test]
    fn the_light_leads_to_its_line() {
        let (mut app, ctx, dir) = app("lead");
        known(&mut app);
        let size = [960., 560.];
        frame(&mut app, &ctx, size, 1., &[]);
        app.follow(pccheck::Lead::PcCheck(LineKind::PageFile), pccheck::Reason::PageFile);
        let mut there = Vec::new();
        for i in 0..20 {
            there = frame(&mut app, &ctx, size, 1.1 + 0.05 * f64::from(i), &[]).0;
        }
        let r = there.iter().find(|(t, _)| t.starts_with("Tick")).unwrap_or_else(|| panic!("{there:?}")).1;
        assert!(r.bottom() < 560. - bar_height(560.) - 10., "{r:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A card not known: its name goes onto the clipboard, and no more.
    #[test]
    fn a_card_not_known_has_its_name_copied() {
        let (mut app, ctx, dir) = app("copy");
        app.quick.pc.checker = pccheck::Checker::holding(samples::with(|r| r.hw.gpu = "AMD Radeon 780M Graphics".into()));
        assert_eq!(app.pc_rating(), (Rating::Okay, false));
        app.open_pc_check();
        app.quick.pc.open = Some(PcLine::Part(PartKind::Card));
        let size = [1440., 900.];
        frame(&mut app, &ctx, size, 1., &[]);
        frame(&mut app, &ctx, size, 1.5, &[egui::Key::ArrowDown]);
        let (_, did) = frame(&mut app, &ctx, size, 1.6, &[egui::Key::Enter]);
        assert!(matches!(&did[..], [egui::OutputCommand::CopyText(name)] if name == "AMD Radeon 780M Graphics"), "{did:?}");
        assert!(frame(&mut app, &ctx, size, 1.7, &[]).0.iter().any(|(t, _)| t == "Copied"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// In every language, folded and with any line open, nothing of it runs into another or out of it; in the
    /// smallest window it is scrolled.
    #[test]
    fn the_pc_check_has_room_in_every_language() {
        let (mut app, ctx, dir) = app("room");
        crate::rtl::never(&ctx);
        known(&mut app);
        let mut time = 1.;
        for size in [[1440., 900.], [960., 560.]] {
            for lang in Lang::ALL {
                app.lang = lang;
                app.close_pop();
                app.open_pc_check();
                for line in [None, Some(PcLine::BestFit), Some(PcLine::Part(PartKind::Card)), Some(PcLine::Setup(LineKind::PageFile)), Some(PcLine::Setup(LineKind::Defender)), Some(PcLine::Setup(LineKind::Driver)), Some(PcLine::Setup(LineKind::Integrity))] {
                    (app.quick.pc.open, app.quick.pc.reveal) = (line, REVEAL);
                    let mut there = Vec::new();
                    for _ in 0..4 {
                        time += 0.1;
                        there = frame(&mut app, &ctx, size, time, &[]).0;
                        app.quick.pc.reveal = REVEAL;
                    }
                    let r = egui::AreaState::load(&ctx, egui::Id::unique(("vista_pop", Pop::PcCheck))).unwrap().rect();
                    assert!(r.top() >= top_height(size[1]) && r.bottom() <= size[1] - bar_height(size[1]) && r.left() >= side_width(size[0]) && r.right() <= size[0], "{lang:?} {r:?}");
                    // (What the best fit would change stands beside it, or over it where the window is small.)
                    let fit = if line == Some(PcLine::BestFit) { egui::AreaState::load(&ctx, egui::Id::unique("vista_pc_fit")).unwrap().rect() } else { Rect::NOTHING };
                    assert!(line != Some(PcLine::BestFit) || (fit.right() <= size[0] - 10. && fit.top() >= top_height(size[1]) && fit.bottom() <= size[1] - bar_height(size[1]) && (size[0] < 1400. || fit.left() > r.right())), "{lang:?} {fit:?} beside {r:?}");
                    let own: Vec<_> = there.iter().filter(|(_, at)| !fit.intersects(*at)).filter(|(t, at)| !t.trim().is_empty() && r.contains(at.center()) && at.top() > r.top() + PC_HEAD + 10.).collect();
                    for (n, (text, a)) in own.iter().enumerate() {
                        assert!(a.left() >= r.left() + 10. && a.right() <= r.right() - 10., "{lang:?} {text}: {a:?} in {r:?}");
                        for (other, b) in &own[..n] {
                            // (What is behind the pop-up is not told from it here: the page has its own places.)
                            assert!(!a.shrink(1.).intersects(b.shrink(1.)) || app.page == 6 && text == other, "{size:?} {lang:?} {line:?}: {text} {a:?} over {other} {b:?}");
                        }
                    }
                }
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
