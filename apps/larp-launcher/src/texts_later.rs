//! The languages added after the first ten. Each is one row here and one file in `lang/`, written by a script from
//! the English texts: its texts by key, and the ones the code writes out, by their English. Machine translated,
//! not yet read by a native speaker. A text one of them lacks shows in English.

/// A flag, as far as fifteen points' height shows one. Colours as 0xRRGGBB.
pub enum Flag {
    /// Three bands one under another.
    Across([u32; 3]),
    /// Three bands side by side.
    Down([u32; 3]),
    /// A cross lying toward the pole: the field, the cross, and what runs inside the cross.
    Cross(u32, u32, Option<u32>),
    /// Two bands, with a wedge from the pole.
    Wedge(u32, u32, u32),
    /// Two bands one under another.
    Two(u32, u32),
    /// A field with a disc on it (a star, at this size, is one).
    Disc(u32, u32),
    /// Bands of two colours in turn, a canton of the first, and a cross in it (Greece).
    Greece(u32, u32),
    /// Two bands side by side, the first the narrower, and a disc where they meet (Portugal).
    Portugal(u32, u32, u32),
    /// Three bands one under another, and a disc on the middle one.
    Dotted([u32; 3], u32),
    /// Five bands, the middle one twice as tall (Thailand).
    Five(u32, u32, u32),
    /// A disc of two halves on a field (Korea; its bars would be specks).
    Halves(u32, u32, u32),
    /// A field, a band near its top and one near its bottom, and a star between them (Israel).
    Striped(u32, u32),
    /// A field with a band at the pole, and a crescent on it (Pakistan).
    Crescent(u32, u32),
    /// Bands of two colours in turn, a canton, and a disc in it (Malaysia).
    Malaysia(u32, u32, u32, u32),
}

pub struct Later {
    /// As `LumeVista.lang` and `--lang` hold it.
    pub code: &'static str,
    /// Its own name for itself.
    pub name: &'static str,
    /// Windows' number for the language (the low ten bits of a language id); 0 where that number is shared
    /// with another language and the whole id tells them apart (see `lang_of`).
    pub windows: u16,
    pub flag: Flag,
    pub keys: &'static [(&'static str, &'static str)],
    pub words: &'static [(&'static str, &'static str)],
}

macro_rules! later {
    ($n:literal; $($m:ident, $file:literal, $code:literal, $name:literal, $windows:literal, $flag:expr;)*) => {
        $(#[path = $file] mod $m;)*
        pub const N: usize = $n;
        pub static ALL: [Later; N] = [$(Later { code: $code, name: $name, windows: $windows, flag: $flag, keys: &$m::KEYS, words: &$m::WORDS }),*];
    };
}

later! { 30;
    it, "lang/it.rs", "it", "Italiano", 0x10, Flag::Down([0x009246, 0xffffff, 0xce2b37]);
    nl, "lang/nl.rs", "nl", "Nederlands", 0x13, Flag::Across([0xae1c28, 0xffffff, 0x21468b]);
    cs, "lang/cs.rs", "cs", "Čeština", 0x05, Flag::Wedge(0xffffff, 0xd7141a, 0x11457e);
    sk, "lang/sk.rs", "sk", "Slovenčina", 0x1b, Flag::Across([0xffffff, 0x0b4ea2, 0xee1c25]);
    hu, "lang/hu.rs", "hu", "Magyar", 0x0e, Flag::Across([0xce2939, 0xffffff, 0x477050]);
    ro, "lang/ro.rs", "ro", "Română", 0x18, Flag::Down([0x002b7f, 0xfcd116, 0xce1126]);
    sv, "lang/sv.rs", "sv", "Svenska", 0x1d, Flag::Cross(0x006aa7, 0xfecc02, None);
    da, "lang/da.rs", "da", "Dansk", 0x06, Flag::Cross(0xc8102e, 0xffffff, None);
    nb, "lang/nb.rs", "nb", "Norsk bokmål", 0x14, Flag::Cross(0xba0c2f, 0xffffff, Some(0x00205b));
    fi, "lang/fi.rs", "fi", "Suomi", 0x0b, Flag::Cross(0xffffff, 0x003580, None);
    uk, "lang/uk.rs", "uk", "Українська", 0x22, Flag::Two(0x0057b7, 0xffd700);
    bg, "lang/bg.rs", "bg", "Български", 0x02, Flag::Across([0xffffff, 0x00966e, 0xd62612]);
    el, "lang/el.rs", "el", "Ελληνικά", 0x08, Flag::Greece(0x0d5eaf, 0xffffff);
    sr, "lang/sr.rs", "sr", "Srpski", 0, Flag::Across([0xc6363c, 0x0c4076, 0xffffff]);
    hr, "lang/hr.rs", "hr", "Hrvatski", 0, Flag::Across([0xff0000, 0xffffff, 0x171796]);
    pt_pt, "lang/pt_pt.rs", "pt-PT", "Português (Portugal)", 0, Flag::Portugal(0x006600, 0xff0000, 0xffe000);
    es_419, "lang/es_419.rs", "es-419", "Español (Latinoamérica)", 0, Flag::Down([0x006847, 0xffffff, 0xce1126]);
    id, "lang/id.rs", "id", "Bahasa Indonesia", 0x21, Flag::Two(0xff0000, 0xffffff);
    ms, "lang/ms.rs", "ms", "Bahasa Melayu", 0x3e, Flag::Malaysia(0xcc0001, 0xffffff, 0x010066, 0xffcc00);
    fil, "lang/fil.rs", "fil", "Filipino", 0x64, Flag::Wedge(0x0038a8, 0xce1126, 0xffffff);
    vi, "lang/vi.rs", "vi", "Tiếng Việt", 0x2a, Flag::Disc(0xda251d, 0xffff00);
    th, "lang/th.rs", "th", "ไทย", 0x1e, Flag::Five(0xa51931, 0xf4f5f8, 0x2d2a4a);
    hi, "lang/hi.rs", "hi", "हिन्दी", 0x39, Flag::Dotted([0xff9933, 0xffffff, 0x138808], 0x000080);
    bn, "lang/bn.rs", "bn", "বাংলা", 0x45, Flag::Disc(0x006a4e, 0xf42a41);
    ja, "lang/ja.rs", "ja", "日本語", 0x11, Flag::Disc(0xffffff, 0xbc002d);
    ko, "lang/ko.rs", "ko", "한국어", 0x12, Flag::Halves(0xffffff, 0xcd2e3a, 0x0047a0);
    ar, "lang/ar.rs", "ar", "العربية", 0x01, Flag::Dotted([0xce1126, 0xffffff, 0x141414], 0xc09300);
    fa, "lang/fa.rs", "fa", "فارسی", 0x29, Flag::Dotted([0x239f40, 0xffffff, 0xda0000], 0xda0000);
    he, "lang/he.rs", "he", "עברית", 0x0d, Flag::Striped(0xffffff, 0x0038b8);
    ur, "lang/ur.rs", "ur", "اردو", 0x20, Flag::Crescent(0x01411c, 0xffffff);
}

/// A text the code writes out, in the later language `n`, by its English.
pub fn word(n: u8, en: &str) -> Option<&'static str> {
    let words = ALL.get(n as usize)?.words;
    words.binary_search_by(|e| e.0.cmp(en)).ok().map(|i| words[i].1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a text takes in: `{0}`, `{1:N0}`..., sorted.
    fn taken(text: &str) -> Vec<&str> {
        let mut all: Vec<&str> = text.match_indices('{').filter_map(|(i, _)| text[i..].find('}').map(|end| &text[i..=i + end])).filter(|t| t.as_bytes()[1].is_ascii_digit()).collect();
        all.sort_unstable();
        all
    }

    #[test]
    fn every_later_language_has_every_text_and_takes_in_what_the_english_does() {
        let mut codes: Vec<&str> = ALL.iter().map(|l| l.code).collect();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), N);
        for l in &ALL {
            assert!(super::super::Lang::from_code(l.code).is_some() && !l.name.is_empty(), "{}", l.code);
            assert!(l.keys.windows(2).all(|w| w[0].0 < w[1].0) && l.words.windows(2).all(|w| w[0].0 < w[1].0), "{}", l.code);
            assert_eq!(l.keys.len(), super::super::EN.len(), "{}", l.code);
            for ((key, text), (en_key, en)) in l.keys.iter().zip(super::super::EN.iter()) {
                assert_eq!(key, en_key, "{}", l.code);
                assert!(!text.is_empty() && taken(text) == taken(en), "{} {key}: {text}", l.code);
            }
            for (en, text) in l.words {
                assert!(taken(text) == taken(en) && en.matches("\n\n").count() == text.matches("\n\n").count(), "{} {en}: {text}", l.code);
            }
            // What the first of the earlier later languages has by its English, these have.
            for (en, _) in super::super::more::FR_INLINE.iter() {
                assert!(l.words.binary_search_by(|e| e.0.cmp(en)).is_ok(), "{} {en}", l.code);
            }
            for (en, _) in crate::sky_texts::SKY.iter().chain(crate::sky_texts::SAID.iter()) {
                assert!(l.words.binary_search_by(|e| e.0.cmp(en)).is_ok(), "{} {en}", l.code);
            }
        }
    }
}
