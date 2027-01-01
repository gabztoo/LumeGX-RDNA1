// Update center. The port and the launcher have separate release streams.
use crate::update::Catalog;
struct Lookup {
    port: Result<Catalog, String>,
    vista: Option<Result<Catalog, String>>,
}
impl Lookup {
    fn fetch(beta: bool) -> Self {
        let port = update::catalog(false, beta).map_err(|e| e.to_string());
        let vista =
            update::PUBLISHER.map(|_| update::catalog(true, false).map_err(|e| e.to_string()));
        Self { port, vista }
    }
}
#[derive(Default)]
struct Hub {
    checked: Option<std::time::Instant>,
    beta: bool,
    jump: bool,
    port: Catalog,
    vista: Catalog,
    backup: Option<Release>,
    vista_backup: Option<Release>,
    /// What was told of last, and when.
    notified: Option<(String, std::time::Instant)>,
    /// When this window opened (none in a test's).
    opened: Option<std::time::Instant>,
    /// The checks in a row that got no answer.
    failures: u32,
    /// Files of this release are missing; and the player was asked about it.
    damaged: bool,
    /// The damage is files of two releases: which ([`crate::recovery::two_releases`]).
    mixed: Option<String>,
    repair_asked: bool,
    /// The update under way came by itself, not by a button.
    by_itself: bool,
    cancelled: bool,
    /// The update that did not go through, and why: shown until it is tried again.
    failed: Option<(Release, String)>,
    /// Opened again by an update, or stayed open through one.
    updated: bool,
    /// `larp.exe` was asked for before it was known which releases there are.
    layer_wanted: bool,
    /// When the launcher, replaced by an update, opens anew.
    restart: Option<std::time::Instant>,
    /// The version the last update brought.
    coming: String,
}
impl Hub {
    fn check_due(&self) -> bool {
        // No answer (the PC has just woken, the network is not up yet): asked again soon.
        let wait = match self.failures {
            0 => 3600,
            1 => 120,
            2 => 300,
            _ => 900,
        };
        self.checked
            .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(wait))
    }
    /// Whether the notice of `info` is due: once, and again a day later in a window left open.
    fn notice_due(&self, info: &str) -> bool {
        self.notified
            .as_ref()
            .is_none_or(|(told, when)| told != info || when.elapsed() >= std::time::Duration::from_secs(24 * 3600))
    }
    fn new(root: &Root) -> Self {
        Self {
            beta: std::fs::read_to_string(root.dir.join("LumeVista.channel"))
                .is_ok_and(|s| s.trim() == "beta"),
            backup: crate::recovery::previous(root, false),
            vista_backup: crate::recovery::previous(root, true),
            opened: Some(std::time::Instant::now()),
            ..Default::default()
        }
    }
}
impl App {
    fn beta2_summary(&self) -> &'static str {
        self.tr("La Beta 2 reduce el trabajo de CPU al procesar mallas y actualiza el preajuste de 16 GB. Si desaparecen objetos, desactiva la preparación diferida en Avanzado y reinicia el juego.","A Beta 2 reduz o trabalho da CPU nas malhas e atualiza a predefinição de 16 GB. Se objetos sumirem, desative o adiamento em Avançado e reinicie o jogo.","Beta 2 reduces CPU work on mesh batches and updates the 16 GB preset. If objects disappear, turn off Defer mesh pipelines in Advanced and restart the game.")
    }
    /// What the launcher is called beside LumeGX, where each has its own version.
    fn launcher_word(&self) -> &'static str {
        self.tr("Lanzador", "Launcher", "Launcher")
    }
    fn updating(&self) -> bool {
        matches!(self.task.as_ref().map(|t| &t.work), Some(Work::Update(_)))
    }
    pub fn updated(&mut self, yes: bool) {
        self.hub.updated = yes;
    }
    /// The launcher's version in the folder: this window's, or the one that waits for it to close.
    fn own_version(&self) -> String {
        crate::recovery::launcher_there(&self.root.dir.join(paths::LAUNCHER_EXE))
    }
    /// The launcher's own update, where there is one. (Not the version this window is, just gone back from.)
    fn own_update(&self) -> Option<&Release> {
        self.hub.vista.candidate(false).filter(|r| r.newer(update::VISTA) && r.newer(&self.own_version()))
    }
    fn skipped(&self, r: &Release) -> bool {
        self.s.get("update_skip").split_whitespace().any(|t| update::same(t, &r.tag))
    }
    fn skip_versions(&mut self, releases: &[Release]) {
        // Only the newest matter: an older one is not offered again.
        let tags: Vec<String> = releases.iter().map(|r| r.tag.clone()).collect();
        self.remember("update_skip", &tags);
    }
    /// Puts `tags` in `key` in place of those of the same channels; LumeGX's and the launcher's do not
    /// take each other's place.
    fn remember(&mut self, key: &str, tags: &[String]) {
        let of_launcher = |tag: &str| update::from_tag(tag).is_some_and(|r| r.version.0 >= 3);
        let others = self.s.get(key).split_whitespace().filter(|old| tags.iter().all(|t| of_launcher(t) != of_launcher(old)));
        let all: Vec<String> = others.map(str::to_owned).chain(tags.iter().cloned()).collect();
        self.s.set(key, all.join(" "));
    }
    /// It is the one of its channel that was installed last.
    fn done(&self, r: &Release) -> bool {
        self.s.get("update_done").split_whitespace().any(|t| update::same(t, &r.tag))
    }
    /// An update asked for by its button, or `by_itself` as the launcher opened.
    fn begin_update(&mut self, r: Release, by_itself: bool) {
        // A press that starts nothing says why.
        if self.task.is_some() || self.extension_rx.is_some() {
            if !by_itself {
                self.note(self.tr("Un momento. Hay otra tarea en curso.", "Um momento. Há outra tarefa em andamento.", "One moment. Another task is still running."));
            }
            return;
        }
        if !r.ready {
            if !by_itself {
                self.note(self.tr("Esta actualización aún se está subiendo. Prueba de nuevo en unos minutos.", "Esta atualização ainda está sendo enviada. Tente de novo em alguns minutos.", "This update is still uploading. Try again in a few minutes."));
            }
            return;
        }
        if paths::game_running() {
            self.say(fmt(self.t("m_update_bad"), &[self.t("m_close_game")]), Kind::Warning);
            return;
        }
        if self.page == 6 && self.root.layer.is_none() {
            // Fetched for the first time: the list beside Components says how far it is, and what comes next.
            if !self.quick.notes.iter().any(|n| n.by_files) {
                self.offer_first();
            }
        } else {
            self.page = 0;
            self.hub.jump = true;
        }
        self.hub.by_itself = by_itself;
        self.hub.cancelled = false;
        self.hub.failed = None;
        self.hub.updated = false;
        self.start_task(Work::Update(r));
    }
    /// `r` is in place: what the next window is to know of it.
    fn installed(&mut self, r: &Release) {
        self.hub.coming = r.version_text();
        let (me, was) = (self.root.dir.join(paths::LAUNCHER_EXE), self.own_version());
        if r.vista {
            crate::recovery::put_there(&me, r.version_text());
        } else if let Some([a, b, c, fix]) = paths::file_version(&me) {
            // One that came with the game.
            let there = if fix == 0 { format!("{a}.{b}.{c}") } else { format!("{a}.{b}.{c}.{fix}") };
            if update::from_tag(&there).is_some_and(|v| v.newer(&was) || r.restore.is_some()) {
                crate::recovery::put_there(&me, there);
            }
        }
        self.remember("update_done", std::slice::from_ref(&r.tag));
        if !r.vista {
            self.s.set("update_sum", if r.sum.is_empty() { String::new() } else { format!("{} {}", r.tag, r.sum) });
        }
        if r.restore.is_some() {
            // Gone back from: neither told of nor installed by itself again.
            // (A backup's folder says which one it was made for.)
            let was = r.restore.as_ref().and_then(|p| std::fs::read_to_string(p.parent()?.join("vista")).ok()).unwrap_or(was);
            let left = if r.vista { was.trim() } else { &self.root.version };
            let left = format!("v{}", left.trim_start_matches('v'));
            self.remember("update_skip", &[left]);
        }
    }
    /// An update is in place that left the launcher as it was: this window goes on with what the folder holds now, as
    /// one just opened would.
    fn goes_on(&mut self) {
        let first = self.root.layer.is_none();
        self.take_in(true);
        if first {
            self.say(fmt(self.t("m_deps_done"), &[&format!("LumeGX {}", self.root.version)]), Kind::Info);
            return;
        }
        self.say(fmt(self.tr("Actualizado a la versión {0}", "Atualizado para a versão {0}", "Updated to version {0}"), &[&self.root.version]), Kind::Info);
    }
    /// What the folder holds after an update. Also where the launcher is about to restart, which the player can put off:
    /// a window that still had the version before would offer the update again and warn at PLAY of two releases' files.
    fn take_in(&mut self, stays: bool) {
        let had = self.root.layer.is_some();
        self.root = paths::Root::here(&self.root.dir);
        (self.hub.backup, self.hub.vista_backup) = (crate::recovery::previous(&self.root, false), crate::recovery::previous(&self.root, true));
        (self.hub.damaged, self.hub.mixed, self.hub.repair_asked) = (crate::recovery::damaged(&self.root), None, false);
        (self.hub.updated, self.hub.failed) = (true, None);
        if !matches!(self.check, Check::Checking(_)) {
            self.check = if self.hub.port.history.is_empty() { Check::Idle } else { self.check_known() };
        }
        self.refresh_components();
        self.swaps_rx = Self::check_swaps(&self.root);
        self.quick.pc.asked = None;
        if !had && self.root.layer.is_some() {
            // What only `larp.exe` could say, or was not looked at without it.
            let (kept, was) = (self.saved == self.s, self.s.clone());
            play::sync_from_game(&mut self.s, self.root.layer.as_ref());
            self.brought_in(was);
            if kept {
                self.saved = self.s.clone();
            }
            let layer = self.root.layer.clone();
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                let _ = tx.send(system::hardware(layer.as_ref()));
            });
            self.hw_rx = Some(rx);
            if stays {
                self.offer_first();
            }
        }
    }
    /// The launcher's own file is another one now: a note in the corner counts down to the new one's start, which a
    /// press brings on at once.
    fn count_down(&mut self, ctx: &egui::Context) {
        let Some(at) = self.hub.restart else { return };
        // (Not behind the opening, which would hide the note and be cut short: from its end on.)
        if !self.intro_done {
            self.hub.restart = Some(std::time::Instant::now() + RESTARTS_IN);
            return;
        }
        let left = at.saturating_duration_since(std::time::Instant::now());
        self.quick.notes.retain(|n| !matches!(n.act, Some((_, NoteAct::Do(Then::Relaunch)))));
        if left.is_zero() {
            self.run(Then::Relaunch, ctx);
            return;
        }
        let secs = left.as_secs_f32().ceil().to_string();
        let text = fmt(self.tr("El lanzador se reinicia en {0} s", "O launcher reinicia em {0} s", "The launcher restarts in {0} s"), &[&secs]);
        let line = fmt(self.tr("Actualizado a la versión {0}", "Atualizado para a versão {0}", "Updated to version {0}"), &[&self.hub.coming]);
        let now = self.tr("Reiniciar ahora", "Reiniciar agora", "Restart now").to_owned();
        // (In front of the others, and there from the first picture on: it is the same one, said anew.)
        let shown = ctx.input(|i| i.time) - 1.;
        self.quick.notes.insert(0, Note { text, line, mark: Some(Mark::Know), at: Some(shown), act: Some((now, NoteAct::Do(Then::Relaunch))), ..Note::default() });
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    /// The release that brings a `larp.exe` that is gone: the newest, or the installed one again.
    fn layer_release(&self) -> Option<Release> {
        match &self.check {
            Check::New(r) if r.ready => Some(r.clone()),
            _ => self.same_version(),
        }
    }
    /// The same in words: its version and what it weighs; while that is asked for, that it is.
    fn layer_brings(&self) -> String {
        if self.hub.layer_wanted {
            return self.t("upd_checking").to_owned();
        }
        self.layer_release().map(|r| format!("LumeGX {}{}", r.version_text(), size_of_package(&r))).unwrap_or_default()
    }
    /// Gets it: at once, or as soon as it is known which releases there are.
    fn get_layer(&mut self) {
        if let Some(r) = self.layer_release() {
            self.close_pop();
            self.begin_update(r, false);
            return;
        }
        self.hub.layer_wanted = true;
        if !matches!(self.check, Check::Checking(_)) {
            self.start_check();
        }
    }
    /// "Repair", pressed where `larp.exe` is missing: it is fetched, whatever was answered to the offer before. What
    /// keeps it from that is said.
    fn repair(&mut self) {
        self.put_right(Lack::Layer);
        if self.hub.layer_wanted {
            self.note(self.t("upd_checking"));
        }
    }
    /// The one to install with nothing asked: as the launcher opens, where the player wants that,
    /// and with nothing else going on.
    fn to_install_now(&self, releases: &[Release]) -> Option<Release> {
        let opening = self.hub.opened.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(60));
        let free = self.root.packaged && !self.root.alone && self.task.is_none() && self.dialogs.is_empty() && !self.play_first && !self.game_was_running;
        if !(self.s.on("auto_install") && opening && free) {
            return None;
        }
        releases.iter().find(|r| r.ready && (r.again || !self.done(r))).cloned()
    }
    /// Files of the installed version are missing: they are offered again from its package.
    fn offer_repair(&mut self) {
        if self.hub.repair_asked || self.updating() || !self.hub.damaged {
            return;
        }
        let Some(r) = self.same_version() else { return };
        self.hub.repair_asked = true;
        if let Some(files) = &self.hub.mixed {
            let text = fmt(
                self.tr(
                    "En esta carpeta hay archivos de dos versiones de LumeGX:\n\n{0}\n\n¿Descargar de nuevo la versión {1} y poner todos sus archivos? Tus partidas y ajustes se quedan.",
                    "Esta pasta tem arquivos de duas versões do LumeGX:\n\n{0}\n\nBaixar de novo a versão {1} e pôr todos os arquivos dela? Seus saves e ajustes ficam.",
                    "This folder holds files of two LumeGX releases:\n\n{0}\n\nDownload version {1} again and put all of its files in place? Your saves and settings stay.",
                ),
                &[files, &r.version_text()],
            );
            self.ask(text, Kind::Warning, Then::Update(r));
            self.answers(self.tr("Reparar", "Reparar", "Repair"), Some(self.t("b_not_now")), false);
            return;
        }
        let text = fmt(
            self.tr(
                "¿Reparar LumeGX?\n\nFaltan algunos archivos. Se descarga de nuevo la versión {0}. Tus partidas y ajustes se quedan.",
                "Reparar o LumeGX?\n\nFaltam alguns arquivos. A versão {0} é baixada de novo. Seus saves e ajustes ficam.",
                "Repair LumeGX?\n\nSome files are missing. Version {0} is downloaded again. Your saves and settings stay.",
            ),
            &[&r.version_text()],
        );
        self.ask(text, Kind::Warning, Then::Update(r));
        self.answers(self.tr("Reparar", "Reparar", "Repair"), Some(self.t("b_not_now")), false);
    }
    /// Whether `r` is the version installed here with another package now: a fix put out under the same number. Known
    /// only where this launcher installed it, and the list names the packages' sums.
    fn uploaded_again(&self, r: &Release) -> bool {
        let had = self.s.get("update_sum").split_once(' ').filter(|(tag, _)| *tag == r.tag);
        r.ready && !r.sum.is_empty() && r.version_text() == self.root.version && had.is_some_and(|(_, sum)| sum != r.sum)
    }
    fn same_version(&self) -> Option<Release> {
        self.hub.port.history.iter().find(|r| r.ready && r.version_text() == self.root.version).cloned()
    }
    /// What the releases already known say for the channel chosen: nothing is asked of the network.
    fn check_known(&self) -> Check {
        match self.hub.port.candidate(self.hub.beta) {
            Some(item) if item.newer(&self.root.version) => Check::New(item.clone()),
            Some(item) if self.uploaded_again(item) => Check::New(Release { again: true, ..item.clone() }),
            Some(_) => Check::Latest,
            None => Check::Failed(
                self.tr(
                    "Sin versiones para este canal.",
                    "Nenhuma versão neste canal.",
                    "No releases on this channel.",
                )
                .into(),
            ),
        }
    }
    fn on_catalog(&mut self, lookup: Lookup) {
        self.hub.failures = if lookup.port.is_err() { self.hub.failures + 1 } else { 0 };
        self.hub.damaged = crate::recovery::damaged(&self.root);
        self.hub.mixed = std::env::current_exe().ok().and_then(|me| crate::recovery::two_releases(&self.root, &me)).filter(|_| self.hub.damaged);
        // What an earlier check found still stands where this one got no answer.
        let known = std::mem::take(&mut self.hub.port);
        self.check = match lookup.port {
            Ok(cat) => {
                self.hub.port = cat;
                self.check_known()
            }
            Err(err) => {
                let found = known.candidate(self.hub.beta).filter(|r| r.newer(&self.root.version)).cloned();
                self.hub.port = known;
                found.map_or(Check::Failed(err), Check::New)
            }
        };
        // (No answer for the launcher's list is no trouble to tell of: the game's check tells it.)
        self.hub.vista = match lookup.vista {
            Some(Ok(cat)) => cat,
            _ => Catalog::default(),
        };
        if std::mem::take(&mut self.hub.layer_wanted) && self.root.layer.is_none() {
            if self.layer_release().is_some() {
                self.get_layer();
                return;
            }
            let why = match &self.check {
                Check::Failed(e) => format!("{}. {e}", self.tr("No se pudo comprobar el canal", "Falha ao consultar o canal", "Channel check failed")),
                _ => self.tr("La descarga aún no está lista.", "O download ainda não está pronto.", "The download is not ready yet.").to_owned(),
            };
            self.say(why, Kind::Warning);
        }
        let mut releases = Vec::new();
        if let Check::New(r) = &self.check {
            releases.push(r.clone());
        }
        if let Some(r) = self.own_update() {
            releases.push(r.clone());
        }
        releases.retain(|r| !self.skipped(r));
        if let Some(r) = self.to_install_now(&releases) {
            self.begin_update(r, true);
            return;
        }
        if !matches!(self.check, Check::New(_)) {
            self.offer_repair();
        }
        let info = releases
            .iter()
            .map(|r| format!("{}:{}", r.vista, r.tag))
            .collect::<Vec<_>>()
            .join(" ");
        // The dialog takes the window over, so it is for a game's update and comes once for a
        // version, in this window or a later one: after that Home's line beside the version says
        // it. The launcher's own update never raises it (`launcher_card`).
        let game = !self.root.alone && releases.iter().any(|r| !r.vista);
        if game && self.s.get("update_told") != info && self.hub.notice_due(&info) && !self.updating() {
            self.s.set("update_told", info.clone());
            self.hub.notified = Some((info, std::time::Instant::now()));
            let title = if releases.len() == 1 {
                self.tr(
                    "Hay una actualización disponible",
                    "Atualização disponível",
                    "Update available",
                )
            } else {
                self.tr(
                    "Hay actualizaciones disponibles",
                    "Atualizações disponíveis",
                    "Updates available",
                )
            };
            // Said over the page's corner: PLAY is not held up for an update that can wait.
            let versions = releases.iter().filter(|r| !r.vista).map(Release::version_text).collect::<Vec<_>>().join(", ");
            let label = self.tr("Novedades", "Novidades", "What's new");
            // (One of the game's: by its number. Several, or the launcher's own: as before.)
            let says = if releases.len() == 1 && !versions.is_empty() { fmt(self.tr("Ya salió LumeGX {0}", "Saiu o LumeGX {0}", "LumeGX {0} is out"), &[&versions]) } else { format!("{title}: {versions}") };
            self.note_with(says, label, NoteAct::Updates(releases));
        }
    }

    // Keep each action beside its own version, even if both channels have a release.
    fn update_choices(&self, ui: &mut egui::Ui, releases: &[Release]) -> Option<Release> {
        let mut selected = None;
        for r in releases {
            let (name, old) = if r.vista {
                (self.launcher_word(), update::VISTA)
            } else {
                ("LumeGX", self.root.version.as_str())
            };
            egui::Frame::new()
                .fill(c::FIELD())
                .corner_radius(8.)
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new(name).font(head_font(16.)).color(c::INK()));
                            ui.label(
                                RichText::new(format!("{old}   →   {}", r.version_text()))
                                    .font(body())
                                    .color(c::TEXT()),
                            );
                            if r.ready {
                                let how = self.tr(
                                    "Descargar y comprobar el archivo",
                                    "Baixar e conferir o arquivo",
                                    "Download and check the file",
                                );
                                ui.label(RichText::new(format!("{how}{}", size_of_package(r))).font(small()).color(c::SUB()));
                            }
                            // What is new in it, in its first few lines.
                            for line in whats_new(&r.body, matches!(self.lang, Lang::Es | Lang::Pt), true) {
                                ui.add(egui::Label::new(RichText::new(format!("\u{2022}  {line}")).font(desc()).color(c::TEXT())).wrap().selectable(false));
                            }
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if r.ready {
                                ui.add_enabled_ui(
                                    self.root.packaged && self.task.is_none(),
                                    |ui| {
                                        let label = self.tr(
                                            "Actualizar ahora",
                                            "Atualizar agora",
                                            "Update now",
                                        );
                                        if button(ui, label, true, 150., 36.).clicked() {
                                            selected = Some(r.clone());
                                        }
                                    },
                                );
                            } else {
                                self.missing_package(ui);
                            }
                        });
                    });
                });
            ui.add_space(4.);
        }
        selected
    }
    fn missing_package(&self, ui: &mut egui::Ui) {
        ui.small(self.tr(
            "La descarga aún no está lista.",
            "O download ainda não está pronto.",
            "The download is not ready yet.",
        ));
    }
    /// Going back to a backup is asked about; a new version's button names it, and is enough.
    fn confirm_restore(&mut self, r: Release) {
        if self.task.is_some() || !r.ready {
            return;
        }
        let (name, old) = if r.vista {
            (self.launcher_word(), update::VISTA)
        } else {
            ("LumeGX", self.root.version.as_str())
        };
        let to = r.version_text();
        let ask = fmt(
            self.tr(
                "¿Volver a {0} {1}?\n\nPodrás regresar a la {2} más tarde. Tus partidas y ajustes se quedan. El lanzador se vuelve a abrir solo.",
                "Voltar para o {0} {1}?\n\nVocê pode retornar à {2} depois. Seus saves e ajustes ficam. O launcher abre de novo sozinho.",
                "Go back to {0} {1}?\n\nYou can return to {2} later. Your saves and settings stay. The launcher opens again by itself.",
            ),
            &[name, &to, old],
        );
        self.ask(ask, Kind::Question, Then::Update(r));
        let (yes, no) = (fmt(self.tr("Volver a {0}", "Voltar para {0}", "Roll back to {0}"), &[&to]), self.t("b_not_now"));
        self.answers(&yes, Some(no), false);
    }
    /// The updates' part of Game: the version here and a newer one, how they are looked for, and the way
    /// back. What goes on is said in its rows.
    fn updates_part(&mut self, ui: &mut egui::Ui) {
        if std::mem::take(&mut self.hub.jump) {
            self.quick.flash = Some(("updates", std::cell::Cell::new(None)));
        }
        let mut selected = None;
        self.kit_section(ui, self.named(Group::Updates.name()), |app, ui| {
            // (The channel first: the rows it brings or takes away are under it, not under the pointer.)
            app.channel_row(ui);
            app.version_rows(ui, &mut selected);
            app.kit_setting(ui, "update_check");
            app.kit_setting(ui, "auto_install");
            // The releases' notes are read in Community, whole: here, the way there.
            let count = app.hub.port.history.len();
            let value = if count > 0 { fmt(app.tr("{0} versiones", "{0} versões", "{0} releases"), &[&count.to_string()]) } else { String::new() };
            let note = app.tr("Se abre en la pestaña Comunidad.", "Abre na aba Comunidade.", "Opens the Community tab.");
            if app.kit_row(ui, KitRow { id: "history", glyph: "\u{e8fd}", name: app.entry_name("history"), note, value: &value, ctl: Ctl::Right, ..KitRow::default() }).clicked {
                (app.page, app.news.tab, app.news.kind) = (7, 1, 0);
                app.news.reset();
            }
            let (id, glyph, name, note) = app.more_says(More::Back);
            let kept = app.hub.backup.as_ref().or(app.hub.vista_backup.as_ref()).map_or_else(|| app.tr("Aún ninguna", "Nenhuma ainda", "None yet").to_owned(), Release::version_text);
            app.pop_row(ui, More::Back, KitRow { id, glyph, name, note, value: &kept, ..KitRow::default() });
            // The launcher's own channel: there once it has a release of its own. Until then there is
            // nothing to say, and "no releases" is not an error to show.
            if app.hub.vista.candidate(false).is_some() {
                let (id, glyph, name, note) = app.more_says(More::Notes);
                app.pop_row(ui, More::Notes, KitRow { id, glyph, name, note, value: update::VISTA, ..KitRow::default() });
            }
        });
        if self.hub.port.fallback {
            ui.add(egui::Label::new(RichText::new(self.tr(
                "Consulta alternativa de GitHub. Las notas completas se abren en el navegador.",
                "Consulta alternativa do GitHub. Abra as notas completas no navegador.",
                "Using the public GitHub feed. Open the full notes in your browser.",
            )).font(desc()).color(c::SUB())).wrap());
        }
        if let Some(r) = selected {
            self.begin_update(r, false);
        }
    }
    fn new_files(&self) -> &'static str {
        self.tr("La misma versión, con archivos nuevos", "A mesma versão, com arquivos novos", "The same version, with new files")
    }
    /// Whether an update can be looked for or begun now.
    fn can_update(&self) -> bool {
        self.root.packaged && self.task.is_none() && !matches!(self.check, Check::Checking(_))
    }
    /// The version installed, with the look for a newer one; under it, what there is to install, what is
    /// under way, and what went wrong: each a row with its own button.
    fn version_rows(&mut self, ui: &mut egui::Ui, selected: &mut Option<Release>) {
        let wait = !self.can_update();
        let updating = self.updating();
        let latest = self.hub.port.candidate(self.hub.beta).map(Release::version_text);
        let status = match &self.check {
            Check::Dev => self.t("upd_dev").to_owned(),
            Check::Idle => self.tr("Búsqueda manual", "Busca manual", "Manual check").to_owned(),
            Check::Checking(_) => self.t("upd_checking").to_owned(),
            Check::Latest if latest.is_some_and(|v| v != self.root.version) => self.tr("Tu versión es más reciente. Se conservará.", "Sua versão é mais recente e será mantida.", "Your version is newer and will be kept.").to_owned(),
            Check::Latest => self.tr("Estás al día", "Tudo atualizado", "Up to date").to_owned(),
            Check::Failed(e) => format!("{}. {e}", self.tr("No se pudo comprobar el canal", "Falha ao consultar o canal", "Channel check failed")),
            Check::New(_) if self.root.alone => self.t("m_no_layer").to_owned(),
            Check::New(_) => self.tr("La versión que tienes.", "A versão que você tem.", "The version you have.").to_owned(),
        };
        let told = match &self.check {
            _ if updating => None,
            _ if self.hub.cancelled => Some(self.tr("Actualización cancelada. No cambió nada.", "Atualização cancelada. Nada mudou.", "Update cancelled. Nothing was changed.").to_owned()),
            // It ran and opened the launcher again, and the folder is where it was.
            Check::New(r) if !r.again && self.hub.updated && self.done(r) => Some(fmt(self.tr("La actualización terminó, pero esta carpeta sigue en la versión {0}.", "A atualização terminou, mas esta pasta continua na versão {0}.", "The update finished, but this folder is still at version {0}."), &[&self.root.version])),
            _ if self.hub.updated => Some(fmt(self.tr("Actualizado a la versión {0}", "Atualizado para a versão {0}", "Updated to version {0}"), &[&self.root.version])),
            _ => None,
        };
        let name = self.root.installed();
        let own = format!("{} {}", self.launcher_word(), update::VISTA);
        let row = KitRow { id: "updates", glyph: "\u{e896}", name: &name, note: told.as_deref().unwrap_or(&status), also: (&own, false), ctl: Ctl::Button(self.t("b_check")), wait, ..KitRow::default() };
        if self.kit_row(ui, row).clicked {
            self.start_check();
        }
        if updating && let Some(task) = &self.task {
            let progress = task.progress.lock().map(|s| s.clone()).unwrap_or_default();
            // Once it moves files it has to end.
            let open = !crate::recovery::moving() && !crate::recovery::cancelled();
            let row = KitRow { id: "updating", glyph: "\u{e895}", name: self.tr("Actualizando", "Atualizando", "Updating"), note: &progress, ctl: Ctl::Button(self.tr("Cancelar", "Cancelar", "Cancel")), wait: !open, ..KitRow::default() };
            if self.kit_row(ui, row).clicked {
                crate::recovery::cancel();
            }
            return;
        }
        let failed = self.hub.failed.clone();
        // What there is to install: the game's, then the launcher's own.
        let game = if let Check::New(r) = &self.check { Some(r.clone()) } else { None };
        let own = self.own_update().cloned();
        for r in [game, own].into_iter().flatten().filter(|r| failed.as_ref().is_none_or(|(bad, _)| bad.tag != r.tag || bad.vista != r.vista)) {
            let name = format!("{} {}", if r.vista { self.launcher_word() } else { "LumeGX" }, r.version_text());
            let note = if r.again {
                format!("{}{}", self.new_files(), size_of_package(&r))
            } else if !r.ready {
                self.tr("La descarga aún no está lista.", "O download ainda não está pronto.", "The download is not ready yet.").to_owned()
            } else if self.skipped(&r) {
                self.tr("Omitiste esta versión. Aún puedes instalarla aquí.", "Você pulou esta versão. Ainda dá para instalar por aqui.", "You skipped this version. It can still be installed here.").to_owned()
            } else {
                format!("{}{}", self.tr("Nueva versión disponible", "Nova versão disponível", "New release available"), size_of_package(&r))
            };
            let ctl = if r.ready { Ctl::Main(self.tr("Actualizar ahora", "Atualizar agora", "Update now")) } else { Ctl::Plain };
            let id = if r.vista { "update_own" } else { "update_new" };
            if self.kit_row(ui, KitRow { id, glyph: "\u{e896}", name: &name, note: &note, ctl, wait, ..KitRow::default() }).clicked {
                *selected = Some(r);
            }
        }
        if let Some((r, why)) = failed {
            let name = format!("{} {}", if r.vista { self.launcher_word() } else { "LumeGX" }, r.version_text());
            let note = fmt(self.t("m_update_bad"), &[&why]);
            let retry = Ctl::Main(self.tr("Reintentar", "Tentar de novo", "Retry"));
            if self.kit_row(ui, KitRow { id: "update_failed", glyph: "\u{e7ba}", tone: Some(Mark::Fix.ink()), name: &name, note: &note, ctl: retry, wait: self.task.is_some(), ..KitRow::default() }).clicked {
                *selected = Some(r);
            }
            if self.kit_row(ui, KitRow { id: "update_logs", glyph: "\u{e8a5}", name: self.tr("Abrir la carpeta de registros", "Abrir a pasta de registros", "Open the logs folder"), ctl: Ctl::Button(self.t("b_open")), ..KitRow::default() }).clicked {
                self.tool("logs");
            }
        }
        if self.hub.damaged
            && !matches!(self.check, Check::New(_))
            && let Some(r) = self.same_version()
        {
            let name = if self.hub.mixed.is_some() {
                self.tr("Esta instalación tiene archivos de dos versiones", "Esta instalação tem arquivos de duas versões", "This installation has files of two releases")
            } else {
                self.tr("Faltan archivos en esta instalación", "Faltam arquivos nesta instalação", "Files are missing from this installation")
            };
            if self.kit_row(ui, KitRow { id: "repair", glyph: "\u{e7ba}", tone: Some(Mark::Fix.ink()), name, ctl: Ctl::Main(self.tr("Reparar", "Reparar", "Repair")), wait, ..KitRow::default() }).clicked {
                *selected = Some(r);
            }
        }
    }
    /// Which releases are looked for, and the newest among them.
    fn channel_row(&mut self, ui: &mut egui::Ui) {
        let names = [self.tr("Estable", "Estável", "Stable"), self.tr("Estable + betas", "Estável + betas", "Stable + betas")];
        // Its row keeps its height: the newest known stays while it is looked for again.
        let note = match self.hub.port.candidate(self.hub.beta) {
            Some(r) => fmt(self.tr("La más nueva: {0}", "A mais nova: {0}", "Newest: {0}"), &[&r.version_text()]),
            None => self.t("upd_checking").to_owned(),
        };
        let row = KitRow { id: "channel", glyph: BRANCH, name: self.entry_name("channel"), note: &note, wait: !self.can_update(), ..KitRow::default() };
        let Some(to) = self.kit_pick(ui, row, &names, usize::from(self.hub.beta)) else { return };
        match std::fs::write(self.root.dir.join("LumeVista.channel"), if to == 1 { "beta" } else { "stable" }) {
            Ok(()) => {
                self.hub.beta = to == 1;
                // One list holds the stable releases and the betas: what the last look found answers for
                // the other channel at once. Only the short list GitHub gives without its API is by channel.
                if self.hub.port.history.is_empty() || self.hub.port.fallback {
                    self.start_check();
                } else {
                    self.check = self.check_known();
                }
            }
            Err(e) => self.say(e.to_string(), Kind::Warning),
        }
    }
    /// The versions kept on this PC to go back to.
    fn back_pop(&mut self, ui: &mut egui::Ui) {
        let kept: Vec<Release> = [&self.hub.backup, &self.hub.vista_backup].into_iter().flatten().cloned().collect();
        let (_, _, title, note) = self.more_says(More::Back);
        self.pop_title(ui, title, if kept.is_empty() {
            self.tr("La primera actualización creará una copia local para volver a la versión anterior.", "A primeira atualização criará uma cópia local para voltar à versão anterior.", "The first update will create a local backup so you can return to the previous version.")
        } else {
            note
        });
        self.quick.first_row = false;
        for r in kept {
            let name = format!("{} {}", if r.vista { self.launcher_word() } else { "LumeGX" }, r.version_text());
            // Named for what it does: the version it goes back to.
            let label = fmt(self.tr("Volver a {0}", "Voltar para {0}", "Roll back to {0}"), &[&r.version_text()]);
            let (id, folder) = if r.vista { ("rollback_own", "backup_own") } else { ("rollback", "backup") };
            let note = self.tr("Guardada en este PC.", "Guardada neste PC.", "A copy is kept on this PC.");
            if self.kit_row(ui, KitRow { id, glyph: "\u{e777}", name: &name, note, ctl: Ctl::Button(&label), wait: self.task.is_some() || matches!(self.check, Check::Checking(_)), ..KitRow::default() }).clicked {
                self.confirm_restore(r.clone());
            }
            if let Some(path) = &r.restore {
                let path = path.display().to_string();
                if self.kit_row(ui, KitRow { id: folder, glyph: "\u{e8b7}", name: self.tr("Ver copia", "Ver cópia", "Show backup"), note: &path, ctl: Ctl::Button(self.t("b_open")), ..KitRow::default() }).clicked {
                    paths::open(&path);
                }
            }
        }
    }
    /// What the launcher's own newest release brought.
    fn notes_pop(&mut self, ui: &mut egui::Ui) {
        self.pop_title(ui, &format!("{} {}", self.launcher_word(), update::VISTA), "");
        let Some(r) = self.hub.vista.candidate(false).cloned() else { return };
        egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 0)).show(ui, |ui| self.release_notes(ui, &r));
    }
    fn release_notes(&self, ui: &mut egui::Ui, r: &Release) {
        let ver = r.version_text();
        let lane = if r.beta() {
            "BETA"
        } else {
            self.tr("ESTABLE", "ESTÁVEL", "STABLE")
        };
        let repo = if r.vista {
            update::PUBLISHER.unwrap_or_default()
        } else {
            "gabztoo/LumeGX-RDNA1"
        };
        let url = format!("https://github.com/{repo}/releases/tag/{}", r.tag);
        let summary=match ver.as_str(){
 "3.1.0" if r.vista => self.tr("Laboratorio de la comunidad con pruebas opcionales en una carpeta separada.","Laboratório da comunidade com testes opcionais em uma pasta separada.","Community Lab with optional trials in a separate folder."),
 "3.0.4" if r.vista => self.tr("Actualiza desde el aviso, omite la introducción en Juego y pega texto con Ctrl+V.","Atualize pelo aviso, pule a introdução em Jogo e cole texto com Ctrl+V.","Update from the notification, skip the intro on the Game tab and paste text with Ctrl+V."),
 "3.0.3" if r.vista => self.tr("Distintivos para novedades y mejoras en cada pestaña.", "Destaques para novidades e melhorias em cada aba.", "Highlights for new and updated controls in each tab."),
 "3.0.2" if r.vista => self.tr("Controles de la Beta 2 y comprobación de actualizaciones cada hora.","Controles da Beta 2 e verificação de atualizações a cada hora.","Beta 2 controls and hourly update checks."),
 _ if r.vista => "",
 "1.0.8-beta.2"=>self.beta2_summary(),
 "1.0.8-beta.1"=>self.tr("Reutiliza memoria, reduce llamadas a Direct3D 12 y mejora la visibilidad en interiores.","Reutiliza memória, reduz chamadas ao Direct3D 12 e melhora a visibilidade em interiores.","Reuses memory, reduces Direct3D 12 calls and improves indoor visibility."),
 "1.0.7"=>self.tr("Corrige fallos de la GPU al activar los reflejos de los espejos en interiores.","Corrige falhas da GPU ao ativar reflexos de espelhos em interiores.","Fixes GPU crashes when activating mirror reflections indoors."),
 "1.0.6"=>self.tr("Mejora la recuperación cuando se llena la VRAM al cambiar los ajustes con F10.","Melhora a recuperação quando a VRAM fica cheia ao mudar opções no F10.","Improves recovery when F10 changes fill video memory."),
 "1.0.5"=>self.tr("Corrige cierres repetidos en interiores de la primera misión.","Corrige falhas recorrentes nos interiores da primeira missão.","Fixes recurring crashes indoors in the first mission."),
 "1.0.4"=>self.tr("Corrige los bloques oscuros sobre el agua por la noche.","Corrige blocos escuros sobre a água à noite.","Fixes dark blocks on water at night."),
 "1.0.3"=>self.tr("Adapta los iconos al mando o al teclado al iniciar.","Adapta os ícones ao controle ou teclado ao iniciar.","Selects keyboard or controller icons at startup."),
 "1.0.2"=>self.tr("Añade DLSS mediante HelixSR en Radeon RX 5000.","Adiciona DLSS via HelixSR nas Radeon RX 5000.","Adds DLSS via HelixSR on Radeon RX 5000."),
 "1.0.1"=>self.tr("Permite reasignar teclas con F10 y elegir perfiles de teclado.","Permite remapear teclas no F10 e escolher perfis de teclado.","Supports F10 key remapping and keyboard profiles."),
 "1.0.0"=>self.tr("Primera versión con lanzador nativo y controles de teclado y ratón.","Primeira versão com launcher nativo e controles de teclado e mouse.","First release with native launcher and keyboard and mouse controls."),
 _=>"",
 };
        egui::Frame::new()
            .fill(c::CARD())
            .corner_radius(10)
            .inner_margin(12)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("v{ver}")).font(strong()));
                    ui.label(
                        RichText::new(lane)
                            .color(if r.beta() { c::CORAL() } else { c::GOOD() })
                            .font(small()),
                    );
                    ui.label(RichText::new(&r.date).font(small()).color(c::SUB()));
                    if web_link(ui, "GitHub").clicked() {
                        paths::open(&url)
                    }
                    let lang = if self.lang == Lang::Pt { "pt" } else { self.lang.code() };
                    // (The notes are written in English: nothing to translate for who reads it.)
                    if self.lang != Lang::En && web_link(ui, self.tr("Traducir notas", "Traduzir notas", "Translate notes"))
                        .on_hover_text("Google Translate")
                        .clicked()
                    {
                        paths::open(&format!(
                            "https://translate.google.com/translate?sl=auto&tl={lang}&u={url}"
                        ));
                    }
                });
                if !summary.is_empty() {
                    ui.label(RichText::new(summary).font(desc()).color(c::SUB()));
                }
                if !r.body.is_empty() {
                    let body = crate::notes::part(&r.body, matches!(self.lang, Lang::Es | Lang::Pt));
                    ui.push_id((&url, ui.next_auto_id()), |ui| {
                        egui::CollapsingHeader::new(self.tr(
                            "Notas originales",
                            "Notas originais",
                            "Original notes",
                        ))
                        .default_open(summary.is_empty())
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(f32::INFINITY)
                                .show(ui, |ui| {
                                    show_notes(ui, body, self.lang, self.s.get("extra"));
                                });
                        });
                    });
                }
            });
    }
}

fn size_of_package(r: &Release) -> String {
    if r.bytes > 0 { format!(" · {:.1} MB", r.bytes as f64 / 1048576.) } else { String::new() }
}
/// What a release's notes ask of the launcher: variables for the Environment variables' field, or a page of
/// text to read here.
#[derive(Clone)]
enum NotesAsk {
    Add(String),
    Read(String),
}
const NOTES_ASK: &str = "vista_notes_ask";

/// A page of text a release's notes led to: where it is, its file's name, and its text once it is here.
struct Reader {
    url: String,
    name: String,
    got: std::sync::Arc<std::sync::Mutex<Option<Result<String, String>>>>,
    text: Option<Result<String, String>>,
}
/// How much of such a page is drawn: the rest is a press away, in the browser.
const READER_MOST: usize = 120_000;

/// Where the plain text of the Markdown file at `url` is: GitHub's page of a file, and its plain files, only.
fn md_raw(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next()?;
    if !path.to_ascii_lowercase().ends_with(".md") {
        return None;
    }
    if let Some(rest) = path.strip_prefix("https://github.com/") {
        let mut parts = rest.splitn(4, '/');
        let (owner, repo, kind, file) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        return matches!(kind, "blob" | "raw").then(|| format!("https://raw.githubusercontent.com/{owner}/{repo}/{file}"));
    }
    path.starts_with("https://raw.githubusercontent.com/").then(|| path.to_owned())
}

/// The variables a piece of code in the notes sets, where it is nothing else: `LARP_A=1`, `LARP_A=1; LARP_B=0`.
fn code_variables(code: &str) -> Vec<(String, String)> {
    let pieces = code.split(';').filter(|p| !p.trim().is_empty()).count();
    let got: Vec<_> = crate::play::extra_variables(code).map(|(n, v)| (n, v.to_owned())).collect();
    if got.len() != pieces || got.iter().any(|(_, v)| v.is_empty() || v.contains(char::is_whitespace)) { Vec::new() } else { got }
}

fn notes_word(lang: Lang, es: &'static str, pt: &'static str, en: &'static str) -> &'static str {
    match lang {
        Lang::Es => es,
        Lang::Pt => pt,
        Lang::En => en,
        later => crate::texts::inline(later, en),
    }
}

/// A small button in what opens under a piece of code.
fn notes_button(ui: &mut egui::Ui, words: &str, main: bool) -> bool {
    let galley = ui.painter().layout_no_wrap(words.to_owned(), face("semibold", 12.5), if main { Color32::WHITE } else { c::INK() });
    let (r, res) = ui.allocate_exact_size(galley.size() + vec2(22., 12.), Sense::click());
    let lit = ease_hover(&res);
    let ground = if main { c::CORAL().gamma_multiply(0.82).lerp_to_gamma(c::CORAL(), lit) } else { c::FIELD().lerp_to_gamma(c::FIELD_HOVER(), lit) };
    ui.painter().rect_filled(r, 7., ground);
    ui.painter().galley(r.center() - galley.size() / 2., galley, Color32::WHITE);
    res.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// What a piece of code in the notes offers, under it, with a press: into the Environment variables' field where
/// it is a variable (said once done, and where it is there already), and onto the clipboard.
fn code_menu(res: &egui::Response, code: &str, lang: Lang, extra: &str) {
    let ctx = res.ctx.clone();
    let vars = code_variables(code);
    let (added, copied) = (res.id.with("added"), res.id.with("copied"));
    let _dark = dark_look();
    egui::Popup::menu(res).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).frame(menu_frame().inner_margin(10)).show(|ui| {
        ui.spacing_mut().item_spacing = vec2(8., 6.);
        let now = |name: &str| crate::play::extra_variables(extra).filter(|(n, _)| n == name).last().map(|(_, v)| v.to_owned());
        let other: Vec<String> = vars.iter().filter_map(|(n, v)| now(n).filter(|w| w != v).map(|w| format!("{n}={w}"))).collect();
        ui.horizontal(|ui| {
            if !vars.is_empty() {
                if vars.iter().all(|(n, v)| now(n).as_deref() == Some(v)) {
                    let just = ctx.data(|d| d.get_temp::<bool>(added)).unwrap_or(false);
                    ui.label(RichText::new("\u{e73e}").font(icon(10.5)).color(c::GOOD()));
                    let words = if just {
                        notes_word(lang, "Añadida a las variables de entorno", "Adicionada às variáveis de ambiente", "Added to environment variables")
                    } else {
                        notes_word(lang, "Ya está en las variables de entorno", "Já está nas variáveis de ambiente", "Already in environment variables")
                    };
                    ui.label(RichText::new(words).font(face("semibold", 12.5)).color(c::INK()));
                } else if notes_button(ui, notes_word(lang, "Añadir a las variables de entorno", "Adicionar às variáveis de ambiente", "Add to environment variables"), true) {
                    ctx.data_mut(|d| {
                        d.insert_temp(added, true);
                        d.insert_temp(egui::Id::unique(NOTES_ASK), Some(NotesAsk::Add(code.to_owned())));
                    });
                }
            }
            let done = ctx.data(|d| d.get_temp::<bool>(copied)).unwrap_or(false);
            if notes_button(ui, if done { notes_word(lang, "Copiado", "Copiado", "Copied") } else { notes_word(lang, "Copiar", "Copiar", "Copy") }, false) {
                ctx.copy_text(code.to_owned());
                ctx.data_mut(|d| d.insert_temp(copied, true));
            }
        });
        if !other.is_empty() {
            // (What the player set stays in sight until it is replaced.)
            ui.label(RichText::new(fmt(notes_word(lang, "Sustituye a {0}", "Substitui {0}", "Replaces {0}"), &[&other.join("; ")])).font(desc()).color(c::SUB()));
        }
    });
    if !egui::Popup::is_id_open(&ctx, egui::Popup::default_response_id(res)) && ctx.data(|d| d.get_temp::<bool>(copied).is_some() || d.get_temp::<bool>(added).is_some()) {
        ctx.data_mut(|d| {
            d.remove::<bool>(copied);
            d.remove::<bool>(added);
        });
    }
}

impl App {
    /// What the notes asked for in this frame.
    fn notes_asked(&mut self, ctx: &egui::Context) {
        let Some(ask) = ctx.data_mut(|d| d.remove_temp::<Option<NotesAsk>>(egui::Id::unique(NOTES_ASK))).flatten() else { return };
        match ask {
            NotesAsk::Add(code) => {
                let mut extra = self.s.get("extra").to_owned();
                for (name, value) in code_variables(&code) {
                    extra = play::with_variable(&extra, &name, &value);
                }
                self.s.set("extra", extra);
            }
            NotesAsk::Read(url) => {
                let Some(raw) = md_raw(&url) else { return paths::open(&url) };
                let got = std::sync::Arc::new(std::sync::Mutex::new(None));
                let (to, wake) = (got.clone(), ctx.clone());
                let name = raw.rsplit('/').next().unwrap_or_default().replace("%20", " ");
                std::thread::spawn(move || {
                    let answer = match larp_net::text_from(&raw, &["raw.githubusercontent.com"]) {
                        Ok((200, text)) => Ok(text),
                        Ok((status, _)) => Err(status.to_string()),
                        Err(e) => Err(format!("{e:#}")),
                    };
                    if let Ok(mut to) = to.lock() {
                        *to = Some(answer);
                    }
                    wake.request_repaint();
                });
                self.quick.reader = Some(Reader { url, name, got, text: None });
            }
        }
    }
    /// The page of text the notes led to, over the window: read here, with the way to the browser beside its
    /// name. Escape, its cross or a press beside it puts it away.
    fn reader(&mut self, ctx: &egui::Context) {
        let Some(mut r) = self.quick.reader.take() else { return };
        if r.text.is_none() {
            r.text = r.got.lock().ok().and_then(|mut got| got.take());
        }
        let screen = ctx.content_rect();
        let wide = (screen.width() - 160.).min(820.);
        let (lang, extra) = (self.lang, self.s.get("extra").to_owned());
        let _dark = dark_look();
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("vista_reader")).frame(pop_frame().inner_margin(egui::Margin::symmetric(20, 16))).backdrop_color(Color32::from_black_alpha(150)).show(ctx, |ui| {
            ui.set_width(wide);
            ui.horizontal(|ui| {
                ui.label(RichText::new(&r.name).font(face("semibold", 17.)).color(c::INK()));
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    let (x, res) = ui.allocate_exact_size(vec2(28., 28.), Sense::click());
                    let lit = ease_hover(&res);
                    ui.painter().rect_filled(x, 7., c::FIELD_HOVER().gamma_multiply(lit));
                    center(ui.painter(), x.center(), "\u{e711}", icon(10.), c::SUB().lerp_to_gamma(c::INK(), lit));
                    close = res.clicked();
                    ui.add_space(6.);
                    if ui.link(RichText::new(notes_word(lang, "Abrir en el navegador", "Abrir no navegador", "Open in browser")).font(desc()).color(c::CORAL())).clicked() {
                        paths::open(&r.url);
                    }
                });
            });
            ui.add_space(4.);
            ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), Stroke::new(1., c::haze(26)));
            ui.add_space(10.);
            match &r.text {
                None => drop(ui.label(RichText::new(notes_word(lang, "Cargando…", "Carregando…", "Loading…")).font(desc()).color(c::SUB()))),
                Some(Err(_)) => drop(ui.label(RichText::new(notes_word(lang, "No se pudo cargar esta página.", "Não foi possível carregar esta página.", "Could not load this page.")).font(desc()).color(c::SUB()))),
                Some(Ok(text)) => {
                    // (A long one is cut at a line's end.)
                    let cut_at = if text.len() > READER_MOST { text[..text.floor_char_boundary(READER_MOST)].rfind('\n') } else { None };
                    // As high as its text, up to most of the window. (Said both ways: the window it stands in is as high
                    // as it was while it said "Loading", and a list that scrolls takes 64 points of that and no more.)
                    let most = (screen.height() - 220.).max(120.);
                    egui::ScrollArea::vertical().max_height(most).min_scrolled_height(most).auto_shrink([false, true]).show(ui, |ui| {
                        ui.set_width(wide - 16.);
                        show_notes(ui, cut_at.map_or(text.as_str(), |n| &text[..n]), lang, &extra);
                        if cut_at.is_some() {
                            ui.add_space(8.);
                            ui.label(RichText::new(notes_word(lang, "El resto está en el navegador.", "O resto está no navegador.", "The rest is in the browser.")).font(desc()).color(c::SUB()));
                        }
                        ui.add_space(8.);
                    });
                }
            }
        });
        if !(close || modal.should_close()) && self.quick.reader.is_none() {
            self.quick.reader = Some(r);
        }
    }
}

/// A release's notes, drawn as GitHub does: headings, lists, bold, code and links. Their words can be
/// selected and copied; a piece of code opens what it offers ([`code_menu`]), and a link to a Markdown file is
/// read in the launcher.
fn show_notes(ui: &mut egui::Ui, body: &str, lang: Lang, extra: &str) {
    crate::rtl::as_written(ui, body, |ui| notes_lines(ui, body, lang, extra));
}
fn notes_lines(ui: &mut egui::Ui, body: &str, lang: Lang, extra: &str) {
    use crate::notes::{Bit, Kind, bits, lines};
    ui.style_mut().interaction.selectable_labels = true;
    let line = |ui: &mut egui::Ui, text: &str, head: bool| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            for bit in bits(text) {
                let rich = |t: &str| RichText::new(t).font(if head { head_font(14.) } else { desc() }).color(if head { c::INK() } else { c::TEXT() });
                match bit {
                    Bit::Text(t) => drop(ui.label(rich(t))),
                    Bit::Bold(t) => drop(ui.label(rich(&t.replace('`', "")).font(if head { head_font(14.) } else { face("semibold", 12.7) }).color(c::INK()))),
                    Bit::Code(t) => {
                        let res = ui.add(egui::Label::new(rich(t).color(c::CORAL())).selectable(false).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
                        if res.hovered() || egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&res)) {
                            ui.painter().hline(res.rect.x_range(), res.rect.bottom() - 1., Stroke::new(1., c::CORAL().gamma_multiply(0.7)));
                        }
                        code_menu(&res, t, lang, extra);
                    }
                    Bit::Link(t, url) => {
                        if ui.link(rich(&t.replace("**", "")).color(c::CORAL()).underline()).on_hover_text(url).clicked() {
                            // A Markdown file is read here; anything else is the browser's.
                            if md_raw(url).is_some() {
                                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique(NOTES_ASK), Some(NotesAsk::Read(url.to_owned()))));
                            } else {
                                paths::open(url);
                            }
                        }
                    }
                }
            }
        });
    };
    // Else a line's first row is as tall as a button.
    ui.spacing_mut().interact_size.y = 0.;
    for (i, (kind, text)) in lines(body).into_iter().enumerate() {
        match kind {
            Kind::Head => {
                if i > 0 {
                    ui.add_space(8.);
                }
                line(ui, text, true);
            }
            Kind::Text => line(ui, text, false),
            Kind::Item { depth, number } => {
                ui.horizontal_top(|ui| {
                    ui.add_space(6. + 14. * f32::from(depth));
                    let mark = number.map_or_else(|| "•".to_owned(), |n| format!("{n}."));
                    ui.label(RichText::new(mark).font(desc()).color(c::SUB()));
                    ui.vertical(|ui| line(ui, text, false));
                });
            }
        }
    }
}

#[cfg(test)]
mod recurring_checks {
    use super::*;
    #[test]
    fn checks_when_enabled_then_waits_an_hour() {
        let mut hub = Hub::default();
        assert!(hub.check_due());
        let now = std::time::Instant::now();
        hub.checked = Some(now);
        assert!(!hub.check_due());
        hub.checked = Some(now - std::time::Duration::from_secs(3601));
        assert!(hub.check_due());
    }
    #[test]
    fn a_check_with_no_answer_is_made_again_within_minutes() {
        let ago = |s| Some(std::time::Instant::now() - std::time::Duration::from_secs(s));
        for (failures, wait) in [(1, 120), (2, 300), (3, 900), (40, 900)] {
            let hub = |s| Hub { failures, checked: ago(s), ..Default::default() };
            assert!(!hub(wait - 5).check_due() && hub(wait + 5).check_due(), "{failures}");
        }
    }
    #[test]
    fn a_notice_put_off_comes_back_the_next_day() {
        let mut hub = Hub::default();
        assert!(hub.notice_due("a"));
        hub.notified = Some(("a".into(), std::time::Instant::now()));
        assert!(!hub.notice_due("a") && hub.notice_due("b"));
        hub.notified = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(24 * 3600 + 1)).map(|t| ("a".into(), t));
        assert!(hub.notice_due("a"));
    }
}

#[cfg(test)]
mod notification_tests {
    use super::*;

    /// Gone back from a fix whose tag has no "v": it does not install itself again.
    #[test]
    fn a_version_gone_back_from_is_known_however_its_tag_is_written() {
        let (mut app, _) = notice("en", None, None);
        app.game_was_running = false;
        app.dialogs.clear();
        app.s.set("auto_install", "on");
        let r = update::from_tag("1.0.18-hotfix").unwrap();
        app.root.version = r.version_text();
        let mut back = update::from_tag("1.0.18").unwrap();
        back.restore = Some(PathBuf::new());
        app.installed(&back);
        app.root.version = back.version_text();
        let allowed: Vec<_> = [r].into_iter().filter(|r| !app.skipped(r)).collect();
        assert!(app.to_install_now(&allowed).is_none(), "{:?}: {allowed:?}", app.s.get("update_skip"));
        assert!(!app.skipped(&update::from_tag("1.0.18-hotfix2").unwrap()), "the next fix is another one");
    }

    /// The launcher was updated and its restart put off: the same update is not offered again, the next one is.
    #[test]
    fn a_launcher_that_waits_for_its_restart_is_not_offered_again() {
        let (mut app, _) = notice("en", None, Some(true));
        let rel = app.launcher_offer().unwrap();
        let dir = std::env::temp_dir().join(format!("vista-put-off-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("bin/shader-replace/a")).unwrap();
        std::fs::write(dir.join("VERSION"), "1.0.17").unwrap();
        std::fs::write(dir.join("bin/larp.exe"), "x").unwrap();
        app.root = Root::at(&dir);
        app.installed(&rel);
        app.take_in(false);
        app.hub.restart = None;
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(app.launcher_offer().is_none() && app.own_update().is_none() && app.offers().is_empty());
        app.hub.vista.history.insert(0, Release { vista: true, ..update::from_tag("v9.0.1").unwrap() });
        assert_eq!(app.launcher_offer().map(|r| r.tag), Some("v9.0.1".into()));
    }

    /// A launcher that stands alone was updated and its restart put off: LumeGX can still be got for its folder.
    #[test]
    fn a_launcher_alone_stays_one_after_its_own_update() {
        let (mut app, _) = notice("en", None, Some(true));
        let rel = app.launcher_offer().unwrap();
        let dir = std::env::temp_dir().join(format!("vista-alone-defer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(paths::LAUNCHER_EXE), "fixture").unwrap();
        app.root = Root::here(&dir);
        assert!(app.root.alone && app.root.packaged);
        app.installed(&rel);
        app.take_in(false);
        app.hub.restart = None;
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(app.root.alone && app.root.packaged, "{:?}", app.root);
    }

    fn notice(lang: &str, port: Option<bool>, vista: Option<bool>) -> (App, egui::Context) {
        let mut root =
            Root::at(&std::env::temp_dir().join(format!("vista-alert-{}", std::process::id())));
        root.packaged = true;
        root.version = "1.0.8-beta.2".into();
        let mut app = App::new(root, Some(lang.into()), None);
        let catalog = |ready: Option<bool>, vista| Catalog {
            history: ready
                .into_iter()
                .map(|ready| {
                    let mut r = update::from_tag(if vista { "v9.0.0" } else { "v2.0.0" }).unwrap();
                    r.vista = vista;
                    r.ready = ready;
                    r
                })
                .collect(),
            fallback: false,
        };
        app.on_catalog(Lookup {
            port: Ok(catalog(port, false)),
            vista: Some(Ok(catalog(vista, true))),
        });
        // (Said in passing first; its button brings the choice up.)
        app.press_note(0);
        let ctx = egui::Context::default();
        fonts(&ctx);
        style(&ctx);
        (app, ctx)
    }

    fn frame(app: &mut App, ctx: &egui::Context, events: Vec<egui::Event>) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(area(0., 0., 900., 560.)),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |_| {
            if let Some(action) = app.show_dialog(ctx) {
                // Kept to be looked at: run, it would fetch the package.
                if matches!(action, Then::Update(_)) {
                    app.dialogs.push_front(Dialog { text: String::new(), kind: Kind::Info, ask: Ask::Ok, yes: action, no: Then::Nothing, three: None, labels: None, danger: false, over: None, from: None, ticks: Vec::new(), more: None });
                } else {
                    app.run(action, ctx);
                }
            }
        });
        out.textures_delta.clear();
        out
    }

    fn positions(app: &mut App, ctx: &egui::Context, label: &str) -> Vec<Pos2> {
        for _ in 0..3 {
            frame(app, ctx, vec![]);
        }
        frame(app, ctx, vec![])
            .shapes
            .into_iter()
            .filter_map(|s| {
                if let egui::Shape::Text(t) = s.shape
                    && t.galley.text() == label
                {
                    let pos = t.visual_bounding_rect().center();
                    assert!(s.clip_rect.contains(pos));
                    return Some(pos);
                }
                None
            })
            .collect()
    }

    fn click(app: &mut App, ctx: &egui::Context, pos: Pos2) {
        frame(app, ctx, vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(
                app,
                ctx,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
    }

    /// The notice of a new launcher calls it the launcher, in every language.
    #[test]
    fn the_launcher_is_called_the_launcher() {
        for lang in ["es", "en", "pt", "fr", "pl", "ru", "de", "tr", "zh-cn", "zh-tw"] {
            let (mut app, ctx) = notice(lang, Some(true), Some(true));
            let word = app.launcher_word();
            assert!(!positions(&mut app, &ctx, word).is_empty(), "{lang}: {word}");
            assert!(positions(&mut app, &ctx, "Vista").is_empty(), "{lang}");
            assert!(lang == "en" || lang == "pt" || lang == "pl" || lang == "de" || word != "Launcher", "{lang} has a word of its own");
        }
    }

    #[test]
    fn click_starts_only_the_selected_package() {
        for (lang, label, port, vista, index, launcher) in [
            ("es", "Actualizar ahora", Some(true), None, 0, false),
            ("en", "Update now", Some(true), Some(true), 1, true),
            ("es", "Actualizar ahora", Some(true), Some(true), 0, false),
            ("es", "Actualizar ahora", Some(false), Some(true), 0, true),
        ] {
            let (mut app, ctx) = notice(lang, port, vista);
            let targets = positions(&mut app, &ctx, label);
            assert_eq!(
                targets.len(),
                usize::from(port == Some(true)) + usize::from(vista == Some(true))
            );
            click(&mut app, &ctx, targets[index]);
            assert!(
                matches!(&app.dialogs.front().unwrap().yes, Then::Update(r) if r.vista == launcher && r.ready)
            );
            assert!(app.task.is_none());
        }
    }

    #[test]
    fn the_launchers_own_update_raises_no_dialog_and_is_told_of_once_for_a_games() {
        // The launcher's alone: Home's line offers it, until it is put away.
        let (mut app, _ctx) = notice("pt", None, Some(true));
        assert!(app.dialogs.is_empty());
        let offered = app.launcher_offer().expect("Home's line");
        app.s.set("launcher_told", offered.tag.clone());
        assert!(app.launcher_offer().is_none());
        // A game's: the dialog once for a version, also in a later window.
        let (mut app, _ctx) = notice("en", Some(true), None);
        assert_eq!(app.dialogs.len(), 1);
        let told = app.s.get("update_told").to_owned();
        assert!(!told.is_empty());
        app.dialogs.clear();
        app.hub.notified = None;
        let r = match &app.check { Check::New(r) => r.clone(), _ => panic!("an update") };
        app.on_catalog(Lookup { port: Ok(Catalog { history: vec![r], fallback: false }), vista: None });
        assert!(app.dialogs.is_empty(), "told of already");
    }

    #[test]
    fn a_skipped_version_is_not_told_of_again_but_a_later_one_is() {
        let (mut app, ctx) = notice("pt", Some(true), None);
        let pos = positions(&mut app, &ctx, "Pular esta versão")[0];
        click(&mut app, &ctx, pos);
        assert!(app.dialogs.is_empty());
        let offer = |app: &mut App, tag: &str| {
            app.hub.notified = None;
            let r = update::from_tag(tag).unwrap();
            app.on_catalog(Lookup { port: Ok(Catalog { history: vec![r], fallback: false }), vista: None });
            app.press_note(0);
            app.dialogs.drain(..).filter(|d| matches!(d.yes, Then::ShowCenter(_))).count()
        };
        assert_eq!(offer(&mut app, "v2.0.0"), 0);
        assert!(matches!(app.check, Check::New(_)), "still in the update center");
        assert_eq!(offer(&mut app, "v2.0.1"), 1);
        // Gone back from by the player: the same.
        app.root.version = "2.0.1".into();
        let mut back = update::from_tag("v2.0.0").unwrap();
        back.restore = Some(PathBuf::new());
        app.installed(&back);
        app.root.version = "2.0.0".into();
        assert_eq!(offer(&mut app, "v2.0.1"), 0);
    }

    /// A fix under the same number: offered where the package installed is known to be another one, and only until it
    /// is installed.
    #[test]
    fn a_package_uploaded_again_under_the_same_number_is_offered() {
        let (mut app, _) = notice("en", None, None);
        app.root.version = "2.0.0".into();
        let release = |sum: &str| Release { sum: sum.into(), ready: true, ..update::from_tag("v2.0.0").unwrap() };
        let offered = |app: &mut App, sum: &str| {
            app.hub.port = Catalog { history: vec![release(sum)], fallback: false };
            matches!(app.check_known(), Check::New(r) if r.again)
        };
        assert!(!offered(&mut app, "bb"), "installed by hand: not known which one it is");
        app.installed(&release("aa"));
        assert!(!offered(&mut app, "aa") && offered(&mut app, "bb"));
        assert!(!offered(&mut app, ""), "the list names no sum");
        app.installed(&release("bb"));
        assert!(!offered(&mut app, "bb"));
        app.root.version = "2.0.1".into();
        assert!(!offered(&mut app, "cc"), "another version is here");
    }

    /// `larp.exe` gone: its row gets the newest release, or the installed one again, also where it is pressed before
    /// the releases are known. Back in place, the window goes on with it; a launcher replaced is told of first.
    #[test]
    fn a_larp_exe_that_is_gone_is_fetched_and_the_window_stays() {
        let (mut app, ctx) = notice("en", None, None);
        app.dialogs.clear();
        app.quick.notes.clear();
        let dir = std::env::temp_dir().join(format!("lumegx-gone-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("bin/shader-replace/a")).unwrap();
        std::fs::write(dir.join("VERSION"), "2.0.0").unwrap();
        app.root = Root::at(&dir);
        assert!(app.root.packaged && app.root.layer.is_none());
        let release = |tag: &str| Release { ready: true, ..update::from_tag(tag).unwrap() };
        app.check = Check::Latest;
        app.hub.port = Catalog { history: vec![release("v2.0.0")], fallback: false };
        assert_eq!(app.layer_release().map(|r| r.tag), Some("v2.0.0".into()), "the same one again");
        app.check = Check::New(release("v2.0.1"));
        assert_eq!(app.layer_release().map(|r| r.tag), Some("v2.0.1".into()), "the newest");
        // Nothing known yet: it waits for the answer, and says where there is none.
        (app.check, app.hub.port) = (Check::Checking(channel().1), Catalog::default());
        app.get_layer();
        assert!(app.hub.layer_wanted && app.task.is_none());
        app.on_catalog(Lookup { port: Err("no network".into()), vista: None });
        assert!(!app.hub.layer_wanted && app.quick.notes.iter().any(|n| format!("{} {}", n.text, n.line).contains("no network")), "said: {:?}", app.quick.notes.iter().map(|n| (&n.text, &n.line)).collect::<Vec<_>>());
        // "Repair" in a tool's note does the same, though the offer was declined before and no check has answered yet.
        app.quick.notes.clear();
        (app.check, app.hub.repair_asked, app.hub.damaged) = (Check::Checking(channel().1), true, false);
        app.tool("logs");
        let Some((_, NoteAct::Do(then))) = app.quick.notes.pop().unwrap().act else { panic!("no button") };
        assert!(matches!(then, Then::Repair));
        app.run(then, &ctx);
        assert!(app.hub.layer_wanted && app.quick.notes.len() == 1, "it is under way, and says so");
        app.on_catalog(Lookup { port: Err("no network".into()), vista: None });
        assert!(!app.hub.layer_wanted && app.quick.notes.iter().any(|n| format!("{} {}", n.text, n.line).contains("no network")));
        // There again, with the launcher as it was.
        app.quick.notes.clear();
        std::fs::write(dir.join("bin/larp.exe"), "x").unwrap();
        app.goes_on();
        assert!(app.root.layer.is_some() && !app.hub.damaged && app.hub.updated && app.hw_rx.is_some());
        assert!(app.quick.notes.iter().any(|n| format!("{} {}", n.text, n.line).contains("2.0.0")) && app.hub.restart.is_none());
        // Another launcher: one note, that counts.
        app.quick.notes.clear();
        app.hub.coming = "2.0.1".into();
        // (Behind the opening it does not run down.)
        app.hub.restart = Some(std::time::Instant::now());
        ctx.run_ui(egui::RawInput::default(), |ui| app.count_down(ui.ctx())).textures_delta.clear();
        assert!(app.quick.notes.is_empty() && app.hub.restart.is_some_and(|at| at > std::time::Instant::now()));
        app.intro_done = true;
        for (left, said) in [(4900, "5"), (1500, "2")] {
            app.hub.restart = Some(std::time::Instant::now() + std::time::Duration::from_millis(left));
            ctx.run_ui(egui::RawInput::default(), |ui| app.count_down(ui.ctx())).textures_delta.clear();
            assert_eq!(app.quick.notes.iter().map(|n| n.text.as_str()).collect::<Vec<_>>(), [format!("The launcher restarts in {said} s")]);
        }
        app.start_task(Work::ClearOld);
        assert!(app.task.is_none(), "nothing is begun that it would cut short");
        // Put off, the window has what the folder holds: nothing is offered again.
        std::fs::write(dir.join("VERSION"), "2.0.1").unwrap();
        app.check = Check::New(release("v2.0.1"));
        app.hub.port = Catalog { history: vec![release("v2.0.1")], fallback: false };
        app.quick.notes.clear();
        app.take_in(false);
        app.hub.restart = None;
        assert!(app.root.version == "2.0.1" && matches!(app.check, Check::Latest) && app.quick.notes.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_an_opening_launcher_with_nothing_else_going_on_installs_by_itself() {
        let (mut app, _) = notice("pt", None, None);
        app.dialogs.clear();
        app.game_was_running = false;
        let r = update::from_tag("v2.0.0").unwrap();
        let some = [r.clone()];
        assert!(app.to_install_now(&some).is_none(), "off until the player turns it on");
        app.s.set("auto_install", "on");
        assert_eq!(app.to_install_now(&some), Some(r.clone()));
        app.play_first = true;
        assert!(app.to_install_now(&some).is_none());
        app.play_first = false;
        app.say_then("a question", Kind::Info, Then::Nothing);
        assert!(app.to_install_now(&some).is_none());
        app.dialogs.clear();
        app.hub.opened = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(61));
        assert!(app.to_install_now(&some).is_none(), "not over a window in use");
        app.hub.opened = Some(std::time::Instant::now());
        app.installed(&r);
        assert!(app.to_install_now(&some).is_none(), "never the same one twice");
    }

    #[test]
    fn a_check_with_no_answer_keeps_what_was_found() {
        let (mut app, _) = notice("pt", Some(true), None);
        app.on_catalog(Lookup { port: Err("offline".into()), vista: None });
        assert!(matches!(&app.check, Check::New(r) if r.tag == "v2.0.0"));
        assert_eq!(app.hub.failures, 1);
    }

    #[test]
    fn unavailable_package_keeps_details_and_later() {
        for (label, page) in [("Más tarde", 6), ("Ver cambios", 0)] {
            let (mut app, ctx) = notice("es", Some(false), None);
            assert!(positions(&mut app, &ctx, "Actualizar ahora").is_empty());
            let pos = positions(&mut app, &ctx, label)[0];
            click(&mut app, &ctx, pos);
            assert!(app.dialogs.is_empty() && app.task.is_none());
            assert_eq!(app.page, page);
        }
    }
}

/// The points of a release's notes, for where it is offered: the list items of the part in the
/// player's language, without their marks, links and emphasis. `few`: the first three, each cut to a line.
fn whats_new(body: &str, portuguese: bool, few: bool) -> Vec<String> {
    crate::notes::part(body, portuguese).lines()
        .map(str::trim)
        .filter_map(|l| l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")))
        .map(|l| {
            let plain: String = l.replace("**", "").replace('`', "");
            let plain = plain.split(" (http").next().unwrap_or_default().trim().to_owned();
            if few && plain.chars().count() > 90 { plain.chars().take(88).collect::<String>() + "…" } else { plain }
        })
        .filter(|l| !l.is_empty())
        .take(if few { 3 } else { 40 })
        .collect()
}
