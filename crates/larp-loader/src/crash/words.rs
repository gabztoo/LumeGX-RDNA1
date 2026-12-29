//! What a crash record says of its kind of failure, for the short record ([`first`]) and the full one alike: nothing
//! here asks for memory, waits for a lock or reads a place that may not be there (Windows reads those for us,
//! [`crate::stacks::read_memory`]).
//!
//! Players send these records in. Of memory that nobody asked about go [`SIDE`] bytes at most from each side of a
//! place, as numbers, and none where they look like text ([`looks_like_text`]): a path has the player's name in it.

use super::*;
use crate::stacks::read_memory;
use std::fmt::Write;

/// The most shown of memory on one side of a place.
const SIDE: usize = 64;

/// Whether some of `bytes` could be read: 6 characters in a row of ASCII or UTF-8, or 4 of UTF-16. (Numbers that look
/// so by chance are left out with them.)
fn looks_like_text(bytes: &[u8]) -> bool {
    let plain = |b: u8| (b' '..=b'~').contains(&b);
    let (mut run, mut i) = (0, 0);
    while i < bytes.len() {
        let long = match bytes[i] {
            b if plain(b) => 1,
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            _ => 0,
        };
        let whole = long > 0 && bytes.get(i + 1..i + long).is_some_and(|rest| rest.iter().all(|b| b & 0xC0 == 0x80));
        run = if whole { run + 1 } else { 0 };
        if run == 6 {
            return true;
        }
        i += if whole { long } else { 1 };
    }
    // Latin to Arabic; Chinese and Japanese; Korean. A run is of one of them: the halves of most floats and hashes would
    // pass for letters of one or another. For the same reason 0x3400 to 0x4DFF are none (rare signs, and the upper
    // halves of floats).
    let script = |c: u16| match c {
        0x20..=0x7E | 0xA0..=0x6FF => 1,
        0x3040..=0x33FF | 0x4E00..=0x9FFF => 2,
        0xAC00..=0xD7A3 => 3,
        _ => 0,
    };
    let (mut run, mut last) = (0, 0);
    bytes.chunks_exact(2).any(|c| {
        let of = script(u16::from_le_bytes([c[0], c[1]]));
        run = if of == 0 { 0 } else if of == last { run + 1 } else { 1 };
        last = of;
        run == 4
    })
}

/// `bytes` as numbers of eight bytes, or that they are left out.
pub(super) fn shown(to: &mut impl Write, bytes: &[u8]) {
    let _ = if looks_like_text(bytes) {
        to.write_str(" left out, as it looks like text")
    } else {
        bytes.chunks_exact(8).try_for_each(|w| write!(to, " {:#x}", u64::from_le_bytes(w.try_into().unwrap_or_default())))
    };
}

/// The memory from `at` to `end`, [`SIDE`] bytes at most, as numbers of eight bytes.
fn numbers(to: &mut impl Write, at: usize, end: usize) {
    let mut bytes = [0u8; SIDE];
    let n = end.saturating_sub(at).min(SIDE) & !7;
    let bytes = &mut bytes[..n];
    if n == 0 {
        let _ = to.write_str(" none");
    } else if !read_memory(at, bytes) {
        let _ = to.write_str(" cannot be read");
    } else {
        shown(to, bytes);
    }
}

fn words<const N: usize>(at: usize) -> Option<[u64; N]> {
    let mut words = [0u64; N];
    // SAFETY: the bytes of plain integers.
    let to = unsafe { std::slice::from_raw_parts_mut(words.as_mut_ptr().cast::<u8>(), N * 8) };
    read_memory(at, to).then_some(words)
}

/// What Windows noted as it found its heap damaged, in words. The exception brings the place of the note: its version
/// and size, the kind, the heap, the damaged place, three numbers, the block before (`HEAP_FAILURE_INFORMATION`).
pub(super) fn damage(to: &mut impl Write, places: &[usize]) {
    let note = places.iter().find_map(|&at| {
        words::<8>(at).filter(|w| (1..0x100).contains(&(w[0] as u32)) && (0x40..0x4000).contains(&(w[0] >> 32)) && w[1] as u32 != 0)
    });
    let Some([_, kind, _, at, _, _, _, before]) = note else { return };
    let (kind, at, before) = (kind as u32, at as usize, before as usize);
    let what = match kind {
        3 => "a block's head is written over",
        4 => "several blocks' heads are written over",
        5 => "a large block's head is written over",
        6 => "a block was written past its end",
        7 => "a block was written before its start",
        8 => "a block was given back that is not in use",
        9 => "something was given back that is no block",
        11 => "a block was used after it was given back",
        12 => "a block was given back to another heap",
        13 | 14 => "the list of free blocks is written over",
        _ => "another kind",
    };
    let _ = write!(to, "  the damage: {what} (Windows' kind {kind}), found at {at:#x}");
    if before == 0 {
        let _ = to.write_char('\n');
        return;
    }
    // (A block's head is 16 bytes, and the next block follows.)
    match at.checked_sub(before).filter(|n| (16..=1 << 20).contains(n)) {
        Some(n) => _ = write!(to, "; the block before it at {before:#x}, {n:#x} bytes, begins:"),
        None => _ = write!(to, "; the block before it at {before:#x} begins:"),
    }
    let end = if at > before { at } else { usize::MAX };
    numbers(to, before.saturating_add(16), end);
    let _ = to.write_char('\n');
}

/// A division as the processor was asked for it.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Division {
    signed: bool,
    bits: u32,
    /// As its sign says, where it is a signed one.
    number: i128,
    /// Of 64 bits without a sign it does not fit `number`.
    unsigned: u128,
    by: i128,
    /// `by` came from memory, and was read again for the record: another thread may have changed it since.
    from_memory: bool,
}

impl Division {
    /// The result, if it has one that fits.
    fn result(&self) -> Option<i128> {
        if self.by == 0 {
            return None;
        }
        if self.signed {
            let half = 1i128 << (self.bits - 1);
            return self.number.checked_div(self.by).filter(|q| (-half..half).contains(q));
        }
        let q = self.unsigned / self.by as u128;
        (q >> self.bits == 0).then_some(q as i128)
    }
}

/// The `div` or `idiv` whose bytes are `code`, with what `context` and memory hold for it.
pub(super) fn division(context: &CONTEXT, code: &[u8]) -> Option<Division> {
    let mut rest = code.iter().copied();
    let mut op = rest.next()?;
    let narrow = op == 0x66;
    if narrow {
        op = rest.next()?;
    }
    let rex = if op & 0xF0 == 0x40 { std::mem::replace(&mut op, rest.next()?) } else { 0 };
    let modrm = rest.next()?;
    let signed = match (op, modrm >> 3 & 7) {
        (0xF6 | 0xF7, 6) => false,
        (0xF6 | 0xF7, 7) => true,
        _ => return None,
    };
    let bits: u32 = match (op, rex & 8 != 0, narrow) {
        (0xF6, ..) => 8,
        (_, true, _) => 64,
        (_, _, true) => 16,
        _ => 32,
    };
    let (mode, rm) = (modrm >> 6, modrm & 7);
    let by = if mode == 3 {
        if op == 0xF6 && rex == 0 && rm >= 4 {
            register(context, rm - 4) >> 8
        } else {
            register(context, rm | (rex & 1) << 3)
        }
    } else {
        let mut place = 0u64;
        let mut base = Some(rm | (rex & 1) << 3);
        if rm == 4 {
            let sib = rest.next()?;
            let index = sib >> 3 & 7 | (rex & 2) << 2;
            if index != 4 {
                place = register(context, index) << (sib >> 6);
            }
            base = Some(sib & 7 | (rex & 1) << 3);
            if mode == 0 && sib & 7 == 5 {
                base = None;
            }
        } else if mode == 0 && rm == 5 {
            // From the next instruction on.
            place = context.Rip.wrapping_add((code.len() - rest.len()) as u64 + 4);
            base = None;
        }
        let wide = mode == 2 || base.is_none();
        let mut far = [0u8; 4];
        for b in &mut far[..if wide { 4 } else { usize::from(mode == 1) }] {
            *b = rest.next()?;
        }
        let far = if wide { i64::from(i32::from_le_bytes(far)) } else { i64::from(far[0] as i8) };
        let place = place.wrapping_add(base.map_or(0, |n| register(context, n))).wrapping_add(far as u64);
        let mut bytes = [0u8; 8];
        if !read_memory(place as usize, &mut bytes[..bits as usize / 8]) {
            return None;
        }
        u64::from_le_bytes(bytes)
    };
    let of = |v: u64| u128::from(if bits == 64 { v } else { v & ((1 << bits) - 1) });
    let unsigned = if bits == 8 { u128::from(context.Rax & 0xFFFF) } else { of(context.Rdx) << bits | of(context.Rax) };
    let extend = |v: u128, bits: u32| (v << (128 - bits)) as i128 >> (128 - bits);
    let by = of(by);
    Some(Division {
        signed,
        bits,
        number: extend(unsigned, bits * 2),
        unsigned,
        by: if signed { extend(by, bits) } else { by as i128 },
        from_memory: mode != 3,
    })
}

/// A failed division in words: whether it could fail at all. The processor names it by the same number either way.
fn divided(to: &mut impl Write, context: &CONTEXT) {
    let mut code = [0u8; 15];
    let at = context.Rip as usize;
    // (The next page may not be there.)
    let n = if read_memory(at, &mut code) { code.len() } else { (0x1000 - (at & 0xFFF)).min(code.len()) };
    if n < code.len() && !read_memory(at, &mut code[..n]) {
        return;
    }
    if let Some(d) = division(context, &code[..n]) {
        division_said(to, &d);
    }
}

fn division_said(to: &mut impl Write, d: &Division) {
    let _ = if d.signed { write!(to, "  the division: {} by {}", d.number, d.by) } else { write!(to, "  the division: {} by {}", d.unsigned, d.by) };
    let _ = match d.result() {
        Some(q) if d.from_memory => writeln!(to, " is {q}, so it has a result now: the number in memory was changed since, or the processor failed"),
        Some(q) => writeln!(to, " is {q}: the processor failed a division that has a result; its clock or voltage may be set too far, or it is worn"),
        None if d.by == 0 => writeln!(to, ": nothing can be divided by it, so the numbers were wrong"),
        None => writeln!(to, ": the result does not fit {} bits, so the numbers were wrong", d.bits),
    };
}

/// What the kind of failure has to say.
///
/// # Safety
/// `info` is of an exception being dispatched.
pub(super) unsafe fn kind(to: &mut impl Write, info: *const EXCEPTION_POINTERS) {
    const INT_OVERFLOW: i32 = 0xC000_0095_u32 as i32;
    // SAFETY: the caller's.
    let (record, context) = unsafe { (&*(*info).ExceptionRecord, &*(*info).ContextRecord) };
    match record.ExceptionCode {
        HEAP_CORRUPTION => {
            let given = if record.NumberParameters >= 1 { record.ExceptionInformation[0] } else { 0 };
            damage(to, &[given, context.Rdi as usize, context.Rsi as usize]);
        }
        EXCEPTION_INT_DIVIDE_BY_ZERO | INT_OVERFLOW => divided(to, context),
        _ => {}
    }
    if let Some(file) = crate::nullread::file_at(record.ExceptionAddress as usize) {
        no_file(to, file);
    }
    larp_core::lastfile::said(to);
}

/// What a record's line about a file the game stops for want of starts with: the launcher tells the player by it.
const NO_FILE_LINE: &str = "  game file missing, damaged or not opened: ";

/// The title stopped itself for want of a file of its own: in words, and what to do.
fn no_file(to: &mut impl Write, file: &crate::nullread::NoFile) {
    let _ = writeln!(
        to,
        "{NO_FILE_LINE}{} ({})\n  the game stopped itself for want of it: compare the game's folder with a complete copy, or let the \
         program it came with check the files, and close programs that may be using them",
        file.file, file.what
    );
}

/// A page of our allocator's as its own record has it (mimalloc 3.7.3 as we build it, `mi_page_t`): blocks of one size
/// and the list of those that are free, each of which begins with the place of the next.
struct Page {
    record: usize,
    /// Whose it is (mimalloc's number for a thread, with two marks in it).
    owner: u64,
    start: usize,
    /// The first free block, and the first of those given back since.
    free: usize,
    back: usize,
    size: usize,
    used: u16,
    room: u16,
}

/// The records of 4,096 pieces of 64 KiB lie at the start of those; one of a page of many pieces is named by each's.
const PIECE: usize = 1 << 16;
const PIECES: usize = 1 << 12;
const RECORD: usize = 128;
/// Where a record names itself: nothing else does, so what has it is one.
const ITSELF: usize = 0x30;

impl Page {
    fn at(record: usize) -> Option<Page> {
        let [owner, start, free, back, size, used, itself, room] = if record.is_multiple_of(64) { words::<8>(record)? } else { return None };
        (itself == record as u64 && start != 0 && size != 0).then_some(Page {
            record,
            owner,
            start: start as usize,
            free: free as usize,
            back: back as usize,
            size: size as usize,
            used: used as u16,
            room: room as u16,
        })
    }

    /// The page `at` lies in.
    fn of(at: usize) -> Option<Page> {
        let record = (at & !(PIECE * PIECES - 1)) + at / PIECE % PIECES * RECORD;
        let [record] = words::<1>(record.checked_add(ITSELF)?)?;
        Page::at(record as usize).filter(|p| p.block(at).is_some())
    }

    /// The block `at` lies in.
    fn block(&self, at: usize) -> Option<usize> {
        let n = at.checked_sub(self.start)? / self.size;
        (n < usize::from(self.room)).then(|| self.start + n * self.size)
    }

    fn list(&self, to: &mut impl Write, first: usize) {
        let _ = match first {
            0 => to.write_str("none"),
            first if self.block(first) == Some(first) => write!(to, "{first:#x}"),
            first => write!(to, "{first:#x}, which is no block of it: the list was written over"),
        };
    }
}

/// Of the first four registers that lead to our allocator: the page's record, and the block with what lies before it and
/// at its start. Whose data that is can be told by the numbers.
pub(super) fn blocks(to: &mut impl Write, context: &CONTEXT) {
    let (mut pages, mut found) = ([0; 4], [0; 4]);
    let new = |seen: &mut [usize; 4], at: usize| {
        let free = seen.iter().position(|&s| s == 0 || s == at);
        free.is_some_and(|i| std::mem::replace(&mut seen[i], at) == 0)
    };
    for (n, register_name) in REGISTERS.iter().enumerate() {
        let at = register(context, n as u8) as usize;
        let record = Page::at(at);
        let is_record = record.is_some();
        let Some(page) = record.or_else(|| Page::of(at)) else { continue };
        if new(&mut pages, page.record) {
            let _ = write!(
                to,
                "  our allocator, by {register_name}: page {:#x} of {:#x}, blocks of {:#x} bytes from {:#x}, {} of {} in use; free: ",
                page.record, page.owner, page.size, page.start, page.used, page.room
            );
            page.list(to, page.free);
            let _ = to.write_str("; given back: ");
            page.list(to, page.back);
            let _ = to.write_char('\n');
        }
        if let Some(block) = page.block(at).filter(|_| !is_record)
            && new(&mut found, block)
        {
            let _ = write!(to, "  {register_name} is {:#x} into the block {block:#x}; before it:", at - block);
            numbers(to, block.saturating_sub(SIDE).max(page.start), block);
            let _ = to.write_str("; its start:");
            numbers(to, block, block.saturating_add(page.size));
            let _ = to.write_char('\n');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The record as mimalloc has it: this fails where another version lays it out in another way.
    #[test]
    fn our_allocators_page_and_block_are_found_by_an_address() {
        use std::alloc::{GlobalAlloc, Layout};
        let layout = Layout::from_size_align(768, 8).unwrap();
        // SAFETY: plain blocks, written inside and given back.
        let all: Vec<*mut [u64; 96]> = (0..64).map(|_| unsafe { mimalloc::MiMalloc.alloc(layout) }.cast()).collect();
        for (n, &at) in all.iter().enumerate() {
            unsafe { at.write([n as u64; 96]) };
        }
        for &at in &all {
            let page = Page::of(at as usize + 700).expect("a page");
            assert_eq!((page.size, page.block(at as usize + 700)), (768, Some(at as usize)));
            assert!(page.used >= 1 && page.used <= page.room);
        }
        // One with a neighbour before it in the page.
        let n = all.iter().position(|&at| all.contains(&at.wrapping_sub(1))).expect("neighbours");
        let before = all.iter().position(|&at| at == all[n].wrapping_sub(1)).unwrap();
        // SAFETY: a zeroed context is valid.
        let mut c: CONTEXT = unsafe { std::mem::zeroed() };
        (c.Rcx, c.R8) = (all[n] as u64 + 16, Page::of(all[n] as usize).unwrap().record as u64);
        let text = said(|to| blocks(to, &c));
        assert!(text.starts_with("  our allocator, by rcx: page 0x") && text.contains(", blocks of 0x300 bytes from 0x"), "{text}");
        assert!(!text.contains("written over") && text.lines().count() == 2, "{text}");
        let eight = |n: usize| format!(" {n:#x}").repeat(8);
        assert!(text.ends_with(&format!("  rcx is 0x10 into the block {:#x}; before it:{}; its start:{}\n", all[n] as usize, eight(before), eight(n))), "{text}");
        // A path in it is not shown.
        // SAFETY: inside the block.
        unsafe { all[n].cast::<[u8; 17]>().write(*br"C:\Users\somebody") };
        let text = said(|to| blocks(to, &c));
        assert!(text.ends_with("; its start: left out, as it looks like text\n"), "{text}");
        for at in all {
            // SAFETY: as given.
            unsafe { mimalloc::MiMalloc.dealloc(at.cast(), layout) };
        }
        // Other memory is none of it.
        let other = [0u64; 32];
        (c.Rcx, c.R8, c.Rsp) = (other.as_ptr() as u64, u64::MAX, 0x1000);
        assert_eq!(said(|to| blocks(to, &c)), "");
    }

    fn said(f: impl FnOnce(&mut String)) -> String {
        let mut text = String::new();
        f(&mut text);
        text
    }

    #[test]
    fn what_could_be_read_is_left_out() {
        let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        for text in [
            br"C:\Users\somebody".to_vec(),
            [&[0u8; 20][..], b"abcdef", &[0; 3]].concat(),
            "\u{418}\u{432}\u{430}\u{43d}\u{43e}\u{432}".as_bytes().to_vec(),
            utf16(r"D:\g"),
            utf16("\u{418}\u{432}\u{430}\u{43d}"),
            utf16("\u{738b}\u{5c0f}\u{660e}\u{674e}"),
            utf16("\u{3084}\u{307e}\u{7530}\u{592a}"),
            utf16("\u{ae40}\u{cca0}\u{c218}\u{c774}"),
            utf16("C:\\U\u{738b}"),
        ] {
            assert!(looks_like_text(&text), "{text:x?}");
        }
        let numbers = [0u64, 1, 0x0000_0387_c03e_bf00, 0x0000_7ff7_5051_b3e0, u64::MAX, 0x500, 0x9_a1da, 0x3f80_0000_3f80_0000];
        assert!(!looks_like_text(&numbers.map(u64::to_le_bytes).concat()));
        assert!(!looks_like_text(&[]) && !looks_like_text(b"abc"));
        let turned = [0.8137f32, -0.4698, 0.3420, 0.0, 0.5438, 0.8232, -0.1632, 0.0, -0.2049, 0.3188, 0.9254, 0.0, 1532.25, -871.5, 42.125, 1.0];
        assert!(!looks_like_text(&turned.map(f32::to_le_bytes).concat()));
    }

    /// What is no text is mostly shown: a filter that takes floats and hashes for it would leave a record empty.
    #[test]
    fn floats_and_hashes_are_mostly_shown() {
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let (mut hashes, mut floats) = (0, 0);
        for _ in 0..1000 {
            let hash: Vec<u8> = (0..8).flat_map(|_| next().to_le_bytes()).collect();
            hashes += u32::from(looks_like_text(&hash));
            let some: Vec<u8> = (0..16).flat_map(|_| ((next() >> 40) as f32 / 8_388_608.0 - 1.0).to_le_bytes()).collect();
            floats += u32::from(looks_like_text(&some));
        }
        assert!(hashes < 400 && floats < 400, "left out of 1000: {hashes} hashes, {floats} rows of floats");
    }

    #[test]
    fn a_damaged_heaps_note_is_told_in_words() {
        // The block before: its head, then what it holds, then the damaged place.
        let block = [7u64, 7, 0x10_0000_0010, 0, 0, 0x10001, 5, 6, 7, 8, 9, 10];
        let before = block.as_ptr() as u64;
        let mut note = [0x6d0_0000_0002u64, 6, 0x1000, before + 96, 0, 0, 0, before];
        let tell = |note: &[u64; 8]| said(|to| damage(to, &[0, note.as_ptr() as usize]));
        assert_eq!(
            tell(&note),
            format!(
                "  the damage: a block was written past its end (Windows' kind 6), found at {:#x}; the block before it at {before:#x}, 0x60 bytes, begins: \
                 0x1000000010 0x0 0x0 0x10001 0x5 0x6 0x7 0x8\n",
                before + 96
            )
        );
        (note[1], note[7]) = (9, 0);
        assert_eq!(tell(&note), format!("  the damage: something was given back that is no block (Windows' kind 9), found at {:#x}\n", before + 96));
        // A block that begins with a path.
        let path = *b"0123456789abcdefC:\\Users\\somebody\\0123456789abcdefghijklmnopqrs";
        (note[1], note[3], note[7]) = (6, path.as_ptr() as u64 + 63, path.as_ptr() as u64);
        let text = tell(&note);
        assert!(text.ends_with("begins: left out, as it looks like text\n"), "{text}");
        // No such note: nothing is said, and nothing is read that is not there.
        note[0] = 0;
        assert_eq!(tell(&note), "");
        assert_eq!(said(|to| damage(to, &[8, usize::MAX - 3])), "");
    }

    #[test]
    fn a_division_that_has_a_result_is_told_from_one_that_has_none() {
        // SAFETY: a zeroed context is valid.
        let mut c: CONTEXT = unsafe { std::mem::zeroed() };
        let tell = |c: &CONTEXT, code: &[u8]| division(c, code).map(|d| said(|to| division_said(to, &d)));
        // Two of a player's records: div r8, div r9.
        (c.Rax, c.R8, c.R9) = (0xE600, 0xA00, 0x35);
        let text = tell(&c, &[0x49, 0xF7, 0xF0]).unwrap();
        assert!(text.starts_with("  the division: 58880 by 2560 is 23: the processor failed"), "{text}");
        assert!(tell(&c, &[0x49, 0xF7, 0xF1]).unwrap().contains(" by 53 is 1110: "));
        // The upper half counts.
        c.Rdx = 0xA00;
        assert!(tell(&c, &[0x49, 0xF7, 0xF0]).unwrap().contains("does not fit 64 bits"));
        c.R8 = 0;
        assert!(tell(&c, &[0x49, 0xF7, 0xF0]).unwrap().contains(" by 0: nothing can be divided by it"));
        // idiv ecx: the least number by -1; and -7 by 2.
        (c.Rdx, c.Rax, c.Rcx) = (0xFFFF_FFFF, 0x8000_0000, 0xFFFF_FFFF);
        assert!(tell(&c, &[0xF7, 0xF9]).unwrap().starts_with("  the division: -2147483648 by -1: the result does not fit 32 bits"));
        (c.Rax, c.Rcx) = (-7i32 as u32 as u64, 2);
        assert!(tell(&c, &[0xF7, 0xF9]).unwrap().starts_with("  the division: -7 by 2 is -3: "));
        // div ah and div cx.
        (c.Rax, c.Rdx, c.Rcx) = (0x0203, 0, 5);
        assert!(tell(&c, &[0xF6, 0xF4]).unwrap().starts_with("  the division: 515 by 2: the result does not fit 8 bits"));
        assert!(tell(&c, &[0x66, 0xF7, 0xF1]).unwrap().starts_with("  the division: 515 by 5 is 103: "));
        // From memory: div qword [rbx + 8], div dword [rsp + rcx * 4], div dword [rip + 2], div byte [r13 + 0].
        let held = [1u64, 0x7_0000_0006, 3];
        (c.Rbx, c.R13, c.Rsp, c.Rcx) = (held.as_ptr() as u64, held.as_ptr() as u64 + 8, held.as_ptr() as u64, 3);
        assert_eq!(division(&c, &[0x48, 0xF7, 0x73, 8]).unwrap().by, 0x7_0000_0006);
        assert_eq!(division(&c, &[0xF7, 0x34, 0x8C]).unwrap().by, 7);
        // There the processor is not blamed alone.
        let text = tell(&c, &[0xF7, 0x34, 0x8C]).unwrap();
        assert!(text.ends_with(", so it has a result now: the number in memory was changed since, or the processor failed\n"), "{text}");
        assert_eq!(division(&c, &[0x41, 0xF6, 0x75, 0]).unwrap().by, 6);
        c.Rip = held.as_ptr() as u64 + 8;
        assert_eq!(division(&c, &[0xF7, 0x35, 2, 0, 0, 0]).unwrap().by, 3);
        // No division, one cut short, and one from where nothing is.
        assert_eq!(division(&c, &[0x48, 0x8B, 0xC1]), None);
        assert_eq!(division(&c, &[0x48, 0xF7]), None);
        c.Rbx = 0;
        assert_eq!(division(&c, &[0x48, 0xF7, 0x73, 8]), None);
    }
}

#[cfg(test)]
mod file_tests {
    use super::*;

    #[test]
    fn a_stop_for_want_of_a_file_is_told_in_words() {
        let mut said = String::new();
        no_file(&mut said, &crate::nullread::NoFile { at: 0, file: "*.rpf", what: "one of those the game opens at its start" });
        let lines: Vec<&str> = said.lines().collect();
        assert_eq!(lines[0], "  game file missing, damaged or not opened: *.rpf (one of those the game opens at its start)");
        assert!(lines.len() == 2 && lines[1].contains("complete copy") && lines[1].contains("close programs"), "{said}");
        // With both archives' names it fits the record's part on the thread and the kind.
        assert!(said.len() + 2 * 220 + 200 < 1024, "{}", said.len());
    }
}
