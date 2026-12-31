//! Frame generation between the title's presented frames, by one of three
//! generators: NVIDIA's DLSS frame generation, AMD's FSR frame generation
//! ([`crate::fsrfg`]), or the layer's own ([`crate::mvfg`], MVFG, which
//! needs no vendor's runtime and is only used when named). How many frames are generated to each of
//! the title's (none, or one, two or three: 2x to 4x) and by which
//! generator are asked for at any time ([`ask`], [`ask_generator`], from the
//! layer's settings: at the start and from its menu), within what the
//! generator offers ([`offered`]: DLSS and MVFG up to three, FSR one, or with
//! 3.1.6 as many as a frame rate takes: [`follows`]); off until
//! asked. Unless one is named, DLSS generates where NGX offers frame
//! generation, else FSR where AMD's runtime does. Either generator works
//! with either of the layer's upscalers: both answer the title's upscaler
//! dispatch, which gives frame generation its inputs.
//!
//! DLSS's feature is NGX's frame generation, made and evaluated through the
//! same core the upscaler uses ([`crate::dlss`]); nothing of NVIDIA's is
//! linked. FSR's context is made and driven through AMD's runtime
//! ([`crate::ffx`]). Both write into the same pictures of ours, and need
//! the same three things of each of the title's frames:
//!
//! - its depth and motion vectors, which the title names in its upscaler
//!   dispatch and may write again before its present: [`dispatched`] copies
//!   them, in the title's list where the dispatch stands, into textures of
//!   ours;
//! - its camera, read from the title's viewport record at the same point
//!   (through what `apps/larp` set with [`set_camera_source`]);
//! - its final picture, which is what the title presents: [`present`].
//!
//! The title records a frame's dispatch, submits its lists and presents on
//! different threads, and it records the next frame while this one is still
//! to be presented; so what [`dispatched`] gathers waits by title list until
//! that list is submitted ([`submitted`], on the thread that also presents).
//!
//! At a present the frames between the last picture and this one are
//! generated on a list of ours and the first is shown at once, unless pictures of
//! the frame before still wait; the others and the title's own picture, kept in a
//! texture of ours, are shown at even steps from when the card has made the first,
//! by a thread of ours ([`pacer`], [`fgpace`]).
//! The title's present call never waits for any of it. The pictures go through
//! the title's graphics queue, and those that still wait at its next present are
//! shown out there. With `LARP_FG_PRESENT_QUEUE=1` the title's work on the card
//! does not wait for them either: they are put into the swap chain's buffers on a
//! queue of their own ([`crate::presentqueue`]), and what they are read from is
//! there twice ([`Presenting::pictures_for`]), so that the next frame's
//! generation does not wait for the last one's pictures to be shown, and so that
//! with the card behind they are shown at their time though the title has
//! presented its next frame, or two.
//!
//! Where the title presents more planes than its picture (`crate::planes`:
//! its interface, of another size), frames are generated from the picture
//! alone, at its own size. The other planes are copied into textures of
//! ours at the present, since the title draws into its own again before
//! the last of the frame's pictures is shown, and every picture shown is
//! drawn over the window with those copies blended over it: the generated
//! ones carry the interface of the frame they lead up to, and no interface
//! goes through the generation.
//!
//! A count asked for is taken at the title's next present ([`switch`]),
//! the one point where nothing of ours is between two of its frames but
//! what still waits to be shown, which is shown out there:
//!
//! - on: the presenting side ([`Presenting`]) is made there and the pacer
//!   started; inputs gathered before are let go, so the first frame
//!   generated to is one whose dispatch was copied after; the feature is
//!   made at the first frame with inputs;
//! - off: what waits of the last frame is caught up with, our lists are
//!   waited for, and the presenting side, the feature, our pictures and
//!   input copies are released; the title's presents go the plain way, as
//!   in a run that never had frame generation. If the card has not run our
//!   lists by then, all of it stays until it has ([`release_parked`]);
//! - from one count to another: the feature stays, since the count is
//!   given to it with each evaluation (`DLSSG.MultiFrameCount`), not at its
//!   making; our pictures are made again for the new count and its next
//!   evaluation starts anew;
//! - from one generator to the other: the other's feature is made at the
//!   next frame with inputs, and the one before goes once the lists that
//!   named it have run; the generation starts anew;
//! - the title makes its targets again (a graphics change): off at the start
//!   of its frame reset, on its own thread, and on again about a second of
//!   presents after ([`frame_reset`]).
//!
//! A generator given up after failures ([`give_up`]) goes off at the next
//! present and stays off: a count asked of it later is not taken, and
//! [`offered`] says why; unless one is named, the other generates if it
//! can. A feature a generator refuses to make is not asked of it again
//! for the same picture, render size and flags; it steps aside meanwhile,
//! and the other does not take over.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Once, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_FENCE_FLAG_NONE, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAG_NONE,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_RENDER_TARGET,
    D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATES, ID3D12CommandAllocator, ID3D12Fence,
    ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGISwapChain3;
use windows::core::Interface;

use crate::betweens;
use crate::dlss::{Map, Params, succeeded};
use crate::fgclock::{Clock, ClockPart, What};
use crate::fgdrain::{self, Drained};
use crate::fgpace::{self, Due, Next, PAUSE, Shown};
use crate::fgplace::{self, How, MARK, Way};
use crate::fgrate::{Phases, Rate, Steps};
use crate::host::{Host, HostList, transition};
use crate::object::This;
use crate::presentqueue::{self, PresentQueue};

/// `NVSDK_NGX_Feature_FrameGeneration`.
const NGX_FEATURE_FRAME_GENERATION: i32 = 11;

/// The most frames generated to one of the title's (a 4x rate).
const MOST_GENERATED: u32 = 3;

/// The state our input copies are in between the lists that use them.
const INPUT_REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;

/// The state our pictures (the kept frame and the generated ones) are in
/// between the lists that use them: the two they are shown from, a copy
/// where a picture has the window's size and nothing lies over it, a draw
/// where not.
const PICTURE_REST: D3D12_RESOURCE_STATES =
    D3D12_RESOURCE_STATES(D3D12_RESOURCE_STATE_COPY_SOURCE.0 | D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE.0);

/// The state our copies of the planes over the picture are in between the
/// lists that use them: the one they are drawn from.
const OVER_REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;

/// Evaluations that fail in a row before a generator is given up for the
/// run.
const FAILURES_TO_GIVE_UP: u32 = 8;

/// The frames FSR generates to one of the title's: the one between two of
/// them (`frame-interpolation.md`).
const FSR_MOST: u32 = 1;

/// What generates the frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Generator {
    /// NVIDIA's, through NGX.
    Dlss,
    /// AMD's, through its FidelityFX runtime ([`crate::fsrfg`]).
    Fsr,
    /// The layer's own, from the title's motion vectors ([`crate::mvfg`]).
    Mvfg,
    /// HelixSR's own, through an NGX of its own ([`crate::helixfg`]): an experiment, only when named.
    Helix,
}

impl Generator {
    const ALL: [Generator; 4] = [Generator::Dlss, Generator::Fsr, Generator::Mvfg, Generator::Helix];
    /// What the default takes the first of that can generate.
    const DEFAULTS: [Generator; 3] = [Generator::Dlss, Generator::Fsr, Generator::Mvfg];

    fn index(self) -> usize {
        self as usize
    }

    pub fn name(self) -> &'static str {
        match self {
            Generator::Dlss => "DLSS",
            Generator::Fsr => "FSR",
            Generator::Mvfg => "MVFG",
            Generator::Helix => "HelixSR",
        }
    }
}

/// The count last given to [`ask`].
static ASKED: AtomicU32 = AtomicU32::new(0);

/// The rate last given to [`ask_rate`] ([`Rate::packed`]), for the generators that follow it ([`follows`]).
static ASKED_RATE: AtomicU32 = AtomicU32::new(0);

/// The generator last given to [`ask_generator`]: 1 DLSS, 2 FSR, 3 MVFG, 4 HelixSR,
/// 0 the default.
static ASKED_GENERATOR: AtomicU32 = AtomicU32::new(0);

/// [`prepare`]'s findings by generator: the most frames it generates to one
/// of the title's, or why it is not there.
static OFFERED: [OnceLock<Result<u32, String>>; Generator::ALL.len()] = [const { OnceLock::new() }; Generator::ALL.len()];

/// The versions of FSR frame generation AMD's runtime offers on the card,
/// newest first; and the one it runs for the last context made.
static FSR_VERSIONS: OnceLock<Vec<String>> = OnceLock::new();
static FSR_RUNS: Mutex<Option<String>> = Mutex::new(None);

/// Why a generator was given up for the run, once it was.
static GAVE_UP: [OnceLock<String>; Generator::ALL.len()] = [const { OnceLock::new() }; Generator::ALL.len()];

/// Frame generation does without [`prepare`] only where the layer does not
/// answer the title's upscaler.
const NO_UPSCALER: &str =
    "the layer does not answer the title's upscaler, and the frame's depth and motion vectors come from its dispatch";

const NO_CAMERA_HOOK: &str = "no hook for this build (the title's viewport records): no camera";

/// `generator` can generate in this run.
fn can(generator: Generator) -> bool {
    offered_by(generator).is_ok()
}

/// Whether frames are asked for and MVFG is named to generate them.
pub(crate) fn named_mvfg() -> bool {
    asked() != 0 && requested_generator() == Some(Generator::Mvfg)
}

/// The most frames `generator` can generate to one of the title's, or why
/// it cannot in this run.
fn offered_by(generator: Generator) -> Result<u32, String> {
    if let Some(why) = GAVE_UP[generator.index()].get() {
        return Err(format!("given up for the rest of the run: {why}"));
    }
    if generator == Generator::Helix && crate::helixfg::refused() {
        return Err(crate::helixfg::why_refused());
    }
    if generator == Generator::Dlss && crate::helixfg::loaded() {
        return Err("HelixSR's frame generation was loaded in this run; NVIDIA's comes back with the next start".to_owned());
    }
    OFFERED[generator.index()].get().cloned().unwrap_or_else(|| Err(NO_UPSCALER.to_owned()))
}

/// The menu's words where HelixSR's DLL is why the chosen generator does not generate.
fn said_of_helix(chosen: Generator, refused: bool, loaded: bool) -> Option<&'static str> {
    match chosen {
        Generator::Helix if refused => Some("status.fg_helixsr_refused"),
        Generator::Dlss if loaded => Some("status.fg_dlss_restart"),
        _ => None,
    }
}

/// The generator the default asks for, given which can generate: DLSS,
/// else FSR, else MVFG (the layer's own, the RDNA1 path), so a run where
/// neither vendor generator can work still generates instead of silently
/// not; DLSS last only to carry the error report when none can.
fn default_generator(can: impl Fn(Generator) -> bool) -> Generator {
    Generator::DEFAULTS.into_iter().find(|&g| can(g)).unwrap_or(Generator::Dlss)
}

/// Which generator answers for `asked` (1 DLSS, 2 FSR, 3 MVFG, 4 HelixSR, else the
/// default): one named explicitly is honoured even where it cannot
/// generate ([`status`] says why; an explicit choice is never switched silently); the default falls DLSS -> FSR -> MVFG.
fn pick_generator(asked: u32, can: impl Fn(Generator) -> bool) -> Generator {
    match asked {
        1 => Generator::Dlss,
        2 => Generator::Fsr,
        3 => Generator::Mvfg,
        4 => Generator::Helix,
        _ => default_generator(can),
    }
}

fn chosen() -> Generator {
    pick_generator(ASKED_GENERATOR.load(Relaxed), can)
}

/// The generator that generates when frames are asked for, and the most
/// frames it can generate to one of the title's (DLSS 1 to 3, FSR 1); or
/// why there is no frame generation in this run (no upscaler of the
/// layer's, no camera hook, an old driver, no AMD runtime, given up after
/// failures, ...).
pub fn offered() -> Result<(Generator, u32), String> {
    let generator = chosen();
    offered_by(generator).map(|most| (generator, most)).map_err(|why| {
        if ASKED_GENERATOR.load(Relaxed) == 0 {
            let fsr = offered_by(Generator::Fsr).err().unwrap_or_default();
            let mvfg = offered_by(Generator::Mvfg).err().unwrap_or_default();
            format!("DLSS: {why}; FSR: {fsr}; MVFG: {mvfg}")
        } else {
            format!("{}: {why}", generator.name())
        }
    })
}

/// The generator named by [`ask_generator`], if one was.
fn requested_generator() -> Option<Generator> {
    Generator::ALL
        .into_iter()
        .find(|g| g.index() as u32 + 1 == ASKED_GENERATOR.load(Relaxed))
}

/// `generator` at `count` generated to each of the title's, as a multiplier
/// (`FSR 2x`); no generator or no count: `off`.
fn fg_label(generator: Option<Generator>, count: u32) -> String {
    match (generator, count) {
        (Some(generator), 1..) => format!("{} {}x", generator.name(), count + 1),
        _ => "off".to_owned(),
    }
}

/// What was requested against what effectively runs, and why they differ:
/// the disclosure the log and the settings menu share, so a
/// fallback (DLSS absent, FSR's 2x ceiling, a generator given up, a
/// launcher remap) is never silent. Disclosure only: nothing here changes
/// which generator runs, its count, or its pacing.
struct Disclosure {
    requested: String,
    effective: String,
    reason: Option<String>,
}

impl Disclosure {
    fn line(&self) -> String {
        match &self.reason {
            Some(reason) => format!(
                "frame generation disclosure: requested {}; effective {}; reason: {reason}",
                self.requested, self.effective
            ),
            None => format!(
                "frame generation disclosure: requested {}; effective {}; no fallback",
                self.requested, self.effective
            ),
        }
    }
}

/// The launcher's original choice where it remapped it for this card,
/// runtime or upscaler before launch (`LARP_FG_LAUNCHER_CHOICE`, set by
/// the launcher only then: e.g. `dlss 2x` chosen on a card with no NVIDIA
/// frame generation, written to the game as FSR 2x). Without it the game
/// log could only ever see the remapped request.
fn launcher_choice() -> Option<&'static str> {
    if LAUNCHER_STALE.load(Relaxed) {
        return None;
    }
    static CHOICE: OnceLock<Option<String>> = OnceLock::new();
    CHOICE
        .get_or_init(|| {
            std::env::var("LARP_FG_LAUNCHER_CHOICE")
                .ok()
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        })
        .as_deref()
}

/// Set when the asks change after startup: the launcher's original
/// choice no longer describes what was asked for, so it stops being
/// disclosed against the new ask.
static LAUNCHER_STALE: AtomicBool = AtomicBool::new(false);

/// A launcher choice (`dlss 2x`) as [`fg_label`] writes it (`DLSS 2x`).
fn launcher_label(choice: &str) -> String {
    let (generator, factor) = choice.split_once(' ').unwrap_or((choice, ""));
    let name = match generator.to_ascii_lowercase().as_str() {
        "dlss" => "DLSS",
        "fsr" => "FSR",
        "mvfg" => "MVFG",
        "helixsr" => "HelixSR",
        "xess" => "XeSS",
        _ => generator,
    };
    if factor.is_empty() {
        name.to_owned()
    } else {
        format!("{name} {factor}")
    }
}

/// Requested against effective for one state of the asks and the offers
/// (`offers` by generator index, [`offered_by`]'s answers; `chosen` is
/// [`chosen`]'s pick, passed in so this stays a pure, tested function).
fn disclosure_for(
    requested: Option<Generator>,
    asked: u32,
    chosen: Generator,
    offers: &[Result<u32, String>; Generator::ALL.len()],
    launcher: Option<&str>,
) -> Disclosure {
    let (effective_generator, effective, most) = if asked == 0 {
        (None, 0, None)
    } else {
        match &offers[chosen.index()] {
            Ok(most) => (Some(chosen), asked.min(*most), Some(*most)),
            Err(_) => (None, 0, None),
        }
    };
    let requested_label = if asked == 0 {
        "off".to_owned()
    } else {
        match requested {
            Some(generator) => fg_label(Some(generator), asked),
            None => format!("default (DLSS else FSR else MVFG) {}x", asked + 1),
        }
    };
    let effective_label = fg_label(effective_generator, effective);
    let mut reasons: Vec<String> = Vec::new();
    if let Some(choice) = launcher
        && launcher_label(choice) != effective_label
    {
        reasons.push(format!(
            "launcher choice '{choice}' was remapped for this card/runtime/upscaler before launch"
        ));
    }
    if asked > 0 {
        match requested {
            Some(generator) => {
                if let Err(why) = &offers[generator.index()] {
                    reasons.push(format!(
                        "{} not available: {why}; a named generator has no substitute, so frame generation is off",
                        generator.name()
                    ));
                }
            }
            None if effective == 0 => {
                // The default found nothing: name all three answers,
                // DLSS -> FSR -> MVFG, so the log shows why even the
                // RDNA1 path could not generate.
                let why = |g: Generator| {
                    offers[g.index()]
                        .as_ref()
                        .err()
                        .cloned()
                        .unwrap_or_default()
                };
                reasons.push(format!(
                    "DLSS: {}; FSR: {}; MVFG: {}",
                    why(Generator::Dlss),
                    why(Generator::Fsr),
                    why(Generator::Mvfg)
                ));
            }
            None if chosen != Generator::Dlss => {
                // Cite every generator the default passed over: FSR
                // answering cites DLSS; MVFG answering (the RDNA1 case
                // where neither vendor generator can work) cites both.
                let absent: Vec<String> = Generator::ALL
                    .into_iter()
                    .take_while(|&g| g != chosen)
                    .filter_map(|g| match &offers[g.index()] {
                        Err(why) => Some(format!("{} not available: {why}", g.name())),
                        Ok(_) => None,
                    })
                    .collect();
                if !absent.is_empty() {
                    reasons.push(format!(
                        "{}; the default falls back to {}",
                        absent.join("; "),
                        chosen.name()
                    ));
                }
            }
            None => {}
        }
        if let Some(most) = most
            && effective < asked
        {
            reasons.push(format!(
                "{} offers at most {}x; requested {}x is clamped to {}x",
                chosen.name(),
                most + 1,
                asked + 1,
                effective + 1
            ));
        }
    }
    Disclosure {
        requested: launcher.map(launcher_label).unwrap_or(requested_label),
        effective: effective_label,
        reason: (!reasons.is_empty()).then(|| reasons.join("; ")),
    }
}

/// The disclosure for the asks and offers as they stand now.
fn current_disclosure() -> Disclosure {
    let offers = Generator::ALL.map(offered_by);
    // (What was asked for, also where OptiScaler holds it off.)
    let mut d = disclosure_for(
        requested_generator(),
        ASKED.load(Relaxed),
        chosen(),
        &offers,
        launcher_choice(),
    );
    if ASKED.load(Relaxed) != 0 && chosen() == Generator::Fsr
        && let Some(rate @ Rate::Target(_)) = Rate::unpacked(ASKED_RATE.load(Relaxed))
    {
        if launcher_choice().is_none() {
            let who = if requested_generator().is_some() { "FSR" } else { "default" };
            d.requested = format!("{who} {rate}");
        }
        if offers[Generator::Fsr.index()].is_ok() {
            if crate::fsrfg::any_moment() {
                d.effective = format!("FSR {rate}");
            } else {
                d.reason.get_or_insert_with(|| "FSR Auto is unavailable in this run".to_owned());
            }
        }
    }
    if crate::optiscaler::holds() { held_off(d, crate::xefg::left_out()) } else { d }
}

/// `d` where OptiScaler generates, so that nothing of the layer's does ([`crate::optiscaler`]);
/// `xess`: the pictures XeSS frame generation was asked to show to each frame, if it was.
fn held_off(d: Disclosure, xess: Option<u32>) -> Disclosure {
    let requested = xess.map_or(d.requested, |shown| format!("XeSS {shown}x"));
    if requested == "off" {
        return Disclosure { requested, ..d };
    }
    Disclosure {
        requested,
        effective: "off".to_owned(),
        reason: Some(
            "OptiScaler generates frames by its own file (OptiScaler.ini), so LumeGX's stays off, whatever is picked; \
             only LARP_FG_WITH_OPTISCALER=1 goes before it"
                .to_owned(),
        ),
    }
}

/// The last disclosure line logged, so repeated settings applies and
/// presents do not repeat it; a changed line is a changed answer.
static LAST_DISCLOSED: Mutex<Option<String>> = Mutex::new(None);

/// Logs the requested-vs-effective line when it has changed (`context`:
/// startup, an asked-for change, a generator given up). Nothing is logged
/// before [`prepare`] has probed the generators: the offers are not known
/// yet, and the startup line in [`prepare`] covers the asks as they then
/// stand.
fn disclose_change(context: &str) {
    // (Intel's swap chain says for itself what it generates.)
    if crate::xefg::on() || OFFERED.iter().any(|offered| offered.get().is_none()) {
        return;
    }
    let line = current_disclosure().line();
    let mut last = held(&LAST_DISCLOSED);
    if last.as_deref() != Some(line.as_str()) {
        tracing::info!("{line} ({context})");
        *last = Some(line);
    }
}

/// Asks for `count` frames generated to each of the title's (0: off), from
/// any thread at any time; taken at the title's next present. What will be
/// generated: `count` within what [`offered`] says, 0 where it offers none.
pub fn ask(count: u32) -> u32 {
    let count = count.min(MOST_GENERATED);
    if ASKED.swap(count, Relaxed) != count && held(&LAST_DISCLOSED).is_some() {
        LAUNCHER_STALE.store(true, Relaxed);
    }
    disclose_change("asked for now; from the title's next present");
    wanted().1
}

/// Asks for what the setting says: pictures generated to each frame of the title's, not
/// always a whole number of them, or from 10 up the pictures a second to reach ([`Rate`]).
/// A generator that makes whole numbers alone takes the next one up.
pub fn ask_rate(value: f64) {
    let rate = Rate::of(value);
    let changed = ASKED_RATE.swap(Rate::packed(rate), Relaxed) != Rate::packed(rate);
    if changed && held(&LAST_DISCLOSED).is_some() {
        LAUNCHER_STALE.store(true, Relaxed);
    }
    if changed && let Some(rate) = rate {
        tracing::info!("frame generation: {rate} asked for, which MVFG makes, and FSR 3.1.6 where it is a frame rate; any other generator goes by whole numbers");
    }
    ask(match rate {
        Some(Rate::Target(_)) => 1,
        _ => value.max(0.0).ceil() as u32,
    });
}

/// Whether `generator` makes the pictures of `rate`: MVFG of any, FSR of a frame rate to reach where `any_moment`
/// ([`crate::fsrfg::any_moment`]). A multiplier is not FSR's: it would have 2.9x and no 3x.
fn follows(generator: Generator, rate: Rate, any_moment: bool) -> bool {
    match generator {
        Generator::Mvfg => true,
        Generator::Fsr => any_moment && matches!(rate, Rate::Target(_)),
        Generator::Dlss | Generator::Helix => false,
    }
}

/// The rate `generator` is asked for, where it is one that follows it.
fn rate_of(generator: Generator) -> Option<Rate> {
    Rate::unpacked(ASKED_RATE.load(Relaxed)).filter(|&rate| follows(generator, rate, crate::fsrfg::any_moment()))
}

/// The moments of a frame's pictures at `rate`, of which `each` are there. The menu can change the rate from
/// another thread between the present's reading of the count and this: a rate of another count waits for the
/// next present, and this frame's pictures lie at even parts. (Its moments were more than the pictures once,
/// and the game ended.)
/// `even`: they are shown at even steps.
fn phases_for(rate: Option<Rate>, each: u32, steps: &mut Steps, step: Duration, even: bool) -> Option<Phases> {
    let phases = rate.filter(|rate| rate.most() == each).map(|rate| if even { steps.next_even(rate, step) } else { steps.next(rate, step) });
    if phases.is_none() {
        // The title's own picture ends the frame: the next follow it.
        steps.anew();
    }
    phases
}

/// For the settings menu: what keeps MVFG's pictures from being turned on with the mouse ([`crate::latecam`]), if
/// anything does.
pub fn reprojection_status() -> String {
    let runs = running() == Some(Generator::Mvfg) && rate_of(Generator::Mvfg).is_some();
    if runs || !crate::latecam::wanted() {
        return String::new();
    }
    larp_core::i18n::text("status.reprojection_needs").to_owned()
}

/// The same of the pictures between them ([`crate::betweens`]); else how many are shown a second while the camera turns.
pub fn turning_status() -> String {
    use larp_core::i18n;
    let hz = crate::screenrate::hz();
    let Some(step) = betweens::step(hz) else { return String::new() };
    if running() != Some(Generator::Mvfg) || rate_of(Generator::Mvfg).is_none() || !crate::latecam::wanted() {
        return i18n::text("status.turning_needs").to_owned();
    }
    if betweens::needs_queue() {
        return i18n::text("status.turning_needs_queue").to_owned();
    }
    let rate = (1.0 / step.as_secs_f64()).round() as u32;
    if let Some(Rate::Target(n)) = rate_of(Generator::Mvfg)
        && step.as_secs_f64() * f64::from(n) >= betweens::WORTH_IT
    {
        return i18n::format("status.turning_too_low", &[&rate, &n]);
    }
    if betweens::rests() {
        return i18n::text("status.turning_rests").to_owned();
    }
    i18n::format("status.turning_rate", &[&rate, &hz])
}

/// The same of small turns that go with the hand ([`crate::smallturns`]).
pub fn small_turns_status() -> String {
    use larp_core::i18n;
    if !crate::smallturns::asked() {
        String::new()
    } else if running() != Some(Generator::Mvfg) || rate_of(Generator::Mvfg).is_none() || !crate::latecam::wanted() {
        i18n::text("status.turning_needs").to_owned()
    } else if !crate::smallturns::wanted() {
        i18n::text("status.turning_needs_queue").to_owned()
    } else {
        String::new()
    }
}

/// The same of what a turn uncovers, taken from earlier frames ([`crate::seen`]).
pub fn edge_fill_status() -> String {
    use larp_core::i18n;
    if !crate::seen::fills() || !crate::latecam::wanted() {
        String::new()
    } else if running() != Some(Generator::Mvfg) || rate_of(Generator::Mvfg).is_none() {
        i18n::text("status.turning_needs").to_owned()
    } else {
        String::new()
    }
}

/// For the settings menu: whether the generator that is chosen, or taken with none
/// chosen, makes pictures at any rate.
pub fn makes_any_rate() -> bool {
    chosen() == Generator::Mvfg
}

/// The same of the setting's one `value` that is no whole number of pictures ([`Rate::of`]).
pub fn makes_rate(value: f64) -> bool {
    Rate::of(value).is_some_and(|rate| follows(chosen(), rate, crate::fsrfg::any_moment()))
}

/// What runs, as the panel and the log name it: "2x", "1.2x", "auto 30".
pub(crate) fn times() -> String {
    match running().and_then(rate_of) {
        Some(rate) => rate.to_string(),
        None => format!("{}x", generated_each() + 1),
    }
}

/// Asks for a generator (1 DLSS, 2 FSR, 3 MVFG, 4 HelixSR; `None`: the default, DLSS where it
/// can generate, else FSR, else MVFG), from any thread at any time; taken at the
/// title's next present.
pub fn ask_generator(which: Option<u32>) {
    let which = match which {
        Some(n @ 1..=4) => n,
        _ => 0,
    };
    let before = ASKED_GENERATOR.swap(which, Relaxed);
    // (Before the start's look for it this is the saved choice, not the player's.)
    if which == 4 && before != 4 && OFFERED[Generator::Helix.index()].get().is_some() {
        crate::helixfg::chosen_anew();
    }
    if before != which && held(&LAST_DISCLOSED).is_some() {
        LAUNCHER_STALE.store(true, Relaxed);
    }
    disclose_change("asked for now; from the title's next present");
}

/// Whether the menu says that MVFG makes more: the generator was left to the default (`asked` 0), which took FSR.
fn more_by_mvfg(asked: u32, runs: Generator, mvfg: bool) -> bool {
    asked == 0 && runs == Generator::Fsr && mvfg
}

/// Whether this run can use the FSR or MVFG cost estimates in the menu. A launcher override or
/// a memory limit can leave the generator offered but unable to show any frames.
pub fn estimates_available() -> bool {
    !crate::xefg::presents() && !crate::optiscaler::holds() && !crate::fgcommit::off() && matches!(offered(), Ok((Generator::Fsr | Generator::Mvfg, 1..)))
}

/// For the settings menu: how frame generation stands against what was
/// asked for, and which generator generates; empty while none is asked for.
pub fn status() -> String {
    // Intel's swap chain generates in this run (`crate::xefg`, chosen in the launcher at the start): the F10 entries
    // for frame generation wait until a run without it.
    if crate::xefg::presents() {
        return match crate::xefg::status() {
            Some((version, shown)) => {
                let said = format!("Intel XeSS {version} {shown}x generates (chosen in the launcher); these entries count in a run without it.");
                format!("{said} {}", crate::screenrate::note(crate::screenrate::Pictures::each(shown))).trim_end().to_owned()
            }
            None => "Intel XeSS frame generation is on (chosen in the launcher), waiting for the upscaler's frames; these entries count in a run without it.".to_owned(),
        };
    }
    // (Also with ours at off: what generates is not to be looked for here.)
    if crate::optiscaler::holds() {
        return larp_core::i18n::text("status.fg_optiscaler").to_owned();
    }
    // What was asked for against what generates, where they differ.
    let differs = || {
        let d = current_disclosure();
        d.reason.map(|why| larp_core::i18n::format("status.fg_fallback", &[&d.requested, &d.effective, &why]))
    };
    let asked = asked();
    if asked == 0 {
        // With no frames asked for too: DLSS is in the list of an NVIDIA card that cannot run it.
        if requested_generator() == Some(Generator::Dlss) && let Some(why) = dlss_not_here() {
            return larp_core::i18n::format("status.not_there", &[&format!("{}: {why}", Generator::Dlss.name())]);
        }
        // (The launcher's choice may have been written as off.)
        return launcher_choice().and_then(|_| differs()).unwrap_or_default();
    }
    let (generator, most) = match offered() {
        Ok(found) => found,
        Err(why) => {
            return match said_of_helix(chosen(), crate::helixfg::refused(), crate::helixfg::loaded()) {
                Some(key) => larp_core::i18n::text(key).to_owned(),
                None => larp_core::i18n::format("status.not_there", &[&why]),
            };
        }
    };
    // The layer's upscaler, whose dispatch gives the inputs: as the title
    // was last told, without fixing what it is told first.
    if !crate::dlss::on() {
        return larp_core::i18n::text("status.fg_needs_upscaler").to_owned();
    }
    if crate::fgcommit::off() {
        return larp_core::i18n::text("status.fg_no_memory").to_owned();
    }
    let rate = rate_of(generator);
    let count = rate.map_or(asked.min(most), Rate::most);
    let mut said = if (running(), generated_each()) != (Some(generator), count) {
        larp_core::i18n::format("status.fg_next_present", &[&generator.name()])
    } else {
        match generator {
            Generator::Dlss => larp_core::i18n::format("status.fg_dlss_active", &[&count, &(count + 1)]),
            Generator::Fsr => match rate {
                Some(Rate::Target(target)) => larp_core::i18n::format("status.fg_fsr_target", &[&target, &fsr_version()]),
                _ => larp_core::i18n::format("status.fg_fsr_active", &[&count, &(count + 1), &fsr_version()]),
            },
            Generator::Mvfg => match rate {
                Some(Rate::Target(target)) => larp_core::i18n::format("status.fg_mvfg_target", &[&target]),
                Some(rate) => larp_core::i18n::format("status.fg_mvfg_rate", &[&rate]),
                None => larp_core::i18n::format("status.fg_mvfg_active", &[&count, &(count + 1)]),
            },
            Generator::Helix => larp_core::i18n::format("status.fg_helixsr_active", &[&count, &(count + 1)]),
        }
    };
    let too_many = crate::screenrate::note(pictures_of(rate, count));
    // (Not where the screen cannot show what 2x makes.)
    if too_many.is_empty() && more_by_mvfg(ASKED_GENERATOR.load(Relaxed), generator, can(Generator::Mvfg)) {
        said.push(' ');
        said.push_str(&larp_core::i18n::format("status.fg_more_mvfg", &[&larp_core::i18n::text("setting.frame_generator.label")]));
    }
    if let Some(note) = differs() {
        said.push(' ');
        said.push_str(&note);
    }
    if !too_many.is_empty() {
        said.push(' ');
        said.push_str(&too_many);
    }
    said
}

/// The version of FSR frame generation that runs: the one AMD's runtime
/// named for the last context made, else the newest it offers, which it
/// makes unless told otherwise.
fn fsr_version() -> String {
    held(&FSR_RUNS).clone().unwrap_or_else(|| {
        FSR_VERSIONS.get().and_then(|v| v.first()).map_or_else(|| "?".to_owned(), |v| format!("{v} (offered)"))
    })
}

/// For the performance panel: the version AMD's runtime named for the last
/// FSR frame generation context made, if one was.
pub(crate) fn fsr_version_made() -> Option<String> {
    held(&FSR_RUNS).clone()
}

/// The most frames the chosen generator makes to each of the title's, for what the menus list: what
/// it said at the start, else what its kind makes.
pub fn most() -> u32 {
    let generator = chosen();
    offered_by(generator).unwrap_or(match generator {
        Generator::Fsr => FSR_MOST,
        Generator::Mvfg => crate::mvfg::MOST,
        Generator::Helix => crate::helixfg::MOST,
        Generator::Dlss => MOST_GENERATED,
    })
}

/// The generator asked for and the pictures it is to show for the title's frames.
pub(crate) fn asked_for() -> (&'static str, crate::screenrate::Pictures) {
    let (generator, count) = wanted();
    (generator.name(), pictures_of(rate_of(generator).filter(|_| count != 0), count))
}

/// The pictures of `rate`, or of `count` generated to each frame without one.
fn pictures_of(rate: Option<Rate>, count: u32) -> crate::screenrate::Pictures {
    use crate::screenrate::Pictures;
    match rate {
        Some(Rate::Tenths(n)) => Pictures::Tenths(n),
        Some(Rate::Target(n)) => Pictures::Target(n),
        None => Pictures::each(count + 1),
    }
}

/// What was asked for; none while OptiScaler generates ([`crate::optiscaler`]).
fn asked() -> u32 {
    if crate::optiscaler::holds() { 0 } else { ASKED.load(Relaxed) }
}

/// The generator asked for, and the count asked for within what it offers.
fn wanted() -> (Generator, u32) {
    let generator = chosen();
    match OFFERED[generator.index()].get() {
        // (Of a rate: the most pictures shown to one frame.)
        Some(Ok(most)) if can(generator) => match rate_of(generator).filter(|_| asked() != 0) {
            Some(rate) => (generator, rate.most()),
            None => (generator, asked().min(*most)),
        },
        _ => (generator, 0),
    }
}

/// The pictures shown to each present of the title's by what is asked for now:
/// its own and those generated to it.
pub(crate) fn pictures_a_present() -> u32 {
    let (generator, each) = wanted();
    // (The most of a rate has the title's own among them.)
    each + u32::from(each == 0 || rate_of(generator).is_none())
}

/// The frames generated to each of the title's as of its last present (0:
/// off), and the generator (its index and one; 0: off); changed only by
/// [`switch`] and [`turn_off`], under the lock of [`PRESENTING`], which holds a presenting
/// side exactly while they are not 0.
static GENERATED_EACH: AtomicU32 = AtomicU32::new(0);
static RUNNING: AtomicU32 = AtomicU32::new(0);

/// The title's presents still to pass after its last frame reset before
/// frames are generated again ([`frame_reset`]; 0: none).
static HOLD: AtomicU32 = AtomicU32::new(0);
/// The presents after a frame reset without generation: about a second, in
/// which the title makes its new targets and the last of the old ones go.
const HOLD_PRESENTS: u32 = 30;

/// Counts a present of the title's against `hold`; whether it is held.
fn holds(hold: &AtomicU32) -> bool {
    hold.fetch_update(Relaxed, Relaxed, |left| left.checked_sub(1)).is_ok()
}

/// For card tests: a generator that offers one frame, none of whose code runs
/// as no present has inputs.
#[cfg(test)]
pub(crate) fn offer_for_test() {
    let _ = OFFERED[Generator::Fsr.index()].set(Ok(1));
    ask_generator(Some(2));
}

/// The title's frame reset begins, whichever setting asked for it
/// (`crate::dlss::resetting`): it makes its targets again, and presents
/// nothing until they are there. What frame generation holds on the card
/// (its feature, pictures and copies, not its small things: [`SHELF`]) goes
/// first, so that it does not lie beside both sets of targets, and frames are
/// generated again [`HOLD_PRESENTS`] presents after. Intel's swap chain
/// ([`crate::xefg`]) keeps what it has.
///
/// This is the title's render thread, which its update thread waits for: it
/// does not wait for ever for a thread that shows a picture and may itself
/// stand still. After [`RESET_WAIT`] the next present turns it off (the hold).
pub(crate) fn frame_reset() {
    if asked() == 0 {
        return;
    }
    let turn = keep().turn(RESETS_SEEN.fetch_add(1, Relaxed));
    if turn != Turn::Off {
        stay_through_reset(turn == Turn::Anew);
        return;
    }
    // Before the lock: a present that waits for it finds the hold.
    HOLD.store(HOLD_PRESENTS, Relaxed);
    let Some(mut presenting) = held_within(&PRESENTING, RESET_WAIT) else {
        tracing::warn!("frame generation: still showing a picture as the title makes its targets again; off at its next present");
        return;
    };
    if generated_each() != 0
        && let Some(host) = crate::host::host()
    {
        turn_off(&mut presenting, host);
        tracing::info!("frame generation: off while the title makes its targets again; back {HOLD_PRESENTS} presents after");
    }
}

/// What of frame generation's own is kept as it goes off, or as the title makes its targets again.
///
/// The RX 5700 XT was lost some 2 s after frame generation had been let go at a graphics change (every run of
/// eight, within 2 to 9 changes). It stayed through 25 changes with nothing let go, and through 25 with all let
/// go but the clock: something reads in the 64 KB of card addresses the clock's read-back buffer has, past its
/// data, where small textures come and go too, and with the clock gone they can be empty. Who reads there is not
/// known, so what is small is never given back.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Keep {
    /// Nothing goes at the title's frame reset ([`stay_through_reset`]).
    stay: bool,
    /// The clock (a query heap and a buffer of 1 KB) and the lanes (lists, their memory, fences) stay for the
    /// life of the process and are used again: [`SHELF`].
    clock: bool,
    lanes: bool,
    /// For tests, with the rest let go: of the clock its read-back buffer alone, or its query heap alone (a leak
    /// each time).
    part: Option<ClockPart>,
    /// For tests, at the resets in turn: it goes off, its large things are made anew, all stays.
    turns: bool,
}

/// What a frame reset does with frame generation.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Turn {
    /// It goes off, and on again [`HOLD_PRESENTS`] later.
    Off,
    /// It stays on, and its context, pictures and copies are made again as for another size.
    Anew,
    Stay,
}

/// The title's frame resets with frame generation asked for.
static RESETS_SEEN: AtomicU64 = AtomicU64::new(0);

impl Keep {
    /// `LARP_FG_KEEP`: the small things by default; `1` everything through the title's frame reset; `0` nothing, as
    /// in 1.0.12 and 1.0.13. For tests `clock` (of the small things the clock alone), `readback` and `queries` (of
    /// the clock that part alone), `turns` ([`Keep::turns`]).
    fn of(text: &str) -> Keep {
        let small = Keep { stay: false, clock: true, lanes: true, part: None, turns: false };
        let none = Keep { clock: false, lanes: false, ..small };
        match text.trim().to_ascii_lowercase().as_str() {
            "0" | "off" | "false" | "no" => none,
            "1" => Keep { stay: true, ..small },
            "clock" => Keep { lanes: false, ..small },
            "readback" => Keep { part: Some(ClockPart::Readback), ..none },
            "queries" => Keep { part: Some(ClockPart::Queries), ..none },
            "turns" => Keep { turns: true, ..small },
            _ => small,
        }
    }

    /// The `n`th reset (from 0).
    fn turn(self, n: u64) -> Turn {
        match n % 3 {
            _ if self.stay => Turn::Stay,
            1 if self.turns => Turn::Anew,
            2 if self.turns => Turn::Stay,
            _ => Turn::Off,
        }
    }
}

fn keep() -> Keep {
    static KEEP: OnceLock<Keep> = OnceLock::new();
    *KEEP.get_or_init(|| Keep::of(&std::env::var("LARP_FG_KEEP").unwrap_or_default()))
}

/// The title's frame reset with [`Keep::stay`]: what waits is shown, our lists that name the title's old textures
/// run (they are in no submission of the title's, so nothing else waits for them), and the frame before the
/// reset is not generated to. Nothing is released: some 200 MB at 1920x1080 stay beside the new targets. For a
/// test (`anew`) the large things go, as a change of the picture's size lets them.
fn stay_through_reset(anew: bool) {
    let Some(mut presenting) = held_within(&PRESENTING, RESET_WAIT) else {
        tracing::warn!("frame generation: still showing a picture as the title makes its targets again; it stays as it is");
        return;
    };
    let (Some(p), Some(host)) = (presenting.as_mut(), crate::host::host()) else { return };
    p.catch_up(host);
    let ended = p.wait(OFF_WAIT);
    p.anew = true;
    p.earlier = None;
    // (Their copies stay in [`COPIES`]: made anew only where the size changes.)
    held(&PENDING).clear();
    PENDING_ANY.store(false, Relaxed);
    *held(&SUBMITTED) = None;
    if anew && ended == Drained::Reached {
        (p.sets, p.feature, p.car, p.turn, p.edge) = (three(), None, None, None, None);
        *held(&COPIES) = None;
    }
    tracing::info!(?ended, anew, "frame generation: stays as the title makes its targets again");
}

/// The frames generated to each of the title's now (0: off).
pub fn generated_each() -> u32 {
    GENERATED_EACH.load(Relaxed)
}

/// The generated frames AMD's swap chain was given to show.
pub(crate) fn proxied() -> u64 {
    PROXIED.load(Relaxed)
}

/// The generator that generates now.
pub fn running() -> Option<Generator> {
    Generator::ALL.into_iter().find(|g| g.index() as u32 + 1 == RUNNING.load(Relaxed))
}

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// How long the title's frame reset waits for a picture being shown.
const RESET_WAIT: Duration = Duration::from_millis(500);

/// [`held`], or `None` where another thread still has it after `most`.
fn held_within<T>(mutex: &Mutex<T>, most: Duration) -> Option<MutexGuard<'_, T>> {
    let start = Instant::now();
    loop {
        match mutex.try_lock() {
            Ok(guard) => return Some(guard),
            Err(std::sync::TryLockError::Poisoned(e)) => return Some(e.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) if start.elapsed() >= most => return None,
            Err(std::sync::TryLockError::WouldBlock) => std::thread::sleep(Duration::from_micros(200)),
        }
    }
}

/// The title's camera for the frame it is drawing: its camera matrix (rows
/// right, up, back and position in the world; a point of the camera's
/// space times the matrix is the point in the world) and its projection's
/// near and far distance, vertical field of view in degrees and aspect.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub matrix: [[f32; 4]; 4],
    pub near: f32,
    pub far: f32,
    pub fov_degrees: f32,
    pub aspect: f32,
}

static CAMERA_SOURCE: OnceLock<fn() -> Option<Camera>> = OnceLock::new();

/// Sets what reads the title's camera on the thread that records its
/// upscaler dispatch. Without one no frame is generated.
pub fn set_camera_source(source: fn() -> Option<Camera>) {
    let _ = CAMERA_SOURCE.set(source);
}

/// Asks each generator whether it is there, and keeps the answers for
/// [`offered`]: NGX, once [`crate::dlss::prepare`] made it ready, and AMD's
/// runtime, once [`crate::ffx::prepare`] loaded it. The lines to print:
/// each generator's answer, and what frame generation starts with. `data`: the
/// title's folder, where a try of HelixSR's is marked.
pub fn prepare(data: Option<&std::path::Path>) -> Vec<String> {
    if let Some(data) = data {
        crate::helixfg::keep_mark_in(data);
    }
    let mut lines = Vec::new();
    crate::optiscaler::at_start();
    for generator in Generator::ALL {
        let found = OFFERED[generator.index()]
            .get_or_init(|| match generator {
                Generator::Dlss => available_dlss(),
                Generator::Fsr => available_fsr(),
                Generator::Mvfg => available_mvfg(),
                Generator::Helix => available_helix(),
            })
            .clone();
        let name = generator.name();
        lines.push(match found {
            Ok(_) if generator == Generator::Fsr && crate::fsrfg::any_moment() => {
                format!("frame generation by {name} available: 2x or Auto 30, 40, 60 (FSR 3.1.6)")
            }
            Ok(most) => format!(
                "frame generation by {name} available: at most {most} generated to each frame of the title ({}x){}",
                most + 1,
                match generator {
                    Generator::Dlss | Generator::Mvfg => String::new(),
                    Generator::Helix => "; an experiment, only when chosen".to_owned(),
                    Generator::Fsr => format!("; versions {}", FSR_VERSIONS.get().map_or(String::new(), |v| v.join(", "))),
                }
            ),
            Err(why) => format!("frame generation by {name} not there: {why}"),
        });
    }
    let ((generator, start), asked) = (wanted(), asked());
    let name = generator.name();
    lines.push(format!(
        "frame generation {}; changed in the layer's menu, made at the first present it is on for",
        match (start, rate_of(generator)) {
            (0, _) => "off at the start".to_owned(),
            (_, Some(rate)) => format!("by {name} at the start, {rate}"),
            (n, _) if n < asked => format!("by {name} at the start, {n} generated to each frame ({}x; asked {}x)", n + 1, asked + 1),
            (n, _) => format!("by {name} at the start, {n} generated to each frame ({}x)", n + 1),
        },
    ));
    if !crate::xefg::on() {
        let line = current_disclosure().line();
        *held(&LAST_DISCLOSED) = Some(line.clone());
        lines.push(line);
    }
    lines
}

/// The most frames NGX's feature generates to one of the title's, or why
/// it is not there.
fn available_dlss() -> Result<u32, String> {
    let ngx = crate::dlss::ngx().ok_or("NGX is not ready (DLSS's line says why)")?;
    if CAMERA_SOURCE.get().is_none() {
        return Err(NO_CAMERA_HOOK.to_owned());
    }
    let _held = crate::dlss::lock();
    let mut caps = std::ptr::null_mut();
    // SAFETY: the core's export; it writes the map's pointer.
    let result = unsafe { (ngx.capability)(&mut caps) };
    if !succeeded(result) || caps.is_null() {
        return Err(format!("NGX gave no capability parameters ({result:#x})"));
    }
    let map = Map { params: caps, layout: ngx.layout };
    let available = map.get_i32(c"FrameGeneration.Available");
    let old_driver = map.get_i32(c"FrameGeneration.NeedsUpdatedDriver");
    let init_result = map.get_i32(c"FrameGeneration.FeatureInitResult");
    let driver = (map.get_u32(c"FrameGeneration.MinDriverVersionMajor"), map.get_u32(c"FrameGeneration.MinDriverVersionMinor"));
    let most = map.get_u32(c"DLSSG.MultiFrameCountMax");
    // SAFETY: a map from the capability call, which the caller destroys.
    unsafe { (ngx.destroy)(caps) };
    if old_driver.is_some_and(|v| v != 0) {
        return Err(format!("frame generation needs a newer driver (at least {:?}.{:?})", driver.0, driver.1));
    }
    if available != Some(1) {
        return Err(format!(
            "frame generation is not available (FrameGeneration.Available {available:?}, FeatureInitResult \
             {init_result:?}; the model nvngx_dlssg.dll is looked for in the model folder LARP_DLSS_PATH)"
        ));
    }
    Ok(most.unwrap_or(1).clamp(1, MOST_GENERATED))
}

/// The layer's own generator needs only the frame's inputs, which come with
/// the title's upscaler dispatch.
fn available_mvfg() -> Result<u32, String> {
    if CAMERA_SOURCE.get().is_none() {
        return Err(NO_CAMERA_HOOK.to_owned());
    }
    Ok(crate::mvfg::MOST)
}

/// HelixSR's needs its DLL and, as the others, the frame's inputs.
fn available_helix() -> Result<u32, String> {
    if CAMERA_SOURCE.get().is_none() {
        return Err(NO_CAMERA_HOOK.to_owned());
    }
    crate::helixfg::find()
}

/// For the settings menu: whether HelixSR's frame generation was found at the start.
pub fn helix_found() -> bool {
    matches!(OFFERED[Generator::Helix.index()].get(), Some(Ok(_)))
}

/// For the settings menu: why DLSS frame generation, looked for at the start, cannot run here: the card,
/// its driver or its files. Not known before the look, and not what only this run has against it.
pub fn dlss_not_here() -> Option<&'static str> {
    OFFERED[Generator::Dlss.index()].get()?.as_ref().err().map(String::as_str)
}

/// Whether a change from `running` to `next` goes through off: HelixSR's and another's are never both there.
fn one_at_a_time(running: Option<Generator>, next: Generator) -> bool {
    running.is_some_and(|now| now != next && [now, next].contains(&Generator::Helix))
}

/// The most frames FSR generates to one of the title's, or why it is not
/// there: AMD's runtime, and a version of its frame generation for the card.
fn available_fsr() -> Result<u32, String> {
    crate::ffx::prepare().map_err(|why| format!("AMD's FidelityFX runtime is not there: {why}"))?;
    if CAMERA_SOURCE.get().is_none() {
        return Err(NO_CAMERA_HOOK.to_owned());
    }
    let versions: Vec<String> = crate::ffx::versions(crate::ffx::CREATE_FRAMEGENERATION).into_iter().map(|(_, name)| name).collect();
    if versions.is_empty() {
        return Err("AMD's FidelityFX runtime offers no frame generation on this card".to_owned());
    }
    crate::fsrfg::look_for_any_moment(&versions);
    let _ = FSR_VERSIONS.set(versions);
    Ok(FSR_MOST)
}

/// What the layer's answer to the title's upscaler dispatch (DLSS's or
/// FSR's) knows of the frame.
pub(crate) struct Dispatched {
    /// The title's depth and motion vector textures.
    pub depth: This,
    pub vectors: This,
    pub render: [u32; 2],
    pub upscale: [u32; 2],
    pub vectors_scale: [f32; 2],
    /// As passed to the upscaler, in render pixels.
    pub jitter: [f32; 2],
    pub reset: bool,
    /// The two plane distances of the description (the title swaps them
    /// when its depth is inverted) and its vertical field of view, radians.
    pub planes: [f32; 2],
    pub fov: f32,
    pub depth_inverted: bool,
    pub vectors_jittered: bool,
    pub vectors_at_output: bool,
}

/// Our copies of a frame's depth and motion vectors. Whoever names them in
/// a list holds a share until the list has run.
struct InputCopies {
    depth: ID3D12Resource,
    vectors: ID3D12Resource,
    /// Width, height and format of the title's two textures.
    made_for: [(u64, u32, i32); 2],
}

/// A frame's inputs, from its dispatch to its present.
struct Inputs {
    copies: Arc<InputCopies>,
    render: [u32; 2],
    /// The part of the motion vector texture the frame uses.
    vectors_size: [u32; 2],
    vectors_scale: [f32; 2],
    jitter: [f32; 2],
    reset: bool,
    planes: [f32; 2],
    fov: f32,
    depth_inverted: bool,
    vectors_jittered: bool,
    vectors_at_output: bool,
    camera: Option<Camera>,
}

static COPIES: Mutex<Option<Arc<InputCopies>>> = Mutex::new(None);

/// Inputs by the title list their dispatch was recorded into, until that
/// list is submitted; and whether there are any.
static PENDING: Mutex<Vec<(usize, Inputs)>> = Mutex::new(Vec::new());
static PENDING_ANY: AtomicBool = AtomicBool::new(false);

/// The inputs of the dispatch last submitted, until a present takes them.
static SUBMITTED: Mutex<Option<Inputs>> = Mutex::new(None);

// Since the last report.
/// By generator ([`Generator::index`]).
static GENERATED: [AtomicU64; Generator::ALL.len()] = [const { AtomicU64::new(0) }; Generator::ALL.len()];
static PRESENTED: AtomicU64 = AtomicU64::new(0);
static TITLE_FRAMES: AtomicU64 = AtomicU64::new(0);
/// By generator.
static FAILED: [AtomicU64; Generator::ALL.len()] = [const { AtomicU64::new(0) }; Generator::ALL.len()];
static NO_INPUTS: AtomicU64 = AtomicU64::new(0);
static NO_CAMERA: AtomicU64 = AtomicU64::new(0);
static STEPPED_ASIDE: AtomicU64 = AtomicU64::new(0);
static RESETS: AtomicU64 = AtomicU64::new(0);
static LATE: AtomicU64 = AtomicU64::new(0);
static DROPPED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// Why they were let go: another one was due, the next frame was there, the
/// swap chain's buffers were made again.
const OVERDUE: usize = 0;
const OVERTAKEN: usize = 1;
const RESIZED: usize = 2;
static COPIED: AtomicU64 = AtomicU64::new(0);
static UNSUBMITTED: AtomicU64 = AtomicU64::new(0);
/// FSR generations the car fix ([`crate::fgcar`]) was on for, without its mask.
static NO_CAR_MASK: AtomicU64 = AtomicU64::new(0);
/// Since the start; by generator.
static FEATURES: [AtomicU64; Generator::ALL.len()] = [const { AtomicU64::new(0) }; Generator::ALL.len()];
static COPIES_MADE: AtomicU64 = AtomicU64::new(0);

fn describe(texture: &ID3D12Resource) -> (D3D12_RESOURCE_DESC, (u64, u32, i32)) {
    // SAFETY: a live resource.
    let desc = unsafe { texture.GetDesc() };
    (desc, (desc.Width, desc.Height, desc.Format.0))
}

/// A texture of ours like `desc`, in `state`.
pub(crate) fn texture(desc: &D3D12_RESOURCE_DESC, state: D3D12_RESOURCE_STATES) -> Option<ID3D12Resource> {
    let host = crate::host::host()?;
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation of a texture.
    match unsafe { host.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, desc, state, None, &mut made) } {
        Ok(()) => made.inspect(|t| crate::hostmem::committed(crate::hostmem::Pool::FrameGen, &heap, t)),
        Err(e) => {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::warn!(
                    error = %e,
                    width = desc.Width,
                    height = desc.Height,
                    format = desc.Format.0,
                    "frame generation: a texture of ours could not be made (said once)"
                );
            }
            None
        }
    }
}

/// Textures to keep a frame of `size` in ([`crate::seen`]).
fn plate(size: [u32; 2], format: DXGI_FORMAT) -> Option<crate::seen::Plate> {
    let of = |[w, h]: [u32; 2], format| {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(w),
            Height: h,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        texture(&desc, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE)
    };
    let [color, depth] = betweens::kept_sizes(size);
    Some(crate::seen::Plate {
        color: of(color, crate::mvfg::read_format(format))?,
        depth: of(depth, windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16_FLOAT)?,
        gains: of(betweens::GAINS_SIZE, betweens::GAINS)?,
        sums: of(betweens::SUMS_SIZE, betweens::SUMS)?,
        of: None,
    })
}

/// What a frame's pictures lack, from the frames kept ([`crate::mvfg::Frame::fill`]).
struct Fills<'a> {
    host: &'a Host,
    pictures: &'a Pictures,
    views: &'a betweens::Views,
    size: [u32; 2],
    format: DXGI_FORMAT,
    /// The camera turned so far that what was behind the player is a wide strip: where that is, across.
    sharp: Option<[i32; 2]>,
    clock: std::cell::RefCell<&'a mut Option<Clock>>,
    stamps: std::cell::RefCell<Vec<Option<u32>>>,
}

impl crate::mvfg::Fill for Fills<'_> {
    fn ways(&self, k: usize) -> Vec<M4> {
        self.views.to_made(k)
    }

    fn record(&self, list: &ID3D12GraphicsCommandList, k: usize, ends: &[[f64; 2]; 4]) {
        let (Some(made), Some(depths), Some(as_made)) = (self.pictures.generated.get(k), self.pictures.depths.get(k), self.views.turn(k, [0.0; 2], self.size)) else {
            return;
        };
        let places = betweens::where_to_fill(ends, self.sharp, self.size);
        if places.is_empty() {
            return;
        }
        let (uav, target, pixel) = (D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE);
        let mut clock = self.clock.borrow_mut();
        let stamp = clock.as_mut().and_then(|clock| clock.start(list));
        // SAFETY: an open list; pictures of ours in the states they are generated in.
        unsafe {
            list.ResourceBarrier(&[transition(made, uav, target), transition(depths, uav, pixel)]);
            betweens::fill(self.host, list, (made, self.format), depths, as_made, ends, self.sharp.is_some(), &places);
            list.ResourceBarrier(&[transition(made, target, uav), transition(depths, pixel, uav)]);
        }
        if let Some(clock) = &**clock {
            clock.end(list, stamp);
        }
        self.stamps.borrow_mut().push(stamp);
    }
}

/// Our copies for a depth and a motion vector texture of the title: the
/// ones there are if they fit, else new ones.
fn input_copies(depth: &ID3D12Resource, vectors: &ID3D12Resource) -> Option<Arc<InputCopies>> {
    let (depth_desc, depth_key) = describe(depth);
    let (vectors_desc, vectors_key) = describe(vectors);
    let mut slot = held(&COPIES);
    if let Some(copies) = slot.as_ref().filter(|c| c.made_for == [depth_key, vectors_key]) {
        return Some(copies.clone());
    }
    // As the title's, less what only its own use needs: a copy is written
    // by copies and read by the feature.
    let like = |mut desc: D3D12_RESOURCE_DESC| {
        desc.Alignment = 0;
        desc.Flags &= D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
        desc
    };
    let made = Arc::new(InputCopies {
        depth: texture(&like(depth_desc), INPUT_REST)?,
        vectors: texture(&like(vectors_desc), INPUT_REST)?,
        made_for: [depth_key, vectors_key],
    });
    COPIES_MADE.fetch_add(1, Relaxed);
    tracing::debug!(
        depth = format_args!("{}x{} format {}", depth_key.0, depth_key.1, depth_key.2),
        motion_vectors = format_args!("{}x{} format {}", vectors_key.0, vectors_key.1, vectors_key.2),
        "frame generation: copies of the frame's depth and motion vectors made"
    );
    *slot = Some(made.clone());
    Some(made)
}

/// The title's upscaler dispatch was answered on `list`, the host side of
/// `title_list`: the frame's depth and motion vectors are copied where the
/// dispatch stands, and its camera is read.
pub(crate) fn dispatched(list: &HostList, title_list: This, d: &Dispatched) {
    if generated_each() == 0 && !crate::xefg::on() {
        return;
    }
    let _zone = larp_tracy::zone!("frame generation: copy the frame's inputs");
    let (Some(depth), Some(vectors)) = (crate::resource::host_resource(d.depth), crate::resource::host_resource(d.vectors)) else {
        return;
    };
    let Some(copies) = input_copies(depth, vectors) else { return };
    const COPY_SOURCE: u32 = 0x800;
    crate::cardzones::own(list, "layer: the frame's inputs copied for frame generation");
    crate::list::uses(list, d.depth, COPY_SOURCE);
    crate::list::uses(list, d.vectors, COPY_SOURCE);
    // SAFETY: an open host list; the title's two textures in the layouts
    // it hands them to its upscaler in, which shaders read and so a copy
    // may (`crate::barriers`); our two, which every list leaves in their
    // state of rest.
    unsafe {
        list.list().ResourceBarrier(&[
            transition(&copies.depth, INPUT_REST, D3D12_RESOURCE_STATE_COPY_DEST),
            transition(&copies.vectors, INPUT_REST, D3D12_RESOURCE_STATE_COPY_DEST),
        ]);
        list.list().CopyResource(&copies.depth, depth);
        list.list().CopyResource(&copies.vectors, vectors);
        list.list().ResourceBarrier(&[
            transition(&copies.depth, D3D12_RESOURCE_STATE_COPY_DEST, INPUT_REST),
            transition(&copies.vectors, D3D12_RESOURCE_STATE_COPY_DEST, INPUT_REST),
        ]);
    }
    list.hold(Box::new(copies.clone()));
    COPIED.fetch_add(1, Relaxed);
    let inputs = Inputs {
        copies,
        render: d.render,
        vectors_size: if d.vectors_at_output { d.upscale } else { d.render },
        vectors_scale: d.vectors_scale,
        jitter: d.jitter,
        reset: d.reset,
        planes: d.planes,
        fov: d.fov,
        depth_inverted: d.depth_inverted,
        vectors_jittered: d.vectors_jittered,
        vectors_at_output: d.vectors_at_output,
        camera: CAMERA_SOURCE.get().and_then(|read| read()),
    };
    let key = title_list as usize;
    let mut pending = held(&PENDING);
    // A list recorded again without having been submitted, and lists the
    // title threw away.
    pending.retain(|(k, _)| *k != key);
    if pending.len() >= 8 {
        pending.remove(0);
        UNSUBMITTED.fetch_add(1, Relaxed);
    }
    pending.push((key, inputs));
    PENDING_ANY.store(true, Relaxed);
}

/// The title submits `lists`, in this order, on the thread that presents:
/// on the card's queue now, or held by their queue and run by the next
/// present at the latest (`crate::queue::release_held`).
pub(crate) fn submitted(lists: &[This]) {
    if !PENDING_ANY.load(Relaxed) {
        return;
    }
    let mut pending = held(&PENDING);
    for &list in lists {
        if let Some(i) = pending.iter().position(|(k, _)| *k == list as usize) {
            let (_, mut inputs) = pending.remove(i);
            let mut submitted = held(&SUBMITTED);
            // A dispatch no present took: its reset still counts.
            inputs.reset |= submitted.as_ref().is_some_and(|earlier| earlier.reset);
            *submitted = Some(inputs);
        }
    }
    PENDING_ANY.store(!pending.is_empty(), Relaxed);
}

/// What XeSS frame generation ([`crate::xefg`]) takes of the frame the title presents next: our copies of its depth
/// and motion vectors (kept by the present until its list has run), the part of the motion vectors used, their scale, the
/// jitter, a reset, the flags, and the camera as world-to-view and view-to-clip matrices (row vectors, row-major), if
/// the title's record is its camera. From MrEikka/jaxe.
pub(crate) struct XefgInputs {
    pub(crate) depth: ID3D12Resource,
    pub(crate) vectors: ID3D12Resource,
    /// The part of the depth in use.
    pub(crate) render: [u32; 2],
    pub(crate) vectors_size: [u32; 2],
    pub(crate) vectors_scale: [f32; 2],
    pub(crate) jitter: [f32; 2],
    pub(crate) reset: bool,
    pub(crate) depth_inverted: bool,
    pub(crate) vectors_jittered: bool,
    pub(crate) vectors_at_output: bool,
    pub(crate) camera: Option<([[f32; 4]; 4], [[f32; 4]; 4])>,
}

/// The inputs of the last frame submitted, taken. Our copies rest in [`INPUT_REST`] between lists.
pub(crate) fn take_for_xefg() -> Option<XefgInputs> {
    let i = held(&SUBMITTED).take()?;
    let camera = i.camera.as_ref().and_then(|c| View::of(c, &i)).map(|v| (single(&v.from_world), single(&v.to_clip)));
    Some(XefgInputs {
        depth: i.copies.depth.clone(),
        vectors: i.copies.vectors.clone(),
        render: i.render,
        vectors_size: i.vectors_size,
        vectors_scale: i.vectors_scale,
        jitter: i.jitter,
        reset: i.reset,
        depth_inverted: i.depth_inverted,
        vectors_jittered: i.vectors_jittered,
        vectors_at_output: i.vectors_at_output,
        camera,
    })
}

/// The state our input copies rest in between lists.
pub(crate) const XEFG_INPUT_STATE: D3D12_RESOURCE_STATES = INPUT_REST;

type M4 = [[f64; 4]; 4];

fn mul(a: &M4, b: &M4) -> M4 {
    let mut out = [[0.0; 4]; 4];
    for (i, row) in out.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = (0..4).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    out
}

fn single(m: &M4) -> [[f32; 4]; 4] {
    m.map(|row| row.map(|v| v as f32))
}

/// A camera as the feature wants it. Vectors are rows and a matrix stands
/// to their right, as in the title: translation in the fourth row.
#[derive(Clone, Copy)]
struct View {
    /// Camera space to the world, and back.
    to_world: M4,
    from_world: M4,
    /// Camera space to clip space without jitter, and back.
    to_clip: M4,
    from_clip: M4,
    near: f32,
    far: f32,
    /// Radians.
    fov: f32,
    aspect: f32,
}

impl View {
    /// From the title's camera, if it is one: finite, its axes of length
    /// one and at right angles, and its projection the one the dispatch
    /// names.
    fn of(camera: &Camera, inputs: &Inputs) -> Option<View> {
        let m = camera.matrix;
        let axis = |i: usize| [f64::from(m[i][0]), f64::from(m[i][1]), f64::from(m[i][2])];
        let (right, up, back, at) = (axis(0), axis(1), axis(2), axis(3));
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let all = [right, up, back, at];
        if !all.iter().flatten().all(|v| v.is_finite()) {
            return None;
        }
        let unit = |a: [f64; 3]| (dot(a, a) - 1.0).abs() < 0.02;
        let square = |a: [f64; 3], b: [f64; 3]| dot(a, b).abs() < 0.02;
        if !(unit(right) && unit(up) && unit(back) && square(right, up) && square(up, back) && square(back, right)) {
            return None;
        }
        // Whichever way round the record has them (the title swaps the
        // dispatch's two when its depth is inverted).
        let (near, far) = (f64::from(camera.near.min(camera.far)), f64::from(camera.near.max(camera.far)));
        let fov = f64::from(camera.fov_degrees).to_radians();
        let aspect = f64::from(camera.aspect);
        if !(near > 0.0 && far > near && far.is_finite() && fov > 0.01 && fov < 3.1 && aspect > 0.1 && aspect < 10.0) {
            return None;
        }
        // The dispatch's planes and field of view come from this record.
        let (least, most) = (f64::from(inputs.planes[0].min(inputs.planes[1])), f64::from(inputs.planes[0].max(inputs.planes[1])));
        let close = |a: f64, b: f64| (a - b).abs() <= 1e-3 * a.abs().max(b.abs());
        if !(close(near, least) && close(far, most) && close(fov, f64::from(inputs.fov))) {
            return None;
        }
        let to_world = [
            [right[0], right[1], right[2], 0.0],
            [up[0], up[1], up[2], 0.0],
            [back[0], back[1], back[2], 0.0],
            [at[0], at[1], at[2], 1.0],
        ];
        // The inverse of a rotation and a translation.
        let from_world = [
            [right[0], up[0], back[0], 0.0],
            [right[1], up[1], back[1], 0.0],
            [right[2], up[2], back[2], 0.0],
            [-dot(at, right), -dot(at, up), -dot(at, back), 1.0],
        ];
        // The camera looks down its negative third axis; depth runs from 0
        // at the near plane to 1 at the far one, or the other way round.
        let (sx, sy) = (1.0 / ((fov / 2.0).tan() * aspect), 1.0 / (fov / 2.0).tan());
        let (a, b) = if inputs.depth_inverted {
            (near / (far - near), near * far / (far - near))
        } else {
            (far / (near - far), near * far / (near - far))
        };
        let to_clip = [[sx, 0.0, 0.0, 0.0], [0.0, sy, 0.0, 0.0], [0.0, 0.0, a, -1.0], [0.0, 0.0, b, 0.0]];
        let from_clip = [[1.0 / sx, 0.0, 0.0, 0.0], [0.0, 1.0 / sy, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0 / b], [0.0, 0.0, -1.0, a / b]];
        Some(View { to_world, from_world, to_clip, from_clip, near: near as f32, far: far as f32, fov: fov as f32, aspect: aspect as f32 })
    }

    /// This camera's clip space to `other`'s.
    fn clip_to_clip_of(&self, other: &View) -> M4 {
        mul(&mul(&mul(&self.from_clip, &self.to_world), &other.from_world), &other.to_clip)
    }

    /// The clip space of the camera at `t` of the way from `earlier` to this one, to that of the camera turned on from it
    /// by `lead`, round what is at `around` in its space ([`crate::latecam`]).
    fn led(&self, earlier: &View, t: f64, lead: [f64; 2], around: [f64; 3]) -> M4 {
        let mix = |a: f64, b: f64| a + (b - a) * t;
        // (The world's upright is its third axis.)
        let upright = [0, 1, 2].map(|i| mix(earlier.to_world[i][2], self.to_world[i][2]));
        crate::latecam::turn(lead, upright, around, &self.to_clip, &self.from_clip)
    }

    /// From the clip space of that camera, so turned on, to this one's.
    fn end_of(&self, earlier: &View, t: f64, lead: [f64; 2], around: [f64; 3]) -> Option<M4> {
        let end = crate::mvfg::to_its_end(&single(&earlier.clip_to_clip_of(self)), t)?;
        Some(mul(&crate::mvfg::inverse(&self.led(earlier, t, lead, around))?, &end))
    }

    fn eye(&self) -> crate::seen::Eye {
        crate::seen::Eye { to_world: self.to_world, from_world: self.from_world, to_clip: self.to_clip, from_clip: self.from_clip }
    }

    /// By what angle it looks another way than `earlier`, radians.
    fn turned_from(&self, earlier: &View) -> f64 {
        (0..3).map(|k| self.to_world[2][k] * earlier.to_world[2][k]).sum::<f64>().clamp(-1.0, 1.0).acos()
    }

    /// How the camera went since `earlier`, for [`crate::fsrfg::Frame::way`]: its right and its up axis (as far as the
    /// picture's edge is off at a distance of one) and its way since then, each along the way it looked then.
    fn way_from(&self, earlier: &View) -> [f32; 3] {
        let ahead = |v: [f64; 3]| -(0..3).map(|k| v[k] * earlier.to_world[2][k]).sum::<f64>();
        let axis = |i: usize| [0, 1, 2].map(|k| self.to_world[i][k] / self.to_clip[i][i]);
        let moved = [0, 1, 2].map(|k| self.to_world[3][k] - earlier.to_world[3][k]);
        [axis(0), axis(1), moved].map(|v| ahead(v) as f32)
    }

    /// The camera in the world: its right, up and forward axes and its
    /// position.
    fn axes(&self) -> [[f32; 3]; 4] {
        let row = |i: usize, sign: f64| [0, 1, 2].map(|j| (self.to_world[i][j] * sign) as f32);
        [row(0, 1.0), row(1, 1.0), row(2, -1.0), row(3, 1.0)]
    }
}

/// A list of ours and its allocator, and our fence's value behind its
/// last run.
struct OwnList {
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    sent: u64,
}

/// The pictures of ours a frame goes through: the title's own, kept until
/// it is shown, and the generated ones; and our copies of the planes the
/// title lays over its picture, each with the format it is read in.
struct Pictures {
    kept: ID3D12Resource,
    generated: Vec<ID3D12Resource>,
    over: Vec<(ID3D12Resource, DXGI_FORMAT)>,
    made_for: (u32, u32, i32),
    /// Width, height and format of each of the title's planes over it, and the size ours has.
    over_for: Vec<((u64, u32, i32), [u32; 2])>,
    /// How deep each generated one is, for pictures between them ([`crate::betweens`]); none where there was no memory.
    depths: Vec<ID3D12Resource>,
    /// Whether they were asked for.
    deep: bool,
}

/// What a generator's feature is made for: one is made again when any of
/// it changes.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Made {
    generator: Generator,
    /// The pictures' width, height and format.
    picture: (u32, u32, i32),
    render: [u32; 2],
    /// FSR's creation flags ([`crate::fsrfg::flags`]); 0 for DLSS.
    flags: u32,
    /// FSR's for pictures of any moment ([`crate::fsrfg::any_moment`]).
    any_moment: bool,
}

/// A generator's feature: NGX's, or AMD's context.
struct Feature {
    of: Of,
    made_for: Made,
}

enum Of {
    Ngx(NgxFeature),
    Fsr(crate::fsrfg::Context),
    Mvfg(crate::mvfg::Context),
}

/// NGX's feature and the map it is evaluated with, and whose NGX made it.
struct NgxFeature {
    ngx: &'static crate::dlss::Ngx,
    name: &'static str,
    handle: usize,
    params: usize,
}

impl Drop for NgxFeature {
    fn drop(&mut self) {
        let ngx = self.ngx;
        let _held = crate::dlss::lock();
        // SAFETY: a handle and a map from the core; every list of ours that
        // evaluated the feature has run ([`Presenting::retire`], or waited
        // for when frame generation goes off: [`switch`]).
        unsafe {
            let result = (ngx.release)(self.handle as *mut c_void);
            if !succeeded(result) {
                tracing::warn!(result = format_args!("{result:#x}"), "{} frame generation: the feature could not be released", self.name);
            }
            (ngx.destroy)(self.params as *mut Params);
        }
    }
}

/// Our lists on one queue.
struct Lane {
    fence: ID3D12Fence,
    /// The value signalled behind the last of them.
    sent: u64,
    lists: Vec<OwnList>,
    /// Things they name, each until the fence passes its value.
    retiring: Vec<(u64, Box<dyn std::any::Any + Send>)>,
    /// The value a wait gave up on ([`fgdrain::wait`]).
    gave_up: Option<u64>,
}

/// A frame's pictures, and the value given back once the presents' queue has read
/// them for the last time ([`PresentQueue::give_back`]; 0: not shown from it).
struct Set {
    pictures: Arc<Pictures>,
    free_at: u64,
}

fn three() -> Vec<Option<Set>> {
    vec![None, None, None]
}

/// What a frame that waits in the line is shown from.
#[derive(Clone)]
struct Source {
    pictures: Arc<Pictures>,
    free_at: u64,
    /// The moments of the frame's pictures, at a rate ([`crate::fgrate`]).
    phases: Option<Phases>,
    /// Where their cameras look, for pictures between them ([`crate::betweens`]).
    views: Option<Arc<betweens::Views>>,
}

/// The picture shown last, kept for those between it and the next ([`crate::betweens`]).
struct Stay {
    due: Due<Source>,
    /// Which of its frame's.
    k: usize,
    stands: betweens::Stands,
}

/// Everything the presenting side has, under one lock: the thread that
/// presents the title's frames and [`pacer`] take turns.
struct Presenting {
    swap_chain: IDXGISwapChain3,
    /// The size and format of the swap chain's buffers.
    window: ([u32; 2], DXGI_FORMAT),
    /// The lists on the graphics queue: those that generate, and with no queue
    /// for the presents the pictures' too.
    makes: Lane,
    /// The lists on that queue, if there is one.
    shows: Option<Lane>,
    /// The pictures of the last frame and, with a queue for the presents, of the
    /// ones before ([`Presenting::pictures_for`]).
    sets: Vec<Option<Set>>,
    /// There was no memory for the third, or for one more ([`Presenting::one_more`]).
    no_third: bool,
    no_fourth: bool,
    /// Which of them is the last frame's.
    at: usize,
    clock: Option<Clock>,
    feature: Option<Arc<Feature>>,
    /// What a feature that could not be made was asked for: not asked again.
    refused: Option<Made>,
    /// The frames whose pictures are still to show.
    line: fgpace::Line<Source>,
    /// The title's last present.
    last: Option<Instant>,
    /// The last frame's camera, if the frame before this one was generated to.
    earlier: Option<View>,
    /// The next evaluation starts anew: the frame before it was not given
    /// to the feature.
    anew: bool,
    /// The time between the title's last two presents.
    step: Duration,
    failures: u32,
    /// Where the next picture falls, at a rate ([`crate::fgrate`]).
    steps: Steps,
    /// The mouse against the title's camera, for MVFG's pictures.
    late: crate::latecam::Follow,
    /// The title's frames kept for what its pictures lack once they are turned on.
    seen: crate::seen::Memory,
    /// MVFG makes no pictures in a view through a scope.
    scope: crate::fgscope::Hold,
    /// The player's car's marks for FSR frame generation ([`crate::fgcar`]).
    car: Option<crate::fgcar::mask::Mask>,
    /// The pictures FSR is given in a scene with the title's bars ([`crate::fgbars`]).
    filled: crate::fgbars::Filled,
    /// FSR's vectors in a flick of the camera.
    turn: Option<crate::fgcar::turn::Turn>,
    /// The frame before, for the picture's edges in a fast drive.
    edge: Option<crate::fgcar::edge::Edge>,
    /// How the pictures given to [`Presenting::show`] now are sent.
    how: How,
    stay: Option<Stay>,
    beat: betweens::Beat,
    /// When the last of MVFG's pictures shown was due, and where it looks.
    looked: Option<(Instant, [f64; 2])>,
    /// Where the one that stays may have to be shown again without a beat.
    gap: Option<betweens::Gap>,
}

// SAFETY: host objects that are free-threaded (a swap chain, a fence, lists
// used by whoever holds the lock) and plain values.
unsafe impl Send for Presenting {}
// SAFETY: two integers that name NGX objects, used under `crate::dlss::lock`.
unsafe impl Send for NgxFeature {}
// SAFETY: as above.
unsafe impl Sync for NgxFeature {}

static PRESENTING: Mutex<Option<Presenting>> = Mutex::new(None);

/// Frame generation went off while lists of ours had not run: the presenting side
/// is still in [`PRESENTING`], with all they name ([`release_parked`]).
static PARKED: AtomicBool = AtomicBool::new(false);

/// Of the frames whose pictures were timed from the first one made: how long
/// after the title's present that was (on the graphics queue the most waited for,
/// if less), their count, and how many had it later than that.
static MADE_US: AtomicU64 = AtomicU64::new(0);
static MADE: AtomicU64 = AtomicU64::new(0);
/// Generated frames given to AMD's swap chain, which presents them itself.
static PROXIED: AtomicU64 = AtomicU64::new(0);
static MADE_LATER: AtomicU64 = AtomicU64::new(0);
/// The title's own pictures shown at their time: their count, and how long after it
/// we sent them, summed and the longest.
static OWN: AtomicU64 = AtomicU64::new(0);
static OWN_AFTER_US: AtomicU64 = AtomicU64::new(0);
static OWN_AFTER_MOST_US: AtomicU64 = AtomicU64::new(0);
/// First generated pictures held, though made, for their distance from the one before.
static SPACED: AtomicU64 = AtomicU64::new(0);
/// Pictures put among the title's lists ([`show_in_place`]).
static PLACED: AtomicU64 = AtomicU64::new(0);
/// Their Present calls: summed, the longest, and how many.
static PLACED_CALLED_US: AtomicU64 = AtomicU64::new(0);
static PLACED_CALLED_MOST_US: AtomicU64 = AtomicU64::new(0);
static PLACED_CALLS: AtomicU64 = AtomicU64::new(0);
/// The times a picture's place came up while another thread held the pictures.
static PLACE_BUSY: AtomicU64 = AtomicU64::new(0);

/// Told when [`Presenting::line`] gains a frame.
static WAITING: Condvar = Condvar::new();

/// The swap chain's Present calls: summed, and the longest.
static CALLED_US: AtomicU64 = AtomicU64::new(0);
static CALLED_MOST_US: AtomicU64 = AtomicU64::new(0);
/// The times the graphics queue was told to wait for a picture to be shown (with
/// the card far behind that is over when it comes to it).
static HELD_BACK: AtomicU64 = AtomicU64::new(0);
/// How many sets of pictures there are now, for the log.
static SETS: AtomicU64 = AtomicU64::new(0);

impl Lane {
    fn new(fence: ID3D12Fence) -> Lane {
        Lane { fence, sent: 0, lists: Vec::new(), retiring: Vec::new(), gave_up: None }
    }

    /// Records with `record` into a list of ours whose last run has
    /// finished (a new one if none has), and runs it: on the graphics queue, or
    /// on the presents' (`to`) once the value given of another queue's fence is
    /// reached; our fence is signalled behind it. False if there was no list or
    /// it did not run.
    fn run(
        &mut self,
        host: &Host,
        to: Option<(&PresentQueue, (&ID3D12Fence, u64))>,
        record: impl FnOnce(&ID3D12GraphicsCommandList),
    ) -> bool {
        // SAFETY: our fence.
        let finished = unsafe { self.fence.GetCompletedValue() };
        if fgdrain::removed(finished) {
            // No list's memory can be used again, and AMD's and NVIDIA's code is not
            // called with a device that is gone.
            return false;
        }
        release_finished(&mut self.retiring, finished);
        let index = match self.lists.iter().position(|l| l.sent <= finished) {
            Some(i) => i,
            None => {
                // SAFETY: plain object creation.
                let made = unsafe {
                    (|| -> windows::core::Result<OwnList> {
                        let allocator: ID3D12CommandAllocator = host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
                        let list: ID3D12GraphicsCommandList =
                            host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
                        list.Close()?;
                        Ok(OwnList { allocator, list, sent: 0 })
                    })()
                };
                match made {
                    Ok(list) => {
                        self.lists.push(list);
                        self.lists.len() - 1
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "frame generation: no host list");
                        return false;
                    }
                }
            }
        };
        let own = &mut self.lists[index];
        // SAFETY: the list's last run has finished; `record` records into
        // an open list; the list is closed before it runs.
        let ran = unsafe {
            (|| -> windows::core::Result<u64> {
                own.allocator.Reset()?;
                own.list.Reset(&own.allocator, None)?;
                // (On the title's queue; the lists of the presents' own queue are not in that order.)
                if to.is_none() {
                    crate::cardmarks::layer(&own.list, false, "layer: frame generation");
                }
                record(&own.list);
                crate::cardmarks::layer_close(&own.list);
                own.list.Close()?;
                match to {
                    Some((queue, after)) => queue.run(&own.list, after),
                    None => host.run_own(&own.list, &self.fence, self.sent + 1).map(|()| self.sent + 1),
                }
            })()
        };
        match ran {
            Ok(sent) => {
                self.sent = sent;
                own.sent = sent;
                true
            }
            Err(e) => {
                tracing::warn!(error = %e, "frame generation: a list of ours did not run");
                false
            }
        }
    }

    /// Every list has run ([`Lane::wait`]): what they named goes, and each forgets what it recorded. The lists,
    /// their memory and the fence stay.
    fn empty(&mut self) {
        self.retiring.clear();
        self.lists.retain(|own| {
            // SAFETY: a closed list of ours that the card is done with.
            let emptied = unsafe {
                own.allocator.Reset().and_then(|()| own.list.Reset(&own.allocator, None)).and_then(|()| own.list.Close())
            };
            emptied.is_ok()
        });
    }

    /// Keeps `thing` until the list of ours run last has finished.
    fn retire(&mut self, thing: Box<dyn std::any::Any + Send>) {
        self.retiring.push((self.sent, thing));
    }

    /// Waits until every list of ours has run, for `most` at the longest. Only
    /// [`Drained::Reached`] lets go what they name.
    fn wait(&mut self, most: Duration) -> Drained {
        let start = Instant::now();
        let fence = &self.fence;
        fgdrain::wait(
            self.sent,
            &mut self.gave_up,
            // SAFETY: our fence.
            || unsafe { fence.GetCompletedValue() },
            || {
                let more = start.elapsed() < most;
                // (Not before the first read.)
                if more && start.elapsed() > Duration::from_micros(50) {
                    std::thread::sleep(Duration::from_micros(200));
                }
                more
            },
        )
    }
}

impl Presenting {
    fn new(host: &Host, swap_chain: &IDXGISwapChain3, window: ([u32; 2], DXGI_FORMAT)) -> Option<Presenting> {
        // What it had before it went off, if it was on ([`SHELF`]).
        let (makes, shows, clock) = {
            let mut shelf = held(&SHELF);
            (shelf.makes.take(), shelf.shows.take(), shelf.clock.take())
        };
        let makes = match makes {
            Some(makes) => makes,
            // SAFETY: plain object creation.
            None => Lane::new(unsafe { host.device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE) }.ok()?),
        };
        Some(Presenting {
            swap_chain: swap_chain.clone(),
            window,
            makes,
            shows,
            sets: three(),
            no_third: false,
            no_fourth: false,
            at: 0,
            clock: clock.or_else(|| Clock::new(&host.device, host.graphics_queue())),
            feature: None,
            refused: None,
            line: fgpace::Line::new(),
            last: None,
            earlier: None,
            anew: true,
            step: Duration::from_micros(33_333),
            failures: 0,
            steps: Steps::new(),
            late: Default::default(),
            seen: Default::default(),
            scope: Default::default(),
            car: None,
            filled: Default::default(),
            turn: None,
            edge: None,
            how: How::Clock,
            stay: None,
            beat: Default::default(),
            looked: None,
            gap: None,
        })
    }

    /// The last frame's pictures, to be shown; the last of them is the title's own,
    /// and [`Presenting::show`] gives them back behind it. Whatever becomes of the
    /// frame, they are given back: the graphics queue may wait for it.
    fn source(&mut self) -> Option<Source> {
        let set = self.sets[self.at].as_mut()?;
        set.free_at = presentqueue::own().map_or(0, PresentQueue::take);
        Some(Source { pictures: set.pictures.clone(), free_at: set.free_at, phases: None, views: None })
    }

    /// Whether the pictures that wait are paced by the card, past the title's next
    /// present too: with a queue for them.
    fn by_card(&self) -> bool {
        fgpace::from_made() && presentqueue::own().is_some()
    }

    /// Shows one of our pictures, and gives the frame's back behind its last. How long
    /// its Present call took.
    fn show(&mut self, host: &Host, due: &Due<Source>) -> Duration {
        self.leave();
        let by = self.with_the_hand(host, due);
        let turn = by.and_then(|(k, by)| self.turned(due, k, by));
        let turned = turn.is_some();
        let took = self.put(host, due, turn);
        // (It stays where it may have to be shown again: its textures are not given back until the next is there.)
        let (at, before) = (self.line.timed.unwrap_or_else(Instant::now), self.looked.take());
        if betweens::wanted()
            && let Some(k) = self.turns(host, due)
            && let Some(look) = due.of.views.as_ref().and_then(|v| v.looks.get(k)).copied()
        {
            self.looked = Some((at, look));
            if let (Some((then, was)), Some(step)) = (before, self.apart())
                && let long = at.saturating_duration_since(then)
                && long > step / 3
                && long < 4 * step
            {
                let part = step.as_secs_f64() / long.as_secs_f64();
                let by = by.filter(|_| turned).map_or([0.0; 2], |by| by.1);
                self.gap = Some(betweens::Gap { at, by, went: [0, 1].map(|i| (look[i] - was[i]) * part), step, again: 0 });
                self.stay = Some(Stay { due: due.clone(), k, stands: betweens::Stands { look, at, shown: Some(by) } });
                return took;
            }
        }
        if due.last
            && let Some(own) = presentqueue::own()
        {
            own.give_back(due.of.free_at);
        }
        took
    }

    /// How the picture is turned on to where the mouse has the camera now ([`crate::smallturns`]).
    fn with_the_hand(&self, host: &Host, due: &Due<Source>) -> Option<(usize, [f64; 2])> {
        let part = crate::smallturns::part();
        if part <= 0.0 {
            return self.in_time(host, due);
        }
        let k = self.turns(host, due)?;
        let by = Self::hand(due, k)?.map(|v| v * part);
        if by[0].hypot(by[1]) < 1e-4 {
            return None;
        }
        Some((k, by))
    }

    /// How a picture that is shown late, as the card or the call before held it, is turned on: to where the camera is by now
    /// on its way to the next one. Else a turn stands and then leaps. (Also where the card has no room for pictures between.)
    fn in_time(&self, host: &Host, due: &Due<Source>) -> Option<(usize, [f64; 2])> {
        if !betweens::wanted() {
            return None;
        }
        let (at, now) = (self.line.timed?, Instant::now());
        if now.saturating_duration_since(at) < betweens::LATE {
            return None;
        }
        let k = self.turns(host, due)?;
        let views = due.of.views.as_ref()?;
        let coming = self.line.coming().and_then(|(at, k, of)| Some((at, *of.views.as_ref()?.looks.get(k)?)));
        let by = betweens::Stands { look: *views.looks.get(k)?, at, shown: None }.late(now, coming)?;
        betweens::IN_TIME.fetch_add(1, Relaxed);
        betweens::say(self.line.interval());
        Some((k, by))
    }

    /// Picture `k` of its frame turned on by `by`, for [`Presenting::put`].
    fn turned(&self, due: &Due<Source>, k: usize, by: [f64; 2]) -> Option<(ID3D12Resource, betweens::Turned)> {
        Some((due.of.pictures.depths[k].clone(), due.of.views.as_ref()?.turn(k, by, self.window.0)?))
    }

    /// The time between two of MVFG's pictures, by what is asked of it.
    fn apart(&self) -> Option<Duration> {
        Some(match rate_of(Generator::Mvfg)? {
            Rate::Target(n) => Duration::from_secs_f64(1.0 / f64::from(n.max(1))),
            Rate::Tenths(n) => self.line.interval().mul_f64(10.0 / f64::from(n.max(1))),
        })
    }

    /// Shows the picture that stays once more, where the next one is not there in time and the camera turns
    /// ([`betweens::Gap`]): how long until it is to be looked at again.
    fn over_a_gap(&mut self, host: &Host) -> Option<Duration> {
        let (gap, stay) = (self.gap?, self.stay.as_ref()?);
        let hand = stay.due.of.views.as_ref()?.lacks.get(stay.k)?.now();
        let coming = self.line.coming().map(|(at, ..)| at);
        match gap.next(Instant::now(), hand, coming) {
            betweens::Do::Wait(time) => Some(time),
            betweens::Do::Rest => {
                self.gap = None;
                None
            }
            betweens::Do::Show(by) => {
                let (due, k) = (Due { last: false, ..stay.due.clone() }, stay.k);
                let turn = self.turned(&due, k, by);
                if turn.is_none() {
                    self.gap = None;
                    return None;
                }
                self.put(host, &due, turn);
                betweens::OVER_GAPS.fetch_add(1, Relaxed);
                betweens::say(self.line.interval());
                self.gap = Some(betweens::Gap { by, again: gap.again + 1, ..gap });
                Some(Duration::from_micros(300))
            }
        }
    }

    /// By how much picture `k` is to be turned on for that.
    fn hand(due: &Due<Source>, k: usize) -> Option<[f64; 2]> {
        let all = due.of.views.as_ref()?.lacks.get(k)?.now();
        let far = all[0].hypot(all[1]);
        let share = crate::smallturns::share(far);
        crate::smallturns::turned(share * far, far);
        Some(all.map(|v| v * share))
    }

    /// The title's own picture of its last frame now, with nothing before it.
    fn show_kept(&mut self, host: &Host) {
        let made_at = self.makes.sent;
        if let Some(of) = self.source() {
            self.show(host, &Due { shown: Shown::Kept, made_at, last: true, of });
        }
    }

    /// The title's own picture of its last frame with nothing before it, behind those
    /// that wait, and not right behind the last one shown ([`fgpace::Line::push_alone`]).
    fn queue_kept(&mut self, host: &Host, now: Instant, each: u32) {
        let made_at = self.makes.sent;
        if let Some(of) = self.source() {
            self.line.push_alone(made_at, now, each, of);
            self.show_due(host);
        }
    }

    /// The picture that stayed for those between goes: its frame's are given back, if it was the last.
    fn leave(&mut self) {
        self.gap = None;
        if let Some(stay) = self.stay.take()
            && stay.due.last
            && let Some(own) = presentqueue::own()
        {
            own.give_back(stay.due.of.free_at);
        }
    }

    /// The time between two beats, where the pictures go on one ([`crate::betweens`]): not where MVFG's come as often.
    fn beats(&self) -> Option<Duration> {
        if !betweens::wanted() || betweens::rests() || !self.line.evenly {
            return None;
        }
        let hz = crate::screenrate::hz();
        // (By what is asked of MVFG, not what it reaches: that goes up and down.)
        let shown = match rate_of(Generator::Mvfg)? {
            Rate::Target(n) => f64::from(n),
            Rate::Tenths(n) => f64::from(n) / 10.0 / self.line.interval().as_secs_f64(),
        };
        betweens::step(hz).filter(|step| step.as_secs_f64() * shown < betweens::WORTH_IT)
    }

    /// Whether `due` can be turned on.
    fn turns(&self, host: &Host, due: &Due<Source>) -> Option<usize> {
        let Shown::Generated(k) = due.shown else { return None };
        let of = &due.of;
        let made = of.pictures.made_for;
        let fits = [made.0, made.1] == self.window.0 && !crate::planes::exposure_active() && crate::planes::aspect_viewport(self.window.0).is_none();
        (fits && of.views.as_ref().is_some_and(|v| k < v.looks.len()) && k < of.pictures.depths.len() && betweens::ready(&host.device, self.window.1)).then_some(k)
    }

    /// Shows what is due on the beat; how long nothing more is.
    fn show_on_beat(&mut self, host: &Host, step: Duration) -> Option<Duration> {
        /// Between two calls, for the title's present to get in.
        const ROOM: Duration = Duration::from_micros(300);
        betweens::say(step);
        let mut left = loop {
            // SAFETY: our fence. (All reached on a removed device: nothing is shown then.)
            let done = unsafe { self.makes.fence.GetCompletedValue() };
            let now = Instant::now();
            let next = self.line.next(now, self.by_card(), |value| done >= value);
            self.tally();
            let due = match next {
                Next::Show(due) => due,
                Next::In(time) => break Some(time),
                Next::Idle => break None,
            };
            let Some(k) = self.turns(host, &due) else {
                self.show(host, &due);
                continue;
            };
            if self.stay.as_ref().is_some_and(|stay| stay.stands.shown.is_none()) {
                DROPPED[OVERDUE].fetch_add(1, Relaxed);
            }
            self.leave();
            let look = due.of.views.as_ref().map_or([0.0; 2], |v| v.looks[k]);
            let at = self.line.timed.unwrap_or(now);
            self.stay = Some(Stay { due, k, stands: betweens::Stands { look, at, shown: None } });
        };
        let Some(stay) = &self.stay else { return left };
        let coming = self.line.coming().and_then(|(at, k, of)| Some((at, *of.views.as_ref()?.looks.get(k)?)));
        // SAFETY: our fence.
        let busy = self.shows.as_ref().is_some_and(|shows| unsafe { shows.fence.GetCompletedValue() } < shows.sent);
        let mut stands = stay.stands;
        let part = crate::smallturns::part();
        let hand = if part > 0.0 { Self::hand(&stay.due, stay.k).map(|by| (part, by)) } else { None };
        let wait = match self.beat.next(Instant::now(), step, stands, coming, busy, betweens::room(), hand) {
            betweens::Do::Show(by) => {
                let turn = (by != [0.0; 2]).then(|| stay.due.of.views.as_ref()?.turn(stay.k, by, self.window.0)).flatten();
                let own = stands.shown.replace(by).is_none();
                let due = Due { last: false, ..stay.due.clone() };
                let turn = turn.map(|turn| (due.of.pictures.depths[stay.k].clone(), turn));
                let turned = turn.is_some();
                let took = self.put(host, &due, turn);
                if own {
                    betweens::TURNED.fetch_add(turned.into(), Relaxed);
                } else {
                    betweens::BETWEEN.fetch_add(1, Relaxed);
                    betweens::CALLED_US.fetch_add(took.as_micros() as u64, Relaxed);
                }
                if let Some(stay) = &mut self.stay {
                    stay.stands = stands;
                }
                Some(ROOM)
            }
            betweens::Do::Wait(time) => {
                betweens::BUSY.fetch_add((busy && time == step).into(), Relaxed);
                Some(time.max(ROOM))
            }
            betweens::Do::Rest => None,
        };
        left = left.map(|left| left.max(ROOM));
        match (left, wait) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Puts one of our pictures into the swap chain's buffer on a list of ours,
    /// with the planes over it, then presents it: how long that call took. `turn`: how deep it is, and how it is turned on.
    fn put(&mut self, host: &Host, &Due { shown, made_at, of: Source { ref pictures, phases, .. }, .. }: &Due<Source>, turn: Option<(ID3D12Resource, betweens::Turned)>) -> Duration {
        let source = match shown {
            Shown::Kept => &pictures.kept,
            Shown::Generated(i) => &pictures.generated[i],
        };
        // SAFETY: our swap chain.
        let back = unsafe {
            let index = self.swap_chain.GetCurrentBackBufferIndex();
            self.swap_chain.GetBuffer::<ID3D12Resource>(index).inspect_err(|e| crate::host::shown_lost("GetBuffer", e.code()))
        };
        let Ok(back) = back else { return Duration::ZERO };
        let (size, format) = self.window;
        // Copied where it has the window's size, drawn stretched where not.
        let whole = turn.is_none()
            && [pictures.made_for.0, pictures.made_for.1] == size
            && !crate::planes::exposure_active()
            && crate::planes::aspect_viewport(size).is_none();
        // The layer's panel over the picture, if one shows: its buffer.
        let mut panel = None;
        let own = presentqueue::own();
        if let Some(own) = own {
            self.shows.get_or_insert_with(|| Lane::new(own.fence.clone()));
        }
        let mut clock = self.clock.take();
        let mut stamp = None;
        let Presenting { makes, shows, .. } = self;
        // On the presents' queue behind the list that made the picture.
        let made = (makes.fence.clone(), made_at);
        // (At a rate the frame is timed from its generation: no picture of it is the first.)
        let first = shown == Shown::Generated(0) && phases.is_none();
        // (None is asked for the title's own of a frame with none generated: it is no
        // frame the clock knows a first picture of.)
        let place = (own.is_none() && !first).then(|| fgplace::Sent {
            nth: match (phases, shown) {
                (Some(phases), _) => phases.part_of(shown),
                (None, Shown::Generated(i)) => i as u32,
                (None, Shown::Kept) => pictures.generated.len() as u32,
            },
            lists: MARK.sent(),
            // SAFETY: our fence.
            idle: host.graphics_idle() && unsafe { makes.fence.GetCompletedValue() } >= makes.sent,
        });
        let way = if first {
            Way { how: How::First, lists: 0, missed: None }
        } else {
            Way { how: self.how, lists: MARK.sent(), missed: MARK.place().filter(|_| self.how != How::Placed) }
        };
        let (lane, to) = match (shows, own) {
            (Some(shows), Some(own)) => (shows, Some((own, (&made.0, made.1)))),
            _ => (makes, None),
        };
        let ran = lane.run(host, to, |list| {
            stamp = clock.as_mut().and_then(|clock| clock.start(list));
            let mut state = D3D12_RESOURCE_STATE_PRESENT;
            let to = |state: &mut D3D12_RESOURCE_STATES, next: D3D12_RESOURCE_STATES| {
                if *state != next {
                    // SAFETY: an open list of ours and the swap chain's
                    // current buffer, in the state the list left it in.
                    unsafe { list.ResourceBarrier(&[transition(&back, *state, next)]) };
                    *state = next;
                }
            };
            // SAFETY: an open list of ours, the swap chain's current buffer
            // and textures of ours in their states of rest.
            unsafe {
                if whole {
                    to(&mut state, D3D12_RESOURCE_STATE_COPY_DEST);
                    list.CopyResource(&back, source);
                }
                // Under AMD's swap chain the planes over the picture (the
                // interface) are drawn by its present callback over every
                // picture it shows (`crate::fsrfg::set_interface`), so they
                // go through no generation: here only the picture.
                let amd_ui = crate::fsrfg::proxy() && running() == Some(Generator::Fsr);
                if amd_ui {
                    crate::fsrfg::set_interface(Some(crate::fsrfg::UiPlanes {
                        planes: pictures.over.clone(),
                        size,
                        format,
                    }));
                }
                if !whole || (!amd_ui && !pictures.over.is_empty()) {
                    to(&mut state, D3D12_RESOURCE_STATE_RENDER_TARGET);
                    let viewed = crate::mvfg::read_format(DXGI_FORMAT(pictures.made_for.2));
                    let turned = turn.as_ref().is_some_and(|(depths, turn)| betweens::record(host, list, (&back, format), (source, viewed), depths, turn));
                    if !whole && !turned {
                        crate::planes::record(host, list, &back, size, format, source, DXGI_FORMAT(pictures.made_for.2), false);
                    }
                    if !amd_ui {
                        for (plane, viewed) in &pictures.over {
                            crate::planes::record(host, list, &back, size, format, plane, *viewed, true);
                        }
                    }
                }
                if crate::overlay::wanted(size[0], size[1], format.0) {
                    to(&mut state, D3D12_RESOURCE_STATE_COPY_DEST);
                    panel = crate::overlay::record(host, list, &back, format, size[0], size[1]);
                }
                to(&mut state, D3D12_RESOURCE_STATE_PRESENT);
            }
            if let Some(clock) = &clock {
                clock.end(list, stamp);
            }
        });
        if let Some(panel) = panel {
            // Until that list has run (or at once, if it did not).
            lane.retire(Box::new(panel));
        }
        if ran {
            // (They may have been made again for another size or count meanwhile.)
            lane.retire(Box::new((pictures.clone(), turn)));
            if let Some(clock) = &mut clock {
                clock.sent_of(stamp, What::Shown { first }, &lane.fence, lane.sent, made_at, place, Some(way));
            }
        }
        self.clock = clock;
        let took = if ran { self.present() } else { Duration::ZERO };
        if first {
            MARK.begin();
        }
        took
    }

    /// Presents the buffer: how long the call took.
    fn present(&mut self) -> Duration {
        let _zone = larp_tracy::zone!("frame generation: swap chain Present");
        let _noted = crate::stall::doing(crate::stall::Doing::Present, 0);
        let apart = crate::pipeline::live::present_turn();
        let called = Instant::now();
        // SAFETY: our swap chain, whose current buffer a list on its queue writes.
        let result = unsafe { self.swap_chain.Present(0, crate::host::present_flags()) };
        drop(apart);
        crate::host::presented(result);
        let took = called.elapsed();
        if presentqueue::own().is_some() {
            betweens::called(took);
        }
        let us = took.as_micros() as u64;
        CALLED_US.fetch_add(us, Relaxed);
        CALLED_MOST_US.fetch_max(us, Relaxed);
        PRESENTED.fetch_add(1, Relaxed);
        if let Some(clock) = &mut self.clock {
            shown_pacing(clock);
            close_pairs(clock);
        }
        took
    }

    /// The oldest frame that waits is shown out: its generated pictures are let go
    /// and the title's own is shown now. False: none waits.
    fn show_out(&mut self, host: &Host) -> bool {
        self.leave();
        let Some(due) = self.line.out(Instant::now()) else { return false };
        self.how = How::Present;
        self.show(host, &due);
        self.how = How::Clock;
        self.tally();
        true
    }

    /// Shows out all that wait.
    fn catch_up(&mut self, host: &Host) {
        while self.show_out(host) {}
        self.line.broken();
        MARK.set(None);
    }

    /// What the line has to say goes into the counts.
    fn tally(&mut self) {
        let told = std::mem::take(&mut self.line.told);
        MADE.fetch_add(told.made, Relaxed);
        MADE_US.fetch_add(told.made_after.as_micros() as u64, Relaxed);
        MADE_LATER.fetch_add(told.made_later, Relaxed);
        LATE.fetch_add(told.late, Relaxed);
        OWN.fetch_add(told.own, Relaxed);
        OWN_AFTER_US.fetch_add(told.own_after.as_micros() as u64, Relaxed);
        OWN_AFTER_MOST_US.fetch_max(told.own_after_most.as_micros() as u64, Relaxed);
        SPACED.fetch_add(told.spaced, Relaxed);
        PLACED.fetch_add(told.placed, Relaxed);
        DROPPED[OVERDUE].fetch_add(told.overdue, Relaxed);
        DROPPED[OVERTAKEN].fetch_add(told.overtaken, Relaxed);
    }

    /// The next picture that waits is to be put among the title's lists, where one
    /// queue has both and its place is known.
    fn mark_place(&mut self) {
        let waits = self.line.waits().filter(|_| {
            fgplace::on() && presentqueue::own().is_none() && !held(&fgplace::CALLS).rest(Instant::now())
        });
        let place = waits.zip(self.clock.as_mut()).and_then(|((nth, share), clock)| clock.places().lists_for(nth, share));
        self.line.has_place = place.is_some();
        MARK.set(place);
    }

    /// Shows what is due; how long nothing more is (`None`: until a frame comes).
    fn show_due(&mut self, host: &Host) -> Option<Duration> {
        let time = match self.beats() {
            Some(step) => self.show_on_beat(host, step),
            None => self.show_all_due(host),
        };
        self.mark_place();
        time
    }

    fn show_all_due(&mut self, host: &Host) -> Option<Duration> {
        loop {
            // SAFETY: our fence. (All reached on a removed device: nothing is shown then.)
            let done = unsafe { self.makes.fence.GetCompletedValue() };
            let next = self.line.next(Instant::now(), self.by_card(), |value| done >= value);
            self.tally();
            match next {
                Next::Show(due) => {
                    self.show(host, &due);
                }
                Next::In(time) => return Some(self.over_a_gap(host).map_or(time, |gap| gap.min(time))),
                Next::Idle => return self.over_a_gap(host),
            }
        }
    }

    /// Waits until every list of ours has run, for `most` at the longest. Only
    /// [`Drained::Reached`] lets go what they name.
    fn wait(&mut self, most: Duration) -> Drained {
        let start = Instant::now();
        let mut ended = self.makes.wait(most);
        if let Some(shows) = &mut self.shows
            && ended == Drained::Reached
        {
            ended = shows.wait(most.saturating_sub(start.elapsed()));
        }
        if ended != Drained::Reached {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::warn!(
                    ?ended,
                    "frame generation: the card has not run our lists yet; what they use is kept until it has (said once)"
                );
            }
        }
        ended
    }

    /// Our pictures for a frame of this size and format, with `count`
    /// generated ones, and our copies for the planes `over` it.
    ///
    /// With a queue for the presents they are there twice and taken in turn: the
    /// last frame's own picture is shown while the card is at this one. Those of
    /// the frame before the last have been shown by the time the card comes to this
    /// one's list, though with the card far behind not all may be sent now: the
    /// graphics queue is told to wait for them there ([`HELD_BACK`]). Twice is
    /// enough so, however many frames wait.
    ///
    /// Not where they are shown at even steps, some milliseconds later ([`fgpace::Line::evenly`]): the graphics queue then
    /// had to wait at two frames of three, and with it, on an RX 5700 XT, Present stood for 200 ms every few seconds. There
    /// they are there three times, as far as the card's memory allows.
    fn pictures_for(&mut self, size: [u32; 2], format: DXGI_FORMAT, count: usize, over: &[Over]) -> Option<Arc<Pictures>> {
        let key = (size[0], size[1], format.0);
        // A plane larger than it is shown is kept at that size: scaled once, not at every picture.
        let shown = crate::picturesize::shown_at(self.window.0);
        let kept_at = |(w, h, _): (u64, u32, i32)| {
            let own = [w as u32, h];
            shown.filter(|s| s[0] < own[0] && s[1] < own[1]).unwrap_or(own)
        };
        let (over_descs, over_for): (Vec<_>, Vec<_>) = over
            .iter()
            .map(|plane| {
                let (desc, of) = describe(&plane.0.texture);
                (desc, (of, kept_at(of)))
            })
            .unzip();
        if let Some(own) = presentqueue::own() {
            let sets = if crate::latecam::wanted() && !self.no_third && running() == Some(Generator::Mvfg) { 3 } else { 2 };
            if sets == 2 {
                self.sets.truncate(2);
            } else if self.sets.len() < 3 {
                self.sets.push(None);
            }
            self.at = (self.at + 1) % self.sets.len();
            self.one_more(own);
            SETS.store(self.sets.len() as u64, Relaxed);
            if let Some(set) = &self.sets[self.at]
                && own.graphics_after_given_back(set.free_at).ok()?
            {
                HELD_BACK.fetch_add(1, Relaxed);
            }
        }
        let deep = (betweens::wanted() || crate::smallturns::wanted()) && running() == Some(Generator::Mvfg);
        if let Some(set) = &self.sets[self.at]
            && let p = &set.pictures
            && p.made_for == key
            && p.generated.len() == count
            && p.over_for == over_for
            && p.deep == deep
        {
            return Some(p.clone());
        }
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(size[0]),
            Height: size[1],
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        // (What such a picture lacks is drawn into it.)
        let drawn = D3D12_RESOURCE_DESC { Flags: if deep { desc.Flags | D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET } else { desc.Flags }, ..desc };
        let made = texture(&desc, PICTURE_REST).and_then(|kept| {
            let generated = (0..count).map(|_| texture(&drawn, PICTURE_REST)).collect::<Option<Vec<_>>>()?;
            Some((kept, generated))
        });
        let Some((kept, generated)) = made else {
            return self.without_third(size, format, count, over);
        };
        let planes = over;
        // As the title's, less what only its own use needs: a copy is
        // written by copies and read by the draw.
        let over = over_descs
            .into_iter()
            .zip(over)
            .zip(&over_for)
            .map(|((mut desc, plane), &(of, size))| {
                desc.Alignment = 0;
                desc.Flags = D3D12_RESOURCE_FLAG_NONE;
                if size != [of.0 as u32, of.1] {
                    // Drawn into, in the format it is read in.
                    (desc.Width, desc.Height, desc.Format) = (u64::from(size[0]), size[1], plane.1);
                    desc.Flags = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
                }
                Some((texture(&desc, OVER_REST)?, plane.1))
            })
            .collect::<Option<Vec<_>>>();
        let Some(over) = over else { return self.without_third(size, format, count, planes) };
        let mb = |[w, h]: [u32; 2]| f64::from(w) * f64::from(h) * 4.0 / f64::from(1 << 20);
        tracing::info!(
            window = ?self.window.0,
            picture = ?size,
            pictures = count + 1,
            interface = ?over_for.iter().map(|o| o.1).collect::<Vec<_>>(),
            mb = mb(size) * (count + 1) as f64 + over_for.iter().map(|o| mb(o.1)).sum::<f64>(),
            set = self.at + 1,
            "frame generation: pictures made (the MB are one set's)"
        );
        let depths = deep.then(|| {
            let [w, h] = size.map(|s| s.div_ceil(betweens::DEPTHS_PART));
            let desc = D3D12_RESOURCE_DESC { Width: u64::from(w), Height: h, Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16_FLOAT, ..desc };
            (0..count).map(|_| texture(&desc, PICTURE_REST)).collect::<Option<Vec<_>>>()
        });
        let depths = depths.flatten().unwrap_or_default();
        let made = Arc::new(Pictures { kept, generated, over, made_for: key, over_for, depths, deep });
        // (Each list and each frame that waits holds the ones before for itself.)
        self.sets[self.at] = Some(Set { pictures: made.clone(), free_at: 0 });
        Some(made)
    }

    /// Where the set whose turn it is is still to be shown, though there are three: a fourth in its place, once, if there is room. Else the
    /// title's queue waits for the presents' (three times as often where the last picture stays for a gap), and as often as it
    /// does, a Present call stands for 200 ms. The one that stays does not hold it up either.
    fn one_more(&mut self, own: &presentqueue::PresentQueue) {
        let Some(free_at) = self.sets[self.at].as_ref().map(|set| set.free_at) else { return };
        if own.is_given_back(free_at) {
            return;
        }
        if self.stay.as_ref().is_some_and(|stay| stay.due.last && stay.due.of.free_at == free_at) {
            self.leave();
        }
        // (Only where the card has the room twice over: past its memory every frame takes longer, which costs more than the wait.)
        let [w, h] = self.window.0.map(u64::from);
        let count = self.sets[self.at].as_ref().map_or(1, |set| set.pictures.generated.len() as u64 + 2);
        if self.sets.len() == 3 && !self.no_fourth && crate::cardmem::room().1.is_some_and(|room| room > 2 * 4 * w * h * count) {
            // (Before the oldest, so that they still take turns by age.)
            self.sets.insert(self.at, None);
        }
    }

    /// No memory for a set: of a third, the first two are taken in turn again, from the first; of a fourth, the three.
    fn without_third(&mut self, size: [u32; 2], format: DXGI_FORMAT, count: usize, over: &[Over]) -> Option<Arc<Pictures>> {
        if self.sets.len() == 4 {
            tracing::info!("frame generation: no memory for a fourth set of pictures");
            self.no_fourth = true;
            self.sets.remove(self.at);
            self.at = (self.at + 2) % 3;
            return self.pictures_for(size, format, count, over);
        }
        if self.at != 2 {
            return None;
        }
        tracing::info!("frame generation: no memory for a third set of pictures; they are shown as the card makes them");
        self.no_third = true;
        self.at = 1;
        self.pictures_for(size, format, count, over)
    }
}

/// As [`Presenting::pictures_for`] makes them, with a plane of the window's size over them.
#[cfg(test)]
pub(crate) fn pictures_for_test(size: [u32; 2], format: DXGI_FORMAT, count: usize) -> Vec<ID3D12Resource> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size[0]),
        Height: size[1],
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    (0..count + 2).map(|_| texture(&desc, PICTURE_REST).expect("a texture")).collect()
}

/// Lets go of what lists of ours named once our fence has passed them
/// (`finished`: its completed value).
pub(crate) fn release_finished(retiring: &mut Vec<(u64, Box<dyn std::any::Any + Send>)>, finished: u64) {
    retiring.retain(|(value, _)| !fgdrain::reached(finished, *value));
}

/// The motion vectors FSR is to go by in a flick of the camera ([`crate::fgcar::turn`]); none: the title's own.
/// What the list names and is not in `turn` any more goes to `old` and `table`.
#[expect(clippy::too_many_arguments, reason = "as `car_field`, with the two cameras")]
fn flick_vectors<'a>(
    turn: &'a mut Option<crate::fgcar::turn::Turn>,
    old: &mut Option<crate::fgcar::turn::Turn>,
    table: &mut Option<crate::fgcar::mask::Table>,
    list: &ID3D12GraphicsCommandList,
    inputs: &Inputs,
    view: &View,
    earlier: &View,
    reset: bool,
) -> Option<&'a ID3D12Resource> {
    static SAID: AtomicBool = AtomicBool::new(false);
    let said = |why: &String| {
        if !SAID.swap(true, Relaxed) {
            tracing::warn!("FSR frame generation: the title's vectors are taken as they are in a flick too ({why}; said once)");
        }
    };
    if turn.as_ref().is_some_and(|t| t.vectors_size() != inputs.vectors_size) {
        *old = turn.take();
    }
    if turn.is_none() {
        *turn = crate::fgcar::turn::Turn::new(inputs.vectors_size).inspect_err(said).ok();
    }
    let from = crate::fgcar::turn::Inputs {
        depth: &inputs.copies.depth,
        vectors: &inputs.copies.vectors,
        render: inputs.render,
        vectors_size: inputs.vectors_size,
        vectors_scale: inputs.vectors_scale,
        jitter: inputs.jitter,
        planes: inputs.planes,
        depth_inverted: inputs.depth_inverted,
        reset,
        camera: [single(&view.clip_to_clip_of(earlier)), single(&earlier.clip_to_clip_of(view))],
    };
    let (vectors, held) = turn.as_mut()?.record(list, &from).inspect_err(said).ok()?;
    *table = Some(held);
    vectors
}

/// Makes the edges of FSR's pictures in a fast drive ([`crate::fgcar::edge`]); without them they stay as FSR made
/// them. What the list names and is not in `edge` any more goes to `old`.
fn picture_edges(
    edge: &mut Option<crate::fgcar::edge::Edge>,
    old: &mut crate::fgcar::edge::Old,
    list: &ID3D12GraphicsCommandList,
    from: &crate::fgcar::edge::Inputs,
) {
    static SAID: AtomicBool = AtomicBool::new(false);
    let said = |why: &str| {
        if !SAID.swap(true, Relaxed) {
            tracing::warn!("FSR frame generation: the picture's edges stay as FSR makes them in a fast drive ({why}; said once)");
        }
    };
    if let Err(why) = crate::fgcar::edge::record(edge, old, list, from) {
        said(&why);
    }
}

/// Records the car's marks into `list` ([`crate::fgcar`]) and returns the
/// distortion field. A mask of another render size moves to `old`, to be kept
/// until the list has run. Without a mask the frame is generated without the
/// car fix, counted in [`NO_CAR_MASK`].
fn car_field<'a>(
    car: &'a mut Option<crate::fgcar::mask::Mask>,
    old: &mut Option<crate::fgcar::mask::Mask>,
    table: &mut Option<crate::fgcar::mask::Table>,
    list: &ID3D12GraphicsCommandList,
    inputs: &Inputs,
    reset: bool,
    spreads: usize,
) -> Option<&'a ID3D12Resource> {
    static SAID: AtomicBool = AtomicBool::new(false);
    let said = |why: &String| {
        if !SAID.swap(true, Relaxed) {
            tracing::warn!("FSR frame generation car fix: no car mask ({why}); frames go on without it (said once)");
        }
    };
    if car.as_ref().is_some_and(|c| c.size() != inputs.render) {
        *old = car.take();
    }
    if car.is_none() {
        *car = crate::fgcar::mask::Mask::new(inputs.render).inspect_err(said).ok();
    }
    let from = crate::fgcar::mask::Inputs {
        depth: &inputs.copies.depth,
        vectors: &inputs.copies.vectors,
        render: inputs.render,
        vectors_size: inputs.vectors_size,
        vectors_scale: inputs.vectors_scale,
        depth_inverted: inputs.depth_inverted,
        reset,
        fov: inputs.fov,
        spreads,
    };
    // A mask that could not be made was said above.
    let recorded = car.as_mut().map(|mask| mask.record(list, &from).inspect_err(said));
    match recorded {
        Some(Ok((field, held))) => {
            *table = Some(held);
            Some(field)
        }
        Some(Err(_)) | None => {
            NO_CAR_MASK.fetch_add(1, Relaxed);
            None
        }
    }
}

/// FSR's context on its way ([`crate::fgaside`]).
static ASIDE: crate::fgaside::Aside<Made, Feature> = crate::fgaside::Aside::new();

/// Makes the feature `made` names (NGX's on `list`, the one that needs it).
fn make_feature(list: Option<&ID3D12GraphicsCommandList>, made: Made) -> Option<Feature> {
    let _zone = larp_tracy::zone!("frame generation: make the feature");
    let (picture, render) = (made.picture, made.render);
    // (What the feature takes of the card is in no pool of the account:
    // the system's figures around its making say it.)
    let memory = |when| {
        if let Some(host) = crate::host::host() {
            host.log_video_memory(when);
        }
    };
    memory("right before the frame generation feature is made");
    let of = match made.generator {
        Generator::Dlss => crate::dlss::ngx().zip(list).and_then(|(ngx, list)| make_ngx(ngx, "DLSS", list, picture, render)).map(Of::Ngx),
        Generator::Helix => match crate::helixfg::ngx() {
            Ok(ngx) => {
                let feature = list.and_then(|list| make_ngx(ngx, "HelixSR", list, picture, render)).map(Of::Ngx);
                if feature.is_none() {
                    give_up(Generator::Helix, format_args!("its feature could not be made"));
                }
                feature
            }
            Err(why) => {
                give_up(Generator::Helix, format_args!("{why}"));
                None
            }
        },
        Generator::Fsr => match crate::fsrfg::Context::make([picture.0, picture.1], DXGI_FORMAT(picture.2), render, made.flags, made.any_moment) {
            Ok(context) => Some(Of::Fsr(context)),
            Err(why) => {
                tracing::error!(
                    picture = format_args!("{}x{} format {}", picture.0, picture.1, picture.2),
                    render = format_args!("{}x{}", render[0], render[1]),
                    flags = format_args!("{:#x}", made.flags),
                    "FSR frame generation: {why}; the title's frames are presented as they are"
                );
                if crate::ffx::faulted() {
                    give_up(Generator::Fsr, format_args!("AMD's library faulted as it was made"));
                }
                None
            }
        },
        Generator::Mvfg => match crate::mvfg::Context::make([picture.0, picture.1], DXGI_FORMAT(picture.2), render) {
            Ok(context) => Some(Of::Mvfg(context)),
            Err(why) => {
                tracing::error!(
                    picture = format_args!("{}x{} format {}", picture.0, picture.1, picture.2),
                    render = format_args!("{}x{}", render[0], render[1]),
                    "MVFG frame generation: {why}; the title's frames are presented as they are"
                );
                None
            }
        },
    };
    memory("right after the frame generation feature is made");
    let of = of?;
    FEATURES[made.generator.index()].fetch_add(1, Relaxed);
    match &of {
        Of::Ngx(ngx) => tracing::info!(
            picture = format_args!("{}x{} format {}", picture.0, picture.1, picture.2),
            render = format_args!("{}x{}", render[0], render[1]),
            generated_each = generated_each(),
            "{} frame generation: feature made",
            ngx.name
        ),
        Of::Mvfg(context) => tracing::info!(
            picture = format_args!("{}x{} format {}", picture.0, picture.1, picture.2),
            render = format_args!("{}x{}", render[0], render[1]),
            card_memory_mb = context.memory / (1 << 20),
            "MVFG frame generation: context made"
        ),
        Of::Fsr(context) => {
            *held(&FSR_RUNS) = Some(context.provider.clone());
            tracing::info!(
                picture = format_args!("{}x{} format {}", picture.0, picture.1, picture.2),
                render = format_args!("{}x{}", render[0], render[1]),
                flags = format_args!("{:#x}", made.flags),
                version = %context.provider,
                card_memory_mb = context.memory / (1 << 20),
                "FSR frame generation: context made"
            );
        }
    }
    Some(Feature { of, made_for: made })
}

/// Makes NGX's feature on `list` for pictures of `picture` and inputs of
/// `render`; `name`: the generator's, for the log.
fn make_ngx(
    ngx: &'static crate::dlss::Ngx,
    name: &'static str,
    list: &ID3D12GraphicsCommandList,
    picture: (u32, u32, i32),
    render: [u32; 2],
) -> Option<NgxFeature> {
    let _held = crate::dlss::lock();
    let mut params = std::ptr::null_mut();
    // SAFETY: the export; it writes the map's pointer.
    let result = unsafe { (ngx.allocate)(&mut params) };
    if !succeeded(result) || params.is_null() {
        tracing::error!(result = format_args!("{result:#x}"), "{name} frame generation: no parameter map");
        return None;
    }
    let map = Map { params, layout: ngx.layout };
    map.set_u32(c"CreationNodeMask", 1);
    map.set_u32(c"VisibilityNodeMask", 1);
    map.set_u32(c"Width", picture.0);
    map.set_u32(c"Height", picture.1);
    map.set_u32(c"DLSSG.BackbufferFormat", picture.2 as u32);
    map.set_u32(c"DLSSG.InternalWidth", render[0]);
    map.set_u32(c"DLSSG.InternalHeight", render[1]);
    map.set_u32(c"DLSSG.DynamicResolution", 0);
    let mut handle = std::ptr::null_mut();
    // SAFETY: an open list of ours, a map of the core's and its out pointer.
    let result = unsafe { ngx.create(list.as_raw(), NGX_FEATURE_FRAME_GENERATION, params, &mut handle) };
    if !succeeded(result) || handle.is_null() {
        // SAFETY: a map from `allocate`.
        unsafe { (ngx.destroy)(params) };
        tracing::error!(
            result = format_args!("{result:#x}"),
            picture = format_args!("{}x{} format {}", picture.0, picture.1, picture.2),
            render = format_args!("{}x{}", render[0], render[1]),
            "{name} frame generation: the feature could not be made; the title's frames are presented as they are"
        );
        return None;
    }
    Some(NgxFeature { ngx, name, handle: handle as usize, params: params as usize })
}

/// What one of NGX's evaluations is told, besides its index.
struct Evaluation<'a> {
    feature: &'a NgxFeature,
    pictures: &'a Pictures,
    inputs: &'a Inputs,
    view: &'a View,
    clip_to_earlier: [[f32; 4]; 4],
    earlier_to_clip: [[f32; 4]; 4],
    reset: bool,
    count: u32,
    /// The colour without the interface (`crate::hudless`), read as
    /// `DLSSG.HUDLess`; none: the input stays empty.
    hudless: Option<&'a ID3D12Resource>,
}

/// Evaluates NGX's generated frame `index` (from 1) on `list`; the result
/// code.
fn evaluate(list: &ID3D12GraphicsCommandList, e: &Evaluation, index: u32) -> u32 {
    let ngx = e.feature.ngx;
    let map = Map { params: e.feature.params as *mut Params, layout: ngx.layout };
    let (inputs, view) = (e.inputs, e.view);
    let to_clip = single(&view.to_clip);
    let from_clip = single(&view.from_clip);
    let identity = single(&[[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]]);
    let [right, up, forward, at] = view.axes();
    let (width, height) = (inputs.render[0].max(1) as f32, inputs.render[1].max(1) as f32);
    let scale = |v: f32| if v == 0.0 { 1.0 } else { v };
    let _held = crate::dlss::lock();
    map.set_resource(c"DLSSG.Backbuffer", e.pictures.kept.as_raw());
    map.set_resource(c"DLSSG.MVecs", inputs.copies.vectors.as_raw());
    map.set_resource(c"DLSSG.Depth", inputs.copies.depth.as_raw());
    map.set_resource(
        c"DLSSG.HUDLess",
        e.hudless.map_or(std::ptr::null_mut(), |t| t.as_raw() as *mut c_void),
    );
    map.set_resource(c"DLSSG.UI", std::ptr::null_mut());
    map.set_resource(c"DLSSG.UIAlpha", std::ptr::null_mut());
    map.set_resource(c"DLSSG.BidirectionalDistortionField", std::ptr::null_mut());
    map.set_resource(c"DLSSG.OutputInterpolated", e.pictures.generated[index as usize - 1].as_raw());
    map.set_resource(c"DLSSG.OutputReal", std::ptr::null_mut());
    map.set_resource(c"DLSSG.OutputDisableInterpolation", std::ptr::null_mut());
    map.set_u32(c"DLSSG.MultiFrameCount", e.count);
    map.set_u32(c"DLSSG.MultiFrameIndex", index);
    map.set_pointer(c"DLSSG.CameraViewToClip", to_clip.as_ptr().cast());
    map.set_pointer(c"DLSSG.ClipToCameraView", from_clip.as_ptr().cast());
    map.set_pointer(c"DLSSG.ClipToLensClip", identity.as_ptr().cast());
    map.set_pointer(c"DLSSG.ClipToPrevClip", e.clip_to_earlier.as_ptr().cast());
    map.set_pointer(c"DLSSG.PrevClipToClip", e.earlier_to_clip.as_ptr().cast());
    // The upscaler's jitter is in render pixels; in clip space as the title
    // gives it to its shaders: twice it, with y down, over the size.
    map.set_f32(c"DLSSG.JitterOffsetX", 2.0 * inputs.jitter[0] / width);
    map.set_f32(c"DLSSG.JitterOffsetY", -2.0 * inputs.jitter[1] / height);
    map.set_f32(c"DLSSG.MvecScaleX", scale(inputs.vectors_scale[0]));
    map.set_f32(c"DLSSG.MvecScaleY", scale(inputs.vectors_scale[1]));
    map.set_f32(c"DLSSG.CameraPinholeOffsetX", 0.0);
    map.set_f32(c"DLSSG.CameraPinholeOffsetY", 0.0);
    for (names, v) in [
        ([c"DLSSG.CameraPosX", c"DLSSG.CameraPosY", c"DLSSG.CameraPosZ"], at),
        ([c"DLSSG.CameraUpX", c"DLSSG.CameraUpY", c"DLSSG.CameraUpZ"], up),
        ([c"DLSSG.CameraRightX", c"DLSSG.CameraRightY", c"DLSSG.CameraRightZ"], right),
        ([c"DLSSG.CameraFwdX", c"DLSSG.CameraFwdY", c"DLSSG.CameraFwdZ"], forward),
    ] {
        for (name, value) in names.into_iter().zip(v) {
            map.set_f32(name, value);
        }
    }
    map.set_f32(c"DLSSG.CameraNear", view.near);
    map.set_f32(c"DLSSG.CameraFar", view.far);
    map.set_f32(c"DLSSG.CameraFOV", view.fov);
    map.set_f32(c"DLSSG.CameraAspectRatio", view.aspect);
    map.set_u32(c"DLSSG.ColorBuffersHDR", u32::from(e.pictures.made_for.2 == DXGI_FORMAT_R16G16B16A16_FLOAT.0));
    map.set_u32(c"DLSSG.DepthInverted", u32::from(inputs.depth_inverted));
    map.set_u32(c"DLSSG.CameraMotionIncluded", 1);
    map.set_u32(c"DLSSG.Reset", u32::from(e.reset && index == 1));
    map.set_u32(c"DLSSG.NotRenderingGameFrames", 0);
    map.set_u32(c"DLSSG.OrthoProjection", 0);
    map.set_u32(c"DLSSG.MvecDilated", 0);
    map.set_u32(c"DLSSG.MvecJittered", u32::from(inputs.vectors_jittered));
    map.set_u32(c"DLSSG.MenuDetectionEnabled", 0);
    // The title's textures may be larger than the part a frame uses.
    for (base, size, used) in [
        ([c"DLSSG.MVecsSubrectBaseX", c"DLSSG.MVecsSubrectBaseY"], [c"DLSSG.MVecsSubrectWidth", c"DLSSG.MVecsSubrectHeight"], inputs.vectors_size),
        ([c"DLSSG.DepthSubrectBaseX", c"DLSSG.DepthSubrectBaseY"], [c"DLSSG.DepthSubrectWidth", c"DLSSG.DepthSubrectHeight"], inputs.render),
    ] {
        map.set_u32(base[0], 0);
        map.set_u32(base[1], 0);
        map.set_u32(size[0], used[0]);
        map.set_u32(size[1], used[1]);
    }
    // SAFETY: an open list of ours, a live feature and its map; the
    // matrices the map points to live until the call returns.
    unsafe { ngx.evaluate(list.as_raw(), e.feature.handle as *const c_void, map.params) }
}

/// A plane the title lays over its picture (a title texture's host copy)
/// and the format it is read in.
pub(crate) type Over<'a> = (&'a crate::resource::HostTexture, DXGI_FORMAT);

/// The title's textures a present's list of ours reads: its picture and the planes over it.
fn named_of(shown: &crate::resource::HostTexture, over: &[Over]) -> Vec<ID3D12Resource> {
    std::iter::once(&shown.texture).chain(over.iter().map(|plane| &plane.0.texture)).cloned().collect()
}

/// `generator` goes off at the title's next present ([`switch`]) and stays
/// off: what failed would fail again.
fn give_up(generator: Generator, why: std::fmt::Arguments) {
    if GAVE_UP[generator.index()].set(why.to_string()).is_ok() {
        let after = if ASKED_GENERATOR.load(Relaxed) == 0 {
            "the other generator takes over where it can"
        } else {
            "the title's frames are presented as they are"
        };
        tracing::error!("{} frame generation is off for the rest of the run: {why}; {after}", generator.name());
        if generator == Generator::Helix {
            crate::helixfg::survived();
        }
        disclose_change("a generator was given up");
    }
}

/// Inputs gathered so far are let go: no present takes them.
fn forget_inputs() {
    held(&PENDING).clear();
    PENDING_ANY.store(false, Relaxed);
    *held(&SUBMITTED) = None;
    *held(&COPIES) = None;
}

/// How long going off waits for our lists; what they name is kept if they have
/// not run by then.
const OFF_WAIT: Duration = Duration::from_millis(500);

/// What frame generation has of small things while it is off, for the next time it goes on ([`Keep`]). Never let go.
static SHELF: Mutex<Shelf> = Mutex::new(Shelf { makes: None, shows: None, clock: None });

struct Shelf {
    makes: Option<Lane>,
    shows: Option<Lane>,
    clock: Option<Clock>,
}

// SAFETY: as for [`Presenting`], whose parts these are.
unsafe impl Send for Shelf {}

impl Presenting {
    /// Our lists have all run: the small things go to the shelf, as if new.
    fn shelve(&mut self, shelf: &mut Shelf, keep: Keep) {
        if let Some(clock) = &self.clock
            && let Some(part) = keep.part
        {
            clock.leak(part);
        }
        if keep.clock
            && let Some(mut clock) = self.clock.take()
        {
            clock.anew();
            shelf.clock = Some(clock);
        }
        if keep.lanes {
            let empty = Lane::new(self.makes.fence.clone());
            let mut makes = std::mem::replace(&mut self.makes, empty);
            makes.empty();
            shelf.makes = Some(makes);
            if let Some(mut shows) = self.shows.take() {
                shows.empty();
                shelf.shows = Some(shows);
            }
        }
    }
}

/// Waits as [`Presenting::wait`] does; what [`Keep`] names is then on the shelf, out of `p`'s end.
fn let_go_after(p: &mut Presenting, most: Duration) -> Drained {
    let ended = p.wait(most);
    if ended == Drained::Reached {
        p.shelve(&mut held(&SHELF), keep());
    }
    ended
}

/// Frame generation goes off, and everything it holds with it but for what is
/// small ([`SHELF`]), or once our lists have run ([`release_parked`]).
fn turn_off(presenting: &mut Option<Presenting>, host: &Host) {
    if let Some(p) = presenting.as_mut() {
        // The last frame's own picture before anything later is presented;
        // then nothing of ours runs when all of it is released.
        p.catch_up(host);
    }
    PARKED.store(!fgdrain::take(presenting, |p| let_go_after(p, OFF_WAIT)), Relaxed);
    forget_inputs();
    GENERATED_EACH.store(0, Relaxed);
    RUNNING.store(0, Relaxed);
    // (After the count: no draw recorded from here on asks for new ones.)
    crate::hudless::forget();
    // (A context being made: behind the one that was used, which is let go first.)
    ASIDE.leave();
}

/// Frame generation is off, and what it had is let go if our lists have run by now.
fn release_parked() {
    let Ok(mut presenting) = PRESENTING.try_lock() else { return };
    if fgdrain::take(&mut presenting, |p| let_go_after(p, Duration::ZERO)) {
        PARKED.store(false, Relaxed);
        tracing::info!("frame generation: the card has run our last lists; what they used is let go");
    }
}

/// Takes up `wanted`, the generator and count asked for, at this present
/// of the title's where they are not the ones in use (the module's comment
/// says what each change does); the count in use after.
fn switch(
    presenting: &mut Option<Presenting>,
    host: &Host,
    swap_chain: &IDXGISwapChain3,
    window: ([u32; 2], DXGI_FORMAT),
    (generator, wanted): (Generator, u32),
) -> u32 {
    let current = generated_each();
    if wanted == current && (wanted == 0 || running() == Some(generator)) {
        return current;
    }
    if wanted == 0 {
        turn_off(presenting, host);
        tracing::info!("frame generation: off; the title's frames are presented as they are");
        return 0;
    }
    match presenting {
        Some(p) => {
            // (Or the one still there from before it went off.)
            if PARKED.swap(false, Relaxed) {
                forget_inputs();
            }
            // Cancel an Auto context still being made when we return to an already resident 2x context or MVFG.
            if running() == Some(Generator::Fsr) && current > FSR_MOST && (generator != Generator::Fsr || wanted <= FSR_MOST) {
                ASIDE.leave();
            }
            p.catch_up(host);
            p.anew = true;
            p.earlier = None;
            p.failures = 0;
        }
        None => {
            // Of frames before it was on, and maybe of one long before.
            forget_inputs();
            let Some(made) = Presenting::new(host, swap_chain, window) else {
                give_up(generator, format_args!("no fence"));
                return 0;
            };
            *presenting = Some(made);
            static PACER: Once = Once::new();
            PACER.call_once(|| {
                let _ = std::thread::Builder::new().name("larp-frame-pacer".into()).spawn(pacer);
            });
        }
    }
    if generator == Generator::Fsr && wanted == FSR_MOST && current > FSR_MOST {
        disclose_change("FSR switched to 2x");
    }
    GENERATED_EACH.store(wanted, Relaxed);
    RUNNING.store(generator.index() as u32 + 1, Relaxed);
    tracing::info!(
        generated_each = wanted,
        "{} frame generation: on, {wanted} generated to each frame of the title at the most ({})",
        generator.name(),
        times()
    );
    wanted
}

/// The title presents `shown` (a title texture's host copy of `size`)
/// with the planes `over` it, in a window of `window`; `format` is the
/// swap chain's, which fits `shown`. True: its picture is shown by us,
/// after the frames generated before it. False: the caller presents it as
/// it always did (`plain`: it has to, the frame is read back at once), and
/// nothing of ours waits to be shown. `hudless`: the picture without the
/// title's interface, where that is drawn into it (`crate::hudless`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn present(
    host: &Host,
    swap_chain: &IDXGISwapChain3,
    shown: &crate::resource::HostTexture,
    over: &[Over],
    size: [u32; 2],
    window: [u32; 2],
    format: DXGI_FORMAT,
    plain: bool,
    hudless: Option<crate::hudless::Clean>,
) -> bool {
    if PARKED.load(Relaxed) {
        release_parked();
    }
    if crate::xefg::presents() {
        // Intel's swap chain generates (`crate::xefg`): one generator at a time.
        return false;
    }
    let mut target = wanted();
    if target.1 != 0 && (crate::fgcommit::short() || !crate::dlss::on()) {
        // (With the title's own upscaler nothing gives a frame's inputs.)
        target.1 = 0;
    }
    if target.1 != 0 && one_at_a_time(running(), target.0) {
        HOLD.store(HOLD_PRESENTS, Relaxed);
    }
    if holds(&HOLD) {
        target.1 = 0;
    }
    if target.1 == 0 && generated_each() == 0 {
        // Off, and nothing of ours is left.
        return false;
    }
    let mut presenting = held(&PRESENTING);
    let _zone = larp_tracy::zone!("frame generation: present");
    let each = switch(&mut presenting, host, swap_chain, (window, format), target);
    if each == 0 {
        return false;
    }
    let generator = target.0;
    let Some(p) = presenting.as_mut() else { return false };
    // What still waits is shown in the window as it was when it was made. Paced by
    // the card, it waits on past this present.
    let new = p.swap_chain != *swap_chain;
    if new {
        p.swap_chain = swap_chain.clone();
    }
    if new || p.window != (window, format) || !p.by_card() {
        p.catch_up(host);
    }
    p.window = (window, format);
    TITLE_FRAMES.fetch_add(1, Relaxed);
    let now = Instant::now();
    if let Some(last) = p.last.replace(now) {
        p.step = now.duration_since(last);
        if !p.by_card() {
            p.line.presented(p.step);
        }
    }
    let inputs = held(&SUBMITTED).take();
    let bars = crate::fgbars::take().rows(size[1]);
    // Why this frame is presented as it is, if it is. (Behind those that wait.)
    let aside = |p: &mut Presenting, counter: &AtomicU64| {
        p.catch_up(host);
        counter.fetch_add(1, Relaxed);
        p.anew = true;
        p.earlier = None;
        p.late.broken();
        false
    };
    if plain {
        return aside(p, &STEPPED_ASIDE);
    }
    let Some(inputs) = inputs else { return aside(p, &NO_INPUTS) };
    if generator == Generator::Mvfg && p.scope.frame(inputs.fov) {
        return aside(p, &STEPPED_ASIDE);
    }
    let Some(view) = inputs.camera.as_ref().and_then(|camera| View::of(camera, &inputs)) else {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(
                camera = ?inputs.camera,
                planes = ?inputs.planes,
                fov = inputs.fov,
                "frame generation: the title's viewport record is not the camera of its upscaler dispatch (no \
                 record, axes not of length one and at right angles, or other planes or field of view); such frames \
                 are presented as they are (said once; counted)"
            );
        }
        return aside(p, &NO_CAMERA);
    };
    {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::debug!(
                camera = ?inputs.camera,
                render = format_args!("{}x{}", inputs.render[0], inputs.render[1]),
                motion_vectors = format_args!("{}x{} scale {} {}", inputs.vectors_size[0], inputs.vectors_size[1], inputs.vectors_scale[0], inputs.vectors_scale[1]),
                jitter = format_args!("{} {}", inputs.jitter[0], inputs.jitter[1]),
                depth_inverted = inputs.depth_inverted,
                picture = format_args!("{}x{} format {}", size[0], size[1], format.0),
                window = format_args!("{}x{}", window[0], window[1]),
                planes_over = over.len(),
                "frame generation: the first frame with inputs"
            );
        }
    }
    let failed = &FAILED[generator.index()];
    let picture = (size[0], size[1], format.0);
    let wanted = Made {
        generator,
        picture,
        render: inputs.render,
        flags: match generator {
            Generator::Dlss | Generator::Mvfg | Generator::Helix => 0,
            Generator::Fsr => {
                crate::fsrfg::flags(inputs.depth_inverted, inputs.vectors_jittered, inputs.vectors_at_output, format)
            }
        },
        // (Not by the rate, which the menu may change meanwhile: at one, `each` is two at the least.)
        any_moment: generator == Generator::Fsr && each > FSR_MOST,
    };
    if p.refused == Some(wanted) {
        return aside(p, failed);
    }
    let mut made = None;
    if generator == Generator::Fsr
        && crate::fgaside::on()
        && !crate::fsrfg::proxy()
        && p.feature.as_ref().is_none_or(|f| f.made_for != wanted)
    {
        use crate::fgaside::Asked;
        match ASIDE.ask(wanted, move || make_feature(None, wanted)) {
            Asked::Later => return aside(p, &STEPPED_ASIDE),
            Asked::Done(None) => {
                p.refused = Some(wanted);
                return aside(p, failed);
            }
            Asked::Done(Some(ready)) => made = Some(Some(Arc::new(ready))),
        }
    }
    // (The title's frames are presented as they are until MVFG's passes are compiled.)
    if generator == Generator::Mvfg
        && crate::mvfg::aside_on()
        && p.feature.as_ref().is_none_or(|f| f.made_for != wanted)
        && !crate::mvfg::ready(format)
    {
        return aside(p, &STEPPED_ASIDE);
    }
    if p.feature.as_ref().is_none_or(|f| f.made_for != wanted) {
        // Made below by a vendor's code, which may wait for the graphics queue: that
        // must not wait for a picture only the holder of this lock can show.
        p.catch_up(host);
    }
    if p.line.full() {
        p.show_out(host);
    }
    let Some(pictures) = p.pictures_for(size, format, each as usize, over) else {
        if wanted.any_moment {
            // Auto has up to four pictures a frame, 2x one: there may be room for that, once all that Auto has is let
            // go. So it is off for some presents first.
            crate::fsrfg::no_moments("no textures for its pictures");
            HOLD.store(HOLD_PRESENTS, Relaxed);
            return aside(p, failed);
        }
        give_up(generator, format_args!("no textures for the generated frames"));
        return aside(p, failed);
    };
    // (After a pause too: the frame before it is no frame to generate from.)
    // A replacement Auto context has no previous picture, even when the game did not signal a cut.
    let reset = p.anew || inputs.reset || p.earlier.is_none() || p.step > PAUSE
        || (wanted.any_moment && p.feature.as_ref().is_none_or(|f| f.made_for != wanted));
    let earlier = p.earlier.unwrap_or(view);
    // At a rate: the moments of this frame's pictures, none of them where it starts anew.
    let phases = phases_for(rate_of(generator).filter(|_| !reset), each, &mut p.steps, p.step, generator == Generator::Mvfg && crate::latecam::wanted());
    // This frame is kept for what the next ones lack, for good if it is one to keep.
    if reset {
        p.seen.forget();
    }
    let mut unseen = Vec::new();
    let keeps = (generator == Generator::Mvfg && pictures.deep && !over.is_empty() && betweens::keeps(&host.device, crate::mvfg::read_format(format)))
        .then(|| p.seen.take(&view.eye(), Instant::now(), (size[0], size[1], format.0), &mut unseen, || plate(size, format)))
        .flatten();
    if !unseen.is_empty() {
        p.makes.retire(Box::new(unseen));
    }
    // MVFG's are turned on with what the mouse did since: where the interface is apart from the picture, or it would turn too.
    let mut turns = Vec::new();
    let mut views = None;
    // Whether they lack something at their edges or beside the player for it.
    let mut uncovers = false;
    // Where its pictures' cameras stand between the two frames, if not by their time.
    let mut moments: Option<Vec<f32>> = None;
    let mut phases = phases;
    if generator != Generator::Mvfg || !crate::latecam::wanted() {
        p.late.broken();
    } else {
        if reset {
            p.late.broken();
        }
        let lead = p.late.present(&view.to_world, phases.map(|p| p.long()).filter(|l| !l.is_zero()).unwrap_or(p.step.clamp(Duration::from_millis(5), PAUSE)));
        let apart = !over.is_empty() || hudless.is_some();
        if !apart && !reset {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| tracing::info!("MVFG: a frame is not turned on with the mouse: its interface is not apart from the picture (said once)"));
        }
        let all = phases.map(Phases::all_made);
        let turn = view.turned_from(&earlier);
        let wide = 2.0 * (1.0 / view.to_clip[0][0]).atan();
        let far = p.late.around.place().iter().map(|v| v * v).sum::<f64>().sqrt();
        let at: Vec<_> = all.as_ref().map_or(&[][..], Phases::generated).iter().map(|&t| crate::latecam::nearer(f64::from(t), turn, wide, far)).collect();
        let leads: Vec<_> = at.iter().map(|&t| (t, lead.at(t))).collect();
        let led = leads.iter().any(|(_, lead)| lead.iter().any(|v| v.abs() > 5e-5));
        // (A small turn starts with the hand only if the pictures before it can be turned on already.)
        p.late.after = if led || crate::smallturns::part() > 0.0 && lead.free() { 48 } else { p.late.after.saturating_sub(1) };
        if apart && crate::mvfg::camera_on() && p.late.after != 0 {
            phases = all;
            moments = Some(at.iter().map(|&t| t as f32).collect());
            // (Nor are there any between those of a turn that goes in leaps.)
            if !pictures.depths.is_empty() && !over.is_empty() && turn < 0.5 * wide {
                // (This frame itself first, its colours as they are: along a turn it reaches farther than the pictures before it.)
                let own = keeps.as_ref().map(|(plate, _)| (Arc::new(crate::seen::Plate { color: pictures.kept.clone(), depth: plate.depth.clone(), gains: plate.gains.clone(), sums: plate.sums.clone(), of: Some(plate.clone()) }), view.eye().to(&view.eye())));
                uncovers = turn > 0.01 || leads.iter().any(|(_, lead)| lead[0].hypot(lead[1]) > 0.01);
                views = Some(Arc::new(betweens::Views {
                    looks: leads.iter().map(|&(t, l)| lead.look(t, l)).collect(),
                    lacks: leads.iter().map(|&(t, l)| lead.lacks(t, l)).collect(),
                    around: p.late.around.place(),
                    to_clip: view.to_clip,
                    from_clip: view.from_clip,
                    planes: inputs.planes,
                    depth_inverted: inputs.depth_inverted,
                    ends: leads.iter().map(|&(t, lead)| view.end_of(&earlier, t, lead, p.late.around.place())).collect(),
                    // (The others go by it: how bright they were to it.)
                    seen: own.map_or_else(Vec::new, |own| std::iter::once(own).chain(p.seen.from(&view.eye())).collect()),
                }));
            }
            turns.extend(leads.iter().map(|&(t, lead)| view.led(&earlier, t, lead, p.late.around.place())));
        }
    }
    let mut kept = false;
    let phases = phases;
    let makes = phases.map_or(each, |phases| phases.generated().len() as u32);
    let mut feature = p.feature.clone().filter(|f| f.made_for == wanted).or_else(|| made.clone().flatten());
    // Why the generation failed, if it did.
    let mut failure: Option<String> = None;
    let swap_chain = p.swap_chain.as_raw();
    let frame_ms = p.step.as_secs_f32() * 1000.0;
    // The colour without the interface is only wanted where the interface is no
    // plane of the present ([`crate::hudless`]).
    let hudless = if over.is_empty() { hudless } else { None };
    let bare = hudless.as_ref().map(|clean| &clean.texture);
    let mut mvfg_retired = Vec::new();
    if generator == Generator::Helix {
        crate::helixfg::watch(swap_chain, host.graphics_queue().as_raw(), &host.device, false);
    }
    // (The last FSR list may still be reading them.)
    if generator != Generator::Fsr && p.car.is_some() {
        let last = p.car.take();
        p.makes.retire(Box::new(last));
    }
    if !wanted.any_moment && (p.turn.is_some() || p.edge.is_some()) {
        let last = (p.turn.take(), p.edge.take());
        p.makes.retire(Box::new(last));
    }
    let mut car = p.car.take();
    let mut turn = p.turn.take();
    let mut edge = p.edge.take();
    let mut edge_old = crate::fgcar::edge::Old::default();
    let mut turn_old = None;
    let mut turn_table = None;
    let mut car_old = None;
    let mut car_table = None;
    let mut filled = std::mem::take(&mut p.filled);
    let mut filled_retired = Vec::new();
    let mut clock = p.clock.take();
    let mut stamp = None;
    let mut fill_stamps = Vec::new();
    let mut match_stamp = None;
    // (Made here, its programs read from the disk or compiled, by a vendor's code or ours: the title's watchdog
    // waits for it. MVFG's took a minute on a player's slow disk, and the title was ended.)
    let making = feature
        .is_none()
        .then(|| crate::stall::title_call(crate::stall::Making::FrameGeneration));
    let ran = p.makes.run(host, None, |list| {
        stamp = clock.as_mut().and_then(|clock| clock.start(list));
        if feature.is_none() {
            made = Some(make_feature(Some(list), wanted).map(Arc::new));
            feature = made.clone().flatten();
        }
        // SAFETY: an open list of ours; the title's textures, read where
        // the layouts they have hold a copy's read or bracketed to where
        // one does (`crate::barriers::bracket`); our pictures and copies in
        // their states of rest, which they are left in.
        unsafe {
            let (mut read, mut unread) = crate::barriers::bracket(shown, crate::barriers::ACCESS_COPY_SOURCE);
            let drawn = |i: usize| {
                let ((w, h, _), size) = pictures.over_for[i];
                size != [w as u32, h]
            };
            for (i, plane) in over.iter().enumerate() {
                let reads = if drawn(i) { crate::barriers::ACCESS_SHADER_RESOURCE } else { crate::barriers::ACCESS_COPY_SOURCE };
                let (there, from) = crate::barriers::bracket(plane.0, reads);
                read.extend(there);
                unread.extend(from);
            }
            crate::barriers::record_textures(list, &read);
            list.ResourceBarrier(&[transition(&pictures.kept, PICTURE_REST, D3D12_RESOURCE_STATE_COPY_DEST)]);
            list.CopyResource(&pictures.kept, &shown.texture);
            for (i, ((ours, viewed), plane)) in pictures.over.iter().zip(over).enumerate() {
                if drawn(i) {
                    list.ResourceBarrier(&[transition(ours, OVER_REST, D3D12_RESOURCE_STATE_RENDER_TARGET)]);
                    crate::planes::scaled(host, list, ours, pictures.over_for[i].1, &plane.0.texture, *viewed);
                    list.ResourceBarrier(&[transition(ours, D3D12_RESOURCE_STATE_RENDER_TARGET, OVER_REST)]);
                    continue;
                }
                list.ResourceBarrier(&[transition(ours, OVER_REST, D3D12_RESOURCE_STATE_COPY_DEST)]);
                list.CopyResource(ours, &plane.0.texture);
                list.ResourceBarrier(&[transition(ours, D3D12_RESOURCE_STATE_COPY_DEST, OVER_REST)]);
            }
            crate::barriers::record_textures(list, &unread);
            // (Before its pictures are made, which look in it too.)
            let mut after_copy = D3D12_RESOURCE_STATE_COPY_DEST;
            if let Some((plate, for_good)) = &keeps {
                let fill_stamp = clock.as_mut().and_then(|clock| clock.start(list));
                let (deep, pixel, target) = (&inputs.copies.depth, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_RENDER_TARGET);
                list.ResourceBarrier(&[
                    transition(&pictures.kept, after_copy, PICTURE_REST),
                    transition(deep, INPUT_REST, pixel),
                    transition(&plate.color, pixel, target),
                    transition(&plate.depth, pixel, target),
                ]);
                after_copy = PICTURE_REST;
                let depth = (deep, crate::mvfg::read_format(DXGI_FORMAT(describe(deep).1.2)));
                kept = betweens::keep(host, list, plate, (&pictures.kept, crate::mvfg::read_format(format)), depth, size, inputs.depth_inverted, *for_good);
                list.ResourceBarrier(&[transition(deep, pixel, INPUT_REST), transition(&plate.color, target, pixel), transition(&plate.depth, target, pixel)]);
                if let Some(clock) = &clock {
                    clock.end(list, fill_stamp);
                }
                fill_stamps.push(fill_stamp);
                if let Some(views) = views.as_ref().filter(|views| kept && !views.seen.is_empty()) {
                    match_stamp = clock.as_mut().and_then(|clock| clock.start(list));
                    betweens::gains(host, list, plate, (&pictures.kept, crate::mvfg::read_format(format)), views.from_own());
                    if let Some(clock) = &clock {
                        clock.end(list, match_stamp);
                    }
                }
            }
            list.ResourceBarrier(&[transition(&pictures.kept, after_copy, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)]);
            if let Some(feature) = &feature {
                let to_write: Vec<_> = pictures
                    .generated
                    .iter()
                    .chain(&pictures.depths)
                    .map(|g| transition(g, PICTURE_REST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS))
                    .collect();
                list.ResourceBarrier(&to_write);
                // The colour without the interface, read by the evaluation
                // (ours, a copy's destination at rest).
                if let Some(hudless) = bare {
                    list.ResourceBarrier(&[transition(
                        hudless,
                        D3D12_RESOURCE_STATE_COPY_DEST,
                        D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                    )]);
                }
                match &feature.of {
                    Of::Ngx(ngx) => {
                        let evaluation = Evaluation {
                            feature: ngx,
                            pictures: &pictures,
                            inputs: &inputs,
                            view: &view,
                            clip_to_earlier: single(&view.clip_to_clip_of(&earlier)),
                            earlier_to_clip: single(&earlier.clip_to_clip_of(&view)),
                            reset,
                            count: each,
                            hudless: bare,
                        };
                        for index in 1..=each {
                            let result = evaluate(list, &evaluation, index);
                            if !succeeded(result) {
                                failure = Some(format!("an evaluation returned {result:#x}"));
                                break;
                            }
                        }
                    }
                    Of::Fsr(context) => {
                        use crate::fgcar::mask::{SPREADS, SPREADS_MOMENT};
                        // The moments of its pictures: at even parts where the rate was changed right now, and none
                        // where nothing made is shown, below.
                        let even: Vec<f32> = (1..=makes).map(|k| k as f32 / (makes + 1) as f32).collect();
                        let at = if reset { &[] } else { phases.as_ref().map_or(&even[..], Phases::generated) };
                        // (Marked for a pair without a picture too: the next one's marks go by these.)
                        // (Not for 2x: AMD takes such a flick for a cut and shows the frame itself.)
                        let ready = context.any_moment() && crate::fgcar::moment_ready();
                        let flicked = ready
                            .then(|| flick_vectors(&mut turn, &mut turn_old, &mut turn_table, list, &inputs, &view, &earlier, reset))
                            .flatten();
                        let distortion = if context.patched.car() {
                            let spreads = if context.any_moment() { SPREADS_MOMENT } else { SPREADS };
                            car_field(&mut car, &mut car_old, &mut car_table, list, &inputs, reset, spreads)
                        } else {
                            None
                        };
                        // (Under AMD's swap chain it generates later, from the window's own buffer.)
                        let rows = if crate::fsrfg::proxy() { 0 } else { bars };
                        let mut fill = |n, from: &ID3D12Resource| {
                            (rows != 0).then(|| filled.fill(n, list, from, rows, &mut filled_retired)).flatten()
                        };
                        let (picture, clean) = (fill(0, &pictures.kept), bare.and_then(|t| fill(1, t)));
                        // (Both or neither: AMD takes what differs between the two for the interface.)
                        let both = picture.is_some() && clean.is_some() == bare.is_some();
                        let (picture, clean) = (picture.filter(|_| both), clean.filter(|_| both));
                        let [right, up, forward, position] = view.axes();
                        let frame = crate::fsrfg::Frame {
                            swap_chain,
                            depth: &inputs.copies.depth,
                            vectors: flicked.unwrap_or(&inputs.copies.vectors),
                            picture: picture.as_ref().unwrap_or(&pictures.kept),
                            outputs: &pictures.generated,
                            phases: at,
                            way: view.way_from(&earlier),
                            size,
                            format,
                            render: inputs.render,
                            jitter: inputs.jitter,
                            vectors_scale: inputs.vectors_scale,
                            planes: inputs.planes,
                            fov: inputs.fov,
                            frame_ms,
                            reset,
                            position,
                            up,
                            right,
                            forward,
                            hudless: clean.as_ref().or(bare),
                            distortion,
                        };
                        failure = context.generate(list, &frame).err();
                        if ready && failure.is_none() {
                            let from = crate::fgcar::edge::Inputs {
                                depth: &inputs.copies.depth,
                                vectors: &inputs.copies.vectors,
                                // (With its bars filled: carried on they would lie in the scene.)
                                picture: picture.as_ref().unwrap_or(&pictures.kept),
                                outputs: &pictures.generated,
                                phases: at,
                                field: distortion,
                                size,
                                render: inputs.render,
                                vectors_size: inputs.vectors_size,
                                vectors_scale: inputs.vectors_scale,
                                planes: inputs.planes,
                                depth_inverted: inputs.depth_inverted,
                                // (Nor where the interface is drawn into the picture: AMD's last pass has put it
                                // over what was made by now, and the edges would go over it.)
                                reset: reset || bare.is_some(),
                                camera: [single(&view.clip_to_clip_of(&earlier)), single(&earlier.clip_to_clip_of(&view))],
                            };
                            picture_edges(&mut edge, &mut edge_old, list, &from);
                        }
                        if picture.is_some() {
                            // (Last, over all that is made in them; none where nothing made is shown.)
                            for made in pictures.generated.iter().take(at.len()) {
                                crate::fgbars::restore(list, &pictures.kept, made, size, rows);
                            }
                            crate::fgbars::left_out(rows, size[1]);
                        }
                    }
                    Of::Mvfg(context) => {
                        crate::fgbars::left_out(bars, size[1]);
                        // (No earlier frame to look in, or nothing missing: a walk uncovers a pixel or two, and MVFG has more of it.)
                        let fills = views.as_ref().filter(|v| {
                            kept && uncovers && crate::seen::fills() && v.seen.len() > 1 && betweens::fills(&host.device, format)
                        });
                        let fills = fills.map(|views| Fills { host, pictures: &pictures, views, size, format, sharp: Some(view.turned_from(&earlier)).filter(|&turn| turn > 0.07).map(|turn| views.beside(turn, size)), clock: (&mut clock).into(), stamps: Default::default() });
                        let frame = crate::mvfg::Frame {
                            depth: &inputs.copies.depth,
                            vectors: &inputs.copies.vectors,
                            picture: &pictures.kept,
                            hudless: bare,
                            // (Started anew nothing made is shown, below: the frame is only kept for the next.)
                            outputs: if reset { &[] } else { &pictures.generated[..makes as usize] },
                            phases: moments.as_deref().or_else(|| phases.as_ref().map(Phases::generated)),
                            bars,
                            size,
                            format,
                            render: inputs.render,
                            vectors_size: inputs.vectors_size,
                            vectors_scale: inputs.vectors_scale,
                            planes: inputs.planes,
                            depth_inverted: inputs.depth_inverted,
                            jitter: inputs.jitter,
                            camera: crate::mvfg::camera_on()
                                .then(|| [single(&view.clip_to_clip_of(&earlier)), single(&earlier.clip_to_clip_of(&view))]),
                            turns: &turns,
                            fill: fills.as_ref().map(|f| f as _),
                            depths: if views.is_some() { &pictures.depths } else { &[] },
                            around: if turns.is_empty() { 0.0 } else { (-p.late.around.place()[2]).clamp(0.0, 20.0) as f32 },
                            narrow: crate::mvfg::narrow(inputs.fov, inputs.render),
                            reset,
                        };
                        failure = context.generate(list, &frame, &mut mvfg_retired).err();
                        fill_stamps.extend(fills.into_iter().flat_map(|fills| fills.stamps.into_inner()));
                    }
                }
                let to_show: Vec<_> = pictures
                    .generated
                    .iter()
                    .chain(&pictures.depths)
                    .map(|g| transition(g, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, PICTURE_REST))
                    .collect();
                list.ResourceBarrier(&to_show);
                if let Some(hudless) = bare {
                    list.ResourceBarrier(&[transition(
                        hudless,
                        D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                        D3D12_RESOURCE_STATE_COPY_DEST,
                    )]);
                }
            }
            list.ResourceBarrier(&[transition(&pictures.kept, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, PICTURE_REST)]);
        }
        if let Some(clock) = &clock {
            clock.end(list, stamp);
        }
    });
    drop(making);
    if let Some((plate, for_good)) = keeps {
        p.makes.retire(Box::new(plate.clone()));
        if ran && kept && for_good {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| tracing::info!("turning: frames are kept for what comes into view beside the player and at the picture's edges (said once)"));
            p.seen.keep(view.eye(), Instant::now(), plate);
        }
    }
    if let Some(clock) = &mut clock
        && ran
    {
        // (At a rate its pictures are timed from here.)
        let frame = if phases.is_some() { p.makes.sent } else { 0 };
        clock.sent_of(stamp, What::Made, &p.makes.fence, p.makes.sent, frame, None, None);
        for stamp in fill_stamps {
            clock.sent(stamp, What::Filled, &p.makes.fence, p.makes.sent);
        }
        clock.sent(match_stamp, What::Matched, &p.makes.fence, p.makes.sent);
    }
    // (The frames kept that it looks in.)
    p.makes.retire(Box::new(views.clone()));
    p.clock = clock;
    p.car = car;
    p.filled = filled;
    p.turn = turn;
    p.edge = edge;
    // What the list names, until it has run: the title's own textures too, as these lists are in no submission the
    // layer counts.
    p.makes.retire(Box::new(named_of(shown, over)));
    p.makes.retire(Box::new((pictures.clone(), inputs.copies.clone(), feature.clone(), hudless.clone(), mvfg_retired, car_old, car_table, turn_old, turn_table, filled_retired)));
    p.makes.retire(Box::new(edge_old));
    match made {
        Some(Some(new)) => {
            if let Some(old) = p.feature.replace(new) {
                p.makes.retire(Box::new(old));
            }
        }
        Some(None) => p.refused = Some(wanted),
        None => {}
    }
    if !ran {
        // Nothing of ours ran: the caller's copy shows the frame.
        give_up(generator, format_args!("a list of ours did not run"));
        return aside(p, failed);
    }
    if feature.is_none() || failure.is_some() {
        failed.fetch_add(1, Relaxed);
        if let Some(why) = failure {
            static SAID: [AtomicBool; Generator::ALL.len()] = [const { AtomicBool::new(false) }; Generator::ALL.len()];
            if !SAID[generator.index()].swap(true, Relaxed) {
                tracing::error!(
                    "{} frame generation: {why}; the frame is presented as it is (said once; counted)",
                    generator.name()
                );
            }
            p.failures += 1;
            if generator == Generator::Helix {
                give_up(generator, format_args!("its first failure: {why}"));
            } else if p.failures >= FAILURES_TO_GIVE_UP {
                give_up(generator, format_args!("{FAILURES_TO_GIVE_UP} generations failed in a row, the last: {why}"));
            }
        }
        // The title's picture is in ours: shown from there, once, in its turn.
        p.anew = true;
        p.earlier = None;
        p.queue_kept(host, now, each);
        drop(presenting);
        WAITING.notify_one();
        return true;
    }
    p.failures = 0;
    p.anew = false;
    if generator == Generator::Helix {
        crate::helixfg::watch(swap_chain, host.graphics_queue().as_raw(), &host.device, true);
        crate::helixfg::made();
    }
    p.earlier = Some(view);
    RESETS.fetch_add(u64::from(reset), Relaxed);
    // Under AMD's swap chain (`crate::fsrfg::proxy`) FSR's frame is
    // generated and shown by it, paced by its own thread: the title's own
    // picture is presented now and nothing waits for the pacer.
    if generator == Generator::Fsr && crate::fsrfg::proxy() {
        GENERATED[generator.index()].fetch_add(u64::from(each), Relaxed);
        PROXIED.fetch_add(u64::from(each), Relaxed);
        p.catch_up(host);
        p.show_kept(host);
        return true;
    }
    // Started anew, the generator had no frame before this one: what it made is at
    // best this picture again, at worst a flash of nothing. (From clancy-larp.)
    if reset {
        p.queue_kept(host, now, each);
        drop(presenting);
        WAITING.notify_one();
        return true;
    }
    GENERATED[generator.index()].fetch_add(u64::from(makes), Relaxed);
    // The first generated frame now, if none waits before it; the others and the
    // title's own at even steps from when the card has made it.
    let made_at = p.makes.sent;
    let Some(mut of) = p.source() else { return aside(p, failed) };
    of.phases = phases;
    of.views = views;
    match phases {
        Some(phases) => {
            // (Its pictures' places are counted from here too.)
            MARK.begin();
            p.line.evenly = crate::latecam::wanted() && generator == Generator::Mvfg && !p.no_third;
            p.line.push_phases(made_at, now, phases, fgpace::from_made(), of);
        }
        None => p.line.push(made_at, now, each, fgpace::from_made(), of),
    }
    // (On a beat the pacer shows them all.)
    if p.beats().is_none() {
        p.show_due(host);
    }
    drop(presenting);
    WAITING.notify_one();
    true
}

/// On the thread that sends the title's lists to the graphics queue, in front of
/// one of them, under the submission lock: the picture whose place this is is
/// put there. False: none was (the lock is held by a thread that shows one or by
/// the title's present, which shows out what waits; not waited for here).
pub(crate) fn show_in_place(host: &Host) -> bool {
    let mut presenting = match PRESENTING.try_lock() {
        Ok(presenting) => presenting,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            PLACE_BUSY.fetch_add(1, Relaxed);
            return false;
        }
    };
    let Some(p) = presenting.as_mut() else { return false };
    // (It may have been shown since the mark was read.)
    if !MARK.reached() {
        return false;
    }
    let step = p.line.step();
    let Some(due) = p.line.in_place(Instant::now()) else {
        MARK.set(None);
        return false;
    };
    let _zone = larp_tracy::zone!("frame generation: a picture among the title's lists");
    p.how = How::Placed;
    let took = p.show(host, &due);
    p.how = How::Clock;
    placed_call(took, step);
    p.tally();
    p.mark_place();
    true
}

/// A Present at a picture's place took `took`, with the title's submissions held and the
/// pictures `step` apart: where
/// that is long again and again the pictures go by the clock for a while.
fn placed_call(took: Duration, step: Duration) {
    let us = took.as_micros() as u64;
    PLACED_CALLS.fetch_add(1, Relaxed);
    PLACED_CALLED_US.fetch_add(us, Relaxed);
    PLACED_CALLED_MOST_US.fetch_max(us, Relaxed);
    let Some(left) = held(&fgplace::CALLS).took(Instant::now(), took, step) else { return };
    let (last, rest) = (format_args!("{:.1}", took.as_secs_f64() * 1e3), left.rest.as_secs());
    if left.first {
        tracing::info!(last_ms = last, rest, "frame generation: Present was held for long; the pictures go by the clock for so many seconds");
    } else {
        tracing::warn!(
            last_ms = last,
            rest,
            "frame generation: Present is held for long again, and with it the game's work for the card (a frame limit or an \
             overlay of another program?); the pictures go by the clock for so many seconds (LARP_FG_PLACE=0: always)"
        );
    }
}

/// The swap chain's buffers are about to be made again: nothing of ours
/// waits to be shown, and no list of ours that names a buffer still runs. False
/// if one may: the caller leaves the buffers and tries again at the next present.
/// (True on a removed device: the resize then fails and says so.)
pub(crate) fn before_resize() -> bool {
    let mut presenting = held(&PRESENTING);
    let Some(p) = presenting.as_mut() else { return true };
    // (Let go. The graphics queue may wait for them to be given back.)
    p.leave();
    p.tally();
    while let Some(due) = p.line.out(Instant::now()) {
        if let Some(own) = presentqueue::own() {
            own.give_back(due.of.free_at);
        }
    }
    p.line.broken();
    MARK.set(None);
    p.line.told.late = 0;
    DROPPED[RESIZED].fetch_add(std::mem::take(&mut p.line.told.overtaken), Relaxed);
    p.tally();
    p.anew = true;
    p.earlier = None;
    let ended = p.wait(Duration::from_secs(2));
    if ended == Drained::Reached {
        // (Emptied: a list names a buffer until it is recorded anew.)
        match &mut p.shows {
            Some(shows) if keep().lanes => shows.empty(),
            shows => *shows = None,
        }
        p.sets = three();
    }
    ended != Drained::TimedOut
}

/// The times between the pictures of frame generation (generated and the
/// title's own, each when the card had it in its buffer: [`crate::fgclock`]),
/// logged every 5 s while it runs: how evenly they reach the screen, which the
/// title's own present times do not say. With them, of the title's frames
/// its own picture shown late (the next one was there) and the generated
/// pictures let go; and what holds pictures up: the wait of a generated one for
/// its buffer, and our Present calls.
fn shown_pacing(clock: &mut Clock) {
    static LOGGED: Mutex<Option<Instant>> = Mutex::new(None);
    static LATE_LOGGED: AtomicU64 = AtomicU64::new(0);
    static DROPPED_LOGGED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
    let counts = clock.counts();
    let now = Instant::now();
    let mut logged = held(&LOGGED);
    let since = now.duration_since(*logged.get_or_insert(now));
    if since < Duration::from_secs(5) {
        return;
    }
    *logged = Some(now);
    drop(logged);
    let taken = counts.take();
    let mut times = taken.steps;
    // A pause (a menu, a loading screen): not a step between pictures.
    times.retain(|&ms| ms < PAUSE.as_secs_f64() * 1e3);
    if times.len() < 2 {
        return;
    }
    times.sort_by(f64::total_cmp);
    let at = |share: f64| times[((times.len() - 1) as f64 * share).round() as usize];
    let under = |ms: f64| times.iter().filter(|&&t| t < ms).count();
    let over = |ms: f64| times.iter().filter(|&&t| t > ms).count();
    let mean = |(sum, most, n): (f64, f64, u32)| (sum / f64::from(n.max(1)), most);
    let (making, waited, own_waited) = (mean(taken.making), mean(taken.waited), mean(taken.waited_later));
    if taken.filling.2 != 0 {
        tracing::info!(
            "turning: keeping frames and filling from them took {:.2} ms of the card a frame of the title's and {:.2} for their light, of {:.1} ms for generating; looked for in {} frames, {} sets of pictures",
            taken.filling.0 / f64::from(taken.making.2.max(1)),
            taken.matching.0 / f64::from(taken.making.2.max(1)),
            making.0,
            betweens::looked_in(),
            SETS.load(Relaxed)
        );
    }
    let late = LATE.load(Relaxed);
    let dropped = [OVERDUE, OVERTAKEN, RESIZED].map(|why| {
        let now = DROPPED[why].load(Relaxed);
        now.wrapping_sub(DROPPED_LOGGED[why].swap(now, Relaxed))
    });
    let made = MADE.swap(0, Relaxed);
    let shown = times.len() as f64 / since.as_secs_f64();
    let call_ms = CALLED_US.swap(0, Relaxed) as f64 / 1e3 / times.len() as f64;
    crate::screenrate::window(shown, call_ms);
    tracing::info!(
        "frame generation: pictures shown {:.1} a second; between them shortest {:.1} ms, median {:.1}, 95th \
         percentile {:.1}, longest {:.1} (by the card's clock); {} of {} under 8 ms, {} over 25 ms; {} of the title's \
         own shown late, {} generated let go ({} overdue, {} for the next frame, {} at a resize); the first made {:.1} ms after the title's present, {} of {} later than \
         waited for; generating {:.1} ms on the card (longest {:.1}), then {:.1} until its list ran (longest \
         {:.1}: the swap chain's buffer free, the card come to it); Present calls {:.2} ms each (longest {:.1}), on {}; the title's queue told to wait for a picture {} times; the \
         title's own sent {:.1} ms after their time (longest {:.1}), then {:.1} until their lists ran (longest {:.1}; above the shortest seen); {} made generated ones held for their distance; {} pictures put among the game's lists",
        shown,
        at(0.0),
        at(0.5),
        at(0.95),
        at(1.0),
        under(8.0),
        times.len(),
        over(25.0),
        late.wrapping_sub(LATE_LOGGED.swap(late, Relaxed)),
        dropped.iter().sum::<u64>(),
        dropped[OVERDUE],
        dropped[OVERTAKEN],
        dropped[RESIZED],
        MADE_US.swap(0, Relaxed) as f64 / 1e3 / made.max(1) as f64,
        MADE_LATER.swap(0, Relaxed),
        made,
        making.0,
        making.1,
        waited.0,
        waited.1,
        call_ms,
        CALLED_MOST_US.swap(0, Relaxed) as f64 / 1e3,
        if presentqueue::own().is_some() { "a queue of their own" } else { "the graphics queue" },
        HELD_BACK.swap(0, Relaxed),
        OWN_AFTER_US.swap(0, Relaxed) as f64 / 1e3 / OWN.swap(0, Relaxed).max(1) as f64,
        OWN_AFTER_MOST_US.swap(0, Relaxed) as f64 / 1e3,
        own_waited.0,
        own_waited.1,
        SPACED.swap(0, Relaxed),
        PLACED.swap(0, Relaxed),
    );
}

/// A line every 30 s that says how the pictures in close pairs were sent.
fn close_pairs(clock: &mut Clock) {
    static LOGGED: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let now = Instant::now();
        let mut logged = held(&LOGGED);
        if now.duration_since(*logged.get_or_insert(now)) < Duration::from_secs(30) {
            return;
        }
        *logged = Some(now);
    }
    let pairs = clock.pairs();
    let calls = PLACED_CALLS.swap(0, Relaxed);
    let (sum, most) = (PLACED_CALLED_US.swap(0, Relaxed), PLACED_CALLED_MOST_US.swap(0, Relaxed));
    let busy = PLACE_BUSY.swap(0, Relaxed);
    if pairs.steps == 0 {
        return;
    }
    tracing::info!(
        "frame generation, close pairs, {}: {}; {busy} times a place came up while another thread held the pictures; {calls} Present calls \
         at a place, {:.2} ms each (longest {:.1}){}",
        times(),
        pairs.text(),
        sum as f64 / 1e3 / calls.max(1) as f64,
        most as f64 / 1e3,
        if held(&fgplace::CALLS).rest(Instant::now()) { "; places are left for now, as those calls were held" } else { "" },
    );
}

/// The thread that shows the pictures that wait, each at its time.
fn pacer() {
    crate::host::frame_thread();
    // At normal it waits for a processor behind the title's job threads, which spin
    // there, for longer than a step. It sleeps but for a list a picture. (As
    // larp-more-better has it.)
    crate::threadpol::highest();
    let Some(host) = crate::host::host() else { return };
    let mut presenting = held(&PRESENTING);
    loop {
        presenting = match presenting.as_mut().and_then(|p| p.show_due(host)) {
            None => WAITING.wait(presenting).unwrap_or_else(|e| e.into_inner()),
            Some(time) => WAITING.wait_timeout(presenting, time).unwrap_or_else(|e| e.into_inner()).0,
        };
    }
}

/// The report's line (diagnostics builds): what was counted since the last;
/// none for a stretch it was off all through.
#[cfg(feature = "diagnostics")]
pub(crate) fn report(frames: f64) {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let seconds = held(&LAST).replace(Instant::now()).map_or(0.0, |last| last.elapsed().as_secs_f64());
    if generated_each() == 0 && TITLE_FRAMES.load(Relaxed) == 0 {
        return;
    }
    let take = |v: &AtomicU64| v.swap(0, Relaxed) as f64;
    let per_second = |v: f64| if seconds > 0.0 { v / seconds } else { 0.0 };
    let [dlss, fsr] = [Generator::Dlss, Generator::Fsr].map(|g| g.index());
    let (presented, title) = (take(&PRESENTED), take(&TITLE_FRAMES));
    tracing::debug!(
        "  frame generation {}: per second {:.1} frames generated by DLSS and {:.1} by FSR, {:.1} presented by \
         it, {:.1} of the title's frames; per frame of the title {:.2} input copies, {:.2} presented as they are \
         for no submitted dispatch, {:.2} for no camera, {:.2} read back at once, {:.2} failed with DLSS and \
         {:.2} with FSR (generation, feature or list), {:.2} generated by FSR without the car fix's mask, {:.2} resets, {:.2} of its own pictures shown late (the \
         next frame was there), {:.2} generated pictures let go; {} inputs of lists never submitted; since the \
         start {} DLSS features and {} FSR contexts made, {} input copy pairs",
        match (running(), generated_each()) {
            (Some(generator), n) if n != 0 => format!("{} {}x", generator.name(), n + 1),
            _ => "off".to_owned(),
        },
        per_second(take(&GENERATED[dlss])),
        per_second(take(&GENERATED[fsr])),
        per_second(presented),
        per_second(title),
        take(&COPIED) / frames,
        take(&NO_INPUTS) / frames,
        take(&NO_CAMERA) / frames,
        take(&STEPPED_ASIDE) / frames,
        take(&FAILED[dlss]) / frames,
        take(&FAILED[fsr]) / frames,
        take(&NO_CAR_MASK) / frames,
        take(&RESETS) / frames,
        take(&LATE) / frames,
        DROPPED.iter().map(take).sum::<f64>() / frames,
        UNSUBMITTED.swap(0, Relaxed),
        FEATURES[dlss].load(Relaxed),
        FEATURES[fsr].load(Relaxed),
        COPIES_MADE.load(Relaxed),
    );
}

#[cfg(test)]
mod queue_tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
    use windows::Win32::Graphics::Dxgi::*;

    const SIZE: [u32; 2] = [1920, 1080];
    const WINDOW: [u32; 2] = [3840, 2160];

    /// Pictures shown from both queues while the graphics queue has long lists of a
    /// title's: from their own, one is in its buffer while such a list still runs;
    /// from the graphics queue it is not. Then the title's own present between the
    /// queues, and the buffers given back.
    #[test]
    #[ignore = "needs a card and a desktop (a small window for some seconds)"]
    fn a_picture_does_not_stand_in_line_with_the_titles_work() {
        let host = crate::host::host().expect("a host");
        let format = DXGI_FORMAT_R8G8B8A8_UNORM;
        let mut hwnd = crate::host::test_window();
        // SAFETY: plain creations.
        let make = |queue: &windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue, hwnd| unsafe {
            let factory: IDXGIFactory2 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: WINDOW[0],
                Height: WINDOW[1],
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                ..Default::default()
            };
            factory.CreateSwapChainForHwnd(queue, hwnd, &desc, None, None)?.cast::<IDXGISwapChain3>()
        };
        let mut swap_chain = make(host.graphics_queue(), hwnd).expect("a swap chain");
        let mut p = Presenting::new(host, &swap_chain, (WINDOW, format)).expect("a presenting side");
        let mut behind = Vec::new();
        for own in [false, true] {
            // SAFETY: nothing of ours runs or holds a buffer.
            unsafe { swap_chain.ResizeBuffers(3, WINDOW[0], WINDOW[1], format, DXGI_SWAP_CHAIN_FLAG(0)) }.expect("resized");
            if own {
                // (Another window's: one that has had a swap chain may not get a second at once.)
                drop(p);
                crate::host::close_test_window(std::mem::replace(&mut hwnd, crate::host::test_window()));
                swap_chain = presentqueue::made_on_own(&host.device, host.graphics_queue(), |queue| make(queue, hwnd)).expect("a swap chain");
                p = Presenting::new(host, &swap_chain, (WINDOW, format)).expect("a presenting side");
            }
            assert_eq!(presentqueue::own().is_some(), own);
            let mut late = 0;
            for _ in 0..40 {
                let pictures = p.pictures_for(SIZE, format, 1, &[]).expect("pictures");
                let mut clock = p.clock.take();
                let mut stamp = None;
                assert!(p.makes.run(host, None, |list| {
                    stamp = clock.as_mut().and_then(|c| c.start(list));
                    crate::host::test_work(host, list, 2);
                    if let Some(c) = &clock {
                        c.end(list, stamp);
                    }
                }));
                if let Some(c) = &mut clock {
                    c.sent(stamp, What::Made, &p.makes.fence, p.makes.sent);
                }
                p.clock = clock;
                p.makes.retire(Box::new(pictures));
                let source = p.source().expect("pictures");
                let made_at = p.makes.sent;
                p.show(host, &Due { shown: Shown::Generated(0), made_at, last: false, of: source.clone() });
                // The title's next frame, sent whole, and the picture due in the middle of it.
                for _ in 0..6 {
                    assert!(p.makes.run(host, None, |list| crate::host::test_work(host, list, 5)));
                }
                // (The kept picture waits for the list that made it, not for these.)
                let last = p.makes.sent;
                p.show(host, &Due { shown: Shown::Kept, made_at, last: true, of: source });
                let (fence, value) = match (&p.shows, own) {
                    (Some(shows), true) => (shows.fence.clone(), shows.sent),
                    _ => (p.makes.fence.clone(), p.makes.sent),
                };
                // SAFETY: our fences.
                unsafe {
                    while fence.GetCompletedValue() < value {
                        std::thread::sleep(Duration::from_micros(200));
                    }
                    late += u32::from(p.makes.fence.GetCompletedValue() >= last);
                }
            }
            assert_eq!(p.wait(Duration::from_secs(5)), Drained::Reached);
            let counts = p.clock.as_mut().unwrap().counts().take();
            println!(
                "own queue {own}: shown behind all of the title's work in {late} of 40; waits for a buffer {:.2?}; held back {}",
                counts.waited,
                HELD_BACK.swap(0, Relaxed)
            );
            behind.push(late);
            p.shows = None;
            p.sets = three();
        }
        assert_eq!(behind[0], 40);
        assert!(behind[1] < 4, "{behind:?}");
        // The card a frame and more behind: as the title's thread and the pacer do it.
        // (Fewer pictures than a screen of 60 Hz takes: else they wait for that.)
        const TITLE: Duration = Duration::from_millis(45);
        let mut steps = Vec::new();
        let mut work = 5;
        let start = Instant::now();
        for n in 0..100u32 {
            let present = start + TITLE * n;
            while Instant::now() < present {
                let time = p.show_due(host).unwrap_or(TITLE).min(present.saturating_duration_since(Instant::now()));
                std::thread::sleep(time.min(Duration::from_millis(1)));
            }
            // As much work as keeps the card about a frame and a half behind.
            for _ in 0..4 {
                assert!(p.makes.run(host, None, |list| crate::host::test_work(host, list, work)));
            }
            if p.line.full() {
                p.show_out(host);
            }
            let pictures = p.pictures_for(SIZE, format, 1, &[]).expect("pictures");
            p.makes.retire(Box::new(pictures));
            let mut clock = p.clock.take();
            let mut stamp = None;
            assert!(p.makes.run(host, None, |list| {
                stamp = clock.as_mut().and_then(|c| c.start(list));
                crate::host::test_work(host, list, 1);
                if let Some(c) = &clock {
                    c.end(list, stamp);
                }
            }));
            if let Some(c) = &mut clock {
                c.sent(stamp, What::Made, &p.makes.fence, p.makes.sent);
            }
            p.clock = clock;
            let (made_at, of) = (p.makes.sent, p.source().expect("pictures"));
            // SAFETY: our fence.
            let behind = p.makes.lists.iter().filter(|l| l.sent > unsafe { p.makes.fence.GetCompletedValue() }).count();
            match behind {
                0..=5 => work += 1,
                9.. if work > 1 => work -= 1,
                _ => {}
            }
            p.line.push(made_at, Instant::now(), 1, true, of);
            p.show_due(host);
            if n == 40 {
                p.clock.as_mut().unwrap().counts().take();
            }
        }
        while let Some(time) = p.show_due(host) {
            std::thread::sleep(time.min(Duration::from_millis(1)));
        }
        assert_eq!(p.wait(Duration::from_secs(5)), Drained::Reached);
        let counts = p.clock.as_mut().unwrap().counts().take();
        steps.extend(counts.steps);
        steps.sort_by(f64::total_cmp);
        let near = steps.iter().filter(|&&ms| ms < 5.0).count();
        println!(
            "card behind: steps {:.1} / {:.1} / {:.1} ms (5th, 50th, 95th of 100), {near} of {} under 5 ms; made {:.1} ms after \
             the present; told to wait {} times; own pictures sent {:.1} ms after their time (longest {:.1}, {} late), then \
             {:.1} ms to their lists (longest {:.1}), the first ones {:.1} (longest {:.1}); {} held",
            steps[steps.len() / 20],
            steps[steps.len() / 2],
            steps[steps.len() * 19 / 20],
            steps.len(),
            MADE_US.swap(0, Relaxed) as f64 / 1e3 / MADE.swap(0, Relaxed).max(1) as f64,
            HELD_BACK.swap(0, Relaxed),
            OWN_AFTER_US.swap(0, Relaxed) as f64 / 1e3 / OWN.swap(0, Relaxed).max(1) as f64,
            OWN_AFTER_MOST_US.swap(0, Relaxed) as f64 / 1e3,
            LATE.swap(0, Relaxed),
            counts.waited_later.0 / f64::from(counts.waited_later.2.max(1)),
            counts.waited_later.1,
            counts.waited.0 / f64::from(counts.waited.2.max(1)),
            counts.waited.1,
            SPACED.swap(0, Relaxed)
        );
        assert!(near * 5 < steps.len(), "{steps:?}");
        // The title's own present between the queues.
        let queue = presentqueue::own().expect("its own queue");
        for shade in 0..8u8 {
            // SAFETY: our swap chain.
            let buffer: ID3D12Resource =
                unsafe { swap_chain.GetBuffer(swap_chain.GetCurrentBackBufferIndex()) }.expect("a buffer");
            let staging = queue.staging(&buffer).expect("a picture between the queues");
            assert!(p.makes.run(host, None, |list| {
                let target = host.rtv(0, Some(&staging), None);
                // SAFETY: an open list; the picture is in a buffer's state of rest.
                unsafe {
                    list.ResourceBarrier(&[transition(&staging, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_RENDER_TARGET)]);
                    list.ClearRenderTargetView(target, &[f32::from(shade) / 8.0, 0.5, 0.5, 1.0], None);
                    list.ResourceBarrier(&[transition(&staging, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_PRESENT)]);
                }
            }));
            queue.copy_to(&buffer).expect("copied");
            // SAFETY: the buffer's list is on its queue.
            unsafe { swap_chain.Present(0, DXGI_PRESENT(0)) }.ok().expect("presented");
        }
        assert_eq!(p.wait(Duration::from_secs(5)), Drained::Reached);
        assert!(queue.drained(Duration::from_secs(5)));
        // Another count: the queue stays the one it was made on.
        p.shows = None;
        p.sets = three();
        // SAFETY: as above.
        unsafe { swap_chain.ResizeBuffers(2, WINDOW[0], WINDOW[1], format, DXGI_SWAP_CHAIN_FLAG(0)) }.expect("resized");
        p.pictures_for(SIZE, format, 1, &[]).expect("pictures");
        p.show_kept(host);
        assert_eq!(p.wait(Duration::from_secs(5)), Drained::Reached);
        // SAFETY: a plain query.
        unsafe { host.device.GetDeviceRemovedReason() }.expect("the device is there");
        crate::host::close_test_window(hwnd);
    }
}

#[cfg(test)]
mod hold_tests {
    use super::*;

    /// What a list of ours names goes once the fence passed that list's value, not before, and not on a lost card.
    #[test]
    fn what_a_list_names_is_held_until_it_has_run() {
        let thing = Arc::new(());
        let mut retiring: Vec<(u64, Box<dyn std::any::Any + Send>)> = vec![(7, Box::new(thing.clone()))];
        for finished in [6, u64::MAX] {
            release_finished(&mut retiring, finished);
            assert_eq!(Arc::strong_count(&thing), 2, "{finished}");
        }
        release_finished(&mut retiring, 7);
        assert_eq!(Arc::strong_count(&thing), 1);
    }

    /// The title's picture and planes outlive the title's own hold on them. On the system's software device.
    #[test]
    fn the_titles_picture_and_planes_are_held() {
        let _one = crate::softdevice::one();
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
        use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_STATE_COMMON, D3D12CreateDevice, ID3D12Device};
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
        // SAFETY: plain creations.
        let device = unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
            let adapter: IDXGIAdapter = factory.EnumWarpAdapter().expect("the software adapter");
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).expect("a device");
            device.expect("a device")
        };
        let picture = || {
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: 64,
                Height: 64,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: a plain creation.
            unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut made) }
                .expect("a texture");
            crate::resource::HostTexture::for_test(made.unwrap())
        };
        let (shown, plane) = (picture(), picture());
        let raw = [shown.texture.as_raw(), plane.texture.as_raw()];
        let named = named_of(&shown, &[(&plane, DXGI_FORMAT_R8G8B8A8_UNORM)]);
        drop((shown, plane));
        assert_eq!(named.iter().map(|t| t.as_raw()).collect::<Vec<_>>(), raw);
        // SAFETY: plain queries of textures only `named` holds now.
        assert!(named.iter().all(|t| unsafe { t.GetDesc() }.Width == 64));
    }

    /// The title's reset goes on where the thread that shows pictures stands still.
    #[test]
    fn a_reset_does_not_wait_for_ever_for_a_picture() {
        let shows = Mutex::new(());
        let showing = held(&shows);
        assert!(held_within(&shows, Duration::from_millis(5)).is_none());
        drop(showing);
        assert!(held_within(&shows, Duration::from_millis(5)).is_some());
    }

    #[test]
    fn a_reset_holds_generation_for_its_presents_and_no_longer() {
        let hold = AtomicU32::new(0);
        assert!(!holds(&hold));
        hold.store(HOLD_PRESENTS, Relaxed);
        assert_eq!((0..HOLD_PRESENTS + 5).filter(|_| holds(&hold)).count() as u32, HOLD_PRESENTS);
        assert!(!holds(&hold));
    }
}

#[cfg(test)]
mod disclosure_tests {
    use super::*;

    fn offers(
        dlss: Result<u32, &str>,
        fsr: Result<u32, &str>,
        mvfg: Result<u32, &str>,
    ) -> [Result<u32, String>; 4] {
        [dlss, fsr, mvfg, Err("no file")].map(|r| r.map_err(str::to_owned))
    }

    #[test]
    fn what_was_asked_for_is_named_where_optiscaler_holds_it_off() {
        let said = |asked: u32, xess: Option<u32>| {
            let all = Generator::ALL.map(|_| Ok(3));
            held_off(disclosure_for(Some(Generator::Fsr), asked, Generator::Fsr, &all, None), xess).line()
        };
        let line = said(1, None);
        assert!(line.contains("requested FSR 2x; effective off; reason: OptiScaler generates"), "{line}");
        assert!(said(0, Some(3)).contains("requested XeSS 3x; effective off; reason: OptiScaler"));
        // Nothing asked for: nothing held off.
        assert!(said(0, None).ends_with("requested off; effective off; no fallback"));
    }

    /// MVFG makes every rate, FSR a frame rate where its version is the known one, and no other generator any.
    #[test]
    fn fsr_follows_a_frame_rate_and_no_multiplier() {
        let (target, tenths) = (Rate::of(30.0).unwrap(), Rate::of(0.2).unwrap());
        for generator in Generator::ALL {
            for any_moment in [false, true] {
                let made = [target, tenths].map(|rate| follows(generator, rate, any_moment));
                let wanted = match generator {
                    Generator::Mvfg => [true, true],
                    Generator::Fsr => [any_moment, false],
                    Generator::Dlss | Generator::Helix => [false, false],
                };
                assert_eq!(made, wanted, "{} {any_moment}", generator.index());
            }
        }
        // At a frame rate there are two pictures at least, by which a context for any moment is asked for.
        assert!([30.0, 40.0, 60.0].iter().all(|&v| Rate::of(v).unwrap().most() > FSR_MOST));
    }

    /// How far away a place was from the camera before, as FSR's passes work it out ([`crate::fsrfg::Frame::way`]),
    /// against the matrices.
    #[test]
    fn the_cameras_way_gives_the_distance_before() {
        let view = |turn: f64, tilt: f64, at: [f64; 3]| {
            let ((s, c), (u, v)) = (turn.sin_cos(), tilt.sin_cos());
            let axes = [[c, 0.0, -s], [s * u, v, c * u], [s * v, -u, c * v]];
            let (sx, sy, a, b) = (1.0, 16.0 / 9.0, 1e-4, 0.1);
            let away = |i: usize| -(0..3).map(|k| at[k] * axes[i][k]).sum::<f64>();
            let row = |i: usize| [axes[i][0], axes[i][1], axes[i][2], 0.0];
            View {
                to_world: [row(0), row(1), row(2), [at[0], at[1], at[2], 1.0]],
                from_world: [0, 1, 2, 3].map(|k| if k == 3 { [away(0), away(1), away(2), 1.0] } else { [axes[0][k], axes[1][k], axes[2][k], 0.0] }),
                to_clip: [[sx, 0.0, 0.0, 0.0], [0.0, sy, 0.0, 0.0], [0.0, 0.0, a, -1.0], [0.0, 0.0, b, 0.0]],
                from_clip: [[1.0 / sx, 0.0, 0.0, 0.0], [0.0, 1.0 / sy, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0 / b], [0.0, 0.0, -1.0, a / b]],
                near: 0.1,
                far: 1000.0,
                fov: 1.0,
                aspect: 16.0 / 9.0,
            }
        };
        let earlier = view(0.3, -0.1, [100.0, 5.0, -40.0]);
        for now in [view(0.3, -0.1, [100.0, 5.0, -42.0]), view(0.42, -0.06, [101.0, 5.2, -41.5]), earlier] {
            let (way, to_earlier) = (now.way_from(&earlier).map(f64::from), now.clip_to_clip_of(&earlier));
            let turn = (0..3).map(|k| now.to_world[2][k] * earlier.to_world[2][k]).sum::<f64>();
            for (x, y, z) in [(0.0, 0.0, 5.0), (0.9, -0.7, 3.0), (-1.0, 1.0, 80.0)] {
                let clip = [x * z, y * z, 0.1 - z * 1e-4, z];
                let before = (0..4).map(|k| clip[k] * to_earlier[k][3]).sum::<f64>();
                let told = z * (way[0] * x + way[1] * y + way[2] / z + turn);
                assert!((told - before).abs() < 1e-4 * z, "{x} {y} {z}: {told} against {before}");
            }
        }
    }

    #[test]
    fn a_rate_changed_within_a_present_never_asks_for_more_pictures_than_there_are() {
        let step = Duration::from_millis(60);
        let rates = || (1..30).map(|n| f64::from(n) / 10.0).chain([30.0, 40.0, 60.0]).map(Rate::of);
        for before in rates() {
            // (A whole number has no rate: 2x has one picture.)
            let each = before.map_or(1, Rate::most);
            for after in rates() {
                let mut steps = Steps::new();
                for _ in 0..20 {
                    let phases = phases_for(after, each, &mut steps, step, false);
                    assert!(phases.is_none_or(|p| p.len() <= each), "{before:?} to {after:?}: {phases:?}");
                }
            }
        }
        // The player's: 1.1x to auto 60, at four pictures to a slow frame. The next present has them.
        let (slow, fast) = (Rate::of(0.1).unwrap(), Rate::of(60.0));
        let mut steps = Steps::new();
        assert_eq!(phases_for(fast, slow.most(), &mut steps, step, false), None);
        assert!(phases_for(fast, 4, &mut steps, step, false).is_some_and(|p| p.len() > slow.most()));
    }

    #[test]
    fn a_pick_after_off_does_not_start_ours_beside_optiscaler() {
        let before = ASKED.load(Relaxed);
        crate::optiscaler::HELD_IN_TEST.set(true);
        // As the menu steps, and as a saved choice comes at the start.
        for value in [1.0, 0.0, 1.0, 60.0, 0.0] {
            ask_rate(value);
            assert_eq!((asked(), wanted().1), (0, 0), "{value}");
            assert_eq!(status(), larp_core::i18n::text("status.fg_optiscaler"), "{value}");
        }
        crate::optiscaler::HELD_IN_TEST.set(false);
        ASKED.store(before, Relaxed);
    }

    #[test]
    fn fsr_4x_clamped_to_2x_is_disclosed_with_reason() {
        // The log evidence: FSR asked for 4x silently ran 2x (FSR makes
        // one generated frame to each of the title's).
        let d: Disclosure = disclosure_for(
            Some(Generator::Fsr),
            3,
            Generator::Fsr,
            &offers(Err("not available"), Ok(1), Ok(3)),
            None,
        );
        assert_eq!(d.requested, "FSR 4x");
        assert_eq!(d.effective, "FSR 2x");
        assert!(
            d.reason
                .as_deref()
                .is_some_and(|r| r.contains("at most 2x") && r.contains("clamped to 2x")),
            "{:?}",
            d.reason
        );
    }

    #[test]
    fn mvfg_is_named_where_the_default_took_fsr() {
        assert!(more_by_mvfg(0, Generator::Fsr, true));
        assert!(!more_by_mvfg(2, Generator::Fsr, true) && !more_by_mvfg(0, Generator::Fsr, false));
        assert!(!more_by_mvfg(0, Generator::Dlss, true) && !more_by_mvfg(0, Generator::Mvfg, true));
    }

    #[test]
    fn default_dlss_absent_falls_back_to_fsr_with_reason() {
        // DLSS frame generation absent (every RDNA1 log): the default
        // runs FSR, and the line says why, not just that FSR runs.
        let d = disclosure_for(
            None,
            1,
            Generator::Fsr,
            &offers(Err("FrameGeneration.Available None"), Ok(1), Ok(3)),
            None,
        );
        assert_eq!(d.requested, "default (DLSS else FSR else MVFG) 2x");
        assert_eq!(d.effective, "FSR 2x");
        assert!(
            d.reason.as_deref().is_some_and(
                |r| r.contains("DLSS not available") && r.contains("falls back to FSR")
            ),
            "{:?}",
            d.reason
        );
    }

    #[test]
    fn default_dlss_and_fsr_absent_falls_back_to_mvfg_citing_both() {
        // Neither vendor generator can work (the RDNA1 case): the
        // default ends at MVFG, and the reason cites DLSS and FSR.
        let d = disclosure_for(
            None,
            2,
            Generator::Mvfg,
            &offers(Err("no NGX"), Err("no runtime"), Ok(3)),
            None,
        );
        assert_eq!(d.requested, "default (DLSS else FSR else MVFG) 3x");
        assert_eq!(d.effective, "MVFG 3x");
        assert!(
            d.reason.as_deref().is_some_and(|r| {
                r.contains("DLSS not available")
                    && r.contains("FSR not available")
                    && r.contains("falls back to MVFG")
            }),
            "{:?}",
            d.reason
        );
    }

    #[test]
    fn named_dlss_absent_is_off_with_no_substitute() {
        let d = disclosure_for(
            Some(Generator::Dlss),
            1,
            Generator::Dlss,
            &offers(Err("no NGX"), Ok(1), Ok(3)),
            None,
        );
        assert_eq!(d.requested, "DLSS 2x");
        assert_eq!(d.effective, "off");
        assert!(
            d.reason
                .as_deref()
                .is_some_and(|r| r.contains("no substitute")),
            "{:?}",
            d.reason
        );
    }

    #[test]
    fn default_with_nothing_available_names_all_three() {
        let d = disclosure_for(
            None,
            2,
            Generator::Dlss,
            &offers(Err("no NGX"), Err("no runtime"), Err("no upscaler")),
            None,
        );
        assert_eq!(d.effective, "off");
        assert!(
            d.reason
                .as_deref()
                .is_some_and(|r| r.contains("DLSS: no NGX") && r.contains("FSR: no runtime") && r.contains("MVFG: no upscaler")),
            "{:?}",
            d.reason
        );
    }

    #[test]
    fn launcher_remap_is_disclosed_against_the_original_choice() {
        // The launcher wrote FSR 2x for a DLSS 2x choice on a non-NVIDIA
        // card; the game request alone would show no fallback.
        let d = disclosure_for(
            Some(Generator::Fsr),
            1,
            Generator::Fsr,
            &offers(Err("not available"), Ok(1), Ok(3)),
            Some("dlss 2x"),
        );
        assert_eq!(d.requested, "DLSS 2x");
        assert_eq!(d.effective, "FSR 2x");
        assert!(
            d.reason
                .as_deref()
                .is_some_and(|r| r.contains("launcher choice 'dlss 2x' was remapped")),
            "{:?}",
            d.reason
        );
    }

    /// HelixSR's is only ever generated by when named, and named but not there means off, with no error.
    #[test]
    fn helixsr_is_never_chosen_by_itself_and_missing_is_off() {
        assert_eq!(pick_generator(0, |g| g == Generator::Helix), Generator::Dlss);
        assert_eq!(pick_generator(0, |_| true), Generator::Dlss);
        assert_eq!(pick_generator(4, |_| false), Generator::Helix);
        let d = disclosure_for(Some(Generator::Helix), 1, Generator::Helix, &offers(Ok(3), Ok(1), Ok(3)), None);
        assert_eq!((d.requested.as_str(), d.effective.as_str()), ("HelixSR 2x", "off"));
        assert!(d.reason.unwrap().contains("HelixSR not available: no file"));
        // 3x and 4x asked of it are 2x.
        let mut there = offers(Err("x"), Ok(1), Ok(3));
        there[Generator::Helix.index()] = Ok(crate::helixfg::MOST);
        assert_eq!(disclosure_for(Some(Generator::Helix), 3, Generator::Helix, &there, None).effective, "HelixSR 2x");
    }

    #[test]
    fn helixsr_and_another_are_never_there_together() {
        use Generator::{Dlss, Fsr, Helix, Mvfg};
        assert_eq!(said_of_helix(Helix, true, false), Some("status.fg_helixsr_refused"));
        assert_eq!(said_of_helix(Dlss, true, true), Some("status.fg_dlss_restart"));
        assert!(said_of_helix(Helix, false, true).is_none() && said_of_helix(Fsr, true, true).is_none());
        assert!(one_at_a_time(Some(Helix), Fsr) && one_at_a_time(Some(Mvfg), Helix));
        assert!(!one_at_a_time(Some(Fsr), Mvfg) && !one_at_a_time(Some(Helix), Helix) && !one_at_a_time(None, Helix));
    }

    #[test]
    fn what_was_asked_for_running_is_no_fallback() {
        let d = disclosure_for(
            Some(Generator::Mvfg),
            3,
            Generator::Mvfg,
            &offers(Err("not available"), Ok(1), Ok(3)),
            None,
        );
        assert_eq!(
            (
                d.requested.as_str(),
                d.effective.as_str(),
                d.reason.as_deref()
            ),
            ("MVFG 4x", "MVFG 4x", None)
        );
        let off = disclosure_for(None, 0, Generator::Dlss, &offers(Ok(3), Ok(1), Ok(3)), None);
        assert_eq!(
            (
                off.requested.as_str(),
                off.effective.as_str(),
                off.reason.as_deref()
            ),
            ("off", "off", None)
        );
    }
}

#[cfg(test)]
mod keep_tests {
    use super::{ClockPart, Keep, Lane, Turn};

    #[test]
    fn what_stays_of_frame_generation() {
        let small = Keep { stay: false, clock: true, lanes: true, part: None, turns: false };
        let none = Keep { clock: false, lanes: false, ..small };
        for text in ["", "on", "what"] {
            assert_eq!(Keep::of(text), small);
        }
        for text in ["0", "off", " No "] {
            assert_eq!(Keep::of(text), none);
        }
        assert_eq!(Keep::of("1"), Keep { stay: true, ..small });
        assert_eq!(Keep::of("clock"), Keep { lanes: false, ..small });
        assert_eq!(Keep::of("readback"), Keep { part: Some(ClockPart::Readback), ..none });
        assert_eq!(Keep::of("queries"), Keep { part: Some(ClockPart::Queries), ..none });
        assert_eq!(Keep::of("turns"), Keep { turns: true, ..small });
    }

    #[test]
    fn what_a_reset_does() {
        let turns = |text| [0, 1, 2, 3].map(|n| Keep::of(text).turn(n));
        assert_eq!(turns(""), [Turn::Off; 4]);
        assert_eq!(turns("0"), [Turn::Off; 4]);
        assert_eq!(turns("1"), [Turn::Stay; 4]);
        assert_eq!(turns("turns"), [Turn::Off, Turn::Anew, Turn::Stay, Turn::Off]);
    }

    /// On Windows' own software device: the lists that ran are the ones that run after the shelf, their fence
    /// goes on counting, and what they named is gone.
    #[test]
    fn a_lane_is_used_again_from_the_shelf() {
        let Some(host) = crate::host::host() else { return };
        // SAFETY: plain creation.
        let fence = unsafe { host.device.CreateFence(0, windows::Win32::Graphics::Direct3D12::D3D12_FENCE_FLAG_NONE) }.expect("a fence");
        let mut lane = Lane::new(fence);
        assert!(lane.run(host, None, |_| {}));
        let named = std::sync::Arc::new(());
        lane.retire(Box::new(named.clone()));
        assert_eq!(lane.wait(std::time::Duration::from_secs(5)), crate::fgdrain::Drained::Reached);
        let before = (lane.sent, lane.lists.len());
        lane.empty();
        assert_eq!(std::sync::Arc::strong_count(&named), 1);
        assert_eq!((lane.sent, lane.lists.len()), before);
        assert!(lane.run(host, None, |_| {}));
        assert_eq!((lane.sent, lane.lists.len()), (before.0 + 1, before.1));
        assert_eq!(lane.wait(std::time::Duration::from_secs(5)), crate::fgdrain::Drained::Reached);
    }
}
