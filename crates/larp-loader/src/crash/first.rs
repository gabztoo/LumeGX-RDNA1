//! The first words of a crash report, written with nothing that can fail again: no memory asked for, no lock
//! waited for, a file opened at the start. (So an address stands there bare, but in our own program: a module's name is
//! asked of Windows' loader, whose lock another thread may hold for good. It is put in once the words are written.)
//! Then come, in the same way, the thread, the registers and the way up: where no report can be made of a fault (the
//! second thread to fail in a damaged process, say), that is all there will be.
//! And the guard against a report inside a report.
//!
//! A report asks for memory. Where the fault came of a damaged heap, that faulted too, its handler began a
//! report of the new fault, and so on until the stack was gone: the crash log then named the handler
//! (1.0.14, one player), and the first fault was lost.
//!
//! So a report begins with a line made on the stack: of an exception that nobody handles as a whole short
//! record in the crash log ([`record`]), which the full one then takes the place of ([`to_replace`]); of one that may
//! still be handled in the play log only ([`say`]). A second fault of the same thread under its own report gets none of its
//! own; if nobody handles it, the first one's record is made by the thread kept for that, whose part of the heap is
//! another, and the process ends ([`give_up`]).
//!
//! Windows' own search for a handler can fault as well, where the stack it goes up by is damaged: that fault is
//! searched for in the same way, faults at the same place, and so on until the stack is gone (1.0.14, one player: a
//! call of address 0 in a driver). The same fault inside its own search, [`SAME`] times, ends the process with the first
//! one's record ([`searching`]).

use super::*;
use std::fmt::Write as _;
use std::os::windows::fs::FileExt;
use std::sync::OnceLock;
use std::sync::atomic::AtomicU32;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, TerminateProcess};

pub(super) fn this_thread() -> u32 {
    // SAFETY: a plain query.
    unsafe { GetCurrentThreadId() }
}

/// Text on the stack; what does not fit is left out, and it ends with its line all the same. (Whoever has one is not inlined: the handler's own frame stays
/// small for a thread whose stack is at its end.)
pub(super) struct Line<const N: usize = 1024> {
    text: [u8; N],
    len: usize,
}

impl Line {
    pub(super) fn new() -> Line {
        Line::empty()
    }
}

impl<const N: usize> Line<N> {
    pub(super) fn empty() -> Self {
        Line { text: [0; N], len: 0 }
    }
    fn bytes(&self) -> &[u8] {
        &self.text[..self.len]
    }
}

impl<const N: usize> std::ops::Deref for Line<N> {
    type Target = str;
    /// (What did not fit may have been cut inside a character.)
    fn deref(&self) -> &str {
        let bytes = self.bytes();
        std::str::from_utf8(bytes).unwrap_or_else(|e| std::str::from_utf8(&bytes[..e.valid_up_to()]).unwrap_or(""))
    }
}

/// Room for a short record with the way up: 40 frames of 60 bytes, some blocks of our allocator, and what else stands
/// there.
const WHOLE: usize = 9 << 10;

impl<const N: usize> std::fmt::Write for Line<N> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        // (At a character's border: whoever reads the log as text would refuse all of it.)
        let n = s.floor_char_boundary(self.text.len() - self.len);
        self.text[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        if n < s.len() {
            // Full: the line ends in the room left, or in place of the last character.
            let mut end = self.len;
            if end == self.text.len() {
                end -= 1;
                while end > 0 && self.text[end] & 0xC0 == 0x80 {
                    end -= 1;
                }
            }
            self.text[end..].fill(b'\n');
            self.len = self.text.len();
        }
        Ok(())
    }
}

/// `s`, its first 300 bytes at most: room is kept for what matters more.
fn cut(s: &str) -> &str {
    &s[..s.floor_char_boundary(300)]
}

/// Our own program, looked up at the start: where it lies, how large it is, its name.
static OURS: OnceLock<(usize, usize, String)> = OnceLock::new();
/// Our own program's file, Windows' folder and our program's, as they are named ([`foreign`]).
static HOMES: OnceLock<[String; 3]> = OnceLock::new();
/// Whether RDNative's DLLs lie beside our program, put there by the launcher ([`experimental`]).
static RDNATIVE: OnceLock<bool> = OnceLock::new();
/// Where Windows' ntdll lies, whose code searches for an exception's handler, and how large it is.
static NTDLL: OnceLock<(usize, usize)> = OnceLock::new();

/// Where the module `name` lies (null: this program) and how large it is.
fn image(name: *const u16) -> Option<(usize, usize)> {
    // SAFETY: a terminated name or null, and an image that stays mapped: the headers of it.
    unsafe {
        let base = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(name) as usize;
        if base == 0 {
            return None;
        }
        let headers = base + ((base + 0x3C) as *const u32).read_unaligned() as usize;
        // (`SizeOfImage`.)
        Some((base, ((headers + 0x50) as *const u32).read_unaligned() as usize))
    }
}

fn note_ours() {
    if let Some(ntdll) = image(windows_sys::w!("ntdll.dll")) {
        let _ = NTDLL.set(ntdll);
    }
    // (The launcher's note of what it put there: without it a `dxgi.dll` is ReShade's or another's.)
    let _ = RDNATIVE.set(std::path::Path::new(&homes()[2]).join("rdnative-placed.txt").is_file());
    let Some((base, size)) = image(null_mut()) else { return };
    let name = std::env::current_exe().ok().and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned()));
    let _ = OURS.set((base, size, name.unwrap_or_else(|| "larp.exe".into())));
}

fn homes() -> &'static [String; 3] {
    HOMES.get_or_init(|| {
        let own = std::env::current_exe().map_or(String::new(), |p| p.to_string_lossy().into_owned());
        let folder = own[..own.rfind('\\').map_or(0, |at| at + 1)].to_owned();
        [own, std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()) + "\\", folder]
    })
}

/// The file of the module `address` is in, in `path`, and where that is loaded. Asks Windows' loader.
fn file(address: usize, path: &mut [u16; 260]) -> Option<(&[u16], usize)> {
    use windows_sys::Win32::System::Diagnostics::Debug::RtlPcToFileHeader;
    #[cfg(test)]
    super::tests_heap::wait_for_names();
    let mut base = null_mut();
    // SAFETY: looks the address up among the loaded images.
    unsafe { RtlPcToFileHeader(address as *const _, &mut base) };
    // SAFETY: a loaded image, and the buffer's length.
    let len = if base.is_null() { 0 } else { unsafe { GetModuleFileNameW(base as HMODULE, path.as_mut_ptr(), path.len() as u32) } };
    (len > 0).then(|| (&path[..len as usize], base as usize))
}

fn name(path: &[u16]) -> &[u16] {
    path.iter().rposition(|&c| c == u16::from(b'\\')).map_or(path, |at| &path[at + 1..])
}

fn letters(name: &[u16]) -> impl Iterator<Item = char> {
    char::decode_utf16(name.iter().copied()).map(|c| c.ok().filter(|c| !c.is_control()).unwrap_or('?'))
}

/// Whether `path` begins with `with`, whatever the case.
fn begins(path: &[u16], with: &str) -> bool {
    let mut path = letters(path).flat_map(char::to_lowercase);
    with.chars().flat_map(char::to_lowercase).all(|c| path.next() == Some(c))
}

/// Whether `path` is a file of RDNative, the experimental driver the launcher offers: in its folder beside our program,
/// or one of the DLLs the launcher puts beside it.
fn experimental(path: &[u16], folder: &str, placed: bool) -> bool {
    const DLLS: [&str; 3] = ["d3d12.dll", "dxgi.dll", "d3d11.dll"];
    const FOLDER: &str = "RDNative\\";
    let Some(rest) = path.get(folder.encode_utf16().count()..).filter(|_| !folder.is_empty() && begins(path, folder)) else { return false };
    begins(rest, FOLDER) || placed && DLLS.iter().any(|dll| rest.len() == dll.len() && begins(rest, dll))
}

/// What another program's file had to do with a fault.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    /// The fault is in the file itself.
    In,
    /// It is in what the file had called: Windows, a driver, or code in no file.
    Called,
    /// Nothing but Windows' code is on the way up, and the thread was begun in the file.
    Began,
}

/// Another program's file: its name, and its part in the fault.
pub(super) struct Foreign {
    pub(super) name: Line,
    pub(super) part: Part,
}

/// The file the fault was in, or that called Windows into it, where it is neither Windows' (its drivers are), LumeGX's
/// nor the title's: a mod, an overlay or the experimental driver. Frames further out only say that it was there. Where
/// Windows alone is on the way up, the file the thread was `begun` in.
#[inline(never)]
pub(super) fn foreign(frames: &[u64], begun: usize) -> Option<Foreign> {
    let [own, windows, folder] = homes();
    for (n, at) in frames.iter().map(|&pc| pc as usize).chain([begun]).enumerate() {
        let mut path = [0u16; 260];
        // (A hook's own code is in no file: who called it is.)
        let Some((path, _)) = file(at, &mut path) else { continue };
        if begins(path, windows) {
            continue;
        }
        let name = name(path);
        // A program's own runtime: who called it is the next frame.
        if begins(name, "msvcp140") || begins(name, "vcruntime140") {
            continue;
        }
        if super::OURS.iter().any(|ours| begins(name, ours)) || path.len() == own.encode_utf16().count() && begins(path, own) {
            return None;
        }
        let mut said = Line::new();
        letters(name).for_each(|c| _ = said.write_char(c));
        if experimental(path, folder, RDNATIVE.get() == Some(&true)) {
            let _ = said.write_str(" of RDNative, the experimental driver");
        }
        let part = match n {
            n if n == frames.len() => Part::Began,
            0 => Part::In,
            _ => Part::Called,
        };
        return Some(Foreign { name: said, part });
    }
    None
}

/// The lines of a record on [`foreign`]'s file: the one the launcher reads, and its part in the fault of that `code` in
/// words, with no more in them than is known.
pub(super) fn foreign_said(to: &mut impl std::fmt::Write, file: &Foreign, code: i32) {
    let Foreign { name, part } = file;
    let name: &str = name;
    let _ = write!(to, "{FOREIGN_LINE}{name}\n  ");
    let _ = match (part, code) {
        // (Windows finds the damage at some later call: whoever makes that need not have done it.)
        (Part::In | Part::Called, HEAP_CORRUPTION) => {
            write!(to, "the damaged heap was noticed at a call of {name}; who damaged it is not known")
        }
        (Part::Began, HEAP_CORRUPTION) => {
            write!(to, "the damaged heap was noticed on a thread that {name} began; who damaged it is not known")
        }
        (Part::In, _) => write!(to, "the crash happened in {name}"),
        (Part::Called, _) => write!(to, "the crash happened in code that {name} had called: Windows', a driver's or another's"),
        (Part::Began, _) => write!(to, "the crash happened in Windows' code or a driver's, on a thread that {name} began"),
    };
    let _ = to.write_str("; that file is not part of LumeGX\n");
}

/// The thread `id`: its name, if it has one, and where it was begun.
pub(super) fn thread_said(to: &mut impl std::fmt::Write, id: u32, named: bool) {
    use windows_sys::Wdk::System::Threading::{NtQueryInformationThread, ThreadNameInformation};
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenThread, THREAD_QUERY_INFORMATION};
    let _ = write!(to, "  thread {id}");
    // SAFETY: a plain open; closed below.
    let thread = unsafe { OpenThread(THREAD_QUERY_INFORMATION, 0, id) };
    if thread.is_null() {
        let _ = to.write_char('\n');
        return;
    }
    // Into memory of ours (`GetThreadDescription` takes some of Windows' heap): the length in bytes, where the name lies
    // in it, then the name. One too long for it is not given.
    let mut held = [0u64; 66];
    // SAFETY: the buffer and its size.
    let status = unsafe {
        NtQueryInformationThread(thread, ThreadNameInformation, held.as_mut_ptr().cast(), size_of_val(&held) as u32, null_mut())
    };
    let len = held[0] as u16 as usize / 2;
    if status >= 0 && len > 0 && len <= 256 {
        // SAFETY: the buffer behind its first two words, which holds that many units.
        let name = unsafe { std::slice::from_raw_parts(held[2..].as_ptr().cast::<u16>(), len) };
        let _ = to.write_str(" \"");
        letters(name).take(48).for_each(|c| _ = to.write_char(c));
        let _ = to.write_char('"');
    }
    let begun = crate::stacks::start_of(thread);
    // SAFETY: opened above.
    unsafe { CloseHandle(thread) };
    if begun != 0 {
        let _ = to.write_str(", begun in ");
        somewhere(to, begun, named);
    }
    let _ = to.write_char('\n');
}

/// Where the thread `id` was begun; 0 where that is not known.
pub(super) fn begun(id: u32) -> usize {
    use windows_sys::Win32::System::Threading::{OpenThread, THREAD_QUERY_INFORMATION};
    // SAFETY: a plain open and close.
    unsafe {
        let thread = OpenThread(THREAD_QUERY_INFORMATION, 0, id);
        if thread.is_null() {
            return 0;
        }
        let begun = crate::stacks::start_of(thread);
        windows_sys::Win32::Foundation::CloseHandle(thread);
        begun
    }
}

/// `address` with its module's name ([`named_place`]), or with ours alone.
fn somewhere(to: &mut impl std::fmt::Write, address: usize, named: bool) {
    if named {
        named_place(to, address);
    } else {
        place(to, address);
    }
}

/// The stack of the thread `failed`: this one's, or that of the one that waits for this one's report.
fn stack_of(failed: u32) -> Option<(usize, usize)> {
    if failed == this_thread() {
        let (mut low, mut high) = (0, 0);
        // SAFETY: this thread's stack bounds.
        unsafe { GetCurrentThreadStackLimits(&mut low, &mut high) };
        return Some((low, high));
    }
    let [_, low, high, thread] = HANDED.each_ref().map(|v| v.load(Ordering::Acquire));
    (thread == failed as usize).then_some((low, high))
}

/// What stands behind the first words and needs no way up: the thread, the registers, what the kind of failure tells,
/// our allocator's blocks. Nothing in it can fault.
///
/// # Safety
/// As [`fault`].
#[inline(never)]
unsafe fn known(to: &mut impl std::fmt::Write, info: *const EXCEPTION_POINTERS, failed: u32, named: bool) {
    // SAFETY: the caller's.
    let context = unsafe { &*(*info).ContextRecord };
    thread_said(to, failed, named);
    let c = context;
    for (n, (name, value)) in [
        ("rax", c.Rax), ("rbx", c.Rbx), ("rcx", c.Rcx), ("rdx", c.Rdx), ("rsi", c.Rsi), ("rdi", c.Rdi), ("rsp", c.Rsp), ("rbp", c.Rbp),
        ("r8", c.R8), ("r9", c.R9), ("r10", c.R10), ("r11", c.R11), ("r12", c.R12), ("r13", c.R13), ("r14", c.R14), ("r15", c.R15),
    ]
    .into_iter()
    .enumerate()
    {
        let _ = write!(to, "{}{name} {value:#x}{}", if n % 8 == 0 { "  " } else { " " }, if n % 8 == 7 { "\n" } else { "" });
    }
    // SAFETY: the caller's.
    unsafe { words::kind(to, info) };
    words::blocks(to, context);
}

/// The way up, and whose code is on it. A damaged stack may fault here: what is known without it is written by then.
///
/// # Safety
/// As [`fault`].
#[inline(never)]
unsafe fn way_up(to: &mut impl std::fmt::Write, info: *const EXCEPTION_POINTERS, failed: u32, named: bool) {
    // SAFETY: the caller's.
    let (code, context) = unsafe { ((*(*info).ExceptionRecord).ExceptionCode, &*(*info).ContextRecord) };
    let Some((low, high)) = stack_of(failed) else { return };
    let mut frames = [0u64; MAX_FRAMES];
    let mut n = 0;
    let mut at = Aligned16(*context);
    while n < MAX_FRAMES {
        frames[n] = at.0.Rip;
        let _ = write!(to, "  #{n:<2} ");
        somewhere(to, at.0.Rip as usize, named);
        let _ = to.write_char('\n');
        n += 1;
        if !step(&mut at.0, low, high) || at.0.Rip == 0 {
            break;
        }
    }
    if named && let Some(file) = foreign(&frames[..n], begun(failed)) {
        foreign_said(to, &file, code);
    }
}

/// The place in our own program, else the bare address: whether it is ours.
fn place(to: &mut impl std::fmt::Write, address: usize) -> bool {
    if let Some((base, size, name)) = OURS.get()
        && (*base..base + size).contains(&address)
    {
        let _ = write!(to, "{}+{:#x}", cut(name), address - base);
        return true;
    }
    let _ = write!(to, "{address:#x}");
    false
}

/// [`place`] as text: what may be said before a record is in the file.
pub(super) fn bare(address: usize) -> String {
    let mut said = String::new();
    place(&mut said, address);
    said
}

/// The module `address` is in and the place there, else the address. Asks Windows' loader, so may wait for ever.
fn named_place(to: &mut impl std::fmt::Write, address: usize) {
    let mut path = [0u16; 260];
    let Some((path, base)) = file(address, &mut path) else {
        let _ = write!(to, "{address:#x}");
        return;
    };
    for &c in name(path).iter().take(64) {
        let _ = to.write_char(u8::try_from(c).ok().filter(|c| (b' '..=b'~').contains(c)).map_or('?', char::from));
    }
    let _ = write!(to, "+{:#x}", address - base);
}

/// `0xc0000005 at larp.exe+0x1234 (read 0x18: thread 77)`. `named`: with the name of another module than ours
/// ([`named_place`]), else its bare address.
///
/// # Safety
/// `info` is of an exception being dispatched.
unsafe fn fault(to: &mut impl std::fmt::Write, info: *const EXCEPTION_POINTERS, thread: u32, named: bool) {
    // SAFETY: the caller's.
    let record = unsafe { &*(*info).ExceptionRecord };
    let _ = write!(to, "{:#010x} at ", record.ExceptionCode as u32);
    let address = record.ExceptionAddress as usize;
    somewhere(to, address, named);
    if record.ExceptionCode == EXCEPTION_ACCESS_VIOLATION {
        let kind = match record.ExceptionInformation[0] {
            0 => "read",
            1 => "write",
            _ => "execute",
        };
        let _ = writeln!(to, " ({kind} {:#x}: thread {thread})", record.ExceptionInformation[1]);
    } else {
        let _ = writeln!(to, " (thread {thread})");
    }
}

/// Written to the play log as it is, past the queue of lines and the lock of the error output.
fn print(text: &[u8]) {
    use windows_sys::Win32::Storage::FileSystem::WriteFile;
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE};
    let mut n = 0;
    // SAFETY: the bytes and their length; a handle that is none is refused.
    unsafe { WriteFile(GetStdHandle(STD_ERROR_HANDLE), text.as_ptr(), text.len() as u32, &mut n, null_mut()) };
}

/// The first line of a fault that somebody may still handle: in the play log.
///
/// # Safety
/// As [`fault`].
#[cold]
#[inline(never)]
pub(super) unsafe fn say(info: *const EXCEPTION_POINTERS, thread: u32) {
    let mut line = Line::new();
    let _ = line.write_str("larp: fault ");
    // SAFETY: the caller's.
    unsafe { fault(&mut line, info, thread, false) };
    print(line.bytes());
}

/// The same of a fault of the report itself.
///
/// # Safety
/// As [`fault`].
#[cold]
#[inline(never)]
pub(super) unsafe fn say_second(info: *const EXCEPTION_POINTERS) {
    let mut line = Line::new();
    // SAFETY: the caller's.
    unsafe { second(&mut line, "the report of it", info) };
    print(line.bytes());
}

unsafe fn second(to: &mut Line, what: &str, info: *const EXCEPTION_POINTERS) {
    let _ = write!(to, "  {what} failed itself: ");
    // SAFETY: the caller's.
    unsafe { fault(to, info, this_thread(), false) };
}

/// The crash log, open from the start: to write at a place in it, and at its end alone.
static OPEN: OnceLock<std::fs::File> = OnceLock::new();
static BEHIND: OnceLock<std::fs::File> = OnceLock::new();

pub(super) fn keep_open(file: &std::path::Path) {
    note_ours();
    if let Ok(f) = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(file) {
        let _ = OPEN.set(f);
    }
    if let Ok(f) = std::fs::OpenOptions::new().append(true).open(file) {
        let _ = BEHIND.set(f);
    }
}

/// The short record at the crash log's end: where it begins and ends, and whose it is (0: none). Set with [`FileLock`].
static SHORT: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static SHORT_OF: AtomicU32 = AtomicU32::new(0);

/// Which thread of ours writes to the crash log. Waited for a moment only, since that thread may be the
/// one that failed.
///
/// So another may write at any time without it. It then only appends, and touches neither [`SHORT`] nor [`AHEAD`]. Whoever
/// has it writes over a record's own bytes alone, and the file never gets shorter: whatever came behind stays ([`over`]).
static WRITING: AtomicU32 = AtomicU32::new(0);

pub(super) struct FileLock(bool);

impl FileLock {
    pub(super) fn take() -> FileLock {
        for n in 0..200 {
            match WRITING.compare_exchange(0, this_thread(), Ordering::AcqRel, Ordering::Relaxed) {
                Ok(_) => return FileLock(true),
                // (It failed as it wrote: it would wait for itself.)
                Err(thread) if thread == this_thread() => break,
                Err(_) => {}
            }
            if n > 0 {
                // SAFETY: a plain wait.
                unsafe { windows_sys::Win32::System::Threading::Sleep(1) };
            }
        }
        FileLock(false)
    }

    /// Whether this has it: the wait may have ended without.
    pub(super) fn held(&self) -> bool {
        self.0
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        if self.0 {
            WRITING.store(0, Ordering::Release);
        }
    }
}

/// `text` at the end of the crash log, `behind` being open for that alone: where it lies, or an end of 0 where another
/// thread wrote at the same time.
pub(super) fn append(behind: &std::fs::File, text: &[u8]) -> Option<[u64; 2]> {
    use std::io::Write;
    let len = || behind.metadata().map_or(0, |m| m.len());
    let begin = len();
    let mut to = behind;
    to.write_all(text).ok()?;
    let end = begin + text.len() as u64;
    Some(if len() == end { [begin, end] } else { [0, 0] })
}

/// `text` in the place of the record at `begin..end` of `f`, which was the file's end as it was looked at; where it lies
/// then, as [`append`] says it. With [`FileLock`] held. A longer one gets its room first, and goes behind instead if
/// another thread wrote there meanwhile. A shorter one leaves blanks: to cut the file could take what came behind.
pub(super) fn over(f: &std::fs::File, mut behind: &std::fs::File, [begin, end]: [u64; 2], text: &[u8]) -> Option<[u64; 2]> {
    use std::io::Write;
    let ends = begin + text.len() as u64;
    if ends > end {
        blanks(ends - end, |b| behind.write_all(b).is_ok())?;
        if f.metadata().ok()?.len() != ends {
            return append(behind, text);
        }
    }
    f.seek_write(text, begin).ok().filter(|&n| n == text.len())?;
    let mut at = ends;
    if ends < end {
        blanks(end - ends, |b| {
            let put = f.seek_write(b, at).is_ok_and(|n| n == b.len());
            at += b.len() as u64;
            put
        })?;
    }
    Some([begin, ends.max(end)])
}

/// `n` bytes of blank lines, in parts. Each part ends its line: another thread's record may come behind any of them, and is
/// found by the start of its own.
pub(super) fn blanks(n: u64, mut put: impl FnMut(&[u8]) -> bool) -> Option<()> {
    static BLANK: [u8; 1024] = {
        let mut line = [b' '; 1024];
        line[1023] = b'\n';
        line
    };
    let mut left = n;
    while left > 0 {
        let part = left.min(BLANK.len() as u64);
        put(&BLANK[BLANK.len() - part as usize..]).then_some(())?;
        left -= part;
    }
    Some(())
}

/// The short record of a fault nobody handles, of `thread`: the two lines the launcher reads. Once.
///
/// # Safety
/// As [`fault`].
#[cold]
#[inline(never)]
pub(super) unsafe fn record(info: *const EXCEPTION_POINTERS, thread: u32) {
    if SHORT_OF.load(Ordering::Acquire) == thread {
        return;
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    // (A function takes the room of all it holds as it begins. So this one holds nothing, the first lines take little,
    // and the longer text asks for its room once they are in the file.)
    // SAFETY: the caller's.
    unsafe {
        if let Some(placed) = first_lines(info, thread, now) {
            longer(info, thread, now, placed);
        }
    }
}

/// The two lines the launcher reads.
///
/// # Safety
/// As [`fault`].
unsafe fn two_lines<const N: usize>(line: &mut Line<N>, info: *const EXCEPTION_POINTERS, thread: u32, now: u64, with_name: bool) {
    let named = NAMED.get().map_or("", |s| cut(s));
    let card = CARD.get().map_or(", no card opened yet", |s| cut(s));
    line.len = 0;
    // SAFETY: a plain query.
    let _ = write!(line, "unix time {now}, process {}{named}{card}\nlarp: unhandled exception ", unsafe { GetCurrentProcessId() });
    // SAFETY: the caller's.
    unsafe { fault(line, info, thread, with_name) }
}

/// Puts them at the crash log's end. `None`: they are not there; else whether they may be written over.
///
/// # Safety
/// As [`fault`].
#[cold]
#[inline(never)]
unsafe fn first_lines(info: *const EXCEPTION_POINTERS, thread: u32, now: u64) -> Option<bool> {
    let mut line = Line::new();
    // SAFETY: the caller's.
    unsafe { two_lines(&mut line, info, thread, now, false) };
    // (Before the lock is waited for: to append needs none, and whoever has it finds that something came behind.)
    let Some(at) = BEHIND.get().and_then(|behind| append(behind, line.bytes())) else {
        print(line.bytes());
        return None;
    };
    let lock = FileLock::take();
    let placed = lock.held() && at[1] != 0;
    if placed {
        short_is(at);
        SHORT_OF.store(thread, Ordering::Release);
    }
    Some(placed)
}

fn short_is(at: [u64; 2]) {
    for (to, at) in SHORT.iter().zip(at) {
        to.store(at as usize, Ordering::Relaxed);
    }
}

/// Puts the whole short record in their place: first what needs no way up, then that too, then all of it with names (last:
/// that may wait for ever). Where they are not to be written over (`placed`), the first two go behind them, each
/// with the thread's number, as another's record may stand between.
///
/// # Safety
/// As [`fault`].
#[cold]
#[inline(never)]
unsafe fn longer(info: *const EXCEPTION_POINTERS, thread: u32, now: u64, placed: bool) {
    let mut line = Line::<WHOLE>::empty();
    if !placed {
        let behind = |line: &Line<WHOLE>| {
            if let Some(behind) = BEHIND.get() {
                let _ = append(behind, line.bytes());
            }
        };
        // SAFETY: the caller's.
        unsafe { known(&mut line, info, thread, false) };
        behind(&line);
        line.len = 0;
        let _ = writeln!(line, "  the way up of thread {thread}:");
        // SAFETY: the caller's.
        unsafe { way_up(&mut line, info, thread, false) };
        behind(&line);
        return;
    }
    for named in [false, true] {
        // SAFETY: the caller's.
        unsafe {
            two_lines(&mut line, info, thread, now, named);
            known(&mut line, info, thread, named);
        }
        if !named {
            reword(line.bytes(), thread);
        }
        // SAFETY: the caller's.
        unsafe { way_up(&mut line, info, thread, named) };
        reword(line.bytes(), thread);
    }
}

/// Puts `text` in the place of the short record of `thread`, if that is the crash log's end still.
fn reword(text: &[u8], thread: u32) {
    let lock = FileLock::take();
    if !lock.held() || SHORT_OF.load(Ordering::Acquire) != thread {
        return;
    }
    let (Some(f), Some(behind)) = (OPEN.get(), BEHIND.get()) else { return };
    let at = SHORT.each_ref().map(|v| v.load(Ordering::Relaxed) as u64);
    if is_end(f, at) && let Some(at) = over(f, behind, at, text) {
        short_is(at);
    }
}

/// Whether the record at `at` is there and nothing came behind it.
fn is_end(f: &std::fs::File, at: [u64; 2]) -> bool {
    at[1] != 0 && f.metadata().is_ok_and(|m| m.len() == at[1])
}

/// `file` open to be written over at `at`, a record that is its end.
fn open_at(file: &std::path::Path, at: [u64; 2]) -> Option<(std::fs::File, [u64; 2])> {
    let f = std::fs::OpenOptions::new().write(true).open(file).ok()?;
    is_end(&f, at).then_some((f, at))
}

/// `file` open, and where the short record lies in it, if what is to be written is the full one of the same fault and
/// nothing came behind it: for [`over`]. Nothing is touched where `lock` is not held.
pub(super) fn to_replace(file: &std::path::Path, lock: &FileLock) -> Option<(std::fs::File, [u64; 2])> {
    let of = SHORT_OF.load(Ordering::Acquire);
    if !lock.held() || of == 0 || !slot().is_some_and(|s| s.failed.load(Ordering::Relaxed) == of) {
        return None;
    }
    SHORT_OF.store(0, Ordering::Release);
    open_at(file, SHORT.each_ref().map(|v| v.load(Ordering::Relaxed) as u64))
}

/// The record written ahead of a report's end: where it begins and ends (0: none). Read and set with [`FileLock`].
static AHEAD: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// The record written ahead lies at `at`. Not said without the `lock`: such a one stays as it is.
pub(super) fn ahead_is(at: [u64; 2], lock: &FileLock) {
    if lock.held() {
        AHEAD.iter().zip(at).for_each(|(to, at)| to.store(at as usize, Ordering::Relaxed));
    }
}

/// `file` open, and where the record written ahead lies in it, if it is the file's end still: for [`over`]. It is none
/// after this. Nothing is touched where `lock` is not held.
pub(super) fn ahead(file: &std::path::Path, lock: &FileLock) -> Option<(std::fs::File, [u64; 2])> {
    if !lock.held() {
        return None;
    }
    open_at(file, AHEAD.each_ref().map(|v| v.swap(0, Ordering::Relaxed) as u64))
}

/// A report under way on a thread.
pub(super) struct UnderWay {
    thread: AtomicU32,
    /// A place in the stack of the report: what runs under it is deeper.
    stack: AtomicUsize,
    info: AtomicUsize,
    /// What `info` led to as the report began ([`Fault`]).
    fault: [AtomicUsize; 5],
    /// The thread that failed: this one, or the one that waits for this one's report.
    failed: AtomicU32,
    /// It is given up already.
    over: AtomicBool,
}

static REPORTS: [UnderWay; 32] = [const {
    UnderWay {
        thread: AtomicU32::new(0),
        stack: AtomicUsize::new(0),
        info: AtomicUsize::new(0),
        fault: [const { AtomicUsize::new(0) }; 5],
        failed: AtomicU32::new(0),
        over: AtomicBool::new(false),
    }
}; 32];

/// Where an exception's record and registers lie, then its code, place and the address it was about.
type Fault = [usize; 5];

/// # Safety
/// `info` is of an exception being dispatched.
unsafe fn fault_of(info: *const EXCEPTION_POINTERS) -> Fault {
    // SAFETY: the caller's.
    let (at, record) = unsafe { (&*info, &*(*info).ExceptionRecord) };
    let about = if record.ExceptionCode == EXCEPTION_ACCESS_VIOLATION { record.ExceptionInformation[1] } else { 0 };
    [at.ExceptionRecord as usize, at.ContextRecord as usize, record.ExceptionCode as u32 as usize, record.ExceptionAddress as usize, about]
}

impl UnderWay {
    /// Whether the fault it reports lies where it did: the stack it is in was not used again since.
    fn holds(&self) -> bool {
        let was = self.fault.each_ref().map(|v| v.load(Ordering::Relaxed));
        let info = self.info.load(Ordering::Relaxed) as *const EXCEPTION_POINTERS;
        // SAFETY: further out in a stack than the report, so there still. The record is read only where the first
        // address of it stands yet.
        unsafe { [(*info).ExceptionRecord as usize, (*info).ContextRecord as usize] == was[..2] && fault_of(info) == was }
    }

    /// Its report ended without its end.
    fn let_go(&self) {
        // (What it wrote stays, and is not taken for the next fault's.)
        let _ = SHORT_OF.compare_exchange(self.failed.load(Ordering::Relaxed), 0, Ordering::AcqRel, Ordering::Relaxed);
        self.thread.store(0, Ordering::Release);
    }
}

fn slot() -> Option<&'static UnderWay> {
    let thread = this_thread();
    REPORTS.iter().find(|r| r.thread.load(Ordering::Acquire) == thread)
}

/// This thread's report, if this runs under it. (One that was left without its end, by an exception that was
/// taken further out, is let go: this runs further out than it, or its fault is there no more.)
pub(super) fn under_way() -> Option<&'static UnderWay> {
    let slot = slot()?;
    let (mut low, mut high) = (0, 0);
    // SAFETY: this thread's stack bounds.
    unsafe { GetCurrentThreadStackLimits(&mut low, &mut high) };
    let here = std::ptr::from_ref(&low) as usize;
    let there = slot.stack.load(Ordering::Relaxed);
    if here < there && there < high && slot.holds() {
        return Some(slot);
    }
    slot.let_go();
    None
}

pub(super) struct Entered(Option<&'static UnderWay>);

/// This thread reports `info`, of the thread `failed`, until this is dropped. `stack`: a place in the frame of the
/// report.
pub(super) fn enter(info: *const EXCEPTION_POINTERS, failed: u32, stack: usize) -> Entered {
    if under_way().is_some() {
        return Entered(None);
    }
    let thread = this_thread();
    let slot = REPORTS.iter().find(|r| r.thread.compare_exchange(0, thread, Ordering::AcqRel, Ordering::Relaxed).is_ok());
    if let Some(slot) = slot {
        slot.stack.store(stack, Ordering::Relaxed);
        slot.info.store(info as usize, Ordering::Relaxed);
        // SAFETY: the exception that is reported.
        for (to, value) in slot.fault.iter().zip(unsafe { fault_of(info) }) {
            to.store(value, Ordering::Relaxed);
        }
        slot.failed.store(failed, Ordering::Relaxed);
        slot.over.store(false, Ordering::Relaxed);
    }
    Entered(slot)
}

impl Drop for Entered {
    fn drop(&mut self) {
        if let Some(slot) = self.0 {
            slot.thread.store(0, Ordering::Release);
        }
    }
}

/// The process ends with the first fault, `of`, after `info`, one of its own report that nobody handles. The
/// first is in the crash log before anything else is tried.
///
/// # Safety
/// As [`fault`]; `of` is of this thread.
#[cold]
#[inline(never)]
pub(super) unsafe fn give_up(of: &UnderWay, info: *const EXCEPTION_POINTERS) -> ! {
    let first = of.info.load(Ordering::Relaxed) as *const EXCEPTION_POINTERS;
    let code = of.fault[2].load(Ordering::Relaxed) as u32;
    let begun = of.over.swap(true, Ordering::Relaxed);
    // SAFETY: the first exception's thread is under its report still: here, or waiting for this one.
    unsafe { end(first, of.failed.load(Ordering::Relaxed), code, begun, "the report of it", info) }
}

/// The process ends with the fault `first` of the thread `failed` and its `code`, after `info`, one of `what`.
/// `begun`: that is on its way already.
///
/// # Safety
/// As [`fault`], of both.
#[cold]
#[inline(never)]
unsafe fn end(first: *const EXCEPTION_POINTERS, failed: u32, code: u32, begun: bool, what: &str, info: *const EXCEPTION_POINTERS) -> ! {
    if !begun {
        // SAFETY: the caller's.
        unsafe {
            record(first, failed);
            // (Nothing where this is the thread kept for it.)
            hand_over(first);
        }
        // SAFETY: the caller's.
        unsafe { add_second(what, info) };
        print(larp_core::runlog::record_noted().as_bytes());
    }
    loop {
        // SAFETY: the process's own end, with the code it would have ended with.
        unsafe { TerminateProcess(GetCurrentProcess(), code) };
    }
}

/// The line of [`second`], behind the record. (By itself: `end` has no room for it as the record is made.)
///
/// # Safety
/// As [`fault`].
#[cold]
#[inline(never)]
unsafe fn add_second(what: &str, info: *const EXCEPTION_POINTERS) {
    let mut line = Line::new();
    // SAFETY: the caller's.
    unsafe { second(&mut line, what, info) };
    {
        let _lock = FileLock::take();
        if let Some(behind) = BEHIND.get() {
            let _ = append(behind, line.bytes());
        }
    }
    print(line.bytes());
}

/// So many times the same fault inside its own search for a handler: it does not end by itself. (Each takes some 4 KB of
/// the stack.)
const SAME: usize = 8;

/// A thread's faults that lie in one another's search for a handler: the first of them and the last, and how often the
/// last came the same way.
struct Search {
    thread: AtomicU32,
    first: [AtomicUsize; 5],
    last: [AtomicUsize; 5],
    same: AtomicUsize,
    /// [`within`] is at work there.
    looks: AtomicBool,
}

/// By the thread's number: of two threads with one place the later has it.
static SEARCHES: [Search; 64] = [const {
    Search {
        thread: AtomicU32::new(0),
        first: [const { AtomicUsize::new(0) }; 5],
        last: [const { AtomicUsize::new(0) }; 5],
        same: AtomicUsize::new(0),
        looks: AtomicBool::new(false),
    }
}; 64];

/// Whether `context`, of this thread, was met while the exception whose registers lie at `out` is given to its handlers:
/// Windows begins that with the stack right at them, and the way up from here comes through there. (The record of one
/// that was handled long ago can stand further out just as well.)
///
/// # Safety
/// `context` is of an exception being dispatched on this thread, whose stack is `low..high`.
#[inline(never)]
unsafe fn within(context: *const CONTEXT, out: usize, low: usize, high: usize) -> bool {
    // SAFETY: the caller's.
    let mut at = Aligned16(unsafe { *context });
    (0..128).any(|_| at.0.Rsp as usize == out || (at.0.Rsp as usize) > out || !step(&mut at.0, low, high)) && at.0.Rsp as usize == out
}

/// Notes the fault `info` of this thread, before it is reported or a handler is searched for. Whether it is the last one
/// again, met by Windows' search for that one's handler: nothing new to say of it. The [`SAME`]th time does not return.
///
/// # Safety
/// As [`fault`].
#[inline(never)]
pub(super) unsafe fn searching(info: *const EXCEPTION_POINTERS) -> bool {
    let thread = this_thread();
    let search = &SEARCHES[thread as usize / 4 % SEARCHES.len()];
    // SAFETY: the caller's.
    let now = unsafe { fault_of(info) };
    let set = |to: &[AtomicUsize; 5]| to.iter().zip(now).for_each(|(to, value)| to.store(value, Ordering::Relaxed));
    let (mut low, mut high) = (0, 0);
    // SAFETY: this thread's stack bounds.
    unsafe { GetCurrentThreadStackLimits(&mut low, &mut high) };
    // Whether `was` is being searched for still: its record stands further out in this stack, as it was.
    let holds = |was: Fault| {
        let [record, context, ..] = was;
        let pointers = EXCEPTION_POINTERS { ExceptionRecord: record as *mut _, ContextRecord: context as *mut _ };
        // (An exception may come on a stack that is not the thread's own.)
        low <= now[0]
            && now[0] < record
            && record.is_multiple_of(8)
            && record + size_of::<windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD>() <= high
            && (now[0]..high).contains(&context)
            // SAFETY: inside the used part of this thread's stack; only plain numbers are read.
            && unsafe { fault_of(&pointers) } == was
    };
    let was = search.last.each_ref().map(|v| v.load(Ordering::Relaxed));
    let inside = search.thread.load(Ordering::Acquire) == thread && holds(was) && {
        // (Where the look itself faults it is not taken again.)
        // SAFETY: the exception's registers.
        search.looks.swap(true, Ordering::Relaxed) || {
            let inside = unsafe { within((*info).ContextRecord, was[1], low, high) };
            search.looks.store(false, Ordering::Relaxed);
            inside
        }
    };
    if !inside {
        search.thread.store(0, Ordering::Release);
        set(&search.first);
        set(&search.last);
        search.same.store(0, Ordering::Relaxed);
        search.looks.store(false, Ordering::Relaxed);
        search.thread.store(thread, Ordering::Release);
        return false;
    }
    set(&search.last);
    let windows = NTDLL.get().is_some_and(|(base, size)| (*base..base + size).contains(&now[3]));
    if !windows || now[2..] != was[2..] {
        search.same.store(0, Ordering::Relaxed);
        return false;
    }
    if search.same.fetch_add(1, Ordering::Relaxed) + 1 >= SAME {
        let first = search.first.each_ref().map(|v| v.load(Ordering::Relaxed));
        // (Where the first is there no more, this one it is.)
        let of = if holds(first) { first } else { now };
        let pointers = EXCEPTION_POINTERS { ExceptionRecord: of[0] as *mut _, ContextRecord: of[1] as *mut _ };
        // SAFETY: an exception of this thread's that is being dispatched further out.
        unsafe { end(&pointers, thread, of[2] as u32, false, "the search for its handler", info) };
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Text that does not fit is cut between two characters, wherever the room ends in one, and its line ends.
    #[test]
    fn text_is_cut_between_characters() {
        for before in 0..=16 {
            for s in ["ééééééééé", "漢字漢字漢字漢字", "😀😀😀😀😀", "plain text of more than that"] {
                let mut line = Line::<16>::empty();
                let _ = line.write_str(&"a".repeat(before));
                let _ = line.write_str(s);
                let _ = line.write_str("é more");
                let text = std::str::from_utf8(line.bytes()).unwrap_or_else(|e| panic!("{before} {s}: {e}"));
                assert!(text.len() == 16 && text.ends_with('\n'), "{text:?}");
                let kept = text.trim_end_matches('\n');
                assert!(format!("{}{s}", "a".repeat(before)).starts_with(kept) && kept.len() >= 11, "{text:?}");
            }
        }
        let mut line = Line::<16>::empty();
        let _ = line.write_str("é fits as it is");
        assert_eq!(&*line, "é fits as it is");
    }

    #[test]
    fn the_experimental_drivers_files_are_told_from_a_mods() {
        let is = |path: &str, placed| experimental(&path.encode_utf16().collect::<Vec<_>>(), "C:\\Games\\LumeGX\\bin\\", placed);
        assert!(is(r"C:\Games\LumeGX\bin\RDNative\vulkan_radeon.dll", false));
        assert!(is(r"c:\games\lumegx\bin\D3D12.dll", true) && is(r"C:\Games\LumeGX\bin\dxgi.dll", true));
        // ReShade's, where the launcher put none there; and files that only have such a name.
        assert!(!is(r"C:\Games\LumeGX\bin\dxgi.dll", false));
        assert!(!is(r"C:\Games\LumeGX\bin\a mod.dll", true) && !is(r"C:\Games\LumeGX\bin\mods\dxgi.dll", true));
        assert!(!is(r"D:\Overlay\dxgi.dll", true) && !is("", true) && !experimental(&[], "", true));
    }
}
