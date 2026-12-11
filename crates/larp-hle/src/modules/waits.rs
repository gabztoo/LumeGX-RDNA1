//! The title's `Sleep`, passed to the host with the call's place in the
//! title noted for the frame's waits (`larp_gpu::framewaits`): its
//! polls sleep where its render thread ends a frame and where one of its
//! pools has run out, and only the place tells those apart.
#![allow(non_snake_case)]

use crate::{HleModule, hle_export, runtime};

/// `Sleep(ms)`: the return address is the place, and it is on the stack
/// only here, before any frame of ours.
#[unsafe(naked)]
extern "system" fn Sleep(_ms: u32) {
    core::arch::naked_asm!("mov rdx, [rsp]", "jmp {from}", from = sym sleep_from)
}

/// `Sleep(ms)` called from `caller`.
extern "system" fn sleep_from(ms: u32, caller: usize) {
    // An offset past the image's end is a caller above the title, and
    // reads as one.
    let place = runtime::main_image().and_then(|base| caller.checked_sub(base)).unwrap_or(0);
    // SAFETY: plain wait.
    larp_gpu::framewaits::title_sleep(place, ms, || unsafe { windows_sys::Win32::System::Threading::Sleep(ms) });
}

// ---- LARP_WAIT_COUNTS: the title's waits on one object, counted ----

/// `LARP_WAIT_COUNTS=1`: the title's `WaitForSingleObject(Ex)` pass through
/// ours, which counts them by the call's place in the title (how many, with
/// what timeout, how they returned, how long they took) and says so in the
/// log every ten seconds: whether the title polls (many quick waits, which
/// cost the processor) or blocks. Without it they are not ours at all.
fn counting() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_WAIT_COUNTS").is_ok_and(|v| v.trim() == "1"))
}

#[unsafe(naked)]
extern "system" fn WaitForSingleObject(_handle: usize, _ms: u32) -> u32 {
    core::arch::naked_asm!("mov r8, [rsp]", "jmp {from}", from = sym wait_from)
}

extern "system" fn wait_from(handle: usize, ms: u32, caller: usize) -> u32 {
    // SAFETY: the title's wait, as it asked.
    counted(caller, ms, || unsafe { windows_sys::Win32::System::Threading::WaitForSingleObject(handle as _, ms) })
}

#[unsafe(naked)]
extern "system" fn WaitForSingleObjectEx(_handle: usize, _ms: u32, _alertable: i32) -> u32 {
    core::arch::naked_asm!("mov r9, [rsp]", "jmp {from}", from = sym wait_ex_from)
}

extern "system" fn wait_ex_from(handle: usize, ms: u32, alertable: i32, caller: usize) -> u32 {
    // SAFETY: the title's wait, as it asked.
    counted(caller, ms, || unsafe {
        windows_sys::Win32::System::Threading::WaitForSingleObjectEx(handle as _, ms, alertable)
    })
}

/// A place's waits: calls; nanoseconds in them; by timeout 0, finite, none;
/// signaled, timed out, other; returned within 20 us.
#[derive(Default, Clone, Copy)]
struct Waits {
    calls: u64,
    nanos: u64,
    zero: u64,
    finite: u64,
    infinite: u64,
    signaled: u64,
    timed_out: u64,
    other: u64,
    quick: u64,
}

impl Waits {
    fn add(&mut self, o: &Waits) {
        self.calls += o.calls;
        self.nanos += o.nanos;
        self.zero += o.zero;
        self.finite += o.finite;
        self.infinite += o.infinite;
        self.signaled += o.signaled;
        self.timed_out += o.timed_out;
        self.other += o.other;
        self.quick += o.quick;
    }
}

type ByPlace = std::collections::HashMap<usize, Waits>;

static ALL: std::sync::Mutex<Option<(ByPlace, Option<std::time::Instant>)>> = std::sync::Mutex::new(None);

thread_local! {
    static MINE: std::cell::RefCell<(ByPlace, Option<std::time::Instant>)> = std::cell::RefCell::new((ByPlace::new(), None));
}

fn counted(caller: usize, ms: u32, wait: impl FnOnce() -> u32) -> u32 {
    if !counting() {
        return wait();
    }
    // A place past the image's end is one above the title: marked by the top bit.
    let place = runtime::main_image()
        .and_then(|base| caller.checked_sub(base))
        .filter(|&off| off < 0x2000_0000)
        .unwrap_or(caller | 1 << 63);
    let began = std::time::Instant::now();
    let r = wait();
    let took = began.elapsed();
    MINE.with_borrow_mut(|(mine, merged)| {
        let w = mine.entry(place).or_default();
        w.calls += 1;
        w.nanos += took.as_nanos() as u64;
        match ms {
            0 => w.zero += 1,
            u32::MAX => w.infinite += 1,
            _ => w.finite += 1,
        }
        match r {
            0 => w.signaled += 1,
            0x102 => w.timed_out += 1,
            _ => w.other += 1,
        }
        if took.as_micros() < 20 {
            w.quick += 1;
        }
        // Into the process's counts at most once a second (a lock).
        let now = std::time::Instant::now();
        if merged.is_none_or(|m| now.duration_since(m).as_secs() >= 1) {
            *merged = Some(now);
            let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
            let (by, since) = all.get_or_insert_with(|| (ByPlace::new(), Some(now)));
            for (k, v) in mine.drain() {
                by.entry(k).or_default().add(&v);
            }
            let since = *since.get_or_insert(now);
            if now.duration_since(since).as_secs() >= 10 {
                let secs = now.duration_since(since).as_secs_f64();
                let mut rows: Vec<(usize, Waits)> = by.drain().collect();
                *all = Some((ByPlace::new(), Some(now)));
                drop(all);
                report(&mut rows, secs);
            }
        }
    });
    r
}

fn report(rows: &mut [(usize, Waits)], secs: f64) {
    let mut total = Waits::default();
    rows.iter().for_each(|(_, w)| total.add(w));
    rows.sort_by(|a, b| b.1.calls.cmp(&a.1.calls));
    let line = |w: &Waits| {
        let n = w.calls.max(1) as f64;
        format!(
            "{:.0} a second, {:.1} us each ({:.1} ms a second), timeout 0 {:.0}% finite {:.0}% none {:.0}%, signaled {:.0}% timed out {:.0}%, under 20 us {:.0}%",
            w.calls as f64 / secs,
            w.nanos as f64 / 1e3 / n,
            w.nanos as f64 / 1e6 / secs,
            100.0 * w.zero as f64 / n,
            100.0 * w.finite as f64 / n,
            100.0 * w.infinite as f64 / n,
            100.0 * w.signaled as f64 / n,
            100.0 * w.timed_out as f64 / n,
            100.0 * w.quick as f64 / n
        )
    };
    let places: Vec<String> = rows
        .iter()
        .take(12)
        .map(|(p, w)| {
            let at = if p >> 63 == 1 { format!("outside the image {:#x}", p & !(1 << 63)) } else { format!("title+{p:#x}") };
            format!("{at}: {}", line(w))
        })
        .collect();
    tracing::info!(
        "title waits on one object (LARP_WAIT_COUNTS), {secs:.0} s: all {}; by place: {}",
        line(&total),
        places.join(" | ")
    );
}

pub(crate) fn module() -> HleModule {
    let mut exports = vec![hle_export!(Sleep)];
    if counting() {
        exports.push(hle_export!(WaitForSingleObject));
        exports.push(hle_export!(WaitForSingleObjectEx));
    }
    HleModule { name: "waits", dlls: &["kernel32.dll", "kernelbase.dll", "api-ms-win-core-synch-*"], exports }
}
