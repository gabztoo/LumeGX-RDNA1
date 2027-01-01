//! The New Year's greeting in the launcher's other languages. English is in `new_year_glyphs.rs`.
//!
//! The lines are letter outlines with their triangles, shaped and cut up beforehand, so nothing here
//! needs a font or a text shaper. `assets/new-year/greetings-*.bin` hold them, several languages to a
//! file; only the one that is asked for is unpacked, once.
//!
//! Fonts, all under the SIL Open Font License 1.1 (see `assets/fonts/OFL-*.txt`), the first line's and
//! the quiet one's. Latin letters: Sansita Swashed, Corinthia (Vietnamese: Lobster, Corinthia).
//! Cyrillic: Lobster, Great Vibes. Greek: Playpen Sans, Mynerve. Chinese: Chiron GoRound TC, LXGW WenKai
//! TC. Japanese: Zen Maru Gothic, Klee One. Korean: Jua, Nanum Pen. Thai: Sriracha, Charm. Hindi: Kalam.
//! Bengali: Galada, Tiro Bangla, its digits Baloo Da 2. Arabic: Rakkas, Aref Ruqaa. Farsi: Lalezar,
//! Gulzar. Urdu: Noto Nastaliq Urdu. Hebrew: Playpen Sans Hebrew, Gveret Levin.

use crate::new_year::{Digits, Greeting, Outline, USUAL_DIGITS};
use std::sync::Mutex;

/// Each file: the languages one after another, as tag length, tag, length (u32), and the greeting.
static PACKS: &[&[u8]] = &[
    include_bytes!("../assets/new-year/greetings-ten.bin"),
    // Italian, Dutch, Czech, Hungarian, Ukrainian, Indonesian, Vietnamese (Latin American Spanish: as Spanish)
    include_bytes!("../assets/new-year/greetings-eight.bin"),
    // the rest, by what they need: leave a line out to leave its languages out (they greet in English then)
    include_bytes!("../assets/new-year/greetings-europe.bin"),
    include_bytes!("../assets/new-year/greetings-asia.bin"),
    include_bytes!("../assets/new-year/greetings-rtl.bin"),
];

static ENGLISH: Greeting = Greeting::ENGLISH;

/// The greeting in the launcher's language, by its tag (`Lang::code`): in that very language, or in
/// the nearest one there is ("es-MX": Spanish). English for any other.
pub fn of(code: &str) -> &'static Greeting {
    // Unpacked once and kept: the splash asks for it on every frame.
    static LAST: Mutex<Option<(String, &'static Greeting)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    match &*last {
        Some((c, g)) if c == code => g,
        _ => {
            let g = find(code).and_then(unpack).map_or(&ENGLISH, |g| &*Box::leak(Box::new(g)));
            *last = Some((code.to_owned(), g));
            g
        }
    }
}

/// Every language in the files: its tag and its greeting, still packed.
fn all() -> impl Iterator<Item = (&'static str, &'static [u8])> {
    PACKS.iter().flat_map(|&pack| {
        let mut rest = pack;
        std::iter::from_fn(move || {
            let (&n, r) = rest.split_first()?;
            let (tag, r) = r.split_at_checked(n as usize)?;
            let (len, r) = r.split_first_chunk::<4>()?;
            let (body, r) = r.split_at_checked(u32::from_le_bytes(*len) as usize)?;
            rest = r;
            Some((std::str::from_utf8(tag).ok()?, body))
        })
    })
}

fn find(code: &str) -> Option<&'static [u8]> {
    let code = code.replace('_', "-").to_ascii_lowercase();
    let code = match code.as_str() {
        "zh" | "zh-hans" | "zh-sg" => "zh-cn",
        "zh-hant" | "zh-hk" | "zh-mo" => "zh-tw",
        // other tags in use for the same languages
        "nb" | "nb-no" | "nn" | "nn-no" => "no",
        "iw" | "iw-il" => "he",
        "in" | "in-id" => "id",
        "tl" | "tl-ph" => "fil",
        "sr" | "sr-rs" | "sr-latn-rs" => "sr-latn",
        "sr-cyrl-rs" => "sr-cyrl",
        c => c,
    };
    let base = code.split('-').next().unwrap_or(code);
    let is = |want: &str| all().find(|(tag, _)| tag.eq_ignore_ascii_case(want));
    let near = || all().find(|(tag, _)| base != "zh" && tag.split('-').next().is_some_and(|t| t.eq_ignore_ascii_case(base)));
    is(code).or_else(|| is(base)).or_else(near).map(|(_, body)| body)
}

/// Whole numbers in groups of seven bits, low first; signed ones zigzag. Places in 1/1024 of the size.
struct Reader(&'static [u8]);
impl Reader {
    fn int(&mut self) -> Option<i32> {
        let (mut n, mut shift) = (0u32, 0);
        loop {
            let (&b, rest) = self.0.split_first()?;
            self.0 = rest;
            n |= u32::from(b & 127).checked_shl(shift)?;
            shift += 7;
            if b < 128 {
                return Some((n >> 1) as i32 ^ -((n & 1) as i32));
            }
        }
    }
    fn count(&mut self) -> Option<usize> {
        usize::try_from(self.int()?).ok().filter(|&n| n <= usize::from(u16::MAX))
    }
    fn scaled(&mut self, by: f32) -> Option<f32> {
        Some(self.int()? as f32 / by)
    }
    fn outline(&mut self) -> Option<Outline> {
        let (points, rings, triangles) = (self.count()?, self.count()?, self.count()?);
        let mut at = 0i32;
        let mut next = |r: &mut Self| {
            at = at.checked_add(r.int()?)?;
            u16::try_from(at).ok().filter(|&i| usize::from(i) <= points)
        };
        let rings: Vec<u16> = (0..rings).map(|_| next(self)).collect::<Option<_>>()?;
        let (mut x, mut y) = (0i32, 0i32);
        let mut pts = Vec::with_capacity(points);
        for _ in 0..points {
            x = x.checked_add(self.int()?)?;
            y = y.checked_add(self.int()?)?;
            pts.push([x as f32 / 1024.0, y as f32 / 1024.0]);
        }
        let mut at = 0i32;
        let mut tris = Vec::with_capacity(triangles * 3);
        for _ in 0..triangles * 3 {
            at = at.checked_add(self.int()?)?;
            tris.push(u16::try_from(at).ok().filter(|&i| usize::from(i) < points)?);
        }
        Some(Outline { pts: pts.leak(), rings: rings.leak(), tris: tris.leak() })
    }
}

fn unpack(body: &'static [u8]) -> Option<Greeting> {
    let (&flags, rest) = body.split_first()?;
    let r = &mut Reader(rest);
    let happy_x = [r.scaled(1024.0)?, r.scaled(1024.0)?];
    let happy_at = (r.scaled(10.0)?, 566.0, r.scaled(10.0)?);
    let peace_x = [r.scaled(1024.0)?, r.scaled(1024.0)?];
    let peace_at = (r.scaled(10.0)?, 566.0, r.scaled(10.0)?);
    let happy = [r.outline()?, r.outline()?, r.outline()?, r.outline()?];
    let peace = r.outline()?;
    // flags: 1 right to left, 2 counts in Buddhist years, 4 has its own digits
    let digits = if flags & 4 == 0 {
        &USUAL_DIGITS
    } else {
        let mut widths = [0.0; 10];
        let mut shapes = Vec::with_capacity(10);
        for w in &mut widths {
            *w = r.scaled(1024.0)?;
            shapes.push(r.outline()?);
        }
        let shapes: Box<[Outline; 10]> = shapes.try_into().ok()?;
        Box::leak(Box::new(Digits { shapes: Box::leak(shapes), widths }))
    };
    Some(Greeting { happy: Box::leak(Box::new(happy)), happy_x, happy_at, peace: Box::leak(Box::new(peace)), peace_x, peace_at, rtl: flags & 1 != 0, buddhist: flags & 2 != 0, digits })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_has_sound_letters() {
        for (code, body) in all() {
            let g = unpack(body).unwrap_or_else(|| panic!("{code} can be read"));
            assert!(std::ptr::eq(find(code).unwrap(), body), "{code} is found by its own tag");
            assert!(!g.peace.pts.is_empty() && g.happy.iter().filter(|o| !o.pts.is_empty()).count() > 1, "{code} has words");
            assert!((10.0..60.0).contains(&g.happy_at.0) && (10.0..60.0).contains(&g.peace_at.0), "{code} has sizes");
            for o in g.happy.iter().chain([g.peace]) {
                assert_eq!(o.rings.last().map_or(0, |&e| usize::from(e)), o.pts.len(), "{code}");
                assert_eq!(o.tris.is_empty(), o.pts.is_empty(), "{code}");
            }
        }
    }

    #[test]
    fn the_eight_after_them_are_there() {
        for code in ["it", "nl", "cs", "hu", "uk", "id", "vi", "es-419", "it-IT", "uk-UA", "vi-VN"] {
            assert!(!std::ptr::eq(of(code), &ENGLISH), "{code}");
        }
        assert!(std::ptr::eq(find("es-419").unwrap(), find("es").unwrap()));
    }

    #[test]
    fn the_new_languages_are_there() {
        for code in ["it", "nl", "cs", "sk", "hu", "uk", "ro", "el", "bg", "sr", "sr-Latn", "sr-Cyrl", "hr", "sv", "da", "no", "nb", "fi", "pt-PT", "es-419", "ja", "ko", "id", "ms", "fil", "vi", "th", "hi", "bn", "ar", "fa", "he", "ur"] {
            assert!(!std::ptr::eq(of(code), &ENGLISH), "{code}");
        }
        for code in ["ar", "fa", "he", "ur", "th", "de", "bn"] {
            let g = of(code);
            assert_eq!((g.rtl, g.buddhist), (matches!(code, "ar" | "fa" | "he" | "ur"), code == "th"), "{code}");
            assert_eq!(std::ptr::eq(g.digits, &USUAL_DIGITS), code != "bn", "{code}");
            assert!(g.digits.shapes.iter().all(|o| !o.pts.is_empty()) && g.digits.widths.iter().all(|&w| w > 0.3), "{code}");
        }
        assert!(!std::ptr::eq(find("pt-PT").unwrap(), find("pt-BR").unwrap()));
        assert!(std::ptr::eq(find("es-419").unwrap(), find("es").unwrap()));
    }

    #[test]
    fn the_launchers_languages_are_there() {
        for code in ["es", "pt-BR", "fr", "pl", "ru", "de", "tr", "zh-CN", "zh-TW"] {
            assert!(!std::ptr::eq(of(code), &ENGLISH), "{code}");
        }
        assert!(std::ptr::eq(find("zh-Hant").unwrap(), find("zh-TW").unwrap()));
        assert!(std::ptr::eq(find("de_AT").unwrap(), find("de").unwrap()));
        assert!(std::ptr::eq(of("en"), &ENGLISH) && std::ptr::eq(of("xx"), &ENGLISH) && std::ptr::eq(of(""), &ENGLISH));
    }
}
