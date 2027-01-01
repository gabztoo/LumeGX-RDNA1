// The small movements the parts of the window share: how fast, and by which curve. All of them end by
// themselves, and nothing is drawn for them once they have. Off with Windows' own switch for animations.

/// Quick at first, then settling: for what comes in or gives way.
fn settle(x: f32) -> f32 {
    1. - (1. - x.clamp(0., 1.)).powi(3)
}
/// Slow, quick, slow: for one picture turning into another.
fn blend(x: f32) -> f32 {
    let x = x.clamp(0., 1.);
    x * x * (3. - 2. * x)
}
/// How long a movement takes: no time at all with Windows' animations off.
fn span(secs: f32) -> f32 {
    if system::animations() { secs } else { 0. }
}
/// How far something that began at `since` and lasts `secs` has come, 0 to 1. It asks for the next picture until it is over.
fn since(ctx: &egui::Context, since: f64, secs: f32) -> f32 {
    let secs = span(secs);
    let x = if secs > 0. { ((ctx.input(|i| i.time) - since) as f32 / secs).clamp(0., 1.) } else { 1. };
    if x < 1. {
        ctx.request_repaint();
    }
    x
}

/// 1 when the value written at `key` has just become another one, down to 0 within a second: what a preset, a
/// profile or a step back has changed is lit for that long. Nothing on the first look at it.
fn just_changed(ctx: &egui::Context, key: egui::Id, value: &str) -> f32 {
    const HOLD: f64 = 0.25;
    let key = key.with("was");
    let now = ctx.input(|i| i.time);
    let (was, at) = ctx.data(|d| d.get_temp::<(egui::Id, f64)>(key)).unwrap_or((egui::Id::unique(value), f64::MIN));
    let is = egui::Id::unique(value);
    let at = if was == is { at } else { now };
    ctx.data_mut(|d| d.insert_temp(key, (is, at)));
    if at == f64::MIN || now - at > 1.2 || !system::animations() {
        return 0.;
    }
    ctx.request_repaint();
    1. - blend(((now - at - HOLD) / 0.7) as f32)
}

/// What was open over the page as it last looked, so that it can go out over a moment, and how the page under it
/// was dimmed. (Only its shapes: nothing in it can be pressed any more.)
#[derive(Default)]
struct Leaving {
    shapes: Vec<egui::epaint::ClippedShape>,
    /// How dark the page was, but for this row; the side panel's row it belonged to; the bars too, for a question.
    dim: f32,
    keep: Option<Rect>,
    side: Option<Rect>,
    bars: bool,
    page: usize,
    /// When it was put away, once it is.
    at: Option<f64>,
}
impl Leaving {
    /// The page gets its light back a little slower than the card goes.
    const PAGE: f32 = 0.16;
    const CARD: f32 = 0.10;
}
/// What `layer` shows in this frame, kept for the time it is closed.
fn shapes_of(ctx: &egui::Context, layer: egui::LayerId) -> Vec<egui::epaint::ClippedShape> {
    ctx.graphics(|g| g.get(layer).map(|l| l.all_entries().cloned().collect()).unwrap_or_default())
}
