// The window's pages drawn into PNG files, with no window: egui's triangles filled on the CPU.
// `LUMEGX_SHOTS=<folder> cargo test -p larp-launcher snapshots -- --ignored`
#[cfg(test)]
mod snapshots {
    use super::*;
    use std::collections::HashMap;

    /// A texture as egui gives it: its width, height and premultiplied pixels.
    type Texture = (usize, usize, Vec<[f32; 4]>);

    fn take_in(textures: &mut HashMap<egui::TextureId, Texture>, delta: &egui::TexturesDelta) {
        for (id, change) in delta.set.iter().flat_map(|(id, all)| all.iter().map(move |one| (id, one))) {
            let egui::ImageData::Color(image) = &change.image;
            let [w, h] = image.resolution();
            let pixels: Vec<[f32; 4]> = image.pixels().iter().map(|p| p.to_array().map(|v| f32::from(v) / 255.)).collect();
            match change.pos {
                None => {
                    textures.insert(*id, (w, h, pixels));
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

    fn sample((w, h, pixels): &Texture, u: f32, v: f32) -> [f32; 4] {
        let (x, y) = (u * *w as f32 - 0.5, v * *h as f32 - 0.5);
        let (fx, fy) = (x - x.floor(), y - y.floor());
        let at = |dx: f32, dy: f32| {
            let px = (x.floor() + dx).clamp(0., *w as f32 - 1.) as usize;
            let py = (y.floor() + dy).clamp(0., *h as f32 - 1.) as usize;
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
        out.into_iter().flat_map(|p| [p[0], p[1], p[2], 1.]).map(|v| (v * 255.).round().clamp(0., 255.) as u8).collect()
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
        app.s.set("theme", &std::env::var("LUMEGX_SHOTS_LOOK").unwrap_or_else(|_| "lumegx".into()));
        for (file, folder) in [("D3D12Core.dll", "D3D12"), ("amd_fidelityfx_loader_dx12.dll", "fsr"), ("amd_fidelityfx_upscaler_dx12.dll", "fsr"), ("amd_fidelityfx_framegeneration_dx12.dll", "fsr")] {
            std::fs::create_dir_all(dir.join("bin").join(folder)).unwrap();
            // Any whole DLL counts as there.
            std::fs::copy("C:/Windows/System32/version.dll", dir.join("bin").join(folder).join(file)).unwrap();
        }
        each(&mut app);
        let ctx = egui::Context::default();
        fonts(&ctx);
        lumegx_hero::fonts::install_wordmark(&ctx);
        style(&ctx);
        let mut textures = HashMap::new();
        let mut last = None;
        for i in 0..8 {
            let screen_rect = Some(area(0., 0., size[0] as f32, size[1] as f32));
            let input = egui::RawInput { time: Some(i as f64 * 0.5), screen_rect, focused: true, events: events(i), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                app.shell(ui, &ctx);
                paint_glows(&ctx);
            });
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
            for (name, size) in [("default", [1160, 736]), ("small", [900, 560])] {
                for (page, called) in [(6, "home"), (6, "home-notices"), (6, "home-logs"), (6, "home-ready"), (6, "home-menu"), (2, "quality-focus"), (0, "game"), (0, "game-ready"), (1, "display"), (2, "quality"), (3, "controls-xbox"), (3, "controls-dualsense"), (3, "controls-keyboard"), (4, "advanced"), (5, "tools"), (7, "community"), (TROPHIES, "achievements")] {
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
                        let row = pos2(size[0] as f32 * 0.8, size[1] as f32 * if size[1] > 600 { 0.66 } else { 0.61 });
                        let button = |pressed| egui::Event::PointerButton { pos: row, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
                        let tab = egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
                        let events = |i: usize| match (*called, i) {
                            ("home-menu", 2) => vec![egui::Event::PointerMoved(row)],
                            ("home-menu", 3) => vec![button(true)],
                            ("home-menu", 4) => vec![button(false)],
                            // Once round the bar and on into the page.
                            ("quality-focus", 1..) => vec![tab.clone(), tab.clone(), tab.clone()],
                            _ => vec![],
                        };
                        shoot(file, lang, *page, *size, &events, |app| {
                            // The game is there: on the two pages that show it, and on all but the two that show it
                            // missing where LUMEGX_SHOTS_GAME names a folder to show (made here, and left).
                            let shown = std::env::var_os("LUMEGX_SHOTS_GAME").filter(|_| !matches!(*called, "home" | "game"));
                            if shown.is_some() || matches!(*called, "home-ready" | "game-ready") {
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
                                    app.reco_offer = Some(("RX 5700 XT, 8 GB, 1920 × 1080".into(), "FSR Quality  ·  30 FPS  ·  Xbox Series S".into(), vec![]));
                                }
                                "home-logs" => app.notice = true,
                                "controls-xbox" | "controls-dualsense" | "controls-keyboard" => {
                                    let device = ["controls-xbox", "controls-dualsense", "controls-keyboard"].iter().position(|n| n == called).unwrap();
                                    app.deck.open_on(&app.root.dir, &app.s, device);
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
