//! Each fix on code that runs: functions of these tests around the title's instructions that are
//! changed, at their places in an image of nothing else, or the title's own functions where
//! `LARP_TITLE_EXE` names the executable.

use std::sync::atomic::AtomicBool;
use std::sync::{LazyLock, Mutex};

use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_NOACCESS, VirtualAlloc};

use super::*;

const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

fn table() -> TitleEnds {
    larp_game::hooks::hooks(BUILD).and_then(|h| h.title_ends).expect("the build's own")
}

/// One image for all: the hooks know a single one, as in the game.
static IMAGE: LazyLock<usize> = LazyLock::new(|| {
    // SAFETY: a range of this process's own, never freed.
    let base = unsafe { VirtualAlloc(std::ptr::null(), 0xB00_0000, MEM_RESERVE, PAGE_NOACCESS) } as usize;
    assert_ne!(base, 0);
    base
});

/// `len` bytes of the image in use; where.
fn room(rva: usize, len: usize) -> usize {
    let at = *IMAGE + rva;
    // SAFETY: inside the range; pages in use already keep what they hold.
    assert!(!unsafe { VirtualAlloc(at as *const _, len, MEM_COMMIT, PAGE_EXECUTE_READWRITE) }.is_null());
    at
}

fn put(rva: usize, code: &[u8]) -> usize {
    let at = room(rva, code.len());
    // SAFETY: just made writable; nothing runs there yet.
    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), at as *mut u8, code.len()) };
    at
}

fn put_site(s: &Site) {
    put(s.rva, s.bytes);
}

/// The title's own bytes, where the executable is named.
fn titles(rva: usize, end: usize) -> Option<Vec<u8>> {
    static FILE: LazyLock<Option<Vec<u8>>> = LazyLock::new(|| std::env::var("LARP_TITLE_EXE").ok().and_then(|p| std::fs::read(p).ok()));
    let image = FILE.as_ref()?;
    let word = |at: usize| u16::from_le_bytes([image[at], image[at + 1]]) as usize;
    let dword = |at: usize| u32::from_le_bytes(image[at..at + 4].try_into().unwrap()) as usize;
    let pe = dword(0x3C);
    let sections = pe + 24 + word(pe + 20);
    (0..word(pe + 6)).find_map(|i| {
        let s = sections + 40 * i;
        let (at, raw, file) = (dword(s + 12), dword(s + 16), dword(s + 20));
        (at <= rva && end <= at + raw).then(|| image[file + rva - at..file + end - at].to_vec())
    })
}

/// `jmp rel32` or another instruction (`op`) that ends in one, from `at` to `to`.
fn far(op: &[u8], at: usize, to: usize) -> Vec<u8> {
    let end = at + op.len() + 4;
    [op, &(to as i32 - end as i32).to_le_bytes()].concat()
}

/// A line of code at `at`, filled up with no-ops to `to`.
fn padded(at: usize, to: usize, code: &[u8]) {
    assert!(code.len() <= to - at);
    let mut code = code.to_vec();
    code.resize(to - at, 0x90);
    put(at, &code);
}

fn bytes(rva: usize, len: usize) -> Vec<u8> {
    // SAFETY: in use by the test that asks.
    unsafe { std::slice::from_raw_parts((*IMAGE + rva) as *const u8, len) }.to_vec()
}

/// All sites or none, and what is told.
#[test]
fn all_are_changed_or_none() {
    const AT: usize = 0x1000;
    let (a, b) = (Site { rva: AT, bytes: &[0x11, 0x12, 0x13] }, Site { rva: AT + 0x10, bytes: &[0x21, 0x22, 0x23, 0x24, 0x25, 0x26] });
    let short = Site { rva: AT + 0x20, bytes: &[0x31, 0x32] };
    let other = Site { rva: AT + 0x10, bytes: &[0x21, 0x22, 0x23, 0x24, 0x25, 0x27] };
    for s in [&a, &b, &short] {
        put_site(s);
    }
    let was = bytes(AT, 0x30);
    let hook = counted as *const () as usize;
    // SAFETY: nothing runs there.
    unsafe {
        let new = New::Code(&[1, 2, 3]);
        assert!(all(*IMAGE, &[], &[(a, new), (other, New::Call(hook))]).unwrap_err().to_string().contains("other code at title+0x1010"));
        assert!(all(*IMAGE, &[other], &[(a, new)]).is_err());
        assert_eq!(bytes(AT, 0x30), was);
        // Two bytes have no room for a call: found out only once the others are changed.
        let told = all(*IMAGE, &[], &[(a, new), (b, New::Call(hook)), (short, New::Call(hook))]).unwrap_err().to_string();
        assert!(told.starts_with("not changed: title+0x1020") && !told.contains("stays"), "{told}");
        assert_eq!(bytes(AT, 0x30), was);
        all(*IMAGE, &[b], &[(a, new), (b, New::Call(hook))]).expect("all");
    }
    assert_eq!((bytes(AT, 3), bytes(AT + 0x10, 1), bytes(AT + 0x15, 1)), (vec![1, 2, 3], vec![0xE8], vec![0x90]));
}

/// A site that cannot be put back is told as what it is: the fix is there in part.
#[test]
fn what_stays_changed_is_not_told_as_unchanged() {
    let site = |rva| (Site { rva, bytes: &[0x11] }, New::Code(&[0x90]));
    let mut asked = Vec::new();
    let told = taken_back("why".into(), &[site(0x10), site(0x20), site(0x30)], |s| {
        asked.push(s.rva);
        if s.rva == 0x20 { Err("refused") } else { Ok(()) }
    });
    assert_eq!(asked, [0x30, 0x20, 0x10], "the others are put back all the same");
    assert_eq!(told.to_string(), "only a part of it is in place, which could not be taken back: why; title+0x20 stays changed: refused");
    let told = taken_back("why".into(), &[site(0x10)], |_| Ok::<_, &str>(()));
    assert_eq!(told.to_string(), "not changed: why");
}

/// Another build is left alone.
#[test]
fn another_build_is_refused() {
    install("00", 0);
    let mut asked = false;
    one("LARP_TEST_NEVER_SET", "", &None, |_| { asked = true; Ok(()) });
    assert!(!asked);
}

#[test]
fn a_line_as_the_sum_doubles() {
    let sum = AtomicU64::new(0);
    let told: Vec<_> = [0, 1, 1, 1, 1, 3, 320, 1].iter().map(|&n| counted(&sum, n)).collect();
    assert_eq!(told, [None, Some(1), Some(2), None, Some(4), None, Some(327), None]);
}

/// The walk over the openings: each once, up to 350; the title's own goes round from 256 on.
#[test]
fn every_opening_in_view_is_met_once() {
    let o = table().openings;
    let (start, end) = (0x4D_B3A0, 0x4D_BD62);
    // push r12, r14, rsi; sub rsp, 0B0h; mov rsi, rcx; xor r14d, r14d; mov eax, 1234h.
    padded(start, o.read.rva, &[
        0x41, 0x54, 0x41, 0x56, 0x56, 0x48, 0x81, 0xEC, 0xB0, 0, 0, 0, 0x48, 0x89, 0xCE, 0x45, 0x31, 0xF6, 0xB8, 0x34, 0x12, 0, 0,
    ]);
    put_site(&o.read);
    // mov [rsp+0ACh], r12d; mov [rsi+1000h], eax; to the index.
    let at = o.read.rva + 7;
    let code = [0x44, 0x89, 0xA4, 0x24, 0xAC, 0, 0, 0, 0x89, 0x86, 0, 0x10, 0, 0];
    put(at, &[&code[..], &far(&[0xE9], at + code.len(), o.index.rva)].concat());
    put_site(&o.index);
    // inc dword [rsi+rax*4]; dec dword [rsi+1004h]; to the end at 0; to the step.
    let at = o.index.rva + 4;
    let code = [0xFF, 0x04, 0x86, 0xFF, 0x8E, 0x04, 0x10, 0, 0];
    let out = far(&[0x0F, 0x84], at + code.len(), end);
    put(at, &[&code[..], &out, &far(&[0xE9], at + code.len() + out.len(), o.next.rva)].concat());
    put_site(&o.next);
    // cmp [rsp+0ACh], eax; jg back.
    let at = o.next.rva + 7;
    let code = [0x39, 0x84, 0x24, 0xAC, 0, 0, 0];
    put(at, &[&code[..], &far(&[0x0F, 0x8F], at + code.len(), o.index.rva)].concat());
    // add rsp, 0B0h; pop rsi, r14, r12; ret.
    put(end, &[0x48, 0x81, 0xC4, 0xB0, 0, 0, 0, 0x5E, 0x41, 0x5E, 0x41, 0x5C, 0xC3]);
    let count = room(o.count, 4) as *mut i32;

    let walk = |openings: i32| {
        let mut met = [0u32; 0x402];
        met[0x401] = 2000;
        // SAFETY: the function above, which writes in `met` alone.
        unsafe {
            count.write(openings);
            std::mem::transmute::<usize, extern "system" fn(*mut u32)>(*IMAGE + start)(met.as_mut_ptr());
        }
        assert_eq!(met[0x400], 0x1234, "rax is kept");
        (met[..0x400].iter().rposition(|&n| n != 0).unwrap() + 1, met.iter().take(350).copied().max().unwrap(), met[0x401])
    };
    assert_eq!(walk(255), (255, 1, 2000 - 255));
    // The title's own: only the first 256, over and over, until the test's own end.
    assert_eq!(walk(300), (256, 8, 0));
    // SAFETY: whole instructions of the code above, which does not run now.
    unsafe { openings(*IMAGE, &o) }.expect("placed");
    for openings in [1, 255, 256, 257, 350] {
        assert_eq!(walk(openings), (openings as usize, 1, 2000 - openings as u32));
    }
}

unsafe extern "system" fn copy(to: *mut u8, from: *const u8, len: usize) {
    // SAFETY: the title's memcpy, with its arguments.
    unsafe { std::ptr::copy_nonoverlapping(from, to, len) }
}

/// The drawn list takes 47,500 objects, by one and by batches and from eight threads, and no more.
#[test]
fn the_drawn_list_ends_at_its_last_place() {
    let d = table().drawn;
    const PLACES: usize = 47_500;
    let [one_at, batch_at] = d.entries.map(|s| s.rva);
    let real = titles(one_at, 0x25E_645E).zip(titles(batch_at, 0x4F2_AB54));
    if let Some((one, batch)) = &real {
        put(one_at, one);
        put(batch_at, batch);
        // What the first reads and goes on to, and the second's memcpy.
        for (rva, len) in [(0x8D7_AA78, 8), (0x8FD_C4E0, 8), (0x63D_EEC0, 0x400)] {
            room(rva, len);
        }
        put(0x4F2_AB60, &[0xC3]);
        put(0x5F4_0560, &jump(copy as *const () as usize));
    } else {
        eprintln!("LARP_TITLE_EXE names no executable: functions of the test's own");
        padded(one_at, d.one.rva, d.entries[0].bytes);
        put_site(&d.one);
        // mov [rax], rcx; or byte [rcx+33h], 2; pop rbx, rdi, rsi; ret.
        put(d.one.rva + 9, &[0x48, 0x89, 0x08, 0x80, 0x49, 0x33, 0x02, 0x5B, 0x5F, 0x5E, 0xC3]);
        // shl rsi, 5; mov rdi, rdx; mov rax, [rcx]; mov rax, [rax+28578h].
        let code = [0x48, 0xC1, 0xE6, 0x05, 0x48, 0x89, 0xD7, 0x48, 0x8B, 0x01, 0x48, 0x8B, 0x80, 0x78, 0x85, 0x02, 0];
        padded(batch_at, d.batch.rva, &[d.entries[1].bytes, &code].concat());
        put_site(&d.batch);
        // mov rcx, [rdi+10h]; mov [rsi], rcx: the first object. Then the note, where it stops.
        padded(d.batch.rva + 5, d.note.rva, &[0x48, 0x8B, 0x4F, 0x10, 0x48, 0x89, 0x0E]);
        put_site(&d.note);
        padded(d.note.rva + 3, d.note.rva + 0x40, &[0x0F, 0x0B]);
        put(d.note.rva + 0x40, &[0x48, 0x83, 0xC4, 0x20, 0x5B, 0x5F, 0x5E, 0xC3]);
    }
    let first = room(d.first - 0x10, PLACES * 32 + 0x100) + 0x10;
    let end = (*IMAGE + d.end) as *mut usize;
    let behind = (*IMAGE + d.end + 8) as *mut u64;
    // SAFETY: the code above, compared first; nothing runs it now.
    unsafe { drawn(*IMAGE, &d) }.expect("placed");

    // An object as the title's with no model of its own.
    let object = || {
        let mut o = [0u64; 0x20];
        o[0xA0 / 8] = 0x7FFE << 32;
        o
    };
    let flagged = |o: &[u64; 0x20]| o[0x30 / 8] >> 24 & 2 != 0;
    // SAFETY: the functions above with what they take, on memory of this test.
    let add = |o: &mut [u64; 0x20]| unsafe { std::mem::transmute::<usize, extern "system" fn(*mut u64)>(*IMAGE + one_at)(o.as_mut_ptr()) };
    let (mut notes, mut noted) = ([0u64; 4], 0u32);
    let mut lists = vec![0usize; 0x28598 / 8];
    lists[0x28578 / 8] = end as usize;
    lists[0x28588 / 8] = notes.as_mut_ptr() as usize;
    lists[0x28590 / 8] = &raw mut noted as usize;
    let batch = |lists: &[usize], objects: usize| {
        let mut job = vec![7u64; 2 + 4 * objects];
        job[0] = (objects as u64) << 32;
        let context = [lists.as_ptr()];
        // SAFETY: as above.
        unsafe { std::mem::transmute::<usize, extern "system" fn(*const *const usize, *const u64)>(*IMAGE + batch_at)(context.as_ptr(), job.as_ptr()) }
    };
    // SAFETY: the list of this test, with no other thread at it where these are used.
    let taken = || unsafe { (end.read() - first) / 32 };
    let place = |i: usize| unsafe { ((first + 32 * i) as *const u64).read() };
    let from = |i: usize| unsafe { end.write(first + 32 * i) };
    let left = || LEFT_OUT.load(Ordering::Relaxed);
    // SAFETY: behind the list, in use.
    unsafe { behind.write(0x55AA) };

    from(0);
    batch(&lists, 320);
    let mut o = object();
    add(&mut o);
    assert_eq!((taken(), place(0), place(320), left()), (321, 7, o.as_ptr() as u64, 0));
    assert!(flagged(&o));

    // The last places: a batch that fits exactly, one that does not, one that is whole behind the end.
    from(PLACES - 100);
    batch(&lists, 101);
    assert_eq!((taken(), left()), (PLACES - 100, 101));
    batch(&lists, 99);
    batch(&lists, 0);
    let mut o = object();
    add(&mut o);
    assert_eq!((taken(), place(PLACES - 1), left()), (PLACES, o.as_ptr() as u64, 101));
    let mut o = object();
    add(&mut o);
    batch(&lists, 1);
    assert_eq!((taken(), left(), flagged(&o)), (PLACES, 103, false));

    // A list that is not this one is added to as before, whatever its end.
    let mut own = vec![0u64; 8];
    let mut own_end = own.as_mut_ptr() as usize;
    lists[0x28578 / 8] = &raw mut own_end as usize;
    batch(&lists, 2);
    assert_eq!((own_end, own[0], left()), (own.as_ptr() as usize + 64, 7, 103));

    // Eight threads: every place taken once, the rest left out.
    // SAFETY: the list's own places.
    unsafe { std::ptr::write_bytes(first as *mut u8, 0, PLACES * 32) };
    from(0);
    const EACH: usize = 6_000;
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                let mut o = object();
                (0..EACH).for_each(|_| add(&mut o));
            });
        }
    });
    assert_eq!((taken(), left()), (PLACES, 103 + (8 * EACH - PLACES) as u64));
    assert!((0..PLACES).all(|i| place(i) != 0));
    // SAFETY: as above.
    assert_eq!((unsafe { behind.read() }, noted, notes), (0x55AA, 0, [0; 4]));
}

const ENTRY_SIZE: usize = 0xCB0;
const MARKED: u32 = 0x1_FFFF;
static ENTRIES: AtomicUsize = AtomicUsize::new(0);
static MARKS: AtomicUsize = AtomicUsize::new(0);
/// Entries that were marked while they were made.
static EARLY: AtomicUsize = AtomicUsize::new(0);

fn mark(place: usize) -> u32 {
    // SAFETY: the test's marks, one a place.
    unsafe { AtomicU32::from_ptr((MARKS.load(Ordering::Relaxed) as *mut u32).add(place)) }.load(Ordering::Acquire)
}

/// In place of what makes the entry.
extern "system" fn constructed(entry: usize) {
    let place = (entry - ENTRIES.load(Ordering::Relaxed)) / ENTRY_SIZE;
    if mark(place) & MARKED == MARKED {
        EARLY.fetch_add(1, Ordering::Relaxed);
    }
    (0..200).for_each(|_| std::hint::spin_loop());
}

/// A clearing on another thread meets no entry without its address, and each entry is marked in the end.
#[test]
fn an_entry_is_marked_once_it_is_made() {
    let e = table().entry;
    const PLACES: usize = 4_000;
    const START: usize = 0xE5_0F40;
    let real = titles(START, 0xE5_1050);
    let entries = vec![0u64; PLACES * ENTRY_SIZE / 8].leak().as_mut_ptr() as usize;
    // The free places as the title chains them: each names the next.
    let marks = (1..=PLACES as u32).map(|i| if i == PLACES as u32 { 0x1_FFFE } else { i }).collect::<Vec<_>>().leak().as_mut_ptr() as usize;
    ENTRIES.store(entries, Ordering::Relaxed);
    MARKS.store(marks, Ordering::Relaxed);
    // Entries, their size, how many, no memory to ask for, the first free place, the marks, the mark.
    let pool = [entries as u64, ENTRY_SIZE as u64, 0, 0, 0, marks as u64, MARKED.into()].to_vec().leak().as_mut_ptr() as usize;
    // SAFETY: a word of the image.
    unsafe { (room(e.pool, 8) as *mut usize).write(pool) };
    if let Some(code) = &real {
        put(START, code);
        put(0xE5_1050, &jump(constructed as *const () as usize));
        for rva in [0xA15_A2C0, 0xA15_A2C8, 0xA15_A2D8, 0xA15_A2E8] {
            let beside = vec![0u64; 2 * PLACES].leak().as_mut_ptr() as usize;
            // SAFETY: as above.
            unsafe { (room(rva, 8) as *mut usize).write(beside) };
        }
    } else {
        eprintln!("LARP_TITLE_EXE names no executable: a function of the test's own");
        // push rsi, rdi; sub rsp, 28h; mov rdi, rcx; mov r9d, edx; mov rcx, pool; to the mark.
        let code = [&[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xCF, 0x41, 0x89, 0xD1, 0x48, 0xB9][..], &(pool as u64).to_le_bytes()].concat();
        put(START, &[&code[..], &far(&[0xE9], START + code.len(), e.mark.rva)].concat());
        // mov [rsp+20h], r9d; mov rcx, rdi; mov rax, constructed; call rax; mov [rdi+0C38h], rdi; mov eax, [rsp+20h]; on.
        let code = [
            &[0x44, 0x89, 0x4C, 0x24, 0x20, 0x48, 0x89, 0xF9, 0x48, 0xB8][..],
            &(constructed as *const () as u64).to_le_bytes(),
            &[0xFF, 0xD0, 0x48, 0x89, 0xBF, 0x38, 0x0C, 0, 0, 0x8B, 0x44, 0x24, 0x20],
        ]
        .concat();
        let at = e.mark.rva + 11;
        put(at, &[&code[..], &far(&[0xE9], at + code.len(), e.around[1].rva)].concat());
        // Behind mov edx, eax: lea rcx, [rdi+0A80h]; to the last step.
        padded(e.around[1].rva + 2, e.last.rva, &[0x48, 0x8D, 0x8F, 0x80, 0x0A, 0, 0]);
        [e.mark, e.last].iter().chain(&e.around).for_each(put_site);
    }
    put_site(&e.around[3]);
    let next = AtomicUsize::new(0);
    let make = || {
        if real.is_some() {
            let mut number = 0i32;
            // SAFETY: the title's function with its argument.
            unsafe { std::mem::transmute::<usize, extern "system" fn(*mut i32) -> usize>(*IMAGE + START)(&mut number) };
        } else {
            let place = next.fetch_add(1, Ordering::Relaxed);
            // SAFETY: the function above with its two.
            unsafe { std::mem::transmute::<usize, extern "system" fn(usize, u32) -> usize>(*IMAGE + START)(entries + place * ENTRY_SIZE, place as u32) };
        }
    };
    // SAFETY: a word of an entry of this test.
    let address = |place: usize| unsafe { AtomicU64::from_ptr((entries + place * ENTRY_SIZE + 0xC38) as *mut u64) }.load(Ordering::Acquire);
    (0..10).for_each(|_| make());
    assert_eq!(EARLY.swap(0, Ordering::Relaxed), 10, "the title's own marks first");

    // SAFETY: the code above, compared first; nothing runs it now.
    unsafe { entry(*IMAGE, &e) }.expect("placed");
    let done = AtomicBool::new(false);
    let met = std::thread::scope(|s| {
        let clearing = s.spawn(|| {
            let mut met = 0;
            while !done.load(Ordering::Acquire) {
                met += (0..PLACES).filter(|&i| mark(i) & MARKED == MARKED && address(i) == 0).count();
            }
            met
        });
        let makers: Vec<_> = (0..4).map(|_| s.spawn(|| (0..(PLACES - 10) / 4 - 1).for_each(|_| make()))).collect();
        makers.into_iter().for_each(|m| m.join().unwrap());
        done.store(true, Ordering::Release);
        clearing.join().unwrap()
    });
    let made = 10 + 4 * ((PLACES - 10) / 4 - 1);
    assert_eq!((met, EARLY.load(Ordering::Relaxed)), (0, 0));
    assert_eq!((0..PLACES).filter(|&i| mark(i) & MARKED == MARKED).count(), made);
    // SAFETY: the entries' own words.
    assert!((0..made).all(|i| address(i) != 0 && unsafe { ((entries + i * ENTRY_SIZE + 0xA80) as *const u64).read() } == i as u64));
}

/// What is said of a wait.
#[test]
fn a_long_wait_is_told() {
    for from in [0u32, 5_000] {
        let until = from + SaveWait::OURS;
        let at = |n: u32| wait(false, from + n, until);
        assert_eq!((at(0), at(100), wait(true, from + 300, until)), (None, None, None));
        assert_eq!((at(101), at(400), at(401)), (Some(Wait::Longer), Some(Wait::Longer), Some(Wait::GivenUp)));
    }
}

/// The four waits are all longer or none is, and the question is passed on with its answer.
#[test]
fn a_save_waits_longer() {
    static ANSWER: AtomicU32 = AtomicU32::new(0);
    static ASKED: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    extern "system" fn asks(handle: usize) -> u8 {
        ASKED.lock().unwrap().push(handle);
        ANSWER.load(Ordering::Relaxed) as u8
    }
    let s = table().save_wait;
    const START: usize = 0x259_67D0;
    let real = titles(START, 0x259_6806);
    if let Some(code) = &real {
        put(START, code);
        put(0x6B_9940, &[0xC3]);
    } else {
        eprintln!("LARP_TITLE_EXE names no executable: a function of the test's own");
        // push rsi; sub rsp, 20h; the question; add rsp, 20h; pop rsi; ret.
        padded(START, s.ready.rva, &[0x56, 0x48, 0x83, 0xEC, 0x20]);
        put_site(&s.ready);
        put(s.ready.rva + 5, &[0x48, 0x83, 0xC4, 0x20, 0x5E, 0xC3]);
    }
    put(s.asks, &jump(asks as *const () as usize));
    let frame = room(s.frame, 4) as *mut u32;
    for rva in s.frames {
        put(rva, &SaveWait::TITLES);
    }
    put(s.frames[2], &SaveWait::frames(99));
    let now = || s.frames.map(|rva| bytes(rva, 8));
    let was = now();
    // SAFETY: the code above, compared first; nothing runs it now.
    unsafe {
        assert!(save_wait(*IMAGE, &s).is_err());
        assert_eq!((now(), bytes(s.ready.rva, 5)), (was, s.ready.bytes.to_vec()));
        put(s.frames[2], &SaveWait::TITLES);
        save_wait(*IMAGE, &s).expect("placed");
    }
    assert_eq!(now(), [[0xC7, 0x44, 0x24, 0x20, 0x90, 0x01, 0, 0]; 4].map(|b| b.to_vec()));
    let handle = [1u32, 1_400];
    for (at, answer, over) in [(1_000, 0, 0), (1_101, 0, 0), (1_400, 0, 0), (1_401, 0, 1), (1_401, 1, 0)] {
        ANSWER.store(answer, Ordering::Relaxed);
        // SAFETY: a word of the image, and the function above with its argument.
        let said = unsafe {
            frame.write(at);
            std::mem::transmute::<usize, extern "system" fn(*const u32) -> u8>(*IMAGE + START)(handle.as_ptr())
        };
        // The title's own answers whether the wait is given up, the test's passes the answer on.
        assert_eq!(said, if real.is_some() { over } else { answer as u8 }, "{at}");
    }
    assert_eq!(*ASKED.lock().unwrap(), [handle.as_ptr() as usize; 5]);
}

/// An entry that no table knows gets the title's "no type" and no size, one that a table knows its own;
/// a pack's own registration gets the title's null.
#[test]
fn an_entry_without_a_type_is_passed_over() {
    static RECORD: AtomicUsize = AtomicUsize::new(0);
    static OWN_ASKED: Mutex<Vec<(u32, usize)>> = Mutex::new(Vec::new());
    extern "system" fn none(_: usize, _: u32) -> usize {
        0
    }
    extern "system" fn last(tables: usize, entry: u32) -> usize {
        assert_eq!((tables, entry), (0x5000, 12));
        RECORD.load(Ordering::Relaxed)
    }
    /// Asks for the type as the title's does, at the same call, but reads nothing.
    extern "system" fn registers(handle: *mut u32, entry: u32) -> u64 {
        // SAFETY: the hook at the call, with its arguments; the test's own word.
        unsafe {
            OWN_ASKED.lock().unwrap().push((entry, last_table(0x5000 as *const u64, entry) as usize));
            handle.write(3);
        }
        77
    }
    let t = table().entry_type;
    const TYPE: usize = 0x56_ED70;
    const SIZE: usize = 0x28C_DE50;
    let own_start = t.own.rva - 4;
    let real = titles(TYPE, 0x56_EDB8).zip(titles(SIZE, 0x28C_DED1));
    if let Some((of_type, of_size)) = &real {
        put(TYPE, of_type);
        put(SIZE, of_size);
        // The first two tables, which have nothing, and the entry's number by its name.
        extern "system" fn number(_: usize, _: usize) -> u64 {
            12
        }
        put(0x4E3_FA90, &jump(none as *const () as usize));
        put(0x556_8AE0, &jump(none as *const () as usize));
        put(0x530_5880, &jump(number as *const () as usize));
    } else {
        eprintln!("LARP_TITLE_EXE names no executable: functions of the test's own");
        // sub rsp, 28h; the lookup; the read; add rsp, 28h; ret.
        padded(TYPE, t.asks_type.rva, &[0x48, 0x83, 0xEC, 0x28]);
        put_site(&t.asks_type);
        put(t.around[0].rva + 6, &[0x48, 0x83, 0xC4, 0x28, 0xC3]);
        // sub rsp, 28h; add rcx, 28h; mov edx, 12; ... mov eax, [rax+4]; shl rax, 4; add rsp, 28h; ret.
        padded(SIZE, t.asks_size.rva, &[0x48, 0x83, 0xEC, 0x28, 0x48, 0x83, 0xC1, 0x28, 0xBA, 12, 0, 0, 0]);
        put_site(&t.asks_size);
        let ends = [0x48, 0x83, 0xC4, 0x28, 0xC3];
        padded(t.around[1].rva + 8, t.around[1].rva + 15, &ends);
        put(t.around[1].rva + 15, &[&[0x8B, 0x40, 0x04, 0x48, 0xC1, 0xE0, 0x04][..], &ends].concat());
    }
    t.around.iter().for_each(put_site);
    put(t.lookup, &jump(last as *const () as usize));
    put(t.register, &jump(registers as *const () as usize));
    put(own_start, &[0x48, 0x83, 0xEC, 0x28]);
    put_site(&t.own);
    put(t.own.rva + 5, &[0x48, 0x83, 0xC4, 0x28, 0xC3]);
    // The calls name the functions the table says.
    for (site, to) in [(t.asks_type, t.lookup), (t.asks_size, t.lookup), (t.own, t.register)] {
        assert_eq!(site.bytes, far(&[0xE8], site.rva, to));
    }

    // Other code behind one of the calls: nothing is changed.
    put(t.around[1].rva, &[0x81]);
    // SAFETY: the code above; nothing runs it now.
    unsafe {
        assert!(entry_type(*IMAGE, &t).is_err());
        assert_eq!(bytes(t.own.rva, 5), t.own.bytes);
        put_site(&t.around[1]);
        entry_type(*IMAGE, &t).expect("placed");
    }

    // SAFETY: the functions above, with what they take.
    let kind = || unsafe { std::mem::transmute::<usize, extern "system" fn(usize, u32) -> u32>(*IMAGE + TYPE)(0x5000, 12) };
    let size = || unsafe { std::mem::transmute::<usize, extern "system" fn(usize, usize) -> u64>(*IMAGE + SIZE)(0x5000 - 40, 0) };
    let own = || {
        let mut handle = 0;
        // SAFETY: as above.
        let answer = unsafe { std::mem::transmute::<usize, extern "system" fn(*mut u32, u32) -> u64>(*IMAGE + own_start)(&mut handle, 12) };
        (answer, handle)
    };
    let mut record = [0u8; 16];
    record[4..8].copy_from_slice(&0x30u32.to_le_bytes());
    record[EntryType::TYPE_AT] = 0x2A;
    record[EntryType::SIZED_AT] = 1;
    RECORD.store(record.as_ptr() as usize, Ordering::Relaxed);
    assert_eq!((kind(), size(), own()), (0x2A, 0x300, (77, 3)));
    RECORD.store(0, Ordering::Relaxed);
    assert_eq!((kind(), size(), own()), (u32::from(EntryType::NO_TYPE), 0, (77, 3)));
    // And "no type" again once the pack is registered.
    assert_eq!(kind(), u32::from(EntryType::NO_TYPE));
    assert_eq!(*OWN_ASKED.lock().unwrap(), [(12, record.as_ptr() as usize), (12, 0)]);
}
