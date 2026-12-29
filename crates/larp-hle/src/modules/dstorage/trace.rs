//! `LARP_DSTORAGE_TRACE=<file>`: every storage read and every batch of the title's streamer, with
//! their times, as lines of text to play through another order of the queue without the game. Off, it
//! costs one look at a value read once.

use std::fs::File;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// A read as it is written down. Times in microseconds.
pub(super) struct Read {
    pub(super) queue: u64,
    pub(super) number: u64,
    /// The file by its hash (0: from memory), and where in it.
    pub(super) file: u64,
    pub(super) offset: u64,
    pub(super) packed: u32,
    pub(super) size: u32,
    pub(super) options: u64,
    /// Whether it writes a texture level that is on its way, not memory of the title's.
    pub(super) texture: bool,
    pub(super) waited: Duration,
    pub(super) ran: Duration,
    /// Of that: for the game's file, for the store of unpacked textures, zlib, textures.
    pub(super) spent: [Duration; 4],
}

/// Lines are kept until there are so many bytes of them, and no more than [`MOST`] are written.
const KEPT: usize = 1 << 20;
const MOST: u64 = 1 << 30;

struct Trace {
    from: Instant,
    /// Lines to be written, and the file, each with a lock of its own: no worker waits for the drive
    /// but the one that writes.
    lines: Mutex<String>,
    file: Mutex<File>,
    written: AtomicU64,
}

impl Trace {
    fn create(path: &str) -> std::io::Result<Trace> {
        let mut file = File::create(path)?;
        writeln!(
            file,
            "R\tqueue\tnumber\tfile\toffset\tpacked\tsize\toptions\ttexture\tdone_us\twaited_us\tran_us\tgame_us\tstore_us\tzlib_us\tunpack_us\n\
             B\tqueue\tnumber\tdone_us\tusable_after_us"
        )?;
        Ok(Trace { from: Instant::now(), lines: Mutex::default(), file: Mutex::new(file), written: AtomicU64::new(0) })
    }

    fn add(&self, line: std::fmt::Arguments) {
        if self.written.load(Relaxed) >= MOST {
            return;
        }
        let full = {
            let mut lines = self.lines.lock().unwrap_or_else(|e| e.into_inner());
            let _ = std::fmt::Write::write_fmt(&mut *lines, line);
            (lines.len() >= KEPT).then(|| std::mem::take(&mut *lines))
        };
        if let Some(full) = full {
            self.write(&full);
        }
    }

    fn write(&self, lines: &str) {
        self.written.fetch_add(lines.len() as u64, Relaxed);
        let _ = self.file.lock().unwrap_or_else(|e| e.into_inner()).write_all(lines.as_bytes());
    }

    fn read(&self, r: &Read) {
        let us = |d: Duration| d.as_micros();
        self.add(format_args!(
            "R\t{}\t{}\t{:x}\t{}\t{}\t{}\t{:#x}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            r.queue,
            r.number,
            r.file,
            r.offset,
            r.packed,
            r.size,
            r.options,
            u8::from(r.texture),
            us(self.from.elapsed()),
            us(r.waited),
            us(r.ran),
            us(r.spent[0]),
            us(r.spent[1]),
            us(r.spent[2]),
            us(r.spent[3]),
        ));
    }

    fn batch(&self, queue: u64, number: u64, after: Duration) {
        self.add(format_args!("B\t{queue}\t{number}\t{}\t{}\n", self.from.elapsed().as_micros(), after.as_micros()));
    }

    /// What is kept goes to the file.
    fn flush(&self) {
        let lines = std::mem::take(&mut *self.lines.lock().unwrap_or_else(|e| e.into_inner()));
        self.write(&lines);
    }
}

fn trace() -> Option<&'static Trace> {
    static TRACE: OnceLock<Option<Trace>> = OnceLock::new();
    TRACE
        .get_or_init(|| {
            let path = std::env::var("LARP_DSTORAGE_TRACE").ok()?;
            let path = Some(path.trim()).filter(|p| !p.is_empty() && *p != "0")?;
            match Trace::create(path) {
                Ok(trace) => {
                    tracing::info!(path, "dstorage: every read is written down (LARP_DSTORAGE_TRACE)");
                    Some(trace)
                }
                Err(error) => {
                    tracing::warn!(path, %error, "dstorage: the file for LARP_DSTORAGE_TRACE cannot be made");
                    None
                }
            }
        })
        .as_ref()
}

/// A read is done; `read` is only asked with a trace on.
pub(super) fn read(read: impl FnOnce() -> Read) {
    if let Some(trace) = trace() {
        trace.read(&read());
    }
}

/// The title could take the batch `number` of `queue` so long after its Submit.
pub(super) fn batch(queue: u64, number: u64, after: Duration) {
    if let Some(trace) = trace() {
        trace.batch(queue, number, after);
    }
}

/// Once a minute: what is kept is written, so that a run that is ended loses little.
pub(super) fn minute() {
    if let Some(trace) = trace() {
        trace.flush();
    }
}

#[cfg(test)]
#[test]
fn a_trace_holds_every_read_and_batch_in_the_columns_of_its_head() {
    let path = std::env::temp_dir().join(format!("larp-dstorage-trace-{}", std::process::id()));
    let trace = Trace::create(path.to_str().unwrap()).unwrap();
    let ms = Duration::from_millis;
    let read = Read {
        queue: 3,
        number: 7,
        file: 0xab,
        offset: 65536,
        packed: 100,
        size: 200,
        options: 1,
        texture: true,
        waited: ms(2),
        ran: ms(5),
        spent: [ms(3), ms(0), ms(1), ms(0)],
    };
    trace.read(&read);
    trace.batch(3, 8, ms(9));
    trace.flush();
    let text = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<Vec<&str>> = text.lines().map(|l| l.split('\t').collect()).collect();
    assert_eq!(lines.len(), 4);
    assert_eq!((lines[0].len(), lines[1].len()), (lines[2].len(), lines[3].len()));
    assert_eq!(lines[2][..9], ["R", "3", "7", "ab", "65536", "100", "200", "0x1", "1"]);
    assert_eq!(lines[2][10..], ["2000", "5000", "3000", "0", "1000", "0"]);
    assert_eq!((lines[3][1], lines[3][2], lines[3][4]), ("3", "8", "9000"));
    drop(trace);
    let _ = std::fs::remove_file(path);
}
