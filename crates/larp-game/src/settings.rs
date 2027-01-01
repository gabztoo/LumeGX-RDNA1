//! The title's graphics settings the layer offers the player (the
//! settings file and the menu over the game, `larp_hle::settings`):
//! where each lies in the title's settings block, its type, the values
//! offered, and when a change reaches the picture.
//!
//! The block (0x6F8 bytes) is the one `frame_settings_mgr_apply` takes
//! and makes current: a profile part at +0x10 and the system part at
//! +0x450, whose graphics part is at +0x460, its advanced graphics part
//! at +0x4E0 and its video part at +0x628. Offsets here are of the
//! block, as read in the title's code.

/// The size of a settings block.
pub const BLOCK_SIZE: usize = 0x6F8;

/// How a field is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// One byte, 0 or 1.
    Bool,
    U32,
    I32,
    F32,
}

/// What an option sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// A field of the title's settings block, at this offset.
    Field { at: usize, kind: Kind },
    /// The render size while an upscaler of ours answers the title's, as
    /// a part of the output size (`apps/larp` `fsr_render_size`).
    UpscalerScale,
    /// The driver's low latency mode (`larp_gpu::reflex`): 0 off, 1 on,
    /// 2 on with boost.
    Reflex,
    /// AMD Radeon Anti-Lag 2 (`larp_gpu::antilag`): 0 off, 1 on.
    AntiLag2,
    /// The layer's own cap on the title's frames (`larp_gpu::frame::real`): 0 none, else frames a second.
    RealFrameCap,
    /// What answers the title's upscaler (`larp_gpu::dlss`): 0 the
    /// title's own, 1 DLSS, 2 FSR.
    Upscaler,
    /// The upscaled picture's sharpening (`larp_gpu::sharpen`): 0 off
    /// to 1.
    Sharpening,
    /// Live exposure brightness offset in EV (`larp_gpu::planes`): -2.0 to +2.0.
    Exposure,
    /// The window as a borderless one over its monitor (`larp_gpu::host::ask_borderless`):
    /// 0 off, 1 on.
    Borderless,
    /// The pictures frame generation makes to each of the title's frames
    /// (`larp_gpu::dlssfg`): 0 none, 1 to 3.
    FrameGeneration,
    /// What generates them (`larp_gpu::dlssfg`): 1 DLSS, 2 FSR.
    FrameGenerator,
    /// The levels below the title's choice every streamed texture is asked
    /// for (`larp_gpu::cardmem` `ask_texture_drop`): 0 to 2.
    TextureDetail,
    /// The limit of the streamed textures' detail in memory (`larp_gpu::pager::limit`): 0 none,
    /// 1 by the card's room, else MB.
    TextureMemory,
    /// The title's first-person view (`larp_hle::firstperson`): 0 off,
    /// 1 on.
    FirstPerson,
    /// The width of the third-person view in play (`larp_hle::fov`), degrees across at 16:9:
    /// [`OWN_VIEW`] the title's own.
    FieldOfView,
    /// Mouse and keyboard as in Darner (`larp_hle` `gameinput::mnk`): 0 off, 1 on.
    DarnerMouse,
    /// Display language for the layer's menu, overlay and advisor
    /// (`larp_core::i18n`): index into `LANGUAGE_TAGS`, or `None` for auto.
    Language,
    /// A size, two u32 fields of the title's settings block: the width at
    /// `width_at`, the height at `height_at`. Its choices' values are
    /// [`size`]'s.
    OutputSize { width_at: usize, height_at: usize },
    /// Composite draw distance scale (`lod_scale`, `grass_lod`, and inverse
    /// `small_cull_threshold` for `< 100%`) applied dynamically to un-overridden fields.
    DrawScale,
    /// Live ambient & scenario pedestrian crowd density multiplier (`larp_hle::population`).
    CrowdDensity,
    /// Live road & parked vehicle traffic density multiplier (`larp_hle::population`).
    TrafficDensity,
    /// The title's vignette (`larp_hle::screenfx`): 0 left out, 1 as the title draws it.
    Vignette,
    /// The title's film grain (`larp_hle::screenfx`): 0 left out, 1 as the title draws it.
    FilmGrain,
    /// The title's lens flares (`larp_hle::screenfx`): 0 left out, 1 as the title draws them.
    LensFlares,
    /// The notice in play that shaders are being compiled (`larp_gpu::pipeline::notice`): 0 off,
    /// 1 while the picture waits for one, 2 also while they are compiled in the background.
    ShaderNotice,
    /// MVFG's pictures turned on with the mouse's newest motion (`larp_gpu::latecam`): 0 off, 1 to 3 how far.
    CameraReprojection,
    /// Pictures between MVFG's while the camera turns (`larp_gpu::betweens`): percent of the screen's refresh rate.
    TurningRate,
    /// The game's ticks begin as late as the card allows (`larp_gpu::latetick`): 0 off, 1 on.
    LateStart,
    /// Small turns of the mouse are shown as they are made (`larp_gpu::smallturns`): 0 off, 1 on.
    SmallTurns,
    /// Our light without ray queries (`larp_gpu::lighting`): 0 the traced one with the lighting set, 1 the simple one.
    Lighting,
    /// The title's loading managed while it is late, on few processors (`larp_gpu::threadpol::streaming`): 0 off, 1 on.
    ManagedLoading,
}

impl Target {
    /// The text of what the layer does with one of its own options left
    /// at default; `None` for a field of the title's, whose default is the
    /// title's value.
    pub const fn layer_default(self) -> Option<&'static str> {
        match self {
            Target::Field { .. } | Target::OutputSize { .. } => None,
            Target::Upscaler => Some("DLSS where the card has it, else FSR"),
            Target::UpscalerScale => Some("performance"),
            Target::Sharpening => Some("off"),
            Target::Exposure => Some("0.0 EV"),
            Target::Borderless => Some("as the window is (Alt+Enter switches)"),
            Target::Reflex => Some("on"),
            Target::AntiLag2 | Target::RealFrameCap | Target::ManagedLoading | Target::CameraReprojection | Target::TurningRate | Target::LateStart | Target::SmallTurns => Some("off"),
            Target::FrameGeneration => Some("off"),
            Target::FrameGenerator => Some("DLSS where it can generate, else FSR, else MVFG"),
            Target::TextureDetail => Some("full"),
            Target::TextureMemory => Some("off"),
            Target::Language => Some("English"),
            Target::FirstPerson => Some("off"),
            Target::DarnerMouse => Some("off"),
            Target::DrawScale | Target::CrowdDensity | Target::TrafficDensity => Some("100%"),
            Target::FieldOfView => Some("80"),
            Target::Vignette | Target::FilmGrain | Target::LensFlares => Some("on"),
            Target::ShaderNotice => Some("needed"),
            // (On a card with little memory the other: `larp_hle`'s settings ask the card.)
            Target::Lighting => Some("normal"),
        }
    }

    /// Whether it sets fields of the title's settings block (else it is one
    /// of the layer's own options).
    pub const fn in_block(self) -> bool {
        match self {
            Target::Field { .. } | Target::OutputSize { .. } | Target::DrawScale => true,
            Target::UpscalerScale
            | Target::Reflex
            | Target::AntiLag2
            | Target::RealFrameCap
            | Target::Upscaler
            | Target::Sharpening
            | Target::Exposure
            | Target::Borderless
            | Target::FrameGeneration
            | Target::FrameGenerator
            | Target::TextureDetail
            | Target::TextureMemory
            | Target::FirstPerson
            | Target::FieldOfView
            | Target::DarnerMouse
            | Target::Language
            | Target::CrowdDensity
            | Target::TrafficDensity
            | Target::Vignette
            | Target::FilmGrain
            | Target::LensFlares
            | Target::ShaderNotice
            | Target::CameraReprojection
            | Target::TurningRate
            | Target::LateStart
            | Target::SmallTurns
            | Target::Lighting
            | Target::ManagedLoading => false,
        }
    }
}

/// A size as one number, a [`Choice`]'s value for [`Target::OutputSize`]:
/// width x 65536 + height. Both sides are below 65536, so the number is
/// below 2^32 and an f64 holds it exactly; [`size_of`] gives the two back.
pub const fn size(width: u32, height: u32) -> f64 {
    (width as u64 * 65536 + height as u64) as f64
}

/// The width and the height of a number made by [`size`].
pub fn size_of(v: f64) -> (u32, u32) {
    let n = v as u64;
    ((n >> 16) as u32, (n & 0xFFFF) as u32)
}

/// When a changed value reaches the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// While it runs: the title does not list the field among those
    /// whose change needs a restart (`frame_settings_needs_restart_cmp`),
    /// and the change goes the way the title's own changes go (its
    /// settings manager's set, then its commit at the manager's update).
    Now,
    /// While it runs, by the title's frame reset: the title lists the
    /// field among those whose change it keeps apart
    /// (`frame_settings_needs_restart_cmp`). Its settings manager's set
    /// puts such a change into its restart-pending block and asks for a
    /// frame reset; at the next frame boundary the render thread commits
    /// the block, gives the alias pool back, runs the 48 callbacks that
    /// make the targets, pools and passes again from the current
    /// settings, and builds the pool anew (the frame reset).
    /// The change goes to the same set as one that takes
    /// effect at once.
    Reset,
    /// At the next start, for the reason given: the field's only reader
    /// runs once.
    Start(&'static str),
}

/// The page of the menu and the section of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// Fields whose effect was read in the title's code, and the layer's
    /// own option.
    Picture,
    /// Fields the title reads whose effect on this host is not known.
    Untested,
}

/// One value offered: its text in the file and the menu, and the number
/// stored (as the field's kind; for one of the layer's own options, as its
/// [`Target`] says).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Choice {
    pub text: &'static str,
    pub value: f64,
}

/// One option of the file and the menu.
#[derive(Debug, Clone, Copy)]
pub struct Setting {
    /// The file's key (ours, not the title's).
    pub key: &'static str,
    pub page: Page,
    pub label: &'static str,
    /// What it does, in one line.
    pub about: &'static str,
    pub target: Target,
    pub choices: &'static [Choice],
    pub when: When,
    /// An environment variable that sets the same thing and wins over
    /// the file.
    pub env: Option<&'static str>,
}

const fn c(text: &'static str, value: f64) -> Choice {
    Choice { text, value }
}

const SWITCH: &[Choice] = &[c("off", 0.0), c("on", 1.0)];
/// The title's quality levels (its enum table 0x146D70D18 also has
/// Custom 4 and Special 5, which are not offered).
const QUALITY: &[Choice] = &[c("low", 0.0), c("medium", 1.0), c("high", 2.0), c("ultra", 3.0)];
const DRAW_SCALE: &[Choice] = &[
    c("20%", 0.20),
    c("30%", 0.30),
    c("40%", 0.40),
    c("50%", 0.50),
    c("60%", 0.60),
    c("70%", 0.70),
    c("80%", 0.80),
    c("90%", 0.90),
    c("100%", 1.0),
    c("125%", 1.25),
    c("150%", 1.50),
];
/// Not narrower than 90%: there the normal view nears the one for aiming, which stays the title's.
/// The step of [`Target::FieldOfView`] that is the title's own view, left as it is (78.7 degrees to be exact).
pub const OWN_VIEW: f64 = 80.0;
/// Narrower than 70 the view on foot would come close to the one of aiming.
const FIELD_OF_VIEW: &[Choice] = &[
    c("70", 70.0),
    c("75", 75.0),
    c("80", OWN_VIEW),
    c("85", 85.0),
    c("90", 90.0),
    c("95", 95.0),
    c("100", 100.0),
    c("105", 105.0),
];
/// Off, and each rate from 15 to 60.
const REAL_FRAME_CAP: &[Choice] = {
    macro_rules! rates {
        ($($n:literal)*) => { &[c("off", 0.0), $(c(stringify!($n), $n as f64)),*] };
    }
    rates!(15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32 33 34 35 36 37 38 39 40 41 42 43 44 45 46 47 48 49 50 51 52 53 54 55 56 57 58 59 60)
};
/// The upscaler's render size as a part of each side of the output's, the largest first: the five modes by name, and
/// between them every whole percentage that is none of theirs.
pub(crate) const RENDER_SCALE: &[Choice] = {
    macro_rules! parts {
        ($($mode:literal = $part:expr, $($n:literal)*;)*) => {
            &[$(c($mode, $part), $(c(concat!($n, "%"), $n as f64 / 100.0),)*)*]
        };
    }
    parts! {
        "native" = 1.0, 99 98 97 96 95 94 93 92 91 90 89 88 87 86 85 84 83 82 81 80 79 78 77 76 75 74 73 72 71 70 69 68;
        "quality" = 2.0 / 3.0, 66 65 64 63 62 61 60 59;
        "balanced" = 0.58, 57 56 55 54 53 52 51;
        "performance" = 0.5, 49 48 47 46 45 44 43 42 41 40 39 38 37 36 35 34;
        "ultra performance" = 1.0 / 3.0, ;
    }
};
/// The render sizes there are, in percent of each side.
pub const RENDER_PERCENTS: std::ops::RangeInclusive<u32> = 33..=100;

/// The choice of `upscaler` that is the title's own anti-aliasing at the output's size.
pub const TAA_NATIVE: &str = "taa native";
/// Its name in the menus, the same in every language.
pub const TAA_NATIVE_NAME: &str = "TAA (Native)";

/// Whether a value of `upscaler` is the title's own and none of the layer's: no sharpening, no frame generation.
pub fn titles_own_upscaler(value: f64) -> bool {
    value == 0.0 || value == 5.0
}

/// Whether a choice of `upscaler_mode` is one of the modes, not a percentage of its own.
pub fn is_mode(choice: &Choice) -> bool {
    !choice.text.ends_with('%')
}

/// A choice of `upscaler_mode` in whole percent: quality, two thirds, is 67.
pub fn render_percent(choice: &Choice) -> u32 {
    (choice.value * 100.0).round() as u32
}

/// The place among the choices of `upscaler_mode` of `percent`: the mode's where it is a mode's.
pub fn render_choice(percent: u32) -> Option<usize> {
    RENDER_SCALE.iter().position(|c| render_percent(c) == percent)
}
const DENSITY_SCALE: &[Choice] = &[
    c("0%", 0.0),
    c("10%", 0.10),
    c("25%", 0.25),
    c("40%", 0.40),
    c("50%", 0.50),
    c("65%", 0.65),
    c("75%", 0.75),
    c("85%", 0.85),
    c("100%", 1.0),
    c("125%", 1.25),
    c("150%", 1.50),
];

const fn field(at: usize, kind: Kind) -> Target {
    Target::Field { at, kind }
}

const fn untested(
    key: &'static str,
    label: &'static str,
    about: &'static str,
    at: usize,
    kind: Kind,
    choices: &'static [Choice],
    when: When,
) -> Setting {
    Setting { key, page: Page::Untested, label, about, target: field(at, kind), choices, when, env: None }
}

/// The see-through and particle shadows of the sun share a texture that the
/// title makes only where one of the two is on as it builds its shadow
/// targets (title+0xCC38A0). A change of either reaches the render state at
/// once (+0x5AD09F0's copy, `frame_build_render_state`), which then reads the
/// texture's size with no check: turned on in play, it crashed at +0x7B5799.
/// Its frame reset would build the targets too.
const LIGHT: When = When::Start("the shaders and buffers of a light are chosen once, as the title starts");
const SHADOW_TEXTURE: When = When::Start("its shadow texture is made only as the title starts");

/// The scene the local lights' rays are traced in is made once (title+0x5B28160,
/// kept in title+0x84CEA58 and never made again): with 33 instance lists where
/// this setting is above low, with one at low. The setting itself is read again
/// at every frame reset (title+0x5B28110), and a pass that then takes it as on
/// reads past the one list (title+0x4EAB820). The value of the file is in the
/// title's first settings apply, before it has a graphics device. (Found by
/// vodka, f00685be.)
const LOCAL_SHADOW_SCENE: When = When::Start("the scene its rays are traced in is made once, as the title starts");

/// A value an option had in an earlier build and no longer offers, because the
/// title cannot take it: a file that still has it gets `now` instead.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Withdrawn {
    pub key: &'static str,
    pub value: f64,
    /// The text of the choice taken for it.
    pub now: &'static str,
    /// What the title does with the value.
    pub why: &'static str,
}

/// Options that are not offered for now: no row in the menu, no choice in the
/// launcher, and a value saved in the file is passed over and left in it. The
/// variable of such an option still works. (The launcher has the same list:
/// `play::HIDDEN`.)
/// `texture_memory`: its limits bring coarse textures and late objects with
/// them; back when it was tested more.
pub const HIDDEN: &[&str] = &["texture_memory"];

/// Whether the option `key` is not offered ([`HIDDEN`]).
pub fn hidden(key: &str) -> bool {
    HIDDEN.contains(&key)
}

/// The title multiplies each detail distance of a car by the bias + 1
/// (title+0x5518790). At -1 all of them are 0, and where it finds the nearest
/// one so it stores -1 for that car's own (title+0x1426EC0).
pub const WITHDRAWN: &[Withdrawn] = &[Withdrawn {
    key: "vehicle_lod_bias",
    value: -1.0,
    now: "-0.5",
    why: "it makes every detail distance of a car 0",
}];

/// Every option, in the order of the file and the menu. Left out of the
/// title's graphics, advanced graphics and video parts: what the layer's
/// presentation decides on this host (adapter and output, the other
/// resolutions, refresh rate, the window, triple buffering) and the HDR
/// fields (the layer's swap chain is not an HDR one).
pub const SETTINGS: &[Setting] = &[
    Setting {
        key: "language",
        page: Page::Picture,
        label: "Language",
        about: "Display language for the menu, performance overlay and advisor. Takes effect immediately.",
        target: Target::Language,
        choices: &[
            c("en", 0.0),
            c("de", 1.0),
            c("fr", 2.0),
            c("pl", 3.0),
            c("tr", 4.0),
            c("zh-CN", 5.0),
            c("zh-TW", 6.0),
            c("es", 7.0),
            c("pt-BR", 8.0),
        ],
        when: When::Now,
        env: Some("LARP_LANGUAGE"),
    },
    Setting {
        key: "resolution",
        page: Page::Picture,
        label: "Resolution",
        about: "Output size the title renders at: its window, its back buffers and the targets sized from the output (the render size is a part of it).",
        // video.resolutionFullscreen: frame_settings_fill_device_cfg copies
        // it into the device config and takes the mode of that size from
        // the title's own fixed list (these five sizes; one not in it
        // becomes a listed one there, while the frame resets take the
        // setting as it is). rdev_init makes the window and the back
        // buffers at the config's size, once; nothing makes the back
        // buffers again for a changed size.
        target: Target::OutputSize { width_at: 0x654, height_at: 0x658 },
        choices: &[
            c("3840x2160", size(3840, 2160)),
            c("2560x1440", size(2560, 1440)),
            c("1920x1080", size(1920, 1080)),
            c("1664x936", size(1664, 936)),
            c("1280x720", size(1280, 720)),
        ],
        when: When::Start("the title makes its window and back buffers at this size once, at start"),
        env: Some("LARP_RESOLUTION"),
    },
    Setting {
        key: "frame_rate",
        page: Page::Picture,
        label: "Frame-rate cap",
        about: "The most frames a second the game itself makes. Frame generation adds its pictures on top: 30 with 2x shows 60, 60 with 2x shows 120, 60 with 4x up to 240. If your PC makes more than 30, 60 answers your controls sooner.",
        // video.frameRateLimit: frame_settings_apply_display_q makes the
        // target interval and the game timer's least step from it at
        // every apply.
        target: field(0x660, Kind::U32),
        choices: &[c("30", 30.0), c("40", 40.0), c("60", 60.0)],
        when: When::Now,
        env: Some("LARP_FRAME_RATE"),
    },
    Setting {
        key: "real_frame_cap",
        page: Page::Picture,
        label: "Real frame cap",
        about: "A second cap on the frames the game itself makes, in steps of 1 and evenly spaced. The lower of the two caps counts. Set it to a rate your PC nearly always holds: frame generation then runs more evenly and the card has less to do. Goes best with auto 30: 15 or 20; auto 40: 20; auto 60: 20 or 30.",
        // Not through video.frameRateLimit, which also sets the least step of the game's clock.
        target: Target::RealFrameCap,
        choices: REAL_FRAME_CAP,
        when: When::Now,
        env: Some("LARP_REAL_FRAME_CAP"),
    },
    Setting {
        key: "upscaler",
        page: Page::Picture,
        label: "Upscaler",
        about: "What upscales the picture: NVIDIA DLSS, or AMD FSR (FSR 4 on the AMD cards that have it, else FSR 3.1) or Intel XeSS (any card, with libxess.dll in xess\\), in place of the title's own, which renders at two thirds of the output size (off), or at all of it and only smooths edges (taa native: no sharpening, no frame generation).",
        target: Target::Upscaler,
        choices: &[c("off", 0.0), c(TAA_NATIVE, 5.0), c("dlss", 1.0), c("fsr", 2.0), c("xess", 4.0)],
        when: When::Reset,
        env: Some("LARP_UPSCALER"),
    },
    Setting {
        key: "upscaler_mode",
        page: Page::Picture,
        label: "Upscaler mode",
        about: "Render size while DLSS or FSR upscales, each side as a part of the output's: native 1 (the upscaler only smooths edges: FSR native AA, DLAA), quality 0.667, balanced 0.58, performance 0.5, ultra performance 0.333, or a percentage between them, to the nearest multiple of 16 pixels.",
        target: Target::UpscalerScale,
        choices: RENDER_SCALE,
        when: When::Reset,
        env: Some("LARP_UPSCALER_SCALE"),
    },
    Setting {
        key: "upscaler_sharpening",
        page: Page::Picture,
        label: "Upscaler sharpening",
        about: "Sharpening of the upscaled picture: FSR's own under FSR, NVIDIA Image Scaling's under DLSS, none with the title's own upscaler. Above 1 a second pass adds more. The title's own sharpening never runs with an upscaler.",
        target: Target::Sharpening,
        choices: &[
            c("off", 0.0),
            c("0.1", 0.1),
            c("0.2", 0.2),
            c("0.3", 0.3),
            c("0.4", 0.4),
            c("0.5", 0.5),
            c("0.6", 0.6),
            c("0.7", 0.7),
            c("0.8", 0.8),
            c("0.9", 0.9),
            c("1", 1.0),
            c("1.25", 1.25),
            c("1.5", 1.5),
            c("1.75", 1.75),
            c("2", 2.0),
        ],
        when: When::Now,
        env: Some("LARP_SHARPENING"),
    },
    Setting {
        key: "exposure",
        page: Page::Picture,
        label: "Exposure (EV)",
        about: "Live brightness offset in EV for the finished picture (-2.0 to +2.0 EV). Works immediately without restarting.",
        target: Target::Exposure,
        choices: &[
            c("-2.0", -2.0),
            c("-1.5", -1.5),
            c("-1.0", -1.0),
            c("-0.75", -0.75),
            c("-0.5", -0.5),
            c("-0.25", -0.25),
            c("0.0", 0.0),
            c("+0.25", 0.25),
            c("+0.5", 0.5),
            c("+0.75", 0.75),
            c("+1.0", 1.0),
            c("+1.5", 1.5),
            c("+2.0", 2.0),
        ],
        when: When::Now,
        env: Some("LARP_EXPOSURE"),
    },
    Setting {
        key: "borderless",
        page: Page::Picture,
        label: "Borderless fullscreen",
        about: "The window as a borderless one over its whole monitor (on), or a window with its frame (off). Alt+Enter switches too.",
        target: Target::Borderless,
        choices: &[c("off", 0.0), c("on", 1.0)],
        when: When::Now,
        env: Some("LARP_BORDERLESS"),
    },
    Setting {
        key: "frame_generation",
        page: Page::Picture,
        label: "Frame generation",
        about: "Adds frames for smoother motion but delays controls. Auto 30, 40 or 60 aims for that many fps. 1.1x to 4x multiplies the game’s frame rate. Auto needs MVFG or FSR 3.1.6, the steps between 2x, 3x and 4x need MVFG. Use DLSS, FSR or XeSS upscaling. Choose XeSS frame generation in the launcher.",
        target: Target::FrameGeneration,
        // Pictures to each frame, or from 10 up the pictures a second to reach
        // (`larp_gpu::dlssfg::ask_rate`). In the order of the F10 menu's slider.
        choices: &[
            c("off", 0.0),
            c("auto 30", 30.0),
            c("auto 40", 40.0),
            c("auto 60", 60.0),
            c("1.1x", 0.1),
            c("1.2x", 0.2),
            c("1.3x", 0.3),
            c("1.4x", 0.4),
            c("1.5x", 0.5),
            c("1.6x", 0.6),
            c("1.7x", 0.7),
            c("1.8x", 0.8),
            c("1.9x", 0.9),
            c("2x", 1.0),
            c("2.1x", 1.1),
            c("2.2x", 1.2),
            c("2.3x", 1.3),
            c("2.4x", 1.4),
            c("2.5x", 1.5),
            c("2.6x", 1.6),
            c("2.7x", 1.7),
            c("2.8x", 1.8),
            c("2.9x", 1.9),
            c("3x", 2.0),
            c("3.1x", 2.1),
            c("3.2x", 2.2),
            c("3.3x", 2.3),
            c("3.4x", 2.4),
            c("3.5x", 2.5),
            c("3.6x", 2.6),
            c("3.7x", 2.7),
            c("3.8x", 2.8),
            c("3.9x", 2.9),
            c("4x", 3.0),
        ],
        when: When::Now,
        env: Some("LARP_FRAME_GENERATION"),
    },
    Setting {
        key: "frame_generator",
        page: Page::Picture,
        label: "Frame generator",
        about: "What generates the pictures between the title's frames: NVIDIA DLSS frame generation, AMD FSR's, or the layer's own (MVFG, from motion vectors, any card, up to 4x). Each works with either upscaler.",
        target: Target::FrameGenerator,
        choices: &[c("dlss", 1.0), c("fsr", 2.0), c("mvfg", 3.0), c("helixsr", 4.0)],
        when: When::Now,
        env: Some("LARP_FRAME_GENERATOR"),
    },
    Setting {
        key: "reflex",
        page: Page::Picture,
        label: "NVIDIA Reflex",
        about: "The driver starts each frame's game tick as late as the card can take the frame, so what the pad does shows sooner. Boost also holds the card at its highest clock. NVIDIA cards.",
        target: Target::Reflex,
        choices: &[c("off", 0.0), c("on", 1.0), c("boost", 2.0)],
        when: When::Now,
        env: Some("LARP_REFLEX"),
    },
    Setting {
        key: "antilag2",
        page: Page::Picture,
        label: "AMD Anti-Lag 2",
        about: "The driver starts each frame's game tick as late as the card can take the frame, so what the pad does shows sooner. AMD cards. Off by itself while frame generation runs.",
        target: Target::AntiLag2,
        choices: &[c("off", 0.0), c("on", 1.0)],
        when: When::Now,
        env: Some("LARP_ANTILAG2"),
    },
    Setting {
        key: "managed_loading",
        page: Page::Picture,
        label: "World loading first",
        about: "For processors with few threads: when the world loads too slowly, loading goes first for a while. Streets, buildings and people are then there in time more often, but the frame rate is lower. Off by default.",
        target: Target::ManagedLoading,
        choices: SWITCH,
        when: When::Now,
        env: Some("LARP_STREAM_MANAGED"),
    },
    Setting {
        key: "texture_detail",
        page: Page::Picture,
        label: "Texture detail",
        about: "If F9 shows VRAM is nearly full, lower streamed texture detail by 1–2 levels at all distances. Each step can save about 75% of the memory used by nearby textures that lose a level.",
        target: Target::TextureDetail,
        choices: &[c("full", 0.0), c("1 level down", 1.0), c("2 levels down", 2.0)],
        when: When::Now,
        env: Some("LARP_TEXTURE_DETAIL"),
    },
    Setting {
        key: "texture_memory",
        page: Page::Picture,
        label: "Texture memory",
        about: "A limit for the memory of the streamed textures' finer levels; off by default. auto: none until the card's memory runs short, then as much as fits; on a full card textures can get very coarse and objects come late. A number: never more; the farthest textures lose detail first. Models and other things that load are not limited by it.",
        target: Target::TextureMemory,
        choices: &[
            c("off", 0.0),
            c("auto", 1.0),
            c("400 MB", 400.0),
            c("600 MB", 600.0),
            c("800 MB", 800.0),
            c("1000 MB", 1000.0),
            c("1200 MB", 1200.0),
            c("1500 MB", 1500.0),
        ],
        when: When::Now,
        env: Some("LARP_TEXTURE_LIMIT"),
    },
    Setting {
        key: "first_person",
        page: Page::Picture,
        label: "First-person view",
        about: "The view from the character's eyes, on foot and driving (the title has it, no control of its reaches it). F7 switches it too. Game build 1.0.2.1 only.",
        target: Target::FirstPerson,
        choices: SWITCH,
        when: When::Now,
        env: Some("LARP_FIRST_PERSON"),
    },
    Setting {
        key: "field_of_view",
        page: Page::Picture,
        label: "Field of view",
        about: "How wide you see in third person, on foot and in a vehicle: degrees across on a 16:9 screen, on foot. 80 is the game's own view. Cutscenes, aiming, scopes and first person stay as they are. A wider view draws more and costs frame rate. Not yet confirmed in game. Game build 1.0.2.1 only.",
        target: Target::FieldOfView,
        choices: FIELD_OF_VIEW,
        when: When::Now,
        env: Some("LARP_FIELD_OF_VIEW"),
    },
    Setting {
        key: "darner_mouse",
        page: Page::Picture,
        label: "Mouse and keyboard (Darner)",
        about: "The mouse turns the camera 1:1 and keys come from bindings.ini (Darner's format). Click into the window to capture the mouse; F6 lets it go; [ and ] change the sensitivity. Off: the mouse turns the right stick as before.",
        target: Target::DarnerMouse,
        choices: SWITCH,
        when: When::Now,
        env: Some("LARP_MNK"),
    },
    Setting {
        key: "shader_notice",
        page: Page::Picture,
        label: "Shader notice",
        about: "A small notice at the right edge while shaders are compiled in play: when the picture waits for one or objects are missing until it is ready (needed), or also while they are compiled in the background (always).",
        target: Target::ShaderNotice,
        choices: &[c("off", 0.0), c("needed", 1.0), c("always", 2.0)],
        when: When::Now,
        env: Some("LARP_SHADER_NOTICE"),
    },
    Setting {
        key: "lighting",
        page: Page::Picture,
        label: "Lighting",
        about: "normal is the game's own ray-traced light; cards without ray tracing work it out with shaders, which takes more of their time. simple is a flat, even light that is faster and takes much less memory of the card. With nothing chosen a card with 6 GB or less of its own memory starts with simple, any other with normal.",
        target: Target::Lighting,
        // (`normal` is the default light chosen by the player, whatever the card; `default` leaves it to the card.)
        choices: &[c("normal", 0.0), c("simple", 1.0)],
        when: LIGHT,
        env: Some("LARP_SCREEN_PROBES_LIGHT"),
    },
    Setting {
        key: "draw_scale",
        page: Page::Picture,
        label: "Draw distance scale",
        about: "Scales object and grass detail distances and raises small-object culling below 100% to cut CPU draw calls live. Explicit detail overrides still win.",
        target: Target::DrawScale,
        choices: DRAW_SCALE,
        when: When::Now,
        env: Some("LARP_DRAW_SCALE"),
    },
    Setting {
        key: "crowd_density",
        page: Page::Picture,
        label: "Crowd density",
        about: "Scales ambient pedestrian and scenario spawn density live (0% to 150%) to reduce AI, skinning, and draw CPU load in busy areas. Game build 1.0.2.1 only.",
        target: Target::CrowdDensity,
        choices: DENSITY_SCALE,
        when: When::Now,
        env: Some("LARP_CROWD_DENSITY"),
    },
    Setting {
        key: "traffic_density",
        page: Page::Picture,
        label: "Traffic density",
        about: "Scales road and parked vehicle spawn density live (0% to 150%) to reduce simulation and draw CPU load. Game build 1.0.2.1 only.",
        target: Target::TrafficDensity,
        choices: DENSITY_SCALE,
        when: When::Now,
        env: Some("LARP_TRAFFIC_DENSITY"),
    },
    Setting {
        key: "scaling_mode",
        page: Page::Picture,
        label: "Render scale (title's)",
        about: "Changes nothing for now: the title's own upscaler always renders at two thirds of the output size, DLSS, FSR and XeSS by the upscaler mode. No row in the menu.",
        // advancedGraphics.scalingMode: frame_render_ratio_by_mode_q.
        target: field(0x594, Kind::I32),
        choices: &[
            c("1/1", 0.0),
            c("1/2", 1.0),
            c("2/3", 2.0),
            c("3/4", 3.0),
            c("4/5", 4.0),
            c("5/6", 5.0),
            c("7/8", 6.0),
            c("9/10", 7.0),
            c("11/12", 8.0),
            c("14/15", 9.0),
            c("29/30", 10.0),
        ],
        when: When::Reset,
        env: None,
    },
    Setting {
        key: "taa",
        page: Page::Picture,
        label: "Temporal anti-aliasing",
        about: "The title's temporal anti-aliasing: 0 turns it off, above 0 on (1 is the title's default; automatically 0 when DLSS, FSR, or DittoSR is active unless overridden here or by LARP_KEEP_GAME_TAA=1).",
        // graphics.taa: frame_settings_apply_sharpen_taa_fsr (> 0, == 1).
        target: field(0x4CC, Kind::I32),
        choices: &[c("0", 0.0), c("1", 1.0), c("2", 2.0)],
        when: When::Reset,
        env: None,
    },
    Setting {
        key: "motion_blur",
        page: Page::Picture,
        label: "Motion blur",
        about: "The title's motion blur.",
        // advancedGraphics.motionBlur: frame_settings_apply_motion_blur.
        target: field(0x56C, Kind::Bool),
        choices: SWITCH,
        when: When::Reset,
        env: None,
    },
    Setting {
        key: "motion_blur_limit",
        page: Page::Picture,
        label: "Motion blur limit",
        about: "Longest blur, the limit of the motion blur's length (the title's default is 16).",
        // advancedGraphics.motionBlurLimit: read every frame by
        // frame_settings_apply_motion_blur.
        target: field(0x570, Kind::F32),
        choices: &[c("4", 4.0), c("8", 8.0), c("12", 12.0), c("16", 16.0), c("24", 24.0), c("32", 32.0)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "motion_blur_scale",
        page: Page::Picture,
        label: "Motion blur scale",
        about: "Strength of the motion blur, a factor on its length (the title's default is 1).",
        target: field(0x574, Kind::F32),
        choices: &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "vignette",
        page: Page::Picture,
        label: "Vignette",
        about: "The darkened corners and edges of the picture, also when aiming or moving fast. Off removes them. Game build 1.0.2.1 only.",
        target: Target::Vignette,
        choices: SWITCH,
        when: When::Now,
        env: None,
    },
    Setting {
        key: "film_grain",
        page: Page::Picture,
        label: "Film grain",
        about: "The fine noise the title lays over the picture. Off removes it. Not yet confirmed in game. Game build 1.0.2.1 only.",
        target: Target::FilmGrain,
        choices: SWITCH,
        when: When::Now,
        env: None,
    },
    Setting {
        key: "lens_flares",
        page: Page::Picture,
        label: "Lens flares",
        about: "The flares bright lights and the sun leave on the lens. Off removes them. Not yet confirmed in game. Game build 1.0.2.1 only.",
        target: Target::LensFlares,
        choices: SWITCH,
        when: When::Now,
        env: None,
    },
    Setting {
        key: "gamma",
        page: Page::Picture,
        label: "Gamma",
        about: "The picture's gamma, 2.4 at the title's default of 15 (gamma x 0.0533 + 1.6).",
        // graphics.gamma: frame_render_settings_init_q at the renderer's
        // start, and frame_settings_listener_gamma_q, a listener of the
        // settings manager's, at every apply that changes it.
        target: field(0x490, Kind::U32),
        choices: &[
            c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0), c("4", 4.0), c("5", 5.0), c("6", 6.0), c("7", 7.0),
            c("8", 8.0), c("9", 9.0), c("10", 10.0), c("11", 11.0), c("12", 12.0), c("13", 13.0), c("14", 14.0),
            c("15", 15.0), c("16", 16.0), c("17", 17.0), c("18", 18.0), c("19", 19.0), c("20", 20.0), c("21", 21.0),
            c("22", 22.0), c("23", 23.0), c("24", 24.0), c("25", 25.0), c("26", 26.0), c("27", 27.0), c("28", 28.0),
            c("29", 29.0), c("30", 30.0),
        ],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "sync_interval",
        page: Page::Picture,
        label: "Sync interval",
        about: "Display refreshes a frame; it sets the frame rate only while the frame-rate cap is 0.",
        // video.vSync: frame_settings_target_fps.
        target: field(0x664, Kind::U32),
        choices: &[c("1", 1.0), c("2", 2.0), c("3", 3.0), c("4", 4.0)],
        when: When::Reset,
        env: None,
    },
    // The layer's own; first of the menu's "Quality" under "Advanced", until it is known how it does on players' PCs.
    Setting {
        key: "camera_reprojection",
        page: Page::Untested,
        label: "Camera reprojection (MVFG)",
        about: "Turns each picture frame generation shows with the mouse's newest motion, so looking around feels quicker. The mouse only, not the pad. Needs MVFG at Auto or a step such as 1.5x. The higher, the quicker it feels in fast turns, and the more the picture's edges are stretched there.",
        target: Target::CameraReprojection,
        choices: &[c("off", 0.0), c("low", 1.0), c("medium", 2.0), c("high", 3.0)],
        when: When::Now,
        env: Some("LARP_CAMERA_REPROJECTION"),
    },
    Setting {
        key: "turning_rate",
        page: Page::Untested,
        label: "Turning rate (experimental)",
        about: "How many pictures a second are shown while you turn the camera, in percent of your screen's refresh rate. Between those of frame generation the last one is shown again, turned on with the mouse: only the turn is smoother, not what moves by itself. Needs camera reprojection, and the separate queue for frame generation. It goes lower by itself where the graphics card cannot keep up.",
        target: Target::TurningRate,
        choices: &[c("off", 0.0), c("40%", 40.0), c("45%", 45.0), c("50%", 50.0), c("55%", 55.0), c("60%", 60.0), c("65%", 65.0), c("70%", 70.0), c("75%", 75.0), c("80%", 80.0), c("85%", 85.0), c("90%", 90.0), c("95%", 95.0), c("100%", 100.0)],
        when: When::Now,
        env: Some("LARP_TURNING_RATE"),
    },
    Setting {
        key: "small_turns",
        page: Page::Untested,
        label: "Match small turns while aiming (experimental)",
        about: "While you aim a weapon each picture is turned with your newest mouse movement right before it is shown, so small turns, slow or quick, go with your hand. Looking around without aiming stays as it is. Mouse only. Needs camera reprojection, and the separate queue for frame generation.",
        target: Target::SmallTurns,
        choices: &[c("off", 0.0), c("on", 1.0)],
        when: When::Now,
        env: Some("LARP_SMALL_TURNS"),
    },
    Setting {
        key: "late_start",
        page: Page::Untested,
        label: "Shorter input delay (experimental)",
        about: "Each frame of the game begins as late as the graphics card can take it, so the mouse, keys and pad in it are newer. It follows your frame rate by itself, with no cap to set. Helps where the graphics card is the limit; does nothing where the processor is, or with a real frame cap.",
        target: Target::LateStart,
        choices: &[c("off", 0.0), c("on", 1.0)],
        when: When::Now,
        env: Some("LARP_LATE_START"),
    },
    untested("desired_fps", "Desired frame rate", "The game stores this target separately from the frame rate cap. No game code was found that uses this setting.", 0x49c, Kind::U32, &[c("30", 30.0), c("40", 40.0), c("60", 60.0)], When::Now),
    untested("directional_shadow_quality", "Sun shadow quality", "How sharp and detailed shadows from the sun are, such as those of buildings, trees and people.", 0x4a0, Kind::I32, QUALITY, When::Reset),
    untested("global_illumination_quality", "Global illumination quality", "Controls how light bounces between surfaces. Lower it to ease GPU load and save memory.", 0x4a8, Kind::I32, QUALITY, When::Reset),
    untested("graphics_quality_preset", "Graphics quality preset", "This is the game’s graphics preset number. No game code was found that uses this setting.", 0x4ac, Kind::F32, &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0)], When::Now),
    untested("lighting_quality", "Lighting quality", "How finely light and shade are worked out on surfaces such as walls, roads and cars.", 0x4b4, Kind::I32, QUALITY, When::Now),
    untested("local_shadow_quality", "Local shadow quality", "Controls how detailed shadows from lights like street lamps look. Lower it if VRAM is tight.", 0x4b8, Kind::I32, QUALITY, When::Reset),
    untested("mirror_quality", "Mirror quality", "How sharp the picture in mirrors looks. It only matters when a mirror is in view.", 0x4bc, Kind::I32, QUALITY, When::Reset),
    untested("particle_quality", "Particle quality", "How detailed effects such as smoke, sparks and dust look.", 0x4c0, Kind::I32, QUALITY, When::Now),
    untested("reflection_quality", "Reflection quality", "How clear reflections look on shiny surfaces such as cars, windows and wet roads.", 0x4c4, Kind::I32, QUALITY, When::Reset),
    untested("subsurface_scatter_quality", "Subsurface scattering", "Controls how light spreads just beneath surfaces such as skin.", 0x4c8, Kind::I32, QUALITY, When::Reset),
    untested("tessellation", "Tessellation", "Splits surfaces into smaller triangles to show finer shapes.", 0x4d0, Kind::I32, QUALITY, When::Now),
    untested("texture_quality", "Texture quality", "No game code was found that uses this setting. For sharper textures, use Texture detail.", 0x4d4, Kind::I32, QUALITY, When::Now),
    untested("volumetrics_quality", "Fog and light shafts", "How smooth and detailed fog and shafts of light look.", 0x4d8, Kind::I32, QUALITY, When::Now),
    untested("water_quality", "Water quality", "How detailed the sea, rivers and pools look overall. It only matters when water is in view.", 0x4dc, Kind::I32, QUALITY, When::Now),
    untested("async_compute_enabled", "Asynchronous compute", "Lets the title run work on its asynchronous compute queue.", 0x4f0, Kind::Bool, SWITCH, When::Now),
    untested("alpha_transmission", "Glass blur", "Quality of the blur behind glass, and how large a pane must be on screen to have it.", 0x4f4, Kind::I32, QUALITY, When::Now),
    untested("bvh_quality", "Ray-tracing structure quality", "Controls how the game groups objects to check what a ray hits.", 0x4f8, Kind::I32, QUALITY, When::Now),
    untested("damage_models_enabled", "Damage models", "Damage models of vehicles and objects.", 0x4fc, Kind::Bool, SWITCH, When::Now),
    untested("decal_quality", "Decal quality", "How detailed marks on surfaces look, such as bullet holes and dirt.", 0x500, Kind::I32, QUALITY, When::Now),
    untested("decoration_resolution_shift", "Decoration texture shift", "Resolution of decoration textures, as a power-of-two shift down.", 0x504, Kind::I32, &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0)], When::Reset),
    untested("deepsurface_quality", "Deep surface quality", "How detailed footprints and tire tracks look in soft ground such as sand and mud.", 0x508, Kind::I32, QUALITY, When::Reset),
    untested("directional_screen_space_shadow_quality", "Sun screen-space shadows", "Controls the detail of sun shadows calculated from what’s visible on screen.", 0x50c, Kind::F32, &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0)], When::Now),
    untested("fur_display_quality", "Fur display quality", "How detailed the fur of animals looks up close.", 0x514, Kind::I32, QUALITY, When::Now),
    untested("grass_lod", "Grass detail distance", "How far away grass stays detailed. Lower it to draw less grass in the distance.", 0x518, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("hair_gpu_memory_budget", "Hair memory budget", "Memory budget of hair on the card.", 0x51c, Kind::I32, QUALITY, When::Now),
    untested("hair_simulation_quality", "Hair simulation quality", "How detailed the movement of hair is, for example in the wind.", 0x520, Kind::I32, QUALITY, When::Now),
    untested("lod_scale", "Object detail distance", "How far away objects keep their detail. Lower it to draw less in busy scenes.", 0x524, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("tex_lod_scale_global", "Texture distance, all", "How far away textures stay sharp across the whole scene.", 0x528, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("tex_lod_scale_mat_high", "Texture distance, high mat.", "How far away textures stay sharp on high-detail materials.", 0x52c, Kind::F32, &[c("0.0625", 0.0625), c("0.125", 0.125), c("0.1875", 0.1875), c("0.25", 0.25), c("0.375", 0.375), c("0.5", 0.5), c("1", 1.0)], When::Now),
    untested("tex_lod_scale_mat_med", "Texture distance, medium mat.", "How far away textures stay sharp on medium-detail materials.", 0x530, Kind::F32, &[c("0.125", 0.125), c("0.25", 0.25), c("0.375", 0.375), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("2", 2.0)], When::Now),
    untested("tex_lod_scale_mat_low", "Texture distance, low mat.", "How far away textures stay sharp on low-detail materials.", 0x534, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("tex_lod_scale_buildings", "Texture distance, buildings", "How far away textures stay sharp on buildings.", 0x538, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("tex_lod_scale_objects", "Texture distance, objects", "How far away textures stay sharp on objects.", 0x53c, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("tex_lod_scale_hd", "Texture distance, HD models", "How far away textures stay sharp on high-detail models.", 0x540, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("tex_lod_scale_orphan_hd", "Texture distance, lone HD", "How far away textures stay sharp on high-detail models without a parent.", 0x544, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("tex_lod_scale_lod", "Texture distance, distant", "How far away textures stay sharp on distant models.", 0x548, Kind::F32, &[c("0.5", 0.5), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("3", 3.0), c("4", 4.0), c("8", 8.0)], When::Now),
    untested("tex_lod_scale_slod1", "Texture distance, far 1", "How far away textures stay sharp on distant models at level 1.", 0x54c, Kind::F32, &[c("1", 1.0), c("2", 2.0), c("3", 3.0), c("4", 4.0), c("6", 6.0), c("8", 8.0), c("16", 16.0)], When::Now),
    untested("tex_lod_scale_slod2", "Texture distance, far 2", "How far away textures stay sharp on distant models at level 2.", 0x550, Kind::F32, &[c("2", 2.0), c("4", 4.0), c("6", 6.0), c("8", 8.0), c("12", 12.0), c("16", 16.0), c("32", 32.0)], When::Now),
    untested("tex_lod_scale_slod3", "Texture distance, far 3", "How far away textures stay sharp on distant models at level 3.", 0x554, Kind::F32, &[c("4", 4.0), c("8", 8.0), c("12", 12.0), c("16", 16.0), c("24", 24.0), c("32", 32.0), c("64", 64.0)], When::Now),
    untested("tex_lod_scale_slod4", "Texture distance, far 4", "How far away textures stay sharp on distant models at level 4.", 0x558, Kind::F32, &[c("8", 8.0), c("16", 16.0), c("24", 24.0), c("32", 32.0), c("48", 48.0), c("64", 64.0), c("128", 128.0)], When::Now),
    untested("small_cull_threshold", "Small object cull size", "Objects smaller than this are skipped. Raise it to draw fewer small objects.", 0x55c, Kind::F32, &[c("0", 0.0), c("0.5", 0.5), c("1", 1.0), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("max_tex_upgrades_per_frame", "Texture upgrades a frame", "Limits how many textures can gain detail in a single frame as they load.", 0x560, Kind::I32, &[c("1", 1.0), c("2", 2.0), c("5", 5.0), c("10", 10.0), c("20", 20.0), c("40", 40.0)], When::Now),
    untested("texture_streaming_quality", "Texture streaming quality", "Controls the quality of textures loaded as you move around.", 0x564, Kind::I32, QUALITY, When::Now),
    untested("lens_flares_screen_res_div_exponent", "Lens flare resolution shift", "Resolution of lens flares, as a power-of-two division of the screen.", 0x568, Kind::I32, &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0), c("4", 4.0)], When::Now),
    untested("ped_max_texture_quality", "People texture limit", "Limits how sharp textures can look on people.", 0x57c, Kind::I32, QUALITY, When::Now),
    untested("ped_prop_max_texture_quality", "People props texture limit", "Limits how sharp textures can look on items people carry.", 0x580, Kind::I32, QUALITY, When::Now),
    untested("pom_quality", "Parallax occlusion quality", "Makes bumps and grooves in flat textures look deeper using parallax.", 0x584, Kind::I32, QUALITY, When::Now),
    untested("rt_directional_shadows", "Ray-traced sun shadows", "Ray-traced shadows of the sun. Stays at low on a card without ray tracing.", 0x588, Kind::I32, QUALITY, When::Now),
    untested("rt_local_shadows", "Ray-traced local shadows", "Ray-traced shadows of local lights.", 0x58c, Kind::I32, QUALITY, LOCAL_SHADOW_SCENE),
    untested("rt_lod_light_shadows", "Ray-traced distant lights", "Ray-traced shadows of distant lights.", 0x590, Kind::Bool, SWITCH, When::Now),
    untested("rt_dynamic_shadows", "Ray-traced moving shadows", "Ray-traced shadows of moving objects.", 0x591, Kind::Bool, SWITCH, When::Now),
    untested("shadow_alpha_shadow_quality", "See-through shadow quality", "How detailed the shadows of see-through surfaces such as glass are.", 0x59c, Kind::I32, QUALITY, When::Now),
    untested("shadow_alpha_tinted_shadows", "Tinted see-through shadows", "Lets see-through surfaces cast colored shadows.", 0x5a0, Kind::Bool, SWITCH, SHADOW_TEXTURE),
    untested("shadow_grass_shadows", "Grass shadows", "How detailed the small shadows between blades of grass are.", 0x5a4, Kind::I32, QUALITY, When::Now),
    untested("shadow_long_shadows", "Long shadows", "Lets shadows stretch farther across the ground.", 0x5a8, Kind::Bool, SWITCH, When::Now),
    untested("shadow_particle_shadows", "Particle shadows", "Lets particles cast shadows.", 0x5a9, Kind::Bool, SWITCH, SHADOW_TEXTURE),
    untested("shadow_soft_shadows", "Soft shadows", "Softens the edges of shadows.", 0x5ac, Kind::I32, QUALITY, When::Reset),
    untested("sharpen_intensity", "Sharpening strength (adv.)", "This is a second sharpening control in advanced settings. No game code was found that uses this setting.", 0x5b4, Kind::F32, &[c("0", 0.0), c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.25", 1.25), c("1.5", 1.5), c("2", 2.0)], When::Now),
    untested("ssro_sample_count", "Screen-space samples", "Samples of the screen-space reflection and occlusion.", 0x5b8, Kind::I32, &[c("1", 1.0), c("2", 2.0), c("4", 4.0), c("8", 8.0)], When::Now),
    untested("transfer_queues_enabled", "Transfer queues", "Lets the title use its transfer queues.", 0x5c4, Kind::Bool, SWITCH, When::Now),
    untested("tree_quality", "Tree quality", "How detailed trees look, including their leaves and branches.", 0x5c8, Kind::I32, QUALITY, When::Now),
    untested("tree_tessellation_enabled", "Tree tessellation", "Splits tree surfaces into smaller triangles for finer shapes.", 0x5cc, Kind::Bool, SWITCH, When::Now),
    untested("imposter_quality", "Imposter quality", "Controls the detail of flat images that stand in for distant objects.", 0x5d0, Kind::I32, QUALITY, When::Now),
    untested("vehicle_lod_bias", "Vehicle detail bias", "Higher values keep vehicles detailed farther away. At 0 the usual distances apply.", 0x5d4, Kind::F32, &[c("-0.5", -0.5), c("0", 0.0), c("0.5", 0.5), c("1", 1.0)], When::Now),
    untested("vehicle_max_texture_quality", "Vehicle texture limit", "Limits how sharp textures can look on vehicles.", 0x5d8, Kind::I32, QUALITY, When::Now),
    untested("vehicle_hd_count", "High-detail vehicles", "Vehicles in high detail at once.", 0x5dc, Kind::I32, &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0), c("4", 4.0), c("6", 6.0), c("8", 8.0)], When::Now),
    untested("volumetrics_lighting_quality", "Volumetric lighting quality", "How finely light is worked out inside fog and light shafts.", 0x5e0, Kind::I32, QUALITY, When::Reset),
    untested("volumetrics_raymarch_resolution_unclamped", "Volumetric full resolution", "Ray marching of volumetric effects at an unclamped resolution.", 0x5e8, Kind::Bool, SWITCH, When::Reset),
    untested("water_lighting_quality", "Water lighting quality", "How detailed light on water looks, such as the glint of the sun.", 0x5ec, Kind::I32, QUALITY, When::Reset),
    untested("water_reflection_res_x", "Water reflection width", "Width of the water reflection.", 0x5f0, Kind::I32, &[c("256", 256.0), c("512", 512.0), c("1024", 1024.0), c("2048", 2048.0)], When::Now),
    untested("water_reflection_res_y", "Water reflection height", "Height of the water reflection.", 0x5f4, Kind::I32, &[c("128", 128.0), c("256", 256.0), c("512", 512.0), c("1024", 1024.0)], When::Now),
    untested("water_reflection_ssr", "Water screen-space reflection", "Uses what’s visible on screen to draw reflections on water.", 0x5f8, Kind::Bool, SWITCH, When::Now),
    untested("water_simulation_quality", "Water simulation quality", "How detailed the movement of water is, such as ripples.", 0x604, Kind::I32, QUALITY, When::Reset),
    untested("water_surface_wave_sim_quality", "Water wave simulation", "How detailed waves on the surface of the water look.", 0x608, Kind::I32, QUALITY, When::Now),
    untested("water_tessellation_quality", "Water tessellation", "Controls how finely the water surface is divided into triangles.", 0x60c, Kind::I32, QUALITY, When::Now),
    untested("weapon_max_texture_quality", "Weapon texture limit", "Limits how sharp textures can look on weapons.", 0x610, Kind::I32, QUALITY, When::Now),
    untested("world_height_shadow_quality", "Height-map shadow quality", "Controls the detail of shadows calculated from the terrain height map.", 0x614, Kind::F32, &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0)], When::Now),
    untested("map_msaa", "Map multisampling", "Smooths jagged edges on the map by taking several samples per pixel.", 0x618, Kind::Bool, SWITCH, When::Now),
    untested("vrs_enabled", "Variable-rate shading", "Lets the GPU shade some parts of the picture in less detail than others.", 0x619, Kind::Bool, SWITCH, When::Now),
    untested("timecycle_quality", "Time-of-day quality", "Sets the detail of effects that change with the time of day.", 0x61c, Kind::I32, QUALITY, When::Now),
    untested("manual_mip_bias", "Texture level bias", "Texture level bias added by hand (below 0 sharper, above 0 blurrier).", 0x620, Kind::F32, &[c("-2", -2.0), c("-1", -1.0), c("-0.5", -0.5), c("0", 0.0), c("0.5", 0.5), c("1", 1.0)], When::Now),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// The two whose texture the title makes only with one of them on wait for the
    /// next start; the shadow settings it takes in play stay so.
    #[test]
    fn shadows_with_a_texture_of_their_own_wait_for_the_next_start() {
        let when = |key: &str| SETTINGS.iter().find(|s| s.key == key).expect(key).when;
        for key in ["shadow_particle_shadows", "shadow_alpha_tinted_shadows"] {
            assert!(matches!(when(key), When::Start(_)), "{key}");
        }
        for key in ["shadow_grass_shadows", "shadow_long_shadows", "directional_screen_space_shadow_quality"] {
            assert_eq!(when(key), When::Now, "{key}");
        }
    }

    /// Up or down: the scene has the instance lists of the value the title started with.
    #[test]
    fn ray_traced_local_shadows_wait_for_the_next_start() {
        let when = |key: &str| SETTINGS.iter().find(|s| s.key == key).expect(key).when;
        assert_eq!(when("rt_local_shadows"), LOCAL_SHADOW_SCENE);
        assert_eq!(when("rt_directional_shadows"), When::Now);
    }
}

#[cfg(test)]
mod table_tests {
    use super::*;

    fn setting(key: &str) -> &'static Setting {
        SETTINGS.iter().find(|s| s.key == key).unwrap_or_else(|| panic!("no setting {key}"))
    }

    #[test]
    fn keys_are_unique_and_well_formed() {
        let mut seen = Vec::new();
        for s in SETTINGS {
            assert!(!seen.contains(&s.key), "{} twice", s.key);
            seen.push(s.key);
            assert!(
                !s.key.is_empty()
                    && s.key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
                "{} is not an ini key",
                s.key
            );
            assert!(!s.label.is_empty() && !s.about.is_empty(), "{} needs its words", s.key);
            assert!(!s.choices.is_empty(), "{} offers nothing", s.key);
            let mut texts = Vec::new();
            for choice in s.choices {
                assert!(!texts.contains(&choice.text), "{}: {} twice", s.key, choice.text);
                texts.push(choice.text);
                assert!(choice.value.is_finite(), "{}: {} is not a number", s.key, choice.text);
                // `default` is the file's word for leaving the title's (or the layer's) value;
                // no choice may also be called that, or the two could not be told apart.
                assert_ne!(choice.text, "default", "{}", s.key);
            }
        }
    }

    #[test]
    fn field_offsets_lie_in_the_block_and_do_not_overlap() {
        let width = |kind: Kind| match kind {
            Kind::Bool => 1,
            Kind::U32 | Kind::I32 | Kind::F32 => 4,
        };
        let mut ranges: Vec<(usize, usize, &str)> = Vec::new();
        for s in SETTINGS {
            match s.target {
                Target::Field { at, kind } => ranges.push((at, at + width(kind), s.key)),
                Target::OutputSize { width_at, height_at } => {
                    assert_ne!(width_at, height_at, "{}", s.key);
                    ranges.push((width_at, width_at + 4, s.key));
                    ranges.push((height_at, height_at + 4, s.key));
                }
                _ => {}
            }
        }
        assert!(!ranges.is_empty());
        for &(start, end, key) in &ranges {
            assert!(end <= BLOCK_SIZE, "{key} at {start:#x}..{end:#x} is past the block");
        }
        ranges.sort_unstable();
        for pair in ranges.windows(2) {
            assert!(
                pair[0].1 <= pair[1].0,
                "{} ({:#x}..{:#x}) overlaps {} ({:#x}..{:#x})",
                pair[0].2,
                pair[0].0,
                pair[0].1,
                pair[1].2,
                pair[1].0,
                pair[1].1
            );
        }
    }

    #[test]
    fn env_vars_are_unique_and_the_layer_defaults_are_named() {
        let mut vars = Vec::new();
        for s in SETTINGS {
            if let Some(var) = s.env {
                assert!(var.starts_with("LARP_"), "{}: {var}", s.key);
                assert!(!vars.contains(&var), "{var} sets two options");
                vars.push(var);
            }
            // A title field's default is the title's own value (nothing to name); every one of
            // the layer's own options must say what its default does, for the file and the menu.
            match s.target {
                Target::Field { .. } | Target::OutputSize { .. } => {
                    assert_eq!(s.target.layer_default(), None, "{}", s.key)
                }
                _ => assert!(
                    s.target.layer_default().is_some_and(|d| !d.is_empty()),
                    "{} does not name its layer default",
                    s.key
                ),
            }
        }
    }

    #[test]
    fn a_size_survives_being_one_number() {
        for (w, h) in [(3840, 2160), (2560, 1440), (1920, 1080), (1280, 720), (0, 0), (65535, 65535)] {
            assert_eq!(size_of(size(w, h)), (w, h));
        }
        // The resolution choices' texts are the sizes their values hold.
        for choice in setting("resolution").choices {
            let (w, h) = size_of(choice.value);
            assert_eq!(choice.text, format!("{w}x{h}"));
        }
    }

    /// The title multiplies its distances by these (a car's by the bias + 1): none may be 0 or less.
    #[test]
    fn no_choice_makes_a_detail_distance_zero() {
        for c in setting("vehicle_lod_bias").choices {
            assert!(c.value + 1.0 > 0.0, "vehicle_lod_bias {}", c.text);
        }
        for s in SETTINGS.iter().filter(|s| {
            matches!(s.key, "lod_scale" | "grass_lod" | "draw_scale") || s.key.starts_with("tex_lod_scale_")
        }) {
            assert!(s.choices.iter().all(|c| c.value > 0.0), "{}", s.key);
        }
    }

    #[test]
    fn a_withdrawn_value_is_not_offered_and_has_a_choice_in_its_place() {
        for w in WITHDRAWN {
            let choices = setting(w.key).choices;
            assert!(choices.iter().all(|c| c.value != w.value), "{} {}", w.key, w.value);
            assert!(choices.iter().any(|c| c.text == w.now), "{} {}", w.key, w.now);
        }
    }

    #[test]
    fn the_scales_run_the_way_their_names_say() {
        // Upscaler modes, sharpest first: each renders fewer pixels than the one before.
        let modes = setting("upscaler_mode").choices;
        assert!(modes.windows(2).all(|w| w[0].value > w[1].value));
        let named: Vec<(&str, f64)> = modes.iter().filter(|c| is_mode(c)).map(|c| (c.text, c.value)).collect();
        // (Quality is the title's two thirds, not 0.67.)
        assert_eq!(named, [("native", 1.0), ("quality", 2.0 / 3.0), ("balanced", 0.58), ("performance", 0.5), ("ultra performance", 1.0 / 3.0)]);
        // Every whole percentage once, by its mode's name where it is one's.
        assert_eq!(modes.iter().rev().map(render_percent).collect::<Vec<_>>(), RENDER_PERCENTS.collect::<Vec<_>>());
        for n in RENDER_PERCENTS {
            let c = &modes[render_choice(n).expect("a choice")];
            assert!(is_mode(c) || c.text == format!("{n}%") && c.value == f64::from(n) / 100.0, "{n}");
        }
        assert_eq!((render_choice(32), render_choice(101)), (None, None));

        // Texture detail: full, then levels down, in order.
        let textures = setting("texture_detail").choices;
        assert_eq!(
            textures.iter().map(|c| (c.text, c.value)).collect::<Vec<_>>(),
            [("full", 0.0), ("1 level down", 1.0), ("2 levels down", 2.0)]
        );

        // The world-load scales rise step by step and pass through 100% = the title's own.
        for key in ["draw_scale", "crowd_density", "traffic_density"] {
            let choices = setting(key).choices;
            assert!(choices.windows(2).all(|w| w[0].value < w[1].value), "{key}");
            let full = choices.iter().find(|c| c.text == "100%").expect("100% is offered");
            assert_eq!(full.value, 1.0, "{key}");
        }
        // The view's width: from 70 degrees in steps of 5, the title's own among them.
        let view = setting("field_of_view");
        assert_eq!(view.choices.iter().map(|c| c.value).collect::<Vec<_>>(), (14..=21).map(|n| f64::from(n) * 5.0).collect::<Vec<_>>());
        assert!(view.choices.iter().all(|c| c.text == c.value.to_string()));
        assert_eq!(view.target.layer_default(), Some("80"));
        assert_eq!(OWN_VIEW, 80.0);
    }
}
