//! Programs that draw into the game's picture beside us (a mod's menu, an overlay, ReShade), as
//! far as the layer helps them to the right queue and names them in the log.
//!
//! A list that writes a buffer of the swap chain has to run on the queue the swap chain has;
//! on another the card is lost (0x887A002B, `crate::presentqueue`'s tests). Some of these programs
//! do not ask which that is, but keep the first queue they see a list on. The layer has a second
//! direct queue, for the title's compute lists, so that must not be it: an empty list goes to the
//! graphics queue as soon as it is made ([`first_list`]). One that comes later, or that keeps the
//! last queue it saw, is not helped by that.

use std::path::Path;
use std::time::Duration;

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::{Interface, Result};

/// An empty list runs on `graphics` before any other queue of the host's has one
/// (`LARP_GRAPHICS_FIRST=0`: not).
pub(crate) fn first_list(device: &ID3D12Device, graphics: &ID3D12CommandQueue) {
    if !crate::fgcar::on_unless_off("LARP_GRAPHICS_FIRST") {
        tracing::info!("host queues: no empty list on the graphics queue first (LARP_GRAPHICS_FIRST)");
        return;
    }
    match run_empty(device, graphics) {
        Ok(true) => tracing::info!("host queues: an empty list has run on the graphics queue, before any other queue has one"),
        Ok(false) => tracing::warn!("host queues: the empty list on the graphics queue has not run within a second"),
        Err(e) => tracing::warn!(error = %e, "host queues: no empty list on the graphics queue"),
    }
}

/// Whether an empty list sent to `queue` has run within a second.
fn run_empty(device: &ID3D12Device, queue: &ID3D12CommandQueue) -> Result<bool> {
    // SAFETY: plain creations; a closed list of ours, whose memory lives until it has run (or for good).
    unsafe {
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
        let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
        list.Close()?;
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
        let sent = [Some(list.cast::<ID3D12CommandList>()?)];
        queue.ExecuteCommandLists(&sent);
        let signalled = queue.Signal(&fence, 1);
        let ran = signalled.is_ok() && crate::presentqueue::reached(&fence, 1, Duration::from_secs(1));
        if !ran {
            // (The fence too: its signal is still to come.)
            std::mem::forget((allocator, list, sent, fence));
        }
        signalled.map(|()| ran)
    }
}

/// How the names of files begin that we load ourselves, from wherever they lie: the game's own as we
/// map it (`larp-image-...`), what we ship, and the upscalers.
const OURS: [&str; 15] = [
    "larp", "d3d12core", "d3d12sdklayers", "amd_fidelityfx", "nvngx", "nvlowlatency", "libxe", "igxess", "helixsr", "msvcp", "vcruntime",
    "concrt", "dstorage", "dxcompiler", "dxil",
];

/// The names of the programs among the loaded `modules` (full paths) that are neither Windows' nor
/// ours; one from our own `folder` with what `product` says of its file.
fn foreign(modules: &[String], folder: &str, windows: &str, product: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let plain = |path: &str| path.trim_start_matches(r"\\?\").replace('/', r"\").to_lowercase();
    let inside = |folder: &str| format!(r"{}\", plain(folder).trim_end_matches('\\'));
    let (folder, windows) = (inside(folder), inside(windows));
    let mut names: Vec<String> = modules
        .iter()
        .filter(|m| !plain(m).starts_with(&windows))
        .filter_map(|m| {
            let name = plain(m).rsplit('\\').next()?.to_owned();
            // (OptiScaler can go by one of these too, as `nvngx.dll`.)
            if OURS.iter().any(|ours| name.starts_with(ours)) && !crate::optiscaler::named(&[product(m)]) {
                return None;
            }
            if folder == r"\" || !plain(m).starts_with(&folder) {
                return Some(name);
            }
            Some(format!("{name} (beside LumeGX, {})", product(m).unwrap_or_else(|| "its file names no product".to_owned())))
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Other programs' modules in this process, by name: what may stand between us and the swap chain.
pub(crate) fn names() -> String {
    const MOST: usize = 40;
    let folder = crate::uploadheaps::own_folder().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let windows = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
    let product = |path: &str| {
        let [product] = crate::nodevice::version_texts(Path::new(path), ["ProductName"]);
        product
    };
    let mut names = foreign(&crate::uploadheaps::loaded_modules(), &folder, &windows, product);
    let more = names.len().saturating_sub(MOST);
    names.truncate(MOST);
    match (names.is_empty(), more) {
        (true, _) => "none".to_owned(),
        (_, 0) => names.join(", "),
        _ => format!("{} and {more} more", names.join(", ")),
    }
}

/// The host's queues a guessing program can take for the swap chain's: those of the direct type.
fn direct_queues(copy: bool, presents: bool) -> String {
    let mut queues = vec!["graphics", "compute (the game's compute work)"];
    if copy {
        queues.push("copy (LARP_COPY_ON_GRAPHICS, or after a lost card)");
    }
    if presents {
        queues.push("the presents' own");
    }
    queues.join(", ")
}

/// Says, as the swap chain has been made, on which queue it is, which direct queues there are, and
/// who else is in the process.
pub(crate) fn say() {
    let own = crate::presentqueue::own().is_some();
    let chain = if crate::xefg::presents() {
        "Intel's library's choice"
    } else if crate::fsrfg::proxy() {
        "AMD's library's choice"
    } else if own {
        "a queue of its own (LARP_FG_PRESENT_QUEUE)"
    } else {
        "the graphics queue"
    };
    tracing::info!(
        "swap chain: presents from {chain}; direct queues of LumeGX: {}; other programs' modules: {}",
        direct_queues(crate::allocators::copies_on_graphics(), own),
        names()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_beside_us_is_named_with_its_product_and_ours_are_not() {
        let modules = [
            r"C:\Windows\System32\dxgi.dll",
            r"D:\Game\bin\larp.exe",
            r"D:\Game\bin\D3D12\D3D12Core.dll",
            r"D:\Game\bin\fsr\amd_fidelityfx_loader_dx12.dll",
            r"D:\Game\bin\dxgi.dll",
            r"\\?\D:\Game\bin\mods\menu.asi",
            r"C:\Program Files (x86)\RivaTuner Statistics Server\RTSSHooks64.dll",
            r"D:\Game\binary\other.dll",
            r"C:\Users\a\AppData\Local\Temp\larp-image-2d3fbea0ca5034e7.dll",
            r"E:\deps\helixsr\helixsr.dll",
            r"D:\Game\bin\nvngx.dll",
        ]
        .map(str::to_owned);
        let product = |path: &str| {
            let said = if path.ends_with("dxgi.dll") { "ReShade" } else if path.ends_with("nvngx.dll") { "OptiScaler" } else { return None };
            Some(said.to_owned())
        };
        for folder in [r"D:\Game\bin", r"d:\game\BIN\"] {
            assert_eq!(
                foreign(&modules, folder, r"C:\WINDOWS", product),
                [
                    "dxgi.dll (beside LumeGX, ReShade)",
                    "menu.asi (beside LumeGX, its file names no product)",
                    "nvngx.dll (beside LumeGX, OptiScaler)",
                    "other.dll",
                    "rtsshooks64.dll"
                ]
            );
        }
        // No folder known: all but Windows' own and ours.
        assert_eq!(foreign(&modules, "", r"C:\Windows", product), ["dxgi.dll", "menu.asi", "nvngx.dll", "other.dll", "rtsshooks64.dll"]);
        assert!(foreign(&[], "", "", product).is_empty());
    }

    #[test]
    fn every_direct_queue_is_named() {
        assert_eq!(direct_queues(false, false), "graphics, compute (the game's compute work)");
        let all = direct_queues(true, true);
        assert!(all.contains("copy (") && all.ends_with("the presents' own"), "{all}");
        assert_eq!(crate::queues::COMPUTE_TYPE, D3D12_COMMAND_LIST_TYPE_DIRECT, "else it is no direct queue any more");
    }

    #[test]
    #[ignore = "needs a card"]
    fn an_empty_list_runs_first_and_the_card_stays() {
        // SAFETY: plain creations and a query.
        unsafe {
            let device = crate::host::create_host_device().expect("a device");
            let desc = D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() };
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&desc).expect("a queue");
            assert!(run_empty(&device, &queue).expect("sent"));
            device.GetDeviceRemovedReason().expect("the card stays");
        }
    }
}
