//! Where the processor's time goes, sampled in the process:
//! `LARP_SAMPLE=<start s>,<seconds>[,<every ms>[,<waits>]]` starts a thread that, from
//! `start` seconds on and for `seconds`, takes the stack of every thread
//! that ran since its last look (its cycle count moved), every `every` ms
//! (2 unless set), and at the end prints to the log the functions of
//! `larp.exe` the samples were in: by the innermost one (inlined functions
//! included, from the PDB through DbgHelp), by source line, and including
//! callers; and the other modules the samples stopped in, by the first
//! `larp.exe` function under them. A profiler without administrator rights
//! (ETW sampling needs them): the threads are suspended for each look, so the
//! counts are where time goes, not how fast the game runs meanwhile.
//! With `<waits>`, every that many looks the threads that wait are taken too,
//! and listed apart by the functions they wait in.

use std::collections::{HashMap, HashSet};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::Debug::{
    IMAGEHLP_LINEW64, SYMBOL_INFOW, SYMOPT_DEFERRED_LOADS, SYMOPT_LOAD_LINES, SYMOPT_UNDNAME,
    SymAddrIncludeInlineTrace, SymFromAddrW, SymFromInlineContextW, SymGetLineFromInlineContextW,
    SymInitializeW, SymLoadModuleExW, SymQueryInlineTrace, SymSetOptions,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, OpenThread, THREAD_GET_CONTEXT,
    THREAD_QUERY_INFORMATION, THREAD_SUSPEND_RESUME,
};
use windows_sys::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};

/// Reads `LARP_SAMPLE` and, if set, starts the sampling thread.
pub fn sample_on_schedule() {
    let Ok(v) = std::env::var("LARP_SAMPLE") else {
        return;
    };
    let n: Vec<f64> = v.split(',').filter_map(|t| t.trim().parse().ok()).collect();
    let (start, seconds) = match n[..] {
        [s, d, ..] => (s.max(0.0), d.max(1.0)),
        [d] => (0.0, d.max(1.0)),
        _ => return,
    };
    let every = n.get(2).copied().unwrap_or(2.0).clamp(0.5, 100.0);
    let waits = n.get(3).map_or(0, |&w| w.max(0.0) as u64);
    eprintln!("larp: sampling the threads' stacks from {start} s on for {seconds} s, every {every} ms (LARP_SAMPLE)");
    let _ = std::thread::Builder::new().name("larp-sample".to_owned()).spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs_f64(start));
        sample(std::time::Duration::from_secs_f64(seconds), std::time::Duration::from_secs_f64(every / 1000.0), waits);
    });
}

/// A module of the process: its range and name.
struct Module {
    base: u64,
    end: u64,
    name: String,
    path: Vec<u16>,
}

fn modules() -> Vec<Module> {
    let mut out = Vec::new();
    // SAFETY: a snapshot of this process's modules, walked with a sized entry.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return out;
        }
        let mut entry: MODULEENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<MODULEENTRY32W>() as u32;
        let mut more = Module32FirstW(snapshot, &mut entry) != 0;
        while more {
            let len = entry.szModule.iter().position(|&c| c == 0).unwrap_or(entry.szModule.len());
            let plen = entry.szExePath.iter().position(|&c| c == 0).unwrap_or(entry.szExePath.len());
            let base = entry.modBaseAddr as u64;
            out.push(Module {
                base,
                end: base + u64::from(entry.modBaseSize),
                name: String::from_utf16_lossy(&entry.szModule[..len]),
                path: entry.szExePath[..plen].iter().copied().chain([0]).collect(),
            });
            more = Module32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    out.sort_by_key(|m| m.base);
    out
}

fn module_of(modules: &[Module], pc: u64) -> Option<&Module> {
    let i = modules.partition_point(|m| m.base <= pc);
    i.checked_sub(1).map(|i| &modules[i]).filter(|m| pc < m.end)
}

#[allow(dead_code)]
fn module_name(modules: &[Module], pc: u64) -> &str {
    let i = modules.partition_point(|m| m.base <= pc);
    match i.checked_sub(1).map(|i| &modules[i]) {
        Some(m) if pc < m.end => &m.name,
        _ => "?",
    }
}

/// The threads of this process (but `me`) the system has running now, and how
/// many of its threads are ready to run and wait for a processor, and those
/// that wait for something else; from the
/// system's process list (`SYSTEM_PROCESS_INFORMATION`, its threads'
/// `SYSTEM_THREAD_INFORMATION` after it, 0x100 and 0x50 bytes on x64).
fn running(buf: &mut Vec<u8>, pid: u32, me: u32) -> (Vec<u32>, u32, Vec<u32>) {
    const RUNNING: u32 = 2;
    const READY: u32 = 1;
    const WAITING: u32 = 5;
    loop {
        let mut need = 0u32;
        // SAFETY: the system writes at most `buf.len()` bytes.
        let status = unsafe {
            NtQuerySystemInformation(SystemProcessInformation, buf.as_mut_ptr().cast(), buf.len() as u32, &mut need)
        };
        if status == 0 {
            break;
        }
        // STATUS_INFO_LENGTH_MISMATCH: room for what it needs, and more.
        if status as u32 == 0xC000_0004 && buf.len() < 64 << 20 {
            buf.resize((need as usize).max(buf.len() * 2) + (256 << 10), 0);
            continue;
        }
        return (Vec::new(), 0, Vec::new());
    }
    let read32 = |at: usize| buf.get(at..at + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()));
    let read64 = |at: usize| buf.get(at..at + 8).map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap()));
    let mut at = 0usize;
    loop {
        let next = read32(at) as usize;
        let threads = read32(at + 4) as usize;
        if read64(at + 0x50) == u64::from(pid) {
            let mut ids = Vec::new();
            let mut waiting = Vec::new();
            let mut ready = 0;
            for t in 0..threads {
                let ti = at + 0x100 + t * 0x50;
                let id = read64(ti + 0x30) as u32;
                match read32(ti + 0x44) {
                    RUNNING if id != me => ids.push(id),
                    READY => ready += 1,
                    WAITING if id != me => waiting.push(id),
                    _ => {}
                }
            }
            return (ids, ready, waiting);
        }
        if next == 0 {
            return (Vec::new(), 0, Vec::new());
        }
        at += next;
    }
}

/// The names of `larp.exe`'s functions at an address, innermost (inlined)
/// first, and the innermost one's source line; through DbgHelp, cached.
struct Symbols {
    process: HANDLE,
    names: Vec<String>,
    ids: HashMap<String, u32>,
    at: HashMap<u64, (Vec<u32>, u32)>,
    /// Other modules' symbols loaded (by base), and names by address.
    loaded: HashSet<u64>,
    other: HashMap<u64, u32>,
}

impl Symbols {
    fn new(exe_base: u64, exe_size: u32) -> Option<Symbols> {
        let path: Vec<u16> = std::env::current_exe().ok()?.as_os_str().to_string_lossy().encode_utf16().chain([0]).collect();
        let dir: Vec<u16> = std::env::current_exe()
            .ok()?
            .parent()?
            .as_os_str()
            .to_string_lossy()
            .encode_utf16()
            .chain([0])
            .collect();
        // SAFETY: DbgHelp, used by this thread alone, on this process.
        unsafe {
            let process = GetCurrentProcess();
            SymSetOptions(SYMOPT_UNDNAME | SYMOPT_DEFERRED_LOADS | SYMOPT_LOAD_LINES);
            if SymInitializeW(process, dir.as_ptr(), 0) == 0 {
                eprintln!("larp: sampling: DbgHelp could not start, addresses only");
                return None;
            }
            if SymLoadModuleExW(process, std::ptr::null_mut(), path.as_ptr(), std::ptr::null(), exe_base, exe_size, std::ptr::null(), 0) == 0 {
                eprintln!("larp: sampling: larp.exe's symbols could not be loaded, addresses only");
            }
            Some(Symbols { process, names: Vec::new(), ids: HashMap::new(), at: HashMap::new(), loaded: HashSet::new(), other: HashMap::new() })
        }
    }

    fn id(&mut self, name: String) -> u32 {
        if let Some(&i) = self.ids.get(&name) {
            return i;
        }
        let i = self.names.len() as u32;
        self.ids.insert(name.clone(), i);
        self.names.push(name);
        i
    }

    /// `module!function` at `pc` in a module other than `larp.exe` (its
    /// exports, or its PDB where DbgHelp finds one), else `module+rva`.
    fn other(&mut self, modules: &[Module], pc: u64) -> u32 {
        if let Some(&i) = self.other.get(&pc) {
            return i;
        }
        let Some(m) = module_of(modules, pc) else {
            return self.id("?".to_owned());
        };
        #[repr(C)]
        struct Info {
            info: SYMBOL_INFOW,
            more: [u16; 512],
        }
        // SAFETY: DbgHelp on this process; the structures are sized as asked.
        let name = unsafe {
            if self.loaded.insert(m.base) {
                SymLoadModuleExW(self.process, std::ptr::null_mut(), m.path.as_ptr(), std::ptr::null(), m.base, (m.end - m.base) as u32, std::ptr::null(), 0);
            }
            let mut info: Info = std::mem::zeroed();
            info.info.SizeOfStruct = size_of::<SYMBOL_INFOW>() as u32;
            info.info.MaxNameLen = 512;
            let mut disp = 0u64;
            if SymFromAddrW(self.process, pc, &mut disp, &mut info.info) != 0 && info.info.ModBase == m.base {
                let len = (info.info.NameLen as usize).min(512);
                format!("{}!{}", m.name, String::from_utf16_lossy(std::slice::from_raw_parts(info.info.Name.as_ptr(), len)))
            } else {
                format!("{}+{:#x}", m.name, pc - m.base)
            }
        };
        let i = self.id(name);
        self.other.insert(pc, i);
        i
    }

    /// At `pc` (a return address is looked up one byte back by the caller).
    fn of(&mut self, pc: u64) -> (Vec<u32>, u32) {
        if let Some(v) = self.at.get(&pc) {
            return v.clone();
        }
        let mut names = Vec::new();
        let mut line = String::new();
        #[repr(C)]
        struct Info {
            info: SYMBOL_INFOW,
            more: [u16; 512],
        }
        let read = |info: &Info| {
            let len = (info.info.NameLen as usize).min(512);
            // SAFETY: the name runs on from `Name` into `more`.
            String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(info.info.Name.as_ptr(), len) })
        };
        // SAFETY: DbgHelp on this process; the structures are sized as asked.
        unsafe {
            let mut info: Info = std::mem::zeroed();
            info.info.SizeOfStruct = size_of::<SYMBOL_INFOW>() as u32;
            info.info.MaxNameLen = 512;
            let mut disp = 0u64;
            let inlined = SymAddrIncludeInlineTrace(self.process, pc);
            let mut first_ctx = None;
            if inlined > 0 {
                let (mut ctx, mut index) = (0u32, 0u32);
                if SymQueryInlineTrace(self.process, pc, 0, pc, pc, &mut ctx, &mut index) != 0 {
                    for k in 0..inlined {
                        if SymFromInlineContextW(self.process, pc, ctx + k, &mut disp, &mut info.info) != 0 {
                            names.push(read(&info));
                            first_ctx.get_or_insert(ctx + k);
                        }
                    }
                }
            }
            if SymFromAddrW(self.process, pc, &mut disp, &mut info.info) != 0 {
                names.push(read(&info));
            }
            let mut l: IMAGEHLP_LINEW64 = std::mem::zeroed();
            l.SizeOfStruct = size_of::<IMAGEHLP_LINEW64>() as u32;
            let mut ldisp = 0u32;
            if SymGetLineFromInlineContextW(self.process, pc, first_ctx.unwrap_or(0), 0, &mut ldisp, &mut l) != 0 && !l.FileName.is_null() {
                let len = (0..).take_while(|&i| *l.FileName.add(i) != 0).count();
                let file = String::from_utf16_lossy(std::slice::from_raw_parts(l.FileName, len));
                let short = file.rsplit(['\\', '/']).take(2).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("/");
                line = format!("{short}:{}", l.LineNumber);
            }
        }
        if names.is_empty() {
            names.push(format!("larp.exe+{pc:#x}"));
        }
        let ids: Vec<u32> = names.into_iter().map(|n| self.id(n)).collect();
        let line = if line.is_empty() { u32::MAX } else { self.id(line) };
        self.at.insert(pc, (ids.clone(), line));
        (ids, line)
    }
}

fn sample(seconds: std::time::Duration, every: std::time::Duration, waits: u64) {
    // SAFETY: the module handle of the process's own image.
    let exe_base = unsafe { GetModuleHandleW(std::ptr::null()) } as u64;
    let mut mods = modules();
    let exe_end = mods.iter().find(|m| m.base == exe_base).map_or(exe_base, |m| m.end);
    let mut symbols = Symbols::new(exe_base, (exe_end - exe_base) as u32);
    let in_exe = |pc: u64| pc >= exe_base && pc < exe_end;

    // A stack is taken of each thread the system has running at a round: the
    // counts are where the processors' time goes.
    let mut own: HashMap<u32, u64> = HashMap::new(); // innermost larp.exe function at the top
    let mut lines: HashMap<u32, u64> = HashMap::new(); // its source line
    let mut incl: HashMap<u32, u64> = HashMap::new(); // any larp.exe function on the stack
    let mut outside: HashMap<(String, u32), u64> = HashMap::new(); // another module at the top, by its first larp.exe caller
    let mut by_thread: HashMap<u32, (String, u64, HashMap<u32, u64>)> = HashMap::new();
    let (mut total, mut looks, mut none) = (0u64, 0u64, 0u64);
    let (mut running_sum, mut ready_sum) = (0u64, 0u64);
    // The threads that wait, by thread: the function at the top and larp.exe's
    // nearest ones under it.
    let mut waited: HashMap<u32, (String, u64, HashMap<u32, u64>)> = HashMap::new();
    let mut buf = vec![0u8; 1 << 20];
    // SAFETY: plain queries.
    let (pid, me) = unsafe { (GetCurrentProcessId(), GetCurrentThreadId()) };
    let start = std::time::Instant::now();
    let mut rounds = 0u64;
    while start.elapsed() < seconds {
        rounds += 1;
        let (ids, ready, waiting) = running(&mut buf, pid, me);
        running_sum += ids.len() as u64;
        ready_sum += u64::from(ready);
        for &id in &ids {
            // SAFETY: a thread of this process.
            let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION, 0, id) };
            if thread.is_null() {
                continue;
            }
            let w = 1u64;
            let (frames, _) = crate::stacks::frames_of(thread);
            let thread_name = if by_thread.contains_key(&id) { String::new() } else { crate::stacks::name_of(thread) };
            // SAFETY: we opened it.
            unsafe { CloseHandle(thread) };
            let Some(&top) = frames.first() else {
                continue;
            };
            looks += 1;
            total += w;
            let Some(sym) = symbols.as_mut() else { continue };
            let mut seen: HashSet<u32> = HashSet::new();
            let mut first_exe: Option<u32> = None;
            for (i, &pc) in frames.iter().enumerate() {
                if !in_exe(pc) {
                    continue;
                }
                // (a return address: the call is one byte before it)
                let (names, line) = sym.of(if i == 0 { pc } else { pc - 1 });
                if i == 0 {
                    *own.entry(names[0]).or_default() += w;
                    if line != u32::MAX {
                        *lines.entry(line).or_default() += w;
                    }
                }
                first_exe.get_or_insert(names[0]);
                for n in names {
                    if seen.insert(n) {
                        *incl.entry(n).or_default() += w;
                    }
                }
            }
            let mut m = String::new();
            if !in_exe(top) {
                if first_exe.is_none() {
                    none += w;
                }
                if module_of(&mods, top).is_none() {
                    mods = modules();
                }
                // The function at the top, and the first frame of another
                // module under it (who called into it).
                let at = sym.other(&mods, top);
                let top_module = module_of(&mods, top).map(|x| x.base);
                let caller = frames
                    .iter()
                    .skip(1)
                    .find(|&&pc| module_of(&mods, pc).map(|x| x.base) != top_module)
                    .map(|&pc| if in_exe(pc) { sym.of(pc - 1).0[0] } else { sym.other(&mods, pc - 1) });
                m = sym.names[at as usize].clone();
                let by = match (caller, first_exe) {
                    (Some(c), _) => c,
                    (None, Some(f)) => f,
                    (None, None) => u32::MAX,
                };
                *outside.entry((m.clone(), by)).or_default() += w;
            }
            let key = match first_exe {
                Some(f) if m.is_empty() => f,
                Some(f) => sym.id(format!("{m} <- {}", sym.names[f as usize])),
                None => sym.id(format!("{m} (no larp.exe frame)")),
            };
            let t = by_thread.entry(id).or_insert_with(|| (thread_name, 0, HashMap::new()));
            t.1 += w;
            *t.2.entry(key).or_default() += w;
        }
        if waits > 0 && rounds % waits == 0 {
            for id in waiting {
                // SAFETY: a thread of this process.
                let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION, 0, id) };
                if thread.is_null() {
                    continue;
                }
                let (frames, _) = crate::stacks::frames_of(thread);
                let name = if waited.contains_key(&id) { String::new() } else { crate::stacks::name_of(thread) };
                // SAFETY: we opened it.
                unsafe { CloseHandle(thread) };
                let (Some(&top), Some(sym)) = (frames.first(), symbols.as_mut()) else { continue };
                let mut key = if in_exe(top) { String::new() } else { let at = sym.other(&mods, top); sym.names[at as usize].clone() };
                let mut parts = 0;
                for &pc in frames.iter().skip(1) {
                    if in_exe(pc) {
                        let first = sym.of(pc - 1).0[0];
                        key.push_str(" <- ");
                        key.push_str(&sym.names[first as usize]);
                    } else if module_of(&mods, pc).is_some_and(|m| m.base != module_of(&mods, top).map_or(0, |t| t.base)) {
                        let at = sym.other(&mods, pc - 1);
                        key.push_str(" <- ");
                        key.push_str(&sym.names[at as usize]);
                    } else {
                        continue;
                    }
                    parts += 1;
                    if parts == 6 {
                        break;
                    }
                }
                let key = sym.id(key);
                let t = waited.entry(id).or_insert_with(|| (name, 0, HashMap::new()));
                t.1 += 1;
                *t.2.entry(key).or_default() += 1;
            }
        }
        std::thread::sleep(every);
    }
    let Some(sym) = symbols.as_ref() else {
        eprintln!("larp: sampling: {looks} looks, no symbols");
        return;
    };
    let name = |i: u32| if i == u32::MAX { "(no larp.exe frame)".to_owned() } else { sym.names[i as usize].clone() };
    let pct = |n: u64| 100.0 * n as f64 / total.max(1) as f64;
    let secs = start.elapsed().as_secs_f64();
    let mut out = format!(
        "larp: sampling (LARP_SAMPLE): {looks} stacks of threads the system had running, {rounds} rounds in {secs:.0} s; a round found {:.2} threads running and {:.2} ready (waiting for a processor) on average; {:.1}% of the stacks with no larp.exe frame\n",
        running_sum as f64 / rounds.max(1) as f64,
        ready_sum as f64 / rounds.max(1) as f64,
        pct(none)
    );
    let mut threads: Vec<(&u32, &(String, u64, HashMap<u32, u64>))> = by_thread.iter().collect();
    threads.sort_by(|a, b| b.1.1.cmp(&a.1.1));
    out.push_str("  threads by their stacks, each with where most of them were (its innermost larp.exe function, or the module at the top):\n");
    for (id, (tname, c, at)) in threads.into_iter().take(24) {
        let mut v: Vec<(&u32, &u64)> = at.iter().collect();
        v.sort_by(|a, b| b.1.cmp(a.1));
        let parts: Vec<String> = v.into_iter().take(4).map(|(k, n)| format!("{:.0}% {}", 100.0 * *n as f64 / (*c).max(1) as f64, name(*k))).collect();
        out.push_str(&format!("    {:5.1}% thread {id} \"{tname}\": {}\n", pct(*c), parts.join(" | ")));
    }
    if waits > 0 {
        let looked = (rounds / waits).max(1);
        out.push_str(&format!("  threads that wait, in {looked} looks, each with where (a thread's share of the looks):\n"));
        let mut v: Vec<_> = waited.iter().collect();
        // (those that also ran, the busiest first: the rest only sleep)
        v.sort_by_key(|(id, _)| std::cmp::Reverse(by_thread.get(id).map_or(0, |t| t.1)));
        for (id, (tname, _, at)) in v.into_iter().take(40) {
            out.push_str(&format!("    thread {id} \"{tname}\":\n"));
            let mut at: Vec<_> = at.iter().collect();
            at.sort_by(|a, b| b.1.cmp(a.1));
            for (k, c) in at.into_iter().take(6) {
                out.push_str(&format!("      {:3.0}% {}\n", 100.0 * *c as f64 / looked as f64, name(*k)));
            }
        }
    }
    let top = |title: &str, map: &HashMap<u32, u64>, n: usize, out: &mut String| {
        let mut v: Vec<(&u32, &u64)> = map.iter().collect();
        v.sort_by(|a, b| b.1.cmp(a.1));
        out.push_str(&format!("  {title}:\n"));
        for (k, c) in v.into_iter().take(n) {
            out.push_str(&format!("    {:5.1}% {}\n", pct(*c), name(*k)));
        }
    };
    top("innermost larp.exe function at the top of the stack (self)", &own, 60, &mut out);
    top("source line at the top of the stack", &lines, 50, &mut out);
    top("larp.exe functions anywhere on the stack (inclusive)", &incl, 100, &mut out);
    let mut v: Vec<(&(String, u32), &u64)> = outside.iter().collect();
    v.sort_by(|a, b| b.1.cmp(a.1));
    out.push_str("  another module's function at the top, by the first frame of another module under it:\n");
    for ((m, f), c) in v.into_iter().take(40) {
        out.push_str(&format!("    {:5.1}% {m} <- {}\n", pct(*c), name(*f)));
    }
    eprint!("{out}");
}

#[cfg(test)]
mod tests {
    /// Threads that run and threads that wait are both looked at, and all of them go on afterwards.
    #[test]
    fn looks_at_running_and_waiting_threads() {
        let (tell, told) = std::sync::mpsc::channel::<()>();
        let waits = std::thread::Builder::new().name("waits".into()).spawn(move || told.recv().is_ok()).unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_millis(900);
        let runs = std::thread::spawn(move || {
            let mut n = 0u64;
            while std::time::Instant::now() < until {
                n = std::hint::black_box(n + 1);
            }
            n
        });
        super::sample(std::time::Duration::from_millis(600), std::time::Duration::from_millis(2), 5);
        tell.send(()).unwrap();
        assert!(waits.join().unwrap() && runs.join().unwrap() > 0);
    }
}
