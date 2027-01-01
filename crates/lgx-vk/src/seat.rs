//! What Windows counts of this process's card memory (`D3DKMTQueryStatistics`): no memory is read and nothing waits.
//!
//! The driver's own figure (VK_EXT_memory_budget) is what it was asked for. Windows holds its budget against what it put on
//! the card, with the page tables: on an RX 5700 XT 4 MiB for each GiB of addresses with something bound.

use ash::vk;
use windows_sys::Wdk::Graphics::Direct3D::{D3DKMT_MEMORY_SEGMENT_GROUP_LOCAL, D3DKMT_QUERYSTATISTICS, D3DKMT_QUERYSTATISTICS_PROCESS_SEGMENT_GROUP, D3DKMTQueryStatistics};
use windows_sys::Win32::Foundation::LUID;
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// What the kernel says of this process's card memory, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Seat {
    pub asked_for: u64,
    /// On the card.
    pub used: u64,
    /// Asked for on the card and not there.
    pub away: u64,
}

impl Seat {
    pub fn good(&self) -> bool {
        self.away == 0
    }

    /// What is there without having been asked for. (Less than there is while memory asked for is still to come.)
    pub fn uncounted(&self) -> u64 {
        self.used.saturating_add(self.away).saturating_sub(self.asked_for)
    }
}

/// The card's number for Windows, from the driver.
pub fn luid(dev: &crate::Device) -> Option<LUID> {
    let mut id = vk::PhysicalDeviceIDProperties::default();
    let mut p = vk::PhysicalDeviceProperties2::default().push_next(&mut id);
    // SAFETY: the physical device of this instance.
    unsafe { dev.instance.get_physical_device_properties2(dev.pd, &mut p) };
    let [a, b, c, d, e, f, g, h] = id.device_luid;
    (id.device_luid_valid != 0).then(|| LUID { LowPart: u32::from_ne_bytes([a, b, c, d]), HighPart: i32::from_ne_bytes([e, f, g, h]) })
}

/// The kernel's word on the card's memory now.
pub fn ask(dev: &crate::Device) -> Result<Seat, String> {
    static CARD: std::sync::OnceLock<Option<LUID>> = std::sync::OnceLock::new();
    let luid = (*CARD.get_or_init(|| luid(dev))).ok_or("the driver does not name the card for Windows")?;
    // SAFETY: this process's own pseudo handle.
    let process = unsafe { GetCurrentProcess() };
    let mut q = D3DKMT_QUERYSTATISTICS { Type: D3DKMT_QUERYSTATISTICS_PROCESS_SEGMENT_GROUP, AdapterLuid: luid, hProcess: process, ..Default::default() };
    q.Anonymous.QueryProcessSegmentGroup = D3DKMT_MEMORY_SEGMENT_GROUP_LOCAL;
    // SAFETY: the call reads and fills in this structure, which is ours alone.
    let status = unsafe { D3DKMTQueryStatistics(&raw mut q) };
    // SAFETY: the part that this question fills in; numbers only.
    let g = unsafe { q.QueryResult.ProcessSegmentGroupInformation };
    answer(status, g.Requested, g.Usage, g.Demoted)
}

/// An answer of the kernel's: asked for, on the card, and away by priority.
pub fn answer(status: i32, asked_for: u64, used: u64, away: [u64; 5]) -> Result<Seat, String> {
    if status < 0 {
        return Err(format!("the system refuses the question: {status:#010x}"));
    }
    // (A process with a device has memory on its card.)
    if asked_for == 0 {
        return Err("the system's answer is empty".into());
    }
    Ok(Seat { asked_for, used, away: away.iter().fold(0, |sum, &b| sum.saturating_add(b)) })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1 << 20;

    #[test]
    fn every_rank_counts_and_no_answer_is_not_good() {
        let s = answer(0, 2000 * MIB, 1900 * MIB, [MIB, 0, 2 * MIB, 512 * MIB, 4 * MIB]).unwrap();
        assert_eq!((s.away, s.good()), (519 * MIB, false));
        assert_eq!((s.uncounted(), answer(0, 2000, 1000, [0; 5]).unwrap().uncounted()), (419 * MIB, 0));
        assert!(answer(0, 1, 1, [0; 5]).unwrap().good() && !answer(0, 1, 1, [0, 0, 1, 0, 0]).unwrap().good());
        assert!(answer(0xC000_000D_u32 as i32, 1, 1, [0; 5]).is_err() && answer(0, 0, 0, [0; 5]).is_err());
    }
}
