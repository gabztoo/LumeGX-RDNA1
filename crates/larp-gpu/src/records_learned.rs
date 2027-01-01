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
    let mut learned = read(&path);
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

/// Noted wrongly up to 1.0.14: the last draw of the title's before its upscaler. A card that stopped in the upscaler
/// had it noted, though it was done (`host::draws`).
const WRONG: &str = "456f02b52910aabc";

/// Takes [`WRONG`] out of the learned list of pixel programs at `path` (`shader_cache`), at the first start with this
/// alone: a line of the file says so from then on, also where the name or the file was not there, so that a note made
/// later, where its own draw stops, is kept. Called before that list is read.
pub fn drop_wrong(path: &Path) {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => return,
    };
    let Some(new) = without_wrong(&text) else { return };
    let named = parse(&text).len() != parse(&new).len();
    match std::fs::write(path, new) {
        Ok(()) if named => tracing::info!("shader translation: {WRONG} is no longer among the programs noted at a lost card; it was noted for another's work"),
        Ok(()) => {}
        Err(e) => tracing::warn!("shader translation: the list of programs noted at a lost card could not be written: {e}"),
    }
}

/// The list's `text` without [`WRONG`] and with the line that says so; none where that line is there.
fn without_wrong(text: &str) -> Option<String> {
    let said = format!("# {WRONG} taken out once");
    if text.lines().any(|l| l == said) {
        return None;
    }
    Some(text.lines().filter(|l| l.trim() != WRONG).chain([said.as_str()]).map(|l| format!("{l}\n")).collect())
}

/// The programs a learned list's text names: one 16-digit hash a line, other lines ignored.
fn parse(text: &str) -> Vec<u64> {
    text.lines()
        .map(str::trim)
        .filter(|l| l.len() == 16)
        .filter_map(|l| u64::from_str_radix(l, 16).ok())
        .collect()
}

/// The programs the learned list at `path` names; none without a list. A line that is no text costs itself alone.
pub(crate) fn read(path: &Path) -> Vec<u64> {
    parse(&String::from_utf8_lossy(&std::fs::read(path).unwrap_or_default()))
}

/// Appends to the learned list at `path` the programs of `programs` it does not name yet, once
/// each: their names (by commas) and whether they were written; none if none is new. They begin a
/// line of their own: a PC that stopped with its card can have left the last one cut short.
pub(crate) fn note_new(path: &Path, programs: &[u64]) -> Option<(String, std::io::Result<()>)> {
    let known = read(path);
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
    let cut_short = std::fs::read(path).is_ok_and(|was| was.last().is_some_and(|&b| b != b'\n'));
    let text: String = cut_short.then(|| "\n".to_owned()).into_iter().chain(new.iter().map(|h| format!("{h:016x}\n"))).collect();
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
    fn a_program_noted_wrongly_is_taken_out_once() {
        let list = "c10e7d95d8266d2a\n456f02b52910aabc\n";
        let without = without_wrong(list).unwrap();
        assert_eq!(parse(&without), [0xc10e_7d95_d826_6d2a]);
        // Noted again, at its own draw: kept.
        assert_eq!(without_wrong(&format!("{without}456f02b52910aabc\n")), None);
        // Not in the list, or no list yet: said all the same, so that a note made later is kept.
        for (before, others) in [(Some("c10e7d95d8266d2a\n"), 1), (None, 0)] {
            let path = std::env::temp_dir().join(format!("larp-drop-wrong-test-{}-{others}.txt", std::process::id()));
            let _ = std::fs::remove_file(&path);
            if let Some(before) = before {
                std::fs::write(&path, before).unwrap();
            }
            drop_wrong(&path);
            assert_eq!(parse(&std::fs::read_to_string(&path).unwrap()).len(), others);
            note_new(&path, &[0x456f_02b5_2910_aabc]).unwrap().1.unwrap();
            drop_wrong(&path);
            let after = parse(&std::fs::read_to_string(&path).unwrap());
            let _ = std::fs::remove_file(&path);
            assert_eq!(after.last(), Some(&0x456f_02b5_2910_aabc));
        }
    }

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

    /// The PC stopped with the card while the list was written: its last line is cut short, or holds what was never written.
    #[test]
    fn a_list_cut_short_takes_the_next_program() {
        for (n, tail) in [&b"0984ba44"[..], &[0; 17], &[0xff; 5]].into_iter().enumerate() {
            let path = std::env::temp_dir().join(format!("larp-learned-cut-test-{}-{n}.txt", std::process::id()));
            std::fs::write(&path, [b"95a773fcf109943d\n", tail].concat()).unwrap();
            let kept = read(&path);
            let _ = note_new(&path, &[0x95a7_73fc_f109_943d, 0x6895_4fce_6cd4_d34e]);
            let after = read(&path);
            let _ = std::fs::remove_file(&path);
            assert_eq!(kept, [0x95a7_73fc_f109_943d], "{tail:?}");
            assert_eq!(after, [0x95a7_73fc_f109_943d, 0x6895_4fce_6cd4_d34e], "{tail:?}");
        }
    }
}
