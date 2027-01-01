//! The layer-neutral parts of the GPU side, shared by every render layer:
//! [`object`] what all console graphics
//! objects share, [`root`] root signature serialization,
//! [`console`] the console model, [`threadpol`] the frame threads' policy,
//! [`framewaits`] where the title's frame waits, [`caps`] what the host can
//! do, [`amdgen`] an AMD card's generation, [`by_card`] the Vulkan layer's
//! switches for an RX 5000 card, [`registry`] the runtime's
//! failure, report and frame-thread callbacks.
//!
//! Nothing here depends on a render layer: `larp-gpu` re-exports these at
//! their old paths, and `lgx-gpu` uses them directly.

pub mod amdgen;
pub mod by_card;
pub mod caps;
pub mod console;
pub mod framewaits;
pub mod object;
pub mod own_driver;
pub mod registry;
pub mod root;
pub mod threadpol;

use std::sync::OnceLock;

/// Whether the card's time is summed by what ran (`LARP_CARD_TIMES`
/// set and not 0).
pub fn card_times() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_CARD_TIMES").is_ok_and(|value| !value.is_empty() && value != "0"))
}
