//! The present side every render layer shares,
//! written against [`HostAccess`], which the render layer
//! implements: beta2 (`larp-gpu`) by forwarding, `lgx-gpu` with its own
//! objects.
//!
//! Here so far: [`hdr`] the display's HDR, [`reflex`] NVIDIA's Reflex,
//! [`antilag`] AMD's Anti-Lag 2, [`overlay`] the overlay's panels (their
//! painting on the processor; the layer copies them into the frame), and
//! [`swap`] the swap chain and present the lgx layer shows the title's
//! plane with. The rest of beta2's present side (its swap chain, planes,
//! upscalers, frame generation) is still beta2's.
//!
//! This crate never depends on a render layer.

pub mod antilag;
pub mod hdr;
pub mod host;
pub mod overlay;
pub mod reflex;
pub mod swap;

pub use host::{HostAccess, ListAccess, host, set_host};
