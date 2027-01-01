//! What earlier launchers left of "RDNative", a set of Direct3D DLLs that they could fetch for RX 5000 cards (1.0.17 and
//! before). LumeGX has a Vulkan backend of its own now. Those DLLs lay beside `larp.exe` while the game ran, and stay there where
//! the PC went down meanwhile: the game would load them. They are taken away here, and the download with them.
//!
//! Only what the launcher put there goes: [`MARK`] names the DLLs, with their SHA-256. A file of one of those names that is
//! another program's (ReShade, OptiScaler) is left alone, and so is what RDNative keeps in Windows' own folders.

use std::path::Path;
use std::time::Duration;

use crate::paths::Layer;

const DLLS: [&str; 3] = ["d3d12.dll", "dxgi.dll", "d3d11.dll"];
/// Beside `larp.exe` while the DLLs are: each with its SHA-256.
const MARK: &str = "rdnative-placed.txt";
/// In `bin`: the download, which has the launcher's own [`RECORD`] in it, and what an install that was cut short left.
const FOLDER: &str = "RDNative";
const RECORD: &str = "LumeGX/installed.txt";
const HALVES: [&str; 2] = ["RDNative.new", "RDNative.old"];
const LOCK: &str = "rdnative.lock";

/// At the launcher's start: all of it. Nothing while a game runs.
pub fn clear(layer: &Layer) {
    if crate::paths::game_running() || !put_away(&layer.bin) {
        return;
    }
    if layer.bin.join(FOLDER).join(RECORD).is_file() {
        let _ = std::fs::remove_dir_all(layer.bin.join(FOLDER));
    }
    for half in HALVES {
        let _ = std::fs::remove_dir_all(layer.bin.join(half));
    }
    let _ = std::fs::remove_file(layer.bin.join(LOCK));
}

/// The DLLs the launcher put beside `larp.exe`, gone: only those, and only as it put them. False: one is in use.
pub fn put_away(bin: &Path) -> bool {
    let mark = bin.join(MARK);
    let Ok(text) = std::fs::read_to_string(&mark) else { return !mark.exists() };
    for dll in DLLS {
        let _ = std::fs::remove_file(bin.join(format!("rdnative-{dll}.part")));
    }
    let placed = text.lines().filter_map(|l| l.trim().split_once(' ')).filter(|(dll, _)| DLLS.contains(dll));
    placed.fold(true, |gone, (dll, hash)| taken(&bin.join(dll), hash.trim()) && gone) && std::fs::remove_file(mark).is_ok()
}

/// `file` is gone, or another program's by now.
fn taken(file: &Path, hash: &str) -> bool {
    // (A process that just ended may hold it a moment longer.)
    [0, 100, 200, 400, 800].into_iter().any(|wait| {
        std::thread::sleep(Duration::from_millis(wait));
        match larp_net::sha256_file(file) {
            _ if !file.exists() => true,
            Ok(now) => now != hash || std::fs::remove_file(file).is_ok(),
            Err(_) => false,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_launchers_own_files_go() {
        let home = std::env::temp_dir().join(format!("larp-rdnative-{}", std::process::id()));
        let bin = home.join("bin");
        std::fs::create_dir_all(bin.join(FOLDER).join("LumeGX")).unwrap();
        for dll in DLLS {
            std::fs::write(bin.join(dll), dll).unwrap();
        }
        let hash = |dll: &str| larp_net::sha256_file(&bin.join(dll)).unwrap();
        // One was put there by another program since.
        std::fs::write(bin.join(MARK), format!("{} {}\n{} {}\n{} {}\nlost.txt 12\n", DLLS[0], hash(DLLS[0]), DLLS[1], hash(DLLS[1]), DLLS[2], "0".repeat(64))).unwrap();
        assert!(put_away(&bin));
        assert_eq!(DLLS.map(|dll| bin.join(dll).exists()), [false, false, true]);
        assert!(!bin.join(MARK).exists() && put_away(&bin), "and nothing to do the next time");
        if crate::paths::game_running() {
            return;
        }
        let layer = Layer { exe: bin.join("larp.exe"), bin: bin.clone(), replace: None, home: home.clone() };
        // (A folder of that name without the launcher's record is the player's own.)
        clear(&layer);
        assert!(bin.join(FOLDER).is_dir());
        std::fs::write(bin.join(FOLDER).join(RECORD), "version 0.9.16\n").unwrap();
        clear(&layer);
        assert!(!bin.join(FOLDER).exists() && bin.join(DLLS[2]).is_file());
        std::fs::remove_dir_all(home).unwrap();
    }
}
