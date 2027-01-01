//! "RDNative (experimental driver)": a set of Direct3D DLLs that `larp.exe` uses in place of the card
//! maker's driver, on RX 5000 cards. It is no part of LumeGX: a closed program of its own, fetched when asked from the latest release
//! of its repository ([`PAGE`]) into `bin\RDNative`, off until the player turns it on and has read its caution.
//!
//! Windows takes a `d3d12.dll` beside a program for everything that program starts, so its three DLLs lie beside
//! `larp.exe` only while its check or the game runs: [`place`] puts them there before a start and [`put_away`] takes them out
//! after it, at the launcher's next start where the PC went down, and before an update or a way back to an older
//! version. The rest of the time they are in `bin\RDNative\LumeGX`, where nothing loads them. A file of one of
//! those names that the launcher did not put there (ReShade, OptiScaler, a copy made by hand) is never
//! written over nor taken away: [`MARK`] names the ones that are its own, with their SHA-256.
//!
//! Whether the PC can use it is its own check's to say (`rdnative-check.exe`, [`check`]), asked before every start; its words
//! are shown as they are. `play.log` begins with what was so ([`head_note`]).

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};

use crate::paths::Layer;
use crate::play::extra_variables;
use crate::settings::Settings;

/// Whether the launcher offers it at all: false leaves no word of it in the window, and nothing of it is used.
/// Its author permits this to the launcher in the official releases of LumeGX (`PERMISSION-LUMEGX.txt` in its repository
/// and its package), not to forks: false in one.
pub const OFFERED: bool = true;

/// Its repository. The files of a release: [`ASSET`] and the same name with `.sha256`.
pub const PAGE: &str = "https://github.com/SonicRaT/RDNative";
const ASSET: &str = "RDNative.zip";
/// GitHub's own word on the files of the release with a tag: their SHA-256 as they were uploaded.
const FILES: &str = "https://api.github.com/repos/SonicRaT/RDNative/releases/tags/";
/// The lowest version taken, compared by its numbers.
pub const LEAST: &str = "0.9.11";
/// GitHub, and where it keeps the files of releases.
const HOSTS: [&str; 2] = ["github.com", ".githubusercontent.com"];
/// The most a package may have: its size, its files' together, and how many (some 12 MB, 37 MB and a few dozen).
const ZIP_MOST: u64 = 64 << 20;
const FILES_MOST: u64 = 256 << 20;
const COUNT_MOST: usize = 2_000;

pub const DLLS: [&str; 3] = ["d3d12.dll", "dxgi.dll", "d3d11.dll"];
/// Its folder, beside `larp.exe` as it needs it; in it the launcher's own ([`KEPT`]) with the DLLs and [`RECORD`].
const FOLDER: &str = "RDNative";
const KEPT: &str = "LumeGX";
/// `version <x>`, `tag <x>` and each DLL with its SHA-256.
const RECORD: &str = "installed.txt";
/// Beside `larp.exe` while the DLLs are: each with its SHA-256.
const MARK: &str = "rdnative-placed.txt";
const LOCK: &str = "rdnative.lock";
/// What its Direct3D part (DXVK) writes where the program that uses it was started: `<program>_<part>.log`. Its check is started
/// in `bin`, the game in the folder above.
const CHECK_TRACES: [&str; 2] = ["rdnative-check_dxgi.log", "rdnative-check_d3d11.log"];
const GAME_TRACES: [&str; 2] = ["larp_dxgi.log", "larp_d3d11.log"];
/// ViceHook's loader: with it the game stays on Windows' own DLLs, and nothing says so.
const LOADER: &str = "xinput1_4.dll";

/// What the game needs with it. They stand over the player's own of the same names ([`overridden`]).
pub const NEEDS: [(&str, &str); 3] = [("LARP_OWN_DLLS", "trust"), ("LARP_MESH_RECORDS", "1"), ("LARP_BARYCENTRICS", "0")];
/// Intel's frame generation, never beside it: the graphics card was lost with the two together.
pub const NEVER: &str = "LARP_XESS_FG";

/// What it wrote of a session, as it goes with the other logs (`larp.exe zip-logs` takes every `.log` there, names stripped):
/// its log, what it noted of a lost card, and the log of its check. The files are of [`data`]; nothing else there is
/// taken (its `state.ini` holds the paths of programs).
const LOG: (&str, &str) = ("larp.exe.log", "rdnative.log");
const LOSS: (&str, &str) = ("lost.txt", "rdnative-lost.log");
const CHECKS: (&str, &str) = ("rdnative-check.exe.log", "rdnative-check.log");
const LOG_MOST: u64 = 1 << 20;
const LOSS_MOST: u64 = 64 << 10;

/// How a card stands to it. None: not offered there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    /// RX 5700 and 5700 XT.
    Tried,
    /// The other RX 5000.
    Untested,
}

pub fn tier(gpu: &str) -> Option<Tier> {
    let gpu = gpu.to_ascii_uppercase();
    let number = crate::system::number_after(&gpu, "RX ").filter(|n| gpu.contains("RADEON") && (5000..6000).contains(n))?;
    // (A 5700M is a laptop's card.)
    let laptop = gpu.contains(&format!("{number}M"));
    Some(if number == 5700 && !laptop { Tier::Tried } else { Tier::Untested })
}

// ---- the package ----

/// Why there is nothing to fetch, which is no error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quiet {
    /// No repository, no release, or none with the package yet.
    NotYet,
    /// GitHub did not answer.
    Offline,
    /// The latest release is under [`LEAST`].
    Old,
}

impl std::fmt::Display for Quiet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Quiet::NotYet => "RDNative: no release yet",
            Quiet::Offline => "RDNative: GitHub does not answer",
            Quiet::Old => "RDNative: the latest release is too old",
        })
    }
}

impl std::error::Error for Quiet {}

/// The text's key for a download that ended with `said`, where that is no error ([`LEAST`] goes into it).
pub fn quiet(said: &str) -> Option<&'static str> {
    [(Quiet::NotYet, "rdn_not_yet"), (Quiet::Offline, "rdn_offline"), (Quiet::Old, "rdn_old")].into_iter().find(|(q, _)| q.to_string() == said).map(|(_, key)| key)
}

/// Where releases come from: GitHub, or a test's own.
trait Releases {
    /// The latest release's tag.
    fn latest(&self) -> Result<String>;
    fn text(&self, url: &str) -> Result<String>;
    /// The host's own SHA-256 of the package in the release `tag`, where it says one.
    fn digest(&self, tag: &str) -> Option<String>;
    fn file(&self, url: &str, to: &Path, say: &dyn Fn(String)) -> Result<()>;
}

struct GitHub;

impl Releases for GitHub {
    fn latest(&self) -> Result<String> {
        let (status, to) = larp_net::redirect(&format!("{PAGE}/releases/latest")).map_err(|_| Quiet::Offline)?;
        ensure!(status == 404 || (300..400).contains(&status), "GitHub answered {status}");
        tag_in(to.as_deref()).ok_or_else(|| Quiet::NotYet.into())
    }

    fn text(&self, url: &str) -> Result<String> {
        match larp_net::text_from(url, &HOSTS) {
            Ok((200, text)) => Ok(text),
            Ok((404, _)) => Err(Quiet::NotYet.into()),
            Ok((status, _)) => bail!("{url} answered {status}"),
            Err(_) => Err(Quiet::Offline.into()),
        }
    }

    fn digest(&self, tag: &str) -> Option<String> {
        let (status, text) = larp_net::text_from(&format!("{FILES}{tag}"), &["api.github.com"]).ok()?;
        (status == 200).then(|| digest_in(&text))?
    }

    fn file(&self, url: &str, to: &Path, say: &dyn Fn(String)) -> Result<()> {
        larp_net::download_from(url, to, &HOSTS, ZIP_MOST, |done, total| {
            say(match total {
                Some(t) if t > 0 => format!("{ASSET}: {} / {} MB", done >> 20, (t >> 20).max(1)),
                _ => format!("{ASSET}: {} MB", done >> 20),
            });
        })
        .with_context(|| format!("download of {url}"))
    }
}

/// The tag in the address GitHub leads to from a repository's latest release. (With no release it leads to the list of them,
/// with no repository nowhere.)
fn tag_in(address: Option<&str>) -> Option<String> {
    let tag = address?.strip_prefix(PAGE)?.strip_prefix("/releases/tag/")?;
    is_name(tag).then(|| tag.to_owned())
}

/// A tag or a version as it may stand in an address or a line.
fn is_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 40 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b)) && !s.contains("..")
}

/// The first four numbers of a version or a tag (`v0.9.11`).
fn numbers(v: &str) -> [u32; 4] {
    let part = |p: &str| p.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u32>().unwrap_or(0);
    let mut all = v.trim_start_matches(['v', 'V']).split('.').map(part).chain(std::iter::repeat(0));
    [(); 4].map(|()| all.next().unwrap_or(0))
}

/// Whether `version` is [`LEAST`] or later, by its numbers.
fn recent(version: &str) -> bool {
    numbers(version) >= numbers(LEAST)
}

/// The latest release's tag, asked of GitHub.
pub fn latest() -> Result<String> {
    GitHub.latest()
}

/// The version of the release `tag`, if it is later than the one here.
pub fn newer<'a>(tag: &'a str, have: &Installed) -> Option<&'a str> {
    (numbers(tag) > numbers(&have.version)).then(|| tag.trim_start_matches(['v', 'V']))
}

/// The SHA-256 of [`ASSET`] in GitHub's list of a release's files.
fn digest_in(json: &str) -> Option<String> {
    let release: serde_json::Value = serde_json::from_str(json).ok()?;
    let asset = release["assets"].as_array()?.iter().find(|a| a["name"] == ASSET)?;
    asset["digest"].as_str()?.strip_prefix("sha256:").filter(|h| is_hash(h)).map(str::to_ascii_uppercase)
}

/// The hash a `.sha256` file gives for [`ASSET`]: `<hash>  <name>`.
fn hash_in(text: &str) -> Option<String> {
    let mut words = text.trim_start_matches('\u{feff}').split_whitespace();
    let hash = words.next().filter(|h| is_hash(h))?.to_ascii_uppercase();
    words.next().is_none_or(|name| name.trim_start_matches('*') == ASSET).then_some(hash)
}

fn is_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The files and folders a zip lists, with their sizes unpacked; an error for one that is not whole or holds links.
fn listed(zip: &[u8]) -> Result<Vec<(String, u64)>> {
    let u16_at = |at: usize| zip.get(at..at + 2).map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])));
    let u32_at = |at: usize| zip.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let cut = || format!("{ASSET} is not a whole zip");
    let end = (zip.len().saturating_sub(22 + 0xFFFF)..=zip.len().saturating_sub(22)).rev().find(|&at| u32_at(at) == Some(0x0605_4B50)).with_context(cut)?;
    let (count, mut at) = (u16_at(end + 10).with_context(cut)?, u32_at(end + 16).with_context(cut)? as usize);
    let mut all = Vec::new();
    for _ in 0..count {
        ensure!(u32_at(at) == Some(0x0201_4B50), cut());
        let (size, name, extra, comment) = (u32_at(at + 24), u16_at(at + 28), u16_at(at + 30), u16_at(at + 32));
        let (size, name, extra, comment) = (size.with_context(cut)?, name.with_context(cut)?, extra.with_context(cut)?, comment.with_context(cut)?);
        // (A link, as Unix' zips keep one.)
        ensure!(u32_at(at + 38).with_context(cut)? >> 28 != 0xA, "{ASSET} holds a link");
        let bytes = zip.get(at + 46..at + 46 + name).with_context(cut)?;
        all.push((std::str::from_utf8(bytes).with_context(cut)?.to_owned(), u64::from(size)));
        at += 46 + name + extra + comment;
    }
    Ok(all)
}

/// That a package holds what it may and nothing else: the DLLs, and files in its folder.
fn fits(files: &[(String, u64)]) -> Result<()> {
    ensure!(files.len() <= COUNT_MOST && files.iter().map(|f| f.1).sum::<u64>() <= FILES_MOST, "{ASSET} is larger than expected");
    let mut seen = std::collections::HashSet::new();
    for (name, _) in files {
        let plain = name.strip_suffix('/').unwrap_or(name);
        let parts: Vec<&str> = plain.split('/').collect();
        let bad = |p: &&str| p.is_empty() || p.ends_with(['.', ' ']) || p.contains(|c: char| c.is_control() || "\\:*?\"<>|".contains(c));
        let place = match parts.as_slice() {
            [one] => DLLS.contains(one) || (*one == FOLDER && name.ends_with('/')),
            [top, below, ..] => *top == FOLDER && !below.eq_ignore_ascii_case(KEPT),
            [] => false,
        };
        ensure!(place && !parts.iter().any(|p| bad(p)), "{ASSET} holds a file out of place: {name}");
        ensure!(seen.insert(plain.to_ascii_lowercase()), "{ASSET} holds a file twice: {name}");
    }
    Ok(())
}

/// What a DLL calls the program it is of.
fn product(file: &Path) -> Option<String> {
    #[cfg(test)]
    if std::fs::read(file).is_ok_and(|b| b.starts_with(b"made up RDNative")) {
        return Some(FOLDER.to_owned());
    }
    crate::paths::product_name(file)
}

/// The version an unpacked package names, once all it needs is there.
fn whole_package(dir: &Path) -> Result<String> {
    for dll in DLLS {
        ensure!(product(&dir.join(dll)).as_deref() == Some(FOLDER), "{dll} in {ASSET} is missing or not RDNative's");
    }
    let folder = dir.join(FOLDER);
    ensure!(checker(dir).is_file(), "rdnative-check.exe is not in {ASSET}");
    ensure!(licence_in(&folder).is_some(), "the licence is not in {ASSET}");
    let version = std::fs::read_to_string(folder.join("version.txt")).with_context(|| format!("version.txt in {ASSET}"))?;
    let version = version.trim_start_matches('\u{feff}').trim();
    ensure!(is_name(version), "version.txt in {ASSET} names no version");
    Ok(version.to_owned())
}

fn checker(bin: &Path) -> PathBuf {
    bin.join(FOLDER).join("rdnative-check.exe")
}

fn licence_in(folder: &Path) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter(|e| ["licence", "license"].iter().any(|w| e.file_name().to_string_lossy().to_ascii_lowercase().starts_with(w)))
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    found.sort();
    found.into_iter().next()
}

/// The licence that came with it.
pub fn licence(layer: &Layer) -> Option<PathBuf> {
    licence_in(&layer.bin.join(FOLDER))
}

/// The latest release into `bin\RDNative`, checked, whole or not at all; the lines of what was done.
/// `deps::install` calls it with its lock held.
pub fn install(bin: &Path, say: &dyn Fn(String)) -> Result<Vec<String>> {
    install_from(&GitHub, bin, say)
}

fn install_from(from: &dyn Releases, bin: &Path, say: &dyn Fn(String)) -> Result<Vec<String>> {
    let tag = from.latest()?;
    if let Some(have) = installed(bin).filter(|have| have.tag == tag && have.whole(bin)) {
        return Ok(vec![format!("RDNative {}: already the newest", have.version)]);
    }
    ensure!(put_away(bin), "RDNative is in use: close the game first");
    let url = format!("{PAGE}/releases/download/{tag}/{ASSET}");
    let hash = hash_in(&from.text(&format!("{url}.sha256"))?).with_context(|| format!("{ASSET}.sha256 of {tag} holds no hash"))?;
    // A second word on it, where GitHub gives one (its count of questions an hour may be used up).
    ensure!(from.digest(&tag).is_none_or(|own| own == hash), "GitHub's own SHA-256 of {ASSET} is not the one in {ASSET}.sha256; not installed");
    let new = bin.join(NEW);
    let _ = std::fs::remove_dir_all(&new);
    std::fs::create_dir_all(&new)?;
    let done = unpack_into(from, bin, &new, (&url, &tag, &hash), say);
    let _ = std::fs::remove_dir_all(&new);
    done
}

/// Its folders while an install is under way ([`crate::deps::tidy`] takes away what one cut short left).
pub const NEW: &str = "RDNative.new";
pub const OLD: &str = "RDNative.old";

fn unpack_into(from: &dyn Releases, bin: &Path, new: &Path, (url, tag, hash): (&str, &str, &str), say: &dyn Fn(String)) -> Result<Vec<String>> {
    let zip = new.join(ASSET);
    from.file(url, &zip, say)?;
    let got = larp_net::sha256_file(&zip)?;
    ensure!(got == hash, "SHA-256 of {url} is {got}, not {hash}; not installed");
    say("RDNative: unpacking".to_owned());
    fits(&listed(&std::fs::read(&zip)?)?)?;
    let x = new.join("x");
    larp_net::unzip(&zip, &x, &[])?;
    let version = whole_package(&x)?;
    ensure!(recent(&version), Quiet::Old);
    let folder = x.join(FOLDER);
    let kept = folder.join(KEPT);
    std::fs::create_dir_all(&kept)?;
    let mut record = format!("version {version}\r\ntag {tag}\r\n");
    for dll in DLLS {
        std::fs::rename(x.join(dll), kept.join(dll))?;
        record.push_str(&format!("{dll} {}\r\n", larp_net::sha256_file(&kept.join(dll))?));
    }
    std::fs::write(kept.join(RECORD), record)?;
    // Put in place whole: ours goes, a folder put there by hand is kept beside it.
    let to = bin.join(FOLDER);
    let old = bin.join(OLD);
    let _ = std::fs::remove_dir_all(&old);
    let aside = if installed(bin).is_some() {
        old.clone()
    } else {
        (1..).map(|n| bin.join(if n == 1 { format!("{FOLDER}.before") } else { format!("{FOLDER}.before{n}") })).find(|p| !p.exists()).context("a name for the old folder")?
    };
    let had = to.exists();
    if had {
        std::fs::rename(&to, &aside).context("RDNative's folder is in use")?;
    }
    if let Err(e) = std::fs::rename(&folder, &to) {
        if had {
            let _ = std::fs::rename(&aside, &to);
        }
        return Err(e).context("putting RDNative in place");
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(vec![format!("RDNative {version}: in {} (its release's SHA-256 checked)", to.display())])
}

/// What the launcher put into `bin\RDNative`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub version: String,
    tag: String,
    dlls: Vec<(String, String)>,
}

pub fn installed(bin: &Path) -> Option<Installed> {
    let lines = pairs(&bin.join(FOLDER).join(KEPT).join(RECORD))?;
    let of = |key: &str| lines.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
    let dlls: Option<Vec<_>> = DLLS.iter().map(|dll| Some(((*dll).to_owned(), of(dll).filter(|h| is_hash(h))?))).collect();
    Some(Installed { version: of("version")?, tag: of("tag")?, dlls: dlls? })
}

impl Installed {
    /// Whether its files are there as they came.
    pub fn whole(&self, bin: &Path) -> bool {
        checker(bin).is_file() && self.dlls.iter().all(|(dll, hash)| is(&bin.join(FOLDER).join(KEPT).join(dll), hash))
    }

    fn hash(&self, dll: &str) -> &str {
        self.dlls.iter().find(|(d, _)| d == dll).map_or("", |(_, h)| h)
    }
}

fn pairs(file: &Path) -> Option<Vec<(String, String)>> {
    let text = std::fs::read_to_string(file).ok()?;
    Some(text.lines().filter_map(|l| l.trim().split_once(' ')).map(|(k, v)| (k.to_owned(), v.trim().to_owned())).collect())
}

fn is(file: &Path, hash: &str) -> bool {
    file.is_file() && larp_net::sha256_file(file).is_ok_and(|h| h == hash)
}

/// All of it gone: its settings, logs and shaders in `data` ([`data`]) and the shaders in `shared` ([`shared`]) too.
/// (But for its logs in LumeGX's own `logs`: [`drop_logs`], once they are not to be shared any more.)
pub fn remove(layer: &Layer, data: Option<&Path>, shared: Option<&Path>) -> Result<()> {
    let bin = &layer.bin;
    ensure!(put_away(bin), "RDNative is in use: close the game first");
    if installed(bin).is_some() {
        std::fs::remove_dir_all(bin.join(FOLDER)).context("RDNative's folder is in use")?;
    }
    drop_traces(layer);
    let _ = std::fs::remove_file(bin.join(LOCK));
    if let Some(data) = data.filter(|d| d.is_dir()) {
        std::fs::remove_dir_all(data).with_context(|| data.display().to_string())?;
    }
    if let Some(shared) = shared {
        let cache = shared.join("cache");
        if cache.is_dir() {
            std::fs::remove_dir_all(&cache).with_context(|| cache.display().to_string())?;
        }
        // (Only if nothing else is in it.)
        let _ = std::fs::remove_dir(shared);
    }
    Ok(())
}

/// The logs of [`CHECK_TRACES`] and [`GAME_TRACES`], gone.
fn drop_traces(layer: &Layer) {
    for name in CHECK_TRACES.iter().chain(&GAME_TRACES) {
        for dir in [&layer.bin, &layer.home] {
            let _ = std::fs::remove_file(dir.join(name));
        }
    }
}

#[cfg(test)]
thread_local! {
    /// The tests of this thread: what stands for Windows' two folders. Never this PC's own, which [`remove`] would empty.
    pub static PLACES: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Windows' folder that the variable `name` gives.
fn place_of(name: &str) -> Option<std::ffi::OsString> {
    #[cfg(test)]
    return PLACES.with_borrow(|p| p.as_ref().map(|p| p.join(name).into_os_string()));
    #[cfg(not(test))]
    std::env::var_os(name)
}

pub fn data() -> Option<PathBuf> {
    folder_in(place_of("LOCALAPPDATA"))
}

/// Its folder in `place`; none where that is not a whole path (empty, say): [`remove`] deletes there.
fn folder_in(place: Option<std::ffi::OsString>) -> Option<PathBuf> {
    place.map(PathBuf::from).filter(|p| p.is_absolute()).map(|p| p.join(FOLDER))
}

/// Where its shaders are (`cache` in it) for a player whose [`data`] has a name the PC's code page cannot write.
pub fn shared() -> Option<PathBuf> {
    folder_in(place_of("ProgramData"))
}

// ---- beside larp.exe ----

/// Why it cannot be put beside `larp.exe`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    /// Another program's file (or OptiScaler) is there.
    Other(String),
    /// A mod's loader that keeps it from being used.
    Loader(&'static str),
    /// Not as it came: to be fetched again.
    Damaged,
    /// Under [`LEAST`].
    Old,
    Failed(String),
}

impl Stop {
    /// The text's key, and what goes into it.
    pub fn words(&self) -> (&'static str, String) {
        match self {
            Stop::Other(file) => ("rdn_other", file.clone()),
            Stop::Loader(file) => ("rdn_loader", (*file).to_owned()),
            Stop::Damaged => ("rdn_damaged", String::new()),
            Stop::Old => ("rdn_old", LEAST.to_owned()),
            Stop::Failed(why) => ("rdn_failed", why.clone()),
        }
    }
}

/// The lock of the files beside `larp.exe`, held from [`place`] until the game is started from them ([`release`]) or they are
/// gone again: another window of the launcher takes nothing away meanwhile.
static HELD: Mutex<Vec<(PathBuf, std::fs::File)>> = Mutex::new(Vec::new());

fn hold(bin: &Path) -> bool {
    let Ok(mut held) = HELD.lock() else { return false };
    if held.iter().any(|(at, _)| at == bin) {
        return true;
    }
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(bin.join(LOCK));
    let Some(file) = file.ok().filter(|f| f.try_lock().is_ok()) else { return false };
    held.push((bin.to_owned(), file));
    true
}

/// The game runs from the files now, or they are gone.
pub fn release(bin: &Path) {
    if let Ok(mut held) = HELD.lock() {
        held.retain(|(at, _)| at != bin);
    }
}

/// The hash the launcher put `dll` there with, if it did.
fn placed(bin: &Path, dll: &str) -> Option<String> {
    pairs(&bin.join(MARK))?.into_iter().find(|(d, _)| d == dll).map(|(_, h)| h)
}

/// What stands in its way beside `larp.exe`, by what lies there.
pub fn in_the_way(bin: &Path) -> Option<Stop> {
    if bin.join("OptiScaler.ini").exists() || bin.join("OptiScaler").is_dir() {
        return Some(Stop::Other("OptiScaler".to_owned()));
    }
    let other = |dll: &str| bin.join(dll).exists() && !placed(bin, dll).is_some_and(|hash| is(&bin.join(dll), &hash));
    if let Some(dll) = DLLS.iter().find(|dll| other(dll)) {
        return Some(Stop::Other((*dll).to_owned()));
    }
    bin.join(LOADER).exists().then_some(Stop::Loader(LOADER))
}

/// The DLLs beside `larp.exe`, each checked: all of them or none. Its folder is not touched, here or by [`put_away`]: its test of the
/// card is remembered by the size and the write time of a file in it, and would run again.
pub fn place(bin: &Path) -> Result<(), Stop> {
    let have = installed(bin).ok_or(Stop::Damaged)?;
    if !recent(&have.version) {
        return Err(Stop::Old);
    }
    if let Some(stop) = in_the_way(bin) {
        return Err(stop);
    }
    if !hold(bin) {
        return Err(Stop::Failed("another window of the launcher is using RDNative".to_owned()));
    }
    if have.dlls.iter().all(|(dll, hash)| placed(bin, dll).as_deref() == Some(hash) && is(&bin.join(dll), hash)) {
        return Ok(());
    }
    if !have.whole(bin) {
        release(bin);
        return Err(Stop::Damaged);
    }
    // (Another version's, left there.)
    if !take_out(bin) {
        release(bin);
        return Err(Stop::Failed("RDNative is in use".to_owned()));
    }
    let put = || -> Result<(), Stop> {
        let failed = |e: std::io::Error| Stop::Failed(e.to_string());
        // First, so that whatever happens next the files are known for the launcher's.
        let mut mark: String = have.dlls.iter().map(|(dll, hash)| format!("{dll} {hash}\r\n")).collect();
        // It only ever adds to this one: what is there now is of earlier runs.
        let before = data().and_then(|d| std::fs::metadata(d.join(LOSS.0)).ok()).map_or(0, |m| m.len());
        mark.push_str(&format!("{} {before}\r\n", LOSS.0));
        crate::paths::write_whole(&bin.join(MARK), mark).map_err(failed)?;
        for (dll, _) in &have.dlls {
            let part = bin.join(part_of(dll));
            std::fs::copy(bin.join(FOLDER).join(KEPT).join(dll), &part).map_err(failed)?;
            std::fs::OpenOptions::new().write(true).open(&part).and_then(|f| f.sync_all()).map_err(failed)?;
            // Another program's may have come there since it was looked for.
            move_new(&part, &bin.join(dll)).map_err(|e| if bin.join(dll).exists() { Stop::Other(dll.clone()) } else { failed(e) })?;
        }
        Ok(())
    };
    put().inspect_err(|_| {
        put_away(bin);
    })
}

/// `from` as `to`, which must not be there yet. (`std::fs::rename` replaces what is.)
fn move_new(from: &Path, to: &Path) -> std::io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
    // SAFETY: two terminated paths.
    let moved = unsafe { MoveFileExW(crate::paths::wide_path(from).as_ptr(), crate::paths::wide_path(to).as_ptr(), MOVEFILE_WRITE_THROUGH) };
    if moved == 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
}

fn part_of(dll: &str) -> String {
    format!("rdnative-{dll}.part")
}

/// The DLLs the launcher put beside `larp.exe`, gone again: only those, and only as it put them. False: one could
/// not be taken away (in use, or another window is at it), and stays known for the launcher's.
pub fn put_away(bin: &Path) -> bool {
    if !bin.join(MARK).exists() {
        release(bin);
        return true;
    }
    let done = hold(bin) && take_out(bin);
    release(bin);
    done
}

fn take_out(bin: &Path) -> bool {
    let mark = bin.join(MARK);
    if !mark.exists() {
        return true;
    }
    let mut gone = true;
    for dll in DLLS {
        let _ = std::fs::remove_file(bin.join(part_of(dll)));
        let Some(hash) = placed(bin, dll) else { continue };
        let file = bin.join(dll);
        // A process that just ended may hold it a moment longer.
        for wait in [0, 100, 200, 400, 800] {
            std::thread::sleep(Duration::from_millis(wait));
            gone = match larp_net::sha256_file(&file) {
                _ if !file.exists() => true,
                // Another program's by now.
                Ok(now) if now != hash => true,
                Ok(_) => std::fs::remove_file(&file).is_ok(),
                Err(_) => false,
            };
            if gone {
                break;
            }
        }
        if !gone {
            break;
        }
    }
    for name in CHECK_TRACES {
        let _ = std::fs::remove_file(bin.join(name));
    }
    gone && std::fs::remove_file(mark).is_ok()
}

/// After a run, or at the launcher's start after one that was cut short: its logs of that run beside the others, and its
/// DLLs away. Nothing while a game runs.
pub fn after_run(layer: &Layer, data: Option<&Path>) {
    let bin = &layer.bin;
    let Ok(since) = std::fs::metadata(bin.join(MARK)).and_then(|m| m.modified()) else { return };
    if crate::paths::game_running() || !hold(bin) {
        return;
    }
    if let Some(data) = data {
        let logs = layer.home.join("logs");
        let before = placed(bin, LOSS.0).and_then(|n| n.parse().ok()).unwrap_or(0);
        for ((from, to), before, most) in [(LOG, 0, LOG_MOST), (LOSS, before, LOSS_MOST)] {
            if let Some(text) = written_since(&data.join(from), since, before, most) {
                let _ = std::fs::write(logs.join(to), text);
            }
        }
    }
    drop_traces(layer);
    put_away(bin);
}

/// The end of `file` if it was written at `since` or later: what stands past its first `before` bytes (all of it, where
/// it is shorter by now), at most `most`.
fn written_since(file: &Path, since: std::time::SystemTime, before: u64, most: u64) -> Option<String> {
    let there = std::fs::metadata(file).ok()?;
    if there.modified().ok()? < since {
        return None;
    }
    let new = if there.len() < before { there.len() } else { there.len() - before };
    (new > 0).then(|| crate::services::log_tail(file, new.min(most)))?
}

// ---- its check ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Used,
    /// It works, and something may keep the game from using it: its words say what.
    Warned,
    No,
}

/// What its check said: shown and written down, never read for a meaning (that is its exit code's).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    pub verdict: Verdict,
    pub text: String,
    /// One word for the log (`--reason`).
    pub word: String,
}

impl Checked {
    /// The text's key for its no, and what goes into it.
    pub fn words(&self) -> (&'static str, String) {
        if self.word == FAILED_STARTS { ("rdn_failed_starts", String::new()) } else { ("m_rdn_no", self.text.clone()) }
    }
}

/// It turned itself off: the game ended twice in a row within its first minute, by a crash or closed by force.
const FAILED_STARTS: &str = "failed-starts";

/// The last check's words and the folder it was in, for the log of the start that follows it.
static LAST: Mutex<Option<(PathBuf, Checked)>> = Mutex::new(None);

/// The first check with a card and a driver tries the card for up to 20 s.
const CHECK_TIME: Duration = Duration::from_secs(40);
const SHORT_TIME: Duration = Duration::from_secs(10);

/// How it is asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// Before a start.
    Start,
    /// The player turns it on.
    On,
    /// The same, for the first time since the graphics card was lost: what it kept of failed starts and of its own
    /// test is forgotten first.
    OnAnew,
}

/// Its check, with its files in place beside `larp.exe`, where they are left. Up to a minute or two: not for the
/// window's thread.
pub fn check(layer: &Layer, ask: Ask) -> Result<Checked, Stop> {
    let bin = &layer.bin;
    place(bin)?;
    let run = |arg: Option<&str>, time| {
        let mut cmd = std::process::Command::new(checker(bin));
        cmd.args(arg).current_dir(bin);
        run_for(cmd, time)
    };
    let all = || {
        let began = std::time::SystemTime::now();
        let said = run(None, CHECK_TIME);
        // (Asked again, it begins its log anew.)
        keep_check(layer, data().as_deref(), began);
        checked(said, || run(Some("--reason"), SHORT_TIME))
    };
    if ask == Ask::OnAnew {
        run(Some("--reset"), SHORT_TIME);
    }
    let mut said = all();
    // The way back that `rdn_failed_starts` names: the player turns it on again.
    if ask == Ask::On && said.verdict == Verdict::No && said.word == FAILED_STARTS {
        run(Some("--reset"), SHORT_TIME);
        said = all();
    }
    if let Ok(mut last) = LAST.lock() {
        *last = Some((bin.to_owned(), said.clone()));
    }
    Ok(said)
}

/// The log of a check that `began` then, beside the others. The card is tried once for each version, card and driver, and only
/// that check's log says how it went: it stays until another try, with its date.
fn keep_check(layer: &Layer, data: Option<&Path>, began: std::time::SystemTime) {
    let to = layer.home.join("logs").join(CHECKS.1);
    // (A file's time is taken from a coarser clock.)
    let began = began - Duration::from_secs(1);
    let Some(text) = data.and_then(|d| written_since(&d.join(CHECKS.0), began, 0, LOSS_MOST)) else { return };
    if text.contains("test of the backend") || !to.exists() {
        let when = crate::paths::local_time(crate::paths::unix_now());
        let _ = std::fs::write(to, format!("RDNative's check of {when}\r\n{}", text.trim_start_matches('\u{feff}')));
    }
}

fn checked(answer: Option<(i32, String)>, reason: impl FnOnce() -> Option<(i32, String)>) -> Checked {
    let Some((code, said)) = answer else {
        return Checked { verdict: Verdict::No, text: "rdnative-check.exe did not answer".to_owned(), word: "no-answer".to_owned() };
    };
    let verdict = match code {
        0 => Verdict::Used,
        3 => Verdict::Warned,
        _ => Verdict::No,
    };
    let plain = |c: char| c == '\n' || !c.is_control();
    let text: String = said.chars().filter(|c| plain(*c)).take(1_500).collect();
    let text = text.trim().to_owned();
    let word = reason().and_then(|(_, w)| w.lines().next().map(str::trim).filter(|w| is_name(w)).map(str::to_owned));
    let text = if text.is_empty() { format!("rdnative-check.exe ended with code {code:#x}") } else { text };
    Checked { verdict, text, word: word.unwrap_or_else(|| "?".to_owned()) }
}

/// The check under way, ended with what it started ([`stop`]).
static CHECKING: Mutex<Option<u32>> = Mutex::new(None);

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn end_tree(id: u32) {
    let _ = std::process::Command::new("taskkill").args(["/T", "/F", "/PID", &id.to_string()]).creation_flags(CREATE_NO_WINDOW).output();
}

/// The window closes: a check under way ends, and nothing of it stays beside `larp.exe`.
pub fn stop(bin: &Path) {
    if let Some(id) = CHECKING.lock().ok().and_then(|c| *c) {
        end_tree(id);
        put_away(bin);
    }
}

/// `cmd` with no window, for as long as `time` and no longer: its exit code and what it wrote.
fn run_for(mut cmd: std::process::Command, time: Duration) -> Option<(i32, String)> {
    use std::process::Stdio;
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW).spawn().ok()?;
    let mark = |id| {
        if let Ok(mut c) = CHECKING.lock() {
            *c = id;
        }
    };
    mark(Some(child.id()));
    let mut out = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        use std::io::Read;
        let mut said = Vec::new();
        let _ = out.by_ref().take(64 << 10).read_to_end(&mut said);
        let _ = tx.send(said);
    });
    let until = Instant::now() + time;
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                end_tree(child.id());
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    mark(None);
    let said = rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default();
    Some((code?, String::from_utf8_lossy(&said).into_owned()))
}

// ---- the choice ----

pub fn requested(s: &Settings) -> bool {
    OFFERED && s.on("rdnative") && s.on("rdnative_agreed")
}

/// Whether the next start uses it: offered, chosen, its caution accepted, and here.
pub fn on(s: &Settings, layer: Option<&Layer>) -> bool {
    requested(s) && layer.is_some_and(|l| installed(&l.bin).is_some())
}

/// The variables among the player's own that do not count beside it, as they were set.
pub fn overridden(s: &Settings) -> Vec<String> {
    let mut all: Vec<(String, &str)> = Vec::new();
    for (name, value) in extra_variables(s.get("extra")) {
        all.retain(|(n, _)| *n != name);
        all.push((name, value));
    }
    all.into_iter()
        .filter(|(name, value)| name == NEVER || NEEDS.iter().any(|(n, needed)| n == name && !needed.eq_ignore_ascii_case(value)))
        .map(|(name, value)| format!("{name}={value}"))
        .collect()
}

/// The game's environment with it: what it needs, over whatever was there, and no frame generation by Intel.
pub fn add_to(e: &mut Vec<(String, String)>) {
    e.retain(|(n, _)| n != NEVER && !NEEDS.iter().any(|(name, _)| name == n));
    e.extend(NEEDS.map(|(n, v)| (n.to_owned(), v.to_owned())));
}

/// The end of the last run with it, if the graphics card was lost in that run or the PC went down: when.
pub fn loss(s: &Settings, layer: &Layer) -> Option<i64> {
    let ran = s.get("rdnative_ran").parse::<i64>().ok().filter(|&t| t > 0)?;
    let lost = |c: &crate::services::Crash| c.when >= ran && (crate::services::is_gpu_crash(&c.what) || c.what == crate::services::FULL_CRASH);
    [crate::services::written_crash(layer), crate::services::full_crash(layer)].into_iter().flatten().find(lost).map(|c| c.when)
}

/// It is off until the player turns it on again, which takes a restart of the PC first ([`waits_for_restart`]).
pub fn take_loss(s: &mut Settings, when: i64) {
    s.set("rdnative", "off");
    s.set("rdnative_ran", "0");
    s.set("rdnative_lost", when.to_string());
}

/// Whether the PC still runs as it did when the card was lost.
pub fn waits_for_restart(s: &Settings) -> bool {
    let lost = lost(s);
    lost > 0 && crate::services::boot_time().is_some_and(|boot| boot <= lost)
}

pub fn lost(s: &Settings) -> i64 {
    s.get("rdnative_lost").parse().unwrap_or(0)
}

// ---- in the log ----

const SAID: &str = "launcher       RDNative (experimental driver): ";

/// The head of `play.log`: whether the run uses it (`on`), which one, and what its check said. None on a PC that never had it.
pub fn head_note(s: &Settings, layer: &Layer, on: bool) -> Option<String> {
    let Some(have) = installed(&layer.bin).filter(|_| on) else {
        // (Nobody asked the launcher for this one: a tester's own.)
        let own = layer.bin.join(DLLS[0]);
        if product(&own).as_deref() == Some(FOLDER) {
            let hash = larp_net::sha256_file(&own).unwrap_or_default();
            return Some(format!("{SAID}off, but a d3d12.dll of it that the launcher did not put there lies beside larp.exe, SHA-256 {hash}"));
        }
        return installed(&layer.bin).map(|have| format!("{SAID}off ({} is downloaded)", have.version));
    };
    let last = LAST.lock().ok().and_then(|l| l.clone()).filter(|(bin, _)| *bin == layer.bin).map(|(_, said)| said);
    let check = last.map_or_else(|| "not asked".to_owned(), |c| format!("{} ({})", c.word, c.text.lines().map(str::trim).collect::<Vec<_>>().join(" / ")));
    let mut note = format!("{SAID}on, {}, d3d12.dll SHA-256 {}, check: {check}", have.version, have.hash(DLLS[0]));
    for own in overridden(s) {
        note.push_str(&format!("\n{SAID}{own} of the player's variables is not used beside it"));
    }
    Some(note)
}

/// What [`head_note`] said of the run that `play.log` is of, up to its check.
pub fn said_in_log(layer: &Layer) -> Option<String> {
    use std::io::Read;
    let mut head = Vec::new();
    std::fs::File::open(layer.home.join("logs").join("play.log")).ok()?.take(64 << 10).read_to_end(&mut head).ok()?;
    let head = String::from_utf8_lossy(&head);
    let said = head.lines().find_map(|l| l.strip_prefix(SAID))?;
    Some(said.split(" (").next().unwrap_or(said).to_owned())
}

/// Before a run: none of its logs of an earlier session among the new one's; that of its check stays for a run with it (`on`).
pub fn drop_logs(logs: &Path, on: bool) {
    for (_, log) in [LOG, LOSS].into_iter().chain((!on).then_some(CHECKS)) {
        let _ = std::fs::remove_file(logs.join(log));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("larp-rdnative-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn layer(home: &Path) -> Layer {
        let bin = home.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(home.join("logs")).unwrap();
        Layer { exe: bin.join("larp.exe"), bin, replace: None, home: home.to_path_buf() }
    }

    /// A zip of stored files, as `(name, bytes, external attributes)`.
    fn zip(files: &[(&str, &[u8], u32)]) -> Vec<u8> {
        let (mut out, mut list) = (Vec::new(), Vec::new());
        for (name, data, attributes) in files {
            let mut both = Vec::new();
            // (Its date: 25 December 2026, noon.)
            for v in [20u16, 0, 0, 12 << 11, 46 << 9 | 12 << 5 | 25] {
                both.extend_from_slice(&v.to_le_bytes());
            }
            for v in [crate::support::crc32(data), data.len() as u32, data.len() as u32] {
                both.extend_from_slice(&v.to_le_bytes());
            }
            both.extend_from_slice(&(name.len() as u16).to_le_bytes());
            both.extend_from_slice(&[0; 2]);
            let at = out.len() as u32;
            out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
            out.extend_from_slice(&both);
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(data);
            list.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
            list.extend_from_slice(&20u16.to_le_bytes());
            list.extend_from_slice(&both);
            list.extend_from_slice(&[0; 6]);
            list.extend_from_slice(&attributes.to_le_bytes());
            list.extend_from_slice(&at.to_le_bytes());
            list.extend_from_slice(name.as_bytes());
        }
        let at = out.len() as u32;
        out.extend_from_slice(&list);
        out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        for _ in 0..2 {
            out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        }
        out.extend_from_slice(&(list.len() as u32).to_le_bytes());
        out.extend_from_slice(&at.to_le_bytes());
        out.extend_from_slice(&[0; 2]);
        out
    }

    /// A package installed in `bin` whose check is `program`, one of Windows' own: `cmd` ends with 0 at once, `where` with 2.
    pub(crate) fn installed_with(bin: &Path, program: &str) {
        let system = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from("C:\\Windows"), PathBuf::from).join("System32");
        let mut files = package("0.9.15");
        files.iter_mut().find(|(n, _)| n.ends_with("check.exe")).unwrap().1 = std::fs::read(system.join(program).with_extension("exe")).unwrap();
        install_from(&Fake::of("v0.9.15", packed(&files)), bin, &|_| {}).unwrap();
    }

    fn package(version: &str) -> Vec<(String, Vec<u8>)> {
        let mut files: Vec<(String, Vec<u8>)> = DLLS.iter().map(|d| ((*d).to_owned(), format!("made up RDNative {version} {d}").into_bytes())).collect();
        for (name, text) in [("version.txt", version), ("LICENCE.txt", "free to use"), ("rdnative-check.exe", "no program"), ("support.ini", "[settings]\r\nenabled=1\r\n"), ("vulkan_radeon.dll", "the driver")] {
            files.push((format!("RDNative/{name}"), text.as_bytes().to_vec()));
        }
        files
    }

    fn packed(files: &[(String, Vec<u8>)]) -> Vec<u8> {
        zip(&files.iter().map(|(n, d)| (n.as_str(), d.as_slice(), 0)).collect::<Vec<_>>())
    }

    /// A release that is only here: its tag, its zip and what its `.sha256` says.
    struct Fake {
        tag: Result<&'static str, Quiet>,
        zip: Vec<u8>,
        hash: Option<String>,
        digest: Option<String>,
    }

    impl Fake {
        fn of(tag: &'static str, zip: Vec<u8>) -> Fake {
            let file = std::env::temp_dir().join(format!("larp-rdnative-hash-{}-{:?}", std::process::id(), std::thread::current().id()));
            std::fs::write(&file, &zip).unwrap();
            let hash = larp_net::sha256_file(&file).unwrap().to_ascii_lowercase();
            let _ = std::fs::remove_file(&file);
            Fake { tag: Ok(tag), zip, digest: Some(hash.to_ascii_uppercase()), hash: Some(format!("{hash}  {ASSET}\n")) }
        }
    }

    impl Releases for Fake {
        fn latest(&self) -> Result<String> {
            Ok(self.tag.map(str::to_owned)?)
        }
        fn text(&self, url: &str) -> Result<String> {
            assert_eq!(url, format!("{PAGE}/releases/download/{}/RDNative.zip.sha256", self.tag.unwrap()));
            Ok(self.hash.clone().ok_or(Quiet::NotYet)?)
        }
        fn digest(&self, _: &str) -> Option<String> {
            self.digest.clone()
        }
        fn file(&self, url: &str, to: &Path, _: &dyn Fn(String)) -> Result<()> {
            assert_eq!(url, format!("{PAGE}/releases/download/{}/RDNative.zip", self.tag.unwrap()));
            Ok(std::fs::write(to, &self.zip)?)
        }
    }

    fn get(bin: &Path, version: &'static str) {
        let tag = Box::leak(format!("v{version}").into_boxed_str());
        install_from(&Fake::of(tag, packed(&package(version))), bin, &|_| {}).unwrap();
    }

    fn beside(bin: &Path) -> Vec<&'static str> {
        DLLS.into_iter().filter(|d| bin.join(d).exists()).collect()
    }

    #[test]
    fn it_is_off_until_it_is_chosen_and_its_caution_accepted() {
        let d = scratch("chosen");
        let l = layer(&d);
        get(&l.bin, "0.9.15");
        let mut s = Settings::default();
        assert!(!s.on("rdnative"), "off by default");
        s.set("rdnative", "on");
        assert!(!on(&s, Some(&l)), "not before its caution is accepted");
        s.set("rdnative_agreed", "on");
        assert!(on(&s, Some(&l)));
        std::fs::remove_dir_all(l.bin.join(FOLDER)).unwrap();
        assert!(!on(&s, Some(&l)), "not without its files");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_release_is_put_in_its_folder_with_no_dll_beside_the_game() {
        let d = scratch("install");
        let l = layer(&d);
        get(&l.bin, "0.9.15");
        let have = installed(&l.bin).unwrap();
        assert_eq!((have.version.as_str(), have.tag.as_str()), ("0.9.15", "v0.9.15"));
        assert!(have.whole(&l.bin) && beside(&l.bin).is_empty() && !l.bin.join(NEW).exists());
        assert!(licence(&l).unwrap().ends_with("LICENCE.txt"));
        // The same release again: nothing is fetched.
        let same = Fake { tag: Ok("v0.9.15"), zip: Vec::new(), hash: None, digest: None };
        assert!(install_from(&same, &l.bin, &|_| {}).unwrap()[0].contains("already the newest"));
        // A newer one takes its place, whole.
        get(&l.bin, "0.9.16");
        assert_eq!(installed(&l.bin).unwrap().version, "0.9.16");
        assert!(!l.bin.join(OLD).exists() && !l.bin.join("RDNative.before").exists());
        // A damaged one is fetched again though it is the newest.
        std::fs::write(l.bin.join(FOLDER).join(KEPT).join("dxgi.dll"), b"cut").unwrap();
        get(&l.bin, "0.9.16");
        assert!(installed(&l.bin).unwrap().whole(&l.bin));
        // A folder put there by hand is kept.
        std::fs::remove_file(l.bin.join(FOLDER).join(KEPT).join(RECORD)).unwrap();
        std::fs::write(l.bin.join(FOLDER).join("mine.txt"), b"mine").unwrap();
        get(&l.bin, "0.9.16");
        assert!(l.bin.join("RDNative.before").join("mine.txt").is_file());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn no_release_and_no_network_are_no_errors() {
        let d = scratch("quiet");
        for (tag, key) in [(Quiet::NotYet, "rdn_not_yet"), (Quiet::Offline, "rdn_offline")] {
            let e = install_from(&Fake { tag: Err(tag), zip: Vec::new(), hash: None, digest: None }, &d, &|_| {}).unwrap_err();
            assert_eq!(quiet(&format!("{e:#}")), Some(key));
        }
        // A release whose files are not up yet.
        let e = install_from(&Fake { tag: Ok("v1"), zip: Vec::new(), hash: None, digest: None }, &d, &|_| {}).unwrap_err();
        assert_eq!(quiet(&format!("{e:#}")), Some("rdn_not_yet"));
        assert_eq!(quiet("SHA-256 of x"), None);
        assert_eq!(tag_in(Some("https://github.com/SonicRaT/RDNative/releases/tag/v0.9.15")).as_deref(), Some("v0.9.15"));
        for none in [None, Some("https://github.com/SonicRaT/RDNative/releases"), Some("https://github.com/x/y/releases/tag/v1"), Some("https://github.com/SonicRaT/RDNative/releases/tag/../x")] {
            assert_eq!(tag_in(none), None, "{none:?}");
        }
        assert!(std::fs::read_dir(&d).unwrap().next().is_none(), "nothing is left");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_wrong_hash_or_a_strange_zip_installs_nothing_and_keeps_what_was_there() {
        let d = scratch("bad");
        let l = layer(&d);
        get(&l.bin, "0.9.15");
        let refused = |fake: Fake, why: &str| {
            let e = format!("{:#}", install_from(&fake, &l.bin, &|_| {}).unwrap_err());
            assert!(e.contains(why), "{e} / {why}");
            assert_eq!(installed(&l.bin).unwrap().version, "0.9.15");
            assert!(!l.bin.join(NEW).exists() && beside(&l.bin).is_empty());
        };
        let good = packed(&package("0.9.16"));
        refused(Fake { hash: Some("0".repeat(64)), ..Fake::of("v2", good.clone()) }, "SHA-256");
        refused(Fake { digest: Some("0".repeat(64)), ..Fake::of("v2", good.clone()) }, "GitHub's own");
        refused(Fake { hash: Some("not a hash".into()), ..Fake::of("v2", good.clone()) }, "no hash");
        refused(Fake { hash: Some(format!("{}  other.zip", "0".repeat(64))), ..Fake::of("v2", good.clone()) }, "no hash");
        refused(Fake::of("v2", good[..good.len() - 30].to_vec()), "whole zip");
        let with = |name: &str| {
            let mut files = package("0.9.16");
            files.push((name.to_owned(), b"x".to_vec()));
            Fake::of("v2", packed(&files))
        };
        for name in [
            "../evil.dll", "RDNative/../../evil.dll", "/evil.dll", "C:/evil.dll", "..\\evil.dll", "RDNative\\x.dll", "larp.exe", "xinput1_4.dll", "RDNative",
            "RDNative/LumeGX/installed.txt", "rdnative/x", "RDNative//x", "RDNative/a:b", "RDNative/x. ",
        ] {
            refused(with(name), "out of place");
        }
        refused(with("RDNative/VERSION.TXT"), "twice");
        assert!(!d.join("evil.dll").exists());
        let link = zip(&[("RDNative/link", b"C:/Windows", 0xA1FF_0000)]);
        refused(Fake::of("v2", link), "link");
        for (gone, why) in [("dxgi.dll", "dxgi.dll"), ("RDNative/version.txt", "version.txt"), ("RDNative/LICENCE.txt", "licence"), ("RDNative/rdnative-check.exe", "rdnative-check")] {
            let mut files = package("0.9.16");
            files.retain(|(n, _)| n != gone);
            refused(Fake::of("v2", packed(&files)), why);
        }
        let mut files = package("0.9.16");
        files[0].1 = b"ReShade".to_vec();
        refused(Fake::of("v2", packed(&files)), "not RDNative's");
        assert!(fits(&[("RDNative/big".into(), FILES_MOST + 1)]).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_dlls_are_beside_the_game_only_between_place_and_put_away() {
        let d = scratch("place");
        let l = layer(&d);
        assert_eq!(place(&l.bin), Err(Stop::Damaged), "not downloaded");
        get(&l.bin, "0.9.15");
        place(&l.bin).unwrap();
        assert_eq!(beside(&l.bin), DLLS);
        assert_eq!(in_the_way(&l.bin), None, "its own are not in its way");
        place(&l.bin).unwrap();
        assert!(put_away(&l.bin) && beside(&l.bin).is_empty() && !l.bin.join(MARK).exists());
        assert!(put_away(&l.bin), "nothing there is done too");
        assert!(installed(&l.bin).unwrap().whole(&l.bin));
        // Cut short while the files were put there: the mark was written first.
        place(&l.bin).unwrap();
        std::fs::remove_file(l.bin.join("d3d11.dll")).unwrap();
        std::fs::write(l.bin.join(part_of("d3d11.dll")), b"half").unwrap();
        release(&l.bin);
        assert!(put_away(&l.bin) && beside(&l.bin).is_empty() && !l.bin.join(part_of("d3d11.dll")).exists());
        // Its files are not as they came: nothing is put there.
        std::fs::write(l.bin.join(FOLDER).join(KEPT).join("dxgi.dll"), b"cut").unwrap();
        assert_eq!(place(&l.bin), Err(Stop::Damaged));
        assert!(beside(&l.bin).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Its test of the card is remembered by this file's size and write time: a run must not change them.
    #[test]
    fn its_folder_stays_as_it_was_unpacked_over_runs() {
        let d = scratch("times");
        let l = layer(&d);
        installed_with(&l.bin, "cmd");
        let all = || {
            let mut all: Vec<_> = std::fs::read_dir(l.bin.join(FOLDER)).unwrap().flatten().filter(|e| e.path().is_file()).map(|e| (e.file_name(), e.metadata().unwrap())).map(|(n, m)| (n, m.len(), m.modified().unwrap(), m.created().unwrap())).collect();
            all.sort();
            all
        };
        let before = all();
        let driver = before.iter().find(|f| f.0 == "vulkan_radeon.dll").unwrap();
        let noon = std::time::UNIX_EPOCH + Duration::from_secs(1_798_200_000);
        let off = driver.2.duration_since(noon).unwrap_or_else(|e| e.duration());
        assert!(off <= Duration::from_secs(14 * 3600), "the time the zip gives it, in this PC's zone: {off:?}");
        for _ in 0..2 {
            check(&l, Ask::Start).unwrap();
            place(&l.bin).unwrap();
            release(&l.bin);
            assert!(put_away(&l.bin));
        }
        // Looking for a new version when there is none does not unpack it again either.
        let same = Fake { tag: Ok("v0.9.15"), zip: Vec::new(), hash: None, digest: None };
        install_from(&same, &l.bin, &|_| {}).unwrap();
        assert_eq!(all(), before);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_older_version_is_not_taken_and_says_so_calmly() {
        for (version, good) in [("0.9.4", false), ("0.9.10", false), ("0.9", false), ("0.8.99", false), ("x", false), ("0.9.11", true), ("0.9.12", true), ("0.9.100", true), ("0.10", true), ("1.0", true), ("0.9.11-beta2", true)] {
            assert_eq!(recent(version), good, "{version}");
        }
        let have = |version: &str| Installed { version: version.to_owned(), tag: String::new(), dlls: Vec::new() };
        for (tag, version, want) in [("v0.9.12", "0.9.11", Some("0.9.12")), ("v0.9.11", "0.9.4", Some("0.9.11")), ("v0.10.0", "0.9.11", Some("0.10.0")), ("v0.9.11", "0.9.11", None), ("v0.9.4", "0.9.11", None), ("", "0.9.11", None)] {
            assert_eq!(newer(tag, &have(version)), want, "{tag} {version}");
        }
        let d = scratch("old");
        let l = layer(&d);
        let e = install_from(&Fake::of("v0.9.4", packed(&package("0.9.4"))), &l.bin, &|_| {}).unwrap_err();
        assert_eq!(quiet(&format!("{e:#}")), Some("rdn_old"));
        assert!(!l.bin.join(FOLDER).exists() && !l.bin.join(NEW).exists());
        // One that is here already (another launcher's) is not used.
        get(&l.bin, "0.9.15");
        let record = l.bin.join(FOLDER).join(KEPT).join(RECORD);
        std::fs::write(&record, std::fs::read_to_string(&record).unwrap().replace("version 0.9.15", "version 0.9.4")).unwrap();
        assert_eq!(place(&l.bin), Err(Stop::Old));
        assert_eq!(Stop::Old.words(), ("rdn_old", LEAST.to_owned()));
        assert!(beside(&l.bin).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn another_programs_file_is_never_touched() {
        let d = scratch("other");
        let l = layer(&d);
        get(&l.bin, "0.9.15");
        for theirs in [&b"ReShade"[..], b"made up RDNative put there by hand"] {
            std::fs::write(l.bin.join("dxgi.dll"), theirs).unwrap();
            assert_eq!(place(&l.bin), Err(Stop::Other("dxgi.dll".into())));
            assert!(put_away(&l.bin));
            assert_eq!(std::fs::read(l.bin.join("dxgi.dll")).unwrap(), theirs);
            assert_eq!(beside(&l.bin), ["dxgi.dll"]);
        }
        std::fs::remove_file(l.bin.join("dxgi.dll")).unwrap();
        // One that came in the place of ours while the game ran stays; ours go.
        place(&l.bin).unwrap();
        std::fs::write(l.bin.join("dxgi.dll"), b"ReShade").unwrap();
        assert!(put_away(&l.bin));
        assert_eq!(beside(&l.bin), ["dxgi.dll"]);
        remove(&l, None, None).unwrap();
        assert_eq!(beside(&l.bin), ["dxgi.dll"]);
        assert!(!l.bin.join(FOLDER).exists());
        std::fs::remove_file(l.bin.join("dxgi.dll")).unwrap();
        // What keeps it from being used, though it takes none of its names.
        get(&l.bin, "0.9.15");
        std::fs::write(l.bin.join(LOADER), b"ViceHook").unwrap();
        assert_eq!(place(&l.bin), Err(Stop::Loader(LOADER)));
        std::fs::remove_file(l.bin.join(LOADER)).unwrap();
        std::fs::write(l.bin.join("OptiScaler.ini"), b"").unwrap();
        assert_eq!(place(&l.bin), Err(Stop::Other("OptiScaler".into())));
        assert!(beside(&l.bin).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_file_that_came_meanwhile_is_not_replaced() {
        let d = scratch("move");
        let (from, to) = (d.join("part"), d.join("dxgi.dll"));
        std::fs::write(&from, b"ours").unwrap();
        std::fs::write(&to, b"ReShade").unwrap();
        assert!(move_new(&from, &to).is_err());
        assert_eq!((std::fs::read(&from).unwrap(), std::fs::read(&to).unwrap()), (b"ours".to_vec(), b"ReShade".to_vec()));
        std::fs::remove_file(&to).unwrap();
        move_new(&from, &to).unwrap();
        assert!(!from.exists() && std::fs::read(&to).unwrap() == b"ours");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_dll_in_use_stays_known_and_goes_later() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = scratch("inuse");
        let l = layer(&d);
        get(&l.bin, "0.9.15");
        place(&l.bin).unwrap();
        release(&l.bin);
        // As Windows holds a loaded DLL: it can be read, not taken away.
        let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(l.bin.join("d3d12.dll")).unwrap();
        assert!(!put_away(&l.bin) && l.bin.join(MARK).exists());
        assert!(remove(&l, None, None).is_err() && installed(&l.bin).is_some());
        drop(held);
        // Another window is at it.
        let lock = std::fs::File::create(l.bin.join(LOCK)).unwrap();
        lock.try_lock().unwrap();
        assert!(!put_away(&l.bin) && beside(&l.bin) == DLLS);
        drop(lock);
        let data = d.join("local");
        std::fs::create_dir_all(&data).unwrap();
        let shared = d.join("shared");
        std::fs::create_dir_all(shared.join("cache").join("a")).unwrap();
        std::fs::write(shared.join("theirs.txt"), b"x").unwrap();
        for log in [LOG.1, LOSS.1, CHECKS.1, "play.log"] {
            std::fs::write(d.join("logs").join(log), b"x").unwrap();
        }
        remove(&l, Some(&data), Some(&shared)).unwrap();
        assert!(beside(&l.bin).is_empty() && !l.bin.join(FOLDER).exists() && !data.exists());
        assert!(!shared.join("cache").exists() && shared.join("theirs.txt").exists(), "its cache there and nothing else");
        assert_eq!(std::fs::read_dir(d.join("logs")).unwrap().count(), 4, "its logs may be to be shared yet");
        drop_logs(&d.join("logs"), false);
        assert_eq!(std::fs::read_dir(d.join("logs")).unwrap().count(), 1, "its logs go, the game's stay");
        std::fs::remove_file(shared.join("theirs.txt")).unwrap();
        remove(&l, Some(&data), Some(&shared)).unwrap();
        assert!(!shared.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn after_a_run_its_logs_go_with_the_others_and_its_dlls_away() {
        let d = scratch("after");
        let l = layer(&d);
        get(&l.bin, "0.9.15");
        let data = d.join("local");
        std::fs::create_dir_all(&data).unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(3600);
        for file in [LOG.0, LOSS.0] {
            std::fs::write(data.join(file), b"of an earlier session\n").unwrap();
            std::fs::File::options().write(true).open(data.join(file)).unwrap().set_modified(old).unwrap();
        }
        // (Nothing is done while the game runs, should it run beside this test.)
        if crate::paths::game_running() {
            return;
        }
        let kept = |log: &str| std::fs::read_to_string(d.join("logs").join(log)).ok();
        let begin = || {
            place(&l.bin).unwrap();
            release(&l.bin);
            // (`place` looks in this PC's own folder.)
            let mark = std::fs::read_to_string(l.bin.join(MARK)).unwrap();
            let mark: String = mark.lines().filter(|line| !line.starts_with(LOSS.0)).map(|line| format!("{line}\r\n")).collect();
            let before = std::fs::metadata(data.join(LOSS.0)).unwrap().len();
            std::fs::write(l.bin.join(MARK), format!("{mark}{} {before}\r\n", LOSS.0)).unwrap();
        };
        after_run(&l, Some(&data));
        assert_eq!((kept(LOG.1), kept(LOSS.1)), (None, None), "no run with it");
        begin();
        after_run(&l, Some(&data));
        assert_eq!((kept(LOG.1), kept(LOSS.1)), (None, None), "nothing of this run");
        assert!(beside(&l.bin).is_empty());
        begin();
        std::fs::write(data.join(LOG.0), b"of this one").unwrap();
        std::fs::write(data.join(LOSS.0), b"of an earlier session\ndevice lost at x\n").unwrap();
        for private in ["state.ini", "other.log"] {
            std::fs::write(data.join(private), br"exe=C:\Users\somebody\LumeGX\bin\larp.exe").unwrap();
        }
        after_run(&l, Some(&data));
        assert_eq!(kept(LOG.1).as_deref(), Some("of this one"));
        assert_eq!(kept(LOSS.1).as_deref(), Some("device lost at x\n"), "what this run added to it");
        let mut logs: Vec<_> = std::fs::read_dir(d.join("logs")).unwrap().flatten().map(|e| e.file_name()).collect();
        logs.sort();
        assert_eq!(logs, [LOSS.1, LOG.1], "those two and nothing else of its folder: its state holds paths");
        // A long one: its end.
        begin();
        std::fs::write(data.join(LOSS.0), "x".repeat(200 << 10)).unwrap();
        after_run(&l, Some(&data));
        assert_eq!(kept(LOSS.1).unwrap().len() as u64, LOSS_MOST);
        drop_logs(&d.join("logs"), true);
        assert_eq!((kept(LOG.1), kept(LOSS.1)), (None, None));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_log_of_the_check_that_tried_the_card_stays() {
        let d = scratch("checklog");
        let l = layer(&d);
        let data = d.join("local");
        std::fs::create_dir_all(&data).unwrap();
        let kept = || std::fs::read_to_string(d.join("logs").join(CHECKS.1)).unwrap_or_default();
        let checked = |text: &str| {
            std::fs::write(data.join(CHECKS.0), format!("\u{feff}{text}")).unwrap();
            keep_check(&l, Some(&data), std::time::SystemTime::now());
        };
        keep_check(&l, Some(&data), std::time::SystemTime::now());
        assert_eq!(kept(), "", "no log");
        checked("test of the backend: passed\nused");
        checked("used");
        assert!(kept().starts_with("RDNative's check of ") && kept().ends_with("\r\ntest of the backend: passed\nused"), "{}", kept());
        checked("test of the backend: failed, code 10");
        assert!(kept().contains("failed, code 10"));
        // An old file is not this check's.
        keep_check(&l, Some(&data), std::time::SystemTime::now() + Duration::from_secs(60));
        drop_logs(&d.join("logs"), true);
        assert!(!kept().is_empty(), "a run with it");
        drop_logs(&d.join("logs"), false);
        keep_check(&l, Some(&data), std::time::SystemTime::now() + Duration::from_secs(60));
        assert_eq!(kept(), "");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn its_folders_are_whole_paths_or_none() {
        for none in [None, Some(""), Some("Local"), Some(r"\Local"), Some("C:Local")] {
            assert_eq!(folder_in(none.map(Into::into)), None, "{none:?}");
        }
        assert_eq!(folder_in(Some(r"C:\Local".into())), Some(PathBuf::from(r"C:\Local\RDNative")));
    }

    #[test]
    fn github_s_own_hash_is_read_from_its_list() {
        let of = |name: &str, digest: &str| serde_json::json!({"assets": [{"name": "other", "digest": "sha256:1"}, {"name": name, "digest": digest}]}).to_string();
        let hash = "ab".repeat(32);
        assert_eq!(digest_in(&of(ASSET, &format!("sha256:{hash}"))), Some(hash.to_ascii_uppercase()));
        for none in [of("x.zip", &format!("sha256:{hash}")), of(ASSET, "sha256:ab"), of(ASSET, &hash), "{}".to_owned(), "no list".to_owned()] {
            assert_eq!(digest_in(&none), None, "{none}");
        }
    }

    /// The real release: fetched, checked, unpacked, removed. Nothing of it is run.
    #[test]
    #[ignore = "asks GitHub for the real release"]
    fn the_real_release_is_taken_and_removed() {
        let d = scratch("real");
        let l = layer(&d);
        let tag = latest().unwrap();
        println!("latest: {tag}, GitHub's own hash: {:?}", GitHub.digest(&tag));
        for line in install(&l.bin, &|p| println!("  {p}")).unwrap() {
            println!("{line}");
        }
        let have = installed(&l.bin).unwrap();
        println!("{have:?}");
        assert!(have.whole(&l.bin) && recent(&have.version) && newer(&tag, &have).is_none());
        assert!(beside(&l.bin).is_empty() && licence(&l).is_some());
        assert!(l.bin.join(FOLDER).join("PERMISSION-LUMEGX.txt").is_file());
        println!("again: {:?}", install(&l.bin, &|_| {}).unwrap());
        place(&l.bin).unwrap();
        assert_eq!(beside(&l.bin), DLLS);
        assert!(put_away(&l.bin) && beside(&l.bin).is_empty());
        remove(&l, None, None).unwrap();
        assert!(std::fs::read_dir(&l.bin).unwrap().next().is_none(), "nothing is left in bin");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn its_checks_exit_code_decides_and_its_words_are_only_shown() {
        let of = |code: i32, said: &str| checked(Some((code, said.to_owned())), || Some((0, "used\r\n".to_owned())));
        assert_eq!(of(0, "off: whatever it says\r\n"), Checked { verdict: Verdict::Used, text: "off: whatever it says".into(), word: "used".into() });
        assert_eq!(of(3, "on: x\nWARNING y").verdict, Verdict::Warned);
        for code in [1, 2, 4, -1] {
            assert_eq!(of(code, "on: x").verdict, Verdict::No, "{code}");
        }
        assert_eq!(of(1, " \u{1b}\r\n").text, "rdnative-check.exe ended with code 0x1");
        assert_eq!(checked(Some((0, "x".into())), || None).word, "?");
        // Closed twice in its first minute: a plain sentence in place of its own.
        let failed = checked(Some((1, "off: x".into())), || Some((1, "failed-starts\r\n".into())));
        assert_eq!((failed.verdict, failed.words().0), (Verdict::No, "rdn_failed_starts"));
        assert_eq!(of(1, "off: x").words(), ("m_rdn_no", "off: x".to_owned()));
        let none = checked(None, || panic!("not asked again"));
        assert_eq!((none.verdict, none.word.as_str()), (Verdict::No, "no-answer"));
    }

    #[test]
    fn its_check_runs_with_its_dlls_in_place() {
        let d = scratch("check");
        let l = layer(&d);
        installed_with(&l.bin, "cmd");
        assert_eq!(check(&l, Ask::OnAnew).unwrap().verdict, Verdict::Used);
        assert_eq!(beside(&l.bin), DLLS, "the start goes on from them");
        assert!(put_away(&l.bin));
        std::fs::remove_dir_all(l.bin.join(FOLDER)).unwrap();
        installed_with(&l.bin, "where");
        assert_eq!(check(&l, Ask::On).unwrap().verdict, Verdict::No);
        assert!(put_away(&l.bin) && beside(&l.bin).is_empty());
        std::fs::write(l.bin.join("d3d12.dll"), b"ReShade").unwrap();
        assert_eq!(check(&l, Ask::Start), Err(Stop::Other("d3d12.dll".into())));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_check_that_hangs_is_ended() {
        let cmd = |line: &str| {
            let mut c = std::process::Command::new("cmd");
            c.args(["/d", "/c", line]);
            c
        };
        assert_eq!(run_for(cmd("echo on: x& exit 3"), Duration::from_secs(20)), Some((3, "on: x\r\n".to_owned())));
        let start = Instant::now();
        assert_eq!(run_for(cmd("ping -n 60 127.0.0.1"), Duration::from_millis(300)), None);
        assert!(start.elapsed() < Duration::from_secs(20), "{:?}", start.elapsed());
        assert_eq!(run_for(std::process::Command::new("no such program"), Duration::from_secs(1)), None);
    }

    #[test]
    fn only_rx_5000_cards_are_offered_it() {
        for (card, want) in [
            ("AMD Radeon RX 5700 XT", Some(Tier::Tried)), ("AMD Radeon RX 5700", Some(Tier::Tried)), ("AMD Radeon RX 5700 XT 50th Anniversary", Some(Tier::Tried)),
            ("AMD Radeon RX 5700M", Some(Tier::Untested)), ("AMD Radeon RX 5600 XT", Some(Tier::Untested)), ("AMD Radeon RX 5500 XT", Some(Tier::Untested)),
            ("Radeon RX 580 Series", None), ("AMD Radeon RX 6700 XT", None), ("AMD Radeon RX 9070 XT", None), ("AMD Radeon AI PRO R9700", None),
            ("NVIDIA GeForce RTX 5070", None), ("NVIDIA RTX 5000 Ada Generation", None), ("AMD Radeon VII", None), ("?", None),
        ] {
            assert_eq!(tier(card), want, "{card}");
        }
    }

    #[test]
    fn what_it_needs_stands_over_the_players_variables_and_that_is_said() {
        let mut s = Settings::default();
        assert!(overridden(&s).is_empty());
        s.set("extra", "LARP_BARYCENTRICS=1; LARP_MESH_RECORDS=1; larp_xess_fg=2; LARP_X=1; LARP_OWN_DLLS=0; LARP_OWN_DLLS=TRUST");
        assert_eq!(overridden(&s), ["LARP_BARYCENTRICS=1", "LARP_XESS_FG=2"]);
        let mut e = vec![("LARP_BARYCENTRICS".to_owned(), "1".to_owned()), ("LARP_XESS_FG".to_owned(), "2".to_owned()), ("LARP_X".to_owned(), "1".to_owned())];
        add_to(&mut e);
        let of = |k: &str| e.iter().filter(|(n, _)| n == k).map(|(_, v)| v.as_str()).collect::<Vec<_>>();
        assert_eq!((of("LARP_BARYCENTRICS"), of("LARP_MESH_RECORDS"), of("LARP_OWN_DLLS")), (vec!["0"], vec!["1"], vec!["trust"]));
        assert!(of(NEVER).is_empty() && of("LARP_X") == ["1"]);
    }

    #[test]
    fn the_log_says_whether_it_was_used() {
        let d = scratch("log");
        let l = layer(&d);
        let mut s = Settings::default();
        assert_eq!(head_note(&s, &l, false), None, "a PC that never had it");
        get(&l.bin, "0.9.15");
        s.set("extra", "LARP_BARYCENTRICS=1");
        let hash = installed(&l.bin).unwrap().hash("d3d12.dll").to_owned();
        let log = |note: &str| {
            std::fs::write(d.join("logs").join("play.log"), format!("launcher plan: x\n{note}\nrun: started\n")).unwrap();
            said_in_log(&l).unwrap()
        };
        let off = head_note(&s, &l, false).unwrap();
        assert!(off.ends_with("off (0.9.15 is downloaded)"), "{off}");
        assert_eq!(log(&off), "off");
        let used = Checked { verdict: Verdict::Used, text: "on: RDNative 0.9.15,\nGPU x (y)".into(), word: "used".into() };
        let on = loop {
            // (Another test's check may come between the two.)
            *LAST.lock().unwrap() = Some((l.bin.clone(), used.clone()));
            let note = head_note(&s, &l, true).unwrap();
            if !note.contains("not asked") {
                break note;
            }
        };
        assert!(on.contains(&hash) && on.contains("check: used (on: RDNative 0.9.15, / GPU x (y))") && on.contains("LARP_BARYCENTRICS=1 of the player's"), "{on}");
        assert_eq!(log(&on), format!("on, 0.9.15, d3d12.dll SHA-256 {hash}, check: used"));
        // One put there by hand is told of, whatever is chosen.
        std::fs::write(l.bin.join("d3d12.dll"), b"made up RDNative by hand").unwrap();
        assert!(head_note(&s, &l, false).unwrap().contains("did not put there"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_lost_card_turns_it_off_until_the_pc_was_restarted() {
        let d = scratch("loss");
        let l = layer(&d);
        let title = d.join("data").join("7952987A");
        std::fs::create_dir_all(&title).unwrap();
        let now = crate::paths::unix_now();
        let mut s = Settings::default();
        let crash = |when: i64, what: &str| std::fs::write(title.join("crashes.log"), format!("unix time {when}, process 1\nlarp: {what}\n")).unwrap();
        crash(now, "host GPU failure: device removed");
        assert_eq!(loss(&s, &l), None, "it was not used");
        s.set("rdnative_ran", (now - 60).to_string());
        assert_eq!(loss(&s, &l), Some(now));
        crash(now, "unhandled exception 0xc0000005");
        assert_eq!(loss(&s, &l), None, "another crash");
        crash(now - 100, "host GPU failure: device removed");
        assert_eq!(loss(&s, &l), None, "of a run before");
        s.set("rdnative", "on");
        take_loss(&mut s, now);
        assert!(!s.on("rdnative") && waits_for_restart(&s) && loss(&s, &l).is_none());
        take_loss(&mut s, 1_000);
        assert!(!waits_for_restart(&s), "the PC was started since");
        s.set("rdnative_lost", "0");
        assert!(!waits_for_restart(&s));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_dll_of_windows_names_its_product() {
        let system = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from("C:\\Windows"), PathBuf::from).join("System32");
        assert!(crate::paths::product_name(&system.join("kernel32.dll")).unwrap().contains("Windows"));
        assert_eq!(crate::paths::product_name(&system.join("no such.dll")), None);
    }
}
