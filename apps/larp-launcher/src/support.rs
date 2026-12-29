//! "Support us with automated logs": the same zip "Save logs as ZIP" makes (`larp.exe zip-logs`:
//! logs, settings and crash notes, user and computer names stripped), with a few lines about the
//! upload added ([`ABOUT`]), is sent after a session to
//! the project's log intake, a Cloudflare Worker that keeps it in R2, so that patterns across
//! cards and settings show. Off until the player says yes ([`may_send`]): the launcher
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

/// The project's log intake. It is no secret: it only takes a zip, and the bucket's keys stay
/// with the Worker.
const INTAKE: &str = "https://lumegx-logs.lumeperformanceforeveryday.workers.dev/v1/logs";

/// The intake's address. Every build has one, so a release needs nothing set to offer automated
/// logs. `LUMEGX_LOGS_URL`, given when the launcher is built, names another intake for a test;
/// given empty, it builds a launcher with no intake, where the switch is not shown and nothing
/// is ever sent.
pub const URL: Option<&str> = match option_env!("LUMEGX_LOGS_URL") {
    None => Some(INTAKE),
    Some(other) if other.is_empty() => None,
    Some(other) => Some(other),
};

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

/// The mark of a yes whose upload failed, once the player was told.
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
fn line_time(line: &str) -> Option<i64> {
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
    /// What the session's log says of the experimental driver extension (`rdnative::said_in_log`), if it says anything.
    /// In the zip only.
    pub extension: Option<String>,
    /// The fetched DLLs found replaced ([`crate::deps::report_line`]), empty without any. In the zip only.
    pub dlls: String,
    /// In the zip only.
    pub ended: Ended,
}

/// The text file added to an upload's zip, so that a zip kept without what was sent beside it
/// still says what it is of.
pub const ABOUT: &str = "about.txt";

/// What [`ABOUT`] says: the values sent beside the zip and how the session ended, each as it is sent
/// ([`header_safe`]). None of them holds the Windows user's or the computer's name.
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
    .chain(about.extension.as_deref().map(|e| ("RDNative", e)))
    .map(|(name, value)| (name, header_safe(value)))
    // (Several sets of DLLs take more than a header may.)
    .chain((!about.dlls.is_empty()).then(|| ("DLLs", printable(&about.dlls, 600))))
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

/// Makes the zip of `session` (see [`session`]) and sends it, or fails as [`Another`]; the zip is removed from `logs` whether the intake took it or
/// not (a failed upload is made again from the logs). `stop` set (PLAY was pressed) ends it
/// at once: no zip is made after that, and no more of one is sent.
pub fn send(layer: &Layer, session: &str, install: &str, reason: Reason, about: &About, stop: &AtomicBool) -> Result<()> {
    let url = URL.context("no log intake in this build")?;
    ensure!(valid_id(install), "no install id");
    send_by(layer, session, stop, &|| crate::services::make_log_zip(layer), &|zip| post(url, zip, install, reason, about, stop))
}

/// [`send`] with its two steps given: `make` makes the zip, `post` sends it.
fn send_by(layer: &Layer, wanted: &str, stop: &AtomicBool, make: &dyn Fn() -> Option<std::path::PathBuf>, post: &dyn Fn(Vec<u8>) -> Result<()>) -> Result<()> {
    let still = || -> Result<()> {
        ensure!(!stop.load(Ordering::Relaxed), "stopped");
        if session(layer).as_deref() == Some(wanted) { Ok(()) } else { Err(Another.into()) }
    };
    still()?;
    let made = make().context("no zip was made")?;
    let zip = made.with_file_name(UPLOAD_ZIP);
    let zip = if std::fs::rename(&made, &zip).is_ok() { zip } else { made };
    // Read before the last look, and these bytes sent: another launcher may put its own zip there.
    let bytes = std::fs::read(&zip).with_context(|| format!("reading {}", zip.display()));
    let _ = std::fs::remove_file(&zip);
    let bytes = bytes?;
    still()?;
    post(bytes)
}

fn post(url: &str, bytes: Vec<u8>, install: &str, reason: Reason, about: &About, stop: &AtomicBool) -> Result<()> {
    let bytes = with_file(&bytes, ABOUT, about_text(reason, about).as_bytes()).unwrap_or(bytes);
    let headers = [
        ("Content-Type", "application/zip"),
        ("X-Install-Id", install),
        ("X-Reason", reason.word()),
        ("X-Launcher-Version", about.launcher.as_str()),
        ("X-Larp-Version", about.game.as_str()),
        ("X-Card", about.card.as_str()),
        ("X-System", about.system.as_str()),
    ]
    .map(|(name, value)| (name, header_safe(value)));
    let headers: Vec<(&str, &str)> = headers.iter().map(|(n, v)| (*n, v.as_str())).collect();
    let (status, answer) = larp_net::send_until(url, "POST", &headers, &bytes, &|| stop.load(Ordering::Relaxed))?;
    if status != 201 {
        bail!("the log intake answered {status}: {}", answer.trim());
    }
    Ok(())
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
                Some(zip)
            };
            let post = |bytes: Vec<u8>| -> Result<()> {
                assert_eq!(bytes, b"zip", "what was read before the last look");
                posted.set(posted.get() + 1);
                Ok(())
            };
            let done = send_by(&layer, &wanted, &AtomicBool::new(false), &make, &post);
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

    fn an_about() -> About {
        About {
            launcher: "3.1.2".into(),
            game: "1.0.11".into(),
            card: "AMD Radeon RX 5700 XT, 8 GB".into(),
            system: "AMD Ryzen 7 5800X, 32 GB,\r\nWindows 10 Pro 21H2 (19044)".into(),
            extension: None,
            dlls: String::new(),
            ended: Ended::Stopped,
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
        assert_eq!(
            about_text(Reason::Crash, &an_about()),
            "LumeGX: 1.0.11\r\nLauncher: 3.1.2\r\nReason: crash\r\nEnded: stopped\r\nCard: AMD Radeon RX 5700 XT, 8 GB\r\n\
             System: AMD Ryzen 7 5800X, 32 GB,Windows 10 Pro 21H2 (19044)\r\n"
        );
        let with = About { extension: Some("on, 0.9.11".into()), ..an_about() };
        assert!(about_text(Reason::Session, &with).ends_with("(19044)\r\nRDNative: on, 0.9.11\r\n"));
        // The replaced DLLs, whole though several: names of our own tables and nothing of where they lie.
        use crate::deps::{Set, Swap, report_line};
        let swap = |files: &[&'static str], publisher| Swap { files: files.to_vec(), publisher };
        let all = [
            (Set::Fsr, swap(&["amd_fidelityfx_upscaler_dx12.dll", "amd_fidelityfx_framegeneration_dx12.dll"], false)),
            (Set::Dlss, swap(&["nvngx_dlss.dll", "nvngx_dlssg.dll", "nvngx_dlssd.dll"], true)),
        ];
        let with = About { dlls: report_line(&all), ..an_about() };
        let text = about_text(Reason::Crash, &with);
        let line = text.lines().last().unwrap();
        assert!(line.starts_with("DLLs: FSR: amd_fidelityfx_upscaler_dx12.dll, ") && line.ends_with("(another version from its maker)") && line.len() > 160, "{line}");
        assert!(!line.contains('\\') && !line.contains('/'));
        assert!(!about_text(Reason::Crash, &an_about()).contains("DLLs"));
    }

    /// An empty zip, then one file, then a second beside it: Windows' own `tar` reads each back.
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
