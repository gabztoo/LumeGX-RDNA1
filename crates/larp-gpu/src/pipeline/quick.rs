//! The compute pipelines that an earlier start had from their blobs at once ([`FILE`], beside the lists of
//! `super::created`): with `LARP_COMPUTE_KEPT=quick` those are not made before a dispatch asks for them
//! (`super::make`'s `KeptCompute`). It has to be known before the making: one made and let go again leaves the
//! driver's memory for it taken (seen on an RX 5700 XT: 2,582 alive or 1,615, the same 930 MB; 806 where they were not made).
//!
//! The file says nothing of a driver or a translation: with another of either the blob is not there, and what has no blob is
//! made as ever. One that took long at its dispatch all the same is marked so (`!`) and stays marked, though a later start has it
//! at once: else it would be left to its dispatch again in every second run.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

const FILE: &str = "quick-compute.txt";

#[derive(Default)]
struct Quick {
    /// By pipeline: whether it comes at once, or was slow at a dispatch.
    keys: HashMap<String, bool>,
    /// It holds what the file does not.
    changed: bool,
}

impl Quick {
    /// It came from its blob at once at a start (`true`), or was slow at a dispatch, which is for good.
    fn note(&mut self, key: &str, at_once: bool) {
        self.changed |= match self.keys.get(key) {
            Some(&was) if at_once || !was => false,
            _ => {
                self.keys.insert(key.to_owned(), at_once);
                true
            }
        };
    }

    /// What the file is to say, if that is new.
    fn take(&mut self) -> Option<String> {
        std::mem::take(&mut self.changed).then(|| text(&self.keys))
    }
}

/// Writes `text` to `dir`. Under another name first: a run ended meanwhile leaves the old file.
fn write(dir: &Path, text: &str) -> std::io::Result<()> {
    let new = dir.join(format!("{FILE}.new"));
    std::fs::write(&new, text)?;
    std::fs::rename(&new, dir.join(FILE))
}

/// Writes to `dir` what is new in `of`, whose lock is not held over the disk's work: the start and the dispatches ask there.
/// What could not be written is new still.
fn save_to(of: &Mutex<Option<Quick>>, dir: &Path) -> std::io::Result<()> {
    // (One writer at a time, or an older text could come last.)
    static WRITING: Mutex<()> = Mutex::new(());
    let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    // (Not read before it is asked for: without the switch there is no such file.)
    let Some(text) = of.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(Quick::take) else { return Ok(()) };
    write(dir, &text).inspect_err(|_| {
        if let Some(quick) = of.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            quick.changed = true;
        }
    })
}

static QUICK: Mutex<Option<Quick>> = Mutex::new(None);

fn parse(bytes: &[u8]) -> HashMap<String, bool> {
    let line = |line: &str| {
        let (key, quick) = line.trim().strip_prefix('!').map_or((line.trim(), true), |key| (key, false));
        super::took::is_key(key).then(|| (key.to_owned(), quick))
    };
    String::from_utf8_lossy(bytes).lines().filter_map(line).collect()
}

fn text(keys: &HashMap<String, bool>) -> String {
    let mut lines: Vec<(&String, &bool)> = keys.iter().collect();
    lines.sort_unstable();
    lines.iter().map(|(key, quick)| format!("{}{key}\n", if **quick { "" } else { "!" })).collect()
}

fn with<T>(f: impl FnOnce(&mut Quick) -> T) -> T {
    let mut quick = QUICK.lock().unwrap_or_else(|e| e.into_inner());
    f(quick.get_or_insert_with(|| {
        let read = super::blobs::dir().and_then(|dir| std::fs::read(dir.join(FILE)).ok()).unwrap_or_default();
        let keys = parse(&read);
        tracing::info!(
            count = keys.values().filter(|quick| **quick).count(),
            slow_at_a_dispatch = keys.values().filter(|quick| !**quick).count(),
            "pipelines: compute ones that an earlier start had from disk at once (LARP_COMPUTE_KEPT=quick)"
        );
        Quick { keys, changed: false }
    }))
}

/// Whether an earlier start had the pipeline with `key` at once, and no dispatch found it slow.
pub(super) fn known(key: &str) -> bool {
    with(|quick| quick.keys.get(key) == Some(&true))
}

/// [`Quick::note`].
pub(super) fn note(key: &str, at_once: bool) {
    with(|quick| quick.note(key, at_once));
}

/// Writes the file if it says something else by now (the writer of `super::blobs`).
pub(super) fn save() {
    let Some(dir) = super::blobs::dir() else { return };
    if let Err(e) = save_to(&QUICK, dir) {
        tracing::debug!(error = %e, "pipelines: the quick compute ones could not be written, and are tried again");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(c: char) -> String {
        c.to_string().repeat(32)
    }

    #[test]
    fn the_file_reads_back_and_a_damaged_line_is_none() {
        let keys = HashMap::from([(key('b'), false), (key('a'), true)]);
        assert_eq!(text(&keys), format!("{}\n!{}\n", key('a'), key('b')));
        assert_eq!(parse(text(&keys).as_bytes()), keys);
        assert_eq!(parse(format!("{}\r\n{}\nzz\n!\n{}", key('a'), key('Z'), &key('b')[..31]).as_bytes()), HashMap::from([(key('a'), true)]));
        assert!(parse(&[0xff, 0, b'\n']).is_empty());
    }

    #[test]
    fn one_slow_at_a_dispatch_is_not_learned_again() {
        let mut q = Quick::default();
        q.note(&key('a'), true);
        assert!(std::mem::take(&mut q.changed));
        q.note(&key('a'), true);
        assert!(!q.changed);
        q.note(&key('a'), false);
        assert!(std::mem::take(&mut q.changed) && q.keys[&key('a')] == false);
        // The next start has it at once again.
        q.note(&key('a'), true);
        assert!(!q.changed && q.keys[&key('a')] == false);
    }

    #[test]
    fn what_could_not_be_written_is_written_later() {
        let dir = std::env::temp_dir().join(format!("larp-quick-{}", std::process::id()));
        let mut q = Quick::default();
        q.note(&key('a'), true);
        let q = Mutex::new(Some(q));
        let changed = || q.lock().unwrap().as_ref().unwrap().changed;
        assert!(save_to(&q, &dir).is_err() && changed(), "no such folder");
        std::fs::create_dir_all(&dir).unwrap();
        save_to(&q, &dir).unwrap();
        assert!(!changed() && parse(&std::fs::read(dir.join(FILE)).unwrap()) == q.lock().unwrap().as_ref().unwrap().keys);
        assert!(save_to(&Mutex::new(None), &dir).is_ok());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
