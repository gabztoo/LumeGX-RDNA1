//! The title's `clzero` loops run natively on a host without `clzero`.
//!
//! `clzero` is the console processor's (`crate::console_insn`); an Intel host
//! raises an illegal-instruction exception at it, and the vectored handler
//! does a whole zeroing loop in one exception. That is still an exception a
//! loop: the kernel's dispatch, the handler's decode, and a question to
//! Windows about the region wherever the thread remembers none (a
//! `VirtualQuery` walks the region's pages: a profile of a street on an
//! i3-10105 had 2.5% of the process's samples inside it). The title zeroes
//! with these loops all through a frame.
//!
//! So before the title runs, each loop of the form the handler knows,
//!
//! ```text
//! top: clzero              0F 01 FC
//!      add rax, 0x40       48 83 C0 40
//!      cmp rax, <limit>    48|4C 39 /r
//!      jb  top             72 F4
//! ```
//!
//! is replaced by a call to a stub of ours near the image that runs the same
//! loop with two 32-byte stores a line, and leaves what the loop leaves: RAX,
//! the flags of its last `cmp`, every other register (YMM0 and the scratch
//! register are saved on the title's stack: 56 bytes with the return address).
//! A branch into the loop's `add` or `cmp` would land in the middle of the
//! call; none of the title's loops has one (they are entered at the top and
//! by their own `jb`). `clzero` zeroes its line with no read of it and so do
//! plain stores of whole lines; a line that may not be written faults in the
//! stub as it would at the console's `clzero`.
//!
//! Other `clzero` sites (a lone one, a loop of another shape) stay with the
//! handler. `LARP_CLZERO_NATIVE=0` leaves every site to it.

/// The loop's bytes but the `cmp`'s REX prefix and ModRM (at 7 and 9).
const LOOP: [u8; 12] = [0x0F, 0x01, 0xFC, 0x48, 0x83, 0xC0, 0x40, 0, 0x39, 0, 0x72, 0xF4];

/// The limit register's number if the 12 bytes at `code` are the loop.
fn limit_of(code: &[u8]) -> Option<u8> {
    let code: &[u8; 12] = code.get(..12)?.try_into().ok()?;
    let same = |i: usize| code[i] == LOOP[i];
    if !((0..7).all(same) && same(8) && same(10) && same(11)) {
        return None;
    }
    // `cmp r/m64, r64` with RAX as r/m: REX.W (and REX.R for R8 to R15), ModRM 11 reg 000.
    let high = match code[7] {
        0x48 => 0,
        0x4C => 8,
        _ => return None,
    };
    if code[9] & 0xC7 != 0xC0 {
        return None;
    }
    let limit = high | (code[9] >> 3 & 7);
    // (RAX against itself never ends as a loop; RSP is the stub's own.)
    (limit != 0 && limit != 4).then_some(limit)
}

/// The stub for a loop whose limit is register `limit`: position-independent, ends in `ret`.
fn stub(limit: u8) -> Vec<u8> {
    // The scratch register: RDI, or RSI where RDI is the limit.
    let s: u8 = if limit == 7 { 6 } else { 7 };
    let mut c = vec![
        0x48, 0x83, 0xEC, 0x28, // sub rsp, 40
        0xC5, 0xFE, 0x7F, 0x04, 0x24, // vmovdqu [rsp], ymm0
        0x50 + s, // push scratch
        0xC5, 0xF8, 0x57, 0xC0, // vxorps xmm0, xmm0, xmm0 (all of ymm0)
    ];
    let top = c.len();
    c.extend([0x48, 0x89, 0xC0 | s]); // mov scratch, rax
    c.extend([0x48, 0x83, 0xE0 | s, 0xC0]); // and scratch, -64
    c.extend([0xC5, 0xFC, 0x11, s]); // vmovups [scratch], ymm0
    c.extend([0xC5, 0xFC, 0x11, 0x40 | s, 0x20]); // vmovups [scratch + 32], ymm0
    c.extend([0x48, 0x83, 0xC0, 0x40]); // add rax, 0x40
    c.extend([if limit >= 8 { 0x4C } else { 0x48 }, 0x39, 0xC0 | (limit & 7) << 3]); // cmp rax, limit
    let back = top as isize - (c.len() as isize + 2);
    c.extend([0x72, back as i8 as u8]); // jb top
    // (None of these changes the flags of the last cmp.)
    c.extend([0x58 + s]); // pop scratch
    c.extend([0xC5, 0xFE, 0x6F, 0x04, 0x24]); // vmovdqu ymm0, [rsp]
    c.extend([0x48, 0x8D, 0x64, 0x24, 0x28]); // lea rsp, [rsp + 40]
    c.push(0xC3); // ret
    c
}

/// Whether the host's processor has `clzero` (CPUID 8000_0008h, EBX bit 0).
#[cfg(target_arch = "x86_64")]
fn host_has_clzero() -> bool {
    use std::arch::x86_64::__cpuid;
    __cpuid(0x8000_0000).eax >= 0x8000_0008 && __cpuid(0x8000_0008).ebx & 1 != 0
}

/// The executable sections (address, length) of the image mapped at `base`.
///
/// # Safety
/// A PE image is mapped at `base` with its headers.
#[cfg(windows)]
unsafe fn code_sections(base: usize) -> Vec<(usize, usize)> {
    const EXECUTE: u32 = 0x2000_0000;
    // SAFETY: the mapped headers, by contract; unaligned reads of plain numbers.
    unsafe {
        let u16_at = |at: usize| (at as *const u16).read_unaligned();
        let u32_at = |at: usize| (at as *const u32).read_unaligned();
        if u16_at(base) != 0x5A4D {
            return Vec::new();
        }
        let pe = base + u32_at(base + 0x3C) as usize;
        if u32_at(pe) != 0x4550 {
            return Vec::new();
        }
        let sections = usize::from(u16_at(pe + 6));
        let table = pe + 24 + usize::from(u16_at(pe + 20));
        (0..sections)
            .map(|i| table + i * 40)
            .filter(|&s| u32_at(s + 36) & EXECUTE != 0)
            .map(|s| (base + u32_at(s + 12) as usize, u32_at(s + 8) as usize))
            .collect()
    }
}

/// Replaces the zeroing loops of the image at `base` by calls to native stubs, on a host
/// without `clzero`. Says what it did; a loop that cannot be replaced stays with the handler.
///
/// # Safety
/// The title's image is mapped at `base` and nothing of it runs yet.
#[cfg(all(windows, target_arch = "x86_64"))]
pub unsafe fn run_zero_loops_natively(base: usize) {
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READ, VirtualProtect};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    if host_has_clzero() {
        return;
    }
    if std::env::var("LARP_CLZERO_NATIVE").is_ok_and(|v| v.trim() == "0") {
        tracing::info!("clzero: LARP_CLZERO_NATIVE=0, every clzero of the title's is done by the exception handler");
        return;
    }
    if !std::arch::is_x86_feature_detected!("avx") {
        return;
    }
    // SAFETY: the mapped image, by contract.
    let sections = unsafe { code_sections(base) };
    let mut sites = Vec::new();
    for &(start, len) in &sections {
        // SAFETY: a section of the mapped image.
        let code = unsafe { std::slice::from_raw_parts(start as *const u8, len) };
        let mut at = 0;
        while let Some(found) = code[at..].windows(3).position(|w| w == [0x0F, 0x01, 0xFC]) {
            at += found;
            if let Some(limit) = limit_of(&code[at..]) {
                sites.push((start + at, limit));
            }
            at += 3;
        }
    }
    if sites.is_empty() {
        tracing::info!("clzero: the host has none and no zeroing loop of the title's was found; the exception handler does them");
        return;
    }
    // One stub a limit register, in a page of ours near the image.
    let Ok(page) = crate::tls::near(base, 0) else {
        tracing::warn!("clzero: no page near the image for the native loops; the exception handler does them");
        return;
    };
    let page = page as usize;
    let mut stubs: Vec<(u8, usize)> = Vec::new();
    let mut used = 0usize;
    for &(_, limit) in &sites {
        if stubs.iter().any(|s| s.0 == limit) {
            continue;
        }
        let code = stub(limit);
        if used + code.len() > 4096 {
            break;
        }
        // SAFETY: our fresh, writable page, with room for the stub.
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), (page + used) as *mut u8, code.len()) };
        stubs.push((limit, page + used));
        used += code.len().next_multiple_of(16);
    }
    // SAFETY: our page; executable before any call to it is written.
    unsafe {
        let mut was = 0u32;
        if VirtualProtect(page as *const _, 4096, PAGE_EXECUTE_READ, &mut was) == 0 {
            tracing::warn!("clzero: the native loops' page would not become executable; the exception handler does them");
            return;
        }
        FlushInstructionCache(GetCurrentProcess(), page as *const _, 4096);
    }
    let mut replaced = 0;
    for &(site, limit) in &sites {
        let Some(&(_, to)) = stubs.iter().find(|s| s.0 == limit) else { continue };
        let Ok(rel) = i32::try_from(to as i64 - (site + 5) as i64) else { continue };
        // SAFETY: the loop's 12 bytes, found just now in the mapped image.
        let old: [u8; 12] = unsafe { (site as *const [u8; 12]).read_unaligned() };
        let mut new = [0x90u8; 12];
        new[0] = 0xE8;
        new[1..5].copy_from_slice(&rel.to_le_bytes());
        // SAFETY: whole instructions of title code that nothing runs yet; the stub does their work.
        if unsafe { crate::detour::patch(site, &old, &new) }.is_ok() {
            replaced += 1;
        }
    }
    tracing::info!(
        "clzero: the host has none; {replaced} of the title's {} zeroing loops run natively (LARP_CLZERO_NATIVE=0: by the exception handler)",
        sites.len()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_loop_is_told_by_its_limit() {
        let with = |rex: u8, modrm: u8| [0x0F, 0x01, 0xFC, 0x48, 0x83, 0xC0, 0x40, rex, 0x39, modrm, 0x72, 0xF4];
        assert_eq!(limit_of(&with(0x4C, 0xD0)), Some(10)); // cmp rax, r10
        assert_eq!(limit_of(&with(0x4C, 0xC8)), Some(9));
        assert_eq!(limit_of(&with(0x4C, 0xC0)), Some(8));
        assert_eq!(limit_of(&with(0x48, 0xD0)), Some(2)); // cmp rax, rdx
        assert_eq!(limit_of(&with(0x48, 0xC0)), None); // rax
        assert_eq!(limit_of(&with(0x48, 0xE0)), None); // rsp
        assert_eq!(limit_of(&with(0x48, 0xD1)), None); // cmp rcx, rdx
        assert_eq!(limit_of(&[0x0F, 0x01, 0xFC, 0x4D, 0x39, 0xDA, 0x72, 0xF1, 0, 0, 0, 0]), None);
        assert_eq!(limit_of(&[0x0F, 0x01, 0xFC]), None);
    }

    #[test]
    fn the_stub_jumps_back_to_its_loop() {
        for limit in [1u8, 2, 3, 5, 6, 7, 8, 9, 10, 15] {
            let c = stub(limit);
            let jb = c.iter().rposition(|&b| b == 0x72).unwrap();
            let top = (jb as isize + 2 + isize::from(c[jb + 1] as i8)) as usize;
            // The loop's first instruction: mov scratch, rax.
            assert_eq!(&c[top..top + 2], &[0x48, 0x89]);
            assert_eq!(*c.last().unwrap(), 0xC3);
            assert!(c.len() <= 64);
        }
    }

    /// The stub run on real memory: the lines the loop zeroes, RAX and the registers after it.
    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn the_stub_zeroes_as_the_loop_does() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};
        if !std::arch::is_x86_feature_detected!("avx") {
            return;
        }
        for limit in [2u8, 7, 10] {
            // A caller that loads RAX and the limit, calls the stub and returns RAX:
            // fn(start, limit, stub) -> rax, with the limit moved into its register.
            let mut code: Vec<u8> = Vec::new();
            code.extend([0x57, 0x56, 0x41, 0x52]); // push rdi; push rsi; push r10
            code.extend([0x48, 0x89, 0xC8]); // mov rax, rcx
            match limit {
                2 => {}                                  // rdx already
                7 => code.extend([0x48, 0x89, 0xD7]),    // mov rdi, rdx
                _ => code.extend([0x49, 0x89, 0xD2]),    // mov r10, rdx
            }
            code.extend([0x41, 0xFF, 0xD0]); // call r8
            code.extend([0x41, 0x5A, 0x5E, 0x5F, 0xC3]); // pop r10; pop rsi; pop rdi; ret
            let s = stub(limit);
            // SAFETY: a fresh executable page of the test's own.
            let page = unsafe { VirtualAlloc(std::ptr::null(), 4096, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) } as *mut u8;
            assert!(!page.is_null());
            // SAFETY: room in the page for both.
            unsafe {
                std::ptr::copy_nonoverlapping(code.as_ptr(), page, code.len());
                std::ptr::copy_nonoverlapping(s.as_ptr(), page.add(256), s.len());
            }
            // SAFETY: the code written above, with the Windows calling convention.
            let run: extern "win64" fn(u64, u64, u64) -> u64 = unsafe { std::mem::transmute(page) };
            #[repr(align(64))]
            struct Lines([u8; 64 * 8]);
            let mut m = Lines([0xAA; 64 * 8]);
            let at = m.0.as_mut_ptr() as u64;
            // From 8 bytes into line 1 up to (not including) line 4's start + 1: lines 1 to 4.
            let rax = run(at + 64 + 8, at + 4 * 64 + 9, page as u64 + 256);
            assert_eq!(rax, at + 64 + 8 + 4 * 64);
            assert!(m.0[..64].iter().all(|&b| b == 0xAA));
            assert!(m.0[64..5 * 64].iter().all(|&b| b == 0));
            assert!(m.0[5 * 64..].iter().all(|&b| b == 0xAA));
            // A limit not above RAX: one line, as the loop's first pass.
            let mut m = Lines([0xAA; 64 * 8]);
            let at = m.0.as_mut_ptr() as u64;
            let rax = run(at + 128, at, page as u64 + 256);
            assert_eq!(rax, at + 192);
            assert!(m.0[..128].iter().all(|&b| b == 0xAA));
            assert!(m.0[128..192].iter().all(|&b| b == 0));
            assert!(m.0[192..].iter().all(|&b| b == 0xAA));
        }
    }
}
