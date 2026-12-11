//! Mesh programs run as records (`crate::meshrecords`) that removed the device in an earlier
//! run on this PC: their pipelines are left out at the next start on a host without mesh shaders
//! (`crate::pipeline::make`, `LARP_RECORDS_LEARNED=0` keeps them).
//!
//! The run after a host GPU failure has device-removed data on (`host::dred_on`), and
//! `host::in_flight` takes the mesh program of a stopped command whose note names a pipeline run
//! as records ([`learn_from_removal`]). The list is the file [`FILE`] in the shader cache's
//! folder ([`use_dir`]), one 16-digit hash a line, as `no-live-quads-learned.txt` beside it. It
//! is kept apart from `shader_cache.rs`, whose code is part of the translations' key.
//!
//! A player's RX 5700 (LumeGX 1.0.3, 11/12/2026) lost the device three times entering a trailer
//! in the first mission, each at `95a773fcf109943d` (`MS_VS_TransformD_PositionOnly` with
//! `PS_Prepass_StencilCulling`) in the batch's clamp or compute pass, reading at an address
//! terabytes past any memory. The pixel program learned for `no-live-quads-learned.txt` then
//! changed nothing; leaving the pipeline out takes its compute pass and its draw away together.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The learned list's file, in the shader cache's folder.
pub const FILE: &str = "records-leave-out-learned.txt";
static PATH: OnceLock<PathBuf> = OnceLock::new();
/// The programs [`FILE`] named at the start, sorted.
static LEARNED: OnceLock<Vec<u64>> = OnceLock::new();

/// Reads the learned list in the shader cache's folder `dir` (once, at the start, before the
/// first pipeline is made) and writes the programs of later removals there.
pub fn use_dir(dir: &Path) {
    let path = dir.join(FILE);
    let mut learned = parse(&std::fs::read_to_string(&path).unwrap_or_default());
    learned.sort_unstable();
    learned.dedup();
    if !learned.is_empty() {
        tracing::info!(
            programs = %learned.iter().map(|h| format!("{h:016x}")).collect::<Vec<_>>().join(","),
            "mesh programs run as records an earlier run removed the device at: their pipelines are left out on a \
             host without mesh shaders ({FILE}; LARP_RECORDS_LEARNED=0 keeps them)"
        );
    }
    let _ = LEARNED.set(learned);
    let _ = PATH.set(path);
}

/// The mesh programs [`FILE`] named at the start, sorted (none before [`use_dir`], or without a
/// cache folder).
pub(crate) fn learned() -> &'static [u64] {
    LEARNED.get().map_or(&[], Vec::as_slice)
}

/// Adds the mesh programs run as records of the commands lists stopped at in a device removal
/// (`host::in_flight`: a batch's clamp, compute pass or draw) to [`FILE`], for the next start;
/// says which are new. On any card: the records are the layer's own way of running a mesh
/// program, on every host without mesh shaders.
pub(crate) fn learn_from_removal(programs: &[u64]) {
    if programs.is_empty() {
        return;
    }
    let Some(path) = PATH.get() else { return };
    match note_new(path, programs) {
        Some((names, Ok(()))) => tracing::error!(
            programs = %names,
            "device removal: the mesh programs run as records of the stopped commands are noted; the next start leaves \
             their pipelines out ({FILE}; LARP_RECORDS_LEARNED=0 keeps them)"
        ),
        Some((names, Err(e))) => {
            tracing::warn!(programs = %names, "device removal: the mesh programs run as records could not be noted: {e}");
        }
        None => {}
    }
}

/// The programs a learned list's text names: one 16-digit hash a line, other lines ignored.
fn parse(text: &str) -> Vec<u64> {
    text.lines()
        .map(str::trim)
        .filter(|l| l.len() == 16)
        .filter_map(|l| u64::from_str_radix(l, 16).ok())
        .collect()
}

/// Appends to the learned list at `path` the programs of `programs` it does not name yet, once
/// each: their names (by commas) and whether they were written; none if none is new.
fn note_new(path: &Path, programs: &[u64]) -> Option<(String, std::io::Result<()>)> {
    let known = parse(&std::fs::read_to_string(path).unwrap_or_default());
    // (each list stopped at the same command names its program: once each)
    let mut new: Vec<u64> = Vec::new();
    for &h in programs {
        if !known.contains(&h) && !new.contains(&h) {
            new.push(h);
        }
    }
    if new.is_empty() {
        return None;
    }
    let text: String = new.iter().map(|h| format!("{h:016x}\n")).collect();
    let written = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()));
    let names = new.iter().map(|h| format!("{h:016x}")).collect::<Vec<_>>().join(",");
    Some((names, written))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learned_list_takes_new_programs_once() {
        assert_eq!(
            parse("95a773fcf109943d\n  68954fce6cd4d34e \nnot a hash\n95a773fc\n\n"),
            [0x95a7_73fc_f109_943d, 0x6895_4fce_6cd4_d34e]
        );
        let path = std::env::temp_dir().join(format!("larp-records-learned-test-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let (names, written) = note_new(&path, &[0x95a7_73fc_f109_943d, 0x95a7_73fc_f109_943d]).unwrap();
        assert!(written.is_ok());
        assert_eq!(names, "95a773fcf109943d");
        // Known already: nothing written; a new one goes after it.
        assert!(note_new(&path, &[0x95a7_73fc_f109_943d]).is_none());
        let (names, _) = note_new(&path, &[0x95a7_73fc_f109_943d, 0x0984_ba44_a05f_d0fb]).unwrap();
        assert_eq!(names, "0984ba44a05fd0fb");
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(text, "95a773fcf109943d\n0984ba44a05fd0fb\n");
        assert_eq!(parse(&text), [0x95a7_73fc_f109_943d, 0x0984_ba44_a05f_d0fb]);
    }
}
