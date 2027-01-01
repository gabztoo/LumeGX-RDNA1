//! One file of records of two kinds, under 32-byte keys: compiled pipelines, and links, which say what became of the
//! title's programs without their being translated again ([`super::keep_by_early_key`]). Only ever added to while it is
//! open; what was used least recently leaves it when a run opens it and finds it past its limit.
//!
//! ```text
//! header: "lgxkept1", the place of the newest index (0: none), a check of both
//! record: mark, kind, key, size, day of last use, a check of all that and of the data (64 bytes), then the data
//! index:  a record whose data is every other record's key, place, size, kind and day of last use
//! ```
//!
//! Opened, the newest index is read and only the records behind it are walked; with none, or a damaged one, all are.
//! A record cut short by the end of a run ends the walk and is cut off. A damaged one is found when it is read, and is
//! then as if it were not there.
//!
//! One process writes: the one that holds `<name>.lock`, which it does for as long as it runs. Its records go through
//! one thread, so those who make pipelines do not wait for the disk unless they are [`QUEUED`] records ahead of it.

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use super::Key;

const MAGIC: [u8; 8] = *b"lgxkept1";
const HEADER: usize = 24;
/// "KEPT".
const MARK: u32 = 0x5450_454B;
const HEAD: usize = 64;
/// Past any record: a size over it is damage.
const MOST: u32 = 256 << 20;
/// A record in an index.
const ROW: usize = 32 + 8 + 4 + 4 + 4;
const QUEUED: usize = 1024;
/// With nothing to write for so long, an index is written if it is worth it.
const IDLE: Duration = Duration::from_secs(10);
/// Bytes nothing refers to any more that are let lie, even if they are most of the file.
const SLACK: u64 = 64 << 20;

const SHARE_READ: u32 = 1;
const SHARE_WRITE: u32 = 2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Pipeline = 1,
    Link = 2,
    Index = 3,
}

impl Kind {
    fn of(n: u32) -> Option<Kind> {
        [Kind::Pipeline, Kind::Link, Kind::Index].into_iter().find(|&k| k as u32 == n)
    }
}

#[derive(Clone, Copy)]
struct Entry {
    at: u64,
    size: u32,
    kind: Kind,
    /// Of its last use, counted from 1970.
    day: u32,
}

impl Entry {
    fn len(&self) -> u64 {
        HEAD as u64 + u64::from(self.size)
    }
}

/// What a file holds: the newest record of every key, where the next one goes, and how many no index knows.
struct Held {
    at: HashMap<Key, Entry>,
    end: u64,
    unindexed: usize,
}

impl Held {
    fn live(&self) -> u64 {
        self.at.values().map(Entry::len).sum()
    }

    /// Whether the file is due to be written anew.
    fn crowded(&self, limit: u64) -> bool {
        let dead = self.end - HEADER as u64 - self.live();
        self.end > limit || (dead > SLACK && dead > self.end / 2)
    }
}

enum Job {
    Put(Kind, Key, Vec<u8>),
    /// Answered when all that was put before is written, with an index.
    Settle(Sender<()>),
}

pub struct Log {
    shared: Arc<Shared>,
    /// None: another process writes.
    jobs: Option<SyncSender<Job>>,
    writer: Option<JoinHandle<()>>,
}

struct Shared {
    file: File,
    at: RwLock<HashMap<Key, Entry>>,
    today: u32,
    limit: u64,
    /// Entries whose day no index on disk has.
    aged: AtomicUsize,
    full: AtomicBool,
    found: AtomicU64,
    added: AtomicU64,
    /// Held open for the life of the writer.
    _lock: Option<File>,
}

fn word(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

fn long(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

fn read_at(file: &File, b: &mut [u8], at: u64) -> io::Result<()> {
    let mut got = 0;
    while got < b.len() {
        match file.seek_read(&mut b[got..], at + got as u64)? {
            0 => return Err(ErrorKind::UnexpectedEof.into()),
            n => got += n,
        }
    }
    Ok(())
}

fn write_at(file: &File, b: &[u8], at: u64) -> io::Result<()> {
    let mut put = 0;
    while put < b.len() {
        match file.seek_write(&b[put..], at + put as u64)? {
            0 => return Err(ErrorKind::WriteZero.into()),
            n => put += n,
        }
    }
    Ok(())
}

fn header(index: u64) -> [u8; HEADER] {
    let mut b = [0; HEADER];
    b[..8].copy_from_slice(&MAGIC);
    b[8..16].copy_from_slice(&index.to_le_bytes());
    let check = blake3::hash(&b[..16]);
    b[16..].copy_from_slice(&check.as_bytes()[..8]);
    b
}

fn check(head: &[u8], data: &[u8]) -> [u8; 16] {
    let mut h = blake3::Hasher::new();
    h.update(head);
    h.update(data);
    h.finalize().as_bytes()[..16].try_into().unwrap()
}

fn record(kind: Kind, key: &Key, day: u32, data: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(HEAD + data.len());
    b.extend(MARK.to_le_bytes());
    b.extend((kind as u32).to_le_bytes());
    b.extend(key);
    b.extend((data.len() as u32).to_le_bytes());
    b.extend(day.to_le_bytes());
    let check = check(&b, data);
    b.extend(check);
    b.extend(data);
    b
}

/// The data of the record at `at`, if it is whole and is `key`'s.
fn data_of(file: &File, key: &Key, e: &Entry) -> Option<Vec<u8>> {
    let mut head = vec![0; HEAD + e.size as usize];
    read_at(file, &mut head, e.at).ok()?;
    let data = head.split_off(HEAD);
    let ours = word(&head, 0) == MARK && word(&head, 4) == e.kind as u32 && head[8..40] == *key && word(&head, 40) == e.size;
    (ours && head[48..64] == check(&head[..48], &data)).then_some(data)
}

fn open_file(path: &Path, writes: bool) -> io::Result<File> {
    if writes {
        return OpenOptions::new().read(true).write(true).create(true).truncate(false).share_mode(SHARE_READ).open(path);
    }
    OpenOptions::new().read(true).share_mode(SHARE_READ | SHARE_WRITE).open(path)
}

/// What the newest index says, if there is one and it is whole.
fn indexed(file: &File, header_bytes: &[u8; HEADER], len: u64) -> Option<Held> {
    let at = long(header_bytes, 8);
    if at < HEADER as u64 || *header_bytes != header(at) {
        return None;
    }
    let mut head = [0; HEAD];
    read_at(file, &mut head, at).ok()?;
    let e = Entry { at, size: word(&head, 40), kind: Kind::Index, day: 0 };
    if e.size > MOST || at + e.len() > len {
        return None;
    }
    let data = data_of(file, &[0; 32], &e)?;
    let mut held = HashMap::with_capacity(data.len() / ROW);
    for r in data.chunks_exact(ROW) {
        let e = Entry { at: long(r, 32), size: word(r, 40), kind: Kind::of(word(r, 44))?, day: word(r, 48) };
        if e.at + e.len() > at {
            return None;
        }
        held.insert(r[..32].try_into().unwrap(), e);
    }
    Some(Held { at: held, end: at + e.len(), unindexed: 0 })
}

fn held(file: &File, len: u64) -> io::Result<Held> {
    let mut h = [0; HEADER];
    read_at(file, &mut h, 0)?;
    if h[..8] != MAGIC {
        return Err(io::Error::new(ErrorKind::InvalidData, "not a file of ours, or its start is damaged; it is left as it is"));
    }
    let mut held = indexed(file, &h, len).unwrap_or_else(|| Held { at: HashMap::new(), end: HEADER as u64, unindexed: 0 });
    let mut head = [0; HEAD];
    while held.end + HEAD as u64 <= len {
        read_at(file, &mut head, held.end)?;
        let Some(kind) = Kind::of(word(&head, 4)).filter(|_| word(&head, 0) == MARK) else { break };
        let e = Entry { at: held.end, size: word(&head, 40), kind, day: word(&head, 44) };
        if e.size > MOST || e.at + e.len() > len {
            break;
        }
        if kind != Kind::Index {
            held.at.insert(head[8..40].try_into().unwrap(), e);
            held.unindexed += 1;
        }
        held.end += e.len();
    }
    Ok(held)
}

/// A new file at `new` with the records of `old` used last, `room` bytes of them at most (links before pipelines of the
/// same day: they are small, and nothing is found without them).
fn copied(file: &File, old: &Held, new: &Path, room: u64) -> io::Result<Held> {
    let mut kept: Vec<(&Key, &Entry)> = old.at.iter().collect();
    kept.sort_unstable_by_key(|(_, e)| (Reverse(e.day), e.kind != Kind::Link, Reverse(e.at)));
    let mut left = room;
    kept.retain(|(_, e)| {
        let fits = e.len() <= left;
        left -= if fits { e.len() } else { 0 };
        fits
    });
    kept.sort_unstable_by_key(|(_, e)| e.at);
    let mut out = io::BufWriter::new(File::create(new)?);
    out.write_all(&header(0))?;
    let mut held = Held { at: HashMap::with_capacity(kept.len()), end: HEADER as u64, unindexed: 0 };
    for (key, e) in kept {
        // (A damaged one stays behind.)
        let Some(data) = data_of(file, key, e) else { continue };
        out.write_all(&record(e.kind, key, e.day, &data))?;
        held.at.insert(*key, Entry { at: held.end, ..*e });
        held.end += e.len();
        held.unindexed += 1;
    }
    out.into_inner()?.sync_all()?;
    Ok(held)
}

/// The file at `path` written anew. Whatever fails, the old one stays in use. Only for the holder of the lock.
fn compacted(path: &Path, file: File, old: Held, limit: u64) -> io::Result<(File, Held)> {
    let new = path.with_extension("new");
    let made = copied(&file, &old, &new, limit / 4 * 3);
    // (An open file cannot be replaced. Another process that reads it keeps it too.)
    drop(file);
    let made = made.and_then(|held| std::fs::rename(&new, path).map(|()| held));
    let file = open_file(path, true)?;
    match made {
        Ok(held) => {
            tracing::info!(from_mb = old.end >> 20, to_mb = held.end >> 20, records_before = old.at.len(), records = held.at.len(), "lgx store: written anew with what was used last");
            Ok((file, held))
        }
        Err(e) => {
            tracing::warn!(mb = old.end >> 20, "lgx store: past its limit, but not written anew: {e}");
            // (Our own unfinished copy.)
            let _ = std::fs::remove_file(&new);
            Ok((file, old))
        }
    }
}

thread_local! {
    /// The records asked for on this thread while [`asked_of`] runs.
    static ASKED: RefCell<Option<Vec<(Kind, Key)>>> = const { RefCell::new(None) };
}

/// What `f` returns, and the records it asked for on this thread with [`Log::get`], there or not, in order.
pub fn asked_of<R>(f: impl FnOnce() -> R) -> (R, Vec<(Kind, Key)>) {
    ASKED.set(Some(Vec::new()));
    let r = f();
    (r, ASKED.take().unwrap_or_default())
}

impl Log {
    /// The file at `path`, made if there is none. `limit`: the bytes over which it is written anew when it is opened;
    /// a run adds nothing past twice that. `today`: days since 1970.
    pub fn open(path: &Path, limit: u64, today: u32) -> io::Result<Log> {
        let lock = OpenOptions::new().write(true).create(true).truncate(false).share_mode(0).open(path.with_extension("lock")).ok();
        let mut file = open_file(path, lock.is_some())?;
        let mut len = file.metadata()?.len();
        if lock.is_some() && len < HEADER as u64 {
            // New, or its first writer ended before the header was whole.
            write_at(&file, &header(0), 0)?;
            len = HEADER as u64;
        }
        let mut had = held(&file, len)?;
        if lock.is_some() {
            if had.end < len {
                tracing::info!(bytes = len - had.end, "lgx store: its end was not whole; cut off");
                file.set_len(had.end)?;
            }
            if had.crowded(limit) {
                (file, had) = compacted(path, file, had, limit)?;
            }
        }
        let writes = lock.is_some();
        let shared = Arc::new(Shared {
            file,
            at: RwLock::new(had.at),
            today,
            limit,
            aged: AtomicUsize::new(0),
            full: AtomicBool::new(false),
            found: AtomicU64::new(0),
            added: AtomicU64::new(0),
            _lock: lock,
        });
        let (mut jobs, mut writer) = (None, None);
        if writes {
            let (to, from) = sync_channel(QUEUED);
            let its = shared.clone();
            writer = Some(std::thread::Builder::new().name("lgx store".into()).spawn(move || its.write(&from, had.end, had.unindexed))?);
            jobs = Some(to);
        }
        Ok(Log { shared, jobs, writer })
    }

    /// The data of kind `kind` kept under `key`. It counts as used today.
    pub fn get(&self, kind: Kind, key: &Key) -> Option<Vec<u8>> {
        ASKED.with_borrow_mut(|asked| {
            if let Some(asked) = asked {
                asked.push((kind, *key));
            }
        });
        let s = &self.shared;
        let e = *s.entries().get(key).filter(|e| e.kind == kind)?;
        let Some(data) = data_of(&s.file, key, &e) else {
            self.forget(key);
            return None;
        };
        s.used(key, &e);
        s.found.fetch_add(1, Ordering::Relaxed);
        Some(data)
    }

    /// Whether data of kind `kind` is kept under `key`, without reading it. It counts as used today.
    pub fn has(&self, kind: Kind, key: &Key) -> bool {
        let s = &self.shared;
        let e = s.entries().get(key).filter(|e| e.kind == kind).copied();
        if let Some(e) = &e {
            s.used(key, e);
        }
        e.is_some()
    }

    /// Keeps `data` under `key`: a pipeline if there is none, a link in place of the one before. It is found from when
    /// it is written, a moment later.
    pub fn put(&self, kind: Kind, key: &Key, data: Vec<u8>) {
        if let Some(jobs) = self.jobs.as_ref().filter(|_| data.len() <= MOST as usize) {
            let _ = jobs.send(Job::Put(kind, *key, data));
        }
    }

    /// `key` is not to be found any more, and may be put again.
    pub fn forget(&self, key: &Key) {
        self.shared.entries_mut().remove(key);
    }

    /// Waits until all that was put is written, with an index: for a clean end. (Without one the next start walks the
    /// records behind the last index.)
    pub fn settle(&self) {
        let (done, wait) = channel();
        if self.jobs.as_ref().is_some_and(|j| j.send(Job::Settle(done)).is_ok()) {
            let _ = wait.recv();
        }
    }

    /// Whether this process adds to it.
    pub fn writes(&self) -> bool {
        self.jobs.is_some()
    }

    /// Records of `kind`.
    pub fn count(&self, kind: Kind) -> usize {
        self.shared.entries().values().filter(|e| e.kind == kind).count()
    }

    /// Records found and added since it was opened.
    pub fn counts(&self) -> (u64, u64) {
        (self.shared.found.load(Ordering::Relaxed), self.shared.added.load(Ordering::Relaxed))
    }
}

impl Drop for Log {
    fn drop(&mut self) {
        // The writer ends when nobody can ask it for more.
        self.jobs = None;
        if let Some(w) = self.writer.take() {
            let _ = w.join();
        }
    }
}

impl Shared {
    fn entries(&self) -> RwLockReadGuard<'_, HashMap<Key, Entry>> {
        self.at.read().unwrap_or_else(|e| e.into_inner())
    }

    fn entries_mut(&self) -> RwLockWriteGuard<'_, HashMap<Key, Entry>> {
        self.at.write().unwrap_or_else(|e| e.into_inner())
    }

    /// `key`, which has the entry `e`, is used today.
    fn used(&self, key: &Key, e: &Entry) {
        if e.day < self.today
            && let Some(e) = self.entries_mut().get_mut(key)
        {
            e.day = self.today;
            self.aged.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// The writer's thread: `end` is where the next record goes, `new` how many records no index has.
    fn write(&self, jobs: &Receiver<Job>, mut end: u64, mut new: usize) {
        // What no index on disk has.
        let changed = |new: usize| new + self.aged.load(Ordering::Relaxed);
        loop {
            match jobs.recv_timeout(IDLE) {
                Ok(Job::Put(kind, key, data)) => new += usize::from(self.add(&mut end, kind, &key, &data)),
                Ok(Job::Settle(done)) => {
                    if changed(new) > 0 && self.index(&mut end) {
                        new = 0;
                    }
                    let _ = done.send(());
                }
                // (An index is as long as all entries: written for an eighth of them or more, the indexes of a run
                // stay in proportion to what it changed.)
                Err(RecvTimeoutError::Timeout) => {
                    if changed(new) >= 64 && changed(new) * 8 >= self.entries().len() && self.index(&mut end) {
                        new = 0;
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    if changed(new) > 0 {
                        self.index(&mut end);
                    }
                    return;
                }
            }
        }
    }

    /// Whether `more` bytes at `end` are within what a run may add.
    fn room(&self, end: u64, more: usize) -> bool {
        let fits = end + more as u64 <= self.limit.saturating_mul(2);
        if !fits && !self.full.swap(true, Ordering::Relaxed) {
            tracing::warn!(mb = end >> 20, "lgx store: twice its limit; nothing more is kept in this run");
        }
        fits
    }

    fn add(&self, end: &mut u64, kind: Kind, key: &Key, data: &[u8]) -> bool {
        if kind == Kind::Pipeline && self.entries().contains_key(key) {
            return false;
        }
        let b = record(kind, key, self.today, data);
        // (A full disk: the next record goes over this one.)
        if !self.room(*end, b.len()) || write_at(&self.file, &b, *end).is_err() {
            return false;
        }
        self.entries_mut().insert(*key, Entry { at: *end, size: data.len() as u32, kind, day: self.today });
        *end += b.len() as u64;
        self.added.fetch_add(1, Ordering::Relaxed);
        true
    }

    /// Writes an index, then where it is. If a run ends between the two, the one before still holds.
    fn index(&self, end: &mut u64) -> bool {
        let aged = self.aged.swap(0, Ordering::Relaxed);
        let mut data = Vec::new();
        for (key, e) in self.entries().iter() {
            data.extend(key);
            data.extend(e.at.to_le_bytes());
            data.extend(e.size.to_le_bytes());
            data.extend((e.kind as u32).to_le_bytes());
            data.extend(e.day.to_le_bytes());
        }
        let b = record(Kind::Index, &[0; 32], self.today, &data);
        let written = self.room(*end, b.len()) && write_at(&self.file, &b, *end).is_ok() && write_at(&self.file, &header(*end), 0).is_ok();
        if written {
            *end += b.len() as u64;
        } else {
            self.aged.fetch_add(aged, Ordering::Relaxed);
        }
        written
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: u64 = 1 << 30;

    /// A folder of its own per test, gone with it.
    struct Dir(std::path::PathBuf);

    impl Dir {
        fn new(tag: &str) -> Dir {
            let dir = std::env::temp_dir().join(format!("lgx-log-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Dir(dir)
        }

        fn file(&self) -> std::path::PathBuf {
            self.0.join("t.kept")
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn key(n: u8) -> Key {
        [n; 32]
    }

    /// Two pipelines and a link; the bytes of the file, and where its records begin.
    fn three(path: &Path) -> (Vec<u8>, Vec<usize>) {
        let log = Log::open(path, ALL, 100).unwrap();
        log.put(Kind::Pipeline, &key(1), vec![1; 300]);
        log.put(Kind::Link, &key(2), vec![2; 40]);
        log.put(Kind::Pipeline, &key(3), vec![3; 90]);
        drop(log);
        let bytes = std::fs::read(path).unwrap();
        let mut at = vec![HEADER];
        while *at.last().unwrap() < bytes.len() {
            let last = *at.last().unwrap();
            at.push(last + HEAD + word(&bytes, last + 40) as usize);
        }
        // (The fourth is the index of the clean end.)
        assert_eq!((at.len(), word(&bytes, at[3] + 4)), (5, Kind::Index as u32));
        (bytes, at)
    }

    fn found(log: &Log) -> [bool; 3] {
        [(Kind::Pipeline, 1, 300), (Kind::Link, 2, 40), (Kind::Pipeline, 3, 90)].map(|(kind, n, size)| match log.get(kind, &key(n)) {
            Some(data) => {
                assert_eq!(data, vec![n; size]);
                true
            }
            None => false,
        })
    }

    #[test]
    fn a_file_cut_anywhere_in_its_last_record_has_all_the_others() {
        let dir = Dir::new("cut");
        let (bytes, at) = three(&dir.file());
        // Cut in the index, whose place the header names: the records are walked.
        for cut in at[3]..at[4] {
            std::fs::write(dir.file(), &bytes[..cut]).unwrap();
            assert_eq!(found(&Log::open(&dir.file(), ALL, 100).unwrap()), [true; 3], "cut at {cut}");
        }
        // Cut in the last pipeline: it is gone, can be added again, and then all are there.
        for cut in at[2]..at[3] {
            std::fs::write(dir.file(), &bytes[..cut]).unwrap();
            let log = Log::open(&dir.file(), ALL, 100).unwrap();
            assert_eq!(found(&log), [true, true, false], "cut at {cut}");
            log.put(Kind::Pipeline, &key(3), vec![3; 90]);
            drop(log);
            assert_eq!(found(&Log::open(&dir.file(), ALL, 100).unwrap()), [true; 3], "cut at {cut}, then added");
        }
    }

    #[test]
    fn a_damaged_byte_loses_its_record_and_no_other() {
        let dir = Dir::new("damage");
        let (bytes, at) = three(&dir.file());
        // Every byte of the link in the middle, its head too: the index still leads to the ones after it.
        for k in at[1]..at[2] {
            let mut b = bytes.clone();
            b[k] ^= 0x10;
            std::fs::write(dir.file(), &b).unwrap();
            let log = Log::open(&dir.file(), ALL, 100).unwrap();
            assert_eq!(found(&log), [true, false, true], "byte {k}");
        }
        // Every byte of the index and of what the header says of it: nothing is lost.
        for k in (8..HEADER).chain(at[3]..at[4]) {
            let mut b = bytes.clone();
            b[k] ^= 0x10;
            std::fs::write(dir.file(), &b).unwrap();
            assert_eq!(found(&Log::open(&dir.file(), ALL, 100).unwrap()), [true; 3], "byte {k}");
        }
        // A start that is not ours: refused, and left as it is.
        std::fs::write(dir.file(), b"something else, 24 bytes and more").unwrap();
        assert!(Log::open(&dir.file(), ALL, 100).is_err());
        assert_eq!(std::fs::read(dir.file()).unwrap(), b"something else, 24 bytes and more");
    }

    #[test]
    fn records_behind_the_index_are_found_and_the_newest_link_counts() {
        let dir = Dir::new("behind");
        {
            let log = Log::open(&dir.file(), ALL, 100).unwrap();
            log.put(Kind::Link, &key(1), b"old".to_vec());
            log.settle();
            log.put(Kind::Link, &key(1), b"new".to_vec());
            log.put(Kind::Pipeline, &key(2), b"first".to_vec());
            log.put(Kind::Pipeline, &key(2), b"second".to_vec());
            log.settle();
            // (A pipeline is not written twice.)
            assert_eq!(log.counts().1, 3);
        }
        let bytes = std::fs::read(dir.file()).unwrap();
        // Without the newest index: the header names the first one again.
        let mut b = bytes.clone();
        let first = HEADER + HEAD + 3;
        b[..HEADER].copy_from_slice(&header(first as u64));
        for file in [bytes, b] {
            std::fs::write(dir.file(), file).unwrap();
            let log = Log::open(&dir.file(), ALL, 100).unwrap();
            assert_eq!((log.get(Kind::Link, &key(1)).unwrap(), log.get(Kind::Pipeline, &key(2)).unwrap()), (b"new".to_vec(), b"first".to_vec()));
            // Under a key of the other kind there is nothing.
            assert!(log.get(Kind::Pipeline, &key(1)).is_none());
        }
    }

    /// What was asked for is told whether it was there or not; a look whether it is there counts as a use and is not told.
    #[test]
    fn what_is_asked_for_is_told_and_a_look_is_a_use() {
        let dir = Dir::new("asked");
        let log = Log::open(&dir.file(), ALL, 100).unwrap();
        log.put(Kind::Link, &key(1), b"one".to_vec());
        log.settle();
        drop(log);
        let log = Log::open(&dir.file(), ALL, 105).unwrap();
        let (there, asked) = asked_of(|| {
            assert!(log.has(Kind::Link, &key(1)) && !log.has(Kind::Pipeline, &key(1)) && !log.has(Kind::Link, &key(2)));
            [log.get(Kind::Pipeline, &key(2)).is_some(), log.get(Kind::Link, &key(1)).is_some()]
        });
        assert_eq!((there, asked), ([false, true], vec![(Kind::Pipeline, key(2)), (Kind::Link, key(1))]));
        assert_eq!(log.shared.entries()[&key(1)].day, 105);
        _ = log.get(Kind::Link, &key(1));
        assert!(asked_of(|| ()).1.is_empty());
    }

    #[test]
    fn past_its_limit_the_records_used_last_stay() {
        let dir = Dir::new("limit");
        let with = |day: u32, limit: u64, work: &dyn Fn(&Log)| {
            let log = Log::open(&dir.file(), limit, day).unwrap();
            work(&log);
        };
        with(100, ALL, &|log| (0..20).for_each(|n| log.put(Kind::Pipeline, &key(n), vec![n; 1000])));
        // Five days later six of them are used, by a run that only reads them.
        with(105, ALL, &|log| (4..10).for_each(|n| assert!(log.get(Kind::Pipeline, &key(n)).is_some())));
        // Room for three quarters of 10,000: six records of 1,064 bytes and one of the older ones, the newest.
        with(106, 10_000, &|log| {
            let left: Vec<u8> = (0..20).filter(|&n| log.get(Kind::Pipeline, &key(n)).is_some()).collect();
            assert_eq!(left, [4, 5, 6, 7, 8, 9, 19]);
        });
        assert!(std::fs::metadata(dir.file()).unwrap().len() < 10_000 && !dir.file().with_extension("new").exists());
        // A run adds no more than twice the limit.
        with(106, 10_000, &|log| (30..60).for_each(|n| log.put(Kind::Pipeline, &key(n), vec![n; 1000])));
        assert!(std::fs::metadata(dir.file()).unwrap().len() <= 20_000);
    }

    #[test]
    fn one_process_writes_and_others_read() {
        let dir = Dir::new("two");
        let log = Log::open(&dir.file(), ALL, 100).unwrap();
        log.put(Kind::Link, &key(1), b"one".to_vec());
        log.settle();
        // (Past its limit too: the one that only reads never writes it anew.)
        let other = Log::open(&dir.file(), 1, 101).unwrap();
        assert!(log.writes() && !other.writes());
        other.put(Kind::Link, &key(2), b"two".to_vec());
        other.settle();
        assert_eq!((other.get(Kind::Link, &key(1)), other.get(Kind::Link, &key(2))), (Some(b"one".to_vec()), None));
        assert!(log.get(Kind::Link, &key(2)).is_none());
    }
}
