//! Our own Vulkan driver for the RX 5000 cards, taken for this process alone. Nothing is installed: the driver lies in a
//! folder beside its manifest, and the Vulkan loader is told of that manifest before anything asks it for a card.

use std::path::{Path, PathBuf};

use crate::amdgen::AmdGen;
use crate::by_card;

/// `1`: the driver in the folder `lgxdrv` beside the program; a path: in that folder. Unset: as `1` where that folder has one.
pub const DRIVER: &str = "LGX_DRIVER";
const BESIDE: &str = "lgxdrv";
const MANIFEST: &str = "radv.json";
const LIBRARY: &str = "vulkan_radeon.dll";
/// What the loader reads, the second in its older versions. (It reads neither in a process with administrator rights.)
const LOADER: [&str; 2] = ["VK_DRIVER_FILES", "VK_ICD_FILENAMES"];
const CACHE: &str = "MESA_SHADER_CACHE_DIR";

/// The folder `said` names.
fn folder(said: &str, program: Option<&Path>) -> Option<PathBuf> {
    match said.trim() {
        "" | "0" => None,
        "1" => Some(program?.parent()?.join(BESIDE)),
        path => Some(path.into()),
    }
}

/// The manifest in `folder`, for a PC with `cards`; or why it is not taken. The driver was made for the RX 5000 cards and
/// has run on no other: it must not be tried on one.
fn manifest(folder: &Path, cards: &[(Option<AmdGen>, u64)]) -> Result<PathBuf, String> {
    if !by_card::all_rx5000(cards) {
        return Err("it is for a PC whose AMD cards are all Radeon RX 5000".into());
    }
    if let Some(missing) = [MANIFEST, LIBRARY].iter().find(|f| !folder.join(f).is_file()) {
        return Err(format!("{} has no {missing}", folder.display()));
    }
    Ok(folder.join(MANIFEST))
}

/// Whether the run was told to take our driver, by [`DRIVER`] or by naming it to the loader.
pub fn asked() -> bool {
    std::env::var(DRIVER).is_ok_and(|s| folder(&s, Some(Path::new("."))).is_some())
}

/// What [`DRIVER`] comes to with nothing said: the folder beside the program, where a driver is in it.
fn unsaid(program: Option<&Path>) -> Option<&'static str> {
    let folder = folder("1", program)?;
    [MANIFEST, LIBRARY].iter().all(|f| folder.join(f).is_file()).then_some("1")
}

/// Where the driver keeps its compiled programs: with the game's other caches. Not beside the driver, whose folder an update
/// of LumeGX copies and puts back whole.
fn kept(driver: &Path) -> PathBuf {
    let caches = larp_core::Config::load().and_then(|c| c.cache_subdir("driver"));
    caches.unwrap_or_else(|_| driver.join("cache"))
}

/// Names the driver of [`DRIVER`] to the Vulkan loader, if there is one and the loader was told of none. The manifest's
/// path, or why it was not taken.
///
/// # Safety
/// No other thread reads or writes the environment, and nothing has loaded Vulkan yet.
pub unsafe fn choose() -> Option<Result<PathBuf, String>> {
    let program = std::env::current_exe().ok();
    let said = std::env::var(DRIVER).ok().or_else(|| unsaid(program.as_deref()).map(str::to_owned))?;
    let folder = folder(&said, program.as_deref())?;
    if LOADER.iter().any(|n| std::env::var_os(n).is_some()) {
        return None;
    }
    let found = manifest(&folder, &by_card::cards());
    if let Ok(path) = &found {
        // SAFETY: the caller's.
        unsafe {
            std::env::set_var(LOADER[0], path);
            std::env::set_var(DRIVER, &said);
            if std::env::var_os(CACHE).is_none() {
                std::env::set_var(CACHE, kept(&folder));
            }
        }
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_is_beside_the_program_or_as_said() {
        let program = Path::new(r"C:\games\larp.exe");
        assert_eq!(folder("", Some(program)), None);
        assert_eq!(folder("0", Some(program)), None);
        assert_eq!(folder("1", Some(program)), Some(r"C:\games\lgxdrv".into()));
        assert_eq!(folder(r"D:\driver", None), Some(r"D:\driver".into()));
    }

    #[test]
    fn it_is_taken_on_rx_5000_cards_alone() {
        let dir = std::env::temp_dir().join(format!("lgx-own-driver-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (navi10, navi48) = ((Some(AmdGen::Rdna1), 8_176), (Some(AmdGen::Rdna4), 32_624));
        assert!(manifest(&dir, &[navi10]).unwrap_err().ends_with(MANIFEST));
        std::fs::write(dir.join(MANIFEST), "{}").unwrap();
        assert!(manifest(&dir, &[navi10]).unwrap_err().ends_with(LIBRARY));
        std::fs::write(dir.join(LIBRARY), "").unwrap();
        // With nothing said, the one beside the program, where there is one.
        let program = dir.join("larp.exe");
        assert_eq!(unsaid(Some(&program)), None);
        std::fs::create_dir_all(dir.join(BESIDE)).unwrap();
        for file in [MANIFEST, LIBRARY] {
            assert_eq!(unsaid(Some(&program)), None, "{file}");
            std::fs::write(dir.join(BESIDE).join(file), "").unwrap();
        }
        assert_eq!(unsaid(Some(&program)), Some("1"));
        assert_eq!(manifest(&dir, &[navi10]), Ok(dir.join(MANIFEST)));
        for cards in [&[][..], &[navi48], &[navi10, navi48], &[(None, 8_176)]] {
            assert!(manifest(&dir, cards).is_err(), "{cards:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
