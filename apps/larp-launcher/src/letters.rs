//! The launcher's own fonts, for all of its languages.
//!
//! Inter for text ("semibold" is the same file at another weight) and Exo 2 Bold for the tabs, the headings
//! ("head") and PLAY ("cond"). Behind them, for the letters they lack: Greek headings, Thai, Hindi, Bengali,
//! Arabic with Farsi and Urdu, and Hebrew, each in a plain face for text and a bold one for headings.
//! All are cut to what the launcher writes; their licences are beside them in assets/fonts.
//!
//! Chinese, Japanese and Korean fonts weigh many megabytes, so those are Windows' own, and any other letter
//! (a file's or a player's name) is looked for in Segoe UI. None of these is opened before the first letter
//! that needs it is drawn. A font that isn't there is passed over, never named: egui stops the launcher on
//! the name of a font it was not given.

use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{
    self, FontData, FontDefinitions, FontFamily,
    epaint::text::{FallbackRequest, FontInsert, FontProvider, VariationCoords},
};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Memory::{FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READONLY, UnmapViewOfFile};

macro_rules! file {
    ($name:literal) => {
        include_bytes!(concat!("../assets/fonts/", $name))
    };
}

/// Name, file, weight (0: it has but one) and size of the faces for text, then of those for headings. The sizes
/// make the letters of one kind of text as tall as each other's.
const TEXT: [(&str, &[u8], f32); 6] = [
    ("inter", file!("Inter-Launcher.ttf"), 0.93),
    ("thai", file!("Thai-Launcher.ttf"), 1.02),
    ("devanagari", file!("Devanagari-Launcher.ttf"), 1.02),
    ("bengali", file!("Bengali-Launcher.ttf"), 1.02),
    ("arabic", file!("Arabic-Launcher.ttf"), 1.06),
    ("hebrew", file!("Hebrew-Launcher.ttf"), 1.02),
];
const HEAD: [(&str, &[u8], f32); 7] = [
    ("exo", file!("Exo2-Launcher-Bold.ttf"), 1.04),
    ("greek-head", file!("Greek-Launcher-Bold.ttf"), 1.0),
    ("thai-head", file!("Thai-Launcher-Bold.ttf"), 1.08),
    ("devanagari-head", file!("Devanagari-Launcher-Bold.ttf"), 1.22),
    ("bengali-head", file!("Bengali-Launcher-Bold.ttf"), 1.08),
    ("arabic-head", file!("Arabic-Launcher-Bold.ttf"), 1.08),
    ("hebrew-head", file!("Hebrew-Launcher-Bold.ttf"), 1.02),
];
/// The names of Chinese, Japanese and Korean in themselves, for the lists of languages: no big font is opened for them.
const NAMES: &str = "names";

/// Windows' fonts that the names of the themes are written in, by the name the launcher calls each by: Original's,
/// Cyber noir's and Icy's.
const SIGNS_OF_THEMES: [(&str, &str); 3] = [("script", "segoescb.ttf"), ("sign", "bahnschrift.ttf"), ("black", "seguibl.ttf")];

/// Gives egui the launcher's fonts, before the first picture. [`language_fonts`] follows the language from then on.
pub fn fonts(ctx: &egui::Context) {
    crate::rtl::install(ctx);
    let mut defs = FontDefinitions::default();
    let mut own = |name: String, bytes: &'static [u8], scale: f32, weight: Option<f32>| {
        let mut data = FontData::from_static(bytes);
        data.tweak.scale = scale;
        if let Some(w) = weight {
            data.tweak.coords = VariationCoords::new([(b"wght", w)]);
        }
        defs.font_data.insert(name, Arc::new(data));
    };
    for (name, bytes, scale) in TEXT {
        own(name.to_owned(), bytes, scale, Some(400.0));
        own(format!("{name}-semibold"), bytes, scale, Some(600.0));
    }
    for (name, bytes, scale) in HEAD {
        own(name.to_owned(), bytes, scale, None);
    }
    own(NAMES.to_owned(), file!("Names-Launcher.ttf"), 0.96, None);
    for (name, file) in SIGNS_OF_THEMES {
        if let Some(data) = open(&[file]) {
            defs.font_data.insert(name.to_owned(), Arc::new(data));
        }
    }
    // The icons that Windows has and this launcher doesn't draw itself.
    let icons = open(&["SegoeIcons.ttf", "segmdl2.ttf"]).map(|data| {
        defs.font_data.insert("icons".to_owned(), Arc::new(data));
        "icons".to_owned()
    });
    defs.families.insert(FontFamily::Name("icons".into()), icons.into_iter().chain(["inter".to_owned(), "egui-icons".to_owned()]).collect());
    order(&mut defs, "en");
    ctx.set_fonts(defs);
    ctx.set_font_providers(windows_fonts("en"));
}

/// Sets the fonts to the launcher's language: Chinese, Japanese and Korean write the same characters in shapes of
/// their own. Costs nothing while the language stays.
pub fn language_fonts(ctx: &egui::Context, language: &str) {
    let own = egui::Id::unique("the language of the fonts");
    if ctx.data(|d| d.get_temp::<String>(own)).is_some_and(|l| l == language) {
        return;
    }
    ctx.data_mut(|d| d.insert_temp(own, language.to_owned()));
    LANGUAGE.set(["tr", "el"].into_iter().find(|l| *l == language).unwrap_or_default());
    // The fonts in use with all that was added to them since, the wordmark's too.
    let mut defs = ctx.fonts(|f| f.definitions().clone());
    order(&mut defs, language);
    ctx.set_fonts(defs);
    ctx.set_font_providers(windows_fonts(language));
    // They are there from the next picture on.
    ctx.request_repaint();
}

thread_local! {
    /// The launcher's language, where it writes capitals in a way of its own.
    static LANGUAGE: std::cell::Cell<&'static str> = const { std::cell::Cell::new("") };
}

/// `words` in capitals as the launcher's language writes them: Turkish keeps the dot of its i, and Greek capitals
/// have no accents (but on a word of one letter, and as two dots where they kept two vowels apart).
pub fn capitals(words: &str) -> String {
    match LANGUAGE.get() {
        "tr" => words.replace('i', "\u{130}").to_uppercase(),
        "el" => {
            let mut all = String::with_capacity(words.len());
            let (mut before, mut rest) = (' ', words.chars().peekable());
            while let Some(c) = rest.next() {
                let alone = !before.is_alphabetic() && !rest.peek().is_some_and(|c| c.is_alphabetic());
                match c {
                    _ if alone => all.extend(c.to_uppercase()),
                    'ά' | 'Ά' => all.push('Α'),
                    'έ' | 'Έ' => all.push('Ε'),
                    'ή' | 'Ή' => all.push('Η'),
                    'ί' | 'Ί' => all.push('Ι'),
                    'ό' | 'Ό' => all.push('Ο'),
                    'ύ' | 'Ύ' => all.push('Υ'),
                    'ώ' | 'Ώ' => all.push('Ω'),
                    'ΐ' => all.push('Ϊ'),
                    'ΰ' => all.push('Ϋ'),
                    'ι' if matches!(before, 'ά' | 'έ' | 'ό') => all.push('Ϊ'),
                    'υ' if matches!(before, 'ά' | 'έ' | 'ό') => all.push('Ϋ'),
                    _ => all.extend(c.to_uppercase()),
                }
                before = c;
            }
            all
        }
        _ => words.to_uppercase(),
    }
}

/// Which font is asked first, second and so on, in each of the launcher's kinds of text.
fn order(defs: &mut FontDefinitions, language: &str) {
    // Whole texts in these are drawn in one font, the few characters of the names too.
    let names = !matches!(main_part(language), "zh" | "ja" | "ko");
    let text = |end: &str| -> Vec<String> {
        let ends = names.then_some(NAMES).into_iter().chain(["egui-icons"]);
        TEXT.iter().map(|(name, ..)| format!("{name}{end}")).chain(ends.map(str::to_owned)).collect()
    };
    // (Behind the headings' faces stand those for text, which have the few letters and arrows that they lack.)
    let head: Vec<String> = HEAD.iter().map(|(name, ..)| (*name).to_owned()).chain(text("-semibold")).collect();
    defs.families.insert(FontFamily::Proportional, text(""));
    defs.families.insert(FontFamily::Name("semibold".into()), text("-semibold"));
    // ("poster" and "italic" are drawn with nowhere today; the names stay, so a use of one can't stop the launcher.)
    for name in ["head", "cond", "poster", "italic"] {
        defs.families.insert(FontFamily::Name(name.into()), head.clone());
    }
    // The themes' own names, each in its letters.
    for (name, _) in SIGNS_OF_THEMES {
        let own = defs.font_data.contains_key(name).then(|| name.to_owned());
        defs.families.insert(FontFamily::Name(name.into()), own.into_iter().chain(text("-semibold")).collect());
    }
}

fn main_part(language: &str) -> &str {
    language.split('-').next().unwrap_or(language)
}

/// Windows' fonts for the letters that no font of the launcher has, in the order they are asked. Files are named by
/// their plain weight and their bold one.
fn windows_fonts(language: &str) -> Vec<Arc<dyn FontProvider>> {
    type Files = &'static [&'static str];
    const SIMPLIFIED: (Files, Files) = (&["msyh.ttc", "msyh.ttf", "simsun.ttc"], &["msyhbd.ttc", "msyhbd.ttf"]);
    const TRADITIONAL: (Files, Files) = (&["msjh.ttc", "msjh.ttf", "mingliu.ttc"], &["msjhbd.ttc", "msjhbd.ttf"]);
    const JAPANESE: (Files, Files) = (&["YuGothM.ttc", "YuGothR.ttc", "msgothic.ttc"], &["YuGothB.ttc"]);
    const KOREAN: (Files, Files) = (&["malgun.ttf"], &["malgunbd.ttf"]);
    const SEGOE: (Files, Files) = (&["segoeui.ttf"], &["segoeuib.ttf"]);
    const SEGOE_SEMIBOLD: (Files, Files) = (&["segoeui.ttf"], &["seguisb.ttf", "segoeuib.ttf"]);
    // Arrows, and the DualSense's signs on Controls.
    const SIGNS: (Files, Files) = (&["seguisym.ttf"], &[]);

    let traditional = ["tw", "hk", "mo", "hant"].iter().any(|part| language.to_ascii_lowercase().split('-').any(|p| p == *part));
    let mut han = match main_part(language) {
        "ja" => vec![JAPANESE, SIMPLIFIED, TRADITIONAL],
        "ko" => vec![KOREAN, SIMPLIFIED, TRADITIONAL, JAPANESE],
        _ if traditional => vec![TRADITIONAL, SIMPLIFIED, JAPANESE],
        _ => vec![SIMPLIFIED, TRADITIONAL, JAPANESE],
    };
    han.push(KOREAN);

    let provider = |(plain, bold): (Files, Files), only: fn(char) -> bool, semibold: Option<bool>| -> Arc<dyn FontProvider> {
        Arc::new(move |asked: &FallbackRequest<'_>| -> Option<FontInsert> {
            let heavy = *asked.family != FontFamily::Proportional;
            let is_semibold = *asked.family == FontFamily::Name("semibold".into());
            if !asked.cluster.chars().next().is_some_and(only) || semibold.is_some_and(|s| s != is_semibold) {
                return None;
            }
            let files: Vec<&str> = if heavy { bold.iter().chain(plain).copied().collect() } else { plain.to_vec() };
            let name = files.iter().find(|f| fonts_folder().join(f).is_file())?;
            Some(FontInsert::new(name, open(&[name])?, vec![]))
        })
    };
    let hangul: fn(char) -> bool = |c| matches!(c, '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' | '\u{ac00}'..='\u{d7ff}');
    let kana: fn(char) -> bool = |c| matches!(c, '\u{3040}'..='\u{30ff}' | '\u{31f0}'..='\u{31ff}');
    let eastern: fn(char) -> bool = |c| matches!(c, '\u{2e80}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{fe30}'..='\u{fe4f}' | '\u{ff00}'..='\u{ffef}' | '\u{20000}'..='\u{3ffff}');
    let any: fn(char) -> bool = |_| true;

    let mut all = vec![provider(KOREAN, hangul, None), provider(JAPANESE, kana, None)];
    all.extend(han.into_iter().map(|files| provider(files, eastern, None)));
    all.extend([provider(SEGOE_SEMIBOLD, any, Some(true)), provider(SEGOE, any, Some(false)), provider(SIGNS, any, None)]);
    all
}

fn fonts_folder() -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())).join("Fonts")
}

/// The first of these files in Windows' folder of fonts. Windows lends the parts of it that are read, as it does to
/// every program: a font of 20 MB takes a small part of that here.
fn open(files: &[&str]) -> Option<FontData> {
    files.iter().find_map(|name| {
        let path = fonts_folder().join(name);
        Some(match Mapped::open(&path) {
            Some(mapped) => FontData::from_blob(Arc::new(mapped), 0),
            None => FontData::from_owned(std::fs::read(path).ok()?),
        })
    })
}

/// A file as Windows maps it into memory, to read only, until the program ends or the font is let go.
struct Mapped {
    at: MEMORY_MAPPED_VIEW_ADDRESS,
    len: usize,
}

// SAFETY: the bytes are only ever read, and stay where they are until `drop`.
unsafe impl Send for Mapped {}
// SAFETY: as above.
unsafe impl Sync for Mapped {}

// (windows-sys has this one only behind a feature of its own.)
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateFileMappingW(file: HANDLE, security: *const core::ffi::c_void, protect: u32, high: u32, low: u32, name: *const u16) -> HANDLE;
}

impl Mapped {
    fn open(path: &std::path::Path) -> Option<Self> {
        let file = std::fs::File::open(path).ok()?;
        let len = usize::try_from(file.metadata().ok()?.len()).ok().filter(|len| *len > 0)?;
        // SAFETY: the file is open to read, the mapping is of its whole length, and the view keeps what it needs after both handles are closed.
        let at = unsafe {
            let mapping = CreateFileMappingW(file.as_raw_handle(), std::ptr::null(), PAGE_READONLY, 0, 0, std::ptr::null());
            if mapping.is_null() {
                return None;
            }
            let at = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0);
            CloseHandle(mapping);
            at
        };
        (!at.Value.is_null()).then_some(Self { at, len })
    }
}

impl AsRef<[u8]> for Mapped {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: `at` is a view of `len` bytes, there until `drop`.
        unsafe { std::slice::from_raw_parts(self.at.Value.cast(), self.len) }
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: made by `MapViewOfFile`, and nothing reads it any more.
        unsafe { UnmapViewOfFile(self.at) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The letters that a language has beside those of English.
    const LETTERS: [(&str, &str); 39] = [
        ("es", "áéíñóúü¿¡"),
        ("pt-BR", "áâãàçéêíóôõúü"),
        ("fr", "àâæçéèêëîïôœùûüÿ«»"),
        ("pl", "ąćęłńóśźż„”"),
        ("ru", "абвгдеёжзийклмнопрстуфхцчшщъыьэюя№"),
        ("de", "äöüßẞ„“"),
        ("tr", "çğıöşüİ"),
        ("it", "àèéìíîòóùú"),
        ("nl", "áéíóúäëïöüĳ"),
        ("cs", "áčďéěíňóřšťúůýž"),
        ("sk", "áäčďéíĺľňóôŕšťúýž"),
        ("hu", "áéíóöőúüű"),
        ("uk", "абвгґдеєжзиіїйклмнопрстуфхцчшщьюя’"),
        ("ro", "ăâîșțşţ"),
        ("el", "αβγδεζηθικλμνξοπρστυφχψωςάέήίόύώϊϋΐΰ"),
        ("bg", "абвгдежзийклмнопрстуфхцчшщъьюяѝ"),
        ("sr-Cyrl", "абвгдђежзијклљмнњопрстћуфхцчџш"),
        ("sr-Latn", "čćđšž"),
        ("hr", "čćđšž"),
        ("sv", "åäöé"),
        ("da", "æøåé"),
        ("nb", "æøåéèêóòô"),
        ("fi", "äöåšž"),
        ("pt-PT", "áâãàçéêíóôõúü"),
        ("es-419", "áéíñóúü¿¡"),
        ("id", "é"),
        ("ms", "é"),
        ("fil", "ñáéíóúàâê"),
        ("vi", "àáâãèéêìíòóôõùúýăđĩũơưạảấầẩẫậắằẳẵặẹẻẽếềểễệỉịọỏốồổỗộớờởỡợụủứừửữựỳỵỷỹ"),
        ("th", "กขคฆงจฉชซฌญฎฏฐฑฒณดตถทธนบปผฝพฟภมยรฤลวศษสหฬอฮะาำเแโใไๆ๐๙฿"),
        ("hi", "अआइईउऊऋएऐओऔकखगघङचछजझञटठडढणतथदधनपफबभमयरलवशषसहक़ज़ड़ढ़फ़।०९₹"),
        ("bn", "অআইঈউঊঋএঐওঔকখগঘঙচছজঝঞটঠডঢণতথদধনপফবভমযরলশষসহড়ঢ়য়ৎ০৯৳"),
        ("ar", "ءآأؤإئابةتثجحخدذرزسشصضطظعغفقكلمنهوىي،؛؟٠٩"),
        ("fa", "آابپتثجچحخدذرزژسشصضطظعغفقکگلمنوهیۀ۰۹"),
        ("ur", "آابپتٹثجچحخدڈذرڑزژسشصضطظعغفقکگلمنںوہھءیےۓ۔"),
        ("he", "אבגדהוזחטיךכלםמןנסעףפץצקרשת₪"),
        // The rest of these are Windows' own.
        ("zh-CN", "简体中文"),
        ("ja", "日本語"),
        ("ko", "한국어"),
    ];

    /// Every letter of the launcher's languages is in its own fonts, in text, labels and headings alike,
    /// on a PC with none of Windows' fonts.
    #[test]
    fn every_language_has_its_letters_without_windows() {
        let ctx = egui::Context::default();
        fonts(&ctx);
        ctx.set_font_providers(vec![]);
        let kinds = [FontFamily::Proportional, FontFamily::Name("semibold".into()), FontFamily::Name("head".into()), FontFamily::Name("cond".into())];
        ctx.run_ui(Default::default(), |ui| {
            for (language, letters) in LETTERS {
                let all = format!("{letters}{}{}", letters.to_uppercase(), "Aa 0123456789.,:;!?()%·…–×€");
                for kind in &kinds {
                    let font = egui::FontId::new(14., kind.clone());
                    let lost: String = all.chars().filter(|c| !ui.fonts_mut(|f| f.has_glyph(&font, *c))).collect();
                    assert!(lost.is_empty(), "{language}, {kind:?}: {lost}");
                }
            }
        }).textures_delta.clear();
    }

    /// Numbers under one another line up: the digits are as wide as each other in every kind of text.
    #[test]
    fn digits_have_one_width() {
        let ctx = egui::Context::default();
        fonts(&ctx);
        ctx.run_ui(Default::default(), |ui| {
            for kind in [FontFamily::Proportional, FontFamily::Name("semibold".into())] {
                let wide = |c: char| ui.fonts_mut(|f| f.glyph_width(&egui::FontId::new(100., kind.clone()), c));
                assert!(('1'..='9').all(|c| (wide(c) - wide('0')).abs() < 0.2), "{kind:?}");
            }
        }).textures_delta.clear();
    }

    /// A change of language keeps the fonts that others added (the wordmark's).
    #[test]
    fn a_change_of_language_loses_no_font() {
        let ctx = egui::Context::default();
        fonts(&ctx);
        lumegx_hero::fonts::install_wordmark(&ctx);
        for language in ["ja", "ar", "en"] {
            ctx.run_ui(Default::default(), |ui| language_fonts(ui.ctx(), language)).textures_delta.clear();
            ctx.run_ui(Default::default(), |ui| {
                let defs = ui.fonts(|f| f.definitions().clone());
                assert_eq!(defs.families[&FontFamily::Proportional].iter().any(|n| n == NAMES), language != "ja");
                assert!(defs.families.contains_key(&FontFamily::Name(lumegx_hero::fonts::WORDMARK.into())), "{language}: the wordmark's font");
            }).textures_delta.clear();
        }
    }

    #[test]
    fn capitals_are_the_languages_own() {
        let ctx = egui::Context::default();
        fonts(&ctx);
        for (language, words, right) in [
            ("tr", "Sabitlenmiş ayarlar", "SABİTLENMİŞ AYARLAR"),
            ("tr", "Işık", "IŞIK"),
            ("el", "Ταχύτητα ή ευκρίνεια", "ΤΑΧΥΤΗΤΑ Ή ΕΥΚΡΙΝΕΙΑ"),
            ("el", "Ρολόι, λόγια, προΐσταμαι", "ΡΟΛΟΪ, ΛΟΓΙΑ, ΠΡΟΪΣΤΑΜΑΙ"),
            ("en", "Pinned settings", "PINNED SETTINGS"),
        ] {
            ctx.run_ui(Default::default(), |_| language_fonts(&ctx, language)).textures_delta.clear();
            assert_eq!(capitals(words), right);
        }
    }
}
