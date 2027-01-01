//! Every setting of the window, once: where it is, and the plain words a player finds it by. The
//! search box, the pages' rows, the popouts and the side panel's pins all read this list.

/// A text: a key of `texts`, or its own in Spanish, Portuguese and English.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Name {
    Key(&'static str),
    Own(&'static str, &'static str, &'static str),
}
use Name::{Key, Own};

/// How a setting is changed in a row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// One of the choices the launcher makes for its key.
    Pick,
    Flip,
    Exposure,
    Volume,
    /// MVFG's rate, a row of its own.
    Rate,
    /// Something it does, with the button's text.
    Do(Name),
    /// A place: a press goes there.
    Go,
}

impl Entry {
    /// Whether it can stand on the side panel: what has a value of its own there.
    pub fn pins(&self) -> bool {
        matches!(self.kind, Kind::Pick | Kind::Flip | Kind::Exposure | Kind::Rate) || matches!(self.id, "render_size" | "real_frame_cap" | "extra")
    }
}

/// The popouts, each opened by a row of its page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum More {
    Stutter,
    Fine,
    /// The game's files and the parts that go with it.
    Files,
    Testers,
    /// The versions kept to go back to.
    Back,
    /// What is new in the launcher itself.
    Notes,
}

/// The group a setting is in, as its page names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    Quick,
    Screen,
    Speed,
    World,
    Card,
    Install,
    Start,
    Folders,
    Updates,
    Wrong,
    Share,
    Launcher,
    Testers,
    PlayWith,
    Pad,
    Keys,
    Achievements,
    Community,
    Bar,
}

impl Group {
    pub fn name(self) -> Name {
        match self {
            Self::Quick => Key("profiles"),
            Self::Screen => Own("Pantalla", "Tela", "Screen"),
            Self::Speed => Own("Velocidad y nitidez", "Velocidade e nitidez", "Speed and sharpness"),
            Self::World => Own("Mundo", "Mundo", "World"),
            Self::Card => Own("Tarjeta y procesador", "Placa e processador", "Card and processor"),
            Self::Install => Own("Tu instalación", "Sua instalação", "Your install"),
            Self::Start => Own("Inicio y juego", "Início e jogo", "Start and play"),
            Self::Folders => Own("Carpetas y caché", "Pastas e cache", "Folders and cache"),
            Self::Updates => Key("t_update"),
            Self::Wrong => Own("¿Algo va mal?", "Algo errado?", "Something wrong?"),
            Self::Share => Own("Compartir", "Compartilhar", "Share"),
            Self::Launcher => Key("grp_launcher"),
            Self::Testers => Own("Para quienes prueban", "Para quem testa", "For testers"),
            Self::PlayWith => Own("Jugar con", "Jogar com", "Play with"),
            Self::Pad => Key("grp_pad"),
            Self::Keys => Own("Teclado y ratón", "Teclado e mouse", "Keyboard and mouse"),
            Self::Achievements => Own("Logros", "Conquistas", "Achievements"),
            Self::Community => Own("Comunidad", "Comunidade", "Community"),
            Self::Bar => Own("Panel lateral", "Painel lateral", "Side panel"),
        }
    }
}

#[derive(Debug)]
pub struct Entry {
    /// The setting's key in `launcher.ini`, or a name of its own.
    pub id: &'static str,
    pub name: Name,
    /// A key of `texts`, or empty.
    pub note: &'static str,
    /// The page it is on.
    pub page: usize,
    pub group: Group,
    pub more: Option<More>,
    pub kind: Kind,
    /// What players call it, in English.
    pub words: &'static str,
}

const fn at(id: &'static str, name: Name, note: &'static str, page: usize, group: Group, kind: Kind, words: &'static str) -> Entry {
    Entry { id, name, note, page, group, more: None, kind, words }
}
const fn inside(more: More, e: Entry) -> Entry {
    Entry { more: Some(more), ..e }
}

const GAME: usize = 0;
const GRAPHICS: usize = 2;
const CONTROLS: usize = 3;
const TOOLS: usize = 5;
const COMMUNITY: usize = 7;
const TROPHIES: usize = 9;

pub static ALL: &[Entry] = &[
    at("profile", Own("Preajuste", "Predefinição", "Preset"), "prof_note", GRAPHICS, Group::Quick, Kind::Go, "better look nice nicer beautiful picture preset presets profile quality low medium high ultra overall easy laptop weak pc potato"),
    at("suggest", Own("Preajuste recomendado", "Predefinição recomendada", "Recommended preset"), "prof_reco_note", GRAPHICS, Group::Quick, Kind::Go, "auto detect automatic best settings optimal suggest suggested recommend recommended optimize optimise"),
    at("window_mode", Key("window"), "window_note", GRAPHICS, Group::Screen, Kind::Pick, "full screen fullscreen windowed border alt tab second monitor minimize"),
    at("resolution", Key("resolution"), "resolution_note", GRAPHICS, Group::Screen, Kind::Pick, "4k 1440p 1080p 720p screen size pixels bigger smaller stretched"),
    at("exposure", Key("exposure"), "exposure_note", GRAPHICS, Group::Screen, Kind::Exposure, "brightness bright dark darker brighter gamma light black washed out night cant see hdr contrast ev"),
    at("graphics_api", Key("graphics_api"), "graphics_api_note", GRAPHICS, Group::Speed, Kind::Pick, "api renderer render backend directx dx12 d3d12 direct3d vulkan amd radeon rx 5000 5500 5600 5700 rdna faster"),
    at("frame_rate", Own("Límite de FPS", "Limite de FPS", "FPS limit"), "rate_note", GRAPHICS, Group::Speed, Kind::Pick, "frames cap hot frame rate framerate fps 30 40 60 120 144 unlock uncap vsync refresh hz smooth fan loud heat temperature"),
    at("upscaler", Own("Reescalado", "Upscaling", "Upscaling"), "upscaler_note", GRAPHICS, Group::Speed, Kind::Pick, "sharper crisper picture image look better fsr dlss xess anti aliasing antialiasing aa taa dlaa upscaler jagged jaggies edges render scale internal resolution fuzzy pixelated grainy shimmer"),
    at("render_size", Key("render_size"), "render_size_note", GRAPHICS, Group::Speed, Kind::Go, "render scale resolution scale internal resolution percent percentage slider custom upscaler size 50% 67% 77% 100%"),
    at("frame_generation", Key("framegen"), "framegen_note", GRAPHICS, Group::Speed, Kind::Pick, "framegen fake frames mfg mvfg interpolation lossless scaling double fps more smooth smoother fluid"),
    at("fg_rate", Key("fg_rate"), "fg_rate_note", GRAPHICS, Group::Speed, Kind::Rate, "multiplier 2x 3x 4x generated frames"),
    at("sharpening", Key("sharpening"), "sharpening_note", GRAPHICS, Group::Speed, Kind::Pick, "crisper harsh edges image sharp sharper sharpness crisp clear clarity soft focus"),
    at("fsr_version", Key("fsr_version"), "fsr_version_note", GRAPHICS, Group::Speed, Kind::Pick, "fsr4 fsr3 fsr 4 3.1 amd"),
    at("dlss_model", Key("dlss_model"), "dlss_model_note", GRAPHICS, Group::Speed, Kind::Pick, "sparkle sparkles trees leaves model preset k helixsr transformer nvidia"),
    at("fg_queue", Key("fg_queue"), "fg_queue_note", GRAPHICS, Group::Speed, Kind::Flip, "uneven judder experimental frame pacing"),
    at("real_frame_cap", Key("real_cap"), "real_cap_note", GRAPHICS, Group::Speed, Kind::Go, "second limit cap lock frames native base fps generation pacing 15 20 30"),
    at("draw_scale", Key("world_draw"), "world_draw_note", GRAPHICS, Group::World, Kind::Pick, "further farther see distant stuff far view grass trees foliage objects appear popping pop in popin horizon render buildings"),
    at("crowd_density", Key("world_crowd"), "world_crowd_note", GRAPHICS, Group::World, Kind::Pick, "people npc npcs crowd crowds population empty streets walking density cpu"),
    at("traffic_density", Key("world_traffic"), "world_traffic_note", GRAPHICS, Group::World, Kind::Pick, "cars vehicles road roads parked density cpu driving"),
    at("simple_light", Key("simple_light"), "simple_light_note", GRAPHICS, Group::World, Kind::Flip, "lighting light ray traced rtx no rtx old card low memory shadows shadow ray tracing rt reflections global illumination lights"),
    at("world_lod", Key("beta_lod"), "beta_lod_note", GRAPHICS, Group::World, Kind::Pick, "distant stuff quality lod level of detail geometry far away low poly"),
    at("texture_detail", Key("texture"), "texture_note", GRAPHICS, Group::Card, Kind::Pick, "4gb 6gb graphics card textures blurry walls surfaces muddy vram video memory low quality roads signs ugly"),
    at("stream_budget", Key("budget"), "budget_note", GRAPHICS, Group::Card, Kind::Pick, "4gb 6gb graphics card vram video memory streaming loading forever never ends stuck infinite gb out of memory"),
    at("texture_memory", Key("texture_memory"), "texture_memory_note", GRAPHICS, Group::Card, Kind::Pick, "vram video memory textures limit"),
    inside(More::Stutter, at("pipelines_at_menu", Key("all_pipes"), "all_pipes_note", GRAPHICS, Group::Card, Kind::Flip, "new places first time load everything before playing stutter stuttering hitch hitching freeze freezes shader shaders compile compilation pipeline precompile lag spikes")),
    inside(More::Stutter, at("pipeline_wait", Key("wait"), "wait_note", GRAPHICS, Group::Card, Kind::Pick, "stutter hitch shader flicker")),
    inside(More::Stutter, at("shader_notice", Key("shader_notice"), "shader_notice_note", GRAPHICS, Group::Card, Kind::Pick, "message popup notification compiling shaders text on screen banner")),
    inside(More::Fine, at("recording_threads", Key("beta_workers"), "beta_workers_note", GRAPHICS, Group::Card, Kind::Pick, "cpu cores processor threads usage multithread")),
    inside(More::Fine, at("async_compute", Key("async_compute"), "async_compute_note", GRAPHICS, Group::Card, Kind::Flip, "gpu queue")),
    inside(More::Fine, at("cpu_reuse", Key("beta_reuse"), "beta_reuse_note", GRAPHICS, Group::Card, Kind::Flip, "mesh draw calls cpu")),
    inside(More::Fine, at("mesh_defer", Key("beta_defer"), "beta_defer_note", GRAPHICS, Group::Card, Kind::Flip, "walls houses invisible missing geometry disappear disappearing buildings holes objects gone vanish")),
    at("folder", Key("game_folder"), "browse_desc", GAME, Group::Install, Kind::Do(Key("browse")), "path location directory where installed install drive browse move find exe launch wrong copy"),
    inside(More::Files, at("parts", Key("grp_status"), "", GAME, Group::Install, Kind::Go, "status parts game files components assets directx dx12 d3d12 agility sdk required missing dll file fsr dlss helixsr xess download")),
    at("driver", Key("drv_name"), "", GAME, Group::Install, Kind::Go, "graphics gpu driver drivers version old update amd adrenalin nvidia intel"),
    at("rebar", Key("st_rebar"), "", GAME, Group::Install, Kind::Go, "resizable bar rebar smart access memory sam bios developer mode upload heaps"),
    at("console", Key("console"), "console_note", GAME, Group::Start, Kind::Pick, "which console series s series x ps5 pro playstation xbox version mode memory vram"),
    at("skip_intro", Key("skip_intro"), "skip_intro_note", GAME, Group::Start, Kind::Flip, "intro logo logos movie cutscene start faster boot opening videos"),
    at("first_person", Key("first_person"), "first_person_note", GAME, Group::Start, Kind::Flip, "eyes through camera first person third pov fps view perspective"),
    at("perf_panel", Key("perf"), "perf_note", GAME, Group::Start, Kind::Pick, "my frames temp temperature gpu screen counter show fps overlay meter stats display benchmark monitor usage f9"),
    at("language", Key("game_language"), "game_language_note", GAME, Group::Start, Kind::Pick, "translate translation spanish english portuguese german french idioma f10 menu overlay"),
    at("audio_lock", Key("audio_lock"), "audio_lock_note", GAME, Group::Start, Kind::Pick, "sound crackle crackling crackles popping noise static cutting out distorted voices ram buzzing glitchy no sound"),
    at("saves", Key("t_saves"), "t_saves_note", GAME, Group::Folders, Kind::Do(Key("b_open")), "progress lost save savegame backup files folder data ini"),
    at("cache", Key("t_cache"), "t_cache_note", GAME, Group::Folders, Kind::Do(Key("b_clear")), "clear delete shaders glitch graphics broken flicker corrupted reset compile rebuild artifacts size large huge gb disk space drive full old"),
    at("port", Own("Carpeta de LumeGX", "Pasta do LumeGX", "LumeGX folder"), "", GAME, Group::Folders, Kind::Do(Key("b_open")), "open port larp exe files location mods bin directory explorer"),
    at("updates", Key("t_update"), "", GAME, Group::Updates, Kind::Go, "update upgrade new version latest patch download install beta betas channel changelog history go back downgrade rollback older previous restore auto automatic"),
    at("channel", Own("Canal de actualizaciones", "Canal de atualizações", "Update channel"), "", GAME, Group::Updates, Kind::Go, "beta betas stable test early prerelease"),
    at("update_check", Own("Buscar al abrir y cada hora", "Buscar ao abrir e a cada hora", "Check at startup and hourly"), "auto_check_note", GAME, Group::Updates, Kind::Flip, "automatic look for new version hourly internet"),
    at("auto_install", Key("auto_install"), "auto_install_note", GAME, Group::Updates, Kind::Flip, "automatic auto update install by itself"),
    at("history", Own("Historial de cambios", "Histórico de alterações", "Release history"), "", GAME, Group::Updates, Kind::Go, "changelog what is new notes releases changes"),
    inside(More::Back, at("rollback", Own("Versión anterior", "Versão anterior", "Previous version"), "", GAME, Group::Updates, Kind::Go, "roll back rollback downgrade go back older recovery restore undo update backup")),
    at("zip", Key("t_zip"), "t_zip_note", TOOLS, Group::Wrong, Kind::Do(Key("b_zip")), "report a problem logs zip bug crash crashed crashes crashing error help support broken not working send issue contact feedback closes"),
    at("logs", Key("t_logs"), "t_logs_note", TOOLS, Group::Wrong, Kind::Do(Key("b_open")), "log file play.log debug crash dump txt"),
    at("check", Key("t_chk"), "t_chk_note", TOOLS, Group::Wrong, Kind::Do(Key("b_chk")), "repair fix verify ini broken wrong clean corrupt not saving"),
    at("reset", Key("t_reset"), "t_reset_note", TOOLS, Group::Wrong, Kind::Do(Key("b_reset")), "reset default defaults restore original start over factory messed up undo everything"),
    at("export", Key("t_export"), "t_export_note", TOOLS, Group::Share, Kind::Do(Key("b_export")), "share settings friend copy config save my ini another pc backup"),
    at("import", Key("t_import"), "t_import_note", TOOLS, Group::Share, Kind::Do(Key("b_import")), "friends use load settings config someone elses ini apply"),
    at("share_logs", Key("share_logs"), "share_logs_note", TOOLS, Group::Share, Kind::Flip, "privacy telemetry data tracking send collect information spy opt out"),
    at("crash_ask", Key("crash_ask"), "crash_ask_note", TOOLS, Group::Share, Kind::Flip, "ask question after crash send logs privacy never ask again report"),
    at("sky", Own("Tema", "Tema", "Theme"), "", TOOLS, Group::Launcher, Kind::Go, "theme look color colour colors dark light mode white black purple ember skin appearance launcher background wallpaper scene sky sun moon sunset sunrise dawn dusk night morning noon day clock time of day hour paint car silver red green blue leather metal carbon"),
    at("zoom", Own("Escala de la interfaz", "Escala da interface", "UI scale"), "", TOOLS, Group::Launcher, Kind::Go, "zoom text window size bigger font small tiny too read scale ui larger launcher accessibility"),
    at("hide_on_play", Key("hide_on_play"), "", TOOLS, Group::Launcher, Kind::Flip, "minimize launcher close background tray disappear keep open stay"),
    inside(More::Testers, at("extra", Key("extra_title"), "", TOOLS, Group::Testers, Kind::Go, "environment launch options extra commands arguments command line parameters larp_ variables env flags")),
    at("page", Key("t_page"), "t_page_note", TOOLS, Group::Testers, Kind::Do(Key("b_open")), "github source code website docs documentation help guide"),
    at("input", Key("grp_input"), "input_note", CONTROLS, Group::PlayWith, Kind::Pick, "use controller gamepad mouse keyboard switch device not detected working"),
    at("buttons", Own("Botones, sticks y gatillos", "Botões, analógicos e gatilhos", "Buttons, sticks and triggers"), "", CONTROLS, Group::Pad, Kind::Do(Key("b_open")), "remap remapping rebind bind buttons controller mapping swap triggers bumpers xbox ps5 dualsense playstation jump sprint layout drift drifting dead zone stick deadzone moves by itself walking alone joystick analog sensitivity camera speed aim trigger change"),
    at("prompts", Key("prompts"), "prompts_note", CONTROLS, Group::Pad, Kind::Pick, "icons symbols wrong buttons shown playstation xbox glyphs triangle circle square"),
    at("ds_triggers", Key("triggers"), "triggers_note", CONTROLS, Group::Pad, Kind::Flip, "ps5 dualsense haptic resistance vibration rumble playstation adaptive stiff"),
    at("pad_invert", Key("pad_invert"), "pad_invert_note", CONTROLS, Group::Pad, Kind::Go, "inverted y axis upside down flip camera up reversed controller joystick right stick look aim"),
    at("keyboard", Key("keyboard"), "keyboard_note", CONTROLS, Group::Keys, Kind::Pick, "layout wasd preset modern classic scheme"),
    at("keys", Own("Cambiar teclas", "Trocar teclas", "Change keys"), "", CONTROLS, Group::Keys, Kind::Do(Key("b_open")), "keybind keybinds keybinding rebind remap hotkeys shortcuts bindings wasd mouse buttons key binding"),
    at("mouse_sens", Key("sens"), "", CONTROLS, Group::Keys, Kind::Pick, "aiming slow speed sens dpi aim camera fast turn look cursor"),
    at("invert_y", Key("invert"), "invert_note", CONTROLS, Group::Keys, Kind::Flip, "inverted y axis upside down flip camera up reversed"),
    at("achievements", Own("Logros", "Conquistas", "Achievements"), "", TROPHIES, Group::Achievements, Kind::Go, "unlocked how many trophies trophy progress gamerscore 100% list secret"),
    at("achievement_popup", Own("Aviso de logro en el juego", "Aviso de conquista no jogo", "Achievement popup in the game"), "", TROPHIES, Group::Achievements, Kind::Flip, "notification notifications toast annoying turn off message chime position corner"),
    at("steam", Own("Añadir a Steam", "Adicionar à Steam", "Add to Steam"), "", TROPHIES, Group::Achievements, Kind::Go, "steam library shortcut non steam game deck big picture"),
    at("community", Own("Comunidad", "Comunidade", "Community"), "", COMMUNITY, Group::Community, Kind::Go, "news github releases forks reports discussion people gpu other players"),
    at("discord", Key("discord"), "discord_note", GAME, Group::Start, Kind::Flip, "status rich presence activity playing friends see"),
    at("music", Key("music_toggle"), "", GRAPHICS, Group::Bar, Kind::Flip, "music song songs mute sound off quiet silence launcher noise stop"),
    at("music_volume", Own("Volumen de la música", "Volume da música", "Music volume"), "", GRAPHICS, Group::Bar, Kind::Volume, "loud louder quieter music sound launcher too"),
];

pub fn entry(id: &str) -> Option<&'static Entry> {
    ALL.iter().find(|e| e.id == id)
}

/// What a player would say is wrong, and what to try, in order.
pub struct Fix {
    pub title: Name,
    pub words: &'static str,
    pub ids: &'static [&'static str],
}

pub static FIXES: &[Fix] = &[
    Fix { title: Own("El juego va lento", "O jogo está lento", "The game feels slow"), words: "lag laggy lagging lags slow slowly sluggish low fps bad performance boost faster speed runs badly choppy frames unplayable weak lento", ids: &["profile", "upscaler", "draw_scale", "crowd_density", "simple_light", "frame_generation"] },
    Fix { title: Own("La imagen está borrosa", "A imagem está borrada", "The picture is blurry"), words: "blurry blur blurred soft fuzzy unclear smeary smeared vaseline pixelated grainy washed borroso borrosa borrada", ids: &["upscaler", "sharpening", "resolution", "texture_detail"] },
    Fix { title: Own("Da tirones o se congela un momento", "Engasga ou congela por um momento", "It stutters or freezes for a moment"), words: "stutter stutters stuttering hitch hitches hitching freeze freezes freezing spikes jerky skipping judder pauses tirones engasga", ids: &["pipelines_at_menu", "texture_detail", "recording_threads", "shader_notice"] },
    Fix { title: Own("Los controles responden tarde", "Os controles respondem tarde", "The controls answer late"), words: "delay delayed input latency late unresponsive response responsive heavy floaty controls", ids: &["frame_generation", "frame_rate", "fg_queue"] },
    Fix { title: Own("El juego falla o se cierra", "O jogo trava ou fecha", "The game crashes or closes"), words: "crash crashes crashed crashing closes closing quits shuts desktop lost device error stopped", ids: &["zip", "fg_queue", "console", "texture_detail", "check"] },
    Fix { title: Own("El juego no arranca", "O jogo não abre", "The game won't start"), words: "start starting open opens launch launching boot wont doesnt nothing happens", ids: &["parts", "folder", "check", "zip"] },
    Fix { title: Own("Nunca termina de cargar", "Nunca termina de carregar", "It never finishes loading"), words: "loading load loads infinite forever endless stuck", ids: &["stream_budget", "cache"] },
    Fix { title: Own("Faltan cosas o aparecen de golpe", "Faltam coisas ou surgem de repente", "Things are missing or pop in"), words: "missing invisible disappear disappearing disappears vanish holes gone pop popping popin appear", ids: &["mesh_defer", "draw_scale", "world_lod"] },
    Fix { title: Own("El sonido cruje", "O som estala", "The sound crackles"), words: "crackle crackles crackling crackly static buzzing distorted cutting glitchy", ids: &["audio_lock"] },
    Fix { title: Own("Se ve muy oscuro o muy claro", "Está escuro ou claro demais", "It's too dark or too bright"), words: "dark darker bright brighter brightness gamma", ids: &["exposure"] },
    Fix { title: Own("El stick se mueve solo", "O analógico se move sozinho", "The stick drifts"), words: "drift drifts drifting itself alone", ids: &["buttons"] },
];

/// An entry as the search reads it: its texts in the window's language.
pub struct Doc {
    pub id: &'static str,
    name: Vec<String>,
    whole: String,
    words: Vec<String>,
    options: Vec<String>,
    note: Vec<String>,
    place: Vec<String>,
}

impl Doc {
    pub fn new(id: &'static str, words: &str, name: &str, options: &str, note: &str, place: &str) -> Doc {
        let split = |s: &str| normal(s).split(' ').filter(|w| !w.is_empty()).map(str::to_owned).collect::<Vec<_>>();
        Doc {
            id,
            name: split(name),
            whole: normal(name),
            words: split(words),
            options: split(options),
            note: split(note).into_iter().filter(|w| !STOP.contains(&w.as_str())).collect(),
            place: split(place),
        }
    }
}

/// Words that say nothing about which setting is meant.
const STOP: &[&str] = &[
    "a", "an", "the", "my", "is", "it", "its", "to", "too", "of", "in", "on", "at", "for", "and", "or", "i", "im", "me", "do", "does", "how", "can", "cant", "dont", "doesnt", "this", "that", "with", "from", "where", "what",
    "when", "get", "gets", "be", "are", "was", "so", "very", "really", "game", "settings", "setting", "option", "options", "change", "set", "make", "want", "need", "please", "turn", "why", "keep", "keeps", "go", "el", "la",
    "los", "las", "de", "o", "os", "as", "do", "da", "juego", "jogo", "muy", "muito",
];

/// Lower case, without accents or signs: what is typed in a hurry is compared like this.
fn normal(s: &str) -> String {
    let mut out = String::new();
    for ch in s.to_lowercase().chars() {
        let ch = match ch {
            'á' | 'à' | 'â' | 'ã' | 'ä' | 'ą' => 'a',
            'é' | 'è' | 'ê' | 'ë' | 'ę' => 'e',
            'í' | 'ì' | 'î' | 'ï' | 'ı' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' | 'ć' => 'c',
            'ñ' | 'ń' => 'n',
            'ş' | 'ś' => 's',
            'ł' => 'l',
            'ğ' => 'g',
            '×' => 'x',
            '\'' | '’' | '\u{307}' => continue,
            c if c.is_alphanumeric() || c == '%' || c == '.' => c,
            _ => ' ',
        };
        if ch != ' ' || !out.ends_with(' ') {
            out.push(ch);
        }
    }
    out.trim().to_owned()
}

/// One slip of the finger apart: a swapped, missing, extra or wrong letter.
fn near(a: &[char], b: &[char]) -> bool {
    if a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let i = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let after = |s: &[char], n: usize| s.get(n..).unwrap_or_default().to_vec();
    match a.len().cmp(&b.len()) {
        std::cmp::Ordering::Equal => after(a, i + 1) == after(b, i + 1) || (a.get(i) == b.get(i + 1) && a.get(i + 1) == b.get(i) && after(a, i + 2) == after(b, i + 2)),
        std::cmp::Ordering::Greater => after(a, i + 1) == after(b, i),
        std::cmp::Ordering::Less => after(a, i) == after(b, i + 1),
    }
}

/// How well one typed word fits any of `words`, 0 to 1.
fn fits<S: AsRef<str>>(typed: &str, words: &[S]) -> f32 {
    let q: Vec<char> = typed.chars().collect();
    let mut best = 0f32;
    for w in words {
        let w = w.as_ref();
        let letters: Vec<char> = w.chars().collect();
        let (n, m) = (q.len(), letters.len());
        let score = if w == typed {
            1.
        } else if n >= 2 && w.starts_with(typed) {
            0.55 + 0.4 * n as f32 / m as f32
        } else if n >= 4 && m >= 4 && typed.starts_with(w) {
            0.6
        } else if n >= 4 && near(&q, &letters) {
            0.62
        } else if n >= 5 && m > n && near(&q, &letters[..n]) {
            0.5
        } else {
            0.
        };
        best = best.max(score);
    }
    best
}

#[derive(Default, Debug, PartialEq)]
pub struct Found {
    /// Which of [`FIXES`] it sounds like, and whether that goes above the settings by name.
    pub fix: Option<usize>,
    pub first: bool,
    pub rows: Vec<&'static str>,
}

/// The settings `text` may mean, the likeliest first. A word that nothing knows costs only a
/// little, so whole sentences work too.
pub fn search(docs: &[Doc], text: &str) -> Found {
    let typed = normal(text);
    let all: Vec<&str> = typed.split(' ').filter(|w| !w.is_empty()).collect();
    let mut q: Vec<&str> = all.iter().copied().filter(|w| !STOP.contains(w)).collect();
    if q.is_empty() {
        q = all;
    }
    if q.is_empty() {
        return Found::default();
    }
    let count = q.len() as f32;
    let mut rows: Vec<(f32, f32, &'static str)> = docs
        .iter()
        .filter_map(|d| {
            let (mut points, mut whole) = (Vec::new(), 0.);
            for w in &q {
                let note = if w.chars().count() > 3 { fits(w, &d.note) * 3. } else { 0. };
                let x = [fits(w, &d.name) * 10., fits(w, &d.words) * 8., fits(w, &d.options) * 4.5, fits(w, &d.place) * 3., note].into_iter().fold(0., f32::max);
                if x >= 1.5 {
                    points.push(x);
                }
                if x >= 4.4 {
                    whole += 1.;
                }
            }
            points.sort_by(|a, b| b.total_cmp(a));
            let sum: f32 = points.iter().enumerate().map(|(i, x)| x * 0.6f32.powi(i as i32)).sum();
            let mut s = sum * (0.62 + 0.38 * points.len() as f32 / count);
            if d.whole.starts_with(&typed) {
                s += 4.;
            }
            (s > 1.8).then_some((s, whole / count, d.id))
        })
        .collect();
    rows.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (mut fix, mut best) = (None, 0f32);
    // A word or two letters long, still being typed, is not yet a complaint.
    if q.len() > 1 || q[0].chars().count() >= 3 {
        for (i, f) in FIXES.iter().enumerate() {
            let words: Vec<&str> = f.words.split(' ').collect();
            let s = q.iter().map(|w| fits(w, &words)).filter(|v| *v >= 0.6).sum::<f32>() / count;
            if s > best + 0.001 {
                (fix, best) = (Some(i), s);
            }
        }
    }
    if best < 0.3 {
        fix = None;
    }
    let first = fix.is_some() && rows.first().is_none_or(|r| r.1 <= best + 0.01);
    let top = rows.first().map_or(0., |r| r.0);
    Found { fix, first, rows: rows.into_iter().filter(|r| r.0 > top * 0.45).take(12).map(|r| r.2).collect() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn docs() -> Vec<Doc> {
        ALL.iter()
            .map(|e| {
                let say = |n: Name| match n {
                    Key(k) => crate::texts::text(crate::texts::Lang::En, k),
                    Own(_, _, en) => en,
                };
                Doc::new(e.id, e.words, say(e.name), "", if e.note.is_empty() { "" } else { say(Key(e.note)) }, say(e.group.name()))
            })
            .collect()
    }

    #[test]
    fn every_setting_is_listed_once_and_every_fix_leads_somewhere() {
        for (i, e) in ALL.iter().enumerate() {
            assert!(ALL[..i].iter().all(|o| o.id != e.id), "{} twice", e.id);
            for key in [e.name, Key(e.note), e.group.name()] {
                if let Key(k) = key {
                    assert!(k.is_empty() || crate::texts::text(crate::texts::Lang::En, k) != k, "{}: no text {k}", e.id);
                }
            }
            if matches!(e.kind, Kind::Pick | Kind::Flip | Kind::Exposure | Kind::Volume) {
                assert!(crate::settings::DEFAULTS.iter().any(|(k, _)| *k == e.id), "{} is no setting", e.id);
            }
        }
        for id in FIXES.iter().flat_map(|f| f.ids) {
            assert!(entry(id).is_some(), "{id}");
        }
    }

    #[test]
    fn plain_words_and_slips_find_the_setting() {
        let docs = docs();
        for (typed, want) in [("upscaling", "upscaler"), ("upscalign", "upscaler"), ("brightness", "exposure"), ("people", "crowd_density"), ("cars", "traffic_density"), ("rebind keys", "keys"), ("where are my saves", "saves"), ("skip intro", "skip_intro"), ("discord", "discord"), ("zoom", "zoom")] {
            let found = search(&docs, typed);
            assert_eq!(found.rows.first(), Some(&want), "{typed}: {found:?}");
        }
        assert_eq!(search(&docs, "zzqqxx"), Found::default());
        assert_eq!(search(&docs, "  "), Found::default());
    }

    #[test]
    fn a_complaint_leads_to_what_to_try() {
        let docs = docs();
        for (typed, first) in [("laggy", "profile"), ("the game is blurry", "upscaler"), ("stutter", "pipelines_at_menu"), ("it wont start", "parts"), ("stick drift", "buttons"), ("crackling", "audio_lock")] {
            let found = search(&docs, typed);
            let fix = found.fix.unwrap_or_else(|| panic!("{typed}: {found:?}"));
            assert_eq!(FIXES[fix].ids[0], first, "{typed}");
        }
        assert_eq!(search(&docs, "discord").fix, None);
    }
}
