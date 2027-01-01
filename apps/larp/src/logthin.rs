//! A normal session's log thinned for an automated upload: a few lines written about once a second are half
//! of a log's text, and say the same thing each time. Of each kind of dated INFO line one in [`EVERY`] is
//! kept. Kept whole: every line that is not a dated INFO line (warnings and errors among them), the speeds,
//! how evenly the frames came, the frame limits, the pipelines and the changes of settings ([`always`]), the last [`LAST`] of the log,
//! and every kind of line there are [`FEW`] or fewer of. A first line says that it was thinned.
//!
//! Only for a session that ended in order: a crash or a freeze is sent whole, the detail before it being what
//! is needed. The log on the disk is never changed.
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

/// Microseconds between two lines of one kind that are kept.
const EVERY: i64 = 30_000_000;
/// The end of the log that is kept whole, in microseconds.
const LAST: i64 = 120_000_000;
/// A kind of line with no more lines than this is kept whole.
const FEW: u32 = 60;

/// `line` without the colour codes larp writes into it.
fn uncoloured(line: &[u8]) -> Vec<u8> {
    let (mut out, mut i) = (Vec::with_capacity(line.len()), 0);
    while i < line.len() {
        if line[i] == 0x1b && line.get(i + 1) == Some(&b'[') {
            let end = i + 2 + line[i + 2..].iter().take_while(|c| c.is_ascii_digit() || **c == b';').count();
            if line.get(end) == Some(&b'm') {
                i = end + 1;
                continue;
            }
        }
        out.push(line[i]);
        i += 1;
    }
    out
}

/// The microseconds of the day of a line that starts as `2026-12-30T10:00:00.000005Z`.
fn time(line: &[u8]) -> Option<i64> {
    const FORM: &[u8; 27] = b"0000-00-00T00:00:00.000000Z";
    if line.len() < 27 || !line.iter().zip(FORM).all(|(c, f)| if *f == b'0' { c.is_ascii_digit() } else { c == f }) {
        return None;
    }
    let n = |a: usize, b: usize| line[a..b].iter().fold(0i64, |n, c| n * 10 + i64::from(c - b'0'));
    Some(((n(11, 13) * 60 + n(14, 16)) * 60 + n(17, 19)) * 1_000_000 + n(20, 26))
}

fn has(line: &[u8], words: &[u8]) -> bool {
    line.windows(words.len()).any(|w| w == words)
}

/// Whether a dated INFO line (`said`: what follows its time and level) is kept whatever there is of it: a
/// speed, how evenly the frames came (the hitches), the frame limits, a line of the pipelines' module, a change of settings. The words here are the
/// ones the game writes them with: a test holds them against the code that does.
fn always(said: &[u8]) -> bool {
    (has(said, b" fps, ") && has(said, b" ms/frame"))
        || has(said, b"times between presents over ")
        || has(said, b"frame limits: ")
        || said.starts_with(b"larp_gpu::pipeline") || has(said, b"settings: menu: ")
}

/// A line read: when it was written (microseconds since the first day's start), and the kind it is thinned
/// by: none for a line that is always kept.
fn read(line: &[u8], day: &mut (i64, i64)) -> (Option<i64>, Option<u64>) {
    let line = uncoloured(line);
    let Some(of_day) = time(&line) else { return (None, None) };
    // (Past midnight the time of day begins again.)
    if of_day + 43_200_000_000 < day.1 {
        day.0 += 86_400_000_000;
    }
    day.1 = of_day;
    let at = Some(day.0 + of_day);
    let rest = line[27..].trim_ascii_start();
    let Some(said) = rest.strip_prefix(b"INFO ") else { return (at, None) };
    if always(said) {
        return (at, None);
    }
    // The line with each number in it as one mark: two lines that differ in their numbers alone are one kind.
    let mut kind = std::collections::hash_map::DefaultHasher::new();
    let mut i = 0;
    while i < said.len() {
        if said[i].is_ascii_digit() {
            while i < said.len() && (said[i].is_ascii_digit() || (said[i] == b'.' && said.get(i + 1).is_some_and(u8::is_ascii_digit))) {
                i += 1;
            }
            0u8.hash(&mut kind);
        } else {
            said[i].hash(&mut kind);
            i += 1;
        }
    }
    (at, Some(kind.finish()))
}

/// `log` thinned, with a first line that says so; none where no line of it would go.
pub fn thin(log: &[u8]) -> Option<Vec<u8>> {
    let (mut counts, mut last, mut day) = (HashMap::<u64, u32>::new(), 0i64, (0i64, 0i64));
    let lines: Vec<(&[u8], Option<i64>, Option<u64>)> = log
        .split(|c| *c == b'\n')
        .map(|line| {
            let (at, kind) = read(line, &mut day);
            last = last.max(at.unwrap_or(0));
            if let Some(kind) = kind {
                *counts.entry(kind).or_default() += 1;
            }
            (line, at, kind)
        })
        .collect();
    let mut kept_at = HashMap::<u64, i64>::new();
    let mut kept: Vec<&[u8]> = Vec::with_capacity(lines.len());
    for (line, at, kind) in &lines {
        let keep = match (at, kind) {
            (Some(at), Some(kind)) => {
                let due = kept_at.get(kind).is_none_or(|before| at - before >= EVERY);
                if due {
                    kept_at.insert(*kind, *at);
                }
                due || counts[kind] <= FEW || *at > last - LAST
            }
            _ => true,
        };
        if keep {
            kept.push(line);
        }
    }
    if kept.len() == lines.len() {
        return None;
    }
    let mut out = format!(
        "log thinned for upload: {} of {} lines. Of each kind of INFO line one in 30 seconds; whole are warnings, errors, speeds, times between frames, frame limits, pipelines, the last 2 minutes and every kind of {FEW} lines or fewer\n",
        kept.len(),
        lines.len()
    )
    .into_bytes();
    out.extend_from_slice(&kept.join(&b'\n'));
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(second: u32, level: &str, said: &str) -> String {
        format!("2026-12-2{}T{:02}:{:02}:{:02}.000000Z {level:>5} {said}\n", 8 + second / 3600, (23 + second / 3600) % 24, second / 60 % 60, second % 60)
    }

    /// Ten minutes of play across midnight, with the three lines that are half of a log once a second.
    fn session() -> String {
        let mut log = "launcher plan: resolution=\"2560x1440\"\nlauncher       settings at the start: upscaler=fsr3\nlauncher       preset at the start: balanced, ratings 10\nrun: started 20261228-230000, LumeGX 1.0.17 (commit 0123456789ab)\n".to_owned();
        for s in 3300..3900u32 {
            log += &line(s, "INFO", &format!("larp_gpu::tabledirect: descriptor tables bound by offset: {} of {s}", s % 3));
            log += &format!("\u{1b}[2m2026-12-2{}T{:02}:{:02}:{:02}.000001Z\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m \u{1b}[2mlarp_gpu::submitwork\u{1b}[0m: submission work per submission: 0.{s} ms\n", 8 + s / 3600, (23 + s / 3600) % 24, s / 60 % 60, s % 60);
            log += &line(s, "INFO", "larp_gpu::host: indirect mesh dispatches 0");
            log += &line(s, "INFO", &format!("larp_gpu::host: {}.3 fps, 16.7 ms/frame (1.2 ms preparing), 2400 draws/frame", 50 + s % 9));
            if s % 5 == 0 {
                log += &line(s, "INFO", &format!("larp_gpu::host: times between presents over 161 frames: shortest 12.6 ms, median 29.4, 95th percentile 51.7, 99th 56.6, longest 64.0; change from one to the next: median 6.3 ms, 95th percentile 26.2, largest 35.1; {} over 50 ms", s % 7));
            }
            log += &line(s, "INFO", "larp_gpu::host: frame limits: 16.7 ms a frame: card busy 8.3, idle 0.4; picture FSR 3, cap 60");
            if s % 10 == 0 {
                log += &line(s, "INFO", &format!("larp_gpu::pipeline::make: pipelines: made {s}"));
                log += &line(s, "WARN", &format!("larp_gpu::regions: title memory read inside a buffer the GPU owns {s}"));
            }
            if s % 15 == 0 {
                log += &line(s, "INFO", &format!("larp_gpu::hostmem: card memory: the card's own {s} MB in use"));
                log += "Mod Kerosene says something of its own\n";
            }
            if s % 100 == 0 {
                log += &line(s, "ERROR", "larp_gpu::draw: dispatch: dropped, no host pipeline");
                log += &line(s, "INFO", "larp_hle::settings::menu: settings: menu: upscaler fsr3 -> dlss, now");
            }
        }
        log + &line(3900, "INFO", "larp_hle::modules::lifecycle: title: ending (suspended)")
    }

    fn count(log: &str, words: &str) -> usize {
        log.lines().filter(|l| l.contains(words)).count()
    }

    #[test]
    fn a_session_is_thinned_and_what_matters_stays_whole() {
        let whole = session();
        let thinned = String::from_utf8(thin(whole.as_bytes()).expect("thinned")).unwrap();
        assert!(thinned.starts_with("log thinned for upload: ") && thinned.len() * 3 < whole.len() * 2, "{} of {}", thinned.len(), whole.len());
        for words in [" WARN ", "ERROR ", " fps, ", "times between presents over ", "frame limits: ", "larp_gpu::pipeline", "settings: menu: ", "card memory", "Mod Kerosene", "run: started", "launcher plan", "settings at the start: ", "preset at the start: ", "title: ending"] {
            assert!(count(&whole, words) > 0 && count(&thinned, words) == count(&whole, words), "{words}: {} of {}", count(&thinned, words), count(&whole, words));
        }
        // (The card's memory: 40 lines, a kind of few.) The three busy kinds: one in 30 seconds, and the last 2 minutes whole.
        for words in ["descriptor tables bound", "submission work per", "indirect mesh dispatches"] {
            assert_eq!(count(&whole, words), 600);
            assert_eq!(count(&thinned, words), 17 + 119, "{words}");
        }
        // What is kept is as it was written, colour codes and all, and in its order.
        let mut rest = whole.lines();
        for kept in thinned.lines().skip(1) {
            assert!(rest.any(|l| l == kept), "{kept}");
        }
        assert!(thinned.ends_with("title: ending (suspended)\n"));
    }

    #[test]
    fn a_log_with_nothing_to_thin_is_left_as_it_is() {
        assert_eq!(thin(b""), None);
        assert_eq!(thin(b"run: started 20261228-230000, LumeGX\nno time here\n"), None);
        let short: String = (0..50).map(|s| line(s, "INFO", "larp_gpu::host: indirect mesh dispatches 0")).collect();
        assert_eq!(thin(short.as_bytes()), None, "all of it is the last two minutes");
        // Cut in the middle of a line, or of a character: no panic.
        let whole = session();
        for end in (0..4000).chain(whole.len() - 300..whole.len()) {
            let _ = thin(&whole.as_bytes()[..end]);
        }
    }

    /// The speeds and the frame limits are kept by their words: if the code that writes them words them
    /// anew, this fails before a log is thinned of them.
    #[test]
    fn the_lines_kept_by_their_words_are_still_written_so() {
        let host = include_str!("../../../crates/larp-gpu/src/host.rs");
        assert!(host.contains("\"{fps:.1} fps, {ms:.1} ms/frame ("), "the speed line");
        assert!(host.contains("\"frame limits: {:.1} ms a frame: "), "the frame limits line");
        assert!(host.contains("\"times between presents over {} frames: "), "the line of the times between frames");
        assert!(include_str!("../../../crates/larp-hle/src/settings/menu.rs").contains("\"settings: menu: {} {was} -> {now}, {when}\""), "the settings line");
        assert!(always(b"larp_gpu::host: 59.9 fps, 16.7 ms/frame (1.2 ms preparing"));
        assert!(always(b"larp_gpu::host: times between presents over 161 frames: shortest 12.6 ms"));
        assert!(always(b"larp_gpu::pipeline::make: pipelines: listed and made"));
        assert!(!always(b"larp_gpu::host: indirect mesh dispatches 0"));
    }
}
