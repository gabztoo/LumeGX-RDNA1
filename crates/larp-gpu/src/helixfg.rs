//! HelixSR's own frame generation, an experiment: a `nvngx_dlssg.dll` with NGX's exports that runs on any card.
//! Never shipped with the layer and never chosen by itself. It is made, evaluated and let go as NGX's feature
//! is ([`crate::dlssfg`]), through an NGX of its own beside the upscaler's ([`crate::dlss`]).
//!
//! It is looked for at start and read as a file ([`find`]); it is loaded and its code runs from the first time it is
//! to generate ([`ngx`]). A mark on disk stands from then until its first pictures are through ([`Mark`]): a run that
//! ended in between leaves it, and the next one refuses the DLL until the player chooses it anew. Its settings lie beside it in a `helixsr.ini`, the name HelixSR's upscaler uses too, so it
//! has a folder of its own, `fg`. With `LatencyPacing` on there it makes the game wait: the waiting is ours, so it
//! is refused until that says off.

use std::ffi::{CStr, c_void};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use crate::dlss::{self, Ngx};

/// The frames it generates to one of the title's. It has more (up to five); one until it has been seen to work.
pub(crate) const MOST: u32 = 1;

const DLL: &str = "nvngx_dlssg.dll";

/// Its folder beside HelixSR's own DLL.
const FOLDER: &str = "fg";

/// An export NVIDIA's DLL of the same name does not have.
const OWN: &CStr = c"HelixSR_NgxFgVersion";

static FOUND: OnceLock<PathBuf> = OnceLock::new();

/// Where it may lie: only where `named` (`LARP_HELIXSR_FG`, the DLL or its folder) says, if it says; else in `fg`
/// beside HelixSR's core and beside its base folder (`core` may be Preset K's, one folder down), and in the
/// layer's `helixsr\fg`.
fn places(named: Option<&str>, core: Option<&str>, layer: Option<&Path>) -> Vec<PathBuf> {
    if let Some(named) = named {
        let named = PathBuf::from(named);
        return vec![if named.extension().is_some_and(|e| e.eq_ignore_ascii_case("dll")) { named } else { named.join(DLL) }];
    }
    let core = core.map(Path::new).and_then(Path::parent);
    let mut places: Vec<PathBuf> = Vec::new();
    for folder in [core.map(Path::to_owned), core.and_then(Path::parent).map(Path::to_owned), layer.map(|l| l.join("helixsr"))] {
        let Some(place) = folder.map(|f| f.join(FOLDER).join(DLL)) else { continue };
        if !places.contains(&place) {
            places.push(place);
        }
    }
    places
}

/// Whether the settings beside the DLL leave the waiting to us (its default is on).
fn leaves_pacing(ini: &str) -> bool {
    ini.lines().filter_map(|l| l.split(';').next()?.split_once('=')).any(|(key, value)| {
        key.trim().eq_ignore_ascii_case("LatencyPacing") && matches!(value.trim().to_ascii_lowercase().as_str(), "off" | "0" | "false")
    })
}

/// Whether the DLL at `path` is the one meant, read as a file: nothing of it is mapped or run.
fn check(path: &Path) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|why| format!("{} could not be read: {why}", path.display()))?;
    let image = larp_pe::ImageInfo::parse(&bytes).map_err(|why| format!("{} is no library: {why}", path.display()))?;
    let has = |name: &&CStr| image.exports.iter().any(|e| e.name.as_deref().map(str::as_bytes) == Some(name.to_bytes()));
    if let Some(missing) = dlss::EXPORTS.iter().chain([&OWN]).find(|name| !has(name)) {
        return Err(format!("{} is not HelixSR's frame generation: no {}", path.display(), missing.to_string_lossy()));
    }
    let ini = path.with_file_name("helixsr.ini");
    if !std::fs::read_to_string(&ini).is_ok_and(|text| leaves_pacing(&text)) {
        return Err(format!("{} has to say LatencyPacing = off: the layer times the pictures", ini.display()));
    }
    Ok(())
}

/// The file that says a run was trying the DLL: there from its loading until its first pictures are through.
struct Mark(PathBuf);

impl Mark {
    fn set(&self) {
        use std::io::Write;
        // (On the disk before the DLL's code runs: what ends the game may end Windows too.)
        let set = std::fs::File::create(&self.0)
            .and_then(|mut f| f.write_all(b"HelixSR's frame generation is being tried\r\n").and_then(|()| f.sync_all()));
        if let Err(why) = set {
            tracing::warn!(path = %self.0.display(), "HelixSR frame generation: no mark could be left for the next start: {why}");
        }
    }

    fn clear(&self) {
        if let Err(why) = std::fs::remove_file(&self.0)
            && why.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(path = %self.0.display(), "HelixSR frame generation: the mark of its try could not be removed: {why}");
        }
    }

    fn is_there(&self) -> bool {
        self.0.is_file()
    }
}

static MARK: OnceLock<Mark> = OnceLock::new();

/// Set where the start found the mark of a run that ended; off again once the player chooses it anew.
static REFUSED: AtomicBool = AtomicBool::new(false);

/// Set once the DLL's code may have run: it can lead the process' loads of NVIDIA's DLL of its name to itself.
static LOADED: AtomicBool = AtomicBool::new(false);

/// Its pictures of this run, up to [`THROUGH`].
static MADE: AtomicU32 = AtomicU32::new(0);

/// So many pictures made: the card is done with the first by then, as the lists that make them take turns.
const THROUGH: u32 = 8;

/// The folder the mark is kept in (the title's data, which outlives the cache).
pub(crate) fn keep_mark_in(folder: &Path) {
    let _ = MARK.set(Mark(folder.join("helixsr-fg.trying")));
}

/// Whether it is refused for the mark of an earlier run.
pub(crate) fn refused() -> bool {
    REFUSED.load(Relaxed)
}

/// Why it is refused, for the log.
pub(crate) fn why_refused() -> String {
    let mark = MARK.get().map(|m| m.0.display().to_string()).unwrap_or_default();
    format!(
        "the game ended while it was loaded or made its first pictures last time; to try it again choose another frame \
         generator in F10 and then HelixSR, or delete {mark}"
    )
}

/// Whether its DLL was loaded in this run.
pub(crate) fn loaded() -> bool {
    LOADED.load(Relaxed)
}

/// The player chose it in the menu: a refusal ends.
pub(crate) fn chosen_anew() {
    if REFUSED.swap(false, Relaxed) {
        if let Some(mark) = MARK.get() {
            mark.clear();
        }
        tracing::info!("HelixSR frame generation: chosen anew, tried again");
    }
}

/// A picture of its was made.
pub(crate) fn made() {
    if MADE.load(Relaxed) < THROUGH && MADE.fetch_add(1, Relaxed) + 1 == THROUGH {
        survived();
    }
}

/// It was given up, or its first pictures are through: no mark for the next start, unless the card was lost.
pub(crate) fn survived() {
    // SAFETY: a live device.
    let there = crate::host::host().is_some_and(|host| unsafe { host.device.GetDeviceRemovedReason() }.is_ok());
    if let Some(mark) = MARK.get().filter(|_| there && loaded()) {
        mark.clear();
    }
}

/// Looks for it, once at start: the most frames it generates to one of the title's, or why it is not offered.
pub(crate) fn find() -> Result<u32, String> {
    let var = |name| std::env::var(name).ok().map(|v: String| v.trim().trim_matches('"').to_owned()).filter(|v| !v.is_empty());
    let layer = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_owned));
    let places = places(var("LARP_HELIXSR_FG").as_deref(), var("LARP_NGX_CORE").as_deref(), layer.as_deref());
    let Some(path) = places.iter().find(|p| p.is_file()) else {
        let looked: Vec<String> = places.iter().map(|p| p.display().to_string()).collect();
        return Err(format!("no file ({})", looked.join(", ")));
    };
    check(path)?;
    let _ = FOUND.set(path.clone());
    if MARK.get().is_some_and(Mark::is_there) {
        REFUSED.store(true, Relaxed);
        tracing::warn!("HelixSR frame generation: refused: {}", why_refused());
    }
    Ok(MOST)
}

/// Its NGX, loaded and started at the first call; or why not, the same each time.
pub(crate) fn ngx() -> Result<&'static Ngx, String> {
    static NGX: OnceLock<Result<Ngx, String>> = OnceLock::new();
    NGX.get_or_init(|| {
        use windows_sys::Win32::System::LibraryLoader::{LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
        let path = FOUND.get().ok_or("it was not found at start")?;
        let name = dlss::wide(&path.to_string_lossy());
        if let Some(mark) = MARK.get() {
            mark.set();
        }
        LOADED.store(true, Relaxed);
        // SAFETY: a terminated path; kept for the life of the process.
        let module = unsafe { LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
        if module.is_null() {
            return Err(format!("{} could not be loaded ({})", path.display(), std::io::Error::last_os_error()));
        }
        // (Which file ran, for a player's report.)
        let sha256 = larp_net::sha256_file(path).unwrap_or_else(|why| format!("not read: {why:#}"));
        tracing::info!(path = %path.display(), %sha256, "HelixSR frame generation: library loaded, to be started");
        let _held = dlss::lock();
        let ngx = dlss::start(module as usize, &path.to_string_lossy(), None)?;
        tracing::info!(layout = ngx.layout_name(), "HelixSR frame generation: library started");
        Ok(ngx)
    })
    .as_ref()
    .map_err(Clone::clone)
}

/// The name of a call and how its code begins.
type Entry = (&'static str, [u8; 16]);

/// The calls it could put itself into, as they are now: those between the layer and Windows for showing and
/// submitting, and the device's for memory, queues, descriptors and pipelines.
fn entries(swap_chain: *mut c_void, queue: *mut c_void, device: &ID3D12Device) -> Vec<Entry> {
    // (Their places in IDXGISwapChain1's and ID3D12CommandQueue's tables.)
    let mut calls = [("Present", swap_chain, 8), ("Present1", swap_chain, 22), ("ExecuteCommandLists", queue, 10)]
        // SAFETY: live objects of these interfaces: a table of at least that many functions.
        .map(|(name, object, slot): (_, *mut c_void, usize)| (name, unsafe { (*object.cast::<*const *const c_void>()).add(slot).read() }))
        .to_vec();
    macro_rules! of {
        ($object:expr, $($call:ident),+) => {{
            let table = Interface::vtable($object);
            calls.extend([$((stringify!($call), table.$call as *const c_void)),+]);
        }};
    }
    of!(
        device, CreateCommittedResource, CreateHeap, CreatePlacedResource, CreateReservedResource, CreateCommandQueue,
        CreateDescriptorHeap, CreateGraphicsPipelineState, CreateComputePipelineState
    );
    if let Ok(device) = device.cast::<ID3D12Device4>() {
        of!(&device, CreateCommittedResource1, CreateHeap1);
    }
    if let Ok(device) = device.cast::<ID3D12Device8>() {
        of!(&device, CreateCommittedResource2, CreatePlacedResource1);
    }
    if let Ok(device) = device.cast::<ID3D12Device10>() {
        of!(&device, CreateCommittedResource3, CreatePlacedResource2);
    }
    // SAFETY: functions of loaded code, longer than that or followed by more of it.
    calls.into_iter().map(|(name, code)| (name, unsafe { code.cast::<[u8; 16]>().read_unaligned() })).collect()
}

/// The calls that begin otherwise than before.
fn changed(before: &[Entry], now: &[Entry]) -> Vec<&'static str> {
    before.iter().zip(now).filter(|(b, n)| b != n).map(|(b, _)| b.0).collect()
}

/// Says once whether the library has put itself into Windows' own calls: called before the library is loaded, and
/// after its first generation (`generated`).
pub(crate) fn watch(swap_chain: *mut c_void, queue: *mut c_void, device: &ID3D12Device, generated: bool) {
    static BEFORE: OnceLock<Vec<Entry>> = OnceLock::new();
    static SAID: AtomicBool = AtomicBool::new(false);
    if SAID.load(Relaxed) || (!generated && BEFORE.get().is_some()) {
        return;
    }
    let now = entries(swap_chain, queue, device);
    let before = BEFORE.get_or_init(|| now.clone());
    if !generated || SAID.swap(true, Relaxed) {
        return;
    }
    let changed = changed(before, &now);
    if changed.is_empty() {
        tracing::info!(
            watched = now.len(),
            "HelixSR frame generation: first picture made; Windows' presents and submissions and the device's calls are untouched"
        );
    } else {
        tracing::warn!("HelixSR frame generation: since it was loaded these calls of Windows' begin with other code: {}", changed.join(", "));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_looked_for_beside_helixsr_or_only_where_named() {
        let layer = Path::new(r"C:\L\bin");
        let at = |s: &str| PathBuf::from(s);
        assert_eq!(places(None, Some(r"C:\L\bin\helixsr\helixsr.dll"), Some(layer)), [
            at(r"C:\L\bin\helixsr\fg\nvngx_dlssg.dll"),
            at(r"C:\L\bin\fg\nvngx_dlssg.dll"),
        ]);
        // Preset K's core lies one folder down.
        assert!(places(None, Some(r"D:\h\k\helixsr.dll"), None).contains(&at(r"D:\h\fg\nvngx_dlssg.dll")));
        assert_eq!(places(None, None, Some(layer)), [at(r"C:\L\bin\helixsr\fg\nvngx_dlssg.dll")]);
        assert_eq!(places(Some(r"E:\x"), Some(r"C:\h\helixsr.dll"), Some(layer)), [at(r"E:\x\nvngx_dlssg.dll")]);
        assert_eq!(places(Some(r"E:\x\other.DLL"), None, None), [at(r"E:\x\other.DLL")]);
    }

    #[test]
    fn its_own_pacing_has_to_be_off() {
        assert!(leaves_pacing("[DlssFrameGeneration]\r\nLatencyPacing = off ; ours\r\n"));
        assert!(!leaves_pacing("; LatencyPacing = off\nLatencyPacing = on\n"));
        assert!(!leaves_pacing("MaxGeneratedFrames = 5\n"));
    }

    #[test]
    fn a_run_that_ended_in_its_try_leaves_a_mark() {
        let dir = std::env::temp_dir().join(format!("larp-helixfg-mark-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mark = Mark(dir.join("m"));
        assert!(!mark.is_there());
        mark.clear();
        mark.set();
        assert!(mark.is_there() && Mark(dir.join("m")).is_there());
        mark.clear();
        assert!(!mark.is_there());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_call_that_begins_otherwise_is_named() {
        let before = [("Present", [1; 16]), ("CreateHeap", [2; 16])];
        assert!(changed(&before, &before).is_empty());
        assert_eq!(changed(&before, &[("Present", [1; 16]), ("CreateHeap", [0xE9; 16])]), ["CreateHeap"]);
    }

    #[test]
    fn another_library_or_no_library_is_refused() {
        let dir = std::env::temp_dir().join(format!("larp-helixfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(DLL);
        std::fs::write(&file, b"no library").unwrap();
        assert!(check(&file).unwrap_err().contains("no library"));
        let system = PathBuf::from(std::env::var("SystemRoot").unwrap()).join(r"System32\version.dll");
        assert!(check(&system).unwrap_err().contains("NVSDK_NGX_D3D12_Init_ProjectID"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
