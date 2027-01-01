//! Textures: card images for title textures ([`image`]), uploaded from the console layout at their title
//! address; console texture sizes ([`size`]); DXGI format families ([`formats`]).

pub mod depth_draw;
pub mod formats;
pub mod image;
pub mod look;
#[cfg(test)]
pub(crate) mod on_card;
pub mod size;
pub mod staging;
pub mod twins;
pub mod tilings;
pub mod untile;
pub mod view_formats;

pub use image::{CardImage, announce, vk_format};
