//! Windows' own settings for a card that does not answer, for the log: with a `TdrDelay` or
//! `TdrLevel` changed by hand, a lost card means another thing. Only read.

use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::w;

const NOT_FOUND: u32 = 2;

fn text(answer: Result<u32, u32>) -> String {
    match answer {
        Ok(value) => value.to_string(),
        Err(NOT_FOUND) => "not set".to_owned(),
        Err(error) => format!("not readable (error {error})"),
    }
}

fn read(value: *const u16) -> Result<u32, u32> {
    let mut data = 0u32;
    let mut bytes = 4u32;
    // SAFETY: terminated strings and a buffer of `bytes` bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SYSTEM\CurrentControlSet\Control\GraphicsDrivers"),
            value,
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut data).cast(),
            &mut bytes,
        )
    };
    if status == 0 { Ok(data) } else { Err(status) }
}

/// Says both once, when the host device is made.
pub(crate) fn say() {
    tracing::info!(
        "Windows' limit for a card that does not answer: TdrDelay {}, TdrLevel {} (not set: 2 seconds, and level 3, the driver starts again)",
        text(read(w!("TdrDelay"))),
        text(read(w!("TdrLevel")))
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_that_is_not_there_is_not_set() {
        assert_eq!(text(Ok(10)), "10");
        assert_eq!(text(Ok(0)), "0");
        assert_eq!(text(read(w!("LumeGX has no such value"))), "not set");
        assert_eq!(text(Err(5)), "not readable (error 5)");
    }
}
