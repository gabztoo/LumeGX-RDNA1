//! The title's render-target pool: the textures it draws into and writes by programs, placed at addresses of their own
//! in one reservation a group, of which those that never live at the same time share physical pages (0x142473E20 maps
//! them and makes every texture of the group, and only then the first view of one).
//!
//! | switch | what it does |
//! |---|---|
//! | `LGX_POOL_FIRST_USE=1` | a texture of the pool takes card memory at its first view, barrier, copy or upload, not when it is made |
//! | `LGX_TARGET_POOL=1` | the same, and the textures of a group share one piece of card memory |
//! | `LGX_TARGET_POOL_CHECK=1` | tells of every use of one that shares memory outside its life ([`check`]) |
//!
//! How memory is shared:
//! - At the first use of any of a group all are laid out at once. Two may overlap only where the title gave them a
//!   physical page in common: then it takes care itself that they never live at once. Two without one may be alive
//!   together. Sizes are the card's, so the layout is ours ([`packing`]), not the title's.
//! - A life starts with a barrier from the layout UNDEFINED. What it records is in `crate::rec::starts`. Until its first
//!   life a texture reads as zeros, as all of the memory is zeroed ahead of the first submission after the layout.
//! - A texture that shares memory has no part in the uploads and the zeroing of new images (`crate::tex::image`): those
//!   run ahead of a submission, whoever owns the memory then.
//! - The memory lasts as long as the last image in it. The title makes a new group in a new reservation.
//!
//! Memory of their own, as without the switch: the copy of the scene that the next frame's water reads
//! ([`read_next_frame`]), what the processor reads or writes, depth textures that programs write (they have twins),
//! multisampled ones, two at one address, those with no pages or none in common with another, those made after the
//! layout, and all of them where the pages cannot be asked for or the memory is not to be had.

pub(crate) mod check;
mod packing;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

use ash::vk;
use lgx_vk::queues::Shared;
use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DESC;

use crate::host::Host;
use crate::obj::once;
use crate::tex::CardImage;

const FIRST_USE: &str = "LGX_POOL_FIRST_USE";
const SHARED: &str = "LGX_TARGET_POOL";

const PAGE: u64 = 64 << 10;

const RENDER_TARGET: i32 = 1;
const DEPTH_STENCIL: i32 = 2;
const UNORDERED_ACCESS: i32 = 4;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether textures of the pool share memory. (In tests always: it matters only for addresses in a noted pool.)
pub(crate) fn shared() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    cfg!(test) || *ON.get_or_init(|| larp_core::switch::on(SHARED))
}

/// Whether textures of the pool take memory at their first use.
fn at_first_use() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    shared() || *ON.get_or_init(|| larp_core::switch::on(FIRST_USE))
}

/// Tells what physical pages are mapped in `[from, to)`: for each 64 KiB page its address and the page it shows, as two
/// numbers. False, with nothing listed, where it cannot say now.
pub type MappedPages = fn(from: usize, to: usize, out: &mut Vec<(usize, [usize; 2])>) -> bool;

static PAGES: OnceLock<MappedPages> = OnceLock::new();

/// The system layer gives the way to ask for the title's physical pages.
pub fn pages_from(pages: MappedPages) {
    let _ = PAGES.set(pages);
}

/// Whether a reservation with these labels is the title's render-target pool (0x145EB1FA0, their only user).
pub fn is_pool(kind: u32, flags: u64, protect: u32) -> bool {
    (kind, flags, protect) == (0x2040_2000, 0x23, 0x2404)
}

struct Member {
    at: u64,
    /// Title bytes.
    len: u64,
    img: Weak<CardImage>,
}

impl Member {
    fn is(&self, img: &Arc<CardImage>) -> bool {
        std::ptr::eq(self.img.as_ptr(), Arc::as_ptr(img))
    }
}

/// A reservation of the pool.
struct Group {
    base: u64,
    len: u64,
    members: Vec<Member>,
    laid: bool,
}

impl Group {
    fn holds(&self, at: u64) -> bool {
        at >= self.base && at < self.base + self.len
    }
}

/// Reservations noted and not yet in [`GROUPS`]: noted while the caller may hold locks of its own.
static NOTED: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());
/// Also what lets one thread alone give an image of the pool its memory.
static GROUPS: Mutex<Vec<Group>> = Mutex::new(Vec::new());

/// Members made once their group was laid out.
static LATE: AtomicU64 = AtomicU64::new(0);

/// The title reserved `[base, base + len)`: a new group if it is of the pool.
pub(super) fn reserved(base: u64, len: u64, kind: u32, flags: u64, protect: u32) {
    if at_first_use() && is_pool(kind, flags, protect) {
        lock(&NOTED).push((base, len));
    }
}

/// The title frees its reservation at `base`: whether that was of the pool. What was in it is the title's no more.
pub(super) fn freed(base: u64) -> bool {
    if !at_first_use() {
        return false;
    }
    let mut all = groups();
    let before = all.len();
    all.retain(|g| g.base != base);
    all.len() < before
}

/// Whether `at` is in the pool.
pub(crate) fn holds(at: u64) -> bool {
    at_first_use() && groups().iter().any(|g| g.holds(at))
}

fn groups() -> MutexGuard<'static, Vec<Group>> {
    let mut all = lock(&GROUPS);
    for (base, len) in lock(&NOTED).drain(..) {
        // (What was reserved there is gone.)
        all.retain(|g| base + len <= g.base || g.base + g.len <= base);
        all.push(Group { base, len, members: Vec::new(), laid: false });
    }
    all
}

/// Whether a texture of `desc` made at `at` is of the pool, and waits for its first use to take memory.
pub(crate) fn takes(desc: &D3D12_RESOURCE_DESC, at: u64) -> bool {
    let f = desc.Flags.0;
    at_first_use()
        && f & (RENDER_TARGET | DEPTH_STENCIL | UNORDERED_ACCESS) != 0
        // (These have twins, which are images of their own.)
        && f & (DEPTH_STENCIL | UNORDERED_ACCESS) != DEPTH_STENCIL | UNORDERED_ACCESS
        && groups().iter().any(|g| g.holds(at))
}

/// `img`, without memory yet, is the title's texture of `len` bytes at `at`.
pub(crate) fn member(img: &Arc<CardImage>, at: u64, len: u64) {
    let mut all = groups();
    let Some(g) = all.iter_mut().find(|g| g.holds(at)) else { return };
    if img.has_memory() || g.members.iter().any(|m| m.is(img)) {
        return;
    }
    if g.laid {
        LATE.fetch_add(1, Ordering::Relaxed);
        once!(info, "lgx mem: a texture was made in the render-target pool after its layout; it has memory of its own");
    }
    g.members.push(Member { at, len, img: Arc::downgrade(img) });
}

/// The first use of `img`: gives it its memory, and with it, where they share, all of its group. False if there is none.
pub(crate) fn seat(img: &Arc<CardImage>) -> bool {
    let mut all = groups();
    if img.has_memory() {
        return true;
    }
    if shared()
        && let Some(g) = all.iter_mut().find(|g| !g.laid && g.members.iter().any(|m| m.is(img)))
        && let Some(host) = crate::host::vk()
    {
        g.laid = true;
        lay_out(host, g);
    }
    img.has_memory() || img.take_own()
}

/// Gives `img` memory of its own: the title's processor writes it.
pub(crate) fn seat_alone(img: &Arc<CardImage>) -> bool {
    let _one = groups();
    img.has_memory() || img.take_own()
}

/// Card memory several images lie in, and a buffer over it.
pub(crate) struct Pool {
    memory: vk::DeviceMemory,
    buffer: vk::Buffer,
    pub size: u64,
    /// Its card address: descriptors of all images in it hold addresses in `[base, base + size)`.
    pub base: u64,
}

impl Pool {
    fn new(host: &Host, size: u64, ty: u32) -> Result<Arc<Pool>, String> {
        let d = &host.dev.raw;
        let usage = vk::BufferUsageFlags::TRANSFER_DST | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS;
        let e = |e: vk::Result| e.to_string();
        // SAFETY: plain creations on a live device; each is undone where a later one fails.
        unsafe {
            let buffer = d.create_buffer(&vk::BufferCreateInfo::default().size(size).usage(usage).shared(), None).map_err(e)?;
            let req = d.get_buffer_memory_requirements(buffer);
            let memory = if req.memory_type_bits & 1 << ty == 0 {
                Err("no buffer can lie in the images' memory".to_owned())
            } else {
                let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
                let info = vk::MemoryAllocateInfo::default().allocation_size(req.size.max(size)).memory_type_index(ty).push_next(&mut flags);
                lgx_vk::ledger::allocate(d, &host.dev.mem_props, &info, lgx_vk::ledger::Owner::Targets).map_err(e)
            };
            let memory = match memory {
                Ok(m) => m,
                Err(why) => {
                    d.destroy_buffer(buffer, None);
                    return Err(why);
                }
            };
            if let Err(why) = d.bind_buffer_memory(buffer, memory, 0) {
                d.destroy_buffer(buffer, None);
                lgx_vk::ledger::free(d, memory);
                return Err(why.to_string());
            }
            Ok(Arc::new(Pool { memory, buffer, size, base: host.dev.buffer_address(buffer) }))
        }
    }

    pub fn memory(&self) -> vk::DeviceMemory {
        self.memory
    }

    /// Records zeros into all of it. The caller has a barrier after.
    pub fn zero(&self, d: &ash::Device, cb: vk::CommandBuffer) {
        // SAFETY: a recording command buffer outside a pass; a live buffer.
        unsafe { d.cmd_fill_buffer(cb, self.buffer, 0, vk::WHOLE_SIZE, 0) };
    }
}

impl Drop for Pool {
    /// The last image in it is destroyed and the prologue that zeroed it has run: each of them holds it.
    fn drop(&mut self) {
        let Some(host) = crate::host::vk() else { return };
        // SAFETY: nothing on the card uses it any more.
        unsafe {
            host.dev.raw.destroy_buffer(self.buffer, None);
            lgx_vk::ledger::free(&host.dev.raw, self.memory);
        }
    }
}

/// The physical pages of `g`, by address. A mapping call may hold the table for a moment; none waits for us, as nothing
/// but [`GROUPS`] is held here.
fn mapped(g: &Group) -> Option<Vec<(usize, [usize; 2])>> {
    pages_shown(g.base, g.base + g.len)
}

/// The physical pages shown in `[from, to)`, by address; none where they cannot be told.
pub(super) fn pages_shown(from: u64, to: u64) -> Option<Vec<(usize, [usize; 2])>> {
    let ask = PAGES.get()?;
    let until = Instant::now() + Duration::from_millis(100);
    loop {
        let mut out = Vec::new();
        if ask(from as usize, to as usize, &mut out) {
            out.sort_unstable();
            return Some(out);
        }
        if Instant::now() >= until {
            return None;
        }
        std::thread::sleep(Duration::from_micros(200));
    }
}

/// Which of `descs` is the copy of the scene that the next frame's water reads. Its life in the title's own account ends
/// with its frame, and nothing says otherwise when the pool is laid out. But the title has one such texture:
/// R11G11B10_FLOAT, as large as the picture it renders, with a chain of smaller levels that programs write. Its others
/// of that format and size have one level, and those with a chain are smaller, or drawn to.
fn read_next_frame(descs: &[D3D12_RESOURCE_DESC]) -> Vec<bool> {
    let texels = |d: &D3D12_RESOURCE_DESC| d.Width * u64::from(d.Height);
    let chain = |d: &D3D12_RESOURCE_DESC| {
        // (A 2D texture of R11G11B10_FLOAT.)
        d.Dimension.0 == 3 && d.Format.0 == 26 && d.DepthOrArraySize == 1 && d.MipLevels > 1 && d.Flags.0 & (UNORDERED_ACCESS | RENDER_TARGET) == UNORDERED_ACCESS
    };
    let largest = descs.iter().filter(|d| chain(d)).map(texels).max();
    descs.iter().map(|d| chain(d) && Some(texels(d)) == largest).collect()
}

/// A member as it is laid out.
struct One {
    img: Arc<CardImage>,
    at: u64,
    len: u64,
    size: u64,
    alignment: u64,
    /// The memory type it wants; none where no image may share its memory.
    ty: Option<u32>,
    pages: Vec<[usize; 2]>,
}

/// Whether `[a.0, a.1)` and `[b.0, b.1)` meet.
fn meet(a: (u64, u64), b: (u64, u64)) -> bool {
    a.0 < b.1 && b.0 < a.1
}

/// Which of `ones` get memory of their own, and why.
fn apart(ones: &[One], ty: Option<u32>) -> Vec<Option<&'static str>> {
    let copies = read_next_frame(&ones.iter().map(|o| o.img.desc).collect::<Vec<_>>());
    let mut why: Vec<Option<&'static str>> = ones
        .iter()
        .zip(copies)
        .map(|(o, copy)| match () {
            () if o.pages.is_empty() => Some("no pages"),
            () if copy => Some("read by the next frame"),
            () if o.img.is_read_by_cpu() => Some("read by the processor"),
            () if o.img.desc.SampleDesc.Count > 1 => Some("multisampled"),
            () if o.ty.is_none() || o.ty != ty => Some("another kind of memory"),
            () => None,
        })
        .collect();
    let mut by_address: Vec<usize> = (0..ones.len()).collect();
    by_address.sort_unstable_by_key(|&i| ones[i].at);
    let mut last: Option<usize> = None;
    for i in by_address {
        if let Some(l) = last
            && ones[i].at < ones[l].at + ones[l].len
        {
            why[i] = why[i].or(Some("two at one address"));
            why[l] = why[l].or(Some("two at one address"));
        }
        // (The one that reaches furthest.)
        if last.is_none_or(|l| ones[i].at + ones[i].len > ones[l].at + ones[l].len) {
            last = Some(i);
        }
    }
    why
}

/// Which of `ones` have a physical page in common.
fn sharing(ones: &[One]) -> (Vec<Vec<bool>>, usize) {
    let mut by_page: HashMap<[usize; 2], Vec<usize>> = HashMap::new();
    for (i, o) in ones.iter().enumerate() {
        for &page in &o.pages {
            by_page.entry(page).or_default().push(i);
        }
    }
    let mut shares = vec![vec![false; ones.len()]; ones.len()];
    for there in by_page.values() {
        for &i in there {
            for &j in there {
                shares[i][j] |= i != j;
            }
        }
    }
    (shares, by_page.len())
}

/// Lays out the members of `g` that have no memory yet. Those left without a place take memory of their own at their
/// first use.
fn lay_out(host: &Host, g: &Group) {
    let from = Instant::now();
    let Some(pages) = mapped(g) else {
        tracing::warn!(at = format_args!("{:#x}", g.base), members = g.members.len(), "lgx mem: the title's pages cannot be asked for; its render targets have memory of their own");
        return;
    };
    let d = &host.dev.raw;
    let ones: Vec<One> = g
        .members
        .iter()
        .filter_map(|m| m.img.upgrade().filter(|i| !i.has_memory()).map(|img| (m, img)))
        .map(|(m, img)| {
            let first = pages.partition_point(|p| (p.0 as u64) < m.at & !(PAGE - 1));
            let mine = pages[first..].iter().take_while(|p| (p.0 as u64) < m.at + m.len).map(|p| p.1).collect();
            let mut alone = vk::MemoryDedicatedRequirements::default();
            let mut req = vk::MemoryRequirements2::default().push_next(&mut alone);
            // SAFETY: a query of a live image.
            unsafe { d.get_image_memory_requirements2(&vk::ImageMemoryRequirementsInfo2::default().image(img.image), &mut req) };
            let r = req.memory_requirements;
            let ty = if alone.requires_dedicated_allocation == vk::TRUE { None } else { host.dev.mem_type(r.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL) };
            One { img, at: m.at, len: m.len, size: r.size, alignment: r.alignment.max(1), ty, pages: mine }
        })
        .collect();
    let ty = ones.iter().find_map(|o| o.ty);
    let mut why = apart(&ones, ty);
    let (mut shares, title_pages) = sharing(&ones);
    packing::keep_apart(&mut shares, &why.iter().map(Option::is_some).collect::<Vec<_>>());
    for (why, with) in why.iter_mut().zip(&shares) {
        if why.is_none() && !with.contains(&true) {
            *why = Some("no page in common");
        }
    }
    let here: Vec<usize> = (0..ones.len()).filter(|&i| why[i].is_none()).collect();
    let items: Vec<packing::Item> = here.iter().map(|&i| packing::Item { size: ones[i].size, alignment: ones[i].alignment }).collect();
    let between: Vec<Vec<bool>> = here.iter().map(|&i| here.iter().map(|&j| shares[i][j]).collect()).collect();
    let packed = packing::pack(&items, &between).filter(|p| p.top > 0);
    let mut kept: BTreeMap<&'static str, (u32, u64)> = BTreeMap::new();
    for (o, why) in ones.iter().zip(&why) {
        if let Some(why) = why {
            let k = kept.entry(*why).or_default();
            *k = (k.0 + 1, k.1 + o.size);
        }
    }
    let kept: Vec<String> = kept.iter().map(|(why, (n, bytes))| format!("{why}: {n}, {} MiB", bytes >> 20)).collect();
    let mut offsets: Vec<Option<u64>> = vec![None; ones.len()];
    let mut laid = 0;
    if let (Some(packed), Some(ty)) = (&packed, ty) {
        match Pool::new(host, packed.top.next_multiple_of(PAGE), ty) {
            Ok(pool) => {
                laid = pool.size;
                // (Ahead of the first image in it: from then on another thread may record with it and submit.)
                crate::tex::image::zero_first(pool.clone());
                let span = |k: usize| (packed.offsets[k], packed.offsets[k] + items[k].size);
                let with = |k: usize| (0..here.len()).filter(|&j| j != k && meet(span(k), span(j))).collect::<Vec<_>>();
                for (k, &i) in here.iter().enumerate() {
                    let partners = with(k);
                    offsets[i] = Some(packed.offsets[k]);
                    if check::on() {
                        check::laid(&ones[i].img, ones[i].at, partners.iter().map(|&j| &*ones[here[j]].img));
                    }
                    ones[i].img.sit(&pool, packed.offsets[k], !partners.is_empty());
                }
            }
            Err(error) => tracing::warn!(%error, mib = packed.top >> 20, "lgx mem: no memory for the render targets to share; each has its own"),
        }
    }
    let own = |of: &dyn Fn(usize) -> bool| (0..ones.len()).filter(|&i| of(i)).map(|i| ones[i].size).sum::<u64>() >> 20;
    tracing::info!(
        at = format_args!("{:#x}", g.base),
        members = ones.len(),
        each_own_mib = own(&|_| true),
        sharing = if laid > 0 { here.len() } else { 0 },
        of_mib = own(&|i| why[i].is_none()),
        share_mib = laid >> 20,
        largest_first_mib = packed.as_ref().map_or(0, |p| p.largest_first >> 20),
        title_mib = (title_pages as u64 * PAGE) >> 20,
        apart_mib = own(&|i| why[i].is_some()),
        apart = %kept.join("; "),
        ms = from.elapsed().as_millis() as u64,
        "lgx mem: the title's render targets laid out"
    );
    if check::on() {
        tell_members(&ones, &offsets);
    }
}

const MEMBER_LINE: &str = "pool member: ";

/// A line for each member: what it takes to pack them again offline (`packing`'s tests).
fn tell_members(ones: &[One], offsets: &[Option<u64>]) {
    let mut names: Vec<[usize; 2]> = ones.iter().flat_map(|o| o.pages.iter().copied()).collect();
    names.sort_unstable();
    names.dedup();
    for (o, at) in ones.iter().zip(offsets).filter(|(o, _)| !o.pages.is_empty()) {
        let d = &o.img.desc;
        let pages = runs(o.pages.iter().filter_map(|p| names.binary_search(p).ok()));
        tracing::info!(
            "target {MEMBER_LINE}{}x{}x{} dim {} mips {} f{} flags {:#x} samples {} host {} on {} title {} heap 0 at {} pages {pages} address {:#x}",
            d.Width,
            d.Height,
            d.DepthOrArraySize,
            d.Dimension.0,
            d.MipLevels,
            d.Format.0,
            d.Flags.0,
            d.SampleDesc.Count,
            o.size,
            o.alignment,
            o.len,
            at.map_or(-1, |at| at as i64),
            o.at,
        );
    }
}

/// Numbers as runs, `a-b` or `a`, with commas.
fn runs(numbers: impl Iterator<Item = usize>) -> String {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for n in numbers {
        match out.last_mut() {
            Some(run) if run.1 + 1 == n => run.1 = n,
            _ => out.push((n, n)),
        }
    }
    out.iter().map(|&(a, b)| if a == b { a.to_string() } else { format!("{a}-{b}") }).collect::<Vec<_>>().join(",")
}

/// The pool's part of the memory report.
pub(super) fn report() {
    if !at_first_use() {
        return;
    }
    let (mut members, mut unused, mut bytes) = (0u32, 0u32, 0u64);
    // (Upgraded images are let go after the lock.)
    let all: Vec<Arc<CardImage>> = groups().iter().flat_map(|g| &g.members).filter_map(|m| m.img.upgrade()).collect();
    for img in &all {
        members += 1;
        if !img.has_memory() {
            (unused, bytes) = (unused + 1, bytes + img.card_bytes);
        }
    }
    tracing::info!(members, without_memory = unused, without_memory_mib = bytes >> 20, after_layout = LATE.load(Ordering::Relaxed), "lgx mem: the title's render-target pool");
    check::report();
}
