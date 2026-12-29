//! What our passes take from the title's tables: each place as its program names it, so slot and entry, whether it is read, written or a
//! block of constants, how wide an entry is where that is known, and how many bytes are read there at least. Checked each time it is taken:
//! a place of another kind or width is refused, and the pass then stays out and says so ([`missing`]). A list read with the wrong width is
//! no error to anybody else, and gives another cell's number for a cell.
use super::*;

/// The title's irradiance cache and world probes have five levels of 32,768 cells, 32,768 and 4,096 entries; at its global illumination
/// quality "low" three levels, 24,576 and 3,072 entries. The tiles lie the same way in either, 128 beside each other, and the frame's
/// constants say how many levels there are, which our programs go by. So the smaller is what a table has at least.
pub(super) const CELLS_A_LEVEL: u64 = 32768;
pub(super) const LEVELS_LEAST: u64 = 3;
pub(super) const CACHE_LEAST: u64 = 24576;
pub(super) const WORLD_LEAST: u64 = 3072;
/// The slot of the constants (`unused5`) with how many entries the title's buffers have that a pass takes by number: a root view has no end
/// of its own, and what the title's list or an older frame of ours names past it is left out.
pub(super) const C_ENTRIES: u32 = 22;
/// As many as fit each of `buffers` (their bytes, and an entry's), and no more than our programs know.
pub(super) fn entries(buffers: &[(u64, u64)], most: u64) -> u32 {
    buffers.iter().map(|b| b.0 / b.1).min().unwrap_or(0).min(most) as u32
}
/// Whether a picture of tiles `side` texels wide with their border lies as our programs take it: 128 tiles beside each other. (At global
/// illumination quality "ultra" the world probes' are 34 wide: ours would write over others.)
pub(super) fn laid_out(picture: &ID3D12Resource, side: u64) -> bool {
    // SAFETY: a plain query of a live resource.
    unsafe { picture.GetDesc() }.Width == 128 * side
}

/// As what the title's program names a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Read,
    Written,
    Constants,
}
/// A place: its slot and entry, its kind, the bytes of an entry of it (0: not asked), the bytes read there at least, and its name.
#[derive(Clone, Copy, Debug)]
pub(super) struct Place(pub u8, pub u32, pub Kind, pub u32, pub u64, pub &'static str);

/// Why a place is not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Wrong {
    NotBound,
    Kind,
    Width(u32),
    Short(u64),
    NoCopy,
}
impl std::fmt::Display for Wrong {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Wrong::NotBound => write!(f, "nothing is bound there"),
            Wrong::Kind => write!(f, "it is bound as something else"),
            Wrong::Width(w) => write!(f, "its entries are {w} bytes wide"),
            Wrong::Short(n) => write!(f, "it has {n} bytes"),
            Wrong::NoCopy => write!(f, "it has no copy on the card"),
        }
    }
}

/// The view at a place, if it is of its kind, width and length. (A texture has neither width nor length here.)
pub(super) fn view_at<'a>(views: &'a Views, &Place(slot, entry, kind, width, bytes, _): &Place) -> Result<&'a View, Wrong> {
    let v = view(views, slot, entry).ok_or(Wrong::NotBound)?;
    let is = match v {
        View::Constant(..) => Kind::Constants,
        View::Unordered(..) | View::Placed(true, ..) => Kind::Written,
        View::Shader(..) | View::Placed(false, ..) => Kind::Read,
        _ => return Err(Wrong::Kind),
    };
    if is != kind {
        return Err(Wrong::Kind);
    }
    if width != 0 {
        let has = crate::descriptor::host::view_stride(v).unwrap_or(0);
        if has != width {
            return Err(Wrong::Width(has));
        }
    }
    if bytes != 0 {
        let has = match v {
            View::Constant(_, len) => u64::from(*len),
            v => crate::descriptor::host::buffer_range(v).map_or(0, |r| r.1),
        };
        if has < bytes {
            return Err(Wrong::Short(has));
        }
    }
    Ok(v)
}
/// The card's copy of the buffer there. A block of constants is brought up to date for `list`; for the rest the program's own bind does it.
pub(super) fn words_at(list: &HostList, views: &Views, place: &Place) -> Result<Words, Wrong> {
    match view_at(views, place)? {
        View::Constant(..) => bounce::constants(list, views, place.0, place.1),
        v => words_of(v),
    }
    .ok_or(Wrong::NoCopy)
}
/// The host's copy of the texture there.
pub(super) fn picture_at(views: &Views, place: &Place) -> Result<Arc<crate::resource::HostTexture>, Wrong> {
    texture_of(view_at(views, place)?).map(|t| t.1).ok_or(Wrong::NoCopy)
}

/// What one pass could not have: said at once, and every minute for as long as it lasts, with how often it was.
pub(super) struct Missing {
    times: AtomicU64,
    said: Mutex<Option<std::time::Instant>>,
}
impl Missing {
    pub(super) const fn new() -> Missing {
        Missing { times: AtomicU64::new(0), said: Mutex::new(None) }
    }
    /// `pass`: whose, `so`: what is then as without it.
    pub(super) fn say(&self, pass: &str, what: &str, so: &str) {
        let times = self.times.fetch_add(1, Relaxed) + 1;
        if title::due(&self.said, 60) {
            tracing::warn!("{pass}: the title's {what} could not be had, {times} times so far: {so}");
        }
    }
    /// `had`, or none with a word about `place`.
    pub(super) fn or_say<T>(&self, had: Result<T, Wrong>, place: &Place, pass: &str, so: &str) -> Option<T> {
        had.map_err(|why| self.say(pass, &format!("{} ({why})", place.5), so)).ok()
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A buffer view of `n` entries of `stride` bytes at `address`, with no resource of the title's.
    pub(in crate::screenprobes) fn placed(written: bool, address: u64, n: u32, stride: u32) -> View {
        let (mut resource, mut desc) = ([0u32; 14], [0u32; 16]);
        resource[0] = 1;
        // (An unordered view has no swizzle, and its count and stride come two words sooner.)
        if written {
            (desc[1], desc[4], desc[5]) = (1, n, stride);
        } else {
            (desc[1], desc[2], desc[6], desc[7]) = (1, 0x1688, n, stride);
        }
        (desc[10], desc[11]) = (address as u32, (address >> 32) as u32);
        View::Placed(written, resource, desc)
    }

    #[test]
    fn a_place_is_taken_as_what_it_is_alone() {
        let views = [("compute", 1u8, 0u32, placed(false, 1 << 20, 100, 8)), ("compute", 1, 6, placed(true, 1 << 21, 100, 4)), ("compute", 1, 7, View::Constant(1 << 22, 256))];
        let of = |p| view_at(&views, &p).map(|_| ());
        for good in [Place(1, 0, Kind::Read, 8, 800, ""), Place(1, 0, Kind::Read, 0, 0, ""), Place(1, 6, Kind::Written, 4, 400, ""), Place(1, 7, Kind::Constants, 0, 256, "")] {
            assert_eq!(of(good), Ok(()), "{good:?}");
        }
        assert_eq!(of(Place(1, 0, Kind::Read, 4, 0, "")), Err(Wrong::Width(8)), "a list of pairs read word by word");
        assert_eq!(of(Place(1, 0, Kind::Constants, 0, 0, "")), Err(Wrong::Kind), "a plain buffer taken for constants");
        assert_eq!([Place(1, 7, Kind::Read, 0, 0, ""), Place(1, 0, Kind::Written, 0, 0, ""), Place(1, 6, Kind::Read, 0, 0, "")].map(of), [Err(Wrong::Kind); 3]);
        assert_eq!(of(Place(1, 0, Kind::Read, 8, 808, "")), Err(Wrong::Short(800)));
        assert_eq!(of(Place(1, 1, Kind::Read, 0, 0, "")), Err(Wrong::NotBound));
    }

    /// The tables of the title at its global illumination quality "low" and at the others, as it makes them (0x140CD3B40): each place of ours
    /// is taken in both, and one shorter than the smaller is not.
    #[test]
    fn the_titles_smaller_cache_is_taken_too() {
        for (levels, cells, probes) in [(3u32, 24_576u32, 3_072u32), (5, 32_768, 4_096)] {
            let marks = placed(true, 1 << 22, levels * 32_768, 1);
            let cache = [("compute", 1u8, 10u32, placed(true, 1 << 23, cells * 6, 64)), ("compute", 1, 8, marks.clone()), ("compute", 1, 9, placed(true, 1 << 24, cells, 4))];
            for p in &bounce::PLACES[3..6] {
                assert!(view_at(&cache, p).is_ok(), "{levels}: {p:?}");
            }
            let world = [("compute", 1u8, 10u32, placed(true, 1 << 23, probes * 24, 64)), ("compute", 0, 91, marks.clone()), ("compute", 1, 9, placed(true, 1 << 24, probes, 4))];
            for p in &world::PLACES[3..6] {
                assert!(view_at(&world, p).is_ok(), "{levels}: {p:?}");
            }
            for p in [&sun::IN_USE[4], &sun::ASKED_ONLY[4]] {
                assert!(view_at(&[("compute", 1, 6, marks.clone())], p).is_ok(), "{levels}: {p:?}");
            }
        }
        let short = [("compute", 1u8, 10u32, placed(true, 1 << 23, 24_575 * 6, 64)), ("compute", 1, 8, placed(true, 1 << 22, 2 * 32_768, 1))];
        assert_eq!([3, 4].map(|k| view_at(&short, &bounce::PLACES[k]).err()), [Some(Wrong::Short(24_575 * 384)), Some(Wrong::Short(65_536))]);
    }

    /// Every place of the passes over the title's cache, its world probes and its sun, as the resource lists in the title's programs name it.
    #[test]
    fn the_titles_programs_name_them_so() {
        use Kind::{Constants, Read, Written};
        let of = |p: &[Place]| p.iter().map(|p| (p.0, p.1, p.2)).collect::<Vec<_>>();
        // CS_IrradianceCache_ShadowTrace, both.
        assert_eq!(of(&sun::IN_USE), [(1, 0, Read), (0, 20, Read), (1, 2, Read), (1, 1, Read), (1, 6, Written)]);
        assert_eq!(of(&sun::ASKED_ONLY), [(1, 5, Read), (0, 20, Read), (1, 2, Read), (1, 1, Read), (1, 6, Written)]);
        // CS_IrradianceCache_GatherVBuffer and the world probes', both of each.
        assert_eq!(of(&bounce::PLACES), [(1, 0, Read), (0, 20, Read), (1, 17, Constants), (1, 10, Written), (1, 8, Written), (1, 9, Written), (1, 15, Written)]);
        assert_eq!(of(&world::PLACES), [(1, 0, Read), (0, 20, Read), (1, 17, Constants), (1, 10, Written), (0, 91, Written), (1, 9, Written), (1, 15, Written)]);
        // CS_ShadeAlpha: the constants, the world probes' table, the camera's rows.
        // CS_RayMiss: the rays' words, their depths, the camera's rows, the exposure's record.
        assert_eq!(of(&mirror::PLACES), [(1, 11, Read), (1, 12, Read), (1, 8, Constants), (0, 22, Constants)]);
        assert_eq!(of(&smoke::PLACES), [(0, 20, Read), (0, 37, Read), (1, 7, Constants)]);
        // Their lists are pairs: what is asked for, and its tile.
        assert_eq!([sun::IN_USE[0].3, sun::ASKED_ONLY[0].3, bounce::PLACES[0].3, world::PLACES[0].3], [8, 4, 8, 8]);
    }
}
