//! Memory classes from the title's labels: computed
//! once per reservation from its XMem `flags` and console protection.
//!
//! The title's `XMemVirtualAlloc` call sites: flags 0x21 and 0x181 at protection 4 (CPU only: the 24 GiB staging
//! placeholder, the 0x181 pools); 0x3, 0x23, 0x183, 0x283 (GPU); 0x7 and 0x27 (GPU, 32-bit: the command/constant ring
//! at 0x141E86440 and its pieces).

/// XMem flag bit of memory the GPU reaches.
pub const GPU_FLAG: u64 = 2;
/// XMem flag bit of 32-bit graphics memory.
pub const ADDRESS_32BIT: u64 = 4;
/// The console's GPU access bits of a protection: everything above the
/// host's protections and write-combining.
pub const GPU_PROTECTION: u32 = !0x7ff;
/// Write-combined (host and console alike).
pub const WRITE_COMBINE: u32 = 0x400;

/// The memory classes the layer serves so far. Class V (GPU_UPLOAD, M5),
/// streamed and GPU-only memory come with their steps; until then their
/// reservations are `Combined` or `Cached` and live in system memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Class {
    /// G: GPU memory the title asks for below 4 GiB; placed in the G slot.
    Graphics32,
    /// W: write-combined GPU memory.
    Combined,
    /// C: cached GPU memory.
    Cached,
    /// X: memory the card never reaches; no window.
    CpuOnly,
}

impl Class {
    /// The class of a reservation with these labels.
    pub fn of(flags: u64, protect: u32) -> Class {
        let gpu = flags & GPU_FLAG != 0 || protect & GPU_PROTECTION != 0;
        if !gpu {
            Class::CpuOnly
        } else if flags & ADDRESS_32BIT != 0 {
            Class::Graphics32
        } else if protect & WRITE_COMBINE != 0 {
            Class::Combined
        } else {
            Class::Cached
        }
    }

    /// Whether the card reads it through a window.
    pub fn windowed(self) -> bool {
        self != Class::CpuOnly
    }
}

#[cfg(test)]
mod tests {
    use super::Class;

    /// The labels of the title's own call sites (flags, protection).
    #[test]
    fn the_titles_labels_classify() {
        let cases = [
            (0x21, 4, Class::CpuOnly),       // 0x141E1CF60: 24 GiB staging placeholder
            (0x181, 4, Class::CpuOnly),      // 0x141D6E620, 0x145BA6C10
            (0x3, 0x801, Class::Cached),     // 0x141E1CF60: the 24 GiB GPU twin
            (0x23, 0x2004, Class::Cached),   // 0x141E6C110
            (0x23, 0x2404, Class::Combined), // 0x145EB1FA0
            (0x183, 0x22004, Class::Cached), // 0x141E1CF60 tables
            (0x283, 0x2404, Class::Combined),
            (0x283, 0x42404, Class::Combined), // 0x142478440 ring page pool
            (0x7, 1, Class::Graphics32),       // 0x141E86440 ring block
            (0x27, 0x8404, Class::Graphics32), // its pieces
        ];
        for (flags, protect, class) in cases {
            assert_eq!(Class::of(flags, protect), class, "flags {flags:#x} protection {protect:#x}");
        }
        assert!(!Class::CpuOnly.windowed());
        assert!(Class::Graphics32.windowed() && Class::Cached.windowed() && Class::Combined.windowed());
    }
}
