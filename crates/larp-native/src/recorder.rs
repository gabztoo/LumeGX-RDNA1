//! One draw of the title's, by us: what the title's draw function, its flush and its fill of tables would do, in their
//! order, with the result set on the host list itself.
//!
//! The title's function is a call into its console list for each thing that changed, and a table filled and bound for each
//! group of views. Here the changed bits say what to read again; the state goes to the host list as it lies in the
//! context, and a table is the records of its views ([`crate::row`]).
//!
//! **What the title's own flush served is served**, as its setters compare with what it leaves behind: the bits, the
//! copies of what was sent, the counts of bytes still to be sent, waiting barriers, the states of targets, the pipeline
//! last set, the segment's "used" byte, what a dispatch has to send again.

use crate::border::{Bytes, Host, Lists, Why, Work};
use crate::context::{Context, SENT, at, changed, programs, scissor};
use crate::row::{Row, TABLES, Table};
use crate::title::Title;

/// The console's topologies that are drawn through indices of the title's own.
const FAN: u8 = 6;
const QUADS: u8 = 0x13;

/// What became of a draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Did {
    /// Recorded, or left out by the rule that leaves it out today.
    Drawn,
    /// The title has no pipeline for it: its own function draws nothing either.
    NoPipeline,
    /// Nothing was recorded. The title's function is to be called; all is raised for it.
    Back(Why),
}

/// A recording thread's.
#[derive(Default)]
pub struct Recorder {
    row: Row,
    /// The context of the last draw, and the title's list it was recorded into; 0: none since [`Recorder::enter`].
    context: Option<Context>,
    list: u64,
    /// The segment of the context it was recorded in: a list ended and opened again may be at the same address.
    segment: u32,
    /// The row says what the list has. Else the next draw serves everything.
    known: bool,
    /// The root signature the list has for draws; 0: not known.
    root: u64,
    /// By the program's number of a table, those the draw or dispatch under way binds anew.
    new_tables: u32,
    /// The dispatches' tables, and whether they say what the list has. Else the next dispatch serves everything.
    compute: Row,
    compute_known: bool,
}

impl Recorder {
    /// Ours draws from here on, with nothing taken for sent: the first draw serves all.
    pub fn enter(&mut self) {
        (self.context, self.list, self.known, self.root, self.compute_known) = (None, 0, false, 0, false);
    }

    /// A draw of the title's own went between: the next of ours serves everything.
    pub fn forget(&mut self) {
        (self.known, self.root, self.compute_known) = (false, 0, false);
    }

    /// The title draws from here on. To be called on every way out.
    pub fn leave(&mut self, lists: &mut impl Lists) {
        let Some(c) = self.context else {
            return;
        };
        c.raise_all();
        // (A list that has ended since is not touched: its state went with it.)
        if self.list == c.get::<u64>(at::LIST) {
            lists.leave(self.list);
        }
        self.enter();
    }

    /// One draw with context `c`.
    pub fn draw(&mut self, title: &Title, c: Context, work: Work, lists: &mut impl Lists) -> Did {
        // (Another context's list is not looked at again from here: it may have ended. Its next draw serves everything.)
        if self.context != Some(c) {
            self.enter();
            self.context = Some(c);
        }
        // Fans and quads go through the title's index buffer for them, which is put back.
        let topology: u8 = c.get(at::TOPOLOGY);
        if let (Work::Vertices { vertices, instances, first }, FAN | QUADS) = (work, topology) {
            let own: u64 = c.get(at::INDEX_BUFFER);
            let indices = if topology == FAN { (3 * vertices).wrapping_sub(6) } else { 6 * vertices / 4 };
            indexed_by(c, title.indices(topology == FAN));
            let did = self.drawn(title, c, Work::Indices { indices, instances, first: 0, base: first as i32 }, lists);
            indexed_by(c, own);
            return did;
        }
        self.drawn(title, c, work, lists)
    }

    fn drawn(&mut self, title: &Title, c: Context, work: Work, lists: &mut impl Lists) -> Did {
        self.look(title, c);
        if !self.known {
            // (Opening a list raises all by itself. Not relied on.)
            c.raise_all();
            self.known = true;
            self.row.forget();
        }
        let asked = c.take();
        c.call_back(asked);
        let bits = self.serve(title, c, c.settle(), lists.roots());
        if asked & changed::SHARED != 0 {
            c.set(at::DISPATCH_CHANGED, c.get::<u64>(at::DISPATCH_CHANGED) | changed::SHARED);
        }
        c.set(at::USED, 1u8);
        if c.get::<u32>(at::BARRIERS) != 0 {
            (title.send_barriers)(c.queue());
        }
        if c.get::<u64>(at::PIPELINE_SET) == 0 {
            // (What was served is on no list. The next draw with a pipeline serves it.)
            let _ = self.send(title, c, bits, None, lists);
            return Did::NoPipeline;
        }
        match self.send(title, c, bits, Some(work), lists) {
            Ok(()) => Did::Drawn,
            Err(why) => {
                c.raise_all();
                self.forget();
                Did::Back(why)
            }
        }
    }

    /// The context's open list, opened if there is none. In another than the last, neither kind of call knows what it has.
    fn look(&mut self, title: &Title, c: Context) {
        if c.get::<u64>(at::LIST) == 0 {
            (title.open_list)(c.queue());
        }
        let (list, segment) = (c.get(at::LIST), c.get(at::SEGMENT));
        if (list, segment) != (self.list, self.segment) {
            (self.list, self.segment) = (list, segment);
            self.forget();
        }
    }

    /// One dispatch with context `c`, as the title's function makes it.
    pub fn dispatch(&mut self, title: &Title, c: Context, work: Work, lists: &mut impl Lists) -> Did {
        if self.context != Some(c) {
            self.enter();
            self.context = Some(c);
        }
        self.look(title, c);
        c.take();
        if !self.compute_known {
            c.set(at::DISPATCH_CHANGED, c.get::<u64>(at::DISPATCH_CHANGED) | changed::OF_A_DISPATCH & !changed::CALL_BACK);
            self.compute_known = true;
            self.compute.forget();
        }
        let asked: u64 = c.get(at::DISPATCH_CHANGED);
        c.call_back(asked);
        // (What that call left pending waits for the next one, as with the title's.)
        let bits: u64 = c.get(at::DISPATCH_CHANGED);
        let mut serves = 0;
        self.new_tables = 0;
        if bits != 0 {
            serves = self.serve_dispatch(title, c, bits, lists.roots());
            c.set(at::DISPATCH_CHANGED, 0u64);
        }
        if asked & changed::SHARED != 0 {
            c.set(at::DRAW_CHANGED, c.get::<u64>(at::DRAW_CHANGED) | changed::SHARED);
        }
        match self.send_dispatch(c, serves, work, lists) {
            Ok(()) => Did::Drawn,
            Err(why) => {
                // (The title's function sets a pipeline only where another was set last.)
                c.raise_all();
                c.set(at::PIPELINE_SET, 0u64);
                if lists.roots() {
                    // (It may not have reached the list.)
                    c.set(at::COMPUTE_ROOT_SET, 0u64);
                }
                self.forget();
                Did::Back(why)
            }
        }
    }

    /// What only the title's functions can do for the dispatch, before the list is lent; and its tables. The bits with those
    /// a new pipeline or root signature adds.
    fn serve_dispatch(&mut self, title: &Title, c: Context, mut bits: u64, roots: bool) -> u64 {
        let p: usize = c.get(at::COMPUTE);
        // SAFETY: the compute program's record of the context, the title's data.
        let word = |at: usize| unsafe { ((p + at) as *const u64).read() };
        let record = word(programs::PIPELINE);
        if word(programs::FLAGS) & programs::FLAGS_OF_PIPELINE != programs::UNMADE
            && (c.get::<u64>(at::PIPELINE_SET) != record || bits & changed::OF_A_DISPATCH & !changed::CALL_BACK == changed::OF_A_DISPATCH & !changed::CALL_BACK)
        {
            c.set(at::PIPELINE_SET, record);
            // SAFETY: a pipeline object of the title's; its words, as [`pipeline`] keeps them.
            unsafe {
                let list: usize = c.get(at::LIST);
                ((list + 0x544) as *mut [u32; 8]).write_unaligned(((record + 0x10) as *const [u32; 8]).read_unaligned());
            }
            // The next draw sets its own again. (The title raises all of a draw's here: its console list loses the draws'
            // state with the pipeline. The host list keeps it.)
            c.set(at::PIPELINE + SENT, 0u64);
            c.set(at::DRAW_CHANGED, c.get::<u64>(at::DRAW_CHANGED) | changed::PROGRAMS);
            bits |= NEW_PIPELINE;
        }
        let root = word(programs::ROOT);
        if c.get::<u64>(at::COMPUTE_ROOT_SET) != root {
            c.set(at::COMPUTE_ROOT_SET, root);
            bits |= NEW_ROOT | changed::ROOT_VIEWS | changed::ROOT_UNORDERED | changed::ROOT_CONSTANTS;
        }
        if c.get::<u32>(at::BARRIERS) != 0 {
            (title.send_barriers)(c.queue());
        }
        self.new_tables = tables(&mut self.compute, title, c, bits, p + programs::COMPUTE, roots && bits & NEW_ROOT != 0);
        bits
    }

    fn send_dispatch(&mut self, c: Context, bits: u64, work: Work, lists: &mut impl Lists) -> Result<(), Why> {
        let mut done = Err(Why::NoList);
        let (row, new_tables) = (&mut self.compute, self.new_tables);
        let mut taken = 0;
        let roots = lists.roots();
        lists.with(self.list, |host| {
            if bits & NEW_PIPELINE != 0 {
                host.pipeline(c.get(at::PIPELINE_SET));
            }
            if roots && bits & NEW_ROOT != 0 {
                host.root(c.get(at::COMPUTE_ROOT_SET), true);
            }
            taken = arguments(c, bits, host, true);
            for i in (0..TABLES).filter(|i| new_tables >> i & 1 != 0) {
                host.table(row, i, true);
            }
            done = host.draw(row, work);
        });
        self.compute.taken(taken);
        done
    }

    /// What only the title's functions can do for the draw, before the list is lent: its pipeline, the bytes of slots,
    /// the states of its targets; and the row's tables. The bits with those a new pipeline adds.
    fn serve(&mut self, title: &Title, c: Context, mut bits: u64, roots: bool) -> u64 {
        let mut again = false;
        if pipeline(title, c, bits) {
            if roots {
                let root = root_of_draws(c);
                again = std::mem::replace(&mut self.root, root) != root;
            }
            bits |= NEW_PIPELINE | changed::PROGRAMS | changed::ROOT_VIEWS | changed::ROOT_UNORDERED | changed::ROOT_CONSTANTS;
            if c.get::<u64>(at::QUAD_MASK) != u64::MAX {
                c.set(at::QUAD_MASK + SENT, u64::MAX);
                bits |= changed::BLEND_OR_QUAD_MASK;
            }
        }
        if bits & (changed::DEPTH_STATE | changed::TARGETS) != 0 {
            follow_targets(title, c);
        }
        self.new_tables = tables(&mut self.row, title, c, bits, c.get(at::PROGRAMS), again);
        bits
    }

    /// Sets what `bits` say on the host list, and draws.
    fn send(&mut self, title: &Title, c: Context, bits: u64, work: Option<Work>, lists: &mut impl Lists) -> Result<(), Why> {
        // (Said by what was lent alone: a list that lends nothing recorded nothing.)
        let mut done = Err(Why::NoList);
        let (row, new_tables, root) = (&mut self.row, self.new_tables, self.root);
        let mut taken = 0;
        lists.with(self.list, |host| {
            state(title, c, bits, host);
            if bits & NEW_PIPELINE != 0 && root != 0 {
                host.root(root, false);
            }
            taken = arguments(c, bits, host, false);
            for i in (0..TABLES).filter(|i| new_tables >> i & 1 != 0) {
                host.table(row, i, false);
            }
            done = work.map_or(Ok(()), |work| host.draw(row, work));
        });
        self.row.taken(taken);
        done
    }
}

/// The tables of `row` that `bits` or another program ask for, filled: a bit each. `p`: the programs' record, where it says
/// what they take of the context. `again`: those that stand are to be bound again as they are.
fn tables(row: &mut Row, title: &Title, c: Context, bits: u64, p: usize, again: bool) -> u32 {
    let mut new = 0;
    for i in 0..TABLES {
        // SAFETY: the programs' record of the context, the title's data.
        let (slot, layout) =
            unsafe { (((p + programs::TABLES + i) as *const u8).read(), ((p + programs::LAYOUTS + 8 * i) as *const u64).read()) };
        if slot == programs::NONE {
            continue;
        }
        let stands = match row.tables[i] {
            (at, Table::Own { layout: had }) => (at, had) == (slot, layout),
            (at, Table::Brought(table)) => at == slot && table == c.get::<u64>(at::TABLES + 8 * i),
            (_, Table::None) => false,
        };
        if stands && row.has(slot, i) && bits & changed::table(i as u32) == 0 {
            new |= u32::from(again) << i;
            continue;
        }
        if row.fill(title, c, i, (slot, layout)) {
            new |= 1 << i;
        }
    }
    new
}

/// A bit of ours beside the title's (which has none there): the pipeline is another.
const NEW_PIPELINE: u64 = 1 << 63;
/// Another: the dispatches' root signature is another.
const NEW_ROOT: u64 = 1 << 62;

/// The root signature the title sets with the pipeline just found: of the context's programs where a pass named the
/// pipeline, else of those the pipeline was looked up for.
fn root_of_draws(c: Context) -> u64 {
    let p: usize = if c.get::<usize>(at::PIPELINE) != 0 {
        c.get(at::PROGRAMS)
    } else {
        // SAFETY: the pipeline's record of the title's, which names its programs.
        unsafe { ((c.sent::<usize>(at::PIPELINE) + 8) as *const usize).read() }
    };
    // SAFETY: a record of programs of the title's.
    unsafe { ((p + programs::ROOT_OF_DRAWS) as *const u64).read() }
}

/// The context's index buffer is `buffer`.
fn indexed_by(c: Context, buffer: u64) {
    if c.get::<u64>(at::INDEX_BUFFER) != buffer {
        c.set(at::INDEX_BUFFER, buffer);
        c.set(at::DRAW_CHANGED, c.get::<u64>(at::DRAW_CHANGED) | changed::INDEX_BUFFER);
    }
}

/// The pipeline of the draw: the one a pass named, else the title's own look-up by the state's key. Whether it is
/// another record than the one last sent.
#[inline(always)]
fn pipeline(title: &Title, c: Context, bits: u64) -> bool {
    let named: usize = c.get(at::PIPELINE);
    let record = if named != 0 {
        if named == c.sent::<usize>(at::PIPELINE) {
            return false;
        }
        named_and_ready(c)
    } else {
        // (None sent, as behind a dispatch: looked up without a bit too. A pass that names its pipeline clears bits of the
        // key when it is done, the programs' among them.)
        if bits & changed::PIPELINE_KEY == 0 && c.sent::<usize>(at::PIPELINE) != 0 {
            return false;
        }
        looked_up(title, c)
    };
    c.set(at::PIPELINE + SENT, record);
    // SAFETY: a pipeline's record of the title's; the object it names, or none.
    unsafe {
        let object = ((record + 0x38) as *const usize).read();
        c.set(at::PIPELINE_SET, object);
        if object != 0 {
            // (The console list keeps the words of the pipeline it was given, which code of the title's compares.)
            let list: usize = c.get(at::LIST);
            ((list + 0x544) as *mut [u32; 8]).write_unaligned(((object + 0x10) as *const [u32; 8]).read_unaligned());
        }
    }
    true
}

#[inline(never)]
fn looked_up(title: &Title, c: Context) -> usize {
    let key = c.key().bytes();
    let mut words = [0u32; 8];
    for (to, from) in words.iter_mut().zip(key.chunks_exact(4)) {
        *to = u32::from_le_bytes([from[0], from[1], from[2], from[3]]);
    }
    (title.look_up)(&words, c.get(at::PIPELINE_WAIT)) as usize
}

/// The pipeline a pass named, waited for where the context says so.
fn named_and_ready(c: Context) -> usize {
    loop {
        let record: usize = c.get(at::PIPELINE);
        // SAFETY: a pipeline's record: the sign of this byte says that it is made, which another thread may be at.
        let made = unsafe { std::sync::atomic::AtomicI8::from_ptr((record + 0x1D) as *mut i8) }.load(std::sync::atomic::Ordering::Acquire) < 0;
        if made || c.get::<u8>(at::PIPELINE_WAIT) != 1 {
            return record;
        }
        std::hint::spin_loop();
    }
}

/// States as the title's functions take them.
const RENDER_TARGET: u32 = 0xE;
const PART: u32 = 0x100;

/// The state a depth target is needed in, by its object's flags and whether it is only read.
pub fn depth_state(flags: u8, read_only: bool) -> u32 {
    match (flags & 0x60, read_only) {
        (0x40 | 0x60, true) => 0x13,
        (_, true) => 0x14,
        (0, false) => 0xF,
        (0x60, false) => 0x10,
        (0x20, false) => 0x11,
        (_, false) => 0x12,
    }
}

/// The title is told that the draw needs its targets as targets.
fn follow_targets(title: &Title, c: Context) {
    c.mark_sent::<u16>(at::DEPTH_STATE);
    let follows = c.get::<u8>(at::FOLLOWS) == 1;
    let follow = |target: usize, state: u32| {
        // SAFETY: a target of the title's and its texture.
        unsafe {
            let texture = ((target + 8) as *const usize).read();
            if texture == 0 || !title.follows(((texture + 0x12) as *const u16).read()) {
                return;
            }
            if follows {
                let part = ((target + 0x18) as *const [u16; 3]).read_unaligned();
                (title.transition)(c.address(), 0, texture as u64, &part, state | PART);
            }
        }
    };
    for k in 0..c.get::<u32>(at::TARGET_COUNT).min(8) as usize {
        let target: usize = c.get(at::TARGETS + 8 * k);
        if target == 0 {
            break;
        }
        follow(target, RENDER_TARGET);
    }
    let depth: usize = c.get(at::DEPTH);
    if depth != 0 {
        // SAFETY: as above.
        let flags = unsafe { ((depth + 0x12) as *const u8).read() };
        follow(depth, depth_state(flags, c.get::<u8>(at::DEPTH_READ_ONLY) != 0));
    }
}

/// A buffer object's bytes: address, size, and the stride of an element.
fn buffer(object: usize) -> (u64, u32, u32) {
    // SAFETY: a buffer object of the title's.
    unsafe {
        let stride = u32::from(((object + 0xC) as *const u16).read() & 0xFFF);
        (((object + 0x38) as *const u64).read(), ((object + 8) as *const u32).read().wrapping_mul(stride), stride)
    }
}

/// Everything of the state but tables and root arguments, in the order of the title's flush.
#[inline(always)]
fn state(title: &Title, c: Context, bits: u64, host: &mut impl Host) {
    let topology: u8 = c.get(at::TOPOLOGY);
    if topology != c.sent::<u8>(at::TOPOLOGY) {
        c.mark_sent::<u8>(at::TOPOLOGY);
        host.topology(if matches!(topology, FAN | QUADS) { 4 } else { topology.into() });
    }
    // (The rate has no bit, and the host list has no such state.)
    if (c.get::<u32>(at::SHADING_RATE) ^ c.sent::<u32>(at::SHADING_RATE)) & 0xFF_FFFF != 0 {
        c.mark_sent::<u32>(at::SHADING_RATE);
    }
    if bits & NEW_PIPELINE != 0 {
        let object: u64 = c.get(at::PIPELINE_SET);
        if object != 0 {
            host.pipeline(object);
        }
    }
    if bits & (changed::STATE & !(changed::PIPELINE_KEY & !(changed::BLEND_OR_QUAD_MASK | changed::DEPTH_STATE | changed::TARGETS))) != 0 {
        fixed(title, c, bits, host);
    }
}

fn fixed(title: &Title, c: Context, bits: u64, host: &mut impl Host) {
    if bits & changed::INDEX_BUFFER != 0 {
        let object: usize = c.get(at::INDEX_BUFFER);
        host.index_buffer(if object != 0 {
            let (address, size, stride) = buffer(object);
            /// DXGI's R32_UINT and R16_UINT.
            const FORMATS: [u32; 2] = [42, 57];
            Bytes { address, size, stride_or_format: FORMATS[usize::from(stride != 4)] }
        } else {
            Bytes::default()
        });
    }
    if bits & changed::VERTEX_BUFFERS != 0 {
        // (Empty places are left out, and those behind them move up.)
        let (mut views, mut n) = ([Bytes::default(); 16], 0);
        for k in 0..c.get::<u32>(at::VERTEX_COUNT).min(16) as usize {
            let object: usize = c.get(at::VERTEX_BUFFERS + 8 * k);
            if object != 0 {
                let (address, size, _) = buffer(object);
                let [stride, offset] = c.get::<[u32; 2]>(at::VERTEX_PLACES + 8 * k);
                views[n] = Bytes { address: address + u64::from(offset), size: size.wrapping_sub(offset), stride_or_format: stride };
                n += 1;
            }
        }
        if n != 0 {
            host.vertex_buffers(&views[..n]);
        }
    }
    if bits & changed::STENCIL_REF != 0 {
        c.mark_sent::<u32>(at::STENCIL_REF);
        host.stencil_ref(c.get(at::STENCIL_REF));
    }
    if bits & changed::BLEND_OR_QUAD_MASK != 0 && c.get::<u64>(at::QUAD_MASK) != c.sent::<u64>(at::QUAD_MASK) {
        c.mark_sent::<u64>(at::QUAD_MASK);
        host.quad_mask(c.get(at::QUAD_MASK));
    }
    if bits & changed::BLEND_FACTOR != 0 {
        c.mark_sent::<[f32; 4]>(at::BLEND_FACTOR);
        host.blend_factor(&c.get(at::BLEND_FACTOR));
    }
    if bits & changed::TARGETS != 0 {
        targets(c, host);
    }
    if bits & (changed::DEPTH_STATE | changed::TARGETS | changed::DEPTH_BOUNDS) != 0 {
        let bounds: [f32; 2] = if title.takes_bounds(c) { c.get(at::DEPTH_BOUNDS) } else { [0.0, 1.0] };
        if bits & changed::TARGETS != 0 || c.sent::<[f32; 2]>(at::DEPTH_BOUNDS) != bounds {
            c.set(at::DEPTH_BOUNDS + SENT, bounds);
            host.depth_bounds(bounds[0], bounds[1]);
        }
    }
    if bits & (changed::VIEWPORT | changed::SCISSOR) != 0 {
        let viewport: [f32; 6] = c.get(at::VIEWPORT);
        c.mark_sent::<[i32; 4]>(at::SCISSOR);
        host.scissor(scissor([viewport[0], viewport[1], viewport[2], viewport[3]], c.get(at::SCISSOR)));
        if bits & changed::VIEWPORT != 0 {
            c.mark_sent::<[f32; 6]>(at::VIEWPORT);
            host.viewport(viewport);
        }
    }
}

fn targets(c: Context, host: &mut impl Host) {
    // SAFETY: targets of the title's, each with the handle of its view.
    let handle = |target: usize| unsafe { ((target + 0x20) as *const u64).read() };
    let (mut handles, mut n) = ([0u64; 8], 0);
    while n < c.get::<u32>(at::TARGET_COUNT).min(8) as usize {
        let target: usize = c.get(at::TARGETS + 8 * n);
        if target == 0 {
            break;
        }
        handles[n] = handle(target);
        n += 1;
    }
    let depth: usize = c.get(at::DEPTH);
    host.targets(&handles[..n], if depth == 0 { 0 } else { handle(depth) });
}

/// Root views and root constants. The root slots set, a bit each.
#[inline(always)]
fn arguments(c: Context, bits: u64, host: &mut impl Host, compute: bool) -> u64 {
    let mut slots = 0u64;
    if bits & (changed::ROOT_VIEWS | changed::ROOT_UNORDERED | changed::ROOT_CONSTANTS) == 0 {
        return slots;
    }
    let p: usize = if compute { c.get::<usize>(at::COMPUTE) + programs::COMPUTE } else { c.get(at::PROGRAMS) };
    let [views, unordered, words] = if compute {
        [at::COMPUTE_ROOT_VIEWS, at::COMPUTE_ROOT_UNORDERED, at::COMPUTE_ROOT_CONSTANTS]
    } else {
        [at::ROOT_VIEWS, at::ROOT_UNORDERED, at::ROOT_CONSTANTS]
    };
    // SAFETY: the programs' record of the context: a slot and how many from there on.
    let run = |at: usize| unsafe { ((p + at) as *const [u8; 2]).read() };
    for (bit, at, from, unordered) in [
        (changed::ROOT_VIEWS, programs::VIEWS, views, false),
        (changed::ROOT_UNORDERED, programs::UNORDERED, unordered, true),
    ] {
        if bits & bit != 0 {
            let [first, n] = run(at);
            for k in 0..n.min(8) {
                host.root_view(first + k, c.get(from + 8 * usize::from(k)), unordered, compute);
                slots |= 1 << ((first + k) & 63);
            }
        }
    }
    if bits & changed::ROOT_CONSTANTS != 0 {
        let [slot, n] = run(programs::CONSTANTS);
        if n != 0 {
            host.constants(slot, &c.get::<[u32; 16]>(words)[..usize::from(n.min(16))], compute);
            slots |= 1 << (slot & 63);
        }
    }
    slots
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context;

    /// What reached the host list.
    #[derive(Clone, Debug, PartialEq)]
    enum Call {
        Pipeline(u64),
        Root(u64, bool),
        Targets(Vec<u64>, u64),
        Scissor([i32; 4]),
        Viewport([f32; 6]),
        Index(Bytes),
        /// The root slot, and the first words of the table's first entries.
        Table(u8, Vec<u64>),
        View(u8, u64),
        Constants(u8, Vec<u32>),
        Draw(Work),
        /// Topology, masks and other plain numbers.
        Other,
    }

    #[derive(Default)]
    struct Seen {
        calls: Vec<Call>,
        left: Vec<u64>,
        refuse: bool,
        /// There is no host list to lend.
        none: bool,
        /// It reads arguments by a root signature.
        roots: bool,
    }

    impl Host for Seen {
        fn topology(&mut self, _: u32) {
            self.calls.push(Call::Other);
        }
        fn pipeline(&mut self, object: u64) {
            self.calls.push(Call::Pipeline(object));
        }
        fn root(&mut self, signature: u64, compute: bool) {
            self.calls.push(Call::Root(signature, compute));
        }
        fn quad_mask(&mut self, _: u64) {
            self.calls.push(Call::Other);
        }
        fn index_buffer(&mut self, indices: Bytes) {
            self.calls.push(Call::Index(indices));
        }
        fn vertex_buffers(&mut self, _: &[Bytes]) {
            self.calls.push(Call::Other);
        }
        fn stencil_ref(&mut self, _: u32) {
            self.calls.push(Call::Other);
        }
        fn blend_factor(&mut self, _: &[f32; 4]) {
            self.calls.push(Call::Other);
        }
        fn targets(&mut self, handles: &[u64], depth: u64) {
            self.calls.push(Call::Targets(handles.to_vec(), depth));
        }
        fn depth_bounds(&mut self, _: f32, _: f32) {
            self.calls.push(Call::Other);
        }
        fn scissor(&mut self, edges: [i32; 4]) {
            self.calls.push(Call::Scissor(edges));
        }
        fn viewport(&mut self, viewport: [f32; 6]) {
            self.calls.push(Call::Viewport(viewport));
        }
        fn table(&mut self, row: &mut Row, i: usize, _: bool) {
            // SAFETY: the row's own table, of three entries here.
            let first = (0..3).map(|k| unsafe { ((row.address(i) + 32 * k) as *const u64).read() }).collect();
            self.calls.push(Call::Table(row.tables[i].0, first));
        }
        fn root_view(&mut self, slot: u8, address: u64, _: bool, _: bool) {
            self.calls.push(Call::View(slot, address));
        }
        fn constants(&mut self, slot: u8, words: &[u32], _: bool) {
            self.calls.push(Call::Constants(slot, words.to_vec()));
        }
        fn draw(&mut self, _: &mut Row, work: Work) -> Result<(), Why> {
            if self.refuse {
                return Err(Why::TableInHeap);
            }
            self.calls.push(Call::Draw(work));
            Ok(())
        }
    }

    impl Lists for Seen {
        type Host<'a> = Seen;
        fn roots(&self) -> bool {
            self.roots
        }
        fn with(&mut self, _: u64, f: impl FnOnce(&mut Seen)) {
            if !self.none {
                f(self);
            }
        }
        fn leave(&mut self, list: u64) {
            self.left.push(list);
        }
    }

    extern "system" fn no_list(_: u64) -> u64 {
        panic!("the list is open")
    }
    extern "system" fn no_look_up(_: *const [u32; 8], _: u8) -> u64 {
        panic!("the pass names its pipeline")
    }
    /// A record of a pipeline, always the same one.
    extern "system" fn look_up(_: *const [u32; 8], _: u8) -> u64 {
        static RECORD: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
        *RECORD.get_or_init(|| {
            let (record, own) = (leaked(0x40), leaked(0x100));
            put(record + 8, own);
            put(record + 0x38, leaked(0x40));
            record
        })
    }
    /// The object the owed bytes of a slot are given: its record begins with their count.
    extern "system" fn send(_: u64, _: u64, _: u64, bytes: u64) -> u64 {
        object(bytes, context::CONSTANT_RECORD)
    }
    extern "system" fn no_barriers(_: u64) {
        panic!("none wait")
    }
    extern "system" fn no_transition(_: u64, _: u8, _: u64, _: *const [u16; 3], _: u32) {
        panic!("none is followed")
    }

    /// Memory for the rest of the test run, as the title's data.
    fn leaked(bytes: usize) -> u64 {
        Box::leak(vec![0u64; bytes.div_ceil(8)].into_boxed_slice()).as_mut_ptr() as u64
    }
    fn put<T>(at: u64, value: T) {
        // SAFETY: memory of `leaked`.
        unsafe { (at as *mut T).write_unaligned(value) }
    }
    /// An object whose record, named at `at`, begins with `first`.
    fn object(first: u64, at: usize) -> u64 {
        let (object, record) = (leaked(0x80), leaked(32));
        put(record, first);
        put(object + at as u64, record);
        object
    }

    /// A context with one table (root slot 2) of a view (slot 5, entry 0), an empty unordered slot (7, entry 1, null kind
    /// 1) and a constant block (slot 9, entry 2), one root view, two root constants, a pipeline the pass names.
    fn title_and_context() -> (Title, Context) {
        let globals = leaked(0x200);
        let nulls = leaked(32);
        put(nulls, 0xDEADu64);
        put(globals + 8, nulls);
        let title = Title {
            open_list: no_list,
            look_up: no_look_up,
            send_view: send,
            send_constants: send,
            send_barriers: no_barriers,
            transition: no_transition,
            null_views: globals as usize,
            null_unordered: globals as usize,
            null_constants: globals as usize,
            quad_indices: globals as usize + 0x40,
            fan_indices: globals as usize + 0x48,
            heap_buffer: globals as usize + 0x50,
            heap_base: globals as usize + 0x50,
            depth_states: globals as usize + 0x60,
            followed: globals as usize + 0x50,
            signatures: [globals as usize + 0x50; 4],
        };
        // SAFETY: memory of a context's form.
        let c = unsafe { Context::at(leaked(0x4_8000)) };
        let layout = leaked(0x40);
        put(layout + 8, 3u16);
        for (at, n) in [(0xB, 1u8), (0xD, 1), (0xF, 1)] {
            put(layout + at, n);
        }
        for (k, word) in [5u32, 7 | 1 << 12 | 1 << 16, 9 | 2 << 16].into_iter().enumerate() {
            put(layout + 0x18 + 4 * k as u64, word);
        }
        let p = leaked(0x100);
        put(p + programs::LAYOUTS as u64, layout);
        put(p + programs::TABLES as u64, [2u8, programs::NONE, programs::NONE, programs::NONE]);
        put(p + programs::CONSTANTS as u64, [6u8, 2]);
        put(p + programs::VIEWS as u64, [4u8, 1]);
        c.set(at::PROGRAMS, p);
        c.set(at::COMPUTE, compute_program(layout));
        let (record, pipeline) = (leaked(0x40), leaked(0x40));
        put(record + 0x1D, -1i8);
        put(record + 0x38, pipeline);
        c.set(at::PIPELINE, record);
        c.set(at::LIST, leaked(0x600));
        c.set(at::TOPOLOGY, 4u8);
        c.set(at::QUAD_MASK, u64::MAX);
        c.set(at::VIEWPORT, [0f32, 0.0, 64.0, 32.0, 0.0, 1.0]);
        c.set(at::SCISSOR, [0i32, 0, 100, 100]);
        c.set(context::VIEWS + 8 * 5, object(0x55, context::VIEW_RECORD));
        c.set(context::CONSTANTS + 8 * 9, object(0x99, context::CONSTANT_RECORD));
        c.set(at::ROOT_VIEWS, 0x1234_5000u64);
        c.set(at::ROOT_CONSTANTS, [7u32, 8]);
        (title, c)
    }

    /// A compute program that takes the same table (root slot 1), a root view (3), an unordered one (4) and a constant (0).
    fn compute_program(layout: u64) -> u64 {
        let p = leaked(0x200);
        let at = p + programs::COMPUTE as u64;
        put(at + programs::LAYOUTS as u64, layout);
        put(at + programs::TABLES as u64, [1u8, programs::NONE, programs::NONE, programs::NONE]);
        put(at + programs::CONSTANTS as u64, [0u8, 1]);
        put(at + programs::VIEWS as u64, [3u8, 1]);
        put(at + programs::UNORDERED as u64, [4u8, 1]);
        put(p + programs::ROOT as u64, 0x7007u64);
        put(p + programs::PIPELINE as u64, leaked(0x40));
        p
    }

    #[test]
    fn a_dispatch_sends_what_changed_and_leaves_the_draws_their_state() {
        let (title, c) = title_and_context();
        let (mut r, mut host) = (Recorder::default(), Seen::default());
        c.set(at::COMPUTE_ROOT_VIEWS, 0x7000u64);
        c.set(at::COMPUTE_ROOT_UNORDERED, 0x8000u64);
        c.set(at::COMPUTE_ROOT_CONSTANTS, 31u32);
        const GROUPS: Work = Work::Dispatch([4, 5, 6]);
        r.enter();
        r.draw(&title, c, WORK, &mut host);
        host.calls.clear();
        assert_eq!(r.dispatch(&title, c, GROUPS, &mut host), Did::Drawn);
        let object: u64 = c.get(at::PIPELINE_SET);
        let all = [
            Call::Pipeline(object),
            Call::View(3, 0x7000),
            Call::View(4, 0x8000),
            Call::Constants(0, vec![31]),
            Call::Table(1, vec![0x55, 0xDEAD, 0x99]),
            Call::Draw(GROUPS),
        ];
        assert_eq!(host.calls, all);
        assert_eq!(c.get::<u64>(at::DISPATCH_CHANGED), 0);
        // Again: itself alone. A slot of its table: that.
        host.calls.clear();
        r.dispatch(&title, c, GROUPS, &mut host);
        assert_eq!(host.calls, [Call::Draw(GROUPS)]);
        host.calls.clear();
        c.set(context::VIEWS + 8 * 5, object_of(0x56));
        c.set(at::PENDING, changed::table(0));
        r.dispatch(&title, c, GROUPS, &mut host);
        assert_eq!(host.calls, [Call::Table(1, vec![0x56, 0xDEAD, 0x99]), Call::Draw(GROUPS)]);
        // The draw behind it: its pipeline and what goes with that, and the table whose slot changed; no viewport, no target.
        host.calls.clear();
        r.draw(&title, c, WORK, &mut host);
        let drawn: u64 = c.get(at::PIPELINE_SET);
        assert_ne!(drawn, object);
        assert!(host.calls.contains(&Call::Pipeline(drawn)) && host.calls.contains(&Call::Table(2, vec![0x56, 0xDEAD, 0x99])));
        assert!(!host.calls.iter().any(|c| matches!(c, Call::Viewport(_) | Call::Targets(..) | Call::Scissor(_))), "{:?}", host.calls);
        // And the dispatch behind that: its pipeline, what they share, no more than once.
        host.calls.clear();
        r.dispatch(&title, c, GROUPS, &mut host);
        assert_eq!(host.calls.iter().filter(|c| **c == Call::Pipeline(object)).count(), 1);
        // Given back: the title's function sends all of it.
        host.refuse = true;
        assert_eq!(r.dispatch(&title, c, GROUPS, &mut host), Did::Back(Why::TableInHeap));
        assert_eq!((c.get::<u64>(at::PIPELINE_SET), c.get::<u64>(at::DISPATCH_CHANGED)), (0, changed::OF_A_DISPATCH & !changed::CALL_BACK));
    }

    /// A pass names a pipeline behind a dispatch, draws nothing, and is done with it: that clears the programs' bit. The draw
    /// behind it still looks its pipeline up: the list has the dispatch's.
    #[test]
    fn a_draw_behind_a_dispatch_looks_its_pipeline_up_without_a_bit() {
        let (mut title, c) = title_and_context();
        title.look_up = look_up;
        let (mut r, mut host) = (Recorder::default(), Seen::default());
        r.enter();
        r.draw(&title, c, WORK, &mut host);
        r.dispatch(&title, c, Work::Dispatch([1; 3]), &mut host);
        c.set(at::PIPELINE, 0u64);
        c.set(at::DRAW_CHANGED, c.get::<u64>(at::DRAW_CHANGED) & !changed::PIPELINE_KEY);
        host.calls.clear();
        r.draw(&title, c, WORK, &mut host);
        // SAFETY: the record of `look_up`.
        let object = unsafe { ((look_up(std::ptr::null(), 0) + 0x38) as *const u64).read() };
        assert!(host.calls.contains(&Call::Pipeline(object)), "{:?}", host.calls);
        // And then no more.
        host.calls.clear();
        r.draw(&title, c, WORK, &mut host);
        assert_eq!(host.calls, [Call::Draw(WORK)]);
    }

    /// The host is told that there is no index buffer any more.
    #[test]
    fn no_index_buffer_is_said_too() {
        let (title, c) = title_and_context();
        let (mut r, mut host) = (Recorder::default(), Seen::default());
        r.enter();
        r.draw(&title, c, WORK, &mut host);
        host.calls.clear();
        c.set(at::INDEX_BUFFER, 0u64);
        c.set(at::PENDING, changed::INDEX_BUFFER);
        r.draw(&title, c, WORK, &mut host);
        assert_eq!(host.calls, [Call::Index(Bytes::default()), Call::Draw(WORK)]);
    }

    /// A host that reads arguments by a root signature gets it with each pipeline, ahead of the arguments; behind another one
    /// the tables that stand are given again, not filled again.
    #[test]
    fn a_root_signature_goes_ahead_of_what_it_places() {
        let (title, c) = title_and_context();
        let (mut r, mut host) = (Recorder::default(), Seen { roots: true, ..Default::default() });
        let p: u64 = c.get(at::PROGRAMS);
        put(p + programs::ROOT_OF_DRAWS as u64, 0x5005u64);
        r.enter();
        r.draw(&title, c, WORK, &mut host);
        let place = |host: &Seen, of: &dyn Fn(&Call) -> bool| host.calls.iter().position(of);
        let root = place(&host, &|c| *c == Call::Root(0x5005, false)).unwrap();
        assert!(place(&host, &|c| matches!(c, Call::Pipeline(_))).unwrap() < root);
        assert!(root < place(&host, &|c| matches!(c, Call::View(..))).unwrap() && root < place(&host, &|c| matches!(c, Call::Table(..))).unwrap());
        // Another pipeline, the same signature: no table. Then another signature: the table, as it is.
        r.row.place(0, 0x4000);
        for (signature, tables) in [(0x5005u64, 0), (0x5006, 1)] {
            put(p + programs::ROOT_OF_DRAWS as u64, signature);
            let (record, pipeline) = (leaked(0x40), leaked(0x40));
            put(record + 0x1D, -1i8);
            put(record + 0x38, pipeline);
            c.set(at::PIPELINE, record);
            host.calls.clear();
            r.draw(&title, c, WORK, &mut host);
            assert!(host.calls.contains(&Call::Root(signature, false)));
            assert_eq!(host.calls.iter().filter(|c| matches!(c, Call::Table(..))).count(), tables);
            assert_eq!(r.row.placed(0), Some(0x4000));
        }
        // The dispatches': once, until it is another.
        host.calls.clear();
        for (n, calls) in [(0, 1), (1, 0)] {
            r.dispatch(&title, c, Work::Dispatch([1; 3]), &mut host);
            assert_eq!(host.calls.iter().filter(|c| **c == Call::Root(0x7007, true)).count(), calls, "dispatch {n}");
            host.calls.clear();
        }
        // The looked-up pipeline's own programs name it, not the context's.
        let (record, own) = (leaked(0x40), leaked(0x100));
        put(record + 8, own);
        put(own + programs::ROOT_OF_DRAWS as u64, 0x6006u64);
        c.set(at::PIPELINE, 0u64);
        c.set(at::PIPELINE + SENT, record);
        assert_eq!(root_of_draws(c), 0x6006);
    }

    fn object_of(first: u64) -> u64 {
        object(first, context::VIEW_RECORD)
    }

    const WORK: Work = Work::Indices { indices: 3, instances: 1, first: 0, base: 0 };

    #[test]
    fn a_draw_sends_what_changed_and_no_more() {
        let (title, c) = title_and_context();
        let (mut r, mut host) = (Recorder::default(), Seen::default());
        r.enter();
        assert_eq!(r.draw(&title, c, WORK, &mut host), Did::Drawn);
        let object: u64 = c.get(at::PIPELINE_SET);
        for call in [
            Call::Pipeline(object),
            Call::Targets(vec![], 0),
            Call::Scissor([0, 0, 64, 32]),
            Call::Viewport([0.0, 0.0, 64.0, 32.0, 0.0, 1.0]),
            Call::View(4, 0x1234_5000),
            Call::Constants(6, vec![7, 8]),
            Call::Table(2, vec![0x55, 0xDEAD, 0x99]),
        ] {
            assert_eq!(host.calls.iter().filter(|c| **c == call).count(), 1, "{call:?} in {:?}", host.calls);
        }
        assert_eq!(host.calls.last(), Some(&Call::Draw(WORK)));
        assert_eq!((c.get::<u8>(at::USED), c.get::<u64>(at::DRAW_CHANGED)), (1, 0));
        // Nothing changed: the draw alone.
        host.calls.clear();
        r.draw(&title, c, WORK, &mut host);
        assert_eq!(host.calls, [Call::Draw(WORK)]);
        // A slot's object, and bytes a slot is still owed, which are sent once: the table alone.
        host.calls.clear();
        c.set(context::VIEWS + 8 * 5, super::tests::object(0x56, context::VIEW_RECORD));
        c.set(context::CONSTANTS_OWED + 2 * 9, 0x40u16);
        c.set(at::PENDING, changed::table(0));
        r.draw(&title, c, WORK, &mut host);
        assert_eq!(host.calls, [Call::Table(2, vec![0x56, 0xDEAD, 0x40]), Call::Draw(WORK)]);
        assert_eq!(c.get::<u16>(context::CONSTANTS_OWED + 2 * 9), 0);
        // Another segment, its list at the same address: all of it.
        host.calls.clear();
        c.set(at::SEGMENT, 1u32);
        r.draw(&title, c, WORK, &mut host);
        assert!(host.calls.iter().any(|c| matches!(c, Call::Table(..))) && host.calls.contains(&Call::Pipeline(object)));
        // The next dispatch of the title's is told that shared arguments changed.
        assert_eq!(c.get::<u64>(at::DISPATCH_CHANGED) & changed::SHARED, changed::SHARED);
    }

    /// Two programs that use one root slot for different things: the table of the first is bound again when it is back,
    /// though nothing of the table changed.
    #[test]
    fn a_table_another_program_put_something_over_is_bound_again() {
        let (title, c) = title_and_context();
        let (mut r, mut host) = (Recorder::default(), Seen::default());
        r.enter();
        r.draw(&title, c, WORK, &mut host);
        let first: u64 = c.get(at::PROGRAMS);
        let second = leaked(0x100);
        put(second + programs::TABLES as u64, [programs::NONE; 4]);
        put(second + programs::VIEWS as u64, [2u8, 1]);
        for (p, bound) in [(second, None), (first, Some(Call::Table(2, vec![0x55, 0xDEAD, 0x99])))] {
            host.calls.clear();
            c.set(at::PROGRAMS, p);
            c.set(at::PENDING, changed::PROGRAMS | changed::ROOT_VIEWS);
            r.draw(&title, c, WORK, &mut host);
            assert_eq!(host.calls.iter().find(|c| matches!(c, Call::Table(..))), bound.as_ref());
        }
    }

    /// The recorder's one row goes to the context that draws: each has its own tables again when it is back.
    #[test]
    fn contexts_in_turns_serve_all_of_theirs() {
        let ((title, a), (_, b)) = (title_and_context(), title_and_context());
        b.set(context::VIEWS + 8 * 5, object(0x77, context::VIEW_RECORD));
        let (mut r, mut host) = (Recorder::default(), Seen::default());
        r.enter();
        for (c, first) in [(a, 0x55), (b, 0x77), (a, 0x55)] {
            host.calls.clear();
            r.draw(&title, c, WORK, &mut host);
            assert!(host.calls.iter().any(|c| matches!(c, Call::Table(2, t) if t[0] == first)));
        }
        assert!(host.left.is_empty());
    }

    #[test]
    fn a_draw_no_list_took_is_not_called_drawn() {
        let (title, c) = title_and_context();
        let (mut r, mut host) = (Recorder::default(), Seen { none: true, ..Default::default() });
        r.enter();
        assert_eq!(r.draw(&title, c, WORK, &mut host), Did::Back(Why::NoList));
        assert_eq!(c.get::<u64>(at::DRAW_CHANGED), changed::OF_A_DRAW & !changed::CALL_BACK);
        host.none = false;
        assert_eq!(r.draw(&title, c, WORK, &mut host), Did::Drawn);
        assert!(host.calls.iter().any(|c| matches!(c, Call::Table(..))));
    }

    #[test]
    fn the_title_is_told_that_all_changed_when_ours_ends_or_gives_back() {
        let (title, c) = title_and_context();
        let (mut r, mut host) = (Recorder::default(), Seen { refuse: true, ..Default::default() });
        r.enter();
        let all = changed::OF_A_DRAW & !changed::CALL_BACK;
        assert_eq!(r.draw(&title, c, WORK, &mut host), Did::Back(Why::TableInHeap));
        assert_eq!(c.get::<u64>(at::DRAW_CHANGED), all);
        assert_ne!(c.sent::<u64>(at::PIPELINE), c.get::<u64>(at::PIPELINE));
        // The title drew it; the next one of ours sends everything again.
        c.set(at::DRAW_CHANGED, 0u64);
        (host.refuse, host.calls) = (false, Vec::new());
        r.draw(&title, c, WORK, &mut host);
        assert!(host.calls.iter().any(|c| matches!(c, Call::Table(..))) && host.calls.iter().any(|c| matches!(c, Call::Pipeline(_))));
        r.leave(&mut host);
        assert_eq!((c.get::<u64>(at::DRAW_CHANGED), host.left.clone()), (all, vec![c.get::<u64>(at::LIST)]));
        // (Once.)
        r.leave(&mut host);
        assert_eq!(host.left.len(), 1);
    }
}
