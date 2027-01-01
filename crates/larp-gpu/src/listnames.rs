//! The names of the pipelines a list binds, for the reports of a lost card and of a slow submission.
//!
//! A list kept them as texts in a tree: each pipeline new to it was looked for by comparing names,
//! and its name was copied, some thousands of times a frame, though only a report reads them. Now a
//! pipeline's name is kept once for the whole run ([`kept`]) and a list notes where it lies. The
//! report makes the same sorted set of texts of them. The name outlives its pipeline, so a report
//! finds it whatever was let go since.
//!
//! `LARP_PIPELINE_NAMES_KEPT=0`: the texts in a tree, as before.

use std::collections::{BTreeSet, HashSet};
use std::sync::Mutex;

use larp_core::turns::Switch;

static KEPT: Switch = Switch::new("LARP_PIPELINE_NAMES_KEPT", true);

/// `name`, kept for the run: the same place for the same text. Asked as a pipeline is made, not as
/// it is bound. (Not given back: the title makes the same pipelines again and again, so there are
/// no more of them than it has.)
pub(crate) fn kept(name: &str) -> &'static str {
    static NAMES: Mutex<Option<HashSet<&'static str>>> = Mutex::new(None);
    let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    let names = names.get_or_insert_default();
    if let Some(there) = names.get(name) {
        return there;
    }
    let new: &'static str = Box::leak(name.into());
    names.insert(new);
    new
}

/// A list's pipelines by name.
#[derive(Default)]
pub(crate) struct Names {
    noted: Vec<&'static str>,
    texts: BTreeSet<String>,
}

impl Names {
    /// The list binds a pipeline of this name.
    pub(crate) fn note(&mut self, name: &'static str) {
        self.note_by(KEPT.on(), name);
    }

    fn note_by(&mut self, kept: bool, name: &'static str) {
        if kept {
            // (By place: two places with one text are one name in the report all the same. From the
            // back: what comes again came lately.)
            if !self.noted.iter().rev().any(|n| std::ptr::eq(*n, name)) {
                self.noted.push(name);
            }
        } else if !self.texts.contains(name) {
            self.texts.insert(name.to_owned());
        }
    }

    /// For a report: each name once, in their order.
    pub(crate) fn all(&self) -> BTreeSet<String> {
        self.noted.iter().map(|&n| n.to_owned()).chain(self.texts.iter().cloned()).collect()
    }

    /// The list is reset.
    pub(crate) fn clear(&mut self) {
        self.noted.clear();
        self.texts.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_says_the_same_names_in_the_same_order() {
        let mut rng = 0x1234_5678u64;
        let names: Vec<&'static str> = (0..90).map(|i| kept(&format!("[\"vertex {:x}\", \"pixel {i}\"]", (i * 7919) % 97))).collect();
        let (mut new, mut old, mut both) = (Names::default(), Names::default(), Names::default());
        for list in 0..200 {
            for _ in 0..list {
                rng = rng.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                let name = names[(rng >> 33) as usize % names.len()];
                new.note_by(true, name);
                old.note_by(false, name);
                both.note_by(rng >> 40 & 1 == 0, name);
            }
            assert_eq!(format!("{:?}", new.all()), format!("{:?}", old.texts), "list {list}");
            assert_eq!(new.all(), both.all());
            assert_eq!(new.noted.len(), old.texts.len(), "each once");
            for n in [&mut new, &mut old, &mut both] {
                n.clear();
                assert!(n.all().is_empty());
            }
        }
    }

    #[test]
    fn a_name_is_kept_once_and_outlives_what_it_came_from() {
        let text = String::from("compute 12ab");
        let (a, b) = (kept(&text), kept(&text.clone()));
        drop(text);
        assert!(std::ptr::eq(a, b) && a == "compute 12ab");
    }
}
