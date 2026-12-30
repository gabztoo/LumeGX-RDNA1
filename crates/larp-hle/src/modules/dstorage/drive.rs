//! Whether the drive under a file pays for seeks.
//!
//! The file's volume is asked. A volume of a dynamic disk does not answer
//! (`ERROR_INVALID_FUNCTION`): it may lie on several disks. The disks it lies
//! on are asked then, each for itself ([`by_disks`]), so that an SSD made a
//! dynamic disk is not taken for one the host can't tell, whose reads go one at
//! a time ([`super::File::new`]).

use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::sync::atomic::{AtomicBool, Ordering};

/// The most parts of disks a volume is asked for: one with more is not told.
const EXTENTS: usize = 32;

/// Whether the drive under `file` pays for seeks (a spinning disk), where
/// reads side by side could cost more seeks than they save. `None` if the
/// host can't tell.
pub(super) fn seek_penalty(file: &std::fs::File) -> Option<bool> {
    let volume = volume_of(file)?;
    asked(&volume).or_else(|| by_disks(&volume))
}

/// The volume `file` is on, opened for queries alone.
fn volume_of(file: &std::fs::File) -> Option<std::fs::File> {
    use windows_sys::Win32::Storage::FileSystem::{GetFinalPathNameByHandleW, VOLUME_NAME_GUID};
    // `\\?\Volume{...}\the\path`: the volume is the part before the 4th `\`.
    let mut path = vec![0u16; 512];
    loop {
        // SAFETY: `path` holds `path.len()` characters.
        let n = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                path.as_mut_ptr(),
                path.len() as u32,
                VOLUME_NAME_GUID,
            )
        } as usize;
        match n {
            0 => return None,
            n if n >= path.len() => path.resize(n + 1, 0),
            n => break path.truncate(n),
        }
    }
    let end = path
        .iter()
        .enumerate()
        .filter(|&(_, &c)| c == u16::from(b'\\'))
        .nth(3)?
        .0;
    path.truncate(end);
    path.push(0);
    open(&path)
}

/// The volume or disk at `path` (NUL-terminated), with no access asked: queries alone.
fn open(path: &[u16]) -> Option<std::fs::File> {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    debug_assert_eq!(path.last(), Some(&0));
    // SAFETY: a NUL-terminated path; no access is asked, only queries.
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    // SAFETY: a handle we just opened and nobody else owns; closed on drop.
    (handle != INVALID_HANDLE_VALUE).then(|| unsafe { std::fs::File::from_raw_handle(handle) })
}

/// What the volume or disk `device` says of seeks; `None` where it does not answer.
fn asked(device: &std::fs::File) -> Option<bool> {
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::{
        DEVICE_SEEK_PENALTY_DESCRIPTOR, IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery,
        STORAGE_PROPERTY_QUERY, StorageDeviceSeekPenaltyProperty,
    };
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceSeekPenaltyProperty,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    let mut answer = DEVICE_SEEK_PENALTY_DESCRIPTOR::default();
    let mut size = 0u32;
    // SAFETY: both buffers are the sizes passed; the call is synchronous.
    let ok = unsafe {
        DeviceIoControl(
            device.as_raw_handle(),
            IOCTL_STORAGE_QUERY_PROPERTY,
            (&raw const query).cast(),
            size_of_val(&query) as u32,
            (&raw mut answer).cast(),
            size_of_val(&answer) as u32,
            &mut size,
            std::ptr::null_mut(),
        )
    };
    (ok != 0 && size as usize >= size_of_val(&answer)).then_some(answer.IncursSeekPenalty)
}

/// The numbers of the disks `volume` lies on, each once; `None` where the
/// volume does not say, or names none, or more parts than [`EXTENTS`].
fn disks(volume: &std::fs::File) -> Option<Vec<u32>> {
    use windows_sys::Win32::Storage::FileSystem::IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS;
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::DISK_EXTENT;
    /// `VOLUME_DISK_EXTENTS` with room for [`EXTENTS`] parts: the count, then
    /// the parts on their own alignment, as there.
    #[repr(C)]
    struct Answer {
        count: u32,
        extents: [DISK_EXTENT; EXTENTS],
    }
    // SAFETY: plain numbers, for which zeros are a value.
    let mut answer: Answer = unsafe { std::mem::zeroed() };
    let mut size = 0u32;
    // SAFETY: the buffer is the size passed; the call is synchronous.
    let ok = unsafe {
        DeviceIoControl(
            volume.as_raw_handle(),
            IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
            std::ptr::null(),
            0,
            (&raw mut answer).cast(),
            size_of_val(&answer) as u32,
            &mut size,
            std::ptr::null_mut(),
        )
    };
    let count = answer.count as usize;
    if ok == 0 || count == 0 || count > EXTENTS {
        return None;
    }
    let mut disks: Vec<u32> = answer.extents[..count]
        .iter()
        .map(|e| e.DiskNumber)
        .collect();
    disks.sort_unstable();
    disks.dedup();
    Some(disks)
}

/// What the disks under `volume` say together ([`of_disks`]), for a volume
/// that does not answer itself.
fn by_disks(volume: &std::fs::File) -> Option<bool> {
    let disks = disks(volume)?;
    let seeks = of_disks(disks.iter().map(|&n| {
        let path: Vec<u16> = format!(r"\\.\PhysicalDrive{n}")
            .encode_utf16()
            .chain([0])
            .collect();
        open(&path).and_then(|disk| asked(&disk))
    }));
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Ordering::Relaxed) {
        tracing::info!(
            ?disks,
            ?seeks,
            "dstorage: a volume does not say whether its drive seeks (a dynamic disk's does not); the disks it lies on \
             were asked (said once)"
        );
    }
    seeks
}

/// A volume's answer from its disks' answers: it seeks where one of them does,
/// does not where all say they do not, and is not known otherwise (one did
/// not answer, or there is none).
fn of_disks(answers: impl IntoIterator<Item = Option<bool>>) -> Option<bool> {
    let mut all = Some(false);
    let mut any = false;
    for answer in answers {
        any = true;
        match answer {
            Some(true) => return Some(true),
            Some(false) => {}
            None => all = None,
        }
    }
    all.filter(|_| any)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_volume_seeks_where_one_of_its_disks_does_and_not_where_none_does() {
        for (answers, seeks) in [
            (vec![Some(false)], Some(false)),
            (vec![Some(false), Some(false)], Some(false)),
            (vec![Some(true)], Some(true)),
            (vec![Some(false), Some(true)], Some(true)),
            // One that seeks decides, whatever another fails to say.
            (vec![None, Some(true)], Some(true)),
            (vec![Some(true), None], Some(true)),
            // A disk that does not answer leaves the volume not known.
            (vec![None], None),
            (vec![Some(false), None], None),
            (vec![], None),
        ] {
            assert_eq!(of_disks(answers.clone()), seeks, "{answers:?}");
        }
    }

    /// On this PC's own temporary folder: a volume that answers itself and
    /// its disks say the same, and a file there gets the volume's answer, or
    /// the disks' where the volume gives none (a dynamic disk).
    #[test]
    fn the_disks_under_a_volume_say_what_the_volume_says() {
        let path = std::env::temp_dir().join(format!("larp-dstorage-drive-{}", std::process::id()));
        std::fs::write(&path, [0u8; 16]).unwrap();
        let file = std::fs::File::open(&path).unwrap();
        let volume = volume_of(&file).expect("the volume of a file in the temporary folder");
        let (itself, its_disks) = (asked(&volume), by_disks(&volume));
        eprintln!(
            "the temporary folder's volume: itself {itself:?}, disks {:?} say {its_disks:?}",
            disks(&volume)
        );
        if let (Some(itself), Some(its_disks)) = (itself, its_disks) {
            assert_eq!(itself, its_disks);
        }
        assert_eq!(seek_penalty(&file), itself.or(its_disks));
        drop(file);
        std::fs::remove_file(&path).unwrap();
    }
}
