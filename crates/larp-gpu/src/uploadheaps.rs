//! GPU upload heaps (`D3D12_HEAP_TYPE_GPU_UPLOAD`: card memory the CPU maps
//! through a large BAR) on Windows before 24H2, asked for unless
//! `LARP_UPLOAD_HEAPS_OPT_IN=0`.
//!
//! Windows' own D3D12 runtime offers these heaps from 24H2 (build 26100) on.
//! Before it, only the Agility SDK's runtime does, and only for a process that
//! asks for the experimental feature `D3D12GPUUploadHeapsOnUnsupportedOS`
//! before it makes its first device, with Windows' Developer Mode on (its
//! d3d12.h: "enable GPU upload heaps support on an unsupported OS, driver
//! support is still required").
//!
//! Larp-Navi and ReVIctory ask for it the same way (Navi on every such
//! Windows, as here). The request only changes what `crate::caps` finds: `gpu_upload_heaps`
//! stays the one gate of every path that uses such heaps, so a host that
//! refuses (no Developer Mode, a runtime without the feature, a driver
//! without support) goes on exactly as without the switch.
//!
//! Not asked for where a `dxgi.dll` or `d3d12.dll` in our own folder is loaded
//! ([`proxy_beside`]): such a file (OptiScaler, say) stands before Windows' own
//! and may have made a device as it loaded, which the request removes. The
//! runtime then gives that same removed device to the layer too, and the game
//! has none.
//!
//! `LARP_OWN_DLLS=trust`, for tests of another driver's set of DLLs in our folder: a `dxgi.dll` or
//! `d3d12.dll` there counts as Windows' own for this request and for the window's picture
//! (`crate::picturesize`). And what the card's maker has beside Direct3D is not asked, as it does not
//! know such a set's device: AMD's `amdxc64.dll` (`crate::antilag`), NVIDIA's `nvapi64.dll`
//! (`crate::reflex`) and Aftermath. Two exceptions: the shader heap setting is read
//! from NVIDIA's settings through `nvapi64.dll` at the start, which takes no device, and DLSS, where it
//! is chosen, takes ours. (AMD's FSR library may still look for its driver by itself.)
//! Where such a DLL lies there but another of its name is in use, the log says so ([`passed_over`]): the first one loaded
//! under a name is everybody's, and a mod's loader beside us can bring Windows' own in before ours is looked for.
//! Nothing else changes, and with OptiScaler's files beside us nothing at all. Whose the DLLs are is never guessed: whoever sets it says so.
//! The places that keep the rule: pictures put among the game's lists (`crate::fgplace`), where a
//! present is made in the middle of a submission, under its lock; and the queue of its own for the
//! presents (`crate::presentqueue`), which some sets' swap chains cannot take, with what the menu
//! and the launcher say of it. Both are frame generation's alone.

use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::D3D12EnableExperimentalFeatures;
use windows::core::GUID;

/// `D3D12GPUUploadHeapsOnUnsupportedOS` (d3d12.h of the Agility SDK 1.615 and
/// later).
const GPU_UPLOAD_HEAPS_ON_UNSUPPORTED_OS: GUID = GUID::from_u128(0x45dc51f3_767f_4588_b206_0baa2b16fbae);

/// The first Windows build whose own runtime offers GPU upload heaps (24H2).
const NATIVE_FROM_BUILD: u32 = 26100;

/// What [`opt_in`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OptIn {
    /// `LARP_UPLOAD_HEAPS_OPT_IN=0`: nothing asked.
    NotAsked,
    /// Under Wine (vkd3d-proton reads no such request): nothing asked.
    Wine,
    /// Windows offers the heaps itself at this build: nothing asked.
    Native,
    /// Another program's `dxgi.dll` or `d3d12.dll` runs from our folder: nothing asked.
    Proxy,
    /// Asked, and granted.
    Granted,
    /// Asked, and refused with this HRESULT.
    Refused(i32),
}

/// Whether the request is made, for Windows build `build` (0: not known),
/// whether this is Wine, and the value of the switch; `Err` says why not.
fn should_ask(build: u32, wine: bool, switch: Option<&str>) -> Result<(), OptIn> {
    if switch.is_some_and(|v| {
        let v = v.trim();
        v == "0" || v.eq_ignore_ascii_case("off") || v.eq_ignore_ascii_case("false")
    }) {
        return Err(OptIn::NotAsked);
    }
    if wine {
        return Err(OptIn::Wine);
    }
    if build >= NATIVE_FROM_BUILD {
        return Err(OptIn::Native);
    }
    Ok(())
}

/// The names besides `dxgi.dll` and `d3d12.dll` under which OptiScaler is put beside a game. Other
/// mods that never touch Direct3D use them too, so they count only with its files there.
const OPTISCALER_AS: [&str; 6] = ["winmm.dll", "version.dll", "dbghelp.dll", "wininet.dll", "winhttp.dll", "optiscaler.dll"];

/// The `dxgi.dll` or `d3d12.dll` among the loaded `modules` (full paths) that
/// lies in `folder` itself, whatever the case of either; with `optiscaler`'s files in it, one of
/// [`OPTISCALER_AS`] as well. Windows' own lies in its system folder.
fn proxy_beside<'a>(folder: &str, modules: &'a [String], optiscaler: bool) -> Option<&'a str> {
    let plain = |path: &str| path.trim_start_matches(r"\\?\").replace('/', r"\").to_lowercase();
    let folder = plain(folder);
    let folder = folder.trim_end_matches('\\');
    modules.iter().map(String::as_str).find(|module| {
        plain(module).rsplit_once('\\').is_some_and(|(dir, name)| {
            dir == folder && (matches!(name, "dxgi.dll" | "d3d12.dll") || optiscaler && OPTISCALER_AS.contains(&name))
        })
    })
}

/// The full paths of the modules loaded in this process.
pub(crate) fn loaded_modules() -> Vec<String> {
    use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
    use windows_sys::Win32::System::ProcessStatus::K32EnumProcessModules;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut modules = vec![std::ptr::null_mut(); 1024];
    let mut bytes = 0u32;
    let size = size_of_val(modules.as_slice()) as u32;
    // SAFETY: this process, a buffer of `size` bytes and a place for the count.
    if unsafe { K32EnumProcessModules(GetCurrentProcess(), modules.as_mut_ptr(), size, &mut bytes) } == 0 {
        return Vec::new();
    }
    modules.truncate(bytes as usize / size_of::<usize>());
    let mut wide = vec![0u16; 32 << 10];
    modules
        .into_iter()
        .filter_map(|module| {
            // SAFETY: a buffer of the length given; a module gone since gives 0.
            let n = unsafe { GetModuleFileNameW(module, wide.as_mut_ptr(), wide.len() as u32) } as usize;
            (n != 0).then(|| String::from_utf16_lossy(&wide[..n]))
        })
        .collect()
}

/// The folder `larp.exe` runs from, where a proxy is put.
pub(crate) fn own_folder() -> Option<std::path::PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.to_owned())
}

/// The `dxgi.dll` or `d3d12.dll` of another program that runs from our own
/// folder (OptiScaler, say, that one under any name and from a folder for mods too), by its name. Read once: such a file is loaded with
/// the process, before the first device.
pub fn proxy() -> Option<&'static str> {
    static PROXY: OnceLock<Option<String>> = OnceLock::new();
    PROXY
        .get_or_init(|| {
            let folder = own_folder()?;
            let modules = loaded_modules();
            if let Some(path) = proxy_beside(&folder.to_string_lossy(), &modules, optiscaler_in(&folder)) {
                return Some(path.rsplit('\\').next().unwrap_or(path).to_owned());
            }
            // OptiScaler under any other name, by what its file says of itself.
            Some(crate::optiscaler::dll()?.file_name()?.to_string_lossy().into_owned())
        })
        .as_deref()
}

/// Whether OptiScaler's files lie in `folder`, under whatever name its DLL goes.
fn optiscaler_in(folder: &std::path::Path) -> bool {
    folder.join("OptiScaler.ini").exists() || folder.join("OptiScaler").is_dir()
}

/// Whether the value of `LARP_OWN_DLLS` is `trust`; `Err`: a value that is not known.
fn trust_asked(value: Option<&str>) -> Result<bool, &str> {
    match value.map(str::trim) {
        None | Some("" | "0") => Ok(false),
        Some(v) if v.eq_ignore_ascii_case("trust") => Ok(true),
        Some(v) => Err(v),
    }
}

/// `LARP_OWN_DLLS=trust`, and no OptiScaler beside us: its DLL may have made a device as it loaded,
/// which the request removes, and the game would have none. Said once, at the first look, before the
/// first device.
pub(crate) fn trusted() -> bool {
    static TRUST: OnceLock<bool> = OnceLock::new();
    *TRUST.get_or_init(|| {
        let value = std::env::var("LARP_OWN_DLLS").ok();
        let trust = trust_asked(value.as_deref()).unwrap_or_else(|v| {
            tracing::warn!("LARP_OWN_DLLS={v:?} is not known (trust, or unset): not used");
            false
        });
        let folder = own_folder().unwrap_or_default();
        if trust && optiscaler_in(&folder) {
            tracing::warn!("LARP_OWN_DLLS=trust: ignored, as OptiScaler's files lie beside larp.exe: with it the game may not start");
            return false;
        }
        if trust {
            let (path, modules) = (folder.to_string_lossy(), loaded_modules());
            let beside = files_in(&folder);
            if let Some(said) = passed_over_words(&passed_over(&path, &beside, &modules), &beside) {
                tracing::warn!("{said}");
            }
            let there = own_dlls(&path, &modules);
            tracing::warn!(
                "LARP_OWN_DLLS=trust (for tests): {} in LumeGX's own folder counts as Windows' own for the window's \
                 picture and for the request for GPU upload heaps; the card maker's own interfaces (Anti-Lag 2, Reflex, \
                 Aftermath) are not asked, but for the shader heap setting read through nvapi64.dll at the start and for DLSS, \
                 which takes this device where it is chosen",
                if there.is_empty() { "no DLL, as none is loaded,".to_owned() } else { there.join(" and ") }
            );
        }
        trust
    })
}

/// Names under which mods' loaders lie beside a game: Windows' own DLLs that a program loads at its start.
/// (Not the other Direct3D DLLs: they belong to a set such as DXVK's.)
const LOADERS: [&str; 11] = [
    "xinput1_4.dll", "xinput1_3.dll", "xinput9_1_0.dll", "dinput8.dll", "dinput.dll", "dsound.dll", "version.dll", "winmm.dll",
    "wininet.dll", "winhttp.dll", "dbghelp.dll",
];

/// The `d3d12.dll` and `dxgi.dll` among `beside`, the names of the files in `folder`, that are not in use while another
/// of the same name is, by the loaded `modules`: each one's path and the other's.
fn passed_over(folder: &str, beside: &[String], modules: &[String]) -> Vec<(String, String)> {
    let ours = own_dlls(folder, modules);
    let there = beside.iter().filter(|file| ["d3d12.dll", "dxgi.dll"].iter().any(|dll| file.eq_ignore_ascii_case(dll)));
    there
        .filter(|file| !ours.iter().any(|own| own.eq_ignore_ascii_case(file)))
        .filter_map(|file| {
            let used = modules.iter().find(|m| m.rsplit(['\\', '/']).next().is_some_and(|name| name.eq_ignore_ascii_case(file)))?;
            Some((format!(r"{}\{file}", folder.trim_end_matches('\\')), used.clone()))
        })
        .collect()
}

/// What the log says of [`passed_over`]'s `dlls`, with the loaders ([`LOADERS`]) among `beside`.
fn passed_over_words(dlls: &[(String, String)], beside: &[String]) -> Option<String> {
    let pairs: Vec<String> = dlls.iter().map(|(ours, used)| format!("{ours} is not in use, but {used}")).collect();
    let loaders: Vec<&str> = beside.iter().map(String::as_str).filter(|file| LOADERS.iter().any(|name| file.eq_ignore_ascii_case(name))).collect();
    let why = if loaders.is_empty() {
        "something loaded that one first".to_owned()
    } else {
        format!("a possible reason is {} beside larp.exe: if it is a mod's loader, it may have loaded that one first; try without it", loaders.join(" and "))
    };
    (!pairs.is_empty()).then(|| format!("LARP_OWN_DLLS=trust: {}; {why}", pairs.join("; ")))
}

/// The names of the files in `folder`.
fn files_in(folder: &std::path::Path) -> Vec<String> {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut names: Vec<String> = files.filter(|f| f.path().is_file()).map(|f| f.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

/// Why an interface of the card's maker, beside Direct3D, is not to be asked, if it is not:
/// `LARP_OWN_DLLS=trust`.
pub(crate) fn maker_left_alone() -> Result<(), String> {
    left_alone(trusted())
}

fn left_alone(trust: bool) -> Result<(), String> {
    if trust { Err("not asked, as LARP_OWN_DLLS=trust is set: the card maker's software does not know this device".to_owned()) } else { Ok(()) }
}

/// The names of the `dxgi.dll` and `d3d12.dll` in `folder` among `modules`.
fn own_dlls(folder: &str, modules: &[String]) -> Vec<String> {
    let own = modules.iter().filter(|module| proxy_beside(folder, std::slice::from_ref(*module), false).is_some());
    own.map(|m| m.rsplit('\\').next().unwrap_or(m).to_owned()).collect()
}

/// [`proxy`], unless `LARP_OWN_DLLS=trust` has it count as Windows' own ([`trusted`]: what is there
/// then is a `dxgi.dll` or `d3d12.dll`, as the other names are OptiScaler's).
fn proxy_not_trusted() -> Option<&'static str> {
    if trusted() { None } else { proxy() }
}

/// Whether a way of showing pictures that other programs' hooks have not been tried
/// with (`what`, for the log, by its switch `switch`) is taken: `asked`, and no
/// [`proxy`], but where `LARP_OWN_DLLS=trust` counts. OptiScaler and the like stand
/// between us and every present and every change of the swap chain's buffers.
pub(crate) fn without_untrusted_proxy(asked: bool, what: &str, switch: &str) -> bool {
    alone(asked, proxy_not_trusted(), what, switch)
}

fn alone(asked: bool, proxy: Option<&str>, what: &str, switch: &str) -> bool {
    let Some(proxy) = proxy.filter(|_| asked) else { return asked };
    tracing::info!(
        "{what}: off, as in 1.0.13, as a {proxy} beside LumeGX is loaded (another program's, such as OptiScaler); {switch} does not change that"
    );
    false
}

/// Windows' build number (`RtlGetVersion`, which no compatibility shim
/// changes); 0 if not known.
fn windows_build() -> u32 {
    #[repr(C)]
    struct VersionInfo {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        csd: [u16; 128],
    }
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut VersionInfo) -> i32;
    }
    let mut v = VersionInfo { size: size_of::<VersionInfo>() as u32, major: 0, minor: 0, build: 0, platform: 0, csd: [0; 128] };
    // SAFETY: an OSVERSIONINFOW with its size set; the call only fills it.
    if unsafe { RtlGetVersion(&mut v) } != 0 { 0 } else { v.build }
}

/// Asks the D3D12 runtime for `D3D12GPUUploadHeapsOnUnsupportedOS` unless
/// `LARP_UPLOAD_HEAPS_OPT_IN=0`, on a Windows before 24H2, and says what came
/// of it in the log. Must run before the process makes its first D3D12
/// device (the request removes devices made before it). Once per process.
pub(crate) fn opt_in() -> OptIn {
    static DONE: OnceLock<OptIn> = OnceLock::new();
    *DONE.get_or_init(|| {
        // (Said at the start, also where nothing is asked.)
        trusted();
        let build = windows_build();
        let switch = std::env::var("LARP_UPLOAD_HEAPS_OPT_IN").ok();
        let ask = should_ask(build, crate::host::on_wine(), switch.as_deref()).and_then(|()| {
            let Some(proxy) = proxy_not_trusted() else { return Ok(()) };
            tracing::info!(
                "GPU upload heaps (LARP_UPLOAD_HEAPS_OPT_IN): not asked for, as a {} beside LumeGX is loaded (another \
                 program's, such as OptiScaler): a device it has made already would be removed by the request",
                proxy
            );
            Err(OptIn::Proxy)
        });
        let out = match ask {
            Err(why) => why,
            // SAFETY: one GUID and no configuration structs, before any device.
            Ok(()) => match unsafe { D3D12EnableExperimentalFeatures(1, &GPU_UPLOAD_HEAPS_ON_UNSUPPORTED_OS, None, None) } {
                Ok(()) => OptIn::Granted,
                Err(e) => OptIn::Refused(e.code().0),
            },
        };
        match out {
            // Said above, with the file.
            OptIn::Proxy => {}
            OptIn::NotAsked => tracing::info!("GPU upload heaps: LARP_UPLOAD_HEAPS_OPT_IN=0, nothing asked"),
            OptIn::Wine => tracing::info!("GPU upload heaps (LARP_UPLOAD_HEAPS_OPT_IN): under Wine, nothing asked"),
            OptIn::Native => tracing::info!(
                build,
                "GPU upload heaps (LARP_UPLOAD_HEAPS_OPT_IN): this Windows offers them itself (24H2 or later), nothing asked"
            ),
            OptIn::Granted => tracing::info!(
                build,
                "GPU upload heaps (LARP_UPLOAD_HEAPS_OPT_IN): the request for Windows before 24H2 was granted; \
                 the `host can:` line says whether the driver has them"
            ),
            OptIn::Refused(hr) => tracing::info!(
                build,
                hr = format_args!("{:#010x}", hr as u32),
                "GPU upload heaps (LARP_UPLOAD_HEAPS_OPT_IN): the request was refused (Developer Mode off, or a runtime \
                 without the feature); the host goes on without them"
            ),
        }
        out
    })
}

#[cfg(test)]
mod tests {
    use super::{alone, left_alone, optiscaler_in, own_dlls, passed_over, passed_over_words, trust_asked, NATIVE_FROM_BUILD, OptIn, loaded_modules, own_folder, proxy_beside, should_ask};

    #[test]
    fn a_proxy_is_a_dxgi_or_d3d12_in_our_own_folder_only() {
        let list = |paths: &[&str]| paths.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>();
        let bin = r"D:\Games\LumeGX\bin";
        let windows = [r"D:\Games\LumeGX\bin\larp.exe", r"C:\WINDOWS\System32\dxgi.dll", r"C:\Windows\SYSTEM32\d3d12.dll"];
        assert_eq!(proxy_beside(bin, &list(&windows), false), None, "Windows' own");
        for proxy in [r"D:\Games\LumeGX\bin\dxgi.dll", r"d:\games\lumegx\BIN\DXGI.DLL", r"\\?\D:\Games\LumeGX\bin\D3D12.dll"] {
            let mut with = list(&windows);
            with.push(proxy.to_owned());
            assert_eq!(proxy_beside(bin, &with, false), Some(proxy));
            assert_eq!(proxy_beside(&format!(r"\\?\{bin}\"), &with, false), Some(proxy));
        }
        // The Agility SDK's files, a folder below or beside, another name.
        let others = [
            r"D:\Games\LumeGX\bin\D3D12\D3D12Core.dll",
            r"D:\Games\LumeGX\bin\D3D12\d3d12.dll",
            r"D:\Games\LumeGX\bin2\dxgi.dll",
            r"D:\Games\LumeGX\bin\nvngx.dll",
            r"dxgi.dll",
        ];
        assert_eq!(proxy_beside(bin, &list(&others), false), None);
        assert_eq!(proxy_beside("", &list(&windows), false), None);
        // OptiScaler under another name: known by its files, as other mods take such names too.
        let named = list(&[r"C:\Windows\System32\version.dll", r"D:\Games\LumeGX\bin\Version.dll"]);
        assert_eq!(proxy_beside(bin, &named, false), None);
        assert_eq!(proxy_beside(bin, &named, true), Some(r"D:\Games\LumeGX\bin\Version.dll"));
        assert_eq!(proxy_beside(bin, &list(&windows), true), None);
    }

    #[test]
    fn beside_a_proxy_what_was_not_tried_with_one_is_off() {
        assert!(alone(true, None, "a thing", "LARP_X") && !alone(false, None, "a thing", "LARP_X"));
        for proxy in ["dxgi.dll", "D3D12.dll"] {
            assert!(!alone(true, Some(proxy), "a thing", "LARP_X") && !alone(false, Some(proxy), "a thing", "LARP_X"));
        }
    }

    #[test]
    fn own_dlls_are_trusted_only_where_it_is_said() {
        assert_eq!([None, Some(""), Some("0"), Some("trust"), Some(" Trust ")].map(trust_asked), [false, false, false, true, true].map(Ok));
        for unknown in ["1", "on", "dxgi.dll"] {
            assert_eq!(trust_asked(Some(unknown)), Err(unknown));
        }
        assert!(left_alone(false).is_ok() && left_alone(true).is_err());
        let bin = r"D:\LumeGX\bin";
        let list = |paths: &[&str]| paths.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>();
        let windows = [r"C:\Windows\System32\dxgi.dll", r"D:\LumeGX\bin\D3D12\D3D12Core.dll"];
        assert!(own_dlls(bin, &list(&windows)).is_empty());
        let set = list(&[windows[0], windows[1], r"D:\LumeGX\bin\dxgi.dll", r"d:\lumegx\bin\D3D12.dll"]);
        assert_eq!(own_dlls(bin, &set), list(&["dxgi.dll", "D3D12.dll"]));
    }

    #[test]
    fn a_dll_beside_us_that_another_took_the_place_of_is_told() {
        let bin = r"D:\LumeGX\bin";
        let list = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        let beside = list(&["D3D12.dll", "dxgi.dll", "larp.exe", "xinput1_4.dll"]);
        let system = [r"C:\Windows\System32\d3d12.dll", r"C:\WINDOWS\SYSTEM32\dxgi.dll", r"D:\LumeGX\bin\xinput1_4.dll"];
        let over = passed_over(bin, &beside, &list(&system));
        assert_eq!(over, [
            (r"D:\LumeGX\bin\D3D12.dll".to_owned(), system[0].to_owned()),
            (r"D:\LumeGX\bin\dxgi.dll".to_owned(), system[1].to_owned()),
        ]);
        let said = passed_over_words(&over, &beside).unwrap();
        assert!(over.iter().all(|(ours, used)| said.contains(ours) && said.contains(used)) && said.contains("reason is xinput1_4.dll beside"), "{said}");
        // One of the two alone, and no loader there.
        let one = passed_over(bin, &beside, &list(&[system[0], r"d:\lumegx\BIN\DXGI.dll"]));
        assert!(one.len() == 1 && passed_over_words(&one, &beside[..3]).is_some_and(|s| s.contains("something loaded")), "{one:?}");
        // Ours in use, though it brings Windows' own in behind it; none there; none of the name loaded yet.
        assert!(passed_over(bin, &beside, &list(&[system[1], r"D:\LumeGX\bin\dxgi.dll"])).is_empty());
        assert!(passed_over(bin, &beside[2..], &list(&system)).is_empty());
        assert!(passed_over(bin, &beside, &list(&[r"D:\LumeGX\bin\D3D12\D3D12Core.dll"])).is_empty());
        assert_eq!(passed_over_words(&[], &beside), None);
        // The rest of such a set is no loader.
        let set = list(&["d3d10.dll", "d3d11.dll", "d3d12.dll", "d3d9.dll", "dxgi.dll"]);
        assert!(passed_over_words(&over, &set).is_some_and(|s| s.contains("something loaded")));
    }

    #[test]
    fn optiscaler_is_known_by_its_files() {
        let folder = std::env::temp_dir().join(format!("larp-own-dlls-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("dxgi.dll"), b"").unwrap();
        assert!(!optiscaler_in(&folder), "a DLL alone says nothing of whose it is");
        std::fs::write(folder.join("OptiScaler.ini"), b"").unwrap();
        assert!(optiscaler_in(&folder));
        std::fs::remove_file(folder.join("OptiScaler.ini")).unwrap();
        std::fs::create_dir(folder.join("OptiScaler")).unwrap();
        assert!(optiscaler_in(&folder));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn this_process_and_its_folder_are_read() {
        let exe = std::env::current_exe().unwrap().to_string_lossy().to_lowercase();
        let modules = loaded_modules();
        assert!(modules.iter().any(|m| m.to_lowercase() == exe), "{exe} in {modules:?}");
        assert_eq!(proxy_beside(&own_folder().unwrap().to_string_lossy(), &modules, false), None);
        assert_eq!(super::proxy(), None);
    }

    #[test]
    fn it_is_asked_unless_the_switch_says_no() {
        assert_eq!(should_ask(22631, false, None), Ok(()));
        assert_eq!(should_ask(22631, false, Some("0")), Err(OptIn::NotAsked));
        assert_eq!(should_ask(22631, false, Some(" off ")), Err(OptIn::NotAsked));
        assert_eq!(should_ask(22631, false, Some("")), Ok(()));
        assert_eq!(should_ask(22631, false, Some("auto")), Ok(()));
        assert_eq!(should_ask(22631, false, Some("1")), Ok(()));
        assert_eq!(should_ask(19045, false, Some(" ON ")), Ok(()));
    }

    #[test]
    fn a_windows_that_has_the_heaps_or_wine_is_not_asked() {
        assert_eq!(should_ask(NATIVE_FROM_BUILD, false, Some("1")), Err(OptIn::Native));
        assert_eq!(should_ask(26300, false, Some("1")), Err(OptIn::Native));
        assert_eq!(should_ask(NATIVE_FROM_BUILD - 1, false, Some("1")), Ok(()));
        assert_eq!(should_ask(22631, true, Some("1")), Err(OptIn::Wine));
        // A build that is not known is asked: the runtime refuses what it cannot do.
        assert_eq!(should_ask(0, false, Some("1")), Ok(()));
    }

    /// The request itself, on this PC (a Windows that needs none grants or refuses it all the
    /// same): a device can still be made after it. In a process of its own: it removes devices
    /// made before it.
    #[test]
    #[ignore = "changes the process's D3D12: run alone"]
    fn a_device_is_made_after_the_request() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Direct3D12::*;
        // SAFETY: as in `opt_in`.
        let asked = unsafe { D3D12EnableExperimentalFeatures(1, &super::GPU_UPLOAD_HEAPS_ON_UNSUPPORTED_OS, None, None) };
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain object creation and a query with its own size.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.expect("a device");
        let device = device.expect("a device");
        let mut o16 = D3D12_FEATURE_DATA_D3D12_OPTIONS16::default();
        // SAFETY: as above.
        let read = unsafe {
            device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS16, (&raw mut o16).cast(), size_of_val(&o16) as u32)
        };
        println!("asked {asked:?}, options {read:?}, heaps {}", o16.GPUUploadHeapSupported.as_bool());
        // SAFETY: a plain query.
        assert!(unsafe { device.GetDeviceRemovedReason() }.is_ok());
    }

    #[test]
    fn this_windows_build_is_read() {
        assert!(super::windows_build() >= 10_000);
    }
}
