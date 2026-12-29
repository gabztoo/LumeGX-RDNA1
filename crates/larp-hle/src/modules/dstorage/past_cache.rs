//! Reads past Windows' file cache, for PCs short of RAM (`LARP_DSTORAGE_DIRECT`,
//! off).
//!
//! The title streams all the time and reads most of it once. Through the file
//! cache every byte takes RAM on its way. Where RAM is full, Windows makes that
//! room from memory not used a moment ago, the title's own included, and the
//! title waits for the page file when it needs that memory next.
//!
//! A handle opened with `FILE_FLAG_NO_BUFFERING` takes only whole sectors: the
//! place, the size and the memory. [`read`] serves any range through an aligned
//! buffer of each thread's own, a [`PIECE`] at a time. Only files on a drive
//! known not to seek are read so ([`super::seek_penalty`]): what is read a
//! second time comes from the drive again. A file whose handle or read is
//! refused is read through the cache from then on ([`Direct::stop`]).
//!
//! In part the code of larp (<https://github.com/larpcity/larp>, 05cbe27ca) by gamingwithhomie and vanya890,
//! GPL-3.0-or-later, changed for this reader: the rule, the choice by RAM and the aligned reads.

use std::cell::RefCell;
use std::io;
use std::os::windows::fs::FileExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use super::ERROR_NO_SYSTEM_RESOURCES;

/// No drive's sectors are larger; also a page.
const SECTOR: usize = 4096;
/// The most one read asks for.
const PIECE: usize = 1 << 20;
/// `auto` reads past the cache on PCs that report less than this. Windows
/// reports a little under the installed size: 16 GB counts as 15, 24 GB as 23.
const ENOUGH_RAM_GIB: u64 = 22;

/// What `LARP_DSTORAGE_DIRECT` says for a PC of `ram_gib`. An unknown size
/// counts as enough.
fn wanted(said: Option<&str>, ram_gib: Option<u64>) -> bool {
    match said {
        Some("auto") => ram_gib.is_some_and(|gib| gib < ENOUGH_RAM_GIB),
        Some("1" | "on") => true,
        _ => false,
    }
}

/// The RAM Windows has, in whole GiB.
fn ram_gib() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: plain data the call fills in.
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: a structure of the size it says.
    (unsafe { GlobalMemoryStatusEx(&mut m) } != 0).then_some(m.ullTotalPhys >> 30)
}

/// Whether files on a drive that does not seek are read past the cache: chosen
/// once, at the first file.
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let said = larp_core::switch::word("LARP_DSTORAGE_DIRECT", &["0", "off", "1", "on", "auto"]);
        let ram_gib = ram_gib();
        let on = wanted(said, ram_gib);
        if on || said == Some("auto") {
            tracing::info!(
                ram_gib,
                "dstorage: what the title streams from an SSD is read {} Windows' file cache (LARP_DSTORAGE_DIRECT)",
                if on { "past" } else { "through" }
            );
        }
        on
    })
}

/// One file's handles past the cache.
#[derive(Default)]
pub(super) struct Direct {
    on: AtomicBool,
    /// Handles given back after a read.
    kept: Mutex<Vec<std::fs::File>>,
}

impl Direct {
    pub(super) fn new(on: bool) -> Self {
        Direct { on: AtomicBool::new(on), kept: Mutex::default() }
    }

    /// A handle for one read of `file`; `None`: read it through the cache.
    pub(super) fn take(&self, file: &std::fs::File) -> Option<std::fs::File> {
        if !self.on.load(Ordering::Relaxed) {
            return None;
        }
        if let Some(kept) = self.kept.lock().unwrap_or_else(|e| e.into_inner()).pop() {
            return Some(kept);
        }
        reopen(file).inspect_err(|error| self.stop(error)).ok()
    }

    pub(super) fn give_back(&self, direct: std::fs::File) {
        if self.on.load(Ordering::Relaxed) {
            self.kept.lock().unwrap_or_else(|e| e.into_inner()).push(direct);
        }
    }

    /// One read at `at` for `buf`, as [`FileExt::seek_read`] gives it: past the
    /// cache through `direct`, and where that is refused through `file`.
    pub(super) fn read(
        &self,
        direct: &std::fs::File,
        file: &std::fs::File,
        buf: &mut [u8],
        at: u64,
    ) -> io::Result<usize> {
        self.either(buf, |buf| read(direct, buf, at), |buf| file.seek_read(buf, at))
    }

    fn either(
        &self,
        buf: &mut [u8],
        past: impl FnOnce(&mut [u8]) -> io::Result<usize>,
        through: impl FnOnce(&mut [u8]) -> io::Result<usize>,
    ) -> io::Result<usize> {
        if self.on.load(Ordering::Relaxed) {
            match past(buf) {
                // (The caller asks for less, or later.)
                Err(error) if error.raw_os_error() == Some(ERROR_NO_SYSTEM_RESOURCES) => return Err(error),
                Err(error) => self.stop(&error),
                read => return read,
            }
        }
        through(buf)
    }

    /// Ends such reads of this file, unless the PC is only short of memory for
    /// the moment.
    fn stop(&self, error: &io::Error) {
        if short_for_now(error) || !self.on.swap(false, Ordering::Relaxed) {
            return;
        }
        self.kept.lock().unwrap_or_else(|e| e.into_inner()).clear();
        tracing::info!(%error, "dstorage: a file cannot be read past Windows' file cache; through it from now on");
    }
}

/// Not enough memory, quota or system resources, or no room to commit.
fn short_for_now(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(8 | 14 | ERROR_NO_SYSTEM_RESOURCES | 1451..=1453 | 1455))
}

fn reopen(file: &std::fs::File) -> io::Result<std::fs::File> {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_NO_BUFFERING, FILE_SHARE_READ, ReOpenFile};
    const GENERIC_READ: u32 = 0x8000_0000;
    // SAFETY: `file` is an open handle; the new one is ours alone.
    let handle = unsafe { ReOpenFile(file.as_raw_handle(), GENERIC_READ, FILE_SHARE_READ, FILE_FLAG_NO_BUFFERING) };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a handle we just opened and nobody else owns.
    Ok(unsafe { std::fs::File::from_raw_handle(handle) })
}

#[derive(Clone, Copy)]
#[repr(align(4096))]
struct Sector(#[allow(dead_code)] [u8; SECTOR]);

thread_local! {
    /// [`PIECE`] bytes, from the thread's first such read on.
    static ROOM: RefCell<Vec<Sector>> = const { RefCell::new(Vec::new()) };
}

/// The first bytes of `out` from `at` of `file`, a handle past the cache: how
/// many, 0 at the file's end.
fn read(file: &std::fs::File, out: &mut [u8], at: u64) -> io::Result<usize> {
    ROOM.with_borrow_mut(|room| {
        if room.is_empty() {
            room.try_reserve_exact(PIECE / SECTOR)
                .map_err(|_| io::Error::from_raw_os_error(ERROR_NO_SYSTEM_RESOURCES))?;
            room.resize(PIECE / SECTOR, Sector([0; SECTOR]));
        }
        // SAFETY: initialized arrays of bytes, one after another, with no padding.
        let room = unsafe { std::slice::from_raw_parts_mut(room.as_mut_ptr().cast::<u8>(), size_of_val(&room[..])) };
        piece(room, out, at, |buf, at| file.seek_read(buf, at))
    })
}

/// [`read`] with one read of whole sectors into `room`, itself whole sectors.
/// The last sector of a file comes short; a read that ended inside a sector is
/// taken up again at that sector's start by the next call.
fn piece(
    room: &mut [u8],
    out: &mut [u8],
    at: u64,
    read: impl FnOnce(&mut [u8], u64) -> io::Result<usize>,
) -> io::Result<usize> {
    let skip = (at % SECTOR as u64) as usize;
    let want = (skip + out.len().min(room.len())).next_multiple_of(SECTOR).min(room.len());
    let got = read(&mut room[..want], at - skip as u64)?.min(want);
    let new = got.saturating_sub(skip).min(out.len());
    out[..new].copy_from_slice(&room[skip..skip + new]);
    Ok(new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_unless_asked_for_and_auto_goes_by_the_ram() {
        for ram in [Some(7), Some(15), Some(31), None] {
            for said in [None, Some("0"), Some("off")] {
                assert!(!wanted(said, ram), "{said:?} {ram:?}");
            }
            assert!(wanted(Some("1"), ram) && wanted(Some("on"), ram));
        }
        for (ram, short) in [(Some(7), true), (Some(15), true), (Some(21), true), (Some(23), false), (None, false)] {
            assert_eq!(wanted(Some("auto"), ram), short, "{ram:?} GiB");
        }
        assert!(ram_gib().is_some());
    }

    fn content(len: usize) -> Vec<u8> {
        (0..len as u32).map(|i| i.wrapping_mul(2_654_435_761).to_be_bytes()[0]).collect()
    }

    /// `out` from `at` by as many pieces as it takes, `most` bytes a read at
    /// most; how many came before the end.
    fn all(room: &mut [u8], out: &mut [u8], at: usize, content: &[u8], most: usize) -> usize {
        let mut done = 0;
        while done < out.len() {
            let n = piece(room, &mut out[done..], (at + done) as u64, |buf, from| {
                assert!(from.is_multiple_of(SECTOR as u64) && buf.len().is_multiple_of(SECTOR) && !buf.is_empty());
                let from = &content[content.len().min(from as usize)..];
                let n = from.len().min(buf.len()).min(most);
                buf[..n].copy_from_slice(&from[..n]);
                Ok(n)
            })
            .unwrap();
            if n == 0 {
                break;
            }
            done += n;
        }
        done
    }

    #[test]
    fn any_range_comes_from_whole_sectors() {
        // Three rooms of four sectors, and a last sector of 100 bytes.
        let content = content(12 * SECTOR + 100);
        let end = content.len();
        let mut room = vec![0xEE; 4 * SECTOR];
        for most in [usize::MAX, SECTOR, SECTOR + 512, 3 * SECTOR + 1] {
            for (at, len) in [
                (0, 1), (0, SECTOR), (1, SECTOR), (SECTOR - 1, 2), (511, 513), (SECTOR, 4 * SECTOR), (3, 4 * SECTOR),
                (4 * SECTOR - 1, 2), (100, 9 * SECTOR), (end - 1, 1), (end - 5000, 5000), (0, end),
            ] {
                let mut out = vec![0xA5; len];
                assert_eq!(all(&mut room, &mut out, at, &content, most), len, "{len} bytes at {at}, {most} at once");
                assert!(out == content[at..at + len], "{len} bytes at {at}, {most} at once");
            }
            // Past the end: what there is, then nothing.
            assert_eq!(all(&mut room, &mut [0; 9], end - 4, &content, most), 4);
            assert_eq!(all(&mut room, &mut [0; 9], end, &content, most), 0);
            assert_eq!(all(&mut room, &mut [0; 9], end + 3 * SECTOR, &content, most), 0);
        }
    }

    #[test]
    fn a_refusal_ends_it_for_the_file_and_a_short_moment_does_not() {
        let direct = Direct::new(true);
        let fail = |code| move |_: &mut [u8]| Err(io::Error::from_raw_os_error(code));
        let through = |_: &mut [u8]| Ok(7);
        // The caller's own way with a PC short of resources stays.
        let error = direct.either(&mut [0], fail(ERROR_NO_SYSTEM_RESOURCES), through).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(ERROR_NO_SYSTEM_RESOURCES));
        // Out of memory: this read alone goes through the cache.
        assert_eq!(direct.either(&mut [0], fail(8), through).unwrap(), 7);
        assert_eq!(direct.either(&mut [0], |_| Ok(3), through).unwrap(), 3);
        // The end of the file is no refusal.
        assert_eq!(direct.either(&mut [0], |_| Ok(0), through).unwrap(), 0);
        // Refused (87): this read and all later ones.
        assert_eq!(direct.either(&mut [0], fail(87), through).unwrap(), 7);
        assert_eq!(direct.either(&mut [0], |_| panic!("asked again"), through).unwrap(), 7);
    }

    /// The real flag, with ranges longer than a piece, unaligned memory, and
    /// the end of a file that is no whole number of sectors.
    #[test]
    fn a_handle_past_the_cache_gives_the_files_bytes() {
        let path = std::env::temp_dir().join(format!("larp-dstorage-past-cache-{}", std::process::id()));
        let content = content(2 * PIECE + 12_345);
        let end = content.len();
        std::fs::write(&path, &content).unwrap();
        let file = std::fs::File::open(&path).unwrap();
        assert!(Direct::default().take(&file).is_none(), "off");
        let direct = Direct::new(true);
        let past = direct.take(&file).unwrap();
        for (at, len) in
            [(0, 1), (511, 513), (3, PIECE), (PIECE - 5, 10), (100, 2 * PIECE), (end - 5000, 5000), (0, end)]
        {
            let mut out = vec![0xA5; len + 1];
            let mut done = 0;
            while done < len {
                let n = direct.read(&past, &file, &mut out[1 + done..], (at + done) as u64).unwrap();
                assert!(n > 0, "{len} bytes at {at}: ended after {done}");
                done += n;
            }
            assert!(out[1..] == content[at..at + len], "{len} bytes at {at}");
        }
        for at in [end, end + 1, end + 9 * SECTOR] {
            assert_eq!(direct.read(&past, &file, &mut [0; 2], at as u64).unwrap(), 0, "at {at}");
        }
        assert!(direct.on.load(Ordering::Relaxed), "nothing was refused");
        direct.give_back(past);
        assert_eq!(direct.kept.lock().unwrap().len(), 1);
        drop((direct, file));
        std::fs::remove_file(&path).unwrap();
    }
}
