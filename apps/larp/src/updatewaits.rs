//! `LARP_FRAME_TIMELINE=1`: what the title's update thread waits for, as rows of the frame's
//! timeline (`larp_gpu::timeline`, kind 5): each wait for a group of its jobs (240) and the wait
//! for the render thread to be done with the frame before (241).
//!
//! Without the timeline nothing is placed. With it the title's two functions run as they did;
//! their begin and end are read and a row is kept.
//!
//! A row of a group says in `extra` which one: the low 32 bits are the place in the title the
//! wait returns to, the high ones the group's table of functions, both as offsets in the image.
//!
//! And the title's jobs, wherever they run: a row for each of 0.3 ms or more (kind 7) and for the one that
//! ended last before a wait for its group did (kind 8), with its function and its processor
//! time beside its time (slow work, or a job that had no processor); and a line in the log for each
//! wait of 15 ms or more. A job that is split runs as parts, by another function of the title's: they
//! have rows of kind 7 too, without a group. Not seen: batches of small jobs (title+0x256FA70).

use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

use larp_gpu::timeline;

/// The functions as they were, and where the image is.
static JOIN: AtomicUsize = AtomicUsize::new(0);
static RENDER_DONE: AtomicUsize = AtomicUsize::new(0);
static JOB_RUN: AtomicUsize = AtomicUsize::new(0);
static JOB_TOLD: AtomicUsize = AtomicUsize::new(0);
static PART_RUN: AtomicUsize = AtomicUsize::new(0);
static BASE: AtomicUsize = AtomicUsize::new(0);
/// Where the title's run of a job is, and its length: a job told from there ran on this thread.
static RUN_AT: AtomicUsize = AtomicUsize::new(0);
const RUN_LEN: usize = 825;

thread_local! {
    /// When the job this thread runs began.
    static STARTED: Cell<Option<timeline::JobStart>> = const { Cell::new(None) };
    /// The part of a split job this thread is in: its start and its function.
    static PART: Cell<Option<(timeline::JobStart, u32)>> = const { Cell::new(None) };
}

fn end_part() {
    if let Some((start, function)) = PART.take() {
        timeline::part_done(start, function);
    }
}

/// In place of `part_run(item)`.
extern "system" fn part(item: usize) -> u8 {
    // SAFETY: the function as it was, and its item, whose job it reads first.
    let (original, function): (extern "system" fn(usize) -> u8, usize) = unsafe {
        let job = ((item + 0x18) as *const usize).read();
        (std::mem::transmute(PART_RUN.load(Ordering::Acquire)), ((job + 0x30) as *const usize).read())
    };
    let function = function.wrapping_sub(BASE.load(Ordering::Relaxed)) as u32;
    PART.set(timeline::job_start().map(|start| (start, function)));
    let result = original(item);
    end_part();
    result
}

unsafe extern "C" {
    fn larp_job_group_join();
    fn larp_job_told();
}

// The title's call comes here: its group is in rcx, and the function reads no other argument
// (rdx is written before it is used), so the place it returns to can go in rdx. A jump, so
// the stack is the title's own.
std::arch::global_asm!(
    "
    .globl larp_job_group_join
larp_job_group_join:
    mov rdx, [rsp]
    jmp {joined}
    ",
    joined = sym joined,
);

// As above: `job_told(told, job)` reads no third argument.
std::arch::global_asm!(
    "
    .globl larp_job_told
larp_job_told:
    mov r8, [rsp]
    jmp {told}
    ",
    told = sym told,
);

/// In place of `job_run(job, _, _, _)`. Another may run inside a job: the outer one's start is
/// put back after it.
extern "system" fn run(job: usize, second: u32, third: u32, fourth: usize) -> u64 {
    // SAFETY: the function as it was, with its four arguments.
    let original: extern "system" fn(usize, u32, u32, usize) -> u64 = unsafe { std::mem::transmute(JOB_RUN.load(Ordering::Acquire)) };
    // After the last part of a split job the title goes on with this in the same call.
    end_part();
    let outer = STARTED.replace(timeline::job_start());
    let result = original(job, second, third, fourth);
    STARTED.set(outer);
    result
}

/// In place of `job_told(told, job)`; `back`: where it returns to.
extern "system" fn told(told: usize, job: usize, back: usize) -> u64 {
    // SAFETY: a job of the title's that its group still counts: its function, its group, and that one's
    // first word, which the title reads right after.
    let (function, group, table) = unsafe {
        let group = ((job + 0x80) as *const usize).read();
        (((job + 0x50) as *const usize).read(), group, (group as *const usize).read())
    };
    let base = BASE.load(Ordering::Relaxed);
    let place = |at: usize| at.wrapping_sub(base) as u32;
    let here = back.wrapping_sub(RUN_AT.load(Ordering::Relaxed)) < RUN_LEN;
    timeline::job_done(if here { STARTED.get() } else { None }, group, place(table), place(function));
    if here {
        // The next job the title runs in the same call begins now.
        STARTED.set(timeline::job_start());
    }
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize) -> u64 = unsafe { std::mem::transmute(JOB_TOLD.load(Ordering::Acquire)) };
    original(told, job)
}

/// In place of `job_group_join_q(group)`; `back`: where it returns to.
extern "system" fn joined(group: usize, back: usize) -> u64 {
    // SAFETY: the function as it was, which takes the group alone.
    let original: extern "system" fn(usize) -> u64 = unsafe { std::mem::transmute(JOIN.load(Ordering::Acquire)) };
    // SAFETY: the group's first word, which the function reads itself.
    let table = unsafe { (group as *const usize).read() };
    let base = BASE.load(Ordering::Relaxed);
    let place = |at: usize| at.wrapping_sub(base) as u32;
    let since = timeline::since();
    let result = original(group);
    timeline::joined(since, group, place(table), place(back));
    result
}

/// In place of `sem_render_done_wait()`.
extern "system" fn render_done() -> u64 {
    // SAFETY: the function as it was, without arguments.
    let original: extern "system" fn() -> u64 = unsafe { std::mem::transmute(RENDER_DONE.load(Ordering::Acquire)) };
    let since = timeline::since();
    let result = original();
    timeline::waited(since, timeline::RENDER_WAITED, 0);
    result
}

/// With the timeline on, puts them in the image at `base`, if it is a build we have them for. Call
/// before the title runs.
pub fn place(blake3_hex: &str, base: usize) {
    if timeline::since().is_none() {
        return;
    }
    BASE.store(base, Ordering::Relaxed);
    let hooks = larp_game::hooks::hooks(blake3_hex);
    let places = [
        ("job_group_join_q", hooks.and_then(|h| h.job_group_join), larp_job_group_join as *const () as usize, &JOIN),
        ("sem_render_done_wait", hooks.and_then(|h| h.render_done_wait), render_done as *const () as usize, &RENDER_DONE),
        ("job_run", hooks.and_then(|h| h.job_run), run as *const () as usize, &JOB_RUN),
        ("job_told", hooks.and_then(|h| h.job_told), larp_job_told as *const () as usize, &JOB_TOLD),
        ("part_run", hooks.and_then(|h| h.part_run), part as *const () as usize, &PART_RUN),
    ];
    if let Some(f) = hooks.and_then(|h| h.job_run) {
        RUN_AT.store(base + f.rva, Ordering::Relaxed);
    }
    for (name, function, replacement, original) in places {
        let Some(f) = function else {
            tracing::warn!("frame timeline: no {name} for this build: what it does is not in the file");
            continue;
        };
        // SAFETY: the table is for this exact image (its hash), mapped at `base`, and no title code
        // runs yet.
        match unsafe { larp_loader::detour(base + f.rva, f.entry, f.rip_relative, replacement, original) } {
            Ok(()) => tracing::info!("frame timeline: {name} at title+{:#x}: in the file", f.rva),
            Err(e) => tracing::warn!("frame timeline: {name} at title+{:#x} not placed: {e}", f.rva),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};
    use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};

    /// `job_group_join_q` of 1.0.2.1, whole; the displacement of its call at 73 is the test's.
    const FUNCTION: [u8; 97] = [
        0x56, 0x48, 0x83, 0xEC, 0x20, 0x8B, 0x41, 0x48, 0x85, 0xC0, 0x75, 0x24, 0xC6, 0x81, 0xC1, 0x00, 0x00, 0x00, 0x00, 0x48,
        0x8D, 0x15, 0x56, 0x00, 0x00, 0x00, 0x48, 0x8B, 0x01, 0x48, 0x8B, 0x40, 0x40, 0x48, 0x39, 0xD0, 0x75, 0x33, 0x48, 0x83,
        0xC4, 0x20, 0x5E, 0xE9, 0x40, 0x00, 0x00, 0x00, 0xB8, 0x00, 0x00, 0x00, 0x80, 0xF0, 0x0F, 0xC1, 0x41, 0x48, 0x85, 0xC0,
        0x74, 0x12, 0x48, 0x8B, 0x41, 0x50, 0x48, 0x89, 0xCE, 0x48, 0x89, 0xC1, 0xE8, 0x43, 0xFB, 0x0D, 0xFB, 0x48, 0x89, 0xF1,
        0xC7, 0x41, 0x48, 0x00, 0x00, 0x00, 0x00, 0xEB, 0xB3, 0x48, 0x83, 0xC4, 0x20, 0x5E, 0x48, 0xFF, 0xE0,
    ];

    #[repr(C, align(16))]
    struct Group {
        table: *const usize,
        rest: [u8; 0x40],
        count: i32,
        _pad: i32,
        event: usize,
        after: [u8; 0x100],
    }

    extern "system" fn own(group: *const Group) -> u64 {
        // SAFETY: the test's group.
        unsafe { (*group).count as u64 + 0x1_0000_0007 }
    }

    /// A stand-in for the title's run of a job, with its first and last steps: three registers kept,
    /// the job's function called, the job told, and all four arguments given on. The detours are as in
    /// play; `job_told` is the title's own bytes.
    #[test]
    fn a_job_is_told_with_its_function_and_group() {
        static SEEN: AtomicUsize = AtomicUsize::new(0);
        extern "system" fn work(job: usize) {
            SEEN.store(job, Ordering::Relaxed);
        }
        // SAFETY: the test's own page and memory.
        unsafe {
            let page = VirtualAlloc(std::ptr::null(), 0x1000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) as *mut u8;
            assert!(!page.is_null());
            let mut code: Vec<u8> = vec![
                0x41, 0x57, 0x41, 0x56, 0x41, 0x55, // push r15, r14, r13
                0x48, 0x83, 0xEC, 0x20, // sub rsp, 20h
                0x49, 0x89, 0xCF, // mov r15, rcx
                0x4D, 0x89, 0xCE, // mov r14, r9
                0x41, 0x89, 0xD5, // mov r13d, edx
                0x45, 0x01, 0xC5, // add r13d, r8d
                0x41, 0xFF, 0x57, 0x50, // call [r15+50h]
                0x4C, 0x89, 0xF1, // mov rcx, r14
                0x4C, 0x89, 0xFA, // mov rdx, r15
                0xE8, 0, 0, 0, 0, // call job_told
            ];
            let after = code.len();
            code.extend([0x44, 0x89, 0xE8]); // mov eax, r13d
            code.extend([0x48, 0x83, 0xC4, 0x20, 0x41, 0x5D, 0x41, 0x5E, 0x41, 0x5F, 0xC3]);
            code[after - 4..after].copy_from_slice(&(0x200 - after as i32).to_le_bytes());
            std::ptr::copy_nonoverlapping(code.as_ptr(), page, code.len());
            let tell = [0x48u8, 0x89, 0x91, 0x88, 0x0A, 0x00, 0x00, 0xC3];
            std::ptr::copy_nonoverlapping(tell.as_ptr(), page.add(0x200), tell.len());
            let hooks = larp_game::hooks::hooks("b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93").unwrap();
            let (f, t) = (hooks.job_run.unwrap(), hooks.job_told.unwrap());
            larp_loader::detour(page as usize, f.entry, f.rip_relative, run as *const () as usize, &JOB_RUN).unwrap();
            larp_loader::detour(page as usize + 0x200, t.entry, t.rip_relative, larp_job_told as *const () as usize, &JOB_TOLD).unwrap();
            let table = 0u64;
            let group = [&table as *const u64 as usize];
            let mut job = [0usize; 32];
            job[0x50 / 8] = work as *const () as usize;
            job[0x80 / 8] = group.as_ptr() as usize;
            let mut told = [0usize; 0xA90 / 8];
            let title: extern "system" fn(usize, u32, u32, usize) -> u64 = std::mem::transmute(page);
            let at = job.as_ptr() as usize;
            assert_eq!(title(at, 40, 2, told.as_mut_ptr() as usize) as u32, 42);
            assert_eq!(SEEN.load(Ordering::Relaxed), at);
            assert_eq!(std::ptr::read_volatile(&told[0xA88 / 8]), at);
        }
    }

    /// A stand-in for the title's run of a part, with its first and last steps: the detour is as in
    /// play, the item arrives, the parts' function is called with it, and the answer comes back.
    #[test]
    fn a_part_runs_as_it_did() {
        static SEEN: AtomicUsize = AtomicUsize::new(0);
        extern "system" fn work(item: usize) {
            SEEN.store(item, Ordering::Relaxed);
        }
        // SAFETY: the test's own page and memory.
        unsafe {
            let page = VirtualAlloc(std::ptr::null(), 0x1000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) as *mut u8;
            assert!(!page.is_null());
            let code = [
                0x41, 0x56, 0x56, 0x57, 0x53, // push r14, rsi, rdi, rbx
                0x48, 0x83, 0xEC, 0x28, // sub rsp, 28h
                0x48, 0x8B, 0x41, 0x18, // mov rax, [rcx+18h]
                0xFF, 0x50, 0x30, // call [rax+30h]
                0xB0, 0x01, // mov al, 1
                0x48, 0x83, 0xC4, 0x28, 0x5B, 0x5F, 0x5E, 0x41, 0x5E, 0xC3,
            ];
            std::ptr::copy_nonoverlapping(code.as_ptr(), page, code.len());
            let f = larp_game::hooks::hooks("b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93").unwrap().part_run.unwrap();
            larp_loader::detour(page as usize, f.entry, f.rip_relative, part as *const () as usize, &PART_RUN).unwrap();
            let mut job = [0usize; 8];
            job[0x30 / 8] = work as *const () as usize;
            let mut item = [0usize; 4];
            item[0x18 / 8] = job.as_ptr() as usize;
            let title: extern "system" fn(usize) -> u8 = std::mem::transmute(page);
            assert_eq!(title(item.as_ptr() as usize), 1);
            assert_eq!(SEEN.load(Ordering::Relaxed), item.as_ptr() as usize);
            assert!(PART.get().is_none());
        }
    }

    /// The title's own bytes, with the detour as in play: the group arrives, the group's function
    /// gives the result, with nothing to wait for and with an event to wait for.
    #[test]
    fn the_titles_join_runs_as_it_did() {
        // SAFETY: the test's own page, its own group and event.
        unsafe {
            let page = VirtualAlloc(std::ptr::null(), 0x1000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) as *mut u8;
            assert!(!page.is_null());
            std::ptr::copy_nonoverlapping(FUNCTION.as_ptr(), page, FUNCTION.len());
            // The wait it calls, as the title has it: `mov edx, -1`, `jmp [WaitForSingleObject]`.
            let wait = page.add(0x200);
            let code = [0xBAu8, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x25, 0, 0, 0, 0];
            std::ptr::copy_nonoverlapping(code.as_ptr(), wait, code.len());
            wait.add(code.len()).cast::<usize>().write_unaligned(windows_sys::Win32::System::Threading::WaitForSingleObject as *const () as usize);
            page.add(73).cast::<i32>().write_unaligned(0x200 - 77);
            BASE.store(page as usize, Ordering::Relaxed);
            let f = larp_game::hooks::hooks("b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93").unwrap().job_group_join.unwrap();
            larp_loader::detour(page as usize, f.entry, f.rip_relative, larp_job_group_join as *const () as usize, &JOIN).unwrap();
            let join: extern "system" fn(*mut Group) -> u64 = std::mem::transmute(page);
            let mut table = [0usize; 9];
            table[8] = own as *const () as usize;
            let event = CreateEventW(std::ptr::null(), 0, 0, std::ptr::null());
            let mut group = Group { table: table.as_ptr(), rest: [0; 0x40], count: 0, _pad: 0, event: event as usize, after: [1; 0x100] };
            assert_eq!(join(&mut group), 0x1_0000_0007);
            assert_eq!(group.after[193 - 0x58], 0);
            group.count = 3;
            let at = event as usize;
            let setter = std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(30));
                SetEvent(at as _);
            });
            let began = std::time::Instant::now();
            assert_eq!(join(&mut group), 0x1_0000_0007);
            assert!(began.elapsed().as_millis() >= 20);
            setter.join().unwrap();
        }
    }
}
