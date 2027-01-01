//! What a render layer lends the recorder, and nothing more: the host list of a list of the title's, with what is set on it,
//! and today's way of drawing with that. Memory, views, programs, pipelines, their life and their waits lie behind it and
//! stay where they are.
//!
//! All calls are made on the title's recording thread, for the list it records. **Nothing of the title's is called while
//! a list is lent** ([`Lists::with`]): the title's functions call back into its list.

use crate::cut::Kind;
use crate::row::Row;

/// A draw or a dispatch as the title's function was called.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    Vertices { vertices: u32, instances: u32, first: u32 },
    Indices { indices: u32, instances: u32, first: u32, base: i32 },
    Groups(u32),
    Dispatch([u32; 3]),
    /// One command whose arguments the card reads, of `kind`, `offset` bytes into the title's buffer `buffer`; the
    /// title's `signature` says how they lie.
    Arguments { kind: Kind, signature: u64, buffer: u64, offset: u64 },
}

impl Work {
    pub fn kind(self) -> Kind {
        match self {
            Work::Vertices { .. } => Kind::Draw,
            Work::Indices { .. } => Kind::DrawIndexed,
            Work::Groups(_) => Kind::Mesh,
            Work::Dispatch(_) => Kind::Dispatch,
            Work::Arguments { kind, .. } => kind,
        }
    }
}

/// Bytes the title's buffers name: vertices with their stride, indices with their format (DXGI's number).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Bytes {
    pub address: u64,
    pub size: u32,
    pub stride_or_format: u32,
}

/// Why a draw is given back to the title's own function.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Why {
    /// A program reads a table by its place in the title's heap, where the recorder puts none.
    TableInHeap,
    /// The title's list has no host list.
    NoList,
}

impl Why {
    pub const ALL: [Why; 2] = [Why::TableInHeap, Why::NoList];

    pub fn words(self) -> &'static str {
        match self {
            Why::TableInHeap => "a program reads a table by its place in the title's heap",
            Why::NoList => "the list has no host list",
        }
    }
}

/// The host list, lent for one draw. What is set is compared with what the list has; only what differs is sent.
pub trait Host {
    fn topology(&mut self, topology: u32);
    /// The title's pipeline object. It takes the quad mask with it.
    fn pipeline(&mut self, object: u64);
    /// Only where [`Lists::roots`]: the title's root signature of the draws' or (`compute`) the dispatches' arguments. Those set before may hold no more:
    /// the recorder gives all of them again behind it.
    fn root(&mut self, _signature: u64, _compute: bool) {}
    fn quad_mask(&mut self, mask: u64);
    /// All zeros: none is bound.
    fn index_buffer(&mut self, indices: Bytes);
    fn vertex_buffers(&mut self, vertices: &[Bytes]);
    fn stencil_ref(&mut self, reference: u32);
    fn blend_factor(&mut self, factor: &[f32; 4]);
    fn targets(&mut self, handles: &[u64], depth: u64);
    fn depth_bounds(&mut self, from: f32, to: f32);
    /// Left, top, right, bottom.
    fn scissor(&mut self, edges: [i32; 4]);
    /// x, y, width, height, depth from, depth to.
    fn viewport(&mut self, viewport: [f32; 6]);
    /// Table `i` of the row, at the root slot it names, of the draws' or (`compute`) the dispatches' root arguments, as below.
    /// Words it finds for the row's own are kept in the row.
    fn table(&mut self, row: &mut Row, i: usize, compute: bool);
    fn root_view(&mut self, slot: u8, address: u64, unordered: bool, compute: bool);
    fn constants(&mut self, slot: u8, words: &[u32], compute: bool);
    /// Draws or dispatches with what is set. An error: nothing was recorded, and the title's function has to draw it.
    fn draw(&mut self, row: &mut Row, work: Work) -> Result<(), Why>;
}

/// The title's lists.
pub trait Lists {
    type Host<'a>: Host;
    /// Whether the hosts read root arguments by a root signature ([`Host::root`]). Without one a pipeline says by itself what
    /// its arguments are.
    fn roots(&self) -> bool {
        false
    }
    /// Lends the host list behind the title's list `list` for as long as `f` runs. Not called where there is none.
    fn with(&mut self, list: u64, f: impl FnOnce(&mut Self::Host<'_>));
    /// Nothing the recorder set on it is relied on any more: what was gathered is recorded, no table of the recorder's is
    /// named, and the state the title set is set again.
    fn leave(&mut self, list: u64);
}
