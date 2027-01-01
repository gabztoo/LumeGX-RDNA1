//! The launcher's own window to choose the game's folder: the drives and the usual places at the
//! left, the folders at the right, and the ones that hold the game marked. The disks are read on
//! threads of their own, so that a slow or sleeping one never holds the window.
use super::*;
use std::path::Path;

/// A folder of the list, and what it holds of the game.
#[derive(Clone, Debug)]
struct Entry {
    name: String,
    path: PathBuf,
    game: GameExe,
}

/// What a folder holds, as its thread read it.
struct Look {
    folders: Vec<Entry>,
    /// The game in the folder itself.
    here: GameExe,
}

#[derive(Default)]
struct Places {
    drives: Vec<Entry>,
    usual: Vec<Entry>,
}

/// A row of the tree: a folder, how deep it lies, and whether what is in it shows under it.
struct Node {
    entry: Entry,
    depth: usize,
    open: bool,
    /// Being read.
    rx: Option<Receiver<Result<Look, String>>>,

    /// Nothing in it to show; `says` where that is because it could not be read.
    leaf: bool,
    says: Option<String>,
    /// When it came into the list, in the window's seconds: it fades in.
    born: f64,
}
impl Node {
    fn new(entry: Entry, depth: usize, now: f64) -> Self {
        Node { entry, depth, open: false, rx: None, leaf: false, says: None, born: now }
    }
}

/// The height of a row, and from one to the next.
const ROW: f32 = 34.;
const STEP: f32 = ROW + 2.;
/// How much further in a folder lies than the one it is in.
const INDENT: f32 = 18.;

/// What the player did in this frame.
enum Act {
    Go(PathBuf),
    /// To the drives.
    Top,
    /// By the keyboard: picked, and brought into sight.
    Pick(usize),
    /// By a click: picked, and opened or shut.
    Press(usize),
    Open(usize),
    Shut(usize),
    Choose(PathBuf),
    Windows,
    Close,
}

pub(super) struct Browser {
    /// The folder shown; None: the drives.
    at: Option<PathBuf>,
    /// The path as it stands in its field.
    typed: String,
    /// The game in that folder itself; why it could not be read; its reading.
    here: GameExe,
    failed: Option<String>,
    look_rx: Option<Receiver<Result<Look, String>>>,
    rows: Vec<Node>,
    places: Places,
    places_rx: Option<Receiver<Places>>,
    picked: Option<PathBuf>,
    /// The folder come out of: picked in the one above it.
    left: Option<PathBuf>,
    /// The picked row is brought into sight (the keyboard moved it).
    follow: bool,
    /// The folder just opened: what is in it is brought into sight.
    reveal: Option<PathBuf>,
    /// Where the list is gliding to, and how far it was scrolled and how tall it was last.
    glide: Option<f32>,
    view: (f32, f32),
    now: f64,
    /// When it opened, and when it began to close, in the window's seconds.
    opened: Option<f64>,
    leaving: Option<f64>,
}

/// Reads `dir` on a thread of its own.
fn reading(dir: &Path) -> Receiver<Result<Look, String>> {
    let (tx, rx) = channel();
    let dir = dir.to_owned();
    std::thread::spawn(move || {
        let _ = tx.send(read(&dir));
    });
    rx
}

/// The folders in `dir` by name, without hidden and system ones, each looked into for the game.
fn read(dir: &Path) -> Result<Look, String> {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN: u32 = 2;
    const SYSTEM: u32 = 4;
    let mut folders = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten() {
        let Ok(own) = entry.metadata() else { continue };
        if own.file_attributes() & (HIDDEN | SYSTEM) != 0 {
            continue;
        }
        let path = entry.path();
        // A link to a folder is one too.
        if own.is_dir() || (own.is_symlink() && path.is_dir()) {
            let game = paths::game_exe(&path.display().to_string());
            folders.push(Entry { name: entry.file_name().to_string_lossy().into_owned(), path, game });
        }
    }
    folders.sort_by_cached_key(|e| e.name.to_lowercase());
    Ok(Look { folders, here: paths::game_exe(&dir.display().to_string()) })
}

fn places() -> Places {
    let named = |path: PathBuf| {
        let name = paths::shown_name(&path).unwrap_or_else(|| path.display().to_string());
        Entry { name, path, game: GameExe::Missing }
    };
    Places { drives: paths::drives().into_iter().map(named).collect(), usual: paths::usual_folders().into_iter().map(named).collect() }
}

impl Browser {
    /// Opens on `start`, on the nearest folder above it that is there, or on the drives.
    fn new(start: &str) -> Self {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(places());
        });
        let mut b = Browser {
            at: None,
            typed: String::new(),
            here: GameExe::Missing,
            failed: None,
            look_rx: None,
            rows: Vec::new(),
            places: Places::default(),
            places_rx: Some(rx),
            picked: None,
            left: None,
            follow: false,
            reveal: None,
            glide: None,
            view: (0., 0.),
            now: 0.,
            opened: None,
            leaving: None,
        };
        let start = Path::new(start.trim());
        if let Some(dir) = start.ancestors().find(|p| !p.as_os_str().is_empty() && p.is_absolute() && p.is_dir()) {
            b.go(dir.to_owned());
        }
        b
    }

    fn clear(&mut self) {
        self.rows.clear();
        (self.here, self.failed, self.picked, self.reveal, self.glide) = (GameExe::Missing, None, None, None, None);
        // Another folder's list begins at its top.
        self.view.0 = 0.;
    }

    /// Rows of the list before the folders: the way back.
    fn lead(&self) -> usize {
        usize::from(self.at.is_some())
    }

    fn go(&mut self, dir: PathBuf) {
        self.left = self.at.take().filter(|at| at.parent() == Some(&dir));
        let dir = PathBuf::from(paths::tidy_dir(&dir.display().to_string()));
        self.typed = dir.display().to_string();
        self.clear();
        // A folder still being read for an earlier press is let go of with its channel.
        self.look_rx = Some(reading(&dir));
        self.at = Some(dir);
    }

    /// The drives.
    fn top(&mut self) {
        let left = self.at.take().filter(|at| at.parent().is_none());
        self.clear();
        self.typed.clear();
        (self.at, self.look_rx) = (None, None);
        self.rows = self.places.drives.iter().map(|e| Node::new(e.clone(), 0, self.now)).collect();
        (self.follow, self.picked) = (left.is_some(), left);
    }

    fn up(&self) -> Act {
        self.at.as_deref().and_then(Path::parent).map_or(Act::Top, |p| Act::Go(p.to_owned()))
    }

    fn hear(&mut self) {
        if let Some(Ok(places)) = self.places_rx.as_ref().map(Receiver::try_recv) {
            (self.places, self.places_rx) = (places, None);
            if self.at.is_none() {
                self.top();
            }
        }
        if let Some(Ok(look)) = self.look_rx.as_ref().map(Receiver::try_recv) {
            self.look_rx = None;
            match look {
                Ok(look) => {
                    self.here = look.here;
                    // The one that holds the game is ready to be taken.
                    self.picked = look.folders.iter().find(|e| e.game == GameExe::Ok).map(|e| e.path.clone()).or_else(|| self.left.take());
                    self.follow = self.picked.is_some();
                    self.rows = look.folders.into_iter().map(|e| Node::new(e, 0, self.now)).collect();
                }
                Err(e) => self.failed = Some(e),
            }
        }
        // The folders opened in the list: what is in them goes in under them.
        let mut i = 0;
        while i < self.rows.len() {
            if let Some(Ok(look)) = self.rows[i].rx.as_ref().map(Receiver::try_recv) {
                let node = &mut self.rows[i];
                node.rx = None;
                match look {
                    Ok(look) => {
                        let depth = node.depth + 1;
                        node.open = !look.folders.is_empty();
                        node.leaf = look.folders.is_empty();
                        if node.open && self.picked.as_ref() == Some(&node.entry.path) {
                            self.reveal = self.picked.clone();
                        }
                        let now = self.now;
                        self.rows.splice(i + 1..i + 1, look.folders.into_iter().map(|e| Node::new(e, depth, now)));
                    }
                    Err(e) => (node.open, node.leaf, node.says) = (false, true, Some(e)),
                }
            }
            i += 1;
        }
    }

    fn row_of(&self, path: &Path) -> Option<usize> {
        self.rows.iter().position(|n| n.entry.path == path)
    }
    fn picked_row(&self) -> Option<usize> {
        self.picked.as_deref().and_then(|p| self.row_of(p))
    }
    /// The rows under `i`: its folders, and what is open in them.
    fn under(&self, i: usize) -> std::ops::Range<usize> {
        let depth = self.rows[i].depth;
        let n = self.rows[i + 1..].iter().take_while(|n| n.depth > depth).count();
        i + 1..i + 1 + n
    }

    fn open(&mut self, i: usize) {
        let node = &mut self.rows[i];
        if !node.open && !node.leaf && node.rx.is_none() {
            node.open = true;
            node.rx = Some(reading(&node.entry.path));
        }
    }

    fn shut(&mut self, i: usize) {
        let under = self.under(i);
        // What was picked in there goes out of sight: the folder itself is picked.
        if self.rows[under.clone()].iter().any(|n| Some(&n.entry.path) == self.picked.as_ref()) {
            self.picked = Some(self.rows[i].entry.path.clone());
        }
        self.rows.drain(under);
        let node = &mut self.rows[i];
        (node.open, node.rx) = (false, None);
        (self.reveal, self.glide) = (None, None);
    }

    /// A click: the folder is picked and stays so, and opens to show what is in it. One more on
    /// the same folder shuts it.
    fn press(&mut self, i: usize) {
        let path = self.rows[i].entry.path.clone();
        if self.picked.as_ref() == Some(&path) && self.rows[i].open {
            self.shut(i);
        } else {
            self.picked = Some(path.clone());
            if self.rows[i].open {
                self.reveal = Some(path);
            }
            self.open(i);
        }
    }

    /// The folder "Use this folder" takes: the picked one, or the one shown.
    fn target(&self) -> Option<(PathBuf, GameExe)> {
        if let Some(i) = self.picked_row() {
            let e = &self.rows[i].entry;
            return Some((e.path.clone(), e.game));
        }
        self.at.clone().map(|at| (at, self.here))
    }

    /// Enter, or two clicks: into a folder, or the folder itself where the game is in it.
    fn enter(&self, i: usize) -> Act {
        let e = &self.rows[i].entry;
        if e.game == GameExe::Missing { Act::Go(e.path.clone()) } else { Act::Choose(e.path.clone()) }
    }

    fn keys(&self, ctx: &egui::Context) -> Option<Act> {
        use egui::{Key, Modifiers};
        let n = self.rows.len();
        let on = self.picked_row();
        ctx.input_mut(|i| {
            let mut key = |k| i.consume_key(Modifiers::NONE, k);
            if n > 0 && key(Key::ArrowDown) {
                return Some(Act::Pick(on.map_or(0, |p| (p + 1).min(n - 1))));
            }
            if n > 0 && key(Key::ArrowUp) {
                return Some(Act::Pick(on.map_or(n - 1, |p| p.saturating_sub(1))));
            }
            if let Some(p) = on {
                if key(Key::ArrowRight) {
                    return Some(Act::Open(p));
                }
                if key(Key::ArrowLeft) {
                    // Shut, or else to the folder it is in.
                    let depth = self.rows[p].depth;
                    return if self.rows[p].open { Some(Act::Shut(p)) } else { self.rows[..p].iter().rposition(|n| n.depth < depth).map(Act::Pick) };
                }
            }
            if key(Key::Backspace) && self.at.is_some() {
                return Some(self.up());
            }
            if key(Key::Enter) {
                return match on {
                    Some(p) => Some(self.enter(p)),
                    None => self.target().filter(|t| t.1 != GameExe::Missing).map(|t| Act::Choose(t.0)),
                };
            }
            None
        })
    }

    /// Where the list is to be scrolled to in this frame, if it is moved.
    fn scroll_to(&mut self, ctx: &egui::Context) -> Option<f32> {
        let (offset, height) = self.view;
        if height <= 0. {
            // Not drawn yet: how much is in sight is known from the next frame on.
            ctx.request_repaint();
            return None;
        }
        if std::mem::take(&mut self.follow)
            && let Some(i) = self.picked_row()
        {
            // As little as brings the row into sight, with a row beside it.
            let i = i + self.lead();
            let (top, bottom) = (i as f32 * STEP - STEP, (i + 2) as f32 * STEP);
            self.glide = Some(offset.clamp((bottom - height).min(top), top.max(bottom - height)));
        }
        if let Some(i) = self.reveal.take().and_then(|p| self.row_of(&p)) {
            // What was opened comes into sight, but never so far that its folder leaves it.
            let lead = self.lead();
            let bottom = (self.under(i).end + lead) as f32 * STEP + 8.;
            self.glide = (bottom > offset + height).then(|| (bottom - height).min((i + lead) as f32 * STEP));
        }
        // The player's own scrolling goes first.
        if ctx.input(|i| i.smooth_scroll_delta().y != 0. || i.pointer.any_down()) {
            self.glide = None;
        }
        let to = self.glide?.clamp(0., ((self.rows.len() + self.lead()) as f32 * STEP - height).max(0.));
        let dt = ctx.input(|i| i.stable_dt).min(0.1);
        let next = offset + (to - offset) * (1. - (-16. * dt).exp());
        if (to - next).abs() < 0.5 {
            self.glide = None;
            return Some(to);
        }
        ctx.request_repaint();
        Some(next)
    }
}

/// A row of the lists: its icon, its name, and a mark at its end. `tree`: a folder of the tree, how
/// far its arrow is turned down (none where there is nothing to open), and how deep it lies.
struct Row<'a> {
    glyph: &'a str,
    name: &'a str,
    on: bool,
    mark: Option<&'a str>,
    /// In place of a mark, in a low voice: why a folder could not be read.
    says: Option<&'a str>,
    tree: Option<(Option<f32>, usize)>,
    opacity: f32,
}
impl<'a> Row<'a> {
    fn new(glyph: &'a str, name: &'a str, on: bool) -> Self {
        Row { glyph, name, on, mark: None, says: None, tree: None, opacity: 1. }
    }

    fn show(self, ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug) -> egui::Response {
        let r = slot(ui, ROW);
        let res = ui.interact(r, ui.scope_id().with(id), Sense::click());
        let mut p = ui.painter().clone();
        p.multiply_opacity(self.opacity);
        p.rect_filled(r, 8., Color32::from_white_alpha((18. * ease_hover(&res)) as u8));
        if self.on {
            p.rect_filled(r, 8., c::CORAL().gamma_multiply(0.2));
            p.rect_stroke(r, 8., Stroke::new(1., c::CORAL().gamma_multiply(0.75)), StrokeKind::Inside);
        }
        let cy = r.center().y;
        let mut left = r.left();
        if let Some((arrow, depth)) = self.tree {
            // A line down from each folder it lies in.
            for i in 0..depth {
                p.vline(r.left() + 16. + i as f32 * INDENT, r.top() - 2.0..=r.bottom(), Stroke::new(1., c::CARD_LINE()));
            }
            left += depth as f32 * INDENT + 14.;
            if let Some(turn) = arrow {
                let at = pos2(left + 2., cy);
                let turned = |x: f32, y: f32| at + egui::emath::Rot2::from_angle(turn * std::f32::consts::FRAC_PI_2) * vec2(x, y);
                p.add(egui::Shape::line(vec![turned(-2., -4.), turned(2., 0.), turned(-2., 4.)], Stroke::new(1.5, c::SUB())));
            }
        }
        let game = self.mark.is_some();
        center(&p, pos2(left + 19., cy), self.glyph, icon(12.), if game { c::GOOD() } else if self.on { c::CORAL() } else { c::SUB() });
        let mut end = r.right() - 10.;
        // A long text ends in dots.
        let cut = |s: &str, font: FontId, tone: Color32, wide: f32| {
            let mut job = egui::text::LayoutJob::single_section(s.to_owned(), egui::TextFormat::simple(font, tone));
            job.wrap = egui::text::TextWrapping::truncate_at_width(wide.max(20.));
            p.layout_job(job)
        };
        if let Some(mark) = self.mark {
            let font = face("semibold", 12.);
            let wide = p.layout_no_wrap(mark.to_owned(), font.clone(), c::GOOD()).size().x;
            let chip = area(end - wide - 18., cy - 11., wide + 18., 22.);
            p.rect_filled(chip, 11., c::GOOD().gamma_multiply(0.14));
            center(&p, chip.center(), mark, font, c::GOOD());
            end = chip.left() - 10.;
        } else if let Some(says) = self.says {
            let text = cut(says, desc(), c::DIM(), r.width() * 0.45);
            end -= text.size().x;
            p.galley(pos2(end, cy - text.size().y / 2.), text, c::DIM());
            end -= 10.;
        }
        let text = cut(self.name, body(), if self.on || game { c::INK() } else { c::TEXT() }, end - left - 38.);
        p.galley(pos2(left + 38., cy - text.size().y / 2.), text, c::TEXT());
        res
    }
}

impl App {
    pub(super) fn open_browser(&mut self) {
        if self.browser.is_none() && self.folder_rx.is_none() {
            self.browser = Some(Browser::new(self.s.get("game_dir")));
        }
    }

    /// The folder window, where it is open.
    pub(super) fn show_browser(&mut self, ctx: &egui::Context) {
        const FADE: f64 = 0.18;
        let Some(mut b) = self.browser.take() else { return };
        let now = ctx.input(|i| i.time);
        b.now = now;
        b.hear();
        let opened = *b.opened.get_or_insert(now);
        let k = match b.leaving {
            Some(at) => 1. - ((now - at) / FADE).clamp(0., 1.),
            None => ((now - opened) / FADE).clamp(0., 1.),
        } as f32;
        if b.leaving.is_some() && k <= 0. {
            return;
        }
        let k = 1. - (1. - k).powi(3);
        if k < 1. {
            ctx.request_repaint();
        }
        if b.look_rx.is_some() || b.places_rx.is_some() || b.rows.iter().any(|n| n.rx.is_some()) {
            ctx.request_repaint_after(std::time::Duration::from_millis(30));
        }
        let room = window_rect(ctx).size() - vec2(80., 60.);
        let size = vec2(room.x.min(800.), room.y.min(540.));
        let id = egui::Id::unique("folder_browser");
        let _look = page_look();
        let frame = pop_frame().inner_margin(egui::Margin::same(20));
        veil_under(ctx, Color32::from_black_alpha((90. * k) as u8));
        let mut shown = egui::Modal::new(id)
            .area(egui::Modal::default_area(id).anchor(Align2::CENTER_CENTER, vec2(0., 12. * (1. - k))))
            .frame(frame)
            .backdrop_color(Color32::TRANSPARENT)
            .show(ctx, |ui| {
                page_words(ui, k);
                self.browser_body(ui, &mut b, size - vec2(40., 40.))
            });
        let mut act = shown.inner.take();
        if b.leaving.is_none() {
            // Escape; a click beside the window does not close it.
            if act.is_none() && shown.should_close() && !shown.backdrop_response.clicked() {
                act = Some(Act::Close);
            }
            match act {
                Some(Act::Go(dir)) => b.go(dir),
                Some(Act::Top) => b.top(),
                Some(Act::Pick(i)) => (b.picked, b.follow) = (Some(b.rows[i].entry.path.clone()), true),
                Some(Act::Press(i)) => b.press(i),
                Some(Act::Open(i)) => b.open(i),
                Some(Act::Shut(i)) => b.shut(i),
                Some(Act::Choose(dir)) => {
                    self.s.set("game_dir", paths::tidy_dir(&dir.display().to_string()));
                    b.leaving = Some(now);
                }
                Some(Act::Windows) => {
                    self.pick_in_windows();
                    b.leaving = Some(now);
                }
                Some(Act::Close) => b.leaving = Some(now),
                None => {}
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        self.browser = Some(b);
    }

    fn browser_body(&self, ui: &mut egui::Ui, b: &mut Browser, size: egui::Vec2) -> Option<Act> {
        let mut act = None;
        let whole = ui.allocate_exact_size(size, Sense::hover()).0;
        let p = ui.painter().clone();

        // Its name, and the cross.
        let cross = area(whole.right() - 30., whole.top() - 2., 30., 30.);
        fit(&p, area(whole.left(), whole.top(), cross.left() - whole.left() - 10., 26.), Align2::LEFT_CENTER, self.tr("Elige la carpeta del juego", "Escolha a pasta do jogo", "Choose the game folder"), face("semibold", 17.), c::INK());
        let close = hit(ui, cross, "folders_close").on_hover_text(self.tr("Cancelar", "Cancelar", "Cancel"));
        center(&p, cross.center(), "\u{e8bb}", icon(10.), c::SUB().lerp_to_gamma(c::INK(), ease_hover(&close)));
        if close.clicked() {
            act = Some(Act::Close);
        }

        // One up, and the path.
        let bar = area(whole.left(), whole.top() + 40., whole.width(), 38.);
        let up = area(bar.left(), bar.top(), 38., 38.);
        let can_up = b.at.is_some();
        let upped = quiet_button(ui, up, "folders_up", "", c::TEXT(), false, can_up);
        center(&p, up.center(), "\u{e70e}", icon(11.), if can_up { c::TEXT() } else { c::DIM().gamma_multiply(0.5) });
        if can_up && upped.clicked() {
            act = Some(b.up());
        }
        let field = Rect::from_min_max(pos2(up.right() + 8., bar.top()), bar.max);
        let inner = ui.scope_builder(egui::UiBuilder::new().max_rect(field), |ui| field_box(ui, field.size())).inner;
        let path = ui.put(
            inner,
            egui::TextEdit::singleline(&mut b.typed)
                .id(egui::Id::unique("folders_path"))
                .frame(egui::Frame::NONE)
                .align(Align2::LEFT_CENTER)
                .font(body())
                .hint_text(self.tr("Este equipo", "Este computador", "This PC"))
                .desired_width(field.width() - 24.),
        );
        if path.has_focus() {
            p.rect_stroke(field, 9., Stroke::new(1.4, c::FOCUS()), StrokeKind::Inside);
        }
        if path.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            // That Enter is the path's: it takes no folder as well.
            ui.ctx().input_mut(take_enter);
            // As Explorer copies it, in quotes; and the game's own file stands for its folder.
            let typed = Path::new(b.typed.trim().trim_matches('"'));
            let dir = if typed.is_file() { typed.parent().unwrap_or(typed) } else { typed };
            act = Some(if dir.as_os_str().is_empty() { Act::Top } else { Act::Go(dir.to_owned()) });
        } else if !path.has_focus() && act.is_none() && b.leaving.is_none() {
            act = b.keys(ui.ctx());
        }

        let foot = area(whole.left(), whole.bottom() - 38., whole.width(), 38.);
        let middle = Rect::from_min_max(pos2(whole.left(), bar.bottom() + 12.), pos2(whole.right(), foot.top() - 14.));
        let side = Rect::from_min_size(middle.min, vec2(190., middle.height()));
        let list = Rect::from_min_max(pos2(side.right() + 12., middle.top()), middle.max);
        p.add(glass(&p, list));

        // The drives and the usual places.
        ui.scope_builder(egui::UiBuilder::new().max_rect(side), |ui| {
            egui::ScrollArea::vertical().id_salt("folders_places").auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.;
                if Row::new("\u{e7f4}", self.tr("Este equipo", "Este computador", "This PC"), b.at.is_none()).show(ui, "folders_top").clicked() {
                    act = Some(Act::Top);
                }
                // (The drives are what "This PC" lists beside this: not here a second time.)
                for (kind, glyph, all) in [("usual", "\u{e8b7}", &b.places.usual)] {
                    for (i, e) in all.iter().enumerate() {
                        if Row::new(glyph, &e.name, b.at.as_deref() == Some(e.path.as_path())).show(ui, (kind, i)).clicked() {
                            act = Some(Act::Go(e.path.clone()));
                        }
                    }
                }
            });
        });

        // The folders, under the way back to the one they are in.
        let empty = if b.look_rx.is_some() || (b.at.is_none() && b.places_rx.is_some()) {
            Some("…".to_owned())
        } else if let Some(e) = &b.failed {
            Some(e.clone())
        } else {
            b.rows.is_empty().then(|| self.tr("No hay carpetas aquí", "Não há pastas aqui", "No folders in here").to_owned())
        };
        if let Some(says) = empty {
            let text = p.layout(says, body(), c::DIM(), list.width() - 40.);
            p.galley(list.center() - text.size() / 2., text, c::DIM());
        }
        let mark = self.tr("El juego está aquí", "O jogo está aqui", "The game is here");
        let back = b.at.as_deref().map(|at| at.parent().map_or_else(|| self.tr("Este equipo", "Este computador", "This PC").to_owned(), |p| p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned())));
        ui.scope_builder(egui::UiBuilder::new().max_rect(list.shrink(6.)), |ui| {
            ui.set_clip_rect(list.shrink(4.).intersect(ui.clip_rect()));
            ui.spacing_mut().item_spacing.y = STEP - ROW;
            let mut scroll = egui::ScrollArea::vertical().id_salt(("folders", &b.at)).auto_shrink([false, false]);
            if let Some(to) = b.scroll_to(ui.ctx()) {
                scroll = scroll.vertical_scroll_offset(to);
            }
            let lead = b.lead();
            let done = scroll.show_rows(ui, ROW, lead + b.rows.len(), |ui, seen| {
                for i in seen {
                    if i < lead {
                        let to = back.as_deref().unwrap_or_default();
                        let row = Row { says: Some(to), ..Row::new("\u{e70e}", "..", false) };
                        if row.show(ui, "folders_back").clicked() {
                            act = Some(b.up());
                        }
                        continue;
                    }
                    let i = i - lead;
                    let n = &b.rows[i];
                    let e = &n.entry;
                    let turn = ui.ctx().animate_bool_with_time(egui::Id::unique(("folders_arrow", &e.path)), n.open, 0.15);
                    let fade = ((b.now - n.born) / 0.18).clamp(0., 1.) as f32;
                    if fade < 1. {
                        ui.ctx().request_repaint();
                    }
                    let res = Row {
                        mark: (e.game != GameExe::Missing).then_some(mark),
                        says: n.says.as_deref(),
                        tree: Some(((!n.leaf).then_some(turn), n.depth)),
                        opacity: fade,
                        ..Row::new(if b.at.is_none() && n.depth == 0 { "\u{eda2}" } else { "\u{e8b7}" }, &e.name, b.picked.as_ref() == Some(&e.path))
                    }
                    .show(ui, ("folder", &e.path));
                    if res.double_clicked() {
                        act = Some(b.enter(i));
                    } else if res.clicked() {
                        act = Some(Act::Press(i));
                    }
                }
            });
            b.view = (done.state.clamped_offset().y, done.inner_rect.height());
        });

        // What the folder to be taken holds, and the buttons.
        let target = b.target();
        let ready = target.as_ref().is_some_and(|t| t.1 != GameExe::Missing);
        let (yes, no) = (self.tr("Usar esta carpeta", "Usar esta pasta", "Use this folder"), self.tr("Cancelar", "Cancelar", "Cancel"));
        let wide = [button_wide(&p, yes).max(130.), button_wide(&p, no).max(90.)];
        let use_it = area(foot.right() - wide[0], foot.top() + 2., wide[0], 34.);
        let cancel = area(use_it.left() - 8. - wide[1], use_it.top(), wide[1], 34.);
        if main_button(ui, use_it, "folders_use", yes, ready).clicked() {
            act = target.clone().map(|t| Act::Choose(t.0));
        }
        if quiet_button(ui, cancel, "folders_cancel", no, c::TEXT(), false, true).clicked() {
            act = Some(Act::Close);
        }
        let left = cancel.left();
        // The other way to choose, at the far end from the answers.
        let other = self.tr("Abrir la ventana de Windows", "Abrir a janela do Windows", "Use Windows' own window");
        let other_wide = p.layout_no_wrap(other.to_owned(), desc(), c::SUB()).size().x;
        ui.scope_builder(egui::UiBuilder::new().max_rect(foot).layout(Layout::left_to_right(Align::Center)), |ui| {
            if ui.link(RichText::new(other).font(desc()).color(c::SUB())).clicked() {
                act = Some(Act::Windows);
            }
        });
        let (says, tone) = match target.map(|t| t.1) {
            Some(GameExe::Ok) => (self.tr("El juego está aquí", "O jogo está aqui", "The game is here").to_owned(), c::GOOD()),
            Some(GameExe::Cloud) => (self.t("game_cloud").to_owned(), c::GOLD()),
            Some(GameExe::Empty(n)) => (fmt(self.t("game_empty"), &[&paths::format_bytes(n)]), c::GOLD()),
            Some(GameExe::Missing) if b.look_rx.is_none() => (self.tr("El juego no está en esta carpeta", "O jogo não está nesta pasta", "The game is not in this folder").to_owned(), c::SUB()),
            _ => return act,
        };
        // What the folder holds, right beside the button it decides.
        // (Clear of the other way's words, however long; smaller where it would take a third line.)
        let room = (left - foot.left() - (other_wide + 48.).max(230.)).max(110.);
        let mut text = p.layout(says.clone(), desc(), c::SUB(), room);
        if text.rows.len() > 2 {
            text = p.layout(says, FontId::new(12., FontFamily::Proportional), c::SUB(), room);
        }
        let x = left - 16. - text.size().x;
        p.circle_filled(pos2(x - 12., foot.center().y), 4., tone);
        p.galley(pos2(x, foot.center().y - text.size().y / 2.), text, c::SUB());
        act
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Browser {
        /// For the pictures: opens these folders, one in the other.
        pub(in crate::ui) fn show_open(&mut self, names: &[&str]) {
            wait(self);
            for name in names {
                let i = self.rows.iter().position(|n| n.entry.name == *name).unwrap();
                self.press(i);
                wait(self);
            }
        }
    }

    /// Drives and folders with the game in one of them, a file and a hidden folder beside.
    fn tree(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lumegx-folders-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for sub in ["Zeta", "alpha", "Game", "Hidden", "alpha/deeper"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        std::fs::write(dir.join("Game").join(paths::GAME_EXE), vec![0u8; 1 << 20]).unwrap();
        std::fs::write(dir.join("a file.txt"), b"x").unwrap();
        assert!(std::process::Command::new("attrib").arg("+h").arg(dir.join("Hidden")).status().unwrap().success());
        dir
    }

    fn wait(b: &mut Browser) {
        for _ in 0..500 {
            b.hear();
            if b.look_rx.is_none() && b.places_rx.is_none() && b.rows.iter().all(|n| n.rx.is_none()) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("not read in five seconds");
    }

    #[test]
    fn folders_are_listed_by_name_and_the_game_is_found() {
        let dir = tree("list");
        let look = read(&dir).unwrap();
        assert_eq!(look.folders.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["alpha", "Game", "Zeta"]);
        assert_eq!(look.folders.iter().filter(|e| e.game == GameExe::Ok).count(), 1);
        assert_eq!(look.here, GameExe::Missing);
        assert_eq!(read(&dir.join("Game")).unwrap().here, GameExe::Ok);
        assert!(read(&dir.join("not there")).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn it_opens_on_the_nearest_folder_that_is_there_and_goes_up_to_the_drives() {
        let dir = tree("start");
        let mut b = Browser::new(&dir.join("gone").join("too").display().to_string());
        wait(&mut b);
        assert_eq!(b.at.as_deref(), Some(dir.as_path()));
        // The one with the game is picked for the player.
        assert_eq!(b.target().unwrap(), (dir.join("Game"), GameExe::Ok));
        assert!(!b.places.drives.is_empty() && b.places.drives.iter().all(|d| d.path.is_absolute() && !d.name.is_empty()), "{:?}", b.places.drives);
        for _ in 0..40 {
            match b.up() {
                Act::Go(p) => b.go(p),
                Act::Top => b.top(),
                _ => unreachable!(),
            }
        }
        assert!(b.at.is_none() && b.target().is_none());
        assert!(Browser::new("").at.is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A click keeps the folder picked and shows what is in it under it; one more puts that away.
    #[test]
    fn a_picked_folder_opens_where_it_stands() {
        let dir = tree("tree");
        std::fs::create_dir_all(dir.join("alpha/deeper/deepest")).unwrap();
        let mut b = Browser::new(&dir.display().to_string());
        wait(&mut b);
        let names = |b: &Browser| b.rows.iter().map(|n| format!("{}{}", "-".repeat(n.depth), n.entry.name)).collect::<Vec<_>>();
        let at = |b: &Browser, name: &str| b.rows.iter().position(|n| n.entry.name == name).unwrap();
        for name in ["alpha", "deeper"] {
            let i = at(&b, name);
            b.press(i);
            wait(&mut b);
            assert_eq!(b.picked_row(), Some(i), "{name} stays picked");
        }
        assert_eq!(names(&b), ["alpha", "-deeper", "--deepest", "Game", "Zeta"]);
        // Another one: the first stays open. It holds nothing, so nothing shows.
        let i = at(&b, "Zeta");
        b.press(i);
        wait(&mut b);
        assert!(b.rows[i].leaf && !b.rows[i].open);
        assert_eq!((names(&b).len(), b.target().unwrap().0), (5, dir.join("Zeta")));
        // Shut with a folder in it picked: the folder itself is.
        b.picked = b.rows.iter().find(|n| n.entry.name == "deepest").map(|n| n.entry.path.clone());
        b.shut(0);
        assert_eq!((names(&b).len(), b.picked_row()), (3, Some(0)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The way back leaves the folder come out of picked, up to the drives.
    #[test]
    fn the_way_back_picks_the_folder_left() {
        let dir = tree("back");
        std::fs::remove_dir_all(dir.join("Game")).unwrap();
        let mut b = Browser::new(&dir.join("alpha").display().to_string());
        wait(&mut b);
        let Act::Go(up) = b.up() else { panic!() };
        b.go(up);
        wait(&mut b);
        assert_eq!((b.at.as_deref(), b.picked.clone()), (Some(dir.as_path()), Some(dir.join("alpha"))));
        let drive = dir.ancestors().last().unwrap().to_owned();
        b.go(drive.clone());
        wait(&mut b);
        b.top();
        assert_eq!(b.picked, Some(drive));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// From the warning along the bottom to the folder kept: the page, the light, then the window.
    #[test]
    fn the_warning_lights_the_box_and_then_opens_the_window() {
        let dir = tree("whole");
        let root = dir.join("launcher");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("bin").join("larp.exe"), b"x").unwrap();
        let mut app = App::new(Root::at(&root), Some("en".into()), Some(3));
        app.news.entered = true;
        app.news.last_try = feed::now();
        app.trophies.steam_look = Some(channel().1);
        app.s.set("game_dir", dir.display().to_string());
        assert_eq!(app.lacking(), Some(Lack::Folder(GameExe::Missing)));
        let ctx = egui::Context::default();
        fonts(&ctx);
        lumegx_hero::fonts::install_wordmark(&ctx);
        style(&ctx);
        let mut time = 0.;
        let mut frame = |app: &mut App, step: f64, events: Vec<egui::Event>| {
            time += step;
            let input = egui::RawInput { screen_rect: Some(area(0., 0., 900., 560.)), time: Some(time), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                app.poll(&ctx);
                app.shell(ui, &ctx);
                app.show_browser(&ctx);
            });
            out.textures_delta.clear();
            let text = |s: egui::epaint::ClippedShape| if let egui::Shape::Text(t) = s.shape { Some((t.galley.text().to_owned(), t.visual_bounding_rect())) } else { None };
            out.shapes.into_iter().filter_map(text).collect::<Vec<_>>()
        };
        let press = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let mut click = |app: &mut App, name: &str| {
            frame(app, 0.1, vec![]);
            let there = frame(app, 0.1, vec![]);
            let at = there.iter().rev().find(|(t, _)| t == name).unwrap_or_else(|| panic!("{name}: {there:?}")).1.center();
            frame(app, 0.1, vec![egui::Event::PointerMoved(at)]);
            frame(app, 0.02, vec![press(at, true)]);
            frame(app, 0.02, vec![press(at, false)]);
        };
        click(&mut app, "The game is not in this folder");
        assert_eq!(app.page, 0);
        frame(&mut app, 0.1, vec![]);
        assert!(app.beckon.is_some() && app.browser.is_none(), "the light first");
        frame(&mut app, 0.6, vec![]);
        frame(&mut app, 0.1, vec![]);
        assert!(app.browser.is_some(), "then the window");
        wait(app.browser.as_mut().unwrap());
        frame(&mut app, 0.3, vec![]);
        // The game's folder is picked already, and Enter takes it.
        let enter = |pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
        frame(&mut app, 0.1, vec![enter(true)]);
        assert_eq!(app.s.get("game_dir"), dir.join("Game").display().to_string());
        for _ in 0..8 {
            frame(&mut app, 0.2, vec![]);
        }
        assert!(app.browser.is_none() && app.beckon.is_none(), "the window closed and the light went out");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// From the list of what the first start needs to this window and back: the list is there again as it closes, unchanged
    /// after Cancel, and with a tick at the folder once the game is picked.
    #[test]
    fn the_list_of_the_first_start_is_back_when_the_window_closes() {
        let dir = tree("first-start");
        let root = dir.join("launcher");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("bin").join("larp.exe"), b"x").unwrap();
        let mut app = App::new(Root::at(&root), Some("en".into()), None);
        app.news.entered = true;
        app.news.last_try = feed::now();
        app.trophies.steam_look = Some(channel().1);
        app.s.set("game_dir", dir.display().to_string());
        app.has_rtx = false;
        app.page = 6;
        let ctx = egui::Context::default();
        fonts(&ctx);
        lumegx_hero::fonts::install_wordmark(&ctx);
        style(&ctx);
        app.offer_first();
        let mut time = 0.;
        let mut frame = |app: &mut App, step: f64, events: Vec<egui::Event>| {
            time += step;
            let input = egui::RawInput { screen_rect: Some(area(0., 0., 1160., 736.)), time: Some(time), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                app.poll(&ctx);
                app.shell(ui, &ctx);
                app.show_browser(&ctx);
            });
            out.textures_delta.clear();
            let text = |s: egui::epaint::ClippedShape| if let egui::Shape::Text(t) = s.shape { Some((t.galley.text().to_owned(), t.visual_bounding_rect())) } else { None };
            out.shapes.into_iter().filter_map(text).collect::<Vec<_>>()
        };
        let press = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let key = |key| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        for _ in 0..6 {
            frame(&mut app, 0.2, vec![]);
        }
        let done = |app: &App| app.quick.notes.iter().filter(|n| n.by_files).flat_map(|n| n.rows.iter().map(|r| !r.done.is_empty())).collect::<Vec<_>>();
        for (answer, found) in [(egui::Key::Escape, false), (egui::Key::Enter, true)] {
            assert!(app.told_by_files() && app.quick.notes[0].first[..2] == [First::Folder, First::Dlls]);
            let there = frame(&mut app, 0.1, vec![]);
            let at = there.iter().find(|(t, _)| t == "Choose folder").unwrap_or_else(|| panic!("{there:?}")).1.center();
            frame(&mut app, 0.1, vec![egui::Event::PointerMoved(at)]);
            frame(&mut app, 0.02, vec![press(at, true)]);
            frame(&mut app, 0.02, vec![press(at, false)]);
            assert!(app.browser.is_some() && !app.told_by_files(), "the window alone");
            wait(app.browser.as_mut().unwrap());
            frame(&mut app, 0.3, vec![]);
            frame(&mut app, 0.1, vec![key(answer)]);
            for _ in 0..8 {
                frame(&mut app, 0.2, vec![]);
            }
            assert!(app.browser.is_none() && app.told_by_files(), "the list again");
            assert_eq!(done(&app), [found, false, false, false]);
        }
        assert_eq!(app.s.get("game_dir"), dir.join("Game").display().to_string());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
