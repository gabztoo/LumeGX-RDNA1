//! Compiled pipelines kept on disk: what the driver made of a set of modules and its state, under a hash of exactly
//! those. The driver keeps such a cache too, but by the path of the program, and its compiler's memory stays with the
//! process; a pipeline from here does not go to the compiler at all.
//!
//! One file a driver version, only ever added to: a record is its key, the driver's own key, the bytes and a check of
//! them. A run ended in the middle of a record leaves a tail that the next one cuts off. One process at a time adds;
//! others read.
//!
//! With early keys ([`keep_by_early_key`]) there is a second file beside it, of another form ([`log`]): it also keeps what
//! became of the title's programs, so that a pipeline is found before anything is translated, and it has a limit. The
//! first file is then only read, where the second does not have a pipeline yet. Neither is ever deleted here.

pub mod log;

use std::collections::HashMap;
use std::fs::File;
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};

use crate::Device;
use crate::ffi::PbKey;
use self::log::{Kind, Log};

const MAGIC: [u8; 8] = *b"lgxpipe1";
/// Mark, key, the driver's key and its size, the bytes' count and check.
const HEAD: usize = 4 + 32 + 4 + 32 + 4 + 8;
const MARK: u32 = 0x4550_4950;
/// Past any pipeline: a count over it is a damaged record.
const MOST: u32 = 256 << 20;

const SHARE_READ: u32 = 1;
const SHARE_WRITE: u32 = 2;

pub type Key = [u8; 32];

pub struct Store {
    file: File,
    /// Where the next record goes; None: another process adds.
    end: Option<Mutex<u64>>,
    at: RwLock<HashMap<Key, (u64, u32)>>,
    pub found: AtomicU64,
    pub added: AtomicU64,
}

static STORE: OnceLock<Option<Store>> = OnceLock::new();
static LOG: OnceLock<Log> = OnceLock::new();
/// The first form's file, where the second is in use.
static OLDER: OnceLock<PathBuf> = OnceLock::new();

/// The bytes the second file is brought back under when a run opens it. (The 17,958 pipelines a full start makes take
/// about 260 MB at the 14.6 KB each has in the first file.)
const LIMIT: u64 = 1 << 30;

/// The driver's version and its cache's id: what it compiled for one it does not take for another.
fn driver_name(dev: &Device) -> String {
    let id: String = dev.caps.cache_uuid.iter().map(|b| format!("{b:02x}")).collect();
    format!("{:08x}-{id}", dev.caps.driver_version)
}

/// What [`keep_by_early_key`] found.
pub struct Opened {
    pub links: usize,
    pub pipelines: usize,
    /// Whether this process adds (false: another one does).
    pub writes: bool,
    pub bytes: u64,
    /// The other files in the folder with their sizes, the first form's among them: they stay until the user deletes
    /// them.
    pub others: Vec<(String, u64)>,
}

/// Keeps the pipelines of `dev` and the links to them in `dir` from now on, in the second form ([`log`]).
pub fn keep_by_early_key(dev: &Device, dir: &Path) -> std::io::Result<Opened> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(format!("{}.kept", driver_name(dev)));
    let days = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() / 86_400);
    let log = Log::open(&path, LIMIT, days as u32)?;
    let mut others = Vec::new();
    for f in std::fs::read_dir(dir)?.flatten() {
        let name = f.path();
        if name.file_stem() != path.file_stem() || name.extension().is_some_and(|e| e == "pipelines") {
            others.push((f.file_name().to_string_lossy().into_owned(), f.metadata().map_or(0, |m| m.len())));
        }
    }
    let opened = Opened { links: log.count(Kind::Link), pipelines: log.count(Kind::Pipeline), writes: log.writes(), bytes: std::fs::metadata(&path)?.len(), others };
    let _ = OLDER.set(path.with_extension("pipelines"));
    let _ = LOG.set(log);
    Ok(opened)
}

/// The second form's file, where it is in use.
pub fn log() -> Option<&'static Log> {
    LOG.get()
}

/// The first form's file beside it, to read from: opened when first asked for, as a start that finds everything in the
/// second never needs it.
pub(crate) fn older() -> Option<&'static Store> {
    static S: OnceLock<Option<Store>> = OnceLock::new();
    S.get_or_init(|| Store::open_to_read(OLDER.get()?).ok()).as_ref()
}

/// A pipeline's data in the second form: the driver's key and its size, then the bytes.
impl Log {
    pub(crate) fn pipeline(&self, key: &Key) -> Option<(PbKey, Vec<u8>)> {
        let mut head = self.get(Kind::Pipeline, key)?;
        let data = (head.len() >= 36).then(|| head.split_off(36))?;
        let mut theirs = PbKey { key_size: word(&head, 0), ..Default::default() };
        theirs.key.copy_from_slice(&head[4..]);
        Some((theirs, data))
    }

    pub(crate) fn put_pipeline(&self, key: &Key, theirs: &PbKey, data: &[u8]) {
        let mut b = Vec::with_capacity(36 + data.len());
        b.extend(theirs.key_size.to_le_bytes());
        b.extend(theirs.key);
        b.extend(data);
        self.put(Kind::Pipeline, key, b);
    }
}

/// Keeps the pipelines of `dev` in `dir` from now on; how many are there already.
pub fn keep_in(dev: &Device, dir: &Path) -> std::io::Result<usize> {
    std::fs::create_dir_all(dir)?;
    let store = Store::open(&dir.join(format!("{}.pipelines", driver_name(dev))))?;
    let n = store.at.read().unwrap_or_else(|e| e.into_inner()).len();
    let _ = STORE.set(Some(store));
    Ok(n)
}

pub fn store() -> Option<&'static Store> {
    STORE.get()?.as_ref()
}

fn check(data: &[u8]) -> [u8; 8] {
    blake3::hash(data).as_bytes()[..8].try_into().unwrap()
}

fn word(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

/// The key and size of the record at `at` of a file of `len` bytes, if a whole one is there.
fn head_at(file: &File, at: u64, len: u64) -> std::io::Result<Option<(Key, u32)>> {
    let mut head = [0; HEAD];
    if at + HEAD as u64 > len || file.seek_read(&mut head, at)? != HEAD || word(&head, 0) != MARK {
        return Ok(None);
    }
    let size = word(&head, 72);
    let whole = size <= MOST && at + HEAD as u64 + u64::from(size) <= len;
    Ok(whole.then(|| (head[4..36].try_into().unwrap(), size)))
}

/// Where the first whole record from `from` on begins whose data is undamaged (its mark may be in another's data).
fn next_record(file: &File, mut from: u64, len: u64) -> std::io::Result<Option<u64>> {
    let mut b = vec![0; 1 << 20];
    while from + HEAD as u64 <= len {
        let n = file.seek_read(&mut b, from)?;
        for i in b[..n].windows(4).enumerate().filter(|(_, w)| *w == MARK.to_le_bytes()).map(|(i, _)| i as u64) {
            if let Some((_, size)) = head_at(file, from + i, len)? {
                let mut record = vec![0; HEAD + size as usize];
                let mut got = 0;
                while got < record.len() {
                    match file.seek_read(&mut record[got..], from + i + got as u64)? {
                        0 => break,
                        n => got += n,
                    }
                }
                if got == record.len() && record[76..84] == check(&record[HEAD..]) {
                    return Ok(Some(from + i));
                }
            }
        }
        if n < 4 {
            break;
        }
        from += n as u64 - 3;
    }
    Ok(None)
}

impl Store {
    pub fn open(path: &Path) -> std::io::Result<Store> {
        // (Others may read it meanwhile, not write.)
        let own = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).share_mode(SHARE_READ).open(path);
        match own.and_then(|f| Store::of(f, true)) {
            Ok(s) => Ok(s),
            Err(e) => {
                tracing::info!(error = %e, "lgx: the pipeline store is only read this time");
                Store::open_to_read(path)
            }
        }
    }

    /// The file at `path` as it is; nothing is added to it.
    pub fn open_to_read(path: &Path) -> std::io::Result<Store> {
        Store::of(std::fs::OpenOptions::new().read(true).share_mode(SHARE_READ | SHARE_WRITE).open(path)?, false)
    }

    fn of(file: File, adds: bool) -> std::io::Result<Store> {
        let len = file.metadata()?.len();
        let mut at = HashMap::new();
        let mut magic = [0; 8];
        let mut end = MAGIC.len() as u64;
        // (A read that fails is an error, not a file of another form: that one is begun anew.)
        if file.seek_read(&mut magic, 0)? == 8 && magic == MAGIC {
            loop {
                if let Some((key, size)) = head_at(&file, end, len)? {
                    at.insert(key, (end, size));
                    end += HEAD as u64 + u64::from(size);
                } else if let Some(next) = next_record(&file, end + 1, len)? {
                    tracing::warn!(at = end, lost = next - end, "lgx: a damaged stretch in the pipeline store is passed over");
                    end = next;
                } else {
                    break;
                }
            }
        } else if adds {
            file.set_len(0)?;
            file.seek_write(&MAGIC, 0)?;
        }
        if adds {
            file.set_len(end)?;
        }
        Ok(Store { file, end: adds.then(|| Mutex::new(end)), at: RwLock::new(at), found: AtomicU64::new(0), added: AtomicU64::new(0) })
    }

    /// The driver's key and bytes kept under `key`; None too if they are damaged.
    pub fn get(&self, key: &Key) -> Option<(PbKey, Vec<u8>)> {
        let (at, size) = *self.at.read().unwrap_or_else(|e| e.into_inner()).get(key)?;
        let mut b = vec![0; HEAD + size as usize];
        let mut got = 0;
        while got < b.len() {
            got += self.file.seek_read(&mut b[got..], at + got as u64).ok().filter(|&n| n > 0)?;
        }
        let data = b.split_off(HEAD);
        if b[4..36] != *key || b[76..84] != check(&data) {
            self.forget(key);
            return None;
        }
        let mut theirs = PbKey { key_size: word(&b, 36), ..Default::default() };
        theirs.key.copy_from_slice(&b[40..72]);
        self.found.fetch_add(1, Ordering::Relaxed);
        Some((theirs, data))
    }

    /// `key` is not to be found any more (the driver refused what is kept, or it is damaged): it is added again.
    pub fn forget(&self, key: &Key) {
        self.at.write().unwrap_or_else(|e| e.into_inner()).remove(key);
    }

    pub fn put(&self, key: &Key, theirs: &PbKey, data: &[u8]) {
        let Some(end) = &self.end else { return };
        if data.len() > MOST as usize || self.at.read().unwrap_or_else(|e| e.into_inner()).contains_key(key) {
            return;
        }
        let mut b = Vec::with_capacity(HEAD + data.len());
        b.extend(MARK.to_le_bytes());
        b.extend(key);
        b.extend(theirs.key_size.to_le_bytes());
        b.extend(theirs.key);
        b.extend((data.len() as u32).to_le_bytes());
        b.extend(check(data));
        b.extend(data);
        let mut end = end.lock().unwrap_or_else(|e| e.into_inner());
        let mut put = 0;
        while put < b.len() {
            match self.file.seek_write(&b[put..], *end + put as u64) {
                Ok(n) if n > 0 => put += n,
                // (A full disk: the next record goes over this one.)
                _ => return,
            }
        }
        self.at.write().unwrap_or_else(|e| e.into_inner()).insert(*key, (*end, data.len() as u32));
        *end += b.len() as u64;
        self.added.fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_come_back_and_a_torn_or_damaged_one_does_not() {
        let dir = std::env::temp_dir().join(format!("lgx-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.pipelines");
        let _ = std::fs::remove_file(&path);
        let theirs = PbKey { key_size: 20, key: [7; 32], ..Default::default() };
        let (a, b, c) = ([1; 32], [2; 32], [3; 32]);
        {
            let s = Store::open(&path).unwrap();
            assert!(s.get(&a).is_none());
            s.put(&a, &theirs, b"first");
            s.put(&b, &theirs, &[9; 5000]);
            assert_eq!(s.get(&a).unwrap().1, b"first");
            // Another at the same time reads what is there and adds nothing.
            let other = Store::open(&path).unwrap();
            other.put(&c, &theirs, b"third");
            assert!(other.get(&b).is_some() && other.get(&c).is_none());
        }
        // Ended in the middle of the second record.
        let len = std::fs::metadata(&path).unwrap().len();
        File::options().write(true).open(&path).unwrap().set_len(len - 10).unwrap();
        {
            let s = Store::open(&path).unwrap();
            assert!(s.get(&b).is_none());
            s.put(&c, &theirs, b"third");
        }
        {
            let s = Store::open(&path).unwrap();
            let (k, data) = s.get(&c).unwrap();
            assert_eq!((k.key_size, k.key, &data[..], &s.get(&a).unwrap().1[..]), (20, [7; 32], &b"third"[..], &b"first"[..]));
        }
        // The head of the first record damaged: those behind it are still found.
        File::options().write(true).open(&path).unwrap().seek_write(b"X", 8).unwrap();
        {
            let s = Store::open(&path).unwrap();
            assert!(s.get(&a).is_none() && s.get(&c).unwrap().1 == b"third");
        }
        File::options().write(true).open(&path).unwrap().seek_write(&MARK.to_le_bytes()[..1], 8).unwrap();
        // A byte of the first record's data changed: it is not given, and can be added again.
        File::options().write(true).open(&path).unwrap().seek_write(b"X", 8 + HEAD as u64).unwrap();
        let s = Store::open(&path).unwrap();
        assert!(s.get(&a).is_none());
        s.put(&a, &theirs, b"first");
        assert_eq!(s.get(&a).unwrap().1, b"first");
        drop(s);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
