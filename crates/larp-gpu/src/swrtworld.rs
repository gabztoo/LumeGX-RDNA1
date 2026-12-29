//! `LARP_SWRT_WORLD=1` with `LARP_SWRT_LIGHT=title` (`crate::swrttitle`): the title's world probes in rooms given what its own rays
//! would meet, by our tree, and our rooms' rays ended where the title's are, with their light from those probes. The passes are in
//! `screenprobes/world.rs` and `swrt_world.hlsli`.
/// `CS_Primary_GatherVBuffer_WithFar` and the same without the far things: the probes' rays.
pub(crate) const GATHER: [&str; 2] = ["3592426e3e9142d8", "aeb93e0888250bd3"];
/// `CS_Primary_InsideGeometryCheck`: each probe's room.
pub(crate) const ROOMS: &str = "fb351395fc26d2d8";
/// `CS_Primary_SpatialFilter`, behind the light: it has the probes' table and distances bound, and writes the picture the title reads.
pub(crate) const FILTER: &str = "27eda70a9b51b1b7";

pub(crate) fn on() -> bool {
    crate::swrttitle::world()
}
