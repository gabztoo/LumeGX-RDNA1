//! What a frame left behind (`LGX_LOOK=<dir>`): when a file named `now` is found in the directory at a present, the
//! texels of every texture the card writes (targets, depth, storage; mip 0 of slice 0) go to `<n>.bin`, a line each in
//! `<n>.txt`, with the programs that ran or were skipped since the look before. Off, it costs one flag read.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use ash::vk;

use super::image::CardImage;
use crate::pso::key::Hash;

/// The most bytes of texels one look keeps.
const MOST: u64 = 6 << 30;

fn dir() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| std::env::var_os("LGX_LOOK").filter(|d| !d.is_empty()).map(PathBuf::from)).as_deref()
}

/// Programs (vertex or compute, pixel) and why they did not run ("": they ran).
type Ran = HashMap<([Hash; 2], &'static str), u64>;
static RAN: Mutex<Option<Ran>> = Mutex::new(None);

/// A draw or dispatch call of `programs` was recorded (`why` empty), or skipped for `why`.
pub fn call(programs: [Hash; 2], why: &'static str) {
    if dir().is_some() {
        *RAN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().entry((programs, why)).or_default() += 1;
    }
}

/// Bytes of a texel of the formats the card writes, and the plane read.
pub(crate) fn texel(f: vk::Format) -> Option<(u64, vk::ImageAspectFlags)> {
    use vk::Format as F;
    let colour = vk::ImageAspectFlags::COLOR;
    let depth = vk::ImageAspectFlags::DEPTH;
    Some(match f {
        F::D16_UNORM | F::D16_UNORM_S8_UINT => (2, depth),
        F::X8_D24_UNORM_PACK32 | F::D24_UNORM_S8_UINT | F::D32_SFLOAT | F::D32_SFLOAT_S8_UINT => (4, depth),
        F::R8_UNORM | F::R8_SNORM | F::R8_UINT | F::R8_SINT | F::A8_UNORM_KHR => (1, colour),
        F::R8G8_UNORM | F::R8G8_SNORM | F::R8G8_UINT | F::R8G8_SINT | F::R16_UNORM | F::R16_SNORM | F::R16_UINT | F::R16_SINT | F::R16_SFLOAT => (2, colour),
        F::R5G6B5_UNORM_PACK16 | F::B5G6R5_UNORM_PACK16 | F::A1R5G5B5_UNORM_PACK16 => (2, colour),
        F::R16G16B16A16_UNORM | F::R16G16B16A16_SNORM | F::R16G16B16A16_UINT | F::R16G16B16A16_SINT | F::R16G16B16A16_SFLOAT => (8, colour),
        F::R32G32_UINT | F::R32G32_SINT | F::R32G32_SFLOAT | F::R64_UINT => (8, colour),
        F::R32G32B32A32_UINT | F::R32G32B32A32_SINT | F::R32G32B32A32_SFLOAT => (16, colour),
        F::R8G8B8A8_UNORM | F::R8G8B8A8_SNORM | F::R8G8B8A8_UINT | F::R8G8B8A8_SINT | F::R8G8B8A8_SRGB | F::B8G8R8A8_UNORM | F::B8G8R8A8_SRGB => (4, colour),
        F::A2B10G10R10_UNORM_PACK32 | F::A2B10G10R10_UINT_PACK32 | F::B10G11R11_UFLOAT_PACK32 | F::E5B9G9R9_UFLOAT_PACK32 => (4, colour),
        F::R16G16_UNORM | F::R16G16_SNORM | F::R16G16_UINT | F::R16G16_SINT | F::R16G16_SFLOAT | F::R32_UINT | F::R32_SINT | F::R32_SFLOAT => (4, colour),
        _ => return None,
    })
}

/// The texels of mip 0, slice 0 of `img`, row after row.
pub(crate) fn texels(host: &crate::host::Host, img: &CardImage) -> Result<Vec<u8>, String> {
    let (bytes, aspect) = texel(img.format).ok_or("a format not read")?;
    let len = u64::from(img.extent.width) * u64::from(img.extent.height) * bytes;
    let out = lgx_vk::device::HostBuffer::new(&host.dev, len.max(4), vk::BufferUsageFlags::TRANSFER_DST, false).map_err(|e| e.to_string())?;
    let region = vk::BufferImageCopy {
        image_subresource: vk::ImageSubresourceLayers { aspect_mask: aspect, mip_level: 0, base_array_layer: 0, layer_count: 1 },
        image_extent: vk::Extent3D { depth: 1, ..img.extent },
        ..Default::default()
    };
    let d = &host.dev.raw;
    let (from, to) = (vk::PipelineStageFlags2::ALL_COMMANDS, vk::PipelineStageFlags2::COPY);
    let e = |e: vk::Result| e.to_string();
    // SAFETY: a recorder of this call's; the image is held by the caller and in GENERAL; the copy is waited for before
    // anything of it goes.
    unsafe {
        let pool = d.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(host.dev.gfx.family), None).map_err(e)?;
        let run = || {
            let cb = d.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(pool).command_buffer_count(1))?[0];
            d.begin_command_buffer(cb, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))?;
            lgx_vk::submit::barrier(d, cb, from, vk::AccessFlags2::MEMORY_WRITE, to, vk::AccessFlags2::TRANSFER_READ);
            d.cmd_copy_image_to_buffer(cb, img.image, vk::ImageLayout::GENERAL, out.buffer, &[region]);
            lgx_vk::submit::barrier(d, cb, to, vk::AccessFlags2::TRANSFER_WRITE, vk::PipelineStageFlags2::HOST, vk::AccessFlags2::HOST_READ);
            d.end_command_buffer(cb)?;
            let fence = d.create_fence(&vk::FenceCreateInfo::default(), None)?;
            let cbs = [vk::CommandBufferSubmitInfo::default().command_buffer(cb)];
            crate::sub::sender::all_sent();
            let sent = d.queue_submit2(*host.dev.gfx.raw.lock().unwrap_or_else(|e| e.into_inner()), &[vk::SubmitInfo2::default().command_buffer_infos(&cbs)], fence);
            let done = sent.and_then(|()| d.wait_for_fences(&[fence], true, 10_000_000_000));
            d.destroy_fence(fence, None);
            done
        };
        let done = run();
        if done != Err(vk::Result::TIMEOUT) {
            d.destroy_command_pool(pool, None);
        }
        done.map_err(e)?;
        Ok(std::slice::from_raw_parts(out.ptr, len as usize).to_vec())
    }
}

/// At a present: looks, if asked.
pub fn present() {
    let Some(dir) = dir() else { return };
    crate::rec::program_time::present(dir);
    crate::rec::ledger::present(dir);
    crate::mem::touch::present(dir);
    let now = dir.join("now");
    if !now.exists() {
        return;
    }
    let _ = std::fs::remove_file(&now);
    static N: AtomicU32 = AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let from = std::time::Instant::now();
    let images = super::image::card_written();
    match crate::host::vk().map(|h| look(h, dir, n, &images)) {
        Some(Ok(bytes)) => tracing::info!(n, images = images.len(), mib = bytes >> 20, ms = from.elapsed().as_millis() as u64, "lgx look: the frame's textures are kept"),
        Some(Err(e)) => tracing::warn!(n, error = %e, "lgx look: not kept"),
        None => {}
    }
}

fn look(host: &crate::host::Host, dir: &Path, n: u32, images: &[(u64, Arc<CardImage>)]) -> std::io::Result<u64> {
    let mut lines = String::new();
    let mut out = std::io::BufWriter::with_capacity(4 << 20, std::fs::File::create(dir.join(format!("{n}.bin")))?);
    let mut offset = 0u64;
    for (va, img) in images {
        let e = img.extent;
        let _ = write!(lines, "image {va:x} {}x{}x{} mips {} layers {} format {:?} dxgi {} flags {:x} ", e.width, e.height, e.depth, img.mips, img.layers, img.format, img.desc.Format.0, img.desc.Flags.0);
        let kept = if offset > MOST { Err("past the most a look keeps".into()) } else { texels(host, img) };
        match kept {
            Ok(b) => {
                out.write_all(&b)?;
                let _ = writeln!(lines, "at {offset:x} {:x}", b.len());
                offset += b.len() as u64;
            }
            Err(e) => {
                let _ = writeln!(lines, "none: {e}");
            }
        }
    }
    out.flush()?;
    let ran = RAN.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
    let mut ran: Vec<_> = ran.into_iter().collect();
    ran.sort_by_key(|r| std::cmp::Reverse(r.1));
    let name = |h: &Hash| if *h == [0; 32] { "-".into() } else { crate::pso::admit::name_of(h).unwrap_or_else(|| blake3::Hash::from(*h).to_string()) };
    for ((programs, why), count) in ran {
        let _ = writeln!(lines, "{} {count} {} {}", if why.is_empty() { "ran" } else { "skipped" }, name(&programs[0]), name(&programs[1]));
    }
    std::fs::write(dir.join(format!("{n}.txt")), lines)?;
    Ok(offset)
}

#[cfg(test)]
mod tests {
    use crate::tex::on_card::{Card, Texture};

    /// The texels read back are the ones cleared to, for a colour and a depth texture.
    #[test]
    fn a_look_reads_texels() {
        let Some(card) = Card::get() else { return };
        for (format, flags, want) in [(28, 1, [0xFF, 0x00, 0xFF, 0xFF]), (40, 2, 0.25f32.to_le_bytes())] {
            let mut t = Texture::new(format, flags, [8, 4], 1);
            let img = t.image();
            let depth = (flags == 2).then(|| t.depth_view(format, 0).unwrap());
            card.run(|cb| {
                if let Some(depth) = &depth {
                    return assert!(depth.clear_depth(cb, 1, 0.25, 0));
                }
                let d = &card.host.dev.raw;
                let whole = [ash::vk::ImageSubresourceRange { aspect_mask: img.aspect(), level_count: 1, layer_count: 1, ..Default::default() }];
                // SAFETY: a recording command buffer; the image is in GENERAL.
                unsafe { d.cmd_clear_color_image(cb, img.image, ash::vk::ImageLayout::GENERAL, &ash::vk::ClearColorValue { float32: [1.0, 0.0, 1.0, 1.0] }, &whole) };
            });
            let got = super::texels(card.host, &img).unwrap();
            assert_eq!(got.len(), 8 * 4 * 4);
            assert!(got.chunks(4).all(|p| p == want), "format {format}: {:x?}", &got[..4]);
        }
    }
}
