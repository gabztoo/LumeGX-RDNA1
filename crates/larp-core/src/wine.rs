//! Whether this runs under Wine or Proton, and on what: for the log, the crash records and the
//! launcher, as an error there is not Windows' and nothing else in a report tells the two apart.

use std::ffi::{CStr, c_char};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW, GetProcAddress};
use windows_sys::w;

/// "Wine 10.0 on Linux 6.8.0-45-generic, D3D12 by vkd3d-proton"; `None` on Windows.
pub fn mark() -> Option<&'static str> {
    static MARK: OnceLock<Option<String>> = OnceLock::new();
    MARK.get_or_init(|| {
        let (version, system) = wine()?;
        Some(words(&version, &system, &d3d12()))
    })
    .as_deref()
}

/// Whether we run under Wine (its ntdll says so).
pub fn on_wine() -> bool {
    static WINE: OnceLock<bool> = OnceLock::new();
    *WINE.get_or_init(|| export(c"wine_get_version").is_some())
}

/// Whether this process' D3D12 is vkd3d-proton, under Wine or on Windows, where its files lie
/// beside the program: by the loaded runtime's product name. Asked once the device is made, as
/// the runtime is not loaded before.
pub fn d3d12_is_vkd3d_proton() -> bool {
    d3d12() == VKD3D_PROTON
}

const VKD3D_PROTON: &str = "vkd3d-proton";

fn words(version: &str, system: &str, d3d12: &str) -> String {
    format!("Wine {version} on {system}, D3D12 by {d3d12}")
}

fn export(name: &CStr) -> Option<unsafe extern "system" fn() -> isize> {
    // SAFETY: plain lookups in ntdll, always loaded.
    unsafe {
        let ntdll = GetModuleHandleW(w!("ntdll.dll"));
        if ntdll.is_null() { None } else { GetProcAddress(ntdll, name.as_ptr().cast()) }
    }
}

/// Wine's version, and the name and release of the system under it.
fn wine() -> Option<(String, String)> {
    let version = export(c"wine_get_version")?;
    // SAFETY: Wine's own signature: no arguments, a terminated text that stays.
    let version = unsafe {
        let version: unsafe extern "C" fn() -> *const c_char = std::mem::transmute(version);
        text(version())
    };
    let (mut name, mut release) = (std::ptr::null(), std::ptr::null());
    if let Some(host) = export(c"wine_get_host_version") {
        // SAFETY: as above, with a place for each of the two texts.
        unsafe {
            let host: unsafe extern "C" fn(*mut *const c_char, *mut *const c_char) = std::mem::transmute(host);
            host(&mut name, &mut release);
        }
    }
    // SAFETY: null, or texts of Wine's as above.
    let (name, release) = unsafe { (text(name), text(release)) };
    Some((version, if name == UNKNOWN { "an unknown system".to_owned() } else { format!("{name} {release}") }))
}

const UNKNOWN: &str = "(unknown version)";

/// # Safety
/// `at` is null or a terminated text.
unsafe fn text(at: *const c_char) -> String {
    // SAFETY: the caller's word.
    if at.is_null() { UNKNOWN.to_owned() } else { short(&unsafe { CStr::from_ptr(at) }.to_string_lossy()) }
}

/// `said` as one short piece of a line: no line ends, nothing a record's line is cut at.
fn short(said: &str) -> String {
    let kept: String = said.chars().filter(|c| (' '..='~').contains(c) && *c != ',').take(48).collect();
    if kept.trim().is_empty() { UNKNOWN.to_owned() } else { kept.trim().to_owned() }
}

/// Whose D3D12 this process has, or would get: the loaded runtime, else the system folder's.
fn d3d12() -> String {
    let loaded = [w!("D3D12Core.dll"), w!("d3d12.dll")].into_iter().filter_map(|name| {
        let mut path = [0u16; 1024];
        // SAFETY: a terminated name, and a buffer of the length given; 0 where it is not loaded.
        let n = unsafe {
            let module = GetModuleHandleW(name);
            if module.is_null() { 0 } else { GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) }
        };
        (n != 0).then(|| PathBuf::from(String::from_utf16_lossy(&path[..n as usize])))
    });
    let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\windows".into())).join("system32");
    let there = ["d3d12core.dll", "d3d12.dll"].map(|name| system.join(name)).into_iter().filter(|p| p.is_file());
    match loaded.chain(there).next() {
        Some(file) => {
            let (product, version) = resource(&file);
            by(product.as_deref(), version)
        }
        None => "nothing: there is no d3d12.dll".to_owned(),
    }
}

/// The maker by the file's product name. The number alone does not tell: vkd3d-proton's files
/// carry that of a Windows (10.0.19041.1), whatever version of vkd3d-proton they are.
fn by(product: Option<&str>, version: Option<[u16; 4]>) -> String {
    let product = product.unwrap_or("").trim();
    let lower = product.to_ascii_lowercase();
    let number = version.map_or(String::new(), |[a, b, c, d]| format!(" {a}.{b}.{c}.{d}"));
    if lower.contains(VKD3D_PROTON) {
        VKD3D_PROTON.to_owned()
    } else if lower.contains("wine") {
        format!("Wine itself{number}")
    } else if lower.contains("microsoft") {
        format!("Microsoft{number}")
    } else {
        format!("an unknown maker{number}")
    }
}

/// The version in `file`'s version resource.
pub fn file_version(file: &Path) -> Option<[u16; 4]> {
    resource(file).1
}

/// The product name and the version in `file`'s version resource.
fn resource(file: &Path) -> (Option<String>, Option<[u16; 4]>) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW};
    let name: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: a terminated path; a buffer of the size asked for, aligned for what is read from it;
    // every pointer returned lies in it, with the length told, and is read while it lives.
    unsafe {
        let size = GetFileVersionInfoSizeW(name.as_ptr(), std::ptr::null_mut());
        let mut data = vec![0u64; (size as usize).div_ceil(8)];
        if size == 0 || GetFileVersionInfoW(name.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
            return (None, None);
        }
        let ask = |what: &str| {
            let what: Vec<u16> = what.encode_utf16().chain([0]).collect();
            let (mut at, mut len) = (std::ptr::null_mut(), 0u32);
            (VerQueryValueW(data.as_ptr().cast(), what.as_ptr(), &mut at, &mut len) != 0 && !at.is_null() && len != 0).then_some((at, len as usize))
        };
        let version = ask("\\").filter(|&(_, len)| len >= size_of::<VS_FIXEDFILEINFO>()).map(|(at, _)| {
            let v = at.cast::<VS_FIXEDFILEINFO>().read_unaligned();
            let (ms, ls) = (v.dwFileVersionMS, v.dwFileVersionLS);
            [(ms >> 16) as u16, ms as u16, (ls >> 16) as u16, ls as u16]
        });
        let product = ask(r"\VarFileInfo\Translation").filter(|&(_, len)| len >= 4).and_then(|(at, _)| {
            let [language, page] = at.cast::<[u16; 2]>().read_unaligned();
            // (Some files name another code page than their texts stand under.)
            [(language, page), (language, 0x4b0), (0x409, 0x4b0)].into_iter().find_map(|(language, page)| {
                let (at, len) = ask(&format!(r"\StringFileInfo\{language:04x}{page:04x}\ProductName"))?;
                let said = String::from_utf16_lossy(std::slice::from_raw_parts(at.cast::<u16>(), len));
                Some(said.trim_end_matches('\0').to_owned())
            })
        });
        (product, version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mark_names_wine_the_system_and_whose_d3d12() {
        let proton = by(Some("vkd3d-proton"), Some([10, 0, 19041, 1]));
        assert_eq!(proton, VKD3D_PROTON);
        assert_eq!(words("10.0", "Linux 6.8.0-45-generic", &proton), "Wine 10.0 on Linux 6.8.0-45-generic, D3D12 by vkd3d-proton");
        assert_eq!(by(Some("Wine"), Some([10, 0, 0, 0])), "Wine itself 10.0.0.0");
        assert_eq!(by(Some("Microsoft\u{ae} Windows\u{ae} Operating System"), Some([1, 620, 2, 0])), "Microsoft 1.620.2.0");
        assert_eq!(by(None, None), "an unknown maker");
    }

    #[test]
    fn what_wine_says_stays_one_short_piece() {
        assert_eq!(short("9.0 (Staging)\r\nx, y"), "9.0 (Staging)x y");
        assert_eq!(short(&"6".repeat(500)).len(), 48);
        assert_eq!(short(" \n"), UNKNOWN);
        // SAFETY: null, and a terminated text.
        unsafe {
            assert_eq!(text(std::ptr::null()), UNKNOWN);
            assert_eq!(text(c"Linux".as_ptr()), "Linux");
        }
    }

    /// The version resource of a file every Windows has, read as vkd3d-proton's is under Wine.
    #[test]
    fn a_files_maker_is_read() {
        if on_wine() {
            assert!(mark().is_some());
            return;
        }
        assert_eq!(mark(), None);
        assert!(!d3d12_is_vkd3d_proton());
        let (product, version) = resource(&PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"system32\kernel32.dll"));
        assert!(by(product.as_deref(), version).starts_with("Microsoft "), "{product:?}");
        assert_eq!(resource(Path::new(r"C:\no\such.dll")), (None, None));
    }
}
