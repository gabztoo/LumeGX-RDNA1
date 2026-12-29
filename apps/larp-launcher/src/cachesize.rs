//! How large the shader cache is, told without looking at all of it, and the translations of older
//! versions taken out of it.
//!
//! A cache holds hundreds of thousands of files, on some PCs millions: adding them all up took a
//! minute, and the window stood still for it. The files lie in 256 folders by the first byte of a
//! hash, so each folder is a fair sample of all. [`measured`] reads some of them, spread over the
//! whole range (a clean-up that was stopped leaves the first ones emptier than the last), and takes
//! that for the rest. It runs on a thread of its own, for a few seconds at most.
//!
//! [`remove_old`] deletes only what no card and no option makes this version read
//! (`larp_core::shaderage`), so that no start has to make anything again for it.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant, UNIX_EPOCH};

use larp_core::shaderage::SINCE;

/// The folders of a hash's first byte.
const FOLDERS: usize = 256;
/// Read of them: at least so many, then more until so many files were seen, and no more than that.
const LEAST: usize = 8;
const ENOUGH: usize = 3_000;
const MOST: usize = 64;
/// Files looked at in a folder that is not one of those.
const LISTED: usize = 5_000;
/// The longest a measurement may take in all. (The caller's thread may stand longer in a single call
/// where a drive wakes up; nobody waits for it.)
const TIME: Duration = Duration::from_secs(4);

/// A file (`plain`) or something else in a folder, as the folder's own list tells it: nothing is opened.
pub struct Entry {
    pub name: String,
    pub plain: bool,
    /// A folder, and no link to one.
    pub folder: bool,
    pub bytes: u64,
    /// Seconds since 1970 at which it was last written.
    pub written: u64,
}

/// Where the folders are read: the drive, or a test's made-up one.
pub trait Disk {
    /// `see` is given what `folder` holds until it says to stop; false where there is no such folder.
    fn list(&self, folder: &Path, see: &mut dyn FnMut(Entry) -> bool) -> bool;
    /// Whether `folder` is one, and no link to another.
    fn is_folder(&self, folder: &Path) -> bool;
    fn delete(&self, file: &Path) -> bool;
}

pub struct Drive;

impl Disk for Drive {
    fn list(&self, folder: &Path, see: &mut dyn FnMut(Entry) -> bool) -> bool {
        let Ok(entries) = std::fs::read_dir(folder) else { return false };
        for e in entries.flatten() {
            // (On Windows both come with the list.)
            let (Ok(kind), Ok(about)) = (e.file_type(), e.metadata()) else { continue };
            let written = about.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(u64::MAX, |t| t.as_secs());
            let name = e.file_name().to_string_lossy().into_owned();
            if !see(Entry { name, plain: kind.is_file(), folder: kind.is_dir(), bytes: about.len(), written }) {
                break;
            }
        }
        true
    }

    fn is_folder(&self, folder: &Path) -> bool {
        std::fs::symlink_metadata(folder).is_ok_and(|m| m.is_dir())
    }

    fn delete(&self, file: &Path) -> bool {
        std::fs::remove_file(file).is_ok()
    }
}

/// What the cache takes on the drive, about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Size {
    pub all: u64,
    /// Of it the translations no version since the present epoch reads. Not all that is dead: what 1.0.14
    /// and later versions left behind has the same epoch and is not told apart.
    pub old: u64,
}

const GB: u64 = 1 << 30;

impl Size {
    /// Whether Status speaks of it. One set of a version takes 0.5 to 0.9 GB with its pipelines: two
    /// old ones are worth a word, one where the drive is short of room (`free`), and any cache that
    /// is many times what one version needs.
    pub fn worth_a_word(&self, free: Option<u64>) -> bool {
        self.old >= 2 * GB || (self.old >= GB / 2 && free.is_some_and(|f| f < 20 * GB)) || self.all >= 8 * GB
    }

    /// Whether there is enough of the old to offer its removal alone.
    pub fn has_old(&self) -> bool {
        self.old >= GB / 16
    }
}

/// `bytes` in GB, with one digit behind the point.
pub fn gb(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / GB as f64)
}

/// A file's room on the drive: whole clusters of 4 KB.
fn room(bytes: u64) -> u64 {
    bytes.next_multiple_of(4096)
}

/// The name of folder `n`.
fn folder_name(n: usize) -> String {
    format!("{n:02x}")
}

/// Whether `e` is a kept translation that this version cannot read: a file whose name is the rest of
/// a hash, as the layer names them, written before [`SINCE`]. Anything else stays.
fn is_old(e: &Entry) -> bool {
    e.plain && e.written < SINCE && e.name.len() == 62 && e.name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The folders under `root` named by a hash's first byte, from some of them; none where it was stopped
/// before one was read.
fn sampled(disk: &dyn Disk, root: &Path, stop: &dyn Fn() -> bool) -> Option<Size> {
    let (mut sum, mut files, mut read) = (Size::default(), 0usize, 0usize);
    while read < MOST && (read < LEAST || files < ENOUGH) {
        // 00, 80, 40, c0, 20...: evenly over the whole however many are read.
        let folder = root.join(folder_name(usize::from((read as u8).reverse_bits())));
        let (mut here, mut seen, mut whole) = (Size::default(), 0usize, !stop());
        if whole {
            disk.list(&folder, &mut |e| {
                seen += 1;
                if seen.is_multiple_of(256) && stop() {
                    whole = false;
                }
                if e.plain {
                    here.all += room(e.bytes);
                    here.old += if is_old(&e) { room(e.bytes) } else { 0 };
                }
                whole
            });
        }
        // (One read in part is no sample.)
        if !whole {
            break;
        }
        sum.all += here.all;
        sum.old += here.old;
        files += seen;
        read += 1;
    }
    let of = |sum: u64| (u128::from(sum) * FOLDERS as u128 / read as u128) as u64;
    (read > 0).then(|| Size { all: of(sum.all), old: of(sum.old) })
}

/// The files of `folder` itself, and its folders; no further than [`LISTED`] of them.
fn listed(disk: &dyn Disk, folder: &Path, stop: &dyn Fn() -> bool) -> (u64, Vec<String>) {
    let (mut bytes, mut folders, mut seen) = (0, Vec::new(), 0);
    disk.list(folder, &mut |e| {
        seen += 1;
        if e.plain {
            bytes += room(e.bytes);
        } else if e.folder {
            folders.push(e.name);
        }
        seen < LISTED && !(seen.is_multiple_of(256) && stop())
    });
    (bytes, folders)
}

/// Whether a look begun now is to end: by `stop`, or after [`TIME`].
pub fn ends_with(stop: &AtomicBool) -> impl Fn() -> bool {
    let began = Instant::now();
    move || stop.load(Relaxed) || began.elapsed() > TIME
}

#[cfg(test)]
fn measure(disk: &dyn Disk, cache: &Path, stop: &AtomicBool) -> Option<Size> {
    measured(disk, cache, &ends_with(stop))
}

/// About what `cache` takes; none where `stop` ([`ends_with`]) came first, so also where the drive was
/// too slow to tell.
pub fn measured(disk: &dyn Disk, cache: &Path, stop: &dyn Fn() -> bool) -> Option<Size> {
    let shaders = cache.join("shaders");
    let mut size = sampled(disk, &shaders, stop)?;
    size.all += listed(disk, &shaders, stop).0;
    // The pipelines' lists, and a folder of blobs for each kind of host: one small file a pipeline.
    let pipelines = cache.join("pipelines");
    let (bytes, folders) = listed(disk, &pipelines, stop);
    size.all += bytes;
    for name in folders {
        let folder = pipelines.join(&name);
        size.all += listed(disk, &folder, stop).0;
        if name.starts_with("blobs") {
            size.all += sampled(disk, &folder, stop)?.all;
        }
    }
    // A few large files each.
    for name in ["dstorage", "images"] {
        size.all += listed(disk, &cache.join(name), stop).0;
    }
    (!stop()).then_some(size)
}

/// What [`remove_old`] did, counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Removed {
    pub files: u64,
    pub bytes: u64,
    /// Not deleted: another program holds it.
    pub held: u64,
    /// Ended before all folders were seen.
    pub stopped: bool,
}

/// Deletes the translations in `cache` that this version cannot read, until `stop`, which is asked
/// before every file: each goes alone, so what is left is a whole cache at any moment. `told` hears
/// the number deleted so far.
pub fn remove_old(disk: &dyn Disk, cache: &Path, stop: &dyn Fn() -> bool, told: &dyn Fn(u64)) -> Removed {
    let mut done = Removed::default();
    let shaders = cache.join("shaders");
    for n in 0..FOLDERS {
        let folder = shaders.join(folder_name(n));
        // (A link leads to where something else may lie.)
        if !disk.is_folder(&folder) {
            continue;
        }
        let mut old = Vec::new();
        let mut stopped = stop();
        if !stopped {
            disk.list(&folder, &mut |e| {
                if is_old(&e) {
                    old.push((e.name, e.bytes));
                }
                true
            });
        }
        for (name, bytes) in old {
            stopped = stopped || stop();
            if stopped {
                break;
            }
            if disk.delete(&folder.join(name)) {
                done.files += 1;
                done.bytes += room(bytes);
                if done.files.is_multiple_of(500) {
                    told(done.files);
                }
            } else {
                done.held += 1;
            }
        }
        if stopped {
            done.stopped = true;
            break;
        }
    }
    told(done.files);
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    static NEVER: AtomicBool = AtomicBool::new(false);

    /// A cache that is only told of: `files(folder, i)` is the `i`th file of a folder, made as it is asked for.
    struct Told<F> {
        files: F,
        seen: Cell<u64>,
        folders: Cell<u64>,
    }

    impl<F: Fn(&str, usize) -> Option<Entry>> Told<F> {
        fn new(files: F) -> Self {
            Told { files, seen: Cell::new(0), folders: Cell::new(0) }
        }
    }

    impl<F: Fn(&str, usize) -> Option<Entry>> Disk for Told<F> {
        fn list(&self, folder: &Path, see: &mut dyn FnMut(Entry) -> bool) -> bool {
            self.folders.set(self.folders.get() + 1);
            let name = folder.to_string_lossy().replace('\\', "/");
            for i in 0.. {
                let Some(e) = (self.files)(&name, i) else { break };
                self.seen.set(self.seen.get() + 1);
                if !see(e) {
                    break;
                }
            }
            true
        }
        fn is_folder(&self, _: &Path) -> bool {
            true
        }
        fn delete(&self, _: &Path) -> bool {
            unreachable!("a measurement deletes nothing")
        }
    }

    fn mixed(n: u64) -> u64 {
        let mut x = n.wrapping_add(0x9E37_79B9_7F4A_7C15);
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        x ^ (x >> 31)
    }

    fn entry(name: String, bytes: u64, written: u64) -> Entry {
        Entry { name, plain: true, folder: false, bytes, written }
    }

    /// The `i`th file of folder `n`: sizes from 2 KB to some 200, most of them small, as translations are.
    fn translation(n: u64, i: usize, old_of_ten: u64) -> Entry {
        let r = mixed(n << 32 | i as u64);
        let bytes = 2_000 + (r % 1000) * (r >> 10 & 0xff) * (r >> 20 & 0xff) / 330;
        entry(format!("{r:062x}"), bytes, if r >> 40 & 0xffff < old_of_ten * 6_553 { SINCE - 1 } else { SINCE })
    }

    /// Of a path `c/shaders/xx`, the folder's number.
    fn shaders(path: &str) -> Option<u64> {
        path.strip_prefix("c/shaders/").and_then(|x| u64::from_str_radix(x, 16).ok())
    }

    fn near(a: u64, b: u64, percent: u64) -> bool {
        a.abs_diff(b) * 100 <= b * percent
    }

    #[test]
    fn some_folders_tell_the_size_of_all() {
        // From one set (some 100 files in a folder) to a PC with fifty.
        for each in [100usize, 500, 5_000] {
            let disk = Told::new(|path: &str, i| shaders(path).filter(|_| i < each).map(|n| translation(n, i, 7)));
            let (mut all, mut old) = (0, 0);
            for n in 0..256 {
                for i in 0..each {
                    let e = translation(n, i, 7);
                    all += room(e.bytes);
                    old += if is_old(&e) { room(e.bytes) } else { 0 };
                }
            }
            let size = measure(&disk, Path::new("c"), &NEVER).unwrap();
            assert!(near(size.all, all, 8) && near(size.old, old, 10), "{each}: {size:?} of {all}, {old}");
            assert!(disk.seen.get() <= (each * LEAST).max(ENOUGH + each) as u64 && disk.folders.get() < 80, "{} files", disk.seen.get());
        }
    }

    #[test]
    fn a_cache_whose_first_half_was_emptied_is_not_told_by_its_first_folders() {
        let each = |n: u64| if n < 128 { 50 } else { 1_000 };
        let disk = Told::new(|path: &str, i| shaders(path).filter(|&n| i < each(n)).map(|_| entry("x".into(), 4096, SINCE)));
        let size = measure(&disk, Path::new("c"), &NEVER).unwrap();
        assert!(near(size.all, 128 * 1_050 * 4096, 10), "{size:?}");
    }

    #[test]
    fn millions_of_names_and_a_folder_without_end_are_looked_at_in_bounds() {
        // Fifty million in all: eight folders are read, and no more.
        let disk = Told::new(|path: &str, i| shaders(path).filter(|_| i < 200_000).map(|_| entry(String::new(), 1, SINCE)));
        let began = Instant::now();
        let size = measure(&disk, Path::new("c"), &NEVER);
        assert!(disk.seen.get() <= 8 * 200_000 && began.elapsed() < TIME + Duration::from_secs(2));
        assert!(size.is_none_or(|s| s.all == 256 * 200_000 * 4096), "{size:?}");
        // One that never ends: given up in time, and nothing told.
        let disk = Told::new(|path: &str, _| shaders(path).map(|_| entry(String::new(), 1, SINCE)));
        let began = Instant::now();
        assert_eq!(measure(&disk, Path::new("c"), &NEVER), None);
        assert!(began.elapsed() < TIME + Duration::from_secs(2));
        // And one outside those folders is read to its bound.
        let disk = Told::new(|path: &str, _| (path == "c/dstorage").then(|| entry(String::new(), 4096, 0)));
        assert_eq!(measure(&disk, Path::new("c"), &NEVER), Some(Size { all: LISTED as u64 * 4096, old: 0 }));
    }

    #[test]
    fn a_closed_window_ends_it() {
        let stop = AtomicBool::new(false);
        let disk = Told::new(|path: &str, i| {
            stop.store(i > 1_000, Relaxed);
            shaders(path).map(|_| entry(String::new(), 1, 0))
        });
        assert_eq!(measure(&disk, Path::new("c"), &stop), None);
        assert!(disk.seen.get() < 2_000);
    }

    #[test]
    fn the_blobs_of_pipelines_and_the_large_files_count_too() {
        let disk = Told::new(|path: &str, i| {
            let folder = |name: &str| Entry { name: name.into(), plain: false, folder: true, bytes: 0, written: 0 };
            match path {
                "c/pipelines" => [folder("blobs"), folder("ours"), entry("created-shaders.bin".into(), 200 << 20, 0)].into_iter().nth(i),
                "c/pipelines/ours" => (i < 3).then(|| entry("a".into(), 4096, 0)),
                "c/dstorage" => (i < 1).then(|| entry("data.bin".into(), 3 << 30, 0)),
                p if p.starts_with("c/pipelines/blobs/") => (i < 400).then(|| entry("b".into(), 900, 0)),
                _ => None,
            }
        });
        let size = measure(&disk, Path::new("c"), &NEVER).unwrap();
        assert_eq!(size, Size { all: (200 << 20) + 3 * 4096 + (3 << 30) + 256 * 400 * 4096, old: 0 }, "a blob of any age is not called old");
    }

    #[test]
    fn status_speaks_of_it_only_where_it_is_worth_it() {
        let size = |all, old| Size { all, old };
        assert!(!size(3 * GB, GB).worth_a_word(Some(100 * GB)) && !size(3 * GB, GB).worth_a_word(None));
        assert!(size(3 * GB, GB).worth_a_word(Some(10 * GB)) && !size(3 * GB, 0).worth_a_word(Some(GB)));
        assert!(size(3 * GB, 2 * GB).worth_a_word(None) && size(8 * GB, 0).worth_a_word(None));
        assert_eq!((gb(GB / 2), gb(12 * GB + GB / 5)), ("0.5".to_owned(), "12.2".to_owned()));
    }

    /// A folder of its own on the drive, gone at the end.
    struct Made(PathBuf);
    impl Made {
        fn new(name: &str) -> Made {
            let dir = std::env::temp_dir().join(format!("larp-cache-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Made(dir)
        }
        fn put(&self, file: &str, written: u64) {
            let path = self.0.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"some bytes").unwrap();
            std::fs::File::options().write(true).open(&path).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(written)).unwrap();
        }
        fn files(&self) -> BTreeSet<String> {
            fn walk(top: &Path, dir: &Path, out: &mut BTreeSet<String>) {
                for e in std::fs::read_dir(dir).unwrap().flatten() {
                    if e.file_type().unwrap().is_dir() {
                        walk(top, &e.path(), out);
                    } else {
                        out.insert(e.path().strip_prefix(top).unwrap().to_string_lossy().replace('\\', "/"));
                    }
                }
            }
            let mut out = BTreeSet::new();
            walk(&self.0, &self.0, &mut out);
            out
        }
    }
    impl Drop for Made {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn key(n: u64) -> String {
        format!("{n:062x}")
    }

    #[test]
    fn only_translations_from_before_the_present_translator_go() {
        let made = Made::new("old");
        let stay = [
            (format!("shaders/00/{}", key(1)), SINCE),
            (format!("shaders/ff/{}", key(2)), SINCE + 1_000_000),
            // Not named as the layer names them, however old.
            (format!("shaders/00/{}", &key(3)[1..]), 0),
            (format!("shaders/00/{}", key(0xabc).to_uppercase()), 0),
            ("shaders/00/.tmp-1-2".to_owned(), 0),
            ("shaders/00/notes.txt".to_owned(), 0),
            // Not where they lie.
            (format!("shaders/{}", key(4)), 0),
            (format!("shaders/0/{}", key(4)), 0),
            (format!("shaders/zz/{}", key(4)), 0),
            (format!("shaders/00/deeper/{}", key(4)), 0),
            ("shaders/no-live-quads-learned.txt".to_owned(), 0),
            ("shaders/stale-translations-0123.txt".to_owned(), 0),
            (format!("pipelines/blobs/00/{}", key(5)), 0),
            ("pipelines/created-shaders.bin".to_owned(), 0),
        ];
        for (file, written) in &stay {
            made.put(file, *written);
        }
        for n in 0..20u64 {
            made.put(&format!("shaders/{:02x}/{}", n * 13, key(100 + n)), SINCE - 1 - n * 1_000);
        }
        let size = measure(&Drive, &made.0, &NEVER).unwrap();
        assert!(size.all > 0);
        let told = RefCell::new(Vec::new());
        let done = remove_old(&Drive, &made.0, &|| false, &|n| told.borrow_mut().push(n));
        assert_eq!(done, Removed { files: 20, bytes: 20 * 4096, held: 0, stopped: false });
        assert_eq!(*told.borrow(), [20]);
        assert_eq!(made.files(), stay.into_iter().map(|(file, _)| file).collect());
        assert_eq!(remove_old(&Drive, &made.0, &|| false, &|_| ()), Removed::default(), "nothing left to do");
    }

    #[test]
    fn it_stops_before_any_file_and_goes_on_the_next_time() {
        let made = Made::new("stop");
        (0..10).for_each(|n| made.put(&format!("shaders/{n:02x}/{}", key(n)), 5));
        let asked = Cell::new(0);
        let stop = || {
            asked.set(asked.get() + 1);
            asked.get() > 7
        };
        let first = remove_old(&Drive, &made.0, &stop, &|_| ());
        assert!(first.stopped && first.files > 0 && first.files < 10, "{first:?}");
        assert_eq!(made.files().len() as u64, 10 - first.files);
        let rest = remove_old(&Drive, &made.0, &|| false, &|_| ());
        assert_eq!((rest.files, rest.stopped), (10 - first.files, false));
        assert_eq!(remove_old(&Drive, &made.0, &|| true, &|_| ()).files, 0);
    }

    #[cfg(windows)]
    #[test]
    fn a_link_is_not_followed_and_a_held_file_is_counted() {
        use std::os::windows::fs::OpenOptionsExt;
        let made = Made::new("link");
        made.put(&format!("elsewhere/{}", key(1)), 0);
        made.put(&format!("shaders/01/{}", key(2)), 0);
        // (A junction needs no rights; a PC without `mklink` tests the rest.)
        let _ = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(made.0.join("shaders").join("00"))
            .arg(made.0.join("elsewhere"))
            .output();
        let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(made.0.join("shaders").join("01").join(key(2))).unwrap();
        assert_eq!(remove_old(&Drive, &made.0, &|| false, &|_| ()), Removed { held: 1, ..Removed::default() });
        drop(held);
        assert_eq!(remove_old(&Drive, &made.0, &|| false, &|_| ()).files, 1);
        assert!(made.0.join("elsewhere").join(key(1)).is_file());
        let _ = std::fs::remove_dir(made.0.join("shaders").join("00"));
    }
}
