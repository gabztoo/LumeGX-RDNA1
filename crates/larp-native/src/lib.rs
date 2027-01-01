//! A recorder of our own for the title's draws (`LARP_NATIVE`, [`choice`], off).
//!
//! Today the title's draw functions bring their state into a console command list, and `larp-gpu` reads that list's calls
//! and tables back and records D3D12 from them. The native recorder stands in place of the title's draw functions
//! ([`cut`]) and reads what a pass stored in the title's context ([`context`]): the state goes to the host list from
//! where it lies, and a table is its views' own records ([`row`]). No table of the title's is filled and none is read
//! back. [`recorder`] is one such draw.
//!
//! **It works inside today's frame.** It draws into the same host lists and targets ([`pass`]), with the same memory,
//! views, programs and pipelines. So the light, the upscalers and what is no draw stay as they are. `larp-gpu` keeps those parts and lends them ([`border`]); this crate does not depend on it.
//! What of the title's own code a draw goes on calling is in [`title`].
//!
//! **Moved so far:** every draw. Dispatches are the title's still.
//!
//! **Memory.** [`space`] is the title's address space on the card: what stands behind an address, how it is dealt out and
//! when it goes back. Nothing draws from it yet: until it does, which bytes lie where and who copies them is settled by
//! `larp-gpu` for both sides ([`memory`] says what the recorder may rely on).

pub mod border;
pub mod changed;
pub mod choice;
pub mod context;
pub mod cut;
pub mod memory;
pub mod pass;
pub mod recorder;
pub mod row;
pub mod space;
pub mod title;
