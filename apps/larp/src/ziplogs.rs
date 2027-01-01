//! `larp zip-logs`: bundles the latest logs and settings into a single
//! compressed `.zip` with the Windows user and computer names stripped out
//! for safe bug reporting.
//!
//! For the launcher's automated upload ([`UPLOAD`]) the play logs are written as columns
//! ([`crate::cols`]), each checked against its text before it is taken, a session that ended in order is
//! thinned first ([`crate::logthin`]), and the old logs the intake has already are left out. Of the logs that
//! mods and other programs wrote in the session a few go along, shortened ([`add_others`]). "Save logs as
//! ZIP" is the whole plain text, as ever.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};

/// What gives the player away in a log, and what is written in its place.
struct Private {
    /// `(found, written instead, whole word)`, longest first. ASCII case is
    /// ignored (Windows paths are not case-sensitive, and logs print them
    /// as `C:\USERS\…` as well as `c:\users\…`). A path is matched only
    /// where its last name ends (`\Users\Al` is not found in
    /// `\Users\Alice`); a whole word also only where it starts.
    found: Vec<(String, String, bool)>,
}

impl Private {
    /// From this PC's `USERPROFILE`, `USERNAME` and `COMPUTERNAME`. The
    /// profile folder is taken as well as the user name, because the two
    /// differ once an account is renamed or a profile is made on a domain.
    fn of_this_pc() -> Self {
        let var = |name| std::env::var(name).ok().filter(|v: &String| !v.trim().is_empty());
        Self::of(var("USERPROFILE"), var("USERNAME"), var("COMPUTERNAME"))
    }

    fn of(profile: Option<String>, user: Option<String>, computer: Option<String>) -> Self {
        let mut found = Vec::new();
        let mut names: Vec<String> = Vec::new();
        let profile = profile.map(|p| p.trim_end_matches(['\\', '/']).to_owned());
        if let Some(profile) = &profile
            && let Some((parent, leaf)) = profile.rsplit_once(['\\', '/'])
            && leaf.len() >= 2
            && !parent.is_empty()
        {
            let instead = format!("{parent}\\<user>");
            found.push((profile.replace('/', "\\"), instead.clone(), false));
            found.push((profile.replace('\\', "/"), instead.replace('\\', "/"), false));
            found.push((profile.replace('\\', "\\\\"), instead.replace('\\', "\\\\"), false));
            names.push(leaf.to_owned());
        }
        if let Some(user) = user.filter(|u| u.len() >= 2)
            && !names.iter().any(|n| n.eq_ignore_ascii_case(&user))
        {
            names.push(user);
        }
        for name in names {
            for sep in ["\\", "/", "\\\\"] {
                found.push((
                    format!("{sep}Users{sep}{name}"),
                    format!("{sep}Users{sep}<user>"),
                    false,
                ));
            }
        }
        if let Some(computer) = computer.filter(|c| c.len() >= 3) {
            found.push((computer, "<computer>".to_owned(), true));
        }
        found.sort_by_key(|(f, ..)| std::cmp::Reverse(f.len()));
        Self { found }
    }

    fn strip(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for (found, instead, word) in &self.found {
            out = replace_private(&out, found, instead, *word);
        }
        out
    }
}

/// A character that goes on a name: a name that `found` ends (or, for a
/// whole word, starts) beside one of these is someone else's.
fn continues_name(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-')
}

/// `text` with each `found` in it written as `instead`: ASCII case ignored
/// when `found` is ASCII; otherwise as written, all lower case or all upper
/// case.
fn replace_private(text: &str, found: &str, instead: &str, word: bool) -> String {
    let fits = |start: usize, end: usize| {
        !continues_name(text[end..].chars().next())
            && !(word && continues_name(text[..start].chars().next_back()))
    };
    let mut hits: Vec<(usize, usize)> = Vec::new();
    if found.is_ascii() {
        // Lowering ASCII keeps every byte where it was, and an ASCII needle
        // never starts or ends inside a longer UTF-8 character.
        let lower = text.to_ascii_lowercase();
        let needle = found.to_ascii_lowercase();
        hits.extend(memchr::memmem::find_iter(lower.as_bytes(), needle.as_bytes()).map(|i| (i, i + needle.len())));
    } else {
        for variant in [found.to_owned(), found.to_lowercase(), found.to_uppercase()] {
            hits.extend(memchr::memmem::find_iter(text.as_bytes(), variant.as_bytes()).map(|i| (i, i + variant.len())));
        }
        hits.sort_unstable();
        hits.dedup();
    }
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    for (start, end) in hits {
        if start >= done && fits(start, end) {
            out.push_str(&text[done..start]);
            out.push_str(instead);
            done = end;
        }
    }
    out.push_str(&text[done..]);
    out
}

/// An entry as the zip keeps it.
struct Packed {
    /// 0 Store, 8 deflate, 14 LZMA.
    method: u16,
    /// General purpose flags: bit 1 with LZMA, its stream ending in an end marker.
    flags: u16,
    /// The "version needed to extract": 2.0, or 6.3 for LZMA.
    needs: u16,
    data: Vec<u8>,
}

/// A deflated entry larger than this is tried with LZMA as well.
const LZMA_FROM: usize = 2 << 20;

/// An entry's bytes as the zip keeps them. Raw deflate at level 6, which any
/// unzip opens (Windows' own included): a play log shrinks to about a tenth.
/// Where that still leaves more than [`LZMA_FROM`], LZMA as well, the smaller
/// kept: a debug log repeats the same lines further apart than deflate's
/// 32 KB window, and LZMA (preset 2, a 2 MB dictionary) takes it to about a quarter of
/// deflate's size (two real logs, 87 MB: 10.6 MB deflated, 2.5 MB with LZMA),
/// under Discord's 10 MB and GitHub's 25 MB. Such an entry opens in 7-Zip
/// and other full unzips, not in Windows' own. The bytes as they are (Store)
/// when neither makes them smaller.
fn packed(data: &[u8], lzma_too: bool) -> Packed {
    let mut buf = vec![0u8; zlib_rs::compress_bound(data.len())];
    // Negative window bits: a raw deflate stream, with no zlib header.
    let config = zlib_rs::DeflateConfig {
        window_bits: -15,
        ..zlib_rs::DeflateConfig::new(6)
    };
    let mut best = Packed { method: 0, flags: 0, needs: 20, data: data.to_vec() };
    if let (deflated, zlib_rs::ReturnCode::Ok) = zlib_rs::compress_slice(&mut buf, data, config)
        && deflated.len() < best.data.len()
    {
        best = Packed { method: 8, flags: 0, needs: 20, data: deflated.to_vec() };
    }
    if lzma_too
        && best.data.len() > LZMA_FROM
        && let Some(lzma) = lzma(data)
        && lzma.len() < best.data.len()
    {
        best = Packed { method: 14, flags: 1 << 1, needs: 63, data: lzma };
    }
    best
}

/// `data` as a zip LZMA entry (APPNOTE 5.8.8): the LZMA SDK version (2
/// bytes), the size of the properties (2), the properties (the lc/lp/pb
/// byte and the dictionary size), then the stream, ended by its end marker.
/// Preset 2: on a 47 MB log 1.74 MB in 0.7 s, where preset 6 (xz's default) makes
/// 1.65 MB in 9.9 s, too long for the launcher's window to wait.
fn lzma(data: &[u8]) -> Option<Vec<u8>> {
    use std::io::Write as _;
    let options = lzma_rust2::LzmaOptions::with_preset(2);
    let mut out = vec![9, 20, 5, 0];
    out.extend_from_slice(&[0; 5]);
    let mut writer = lzma_rust2::LzmaWriter::new_no_header(out, &options, true).ok()?;
    let props = writer.props();
    writer.write_all(data).ok()?;
    let mut out = writer.finish().ok()?;
    out[4] = props;
    out[5..9].copy_from_slice(&options.dict_size.to_le_bytes());
    Some(out)
}

/// The text of a log or settings file whatever its encoding: UTF-16 by its
/// byte order mark (LE or BE), UTF-8 without its mark, and anything else as
/// UTF-8 with the bytes that are not UTF-8 replaced, so no file is left out of
/// the zip for its encoding. A UTF-16 file cut off after an odd byte ends
/// in U+FFFD for it.
fn decode_text(bytes: &[u8]) -> String {
    let utf16 = |rest: &[u8], word: fn([u8; 2]) -> u16| {
        let words = rest.chunks_exact(2).map(|c| word([c[0], c[1]]));
        let mut text: String = char::decode_utf16(words)
            .map(|c| c.unwrap_or('\u{FFFD}'))
            .collect();
        if !rest.len().is_multiple_of(2) {
            text.push('\u{FFFD}');
        }
        text
    };
    match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// Adds the file at `path`, decoded ([`decode_text`]) and redacted
/// ([`Private::strip`]), to `entries` as `zip_name`; a file that cannot be
/// read is left out.
fn add_text_file(entries: &mut Vec<(String, Vec<u8>)>, private: &Private, zip_name: String, path: &Path) {
    if let Ok(bytes) = fs::read(path) {
        let clean = private.strip(&decode_text(&bytes));
        entries.push((zip_name, clean.into_bytes()));
    }
}

/// Writes a standard ZIP file of `(name, bytes)` entries, each deflated, or
/// for a large one LZMA, where that makes it smaller and `lzma_too` allows it ([`packed`]).
fn write_zip(dest: &Path, entries: &[(String, Vec<u8>)], lzma_too: bool) -> Result<()> {
    let mut f = File::create(dest).with_context(|| format!("creating {}", dest.display()))?;
    let mut central = Vec::new();
    let mut offset = 0u32;

    for (name, raw) in entries {
        let name_bytes = name.as_bytes();
        let crc = zlib_rs::crc32::crc32(0, raw);
        let size = raw.len() as u32;
        let Packed { method, flags, needs, data } = packed(raw, lzma_too);
        let packed_size = data.len() as u32;

        // Local file header
        let mut local = Vec::with_capacity(30 + name_bytes.len());
        local.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        local.extend_from_slice(&needs.to_le_bytes()); // version needed
        local.extend_from_slice(&flags.to_le_bytes()); // flags
        local.extend_from_slice(&method.to_le_bytes()); // method: Store, deflate or LZMA
        local.extend_from_slice(&0u16.to_le_bytes()); // mod time
        local.extend_from_slice(&0u16.to_le_bytes()); // mod date
        local.extend_from_slice(&crc.to_le_bytes());
        local.extend_from_slice(&packed_size.to_le_bytes()); // compressed size
        local.extend_from_slice(&size.to_le_bytes());
        local.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes()); // extra len
        local.extend_from_slice(name_bytes);

        f.write_all(&local)?;
        f.write_all(&data)?;

        // Central directory header
        central.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        central.extend_from_slice(&needs.to_le_bytes()); // version made by
        central.extend_from_slice(&needs.to_le_bytes()); // version needed
        central.extend_from_slice(&flags.to_le_bytes()); // flags
        central.extend_from_slice(&method.to_le_bytes()); // method: Store, deflate or LZMA
        central.extend_from_slice(&0u16.to_le_bytes()); // mod time
        central.extend_from_slice(&0u16.to_le_bytes()); // mod date
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&packed_size.to_le_bytes()); // compressed size
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra len
        central.extend_from_slice(&0u16.to_le_bytes()); // comment len
        central.extend_from_slice(&0u16.to_le_bytes()); // disk start
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);

        offset = offset.wrapping_add((local.len() + data.len()) as u32);
    }

    let cd_offset = offset;
    let cd_size = central.len() as u32;
    f.write_all(&central)?;

    // End of central directory record
    let count = entries.len() as u16;
    f.write_all(&0x0605_4B50u32.to_le_bytes())?;
    f.write_all(&0u16.to_le_bytes())?;
    f.write_all(&0u16.to_le_bytes())?;
    f.write_all(&count.to_le_bytes())?;
    f.write_all(&count.to_le_bytes())?;
    f.write_all(&cd_size.to_le_bytes())?;
    f.write_all(&cd_offset.to_le_bytes())?;
    f.write_all(&0u16.to_le_bytes())?;
    Ok(())
}

/// How many of the title's own crash reports go into the zip, the newest.
const CRASH_CONTEXTS: usize = 3;

/// The title's own crash reports in `temp` (its `T:` drive,
/// `data\<title>\temp`), the newest `n` first: its Breakpad writes one a
/// crash, `<exe>-<date>-<time>-<pid>.crash.log`, some 2.5 KB naming the
/// script program running, the mission and its stage, the animated scene
/// and the player's position. A crash inside the title's script
/// interpreter names nothing else (gabztoo/LumeGX-RDNA1 #7, #8). The
/// minidump beside them (tens of MB) is left out.
fn newest_crash_contexts(temp: &Path, n: usize) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(temp) else {
        return Vec::new();
    };
    let mut found: Vec<(SystemTime, PathBuf)> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .is_some_and(|name| name.to_string_lossy().to_ascii_lowercase().ends_with(".crash.log"))
        })
        .map(|p| (fs::metadata(&p).and_then(|m| m.modified()).unwrap_or(UNIX_EPOCH), p))
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().take(n).map(|(_, p)| p).collect()
}

/// Where the files of the runs lie.
struct Places {
    /// The folder over the program's: a release's own.
    root: PathBuf,
    bin: PathBuf,
    data: PathBuf,
    /// The folder of `logs` and `data` of a program in cargo's own folder
    /// ([`built_here`]), which the launcher starts with them in
    /// `%LOCALAPPDATA%\larp` and not in `target`. Never a release's.
    home: Option<PathBuf>,
    /// The folder of mods that is the Windows user's, for every LumeGX of theirs.
    users_mods: Option<PathBuf>,
}

/// Whether a program in `bin` is where cargo made it: cargo marks its folder.
fn built_here(bin: &Path) -> bool {
    bin.parent().is_some_and(|target| target.join("CACHEDIR.TAG").is_file())
}

/// Whether `name` is a log that LumeGX writes into a `logs` folder: of a
/// folder that is not the program's own nothing else is taken, whatever lies
/// there. In an automated upload these go whole and always; any other is a
/// mod's or another program's, and goes under the rules of [`add_others`].
fn own_log(name: &str) -> bool {
    use larp_core::runlog::valid;
    const OWN: [&str; 5] = ["play.log", "play-out.log", "rdnative.log", "rdnative-lost.log", "rdnative-check.log"];
    OWN.contains(&name) || name.strip_prefix("play-").and_then(|n| n.strip_suffix(".log")).is_some_and(valid)
}

impl Places {
    /// `named` is `LARP_DATA_DIR`.
    fn of(bin: &Path, named: Option<PathBuf>) -> Self {
        let root = bin.parent().unwrap_or(bin).to_path_buf();
        let data = named.unwrap_or_else(|| root.join("data"));
        let home = data
            .parent()
            .filter(|home| built_here(bin) && *home != root && home.join("logs").join("play.log").is_file())
            .map(Path::to_path_buf);
        Self { root, bin: bin.to_path_buf(), data, home, users_mods: None }
    }

    /// The folder the zip goes to.
    fn out(&self) -> PathBuf {
        let logs = self.home.as_ref().unwrap_or(&self.root).join("logs");
        if logs.is_dir() { logs } else { self.root.clone() }
    }
}

/// The files that go into the zip, decoded and redacted. Of the logs, for an automated upload (`own_only`), LumeGX's
/// ([`own_log`]), and of the others those of this session, few and shortened ([`add_others`]). "Save logs as ZIP" has
/// every log there.
fn gather(places: &Places, private: &Private, own_only: bool) -> Vec<(String, Vec<u8>)> {
    let Places { root, bin, data, home, .. } = places;
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    // Two folders may each have a file of one name: the first, the last runs' own, is taken.
    let mut add_file = |zip_name: String, path: &Path| {
        if !entries.iter().any(|(name, _)| name.eq_ignore_ascii_case(&zip_name)) {
            add_text_file(&mut entries, private, zip_name, path);
        }
    };

    // 1. logs\*.log of the last runs
    for of in home.iter().chain([root, bin]) {
        let all = !own_only && home.as_ref() != Some(of);
        if let Ok(rd) = fs::read_dir(of.join("logs")) {
            for ent in rd.flatten() {
                let p = ent.path();
                if p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("log")) {
                    if let Some(name) = p.file_name().map(|n| n.to_string_lossy().into_owned())
                        && (all || own_log(&name))
                    {
                        add_file(format!("logs/{name}"), &p);
                    }
                }
            }
        }
    }

    // 2. options.ini & controls.ini
    for name in ["options.ini", "controls.ini"] {
        let p = root.join(name);
        if p.is_file() {
            add_file(name.to_owned(), &p);
        }
    }

    // 3. data\*\crashes.log & settings.ini
    if let Ok(rd) = fs::read_dir(data) {
        for ent in rd.flatten() {
            let sub = ent.path();
            if sub.is_dir() {
                let title_id = sub.file_name().unwrap_or_default().to_string_lossy();
                for fname in ["crashes.log", "settings.ini"] {
                    let p = sub.join(fname);
                    if p.is_file() {
                        add_file(format!("data/{title_id}/{fname}"), &p);
                    }
                }
                // 4. the title's own crash reports, data\*\temp\*.crash.log
                for p in newest_crash_contexts(&sub.join("temp"), CRASH_CONTEXTS) {
                    if let Some(name) = p.file_name().map(|n| n.to_string_lossy().into_owned()) {
                        add_file(format!("data/{title_id}/temp/{name}"), &p);
                    }
                }
            }
        }
    }
    if own_only {
        add_others(&mut entries, places, private);
    }
    entries
}

/// How many logs of mods and other programs go into an automated upload, and the size of each at most.
const OTHERS: usize = 5;
const OTHER_MOST: usize = 100 << 10;

/// Of a larger file no more than this is read: its first and its last bytes.
const HEAD_READ: u64 = 1 << 20;
const TAIL_READ: u64 = 4 << 20;

/// Of one kind of line this many are kept, and the last lines whatever their kind.
const OF_A_KIND: u32 = 3;
const LAST_LINES: usize = 200;

/// Of a log still too large after that: this much of its start (which mod, which version, what it hooked). The rest is its end.
const HEAD_KEPT: usize = 20 << 10;

/// In a line of its own where lines are missing between a log's start and its end.
const CUT: &str = "(cut)\n";

/// Adds the logs that mods and other programs wrote while the session of `entries`' play log ran, or since: they run
/// with the game, and can show what affected it. An older one says nothing of this session. From the `logs` folders but
/// the one of a build's home, and from what lies directly in a folder of mods ([`crate::mods::load_mods`]); the newest
/// [`OTHERS`] of all, each shortened ([`shortened`]). None where the play log does not say when its session began.
fn add_others(entries: &mut Vec<(String, Vec<u8>)>, places: &Places, private: &Private) {
    let Some(began) = entries.iter().find(|(name, _)| name == "logs/play.log").and_then(|(_, log)| session_began(log)) else { return };
    let mut found: Vec<(SystemTime, String, PathBuf)> = Vec::new();
    let own = [&places.root, &places.bin];
    let logs = own.into_iter().filter(|of| places.home.as_ref() != Some(*of)).map(|of| ("logs", of.join("logs")));
    let mods = own.into_iter().map(|of| of.join("mods")).chain(places.users_mods.clone()).map(|folder| ("mods", folder));
    for (kind, folder) in logs.chain(mods) {
        for ent in fs::read_dir(folder).into_iter().flatten().flatten() {
            let (path, name) = (ent.path(), ent.file_name().to_string_lossy().into_owned());
            let log = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("log")) && !(kind == "logs" && own_log(&name));
            if log
                && let Ok(meta) = fs::metadata(&path)
                && meta.is_file()
                && let Ok(written) = meta.modified()
                && written.duration_since(UNIX_EPOCH).is_ok_and(|t| larp_core::runlog::name_at(t.as_secs()) >= began)
            {
                found.push((written, format!("{kind}/{name}"), path));
            }
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut left = OTHERS;
    for (_, name, path) in found {
        if left == 0 {
            break;
        }
        if !entries.iter().any(|(had, _)| had.eq_ignore_ascii_case(&name))
            && let Some(text) = other_log(&path, private)
        {
            entries.push((name, text.into_bytes()));
            left -= 1;
        }
    }
}

/// When the session of a play log began, as its run is named: the UTC time ([`larp_core::runlog::name_at`]), and such
/// names sort by time.
fn session_began(log: &[u8]) -> Option<String> {
    let line = log.split(|b| *b == b'\n').find_map(|l| l.strip_prefix(b"run: started "))?;
    std::str::from_utf8(line.get(..15)?).ok().filter(|run| larp_core::runlog::valid(run)).map(str::to_owned)
}

/// The log at `path`, redacted and then shortened; none of one that is empty, no text or cannot be read.
fn other_log(path: &Path, private: &Private) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let whole = size <= HEAD_READ + TAIL_READ;
    let mut head = Vec::new();
    (&mut file).take(if whole { HEAD_READ + TAIL_READ } else { HEAD_READ }).read_to_end(&mut head).ok()?;
    if head.is_empty() || head.iter().take(4 << 10).any(|b| *b == 0) {
        return None;
    }
    let mut tail = Vec::new();
    if !whole {
        // Whole lines only: half a name would not be known for one.
        head.truncate(head.iter().rposition(|b| *b == b'\n').map_or(0, |at| at + 1));
        file.seek(SeekFrom::Start(size - TAIL_READ)).ok()?;
        file.take(TAIL_READ).read_to_end(&mut tail).ok()?;
        let line = tail.iter().position(|b| *b == b'\n').map_or(tail.len(), |at| at + 1);
        tail.drain(..line);
    }
    let clean = |bytes: &[u8]| private.strip(&decode_text(bytes));
    Some(shortened(&clean(&head), (!whole).then(|| clean(&tail)).as_deref(), size))
}

/// What two lines of one kind have in common: `line` with each `0x…` and each run of digits as `#`.
fn kind_of(line: &str) -> String {
    let (mut kind, mut rest) = (String::with_capacity(line.len()), line.trim_end());
    while let Some(c) = rest.chars().next() {
        let hex = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")).filter(|h| h.starts_with(|c: char| c.is_ascii_hexdigit()));
        if let Some(hex) = hex {
            kind.push('#');
            rest = hex.trim_start_matches(|c: char| c.is_ascii_hexdigit());
        } else if c.is_ascii_digit() {
            kind.push('#');
            rest = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        } else {
            kind.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    kind
}

/// A log of `size` bytes in at most [`OTHER_MOST`]: as it is where it fits. Else the first [`OF_A_KIND`] lines of each
/// kind and the last [`LAST_LINES`]; and where that is still too much, its start and its end. A first line says so.
/// `tail`: the end of one whose middle was not read, `head` being its start; the lines counted are those read.
fn shortened(head: &str, tail: Option<&str>, size: u64) -> String {
    if tail.is_none() && head.len() <= OTHER_MOST {
        return head.to_owned();
    }
    let lines: Vec<&str> = head.split_inclusive('\n').chain(tail.unwrap_or_default().split_inclusive('\n')).collect();
    // (Where the lines of the end begin, with what was not read before them.)
    let gap = tail.map(|_| head.split_inclusive('\n').count());
    let mut kinds: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
    let mut kept: Vec<(usize, &str)> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let seen = kinds.entry(kind_of(line)).or_default();
        *seen += 1;
        if *seen <= OF_A_KIND || i + LAST_LINES >= lines.len() {
            kept.push((i, line));
        }
    }
    // (Room for the first line and for a cut.)
    let room = OTHER_MOST - 200;
    let (mut start, mut end) = (kept.len(), kept.len());
    if kept.iter().map(|(_, l)| l.len()).sum::<usize>() > room {
        let fits = |lines: &mut dyn Iterator<Item = &(usize, &str)>, most: usize| {
            let mut sum = 0;
            lines.take_while(|(_, l)| { sum += l.len(); sum <= most }).count()
        };
        start = fits(&mut kept.iter(), HEAD_KEPT);
        end = kept.len() - fits(&mut kept[start..].iter().rev(), room - HEAD_KEPT);
    }
    let mut out = format!("(shortened: {} of {} lines, {size} bytes before)\n", start + kept.len() - end, lines.len());
    let mut cut = false;
    for (n, (i, line)) in kept.iter().enumerate() {
        if (start..end).contains(&n) {
            continue;
        }
        if !cut && (n >= end && end > start || gap.is_some_and(|gap| *i >= gap)) {
            out.push_str(CUT);
            cut = true;
        }
        out.push_str(line);
    }
    if !cut && (end > start || gap.is_some()) {
        out.push_str(CUT);
    }
    out
}

/// What was learned of the places where the card was lost ([`larp_gpu::losslearned`] writes it), for an upload of a crash
/// or a freeze alone.
const LOST_PLACES: &str = "lost-places.txt";

/// How many of its last lines go along: the older ones are mostly when the game was started.
const LOST_LINES: usize = 5;

/// Its first line, which is what was learned, and the last [`LOST_LINES`]; none of a file with nothing in it.
fn lost_places(text: &str) -> Option<String> {
    let (first, rest) = text.trim_start().split_once('\n').unwrap_or((text, ""));
    let runs: Vec<&str> = rest.lines().filter(|l| !l.trim().is_empty()).collect();
    let kept = [first.trim_end()].into_iter().chain(runs[runs.len().saturating_sub(LOST_LINES)..].iter().copied());
    (!first.trim().is_empty()).then(|| kept.map(|l| format!("{l}\n")).collect())
}

/// Adds that of each title in `data`, the names stripped as in the other files. One that is not there or
/// cannot be read is left out, and the rest goes without it.
fn add_lost_places(entries: &mut Vec<(String, Vec<u8>)>, data: &Path, private: &Private) {
    for title in fs::read_dir(data).into_iter().flatten().flatten() {
        if let Ok(bytes) = fs::read(title.path().join(LOST_PLACES))
            && let Some(text) = lost_places(&decode_text(&bytes))
        {
            entries.push((format!("data/{}/{LOST_PLACES}", title.file_name().to_string_lossy()), private.strip(&text).into_bytes()));
        }
    }
}

/// Set by the launcher for an automated upload, to `thin` for a session that ended in order, to `crash` for one
/// that ended in a crash or a freeze ([`LOST_PLACES`] goes along) and to `whole` for any other: the play logs go as columns ([`for_upload`]), and no file as LZMA, which
/// saves little after that and which Windows' own unzip cannot open.
const UPLOAD: &str = "LARP_ZIP_UPLOAD";

/// With [`UPLOAD`]: the runs, with commas between, whose old logs (`play-<run>.log`) are left out,
/// the intake having them.
const LEFT_OUT: &str = "LARP_ZIP_LEFT_OUT";

/// What a play log is named in the zip once it is written as columns.
const COLUMNS: &str = ".cols1";

/// A log larger than this is sent as its text, and so is one whose packing and checking takes longer
/// than [`COLUMNS_TIME`] together with those before it: a slow PC must not work on this for minutes.
const COLUMNS_MOST: usize = 300 << 20;
const COLUMNS_TIME: std::time::Duration = std::time::Duration::from_secs(10);

/// The run whose kept log `name` is in the zip (`logs/play-<run>.log`).
fn kept_run(name: &str) -> Option<&str> {
    name.strip_prefix("logs/play-")?.strip_suffix(".log").filter(|run| larp_core::runlog::valid(run))
}

/// A log's text, read a line at a time until `end`: past it, an error, which ends a packing or a check.
struct Until<'a> {
    text: &'a [u8],
    end: std::time::Instant,
    looks: u32,
}

impl std::io::Read for Until<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.text.read(buf)
    }
}

impl std::io::BufRead for Until<'_> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        // (At the first line, and then every few thousand.)
        self.looks += 1;
        if self.looks % 4096 == 1 && std::time::Instant::now() > self.end {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        Ok(self.text)
    }

    fn consume(&mut self, n: usize) {
        self.text = &self.text[n..];
    }
}

/// `entries` as an automated upload takes them: without the kept logs of the runs in `left_out`; the
/// session's log thinned where `thin` says so; and each play log as columns, where the columns give its
/// text back to the byte (its colour codes apart) within `time`. One that does not stays as its text:
/// a mistake in the format then costs space and never a log. The names of those that did not.
fn for_upload(entries: &mut Vec<(String, Vec<u8>)>, thin: bool, left_out: &[&str], time: std::time::Duration) -> Vec<String> {
    entries.retain(|(name, _)| !kept_run(name).is_some_and(|run| left_out.contains(&run)));
    let end = std::time::Instant::now() + time;
    let mut failed = Vec::new();
    for (name, text) in entries.iter_mut().filter(|(name, _)| name == "logs/play.log" || kept_run(name).is_some()) {
        // (A kept log is of a run that ended badly: whole.)
        if thin
            && name == "logs/play.log"
            && let Some(thinned) = crate::logthin::thin(text)
        {
            *text = thinned;
        }
        let read = |text| Until { text, end, looks: 0 };
        let mut columns = Vec::new();
        if text.len() <= COLUMNS_MOST && crate::cols::pack(read(text), &mut columns).is_ok() && crate::cols::same(&columns, read(text)) {
            name.push_str(COLUMNS);
            *text = columns;
        } else {
            failed.push(name.clone());
        }
    }
    failed
}

pub fn run() -> Result<()> {
    let exe = std::env::current_exe().context("locating larp.exe")?;
    let bin_dir = exe.parent().unwrap_or_else(|| Path::new("."));
    let mut places = Places::of(bin_dir, std::env::var_os("LARP_DATA_DIR").map(PathBuf::from));
    places.users_mods = crate::mods::users_folder();
    let upload = std::env::var(UPLOAD).ok().filter(|u| !u.is_empty());
    // (The launcher starts this at idle priority. Not in Windows' background mode, which also takes the memory's
    // priority down: with a large log held whole, packing it took ten times as long.)
    let private = Private::of_this_pc();
    let mut entries = gather(&places, &private, upload.is_some());
    if let Some(upload) = &upload {
        if upload == "crash" {
            add_lost_places(&mut entries, &places.data, &private);
        }
        let left_out = std::env::var(LEFT_OUT).unwrap_or_default();
        for name in for_upload(&mut entries, upload == "thin", &left_out.split(',').collect::<Vec<_>>(), COLUMNS_TIME) {
            println!("not as columns: {name}");
        }
    }

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let zip_path = places.out().join(format!("larp-logs-{stamp}.zip"));
    write_zip(&zip_path, &entries, upload.is_none())?;

    for (name, _) in &entries {
        println!("in the zip: {name}");
    }
    if entries.is_empty() {
        println!("No log files found yet.");
    }
    let kb = fs::metadata(&zip_path).map_or(0, |m| m.len()).div_ceil(1024);
    println!("Logs zipped ({kb} KB, Windows user and computer names stripped): {}", zip_path.display());
    Ok(())
}

#[cfg(test)]
mod encoding_tests {
    use super::{add_text_file, decode_text};

    /// A play.log written as UTF-16 LE (with its byte order mark) goes into
    /// the zip, decoded, with the profile path in it redacted. It was left
    /// out before: `fs::read_to_string` refused it and nothing said so.
    #[test]
    fn a_utf16_play_log_is_included_and_redacted() {
        let user = std::env::var("USERNAME").expect("USERNAME, which the redaction reads");
        assert!(user.len() >= 2, "a USERNAME the redaction acts on");
        let text = format!(r"INFO mods: C:\Users\{user}\Larp\bin\larp.exe")
            + "\r\nERROR device removed\r\n";
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        let dir = std::env::temp_dir().join(format!("larp-ziplogs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let path = dir.join("play.log");
        std::fs::write(&path, &bytes).expect("the log written");
        let mut entries = Vec::new();
        add_text_file(&mut entries, &super::Private::of_this_pc(), "logs/play.log".to_owned(), &path);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(entries.len(), 1, "the log is in the zip");
        let got = String::from_utf8(entries[0].1.clone()).expect("UTF-8 in the zip");
        assert_eq!(
            got,
            r"INFO mods: C:\Users\<user>\Larp\bin\larp.exe".to_owned()
                + "\r\nERROR device removed\r\n"
        );
    }

    #[test]
    fn every_encoding_decodes() {
        let be: Vec<u8> = [0xFE, 0xFF]
            .into_iter()
            .chain("é ok".encode_utf16().flat_map(u16::to_be_bytes))
            .collect();
        assert_eq!(decode_text(&be), "é ok", "UTF-16 BE");
        // Cut off after an odd byte, and a lone surrogate: each a U+FFFD.
        assert_eq!(
            decode_text(&[0xFF, 0xFE, b'o', 0, b'k', 0, b'!']),
            "ok\u{FFFD}"
        );
        assert_eq!(decode_text(&[0xFF, 0xFE, 0x00, 0xD8, b'a', 0]), "\u{FFFD}a");
        assert_eq!(
            decode_text(b"\xEF\xBB\xBFkey = 1"),
            "key = 1",
            "UTF-8 without its mark"
        );
        assert_eq!(decode_text("plain é".as_bytes()), "plain é");
        // A code-page byte (0xE9, é in Windows-1252) is replaced, the rest kept.
        assert_eq!(
            decode_text(b"caf\xE9 crash at +0x19f4f58"),
            "caf\u{FFFD} crash at +0x19f4f58"
        );
    }
}

#[cfg(test)]
mod places_tests {
    use super::{Places, Private, gather};
    use std::path::{Path, PathBuf};

    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("larp-ziplogs-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("a scratch folder");
            Dir(dir)
        }

        fn put(&self, files: &[&str]) {
            for file in files {
                let path = self.0.join(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, file).unwrap();
            }
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The names in the zip, each file holding the path it was written to.
    fn packed(places: &Places) -> Vec<(String, String)> {
        packed_for(places, false)
    }

    fn packed_for(places: &Places, own_only: bool) -> Vec<(String, String)> {
        let mut got: Vec<_> = gather(places, &Private::of(None, None, None), own_only)
            .into_iter()
            .map(|(name, text)| (name, String::from_utf8(text).unwrap()))
            .collect();
        got.sort();
        got
    }

    fn pairs(of: &[(&str, &str)]) -> Vec<(String, String)> {
        of.iter().map(|&(a, b)| (a.to_owned(), b.to_owned())).collect()
    }

    /// A program built here and started by the launcher has its logs in the
    /// folder of its data, not in `target`: `play.log` was left out of the zip.
    /// Of that folder only LumeGX's own logs are taken.
    #[test]
    fn the_logs_of_a_build_tree_are_taken_from_its_home() {
        let d = Dir::new("tree");
        d.put(&[
            "target/CACHEDIR.TAG", "target/release/larp.exe", "target/release/controls.ini", "larp/data/T/settings.ini",
            "larp/logs/play.log", "larp/logs/play-out.log", "larp/logs/play-20261222-084348.log", "larp/logs/rdnative.log",
            "larp/logs/bank.log", "larp/logs/play-notes.log", "larp/logs/rdnative.log.log", "larp/logs/play.txt",
        ]);
        let places = Places::of(&d.0.join("target/release"), Some(d.0.join("larp/data")));
        assert_eq!(
            packed(&places),
            pairs(&[
                ("data/T/settings.ini", "larp/data/T/settings.ini"),
                ("logs/play-20261222-084348.log", "larp/logs/play-20261222-084348.log"),
                ("logs/play-out.log", "larp/logs/play-out.log"),
                ("logs/play.log", "larp/logs/play.log"),
                ("logs/rdnative.log", "larp/logs/rdnative.log"),
            ])
        );
        assert_eq!(places.out(), d.0.join("larp/logs"));
        // By hand, with no folder named: what is in `target`, as ever.
        assert!(packed(&Places::of(&d.0.join("target/release"), None)).is_empty());
    }

    /// A player's install packs its own folder and the data folder named, and never a log that lies beside that one,
    /// a play log among them or not; nor a settings file from beside the program.
    #[test]
    fn a_release_packs_what_it_always_did() {
        let d = Dir::new("release");
        d.put(&[
            "Larp/bin/larp.exe", "Larp/bin/controls.ini", "Larp/logs/play.log", "Larp/controls.ini", "Larp/data/T/crashes.log",
            "disk/logs/play.log", "disk/logs/play-out.log", "disk/logs/bank.log", "disk/data/T/crashes.log",
        ]);
        let root = d.0.join("Larp");
        for (named, data) in [(None, "Larp"), (Some(root.join("data")), "Larp"), (Some(d.0.join("disk/data")), "disk")] {
            let places = Places::of(&root.join("bin"), named);
            let crashes = format!("{data}/data/T/crashes.log");
            assert_eq!(packed(&places), pairs(&[("controls.ini", "Larp/controls.ini"), ("data/T/crashes.log", crashes.as_str()), ("logs/play.log", "Larp/logs/play.log")]));
            assert_eq!(places.out(), root.join("logs"));
        }
    }

    /// What was learned of lost cards: its first line and the last five, names stripped, for each title that has it. Never
    /// among the files every zip has.
    #[test]
    fn what_was_learned_of_lost_cards_goes_along_cut_short() {
        let d = Dir::new("lost");
        d.put(&["Larp/bin/larp.exe", "Larp/data/T/crashes.log", "Larp/data/U/settings.ini", "Larp/data/V/lost-places.txt/not-a-file"]);
        let runs: String = (1..=9).map(|n| format!("start {n} boot=1 card=1002:731f on= hand=\r\n")).collect();
        std::fs::write(d.0.join("Larp/data/T/lost-places.txt"), format!("learned card=1002:731f copies=on C:\\Users\\Maria\\x\r\n{runs}")).unwrap();
        std::fs::write(d.0.join("Larp/data/U/lost-places.txt"), "").unwrap();
        let places = Places::of(&d.0.join("Larp/bin"), None);
        assert!(packed(&places).iter().all(|(name, _)| !name.contains("lost-places")), "not in every zip");
        let mut entries = Vec::new();
        super::add_lost_places(&mut entries, &places.data, &Private::of(Some(r"C:\Users\Maria".into()), Some("Maria".into()), None));
        let last: String = (5..=9).map(|n| format!("start {n} boot=1 card=1002:731f on= hand=\n")).collect();
        assert_eq!(entries.len(), 1, "an empty one and one that is no file are left out");
        assert_eq!((entries[0].0.as_str(), String::from_utf8_lossy(&entries[0].1).into_owned()), ("data/T/lost-places.txt", format!("learned card=1002:731f copies=on C:\\Users\\<user>\\x\n{last}")));
        // Short ones whole, and no line twice.
        assert_eq!(super::lost_places("learned a\nstart 1\n").as_deref(), Some("learned a\nstart 1\n"));
        assert_eq!(super::lost_places("learned a").as_deref(), Some("learned a\n"));
        assert_eq!(super::lost_places(" \n"), None);
    }

    /// The play log of a session that began on 2026-12-31 at 10:00 UTC.
    const PLAY: &str = "a line before it\nrun: started 20261231-100000, LumeGX 1.0.18 (commit 0123456789ab)\n";
    const BEGAN: u64 = 1_798_711_200;

    /// `text` in `file`, last written `after` seconds after the session began.
    fn write(d: &Dir, file: &str, text: &str, after: i64) {
        d.put(&[file]);
        std::fs::write(d.0.join(file), text).unwrap();
        let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(BEGAN.checked_add_signed(after).unwrap());
        std::fs::File::options().write(true).open(d.0.join(file)).unwrap().set_modified(at).unwrap();
    }

    /// An automated upload has LumeGX's own logs, whatever their time, and those of mods and other programs that were
    /// written since the session began; "Save logs as ZIP" has them all.
    #[test]
    fn an_upload_takes_the_sessions_logs_of_mods_too() {
        assert_eq!(larp_core::runlog::name_at(BEGAN), "20261231-100000");
        let d = Dir::new("own");
        let own = ["play-out.log", "play-20261222-084348.log", "rdnative.log", "rdnative-lost.log", "rdnative-check.log"];
        d.put(&["Larp/bin/larp.exe", "Larp/data/T/crashes.log", "Larp/controls.ini"]);
        write(&d, "Larp/logs/play.log", PLAY, 60);
        for name in own {
            write(&d, &format!("Larp/logs/{name}"), "own", -86_400);
        }
        write(&d, "Larp/logs/SomeMod.log", "in the session", 30);
        write(&d, "Larp/bin/logs/another.log", "as it began", 0);
        write(&d, "Larp/logs/larp_dxgi.log", "from before it", -1);
        write(&d, "Larp/mods/beside.log", "beside its mod", 90);
        write(&d, "Larp/bin/mods/exe.log", "beside its mod", 90);
        write(&d, "user/mods/theirs.log", "beside its mod", 90);
        write(&d, "user/mods/beside.log", "of one name with a newer", 80);
        write(&d, "Larp/mods/old.log", "from before it", -90);
        write(&d, "Larp/mods/deeper/more.log", "not looked at", 90);
        write(&d, "Larp/mods/beside.txt", "no log", 90);
        write(&d, "Larp/logs/picture.log", "BM\0\0", 90);
        let mut places = Places::of(&d.0.join("Larp/bin"), None);
        places.users_mods = Some(d.0.join("user/mods"));
        let names = |own_only| packed_for(&places, own_only).into_iter().map(|(name, _)| name).collect::<Vec<_>>();
        let ours = own.iter().chain(&["play.log"]).map(|n| format!("logs/{n}")).chain(["controls.ini".into(), "data/T/crashes.log".into()]);
        let mut wanted: Vec<String> = ours.chain(["logs/SomeMod.log", "logs/another.log", "mods/beside.log", "mods/exe.log", "mods/theirs.log"].map(String::from)).collect();
        wanted.sort();
        assert_eq!(names(true), wanted);
        assert!(names(false).contains(&"logs/larp_dxgi.log".to_owned()) && names(false).contains(&"logs/picture.log".to_owned()));
        // With no word of when the session began, LumeGX's own alone.
        write(&d, "Larp/logs/play.log", "no mark\n", 60);
        assert!(names(true).iter().all(|n| !n.contains("SomeMod") && !n.contains("another") && !n.starts_with("mods/")));
    }

    /// The newest five of both folders, and none of LumeGX's own left out for them.
    #[test]
    fn an_upload_takes_the_newest_five_of_the_others() {
        let d = Dir::new("five");
        d.put(&["Larp/bin/larp.exe"]);
        write(&d, "Larp/logs/play.log", PLAY, 900);
        for n in 1..=7 {
            write(&d, &format!("Larp/{}/m{n}.log", if n % 2 == 0 { "mods" } else { "logs" }), "x", n * 10);
        }
        for name in ["play-out.log", "rdnative.log", "play-20261222-084348.log"] {
            write(&d, &format!("Larp/logs/{name}"), "own", 1);
        }
        let got: Vec<String> = packed_for(&Places::of(&d.0.join("Larp/bin"), None), true).into_iter().map(|(n, _)| n).collect();
        assert_eq!(got, ["logs/m3.log", "logs/m5.log", "logs/m7.log", "logs/play-20261222-084348.log", "logs/play-out.log", "logs/play.log", "logs/rdnative.log", "mods/m4.log", "mods/m6.log"]);
    }

    /// Of a build made here the folder of its data gives LumeGX's own logs only, an upload's too.
    #[test]
    fn a_builds_home_gives_no_log_of_others() {
        let d = Dir::new("home");
        d.put(&["target/CACHEDIR.TAG", "target/release/larp.exe", "larp/data/T/settings.ini"]);
        write(&d, "larp/logs/play.log", PLAY, 60);
        write(&d, "larp/logs/bank.log", "x", 60);
        write(&d, "target/logs/SomeMod.log", "x", 60);
        let got = packed_for(&Places::of(&d.0.join("target/release"), Some(d.0.join("larp/data"))), true);
        assert_eq!(got.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["data/T/settings.ini", "logs/SomeMod.log", "logs/play.log"]);
    }

    /// One that fits is not touched; a large one keeps its first and its last line and says what is missing; no name
    /// of the player's is in any, nor half of one where a file was not read whole.
    #[test]
    fn a_mods_log_is_shortened_and_names_no_one() {
        let d = Dir::new("short");
        let private = Private::of(Some(r"C:\Users\Maria".into()), Some("Maria".into()), Some("MARIAS-PC".into()));
        let other = |text: &str| {
            write(&d, "a.log", text, 0);
            let got = super::other_log(&d.0.join("a.log"), &private).expect("a text");
            assert!(got.len() <= super::OTHER_MOST && !got.contains("Maria") && !got.contains("MARIAS"), "{} bytes", got.len());
            got
        };
        // 90 KB: as it is.
        let small: String = (0..).map(|n| format!("hook {n} at 0x{:x}\r\n", n * 77)).scan(0, |sum, l| { *sum += l.len(); (*sum < 90 << 10).then_some(l) }).collect();
        assert_eq!(other(&small), small);
        assert_eq!(other(r"loaded C:\Users\Maria\mods\x.dll on MARIAS-PC"), r"loaded C:\Users\<user>\mods\x.dll on <computer>");
        // Few kinds of line: three of each and the last two hundred.
        let many: String = (0..9000).map(|n| format!("frame {n} at 0x{n:X} took {}.{} ms\n", n % 40, n % 10)).collect();
        let got = other(&format!("SomeMod 1.2\n{many}the end\n"));
        assert!(got.starts_with(&format!("(shortened: 204 of 9002 lines, {} bytes before)\nSomeMod 1.2\nframe 0 at", many.len() + 20)) && got.ends_with("\nthe end\n"), "{}", &got[..200]);
        assert!(got.contains("frame 2 ") && !got.contains("frame 3 ") && !got.contains("(cut)"));
        // 3 MB of lines that are all different: its start and its end.
        let word = |mut n: usize| { let mut w = String::new(); while n > 0 { w.push((b'a' + (n % 26) as u8) as char); n /= 26; } w };
        let varied = |bytes: usize| { let mut t = "first line\n".to_owned(); let mut n = 1; while t.len() < bytes { t += &format!("{} C:\\Users\\Maria\\{}\n", word(n), "é".repeat(n % 40)); n += 1; } t + "last line" };
        let got = other(&varied(3 << 20));
        assert!(got.contains(")\nfirst line\n") && got.ends_with("\nlast line") && got.matches("\n(cut)\n").count() == 1);
        assert!(got.len() > 90 << 10 && got.find("(cut)").is_some_and(|at| (19 << 10..21 << 10).contains(&at)));
        // 7 MB, of which the middle is not read.
        let got = other(&varied(7 << 20));
        assert!(got.contains(")\nfirst line\n") && got.ends_with("\nlast line") && got.matches("\n(cut)\n").count() == 1);
        let got = other(&format!("first line\n{}last line\n", "the same each time 12\n".repeat(400_000)));
        assert!(got.contains("(cut)\n") && got.ends_with("last line\n"));
        // One line without an end: nothing of it can be kept, and nothing goes wrong.
        assert!(other(&"Maria ".repeat(1 << 20)).ends_with("(cut)\n"));
        // No text, or nothing.
        for bytes in [&b"MZ\0\0"[..], b""] {
            std::fs::write(d.0.join("a.log"), bytes).unwrap();
            assert!(super::other_log(&d.0.join("a.log"), &private).is_none());
        }
    }

    /// One name in two folders is one entry: an unzip would write the second over the first.
    #[test]
    fn a_name_is_packed_once() {
        let d = Dir::new("twice");
        d.put(&["Larp/bin/larp.exe", "Larp/logs/play.log", "Larp/bin/logs/play.log", "Larp/bin/logs/old.log"]);
        let places = Places::of(&d.0.join("Larp/bin"), None);
        assert_eq!(packed(&places), pairs(&[("logs/old.log", "Larp/bin/logs/old.log"), ("logs/play.log", "Larp/logs/play.log")]));
    }
}

#[cfg(test)]
mod crash_context_tests {
    use super::newest_crash_contexts;
    use std::time::{Duration, SystemTime};

    /// The title's crash reports in its temp folder, the newest first and at
    /// most as many as asked; its minidump and other files are left out.
    #[test]
    fn the_newest_title_crash_reports_are_taken() {
        let dir = std::env::temp_dir().join(format!("larp-ziplogs-crash-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let base = SystemTime::now() - Duration::from_secs(3600);
        let names = [
            "game_scarlett_master-20261210-170000-1.crash.log",
            "game_scarlett_master-20261210-180000-2.crash.log",
            "game_scarlett_master-20261210-190000-3.CRASH.LOG",
            "game_scarlett_master-20261210-200000-4.crash.log",
            "00000000-0000-0000-0000-000000000000.dmp",
            "telemetrycache.dat",
            "other.log",
        ];
        for (i, name) in names.iter().enumerate() {
            let path = dir.join(name);
            std::fs::write(&path, b"x").expect("a file written");
            let file = std::fs::File::options().write(true).open(&path).expect("the file opened");
            // The minidump and the others newest of all: still left out.
            let age = if name.to_ascii_lowercase().contains("crash") { i as u64 } else { 100 };
            file.set_modified(base + Duration::from_secs(age * 60)).expect("its time set");
        }
        let got: Vec<String> = newest_crash_contexts(&dir, 3)
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert!(newest_crash_contexts(&dir.join("none"), 3).is_empty(), "no folder, nothing");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(got, [names[3], names[2], names[1]]);
    }
}

#[cfg(test)]
mod private_tests {
    use super::Private;

    fn on(profile: &str, user: &str, computer: &str) -> Private {
        Private::of(Some(profile.to_owned()), Some(user.to_owned()), Some(computer.to_owned()))
    }

    /// The profile path in any case and with either slash, the user name
    /// under any `Users` folder, and the computer's name as a word.
    #[test]
    fn user_and_computer_names_are_stripped_in_any_case() {
        let p = on(r"C:\Users\Maria", "Maria", "DESKTOP-7Q2K9");
        assert_eq!(p.strip(r"C:\USERS\MARIA\Larp\bin"), r"C:\Users\<user>\Larp\bin");
        assert_eq!(p.strip(r"c:\users\maria\x"), r"C:\Users\<user>\x");
        assert_eq!(p.strip("C:/Users/Maria/x"), "C:/Users/<user>/x");
        assert_eq!(p.strip(r#"{"dir":"C:\\Users\\Maria\\x"}"#), r#"{"dir":"C:\\Users\\<user>\\x"}"#);
        assert_eq!(p.strip(r"D:\Users\Maria\Games"), r"D:\Users\<user>\Games");
        assert_eq!(p.strip("host desktop-7q2k9 up"), "host <computer> up");
        assert_eq!(p.strip("\"DESKTOP-7Q2K9\"."), "\"<computer>\".");
    }

    /// A profile folder that is not the user name (a renamed account, a
    /// domain profile) is stripped by the folder's own name as well.
    #[test]
    fn a_profile_folder_other_than_the_user_name_is_stripped() {
        let p = on(r"C:\Users\mjsilva.CORP", "Maria", "PC-01");
        assert_eq!(p.strip(r"C:\Users\mjsilva.CORP\AppData"), r"C:\Users\<user>\AppData");
        assert_eq!(p.strip(r"E:\Users\MJSILVA.CORP\x"), r"E:\Users\<user>\x");
        assert_eq!(p.strip(r"C:\Users\Maria\x"), r"C:\Users\<user>\x");
    }

    /// A short name is not taken out of a longer one, nor out of words.
    #[test]
    fn names_inside_other_names_are_left_alone() {
        let p = on(r"C:\Users\Al", "Al", "LARP");
        assert_eq!(p.strip(r"C:\Users\Alice\x"), r"C:\Users\Alice\x");
        assert_eq!(p.strip(r"C:\Users\Al\x"), r"C:\Users\<user>\x");
        assert_eq!(p.strip("LARP_DLSS_PATH larpLarp"), "LARP_DLSS_PATH larpLarp");
        assert_eq!(p.strip("on larp, ok"), "on <computer>, ok");
    }

    /// Names with letters outside ASCII are found as written and in either case.
    #[test]
    fn names_outside_ascii_are_stripped() {
        let p = on(r"C:\Users\José", "José", "ÉQUIPE");
        assert_eq!(p.strip(r"C:\Users\José\x C:\USERS\JOSÉ\y"), r"C:\Users\<user>\x C:\Users\<user>\y");
        assert_eq!(p.strip("pc équipe"), "pc <computer>");
    }

    /// No variables: the text is left as it is.
    #[test]
    fn nothing_known_strips_nothing() {
        let p = Private::of(None, None, None);
        assert_eq!(p.strip(r"C:\Users\Maria\x"), r"C:\Users\Maria\x");
    }
}

#[cfg(test)]
mod zip_tests {
    use super::write_zip;

    fn u16_at(b: &[u8], i: usize) -> u16 {
        u16::from_le_bytes([b[i], b[i + 1]])
    }
    fn u32_at(b: &[u8], i: usize) -> u32 {
        u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
    }

    /// Each entry read back from the zip by its central directory: method,
    /// sizes and CRC agree, and a deflated entry inflates to the original.
    #[test]
    fn the_zip_is_compressed_and_reads_back() {
        let log: Vec<u8> = (0..20_000)
            .flat_map(|i| format!("INFO frame {i}: 16.6 ms, gpu 12.1 ms\r\n").into_bytes())
            .collect();
        // 1 MB of varied text, eight times: deflate's 32 KB window misses the
        // repeats (8 MB deflated is well over 2 MB), LZMA's dictionary takes them.
        let mut seed = 0x2545_F491_u32;
        let block: Vec<u8> = (0..1 << 20)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                b"abcdefghijklmnopqrstuvwxyz0123456789 \n"[(seed % 38) as usize]
            })
            .collect();
        let debug_log = block.repeat(8);
        let entries = vec![
            ("logs/play.log".to_owned(), log.clone()),
            ("empty.ini".to_owned(), Vec::new()),
            ("tiny.ini".to_owned(), b"a=1".to_vec()),
            ("logs/debug.log".to_owned(), debug_log.clone()),
        ];
        let path = std::env::temp_dir().join(format!("larp-ziplogs-zip-{}.zip", std::process::id()));
        write_zip(&path, &entries, true).expect("the zip written");
        let zip = std::fs::read(&path).expect("the zip read");
        let _ = std::fs::remove_file(&path);
        assert!(zip.len() < log.len() / 10 + (2 << 20), "{} bytes for {} + {} bytes of logs", zip.len(), log.len(), debug_log.len());
        let mut methods = Vec::new();

        let end = zip.len() - 22;
        assert_eq!(u32_at(&zip, end), 0x0605_4B50, "end of central directory");
        assert_eq!(u16_at(&zip, end + 10) as usize, entries.len());
        let mut at = u32_at(&zip, end + 16) as usize;
        for (name, raw) in &entries {
            assert_eq!(u32_at(&zip, at), 0x0201_4B50, "central header of {name}");
            let method = u16_at(&zip, at + 10);
            methods.push(method);
            let crc = u32_at(&zip, at + 16);
            let packed = u32_at(&zip, at + 20) as usize;
            let size = u32_at(&zip, at + 24) as usize;
            let name_len = u16_at(&zip, at + 28) as usize;
            let local = u32_at(&zip, at + 42) as usize;
            assert_eq!(&zip[at + 46..at + 46 + name_len], name.as_bytes());
            assert_eq!(size, raw.len(), "{name}");
            assert_eq!(crc, zlib_rs::crc32::crc32(0, raw), "{name}");
            // The local header says the same.
            assert_eq!(u16_at(&zip, local + 8), method, "{name}");
            assert_eq!(u32_at(&zip, local + 18) as usize, packed, "{name}");
            let start = local + 30 + u16_at(&zip, local + 26) as usize;
            let data = &zip[start..start + packed];
            let got = match method {
                0 => data.to_vec(),
                8 => {
                    let mut out = vec![0u8; size];
                    let config = zlib_rs::InflateConfig { window_bits: -15 };
                    let (got, rc) = zlib_rs::decompress_slice(&mut out, data, config);
                    assert_eq!(rc, zlib_rs::ReturnCode::Ok, "{name}");
                    got.to_vec()
                }
                14 => {
                    use std::io::Read as _;
                    assert_eq!(u16_at(&zip, at + 8) & 2, 2, "{name}: the end marker flag");
                    assert_eq!(&data[2..4], &[5, 0], "{name}: five property bytes");
                    let dict = u32_at(data, 5);
                    let mut reader =
                        lzma_rust2::LzmaReader::new_with_props(&data[9..], size as u64, data[4], dict, None)
                            .expect("an LZMA stream");
                    let mut got = Vec::new();
                    reader.read_to_end(&mut got).expect("the stream read");
                    got
                }
                m => panic!("{name}: method {m}"),
            };
            assert_eq!(&got, raw, "{name}");
            at += 46 + name_len;
        }
        assert_eq!(methods, [8, 0, 0, 14], "play.log deflated, the small files stored, the debug log LZMA");
    }
}

#[cfg(test)]
mod upload_tests {
    use super::*;

    const TIME: std::time::Duration = std::time::Duration::from_secs(60);

    fn line(second: u32, level: &str, said: &str) -> String {
        format!("\u{1b}[2m2026-12-2{}T{:02}:{:02}:{:02}.{:06}Z\u{1b}[0m {level:>5} {said}\n", 8 + second / 3600, (23 + second / 3600) % 24, second / 60 % 60, second % 60, second * 7 % 1000)
    }

    /// Ten minutes across midnight: three lines a second that say little, a speed a second, a warning now and then.
    fn session() -> String {
        let mut log = "run: started 20261228-230000, LumeGX 1.0.17 (commit 0123456789ab)\n".to_owned();
        for s in 3300..3900u32 {
            for busy in ["larp_gpu::tabledirect: descriptor tables bound by offset: 0 of", "larp_gpu::submitwork: submission work per submission: 0.5 ms,", "larp_gpu::host: indirect mesh dispatches"] {
                log += &line(s, "INFO", &format!("{busy} {}", s % 5));
            }
            log += &line(s, "INFO", &format!("larp_gpu::host: {}.3 fps, 16.7 ms/frame (1.2 ms preparing), 2400 draws/frame", 50 + s % 9));
            if s % 10 == 0 {
                log += &line(s, "WARN", &format!("larp_gpu::regions: title memory read inside a buffer the GPU owns {s}"));
                log += &line(s, "ERROR", "larp_gpu::draw: dispatch: dropped, no host pipeline");
            }
        }
        log
    }

    fn entries() -> Vec<(String, Vec<u8>)> {
        let old = |run: &str| (format!("logs/play-{run}.log"), format!("run: started {run}, LumeGX\n{}", line(1, "INFO", "larp: an old run")).into_bytes());
        vec![
            ("logs/play.log".to_owned(), session().into_bytes()),
            old("20261225-201010"),
            old("20261225-234057"),
            ("logs/play-out.log".to_owned(), b"what the game printed\n".to_vec()),
            ("data/T/crashes.log".to_owned(), b"unix time 1, process 2\n".to_vec()),
        ]
    }

    /// The text of a play log of `entries`, from its columns.
    fn text(entries: &[(String, Vec<u8>)], name: &str) -> String {
        let columns = &entries.iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("no {name}")).1;
        let mut text = Vec::new();
        crate::cols::read(columns, &mut text).expect("columns");
        String::from_utf8(text).unwrap()
    }

    fn plain(text: &str) -> String {
        text.replace("\u{1b}[2m", "").replace("\u{1b}[0m", "")
    }

    fn count(log: &str, words: &str) -> usize {
        log.lines().filter(|l| l.contains(words)).count()
    }

    /// A crash goes whole: every line of every play log comes back from its columns, and the other files are as they were.
    #[test]
    fn an_upload_of_a_crash_has_every_line_as_columns() {
        let (before, mut after) = (entries(), entries());
        assert!(for_upload(&mut after, false, &[], TIME).is_empty());
        let names: Vec<&str> = after.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["logs/play.log.cols1", "logs/play-20261225-201010.log.cols1", "logs/play-20261225-234057.log.cols1", "logs/play-out.log", "data/T/crashes.log"]);
        for (was, now) in before.iter().zip(&after) {
            match now.0.strip_suffix(COLUMNS) {
                Some(_) => assert_eq!(text(&after, &now.0), plain(&String::from_utf8_lossy(&was.1)), "{}", now.0),
                None => assert_eq!(was, now),
            }
        }
        // Far smaller once deflated, which is what it is for.
        let (text, columns) = (packed(&before[0].1, false).data.len(), packed(&after[0].1, false).data.len());
        assert!(columns * 2 < text, "{columns} of {text}");
    }

    /// A session that ended in order is thinned, with every warning, error and speed still there; the kept logs of bad endings are not.
    #[test]
    fn an_upload_of_a_session_is_thinned_and_keeps_what_matters() {
        let (before, mut after) = (entries(), entries());
        assert!(for_upload(&mut after, true, &[], TIME).is_empty());
        let (whole, thinned) = (plain(&String::from_utf8_lossy(&before[0].1)), text(&after, "logs/play.log.cols1"));
        assert!(thinned.starts_with("log thinned for upload: ") && thinned.len() * 2 < whole.len());
        for words in [" WARN ", "ERROR ", " fps, ", "run: started"] {
            assert!(count(&whole, words) > 0 && count(&thinned, words) == count(&whole, words), "{words}");
        }
        assert!(count(&thinned, "descriptor tables bound") < count(&whole, "descriptor tables bound") / 3);
        assert_eq!(text(&after, "logs/play-20261225-201010.log.cols1"), plain(&String::from_utf8_lossy(&before[1].1)));
    }

    #[test]
    fn an_old_log_the_intake_has_is_left_out() {
        let mut after = entries();
        for_upload(&mut after, false, &["20261225-201010", "", "play", "20260101-000000"], TIME);
        let names: Vec<&str> = after.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["logs/play.log.cols1", "logs/play-20261225-234057.log.cols1", "logs/play-out.log", "data/T/crashes.log"]);
    }

    /// Too large, or out of time: the text itself, and said. No log is lost to the format.
    #[test]
    fn a_log_that_cannot_go_as_columns_goes_as_its_text() {
        let (before, mut after) = (entries(), entries());
        let failed = for_upload(&mut after, false, &[], std::time::Duration::ZERO);
        assert_eq!(failed, ["logs/play.log", "logs/play-20261225-201010.log", "logs/play-20261225-234057.log"]);
        assert_eq!(after, before);
        // Out of time in the middle of a long one: the same.
        let mut long = vec![("logs/play.log".to_owned(), session().repeat(40).into_bytes())];
        assert_eq!(for_upload(&mut long, false, &[], std::time::Duration::from_micros(300)), ["logs/play.log"]);
        assert!(long[0].1.starts_with(b"run: started "));
    }

    /// What a log may hold: nothing, no line break at its end, a line cut off, the format's own marks, a time that cannot be.
    #[test]
    fn any_text_comes_back_from_its_columns() {
        let whole = session();
        let cut = &whole[..whole.len() - 40];
        let odd = ["", "\n", "no line break at the end", "\u{1}\u{2}\u{3}\u{4}\u{5} marks 5a\n", "2026-12-28T25:61:61.000000Z  INFO a time that cannot be\n", "9".repeat(5000).as_str(), cut, "\r\n\r\n", "é 1.5 １２３ ٣\n"].map(str::to_owned);
        for log in odd {
            let mut one = vec![("logs/play.log".to_owned(), log.clone().into_bytes())];
            assert!(for_upload(&mut one, false, &[], TIME).is_empty(), "{log:?}");
            assert_eq!(text(&one, "logs/play.log.cols1"), plain(&log), "{:?}", &log[..log.len().min(60)]);
        }
        // Bytes that are no text at all, and every way of cutting a log short.
        let mut seed = 0x9E37_79B9u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        const MARKS: &[u8] = b"0123456789.\n\x1b[m;:TZ- \x01\x03\x05a";
        for round in 0..3000 {
            let junk: Vec<u8> = (0..next() % 200).map(|_| if round % 2 == 0 { next() as u8 } else { MARKS[next() as usize % MARKS.len()] }).collect();
            let mut columns = Vec::new();
            crate::cols::pack(&junk[..], &mut columns).unwrap();
            assert!(crate::cols::same(&columns, &junk[..]), "{junk:?}");
            // (Columns that are junk themselves are refused or read, never a panic.)
            let _ = crate::cols::read(&junk, &mut Vec::new());
        }
        for end in (0..whole.len()).step_by(997) {
            let mut columns = Vec::new();
            crate::cols::pack(&whole.as_bytes()[..end], &mut columns).unwrap();
            assert!(crate::cols::same(&columns, &whole.as_bytes()[..end]), "{end}");
        }
        // The check does tell a difference.
        let mut columns = Vec::new();
        crate::cols::pack(whole.as_bytes(), &mut columns).unwrap();
        assert!(!crate::cols::same(&columns, whole.replacen("50.3 fps", "51.3 fps", 1).as_bytes()));
        assert!(!crate::cols::same(&columns, cut.as_bytes()));
    }
}
