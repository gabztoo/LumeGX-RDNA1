// The window's pages drawn into PNG files, with no window: egui's triangles filled on the CPU.
// `LUMEGX_SHOTS=<folder> cargo test -p larp-launcher snapshots -- --ignored`
#[cfg(test)]
mod snapshots {
    use super::*;
    use std::collections::HashMap;

    /// A texture as egui gives it: its width, height and premultiplied pixels, and whether it repeats.
    type Texture = (usize, usize, Vec<[f32; 4]>, bool);

    fn take_in(textures: &mut HashMap<egui::TextureId, Texture>, delta: &egui::TexturesDelta) {
        for (id, change) in delta.set.iter().flat_map(|(id, all)| all.iter().map(move |one| (id, one))) {
            let egui::ImageData::Color(image) = &change.image;
            let [w, h] = image.resolution();
            let pixels: Vec<[f32; 4]> = image.pixels().iter().map(|p| p.to_array().map(|v| f32::from(v) / 255.)).collect();
            match change.pos {
                None => {
                    textures.insert(*id, (w, h, pixels, change.options.wrap_mode == egui::TextureWrapMode::Repeat));
                }
                Some([x, y]) => {
                    let to = textures.get_mut(id).unwrap();
                    for row in 0..h {
                        let at = (y + row) * to.0 + x;
                        to.2[at..at + w].copy_from_slice(&pixels[row * w..(row + 1) * w]);
                    }
                }
            }
        }
    }

    fn sample((w, h, pixels, repeat): &Texture, u: f32, v: f32) -> [f32; 4] {
        let (x, y) = (u * *w as f32 - 0.5, v * *h as f32 - 0.5);
        let (fx, fy) = (x - x.floor(), y - y.floor());
        let at = |dx: f32, dy: f32| {
            let place = |at: f32, n: usize| if *repeat { at.rem_euclid(n as f32) as usize % n } else { at.clamp(0., n as f32 - 1.) as usize };
            let (px, py) = (place(x.floor() + dx, *w), place(y.floor() + dy, *h));
            pixels[py * w + px]
        };
        let (a, b, c, d) = (at(0., 0.), at(1., 0.), at(0., 1.), at(1., 1.));
        std::array::from_fn(|i| (a[i] * (1. - fx) + b[i] * fx) * (1. - fy) + (c[i] * (1. - fx) + d[i] * fx) * fy)
    }

    fn fill(size: [usize; 2], textures: &HashMap<egui::TextureId, Texture>, meshes: &[egui::ClippedPrimitive]) -> Vec<u8> {
        let [w, h] = size;
        let mut out = vec![[0f32; 4]; w * h];
        for part in meshes {
            let egui::epaint::Primitive::Mesh(mesh) = &part.primitive else { continue };
            let Some(texture) = textures.get(&mesh.texture_id) else { continue };
            let clip = part.clip_rect;
            for tri in mesh.indices.chunks_exact(3) {
                let [a, b, c] = [0, 1, 2].map(|i| mesh.vertices[tri[i] as usize]);
                let edge = |p: Pos2, q: Pos2, x: f32, y: f32| (q.x - p.x) * (y - p.y) - (q.y - p.y) * (x - p.x);
                let whole = edge(a.pos, b.pos, c.pos.x, c.pos.y);
                if whole.abs() < 1e-6 {
                    continue;
                }
                let span = |lo: f32, hi: f32, max: usize| (lo - 0.5).ceil().max(0.) as usize..((hi - 0.5).ceil().max(0.) as usize).min(max);
                let xs = span(a.pos.x.min(b.pos.x).min(c.pos.x).max(clip.left()), a.pos.x.max(b.pos.x).max(c.pos.x).min(clip.right()), w);
                let ys = span(a.pos.y.min(b.pos.y).min(c.pos.y).max(clip.top()), a.pos.y.max(b.pos.y).max(c.pos.y).min(clip.bottom()), h);
                // An edge two triangles share is one's only.
                let owns = |p: Pos2, q: Pos2| {
                    let (dx, dy) = if whole > 0. { (q.x - p.x, q.y - p.y) } else { (p.x - q.x, p.y - q.y) };
                    dy < 0. || (dy == 0. && dx > 0.)
                };
                let own = [owns(b.pos, c.pos), owns(c.pos, a.pos), owns(a.pos, b.pos)];
                let colors = [a, b, c].map(|v| v.color.to_array().map(|v| f32::from(v) / 255.));
                for y in ys {
                    for x in xs.clone() {
                        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                        let k = [edge(b.pos, c.pos, px, py) / whole, edge(c.pos, a.pos, px, py) / whole, edge(a.pos, b.pos, px, py) / whole];
                        if (0..3).any(|i| k[i] < 0. || (k[i] == 0. && !own[i])) {
                            continue;
                        }
                        let mix = |f: [f32; 3]| f[0] * k[0] + f[1] * k[1] + f[2] * k[2];
                        let t = sample(texture, mix([a.uv.x, b.uv.x, c.uv.x]), mix([a.uv.y, b.uv.y, c.uv.y]));
                        let s: [f32; 4] = std::array::from_fn(|i| t[i] * mix([colors[0][i], colors[1][i], colors[2][i]]));
                        let to = &mut out[y * w + x];
                        for i in 0..4 {
                            to[i] = s[i] + to[i] * (1. - s[3]);
                        }
                    }
                }
            }
        }
        // What is seen through a rounded window: a desk of one colour.
        const DESK: [f32; 3] = [0.24, 0.42, 0.6];
        out.into_iter().flat_map(|p| [p[0] + DESK[0] * (1. - p[3]), p[1] + DESK[1] * (1. - p[3]), p[2] + DESK[2] * (1. - p[3]), 1.]).map(|v| (v * 255.).round().clamp(0., 255.) as u8).collect()
    }

    use pccheck::samples;

    /// A PC of the tests', changed, checked already, and nothing else in the way of a start.
    fn known(app: &mut App, change: impl FnOnce(&mut pccheck::Readings)) {
        let dir = app.s.get("game_dir").to_owned();
        let check = samples::with(|r| {
            r.game_dir = dir;
            change(r);
        });
        app.hw = Some(check.read.hw.clone());
        app.quick.pc.checker = pccheck::Checker::holding(check);
        app.pretend_start(|s| (s.has_agility, s.little_memory, s.no_upscaler) = (true, false, None));
    }

    /// A dozen tooltips side by side, as they open.
    fn tips(app: &App, ctx: &egui::Context) {
        use crate::pccheck::texts as words;
        let long = |id: &str| finder::entry(id).map(|e| titled(app.named(e.name), &app.pin_says(e))).unwrap();
        let files = app.game_files();
        let file = |key: &str| files.iter().find(|f| f.key == key).map(|f| titled(&f.name, &f.tip)).unwrap_or_default();
        let two = words::TWO_NETWORKS.get(app.lang);
        let why = |name: &str, kind: pccheck::LineKind| titled(name, kind.why().get(app.lang));
        let all = [
            two.to_owned(),
            format!("{WANTS}{}\n\n{}", words::NEEDS_DOWNLOAD.get(app.lang), two.split_once("\n\n").unwrap().1),
            long("real_frame_cap"),
            file("st_xess"),
            file("st_fsr"),
            file("rdn_name"),
            why(words::INTEGRITY.get(app.lang), pccheck::LineKind::Integrity),
            why(words::CARD_SLOT.get(app.lang), pccheck::LineKind::Lanes),
            titled(words::DRIVE_TYPE.get(app.lang), &format!("{WANTS}{}\n\n{}", words::WAITING.get(app.lang), words::WHY_DRIVE.get(app.lang))),
            long("sharpening"),
            long("fsr_version"),
            titled("PS5 Pro", &app.ps5_says()),
        ];
        let mut tall = [90.; 4];
        for (i, text) in all.iter().filter(|t| !t.is_empty()).enumerate() {
            let col = i % 4;
            let at = pos2(20. + 350. * col as f32, tall[col]);
            let r = egui::Area::new(egui::Id::unique(("tip_shot", i))).order(egui::Order::Foreground).fixed_pos(at).show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_max_width(280.);
                    tip_body(ui, text);
                });
            });
            tall[col] += r.response.rect.height() + 14.;
        }
    }
    /// Every rating, mark and light, over the page.
    fn gallery(app: &App, ctx: &egui::Context) {
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("gallery")));
        let r = area(360., 120., 560., 420.);
        p.rect_filled(r, 12., Color32::from_rgb(26, 24, 31));
        for (i, rating) in Rating::ALL.into_iter().enumerate() {
            let y = r.top() + 40. + 44. * i as f32;
            rating_bars(&p, pos2(r.left() + 24., y), rating);
            rating_pill(&p, pos2(r.left() + 260., y), rating, app.rating_word(rating));
        }
        for (i, mark) in [Mark::Fix, Mark::Better, Mark::Fine, Mark::Know, Mark::Unknown].into_iter().enumerate() {
            let at = pos2(r.left() + 320., r.top() + 40. + 44. * i as f32);
            draw_mark(&p, at, mark);
            p.text(at + vec2(26., 0.), Align2::LEFT_CENTER, app.mark_word(mark), face("semibold", 14.), mark.ink());
        }
        for (i, light) in [Light::Green, Light::Yellow, Light::Red, Light::Gray].into_iter().enumerate() {
            light_dot(&p, pos2(r.left() + 40. + 60. * i as f32, r.top() + 330.), light);
        }
    }

    /// One picture of the whole window: `each` sets the launcher up once it stands.
    fn shoot(to: &std::path::Path, lang: &str, page: usize, size: [usize; 2], events: &dyn Fn(usize) -> Vec<egui::Event>, each: impl FnOnce(&mut App)) {
        let dir = std::env::temp_dir().join(format!("lumegx-shots-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(dir.join("bin").join("larp.exe"), b"x").unwrap();
        let mut app = App::new(Root::at(&dir), Some(lang.into()), Some(page));
        app.intro_done = true;
        app.highlights = Highlights::load_as(&dir, true, "");
        app.notice = false;
        // What the Community page last fetched, and nothing asked of the network.
        app.news.data = Snapshot::load();
        app.news.entered = true;
        app.news.last_try = feed::now();
        app.trophies.steam_look = Some(channel().1);
        app.trophies.steam = InSteam::Out;
        app.hw = app.hw_rx.take().and_then(|rx| rx.recv().ok());
        app.has_rtx = true;
        app.s.set("upscaler", "fsr quality");
        // The time of day, as the settings keep it (`sky`): 0 is midday, 4 the classic sunset, 10 night.
        app.s.set("sky", std::env::var("LUMEGX_SHOTS_SKY").unwrap_or_else(|_| "4".into()));
        for (file, folder) in [("D3D12Core.dll", "D3D12"), ("amd_fidelityfx_loader_dx12.dll", "fsr"), ("amd_fidelityfx_upscaler_dx12.dll", "fsr"), ("amd_fidelityfx_framegeneration_dx12.dll", "fsr")] {
            std::fs::create_dir_all(dir.join("bin").join(folder)).unwrap();
            // Any whole DLL counts as there.
            std::fs::copy("C:/Windows/System32/version.dll", dir.join("bin").join(folder).join(file)).unwrap();
        }
        each(&mut app);
        // LUMEGX_SHOTS_TALL: as tall as this, to see the end of a long page.
        let size = std::env::var("LUMEGX_SHOTS_TALL").ok().and_then(|t| t.parse().ok()).map_or(size, |tall| [size[0], tall]);
        // LUMEGX_SHOTS_ROUND: the rounded window, in its margin.
        let round = std::env::var_os("LUMEGX_SHOTS_ROUND").is_some();
        app.quick.see_through = round;
        let size = if round { size.map(|v| v + 2 * MARGIN as usize) } else { size };
        let ctx = egui::Context::default();
        if let Ok(zoom) = std::env::var("LUMEGX_SHOTS_ZOOM") {
            ctx.set_zoom_factor(zoom.parse().unwrap());
        }
        fonts(&ctx);
        lumegx_hero::fonts::install_wordmark(&ctx);
        style(&ctx);
        let asks = app.quick.flash.as_ref().filter(|(id, _)| matches!(*id, "reset" | "cache")).map(|(id, _)| (*id, ()));
        let mut textures = HashMap::new();
        let mut last = None;
        // An opening, as it stands at the last of these frames.
        let shows = to.file_stem().unwrap().to_string_lossy().into_owned();
        for (called, short, at) in [("ny-surprise", false, 8.), ("ny-short", true, 2.), ("opening", false, 1.9)] {
            if shows.ends_with(called) {
                (app.intro_done, app.intro) = (false, Some(3.5 - at));
                NEW_YEAR_SPLASH.set(called == "ny-surprise");
                NEW_YEAR_SHORT.set(short);
            }
        }
        for i in 0..8 {
            let screen_rect = Some(area(0., 0., size[0] as f32, size[1] as f32));
            let input = egui::RawInput { time: Some(i as f64 * 0.5), screen_rect, focused: true, events: events(i), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                if app.hub.restart.is_some() {
                    // (Never run out in a picture: it would start a program.)
                    app.hub.restart = Some(std::time::Instant::now() + std::time::Duration::from_millis(4500));
                    app.count_down(&ctx);
                }
                app.shell(ui, &ctx);
                app.intro(&ctx);
                if shows.ends_with("-tips") {
                    tips(&app, &ctx);
                }
                paint_glows(&ctx);
                app.show_browser(&ctx);
                // The row of a question is where it was last lit up.
                if i == 3 && let Some((id, _)) = asks {
                    app.quick.pressed = ctx.data(|d| d.get_temp(egui::Id::unique(("row_at", id))));
                    app.quick.flash = None;
                    app.tool(id);
                }
                let _ = app.show_dialog(&ctx);
                if to.to_string_lossy().ends_with("-kit.png") {
                    gallery(&app, &ctx);
                }
            });
            // The disk is read beside.
            if app.browser.is_some() {
                std::thread::sleep(std::time::Duration::from_millis(80));
            }
            take_in(&mut textures, &out.textures_delta);
            out.textures_delta.clear();
            last = Some(out);
        }
        let out = last.unwrap();
        let meshes = ctx.tessellate(out.shapes, out.pixels_per_point);
        let pixels = fill(size, &textures, &meshes);
        image::save_buffer(to, &pixels, size[0] as u32, size[1] as u32, image::ColorType::Rgba8).unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    #[ignore = "writes pictures to LUMEGX_SHOTS, to be looked at"]
    fn every_page() {
        let to = PathBuf::from(std::env::var_os("LUMEGX_SHOTS").expect("LUMEGX_SHOTS"));
        let langs = std::env::var("LUMEGX_SHOTS_LANGS").unwrap_or_else(|_| "en".into());
        let only = std::env::var("LUMEGX_SHOTS_PAGES").unwrap_or_default();
        let mut shots = Vec::new();
        for lang in langs.split(',') {
            for (name, size) in [("default", [1440, 900]), ("small", [960, 560])] {
                for (page, called) in [(6, "home-files"), (6, "home-alone"), (6, "home-ticks"), (6, "home-pin-fg"), (6, "home-pin-mvfg"), (6, "home-pin-console"), (6, "home-pin-fsr"), (6, "home-pin-off"), (6, "themes-card"), (6, "themes-card-cyber"), (6, "themes-card-icy"), (6, "themes-card-eve"), (5, "themes-tools"), (5, "themes-tools-cyber"), (5, "themes-tools-icy"), (2, "themes-quality-icy"), (7, "reader"), (6, "home"), (6, "home-notices"), (1, "files-k"), (1, "files-over"), (1, "files-stop"), (6, "home-logs"), (6, "home-ready"), (6, "home-pin"), (6, "pins-drag"), (2, "pins-more"), (6, "home-language"), (2, "quality-choices"), (2, "quality-popup"), (2, "quality-fine"), (6, "bar-old-driver"), (6, "bar-pagefile"), (6, "bar-update"), (6, "bar-running"), (6, "bar-refused"), (6, "bar-upscaler"), (6, "pc"), (2, "pc-good"), (2, "pc-degraded"), (2, "pc-unfolded"), (2, "pc-defender"), (2, "pc-keys"), (2, "pc-fresh"), (2, "pc-fit"), (2, "pc-unidentified"), (2, "pc-again"), (6, "pc-checking"), (2, "kit"), (2, "quality-focus"), (0, "game"), (0, "game-ready"), (0, "game-light"), (0, "game-folders"), (2, "quality"), (2, "search"), (2, "search-empty"), (5, "undo"), (6, "keys"), (3, "controls-xbox"), (3, "controls-dualsense"), (3, "controls-keyboard"), (3, "controls-keyboard-all"), (3, "controls-numpad"), (3, "controls-changed"), (3, "controls-darner"), (3, "controls-keys-list"), (3, "controls-pad-list"), (3, "controls"), (2, "tips"), (3, "controls-mnk"), (2, "search-frame"), (2, "search-choices"), (5, "tools"), (5, "tools-scenes"), (6, "home-sky"), (6, "home-music"), (6, "home-music-songs"), (2, "files-bar"), (2, "files-gone"), (6, "own-home"), (6, "own-panel"), (0, "own-updates"), (0, "restarts"), (2, "quality-sky"), (0, "game-files"), (0, "game-files-fine"), (0, "game-console"), (0, "game-language"), (0, "game-back"), (0, "game-update"), (0, "game-clear"), (5, "tools-testers"), (5, "tools-reset"), (5, "tools-rdn"), (5, "tools-error"), (7, "community"), (7, "community-reports"), (7, "community-all"), (TROPHIES, "achievements"), (TROPHIES, "achievements-some"), (TROPHIES, "achievements-popup"), (TROPHIES, "achievements-popup-off"), (TROPHIES, "achievements-steam"), (6, "bar-update-panel"), (2, "presets"), (2, "presets-used"), (2, "presets-look"), (2, "presets-console"), (6, "presets-look-same"), (2, "presets-look-config"), (2, "presets-naming"), (2, "presets-refused"), (2, "presets-delete"), (2, "presets-many"), (2, "presets-many-open"), (2, "presets-keys"), (2, "pc-5700xt"), (2, "pc-xeon"), (2, "pc-refused"), (2, "presets-light"), (2, "presets-high"), (2, "quality-size"), (2, "quality-size-list"), (2, "quality-size-first"), (0, "game-rebar"), (0, "game-old-shaders"), (0, "game-clearing"), (6, "crash-question"), (6, "ny-surprise"), (6, "ny-short"), (6, "opening"), (6, "memory-note"), (6, "files-ask"), (6, "mfg-ask"), (6, "crash-note"), (2, "pc-rebar"), (2, "search-size")] {
                    if only.is_empty() || only.split(',').any(|o| o == called) {
                        shots.push((to.join(format!("{lang}-{name}-{called}.png")), called, lang, page, size));
                    }
                }
            }
        }
        // Four at a time: the rest of the PC stays free.
        let next = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|threads| {
            for _ in 0..4 {
                threads.spawn(|| {
                    while let Some((file, called, lang, page, size)) = shots.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                        let tab = egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
                        let hold = |y: f32| egui::Event::PointerMoved(pos2(150., y));
                        let events = |i: usize| match (*called, i) {
                            // Held at the second pin, taken to between the fourth and the fifth.
                            ("pins-drag", 1) => vec![hold(222.)],
                            ("pins-drag", 2) => vec![hold(222.), egui::Event::PointerButton { pos: pos2(150., 222.), button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }],
                            ("pins-drag", 3) => vec![hold(250.)],
                            ("pins-drag", 4..) => vec![hold(302.)],
                            // Once round the bar and on into the page.
                            ("quality-focus", 1..) => vec![tab.clone(), tab.clone(), tab.clone()],
                            _ => vec![],
                        };
                        shoot(file, lang, *page, *size, &events, |app| {
                            // The game is there: on the two pages that show it, and on all but the two that show it
                            // missing where LUMEGX_SHOTS_GAME names a folder to show (made here, and left).
                            let shown = std::env::var_os("LUMEGX_SHOTS_GAME").filter(|_| !matches!(*called, "home" | "game"));
                            if shown.is_some() || (matches!(*called, "home-ready" | "game-ready" | "game-files-fine" | "game-console" | "game-language" | "game-back" | "game-update" | "game-clear") || called.starts_with("bar-") || called.starts_with("pc-")) {
                                let game = shown.map_or_else(|| app.root.dir.join("game"), PathBuf::from);
                                std::fs::create_dir_all(&game).unwrap();
                                let exe = game.join("game_scarlett_master.exe");
                                if !exe.exists() {
                                    std::fs::write(exe, vec![0u8; 1 << 20]).unwrap();
                                }
                                // The real D3D12Core.dll, or Home says that it is missing.
                                if let Some(core) = std::env::var_os("LUMEGX_SHOTS_CORE") {
                                    std::fs::copy(core, app.root.dir.join("bin").join("D3D12").join("D3D12Core.dll")).unwrap();
                                }
                                app.s.set("game_dir", game.display().to_string());
                                if *called == "home-ready" {
                                    app.s.set("frame_generation", "mvfg auto 60");
                                }
                            }
                            match *called {
                                "home-notices" => {
                                    app.notice = true;
                                    app.reco_new = true;
                                    app.note_with("Update available: 1.0.17", "View", NoteAct::Updates(Vec::new()));
                                    app.note("Settings reset");
                                }
                                "home-logs" => app.notice = true,
                                "home-alone" | "home-ticks" => {
                                    let layer = app.root.layer.clone();
                                    (app.root.layer, app.root.alone, app.root.packaged, app.notice) = (None, true, true, true);
                                    app.s.set("game_dir", "");
                                    let files = app.display_files_for_test();
                                    (files.agility, files.fsr, files.dlss, files.game) = (false, false, false, GameExe::Missing);
                                    app.has_rtx = false;
                                    app.offer_first();
                                    // The same list, with what it cannot start without done.
                                    if *called == "home-ticks" {
                                        (app.root.layer, app.root.alone) = (layer, false);
                                        let files = app.display_files_for_test();
                                        (files.agility, files.fsr, files.game) = (true, true, GameExe::Ok);
                                    }
                                }
                                "home-files" => {
                                    for dll in ["D3D12/D3D12Core.dll", "fsr/amd_fidelityfx_loader_dx12.dll"] {
                                        let _ = std::fs::rename(app.root.dir.join("bin").join(dll), app.root.dir.join("bin").join(format!("{dll}.off")));
                                    }
                                    let files = app.display_files_for_test();
                                    (files.agility, files.game) = (false, GameExe::Ok);
                                    app.offer_first();
                                }
                                name if name.starts_with("presets") => {
                                    // As many configs and lines as there can be in two of them, else a few.
                                    let many = name.starts_with("presets-many");
                                    app.open_shelf(&app.s.clone());
                                    let mut time = 1_798_300_000;
                                    let mut set = |app: &mut App, key: &str, value: &str| {
                                        time += if many { 9_000 } else { 40_000 };
                                        app.set_choice(key, value);
                                        let preset = profiles::detect(&app.s, &app.here());
                                        app.quick.shelf.look(&app.s, preset, time);
                                    };
                                    set(app, "resolution", "1920x1080");
                                    let keep = |app: &mut App, name: &str| {
                                        let now = app.history_rows().iter().find(|r| r.now).unwrap().id;
                                        app.save_as(now, name, false).unwrap();
                                    };
                                    keep(app, "Smooth driving");
                                    set(app, "resolution", "2560x1440");
                                    set(app, "frame_rate", "30");
                                    keep(app, "Best picture");
                                    if many {
                                        for i in 0..28 {
                                            set(app, "exposure", &format!("0.{}", i % 9 + 1));
                                            set(app, "draw_scale", ["40%", "60%", "80%", "125%"][i % 4]);
                                            keep(app, &format!("Config with a longer name {i}"));
                                        }
                                    }
                                    if name != "presets-used" {
                                        set(app, "upscaler", "game taa");
                                        set(app, "texture_detail", "1 level down");
                                        set(app, "frame_rate", "60");
                                    }
                                    app.open_presets();
                                    match name {
                                        "presets-look" => app.open_best_fit(),
                                        "presets-light" => app.look_at(Named::Preset(profiles::Id::Optimized)),
                                        "presets-high" => app.look_at(Named::Preset(profiles::Id::High)),
                                        "presets-console" => {
                                            app.set_choice("console", "series-x");
                                            app.open_best_fit();
                                        }
                                        "presets-look-same" => {
                                            app.set_profile(profiles::Id::High);
                                            app.look_at(Named::Preset(profiles::Id::High));
                                        }
                                        "presets-look-config" => app.look_at(Named::Config("Best picture".into())),
                                        "presets-naming" | "presets-refused" => {
                                            app.begin_naming(Spot::Current);
                                            let naming = app.quick.presets.naming.as_mut().unwrap();
                                            naming.text = if name == "presets-naming" { "Everyday 60" } else { "Best picture" }.into();
                                            naming.refused = (name == "presets-refused").then_some(Refused::Taken);
                                        }
                                        "presets-delete" => app.quick.presets.deleting = Some(("Best picture".into(), None)),
                                        "presets-many-open" => (app.quick.presets.all_configs, app.quick.presets.all_steps) = (true, true),
                                        "presets-keys" => app.quick.presets.spot = Some(Spot::Preset(profiles::Id::Balanced)),
                                        _ => {}
                                    }
                                }
                                "pins-drag" => {}
                                "game" => known(app, |_| ()),
                                "pins-more" => {
                                    rdnative::tests::installed_with(&app.root.dir.join("bin"), "cmd");
                                    app.s.set("extra", "LARP_FOG=0");
                                    app.s.set("pins", "resolution real_frame_cap render_size fg_rate extra rdn");
                                    app.open_pop(Pop::One("rdn"), Rect::NOTHING);
                                }
                                "home-pin-fg" | "home-pin-mvfg" | "home-pin-console" | "home-pin-off" | "home-pin-fsr" => {
                                    app.has_rtx = false;
                                    known(app, |r| (r.hw.gpu, r.hw.vram_gb) = (if *called == "home-pin-mvfg" { "AMD Radeon RX 9070 XT" } else { "AMD Radeon RX 5700 XT" }.into(), 7.98));
                                    app.s.set("upscaler", if *called == "home-pin-off" { "game taa" } else { "fsr quality" });
                                    app.s.set("frame_generation", if *called == "home-pin-mvfg" { "mvfg 3x" } else { "fsr 2x" });
                                    app.display_files();
                                    let mut files = app.quick.files.take().unwrap();
                                    let f = std::rc::Rc::get_mut(&mut files).unwrap();
                                    (f.fsr, f.helix_fsr) = (true, Some("helixsr-fsr".into()));
                                    f.checked += std::time::Duration::from_secs(600);
                                    *app.quick.files.borrow_mut() = Some(files);
                                    app.open_pop(Pop::One(match *called { "home-pin-fsr" | "home-pin-off" => "upscaler", "home-pin-console" => "console", _ => "frame_generation" }), Rect::NOTHING);
                                }
                                "home-pin" => {
                                    // (HelixSR is here, without its second network.)
                                    app.has_rtx = false;
                                    app.s.set("upscaler", "dlss 73%");
                                    app.display_files();
                                    let mut files = app.quick.files.take().unwrap();
                                    let f = std::rc::Rc::get_mut(&mut files).unwrap();
                                    (f.fsr, f.helix) = (true, Some("helixsr.dll".into()));
                                    f.checked += std::time::Duration::from_secs(600);
                                    *app.quick.files.borrow_mut() = Some(files);
                                    app.open_pop(Pop::One("upscaler"), Rect::NOTHING);
                                },
                                "home-language" => app.open_pop(Pop::Language, Rect::NOTHING),
                                "quality-choices" => app.open_pop(Pop::Choices("upscaler"), Rect::NOTHING),
                                "quality-popup" => app.open_pop(Pop::More(More::Stutter), Rect::NOTHING),
                                "quality-fine" => app.go_to("mesh_defer"),
                                "pc" => app.open_pc_check(),
                                "pc-good" | "pc-fresh" | "pc-fit" | "pc-degraded" | "pc-5700xt" | "pc-xeon" | "pc-refused" | "pc-unfolded" | "pc-defender" | "pc-unidentified" | "pc-keys" | "bar-pagefile" => {
                                    known(app, |r| match *called {
                                        "pc-fresh" => {
                                            (r.hw.gpu, r.hw.vram_gb) = ("AMD Radeon RX 5700 XT".into(), 7.98);
                                            (r.game_dir, r.drive, r.lumegx_drive) = (String::new(), None, Some(system::Drive::Nvme));
                                            r.rebar = Some(system::Rebar::On);
                                            r.integrity = Some(false);
                                            (r.facts.lanes, r.facts.lanes_max, r.facts.ram_sticks) = (Some(16), Some(16), Some(4));
                                            r.in_use = Some(system::InUse { ram_gb: 47.9, free_gb: 30.2, up_h: 78. });
                                        }
                                        "pc-good" => {
                                            (r.hw.gpu, r.hw.vram_gb) = ("AMD Radeon RX 7900 XTX".into(), 23.98);
                                            r.in_use = Some(system::InUse { ram_gb: 31.9, free_gb: 26.8, up_h: 5.5 });
                                            r.lumegx_drive = Some(system::Drive::Nvme);
                                        }
                                        "pc-unidentified" => {
                                            (r.hw.gpu, r.hw.vram_gb, r.drive) = ("AMD Radeon(TM) Graphics".into(), 0.5, None);
                                            r.hw.ram_gb = 15.9;
                                        }
                                        "pc-5700xt" | "pc-xeon" => {
                                            (r.hw.gpu, r.hw.vram_gb, r.hw.ram_gb) = ("AMD Radeon RX 5700 XT".into(), 7.98, 15.9);
                                            r.in_use = Some(system::InUse { ram_gb: 15.9, free_gb: 6.4, up_h: 76.9 });
                                            r.hw.cpu_name = Some(if *called == "pc-xeon" { "Intel(R) Xeon(R) CPU E5-2650 v2 @ 2.60GHz" } else { "AMD Ryzen 7 3700X 8-Core Processor" }.into());
                                        }
                                        "pc-refused" => {
                                            (r.hw.gpu, r.hw.vram_gb) = ("Radeon RX 580 Series".into(), 8.);
                                            (r.hw.card_refused, r.hw.too_old) = (true, Some("Radeon RX 580 Series".into()));
                                        }
                                        _ => {
                                            (r.hw.gpu, r.hw.vram_gb, r.hw.ram_gb) = ("AMD Radeon RX 5500 XT".into(), 7.98, 15.9);
                                            r.hw.cpu_name = Some("AMD Ryzen 5 3600 6-Core Processor".into());
                                            r.page_file = Some(samples::file(15.9, 2., &[]));
                                            r.hw.driver = Some(drivers::Found::of(samples::amd("26.9.1", ""), false));
                                            r.free = Some(pccheck::Room { gb: 21.4, on: Some("C:".into()), want: 25.0, cache_alone: false });
                                        }
                                    });
                                    if called.starts_with("pc") {
                                        app.open_pc_check();
                                    }
                                    match *called {
                                        "pc-unfolded" => (app.quick.pc.open, app.quick.pc.reveal) = (Some(PcLine::Setup(LineKind::Integrity)), REVEAL),
                                        "pc-fit" => app.quick.pc.open = Some(PcLine::BestFit),
                                        "pc-defender" => (app.quick.pc.open, app.quick.pc.reveal) = (Some(PcLine::Setup(LineKind::Defender)), REVEAL),
                                        "pc-5700xt" => (app.quick.pc.open, app.quick.pc.reveal) = (Some(PcLine::Setup(LineKind::InUse)), REVEAL),
                                        "pc-xeon" => app.quick.pc.open = Some(PcLine::Part(PartKind::Processor)),
                                        "pc-refused" | "pc-unidentified" => app.quick.pc.open = Some(PcLine::Part(PartKind::Card)),
                                        "pc-keys" => (app.quick.pc.open, app.quick.pc.at) = (Some(PcLine::Setup(LineKind::PageFile)), Some(PcStop::Button(PcLine::Setup(LineKind::PageFile)))),
                                        _ => {}
                                    }
                                }
                                "pc-again" => {
                                    known(app, |r| r.hw.gpu = "AMD Radeon(TM) Graphics".into());
                                    app.quick.pc.checker = pccheck::Checker::waiting(app.quick.pc.checker.check().cloned());
                                    app.open_pc_check();
                                }
                                "pc-checking" => {
                                    known(app, |_| {});
                                    app.quick.pc.checker = pccheck::Checker::waiting(None);
                                    app.open_pc_check();
                                }
                                "bar-old-driver" | "bar-update" | "bar-update-panel" | "bar-refused" | "bar-upscaler" => {
                                    known(app, |r| {
                                        if matches!(*called, "bar-old-driver" | "bar-refused") {
                                            r.hw.card_refused = *called == "bar-refused";
                                            r.hw.driver = Some(drivers::Found::of(samples::amd("24.1.1", "1-20-2024"), r.hw.card_refused));
                                        }
                                    });
                                    if *called == "bar-upscaler" {
                                        app.pretend_start(|s| (s.has_agility, s.little_memory, s.no_upscaler) = (true, false, Some("FSR")));
                                    }
                                    if called.starts_with("bar-update") {
                                        let mut new = update::from_tag("v9.9.9").unwrap();
                                        new.body = "## What's new\n- **Open water reflects the sky again.** It was too dark by day and black at dusk.\n- Simple lighting: less glare from windows, and steadier rooms.\n- One known cause of lost RX 5000 cards is dealt with.\n- More".into();
                                        app.check = Check::New(new);
                                    }
                                    if *called == "bar-update-panel" {
                                        app.open_pop(Pop::Update, area(990. + MARGIN, 840. + MARGIN, 120., 30.));
                                    }
                                }
                                "bar-running" => {
                                    app.quick.started_with = Some(app.play_rows());
                                    app.game_was_running = true;
                                }
                                "game-files" | "game-files-fine" => {
                                    app.has_rtx = false;
                                    if *called == "game-files-fine" {
                                        // All that it needs is there, and some of the rest.
                                        app.display_files();
                                        let f = app.quick.files.get_mut().as_mut().map(|f| std::rc::Rc::get_mut(f).unwrap()).unwrap();
                                        (f.agility, f.fsr) = (true, true);
                                        f.checked += std::time::Duration::from_secs(600);
                                    }
                                    app.go_to("parts");
                                }
                                // A release of the launcher's own, with the game's up to date.
                                "own-home" | "own-panel" | "own-updates" => {
                                    (app.root.packaged, app.root.version) = (true, "1.0.17".into());
                                    app.check = Check::Latest;
                                    let body = "## What's new\n- The time of day changes the menus too.\n- Cyber noir is violet, and each theme has lettering of its own.\n- Forty languages.".to_owned();
                                    let new = Release { ready: true, vista: true, bytes: 55_000_000, body, ..update::from_tag("v4.1.0").unwrap() };
                                    app.hub.vista = Catalog { history: vec![new], fallback: false };
                                    match *called {
                                        "own-panel" => app.open_pop(Pop::Update, area(990. + MARGIN, 840. + MARGIN, 120., 30.)),
                                        "own-updates" => app.hub.jump = true,
                                        _ => {}
                                    }
                                }
                                "files-gone" | "restarts" => {
                                    (app.root.packaged, app.root.version) = (true, "1.0.16".into());
                                    app.check = Check::New(Release { ready: true, bytes: 26_400_000, ..update::from_tag("v1.0.17").unwrap() });
                                    if *called == "restarts" {
                                        app.hub.coming = "1.0.17".into();
                                        app.hub.restart = Some(std::time::Instant::now() + std::time::Duration::from_secs(600));
                                        app.hub.jump = true;
                                    } else {
                                        app.root.layer = None;
                                        app.open_pop(Pop::More(More::Files), area(0., 700., 290., 46.));
                                    }
                                }
                                "game-console" => app.open_pop(Pop::Choices("console"), Rect::NOTHING),
                                "game-language" => app.open_pop(Pop::Choices("language"), Rect::NOTHING),
                                "game-back" => {
                                    let mut r = update::from_tag("v1.0.15").unwrap();
                                    r.restore = Some(app.root.dir.join("backup"));
                                    app.hub.backup = Some(r);
                                    app.go_to("rollback");
                                }
                                "game-update" => {
                                    (app.root.packaged, app.root.version) = (true, "1.0.16".into());
                                    app.check = Check::New(update::from_tag("v1.0.17").unwrap());
                                    app.hub.failed = Some((update::from_tag("v1.0.17").unwrap(), "the connection was closed".into()));
                                    app.hub.port.history = vec![update::from_tag("v1.0.17").unwrap(), update::from_tag("v1.0.16").unwrap()];
                                    app.page = 0;
                                    app.hub.jump = true;
                                }
                                // Asked beside its row, as its button does.
                                "game-clear" | "tools-reset" => app.go_to(if *called == "tools-reset" { "reset" } else { "cache" }),
                                "tools-testers" => app.go_to("extra"),
                                "tools-rdn" => {
                                    rdnative::tests::installed_with(&app.root.dir.join("bin"), "cmd");
                                    app.s.set("rdnative_looked", paths::unix_now().to_string());
                                    app.s.set("rdnative_newest", "v0.9.16");
                                }
                                "tools-error" => app.say("The settings could not be exported.\n\nWindows says: access is denied. (os error 5)", Kind::Error),
                                // A render size of its own, on a card with little memory.
                                "quality-size" | "quality-size-list" | "quality-size-first" => {
                                    known(app, |r| (r.hw.gpu, r.hw.vram_gb) = ("AMD Radeon RX 5600 XT".into(), 5.98));
                                    let size = if *called == "quality-size-first" { "fsr ultra performance" } else { "fsr 72%" };
                                    app.s.set("upscaler", size);
                                    app.s.set("frame_generation", "fsr auto 40");
                                    app.s.set("pins", "upscaler simple_light frame_rate");
                                    if *called == "quality-size-list" {
                                        app.open_pop(Pop::Choices("upscaler"), Rect::NOTHING);
                                    }
                                }
                                "search-size" => app.begin_search("render size"),
                                "game-rebar" | "game-old-shaders" | "game-clearing" => {
                                    let gb = |n: f64| (n * f64::from(1 << 30)) as u64;
                                    let size = crate::cachesize::Size { all: gb(9.4), old: gb(6.1) };
                                    app.cache = Some(services::CacheLook { filled: true, size: Some(size), free: Some(gb(30.)) });
                                    app.rebar = Some((Some(system::Rebar::DeveloperMode), format!("{}\n{}", app.s.get("extra"), app.hw.as_ref().unwrap().gpu)));
                                    match *called {
                                        "game-old-shaders" => app.go_to("cache"),
                                        "game-clearing" => {
                                            let (tx, done) = channel();
                                            std::mem::forget(tx);
                                            app.task = Some(Task { work: Work::ClearOld, progress: std::sync::Arc::new(std::sync::Mutex::new("1234".into())), done });
                                        }
                                        _ => {}
                                    }
                                }
                                "pc-rebar" => {
                                    known(app, |r| r.rebar = Some(system::Rebar::Bios));
                                    app.open_pc_check();
                                    app.quick.pc.open = Some(PcLine::Setup(LineKind::Rebar));
                                }
                                "memory-note" => {
                                    app.tell_crash("0xc000012d".into(), "2026-12-28 14:02", false, None);
                                    app.offer_page_file(app.quick.notes.len() - 1);
                                }
                                "files-ask" => app.ask_with_files(3, "a.rpf\nb.rpf".into(), Then::Nothing),
                                "mfg-ask" => {
                                    let labels = [app.tr("Desactivarlo e iniciar", "Desativar e abrir", "Turn it off and start").to_owned(), app.t("b_card_anyway").to_owned(), app.tr("Cancelar", "Cancelar", "Cancel").to_owned()];
                                    app.ask_three(fmt(app.t("m_mfg_missing"), &["D:\\LumeGX\\mfg"]), Kind::Warning, labels, Then::MfgOff, Then::Play(1), Then::Nothing);
                                }
                                "crash-note" => app.tell_crash("The game closed.".into(), "2026-12-28 14:02", false, None),
                                // (As `tell_crash` puts it where a build has a place to send to.)
                                "crash-question" => {
                                    let labels = ["b_send_once", "b_send_always", "b_no"].map(|key| app.t(key).to_owned());
                                    let text = format!("The game closed with an error last time (2026-12-28 14:02).\n\n{}\n\n{}", app.t("rdn_was_on"), app.t("m_crash_send"));
                                    app.ask_three(text, Kind::Warning, labels, Then::SendOnce(String::new()), Then::SendAlways, Then::Nothing);
                                    let ticks = vec![(app.t("rdn_turn_off").to_owned(), Ticked::ExtensionOff, true), (app.t("b_never_ask").to_owned(), Ticked::NeverAsk, false)];
                                    app.dialogs.back_mut().unwrap().ticks = ticks;
                                }
                                // (In its own letters where they run from the right.)
                                "search" => app.begin_search(if app.lang.rtl() { crate::texts::text(app.lang, "render_size") } else { "laggy" }),
                                "search-frame" => app.begin_search("frame"),
                                "search-choices" => {
                                    app.begin_search("window mode");
                                    app.quick.unfolded = Some("window_mode");
                                }
                                "community-reports" => {
                                    app.news.tab = 4;
                                    app.news.query = "Ryzen".into();
                                }
                                "community-all" => app.news.tab = 0,
                                "controls-mnk" => app.s.set("input", "mnk"),
                                "achievements-some" | "achievements-popup" | "achievements-popup-off" | "achievements-steam" => {
                                    for (id, percent) in [(55, 0), (13, 40), (20, 100), (25, 100), (30, 100), (31, 100), (33, 100), (12, 75), (40, 100)] {
                                        app.trophies.progress.take(larp_achievements::Update { id, percent }, 1_797_000_000 + u64::from(id) * 7000);
                                    }
                                    app.trophies.looked = Some(std::time::Instant::now() + std::time::Duration::from_secs(600));
                                    match *called {
                                        "achievements-popup" => app.open_pop(Pop::Trophy, Rect::NOTHING),
                                        "achievements-popup-off" => {
                                            app.s.set("achievement_popup", "off");
                                            app.s.set("achievement_place", "top-right");
                                            app.open_pop(Pop::Trophy, Rect::NOTHING);
                                        }
                                        "achievements-steam" => {
                                            app.trophies.steam = InSteam::In { page: false };
                                            app.open_pop(Pop::Steam, Rect::NOTHING);
                                        }
                                        _ => {}
                                    }
                                }
                                "search-empty" => app.begin_search(""),
                                "home-sky" | "quality-sky" => app.open_pop(Pop::Sky, Rect::NOTHING),
                                "home-music" => app.open_pop(Pop::Sound, Rect::NOTHING),
                                "home-music-songs" => {
                                    app.open_pop(Pop::Sound, Rect::NOTHING);
                                    app.quick.songs_open = true;
                                }
                                // The game's files from their button in the top bar.
                                // The themes: the sun button's card and Tools, with each chosen.
                                "themes-card" | "themes-card-cyber" | "themes-card-icy" | "themes-card-eve" | "themes-tools" | "themes-tools-cyber" | "themes-tools-icy" | "themes-quality-icy" => {
                                    if called.ends_with("eve") {
                                        // New Year's, whatever the date: its note stands over the themes.
                                        (app.sky.eve, app.sky.eve_seen) = (true, Some(f64::MAX));
                                    }
                                    app.s.set("sky_theme", if called.ends_with("cyber") { "cyber-noir" } else if called.ends_with("icy") { "icy" } else { "original" });
                                    if called.contains("card") {
                                        app.open_pop(Pop::Sky, Rect::NOTHING);
                                    } else if called.contains("tools") {
                                        app.go_to("sky");
                                    }
                                }
                                // A page of text the notes led to.
                                "reader" => {
                                    let text = "# Changelog\n\n## 1.0.17\n\n### New\n\n- **Profile manager.** The presets chosen for your PC and your own profiles are in one menu.\n- The music has one card: the song, the way on and back, and the level.\n- Frame generation waits one frame less. To go back, set `LARP_FG_QUEUE=2` in the environment variables.\n\n### Fixed\n\n- The game's files, opened from the side panel, close with another press there.\n- With `LARP_SHADER_NOTICE=0` the notice no longer shows at the first start.\n\nThe rest is in [the full changelog](https://github.com/a/b/blob/main/CHANGELOG.md).\n".to_owned();
                                    app.quick.reader = Some(Reader { url: "https://github.com/a/b/blob/main/docs/RELEASE-NOTES.md".into(), name: "RELEASE-NOTES.md".into(), got: Default::default(), text: Some(Ok(text)) });
                                }
                                "files-k" | "files-over" | "files-stop" => {
                                    let f = app.display_files_for_test();
                                    (f.helix, f.helix_fg, f.helix_k, f.fsr) = (if *called != "files-over" { Some("helixsr.dll".into()) } else { None }, true, None, true);
                                    app.has_rtx = false;
                                    app.open_pop(Pop::More(More::Files), area(0., 700., 290., 46.));
                                    if *called == "files-stop" {
                                        app.task = Some(Task { work: Work::Deps(vec![deps::Set::PresetK]), progress: Arc::new(Mutex::new("HelixSR-3.4.1.zip: 112 / 281 MB".into())), done: channel().1 });
                                    }
                                    if *called == "files-over" {
                                        app.quick.in_pop = true;
                                        app.quick.pressed_in = Some(area(330., 420., 520., 60.));
                                        app.ask(app.t("m_rdn_warn_ask"), Kind::Question, Then::ExtensionOn);
                                        app.quick.in_pop = false;
                                    }
                                }
                                "files-bar" => {
                                    app.open_pop(Pop::More(More::Files), area(0., 700., 290., 46.));
                                }
                                "tools-scenes" => {
                                    app.go_to("sky");
                                    app.sky.all = true;
                                    app.s.set("sky_clock", "on");
                                    app.s.set("sky_rise", "7:00");
                                }
                                "undo" => app.quick.undo = Some(Undo { id: "draw_scale", before: app.s.clone(), at: 0. }),
                                "keys" => app.quick.pop = Some(Pop::Shortcuts),
                                "game-light" => {
                                    app.beckon = Some(Beckon { since: 0., opened: true, leaving: None });
                                    app.folder_rx = Some(channel().1);
                                }
                                "game-folders" => {
                                    let games = app.root.dir.join("Games");
                                    for name in ["Emulation/Dreamcast", "Emulation/PlayStation", "Emulation/PlayStation/Saves", "Backups", "Emulation", "GTA VI", "Launchers", "Mods", "Old installs", "Recordings", "Screenshots", "Soundtracks", "Tools"] {
                                        std::fs::create_dir_all(games.join(name)).unwrap();
                                    }
                                    std::fs::write(games.join("GTA VI").join(paths::GAME_EXE), vec![0u8; 1 << 20]).unwrap();
                                    app.s.set("game_dir", games.display().to_string());
                                    app.open_browser();
                                    let b = app.browser.as_mut().unwrap();
                                    b.show_open(&["Emulation", "PlayStation"]);
                                }
                                "controls-xbox" | "controls-dualsense" | "controls-pad-list" | "controls-keyboard" | "controls-keyboard-all" | "controls-numpad" | "controls-changed" | "controls-darner" | "controls-keys-list" => {
                                    let device = match *called {
                                        "controls-xbox" | "controls-pad-list" => 0,
                                        "controls-dualsense" => 1,
                                        _ => 2,
                                    };
                                    // (Not Classic PC: the picture shows the keys in use.)
                                    app.s.set("keyboard", if *called == "controls-darner" { "darner" } else { "modern" });
                                    app.open_editor(device == 2, Rect::NOTHING);
                                    app.deck.open_on(&app.root.dir, &app.s, device);
                                    app.deck.pose(called);
                                }
                                _ => {}
                            }
                        });
                    }
                });
            }
        });
    }
}
