//! Whether Windows keeps the layer's card memory on the card. An allocation of the card's memory type, and the use the
//! driver reports, count what was asked for; Windows may still put it into the PC's memory, on a full card and at times on
//! one with room, and nothing fails. The kernel has the figure, for each process and card: how much of what it asked for
//! on the card is not there. It is asked for that (`D3DKMTQueryStatistics`): no memory is read and nothing waits.
//!
//! Seen of it on the RX 5700 XT, for the other layer: 870 MB, all of a heap that was read at the bus's speed; 0 through a
//! run whose heap was read at the card's. That it says the same of Vulkan's memory is taken from both going through the
//! same kernel driver.
//!
//! Asked every 600 presents, and at every present from the first to the last of a timing by program. [`super::proof`] has
//! the answer: no answer is no proof, and memory away during a timing voids the run.

use std::sync::Mutex;

use lgx_vk::seat::Seat;

use super::proof;

fn now() -> Result<Seat, String> {
    lgx_vk::seat::ask(&crate::host::vk().ok_or("no card")?.dev)
}

/// The kernel's words at the presents of one timing.
#[derive(Debug, Default)]
struct Timing {
    presents: u32,
    /// Presents with memory away, and the most there was.
    bad: u32,
    most: u64,
    refused: Option<String>,
}

impl Timing {
    fn add(&mut self, seat: Result<Seat, String>) {
        self.presents += 1;
        match seat {
            Ok(s) => {
                self.bad += u32::from(!s.good());
                self.most = self.most.max(s.away);
            }
            Err(why) => self.refused = Some(why),
        }
    }

    fn good(&self) -> bool {
        self.presents == crate::rec::program_time::PRESENTS && self.bad == 0 && self.refused.is_none()
    }
}

static TIMING: Mutex<Option<Timing>> = Mutex::new(None);

/// At each present of a timing.
pub fn timed() {
    TIMING.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().add(now());
}

/// Timing `n` is over; its file, of the same number, is not there yet.
pub fn timing_over(n: u32) {
    let t = TIMING.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
    if t.good() {
        refused_buffers();
        tracing::info!(n, presents = t.presents, "lgx seat: Windows reported nothing moved off the card at any present of a timing");
        return;
    }
    refused_buffers();
    tracing::error!(n, presents = t.presents, bad = t.bad, most_moved_bytes = t.most, refused = t.refused.as_deref().unwrap_or("no"), "lgx seat: a timing without Windows' word that nothing is moved off the card");
    proof::void("in a timing, Windows did not say that nothing is moved off the card");
}

/// Buffers the layer writes for the card all the time were to be card memory, and are not.
fn refused_buffers() {
    let bytes = lgx_vk::device::REFUSED_BUFFER_BYTES.load(std::sync::atomic::Ordering::Relaxed);
    if bytes > 0 {
        tracing::error!(bytes, "lgx seat: buffers of the layer's own that were to be card memory are the PC's");
        proof::void("buffers of the layer's own that were to be card memory are the PC's");
    }
}

/// Now and then.
pub fn check() {
    refused_buffers();
    let layer_mib = lgx_vk::ledger::bytes().iter().sum::<u64>() >> 20;
    match now() {
        Ok(s) => {
            let (asked_for_mib, used_mib, moved_bytes) = (s.asked_for >> 20, s.used >> 20, s.away);
            if s.good() {
                tracing::info!(asked_for_mib, used_mib, moved_bytes, layer_mib, "lgx seat: Windows reports nothing moved off the card");
                return proof::holds(proof::SEAT);
            }
            tracing::error!(asked_for_mib, used_mib, moved_bytes, layer_mib, "lgx seat: Windows reports memory moved off the card");
        }
        Err(why) => tracing::error!(%why, layer_mib, "lgx seat: where the card's memory is, is not known"),
    }
    proof::lacks(proof::SEAT);
}

#[cfg(test)]
mod tests {
    use super::*;
    use lgx_vk::seat::answer;

    const MIB: u64 = 1 << 20;

    #[test]
    fn one_bad_present_spoils_a_timing() {
        let (all, good) = (crate::rec::program_time::PRESENTS, || answer(0, 1, 1, [0; 5]));
        let clean = |presents| {
            let mut t = Timing::default();
            (0..presents).for_each(|_| t.add(good()));
            t
        };
        assert!(!clean(0).good() && !clean(all - 1).good() && clean(all).good(), "each present or none");
        let mut t = clean(all - 2);
        t.add(answer(0, 1, 1, [0, 870 * MIB, 0, 0, 0]));
        t.add(good());
        assert_eq!((t.good(), t.bad, t.most), (false, 1, 870 * MIB), "it came back, and still");
        let mut t = clean(all - 1);
        t.add(Err("x".into()));
        assert!(!t.good());
    }
}
