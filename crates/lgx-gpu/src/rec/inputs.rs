//! What a compute program reads, kept as it runs (`LGX_INPUTS=<first digits of its shader index name>`), for one that
//! hangs the card: ahead of each of its dispatches the card copies the textures and buffers its tables name to host
//! memory. When the card stands ([`super::trail`]) the last such copy that was made goes to a directory:
//! - `work.txt`, `memory.txt`, `memory.bin` as [`super::freeze`] writes them, with this dispatch and what it reads alone;
//! - `images.txt`: a line a texture, `key:value,..` in hex ([`super::freeze::parse`]); `images.bin`: their texels.
//!
//! `an_input_again` (tests) makes the same textures and buffers and runs the program on them, outside the title.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use ash::vk;
use lgx_vk::device::HostBuffer;

use super::ListState;
use super::freeze::{put, put32};
use crate::host::Host;
use crate::pso::table::Made;
use crate::tex::image::{CardImage, ViewKey};

pub const INPUTS: &str = "LGX_INPUTS";
/// Copies kept at once: more than the frames the card is behind.
const KEPT: usize = 4;
/// A longer buffer is read when the card stands, from the title's memory.
const LONGEST: u64 = 128 << 20;
/// Bytes of each table read.
const TABLE: usize = 0x2000;

struct Copy {
    /// Host memory for the copies; its last bytes: the groups (12), and the number of the copy, written behind all.
    host: HostBuffer,
    n: u32,
    images: Vec<String>,
    /// (address, bytes, offset; none: too long).
    buffers: Vec<(u64, u64, Option<u64>)>,
    tables: Vec<(u64, Vec<u8>)>,
    line: String,
    heaps: [usize; 2],
    lost: Vec<String>,
}

#[derive(Default)]
struct All {
    copies: Vec<Copy>,
    n: u32,
}

static ALL: Mutex<Option<All>> = Mutex::new(None);

fn asked() -> Option<&'static str> {
    static NAME: OnceLock<Option<String>> = OnceLock::new();
    NAME.get_or_init(|| std::env::var(INPUTS).ok().map(|n| n.trim().to_ascii_lowercase()).filter(|n| !n.is_empty())).as_deref()
}

/// Bytes of the texels of all mips and slices of `img`, and the copies that take them, from offset `at` on.
fn regions(img: &CardImage, mut at: u64) -> Option<(u64, Vec<vk::BufferImageCopy>)> {
    use vk::Format as F;
    // (Bytes of a block of `side` texels squared.)
    let (bytes, side, aspect) = match img.format {
        F::BC1_RGB_UNORM_BLOCK | F::BC1_RGB_SRGB_BLOCK | F::BC1_RGBA_UNORM_BLOCK | F::BC1_RGBA_SRGB_BLOCK | F::BC4_UNORM_BLOCK | F::BC4_SNORM_BLOCK => (8, 4, vk::ImageAspectFlags::COLOR),
        f if (F::BC1_RGB_UNORM_BLOCK..=F::BC7_SRGB_BLOCK).contains(&f) => (16, 4, vk::ImageAspectFlags::COLOR),
        f => crate::tex::look::texel(f).map(|(bytes, aspect)| (bytes, 1, aspect))?,
    };
    let mut all = Vec::new();
    for mip in 0..img.mips {
        let e = vk::Extent3D { width: (img.extent.width >> mip).max(1), height: (img.extent.height >> mip).max(1), depth: (img.extent.depth >> mip).max(1) };
        at = at.next_multiple_of(16);
        let layers = vk::ImageSubresourceLayers { aspect_mask: aspect, mip_level: mip, base_array_layer: 0, layer_count: img.layers };
        all.push(vk::BufferImageCopy { buffer_offset: at, image_subresource: layers, image_extent: e, ..Default::default() });
        at += u64::from(e.width.div_ceil(side)) * u64::from(e.height.div_ceil(side)) * u64::from(e.depth) * u64::from(img.layers) * bytes;
    }
    Some((at, all))
}

/// Before `made` is bound for a dispatch into `cb`, outside a pass: copies what it reads.
pub(super) fn before(cb: vk::CommandBuffer, host: &Host, s: &ListState, made: &Made, user: &[u32]) {
    let Some(name) = asked() else { return };
    if !crate::pso::admit::name_of(&made.names[0]).is_some_and(|n| n.starts_with(name)) {
        return;
    }
    let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    let all = all.get_or_insert_default();
    all.n += 1;
    let mut lost = Vec::new();
    let word = |d: u8| user.get(usize::from(d)).copied().map(u64::from);
    let mut end = 0u64;
    let mut from_images: Vec<(std::sync::Arc<CardImage>, Vec<vk::BufferImageCopy>)> = Vec::new();
    let mut images = Vec::new();
    for &(dword, offset, storage) in &made.images {
        let Some(at) = word(dword).map(|t| t + 4 * u64::from(offset)) else { continue };
        let Some(w) = crate::mem::peek::<8>(at) else {
            lost.push(format!("{at:x}: no table"));
            continue;
        };
        let Some((img, k, stored)) = crate::tex::image::naming(&w) else {
            lost.push(format!("{at:x} (storage {storage}): no image of ours has the words {w:08x?}"));
            continue;
        };
        let known = from_images.iter().position(|(i, _)| std::sync::Arc::ptr_eq(i, &img));
        let place = match known {
            Some(p) => p,
            None => {
                let Some((to, r)) = regions(&img, end) else {
                    lost.push(format!("{at:x}: format {:?} is not copied", img.format));
                    continue;
                };
                end = to;
                from_images.push((img.clone(), r));
                from_images.len() - 1
            }
        };
        images.push(line_of(at, &w, &img, k, stored, place, &from_images[place].1));
    }
    let mut buffers = Vec::new();
    for &(dword, offset) in &made.buffers {
        let Some(w) = word(dword).and_then(|t| crate::mem::peek::<4>(t + 4 * u64::from(offset))) else { continue };
        let Some((at, len)) = super::tables::covers(&w) else { continue };
        if buffers.iter().any(|b: &(u64, u64, Option<u64>)| b.0 == at && b.1 >= len) {
            continue;
        }
        let to = (len <= LONGEST).then(|| end.next_multiple_of(16));
        end = to.map_or(end, |to| to + len.next_multiple_of(4));
        buffers.push((at, len, to));
    }
    let need = end.next_multiple_of(16) + 16;
    let slot = all.n as usize % KEPT;
    // (One more than is there, in the order of the slots. Where a longer one is needed the old one may still be copied to:
    // it is kept for the run.)
    while all.copies.len() <= slot || all.copies[slot].host.len < need {
        let Ok(b) = HostBuffer::cached(&host.dev, need + (32 << 20), vk::BufferUsageFlags::TRANSFER_DST) else { return };
        // SAFETY: fresh host memory of that length.
        unsafe { std::ptr::write_bytes(b.ptr, 0, b.len as usize) };
        let c = Copy { host: b, n: 0, images: vec![], buffers: vec![], tables: vec![], line: String::new(), heaps: [0; 2], lost: vec![] };
        if all.copies.len() <= slot { all.copies.push(c) } else { std::mem::forget(std::mem::replace(&mut all.copies[slot], c)) }
    }
    let n = all.n;
    let c = &mut all.copies[slot];
    c.tables = user.iter().filter(|&&w| w >= 0x8000_0000).filter_map(|&w| table(u64::from(w)).map(|t| (u64::from(w), t))).collect();
    let mut l = String::new();
    put(&mut l, "compute", super::freeze::hash_words(&made.names[0]));
    let mut words = s.c.user;
    words[..user.len()].copy_from_slice(user);
    put32(&mut l, "user", &words);
    put(&mut l, "spill", [u64::from(s.c.spill.words), u64::from(s.c.spill.all), u64::from(s.c.spill.heaps)]);
    (c.n, c.images, c.line, c.heaps) = (n, images, l, s.heaps);
    let d = &host.dev.raw;
    let everything = (vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE);
    lgx_vk::submit::barrier(d, cb, everything.0, everything.1, everything.0, everything.1);
    // SAFETY: a recording command buffer outside a pass; the images are in GENERAL and named by the dispatch that
    // follows, as are the buffers; the host memory stays for the run.
    unsafe {
        for (img, r) in &from_images {
            d.cmd_copy_image_to_buffer(cb, img.image, vk::ImageLayout::GENERAL, c.host.buffer, r);
        }
        for (at, len, to) in &mut buffers {
            let Some(start) = *to else { continue };
            let mut done = 0;
            while done < *len {
                let Some((b, offset, room)) = host.memory.buffer_at(*at + done) else {
                    lost.push(format!("buffer {at:x}+{len:x}: not in a buffer of the card's at {done:x}"));
                    *to = None;
                    break;
                };
                let part = room.min(*len - done);
                d.cmd_copy_buffer(cb, b, c.host.buffer, &[vk::BufferCopy { src_offset: offset, dst_offset: start + done, size: part }]);
                done += part;
            }
        }
    }
    (c.buffers, c.lost) = (buffers, lost);
    lgx_vk::submit::barrier(d, cb, everything.0, everything.1, everything.0, everything.1);
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        tracing::warn!(images = c.images.len(), of = made.images.len(), buffers = c.buffers.len(), mib = need >> 20, "lgx inputs: what this program reads is kept");
        c.lost.iter().for_each(|l| tracing::warn!("lgx inputs: not kept: {l}"));
    });
}

/// The groups of the dispatch, from the record (`args`, `at`) it is given, and the end of its copy: right ahead of it.
pub(super) fn groups(cb: vk::CommandBuffer, host: &Host, made: &Made, args: vk::Buffer, at: u64) {
    if !asked().is_some_and(|name| crate::pso::admit::name_of(&made.names[0]).is_some_and(|n| n.starts_with(name))) {
        return;
    }
    let all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    let Some(all) = all.as_ref() else { return };
    let Some(c) = all.copies.iter().find(|c| c.n == all.n) else { return };
    let d = &host.dev.raw;
    let everything = (vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE);
    lgx_vk::submit::barrier(d, cb, everything.0, everything.1, everything.0, everything.1);
    let end = c.host.len & !15;
    // SAFETY: a recording command buffer outside a pass; a live record of 12 bytes; the last bytes of the host memory.
    unsafe {
        d.cmd_copy_buffer(cb, args, c.host.buffer, &[vk::BufferCopy { src_offset: at, dst_offset: end - 16, size: 12 }]);
        lgx_vk::submit::barrier(d, cb, everything.0, everything.1, everything.0, everything.1);
        d.cmd_fill_buffer(cb, c.host.buffer, end - 4, 4, c.n);
    }
    lgx_vk::submit::barrier(d, cb, everything.0, everything.1, everything.0, everything.1);
}

fn table(at: u64) -> Option<Vec<u8>> {
    let mut b = vec![0u8; TABLE];
    super::freeze::read(at, &mut b).then_some(b)
}

fn line_of(at: u64, w: &[u32; 8], img: &CardImage, k: ViewKey, storage: bool, place: usize, r: &[vk::BufferImageCopy]) -> String {
    let mut l = String::new();
    let d = &img.desc;
    put(&mut l, "at", [at]);
    put32(&mut l, "words", w);
    put(&mut l, "image", [place as u64]);
    put32(&mut l, "desc", &[d.Dimension.0 as u32, d.Width as u32, d.Height, u32::from(d.DepthOrArraySize), u32::from(d.MipLevels), d.Format.0 as u32, d.Flags.0 as u32, d.Layout.0 as u32]);
    put32(&mut l, "made", &[img.format.as_raw() as u32, img.mips, img.layers]);
    put32(&mut l, "view", &[k.format.as_raw() as u32, k.view_type.as_raw() as u32, k.mip, k.mips, k.layer, k.layers, u32::from(k.depth_only), u32::from(k.stencil), u32::from(storage)]);
    put(&mut l, "aspect", r.first().map(|r| u64::from(r.image_subresource.aspect_mask.as_raw())));
    put(&mut l, "mips", r.iter().map(|r| r.buffer_offset));
    l
}

/// The card stands: the last copy that was made, to `dir`.
pub(super) fn said(dir: &Path) {
    if asked().is_none() {
        return;
    }
    let all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    let Some(all) = all.as_ref() else { return };
    // SAFETY: mapped host memory for the run; the last word is the card's, written behind the copies.
    let bytes = |c: &Copy| unsafe { std::slice::from_raw_parts(c.host.ptr, (c.host.len & !15) as usize) };
    let word = |b: &[u8], back: usize| u32::from_le_bytes(b[b.len() - back..][..4].try_into().expect("4 bytes"));
    let Some(c) = all.copies.iter().filter(|c| c.n != 0 && word(bytes(c), 4) == c.n).max_by_key(|c| c.n) else {
        tracing::error!(asked = all.n, "lgx inputs: no copy is whole");
        return;
    };
    let dir = dir.join("inputs");
    match write(&dir, c, bytes(c), [word(bytes(c), 16), word(bytes(c), 12), word(bytes(c), 8)]) {
        Ok(()) => tracing::error!(n = c.n, last_recorded = all.n, images = c.images.len(), lost = c.lost.len(), "lgx inputs: what the program read is kept in stall/inputs"),
        Err(e) => tracing::error!("lgx inputs: not written: {e}"),
    }
}

fn write(dir: &Path, c: &Copy, bytes: &[u8], groups: [u32; 3]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut line = c.line.clone();
    put32(&mut line, "groups", &groups);
    std::fs::write(dir.join("work.txt"), line + "name=inputs+-\n")?;
    std::fs::write(dir.join("images.txt"), c.images.iter().map(|l| format!("{l}\n")).collect::<String>() + &c.lost.iter().map(|l| format!("# {l}\n")).collect::<String>())?;
    const PAGE: u64 = 64 << 10;
    let mut parts: Vec<(u64, Vec<u8>)> = Vec::new();
    let mut index = String::new();
    for (kind, start, count) in c.heaps.iter().filter_map(|&h| crate::obj::descriptor_heap::span(h as crate::obj::This)) {
        let _ = writeln!(index, "heap {kind:x} {start:x} {count:x}");
        let mut b = vec![0u8; count as usize * if kind == 0 { 32 } else { 16 }];
        super::freeze::read(start, &mut b);
        parts.push((start, b));
    }
    if let Some(at) = super::table_blocks::FREE.first() {
        let _ = writeln!(index, "ring {at:x}");
    }
    for &(at, len, from) in &c.buffers {
        let b = match from {
            Some(o) => bytes[o as usize..(o + len) as usize].to_vec(),
            None => {
                let mut b = vec![0u8; len as usize];
                let whole = super::freeze::read(at, &mut b);
                tracing::error!(at = format_args!("{at:#x}"), len, whole, "lgx inputs: a buffer read from the title's memory now");
                b
            }
        };
        parts.push((at, b));
    }
    parts.extend(c.tables.iter().cloned());
    let mut runs: BTreeMap<u64, u64> = BTreeMap::new();
    for (at, b) in &parts {
        let (mut lo, mut hi) = (at & !(PAGE - 1), (at + b.len() as u64).next_multiple_of(PAGE));
        while let Some((&s, &e)) = runs.range(..=hi).next_back().filter(|&(_, &e)| e >= lo) {
            runs.remove(&s);
            (lo, hi) = (lo.min(s), hi.max(e));
        }
        runs.insert(lo, hi);
    }
    for (lo, hi) in runs {
        let _ = writeln!(index, "run {lo:x} {:x}", hi - lo);
    }
    let mut out = std::io::BufWriter::new(std::fs::File::create(dir.join("memory.bin"))?);
    let mut offset = 0u64;
    for (at, b) in &parts {
        out.write_all(b)?;
        let _ = writeln!(index, "data {at:x} {:x} {offset:x}", b.len());
        offset += b.len() as u64;
    }
    out.flush()?;
    std::fs::write(dir.join("memory.txt"), index)?;
    std::fs::write(dir.join("images.bin"), bytes)
}

#[cfg(test)]
mod tests;
