//! Whether a run that asks for the Vulkan layer gets it. A PC that cannot make its device, or whose last starts with it came to
//! no picture, is started with the D3D12 layer, and the log says why (`LGX_FALLBACK=0`: Vulkan as asked, whatever comes of it).
//!
//! * [`choose`] has a second process make the device first: a driver that ends or hangs its process takes that one.
//! * The starts that came to nothing are counted in a file of the cache, for one build of ours and one driver: with a new one of
//!   either, Vulkan is tried again.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use larp_core::render::Layer;

const FALLBACK: &str = "LGX_FALLBACK";
/// Set for the process a run goes on in: the choice is made.
const CHOSEN: &str = "LGX_START_CHOSEN";
const FILE: &str = "vulkan-starts.txt";
/// As many starts in a row without a picture, and the next one is D3D12's.
const MOST: u32 = 2;
/// A start has come to something with so many pictures.
const PICTURES: u64 = 300;
/// The longest a driver is waited for.
const PATIENCE: Duration = Duration::from_secs(30);

static D3D12: AtomicBool = AtomicBool::new(false);

/// The layer of a run that asks for `asked`.
pub fn layer(asked: Layer) -> Layer {
    if D3D12.load(Ordering::Relaxed) { Layer::Beta2 } else { asked }
}

/// The starts without a picture that `text` tells of, if they were `who`'s.
fn counted(text: &str, who: &str) -> u32 {
    let mut lines = text.lines();
    match (lines.next(), lines.next().and_then(|n| n.trim().parse().ok())) {
        (Some(was), Some(n)) if was == who => n,
        _ => 0,
    }
}

fn file() -> Option<PathBuf> {
    Some(larp_core::Config::load().ok()?.cache_dir.join(FILE))
}

/// This build, by its program file, with the driver.
fn who(driver: &str) -> String {
    let built = std::env::current_exe().and_then(std::fs::metadata).and_then(|m| Ok((m.len(), m.modified()?)));
    let built = built.ok().and_then(|(len, at)| Some(format!("{len} {}", at.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs())));
    format!("{} | {}", built.unwrap_or_default(), driver.replace(['\r', '\n'], " "))
}

/// Notes one more start of `who` in `file`, or why there is to be none.
fn start(file: &Path, who: &str) -> Result<(), String> {
    let before = counted(&std::fs::read_to_string(file).unwrap_or_default(), who);
    if before >= MOST {
        return Err(format!("the last {before} starts with it came to no picture; {} forgets them", file.display()));
    }
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // (A cache that cannot be written is no reason against a start.)
    let _ = std::fs::write(file, format!("{who}\n{}\n", before + 1));
    Ok(())
}

/// What a process of its own says of the device: the driver, or why there is none.
fn checked() -> Result<String, String> {
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut child = Command::new(program)
        .arg("vulkan-check")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("the check did not start: {e}"))?;
    let begun = Instant::now();
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) => break status,
            None if begun.elapsed() > PATIENCE => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("its driver gave no device in {} s", PATIENCE.as_secs()));
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    };
    let said = child.stdout.take().map(std::io::read_to_string).and_then(Result::ok).unwrap_or_default();
    // (A driver may print lines of its own before.)
    let said = said.lines().last().unwrap_or_default().trim().to_owned();
    match status.code() {
        Some(0) => Ok(said),
        Some(1) if !said.is_empty() => Err(said),
        _ => Err(format!("making its device ended the process ({status})")),
    }
}

/// Settles which layer a run that asks for Vulkan gets; true: Vulkan.
///
/// # Safety
/// No other thread reads or writes the environment.
pub unsafe fn choose() -> bool {
    if std::env::var_os(CHOSEN).is_some() || !larp_core::switch::on_or(FALLBACK, true) {
        return true;
    }
    let chosen = checked().and_then(|driver| file().map_or(Ok(()), |f| start(&f, &who(&driver))));
    match chosen {
        Ok(()) => {
            // SAFETY: the caller's.
            unsafe { std::env::set_var(CHOSEN, "1") };
            true
        }
        Err(why) => {
            println!("render         D3D12 in place of Vulkan: {why}");
            D3D12.store(true, Ordering::Relaxed);
            false
        }
    }
}

/// The start came to something: those before it are forgotten.
pub fn worked() {
    if let Some(file) = file() {
        let _ = std::fs::remove_file(file);
    }
}

/// Waits beside the game for its pictures.
pub fn watch() {
    let run = || {
        while larp_hle::modules::d3d12x::current_frame() < PICTURES {
            std::thread::sleep(Duration::from_secs(1));
        }
        worked();
    };
    let _ = std::thread::Builder::new().name("lgx-start".into()).stack_size(256 << 10).spawn(run);
}

/// `larp vulkan-check`: makes the device and says its driver; the exit code tells.
pub fn check() -> i32 {
    match larp_hle::lgx::check() {
        Ok(driver) => {
            println!("{driver}");
            0
        }
        Err(why) => {
            println!("{why}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_starts_without_a_picture_and_the_third_is_not_vulkans() {
        let dir = std::env::temp_dir().join(format!("larp-vulkan-start-{}", std::process::id()));
        let file = dir.join("sub").join(FILE);
        assert_eq!(start(&file, "build a | driver 1"), Ok(()));
        assert_eq!(start(&file, "build a | driver 1"), Ok(()));
        assert!(start(&file, "build a | driver 1").unwrap_err().contains("2 starts"));
        // Another driver, or another build, is tried anew, and has its own count.
        assert_eq!(start(&file, "build a | driver 2"), Ok(()));
        assert_eq!(start(&file, "build b | driver 2"), Ok(()));
        assert_eq!(start(&file, "build b | driver 2"), Ok(()));
        assert!(start(&file, "build b | driver 2").is_err());
        // One that came to pictures leaves nothing.
        std::fs::remove_file(&file).unwrap();
        assert_eq!(start(&file, "build b | driver 2"), Ok(()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_damaged_file_counts_for_nothing() {
        for text in ["", "x", "x\n", "x\nmany\n", "y\n2\n"] {
            assert_eq!(counted(text, "x"), 0, "{text:?}");
        }
        assert_eq!(counted("x\n2\n", "x"), 2);
        assert!(!who("a\r\nb").contains('\n'));
    }
}
