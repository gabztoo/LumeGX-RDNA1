//! The icon movie of prompts that follow the device in use ([`super::live`]): the title's own, or
//! with a PlayStation pad's symbols, and beside its icons a class for each pair of an icon and
//! keys. An instance holds both pictures and each frame shows the one of the device in use.
//!
//! The live classes and the way they ask for the look are from larpcity/larp
//! (crates/larp-game/src/prompts.rs, 27ca307b; GPL-3.0-or-later), here for two looks and for any
//! number of key caps.

use std::collections::{BTreeMap, HashMap, HashSet};

use larp_formats::abc::{Abc, Body, Code, SPRITE_ASSET_ANCESTRY};
use larp_formats::gfx::{self, Movie, ShapeBody, SpriteCopy};

use super::live::{FIRST, Pair};
use super::{BLACK, Glyph, Icons, Refusal, Style, WHITE, cap, icon_number, label, read_icons};

/// The start of the class name of each of the title's icons; the number follows it.
pub(crate) const ICON_CLASS: &[u8] = b"platform_xbsx.input_icons.Main_Button_";
/// The classes the pictures are copied under.
const PADS: &[u8] = b"platform_pads.input_icons.Main_Button_";
const KEYS: &[u8] = b"platform_keys.input_icons.Main_Button_";

/// The class a live icon looks up each frame: the lookup hook answers it with the marker of the
/// look in use, a pad's or the keys'.
pub(crate) const LOOK_PROBE: &[u8] = b"larp_look.Current";
pub(crate) const LOOK_MARKERS: [&[u8]; 2] = [b"larp_look.Pad", b"larp_look.Keys"];
/// The base of the live classes.
const LIVE_BASE: &[u8] = b"larp_live.LiveIcon";

pub(crate) fn class(start: &[u8], number: u32) -> Vec<u8> {
    [start, number.to_string().as_bytes()].concat()
}

/// The movie `original` with every key cap of `caps` drawn in place of one of its icons: movies
/// enough for them all, and for each cap that can be drawn its movie and the number of the icon.
fn key_movies(
    icons: &Icons,
    caps: &[&[String]],
    glyph: &dyn Fn(char) -> Option<Glyph>,
) -> Result<(Vec<Vec<u8>>, Vec<Option<(usize, u32)>>), Refusal> {
    let mut asked = HashSet::new();
    let mut glyphs: HashMap<char, Glyph> = HashMap::new();
    for character in caps.iter().flat_map(|keys| keys.iter()).flat_map(|key| key.chars()) {
        if asked.insert(character)
            && let Some(found) = glyph(character)
        {
            glyphs.insert(character, found);
        }
    }
    let places: Vec<&(u32, Vec<u16>)> = icons.icons.iter().filter(|(_, shapes)| shapes.len() >= 2).collect();
    if places.is_empty() {
        return Err(Refusal::NothingDrawn);
    }
    let (mut movies, mut drawn) = (Vec::new(), Vec::new());
    for caps in caps.chunks(places.len()) {
        let mut bodies: Vec<ShapeBody> = Vec::new();
        for (keys, (number, shapes)) in caps.iter().zip(&places) {
            let [back, front, rest @ ..] = shapes.as_slice() else {
                return Err(Refusal::Unreadable);
            };
            let words: Vec<&str> = keys.iter().map(String::as_str).collect();
            // No key: nothing at all.
            let (cap, label) = if words.is_empty() {
                (Vec::new(), Some(Vec::new()))
            } else {
                (vec![cap()], label(&words, &glyphs))
            };
            let Some(label) = label.and_then(|label| gfx::shape(*front, BLACK, &label)) else {
                drawn.push(None);
                continue;
            };
            bodies.push(gfx::shape(*back, WHITE, &cap).ok_or(Refusal::Unreadable)?);
            bodies.push(label);
            for &shape in rest {
                bodies.push(gfx::shape(shape, BLACK, &[]).ok_or(Refusal::Unreadable)?);
            }
            drawn.push(Some((movies.len(), *number)));
        }
        movies.push(icons.movie.replace_shapes(&bodies).ok_or(Refusal::Unreadable)?);
    }
    Ok((movies, drawn))
}

/// The sprite of each icon number: the first class that ends in it.
fn sprites(movie: &Movie) -> Option<BTreeMap<u32, u16>> {
    let mut sprites = BTreeMap::new();
    for (sprite, name) in movie.classes()? {
        if let Some(number) = icon_number(name) {
            sprites.entry(number).or_insert(sprite);
        }
    }
    Some(sprites)
}

/// Defines the markers, the base of the live classes and one live class for each `(number, pad's
/// class, keys' class)`.
fn live_classes(abc: &mut Abc, live: &[(u32, Vec<u8>, Vec<u8>)]) -> Option<()> {
    let object = abc.ancestry(&SPRITE_ASSET_ANCESTRY[..1]);
    let sprite = abc.ancestry(&SPRITE_ASSET_ANCESTRY[..6]);
    let markers = LOOK_MARKERS.iter().map(|marker| abc.class_name(marker)).collect::<Option<Vec<u32>>>()?;
    for &marker in &markers {
        let code = Code::new().getlocal(0).pushscope().getlocal(0).constructsuper(0).returnvoid();
        abc.class(marker, &object, Body { parameters: 0, max_stack: 1, locals: 1, code }, &[], Vec::new())?;
    }
    let slots = [abc.qname(b"", b"larpPad"), abc.qname(b"", b"larpKeys")];
    let frame = abc.qname(b"", b"larpFrame");
    let add_child = abc.qname(b"", b"addChild");
    let add_listener = abc.qname(b"", b"addEventListener");
    let enter_frame = abc.string(b"enterFrame");
    let domain = abc.qname(b"flash.system", b"ApplicationDomain");
    let current_domain = abc.qname(b"", b"currentDomain");
    let get_definition = abc.qname(b"", b"getDefinition");
    let visible = abc.qname(b"", b"visible");
    let probe = abc.string(LOOK_PROBE);
    let base = abc.class_name(LIVE_BASE)?;

    // constructor(pad, keys): an instance of each as children; the frame handler now and on every
    // frame, by a weak listener, so that it does not keep the icon alive.
    let mut code = Code::new().getlocal(0).pushscope().getlocal(0).constructsuper(0);
    for (parameter, &slot) in (1..).zip(&slots) {
        code = code.getlocal(0).getlocal(parameter).construct(0).setproperty(slot);
    }
    for &slot in &slots {
        code = code.getlocal(0).getlocal(0).getproperty(slot).callpropvoid(add_child, 1);
    }
    code = code
        .getlocal(0)
        .pushstring(enter_frame)
        .getlocal(0)
        .getproperty(frame)
        .pushfalse()
        .pushbyte(0)
        .pushtrue()
        .callpropvoid(add_listener, 5)
        .getlocal(0)
        .pushnull()
        .callpropvoid(frame, 1)
        .returnvoid();
    let constructor = Body { parameters: 2, max_stack: 8, locals: 3, code };
    // larpFrame(event): the keys' instance is visible when the probe answers with their marker,
    // the pad's when it answers with anything else.
    let code = Code::new()
        .getlocal(0)
        .pushscope()
        .getlex(domain)
        .getproperty(current_domain)
        .pushstring(probe)
        .callproperty(get_definition, 1)
        .setlocal(2)
        .getlocal(0)
        .getproperty(slots[1])
        .getlocal(2)
        .getlex(markers[1])
        .strictequals()
        .setproperty(visible)
        .getlocal(0)
        .getproperty(slots[0])
        .getlocal(2)
        .getlex(markers[1])
        .strictequals()
        .not()
        .setproperty(visible)
        .returnvoid();
    let on_frame = Body { parameters: 1, max_stack: 6, locals: 3, code };
    abc.class(base, &sprite, constructor, &slots, vec![(frame, on_frame)])?;

    let mut ancestry = sprite;
    ancestry.push(base);
    for (number, pad, keys) in live {
        let name = abc.class_name(&class(ICON_CLASS, *number))?;
        let (pad, keys) = (abc.class_name(pad)?, abc.class_name(keys)?);
        let code = Code::new().getlocal(0).pushscope().getlocal(0).getlex(pad).getlex(keys).constructsuper(2).returnvoid();
        abc.class(name, &ancestry, Body { parameters: 0, max_stack: 3, locals: 1, code }, &[], Vec::new())?;
    }
    Some(())
}

/// The movie to serve for the icon movie `original`, with `pairs`' classes, numbered from
/// [`FIRST`] on, and how many of them it has. A pair is left out when the title's icon in it cannot
/// be copied; a pair whose keys cannot be drawn shows the pad's picture always.
pub(crate) fn draw(
    original: &[u8],
    pad: Option<Style>,
    pairs: &[Pair],
    glyph: &dyn Fn(char) -> Option<Glyph>,
) -> Result<(Vec<u8>, usize), Refusal> {
    let icons = read_icons(original)?;
    let restyled = match pad {
        Some(Style::PlayStation) => super::playstation::playstation(original, glyph).ok(),
        _ => None,
    };
    let base = read_icons(restyled.as_deref().unwrap_or(original))?;

    let mut caps: Vec<&[String]> = pairs.iter().map(|p| p.keys.as_slice()).collect();
    caps.sort_unstable();
    caps.dedup();
    let (movies, drawn) = key_movies(&icons, &caps, glyph)?;
    let movies: Vec<Movie> = movies.iter().map(|m| Movie::parse(m)).collect::<Option<_>>().ok_or(Refusal::Unreadable)?;
    // Redrawn or not, a movie keeps its sprites.
    let sprites = sprites(&icons.movie).ok_or(Refusal::Unreadable)?;
    let mut copies = Vec::new();
    for (at, drawn) in (0u32..).zip(&drawn) {
        if let Some((movie, number)) = drawn {
            let sprite = *sprites.get(number).ok_or(Refusal::Unreadable)?;
            copies.push(SpriteCopy { from: &movies[*movie], sprite, class: class(KEYS, at) });
        }
    }
    let wanted: HashSet<u32> = pairs.iter().map(|p| p.pad).collect();
    let mut on_pad = HashSet::new();
    for (number, _) in base.icons.iter().filter(|(number, _)| wanted.contains(number)) {
        if let Some(&sprite) = sprites.get(number) {
            copies.push(SpriteCopy { from: &base.movie, sprite, class: class(PADS, *number) });
            on_pad.insert(*number);
        }
    }

    let live: Vec<(u32, Vec<u8>, Vec<u8>)> = (FIRST..)
        .zip(pairs)
        .filter_map(|(number, pair)| {
            let at = caps.binary_search(&pair.keys.as_slice()).ok()?;
            let keys = drawn[at].map(|_| class(KEYS, at as u32));
            let pad = on_pad.contains(&pair.pad).then(|| class(PADS, pair.pad));
            match (pad, keys) {
                (Some(pad), keys) => Some((number, pad.clone(), keys.unwrap_or(pad))),
                (None, Some(keys)) if pair.pad == 0 => Some((number, keys.clone(), keys)),
                _ => None,
            }
        })
        .collect();
    if live.is_empty() {
        return Err(Refusal::NothingDrawn);
    }
    let mut abc = Abc::new();
    for copy in &copies {
        abc.sprite_asset(&copy.class).ok_or(Refusal::Unreadable)?;
    }
    live_classes(&mut abc, &live).ok_or(Refusal::Unreadable)?;
    let abc = abc.do_abc().ok_or(Refusal::Unreadable)?;
    let movie = base.movie.with_sprite_copies(&copies, &abc).ok_or(Refusal::Unreadable)?;
    Ok((movie, live.len()))
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{icon_movie, known_icons};
    use super::*;
    use larp_formats::gfx::{Contour, Edge};

    fn square(character: char) -> Option<Glyph> {
        (character != '?').then(|| Glyph {
            contours: vec![Contour {
                start: [0.0, 0.0],
                edges: [[0.0, 0.5], [0.5, 0.5], [0.5, 0.0], [0.0, 0.0]].map(Edge::Line).to_vec(),
            }],
            advance_ems: 0.6,
        })
    }

    fn pair(pad: u32, keys: &[&str]) -> Pair {
        Pair { pad, keys: keys.iter().map(|&k| k.to_owned()).collect() }
    }

    fn names(movie: &[u8]) -> Vec<String> {
        let movie = Movie::parse(movie).unwrap();
        movie.classes().unwrap().iter().map(|(_, name)| String::from_utf8_lossy(name).into_owned()).collect()
    }

    fn holds(movie: &[u8], text: &str) -> bool {
        movie.windows(text.len()).any(|w| w == text.as_bytes())
    }

    #[test]
    fn each_pair_has_a_class_and_each_key_cap_a_picture() {
        let original = icon_movie(&known_icons());
        let pairs = [pair(32, &["Space"]), pair(30, &["Space"]), pair(19, &["A", "D"]), pair(32, &[]), pair(0, &["F"])];
        let (movie, live) = draw(&original, None, &pairs, &square).unwrap();
        assert_eq!(live, pairs.len());
        let names = names(&movie);
        // Four caps (Space once), three of the pad's icons.
        assert_eq!(names.iter().filter(|n| n.starts_with("platform_keys")).count(), 4);
        assert_eq!(names.iter().filter(|n| n.starts_with("platform_pads")).count(), 3);
        for number in FIRST..FIRST + 5 {
            assert!(holds(&movie, &format!("Main_Button_{number}")), "{number}");
        }
        assert_eq!(movie[4..8], u32::try_from(movie.len()).unwrap().to_le_bytes());
        // The title's own icons are as they were.
        let was = super::super::read_icons(&original).unwrap().icons;
        assert_eq!(super::super::read_icons(&movie).unwrap().icons, was);
    }

    #[test]
    fn more_caps_than_the_title_has_icons_are_drawn_all() {
        let original = icon_movie(&known_icons());
        let pairs: Vec<Pair> = (0..100).map(|n| pair(30, &[format!("K{n}").as_str()])).collect();
        let (movie, live) = draw(&original, None, &pairs, &square).unwrap();
        assert_eq!(live, 100);
        assert_eq!(names(&movie).iter().filter(|n| n.starts_with("platform_keys")).count(), 100);
    }

    #[test]
    fn a_key_without_a_glyph_shows_the_pads_picture_and_an_unknown_icon_is_left_out() {
        let original = icon_movie(&known_icons());
        let (movie, live) = draw(&original, None, &[pair(30, &["?"]), pair(3, &["F"])], &square).unwrap();
        assert_eq!(live, 1);
        assert!(holds(&movie, "Main_Button_1024") && !holds(&movie, "Main_Button_1025"));
        assert_eq!(draw(&original, None, &[pair(0, &["?"])], &square).unwrap_err(), Refusal::NothingDrawn);
    }

    #[test]
    fn another_movie_is_refused() {
        assert_eq!(draw(b"GFX", None, &[pair(30, &["F"])], &square).unwrap_err(), Refusal::NotIconMovie);
    }
}
