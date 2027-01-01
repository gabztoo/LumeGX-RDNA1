//! What Windows moved from the card's memory to the PC's, of this process.
//!
//! The use the system gives a program (`IDXGIAdapter3::QueryVideoMemoryInfo`)
//! is what was asked for: memory Windows moved off a full card stays in it, so
//! a card can look as if all were well while part of it is read over the bus.
//! The kernel keeps the moved part for each process (`D3DKMTQueryStatistics`,
//! the process's segment group). It is asked with the card's memory line
//! ([`crate::hostmem`]) and no more often. Where the system does not answer,
//! the line says so once and it is not asked again. That the kernel has this
//! figure is the find of Mandy (<https://git.gtahub.st/Mandy/Mandy>, 0c2705b37, by OreoFR, GPL-3.0-or-later),
//! and this description is adapted from there.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use windows_sys::Wdk::Graphics::Direct3D::*;
use windows_sys::Win32::Foundation::LUID;
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// Bytes of this process now in the PC's memory instead of the card's; else
/// why there is no figure.
fn ask(luid: LUID) -> Result<u64, String> {
    let mut q = D3DKMT_QUERYSTATISTICS {
        Type: D3DKMT_QUERYSTATISTICS_PROCESS_SEGMENT_GROUP,
        AdapterLuid: luid,
        // SAFETY: this process's own pseudo handle.
        hProcess: unsafe { GetCurrentProcess() },
        ..Default::default()
    };
    q.Anonymous.QueryProcessSegmentGroup = D3DKMT_MEMORY_SEGMENT_GROUP_LOCAL;
    // SAFETY: the structure the call reads and fills in; it is ours alone.
    let status = unsafe { D3DKMTQueryStatistics(&raw mut q) };
    // SAFETY: the kind asked for fills in this part of the result, all numbers.
    let group = unsafe { q.QueryResult.ProcessSegmentGroupInformation };
    moved(status, group.Requested, group.Demoted)
}

/// The figure of an answer. A process with a device has asked for memory: an
/// answer that says none was not filled in.
fn moved(status: i32, asked_for: u64, demoted: [u64; 5]) -> Result<u64, String> {
    if status < 0 {
        return Err(format!("the system refuses the question, {status:#010x}"));
    }
    if asked_for == 0 {
        return Err("the system's answer is empty".into());
    }
    Ok(demoted.iter().fold(0u64, |a, &b| a.saturating_add(b)))
}

struct Told {
    most: AtomicU64,
    ended: AtomicBool,
}

impl Told {
    const fn new() -> Self {
        Told { most: AtomicU64::new(0), ended: AtomicBool::new(false) }
    }

    fn text(&self, ask: impl FnOnce() -> Result<u64, String>) -> String {
        if self.ended.load(Ordering::Relaxed) {
            return String::new();
        }
        match ask() {
            Ok(now) => {
                let most = self.most.fetch_max(now, Ordering::Relaxed).max(now);
                format!("; moved to the PC's memory by Windows: {} MB, most {}", now >> 20, most >> 20)
            }
            Err(why) => {
                self.ended.store(true, Ordering::Relaxed);
                format!("; moved to the PC's memory by Windows: not known ({why}), not asked again")
            }
        }
    }
}

/// What of this process lies in the PC's memory instead of the card's, in bytes; `None` where the
/// system does not say.
pub(crate) fn now() -> Option<u64> {
    ask(crate::overlay::gpu::of_host()?).ok()
}

/// For the end of the card's memory line; empty before there is a card.
pub(crate) fn text() -> String {
    static TOLD: Told = Told::new();
    crate::overlay::gpu::of_host().map_or(String::new(), |luid| TOLD.text(|| ask(luid)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_priorities_count_and_the_most_stays() {
        let told = Told::new();
        let mb = |n: u64| n << 20;
        let answer = |demoted| move || moved(0, 1, demoted);
        assert_eq!(told.text(answer([0; 5])), "; moved to the PC's memory by Windows: 0 MB, most 0");
        let some = [mb(1), 0, mb(2), mb(512), mb(4)];
        assert_eq!(told.text(answer(some)), "; moved to the PC's memory by Windows: 519 MB, most 519");
        assert_eq!(told.text(answer([0, 0, mb(3), 0, 0])), "; moved to the PC's memory by Windows: 3 MB, most 519");
    }

    #[test]
    fn a_refusal_or_an_empty_answer_is_said_once() {
        for (status, asked_for, why) in [(0xC000_000D_u32 as i32, 1, "0xc000000d"), (0, 0, "empty")] {
            let told = Told::new();
            let first = told.text(|| moved(status, asked_for, [0; 5]));
            assert!(first.contains(why) && first.contains("not asked again"), "{first}");
            assert_eq!(told.text(|| panic!("asked again")), "");
        }
    }
}
