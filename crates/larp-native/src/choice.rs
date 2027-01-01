//! `LARP_NATIVE`: what is drawn by the native recorder.

use crate::pass::Side;
use std::sync::OnceLock;

/// What `value` asks for; none where it is not understood.
fn asked(value: Option<&str>) -> Option<Side> {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        None | Some("" | "0" | "off" | "false" | "no") => Some(Side::Lists),
        Some("1" | "on" | "true" | "yes") => Some(Side::Native),
        Some("sun") => Some(Side::Sun),
        Some(_) => None,
    }
}

/// The side of this run.
pub fn side() -> Side {
    static SIDE: OnceLock<Side> = OnceLock::new();
    *SIDE.get_or_init(|| {
        let value = std::env::var("LARP_NATIVE").ok();
        asked(value.as_deref()).unwrap_or_else(|| {
            tracing::warn!("LARP_NATIVE: {value:?} is not 0, 1 or sun; the game is drawn as always");
            Side::Lists
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_off_unless_asked() {
        for (value, side) in [(None, Side::Lists), (Some("0 "), Side::Lists), (Some("1"), Side::Native), (Some(" SUN"), Side::Sun)] {
            assert_eq!(asked(value), Some(side), "{value:?}");
        }
        assert_eq!(asked(Some("2")), None);
    }
}
