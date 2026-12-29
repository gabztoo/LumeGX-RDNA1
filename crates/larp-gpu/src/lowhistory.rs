//! With every probe's own rays (`crate::swrtevery`) the title's lowest level of indirect light keeps its light over frames as the others do;
//! `LARP_LIGHT_LOW_HISTORY=0` disables this. With the title's own builder and walks, opt in with `LARP_LIGHT_LOW_HISTORY=1`.
//!
//! Each of the title's four levels has 256 bytes of settings. The byte at 16 says whether it makes the picture (two, one a frame, two bytes a
//! pixel) by which its last step judges whether what it has from before still holds. The lowest level alone has 0 there: its light is each
//! frame's own, which with few rays flickers. The byte is set before any title code runs, so before those pictures are made; nothing else in the
//! title reads it.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

/// The build it is known for (the start of the BLAKE3 of its executable), the levels' settings, and the pictures (two pointers).
const BUILD: &str = "b99f876b74d4a77f";
const LEVELS: usize = 0x6B4_D760;
const LEVEL: usize = 256;
const KEEPS: usize = 16;
const PICTURES: usize = 0x876_A290;

static BASE: AtomicUsize = AtomicUsize::new(0);

fn asked(rays: u32, value: Option<&str>) -> bool {
    rays != 0 && value.is_none_or(|v| v.trim() != "0")
}
fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let setting = std::env::var("LARP_LIGHT_LOW_HISTORY").ok();
        if larp_shader::emit::lowered_walks() {
            return setting.as_deref().map(str::trim) == Some("1");
        }
        asked(crate::swrtevery::wanted(), setting.as_deref())
    })
}

/// Sets the lowest level's byte in the four levels' settings, if they are as they should be: 0 for it and 1 for the others.
fn keep(levels: &mut [u8]) -> Result<(), [u8; 4]> {
    let has: [u8; 4] = std::array::from_fn(|k| levels[k * LEVEL + KEEPS]);
    if has != [0, 1, 1, 1] {
        return Err(has);
    }
    levels[KEEPS] = 1;
    Ok(())
}

/// # Safety
/// The title's executable of this hash is mapped at `base`, its data writable, and none of its code runs yet.
pub unsafe fn install(blake3_hex: &str, base: usize) {
    if !wanted() {
        return;
    }
    if !blake3_hex.to_ascii_lowercase().starts_with(BUILD) {
        tracing::warn!("indirect light at Low: not known for this build of the title; it keeps nothing from the frames before");
        return;
    }
    // SAFETY: the caller's promise; the settings lie in the image's data.
    match keep(unsafe { std::slice::from_raw_parts_mut((base + LEVELS) as *mut u8, LEVEL * 4) }) {
        Ok(()) => {
            BASE.store(base, Relaxed);
            tracing::info!("indirect light at Low: enabled the title's history allocation flag (LARP_LIGHT_LOW_HISTORY=0 disables it)");
        }
        Err(has) => tracing::warn!(?has, "indirect light at Low: the title's settings are not as expected; left as they are"),
    }
}

/// In a frame of the probes, `width` x `height`: says whenever the title's two pictures come or go, or their size
/// changes. (That they stand does not say that the title lets anything be kept in this frame: after a cut it does not.)
pub(crate) fn tell(width: u32, height: u32) {
    static STOOD: AtomicU64 = AtomicU64::new(u64::MAX);
    let base = BASE.load(Relaxed);
    if base == 0 {
        return;
    }
    // SAFETY: two aligned words of the title's data, in the image that stays mapped. The title may write them meanwhile, on another thread, each
    // whole; only whether they are 0 is looked at, and nothing is read through them.
    let stand = (0..2).filter(|k| unsafe { &*((base + PICTURES) as *const AtomicUsize).add(*k) }.load(Relaxed) != 0).count() as u64;
    let now = stand << 32 | u64::from(width) << 16 | u64::from(height);
    if STOOD.swap(now, Relaxed) != now {
        tracing::info!(pictures = stand, kib = stand * u64::from(width) * u64::from(height) * 2 / 1024, width, height, "indirect light: the title's pictures of what may be kept over frames");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_goes_with_every_probes_own_rays() {
        assert_eq!([(16, None), (16, Some("1")), (16, Some(" 0 ")), (0, None), (0, Some("1"))].map(|(rays, v)| asked(rays, v)), [true, true, false, false, false]);
    }
    #[test]
    fn only_the_lowest_levels_byte_changes_and_only_where_all_are_known() {
        let mut levels = vec![7u8; LEVEL * 4];
        (0..4).for_each(|k| levels[k * LEVEL + KEEPS] = u8::from(k > 0));
        let before = levels.clone();
        assert_eq!(keep(&mut levels), Ok(()));
        let changed: Vec<usize> = (0..levels.len()).filter(|&i| levels[i] != before[i]).collect();
        assert_eq!((changed, levels[KEEPS]), (vec![KEEPS], 1));
        // Done already, or another build: nothing is written.
        let done = levels.clone();
        assert_eq!(keep(&mut levels), Err([1; 4]));
        assert_eq!(levels, done);
    }
}
