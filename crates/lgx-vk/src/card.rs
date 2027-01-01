//! What a translation and the layer have to know of the card, taken from the device once.

/// The graphics generation: it sets the descriptor words and which instructions a program may be given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Generation {
    /// RDNA1 (RX 5000).
    Gfx10_1,
    /// RDNA2 (RX 6000).
    Gfx10_3,
    /// RDNA3 (RX 7000).
    Gfx11,
    /// RDNA4 (RX 9000).
    Gfx12,
}

impl Generation {
    /// Of a discrete AMD card by its PCI device id (Vulkan has no query for it); `None`: not a card known here.
    pub fn of(device_id: u32) -> Option<Generation> {
        Some(match device_id {
            0x7310..=0x731F | 0x7340..=0x734F | 0x7360..=0x7362 => Generation::Gfx10_1,
            0x73A0..=0x73FF | 0x7420..=0x743F => Generation::Gfx10_3,
            0x7440..=0x749F => Generation::Gfx11,
            0x7550..=0x755F | 0x7590..=0x759F => Generation::Gfx12,
            _ => return None,
        })
    }
}

/// The card's facts. The default is an RDNA4 card's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardFacts {
    pub generation: Option<Generation>,
    /// Bytes of memory a workgroup may share, by stage, as the driver reports them (0: no such stage).
    pub compute_shared: u32,
    pub mesh_shared: u32,
    pub task_shared: u32,
    /// 16-bit values may pass between stages.
    pub stage_io_16: bool,
    pub fragment_barycentric: bool,
    /// Without them: they come by `VK_AMD_shader_explicit_vertex_parameter`.
    pub amd_barycentric: bool,
    /// Compute programs may take derivatives by groups of four in a row.
    pub linear_derivatives: bool,
    /// A pixel program may ask for the size of its waves; if not, they are of 64.
    pub pixel_wave_size: bool,
}

impl Default for CardFacts {
    fn default() -> Self {
        CardFacts {
            generation: Some(Generation::Gfx12),
            compute_shared: 32 << 10,
            mesh_shared: 32 << 10,
            task_shared: 32 << 10,
            stage_io_16: true,
            fragment_barycentric: true,
            amd_barycentric: false,
            linear_derivatives: true,
            pixel_wave_size: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_two_cards_are_told_apart() {
        assert_eq!(Generation::of(0x731F), Some(Generation::Gfx10_1)); // RDNA1
        assert_eq!(Generation::of(0x7551), Some(Generation::Gfx12)); // RDNA4
        assert_eq!(Generation::of(0x73BF), Some(Generation::Gfx10_3));
        assert_eq!(Generation::of(0x744C), Some(Generation::Gfx11));
        assert_eq!(Generation::of(0xA780), None);
    }
}
