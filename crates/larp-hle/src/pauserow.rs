//! A row of the layer's own in the title's pause menu (Start): choosing it
//! opens the layer's settings (`crate::settings`, the ones `F10` shows).
//!
//! After PengVIn's `pengvin_menu` (`apps/pengvin/src/pengvin_menu/menu.rs`
//! and `hook.rs`, GPL-3.0), the row alone, written anew for this layer:
//!
//! - **The row.** When the pause page is attached to the UI tree
//!   (`fwuiPage`'s vtable slot 26), the sidebar's grid is searched for the
//!   title's Settings row, which is deep-cloned with the title's own
//!   functions and put in the grid right below it. The ids of the clone's
//!   nodes are changed, so the title tells the two rows apart.
//! - **Its icon.** The clone's two images (the icon in focus and out of it)
//!   are given the layer's own ([`crate::pauseicon`]).
//! - **Its label.** The title writes a row's text again whenever it draws it
//!   anew, so `fwuiText::ApplyText` is detoured and the clone's text node is
//!   given [`LABEL`] every time.
//! - **Choosing it.** The clone's accept behaviour carries the flow event the
//!   Settings row triggers; it is given an event of ours, which the detour of
//!   the title's flow trigger takes. The settings then open as a page of the
//!   title's own Settings screen ([`crate::pausepage`]); where that page
//!   cannot be had, the event becomes [`crate::settings::ask_open`] and the
//!   title is told it was handled.
//! - **The grid's children.** The grid's child array belongs to the page's
//!   resource. Where it has no room for one more, the children are moved to
//!   an array of ours for as long as the grid lives, and the grid's destructor
//!   (its vtable slot 0) is given the title's array back first: the clone is
//!   not in that one and is not destroyed with the grid (one row leaked per
//!   pause menu opened, as in PengVIn; the log says when this is the case).
//!
//! Build 1.0.2.1 only: every function and vtable slot is compared with the
//! image before anything is written, and another build gets no row.
//! `LARP_PAUSE_ROW=0` leaves the pause menu as it is.

use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// The row's text, as the title's UI takes it: UTF-8, NUL-terminated.
const LABEL: &std::ffi::CStr = c"LumeGX";

// ---- The title's UI (build 1.0.2.1) ----

/// `fwuiPage`'s vtable, its `OnAttachToTree` (slot 26) and that function.
const VT_PAGE: usize = 0x061a_1ac0;
const SLOT_PAGE_ATTACH: usize = 26;
const PAGE_ATTACH: usize = 0x0594_9b30;
/// `fwuiGrid`'s vtable and its destructor (slot 0; `rcx` the grid, `edx` the flags).
const VT_GRID: usize = 0x0631_ad00;
const SLOT_GRID_DTOR: usize = 0;
const GRID_DTOR: usize = 0x022c_c910;
/// `fwuiListItem`'s vtable and its `GetParStructure` (slot 2).
const VT_LIST_ITEM: usize = 0x0631_0470;
const SLOT_PAR_STRUCTURE: usize = 2;
const LIST_ITEM_PAR_STRUCTURE: usize = 0x0067_ee90;
pub(crate) const VT_TEXT: usize = 0x061a_2c90;
/// The vtable of a row's behaviour components (accept among them).
const VT_BEHAVIOR: usize = 0x061b_ed90;

/// `fwuiText::ApplyText(node, display, text, dirty)`.
const APPLY_TEXT: usize = 0x01f6_9aa0;
const APPLY_TEXT_PROLOGUE: [u8; 8] = [0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28];
/// The flow trigger: `(hash*, context, flags) -> handled`; it does nothing unless `flags & 0x48`.
const TRIGGER_FLOW: usize = 0x0230_bb90;
const TRIGGER_FLOW_PROLOGUE: [u8; 6] = [0x56, 0x57, 0x48, 0x83, 0xec, 0x28];
const FLOW_ACCEPTS: u32 = 0x48;
/// `(source, par structure, out clone, allocator) -> ok`.
const DEEP_CLONE: usize = 0x019d_49e0;
const DEEP_CLONE_PROLOGUE: [u8; 8] = [0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x49, 0x8b];
const POST_CLONE_INIT: usize = 0x0195_c2c0;
const POST_CLONE_INIT_PROLOGUE: [u8; 8] = [0x56, 0x48, 0x83, 0xec, 0x50, 0x48, 0x8d, 0x54];
/// `(node, visible)`: returns at once when the node already is as asked.
pub(crate) const SET_VISIBLE: usize = 0x00b8_44a0;
const SET_VISIBLE_PROLOGUE: [u8; 8] = [0x56, 0x48, 0x83, 0xec, 0x20, 0x38, 0x91, 0x54];
/// `(parent, child, index) -> ok`.
const INSERT_CHILD: usize = 0x0199_8580;
const INSERT_CHILD_PROLOGUE: [u8; 8] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53];
/// The title's allocator scope (`push(guard*, 0)`, `pop(guard[0])`) and its allocation (`(align, bytes)`).
const PUSH_ALLOCATOR: usize = 0x04fc_9930;
const PUSH_ALLOCATOR_PROLOGUE: [u8; 8] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x8b];
const POP_ALLOCATOR: usize = 0x04fd_9d80;
const POP_ALLOCATOR_PROLOGUE: [u8; 8] = [0x56, 0x48, 0x83, 0xec, 0x20, 0x8b, 0x05, 0xa1];
const ALLOCATE: usize = 0x04d9_c140;
const ALLOCATE_PROLOGUE: [u8; 8] = [0x48, 0x89, 0xc8, 0x48, 0x89, 0xd1, 0x48, 0x89];
/// The pointer to the UI's allocator, which clones are made in.
const UI_ALLOCATOR: usize = 0x0697_35f0;

/// A node: its parent, its components and its id; on a container also its children (capacity, count, array).
pub(crate) const NODE_PARENT: usize = 0x70;
const NODE_COMPONENTS: usize = 0x78;
const NODE_ID: usize = 0x80;
const NODE_CHILD_CAPACITY: usize = 0x168;
pub(crate) const NODE_CHILD_COUNT: usize = 0x16c;
pub(crate) const NODE_CHILDREN: usize = 0x170;
/// A behaviour component: which behaviour it is, and the flow event it triggers.
const BEHAVIOR_KIND: usize = 0x38;
const BEHAVIOR_EVENT: usize = 0x78;
const BEHAVIOR_ACCEPT: u32 = 0xc427_433c;

/// The pause menu: its page, the sidebar's grid and the Settings row in it. The low half of each is the pause
/// menu's own hash.
const PAUSE_HASH: u32 = 0x770f_1a11;
const PAUSE_PAGE_ID: u64 = 0xf513_ba6d_770f_1a11;
const PAUSE_GRID_ID: u64 = 0x10e9_604e_770f_1a11;
const SETTINGS_ROW_ID: u64 = 0xb662_fc4e_770f_1a11;

/// The flow event the title's Settings row triggers.
const SETTINGS_EVENT: u32 = 0x0fd0_408d;
/// Our row: the flow event its accept triggers, and what the high half of its nodes' ids is changed by (`LUME`).
const ROW_EVENT: u32 = 0x4c55_4d45;
const ROW_ID_CHANGE: u32 = 0x4c55_4d45;
const ROW_ID: u64 = own_id(SETTINGS_ROW_ID);

/// The id a node of the clone gets for the id it was cloned with.
const fn own_id(id: u64) -> u64 {
    id ^ ((ROW_ID_CHANGE as u64) << 32)
}

static ON: LazyLock<bool> =
    LazyLock::new(|| std::env::var("LARP_PAUSE_ROW").map_or(true, |v| !matches!(v.trim(), "0" | "off" | "false" | "no")));

static BASE: AtomicUsize = AtomicUsize::new(0);
static PAGE_ATTACH_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static GRID_DTOR_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static APPLY_TEXT_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static TRIGGER_FLOW_ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// The grid our row is in, and the row's text node (0 for none).
static ROW_GRID: AtomicUsize = AtomicUsize::new(0);
static ROW_TEXT: AtomicUsize = AtomicUsize::new(0);
/// A grid whose children are in an array of ours, and the title's array to give back: its pointer, capacity and
/// count.
static GROWN_GRID: AtomicUsize = AtomicUsize::new(0);
static GROWN_ARRAY: AtomicUsize = AtomicUsize::new(0);
static GROWN_CAPACITY: AtomicU32 = AtomicU32::new(0);
static GROWN_COUNT: AtomicU32 = AtomicU32::new(0);
/// The row could not be made as expected once: not tried again in this run (each try leaves a clone behind).
static GIVEN_UP: AtomicBool = AtomicBool::new(false);
/// The first row of the run is logged, and the first time it is chosen.
static LOGGED_ROW: AtomicBool = AtomicBool::new(false);
static LOGGED_CHOICE: AtomicBool = AtomicBool::new(false);

// ---- Reading the title's nodes ----

/// `N` bytes at `at`, or `None` where they cannot be read. Through the system, so a pointer that is not one is an
/// error and not a fault: used on the page's nodes when the pause menu opens, never per frame.
pub(crate) fn peek<const N: usize>(at: usize) -> Option<[u8; N]> {
    if at < 0x1_0000 || at >> 47 != 0 {
        return None;
    }
    let mut out = [0u8; N];
    let mut read = 0usize;
    // SAFETY: the system checks the range; `out` holds `N` bytes.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, out.as_mut_ptr().cast(), N, &mut read) };
    (ok != 0 && read == N).then_some(out)
}

/// Up to `most` bytes at `at`, as far as they can be read: a text of the title's may end before its page does.
pub(crate) fn peek_bytes(at: usize, most: usize) -> Option<Vec<u8>> {
    if at < 0x1_0000 || at >> 47 != 0 || most == 0 {
        return None;
    }
    let read = |at: usize, len: usize| {
        let mut out = vec![0u8; len];
        let mut read = 0usize;
        // SAFETY: the system checks the range; `out` holds `len` bytes.
        let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, out.as_mut_ptr().cast(), len, &mut read) };
        (ok != 0 && read == len).then_some(out)
    };
    let first = most.min(0x1000 - (at & 0xfff));
    let mut out = read(at, first)?;
    if first < most
        && !out.contains(&0)
        && let Some(rest) = read(at + first, most - first)
    {
        out.extend_from_slice(&rest);
    }
    Some(out)
}

pub(crate) fn read64(at: usize) -> Option<usize> {
    peek::<8>(at).map(|b| u64::from_le_bytes(b) as usize)
}

pub(crate) fn read32(at: usize) -> Option<u32> {
    peek::<4>(at).map(u32::from_le_bytes)
}

/// Whether `node` is an object of the class whose vtable is at `vtable` in the image at `base`.
fn is_a(base: usize, node: usize, vtable: usize) -> bool {
    read64(node) == Some(base + vtable)
}

fn child_slot(node: usize, i: usize) -> Option<usize> {
    let count = read32(node + NODE_CHILD_COUNT)? as usize;
    let array = read64(node + NODE_CHILDREN)?;
    if i >= count || count > 64 || array < 0x1_0000 {
        return None;
    }
    read64(array + i * 8).filter(|&child| child >= 0x1_0000)
}

/// The children of an attached `node`, with their slots: those that name it as their parent. Only a container
/// has a child array where this reads one (a text node has a pointer there, whose high half would read as a
/// count), and attaching a child writes its parent into it, which nothing reached by mistake carries.
fn children(node: usize) -> Vec<(usize, usize)> {
    let count = read32(node + NODE_CHILD_COUNT).unwrap_or(0) as usize;
    (0..count.min(64))
        .filter_map(|i| child_slot(node, i).map(|child| (i, child)))
        .filter(|&(_, child)| read64(child + NODE_PARENT) == Some(node))
        .collect()
}

/// The first node under `root` (itself included, depth first) of the class at `vtable`, with the id `id` where
/// one is asked for (0 for any). At most 512 nodes are looked at.
fn find_node(base: usize, root: usize, vtable: usize, id: u64, depth: usize, visited: &mut usize) -> Option<usize> {
    if root < 0x1_0000 || *visited >= 512 {
        return None;
    }
    *visited += 1;
    if is_a(base, root, vtable) && (id == 0 || read64(root + NODE_ID) == Some(id as usize)) {
        return Some(root);
    }
    if depth == 0 {
        return None;
    }
    children(root).into_iter().find_map(|(_, child)| find_node(base, child, vtable, id, depth - 1, visited))
}

/// Visits `clone` in step with `source`, the attached row it was cloned from. A fresh clone's children do not
/// name it as their parent yet (that is written on attach), so which of its slots are children is taken from the
/// source's, and each node of the clone must be of its source node's class.
fn walk_clone(source: usize, clone: usize, depth: usize, visit: &mut impl FnMut(usize, usize)) {
    if depth > 8 {
        return;
    }
    visit(source, clone);
    for (i, source_child) in children(source) {
        if let Some(child) = child_slot(clone, i)
            && read64(child).is_some_and(|vtable| Some(vtable) == read64(source_child))
        {
            walk_clone(source_child, child, depth + 1, visit);
        }
    }
}

/// The accept behaviour among a row's components.
fn accept_behavior(base: usize, row: usize) -> Option<usize> {
    let bag = read64(row + NODE_COMPONENTS).filter(|&bag| bag >= 0x1_0000)?;
    let array = read64(bag).filter(|&array| array >= 0x1_0000)?;
    let count = (read32(bag + 8)? & 0xffff) as usize;
    if count == 0 || count > 32 {
        return None;
    }
    (0..count).filter_map(|i| read64(array + i * 8)).find(|&component| {
        is_a(base, component, VT_BEHAVIOR) && read32(component + BEHAVIOR_KIND) == Some(BEHAVIOR_ACCEPT)
    })
}

// ---- The row ----

/// The grid's rows as found: where the Settings row is, and whether our row is there already.
#[derive(Debug, Default, PartialEq)]
struct Rows {
    settings: Option<(usize, usize)>,
    ours: bool,
}

fn rows(base: usize, grid: usize) -> Option<Rows> {
    let count = read32(grid + NODE_CHILD_COUNT)? as usize;
    let array = read64(grid + NODE_CHILDREN)?;
    if count == 0 || count > 32 || array < 0x1_0000 {
        return None;
    }
    let mut found = Rows::default();
    for i in 0..count {
        let Some(item) = read64(array + i * 8) else { continue };
        if !is_a(base, item, VT_LIST_ITEM) {
            continue;
        }
        match read64(item + NODE_ID).map(|id| id as u64) {
            Some(SETTINGS_ROW_ID) => found.settings = Some((i, item)),
            Some(ROW_ID) => found.ours = true,
            _ => {}
        }
    }
    Some(found)
}

/// Moves the grid's children into an array of ours with room for one more, where the title's has none, and
/// remembers the title's for [`grid_destroyed`]. False where the row cannot be given room.
///
/// # Safety
/// `grid` is the live pause grid, on the thread that owns the UI tree; the title's functions are those of
/// build 1.0.2.1 (compared at install).
unsafe fn make_room(base: usize, grid: usize) -> bool {
    let capacity = read32(grid + NODE_CHILD_CAPACITY).unwrap_or(0);
    let count = read32(grid + NODE_CHILD_COUNT).unwrap_or(0);
    let array = read64(grid + NODE_CHILDREN).unwrap_or(0);
    if count < capacity {
        return true;
    }
    // One grid's array is remembered at a time: a second one is left as it is, without our row.
    if count == 0 || array < 0x1_0000 || GROWN_GRID.load(Ordering::Acquire) != 0 {
        return false;
    }
    let new_capacity = (count + 4).max(16);
    // SAFETY: the title's allocator scope and allocation, as its own code pairs them (PengVIn's `menu.rs`).
    let new_array = unsafe {
        let push: unsafe extern "C" fn(*mut usize, u32) = std::mem::transmute(base + PUSH_ALLOCATOR);
        let allocate: unsafe extern "C" fn(usize, usize) -> usize = std::mem::transmute(base + ALLOCATE);
        let pop: unsafe extern "C" fn(usize) = std::mem::transmute(base + POP_ALLOCATOR);
        let mut guard = [0usize; 4];
        push(guard.as_mut_ptr(), 0);
        let new_array = allocate(8, new_capacity as usize * 8);
        pop(guard[0]);
        new_array
    };
    if new_array < 0x1_0000 {
        return false;
    }
    GROWN_ARRAY.store(array, Ordering::Release);
    GROWN_CAPACITY.store(capacity, Ordering::Release);
    GROWN_COUNT.store(count, Ordering::Release);
    GROWN_GRID.store(grid, Ordering::Release);
    // SAFETY: `count` pointers read just above from the grid's own array into `new_capacity` of ours; then the
    // grid's array and capacity, which only this thread touches.
    unsafe {
        std::ptr::copy_nonoverlapping(array as *const usize, new_array as *mut usize, count as usize);
        ((grid + NODE_CHILDREN) as *mut usize).write_unaligned(new_array);
        ((grid + NODE_CHILD_CAPACITY) as *mut u32).write_unaligned(new_capacity);
    }
    tracing::debug!(
        grid = format_args!("{grid:#x}"),
        count,
        capacity,
        new_capacity,
        "pause menu: the grid's rows moved to an array with room for ours"
    );
    true
}

/// Puts our row below the title's Settings row of the pause page just attached.
///
/// # Safety
/// `page` is the pause page, attached, on the thread that owns the UI tree; the title's functions are those of
/// build 1.0.2.1 (compared at install).
unsafe fn add_row(base: usize, page: usize) {
    if GIVEN_UP.load(Ordering::Relaxed) {
        return;
    }
    let give_up = |why: &str| {
        GIVEN_UP.store(true, Ordering::Relaxed);
        tracing::warn!("pause menu: no row of ours ({why})");
    };
    let mut visited = 0;
    let Some(grid) = find_node(base, page, VT_GRID, PAUSE_GRID_ID, 10, &mut visited) else {
        return give_up("the sidebar's grid is not where it was expected");
    };
    let Some(found) = rows(base, grid) else {
        return give_up("the sidebar's rows are not as expected");
    };
    if found.ours {
        return;
    }
    let Some((settings_at, settings)) = found.settings else {
        return give_up("the Settings row is not in the sidebar");
    };
    let mut visited = 0;
    let Some(settings_text) = find_node(base, settings, VT_TEXT, 0, 8, &mut visited) else {
        return give_up("the Settings row has no text");
    };
    let Some(settings_accept) = accept_behavior(base, settings) else {
        return give_up("the Settings row has no accept behaviour");
    };
    let Some(allocator) = read64(base + UI_ALLOCATOR).filter(|&a| a >= 0x1_0000) else {
        return;
    };
    // SAFETY: the list item's own `GetParStructure`, compared at install, on a live list item.
    let structure = unsafe {
        let par_structure: unsafe extern "C" fn(usize) -> usize = std::mem::transmute(base + LIST_ITEM_PAR_STRUCTURE);
        par_structure(settings)
    };
    if structure == 0 {
        return give_up("the Settings row has no structure to clone by");
    }
    // SAFETY: the caller's promise.
    if !unsafe { make_room(base, grid) } {
        tracing::debug!("pause menu: no room for our row in this grid");
        return;
    }

    let mut clone = 0usize;
    // SAFETY: the title's own clone of a live row, by the row's structure, in the UI's allocator; then the
    // initialisation the title runs on a clone.
    unsafe {
        let deep_clone: unsafe extern "C" fn(usize, usize, *mut usize, usize) -> u8 =
            std::mem::transmute(base + DEEP_CLONE);
        deep_clone(settings, structure, &mut clone, allocator);
        if clone < 0x1_0000 || clone == settings {
            return give_up("the Settings row could not be cloned");
        }
        let post_clone_init: unsafe extern "C" fn(usize) = std::mem::transmute(base + POST_CLONE_INIT);
        post_clone_init(clone);
    }

    // The clone's ids, so that it is a row of its own, its text node and its images (the icon, as shown
    // in focus and out of it).
    let mut text = 0usize;
    let mut images = Vec::new();
    walk_clone(settings, clone, 0, &mut |source, node| {
        if source == settings_text {
            text = node;
        }
        if is_a(base, node, crate::pauseicon::VT_IMAGE) {
            images.push((node, read32(node + crate::pauseicon::NODE_VISIBLE).is_some_and(|shown| shown & 0xff != 0)));
        }
        if let Some(id) = read64(node + NODE_ID).map(|id| id as u64)
            && id as u32 == PAUSE_HASH
        {
            // SAFETY: a node of the clone, reached through the slots its source row's children hold and of
            // its source node's class; its id was read just above.
            unsafe { ((node + NODE_ID) as *mut u64).write_unaligned(own_id(id)) };
        }
    });
    // A behaviour the clone shares with its source is not ours to change: the Settings row would open our menu.
    let accept = accept_behavior(base, clone).filter(|&accept| accept != settings_accept);
    let (Some(accept), true) = (accept, text != 0 && text != settings_text) else {
        // Left out of the tree: as a row it would read "Settings" or open the title's settings.
        return give_up("the clone of the Settings row is not as expected");
    };
    // SAFETY: the clone's accept behaviour, found by its vtable and kind; its event is a 32-bit hash.
    unsafe { ((accept + BEHAVIOR_EVENT) as *mut u32).write_unaligned(ROW_EVENT) };

    // Before the row is in the tree: the title may write its text and draw its icon as it attaches it.
    crate::pauseicon::set(&images);
    ROW_TEXT.store(text, Ordering::Release);
    ROW_GRID.store(grid, Ordering::Release);
    // SAFETY: the title's own setter and insertion, on the clone and the live grid.
    let inserted = unsafe {
        let set_visible: unsafe extern "C" fn(usize, u8) = std::mem::transmute(base + SET_VISIBLE);
        set_visible(clone, 1);
        let insert_child: unsafe extern "C" fn(usize, usize, i32) -> u8 = std::mem::transmute(base + INSERT_CHILD);
        insert_child(grid, clone, (settings_at + 1) as i32)
    };
    let leaks = GROWN_GRID.load(Ordering::Acquire) == grid;
    if !LOGGED_ROW.swap(true, Ordering::Relaxed) {
        tracing::info!(
            inserted,
            at = settings_at + 1,
            rows = read32(grid + NODE_CHILD_COUNT).unwrap_or(0),
            images = ?images.iter().map(|image| image.1).collect::<Vec<_>>(),
            leaks,
            "pause menu: a row of ours below Settings opens the settings menu (F10)"
        );
    }
}

// ---- The hooks ----

/// `fwuiPage::OnAttachToTree`: after the title's own, the pause page gets our row.
unsafe extern "C" fn page_attached(page: usize) {
    // SAFETY: the function the slot held, stored before the slot was written.
    unsafe {
        let original: unsafe extern "C" fn(usize) = std::mem::transmute(PAGE_ATTACH_ORIGINAL.load(Ordering::Acquire));
        original(page);
    }
    if read64(page + NODE_ID) != Some(PAUSE_PAGE_ID as usize) {
        return;
    }
    let base = BASE.load(Ordering::Acquire);
    // SAFETY: the pause page, attached by the call above, on the thread that attached it.
    let _ = std::panic::catch_unwind(|| unsafe { add_row(base, page) });
}

/// `fwuiGrid`'s destructor: first the grid gets the title's child array back, and our row is forgotten.
unsafe extern "C" fn grid_destroyed(grid: usize, flags: u32) -> usize {
    if grid != 0 {
        if GROWN_GRID.compare_exchange(grid, 0, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            let array = GROWN_ARRAY.swap(0, Ordering::AcqRel);
            let capacity = GROWN_CAPACITY.swap(0, Ordering::AcqRel);
            let count = GROWN_COUNT.swap(0, Ordering::AcqRel);
            if array >= 0x1_0000 && count > 0 {
                // SAFETY: the grid being destroyed, on the thread destroying it: its child array as the title
                // made it, which is what its destructor frees.
                unsafe {
                    ((grid + NODE_CHILDREN) as *mut usize).write_unaligned(array);
                    ((grid + NODE_CHILD_COUNT) as *mut u32).write_unaligned(count);
                    ((grid + NODE_CHILD_CAPACITY) as *mut u32).write_unaligned(capacity);
                }
            }
        }
        if ROW_GRID.compare_exchange(grid, 0, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            ROW_TEXT.store(0, Ordering::Release);
            crate::pauseicon::set(&[]);
        }
    }
    // SAFETY: the function the slot held, stored before the slot was written.
    unsafe {
        let original: unsafe extern "C" fn(usize, u32) -> usize =
            std::mem::transmute(GRID_DTOR_ORIGINAL.load(Ordering::Acquire));
        original(grid, flags)
    }
}

/// `fwuiText::ApplyText`: our row's text node gets our label, whatever the title wrote; and while the Settings
/// screen is our page, a stepper's number gets its value's name (`crate::pausepage`).
unsafe extern "C" fn text_applied(node: usize, display: usize, text: usize, dirty: u32) {
    let text = if node != 0 && node == ROW_TEXT.load(Ordering::Acquire) {
        LABEL.as_ptr() as usize
    } else {
        crate::pausepage::text_for(node, text).unwrap_or(text)
    };
    // SAFETY: the function as it was (`larp_loader::detour`), with its own arguments but the text.
    unsafe {
        let original: unsafe extern "C" fn(usize, usize, usize, u32) =
            std::mem::transmute(APPLY_TEXT_ORIGINAL.load(Ordering::Acquire));
        original(node, display, text, dirty);
    }
}

/// The flow trigger: our row's event opens the layer's settings and is the title's no further. They open as a
/// page of the title's Settings screen (`crate::pausepage`): the title is given its own Settings event, with the
/// page told first that the screen is ours. Where the page cannot be had, the settings menu opens instead.
unsafe extern "C" fn flow_triggered(hash: *const u32, context: usize, flags: u32) -> u32 {
    // SAFETY: the function as it was (`larp_loader::detour`).
    let original: unsafe extern "C" fn(*const u32, usize, u32) -> u32 =
        unsafe { std::mem::transmute(TRIGGER_FLOW_ORIGINAL.load(Ordering::Acquire)) };
    // SAFETY: the title's own argument, read as the function reads it.
    let event = if hash.is_null() || flags & FLOW_ACCEPTS == 0 { None } else { Some(unsafe { hash.read_unaligned() }) };
    if event == Some(ROW_EVENT) {
        let first = !LOGGED_CHOICE.swap(true, Ordering::Relaxed);
        if crate::pausepage::enter() {
            // SAFETY: the title's own context and flags, with its own Settings event.
            let taken = unsafe { original(&SETTINGS_EVENT, context, flags) };
            if taken != 0 {
                if first {
                    tracing::info!("pause menu: our row chosen: the settings open as a page of the title's Settings");
                }
                return taken;
            }
            crate::pausepage::cancel();
        }
        if first {
            tracing::info!("pause menu: our row chosen: the settings menu opens");
        }
        crate::settings::ask_open();
        return 1;
    }
    if event == Some(SETTINGS_EVENT) {
        crate::pausepage::settings_chosen();
    }
    // SAFETY: the title's own arguments.
    unsafe { original(hash, context, flags) }
}

/// Points a vtable slot that holds `expected` at `hook`, with `expected` in `original` first.
///
/// # Safety
/// `slot` is a vtable slot in the mapped image, `hook` has the signature of the function it holds, and no
/// thread calls through the slot yet.
pub(crate) unsafe fn hook_slot(slot: usize, expected: usize, hook: usize, original: &AtomicUsize) -> bool {
    // SAFETY: mapped, by contract; made writable for the write and given its protection back.
    unsafe {
        if (slot as *const usize).read_unaligned() != expected {
            return false;
        }
        original.store(expected, Ordering::Release);
        let mut before = 0u32;
        if VirtualProtect(slot as *const _, 8, PAGE_READWRITE, &mut before) == 0 {
            return false;
        }
        (slot as *mut usize).write_unaligned(hook);
        VirtualProtect(slot as *const _, 8, before, &mut before);
    }
    true
}

/// Places the pause menu row's hooks when the image is build 1.0.2.1.
///
/// # Safety
/// `base` is the mapped, relocated title image and no title thread runs yet. Every function's first bytes and
/// every vtable slot are compared inside the image first, so another build gets no hook.
pub unsafe fn install(base: usize) {
    if !*ON {
        tracing::info!("pause menu: no row of ours (LARP_PAUSE_ROW)");
        return;
    }
    let size = crate::runtime::image_size(base);
    let same = |rva: usize, bytes: &[u8]| {
        rva.saturating_add(bytes.len()) <= size
            // SAFETY: inside the mapped image, whose headers gave its size.
            && unsafe { std::slice::from_raw_parts((base + rva) as *const u8, bytes.len()) } == bytes
    };
    let slot_holds = |vtable: usize, slot: usize, function: usize| {
        let at = vtable + slot * 8;
        // SAFETY: inside the mapped image (checked first).
        at.saturating_add(8) <= size && unsafe { ((base + at) as *const usize).read_unaligned() } == base + function
    };
    let ours = same(APPLY_TEXT, &APPLY_TEXT_PROLOGUE)
        && same(TRIGGER_FLOW, &TRIGGER_FLOW_PROLOGUE)
        && same(DEEP_CLONE, &DEEP_CLONE_PROLOGUE)
        && same(POST_CLONE_INIT, &POST_CLONE_INIT_PROLOGUE)
        && same(SET_VISIBLE, &SET_VISIBLE_PROLOGUE)
        && same(INSERT_CHILD, &INSERT_CHILD_PROLOGUE)
        && same(PUSH_ALLOCATOR, &PUSH_ALLOCATOR_PROLOGUE)
        && same(POP_ALLOCATOR, &POP_ALLOCATOR_PROLOGUE)
        && same(ALLOCATE, &ALLOCATE_PROLOGUE)
        && slot_holds(VT_PAGE, SLOT_PAGE_ATTACH, PAGE_ATTACH)
        && slot_holds(VT_GRID, SLOT_GRID_DTOR, GRID_DTOR)
        && slot_holds(VT_LIST_ITEM, SLOT_PAR_STRUCTURE, LIST_ITEM_PAR_STRUCTURE)
        && UI_ALLOCATOR + 8 <= size;
    if !ours {
        tracing::info!("pause menu: not build 1.0.2.1's menus: no row of ours");
        return;
    }
    BASE.store(base, Ordering::Release);
    // The hooks the row needs first, the one that adds it last: with one missing there is no row, and the
    // ones placed pass everything through.
    // SAFETY: the caller's promise; each function's first bytes are whole instructions without a relative
    // branch or a RIP-relative operand, compared again by `detour`.
    unsafe {
        if let Err(e) = larp_loader::detour(
            base + TRIGGER_FLOW,
            &TRIGGER_FLOW_PROLOGUE,
            &[],
            flow_triggered as *const () as usize,
            &TRIGGER_FLOW_ORIGINAL,
        ) {
            tracing::warn!("pause menu: no row of ours (the flow trigger is not hooked: {e})");
            return;
        }
        if let Err(e) = larp_loader::detour(
            base + APPLY_TEXT,
            &APPLY_TEXT_PROLOGUE,
            &[],
            text_applied as *const () as usize,
            &APPLY_TEXT_ORIGINAL,
        ) {
            tracing::warn!("pause menu: no row of ours (the text is not hooked: {e})");
            return;
        }
        if !hook_slot(
            base + VT_GRID + SLOT_GRID_DTOR * 8,
            base + GRID_DTOR,
            grid_destroyed as *const () as usize,
            &GRID_DTOR_ORIGINAL,
        ) {
            tracing::warn!("pause menu: no row of ours (the grid's destructor is not hooked)");
            return;
        }
        if !hook_slot(
            base + VT_PAGE + SLOT_PAGE_ATTACH * 8,
            base + PAGE_ATTACH,
            page_attached as *const () as usize,
            &PAGE_ATTACH_ORIGINAL,
        ) {
            tracing::warn!("pause menu: no row of ours (the page's attach is not hooked)");
            return;
        }
    }
    tracing::info!("pause menu: hooks placed for a row of ours that opens the settings menu");
    // SAFETY: the caller's promise; the image is build 1.0.2.1's, and each compares its own functions.
    unsafe {
        crate::pauseicon::install(base, size);
        crate::pausepage::install(base, size);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A node as the title lays one out, as far as this module reads it.
    #[repr(C, align(8))]
    struct Node([u8; 0x180]);

    impl Node {
        fn new(vtable: usize, id: u64) -> Box<Self> {
            let mut node = Box::new(Node([0; 0x180]));
            node.put64(0, vtable as u64);
            node.put64(NODE_ID, id);
            node
        }

        fn put64(&mut self, at: usize, value: u64) {
            self.0[at..at + 8].copy_from_slice(&value.to_le_bytes());
        }

        fn put32(&mut self, at: usize, value: u32) {
            self.0[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }

        fn at(&self) -> usize {
            self.0.as_ptr() as usize
        }

        /// Makes `children` the node's, as attaching them does; `array` must outlive the node's use.
        fn adopt(&mut self, array: &mut Vec<usize>, children: &mut [&mut Box<Node>]) {
            let at = self.at();
            array.clear();
            for child in children.iter_mut() {
                child.put64(NODE_PARENT, at as u64);
                array.push(child.at());
            }
            self.put32(NODE_CHILD_CAPACITY, array.capacity() as u32);
            self.put32(NODE_CHILD_COUNT, array.len() as u32);
            self.put64(NODE_CHILDREN, array.as_ptr() as u64);
        }
    }

    /// A stand-in for the image's base: the vtables are only compared, never read.
    const BASE: usize = 0x7000_0000;

    #[test]
    fn our_row_has_an_id_of_its_own_in_the_pause_menu() {
        assert_eq!(ROW_ID as u32, PAUSE_HASH);
        assert_ne!(ROW_ID, SETTINGS_ROW_ID);
        assert_eq!(own_id(ROW_ID), SETTINGS_ROW_ID);
        // Not one of the ids this module looks for.
        assert!(![PAUSE_PAGE_ID, PAUSE_GRID_ID].contains(&ROW_ID));
    }

    #[test]
    fn peek_reads_what_is_mapped_and_refuses_the_rest() {
        let value = 0x1122_3344_5566_7788u64;
        assert_eq!(read64(&value as *const u64 as usize), Some(value as usize));
        assert_eq!(read32(&value as *const u64 as usize), Some(0x5566_7788));
        assert_eq!(read64(0), None);
        assert_eq!(read64(0x1000), None);
        // Past user space: refused before the system is asked.
        assert_eq!(read64(0xffff_8000_0000_0000), None);
    }

    #[test]
    fn the_grid_and_its_settings_row_are_found_in_a_page() {
        let mut page = Node::new(BASE + VT_PAGE, PAUSE_PAGE_ID);
        let mut other = Node::new(BASE + VT_GRID, 0x1234_0000_770f_1a11);
        let mut grid = Node::new(BASE + VT_GRID, PAUSE_GRID_ID);
        let mut map_row = Node::new(BASE + VT_LIST_ITEM, 0x1111_1111_770f_1a11);
        let mut settings = Node::new(BASE + VT_LIST_ITEM, SETTINGS_ROW_ID);
        let mut label = Node::new(BASE + VT_TEXT, 0);
        let (mut page_children, mut grid_children, mut row_children) = (Vec::new(), Vec::new(), Vec::new());
        settings.adopt(&mut row_children, &mut [&mut label]);
        grid.adopt(&mut grid_children, &mut [&mut map_row, &mut settings]);
        page.adopt(&mut page_children, &mut [&mut other, &mut grid]);

        let mut visited = 0;
        assert_eq!(find_node(BASE, page.at(), VT_GRID, PAUSE_GRID_ID, 10, &mut visited), Some(grid.at()));
        assert_eq!(rows(BASE, grid.at()), Some(Rows { settings: Some((1, settings.at())), ours: false }));
        let mut visited = 0;
        assert_eq!(find_node(BASE, settings.at(), VT_TEXT, 0, 8, &mut visited), Some(label.at()));
        // A text node is not walked into: it has no child array.
        assert!(children(label.at()).is_empty());
        // No depth left: the page itself is not a grid.
        let mut visited = 0;
        assert_eq!(find_node(BASE, page.at(), VT_GRID, PAUSE_GRID_ID, 0, &mut visited), None);
    }

    #[test]
    fn a_grid_that_has_our_row_already_says_so() {
        let mut grid = Node::new(BASE + VT_GRID, PAUSE_GRID_ID);
        let mut settings = Node::new(BASE + VT_LIST_ITEM, SETTINGS_ROW_ID);
        let mut ours = Node::new(BASE + VT_LIST_ITEM, ROW_ID);
        let mut grid_children = Vec::new();
        grid.adopt(&mut grid_children, &mut [&mut settings, &mut ours]);
        assert_eq!(rows(BASE, grid.at()), Some(Rows { settings: Some((0, settings.at())), ours: true }));
        // Without rows the grid is not the one expected.
        let empty = Node::new(BASE + VT_GRID, PAUSE_GRID_ID);
        assert_eq!(rows(BASE, empty.at()), None);
    }

    #[test]
    fn a_clone_is_walked_in_step_with_its_source() {
        // The source row is attached (its children name it); the clone's children do not yet.
        let mut source = Node::new(BASE + VT_LIST_ITEM, SETTINGS_ROW_ID);
        let mut source_text = Node::new(BASE + VT_TEXT, 0);
        let mut source_children = Vec::new();
        source.adopt(&mut source_children, &mut [&mut source_text]);

        let mut clone = Node::new(BASE + VT_LIST_ITEM, SETTINGS_ROW_ID);
        let mut clone_text = Node::new(BASE + VT_TEXT, 0);
        let mut clone_children = Vec::new();
        clone.adopt(&mut clone_children, &mut [&mut clone_text]);
        clone_text.put64(NODE_PARENT, 0);

        let mut pairs = Vec::new();
        walk_clone(source.at(), clone.at(), 0, &mut |s, c| pairs.push((s, c)));
        assert_eq!(pairs, [(source.at(), clone.at()), (source_text.at(), clone_text.at())]);

        // A child of another class in the clone's slot is not taken for the source's.
        clone_text.put64(0, (BASE + VT_GRID) as u64);
        let mut pairs = Vec::new();
        walk_clone(source.at(), clone.at(), 0, &mut |s, c| pairs.push((s, c)));
        assert_eq!(pairs, [(source.at(), clone.at())]);
    }

    #[test]
    fn the_accept_behaviour_is_found_among_a_rows_components() {
        // A component: its vtable and its kind.
        let component = |vtable: usize, kind: u32| {
            let mut c = Node::new(BASE + vtable, 0);
            c.put32(BEHAVIOR_KIND, kind);
            c
        };
        let focus = component(VT_BEHAVIOR, 0x1111_2222);
        let accept = component(VT_BEHAVIOR, BEHAVIOR_ACCEPT);
        let hotkey = component(VT_TEXT, BEHAVIOR_ACCEPT);
        let array = [hotkey.at(), focus.at(), accept.at()];
        // The bag: the array, then its count in the low half of a 32-bit pair.
        let bag = [array.as_ptr() as u64, (8u64 << 16) | 3];
        let mut row = Node::new(BASE + VT_LIST_ITEM, SETTINGS_ROW_ID);
        row.put64(NODE_COMPONENTS, bag.as_ptr() as u64);
        assert_eq!(accept_behavior(BASE, row.at()), Some(accept.at()));
        // A row without a bag has none.
        let bare = Node::new(BASE + VT_LIST_ITEM, SETTINGS_ROW_ID);
        assert_eq!(accept_behavior(BASE, bare.at()), None);
    }
}
