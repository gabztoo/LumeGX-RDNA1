//! Five places where the title's own code runs past an end of its own, or ahead of itself.
//!
//! - **Openings in view** ([`openings`], `LARP_MANY_OPENINGS`). The title goes through the doors and
//!   windows in view with a count of 8 bits, while up to 350 can be in view. From 256 on it begins
//!   again at the first: openings are listed many times over, those from the 257th on never, and
//!   where none of the first 256 is wanted it goes round without an end. Counted in 32 bits here.
//! - **The frame's lists of what is drawn** ([`drawn`], `LARP_DRAWN_LIST_ENDS`). The objects a frame
//!   sees go in a list of 47,500 places whose end nobody looks at: past it the title writes over the
//!   list's own count and what lies behind. Beside it, each batch of objects is noted in a list of
//!   5,500 that nothing reads, and whoever finds it full waits there for good. Objects without a
//!   place are left out for that frame here, at both functions that add to the list, and batches are
//!   not noted. A place is taken only where there is one, so all 47,500 stay in use.
//! - **An entry of a pool marked before it is made** ([`entry`], `LARP_ENTRY_MADE_FIRST`). For the
//!   people and things that stand around, the title marks a place of its pool as in use and makes
//!   the entry afterwards. A clearing of the world on another thread goes by the marks, meets the
//!   entry in between and writes through an address that is not there yet (title+0x43b750,
//!   title+0x15811f3). Marked once it is made here. A clearing passes an entry in the making, as one
//!   made right after it.
//! - **The memory for a save** ([`save_wait`], `LARP_SAVE_WAIT`). The title gives a save or a photo
//!   100 frames to get its memory, which is less time the more frames there are. 400 here. The wait
//!   ends as before once the memory is there.
//! - **An entry of a pack without a type** ([`entry_type`], `LARP_ENTRY_NO_TYPE`). The title asks three
//!   tables for an entry's type and reads the third's answer unlooked at: with none it reads address 0xe
//!   and ends (title+0x56edab). It gets its own "no type" here, for which it finds no module and passes
//!   the entry over, and so does the reader of an entry's size, with "no size". A pack that itself has no
//!   type in the pack around it still ends the title there: its place would be written outside an array.
//!
//! All on; `0` turns each off by itself. Everything a fix changes is compared first, and changed as a
//! whole or not at all; should putting back fail as well, the log says that a part is in place.

use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

use larp_game::hooks::{DrawnLists, EntryType, Openings, PoolEntry, SaveWait, Site, TitleEnds};

/// What stands in a site's place.
#[derive(Clone, Copy)]
enum New<'a> {
    /// Instructions of the same length.
    Code(&'a [u8]),
    /// A call of this function of ours; what is left of the site becomes no-ops.
    Call(usize),
}

/// Why a fix is not in the title's code, or not whole.
#[derive(Debug)]
enum Failed {
    /// All is as it was.
    Unchanged(String),
    /// Some of it is changed and could not be put back.
    Partly(String),
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Failed::Unchanged(why) => write!(f, "not changed: {why}"),
            Failed::Partly(why) => write!(f, "only a part of it is in place, which could not be taken back: {why}"),
        }
    }
}

/// Puts the title's own code back at `done`, the last first, with `back`; what is told, which `why` begins.
fn taken_back<E: std::fmt::Display>(why: String, done: &[(Site, New)], mut back: impl FnMut(&Site) -> Result<(), E>) -> Failed {
    let stay: Vec<_> = done.iter().rev().filter_map(|(s, _)| Some(format!("; title+{:#x} stays changed: {}", s.rva, back(s).err()?))).collect();
    if stay.is_empty() { Failed::Unchanged(why) } else { Failed::Partly(why + &stay.concat()) }
}

/// Changes all of `sites` at `base` or none, the first first; why not. `also` must be there as well.
///
/// # Safety
/// The sites lie in mapped code and are whole instructions that no branch enters but at their first.
/// What replaces them may stand there, in this order one by one. No thread runs them yet.
unsafe fn all(base: usize, also: &[Site], sites: &[(Site, New)]) -> Result<(), Failed> {
    // SAFETY: mapped, by contract.
    let now = |s: &Site| unsafe { std::slice::from_raw_parts((base + s.rva) as *const u8, s.bytes.len()) }.to_vec();
    if let Some(s) = also.iter().chain(sites.iter().map(|(s, _)| s)).find(|s| now(s) != s.bytes) {
        return Err(Failed::Unchanged(format!("other code at title+{:#x}", s.rva)));
    }
    for (i, (s, new)) in sites.iter().enumerate() {
        let at = base + s.rva;
        // SAFETY: by contract; compared above.
        let done = unsafe {
            match (new, <&[u8; 5]>::try_from(s.bytes)) {
                (New::Code(code), _) => larp_loader::patch(at, s.bytes, code),
                (New::Call(to), Ok(call)) if call[0] == 0xE8 => larp_loader::call_site(at, call, *to),
                (New::Call(to), _) => larp_loader::call_stub(at, s.bytes, &jump(*to)),
            }
        };
        let Err(why) = done else { continue };
        // SAFETY: the bytes just written there, and the title's own in their place again.
        let back = |s: &Site| unsafe { larp_loader::patch(base + s.rva, &now(s), s.bytes) };
        return Err(taken_back(format!("title+{:#x}: {why}", s.rva), &sites[..i], back));
    }
    Ok(())
}

/// `jmp [rip+0]` and the address.
fn jump(to: usize) -> [u8; 14] {
    let mut code = [0xFF, 0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    code[6..].copy_from_slice(&(to as u64).to_le_bytes());
    code
}

/// Counts `n` more; the sum where it is the first or has passed a power of two, for a line in the log.
fn counted(sum: &AtomicU64, n: u64) -> Option<u64> {
    let was = sum.fetch_add(n, Ordering::Relaxed);
    let now = was + n;
    (n != 0 && now.checked_ilog2() != was.checked_ilog2()).then_some(now)
}

/// Places the five in the image at `base`, each unless its switch is 0. Call before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    let table = larp_game::hooks::hooks(blake3_hex).and_then(|h| h.title_ends);
    // SAFETY (all five): the table is for this exact image (its hash), mapped at `base`, and no title
    // code runs yet.
    one("LARP_MANY_OPENINGS", "more than 255 doors and windows in view are counted right", &table, |t| unsafe { openings(base, &t.openings) });
    one("LARP_DRAWN_LIST_ENDS", "the frame's list of what is drawn ends at its last place", &table, |t| unsafe { drawn(base, &t.drawn) });
    one("LARP_ENTRY_MADE_FIRST", "an entry of the pool of what stands around is marked once it is made", &table, |t| unsafe { entry(base, &t.entry) });
    one("LARP_SAVE_WAIT", "a save waits 400 frames for its memory, not 100", &table, |t| unsafe { save_wait(base, &t.save_wait) });
    one("LARP_ENTRY_NO_TYPE", "a pack's entry that no table has a type for is passed over", &table, |t| unsafe { entry_type(base, &t.entry_type) });
}

/// One of them, and its line in the log.
fn one(switch: &str, what: &str, table: &Option<TitleEnds>, place: impl FnOnce(&TitleEnds) -> Result<(), Failed>) {
    if !larp_core::switch::on_or(switch, true) {
        tracing::info!("title: left as it is ({switch}=0): {what}");
        return;
    }
    match table.as_ref().map_or_else(|| Err(Failed::Unchanged("not known for this build".into())), place) {
        Ok(()) => tracing::info!("title: {what} ({switch})"),
        Err(why) => tracing::warn!("title: {what} ({switch}): {why}"),
    }
}

// The openings in view.

static OPENINGS: AtomicUsize = AtomicUsize::new(0);

/// # Safety
/// As [`install`].
unsafe fn openings(base: usize, o: &Openings) -> Result<(), Failed> {
    OPENINGS.store(base + o.count, Ordering::Relaxed);
    // SAFETY: the two are whole instructions, each replaced by one that gives the same register, its upper half
    // zero, and a no-op. The third reads the count; [`openings_read`] gives it and keeps what is needed behind it.
    unsafe {
        all(base, &[], &[
            (o.index, New::Code(&Openings::INDEX)),
            (o.next, New::Code(&Openings::NEXT)),
            (o.read, New::Call(openings_read as *const () as usize)),
        ])
    }
}

/// In place of `mov r12d, [the count]`, right behind a call and one load of `rax`: of the registers a
/// call may change only `rax` is needed behind it, and no flag.
#[unsafe(naked)]
extern "system" fn openings_read() {
    core::arch::naked_asm!(
        "mov r12, [rip + {count}]",
        "mov r12d, [r12]",
        "cmp r12d, 255",
        "jg 2f",
        "ret",
        "2:",
        "push rax",
        "sub rsp, 32",
        "mov ecx, r12d",
        "call {many}",
        "add rsp, 32",
        "pop rax",
        "ret",
        count = sym OPENINGS,
        many = sym many_openings,
    )
}

extern "system" fn many_openings(count: u32) {
    static TIMES: AtomicU64 = AtomicU64::new(0);
    if let Some(times) = counted(&TIMES, 1) {
        tracing::info!(count, times, "title: more than 255 doors and windows in view (LARP_MANY_OPENINGS)");
    }
}

// The lists of what is drawn.

/// Where the address behind the last object is kept, which is itself right behind the last place.
static END: AtomicUsize = AtomicUsize::new(0);

/// # Safety
/// As [`install`].
unsafe fn drawn(base: usize, d: &DrawnLists) -> Result<(), Failed> {
    END.store(base + d.end, Ordering::Relaxed);
    // SAFETY: the bounds first. Each stands for its `lock xadd` alone, or leaves the function as its own end does.
    // The jump goes to that end, past the note of the batch, with nothing pushed or exchanged on the way.
    unsafe {
        all(base, &d.entries, &[
            (d.one, New::Call(take_one as *const () as usize)),
            (d.batch, New::Call(take_batch as *const () as usize)),
            (d.note, New::Code(&DrawnLists::NO_NOTE)),
        ])
    }
}

/// In place of `lock xadd [the end], rax` in the function that adds one object (`rax`: 32 bytes): the
/// place in `rax`. Without one, back to that function's caller. `rcx`, `rdx` and `xmm0` are kept;
/// `r8` to `r11` are set anew behind it. Pushed there: rsi, rdi, rbx.
#[unsafe(naked)]
extern "system" fn take_one() {
    core::arch::naked_asm!(
        "mov r8, [rip + {end}]",
        "mov r9, rax",
        "mov rax, [r8]",
        "2:",
        "lea r10, [rax + r9]",
        "cmp r10, r8",
        "ja 3f",
        "lock cmpxchg [r8], r10",
        "jne 2b",
        "ret",
        "3:",
        "add rsp, 8",
        "pop rbx",
        "pop rdi",
        "pop rsi",
        "mov ecx, 1",
        "jmp {left_out}",
        end = sym END,
        left_out = sym left_out,
    )
}

/// In place of `lock xadd [rax], rsi` in the function that adds a batch (`rsi`: its bytes): the place
/// in `rsi`. Without room for all of it, back to that function's caller. `rdx`, `rdi` and `rbx` are
/// kept; the others are set anew behind it. Any other list than the one known is added to as before.
/// On the stack there: 20h bytes, then rbx, rdi, rsi.
#[unsafe(naked)]
extern "system" fn take_batch() {
    core::arch::naked_asm!(
        "mov r8, rax",
        "cmp r8, [rip + {end}]",
        "jne 4f",
        "mov rax, [r8]",
        "2:",
        "lea r10, [rax + rsi]",
        "cmp r10, r8",
        "ja 3f",
        "lock cmpxchg [r8], r10",
        "jne 2b",
        "mov rsi, rax",
        "ret",
        "3:",
        "mov rcx, rsi",
        "shr rcx, 5",
        "add rsp, 40",
        "pop rbx",
        "pop rdi",
        "pop rsi",
        "jmp {left_out}",
        "4:",
        "lock xadd [r8], rsi",
        "ret",
        end = sym END,
        left_out = sym left_out,
    )
}

/// Objects left out since the start.
static LEFT_OUT: AtomicU64 = AtomicU64::new(0);

extern "system" fn left_out(objects: u32) {
    if let Some(objects) = counted(&LEFT_OUT, objects.into()) {
        tracing::warn!(objects, "title: the frame's list of what is drawn is full: objects left out so far (LARP_DRAWN_LIST_ENDS)");
    }
}

// The pool's entry.

static ENTRY: OnceLock<(usize, PoolEntry)> = OnceLock::new();

/// # Safety
/// As [`install`].
unsafe fn entry(base: usize, e: &PoolEntry) -> Result<(), Failed> {
    let _ = ENTRY.set((base, *e));
    // SAFETY: the later mark first: were the early one gone alone, no entry would be marked. The call has the
    // arguments of the function it named. What the eleven bytes load is loaded anew before it is read.
    unsafe {
        all(base, &e.around, &[(e.last, New::Call(made as *const () as usize)), (e.mark, New::Code(&[0x90; 11]))])
    }
}

/// In place of the last step of making an entry: the number of its place goes to `slot`, and then the
/// place is marked, for others behind all that was stored in the entry.
unsafe extern "system" fn made(slot: *mut u64, place: u64) {
    let (base, e) = ENTRY.get().expect("set before the call was changed");
    // SAFETY: the title's own store; then its own mark, at the place it took from this pool, whose
    // address and marks stay for as long as the title runs. Others change the word only by whole.
    unsafe {
        slot.write(place);
        let pool = ((base + e.pool) as *const usize).read();
        let mask = ((pool + e.mask_at) as *const u32).read();
        let marks = ((pool + e.marks_at) as *const *mut u32).read();
        AtomicU32::from_ptr(marks.add(place as usize)).fetch_or(mask, Ordering::AcqRel);
    }
}

// The wait for a save's memory.

static SAVE: OnceLock<(usize, SaveWait)> = OnceLock::new();

/// # Safety
/// As [`install`].
unsafe fn save_wait(base: usize, s: &SaveWait) -> Result<(), Failed> {
    let _ = SAVE.set((base, *s));
    let long = SaveWait::frames(SaveWait::OURS);
    let mut sites: Vec<_> = s.frames.iter().map(|&rva| (Site { rva, bytes: &SaveWait::TITLES }, New::Code(&long))).collect();
    sites.push((s.ready, New::Call(ready as *const () as usize)));
    // SAFETY: whole instructions, `mov dword [rsp+20h], frames`; the call has the arguments and the answer of the
    // function it named.
    unsafe { all(base, &[], &sites) }
}

/// Of a wait: longer than the title would have let it, or over without the memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wait {
    Longer,
    GivenUp,
}

/// What there is to say of a wait that ends at frame `until`, looked at in frame `now`. The title gives
/// up where `now` is past `until`.
fn wait(ready: bool, now: u32, until: u32) -> Option<Wait> {
    if ready {
        None
    } else if now > until {
        Some(Wait::GivenUp)
    } else {
        (now.wrapping_sub(until.wrapping_sub(SaveWait::OURS)) > SaveWait::WAS).then_some(Wait::Longer)
    }
}

/// In place of the question whether the memory is there, asked each frame of a wait with an end.
unsafe extern "system" fn ready(handle: *const u32) -> u8 {
    /// The wait and what was said of it last.
    static SAID: AtomicU64 = AtomicU64::new(0);
    let (base, s) = SAVE.get().expect("set before the call was changed");
    // SAFETY: the function the call named, with its argument; then the handle's own second word and
    // the title's count of frames, as the title reads them next.
    let (ready, now, until) = unsafe {
        let title: unsafe extern "system" fn(*const u32) -> u8 = std::mem::transmute(base + s.asks);
        (title(handle), ((base + s.frame) as *const u32).read_volatile(), handle.add(1).read())
    };
    if let Some(w) = wait(ready != 0, now, until) {
        let this = (u64::from(until) << 2) | (w as u64 + 1);
        if SAID.swap(this, Ordering::Relaxed) != this {
            match w {
                Wait::Longer => tracing::info!("title: a save's memory is not there after 100 frames, where the game gave up; it waits on, to 400 (LARP_SAVE_WAIT)"),
                Wait::GivenUp => tracing::warn!("title: a save's memory did not come in 400 frames; the game gives that save up (LARP_SAVE_WAIT)"),
            }
        }
    }
    ready
}

// The entry without a type.

static TYPES: OnceLock<(usize, EntryType)> = OnceLock::new();

/// A record of the last table that has neither a type nor a size.
static NO_RECORD: [u8; 16] = {
    let mut record = [0; 16];
    record[EntryType::TYPE_AT] = EntryType::NO_TYPE;
    record[EntryType::SIZED_AT] = 0;
    record
};

thread_local! {
    /// Whether this thread registers a pack itself.
    static OWN: Cell<bool> = const { Cell::new(false) };
}

/// # Safety
/// As [`install`].
unsafe fn entry_type(base: usize, t: &EntryType) -> Result<(), Failed> {
    let _ = TYPES.set((base, *t));
    // SAFETY: each call has the arguments and the answer of the function it named. The pack's own first: without it
    // the "no type" must not be told.
    unsafe {
        all(base, &t.around, &[
            (t.own, New::Call(registers_own as *const () as usize)),
            (t.asks_type, New::Call(last_table as *const () as usize)),
            (t.asks_size, New::Call(last_table as *const () as usize)),
        ])
    }
}

/// In place of the last table's lookup: its record, or [`NO_RECORD`] where the title can take that.
unsafe extern "system" fn last_table(tables: *const u64, entry: u32) -> *const u8 {
    let (base, t) = TYPES.get().expect("set before the call was changed");
    // SAFETY: the function the call named, with its arguments.
    let record = unsafe {
        let title: unsafe extern "system" fn(*const u64, u32) -> *const u8 = std::mem::transmute(base + t.lookup);
        title(tables, entry)
    };
    if !record.is_null() {
        return record;
    }
    if OWN.get() {
        tracing::error!(entry, "title: a pack of the game has no type in the pack around it, and the game ends here: check the game's files, one is damaged or changed");
        return record;
    }
    static TIMES: AtomicU64 = AtomicU64::new(0);
    if let Some(times) = counted(&TIMES, 1) {
        tracing::warn!(entry, times, "title: a pack's entry has no type in any table and is passed over, where the game ended: check the game's files, one may be damaged or changed (LARP_ENTRY_NO_TYPE)");
    }
    NO_RECORD.as_ptr()
}

/// In place of the registration of a pack itself.
unsafe extern "system" fn registers_own(handle: *mut u32, entry: u32) -> u64 {
    let (base, t) = TYPES.get().expect("set before the call was changed");
    let before = OWN.replace(true);
    // SAFETY: the function the call named, with its arguments.
    let answer = unsafe {
        let title: unsafe extern "system" fn(*mut u32, u32) -> u64 = std::mem::transmute(base + t.register);
        title(handle, entry)
    };
    OWN.set(before);
    answer
}

#[cfg(test)]
mod tests;
