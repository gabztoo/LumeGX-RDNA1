//! The live scenes drawn by the graphics card: the still picture of the hour, the leaves in a breeze, the
//! areas that switch and every piece that moves (`live.rs` says which, frame by frame) are put together by
//! one small shader, straight into the picture Home shows. The processor only lists what there is to draw.
//!
//! It draws as `live::Painter` does, in the same order and with the same arithmetic: scene, then what
//! moves, nearest last. The still picture is the processor's, drawn once per change with the car's paint and
//! the plate in it, and given here whole. Where the card or its driver cannot do this (no framebuffer, a
//! shader that does not compile), [`Card::lost`] says so and the still picture stays: Live scenes off.

use crate::{coast, live};
use eframe::{egui, egui_glow, glow};
use glow::HasContext as _;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

const W: usize = coast::W;
const H: usize = coast::H;
/// Numbers a corner: where it is, where on the sheet, its picture's frame, its clip, its color and
/// cover, and its kind (how it is laid on, its depth, its haze, whether it is a reflection).
const CORNER: usize = 20;

/// A theme's drawings, given to the card once: `paint` with what is see-through, the others three colors.
pub struct Drawings {
    pub w: usize,
    pub h: usize,
    pub paint: Vec<u8>,
    pub light: Vec<u8>,
    pub mask: Vec<u8>,
    pub sway: Vec<u8>,
}

/// How a piece is laid on what is under it.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Lay {
    /// Covers, by how much of it there is.
    Cover,
    /// Light added, never past white.
    Light,
    /// What is there made lighter by its own measure.
    Lift,
}

/// An area drawn with other numbers (a lamp that comes on), laid over the picture by `a`, soft over `edge`
/// pixels at its sides.
struct Area {
    key: (usize, usize, usize),
    cells: [usize; 4],
    px: Arc<Vec<u8>>,
}

/// One frame, as the card draws it.
#[derive(Default)]
pub struct Picture {
    corners: Vec<f32>,
    areas: Vec<Area>,
    runs: Vec<(Lay, usize, usize)>,
    /// How the hour lights what moves: shade, lit, haze, then glow, mono, fog and street.
    look: [f32; 13],
    breeze: [f32; 4],
}

impl Picture {
    /// What `frame` holds, for the card. `part` gives the pixels of an area that switches.
    pub fn of(frame: &live::Frame, sheet: &live::Sheet, look: &live::Look, mut part: impl FnMut(&live::Swap) -> Arc<Vec<u8>>) -> Picture {
        let mut p = Picture::default();
        let all = [0., 0., W as f32, H as f32];
        // The whole picture first: the still one, its leaves moved.
        p.quad([[0., 0.], [W as f32, 0.], [0., H as f32], [W as f32, H as f32]], [0., 0., 1., 1.], [0.; 4], all, [0.; 4], [0.; 4]);
        for s in frame.swaps.iter().filter(|s| s.a >= 0.004) {
            let cells = live::cells(s.rect);
            let [x, y, w, h] = cells.map(|v| v as f32);
            if w < 1. || h < 1. {
                continue;
            }
            p.quad([[x, y], [x + w, y], [x, y + h], [x + w, y + h]], [0., 0., w, h], [w, h, s.f, s.a], all, [0.; 4], [0.; 4]);
            p.areas.push(Area { key: s.key, cells, px: part(s) });
        }
        for d in &frame.draws {
            let Some(sprite) = sheet.sprites.get(d.s) else { continue };
            let Some(fr) = sprite.frames.get(d.f).copied() else { continue };
            let (b, sx, sy) = (sprite.bx, if d.fl { -d.sx } else { d.sx }, d.sy);
            if sx == 0. || sy == 0. {
                continue;
            }
            let (co, si) = (d.r.cos(), d.r.sin());
            let at = |a: f32, c: f32| [d.x + a * sx * co - c * sy * si, d.y + a * sx * si + c * sy * co];
            let (lay, kind) = match d.m {
                live::Mode::Paint => (Lay::Cover, 0.),
                live::Mode::Light => (Lay::Light, 1.),
                live::Mode::Lift => (Lay::Lift, 2.),
                live::Mode::Smoke => (Lay::Cover, 3.),
                live::Mode::Vapor => (Lay::Cover, 4.),
            };
            let clip = d.clip.unwrap_or([-1e6, -1e6, 2e6, 2e6]);
            let first = p.corners.len() / CORNER;
            p.quad([at(b[0], b[1]), at(b[2], b[1]), at(b[0], b[3]), at(b[2], b[3])], [fr[0], fr[1], fr[0] + fr[2], fr[1] + fr[3]], fr, clip, [d.c[0], d.c[1], d.c[2], d.a], [kind, f32::from(d.l), d.hz, f32::from(d.w)]);
            match p.runs.last_mut() {
                Some((last, _, n)) if *last == lay => *n += 6,
                _ => p.runs.push((lay, first, 6)),
            }
        }
        p.look = [look.shade[0], look.shade[1], look.shade[2], look.lit[0], look.lit[1], look.lit[2], look.haze[0], look.haze[1], look.haze[2], look.glow, look.mono, look.fog, look.street];
        if frame.breeze > 0.02 {
            let (t, k) = (frame.t as f32, frame.breeze);
            p.breeze = [k * ((t * 1.9).sin() + 0.4 * (t * 3.7).sin()), k * ((t * 1.9).cos() - 0.4 * (t * 3.7).cos()), k * 0.38 * (t * 2.3 + 1.).sin(), k * 0.38 * (t * 2.3 + 1.).cos()];
        }
        p
    }
    /// Two triangles: the corners at `at`, with `uv` (left, top, right, bottom) across them.
    fn quad(&mut self, at: [[f32; 2]; 4], uv: [f32; 4], frame: [f32; 4], clip: [f32; 4], color: [f32; 4], kind: [f32; 4]) {
        let uvs = [[uv[0], uv[1]], [uv[2], uv[1]], [uv[0], uv[3]], [uv[2], uv[3]]];
        for i in [0, 1, 2, 2, 1, 3] {
            self.corners.extend_from_slice(&[at[i][0], at[i][1], uvs[i][0], uvs[i][1]]);
            self.corners.extend_from_slice(&frame);
            self.corners.extend_from_slice(&clip);
            self.corners.extend_from_slice(&color);
            self.corners.extend_from_slice(&kind);
        }
    }
}

/// What waits for the card's next turn.
#[derive(Default)]
struct Wait {
    drawings: Option<Drawings>,
    base: Option<Vec<u8>>,
    /// Rows of the still picture drawn again (the northern lights over them): from which row, and their pixels.
    rows: Vec<(usize, Vec<u8>)>,
    picture: Option<Picture>,
    /// The areas kept are of another hour.
    forget: bool,
    /// The theme's drawings are let go.
    rest: bool,
    /// Where the next picture drawn is also written, once (for a check).
    dump: Option<std::path::PathBuf>,
}

/// The card's end of the live scenes: the thread that plays them hands things in, the window's draws them.
#[derive(Default)]
pub struct Card {
    wait: Mutex<Wait>,
    made: Mutex<Option<Made>>,
    lost: AtomicBool,
}

impl Card {
    /// True once the card turned out not to be able to: nothing more is drawn, and the still picture stays.
    pub fn lost(&self) -> bool {
        self.lost.load(Relaxed)
    }
    fn wait(&self) -> std::sync::MutexGuard<'_, Wait> {
        self.wait.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    pub fn drawings(&self, d: Drawings) {
        let mut w = self.wait();
        (w.drawings, w.rest) = (Some(d), false);
    }
    /// A new still picture of the hour, whole: `W` by `H`, three colors.
    pub fn base(&self, rgb: Vec<u8>) {
        let mut w = self.wait();
        w.rows.clear();
        (w.base, w.forget, w.picture) = (Some(rgb), true, None);
    }
    pub fn rows(&self, from: usize, rgb: Vec<u8>) {
        let mut w = self.wait();
        w.rows.retain(|(y, _)| *y != from);
        w.rows.push((from, rgb));
    }
    pub fn show(&self, picture: Picture) {
        self.wait().picture = Some(picture);
    }
    /// The theme's drawings go, at rest or for another theme's.
    pub fn rest(&self) {
        let mut w = self.wait();
        (w.drawings, w.picture, w.rest) = (None, None, true);
    }
    /// True while drawings wait to be let go: the card's next turn does it.
    pub fn resting(&self) -> bool {
        self.wait().rest
    }
    pub fn dump(&self, to: std::path::PathBuf) {
        self.wait().dump = Some(to);
    }

    /// The card's turn, among the window's own drawing: what waits is taken in, and a new frame is drawn
    /// into `picture`, the one Home shows.
    pub fn paint(self: &Arc<Self>, ctx: &egui::Context, picture: egui::TextureId) {
        if self.lost() {
            return;
        }
        let card = self.clone();
        let callback = egui_glow::CallbackFn::new(move |_info, painter| card.turn(painter, picture));
        // (Under everything: Home's picture is drawn after it, in the same frame.)
        ctx.layer_painter(egui::LayerId::background()).add(egui::PaintCallback { rect: ctx.content_rect(), callback: Arc::new(callback) });
    }
    fn turn(&self, painter: &egui_glow::Painter, picture: egui::TextureId) {
        let gl = painter.gl();
        let mut made = self.made.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut wait = std::mem::take(&mut *self.wait());
        if self.lost() {
            return;
        }
        if wait.picture.is_none()
            && let Some(to) = wait.dump.take()
        {
            // (Written with the picture it was asked for.)
            self.wait().dump.get_or_insert(to);
        }
        // SAFETY: the window's own GL context, current while it draws; every object used here is made here.
        let done = unsafe {
            if made.is_none() {
                match Made::new(gl) {
                    Ok(m) => *made = Some(m),
                    Err(why) => {
                        eprintln!("live scenes: the still picture stays: {why}");
                        self.lost.store(true, Relaxed);
                        return;
                    }
                }
            }
            let Some(m) = made.as_mut() else { return };
            m.take(gl, wait, painter.texture(picture))
        };
        if let Err(why) = done {
            eprintln!("live scenes: the still picture stays: {why}");
            self.lost.store(true, Relaxed);
            if let Some(m) = made.take() {
                // SAFETY: as above.
                unsafe { m.gone(gl) };
            }
        }
    }
    /// Nothing more is drawn with it: what was made on the card is given back at the window's next drawing. False once
    /// there is nothing left of it.
    pub fn leave(self: &Arc<Self>, ctx: &egui::Context) -> bool {
        self.lost.store(true, Relaxed);
        *self.wait() = Wait::default();
        let left = self.made.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_some();
        if left {
            let card = self.clone();
            let callback = egui_glow::CallbackFn::new(move |_info, painter| card.gone(painter.gl()));
            ctx.layer_painter(egui::LayerId::background()).add(egui::PaintCallback { rect: ctx.content_rect(), callback: Arc::new(callback) });
        }
        left
    }
    /// The window closes, or the card is left ([`Card::leave`]): what was made on it is given back.
    pub fn gone(&self, gl: &glow::Context) {
        if let Some(m) = self.made.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() {
            // SAFETY: the window's own GL context, current as it draws and at its end.
            unsafe { m.gone(gl) };
        }
    }
}

/// What is made on the card.
struct Made {
    flat: glow::Program,
    piece: glow::Program,
    corners: glow::Buffer,
    array: glow::VertexArray,
    frame: glow::Framebuffer,
    base: Option<glow::Texture>,
    /// Paint, light, mask, sway; and the sheet's size.
    theme: Option<([glow::Texture; 4], [f32; 2])>,
    areas: HashMap<(usize, usize, usize), glow::Texture>,
}

const CORNERS: &str = r"
#if NEW
#define attribute in
#define varying out
#endif
attribute vec4 a0;
attribute vec4 a1;
attribute vec4 a2;
attribute vec4 a3;
attribute vec4 a4;
varying vec2 v_pos;
varying vec2 v_uv;
varying vec4 v_frame;
varying vec4 v_clip;
varying vec4 v_color;
varying vec4 v_kind;
void main() {
    v_pos = a0.xy;
    v_uv = a0.zw;
    v_frame = a1;
    v_clip = a2;
    v_color = a3;
    v_kind = a4;
    gl_Position = vec4(a0.x / 1672.0 * 2.0 - 1.0, a0.y / 941.0 * 2.0 - 1.0, 0.0, 1.0);
}
";

/// The still picture, its leaves a little beside themselves in a breeze; or an area laid over it.
const FLAT: &str = r"
#if NEW
#define varying in
#define texture2D texture
out vec4 o_color;
#define gl_FragColor o_color
#endif
uniform sampler2D u_tex;
uniform sampler2D u_sway;
uniform vec4 u_breeze;
uniform float u_area;
varying vec2 v_pos;
varying vec2 v_uv;
varying vec4 v_frame;
varying vec4 v_clip;
varying vec4 v_color;
varying vec4 v_kind;
const vec2 SIZE = vec2(1672.0, 941.0);
void main() {
    if (u_area > 0.5) {
        float e = min(min(v_uv.x, v_frame.x - v_uv.x), min(v_uv.y, v_frame.y - v_uv.y));
        gl_FragColor = vec4(texture2D(u_tex, v_uv / v_frame.xy).rgb, min(e / v_frame.z, 1.0) * v_frame.w);
        return;
    }
    vec3 s = texture2D(u_sway, v_pos / SIZE).rgb;
    vec2 off = vec2(0.0);
    if (s.r * 255.0 > 2.5) {
        vec2 q = s.r * (s.gb * 2.0 - 1.0);
        off = vec2(q.x * u_breeze.x + q.y * u_breeze.y, q.x * u_breeze.z + q.y * u_breeze.w);
    }
    vec2 at = clamp(v_pos - 0.5 - off, vec2(0.0), SIZE - 1.0) + 0.5;
    gl_FragColor = vec4(texture2D(u_tex, at / SIZE).rgb, 1.0);
}
";

/// One piece that moves: `live.rs`'s `one`, pixel for pixel.
const PIECE: &str = r"
#if NEW
#define varying in
#define texture2D texture
out vec4 o_color;
#define gl_FragColor o_color
#endif
uniform sampler2D u_paint;
uniform sampler2D u_light;
uniform sampler2D u_mask;
uniform vec2 u_sheet;
uniform vec3 u_shade;
uniform vec3 u_lit;
uniform vec3 u_haze;
uniform vec4 u_look;
varying vec2 v_pos;
varying vec2 v_uv;
varying vec4 v_frame;
varying vec4 v_clip;
varying vec4 v_color;
varying vec4 v_kind;
const vec2 SIZE = vec2(1672.0, 941.0);
void main() {
    float kind = v_kind.x;
    float depth = v_kind.y;
    float glow = u_look.x;
    float mono = u_look.y;
    vec2 p = v_pos;
    if (p.x < floor(v_clip.x) || p.y < floor(v_clip.y) || p.x > ceil(v_clip.x + v_clip.z) || p.y > ceil(v_clip.y + v_clip.w)) discard;
    float s = v_color.a;
    vec2 uv = v_uv;
    if (v_kind.w > 0.5) {
        // A reflection: it wavers, and one on the wet road thins out downwards.
        uv.x += (sin(p.y * 0.31) + 0.6 * sin(p.y * 0.17 + 1.3)) * (v_kind.w > 1.5 ? 1.1 : 0.55);
        if (v_kind.w > 1.5) s *= 1.0 - clamp((p.y - v_clip.y) / 140.0, 0.0, 1.0);
    }
    if (uv.x < v_frame.x || uv.y < v_frame.y || uv.x > v_frame.x + v_frame.z || uv.y > v_frame.y + v_frame.w) discard;
    // What stands in front of it: the far city, the near houses and the street, the car.
    vec3 m = 1.0 - texture2D(u_mask, p / SIZE).rgb;
    float o = 1.0;
    if (depth < 0.5) o = m.r * m.g * m.b;
    else if (depth < 1.5) o = m.g * m.b;
    else if (depth < 2.5) o = m.b;
    else if (depth > 3.5) o = m.b * max(m.r, m.g);
    o *= s;
    if (o < 0.004) discard;
    vec2 t = clamp(uv, v_frame.xy + 0.5, v_frame.xy + v_frame.zw - 0.5) / u_sheet;
    vec3 l = texture2D(u_light, t).rgb;
    vec3 lit = depth > 1.5 ? u_lit * u_look.w : u_lit;
    float hz = min(v_kind.z + u_look.z * (depth < 1.5 ? 0.6 : 0.22), 0.95);
    vec3 c = vec3(0.0);
    float a = 0.0;
    if (kind < 0.5) {
        vec4 paint = texture2D(u_paint, t);
        a = paint.a * o;
        float e = glow * o * (1.0 - hz * 0.6);
        if (a < 0.002 && (l.r + l.g + l.b) * e < 0.003) discard;
        vec3 q = u_shade + (lit - u_shade) * paint.rgb;
        c = (q + (u_haze - q) * hz) * a + l * e;
    } else if (kind < 1.5) {
        c = l * v_color.rgb * o * (1.0 + (glow - 1.0) * 0.35);
    } else if (kind < 2.5) {
        c = l * v_color.rgb * o;
    } else if (kind < 3.5) {
        a = l.r * o;
        if (a < 0.002) discard;
        vec3 q = u_shade + (lit - u_shade) * v_color.rgb;
        float g = (q.r + q.g + q.b) * 0.33;
        c = (g + (q - g) * 0.45) * a;
    } else {
        a = l.r * o;
        if (a < 0.002) discard;
        c = v_color.rgb * a;
    }
    if (mono > 0.002) {
        float g = c.r * 0.3 + c.g * 0.59 + c.b * 0.11;
        float q = mono * (1.0 - smoothstep(0.10, 0.35, (c.r - max(c.g, c.b)) / max(c.r, 0.02)));
        c += (g - c) * q;
    }
    gl_FragColor = vec4(clamp(c, 0.0, 1.0), a);
}
";

impl Made {
    unsafe fn new(gl: &glow::Context) -> Result<Made, String> {
        // (For a check by hand, `LUMEGX_LIVE_CARD=none`: as on a card that cannot.)
        if std::env::var_os("LUMEGX_LIVE_CARD").is_some_and(|v| v == "none") {
            return Err("asked not to".to_owned());
        }
        unsafe {
            let (version, has) = (gl.version(), gl.supported_extensions());
            if version.major < 3 && !(has.contains("GL_ARB_framebuffer_object") && has.contains("GL_ARB_vertex_array_object")) {
                return Err(format!("OpenGL {}.{} has no framebuffers", version.major, version.minor));
            }
            // (Cyber noir's sheet is 3931 high.)
            let most = gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE);
            if most < 4096 {
                return Err(format!("textures of {most} at most"));
            }
            let shaders = egui_glow::ShaderVersion::get(gl);
            let head = format!("{}\n#define NEW {}\n{}", shaders.version_declaration(), u8::from(shaders.is_new_shader_interface()), if shaders.is_embedded() { "precision highp float;\n" } else { "" });
            let program = |fragment: &str| -> Result<glow::Program, String> {
                let program = gl.create_program()?;
                let mut parts = Vec::new();
                for (kind, text) in [(glow::VERTEX_SHADER, CORNERS), (glow::FRAGMENT_SHADER, fragment)] {
                    let shader = gl.create_shader(kind)?;
                    gl.shader_source(shader, &format!("{head}{text}"));
                    gl.compile_shader(shader);
                    if !gl.get_shader_compile_status(shader) {
                        let why = gl.get_shader_info_log(shader);
                        gl.delete_shader(shader);
                        parts.iter().for_each(|s| gl.delete_shader(*s));
                        gl.delete_program(program);
                        return Err(format!("a shader does not compile: {why}"));
                    }
                    gl.attach_shader(program, shader);
                    parts.push(shader);
                }
                for (i, name) in ["a0", "a1", "a2", "a3", "a4"].into_iter().enumerate() {
                    gl.bind_attrib_location(program, i as u32, name);
                }
                gl.link_program(program);
                let linked = gl.get_program_link_status(program);
                for shader in parts {
                    gl.detach_shader(program, shader);
                    gl.delete_shader(shader);
                }
                if !linked {
                    let why = gl.get_program_info_log(program);
                    gl.delete_program(program);
                    return Err(format!("a shader does not link: {why}"));
                }
                Ok(program)
            };
            let flat = program(FLAT)?;
            let piece = match program(PIECE) {
                Ok(p) => p,
                Err(why) => {
                    gl.delete_program(flat);
                    return Err(why);
                }
            };
            let (corners, array, frame) = (gl.create_buffer()?, gl.create_vertex_array()?, gl.create_framebuffer()?);
            Ok(Made { flat, piece, corners, array, frame, base: None, theme: None, areas: HashMap::new() })
        }
    }

    unsafe fn gone(mut self, gl: &glow::Context) {
        unsafe {
            self.let_go(gl);
            if let Some(base) = self.base.take() {
                gl.delete_texture(base);
            }
            gl.delete_program(self.flat);
            gl.delete_program(self.piece);
            gl.delete_buffer(self.corners);
            gl.delete_vertex_array(self.array);
            gl.delete_framebuffer(self.frame);
        }
    }
    /// The theme's drawings and the areas kept go.
    unsafe fn let_go(&mut self, gl: &glow::Context) {
        unsafe {
            if let Some((all, _)) = self.theme.take() {
                all.into_iter().for_each(|t| gl.delete_texture(t));
            }
            self.areas.drain().for_each(|(_, t)| gl.delete_texture(t));
        }
    }

    /// A texture of `px`, `colors` to a pixel, read as it is (`smooth`: between its pixels too).
    unsafe fn texture(gl: &glow::Context, w: usize, h: usize, colors: usize, px: &[u8], smooth: bool) -> Result<glow::Texture, String> {
        if px.len() != w * h * colors {
            return Err(format!("a drawing of {} bytes for {w} x {h}", px.len()));
        }
        unsafe {
            let texture = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            let filter = if smooth { glow::LINEAR } else { glow::NEAREST } as i32;
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, filter);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, filter);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            let (inner, format) = if colors == 4 { (glow::RGBA8, glow::RGBA) } else { (glow::RGB8, glow::RGB) };
            gl.tex_image_2d(glow::TEXTURE_2D, 0, inner as i32, w as i32, h as i32, 0, format, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(px)));
            Ok(texture)
        }
    }

    /// Takes in what waited, and draws its frame into `target`.
    unsafe fn take(&mut self, gl: &glow::Context, wait: Wait, target: Option<glow::Texture>) -> Result<(), String> {
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            if wait.rest {
                self.let_go(gl);
            }
            if let Some(d) = wait.drawings {
                self.let_go(gl);
                let paint = Self::texture(gl, d.w, d.h, 4, &d.paint, true)?;
                let light = Self::texture(gl, d.w, d.h, 3, &d.light, true)?;
                let mask = Self::texture(gl, W, H, 3, &d.mask, false)?;
                let sway = Self::texture(gl, W, H, 3, &d.sway, false)?;
                self.theme = Some(([paint, light, mask, sway], [d.w as f32, d.h as f32]));
            }
            if wait.forget {
                self.areas.drain().for_each(|(_, t)| gl.delete_texture(t));
            }
            if let Some(rgb) = wait.base {
                if let Some(old) = self.base.take() {
                    gl.delete_texture(old);
                }
                self.base = Some(Self::texture(gl, W, H, 3, &rgb, true)?);
            }
            if let Some(base) = self.base {
                gl.bind_texture(glow::TEXTURE_2D, Some(base));
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
                for (from, rgb) in wait.rows.iter().filter(|(from, rgb)| rgb.len() % (W * 3) == 0 && from * W * 3 + rgb.len() <= W * H * 3) {
                    gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, *from as i32, W as i32, (rgb.len() / (W * 3)) as i32, glow::RGB, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(rgb)));
                }
            }
            let (Some(p), Some(base), Some((theme, sheet)), Some(target)) = (wait.picture, self.base, self.theme, target) else { return Ok(()) };
            for area in &p.areas {
                if !self.areas.contains_key(&area.key) {
                    let texture = Self::texture(gl, area.cells[2], area.cells[3], 3, &area.px, false)?;
                    self.areas.insert(area.key, texture);
                }
            }
            let [paint, light, mask, sway] = theme;

            let before = gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.frame));
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(target), 0);
            if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                gl.bind_framebuffer(glow::FRAMEBUFFER, before);
                return Err("the picture cannot be drawn into".to_owned());
            }
            gl.viewport(0, 0, W as i32, H as i32);
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            gl.color_mask(true, true, true, true);
            gl.bind_vertex_array(Some(self.array));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.corners));
            let bytes = std::slice::from_raw_parts(p.corners.as_ptr().cast::<u8>(), std::mem::size_of_val(p.corners.as_slice()));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STREAM_DRAW);
            for i in 0..5 {
                gl.enable_vertex_attrib_array(i);
                gl.vertex_attrib_pointer_f32(i, 4, glow::FLOAT, false, (CORNER * 4) as i32, (i * 16) as i32);
            }
            let set = |program: glow::Program, name: &str, unit: i32, texture: glow::Texture| {
                gl.active_texture(glow::TEXTURE0 + unit as u32);
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                gl.uniform_1_i32(gl.get_uniform_location(program, name).as_ref(), unit);
            };
            let at = |program: glow::Program, name: &str| gl.get_uniform_location(program, name);

            // The still picture, whole; then the areas that switch.
            gl.use_program(Some(self.flat));
            gl.disable(glow::BLEND);
            set(self.flat, "u_sway", 1, sway);
            set(self.flat, "u_tex", 0, base);
            gl.uniform_4_f32(at(self.flat, "u_breeze").as_ref(), p.breeze[0], p.breeze[1], p.breeze[2], p.breeze[3]);
            gl.uniform_1_f32(at(self.flat, "u_area").as_ref(), 0.);
            gl.draw_arrays(glow::TRIANGLES, 0, 6);
            gl.enable(glow::BLEND);
            gl.blend_equation(glow::FUNC_ADD);
            gl.blend_func_separate(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA, glow::ZERO, glow::ONE);
            gl.uniform_1_f32(at(self.flat, "u_area").as_ref(), 1.);
            for (i, area) in p.areas.iter().enumerate() {
                gl.bind_texture(glow::TEXTURE_2D, self.areas.get(&area.key).copied());
                gl.draw_arrays(glow::TRIANGLES, (6 + i * 6) as i32, 6);
            }

            // What moves, nearest last.
            gl.use_program(Some(self.piece));
            set(self.piece, "u_mask", 2, mask);
            set(self.piece, "u_light", 1, light);
            set(self.piece, "u_paint", 0, paint);
            gl.uniform_2_f32(at(self.piece, "u_sheet").as_ref(), sheet[0], sheet[1]);
            let k = &p.look;
            gl.uniform_3_f32(at(self.piece, "u_shade").as_ref(), k[0], k[1], k[2]);
            gl.uniform_3_f32(at(self.piece, "u_lit").as_ref(), k[3], k[4], k[5]);
            gl.uniform_3_f32(at(self.piece, "u_haze").as_ref(), k[6], k[7], k[8]);
            gl.uniform_4_f32(at(self.piece, "u_look").as_ref(), k[9], k[10], k[11], k[12]);
            for (lay, first, count) in &p.runs {
                match lay {
                    Lay::Cover => gl.blend_func_separate(glow::ONE, glow::ONE_MINUS_SRC_ALPHA, glow::ZERO, glow::ONE),
                    Lay::Light => gl.blend_func_separate(glow::ONE, glow::ONE_MINUS_SRC_COLOR, glow::ZERO, glow::ONE),
                    Lay::Lift => gl.blend_func_separate(glow::DST_COLOR, glow::ONE, glow::ZERO, glow::ONE),
                }
                gl.draw_arrays(glow::TRIANGLES, *first as i32, *count as i32);
            }

            if let Some(to) = wait.dump {
                let mut px = vec![0u8; W * H * 4];
                gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
                gl.read_pixels(0, 0, W as i32, H as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px)));
                let _ = image::save_buffer(to, &px, W as u32, H as u32, image::ColorType::Rgba8);
            }
            // Nothing of this stays behind for the window's own drawing; the picture's smaller copies are made anew.
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(target));
            gl.generate_mipmap(glow::TEXTURE_2D);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, None, 0);
            gl.bind_framebuffer(glow::FRAMEBUFFER, before);
            gl.bind_vertex_array(None);
            gl.use_program(None);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A card that is left draws no more, and one that made nothing is done with at once.
    #[test]
    fn a_card_that_is_left_is_done_with() {
        let card = Arc::new(Card::default());
        card.base(vec![0; 3]);
        assert!(!card.leave(&egui::Context::default()) && card.lost() && card.wait().base.is_none());
    }

    /// A piece's corners lie where the painter's own arithmetic puts them, and pieces laid on alike are drawn
    /// together.
    #[test]
    fn a_frame_is_listed_as_the_painter_draws_it() {
        let json = live::J::parse(include_str!("../assets/sky/live/live.json"));
        let sheet = live::Sheet::new(&json, vec![], vec![], vec![], &[]);
        let (b, fr) = (sheet.sprites[0].bx, sheet.sprites[0].frames[0]);
        let draw = |m, x: f32, fl| live::Draw { s: 0, f: 0, l: 2, m, x, y: 300., sx: 2., sy: 2., a: 0.5, r: 0., fl, hz: 0.1, c: [1., 0.5, 0.25], clip: None, w: 0, z: 0. };
        let frame = live::Frame { draws: vec![draw(live::Mode::Paint, 100., false), draw(live::Mode::Vapor, 200., true), draw(live::Mode::Light, 300., false)], ..Default::default() };
        let look = live::Live::new(&json, &sheet).look(4.);
        let p = Picture::of(&frame, &sheet, &look, |_| Arc::new(vec![]));
        // The whole picture, then three pieces; the two that cover are one run.
        assert_eq!(p.corners.len(), 4 * 6 * CORNER);
        assert_eq!(p.runs, [(Lay::Cover, 6, 12), (Lay::Light, 18, 6)]);
        let corner = |n: usize| &p.corners[n * CORNER..n * CORNER + 4];
        // Its box twice as large about (100, 300), with its picture on the sheet across it.
        assert_eq!(corner(6), [100. + 2. * b[0], 300. + 2. * b[1], fr[0], fr[1]]);
        assert_eq!(corner(11), [100. + 2. * b[2], 300. + 2. * b[3], fr[0] + fr[2], fr[1] + fr[3]]);
        // The same turned the other way round.
        assert_eq!(corner(12), [200. - 2. * b[0], 300. + 2. * b[1], fr[0], fr[1]]);
        assert_eq!(&p.corners[6 * CORNER + 16..7 * CORNER], [0., 2., 0.1, 0.]);
    }
}
