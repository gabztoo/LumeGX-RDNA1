//! What the recorder may rely on of the title's memory. The rules are `larp-gpu`'s and hold for both sides; the
//! recorder is told a place and places nothing itself.

/// The classes of the title's memory a draw names, each with one home for what the card reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Class {
    /// The graphics heap: a frame's constants, instance data, arguments.
    FrameHeap,
    /// Buffers in the write-combined and coherent heaps that the processor writes and the card only reads.
    Buffer,
    /// Buffers the card writes: those of the write-combined heap made for it, and the pool of targets'.
    CardBuffer,
    /// Streamed geometry.
    Geometry,
    /// Textures and targets.
    Texture,
    /// Buffers the card writes for the processor to read: on the card, copied back behind the submission.
    ReadBack,
    /// Memory a list handed the title to write (its upload blocks): the list's own.
    Handed,
    /// Any other title memory: a buffer of none of these kinds, or memory in no buffer.
    Elsewhere,
}

/// How a class's bytes come to where the card reads them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feed {
    /// The title says which bytes are final (a range, or the close of a write lock, which sends the whole
    /// buffer); they are sent ahead of the next submission. That is often after the call that names them.
    Told,
    /// When the thing is made, and again only where the title says it wrote it anew.
    Once,
    /// Read from title memory when the list that names them is submitted, not at the call.
    Submission,
}

impl Class {
    pub const ALL: [Class; 8] = [
        Class::FrameHeap,
        Class::Buffer,
        Class::CardBuffer,
        Class::Geometry,
        Class::Texture,
        Class::ReadBack,
        Class::Handed,
        Class::Elsewhere,
    ];

    /// Whether the card reads it from its own memory on every host. (Over the bus it reads some thirty times
    /// slower. The two others are on the card in part, more of them where the processor maps card memory.)
    pub fn on_card(self) -> bool {
        !matches!(self, Class::Handed | Class::Elsewhere)
    }

    /// Whether the title may give its place to something else while lists that name it are still to run.
    pub fn moves(self) -> bool {
        matches!(self, Class::Geometry | Class::Texture)
    }

    /// Whether the hold a list takes at the call keeps the bytes until it has run. Not streamed geometry's: the
    /// list holds the large buffer, and a released piece's space waits for the submissions started by then alone,
    /// not for lists recorded and not yet sent (`larp-gpu`'s `LARP_GEOMETRY_HOLD` makes it wait for those).
    pub fn held_by_list(self) -> bool {
        self != Class::Geometry
    }

    pub fn feed(self) -> Feed {
        match self {
            Class::FrameHeap | Class::Buffer | Class::CardBuffer | Class::ReadBack => Feed::Told,
            Class::Geometry | Class::Texture => Feed::Once,
            Class::Handed | Class::Elsewhere => Feed::Submission,
        }
    }
}

/// Where the bytes at a title address lie for the card, for the list that asked: good until that list has run,
/// and to be asked again by any other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub class: Class,
    /// The card's address.
    pub address: u64,
    /// The bytes from there on.
    pub len: u64,
}

impl Place {
    /// The place `offset` bytes on, for `len` bytes. None past the end.
    pub fn at(self, offset: u64, len: u64) -> Option<Place> {
        (offset.checked_add(len)? <= self.len).then_some(Place { address: self.address + offset, len, ..self })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_moves_is_sent_once_and_what_may_lie_off_the_card_at_the_submission() {
        assert!(Class::ALL.iter().filter(|c| c.moves()).all(|c| c.feed() == Feed::Once));
        assert!(Class::ALL.iter().all(|c| c.on_card() == (c.feed() != Feed::Submission)));
    }

    #[test]
    fn only_a_streamed_piece_is_not_held_by_the_list_that_names_it() {
        assert!(Class::ALL.iter().filter(|c| !c.held_by_list()).eq([&Class::Geometry]));
    }

    #[test]
    fn a_place_never_reaches_past_its_end() {
        let p = Place { class: Class::Geometry, address: 0x1000, len: 64 };
        assert_eq!(p.at(16, 48), Some(Place { address: 0x1010, len: 48, ..p }));
        assert_eq!(p.at(16, 49), None);
        assert_eq!(p.at(u64::MAX, 2), None);
    }
}
