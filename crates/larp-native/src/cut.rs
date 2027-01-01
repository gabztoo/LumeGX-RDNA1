//! Where the title's code is cut: the functions a native recorder stands in for, by offset in the image of the
//! one supported build.
//!
//! The ten draws are a closed set: the two flushes below them ([`FLUSHES`]) have no other caller, but for the
//! three dispatches at the last two. Once all ten are ours, the draw flush never runs; once the dispatches are
//! too, neither does the table fill. Everything above (lists, sorting, detail, culling, the passes' own code)
//! stays the title's.

/// What a function records.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Draw,
    DrawIndexed,
    Mesh,
    DrawIndirect,
    DrawIndexedIndirect,
    MeshIndirect,
    Dispatch,
    DispatchIndirect,
}

impl Kind {
    pub const ALL: [Kind; 8] = [
        Kind::Draw, Kind::DrawIndexed, Kind::Mesh, Kind::DrawIndirect, Kind::DrawIndexedIndirect, Kind::MeshIndirect, Kind::Dispatch,
        Kind::DispatchIndirect,
    ];

    /// Of the graphics state; else of the compute state.
    pub fn draws(self) -> bool {
        !matches!(self, Kind::Dispatch | Kind::DispatchIndirect)
    }

    /// Needs mesh shaders, or what stands in for them.
    pub fn mesh(self) -> bool {
        matches!(self, Kind::Mesh | Kind::MeshIndirect)
    }
}

/// One function of the title's.
#[derive(Clone, Copy, Debug)]
pub struct Cut {
    pub rva: u32,
    pub kind: Kind,
    /// Its first whole instructions, pushes alone: what a hook's jump takes the place of.
    pub entry: &'static [u8],
}

const fn cut(rva: u32, kind: Kind, entry: &'static [u8]) -> Cut {
    Cut { rva, kind, entry }
}

/// push r15, r14, r13, r12; the same without r13; push r14, rsi, rdi, rbx.
const P: &[u8] = &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54];
const Q: &[u8] = &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54];
const R: &[u8] = &[0x41, 0x56, 0x56, 0x57, 0x53];

/// The draws and dispatches into the graphics queue's contexts.
pub const CUTS: [Cut; 13] = [
    cut(0x00B_FA70, Kind::Draw, P),
    cut(0x027_4750, Kind::DrawIndexed, P),
    cut(0x248_CE00, Kind::DrawIndexed, P),
    cut(0x555_E640, Kind::Mesh, R),
    cut(0x248_D000, Kind::DrawIndirect, P),
    cut(0x248_D1B0, Kind::DrawIndirect, Q),
    cut(0x248_D350, Kind::DrawIndexedIndirect, P),
    cut(0x248_D500, Kind::DrawIndexedIndirect, Q),
    cut(0x4E3_3E10, Kind::MeshIndirect, P),
    cut(0x555_E800, Kind::MeshIndirect, Q),
    cut(0x005_6A20, Kind::Dispatch, P),
    cut(0x248_CA90, Kind::DispatchIndirect, P),
    cut(0x248_CBE0, Kind::DispatchIndirect, P),
];

/// Draws one cascade of the sun's shadow maps (its second argument, 0 to 3), on a recording thread: render phases 23 to 26.
pub const SUN_CASCADE: Cut = cut(0x111_C550, Kind::Draw, &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55]);

/// What they alone reach: the draw state's flush, the draw's bindings, a dispatch's bindings, the table fill.
pub const FLUSHES: [u32; 4] = [0x003_2520, 0x003_2130, 0x248_C2A0, 0x4D9_EFD0];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_place_is_named_once_and_every_kind_has_one() {
        let mut all: Vec<u32> = CUTS.iter().map(|c| c.rva).chain(FLUSHES).collect();
        all.sort_unstable();
        assert!(all.windows(2).all(|w| w[0] < w[1]));
        assert!(Kind::ALL.iter().all(|k| CUTS.iter().any(|c| c.kind == *k)));
        assert_eq!(CUTS.iter().filter(|c| c.kind.draws()).count(), 10);
        // A hook's jump needs five bytes.
        assert!(CUTS.iter().all(|c| c.entry.len() >= 5));
    }
}
