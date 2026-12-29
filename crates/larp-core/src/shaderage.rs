//! From when on a kept translation can be one that this version reads.
//!
//! The name of a file in `cache\shaders` is a hash of what it was made from and tells nothing by
//! itself. But the translator's epoch (`larp_shader::emit::key::EPOCH`) is in every one of them,
//! beside its revisions or within its sources, whatever the card, the options and the game's mods.
//! So no file written before there was a translator of the present epoch can be read by this version,
//! with any card or option: the launcher may delete it and nothing has to be made again.
//!
//! The revisions are no such mark: one that a card does not take is not in that card's names.

/// The translator's epoch [`SINCE`] is of. A test of larp-gpu fails where it is not the translator's:
/// then set both. (Forgotten, an older date only keeps more.)
pub const EPOCH: u32 = 4;

/// When the first translator of this [`EPOCH`] was made, less two days for builds from before its
/// commit: 22 December 2026, 00:54 UTC, in seconds since 1970.
///
/// A PC whose clock was behind may have given a file that is still read an older date. All that is
/// lost by its removal is the time to make it again, so nothing looks for that.
pub const SINCE: u64 = 1_797_900_861;
