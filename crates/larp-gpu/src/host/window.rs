/// The caption drains these counters each second. Weight by the number of
/// presents in each sample, so a slow second doesn't count as many frames
/// as a fast one. The enclosing meter measures elapsed time at present.
#[derive(Default)]
pub(super) struct Totals {
    frames: u64,
    sums: [f64; 9],
}

impl Totals {
    pub(super) fn add(&mut self, frames: u32, per_frame: [f64; 9]) {
        self.frames += u64::from(frames);
        for (total, value) in self.sums.iter_mut().zip(per_frame) {
            *total += value * f64::from(frames);
        }
    }

    pub(super) fn take(&mut self) -> (u64, [f64; 9]) {
        let Self { frames, sums } = std::mem::take(self);
        debug_assert!(frames > 0);
        (frames, sums.map(|sum| sum / frames as f64))
    }
}

/// The whole window of a report, as `tools/comparar_fps.py` reads it from the FPS line. Without it
/// the tool takes the line for one of an older build, whose figures covered the last second only.
pub(super) fn line(frames: u64, ms: f64) -> String {
    format!("; fps window {frames} frames in {ms:.3} ms")
}

#[test]
fn the_window_is_told_as_the_tool_reads_it() {
    assert_eq!(line(100, 5001.0), "; fps window 100 frames in 5001.000 ms");
}

#[test]
fn report_weights_by_presents_and_resets() {
    let mut report = Totals::default();
    for _ in 0..4 {
        report.add(20, [4500.0; 9]);
    }
    report.add(10, [9000.0; 9]);
    assert_eq!(report.take(), (90, [5000.0; 9]));
    report.add(12, [7.0; 9]);
    assert_eq!(report.take(), (12, [7.0; 9]));
}
