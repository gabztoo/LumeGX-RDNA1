// Finding and changing things quickly: the search box, the popouts, the pins, the presets side by
// side, and the undo of the last change. What there is to find is `finder`'s.
use crate::configs::{self, Named, Refused, words};
use crate::finder::{self, Group, Kind as Way, More, Name};

/// What stands open over the page: one at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Pop {
    Search,
    More(More),
    /// One setting, from its pin on the side panel, beside it.
    One(&'static str),
    /// A setting's choices, in place under its row of a page.
    Choices(&'static str),
    /// The launcher's languages.
    Language,
    /// The check of this PC.
    PcCheck,
    Sound,
    State,
    /// The presets, the player's configs and the history (`presets_ui.rs`).
    Presets,
    Shortcuts,
    /// What there is to update to, over the bottom bar's line for it.
    Update,
    /// The editors of Controls: a controller's buttons, sticks and triggers; and the keys.
    Pad,
    Keys,
    /// The popup the game shows for an achievement; and the game in the player's Steam library.
    Trophy,
    Steam,
    /// The time of day, from its button on the side panel.
    Sky,
}

/// A change that can be taken back: its setting, the choices before it, and when it was made.
struct Undo {
    id: &'static str,
    before: Settings,
    at: f64,
}

/// How long the bottom bar offers to take a change back.
const UNDO_FOR: f64 = 7.;
/// As many as the side panel has room for.
/// The pins the side panel gives full rows to; more of them stand closer, then the list scrolls.
const PINS: usize = 6;

/// Something said in passing, over the page's corner: it goes by itself, unless it has
/// something to press, which stays until it is pressed or put away.
#[derive(Default)]
struct Note {
    /// Its own among all there have been ([`App::put_note`]), whatever comes and goes around it.
    id: u64,
    /// Put away: it goes out, whatever the pointer does.
    gone: bool,
    text: String,
    /// One short line under it; the code it speaks of, small beside that; and what is to be known before its button is pressed.
    line: String,
    code: String,
    foot: String,
    /// Its sign: done, worth knowing, or gone wrong. None for a word in passing.
    mark: Option<Mark>,
    /// A second way on, quieter than its button.
    also: Option<(String, NoteAct)>,
    /// Its place is beside the side panel's Components, not in the corner; on Home alone, and until the files are there.
    by_files: bool,
    /// What of the first start it lists, and how each of them stands.
    first: Vec<First>,
    rows: Vec<FirstRow>,
    /// One of them is under way: its button stops it, and stands back.
    busy: bool,
    /// What each of them is and where it comes from, for the pointer that rests on it.
    tips: Vec<String>,
    /// When it was first shown.
    at: Option<f64>,
    /// What went well is told until the player is back at the PC: something was moved or pressed since.
    met: bool,
    /// Its button, by its words, and what it leads to.
    act: Option<(String, NoteAct)>,
}
/// What a note's button leads to.
enum NoteAct {
    /// Done at once, as the answer of a question would.
    Do(Then),
    /// The updates there are, to choose from.
    Updates(Vec<Release>),
    /// The game's last crash: the whole of what is said of it, and the session whose logs can be sent.
    Crash(Box<(String, Option<String>)>),
    /// More to read, in the launcher's own window: its title and its words.
    Read(Box<(String, String)>),
    /// A pin taken off the side panel: which, and its place there.
    Pin(&'static str, usize),
}
/// How long a [`Note`] stays, in seconds.
const NOTE_FOR: f64 = 4.5;
/// The same for something that went well and has more to read, from the first move of the mouse or press since it came.
const DONE_FOR: f64 = 25.;
/// The last part of that, in which it goes out.
const NOTE_OUT: f32 = 0.22;
/// As many as are shown at once.
const NOTES_AT_ONCE: usize = 3;

impl Note {
    /// A longer one stays longer: about the time it takes to read it twice.
    fn stays(&self) -> f64 {
        if self.tells_done() {
            return DONE_FOR;
        }
        let words = self.text.chars().count() + self.line.chars().count();
        let least = if matches!(self.act, Some((_, NoteAct::Pin(..)))) { UNDO_FOR } else { NOTE_FOR };
        (2.5 + words as f64 * 0.055).clamp(least, 10.)
    }
    /// It goes by itself: a word in passing, or a pin just taken off, whose way back is offered as long as any other's.
    fn passes(&self) -> bool {
        self.gone || !self.by_files && matches!(self.act, None | Some((_, NoteAct::Pin(..)))) || self.met && self.tells_done()
    }
    /// It says that something went well, and its button only has more to read. (What went wrong waits, to be put away.)
    fn tells_done(&self) -> bool {
        !self.by_files && matches!(self.act, Some((_, NoteAct::Read(_)))) && !matches!(self.mark, Some(Mark::Fix | Mark::Know | Mark::Better))
    }
    /// It is on its way in or out at `now`: that it ends, whether the player looks or not.
    fn moves(&self, now: f64) -> bool {
        self.at.is_some_and(|at| now - at < 0.2 || (self.passes() && now - at > self.stays() - f64::from(NOTE_OUT)))
    }
}

#[derive(Default)]
struct Quick {
    /// What is said in passing ([`App::note`]), oldest first.
    notes: Vec<Note>,
    /// How many there have been.
    note_ids: u64,
    skin: Option<Option<Skin>>,
    /// The window was made see-through: it can be the rounded one, inside its shadow.
    see_through: bool,
    /// When the window hid for a game: its memory is given back once more a little later.
    trim_due: Option<std::time::Instant>,
    files: std::cell::RefCell<Option<std::rc::Rc<DisplayFiles>>>,
    /// A touchpad's swipe over a setting: when its last part came, and that it has made its step.
    swipe: (f64, bool),
    /// Keep the frame that issues Minimized(true) empty, including any extra layout passes.
    hide_frame: u64,
    /// Whether Windows was last told to leave its own shadow out (a rounded window).
    own_shadow: Option<bool>,
    /// A window that filled the screen was dragged by its top: where on the screen, how far along its top (0 to
    /// 1) and how far down it. It takes its usual size, and is moved from there once it has it.
    pull: Option<(Pos2, f32, f32)>,
    /// The popout last drawn and when it came, and the page, when, and the one before: each comes in over a moment.
    pop_at: Option<(Pop, f64)>,
    /// Since when the page is dimmed for what is open: one card in another's place leaves it so.
    dim_at: Option<f64>,
    page_at: Option<(usize, f64, usize)>,
    /// The notes shown since the launcher opened, when and in full: read again from Tools.
    told: Vec<(i64, String)>,
    /// What a note's button is to do, done in the next picture.
    asked: Option<Then>,
    /// What was open over the page, as it goes out.
    leaving: Leaving,
    /// When a light last began to run along PLAY's edge.
    sweep: Option<f64>,
    /// Home's picture as last painted, and where the whole of it lies.
    home_art: Option<(egui::TextureId, Rect)>,
    pop: Option<Pop>,
    /// What it opened from.
    anchor: Option<Rect>,
    /// Opened in this frame: the press that did it does not close it.
    fresh: bool,
    /// The setting whose choices are unfolded in it.
    unfolded: Option<&'static str>,
    /// That MVFG's controls are unfolded in the list of frame generation, as pressed there (not pressed: where it is in use).
    fg_open: Option<bool>,
    /// For how many frames yet the lit row of the game's files is brought into sight.
    hot_show: u8,
    /// The setting it was opened for, lit up.
    hot: Option<&'static str>,
    text: String,
    /// The box is to take the keyboard, with what was typed already.
    typing: bool,
    cur: usize,
    docs: Option<(Lang, Vec<finder::Doc>)>,
    /// A popout to open once its button on the page is drawn.
    wanted: Option<(More, &'static str)>,
    /// Where the side panel has the game's files, for what opens them from elsewhere.
    files_at: Option<Rect>,
    /// A setting on a page to go to and light up: when that began, and whether it is in sight.
    flash: Option<(&'static str, std::cell::Cell<Option<f64>>)>,
    /// Where the presets' pop-up is at.
    presets: PresetsPop,
    undo: Option<Undo>,
    /// Every change that can still be taken back, the last one last; those taken back, to make
    /// again; and what was just taken back, offered again for a while (stamped when first shown).
    past: Vec<Undo>,
    ahead: Vec<Undo>,
    redo: Option<(&'static str, Option<f64>)>,
    /// What the settings were put to by a step back or forth: that is not a change of its own.
    replayed: Option<Settings>,
    /// The window's top, as it was drawn in this frame ([`App::top_stays`]).
    top_bar: Option<Rect>,
    /// When the notes were last looked at with another window in front.
    away: Option<f64>,
    /// What came from elsewhere since the last look ([`App::brought_in`]): the choices before and after it.
    brought: Vec<(Settings, Settings)>,
    /// The time of the frame last drawn, for a change written down outside one.
    now: f64,
    /// The page last drawn: what was said of it, or opened on it, does not follow to another.
    seen_page: Option<usize>,
    /// The row whose button or switch was pressed in this frame: a question it leads to stands beside it.
    pressed: Option<Rect>,
    /// The same row itself, where it is in a menu; and where that menu stood in the frame last drawn.
    pressed_in: Option<Rect>,
    pop_rect: Option<Rect>,
    /// Where the page's pop-ups and questions may stand.
    room: Option<Rect>,
    /// The game's files stood open on this page when a question came up: they open again after it.
    pop_held: Option<usize>,
    /// The pin to give the keyboard to.
    pin_focus: Option<usize>,
    /// How far the pins are scrolled, where there are more than the panel has room for.
    pin_scroll: f32,
    /// The pin held and moved, and how far under its top the pointer has it.
    pin_drag: Option<(&'static str, f32)>,
    /// The newest note's first button, or the undo offer's, while one is shown: where N takes the keyboard.
    note_spot: Option<egui::Id>,
    /// What the live scenes of before made on the graphics card, until it is given back ([`App::free_cards`]).
    cards_left: Vec<std::sync::Arc<crate::scene_gl::Card>>,
    /// Where each pin is drawn, counted in rows: on its way to its place while they change places.
    pin_at: std::collections::HashMap<&'static str, f32>,
    /// The music's songs are listed: its panel is opened out.
    songs_open: bool,
    /// The speaker's row on the side panel: where the music's card belongs.
    speaker: Option<Rect>,
    /// A page of text a release's notes led to, read here.
    reader: Option<Reader>,
    /// What is open was opened from the side panel, and stays by its row there: the page's own row for it
    /// does not take it over.
    from_side: bool,
    /// What a new install has, to tell what was changed.
    fresh_choices: Option<Settings>,
    /// The player's configs, the history and what is in use (see `configs`).
    shelf: configs::Shelf,
    /// The next row drawn is the first of its list: no line over it.
    first_row: bool,
    /// What is being drawn stands beside another, with half the list's width.
    tile: bool,
    /// What is being drawn is in a popout: a setting's choices unfold in it.
    in_pop: bool,
    /// How tall what is open may be, for what fits itself to that.
    pop_tall: f32,
    /// The PC check, and what the light beside PLAY goes by (`pccheck_ui.rs`).
    pc: PcUi,
    /// What the game running was started with, by the bar's words.
    started_with: Option<[Vec<String>; 2]>,
}

/// How a popout stands.
#[derive(Clone, Copy)]
struct PopShape {
    wide: f32,
    place: PopPlace,
    /// The row it came from stays sharp while the page behind steps back.
    sharp: bool,
    /// It has an x in its corner.
    cross: bool,
    /// Its rows go from edge to edge.
    bleed: bool,
}
#[derive(Clone, Copy, PartialEq)]
enum PopPlace {
    /// Beside what it came from: the side panel's row, or a row of the other column.
    Beside,
    /// Under it, as wide as `wide` says; over it where there is more room.
    Under,
    /// In the middle of the page, under it if it fits there: one that is a page of its own.
    Middle,
}

/// The highest the bottom bar is, and what it is in the smallest windows.
fn bar_height(window: f32) -> f32 {
    if window >= 640. { 84. } else { 70. }
}

impl App {
    fn named(&self, n: Name) -> &'static str {
        match n {
            Name::Key("") => "",
            Name::Key(k) => self.t(k),
            Name::Own(es, pt, en) => self.tr(es, pt, en),
        }
    }
    fn entry_name(&self, id: &str) -> &'static str {
        finder::entry(id).map_or("", |e| self.named(e.name))
    }
    /// "Graphics › World".
    fn place_of(&self, e: &finder::Entry) -> String {
        let group = self.named(e.group.name());
        if e.group == Group::Bar { group.to_owned() } else if e.group == Group::Quick { self.named(Group::Bar.name()).to_owned() } else { format!("{} \u{203a} {group}", self.tab_name(tab_of(e.page))) }
    }
    fn upscales_here(&self) -> bool {
        !crate::backend::vulkan(&self.s) && self.display_files().fsr && play::with_upscaler(self.s.get("upscaler"))
    }
    /// Whether the Vulkan layer is chosen and FSR upscales there: what is not XeSS's, with its file here, is FSR's.
    fn fsr_on_vulkan(&self) -> bool {
        crate::backend::vulkan(&self.s) && self.display_files().fsr_vk && play::with_upscaler(self.s.get("upscaler")) && !self.xess_on_vulkan()
    }
    /// The same for XeSS.
    pub fn xess_on_vulkan(&self) -> bool {
        crate::backend::vulkan(&self.s) && self.display_files().xess_sr && self.s.get("upscaler").starts_with("xess ")
    }
    /// Whether a setting does anything on this PC with what is chosen: else it is not shown.
    fn applies(&self, id: &str) -> bool {
        match id {
            "fg_rate" => (self.upscales_here() || self.fsr_on_vulkan() || self.xess_on_vulkan()) && self.s.get("frame_generation").starts_with("mvfg "),
            "render_size" => self.render_size().is_some(),
            "sharpening" => self.upscales_here() || self.fsr_on_vulkan(),
            "fsr_version" => self.fsr_on_vulkan() || self.upscales_here() && self.s.get("upscaler").starts_with("fsr "),
            "dlss_model" => !crate::backend::vulkan(&self.s) && !self.has_rtx && self.display_files().helix_k.is_some() && self.s.get("upscaler").starts_with("dlss "),
            "fg_queue" => {
                let runs = play::fg_actual(self.s.get("frame_generation"), self.has_rtx, self.hw.as_ref().map(Hardware::is_intel), self.display_files().xess_fg, self.upscales_here(), self.display_files().helix_fg);
                play::fg_queue_applies(&runs.0)
            }
            "share_logs" => support::URL.is_some(),
            // With automated logs on there is nothing to ask.
            "crash_ask" => support::URL.is_some() && !support::may_send(&self.s),
            "rebar" => self.rebar_advice().is_some(),
            "driver" => self.hw.as_ref().is_some_and(|hw| hw.driver.is_some()),
            _ => !play::hidden(id),
        }
    }
    /// Why it cannot be changed now, if so.
    fn held(&self, id: &str) -> Option<&'static str> {
        match id {
            "frame_generation" if !self.upscales_here() && !(crate::backend::vulkan(&self.s) && play::with_upscaler(self.s.get("upscaler"))) => Some(self.tr("Necesita un reescalado: elige uno primero.", "Precisa de um upscaling: escolha um primeiro.", "Needs an upscaler: choose one first.")),
            "async_compute" if self.s.get("recording_threads") != "5" => Some(self.t("async_compute_five")),
            "suggest" if self.hw.is_none() => Some(self.t("reco_wait")),
            _ => None,
        }
    }
    /// What a setting is at, in words; empty for what is only done or opened.
    fn value_of(&self, e: &finder::Entry) -> String {
        match (e.kind, e.id) {
            (Way::Pick, id) => self.label_of(id, self.s.get(id)),
            (Way::Flip, id) => self.t(if self.is_on(id) && self.held(id).is_none() { "on" } else { "off" }).to_owned(),
            (Way::Exposure, _) => format!("{} EV", self.num(&format!("{:.1}", self.s.get("exposure").parse::<f32>().unwrap_or(0.)))),
            (Way::Volume, _) => format!("{} %", self.s.get("music_volume")),
            (Way::Rate, _) => self.s.get("frame_generation").trim_start_matches("mvfg ").replace('x', "\u{d7}"),
            (_, "profile") => self.in_use_name(),
            (_, "suggest") => self.best_preset().map_or_else(String::new, |id| self.t(profiles::profile(id).name).to_owned()),
            (_, "real_frame_cap") => match self.s.get("real_frame_cap") {
                "off" => self.t("v_off_f").to_owned(),
                fps => format!("{fps} FPS"),
            },
            (_, "render_size") => self.render_size().map_or_else(String::new, |(_, percent)| format!("{percent}%")),
            (_, "cache") => self.cache.and_then(|c| c.size).map_or_else(String::new, |size| fmt(self.t("cache_size"), &[&crate::cachesize::gb(size.all)])),
            (_, "sky") => self.sky_says().to_owned(),
            (_, "extra") => self.s.get("extra").trim().to_owned(),
            _ => String::new(),
        }
    }

    // ---- opening and closing ----

    fn open_pop(&mut self, pop: Pop, from: Rect) {
        let q = &mut self.quick;
        if q.pop == Some(pop) {
            q.pop = None;
            return;
        }
        (q.pop, q.anchor, q.fresh, q.unfolded, q.hot, q.from_side) = (Some(pop), Some(from), true, None, None, false);
        q.fg_open = None;
        if let Pop::One(id) = pop {
            q.unfolded = Some(id);
        }
    }
    fn close_pop(&mut self) {
        let q = &mut self.quick;
        (q.pop, q.unfolded, q.hot) = (None, None, None);
        q.fg_open = None;
        q.text.clear();
    }
    fn begin_search(&mut self, typed: &str) {
        self.close_pop();
        self.quick.text = typed.to_owned();
        self.quick.pop = Some(Pop::Search);
        (self.quick.fresh, self.quick.typing, self.quick.cur) = (true, true, 0);
    }
    /// To the place of a setting: its page, and its popout where it is in one, lit up.
    fn go_to(&mut self, id: &'static str) {
        let Some(e) = finder::entry(id) else { return };
        self.close_pop();
        if e.group == Group::Bar {
            self.quick.pop = Some(Pop::Sound);
            (self.quick.anchor, self.quick.fresh, self.quick.hot) = (None, true, Some(id));
            return;
        }
        // The presets are on the side panel, whatever the page.
        if id == "profile" || id == "suggest" {
            if id == "profile" { self.open_presets() } else { self.open_best_fit() }
            return;
        }
        self.page = e.page;
        match e.more {
            Some(more) => self.quick.wanted = Some((more, id)),
            None => self.quick.flash = Some((id, std::cell::Cell::new(None))),
        }
    }
    /// The game's files, opened from the side panel as a press there would, with the row of `key` lit.
    fn open_game_files(&mut self, key: &'static str) {
        self.close_pop();
        self.open_pop(Pop::More(More::Files), self.quick.files_at.unwrap_or(Rect::NOTHING));
        (self.quick.from_side, self.quick.hot) = (self.quick.files_at.is_some(), Some(key));
        self.quick.hot_show = 4;
    }
    /// The setting gone to: brought into sight, and a ring about it that fades.
    fn flash(&self, ui: &egui::Ui, id: &str, r: Rect) {
        let Some((want, since)) = &self.quick.flash else { return };
        if *want != id {
            return;
        }
        let now = ui.input(|i| i.time);
        let from = since.get().unwrap_or_else(|| {
            ui.scroll_to_rect(r.expand(30.), Some(Align::Center));
            since.set(Some(now));
            now
        });
        let left = 1. - ((now - from - 0.7) / 0.8).clamp(0., 1.) as f32;
        if left > 0. {
            ui.painter().rect_stroke(r, 11., Stroke::new(2., c::CORAL().gamma_multiply(left)), StrokeKind::Outside);
            ui.ctx().request_repaint();
        }
    }

    // ---- changing ----

    /// Takes one of the choices of a list.
    fn take_choice(&mut self, key: &str, value: &str) {
        self.set_choice(key, value);
        if value == play::HELIX_FG {
            play::helix_fg_anew(&self.s, self.root.layer.as_ref());
        }
    }
    /// Turns a switch, with all that hangs on it.
    fn turn(&mut self, key: &str) {
        let on = !self.is_on(key);
        match key {
            "share_logs" => self.answer_logs(on),
            // Off where the card itself would ask for it is a choice of its own.
            "simple_light" if !on => {
                let vram = self.hw.as_ref().map(|h| h.vram_gb);
                self.s.set(key, play::no_simple_light(vram));
            }
            // Nothing is installed by itself without the check that finds it.
            "update_check" => {
                self.s.set(key, if on { "on" } else { "off" });
                if !on {
                    self.s.set("auto_install", "off");
                } else if !matches!(self.check, Check::Checking(_)) && self.task.is_none() {
                    self.start_check();
                }
            }
            "auto_install" => {
                self.s.set(key, if on { "on" } else { "off" });
                if on {
                    self.s.set("update_check", "on");
                }
            }
            "fg_queue" if on => self.ask(fmt(self.t("m_fg_queue"), &[self.t("fg_queue_warn")]), Kind::Warning, Then::FgQueue),
            _ => {
                self.s.set(key, if on { "on" } else { "off" });
                if key == "music" {
                    self.music_switched();
                }
            }
        }
    }
    /// The scale at a step of its slider, put on and kept for the next start.
    fn change_zoom(&mut self, ctx: &egui::Context, step: u32) {
        self.set_zoom(ctx, scale_of(step));
        let _ = std::fs::write(self.root.dir.join("LumeVista.zoom"), (SCALE_LEAST + step * SCALE_STEP).to_string());
    }
    /// The scale there is, or is on its way.
    fn zoom_now(&self, ctx: &egui::Context) -> f32 {
        self.zoom_next.or(self.zoom_anim.map(|a| a.1)).unwrap_or(ctx.zoom_factor())
    }
    /// Does what an entry is for: a file opened, a folder picked, the editor of the buttons.
    fn act(&mut self, id: &str) {
        match id {
            "folder" => self.pick_game_folder(),
            "port" => paths::open(&self.root.dir.display().to_string()),
            "buttons" | "keys" => self.open_editor(id == "keys", Rect::NOTHING),
            tool => self.tool(tool),
        }
    }

    /// The editor of the keys, or of a controller's buttons, over the row of Controls it is opened by.
    fn open_editor(&mut self, keys: bool, from: Rect) {
        // (Not another page's, to be put away.)
        (self.page, self.quick.seen_page) = (3, Some(3));
        self.deck.edit(keys);
        self.open_pop(if keys { Pop::Keys } else { Pop::Pad }, from);
    }
    fn editing(&self) -> bool {
        matches!(self.quick.pop, Some(Pop::Pad | Pop::Keys))
    }

    // ---- undo ----

    /// Looks at what this frame changed: the last change of a setting can be taken back.
    fn watch_changes(&mut self, mut before: Settings, now: f64) {
        self.quick.now = now;
        // (What came from elsewhere during this frame is no change made here.)
        for (was, came) in std::mem::take(&mut self.quick.brought) {
            carry_over(&mut before, &was, &came);
        }
        self.open_shelf(&before);
        let replayed = self.quick.replayed.take().is_some_and(|to| to == self.s);
        if replayed {
            // (A step back or forth, or a change already written down.)
        } else if self.s != before {
            let changed = |e: &&finder::Entry| !for_good(e.id) && self.s.get(e.id) != before.get(e.id);
            let mut all = finder::ALL.iter().filter(changed);
            if let Some(first) = all.next() {
                let id = if all.next().is_some() { "profile" } else { first.id };
                // A slider dragged is one change, from where it began.
                let before = match self.quick.undo.take() {
                    Some(u) if u.id == id && matches!(id, "exposure" | "music_volume" | "real_frame_cap" | "upscaler" | "frame_generation" | "sky") && now - u.at < 0.6 => {
                        self.quick.past.pop();
                        u.before
                    }
                    _ => before,
                };
                self.record(id, before, now);
            }
        }
        if self.quick.undo.as_ref().is_some_and(|u| now - u.at > UNDO_FOR) {
            self.quick.undo = None;
        }
        if self.quick.redo.is_some_and(|(_, at)| at.is_some_and(|at| now - at > UNDO_FOR)) {
            self.quick.redo = None;
        }
        self.keep_history(replayed);
    }
    /// Choices that came from elsewhere (F10's menu, another window of the launcher) since `was`: Ctrl+Z is for what
    /// was changed here, so every step back or forth has them too.
    fn brought_in(&mut self, was: Settings) {
        if self.s == was {
            return;
        }
        let (now, q) = (&self.s, &mut self.quick);
        for u in q.past.iter_mut().chain(&mut q.ahead).chain(&mut q.undo) {
            carry_over(&mut u.before, &was, now);
        }
        // A change offered to be taken back that the other one took the place of.
        if q.undo.as_ref().is_some_and(|u| !steps(&u.before, now)) {
            q.undo = None;
        }
        q.brought.push((was, now.clone()));
    }
    /// Writes a change down: it is the one offered to be taken back, and Ctrl+Z reaches it
    /// after that offer is gone too.
    fn record(&mut self, id: &'static str, before: Settings, now: f64) {
        self.open_shelf(&before);
        self.keep_history(false);
        let q = &mut self.quick;
        q.past.push(Undo { id, before: before.clone(), at: now });
        if q.past.len() > 50 {
            q.past.remove(0);
        }
        q.ahead.clear();
        (q.redo, q.undo) = (None, Some(Undo { id, before, at: now }));
    }
    /// Puts the settings back as they are in `to`, by the ways that change them.
    fn restore(&mut self, to: &Settings) {
        // (A place in the day chosen by hand ended the clock's: that comes back with it.)
        if self.s.get("sky") != to.get("sky") {
            self.s.set("sky_clock", to.get("sky_clock"));
        }
        for e in finder::ALL {
            let was = to.get(e.id);
            if self.s.get(e.id) != was && !for_good(e.id) {
                self.set_choice(e.id, was);
            }
        }
        // What a suggestion wrote for the game beside them.
        if self.s.get("title_options") != to.get("title_options") {
            let before = self.s.get("title_options").to_owned();
            self.s.set("title_options", to.get("title_options").to_owned());
            let now = profiles::decode(self.s.get("title_options"));
            let gone: Vec<String> = profiles::decode(&before).into_iter().map(|(k, _)| k).filter(|k| !now.iter().any(|(n, _)| n == k)).collect();
            self.write_title_options(&gone);
        }
        self.music_switched();
        self.set_volume();
        self.quick.replayed = Some(self.s.clone());
    }
    /// Takes the last change back.
    fn undo(&mut self) {
        // (One that something from elsewhere took the place of since has nothing to take back.)
        let u = loop {
            let Some(u) = self.quick.past.pop() else { return };
            if steps(&u.before, &self.s) {
                break u;
            }
        };
        let was = self.s.clone();
        self.restore(&u.before);
        self.eve_undone(u.id);
        self.quick.ahead.push(Undo { id: u.id, before: was, at: 0. });
        (self.quick.undo, self.quick.redo) = (None, Some((u.id, None)));
    }
    /// Makes again the change last taken back.
    fn redo(&mut self) {
        let Some(u) = self.quick.ahead.pop() else { return };
        let was = self.s.clone();
        self.restore(&u.before);
        if u.id == "sky" {
            self.eve_moves();
        }
        self.quick.past.push(Undo { id: u.id, before: was, at: 0. });
        (self.quick.undo, self.quick.redo) = (None, None);
    }

    // ---- pins ----

    fn pins(&self) -> Vec<&'static str> {
        self.s.get("pins").split(' ').filter_map(finder::entry).filter(|e| e.pins()).map(|e| e.id).collect()
    }
    fn pin(&mut self, id: &'static str) {
        let mut pins = self.pins();
        match pins.iter().position(|p| *p == id) {
            Some(i) => {
                pins.remove(i);
                let name = finder::entry(id).map_or(id, |e| self.named(e.name)).to_owned();
                let (says, undo) = (self.tr("fuera del panel", "fora do painel", "off the panel"), self.tr("Deshacer", "Desfazer", "Undo").to_owned());
                self.note_with(format!("{name}: {says}"), &undo, NoteAct::Pin(id, i));
            }
            // (As many as the player likes: none makes way for another.)
            None => pins.push(id),
        }
        self.s.set("pins", pins.join(" "));
    }

    fn pin_words(&self, on: bool) -> &'static str {
        if on { self.tr("Quitar del panel", "Tirar do painel", "Take it off the panel") } else { self.tr("Poner en el panel", "Pôr no painel", "Put it on the panel") }
    }

    // ---- a setting as a row ----

    /// One setting as a row of a popout. `found`: a result of the search, by its place in it; its
    /// name leads to the setting, and the line under it says where that is.
    fn setting_row(&mut self, ui: &mut egui::Ui, id: &'static str, found: Option<usize>) {
        let Some(e) = finder::entry(id) else { return };
        if e.kind == Way::Rate {
            self.rate_slider(ui);
            return;
        }
        let held = self.held(id);
        let wide = ui.available_width();
        let pills = if e.kind == Way::Pick { self.pills(ui, id, wide) } else { None };
        let room = match e.kind {
            Way::Pick => pills.unwrap_or(190.),
            Way::Exposure | Way::Volume => 210.,
            Way::Flip => 92.,
            _ => 104.,
        };
        let p = ui.painter().clone();
        let note = if found.is_some() { self.place_of(e) } else { held.unwrap_or(if e.note.is_empty() { "" } else { self.t(e.note) }).to_owned() };
        let words = wide - room - 58.;
        // One that cannot be changed now looks it: dim, with why in the note's place.
        let name = p.layout(self.named(e.name).to_owned(), face("semibold", 14.), if held.is_some() { c::DIM() } else { c::INK() }, words);
        let under = p.layout(note.clone(), desc(), if held.is_some() && found.is_none() { held_ink() } else { c::SUB() }, words);
        let tall = (name.size().y + if note.is_empty() { 0. } else { under.size().y + 2. } + 18.).max(48.);
        let r = slot(ui, tall);
        p.hline(r.x_range(), r.top(), Stroke::new(1., c::haze(20)));
        let chosen = found.is_some_and(|i| i == self.quick.cur);
        if chosen || self.quick.hot == Some(id) {
            p.rect_filled(r.shrink(1.), 8., c::CORAL().gamma_multiply(0.16));
            p.rect_stroke(r.shrink(1.), 8., Stroke::new(1., c::CORAL()), StrokeKind::Inside);
            if ui.input(|i| i.key_pressed(egui::Key::ArrowDown) || i.key_pressed(egui::Key::ArrowUp)) {
                ui.scroll_to_rect(r, None);
            }
        }
        let text = area(r.left() + 12., r.top() + 9., words, tall - 18.);
        if found.is_some() {
            let res = hit(ui, text.expand(4.), ("found", id));
            if res.hovered() {
                p.hline(text.left()..=text.left() + name.size().x, text.top() + name.size().y, Stroke::new(1., c::INK()));
            }
            if res.clicked() {
                self.go_to(id);
                return;
            }
        }
        let below = text.top() + name.size().y + 2.;
        p.galley(text.min, name, c::INK());
        p.galley(pos2(text.left(), below), under, c::SUB());
        if held.is_some() {
            ui.interact(r, egui::Id::unique(("held_row", id)), Sense::hover()).on_hover_cursor(egui::CursorIcon::NotAllowed);
        }
        // The pin, after the name: on the side panel or not.
        if e.pins() {
            let on = self.pins().contains(&id);
            let at = area(r.right() - 10. - room - 28., r.center().y - 12., 24., 24.);
            let res = hit(ui, at, ("row_pin", id)).on_hover_text(self.pin_words(on));
            center(&p, at.center(), "\u{e718}", icon(11.), if on { c::CORAL() } else { c::DIM().lerp_to_gamma(c::INK(), ease_hover(&res)) });
            if res.clicked() {
                self.pin(id);
            }
        }
        let own = egui::Id::unique(("setting_row", id));
        let ctl = Rect::from_center_size(pos2(r.right() - 10. - room / 2., r.center().y), vec2(room, 32.));
        let press = |ui: &egui::Ui, r: Rect| {
            let res = ui.interact(r, own, if held.is_some() { Sense::hover() } else { Sense::click() });
            note_glow(ui, &res);
            res
        };
        let boxed = |r: Rect, over: &egui::Response| {
            p.rect_filled(r, 8., c::FIELD().lerp_to_gamma(c::FIELD_HOVER(), ease_hover(over)));
            p.rect_stroke(r, 8., Stroke::new(1., c::FIELD_LINE()), StrokeKind::Inside);
        };
        match e.kind {
            // A few choices: all of them in the row, the one in use lit. Nothing opens.
            Way::Pick if pills.is_some() => {
                let choices = self.choices(id);
                let now = self.s.get(id).to_owned();
                p.rect_filled(ctl, 9., c::FIELD());
                p.rect_stroke(ctl, 9., Stroke::new(1., c::FIELD_LINE()), StrokeKind::Inside);
                let mut x = ctl.left() + 3.;
                for (v, name) in choices.0.iter().zip(choices.1.iter()) {
                    let label = Self::pill_name(name);
                    let w = p.layout_no_wrap(label.to_owned(), body(), c::INK()).size().x + 22.;
                    let seg = area(x, ctl.top() + 3., w, ctl.height() - 6.);
                    x += w;
                    let there = self.offered(id, v);
                    let res = ui.interact(seg, own.with(v), if held.is_some() || !there { Sense::hover() } else { Sense::click() });
                    let on = *v == now && held.is_none();
                    if on {
                        p.rect_filled(seg, 7., c::CORAL().gamma_multiply(0.28));
                        p.rect_stroke(seg, 7., Stroke::new(1., c::CORAL()), StrokeKind::Inside);
                    } else if there && held.is_none() {
                        p.rect_filled(seg, 7., c::haze((18. * ease_hover(&res)) as u8));
                    }
                    let ink = if on { c::INK() } else if held.is_some() || !there { c::DIM() } else { c::SUB().lerp_to_gamma(c::INK(), ease_hover(&res)) };
                    center(&p, seg.center(), label, body(), ink);
                    // (On the button's upper edge: there is no room for it beside the name.)
                    p.text(pos2(seg.right() - 3., seg.top() - 2.), Align2::RIGHT_CENTER, choice_tag(id, v), face("semibold", 7.5), c::CORAL());
                    if res.clicked() {
                        self.take_choice(id, v);
                        self.chosen();
                    }
                }
            }
            Way::Pick => {
                let res = press(ui, ctl);
                boxed(ctl, &res);
                let shown = self.value_of(e);
                fit(&p, area(ctl.left() + 11., ctl.top(), ctl.width() - 34., ctl.height()), Align2::LEFT_CENTER, &shown, body(), if held.is_some() { c::DIM() } else { c::INK() });
                center(&p, pos2(ctl.right() - 13., ctl.center().y), "\u{e70d}", icon(7.), c::SUB());
                if res.clicked() {
                    self.quick.unfolded = if self.quick.unfolded == Some(id) { None } else { Some(id) };
                }
                if self.quick.unfolded == Some(id) && held.is_none() {
                    self.unfold(ui, id);
                }
            }
            Way::Flip => {
                let res = press(ui, ctl);
                let on = self.is_on(id) && held.is_none();
                let sw = area(ctl.right() - 40., ctl.center().y - 10., 38., 20.);
                p.text(pos2(sw.left() - 9., sw.center().y), Align2::RIGHT_CENTER, self.t(if on { "on" } else { "off" }), desc(), c::SUB());
                p.rect_filled(sw, 10., if on { c::CORAL() } else if held.is_some() { c::FIELD() } else { c::FIELD_LINE() });
                p.circle_filled(pos2(if on { sw.right() - 10. } else { sw.left() + 10. }, sw.center().y), 7., if on { c::BASE() } else if held.is_some() { c::DIM() } else { c::WHITE });
                if res.clicked() {
                    self.turn(id);
                }
            }
            Way::Exposure | Way::Volume => {
                let ev = e.kind == Way::Exposure;
                let (range, step, dflt) = if ev { (-2.0..=2.0, 0.1, 0.) } else { (0.0..=100.0, 1., 60.) };
                let was = self.s.get(id).parse::<f32>().unwrap_or(dflt);
                let mut v = was;
                let bar = Rect::from_min_max(ctl.min, pos2(ctl.right() - 62., ctl.bottom()));
                let res = ui.scope_builder(egui::UiBuilder::new().max_rect(bar).layout(Layout::left_to_right(Align::Center)), |ui| {
                    ui.spacing_mut().slider_width = bar.width() - 4.;
                    ui.add(egui::Slider::new(&mut v, range).step_by(step).show_value(false).trailing_fill(true))
                });
                if res.inner.double_clicked() {
                    v = dflt;
                }
                if (v - was).abs() > 0.001 {
                    self.s.set(id, if ev && v.abs() < 0.05 { "0".into() } else if ev { format!("{v:.1}") } else { format!("{v:.0}") });
                    if !ev {
                        self.set_volume();
                    }
                }
                p.text(ctl.right_center(), Align2::RIGHT_CENTER, self.value_of(e), face("semibold", 13.), c::TEXT());
            }
            _ => {
                let res = press(ui, ctl);
                boxed(ctl, &res);
                let label = match e.kind {
                    Way::Do(n) => self.named(n),
                    _ => self.t("b_open"),
                };
                let label = label.trim_end_matches(['.', '…']);
                let ink = if held.is_some() { c::DIM() } else { c::INK() };
                if id == "page" {
                    button_words(&p, ctl, &web(label), face("semibold", 13.), ink);
                } else {
                    fit(&p, ctl.shrink2(vec2(8., 0.)), Align2::CENTER_CENTER, label, face("semibold", 13.), ink);
                }
                if res.clicked() {
                    if matches!(e.kind, Way::Do(_)) {
                        self.close_pop();
                        self.act(id);
                    } else {
                        self.go_to(id);
                    }
                }
            }
        }
    }
    /// A setting's choices, side by side under its row.
    /// Whether a choice of a setting can be taken on this PC.
    fn offered(&self, id: &str, v: &str) -> bool {
        !(id == "frame_generation" && v == play::HELIX_FG) || self.display_files().helix_fg
    }
    /// A choice's name on a pill: without what stands in brackets after it.
    fn pill_name(name: &str) -> &str {
        name.split(" (").next().unwrap_or(name)
    }
    /// One control for a setting. Up to four choices that fit beside its name stand side by side
    /// in the row (the width they take); more, or longer ones, are one list under it.
    fn pills(&self, ui: &egui::Ui, id: &str, wide: f32) -> Option<f32> {
        let choices = self.choices(id);
        if !(2..=4).contains(&choices.0.len()) {
            return None;
        }
        let p = ui.painter();
        let w = choices.1.iter().map(|n| p.layout_no_wrap(Self::pill_name(n).to_owned(), body(), c::INK()).size().x + 22.).sum::<f32>() + 6.;
        (w <= wide * 0.58).then_some(w)
    }
    /// A choice was made: the list under a page's row closes. A pinned setting's menu stays, so that another can be tried,
    /// until something else is opened or pressed.
    fn chosen(&mut self) {
        self.quick.unfolded = None;
        if matches!(self.quick.pop, Some(Pop::Choices(_))) {
            self.close_pop();
        }
    }
    /// A choice was made in a list that holds more to set: it stays, wherever it stands. (In the search, that goes on.)
    fn tried(&mut self) {
        if self.quick.pop == Some(Pop::Search) {
            self.quick.typing = true;
            self.chosen();
        }
    }
    /// "1120 × 624 → 1920 × 1080": what an upscaler's choice draws and, with `out`, what comes of it.
    fn drawn_words(&self, upscaler: &str, out: bool) -> String {
        let to = profiles::output_size(&self.s);
        let words = |(w, h): (u32, u32)| format!("{w} \u{d7} {h}");
        match profiles::drawn_size(upscaler, to) {
            Some(from) if out => format!("{}  \u{2192}  {}", words(from), words(to)),
            Some(from) => words(from),
            None => String::new(),
        }
    }
    /// The file an upscaler lacks here, by its row in "Components".
    fn upscaler_lacks(&self, kind: &str) -> Option<&'static str> {
        let files = self.display_files();
        let (here, key) = match kind {
            "dlss" if self.has_rtx => (files.dlss, "st_dlss"),
            "dlss" => (files.helix.is_some(), "st_helixsr"),
            "fsr" if crate::backend::vulkan(&self.s) => (files.fsr_vk, "st_fsr"),
            "fsr" => (files.fsr, "st_fsr"),
            // (The game's own needs no file.)
            "taa" => return None,
            _ => (files.xess_sr, "st_xess"),
        };
        (!here).then_some(key)
    }
    /// The upscalers as buttons, off the first of them and the game's own at the full size the second; under them, for whichever is on, the version of it, the modes and the
    /// render size on a track, which are the same for all. One whose files are not here is gray and leads to them.
    fn upscalers(&mut self, ui: &mut egui::Ui) {
        const KINDS: [(&str, &str); 4] = [("taa", "TAA"), ("dlss", "DLSS"), ("fsr", "FSR"), ("xess", "XeSS")];
        const ID: &str = "upscaler";
        let now = self.s.get(ID).to_owned();
        let (kind_now, mode_now) = now.split_once(' ').unwrap_or_default();
        // (On the Vulkan layer a mode of DLSS runs as FSR's, and one of XeSS too where its file is not here.)
        let vulkan = crate::backend::vulkan(&self.s);
        let only_directx = |kind: &str| kind == "dlss";
        let kind_now = if vulkan && (only_directx(kind_now) || kind_now == "xess" && !self.xess_on_vulkan()) { "fsr" } else { kind_now };
        let in_use = KINDS.iter().map(|(k, _)| *k).find(|k| *k == kind_now);
        // (Off, the game itself draws at Quality's size.)
        let percent = in_use.and(profiles::mode_percent(mode_now)).unwrap_or(67);
        let tip = crate::pccheck::texts::NEEDS_DOWNLOAD.get(self.lang);
        let alone = matches!(self.quick.pop, Some(Pop::One(_) | Pop::Choices(_) | Pop::Search));
        let (mut fetch, mut take) = (None, None);
        let to = |kind: Option<&str>| match kind {
            None => "game taa".to_owned(),
            Some("taa") => play::TAA_NATIVE.to_owned(),
            Some(kind) => format!("{kind} {}", profiles::mode_at(percent)),
        };

        // Which one.
        let kinds: Vec<_> = std::iter::once((None, self.t("v_off"), None)).chain(KINDS.into_iter().filter(|(kind, _)| !(vulkan && only_directx(kind))).map(|(kind, name)| (Some(kind), name, self.upscaler_lacks(kind)))).collect();
        let at = kinds.iter().position(|(kind, _, lacks)| *kind == in_use && lacks.is_none());
        let tips: Vec<_> = kinds.iter().enumerate().filter_map(|(n, (kind, name, lacks))| match kind {
            None => Some((n, self.t("v_game_taa").to_owned(), false)),
            Some("taa") => Some((n, play::TAA_NATIVE_NAME.to_owned(), false)),
            _ if lacks.is_some() => Some((n, format!("{WANTS}{tip}"), true)),
            Some("dlss") if !self.has_rtx => Some((n, format!("{name} (HelixSR)"), false)),
            _ => None,
        }).collect();
        let names: Vec<&str> = kinds.iter().map(|k| k.1).collect();
        let r = slot(ui, 46.);
        let bar = Rect::from_min_max(pos2(r.left() + 24., r.top() + 6.), pos2(r.right() - 24., r.top() + 38.));
        if let Some(n) = segments_but(ui, bar, "upscaler_kind", &names, at, true, &tips) {
            match kinds[n] {
                (_, _, Some(row)) => fetch = Some(row),
                (kind, ..) => take = Some(to(kind)),
            }
        }
        // Left and right go through those that are here.
        if alone && ui.memory(|m| m.focused().is_none()) {
            let none = egui::Modifiers::NONE;
            let (back, on) = ui.input_mut(|i| (i.consume_key(none, egui::Key::ArrowLeft), i.consume_key(none, egui::Key::ArrowRight)));
            let here: Vec<_> = kinds.iter().filter(|k| k.2.is_none()).map(|k| k.0).collect();
            let at = here.iter().position(|k| *k == in_use).unwrap_or(0);
            let next = if on { (at + 1).min(here.len() - 1) } else if back { at.saturating_sub(1) } else { at };
            if next != at {
                take = Some(to(here[next]));
            }
        }
        // HelixSR's two networks, or FSR's versions.
        if in_use == Some("fsr") || (in_use == Some("dlss") && !self.has_rtx) {
            let r = slot(ui, 42.);
            let y = r.center().y;
            use crate::pccheck::texts as words;
            let files = self.display_files();
            // The setting; its choices as they are saved, by name and whether each is here; which is in use; what is said of
            // them, in their order; and the row in Components where one that is not here is had.
            let (key, choices, at, says, row) = if in_use == Some("fsr") {
                let own = self.own_fsr4() && !vulkan;
                let first = words::FILE_FSR.get(self.lang);
                let now = self.s.get("fsr_version");
                if own {
                    // (On a card with AMD's own FSR 4 the newest is that; on any other it is FSR 3.1.)
                    let says = format!("{NAMED}FSR 3.1{NAMED}  {first}\n\n{NAMED}FSR 4{NAMED}  {}", self.t("fsr_version_note"));
                    ("fsr_version", vec![("3.1", "3.1", true), ("newest", "4", true)], usize::from(now != "3.1"), says, "st_helixfsr")
                } else {
                    let mut says = format!("{NAMED}FSR 3.1{NAMED}  {first}\n\n{NAMED}FSR 4.1 Lite{NAMED}  {}", words::FILE_HELIX_FSR.get(self.lang));
                    let mut choices = vec![("newest", "3.1", true), ("helix", "4.1 Lite", if vulkan { files.helix_fsr_vk } else { files.helix_fsr.is_some() })];
                    if !vulkan && (self.full_fsr4() || files.helix_fsr_full.is_some()) {
                        choices.push(("helix-full", "4.1 Full", files.helix_fsr_full.is_some()));
                        says += &format!("\n\n{NAMED}FSR 4.1 Full{NAMED}  {}", self.tr("La red completa de FSR 4.1 de AMD. Más nítida que Lite, pero tarda más o menos el doble en las pruebas de HelixSR. La primera vez puede necesitar medio minuto para prepararse.", "A rede completa do FSR 4.1 da AMD. Mais nítida que a Lite, mas leva cerca do dobro do tempo nos testes do próprio HelixSR. Na primeira vez, pode precisar de meio minuto para se preparar.", "AMD's whole FSR 4.1 network. Sharper than Lite, but it takes about twice as long in HelixSR's own tests. The first time, it can need half a minute to get ready."));
                    }
                    let at = choices.iter().position(|(value, _, here)| *value == now && *here).unwrap_or(0);
                    ("fsr_version", choices, at, says, "st_helixfsr")
                }
            } else {
                let here = files.helix_k.is_some();
                let choices = vec![("e", Self::pill_name(self.t("v_model_e")), true), ("k", "Preset K", here)];
                ("dlss_model", choices, usize::from(here && self.s.get("dlss_model") == "k"), words::TWO_NETWORKS.get(self.lang).to_owned(), "st_presetk")
            };
            let names: Vec<&str> = choices.iter().map(|c| c.1).collect();
            let name = cut(ui.painter(), Rect::from_min_max(pos2(r.left() + 24., y - 12.), pos2(r.center().x - 20., y + 12.)), Align2::LEFT_CENTER, self.t(key), body(), c::SUB());
            why_mark(ui, pos2(name.right() + 13., y), ("two", key), &says);
            let wide = segments_wide(ui.painter(), &names).min(r.width() / 2. + if names.len() > 2 { 20. } else { -30. });
            // Each after the first says what it is before it is fetched, and that it has to be.
            let tips: Vec<_> = says.split("\n\n").enumerate().skip(1).filter_map(|(n, said)| {
                let here = choices.get(n)?.2;
                Some((n, if here { said.to_owned() } else { format!("{WANTS}{tip}\n\n{said}") }, !here))
            }).collect();
            if let Some(n) = segments_but(ui, Rect::from_min_max(pos2(r.right() - 24. - wide, y - 15.), pos2(r.right() - 24., y + 15.)), ("two", key), &names, Some(at), true, &tips) {
                let (value, _, here) = choices[n];
                if here { self.take_choice(key, value) } else { fetch = Some(row) }
            }
        }
        // The modes. (With none on, the game's own size is marked, and nothing here changes it.)
        let modes = in_use.filter(|kind| *kind != "taa");
        let there = modes.is_some();
        let rows: Vec<_> = profiles::MODES.iter().map(|mode| {
            let value = format!("{} {mode}", modes.unwrap_or("fsr"));
            (self.mode_name(&value), self.drawn_words(&value, true), value)
        }).collect();
        let items: Vec<KitChoice> = rows.iter().zip(profiles::MODE_PERCENTS).map(|((name, aside, _), n)| KitChoice { name, aside, there, on: n == percent, ..KitChoice::default() }).collect();
        if let Some(n) = kit_list(ui, ID, &items, alone) {
            self.take_choice(ID, &rows[n].2);
            self.tried();
        }
        // The size, on a track.
        let r = slot(ui, 78.);
        let y = r.top() + 20.;
        let name = cut(ui.painter(), Rect::from_min_max(pos2(r.left() + 24., y - 12.), pos2(r.center().x, y + 12.)), Align2::LEFT_CENTER, self.t("render_size"), body(), if there { c::SUB() } else { c::DIM() });
        why_mark(ui, pos2(name.right() + 13., y), "own_size", &titled(self.t("render_size"), self.t("render_size_note")));
        ui.painter().text(pos2(r.right() - 24., y), Align2::RIGHT_CENTER, format!("{}  \u{b7}  {percent}%", self.drawn_words(&to(Some("fsr")), false)), face("semibold", 13.), if there { c::INK() } else { c::DIM() });
        let track = Rect::from_min_max(pos2(r.left() + 36., y + 24.), pos2(r.right() - 36., y + 29.));
        if there {
            if let Some(n) = size_track(ui, "own_size", track, percent) {
                self.s.set(ID, format!("{kind_now} {}", profiles::mode_at(n)));
            }
        } else {
            let mut still = ui.new_child(egui::UiBuilder::new().max_rect(track));
            still.disable();
            size_track(&still, "own_size", track, percent);
        }
        ui.add_space(6.);
        if let Some(value) = take {
            self.take_choice(ID, &value);
        }
        if let Some(row) = fetch {
            self.open_game_files(row);
        }
    }
    /// A mode by itself, under its upscaler's name: "Quality (67%)".
    fn mode_name(&self, value: &str) -> String {
        let name = self.name_of("upscaler", value);
        let name = name.strip_suffix(" (HelixSR)").unwrap_or(&name);
        let name = ["DLSS", "FSR", "XeSS"].iter().find_map(|k| name.strip_prefix(k)).unwrap_or(name).trim_start();
        let mut letters = name.chars();
        letters.next().map_or(String::new(), |first| first.to_uppercase().chain(letters).collect())
    }
    /// The file a frame generation lacks here, by its row in "Components". (HelixSR's is for cards without NVIDIA's own.)
    fn generator_lacks(&self, kind: &str) -> Option<&'static str> {
        let files = self.display_files();
        let (here, key) = match kind {
            "fsr" => (if crate::backend::vulkan(&self.s) { files.fsr_vk } else { files.fsr }, "st_fsr"),
            "dlss" => (!self.has_rtx || files.dlss, "st_dlss"),
            "xess" => (files.xess_fg, "st_xess"),
            "helixsr" => (self.has_rtx || files.helix_fg, "st_helixsr"),
            _ => return None,
        };
        (!here).then_some(key)
    }
    /// What makes the frames of frame generation, each with its rates as buttons beside its name, or a switch where it has the
    /// one; MVFG's own controls unfold under it. One whose files are not here is gray and leads to them.
    fn generators(&mut self, ui: &mut egui::Ui) {
        enum Act {
            Take(String),
            Unfold,
            Fetch(&'static str),
        }
        const KINDS: [(&str, &str); 5] = [("fsr", "FSR"), ("mvfg", "MVFG"), ("dlss", "DLSS"), ("xess", "XeSS"), ("helixsr", "HelixSR")];
        const ID: &str = "frame_generation";
        const RATE: f32 = 84.;
        const IN: f32 = 46.;
        let choices = self.choices(ID);
        let now = self.s.get(ID).to_owned();
        let kind_of = |value: &str| KINDS.iter().map(|(k, _)| *k).find(|k| value.split_once(' ').is_some_and(|(kind, _)| kind == *k));
        let in_use = kind_of(&now);
        let open = self.quick.fg_open.unwrap_or(in_use == Some("mvfg"));
        // A choice without the name of what makes it: "Auto 30".
        let rate_of = |name: &str| ["Intel XeSS ", "FSR ", "MVFG ", "DLSS ", "HelixSR "].iter().find_map(|k| name.strip_prefix(k)).unwrap_or(name).to_owned();
        let (get, wants) = (self.t("get_it"), format!("{WANTS}{}", crate::pccheck::texts::NEEDS_DOWNLOAD.get(self.lang)));
        let (vulkan, without) = (crate::backend::vulkan(&self.s), self.t("vulkan_without"));
        // What Auto does and what goes with it, of the one in use or the first.
        let auto = fmt(self.t("fg_rate_auto"), &[now.split_once(" auto ").map_or("30", |(_, fps)| fps)]);
        // Each row's name, what stands at its end, what it does, and how it looks.
        let mut rows: Vec<(String, String, Act, KitChoice)> = Vec::new();
        let there = || KitChoice { there: true, ..KitChoice::default() };
        for (value, name) in choices.0.iter().zip(&choices.1).filter(|(v, _)| kind_of(v).is_none()) {
            rows.push((name.clone(), String::new(), Act::Take(value.clone()), KitChoice { on: *value == now, ..there() }));
        }
        // The buttons: whose row they stand in, and each one's choice, its words and the whole of its name.
        let mut buttons: Vec<(usize, Vec<(&String, String, &String)>)> = Vec::new();
        let mut stepped: Vec<&String> = Vec::new();
        for (kind, name) in KINDS {
            let on = in_use == Some(kind);
            // (HelixSR's says that it is experimental.)
            let name = if kind == "helixsr" { self.name_of(ID, play::HELIX_FG).split(": ").next().unwrap_or_default().to_owned() } else { name.to_owned() };
            // What the Vulkan layer does not have is shown, and cannot be taken.
            if vulkan && !matches!(kind, "fsr" | "mvfg") {
                if on || kind != "dlss" || self.has_rtx {
                    rows.push((name, String::new(), Act::Unfold, KitChoice { gray: true, tip: without, on, ..KitChoice::default() }));
                }
                continue;
            }
            if let Some(key) = self.generator_lacks(kind) {
                rows.push((name, get.to_owned(), Act::Fetch(key), KitChoice { gray: true, tip: &wants, on, ..there() }));
                continue;
            }
            let own: Vec<_> = choices.0.iter().zip(&choices.1).filter(|(v, _)| kind_of(v) == Some(kind)).collect();
            if own.is_empty() {
                continue;
            }
            if on {
                stepped = own.iter().map(|(v, _)| *v).collect();
            }
            if kind == "mvfg" {
                // What is in use is said at its end, also while it is folded.
                let aside = own.iter().find(|(v, _)| **v == now).map_or(String::new(), |(_, name)| rate_of(name));
                rows.push((name, aside, Act::Unfold, KitChoice { fold: Some(open), on, below: if open { RATE } else { 0. }, ..there() }));
                continue;
            }
            if let [(value, whole)] = own[..] {
                let name = if kind == "helixsr" { whole.clone() } else { format!("{name} {}", rate_of(whole)) };
                rows.push((name, String::new(), Act::Take(if on { "off".to_owned() } else { value.clone() }), KitChoice { switch: true, on, ..there() }));
                continue;
            }
            // (Its name takes the first of them, where none is.)
            let first = own.iter().find(|(v, _)| **v == now).unwrap_or(&own[0]).0.clone();
            buttons.push((rows.len(), own.into_iter().map(|(v, name)| (v, rate_of(name).split(" (").next().unwrap_or_default().to_owned(), name)).collect()));
            rows.push((name, String::new(), Act::Take(first), KitChoice { on, ..there() }));
        }
        if matches!(self.quick.pop, Some(Pop::More(_))) && let Some(note) = finder::entry(ID).map(|e| self.long_note(e)).filter(|n| !n.is_empty()) {
            choice_note(ui, &note);
        }
        let alone = matches!(self.quick.pop, Some(Pop::One(_) | Pop::Choices(_) | Pop::Search));
        let mut take = None;
        // Left and right go through the rates of the one in use.
        if alone && !stepped.is_empty() && ui.memory(|m| m.focused().is_none()) {
            let none = egui::Modifiers::NONE;
            let (back, on) = ui.input_mut(|i| (i.consume_key(none, egui::Key::ArrowLeft), i.consume_key(none, egui::Key::ArrowRight)));
            if back || on {
                let at = stepped.iter().position(|v| **v == now);
                let to = at.map_or(0, |at| if on { (at + 1).min(stepped.len() - 1) } else { at.saturating_sub(1) });
                take = (at != Some(to)).then(|| stepped[to].clone());
            }
        }
        let top = ui.cursor().top();
        let r = ui.max_rect();
        let items: Vec<KitChoice> = rows.iter().map(|(name, aside, _, looks)| KitChoice { name, aside, ..*looks }).collect();
        let picked = kit_list(ui, ID, &items, alone);
        let tall = list_tall(rows.len());
        // Where a row starts: MVFG's, unfolded, moves those under it.
        let mvfg = rows.iter().position(|(.., looks)| looks.below > 0.);
        let start = |n: usize| top + tall * n as f32 + if mvfg.is_some_and(|m| m < n) { RATE } else { 0. };
        for (n, rates) in &buttons {
            let names: Vec<&str> = rates.iter().map(|(_, name, _)| name.as_str()).collect();
            let name = ui.painter().layout_no_wrap(rows[*n].0.clone(), face("semibold", 14.), c::INK()).size().x;
            let right = r.right() - 44.;
            let mut left = r.left() + 24. + name + 12.;
            if rates.iter().any(|(v, ..)| v.contains(" auto ")) {
                why_mark(ui, pos2(left + 1., start(*n) + tall / 2.), ("fg_auto", *n), &titled("Auto", &auto));
                left += 14.;
            }
            let wide = segments_wide(ui.painter(), &names).max(46.).min(right - left);
            // (One that runs here as another says so.)
            let says: Vec<_> = rates.iter().enumerate().filter(|(_, (.., whole))| whole.contains(" (")).map(|(i, (.., whole))| (i, (*whole).clone(), false)).collect();
            if let Some(i) = segments_but(ui, area(right - wide, start(*n) + (tall - 28.) / 2., wide, 28.), ("fg_rates", *n), &names, rates.iter().position(|(v, ..)| **v == now), true, &says) {
                take = Some(rates[i].0.clone());
            }
        }
        if let Some(n) = mvfg {
            let (left, y) = (r.left() + IN, start(n) + tall);
            let mut rate = now.strip_prefix("mvfg ").unwrap_or_default().to_owned();
            let was = rate.clone();
            let track = Rect::from_min_max(pos2(left + 6., y + 46.), pos2((r.right() - 40.).min(left + 380.), y + 51.));
            self.rate_controls(ui, "menu", pos2(left, y + 17.), track, &mut rate);
            why_mark(ui, pos2(left + 68. * play::FG_TARGETS.len() as f32 + 9., y + 17.), "fg_rate", &titled(self.t("fg_rate"), &format!("{}\n\n{auto}", self.t("fg_rate_note"))));
            if rate != was {
                self.s.set(ID, format!("mvfg {rate}"));
            }
        }
        ui.add_space(6.);
        if let Some(value) = take {
            // (A press on a button: the list stays, wherever it is.)
            self.take_choice(ID, &value);
        }
        match picked.map(|n| &rows[n].2) {
            None => {}
            Some(Act::Take(value)) => {
                self.take_choice(ID, value);
                self.tried();
            }
            Some(Act::Unfold) => self.quick.fg_open = Some(!open),
            Some(Act::Fetch(key)) => self.open_game_files(key),
        }
    }
    /// A setting's choices as one list under its row: the one in use marked, a press takes one.
    fn unfold(&mut self, ui: &mut egui::Ui, id: &'static str) {
        if id == "language" {
            self.want_chinese(ui.ctx());
        }
        if id == "upscaler" {
            return self.upscalers(ui);
        }
        if id == "frame_generation" {
            return self.generators(ui);
        }
        let choices = self.choices(id);
        let now = self.s.get(id);
        let names: Vec<String> = choices.0.iter().zip(choices.1.iter()).map(|(v, name)| self.choice_says(id, v, name)).collect();
        let ps5 = if id == "console" { self.ps5_says() } else { String::new() };
        let why = |v: &str| if v == profiles::PS5_PRO { ps5.as_str() } else { "" };
        let items: Vec<KitChoice> = choices.0.iter().zip(&names).map(|(v, name)| KitChoice { name, why: why(v), tag: choice_tag(id, v), on: v == now, there: self.offered(id, v), ..KitChoice::default() }).collect();
        // Among other settings, what there is to know of it is with its choices too.
        if matches!(self.quick.pop, Some(Pop::More(_))) && let Some(note) = finder::entry(id).map(|e| self.long_note(e)).filter(|n| !n.is_empty()) {
            choice_note(ui, &note);
        }
        // The arrow keys are its own where it stands alone.
        let alone = matches!(self.quick.pop, Some(Pop::One(_) | Pop::Choices(_) | Pop::Search));
        if let Some(n) = kit_list(ui, id, &items, alone) {
            self.take_choice(id, &choices.0[n]);
            // (The search goes on.)
            self.quick.typing = self.quick.pop == Some(Pop::Search);
            self.chosen();
        }
        ui.add_space(6.);
    }

    // ---- what is said in passing ----

    /// Every note comes in here. The same again takes the place of the one that stands there: never two of it.
    fn put_note(&mut self, mut n: Note) {
        self.quick.notes.retain(|o| o.text != n.text);
        self.quick.note_ids += 1;
        n.id = self.quick.note_ids;
        self.quick.notes.push(n);
    }
    /// Says something over the page's corner for a few seconds. Nothing waits for it.
    fn note(&mut self, text: impl Into<String>) {
        self.put_note(Note { text: text.into(), ..Note::default() });
    }
    /// Says something that can be gone into, and stays until it is or is put away. One of a
    /// kind: a newer takes the place of an older.
    fn note_with(&mut self, text: impl Into<String>, label: &str, act: NoteAct) {
        self.quick.notes.retain(|n| n.act.as_ref().is_none_or(|(_, a)| std::mem::discriminant(a) != std::mem::discriminant(&act)));
        self.put_note(Note { text: text.into(), act: Some((label.to_owned(), act)), ..Note::default() });
    }
    /// What went well, went wrong or is worth knowing, said in the page's corner: the first sentence is its headline, a
    /// short rest stands under it, and a long one is a press away. Nothing stops for it.
    fn toast(&mut self, text: &str, kind: Kind) {
        let (head, rest) = question(text);
        let (head, rest) = if head.is_empty() { text.split_once(". ").map_or((text, String::new()), |(a, b)| (a, b.to_owned())) } else { (head, rest) };
        let (head, rest) = match head.split_once(". ") {
            Some((a, b)) if rest.is_empty() => (a, b.to_owned()),
            _ => (head, rest),
        };
        let long = rest.chars().count() > 110 || rest.contains('\n');
        let mark = match kind {
            Kind::Error => Mark::Fix,
            Kind::Warning => Mark::Know,
            _ => Mark::Fine,
        };
        let title = head.trim_end_matches(['.', '\u{3002}', ':']).to_owned();
        let act = long.then(|| (self.tr("Detalles", "Detalhes", "Details").to_owned(), NoteAct::Read(Box::new((title.clone(), text.to_owned())))));
        let line = if long { String::new() } else { rest };
        self.put_note(Note { text: title, line, mark: Some(mark), act, ..Note::default() });
    }
    /// [`Self::toast`] with a button that does something about it; what more there is to read is its quieter one.
    fn say_with(&mut self, text: &str, kind: Kind, label: &str, then: Then) {
        self.toast(text, kind);
        if let Some(n) = self.quick.notes.last_mut() {
            n.also = n.act.take();
            n.act = Some((label.to_owned(), NoteAct::Do(then)));
        }
    }
    /// The button of the note that has one of this kind is pressed (as [`Self::notices`] does).
    fn press_note(&mut self, i: usize) {
        if i >= self.quick.notes.len() {
            return;
        }
        let Some((_, act)) = self.quick.notes.remove(i).act else { return };
        self.note_leads(act);
    }
    /// The whole of what the newest note speaks of.
    #[cfg(test)]
    fn note_details(&mut self) {
        let n = self.quick.notes.pop().unwrap();
        self.note_leads(n.also.or(n.act).unwrap().1);
    }
    fn note_leads(&mut self, act: NoteAct) {
        match act {
            NoteAct::Do(then) => self.quick.asked = Some(then),
            NoteAct::Updates(releases) => {
                let title = self.tr("Hay una actualización disponible", "Atualização disponível", "Update available");
                self.ask(title, Kind::Info, Then::ShowCenter(releases));
            }
            NoteAct::Crash(of) => self.crash_dialog(of.0, of.1),
            NoteAct::Read(of) => self.reading = Some(*of),
            NoteAct::Pin(id, at) => {
                let mut pins = self.pins();
                if !pins.contains(&id) {
                    pins.insert(at.min(pins.len()), id);
                    self.s.set("pins", pins.join(" "));
                }
            }
        }
    }
    /// Whether the note beside Components is seen: not under something that was opened, nor while something else is at work.
    fn told_by_files(&self) -> bool {
        self.page == 6 && self.quick.pop.is_none() && (self.task.is_none() || self.first_busy().is_some()) && self.browser.is_none() && self.folder_rx.is_none() && self.dialogs.is_empty() && self.quick.notes.iter().any(|n| n.by_files && n.at.is_some() && !n.gone)
    }
    /// The notes, and the way back from the last change, over the page's lower right corner:
    /// they take no room of the page's and cover nothing of the bars.
    fn notices(&mut self, ctx: &egui::Context, page: Rect) {
        let now = ctx.input(|i| i.time);
        self.quick.note_spot = None;
        if let Some(then) = self.quick.asked.take() {
            self.run(then, ctx);
        }
        self.follow_first();
        // Its time runs only while the player looks at this window: what came meanwhile, or under a game, waits. Three
        // at once at most; the next comes when one has gone.
        let here = ctx.input(|i| i.focused);
        let away = if here { self.quick.away.take() } else { self.quick.away.replace(now) };
        if let Some(last) = away {
            // As long as nobody looked, however few pictures were drawn meanwhile.
            for n in self.quick.notes.iter_mut().filter(|n| !n.moves(last)) {
                n.at = n.at.map(|at| (at + now - last).min(now));
            }
        }
        if here {
            for n in self.quick.notes.iter_mut().take(NOTES_AT_ONCE) {
                n.at.get_or_insert(now);
            }
            // Whoever left a download to itself finds what became of it.
            let there = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::PointerMoved(_) | egui::Event::PointerButton { .. } | egui::Event::MouseWheel { .. } | egui::Event::Key { .. })));
            for n in self.quick.notes.iter_mut().filter(|n| there && !n.met && !n.gone && n.tells_done() && n.at.is_some_and(|at| now - at > 1.)) {
                // (From now on; it has come in long since.)
                (n.met, n.at) = (true, Some(now - 1.));
            }
        }
        self.quick.notes.retain(|n| !n.passes() || n.at.is_none_or(|at| now - at < n.stays()));
        if let Some((_, at)) = &mut self.quick.redo {
            at.get_or_insert(now);
        }
        let says = |app: &Self, id: &str| {
            finder::entry(id).map(|e| {
                let value = app.value_of(e);
                format!("{}: {}", app.named(e.name), value.split(" (").next().unwrap_or_default())
            })
        };
        // Not for the volume, whose slider is right there; nor while a slider is still held.
        let held = ctx.input(|i| i.pointer.any_down());
        // (Nor over an editor of Controls, which takes its changes back itself.)
        // (Nor for the launcher's own look, which its card puts back in one press: it can still be stepped back from.)
        let undo = self.quick.undo.as_ref().filter(|u| !matches!(u.id, "music_volume" | "sky" | "sky_theme" | "sky_paint" | "sky_clock" | "live_scenes" | "scenes_pause") && !self.editing() && !(matches!(u.id, "exposure" | "real_frame_cap" | "upscaler" | "frame_generation") && held)).and_then(|u| says(self, u.id));
        let redo = self.quick.redo.filter(|(id, _)| !matches!(*id, "music_volume" | "sky" | "sky_theme" | "sky_paint" | "sky_clock" | "live_scenes" | "scenes_pause")).and_then(|(id, _)| says(self, id)).map(|what| format!("{}   \u{b7}   {what}", self.tr("Deshecho", "Desfeito", "Reverted")));
        // A question over the window is answered first.
        if (undo.is_none() && redo.is_none() && self.quick.notes.is_empty()) || !self.dialogs.is_empty() {
            return;
        }
        let by_files = self.quick.files_at.filter(|_| self.told_by_files());
        let notes = std::mem::take(&mut self.quick.notes);
        // One that waits, to be pressed or for the player to come back, changes nothing by itself: no picture is drawn for it.
        if undo.is_some() || redo.is_some() || notes.iter().any(|n| if here { n.passes() } else { n.moves(now) }) {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        for n in notes.iter().filter(|n| n.at == Some(now) && n.mark.is_some()) {
            let more = match n.also.as_ref().or(n.act.as_ref()) {
                Some((_, NoteAct::Read(of))) => of.1.as_str(),
                _ => &n.line,
            };
            self.quick.told.push((paths::unix_now(), if more.is_empty() { n.text.clone() } else { format!("{}\n{more}", n.text) }));
        }
        // N takes the keyboard to the newest of them (Tab goes on through its buttons, Escape puts it away). The key is
        // looked for in `quick_keys`, before a letter opens the search.
        let newest = notes.iter().rfind(|n| n.at.is_some() && !n.gone && (!n.by_files || by_files.is_some())).map(|n| n.id);
        let newest = newest.map(|id| egui::Id::unique(("vista_notice", id))).or(undo.is_some().then(|| egui::Id::unique("vista_notice_undo")));
        let rows = notes.iter().rfind(|n| n.at.is_some() && !n.gone && (!n.by_files || by_files.is_some())).is_some_and(|n| !n.rows.is_empty());
        self.quick.note_spot = newest.map(|id| id.with(("spot", if rows { 10usize } else { 0 })));
        let (mut back, mut forth, mut gone, mut pressed, mut also, mut step, mut on) = (false, false, None, None, None, None, false);
        let plain = |text: &str, act: &str| Note { text: text.to_owned(), act: Some((act.to_owned(), NoteAct::Do(Then::Nothing))), ..Note::default() };
        // Each rises into its place and fades out of it; the ones over it come down when it has gone.
        let life = |ctx: &egui::Context, key: egui::Id, at: Option<f64>, stays: Option<f64>, y: f32| {
            let age = at.map_or(0., |at| now - at);
            let come = settle(since(ctx, now - age, 0.18));
            let go = stays.map_or(1., |s| ((s - age) as f32 / span(NOTE_OUT).max(0.001)).clamp(0., 1.));
            if let Some(s) = stays.filter(|_| here) {
                let left = s - age - f64::from(NOTE_OUT);
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(left.max(0.)));
            }
            (come * go, ctx.animate_value_with_time(key, y, span(0.16)) + 10. * (1. - come))
        };
        // Each in a place of its own, no larger than itself, and only its buttons take the
        // pointer: the page under and beside them is still pressed and turned by the wheel.
        let mut at = page.right_bottom() - vec2(16., 12.);
        if let Some(what) = &undo {
            let id = egui::Id::unique("vista_notice_undo");
            let (seen, y) = life(ctx, id.with("y"), self.quick.undo.as_ref().map(|u| u.at), Some(UNDO_FOR), at.y);
            let (did, over, tall) = Self::notice(ctx, id, pos2(at.x, y), seen, &plain(what, self.tr("Deshacer", "Desfazer", "Undo")), false, None);
            (back, on) = (did == Some(0), on | over);
            at.y -= tall + 8.;
        }
        if let Some(what) = &redo {
            let id = egui::Id::unique("vista_notice_redo");
            let (seen, y) = life(ctx, id.with("y"), self.quick.redo.and_then(|r| r.1), Some(UNDO_FOR), at.y);
            let (did, over, tall) = Self::notice(ctx, id, pos2(at.x, y), seen, &plain(what, self.tr("Rehacer", "Refazer", "Redo")), false, None);
            (forth, on) = (did == Some(0), on | over);
            at.y -= tall + 8.;
        }
        let mut held = Vec::new();
        for (i, n) in notes.iter().enumerate().rev().filter(|(_, n)| n.at.is_some()) {
            let (born, stays) = (n.at, n.passes().then(|| n.stays()));
            // Beside its row, with a point to it, and nothing in the corner moves for it.
            let row = by_files.filter(|_| n.by_files);
            if n.by_files && row.is_none() && !n.gone {
                continue;
            }
            let place = if n.by_files { pos2(page.left() + FROM_PANEL, self.quick.files_at.map_or(at.y, |r| (r.center().y + 58.).min(at.y))) } else { at };
            let (seen, y) = life(ctx, egui::Id::unique(("vista_notice_y", n.id)), born, stays, place.y);
            let point = self.quick.files_at.filter(|_| n.by_files).map(|r| r.center().y);
            let (did, over, tall) = Self::notice(ctx, egui::Id::unique(("vista_notice", n.id)), pos2(place.x, y), seen, n, true, point);
            match did.filter(|_| !n.gone) {
                Some(0) => pressed = Some(i),
                Some(1) => also = Some(i),
                Some(k @ 10..) => step = n.first.get(k - 10).copied(),
                Some(_) => gone = Some(i),
                None => {}
            }
            // (Not one put away: the pointer is still on its cross.)
            if over && seen > 0.9 && !n.gone {
                held.push(i);
            }
            if !n.by_files {
                at.y -= tall + 8.;
            }
        }
        self.quick.notes = notes;
        // Nor does a note under the pointer, or with the keyboard on it.
        for i in held {
            let n = &mut self.quick.notes[i];
            n.at = n.at.map(|at| at.max(now - n.stays() + 1.5));
        }
        // The offer does not run out under the pointer that is about to take it.
        if on {
            let least = now - (UNDO_FOR - 1.5);
            if let Some(u) = &mut self.quick.undo {
                u.at = u.at.max(least);
            }
            if let Some((_, Some(since))) = &mut self.quick.redo {
                *since = since.max(least);
            }
        }
        if back {
            self.undo();
        } else if forth {
            self.redo();
        }
        if let Some(step) = step {
            self.first_does(step);
        } else if let Some(i) = pressed {
            self.press_note(i);
        } else if let Some(i) = also {
            if let Some((_, act)) = self.quick.notes.remove(i).also {
                self.note_leads(act);
            }
        } else if let Some(i) = gone.filter(|i| *i < self.quick.notes.len()) {
            // It goes out as one whose time is up.
            let n = &mut self.quick.notes[i];
            if matches!(n.act, Some((_, NoteAct::Do(Then::Relaunch)))) {
                // Not now: the new launcher is what opens the next time.
                self.hub.restart = None;
            }
            n.gone = true;
            n.at = Some(now - n.stays() + f64::from(span(NOTE_OUT)));
            ctx.request_repaint();
        }
    }
    /// One of them, its lower right corner at `at`, `seen` of it so far: its sign, its headline, a line under that with its
    /// code, its buttons and what is to be known of them; with `close`, a cross that takes it away. Which was pressed (0 its
    /// button, 1 the quieter one, 2 the cross), whether the pointer or the keyboard is on it, and how tall it stands.
    /// Only its buttons take a press. With `point`, `at` is its lower left corner, and a point at that height leads to what it is
    /// about.
    fn notice(ctx: &egui::Context, id: egui::Id, at: Pos2, seen: f32, n: &Note, close: bool, point: Option<f32>) -> (Option<usize>, bool, f32) {
        let mut spots: Vec<(Rect, usize, &str)> = Vec::new();
        // Where the "?" of each step stands.
        let mut told: Vec<Pos2> = Vec::new();
        let body = egui::Area::new(id).order(egui::Order::Middle).interactable(false).pivot(if point.is_some() { Align2::LEFT_BOTTOM } else { Align2::RIGHT_BOTTOM }).fixed_pos(at).fade_in(false).show(ctx, |ui| {
            ui.set_opacity(seen);
            let p = ui.painter().clone();
            let of = |s: &str, f: FontId, ink: Color32, most: f32| p.layout(s.to_owned(), f, ink, most);
            let left = if n.mark.is_some() { 44. } else { 16. };
            let cross = if close { 34. } else { 8. };
            let wide_of = |s: &str| p.layout_no_wrap(s.to_owned(), strong(), c::CORAL()).size().x + 20.;
            // In one line where it is that short: the words, the button, the cross.
            let row = n.line.is_empty() && n.foot.is_empty() && n.code.is_empty() && n.also.is_none() && n.rows.is_empty();
            let head = of(&n.text, if row { strong() } else { face("semibold", 14.5) }, c::INK(), 330.);
            let line = (!n.line.is_empty()).then(|| of(&n.line, desc(), c::TEXT(), 330.));
            let code = (!n.code.is_empty()).then(|| of(&n.code, face("semibold", 11.5), c::DIM(), 330.));
            let act = n.act.as_ref().map(|a| (a.0.as_str(), wide_of(&a.0)));
            let also = n.also.as_ref().map(|a| (a.0.as_str(), wide_of(&a.0)));
            // The steps, one under the other: their numbers, what is missing, and their buttons in one column at the right.
            let steps: Vec<_> = n.rows.iter().map(|s| {
                let more = (!s.more.is_empty()).then(|| of(&s.more, FontId { size: 12., ..desc() }, c::SUB(), 330.));
                let done = (!s.done.is_empty()).then(|| of(s.done, desc(), c::SUB(), 160.));
                let ink = match s.can || done.is_some() {
                    true if s.optional => c::INK().lerp_to_gamma(c::SUB(), 0.5),
                    true => c::INK(),
                    false => c::SUB(),
                };
                (of(&s.what, face("semibold", 13.), ink, 330.), more, s.can.then(|| (s.button, wide_of(s.button))), done)
            }).collect();
            let step_tall = |what: &egui::Galley, more: Option<&std::sync::Arc<egui::Galley>>| (what.size().y + more.map_or(0., |g| g.size().y) + 12.).max(38.);
            let steps_tall = steps.iter().map(|s| step_tall(&s.0, s.1.as_ref())).sum::<f32>();
            let button_wide = steps.iter().filter_map(|s| s.2.as_ref()).map(|b| b.1).fold(0., f32::max);
            // (Those done say so there, with a tick.)
            let end_wide = steps.iter().filter_map(|s| s.3.as_ref()).map(|g| g.size().x + 32.).fold(button_wide, f32::max);
            let steps_wide = steps.iter().map(|s| 22. + (s.0.size().x + 24.).max(s.1.as_ref().map_or(0., |g| g.size().x))).fold(0., f32::max) + 18. + end_wide;
            let foot = (!n.foot.is_empty()).then(|| of(&n.foot, FontId { size: 11.5, ..desc() }, c::SUB(), if steps.is_empty() { 330. } else { steps_wide.max(330.) }));
            let size = if row {
                vec2(left + head.size().x + 10. + act.map_or(0., |a| a.1) + cross, (head.size().y + 20.).max(42.))
            } else {
                let words = [Some(&head), line.as_ref(), foot.as_ref()].into_iter().flatten().map(|g| g.size().x).fold(200., f32::max);
                let tall = 14. + if steps.is_empty() { 0. } else { steps_tall + 6. } + head.size().y + line.as_ref().map_or(0., |g| g.size().y + 3.) + if act.is_some() || also.is_some() { 38. } else if code.is_some() { 18. } else { 0. } + foot.as_ref().map_or(0., |g| g.size().y + 6.) + 13.;
                // Its buttons side by side and its code after them: as wide as they are in this language.
                let acts = [act, also].into_iter().flatten().map(|a| a.1 + 6.).sum::<f32>();
                let under = if acts > 0. { acts + code.as_ref().map_or(0., |g| g.size().x + 8.) } else { 0. };
                vec2(left + (words + cross).max(under + 14.).max(if steps.is_empty() { 0. } else { steps_wide + 14. }), tall)
            };
            let (r, _) = ui.allocate_exact_size(size, Sense::hover());
            p.add(egui::Shadow { offset: [0, 8], blur: 22, spread: 0, color: Color32::from_black_alpha(if c::light() { 90 } else { 170 }) }.as_shape(r, 10));
            p.rect_filled(r, 10., pop_fill());
            p.rect_stroke(r, 10., Stroke::new(1., c::haze(46)), StrokeKind::Inside);
            if let Some(y) = point {
                pop_point(&p, pos2(r.left(), y.clamp(r.top() + 22., r.bottom() - 22.)), false, 1.);
            }
            let x = r.left() + left;
            if close {
                spots.push((area(r.right() - 34., if row { r.center().y - 14. } else { r.top() + 7. }, 28., 28.), 2, ""));
            }
            if row {
                if let Some(mark) = n.mark {
                    draw_mark(&p, pos2(r.left() + 23., r.center().y), mark);
                }
                p.galley(pos2(x, r.center().y - head.size().y / 2.), head, c::INK());
                if let Some((words, wide)) = act {
                    spots.push((area(r.right() - cross - wide, r.center().y - 14., wide, 28.), 0, words));
                }
            } else {
                let mut y = r.top() + 14.;
                if let Some(mark) = n.mark {
                    draw_mark(&p, pos2(r.left() + 23., y + head.size().y / 2.), mark);
                }
                let mut put = |g: std::sync::Arc<egui::Galley>, gap: f32| {
                    let tall = g.size().y;
                    p.galley(pos2(x, y + gap), g, c::TEXT());
                    y += tall + gap;
                };
                put(head, 0.);
                if let Some(line) = line {
                    put(line, 3.);
                }
                if !steps.is_empty() {
                    y += 6.;
                }
                for (i, (what, more, button, done)) in steps.into_iter().enumerate() {
                    let step = step_tall(&what, more.as_ref());
                    let mid = y + step / 2.;
                    if i > 0 {
                        p.hline(x..=r.right() - 14., y, Stroke::new(1., c::haze(18)));
                    }
                    p.text(pos2(x, mid), Align2::LEFT_CENTER, format!("{}.", i + 1), face("semibold", 13.), c::CORAL());
                    let tall = what.size().y + more.as_ref().map_or(0., |g| g.size().y);
                    let top = mid - tall / 2.;
                    let under = top + what.size().y;
                    told.push(pos2(x + 22. + what.size().x + 14., top + what.size().y / 2.));
                    p.galley(pos2(x + 22., top), what, c::INK());
                    if let Some(more) = more {
                        p.galley(pos2(x + 22., under), more, c::SUB());
                    }
                    if let Some(done) = done {
                        draw_mark(&p, pos2(r.right() - 25., mid), Mark::Fine);
                        p.galley(pos2(r.right() - 44. - done.size().x, mid - done.size().y / 2.), done, c::SUB());
                    }
                    if let Some((words, _)) = button {
                        spots.push((area(r.right() - 14. - button_wide, mid - 14., button_wide, 28.), 10 + i, words));
                    }
                    y += step;
                }
                if act.is_some() || also.is_some() {
                    let mut from = x;
                    for (what, k) in [(act, 0), (also, 1)] {
                        if let Some((words, wide)) = what {
                            spots.push((area(from, y + 9., wide, 28.), k, words));
                            from += wide + 6.;
                        }
                    }
                    if let Some(code) = code {
                        p.galley(pos2(r.right() - 14. - code.size().x, y + 23. - code.size().y / 2.), code, c::DIM());
                    }
                    y += 38.;
                } else if let Some(code) = code {
                    p.galley(pos2(x, y + 4.), code, c::DIM());
                }
                if let Some(foot) = foot {
                    p.galley(pos2(x, y + 6.), foot, c::SUB());
                }
            }
            r
        });
        let r = body.inner;
        // (Of the steps the first that can be done stands out.)
        let first = spots.iter().map(|s| s.1).filter(|k| *k >= 10 && !n.busy).min().unwrap_or(usize::MAX);
        let (mut did, mut on) = (None, ctx.pointer_hover_pos().is_some_and(|p| r.contains(p)));
        for (i, (at, tip)) in told.into_iter().zip(&n.tips).enumerate().filter(|(_, (_, tip))| !tip.is_empty()) {
            egui::Area::new(id.with(("told_area", i))).order(egui::Order::Middle).fixed_pos(at - vec2(12., 13.)).fade_in(false).show(ctx, |ui| {
                ui.set_opacity(seen);
                ui.allocate_exact_size(vec2(24., 26.), Sense::hover());
                why_mark(ui, at, i, tip);
            });
        }
        for (b, k, words) in spots {
            egui::Area::new(id.with(("spot_area", k))).order(egui::Order::Middle).fixed_pos(b.min).fade_in(false).show(ctx, |ui| {
                ui.set_opacity(seen);
                ui.allocate_exact_size(b.size(), Sense::hover());
                let res = ui.interact(b, id.with(("spot", k)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                let tip = k.checked_sub(10).and_then(|k| n.tips.get(k));
                let res = if let Some(tip) = tip { res.on_hover_text(tip.as_str()) } else { res };
                let (p, over) = (ui.painter(), ease_hover(&res));
                if k == 2 {
                    p.rect_filled(b, 7., c::haze((22. * over) as u8));
                    center(p, b.center(), "\u{e711}", icon(9.), c::SUB().lerp_to_gamma(c::INK(), over));
                } else {
                    // Its button has a ground of its own; the quieter one only under the pointer.
                    p.rect_filled(b, 7., if k == first { c::CORAL().lerp_to_gamma(c::INK(), 0.22 * over) } else if k == 0 || k >= 10 { c::CORAL().gamma_multiply(0.16 + 0.12 * over) } else { c::haze((22. * over) as u8) });
                    button_words(p, b.expand2(vec2(8., 0.)), words, strong(), if k == first { c::ON_CORAL() } else if k == 0 || k >= 10 { c::CORAL() } else { c::SUB() }.lerp_to_gamma(c::INK(), over));
                }
                if res.has_focus() {
                    p.rect_stroke(b, 7., Stroke::new(2., c::INK()), StrokeKind::Inside);
                    on = true;
                    if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                        res.surrender_focus();
                        did = close.then_some(2);
                    }
                }
                if res.clicked() {
                    did = Some(k);
                }
            });
        }
        (did, on, r.height())
    }

    // ---- the popouts ----

    /// A row that opens the settings of `more` in a popout, with how many are not as they came.
    fn more_row(&mut self, ui: &mut egui::Ui, more: More) {
        let rows = self.rows_of(more);
        if self.quick.fresh_choices.is_none() {
            self.quick.fresh_choices = Some(play::fresh(self.root.layer.as_ref()));
        }
        let changed = self.quick.fresh_choices.as_ref().map_or(0, |f| rows.iter().filter(|id| self.s.get(id) != f.get(id)).count());
        let value = if changed > 0 {
            format!("{changed} {}", self.tr("personalizados", "personalizados", "customized"))
        } else {
            self.tr("Sin cambios", "Sem alterações", "No changes").to_owned()
        };
        let (id, glyph, name, note) = self.more_says(more);
        self.pop_row(ui, more, KitRow { id, glyph, name, note, value: &value, pin: (more == More::Testers).then_some("extra"), ..KitRow::default() });
    }
    /// The row that opens the popout `more`.
    fn pop_row(&mut self, ui: &mut egui::Ui, more: More, row: KitRow) {
        let (name, note) = (row.name, row.note);
        let done = self.kit_row(ui, KitRow { ctl: Ctl::Right, ..row });
        if self.quick.tile && !note.is_empty() {
            row_tips(ui, &done, ("more_note", name), &titled(name, note));
        }
        // One of its settings was asked for: its row is brought into sight, then it opens with that lit.
        if let Some((_, inside)) = self.quick.wanted.filter(|w| w.0 == more) {
            if ui.clip_rect().contains_rect(done.rect) {
                self.quick.wanted = None;
                self.close_pop();
                self.open_pop(Pop::More(more), done.rect);
                self.quick.hot = Some(inside);
            } else {
                ui.scroll_to_rect(done.rect, Some(Align::Center));
                ui.ctx().request_repaint();
            }
            return;
        }
        self.opens(done, Pop::More(more));
    }
    /// A popout's own id, icon, name and what it is for.
    fn more_says(&self, more: More) -> (&'static str, &'static str, &'static str, &'static str) {
        match more {
            More::Stutter => ("more_stutter", "\u{e713}", self.tr("Shaders y pipelines", "Shaders e pipelines", "Shaders and pipelines"), self.tr("Para los tirones y el primer inicio.", "Para engasgos e a primeira abertura.", "For stutter and the first start.")),
            More::Fine => ("more_fine", BRANCH, self.tr("Ajuste fino", "Ajuste fino", "Fine-tuning"), self.tr("Para comparar y probar.", "Para comparar e testar.", "For comparing and testing.")),
            More::Testers => ("more_testers", FLASK, self.t("extra_title"), ""),
            More::Files => ("more_files", "\u{e7b8}", self.t("grp_status"), self.tr("El juego tiene todo lo que necesita.", "O jogo tem tudo de que precisa.", "Everything the game needs is here.")),
            More::Back => ("more_back", "\u{e777}", self.tr("Versión anterior", "Versão anterior", "Previous version"), self.tr("Por si una nueva da problemas.", "Para o caso de uma nova dar problemas.", "In case a new one gives trouble.")),
            More::Notes => ("more_notes", "\u{e946}", self.launcher_word(), self.tr("Qué trae su última versión.", "O que há na última versão dele.", "What is in its newest version.")),
        }
    }
    fn rows_of(&self, more: More) -> Vec<&'static str> {
        finder::ALL.iter().filter(|e| e.more == Some(more) && self.applies(e.id)).map(|e| e.id).collect()
    }

    /// How each popout stands: its width, where, and what it keeps of the page behind it.
    fn pop_shape(&self) -> PopShape {
        let shape = |wide, place| PopShape { wide, place, sharp: true, cross: true, bleed: false };
        match self.quick.pop {
            // Results come from the search box; nothing of the page is theirs.
            Some(Pop::Search) => PopShape { sharp: false, cross: false, bleed: true, ..shape(480., PopPlace::Under) },
            // As wide as its row, right under it: it has no x of its own.
            Some(Pop::Choices(_)) => PopShape { cross: false, bleed: true, ..shape(self.quick.anchor.map_or(430., |r| r.width().max(400.)), PopPlace::Under) },
            // (Its choices have their sizes beside them.)
            Some(Pop::One("upscaler")) => PopShape { bleed: true, ..shape(540., PopPlace::Beside) },
            Some(Pop::One(_)) => PopShape { bleed: true, ..shape(380., PopPlace::Beside) },
            Some(Pop::Language) => PopShape { bleed: true, ..shape(300., PopPlace::Beside) },
            Some(Pop::More(_)) => PopShape { bleed: true, ..shape(532., PopPlace::Beside) },
            Some(Pop::PcCheck) => PopShape { bleed: true, ..shape(690., PopPlace::Beside) },
            // The list is wider than what one of them would change.
            Some(Pop::Presets) => PopShape { bleed: true, ..shape(if self.quick.presets.look.is_some() { 580. } else { 740. }, PopPlace::Beside) },
            Some(Pop::Sound) => shape(420., PopPlace::Beside),
            // (Narrow: beside it on Home stands the whole car whose paint is chosen.)
            Some(Pop::Sky) => PopShape { cross: false, bleed: true, ..shape(332., PopPlace::Beside) },
            Some(Pop::State) => shape(400., PopPlace::Under),
            Some(Pop::Update) => shape(430., PopPlace::Under),
            // (They cover most of the page, the row they came from too.)
            Some(Pop::Pad | Pop::Keys) => PopShape { sharp: false, ..shape(988., PopPlace::Middle) },
            Some(Pop::Trophy) => PopShape { bleed: true, ..shape(660., PopPlace::Middle) },
            Some(Pop::Steam) => PopShape { bleed: true, ..shape(520., PopPlace::Middle) },
            Some(Pop::Shortcuts) | None => shape(460., PopPlace::Under),
        }
    }
    /// How far what is open has come in, 0 to 1.
    fn pop_come(&self, ctx: &egui::Context) -> f32 {
        Self::come(ctx, self.quick.pop_at.filter(|(was, _)| Some(*was) == self.quick.pop).map(|(_, at)| at))
    }
    /// How far the page has stepped back for it. Not anew for each card: the page would light up between two.
    fn page_back(&self, ctx: &egui::Context) -> f32 {
        Self::come(ctx, self.quick.dim_at)
    }
    fn come(ctx: &egui::Context, at: Option<f64>) -> f32 {
        let since = at.map_or(0., |at| ctx.input(|i| i.time) - at);
        let come = if system::animations() { ((since / 0.12) as f32).clamp(0., 1.) } else { 1. };
        1. - (1. - come).powi(3)
    }
    /// What is open, over the page and between the bars. It closes with Escape or a press beside it.
    fn show_pop(&mut self, ctx: &egui::Context, page: Rect) {
        // A question, or something under way in its own window, comes first.
        // (One asked from the menu that is open stands beside it: the menu stays, and answers nothing meanwhile.)
        let asked = self.browser.is_none() && self.dialogs.front().is_some_and(|d| d.over.is_some_and(|(pop, _)| self.quick.pop == Some(pop)));
        if !asked && (!self.dialogs.is_empty() || self.browser.is_some()) {
            // The game's files come back once the question is answered: the next of them is a press away.
            if self.quick.pop == Some(Pop::More(More::Files)) {
                self.quick.pop_held = Some(self.page);
            }
            self.quick.pop = None;
        } else if let Some(page) = self.quick.pop_held.take()
            && self.quick.pop.is_none() && page == self.page
        {
            self.quick.pop = Some(Pop::More(More::Files));
        }
        let Some(pop) = self.quick.pop else {
            (self.quick.pop_at, self.quick.dim_at) = (None, None);
            return;
        };
        // It comes in over a moment, rising a little; the one before it is gone at once.
        let now = ctx.input(|i| i.time);
        if self.quick.pop_at.is_none_or(|(was, _)| was != pop) {
            // (The page is not dimmed for the theme's card.)
            if self.quick.pop_at.is_none_or(|(was, _)| was == Pop::Sky) {
                self.quick.dim_at = Some(now);
            }
            self.quick.pop_at = Some((pop, now));
        }
        let come = self.pop_come(ctx);
        if come < 1. {
            ctx.request_repaint();
        }
        let fresh = std::mem::take(&mut self.quick.fresh);
        // A key asked for by the keys' editor is that key's alone, Escape too; and a list open over an
        // editor is what Escape or a press beside it closes, not the editor.
        let busy = asked || (self.editing() && self.deck.listening()) || egui::Popup::is_any_open(ctx);
        if !busy && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            // The choices unfolded in a result fold first, and the presets go a step back.
            if pop == Pop::Search && self.quick.unfolded.take().is_some() {
                self.quick.typing = true;
            } else if pop == Pop::PcCheck && self.quick.pc.open == Some(PcLine::BestFit) {
                self.quick.pc.open = None;
            } else if pop != Pop::Presets || !self.presets_back() {
                self.close_pop();
            }
            ctx.request_repaint();
            return;
        }
        let shape = self.pop_shape();
        let room = Rect::from_min_max(page.min + vec2(12., 8.), page.max - vec2(12., 8.));
        let anchor = self.quick.anchor.filter(|r| r.is_finite()).unwrap_or(match pop {
            Pop::Shortcuts => Rect::from_center_size(pos2(page.center().x, page.top()), vec2(460., 0.)),
            _ => area(page.right() - 12., page.top() - 10., 0., 0.),
        });
        // The page takes no press and no wheel while it is open: a press on it only closes this.
        egui::Area::new(egui::Id::unique("vista_pop_veil")).order(egui::Order::Middle).fixed_pos(page.min).sense(Sense::click()).show(ctx, |ui| {
            ui.allocate_exact_size(page.size(), Sense::click_and_drag());
        });
        // Beside a row of the page it takes the page's other half, narrower where that is.
        let half = (anchor.left() - room.left()).max(room.right() - anchor.right()) - 24.;
        let wide = if shape.place == PopPlace::Beside && half >= 380. { shape.wide.min(half) } else { shape.wide }.min(room.width());
        let (below, above) = (room.bottom() - anchor.bottom() - 6., anchor.top() - 6. - room.top());
        // Beside the side panel's row, or in the page's other half; under or over the row where the
        // page is too narrow for that.
        const OFF: f32 = 24.;
        let from_side = anchor.right() <= page.left() + 1.;
        let beside = shape.place == PopPlace::Beside && (from_side || room.left() + wide + OFF <= anchor.left() || anchor.right() + OFF + wide <= room.right());
        let middle = shape.place == PopPlace::Middle;
        let up = !beside && !middle && below < 300. && above > below;
        let tall = if beside || middle { room.height() } else { (if up { above } else { below }).clamp(200., room.height()) };
        // How tall it was in the last frame: what stands beside something is put by its middle.
        let was = egui::AreaState::load(ctx, egui::Id::unique(("vista_pop", pop))).and_then(|a| a.size).map_or(0., |s| s.y);
        let (pivot, at) = if beside {
            let x = if from_side { page.left() + FROM_PANEL } else if room.left() + wide + OFF <= anchor.left() { anchor.left() - OFF - wide } else { anchor.right() + OFF };
            // The side panel's stand level with their row; a page's about the middle of theirs.
            let y = if from_side { anchor.top() - 6. } else { anchor.center().y - was / 2. };
            (Align2::LEFT_TOP, pos2(x.min(room.right() - wide), y.min(room.bottom() - was).max(room.top())))
        } else if matches!(pop, Pop::Pad | Pop::Keys) {
            // The editors are a page of their own: in the middle between the bars, not low on the page as if more came under them.
            (Align2::LEFT_TOP, pos2(room.center().x - wide / 2., (room.center().y - was / 2.).max(room.top())))
        } else if middle {
            (Align2::LEFT_TOP, pos2(room.center().x - wide / 2., (anchor.bottom() + 8.).min(room.bottom() - was).max(room.top())))
        } else {
            let x = match pop {
                Pop::Search => anchor.right() - wide,
                _ if anchor.width() < 200. && anchor.top() < page.bottom() => anchor.right() - wide,
                _ => anchor.left(),
            };
            let x = x.clamp(room.left(), room.right() - wide);
            if up { (Align2::LEFT_BOTTOM, pos2(x, (anchor.top() - 6.).min(room.bottom()))) } else { (Align2::LEFT_TOP, pos2(x, (anchor.bottom() + 6.).max(room.top()))) }
        };
        let at = at + vec2(0., (1. - come) * 6.);
        let mut shut = false;
        // What it always has at its foot, clear of what is scrolled.
        let foot = if matches!(pop, Pop::One(_)) { 48. } else { 0. };
        let shown = egui::Area::new(egui::Id::unique(("vista_pop", pop))).order(egui::Order::Foreground).default_size(vec2(wide, tall)).pivot(pivot).fixed_pos(at).constrain_to(room).show(ctx, |ui| {
            // As tall as what is in it now, not as it was when it opened.
            ui.set_max_size(vec2(wide, tall));
            ui.set_opacity(come);
            let side = if shape.bleed { 0. } else { 10. };
            pop_frame().inner_margin(egui::Margin::symmetric(side as i8, 10)).show(ui, |ui| {
                page_words(ui, come);
                // (The frame's own line is a point at each side.)
                ui.set_width(wide - 2. * side - 2.);
                ui.spacing_mut().item_spacing.y = 2.;
                let top = ui.min_rect().right_top();
                self.quick.in_pop = true;
                self.quick.pop_tall = tall - 22. - foot;
                if pop == Pop::Presets {
                    // Its title and its buttons stay in sight: what scrolls is between them.
                    ui.set_max_height(tall - 22.);
                    self.presets(ui);
                } else {
                    // The PC check's head stays while the rest is scrolled.
                    let head = if pop == Pop::PcCheck { PC_HEAD } else { 0. };
                    if head > 0. {
                        self.pc_head(ui);
                    }
                    let rows = egui::ScrollArea::vertical().id_salt(("pop", pop)).max_height(tall - 22. - foot - head).show(ui, |ui| {
                        ui.set_width(wide - 2. * side - 2.);
                        self.pop_body(ui, pop);
                    });
                    if head > 0. {
                        Self::pc_more(ui, &rows);
                    }
                }
                self.quick.in_pop = false;
                if let Pop::One(id) = pop {
                    let r = slot(ui, foot - 2.);
                    ui.painter().hline(r.left() + 24.0..=r.right() - 24., r.top() + 4., Stroke::new(1., c::haze(26)));
                    let row = r.with_min_y(r.top() + 8.);
                    let res = hit(ui, row.shrink2(vec2(8., 0.)), "off_the_panel");
                    let p = ui.painter();
                    p.rect_filled(row.shrink2(vec2(8., 1.)), 8., c::haze((20. * ease_hover(&res)) as u8));
                    center(p, pos2(row.left() + 32., row.center().y), "\u{e718}", icon(10.), c::SUB());
                    cut(p, row.with_min_x(row.left() + 50.), Align2::LEFT_CENTER, self.pin_words(true), face("semibold", 13.5), c::TEXT());
                    if res.clicked() {
                        self.pin(id);
                        shut = true;
                    }
                }
                // Put away from its corner, as any window is.
                if shape.cross {
                    let at = area(top.x - if shape.bleed { 42. } else { 32. }, top.y + 2., 28., 28.);
                    let res = ui.interact(at, ui.scope_id().with("pop_shut"), Sense::click());
                    ui.painter().rect_filled(at, 7., c::haze((22. * ease_hover(&res)) as u8));
                    center(ui.painter(), at.center(), "\u{e711}", icon(10.), c::SUB().lerp_to_gamma(c::INK(), ease_hover(&res)));
                    shut |= res.clicked();
                }
            });
        });
        // (Kept for when it is put away; not the search's, whose words go on.)
        let layer = shown.response.layer_id;
        self.quick.pop_rect = Some(shown.response.rect);
        // A small arrow at its side, to the row of the side panel it belongs to.
        if beside && from_side {
            let r = shown.response.rect;
            let y = anchor.center().y.clamp(r.top() + 24., r.bottom() - 24.);
            pop_point(&ctx.layer_painter(shown.response.layer_id), pos2(r.left(), y), false, come);
        }
        if up && pop == Pop::Update {
            // And one down to the bottom bar's line.
            let r = shown.response.rect;
            let x = anchor.center().x.clamp(r.left() + 24., r.right() - 24.);
            pop_point(&ctx.layer_painter(shown.response.layer_id), pos2(x, r.bottom()), true, come);
        }
        let fit = if pop == Pop::PcCheck && !shut { self.pc_fit(ctx, shown.response.rect, room, come) } else { None };
        if come >= 1. || self.quick.leaving.shapes.is_empty() {
            let left = &mut self.quick.leaving;
            (left.shapes, left.page) = (shapes_of(ctx, layer), self.page);
            left.shapes.extend(fit.into_iter().flat_map(|(layer, _)| shapes_of(ctx, layer)));
        }
        if shut {
            self.close_pop();
            return;
        }
        // A press beside it. What it came from closes it by itself, but for a page's row, which is under
        // the veil.
        let beside = ctx.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos()).flatten());
        if !fresh && !busy && self.quick.pop == Some(pop) && beside.is_some_and(|at| !shown.response.rect.contains(at) && fit.is_none_or(|(_, r)| !r.contains(at)) && (page.contains(at) || !anchor.expand(4.).contains(at))) {
            self.close_pop();
        }
    }
    /// What there is to update to, by the bottom bar's line for it: each with what is installed and
    /// its first points; what is under way or went wrong; the way to the rest, "Not now" and the update.
    fn update_pop(&mut self, ui: &mut egui::Ui) {
        let game = if let Check::New(r) = &self.check { Some(r.clone()) } else { None };
        let own = self.own_update().cloned();
        let working = self.task.as_ref().filter(|t| matches!(t.work, Work::Update(_))).and_then(|t| t.progress.lock().ok().map(|s| s.clone()));
        let failed = self.hub.failed.clone().filter(|_| working.is_none());
        let free = working.is_none() && self.task.is_none();
        let mut start = None;
        let words = |ui: &mut egui::Ui, text: &str, ink: Color32| {
            egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 0)).show(ui, |ui| ui.add(egui::Label::new(RichText::new(text).font(desc()).color(ink)).wrap()));
        };
        let offers: Vec<_> = [(game, self.root.version.replace("-beta.", " beta "), "LumeGX"), (own, update::VISTA.to_owned(), self.launcher_word())].into_iter().filter_map(|(r, have, name)| Some((r?, have, name))).collect();
        let one = offers.len() == 1 && failed.is_none();
        let go = self.tr("Actualizar", "Atualizar", "Update");
        for (i, (r, have, name)) in offers.iter().enumerate() {
            let head = slot(ui, 34.);
            let p = ui.painter();
            // (Clear of the x.)
            let told = if r.again { self.new_files().to_owned() } else if r.vista || !self.root.alone { fmt(self.tr("Tienes {0}", "Você tem {0}", "You have {0}"), &[have]) } else { String::new() };
            let had = p.text(pos2(head.right() - if i == 0 { 38. } else { 12. }, head.center().y), Align2::RIGHT_CENTER, told, desc(), c::SUB());
            cut(p, Rect::from_min_max(pos2(head.left() + 12., head.top()), pos2(had.left() - 12., head.bottom())), Align2::LEFT_CENTER, &format!("{name} {}", r.version_text()), face("semibold", 18.), c::INK());
            ui.add_space(3.);
            // All of what is new, in the player's language where the notes have it: scrolled where it is long.
            let news = whats_new(&r.body, matches!(self.lang, Lang::Es | Lang::Pt), false);
            egui::ScrollArea::vertical().id_salt(("whats_new", i)).max_height(if one { 230. } else { 130. }).auto_shrink([false, true]).show(ui, |ui| {
                for line in &news {
                    words(ui, &format!("\u{2022}  {line}"), c::TEXT());
                    ui.add_space(2.);
                }
            });
            if !one {
                // Two of them: each has its own button.
                let row = slot(ui, 42.);
                let wide = button_wide(ui.painter(), go) + 8.;
                if main_button(ui, Rect::from_center_size(pos2(row.right() - 12. - wide / 2., row.center().y), vec2(wide, 32.)), ("update", i), go, free).clicked() {
                    start = Some(r.clone());
                }
            }
            ui.add_space(5.);
        }
        if !offers.is_empty() {
            words(ui, self.tr("Se comprueba y se instala sobre esta carpeta. Tus partidas, ajustes y caché se quedan.", "É verificada e instalada sobre esta pasta. Seus saves, ajustes e cache ficam.", "It is checked, then installed over this folder. Your saves, settings and cache stay."), c::SUB());
        }
        if let Some(now) = &working {
            self.pop_title(ui, self.tr("Actualizando…", "Atualizando…", "Updating…"), now);
        }
        if let Some((_, why)) = &failed {
            ui.add_space(6.);
            words(ui, why, Mark::Fix.ink());
        }
        ui.add_space(6.);
        let row = slot(ui, 42.);
        let mut right = row.right() - 12.;
        let mut place = |p: &egui::Painter, label: &str| {
            let wide = button_wide(p, label) + 8.;
            let at = Rect::from_min_max(pos2(right - wide, row.center().y - 16.), pos2(right, row.center().y + 16.));
            right = at.left() - 10.;
            at
        };
        if let Some((r, _)) = failed {
            let retry = self.tr("Reintentar", "Tentar de novo", "Retry");
            let at = place(ui.painter(), retry);
            if main_button(ui, at, "update_retry", retry, free).clicked() {
                start = Some(r);
            }
        } else if one {
            let at = place(ui.painter(), go);
            if main_button(ui, at, "update_now", go, free).clicked() {
                start = Some(offers[0].0.clone());
            }
        }
        let later = self.tr("Ahora no", "Agora não", "Not now");
        let at = place(ui.painter(), later);
        if self.kit_button(ui, at, "update_later", later, false, true) {
            self.close_pop();
        }
        let all = self.tr("Todas las opciones", "Todas as opções", "All update options");
        let link = Rect::from_min_max(pos2(row.left() + 12., row.top()), pos2(right - 4., row.bottom()));
        let wide = ui.painter().layout_no_wrap(all.to_owned(), face("semibold", 13.), c::CORAL()).size().x;
        let res = ui.interact(link.with_max_x((link.left() + wide).min(link.right())), ui.scope_id().with("update_all"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        cut(ui.painter(), link, Align2::LEFT_CENTER, all, face("semibold", 13.), c::CORAL().lerp_to_gamma(c::INK(), 0.6 * ease_hover(&res)));
        if res.clicked() {
            (self.page, self.hub.jump) = (0, true);
            self.close_pop();
        }
        if let Some(r) = start {
            self.close_pop();
            self.begin_update(r, false);
        }
    }
    /// What a popout begins with: its name, clear of the x, and a line under it.
    fn pop_title(&self, ui: &mut egui::Ui, title: &str, note: &str) {
        ui.add_space(4.);
        ui.horizontal(|ui| {
            // Over the words of its rows, where those go from edge to edge.
            ui.add_space(if self.pop_shape().bleed { 24. } else { 10. });
            ui.vertical(|ui| {
                // (Clear of the x.)
                ui.set_max_width(ui.available_width() - 34.);
                ui.add(egui::Label::new(RichText::new(title).font(face("semibold", 17.)).color(c::INK())).wrap());
                if !note.is_empty() {
                    ui.add(egui::Label::new(RichText::new(note).font(desc()).color(c::SUB())).wrap());
                }
            });
        });
        ui.add_space(5.);
    }
    fn pop_body(&mut self, ui: &mut egui::Ui, pop: Pop) {
        match pop {
            Pop::Search => self.results(ui),
            Pop::More(More::Files) => self.files_pop(ui),
            Pop::More(More::Testers) => self.testers_pop(ui),
            Pop::More(More::Back) => self.back_pop(ui),
            Pop::More(More::Notes) => self.notes_pop(ui),
            Pop::More(more) => {
                let (_, _, title, note) = self.more_says(more);
                self.pop_title(ui, title, note);
                self.quick.first_row = false;
                for id in self.rows_of(more) {
                    self.kit_setting(ui, id);
                }
            }
            Pop::One(id) | Pop::Choices(id) => {
                let Some(e) = finder::entry(id) else { return };
                let note = &self.long_note(e);
                if matches!(pop, Pop::One(_)) {
                    self.pop_title(ui, self.named(e.name), note);
                } else if !note.is_empty() {
                    // Its name is in the row it came from; what there is to know of it is here.
                    ui.add_space(4.);
                    choice_note(ui, note);
                }
                match self.held(id) {
                    Some(why) => banner(ui, why, true),
                    None if e.kind == Way::Pick => self.unfold(ui, id),
                    // (A pin stays where it is while what it is for is not in use.)
                    None if !self.applies(id) => banner(ui, self.tr("No se usa ahora", "Sem uso agora", "Not used right now"), true),
                    None if id == "extra" => self.extra_part(ui),
                    None => {
                        self.quick.first_row = true;
                        self.kit_setting(ui, id);
                    }
                }
            }
            Pop::Language => {
                self.pop_title(ui, self.tr("Idioma", "Idioma", "Language"), "");
                self.languages(ui);
            }
            Pop::PcCheck => self.pc_check(ui),
            Pop::Sound => self.sound_pop(ui),
            Pop::State => {
                self.pop_title(ui, self.t("ready"), self.s.get("game_dir"));
                for id in ["parts", "folder"] {
                    self.setting_row(ui, id, None);
                }
            }
            Pop::Presets => self.presets(ui),
            Pop::Shortcuts => self.shortcuts(ui),
            Pop::Update => self.update_pop(ui),
            Pop::Pad | Pop::Keys => {
                let (dir, name, tall) = (self.controls_dir(), self.entry_name(if pop == Pop::Keys { "keys" } else { "buttons" }), self.quick.pop_tall);
                egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 3)).show(ui, |ui| {
                    self.deck.show(ui, &dir, &mut self.s, name, self.lang, self.game_was_running, tall - 12.);
                });
            }
            Pop::Trophy => self.trophy_popup(ui),
            Pop::Steam => self.steam_pop(ui),
            Pop::Sky => {
                let all = egui::Frame::new().inner_margin(egui::Margin::symmetric(24, 6)).show(ui, |ui| self.sky_small(ui)).inner;
                if all {
                    self.go_to("sky");
                }
            }
        }
    }
    /// What a pinned setting says under the pointer: the panel has no line under it to say anything in.
    fn pin_says(&self, e: &finder::Entry) -> String {
        let whole = self.long_note(e);
        if whole.is_empty() { self.short_note(e.id).to_owned() } else { whole }
    }
    /// All there is to say of a setting, for its opened list.
    fn long_note(&self, e: &finder::Entry) -> String {
        match e.id {
            "upscaler" => {
                // Where HelixSR would bring DLSS to this card, how to get it too.
                let own = if !self.has_rtx && self.display_files().helix.is_none() { "upscaler_note_hx" } else { "upscaler_note" };
                let small = if self.small_card() { format!("\n{}", self.t("small_card_upscaler")) } else { String::new() };
                format!("{} {}{small}", self.t("upscaling_note"), self.t(own))
            }
            "graphics_api" => format!("{}{}", self.t(e.note), self.vulkan_says().map_or_else(String::new, |no| format!("\n{no}"))),
            "frame_generation" if self.small_card() => format!("{}\n{}", self.t(e.note), self.t("small_card_framegen")),
            // (What each gives is said beside its name, and more of the PS5 Pro at its "?".)
            "console" => crate::pccheck::texts::CONSOLE_SAYS.get(self.lang).to_owned(),
            "dlss_model" => crate::pccheck::texts::TWO_NETWORKS.get(self.lang).to_owned(),
            _ if e.note.is_empty() => String::new(),
            // (The two caps are told from one another by their names.)
            "real_frame_cap" => told_apart(self.t(e.note), &[self.entry_name("frame_rate"), self.t("real_cap")]),
            _ => self.t(e.note).to_owned(),
        }
    }

    // ---- the search ----

    fn found(&mut self) -> finder::Found {
        // (Whether it has a row on Game to lead to.)
        self.look_at_rebar();
        if self.quick.docs.as_ref().is_none_or(|(lang, _)| *lang != self.lang) {
            let docs = finder::ALL
                .iter()
                .map(|e| {
                    let options = if e.kind == Way::Pick { self.choices(e.id).1.join(" ") } else { String::new() };
                    // Its English name too: what guides and videos call it.
                    let words = match e.name {
                        Name::Key(k) => format!("{} {}", e.words, text(Lang::En, k)),
                        Name::Own(_, _, en) => format!("{} {en}", e.words),
                    };
                    finder::Doc::new(e.id, &words, self.named(e.name), &options, if e.note.is_empty() { "" } else { self.t(e.note) }, &self.place_of(e))
                })
                .collect();
            self.quick.docs = Some((self.lang, docs));
        }
        let mut found = self.quick.docs.as_ref().map(|(_, docs)| finder::search(docs, &self.quick.text)).unwrap_or_default();
        found.rows.retain(|id| self.applies(id));
        found
    }
    /// What is listed for what is typed, from the top: ids under their headings.
    fn listed(&mut self) -> Vec<(Option<String>, Vec<&'static str>)> {
        let found = self.found();
        let mut seen: Vec<&'static str> = vec![];
        let mut new = |ids: Vec<&'static str>| -> Vec<&'static str> {
            let ids: Vec<_> = ids.into_iter().filter(|id| !seen.contains(id)).collect();
            seen.extend(&ids);
            ids
        };
        let fix = found.fix.map(|i| &finder::FIXES[i]);
        let tries = |most: usize| -> (Option<String>, Vec<&'static str>) {
            fix.map_or((None, vec![]), |f| (Some(self.named(f.title).to_owned()), f.ids.iter().copied().filter(|id| self.applies(id)).take(most).collect()))
        };
        let mut out = vec![];
        if found.first {
            let (title, ids) = tries(6);
            out.push((title, new(ids)));
            let also = format!("{} “{}”", self.tr("También sobre", "Também sobre", "Also about"), self.quick.text.trim());
            out.push((Some(also), new(found.rows.into_iter().take(5).collect())));
        } else {
            out.push((None, new(found.rows.iter().copied().take(3).collect())));
            let (title, ids) = tries(3);
            out.push((title, new(ids)));
            out.push((None, new(found.rows.into_iter().skip(3).take(5).collect())));
        }
        out.retain(|(_, ids)| !ids.is_empty());
        out
    }
    fn results(&mut self, ui: &mut egui::Ui) {
        if self.quick.text.trim().is_empty() {
            self.pop_title(ui, self.tr("Buscar un ajuste", "Procurar um ajuste", "Find a setting"), self.tr("Por su nombre, o cuenta qué va mal.", "Pelo nome, ou diga o que está errado.", "Search by name or describe what’s wrong."));
            egui::Frame::new().inner_margin(egui::Margin::symmetric(24, 2)).show(ui, |ui| ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.y = 8.;
                // In English, as the words it knows are; the names are found in every language.
                for word in ["laggy", "blurry", "stutter", "too dark", "stick drift", "show fps", "saves", "music"] {
                    if ui.add(egui::Button::new(RichText::new(word).font(body())).corner_radius(8)).clicked() {
                        (self.quick.text, self.quick.cur, self.quick.typing) = (word.to_owned(), 0, true);
                    }
                }
            }));
            ui.add_space(6.);
            let r = slot(ui, 28.);
            let res = hit(ui, r, "all_keys");
            fit(ui.painter(), r.shrink2(vec2(24., 0.)), Align2::LEFT_CENTER, &format!("?   {}", self.tr("Atajos de teclado", "Atalhos do teclado", "Keyboard shortcuts")), desc(), c::SUB().lerp_to_gamma(c::INK(), ease_hover(&res)));
            if res.clicked() {
                self.close_pop();
                (self.quick.pop, self.quick.anchor, self.quick.fresh) = (Some(Pop::Shortcuts), None, true);
            }
            return;
        }
        let listed = self.listed();
        if listed.is_empty() {
            let title = format!("{} “{}”", self.tr("Nada se llama", "Nada se chama", "Nothing called"), self.quick.text.trim());
            self.pop_title(ui, &title, self.tr("Prueba una palabra sencilla, como lento, borroso o sonido.", "Tente uma palavra simples, como lento, borrada ou som.", "Try a plain word, like slow, blurry or sound."));
            return;
        }
        ui.add_space(-4.);
        let mut n = 0;
        for (title, ids) in listed {
            if let Some(title) = title {
                egui::Frame::new().inner_margin(egui::Margin { left: 18, right: 18, top: if n > 0 { 8 } else { 2 }, bottom: 0 }).show(ui, |ui| heading(ui, &title, ""));
            }
            self.quick.first_row = true;
            for id in ids {
                self.result(ui, id, n);
                n += 1;
                if self.quick.pop != Some(Pop::Search) {
                    return;
                }
            }
        }
        let r = slot(ui, 38.);
        ui.painter().hline(r.left() + 18.0..=r.right() - 18., r.top() + 5., Stroke::new(1., c::haze(26)));
        let keys = self.tr(
            "\u{2191} \u{2193} moverse, Intro ir, Tab cambiar aquí, Esc cerrar",
            "\u{2191} \u{2193} mover, Enter ir, Tab mudar aqui, Esc fechar",
            "\u{2191} \u{2193} to move, Enter to go there, Tab to change it here, Esc to close",
        );
        cut(ui.painter(), r.with_min_y(r.top() + 10.).shrink2(vec2(18., 0.)), Align2::LEFT_CENTER, keys, desc(), c::SUB());
    }
    /// One result: its icon and name, the tab it is on, what it is at, and an arrow; a press goes there.
    /// `n`: which one it is, for the arrow keys. Tab turned or unfolded it here.
    fn result(&mut self, ui: &mut egui::Ui, id: &'static str, n: usize) {
        let Some(e) = finder::entry(id) else { return };
        let under = ui.painter().add(egui::Shape::Noop);
        let tab = match e.group {
            Group::Bar | Group::Quick => self.named(Group::Bar.name()),
            _ => self.tab_name(tab_of(e.page)),
        };
        let value = self.value_of(e);
        let done = self.kit_row(ui, KitRow { id, glyph: pin_glyph(id).0, name: self.named(e.name), note: tab, value: &value, ctl: Ctl::Right, ..KitRow::default() });
        if n == self.quick.cur {
            ui.painter().set(under, egui::Shape::rect_filled(done.rect.shrink2(vec2(8., 1.)), 9., c::haze(26)));
            if ui.input(|i| i.key_pressed(egui::Key::ArrowDown) || i.key_pressed(egui::Key::ArrowUp)) {
                ui.scroll_to_rect(done.rect, None);
            }
        }
        if done.clicked {
            self.go_to(id);
        } else if self.quick.unfolded == Some(id) {
            self.unfold(ui, id);
        }
    }
    /// The box in the top bar.
    fn search_box(&mut self, ui: &mut egui::Ui, r: Rect) {
        let open = self.quick.pop == Some(Pop::Search);
        let id = egui::Id::unique("vista_search");
        let p = ui.painter().clone();
        let small = r.width() < 90.;
        if open {
            // Before the box takes them.
            // (With a result's choices unfolded the arrows and Enter are theirs.)
            let folded = self.quick.unfolded.is_none();
            let (down, up, enter, tab) = ui.input_mut(|i| {
                let none = egui::Modifiers::NONE;
                (folded && i.consume_key(none, egui::Key::ArrowDown), folded && i.consume_key(none, egui::Key::ArrowUp), folded && i.consume_key(none, egui::Key::Enter), take_tab(i))
            });
            if down || up || enter || tab {
                let all: Vec<&'static str> = self.listed().into_iter().flat_map(|(_, ids)| ids).collect();
                let n = all.len();
                if n > 0 {
                    let cur = self.quick.cur.min(n - 1);
                    self.quick.cur = if down { (cur + 1) % n } else if up { (cur + n - 1) % n } else { cur };
                    if enter {
                        self.go_to(all[cur]);
                        return;
                    }
                    // Changed without going there: a switch turns, a setting's choices unfold under it.
                    // (The box keeps the keyboard, which Tab would hand on.)
                    self.quick.typing |= tab;
                    if tab && self.held(all[cur]).is_none() {
                        match finder::entry(all[cur]).map(|e| e.kind) {
                            Some(Way::Flip) => self.turn(all[cur]),
                            Some(Way::Pick) => self.quick.unfolded = if folded { Some(all[cur]) } else { None },
                            _ => {}
                        }
                    }
                }
            }
        }
        let over = ui.interact(r, id.with("frame"), Sense::click()).on_hover_cursor(egui::CursorIcon::Text);
        p.rect_filled(r, 9., c::BASE().lerp_to_gamma(Color32::BLACK, 0.3).gamma_multiply(0.92));
        p.rect_stroke(r, 9., Stroke::new(1., if open { c::CORAL() } else { c::FIELD_LINE().lerp_to_gamma(c::SUB(), ease_hover(&over)) }), StrokeKind::Inside);
        let glass = if small { r.center() } else { pos2(r.left() + 18., r.center().y) };
        p.circle_stroke(glass - vec2(1.5, 1.5), 5., Stroke::new(1.6, c::SUB()));
        p.line_segment([glass + vec2(2.2, 2.2), glass + vec2(6., 6.)], Stroke::new(1.8, c::SUB()));
        if small && !open {
            if over.on_hover_text(self.tr("Buscar un ajuste  ·  /", "Procurar um ajuste  ·  /", "Find a setting  ·  /")).clicked() {
                self.begin_search("");
            }
            return;
        }
        let field = Rect::from_min_max(pos2(r.left() + 32., r.top() + 2.), pos2(r.right() - 26., r.bottom() - 2.));
        let hint = RichText::new(self.tr("Buscar un ajuste", "Procurar um ajuste", "Find a setting")).color(c::SUB());
        let edit = egui::TextEdit::singleline(&mut self.quick.text).id(id).frame(egui::Frame::NONE).font(body()).hint_text(hint).align(Align2::LEFT_CENTER).desired_width(field.width());
        let res = ui.put(field, edit);
        if !open {
            center(&p, pos2(r.right() - 16., r.center().y), "/", face("semibold", 13.), c::DIM());
        } else {
            let shut = ui.interact(Rect::from_center_size(pos2(r.right() - 15., r.center().y), vec2(24., 24.)), id.with("shut"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            center(&p, shut.rect.center(), "\u{e711}", icon(8.), c::SUB().lerp_to_gamma(c::INK(), ease_hover(&shut)));
            if shut.clicked() {
                self.close_pop();
                ui.memory_mut(|m| m.surrender_focus(id));
                return;
            }
        }
        self.quick.anchor = if open { Some(r) } else { self.quick.anchor };
        if std::mem::take(&mut self.quick.typing) {
            res.request_focus();
            let end = egui::text::CCursor::new(self.quick.text.chars().count());
            let mut state = egui::text_edit::TextEditState::load(ui.ctx(), id).unwrap_or_default();
            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
            state.store(ui.ctx(), id);
        } else if (res.gained_focus() || over.clicked()) && !open {
            self.begin_search("");
        }
        if res.changed() {
            (self.quick.cur, self.quick.unfolded) = (0, None);
        }
    }

    // ---- the keyboard ----

    fn shortcuts(&mut self, ui: &mut egui::Ui) {
        self.pop_title(ui, self.tr("Atajos de teclado", "Atalhos do teclado", "Keyboard shortcuts"), "");
        for (what, keys) in [
            (self.tr("Buscar un ajuste", "Procurar um ajuste", "Find a setting"), "/   Ctrl+K"),
            (self.tr("Cambiar de página", "Trocar de página", "Switch pages"), "Alt+1–7   Ctrl+1–7"),
            (self.tr("Deshacer el último cambio", "Desfazer a última mudança", "Undo the last change"), "Ctrl+Z"),
            (self.tr("Rehacer", "Refazer", "Redo"), "Ctrl+Y"),
            (self.tr("Jugar", "Jogar", "Play"), "Enter   Shift+Enter"),
            (self.tr("Cerrar el panel abierto", "Fechar o painel aberto", "Close the open panel"), "Esc"),
            (self.tr("Ver esta lista", "Ver esta lista", "Show this list"), "?"),
        ] {
            let r = slot(ui, 32.);
            let p = ui.painter();
            p.hline(r.x_range(), r.top(), Stroke::new(1., c::haze(20)));
            fit(p, area(r.left() + 10., r.top(), r.width() * 0.55, r.height()), Align2::LEFT_CENTER, what, body(), c::TEXT());
            p.text(pos2(r.right() - 10., r.center().y), Align2::RIGHT_CENTER, keys, face("semibold", 13.), c::SUB());
        }
    }
    /// The window's own keys, but Enter and the tabs' (`App::keys`). True: PLAY.
    fn quick_keys(&mut self, ctx: &egui::Context) -> bool {
        use egui::Key;
        if !self.dialogs.is_empty() || self.browser.is_some() || self.folder_rx.is_some() {
            return false;
        }
        const DIGITS: [Key; 7] = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7];
        let writing = ctx.text_edit_focused();
        let (find, back, play, digit, typed) = ctx.input(|i| {
            let m = i.modifiers;
            let digit = DIGITS.iter().position(|k| i.key_pressed(*k)).filter(|_| m.alt && !m.ctrl && !m.shift).map(|n| (n, false));
            let typed = i.events.iter().find_map(|e| match e {
                egui::Event::Text(t) if !m.alt && !m.ctrl => Some(t.clone()),
                _ => None,
            });
            let ctrl = m.ctrl && !m.alt && !m.shift;
            (ctrl && i.key_pressed(Key::K), ctrl && i.key_pressed(Key::Z), m.shift && !m.ctrl && !m.alt && i.events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Enter, pressed: true, repeat: false, .. })), digit, typed)
        });
        let forth = ctx.input(|i| {
            let m = i.modifiers;
            m.ctrl && !m.alt && ((!m.shift && i.key_pressed(Key::Y)) || (m.shift && i.key_pressed(Key::Z)))
        });
        if find {
            self.begin_search("");
        } else if let Some((n, pin)) = digit {
            self.close_pop();
            if pin {
                (self.page, self.quick.pin_focus) = (6, Some(n));
            } else {
                self.open_tab(n);
            }
        } else if (back || forth) && !writing {
            // In the editor of the keys and buttons, the last change there.
            if self.editing() {
                self.deck.step(back);
                // (The change taken back may be the other editor's.)
                self.quick.pop = Some(if self.deck.on_keys() { Pop::Keys } else { Pop::Pad });
            } else if back {
                self.undo();
            } else {
                self.redo();
            }
        } else if self.quick.pop.is_none() && !ctx.egui_wants_keyboard_input() && !egui::Popup::is_any_open(ctx) {
            // Just start typing: letters go to the box. "/" opens it empty, "?" lists the keys. N goes to the newest
            // note, where one is shown.
            if let Some(spot) = self.quick.note_spot
                && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::N))
            {
                ctx.memory_mut(|m| m.request_focus(spot));
                return false;
            }
            match typed.as_deref() {
                Some("/") => self.begin_search(""),
                Some("?") => {
                    self.close_pop();
                    (self.quick.pop, self.quick.anchor, self.quick.fresh) = (Some(Pop::Shortcuts), None, true);
                }
                Some(t) if t.chars().all(char::is_alphanumeric) => self.begin_search(t),
                _ => {}
            }
        }
        play && !writing && self.quick.pop.is_none() && self.task.is_none()
    }

    /// A setting's line: what it is now, struck out where it would change, and what it would be.
    fn compare(&self, p: &egui::Painter, r: Rect, key: &str, now: &str, then: &str) {
        let cy = r.center().y;
        p.hline(r.x_range(), r.bottom(), Stroke::new(1., c::CARD_LINE()));
        let short = |v: &str| self.short_value(key, v);
        let half = r.width() * 0.36;
        fit(p, area(r.left(), r.top(), half, r.height()), Align2::LEFT_CENTER, self.entry_name(key), body(), c::SUB());
        let to = p.layout_no_wrap(short(then), face("semibold", 14.), if now == then { c::INK() } else { c::PEACH() });
        let left = r.right() - to.size().x;
        if now != then {
            let old = p.layout_no_wrap(short(now), body(), c::DIM());
            let at = pos2((left - 12. - old.size().x).max(r.left() + half + 6.), cy - old.size().y / 2.);
            let clip = p.with_clip_rect(Rect::from_min_max(pos2(at.x, r.top()), pos2(left - 8., r.bottom())));
            clip.hline(at.x..=at.x + old.size().x, cy + 1., Stroke::new(1., c::DIM()));
            clip.galley(at, old, c::DIM());
        }
        p.galley(pos2(left, cy - to.size().y / 2.), to, c::INK());
    }
    fn short_value(&self, key: &str, v: &str) -> String {
        if finder::entry(key).is_some_and(|e| e.kind == Way::Flip) {
            let on = if key == "simple_light" { self.light_is_simple(v) } else { v == "on" };
            return self.t(if on { "on" } else { "off" }).to_owned();
        }
        // A render size of its own by its number: "FSR 62%".
        if key == "upscaler" && let Some((kind, size)) = v.split_once(' ').filter(|(_, mode)| mode.ends_with('%')) {
            return format!("{} {size}", if kind == "xess" { "XeSS".to_owned() } else { kind.to_uppercase() });
        }
        let label = self.label_of(key, v);
        // (Of the size "Automatic" comes to, the size.)
        if (key, v) == ("resolution", "default") {
            return self.name_of(key, if self.s.get("console") == "series-s" { "1920x1080" } else { "3840x2160" }).replace('x', " \u{d7} ");
        }
        label.split(" (").next().unwrap_or(&label).to_owned()
    }
    /// The wheel over a setting's row steps through its choices, and turns a switch (up is on):
    /// what is under the pointer is changed, and the page stays where it is.
    fn wheel(&mut self, ui: &egui::Ui, res: &egui::Response, id: &'static str) {
        let Some(e) = finder::entry(id).filter(|e| matches!(e.kind, Way::Pick | Way::Flip)) else { return };
        if !res.hovered() || self.held(id).is_some() {
            return;
        }
        // A wheel turns by whole notches, each a step. A touchpad sends many small parts for
        // one swipe: a whole swipe is one step, and the next only after it has come to rest.
        let (mut steps, part, now) = ui.input_mut(|i| {
            i.smooth_scroll_delta = egui::Vec2::ZERO;
            let mut steps = Vec::new();
            let mut part = 0.;
            for ev in &i.events {
                if let egui::Event::MouseWheel { unit, delta, .. } = ev
                    && delta.y != 0. && delta.y.is_finite()
                {
                    if *unit == egui::MouseWheelUnit::Line && delta.y.fract() == 0. {
                        steps.push(delta.y as isize);
                    } else {
                        part += delta.y;
                    }
                }
            }
            (steps, part, i.time)
        });
        if part != 0. {
            let (at, stepped) = self.quick.swipe;
            if steps.is_empty() && (!stepped || now - at > 0.3) {
                steps.push(if part > 0. { 1 } else { -1 });
            }
            self.quick.swipe = (now, true);
        }
        let Some(&last) = steps.last() else { return };
        if e.kind == Way::Flip {
            if self.is_on(id) != (last > 0) {
                self.turn(id);
            }
            return;
        }
        let choices = self.choices(id);
        let values = &choices.0;
        let Some(at) = values.iter().position(|v| v == self.s.get(id)) else { return };
        // Clamp each event in order, then apply the final choice once (one Undo).
        let to = steps.into_iter().fold(at, |index, step| {
            index.saturating_add_signed(step.saturating_neg()).min(values.len() - 1)
        });
        if to != at {
            self.take_choice(id, &values[to]);
        }
    }
}

/// The choices that went from `was` to `now` are so in `to` too. (Of the world's options, those that did.)
fn carry_over(to: &mut Settings, was: &Settings, now: &Settings) {
    for (key, value) in now.changed_since(was) {
        if key != "title_options" {
            to.set(key, value);
            continue;
        }
        let [had, has, mut own] = [was, now, &*to].map(|s| profiles::decode(s.get(key)));
        own.retain(|(k, _)| has.iter().any(|(h, _)| h == k) || !had.iter().any(|(h, _)| h == k));
        for (k, v) in has.into_iter().filter(|o| !had.contains(o)) {
            match own.iter_mut().find(|(o, _)| *o == k) {
                Some(o) => o.1 = v,
                None => own.push((k, v)),
            }
        }
        let own: Vec<(&str, &str)> = own.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        to.set(key, profiles::encode(&own));
    }
}
/// Whether going from `now` to `to` changes anything that Ctrl+Z puts back.
fn steps(to: &Settings, now: &Settings) -> bool {
    to.get("title_options") != now.get("title_options") || finder::ALL.iter().any(|e| !for_good(e.id) && to.get(e.id) != now.get(e.id))
}
/// What Ctrl+Z leaves as it is: what asks a question first, or lets the launcher reach the network.
fn for_good(id: &str) -> bool {
    matches!(id, "share_logs" | "fg_queue" | "update_check" | "auto_install")
}
/// All there is to know of a setting, over its choices.
fn choice_note(ui: &mut egui::Ui, note: &str) {
    egui::Frame::new().inner_margin(egui::Margin { left: 24, right: 24, top: 2, bottom: 6 }).show(ui, |ui| {
        ui.add(egui::Label::new(RichText::new(note).font(desc()).color(c::SUB())).wrap());
    });
}

/// A setting's icon, and the colour it has on the side panel.
fn pin_glyph(id: &str) -> (&'static str, Color32) {
    const PINK: Color32 = Color32::from_rgb(255, 92, 138);
    const ORANGE: Color32 = Color32::from_rgb(255, 160, 80);
    const PURPLE: Color32 = Color32::from_rgb(176, 132, 255);
    const CYAN: Color32 = Color32::from_rgb(92, 200, 232);
    const GREEN: Color32 = Color32::from_rgb(110, 214, 150);
    match id {
        "console" => ("\u{e7fc}", PINK),
        "resolution" => ("\u{e7f4}", ORANGE),
        "graphics_api" => ("\u{e950}", CYAN),
        "window_mode" => ("\u{e7c4}", ORANGE),
        "exposure" => ("\u{e706}", ORANGE),
        "upscaler" | "render_size" | "sharpening" | "fsr_version" | "dlss_model" => ("\u{e740}", PURPLE),
        "frame_rate" => ("\u{e916}", CYAN),
        "frame_generation" | "fg_rate" | "fg_queue" | "real_frame_cap" => ("\u{e9d9}", CYAN),
        "draw_scale" => (HILLS, GREEN),
        "world_lod" => ("\u{e91b}", GREEN),
        "crowd_density" => ("\u{e716}", GREEN),
        "traffic_density" => ("\u{e804}", GREEN),
        "simple_light" => ("\u{e706}", GREEN),
        "texture_detail" => ("\u{e91b}", PURPLE),
        "stream_budget" | "texture_memory" => ("\u{e950}", PURPLE),
        "extra" => (FLASK, PURPLE),
        "skip_intro" => ("\u{e893}", PINK),
        "first_person" => ("\u{e7b3}", PINK),
        "perf_panel" => ("\u{e9d9}", PINK),
        "language" | "game_language" => ("\u{e774}", ORANGE),
        "music" | "music_volume" => ("\u{e767}", CYAN),
        "input" | "prompts" | "ds_triggers" | "buttons" => ("\u{e7fc}", CYAN),
        "keyboard" | "keys" => ("\u{e765}", CYAN),
        "mouse_sens" => ("\u{e962}", CYAN),
        "invert_y" | "pad_invert" => ("\u{e74a}", CYAN),
        "achievements" | "achievement_popup" => (CUP, ORANGE),
        "steam" => ("\u{e710}", ORANGE),
        "community" => ("\u{e8bd}", CYAN),
        "updates" => ("\u{e896}", CYAN),
        "profile" | "suggest" => (BRANCH, ORANGE),
        "pipeline_wait" => ("\u{e916}", CYAN),
        "shader_notice" => ("\u{e946}", CYAN),
        "audio_lock" => ("\u{e767}", PINK),
        "discord" => ("\u{e8bd}", PINK),
        "hide_on_play" => ("\u{e7f4}", CYAN),
        "share_logs" => ("\u{eb51}", PINK),
        "crash_ask" => ("\u{e7ba}", PINK),
        "rebar" => ("\u{e946}", ORANGE),
        "update_check" => ("\u{e895}", GREEN),
        "auto_install" => ("\u{e896}", GREEN),
        "saves" => ("\u{e74e}", ORANGE),
        "cache" => ("\u{e74d}", ORANGE),
        "port" | "folder" => ("\u{e8b7}", ORANGE),
        "zip" => ("\u{e7c1}", ORANGE),
        "logs" => ("\u{e8a5}", ORANGE),
        "check" => ("\u{e73e}", ORANGE),
        "reset" => ("\u{e777}", ORANGE),
        "export" => ("\u{e898}", ORANGE),
        "import" => ("\u{e896}", ORANGE),
        "page" => ("\u{e774}", ORANGE),
        _ => ("\u{e713}", c::CORAL()),
    }
}

/// Tab pressed in the search box: it goes to the chosen result, not on through the window.
fn take_tab(i: &mut egui::InputState) -> bool {
    i.consume_key(egui::Modifiers::NONE, egui::Key::Tab)
}

#[cfg(test)]
mod quick_tests {
    use super::*;

    fn app(name: &str) -> (App, egui::Context, PathBuf) {
        let dir = std::env::temp_dir().join(format!("lumegx-quick-{name}-{}", std::process::id()));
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
    /// One frame at `time`, and the texts on it. The key presses go the window's own way first.
    fn frame(app: &mut App, ctx: &egui::Context, time: f64, events: Vec<egui::Event>) -> Vec<(String, Rect)> {
        let input = egui::RawInput { screen_rect: Some(area(0., 0., 1440., 900.)), time: Some(time), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            app.keys(ctx);
            app.shell(ui, ctx);
        });
        out.textures_delta.clear();
        out.shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                egui::Shape::Text(t) if s.clip_rect.contains(t.visual_bounding_rect().center()) => Some((t.galley.text().to_owned(), t.visual_bounding_rect())),
                _ => None,
            })
            .collect()
    }
    fn key(key: egui::Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
        vec![egui::Event::ModifiersChanged(modifiers), egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]
    }
    fn click(app: &mut App, ctx: &egui::Context, time: f64, at: Pos2) {
        frame(app, ctx, time, vec![egui::Event::PointerMoved(at)]);
        for (i, pressed) in [true, false].into_iter().enumerate() {
            frame(app, ctx, time + 0.05 * (i + 1) as f64, vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]);
        }
    }
    const NONE: egui::Modifiers = egui::Modifiers::NONE;

    /// The opening is dark from its very first frame: Home is not seen before the logo, in either opening.
    #[test]
    fn the_opening_is_dark_from_its_first_frame() {
        let (mut app, ctx, dir) = app("opening-dark");
        app.s.set("music", "off");
        (app.intro_done, app.intro) = (false, None);
        let input = egui::RawInput { time: Some(1.), screen_rect: Some(area(0., 0., 1440., 900.)), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| assert!(app.intro(ui.ctx())));
        out.textures_delta.clear();
        let dark = out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.fill.a() == 255 && r.rect.width() >= 1000.));
        assert!(dark, "nothing dark in the first frame");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The scale changed while the window fills the screen: its usual size grows with it once it has that back, once;
    /// changed there and back, it stays.
    #[test]
    fn a_scale_chosen_on_the_whole_screen_sizes_the_window_after_it() {
        let (mut app, ctx, dir) = app("zoom-owed");
        let mut time = 1.;
        let mut go = |app: &mut App, filling: bool, change: Option<f32>| {
            time += 0.1;
            let size = if filling { vec2(2560., 1400.) } else { vec2(1440., 900.) };
            let zoom = ctx.zoom_factor();
            let mut input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size / zoom)), time: Some(time), focused: true, ..Default::default() };
            let v = input.viewports.entry(egui::ViewportId::ROOT).or_default();
            (v.maximized, v.monitor_size) = (Some(filling), Some(vec2(2560., 1440.) / zoom));
            (v.inner_rect, v.outer_rect) = (Some(Rect::from_min_size(Pos2::ZERO, size / zoom)), Some(Rect::from_min_size(Pos2::ZERO, size / zoom)));
            let mut out = ctx.run_ui(input, |ui| {
                if let Some(z) = change {
                    app.set_zoom(ui.ctx(), z);
                }
                app.step_zoom(ui.ctx());
                app.pay_zoom(ui.ctx());
            });
            out.textures_delta.clear();
            let sizes: Vec<egui::Vec2> = out.viewport_output.values().flat_map(|v| &v.commands).filter_map(|c| match c { egui::ViewportCommand::InnerSize(s) => Some(*s * zoom), _ => None }).collect();
            sizes
        };
        let mut run = |app: &mut App, changes: &[f32]| {
            let mut all = Vec::new();
            for z in changes {
                all.extend(go(app, true, Some(*z)));
                (0..12).for_each(|_| all.extend(go(app, true, None)));
            }
            assert!(all.is_empty(), "nothing while it fills the screen: {all:?}");
            (0..12).for_each(|_| all.extend(go(app, false, None)));
            all
        };
        assert_eq!(run(&mut app, &[1.25, 1.]), vec![]);
        assert_eq!(run(&mut app, &[1.25]), vec![vec2(1800., 1125.)]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A window that grows with its scale does so about its middle, and hangs over no edge of the screen further than it did: on
    /// a second screen, left of the first, too.
    #[test]
    fn a_window_that_grows_stays_on_its_screen() {
        let at = |x, y, room| grown_at(area(x, y, 1000., 600.), vec2(1500., 900.), Some(room));
        let first = area(0., 0., 2560., 1400.);
        assert_eq!(at(780., 400., first), pos2(530., 250.), "about its middle");
        assert_eq!(at(1500., 20., first), pos2(1060., 0.), "right and top");
        assert_eq!(at(10., 790., first), pos2(0., 500.), "left and bottom");
        assert_eq!(at(1700., 400., first), pos2(1200., 250.), "over the edge already: no further");
        let second = area(-1920., -200., 1920., 1040.);
        assert_eq!(at(-1900., -190., second), pos2(-1920., -200.));
        assert_eq!(at(-1010., 100., second), pos2(-1500., -60.));
        assert_eq!(grown_at(area(0., 0., 1000., 600.), vec2(1500., 900.), Some(area(0., 0., 1366., 728.))), pos2(0., 0.), "its corner first");
    }

    /// The scale's slider is put on when it is let go of, and kept; no step is offered whose smallest window the screen
    /// has no room for; Ctrl with + and - goes by tens, with 0 back to 100 %.
    #[test]
    fn the_scale_is_put_on_when_its_slider_is_let_go_of() {
        let (mut app, ctx, dir) = app("scale");
        app.intro_done = true;
        let mut time = 1.;
        let mut go = |app: &mut App, screen: egui::Vec2, events: Vec<egui::Event>| {
            for events in [events, vec![], vec![], vec![], vec![], vec![], vec![], vec![]] {
                time += 0.1;
                let zoom = ctx.zoom_factor();
                let mut input = egui::RawInput { screen_rect: Some(area(0., 0., 1440. / zoom, 900. / zoom)), time: Some(time), events, focused: true, ..Default::default() };
                input.viewports.entry(egui::ViewportId::ROOT).or_default().monitor_size = Some(screen / zoom);
                let mut out = ctx.run_ui(input, |ui| {
                    app.zoom_keys(ui.ctx());
                    app.step_zoom(ui.ctx());
                    app.zoom_row(ui);
                });
                out.textures_delta.clear();
            }
            (ctx.zoom_factor() * 100.).round() as u32
        };
        let (wide, small) = (vec2(2560., 1440.), vec2(1366., 768.));
        // Pressed fast, each is counted, and none cuts the one before short.
        let fast = |k| [key(k, egui::Modifiers::COMMAND), key(k, egui::Modifiers::COMMAND), key(k, egui::Modifiers::COMMAND)].concat();
        assert_eq!(go(&mut app, wide, fast(egui::Key::Plus)), 130);
        assert_eq!(go(&mut app, wide, fast(egui::Key::Minus)), 100);
        let press = |pressed| egui::Event::PointerButton { pos: pos2(5., 700.), button: egui::PointerButton::Primary, pressed, modifiers: NONE };
        assert_eq!(go(&mut app, wide, vec![egui::Event::PointerMoved(pos2(5., 700.)), press(true)]), 100);
        app.zoom_held = Some(step_of(1.35));
        assert_eq!(go(&mut app, wide, vec![]), 100, "not while it is held");
        assert_eq!(go(&mut app, wide, vec![press(false)]), 135);
        assert_eq!(std::fs::read_to_string(dir.join("LumeVista.zoom")).unwrap(), "135");
        let ctrl = |k| key(k, egui::Modifiers::COMMAND);
        assert_eq!(go(&mut app, wide, ctrl(egui::Key::Minus)), 125);
        assert_eq!(go(&mut app, wide, ctrl(egui::Key::Plus)), 135);
        assert_eq!([(); 3].map(|_| go(&mut app, wide, ctrl(egui::Key::Plus))), [145, 150, 150]);
        assert_eq!(go(&mut app, wide, ctrl(egui::Key::Num0)), 100);
        assert_eq!([(); 3].map(|_| go(&mut app, small, ctrl(egui::Key::Plus))), [110, 120, 125], "no more than the screen has room for");
        assert_eq!([(); 4].map(|_| go(&mut app, small, ctrl(egui::Key::Minus))), [115, 105, 95, 85]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A question over the window leaves its top the window's own: it is moved by it, and its buttons work.
    #[test]
    fn a_question_leaves_the_windows_top_alone() {
        let (mut app, ctx, dir) = app("drag-asked");
        app.intro_done = true;
        app.ask("Files to download first\n\nDownload them now?", Kind::Question, Then::Nothing);
        assert_eq!(app.dialogs.len(), 1);
        let mut time = 1.;
        let mut go = |app: &mut App, events: Vec<egui::Event>| {
            time += 0.05;
            let input = egui::RawInput { screen_rect: Some(area(0., 0., 1440., 900.)), time: Some(time), events, focused: true, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                app.keys(&ctx);
                app.shell(ui, &ctx);
                let _ = app.show_dialog(&ctx);
                app.top_stays(&ctx);
            });
            out.textures_delta.clear();
            out.viewport_output.values().flat_map(|v| v.commands.iter().map(|c| format!("{c:?}"))).filter(|c| c.starts_with("StartDrag") || c.starts_with("Minimized") || c == "Close").collect::<Vec<_>>()
        };
        let press = |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for _ in 0..6 {
            go(&mut app, vec![]);
        }
        // (By an empty place, and by one of the tabs, which are the page's and wait.)
        for from in [pos2(250., 40.), pos2(560., 30.)] {
            let mut all = vec![];
            for events in [vec![egui::Event::PointerMoved(from)], vec![press(from, true)], vec![egui::Event::PointerMoved(from + vec2(20., 8.))], vec![egui::Event::PointerMoved(from + vec2(40., 16.))], vec![press(from + vec2(40., 16.), false)]] {
                all.extend(go(&mut app, events));
            }
            assert_eq!(all, ["StartDrag"], "{from:?}");
        }
        let bar = app.quick.top_bar;
        assert!(bar.is_none(), "for this frame only");
        let mut asked = vec![];
        for (n, x) in [(0, 0.), (2, 70.)] {
            let at = pos2(1440. - 117. + 5. + 16. + x, 30.);
            let _ = n;
            for events in [vec![egui::Event::PointerMoved(at)], vec![press(at, true)], vec![press(at, false)]] {
                asked.extend(go(&mut app, events));
            }
        }
        assert_eq!(asked, ["Minimized(true)", "Close"]);
        assert_eq!(app.dialogs.len(), 1, "the question still waits");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A window that fills the screen is not asked to move or to be sized: asked for a move that Windows never
    /// starts, the windowing library would take every later one for still going on. Its usual size back, it is.
    #[test]
    fn a_window_that_fills_the_screen_is_not_asked_to_move() {
        let (mut app, ctx, dir) = app("drag-filling");
        app.intro_done = true;
        let mut time = 1.;
        let mut go = |app: &mut App, filling: bool, events: Vec<egui::Event>| {
            time += 0.05;
            let mut input = egui::RawInput { screen_rect: Some(area(0., 0., 1440., 900.)), time: Some(time), events, focused: true, ..Default::default() };
            input.viewports.entry(egui::ViewportId::ROOT).or_default().maximized = Some(filling);
            let mut out = ctx.run_ui(input, |ui| {
                app.keys(&ctx);
                app.shell(ui, &ctx);
            });
            out.textures_delta.clear();
            out.viewport_output.values().flat_map(|v| v.commands.iter().map(|c| format!("{c:?}"))).filter(|c| c.starts_with("StartDrag") || c.starts_with("BeginResize") || c.starts_with("Maximized") || c.starts_with("OuterPosition")).collect::<Vec<String>>()
        };
        let press = |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        // (Dragged while it fills the screen, it is asked for its usual size, and to move only once it has it.)
        for (filling, asked) in [(true, vec!["Maximized(false)"]), (false, vec!["StartDrag", "BeginResize(South)"])] {
            let (top, edge) = (pos2(250., 40.), pos2(700., 898.));
            let mut all = vec![];
            for events in [
                vec![], vec![egui::Event::PointerMoved(top)], vec![press(top, true)], vec![egui::Event::PointerMoved(top + vec2(12., 6.))],
                vec![egui::Event::PointerMoved(top + vec2(30., 16.))], vec![press(top + vec2(30., 16.), false)],
                vec![egui::Event::PointerMoved(edge)], vec![press(edge, true)], vec![press(edge, false)],
            ] {
                all.extend(go(&mut app, filling, events));
            }
            assert_eq!(all, asked, "filling the screen: {filling}");
        }
        // Held, it comes down under the pointer: where it was taken hold of stays there, and it is moved from then on.
        let top = pos2(720., 40.);
        for events in [vec![egui::Event::PointerMoved(top)], vec![press(top, true)], vec![egui::Event::PointerMoved(top + vec2(0., 20.))]] {
            go(&mut app, true, events);
        }
        assert!(app.quick.pull.is_some());
        let down = go(&mut app, false, vec![]);
        assert_eq!((down.len(), down[1].as_str(), app.quick.pull), (2, "StartDrag", None), "{down:?}");
        assert!(down[0].starts_with("OuterPosition"), "{down:?}");
        go(&mut app, false, vec![press(top, false)]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// In a mirrored window the pointer is where it is on the screen: the window comes down under it, not at the other side.
    #[test]
    fn a_mirrored_window_is_pulled_down_under_the_pointer() {
        for lang in [Lang::En, Lang::ALL.into_iter().find(|l| l.rtl()).unwrap()] {
            let (mut app, ctx, dir) = app(&format!("pull-{}", lang.code()));
            crate::rtl::install(&ctx);
            (app.lang, app.intro_done) = (lang, true);
            let mut time = 1.;
            let mut go = |app: &mut App, wide: f32, filling: bool, events: Vec<egui::Event>| {
                time += 0.05;
                let mut input = egui::RawInput { screen_rect: Some(area(0., 0., wide, 800.)), time: Some(time), events, focused: true, ..Default::default() };
                input.viewports.entry(egui::ViewportId::ROOT).or_default().maximized = Some(filling);
                let mut out = ctx.run_ui(input, |ui| app.shell(ui, &ctx));
                out.textures_delta.clear();
                out.viewport_output.values().flat_map(|v| &v.commands).find_map(|c| match c {
                    egui::ViewportCommand::OuterPosition(at) => Some(*at),
                    _ => None,
                })
            };
            let top = pos2(400., 40.);
            let button = egui::Event::PointerButton { pos: top, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() };
            for events in [vec![], vec![], vec![egui::Event::PointerMoved(top)], vec![button], vec![egui::Event::PointerMoved(top + vec2(0., 20.))]] {
                go(&mut app, 1920., true, events);
            }
            assert!(app.quick.pull.is_some(), "{lang:?}");
            // As far along its top as it was, 400 of 1920.
            let at = go(&mut app, 1200., false, vec![]).unwrap();
            assert!((400. - at.x - 250.).abs() < 2., "{lang:?}: {at:?}");
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    /// N goes to a note's button where one is shown, and is a letter like any other where none is.
    #[test]
    fn n_takes_the_keyboard_to_the_newest_note() {
        let (mut app, ctx, dir) = app("note-key");
        app.intro_done = true;
        app.quick.notes.clear();
        let mut time = 1.;
        let mut go = |app: &mut App, events: Vec<egui::Event>| {
            time += 0.05;
            let input = egui::RawInput { screen_rect: Some(area(0., 0., 1440., 900.)), time: Some(time), events, focused: true, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                app.keys(&ctx);
                app.shell(ui, &ctx);
            });
            out.textures_delta.clear();
        };
        let typed = || [key(egui::Key::N, NONE), vec![egui::Event::Text("n".into())]].concat();
        app.note_with("It closed", "Details", NoteAct::Do(Then::Nothing));
        for _ in 0..3 {
            go(&mut app, vec![]);
        }
        go(&mut app, typed());
        go(&mut app, vec![]);
        assert_eq!(app.quick.pop, None);
        let spot = egui::Id::unique(("vista_notice", app.quick.notes[0].id)).with(("spot", 0usize));
        assert_eq!(ctx.memory(|m| m.focused()), Some(spot));
        ctx.memory_mut(|m| m.surrender_focus(spot));
        app.quick.notes.clear();
        go(&mut app, vec![]);
        go(&mut app, typed());
        assert_eq!(app.quick.pop, Some(Pop::Search));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn review_320_manual_restore_during_play() {
        use eframe::App as _;
        let (mut app, ctx, dir) = app("manual-restore");
        app.frames = 10;
        app.intro_done = true;
        app.driver_waits = false;
        app.hw_rx = None;
        app.s.set("discord", "off");
        app.s.set("update_check", "off");
        app.audio = Some(crate::launcher_audio::LauncherAudio::without_device_for_test());
        let (_still_playing, rx) = channel();
        app.game_rx = Some(rx);
        app.game_was_running = true;
        app.hide_when_up = true;
        app.game_started = std::time::Instant::now().checked_sub(STAYS_UP);
        let mut frame = eframe::Frame::_new_kittest();
        let input = |minimized| {
            let mut i = egui::RawInput { screen_rect: Some(area(0., 0., 1160., 736.)), ..Default::default() };
            i.viewports.entry(egui::ViewportId::ROOT).or_default().minimized = Some(minimized);
            i
        };
        let mut out = ctx.run_ui(input(false), |ui| {
            app.logic(&ctx, &mut frame);
            app.ui(ui, &mut frame);
        });
        out.textures_delta.clear();
        assert!(app.hidden && app.quick.cards_left.is_empty(), "the live scenes' card, which made nothing, is done with");
        // eframe's scheduled passes while minimized run logic alone.
        let _ = ctx.run_logic(&input(true), |ctx| app.logic(ctx, &mut frame));
        let mut out = ctx.run_ui(input(false), |ui| {
            app.logic(&ctx, &mut frame);
            app.ui(ui, &mut frame);
        });
        out.textures_delta.clear();
        std::fs::remove_dir_all(dir).unwrap();
        assert!(!app.hidden && !out.shapes.is_empty(), "Restored during play, {} shapes", out.shapes.len());
    }

    #[test]
    fn review_320_folder_message_uses_the_same_probe() {
        let (mut app, _, dir) = app("folder-message");
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(dir.join("bin/larp.exe"), b"test").unwrap();
        app.root = Root::at(&dir);
        app.s.set("game_dir", dir.to_string_lossy().to_string());
        let exe = dir.join(paths::GAME_EXE);
        std::fs::write(&exe, b"tiny").unwrap();
        let before = app.start_state();
        assert_eq!(before.reason, pccheck::Reason::CutShort);
        std::fs::remove_file(&exe).unwrap();
        // The same result should format consistently without a second disk lookup.
        let after = app.start_state();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(before, after);
    }

    #[test]
    fn review_320_first_open_from_search() {
        let (mut app, ctx, dir) = app("search-keys");
        // The Open button on the Change keys search result dispatches this action.
        app.act("keys");
        frame(&mut app, &ctx, 1., vec![]);
        let drawn = frame(&mut app, &ctx, 1.1, vec![]);
        std::fs::remove_dir_all(dir).unwrap();
        assert!(drawn.iter().any(|(s, _)| s == "Assign action"), "Expected the keyboard editor");
    }

    #[test]
    fn review_320_another_keyboard_scheme_requires_new_consent() {
        let (mut app, ctx, dir) = app("edit-again");
        // Modern PC's keys are the ones shown: nothing to consent to.
        app.s.set("keyboard", "modern");
        app.open_editor(true, Rect::NOTHING);
        frame(&mut app, &ctx, 1., vec![]);
        let drawn = frame(&mut app, &ctx, 1.1, vec![]);
        let asks = |texts: Vec<(String, Rect)>| texts.iter().any(|(s, _)| s == "Edit these keys");
        assert!(drawn.iter().any(|(s, _)| s.starts_with("Modern PC keys")));
        assert!(!asks(drawn));
        // Darner reads its own file: its keys are not these, and editing these is asked about.
        app.close_pop();
        frame(&mut app, &ctx, 1.2, vec![]);
        app.take_choice("keyboard", "darner");
        app.act("keys");
        for i in 0..4 {
            frame(&mut app, &ctx, 1.4 + 0.1 * f64::from(i), vec![]);
        }
        let prompted = asks(frame(&mut app, &ctx, 1.8, vec![]));
        std::fs::remove_dir_all(dir).unwrap();
        assert!(prompted, "Darner's keys are not the ones shown");
    }

    fn wheel_input(app: &mut App, ctx: &egui::Context, time: f64, unit: egui::MouseWheelUnit, deltas: &[f32]) {
        let mut events = vec![egui::Event::PointerMoved(pos2(40., 40.))];
        for y in deltas {
            events.push(egui::Event::MouseWheel {
                unit,
                delta: vec2(0., *y),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: NONE,
            });
        }
        let input = egui::RawInput { screen_rect: Some(area(0., 0., 300., 300.)), time: Some(time), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            let res = hit(ui, area(10., 10., 140., 100.), "wheel-input");
            app.wheel(ui, &res, "mouse_sens");
        });
        out.textures_delta.clear();
    }

    #[test]
    fn display_checks_are_shared_and_play_stays_fresh() {
        let (mut app, _, dir) = app("display-files");
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(dir.join("bin/larp.exe"), b"test").unwrap();
        app.root = Root::at(&dir);
        app.s.set("game_dir", dir.to_string_lossy().to_string());
        let initial = app.display_files();
        assert_eq!(initial.game, GameExe::Missing);
        assert!(!initial.fsr);
        std::fs::File::create(dir.join(paths::GAME_EXE)).unwrap().set_len(1 << 20).unwrap();
        let fsr = dir.join("bin/fsr");
        std::fs::create_dir_all(&fsr).unwrap();
        for name in ["amd_fidelityfx_loader_dx12.dll", "amd_fidelityfx_upscaler_dx12.dll"] {
            play::write_test_dll(&fsr.join(name));
        }
        assert_eq!(app.game_state(), GameExe::Ok);
        assert!(std::rc::Rc::ptr_eq(&initial, &app.display_files()));
        assert_eq!(app.lacking(), Some(Lack::Folder(GameExe::Missing)));
        assert!(!app.profile_host().fsr);
        app.refresh_components();
        assert!(app.profile_host().fsr);
        assert_eq!(app.display_files().game, GameExe::Ok);
        app.s.set("game_dir", "");
        assert_eq!(app.display_files().game, GameExe::Missing);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn review_320_one_swipe_is_one_step() {
        use egui::MouseWheelUnit::Point;
        let (mut app, ctx, dir) = app("swipe");
        app.s.set("mouse_sens", "1.0");
        wheel_input(&mut app, &ctx, 1., Point, &[]);
        for time in [1.1, 1.15, 1.2] {
            wheel_input(&mut app, &ctx, time, Point, &[-3.]);
        }
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(app.s.get("mouse_sens"), "1.25");
    }

    #[test]
    fn review_320_two_wheel_notches_in_one_frame() {
        use egui::MouseWheelUnit::Line;
        let (mut app, ctx, dir) = app("wheel");
        app.s.set("mouse_sens", "1.0");
        wheel_input(&mut app, &ctx, 1., Line, &[]);
        wheel_input(&mut app, &ctx, 1.1, Line, &[-1., -1.]);
        assert_eq!(app.s.get("mouse_sens"), "1.5");
        wheel_input(&mut app, &ctx, 1.2, Line, &[2.]);
        assert_eq!(app.s.get("mouse_sens"), "1.0");
        wheel_input(&mut app, &ctx, 1.3, Line, &[4., -1.]);
        assert_eq!(app.s.get("mouse_sens"), "0.75");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn typing_finds_a_setting_and_enter_goes_to_it() {
        let (mut app, ctx, dir) = app("typing");
        frame(&mut app, &ctx, 1., vec![]);
        frame(&mut app, &ctx, 1.1, vec![egui::Event::Text("d".into())]);
        assert_eq!((app.quick.pop, app.quick.text.as_str()), (Some(Pop::Search), "d"));
        frame(&mut app, &ctx, 1.2, vec![]);
        frame(&mut app, &ctx, 1.3, vec![egui::Event::Text("raw distance".into())]);
        assert_eq!(app.quick.text, "draw distance");
        let there = frame(&mut app, &ctx, 1.4, vec![]);
        assert!(there.iter().any(|(t, r)| t == "Graphics" && r.top() > 100.), "{there:?}");
        frame(&mut app, &ctx, 1.5, key(egui::Key::Enter, NONE));
        assert_eq!((app.quick.pop, app.page), (None, 2));
        // It is brought into sight, whatever was above it.
        for i in 0..40 {
            frame(&mut app, &ctx, 1.6 + i as f64 * 0.05, vec![]);
        }
        let there = frame(&mut app, &ctx, 4., vec![]);
        assert!(there.iter().any(|(t, _)| t == "Draw distance"), "{there:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// What a button says of itself comes with the pointer resting on it, without a press, and goes with one.
    #[test]
    fn a_tip_comes_with_the_pointer_at_rest_and_goes_with_a_press() {
        let (mut app, ctx, dir) = app("tips");
        let there = frame(&mut app, &ctx, 1., vec![]);
        let play = there.iter().find(|(t, _)| t == "UPDATE CENTER").unwrap().1.center();
        // What is over the button, that was not there before.
        let tips = |now: &[(String, Rect)]| now.iter().filter(|(t, r)| r.bottom() < play.y - 20. && r.top() > play.y - 140. && (r.center().x - play.x).abs() < 260. && !there.contains(&(t.clone(), *r))).count();
        frame(&mut app, &ctx, 1.1, vec![egui::Event::PointerMoved(play)]);
        assert_eq!(tips(&frame(&mut app, &ctx, 1.3, vec![])), 0, "not at once");
        for i in 0..12 {
            frame(&mut app, &ctx, 1.4 + i as f64 * 0.1, vec![]);
        }
        let now = frame(&mut app, &ctx, 2.6, vec![]);
        assert!(tips(&now) > 0, "{now:?}");
        frame(&mut app, &ctx, 2.7, vec![egui::Event::PointerButton { pos: play, button: egui::PointerButton::Primary, pressed: true, modifiers: NONE }]);
        assert_eq!(tips(&frame(&mut app, &ctx, 2.75, vec![])), 0, "gone with the press");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The side panel's rows open what is theirs with a press and put it away with another: the game's files
    /// as this PC.
    #[test]
    fn a_side_panels_row_puts_away_what_it_opened() {
        let (mut app, ctx, dir) = app("side-rows");
        let mut t = 1.;
        for page in [6, 0, 2, 3, 5, 7] {
            app.page = page;
            let there = frame(&mut app, &ctx, t, vec![]);
            frame(&mut app, &ctx, t + 0.5, vec![]);
            for (word, pop) in [("Components", Pop::More(More::Files)), ("Your PC", Pop::PcCheck)] {
                let row = there.iter().find(|(t, r)| t == word && r.left() < 200.).unwrap_or_else(|| panic!("{word}: {there:?}")).1.center();
                click(&mut app, &ctx, t + 1., row);
                frame(&mut app, &ctx, t + 2., vec![]);
                assert_eq!(app.quick.pop, Some(pop), "{word} opens on page {page}");
                click(&mut app, &ctx, t + 3., row);
                frame(&mut app, &ctx, t + 4., vec![]);
                assert_eq!(app.quick.pop, None, "{word} closes on page {page}");
                t += 5.;
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
    /// A long page that came after "Loading" is shown as high as the window has room for, not in the few lines
    /// its window had while it waited.
    #[test]
    fn a_long_page_that_was_waited_for_is_shown_high() {
        let (mut app, ctx, dir) = app("reader-high");
        app.quick.reader = Some(Reader { url: "https://github.com/a/b/blob/main/CHANGELOG.md".into(), name: "CHANGELOG.md".into(), got: Default::default(), text: None });
        frame(&mut app, &ctx, 1., vec![]);
        frame(&mut app, &ctx, 1.1, vec![]);
        let high = |ctx: &egui::Context| ctx.memory(|m| m.area_rect(egui::Id::unique("vista_reader"))).map_or(0., |r| r.height());
        let waiting = high(&ctx);
        let text: String = (0..80).map(|i| format!("Line {i} of the changes.\n\n")).collect();
        app.quick.reader.as_mut().unwrap().text = Some(Ok(text));
        for i in 0..4 {
            frame(&mut app, &ctx, 2. + f64::from(i) / 10., vec![]);
        }
        assert!(waiting > 0. && high(&ctx) > waiting + 300., "{waiting} then {}", high(&ctx));
        std::fs::remove_dir_all(dir).unwrap();
    }
    /// A page of text read in the launcher: a variable in it goes into the Environment variables' field with a
    /// press on it and one on what opens, which then says so, and the rest of the field stays; Escape puts the
    /// page away.
    #[test]
    fn a_variable_in_the_notes_is_added_from_where_it_is_read() {
        let (mut app, ctx, dir) = app("reader");
        app.s.set("extra", "LARP_A=1;LARP_SHOW=0");
        let text = "# What is new\n\nTry `LARP_SHOW=1` or read `larp.exe`.\n".to_owned();
        app.quick.reader = Some(Reader { url: "https://github.com/a/b/blob/main/docs/NOTES.md".into(), name: "NOTES.md".into(), got: Default::default(), text: Some(Ok(text)) });
        frame(&mut app, &ctx, 1., vec![]);
        let there = frame(&mut app, &ctx, 1.1, vec![]);
        let has = |there: &[(String, Rect)], word: &str| there.iter().any(|(t, _)| t == word);
        assert!(has(&there, "NOTES.md") && has(&there, "What is new") && has(&there, "Open in browser"), "{there:?}");
        let code = there.iter().find(|(t, _)| t == "LARP_SHOW=1").unwrap().1.center();
        click(&mut app, &ctx, 2., code);
        let there = frame(&mut app, &ctx, 2.5, vec![]);
        assert!(has(&there, "Add to environment variables") && has(&there, "Copy") && has(&there, "Replaces LARP_SHOW=0"), "{there:?}");
        let add = there.iter().find(|(t, _)| t == "Add to environment variables").unwrap().1.center();
        click(&mut app, &ctx, 3., add);
        let there = frame(&mut app, &ctx, 3.5, vec![]);
        assert_eq!(app.s.get("extra"), "LARP_A=1; LARP_SHOW=1");
        assert!(has(&there, "Added to environment variables") && !has(&there, "Add to environment variables") && app.quick.reader.is_some(), "{there:?}");
        // What is no variable is only copied.
        frame(&mut app, &ctx, 4., vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: NONE }]);
        let there = frame(&mut app, &ctx, 4.5, vec![]);
        assert!(!has(&there, "Copy") && app.quick.reader.is_some(), "the menu goes first: {there:?}");
        let other = there.iter().find(|(t, _)| t == "larp.exe").unwrap().1.center();
        click(&mut app, &ctx, 5., other);
        let there = frame(&mut app, &ctx, 5.5, vec![]);
        assert!(has(&there, "Copy") && !has(&there, "Add to environment variables") && !has(&there, "Already in environment variables"), "{there:?}");
        frame(&mut app, &ctx, 6., vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: NONE }]);
        frame(&mut app, &ctx, 6.5, vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: NONE }]);
        frame(&mut app, &ctx, 7., vec![]);
        assert!(app.quick.reader.is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn a_markdown_file_is_read_here_and_a_variable_keeps_the_rest_of_the_field() {
        assert_eq!(md_raw("https://github.com/a/b/blob/main/docs/CHANGELOG.md#top").as_deref(), Some("https://raw.githubusercontent.com/a/b/main/docs/CHANGELOG.md"));
        assert_eq!(md_raw("https://raw.githubusercontent.com/a/b/v1/x.MD").as_deref(), Some("https://raw.githubusercontent.com/a/b/v1/x.MD"));
        for other in ["https://github.com/a/b/releases/tag/v1", "https://example.com/x.md", "https://github.com/a/b/tree/main/docs.md", "https://github.com/a/b/blob/main/x.png"] {
            assert_eq!(md_raw(other), None, "{other}");
        }
        assert_eq!(code_variables("LARP_A=1; LARP_B=0"), [("LARP_A".to_owned(), "1".to_owned()), ("LARP_B".to_owned(), "0".to_owned())]);
        for other in ["LARP_A", "larp.exe", "LARP_A=", "set LARP_A=1", "LARP_A=1; x", "PATH=1", "LARP_A=a b"] {
            assert!(code_variables(other).is_empty(), "{other}");
        }
        assert_eq!(play::with_variable("", "LARP_A", "1"), "LARP_A=1");
        assert_eq!(play::with_variable("LARP_B=0;", "LARP_A", "1"), "LARP_B=0; LARP_A=1");
        assert_eq!(play::with_variable("LARP_B=0; larp_a=0;LARP_C=x", "LARP_A", "1"), "LARP_B=0; LARP_A=1;LARP_C=x");
    }
    /// The music's card: there with the pointer on the speaker, where the wheel moves the level; a press keeps
    /// it, with its name, and another puts it away; the speaker in it mutes and the level keeps its place.
    #[test]
    fn the_musics_card_comes_with_the_pointer_and_stays_with_a_press() {
        let (mut app, ctx, dir) = app("music-card");
        let there = frame(&mut app, &ctx, 1., vec![]);
        let has = |there: &[(String, Rect)], word: &str| there.iter().any(|(t, _)| t == word);
        assert!(!has(&there, "In the shuffle"));
        let speaker = app.quick.speaker.map(|r| pos2(r.left() + 22., r.center().y)).unwrap();
        frame(&mut app, &ctx, 1.1, vec![egui::Event::PointerMoved(speaker)]);
        // (Not before the pointer has rested on it.)
        assert!(!has(&frame(&mut app, &ctx, 1.3, vec![]), "In the shuffle"));
        frame(&mut app, &ctx, 1.6, vec![]);
        let there = frame(&mut app, &ctx, 1.65, vec![]);
        // (As the one that stays, with its name: a press only keeps it.)
        assert!(has(&there, "In the shuffle") && has(&there, "Music") && app.quick.pop.is_none(), "{there:?}");
        let was: f32 = app.s.get("music_volume").parse().unwrap();
        frame(&mut app, &ctx, 1.7, vec![egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: vec2(0., 1.), modifiers: NONE, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel }]);
        assert_eq!(app.s.get("music_volume").parse::<f32>().unwrap(), was + 5.);
        // It leaves a few seconds after the pointer has.
        frame(&mut app, &ctx, 1.8, vec![egui::Event::PointerMoved(pos2(900., 400.))]);
        assert!(has(&frame(&mut app, &ctx, 3.5, vec![]), "In the shuffle"));
        frame(&mut app, &ctx, 5., vec![]);
        assert!(!has(&frame(&mut app, &ctx, 5.1, vec![]), "In the shuffle"));
        // Or at once with a press beside it; one on the card itself leaves it.
        for (t, on_card) in [(5.2, true), (5.6, false)] {
            frame(&mut app, &ctx, t, vec![egui::Event::PointerMoved(speaker)]);
            frame(&mut app, &ctx, t + 0.1, vec![egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: vec2(0., 1.), modifiers: NONE, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown }]);
            let there = frame(&mut app, &ctx, t + 0.15, vec![]);
            let name = there.iter().find(|(t, _)| t == "Music").unwrap().1.center();
            let at = if on_card { name } else { pos2(900., 400.) };
            click(&mut app, &ctx, t + 0.2, at);
            assert_eq!(has(&frame(&mut app, &ctx, t + 0.35, vec![]), "In the shuffle"), on_card);
        }
        // Pressed, it stays, and says what it is.
        click(&mut app, &ctx, 6., speaker);
        frame(&mut app, &ctx, 6.3, vec![egui::Event::PointerMoved(pos2(900., 400.))]);
        let there = frame(&mut app, &ctx, 7.5, vec![]);
        assert!(app.quick.pop == Some(Pop::Sound) && has(&there, "Music") && has(&there, "In the shuffle") && !has(&there, "Worth"));
        // The songs are behind their row.
        let row = there.iter().find(|(t, _)| t == "In the shuffle").unwrap().1.center();
        click(&mut app, &ctx, 8., row);
        // (It grows upward: a frame to find its height.)
        frame(&mut app, &ctx, 8.4, vec![]);
        let there = frame(&mut app, &ctx, 8.5, vec![]);
        assert!(has(&there, "Worth") && has(&there, "Be Positive"));
        // Muted by the speaker beside the level, which keeps its place.
        let level = app.s.get("music_volume").to_owned();
        let mute = pos2(there.iter().find(|(t, _)| t == "In the shuffle").unwrap().1.left() + 10., there.iter().find(|(t, _)| t.ends_with(" %")).unwrap().1.center().y);
        click(&mut app, &ctx, 9., mute);
        let there = frame(&mut app, &ctx, 9.5, vec![]);
        assert!(!app.s.on("music") && has(&there, "Muted") && app.s.get("music_volume") == level);
        // Another press on the side panel's speaker puts it away.
        click(&mut app, &ctx, 10., speaker);
        assert_eq!(app.quick.pop, None);
        // And one press on its cross, with the pointer still where the card was: the pointer's own does not come.
        frame(&mut app, &ctx, 11., vec![egui::Event::PointerMoved(pos2(900., 400.))]);
        frame(&mut app, &ctx, 16., vec![]);
        click(&mut app, &ctx, 17., speaker);
        assert_eq!(app.quick.pop, Some(Pop::Sound));
        frame(&mut app, &ctx, 17.5, vec![]);
        let there = frame(&mut app, &ctx, 17.6, vec![]);
        assert!(has(&there, "In the shuffle"));
        let card = ctx.memory(|m| m.area_rect(egui::Id::unique(("vista_pop", Pop::Sound)))).unwrap();
        let cross = card.right_top() + vec2(-26., 26.);
        click(&mut app, &ctx, 18., cross);
        assert_eq!(app.quick.pop, None);
        for t in [18.2, 18.6, 19.5] {
            assert!(!has(&frame(&mut app, &ctx, t, vec![]), "In the shuffle"), "gone with one press");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// What the first start needs is told of beside Components, and every button of the side panel answers meanwhile.
    #[test]
    fn the_side_panel_answers_while_the_first_start_is_told_of() {
        let (mut app, ctx, dir) = app("panel-answers");
        (app.root.layer, app.root.alone, app.root.packaged) = (None, true, true);
        app.offer_first();
        for i in 0..10 {
            frame(&mut app, &ctx, 1. + f64::from(i) * 0.1, vec![]);
        }
        assert!(app.told_by_files());
        let speaker = app.quick.speaker.map(|r| pos2(r.left() + 22., r.center().y)).unwrap();
        let mut time = 3.;
        for (at, pop) in [(speaker, Pop::Sound), (speaker - vec2(38., 0.), Pop::Sky), (app.quick.files_at.unwrap().center(), Pop::More(More::Files))] {
            click(&mut app, &ctx, time, at);
            assert_eq!(app.quick.pop, Some(pop));
            for i in 0..6 {
                frame(&mut app, &ctx, time + 0.3 + f64::from(i) * 0.1, vec![]);
            }
            assert_eq!(app.quick.pop, Some(pop), "it stays");
            click(&mut app, &ctx, time + 1., pos2(1100., 300.));
            frame(&mut app, &ctx, time + 1.4, vec![]);
            assert!(app.quick.pop.is_none() && app.told_by_files());
            time += 6.;
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The music's card that shows by the pointer goes with a press once it has shown for a second, and stays gone
    /// until the pointer has left the speaker; a press as it comes keeps it, without a blink.
    #[test]
    fn a_press_puts_away_the_music_card_that_has_shown_for_a_second() {
        let has = |there: &[(String, Rect)], what: &str| there.iter().any(|(t, _)| t == what);
        let (mut app, ctx, dir) = app("music-press");
        frame(&mut app, &ctx, 1., vec![]);
        let speaker = app.quick.speaker.map(|r| pos2(r.left() + 22., r.center().y)).unwrap();
        let elsewhere = || vec![egui::Event::PointerMoved(pos2(900., 400.))];
        let press = |down| vec![egui::Event::PointerButton { pos: speaker, button: egui::PointerButton::Primary, pressed: down, modifiers: NONE }];
        // Shown for a second and a half: one press, and it is gone for as long as the pointer rests there.
        for i in 0..16 {
            frame(&mut app, &ctx, 2. + i as f64 * 0.1, if i == 0 { vec![egui::Event::PointerMoved(speaker)] } else { vec![] });
        }
        frame(&mut app, &ctx, 3.55, press(true));
        frame(&mut app, &ctx, 3.6, press(false));
        for t in [3.7, 4., 5., 8.] {
            assert!(!has(&frame(&mut app, &ctx, t, vec![]), "In the shuffle") && app.quick.pop.is_none(), "{t}");
        }
        // The pointer away and back: it shows again. Pressed as it comes, it stays, and is there in every frame.
        frame(&mut app, &ctx, 9., elsewhere());
        frame(&mut app, &ctx, 10., vec![egui::Event::PointerMoved(speaker)]);
        frame(&mut app, &ctx, 10.5, vec![]);
        assert!(has(&frame(&mut app, &ctx, 10.55, press(true)), "In the shuffle"));
        frame(&mut app, &ctx, 10.6, press(false));
        assert_eq!((app.quick.pop, app.pop_come(&ctx)), (Some(Pop::Sound), 1.));
        frame(&mut app, &ctx, 10.65, vec![]);
        assert!(has(&frame(&mut app, &ctx, 10.7, vec![]), "In the shuffle"));
        // The one that stays goes with a press too, and the pointer's own does not take its place.
        click(&mut app, &ctx, 13., speaker);
        for t in [13.2, 14., 16.] {
            assert!(!has(&frame(&mut app, &ctx, t, vec![]), "In the shuffle") && app.quick.pop.is_none(), "{t}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn one_inside_a_popout_opens_it_and_escape_or_a_press_beside_closes_it() {
        let (mut app, ctx, dir) = app("inside");
        app.go_to("recording_threads");
        for i in 0..40 {
            frame(&mut app, &ctx, 1. + i as f64 * 0.05, vec![]);
        }
        // Its popout opens beside its row, with the setting lit.
        assert_eq!((app.page, app.quick.pop, app.quick.hot), (2, Some(Pop::More(More::Fine)), Some("recording_threads")));
        let there = frame(&mut app, &ctx, 4., vec![]);
        for id in app.rows_of(More::Fine) {
            assert!(there.iter().any(|(t, _)| t == app.entry_name(id)), "{id}: {there:?}");
        }
        frame(&mut app, &ctx, 4.1, key(egui::Key::Escape, NONE));
        assert_eq!(app.quick.pop, None);
        // A press on the page beside it only closes it: the row under the pointer does not answer.
        app.open_pop(Pop::Shortcuts, area(330., 690., 30., 30.));
        frame(&mut app, &ctx, 4.2, vec![]);
        frame(&mut app, &ctx, 4.25, vec![]);
        let was = app.s.clone();
        // (The page's own: it is pinned too.)
        let row = there.iter().find(|(t, r)| t == "Simple lighting" && r.left() > SIDE).unwrap().1.center();
        click(&mut app, &ctx, 4.3, row);
        assert_eq!((app.quick.pop, app.s == was), (None, true));
        click(&mut app, &ctx, 4.6, row);
        assert!(app.s != was, "closed, the page answers again");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A row's choices open in place under it, as wide as it; the arrow keys and Enter take one, which
    /// closes them. A pin's open beside the side panel, with the way to take it off.
    /// Whatever can be pinned says what it is on the panel too, in every language.
    #[test]
    fn a_pinned_setting_says_what_it_is() {
        let (mut app, _, dir) = app("pin-says");
        for lang in Lang::ALL {
            app.lang = lang;
            for e in finder::ALL.iter().filter(|e| matches!(e.kind, Way::Flip | Way::Pick) || e.id == "real_frame_cap") {
                // (A few whose names say it all have no words in the menu either.)
                assert!(!app.pin_says(e).is_empty() || ["hide_on_play", "mouse_sens", "achievement_popup", "music"].contains(&e.id), "{lang:?} {}", e.id);
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A pin taken off says so for as long as a change can be taken back, then goes; what asks something waits.
    #[test]
    fn a_pin_taken_off_does_not_stay_on_the_screen() {
        let note = |act| Note { text: "FSR version: off the panel".into(), at: Some(1.), act: Some(("Undo".into(), act)), ..Note::default() };
        let pin = note(NoteAct::Pin("fsr", 0));
        assert!(pin.passes() && pin.stays() == UNDO_FOR && pin.moves(1. + UNDO_FOR));
        assert!(!note(NoteAct::Do(Then::Nothing)).passes());
        assert!(Note { act: None, ..note(NoteAct::Do(Then::Nothing)) }.passes());
    }

    /// "Installed" waits for whoever left the PC to it, then goes by itself; what went wrong waits to be put away.
    #[test]
    fn what_went_well_is_told_until_the_player_is_back() {
        let (mut app, ctx, dir) = app("note-done");
        let read = || NoteAct::Read(Box::new(("Installed: FSR".into(), "where".into())));
        app.note_with("Installed: FSR", "Details", read());
        app.put_note(Note { text: "Not fetched".into(), mark: Some(Mark::Fix), act: Some(("Details".into(), read())), ..Note::default() });
        let told = |app: &App| app.quick.notes.iter().map(|n| n.text.clone()).collect::<Vec<_>>();
        // An hour with nobody there.
        for t in [1., 2., 3600.] {
            frame(&mut app, &ctx, t, vec![]);
        }
        assert_eq!(told(&app), ["Installed: FSR", "Not fetched"]);
        assert!(app.quick.notes.iter().all(|n| !n.passes()), "no picture is drawn for it meanwhile");
        frame(&mut app, &ctx, 3601., vec![egui::Event::PointerMoved(pos2(400., 300.))]);
        for t in [3602., 3620.] {
            frame(&mut app, &ctx, t, vec![]);
        }
        assert_eq!(told(&app).len(), 2);
        frame(&mut app, &ctx, 3601. + DONE_FOR, vec![]);
        frame(&mut app, &ctx, 3602. + DONE_FOR, vec![]);
        assert_eq!(told(&app), ["Not fetched"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Every row of the game's files says what it is, whether it is here or not, and all but the title where it is had
    /// from; one that is here also where it is.
    #[test]
    fn each_of_the_games_files_says_what_it_is() {
        use crate::pccheck::texts as words;
        let (mut app, _, dir) = app("file-tips");
        app.has_rtx = false;
        app.hw = Some(crate::pccheck::samples::with(|r| r.hw.gpu = "AMD Radeon RX 5700 XT".into()).read.hw);
        app.root.layer = Some(paths::Layer { exe: dir.join("larp.exe"), bin: dir.join("bin"), replace: None, home: dir.clone() });
        let mut seen = 0;
        for here in [false, true] {
            app.refresh_components();
            app.display_files();
            let f = app.quick.files.get_mut().as_mut().map(|f| std::rc::Rc::get_mut(f).unwrap()).unwrap();
            (f.agility, f.fsr, f.xess_fg, f.xess_sr, f.helix_fg) = (here || f.agility, true, here, here, true);
            (f.helix, f.helix_k, f.helix_fsr) = (Some(dir.join("bin").join("h.dll")), here.then(|| dir.join("bin").join("k.dll")), here.then(|| dir.join("bin")));
            f.checked += std::time::Duration::from_secs(600);
            for lang in Lang::ALL {
                app.lang = lang;
                for row in app.game_files() {
                    let what = match row.key {
                        "st_game" => &words::FILE_TITLE,
                        "st_layer" => &words::FILE_LAYER,
                        "st_agility" => &words::FILE_AGILITY,
                        "st_fsr" => &words::FILE_FSR,
                        "st_helixsr" => &words::FILE_HELIX,
                        "st_presetk" => &words::FILE_PRESET_K,
                        "st_helixfsr" => &words::FILE_HELIX_FSR,
                        "st_xess" => &words::FILE_XESS,
                        key => panic!("{key} says nothing"),
                    };
                    assert!(row.tip.contains(what.get(lang)), "{lang:?} {}: {}", row.key, row.tip);
                    assert!(row.key == "st_game" || row.tip.matches("https://").count() == 1, "{lang:?} {}: {}", row.key, row.tip);
                    assert!(row.is != FileIs::Here || row.tip.contains(&dir.display().to_string()), "{lang:?} {}: {}", row.key, row.tip);
                    assert!(!row.name.contains(['\u{60c}', '\u{3001}', ',']), "{lang:?} {}", row.name);
                    seen += 1;
                }
            }
        }
        assert!(seen >= 2 * 8 * Lang::ALL.len(), "{seen}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The upscalers are buttons over the modes and the size, which are the same for all; one that is not here is gray and
    /// leads to its row of the game's files.
    #[test]
    fn the_upscalers_share_their_modes_and_their_size() {
        let (mut app, ctx, dir) = app("tree");
        app.has_rtx = false;
        app.s.set("upscaler", "fsr quality");
        app.display_files();
        let mut files = app.quick.files.take().unwrap();
        let f = std::rc::Rc::get_mut(&mut files).unwrap();
        (f.fsr, f.xess_sr, f.helix) = (true, true, None);
        f.checked += std::time::Duration::from_secs(600);
        *app.quick.files.borrow_mut() = Some(files);
        app.open_pop(Pop::One("upscaler"), Rect::NOTHING);
        let mut time = 1.;
        let mut see = |app: &mut App, press: Option<&str>| {
            for _ in 0..3 {
                time += 0.2;
                frame(app, &ctx, time, vec![]);
            }
            time += 0.1;
            if let Some(words) = press {
                let there = frame(app, &ctx, time, vec![]);
                let at = there.iter().rev().find(|(t, r)| t == words && r.left() > SIDE && r.top() < 800.).unwrap_or_else(|| panic!("{words}: {there:?}")).1.center();
                click(app, &ctx, time + 0.1, at);
                time += 0.5;
            }
            time += 0.1;
            frame(app, &ctx, time, vec![]).into_iter().map(|(t, _)| t).collect::<Vec<_>>()
        };
        let has = |there: &[String], words: &str| there.iter().any(|t| t == words);
        let there = see(&mut app, None);
        for words in ["Off", "DLSS", "FSR", "XeSS", "Native (anti-aliasing only)", "Quality (67%)", "Render size", "33%", "100%"] {
            assert!(has(&there, words), "{words}: {there:?}");
        }
        let stays = Some(Pop::One("upscaler"));
        // Another takes over the size there is, a mode's or the player's own, and the menu stays.
        see(&mut app, Some("XeSS"));
        assert_eq!((app.s.get("upscaler"), app.quick.pop), ("xess quality", stays));
        app.s.set("upscaler", "xess 73%");
        assert!(see(&mut app, None).iter().any(|t| t.ends_with("73%")));
        see(&mut app, Some("FSR"));
        assert_eq!((app.s.get("upscaler"), app.quick.pop), ("fsr 73%", stays));
        see(&mut app, Some("Balanced (58%)"));
        assert_eq!((app.s.get("upscaler"), app.quick.pop), ("fsr balanced", stays));
        // On its page the list stays too.
        app.close_pop();
        app.page = 2;
        see(&mut app, Some("Upscaling"));
        assert_eq!(app.quick.pop, Some(Pop::Choices("upscaler")));
        see(&mut app, Some("Performance (50%)"));
        assert_eq!((app.s.get("upscaler"), app.quick.pop), ("fsr performance", Some(Pop::Choices("upscaler"))));
        app.close_pop();
        app.page = 6;
        app.open_pop(Pop::One("upscaler"), Rect::NOTHING);
        // Off: the modes and the size are shown, and nothing in them changes it.
        see(&mut app, Some("Off"));
        for words in ["Balanced (58%)", "Quality (67%)", "100%"] {
            see(&mut app, Some(words));
            assert_eq!((app.s.get("upscaler"), app.quick.pop), ("game taa", stays), "{words}");
        }
        // On again: at the size the game had by itself.
        see(&mut app, Some("XeSS"));
        assert_eq!(app.s.get("upscaler"), "xess quality");
        // One that is not here.
        see(&mut app, Some("DLSS"));
        assert_eq!((app.quick.pop, app.quick.hot, app.s.get("upscaler")), (Some(Pop::More(More::Files)), Some("st_helixsr"), "xess quality"));
        // With it, its two networks: the one not here leads to its row too, and is taken once it is.
        for has_k in [false, true] {
            let f = app.quick.files.get_mut().as_mut().map(|f| std::rc::Rc::get_mut(f).unwrap()).unwrap();
            (f.helix, f.helix_k) = (Some("helixsr.dll".into()), has_k.then(|| "k.dll".into()));
            app.open_pop(Pop::One("upscaler"), Rect::NOTHING);
            if app.s.get("upscaler") != "dlss quality" {
                see(&mut app, Some("DLSS"));
            }
            see(&mut app, Some("Preset K"));
            let want = if has_k { (Some(Pop::One("upscaler")), None, "k") } else { (Some(Pop::More(More::Files)), Some("st_presetk"), "e") };
            assert_eq!((app.quick.pop, app.quick.hot, app.s.get("dlss_model")), want);
        }
        // FSR's versions the same way; the full one on a card it is for alone.
        let was = app.s.get("fsr_version").to_owned();
        for here in [false, true] {
            let f = app.quick.files.get_mut().as_mut().map(|f| std::rc::Rc::get_mut(f).unwrap()).unwrap();
            (f.helix_fsr, f.helix_fsr_full) = (here.then(|| "helixsr-fsr".into()), None);
            app.close_pop();
            app.open_pop(Pop::One("upscaler"), Rect::NOTHING);
            app.s.set("upscaler", "xess quality");
            see(&mut app, Some("FSR"));
            assert!(has(&see(&mut app, None), "FSR version"));
            see(&mut app, Some("4.1 Lite"));
            let want = if here { (Some(Pop::One("upscaler")), None, "helix") } else { (Some(Pop::More(More::Files)), Some("st_helixfsr"), was.as_str()) };
            assert_eq!((app.quick.pop, app.quick.hot, app.s.get("fsr_version")), want);
        }
        assert!(!has(&see(&mut app, None), "4.1 Full"));
        app.hw = Some(Hardware { gpu: "AMD Radeon RX 5700 XT".into(), vram_gb: 8., screen_w: 1920, screen_h: 1080, ram_gb: 16., cpu_name: None, card_asked: true, card_refused: false, refused: Vec::new(), too_old: None, driver: None });
        for here in [false, true] {
            let f = app.quick.files.get_mut().as_mut().map(|f| std::rc::Rc::get_mut(f).unwrap()).unwrap();
            f.helix_fsr_full = here.then(|| "helixsr-fsr-full".into());
            app.close_pop();
            app.open_pop(Pop::One("upscaler"), Rect::NOTHING);
            see(&mut app, Some("4.1 Full"));
            let want = if here { (Some(Pop::One("upscaler")), None, "helix-full") } else { (Some(Pop::More(More::Files)), Some("st_helixfsr"), "helix") };
            assert_eq!((app.quick.pop, app.quick.hot, app.s.get("fsr_version")), want);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// With Vulkan chosen FSR's frame generation is a switch, MVFG has its rates, and the backend is
    /// marked as a beta where it is chosen.
    #[test]
    fn vulkan_offers_fsrs_frame_generation_and_is_marked_as_a_beta() {
        let (mut app, ctx, dir) = app("fg-vulkan");
        app.has_rtx = false;
        for (key, value) in [("graphics_api", "vulkan"), ("upscaler", "fsr quality"), ("frame_generation", "off")] {
            app.s.set(key, value);
        }
        app.display_files_for_test().fsr_vk = true;
        assert!(app.held("frame_generation").is_none());
        let mut time = 1.;
        let mut see = |app: &mut App, pop: Pop| {
            app.open_pop(pop, Rect::NOTHING);
            for _ in 0..4 {
                time += 0.2;
                frame(app, &ctx, time, vec![]);
            }
            time += 0.1;
            frame(app, &ctx, time, vec![]).into_iter().filter(|(_, r)| r.left() > SIDE).collect::<Vec<_>>()
        };
        let there = see(&mut app, Pop::One("frame_generation"));
        for words in ["Off", "FSR 2\u{d7}", "MVFG", "XeSS"] {
            assert!(there.iter().any(|(t, _)| t == words), "{words}: {there:?}");
        }
        assert!(!there.iter().any(|(t, _)| t == "DLSS" || t == "1.1\u{d7}" || t == app.t("get_it")), "{there:?}");
        let at = there.iter().rev().find(|(t, _)| t == "MVFG").unwrap().1.center();
        click(&mut app, &ctx, 10., at);
        assert_eq!(app.quick.fg_open, Some(true));
        assert_eq!(app.s.get("frame_generation"), "off", "unfolding leaves the choice alone");
        let at = there.iter().rev().find(|(t, _)| t == "FSR 2\u{d7}").unwrap().1.center();
        click(&mut app, &ctx, 11., at);
        assert_eq!(app.s.get("frame_generation"), "fsr 2x");
        time = 12.;
        let mut see = |app: &mut App, pop: Pop| {
            app.open_pop(pop, Rect::NOTHING);
            for _ in 0..4 {
                time += 0.2;
                frame(app, &ctx, time, vec![]);
            }
            frame(app, &ctx, time + 0.1, vec![])
        };
        let there = see(&mut app, Pop::One("graphics_api"));
        let beta = there.iter().rev().find(|(t, _)| t == "BETA").expect("the mark").1;
        let name = there.iter().rev().find(|(t, _)| t == "Vulkan").expect("the choice").1;
        assert!(beta.width() < name.width() && beta.center().y < name.center().y && beta.left() >= name.right() - 1., "{beta:?} {name:?}");
        app.s.set("upscaler", "game taa");
        assert!(app.held("frame_generation").is_some(), "it needs an upscaler there too");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Frame generation has its rates beside each name and MVFG's controls under its own; what is not here leads to its files.
    #[test]
    fn the_frame_generations_have_their_rates_beside_them() {
        let (mut app, ctx, dir) = app("fg-tree");
        app.has_rtx = false;
        app.s.set("upscaler", "fsr quality");
        app.s.set("frame_generation", "off");
        app.display_files();
        let set = |app: &mut App, xess: bool| {
            let f = app.quick.files.get_mut().as_mut().map(|f| std::rc::Rc::get_mut(f).unwrap()).unwrap();
            (f.fsr, f.xess_fg, f.helix_fg) = (true, xess, false);
            f.checked = std::time::Instant::now() + std::time::Duration::from_secs(600);
        };
        set(&mut app, false);
        app.open_pop(Pop::One("frame_generation"), Rect::NOTHING);
        let mut time = 1.;
        let mut see = |app: &mut App, press: Option<&str>| {
            for _ in 0..3 {
                time += 0.2;
                frame(app, &ctx, time, vec![]);
            }
            if let Some(words) = press {
                time += 0.1;
                let there = frame(app, &ctx, time, vec![]);
                let at = there.iter().rev().find(|(t, r)| t == words && r.left() > SIDE && r.top() < 800.).unwrap_or_else(|| panic!("{words}: {there:?}")).1.center();
                click(app, &ctx, time + 0.1, at);
                time += 0.5;
            }
            time += 0.1;
            frame(app, &ctx, time, vec![]).into_iter().filter(|(_, r)| r.left() > SIDE).map(|(t, _)| t).collect::<Vec<_>>()
        };
        let has = |there: &[String], words: &str| there.iter().any(|t| t == words);
        // Nothing generates: all folded, and no DLSS on a card that cannot run it.
        let there = see(&mut app, None);
        for words in ["Off", "FSR 2\u{d7}", "MVFG", "XeSS", "HelixSR 2\u{d7} (experimental)"] {
            assert!(has(&there, words), "{words}: {there:?}");
        }
        assert!(!has(&there, "DLSS") && !has(&there, "1.1\u{d7}"), "{there:?}");
        assert_eq!(there.iter().filter(|t| *t == app.t("get_it")).count(), 2, "{there:?}");
        // With one rate it is a switch.
        // (No upscaler runs in this folder: once it is on, its name says what it runs as.)
        for (words, want) in [("FSR 2\u{d7}", "fsr 2x"), ("FSR 2\u{d7} (here: Off)", "off")] {
            see(&mut app, Some(words));
            assert_eq!((app.s.get("frame_generation"), app.quick.pop), (want, Some(Pop::One("frame_generation"))));
        }
        // With more they are buttons beside its name: nothing is unfolded for them.
        app.hw = Some(crate::pccheck::samples::with(|r| r.hw.gpu = "AMD Radeon RX 5700 XT".into()).read.hw);
        app.choices_cache.borrow_mut().clear();
        assert!(has(&see(&mut app, None), "FSR"));
        for (words, want) in [("Auto 60", "fsr auto 60"), ("2\u{d7}", "fsr 2x")] {
            see(&mut app, Some(words));
            assert_eq!((app.s.get("frame_generation"), app.quick.pop), (want, Some(Pop::One("frame_generation"))));
        }
        // MVFG's own controls unfold, which set it, and the menu stays for the next.
        let there = see(&mut app, Some("MVFG"));
        assert!(has(&there, "Auto 40") && has(&there, "1.1\u{d7}") && has(&there, "4\u{d7}"), "{there:?}");
        assert_eq!(app.s.get("frame_generation"), "fsr 2x", "looked at, not changed");
        see(&mut app, Some("Auto 40"));
        assert_eq!((app.s.get("frame_generation"), app.quick.pop), ("mvfg auto 40", Some(Pop::One("frame_generation"))));
        app.s.set("frame_generation", "mvfg 3x");
        // With its files XeSS leads nowhere any more.
        set(&mut app, true);
        assert_eq!(see(&mut app, None).iter().filter(|t| *t == app.t("get_it")).count(), 1);
        set(&mut app, false);
        // What is not here leads to its row.
        for (words, row) in [("XeSS", "st_xess"), ("HelixSR 2\u{d7} (experimental)", "st_helixsr")] {
            app.close_pop();
            app.open_pop(Pop::One("frame_generation"), Rect::NOTHING);
            see(&mut app, Some(words));
            assert_eq!((app.quick.pop, app.quick.hot, app.s.get("frame_generation")), (Some(Pop::More(More::Files)), Some(row), "mvfg 3x"));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A pinned switch is flipped at the switch; its name opens it, with the way off the panel.
    #[test]
    fn a_pinned_switch_can_be_taken_off_from_its_name() {
        let (mut app, ctx, dir) = app("pinned-switch");
        app.s.set("pins", "skip_intro");
        frame(&mut app, &ctx, 1., vec![]);
        let there = frame(&mut app, &ctx, 1.1, vec![]);
        let name = there.iter().find(|(t, _)| t == app.entry_name("skip_intro")).unwrap().1.center();
        let mut time = 2.;
        let mut press = |app: &mut App, at: Pos2, button| {
            for pressed in [None, Some(true), Some(false), None, None] {
                time += 0.1;
                frame(app, &ctx, time, vec![pressed.map_or(egui::Event::PointerMoved(at), |pressed| egui::Event::PointerButton { pos: at, button, pressed, modifiers: Default::default() })]);
            }
            time += 1.;
            frame(app, &ctx, time, vec![])
        };
        let was = app.s.on("skip_intro");
        press(&mut app, pos2(SIDE - 36., name.y), egui::PointerButton::Primary);
        assert_eq!((app.s.on("skip_intro"), app.quick.pop), (!was, None), "the switch flips it");
        press(&mut app, name, egui::PointerButton::Secondary);
        assert_eq!((app.s.on("skip_intro"), app.quick.pop), (!was, Some(Pop::One("skip_intro"))));
        app.close_pop();
        let there = press(&mut app, name, egui::PointerButton::Primary);
        assert_eq!((app.s.on("skip_intro"), app.quick.pop), (!was, Some(Pop::One("skip_intro"))), "its name opens it");
        let off = there.iter().find(|(t, _)| t == app.pin_words(true)).unwrap().1.center();
        press(&mut app, off, egui::PointerButton::Primary);
        assert!(app.pins().is_empty() && app.s.on("skip_intro") != was);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A pin held and moved: the others make room as it goes, it stays where it is let go, and Escape puts it back.
    #[test]
    fn a_pin_is_dragged_to_another_place() {
        let (mut app, ctx, dir) = app("pin-drag");
        app.s.set("pins", "resolution upscaler console frame_rate");
        frame(&mut app, &ctx, 1., vec![]);
        let there = frame(&mut app, &ctx, 1.1, vec![]);
        let y = |app: &App, id| there.iter().find(|(t, _)| t == app.entry_name(id)).unwrap().1.center().y;
        let (from, to) = (pos2(120., y(&app, "resolution")), pos2(120., y(&app, "console") + 4.));
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let mut time = 2.;
        let mut go = |app: &mut App, events| {
            time += 0.05;
            frame(app, &ctx, time, events)
        };
        for stop in [true, false] {
            go(&mut app, vec![egui::Event::PointerMoved(from)]);
            go(&mut app, vec![button(from, true)]);
            for k in 1..=8 {
                go(&mut app, vec![egui::Event::PointerMoved(from.lerp(to, k as f32 / 8.))]);
            }
            for _ in 0..20 {
                go(&mut app, vec![]);
            }
            assert_eq!(app.pins()[0], "resolution", "kept only once it is let go");
            assert!(app.quick.pin_drag.is_some() && app.quick.pop.is_none());
            assert_eq!((app.quick.pin_at["upscaler"], app.quick.pin_at["console"]), (0., 1.), "they made room");
            if stop {
                go(&mut app, key(egui::Key::Escape, NONE));
            }
            go(&mut app, vec![button(to, false)]);
            for _ in 0..20 {
                go(&mut app, vec![]);
            }
            let want = if stop { ["resolution", "upscaler", "console", "frame_rate"] } else { ["upscaler", "console", "resolution", "frame_rate"] };
            assert_eq!(app.pins(), want);
            assert!(app.quick.pin_drag.is_none() && app.quick.pop.is_none(), "no press");
            assert!(want.iter().enumerate().all(|(i, id)| app.quick.pin_at[id] == i as f32), "at rest");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// What has a value of its own can be pinned, and opens from there; what is not in use says so.
    #[test]
    fn the_caps_and_the_variables_can_be_pinned() {
        let (mut app, ctx, dir) = app("pin-more");
        let all = ["real_frame_cap", "render_size", "fg_rate", "extra"];
        app.s.set("pins", all.join(" "));
        app.s.set("extra", "LARP_X=1");
        assert_eq!(app.pins(), all);
        frame(&mut app, &ctx, 1., vec![]);
        let there = frame(&mut app, &ctx, 1.1, vec![]);
        assert!(there.iter().any(|(t, _)| t == "LARP_X=1"), "{there:?}");
        for (n, id) in all.into_iter().enumerate() {
            app.close_pop();
            app.open_pop(Pop::One(id), Rect::NOTHING);
            frame(&mut app, &ctx, 2. + n as f64, vec![]);
            let there = frame(&mut app, &ctx, 2.5 + n as f64, vec![]);
            let idle = there.iter().any(|(t, _)| t == "Not used right now");
            assert_eq!(idle, !app.applies(id), "{id}: {there:?}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn choices_open_from_a_row_and_from_a_pin() {
        let (mut app, ctx, dir) = app("choices");
        app.page = 2;
        app.s.set("window_mode", "borderless");
        frame(&mut app, &ctx, 1., vec![]);
        let there = frame(&mut app, &ctx, 1.1, vec![]);
        let row = there.iter().find(|(t, _)| t == app.entry_name("window_mode")).unwrap().1.center();
        click(&mut app, &ctx, 1.2, row);
        assert_eq!(app.quick.pop, Some(Pop::Choices("window_mode")));
        for i in 0..4 {
            frame(&mut app, &ctx, 1.5 + 0.1 * i as f64, vec![]);
        }
        let (from, shown) = (app.quick.anchor.unwrap(), egui::AreaState::load(&ctx, egui::Id::unique(("vista_pop", Pop::Choices("window_mode")))).unwrap().rect());
        assert!((shown.width() - from.width()).abs() < 4. && shown.top() >= from.bottom(), "{from:?} {shown:?}");
        frame(&mut app, &ctx, 2., key(egui::Key::ArrowDown, NONE));
        frame(&mut app, &ctx, 2.1, key(egui::Key::Enter, NONE));
        assert_eq!((app.quick.pop, app.s.get("window_mode")), (None, "fullscreen"));
        // From the side panel, on another page.
        app.page = 6;
        frame(&mut app, &ctx, 3., vec![]);
        let there = frame(&mut app, &ctx, 3.1, vec![]);
        let pin = there.iter().find(|(t, _)| t == "FPS limit").unwrap().1.center();
        click(&mut app, &ctx, 3.2, pin);
        assert_eq!(app.quick.pop, Some(Pop::One("frame_rate")));
        frame(&mut app, &ctx, 3.6, vec![]);
        // One choice after the other: the menu stays, with the mouse and with the keys.
        for (i, (words, value)) in [("60 FPS", "60"), ("30 FPS", "30")].into_iter().enumerate() {
            let t = 3.61 + 0.12 * i as f64;
            let there = frame(&mut app, &ctx, t, vec![]);
            let at = there.iter().find(|(s, r)| s == words && r.left() > SIDE && r.top() < 800.).unwrap_or_else(|| panic!("{words}: {there:?}")).1.center();
            click(&mut app, &ctx, t + 0.01, at);
            assert_eq!((app.quick.pop, app.s.get("frame_rate")), (Some(Pop::One("frame_rate")), value));
        }
        frame(&mut app, &ctx, 3.86, key(egui::Key::ArrowDown, NONE));
        frame(&mut app, &ctx, 3.87, key(egui::Key::Enter, NONE));
        assert_eq!(app.quick.pop, Some(Pop::One("frame_rate")));
        let there = frame(&mut app, &ctx, 3.9, vec![]);
        let off = there.iter().find(|(t, _)| t == "Take it off the panel").unwrap_or_else(|| panic!("{there:?}")).1;
        assert!(off.left() > SIDE);
        click(&mut app, &ctx, 4., off.center());
        assert_eq!((app.quick.pop, app.pins().contains(&"frame_rate")), (None, false));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_last_change_is_taken_back_for_a_while() {
        let (mut app, ctx, dir) = app("undo");
        // (Gone to: the page scrolls to it.)
        app.go_to("hide_on_play");
        for i in 0..20 {
            frame(&mut app, &ctx, 0.1 + i as f64 * 0.045, vec![]);
        }
        let was = app.s.clone();
        let there = frame(&mut app, &ctx, 1.1, vec![]);
        let at = there.iter().find(|(t, _)| t == "Hide launcher while game runs").unwrap_or_else(|| panic!("{there:?}")).1.center();
        click(&mut app, &ctx, 1.2, at);
        assert_ne!(app.s, was);
        // (Over the page's corner; what is new there is measured in its first picture.)
        frame(&mut app, &ctx, 2., vec![]);
        let there = frame(&mut app, &ctx, 2.05, vec![]);
        assert!(there.iter().any(|(t, _)| t == "Undo"), "{there:?}");
        // It takes its own place only: the page beside and above it keeps the pointer and the wheel.
        let undo = there.iter().find(|(t, _)| t == "Undo").unwrap().1;
        for at in [pos2(300., 300.), undo.center() - vec2(0., 80.), undo.center() - vec2(400., 0.)] {
            assert!(ctx.layer_id_at(at).is_none_or(|l| l.order != egui::Order::Middle), "{at:?}");
        }
        assert!(ctx.layer_id_at(undo.center()).is_some_and(|l| l.order == egui::Order::Middle));
        frame(&mut app, &ctx, 2.1, key(egui::Key::Z, egui::Modifiers::CTRL));
        assert_eq!(app.s, was);
        // A profile is one change; and later the offer is gone.
        app.watch_changes(was.clone(), 3.);
        assert!(app.quick.undo.is_none());
        app.set_profile(profiles::Id::High);
        app.watch_changes(was.clone(), 3.);
        assert_eq!(app.quick.undo.as_ref().unwrap().id, "profile");
        app.undo();
        assert_eq!(app.s, was);
        app.s.set("draw_scale", "60%");
        app.watch_changes(was, 4.);
        app.watch_changes(app.s.clone(), 4. + UNDO_FOR + 0.1);
        assert!(app.quick.undo.is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// From one card to another the page stays dimmed: it does not light up in between.
    #[test]
    fn the_page_stays_dimmed_from_one_card_to_the_next() {
        let (mut app, ctx, dir) = app("no-flash");
        app.page = 2;
        let mut time = 1.;
        for (n, pop) in [Pop::Search, Pop::Shortcuts, Pop::Search, Pop::Shortcuts].into_iter().enumerate() {
            app.quick.pop = Some(pop);
            for i in 0..10 {
                time += 0.03;
                frame(&mut app, &ctx, time, vec![]);
                assert!(n == 0 || app.quick.leaving.dim >= 0.99, "{n} {i}: {}", app.quick.leaving.dim);
            }
            assert!(app.quick.leaving.dim >= 0.99);
        }
        // Closed and opened again, it comes in over a moment as ever.
        app.close_pop();
        for _ in 0..10 {
            time += 0.05;
            frame(&mut app, &ctx, time, vec![]);
        }
        app.quick.pop = Some(Pop::Search);
        frame(&mut app, &ctx, time + 0.01, vec![]);
        // (At once with Windows' animations off.)
        assert!(app.quick.leaving.dim < 0.5 || !system::animations());
        std::fs::remove_dir_all(dir).unwrap();
    }
    /// A card put away is over within a moment, also one the page was not dimmed for, and one whose page is left.
    #[test]
    fn a_card_put_away_leaves_nothing_to_draw() {
        let (mut app, ctx, dir) = app("put-away");
        app.s.set("live_scenes", "off");
        for (n, (pop, other)) in [(Pop::Sky, false), (Pop::Sound, false), (Pop::State, false), (Pop::State, true)].into_iter().enumerate() {
            let t = 10. * n as f64;
            app.page = 0;
            app.open_pop(pop, area(20., 700., 200., 30.));
            for i in 0..8 {
                frame(&mut app, &ctx, t + 0.1 * i as f64, vec![]);
            }
            assert!(!app.quick.leaving.shapes.is_empty(), "{n}");
            if other {
                app.page = 2;
            } else {
                app.close_pop();
            }
            for i in 0..8 {
                frame(&mut app, &ctx, t + 1. + 0.1 * i as f64, vec![]);
            }
            assert!(app.quick.pop.is_none() && app.quick.leaving.shapes.is_empty() && app.quick.leaving.at.is_none(), "{n}");
            // The whole window is at rest: nothing in it asks for another picture soon.
            let mut soonest = std::time::Duration::ZERO;
            for i in 0..12 {
                let input = egui::RawInput { screen_rect: Some(area(0., 0., 1440., 900.)), time: Some(t + 3. + 0.4 * i as f64), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| app.shell(ui, &ctx));
                out.textures_delta.clear();
                soonest = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            }
            println!("{n}: {soonest:?}");
            assert!(soonest >= std::time::Duration::from_millis(500), "{n}: {soonest:?}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
    /// With another window in front a note waits for the player, and no picture is drawn for it; back here it has the
    /// time it had left.
    #[test]
    fn a_note_waits_for_the_player_without_drawing() {
        let (mut app, ctx, dir) = app("note-waits");
        let look = |app: &mut App, time: f64, focused: bool| {
            let input = egui::RawInput { screen_rect: Some(area(0., 0., 1440., 900.)), time: Some(time), focused, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.notices(ui.ctx(), area(300., 80., 1100., 700.)));
            out.textures_delta.clear();
            out.viewport_output[&egui::ViewportId::ROOT].repaint_delay
        };
        app.note("Saved.");
        for i in 0..10 {
            look(&mut app, 1. + 0.1 * i as f64, true);
        }
        let stays = app.quick.notes[0].stays();
        for i in 0..5 {
            look(&mut app, 2. + 0.1 * i as f64, false);
        }
        assert!(look(&mut app, 2.6, false) > std::time::Duration::from_secs(3600), "nothing to draw");
        // Hours later, after not one picture.
        look(&mut app, 9000., true);
        assert_eq!(app.quick.notes.len(), 1);
        assert!(look(&mut app, 9000.1, true) <= std::time::Duration::from_millis(250));
        look(&mut app, 9000. + stays, true);
        assert!(app.quick.notes.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
    /// The cross puts a note away with the pointer left on it, however fast the screen is, and though another note
    /// goes while the button is down; and the same said again is there once.
    #[test]
    fn a_note_goes_by_its_cross_and_is_never_there_twice() {
        for hz in [60., 144., 240.] {
            let (mut app, ctx, dir) = app(&format!("note-cross-{hz}"));
            let mut time = 1.;
            let mut look = |app: &mut App, events: Vec<egui::Event>| {
                time += 1. / hz;
                let input = egui::RawInput { screen_rect: Some(area(0., 0., 1440., 900.)), time: Some(time), focused: true, events, ..Default::default() };
                ctx.run_ui(input, |ui| app.notices(ui.ctx(), area(300., 80., 1100., 700.))).textures_delta.clear();
            };
            let full = || Note { text: "Your graphics memory was full".into(), line: "6.1 of 6.2 GB in use.".into(), mark: Some(Mark::Better), act: Some(("Use FSR".into(), NoteAct::Do(Then::Nothing))), ..Note::default() };
            app.note("Saved.");
            app.put_note(full());
            app.put_note(full());
            assert_eq!(app.quick.notes.len(), 2, "once");
            for _ in 0..(hz as usize) {
                look(&mut app, vec![]);
            }
            let id = app.quick.notes[1].id;
            let at = egui::AreaState::load(&ctx, egui::Id::unique(("vista_notice", id)).with(("spot_area", 2usize))).unwrap().rect().center();
            let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            look(&mut app, vec![egui::Event::PointerMoved(at)]);
            look(&mut app, vec![button(true)]);
            // The one before it goes meanwhile.
            app.quick.notes.remove(0);
            look(&mut app, vec![]);
            look(&mut app, vec![button(false)]);
            assert!(app.quick.notes[0].gone, "{hz} Hz: the press counts");
            for _ in 0..(hz * 0.4) as usize {
                look(&mut app, vec![]);
            }
            assert!(app.quick.notes.is_empty(), "{hz} Hz: gone with the pointer still there");
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
    /// Ctrl+Z takes back what was changed here, and nothing of what F10 or another window changed since.
    #[test]
    fn a_change_from_elsewhere_is_not_taken_back_with_ones_own() {
        let (mut app, _, dir) = app("elsewhere");
        let was = app.s.clone();
        app.keep().unwrap();
        app.s.set("draw_scale", "60%");
        app.watch_changes(was.clone(), 1.);
        app.keep().unwrap();
        // Another window saves two choices of its own, one of them before this one looks.
        let elsewhere = |app: &mut App, key: &str, value: &str| {
            let mut other = app.on_disk.clone();
            other.set(key, value);
            other.save(&app.root.ini()).unwrap();
            app.keep().unwrap();
        };
        elsewhere(&mut app, "discord", "off");
        assert_eq!((app.s.get("draw_scale"), app.s.get("discord")), ("60%", "off"));
        app.watch_changes(app.s.clone(), 2.);
        app.undo();
        assert_eq!((app.s.get("draw_scale"), app.s.get("discord")), (was.get("draw_scale"), "off"));
        app.redo();
        assert_eq!((app.s.get("draw_scale"), app.s.get("discord")), ("60%", "off"));
        // Come in while a frame is drawn, it is no change made here.
        let (before, steps) = (app.s.clone(), app.quick.past.len());
        app.keep().unwrap();
        elsewhere(&mut app, "discord", "on");
        app.watch_changes(before, 3.);
        assert_eq!(app.quick.past.len(), steps);
        // Changed there too, it stays as it is there: there is nothing left to take back.
        elsewhere(&mut app, "draw_scale", "80%");
        app.undo();
        assert_eq!(app.s.get("draw_scale"), "80%");
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn the_worlds_options_from_elsewhere_are_taken_over_one_by_one() {
        let with = |text: &str| {
            let mut s = Settings::default();
            s.set("title_options", text);
            s
        };
        let mut to = with("a=1;b=1;c=1");
        carry_over(&mut to, &with("a=2;b=1;c=1"), &with("a=2;b=3;d=4"));
        assert_eq!(to.get("title_options"), "a=1;b=3;d=4");
    }
    /// Going back from a version of LumeGX and from one of the launcher: each keeps its own.
    #[test]
    fn a_version_gone_back_from_is_skipped_beside_the_others_channels() {
        let (mut app, _, dir) = app("skips");
        let of = |tag: &str, vista: bool, back: bool| {
            let mut r = crate::update::from_tag(tag).unwrap();
            (r.vista, r.restore) = (vista, back.then(PathBuf::new));
            r
        };
        app.root.version = "1.0.18".into();
        app.installed(&of("v1.0.17", false, true));
        app.installed(&of("v3.9.0", true, true));
        assert!(app.skipped(&of("v1.0.18", false, false)) && app.skipped(&of(&format!("v{}", crate::update::VISTA), true, false)));
        assert!(app.done(&of("v1.0.17", false, false)) && app.done(&of("v3.9.0", true, false)));
        // Of one channel only the last counts.
        app.skip_versions(&[of("v1.0.19", false, false)]);
        assert!(app.skipped(&of("v1.0.19", false, false)) && !app.skipped(&of("v1.0.18", false, false)) && app.skipped(&of(&format!("v{}", crate::update::VISTA), true, false)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_consoles_change_taken_back_leaves_nothing_of_it() {
        let (mut app, _, dir) = app("console");
        let was = app.s.clone();
        app.set_choice("console", profiles::PS5_PRO);
        app.watch_changes(was.clone(), 1.);
        app.undo();
        assert_eq!(app.s, was);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_profile_looked_at_changes_nothing_until_applied() {
        let (mut app, ctx, dir) = app("profile");
        frame(&mut app, &ctx, 1., vec![]);
        let was = app.s.clone();
        for (i, label) in ["Profile", "High Quality", "Apply High Quality"].into_iter().enumerate() {
            let there = frame(&mut app, &ctx, 1.1 + i as f64, vec![]);
            let at = there.iter().find(|(t, _)| t == label).unwrap_or_else(|| panic!("{label}: {there:?}")).1.center();
            assert_eq!(app.s, was, "{label}");
            click(&mut app, &ctx, 1.3 + i as f64, at);
        }
        assert_eq!(app.preset_in_use(), Some(profiles::Id::High));
        assert!(app.quick.undo.is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_pin_more_takes_none_away_and_pins_have_no_keys_of_their_own() {
        let (mut app, ctx, dir) = app("pins");
        assert_eq!(app.pins().len(), PINS);
        app.pin("draw_scale");
        assert_eq!((app.pins().len(), app.pins().last()), (PINS + 1, Some(&"draw_scale")));
        assert!(app.pins().contains(&"frame_rate"), "none made way");
        app.pin("draw_scale");
        assert_eq!(app.pins().len(), PINS);
        app.s.set("pins", "nonsense draw_scale saves");
        assert_eq!(app.pins(), ["draw_scale"], "only what can be pinned");
        // A pin has no key of its own; the pages keep theirs.
        app.page = 5;
        let both = egui::Modifiers { alt: true, shift: true, ..NONE };
        frame(&mut app, &ctx, 1., key(egui::Key::Num1, both));
        frame(&mut app, &ctx, 1.1, vec![]);
        assert_eq!(app.page, 5);
        app.page = 6;
        frame(&mut app, &ctx, 1.3, key(egui::Key::Num4, egui::Modifiers::ALT));
        assert_eq!((app.page, app.quick.pop), (5, None));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Whatever "Find a setting" lists of the pages Game and Tools is on its page, or in the popout named.
    #[test]
    fn what_is_found_is_where_it_leads() {
        let (mut app, ctx, dir) = app("leads");
        let mut time = 1.;
        for e in finder::ALL.iter().filter(|e| matches!(e.page, 0 | 5) && e.group != Group::Bar && e.id != "profile") {
            if !app.applies(e.id) {
                continue;
            }
            app.go_to(e.id);
            for _ in 0..4 {
                time += 0.1;
                frame(&mut app, &ctx, time, vec![]);
            }
            match e.more {
                Some(more) => assert!(app.quick.pop == Some(Pop::More(more)), "{}: {:?}", e.id, app.quick.pop),
                None => assert!(app.quick.flash.as_ref().is_some_and(|(id, since)| *id == e.id && since.get().is_some()), "{} is not on its page", e.id),
            }
            time += 3.;
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
    /// What HelixSR's networks bring is read in their row, before the button; and a question asked from a menu leaves
    /// that menu open beside it.
    #[test]
    fn a_menu_says_what_a_download_is_and_stays_open_under_a_question() {
        let (mut app, ctx, dir) = app("menu_question");
        app.has_rtx = false;
        let f = app.display_files_for_test();
        (f.helix, f.helix_fg, f.helix_k) = (Some("helixsr.dll".into()), true, None);
        app.open_pop(Pop::More(More::Files), area(0., 700., 290., 46.));
        for i in 0..4 {
            frame(&mut app, &ctx, 1. + 0.2 * f64::from(i), vec![]);
        }
        for lang in Lang::ALL {
            app.lang = lang;
            let k = app.game_files().into_iter().find(|f| f.key == "st_presetk").unwrap();
            let says = app.before_it_is_got(&k);
            assert!(says.contains("NVID") && says.contains("340") && !says.contains(['?', '\u{ff1f}', '\u{61f}', '\n']), "{lang:?}: {says}");
        }
        app.lang = Lang::En;
        let k = app.game_files().into_iter().find(|f| f.key == "st_presetk").unwrap();
        assert!(app.before_it_is_got(&k).ends_with("What is built is for this PC only: do not share it."));
        // Asked from a row of it.
        (app.quick.in_pop, app.quick.pressed_in) = (true, Some(area(330., 300., 500., 60.)));
        app.ask("Go on?", Kind::Question, Then::Nothing);
        app.quick.in_pop = false;
        let mut there = vec![];
        for i in 0..5 {
            let input = egui::RawInput { time: Some(2. + 0.2 * f64::from(i)), screen_rect: Some(area(0., 0., 1440., 900.)), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                app.shell(ui, &ctx);
                let _ = app.show_dialog(&ctx);
            });
            out.textures_delta.clear();
            there = out.shapes.into_iter().filter_map(|s| match s.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.visual_bounding_rect())),
                _ => None,
            }).collect::<Vec<_>>();
        }
        let menu = app.quick.pop_rect.unwrap();
        let asked = there.iter().find(|(t, _)| t == "Go on?").unwrap_or_else(|| panic!("{there:?}")).1;
        assert!(app.quick.pop == Some(Pop::More(More::Files)) && !menu.intersects(asked), "{menu:?} {asked:?}");
        // A question from elsewhere takes the menu's place, as before.
        app.dialogs.clear();
        app.ask("Go on?", Kind::Question, Then::Nothing);
        frame(&mut app, &ctx, 3.2, vec![]);
        assert_eq!(app.quick.pop, None);
        std::fs::remove_dir_all(dir).unwrap();
    }
    /// What is being fetched is told in its own row, and stopped there; the others wait.
    #[test]
    fn a_download_is_stopped_from_its_row() {
        let _alone = deps::ALONE.lock().unwrap_or_else(|e| e.into_inner());
        deps::begin();
        let (mut app, ctx, dir) = app("fetch-stop");
        app.has_rtx = false;
        let f = app.display_files_for_test();
        (f.helix, f.helix_fg, f.helix_k, f.fsr) = (Some("helixsr.dll".into()), true, None, true);
        let (tx, rx) = channel();
        app.task = Some(Task { work: Work::Deps(vec![deps::Set::PresetK]), progress: Arc::new(Mutex::new("HelixSR: 12 / 281 MB".into())), done: rx });
        app.open_pop(Pop::More(More::Files), area(0., 700., 290., 46.));
        let mut there = vec![];
        for i in 0..5 {
            there = frame(&mut app, &ctx, 1. + 0.2 * f64::from(i), vec![]);
        }
        assert!(there.iter().any(|(t, _)| t.contains("12 / 281 MB")), "{there:?}");
        let stops: Vec<_> = there.iter().filter(|(t, _)| t == "Cancel").collect();
        assert_eq!(stops.len(), 1, "{there:?}");
        click(&mut app, &ctx, 3., stops[0].1.center());
        assert!(deps::cancelled() && app.dialogs.is_empty());
        drop(tx);
        deps::begin();
        std::fs::remove_dir_all(dir).unwrap();
    }
    /// A question is headed by itself, and stands beside its row without covering it.
    #[test]
    fn a_question_has_a_heading_and_leaves_its_row_in_sight() {
        for lang in Lang::ALL {
            for key in ["m_reset", "m_clear"] {
                let (head, rest) = question(text(lang, key));
                // (Greek asks with what looks like a semicolon, Arabic with its own mark.)
                assert!(head.ends_with(['?', '\u{ff1f}', ';', '\u{61f}']) && rest.split("\n\n").count() == 2, "{lang:?} {key}");
            }
        }
        assert_eq!(question("One line."), ("One line.", String::new()));
        let room = area(320., 80., 1120., 760.);
        for row in [area(345., 360., 530., 60.), area(900., 780., 530., 60.), area(345., 90., 1080., 60.)] {
            let at = Rect::from_min_size(beside(room, row, vec2(530., 210.)).unwrap(), vec2(530., 210.));
            assert!(!at.intersects(row) && room.expand(8.).contains_rect(at), "{row:?} {at:?}");
        }
    }

    /// The editors of Controls open from their rows. Escape closes one, but not while a key is asked for:
    /// it can be that key.
    #[test]
    fn an_editor_opens_from_its_row_and_keeps_escape_while_it_asks_for_a_key() {
        let (mut app, ctx, dir) = app("editors");
        app.page = 3;
        frame(&mut app, &ctx, 1., vec![]);
        // Both editors share the same egui clock. Start the second after closing the first.
        for (start, row, pop, inside) in [
            (1.0, "Buttons, sticks and triggers", Pop::Pad, "Swaps with the button that has it now."),
            (2.0, "Change keys", Pop::Keys, "Find by pressing"),
        ] {
            let there = frame(&mut app, &ctx, start + 0.1, vec![]);
            let at = there.iter().find(|(t, _)| t == row).unwrap_or_else(|| panic!("{row}: {there:?}")).1.center();
            click(&mut app, &ctx, start + 0.2, at);
            assert_eq!(app.quick.pop, Some(pop));
            for i in 0..4 {
                frame(&mut app, &ctx, start + 0.4 + 0.1 * f64::from(i), vec![]);
            }
            let there = frame(&mut app, &ctx, start + 0.9, vec![]);
            assert!(there.iter().any(|(t, _)| t == inside), "{there:?}");
            if pop == Pop::Pad {
                frame(&mut app, &ctx, start + 1.0, key(egui::Key::Escape, NONE));
                assert_eq!(app.quick.pop, None);
            }
        }
        app.deck.ask_for_a_key();
        frame(&mut app, &ctx, 3., key(egui::Key::Escape, NONE));
        assert_eq!(app.quick.pop, Some(Pop::Keys), "asked for a key: Escape is that key");
        app.deck.leave_editor();
        frame(&mut app, &ctx, 3.1, key(egui::Key::Escape, NONE));
        assert_eq!(app.quick.pop, None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Tab changes a result where it stands: a switch turns, a setting's choices unfold, and the arrows
    /// and Enter take one of them; Escape folds them, and then closes the search.
    #[test]
    fn a_result_is_changed_without_leaving_the_search() {
        let (mut app, ctx, dir) = app("change-here");
        app.begin_search("simple lighting");
        frame(&mut app, &ctx, 1., vec![]);
        frame(&mut app, &ctx, 1.1, vec![]);
        let was = app.s.on("simple_light");
        frame(&mut app, &ctx, 1.2, key(egui::Key::Tab, NONE));
        assert_eq!((app.s.on("simple_light"), app.quick.pop), (!was, Some(Pop::Search)));
        app.s.set("window_mode", "borderless");
        app.begin_search("window mode");
        frame(&mut app, &ctx, 2., vec![]);
        frame(&mut app, &ctx, 2.1, key(egui::Key::Tab, NONE));
        assert_eq!(app.quick.unfolded, Some("window_mode"));
        frame(&mut app, &ctx, 2.2, vec![]);
        frame(&mut app, &ctx, 2.3, key(egui::Key::ArrowDown, NONE));
        frame(&mut app, &ctx, 2.4, key(egui::Key::Enter, NONE));
        assert_eq!((app.s.get("window_mode"), app.quick.pop, app.quick.unfolded), ("fullscreen", Some(Pop::Search), None));
        frame(&mut app, &ctx, 2.5, vec![]);
        frame(&mut app, &ctx, 2.6, key(egui::Key::Tab, NONE));
        frame(&mut app, &ctx, 2.7, key(egui::Key::Escape, NONE));
        assert_eq!((app.quick.pop, app.quick.unfolded), (Some(Pop::Search), None));
        frame(&mut app, &ctx, 2.8, key(egui::Key::Escape, NONE));
        assert_eq!(app.quick.pop, None);
        // Achievements and Community are tabs of their own, and named so.
        for (typed, tab) in [("trophies", "Achievements"), ("steam library", "Achievements"), ("github forks", "Community")] {
            app.page = 6;
            app.begin_search(typed);
            frame(&mut app, &ctx, 3., vec![]);
            let there = frame(&mut app, &ctx, 3.1, vec![]);
            assert!(there.iter().any(|(t, r)| t == tab && r.top() > TOP), "{typed}: {there:?}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The update panel: "Not now" closes it, and the rest of the ways are in the Update center.
    #[test]
    fn the_update_panel_waits_or_leads_to_the_update_center() {
        let (mut app, ctx, dir) = app("update-panel");
        let mut new = update::from_tag("v9.9.9").unwrap();
        new.body = "- Water reflects the sky again.".into();
        app.check = Check::New(new);
        for (i, (press, page)) in [("Not now", 6), ("All update options", 0)].into_iter().enumerate() {
            app.page = 6;
            app.open_pop(Pop::Update, area(900., 850., 100., 30.));
            let at = 1. + i as f64;
            for n in 0..4 {
                frame(&mut app, &ctx, at + 0.05 * f64::from(n), vec![]);
            }
            let there = frame(&mut app, &ctx, at + 0.25, vec![]);
            for words in ["LumeGX 9.9.9", "Update", "It is checked, then installed over this folder. Your saves, settings and cache stay."] {
                assert!(there.iter().any(|(t, _)| t == words), "{words}: {there:?}");
            }
            assert!(there.iter().any(|(t, _)| t.starts_with("You have ")));
            let to = there.iter().find(|(t, _)| t == press).unwrap().1.center();
            click(&mut app, &ctx, at + 0.3, to);
            assert_eq!((app.quick.pop, app.page), (None, page), "{press}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Every popout is drawn whole in every language, inside the window.
    #[test]
    fn what_opens_stays_between_the_bars() {
        let (mut app, ctx, dir) = app("between");
        let mut time = 1.;
        for lang in Lang::ALL {
            app.lang = lang;
            for pop in [Pop::Choices("upscaler"), Pop::One("resolution"), Pop::One("exposure"), Pop::Language, Pop::PcCheck, Pop::Choices("console"), Pop::More(More::Stutter), Pop::More(More::Fine), Pop::More(More::Files), Pop::More(More::Testers), Pop::More(More::Back), Pop::Sound, Pop::State, Pop::Presets, Pop::Shortcuts, Pop::Pad, Pop::Keys, Pop::Trophy, Pop::Steam, Pop::Update] {
                app.close_pop();
                app.open_pop(pop, area(900., 300., 100., 40.));
                for _ in 0..4 {
                    time += 0.1;
                    frame(&mut app, &ctx, time, vec![]);
                }
                let r = egui::AreaState::load(&ctx, egui::Id::unique(("vista_pop", pop))).unwrap().rect();
                assert!(r.top() >= TOP && r.bottom() <= 900. - bar_height(900.) && r.left() >= SIDE && r.right() <= 1440., "{lang:?} {pop:?} {r:?}");
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
