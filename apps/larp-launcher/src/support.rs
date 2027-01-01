//! "Support us with automated logs": the same zip "Save logs as ZIP" makes (`larp.exe zip-logs`:
//! logs, settings and crash notes, user and computer names stripped), with a few lines about the
//! upload added ([`ABOUT`]), is sent after a session to
//! the project's log intake, so that patterns across cards and settings show. It goes straight to an
//! intake that takes zips as they are ([`straight`]). Of a build that names a notice page instead, where it
//! goes is asked each time ([`send`]): the page says whether logs are wanted and where to ask, and the answer
//! there names an address that takes this one zip. Off until the player says yes ([`may_send`]): the launcher
//! asks with a card on Home, at each open until it is answered, and no answer is not a
//! yes. The switch on the Tools page changes the answer at any time, and a Reset
//! leaves it alone. Nothing is sent while the game runs: PLAY stops an upload
//! under way. Each upload carries a random install id, made at the first upload and kept only in
//! `launcher.ini`: it groups this PC's uploads. The bucket keeps them 7 days.
//!
//! A session is sent when the game ends while the launcher watches (hidden, by default), or, the
//! launcher having been closed or the PC having gone down, the next time the launcher starts:
//! whenever `play.log` is newer than the last one sent.
//!
//! Where the player has not said yes, a crash is asked about once ([`asks`]): "Send this time" is a yes for
//! that session alone ([`once`]), whatever is chosen or answered elsewhere. It is told by [`session`] from the
//! question on: at the answer, before the zip is made and before it is sent. Where the log is another by
//! then, nothing is sent.
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, bail, ensure};

use crate::paths::Layer;

/// Where logs go, an intake ([`straight`]) or a notice page: `LUMEGX_LOGS_URL`, given when the launcher is
/// built, and written nowhere in the source. A build without it, or with it empty, has no automated logs:
/// the switch is not shown and nothing is ever sent. Asking and sending stay on that address's host
/// ([`origin`]).
#[cfg(not(test))]
pub const URL: Option<&str> = match option_env!("LUMEGX_LOGS_URL") {
    Some(page) if !page.is_empty() => Some(page),
    _ => None,
};

/// Whether `page` is an intake that takes a zip as it is, with nothing asked first: one that ends in `/logs`.
fn straight(page: &str) -> bool {
    page.ends_with("/logs")
}

/// (A test's window offers automated logs whatever the build was given; nothing is fetched from it.)
#[cfg(test)]
pub const URL: Option<&str> = Some("https://logs.test/notice.json");

/// `logs_notice` once the player has answered, on the card or with the Tools switch.
pub const ANSWERED: &str = "answered";

/// Whether the player has said yes or no to automated logs.
pub fn answered(s: &crate::settings::Settings) -> bool {
    s.get("logs_notice") == ANSWERED
}

/// Whether logs may be sent: the player was asked and said yes. The choice alone is not enough:
/// earlier builds had it on without an answer.
pub fn may_send(s: &crate::settings::Settings) -> bool {
    answered(s) && s.on("share_logs")
}

/// Whether a crash is asked about: no yes to automated logs, and not told to be left alone.
pub fn asks(s: &crate::settings::Settings) -> bool {
    !may_send(s) && s.on("crash_ask")
}

/// The session `play.log` holds, told from every other: the moment its first dated line has, to the
/// microsecond, which later lines do not change. A log with none yet, or ever, is told by its size and
/// its time to 100 ns: it is another with each line, and then not sent.
pub fn session(layer: &Layer) -> Option<String> {
    use std::os::windows::fs::MetadataExt;
    let began = log_head(layer)?.lines().find_map(|line| line_time(line).and(plain(line)?.split([' ', '\u{1b}']).next()).map(str::to_owned));
    began.or_else(|| {
        let file = std::fs::metadata(layer.home.join("logs").join("play.log")).ok()?;
        Some(format!("{}-{}", file.last_write_time(), file.len()))
    })
}

/// The session of `crash` (its time), where it is the one the log holds and not sent yet (`sent`, as for
/// [`unsent`]): only then may the player be asked to send it. None where another ran since, or began in
/// the crash's own second, which cannot be told from it.
pub fn crashed_session(layer: &Layer, crash: i64, sent: i64) -> Option<String> {
    let before = session(layer)?;
    let of_it = play_log_start(layer).is_some_and(|start| crash > start) && matches!(unsent(layer, sent), Some((_, Reason::Crash)));
    (of_it && session(layer)? == before).then_some(before)
}

/// The session the player said "Send this time" to; empty without one.
pub fn once(s: &crate::settings::Settings) -> &str {
    s.get("logs_once").split('|').next().unwrap_or_default()
}

/// The mark of a yes whose upload was put off, once the player was told.
pub const TOLD: &str = "|told";


/// Whether `session` may be sent: by the yes to all, or by the one to it alone.
pub fn may_send_session(s: &crate::settings::Settings, session: &str) -> bool {
    may_send(s) || (!session.is_empty() && once(s) == session)
}

/// What a session is sent as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Session,
    /// `crashes.log` holds a crash newer than the last zip sent.
    Crash,
}

impl Reason {
    fn word(self) -> &'static str {
        match self {
            Reason::Session => "session",
            Reason::Crash => "crash",
        }
    }
}

/// A new install id: 16 random bytes from the system's generator, as 32 lower-case hex digits.
pub fn new_install_id() -> Option<String> {
    larp_net::random_hex(16).ok()
}

/// Whether `id` is an install id as made by [`new_install_id`].
pub fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// When `play.log` was last written, in unix seconds; none without one.
pub fn play_log_time(layer: &Layer) -> Option<i64> {
    let modified = std::fs::metadata(layer.home.join("logs").join("play.log")).ok()?.modified().ok()?;
    Some(modified.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64)
}

/// When the session `play.log` holds began, in unix seconds: the time its first dated line
/// starts with. None for a log with no such line near its start.
pub fn play_log_start(layer: &Layer) -> Option<i64> {
    log_head(layer)?.lines().find_map(line_time)
}

fn log_head(layer: &Layer) -> Option<String> {
    use std::io::Read;
    let mut head = Vec::new();
    let log = std::fs::File::open(layer.home.join("logs").join("play.log")).ok()?;
    log.take(64 << 10).read_to_end(&mut head).ok()?;
    Some(String::from_utf8_lossy(&head).into_owned())
}

/// `line` past the colour codes larp writes before it.
fn plain(line: &str) -> Option<&str> {
    let mut s = line;
    while let Some(code) = s.strip_prefix('\u{1b}') {
        s = &code[code.find('m')? + 1..];
    }
    Some(s)
}

/// The unix time a log line starts with (`2026-12-22T08:27:21.790676Z`, always UTC), past the
/// colour codes larp writes before it.
pub(crate) fn line_time(line: &str) -> Option<i64> {
    let s = plain(line)?;
    let b = s.as_bytes();
    if b.len() < 19 || [b[4], b[7], b[10], b[13], b[16]] != *b"--T::" {
        return None;
    }
    let n = |at: usize, len: usize| s.get(at..at + len)?.parse::<i64>().ok();
    let (year, month, day) = (n(0, 4)?, n(5, 2)?, n(8, 2)?);
    // Days since 1970 of a date, counted in years that start in March.
    let y = if month <= 2 { year - 1 } else { year };
    let (era, in_era) = (y.div_euclid(400), y.rem_euclid(400));
    let in_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let days = era * 146_097 + in_era * 365 + in_era / 4 - in_era / 100 + in_year - 719_468;
    Some(days * 86_400 + n(11, 2)? * 3600 + n(14, 2)? * 60 + n(17, 2)?)
}

/// A session not yet sent: its `play.log` time, newer than `sent` (the last one sent), and why.
/// A crash counts if it came in that session: after `sent`, and not before the log began. An
/// older crash is in the zip all the same (`crashes.log` goes with every upload), but the
/// session sent is not the one it ended. A start on a card that was refused is written down in
/// `crashes.log` too, and is no crash.
pub fn unsent(layer: &Layer, sent: i64) -> Option<(i64, Reason)> {
    let crash = crate::services::last_crash(Some(layer)).filter(|_| !crate::services::card_refused(layer)).map(|c| c.when);
    unsent_by(play_log_time(layer)?, play_log_start(layer), crash, sent)
}

/// `start` unknown (a log with no dated line) leaves the crash counted by `sent` alone.
fn unsent_by(log_time: i64, start: Option<i64>, crash: Option<i64>, sent: i64) -> Option<(i64, Reason)> {
    if log_time <= sent {
        return None;
    }
    let reason = if crash.is_some_and(|when| in_session(when, start, sent)) { Reason::Crash } else { Reason::Session };
    Some((log_time, reason))
}

fn in_session(when: i64, start: Option<i64>, sent: i64) -> bool {
    when > sent && start.is_none_or(|start| when >= start)
}

/// How a session ended, as its files tell. It goes in the zip only ([`about_text`]): the intake
/// knows no reason but [`Reason`]'s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    /// The game was told to end, by its window or its menu, and did.
    Closed,
    /// It wrote a crash down.
    Crashed,
    /// Windows ended the session it ran in (shut down, restarted, signed out), and it with it.
    Session,
    /// Neither: its log just stops. The process was killed, the PC went down, or it never got as
    /// far as either.
    Stopped,
    /// It never began: the graphics card or its driver was refused.
    Refused,
}

impl Ended {
    fn word(self) -> &'static str {
        match self {
            Ended::Closed => "closed",
            Ended::Crashed => "crashed",
            Ended::Session => "Windows session ended",
            Ended::Stopped => "stopped",
            Ended::Refused => "card refused",
        }
    }
}

/// How the session `play.log` holds ended. `sent` is the last one sent, as for [`unsent`].
pub fn ended(layer: &Layer, sent: i64) -> Ended {
    if crate::services::card_refused(layer) {
        return Ended::Refused;
    }
    let tail = crate::services::log_tail(&layer.home.join("logs").join("play.log"), larp_core::runlog::SESSION_TAIL as u64).unwrap_or_default();
    ended_by(&tail, play_log_start(layer), crate::services::written_crash(layer).map(|c| c.when), sent)
}

/// How many lines a `play.log` may have after `title: ending`. larp writes some three (the shader
/// cache saved). F10's restart goes on in the same log, with far more, and that session is the
/// one that ended.
const AFTER_ENDING: usize = 20;

/// `crash` is the newest one written down, and it counts as in [`unsent_by`]. With both, the later
/// one is how it ended: larp also notes failures in `crashes.log` that the game lives through,
/// and a game told to end can crash on its way out. In the same second it closed.
fn ended_by(tail: &str, start: Option<i64>, crash: Option<i64>, sent: i64) -> Ended {
    let closed = tail.lines().rev().take(AFTER_ENDING + 1).find(|l| l.contains("title: ending ("));
    let crash = crash.filter(|&when| in_session(when, start, sent));
    match (closed, crash) {
        (Some(line), Some(when)) if line_time(line).is_some_and(|at| when > at) => Ended::Crashed,
        (Some(_), _) => Ended::Closed,
        (None, Some(_)) => Ended::Crashed,
        (None, None) if larp_core::runlog::session_ended(tail) => Ended::Session,
        (None, None) => Ended::Stopped,
    }
}

/// What goes with the zip, besides it and in it ([`ABOUT`]): the launcher's and the game's versions, and the card
/// and system lines (see [`crate::system::report_lines`]). Nothing of a crash's own words, which may name a folder.
pub struct About {
    pub launcher: String,
    pub game: String,
    pub card: String,
    pub system: String,
    /// The fetched DLLs found replaced ([`crate::deps::report_line`]), empty without any. In the zip only.
    pub dlls: String,
    /// In the zip only.
    pub ended: Ended,
    /// In the zip only.
    pub presets: Presets,
    /// More of the PC, by the names the intake knows ([`crate::pcfacts::Facts::said`], [`crate::pccheck::Check::said`]).
    /// In the summary only.
    pub pc: serde_json::Map<String, serde_json::Value>,
    /// When the session's log was last written ([`unsent`]): how long it waited is told in the summary only.
    pub log_time: i64,
    /// The runs whose logs the intake has already ([`remembered`]): an old log of one of them, kept after a bad
    /// ending, is left out of the zip. Said nowhere.
    pub received: Vec<String>,
}

/// What the zip says of the launcher's presets ([`crate::configs::Shelf::said`]), so that it shows how each
/// does on which PC. Words of the launcher's own and the settings' keys: nothing the player wrote, and no
/// value they chose.
#[derive(Clone, Debug, Default)]
pub struct Presets {
    /// "optimized", "balanced", "high quality", "custom" or "kept from before".
    pub in_use: &'static str,
    /// The first one applied on this PC, its day and that LumeGX version.
    pub first: Option<String>,
    /// The settings that are not as the preset applied last had them.
    pub changed: Vec<String>,
    /// The ratings file's version.
    pub ratings: u32,
    /// Whether the preset applied last is still as it set things; none where no preset was applied, or the
    /// settings are from before. In the summary only, as the next.
    pub kept: Option<bool>,
    /// The setting of that preset's that was changed first, and how many minutes after it was applied.
    pub first_change: Option<(String, i64)>,
}

/// The text file added to an upload's zip, so that a zip kept without what was sent beside it
/// still says what it is of.
pub const ABOUT: &str = "about.txt";

/// What [`ABOUT`] says: the values sent beside the zip and how the session ended, each as it is sent
/// ([`header_safe`]), then of the presets. None of them holds the Windows user's or the computer's name.
pub(crate) fn about_text(reason: Reason, about: &About) -> String {
    [
        ("LumeGX", about.game.as_str()),
        ("Launcher", about.launcher.as_str()),
        ("Reason", reason.word()),
        ("Ended", about.ended.word()),
        ("Card", about.card.as_str()),
        ("System", about.system.as_str()),
    ]
    .into_iter()
    .map(|(name, value)| (name, header_safe(value)))
    // (Several sets of DLLs take more than a header may.)
    .chain((!about.dlls.is_empty()).then(|| ("DLLs", printable(&about.dlls, 600))))
    // Always the last four. (The keys, all known here, may be more than a header takes.)
    .chain([
        ("Preset", about.presets.in_use.to_owned()),
        ("First preset", about.presets.first.clone().unwrap_or_else(|| "none".to_owned())),
        ("Changed since preset", about.presets.changed.join(", ")),
        ("Ratings", about.presets.ratings.to_string()),
    ])
    .map(|(name, value)| format!("{name}: {value}\r\n"))
    .collect()
}

/// The zip `zip` with one more file, `name`, stored as it is, after those it has, which are not
/// touched. None where `zip` does not end as `larp.exe zip-logs` ends one (its last record, with
/// no comment), or has that file: it is then sent as it is.
fn with_file(zip: &[u8], name: &str, data: &[u8]) -> Option<Vec<u8>> {
    let end = zip.len().checked_sub(22)?;
    let u16_at = |at: usize| Some(u16::from_le_bytes(zip.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |at: usize| Some(u32::from_le_bytes(zip.get(at..at + 4)?.try_into().ok()?));
    let (count, size, start) = (u16_at(end + 10)?, u32_at(end + 12)?, u32_at(end + 16)?);
    let listed = start as usize..end;
    if u32_at(end)? != 0x0605_4B50 || u16_at(end + 20)? != 0 || (start as usize).checked_add(size as usize)? != end {
        return None;
    }
    let list = zip.get(listed)?;
    if list.windows(name.len()).any(|w| w == name.as_bytes()) {
        return None;
    }
    // What the file's own header and its line in the list both say, from the version needed on.
    let mut both = Vec::new();
    for v in [20u16, 0, 0, 0, 0] {
        both.extend_from_slice(&v.to_le_bytes());
    }
    for v in [crc32(data), data.len() as u32, data.len() as u32] {
        both.extend_from_slice(&v.to_le_bytes());
    }
    both.extend_from_slice(&(name.len() as u16).to_le_bytes());
    both.extend_from_slice(&[0; 2]);

    let mut out = zip[..start as usize].to_vec();
    out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
    out.extend_from_slice(&both);
    out.extend_from_slice(name.as_bytes());
    out.extend_from_slice(data);
    let list_at = u32::try_from(out.len()).ok()?;
    out.extend_from_slice(list);
    out.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&both);
    // No comment, the first disk, no attributes; then where its header is.
    out.extend_from_slice(&[0; 10]);
    out.extend_from_slice(&start.to_le_bytes());
    out.extend_from_slice(name.as_bytes());
    let list_size = u32::try_from(out.len()).ok()? - list_at;
    out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    for _ in 0..2 {
        out.extend_from_slice(&count.checked_add(1)?.to_le_bytes());
    }
    out.extend_from_slice(&list_size.to_le_bytes());
    out.extend_from_slice(&list_at.to_le_bytes());
    out.extend_from_slice(&[0; 2]);
    Some(out)
}

/// The files `zip` lists, each with its line in the list and where its own record begins, and where the list
/// begins. None where `zip` does not end as `larp.exe zip-logs` ends one.
fn listed(zip: &[u8]) -> Option<(Vec<(&str, std::ops::Range<usize>, usize)>, usize)> {
    let end = zip.len().checked_sub(22)?;
    let u16_at = |at: usize| Some(usize::from(u16::from_le_bytes(zip.get(at..at + 2)?.try_into().ok()?)));
    let u32_at = |at: usize| Some(u32::from_le_bytes(zip.get(at..at + 4)?.try_into().ok()?) as usize);
    let (count, size, start) = (u16_at(end + 10)?, u32_at(end + 12)?, u32_at(end + 16)?);
    if u32_at(end)? != 0x0605_4B50 || u16_at(end + 20)? != 0 || start.checked_add(size)? != end {
        return None;
    }
    let (mut files, mut at) = (Vec::new(), start);
    for _ in 0..count {
        let next = at + 46 + u16_at(at + 28)? + u16_at(at + 30)? + u16_at(at + 32)?;
        if u32_at(at)? != 0x0201_4B50 || next > end {
            return None;
        }
        let name = std::str::from_utf8(zip.get(at + 46..at + 46 + u16_at(at + 28)?)?).ok()?;
        files.push((name, at..next, u32_at(at + 42)?));
        at = next;
    }
    (at == end).then_some((files, start))
}

/// The zip `zip` without the files `left_out` says, the others as they were. None where it has none of them,
/// or is not a zip as [`listed`] reads one: it is then sent as it is.
fn without_files(zip: &[u8], left_out: &dyn Fn(&str) -> bool) -> Option<Vec<u8>> {
    let (files, start) = listed(zip)?;
    if !files.iter().any(|(name, ..)| left_out(name)) {
        return None;
    }
    // A file's record ends where the next one begins, or the list.
    let mut begins: Vec<usize> = files.iter().map(|f| f.2).collect();
    begins.sort_unstable();
    let (mut out, mut list, mut kept) = (Vec::new(), Vec::new(), 0u16);
    for (_, line, begin) in files.iter().filter(|(name, ..)| !left_out(name)) {
        let end = begins.iter().copied().find(|b| b > begin).unwrap_or(start);
        let at = u32::try_from(out.len()).ok()?;
        out.extend_from_slice(zip.get(*begin..end.min(start))?);
        let mut line = zip[line.clone()].to_vec();
        line[42..46].copy_from_slice(&at.to_le_bytes());
        list.extend_from_slice(&line);
        kept += 1;
    }
    let list_at = u32::try_from(out.len()).ok()?;
    out.extend_from_slice(&list);
    out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    for _ in 0..2 {
        out.extend_from_slice(&kept.to_le_bytes());
    }
    out.extend_from_slice(&u32::try_from(list.len()).ok()?.to_le_bytes());
    out.extend_from_slice(&list_at.to_le_bytes());
    out.extend_from_slice(&[0; 2]);
    Some(out)
}

/// The run whose old log `name` is in a zip (`logs/play-<run>.log`, kept after a bad ending, as its text or as
/// columns); none for any other file.
fn kept_run(name: &str) -> Option<&str> {
    let name = name.strip_suffix(".cols1").unwrap_or(name);
    name.strip_prefix("logs/play-")?.strip_suffix(".log").filter(|run| larp_core::runlog::valid(run))
}

/// The run `play.log` is of, as its start says it.
fn run_of(layer: &Layer) -> Option<String> {
    let head = log_head(layer)?;
    let run = head.lines().find_map(|line| line.strip_prefix("run: started "))?.split(',').next()?;
    larp_core::runlog::valid(run).then(|| run.to_owned())
}

/// The runs whose old logs are in the game's folder.
pub fn runs_on_disk(home: &Path) -> Vec<String> {
    let files = std::fs::read_dir(home.join("logs")).into_iter().flatten().flatten();
    files.filter_map(|f| kept_run(&format!("logs/{}", f.file_name().to_str()?)).map(str::to_owned)).collect()
}

/// How many runs are remembered as received, beside those whose logs are still there.
const RUNS_KEPT: usize = 10;

/// `before` (the `logs_runs` choice: runs whose logs the intake has, the newest last) with `runs` received now:
/// the last [`RUNS_KEPT`] of them, and any older one whose log is still `on_disk` and would go along again.
pub fn remembered(before: &str, runs: &[String], on_disk: &[String]) -> String {
    let mut all: Vec<&str> = before.split(',').filter(|run| larp_core::runlog::valid(run) && !runs.iter().any(|r| r == run)).collect();
    all.extend(runs.iter().map(String::as_str).filter(|run| larp_core::runlog::valid(run)));
    let old = all.len().saturating_sub(RUNS_KEPT);
    let kept: Vec<&str> = all.iter().enumerate().filter(|(i, run)| *i >= old || on_disk.iter().any(|r| r == *run)).map(|(_, run)| *run).collect();
    kept.join(",")
}

/// The summary `summary` with `fact` in it as true; as it was where it is none, or would be too large with it.
fn with_fact(summary: &str, fact: &str) -> String {
    let Ok(serde_json::Value::Object(mut facts)) = serde_json::from_str(summary) else { return summary.to_owned() };
    facts.insert(fact.to_owned(), true.into());
    Some(serde_json::Value::Object(facts).to_string()).filter(|with| with.len() <= crate::summary::MOST).unwrap_or_else(|| summary.to_owned())
}

/// The summary of the session's log ([`crate::summary`]), read at background priority, for the processor and
/// the disk: none where there is no log, or `stop` was set meanwhile.
fn summary_of(layer: &Layer, reason: Reason, about: &About, stop: &AtomicBool) -> Option<String> {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_MODE_BACKGROUND_END};
    let log = std::fs::File::open(layer.home.join("logs").join("play.log")).ok()?;
    let titles: Vec<_> = std::fs::read_dir(layer.home.join("data")).ok().into_iter().flatten().flatten().map(|title| title.path()).collect();
    let texts = |name: &str| titles.iter().filter_map(|title| crate::services::log_tail(&title.join(name), 8 << 20)).collect::<Vec<_>>();
    let (settings, crashes) = (texts("settings.ini").into_iter().next().unwrap_or_default(), texts("crashes.log").join("\n\n"));
    let given = crate::summary::Given { reason: reason.word(), ended: about.ended.word(), system: &header_safe(&about.system), preset: about.presets.in_use, preset_ratings: about.presets.ratings, preset_kept: about.presets.kept, preset_first_change: about.presets.first_change.as_ref().map(|(key, minutes)| (key.as_str(), *minutes)), waited_min: Some((crate::paths::unix_now() - about.log_time).div_euclid(60)), pc: &about.pc, settings: &settings, crashes: &crashes };
    // SAFETY: this thread's own handle, which needs no closing; the mode is ended on the same thread.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) };
    let summary = crate::summary::of(&mut std::io::BufReader::with_capacity(1 << 16, log), &given, &crate::summary::Names::of_this_pc(), &|| stop.load(Ordering::Relaxed));
    // SAFETY: as above.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END) };
    summary
}

/// The CRC-32 a zip keeps of each file.
pub(crate) fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |crc, &b| (0..8).fold(crc ^ u32::from(b), |c, _| if c & 1 == 1 { c >> 1 ^ 0xEDB8_8320 } else { c >> 1 }))
}

/// The one name an upload's zip has in `logs`: a launcher closed in the middle of an upload
/// leaves at most this one file, written over by the next upload.
pub const UPLOAD_ZIP: &str = "larp-logs-upload.zip";

/// The log is another session's by now than the one that was to be sent ([`send`]).
#[derive(Debug)]
pub struct Another;

impl std::fmt::Display for Another {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the log is another session's by now")
    }
}

impl std::error::Error for Another {}

/// How an upload ended without failing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sent {
    /// The intake has the zip, with the logs of these runs in it (see [`remembered`]).
    Received(Vec<String>),
    /// It does not need this one: the session is done all the same, and not offered again.
    NotWanted,
    /// Nothing was sent and the session stays unsent: not to be asked about again for this many minutes.
    Later(u32),
    /// No logs are taken for now: nothing was sent or made, and the session stays unsent.
    Closed,
}

/// The most minutes a [`Sent::Later`] holds uploads off: a week, whatever the answer says.
pub const LATER_MOST: u32 = 7 * 24 * 60;

/// Which logs the notice page says are wanted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wanted {
    All,
    Crashes,
    None,
}

/// `https://host/` of the notice page `page`: the only start an address may have to be asked or sent to,
/// so that a tampered answer sends no log elsewhere. None for a page that is not `https` or names no
/// host with a path after it.
fn origin(page: &str) -> Option<&str> {
    let rest = page.strip_prefix("https://")?;
    let host = rest.find('/').filter(|&at| at > 0 && !rest[..at].contains(['@', '?', '#']))?;
    Some(&page[..="https://".len() + host])
}

/// Whether `address` may be asked or sent to: it starts with `origin`, slash and all, and has nothing a
/// header or another host could hide in.
fn allowed(address: &str, origin: &str) -> bool {
    address.starts_with(origin) && address.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'\\' | b'@'))
}

/// What the notice page says: where to ask, and which logs are wanted. Fields not known are passed over;
/// anything else than this is an error, and nothing is sent.
fn notice(text: &str, origin: &str) -> Result<(String, Wanted)> {
    let page: serde_json::Value = serde_json::from_str(text).ok().context("the notice page is not as expected")?;
    let wanted = match page.get("logs").and_then(|v| v.as_str()) {
        Some("all") => Wanted::All,
        Some("crashes") => Wanted::Crashes,
        Some("none") => Wanted::None,
        _ => bail!("the notice page is not as expected"),
    };
    let ask = page.get("ask").and_then(|v| v.as_str()).filter(|a| allowed(a, origin)).context("the notice page names no address to ask at")?;
    Ok((ask.to_owned(), wanted))
}

/// What was answered to the question: `Ok(Some(to))` to send the zip to `to` now, or how it ends without.
fn answer(status: u32, text: &str, origin: &str) -> Result<std::result::Result<String, Sent>> {
    ensure!(status == 200, "the log intake answered {status}");
    let said: serde_json::Value = serde_json::from_str(text).ok().context("the log intake's answer is not as expected")?;
    Ok(match said.get("send").and_then(|v| v.as_str()) {
        Some("yes") => Ok(said.get("to").and_then(|v| v.as_str()).filter(|to| allowed(to, origin)).context("the log intake named no address to send to")?.to_owned()),
        Some("no") => Err(Sent::NotWanted),
        Some("later") => {
            let minutes = said.get("minutes").and_then(serde_json::Value::as_u64).context("the log intake's answer is not as expected")?;
            Err(Sent::Later(minutes.clamp(1, u64::from(LATER_MOST)) as u32))
        }
        _ => bail!("the log intake's answer is not as expected"),
    })
}

/// A request as [`larp_net::send_until`] makes one: the address, the verb, the headers and the body; the
/// answer's status and text.
type Net<'a> = &'a dyn Fn(&str, &str, &[(&str, &str)], &[u8]) -> Result<(u32, String)>;

/// Sends `session` (see [`session`]), or fails as [`Another`], in three steps: the notice page is read
/// (whether logs are wanted, and where to ask), the zip is made and asked about there, with the log's
/// summary ([`crate::summary`], which is in the zip too), and it is sent to the address answered, which takes
/// it once. An old log the intake has already is left out of the zip ([`About::received`]). All three on the notice page's host only, with no redirect
/// followed. The zip is removed from `logs` whether the intake took it or not (a failed upload is made
/// again from the logs). `stop` set (PLAY was pressed) ends it at once, at each step: nothing more is
/// read, made, asked or sent after that.
pub fn send(layer: &Layer, session: &str, install: &str, reason: Reason, about: &About, stop: &AtomicBool) -> Result<Sent> {
    let page = URL.context("no log intake in this build")?;
    ensure!(valid_id(install), "no install id");
    // What failed is not said with its address: an error may end in a log, and logs get posted.
    let net = |url: &str, verb: &str, headers: &[(&str, &str)], body: &[u8]| {
        larp_net::send_until(url, verb, headers, body, &|| stop.load(Ordering::Relaxed)).map_err(|_| anyhow::anyhow!("the log intake did not answer"))
    };
    let pack = pack_of(reason, about.ended);
    // (The intake itself gets the zip it has always got, its logs as text.)
    let make = || if straight(page) { crate::services::make_log_zip(layer).map(|zip| (zip, false)) } else { crate::services::make_upload_zip(layer, pack, &about.received) };
    send_by(layer, session, page, install, reason, about, stop, &make, &|| summary_of(layer, reason, about, stop), &net)
}

/// Thinned only where the game ended in order: before a crash or a freeze every line is wanted, and what was learned of
/// lost cards with it. (A log that just stops is a freeze, as far as its files tell.)
fn pack_of(reason: Reason, ended: Ended) -> crate::services::Pack {
    use crate::services::Pack;
    match (reason, ended) {
        (_, Ended::Crashed | Ended::Stopped) => Pack::Crash,
        (Reason::Session, Ended::Closed) => Pack::Thin,
        _ => Pack::Whole,
    }
}

/// [`send`] with the address of the intake or of a notice page and its steps given: `make` makes the zip (and says whether a log in it
/// could not go as columns), `sum` the summary, `net` asks and sends.
#[allow(clippy::too_many_arguments)]
fn send_by(layer: &Layer, wanted: &str, page: &str, install: &str, reason: Reason, about: &About, stop: &AtomicBool, make: &dyn Fn() -> Option<(std::path::PathBuf, bool)>, sum: &dyn Fn() -> Option<String>, net: Net) -> Result<Sent> {
    let still = || -> Result<()> {
        ensure!(!stop.load(Ordering::Relaxed), "stopped");
        if session(layer).as_deref() == Some(wanted) { Ok(()) } else { Err(Another.into()) }
    };
    let origin = origin(page).context("no log intake in this build")?;
    still()?;
    // Where to ask; none at an intake that is sent to without.
    let ask = if straight(page) {
        None
    } else {
        // Read each time: a copy kept could name an address that is gone.
        let (status, text) = net(page, "GET", &[], &[])?;
        ensure!(status == 200, "the notice page answered {status}");
        let (ask, logs) = notice(&text, origin)?;
        match (logs, reason) {
            (Wanted::None, _) => return Ok(Sent::Closed),
            (Wanted::Crashes, Reason::Session) => return Ok(Sent::NotWanted),
            (Wanted::All, _) | (Wanted::Crashes, Reason::Crash) => {}
        }
        still()?;
        Some(ask)
    };
    // Without one (no log to read, or too large a one) the zip goes all the same.
    let summary = sum().filter(|s| s.len() <= crate::summary::MOST).unwrap_or_default();
    let run = run_of(layer);
    still()?;
    let (made, not_columns) = make().context("no zip was made")?;
    // Said in the summary, so that a mistake in the columns is heard of.
    let summary = if not_columns { with_fact(&summary, "cols_failed") } else { summary };
    let zip = made.with_file_name(UPLOAD_ZIP);
    let zip = if std::fs::rename(&made, &zip).is_ok() { zip } else { made };
    // Read before the last look, and these bytes sent: another launcher may put its own zip there.
    let bytes = std::fs::read(&zip).with_context(|| format!("reading {}", zip.display()));
    let _ = std::fs::remove_file(&zip);
    let bytes = bytes?;
    let bytes = without_files(&bytes, &|name| kept_run(name).is_some_and(|run| about.received.iter().any(|r| r == run))).unwrap_or(bytes);
    let runs: Vec<String> = listed(&bytes).map(|(files, _)| files.iter().filter_map(|(name, ..)| kept_run(name)).map(str::to_owned).collect()).unwrap_or_default();
    let runs: Vec<String> = runs.into_iter().chain(run).collect();
    let bytes = if summary.is_empty() { bytes } else { with_file(&bytes, crate::summary::NAME, summary.as_bytes()).unwrap_or(bytes) };
    let bytes = with_file(&bytes, ABOUT, about_text(reason, about).as_bytes()).unwrap_or(bytes);
    still()?;

    let size = bytes.len().to_string();
    let said = [
        ("X-Install-Id", install),
        ("X-Reason", reason.word()),
        ("X-Launcher-Version", about.launcher.as_str()),
        ("X-Larp-Version", about.game.as_str()),
        ("X-Card", about.card.as_str()),
        ("X-System", about.system.as_str()),
    ]
    .map(|(name, value)| (name, header_safe(value)));
    let said = || said.iter().map(|(n, v)| (*n, v.as_str()));
    // The summary goes with the question, so that a session that is turned down is still counted.
    let json = (!summary.is_empty()).then_some(("Content-Type", "application/json"));
    let to = match &ask {
        None => page.to_owned(),
        Some(ask) => {
            let (status, text) = net(ask, "POST", &json.into_iter().chain(said()).chain([("X-Size", size.as_str())]).collect::<Vec<_>>(), summary.as_bytes())?;
            match answer(status, &text, origin)? {
                Ok(to) => to,
                Err(ended) => return Ok(ended),
            }
        }
    };
    still()?;
    let (status, _) = net(&to, "POST", &[("Content-Type", "application/zip")].into_iter().chain(said()).collect::<Vec<_>>(), &bytes)?;
    match status {
        201 => Ok(Sent::Received(runs)),
        // The address was used, which it is only once the zip has arrived (a first try cut off after that).
        409 if ask.is_some() => Ok(Sent::Received(runs)),
        _ => bail!("the log intake answered {status}"),
    }
}

/// `value` as a header may carry it: printable ASCII, at most 160 characters.
fn header_safe(value: &str) -> String {
    printable(value, 160)
}

fn printable(value: &str, most: usize) -> String {
    value.chars().filter(|c| (' '..='~').contains(c)).take(most).collect::<String>().trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_card_is_sent_as_a_session_and_not_as_a_crash() {
        let home = std::env::temp_dir().join(format!("larp-refused-{}", std::process::id()));
        std::fs::create_dir_all(home.join("logs")).unwrap();
        std::fs::create_dir_all(home.join("data").join("7952987A")).unwrap();
        let layer = Layer { exe: home.join("bin").join("larp.exe"), bin: home.join("bin"), replace: None, home: home.clone() };
        let now = crate::paths::unix_now();
        std::fs::write(home.join("data").join("7952987A").join("crashes.log"), format!("unix time {now}, process 1\nlarp: LumeGX cannot use this PC's graphics.\n\n")).unwrap();
        let play = |line: &str| std::fs::write(home.join("logs").join("play.log"), format!("2026-01-01T00:00:00.0Z  INFO start\n{line}\n")).unwrap();
        play("2026-01-01T00:00:01.0Z ERROR larp_gpu::host: host device: no D3D12 device; command lists will not run error=the host device has no D3D12 enhanced barriers");
        assert_eq!(unsent(&layer, 1).unwrap().1, Reason::Session);
        assert_eq!(ended(&layer, 1), Ended::Refused);
        play("2026-01-01T00:00:01.0Z  INFO larp_gpu::host: host device: selected high-performance adapter");
        assert_eq!(unsent(&layer, 1).unwrap().1, Reason::Crash, "any other failure stays one");
        assert_eq!(ended(&layer, 1), Ended::Crashed);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_session_is_sent_once_and_a_crash_after_the_last_send_counts() {
        assert_eq!(unsent_by(100, None, None, 0), Some((100, Reason::Session)), "never sent");
        assert_eq!(unsent_by(100, None, None, 100), None, "this log was sent");
        assert_eq!(unsent_by(90, None, None, 100), None, "an older log");
        assert_eq!(unsent_by(200, None, Some(150), 100), Some((200, Reason::Crash)), "a crash since");
        assert_eq!(unsent_by(200, None, Some(50), 100), Some((200, Reason::Session)), "the crash was already sent");
    }

    #[test]
    fn a_crash_counts_only_in_the_session_sent() {
        assert_eq!(unsent_by(200, Some(140), Some(150), 100), Some((200, Reason::Crash)), "in the session");
        assert_eq!(unsent_by(200, Some(140), Some(140), 100), Some((200, Reason::Crash)), "at its start");
        assert_eq!(unsent_by(200, Some(160), Some(150), 100), Some((200, Reason::Session)), "in an earlier one, not sent");
        assert_eq!(unsent_by(200, Some(160), Some(150), 0), Some((200, Reason::Session)), "an old crash at the first send");
        assert_eq!(unsent_by(200, Some(140), Some(50), 100), Some((200, Reason::Session)), "the crash was already sent");
    }

    /// The intake gets one request, as the launchers before this one made it, and nothing is asked first.
    #[test]
    fn the_intake_is_sent_the_zip_straight_away() {
        const INTAKE: &str = "https://logs.test/v1/logs";
        assert!(straight(INTAKE) && !straight(PAGE));
        let (layer, session) = a_session("straight");
        for (status, received) in [(201, true), (409, false), (413, false), (405, false)] {
            let asked = std::cell::RefCell::new(Vec::new());
            let net = |url: &str, verb: &str, headers: &[(&str, &str)], body: &[u8]| {
                let named: Vec<String> = headers.iter().map(|(n, _)| (*n).to_owned()).collect();
                asked.borrow_mut().push((url.to_owned(), verb.to_owned(), named, body.len()));
                Ok((status, String::new()))
            };
            let make = || {
                let empty = [&0x0605_4B50u32.to_le_bytes()[..], &[0; 18]].concat();
                let zip = layer.home.join("logs").join("larp-logs-1.zip");
                std::fs::write(&zip, with_file(&empty, "logs/play.log", b"a line\n").unwrap()).unwrap();
                Some((zip, false))
            };
            let done = send_by(&layer, &session, INTAKE, ID, Reason::Session, &an_about(), &AtomicBool::new(false), &make, &|| None, &net);
            assert_eq!(matches!(done, Ok(Sent::Received(_))), received, "{status}");
            let asked = asked.into_inner();
            assert_eq!(asked.len(), 1);
            let (url, verb, headers, bytes) = &asked[0];
            assert_eq!((url.as_str(), verb.as_str()), (INTAKE, "POST"));
            assert_eq!(headers[..], ["Content-Type", "X-Install-Id", "X-Reason", "X-Launcher-Version", "X-Larp-Version", "X-Card", "X-System"]);
            assert!(*bytes > 0);
        }
        let _ = std::fs::remove_dir_all(&layer.home);
    }

    /// The log is looked at before the zip is made and again before it is sent, to less than a second.
    #[test]
    fn only_the_session_that_was_meant_is_sent() {
        use std::cell::Cell;
        let home = std::env::temp_dir().join(format!("larp-same-session-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let logs = home.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let layer = Layer { exe: home.join("larp.exe"), bin: home.join("bin"), replace: None, home: home.clone() };
        let write = |text: &str| std::fs::write(logs.join("play.log"), text).unwrap();
        // (Two starts in one second.)
        let (a, b) = ("LumeGX\n\u{1b}[2m2026-12-27T20:00:01.100000Z\u{1b}[0m INFO a\n", "LumeGX\n\u{1b}[2m2026-12-27T20:00:01.100001Z\u{1b}[0m INFO b\n");
        write(a);
        let wanted = session(&layer).unwrap();
        assert_eq!(wanted, "2026-12-27T20:00:01.100000Z");
        write(&format!("{a}more of it\n"));
        assert_eq!(session(&layer).as_deref(), Some(&wanted[..]), "it goes on: the same");
        let (made, posted) = (Cell::new(0), Cell::new(0));
        // `at`: when the next session begins, 0 before the zip, 1 while it is made, 2 not at all.
        for (at, zips, posts) in [(0, 0, 0), (1, 1, 0), (2, 2, 1)] {
            write(if at == 0 { b } else { a });
            let make = || {
                made.set(made.get() + 1);
                if at == 1 {
                    write(b);
                }
                let zip = logs.join("larp-logs-1.zip");
                std::fs::write(&zip, "zip").unwrap();
                Some((zip, false))
            };
            let intake = Intake::open();
            let done = send_by(&layer, &wanted, PAGE, ID, Reason::Session, &an_about(), &AtomicBool::new(false), &make, &|| None, &|u, v, h, b| intake.net(u, v, h, b));
            if let Some(zip) = intake.zip() {
                assert_eq!(zip, b"zip", "what was read before the last look");
                posted.set(posted.get() + 1);
            }
            assert_eq!(done.is_ok(), at == 2);
            assert!(done.err().is_none_or(|e| e.is::<Another>()));
            assert_eq!((made.get(), posted.get()), (zips, posts), "{at}");
            assert_eq!(std::fs::read_dir(&logs).unwrap().count(), 1, "no zip is left");
        }
        // A new log with nothing dated yet, or none: not that session.
        for text in ["", "LumeGX\n"] {
            write(text);
            assert_ne!(session(&layer).as_deref(), Some(&wanted[..]));
        }
        std::fs::remove_file(logs.join("play.log")).unwrap();
        assert!(session(&layer).is_none());
        let _ = std::fs::remove_dir_all(&home);
    }

    const PAGE: &str = "https://logs.test/notice.json";
    const ASK: &str = "https://logs.test/ask";
    const TO: &str = "https://logs.test/to/once";
    const ID: &str = "0123456789abcdef0123456789abcdef";
    const SUMMARY: &str = r#"{"v":1,"run":"20261227-200001"}"#;

    /// A log intake for a test: what it answers at each of its three addresses, and every request made of it
    /// (address, verb, headers, body). `at` is called with each request's number before it is answered.
    struct Intake {
        notice: (u32, String),
        ask: (u32, String),
        to: u32,
        at: Box<dyn Fn(usize)>,
        asked: std::cell::RefCell<Vec<(String, String, Vec<(String, String)>, Vec<u8>)>>,
    }

    impl Intake {
        /// One that wants all logs and takes the zip.
        fn open() -> Intake {
            Intake::saying(&format!(r#"{{"ask":"{ASK}","logs":"all"}}"#), &format!(r#"{{"send":"yes","to":"{TO}","seconds":900}}"#))
        }

        fn saying(notice: &str, ask: &str) -> Intake {
            Intake { notice: (200, notice.to_owned()), ask: (200, ask.to_owned()), to: 201, at: Box::new(|_| ()), asked: Default::default() }
        }

        fn net(&self, url: &str, verb: &str, headers: &[(&str, &str)], body: &[u8]) -> Result<(u32, String)> {
            (self.at)(self.asked.borrow().len());
            self.asked.borrow_mut().push((url.to_owned(), verb.to_owned(), headers.iter().map(|(n, v)| ((*n).to_owned(), (*v).to_owned())).collect(), body.to_vec()));
            assert!([PAGE, ASK, TO].contains(&url), "nothing is asked of {url}");
            Ok(if url == PAGE { self.notice.clone() } else if url == ASK { self.ask.clone() } else { (self.to, String::new()) })
        }

        /// How many requests were made.
        fn count(&self) -> usize {
            self.asked.borrow().len()
        }

        /// The zip sent, if one was.
        fn zip(&self) -> Option<Vec<u8>> {
            self.asked.borrow().iter().find(|r| r.0 == TO).map(|r| r.3.clone())
        }
    }

    /// A game folder with a session's log, and that session.
    fn a_session(name: &str) -> (Layer, String) {
        let home = std::env::temp_dir().join(format!("larp-intake-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("logs")).unwrap();
        std::fs::write(home.join("logs").join("play.log"), "2026-12-27T20:00:01.100000Z  INFO larp: began\n").unwrap();
        let layer = Layer { exe: home.join("larp.exe"), bin: home.join("bin"), replace: None, home };
        let session = session(&layer).unwrap();
        (layer, session)
    }

    /// [`send_by`] to `intake`, with a zip of one file; how it ended, and how many zips were made.
    fn try_send(layer: &Layer, session: &str, intake: &Intake, reason: Reason, stop: &AtomicBool, making: &dyn Fn()) -> (Result<Sent>, usize) {
        let made = std::cell::Cell::new(0);
        let make = || {
            made.set(made.get() + 1);
            making();
            let empty = [&0x0605_4B50u32.to_le_bytes()[..], &[0; 18]].concat();
            let zip = layer.home.join("logs").join("larp-logs-1.zip");
            std::fs::write(&zip, with_file(&empty, "logs/play.log", b"a line\n").unwrap()).unwrap();
            Some((zip, false))
        };
        let done = send_by(layer, session, PAGE, ID, reason, &an_about(), stop, &make, &|| Some(SUMMARY.to_owned()), &|u, v, h, b| intake.net(u, v, h, b));
        assert_eq!(std::fs::read_dir(layer.home.join("logs")).unwrap().count(), 1, "no zip is left");
        (done, made.get())
    }

    #[test]
    fn the_notice_page_is_read_then_asked_then_the_zip_is_sent() {
        let (layer, session) = a_session("steps");
        let intake = Intake::open();
        let (done, made) = try_send(&layer, &session, &intake, Reason::Crash, &AtomicBool::new(false), &|| ());
        assert_eq!((done.unwrap(), made), (Sent::Received(Vec::new()), 1));
        let asked = intake.asked.borrow();
        assert_eq!(asked.iter().map(|r| (r.0.as_str(), r.1.as_str())).collect::<Vec<_>>(), [(PAGE, "GET"), (ASK, "POST"), (TO, "POST")]);
        assert!(asked[0].2.is_empty() && asked[0].3.is_empty(), "nothing of the PC goes to the notice page");
        assert_eq!(asked[1].3, SUMMARY.as_bytes(), "the summary goes with the question");
        let said = |of: usize, name: &str| asked[of].2.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone());
        let zip = &asked[2].3;
        assert!(zip.windows(ABOUT.len()).any(|w| w == ABOUT.as_bytes()), "asked about once it is whole");
        assert_eq!(said(1, "X-Size"), Some(zip.len().to_string()), "its size to the byte");
        assert_eq!(said(1, "Content-Type").as_deref(), Some("application/json"));
        assert_eq!(said(2, "Content-Type").as_deref(), Some("application/zip"));
        // In the zip too, as it was asked with.
        let (files, _) = listed(zip).unwrap();
        assert_eq!(files.iter().map(|f| f.0).collect::<Vec<_>>(), ["logs/play.log", crate::summary::NAME, ABOUT]);
        let at = zip.windows(SUMMARY.len()).position(|w| w == SUMMARY.as_bytes()).expect("stored as it is");
        assert!(at > files[1].2 && at < files[2].2);
        assert_eq!(said(2, "X-Size"), None);
        for of in [1, 2] {
            assert_eq!(said(of, "X-Install-Id").as_deref(), Some(ID));
            assert_eq!(said(of, "X-Reason").as_deref(), Some("crash"));
            assert_eq!(said(of, "X-Larp-Version").as_deref(), Some("1.0.11"));
            assert_eq!(said(of, "X-Launcher-Version").as_deref(), Some("3.1.2"));
            assert_eq!(said(of, "X-Card").as_deref(), Some("AMD Radeon RX 5700 XT, 8 GB"));
            assert_eq!(said(of, "X-System").as_deref(), Some("AMD Ryzen 7 5800X, 32 GB,Windows 10 Pro 21H2 (19044)"));
        }
        let _ = std::fs::remove_dir_all(&layer.home);
    }

    /// Each word of the notice page and each answer to the question: how it ends, how many requests it
    /// took and whether a zip was made.
    #[test]
    fn each_word_and_each_answer_does_what_it_says() {
        let (layer, session) = a_session("words");
        let yes = format!(r#"{{"send":"yes","to":"{TO}","seconds":900}}"#);
        let page = |logs: &str| format!(r#"{{"ask":"{ASK}","logs":"{logs}","new":[1,2]}}"#);
        let go = |intake: &Intake, reason| {
            let (done, made) = try_send(&layer, &session, intake, reason, &AtomicBool::new(false), &|| ());
            (done.ok(), intake.count(), made)
        };
        for reason in [Reason::Session, Reason::Crash] {
            assert_eq!(go(&Intake::saying(&page("all"), &yes), reason), (Some(Sent::Received(Vec::new())), 3, 1), "a field not known is passed over");
            assert_eq!(go(&Intake::saying(&page("none"), &yes), reason), (Some(Sent::Closed), 1, 0));
            // Not the page: nothing is asked or made.
            for not in [page("some"), page(""), format!(r#"{{"ask":"{ASK}"}}"#), r#"{"logs":"all"}"#.to_owned(), "<html>".to_owned(), String::new()] {
                assert_eq!(go(&Intake::saying(&not, &yes), reason), (None, 1, 0), "{not}");
            }
            for status in [204, 301, 302, 404, 500] {
                let moved = Intake { notice: (status, page("all")), ..Intake::open() };
                assert_eq!(go(&moved, reason), (None, 1, 0), "{status}");
            }
            assert_eq!(go(&Intake::saying(&page("all"), r#"{"send":"no"}"#), reason), (Some(Sent::NotWanted), 2, 1));
            assert_eq!(go(&Intake::saying(&page("all"), r#"{"send":"later","minutes":60}"#), reason), (Some(Sent::Later(60)), 2, 1));
            assert_eq!(go(&Intake::saying(&page("all"), r#"{"send":"later","minutes":99999999}"#), reason), (Some(Sent::Later(LATER_MOST)), 2, 1));
            for not in [r#"{"send":"later"}"#, r#"{"send":"yes"}"#, r#"{"send":"maybe"}"#, "{}", "yes", ""] {
                assert_eq!(go(&Intake::saying(&page("all"), not), reason), (None, 2, 1), "{not}");
            }
            for status in [201, 302, 403, 500] {
                let other = Intake { ask: (status, yes.clone()), ..Intake::open() };
                assert_eq!(go(&other, reason), (None, 2, 1), "{status}");
            }
            // The zip's own answer: an address already used has it.
            for (status, done) in [(201, Some(Sent::Received(Vec::new()))), (409, Some(Sent::Received(Vec::new()))), (200, None), (302, None), (413, None), (500, None)] {
                assert_eq!(go(&Intake { to: status, ..Intake::open() }, reason), (done, 3, 1), "{status}");
            }
        }
        assert_eq!(go(&Intake::saying(&page("crashes"), &yes), Reason::Crash), (Some(Sent::Received(Vec::new())), 3, 1));
        assert_eq!(go(&Intake::saying(&page("crashes"), &yes), Reason::Session), (Some(Sent::NotWanted), 1, 0), "done, with nothing made or asked");
        let _ = std::fs::remove_dir_all(&layer.home);
    }

    #[test]
    fn nothing_is_asked_or_sent_on_another_host() {
        assert_eq!(origin(PAGE), Some("https://logs.test/"));
        assert_eq!(origin("https://logs.test:8443/a/b"), Some("https://logs.test:8443/"));
        for not in ["http://logs.test/notice.json", "https://logs.test", "https:///notice.json", "https://user@logs.test/notice.json", "https://logs.test?x=/", "logs.test/notice.json", ""] {
            assert_eq!(origin(not), None, "{not}");
        }
        let (layer, session) = a_session("hosts");
        let others = [
            "http://logs.test/ask",
            "https://logs.test.example.com/ask",
            "https://logs.test",
            "https://logs.test:444/ask",
            "https://logs.test@other.example/ask",
            "https://other.example/https://logs.test/",
            "HTTPS://LOGS.TEST/ask",
            " https://logs.test/ask",
            "https://logs.test/ask\r\nX-More: 1",
            "https://logs.test/\\@other.example/ask",
            "//logs.test/ask",
            "/ask",
            "",
        ];
        for other in others {
            let other = serde_json::Value::from(other).to_string();
            let asks = Intake::saying(&format!(r#"{{"ask":{other},"logs":"all"}}"#), "");
            let (done, made) = try_send(&layer, &session, &asks, Reason::Crash, &AtomicBool::new(false), &|| ());
            assert!(done.is_err() && asks.count() == 1 && made == 0, "asked at {other}");
            let sends = Intake::saying(&format!(r#"{{"ask":"{ASK}","logs":"all"}}"#), &format!(r#"{{"send":"yes","to":{other}}}"#));
            let (done, _) = try_send(&layer, &session, &sends, Reason::Crash, &AtomicBool::new(false), &|| ());
            assert!(done.is_err() && sends.count() == 2 && sends.zip().is_none(), "sent to {other}");
        }
        // A notice page that is not https, or is no page, is not read at all.
        for page in ["http://logs.test/notice.json", "https://logs.test"] {
            let intake = Intake::open();
            let done = send_by(&layer, &session, page, ID, Reason::Crash, &an_about(), &AtomicBool::new(false), &|| None, &|| None, &|u, v, h, b| intake.net(u, v, h, b));
            assert!(done.is_err() && intake.count() == 0, "{page}");
        }
        let _ = std::fs::remove_dir_all(&layer.home);
    }

    /// PLAY (`stop`) before anything, while the notice page is read, while the zip is made and between asking
    /// and sending: nothing after it.
    #[test]
    fn play_stops_it_at_each_step() {
        use std::sync::Arc;
        let (layer, session) = a_session("stop");
        // (When it is pressed: before request `at`, or while the zip is made; the requests made by the end, and the zips.)
        for (at, making, requests, zips) in [(Some(0), false, 1, 0), (None, true, 1, 1), (Some(1), false, 2, 1)] {
            let stop = Arc::new(AtomicBool::new(false));
            let pressed = stop.clone();
            let intake = Intake { at: Box::new(move |n| if Some(n) == at { pressed.store(true, Ordering::Relaxed) }), ..Intake::open() };
            let (done, made) = try_send(&layer, &session, &intake, Reason::Crash, &stop, &|| if making { stop.store(true, Ordering::Relaxed) });
            assert!(done.is_err_and(|e| !e.is::<Another>()), "{at:?}");
            assert_eq!((intake.count(), made), (requests, zips), "{at:?}");
            assert!(intake.zip().is_none(), "{at:?}");
        }
        let intake = Intake::open();
        let (done, made) = try_send(&layer, &session, &intake, Reason::Crash, &AtomicBool::new(true), &|| ());
        assert!(done.is_err() && intake.count() == 0 && made == 0, "pressed before: not even the notice page");
        let _ = std::fs::remove_dir_all(&layer.home);
    }

    /// The host does not answer: a failure that names no address, and nothing made.
    #[test]
    fn an_intake_that_does_not_answer_is_a_failure_with_no_address_in_it() {
        let (layer, session) = a_session("down");
        let down = |_: &str, _: &str, _: &[(&str, &str)], _: &[u8]| -> Result<(u32, String)> { bail!("the log intake did not answer") };
        let done = send_by(&layer, &session, PAGE, ID, Reason::Session, &an_about(), &AtomicBool::new(false), &|| panic!("no zip without the notice page"), &|| panic!("nor a summary"), &down);
        assert!(!format!("{:#}", done.unwrap_err()).contains("logs.test"));
        for intake in [Intake { notice: (500, String::new()), ..Intake::open() }, Intake { ask: (500, String::new()), ..Intake::open() }, Intake { to: 500, ..Intake::open() }, Intake::saying("{}", "")] {
            let said = format!("{:#}", try_send(&layer, &session, &intake, Reason::Session, &AtomicBool::new(false), &|| ()).0.unwrap_err());
            assert!(!said.contains("logs.test") && !said.contains("https"), "{said}");
        }
        let _ = std::fs::remove_dir_all(&layer.home);
    }

    /// An old log the intake has is not sent again; one it does not have, and this run's, are, and are what is
    /// remembered once the zip is received. Nothing is remembered of an upload that was stopped or failed.
    #[test]
    fn an_old_log_already_received_is_left_out() {
        let (layer, _) = a_session("old");
        let (had, new, this) = ("20261225-201010", "20261225-234057", "20261227-200001");
        std::fs::write(layer.home.join("logs").join("play.log"), format!("run: started {this}, LumeGX 1.0.17 (commit 0123456789ab)\n2026-12-27T20:00:01.100000Z  INFO larp: began\n")).unwrap();
        let session = session(&layer).unwrap();
        let files = [("logs/play.log".to_owned(), "this run".to_owned()), (format!("logs/play-{had}.log"), "had ".repeat(300)), (format!("logs/play-{new}.log"), "new".to_owned()), ("logs/play-notes.log".to_owned(), "not a run's".to_owned())];
        let not_columns = std::cell::Cell::new(false);
        let make = || {
            let empty = [&0x0605_4B50u32.to_le_bytes()[..], &[0; 18]].concat();
            let zip = files.iter().fold(empty, |zip, (name, text)| with_file(&zip, name, text.as_bytes()).unwrap());
            let path = layer.home.join("logs").join("larp-logs-1.zip");
            std::fs::write(&path, zip).unwrap();
            Some((path, not_columns.get()))
        };
        let go = |received: &[&str], intake: &Intake, stop: bool| {
            let about = About { received: received.iter().map(|r| (*r).to_owned()).collect(), ..an_about() };
            let done = send_by(&layer, &session, PAGE, ID, Reason::Crash, &about, &AtomicBool::new(stop), &make, &|| None, &|u, v, h, b| intake.net(u, v, h, b));
            let names = intake.zip().map(|zip| listed(&zip).unwrap().0.iter().map(|f| f.0.to_owned()).collect::<Vec<_>>());
            (done.ok(), names)
        };
        let all = |but: &str| files.iter().map(|f| f.0.clone()).filter(|name| !name.contains(but)).chain([ABOUT.to_owned()]).collect::<Vec<_>>();
        let runs = |of: &[&str]| Some(Sent::Received(of.iter().map(|r| (*r).to_owned()).collect()));
        // Nothing received yet: all of it goes, and is what the intake then has.
        assert_eq!(go(&[], &Intake::open(), false), (runs(&[had, new, this]), Some(all("nothing"))));
        assert_eq!(remembered("", &[had.to_owned(), new.to_owned(), this.to_owned()], &[]), format!("{had},{new},{this}"));
        // The next upload: the one it has stays here.
        let intake = Intake::open();
        assert_eq!(go(&[had, this], &intake, false), (runs(&[new, this]), Some(all(had))));
        // (What is sent is still a zip Windows reads, with the others whole.)
        let path = layer.home.join("sent.zip");
        std::fs::write(&path, intake.zip().unwrap()).unwrap();
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        let read = crate::paths::quiet(Path::new(&system).join("System32").join("tar.exe")).arg("-xOf").arg(&path).arg(format!("logs/play-{new}.log")).arg("logs/play-notes.log").output().unwrap();
        assert!(read.status.success() && read.stdout == b"newnot a run's", "{}", String::from_utf8_lossy(&read.stderr));
        std::fs::remove_file(&path).unwrap();
        // Stopped, failed or not wanted: no run comes back to be remembered.
        assert_eq!(go(&[], &Intake::open(), true), (None, None));
        assert_eq!(go(&[], &Intake { to: 500, ..Intake::open() }, false), (None, Some(all("nothing"))));
        assert_eq!(go(&[], &Intake::saying(&format!(r#"{{"ask":"{ASK}","logs":"all"}}"#), r#"{"send":"no"}"#), false), (Some(Sent::NotWanted), None));
        // As columns an old log is the same run's: left out, or remembered, alike.
        assert_eq!((kept_run(&format!("logs/play-{had}.log.cols1")), kept_run("logs/play.log.cols1"), kept_run("logs/play-out.log")), (Some(had), None, None));
        // A log that could not go as columns is said in the summary, with the question and in the zip.
        not_columns.set(true);
        let intake = Intake::open();
        let done = send_by(&layer, &session, PAGE, ID, Reason::Crash, &an_about(), &AtomicBool::new(false), &make, &|| Some(SUMMARY.to_owned()), &|u, v, h, b| intake.net(u, v, h, b));
        let asked: serde_json::Value = serde_json::from_slice(&intake.asked.borrow()[1].3).unwrap();
        assert!(done.is_ok() && asked == serde_json::json!({"v": 1, "run": "20261227-200001", "cols_failed": true}), "{asked}");
        assert!(intake.zip().unwrap().windows(18).any(|w| w == b"\"cols_failed\":true"));
        not_columns.set(false);
        // The last ten runs are remembered, the newest last, each once.
        let many: Vec<String> = (10..25).map(|n| format!("20261201-0000{n}")).collect();
        let kept = remembered(&format!("{had},not-a-run,{}", many[0]), &many, &[]);
        assert_eq!(kept.split(',').collect::<Vec<_>>(), many[5..].iter().map(String::as_str).collect::<Vec<_>>());
        // An older one too, for as long as its log is in the folder.
        std::fs::create_dir_all(layer.home.join("logs")).unwrap();
        std::fs::write(layer.home.join("logs").join(format!("play-{had}.log")), "had").unwrap();
        std::fs::write(layer.home.join("logs").join("play-out.log"), "").unwrap();
        let there = runs_on_disk(&layer.home);
        assert!(there.iter().any(|r| r == had) && !there.iter().any(|r| r == "out"), "{there:?}");
        let mut kept = remembered("", &[had.to_owned()], &there);
        for run in &many {
            kept = remembered(&kept, std::slice::from_ref(run), &there);
        }
        assert!(kept.split(',').any(|r| r == had) && kept.split(',').count() == 11, "{kept}");
        std::fs::remove_file(layer.home.join("logs").join(format!("play-{had}.log"))).unwrap();
        assert!(!remembered(&kept, &[], &runs_on_disk(&layer.home)).contains(had));
        let _ = std::fs::remove_dir_all(&layer.home);
    }

    /// The summary of a real game folder, and how long it took: `LUMEGX_TEST_GAME` names the folder. Nothing is sent.
    #[test]
    #[ignore = "reads a game folder of this PC"]
    fn a_real_log_is_summed_up() {
        let home = std::path::PathBuf::from(std::env::var("LUMEGX_TEST_GAME").expect("LUMEGX_TEST_GAME"));
        let layer = Layer { exe: home.join("bin").join("larp.exe"), bin: home.join("bin"), replace: None, home };
        let began = std::time::Instant::now();
        let summary = summary_of(&layer, Reason::Session, &an_about(), &AtomicBool::new(false)).expect("a summary");
        println!("{} bytes of log in {:?}: {} bytes\n{summary}", std::fs::metadata(layer.home.join("logs").join("play.log")).unwrap().len(), began.elapsed(), summary.len());
        assert!(summary.len() <= crate::summary::MOST);
    }

    /// One real upload, as the test version the intake's side knows to leave out: `LUMEGX_TEST_PAGE` names the notice
    /// page and `LUMEGX_TEST_GAME` a game folder with a `larp.exe` and a log. Says each step's status, and no address.
    #[test]
    #[ignore = "sends a log to the intake"]
    fn a_real_upload_as_a_test_version() {
        let page = std::env::var("LUMEGX_TEST_PAGE").expect("LUMEGX_TEST_PAGE");
        let home = std::path::PathBuf::from(std::env::var("LUMEGX_TEST_GAME").expect("LUMEGX_TEST_GAME"));
        let layer = Layer { exe: home.join("bin").join("larp.exe"), bin: home.join("bin"), replace: None, home };
        let session = session(&layer).expect("a log");
        let about = About { game: "0.0.0-test".into(), launcher: "0.0.0-test".into(), ended: Ended::Closed, ..an_about() };
        let stop = AtomicBool::new(false);
        let net = |url: &str, verb: &str, headers: &[(&str, &str)], body: &[u8]| {
            // (Why it failed, for whoever runs this, with the address taken out of it.)
            let answer = larp_net::send_until(url, verb, headers, body, &|| false).map_err(|e| anyhow::anyhow!("{}", format!("{e:#}").replace(url, "<address>")));
            println!("{verb} with {} bytes: {}", body.len(), answer.as_ref().map_or_else(|e| e.to_string(), |(status, text)| format!("status {status}, {} bytes back", text.len())));
            answer
        };
        let make = || crate::services::make_upload_zip(&layer, crate::services::Pack::Thin, &about.received);
        let done = send_by(&layer, &session, &page, &new_install_id().unwrap(), Reason::Session, &about, &stop, &make, &|| summary_of(&layer, Reason::Session, &about, &stop), &net);
        println!("{done:?}");
        assert!(done.is_ok());
    }

    /// No address is written in the source: a build is given the notice page's, or has no automated logs.
    #[test]
    fn the_source_names_no_intake() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for file in std::fs::read_dir(&src).unwrap().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "rs")) {
            let text = std::fs::read_to_string(file.path()).unwrap();
            for word in [["workers", ".dev"].concat(), ["lumegx", ".com/"].concat()] {
                assert!(!text.contains(&word), "{} names {word}", file.path().display());
            }
        }
    }

    fn an_about() -> About {
        About {
            launcher: "3.1.2".into(),
            game: "1.0.11".into(),
            card: "AMD Radeon RX 5700 XT, 8 GB".into(),
            system: "AMD Ryzen 7 5800X, 32 GB,\r\nWindows 10 Pro 21H2 (19044)".into(),
            dlls: String::new(),
            ended: Ended::Stopped,
            presets: Presets { in_use: "custom", first: Some("balanced, 2026-12-29, 1.0.17".into()), changed: vec!["upscaler".into(), "draw_scale".into()], ratings: 8, kept: Some(false), first_change: Some(("upscaler".into(), 12)) },
            pc: serde_json::Map::new(),
            log_time: 0,
            received: Vec::new(),
        }
    }

    #[test]
    fn a_session_closed_crashed_or_just_stopped() {
        // 2026-12-22T14:25:54Z
        const AT: i64 = 1_797_949_554;
        let line = |said: &str| format!("\u{1b}[2m2026-12-22T14:25:54.222986Z\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m \u{1b}[2mlarp_hle::modules::lifecycle\u{1b}[0m\u{1b}[2m:\u{1b}[0m {said}\n");
        let playing = line("frame threads window: on");
        let closing = playing.clone() + &line("title: ending (suspended)") + &line("shader cache: the writer drained").repeat(2);
        let start = Some(AT - 600);
        assert_eq!(ended_by(&closing, start, None, 0), Ended::Closed);
        assert_eq!(ended_by(&playing, start, None, 0), Ended::Stopped, "the log just stops");
        assert_eq!(ended_by("", None, None, 0), Ended::Stopped);
        assert_eq!(ended_by(&playing, start, Some(AT), 0), Ended::Crashed);
        assert_eq!(ended_by(&playing, start, Some(AT - 601), 0), Ended::Stopped, "a crash of an earlier session");
        assert_eq!(ended_by(&playing, None, Some(AT - 601), AT - 601), Ended::Stopped, "a crash already sent");
        assert_eq!(ended_by(&closing, start, Some(AT - 300), 0), Ended::Closed, "a failure it lived through");
        assert_eq!(ended_by(&closing, start, Some(AT), 0), Ended::Closed, "in the same second");
        assert_eq!(ended_by(&closing, start, Some(AT + 2), 0), Ended::Crashed, "on its way out");
        // Windows was shut down with the game running; a crash in that session is how it ended all the same.
        let session = format!("{playing}2026-12-24T19:50:59.187053Z  INFO larp_hle::modules::lifecycle: window: Windows ends the session (shut down, restarted or signed out)\n");
        assert_eq!(ended_by(&session, start, None, 0), Ended::Session);
        assert_eq!(ended_by(&session, start, Some(AT - 300), 0), Ended::Crashed);
        assert_eq!(ended_by(&format!("{session}larp: host GPU failure: host GPU device removed\n"), start, None, 0), Ended::Stopped);
        // F10's restart: the first game ended, and the one after it was killed.
        assert_eq!(ended_by(&(closing + &playing.repeat(40)), start, None, 0), Ended::Stopped);
    }

    #[test]
    fn the_upload_says_what_it_is_of_a_line_each() {
        // As every launcher before wrote them: other tools read these lines.
        const BEFORE: &str = "LumeGX: 1.0.11\r\nLauncher: 3.1.2\r\nReason: crash\r\nEnded: stopped\r\nCard: AMD Radeon RX 5700 XT, 8 GB\r\n\
             System: AMD Ryzen 7 5800X, 32 GB,Windows 10 Pro 21H2 (19044)\r\n";
        const PRESETS: &str = "Preset: custom\r\nFirst preset: balanced, 2026-12-29, 1.0.17\r\nChanged since preset: upscaler, draw_scale\r\nRatings: 8\r\n";
        assert_eq!(about_text(Reason::Crash, &an_about()), format!("{BEFORE}{PRESETS}"));
        let none = About { presets: Presets { in_use: "kept from before", ratings: 8, ..Presets::default() }, ..an_about() };
        assert_eq!(about_text(Reason::Crash, &none), format!("{BEFORE}Preset: kept from before\r\nFirst preset: none\r\nChanged since preset: \r\nRatings: 8\r\n"));
        // The replaced DLLs, whole though several: names of our own tables and nothing of where they lie.
        use crate::deps::{Set, Swap, report_line};
        let swap = |files: &[&'static str], publisher| Swap { files: files.to_vec(), publisher };
        let all = [
            (Set::Fsr, swap(&["amd_fidelityfx_upscaler_dx12.dll", "amd_fidelityfx_framegeneration_dx12.dll"], false)),
            (Set::Dlss, swap(&["nvngx_dlss.dll", "nvngx_dlssg.dll", "nvngx_dlssd.dll"], true)),
        ];
        let with = About { dlls: report_line(&all), ..an_about() };
        let text = about_text(Reason::Crash, &with);
        let line = text.lines().find(|l| l.starts_with("DLLs: ")).unwrap();
        assert!(line.starts_with("DLLs: FSR: amd_fidelityfx_upscaler_dx12.dll, ") && line.ends_with("(another version from its maker)") && line.len() > 160, "{line}");
        assert!(!line.contains('\\') && !line.contains('/'));
        assert!(!about_text(Reason::Crash, &an_about()).contains("DLLs"));
    }

    /// An empty zip, then one file, then a second beside it: Windows' own `tar` reads each back.
    #[test]
    fn only_a_crash_or_a_freeze_takes_what_was_learned_along() {
        use crate::services::Pack;
        for (ended, session, crash) in [
            (Ended::Closed, Pack::Thin, Pack::Whole),
            (Ended::Crashed, Pack::Crash, Pack::Crash),
            (Ended::Stopped, Pack::Crash, Pack::Crash),
            (Ended::Session, Pack::Whole, Pack::Whole),
            (Ended::Refused, Pack::Whole, Pack::Whole),
        ] {
            assert_eq!((pack_of(Reason::Session, ended), pack_of(Reason::Crash, ended)), (session, crash), "{ended:?}");
        }
    }

    #[test]
    fn a_file_is_added_to_a_zip_and_the_others_stay() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926, "the CRC's own check value");
        let empty = [&0x0605_4B50u32.to_le_bytes()[..], &[0; 18]].concat();
        let log = b"INFO larp: a line\n".repeat(500);
        let one = with_file(&empty, "logs/play.log", &log).expect("a zip of one");
        let two = with_file(&one, ABOUT, b"LumeGX: 1.0.11\r\n").expect("a zip of two");
        let kept = one.len() - 22 - (46 + "logs/play.log".len());
        assert_eq!(two[..kept], one[..kept], "what was there is as it was");
        assert!(with_file(&two, ABOUT, b"again").is_none(), "it has one");
        assert!(with_file(&two[..two.len() - 1], "x", b"").is_none(), "cut short");
        assert!(with_file(b"", "x", b"").is_none());

        let path = std::env::temp_dir().join(format!("larp-about-{}.zip", std::process::id()));
        std::fs::write(&path, &two).unwrap();
        let tar = |args: &[&str]| {
            let system = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
            let out = crate::paths::quiet(Path::new(&system).join("System32").join("tar.exe")).arg(args[0]).arg(&path).args(&args[1..]).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            out.stdout
        };
        let names = String::from_utf8(tar(&["-tf"])).unwrap();
        assert_eq!(names.lines().map(str::trim).collect::<Vec<_>>(), ["logs/play.log", ABOUT]);
        assert_eq!(tar(&["-xOf", "logs/play.log"]), log);
        assert_eq!(tar(&["-xOf", ABOUT]), b"LumeGX: 1.0.11\r\n");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_log_line_gives_its_time() {
        assert_eq!(line_time("2026-12-22T08:27:21.790676Z  INFO larp::mods: mod loaded"), Some(1_797_928_041));
        assert_eq!(line_time("\u{1b}[2m2026-12-22T08:27:21.557257Z\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m"), Some(1_797_928_041));
        assert_eq!(line_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(line_time("2024-02-29T23:59:59Z"), Some(1_709_251_199));
        assert_eq!(line_time("[advisor] Desktop RAM is running at 2400 MT/s"), None);
        assert_eq!(line_time("Mod Kerosene loaded (D:\\Games\\mods\\Kerosene.asi)."), None);
        assert_eq!(line_time(""), None);
    }

    #[test]
    fn nothing_is_sent_before_a_yes() {
        let mut s = crate::settings::Settings::default();
        assert!(!answered(&s) && !may_send(&s), "never asked");
        // What an earlier build left: on by default, the card shown and closed unanswered.
        s.set("share_logs", "on");
        s.set("logs_notice", "shown");
        assert!(!answered(&s) && !may_send(&s), "shown is not answered");
        s.set("logs_notice", ANSWERED);
        assert!(may_send(&s), "yes");
        s.set("share_logs", "off");
        assert!(answered(&s) && !may_send(&s), "no");
    }

    #[test]
    fn install_ids_are_32_hex_and_random() {
        let a = new_install_id().expect("an id");
        let b = new_install_id().expect("an id");
        assert!(valid_id(&a) && valid_id(&b), "{a} {b}");
        assert_ne!(a, b);
        assert!(!valid_id("0123456789ABCDEF0123456789ABCDEF"), "upper case");
        assert!(!valid_id("../0123456789abcdef0123456789ab"), "not hex");
        assert!(!valid_id(""));
    }

    #[test]
    fn header_values_stay_on_one_line() {
        assert_eq!(header_safe("AMD Radeon\r\nX-Evil: 1"), "AMD RadeonX-Evil: 1");
        assert_eq!(header_safe("GeForce RTX 4070 é"), "GeForce RTX 4070");
        assert_eq!(header_safe(&"x".repeat(500)).len(), 160);
    }
}
