//! The reused full barrier on the card: work of one submission is seen by the next with only it between them (skips
//! without a Vulkan device).

use ash::vk;
use lgx_vk::Device;
use lgx_vk::device::HostBuffer;
use lgx_vk::submit::{Submitter, full_wait};

/// Each round fills a card buffer in one submission and copies it out in the next; none is waited for before the last,
/// so the one barrier command buffer is in flight many times at once.
#[test]
fn work_of_the_submission_before_is_seen_after_it() {
    const ROUNDS: u64 = 32;
    const LEN: u64 = 1 << 20;
    let Some(dev) = Device::shared() else { return };
    let d = &dev.raw;
    let usage = vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST;
    let on_card = HostBuffer::new(&dev, LEN, usage, true).unwrap();
    let out = HostBuffer::new(&dev, LEN * ROUNDS, usage, false).unwrap();
    let s = Submitter::new(&dev).unwrap();
    // SAFETY: plain creation on a live device; destroyed below once the card is done.
    let pool = unsafe { d.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(dev.gfx.family), None) }.unwrap();
    let wait = full_wait(d, pool).unwrap();
    let send_wait = || {
        let cbs = [vk::CommandBufferSubmitInfo::default().command_buffer(wait)];
        let q = dev.gfx.raw.lock().unwrap();
        // SAFETY: an ended command buffer that may be pending more than once; the queue is held.
        unsafe { d.queue_submit2(*q, &[vk::SubmitInfo2::default().command_buffer_infos(&cbs)], vk::Fence::null()) }.unwrap();
    };
    let mut last = 0;
    for i in 0..ROUNDS {
        let c = s.begin().unwrap();
        // SAFETY: recording; the buffer is live and LEN long.
        unsafe { d.cmd_fill_buffer(c.cb, on_card.buffer, 0, LEN, i as u32 + 1) };
        s.submit(c, &[], &[]).unwrap();
        send_wait();
        let c = s.begin().unwrap();
        // SAFETY: as above; round `i`'s part of `out`.
        unsafe { d.cmd_copy_buffer(c.cb, on_card.buffer, out.buffer, &[vk::BufferCopy { src_offset: 0, dst_offset: i * LEN, size: LEN }]) };
        last = s.submit(c, &[], &[]).unwrap();
        send_wait();
    }
    assert!(s.timeline.wait(last, 10_000_000_000));
    dev.wait_idle();
    for (i, part) in out.bytes().chunks_exact(LEN as usize).enumerate() {
        let want = i as u32 + 1;
        assert!(part.chunks_exact(4).all(|w| u32::from_le_bytes(w.try_into().unwrap()) == want), "round {i}");
    }
    // SAFETY: the card is idle.
    unsafe { d.destroy_command_pool(pool, None) };
}
