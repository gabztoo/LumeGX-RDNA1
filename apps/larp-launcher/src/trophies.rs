// The Achievements page: what the game unlocked here (crates/larp-achievements), and the game in
// the player's Steam library (steam.rs, steam_page.rs).

use crate::steam::{self, Steam};
use larp_achievements::{Achievement, LIST, Progress as Earned};

/// The page's number (8 was the Lab's, which leads to Community).
const TROPHIES: usize = 9;

/// The popup's places as the small screen has them: three across the top, three across the foot.
const PLACES: [&str; 6] = ["top-left", "top", "top-right", "bottom-left", "bottom", "bottom-right"];

/// The middle of the popup's plate on a screen `r`, as the game puts it (larp-gpu's
/// `popup_corner`), and the plate's size.
fn popup_plate(r: Rect, place: &str, size: &str) -> Rect {
    let k = r.height() / 1080.;
    let big = match size {
        "small" => 0.64,
        "large" => 1.0,
        _ => 0.77,
    };
    let (w, h) = (520. * k * big, 96. * k * big);
    let x = match place {
        "top-left" | "bottom-left" => r.left() + 48. * k,
        "top-right" | "bottom-right" => r.right() - 48. * k - w,
        _ => r.center().x - w / 2.,
    };
    let y = match place {
        "top" | "top-left" | "top-right" => r.top() + 110. * k,
        "bottom-left" => r.bottom() - 220. * k - h,
        _ => r.bottom() - 134. * k - h,
    };
    area(x, y, w, h)
}

/// A small screen of the game with the popup in its place; the place clicked, if one was.
fn popup_screen(ui: &egui::Ui, r: Rect, place: &str, size: &str) -> Option<usize> {
    let p = ui.painter().with_clip_rect(r);
    let k = r.height() / 1080.;
    // A screen that reads as one: dark, with a clear edge, and the popup bright on it.
    p.rect_filled(r, 0., Color32::from_rgb(16, 16, 18));
    let faint = Color32::from_white_alpha(110);
    p.rect_filled(Rect::from_min_max(r.min + vec2(32., 884.) * k, r.min + vec2(334., 1052.) * k), 2., faint);
    p.hline(r.left() + 680. * k..=r.left() + 1240. * k, r.top() + 40. * k, Stroke::new(1., faint));

    let mut asked = None;
    for (i, name) in PLACES.into_iter().enumerate() {
        let part = vec2(r.width() / 3., r.height() / 2.);
        let spot = Rect::from_min_size(r.min + vec2((i % 3) as f32 * part.x, (i / 3) as f32 * part.y), part);
        let res = hit(ui, spot, ("popup-spot", i));
        let h = ease_hover(&res);
        if name != place && h > 0. {
            let plate = popup_plate(r, name, size);
            p.rect_filled(plate, 1., Color32::from_white_alpha((46. * h) as u8));
            p.rect_stroke(plate, 1., Stroke::new(1., Color32::from_white_alpha((150. * h) as u8)), StrokeKind::Inside);
        }
        if res.clicked() {
            asked = Some(i);
        }
    }
    // It glides to a place newly chosen.
    let to = popup_plate(r, place, size);
    let glide = |name: &str, v: f32| p.ctx().animate_value_with_time(egui::Id::unique(("popup-plate", name)), v, 0.22);
    let (x, y, w, h) = (glide("x", to.left() - r.left()), glide("y", to.top() - r.top()), glide("w", to.width()), glide("h", to.height()));
    let plate = area(r.left() + x, r.top() + y, w, h);
    p.rect_filled(plate, 0., Color32::from_rgb(0x3A, 0x1C, 0x66));
    p.rect_stroke(plate, 0., Stroke::new(1., Color32::from_white_alpha(170)), StrokeKind::Outside);
    p.rect_filled(area(plate.left(), plate.top(), h, h), 0., Color32::from_rgb(0xF6, 0x48, 0xAC));
    p.hline(plate.left() + h..=plate.right(), plate.bottom() - 0.5, Stroke::new(1., c::CORAL()));
    p.hline(plate.left() + h * 1.4..=plate.left() + w * 0.72, plate.center().y, Stroke::new(1.5, Color32::from_white_alpha(220)));
    ui.painter().rect_stroke(r, 3., Stroke::new(1.5, c::haze(120)), StrokeKind::Outside);
    asked
}

/// Where the game stands in Steam.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum InSteam {
    #[default]
    Unknown,
    /// No Steam on this PC, or nobody has logged in to it.
    None,
    /// Not in the library.
    Out,
    /// In it; `page`: Steam is open so that the achievements show on the game's page.
    In { page: bool },
}

/// What the Steam buttons do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SteamWork {
    Add,
    Remove,
    /// Steam started so that the game's page has the achievements.
    Open,
}

/// How a Steam button's work went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SteamDone {
    Done,
    /// The store's pictures could not be fetched: the ones there stay.
    NoPictures,
    /// All of it was as it should be: Steam was left open.
    UpToDate,
}

/// How often the page looks at the achievements' file and at Steam: as often as Steam's page is seen to.
const TROPHIES_LOOK: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Default)]
struct Trophies {
    progress: Earned,
    /// The file read and its time, and when it was last looked at.
    read: Option<(PathBuf, std::time::SystemTime)>,
    looked: Option<std::time::Instant>,
    /// 0 every one, 1 those still locked, 2 the unlocked.
    filter: usize,
    /// Secret ones the player asked to see.
    told: std::collections::BTreeSet<u32>,
    /// The secret ones are listed, each still untold.
    secrets: bool,
    steam: InSteam,
    steam_look: Option<Receiver<InSteam>>,
    /// The process that fills the game's page has been started by this window.
    attended: bool,
    work: Option<(SteamWork, Receiver<Result<SteamDone, String>>)>,
    /// The window was asked to close during `work`: it closes when that is done.
    close_after: bool,
}

/// Starts this launcher again, with no window, to fill the game's page while Steam runs.
fn attend_steam() -> anyhow::Result<()> {
    std::process::Command::new(std::env::current_exe()?).arg("--steam-page").spawn()?;
    Ok(())
}

/// The game's own pictures for the library, from the store. None where they cannot be fetched: what
/// is there stays, and a game not there yet has Steam's plain tile with its name until a later
/// press of a Steam button fetches them.
fn steam_pictures(game_dir: &str) -> Vec<crate::steam_art::Picture> {
    use crate::steam_art as art;
    art::store_id(game_dir).and_then(|id| art::official(&id, &std::env::temp_dir()).ok()).unwrap_or_default()
}

fn do_steam(work: SteamWork, layer: Option<&paths::Layer>, game_dir: &str) -> anyhow::Result<SteamDone> {
    use anyhow::Context;
    let steam = Steam::find().context("Steam was not found, or nobody has logged in to it")?;
    let exe = std::env::current_exe()?;
    let was_open = steam::running();
    // Fetched while Steam is still open: it is closed for no longer than the writing takes.
    let there = steam.shortcut(&exe);
    let pictures = match (work, there) {
        (SteamWork::Add, _) => steam_pictures(game_dir),
        (SteamWork::Open, Some(id)) if !steam.pictured(id) => steam_pictures(game_dir),
        _ => Vec::new(),
    };
    let update = work == SteamWork::Add && there.is_some();
    let told = if update && pictures.is_empty() { SteamDone::NoPictures } else { SteamDone::Done };
    if update && !steam.would_change(&exe, &pictures)? {
        return Ok(if pictures.is_empty() { told } else { SteamDone::UpToDate });
    }
    // The question may have waited, and the pictures take a while.
    anyhow::ensure!(!paths::game_running(), "Close the game first");
    steam.close()?;
    let backups = layer.map(|l| l.home.join("steam-backup")).context("larp.exe not found");
    let done = match work {
        // Steam is closed now: a shortcut that is there is brought up to date with it.
        SteamWork::Open if there.is_none() => Ok(()),
        SteamWork::Open | SteamWork::Add => backups.and_then(|b| steam.add(&exe, &b, &pictures).map(|_| ())),
        SteamWork::Remove => backups.and_then(|b| steam.remove(&exe, &b)),
    };
    // Steam comes back as it was before, whatever became of the shortcut.
    if was_open || work == SteamWork::Open {
        let page = work != SteamWork::Remove && done.is_ok();
        steam.start(page)?;
        if page {
            attend_steam()?;
        }
    }
    done.map(|()| told)
}

impl App {
    /// Reads the achievements anew if the file changed, and looks at Steam, every two seconds
    /// while the page shows.
    fn look_at_trophies(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.trophies.steam_look
            && let Ok(found) = rx.try_recv()
        {
            self.trophies.steam = found;
            self.trophies.steam_look = None;
            // Steam is open for the page: whoever filled it may be gone, or be of an older version
            // or another folder. The one started here takes its place.
            if found == (InSteam::In { page: true }) && !std::mem::replace(&mut self.trophies.attended, true) {
                let _ = attend_steam();
            }
        }
        ctx.request_repaint_after(TROPHIES_LOOK);
        if self.trophies.looked.is_some_and(|t| t.elapsed() < TROPHIES_LOOK) {
            return;
        }
        self.trophies.looked = Some(std::time::Instant::now());
        match play::achievements_file(&self.s, self.root.layer.as_ref()) {
            Some(file) => {
                let time = std::fs::metadata(&file).and_then(|m| m.modified()).unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                if self.trophies.read.as_ref() != Some(&(file.clone(), time)) {
                    self.trophies.progress = Earned::load(&file);
                    self.trophies.read = Some((file, time));
                }
            }
            None => (self.trophies.progress, self.trophies.read) = (Earned::default(), None),
        }
        if self.trophies.steam_look.is_none() && self.trophies.work.is_none() {
            let (tx, rx) = channel();
            let wake = ctx.clone();
            std::thread::spawn(move || {
                let found = match (Steam::find(), std::env::current_exe()) {
                    (Some(s), Ok(exe)) => match s.shortcut(&exe) {
                        Some(_) => InSteam::In { page: crate::steam_page::open() },
                        None => InSteam::Out,
                    },
                    _ => InSteam::None,
                };
                let _ = tx.send(found);
                wake.request_repaint();
            });
            self.trophies.steam_look = Some(rx);
        }
    }

    /// Takes the end of a Steam button's work.
    fn poll_steam(&mut self, ctx: &egui::Context) {
        let Some((work, rx)) = &self.trophies.work else { return };
        let Ok(done) = rx.try_recv() else { return };
        let work = *work;
        self.trophies.work = None;
        self.trophies.looked = None;
        // The window was asked to close meanwhile; an error is shown first.
        if std::mem::take(&mut self.trophies.close_after) && done.is_ok() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        match (work, done) {
            (work, Err(e)) => {
                let text = fmt(self.tr("Steam no aceptó el cambio.\n\n{0}", "A Steam não aceitou a mudança.\n\n{0}", "Steam didn't take the change.\n\n{0}"), &[&e]);
                self.say_with(&text, Kind::Error, self.tr("Intentar de nuevo", "Tentar de novo", "Try again"), Then::Steam(work));
            }
            (_, Ok(SteamDone::NoPictures)) => {
                let text = self.tr(
                    "No se pudieron obtener imágenes nuevas de Steam. Las anteriores se quedan.",
                    "Não deu para obter imagens novas da Steam. As antigas ficam.",
                    "Couldn't get new Steam pictures. The old ones stay.",
                );
                self.say(text, Kind::Warning);
            }
            (_, Ok(SteamDone::UpToDate)) => {
                let text = self.tr("Steam está al día.", "A Steam está atualizada.", "Steam is up to date.");
                self.say(text, Kind::Info);
            }
            (SteamWork::Add, Ok(SteamDone::Done)) if !steam::running() => {
                let text = self.tr(
                    "Añadido a Steam\n\n¿Abrir Steam ahora, con los logros en su página?",
                    "Adicionado à Steam\n\nAbrir a Steam agora, com as conquistas na página dele?",
                    "Added to Steam\n\nOpen Steam now, with the achievements on its page?",
                );
                self.ask(text, Kind::Question, Then::Steam(SteamWork::Open));
            }
            _ => {}
        }
    }

    /// The window does not close while an update moves files, nor while Steam is closed for one of its buttons:
    /// the thread that opens it again would end with the window. It closes after that by itself.
    fn hold_close(&mut self, ctx: &egui::Context) {
        let steam = self.trophies.work.is_some();
        let installing = matches!(self.task.as_ref().map(|t| &t.work), Some(Work::Deps(_)));
        if self.leaving || !(steam || installing || self.updating()) || !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        if steam && !std::mem::replace(&mut self.trophies.close_after, true) {
            self.say(self.steam_busy(), Kind::Info);
        }
        // An update that moves files already ends in a moment, and opens the launcher again.
        let updating = self.updating() && !crate::recovery::moving();
        if (installing || updating) && !steam && !self.dialogs.iter().any(|d| matches!(d.yes, Then::CloseAnyway)) {
            let text = if updating { self.tr(
                "¿Cancelar la actualización?\n\nSi cierras ahora se detiene. No cambia nada.",
                "Cancelar a atualização?\n\nFechar agora interrompe. Nada muda.",
                "Cancel the update?\n\nClosing now stops it. Nothing changes.",
            ) } else { self.tr(
                "Hay una instalación en curso. Si cierras ahora se cancela y habrá que empezar de nuevo.\n\n¿Cerrar de todos modos?",
                "Há uma instalação em andamento. Se fechar agora, ela é cancelada e terá de recomeçar.\n\nFechar mesmo assim?",
                "An install is under way. Closing now cancels it, and it has to start again.\n\nClose anyway?",
            ) };
            self.ask(text, Kind::Warning, Then::CloseAnyway);
        }
    }

    fn steam_busy(&self) -> &'static str {
        self.tr(
            "Steam se está cerrando y abriendo de nuevo. Espera a que termine: puede tardar un minuto.",
            "A Steam está fechando e abrindo de novo. Espere terminar: pode levar um minuto.",
            "Steam is closing and opening again. Wait for it to finish: it can take a minute.",
        )
    }

    /// A Steam button: asked about first where Steam has to close for it.
    fn ask_steam(&mut self, work: SteamWork) {
        if self.trophies.work.is_some() {
            return;
        }
        if paths::game_running() {
            self.say(self.t("m_close_game"), Kind::Warning);
            return;
        }
        if !steam::running() {
            self.start_steam(work);
            return;
        }
        if steam::game_running() {
            self.say(self.steam_game(), Kind::Warning);
            return;
        }
        let why = match work {
            SteamWork::Open => self.tr(
                "Para mostrar los logros en la página del juego, Steam tiene que cerrarse y abrirse de nuevo desde aquí.",
                "Para mostrar as conquistas na página do jogo, a Steam precisa fechar e abrir de novo por aqui.",
                "To show the achievements on the game's page, Steam has to close and open again from here.",
            ),
            SteamWork::Add => self.tr(
                "Steam guarda sus accesos al cerrarse, así que tiene que cerrarse para este cambio. Después se abre de nuevo, con los logros en la página del juego: para eso deja abierto, hasta que cierres Steam, un puerto de depuración (48763) que solo este PC alcanza. Mientras tanto, otro programa de este PC también podría controlar la ventana de Steam.",
                "A Steam grava os atalhos dela ao fechar, então precisa fechar para esta mudança. Depois ela abre de novo, com as conquistas na página do jogo: para isso fica aberta, até você fechar a Steam, uma porta de depuração (48763) que só este PC alcança. Enquanto isso, outro programa deste PC também poderia controlar a janela da Steam.",
                "Steam writes its shortcuts as it closes, so it has to close for this change. It opens again after, with the achievements on the game's page: for that, a debugging port (48763) that only this PC can reach stays open until you close Steam. Meanwhile another program on this PC could steer Steam's window too.",
            ),
            _ => self.tr(
                "Steam guarda sus accesos al cerrarse, así que tiene que cerrarse para este cambio. Después se abre de nuevo.",
                "A Steam grava os atalhos dela ao fechar, então precisa fechar para esta mudança. Depois ela abre de novo.",
                "Steam writes its shortcuts as it closes, so it has to close for this change. It opens again after.",
            ),
        };
        let ask = self.tr(
            "¿Cerrar Steam ahora? Una descarga en curso sigue después.",
            "Fechar a Steam agora? Um download em andamento continua depois.",
            "Close Steam now? A download under way goes on after.",
        );
        if work == SteamWork::Add {
            // (The port's number is a press away; what it means stays in view.)
            let short = self.tr(
                "Steam tiene que cerrarse para este cambio y se abre de nuevo solo, con los logros en la página del juego. Hasta que lo cierres la próxima vez, otros programas de este PC podrían controlar su ventana.",
                "A Steam precisa fechar para esta mudança e abre de novo sozinha, com as conquistas na página do jogo. Até você fechá-la da próxima vez, outros programas deste PC poderiam controlar a janela dela.",
                "Steam has to close for this change and opens again by itself, with the achievements on the game's page. Until you next close it, other programs on this PC could control its window.",
            );
            self.ask(format!("{short}\n\n{ask}"), Kind::Question, Then::Steam(work));
            self.with_more(self.tr("Leer más", "Ler mais", "Read more"), format!("{why}\n\n{ask}"));
            return;
        }
        self.ask(format!("{why}\n\n{ask}"), Kind::Question, Then::Steam(work));
    }

    fn steam_game(&self) -> &'static str {
        self.tr(
            "Hay un juego de Steam abierto. Ciérralo primero: Steam tiene que cerrarse para esto.",
            "Há um jogo da Steam aberto. Feche ele primeiro: a Steam precisa fechar para isto.",
            "A Steam game is open. Close it first: Steam has to close for this.",
        )
    }

    fn start_steam(&mut self, work: SteamWork) {
        if self.trophies.work.is_some() {
            return;
        }
        // One may have been opened while the question stood.
        if steam::running() && steam::game_running() {
            self.say(self.steam_game(), Kind::Warning);
            return;
        }
        let layer = self.root.layer.clone();
        let game_dir = self.s.get("game_dir").to_owned();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(do_steam(work, layer.as_ref(), &game_dir).map_err(|e| format!("{e:#}")));
        });
        self.trophies.work = Some((work, rx));
    }

    /// Achievements: how far the player is, the popup and Steam along the top; then the list, what is
    /// still locked first. (It scrolls with the page, as the settings' pages do.)
    fn trophies_page(&mut self, ui: &mut egui::Ui) {
        self.look_at_trophies(&ui.ctx().clone());
        self.trophies_top(ui);
        ui.add_space(14.);
        self.trophies_filter(ui);
        ui.add_space(6.);
        self.trophies_list(ui);
    }

    /// The boxes along the top: side by side, or one under another in a narrow window.
    fn trophies_top(&mut self, ui: &mut egui::Ui) {
        let (earned, points) = self.trophies.progress.earned();
        let working = self.trophies.work.is_some();
        let count = Tile {
            id: "achievements",
            name: format!("{earned} / {}   \u{b7}   {points} / 1000 G", LIST.len()),
            note: if self.trophies.progress.entries.is_empty() {
                self.tr("Carga tu partida una vez y aparecen los que ya tenías.", "Carregue seu save uma vez e as que você já tinha aparecem.", "Load your save once and the ones it has appear.")
            } else {
                self.tr("Se guardan en este PC.", "Ficam neste PC.", "Kept on this PC.")
            },
            ..Tile::default()
        };
        let popup = Tile {
            id: "achievement_popup",
            glyph: "\u{e7f4}",
            name: self.t("achievement_popup").to_owned(),
            note: self.tr("Con un sonido, al desbloquear uno.", "Com um som, quando uma desbloqueia.", "With a chime, as one unlocks."),
            value: self.t(if self.s.on("achievement_popup") { "on" } else { "off" }),
            arrow: true,
            ..Tile::default()
        };
        let (state, _) = self.steam_state();
        let ready = !working && self.root.layer.is_some();
        let steam = Tile {
            id: "steam",
            glyph: "\u{e710}",
            name: "Steam".to_owned(),
            note: if !working && self.trophies.steam == InSteam::Out { self.tr("Pone el juego en tu biblioteca.", "Coloca o jogo na sua biblioteca.", "Puts the game in your library.") } else { state },
            tip: if self.trophies.steam == InSteam::Out { self.steam_note() } else { "" },
            button: (self.trophies.steam == InSteam::Out).then(|| self.tr("Añadir", "Adicionar", "Add")),
            arrow: matches!(self.trophies.steam, InSteam::In { .. }),
            ready,
            ..Tile::default()
        };
        let tiles = [count, popup, steam];
        let across = if ui.available_width() >= 720. { 3 } else { 1 };
        let wide = cell(area(0., 0., ui.available_width(), 10.), 0, across).width();
        // As high as the one with the most to say.
        let tall = tiles.iter().map(|t| t.tall(ui.painter(), wide)).fold(0., f32::max);
        let mut pressed = [None; 3];
        for (n, some) in tiles.chunks(across).enumerate() {
            let row = slot(ui, tall);
            ui.add_space(if across == 1 { 8. } else { 0. });
            for (i, tile) in some.iter().enumerate() {
                let r = cell(row, i, across);
                if tile.show(ui, r) {
                    pressed[n * across + i] = Some(r);
                }
                if tile.glyph.is_empty() {
                    ring(ui.painter(), pos2(r.left() + 36., r.center().y), earned as f32 / LIST.len() as f32 * self.trophies_rise(ui.ctx()));
                }
                if let Some(feature) = self.highlights.find(self.page, tile.id) {
                    // New, or changed: a dot until it is used.
                    feature.kind.dot(ui.painter(), pos2(r.left() + 40., r.top() + 16.));
                    if pressed[n * across + i].is_some() {
                        let _ = self.highlights.dismiss(&self.root.dir, feature);
                    }
                }
                self.flash(ui, tile.id, r);
                // What it opened stands by it, and it stays sharp.
                if self.quick.pop == Some(Pop::Trophy) && tile.id == "achievement_popup" || self.quick.pop == Some(Pop::Steam) && tile.id == "steam" {
                    self.quick.anchor = Some(r);
                }
            }
        }
        if let Some(r) = pressed[1] {
            self.open_pop(Pop::Trophy, r);
        }
        if let Some(r) = pressed[2] {
            if self.trophies.steam == InSteam::Out { self.ask_steam(SteamWork::Add) } else { self.open_pop(Pop::Steam, r) }
        }
    }

    /// Where the game stands in Steam, in a few words and their colour.
    fn steam_state(&self) -> (&'static str, Color32) {
        match self.trophies.steam {
            _ if self.trophies.work.is_some() => (self.tr("Un momento…", "Um momento…", "One moment…"), c::INK()),
            InSteam::Unknown => ("", c::DIM()),
            InSteam::None => (self.tr("No está en este PC", "Não está neste PC", "Not on this PC"), c::DIM()),
            InSteam::Out => (self.tr("El juego no está en tu biblioteca", "O jogo não está na sua biblioteca", "The game is not in your library"), c::SUB()),
            InSteam::In { page: false } => (self.tr("En tu biblioteca", "Na sua biblioteca", "In your library"), c::TEXT()),
            InSteam::In { page: true } => (self.tr("En tu biblioteca, con los logros", "Na sua biblioteca, com as conquistas", "In your library, with the achievements"), c::TEXT()),
        }
    }
    /// The whole of what there is to say of it.
    fn steam_note(&self) -> &'static str {
        match self.trophies.steam {
            InSteam::In { page: true } => self.tr(
                "Mientras Steam siga abierto así, el juego muestra sus logros en su página.",
                "Enquanto a Steam ficar aberta assim, o jogo mostra as conquistas na página dele.",
                "While Steam stays open this way, the game shows its achievements on its page.",
            ),
            InSteam::In { page: false } => self.tr(
                "Abre Steam desde aquí para ver los logros en la página del juego. Usa un puerto que solo este PC alcanza, mientras Steam está abierto.",
                "Abra a Steam por aqui para ver as conquistas na página do jogo. Usa uma porta que só este PC alcança, enquanto a Steam está aberta.",
                "Open Steam from here to see the achievements on the game's page. It uses a port only this PC can reach, while Steam is open.",
            ),
            _ => self.tr(
                "Añade el juego a tu biblioteca, con portada, horas jugadas y sus logros. No cambia ningún otro juego.",
                "Coloque o jogo na sua biblioteca, com capa, horas jogadas e as conquistas dele. Nenhum outro jogo muda.",
                "Put the game in your library, with a cover, hours played and its achievements. No other game is changed.",
            ),
        }
    }
    /// The game in Steam: what is so, and the buttons for it.
    fn steam_pop(&mut self, ui: &mut egui::Ui) {
        let (state, ink) = self.steam_state();
        self.pop_title(ui, "Steam", "");
        egui::Frame::new().inner_margin(egui::Margin { left: 24, right: 24, top: 0, bottom: 4 }).show(ui, |ui| {
            ui.label(RichText::new(state).font(face("semibold", 14.)).color(ink));
            ui.add_space(4.);
            ui.add(egui::Label::new(RichText::new(self.steam_note()).font(desc()).color(c::SUB())).wrap());
        });
        let ready = self.trophies.work.is_none() && self.root.layer.is_some();
        let main = match self.trophies.steam {
            InSteam::Out => Some((SteamWork::Add, self.tr("Añadir a Steam", "Adicionar à Steam", "Add to Steam"))),
            InSteam::In { page: false } => Some((SteamWork::Open, self.tr("Abrir Steam con los logros", "Abrir a Steam com as conquistas", "Open Steam with the achievements"))),
            InSteam::In { page: true } => Some((SteamWork::Add, self.tr("Actualizar portada y acceso", "Atualizar capa e atalho", "Update pictures and shortcut"))),
            _ => None,
        };
        let row = slot(ui, 52.);
        let mut right = row.right() - 24.;
        let mut asked = None;
        if let Some((work, label)) = main {
            let b = Rect::from_min_max(pos2(right - button_wide(ui.painter(), label) - 8., row.center().y - 17.), pos2(right, row.center().y + 17.));
            right = b.left() - 10.;
            if main_button(ui, b, "steam_main", label, ready).clicked() {
                asked = Some(work);
            }
        }
        if matches!(self.trophies.steam, InSteam::In { .. }) {
            let label = self.tr("Quitar", "Remover", "Remove");
            let b = Rect::from_min_max(pos2(right - button_wide(ui.painter(), label), row.center().y - 17.), pos2(right, row.center().y + 17.));
            if self.kit_button(ui, b, "steam_remove", label, true, ready) {
                asked = Some(SteamWork::Remove);
            }
        }
        if let Some(work) = asked {
            self.close_pop();
            self.ask_steam(work);
        }
    }

    /// Which ones are listed.
    /// The ring and the bars fill up once, the first time the page is seen.
    fn trophies_rise(&self, ctx: &egui::Context) -> f32 {
        let id = egui::Id::unique("trophies_seen");
        let now = ctx.input(|i| i.time);
        let first = ctx.data_mut(|d| *d.get_temp_mut_or_insert_with(id, || now));
        settle(since(ctx, first, 0.7))
    }
    fn trophies_filter(&mut self, ui: &mut egui::Ui) {
        let row = slot(ui, 32.);
        let (earned, _) = self.trophies.progress.earned();
        let labels = [
            (self.tr("Todos", "Todas", "All"), LIST.len()),
            (self.tr("Pendientes", "Faltando", "Locked"), LIST.len() - earned),
            (self.tr("Desbloqueados", "Desbloqueadas", "Unlocked"), earned),
        ];
        let mut x = row.left();
        for (i, (label, n)) in labels.into_iter().enumerate() {
            let text = format!("{label}  {n}");
            let b = area(x, row.top(), button_wide(ui.painter(), &text), row.height());
            x = b.right() + 6.;
            if tab(ui, b, ("trophies", i), &text, self.trophies.filter == i, c::TEXT()).clicked() {
                self.trophies.filter = i;
            }
        }
    }

    /// The popup in the game: whether it shows, where, and how big. A small screen shows it and is
    /// pressed where it is wanted; and the same by name.
    fn trophy_popup(&mut self, ui: &mut egui::Ui) {
        let places = [
            ("bottom", "Original"),
            ("top", self.tr("Arriba", "Em cima", "Top")),
            ("top-left", self.tr("Arriba a la izquierda", "Superior esquerdo", "Top left")),
            ("top-right", self.tr("Arriba a la derecha", "Superior direito", "Top right")),
            ("bottom-left", self.tr("Abajo a la izquierda", "Inferior esquerdo", "Bottom left")),
            ("bottom-right", self.tr("Abajo a la derecha", "Inferior direito", "Bottom right")),
        ];
        let sizes = [("small", self.tr("Pequeño", "Pequeno", "Small")), ("medium", self.tr("Mediano", "Médio", "Medium")), ("large", self.tr("Grande", "Grande", "Large"))];
        self.pop_title(ui, self.t("achievement_popup"), self.t("achievement_popup_note"));
        self.quick.first_row = false;
        let on = self.s.on("achievement_popup");
        if self.kit_row(ui, KitRow { id: "achievement_popup", glyph: "\u{e7f4}", name: self.tr("Mostrar el aviso", "Mostrar o aviso", "Show the popup"), ctl: Ctl::Switch(on), ..KitRow::default() }).clicked {
            self.turn("achievement_popup");
        }
        let (place, size) = (self.s.get("achievement_place").to_owned(), self.s.get("achievement_size").to_owned());
        let (by_click, by_name, by_size) = ui
            .scope(|ui| {
                // Off, there is nothing to place.
                if !on {
                    ui.disable();
                }
                // (Smaller in a low window, where all of it is to be seen.)
                let high = if self.quick.pop_tall < 430. { 99. } else { 126. };
                let r = slot(ui, high + 32.);
                ui.painter().hline(r.left() + 18.0..=r.right() - 18., r.top(), Stroke::new(1., c::haze(22)));
                let by_click = popup_screen(ui, Rect::from_center_size(r.center(), vec2(high * 16. / 9., high)), &place, &size).map(|i| PLACES[i]);
                let by_name = named_choices(ui, "place", self.tr("Posición", "Posição", "Place"), &places, &place, on);
                let by_size = named_choices(ui, "size", self.tr("Tamaño", "Tamanho", "Size"), &sizes, &size, on);
                (by_click, by_name, by_size)
            })
            .inner;
        let note = slot(ui, 34.);
        cut(ui.painter(), note.shrink2(vec2(24., 0.)), Align2::LEFT_CENTER, self.tr("Vale desde la próxima vez que abras el juego.", "Vale a partir da próxima vez que você abrir o jogo.", "Applies the next time you open the game."), desc(), c::SUB());
        // The original is one place and one size.
        let original = (by_name == Some("bottom")).then_some("medium");
        if let Some(v) = by_name.or(by_click).filter(|_| on) {
            self.s.set("achievement_place", v);
        }
        if let Some(v) = by_size.or(original).filter(|_| on) {
            self.s.set("achievement_size", v);
        }
    }

    /// What is still locked, then what is unlocked, each under its name.
    fn trophies_list(&mut self, ui: &mut egui::Ui) {
        let state = |a: &Achievement| self.trophies.progress.entries.get(&a.id).copied().unwrap_or_default();
        let (mut open, locked): (Vec<_>, Vec<_>) = LIST.iter().map(|a| (a, state(a))).partition(|(_, e)| e.earned);
        // The last one unlocked before the others; the rest in the game's order.
        open.sort_by_key(|(_, e)| std::cmp::Reverse(e.time));
        let filter = self.trophies.filter;
        // What is under way first, then what is done; the ones to come after it, and the secret ones as one line until asked for.
        let (mut near, rest): (Vec<_>, Vec<_>) = locked.into_iter().partition(|(_, e)| e.percent > 0);
        near.sort_by_key(|(_, e)| std::cmp::Reverse(e.percent));
        let (secret, plain): (Vec<_>, Vec<_>) = rest.into_iter().partition(|(a, _)| a.secret && !self.trophies.told.contains(&a.id));
        let any = !near.is_empty() || !plain.is_empty() || !secret.is_empty();
        for (shown, which, name, none) in [
            (near, 1, self.tr("En marcha", "Em andamento", "Under way"), ""),
            (open, 2, self.tr("Desbloqueados", "Desbloqueadas", "Unlocked"), self.tr("Todavía ninguno. Juega un poco.", "Nenhuma ainda. Vai lá jogar um pouco.", "None yet. Go play a little.")),
            (plain, 1, self.tr("Pendientes", "Faltando", "Locked"), if any { "" } else { self.tr("No falta ninguno.", "Não falta nenhuma.", "None left.") }),
        ] {
            if filter != 0 && filter != which || shown.is_empty() && (filter == 0 || none.is_empty()) {
                continue;
            }
            if shown.is_empty() {
                let r = slot(ui, 90.);
                center(ui.painter(), r.center(), none, body(), c::SUB());
                continue;
            }
            heading(ui, &format!("{name}  \u{b7}  {}", shown.len()), "");
            self.trophies_rows(ui, &shown);
            ui.add_space(13.);
        }
        if filter != 2 && !secret.is_empty() {
            heading(ui, &format!("{}  \u{b7}  {}", self.tr("Secretos", "Secretas", "Secret"), secret.len()), "");
            if self.trophies.secrets {
                self.trophies_rows(ui, &secret);
            } else {
                let (name, note) = (self.tr("Mostrar los logros secretos", "Mostrar as conquistas secretas", "Show the secret ones"), self.tr("Cuentan algo de la historia.", "Contam algo da história.", "They give away some of the story."));
                self.trophies.secrets = self.kit_card(ui, |app, ui| app.kit_row(ui, KitRow { id: "secrets", glyph: LOCK, name, note, ctl: Ctl::Right, ..KitRow::default() }).clicked);
            }
            ui.add_space(13.);
        }
    }
    /// Rows of a glass list, or of two beside each other, read across.
    fn trophies_rows(&mut self, ui: &mut egui::Ui, shown: &[(&'static Achievement, larp_achievements::Entry)]) {
        const TALL: f32 = 58.;
        let across = if ui.available_width() >= 720. && shown.len() > 1 { 2 } else { 1 };
        let whole = slot(ui, shown.len().div_ceil(across) as f32 * TALL);
        let column = |i: usize| {
            let step = (whole.width() + 24.) / across as f32;
            area(whole.left() + step * i as f32, whole.top(), step - 24., whole.height())
        };
        for i in 0..across {
            let rows = (shown.len() - i).div_ceil(across);
            ui.painter().add(glass(ui.painter(), column(i).with_max_y(whole.top() + rows as f32 * TALL)));
        }
        let tag = self.lang.code();
        for (n, &(a, e)) in shown.iter().enumerate() {
            let at = column(n % across);
            let r = area(at.left(), at.top() + (n / across) as f32 * TALL, at.width(), TALL);
            // One out of sight has its room and is not drawn.
            if !ui.is_rect_visible(r) {
                continue;
            }
            let hidden = a.secret && !e.earned && !self.trophies.told.contains(&a.id);
            let res = hidden.then(|| hit(ui, r, ("secret", a.id)));
            let p = ui.painter();
            if n >= across {
                p.hline(r.left() + 18.0..=r.right() - 18., r.top(), Stroke::new(1., c::haze(22)));
            }
            if let Some(res) = &res {
                p.rect_filled(r.shrink2(vec2(1.5, 1.)), 9., c::haze((14. * ease_hover(res)) as u8));
            }
            // A cup in the colour of its grade; a padlock while it is locked.
            let (red, green, blue) = a.grade.colour();
            let tone = c::deep(Color32::from_rgb(red, green, blue));
            center(p, pos2(r.left() + 28., r.center().y), if e.earned { CUP } else { LOCK }, icon(13.5), if e.earned { tone } else { c::DIM() });
            // At its right the points; under them when it was unlocked, or how far it has come.
            let right = r.right() - 18.;
            let mut end = [right; 2];
            if a.points > 0 {
                end[0] = p.text(pos2(right, r.top() + 20.), Align2::RIGHT_CENTER, format!("{} G", a.points), face("semibold", 13.5), if e.earned { c::INK() } else { c::SUB() }).left() - 14.;
            }
            let says = if e.earned { paths::local_time(e.time as i64) } else if e.percent > 0 { format!("{}%", e.percent) } else { String::new() };
            if !says.is_empty() {
                end[1] = p.text(pos2(right, r.top() + 39.), Align2::RIGHT_CENTER, says, desc(), c::SUB()).left() - 14.;
            }
            let (name, about) = if hidden {
                (
                    self.tr("Logro secreto", "Conquista secreta", "Secret achievement"),
                    self.tr("Haz clic para verlo (cuenta algo del juego).", "Clique para ver (conta algo da história).", "Click to see it (it gives something away)."),
                )
            } else {
                (a.name_in(tag), a.about.of(tag))
            };
            let x = r.left() + 54.;
            cut(p, Rect::from_min_max(pos2(x, r.top() + 10.), pos2(end[0], r.top() + 30.)), Align2::LEFT_CENTER, name, face("semibold", 14.), if hidden { c::SUB() } else { c::INK() });
            let line = cut(p, Rect::from_min_max(pos2(x, r.top() + 29.), pos2(end[1], r.top() + 49.)), Align2::LEFT_CENTER, about, desc(), c::SUB());
            // (Where a long one was cut, the whole of it under the pointer.)
            if p.layout_no_wrap(about.to_owned(), desc(), c::SUB()).size().x > line.width() + 1. {
                ui.interact(line, ui.scope_id().with(("about", a.id)), Sense::hover()).on_hover_text(about);
            }
            if !e.earned && e.percent > 0 {
                let bar = Rect::from_min_max(pos2(x, r.bottom() - 6.), pos2(right, r.bottom() - 3.));
                p.rect_filled(bar, 1.5, c::OFF());
                p.rect_filled(bar.with_max_x(bar.left() + bar.width() * f32::from(e.percent) / 100. * self.trophies_rise(ui.ctx())), 1.5, c::CORAL());
            }
            if res.is_some_and(|h| h.clicked()) {
                self.trophies.told.insert(a.id);
            }
        }
    }
}

/// One of the boxes along the page's top.
struct Tile {
    id: &'static str,
    /// None where something of its own is drawn in its place.
    glyph: &'static str,
    name: String,
    note: &'static str,
    /// More to say, under the pointer.
    tip: &'static str,
    value: &'static str,
    /// Only this is pressed, not the whole box.
    button: Option<&'static str>,
    arrow: bool,
    ready: bool,
}
impl Default for Tile {
    fn default() -> Self {
        Tile { id: "", glyph: "", name: String::new(), note: "", tip: "", value: "", button: None, arrow: false, ready: true }
    }
}
impl Tile {
    fn left(&self) -> f32 {
        if self.glyph.is_empty() { 72. } else { 54. }
    }
    fn words(&self, p: &egui::Painter, wide: f32) -> std::sync::Arc<egui::Galley> {
        p.layout(self.note.to_owned(), desc(), c::SUB(), wide - self.left() - 18. - self.button.map_or(0., |b| button_wide(p, b) + 14.))
    }
    fn tall(&self, p: &egui::Painter, wide: f32) -> f32 {
        (self.words(p, wide).size().y + 48.).max(66.)
    }
    /// Draws it at `r`: whether it, or its button, was pressed.
    fn show(&self, ui: &egui::Ui, r: Rect) -> bool {
        let p = ui.painter();
        let whole = self.arrow;
        let res = ui.interact(r, ui.scope_id().with(("tile", self.id)), if whole { Sense::click() } else { Sense::hover() });
        let res = if self.tip.is_empty() { res } else { res.on_hover_text(self.tip) };
        p.add(glass(p, r));
        let over = if whole { ease_hover(&res) } else { 0. };
        p.rect_filled(r.shrink(1.5), 11., c::haze((14. * over) as u8));
        if whole && res.has_focus() {
            p.rect_stroke(r.shrink(2.), 11., Stroke::new(2., c::FOCUS()), StrokeKind::Inside);
        }
        let x = r.left() + self.left();
        let note = self.words(p, r.width());
        let top = r.center().y - (note.size().y + 21.) / 2.;
        center(p, pos2(r.left() + 28., r.center().y), self.glyph, icon(13.), if whole || self.button.is_some() { c::CORAL() } else { c::DIM() });
        let mut right = r.right() - 18.;
        let mut pressed = res.clicked();
        if let Some(label) = self.button {
            let b = Rect::from_min_max(pos2(right - button_wide(p, label), r.center().y - 16.), pos2(right, r.center().y + 16.));
            right = b.left();
            pressed = quiet_button(ui, b, ("tile_button", self.id), label, c::INK(), false, self.ready).clicked();
        }
        if self.arrow {
            center(p, pos2(right - 6., top + 11.), "\u{e76c}", icon(7.), c::SUB().lerp_to_gamma(c::INK(), over));
            right -= 24.;
        }
        if !self.value.is_empty() {
            right = p.text(pos2(right, top + 10.), Align2::RIGHT_CENTER, self.value, face("semibold", 14.), c::INK()).left();
        }
        cut(p, Rect::from_min_max(pos2(x, top), pos2(right - 12., top + 20.)), Align2::LEFT_CENTER, &self.name, face("semibold", 14.), c::INK());
        p.galley(pos2(x, top + 21.), note, c::SUB());
        pressed
    }
}

/// How far the player is, as a ring with its share in it.
fn ring(p: &egui::Painter, at: Pos2, share: f32) {
    const RADIUS: f32 = 21.;
    p.circle_stroke(at, RADIUS, Stroke::new(4., c::haze(28)));
    if share > 0. {
        let steps = (share * 90.).ceil().max(2.) as usize;
        let arc = (0..=steps)
            .map(|i| at + egui::Vec2::angled(std::f32::consts::TAU * (share * i as f32 / steps as f32 - 0.25)) * RADIUS)
            .collect();
        p.add(egui::Shape::line(arc, Stroke::new(4., c::CORAL())));
    }
    center(p, at, &format!("{}%", (share * 100.) as u32), face("semibold", 11.5), c::INK());
}

/// A row with its name and its choices, side by side; under it, three to a line, where they do not
/// fit. The one pressed.
fn named_choices(ui: &mut egui::Ui, id: &str, title: &str, items: &[(&'static str, &str)], now: &str, ready: bool) -> Option<&'static str> {
    let names: Vec<&str> = items.iter().map(|i| i.1).collect();
    let at = items.iter().position(|i| i.0 == now);
    let title_wide = ui.painter().layout_no_wrap(title.to_owned(), face("semibold", 14.), c::INK()).size().x;
    let wide = segments_wide(ui.painter(), &names);
    let beside = title_wide + wide + 66. <= ui.available_width();
    let r = slot(ui, if beside { 54. } else { 34. });
    ui.painter().hline(r.left() + 18.0..=r.right() - 18., r.top(), Stroke::new(1., c::haze(22)));
    txt(ui.painter(), pos2(r.left() + 24., r.center().y), title, face("semibold", 14.), c::INK());
    if beside {
        let bar = Rect::from_min_max(pos2(r.right() - 18. - wide, r.center().y - 17.), pos2(r.right() - 18., r.center().y + 17.));
        return segments(ui, bar, id, &names, at, ready).map(|n| items[n].0);
    }
    let mut picked = None;
    for (line, some) in names.chunks(3).enumerate() {
        let bar = slot(ui, 38.).shrink2(vec2(24., 2.));
        let on = at.and_then(|n| n.checked_sub(line * 3)).filter(|n| *n < some.len());
        picked = picked.or(segments(ui, bar, (id, line), some, on, ready).map(|n| items[line * 3 + n].0));
    }
    ui.add_space(6.);
    picked
}

#[cfg(test)]
mod trophies_tests {
    use super::*;

    fn app(name: &str) -> (App, egui::Context, PathBuf) {
        let dir = std::env::temp_dir().join(format!("lumegx-trophies-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let game = dir.join("game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(dir.join("bin").join("larp.exe"), b"x").unwrap();
        std::fs::write(game.join("MicrosoftGame.config"), "<Game><TitleId>7952987A</TitleId></Game>").unwrap();
        let mut app = App::new(Root::at(&dir), Some("pt".into()), Some(TROPHIES));
        app.s.set("game_dir", game.display().to_string());
        // Steam on the PC that runs the tests is not looked at.
        app.trophies.steam_look = Some(channel().1);
        app.trophies.steam = InSteam::Out;
        let ctx = egui::Context::default();
        fonts(&ctx);
        style(&ctx);
        (app, ctx, dir)
    }

    fn texts(app: &mut App, ctx: &egui::Context, size: (f32, f32), events: Vec<egui::Event>) -> Vec<(String, Pos2)> {
        // An empty channel whose sender is gone reads as closed, not as an answer.
        let input = egui::RawInput { screen_rect: Some(area(0., 0., size.0, size.1)), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| app.trophies_page(ui));
        });
        out.textures_delta.clear();
        out.shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.visual_bounding_rect().center())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_page_shows_what_the_game_kept_and_takes_a_change() {
        let (mut app, ctx, dir) = app("page");
        assert_eq!(app.page, TROPHIES);
        let has = |t: &[(String, Pos2)], s: &str| t.iter().any(|(x, _)| x == s);
        for size in [(1160., 622.), (900., 446.)] {
            let t = texts(&mut app, &ctx, size, vec![]);
            assert!(has(&t, "0 / 55   ·   0 / 1000 G"), "{t:?}");
        }
        let file = play::achievements_file(&app.s, app.root.layer.as_ref()).unwrap();
        assert_eq!(file, dir.join("data").join("7952987A").join("achievements.json"));
        let mut kept = Earned::default();
        kept.take(larp_achievements::Update { id: 13, percent: 100 }, 1_797_000_000);
        kept.save(&file).unwrap();
        app.trophies.looked = None;
        // (Under all that is still locked.)
        let t = texts(&mut app, &ctx, (1160., 4000.), vec![]);
        assert!(has(&t, "1 / 55   ·   100 / 1000 G"), "{t:?}");
        assert!(has(&t, "Longa estrada") && has(&t, "Chegue a 100% do jogo."));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The popup's place and size are chosen by name in its pop-up; the original is one place and one
    /// size; with the popup off there is nothing to choose.
    #[test]
    fn the_popup_is_placed_from_its_popup() {
        let (mut app, ctx, dir) = app("place");
        app.lang = Lang::En;
        app.trophies.looked = Some(std::time::Instant::now());
        let frame = |app: &mut App, events: Vec<egui::Event>| {
            let input = egui::RawInput { screen_rect: Some(area(0., 0., 1440., 900.)), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.shell(ui, &ctx));
            out.textures_delta.clear();
            out.shapes.into_iter().filter_map(|s| match s.shape {
                egui::Shape::Text(t) if s.clip_rect.contains(t.visual_bounding_rect().center()) => Some((t.galley.text().to_owned(), t.visual_bounding_rect().center())),
                _ => None,
            }).collect::<Vec<_>>()
        };
        let press = |app: &mut App, name: &str| {
            frame(app, vec![]);
            let there = frame(app, vec![]);
            // (The last of that name: what stands open is drawn over the page.)
            let at = there.iter().rfind(|(t, _)| t == name).unwrap_or_else(|| panic!("{name}: {there:?}")).1;
            frame(app, vec![egui::Event::PointerMoved(at)]);
            for pressed in [true, false] {
                frame(app, vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }]);
            }
        };
        press(&mut app, "Popup in the game");
        assert_eq!(app.quick.pop, Some(Pop::Trophy));
        press(&mut app, "Top right");
        press(&mut app, "Large");
        assert_eq!((app.s.get("achievement_place"), app.s.get("achievement_size")), ("top-right", "large"));
        press(&mut app, "Original");
        assert_eq!((app.s.get("achievement_place"), app.s.get("achievement_size")), ("bottom", "medium"));
        press(&mut app, "Show the popup");
        assert!(!app.s.on("achievement_popup"));
        press(&mut app, "Top left");
        assert_eq!(app.s.get("achievement_place"), "bottom");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_secret_one_is_told_only_when_asked_or_unlocked() {
        let (mut app, ctx, dir) = app("secret");
        let size = (1160., 4000.);
        // One line stands for all of them until they are asked for.
        assert!(!texts(&mut app, &ctx, size, vec![]).iter().any(|(x, _)| x == "Conquista secreta"));
        app.trophies.secrets = true;
        texts(&mut app, &ctx, size, vec![]);
        let t = texts(&mut app, &ctx, size, vec![]);
        let count = |t: &[(String, Pos2)], s: &str| t.iter().filter(|(x, _)| x == s).count();
        assert_eq!(count(&t, "Conquista secreta"), 28);
        assert_eq!(count(&t, "Vivendo no paraíso"), 0);
        // The first secret one of the list, clicked.
        let at = t.iter().find(|(x, _)| x == "Conquista secreta").unwrap().1;
        texts(&mut app, &ctx, size, vec![egui::Event::PointerMoved(at)]);
        for pressed in [true, false] {
            let click = egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
            texts(&mut app, &ctx, size, vec![click]);
        }
        let t = texts(&mut app, &ctx, size, vec![]);
        assert_eq!((count(&t, "Conquista secreta"), count(&t, "Vivendo no paraíso")), (27, 1));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
