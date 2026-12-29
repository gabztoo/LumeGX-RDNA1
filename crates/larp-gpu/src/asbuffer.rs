//! Diagnostics: places a program reads as a buffer that name a texture, and the other way round.
//!
//! A program reads a table's entry as a buffer (constants, raw or structured: 4 dwords) or as a texture (8). What lies
//! there is the title's record, and what the card reads is the host slot the bind's list of slots names. Both can be of
//! the other kind: a texture's view read as a buffer's gives an address below 4 GB, where nothing is.
//!
//! **At a bind** ([`Bind::table`]) the title's records at the places the stage names are compared with how it reads them,
//! and the slots the list names with what the card's view in them is (`crate::slotscan`). The words are those the draw
//! binds, so it is the same whether a list was built or is one published (`crate::tabledirect`).
//!
//! **As the list is submitted, and once it has run** ([`Notes`]) the same slots are read again: one that shows the other
//! kind by then, or something else than at the bind, was written while a list named it.
//!
//! `LARP_TEXTURE_AS_BUFFER=all` turns it on: each program's first [`FIRST`] binds, then those of one list in 8 (`all:n`:
//! one in n). A program's hash, or its beginning: that program's binds alone. The slots are read on AMD cards alone.
//! Not seen: views picked by an index the program computes, and tables read without a list of slots.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use larp_shader::ResourceType;
use larp_shader::native::UsedResource;

use crate::descriptor::View;
use crate::host::{FastMap, Reuse};
use crate::slotscan::{Shows, Views};

/// Binds of a program looked at whatever list they are in.
const FIRST: u32 = 64;
/// Slots of one list read again at its submission and end.
const NOTED: usize = 512;
/// Places told of each kind.
const LINES: usize = 40;

enum Which {
    Off,
    All(u64),
    Program(String),
}

fn which(asked: Option<&str>) -> Which {
    match asked.map(str::trim) {
        None | Some("" | "0") => Which::Off,
        Some("all") => Which::All(8),
        Some(v) => match v.strip_prefix("all:") {
            Some(n) => Which::All(n.parse().unwrap_or(8).max(1)),
            None => Which::Program(v.to_owned()),
        },
    }
}

fn asked() -> &'static Which {
    static ASKED: OnceLock<Which> = OnceLock::new();
    ASKED.get_or_init(|| which(std::env::var("LARP_TEXTURE_AS_BUFFER").ok().as_deref()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    Buffer,
    Texture,
}

/// How a program reads a place; none for a sampler and what else is no view.
fn read_as(used: &UsedResource) -> Option<Kind> {
    match (used.kind, used.dwords) {
        (ResourceType::Srv | ResourceType::Uav | ResourceType::Cbv, 4) => Some(Kind::Buffer),
        (ResourceType::Srv | ResourceType::Uav, 8) => Some(Kind::Texture),
        _ => None,
    }
}

/// What a record of the title's is of; none for a view of nothing.
fn record_kind(view: &View) -> Option<Kind> {
    let of = |buffer: bool| Some(if buffer { Kind::Buffer } else { Kind::Texture });
    match view {
        View::Constant(..) => Some(Kind::Buffer),
        View::Shader(0, _) | View::Unordered(0, ..) | View::Sampler(_) | View::ConsoleSampler(_) => None,
        View::Shader(r, _) | View::Unordered(r, ..) => of(crate::resource::buffer_bytes(*r as crate::object::This).is_some()),
        View::Placed(_, resource, _) => of(resource[0] == 1),
    }
}

fn slot_kind(shows: &Shows) -> Kind {
    match shows {
        Shows::Texture { .. } => Kind::Texture,
        Shows::Buffer { .. } => Kind::Buffer,
    }
}

/// The slot the word of a list names; none for an offset into the heap view.
fn slot_of(word: u32) -> Option<u32> {
    (word & larp_shader::emit::CONSTANTS_IN_HEAP == 0).then_some(word)
}

/// Since the last line, each with its twin for a texture's place: records looked at, of the other kind; slots read at a
/// bind, of the other kind. Then of the slots noted, at the submission and after the run: read, of the other kind, and
/// changed since the look before.
static COUNTS: [AtomicU64; 14] = [const { AtomicU64::new(0) }; 14];
/// The same of those found, since the start.
static EVER: [AtomicU64; 14] = [const { AtomicU64::new(0) }; 14];

fn add(i: usize) {
    COUNTS[i].fetch_add(1, Relaxed);
}

/// Where in a program: its hash, the table's root parameter and the dword.
type Place = (std::sync::Arc<str>, u8, u32);

/// Whether a line is said of `place` by `what`: once each, [`LINES`] of each `what`.
fn say(what: &'static str, place: &Place) -> bool {
    static SAID: Mutex<Vec<(&'static str, Place)>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.iter().filter(|s| s.0 == what).count() >= LINES || said.iter().any(|s| s.0 == what && s.1 == *place) {
        return false;
    }
    said.push((what, place.clone()));
    true
}

/// One bind of a stage that is looked at.
pub(crate) struct Bind {
    program: std::sync::Arc<str>,
    views: Option<Views>,
    notes: Vec<Note>,
    /// The words of the places looked at, for `crate::shows`.
    pub(crate) words: Vec<u32>,
}

/// The bind of the program `key` (its translation's address) in the list `list`, if it is one to look at. `cpu`: the
/// view heap's first slot.
pub(crate) fn bind(key: usize, list: u64, cpu: usize, program: impl FnOnce() -> String) -> Option<Bind> {
    thread_local!(static PROGRAMS: RefCell<FastMap<usize, (u32, std::sync::Arc<str>)>> = RefCell::default());
    if matches!(asked(), Which::Off) {
        return None;
    }
    let (n, program) = PROGRAMS.with_borrow_mut(|p| {
        let (n, name) = p.entry(key).or_insert_with(|| (0, program().into()));
        *n = n.saturating_add(1);
        (*n, name.clone())
    });
    let look = match asked() {
        Which::Off => false,
        Which::All(every) => n <= FIRST || list.is_multiple_of(*every),
        Which::Program(name) => program.starts_with(name.as_str()),
    };
    look.then(|| {
        let views = crate::host::host().is_some_and(crate::slotscan::readable).then(|| crate::slotscan::views_of(cpu)).flatten();
        Bind { program, views, notes: Vec::new(), words: Vec::new() }
    })
}

impl Bind {
    /// The table at `table` under root parameter `slot`, whose list the stage reads is `words`.
    pub(crate) fn table(&mut self, slot: u8, table: u64, used: &[UsedResource], words: &[u32]) {
        for u in used {
            let Some(read) = read_as(u) else { continue };
            let twin = usize::from(read == Kind::Texture);
            let k = u.table_offset_dwords / 8;
            let record = crate::descriptor::view(table + u64::from(k) * 32);
            let word = words.get(k as usize).copied();
            self.words.extend(word);
            let shows = word.and_then(slot_of).and_then(|s| Some((s, self.views.as_ref()?.shown(s)?)));
            let place = || (self.program.clone(), slot, u.table_offset_dwords);
            let told = |what: &'static str| {
                if say(what, &place()) {
                    tracing::warn!(
                        program = %self.program,
                        entry = format_args!("s{slot}+{}", u.table_offset_dwords),
                        kind = ?u.kind,
                        record = %format!("{record:?}").chars().take(200).collect::<String>(),
                        word = format_args!("{word:#x?}"),
                        "slot" = %shows.map_or_else(|| "shows nothing".to_owned(), |(s, w)| self.place(s, &w)),
                        frame = crate::frame::current(),
                        "read as {read:?}: {what}"
                    );
                }
            };
            if let Some(kind) = record.as_ref().and_then(record_kind) {
                add(twin);
                if kind != read {
                    add(2 + twin);
                    told("the title's record there is of the other kind");
                }
            }
            let Some((s, w)) = shows else { continue };
            add(4 + twin);
            if slot_kind(&w) != read {
                add(6 + twin);
                told("the card's slot there shows the other kind at the bind");
            }
            self.notes.push(Note { slot: s, read, shown: w, place: place() });
        }
    }

    fn place(&self, slot: u32, shows: &Shows) -> String {
        self.views.as_ref().map_or_else(String::new, |v| format!("{} {slot}, {shows:?}", v.whose(slot)))
    }

    /// What is read again later goes to the list's notes.
    pub(crate) fn done(self, notes: &mut Notes) {
        let Some(views) = self.views else { return };
        for n in self.notes {
            if notes.slots.len() >= NOTED {
                return;
            }
            // (One heap a list: another's slots are not noted.)
            if notes.views.get_or_insert(views).same(&views) && notes.seen.insert(n.slot, ()).is_none() {
                notes.slots.push(n);
            }
        }
    }
}

struct Note {
    slot: u32,
    read: Kind,
    shown: Shows,
    place: Place,
}

/// The slots a list's binds named, read again at its submission and once it has run.
#[derive(Default)]
pub(crate) struct Notes {
    views: Option<Views>,
    slots: Vec<Note>,
    seen: FastMap<u32, ()>,
}

impl Notes {
    pub(crate) fn submitted(&mut self) {
        self.look(8, ["at the submission the slot shows the other kind", "between the bind and the submission the slot changed"]);
    }

    pub(crate) fn ran(&mut self) {
        self.look(11, ["once the list has run the slot shows the other kind", "between the submission and the end of the run the slot changed"]);
        self.reuse();
    }

    fn look(&mut self, first: usize, what: [&'static str; 2]) {
        // (A heap that ended since is not read.)
        let Some(views) = self.views.filter(Views::alive) else { return };
        for n in &mut self.slots {
            let now = views.shown(n.slot);
            add(first);
            let other = now.is_some_and(|w| slot_kind(&w) != n.read);
            let changed = now != Some(n.shown);
            for (i, found) in [other, changed].into_iter().enumerate() {
                if found {
                    add(first + 1 + i);
                    if say(what[i], &n.place) {
                        tracing::warn!(
                            program = %n.place.0,
                            entry = format_args!("s{}+{}", n.place.1, n.place.2),
                            "slot" = format_args!("{} {}", views.whose(n.slot), n.slot),
                            before = ?n.shown,
                            now = ?now,
                            frame = crate::frame::current(),
                            "read as {:?}: {}", n.read, what[i]
                        );
                    }
                }
            }
            if let Some(now) = now {
                n.shown = now;
            }
        }
    }

    pub(crate) fn reuse(&mut self) {
        self.views = None;
        self.slots.reuse();
        self.seen.reuse();
    }
}

/// The report's line: per frame, and the finds since the start in brackets.
pub(crate) fn line(frames: f64) {
    if matches!(asked(), Which::Off) {
        return;
    }
    let c: [f64; 14] = std::array::from_fn(|i| {
        let n = COUNTS[i].swap(0, Relaxed);
        EVER[i].fetch_add(n, Relaxed);
        n as f64 / frames
    });
    let e: [u64; 14] = std::array::from_fn(|i| EVER[i].load(Relaxed));
    tracing::info!(
        "places read as a buffer / as a texture, per frame [since the start], lists published: {}: records {:.0} / {:.0}, of \
         the other kind {:.2} [{}] / {:.2} [{}]; slots at the bind {:.0} / {:.0}, showing the other kind {:.2} [{}] / {:.2} \
         [{}]; slots at the submission {:.0}, the other kind [{}], changed since the bind [{}]; once run {:.0}, the other \
         kind [{}], changed since the submission [{}]",
        crate::tabledirect::on(),
        c[0], c[1], c[2], e[2], c[3], e[3], c[4], c[5], c[6], e[6], c[7], e[7], c[8], e[9], e[10], c[11], e[12], e[13],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn used(kind: ResourceType, dwords: u8) -> UsedResource {
        UsedResource { kind, root: larp_shader::RootType::Table, table_offset_dwords: 8, lower_bound: 0, stride: 0, dwords, user_data: 0, slot: 0 }
    }

    #[test]
    fn a_place_is_a_buffers_or_a_textures_by_its_dwords() {
        for kind in [ResourceType::Srv, ResourceType::Uav, ResourceType::Cbv] {
            assert_eq!(read_as(&used(kind, 4)), Some(Kind::Buffer));
        }
        assert_eq!(read_as(&used(ResourceType::Uav, 8)), Some(Kind::Texture));
        assert_eq!(read_as(&used(ResourceType::Sampler, 4)), None);
    }

    #[test]
    fn a_record_is_told_by_its_resource_and_none_of_nothing() {
        let (mut texture, mut buffer) = ([0u32; 14], [0u32; 14]);
        (texture[0], buffer[0]) = (3, 1);
        for writes in [false, true] {
            assert_eq!(record_kind(&View::Placed(writes, texture, [0; 16])), Some(Kind::Texture));
            assert_eq!(record_kind(&View::Placed(writes, buffer, [0; 16])), Some(Kind::Buffer));
        }
        assert_eq!(record_kind(&View::Constant(0x1_0000, 64)), Some(Kind::Buffer));
        assert_eq!(record_kind(&View::Shader(0, None)), None);
    }

    #[test]
    fn a_word_into_the_heap_view_names_no_slot() {
        assert_eq!(slot_of(larp_shader::emit::CONSTANTS_IN_HEAP | 7), None);
        assert_eq!(slot_of(7), Some(7));
    }

    #[test]
    fn the_switch_names_all_one_in_n_or_a_program() {
        assert!(matches!(which(None), Which::Off) && matches!(which(Some("0")), Which::Off));
        assert!(matches!(which(Some("all")), Which::All(8)) && matches!(which(Some("all:1")), Which::All(1)) && matches!(which(Some("all:0")), Which::All(1)));
        assert!(matches!(which(Some("95a773")), Which::Program(p) if p == "95a773"));
    }

    /// A slot written while a list names it is found, by what it shows then.
    #[test]
    fn a_slot_that_changes_under_a_list_is_found() {
        let texture = [0x30_2400u32, 0, 0, 9 << 28];
        let buffer = [0x5_0000u32, 1, 256, 0];
        let mut memory = vec![[0u32; 8]; 4];
        memory[2][..4].copy_from_slice(&buffer);
        let cpu = memory.as_ptr() as usize;
        let views = Views::for_test(cpu, 4);
        let mut b = Bind { program: "p".into(), views: Some(views), notes: Vec::new(), words: Vec::new() };
        // (Records of nothing.)
        let records = [0u64; 16];
        b.table(1, records.as_ptr() as u64, &[used(ResourceType::Srv, 4)], &[0, 2]);
        let mut notes = Notes::default();
        b.done(&mut notes);
        assert_eq!(notes.slots.len(), 1);
        let count = |i: usize| COUNTS[i].load(Relaxed);
        notes.submitted();
        assert_eq!((count(8), count(9), count(10)), (1, 0, 0));
        // SAFETY: the vector's own memory.
        unsafe { std::ptr::write_volatile((cpu + 64) as *mut [u32; 4], texture) };
        notes.ran();
        assert_eq!((count(11), count(12), count(13)), (1, 1, 1));
        assert!(notes.slots.is_empty());
    }
}
