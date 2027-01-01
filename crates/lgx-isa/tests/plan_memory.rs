//! The T# mip plan keeps no state an instruction: a long program with one such read must not take memory by the million.
//! (It kept 106 registers' states at every instruction, some 2.5 KB each: hundreds of MB and seconds on the title's
//! longest programs.) No pipeline cache, card or tool needed.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use larp_shader::native::{ComputeIo, HwStage, NativeProgram, StageIo};
use lgx_isa::{Frame, translate};

/// The system's, counting what is held and the most that was.
struct Counting;

static HELD: AtomicUsize = AtomicUsize::new(0);
static MOST: AtomicUsize = AtomicUsize::new(0);

// SAFETY: the system's allocator does the work.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        MOST.fetch_max(HELD.fetch_add(l.size(), Ordering::Relaxed) + l.size(), Ordering::Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        HELD.fetch_sub(l.size(), Ordering::Relaxed);
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

#[test]
fn a_mip_read_in_a_long_program() {
    const LONG: usize = 30_000;
    let mut words: Vec<u32> = vec![0xF40C_0200, 0xFA00_0000]; // s_load_dwordx8 s[8:15], s[0:1], 0
    words.extend(std::iter::repeat_n(0xBE94_0315, LONG)); // s_mov_b32 s20, s21
    words.extend([0x9394_FF0B, 12 | 4 << 16]); // s_bfe_u32 s20, s11, base level
    words.push(0xBF81_0000); // s_endpgm
    let code: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let program = NativeProgram {
        stage: HwStage::Cs,
        wave64: true,
        vgprs: 4,
        layout: Vec::new(),
        used: Vec::new(),
        io: StageIo::Cs(ComputeIo { rsrc2: 2 << 1, threads: [64, 1, 1] }),
        code,
    };
    let mut frame = Frame::carrier_compute(15);
    frame.sys.workgroup_id = [Some(117), Some(115), Some(115)];
    let before = HELD.load(Ordering::Relaxed);
    MOST.store(before, Ordering::Relaxed);
    let t = translate(&program, &frame).expect("translated");
    let most = MOST.load(Ordering::Relaxed) - before;
    assert_eq!(t.uses.mip_reads, 1);
    assert!(most < 1200 * LONG, "{} bytes an instruction at the most", most / LONG);
}
