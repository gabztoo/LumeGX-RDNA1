//! The hooks in the title's input mapper: keys beside the title's own definitions of an action
//! while it rebuilds that action, a rebuild when the key file changes, the keyboard's update, and
//! the icons its prompts ask for.
//!
//! Nothing here changes a list of the title's. A definition is a pair of pointers: how the values
//! are taken, which is the title's own, and the lists of sources, which are ours and live as long
//! as the process, since a mapping keeps the pointer to its list.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use larp_loader::callhook::{self, Regs};

use super::device::{self, Event, Mapper};
use super::plan::{self, Record, Records};
use super::{addr, codes};

static BASE: AtomicUsize = AtomicUsize::new(0);
/// Every hook is in: until then, and if one could not be placed, they all do nothing.
static ON: AtomicBool = AtomicBool::new(false);
/// The key file changed: every action is to be made again.
pub(super) static REBIND: AtomicBool = AtomicBool::new(false);
/// A rebuild we asked for has not run yet.
static ASKED: Asked = Asked(AtomicBool::new(false));
static KEYBOARD_UPDATE: AtomicUsize = AtomicUsize::new(0);
static ICON: AtomicUsize = AtomicUsize::new(0);
static ADD_ICON: AtomicUsize = AtomicUsize::new(0);
static TEXT_ICONS: AtomicUsize = AtomicUsize::new(0);

/// A rebuild of ours, from the request to the frame it runs in. The title puts it off while
/// definitions are still loading, and clears its "mappings changed" at the start of every frame:
/// said with the request, prompts on screen could keep mappings that are freed frames later.
struct Asked(AtomicBool);

impl Asked {
    fn ask(&self) {
        self.0.store(true, Ordering::Release);
    }

    /// The title makes an action's mappings: whether that is news to the prompts, once for each
    /// request. A rebuild of the title's own is not ours to tell.
    fn runs(&self) -> bool {
        self.0.load(Ordering::Acquire) && self.0.swap(false, Ordering::AcqRel)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The title's image where it is mapped.
struct Mapped(usize);

impl addr::Image for Mapped {
    fn bytes(&self, rva: usize, len: usize) -> Vec<u8> {
        // SAFETY: `check` made this for the build whose sections hold every place asked for.
        unsafe { std::slice::from_raw_parts((self.0 + rva) as *const u8, len) }.to_vec()
    }
    fn base(&self) -> usize {
        self.0
    }
}

/// The address of the first place that is not as in the build this was read in.
///
/// # Safety
/// `base` is the mapped image of build 1.0.2.1.
pub(super) unsafe fn check(base: usize) -> Option<usize> {
    addr::differs(&Mapped(base))
}

/// The hash of every action's name.
///
/// # Safety
/// As [`check`], which found nothing.
pub(super) unsafe fn action_names(base: usize) -> Vec<u32> {
    use addr::Image;
    let bytes = Mapped(base).bytes(addr::ACTIONS, 4 * addr::ACTION_COUNT);
    bytes.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
}

fn at<T>(rva: usize) -> *mut T {
    (BASE.load(Ordering::Relaxed) + rva) as *mut T
}

fn on() -> bool {
    ON.load(Ordering::Acquire)
}

/// The title's list as it lays one out: room, count, elements (inside the list while few).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct List<T> {
    room: u32,
    count: u32,
    items: *mut T,
}

/// A source list as a mapping reads it. The title keeps one record inside; we never do.
#[repr(C)]
#[derive(Clone, Copy)]
struct Sources {
    records: List<Record>,
    inside: [u32; 4],
}

/// One definition of an action.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct Definition {
    /// How the values are taken.
    takes: usize,
    /// The source lists, a mapping each.
    lists: *const List<Sources>,
    takes_id: u32,
    lists_id: u32,
}

const _: () = assert!(size_of::<Sources>() == 32 && size_of::<Definition>() == 24 && size_of::<List<Record>>() == 16);

/// More of anything than this is no list of the title's.
const MOST: u32 = 64;

/// The elements of a list of the title's; none for one that does not look like one.
///
/// # Safety
/// `list` is readable, and its elements are when its counts are sound.
unsafe fn items<'a, T>(list: *const List<T>) -> &'a [T] {
    if list.is_null() {
        return &[];
    }
    // SAFETY: the caller's.
    let list = unsafe { list.read_unaligned() };
    if list.items.is_null() || list.count == 0 || list.count > MOST {
        return &[];
    }
    // SAFETY: the caller's.
    unsafe { std::slice::from_raw_parts(list.items, list.count as usize) }
}

/// The sources each definition reads.
///
/// # Safety
/// As [`items`], all the way down.
unsafe fn read_sources(definitions: &[Definition]) -> Vec<Vec<Records>> {
    definitions
        .iter()
        // SAFETY: the caller's.
        .map(|d| unsafe { items(d.lists) }.iter().map(|s| unsafe { items(&s.records) }.to_vec()).collect())
        .collect()
}

/// Lists of ours in the title's layout, made once for each content and never freed.
fn lists_of_ours(lists: &[Records]) -> *const List<Sources> {
    static MADE: Mutex<BTreeMap<Vec<(u32, u32, u32, u32)>, usize>> = Mutex::new(BTreeMap::new());
    let content = lists
        .iter()
        .zip(0u32..)
        .flat_map(|(records, n)| records.iter().map(move |r| (n, r.source, r.second, r.flags)))
        .collect();
    *lock(&MADE).entry(content).or_insert_with(|| {
        let list = |items: usize, count: usize| (items, count as u32);
        let sources: Vec<Sources> = lists
            .iter()
            .map(|records| {
                let (at, count) = list(Box::leak(records.clone().into_boxed_slice()).as_mut_ptr() as usize, records.len());
                Sources { records: List { room: count, count, items: at as *mut Record }, inside: [0; 4] }
            })
            .collect();
        let (at, count) = list(Box::leak(sources.into_boxed_slice()).as_mut_ptr() as usize, lists.len());
        Box::leak(Box::new(List { room: count, count, items: at as *mut Sources })) as *const List<Sources> as usize
    }) as *const List<Sources>
}

/// The title's memory, for a list of its that has to grow.
trait Memory {
    fn allocate(&self, bytes: usize) -> *mut u8;
    /// # Safety
    /// `at` came from [`Memory::allocate`] or the title's own allocation.
    unsafe fn release(&self, at: *mut u8);
}

struct TitleMemory;

impl Memory for TitleMemory {
    fn allocate(&self, bytes: usize) -> *mut u8 {
        // SAFETY: the title's allocation, checked before the hooks went in: `(alignment, bytes)`.
        unsafe {
            let allocate: unsafe extern "system" fn(u64, u64) -> *mut u8 = std::mem::transmute(at::<u8>(addr::ALLOCATE.rva));
            allocate(8, bytes as u64)
        }
    }
    unsafe fn release(&self, memory: *mut u8) {
        // SAFETY: the title's release of its own allocation.
        unsafe {
            let release: unsafe extern "system" fn(*mut u8) = std::mem::transmute(at::<u8>(addr::RELEASE.rva));
            release(memory);
        }
    }
}

/// Adds `new` to the title's list of an action's definitions. The list is the title's stack's, its
/// first elements inside it; it frees any others itself.
///
/// # Safety
/// `list` is that list, and this thread's.
unsafe fn append(list: *mut List<Definition>, new: &[Definition], memory: &dyn Memory) -> bool {
    // SAFETY: the caller's.
    unsafe {
        let (count, need) = ((*list).count, (*list).count + new.len() as u32);
        if need > (*list).room {
            let more = memory.allocate(need as usize * size_of::<Definition>()).cast::<Definition>();
            if more.is_null() {
                return false;
            }
            std::ptr::copy_nonoverlapping((*list).items, more, count as usize);
            let inside = list.add(1).cast::<Definition>();
            let old = std::mem::replace(&mut (*list).items, more);
            (*list).room = need;
            if old != inside && !old.is_null() {
                memory.release(old.cast());
            }
        }
        std::ptr::copy_nonoverlapping(new.as_ptr(), (*list).items.add(count as usize), new.len());
        (*list).count = need;
    }
    true
}

/// The keys prompts may show for an action's source, by the action's index and the source: for each
/// key cap the keys to choose from (`plan::shown`).
static SHOWN: Mutex<BTreeMap<(u16, u32), Vec<Vec<u32>>>> = Mutex::new(BTreeMap::new());
/// A prompt on screen may show another key now.
static REFILE: AtomicBool = AtomicBool::new(false);

/// When each key was used last, by a count of uses.
#[derive(Default)]
struct Uses {
    count: u64,
    last: BTreeMap<u32, u64>,
}

static USES: Mutex<Uses> = Mutex::new(Uses { count: 0, last: BTreeMap::new() });

impl Uses {
    /// Of the keys of one action the one used last, else its first.
    fn choose(&self, keys: &[u32]) -> Option<u32> {
        // (Of equals the first: `max_by_key` takes the last.)
        keys.iter().rev().max_by_key(|key| self.last.get(key).copied().unwrap_or(0)).copied()
    }

    /// `key` is used; whether one of `caps` shows another key for it.
    fn note<'a>(&mut self, key: u32, mut caps: impl Iterator<Item = &'a Vec<u32>>) -> bool {
        let changes = caps.any(|keys| keys.len() > 1 && keys.contains(&key) && self.choose(keys) != Some(key));
        self.count += 1;
        self.last.insert(key, self.count);
        changes
    }
}

/// A key or a button went down: prompts of an action with several keys show it from now on.
pub(super) fn used(key: u32) {
    if lock(&USES).note(key, lock(&SHOWN).values().flatten()) {
        REFILE.store(true, Ordering::Release);
    }
}

/// Every choice of one key for each cap, the label of each.
fn choices(caps: &[Vec<u32>]) -> Vec<Vec<String>> {
    caps.iter().fold(vec![Vec::new()], |before, keys| {
        let labels: Vec<String> = keys.iter().filter_map(|&key| label(key)).collect();
        before.iter().flat_map(|b| labels.iter().map(move |l| b.iter().cloned().chain([l.clone()]).collect())).collect()
    })
}
/// How many mappings of ours each action has, by its index.
static BOUND: Mutex<BTreeMap<u16, usize>> = Mutex::new(BTreeMap::new());

/// Actions with keys, and mappings of ours in all.
pub(super) fn bound() -> (usize, usize) {
    let bound = lock(&BOUND);
    (bound.values().filter(|&&n| n > 0).count(), bound.values().sum())
}

fn label(source: u32) -> Option<String> {
    codes::label(source, &codes::printed)
}

/// Where the title keeps an action's number and the hash of its name.
const ACTION_HASH: usize = 0x128;
const ACTION_INDEX: usize = 0x12C;

/// The plain definition, for an action the title maps nowhere.
///
/// # Safety
/// On the title's thread that rebuilds, inside the known build.
unsafe fn plain_definition() -> Option<usize> {
    // SAFETY: the title's own way to it: the first table there is, asked by the id.
    unsafe {
        let table = addr::TABLES.iter().map(|&t| at::<usize>(t).read_unaligned()).find(|&t| t != 0)?;
        let find: unsafe extern "system" fn(u32, usize, u32) -> usize = std::mem::transmute(at::<u8>(addr::FIND.rva));
        let found = find((table as *const u32).read(), ((table + 8) as *const usize).read(), addr::PLAIN_DEFINITION);
        (found != 0).then_some(found)
    }
}

/// Before the title makes an action's mappings of its definitions: ours are put after them.
unsafe extern "C" fn making(regs: *mut Regs) {
    if !on() {
        return;
    }
    if ASKED.runs() {
        // SAFETY: a byte of the title's, on the thread that clears it, after the clear of this
        // frame and before the prompts read it.
        unsafe { at::<u8>(addr::PROMPTS_CHANGED).write_volatile(1) };
    }
    // SAFETY: the call's two arguments: the action, and the list of definitions on the title's stack.
    unsafe {
        let (action, list) = ((*regs).rcx as usize, (*regs).rdx as *mut List<Definition>);
        if action == 0 || list.is_null() {
            return;
        }
        let hash = ((action + ACTION_HASH) as *const u32).read_unaligned();
        let index = ((action + ACTION_INDEX) as *const u16).read_unaligned();
        let theirs = items(list as *const List<Definition>).to_vec();
        if theirs.len() != (*list).count as usize {
            return;
        }
        let sources = read_sources(&theirs);
        let file = super::file();
        let added = plan::plan(hash, &sources, &file);
        let mappings = added.iter().map(|a| a.lists.len()).sum::<usize>();
        let ours: Vec<Definition> = added
            .iter()
            .filter_map(|a| {
                let lists = lists_of_ours(&a.lists);
                match a.of {
                    Some(of) => Some(Definition { lists, ..theirs[of] }),
                    None => {
                        plain_definition().map(|takes| Definition { takes, lists, takes_id: addr::PLAIN_DEFINITION, lists_id: 0 })
                    }
                }
            })
            .collect();
        note_shown(index, hash, &sources, &added, &file);
        let bound = if ours.is_empty() || append(list, &ours, &TitleMemory) { mappings } else { 0 };
        lock(&BOUND).insert(index, bound);
    }
}

/// Shown for the right stick without keys of the player's: the camera is the mouse's.
const MOUSE: u32 = 0x100A;

/// Keeps what prompts show for the action, and says it to the icons in advance.
fn note_shown(index: u16, hash: u32, theirs: &[Vec<Records>], added: &[plan::Added], file: &super::file::KeyFile) {
    let mut shown: HashMap<(u16, u32), Vec<Vec<u32>>> = HashMap::new();
    for (list, at) in theirs.iter().flatten().flat_map(|list| (0..list.len()).map(move |at| (list, at))) {
        let record = &list[at];
        let Some(icon) = addr::icon(record.source, record.flags) else {
            continue;
        };
        let mut keys = plan::shown(hash, list, at, file);
        if keys.is_empty() && (0x3012..=0x3013).contains(&record.source) {
            keys.push(vec![MOUSE]);
        }
        // Without a key the pad's picture stays; the rest of a chord with one is blank.
        if keys.is_empty() && !(at > 0 && file.action(hash).is_some_and(|k| !k.is_empty())) {
            continue;
        }
        for keys in choices(&keys) {
            larp_game::prompts::live::pair(icon, &keys);
        }
        shown.entry((index, record.source)).or_insert(keys);
    }
    // An action the title has no source for: its keys, asked for by the first.
    if let Some(ours) = added.iter().find(|a| a.of.is_none()) {
        let keys: Vec<u32> = ours.lists.iter().flatten().map(|r| r.source).collect();
        for key in choices(std::slice::from_ref(&keys)) {
            larp_game::prompts::live::pair(0, &key);
        }
        shown.insert((index, keys[0]), vec![keys]);
    }
    let mut all = lock(&SHOWN);
    all.retain(|&(of, _), _| of != index);
    all.extend(shown);
}

/// In the title's input frame, before the mapper's update: a changed key file has every action
/// made again there or in a later frame ([`Asked`]).
unsafe extern "C" fn frame(_: *mut Regs) {
    if on() && REBIND.swap(false, Ordering::AcqRel) {
        ASKED.ask();
        // SAFETY: a byte of the title's, on the thread that reads and clears it.
        unsafe { at::<u8>(addr::REBUILD).write_volatile(1) };
    }
    if on() && REFILE.swap(false, Ordering::AcqRel) {
        // SAFETY: as above.
        unsafe { at::<u8>(addr::PROMPTS_CHANGED).write_volatile(1) };
    }
}

struct TitleMapper;

impl Mapper for TitleMapper {
    fn listens_to(&self) -> [u8; 8] {
        // SAFETY: the title's data, bytes it reads itself.
        std::array::from_fn(|slot| unsafe { at::<u8>(addr::SLOTS + slot * addr::SLOT_STRIDE).read_volatile() })
    }
    fn has_keyboard(&self) -> bool {
        // SAFETY: as above.
        unsafe { at::<usize>(addr::DEVICES).read_volatile() != 0 }
    }
    fn listen(&self, device: u8) {
        // SAFETY: the title's function, on its input thread; it takes the mapper's lock itself.
        unsafe {
            let subscribe: unsafe extern "system" fn(u8) = std::mem::transmute(at::<u8>(addr::SUBSCRIBE.rva));
            subscribe(device);
        }
    }
    fn send(&self, event: Event) {
        // SAFETY: as above.
        unsafe {
            let send: unsafe extern "system" fn(*mut u8, *const Event) = std::mem::transmute(at::<u8>(addr::EVENT.rva));
            send(at(addr::MAPPER), &event);
        }
    }
}

type Update = unsafe extern "system" fn(usize, usize, usize) -> usize;

/// In place of the keyboard device's update, on the title's input thread each frame.
unsafe extern "system" fn keyboard_update(device: usize, b: usize, c: usize) -> usize {
    static MOUSE: Mutex<Option<device::Mouse>> = Mutex::new(None);
    let listening = on() && device::listen(&TitleMapper);
    // SAFETY: the title's own update, with its own arguments.
    let answer = unsafe { std::mem::transmute::<usize, Update>(KEYBOARD_UPDATE.load(Ordering::Acquire))(device, b, c) };
    if listening {
        let mut mouse = lock(&MOUSE);
        mouse.get_or_insert_default().update(&TitleMapper, super::moved());
    }
    answer
}

/// Whether the player's pad is connected in the title's eyes: paired with the player, which it is
/// once a button of it was down. An event from it before has the title say its pad is gone.
pub(super) fn pad_paired() -> bool {
    if !on() {
        return false;
    }
    // SAFETY: the title's registry and one byte of the device in it, as its own check reads them.
    unsafe {
        let pad = usize::from(at::<u8>(addr::PLAYERS_PAD).read_volatile());
        if !(1..32).contains(&pad) {
            return false;
        }
        let device = at::<usize>(addr::DEVICES + 8 * pad).read_volatile();
        device != 0 && ((device + addr::PAD_CONNECTED) as *const u8).read_volatile() != 0
    }
}

thread_local! {
    /// The action whose mapping's icons this thread asks for.
    static ASKED_FOR: Cell<Option<u16>> = const { Cell::new(None) };
    /// The title tells the left stick from the right by the number of the icon this thread asks for.
    static WHICH_STICK: Cell<bool> = const { Cell::new(false) };
}

/// Where a mapping keeps its action's number.
const MAPPING_ACTION: usize = 24;

/// Before the icons of a mapping: whose it is.
unsafe extern "C" fn icons_of(regs: *mut Regs) {
    // SAFETY: the function's first argument, which holds the mapping at +8, or null.
    let action = unsafe {
        let holder = (*regs).rcx as usize;
        let mapping = if holder == 0 { 0 } else { ((holder + 8) as *const usize).read_unaligned() };
        (mapping != 0).then(|| ((mapping + MAPPING_ACTION) as *const u16).read_unaligned())
    };
    ASKED_FOR.set(action);
}

/// Before the icons of a mapping of a group of actions: the title takes these as they are, also
/// for a whole stick.
unsafe extern "C" fn icons_of_group(regs: *mut Regs) {
    WHICH_STICK.set(false);
    // SAFETY: the caller's.
    unsafe { icons_of(regs) };
}

type TextIcons = unsafe extern "system" fn(usize, usize, usize, usize, usize, usize) -> usize;

/// The icons of a prompt's text. For a whole stick the title compares the first icon's number with
/// its own: until it has, the icons keep those. The stick's icon it puts there instead gets its
/// keys when the class is looked up ([`keys_of_icon`]).
unsafe extern "system" fn text_icons(this: usize, names: usize, length: usize, icons: usize, stick: usize, flag: usize) -> usize {
    let before = WHICH_STICK.replace(whole_stick(stick));
    // SAFETY: the title's function with its own arguments.
    let answer =
        unsafe { std::mem::transmute::<usize, TextIcons>(TEXT_ICONS.load(Ordering::Acquire))(this, names, length, icons, stick, flag) };
    WHICH_STICK.set(before);
    answer
}

/// Whether the text is for a whole stick. The argument is an `int`: above it is anything.
fn whole_stick(stick: usize) -> bool {
    matches!(stick as u32, 3 | 4)
}

/// The number of an icon that shows `pad` or the keys of the source, by the device in use: of
/// several keys the one used last.
fn with_keys(source: u32, pad: i32) -> i32 {
    if !on() || WHICH_STICK.get() {
        return pad;
    }
    let icon = u32::try_from(pad).unwrap_or(0);
    let shown = ASKED_FOR.get().and_then(|action| lock(&SHOWN).get(&(action, source)).cloned());
    match shown {
        Some(caps) => {
            let keys: Vec<u32> = {
                let uses = lock(&USES);
                caps.iter().filter_map(|keys| uses.choose(keys)).collect()
            };
            let keys: Vec<String> = keys.into_iter().filter_map(label).collect();
            larp_game::prompts::live::pair(icon, &keys) as i32
        }
        // One of our own mappings: the title has no picture for a key.
        None if pad < 0 && source < 0x2000 => label(source).map_or(pad, |key| larp_game::prompts::live::pair(0, &[key]) as i32),
        None => pad,
    }
}

type IconOf = unsafe extern "system" fn(u32, u32, u32) -> i32;

unsafe extern "system" fn icon(source: u32, positive: u32, negative: u32) -> i32 {
    // SAFETY: the title's function with its own arguments.
    let pad = unsafe { std::mem::transmute::<usize, IconOf>(ICON.load(Ordering::Acquire))(source, positive, negative) };
    with_keys(source, pad)
}

type AddIcon = unsafe extern "system" fn(u32, u32, u32, *mut u8) -> u8;

/// The icons' count in the list, and an icon's size there: its number comes first.
const ICON_COUNT: usize = 240;
const ICON_SIZE: usize = 40;

unsafe extern "system" fn add_icon(source: u32, positive: u32, negative: u32, icons: *mut u8) -> u8 {
    // SAFETY: the title's function with its own arguments; the icon it added is the list's last.
    unsafe {
        let added = std::mem::transmute::<usize, AddIcon>(ADD_ICON.load(Ordering::Acquire))(source, positive, negative, icons);
        if added != 0 && !icons.is_null() {
            let count = icons.add(ICON_COUNT).cast::<i32>().read_unaligned();
            if (1..=6).contains(&count) {
                let number = icons.add((count as usize - 1) * ICON_SIZE).cast::<i32>();
                number.write_unaligned(with_keys(source, number.read_unaligned()));
            }
        }
        added
    }
}

/// The keys shown for a pad source by its icon's number alone: the icons the title asks for
/// without saying whose they are.
pub(super) fn keys_of_icon(number: u32) -> Vec<String> {
    let file = super::file();
    let shown = |source: u32, flags: u32| {
        let record = Record { source, second: plan::NO_SOURCE, flags };
        plan::shown(0, &[record], 0, &file).iter().filter_map(|keys| label(keys[0])).collect::<Vec<_>>()
    };
    let mouse = || vec!["Mouse".to_owned()];
    let or_mouse = |keys: Vec<String>, camera: bool| if camera && keys.is_empty() { mouse() } else { keys };
    if let Some(at) = addr::ICONS.iter().position(|&n| n == number) {
        return or_mouse(shown(0x3000 + at as u32, if at >= 0x10 { 2 } else { 0 }), at >= 0x12);
    }
    if let Some(at) = addr::HALVES.iter().position(|&n| n == number) {
        return or_mouse(shown(0x3010 + at as u32 / 2, u32::from(at % 2 == 0)), at >= 4);
    }
    // Several at once: the d-pad, and the sticks in every direction.
    let sources: &[(u32, u32)] = match number {
        8 | 9 => &[(0x3000, 0), (0x3003, 0), (0x3002, 0), (0x3001, 0)],
        10 => &[(0x3000, 0), (0x3002, 0)],
        11 => &[(0x3003, 0), (0x3001, 0)],
        17 | 20 | 58 => &[(0x3011, 1), (0x3010, 1), (0x3011, 0), (0x3010, 0)],
        26 | 29 | 59 => &[(0x3013, 1), (0x3012, 1), (0x3013, 0), (0x3012, 0)],
        _ => &[],
    };
    let keys: Vec<String> = sources.iter().flat_map(|&(source, flags)| shown(source, flags)).collect();
    match number {
        _ if !keys.is_empty() && keys.len() == sources.len() => keys,
        26 | 29 | 59 => mouse(),
        _ => Vec::new(),
    }
}

/// Places every hook. On an error those in place do nothing.
///
/// # Safety
/// `base` is the mapped image [`check`] found as it should be, and no thread of the title runs.
pub(super) unsafe fn install(base: usize) -> Result<(), String> {
    BASE.store(base, Ordering::Release);
    let text = |e: &dyn std::fmt::Display| e.to_string();
    // SAFETY: the caller's; each place is checked again as it is written.
    unsafe {
        callhook::redirect_call(base + addr::MAKE_CALL.rva, base + addr::MAKE, making).map_err(|e| text(&e))?;
        callhook::redirect_call(base + addr::FRAME_CALL.rva, base + addr::FRAME_CALLED, frame).map_err(|e| text(&e))?;
        for (of, hook) in addr::ICONS_OF.iter().zip([icons_of_group, icons_of, icons_of]) {
            callhook::hook_entry(base + of.rva, of.bytes, hook).map_err(|e| text(&e))?;
        }
        larp_loader::detour(base + addr::ICON.rva, addr::ICON.bytes, &[], icon as *const () as usize, &ICON).map_err(|e| text(&e))?;
        larp_loader::detour(base + addr::ADD_ICON.rva, addr::ADD_ICON.bytes, &[], add_icon as *const () as usize, &ADD_ICON)
            .map_err(|e| text(&e))?;
        larp_loader::detour(base + addr::TEXT_ICONS.rva, addr::TEXT_ICONS.bytes, &[], text_icons as *const () as usize, &TEXT_ICONS)
            .map_err(|e| text(&e))?;
        let title = base + addr::KEYBOARD_UPDATE.rva;
        KEYBOARD_UPDATE.store(title, Ordering::Release);
        callhook::patch_bytes(base + addr::KEYBOARD_SLOT, &title.to_le_bytes(), &(keyboard_update as *const () as usize).to_le_bytes())
            .map_err(|e| text(&e))?;
    }
    ON.store(true, Ordering::Release);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Heap {
        given: RefCell<Vec<(usize, Box<[u64]>)>>,
        released: RefCell<Vec<usize>>,
    }

    impl Memory for Heap {
        fn allocate(&self, bytes: usize) -> *mut u8 {
            let mut memory = vec![0u64; bytes.div_ceil(8)].into_boxed_slice();
            let at = memory.as_mut_ptr();
            self.given.borrow_mut().push((at as usize, memory));
            at.cast()
        }
        unsafe fn release(&self, at: *mut u8) {
            self.released.borrow_mut().push(at as usize);
        }
    }

    /// The list as it stands on the title's stack: its first elements inside it.
    #[repr(C)]
    struct OnStack {
        list: List<Definition>,
        inside: [Definition; 2],
    }

    fn definition(n: u32) -> Definition {
        Definition { takes: n as usize, lists: std::ptr::null(), takes_id: n, lists_id: n }
    }

    fn on_stack() -> Box<OnStack> {
        let list = List { room: 2, count: 1, items: std::ptr::null_mut() };
        let mut stack = Box::new(OnStack { list, inside: [definition(1), definition(0)] });
        stack.list.items = stack.inside.as_mut_ptr();
        stack
    }

    fn ids(stack: &OnStack) -> Vec<u32> {
        // SAFETY: the test's own list.
        unsafe { items(&stack.list) }.iter().map(|d| d.takes_id).collect()
    }

    #[test]
    fn definitions_go_after_the_titles_inside_its_list_while_there_is_room() {
        let (mut stack, heap) = (on_stack(), Heap::default());
        // SAFETY: the test's own list.
        assert!(unsafe { append(&raw mut (*stack).list, &[definition(2)], &heap) });
        assert_eq!(ids(&stack), [1, 2]);
        assert!(heap.given.borrow().is_empty());
    }

    #[test]
    fn a_full_list_grows_in_the_titles_memory_and_gives_back_its_old() {
        let (mut stack, heap) = (on_stack(), Heap::default());
        // SAFETY: the test's own list.
        assert!(unsafe { append(&raw mut (*stack).list, &[definition(2), definition(3)], &heap) });
        assert_eq!(ids(&stack), [1, 2, 3]);
        assert!(heap.released.borrow().is_empty(), "the elements inside the list are not the heap's");
        let first = heap.given.borrow()[0].0;
        // SAFETY: as above.
        assert!(unsafe { append(&raw mut (*stack).list, &[definition(4)], &heap) });
        assert_eq!(ids(&stack), [1, 2, 3, 4]);
        assert_eq!(*heap.released.borrow(), [first]);
    }

    #[test]
    fn our_lists_read_back_as_the_titles_and_are_made_once() {
        let record = |source| Record { source, second: plan::NO_SOURCE, flags: 0 };
        let lists = vec![vec![record(0x20)], vec![record(0x41), record(0x42)]];
        let made = lists_of_ours(&lists);
        let definition = Definition { lists: made, ..definition(1) };
        // SAFETY: lists of ours.
        assert_eq!(unsafe { read_sources(&[definition]) }, std::slice::from_ref(&lists));
        assert_eq!(lists_of_ours(&lists), made);
        assert_ne!(lists_of_ours(&lists[..1]), made);
        // The same records as one chord are another list.
        assert_ne!(lists_of_ours(&[lists.concat()]), made);
    }

    #[test]
    fn a_list_with_unsound_counts_is_none() {
        let mut record = Record { source: 1, second: 2, flags: 0 };
        for (room, count) in [(1, 0), (1000, 1000)] {
            let list = List { room, count, items: &raw mut record };
            // SAFETY: nothing is read of it.
            assert!(unsafe { items(&list) }.is_empty());
        }
    }

    #[test]
    fn an_action_shows_the_key_used_last_of_its_own() {
        let mut uses = Uses::default();
        let caps = [vec![0x20, 0x58], vec![0x41]];
        assert_eq!(uses.choose(&caps[0]), Some(0x20), "none used: the first");
        assert!(!uses.note(0x20, caps.iter()), "it is shown already");
        assert!(uses.note(0x58, caps.iter()));
        assert_eq!(uses.choose(&caps[0]), Some(0x58));
        assert!(!uses.note(0x58, caps.iter()));
        assert!(!uses.note(0x41, caps.iter()), "one key: nothing to choose");
        assert_eq!(uses.choose(&caps[0]), Some(0x58));
        assert!(uses.note(0x20, caps.iter()));
    }

    #[test]
    fn every_choice_of_an_axis_keys_is_said_in_advance() {
        assert_eq!(choices(&[vec![0x20, 0x09], vec![0x1000]]), [["Space", "LMB"], ["Tab", "LMB"]]);
        assert_eq!(choices(&[]), [Vec::<String>::new()], "blank");
    }

    #[test]
    fn prompts_hear_of_a_rebuild_when_it_runs_and_only_of_ours() {
        let asked = Asked(AtomicBool::new(false));
        assert!(!asked.runs(), "the title's own");
        asked.ask();
        // Put off for any number of frames: nothing is taken until the first action is made.
        assert_eq!([asked.runs(), asked.runs(), asked.runs()], [true, false, false]);
        asked.ask();
        asked.ask();
        assert_eq!([asked.runs(), asked.runs()], [true, false]);
    }

    #[test]
    fn an_icon_alone_shows_the_pad_sources_keys() {
        assert_eq!(keys_of_icon(30), ["Space"]);
        assert_eq!(keys_of_icon(34), ["Tab"]);
        assert_eq!(keys_of_icon(8).len(), 4);
        assert_eq!(keys_of_icon(19).len(), 2);
        for camera in [21, 26, 28] {
            assert_eq!(keys_of_icon(camera), ["Mouse"], "{camera}");
        }
        for left in [20, 58] {
            assert_eq!(keys_of_icon(left), ["W", "A", "S", "D"], "{left}");
        }
        assert!(keys_of_icon(3).is_empty());
    }

    #[test]
    fn a_text_is_for_a_whole_stick_by_the_low_half_of_its_argument() {
        assert!(whole_stick(3) && whole_stick(0xCC_0000_0004));
        assert!(!whole_stick(0) && !whole_stick(2) && !whole_stick(5) && !whole_stick(usize::MAX));
    }
}
