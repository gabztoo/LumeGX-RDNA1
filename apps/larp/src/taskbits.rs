//! The two bit loops of the title's task graph, 32 bytes at a step in place of 16.
//!
//! A graph keeps for each of up to 4,352 tasks how many it still waits for, as seven rows of 544
//! bytes, a bit a task in each. As a task ends, one is taken off for every bit of its own row
//! (0x144E53AD0); as one is started, one is added (the loop in 0x144E53EF0). Both go over all 544
//! bytes with 16-byte vectors, for every job of the update, with the graph's lock held.
//!
//! Here the same steps are done with 32-byte vectors: each bit's result depends on no other bit, so
//! the bytes left are the same. The rows lie 16 bytes off a 32-byte line where the graph itself is
//! on one; then a step of 16 goes first and last, so that no store lies over two cache lines.
//!
//! The row of tasks blocked by others is made by two more functions (0x14003F470, 0x14003F890).
//! They are left as they are: they hardly run.
//!
//! `LARP_TASK_BITS=0`: the title's own code, not a byte of it changed. It takes no turns: the code is placed once,
//! before the title runs.

use larp_core::turns::Switch;

static WIDE: Switch = Switch::still("LARP_TASK_BITS", true);

/// All 544 bytes by `$step`, counted in register `$at`, for a graph at rcx (its rows lie 16 bytes off it). Only ymm0
/// to ymm5 are used, which a called function may change.
macro_rules! both_ends {
    ($step:ident, $at:literal) => {
        concat!(
            "xor ", $at, ", ", $at, "\n",
            "test cl, 16\n",
            "jnz 3f\n",
            $step!("xmm", $at),
            "mov ", $at, ", 16\n",
            ".p2align 4\n",
            "2:\n",
            $step!("ymm", $at),
            "add ", $at, ", 32\n",
            "cmp ", $at, ", 528\n",
            "jne 2b\n",
            $step!("xmm", $at),
            "jmp 4f\n",
            ".p2align 4\n",
            "3:\n",
            $step!("ymm", $at),
            "add ", $at, ", 32\n",
            "cmp ", $at, ", 544\n",
            "jne 3b\n",
            "4:\n",
            "vzeroupper\n",
        )
    };
}

/// One row of the numbers less what is borrowed from it: `v0` the task's bits, `v1` the borrow, `v2` what is left so far.
macro_rules! less {
    ($v:literal, $at:literal, $row:literal) => {
        concat!(
            "vmovups ", $v, "3, [rcx+", $at, "+", $row, "]\n",
            "vxorps ", $v, "4, ", $v, "3, ", $v, "0\n",
            "vandps ", $v, "3, ", $v, "3, ", $v, "0\n",
            "vxorps ", $v, "5, ", $v, "4, ", $v, "1\n",
            "vandps ", $v, "1, ", $v, "4, ", $v, "1\n",
            "vmovups [rcx+", $at, "+", $row, "], ", $v, "5\n",
            "vorps ", $v, "1, ", $v, "1, ", $v, "3\n",
            "vorps ", $v, "2, ", $v, "5, ", $v, "2\n",
        )
    };
}

macro_rules! ended_step {
    ($v:literal, $at:literal) => {
        concat!(
            "vmovups ", $v, "0, [rax+", $at, "]\n",
            "vmovups ", $v, "1, [rcx+", $at, "+0x310]\n",
            "vxorps ", $v, "2, ", $v, "1, ", $v, "0\n",
            "vandps ", $v, "1, ", $v, "1, ", $v, "0\n",
            "vmovups [rcx+", $at, "+0x310], ", $v, "2\n",
            less!($v, $at, "0x530"),
            less!($v, $at, "0x750"),
            less!($v, $at, "0x970"),
            less!($v, $at, "0xb90"),
            less!($v, $at, "0xdb0"),
            "vxorps ", $v, "1, ", $v, "1, [rcx+", $at, "+0xfd0]\n",
            "vxorps ", $v, "0, ", $v, "1, ", $v, "0\n",
            "vmovups [rcx+", $at, "+0xfd0], ", $v, "0\n",
            "vorps ", $v, "0, ", $v, "0, ", $v, "2\n",
            "vmovups [rcx+", $at, "+0x11f0], ", $v, "0\n",
        )
    };
}

/// One row of the numbers and what is carried into it: `v0` the carry, `v1` what is there so far.
macro_rules! more {
    ($v:literal, $at:literal, $row:literal) => {
        concat!(
            "vmovups ", $v, "2, [rcx+", $at, "+", $row, "]\n",
            "vxorps ", $v, "3, ", $v, "2, ", $v, "0\n",
            "vandps ", $v, "0, ", $v, "2, ", $v, "0\n",
            "vmovups [rcx+", $at, "+", $row, "], ", $v, "3\n",
            "vorps ", $v, "1, ", $v, "3, ", $v, "1\n",
        )
    };
}

macro_rules! started_step {
    ($v:literal, $at:literal) => {
        concat!(
            "vmovups ", $v, "0, [r10+", $at, "]\n",
            "vmovups ", $v, "2, [rcx+", $at, "+0x310]\n",
            "vxorps ", $v, "1, ", $v, "2, ", $v, "0\n",
            "vandps ", $v, "0, ", $v, "2, ", $v, "0\n",
            "vmovups [rcx+", $at, "+0x310], ", $v, "1\n",
            more!($v, $at, "0x530"),
            more!($v, $at, "0x750"),
            more!($v, $at, "0x970"),
            more!($v, $at, "0xb90"),
            more!($v, $at, "0xdb0"),
            "vxorps ", $v, "0, ", $v, "0, [rcx+", $at, "+0xfd0]\n",
            "vorps ", $v, "1, ", $v, "0, ", $v, "1\n",
            "vmovups [rcx+", $at, "+0xfd0], ", $v, "0\n",
            "vmovups [rcx+", $at, "+0x11f0], ", $v, "1\n",
        )
    };
}

/// In place of `sub_144E53AD0(graph, task)`: one less to wait for, for each task the row of `task`
/// names; which still wait goes into the row behind the seven, and the byte that says it changed.
///
/// # Safety
/// `graph` is a graph of the title's, `task` one of its tasks; the processor has AVX.
#[unsafe(naked)]
unsafe extern "system" fn ended(graph: *mut u8, task: i16) -> u64 {
    core::arch::naked_asm!(
        "movsx rax, dx",
        "mov eax, eax",
        "imul rax, rax, 544",
        "add rax, [rcx+0x1aa0]",
        both_ends!(ended_step, "rdx"),
        "mov byte ptr [rcx+0x1850], 1",
        "ret",
    )
}

/// In place of the loop in `sub_144E53EF0`, called from its middle: one more to wait for, for each
/// task the row at r10 names, in the graph at rcx. Not a function to call from Rust: beside r10,
/// r11 and xmm0 to xmm3, which the loop changed too, it leaves every register as it was.
#[unsafe(naked)]
unsafe extern "system" fn started() {
    core::arch::naked_asm!(both_ends!(started_step, "r11"), "ret")
}

/// Puts both in place in the image at `base`, or neither. Call before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    if !WIDE.on() {
        tracing::info!("the task graph's bit loops: the title's own (LARP_TASK_BITS=0)");
        return;
    }
    if !std::arch::is_x86_feature_detected!("avx") {
        tracing::info!("the task graph's bit loops: the title's own: this processor has no AVX (LARP_TASK_BITS)");
        return;
    }
    let Some(t) = larp_game::hooks::hooks(blake3_hex).and_then(|h| h.task_bits) else {
        tracing::info!("the task graph's bit loops: the title's own: not known for this build (LARP_TASK_BITS)");
        return;
    };
    // SAFETY: the image is mapped at `base`, with these offsets inside it (the table is for this exact image).
    let read = |at: usize, len: usize| Some(unsafe { std::slice::from_raw_parts((base + at) as *const u8, len) }.to_vec());
    if !t.holds(read) {
        tracing::warn!("the task graph's bit loops: the title's own: other code at one of the places (LARP_TASK_BITS)");
        return;
    }
    // SAFETY: all compared above. The first is a whole function with this signature, which its one caller asks for no
    // answer. The second stands for the loop's first instructions, entered at their first alone but for the loop's own
    // branch back, which is passed by; what follows reads none of what the loop left in r11 and xmm0 to xmm3. No title
    // code runs yet.
    let placed = unsafe {
        larp_loader::call_past(base + t.starts, t.starts_code, started as *const () as usize, base + t.starts_after)
            .and_then(|()| larp_loader::replace(base + t.ends.rva, t.ends.entry, ended as *const () as usize))
    };
    match placed {
        Ok(()) => tracing::info!("the task graph's bit loops: 32 bytes at a step (LARP_TASK_BITS)"),
        Err(e) => tracing::warn!("the task graph's bit loops: not both placed: {e} (LARP_TASK_BITS)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROW: usize = 544;
    const TASKS: usize = 8;

    /// A graph's state (more than its bytes, 32 or 16 off a line of 32) and rows of its tasks.
    #[derive(Clone)]
    #[repr(C, align(32))]
    struct Graph([u8; 0x2000]);

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    /// The same counted a bit at a time: seven rows from
    /// 0x310, `add` or take off the row's bits, then the row that says which are not 0.
    fn by_bit(graph: &mut [u8], row: &[u8], add: bool) {
        for at in 0..ROW {
            for bit in 0..8 {
                let mut n = (0..7).fold(0u8, |n, k| n | (graph[0x310 + k * ROW + at] >> bit & 1) << k);
                if row[at] >> bit & 1 != 0 {
                    n = if add { n.wrapping_add(1) } else { n.wrapping_sub(1) } & 0x7F;
                }
                for k in 0..7 {
                    let b = &mut graph[0x310 + k * ROW + at];
                    *b = *b & !(1 << bit) | (n >> k & 1) << bit;
                }
                let b = &mut graph[0x11F0 + at];
                *b = *b & !(1 << bit) | u8::from(n != 0) << bit;
            }
        }
    }

    /// `loop_at` called as the title's code reaches it, and whether what it may not change stands.
    ///
    /// # Safety
    /// `loop_at` is [`started`] or the title's loop with a `ret` behind it; the rest as it wants them.
    unsafe fn run_started(loop_at: usize, graph: *mut u8, row: *const u8) -> bool {
        let (mut a, mut d, mut r8, mut r9, mut c) = (1u64, 2u64, 3u64, 4u64, graph as u64);
        // SAFETY: by the contract.
        unsafe {
            core::arch::asm!("call {f}", f = in(reg) loop_at, inout("rax") a, inout("rdx") d, inout("r8") r8, inout("r9") r9,
                inout("rcx") c, inout("r10") row => _, inout("r11") 0u64 => _,
                out("xmm0") _, out("xmm1") _, out("xmm2") _, out("xmm3") _, out("xmm4") _, out("xmm5") _);
        }
        (a, d, r8, r9, c) == (1, 2, 3, 4, graph as u64)
    }

    /// The bytes at `rva` of the executable `image`, through its section table.
    fn image_bytes(image: &[u8], rva: usize, len: usize) -> Option<Vec<u8>> {
        let word = |at: usize| u16::from_le_bytes([image[at], image[at + 1]]) as usize;
        let dword = |at: usize| u32::from_le_bytes(image[at..at + 4].try_into().unwrap()) as usize;
        let pe = dword(0x3C);
        (0..word(pe + 6)).map(|i| pe + 24 + word(pe + 20) + 40 * i).find_map(|s| {
            let (size, at, file) = (dword(s + 8), dword(s + 12), dword(s + 20));
            (at <= rva && rva + len <= at + size).then(|| image[file + rva - at..][..len].to_vec())
        })
    }

    /// The title's own code, out of the executable `LARP_TITLE_EXE` names, made runnable.
    fn title_code() -> Option<[usize; 2]> {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};
        let image = std::env::var("LARP_TITLE_EXE").ok().and_then(|p| std::fs::read(p).ok())?;
        let t = larp_game::hooks::hooks(larp_game::KNOWN_BUILDS[0].blake3)?.task_bits?;
        let bytes = |rva: usize, len: usize| image_bytes(&image, rva, len).expect("in the executable");
        assert!(t.holds(|at, len| image_bytes(&image, at, len)), "the table is of this executable");
        // SAFETY: new memory, written before it runs.
        unsafe {
            let page = VirtualAlloc(std::ptr::null(), 4096, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE).cast::<u8>();
            assert!(!page.is_null());
            let put = |at: usize, code: &[u8]| std::ptr::copy_nonoverlapping(code.as_ptr(), page.add(at), code.len());
            put(0, &bytes(t.ends.rva, 330));
            let mut code = bytes(t.starts, t.starts_after - t.starts);
            code.push(0xC3);
            put(1024, &code);
            Some([page as usize, page as usize + 1024])
        }
    }

    fn compare(rounds: usize, title: Option<[usize; 2]>) {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        for round in 0..rounds {
            // On a line of 32 bytes, and 16 off it.
            let off = 16 * (round & 1);
            let mut new = Box::new(Graph([0; 0x2000]));
            new.0.chunks_exact_mut(8).for_each(|c| c.copy_from_slice(&rng.next().to_le_bytes()));
            let mut rows = vec![0u128; TASKS * ROW / 16 + 1];
            // (Full, empty, few bits and many; rows lie 16 off a line too.)
            let thin = rng.next() % 4;
            let shift = round >> 1 & 1;
            for r in rows.iter_mut() {
                let mut word = || match thin {
                    0 => 0,
                    1 => u64::MAX,
                    2 => rng.next() & rng.next() & rng.next() & rng.next(),
                    _ => rng.next(),
                };
                *r = u128::from(word()) << 64 | u128::from(word());
            }
            let rows_at = unsafe { rows.as_ptr().add(shift) } as usize;
            new.0[off + 0x1AA0..][..8].copy_from_slice(&(rows_at as u64).to_le_bytes());
            let mut old = new.clone();
            for step in 0..4 {
                let task = (rng.next() % (TASKS as u64 - 1)) as usize;
                // SAFETY: a row of `rows`.
                let row = unsafe { std::slice::from_raw_parts((rows_at + task * ROW) as *const u8, ROW) };
                let add = rng.next() & 1 != 0;
                let (n, o) = (new.0[off..].as_mut_ptr(), old.0[off..].as_mut_ptr());
                // SAFETY: a graph and a row of its own, laid out as the title's.
                unsafe {
                    if add {
                        assert!(run_started(started as *const () as usize, n, row.as_ptr()), "registers");
                    } else {
                        assert_eq!(ended(n, task as i16), row.as_ptr() as u64);
                    }
                    match title {
                        Some([ends, starts]) if add => assert!(run_started(starts, o, row.as_ptr())),
                        Some([ends, _]) => {
                            let ends: unsafe extern "system" fn(*mut u8, i16) -> u64 = std::mem::transmute(ends);
                            ends(o, task as i16);
                        }
                        None => {
                            by_bit(&mut old.0[off..], row, add);
                            if !add {
                                old.0[off + 0x1850] = 1;
                            }
                        }
                    }
                }
                assert!(new.0 == old.0, "round {round} step {step} add {add} off {off}");
            }
        }
    }

    #[test]
    fn the_wide_loops_leave_the_bytes_a_count_bit_by_bit_leaves() {
        if std::arch::is_x86_feature_detected!("avx") {
            compare(400, None);
        }
    }

    /// Against the code itself (not compared where no executable is named).
    #[test]
    fn the_wide_loops_leave_the_bytes_the_titles_own_leave() {
        match title_code() {
            Some(title) => compare(100_000, Some(title)),
            None => eprintln!("LARP_TITLE_EXE names no executable: the title's loops are not compared"),
        }
    }

    #[test]
    #[ignore = "a bench: prints times"]
    fn what_a_step_costs() {
        let Some([ends, starts]) = title_code() else { return };
        for off in [0usize, 16] {
            let mut g = Box::new(Graph([0; 0x2000]));
            let rows = vec![u128::MAX; TASKS * ROW / 16];
            g.0[off + 0x1AA0..][..8].copy_from_slice(&(rows.as_ptr() as u64).to_le_bytes());
            let p = g.0[off..].as_mut_ptr();
            let time = |f: &dyn Fn()| {
                (0..5).map(|_| { let t = std::time::Instant::now(); (0..200_000).for_each(|_| f()); t.elapsed().as_nanos() as f64 / 200_000.0 }).fold(f64::MAX, f64::min)
            };
            // SAFETY: as in `compare`.
            unsafe {
                let old: unsafe extern "system" fn(*mut u8, i16) -> u64 = std::mem::transmute(ends);
                println!("off {off}: ended {:.1} ns, the title's {:.1}; started {:.1} ns, the title's {:.1}",
                    time(&|| { ended(p, 1); }), time(&|| { old(p, 1); }),
                    time(&|| { run_started(started as *const () as usize, p, rows.as_ptr().cast()); }),
                    time(&|| { run_started(starts, p, rows.as_ptr().cast()); }));
            }
        }
    }
}
