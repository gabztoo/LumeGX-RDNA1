//! How long Windows has been up, and its count of starts, for the log and the crash records: whether
//! Windows was restarted between two runs shows in them, and with that whether a restart after a lost
//! graphics card helps. Read once, at the start.

use std::sync::OnceLock;

use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::w;

/// "Windows up 30.4 h at the run's start, its start number 7", as of the first call.
pub fn said() -> &'static str {
    static SAID: OnceLock<String> = OnceLock::new();
    // SAFETY: no arguments.
    SAID.get_or_init(|| words(unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() }, count()))
}

fn words(up_ms: u64, count: Option<u32>) -> String {
    let count = count.map_or_else(|| "not known".to_owned(), |n| n.to_string());
    format!("Windows up {:.1} h at the run's start, its start number {count}", up_ms as f64 / 3_600_000.0)
}

/// Windows' own count of its starts since it was installed, beside its prefetcher's settings.
fn count() -> Option<u32> {
    let (mut data, mut bytes) = (0u32, 4u32);
    // SAFETY: terminated strings and a buffer of `bytes` bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management\PrefetchParameters"),
            w!("BootId"),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut data).cast(),
            &mut bytes,
        )
    };
    (status == 0).then_some(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_time_since_its_start_is_said_in_hours_with_the_starts_number() {
        assert_eq!(words(109_440_000, Some(7)), "Windows up 30.4 h at the run's start, its start number 7");
        assert_eq!(words(59_000, None), "Windows up 0.0 h at the run's start, its start number not known");
        assert!(said().starts_with("Windows up ") && std::ptr::eq(said(), said()));
        println!("{}", said());
    }
}
