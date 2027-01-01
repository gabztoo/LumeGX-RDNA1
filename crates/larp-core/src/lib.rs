//! Shared plumbing for every larp crate and tool.
//!
//! * [`caught`]: work of ours whose panic ends that work alone, and leaves no crash record.
//! * [`config`]: where the user's files live (never inside the repository).
//! * [`policy`]: the runtime half of rule #1, refusing to write
//!   game-derived data into the source tree.
//! * [`render`]: the seam between the system layer and the render layers.
//! * [`logging`]: one tracing setup for all binaries.
//! * [`runlog`]: the marks of a run in its play log, and the logs kept of runs that ended badly.
//! * [`said`]: `println!` and its like for the game's process, which end nothing where the log cannot be written.
//! * [`recording`]: the title's recording threads by the PC's processors.
//! * [`lastfile`]: the game's archive opened last, for the crash record.
//! * [`refused`]: memory that did not come back, for the crash record.
//! * [`shaderage`]: from when on a kept translation can be one that this version reads.
//! * [`boot`]: how long Windows has been up, for the log and the crash record.

pub mod aside;
#[cfg(windows)]
pub mod boot;
pub mod caught;
pub mod config;
pub mod displays;
pub mod i18n;
pub mod lastfile;
pub mod logging;
pub mod logqueue;
pub mod mfg;
pub mod pad;
pub mod policy;
pub mod recording;
pub mod refused;
pub mod render;
pub mod runlog;
pub mod said;
pub mod shaderage;
pub mod stack;
pub mod switch;
pub mod tls;
pub mod turns;
#[cfg(windows)]
pub mod wine;

pub use config::Config;
pub use policy::{PolicyError, ensure_outside_repo};
