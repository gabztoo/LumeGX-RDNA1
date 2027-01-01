//! `LARP_CASCADE_MIN_TEXELS=n`: things smaller than n texels of the sun's shadow map cast no shadow in the third and fourth cascade.
//!
//! The title has this limit itself, set to 0 at its start: its scan of the world leaves a thing out of those two cascades if its box as
//! the sun sees it is smaller, so nothing of it is listed, recorded or drawn (the four areas made of the number at 0x14097F019 on). The
//! choice does not go by distance, so nothing flickers as the camera moves. A texel of the third cascade is some 7 cm in the city.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};

/// The build it is known for (the start of the BLAKE3 of its executable), and the number (a float).
const BUILD: &str = "b99f876b74d4a77f";
const TEXELS: usize = 0x84D_DBB8;
/// The code that reads it, and that sets it to 0 at the start.
const CODE: [(usize, &[u8]); 2] = [(0x97_F019, &[0xC5, 0x7A, 0x10, 0x0D, 0x97, 0xEB, 0xB5, 0x07]), (0x5C4_2B92, &[0x89, 0x35, 0x20, 0xB0, 0x89, 0x02])];

static BASE: AtomicUsize = AtomicUsize::new(0);

/// `None`: nothing asked for. Else the number, or that it is none from 0 to 30 (the title's own limit for its last cascade).
fn asked(value: Option<&str>) -> Option<Result<f32, String>> {
    let text = value.map(str::trim).filter(|t| !t.is_empty())?;
    match text.parse::<f32>() {
        Ok(0.0) => None,
        Ok(n) if n > 0.0 && n <= 30.0 => Some(Ok(n)),
        _ => Some(Err(text.to_owned())),
    }
}

fn wanted() -> Option<f32> {
    static ASKED: OnceLock<Option<f32>> = OnceLock::new();
    *ASKED.get_or_init(|| {
        asked(std::env::var("LARP_CASCADE_MIN_TEXELS").ok().as_deref())?
            .inspect_err(|text| tracing::warn!("small casters: LARP_CASCADE_MIN_TEXELS={text} is not 0 to 30; the title's own stays"))
            .ok()
    })
}

/// # Safety
/// The title's executable of this hash is mapped at `base`, its data writable, and stays so.
pub unsafe fn install(blake3_hex: &str, base: usize) {
    if wanted().is_none() {
        return;
    }
    let known = blake3_hex.to_ascii_lowercase().starts_with(BUILD)
        // SAFETY: code of the image of this build, by the caller's promise.
        && CODE.iter().all(|&(at, bytes)| unsafe { std::slice::from_raw_parts((base + at) as *const u8, bytes.len()) } == bytes);
    if !known {
        tracing::warn!("small casters: not known for this build of the title; its own limit stays (LARP_CASCADE_MIN_TEXELS)");
        return;
    }
    BASE.store(base, Relaxed);
}

/// Puts `texels` where the title has 0; any other number is its own and stays. What is there then.
fn put(at: &AtomicU32, texels: f32) -> f32 {
    f32::from_bits(at.compare_exchange(0, texels.to_bits(), Relaxed, Relaxed).map_or_else(|is| is, |_| texels.to_bits()))
}

/// At a presented picture: by then the title's start has set its number, and it is looked at each time.
pub(crate) fn each_frame() {
    let base = BASE.load(Relaxed);
    let (Some(texels), true) = (wanted(), base != 0) else { return };
    // SAFETY: an aligned word of the title's data, in the image that stays mapped; the title reads and writes it whole.
    let is = put(unsafe { &*((base + TEXELS) as *const AtomicU32) }, texels);
    static WAS: AtomicU32 = AtomicU32::new(0);
    if WAS.swap(is.to_bits(), Relaxed) != is.to_bits() {
        if is == texels {
            tracing::info!(texels, "small casters: none smaller than this in the sun's third and fourth cascade (LARP_CASCADE_MIN_TEXELS)");
        } else {
            tracing::warn!(is, "small casters: the title has a limit of its own, which stays (LARP_CASCADE_MIN_TEXELS)");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_number_up_to_the_titles_own_limit_is_taken() {
        let of = |v| asked(Some(v));
        assert_eq!([asked(None), of(""), of("0")], [None, None, None]);
        assert_eq!([of(" 8 "), of("30")], [Some(Ok(8.0)), Some(Ok(30.0))]);
        assert!(["31", "-1", "NaN", "inf", "eight"].iter().all(|v| matches!(of(v), Some(Err(_)))));
    }

    #[test]
    fn a_number_of_the_titles_own_stays() {
        let at = AtomicU32::new(0);
        assert_eq!([put(&at, 8.0), put(&at, 8.0)], [8.0, 8.0]);
        // set again by its start, and to a number of its own
        at.store(0, Relaxed);
        assert_eq!(put(&at, 8.0), 8.0);
        at.store(4.0f32.to_bits(), Relaxed);
        assert_eq!((put(&at, 8.0), f32::from_bits(at.load(Relaxed))), (4.0, 4.0));
    }
}
