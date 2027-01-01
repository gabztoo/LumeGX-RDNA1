//! Draw the shared panels directly onto the acquired image after the scaling blit.
//! A revision stays mapped across frames. Only a changed panel needs another host write.

use std::sync::{Arc, atomic::Ordering};
use ash::vk;
use lgx_present::overlay::{self, Place, Texel};
use lgx_vk::{Device, HostBuffer};

struct Upload {
    buffer: HostBuffer,
    last: u64,
}

struct Panel {
    number: u64,
    output: (u32, u32, vk::Format),
    size: (u32, u32),
    /// How far it stands in from the output's edges.
    inset: u32,
    upload: Upload,
}

#[derive(Default)]
pub(super) struct Panels {
    visible: [Option<Panel>; overlay::PLACES.len()],
    retired: Vec<Upload>,
}

fn texel(format: vk::Format) -> Option<Texel> {
    use vk::Format as F;
    match format {
        F::B8G8R8A8_UNORM | F::B8G8R8A8_SRGB => Some(Texel::Bgra8),
        F::R8G8B8A8_UNORM | F::R8G8B8A8_SRGB => Some(Texel::Rgba8),
        F::A2B10G10R10_UNORM_PACK32 => Some(Texel::Rgb10a2),
        F::R16G16B16A16_SFLOAT => Some(Texel::Rgba16f),
        _ => None,
    }
}

impl Panels {
    pub(super) fn active(&self) -> bool {
        !self.retired.is_empty() || self.visible.iter().any(Option::is_some)
    }

    /// One buffer per visible revision. Recycle old revisions only after their last submission.
    fn update(&mut self, dev: &Arc<Device>, place: Place, output: (u32, u32, vk::Format), window: usize, texel: Texel, done: u64) {
        let slot = &mut self.visible[place as usize];
        let drawn = slot.as_ref().filter(|p| p.output == output).map_or(u64::MAX, |p| p.number);
        let (w, h, _) = output;
        let look = |panel: &overlay::Panel| overlay::look_at(place, panel, (w, h), window);
        let Some((number, picture, look)) = overlay::picture(place, drawn, (w, h), look) else { return };
        let size = (picture.width, picture.height);
        if size.0 == 0 || size.1 == 0 || size.0 > w || size.1 > h {
            return;
        }
        let pitch = size.0 as usize * texel.bytes();
        let bytes = pitch as u64 * u64::from(size.1);
        if let Some(old) = slot.take() {
            self.retired.push(old.upload);
        }
        let mut upload = if let Some(i) = self.retired.iter().position(|u| u.last <= done && u.buffer.len >= bytes) {
            self.retired.swap_remove(i)
        } else {
            let Ok(buffer) = HostBuffer::new(dev, bytes.next_multiple_of(65536), vk::BufferUsageFlags::TRANSFER_SRC, false) else {
                crate::obj::once!(warn, "lgx: no upload memory for the overlay");
                return;
            };
            Upload { buffer, last: 0 }
        };
        // SAFETY: coherent mapping, sufficient length, no pending GPU readers.
        unsafe { overlay::encode(&picture, texel, upload.buffer.bytes_mut().as_mut_ptr(), pitch) };
        *slot = Some(Panel { number, output, size, inset: overlay::inset_at(place, look.as_ref()), upload });
    }

    pub(super) fn record(&mut self, dev: &Arc<Device>, cb: vk::CommandBuffer, image: vk::Image,
        extent: vk::Extent2D, format: vk::Format, hdr10: bool, window: usize, done: u64, point: u64) {
        let Some(mut texel) = texel(format) else { return };
        if hdr10 && texel == Texel::Rgb10a2 {
            texel = Texel::Rgb10a2Pq;
        }
        let output = (extent.width, extent.height, format);
        for place in overlay::PLACES {
            if !overlay::drawn_beside(place, |p| overlay::SLOTS[p as usize].shown.load(Ordering::Acquire)) {
                if let Some(old) = self.visible[place as usize].take() {
                    self.retired.push(old.upload);
                }
                continue;
            }
            self.update(dev, place, output, window, texel, done);
            let Some(panel) = self.visible[place as usize].as_mut().filter(|p| p.output == output) else { continue };
            let Some((x, y)) = overlay::corner_at(place, (extent.width, extent.height), panel.size, panel.inset) else { continue };
            let region = vk::BufferImageCopy::default()
                .image_subresource(vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).layer_count(1))
                .image_offset(vk::Offset3D { x: x as i32, y: y as i32, z: 0 })
                .image_extent(vk::Extent3D { width: panel.size.0, height: panel.size.1, depth: 1 });
            // The preceding blit and earlier panels can overlap this rectangle.
            let transfer = vk::PipelineStageFlags2::ALL_TRANSFER;
            let write = vk::AccessFlags2::TRANSFER_WRITE;
            lgx_vk::submit::barrier(&dev.raw, cb, transfer, write, transfer, write);
            // SAFETY: the swapchain is a transfer destination until end_image. The upload lives through point.
            unsafe {
                dev.raw.cmd_copy_buffer_to_image(cb, panel.upload.buffer.buffer, image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &[region]);
            }
            panel.upload.last = point;
        }
        self.retired.retain(|u| u.last > done);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_buffer_formats() {
        assert!(matches!(texel(vk::Format::B8G8R8A8_UNORM), Some(Texel::Bgra8)));
        assert!(texel(vk::Format::UNDEFINED).is_none());
    }

    #[test]
    fn panel_upload_reaches_the_back_buffer_and_waits_for_reuse() {
        use lgx_vk::submit::{Submitter, image_barrier};
        use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};
        use vk::{AccessFlags2 as A, ImageLayout as L, PipelineStageFlags2 as S};
        let Some(host) = crate::host::vk() else {
            eprintln!("skipped: no Vulkan card");
            return;
        };
        let dev = &host.dev;
        let image = crate::tex::image::CardImage::streamed(&D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D, Width: 64, Height: 64,
            DepthOrArraySize: 1, MipLevels: 1, Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, ..Default::default()
        }).unwrap();
        let read = HostBuffer::new(dev, 64 * 64 * 4, vk::BufferUsageFlags::TRANSFER_DST, false).unwrap();
        let submit = Submitter::new(dev).unwrap();
        let mut panels = Panels::default();
        let place = Place::Middle;
        let output = (64, 64, image.format);
        let paint = |red| overlay::show_painted(Arc::new(move |_, _| Some((8, 4, vec![[red, 35, 71, 255]; 32]))));
        paint(253);
        let cmd = submit.begin().unwrap();
        let color = vk::ImageAspectFlags::COLOR;
        let dst = (L::TRANSFER_DST_OPTIMAL, S::ALL_TRANSFER, A::TRANSFER_WRITE);
        image_barrier(&dev.raw, cmd.cb, image.image, color, (L::UNDEFINED, S::ALL_COMMANDS, A::NONE), dst);
        panels.record(dev, cmd.cb, image.image, vk::Extent2D { width: 64, height: 64 }, image.format, false, 0, 0, 1);
        let first = panels.visible[place as usize].as_ref().unwrap().upload.buffer.buffer;
        let update = |p: &mut Panels, done| {
            p.update(dev, place, output, 0, texel(image.format).unwrap(), done);
            p.visible[place as usize].as_ref().unwrap().upload.buffer.buffer
        };
        assert_eq!(update(&mut panels, 0), first);
        paint(52);
        assert_ne!(update(&mut panels, 0), first);
        image_barrier(&dev.raw, cmd.cb, image.image, color, dst, (L::TRANSFER_SRC_OPTIMAL, S::ALL_TRANSFER, A::TRANSFER_READ));
        let region = vk::BufferImageCopy::default()
            .image_subresource(vk::ImageSubresourceLayers::default().aspect_mask(color).layer_count(1))
            .image_offset(vk::Offset3D { x: 28, y: 30, z: 0 })
            .image_extent(vk::Extent3D { width: 8, height: 4, depth: 1 });
        // SAFETY: the rectangle was written above, and the destination holds all 32 pixels.
        unsafe { dev.raw.cmd_copy_image_to_buffer(cmd.cb, image.image, L::TRANSFER_SRC_OPTIMAL, read.buffer, &[region]) };
        submit.submit_wait(cmd).unwrap();
        assert!(read.bytes()[..128].chunks_exact(4).all(|px| px == [71, 35, 253, 255]));
        paint(12);
        assert_eq!(update(&mut panels, 1), first);
        overlay::hide();
    }
}
