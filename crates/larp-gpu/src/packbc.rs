//! The title packs some textures into BC1 or BC3 on the card while it plays, with a program for each.
//! NVIDIA's compiler refuses both on GTX 10 cards (0x8007000E with memory left; it reads through a null
//! pointer of its own), and those textures stayed unpacked. Where the host refuses one, the pipeline is
//! made with a plainer program of ours (`packbc.hlsl`), which takes the same views and constants, so the
//! root signature and the binds stay the translation's.
//!
//! `LARP_PACK_OWN=0`: never; `1`: at once, without asking the host for the title's (to look at ours on
//! a card that takes the title's).

use larp_shader::RootType;
use larp_shader::emit::{HostShader, SLOT_TABLES};

/// The title's programs (BC1, BC3), and ours in place of each.
const PROGRAMS: [(&str, &[u8]); 2] = [
    ("4e296b1885c37b29", include_bytes!(concat!(env!("OUT_DIR"), "/packbc1.dxil"))),
    ("95988cc1e16f1d89", include_bytes!(concat!(env!("OUT_DIR"), "/packbc3.dxil"))),
];

/// When ours is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum When {
    Never,
    Refused,
    AtOnce,
}

impl When {
    fn of(asked: Option<&str>) -> When {
        match asked.map(str::trim) {
            Some("0") => When::Never,
            Some("1") => When::AtOnce,
            _ => When::Refused,
        }
    }
}

fn when() -> When {
    static WHEN: std::sync::OnceLock<When> = std::sync::OnceLock::new();
    *WHEN.get_or_init(|| When::of(std::env::var("LARP_PACK_OWN").ok().as_deref()))
}

/// Our program for the title's program `hash`, translated as `host`, if there is one and it may be
/// taken now: `refused`, after the host refused the title's.
pub(crate) fn own(hash: &str, host: &HostShader, refused: bool) -> Option<&'static [u8]> {
    let &(_, code) = PROGRAMS.iter().find(|p| p.0 == hash)?;
    let now = match when() {
        When::Never => false,
        When::Refused => refused,
        When::AtOnce => true,
    };
    (now && !code.is_empty() && fits(host)).then_some(code)
}

/// Whether the translation binds what ours reads: the one table's place in user-data dword 4, the
/// lists of view slots and a sampler.
fn fits(host: &HostShader) -> bool {
    host.user_data.iter().any(|u| (u.index, u.slot, u.root, u.dword) == (4, 0, RootType::Table, 0))
        && host.root_srvs.contains(&SLOT_TABLES)
        && !host.static_samplers.is_empty()
}

#[cfg(test)]
#[path = "packbc_tests.rs"]
mod tests;
