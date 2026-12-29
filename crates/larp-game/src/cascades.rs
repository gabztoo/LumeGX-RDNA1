//! Where the title places and draws the sun's shadow cascades, for `apps/larp`'s `cascadeturns`.

use crate::hooks::Function;
use crate::mips::CallSite;

/// Offsets in the image unless said otherwise.
#[derive(Debug, Clone, Copy)]
pub struct Cascades {
    /// The call that places one cascade in the world (a sphere and the box round it), made for
    /// each cascade of a frame in their order, on the update thread, and the function called.
    pub places: CallSite,
    pub place: usize,
    /// `(phase, cascade)`: draws one cascade, on a recording thread.
    pub draw: Function,
    /// `(phase, ..)`: stands in for all cascades in a frame without sun shadows (render phase 28);
    /// it empties their depth texture.
    pub no_cascades: Function,
    /// In `draw`'s phase: a bit for each cascade that is drawn.
    pub drawn_bits: usize,
    /// Which of its two sets of render state the update writes (a byte, 0 or 1); a frame is drawn
    /// from the other.
    pub slot: usize,
    /// The light's axes: three rows of four floats.
    pub axes: usize,
    /// For each cascade, 64 bytes: the axes its place was last taken to whole texels in (the
    /// second and third turned round) and that place, in the world.
    pub snapped: usize,
    /// Other ways the title places cascades, none of which takes them to whole texels like that:
    /// a u32 that is 1 or 2, a u16 with one of `mode_bits`.
    pub fitted: usize,
    pub mode: usize,
    pub mode_bits: u16,
    /// The depth texture's targets, one for each shadow setting, and the setting's byte. In a
    /// target: its texture (`texture_at`), in that its width (a u16 at `width_at`).
    pub targets: usize,
    pub target: usize,
    pub texture_at: usize,
    pub width_at: usize,
}

pub(crate) const CASCADES: Cascades = Cascades {
    places: CallSite { rva: 0x97_E407, bytes: [0xE8, 0xA4, 0x28, 0x00, 0x00] },
    place: 0x98_0CB0,
    draw: Function { rva: 0x111_C550, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
    no_cascades: Function { rva: 0xD2_9A00, entry: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53], rip_relative: &[] },
    drawn_bits: 0x4A04,
    slot: 0x852_7A90,
    axes: 0x84D_DA10,
    snapped: 0x84D_DA40,
    fitted: 0x84D_DC34,
    mode: 0xA02_CFE4,
    mode_bits: 0xC,
    targets: 0x84D_CBF0,
    target: 0x84D_DA01,
    texture_at: 8,
    width_at: 56,
};
