//! Descriptors: every title descriptor slot holds the card's own words, written by lgx-vk's card-native
//! writers (`lgx_vk::desc::Descriptors`): buffer V#s at title addresses, T#s of card images, S#s. The translated
//! programs load them as they are. RTV/DSV slots hold the layer's record naming a card image view ([`views`]).

pub mod create;
pub mod samplers;
pub mod slots;
pub mod views;
