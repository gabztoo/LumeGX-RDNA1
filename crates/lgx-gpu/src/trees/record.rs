//! The title's builds, recorded into its lists.
//!
//! The builds of one call go out together: one barrier for everything before them, the decodes, a barrier, the builds, a
//! barrier. Decoded geometry and scratch memory come from one piece of card memory ([`WORK`]) that every list uses from
//! its start: each of the card's queues has its own, and each batch begins by waiting for what came before it there. A batch is cut where
//! the work memory is full, and between bottom levels and the top levels that name them.

use std::sync::{Arc, OnceLock};

use ash::vk;
use lgx_vk::HostBuffer;
use lgx_vk::submit::barrier;

use super::decode::{self, Decode, Decoder};
use super::describe::{self, ASK, ASK_COMPACTED, BUILD, GEOMETRY, Indices, Inputs, Refused, Triangles, Vertices};
use super::instances::{Instance, usable};
use super::names::{CELL_ADDRESS, Op, Ops, Top, cell};
use super::pool::{Pool, Tree, card_buffer};
use crate::host::Host;
use crate::obj::once;
use crate::rec::slab::{Block, SLAB};
use crate::rec::{AllocState, ListState, skips};

/// Decoded geometry and scratch memory of one batch at most.
pub(super) const WORK: u64 = 128 << 20;
/// Between two decoded things (any card takes the address of a vertex or index buffer there).
const APART: u64 = 256;
/// What the title is told a compacted tree takes. It gives a copy that much of its memory, which nothing is written to;
/// all it needs is a size that is not 0 and less than the tree's was.
const COMPACTED: u64 = 256;

type Geometry = vk::AccelerationStructureGeometryKHR<'static>;
type Range = vk::AccelerationStructureBuildRangeInfoKHR;
type Kind = vk::AccelerationStructureTypeKHR;

pub struct Builder {
    host: &'static Host,
    fns: ash::khr::acceleration_structure::Device,
    pool: Pool,
    decoder: Option<Decoder>,
    /// The work memory's address, for lists of the graphics queue and of the compute queue (made when it is first needed).
    work: [OnceLock<Option<u64>>; 2],
    scratch_align: u64,
    formats: Vec<vk::Format>,
}

/// The process's builder; `None` on a card without ray queries (said once).
pub fn builder() -> Option<&'static Builder> {
    static BUILDER: OnceLock<Option<Builder>> = OnceLock::new();
    BUILDER.get_or_init(|| Builder::new(crate::host::vk()?)).as_ref()
}

/// A tree to build in a batch.
struct Job {
    tree: Arc<Tree>,
    kind: Kind,
    flags: vk::BuildAccelerationStructureFlagsKHR,
    geometries: Vec<Geometry>,
    ranges: Vec<Range>,
    scratch: u64,
}

/// Eight bytes to copy: from a list's memory to a cell.
type Show = ((vk::Buffer, u64), (vk::Buffer, u64));

#[derive(Default)]
struct Batch {
    jobs: Vec<Job>,
    decodes: Vec<Decode>,
    shows: Vec<Show>,
    /// Words of memory the title reads, or of cells, and what they get.
    writes: Vec<((vk::Buffer, u64), u64)>,
    used: u64,
    /// The queue of the card its list goes to.
    card: usize,
}

impl Batch {
    /// `len` bytes of the work memory at `align`, from its start.
    fn take(&mut self, len: u64, align: u64) -> Option<u64> {
        let at = self.used.next_multiple_of(align);
        self.used = at.checked_add(len).filter(|&end| end <= WORK)?;
        Some(at)
    }
}

/// The title's list, as a build sees it.
struct List<'a> {
    s: &'a mut ListState,
    alloc: &'a AllocState,
    ops: &'a mut Ops,
}

impl List<'_> {
    /// `len` bytes the CPU writes and the card reads, until the allocator's reset.
    fn memory(&self, host: &Host, len: u64) -> Option<Block> {
        if len <= SLAB as u64 {
            // SAFETY: the thread recording on the allocator; the reference ends with the call.
            return unsafe { self.alloc.slabs() }.alloc(&host.dev, len as usize, 16);
        }
        let own = HostBuffer::new(&host.dev, len, vk::BufferUsageFlags::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR, true)
            .map_err(|e| once!(error, error = %e, "lgx trees: no memory for a large top level's instances"))
            .ok()?;
        let block = Block { cpu: std::ptr::NonNull::new(own.ptr)?, gpu: own.addr, buffer: own.buffer, offset: 0 };
        self.alloc.hold(Box::new(own));
        Some(block)
    }
}

fn address(device_address: u64) -> vk::DeviceOrHostAddressConstKHR {
    vk::DeviceOrHostAddressConstKHR { device_address }
}

/// Everything recorded before is done, and its writes are seen, before anything recorded after.
fn wait(host: &Host, cb: vk::CommandBuffer) {
    use {vk::AccessFlags2 as A, vk::PipelineStageFlags2 as S};
    barrier(&host.dev.raw, cb, S::ALL_COMMANDS, A::MEMORY_WRITE, S::ALL_COMMANDS, A::MEMORY_READ | A::MEMORY_WRITE);
}

/// Whether the card can read `[at, at + len)` of the title's memory.
fn there(at: u64, len: u64) -> bool {
    let title = crate::mem::title();
    len == 0
        || at != 0 && {
            title.back_buffer(at, len);
            title.card_holds(at, len)
        }
}

/// The packed triangles at `t.index_at`, to be decoded.
fn packed(t: &Triangles, swap: bool) -> Result<Decode, Refused> {
    let mut header = [[0; decode::HEADER]];
    if !super::read(t.index_at, &mut header) {
        return Err(Refused::Missing);
    }
    let mut records = vec![[0; decode::RECORD]; decode::blocks(header[0]) as usize];
    if !super::read(t.index_at + 4 * decode::HEADER as u64, &mut records) {
        return Err(Refused::Missing);
    }
    let bytes = decode::packed_bytes(header[0], records.into_iter()).ok_or(Refused::Missing)?;
    if !there(t.index_at, bytes) {
        return Err(Refused::Missing);
    }
    Decode::triangles(t.index_at, t.count, swap, bytes).ok_or(Refused::TooLarge)
}

impl Builder {
    fn new(host: &'static Host) -> Option<Builder> {
        if !host.caps.ray_query {
            tracing::warn!("lgx trees: the card has no ray queries; rays hit nothing");
            return None;
        }
        let dev = &host.dev;
        let fns = ash::khr::acceleration_structure::Device::new(&dev.instance, &dev.raw);
        let mut limits = vk::PhysicalDeviceAccelerationStructurePropertiesKHR::default();
        let mut all = vk::PhysicalDeviceProperties2::default().push_next(&mut limits);
        // SAFETY: plain queries of a live device.
        let formats: Vec<vk::Format> = unsafe {
            dev.instance.get_physical_device_properties2(dev.pd, &mut all);
            let takes = |f: &vk::Format| dev.instance.get_physical_device_format_properties(dev.pd, *f).buffer_features.contains(vk::FormatFeatureFlags::ACCELERATION_STRUCTURE_VERTEX_BUFFER_KHR);
            describe::vertex_formats().filter(takes).collect()
        };
        let scratch_align = u64::from(limits.min_acceleration_structure_scratch_offset_alignment).max(APART);
        tracing::info!(?formats, scratch_align, "lgx trees: on; the title's trees are built in memory of ours");
        let builder = Builder { host, pool: Pool::new(dev, fns.clone()), fns, decoder: Decoder::new(dev), work: Default::default(), scratch_align, formats };
        builder.work(0)?;
        Some(builder)
    }

    /// The work memory of lists that go to queue `card` of the card.
    fn work(&self, card: usize) -> Option<u64> {
        let usage = vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR;
        *self.work[card].get_or_init(|| {
            let made = card_buffer(&self.host.dev, WORK, usage).map_err(|e| tracing::error!(card, error = %e, "lgx trees: no work memory; rays hit nothing"));
            made.ok().map(|b| self.host.dev.buffer_address(b))
        })
    }

    /// Geometry `t` as the card takes it. What has to be decoded first joins `batch`.
    fn geometry(&self, list: &List, batch: &mut Batch, t: &Triangles) -> Result<Geometry, Refused> {
        let work = self.work(batch.card).ok_or(Refused::Memory)?;
        let mut decoded = |d: Decode| {
            if self.decoder.is_none() {
                return Err(Refused::NoDecoder);
            }
            let to = work + batch.take(d.bytes(), APART).ok_or(Refused::TooLarge)?;
            batch.decodes.push(d.into(to));
            Ok(to)
        };
        let (vertices, bytes) = t.vertex_range();
        let (format, vertex_at, stride) = match t.vertices {
            _ if t.count == 0 => (vk::Format::R32G32B32_SFLOAT, work, 12),
            _ if !there(vertices, bytes) => return Err(Refused::Missing),
            Vertices::Plain(f) if self.formats.contains(&f) => (f, t.vertex_at, t.stride),
            Vertices::Plain(_) => return Err(Refused::VertexFormat),
            Vertices::Quantised => {
                let d = Decode::positions(vertices, t.vertex_count, t.stride, bytes).ok_or(Refused::TooLarge)?;
                (vk::Format::R32G32B32_SFLOAT, decoded(d)?, 12)
            }
        };
        let (index_type, index_at) = match t.indices {
            _ if t.count == 0 => (vk::IndexType::NONE_KHR, 0),
            Indices::None => (vk::IndexType::NONE_KHR, 0),
            Indices::Plain(ty) if there(t.index_at, t.index_bytes()) => (ty, t.index_at),
            Indices::Plain(_) => return Err(Refused::Missing),
            Indices::Packed { swap } => (vk::IndexType::UINT16, decoded(packed(t, swap)?)?),
        };
        let triangles = vk::AccelerationStructureGeometryTrianglesDataKHR::default()
            .vertex_format(format)
            .vertex_data(address(vertex_at))
            .vertex_stride(stride.into())
            .max_vertex(t.vertex_count.saturating_sub(1))
            .index_type(index_type)
            .index_data(address(index_at))
            .transform_data(address(self.transform(list, t.transform)?));
        Ok(Geometry::default()
            .geometry_type(vk::GeometryTypeKHR::TRIANGLES)
            .geometry(vk::AccelerationStructureGeometryDataKHR { triangles })
            .flags(t.flags))
    }

    /// The matrix at `at` in memory of the list's (the title may have written another there by the time the card reads
    /// it), or 0 for none.
    fn transform(&self, list: &List, at: u64) -> Result<u64, Refused> {
        let mut m = [[0; 12]];
        if at == 0 {
            return Ok(0);
        }
        if !super::read(at, &mut m) || !usable(&m[0].map(f32::from_bits)) {
            skips::count("geometry", "a transform that is none");
            return Ok(0);
        }
        let to = list.memory(self.host, 48).ok_or(Refused::Memory)?;
        // SAFETY: 48 new bytes; the list is not submitted yet.
        unsafe { to.write(&m[0]) };
        Ok(to.gpu)
    }

    /// The tree of `geometries`, and its scratch memory, as a job of `batch`.
    fn job(&'static self, batch: &mut Batch, kind: Kind, flags: u32, geometries: Vec<Geometry>, counts: &[u32]) -> Result<Arc<Tree>, Refused> {
        let mut flags = describe::build_flags(flags);
        // (Most of the title's programs ask a hit for its triangle's corners.)
        if self.host.dev.caps.position_fetch && kind == Kind::BOTTOM_LEVEL {
            flags |= vk::BuildAccelerationStructureFlagsKHR::ALLOW_DATA_ACCESS;
        }
        let info = vk::AccelerationStructureBuildGeometryInfoKHR::default().ty(kind).flags(flags).geometries(&geometries);
        let mut sizes = vk::AccelerationStructureBuildSizesInfoKHR::default();
        // SAFETY: descriptions that live through the call; it reads no memory they name.
        unsafe { self.fns.get_acceleration_structure_build_sizes(vk::AccelerationStructureBuildTypeKHR::DEVICE, &info, counts, &mut sizes) };
        let scratch = self.work(batch.card).ok_or(Refused::Memory)? + batch.take(sizes.build_scratch_size, self.scratch_align).ok_or(Refused::TooLarge)?;
        let tree = self.pool.tree(kind, sizes.acceleration_structure_size).ok_or(Refused::Memory)?;
        let ranges = counts.iter().map(|&n| Range::default().primitive_count(n)).collect();
        batch.jobs.push(Job { tree: tree.clone(), kind, flags, geometries, ranges, scratch });
        Ok(tree)
    }

    /// The bottom level of `i`; `None` for one without a triangle.
    fn bottom(&'static self, list: &List, batch: &mut Batch, i: &Inputs) -> Result<Option<Arc<Tree>>, Refused> {
        let mut words = vec![[0; GEOMETRY]; i.count as usize];
        if !super::read(i.from, &mut words) {
            return Err(Refused::Unreadable);
        }
        let all = words.iter().map(describe::triangles).collect::<Result<Vec<_>, _>>()?;
        if all.iter().all(|t| t.count == 0) {
            return Ok(None);
        }
        // (One without triangles stays in its place: programs count geometries.)
        let geometries = all.iter().map(|t| self.geometry(list, batch, t)).collect::<Result<Vec<_>, _>>()?;
        let counts: Vec<u32> = all.iter().map(|t| t.count).collect();
        self.job(batch, Kind::BOTTOM_LEVEL, i.flags, geometries, &counts).map(Some)
    }

    /// The top level of `i` the title builds at `at`. Its instances are written when the list is executed.
    fn top(&'static self, list: &mut List, batch: &mut Batch, at: u64, i: &Inputs) -> Result<Arc<Tree>, Refused> {
        let cell = self.cell(at).ok_or(Refused::Memory)?;
        let instances = u64::from(i.count) * size_of::<Instance>() as u64;
        let memory = list.memory(self.host, instances + 8).ok_or(Refused::Memory)?;
        let data = vk::AccelerationStructureGeometryInstancesDataKHR::default().data(address(memory.gpu));
        let geometry = Geometry::default().geometry_type(vk::GeometryTypeKHR::INSTANCES).geometry(vk::AccelerationStructureGeometryDataKHR { instances: data });
        let tree = self.job(batch, Kind::TOP_LEVEL, i.flags, vec![geometry], &[i.count])?;
        batch.shows.push(((memory.buffer, memory.offset + instances), cell));
        list.ops.push(Op::Top(Top { at, tree: tree.clone(), from: i.from, count: i.count, to: memory.cpu.as_ptr().cast() }));
        Ok(tree)
    }

    /// The word of the cell of the top level at `at` that holds the tree's address.
    fn cell(&self, at: u64) -> Option<(vk::Buffer, u64)> {
        let (buffer, offset, _) = self.host.memory.buffer_at(cell(at)? + CELL_ADDRESS)?;
        Some((buffer, offset))
    }

    /// The sizes a build asks for: what they are of is built by us, so they are the same always.
    fn answer(&self, batch: &mut Batch, w: &[u32; BUILD]) {
        let (count, from) = describe::asks(w);
        let mut asks = vec![[0; ASK]; count.min(16) as usize];
        if !super::read(from, &mut asks) {
            return skips::count("tree", "sizes asked for in a list that cannot be read");
        }
        for ask in asks {
            let at = u64::from(ask[0]) | u64::from(ask[1]) << 32;
            let to = self.host.memory.buffer_at(at).filter(|&(_, _, left)| left >= 8 && at % 4 == 0 && there(at, 8));
            match to {
                Some((buffer, offset, _)) if ask[2] == ASK_COMPACTED => batch.writes.push(((buffer, offset), COMPACTED)),
                _ => skips::count("tree", "a size of another kind, or for a place the card does not see"),
            }
        }
    }

    /// The builds `all` of one call of the title's, recorded into `list`.
    fn record(&'static self, list: &mut List, all: &[[u32; BUILD]]) {
        let card = crate::sub::card_of(self.host, list.s.kind);
        let (mut batch, mut held) = (Batch { card, ..Batch::default() }, Vec::new());
        for w in all {
            let (at, inputs) = describe::inputs(w);
            if !super::valid(at) {
                skips::count("tree", "a build outside aligned title memory");
                continue;
            }
            // Bottom levels and the top levels that name them are apart.
            let kind = if w[2] == 0 { Kind::TOP_LEVEL } else { Kind::BOTTOM_LEVEL };
            if batch.jobs.last().is_some_and(|j| j.kind != kind) {
                self.send(list.s, &mut batch);
            }
            let mut made = inputs.and_then(|i| self.one(list, &mut batch, at, &i));
            if made == Err(Refused::TooLarge) && !batch.jobs.is_empty() {
                // (Perhaps only for what is in the batch already.)
                self.send(list.s, &mut batch);
                made = inputs.and_then(|i| self.one(list, &mut batch, at, &i));
            }
            if let Err(why) = made {
                skips::count("tree", why.text());
            }
            match made {
                Ok(Some(())) => held.extend(batch.jobs.last().map(|j| j.tree.clone())),
                // A transient allocation failure leaves the last published top alive.
                Err(Refused::Memory) if kind == Kind::TOP_LEVEL => {}
                // Nothing stands there now, whatever did.
                _ if kind == Kind::BOTTOM_LEVEL => list.ops.push(Op::Forget { at }),
                _ => batch.writes.extend(self.cell(at).map(|c| (c, 0))),
            }
            self.answer(&mut batch, w);
        }
        self.send(list.s, &mut batch);
        list.alloc.hold(Box::new(held));
    }

    /// One tree at `at`, as the last job of `batch`; `None` for one with nothing in it. A refusal leaves the batch as it
    /// was but for memory.
    fn one(&'static self, list: &mut List, batch: &mut Batch, at: u64, i: &Inputs) -> Result<Option<()>, Refused> {
        if i.count == 0 {
            return Ok(None);
        }
        let (decodes, used) = (batch.decodes.len(), batch.used);
        let made = if i.top {
            self.top(list, batch, at, i).map(|_| Some(()))
        } else {
            self.bottom(list, batch, i).map(|tree| {
                let tree = tree?;
                list.ops.push(Op::Name { at, tree });
                Some(())
            })
        };
        if made.is_err() {
            batch.decodes.truncate(decodes);
            batch.used = used;
        }
        made
    }

    /// Records `batch` and empties it.
    fn send(&self, s: &mut ListState, batch: &mut Batch) {
        let b = std::mem::replace(batch, Batch { card: batch.card, ..Batch::default() });
        if b.jobs.is_empty() && b.writes.is_empty() {
            return;
        }
        let Some(cb) = s.outside() else { return };
        s.capped.close();
        let d = &self.host.dev.raw;
        wait(self.host, cb);
        if let Some(decoder) = self.decoder.as_ref().filter(|_| !b.decodes.is_empty()) {
            decoder.record(d, cb, &b.decodes);
            wait(self.host, cb);
            // The list's compute pipeline and user data are gone, and with its push constants the heaps' bindings.
            s.c.resend();
            s.heaps_set = false;
        }
        let infos: Vec<_> = b.jobs.iter().map(|j| {
            vk::AccelerationStructureBuildGeometryInfoKHR::default()
                .ty(j.kind)
                .flags(j.flags)
                .mode(vk::BuildAccelerationStructureModeKHR::BUILD)
                .dst_acceleration_structure(j.tree.handle)
                .geometries(&j.geometries)
                .scratch_data(vk::DeviceOrHostAddressKHR { device_address: j.scratch })
        }).collect();
        let ranges: Vec<&[Range]> = b.jobs.iter().map(|j| &j.ranges[..]).collect();
        // SAFETY: a recording command buffer outside a pass; everything named is alive until the list's allocator is
        // reset (`hold`), or for good; no two jobs share a tree or work memory.
        unsafe {
            if !infos.is_empty() {
                self.fns.cmd_build_acceleration_structures(cb, &infos, &ranges);
            }
            for &((from, at), (to, offset)) in &b.shows {
                d.cmd_copy_buffer(cb, from, to, &[vk::BufferCopy { src_offset: at, dst_offset: offset, size: 8 }]);
            }
            for &((to, offset), value) in &b.writes {
                d.cmd_update_buffer(cb, to, offset, &value.to_le_bytes());
            }
        }
        wait(self.host, cb);
        s.work = true;
        s.stats.host_barriers += 2 + u64::from(!b.decodes.is_empty());
        s.stats.host_calls += 3 + (2 * b.decodes.len() + b.shows.len() + b.writes.len()) as u64;
    }
}

/// The builds `all`, recorded into the title's list `this` (ours, recording).
pub fn builds(this: crate::obj::This, all: &[[u32; BUILD]]) {
    let Some(b) = builder() else { return };
    let mut list = List { s: crate::obj::list::state(this), alloc: crate::obj::list::allocator_of(this), ops: crate::obj::list::trees_of(this) };
    if list.s.recording().is_none() {
        return skips::count("tree", "a build into a list that records nothing");
    }
    super::BUILT.fetch_add(all.len() as u64, std::sync::atomic::Ordering::Relaxed);
    b.record(&mut list, all);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_memory_is_handed_out_apart_and_ends() {
        let mut b = Batch::default();
        assert_eq!((b.take(12, 256), b.take(12, 256), b.take(1, 4096)), (Some(0), Some(256), Some(4096)));
        assert_eq!(b.take(WORK, 256), None);
        assert_eq!(b.take(u64::MAX, 1), None);
        assert_eq!(b.take(1, 1), Some(4097), "a refusal takes nothing");
    }
}
