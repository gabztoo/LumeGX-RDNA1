//! Which upscaler libraries run, for a player's report: their names say little, as other programs' files stand in for
//! NVIDIA's and AMD's (HelixSR, HLX FSR 4), and HLX FSR 4's file has no version.

use std::path::{Path, PathBuf};

/// Names the libraries `files` in the log, those that are there, each once a run: name, version, size and the start of
/// its SHA-256. On a thread of its own, as they are read whole (50 MB each).
pub(crate) fn say(files: Vec<PathBuf>) {
    let started = std::thread::Builder::new().name("larp-upscaler-files".into()).spawn(move || {
        for file in files {
            if let Some(line) = line(&file) {
                tracing::info!("upscaler library: {line}");
            }
        }
    });
    if let Err(e) = started {
        tracing::debug!("upscaler libraries: not named: {e}");
    }
}

/// The file's name without its folder, which may hold a player's name; so of an error its root cause alone.
fn line(file: &Path) -> Option<String> {
    let bytes = std::fs::metadata(file).ok().filter(|m| m.is_file())?.len();
    let name = file.file_name()?.to_string_lossy();
    let version = crate::nodevice::file_version(file).unwrap_or_else(|| "none in the file".to_owned());
    let sha256 = larp_net::sha256_file(file).map_or_else(|why| format!("not read ({})", why.root_cause()), |hash| hash.chars().take(16).collect());
    Some(format!("{name}, version {version}, {bytes} bytes, SHA-256 {sha256}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_library_is_named_by_version_size_and_hash() {
        let file = std::env::temp_dir().join(format!("larp-upscalerlib-{}.dll", std::process::id()));
        std::fs::write(&file, b"abc").unwrap();
        let said = line(&file).unwrap();
        let _ = std::fs::remove_file(&file);
        assert!(said.ends_with(".dll, version none in the file, 3 bytes, SHA-256 BA7816BF8F01CFEA"), "{said}");
        assert!(said.starts_with("larp-upscalerlib-"), "no folder: {said}");
        assert_eq!(line(Path::new("no such file.dll")), None);
    }
}
