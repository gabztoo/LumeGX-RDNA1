//! Loading a prepared image as a real Windows module and binding it.

use std::collections::HashSet;
use std::ffi::{CString, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use larp_pe::{ImageInfo, ImportSymbol};
use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW};
use windows_sys::Win32::System::Diagnostics::Debug::WriteProcessMemory;
use windows_sys::Win32::System::Memory::{PAGE_READWRITE, PAGE_WRITECOPY, VirtualProtect, VirtualQuery};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use crate::thunks::{ImportSite, ThunkBlock, UnimplementedPolicy};
use crate::{
    DLL_PROCESS_ATTACH, DLL_PROCESS_DETACH, ImportResolver, PreparedImage, Provenance, Resolution,
    prepare,
};

/// A title image mapped into this process. A clone names the same mapping
/// (no reference of its own): unload one copy only.
#[derive(Debug, Clone)]
pub struct LoadedImage {
    module: HMODULE,
    path: PathBuf,
    info: ImageInfo,
}

// SAFETY: HMODULE is a process-wide handle (the base address); using it from
// any thread is fine.
unsafe impl Send for LoadedImage {}
// SAFETY: as above; `LoadedImage` has no interior mutability.
unsafe impl Sync for LoadedImage {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingImport {
    pub dll: String,
    pub symbol: String,
}

/// Outcome of [`LoadedImage::bind_imports`].
#[derive(Debug, Default, Clone)]
pub struct BindReport {
    pub hle: usize,
    pub host: usize,
    pub title: usize,
    pub missing: Vec<MissingImport>,
}

/// Writes the prepared copy into `dir` and maps it with the Windows loader.
///
/// `dir` receives derived game data, so it must be outside the repository.
pub fn load(prepared: &PreparedImage, dir: &Path) -> Result<LoadedImage> {
    larp_core::ensure_outside_repo(dir)?;
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let path = dir.join(prepared.file_name());
    write_if_changed(&path, &prepared.bytes)?;

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: `wide` is a NUL-terminated path. The image has no entry point
    // and no imports, so loading it runs no title code.
    let module = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), 0) };
    if module.is_null() {
        bail!(
            "LoadLibraryExW({}) failed: {}{}",
            path.display(),
            std::io::Error::last_os_error(),
            if prepared.info.has_relocations {
                ""
            } else {
                " (image has no relocations; its preferred base may be taken)"
            }
        );
    }
    let loaded = LoadedImage {
        module,
        path,
        info: prepared.info.clone(),
    };
    // A DLL indexes its TLS properly; only an exe assumes index 0.
    if !loaded.info.is_dll() {
        // SAFETY: just mapped, and no title code has run.
        unsafe { crate::tls::redirect(loaded.base(), &loaded.info) }?;
    }
    tracing::debug!(
        base = format_args!("{:#x}", loaded.base()),
        preferred = format_args!("{:#x}", loaded.info.image_base),
        path = %loaded.path.display(),
        "image mapped"
    );
    crate::threads::mapped(&loaded);
    Ok(loaded)
}

/// Maps the DLLs the title ships in `title_dir` that `main` imports,
/// directly or through each other, in initialisation order (dependencies
/// first). Only DLL names `wanted` accepts are considered, so DLLs the host
/// or our runtime provide stay with them. Imports are not bound.
pub fn load_title_dlls(
    main: &ImageInfo,
    title_dir: &Path,
    cache_dir: &Path,
    wanted: &dyn Fn(&str) -> bool,
) -> Result<Vec<(String, LoadedImage)>> {
    let mut loaded = Vec::new();
    let dirs = (title_dir, cache_dir);
    map_imports(main, dirs, wanted, &mut HashSet::new(), &mut loaded)?;
    Ok(loaded)
}

/// Maps the DLL `name` from `title_dir` like [`load_title_dlls`] does, with
/// the title DLLs it imports (dependencies first, `name` last); empty if
/// `wanted` refuses it or the folder has no such file. For DLLs a title
/// loads itself; `wanted` must refuse those already mapped.
pub fn load_title_dll(
    name: &str,
    title_dir: &Path,
    cache_dir: &Path,
    wanted: &dyn Fn(&str) -> bool,
) -> Result<Vec<(String, LoadedImage)>> {
    let mut loaded = Vec::new();
    let dirs = (title_dir, cache_dir);
    map_dll(name, dirs, wanted, &mut HashSet::new(), &mut loaded)?;
    Ok(loaded)
}

fn map_imports(
    info: &ImageInfo,
    dirs: (&Path, &Path),
    wanted: &dyn Fn(&str) -> bool,
    seen: &mut HashSet<String>,
    loaded: &mut Vec<(String, LoadedImage)>,
) -> Result<()> {
    for module in info.imports.iter().chain(&info.delay_imports) {
        map_dll(&module.dll, dirs, wanted, seen, loaded)?;
    }
    Ok(())
}

fn map_dll(
    name: &str,
    dirs: (&Path, &Path),
    wanted: &dyn Fn(&str) -> bool,
    seen: &mut HashSet<String>,
    loaded: &mut Vec<(String, LoadedImage)>,
) -> Result<()> {
    let name = name.to_ascii_lowercase();
    let path = dirs.0.join(&name);
    if !seen.insert(name.clone()) || !wanted(&name) || !path.is_file() {
        return Ok(());
    }
    let original = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    let prepared = prepare(&original).with_context(|| format!("preparing {}", path.display()))?;
    let image = load(&prepared, dirs.1).with_context(|| format!("loading {}", path.display()))?;
    map_imports(&image.info, dirs, wanted, seen, loaded)?;
    loaded.push((name, image));
    Ok(())
}

/// Resolves through `inner`, then through the exports of the title's DLLs.
pub struct WithTitleDlls<'a> {
    pub inner: &'a dyn ImportResolver,
    pub dlls: &'a [(String, LoadedImage)],
}

impl ImportResolver for WithTitleDlls<'_> {
    fn resolve(&self, dll: &str, symbol: &ImportSymbol) -> Resolution {
        let found = self.inner.resolve(dll, symbol);
        if found != Resolution::Missing {
            return found;
        }
        self.dlls
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(dll))
            .and_then(|(_, image)| image.export_symbol(symbol))
            .map_or(Resolution::Missing, |address| Resolution::Found {
                address,
                provenance: Provenance::Title,
            })
    }
}

fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<()> {
    if std::fs::read(path).is_ok_and(|existing| existing == bytes) {
        return Ok(());
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("renaming to {}", path.display()))?;
    Ok(())
}

/// How long the slots of a table are tried again, all together, from the first that could not be written.
const SLOT_WAIT: Duration = Duration::from_secs(2);
/// After so many refusals in a row, the page open each time, a slot is written plainly.
const SLOT_REFUSALS: u32 = 8;

/// Has Windows write `value` at `at`: an error where that cannot be written, and never a fault.
///
/// # Safety
/// `at` is the caller's to write, if it can be written.
unsafe fn windows_writes(at: usize, value: u64) -> std::io::Result<()> {
    let mut written = 0;
    // SAFETY: the caller's 8 bytes, and ours.
    let done = unsafe { WriteProcessMemory(GetCurrentProcess(), at as *const c_void, (&raw const value).cast(), 8, &mut written) };
    if done != 0 && written == 8 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// Whether `error` of [`windows_writes`] at `at` is of the call itself, refused by something on the PC: it does not say that
/// the page was closed (`ERROR_NOACCESS`, `ERROR_PARTIAL_COPY`), and that is open.
fn refused(error: &std::io::Error, at: usize) -> bool {
    // SAFETY: plain data, and a query about the page.
    let info = unsafe {
        let mut info: windows_sys::Win32::System::Memory::MEMORY_BASIC_INFORMATION = std::mem::zeroed();
        VirtualQuery(at as *const c_void, &mut info, size_of_val(&info));
        info
    };
    !matches!(error.raw_os_error(), Some(998 | 299)) && matches!(info.Protect, PAGE_READWRITE | PAGE_WRITECOPY)
}

/// Writes `value` in the pointer slot at `at` and gives its page its protection back, written or not; how many tries it
/// took. Another thread (a mod's, with a hook of its own in the same table) may set the page's protection
/// between two calls of ours, and a plain write then faults and ends the game: Windows writes the slot,
/// which says so instead, and the page is opened again. Where the call itself is [`refused`], [`SLOT_REFUSALS`] times in
/// a row, a plain write does it, as before 1.0.17; those tries take nothing of the time. `write`: [`windows_writes`]. `until`: when that ends for all slots of the table, set by the first
/// that could not be written.
///
/// # Safety
/// `at` is a pointer slot of an image whose code does not run yet.
unsafe fn put_in_slot(
    at: usize, value: u64, until: &mut Option<Instant>, write: unsafe fn(usize, u64) -> std::io::Result<()>,
) -> std::io::Result<u32> {
    let mut kept = None;
    let (mut n, mut refusals) = (0, 0);
    let put = loop {
        n += 1;
        let mut old = 0;
        // SAFETY: the caller's slot.
        if unsafe { VirtualProtect(at as *const c_void, 8, PAGE_READWRITE, &mut old) } == 0 {
            break Err(std::io::Error::last_os_error());
        }
        // (The page's own is what it had at the first try.)
        kept.get_or_insert(old);
        // SAFETY: as above.
        let Err(error) = (unsafe { write(at, value) }) else { break Ok(n) };
        if refused(&error, at) {
            refusals += 1;
            if refusals < SLOT_REFUSALS {
                std::thread::yield_now();
                continue;
            }
            // SAFETY: the slot, whose page is open.
            unsafe { (at as *mut u64).write_volatile(value) };
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| tracing::warn!("imports: something on this PC refuses Windows' call that writes a slot ({error}): written plainly (said once)"));
            break Ok(n);
        }
        refusals = 0;
        let now = Instant::now();
        if now >= *until.get_or_insert(now + SLOT_WAIT) {
            break Err(error);
        }
        std::thread::yield_now();
    };
    if let Some(kept) = kept {
        let mut ignored = 0;
        // SAFETY: the protection the page had.
        if unsafe { VirtualProtect(at as *const c_void, 8, kept, &mut ignored) } == 0 {
            let error = std::io::Error::last_os_error();
            tracing::warn!("imports: the page of the slot at {at:#x} could not be given its protection {kept:#x} back and may stay writable: {error}");
        }
    }
    put
}

impl LoadedImage {
    pub fn base(&self) -> usize {
        self.module as usize
    }

    /// Parsed from the original image (imports, entry point, TLS callbacks).
    pub fn info(&self) -> &ImageInfo {
        &self.info
    }

    /// Address of an export of the image, if it has one by that name.
    pub fn export(&self, name: &str) -> Option<usize> {
        let name = CString::new(name).ok()?;
        // SAFETY: valid module handle and NUL-terminated name.
        unsafe { GetProcAddress(self.module, name.as_ptr().cast()) }
            .map(|f| f as *const () as usize)
    }

    /// Address of an export, by name or ordinal.
    pub fn export_symbol(&self, symbol: &ImportSymbol) -> Option<usize> {
        match symbol {
            ImportSymbol::Name { name, .. } => self.export(name),
            // SAFETY: MAKEINTRESOURCE-style ordinal lookup on a valid module.
            ImportSymbol::Ordinal(o) => unsafe { GetProcAddress(self.module, *o as usize as _) }
                .map(|f| f as *const () as usize),
        }
    }

    /// Fills every IAT slot of the image.
    ///
    /// Each import goes to `resolver`; whatever it cannot resolve gets an
    /// unimplemented-import stub that behaves according to `policy`.
    pub fn bind_imports(
        &self,
        resolver: &dyn ImportResolver,
        policy: UnimplementedPolicy,
    ) -> Result<BindReport> {
        let mut report = BindReport::default();
        let mut slots: Vec<(u32, usize)> = Vec::with_capacity(self.info.import_count());
        let mut unresolved: Vec<(u32, &str, &ImportSymbol)> = Vec::new();

        // Delay-load slots are bound eagerly too, so the title's own
        // delay-load helper (which would ask the host) never runs.
        for module in self.info.imports.iter().chain(&self.info.delay_imports) {
            for entry in &module.entries {
                match resolver.resolve(&module.dll, &entry.symbol) {
                    Resolution::Found {
                        address,
                        provenance,
                    } => {
                        match provenance {
                            Provenance::Hle => report.hle += 1,
                            Provenance::Host => report.host += 1,
                            Provenance::Title => report.title += 1,
                        }
                        slots.push((entry.iat_slot_rva, address));
                    }
                    Resolution::Missing => {
                        unresolved.push((entry.iat_slot_rva, &module.dll, &entry.symbol));
                    }
                }
            }
        }

        if !unresolved.is_empty() {
            let mut block = ThunkBlock::new(unresolved.len())?;
            for (slot, dll, symbol) in unresolved {
                let site: &'static ImportSite = Box::leak(Box::new(ImportSite {
                    dll: dll.to_owned(),
                    symbol: symbol.to_string(),
                    policy,
                    calls: AtomicU64::new(0),
                }));
                slots.push((slot, block.emit(site)?));
                report.missing.push(MissingImport {
                    dll: site.dll.clone(),
                    symbol: site.symbol.clone(),
                });
            }
            block.seal()?;
        }

        self.write_slots(&slots)?;
        Ok(report)
    }

    /// The IAT slot (RVA) of the import of a DLL whose name holds `dll`
    /// (any case) and whose symbol name holds `symbol`, and the address it
    /// was bound to; None if the image has no such import.
    pub fn bound_import(&self, dll: &str, symbol: &str) -> Option<(u32, usize)> {
        let dll = dll.to_ascii_lowercase();
        let entry = self
            .info
            .imports
            .iter()
            .filter(|m| m.dll.to_ascii_lowercase().contains(&dll))
            .flat_map(|m| &m.entries)
            .find(|e| matches!(&e.symbol, ImportSymbol::Name { name, .. } if name.contains(symbol)))?;
        let slot = (self.base() + entry.iat_slot_rva as usize) as *const u64;
        // SAFETY: the parser only yields slots inside the image, which are
        // readable once mapped.
        Some((entry.iat_slot_rva, unsafe { slot.read_volatile() } as usize))
    }

    /// Puts `hook` in the IAT slot [`Self::bound_import`] finds, once
    /// imports are bound; returns what the slot held (the function to call
    /// on). None if the image has no such import. The title must not run
    /// yet.
    pub fn hook_import(&self, dll: &str, symbol: &str, hook: usize) -> Result<Option<usize>> {
        let Some((rva, original)) = self.bound_import(dll, symbol) else {
            return Ok(None);
        };
        self.write_slots(&[(rva, hook)])?;
        Ok(Some(original))
    }

    fn in_code(&self, rva: u32, len: u32) -> Option<bool> {
        const SCN_MEM_EXECUTE: u32 = 0x2000_0000;
        let end = rva.checked_add(len)?;
        self.info
            .sections
            .iter()
            .find(|section| {
                let section_end = section.rva.checked_add(section.virtual_size);
                rva >= section.rva && section_end.is_some_and(|section_end| end <= section_end)
            })
            .map(|section| section.characteristics & SCN_MEM_EXECUTE != 0)
    }

    /// Whether the `len` bytes at the address `at` lie in one of the image's
    /// code sections.
    pub(crate) fn holds_code(&self, at: usize, len: u32) -> bool {
        at.checked_sub(self.base())
            .and_then(|rva| u32::try_from(rva).ok())
            .is_some_and(|rva| self.in_code(rva, len) == Some(true))
    }

    fn pointer_slot(&self, rva: u32) -> Result<*mut usize, SlotError> {
        if !rva
            .checked_add(8)
            .is_some_and(|end| end <= self.info.size_of_image)
        {
            return Err(SlotError::OutsideImage { rva });
        }
        if !rva.is_multiple_of(8) {
            return Err(SlotError::Misaligned { rva });
        }
        if self.in_code(rva, 8) != Some(false) {
            return Err(SlotError::NotData { rva });
        }
        Ok((self.base() + rva as usize) as *mut usize)
    }

    /// The address of the code at `rva`, in a code section.
    pub fn code_address(&self, rva: u32) -> Result<usize, SlotError> {
        if rva >= self.info.size_of_image {
            return Err(SlotError::OutsideImage { rva });
        }
        if self.in_code(rva, 1) != Some(true) {
            return Err(SlotError::NotCode { rva });
        }
        Ok(self.base() + rva as usize)
    }

    /// The pointer in the slot at `rva`, read before a hook is placed there.
    ///
    /// # Safety
    /// No title thread runs yet, and the slot's page is readable.
    pub unsafe fn read_pointer(&self, rva: u32) -> Result<usize, SlotError> {
        let slot = self.pointer_slot(rva)?;
        Ok(unsafe { slot.read_volatile() })
    }

    /// Puts `pointer` in the slot at `rva`, for a hook placed before the
    /// title runs.
    ///
    /// # Safety
    /// No title thread runs yet.
    pub unsafe fn write_pointer(&self, rva: u32, pointer: usize) -> Result<(), SlotError> {
        let slot = self.pointer_slot(rva)?;
        unsafe { write_slot(slot, rva, pointer) }
    }

    /// Protects and restores each slot on its own: import tables can sit in
    /// sections with different protections (delay-load tables in `.didat`).
    fn write_slots(&self, slots: &[(u32, usize)]) -> Result<()> {
        let mut again = 0;
        let mut first = None;
        let mut until = None;
        for &(rva, address) in slots {
            // SAFETY: the parser only yields slots inside the image, 8-byte aligned by the PE format.
            let tries = unsafe { put_in_slot(self.base() + rva as usize, address as u64, &mut until, windows_writes) }.with_context(|| {
                format!(
                    "the table of the functions the game calls could not be written (slot {rva:#x}). Another program may keep it \
                     closed: try without mods, overlays and tools that hook games, and see whether your virus scanner blocks LumeGX"
                )
            })?;
            if tries > 1 {
                again += tries - 1;
                first.get_or_insert((rva, tries));
            }
        }
        if let Some((rva, tries)) = first {
            tracing::warn!(
                again,
                slot = format_args!("{rva:#x}"),
                page = format_args!("{:#x}", (self.base() + rva as usize) & !0xFFF),
                tries,
                "imports: a page of the import table was made read-only while it was written (another thread changes it as well): written again"
            );
        }
        Ok(())
    }

    /// Calls the image's TLS callbacks with `reason` (e.g. `DLL_PROCESS_ATTACH`).
    ///
    /// # Safety
    /// Runs title code. Imports must be bound first.
    pub unsafe fn run_tls_callbacks(&self, reason: u32) {
        // SAFETY: forwarded from the caller.
        unsafe { self.tls_callbacks(reason, std::ptr::null_mut()) }
    }

    /// # Safety
    /// See [`Self::run_tls_callbacks`].
    unsafe fn tls_callbacks(&self, reason: u32, reserved: *mut c_void) {
        let Some(tls) = &self.info.tls else { return };
        for &rva in &tls.callback_rvas {
            type TlsCallback = unsafe extern "system" fn(*mut c_void, u32, *mut c_void);
            // SAFETY: the RVA came from the image's own TLS directory.
            let callback: TlsCallback = unsafe { std::mem::transmute(self.base() + rva as usize) };
            // SAFETY: the caller guarantees imports are bound.
            unsafe { callback(self.module, reason, reserved) };
        }
    }

    /// Initialises a DLL as the Windows loader would: its TLS callbacks,
    /// then `DllMain(DLL_PROCESS_ATTACH)`. From then on it hears of every
    /// thread start and end (see `threads`).
    ///
    /// # Safety
    /// Runs title code. Imports must be bound first, and the DLLs this one
    /// depends on attached.
    pub unsafe fn attach(&self) -> Result<()> {
        // SAFETY: forwarded from the caller.
        if unsafe { self.notify(DLL_PROCESS_ATTACH, true, std::ptr::null_mut()) } == Some(0) {
            bail!("DllMain returned FALSE");
        }
        crate::threads::attached(self.base());
        Ok(())
    }

    /// `DLL_PROCESS_DETACH` as `FreeLibrary` sends it (TLS callbacks, then
    /// `DllMain`); the image hears of no more threads.
    ///
    /// # Safety
    /// Runs title code. The image must have been attached (or its attach
    /// failed), and no other thread may be using it.
    pub unsafe fn detach(&self) {
        crate::threads::detached(self.base());
        // SAFETY: forwarded from the caller.
        unsafe { self.notify(DLL_PROCESS_DETACH, true, std::ptr::null_mut()) };
    }

    /// Runs the image's TLS callbacks with `reason`, then, if `dll_main` and
    /// the image is a DLL with an entry point, its `DllMain`, whose result
    /// is returned. `reserved` is the entry points' third argument.
    ///
    /// # Safety
    /// Runs title code. Imports must be bound first.
    pub(crate) unsafe fn notify(
        &self,
        reason: u32,
        dll_main: bool,
        reserved: *mut c_void,
    ) -> Option<i32> {
        // SAFETY: forwarded from the caller.
        unsafe { self.tls_callbacks(reason, reserved) };
        if !dll_main || !self.info.is_dll() || self.info.entry_rva == 0 {
            return None;
        }
        type DllMain = unsafe extern "system" fn(*mut c_void, u32, *mut c_void) -> i32;
        // SAFETY: the entry RVA came from the original image header.
        let main: DllMain =
            unsafe { std::mem::transmute(self.base() + self.info.entry_rva as usize) };
        // SAFETY: forwarded from the caller.
        Some(unsafe { main(self.module, reason, reserved) })
    }

    /// Starts the title: on a new thread with the stack size from the image
    /// header, attaches `dlls` in order (see [`Self::attach`]), runs the
    /// image's TLS callbacks (`DLL_PROCESS_ATTACH`), then its original entry
    /// point. `on_start` runs first on that thread, before any title code.
    /// Returns the thread so the caller can join it.
    ///
    /// # Safety
    /// Runs title code. Imports of the image and of `dlls` must be bound.
    pub unsafe fn spawn_main(
        self: Arc<Self>,
        dlls: Vec<(String, LoadedImage)>,
        on_start: fn(),
    ) -> Result<std::thread::JoinHandle<Result<u32>>> {
        if self.info.entry_rva == 0 {
            bail!("image has no entry point");
        }
        let stack = usize::try_from(self.info.stack_reserve)
            .unwrap_or(usize::MAX)
            .max(1 << 20);
        std::thread::Builder::new()
            .name("title-main".into())
            .stack_size(stack)
            .spawn(move || {
                on_start();
                #[cfg(feature = "diagnostics")]
                crate::tls_watch::arm_this_thread();
                for (name, dll) in &dlls {
                    // SAFETY: forwarded from the caller of `spawn_main`.
                    unsafe { dll.attach() }.with_context(|| format!("attaching {name}"))?;
                }
                // SAFETY: forwarded from the caller of `spawn_main`.
                unsafe { self.run_tls_callbacks(DLL_PROCESS_ATTACH) };
                crate::threads::attached(self.base());
                type Entry = unsafe extern "system" fn(*mut c_void) -> u32;
                // SAFETY: the entry RVA came from the original image header.
                let entry: Entry =
                    unsafe { std::mem::transmute(self.base() + self.info.entry_rva as usize) };
                // SAFETY: forwarded from the caller of `spawn_main`.
                Ok(unsafe { entry(std::ptr::null_mut()) })
            })
            .context("spawning title main thread")
    }

    /// Unmaps the image.
    ///
    /// # Safety
    /// No title code may be running or run later, and no pointer into the
    /// image may be used afterwards.
    pub unsafe fn unload(self) {
        crate::threads::unmapped(self.base());
        // SAFETY: guaranteed by the caller.
        unsafe { FreeLibrary(self.module) };
    }
}

/// Why an address in an image could not be used for a hook.
#[derive(Debug, thiserror::Error)]
pub enum SlotError {
    #[error("{rva:#x} is outside the image")]
    OutsideImage { rva: u32 },
    #[error("the pointer slot at {rva:#x} is not 8-byte aligned")]
    Misaligned { rva: u32 },
    #[error("the pointer slot at {rva:#x} is not in a data section")]
    NotData { rva: u32 },
    #[error("{rva:#x} is not in a code section")]
    NotCode { rva: u32 },
    #[error("the page of the slot at {rva:#x} could not be made writable: {error}")]
    Unwritable { rva: u32, error: std::io::Error },
}

unsafe fn write_slot(slot: *mut usize, rva: u32, value: usize) -> Result<(), SlotError> {
    // SAFETY: the caller's.
    let put = unsafe { put_in_slot(slot as usize, value as u64, &mut None, windows_writes) };
    put.map(|_| ()).map_err(|error| SlotError::Unwritable { rva, error })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READONLY, VirtualAlloc};

    /// A thread that makes the page read-only all the while, as one that hooks the same table: a slot is written, or
    /// Windows' error says why not, and it is never a fault.
    #[test]
    fn a_slot_is_written_while_another_thread_protects_its_page() {
        struct Stop<'a>(&'a AtomicBool);
        impl Drop for Stop<'_> {
            fn drop(&mut self) {
                self.0.store(true, Relaxed);
            }
        }
        // SAFETY: a page of the test's own, never given back.
        let page = unsafe { VirtualAlloc(std::ptr::null(), 0x1000, MEM_COMMIT | MEM_RESERVE, PAGE_READONLY) } as usize;
        assert_ne!(page, 0);
        let stop = AtomicBool::new(false);
        std::thread::scope(|s| {
            // (Also where this thread panics: the scope waits for the other.)
            let _stop = Stop(&stop);
            s.spawn(|| {
                while !stop.load(Relaxed) {
                    let mut old = 0;
                    // SAFETY: the page above.
                    unsafe { VirtualProtect(page as *const c_void, 8, PAGE_READONLY, &mut old) };
                }
            });
            let until = Instant::now() + Duration::from_secs(5);
            for i in 0..20_000usize {
                if Instant::now() >= until {
                    break;
                }
                let at = page + i % 512 * 8;
                // SAFETY: a slot of that page, readable whatever its protection.
                unsafe {
                    put_in_slot(at, i as u64, &mut None, windows_writes).unwrap_or_else(|e| panic!("slot {i}: {e}"));
                    assert_eq!((at as *const u64).read_volatile(), i as u64);
                    // With no time left: at the first try, or not at all.
                    match put_in_slot(at, !(i as u64), &mut Some(Instant::now()), windows_writes) {
                        Ok(tries) => assert!(tries == 1 && (at as *const u64).read_volatile() == !(i as u64), "{i}: {tries}"),
                        Err(e) => assert!(e.raw_os_error().is_some() && (at as *const u64).read_volatile() == i as u64, "{i}: {e}"),
                    }
                }
            }
        });
    }

    /// The call that is refused though the page is open: written plainly. A page that was closed: tried to the end of the time,
    /// then an error, with nothing written. Neither changes the page's protection.
    #[test]
    fn a_refused_call_is_told_from_a_closed_page() {
        unsafe fn no(_: usize, _: u64) -> std::io::Result<()> {
            Err(std::io::Error::from_raw_os_error(5))
        }
        unsafe fn no_once(at: usize, value: u64) -> std::io::Result<()> {
            static ASKED: AtomicBool = AtomicBool::new(false);
            // SAFETY: the caller's.
            if ASKED.swap(true, Relaxed) { unsafe { windows_writes(at, value) } } else { Err(std::io::Error::from_raw_os_error(5)) }
        }
        unsafe fn no_but_the_eighth(_: usize, _: u64) -> std::io::Result<()> {
            static ASKED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let eighth = ASKED.fetch_add(1, Relaxed) + 1 == SLOT_REFUSALS;
            Err(std::io::Error::from_raw_os_error(if eighth { 998 } else { 5 }))
        }
        unsafe fn closed(_: usize, _: u64) -> std::io::Result<()> {
            Err(std::io::Error::from_raw_os_error(998))
        }
        // SAFETY: a page of the test's own, readable all the while; plain data.
        unsafe {
            let page = VirtualAlloc(std::ptr::null(), 0x1000, MEM_COMMIT | MEM_RESERVE, PAGE_READONLY) as usize;
            let protection = || {
                let mut info: windows_sys::Win32::System::Memory::MEMORY_BASIC_INFORMATION = std::mem::zeroed();
                VirtualQuery(page as *const c_void, &mut info, size_of_val(&info));
                info.Protect
            };
            let slot = || (page as *const u64).read_volatile();
            // (With no time left: these tries take none.)
            let mut until = Some(Instant::now());
            assert_eq!(put_in_slot(page, 7, &mut until, no).expect("written plainly"), SLOT_REFUSALS);
            assert_eq!((slot(), protection()), (7, PAGE_READONLY));
            let mut until = None;
            assert_eq!(put_in_slot(page, 6, &mut until, no_once).expect("by Windows"), 2);
            assert_eq!((slot(), protection(), until), (6, PAGE_READONLY, None));
            // Seven refusals, a closed page, and the count begins anew.
            assert_eq!(put_in_slot(page, 7, &mut None, no_but_the_eighth).expect("written plainly"), 2 * SLOT_REFUSALS);
            assert_eq!((slot(), protection()), (7, PAGE_READONLY));
            let began = Instant::now();
            let error = put_in_slot(page, 8, &mut Some(began + Duration::from_millis(50)), closed).expect_err("closed");
            assert!(error.raw_os_error() == Some(998) && began.elapsed() >= Duration::from_millis(50), "{error}");
            assert_eq!((slot(), protection()), (7, PAGE_READONLY));
            // What Windows itself says of a closed page, and a refusal where the page is closed too, are no refusal of the call.
            let error = windows_writes(page, 9).expect_err("read-only");
            assert!(!refused(&error, page), "{error:?}");
            assert!(!refused(&no(page, 9).unwrap_err(), page));
            let mut old = 0;
            VirtualProtect(page as *const c_void, 8, PAGE_READWRITE, &mut old);
            assert!(!refused(&error, page) && refused(&no(page, 9).unwrap_err(), page), "{error:?}");
            // Where the page cannot be opened either: an error.
            assert!(put_in_slot(0x1000, 7, &mut None, no).is_err());
        }
    }

    #[test]
    fn a_slot_written_keeps_its_pages_protection() {
        // SAFETY: a page of the test's own; plain data.
        unsafe {
            let page = VirtualAlloc(std::ptr::null(), 0x1000, MEM_COMMIT | MEM_RESERVE, PAGE_READONLY) as usize;
            assert_eq!(put_in_slot(page + 8, 7, &mut None, windows_writes).expect("written"), 1);
            let mut info: windows_sys::Win32::System::Memory::MEMORY_BASIC_INFORMATION = std::mem::zeroed();
            VirtualQuery(page as *const c_void, &mut info, size_of_val(&info));
            assert_eq!(info.Protect, PAGE_READONLY);
            let nothing = put_in_slot(0x1000, 7, &mut None, windows_writes);
            assert!(nothing.is_err_and(|e| e.raw_os_error().is_some()), "nothing there");
        }
    }
}
