//! How many of the title's textures, and how much of them, lie in each of the console's tiling modes. It says what a
//! card could sample where it lies: RDNA1 and RDNA2 share the console's modes, RDNA3 and RDNA4 only the `D` ones of
//! 8 and 16 bytes an element.

use larp_formats::texture::{Desc, Dimension};
use std::collections::BTreeMap;
use std::sync::Mutex;

type Key = (bool, u32, u32, bool);

/// Textures (of streamed ones, their loads) and bytes by where they come from (streamed or made by the title), mode, element bytes and volume or not.
static SEEN: Mutex<BTreeMap<Key, (u64, u64)>> = Mutex::new(BTreeMap::new());

pub fn note(streamed: bool, desc: &Desc, bytes: u64) {
    let key = (streamed, desc.swizzle.0, desc.element_bytes, desc.dimension == Dimension::Tex3d);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let n = seen.entry(key).or_default();
    *n = (n.0 + 1, n.1 + bytes);
}

/// One word each: `streamed-m9-16B=count/MiB`, `-3d` for volumes.
pub fn said() -> String {
    let seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let word = |(&(streamed, mode, bytes, volume), &(n, size)): (&Key, &(u64, u64))| {
        let (from, volume) = (if streamed { "streamed" } else { "title" }, if volume { "-3d" } else { "" });
        format!("{from}-m{mode}-{bytes}B{volume}={n}/{}", size >> 20)
    };
    seen.iter().map(word).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
#[test]
fn textures_are_counted_by_tiling() {
    use larp_formats::texture::Swizzle;
    let d = Desc { dimension: Dimension::Tex2d, width: 64, height: 64, depth: 1, mips: 1, element_bytes: 16, block: 4, samples: 1, swizzle: Swizzle::SW_64KB_S };
    let before = said();
    note(true, &d, 3 << 20);
    note(true, &d, 1 << 20);
    assert!(!before.contains("streamed-") && said().contains(&format!("streamed-m{}-16B=2/4", Swizzle::SW_64KB_S.0)), "{}", said());
}
