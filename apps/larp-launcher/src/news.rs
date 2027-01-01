// Community is a reader. Text from GitHub is always drawn as plain text.
use crate::community::{self as feed, Item, Snapshot};
#[derive(Default)]
struct News {
    data: Snapshot,
    busy: Option<Receiver<Option<Snapshot>>>,
    failed: bool,
    tab: usize,
    kind: usize,
    manual: bool,
    selected: String,
    query: String,
    my_gpu: bool,
    last_try: u64,
    entered: bool,
    topic: u64,
    rev: u32,
    /// Every release is listed, the older ones too.
    older: bool,
}
/// How many releases are listed at first.
const FEW_RELEASES: usize = 7;
impl News {
    fn fetch(&mut self, ctx: &egui::Context) {
        if self.busy.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let wake = ctx.clone();
        self.last_try = feed::now();
        self.failed = false;
        self.busy = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(feed::fetch().ok());
            wake.request_repaint();
        });
    }
    fn poll(&mut self, ctx: &egui::Context) {
        if !self.entered {
            self.data = Snapshot::load();
            self.entered = true;
            self.last_try = self.data.time.min(feed::now());
        }
        if feed::now().saturating_sub(self.last_try) >= feed::HOUR {
            self.fetch(ctx);
        }
        if let Some(rx) = &self.busy {
            match rx.try_recv() {
                Ok(Some(snapshot)) => {
                    self.data = snapshot;
                    self.busy = None;
                    self.rev += 1;
                }
                Ok(None) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.busy = None;
                    self.failed = true;
                }
                Err(_) => ctx.request_repaint_after(std::time::Duration::from_millis(150)),
            }
        }
    }
    fn reset(&mut self) {
        self.topic = 0;
        self.rev += 1;
        self.selected.clear();
    }
}
fn date_short(s: &str) -> String {
    match (s.get(8..10), s.get(5..7), s.get(0..4)) {
        (Some(d), Some(m), Some(y)) => format!("{d}/{m}/{y}"),
        _ => String::new(),
    }
}
fn label_cut(p: &egui::Painter, r: Rect, t: &str, f: FontId, color: Color32) {
    let mut s = t.chars().take(105).collect::<String>();
    if p.layout_no_wrap(s.clone(), f.clone(), color).size().x > r.width() {
        let chars: Vec<_> = s.char_indices().map(|x| x.0).collect();
        let cut = chars.partition_point(|&i| {
            p.layout_no_wrap(s[..i].to_string(), f.clone(), color)
                .size()
                .x
                < r.width() - 16.
        });
        s.truncate(chars[cut.saturating_sub(1)]);
        s.push('…');
    }
    txt(&p.with_clip_rect(r), r.left_center(), &s, f, color);
}
fn tint(g: usize) -> Color32 {
    [
        c::CORAL(),
        Color32::from_rgb(255, 131, 102),
        Color32::from_rgb(98, 201, 255),
        Color32::from_rgb(196, 145, 255),
        Color32::from_rgb(87, 222, 193),
    ][g.min(4)]
}
fn group_icon(g: usize) -> &'static str {
    ["\u{e8a9}", "\u{e896}", "\u{e943}", "\u{e8b1}", "\u{e8bd}"][g.min(4)]
}
fn source_button(ui: &egui::Ui, r: Rect, title: &str, url: &str) {
    if feed::safe(url) && quiet_button(ui, r, ("source", url), &web(title), c::INK(), false, true).on_hover_text(url).clicked() {
        paths::open(url);
    }
}
/// An outlined button of the page's upper right; `lit`: what it is for is on.
fn outlined(ui: &egui::Ui, r: Rect, over: &egui::Response, lit: bool) {
    let p = ui.painter();
    p.rect_filled(r, 9., if lit { c::CORAL().gamma_multiply(0.24) } else { c::well(70) });
    p.rect_filled(r, 9., c::haze((8. + 22. * ease_hover(over)) as u8));
    p.rect_stroke(r, 9., Stroke::new(1., if lit { c::CORAL() } else { c::haze(44) }), StrokeKind::Inside);
}
impl App {
    fn news_tag(&self, r: &Item) -> &'static str {
        match r.tag.as_str() {
            "stable" => self.tr("Estable", "Estável", "Stable"),
            "beta" => "Beta",
            "pr" => self.tr("Propuesta", "Proposta", "Proposal"),
            "merged" => self.tr("Integrado", "Integrado", "Merged"),
            "closed" => self.tr("Sin integrar", "Não integrado", "Unmerged"),
            "author" => self.tr("Autor del port", "Autor do port", "Maintainer"),
            "commit" => "Commit",
            "fork" => "Fork",
            "crash" => self.tr("Fallo reportado", "Falha relatada", "Crash report"),
            "reply" => self.tr("Comentario", "Comentário", "Comment"),
            _ => self.tr("Informe", "Relato", "Report"),
        }
    }
    fn news_title(&self, r: &Item) -> String {
        let tr = |a, b, c| self.tr(a, b, c);
        if r.group == 1 {
            return format!("LumeGX  {}", r.title);
        }
        if r.group == 3 {
            return format!("{}  /  {}", r.by, r.title);
        }
        if r.url.ends_with("#issuecomment-7674258801") {
            return tr(
                "FPS con y sin generación de fotogramas",
                "FPS com e sem geração de quadros",
                "Frame generation on vs. off",
            )
            .into();
        }
        if r.url.ends_with("#issuecomment-7655574661") {
            return tr(
                "SonicRaT prueba HelixSR en ciudad",
                "SonicRaT testa HelixSR na cidade",
                "SonicRaT tests HelixSR in traffic",
            )
            .into();
        }
        if r.url.ends_with("#issuecomment-7649824785") {
            return tr(
                "CopperMine retira la propuesta #25",
                "CopperMine retira a proposta #25",
                "CopperMine withdraws PR #25",
            )
            .into();
        }
        if r.tag == "crash" {
            // An earlier launcher's report has the version on a line of its own; the form's is told
            // by its title.
            let Some(version) = r.body.lines().find(|s| s.starts_with("LumeGX ")) else {
                return format!("#{}   ·   {}", r.count, r.title.trim_start_matches("[Bug]").trim());
            };
            let hardware = if r.gpu.is_empty() {
                String::new()
            } else {
                format!("   ·   {}", r.gpu)
            };
            return format!("{}{}   ·   #{}", version, hardware, r.count);
        }
        if matches!(r.tag.as_str(), "reply" | "author") {
            return format!(
                "#{}  ·  {}",
                r.count,
                r.body.lines().next().unwrap_or(&r.title)
            );
        }
        r.title.clone()
    }
    fn news_note(&self, r: &Item) -> &'static str {
        let tr = |a, b, c| self.tr(a, b, c);
        // Notes are scoped to a release, a particular fork SHA or a single report.
        let u = &r.url;
        if u.ends_with("/releases/tag/v1.0.8-beta.2") { return self.beta2_summary(); }
        if u.ends_with("/releases/tag/v1.0.8-beta.1") {
            return tr(
                "La beta reutiliza memoria, evita llamadas repetidas a Direct3D 12 y aclara interiores. El equipo midió 17,73 FPS de mediana en una RX 5700 XT sin generación de fotogramas. Falta comparar la misma escena con 1.0.7.",
                "A beta reutiliza memória, evita chamadas repetidas ao Direct3D 12 e clareia interiores. A equipe mediu mediana de 17,73 FPS na RX 5700 XT sem geração de quadros. Falta comparar a mesma cena com a 1.0.7.",
                "This beta reuses memory, skips redundant Direct3D 12 calls and brightens interiors. The team measured 17.73 median FPS on an RX 5700 XT without frame generation. A matched comparison with 1.0.7 is still pending.",
            );
        }
        if u.ends_with("b64996a9ac47fe3311b04f45bcfd2f3ba99e22d0") {
            return tr(
                "SonicRaT agrupa hasta 128 ejecuciones de malla y reduce esperas. Según el autor, el cambio de lote aporta entre 1,5 y 2,5 FPS en ciudad con la RX 5700 XT. También desactiva efectos de niebla e iluminación.",
                "SonicRaT agrupa até 128 execuções de malha e reduz esperas. O autor relata ganho de 1,5 a 2,5 FPS na cidade com a RX 5700 XT. Também desativa efeitos de neblina e iluminação.",
                "SonicRaT batches up to 128 mesh executions and reduces stalls. The author reports 1.5–2.5 extra FPS in city scenes on the RX 5700 XT. Some fog and lighting effects are disabled.",
            );
        }
        if u.ends_with("c48163c4ba9afc6ce87d0b98da3aa60271e7cdbf") {
            return tr(
                "Tres preajustes para la RX 5700. Los valores de FPS son límites configurados. El cambio afecta al lanzador y no aporta mediciones de rendimiento.",
                "Três predefinições para RX 5700. Os valores de FPS são limites configurados. A mudança no launcher não inclui medições de desempenho.",
                "Three RX 5700 presets. FPS values are configured caps. The launcher changes do not include benchmarks.",
            );
        }
        if u.ends_with("226bcf289bed221008e3c565faf115011b504a25")
            || u.ends_with("/pull/25")
            || u.ends_with("#issuecomment-7649824785")
        {
            return tr(
                "Intentaba solapar tareas de CPU y GPU. El autor retiró la propuesta #25 porque no compilaba con la versión 1.0.7.",
                "Tentativa de sobrepor tarefas de CPU e GPU. O autor retirou a proposta #25 porque ela não compilava na versão 1.0.7.",
                "An attempt to overlap CPU work with GPU execution. The author withdrew PR #25 because it would not build against 1.0.7.",
            );
        }
        if u.ends_with("57583ca25f534e9a97738c1770de3a5f91aa509d")
            || u.ends_with("d473b0a441c63c4b096be8c16a5ea36327d72b67")
        {
            return tr(
                "Prueba independiente de coordenadas baricéntricas mediante AMD AGS. Sirve para explorar la compatibilidad. Queda por demostrar si mejora la imagen o los FPS del juego.",
                "Teste independente de coordenadas baricêntricas com AMD AGS. Avalia compatibilidade. O impacto na imagem e nos FPS do jogo ainda não foi demonstrado.",
                "Standalone AMD AGS barycentrics test. This explores compatibility. In-game image quality and FPS improvements have yet to be demonstrated.",
            );
        }
        if u.ends_with("#issuecomment-7674258801") {
            return tr(
                "RX 5600 XT · Beta 1.0.8 · 1080p con FSR equilibrado. El usuario comunica 10–15 FPS sin generación y 25–30 con ella. También describe tirones intermitentes.",
                "RX 5600 XT · Beta 1.0.8 · 1080p com FSR equilibrado. O usuário relata 10–15 FPS sem geração e 25–30 com ela. Também notou travamentos intermitentes.",
                "RX 5600 XT · 1.0.8 beta · 1080p FSR Balanced. The user reports 10–15 FPS without frame generation and 25–30 with it, plus occasional stutters.",
            );
        }
        if u.ends_with("#issuecomment-7655574661") {
            return tr(
                "El autor comunica 26–28 FPS con tráfico y 30 en interiores con HelixSR en su versión para la RX 5700 XT. En este comentario no especifica la resolución ni la generación de fotogramas.",
                "O autor relata 26–28 FPS no trânsito e 30 em interiores com HelixSR na RX 5700 XT. O comentário não informa a resolução nem a geração de quadros.",
                "The author reports 26–28 FPS in traffic and 30 indoors using HelixSR on the RX 5700 XT. This comment does not specify resolution or frame generation.",
            );
        }
        if r.tag == "crash" {
            return tr(
                "El usuario ha comunicado un cierre inesperado. Este informe por sí solo no confirma la causa ni la frecuencia del fallo.",
                "O usuário relatou um fechamento inesperado. O relato não confirma a causa nem a frequência da falha.",
                "A user reported a crash. This report alone cannot establish its cause or frequency.",
            );
        }
        if r.group == 3 {
            return tr(
                "Rama con cambios propios respecto al proyecto original. Revisa las diferencias y las pruebas antes de valorar su rendimiento.",
                "Ramo com mudanças próprias em relação ao original. Confira as diferenças e os testes antes de avaliar o desempenho.",
                "This branch contains changes beyond the original project. Check the diff and test results before assessing performance.",
            );
        }
        ""
    }
    fn news(&mut self, ui: &mut egui::Ui) {
        self.news.poll(ui.ctx());
        let r = ui.max_rect();
        let short = r.height() < 540.;
        let w = r.width();
        let hh = 52.;
        let banner = area(r.left(), r.top(), w, hh);
        let p = ui.painter();
        let (left, right) = (r.left(), r.right());
        let cy = banner.center().y;
        let last = &self.news.data.local;
        let when = if last.len() == 15 && last.is_ascii() {
            format!(
                "{}/{}  ·  {}:{}",
                &last[6..8],
                &last[4..6],
                &last[9..11],
                &last[11..13]
            )
        } else {
            String::new()
        };
        let busy = self.news.busy.is_some();
        let state = if busy {
            self.tr(
                "Consultando GitHub…",
                "Consultando GitHub…",
                "Checking GitHub…",
            )
        } else if self.news.failed {
            self.tr(
                "Sin conexión o límite de GitHub",
                "Sem conexão ou limite do GitHub",
                "Offline or GitHub limit",
            )
        } else {
            self.tr("Última consulta", "Última consulta", "Last checked")
        };
        let dot = if busy {
            c::GOLD()
        } else if self.news.failed {
            c::CORAL()
        } else {
            c::SUB()
        };
        let y = cy;
        if busy {
            // At work: an arrow that turns, by the words that say so.
            turning(p, pos2(left + 4., y), 11., c::INK(), ui.input(|i| i.time));
            ui.ctx().request_repaint();
        } else {
            p.circle_filled(pos2(left + 4., y), 3.7, dot);
        }
        txt(
            p,
            pos2(left + 17., y),
            &format!("GitHub   /   LumeGX-RDNA1      ·      {state}   {when}"),
            face("semibold", 12.5),
            c::TEXT(),
        );
        // As wide as the longest it has to say.
        let refresh_name = self.tr("Actualizar lista", "Atualizar lista", "Refresh feed");
        let refresh_wide = button_wide(p, refresh_name).max(108.) + 34.;
        let refresh = area(right - refresh_wide, cy - 17., refresh_wide, 34.);
        let resp = hit(ui, refresh, "fetch");
        let remain = self
            .news
            .last_try
            .saturating_add(120)
            .saturating_sub(feed::now());
        let delay = remain > 0 && self.news.manual;
        if delay {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(1));
        }
        outlined(ui, refresh, &resp, false);
        let fresh_now = remain > 0 && self.news.manual && !self.news.failed && !busy;
        if busy {
            turning(p, refresh.left_center() + vec2(23., 0.), 12., c::INK(), ui.input(|i| i.time));
        } else {
            center(
                p,
                refresh.left_center() + vec2(23., 0.),
                if fresh_now { "\u{e73e}" } else { "\u{e72c}" },
                icon(12.),
                if fresh_now { c::GOOD() } else { c::CORAL() },
            );
        }
        // Just refreshed: it says so, and when GitHub takes the next one only under the pointer.
        let fresh = delay && !self.news.failed;
        let caption = if busy {
            self.tr("Cargando…", "Carregando…", "Loading…").to_string()
        } else if fresh {
            self.tr("Actualizado", "Atualizado", "Updated").to_string()
        } else if delay {
            format!("{}  {remain} s", self.tr("Espera", "Aguarde", "Retry in"))
        } else {
            refresh_name.into()
        };
        center(
            p,
            refresh.center() + vec2(12., 0.),
            &caption,
            face("head", 13.),
            if fresh { c::SUB() } else { c::INK() },
        );
        let wait = fmt(self.tr("GitHub permite otra consulta en {0} s.", "O GitHub permite outra consulta em {0} s.", "GitHub allows another check in {0} s."), &[&remain.to_string()]);
        let tip = if delay {
            wait.as_str()
        } else {
            self.tr(
                "Consulta las publicaciones públicas de GitHub. No instala nada.",
                "Consulta publicações públicas do GitHub. Não instala nada.",
                "Checks public GitHub posts. Nothing is installed.",
            )
        };
        if resp.on_hover_text(tip).clicked() && !delay {
            self.news.manual = true;
            self.news.fetch(ui.ctx());
        }
        // The Lab is retired: its button is there only for a player with a Lab save to bring home.
        let lab_left = lab::left(&self.root);
        if !lab_left && self.news.tab == 5 {
            self.news.tab = 1;
        }
        if lab_left {
            let lab_btn=area(refresh.left()-174.,refresh.top(),162.,34.);
            let lr=hit(ui,lab_btn,"open-lab");
            outlined(ui,lab_btn,&lr,self.news.tab==5);
            center(p,lab_btn.left_center()+vec2(21.,0.),"\u{e74e}",icon(14.),c::CORAL());
            center(p,lab_btn.center()+vec2(9.,0.),self.lab_title(),face("head",14.),c::INK());
            if lr.clicked(){
                self.news.tab=5;self.news.reset();
            }
        }
        let nav = area(left, banner.bottom(), right - left, 42.);
        let names = [
            self.tr("Toda la actividad", "Toda a atividade", "All activity"),
            self.tr("Versiones", "Versões", "Releases"),
            self.tr("Código", "Código", "Code"),
            "Forks",
            self.tr("Experiencias", "Experiências", "Reports"),
        ];
        let mut x = left;
        // What players come for first; the developers' whole activity last.
        for (i, name) in [1, 4, 2, 3, 0].map(|i| (i, names[i])) {
            let at = area(x, nav.top() + 4., button_wide(p, name) - if w < 990. { 8. } else { 0. }, 34.);
            if tab(ui, at, ("tab", i), name, self.news.tab == i, c::TEXT()).clicked() {
                self.news.tab = i;
                self.news.kind = 0;
                self.news.reset();
            }
            x = at.right() + 4.;
        }
        if self.news.tab==5 {
            txt(p,pos2(x+10.,nav.center().y),self.lab_title(),strong(),c::CORAL());
            self.lab_home(ui,Rect::from_min_max(pos2(left,nav.bottom()+7.),pos2(right,r.bottom()-12.)));
            return;
        }
        let model = self.hw.as_ref().map(|h|feed::gpu(&h.gpu)).unwrap_or_default();
        let gpu_name = if model.is_empty() { self.tr("Con GPU","Com GPU","GPU reports") } else { &model };
        let gpu_wide = button_wide(p, gpu_name) + 16.;
        let gpu = area(right - gpu_wide, nav.top() + 4., gpu_wide, 34.);
        let h = hit(ui, gpu, "gpu_filter");
        if h.clicked() {
            self.news.my_gpu = !self.news.my_gpu;
            self.news.reset();
        }
        let only = self.news.my_gpu;
        outlined(ui, gpu, &h, only);
        center(
            p,
            gpu.left_center() + vec2(16., 0.),
            if only { "\u{e73e}" } else { "\u{e71c}" },
            icon(10.),
            c::TEXT(),
        );
        center(
            p,
            gpu.center() + vec2(11., 0.),
            gpu_name,
            face("semibold", 13.),
            c::TEXT(),
        );
        let sr = area(
            x.max(gpu.left() - 253.),
            nav.top() + 4.,
            (gpu.left() - x - 10.).min(243.),
            34.,
        );
        let hint = self.tr(
            "Buscar usuario o tema…",
            "Buscar usuário ou tema…",
            "Search user or topic…",
        );
        p.rect_filled(sr, 9., c::well(84));
        p.rect_stroke(sr, 9., Stroke::new(1., c::haze(44)), StrokeKind::Inside);
        let edit = ui.put(
            sr.shrink2(vec2(11., 2.)),
            egui::TextEdit::singleline(&mut self.news.query)
                .frame(egui::Frame::NONE)
                .desired_width(sr.width() - 44.)
                .align(Align2::LEFT_CENTER)
                .hint_text(hint)
                .font(body())
                .char_limit(90),
        );
        if edit.changed() {
            self.news.reset();
        }
        if !self.news.query.is_empty() {
            let x = hit(ui, area(sr.right() - 28., sr.top() + 5., 24., 24.), "clear_search").on_hover_cursor(egui::CursorIcon::PointingHand);
            center(ui.painter(), x.rect.center(), "\u{e711}", icon(9.), if x.hovered() { c::INK() } else { c::SUB() });
            if x.clicked() {
                self.news.query.clear();
                self.news.reset();
            }
        }
        let top = nav.bottom() + 10.;
        let height = r.bottom() - top - 16.;
        // The releases have little to say in the list, and much beside it.
        let releases = self.news.tab == 1 && self.news.topic == 0;
        let lw = if releases { ((right - left) * 0.34).min(360.) } else { ((right - left) * 0.43).min(620.) };
        let list = area(left, top, lw, height);
        let detail = area(list.right() + 16., top, right - list.right() - 16., height);
        let query = self.news.query.trim().to_lowercase();
        let topic = self.news.topic;
        let reports = self.news.tab == 4 && topic == 0;
        if reports {
            let filter_names = [
                self.tr("Todo", "Tudo", "All"),
                "FPS",
                self.tr("Fallos", "Falhas", "Crashes"),
                self.tr("Autor", "Autor", "Maintainer"),
            ];
            // (Narrower where they would run into the number at the line's end.)
            let widths = filter_names.map(|key| button_wide(ui.painter(), key) - 8.);
            let less = ((lw - 36. - 3. * 5.) / widths.iter().sum::<f32>()).min(1.);
            let mut fx = left;
            for (i, key) in filter_names.iter().enumerate() {
                let w = widths[i] * less;
                if tab(ui, area(fx, list.top() - 4., w, 26.), ("report_filter", i), key, self.news.kind == i, c::SUB()).clicked() {
                    self.news.kind = i;
                    self.news.reset();
                }
                fx += w + 5.;
            }
        }
        let mut rows: Vec<usize> = self
            .news
            .data
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                if topic != 0 {
                    return item.group == 4 && item.count == topic;
                }
                if reports {
                    match self.news.kind {
                        1 => {
                            let src = if item.tag == "issue" {
                                format!("{} {}", item.title, item.body)
                            } else {
                                item.body.clone()
                            };
                            if matches!(item.tag.as_str(), "author" | "crash")
                                || !feed::reports_fps(&src)
                            {
                                return false;
                            }
                        }
                        2 if item.tag != "crash"
                            && !(item.tag == "issue"
                                && item.title.to_lowercase().contains("crash")) =>
                        {
                            return false;
                        }
                        3 if item.tag != "author" => return false,
                        _ => {}
                    }
                }
                (self.news.tab == 0 || self.news.tab == item.group)
                    && (!only || if model.is_empty(){!item.gpu.is_empty()}else{item.gpu.trim_start_matches("↳ ") == model})
                    && (query.is_empty()
                        || format!(
                            "{} {} {} {} {} {} {}",
                            item.title,
                            item.body,
                            item.by,
                            item.gpu,
                            item.url,
                            self.news_title(item),
                            self.news_note(item)
                        )
                        .to_lowercase()
                        .contains(&query))
            })
            .map(|(i, _)| i)
            .collect();
        if self.news.tab == 0 && query.is_empty() && topic == 0 {
            // Lead with one entry per category, then show the rest in date order.
            let mut first = vec![];
            for group in [1, 3, 4, 2] {
                if let Some(idx) = rows
                    .iter()
                    .position(|&i| self.news.data.items[i].group == group)
                {
                    first.push(rows.remove(idx));
                }
            }
            first.extend(rows);
            rows = first;
        }
        if !rows
            .iter()
            .any(|&i| self.news.data.items[i].url == self.news.selected)
        {
            self.news.selected = rows
                .first()
                .map(|&i| self.news.data.items[i].url.clone())
                .unwrap_or_default();
        }
        let heading = if reports {
            format!("{}", rows.len())
        } else if topic != 0 {
            format!("←   {}   /   #{topic}", self.tr("Volver", "Voltar", "Back"))
        } else {
            format!(
                "{}   ·   {}",
                capitals(names[self.news.tab]),
                rows.len()
            )
        };
        if !reports && topic == 0 {
            ui.scope_builder(egui::UiBuilder::new().max_rect(area(list.left(), list.top() - 4., list.width(), 26.)), |ui| crate::ui::heading(ui, &heading, ""));
        } else {
            let label = txt(
                ui.painter(),
                if reports {
                    list.right_top() + vec2(-27., 9.)
                } else {
                    list.left_top() + vec2(1., 10.)
                },
                &heading,
                face("head", 12.),
                if topic != 0 { c::CORAL() } else { c::SUB() },
            );
            if topic != 0 && hit(ui, label.expand(5.), "back").clicked() {
                self.news.reset();
                ui.ctx().request_repaint();
            }
        }
        if rows.is_empty() {
            let msg = if busy {
                state
            } else if self.news.data.items.is_empty() {
                self.tr(
                    "Sin datos. Prueba a actualizar la lista.",
                    "Sem dados. Tente atualizar a lista.",
                    "No data. Try refreshing the feed.",
                )
            } else {
                self.tr(
                    "No hay resultados para estos filtros.",
                    "Nenhum resultado para estes filtros.",
                    "No matches for these filters.",
                )
            };
            center(
                ui.painter(),
                pos2(r.center().x, top + height / 2.),
                msg,
                face("head", 17.),
                c::SUB(),
            );
            return;
        }
        let lr = area(list.left(), list.top() + 26., list.width(), height - 26.);
        if releases {
            self.release_list(ui, lr, &rows);
        } else {
            ui.scope_builder(egui::UiBuilder::new().max_rect(lr), |ui| {
                ui.set_clip_rect(lr);
                egui::ScrollArea::vertical()
                    .id_salt(("feed", self.news.rev))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_width(lr.width() - 9.);
                        for &idx in &rows {
                            let rr = slot(ui, if short { 66. } else { 75. });
                            if !ui.is_rect_visible(rr) {
                                continue;
                            }
                            let item = &self.news.data.items[idx];
                            let res = hit(ui, rr, ("row", idx));
                            let active = item.url == self.news.selected;
                            let a = tint(item.group);
                            let p = ui.painter();
                            p.add(glass(p, rr));
                            if active {
                                p.rect_filled(rr, 12., c::CORAL().gamma_multiply(0.18));
                                p.rect_stroke(rr, 12., Stroke::new(1.3, c::CORAL()), StrokeKind::Inside);
                            } else {
                                p.rect_filled(rr, 12., c::haze((16. * ease_hover(&res)) as u8));
                            }
                            let x = rr.left() + 52.;
                            let cy = rr.center().y;
                            let ico = rr.left_center() + vec2(26., 0.);
                            p.rect_filled(
                                Rect::from_center_size(ico, vec2(33., 33.)),
                                9.,
                                a.gamma_multiply(0.13),
                            );
                            center(p, ico, group_icon(item.group), icon(13.), a);
                            let tag = txt(
                                p,
                                pos2(x, cy - 12.),
                                self.news_tag(item),
                                face("head", 12.),
                                a,
                            );
                            let date = date_short(&item.stamp);
                            let dt = p.text(
                                pos2(rr.right() - 14., cy - 12.),
                                Align2::RIGHT_CENTER,
                                date,
                                desc(),
                                c::SUB(),
                            );
                            let author = if item.group == 3 {
                                format!(
                                    "{} commit{}",
                                    item.count,
                                    if item.count == 1 { "" } else { "s" }
                                )
                            } else {
                                format!("@{}", item.by)
                            };
                            label_cut(
                                p,
                                area(
                                    tag.right() + 9.,
                                    cy - 22.,
                                    (dt.left() - tag.right() - 17.).max(20.),
                                    20.,
                                ),
                                &author,
                                desc(),
                                c::SUB(),
                            );
                            label_cut(
                                p,
                                area(x, cy, rr.right() - x - 15., 25.),
                                &self.news_title(item),
                                face("semibold", 15.5),
                                c::TEXT(),
                            );
                            if res.clicked() {
                                self.news.selected = item.url.clone();
                                ui.ctx().request_repaint();
                            }
                        }
                    });
            });
        }
        if let Some(item) = self
            .news
            .data
            .items
            .iter()
            .find(|i| i.url == self.news.selected)
        {
            let mut open_topic = None;
            let p = ui.painter();
            p.add(glass(p, detail));
            let inside = detail.shrink2(vec2(21., 15.));
            let a = tint(item.group);
            let link = area(inside.left(), inside.bottom() - 36., inside.width(), 36.);
            let discussion = item.group == 4
                && topic == 0
                && self
                    .news
                    .data
                    .items
                    .iter()
                    .filter(|r| r.group == 4 && r.count == item.count)
                    .count()
                    > 1;
            let related = if item
                .url
                .ends_with("226bcf289bed221008e3c565faf115011b504a25")
            {
                "https://github.com/gabztoo/LumeGX-RDNA1/pull/25#issuecomment-7649824785"
            } else {
                &item.related
            };
            let extra = discussion || feed::safe(related);
            let primary = if item.group == 3 {
                self.tr("Comparar código", "Comparar código", "Compare code")
            } else {
                self.tr("Ver en GitHub", "Ver no GitHub", "View on GitHub")
            };
            let _ = link;
            let bodyrect = area(
                inside.left(),
                inside.top(),
                inside.width(),
                inside.height(),
            );
            ui.scope_builder(egui::UiBuilder::new().max_rect(bodyrect), |ui| {
                ui.set_clip_rect(bodyrect);
                egui::ScrollArea::vertical()
                    .id_salt(("reader", &item.url))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_width(bodyrect.width() - 10.);
                        // The ways out, small, at the upper right: they do not outweigh PLAY.
                        let count = if extra { 2. } else { 1. };
                        // (In a small window they stand above its words: beside them there is no room for both.)
                        let beside = ui.max_rect().width() - 168. * count >= 240.;
                        let from = if beside { ui.max_rect().right() - 160. * count - 8. * (count - 1.) } else { ui.max_rect().left() };
                        let first = area(from, ui.cursor().top() + 1., 160., 32.);
                        source_button(ui, first, primary, &item.url);
                        if discussion {
                            let b = first.translate(vec2(168., 0.));
                            let res = hit(ui, b, "thread");
                            outlined(ui, b, &res, false);
                            center(ui.painter(), b.center(), &format!("{} #{}", self.tr("Ver hilo", "Conversa", "Thread"), item.count), face("head", 13.), c::INK());
                            if res.clicked() {
                                open_topic = Some(item.count);
                            }
                        } else if extra {
                            let alt = if related.contains("/tree/") { self.tr("Ver rama", "Ver ramo", "View branch") } else { self.tr("Ver hilo", "Conversa", "Thread") };
                            source_button(ui, first.translate(vec2(168., 0.)), alt, related);
                        }
                        // Its name and the like keep clear of them.
                        let clear = if beside { Rect::from_min_max(ui.cursor().min, pos2(first.left() - 12., ui.max_rect().bottom())) } else { ui.max_rect().with_min_y(first.bottom() + 14.) };
                        ui.scope_builder(egui::UiBuilder::new().max_rect(clear), |ui| {
                            if item.group == 1 {
                                // A release: its version, then when, by whom, and whether it is a beta.
                                ui.add(egui::Label::new(RichText::new(format!("LumeGX {}", version_of(item))).font(face("semibold", 20.)).color(c::INK())).wrap());
                                ui.label(RichText::new(format!("{}  \u{b7}  @{}  \u{b7}  {}", date_short(&item.stamp), item.by, self.news_tag(item))).font(desc()).color(c::SUB()));
                            } else {
                                let tag = if item.group == 3 {
                                    format!("FORK    /    {} COMMIT{}", item.count,if item.count==1{""}else{"S"})
                                } else {
                                    capitals(self.news_tag(item))
                                };
                                ui.label(
                                    RichText::new(format!("{tag}    ·    {}", date_short(&item.stamp)))
                                        .font(face("head", 12.))
                                        .color(a),
                                );
                                ui.add_space(2.);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(self.news_title(item))
                                            .font(face("head", if short { 19. } else { 22. }))
                                            .color(c::INK()),
                                    )
                                    .wrap(),
                                );
                                let gpu = if item.gpu.is_empty() {
                                    String::new()
                                } else if let Some(hw) = item.gpu.strip_prefix("↳ ") {
                                    format!(
                                        "    ·    {} {hw}",
                                        self.tr("Hilo sobre", "Conversa sobre", "Thread about")
                                    )
                                } else {
                                    format!("    ·    {}", item.gpu)
                                };
                                ui.label(
                                    RichText::new(format!("@{}{}", item.by, gpu))
                                        .font(face("semibold", 13.))
                                        .color(c::SUB()),
                                );
                            }
                        });
                        ui.add_space(5.);
                        ui.separator();
                        ui.add_space(4.);
                        if item.group==3 {
                            ui.small(self.tr("Solo consulta · Sin paquete verificado","Só consulta · Sem pacote verificado","Read only · No verified package"));
                        }
                        let note = self.news_note(item);
                        if !note.is_empty() {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(note)
                                        .font(face("semibold", 15.))
                                        .color(c::TEXT()),
                                )
                                .wrap(),
                            );
                            ui.add_space(8.);
                        }
                        if item.url.ends_with("b64996a9ac47fe3311b04f45bcfd2f3ba99e22d0") {
                                let link=self.tr("Resultados publicados por SonicRaT","Resultados publicados por SonicRaT","Results posted by SonicRaT");
                                if web_link(ui, RichText::new(link).color(a)).clicked(){paths::open("https://github.com/gabztoo/LumeGX-RDNA1/issues/28#issuecomment-7655574661");}
                                ui.add_space(5.);
                            }
                            if item.tag=="crash" {ui.add(egui::Label::new(RichText::new(&item.title).font(desc()).color(c::SUB())).wrap()); ui.add_space(6.);}
                        if !item.body.is_empty() {
                            let subtitle = match item.group {
                                3 => self.tr(
                                    "Cambios recientes",
                                    "Mudanças recentes",
                                    "Recent changes",
                                ),
                                4 => self.tr(
                                    "Testimonio original",
                                    "Relato original",
                                    "Original report",
                                ),
                                _ => self.tr("Texto original", "Texto original", "Original text"),
                            };
                            if item.group != 1 {
                                ui.label(
                                    RichText::new(capitals(subtitle))
                                        .font(face("head", 11.5))
                                        .color(a),
                                );
                            }
                            if item.group == 1 {
                                // A release's notes, with their headings and lists.
                                ui.scope(|ui| show_notes(ui, &item.body, self.lang, self.s.get("extra")));
                            } else {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&item.body)
                                            .font(body())
                                            .color(if note.is_empty() { c::TEXT() } else { c::SUB() }),
                                    )
                                    .wrap(),
                                );
                            }
                        }
                    });
            });
            if let Some(n) = open_topic {
                self.news.topic = n;
                self.news.rev += 1;
                ui.ctx().request_repaint();
            }
        }
    }
}

/// A release's version alone.
fn version_of(r: &Item) -> &str {
    r.title.trim().trim_start_matches('v')
}
impl App {
    /// The releases, by version and day, in one glass list; the older ones at a press. The arrow keys
    /// go through them.
    fn release_list(&mut self, ui: &mut egui::Ui, at: Rect, rows: &[usize]) {
        const TALL: f32 = 48.;
        let chosen = rows.iter().position(|&i| self.news.data.items[i].url == self.news.selected).unwrap_or(0);
        let few = (((at.height() - 10.) / TALL) as usize).saturating_sub(1).clamp(3, FEW_RELEASES);
        let all = self.news.older || rows.len() <= few + 1 || chosen >= few || !self.news.query.is_empty();
        let shown = if all { rows } else { &rows[..few] };
        let mut to = None;
        if self.quick.pop.is_none() && self.dialogs.is_empty() && ui.memory(|m| m.focused().is_none()) {
            let (down, up) = ui.input(|i| (i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::ArrowUp)));
            to = if down { Some((chosen + 1).min(rows.len() - 1)) } else if up { Some(chosen.saturating_sub(1)) } else { None };
        }
        let moved = to.is_some();
        ui.scope_builder(egui::UiBuilder::new().max_rect(at), |ui| {
            ui.set_clip_rect(at);
            egui::ScrollArea::vertical().id_salt(("releases", self.news.rev)).auto_shrink([false, true]).show(ui, |ui| {
                ui.set_width(at.width() - if all && rows.len() as f32 * TALL > at.height() { 11. } else { 0. });
                self.kit_card(ui, |app, ui| {
                    for (n, &i) in shown.iter().enumerate() {
                        let r = slot(ui, TALL);
                        let item = &app.news.data.items[i];
                        let res = hit(ui, r, ("release", i));
                        let p = ui.painter();
                        if n > 0 {
                            p.hline(r.left() + 18.0..=r.right() - 18., r.top(), Stroke::new(1., c::haze(22)));
                        }
                        let on = item.url == app.news.selected;
                        if on {
                            let corners = CornerRadius { nw: if n == 0 { 12 } else { 0 }, ne: if n == 0 { 12 } else { 0 }, sw: 0, se: 0 };
                            p.rect_filled(r, corners, c::CORAL().gamma_multiply(0.2));
                            p.rect_filled(r.with_max_x(r.left() + 3.).shrink2(vec2(0., 6.)), 1.5, c::CORAL());
                        } else {
                            p.rect_filled(r.shrink2(vec2(1.5, 1.)), 9., c::haze((14. * ease_hover(&res)) as u8));
                        }
                        let date = p.text(pos2(r.right() - 18., r.center().y), Align2::RIGHT_CENTER, date_short(&item.stamp), desc(), c::SUB()).left();
                        let name = cut(p, Rect::from_min_max(pos2(r.left() + 20., r.top()), pos2(date - 12., r.bottom())), Align2::LEFT_CENTER, version_of(item), face("semibold", 14.), c::INK());
                        // The one there is here. (That one is a beta its number says.)
                        let mark = if version_of(item) == app.root.version { app.tr("INSTALADA", "INSTALADA", "INSTALLED") } else { "" };
                        cut(p, Rect::from_min_max(pos2(name.right() + 10., r.top()), pos2(date - 8., r.bottom())), Align2::LEFT_CENTER, mark, face("semibold", 10.5), c::SUB());
                        if res.clicked() {
                            to = Some(n);
                        }
                        if moved && to == Some(n) {
                            ui.scroll_to_rect(r, None);
                        }
                    }
                    if !all {
                        let r = slot(ui, TALL);
                        let res = hit(ui, r, "older");
                        let p = ui.painter();
                        p.hline(r.left() + 18.0..=r.right() - 18., r.top(), Stroke::new(1., c::haze(22)));
                        let more = fmt(app.tr("Mostrar las {0} anteriores", "Mostrar as {0} anteriores", "Show the {0} older ones"), &[&(rows.len() - few).to_string()]);
                        cut(p, r.shrink2(vec2(20., 0.)), Align2::LEFT_CENTER, &more, face("semibold", 13.), c::CORAL().lerp_to_gamma(c::INK(), 0.6 * ease_hover(&res)));
                        app.news.older |= res.clicked();
                    }
                });
            });
        });
        if let Some(n) = to {
            self.news.selected.clone_from(&self.news.data.items[rows[n]].url);
            ui.ctx().request_repaint();
        }
    }
}

/// The refresh arrow, turning about `at` once a second: something is being fetched.
fn turning(p: &egui::Painter, at: Pos2, size: f32, color: Color32, time: f64) {
    let galley = p.layout_no_wrap("\u{e72c}".to_owned(), icon(size), color);
    let angle = (time.fract() * std::f64::consts::TAU) as f32;
    let half = egui::emath::Rot2::from_angle(angle) * (galley.size() / 2.);
    p.add(egui::epaint::TextShape::new(at - half, galley, color).with_angle(angle));
}

#[cfg(test)]
mod news_tests {
    use super::*;

    /// The newest releases are listed and the older ones at a press; the arrow keys go through them,
    /// and each is read beside the list.
    #[test]
    fn the_releases_are_gone_through_with_the_arrow_keys() {
        let dir = std::env::temp_dir().join(format!("lumegx-news-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(Root::at(&dir), Some("en".into()), Some(7));
        app.news.entered = true;
        app.news.last_try = feed::now();
        app.news.data.items = (1..=20).rev().map(|n| Item { group: 1, tag: "stable".into(), title: format!("v1.0.{n}"), body: format!("- change {n}"), url: format!("https://github.com/r/{n}"), ..Item::default() }).collect();
        let ctx = egui::Context::default();
        fonts(&ctx);
        style(&ctx);
        let frame = |app: &mut App, events: Vec<egui::Event>| {
            let input = egui::RawInput { screen_rect: Some(area(0., 0., 1440., 900.)), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.shell(ui, &ctx));
            out.textures_delta.clear();
            out.shapes.into_iter().filter_map(|s| match s.shape {
                egui::Shape::Text(t) if s.clip_rect.contains(t.visual_bounding_rect().center()) => Some((t.galley.text().to_owned(), t.visual_bounding_rect().center())),
                _ => None,
            }).collect::<Vec<_>>()
        };
        let has = |t: &[(String, Pos2)], s: &str| t.iter().any(|(x, _)| x == s);
        frame(&mut app, vec![]);
        let there = frame(&mut app, vec![]);
        assert!(has(&there, "LumeGX 1.0.20") && has(&there, "1.0.14") && !has(&there, "1.0.13"), "{there:?}");
        let down = egui::Event::Key { key: egui::Key::ArrowDown, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        frame(&mut app, vec![down]);
        frame(&mut app, vec![]);
        assert!(has(&frame(&mut app, vec![]), "LumeGX 1.0.19"));
        let at = there.iter().find(|(t, _)| t == "Show the 13 older ones").unwrap().1;
        frame(&mut app, vec![egui::Event::PointerMoved(at)]);
        for pressed in [true, false] {
            frame(&mut app, vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]);
        }
        frame(&mut app, vec![]);
        assert!(has(&frame(&mut app, vec![]), "1.0.13"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
