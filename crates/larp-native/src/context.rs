//! What a pass stored for its next draw, as the title's context holds it: where each thing lies, what the bits of
//! "what changed" mean, and [`Context`], which reads them and serves them as the title's own draws do.

/// Offsets in a context: the objects bound to its slots, by kind, and how many slots there are.
pub const VIEWS: usize = 0x40;
pub const UNORDERED: usize = 0x39C0;
pub const CONSTANTS: usize = 0x5540;
pub const VIEW_SLOTS: usize = 1840;
pub const UNORDERED_SLOTS: usize = 880;
pub const CONSTANT_SLOTS: usize = 408;
/// Counts of bytes a slot's memory still has to be sent, 16 bits a slot: views, constants. A fill that skips
/// them loses the title's own late uploads. While a count is not 0 its slot holds the bytes' address, not an
/// object; the title's fill sends them, puts the object there and clears the count.
pub const VIEWS_OWED: usize = 0x6200;
pub const CONSTANTS_OWED: usize = 0x70C0;
/// Where an object holds the address of its record: a view's, a constant block's.
pub const VIEW_RECORD: usize = 0x18;
pub const CONSTANT_RECORD: usize = 0x38;

/// The state a draw is made with, as the setters leave it. Bytes and words are named as such: what lies next to
/// them is another field, so a wider read takes that along.
pub mod at {
    /// The compute program's record.
    pub const COMPUTE: usize = 0x10;
    /// Changes since the last call of either kind, 64 bits, laid out as [`super::changed`].
    pub const PENDING: usize = 0x20;
    /// Addresses of root views: graphics, then compute.
    pub const ROOT_VIEWS: usize = 0xDA40;
    pub const ROOT_UNORDERED: usize = 0xDA80;
    pub const COMPUTE_ROOT_VIEWS: usize = 0xDAC0;
    pub const COMPUTE_ROOT_UNORDERED: usize = 0xDB00;
    /// Which context this is, and the number of its segment, 32 bits each.
    pub const INDEX: usize = 0x12190;
    pub const SEGMENT: usize = 0x12194;
    /// A byte: the segment has work in it. All ten draws set it; for a dispatch its callers do.
    pub const USED: usize = 0x121A4;
    /// Where the segment's status word lies; its bit 26 up keeps the segment from ending under a call of [`CALL_BACK`].
    pub const STATUS: usize = 0x12198;
    /// Called before the state is read where [`super::changed::CALL_BACK`] asks for it; it binds more. Then its
    /// argument.
    pub const CALL_BACK: usize = 0x122C0;
    pub const CALL_BACK_DATA: usize = 0x122C8;
    /// Four floats.
    pub const BLEND_FACTOR: usize = 0x12310;
    pub const VERTEX_LAYOUT: usize = 0x12320;
    /// The graphics programs' record.
    pub const PROGRAMS: usize = 0x12328;
    /// The pipeline a pass names; 0: it is looked up by [`super::PipelineKey`].
    pub const PIPELINE: usize = 0x12330;
    /// Six floats: x, y, width, height, depth from, depth to.
    pub const VIEWPORT: usize = 0x12338;
    /// Four whole numbers: x, y, width, height.
    pub const SCISSOR: usize = 0x12350;
    /// 64 bits, 16 samples for each pixel of a quad; all ones: none left out.
    pub const QUAD_MASK: usize = 0x12360;
    pub const STENCIL_REF: usize = 0x12368;
    /// A byte, a word, a word: rows of the title's lists of states.
    pub const RASTER: usize = 0x1236C;
    pub const DEPTH_STATE: usize = 0x1236E;
    pub const BLEND: usize = 0x12378;
    /// Two floats; they count only where the depth state asks for bounds.
    pub const DEPTH_BOUNDS: usize = 0x12370;
    /// Bytes: samples (the low seven bits), topology.
    pub const SAMPLES: usize = 0x1237A;
    pub const TOPOLOGY: usize = 0x1237D;
    /// The low 24 bits. No bit announces it: it has to be compared.
    pub const SHADING_RATE: usize = 0x12380;
    /// Eight bytes for the targets' formats, one for the depth's.
    pub const FORMATS: usize = 0x12410;
    /// Sixteen objects, their number (32 bits), and for each the stride (low half) and the offset (high half).
    pub const VERTEX_BUFFERS: usize = 0x12420;
    pub const VERTEX_COUNT: usize = 0x12530;
    pub const VERTEX_PLACES: usize = 0x12538;
    pub const INDEX_BUFFER: usize = 0x12638;
    /// What the next draw, and the next dispatch, has to serve: [`super::changed`].
    pub const DRAW_CHANGED: usize = 0x12520;
    pub const DISPATCH_CHANGED: usize = 0x12528;
    /// Eight objects, the depth's, a byte for a depth only read, and the targets' number (32 bits).
    pub const TARGETS: usize = 0x12640;
    pub const DEPTH: usize = 0x12680;
    pub const DEPTH_READ_ONLY: usize = 0x12688;
    pub const TARGET_COUNT: usize = 0x1268C;
    /// A byte: wait for a pipeline still being built.
    pub const PIPELINE_WAIT: usize = 0x126E2;
    /// The graphics queue's part of the context, and the open list; 0: none.
    pub const GRAPHICS: usize = 0x12780;
    pub const LIST: usize = 0x127C8;
    /// A byte, 1: the states of targets are followed in this context.
    pub const FOLLOWS: usize = 0x1220C;
    /// How many groups of barriers wait to be sent (32 bits).
    pub const BARRIERS: usize = 0x2D920;
    /// Four finished tables a pass brings itself; 0: the table is filled.
    pub const TABLES: usize = 0x32160;
    /// The pipeline last set, by a draw or a dispatch; 0: there is none and the draw is left out.
    pub const PIPELINE_SET: usize = 0x32148;
    /// The four tables the open list has; 0: none yet.
    pub const TABLES_BOUND: usize = 0x32180;
    /// Which compute root signature the open list has, by the address the program's record names.
    pub const COMPUTE_ROOT_SET: usize = 0x32150;
    /// Sixteen words: a draw's, a dispatch's.
    pub const ROOT_CONSTANTS: usize = 0x47A48;
    pub const COMPUTE_ROOT_CONSTANTS: usize = 0x475A0;
}

/// From a state to the copy of what the last draw sent. The setters clear a change's bit where the new value is
/// the one sent last, so whoever serves a bit has to keep this copy too: else a value set back to the title's
/// last one looks unchanged. Holds for the blend factor and for all from the pipeline to the shading rate.
/// Not to be written for the raster state: the title's draws leave that copy at "none", and one of ours there
/// would hide the title's own later changes.
pub const SENT: usize = 0x80;

/// The bits of "what changed", in the title's order.
pub mod changed {
    pub const PROGRAMS: u64 = 1 << 16;
    pub const COMPUTE_PROGRAM: u64 = 1 << 17;
    pub const TOPOLOGY: u64 = 1 << 18;
    pub const RASTER: u64 = 1 << 19;
    pub const DEPTH_STATE: u64 = 1 << 20;
    /// The blend state and the quad mask share one.
    pub const BLEND_OR_QUAD_MASK: u64 = 1 << 21;
    pub const TARGETS: u64 = 1 << 22;
    pub const VERTEX_LAYOUT: u64 = 1 << 23;
    pub const INDEX_BUFFER: u64 = 1 << 24;
    pub const STENCIL_REF: u64 = 1 << 25;
    pub const BLEND_FACTOR: u64 = 1 << 26;
    pub const VIEWPORT: u64 = 1 << 27;
    pub const SCISSOR: u64 = 1 << 28;
    pub const VERTEX_BUFFERS: u64 = 1 << 29;
    pub const DEPTH_BOUNDS: u64 = 1 << 30;
    pub const SAMPLES: u64 = 1 << 31;
    pub const ROOT_VIEWS: u64 = 1 << 36;
    pub const ROOT_UNORDERED: u64 = 1 << 37;
    pub const ROOT_CONSTANTS: u64 = 1 << 38;

    /// What a draw and a dispatch take over from the pending bits.
    pub const OF_A_DRAW: u64 = 0x3FF_FFFD_FFFF;
    pub const OF_A_DISPATCH: u64 = 0x372_0002_F0FF;
    /// Root arguments: a call of one kind that had any of these raises all of them for the other kind.
    pub const SHARED: u64 = 0x70_0000_F0FF;
    /// Any of these sends more than root arguments.
    pub const STATE: u64 = 0xFFFF_FF8F_FFFF_0F00;
    /// Pending of every kind, as an opened list raises it.
    pub const PENDING: u64 = 0xFF_FFFF_FFFF;
    /// The passes ask to be called before the state is read.
    pub const CALL_BACK: u64 = 3 << 40;
    /// A change of the looked-up pipeline.
    pub const PIPELINE_KEY: u64 = 0x80FD_0000;

    /// Table 0 to 3: its views, its unordered views, its constants.
    pub const fn table(group: u32) -> u64 {
        0x1011 << (group & 3)
    }
}

/// Where the graphics programs' record says what they take of the context.
pub mod programs {
    /// Four layouts of tables, and the root slot of each (a byte, [`NONE`]: no such table).
    pub const LAYOUTS: usize = 0x30;
    pub const TABLES: usize = 0x50;
    pub const NONE: u8 = 0xFF;
    /// Bytes: the root constants' slot and how many; the first root view and how many; the same for unordered ones.
    pub const CONSTANTS: usize = 0x56;
    pub const VIEWS: usize = 0x58;
    pub const UNORDERED: usize = 0x5A;
    /// The draws' root signature. (A compute program's: [`ROOT`].)
    pub const ROOT_OF_DRAWS: usize = 0x80;

    /// A compute program's record says the same from here on, so with each of the above behind it.
    pub const COMPUTE: usize = 0xB8;
    /// Of a compute program's record: 64 bits of flags ([`UNMADE`] of them: its pipeline is not to be set), its root
    /// signature, its pipeline. With all four of [`TABLES`] at [`NONE`] it has no tables.
    pub const FLAGS: usize = 0x50;
    pub const FLAGS_OF_PIPELINE: u64 = 3 << 56;
    pub const UNMADE: u64 = 2 << 56;
    pub const ROOT: usize = 0x118;
    pub const PIPELINE: usize = 0x120;
}

/// A context of the title's, on the thread that records with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Context(u64);

impl Context {
    /// # Safety
    /// `at` is a graphics context of the title's (or memory of its form), and the calling thread is the one that
    /// records with it, for as long as the answer is used.
    pub unsafe fn at(at: u64) -> Context {
        Context(at)
    }

    pub fn address(self) -> u64 {
        self.0
    }

    /// The graphics queue's part, which the title's functions of the list take.
    pub fn queue(self) -> u64 {
        self.0 + at::GRAPHICS as u64
    }

    /// The field at `offset`.
    #[inline(always)]
    pub fn get<T: Copy>(self, offset: usize) -> T {
        // SAFETY: by [`Context::at`]'s contract; the fields are plain numbers.
        unsafe { ((self.0 as usize + offset) as *const T).read_unaligned() }
    }

    #[inline(always)]
    pub fn set<T: Copy>(self, offset: usize, value: T) {
        // SAFETY: as above.
        unsafe { ((self.0 as usize + offset) as *mut T).write_unaligned(value) };
    }

    /// The copy of what was sent, of the field at `offset`.
    #[inline(always)]
    pub fn sent<T: Copy>(self, offset: usize) -> T {
        self.get(offset + SENT)
    }

    #[inline(always)]
    pub fn mark_sent<T: Copy>(self, offset: usize) {
        self.set(offset + SENT, self.get::<T>(offset));
    }

    /// The first half of what each of the title's draws does with its bits: what is pending goes into the draws' and the
    /// dispatches' words. The draws' word.
    #[inline(always)]
    pub fn take(self) -> u64 {
        let pending = self.get::<u64>(at::PENDING);
        let draws = self.get::<u64>(at::DRAW_CHANGED) | pending & changed::OF_A_DRAW;
        self.set(at::DRAW_CHANGED, draws);
        self.set(at::DISPATCH_CHANGED, self.get::<u64>(at::DISPATCH_CHANGED) | pending & changed::OF_A_DISPATCH);
        self.set(at::PENDING, 0u64);
        draws
    }

    /// The second half, behind the call the passes asked for: what that call left pending is served too, and nothing is
    /// left for the next draw. What this draw has to serve.
    #[inline(always)]
    pub fn settle(self) -> u64 {
        let pending = self.get::<u64>(at::PENDING);
        self.set(at::PENDING, 0u64);
        self.set(at::DISPATCH_CHANGED, self.get::<u64>(at::DISPATCH_CHANGED) | pending);
        let draws = self.get::<u64>(at::DRAW_CHANGED) | pending;
        self.set(at::DRAW_CHANGED, 0u64);
        draws
    }

    /// Calls what the passes asked for before a draw (`bits`: the draws' word), if they did. It binds more.
    #[inline(always)]
    pub fn call_back(self, bits: u64) {
        if bits & changed::CALL_BACK != 0 {
            self.called_back(bits);
        }
    }

    #[inline(never)]
    fn called_back(self, bits: u64) {
        let call = self.get::<usize>(at::CALL_BACK);
        if call == 0 {
            return;
        }
        /// Bit 26 of the status word.
        const HELD: i32 = 0x400_0000;
        // SAFETY: the context's segment, whose status word other threads count in too; the function the title put there.
        unsafe {
            let status = std::sync::atomic::AtomicI32::from_ptr(self.get::<usize>(at::STATUS) as *mut i32);
            let call: extern "system" fn(u64, u64, u64) = std::mem::transmute(call);
            status.fetch_add(HELD, std::sync::atomic::Ordering::SeqCst);
            call(self.0, bits, self.get(at::CALL_BACK_DATA));
            status.fetch_sub(HELD, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// Everything is to be sent again by whoever draws next, as in a list just opened: each copy of what was sent is the
    /// complement of its field. (The call before a draw is not asked for: what it bound is in the slots.)
    pub fn raise_all(self) {
        const NEVER: f32 = f32::NAN;
        self.set(at::BLEND_FACTOR + SENT, [NEVER; 4]);
        for offset in [at::PIPELINE, at::VIEWPORT, at::VIEWPORT + 8, at::VIEWPORT + 16, at::SCISSOR, at::SCISSOR + 8, at::QUAD_MASK] {
            self.set(offset + SENT, !self.get::<u64>(offset));
        }
        self.set(at::STENCIL_REF + SENT, !self.get::<u32>(at::STENCIL_REF));
        self.set(at::RASTER + SENT, u8::MAX);
        self.set(at::DEPTH_STATE + SENT, 0x1FFu16);
        self.set(at::DEPTH_BOUNDS + SENT, [NEVER; 2]);
        self.set(at::TOPOLOGY + SENT, u8::MAX);
        self.set(at::SHADING_RATE + SENT, !self.get::<u32>(at::SHADING_RATE));
        self.set(at::DRAW_CHANGED, self.get::<u64>(at::DRAW_CHANGED) | changed::OF_A_DRAW & !changed::CALL_BACK);
        self.set(at::DISPATCH_CHANGED, self.get::<u64>(at::DISPATCH_CHANGED) | changed::OF_A_DISPATCH & !changed::CALL_BACK);
    }

    /// The key the title looks a pipeline up by, where the pass names none.
    pub fn key(self) -> PipelineKey {
        PipelineKey {
            programs: self.get(at::PROGRAMS),
            vertex_layout: self.get(at::VERTEX_LAYOUT),
            blend: self.get(at::BLEND),
            depth: self.get(at::DEPTH_STATE),
            raster: self.get(at::RASTER),
            samples: self.get(at::SAMPLES),
            topology: self.get(at::TOPOLOGY),
            formats: self.get(at::FORMATS),
        }
    }
}

/// What the title looks a pipeline up by, where the pass names none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PipelineKey {
    pub programs: u64,
    pub vertex_layout: u64,
    pub blend: u16,
    pub depth: u16,
    pub raster: u8,
    pub samples: u8,
    pub topology: u8,
    pub formats: [u8; 9],
}

impl PipelineKey {
    /// The 32 bytes the title's lookup reads.
    pub fn bytes(&self) -> [u8; 32] {
        let mut b = [0; 32];
        b[..8].copy_from_slice(&self.programs.to_le_bytes());
        b[8..16].copy_from_slice(&self.vertex_layout.to_le_bytes());
        b[16..18].copy_from_slice(&self.blend.to_le_bytes());
        b[18..20].copy_from_slice(&self.depth.to_le_bytes());
        b[20] = self.raster;
        b[21] = self.samples & 0x7F;
        b[22] = topology_class(self.topology);
        b[23..].copy_from_slice(&self.formats);
        b
    }
}

/// The kind of topology a pipeline is made for: points, lines, the console's rectangles, patches, else triangles.
pub fn topology_class(topology: u8) -> u8 {
    match topology {
        1 => 1,
        2 | 3 => 2,
        0x11 => 0x11,
        0x20.. => 0x20,
        _ => 4,
    }
}

/// The scissor rectangle (left, top, right, bottom) the title sends: its own, cut to the viewport. So a changed
/// viewport alone sends it again.
pub fn scissor(viewport: [f32; 4], own: [i32; 4]) -> [i32; 4] {
    let [x, y, w, h] = viewport;
    let (low, high) = ([x as i32, y as i32], [(x + w) as i32, (y + h) as i32]);
    let edges = [own[0], own[1], own[0].wrapping_add(own[2]), own[1].wrapping_add(own[3])];
    std::array::from_fn(|i| if low[i & 1] > edges[i] { low[i & 1] } else { edges[i].min(high[i & 1]) })
}

/// One line of a table's layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line {
    /// The context's slot.
    pub slot: u16,
    /// The entry of the table it goes to.
    pub entry: u16,
    /// Which of the title's null records stands for an empty slot.
    pub null: Null,
}

/// The null record of an empty slot. One of another kind than the program reads loses the card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Null {
    /// By the number the layout gives, 0 to 3.
    Kind(u8),
    /// Marked by the word's bit 15.
    Marked,
}

impl Line {
    pub fn of(word: u32) -> Line {
        let null = if word & 0x8000 != 0 { Null::Marked } else { Null::Kind((word >> 12 & 3) as u8) };
        Line { slot: (word & 0x7FF) as u16, entry: (word >> 16 & 0x3FF) as u16, null }
    }
}

/// What a line's slot names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    View,
    Unordered,
    Constant,
}

/// Calls `f` with each line of the layout at `at`, as the title's fill of a table for one draw reads it.
///
/// # Safety
/// A layout of the title's lies there.
#[inline(always)]
pub unsafe fn each_line(at: u64, mut f: impl FnMut(Class, Line)) {
    // SAFETY: the caller's: the counts, and as many words behind the head as they say.
    let count = |k: u64| u32::from(unsafe { ((at + k) as *const u8).read() });
    let mut word = (at + 0x18) as *const u32;
    for (class, n) in [(Class::View, count(0xB)), (Class::Unordered, count(0xD)), (Class::Constant, count(0xF))] {
        for _ in 0..n {
            // SAFETY: as above.
            unsafe {
                f(class, Line::of(word.read_unaligned()));
                word = word.add(1);
            }
        }
    }
}

/// A layout's lines with their class, from its bytes: the counts at +0xB, +0xD and +0xF, the lines from +0x18
/// on. None where it is cut short or names an entry past the table's size (at +8).
pub fn lines(layout: &[u8]) -> Option<Vec<(Class, Line)>> {
    let head = layout.get(..0x18)?;
    let size = u16::from_le_bytes([head[8], head[9]]);
    let runs = [(Class::View, head[0xB]), (Class::Unordered, head[0xD]), (Class::Constant, head[0xF])];
    let mut words = layout[0x18..].chunks_exact(4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]));
    let mut out = Vec::new();
    for (class, n) in runs {
        for _ in 0..n {
            let line = Line::of(words.next()?);
            if line.entry >= size {
                return None;
            }
            out.push((class, line));
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(size: u16, runs: [u8; 3], words: &[u32]) -> Vec<u8> {
        let mut b = vec![0u8; 0x18];
        b[8..10].copy_from_slice(&size.to_le_bytes());
        (b[0xB], b[0xD], b[0xF]) = (runs[0], runs[1], runs[2]);
        b.extend(words.iter().flat_map(|w| w.to_le_bytes()));
        b
    }

    /// Offset and size of each field, so that a slip in one shows as an overlap.
    #[test]
    fn no_field_lies_in_another() {
        let mut fields = vec![
            (at::COMPUTE, 8), (at::PENDING, 8), (VIEWS, VIEW_SLOTS * 8), (UNORDERED, UNORDERED_SLOTS * 8), (CONSTANTS, CONSTANT_SLOTS * 8),
            (VIEWS_OWED, VIEW_SLOTS * 2), (CONSTANTS_OWED, CONSTANT_SLOTS * 2), (at::ROOT_VIEWS, 8), (at::ROOT_UNORDERED, 8),
            (at::COMPUTE_ROOT_VIEWS, 8), (at::COMPUTE_ROOT_UNORDERED, 8), (at::INDEX, 4), (at::SEGMENT, 4), (at::USED, 1), (at::CALL_BACK, 8),
            (at::CALL_BACK_DATA, 8), (at::BLEND_FACTOR, 16), (at::VERTEX_LAYOUT, 8), (at::PROGRAMS, 8), (at::PIPELINE, 8), (at::VIEWPORT, 24),
            (at::SCISSOR, 16), (at::QUAD_MASK, 8), (at::STENCIL_REF, 4), (at::RASTER, 1), (at::DEPTH_STATE, 2), (at::DEPTH_BOUNDS, 8),
            (at::BLEND, 2), (at::SAMPLES, 1), (at::TOPOLOGY, 1), (at::SHADING_RATE, 3), (at::FORMATS, 9), (at::VERTEX_BUFFERS, 128),
            (at::DRAW_CHANGED, 8), (at::DISPATCH_CHANGED, 8), (at::VERTEX_COUNT, 4), (at::VERTEX_PLACES, 128), (at::INDEX_BUFFER, 8),
            (at::TARGETS, 64), (at::DEPTH, 8), (at::DEPTH_READ_ONLY, 1), (at::TARGET_COUNT, 4), (at::PIPELINE_WAIT, 1), (at::LIST, 8),
            (at::PIPELINE_SET, 8), (at::TABLES, 32), (at::ROOT_CONSTANTS, 64), (at::STATUS, 8), (at::FOLLOWS, 1), (at::BARRIERS, 4),
            (at::TABLES_BOUND, 32), (at::COMPUTE_ROOT_SET, 8), (at::COMPUTE_ROOT_CONSTANTS, 64),
        ];
        // The copies of what was sent take room of their own.
        fields.extend([(at::BLEND_FACTOR + SENT, 16), (at::PIPELINE + SENT, at::SHADING_RATE + 4 - at::PIPELINE)]);
        fields.sort_unstable();
        for w in fields.windows(2) {
            assert!(w[0].0 + w[0].1 <= w[1].0, "{:#x} reaches into {:#x}", w[0].0, w[1].0);
        }
    }

    #[test]
    fn the_changed_bits_agree_with_the_titles_masks() {
        use changed::*;
        let tables = (0..4).map(table).fold(0, |a, b| a | b);
        assert_eq!(tables | ROOT_VIEWS | ROOT_UNORDERED | ROOT_CONSTANTS, SHARED);
        // Of the two programs' bits each kind of call takes its own.
        assert_eq!((OF_A_DRAW & (PROGRAMS | COMPUTE_PROGRAM), OF_A_DISPATCH & (PROGRAMS | COMPUTE_PROGRAM)), (PROGRAMS, COMPUTE_PROGRAM));
        assert_eq!(OF_A_DRAW & (SHARED | CALL_BACK), SHARED | CALL_BACK);
        assert_eq!(OF_A_DISPATCH & (SHARED | CALL_BACK), SHARED | CALL_BACK);
        let key = PROGRAMS | TOPOLOGY | RASTER | DEPTH_STATE | BLEND_OR_QUAD_MASK | TARGETS | VERTEX_LAYOUT | SAMPLES;
        assert_eq!(key, PIPELINE_KEY);
        // What only the list takes is no part of the key.
        assert_eq!((INDEX_BUFFER | STENCIL_REF | BLEND_FACTOR | VIEWPORT | SCISSOR | VERTEX_BUFFERS | DEPTH_BOUNDS) & PIPELINE_KEY, 0);
    }

    fn context() -> (Vec<u64>, Context) {
        let mut memory = vec![0u64; 0x4_8000 / 8];
        let at = memory.as_mut_ptr() as u64;
        // SAFETY: memory of a context's size, this thread's alone.
        (memory, unsafe { Context::at(at) })
    }

    #[test]
    fn bits_go_to_draws_and_dispatches_and_are_served_once() {
        use changed::*;
        let (_memory, c) = context();
        c.set(at::PENDING, PROGRAMS | COMPUTE_PROGRAM | table(2));
        c.set(at::DRAW_CHANGED, VIEWPORT);
        assert_eq!(c.take(), PROGRAMS | table(2) | VIEWPORT);
        assert_eq!(c.get::<u64>(at::DISPATCH_CHANGED), COMPUTE_PROGRAM | table(2));
        // What the call before the draw binds is served by the same draw.
        c.set(at::PENDING, table(0));
        assert_eq!(c.settle(), PROGRAMS | table(2) | table(0) | VIEWPORT);
        assert_eq!((c.get::<u64>(at::PENDING), c.get::<u64>(at::DRAW_CHANGED)), (0, 0));
        assert_eq!(c.get::<u64>(at::DISPATCH_CHANGED), COMPUTE_PROGRAM | table(2) | table(0));
        assert_eq!(c.take() | c.settle(), 0);
    }

    #[test]
    fn the_call_a_pass_asks_for_is_made_with_the_segment_held() {
        static SEEN: std::sync::Mutex<(u64, u64, i32)> = std::sync::Mutex::new((0, 0, 0));
        extern "system" fn call(context: u64, bits: u64, data: u64) {
            // SAFETY: the test's own context, on its thread.
            let c = unsafe { Context::at(context) };
            // SAFETY: its status word.
            *SEEN.lock().unwrap() = (bits, data, unsafe { *(c.get::<u64>(at::STATUS) as *const i32) });
            c.set(at::PENDING, changed::table(1));
        }
        let (_memory, c) = context();
        let mut status = 5i32;
        c.set(at::STATUS, &raw mut status as u64);
        c.set(at::CALL_BACK_DATA, 77u64);
        // Asked for, and nothing there to call.
        c.call_back(changed::CALL_BACK);
        c.set(at::CALL_BACK, call as *const () as usize);
        c.call_back(changed::VIEWPORT);
        assert_eq!(*SEEN.lock().unwrap(), (0, 0, 0));
        c.call_back(changed::CALL_BACK | 1);
        assert_eq!(*SEEN.lock().unwrap(), (changed::CALL_BACK | 1, 77, 5 + 0x400_0000));
        assert_eq!(status, 5);
        assert_eq!(c.settle(), changed::table(1));
    }

    #[test]
    fn after_raising_all_no_copy_is_its_field() {
        let (_memory, c) = context();
        for offset in (at::BLEND_FACTOR..at::SHADING_RATE + 4).step_by(4) {
            c.set(offset, 0x3F80_0000u32);
        }
        c.raise_all();
        for (offset, len) in [(at::BLEND_FACTOR, 4), (at::PIPELINE, 2), (at::VIEWPORT, 6), (at::SCISSOR, 4), (at::QUAD_MASK, 2), (at::STENCIL_REF, 1)] {
            for k in 0..len {
                assert_ne!(c.get::<f32>(offset + 4 * k), c.sent::<f32>(offset + 4 * k), "{offset:#x} {k}");
            }
        }
        assert_ne!(c.get::<u8>(at::TOPOLOGY), c.sent::<u8>(at::TOPOLOGY));
        assert_ne!(c.get::<u16>(at::DEPTH_STATE), c.sent::<u16>(at::DEPTH_STATE));
        assert_eq!(c.get::<u64>(at::DRAW_CHANGED) & changed::PIPELINE_KEY, changed::PIPELINE_KEY);
        assert_eq!(c.get::<u64>(at::DRAW_CHANGED) & changed::CALL_BACK, 0);
    }

    #[test]
    fn a_pipelines_key_has_the_titles_order() {
        let key = PipelineKey {
            programs: 0x1122, vertex_layout: 0x3344, blend: 0x0506, depth: 0x0708, raster: 9, samples: 0x84, topology: 5,
            formats: [1, 2, 3, 4, 5, 6, 7, 8, 40],
        };
        let b = key.bytes();
        assert_eq!((b[0], b[8]), (0x22, 0x44));
        assert_eq!(b[16..], [6, 5, 8, 7, 9, 4, 4, 1, 2, 3, 4, 5, 6, 7, 8, 40]);
        assert_eq!([1, 2, 3, 4, 5, 6, 0x11, 0x13, 0x20, 0x24].map(topology_class), [1, 2, 2, 4, 4, 4, 0x11, 4, 0x20, 0x20]);
    }

    #[test]
    fn the_scissor_is_cut_to_the_viewport() {
        assert_eq!(scissor([0.0, 0.0, 1920.0, 1080.0], [0, 0, 16384, 16384]), [0, 0, 1920, 1080]);
        assert_eq!(scissor([100.0, 50.0, 200.0, 100.0], [120, 0, 40, 500]), [120, 50, 160, 150]);
        // Outside of it: empty, at its edge.
        assert_eq!(scissor([100.0, 100.0, 50.0, 50.0], [0, 0, 10, 10]), [100, 100, 100, 100]);
    }

    #[test]
    fn a_line_names_slot_entry_and_null() {
        assert_eq!(Line::of(5 << 16 | 0x2000 | 0x123), Line { slot: 0x123, entry: 5, null: Null::Kind(2) });
        assert_eq!(Line::of(0x3FF << 16 | 0x8000 | 0x7FF), Line { slot: 0x7FF, entry: 0x3FF, null: Null::Marked });
        // The entry's place in bytes, as the title's fill works it out from the same word.
        for word in [0u32, 7 << 16, 0x155 << 16 | 0x7FF, 0x3FF << 16 | 0xFFFF] {
            assert_eq!(u32::from(Line::of(word).entry) * 32, word >> 11 & 0x7FE0);
        }
    }

    #[test]
    fn a_layout_is_read_whole_or_not_at_all() {
        let good = layout(4, [2, 1, 1], &[1, 1 << 16 | 2, 2 << 16 | 3, 3 << 16 | 4]);
        let read = lines(&good).unwrap();
        let mut each = Vec::new();
        // SAFETY: a layout just made.
        unsafe { each_line(good.as_ptr() as u64, |class, line| each.push((class, line))) };
        assert_eq!(each, read);
        assert_eq!(read.iter().map(|l| l.0).collect::<Vec<_>>(), [Class::View, Class::View, Class::Unordered, Class::Constant]);
        assert_eq!(read[3].1, Line { slot: 4, entry: 3, null: Null::Kind(0) });
        assert_eq!(lines(&good[..good.len() - 1]), None);
        assert_eq!(lines(&good[..0x17]), None);
        assert_eq!(lines(&layout(1, [2, 0, 0], &[0, 1 << 16])), None);
    }
}
