//! The seam between the system layer (`larp-hle`) and a render layer: which
//! layer serves the title's D3D12, and what the system layer asks of it.
//!
//! Two layers build side by side: `beta2` (`larp-gpu`, the default) and
//! `lgx` (`lgx-gpu`). One is chosen at startup ([`Layer::from_env`], or
//! `larp run --render`) and the system layer talks to it through
//! [`RenderLayer`]. These types live here, in the crate every other one
//! depends on, so that neither layer depends on the other or on `larp-hle`.

use std::fmt;
use std::ops::Range;

/// One function we implement, under the name the title imports (`#n` for an
/// ordinal).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HleExport {
    pub name: &'static str,
    pub address: usize,
}

/// The render layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Layer {
    /// `larp-gpu`.
    #[default]
    Beta2,
    /// `lgx-gpu`, off until proven.
    Lgx,
}

impl Layer {
    pub const ALL: [Layer; 2] = [Layer::Beta2, Layer::Lgx];
    /// The environment variable that chooses the layer.
    pub const SWITCH: &str = "LUMEGX_RENDER";

    /// The word that names the layer (`LUMEGX_RENDER`, `--render`).
    pub const fn name(self) -> &'static str {
        match self {
            Layer::Beta2 => "beta2",
            Layer::Lgx => "lgx",
        }
    }

    /// The layer a word names, ignoring case.
    pub fn named(word: &str) -> Option<Layer> {
        Self::ALL.into_iter().find(|l| l.name().eq_ignore_ascii_case(word))
    }

    /// The layer `LUMEGX_RENDER` chooses; `None` when unset or not a layer's
    /// name (with a warning for the latter).
    pub fn from_env() -> Option<Layer> {
        let words = Self::ALL.map(Self::name);
        crate::switch::word(Self::SWITCH, &words).and_then(Self::named)
    }
}

impl fmt::Display for Layer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The title hooks a render layer decides on. Hooks that do
/// not touch rendering (settings, gameplay, audio, UI pool) are not here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Hook {
    StreamPager,
    Mips,
    Copyback,
    StreamedFinal,
    VideoPlanes,
    Pieces,
    GlobalTables,
    DescriptorTables,
    ConstantUploads,
    HeapEvents,
    WcheapFinal,
    ViewPoolFree,
    Bvh,
    FenceWait,
    Reflex,
    RenderPhases,
    RenderPhasesCreate,
    Upscaler,
    Capacities,
    RangeAllocator,
    RecordingThreads,
}

impl Hook {
    pub const ALL: [Hook; 21] = [
        Hook::StreamPager,
        Hook::Mips,
        Hook::Copyback,
        Hook::StreamedFinal,
        Hook::VideoPlanes,
        Hook::Pieces,
        Hook::GlobalTables,
        Hook::DescriptorTables,
        Hook::ConstantUploads,
        Hook::HeapEvents,
        Hook::WcheapFinal,
        Hook::ViewPoolFree,
        Hook::Bvh,
        Hook::FenceWait,
        Hook::Reflex,
        Hook::RenderPhases,
        Hook::RenderPhasesCreate,
        Hook::Upscaler,
        Hook::Capacities,
        Hook::RangeAllocator,
        Hook::RecordingThreads,
    ];
}

/// A change to the title's page mappings (the `XMemMapPhysicalPages`
/// family): the title addresses whose mapping changed, and how many of the
/// pages mapped there sit where the render layer's windows do not hold
/// them (the memory design's linearity check: a page's place is fixed at
/// its first map, so a page mapped again at another address is an alias).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemapEvent {
    pub range: Range<u64>,
    pub nonlinear: u64,
}

/// What the system layer asks of the render layer, beyond the objects the
/// title gets from its device.
///
/// The plan's `host() -> &dyn HostAccess` (the upscaler and present
/// interface) is not here yet: it names D3D12 interfaces and the present
/// crate's types, and comes with the present crate's extraction.
pub trait RenderLayer: Sync {
    /// The layer's own `d3d12_xs.dll` entries. Entries it leaves out are
    /// served by the layer-neutral implementation (virtual memory, root
    /// signature serialization, the device id).
    fn exports(&self) -> &'static [HleExport];
    /// The title reserved `[base, base + len)` with these console labels
    /// (`XMemVirtualAlloc`); `title_placed`: the title chose the address.
    fn reserved(&self, base: u64, len: u64, kind: u32, flags: u64, protect: u32, title_placed: bool);
    /// The title's page mappings changed.
    fn remapped(&self, ev: &RemapEvent);
    /// The runtime is about to write (`begin`), or has written, title memory
    /// in `range` (a file read, a storage destination).
    fn kernel_write(&self, range: Range<u64>, begin: bool);
    /// Holds the calling title thread until every queued pipeline is made.
    fn wait_until_all_made(&self);
    /// At the end of a run: what the pipeline cache has not written yet.
    fn save_pipeline_cache(&self);
    /// The player's texture detail: `levels` below the title's choice.
    fn ask_texture_drop(&self, levels: u32);
    /// The texture detail's line for the menu: empty when it takes effect.
    fn texture_drop_status(&self) -> String;
    /// Whether the layer wants `hook` installed.
    fn wants(&self, hook: Hook) -> bool;
}

#[cfg(test)]
mod tests {
    use super::{Hook, Layer};

    #[test]
    fn layer_names_round_trip_and_default_is_beta2() {
        assert_eq!(Layer::default(), Layer::Beta2);
        for layer in Layer::ALL {
            assert_eq!(Layer::named(layer.name()), Some(layer));
            assert_eq!(Layer::named(&layer.name().to_ascii_uppercase()), Some(layer));
        }
        assert_eq!(Layer::named("pvx"), None);
    }

    #[test]
    fn hook_list_has_no_repeats() {
        let set: std::collections::HashSet<_> = Hook::ALL.into_iter().collect();
        assert_eq!(set.len(), Hook::ALL.len());
    }
}
