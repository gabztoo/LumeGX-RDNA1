//! The live scenes over the still picture of the hour: the designer's player (`live.rs`) on a
//! thread of its own says what there is to draw, some fifteen times a second, and the graphics card
//! draws it into the picture Home shows (`scene_gl.rs`). It plays while Home is seen and asks for
//! it; left alone it stops within a second, and lets its drawings go after a while.

use crate::{coast, live, scene_gl, sky};
use sky::Theme;
use eframe::egui;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

/// How the picture is put on the window: the same from the window's thread and from this one.
pub const OPTIONS: egui::TextureOptions = egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };

/// A frame's time (15 a second), and the least rest between two: a slow PC plays fewer frames at the same speed.
const FRAME: Duration = Duration::from_millis(66);
const BREATH: Duration = Duration::from_millis(8);
/// Not asked to play for this long, it stops: the window is hidden, or has gone.
const HEARD: Duration = Duration::from_secs(1);
/// At rest for this long, the drawings and the maps are let go (some 80 MB).
const REST: Duration = Duration::from_secs(20);

/// A still picture of the hour, whole: its pixels, what it was drawn from, and where it is shown.
struct Base {
    rgb: Vec<u8>,
    moment: sky::Moment,
    u: f32,
    picture: egui::TextureHandle,
}

enum Msg {
    Base(Box<Base>),
    /// The picture is the window's own for now (it is changing, or it is another night's).
    Still,
    /// Play on, with the player's own motion or without.
    Play(bool),
}

/// The window's end of it.
pub struct Stage {
    to: Sender<Msg>,
}

impl Stage {
    /// `ready` is called as the picture changes.
    pub fn new(ready: impl Fn() + Send + 'static, card: Arc<scene_gl::Card>) -> Stage {
        let (to, from) = channel();
        std::thread::spawn(move || work(&from, &ready, &card));
        Stage { to }
    }
    /// A new still picture, whole: it gets the plate, is shown on `picture`, and is played on there by the card.
    pub fn base(&self, rgb: Vec<u8>, moment: sky::Moment, u: f32, picture: egui::TextureHandle) {
        let _ = self.to.send(Msg::Base(Box::new(Base { rgb, moment, u, picture })));
    }
    pub fn still(&self) {
        let _ = self.to.send(Msg::Still);
    }
    /// Asked every frame in which Home is seen and may move.
    pub fn play(&self, motion: bool) {
        let _ = self.to.send(Msg::Play(motion));
    }
}

/// What is read once for a theme, and let go at rest or with another theme.
struct Parts {
    theme: Theme,
    sheet: live::Sheet,
    /// What says which leaves move in a breeze, as it was read.
    sway: Vec<u8>,
    live: live::Live,
    names: Vec<String>,
    plate: Vec<u8>,
    maps: Arc<sky::Maps>,
    player: live::Player,
}

/// A theme's scenes and their drawings: `live.json` (deflated as the program is built, `build.rs`), and paint
/// (RGBA), light, mask and sway.
fn files(theme: Theme) -> (&'static [u8], [&'static [u8]; 4]) {
    match theme {
        Theme::Original => (include_bytes!(concat!(env!("OUT_DIR"), "/live-original.z")), [include_bytes!("../assets/sky/live/paint.webp"), include_bytes!("../assets/sky/live/light.webp"), include_bytes!("../assets/sky/live/mask.webp"), include_bytes!("../assets/sky/live/sway.webp")]),
        Theme::CyberNoir => (include_bytes!(concat!(env!("OUT_DIR"), "/live-cyber-noir.z")), [include_bytes!("../assets/themes/cyber-noir/live/paint.webp"), include_bytes!("../assets/themes/cyber-noir/live/light.webp"), include_bytes!("../assets/themes/cyber-noir/live/mask.webp"), include_bytes!("../assets/themes/cyber-noir/live/sway.webp")]),
        Theme::Icy => (include_bytes!(concat!(env!("OUT_DIR"), "/live-icy.z")), [include_bytes!("../assets/themes/icy/live/paint.webp"), include_bytes!("../assets/themes/icy/live/light.webp"), include_bytes!("../assets/themes/icy/live/mask.webp"), include_bytes!("../assets/themes/icy/live/sway.webp")]),
    }
}

fn read(theme: Theme) -> Option<Parts> {
    let (json, [paint, light, mask, sway]) = files(theme);
    let json = String::from_utf8(miniz_oxide::inflate::decompress_to_vec(json).ok()?).ok()?;
    let json = live::J::parse(&json);
    let rgb = |bytes: &'static [u8]| image::load_from_memory(bytes).ok().map(|i| i.into_rgb8().into_raw());
    let rgba = |bytes: &'static [u8]| image::load_from_memory(bytes).ok().map(|i| i.into_rgba8().into_raw());
    let (paint, light, mask, sway, maps) = std::thread::scope(|threads| {
        let paint = threads.spawn(|| rgba(paint));
        let light = threads.spawn(|| rgb(light));
        let mask = threads.spawn(|| rgb(mask));
        let sway = threads.spawn(|| rgb(sway));
        let maps = sky::maps(theme);
        (paint.join().ok().flatten(), light.join().ok().flatten(), mask.join().ok().flatten(), sway.join().ok().flatten(), maps)
    });
    let maps = maps?;
    let sway = sway?;
    let sheet = live::Sheet::new(&json, paint?, light?, mask?, &sway);
    let live = live::Live::new(&json, &sheet);
    let names = json.get("numbers").a().iter().map(|n| n.s().to_owned()).collect();
    // (The same plate in every theme.)
    let plate = rgba(include_bytes!("../assets/sky/live/plate.webp")).filter(|p| p.len() == 74 * 37 * 4)?;
    // (Another order of scenes at every start.)
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(12345, |d| d.as_nanos() as u64);
    let mut player = live::Player::new(&live, seed);
    if let sky::Maps::Icy(m) = &*maps {
        // The northern lights move, at the hours that have them.
        let small = |m: &'_ crate::icy::Map| (m.w, m.h);
        let ((bw, bh), (xw, xh)) = (small(&m.mount_blur), small(&m.mix_blur));
        player.lights = Some(live::NorthernLights::new(&m.mount.px, &m.mix.px, &m.light.px, &m.soft.px, (bw, bh, &m.mount_blur.px), (xw, xh, &m.mix_blur.px)));
    }
    Some(Parts { theme, sheet, sway, live, names, plate, maps, player })
}

/// What the plate needs of a theme: its looks through the day and the plate's own picture. Read once, and small.
fn plate_parts(theme: Theme) -> Option<&'static (live::Live, Vec<u8>)> {
    static ALL: [std::sync::OnceLock<Option<(live::Live, Vec<u8>)>>; 3] = [const { std::sync::OnceLock::new() }; 3];
    let at = match theme {
        Theme::Original => 0,
        Theme::CyberNoir => 1,
        Theme::Icy => 2,
    };
    ALL[at]
        .get_or_init(|| {
            let json = String::from_utf8(miniz_oxide::inflate::decompress_to_vec(files(theme).0).ok()?).ok()?;
            let plate = image::load_from_memory(include_bytes!("../assets/sky/live/plate.webp")).ok()?.into_rgba8().into_raw();
            (plate.len() == 74 * 37 * 4).then(|| (live::Live::looks_only(&live::J::parse(&json)), plate))
        })
        .as_ref()
}

/// Reads what [`plate`] needs of `theme` ahead, away from the window's thread.
pub fn warm(theme: Theme) {
    plate_parts(theme);
}

/// The plate on a still picture the live scenes do not get (a theme looked at before it is chosen, the smaller one
/// that shows while the time goes on, a small picture to choose by), as they put it on theirs.
pub fn plate(rgb: &mut [u8], [w, h]: [usize; 2], theme: Theme, u: f32) {
    if [w, h] == [coast::W, coast::H] {
        if let Some((live, px)) = plate_parts(theme) {
            live::plate(rgb, px, &live.look(u));
        }
    } else {
        plate_small(rgb, w, [w, h], theme, u);
    }
}

/// The same on a smaller picture of `w` by `h`, in rows of `row` pixels: each of its pixels gets as much of the plate
/// as it covers.
pub fn plate_small(rgb: &mut [u8], row: usize, [w, h]: [usize; 2], theme: Theme, u: f32) {
    const AT: [usize; 4] = [862, 674, 74, 37];
    let Some((live, px)) = plate_parts(theme) else { return };
    // The plate in this light, by itself: on black, and how much of it there is.
    let mut own = vec![0u8; coast::W * (AT[1] + AT[3]) * 3];
    live::plate(&mut own, px, &live.look(u));
    let step = [coast::W as f32 / w as f32, coast::H as f32 / h as f32];
    let first = [0, 1].map(|i| (AT[i] as f32 / step[i]) as usize);
    let last = [0, 1].map(|i| (((AT[i] + AT[i + 2]) as f32 / step[i]).ceil() as usize).min([w, h][i]));
    // How much of the whole picture's pixel `k` lies within the smaller one's `at`.
    let part = |i: usize, at: usize, k: usize| ((k as f32 + 1.).min((at as f32 + 1.) * step[i]) - (k as f32).max(at as f32 * step[i])).max(0.);
    let span = |i: usize, at: usize| ((at as f32 * step[i]) as usize).max(AT[i])..(((at as f32 + 1.) * step[i]).ceil() as usize).min(AT[i] + AT[i + 2]);
    for y in first[1]..last[1] {
        for x in first[0]..last[0] {
            let (mut color, mut cover) = ([0f32; 3], 0f32);
            for v in span(1, y) {
                for z in span(0, x) {
                    let share = part(1, y, v) * part(0, x, z) / (step[0] * step[1]);
                    cover += share * f32::from(px[((v - AT[1]) * AT[2] + z - AT[0]) * 4 + 3]) / 255.;
                    for (sum, c) in color.iter_mut().zip(&own[(v * coast::W + z) * 3..]) {
                        *sum += share * f32::from(*c);
                    }
                }
            }
            for (q, c) in rgb[(y * row + x) * 3..][..3].iter_mut().zip(color) {
                *q = (f32::from(*q) * (1. - cover) + c + 0.5) as u8;
            }
        }
    }
}

fn whole(rgb: &[u8]) -> egui::ColorImage {
    egui::ColorImage::from_rgb([coast::W, coast::H], rgb)
}

/// The theme's drawings go to the card, which draws with them: they are not kept here too.
fn hand_over(p: &mut Parts, card: &scene_gl::Card) {
    let drawings = scene_gl::Drawings { w: p.sheet.w, h: p.sheet.h, paint: std::mem::take(&mut p.sheet.paint), light: std::mem::take(&mut p.sheet.light), mask: std::mem::take(&mut p.sheet.mask), sway: std::mem::take(&mut p.sway) };
    if !card.lost() {
        card.drawings(drawings);
    }
}

/// For a check by hand, `LUMEGX_LIVE_SHOW=<scene>;<its version>;<folder>`: that scene is played as the designers'
/// check pictures were made (ten seconds of it, from their seed), stands still there, and what the card drew is
/// written to the folder under the theme's name.
fn show_asked() -> Option<(String, usize, std::path::PathBuf)> {
    let asked = std::env::var("LUMEGX_LIVE_SHOW").ok()?;
    let mut parts = asked.splitn(3, ';');
    Some((parts.next()?.to_owned(), parts.next()?.parse().ok()?, parts.next()?.into()))
}

fn work(from: &Receiver<Msg>, ready: &dyn Fn(), card: &scene_gl::Card) {
    let mut parts: Option<Parts> = None;
    let mut base: Option<Box<Base>> = None;
    // (What the northern lights write to beside their own picture: nothing reads it.)
    let mut scratch: Vec<u8> = Vec::new();
    let mut kept: HashMap<(usize, usize, usize), Arc<Vec<u8>>> = HashMap::new();
    // When it was last asked to play, and with motion; whether the picture is the still one; the last frame.
    let (mut asked, mut motion, mut plain, mut last) = (None::<Instant>, true, true, Instant::now());
    let (show, mut shown) = (show_asked(), false);
    loop {
        let playing = base.is_some() && motion && !card.lost() && asked.is_some_and(|t| t.elapsed() < HEARD);
        let mut got = Vec::new();
        if playing {
            loop {
                match from.try_recv() {
                    Ok(m) => got.push(m),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }
        } else {
            match from.recv_timeout(REST) {
                Ok(m) => got.push(m),
                Err(RecvTimeoutError::Timeout) => {
                    // At rest: the drawings and the maps go, here and on the card; the picture stays as it is.
                    if parts.take().is_some() {
                        kept.clear();
                        card.rest();
                        ready();
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
            got.extend(from.try_iter());
        }
        let mut new = None;
        for m in got {
            match m {
                Msg::Base(b) => new = Some(b),
                Msg::Still => (new, base) = (None, None),
                Msg::Play(with) => {
                    asked = Some(Instant::now());
                    if motion && !with && !plain {
                        // Motion off: the still picture back, once.
                        if let (Some(b), Some(p)) = (&mut base, &mut parts) {
                            p.player.new_base();
                            b.picture.set(whole(&b.rgb), OPTIONS);
                            plain = true;
                            ready();
                        }
                    }
                    motion = with;
                }
            }
        }
        // Another theme's scenes: this one's drawings and maps go first.
        let theme = new.as_ref().or(base.as_ref()).map(|b| b.moment.theme);
        if parts.as_ref().is_some_and(|p| Some(p.theme) != theme) {
            parts = None;
            kept.clear();
            card.rest();
        }
        let wanted = motion && asked.is_some_and(|t| t.elapsed() < HEARD);
        if let (None, Some(theme)) = (&parts, theme)
            && (new.is_some() || wanted)
        {
            parts = read(theme);
            // Reading takes a moment, and on a cold start more than [`HEARD`]: it was asked to play until then, and
            // nothing asks again while the window waits for its first frame.
            if wanted {
                asked = Some(Instant::now());
            }
            if let Some(p) = &mut parts {
                hand_over(p, card);
                if let Some(b) = &mut base {
                    // Back from a rest: from the still picture again.
                    p.player.new_base();
                    if !card.lost() {
                        card.base(b.rgb.clone());
                    }
                    b.picture.set(whole(&b.rgb), OPTIONS);
                    plain = true;
                }
            }
        }
        if let Some(mut b) = new {
            if b.rgb.len() != coast::W * coast::H * 3 {
                continue;
            }
            if let Some(p) = &mut parts {
                live::plate(&mut b.rgb, &p.plate, &p.live.look(b.u));
                p.player.new_base();
            }
            kept.clear();
            // The card draws on it from here on; the window shows it at once, and where the card cannot, for good.
            if !card.lost() {
                card.base(b.rgb.clone());
            }
            b.picture.set(whole(&b.rgb), OPTIONS);
            (base, plain, shown) = (Some(b), true, false);
            ready();
        }
        let (Some(b), Some(p)) = (&mut base, &mut parts) else { continue };
        if card.lost() {
            // The card cannot after all: the still picture back, once, and for good.
            if !plain {
                b.picture.set(whole(&b.rgb), OPTIONS);
                plain = true;
                ready();
            }
            continue;
        }
        if !(motion && asked.is_some_and(|t| t.elapsed() < HEARD)) {
            continue;
        }
        let begun = Instant::now();
        let mut dt = begun.duration_since(last).as_secs_f32().min(0.1);
        last = begun;
        let Parts { theme, sheet, live, names, maps, player, .. } = p;
        let look = live.look(b.u);
        // The northern lights are the processor's still: laid over the still picture, whose rows go to the card anew.
        let lights = |player: &mut live::Player, frame: &live::Frame, scratch: &mut Vec<u8>| {
            if let Some(n) = player.lights.as_mut().filter(|_| look.lights > 0.01) {
                if scratch.len() != b.rgb.len() {
                    scratch.clone_from(&b.rgb);
                }
                for [_, y, _, h] in n.over(&b.rgb, scratch, &look, frame) {
                    card.rows(y, n.sky[y * coast::W * 3..(y + h) * coast::W * 3].to_vec());
                }
            }
        };
        if let Some((scene, version, to)) = &show {
            dt = 0.;
            if !shown {
                let own = player.lights.take();
                *player = live::Player::new(live, 12345);
                player.lights = own;
                player.new_base();
                if player.director.play(live, scene, *version) {
                    for _ in 0..299 {
                        let frame = player.director.step(live, sheet, 1. / 30., b.u, &look);
                        lights(player, &frame, &mut scratch);
                    }
                    dt = 1. / 30.;
                    card.dump(to.join(format!("{}.png", theme.key())));
                }
                shown = true;
            }
        }
        let frame = player.director.step(live, sheet, dt, b.u, &look);
        lights(player, &frame, &mut scratch);
        let picture = scene_gl::Picture::of(&frame, sheet, &look, |q| {
            kept.entry(q.key)
                .or_insert_with(|| {
                    let mut m = b.moment;
                    live::switch(names, m.numbers(), &q.set);
                    Arc::new(sky::draw_part(maps, &m, live::cells(q.rect)))
                })
                .clone()
        });
        card.show(picture);
        plain = false;
        ready();
        std::thread::sleep(FRAME.saturating_sub(begun.elapsed()).max(BREATH));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    /// What `build.rs` deflated is the text of each theme's `live.json` again, to the byte.
    #[test]
    fn the_scenes_are_read_back_as_they_were_written() {
        for (theme, text) in [(Theme::Original, include_str!("../assets/sky/live/live.json")), (Theme::CyberNoir, include_str!("../assets/themes/cyber-noir/live/live.json")), (Theme::Icy, include_str!("../assets/themes/icy/live/live.json"))] {
            let small = files(theme).0;
            assert!(small.len() * 3 < text.len(), "{}: {} of {}", theme.name(), small.len(), text.len());
            assert!(miniz_oxide::inflate::decompress_to_vec(small).unwrap() == text.as_bytes(), "{}", theme.name());
        }
    }

    /// A theme looked at before it is chosen has the plate too: on its place on the car, and nowhere else.
    #[test]
    fn a_picture_that_is_not_played_on_gets_the_plate() {
        for theme in [Theme::Original, Theme::CyberNoir, Theme::Icy] {
            let mut rgb = vec![40u8; coast::W * coast::H * 3];
            plate(&mut rgb, [coast::W, coast::H], theme, 10.);
            let changed: Vec<(usize, usize)> = (0..coast::W * coast::H).filter(|i| rgb[i * 3..i * 3 + 3] != [40, 40, 40]).map(|i| (i % coast::W, i / coast::W)).collect();
            assert!(changed.len() > 74 * 37 / 2, "{}: {}", theme.name(), changed.len());
            assert!(changed.iter().all(|(x, y)| (862..862 + 74).contains(x) && (674..674 + 37).contains(y)), "{}", theme.name());
        }
    }

    /// The smaller pictures have the same plate, at their size: the one while the time is dragged, and the small ones.
    #[test]
    fn a_smaller_picture_gets_the_plate_too() {
        for (theme, u) in [Theme::Original, Theme::CyberNoir, Theme::Icy].into_iter().flat_map(|t| [2., 7., 10.].map(|u| (t, u))) {
            let mut whole = vec![40u8; coast::W * coast::H * 3];
            plate(&mut whole, [coast::W, coast::H], theme, u);
            for size in [[coast::W / 2, coast::H / 2], [320, 180]] {
                let mut small = vec![40u8; size[0] * size[1] * 3];
                plate(&mut small, size, theme, u);
                // As light as the whole one's, all in all, and in its place.
                let sum = |rgb: &[u8]| rgb.iter().map(|v| f64::from(*v) - 40.).sum::<f64>() / rgb.len() as f64;
                let (a, b) = (sum(&whole), sum(&small));
                assert!((a - b).abs() < 0.02 + a.abs() * 0.05, "{} {u} {size:?}: {a} {b}", theme.name());
                let changed: Vec<[f32; 2]> = (0..size[0] * size[1])
                    .filter(|i| small[i * 3..i * 3 + 3] != [40, 40, 40])
                    .map(|i| [(i % size[0]) as f32 / size[0] as f32 * coast::W as f32, (i / size[0]) as f32 / size[1] as f32 * coast::H as f32])
                    .collect();
                assert!(changed.len() > size[0] * size[1] / 1200, "{} {u} {size:?}: {}", theme.name(), changed.len());
                assert!(changed.iter().all(|[x, y]| (855.0..937.).contains(x) && (667.0..712.).contains(y)));
            }
        }
    }

    /// Each designer's own check: ten seconds of a scene at an hour are the picture that came with the theme, to
    /// the pixel. `LUMEGX_LIVE_CHECK=<the folder with the three "complete" packages>;<folder to write to>`.
    #[test]
    #[ignore = "compares with the designer's pictures, and writes three"]
    fn the_player_draws_what_the_designer_drew() {
        the_scenes_are_read_back_as_they_were_written();
        let both = std::env::var("LUMEGX_LIVE_CHECK").unwrap();
        let (from, to) = both.split_once(';').unwrap();
        for (theme, folder, u, scene, version) in [
            (Theme::Original, "lumegx-original-complete/LumeGX theme Original, complete", 4., "blimp", 2),
            (Theme::CyberNoir, "lumegx-theme-cyber-noir-complete/LumeGX theme Cyber noir, complete", 9., "airship", 0),
            (Theme::Icy, "lumegx-theme-mountain-pass-complete/LumeGX theme Mountain pass, complete", 10., "moose", 0),
        ] {
            let mut p = read(theme).unwrap();
            // (The example's seed, so that the same things come by; the northern lights as `read` made them.)
            let lights = p.player.lights.take();
            p.player = live::Player::new(&p.live, 12345);
            p.player.lights = lights;
            let moment = sky::at_of(theme, u).for_live();
            let mut base = sky::draw(&moment, &p.maps, false).rgb;
            live::plate(&mut base, &p.plate, &p.live.look(u));
            let mut screen = base.clone();
            p.player.new_base();
            assert!(p.player.director.play(&p.live, scene, version));
            let mut kept: HashMap<(usize, usize, usize), Rc<Vec<u8>>> = HashMap::new();
            let (mut slowest, t) = (Duration::ZERO, Instant::now());
            for _ in 0..300 {
                let one = Instant::now();
                p.player.frame(&p.live, &p.sheet, &base, &mut screen, 1. / 30., u, true, true, |q| {
                    kept.entry(q.key).or_insert_with(|| {
                        let mut m = moment;
                        live::switch(&p.names, m.numbers(), &q.set);
                        Rc::new(sky::draw_part(&p.maps, &m, live::cells(q.rect)))
                    }).clone()
                });
                slowest = slowest.max(one.elapsed());
            }
            println!("{}: 300 frames in {:?}, the slowest {slowest:?}", theme.name(), t.elapsed());
            image::save_buffer(std::path::Path::new(to).join(format!("{}.png", theme.key())), &screen, coast::W as u32, coast::H as u32, image::ColorType::Rgb8).unwrap();
            let want = image::open(std::path::Path::new(from).join(folder).join("check.png")).unwrap().into_rgb8().into_raw();
            let mut off: Vec<u8> = screen.iter().zip(&want).map(|(a, b)| a.abs_diff(*b)).collect();
            let mean = off.iter().map(|v| f64::from(*v)).sum::<f64>() / off.len() as f64;
            off.sort_unstable();
            println!("{}: mean {mean:.3} of 255, 99th {}, the most {}", theme.name(), off[off.len() * 99 / 100], off[off.len() - 1]);
            assert_eq!(off[off.len() - 1], 0, "{}: not the designer's picture to the pixel: mean {mean}", theme.name());
        }
    }
}
