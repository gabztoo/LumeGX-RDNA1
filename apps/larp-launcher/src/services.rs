//! The launcher's other services: the last crash, the logs' zip, the
//! saves of a LumeGX folder beside this one, the shader cache, NVIDIA's shader heap.

use std::path::{Path, PathBuf};

use crate::paths::{Layer, Root};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The file of its own that the game stopped itself for want of, as far as the record tells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unopened {
    /// This one: the stop is about it alone, or Windows did not open it and the game opened none after it.
    This(String),
    /// Not known. This one was opened last, so it is the first to look at.
    Perhaps(String),
    Unknown,
}

/// The newest crash `crashes.log` holds (`unix time <n>, process <pid>` and the next line), if
/// it is under three days old.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crash {
    pub when: i64,
    pub what: String,
    /// The files of the game that were found damaged in that run, as the record names them: the one met last first.
    pub files: Vec<String>,
    /// The game stopped itself for want of a file of its own.
    pub unopened: Option<Unopened>,
    /// The most memory Windows could give (RAM and page file, MB), where it refused some shortly before
    /// the end (`larp_core::refused`).
    pub memory: Option<u64>,
    /// Earlier runs crashed at other places with the same damage to a number: the PC's memory may be faulty.
    pub ram: bool,
    /// A file of another program (a mod, an overlay) that it crashed in, as the record names it.
    pub foreign: Option<String>,
    /// What the next start does otherwise after a lost card, the first word of it in the record
    /// (`larp_gpu::losslearned`): `copies`, `restart`, `windows` or `light`.
    pub next: Option<String>,
}

pub fn last_crash(layer: Option<&Layer>) -> Option<Crash> {
    let best = written_crash(layer?);
    // A full crash (the PC went down) leaves no line in `crashes.log`: the newer of the two.
    // A crash the game wrote in that same session keeps its own error line: `play.log` is
    // written a moment after `crashes.log`, which alone would make the full crash the newer.
    let best = match (best, full_crash(layer?)) {
        (Some(c), Some(f)) => Some(if f.when > c.when + 120 { f } else { c }),
        (c, f) => c.or(f),
    }?;
    (crate::paths::unix_now() - best.when <= 3 * 24 * 3600).then_some(best)
}

/// The newest crash the games' `crashes.log` hold, however old.
pub fn written_crash(layer: &Layer) -> Option<Crash> {
    let titles = std::fs::read_dir(layer.home.join("data")).ok()?.flatten();
    // (A byte that is no text, of a record cut short, must not hide the others.)
    let newest = titles.filter_map(|title| newest_in(&String::from_utf8_lossy(&std::fs::read(title.path().join("crashes.log")).ok()?)));
    // (of two at the same second, the first)
    newest.reduce(|best, c| if c.when > best.when { c } else { best })
}

/// When the game last stopped itself for want of a file of its own, if its newest crash was that; else 0.
pub fn stopped_for_a_file(layer: Option<&Layer>) -> i64 {
    layer.and_then(written_crash).filter(|c| c.unopened.is_some()).map_or(0, |c| c.when)
}

/// What a full crash says in place of the error line.
pub const FULL_CRASH: &str = "Windows went down without shutting down after the game's last log line (no error was written).";

/// The game's last session, if Windows went down without shutting down after it: the PC booted
/// since `play.log` was last written, and its last clean shutdown came before that write. Windows
/// writes `ShutdownTime` only on a clean shutdown, so a crash, a hang ended by the power button or
/// a power cut leave it older. Its time is `play.log`'s. Not when the log shows the game had
/// already closed ([`ended`]): a power cut hours after the player quit is not the game's.
pub fn full_crash(layer: &Layer) -> Option<Crash> {
    let log = crate::support::play_log_time(layer)?;
    if !went_down_after(log, boot_time()?, last_clean_shutdown()?) {
        return None;
    }
    let tail = log_tail(&layer.home.join("logs").join("play.log"), larp_core::runlog::SESSION_TAIL as u64)?;
    (!ended(&tail)).then(|| Crash { when: log, what: FULL_CRASH.to_owned(), files: Vec::new(), unopened: None, memory: None, ram: false, foreign: None, next: None })
}

/// Whether the end of a `play.log` shows the game closing by itself: the line larp writes when
/// the title is told to end (`title: ending (...)`, or the run's end mark, after the window is closed or the game is
/// quit), Windows ending the session it runs in, or a failure of its own that ended it (`larp: ...`, which `crashes.log` has too).
/// A log that just stops has neither.
/// `long` is as much of the end as [`larp_core::runlog::session_ended`] needs; the rest is looked for in its last 32 KB.
fn ended(long: &str) -> bool {
    let from = (long.len().saturating_sub(32 << 10)..=long.len()).find(|&at| long.is_char_boundary(at)).unwrap_or(0);
    let tail = &long[from..];
    tail.contains("title: ending (") || larp_core::runlog::session_ended(long) || tail.lines().any(larp_core::runlog::is_end) || tail.lines().rev().take(3).any(|l| l.starts_with("larp: "))
}

/// The last `most` bytes of the file at `path`, as text (bytes that are not UTF-8 replaced).
pub fn log_tail(path: &Path, most: u64) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(most))).ok()?;
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn went_down_after(log: i64, boot: i64, shutdown: i64) -> bool {
    // A minute's slack each way: the boot time comes from a tick count, and a log written in
    // the last moments of a clean shutdown is no crash.
    boot > log + 60 && shutdown + 60 < log
}

/// When Windows last started, in unix seconds.
pub fn boot_time() -> Option<i64> {
    // SAFETY: no arguments.
    let up = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() } / 1000;
    Some(crate::paths::unix_now() - up as i64)
}

/// When Windows last shut down cleanly, in unix seconds (`ShutdownTime`, a FILETIME).
fn last_clean_shutdown() -> Option<i64> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_BINARY, RegGetValueW};
    let key: Vec<u16> = "SYSTEM\\CurrentControlSet\\Control\\Windows\0".encode_utf16().collect();
    let name: Vec<u16> = "ShutdownTime\0".encode_utf16().collect();
    let mut ft = [0u8; 8];
    let mut size = 8u32;
    // SAFETY: wide NUL-ended names; a buffer of `size` bytes.
    let r = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), name.as_ptr(), RRF_RT_REG_BINARY, std::ptr::null_mut(), ft.as_mut_ptr().cast(), &mut size)
    };
    if r != 0 || size != 8 {
        return None;
    }
    // FILETIME: 100 ns steps since 1601.
    Some((u64::from_le_bytes(ft) / 10_000_000) as i64 - 11_644_473_600)
}

/// Whether a process that ended with `code` ended by an exception (an error of Windows' own,
/// 0xCxxxxxxx, or a breakpoint): not one that was killed, nor one that ended itself for a lost
/// card.
fn by_exception(code: Option<i32>) -> bool {
    code.is_some_and(|c| (c as u32 >> 28 == 0xC || c as u32 == 0x8000_0003) && !FROM_OUTSIDE.contains(&(c as u32)))
}
/// Ends that are no crash, though their codes are of that kind: the game closed from outside
/// (`STATUS_CONTROL_C_EXIT`), and Windows shutting down or signing out (`STATUS_DLL_INIT_FAILED_LOGOFF`).
const FROM_OUTSIDE: [u32; 2] = [0xC000_013A, 0xC000_026B];

/// The code of a program whose window no longer answered and that was ended for it: "Application hang",
/// `STATUS_APPLICATION_HANG` in Microsoft's list of exceptions ("Specific Exceptions", Windows debugger).
const HANG: u32 = 0xCFFF_FFFF;
/// What is written of such an end; it begins as Windows' own words do ([`larp_core::runlog::said_by_windows`]).
const FROZE: &str = "larp: ended by Windows: the game froze, its window no longer answered (0xcfffffff, application hang)";

/// Whether a crash's line tells of a game that froze and was closed by Windows. The second is how the
/// launchers up to 1.0.14 wrote it.
pub fn is_freeze(what: &str) -> bool {
    [FROZE, "larp: ended by exception 0xcfffffff"].iter().any(|said| what.starts_with(said))
}

/// The game's process `id` ended by an exception with no record in `crashes.log`: what Windows wrote
/// of it in its event log is kept there and in `play.log`. Such an end (`__fastfail`, an abort in a
/// driver's or a mod's module, a stack with no room left) never reaches the game's own handlers.
/// Windows may write it a moment after the end: a few seconds are given, on the thread that waited
/// for the game.
pub fn record_from_windows(logs: &Path, title: Option<&str>, id: u32, code: Option<i32>) {
    use std::os::windows::process::CommandExt;
    if !by_exception(code) || larp_core::runlog::recorded(logs) {
        return;
    }
    let froze = code.is_some_and(|c| c as u32 == HANG);
    // (An event of a program that froze is of another kind and names no place in it.)
    let words = if froze { Some(FROZE.to_owned()) } else { None };
    let words = words.or_else(|| (0..5).find_map(|n| {
        std::thread::sleep(std::time::Duration::from_secs(u64::from(n > 0) * 2));
        let query = "*[System[Provider[@Name='Application Error'] and (EventID=1000) and TimeCreated[timediff(@SystemTime) <= 600000]]]";
        let out = std::process::Command::new("wevtutil")
            .args(["qe", "Application", &format!("/q:{query}"), "/rd:true", "/c:8", "/f:xml"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()?;
        windows_words(&String::from_utf8_lossy(&out.stdout), id)
    }));
    let words = words.unwrap_or_else(|| format!("larp: ended by exception {:#010x}; Windows wrote nothing of it", code.unwrap_or(0) as u32));
    larp_core::runlog::said_by_windows(logs, &words);
    let Some(file) = title.and_then(|t| Some(logs.parent()?.join("data").join(t).join("crashes.log"))) else { return };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
        use std::io::Write;
        let _ = f.write_all(format!("unix time {}, process {id}, from Windows' event log\n{words}\n\n", crate::paths::unix_now()).as_bytes());
    }
}

/// What the events `xml` ("Application Error", 1000) say of process `id`'s end. The values of such
/// an event are, in every language: the program, its version and time stamp, the module, its version
/// and time stamp, the exception, the place in the module, the process.
fn windows_words(xml: &str, id: u32) -> Option<String> {
    let hex = |s: &str| u64::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok();
    xml.split("<EventData>").skip(1).find_map(|event| {
        let event = event.split("</EventData>").next()?;
        let values: Vec<&str> = event.split("<Data").skip(1).filter_map(|d| d.split_once('>')?.1.split('<').next()).collect();
        let &[program, _, _, module, _, _, code, at, process, ..] = values.as_slice() else { return None };
        (program.eq_ignore_ascii_case("larp.exe") && hex(process) == Some(u64::from(id)))
            .then(|| Some(format!("larp: ended by Windows: exception {:#010x} at {module}+{:#x}", hex(code)?, hex(at)?)))?
    })
}

/// How `crash::log_crashes_to` begins the record of a panic of the layer's own code.
const PANIC: &str = "larp: panic on thread ";

/// What the record at `at` (its `unix time` line) says ended the run. A panic has its place on that
/// line and its message on the next. One that nothing catches ends the run as an exception, which is
/// recorded behind it by its number alone: the panic of the same process says why.
/// (For the launcher's own window: a message may name a player's folder, so it goes only with `crashes.log`, where `zip-logs`
/// takes the Windows user's name out.)
fn what_ended(lines: &[&str], at: usize) -> String {
    let said = |at: usize| lines.get(at + 1).map_or("", |l| l.trim());
    let process = |at: usize| lines[at].strip_prefix("unix time ")?.split_once(", process ")?.1.split([',', ' ']).next();
    let panicked = if said(at).ends_with("(C++ rust_panic thrown)") {
        let before = (0..at).rev().find(|&i| lines[i].starts_with("unix time "));
        before.filter(|&i| said(i).starts_with(PANIC) && process(i) == process(at))
    } else {
        None
    };
    let at = panicked.unwrap_or(at);
    let what = said(at);
    match lines.get(at + 2).map(|l| l.trim()) {
        Some(message) if what.starts_with(PANIC) && what.ends_with(':') && !message.is_empty() => format!("{what} {message}"),
        _ => what.to_owned(),
    }
}

fn newest_in(text: &str) -> Option<Crash> {
    let lines: Vec<&str> = text.lines().collect();
    for i in (0..lines.len()).rev() {
        if let Some(rest) = lines[i].strip_prefix("unix time ")
            && let Some((n, _)) = rest.split_once(',')
            && let Ok(when) = n.trim().parse::<i64>()
        {
            // (`larp_loader`'s words for it, up to the place in the file.)
            let said = |start: &str| lines[i + 1..].iter().find_map(|l| l.strip_prefix(start));
            let mut files: Vec<String> = Vec::new();
            for file in lines[i + 1..].iter().filter_map(|l| l.strip_prefix("  damaged game file: ")) {
                let name = file.rsplit_once(" (at ").map_or(file, |(name, _)| name);
                if !files.iter().any(|f| f == name) {
                    files.push(name.to_owned());
                }
            }
            let unopened = said("  game file missing, damaged or not opened: ").map(|l| {
                use larp_core::lastfile::{NONE_SINCE, OPENED_LINE, REFUSED_LINE};
                let file = l.split(" (").next().unwrap_or(l);
                if file != "*.rpf" {
                    return Unopened::This(file.to_owned());
                }
                // Only the game's own: one of a mod's that is not there stops nothing. The name goes up to the last bracket,
                // without the `.\` the game may write in its paths.
                let plain = |name: &str| name.split('\\').filter(|part| *part != ".").collect::<Vec<_>>().join("\\");
                let own = |l: &str| l.rsplit_once(" (").map(|(name, _)| plain(name)).filter(|name| crate::gamefiles::known(name));
                match said(REFUSED_LINE).filter(|l| l.ends_with(NONE_SINCE)).and_then(own) {
                    Some(refused) => Unopened::This(refused),
                    None => said(OPENED_LINE).and_then(own).map_or(Unopened::Unknown, Unopened::Perhaps),
                }
            });
            let limit = |l: &str| l.split_once(larp_core::refused::MEMORY_LIMIT)?.1.split(' ').next()?.parse().ok();
            let memory = said(larp_core::refused::MEMORY_LINE).and_then(limit);
            let foreign = said("  another program's file: ").map(str::to_owned);
            let ram = said(larp_core::runlog::FAULTY_RAM).is_some();
            let next = said("  next start: ").and_then(|n| n.split_once(':')).map(|(word, _)| word.to_owned());
            return Some(Crash { when, what: what_ended(&lines, i), files, unopened, memory, ram, foreign, next });
        }
    }
    None
}

/// The logs' zip that `larp.exe zip-logs` makes now; none when it made none.
///
/// It says where it put the zip (`Logs zipped (… KB, …): <path>`), which is `logs` or, with no
/// `logs` folder, the game folder itself; with no logs at all it makes an empty zip and says
/// "No log files found yet.". The zip is taken from that line, so that a failed run, or one with
/// nothing to zip, does not give an older zip from `logs` for a new one. An older `larp.exe`
/// that says nothing: the newest zip in `logs`, if made by this run.
pub fn make_log_zip(layer: &Layer) -> Option<PathBuf> {
    make_zip(layer, None).map(|(zip, _)| zip)
}

/// What an automated upload's zip is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pack {
    /// A session that ended in order: its log thinned.
    Thin,
    /// One that crashed or froze: whole, with what was learned of the places where the card was lost.
    Crash,
    /// Any other: whole.
    Whole,
}

impl Pack {
    /// As `larp zip-logs` reads it. (One older than `crash` takes it as `whole`.)
    fn word(self) -> &'static str {
        match self {
            Pack::Thin => "thin",
            Pack::Crash => "crash",
            Pack::Whole => "whole",
        }
    }
}

/// [`make_log_zip`] for an automated upload, by a `larp.exe` that knows of it (an older one makes the zip
/// it always made): the play logs as columns, the session's thinned first where it ended in
/// order ([`Pack`]), the old logs of the runs in `left_out` not in it, and all of it at idle priority, PLAY being
/// free to start the game meanwhile. With the zip, whether a log could not go as columns and is in it as its text.
pub fn make_upload_zip(layer: &Layer, pack: Pack, left_out: &[String]) -> Option<(PathBuf, bool)> {
    make_zip(layer, Some((pack, left_out)))
}

fn make_zip(layer: &Layer, upload: Option<(Pack, &[String])>) -> Option<(PathBuf, bool)> {
    use std::os::windows::process::CommandExt;
    const IDLE_PRIORITY_CLASS: u32 = 0x40;
    let started = std::time::SystemTime::now();
    let mut zip_logs = std::process::Command::new(&layer.exe);
    zip_logs.arg("zip-logs").current_dir(&layer.home).env("LARP_DATA_DIR", layer.home.join("data"));
    // (As `larp zip-logs` reads them. Never from the launcher's own surroundings: "Save logs as ZIP" is the whole text.)
    match upload {
        Some((pack, left_out)) => zip_logs.env("LARP_ZIP_UPLOAD", pack.word()).env("LARP_ZIP_LEFT_OUT", left_out.join(",")).creation_flags(CREATE_NO_WINDOW | IDLE_PRIORITY_CLASS),
        None => zip_logs.env_remove("LARP_ZIP_UPLOAD").env_remove("LARP_ZIP_LEFT_OUT").creation_flags(CREATE_NO_WINDOW),
    };
    let out = crate::paths::helper_output(&mut zip_logs).ok().filter(|o| o.status.success())?;
    let not_columns = String::from_utf8_lossy(&out.stdout).lines().any(|line| line.starts_with("not as columns: "));
    let zip = match zip_made(&String::from_utf8_lossy(&out.stdout)) {
        Made::Zip(path) => layer.home.join(path),
        Made::Empty => return None,
        Made::Unsaid => newest_zip_since(&layer.home.join("logs"), started)?,
    };
    zip.is_file().then_some((zip, not_columns))
}

/// The card's memory in use and its budget, in MB, where the last session's `play.log` says the
/// card was full, and when that log was written.
pub fn card_was_full(layer: &Layer) -> Option<(i64, u64, u64)> {
    let when = crate::support::play_log_time(layer)?;
    // Said some seconds into the world, and once; a log has some 100 KB a minute.
    let text = log_tail(&layer.home.join("logs").join("play.log"), 64 << 20)?;
    let (used, budget) = full_in(&text)?;
    Some((when, used, budget))
}

fn full_in(log: &str) -> Option<(u64, u64)> {
    let said = log.split_once("card memory: full, ")?.1;
    let (used, rest) = said.split_once(" MB in use of a budget of ")?;
    Some((used.parse().ok()?, rest.split_once(" MB")?.0.parse().ok()?))
}

/// Whether the session in `play.log` had no graphics device, the card or its driver having no
/// D3D12 enhanced barriers: larp says so when it first looks for one, early in the log, and the
/// game crashes some way on, on whatever it could not make.
pub fn card_refused(layer: &Layer) -> bool {
    log_head(layer).is_some_and(|log| no_device(&log))
}

/// The cards that session's log names as refused for that; none where it says that the packaged
/// D3D12 was not the one in use, as any driver may be refused then.
pub fn cards_refused(layer: &Layer) -> Vec<String> {
    log_head(layer).filter(|log| !log.contains("is there but not used")).map_or_else(Vec::new, |log| crate::system::cards_refused(&log))
}

/// Of those cards the one that no driver helps ([`crate::system::too_old`]).
pub fn card_too_old(layer: &Layer) -> Option<String> {
    log_head(layer).filter(|log| !log.contains("is there but not used")).and_then(|log| crate::system::too_old(&log, larp_core::displays::present().as_deref()))
}

/// The start of the last session's `play.log`, with what the layer said of the PC.
pub fn log_head(layer: &Layer) -> Option<String> {
    use std::io::Read;
    let mut head = Vec::new();
    let log = std::fs::File::open(layer.home.join("logs").join("play.log")).ok()?;
    log.take(4 << 20).read_to_end(&mut head).ok()?;
    Some(String::from_utf8_lossy(&head).into_owned())
}

fn no_device(log: &str) -> bool {
    log.lines().any(|l| l.contains("host device: no D3D12 device") && l.contains("enhanced barriers"))
}

/// The last thing the game said in `play.log`: its error where it gave one, without the
/// terminal's colours, some 300 letters at most.
pub fn last_words(layer: &Layer) -> Option<String> {
    // The marks of the run's start and end are the layer's own, not what the game said.
    let lines: Vec<String> = plain_lines(&log_end(layer)?).into_iter().filter(|l| !larp_core::runlog::is_mark(l)).collect();
    lines.iter().rfind(|l| l.starts_with("Error:")).or(lines.last()).cloned()
}

/// The error of the last run in `play.log`, where that run never came up: of a game that took another's
/// place (a restart), which is no child of ours and leaves no code.
pub fn did_not_start(layer: &Layer) -> Option<String> {
    not_started_in(&log_end(layer)?)
}

fn not_started_in(log: &str) -> Option<String> {
    let lines = plain_lines(log);
    let error = lines.iter().rposition(|l| l.starts_with("Error:"))?;
    let began_after = lines[error..].iter().any(|l| l.starts_with("run: started "));
    (!began_after).then(|| lines[error].clone())
}

fn log_end(layer: &Layer) -> Option<String> {
    let bytes = std::fs::read(layer.home.join("logs").join("play.log")).ok()?;
    Some(String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(64 << 10)..]).into_owned())
}

fn plain_lines(text: &str) -> Vec<String> {
    let plain = |line: &str| {
        let mut out = String::new();
        let mut parts = line.split('\u{1b}');
        out.push_str(parts.next().unwrap_or_default());
        for part in parts {
            out.push_str(part.split_once('m').map_or("", |(_, rest)| rest));
        }
        out.trim().chars().take(300).collect::<String>()
    };
    text.lines().map(plain).filter(|l| !l.is_empty()).collect()
}

/// What `larp.exe zip-logs` said it made.
#[derive(Debug, PartialEq, Eq)]
enum Made {
    Zip(PathBuf),
    /// A zip with nothing in it: there were no logs.
    Empty,
    /// Neither (an older `larp.exe`).
    Unsaid,
}

fn zip_made(said: &str) -> Made {
    if said.lines().any(|l| l.trim() == "No log files found yet.") {
        return Made::Empty;
    }
    said.lines()
        .filter_map(|l| l.trim().strip_prefix("Logs zipped (")?.split_once("): ").map(|(_, path)| path.trim()))
        .rfind(|path| !path.is_empty())
        .map_or(Made::Unsaid, |path| Made::Zip(PathBuf::from(path)))
}

/// The newest zip in `dir` written at `since` or later (a second's slack for the file times).
fn newest_zip_since(dir: &Path, since: std::time::SystemTime) -> Option<PathBuf> {
    let since = since.checked_sub(std::time::Duration::from_secs(1)).unwrap_or(since);
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("zip")))
        .filter_map(|e| Some((e.metadata().and_then(|m| m.modified()).ok()?, e.path())))
        .filter(|(when, _)| *when >= since)
        .max_by_key(|(when, _)| *when)
        .map(|(_, path)| path)
}

/// The save files under `data\<title>\saves`, and the newest one's time.
fn saves_in(data: &Path) -> (usize, Option<std::time::SystemTime>) {
    fn walk(d: &Path, n: &mut usize, newest: &mut Option<std::time::SystemTime>) {
        let Ok(entries) = std::fs::read_dir(d) else { return };
        for e in entries.flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => walk(&e.path(), n, newest),
                Ok(_) => {
                    *n += 1;
                    if let Ok(m) = e.metadata().and_then(|m| m.modified())
                        && newest.is_none_or(|x| m > x)
                    {
                        *newest = Some(m);
                    }
                }
                Err(_) => {}
            }
        }
    }
    let (mut n, mut newest) = (0, None);
    let Ok(titles) = std::fs::read_dir(data) else { return (0, None) };
    for t in titles.flatten() {
        walk(&t.path().join("saves"), &mut n, &mut newest);
    }
    (n, newest)
}

/// A LumeGX folder beside this one with saves, when this one has none: (folder, files, newest).
pub fn other_saves(root: &Root) -> Option<(PathBuf, usize, i64)> {
    let layer = root.layer.as_ref()?;
    if !root.packaged || saves_in(&layer.home.join("data")).0 > 0 {
        return None;
    }
    let parent = root.dir.parent()?;
    let mut best: Option<(PathBuf, usize, std::time::SystemTime)> = None;
    for e in std::fs::read_dir(parent).ok()?.flatten() {
        let p = e.path();
        if p == root.dir || !p.join("bin").join("larp.exe").is_file() {
            continue;
        }
        let (n, newest) = saves_in(&p.join("data"));
        if let Some(t) = newest
            && n > 0
            && best.as_ref().is_none_or(|b| t > b.2)
        {
            best = Some((p, n, t));
        }
    }
    let (p, n, t) = best?;
    let unix = t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    Some((p, n, unix))
}

/// `robocopy from to` with the flags given and no listing; the exit code (8 or more is failure).
pub fn robocopy(from: &Path, to: &Path, flags: &[&str]) -> i32 {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("robocopy")
        .arg(from)
        .arg(to)
        .args(flags)
        .args(["/NFL", "/NDL", "/NJH", "/NJS", "/NP", "/R:2", "/W:1"])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_or(16, |s| s.code().unwrap_or(16))
}

/// Every file and folder in `cache` deleted; `progress` is told the files removed so far. A
/// game's cache holds some 150,000 files, which takes half a minute or more: the caller runs this
/// on a thread of its own. The number of files removed.
pub fn clear_cache(layer: &Layer, progress: &dyn Fn(u64)) -> u64 {
    fn clear(dir: &Path, n: &mut u64, progress: &dyn Fn(u64)) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            let p = e.path();
            // A link is removed itself, never followed.
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                clear(&p, n, progress);
                let _ = std::fs::remove_dir(&p);
            } else if std::fs::remove_file(&p).is_ok() || std::fs::remove_dir(&p).is_ok() {
                *n += 1;
                if n.is_multiple_of(500) {
                    progress(*n);
                }
            }
        }
    }
    let mut n = 0;
    clear(&layer.home.join("cache"), &mut n, progress);
    progress(n);
    n
}

/// About what the shader cache takes (`crate::cachesize`), on the caller's thread of its own: whether
/// there is anything in it, its size, and the drive's free room. No old translations are told of where
/// `larp.exe` is another build than this launcher: what that one reads is not known here.
pub fn look_at_cache(root: &Root, stop: &std::sync::atomic::AtomicBool) -> Option<CacheLook> {
    let layer = root.layer.as_ref()?;
    let cache = layer.home.join("cache");
    // (One time limit for all of it.)
    let ends = crate::cachesize::ends_with(stop);
    // The two folders a start fills; the others hold a file or two whatever was compiled. Not known in
    // time: a cache that takes so long to look at is not empty.
    let filled = ["shaders", "pipelines"].iter().any(|d| crate::paths::holds_files(&cache.join(d), &ends)) || ends();
    let mut size = crate::cachesize::measured(&crate::cachesize::Drive, &cache, &ends);
    if let Some(size) = size.as_mut().filter(|s| s.old > 0)
        && !same_build(root)
    {
        size.old = 0;
    }
    Some(CacheLook { filled, size, free: crate::system::free_bytes(&layer.home) })
}

#[derive(Clone, Copy, Debug)]
pub struct CacheLook {
    pub filled: bool,
    /// None where it could not be told in a few seconds.
    pub size: Option<crate::cachesize::Size>,
    pub free: Option<u64>,
}

/// Whether `larp.exe` is of this launcher's own build, as far as they name themselves.
fn same_build(root: &Root) -> bool {
    let Some(layer) = &root.layer else { return false };
    let me = std::env::current_exe().ok();
    layer.exe.is_file()
        && me.is_some_and(|me| crate::recovery::two_releases(root, &me).is_none())
        && crate::recovery::build_note(&layer.exe).is_none()
}

/// The translations of older versions deleted, and nothing else (`crate::cachesize::remove_old`): until
/// `stop`, or until the game runs (another window may start it), which is looked at now and then.
pub fn clear_old_cache(root: &Root, stop: &std::sync::atomic::AtomicBool, progress: &dyn Fn(u64)) -> crate::cachesize::Removed {
    use std::sync::atomic::Ordering::Relaxed;
    let Some(layer) = root.layer.as_ref().filter(|_| same_build(root)) else { return Default::default() };
    let looked = std::cell::Cell::new(None::<std::time::Instant>);
    let ends = || {
        if stop.load(Relaxed) {
            return true;
        }
        if looked.get().is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(2)) {
            looked.set(Some(std::time::Instant::now()));
            if crate::paths::game_running() {
                stop.store(true, Relaxed);
                return true;
            }
        }
        false
    };
    crate::cachesize::remove_old(&crate::cachesize::Drive, &layer.home.join("cache"), &ends, progress)
}

/// NVIDIA's shader heap for `larp.exe` in MiB as `larp.exe nv-profile` reads it (512, the
/// driver's, where no profile sets it); `None` where it cannot be asked.
pub fn nv_heap_mb(layer: &Layer) -> Option<u32> {
    use std::os::windows::process::CommandExt;
    let out = crate::paths::helper_output(std::process::Command::new(&layer.exe).arg("nv-profile").creation_flags(CREATE_NO_WINDOW)).ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mb = text
        .split("shader heap ")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|n| n.parse::<u32>().ok())
        .unwrap_or(512);
    Some(mb)
}

/// Sets NVIDIA's shader heap for `larp.exe` to 2048 MiB, which Windows asks the player's
/// permission for; its size after.
pub fn set_nv_heap(layer: &Layer) -> Option<u32> {
    crate::paths::helper_elevated(&layer.exe, "nv-profile --mb 2048");
    nv_heap_mb(layer)
}

/// Whether `what` says the card stopped (device removed, a list that did not reset).
pub fn is_gpu_crash(what: &str) -> bool {
    let w = what.to_ascii_lowercase();
    w.contains("device removed") || w.contains("did not reset") || ["0x887a0005", "0x887a0006", "0x887a0007"].iter().any(|c| w.contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No page is opened for a report: a crash's own words may name a player's folder.
    #[test]
    fn nothing_here_links_to_a_new_issue() {
        let needle = concat!("issues", "/new");
        for file in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src")).unwrap().flatten().filter(|f| f.path().is_file()) {
            assert!(!String::from_utf8_lossy(&std::fs::read(file.path()).unwrap()).contains(needle), "{:?}", file.path());
        }
    }

    /// The error of a run that never came up is the last run's, not that of one before it.
    #[test]
    fn a_restart_that_failed_is_read_from_the_log() {
        let first = "run: started a, b\nplaying\nrun: ended\n";
        let said = |more: &str| not_started_in(&format!("{first}{more}"));
        assert_eq!(said(""), None);
        assert_eq!(said("Error: still runs\nrun: the game's process 7 ended with code 0\n").as_deref(), Some("Error: still runs"));
        assert_eq!(said("run: started c, d\nrun: ended before the game was started\nError: no game\n\nCaused by:\n    x\n").as_deref(), Some("Error: no game"));
        assert_eq!(said("Error: no game\nrun: started c, d\nplaying\n"), None, "another start went well");
    }

    #[test]
    fn a_full_card_is_read_from_the_log() {
        let log = "x card memory: budget 5000 MB\n2026 WARN card memory: full, 5335 MB in use of a budget of 4948 MB for 6 s: the system moves\n\
                   card memory: full, 6000 MB in use of a budget of 4948 MB for 9 s\n";
        assert_eq!(full_in(log), Some((5335, 4948)));
        assert_eq!(full_in("card memory: the card's own 6272 MB in use of a budget of 6668 MB"), None);
        assert_eq!(full_in("card memory: full, 53"), None, "cut off");
    }

    #[test]
    fn a_full_crash_is_windows_down_after_the_log_without_a_clean_shutdown() {
        // Played until 1000; the last clean shutdown at 500.
        assert!(went_down_after(1000, 2000, 500), "booted since, no clean shutdown since: down mid-game");
        assert!(!went_down_after(1000, 2000, 1500), "shut down cleanly after playing");
        assert!(!went_down_after(1000, 900, 500), "this boot's own session: the PC hasn't gone down since");
        assert!(!went_down_after(1000, 1030, 500), "a boot within the minute: not told apart");
        assert!(!went_down_after(1000, 2000, 970), "a clean shutdown in the log's last minute");
    }

    #[test]
    fn a_log_that_shows_the_game_closing_is_no_full_crash() {
        let running = "2026-12-19T20:00:01Z  INFO larp_gpu::draw: frame 120\n2026-12-19T20:00:02Z  INFO larp_gpu::draw: frame 121\n";
        assert!(!ended(running), "a log that just stops: the PC went down mid-game");
        let quit = format!("{running}2026-12-19T20:00:03Z  INFO \u{1b}[2mlarp_hle::modules::lifecycle\u{1b}[0m\u{1b}[2m:\u{1b}[0m title: ending (suspended)\n");
        assert!(ended(&quit), "the game was quit; what happened to the PC later is not its crash");
        let failed = format!("{running}larp: host GPU failure: host GPU device removed after 2 submissions\n");
        assert!(ended(&failed), "the game's own failure, which crashes.log tells");
        assert!(!ended(""), "an empty log shows nothing");
        let session = "2026-12-24T19:50:59.187053Z  INFO larp_hle::modules::lifecycle: window: Windows ends the session (shut down, restarted or signed out)\n";
        assert!(ended(&format!("{running}{session}")), "Windows was shut down with the game running");
        assert!(!ended(&format!("run: started 20261222-084348, LumeGX 1.0.12\n{running}")), "a start is no end");
        assert!(ended(&format!("{running}run: ended\n")) && ended(&format!("{running}run: a crash record was written\n{running}")));
    }

    #[test]
    fn the_tail_of_a_log_is_its_last_bytes() {
        let path = std::env::temp_dir().join(format!("larp-launcher-tail-{}.log", std::process::id()));
        std::fs::write(&path, "first line\nlast line\n").unwrap();
        assert_eq!(log_tail(&path, 10).as_deref(), Some("last line\n"));
        assert_eq!(log_tail(&path, 1000).as_deref(), Some("first line\nlast line\n"));
        let _ = std::fs::remove_file(&path);
        assert_eq!(log_tail(&path, 10), None, "no file");
    }

    #[test]
    fn this_pc_answers_boot_and_shutdown_times() {
        let now = crate::paths::unix_now();
        let boot = boot_time().expect("a boot time");
        let shutdown = last_clean_shutdown().expect("Windows keeps ShutdownTime");
        assert!(boot <= now && boot > now - 365 * 24 * 3600, "{boot}");
        assert!(shutdown <= now && shutdown > 1_262_304_000, "after 2010: {shutdown}");
    }

    #[test]
    fn the_launcher_never_holds_the_bucket_address() {
        // Uploads go to the intake Worker only; R2's S3 address and keys stay on Cloudflare.
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for f in std::fs::read_dir(&dir).unwrap().flatten() {
            let text = std::fs::read_to_string(f.path()).unwrap_or_default();
            let needle = ["r2.cloudflare", "storage.com"].concat();
            assert!(!text.contains(&needle), "{} names the bucket's S3 address", f.path().display());
        }
    }

    #[test]
    fn the_zip_is_the_one_zip_logs_says_it_made() {
        let said = "in the zip: logs/play.log\nLogs zipped (12 KB, Windows username stripped): C:\\Games\\LumeGX\\logs\\larp-logs-5.zip\n";
        assert_eq!(zip_made(said), Made::Zip(PathBuf::from("C:\\Games\\LumeGX\\logs\\larp-logs-5.zip")));
        // No logs: an empty zip is made, and it is not taken.
        let said = "No log files found yet.\nLogs zipped (1 KB, Windows username stripped): C:\\x\\larp-logs-6.zip\n";
        assert_eq!(zip_made(said), Made::Empty);
        assert_eq!(zip_made(""), Made::Unsaid);
    }

    #[test]
    fn an_older_zip_is_not_taken_for_a_new_one() {
        let dir = std::env::temp_dir().join(format!("vista-zip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("larp-logs-1.zip"), b"old").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        assert_eq!(newest_zip_since(&dir, later), None);
        let earlier = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        assert_eq!(newest_zip_since(&dir, earlier), Some(dir.join("larp-logs-1.zip")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A record cut inside a character, as earlier versions could leave one, hides neither itself nor the others.
    #[test]
    fn a_crash_log_with_a_byte_that_is_no_text_is_read() {
        let dir = std::env::temp_dir().join(format!("larp-crash-bytes-{}", std::process::id()));
        let title = dir.join("data").join("7952987A");
        std::fs::create_dir_all(&title).unwrap();
        let layer = Layer { exe: dir.join("larp.exe"), bin: dir.join("bin"), replace: None, home: dir.clone() };
        let mut log = b"unix time 100, process 1\nlarp: old\n  cut \xC3\n".to_vec();
        std::fs::write(title.join("crashes.log"), &log).unwrap();
        assert_eq!(written_crash(&layer).unwrap().what, "larp: old");
        log.extend_from_slice(b"unix time 200, process 2\nlarp: new\n");
        std::fs::write(title.join("crashes.log"), &log).unwrap();
        assert_eq!(written_crash(&layer).unwrap().when, 200);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_newest_crash_of_a_log() {
        let text = "unix time 100, process 1\nlarp: old\nunix time 200, process 2\nlarp: host GPU failure: device removed\n";
        assert_eq!(newest_in(text), Some(Crash { when: 200, what: "larp: host GPU failure: device removed".into(), files: Vec::new(), unopened: None, memory: None, ram: false, foreign: None, next: None }));
        let text = "unix time 200, process 2\nlarp: host GPU failure: device removed\n  next start: copies: LumeGX copies another way\n  card marks: x\n";
        assert_eq!(newest_in(text).unwrap().next.as_deref(), Some("copies"));
        let text = "unix time 100, process 1\nlarp: unhandled exception 0x80000003 at x\n  #0  x\n  damaged game file: data\\ttdb\\x (1).ttpf (at 5)\n  damaged game file: b (at 9)\n";
        assert_eq!(newest_in(text).unwrap().files, ["data\\ttdb\\x (1).ttpf", "b"]);
        // An older record's files are not the newest one's.
        let text = "unix time 100, process 1\nlarp: x\n  damaged game file: a (at 5)\nunix time 200, process 1\nlarp: y\n  damaged game file: b (at 9)\n";
        assert_eq!(newest_in(text).unwrap().files, ["b"]);
        let stop = "unix time 100, process 1\nlarp: unhandled exception 0x80000003 at x\n  game file missing, damaged or not opened: *.rpf (one of those)\n  the game stopped itself\n";
        assert_eq!(newest_in(stop).unwrap().unopened, Some(Unopened::Unknown));
        let refused = format!("{stop}  game archive opened last: levels.rpf (0.1 s before)\n  game archive not opened: Packs.rpf (Windows' error 32: another program holds it; 0.0 s before; none opened since)\n");
        let this = |file: &str| Some(Unopened::This(file.to_owned()));
        assert_eq!(newest_in(&refused).unwrap().unopened, this("Packs.rpf"));
        for (written, file) in [(".\\Packs.rpf", "Packs.rpf"), ("pack\\.\\story000\\story000.rpf", "pack\\story000\\story000.rpf")] {
            assert_eq!(newest_in(&refused.replace("Packs.rpf", written)).unwrap().unopened, this(file));
        }
        // Refused, then another opened: the refused one did not stop the game.
        let first = Some(Unopened::Perhaps("levels.rpf".to_owned()));
        assert_eq!(newest_in(&refused.replace("; none opened since", "")).unwrap().unopened, first);
        // Refused last, but not the game's own; then neither is.
        let other = refused.replace("Packs.rpf", "mods\\a (1).rpf");
        assert_eq!(newest_in(&other).unwrap().unopened, first);
        assert_eq!(newest_in(&other.replace("levels.rpf", "b.rpf")).unwrap().unopened, Some(Unopened::Unknown));
        assert_eq!(newest_in(&refused.replace("*.rpf", "appdata0.rpf")).unwrap().unopened, this("appdata0.rpf"));
        // Of another crash the archives' names alone say nothing.
        assert_eq!(newest_in("unix time 100, process 1\nlarp: x\n  game archive not opened: a.rpf (Windows' error 2; 9.0 s before)\n").unwrap().unopened, None);
        let text = "unix time 100, process 1\nlarp: unhandled exception 0xc0000005 at x (write 0x0)\n  #0  x\n  Windows was out of memory: it refused some 41.4 s before, with 7 MB of commit left; now 89 MB of a limit of 16306 MB (RAM and page file)\n";
        assert_eq!(newest_in(text).unwrap().memory, Some(16_306));
        let text = "unix time 100, process 1\nlarp: unhandled exception 0xc0000005 at x\n  #0  x\n  another program's file: a mod.dll\n";
        assert_eq!(newest_in(text).unwrap().foreign.as_deref(), Some("a mod.dll"));
        let faulty = format!("unix time 100, process 1\nlarp: x\n{}2 earlier crashes of this PC at other places show the same damage\n", larp_core::runlog::FAULTY_RAM);
        assert!(newest_in(&faulty).unwrap().ram);
        // An older record's, too, is not the newest one's.
        assert!(!newest_in(&format!("{faulty}unix time 200, process 2\nlarp: y\n")).unwrap().ram);
        // The short form, of a report that failed itself (`larp_loader`'s `crash::first`).
        let text = "unix time 400, process 9, LumeGX 1.0.15 (commit 0123456789ab), run r\nlarp: unhandled exception 0xc0000005 at larp.exe+0x1f (read 0x18: thread 77)\n  the report of it failed itself: 0xc0000005 at larp.exe+0x2 (read 0x28: thread 77)\n";
        let what = "larp: unhandled exception 0xc0000005 at larp.exe+0x1f (read 0x18: thread 77)".to_owned();
        assert_eq!(newest_in(text), Some(Crash { when: 400, what, files: Vec::new(), unopened: None, memory: None, ram: false, foreign: None, next: None }));
        assert!(is_gpu_crash("larp: host GPU failure: device removed after 1 submissions"));
        assert!(is_gpu_crash("A instância (0x887A0005)"));
        assert!(!is_gpu_crash("larp: unhandled exception 0xc0000005"));
    }

    #[test]
    fn a_panic_says_why_also_behind_its_exception() {
        let panic = "unix time 1798080000, process 77, thread 5 \"x\"\nlarp: panic on thread \"larp-io\": panicked at crates/larp-io/src/a.rs:10:5:\nno room for the page\n\n";
        let ended = |process: u32| format!("unix time 1798080001, process {process}\nlarp: unhandled exception 0xe06d7363 at KERNELBASE.dll+0xc56ca (C++ rust_panic thrown)\n#0 KERNELBASE.dll+0xc56ca\n\n");
        let why = "larp: panic on thread \"larp-io\": panicked at crates/larp-io/src/a.rs:10:5: no room for the page";
        assert_eq!(newest_in(panic).unwrap().what, why);
        let both = newest_in(&format!("{panic}{}", ended(77))).unwrap();
        assert_eq!((both.what.as_str(), both.when), (why, 1_798_080_001));
        // Another run's panic is not this one's, and with none written the exception is all there is.
        let exception = "larp: unhandled exception 0xe06d7363 at KERNELBASE.dll+0xc56ca (C++ rust_panic thrown)";
        assert_eq!(newest_in(&format!("{panic}{}", ended(78))).unwrap().what, exception);
        assert_eq!(newest_in(&ended(77)).unwrap().what, exception);
        // Any other crash after a panic is told as it is.
        let other = format!("{panic}unix time 1798080002, process 77\nlarp: unhandled exception 0xc0000005 at a.dll+0x1\n");
        assert_eq!(newest_in(&other).unwrap().what, "larp: unhandled exception 0xc0000005 at a.dll+0x1");
    }

    #[test]
    fn windows_own_report_names_an_end_that_left_no_record() {
        let event = |data: &str| format!("<Event><System><EventID>1000</EventID></System><EventData>{data}</EventData></Event>");
        // Windows 11 names the values, Windows 10 does not; the order is the same.
        let eleven = event(
            "<Data Name='AppName'>larp.exe</Data><Data Name='AppVersion'>0.0.0.0</Data><Data Name='AppTimeStamp'>6b294f34</Data>\
             <Data Name='ModuleName'>ntdll.dll</Data><Data Name='ModuleVersion'>10.0.26100.1</Data><Data Name='ModuleTimeStamp'>6af783d4</Data>\
             <Data Name='ExceptionCode'>c0000409</Data><Data Name='FaultingOffset'>00000000000a4d6f</Data><Data Name='ProcessId'>0x3448</Data>",
        );
        let ten = event(
            "<Data>larp.exe</Data><Data>0.0.0.0</Data><Data>6b294f34</Data><Data>nvwgf2umx.dll</Data><Data>32.0</Data><Data>1</Data>\
             <Data>c0000005</Data><Data>0000000000001234</Data><Data>5e10</Data><Data>01dd</Data>",
        );
        let both = format!("{ten}{eleven}");
        assert_eq!(windows_words(&both, 0x3448).as_deref(), Some("larp: ended by Windows: exception 0xc0000409 at ntdll.dll+0xa4d6f"));
        assert_eq!(windows_words(&both, 0x5e10).as_deref(), Some("larp: ended by Windows: exception 0xc0000005 at nvwgf2umx.dll+0x1234"));
        assert_eq!(windows_words(&both, 77), None);
        // Asked only for an end by an exception.
        assert!(by_exception(Some(0xC000_0409_u32 as i32)) && by_exception(Some(0xC000_0374_u32 as i32)));
        for code in [None, Some(0), Some(1), Some(3), Some(0x887A_0005_u32 as i32)] {
            assert!(!by_exception(code), "{code:?}");
        }
    }

    #[test]
    fn a_game_that_froze_is_told_in_plain_words() {
        let home = std::env::temp_dir().join(format!("vista-froze-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let (logs, data) = (home.join("logs"), home.join("data").join("T"));
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(logs.join("play.log"), "run: started 20261222-084348, LumeGX\nline\n").unwrap();
        record_from_windows(&logs, Some("T"), 7, Some(HANG as i32));
        let crash = newest_in(&std::fs::read_to_string(data.join("crashes.log")).unwrap()).unwrap();
        assert!(crash.what == FROZE && is_freeze(&crash.what) && !is_gpu_crash(&crash.what), "{crash:?}");
        assert!(std::fs::read_to_string(logs.join("play.log")).unwrap().ends_with(&format!("\nrun: {FROZE}\n")));
        assert!(is_freeze("larp: ended by exception 0xcfffffff; Windows wrote nothing of it"));
        assert!(!is_freeze("larp: ended by exception 0xc0000409; Windows wrote nothing of it"));
        assert!(!is_freeze("larp: host GPU failure: page fault at 0xcfffffff"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_session_with_no_device_for_want_of_a_feature_is_known_by_its_log() {
        let line = |said: &str| format!("\u{1b}[2m2026-12-22T13:46:45.186767Z\u{1b}[0m \u{1b}[31mERROR\u{1b}[0m \u{1b}[2mlarp_gpu::host\u{1b}[0m\u{1b}[2m:\u{1b}[0m {said}\n");
        let barriers = "the host device has no D3D12 enhanced barriers (D3D12_OPTIONS12.EnhancedBarriersSupported), which the layer requires (0x887A0004)";
        let none = "host device: no D3D12 device; command lists will not run \u{1b}[3merror\u{1b}[0m\u{1b}[2m=\u{1b}[0m";
        assert!(no_device(&(line("start") + &line(&format!("{none}{barriers}")) + "larp: unhandled exception 0xc0000005\n")));
        // The weaker card of two passed over, and the other taken.
        let skipped = line(&format!("host device: skipping adapter without enhanced barriers error={barriers}"));
        assert!(!no_device(&(skipped + &line("host device: selected high-performance adapter"))));
        assert!(!no_device(&line(&format!("{none}The parameter is incorrect. (0x80070057)"))));
    }

    #[test]
    fn the_cache_is_emptied_and_its_files_counted() {
        let home = std::env::temp_dir().join(format!("larp-clear-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let blobs = home.join("cache").join("pipelines").join("blobs");
        std::fs::create_dir_all(&blobs).unwrap();
        for i in 0..1200 {
            std::fs::write(blobs.join(format!("{i}.bin")), b"x").unwrap();
        }
        std::fs::write(home.join("cache").join("index"), b"x").unwrap();
        let layer = Layer { exe: home.join("larp.exe"), bin: home.join("bin"), replace: None, home: home.clone() };
        let told = std::cell::RefCell::new(Vec::new());
        let n = clear_cache(&layer, &|k| told.borrow_mut().push(k));
        assert_eq!(n, 1201);
        assert_eq!(*told.borrow(), vec![500, 1000, 1201]);
        assert!(home.join("cache").is_dir());
        assert_eq!(std::fs::read_dir(home.join("cache")).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&home);
    }
}
