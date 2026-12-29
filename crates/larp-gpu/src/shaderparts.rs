//! What of the translator's parts by program (`larp_shader::emit::parts`) a run used: a line at the
//! first program for each switch that is on, and at the end of the pipeline hold and of the run
//! how many of its programs came through, and how many of those were made in this run.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use larp_shader::emit::parts;

static MADE: [AtomicU64; parts::COUNT] = [const { AtomicU64::new(0) }; parts::COUNT];
static KEPT: [AtomicU64; parts::COUNT] = [const { AtomicU64::new(0) }; parts::COUNT];

/// A translation the layer asked for, read from its entry (`kept`) or made.
pub(crate) fn seen(container: &[u8], kept: bool) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let on = *ON.get_or_init(|| {
        for (switch, programs) in parts::on() {
            tracing::info!(switch, programs, "translator part on: its programs are made another way, each kept beside its usual form");
        }
        for switch in parts::without_effect() {
            tracing::warn!(switch, "translator part: for RX 5000 cards alone, without effect on this one");
        }
        !parts::on().is_empty()
    });
    if on && let Some(part) = parts::of_container(container) {
        let counts = if kept { &KEPT } else { &MADE };
        counts[part.place()].fetch_add(1, Relaxed);
    }
}

/// Says the counts, with a part on.
pub(crate) fn said(when: &'static str) {
    for (switch, _) in parts::on() {
        let at = |c: &[AtomicU64; parts::COUNT]| parts::place_of(switch).map_or(0, |k| c[k].load(Relaxed));
        tracing::info!(switch, when, made = at(&MADE), from_the_cache = at(&KEPT), "translator part: translations of its programs so far");
    }
}
