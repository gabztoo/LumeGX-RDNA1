//! Why there is no host device, for the player: each graphics card and what it
//! was refused for, and the D3D12 runtime in use. Without a device nothing is
//! drawn and the title ends seconds later at the first thing it reads back, with
//! a message about that; `larp run` stops before the title with this instead.

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Graphics::Dxgi::{DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET};

/// The packaged runtime, as it is named to the player.
const OURS: &str = r"bin\D3D12\D3D12Core.dll";

/// The cards the choice of a host device refused, and why ([`refused`]).
static REFUSED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
/// Whether one of them is an AMD card that can run it: its driver is what lacks.
static CAN: AtomicBool = AtomicBool::new(false);
/// What ended the making of the host device ([`failed`]).
static FAILED: Mutex<Option<String>> = Mutex::new(None);

/// Notes that the card `name` (PCI ids `vendor`, `device`) is not the host device, for `error`.
pub(crate) fn refused(name: &str, vendor: u32, device: u32, error: &windows::core::Error) {
    if vendor == 0x1002 && crate::amdgen::generation(device).is_some() {
        CAN.store(true, Ordering::Relaxed);
    }
    REFUSED.lock().unwrap_or_else(|e| e.into_inner()).push((name.trim().to_owned(), reason(error)));
}

/// Notes that there is no host device, for `error`.
pub(crate) fn failed(error: &windows::core::Error) {
    *FAILED.lock().unwrap_or_else(|e| e.into_inner()) = Some(reason(error));
}

/// `error` in few words. The launcher shows the first 300 letters of the line.
fn reason(error: &windows::core::Error) -> String {
    if [DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_RESET].contains(&error.code()) {
        // The runtime gives a process one device per card: another's, removed.
        return "its D3D12 device was lost before LumeGX got it (a dxgi.dll or d3d12.dll of another program in bin?)".into();
    }
    let said = error.message();
    match said.strip_prefix("the host device has ").or_else(|| said.strip_prefix("the host device is ")) {
        // Our own words (`crate::host` `enhanced_barriers`): up to their explanation.
        Some(ours) => ours.split(" (").next().unwrap_or(ours).to_owned(),
        None => format!("no D3D12 device ({:#010x}: {})", error.code().0 as u32, said.trim().trim_end_matches('.')),
    }
}

/// Why this process has no host device, in one line; `None` where it has one.
/// Makes the device where nothing asked for it yet.
pub fn no_device() -> Option<String> {
    if crate::host::host().is_some() {
        return None;
    }
    let refused = REFUSED.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let failed = FAILED.lock().unwrap_or_else(|e| e.into_inner()).clone();
    Some(words(&refused, failed.as_deref(), &runtime(), CAN.load(Ordering::Relaxed)))
}

fn words(refused: &[(String, String)], failed: Option<&str>, runtime: &str, can: bool) -> String {
    let mut cards: Vec<String> = Vec::new();
    for (name, why) in refused {
        let card = format!("{name}: {why}");
        if !cards.contains(&card) {
            cards.push(card);
        }
    }
    if let Some(why) = failed
        && !refused.iter().any(|(_, w)| w == why)
    {
        cards.push(if refused.is_empty() { format!("no graphics card with D3D12 was found: {why}") } else { why.to_owned() });
    }
    // With the packaged runtime in use the lack is the card's or its driver's.
    let old = runtime.ends_with(OURS) && cards.iter().any(|c| c.ends_with("enhanced barriers"));
    let old = match (old, can) {
        (true, true) => ". This card can run it: update its driver (AMD Software: Adrenalin Edition)",
        (true, false) => ". Radeon RX 5000 and newer can run it, RX Vega and Radeon VII with some drivers; for RX 400/500 we know of no driver that does. Try the newest for your card",
        _ => "",
    };
    format!("LumeGX cannot use this PC's graphics. {}. {runtime}{old}", cards.join("; "))
}

/// The D3D12 runtime this process uses and whether the packaged one is there.
fn runtime() -> String {
    let folder = crate::uploadheaps::own_folder().unwrap_or_default();
    let packaged = folder.join("D3D12").join("D3D12Core.dll");
    let modules = crate::uploadheaps::loaded_modules();
    let loaded = |name: &str| {
        modules.iter().find(|m| Path::new(m).file_name().is_some_and(|n| n.eq_ignore_ascii_case(name))).map(Path::new)
    };
    // A Windows without a D3D12Core.dll has its runtime in d3d12.dll itself.
    let used = loaded("D3D12Core.dll").or_else(|| loaded("d3d12.dll"));
    let version = |file: &Path| file_version(file).unwrap_or_else(|| "of unknown version".to_owned());
    runtime_words(used.map(|f| (f, version(f))), &packaged, packaged.is_file().then(|| version(&packaged)))
}

/// The runtime `used` (its file and version) beside the `packaged` one, whose
/// version is given where its file is there. No full path: it may hold the
/// player's name.
fn runtime_words(used: Option<(&Path, String)>, packaged: &Path, there: Option<String>) -> String {
    let lower = |p: &Path| p.to_string_lossy().trim_start_matches(r"\\?\").to_lowercase();
    let ours = used.as_ref().is_some_and(|(file, _)| lower(file) == lower(packaged));
    let used = match &used {
        Some((_, version)) if ours => format!("D3D12 runtime: {version}, {OURS}"),
        Some((file, version)) => {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            let place = if lower(file).contains(r"\system32\") { "Windows' own" } else { "from another folder" };
            format!("D3D12 runtime: {version}, {place} {name}")
        }
        None => "D3D12 runtime: none loaded".to_owned(),
    };
    match there {
        None => format!("{used}; {OURS} is missing: open the LumeGX launcher and let it download it"),
        Some(_) if ours => used,
        Some(version) => format!("{used}; {OURS} ({version}) is there but not used: the LumeGX launcher downloads the right one"),
    }
}

/// The texts under `keys` in a file's version resource (`ProductName`, say), by its first
/// language, else by the usual ones. The file may be anybody's and say anything: no length or place it
/// gives is trusted ([`piece`]), and a resource over [`MOST_VERSION`] is not read.
pub(crate) fn version_texts<const N: usize>(file: &Path, keys: [&str; N]) -> [Option<String>; N] {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    let wide: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: a NUL-ended path; a buffer of the size asked for, aligned for what is read from it;
    // the pointers returned lie in it, with the length told, and are read while it lives.
    unsafe {
        let size = GetFileVersionInfoSizeW(wide.as_ptr(), std::ptr::null_mut());
        if size == 0 || size > MOST_VERSION {
            return [const { None }; N];
        }
        let mut data = vec![0u64; (size as usize).div_ceil(8)];
        if GetFileVersionInfoW(wide.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
            return [const { None }; N];
        }
        let bytes = std::slice::from_raw_parts(data.as_ptr().cast::<u8>(), size as usize);
        // What the resource has under `what`: `unit` bytes for each of the length it gives.
        let ask = |what: &str, unit: usize| {
            let what: Vec<u16> = what.encode_utf16().chain([0]).collect();
            let (mut at, mut len) = (std::ptr::null_mut(), 0u32);
            let found = VerQueryValueW(data.as_ptr().cast(), what.as_ptr(), &mut at, &mut len) != 0;
            piece(bytes, (at as usize).wrapping_sub(bytes.as_ptr() as usize), if found { (len as usize).saturating_mul(unit) } else { 0 })
        };
        let first = match ask(r"\VarFileInfo\Translation", 1) {
            &[a, b, c, d, ..] => Some([u16::from_le_bytes([a, b]), u16::from_le_bytes([c, d])]),
            _ => None,
        };
        let pages: Vec<[u16; 2]> = first.into_iter().chain([[0x409, 0x4b0], [0x409, 0x4e4], [0, 0x4b0]]).collect();
        keys.map(|key| {
            pages.iter().find_map(|[language, page]| {
                text_in(ask(&format!(r"\StringFileInfo\{language:04x}{page:04x}\{key}"), 2))
            })
        })
    }
}

/// A version resource takes some KB; one of more than this is not read.
const MOST_VERSION: u32 = 1 << 20;

/// `len` bytes of `data` from `at` on, as far as they are there; none where `at` lies outside.
fn piece(data: &[u8], at: usize, len: usize) -> &[u8] {
    let rest = data.get(at..).unwrap_or_default();
    &rest[..len.min(rest.len())]
}

/// The UTF-16 text at the start of `bytes`, up to its NUL or their end; `None`: an empty one.
fn text_in(bytes: &[u8]) -> Option<String> {
    let units: Vec<u16> = bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).take_while(|&u| u != 0).collect();
    Some(String::from_utf16_lossy(&units).trim().to_owned()).filter(|t| !t.is_empty())
}

/// The version in a file's version resource.
pub(crate) fn file_version(file: &Path) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
    };
    let wide: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: a NUL-ended path; a buffer of the size asked for, aligned for the
    // structure read from it; the pointer returned lies in it and is read
    // while it lives.
    unsafe {
        let size = GetFileVersionInfoSizeW(wide.as_ptr(), std::ptr::null_mut());
        let mut data = vec![0u64; (size as usize).div_ceil(8)];
        if size == 0 || GetFileVersionInfoW(wide.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let (mut at, mut len) = (std::ptr::null_mut(), 0u32);
        let root = [u16::from(b'\\'), 0];
        if VerQueryValueW(data.as_ptr().cast(), root.as_ptr(), &mut at, &mut len) == 0
            || (len as usize) < size_of::<VS_FIXEDFILEINFO>()
        {
            return None;
        }
        let v = at.cast::<VS_FIXEDFILEINFO>().read_unaligned();
        let (ms, ls) = (v.dwFileVersionMS, v.dwFileVersionLS);
        // Windows gives its own files' 10.0 as 6.2 to a program that names no
        // newer Windows in its manifest, with the build as it is.
        let ms = if ms == 6 << 16 | 2 && ls >> 16 >= 10_240 { 10 << 16 } else { ms };
        Some(format!("{}.{}.{}.{}", ms >> 16, ms & 0xFFFF, ls >> 16, ls & 0xFFFF))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::E_OUTOFMEMORY;
    use windows::Win32::Graphics::Dxgi::DXGI_ERROR_UNSUPPORTED;
    use windows::core::Error;

    #[test]
    fn a_length_or_place_a_file_makes_up_stays_inside_what_was_read() {
        let data: Vec<u8> = "OptiScaler\0after".encode_utf16().flat_map(u16::to_le_bytes).collect();
        for len in [22, 40, data.len(), data.len() + 1, 1 << 40, usize::MAX] {
            assert_eq!(text_in(piece(&data, 0, len)).as_deref(), Some("OptiScaler"), "{len}");
        }
        // No NUL before the end, half a character at it, and places at the end and outside.
        assert_eq!(text_in(piece(&data, 22, usize::MAX)).as_deref(), Some("after"));
        assert_eq!(text_in(piece(&data, 22, 5)).as_deref(), Some("af"));
        for at in [data.len(), data.len() + 1, usize::MAX, 0usize.wrapping_sub(8)] {
            assert_eq!(piece(&data, at, usize::MAX), b"", "{at}");
        }
        assert_eq!((text_in(b""), text_in(b"\0\0"), text_in(piece(&data, 0, 0))), (None, None, None));
    }

    #[test]
    fn a_cut_or_huge_or_spoiled_file_gives_no_text_or_its_own() {
        let system = Path::new(&std::env::var_os("SystemRoot").unwrap()).join(r"System32\version.dll");
        let whole = std::fs::read(&system).unwrap();
        let keys = ["ProductName", "OriginalFilename"];
        let own = version_texts(&system, keys);
        assert!(own[0].is_some(), "{own:?}");
        let folder = std::env::temp_dir().join(format!("larp-version-texts-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("a.dll");
        for part in [0, 1, 64, 512, 4096, whole.len() / 2, whole.len() - whole.len() / 8] {
            std::fs::write(&file, &whole[..part]).unwrap();
            let said = version_texts(&file, keys);
            assert!(said.iter().zip(&own).all(|(said, own)| said.is_none() || said == own), "{part}: {said:?}");
        }
        // 256 MB of nothing behind it.
        std::fs::write(&file, &whole).unwrap();
        std::fs::OpenOptions::new().write(true).open(&file).unwrap().set_len(256 << 20).unwrap();
        assert_eq!(version_texts(&file, keys), own);
        // The lengths in its resource spoiled, each in turn: the block of a text begins with its length and its value's.
        let name: Vec<u8> = "ProductName\0".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let at = whole.windows(name.len()).rposition(|w| w == name).expect("its text") - 6;
        for spoiled in [at, at + 2] {
            for value in [0u16, 1, 0x7fff, 0xffff] {
                let mut bytes = whole.clone();
                bytes[spoiled..spoiled + 2].copy_from_slice(&value.to_le_bytes());
                std::fs::write(&file, &bytes).unwrap();
                let said = version_texts(&file, keys);
                assert!(said.iter().flatten().all(|t| t.len() < 4096), "{said:?}");
            }
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    const PACKAGED: &str = r"C:\Users\someone\LumeGX\bin\D3D12\D3D12Core.dll";

    #[test]
    fn two_cards_without_enhanced_barriers_and_no_packaged_runtime() {
        let why = reason(&Error::new(
            DXGI_ERROR_UNSUPPORTED,
            "the host device has no D3D12 enhanced barriers (D3D12_OPTIONS12.EnhancedBarriersSupported), which the layer requires",
        ));
        assert_eq!(why, "no D3D12 enhanced barriers");
        let cards = [("AMD Radeon(TM) RX 5600M Series".to_owned(), why.clone()), ("AMD Radeon(TM) Graphics".to_owned(), why.clone())];
        let system = Path::new(r"C:\WINDOWS\SYSTEM32\D3D12Core.dll");
        let runtime = runtime_words(Some((system, "10.0.19041.1".into())), Path::new(PACKAGED), None);
        let line = words(&cards, Some(&why), &runtime, true);
        assert_eq!(
            line,
            "LumeGX cannot use this PC's graphics. AMD Radeon(TM) RX 5600M Series: no D3D12 enhanced barriers; AMD \
             Radeon(TM) Graphics: no D3D12 enhanced barriers. D3D12 runtime: 10.0.19041.1, Windows' own D3D12Core.dll; \
             bin\\D3D12\\D3D12Core.dll is missing: open the LumeGX launcher and let it download it"
        );
        // All of it in what the launcher shows of a line, with `larp: ` or `Error: `
        // before it, and nothing the next start or the launcher takes for a card failure.
        assert!(line.len() + 7 <= 300, "{}", line.len());
        assert!(!line.contains("host GPU failure") && !line.contains("device removed"));
    }

    #[test]
    fn a_removed_device_and_one_that_was_never_made() {
        let removed = reason(&Error::from_hresult(DXGI_ERROR_DEVICE_REMOVED));
        assert!(removed.contains("dxgi.dll") && !removed.contains("device removed") && !removed.contains("0x887"));
        let made = reason(&Error::from_hresult(E_OUTOFMEMORY));
        assert!(made.starts_with("no D3D12 device (0x8007000e: "), "{made}");
        let ours = Some((Path::new(r"c:\users\SOMEONE\LumeGX\bin\d3d12\D3D12Core.dll"), "1.620.2.0".to_owned()));
        let runtime = runtime_words(ours, Path::new(PACKAGED), Some("1.620.2.0".into()));
        assert_eq!(runtime, r"D3D12 runtime: 1.620.2.0, bin\D3D12\D3D12Core.dll");
        assert!(words(&[], Some(&made), &runtime, false).contains("no graphics card with D3D12 was found: no D3D12 device"));
        let unused = runtime_words(None, Path::new(PACKAGED), Some("1.620.2.0".into()));
        assert!(unused.contains("none loaded") && unused.contains("not used"));
        assert!(!unused.contains("someone"));
    }

    #[test]
    fn an_old_card_with_the_packaged_runtime_is_told_so() {
        let ours = Some((Path::new(PACKAGED), "1.620.2.0".to_owned()));
        let runtime = runtime_words(ours, Path::new(PACKAGED), Some("1.620.2.0".into()));
        let line = words(&[("Radeon RX 590 Series".into(), "no D3D12 enhanced barriers".into())], None, &runtime, false);
        assert!(line.ends_with("RX Vega and Radeon VII with some drivers; for RX 400/500 we know of no driver that does. Try the newest for your card"), "{line}");
        assert!(line.len() + 7 <= 300, "{}", line.len());
        // One of a generation that has them: its driver is too old.
        let line = words(&[("AMD Radeon RX 5700 XT".into(), "no D3D12 enhanced barriers".into())], None, &runtime, true);
        assert!(line.ends_with("This card can run it: update its driver (AMD Software: Adrenalin Edition)"), "{line}");
        assert!(line.len() + 7 <= 300, "{}", line.len());
    }

    #[test]
    fn a_files_version_is_read() {
        let system = std::env::var("SystemRoot").unwrap();
        let version = file_version(&Path::new(&system).join(r"System32\d3d12.dll")).unwrap();
        assert!(version.starts_with("10.0."), "{version}");
        assert_eq!(file_version(Path::new("no such file.dll")), None);
    }
}
