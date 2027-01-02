//! The title's black bars, for frame generation: in a cutscene and with the idle camera the title draws bars into its
//! picture, and the depth and motion vectors go on under them. A generator that is not told brings pieces of them into the
//! scene. As `larp_gpu::fgbars` has it for D3D12, which says more.
//!
//! The title draws the scene's last composite only between its bars, by the scissor, which it leaves [`SPARE`] rows wider at
//! each. So it is each frame's own, also while the bars slide. A scissor of any other kind is no pair of bars.

use windows::Win32::Foundation::RECT;

use crate::pso::key::Hash;

const SPARE: u32 = 16;

/// The start of the names (blake3) of the scene's last composite's pixel programs (`PS_Composite*`).
const COMPOSITES: [u64; 12] = [
    0x7c64_9c42_2f62_08e4, 0x6318_f669_e4f1_7d65, 0x21da_915f_3071_c7a5, 0x5970_ee6d_bc47_ec61,
    0xbfd6_18d6_a92d_6fbd, 0x0416_2eae_d327_d750, 0x0d51_6ef9_c316_e80e, 0xedc1_d860_ca8c_db6f,
    0xbe9c_4e35_19c1_360a, 0x31d2_5b75_128c_30a0, 0x7e42_3c68_e634_6a24, 0x7a5b_7c59_1df6_8abf,
];

/// The rows of a bar (the high half) in a picture of a height (the low half): 0 where nothing is known.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) struct Bars(pub(super) u32);

impl Bars {
    /// A draw of the pixel program `program` into all of a colour target of `size` alone: the bars, if it is the composite.
    /// None: another program.
    pub(crate) fn drawn(program: &Hash, [width, height]: [u32; 2], scissor: &RECT) -> Option<Bars> {
        let name = u64::from_be_bytes(program[..8].try_into().unwrap());
        if !COMPOSITES.contains(&name) {
            return None;
        }
        let (top, bottom) = (scissor.top.max(0) as u32, height.saturating_sub(scissor.bottom.max(0) as u32));
        let across = scissor.left <= 0 && scissor.right >= width as i32;
        let bars = top != 0 && top == bottom && across && top + SPARE <= height / 4;
        Some(Bars(if bars { (top + SPARE) << 16 } else { 0 } | height.min(0xFFFF)))
    }

    /// The rows of each bar in the same picture at `height` rows.
    pub(super) fn rows(self, height: u32) -> u32 {
        let (rows, of) = (self.0 >> 16, self.0 & 0xFFFF);
        if of == 0 { 0 } else { (rows * height).div_ceil(of).min(height / 4) }
    }
}

#[test]
fn the_bars_are_read_from_the_composites_scissor_alone() {
    let mut composite = [7; 32];
    composite[..8].copy_from_slice(&COMPOSITES[1].to_be_bytes());
    let scissor = |left, top, right, bottom| RECT { left, top, right, bottom };
    let read = |program: &Hash, r| Bars::drawn(program, [1920, 1080], &r).map(|b| (b.rows(1080), b.rows(2160)));
    assert_eq!(read(&composite, scissor(0, 122, 1920, 958)), Some((138, 276)));
    for other in [scissor(0, 0, 1920, 1080), scissor(0, 122, 1920, 1080), scissor(10, 122, 1900, 958), scissor(0, 400, 1920, 680)] {
        assert_eq!(read(&composite, other), Some((0, 0)), "the scene without bars");
    }
    assert_eq!(read(&[7; 32], scissor(0, 122, 1920, 958)), None, "another program");
    assert_eq!(Bars::default().rows(1080), 0);
}
