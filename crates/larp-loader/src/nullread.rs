//! Reads through a null pointer at places in the title's code where going on
//! is sound: the title has an answer for "there is no such object" a few
//! instructions further on, and the read before it is all that ends the
//! game.
//!
//! - The script interpreter ([`Interpreter`]). A script that uses an object
//!   that is gone (a mission's cleanup, most often) reads through a null
//!   handle, and the interpreter, which tests none, faults in its own code.
//!   A value read so and put on the script's stack is 0 and a write is left
//!   out: the script goes on at its next instruction. A call of the object's
//!   function ([`Call`]) says how many values go in, not how many come back:
//!   that stands in the function, which is found through the object. Where the
//!   script's next step throws one value away ([`DROP`]), one came back that
//!   nobody looks at, and it is 0. For anything else, a test of the answer too
//!   (it may be asked again until it is yes), the game ends as before, with
//!   the script and that step named. Every script function is called from the
//!   title, many of them once (what a mission waits for has come): one cut
//!   short is not called again, and the mission would stand still with nothing
//!   said and be saved so.
//! - Single reads with a place to go on at ([`Step`]).
//!
//! Only reads and writes below 64 KiB, at these places, on a build the table
//! is for; every other fault is a crash as before. `LARP_TITLE_NULLS=0`
//! turns it off. [`file_at`] is the other half: assertions and reads that
//! say a file of the game is missing or cannot be read.
//!
//! The answer to a call on an object that is gone is adapted, with its checks and test cases, from Mandy
//! (<https://git.gtahub.st/Mandy/Mandy>, e6d1e2257) by OreoFR, GPL-3.0-or-later; that it is given only where the
//! answer is thrown away is ours.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use iced_x86::{Code, Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};
use windows_sys::Win32::Foundation::EXCEPTION_ACCESS_VIOLATION;
use windows_sys::Win32::System::Diagnostics::Debug::{CONTEXT, EXCEPTION_RECORD};

/// The places, as offsets in the image.
#[derive(Debug, Clone, Copy)]
pub struct Places {
    pub interpreter: Interpreter,
    pub steps: &'static [Step],
    pub files: &'static [NoFile],
    pub reads: &'static [BadRead],
}

/// The title's script interpreter: one function that runs a script function
/// the title calls until it returns.
#[derive(Debug, Clone, Copy)]
pub struct Interpreter {
    pub start: usize,
    pub end: usize,
    /// Where its function's frame keeps the script thread, from rsp.
    pub thread_at: usize,
    /// In the thread: the call frame in use.
    pub frame: usize,
    /// In the thread: the top of the script's stack, whose address r13 has.
    pub top: usize,
    pub call: Call,
}

/// The interpreter's call of an object's function: it reads the object's
/// class at `at` without a look whether there is an object, and goes on at
/// `on`, where its code is `code`, once a function that left nothing is done.
/// At `at` the object is in r15, the number of values that go in (the object
/// is the first) in r14, less than nothing by as many in r12, and the
/// script's next step in rsi.
#[derive(Debug, Clone, Copy)]
pub struct Call {
    pub at: usize,
    pub on: usize,
    pub code: &'static [u8],
}

/// A read at `at` that goes on at `to` when its pointer is null.
#[derive(Debug, Clone, Copy)]
pub struct Step {
    pub at: usize,
    pub to: usize,
    /// The one address it is for, read through a rax of 0: any other fault there is a crash. `None`:
    /// any read or write below 64 KiB.
    pub reads: Option<usize>,
    pub what: &'static str,
}

/// A fault at `at` means that `file` is missing, damaged or cannot be opened (`*.rpf`: the title does not say which),
/// and `what` it is to the game.
#[derive(Debug, Clone, Copy)]
pub struct NoFile {
    pub at: usize,
    pub file: &'static str,
    pub what: &'static str,
}

/// An assertion at `at` on a read the title asks of a file: its record of the
/// file is in r15 (the file's object first, [`name_files_by`]).
#[derive(Debug, Clone, Copy)]
pub struct BadRead {
    pub at: usize,
}

/// The path of the file an object of the title's storage library reads.
type Namer = fn(object: usize) -> Option<String>;
static NAMER: OnceLock<Namer> = OnceLock::new();

/// Who knows those objects; `namer` gets addresses found readable, not always
/// an object's.
pub fn name_files_by(namer: Namer) {
    let _ = NAMER.set(namer);
}

/// The file whose tables a fault at `address` says are wrong.
pub(crate) fn file_of(address: usize, context: &CONTEXT) -> Option<(String, u64)> {
    let (base, places, _) = PLACES.get()?;
    places.reads.iter().find(|r| base + r.at == address)?;
    let record = context.R15 as usize;
    if record % 8 != 0 || !readable(record, 8) {
        return None;
    }
    // SAFETY: eight bytes just found readable.
    let object = unsafe { (record as *const usize).read_volatile() };
    if object % 8 != 0 || !readable(object, 64) {
        return None;
    }
    Some((NAMER.get()?(object)?, 0))
}

/// Below this no memory can be mapped.
const NULL: usize = 0x1_0000;
/// Lines said, and after this many recoveries a fault ends the game: a
/// script that loops on a missing object would hold its thread.
const SAID: u32 = 16;
const MOST: u32 = 200_000;

static PLACES: OnceLock<(usize, Places, bool)> = OnceLock::new();
/// Whether calls are answered ([`Call`]).
static CALLS: AtomicBool = AtomicBool::new(true);
static DONE: AtomicU32 = AtomicU32::new(0);

/// The places of the image at `base`; once, before the title runs.
pub fn title_faults(base: usize, places: Places) {
    let is_on = |name: &str| std::env::var(name).map_or(true, |v| v.trim() != "0");
    let on = is_on("LARP_TITLE_NULLS");
    CALLS.store(is_on("LARP_TITLE_NULL_CALLS"), Relaxed);
    let _ = PLACES.set((base, places, on));
}

/// The file of the game for want of which it stops at `address`. Reads fixed memory alone: asked in a crash. (The places
/// are of the image that runs, by its hash.)
pub(crate) fn file_at(address: usize) -> Option<&'static NoFile> {
    let (base, places, _) = PLACES.get()?;
    places.files.iter().find(|f| base + f.at == address)
}

/// Puts `context` past the fault, if it is one of the places': true to go on.
///
/// # Safety
/// The exception being dispatched on this thread.
pub(crate) unsafe fn recover(record: &EXCEPTION_RECORD, context: &mut CONTEXT) -> bool {
    if record.ExceptionCode != EXCEPTION_ACCESS_VIOLATION || record.NumberParameters < 2 {
        return false;
    }
    let (kind, address) = (record.ExceptionInformation[0], record.ExceptionInformation[1]);
    if kind > 1 || address >= NULL {
        return false;
    }
    let Some((base, places, true)) = PLACES.get() else { return false };
    let Some(at) = (context.Rip as usize).checked_sub(*base) else { return false };
    let what = if let Some(step) = places.steps.iter().find(|s| s.at == at) {
        if step.reads.is_some_and(|only| kind != 0 || address != only || context.Rax != 0) {
            return false;
        }
        context.Rip = (base + step.to) as u64;
        step.what.to_owned()
    } else if (places.interpreter.start..places.interpreter.end).contains(&at) {
        // SAFETY: the interpreter's own fault, on its thread.
        match unsafe { in_script(*base, &places.interpreter, context) } {
            Some(what) => what,
            None => return false,
        }
    } else {
        return false;
    };
    let n = DONE.fetch_add(1, Relaxed);
    if n >= MOST {
        context.Rip = (base + at) as u64;
        return false;
    }
    if n < SAID {
        let verb = if kind == 1 { "write" } else { "read" };
        eprintln!(
            "larp: the title's {verb} through a null pointer at title+{at:#x} was passed over: {what} (the first {SAID} are said; LARP_TITLE_NULLS=0 ends the game there)"
        );
    }
    true
}

/// # Safety
/// `context` faulted in the interpreter's code, on this thread.
unsafe fn in_script(base: usize, i: &Interpreter, context: &mut CONTEXT) -> Option<String> {
    let kept = (context.Rsp as usize).checked_add(i.thread_at)?;
    if !readable(kept, 8) {
        return None;
    }
    // SAFETY: readable, as just asked.
    let thread = unsafe { (kept as *const usize).read_unaligned() };
    if thread < NULL || !readable(thread, i.frame + 8) {
        return None;
    }
    // SAFETY: the script thread, readable.
    let whose = script(unsafe { ((thread + i.frame) as *const usize).read_unaligned() });
    if context.Rip as usize == base + i.call.at {
        let next = next_step(context.Rsi as usize);
        // SAFETY: as here, and the thread is readable.
        if CALLS.load(Relaxed) && next == Some(DROP) && unsafe { answered(base, i, thread, context) } {
            return Some(format!(
                "{whose} called a function of an object that is gone; its answer, which the script throws away, is 0 (LARP_TITLE_NULL_CALLS)"
            ));
        }
        let next = next.map_or("not known".to_owned(), |n| format!("number {n}"));
        eprintln!(
            "larp: {whose} called a function of an object that is gone (title+{:#x}); its next step is {next}; the game ends here",
            i.call.at
        );
        return None;
    }
    // SAFETY: the instruction ran, so its bytes are there; the code after
    // it is the interpreter's.
    if unsafe { pass(context) } {
        return Some(format!("{whose}; the value is 0, a write is left out"));
    }
    eprintln!("larp: {whose} used an object that is gone (title+{:#x}); the game ends here", context.Rip as usize - base);
    None
}

/// The step that throws one value of the script's stack away.
const DROP: u16 = 128;

/// The number of a step whose first two bytes are `step`: the interpreter's
/// own (it goes by them through its table of steps).
fn number(step: [u8; 2]) -> u16 {
    u16::from_le_bytes(step).wrapping_mul(0x3315)
}

/// The number of the step at `next`.
fn next_step(next: usize) -> Option<u16> {
    // SAFETY: readable, as just asked.
    readable(next, 2).then(|| number(unsafe { (next as *const [u8; 2]).read_unaligned() }))
}

/// Ends the call `context` stands at as one that left a 0: the values that
/// went in are off the script's stack but the first, which is the object that
/// is not there and so a 0 already. False, with nothing changed, unless all is
/// as [`Call`] says.
///
/// # Safety
/// `context` faulted at the call, on this thread; `thread` is its script
/// thread, readable to the frame.
unsafe fn answered(base: usize, i: &Interpreter, thread: usize, context: &mut CONTEXT) -> bool {
    let c = &i.call;
    let values = context.R14 as usize;
    let sound = context.R15 == 0
        && (1..=255).contains(&values)
        && context.R12 == context.R14.wrapping_neg()
        && context.R13 as usize == thread + i.top
        && readable(thread + i.top, 8)
        && readable(base + c.on, c.code.len());
    if !sound {
        return false;
    }
    // SAFETY: both readable, as just asked.
    let (code, top) =
        unsafe { (std::slice::from_raw_parts((base + c.on) as *const u8, c.code.len()), ((thread + i.top) as *const usize).read_unaligned()) };
    let Some(first) = top.checked_sub(values * 8).filter(|&at| at >= NULL && at % 8 == 0 && readable(at, values * 8)) else {
        return false;
    };
    // SAFETY: the frame's first word is there ([`in_script`] had the frame's
    // address from the thread), and the values were just asked for.
    let (next, object) = unsafe {
        let frame = ((thread + i.frame) as *const usize).read_unaligned();
        (if readable(frame, 8) { (frame as *const usize).read_unaligned() } else { 0 }, (first as *const usize).read())
    };
    if code != c.code || object != 0 || next != context.Rsi as usize {
        return false;
    }
    // SAFETY: the script thread's own word, which the interpreter writes at
    // every step on this thread.
    unsafe { ((thread + i.top) as *mut usize).write_unaligned(first + 8) };
    // As the interpreter has them behind such a call.
    context.Rbp = thread as u64;
    context.Rdi = (values * 8) as u64;
    context.Rip = (base + c.on) as u64;
    true
}

/// The script a frame runs and where in it: the frame's first words are the
/// next instruction and the program, whose hash is at +16 and code at +232.
fn script(frame: usize) -> String {
    if !readable(frame, 16) {
        return "a script".to_owned();
    }
    // SAFETY: readable, as just asked.
    let (at, program) = unsafe { ((frame as *const usize).read_unaligned(), ((frame + 8) as *const usize).read_unaligned()) };
    if program < NULL || !readable(program, 240) {
        return "a script".to_owned();
    }
    // SAFETY: as above.
    let (hash, code) = unsafe { (((program + 16) as *const u32).read_unaligned(), ((program + 232) as *const usize).read_unaligned()) };
    format!("script {hash:#010x} at {:#x}", at.wrapping_sub(code))
}

/// Does the faulting instruction as if its memory held zeros, where that is
/// all it was for: a value loaded and then put away, or a value stored.
///
/// # Safety
/// `context.Rip` is an instruction this thread ran.
unsafe fn pass(context: &mut CONTEXT) -> bool {
    // SAFETY: the caller's.
    let Some(i) = (unsafe { decode(context.Rip) }) else { return false };
    let plain = matches!(i.mnemonic(), Mnemonic::Mov | Mnemonic::Movzx | Mnemonic::Movsx | Mnemonic::Movsxd);
    let vector = matches!(i.mnemonic(), Mnemonic::Vmovss | Mnemonic::Vmovsd | Mnemonic::Vmovq | Mnemonic::Vmovd | Mnemonic::Vmovups | Mnemonic::Vmovlps);
    if i.op_count() != 2 {
        return false;
    }
    if i.op0_kind() == OpKind::Memory && (plain || vector) {
        context.Rip = i.next_ip();
        return true;
    }
    if !plain || i.op0_kind() != OpKind::Register || i.op1_kind() != OpKind::Memory {
        return false;
    }
    let to = i.op0_register();
    // A 32-bit load clears the upper half; an 8- or 16-bit one would keep it.
    // SAFETY: the interpreter's code goes on there.
    if to.size() < 4 || !unsafe { put_away(i.next_ip(), to.full_register()) } {
        return false;
    }
    let Some(register) = general(context, to.full_register()) else { return false };
    *register = 0;
    context.Rip = i.next_ip();
    true
}

/// Whether the code at `ip` puts `register` in memory next, before anything
/// else is done with it (a jump between is followed).
///
/// # Safety
/// `ip` is code of the title's.
unsafe fn put_away(mut ip: u64, register: Register) -> bool {
    for _ in 0..3 {
        // SAFETY: the caller's.
        let Some(i) = (unsafe { decode(ip) }) else { return false };
        if matches!(i.code(), Code::Jmp_rel8_64 | Code::Jmp_rel32_64) {
            ip = i.near_branch_target();
            continue;
        }
        return i.mnemonic() == Mnemonic::Mov
            && i.op0_kind() == OpKind::Memory
            && i.op1_kind() == OpKind::Register
            && i.op1_register().full_register() == register
            && i.memory_base().full_register() != register
            && i.memory_index().full_register() != register;
    }
    false
}

/// # Safety
/// `ip`'s page is readable.
unsafe fn decode(ip: u64) -> Option<Instruction> {
    let at = ip as usize;
    let mut n = 15;
    if at & 0xFFF > 0xFF1 && !readable(at, 15) {
        n = 0x1000 - (at & 0xFFF);
    }
    // SAFETY: inside the page, or asked for.
    let bytes = unsafe { std::slice::from_raw_parts(at as *const u8, n) };
    let i = Decoder::with_ip(64, bytes, ip, DecoderOptions::NONE).decode();
    (!i.is_invalid()).then_some(i)
}

fn general(c: &mut CONTEXT, register: Register) -> Option<&mut u64> {
    Some(match register {
        Register::RAX => &mut c.Rax,
        Register::RCX => &mut c.Rcx,
        Register::RDX => &mut c.Rdx,
        Register::RBX => &mut c.Rbx,
        Register::RBP => &mut c.Rbp,
        Register::RSI => &mut c.Rsi,
        Register::RDI => &mut c.Rdi,
        Register::R8 => &mut c.R8,
        Register::R9 => &mut c.R9,
        Register::R10 => &mut c.R10,
        Register::R11 => &mut c.R11,
        Register::R12 => &mut c.R12,
        Register::R13 => &mut c.R13,
        Register::R14 => &mut c.R14,
        Register::R15 => &mut c.R15,
        _ => return None,
    })
}

/// Whether `len` bytes at `at` are committed and may be read.
pub(crate) fn readable(at: usize, len: usize) -> bool {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE, PAGE_GUARD, PAGE_NOACCESS, VirtualQuery};
    let Some(end) = at.checked_add(len) else { return false };
    let mut from = at;
    while from < end {
        // SAFETY: a zeroed one is valid.
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: reads the address space's bookkeeping.
        let n = unsafe { VirtualQuery(from as *const _, &mut info, size_of_val(&info)) };
        if n == 0 || info.State != MEM_COMMIT || info.Protect & (PAGE_NOACCESS | PAGE_GUARD | PAGE_EXECUTE) != 0 {
            return false;
        }
        from = info.BaseAddress as usize + info.RegionSize;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};

    const PLACES_HERE: Places = Places {
        interpreter: Interpreter {
            start: 0,
            end: 0x400,
            thread_at: 0x20,
            frame: 0x48,
            top: 0x90,
            call: Call { at: 0x300, on: 0x310, code: &[0x90, 0xC3] },
        },
        steps: &[
            Step { at: 0x500, to: 0x520, reads: None, what: "a test's" },
            Step { at: 0x540, to: 0x520, reads: Some(0x2B), what: "a test's, of one address" },
        ],
        files: &[NoFile { at: 0x600, file: "a.rpf", what: "a test's" }],
        reads: &[BadRead { at: 0x700 }],
    };

    /// Code run with the thread's pointer in rcx: it is kept at rsp+20h as
    /// the interpreter does.
    fn code() -> usize {
        // SAFETY: memory of the test's own, never freed.
        let at = unsafe { VirtualAlloc(std::ptr::null(), 0x1000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) } as usize;
        let put = |offset: usize, bytes: &[u8]| {
            // SAFETY: inside that page.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), (at + offset) as *mut u8, bytes.len()) }
        };
        const ENTER: [u8; 12] = [0x48, 0x83, 0xEC, 0x38, 0x48, 0x89, 0x4C, 0x24, 0x20, 0x31, 0xD2, 0x90]; // sub rsp,38h; mov [rsp+20h],rcx; xor edx,edx; nop
        const LEAVE: [u8; 5] = [0x48, 0x83, 0xC4, 0x38, 0xC3]; // add rsp,38h; ret
        // A load put away: mov edx,[rdx+2Ch]; jmp +0; mov [rcx],edx; mov eax,1.
        put(0, &ENTER);
        put(12, &[0x8B, 0x52, 0x2C, 0xEB, 0x00, 0x89, 0x11, 0xB8, 1, 0, 0, 0]);
        put(24, &LEAVE);
        // A store: mov [rdx],ecx; mov eax,2.
        put(0x100, &ENTER);
        put(0x10C, &[0x89, 0x0A, 0xB8, 2, 0, 0, 0]);
        put(0x113, &LEAVE);
        // A load whose value is used: mov rdx,[rdx]; mov rcx,rdx; ud2.
        put(0x200, &ENTER);
        put(0x20C, &[0x48, 0x8B, 0x12, 0x48, 0x89, 0xD1, 0x0F, 0x0B]);
        // A step: xor eax,eax; mov rax,[rax]; ud2; at +20h: mov eax,4; ret.
        put(0x4FE, &[0x31, 0xC0, 0x48, 0x8B, 0x00, 0x0F, 0x0B]);
        put(0x520, &[0xB8, 4, 0, 0, 0, 0xC3]);
        at
    }

    /// The two bytes of the step with this number.
    fn step(n: u16) -> [u8; 2] {
        (0..=u16::MAX).map(u16::to_le_bytes).find(|&s| number(s) == n).unwrap()
    }

    /// The first are the next steps of players' crash records.
    #[test]
    fn one_value_came_back_only_where_the_script_throws_it_away() {
        for (n, one) in [
            (128, true),
            (13, false),
            (2, false),
            (22, false),
            // More than one value off: how many the call left is not said.
            (129, false),
            // A test of the answer: a script that waits for a yes would wait for ever.
            (159, false),
            (164, false),
            (33, false),
            (0, false),
        ] {
            let at = step(n);
            let next = next_step(at.as_ptr() as usize).unwrap();
            assert_eq!((next, next == DROP), (n, one));
        }
        assert_eq!(next_step(8), None);
    }

    /// A call on nothing with `values` in, among others on the script's stack: the thread's top and
    /// the registers after it, or nothing changed.
    #[test]
    fn a_call_on_nothing_leaves_one_0_and_all_else_as_it_was() {
        let page = code();
        // SAFETY: the test's page.
        unsafe { std::ptr::copy_nonoverlapping([0x90u8, 0xC3].as_ptr(), (page + 0x310) as *mut u8, 2) };
        let i = PLACES_HERE.interpreter;
        let next = step(DROP);
        type Change = fn(&mut CONTEXT, &mut [u64; 300]);
        let changes: [(&str, bool, Change); 9] = [
            ("as it is", true, |_, _| {}),
            ("an object", false, |c, _| c.R15 = 8),
            ("no value in", false, |c, _| (c.R14, c.R12) = (0, 0)),
            ("too many", false, |c, _| (c.R14, c.R12) = (256, 256u64.wrapping_neg())),
            ("another count", false, |c, _| c.R12 = c.R12.wrapping_add(1)),
            ("another thread", false, |c, _| c.R13 += 8),
            ("the first value is no 0", false, |_, s| s[2] = 1),
            ("another step", false, |c, _| c.Rsi += 2),
            ("other code behind the call", false, |_, _| {}),
        ];
        for values in [1usize, 2, 5, 255] {
            for (what, goes, change) in changes {
                // Two values below, the object that is not there, the rest, one above that is stale.
                let mut stack = [7u64; 300];
                stack[2] = 0;
                let frame = [next.as_ptr() as u64, 0];
                let mut thread = [0u64; 32];
                thread[i.frame / 8] = frame.as_ptr() as u64;
                // SAFETY: a zeroed one is valid.
                let mut c: CONTEXT = unsafe { std::mem::zeroed() };
                (c.Rip, c.Rsi, c.R14, c.R12) = ((page + i.call.at) as u64, next.as_ptr() as u64, values as u64, (values as u64).wrapping_neg());
                let at = thread.as_mut_ptr() as usize;
                c.R13 = (at + i.top) as u64;
                change(&mut c, &mut stack);
                let (first, whole) = (stack.as_ptr() as u64 + 16, stack);
                thread[i.top / 8] = first + values as u64 * 8;
                let i = if what.starts_with("other code") { Interpreter { call: Call { code: &[0x90, 0x90], ..i.call }, ..i } } else { i };
                // SAFETY: what stands above is the fault.
                let done = unsafe { answered(page, &i, at, &mut c) };
                assert_eq!(done, goes, "{what}, {values}");
                assert_eq!(stack, whole, "the values are not written");
                if goes {
                    assert_eq!(thread[i.top / 8], first + 8, "one value is there");
                    assert_eq!((c.Rip as usize, c.Rbp as usize, c.Rdi as usize), (page + i.call.on, at, values * 8));
                } else {
                    assert_eq!((thread[i.top / 8], c.Rip as usize), (first + values as u64 * 8, page + i.call.at));
                }
            }
        }
    }

    /// Without the recovery the test program ends at the first of them.
    #[test]
    fn null_reads_at_known_places_go_on() {
        crate::report_crashes();
        let at = code();
        title_faults(at, PLACES_HERE);
        let mut thread = [0u64; 32];
        thread[0] = 0xFFFF_FFFF;
        thread[0x48 / 8] = 0x9000;
        let mut run = |offset: usize| -> u32 {
            // SAFETY: the code above, a function of one pointer.
            unsafe {
                let out: u32;
                std::arch::asm!(
                    "push rbp", "mov rbp, rsp", "and rsp, -16", "push rbp", "push rbp", "call {f}", "pop rbp", "pop rbp", "mov rsp, rbp", "pop rbp",
                    f = in(reg) at + offset, inout("rcx") thread.as_mut_ptr() => _, lateout("eax") out, out("rdx") _, clobber_abi("system"),
                );
                out
            }
        };
        assert_eq!(run(0), 1);
        assert_eq!(run(0x100), 2);
        assert_eq!(run(0x4FE), 4);
        assert_eq!(thread[0], 0, "the value read is 0");

        // A value the interpreter works with itself (the object of a call)
        // is left to the crash: the function would end half done.
        let mut stack = [0u64; 8];
        stack[0x20 / 8] = thread.as_ptr() as u64;
        // SAFETY: a zeroed one is valid.
        let (mut context, mut record): (CONTEXT, EXCEPTION_RECORD) = unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
        context.Rsp = stack.as_ptr() as u64;
        (record.ExceptionCode, record.NumberParameters) = (EXCEPTION_ACCESS_VIOLATION, 2);
        for (offset, on) in [(0x10C, true), (0x20C, false)] {
            context.Rip = (at + offset) as u64;
            // SAFETY: the code above and this stack stand for the fault.
            assert_eq!(unsafe { recover(&record, &mut context) }, on);
            assert_eq!(context.Rip != (at + offset) as u64, on);
        }
        // A step of one address: that address read (0; 1 is a write) through a rax of 0, nothing else.
        for (kind, address, rax, on) in [(0, 0x2B, 0, true), (0, 0x2B, 0x10, false), (1, 0x2B, 0, false), (0, 0x3B, 0x10, false), (0, 0x2C, 0, false)] {
            (record.ExceptionInformation[0], record.ExceptionInformation[1]) = (kind, address);
            (context.Rip, context.Rax) = ((at + 0x540) as u64, rax);
            // SAFETY: as above.
            assert_eq!(unsafe { recover(&record, &mut context) }, on, "{kind} {address:#x} {rax:#x}");
            assert_eq!(context.Rip as usize, at + if on { 0x520 } else { 0x540 });
        }
        assert_eq!(file_at(at + 0x600).map(|f| f.file), Some("a.rpf"));
        assert!(file_at(at + 0x601).is_none());

        // The title's record of a file, whose first word is the object.
        name_files_by(|object| (object % 64 == 0).then(|| "b.rpf".to_owned()));
        #[repr(align(64))]
        struct Object([u64; 8]);
        let object = Object([0; 8]);
        let record = [object.0.as_ptr() as u64];
        // SAFETY: a zeroed context is valid.
        let mut context: CONTEXT = unsafe { std::mem::zeroed() };
        assert_eq!(file_of(at + 0x700, &context), None);
        context.R15 = record.as_ptr() as u64;
        assert_eq!(file_of(at + 0x700, &context), Some(("b.rpf".to_owned(), 0)));
        assert_eq!(file_of(at + 0x600, &context), None);
    }
}
