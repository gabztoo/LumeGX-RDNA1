//! Title barriers: title memory is buffers at title addresses and card images stay in the GENERAL layout,
//! so every title barrier call (legacy, enhanced groups, the full wait) is one global memory barrier: earlier work's
//! writes made visible to later work (synchronization2). Texture layouts carry no card state; a texture barrier marks
//! the list as more than a wait. What it waits for is everything, or the kinds of work recorded since the last one
//! ([`super::pass`]), or with `LGX_NARROW_BARRIERS` what the title names ([`super::scope`]). Legacy barriers, which the
//! title does not use, stay full.
//!
//! One layout does mean something here: a depth texture programs write is a depth image and its colour twins, and the
//! barriers that take it into and out of UNORDERED_ACCESS copy one to the other ([`crate::tex::twins`]).

use ash::vk;
use windows::Win32::Graphics::Direct3D12::{D3D12_BARRIER_GROUP, D3D12_BUFFER_BARRIER, D3D12_GLOBAL_BARRIER, D3D12_RESOURCE_BARRIER, D3D12_TEXTURE_BARRIER};

use std::sync::Arc;

use super::scope::{FULL, Images, Uses, unnamed, uses};
use super::starts::{self, Life, Start};
use super::state::ListState;
use crate::counters::{Counter, bump};
use crate::obj::This;
use crate::obj::list::state;
use crate::tex::CardImage;
use crate::tex::image::full_barrier;
use crate::tex::twins::Part;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Group {
    pub ty: u32,
    pub count: u32,
    pub barriers: *const u8,
}

/// `D3D12_GLOBAL_BARRIER`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Global {
    pub sync_before: u32,
    pub sync_after: u32,
    pub access_before: u32,
    pub access_after: u32,
}

/// `D3D12_TEXTURE_BARRIER`, the resource a title resource object.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Texture {
    pub g: Global,
    pub layout_before: u32,
    pub layout_after: u32,
    pub resource: usize,
    /// `D3D12_BARRIER_SUBRESOURCE_RANGE`: first mip (or subresource index with 0 mips), mips, first slice, slices,
    /// first plane, planes.
    pub range: [u32; 6],
    pub flags: u32,
}

/// `D3D12_BUFFER_BARRIER`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Buffer {
    pub g: Global,
    pub resource: usize,
    pub offset: u64,
    pub size: u64,
}

/// `D3D12_RESOURCE_BARRIER`: type, flags, then transition `{resource, subresource, before, after}`, aliasing
/// `{before, after}` or UAV `{resource}`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Legacy {
    pub ty: u32,
    pub flags: u32,
    pub resource: usize,
    pub a: u32,
    pub b: u32,
    pub c: u32,
    pub _pad: u32,
}

const _: () = {
    assert!(size_of::<Group>() == size_of::<D3D12_BARRIER_GROUP>());
    assert!(size_of::<Global>() == size_of::<D3D12_GLOBAL_BARRIER>());
    assert!(size_of::<Texture>() == size_of::<D3D12_TEXTURE_BARRIER>());
    assert!(size_of::<Buffer>() == size_of::<D3D12_BUFFER_BARRIER>());
    assert!(size_of::<Legacy>() == size_of::<D3D12_RESOURCE_BARRIER>());
};

const GROUP_GLOBAL: u32 = 0;
const GROUP_TEXTURE: u32 = 1;
const GROUP_BUFFER: u32 = 2;
const LEGACY_TRANSITION: u32 = 0;

/// `D3D12_TEXTURE_BARRIER_FLAG_DISCARD`.
pub(super) const DISCARD: u32 = 1;
/// `D3D12_BARRIER_LAYOUT_UNDEFINED`: no contents are held.
pub(super) const LAYOUT_UNDEFINED: u32 = u32::MAX;
/// `D3D12_RESOURCE_STATE_UNORDERED_ACCESS`.
const STATE_UNORDERED: u32 = 0x8;

/// UNORDERED_ACCESS, and the same of the direct and the compute queue.
pub(super) fn unordered(layout: u32) -> bool {
    matches!(layout, 3 | 20 | 26)
}

/// A depth texture's part to copy: into its twins (true), or from them.
type Twinned = (Arc<CardImage>, Part, bool);

/// What a layout change of `resource` asks of its twins: `before` and `after`, whether each is unordered access.
fn twinned(resource: usize, before: bool, after: bool, part: impl FnOnce(&CardImage) -> Part) -> Option<Twinned> {
    if before == after {
        return None;
    }
    let img = crate::obj::resource::image(resource as This).filter(|i| i.twins.is_some())?;
    let part = part(&img);
    Some((img, part, after))
}

/// Whether nothing used what the barrier is about before it: `D3D12_BARRIER_SYNC_NONE`, or
/// `D3D12_BARRIER_ACCESS_NO_ACCESS`.
fn begins(b: &Global) -> bool {
    b.sync_before == 0 || b.access_before == 0x8000_0000
}

/// What the barriers of `groups` wait for, and what they hold back.
fn asked(groups: &[Group]) -> (Uses, Uses) {
    let mut all = (0, 0);
    for g in groups.iter().filter(|g| g.count > 0) {
        let each = match g.ty {
            GROUP_GLOBAL => size_of::<Global>(),
            GROUP_TEXTURE => size_of::<Texture>(),
            GROUP_BUFFER => size_of::<Buffer>(),
            _ => return (FULL, FULL),
        };
        if g.barriers.is_null() {
            return (FULL, FULL);
        }
        for i in 0..g.count as usize {
            // SAFETY: a group holds `count` barriers of its type; each begins with its syncs and accesses.
            let b = unsafe { &*g.barriers.add(i * each).cast::<Global>() };
            // Memory with no contents may have been another resource's: whatever used that is waited for.
            let taken = g.ty == GROUP_TEXTURE && {
                // SAFETY: as above, a texture barrier.
                let t = unsafe { &*g.barriers.add(i * each).cast::<Texture>() };
                t.flags & DISCARD != 0 || t.layout_before == LAYOUT_UNDEFINED
            };
            // So may a buffer's of the title's render-target pool, which begins behind no access.
            let taken = taken || g.ty == GROUP_BUFFER && begins(b) && crate::mem::buffers_share();
            all.0 |= if taken { FULL } else { uses(b.sync_before, b.access_before) };
            all.1 |= uses(b.sync_after, b.access_after);
        }
    }
    if all.0 == 0 {
        return (FULL, FULL);
    }
    if crate::host::vk().is_some_and(super::stream::on) {
        all = (super::scope::meshes_in_compute(all.0), super::scope::meshes_in_compute(all.1));
    }
    all
}

/// The images the barriers of `groups` are about.
fn images_of(groups: &[Group]) -> Images {
    let mut all = Images::default();
    for g in groups.iter().filter(|g| g.count > 0) {
        if g.barriers.is_null() {
            return Images::any();
        }
        match g.ty {
            // SAFETY: a group holds `count` barriers of its type.
            GROUP_GLOBAL => for b in unsafe { std::slice::from_raw_parts(g.barriers.cast::<Global>(), g.count as usize) } {
                all.others |= unnamed((b.sync_before, b.access_before));
            },
            // SAFETY: as above.
            GROUP_TEXTURE => for t in unsafe { std::slice::from_raw_parts(g.barriers.cast::<Texture>(), g.count as usize) } {
                // (Tests of the order have no resources: the image and its planes stand in the range.)
                #[cfg(test)]
                if super::pass::tests::stub().is_some() && t.range[0] != 0 {
                    all.name(vk::Handle::from_raw(u64::from(t.range[0])), vk::ImageAspectFlags::from_raw(t.range[1]));
                    continue;
                }
                // (Also where only reads are before it: programs of another stage are to see what was written earlier.)
                match crate::obj::resource::image(t.resource as This) {
                    Some(img) => super::named::each(&img, |image, planes| all.name(image, planes)),
                    None => return Images::any(),
                }
            },
            GROUP_BUFFER => {}
            _ => return Images::any(),
        }
    }
    if crate::host::vk().is_some_and(super::stream::on) {
        all.others = super::scope::meshes_in_compute(all.others);
    }
    all
}

/// The images the layer's own work at a barrier writes or reads, each once. `None`: one of them is not whole in its layout.
fn own_images(twins: &[Twinned], discards: &[(Arc<CardImage>, Part)], begun: &[Start]) -> Option<Vec<(vk::Image, vk::ImageAspectFlags)>> {
    let mut all = starts::whole(begun)?;
    for img in twins.iter().map(|t| &t.0).chain(discards.iter().map(|d| &d.0)) {
        super::named::each(img, |image, planes| all.push((image, planes)));
    }
    all.sort_unstable();
    all.dedup();
    Some(all)
}

/// The one barrier of a title barrier call: a full one, or one of what it asks for.
#[allow(clippy::too_many_arguments)]
fn record(s: &mut ListState, texture: bool, asked: (Uses, Uses), images: Images, twins: &[Twinned], discards: &[(Arc<CardImage>, Part)], reads: &[super::home::Read], begun: &[Start]) {
    s.stats.calls += 1;
    s.stats.barriers += 1;
    s.texture_barriers |= texture;
    s.close_records();
    // (First: what the list records on its way out of a pass is behind the barrier too.)
    let cb = s.outside_for(0);
    // Work of the layer's own here, which goes behind a full barrier.
    let work = !twins.is_empty() || !discards.is_empty() || !reads.is_empty() || !begun.is_empty();
    if s.drawing.narrow && !work {
        s.barrier_later(asked.0, asked.1, images);
        return;
    }
    let source = s.barrier_source();
    let (Some(cb), Some(d)) = (cb, super::pass::card()) else { return };
    let all = (vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_WRITE);
    // (Memory that changes hands may have been used by any list before.)
    let source = if begun.is_empty() { source } else { Some(all) };
    let Some((stages, writes)) = source.or(work.then_some(all)) else {
        return;
    };
    lgx_vk::submit::barrier(
        d,
        cb,
        stages,
        writes,
        vk::PipelineStageFlags2::ALL_COMMANDS,
        vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE,
    );
    s.stats.host_barriers += 1;
    s.stats.host_calls += 1;
    bump(Counter::HostCalls);
    if !reads.is_empty() {
        super::home::record(d, cb, reads);
    }
    if !work {
        return;
    }
    // Behind the barrier's earlier work, ahead of its later work.
    for (i, (img, part, into)) in twins.iter().enumerate() {
        // (Draws into one image, for a plane each: the same target twice.)
        if img.kept && !into && twins[..i].iter().any(|t| Arc::ptr_eq(&t.0, img)) {
            super::pass::attachments_in_order(d, cb, &[(img.image, img.aspect())]);
        }
        if img.twins.as_ref().is_some_and(|t| t.copy(cb, img, part, *into)) {
            s.drew_outside();
        }
    }
    for (img, part) in discards {
        if img.discard(cb, part) {
            bump(Counter::Discards);
        }
    }
    starts::record(d, cb, begun);
    // The barrier above has put all earlier work in order. What is left is this work of the layer's own, all of it on
    // images it knows. (But for copies to where the CPU reads, which write title memory.)
    match own_images(twins, discards, begun).filter(|_| reads.is_empty() && super::named::level() > 0) {
        Some(images) => {
            let (before, after) = (vk::AccessFlags2::MEMORY_WRITE, vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE);
            let images: Vec<_> = images.into_iter().map(|i| super::named::image(i, before, after)).collect();
            let any = (vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::empty());
            lgx_vk::submit::barrier_on(d, cb, &[], &images, any, any);
        }
        None => full_barrier(d, cb),
    }
    // (The copies and clears are of the layer's making: the next barrier waits for them again.)
    s.all_in_order();
    s.stats.host_barriers += 1;
    s.work = true;
}

/// +0xd0 `ResourceBarrier(count, barriers)`.
pub(crate) extern "system" fn resource_barrier(this: This, count: u32, barriers: *const Legacy) {
    let s = state(this);
    if barriers.is_null() || count == 0 {
        s.stats.calls += 1;
        return;
    }
    // SAFETY: the title passes `count` barriers.
    let items = unsafe { std::slice::from_raw_parts(barriers, count as usize) };
    let texture = items.iter().any(|b| b.ty == LEGACY_TRANSITION && crate::obj::resource::buffer(b.resource as This).is_none());
    let twins: Vec<_> = items
        .iter()
        .filter(|b| b.ty == LEGACY_TRANSITION)
        .filter_map(|b| twinned(b.resource, b.b & STATE_UNORDERED != 0, b.c & STATE_UNORDERED != 0, |i| Part::of_index(i, b.a)))
        .collect();
    let reads: Vec<_> = items.iter().filter(|b| b.ty == LEGACY_TRANSITION && b.b & super::home::STATES != 0).filter_map(|b| super::home::of(b.resource as This)).collect();
    for b in items.iter().filter(|b| b.ty == LEGACY_TRANSITION) {
        super::home::note(s, b.resource as This, b.c & super::home::STATES != 0);
    }
    record(s, texture, (FULL, FULL), Images::any(), &twins, &[], &reads, &[]);
}

/// +0x490 newer (older slot 144) `Barrier(count, groups)`.
pub(crate) extern "system" fn barrier_groups(this: This, count: u32, groups: *const Group) {
    let s = state(this);
    if groups.is_null() || count == 0 {
        s.stats.calls += 1;
        return;
    }
    // SAFETY: the title passes `count` groups.
    record_groups(s, unsafe { std::slice::from_raw_parts(groups, count as usize) });
}

pub(crate) fn record_groups(s: &mut ListState, groups: &[Group]) {
    let (mut twins, mut discards, mut reads) = (Vec::new(), Vec::new(), Vec::new());
    let (mut begun, mut events) = (Vec::new(), Vec::new());
    let textures = groups.iter().filter(|g| g.ty == GROUP_TEXTURE && g.count > 0 && !g.barriers.is_null());
    for t in textures.flat_map(|g| {
        // SAFETY: a texture group holds `count` texture barriers.
        unsafe { std::slice::from_raw_parts(g.barriers.cast::<Texture>(), g.count as usize) }
    }) {
        if ![t.layout_before, t.layout_after].contains(&LAYOUT_UNDEFINED) {
            twins.extend(twinned(t.resource, unordered(t.layout_before), unordered(t.layout_after), |i| Part::of_range(i, t.range)));
        }
        if super::home::written(t.layout_before, t.g.access_before) {
            reads.extend(super::home::of(t.resource as This));
        }
        super::home::note(s, t.resource as This, t.layout_after != LAYOUT_UNDEFINED && super::home::written(t.layout_after, t.g.access_after));
        let life = starts::of(t);
        events.extend(life.as_ref().and_then(Life::event));
        match life {
            Some(Life::Starts(start)) => {
                begun.push(start);
                continue;
            }
            // (Its memory is another's from here on.)
            Some(Life::Ends(_)) => continue,
            Some(Life::GoesOn(_)) | None => {}
        }
        if t.flags & DISCARD != 0
            && let Some(img) = crate::obj::resource::image(t.resource as This)
            && img.discard_zeroes()
        {
            let part = Part::of_range(&img, t.range);
            discards.push((img, part));
        }
    }
    starts::tell(s, events);
    let asked = if s.drawing.narrow { asked(groups) } else { (FULL, FULL) };
    let images = if s.drawing.narrow && super::named::level() >= 2 { images_of(groups) } else { Images::any() };
    record(s, groups.iter().any(|g| g.ty == GROUP_TEXTURE && g.count > 0), asked, images, &twins, &discards, &reads, &begun);
}

/// Slot 130 (older 0x410, newer 0x420): wait for earlier work: one full barrier. Its arguments are not read.
pub(crate) extern "system" fn sync_full(this: This) {
    record(state(this), false, (FULL, FULL), Images::any(), &[], &[], &[], &[]);
}

#[cfg(test)]
mod tests {
    use super::super::scope::{COLOUR, COMPUTE_READ, COPY, PIXEL_READ, VERTEX_READ};
    use super::*;

    const READS: Uses = VERTEX_READ | PIXEL_READ | COMPUTE_READ;
    /// A target that is read next.
    const G: Global = Global { sync_before: 0x40, sync_after: 0x1000, access_before: 0x8, access_after: 0x80 };

    fn group<T>(ty: u32, barriers: &[T]) -> Group {
        Group { ty, count: barriers.len() as u32, barriers: barriers.as_ptr().cast() }
    }

    /// Every barrier of every group counts, and what cannot be told is full.
    #[test]
    fn a_call_asks_for_all_its_barriers() {
        let copied = Global { sync_before: 0x200, sync_after: 0x1000, access_before: 0x400, access_after: 0x80 };
        let (textures, buffers) = ([Texture { g: G, ..Default::default() }], [Buffer::default(), Buffer { g: copied, ..Default::default() }]);
        assert_eq!(asked(&[group(GROUP_GLOBAL, &[G])]), (COLOUR, READS));
        assert_eq!(asked(&[group(GROUP_TEXTURE, &textures), group(GROUP_BUFFER, &buffers[1..])]), (COLOUR | COPY, READS));
        assert_eq!(asked(&[group(GROUP_GLOBAL, &[G, copied])]), (COLOUR | COPY, READS), "the second is read at its place");
        assert_eq!(asked(&[group(GROUP_TEXTURE, &textures), group(GROUP_BUFFER, &buffers)]), (FULL, FULL), "one that names nothing");
        assert_eq!(asked(&[group(GROUP_GLOBAL, &[G]), group(3, &[G])]), (FULL, FULL), "a group of no known type");
        assert_eq!(asked(&[Group { ty: GROUP_GLOBAL, count: 1, barriers: std::ptr::null() }]), (FULL, FULL));
        assert_eq!(asked(&[]), (FULL, FULL));
    }

    /// Memory taken over from another resource waits for whatever used that one.
    #[test]
    fn memory_without_contents_waits_for_everything() {
        for t in [Texture { g: G, flags: DISCARD, ..Default::default() }, Texture { g: G, layout_before: LAYOUT_UNDEFINED, ..Default::default() }] {
            assert_eq!(asked(&[group(GROUP_TEXTURE, &[t])]), (FULL, READS));
        }
    }
}
