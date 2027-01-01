//! Same-volume updates. Only release-owned paths enter a transaction.
//! Neither saves, user INIs, mods nor downloaded dependencies are copied.
use crate::{
    paths::{self, Root},
    update::{self, Progress, Release},
};
use anyhow::{Context, bail, ensure};
use std::{
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU8, Ordering},
    time::{Duration, Instant},
};
type Result<T> = anyhow::Result<T>;
const SHADERS: &str = "bin/shader-replace";
const FILES: &[&str] = &[
    "LEIA-ME.txt",
    "LICENSE",
    "LumeGX Launcher.exe",
    "controls.example.ini",
    "vcruntime140.dll",
    "bin/msvcp140.dll",
    "bin/vcruntime140.dll",
    "bin/vcruntime140_1.dll",
    SHADERS,
    "bin/larp.exe",
    "VERSION",
];
const STORE: &str = "Vista-backups";
/// In `STORE` while an update moves files: the snapshot's folder, the version before and the new
/// one, a line each. There at a start, that update was cut short ([`recover`]).
const JOURNAL: &str = "moving";
/// In a snapshot: the files the update brought besides [`FILES`], a line each.
const EXTRAS: &str = "extras";
/// The backups kept of each kind (the game's package, the launcher alone).
const BACKUPS: usize = 3;

/// Where this window's update is: until it moves files it can be given up.
static STAGE: AtomicU8 = AtomicU8::new(FETCHING);
/// The launchers' files that were replaced while this one runs, each with the version that is there now.
static THERE: std::sync::Mutex<Vec<(PathBuf, String)>> = std::sync::Mutex::new(Vec::new());
/// The version of the launcher's file `me`: this one's, or that of the one put in its place, which waits for this
/// window to close.
pub fn launcher_there(me: &Path) -> String {
    let there = THERE.lock().unwrap_or_else(|e| e.into_inner());
    there.iter().find(|(file, _)| file == me).map_or_else(|| update::VISTA.to_owned(), |(_, version)| version.clone())
}
pub fn put_there(me: &Path, version: String) {
    let mut there = THERE.lock().unwrap_or_else(|e| e.into_inner());
    there.retain(|(file, _)| file != me);
    there.push((me.to_owned(), version));
}
const FETCHING: u8 = 0;
const CANCELLED: u8 = 1;
const MOVING: u8 = 2;

/// An update is about to start.
pub fn begin() {
    STAGE.store(FETCHING, Ordering::SeqCst);
}
/// Gives the update under way up; false where it moves files already and has to end.
pub fn cancel() -> bool {
    !matches!(STAGE.compare_exchange(FETCHING, CANCELLED, Ordering::SeqCst, Ordering::SeqCst), Err(MOVING))
}
pub fn cancelled() -> bool {
    STAGE.load(Ordering::SeqCst) == CANCELLED
}
pub fn moving() -> bool {
    STAGE.load(Ordering::SeqCst) == MOVING
}

/// Held while an update moves the folder's files, and while the game is being started from them:
/// neither happens in the middle of the other, whichever window or shortcut asks. None where no
/// update was ever made here.
pub fn hold(dir: &Path, wait: Duration) -> Result<Option<fs::File>> {
    let store = dir.join(STORE);
    if !store.is_dir() {
        return Ok(None);
    }
    let Ok(file) = fs::OpenOptions::new().create(true).truncate(false).write(true).open(store.join("files.lock")) else { return Ok(None) };
    wait_for(file, wait, "LumeGX is being updated")
}

/// Held while the game of the folder `dir` is being started, from the last look whether it runs until
/// it does: of two windows or shortcuts that start it at once, the second looks when the first one's
/// game is there. Windows lets go of it when the launcher ends, however it ends. None where the file
/// cannot be made: the start goes on without it, as before. An error where another window has it for
/// longer than `wait`.
pub fn hold_start(dir: &Path, wait: Duration) -> Result<Option<fs::File>> {
    let cache = dir.join("cache");
    let _ = fs::create_dir_all(&cache);
    let Ok(file) = fs::OpenOptions::new().create(true).truncate(false).write(true).open(cache.join("start.lock")) else { return Ok(None) };
    wait_for(file, wait, "another window is starting the game")
}

/// `file` locked, once whoever has it lets go; an error that says `what` after `wait`.
fn wait_for(file: fs::File, wait: Duration, what: &'static str) -> Result<Option<fs::File>> {
    let until = Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(fs::TryLockError::WouldBlock) => {}
            Err(_) => return Ok(None),
        }
        ensure!(Instant::now() < until, what);
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Whether the release's own files are not all there (an antivirus took some): the same version
/// can be put there again. So it can where `larp.exe` is another release's.
pub fn damaged(root: &Root) -> bool {
    root.packaged && (validate(&root.dir, &root.version).is_err() || foreign_larp(root).is_some())
}

/// The version and commit an executable of ours names in it (`LUMEGX_BUILD`).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Build {
    version: String,
    commit: String,
}

#[derive(Debug, PartialEq, Eq)]
enum Found {
    Of(Build),
    /// It names none: up to 1.0.11 `larp.exe` did not.
    Unnamed,
    /// No file, no executable, or not readable: nothing can be said.
    Unread,
}

/// This launcher's own, as [`find_build`] finds it in the file.
const OURS: &str = env!("LUMEGX_BUILD");
/// The last release whose `larp.exe` names no build.
const LAST_UNNAMED: (u32, u32, u32) = (1, 0, 11);

/// `LumeGX <version> (commit <commit>)` in a program's bytes.
fn find_build(bytes: &[u8]) -> Option<Build> {
    const NAME: &[u8] = b"LumeGX ";
    const COMMIT: &[u8] = b" (commit ";
    let word = |b: &[u8]| {
        let plain = !b.is_empty() && b.iter().all(|c| c.is_ascii_alphanumeric() || b".-_+".contains(c));
        plain.then(|| String::from_utf8_lossy(b).into_owned())
    };
    let mut from = 0;
    while let Some(at) = bytes[from..].windows(COMMIT.len()).position(|w| w == COMMIT).map(|i| from + i) {
        from = at + COMMIT.len();
        let before = &bytes[at.saturating_sub(48)..at];
        let after = &bytes[from..bytes.len().min(from + 48)];
        if let Some(name) = before.windows(NAME.len()).rposition(|w| w == NAME)
            && let Some(version) = word(&before[name + NAME.len()..])
            && let Some(commit) = after.iter().position(|&c| c == b')').and_then(|end| word(&after[..end]))
        {
            return Some(Build { version, commit });
        }
    }
    None
}

/// Read from the file (some 20 MB): nothing is started for it.
fn build_of(exe: &Path) -> Found {
    match fs::read(exe) {
        Ok(bytes) if bytes.starts_with(b"MZ") => find_build(&bytes).map_or(Found::Unnamed, Found::Of),
        _ => Found::Unread,
    }
}

/// The version of the folder's `larp.exe` where it is not the one `VERSION` names.
fn foreign_larp(root: &Root) -> Option<String> {
    // (No VERSION: `validate`'s to find.)
    let named = update::from_tag(&root.version).filter(|_| root.version != "0.0.0")?.version;
    match build_of(&root.layer.as_ref()?.exe) {
        Found::Of(b) => (b.version != root.version).then_some(b.version),
        Found::Unnamed => (named > LAST_UNNAMED).then(unnamed),
        Found::Unread => None,
    }
}

/// How a version that is not named is shown, in every language.
fn unnamed() -> String {
    let (a, b, c) = LAST_UNNAMED;
    format!("\u{2264} {a}.{b}.{c}")
}

/// A release folder that holds files of two releases (one unpacked in part, say): its files with
/// the release each is of, a line each. `launcher` is this program's file. Not said of a build
/// tree, nor of two builds of one version: [`build_note`] is for those.
pub fn two_releases(root: &Root, launcher: &Path) -> Option<String> {
    let layer = root.layer.as_ref().filter(|_| root.packaged)?;
    let larp = match build_of(&layer.exe) {
        Found::Of(b) => b.version,
        Found::Unnamed => unnamed(),
        Found::Unread => return None,
    };
    // The file, not this process: an update may have replaced it since. (A launcher with releases
    // of its own has no version to compare.)
    let ours = match build_of(launcher) {
        Found::Of(b) if update::PUBLISHER.is_none() => Some(b.version),
        _ => None,
    };
    if foreign_larp(root).is_none() && ours.as_ref().is_none_or(|v| *v == larp) {
        return None;
    }
    let mut list = vec![format!("bin\\larp.exe: {larp}")];
    if let Some(v) = ours {
        list.insert(0, format!("{}: {v}", launcher.file_name().unwrap_or_default().to_string_lossy()));
    }
    if root.version != "0.0.0" {
        list.push(format!("VERSION: {}", root.version));
    }
    Some(list.join("\n"))
}

/// The line for `play.log` where `larp.exe` is not of this launcher's build, of whatever folder:
/// also two builds of one version, as while working on LumeGX.
pub fn build_note(larp: &Path) -> Option<String> {
    let ours = find_build(OURS.as_bytes())?;
    let theirs = match build_of(larp) {
        Found::Of(b) if b.version == ours.version && (b.commit == ours.commit || b.commit == "unknown" || ours.commit == "unknown") => return None,
        Found::Of(b) => format!("is LumeGX {} (commit {})", b.version, b.commit),
        Found::Unnamed => "names no build (1.0.11 or older)".to_owned(),
        Found::Unread => "could not be read for its build".to_owned(),
    };
    Some(format!("launcher       warning: larp.exe {theirs}, the launcher is {OURS}"))
}

/// The player's own files and folders, beside the release's: an update never brings them.
fn players(rel: &str) -> bool {
    let rel = rel.to_ascii_lowercase();
    ["data", "cache", "logs", "mods", "steam-backup", "launcher.ini", "controls.ini", "bindings.ini", "gamepads.ini", "input-profiles.json", "input-devices.json"].contains(&rel.as_str())
        || rel.starts_with("lumevista.")
        || rel == STORE.to_ascii_lowercase()
}

/// What the launcher fetches into `bin`: a release may bring it, over nothing that is there.
fn fetched(rel: &str) -> bool {
    let rel = rel.to_ascii_lowercase();
    ["bin/d3d12", "bin/fsr", "bin/dlss", "bin/xess", "bin/rdnative"].contains(&rel.as_str()) || rel.starts_with("bin/helixsr")
}

/// What a package has at its top and in `bin` besides [`FILES`], which a later release may.
fn extras(src: &Path, dest: &Path) -> Result<Vec<String>> {
    let mut all = Vec::new();
    for (dir, before) in [(src.to_path_buf(), ""), (src.join("bin"), "bin/")] {
        for entry in fs::read_dir(dir)? {
            let rel = format!("{before}{}", entry?.file_name().to_str().context("Package path")?);
            if rel.eq_ignore_ascii_case("bin") || FILES.iter().any(|f| f.eq_ignore_ascii_case(&rel)) || players(&rel) || fetched(&rel) && dest.join(&rel).try_exists()? {
                continue;
            }
            all.push(rel);
        }
    }
    all.sort();
    Ok(all)
}

fn plain(p: &Path) -> Result<()> {
    ensure!(
        fs::symlink_metadata(p)?.file_attributes() & 0x400 == 0,
        "Link: {}",
        p.display()
    );
    Ok(())
}
fn copy(src: &Path, to: &Path) -> Result<()> {
    plain(src)?;
    if src.is_dir() {
        fs::create_dir_all(to)?;
        for f in fs::read_dir(src)? {
            let f = f?;
            copy(&f.path(), &to.join(f.file_name()))?
        }
    } else {
        if let Some(dir) = to.parent() {
            fs::create_dir_all(dir)?
        }
        fs::copy(src, to)?;
        ensure!(
            larp_net::sha256_file(src)? == larp_net::sha256_file(to)?,
            "SHA-256 · {}",
            src.display()
        );
    }
    Ok(())
}
fn inventory(dir: &Path) -> Result<Vec<(String, String)>> {
    fn collect(base: &Path, p: &Path, items: &mut Vec<(String, String)>) -> Result<()> {
        plain(p)?;
        if p.is_dir() {
            for child in fs::read_dir(p)? {
                collect(base, &child?.path(), items)?
            }
        } else {
            let rel = p
                .strip_prefix(base)?
                .to_str()
                .context("Backup path")?
                .to_owned();
            items.push((rel, larp_net::sha256_file(p)?));
        }
        Ok(())
    }
    let mut items = Vec::new();
    collect(dir, dir, &mut items)?;
    items.sort();
    Ok(items)
}
fn seal(dir: &Path) -> Result<()> {
    let path = dir.with_file_name("SHA256.json");
    fs::write(path, serde_json::to_vec(&inventory(dir)?)?)?;
    Ok(())
}
fn verify_snapshot(dir: &Path) -> Result<()> {
    let path = dir.with_file_name("SHA256.json");
    let original: Vec<(String, String)> = serde_json::from_slice(&fs::read(path)?)?;
    ensure!(original == inventory(dir)?, "Backup · SHA-256");
    Ok(())
}

fn validate(src: &Path, version: &str) -> Result<()> {
    plain(src)?;
    plain(&src.join("bin"))?;
    ensure!(
        fs::read_to_string(src.join("VERSION"))?.trim() == version
            && update::from_tag(version).is_some(),
        "VERSION"
    );
    ensure!(src.join("bin/larp.exe").metadata()?.len() > 0, "larp.exe");
    ensure!(
        src.join(SHADERS).is_dir() && fs::read_dir(src.join(SHADERS))?.next().is_some(),
        "shader-replace"
    );
    Ok(())
}
fn stamp() -> Result<String> {
    Ok(format!(
        "{}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos(),
        std::process::id()
    ))
}
fn storage(root: &Path) -> Result<PathBuf> {
    let s = root.join(STORE);
    fs::create_dir_all(&s)?;
    plain(&s)?;
    Ok(s)
}
pub fn previous(root: &Root, vista: bool) -> Option<Release> {
    let store = root.dir.join(STORE);
    plain(&store).ok()?;
    let mut backups: Vec<_> = fs::read_dir(store)
        .ok()?
        .flatten()
        .map(|f| f.path())
        .collect();
    backups.sort();
    backups.into_iter().rev().find_map(|dir| {
        plain(&dir).ok()?;
        let kind = if vista { "vista" } else { "port" };
        let current = if vista { launcher_there(&root.dir.join(paths::LAUNCHER_EXE)) } else { root.version.clone() };
        if fs::read_to_string(dir.join(kind)).ok()?.trim() != current {
            return None;
        }
        let path = dir.join("files");
        let ver = fs::read_to_string(path.join("VERSION")).ok()?;
        if !dir.join("SHA256.json").is_file() {
            return None;
        }
        let mut rel = update::from_tag(ver.trim())?;
        if vista {
            if !path.join("Vista.exe").is_file() {
                return None;
            }
        } else {
            validate(&path, ver.trim()).ok()?
        }
        rel.vista = vista;
        rel.restore = Some(path);
        Some(rel)
    })
}
/// Whether the program `a` has a lower version than `b`; not where one of them names none.
fn older(a: &Path, b: &Path) -> bool {
    paths::file_version(a).zip(paths::file_version(b)).is_some_and(|(a, b)| a < b)
}
/// True where the launcher's own file is another one now.
fn port(
    root: &Root,
    src: &Path,
    version: &str,
    work: &Path,
    interrupt: Option<usize>,
) -> Result<bool> {
    validate(src, version)?;
    // Another version may know nothing of these DLLs beside `larp.exe`: none is left for it.
    ensure!(root.layer.as_ref().is_none_or(|l| crate::rdnative::put_away(&l.bin)), "RDNative · d3d12.dll");
    // A damaged folder is what an update puts right; there is then no version to go back to.
    let whole = validate(&root.dir, &root.version).is_ok();
    let brought = extras(src, &root.dir)?;
    let mut files = brought.clone();
    // Back to a backup: what the update after it brought goes.
    if let Some(added) = src.parent().and_then(|p| fs::read_to_string(p.join(EXTRAS)).ok()) {
        files.extend(added.lines().filter(|l| !l.is_empty() && !brought.iter().any(|b| b == l)).map(str::to_owned));
    }
    // VERSION stays the last.
    files.extend(FILES.iter().map(|&f| f.to_owned()));
    let new = work.join("new");
    let old = work.join("old");
    let snapshot = storage(&root.dir)?.join(stamp()?);
    let backup = snapshot.join("files");
    fs::create_dir_all(&backup)?;
    for f in &files {
        let from = src.join(f);
        let dest = root.dir.join(f);
        let folder = if FILES.contains(&f.as_str()) { f == SHADERS } else { from.is_dir() || !from.exists() && dest.is_dir() };
        if from.try_exists()? {
            ensure!(from.is_dir() == folder, "{}", f);
            copy(&from, &new.join(f))?
        }
        if dest.try_exists()? {
            ensure!(dest.is_dir() == folder, "{}", f);
            copy(&dest, &backup.join(f))?
        }
    }
    if whole {
        validate(&backup, &root.version)?;
    }
    seal(&backup)?;
    validate(&new, version)?;
    fs::create_dir_all(old.join("bin"))?;
    if !brought.is_empty() {
        fs::write(snapshot.join(EXTRAS), brought.join("\n"))?;
    }
    fs::write(snapshot.join(if whole { "port" } else { "partial" }), version)?;
    let journal = root.dir.join(STORE).join(JOURNAL);
    let name = snapshot.file_name().context("backup")?.to_string_lossy().into_owned();
    paths::write_whole(&journal, format!("{name}\n{}\n{version}\n{}\n", root.version, files[..files.len() - FILES.len()].join("\n")))?;
    let mut moves: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut launcher = false;
    let going_back = src.with_file_name("SHA256.json").is_file();
    let apply = (|| -> Result<()> {
        fs::create_dir_all(root.dir.join("bin"))?;
        for (i, f) in files.iter().enumerate() {
            if interrupt == Some(i) {
                bail!("interrupted")
            }
            let dest = root.dir.join(f);
            let next = new.join(f);
            // The launcher that runs: left alone where the package's is the same file, byte for byte. (Not by its
            // version: a release may bring a new launcher under the old number.)
            if f == paths::LAUNCHER_EXE {
                // A package without one leaves the one there is: nothing else could open the folder again.
                if !next.is_file() {
                    continue;
                }
                if dest.is_file() && larp_net::sha256_file(&next)? == larp_net::sha256_file(&dest)? {
                    continue;
                }
                // Nor for an older one: it has releases of its own, and may be ahead of the one packed with the game's.
                // (Going back to a backup brings all of it back.)
                if !going_back && older(&next, &dest) {
                    continue;
                }
                launcher = true;
            }
            if dest.try_exists()? {
                let prev = old.join(f);
                if next.try_exists()? && replace(&next, &dest, &prev) {
                    moves.push((prev, dest.clone()));
                    moves.push((dest, next));
                    continue;
                }
                fs::rename(&dest, &prev).with_context(|| f.clone())?;
                moves.push((prev, dest.clone()));
            }
            if next.try_exists()? {
                fs::rename(&next, &dest).with_context(|| f.clone())?;
                moves.push((dest, next));
            }
        }
        validate(&root.dir, version)
    })();
    if let Err(error) = apply {
        let mut failed = false;
        for (src, dst) in moves.iter().rev() {
            if fs::rename(src, dst).is_err() {
                failed = true
            }
        }
        if failed {
            bail!("{error:#} · Recovery: {}", backup.display())
        }
        drop_empty_bin(&root.dir);
        let _ = fs::remove_file(&journal);
        let _ = fs::remove_file(snapshot.join("port"));
        return Err(error);
    }
    let _ = fs::remove_file(&journal);
    Ok(launcher)
}

/// A first install that was taken back leaves no `bin`: with an empty one there the folder would count neither as a
/// launcher that stands alone nor as a release, and nothing could be installed in it. (One with anything in it stays.)
fn drop_empty_bin(dir: &Path) {
    let _ = fs::remove_dir(dir.join("bin"));
}

/// At the start, before anything else: an update that was cut short (a power cut, the process
/// ended) while it moved files leaves some of each version. The version before is put back from
/// its backup; it is returned. None where there was nothing to do.
pub fn recover(dir: &Path) -> Option<Result<String>> {
    let store = dir.join(STORE);
    let journal = store.join(JOURNAL);
    let text = fs::read_to_string(&journal).ok()?;
    let lock = fs::OpenOptions::new().create(true).truncate(false).write(true).open(store.join("update.lock")).ok()?;
    // An update is under way in another window.
    lock.try_lock().ok()?;
    let mut lines = text.lines();
    let (name, before, new) = (lines.next()?, lines.next()?, lines.next()?);
    let files: Vec<&str> = lines.filter(|l| !l.is_empty()).chain(FILES.iter().copied()).collect();
    // VERSION is moved last: all of it is there. (The same version put there again says nothing.)
    if before != new && validate(dir, new).is_ok() {
        let _ = fs::remove_file(&journal);
        return None;
    }
    if paths::game_running() || !is_snapshot(name) {
        return None;
    }
    let put_back = || -> Result<String> {
        let snapshot = store.join(name);
        let backup = snapshot.join("files");
        verify_snapshot(&backup)?;
        let whole = !snapshot.join("partial").exists();
        if whole {
            validate(&backup, before)?;
        }
        let aside = store.join(format!("tmp-{}", stamp()?));
        fs::create_dir_all(aside.join("bin"))?;
        for f in files {
            let (from, dest) = (backup.join(f), dir.join(f));
            // The launcher that runs, and what was not moved yet.
            if from.is_file() && dest.is_file() && larp_net::sha256_file(&from)? == larp_net::sha256_file(&dest)? {
                continue;
            }
            if dest.try_exists()? {
                fs::rename(&dest, aside.join(f)).with_context(|| f.to_owned())?;
            }
            if from.try_exists()? {
                copy(&from, &dest)?;
            }
        }
        if whole {
            validate(dir, before)?;
        }
        drop_empty_bin(dir);
        fs::remove_file(&journal)?;
        let _ = fs::remove_file(snapshot.join("port"));
        Ok(before.to_owned())
    };
    Some(put_back().with_context(|| format!("Backup: {}", store.join(name).display())))
}

/// A backup's folder by its name ([`stamp`]): nothing else in there is ours to take away.
fn is_snapshot(name: &str) -> bool {
    name.split_once('-').is_some_and(|(time, id)| time.len() >= 19 && [time, id].iter().all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())))
}

/// The backups past the newest [`BACKUPS`] of each kind go, and the ones of updates that did not
/// finish. The caller holds the update's lock.
fn prune(store: &Path) {
    // An update cut short: its backup is what puts it right.
    if store.join(JOURNAL).exists() {
        return;
    }
    let Ok(entries) = fs::read_dir(store) else { return };
    let mut all: Vec<PathBuf> = entries.flatten().filter(|e| is_snapshot(&e.file_name().to_string_lossy())).map(|e| e.path()).collect();
    all.sort();
    let mut kept = [0; 2];
    for dir in all.into_iter().rev() {
        let kind = ["port", "vista"].iter().position(|k| dir.join(k).is_file());
        if let Some(k) = kind {
            kept[k] += 1;
            if kept[k] <= BACKUPS {
                continue;
            }
        }
        if plain(&dir).is_ok() {
            let _ = fs::remove_dir_all(&dir);
        }
    }
}
/// `next` in the place of `dest`, which stays as `prev`: in one step, so that whenever the power goes there is a file under
/// that name, also where it is a program that runs. False, and nothing changed, on a drive that cannot (one without hard
/// links).
fn replace(next: &Path, dest: &Path, prev: &Path) -> bool {
    if fs::hard_link(dest, prev).is_err() {
        return false;
    }
    let done = fs::rename(next, dest).is_ok();
    if !done {
        let _ = fs::remove_file(prev);
    }
    done
}
fn vista(root: &Root, src: &Path, version: &str, work: &Path, me: &Path) -> Result<()> {
    // Under whatever name it has: `LumeGX Launcher.exe` is this launcher's own.
    ensure!(me.parent() == Some(root.dir.as_path()), "Not in the LumeGX folder: {}", me.display());
    ensure!(src.is_file() && src.metadata()?.len() > 0, "Vista.exe");
    let next = work.join("next.exe");
    copy(src, &next)?;
    let snapshot = storage(&root.dir)?.join(stamp()?);
    let backup = snapshot.join("files");
    fs::create_dir_all(&backup)?;
    copy(me, &backup.join("Vista.exe"))?;
    fs::write(backup.join("VERSION"), launcher_there(me))?;
    seal(&backup)?;
    fs::write(snapshot.join("vista"), version)?;
    let old = work.join("previous.exe");
    if !replace(&next, me, &old) {
        fs::rename(me, &old)?;
        if let Err(err) = fs::rename(next, me) {
            fs::rename(old, me)?;
            return Err(err.into());
        }
    }
    put_there(me, version.to_owned());
    Ok(())
}
fn verify(file: &Path, sum: &str) -> Result<()> {
    let want = sum
        .trim_start_matches('\u{feff}')
        .split_whitespace()
        .next()
        .unwrap_or_default();
    ensure!(
        want.len() == 64 && larp_net::sha256_file(file)?.eq_ignore_ascii_case(want),
        "SHA-256"
    );
    Ok(())
}
/// A folder that held only the launcher may hold the player's own files: none of them is replaced.
fn ensure_free(src: &Path, dir: &Path) -> Result<()> {
    for entry in fs::read_dir(src)? {
        let name = entry?.file_name();
        ensure!(name.eq_ignore_ascii_case(paths::LAUNCHER_EXE) || !dir.join(&name).try_exists()?, "{}", dir.join(&name).display());
    }
    Ok(())
}
/// Puts `r` in place. True where the launcher itself was replaced: the one that runs is the old one then.
pub fn install(root: &Root, r: &Release, progress: &Progress) -> Result<bool> {
    ensure!(!paths::game_running(), "Close the game first");
    ensure!(root.packaged && r.ready, "LumeGX");
    let store = storage(&root.dir)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(store.join("update.lock"))?;
    lock.try_lock().context("Update in progress")?;
    let work = store.join(format!("tmp-{}", stamp()?));
    fs::create_dir(&work)?;
    let say = |s: String| {
        if let Ok(mut p) = progress.lock() {
            *p = s
        }
    };
    let result = (|| -> Result<bool> {
        let src = if let Some(path) = &r.restore {
            ensure!(
                previous(root, r.vista).as_ref() == Some(r),
                "Backup changed"
            );
            verify_snapshot(path)?;
            if r.vista {
                path.join("Vista.exe")
            } else {
                path.clone()
            }
        } else {
            ensure!(!r.vista || update::PUBLISHER.is_some(), "Vista");
            ensure!(
                r.newer(&if r.vista { launcher_there(&root.dir.join(paths::LAUNCHER_EXE)) } else { root.version.clone() }) || !r.vista && r.version_text() == root.version && (r.again || damaged(root)),
                "VERSION"
            );
            let file = work.join("package");
            larp_net::download_until(&r.zip_url(), &file, |n, total| {
                say(format!(
                    "{} / {} MB",
                    n >> 20,
                    total.unwrap_or(r.bytes) >> 20
                ))
            }, &cancelled)?;
            say("SHA-256".into());
            verify(&file, &larp_net::text(&format!("{}.sha256", r.zip_url()))?)?;
            if r.vista {
                file
            } else {
                let x = work.join("package-files");
                larp_net::unzip(&file, &x, &[])?;
                validate(&x, &r.version_text())?;
                x
            }
        };
        ensure!(!matches!(STAGE.compare_exchange(FETCHING, MOVING, Ordering::SeqCst, Ordering::SeqCst), Err(CANCELLED)), "stopped");
        say("Backup".into());
        let _files = hold(&root.dir, Duration::from_secs(20))?;
        ensure!(!paths::game_running(), "Close the game first");
        if root.alone && !r.vista {
            ensure_free(&src, &root.dir)?;
        }
        if r.vista {
            vista(
                root,
                &src,
                &r.version_text(),
                &work,
                &std::env::current_exe()?,
            )
            .map(|()| true)
        } else {
            // (Under another name this launcher is not the file replaced: it goes on.)
            let ours = std::env::current_exe().ok().and_then(|me| me.file_name().map(|n| n.eq_ignore_ascii_case(paths::LAUNCHER_EXE))).unwrap_or(true);
            port(root, &src, &r.version_text(), &work, None).map(|new| new && ours)
        }
    })();
    if result.is_ok() || !work.join("old").exists() && !work.join("previous.exe").exists() {
        let _ = fs::remove_dir_all(&work);
    }
    prune(&store);
    result
}

/// At the start: the work folders (`tmp-*`) that earlier updates left in the backups' folder.
/// An update ends by removing its own, but the launcher it replaced was still running then, and
/// its file cannot be removed while it runs; the removal stops there and leaves the rest, the
/// downloaded package and its unpacked copy included (some 80 MB). The backups themselves are
/// kept. Nothing is removed while an update holds the lock, nor when the folder's own files are
/// not whole (a failed update's work folder may still hold them).
pub fn tidy(root: &Root) {
    let store = root.dir.join(STORE);
    if !root.packaged || plain(&store).is_err() || validate(&root.dir, &root.version).is_err() {
        return;
    }
    let Ok(lock) = fs::OpenOptions::new().create(true).truncate(false).write(true).open(store.join("update.lock")) else {
        return;
    };
    if lock.try_lock().is_err() {
        return;
    }
    let Ok(entries) = fs::read_dir(&store) else { return };
    for e in entries.flatten() {
        let path = e.path();
        if e.file_name().to_string_lossy().starts_with("tmp-") && plain(&path).is_ok() && path.is_dir() {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;
    #[test]
    fn a_package_without_a_launcher_leaves_the_one_there_is() -> Result<()> {
        let t = Sandbox::new()?;
        let dir = t.package("here", "1.0.17")?;
        fs::write(dir.join(paths::LAUNCHER_EXE), "existing launcher")?;
        let src = t.package("next", "1.0.18")?;
        let work = t.0.join("work");
        fs::create_dir(&work)?;
        assert!(!port(&Root::at(&dir), &src, "1.0.18", &work, None)?, "the launcher is as it was");
        assert_eq!(fs::read_to_string(dir.join(paths::LAUNCHER_EXE))?, "existing launcher");
        assert_eq!(fs::read_to_string(dir.join("VERSION"))?.trim(), "1.0.18");
        Ok(())
    }
    /// Every way a fix may be named is read from `larp.exe` as from the tag.
    #[test]
    fn a_fix_named_with_an_underscore_is_the_folders_own() -> Result<()> {
        let t = Sandbox::new()?;
        let v = "1.0.18_fix";
        assert!(update::from_tag(v).unwrap().newer("1.0.18"));
        let dir = t.package("fixed", v)?;
        fs::write(dir.join("bin/larp.exe"), format!("MZ LumeGX {v} (commit 123456789abc)"))?;
        validate(&dir, v)?;
        let root = Root::at(&dir);
        assert_eq!(foreign_larp(&root), None);
        Ok(())
    }
    struct Sandbox(PathBuf);
    impl Sandbox {
        fn new() -> Result<Self> {
            // (Two tests may start within one tick of the clock.)
            static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("vista-test-{}-{n}", stamp()?));
            fs::create_dir(&path)?;
            Ok(Self(path))
        }
        fn package(&self, name: &str, v: &str) -> Result<PathBuf> {
            let dir = self.0.join(name);
            fs::create_dir_all(dir.join(SHADERS))?;
            fs::write(dir.join("VERSION"), v)?;
            fs::write(dir.join("bin/larp.exe"), v)?;
            fs::write(dir.join(SHADERS).join(v), v)?;
            Ok(dir)
        }
    }
    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    /// A first install that fails, or is cut short, at any of its files leaves the folder as it was: it can be tried
    /// again in the same window and at the next start.
    #[test]
    fn a_rolled_back_first_install_can_be_retried() -> Result<()> {
        let t = Sandbox::new()?;
        for at in 0..FILES.len() {
            for cut in [false, true] {
                let dir = t.0.join(format!("standalone-{at}-{cut}"));
                fs::create_dir(&dir)?;
                fs::write(dir.join(paths::LAUNCHER_EXE), "launcher")?;
                let root = Root::here(&dir);
                assert!(root.alone && root.packaged);
                let src = t.package(&format!("new-{at}-{cut}"), "1.0.18")?;
                ensure_free(&src, &dir)?;
                let result = port(&root, &src, "1.0.18", &t.0.join(format!("work-{at}-{cut}")), Some(at));
                assert_eq!(result.unwrap_err().to_string(), "interrupted");
                if cut {
                    // As the power's end leaves it: the first files there, and the journal.
                    let store = dir.join(STORE);
                    let name = fs::read_dir(&store)?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).find(|n| is_snapshot(n)).context("backup")?;
                    fs::write(store.join(JOURNAL), format!("{name}\n{}\n1.0.18\n", root.version))?;
                    fs::create_dir_all(dir.join("bin"))?;
                    for f in FILES.iter().take(at).filter(|f| src.join(f).exists()) {
                        copy(&src.join(f), &dir.join(f))?;
                    }
                    recover(&dir).context("nothing done")??;
                }
                ensure_free(&src, &dir).with_context(|| format!("again in the same window, {}", FILES[at]))?;
                let reloaded = Root::here(&dir);
                assert!(reloaded.alone && reloaded.packaged, "{}: {reloaded:?}", FILES[at]);
                port(&reloaded, &src, "1.0.18", &t.0.join(format!("again-{at}-{cut}")), None)?;
                validate(&dir, "1.0.18")?;
            }
        }
        Ok(())
    }

    /// LumeGX put beside a launcher that stood alone: a script there stays, also one with the name of an older launcher's
    /// that speaks of LumeGX.
    #[test]
    fn no_script_in_the_folder_is_cleared_away() -> Result<()> {
        let t = Sandbox::new()?;
        let dir = t.0.join("standalone");
        fs::create_dir(&dir)?;
        fs::write(dir.join(paths::LAUNCHER_EXE), "launcher")?;
        let mine = dir.join("install-deps.cmd");
        fs::write(&mine, "mine")?;
        let other = dir.join("launcher.ps1");
        fs::write(&other, "# My launcher for LumeGX and other tools")?;
        let mut root = Root::at(&dir);
        root.packaged = true;
        root.alone = true;
        let src = t.package("first", "1.0.17")?;
        ensure_free(&src, &dir)?;
        port(&root, &src, "1.0.17", &t.0.join("work"), None)?;
        update::tidy(&Root::at(&dir));
        assert_eq!(fs::read_to_string(mine).ok().as_deref(), Some("mine"));
        assert!(other.is_file());
        Ok(())
    }

    /// The launcher replaced twice before it was opened anew: the second backup is of the first one's.
    #[test]
    fn a_backup_names_the_launcher_that_is_in_it() -> Result<()> {
        let t = Sandbox::new()?;
        let dir = t.package("current", "1.0.17")?;
        let me = dir.join(paths::LAUNCHER_EXE);
        fs::write(&me, update::VISTA)?;
        let root = Root::at(&dir);
        for v in ["9.0.0", "9.0.1"] {
            let src = t.0.join("download");
            fs::write(&src, v)?;
            vista(&root, &src, v, &t.0.join(v), &me)?;
        }
        let backup = fs::read_dir(dir.join(STORE))?
            .flatten().map(|e| e.path())
            .find(|p| fs::read_to_string(p.join("vista")).as_deref().ok() == Some("9.0.1"))
            .context("second backup")?.join("files");
        verify_snapshot(&backup)?;
        assert_eq!(fs::read_to_string(backup.join("Vista.exe"))?, "9.0.0");
        assert_eq!(fs::read_to_string(backup.join("VERSION"))?, "9.0.0");
        assert_eq!(previous(&root, true).map(|r| r.tag), Some("9.0.0".into()), "what there is to go back to");
        Ok(())
    }

    #[test]
    fn a_folder_with_only_the_launcher_keeps_the_players_files() {
        let base = std::env::temp_dir().join(format!("lumegx-free-{}", std::process::id()));
        let (src, dir) = (base.join("src"), base.join("dir"));
        fs::create_dir_all(src.join("bin")).unwrap();
        fs::create_dir_all(&dir).unwrap();
        for f in [src.join("README.txt"), src.join(paths::LAUNCHER_EXE), dir.join(paths::LAUNCHER_EXE), dir.join("holiday.jpg")] {
            fs::write(f, "x").unwrap();
        }
        assert!(ensure_free(&src, &dir).is_ok());
        fs::write(dir.join("readme.txt"), "mine").unwrap();
        assert!(ensure_free(&src, &dir).unwrap_err().to_string().contains("README.txt"));
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn changing_port_then_restoring_preserves_user_files() -> Result<()> {
        let t = Sandbox::new()?;
        let dir = t.package("installed", "1.0.7")?;
        let next = t.package("update", "1.0.8-beta.1")?;
        fs::write(next.join("controls.example.ini"), "new")?;
        fs::write(next.join("launcher.ini"), "should not be copied")?;
        for f in [
            "launcher.ini",
            "controls.ini",
            "data/save",
            "mods/menu",
            "bin/fsr/test",
            "Vista.exe",
        ] {
            let p = dir.join(f);
            fs::create_dir_all(p.parent().unwrap())?;
            fs::write(p, "local")?;
        }
        port(
            &Root::at(&dir),
            &next,
            "1.0.8-beta.1",
            &t.0.join("step1"),
            None,
        )?;
        let root = Root::at(&dir);
        assert_eq!(root.version, "1.0.8-beta.1");
        assert!(!dir.join(SHADERS).join("1.0.7").exists());
        let old = previous(&root, false).unwrap();
        let backup = old.restore.unwrap();
        verify_snapshot(&backup)?;
        assert!(!backup.join("data").exists());
        assert!(!backup.join("launcher.ini").exists());
        port(&root, &backup, "1.0.7", &t.0.join("step2"), None)?;
        assert_eq!(fs::read_to_string(dir.join("bin/larp.exe"))?, "1.0.7");
        assert!(dir.join(SHADERS).join("1.0.7").is_file());
        assert!(!dir.join("controls.example.ini").exists());
        for f in [
            "launcher.ini",
            "controls.ini",
            "data/save",
            "mods/menu",
            "bin/fsr/test",
            "Vista.exe",
        ] {
            assert_eq!(fs::read_to_string(dir.join(f))?, "local")
        }
        Ok(())
    }
    #[test]
    fn no_version_is_left_with_the_driver_extensions_dlls() -> Result<()> {
        let t = Sandbox::new()?;
        let dir = t.package("installed", "1.0.7")?;
        let next = t.package("update", "1.0.8")?;
        let bin = dir.join("bin");
        crate::rdnative::tests::installed_with(&bin, "cmd");
        let left = || {
            crate::rdnative::place(&bin).unwrap();
            crate::rdnative::release(&bin);
            assert!(bin.join("d3d12.dll").is_file());
        };
        let gone = || crate::rdnative::DLLS.iter().all(|dll| !bin.join(dll).exists());
        // To a newer one, then back.
        left();
        port(&Root::at(&dir), &next, "1.0.8", &t.0.join("step1"), None)?;
        assert!(gone());
        left();
        let root = Root::at(&dir);
        let backup = previous(&root, false).unwrap().restore.unwrap();
        port(&root, &backup, "1.0.7", &t.0.join("step2"), None)?;
        assert!(gone() && crate::rdnative::installed(&bin).is_some(), "the download stays where nothing loads it");
        Ok(())
    }
    #[test]
    fn failed_commit_restores_original_files() -> Result<()> {
        let t = Sandbox::new()?;
        let dir = t.package("current", "1.0.7")?;
        let src = t.package("new", "1.0.8")?;
        let root = Root::at(&dir);
        assert!(
            port(
                &root,
                &src,
                "1.0.8",
                &t.0.join("step"),
                Some(FILES.len() - 1)
            )
            .is_err()
        );
        validate(&dir, "1.0.7")?;
        assert_eq!(fs::read_to_string(dir.join("bin/larp.exe"))?, "1.0.7");
        assert!(dir.join(SHADERS).join("1.0.7").is_file());
        Ok(())
    }
    /// The folder as an update cut short at its file number `at` leaves it.
    fn cut_short(t: &Sandbox, at: usize) -> Result<PathBuf> {
        let dir = t.package(&format!("cut-{at}"), "1.0.7")?;
        let src = t.package(&format!("new-{at}"), "1.0.8")?;
        for (d, v) in [(&dir, "old"), (&src, "new")] {
            fs::write(d.join("LumeGX Launcher.exe"), v)?;
        }
        // Only in the new version.
        fs::write(src.join("controls.example.ini"), "new")?;
        let store = dir.join(STORE);
        let backup = store.join("1797841656118637600-1").join("files");
        for &f in FILES {
            if dir.join(f).exists() {
                copy(&dir.join(f), &backup.join(f))?;
            }
        }
        seal(&backup)?;
        fs::write(backup.with_file_name("port"), "1.0.8")?;
        fs::write(store.join(JOURNAL), "1797841656118637600-1\n1.0.7\n1.0.8\n")?;
        for (i, &f) in FILES.iter().enumerate().take(at + 1) {
            let dest = dir.join(f);
            if dest.is_dir() { fs::remove_dir_all(&dest)? } else if dest.exists() { fs::remove_file(&dest)? }
            // The last one was taken away and its new one not put there.
            if i < at && src.join(f).exists() {
                copy(&src.join(f), &dest)?;
            }
        }
        Ok(dir)
    }

    #[test]
    fn an_update_cut_short_anywhere_is_put_back_at_the_next_start() -> Result<()> {
        let t = Sandbox::new()?;
        for at in 0..FILES.len() {
            let dir = cut_short(&t, at)?;
            let back = recover(&dir).context("nothing done")??;
            assert_eq!(back, "1.0.7", "at {}", FILES[at]);
            validate(&dir, "1.0.7")?;
            assert_eq!(fs::read_to_string(dir.join("bin/larp.exe"))?, "1.0.7");
            assert_eq!(fs::read_to_string(dir.join("LumeGX Launcher.exe"))?, "old");
            assert!(dir.join(SHADERS).join("1.0.7").is_file() && !dir.join(SHADERS).join("1.0.8").exists());
            assert!(!dir.join("controls.example.ini").exists());
            assert!(recover(&dir).is_none(), "once");
        }
        Ok(())
    }

    #[test]
    fn old_backups_and_unfinished_ones_go_and_nothing_else() -> Result<()> {
        let t = Sandbox::new()?;
        let store = t.0.join("store");
        let make = |name: String, kind: Option<&str>| -> Result<()> {
            fs::create_dir_all(store.join(&name).join("files"))?;
            if let Some(kind) = kind {
                fs::write(store.join(&name).join(kind), "1.0.8")?;
            }
            Ok(())
        };
        for n in 1..=5 {
            make(format!("179784165611863760{n}-7"), Some("port"))?;
        }
        make("1797841656118637601-9".into(), Some("vista"))?;
        make("1797841656118637609-7".into(), None)?;
        make("my copy".into(), None)?;
        // Kept whole while an update has to be put right.
        fs::write(store.join(JOURNAL), "")?;
        prune(&store);
        assert_eq!(fs::read_dir(&store)?.count(), 9);
        fs::remove_file(store.join(JOURNAL))?;
        prune(&store);
        let mut left: Vec<String> = fs::read_dir(&store)?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["1797841656118637601-9", "1797841656118637603-7", "1797841656118637604-7", "1797841656118637605-7", "my copy"]);
        Ok(())
    }

    /// What a later release brings besides today's files gets there, and goes with that release.
    #[test]
    fn a_later_package_may_bring_files_and_none_of_the_players() -> Result<()> {
        let t = Sandbox::new()?;
        let dir = t.package("installed", "1.0.7")?;
        let next = t.package("update", "1.0.8")?;
        for f in ["launcher.ini", "data/save", "bin/fsr/a.dll", "bin/helixsr-fsr/a.dll", "bin/mine.dll"] {
            for (d, text) in [(&dir, "local"), (&next, "theirs")] {
                fs::create_dir_all(d.join(f).parent().unwrap())?;
                fs::write(d.join(f), text)?;
            }
        }
        for f in ["bin/new.dll", "bin/plugins/x.dll", "NOTES.txt", "bin/xess/libxess.dll", "controls.ini"] {
            fs::create_dir_all(next.join(f).parent().unwrap())?;
            fs::write(next.join(f), "theirs")?;
        }
        port(&Root::at(&dir), &next, "1.0.8", &t.0.join("step1"), None)?;
        let read = |f: &str| fs::read_to_string(dir.join(f)).ok();
        for f in ["launcher.ini", "data/save", "bin/fsr/a.dll", "bin/helixsr-fsr/a.dll"] {
            assert_eq!(read(f).as_deref(), Some("local"), "{f}");
        }
        for f in ["bin/new.dll", "bin/plugins/x.dll", "NOTES.txt", "bin/xess/libxess.dll", "bin/mine.dll"] {
            assert_eq!(read(f).as_deref(), Some("theirs"), "{f}");
        }
        assert!(read("controls.ini").is_none(), "the player's, though there is none yet");
        // And back: as it was.
        let back = previous(&Root::at(&dir), false).and_then(|r| r.restore).context("backup")?;
        port(&Root::at(&dir), &back, "1.0.7", &t.0.join("step2"), None)?;
        for f in ["bin/new.dll", "bin/plugins", "NOTES.txt"] {
            assert!(!dir.join(f).exists(), "{f}");
        }
        assert_eq!(read("bin/mine.dll").as_deref(), Some("local"));
        validate(&dir, "1.0.7")
    }

    /// A program that names its build; none for one that names nothing.
    fn program(build: Option<&str>) -> Vec<u8> {
        let mut b = b"MZ\0 (commit of nothing) LumeGX (commit x) ".to_vec();
        b.extend(build.unwrap_or("of old").bytes());
        b.extend(b"\x18build          unknown (");
        b
    }

    #[test]
    fn a_folder_with_files_of_two_releases_is_told() -> Result<()> {
        let t = Sandbox::new()?;
        let of = |v: &str| Some(format!("LumeGX {v} (commit 0123456789ab)"));
        let told = |larp: &str, version: &str| Some(format!("Launcher.exe: 1.0.13\nbin\\larp.exe: {larp}\nVERSION: {version}"));
        let old = "\u{2264} 1.0.11";
        // VERSION, larp.exe, launcher; what is said of them, and whether a repair is offered.
        for (n, (version, larp, launcher, said, repair)) in [
            ("1.0.13", of("1.0.13"), of("1.0.13"), None, false),
            // Another commit of the same version: a build of ours, not another release.
            ("1.0.13", Some("LumeGX 1.0.13 (commit unknown)".into()), of("1.0.13"), None, false),
            ("1.0.13", of("1.0.12"), of("1.0.13"), told("1.0.12", "1.0.13"), true),
            ("1.0.13", None, of("1.0.13"), told(old, "1.0.13"), true),
            // Only the launcher is new.
            ("1.0.9", None, of("1.0.13"), told(old, "1.0.9"), false),
            ("1.0.13-beta.1", of("1.0.13-beta.1"), of("1.0.13-beta.1"), None, false),
            ("1.0.13", of("1.0.13-beta.1"), of("1.0.13"), told("1.0.13-beta.1", "1.0.13"), true),
        ]
        .into_iter()
        .enumerate()
        {
            let dir = t.package(&format!("mix-{n}"), version)?;
            fs::write(dir.join("bin/larp.exe"), program(larp.as_deref()))?;
            let exe = dir.join("Launcher.exe");
            fs::write(&exe, program(launcher.as_deref()))?;
            let root = Root::at(&dir);
            if update::PUBLISHER.is_none() {
                assert_eq!(two_releases(&root, &exe), said, "{n}");
            }
            assert_eq!(damaged(&root), repair, "{n}");
        }
        Ok(())
    }

    #[test]
    fn a_program_that_cannot_be_read_and_a_build_tree_do_not_stop_play() -> Result<()> {
        let t = Sandbox::new()?;
        let ours = find_build(OURS.as_bytes()).context("the launcher's own build")?;
        let dir = t.package("unread", "1.0.13")?;
        let exe = dir.join("Launcher.exe");
        fs::write(&exe, program(Some("LumeGX 1.0.13 (commit 0123456789ab)")))?;
        // No executable, and one another program holds.
        assert_eq!(two_releases(&Root::at(&dir), &exe), None);
        assert!(build_note(&dir.join("bin/larp.exe")).is_some_and(|n| n.contains("could not be read")));
        fs::write(dir.join("bin/larp.exe"), program(None))?;
        {
            use std::os::windows::fs::OpenOptionsExt;
            let _held = fs::OpenOptions::new().read(true).share_mode(0).open(dir.join("bin/larp.exe"))?;
            assert_eq!(two_releases(&Root::at(&dir), &exe), None);
            assert!(!damaged(&Root::at(&dir)));
        }
        // A build tree: the log's line only, for another commit too.
        let dev = t.0.join("target").join("release");
        fs::create_dir_all(&dev)?;
        let larp = dev.join("larp.exe");
        let named = |version: &str, commit: &str| program(Some(&format!("LumeGX {version} (commit {commit})")));
        for (bytes, said) in [
            (named(&ours.version, &ours.commit), None),
            (named(&ours.version, "unknown"), None),
            (named("1.0.1", &ours.commit), Some("is LumeGX 1.0.1 (commit ")),
            (program(None), Some("1.0.11 or older")),
        ] {
            fs::write(&larp, bytes)?;
            let root = Root::at(&dev);
            assert!(!root.packaged && root.layer.is_some());
            assert_eq!(two_releases(&root, &exe), None);
            let note = build_note(&larp);
            assert_eq!(note.is_some(), said.is_some(), "{note:?}");
            assert!(said.is_none_or(|s| note.as_ref().is_some_and(|n| n.contains(s) && n.contains(OURS))), "{note:?}");
        }
        if ours.commit != "unknown" {
            fs::write(&larp, named(&ours.version, "0123456789ab"))?;
            assert!(build_note(&larp).is_some_and(|n| n.contains("(commit 0123456789ab)")));
        }
        Ok(())
    }

    /// `larp.exe` put back by the same release: the launcher that runs is not touched, and says so. Another launcher is
    /// put in place whatever number it has, and going back to the backup brings the one before again.
    #[test]
    fn the_launcher_is_replaced_only_by_another_one() -> Result<()> {
        let t = Sandbox::new()?;
        let dir = t.package("same-launcher", "1.0.8")?;
        let exe = dir.join(paths::LAUNCHER_EXE);
        fs::write(&exe, "launcher 3.2.1")?;
        fs::remove_file(dir.join("bin/larp.exe"))?;
        // Held open as a program that runs is: it could not be moved without our knowing.
        let made = fs::metadata(&exe)?.modified()?;
        for (n, launcher, version, new) in [(0, "launcher 3.2.1", "1.0.8", false), (1, "launcher 3.2.1", "1.0.9", false), (2, "3.2.1 launcher", "1.0.10", true)] {
            let src = t.package(&format!("same-{n}"), version)?;
            fs::write(src.join(paths::LAUNCHER_EXE), launcher)?;
            let work = t.0.join(format!("same-work-{n}"));
            fs::create_dir(&work)?;
            assert_eq!(port(&Root::at(&dir), &src, version, &work, None)?, new, "{n}");
            assert_eq!(fs::read_to_string(&exe)?, launcher);
            assert_eq!(work.join("new").join(paths::LAUNCHER_EXE).exists(), !new, "{n}: moved");
            assert!(new || fs::metadata(&exe)?.modified()? == made);
            assert!(dir.join("bin/larp.exe").is_file());
        }
        // A package with a launcher older than the one that is here leaves that; one with a newer brings it.
        let system = |name: &str| PathBuf::from(r"C:\Windows\System32").join(name);
        let (low, high) = (system("version.dll"), system("vcruntime140.dll"));
        if older(&low, &high) {
            let ahead = t.package("ahead", "1.0.9")?;
            for (n, here, packed, new) in [(0, &high, &low, false), (1, &low, &high, true)] {
                fs::copy(here, ahead.join(paths::LAUNCHER_EXE))?;
                let version = format!("1.1.{n}");
                let src = t.package(&format!("ahead-{n}"), &version)?;
                fs::copy(packed, src.join(paths::LAUNCHER_EXE))?;
                let work = t.0.join(format!("ahead-work-{n}"));
                fs::create_dir(&work)?;
                assert_eq!(port(&Root::at(&ahead), &src, &version, &work, None)?, new, "{n}");
                assert!(!older(&ahead.join(paths::LAUNCHER_EXE), &high), "{n}: the newer one is there");
            }
        }
        let root = Root::at(&dir);
        let back = previous(&root, false).context("a backup")?;
        let work = t.0.join("same-back");
        fs::create_dir(&work)?;
        assert!(port(&root, back.restore.as_ref().context("its files")?, "1.0.9", &work, None)?);
        assert_eq!(fs::read_to_string(&exe)?, "launcher 3.2.1");
        Ok(())
    }

    #[test]
    fn a_damaged_folder_is_put_right_by_the_same_version() -> Result<()> {
        let t = Sandbox::new()?;
        for (n, lost) in ["bin/larp.exe", SHADERS, "bin", "VERSION"].into_iter().enumerate() {
            let dir = t.package(&format!("hurt-{n}"), "1.0.8")?;
            fs::write(dir.join(paths::LAUNCHER_EXE), "launcher")?;
            fs::write(dir.join("launcher.ini"), "local")?;
            assert!(!damaged(&Root::at(&dir)));
            let path = dir.join(lost);
            if path.is_dir() { fs::remove_dir_all(path)? } else { fs::remove_file(path)? }
            let root = Root::at(&dir);
            if lost != "VERSION" {
                assert!(damaged(&root), "{lost}");
            }
            port(&root, &t.package("whole", "1.0.8")?, "1.0.8", &t.0.join(format!("fix-{n}")), None)?;
            validate(&dir, "1.0.8")?;
            assert!(!damaged(&Root::at(&dir)));
            assert_eq!(fs::read_to_string(dir.join("launcher.ini"))?, "local");
            assert!(previous(&Root::at(&dir), false).is_none(), "nothing whole to go back to");
        }
        Ok(())
    }

    #[test]
    fn the_game_does_not_start_while_files_are_moved() -> Result<()> {
        let t = Sandbox::new()?;
        assert!(hold(&t.0, Duration::ZERO)?.is_none(), "no update was ever made here");
        fs::create_dir(t.0.join(STORE))?;
        let held = hold(&t.0, Duration::ZERO)?;
        assert!(held.is_some());
        assert!(hold(&t.0, Duration::from_millis(150)).is_err());
        drop(held);
        assert!(hold(&t.0, Duration::ZERO)?.is_some());
        Ok(())
    }

    #[test]
    fn an_update_is_given_up_only_before_it_moves_files() {
        begin();
        assert!(cancel() && cancelled() && cancel());
        STAGE.store(MOVING, Ordering::SeqCst);
        assert!(!cancel() && moving() && !cancelled());
        begin();
    }

    #[test]
    fn inconsistent_package_cannot_replace_files() -> Result<()> {
        let t = Sandbox::new()?;
        let dir = t.package("current", "1.0.7")?;
        let src = t.package("wrong", "1.0.9")?;
        assert!(port(&Root::at(&dir), &src, "1.0.8", &t.0.join("step"), None).is_err());
        validate(&dir, "1.0.7")
    }
    #[test]
    fn work_folders_left_by_updates_go_and_backups_stay() -> Result<()> {
        let t = Sandbox::new()?;
        let dir = t.package("game", "1.0.8")?;
        let store = dir.join(STORE);
        let left = |name: &str| -> Result<PathBuf> {
            let p = store.join(name);
            fs::create_dir_all(p.join("old"))?;
            fs::write(p.join("old").join("LumeGX Launcher.exe"), "old launcher")?;
            fs::write(p.join("package"), "zip")?;
            Ok(p)
        };
        let work = left("tmp-1-2")?;
        let backup = store.join("1-2").join("files");
        fs::create_dir_all(&backup)?;
        fs::write(backup.join("VERSION"), "1.0.7")?;
        // While an update holds the lock: kept.
        let lock = fs::OpenOptions::new().create(true).truncate(false).write(true).open(store.join("update.lock"))?;
        lock.try_lock()?;
        tidy(&Root::at(&dir));
        assert!(work.exists());
        drop(lock);
        tidy(&Root::at(&dir));
        assert!(!work.exists());
        assert!(backup.join("VERSION").is_file());
        // The folder not whole (no larp.exe): a failed update's work folder is kept.
        let work = left("tmp-3-4")?;
        fs::remove_file(dir.join("bin/larp.exe"))?;
        fs::write(dir.join("bin/x"), "")?;
        let mut root = Root::at(&dir);
        root.packaged = true;
        tidy(&root);
        assert!(work.exists());
        Ok(())
    }
    #[test]
    fn damaged_backup_is_rejected() -> Result<()> {
        let t = Sandbox::new()?;
        let dir = t.package("backup", "1.0.7")?;
        seal(&dir)?;
        fs::write(dir.join("bin/larp.exe"), "broken")?;
        assert!(verify_snapshot(&dir).is_err());
        Ok(())
    }

    #[test]
    fn bad_checksum_stops_install() -> Result<()> {
        let t = Sandbox::new()?;
        let file = t.0.join("test");
        fs::write(&file, "test")?;
        let sha = larp_net::sha256_file(&file)?;
        verify(&file, &format!("{sha}  test"))?;
        fs::write(&file, "changed")?;
        assert!(verify(&file, &sha).is_err());
        Ok(())
    }
    /// The launcher is replaced while it runs, and at no moment is there none.
    #[test]
    fn a_program_that_runs_is_replaced_in_one_step() -> Result<()> {
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        let t = Sandbox::new()?;
        let me = t.0.join("me.exe");
        let system = PathBuf::from(std::env::var("SystemRoot")?).join("System32");
        fs::copy(system.join("PING.EXE"), &me)?;
        let mut runs = std::process::Command::new(&me).args(["-n", "30", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn()?;
        let over = AtomicBool::new(false);
        let (swapped, missed) = std::thread::scope(|scope| {
            let watch = scope.spawn(|| {
                let mut missed = 0;
                while !over.load(SeqCst) {
                    missed += usize::from(fs::symlink_metadata(&me).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound));
                }
                missed
            });
            let swapped = (0..100).all(|n| {
                let next = t.0.join("next.exe");
                fs::write(&next, n.to_string()).is_ok() && replace(&next, &me, &t.0.join(format!("{n}.old"))) && fs::read_to_string(&me).is_ok_and(|now| now == n.to_string())
            });
            over.store(true, SeqCst);
            (swapped, watch.join().unwrap())
        });
        let ran = runs.try_wait()?.is_none();
        runs.kill()?;
        runs.wait()?;
        assert!(swapped && ran);
        assert_eq!(missed, 0);
        assert_eq!(fs::metadata(t.0.join("0.old"))?.len(), fs::metadata(system.join("PING.EXE"))?.len(), "the one before is kept");
        Ok(())
    }
    #[test]
    fn independent_vista_swap_preserves_engine() -> Result<()> {
        let t = Sandbox::new()?;
        let dir = t.package("current", "1.0.7")?;
        let src = t.0.join("download");
        fs::write(&src, "new")?;
        // The packages' own name for it, and the one it had beside another launcher.
        for name in [paths::LAUNCHER_EXE, "Vista.exe"] {
            let me = dir.join(name);
            fs::write(&me, "old")?;
            vista(&Root::at(&dir), &src, update::VISTA, &t.0.join(format!("swap-{name}")), &me)?;
            assert_eq!(fs::read_to_string(&me)?, "new");
            validate(&dir, "1.0.7")?;
            // And back again, from the copy it kept.
            let back = previous(&Root::at(&dir), true).and_then(|r| r.restore).context("backup")?;
            verify_snapshot(&back)?;
            assert_eq!(fs::read_to_string(back.join("Vista.exe"))?, "old");
        }
        // Not a file elsewhere.
        assert!(vista(&Root::at(&dir), &src, "3.0.1", &t.0.join("other"), &t.0.join("Vista.exe")).is_err());
        Ok(())
    }
    #[test]
    #[ignore = "explicit network test with isolated test data"]
    fn github_beta_update_and_restore() -> Result<()> {
        let t = Sandbox::new()?;
        let dir = t.package("current", "1.0.7")?;
        let cat = update::catalog(false, true)?;
        let rel = cat
            .history
            .iter()
            .find(|r| r.tag == "v1.0.8-beta.2")
            .context("beta")?;
        let status = Progress::default();
        install(&Root::at(&dir), rel, &status)?;
        validate(&dir, "1.0.8-beta.2")?;
        let root = Root::at(&dir);
        let back = previous(&root, false).context("backup")?;
        install(&root, &back, &status)?;
        validate(&dir, "1.0.7")?;
        assert_eq!(fs::read_to_string(dir.join("bin/larp.exe"))?, "1.0.7");
        Ok(())
    }
}

