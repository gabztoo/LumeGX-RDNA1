//! The run started once more, with the G slot held before its first instruction (`LGX_RING_ON_CARD`).
//!
//! Card memory gets at an address of ours only as the one free place left ([`super::ring`]). Windows looks for that from
//! a random address terabytes up, which with all else held takes 15 seconds and more, and whatever another thread
//! allocates meanwhile takes the place. Without the high addresses the search takes microseconds; but then the
//! process's own memory begins at 2 GiB, in the title's slot. So the process is made without them and stopped, the slot
//! is reserved in it, and it goes on; the first process waits for its end and ends with its code.

use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation};
use windows_sys::Win32::System::Environment::GetCommandLineW;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows_sys::Win32::System::Memory::{MEM_RESERVE, MEM_RESERVE_PLACEHOLDER, PAGE_NOACCESS, VirtualAlloc2};
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
    GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY, PROCESS_INFORMATION,
    ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};

/// Set in the second process: its G slot is held already.
const HELD: &str = "LGX_SLOT_HELD";
/// `PROCESS_CREATION_MITIGATION_POLICY_HIGH_ENTROPY_ASLR_ALWAYS_OFF`.
const LOW_ADDRESSES: u64 = 2 << 20;

/// Whether the G slot of this process was reserved for it before it ran.
pub fn held() -> bool {
    std::env::var_os(HELD).is_some_and(|v| v == "1")
}

struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: a handle of ours, closed once.
        unsafe { CloseHandle(self.0) };
    }
}

/// Runs this process's command line again with the slot `[at, at + len)` held; its exit code once it has ended. `None`
/// (nothing was started): this process is the second one, or it could not be made and this one goes on as it is.
pub fn again() -> Option<u32> {
    if !super::ring::on() || held() {
        return None;
    }
    let slot = super::title().g_range();
    match start(slot.start, slot.end - slot.start) {
        Ok(code) => Some(code),
        Err(what) => {
            // (Before the log is there.)
            eprintln!("lgx: the run is not started again with its addresses held ({what}: {}); its start takes longer", std::io::Error::last_os_error());
            None
        }
    }
}

fn start(at: u64, len: u64) -> Result<u32, &'static str> {
    let mut environment: Vec<u16> = Vec::new();
    for (k, v) in std::env::vars_os().filter(|(k, _)| k != HELD).chain([(HELD.into(), "1".into())]) {
        environment.extend(k.encode_wide().chain([u16::from(b'=')]).chain(v.encode_wide()).chain([0]));
    }
    environment.push(0);
    let mut size = 0;
    // SAFETY: asks for the size of a list of one attribute.
    unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
    let mut list = vec![0u64; size.div_ceil(8)];
    let attributes = list.as_mut_ptr().cast();
    // SAFETY: a list of that size; the policy outlives it; every structure is of the size it names; the command line is
    // copied, since the call may write to it.
    unsafe {
        if InitializeProcThreadAttributeList(attributes, 1, 0, &mut size) == 0 {
            return Err("attributes");
        }
        let policy = LOW_ADDRESSES;
        let kind = PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY as usize;
        let set = UpdateProcThreadAttribute(attributes, 0, kind, (&raw const policy).cast(), size_of::<u64>(), null_mut(), null());
        let mut info: STARTUPINFOEXW = std::mem::zeroed();
        info.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        info.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        let handles = [std::io::stdin().as_raw_handle(), std::io::stdout().as_raw_handle(), std::io::stderr().as_raw_handle()];
        for h in handles {
            SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
        }
        [info.StartupInfo.hStdInput, info.StartupInfo.hStdOutput, info.StartupInfo.hStdError] = handles;
        info.lpAttributeList = attributes;
        let own = GetCommandLineW();
        let mut line: Vec<u16> = (0..).map(|k| *own.add(k)).take_while(|&c| c != 0).chain([0]).collect();
        let mut made: PROCESS_INFORMATION = std::mem::zeroed();
        let flags = CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT;
        let begun = set != 0
            && CreateProcessW(null(), line.as_mut_ptr(), null(), null(), 1, flags, environment.as_ptr().cast(), null(), (&raw const info).cast(), &mut made) != 0;
        DeleteProcThreadAttributeList(attributes);
        if !begun {
            return Err("process");
        }
        let (process, thread) = (Owned(made.hProcess), Owned(made.hThread));
        // It ends with this one, however this one ends.
        let job = Owned(CreateJobObjectW(null(), null()));
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let size = size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
        let bound = SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, (&raw const limits).cast(), size) != 0
            && AssignProcessToJobObject(job.0, process.0) != 0;
        let kind = MEM_RESERVE | MEM_RESERVE_PLACEHOLDER;
        let slot = bound && !VirtualAlloc2(process.0, at as _, len as usize, kind, PAGE_NOACCESS, null_mut(), 0).is_null();
        if !slot || ResumeThread(thread.0) == u32::MAX {
            TerminateProcess(process.0, 1);
            return Err(if slot { "resume" } else if bound { "slot" } else { "job" });
        }
        WaitForSingleObject(process.0, INFINITE);
        let mut code = 1;
        GetExitCodeProcess(process.0, &mut code);
        Ok(code)
    }
}
