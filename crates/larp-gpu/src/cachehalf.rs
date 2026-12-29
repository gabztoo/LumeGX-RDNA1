//! `LARP_CACHE_HALF=1`: the title's light cache takes up half as many of its probes a frame, with the title's own ray-traced light.
//!
//! The cache (`CS_IrradianceCache_*`) keeps the light met at some 20,000 places, and each frame sends rays from and lights again as many of
//! them as its two budgets allow: 256 of those just come into use and 256 of the others, taken from a list in the order in which they are
//! due. A place left out stays in the list and is taken in a later frame. In every frame recorded both were used up, so with half of them the
//! same work is done in twice the frames. The new light of a place replaces the old, whole (`CS_IrradianceCache_Shade` reads nothing of
//! before), so there is no weight or count of frames to be changed with it: light only comes into the cache later, twice as late
//! where the list keeps its length, and later still where more places come into use than are taken up (on the move, say).
//!
//! The two numbers are the title's data. Its settings file may set them again as it is read (0x1457855f0), so they are looked at each frame.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicI32, AtomicU64, AtomicUsize, Ordering::Relaxed};

/// The build it is known for (the start of the BLAKE3 of its executable), and the two budgets: new places, others.
const BUILD: &str = "b99f876b74d4a77f";
const BUDGETS: usize = 0x6B4_DD80;
const WHOLE: i32 = 256;

static BASE: AtomicUsize = AtomicUsize::new(0);

/// `LARP_CACHE_HALF`, or without it `LARP_LIGHT_HALF` (all halves at once).
fn asked(own: Option<&str>, all: Option<&str>) -> bool {
    own.or(all).is_some_and(|v| v.trim() == "1")
}

fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let var = |name: &str| std::env::var(name).ok();
        larp_shader::emit::lowered_walks() && asked(var("LARP_CACHE_HALF").as_deref(), var("LARP_LIGHT_HALF").as_deref())
    })
}

/// Halves those of the budgets that are the title's own number; any other is left. What they are then.
fn halve(budgets: &[AtomicI32; 2]) -> [i32; 2] {
    budgets.each_ref().map(|b| {
        let _ = b.compare_exchange(WHOLE, WHOLE / 2, Relaxed, Relaxed);
        b.load(Relaxed)
    })
}

/// # Safety
/// The title's executable of this hash is mapped at `base`, its data writable, and stays so.
pub unsafe fn install(blake3_hex: &str, base: usize) {
    if !wanted() {
        return;
    }
    if !blake3_hex.to_ascii_lowercase().starts_with(BUILD) {
        tracing::warn!("light cache at half its budget: not known for this build of the title; left as it is");
        return;
    }
    BASE.store(base, Relaxed);
    each_frame();
}

/// In a frame of the title's light: the budgets are half, whatever set them since. Says so whenever they change.
pub(crate) fn each_frame() {
    static WERE: AtomicU64 = AtomicU64::new(u64::MAX);
    let base = BASE.load(Relaxed);
    if base == 0 {
        return;
    }
    // SAFETY: two aligned words of the title's data, in the image that stays mapped; the title reads and writes them whole.
    let are = halve(unsafe { &*((base + BUDGETS) as *const [AtomicI32; 2]) });
    let now = u64::from(are[0] as u32) << 32 | u64::from(are[1] as u32);
    if WERE.swap(now, Relaxed) != now {
        if are == [WHOLE / 2; 2] {
            tracing::info!(new_places = are[0], others = are[1], "light cache: half as many places a frame (LARP_CACHE_HALF)");
        } else {
            tracing::warn!(new_places = are[0], others = are[1], "light cache at half its budget: the title's numbers are not both as expected; what is not 256 is left as it is");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_own_switch_goes_before_the_one_for_all() {
        let ask = [(None, None), (Some("1"), None), (None, Some(" 1 ")), (Some("0"), Some("1")), (Some("1"), Some("0")), (None, Some("0"))];
        assert_eq!(ask.map(|(own, all)| asked(own, all)), [false, true, true, false, true, false]);
    }

    #[test]
    fn only_the_titles_own_number_is_halved_and_once() {
        let budgets = [AtomicI32::new(256), AtomicI32::new(256)];
        assert_eq!([halve(&budgets), halve(&budgets)], [[128, 128]; 2]);
        // set again by the title's settings file; and to a number of its own
        budgets[1].store(256, Relaxed);
        budgets[0].store(300, Relaxed);
        assert_eq!(halve(&budgets), [300, 128]);
    }
}
