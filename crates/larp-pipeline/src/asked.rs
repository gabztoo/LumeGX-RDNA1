//! The keys a program asked its cache for, kept beside the entries, so that a later version can tell
//! what an earlier one left behind.
//!
//! An entry's name is a hash and says nothing of who reads it. The first start of a new program looks
//! at every pipeline the title made before, and so asks for all it can use; later starts pass over
//! most of them and ask for few. So the list grows over the starts of one program and is never made
//! anew: one file for each program, named by its size and date.
//!
//! Nothing reads the list yet and nothing is deleted by it. Whoever will delete by it takes only
//! entries that are older than the installed program's list and not in it, and keeps all of them where
//! - there is no list of that program, or it does not begin with [`TAG`], or it holds [`NOT_ALL`];
//! - that program's list of made pipelines (`made-pipelines-*.bin`) is not there, or is older than this
//!   list's beginning, which its head tells: then no start has looked at everything since.
//!
//! What it cannot tell: an entry made for a second card, or for an option that changes the keys, is
//! not in the list until that card or option was used with this program. Such an entry looks dead and
//! is not: that clean-up must ask how sure it is of the card and the options, and keep what is in doubt.
//!
//! **To be mended before anything is deleted by it:** two games on one cache write one list, and each
//! cuts it at the end it read earlier (`append`), so that one's last keys can be lost to the other's
//! without a word in the list. It must first be safe for two (a lock on the file, or a list for each
//! process), or say that it lacks some.
//!
//! Bounded: [`MOST`] keys a list (4 MB), and [`LISTS`] lists, the ones written last. A list that goes
//! costs nothing: without it all entries are kept.

use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use crate::CacheKey;

/// The file: this and the time it was begun (seconds since 1970, 8 bytes, then 8 of nothing); then the
/// first 16 bytes of each key, in the order they were first asked for.
const TAG: &[u8; 16] = b"LGX asked keys 1";
const HEAD: usize = 32;
const KEY: usize = 16;
/// In place of a key: the list lacks some, for it was full or its file was damaged.
const NOT_ALL: [u8; KEY] = [0xff; KEY];
/// Keys in a list: a program asks for some 40,000 with one card and one set of options.
const MOST: usize = 1 << 18;
/// Lists kept, this program's among them.
const LISTS: usize = 8;

#[derive(Debug, Default)]
struct Keys {
    all: HashSet<[u8; KEY]>,
    /// Those the file may lack.
    new: Vec<[u8; KEY]>,
    /// The file was read.
    read: bool,
    /// The file is full: nothing more is noted.
    full: bool,
}

#[derive(Debug)]
pub(crate) struct Asked {
    file: Option<PathBuf>,
    keys: Mutex<Keys>,
}

static OPENED: Mutex<Weak<Asked>> = Mutex::new(Weak::new());

/// Appends what the program's cache was asked for since the last call to its list. For a thread that
/// writes: the makers of entries only note their keys.
pub fn save_asked() {
    let asked = OPENED.lock().unwrap_or_else(|e| e.into_inner()).upgrade();
    if let Some(Err(e)) = asked.map(|a| a.save()) {
        tracing::debug!(error = %e, "cache: the list of the keys asked for is not written");
    }
}

/// This program's name for its list: its size and when it was written.
fn program() -> Option<String> {
    let about = std::fs::metadata(std::env::current_exe().ok()?).ok()?;
    let written = about.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some(format!("asked-{:x}-{written:x}.keys", about.len()))
}

impl Asked {
    pub(crate) fn at(file: Option<PathBuf>) -> Arc<Asked> {
        Arc::new(Asked { file, keys: Mutex::default() })
    }

    /// The list of the cache at `root`, which [`save_asked`] writes from now on.
    pub(crate) fn opened(root: &Path) -> Arc<Asked> {
        let asked = Asked::at(program().map(|name| root.join(name)));
        *OPENED.lock().unwrap_or_else(|e| e.into_inner()) = Arc::downgrade(&asked);
        asked
    }

    pub(crate) fn note(&self, key: &CacheKey) {
        if self.file.is_none() {
            return;
        }
        let mut short = [0; KEY];
        short.copy_from_slice(&key.bytes()[..KEY]);
        let mut keys = self.keys.lock().unwrap_or_else(|e| e.into_inner());
        if keys.full || keys.all.len() > MOST {
            return;
        }
        // (The one past the bound says that it was reached.)
        let short = if keys.all.len() == MOST && !keys.all.contains(&short) { NOT_ALL } else { short };
        if keys.all.insert(short) {
            keys.new.push(short);
        }
    }

    pub(crate) fn save(&self) -> std::io::Result<()> {
        let Some(file) = &self.file else { return Ok(()) };
        let (new, first) = {
            let mut keys = self.keys.lock().unwrap_or_else(|e| e.into_inner());
            if keys.new.is_empty() {
                return Ok(());
            }
            (std::mem::take(&mut keys.new), !std::mem::replace(&mut keys.read, true))
        };
        let written = self.append(file, &new, first);
        if written.is_err() {
            // For the next time, which looks at the file again.
            let mut keys = self.keys.lock().unwrap_or_else(|e| e.into_inner());
            keys.new.extend(new);
            keys.read = false;
        }
        written
    }

    fn append(&self, file: &Path, new: &[[u8; KEY]], first: bool) -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(file)?;
        let mut there = HashSet::new();
        let mut end = f.seek(SeekFrom::End(0))?;
        // (Not one of ours, or larger than one can be: begun anew, and it says that it lacks some.)
        let mut lacks = false;
        if first && end > 0 {
            let most = (HEAD + (MOST + 1) * KEY) as u64;
            let mut bytes = Vec::new();
            f.seek(SeekFrom::Start(0))?;
            (&mut f).take(most + KEY as u64).read_to_end(&mut bytes)?;
            let kept = keys_in(&bytes).filter(|_| end < most + KEY as u64);
            lacks = kept.is_none();
            end = kept.map_or(0, |keys| (HEAD + keys.len() * KEY) as u64);
            there.extend(kept.unwrap_or_default());
        }
        let mut out = Vec::new();
        if end == 0 {
            let now = std::time::UNIX_EPOCH.elapsed().map_or(0, |t| t.as_secs());
            out.extend(TAG);
            out.extend(now.to_le_bytes());
            out.resize(HEAD, 0);
            if lacks {
                out.extend(NOT_ALL);
                there.insert(NOT_ALL);
            }
            drop_old_lists(file);
        }
        // The bound is the file's too: the starts of one program may each ask for others.
        let mut room = MOST.saturating_sub((end as usize + out.len()).saturating_sub(HEAD) / KEY);
        let mut full = false;
        for key in new.iter().filter(|k| !there.contains(*k)) {
            if room == 0 {
                if !there.contains(&NOT_ALL) {
                    out.extend(NOT_ALL);
                }
                full = true;
                break;
            }
            out.extend(key);
            room -= 1;
        }
        // (From here on the program notes nothing more.)
        if full {
            self.keys.lock().unwrap_or_else(|e| e.into_inner()).full = true;
        }
        // (A key a kill cut short is written over.)
        f.set_len(end)?;
        f.seek(SeekFrom::Start(end))?;
        f.write_all(&out)
    }
}

/// The whole keys of a list; none for a file that is no list.
fn keys_in(bytes: &[u8]) -> Option<&[[u8; KEY]]> {
    bytes.starts_with(TAG).then(|| bytes.get(HEAD..)).flatten().map(|keys| keys.as_chunks().0)
}

/// Whether `name` is a list's, as [`program`] gives them.
fn is_list(name: &str) -> bool {
    let hex = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit());
    name.strip_prefix("asked-")
        .and_then(|rest| rest.strip_suffix(".keys"))
        .and_then(|rest| rest.split_once('-'))
        .is_some_and(|(size, date)| hex(size) && hex(date))
}

/// Before a list is begun at `new`: of the others beside it the oldest go, so that [`LISTS`] are left.
fn drop_old_lists(new: &Path) {
    let Some(entries) = new.parent().and_then(|dir| std::fs::read_dir(dir).ok()) else { return };
    let mut others: Vec<_> = entries
        .flatten()
        .filter(|e| e.path() != new && e.file_name().to_str().is_some_and(is_list) && e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    others.sort();
    let over = others.len().saturating_sub(LISTS - 1);
    for (_, path) in &others[..over] {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u32) -> CacheKey {
        struct Of;
        impl crate::Converter for Of {
            fn id(&self) -> &'static str {
                "test.asked"
            }
            fn version(&self) -> u32 {
                1
            }
            fn convert(&self, _: &[u8]) -> anyhow::Result<Vec<u8>> {
                unreachable!()
            }
        }
        CacheKey::new(&Of, &n.to_le_bytes())
    }

    fn short(n: u32) -> [u8; KEY] {
        key(n).bytes()[..KEY].try_into().unwrap()
    }

    #[test]
    fn the_list_grows_over_the_starts_and_names_each_key_once() {
        let file = std::env::temp_dir().join(format!("larp-asked-{}.keys", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let list = || keys_in(&std::fs::read(&file).unwrap()).unwrap().to_vec();
        let first = Asked::at(Some(file.clone()));
        first.save().unwrap();
        assert!(!file.exists(), "nothing asked, nothing written");
        let _ = [1, 2, 1, 3].map(|n| first.note(&key(n)));
        first.save().unwrap();
        first.note(&key(2));
        first.save().unwrap();
        first.note(&key(4));
        first.save().unwrap();
        assert_eq!(list(), [1, 2, 3, 4].map(short));
        // The next start asks for a part of them and for one more; the last run was killed in a write.
        let mut torn = std::fs::read(&file).unwrap();
        torn.extend([7; 5]);
        std::fs::write(&file, torn).unwrap();
        let next = Asked::at(Some(file.clone()));
        let _ = [3, 5].map(|n| next.note(&key(n)));
        next.save().unwrap();
        assert_eq!(list(), [1, 2, 3, 4, 5].map(short));
        assert_eq!(std::fs::metadata(&file).unwrap().len(), 32 + 5 * 16);
        // A file that is none is made anew, and says that it lacks what was in it.
        std::fs::write(&file, b"something else").unwrap();
        let other = Asked::at(Some(file.clone()));
        other.note(&key(9));
        other.save().unwrap();
        assert_eq!(list(), [NOT_ALL, short(9)]);
        // One that cannot be written keeps its keys for the next time.
        let held = Asked::at(Some(file.join("no folder")));
        held.note(&key(1));
        assert!(held.save().is_err() && held.save().is_err());
        assert_eq!(held.keys.lock().unwrap().new.len(), 1);
        let _ = std::fs::remove_file(&file);
        assert!(program().is_some_and(|name| name.starts_with("asked-") && name.ends_with(".keys")));
    }

    #[test]
    fn a_list_ends_at_its_bound_and_says_so() {
        let file = std::env::temp_dir().join(format!("larp-asked-full-{}.keys", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let length = |keys: usize| (HEAD + keys * KEY) as u64;
        let asked = Asked::at(Some(file.clone()));
        (0..MOST as u32 - 1).for_each(|n| asked.note(&key(n)));
        asked.save().unwrap();
        assert_eq!(std::fs::metadata(&file).unwrap().len(), length(MOST - 1));
        // A later start asks for three others: one has room.
        let next = Asked::at(Some(file.clone()));
        let _ = [1, 2, 3].map(|n| next.note(&key(u32::MAX - n)));
        next.save().unwrap();
        let bytes = std::fs::read(&file).unwrap();
        assert_eq!(keys_in(&bytes).unwrap()[MOST - 1..], [short(u32::MAX - 1), NOT_ALL]);
        for n in 4..9 {
            next.note(&key(u32::MAX - n));
            next.save().unwrap();
            let again = Asked::at(Some(file.clone()));
            again.note(&key(u32::MAX - n));
            again.save().unwrap();
        }
        assert_eq!(std::fs::metadata(&file).unwrap().len(), length(MOST + 1), "and it grows no more");
        // All in one start: the memory ends there too.
        let one = Asked::at(Some(file.clone()));
        (0..MOST as u32 + 1_000).for_each(|n| one.note(&key(n)));
        let keys = one.keys.lock().unwrap();
        assert_eq!((keys.all.len(), keys.new.last()), (MOST + 1, Some(&NOT_ALL)));
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn only_the_last_lists_are_kept_and_nothing_else_goes() {
        let dir = std::env::temp_dir().join(format!("larp-asked-lists-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let at = |path: &Path, secs| {
            std::fs::write(path, b"x").unwrap();
            let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
            std::fs::File::options().write(true).open(path).unwrap().set_modified(time).unwrap();
        };
        (0..20).for_each(|n| at(&dir.join(format!("asked-{n:x}-5f.keys")), 1_000 + n));
        let stay = ["asked-.keys", "asked-1.keys", "asked-1-xyz.keys", "asked-1-2.txt", "no-live-quads-learned.txt"];
        let _ = stay.map(|name| at(&dir.join(name), 1));
        let mine = Asked::at(Some(dir.join("asked-abc-def.keys")));
        mine.note(&key(1));
        mine.save().unwrap();
        let mut names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        let mut expected: Vec<_> = (13..20).map(|n| format!("asked-{n:x}-5f.keys")).chain(stay.map(str::to_owned)).collect();
        expected.push("asked-abc-def.keys".to_owned());
        expected.sort();
        assert_eq!(names, expected);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "a bench: prints times"]
    fn what_noting_a_key_costs() {
        let keys: Vec<CacheKey> = (0..60_000).map(key).collect();
        for _ in 0..3 {
            let asked = Asked::at(Some(PathBuf::from("unused")));
            let began = std::time::Instant::now();
            keys.iter().for_each(|k| asked.note(k));
            println!("60,000 keys noted: {:?}", began.elapsed());
        }
    }
}
