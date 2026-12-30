//! The files for everyone that the launcher goes by: the parts' ratings and the presets.
//!
//! Each is there three times. The copy built in is for when there is no other. The one beside the launcher
//! goes before it, so what is changed there counts. The one in LumeGX's repository is looked at with the
//! check for updates, once a day at most, and is written over the one beside the launcher when its
//! `revision` is higher: what was fetched once is there without a connection too. One that the player changed
//! is left alone, whatever its revision: the launcher's own have a last line that tells ([`sealed`]). A file is
//! taken whole or not at all, and one that was fetched counts from the next start on.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// A file's data: without the lines that begin with `#`, which are for whoever reads it.
pub fn data_of(text: &str) -> String {
    text.lines().filter(|l| !l.trim_start().starts_with('#')).collect::<Vec<_>>().join("\n")
}

const SEAL: &str = "# Written by the launcher. Once changed, this file is yours and stays as it is; delete it for the official one. ";

/// `text` with a last line that has a sum of it: with it, the file is as the launcher wrote it.
fn sealed(text: &str) -> String {
    let text = text.trim_end();
    // (FNV-1a. Line ends do not count.)
    let sum = text.bytes().filter(|b| *b != b'\r').fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
    format!("{text}\n{SEAL}{sum:016x}\n")
}

/// Whether nobody changed a local file since the launcher wrote it.
fn untouched(text: &str) -> bool {
    let plain = |t: &str| t.trim_start_matches('\u{feff}').replace('\r', "").trim_end().to_owned();
    let text = plain(text);
    text.rsplit_once('\n').is_some_and(|(above, last)| last.starts_with(SEAL) && plain(&sealed(above)) == text)
}

pub struct Shared {
    /// Its name beside the launcher, where an update leaves it alone (`recovery::players`).
    local: &'static str,
    /// Its name in the repository.
    name: &'static str,
    built_in: &'static str,
    /// The revision of a text this launcher can go by.
    revision: fn(&str) -> Option<u32>,
}

pub static RATINGS: Shared = Shared {
    local: "LumeVista.ratings.json",
    name: "system-ratings.json",
    built_in: include_str!("../data/system-ratings.json"),
    revision: crate::ratings::revision_of,
};
pub static PRESETS: Shared = Shared {
    local: "LumeVista.presets.json",
    name: "presets.json",
    built_in: include_str!("../data/presets.json"),
    revision: crate::profiles::revision_of,
};
static ALL: [&Shared; 2] = [&RATINGS, &PRESETS];

const AT: &str = "https://raw.githubusercontent.com/gabztoo/LumeGX-RDNA1/main/apps/larp-launcher/data";
/// More than either will ever be.
const MOST: u64 = 1 << 20;
const EVERY: Duration = Duration::from_secs(24 * 3600);

/// The folder the local files are in; none in the tests, which go by what is built in.
static DIR: OnceLock<PathBuf> = OnceLock::new();

impl Shared {
    /// The local file and its revision, if it can be gone by.
    fn local(&self, dir: &Path) -> Option<(String, u32)> {
        let path = dir.join(self.local);
        let small = std::fs::metadata(&path).is_ok_and(|m| m.len() <= MOST);
        let text = small.then(|| std::fs::read_to_string(&path).ok()).flatten()?;
        // (Notepad's mark at the start.)
        let text = text.trim_start_matches('\u{feff}').to_owned();
        let revision = (self.revision)(&text)?;
        Some((text, revision))
    }

    fn text_in(&self, dir: Option<&Path>) -> String {
        dir.and_then(|d| self.local(d)).map_or_else(|| self.built_in.to_owned(), |(text, _)| text)
    }

    /// The text to go by.
    pub fn text(&self) -> String {
        self.text_in(DIR.get().map(PathBuf::as_path))
    }

    /// `text` as the local file, if there is none, or one of a lower revision that nobody changed. (One of the
    /// launcher's that this launcher cannot go by gives way to what is newer than the copy built in.)
    fn put(&self, dir: &Path, text: &str) -> bool {
        let Some(new) = (self.revision)(text) else { return false };
        let path = dir.join(self.local);
        if path.exists() && !std::fs::read_to_string(&path).is_ok_and(|t| untouched(&t)) {
            return false;
        }
        let least = match self.local(dir) {
            Some((_, revision)) => revision,
            None if path.exists() => (self.revision)(self.built_in).unwrap_or(0),
            None => 0,
        };
        new > least && crate::paths::write_whole(&path, sealed(text)).is_ok()
    }
}

/// From here on the files in `dir` go before those built in.
pub fn go_by(dir: &Path) {
    let _ = DIR.set(dir.to_owned());
}

/// The local files that are missing, or older than this launcher's own.
pub fn lay_down(dir: &Path) {
    for file in ALL {
        file.put(dir, file.built_in);
    }
}

fn fetch_with(dir: &Path, get: impl Fn(&str) -> Option<String>) {
    for file in ALL {
        if let Some(text) = get(&format!("{AT}/{}", file.name)).filter(|t| t.len() as u64 <= MOST) {
            file.put(dir, &text);
        }
    }
}

/// Looks for newer ones, unless it did within the day. (On a thread: it waits for the answers.)
pub fn fetch(dir: &Path) {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed() < EVERY) {
            return;
        }
        *last = Some(Instant::now());
    }
    fetch_with(dir, |url| larp_net::text(url).ok());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(file: &Shared, revision: u32) -> String {
        let own = (file.revision)(file.built_in).unwrap();
        let text = file.built_in.replacen(&format!("\"revision\": {own}"), &format!("\"revision\": {revision}"), 1);
        assert_eq!((file.revision)(&text), Some(revision));
        text
    }

    #[test]
    fn the_local_file_goes_first_and_a_newer_one_replaces_only_the_launchers_own() {
        let dir = std::env::temp_dir().join(format!("lumegx-shared-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for file in ALL {
            let own = (file.revision)(file.built_in).unwrap();
            let path = dir.join(file.local);
            let read = || std::fs::read_to_string(&path).unwrap();
            let get = |got: Option<String>| fetch_with(&dir, |url| got.clone().filter(|_| url.ends_with(&format!("/{}", file.name))));
            // (Laid down with the one before.)
            let _ = std::fs::remove_file(&path);
            // None there: the one built in, which is then laid down.
            assert_eq!(file.text_in(Some(&dir)), file.built_in);
            lay_down(&dir);
            assert_eq!(read(), sealed(file.built_in));
            assert_eq!(data_of(&read()), data_of(&sealed(file.built_in)));
            // A newer one from the repository is written over it; an older, a broken and none are not.
            let newer = at(file, own + 2);
            get(None);
            get(Some("404: Not Found".to_owned()));
            assert_eq!(read(), sealed(file.built_in));
            // (Saved again by an editor that ends lines its own way, it is still as it was.)
            std::fs::write(&path, format!("\u{feff}{}", read().replace('\r', "").replace('\n', "\r\n"))).unwrap();
            for got in [newer.clone(), at(file, own + 1), newer[..newer.len() / 2].to_owned()] {
                get(Some(got));
                assert_eq!(read(), sealed(&newer));
            }
            lay_down(&dir);
            assert_eq!(file.text_in(Some(&dir)), sealed(&newer));
            // Changed by hand, with the revision raised or not, or made by hand whole: it counts and stays.
            for mine in [format!("# Mine\n{}", read()), sealed(&newer).replacen(&format!("\"revision\": {}", own + 2), &format!("\"revision\": {}", own + 3), 1), newer.clone()] {
                std::fs::write(&path, &mine).unwrap();
                lay_down(&dir);
                get(Some(at(file, own + 9)));
                assert_eq!(read(), mine);
                assert_eq!(file.text_in(Some(&dir)), mine);
            }
            // One that cannot be read is not gone by, and is left for whoever changed it.
            std::fs::write(&path, "{ half").unwrap();
            lay_down(&dir);
            get(Some(at(file, own + 9)));
            assert_eq!((read().as_str(), file.text_in(Some(&dir)).as_str()), ("{ half", file.built_in));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Each says at its top what it is for, and the day of its last change.
    #[test]
    fn each_says_that_it_matters_and_when_it_was_changed() {
        for file in ALL {
            let said: serde_json::Value = serde_json::from_str(&data_of(file.built_in)).unwrap();
            let top: Vec<_> = file.built_in.lines().take_while(|l| l.starts_with('#')).collect();
            assert!(top.iter().any(|l| l.contains("IMPORTANT: the LumeGX launcher reads this file")), "{}", file.name);
            assert!(top.iter().any(|l| l.contains("work in progress")), "{}", file.name);
            let day = said["updated"].as_str().unwrap();
            assert!(day.len() == 10 && day.split('-').map(|n| n.parse::<u32>().unwrap()).count() == 3, "{day}");
        }
    }
}
