//! Code of our own in place of the driver's, for compute programs named in a folder (`LGX_OWN_CODE=<dir>`, off by default):
//! a trial, for one card and driver at a time.
//!
//! `want.txt` holds the programs' names (the shader index's, 32 hex digits a line). For each the layer writes the module as
//! `<name>.<32|64>.spv` and what the driver made of it as `<name>.<32|64>.elf`; `half.txt` has the high half of the
//! addresses the driver gives by their low one. A file `<name>.code` put there later is taken as such an ELF, and
//! `<name>.made` or `<name>.failed` says what came of it. The names in `on.txt` are run from their code, from the next
//! list recorded on; `state.txt` repeats them when that is so. The driver does not look at the code: a fault in it loses
//! the card.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};

use ash::vk;
use lgx_vk::spirv::{Module, Taken};

use crate::host::Host;

const OWN_CODE: &str = "LGX_OWN_CODE";

struct Folder {
    dir: PathBuf,
    want: Vec<u128>,
}

fn folder() -> Option<&'static Folder> {
    static F: OnceLock<Option<Folder>> = OnceLock::new();
    F.get_or_init(|| {
        let dir = PathBuf::from(std::env::var_os(OWN_CODE).filter(|d| !d.is_empty())?);
        let want = names(&std::fs::read_to_string(dir.join("want.txt")).ok()?);
        tracing::warn!(programs = want.len(), "lgx: these programs may run from code the driver did not make ({OWN_CODE})");
        Some(Folder { dir, want })
    })
    .as_ref()
}

fn names(text: &str) -> Vec<u128> {
    text.split_whitespace().filter_map(|n| u128::from_str_radix(n, 16).ok()).collect()
}

/// Whether the program `name` is one of them.
pub fn wants(name: u128) -> bool {
    folder().is_some_and(|f| f.want.contains(&name))
}

struct One {
    taken: Taken,
    /// The driver's pipelines (the title may make a program's more than once) and ours.
    driver: Vec<vk::Pipeline>,
    ours: Option<vk::Pipeline>,
}

static ALL: Mutex<Option<HashMap<u128, One>>> = Mutex::new(None);
/// The driver's pipelines that ours stand for now.
static ON: RwLock<Option<HashMap<vk::Pipeline, vk::Pipeline>>> = RwLock::new(None);
static ANY: AtomicBool = AtomicBool::new(false);

/// The pipeline to bind for `raw`.
pub fn bound(raw: vk::Pipeline) -> vk::Pipeline {
    if !ANY.load(Ordering::Acquire) {
        return raw;
    }
    ON.read().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&raw).copied()).unwrap_or(raw)
}

/// Writes out the module of program `name` and the driver's binary of it.
pub fn offer(host: &'static Host, name: u128, module: &Module) {
    let Some(f) = folder().filter(|f| f.want.contains(&name)) else { return };
    let taken = match lgx_vk::spirv::taken(&host.dev, module) {
        Ok(t) => t,
        Err(e) => return tracing::warn!("lgx own code: {name:032x}: no binary of the driver's ({e})"),
    };
    let to = |what: &str| f.dir.join(format!("{name:032x}.{}.{what}", if module.wave64 { 64 } else { 32 }));
    let _ = std::fs::write(to("elf"), &taken.data);
    // (Last, and whole at once: whoever waits for it finds both.)
    let part = to("part");
    if std::fs::write(&part, module.words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<_>>()).is_ok() {
        let _ = std::fs::rename(&part, to("spv"));
    }
    ALL.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().entry(name).or_insert(One { taken, driver: Vec::new(), ours: None });
    static WATCH: std::sync::Once = std::sync::Once::new();
    WATCH.call_once(|| {
        let _ = std::thread::Builder::new().name("lgx own code".into()).spawn(move || watch(host, f));
    });
}

/// `raw` is the driver's pipeline of `name`.
pub fn known(name: u128, raw: vk::Pipeline) {
    if let Some(one) = ALL.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|a| a.get_mut(&name)) {
        one.driver.push(raw);
    }
}

fn watch(host: &Host, f: &Folder) {
    let mut last = String::new();
    let mut half = false;
    loop {
        std::thread::sleep(std::time::Duration::from_millis(250));
        if !half && let Some(view) = host.memory.heap() {
            half = std::fs::write(f.dir.join("half.txt"), format!("{:x}\n", view.address >> 32)).is_ok();
        }
        take(host, f);
        let text = std::fs::read_to_string(f.dir.join("on.txt")).unwrap_or_default();
        if text != last {
            turn(&f.dir, &names(&text));
            last = text;
        }
    }
}

/// Makes the pipelines of code that has come.
fn take(host: &Host, f: &Folder) {
    let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    for (name, one) in all.iter_mut().flat_map(|a| a.iter_mut()).filter(|(_, one)| one.ours.is_none()) {
        let path = f.dir.join(format!("{name:032x}.code"));
        let Ok(code) = std::fs::read(&path) else { continue };
        let _ = std::fs::rename(&path, path.with_extension("read"));
        match lgx_vk::spirv::of_code(&host.dev, &one.taken, &code) {
            Ok(raw) => {
                one.ours = Some(raw);
                let _ = std::fs::write(path.with_extension("made"), "");
            }
            Err(e) => {
                let _ = std::fs::write(path.with_extension("failed"), e.to_string());
            }
        }
    }
}

fn turn(dir: &Path, on: &[u128]) {
    let all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    let pairs: Vec<(u128, Vec<vk::Pipeline>, vk::Pipeline)> = on.iter().filter_map(|n| all.as_ref()?.get(n).and_then(|o| Some((*n, o.driver.clone(), o.ours?)))).collect();
    drop(all);
    *ON.write().unwrap_or_else(|e| e.into_inner()) = Some(pairs.iter().flat_map(|(_, theirs, ours)| theirs.iter().map(|t| (*t, *ours))).collect());
    ANY.store(!pairs.is_empty(), Ordering::Release);
    let text: String = pairs.iter().map(|p| format!("{:032x}\n", p.0)).collect();
    tracing::warn!("lgx own code: {} programs run from it now: {}", pairs.len(), text.trim().replace('\n', " "));
    let _ = std::fs::write(dir.join("state.txt"), text + "end\n");
}
