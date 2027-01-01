//! The OS pieces of title memory: placeholders and the system commit charge.

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Memory::{
    MEM_ADDRESS_REQUIREMENTS, MEM_EXTENDED_PARAMETER, MEM_PRESERVE_PLACEHOLDER, MEM_RELEASE, MEM_RESERVE, MEM_RESERVE_PLACEHOLDER, PAGE_NOACCESS,
    MemExtendedParameterAddressRequirements, VIRTUAL_FREE_TYPE, VirtualAlloc2, VirtualFree,
};
use windows::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows::Win32::System::Threading::GetCurrentProcess;

use super::MemError;

/// A reserved placeholder, the form a served title reservation takes; freed
/// on drop. The title side makes these; the layer's tests do too.
#[derive(Debug)]
pub struct Placeholder {
    at: u64,
    len: u64,
}

impl Placeholder {
    /// Reserves `len` bytes at `at`, or where the OS picks.
    pub fn reserve(at: Option<u64>, len: u64) -> Result<Self, MemError> {
        // SAFETY: reserves address space only.
        let p = unsafe {
            VirtualAlloc2(
                Some(GetCurrentProcess()),
                at.map(|a| a as *const _),
                len as usize,
                MEM_RESERVE | MEM_RESERVE_PLACEHOLDER,
                PAGE_NOACCESS.0,
                None,
            )
        };
        if p.is_null() {
            return Err(MemError::last("VirtualAlloc2 (placeholder)"));
        }
        Ok(Self { at: p as u64, len })
    }

    pub fn at(&self) -> u64 {
        self.at
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Drop for Placeholder {
    fn drop(&mut self) {
        // SAFETY: our own reservation, freed once; it fails (logged) while a view still sits in it.
        if let Err(e) = unsafe { VirtualFree(self.at as *mut _, 0, MEM_RELEASE) } {
            tracing::error!(at = format_args!("{:#x}", self.at), error = %e, "lgx mem: placeholder not freed");
        }
    }
}

/// Reserves a placeholder of `len` bytes, aligned to `align` (0: the
/// system's 64 KiB), somewhere in `[lowest, highest]`. Released with
/// [`free_placeholder`]; after [`split_placeholder`], piece by piece.
pub fn reserve_placeholder(len: u64, lowest: u64, highest: u64, align: u64) -> Result<u64, MemError> {
    let mut req = MEM_ADDRESS_REQUIREMENTS {
        LowestStartingAddress: lowest as *mut _,
        HighestEndingAddress: highest as *mut _,
        Alignment: align as usize,
    };
    let mut param = MEM_EXTENDED_PARAMETER::default();
    param.Anonymous1._bitfield = MemExtendedParameterAddressRequirements.0 as u64;
    param.Anonymous2.Pointer = (&raw mut req).cast();
    // SAFETY: reserves address space only; the parameter points at `req`, alive for the call.
    let p = unsafe {
        VirtualAlloc2(
            Some(GetCurrentProcess()),
            None,
            len as usize,
            MEM_RESERVE | MEM_RESERVE_PLACEHOLDER,
            PAGE_NOACCESS.0,
            Some(std::slice::from_mut(&mut param)),
        )
    };
    if p.is_null() {
        return Err(MemError::last("VirtualAlloc2 (placeholder in range)"));
    }
    Ok(p as u64)
}

/// Reserves a placeholder of exactly `[at, at + len)`.
pub fn reserve_placeholder_at(at: u64, len: u64) -> Result<u64, MemError> {
    // SAFETY: reserves address space only.
    let p = unsafe {
        VirtualAlloc2(Some(GetCurrentProcess()), Some(at as *const _), len as usize, MEM_RESERVE | MEM_RESERVE_PLACEHOLDER, PAGE_NOACCESS.0, None)
    };
    if p.is_null() {
        return Err(MemError::last("VirtualAlloc2 (placeholder at)"));
    }
    Ok(p as u64)
}

/// Makes `[at, at + len)`, inside one placeholder, a placeholder of its
/// own (the rest stays placeholders on either side). `false` when it is the
/// whole placeholder already, or not inside one.
pub fn split_placeholder(at: u64, len: u64) -> bool {
    // SAFETY: acts only on placeholders; fails and changes nothing otherwise.
    unsafe { VirtualFree(at as *mut _, len as usize, VIRTUAL_FREE_TYPE(MEM_RELEASE.0 | MEM_PRESERVE_PLACEHOLDER.0)) }.is_ok()
}

/// Joins the placeholders lying side by side over exactly `[at, at + len)`
/// (`MEM_COALESCE_PLACEHOLDERS`, 1, as `VirtualFree` takes it).
pub fn coalesce_placeholders(at: u64, len: u64) -> bool {
    // SAFETY: acts only on placeholders; fails and changes nothing otherwise.
    unsafe { VirtualFree(at as *mut _, len as usize, VIRTUAL_FREE_TYPE(MEM_RELEASE.0 | 1)) }.is_ok()
}

/// Frees the placeholder starting at `at`.
pub fn free_placeholder(at: u64) -> bool {
    // SAFETY: frees a reservation of ours; fails while a view sits in it.
    unsafe { VirtualFree(at as *mut _, 0, MEM_RELEASE) }.is_ok()
}

/// The free ranges of the address space in `[from, to)`, 64 KiB aligned.
pub fn free_ranges(from: u64, to: u64) -> Vec<(u64, u64)> {
    use windows::Win32::System::Memory::{MEM_FREE, MEMORY_BASIC_INFORMATION, VirtualQuery};
    let mut out = Vec::new();
    let mut at = from;
    while at < to {
        let mut info = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: queries our own address space into `info`.
        let got = unsafe { VirtualQuery(Some(at as *const _), &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
        if got == 0 || info.RegionSize == 0 {
            break;
        }
        let end = (info.BaseAddress as u64 + info.RegionSize as u64).min(to);
        if info.State == MEM_FREE {
            let start = at.next_multiple_of(64 << 10);
            let stop = end & !((64 << 10) - 1);
            if stop > start {
                out.push((start, stop - start));
            }
        }
        at = end;
    }
    out
}

/// The system's commit charge in bytes (`GetPerformanceInfo`).
pub fn system_commit() -> Result<u64, MemError> {
    let mut p = PERFORMANCE_INFORMATION { cb: size_of::<PERFORMANCE_INFORMATION>() as u32, ..Default::default() };
    // SAFETY: an out structure with its size set.
    unsafe { GetPerformanceInfo(&mut p, p.cb) }.map_err(MemError::os("GetPerformanceInfo"))?;
    Ok(p.CommitTotal as u64 * p.PageSize as u64)
}

/// The system commit no process claims as private: [`system_commit`] less every readable process's private bytes.
/// Pagefile-backed sections (the windows, and what `OpenExistingHeapFromFileMapping` leaks) stay in it, while other
/// processes' private growth (a parallel build) does not, so tests that check sections come back read this.
pub fn unclaimed_commit() -> Result<u64, MemError> {
    use windows::Win32::System::ProcessStatus::{EnumProcesses, GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows::Win32::System::Threading::GetCurrentProcessId;
    let private_of = |h: HANDLE| {
        let mut c = PROCESS_MEMORY_COUNTERS_EX { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
        // SAFETY: the extended counters, passed with their size.
        unsafe { GetProcessMemoryInfo(h, (&raw mut c).cast::<PROCESS_MEMORY_COUNTERS>(), c.cb) }.ok().map(|()| c.PrivateUsage as u64)
    };
    // This process first, right around the total: its other threads (parallel tests) move the most in the time the
    // other processes take to read.
    // SAFETY: the pseudo handle of this process.
    let me = unsafe { GetCurrentProcess() };
    let own0 = private_of(me).unwrap_or(0);
    let total = system_commit()?;
    let own1 = private_of(me).unwrap_or(0);
    let self_id = unsafe { GetCurrentProcessId() };
    let mut ids = vec![0u32; 4096];
    let mut got = 0u32;
    // SAFETY: an out array with its byte size given.
    unsafe { EnumProcesses(ids.as_mut_ptr(), (ids.len() * 4) as u32, &mut got) }.map_err(MemError::os("EnumProcesses"))?;
    let mut private = own0.midpoint(own1);
    for &id in ids[..got as usize / 4].iter().filter(|&&id| id != self_id) {
        // SAFETY: a query handle, closed below; a process that is gone or protected is skipped.
        let Ok(h) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) }) else { continue };
        private += private_of(h).unwrap_or(0);
        // SAFETY: the handle opened above.
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(h);
        }
    }
    Ok(total.saturating_sub(private))
}
