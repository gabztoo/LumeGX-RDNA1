//! What the title calls its trees: the address it built each at. Nothing hands such an address to the card. A bottom
//! level is found by it when a top level's instances are read ([`Names::instances`]); a top level is reached through a
//! cell ([`cell`]).
//!
//! Lists are recorded on many threads and in no order, so a list keeps what it does to the names ([`Ops`]) and the names
//! change when the title executes it: the order the card runs the lists in is the order the names change in.
//!
//! A name ends when its address gets another tree, or when no top level has used it for [`IDLE`] and room is asked for.
//! The title is not asked when it gives a tree's memory back: at that address it builds or copies another, or nothing.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use super::instances::{self, Hidden, Instance};
use super::pool::Tree;
use crate::mem::{Class, WINDOW};
use crate::rec::AllocState;

/// Top levels built since a bottom level was last in one, after which its name ends if room is short. (One or two are
/// built a frame, so this is above half a minute: a streamed cell the player turned away from is kept.)
const IDLE: u64 = 3600;

struct Named {
    tree: Arc<Tree>,
    /// The top level that last used it, or the last one before it was named.
    used: u64,
}

#[derive(Default)]
pub struct Names {
    bottoms: HashMap<u64, Named>,
    tops: HashMap<u64, Arc<Tree>>,
    /// Top levels built so far.
    built: u64,
}

impl Names {
    /// The bottom level built at `at` is `tree` from now on. The one it was.
    fn name(&mut self, at: u64, tree: Arc<Tree>) -> Option<Arc<Tree>> {
        self.bottoms.insert(at, Named { tree, used: self.built }).map(|n| n.tree)
    }

    /// Nothing usable stands at `at`. The tree that did.
    fn forget(&mut self, at: u64) -> Option<Arc<Tree>> {
        self.bottoms.remove(&at).map(|n| n.tree)
    }

    /// The title copied the tree at `source` to `dest`. A tree is never changed once it is built, so a copy is a second
    /// name for it, whatever the copy was for (the title compacts with it).
    fn copy(&mut self, dest: u64, source: u64) -> Option<Arc<Tree>> {
        match self.bottoms.get(&source).map(|n| n.tree.clone()) {
            Some(tree) => self.name(dest, tree),
            None => {
                crate::rec::skips::count("tree", "copy of a tree that is not here");
                self.forget(dest)
            }
        }
    }

    /// The title's `instances` as the card takes them, each bottom level's address in place of its name. The bottom
    /// levels in them, each once: the top level keeps them.
    fn instances(&mut self, instances: &mut [Instance], count: impl Fn(Hidden)) -> Vec<Arc<Tree>> {
        self.built += 1;
        let (now, mut held) = (self.built, Vec::new());
        for i in instances {
            let bottoms = &mut self.bottoms;
            let hidden = instances::rewrite(i, |at| {
                let n = bottoms.get_mut(&at)?;
                if n.used != now {
                    n.used = now;
                    held.push(n.tree.clone());
                }
                Some(n.tree.address)
            });
            if let Some(why) = hidden {
                count(why);
            }
        }
        held
    }

    /// Ends the names no top level has used for long, and gives their trees.
    fn idle(&mut self) -> Vec<Arc<Tree>> {
        let old: Vec<u64> = self.bottoms.iter().filter(|(_, n)| n.used + IDLE < self.built).map(|(&at, _)| at).collect();
        old.into_iter().filter_map(|at| self.forget(at)).collect()
    }
}

fn names() -> MutexGuard<'static, Names> {
    static NAMES: OnceLock<Mutex<Names>> = OnceLock::new();
    NAMES.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Ends the names nothing has used for long; how many. Their trees go once the card is past them.
pub fn end_idle() -> usize {
    // (The trees are let go with the names unlocked.)
    let gone = names().idle();
    gone.len()
}

/// What a list does to the names when it is executed.
pub enum Op {
    Name { at: u64, tree: Arc<Tree> },
    Forget { at: u64 },
    Copy { dest: u64, source: u64 },
    Top(Top),
}

/// A top level recorded at `at`: its instances are read when the list is executed, as only then every bottom level in
/// them has its name.
pub struct Top {
    pub at: u64,
    pub tree: Arc<Tree>,
    /// The title's instances, and how many.
    pub from: u64,
    pub count: u32,
    /// Where the build reads them: memory of ours, `count` instances, then the word the tree's cell gets.
    pub to: *mut Instance,
}

impl Top {
    /// Writes `instances` and the cell's word: the tree's address, or 0 where nothing in it can be hit. (A walk of a top
    /// level of nothing lost a card under D3D12, so none is walked.)
    ///
    /// # Safety
    /// `to` is as it says; the card is not reading there.
    unsafe fn write(&self, instances: &[Instance], live: bool) {
        // SAFETY: the caller's.
        unsafe {
            self.to.copy_from_nonoverlapping(instances.as_ptr(), instances.len());
            self.to.add(self.count as usize).cast::<u64>().write_unaligned(if live { self.tree.address } else { 0 });
        }
    }
}

/// A list's changes, in the order it was recorded. They stay with the list until it is recorded again, as it may be
/// executed again.
#[derive(Default)]
pub struct Ops(Vec<Op>);

impl Ops {
    pub fn push(&mut self, op: Op) {
        self.0.push(op);
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// The list is executed now. Trees that lose their name are held by `alloc`: this very list may use them before it
    /// builds the ones that follow, and it is not sent yet.
    pub fn executed(&self, alloc: &AllocState) {
        if self.0.is_empty() {
            return;
        }
        let mut let_go = Vec::new();
        for op in &self.0 {
            match op {
                Op::Name { at, tree } => let_go.extend(names().name(*at, tree.clone())),
                Op::Forget { at } => let_go.extend(names().forget(*at)),
                Op::Copy { dest, source } => let_go.extend(names().copy(*dest, *source)),
                Op::Top(top) => {
                    // (Read with nothing locked: the title's instances may be slow memory.)
                    let mut instances = instances::read(top.from, top.count);
                    let bottoms = names().instances(&mut instances, |why| crate::rec::skips::count("instance", why.text()));
                    // SAFETY: the list's own memory; it has not been sent, or the card is done with it.
                    unsafe { top.write(&instances, !bottoms.is_empty()) };
                    let_go.extend(top.tree.hold(bottoms));
                    let_go.extend(names().tops.insert(top.at, top.tree.clone()));
                }
            }
        }
        if !let_go.is_empty() {
            alloc.hold(Box::new(let_go));
        }
    }
}

/// Bytes from one cell to the next: the programs keep a tree's address in units of 256 bytes.
const CELL: u64 = 256;
/// Where in a cell the tree's address on the card is, for the programs translated to look there.
pub const CELL_ADDRESS: u64 = 64;
/// Cells there is room for. The title has a handful of top levels at a time, at addresses of its choice.
/// Programs translated for them look in this many.
const CELLS: usize = 4096;

pub(super) fn base() -> Option<u64> {
    static BASE: OnceLock<Option<u64>> = OnceLock::new();
    *BASE.get_or_init(|| {
        crate::mem::title()
            .reserve_served(CELLS as u64 * CELL, Class::Cached, WINDOW.start, WINDOW.end - 1, 0x1_0000)
            .map_err(|e| tracing::error!(error = %e, "lgx trees: no memory for the cells; rays hit nothing"))
            .ok()
    })
}

/// The cell of the title's top level at `at`: what a view of it leads programs to, in memory of the title's kind, as
/// programs read nothing outside that. At its start stands the head of a console tree with nothing in it, which is all a
/// program finds that walks trees by itself; at [`CELL_ADDRESS`] the address of the card's tree, 0 while there is none.
/// The card writes that word when the tree is built, so rays before the build see the tree before it.
pub fn cell(at: u64) -> Option<u64> {
    static OF: Mutex<Option<HashMap<u64, u64>>> = Mutex::new(None);
    let base = base()?;
    let (empty, bytes) = crate::pso::spirv::no_tree()?;
    let mut of = OF.lock().unwrap_or_else(|e| e.into_inner());
    let of = of.get_or_insert_default();
    if let Some(&cell) = of.get(&at) {
        return Some(cell);
    }
    if of.len() >= CELLS - 1 {
        crate::obj::once!(error, "lgx trees: more top levels than there are cells; rays into the rest hit nothing");
        return None;
    }
    // Leave entry zero clear for the shader's out-of-range reads.
    let cell = base + (1 + of.len() as u64) * CELL;
    // SAFETY: a cell of ours no view names yet (committed, zero), and the empty tree's committed page.
    unsafe { std::ptr::copy_nonoverlapping(empty as *const u8, cell as *mut u8, bytes.min(CELL_ADDRESS) as usize) };
    of.insert(at, cell);
    Some(cell)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn instance(of: u64) -> Instance {
        let one = 1f32.to_bits();
        [one, 0, 0, 0, 0, one, 0, 0, 0, 0, one, 0, 5 | 0xFF << 24, 0, of as u32, (of >> 32) as u32]
    }

    fn address(i: &Instance) -> u64 {
        u64::from(i[14]) | u64::from(i[15]) << 32
    }

    /// An instance's name leads to the tree named last, a copy is a second name, and a name that ended leads nowhere.
    #[test]
    fn a_name_leads_to_the_tree_named_last() {
        let mut n = Names::default();
        let [a, b] = [0xA00u64, 0xB00].map(Tree::stand_in);
        assert!(n.name(0x1000, a.clone()).is_none());
        assert!(n.copy(0x2000, 0x1000).is_none());
        assert_eq!(n.name(0x1000, b).unwrap().address, 0xA00, "the tree it was is given back to be held");
        let mut all = [0x1000, 0x2000, 0x2000, 0x3000].map(instance);
        let hidden = std::cell::Cell::new(0);
        let held = n.instances(&mut all, |_| hidden.set(hidden.get() + 1));
        assert_eq!(all.each_ref().map(address), [0xB00, 0xA00, 0xA00, 0]);
        assert_eq!(held.iter().map(|t| t.address).collect::<Vec<_>>(), [0xB00, 0xA00], "each once");
        assert_eq!(hidden.get(), 1);
        assert_eq!(n.copy(0x2000, 0x3000).unwrap().address, 0xA00, "a copy of nothing leaves nothing");
        assert!(n.forget(0x2000).is_none() && n.forget(0x1000).is_some());
    }

    /// A list's changes come when it is executed, not when it is recorded, in the order the lists are executed in, and
    /// the same again if it is executed again.
    #[test]
    fn names_change_when_a_list_is_executed() {
        const AT: u64 = 0x7E57_0000_1000;
        let alloc = AllocState::new(0);
        let of = |address| {
            let mut ops = Ops::default();
            ops.push(Op::Name { at: AT, tree: Tree::stand_in(address) });
            ops
        };
        let (first, second) = (of(0x100), of(0x200));
        let now = || names().bottoms.get(&AT).map(|n| n.tree.address);
        assert_eq!(now(), None);
        second.executed(&alloc);
        assert_eq!(now(), Some(0x200));
        first.executed(&alloc);
        assert_eq!(now(), Some(0x100));
        second.executed(&alloc);
        assert_eq!(now(), Some(0x200));
    }

    /// A tree that lost its name stays until the card is done with the list that took it, and a bottom level as long as
    /// a top level it is in.
    #[test]
    fn a_tree_outlives_what_may_still_use_it() {
        const AT: u64 = 0x7E57_0000_2000;
        let alloc = AllocState::new(0);
        let tree = Tree::stand_in(0x100);
        let weak = Arc::downgrade(&tree);
        let mut ops = Ops::default();
        ops.push(Op::Name { at: AT, tree });
        ops.executed(&alloc);
        ops.clear();
        ops.push(Op::Forget { at: AT });
        ops.executed(&alloc);
        assert!(weak.upgrade().is_some(), "the list is not done");
        assert!(alloc.reset());
        assert!(weak.upgrade().is_none());

        let (top, bottom) = (Tree::stand_in(0x300), Tree::stand_in(0x400));
        let weak = Arc::downgrade(&bottom);
        assert!(top.hold(vec![bottom]).is_empty());
        assert!(weak.upgrade().is_some());
        drop(top);
        assert!(weak.upgrade().is_none());
    }

    /// What a top level's list memory holds after it is executed: the instances, then the word for the cell, which is 0
    /// where every instance is hidden.
    #[test]
    fn a_top_level_of_nothing_is_not_shown() {
        const AT: u64 = 0x7E57_0000_3000;
        let alloc = AllocState::new(0);
        let mut ops = Ops::default();
        let title = [instance(AT), instance(AT + 0x100)];
        let mut out = [[u32::MAX; 16]; 3];
        ops.push(Op::Top(Top { at: AT + 0x200, tree: Tree::stand_in(0x500), from: title.as_ptr() as u64, count: 2, to: out.as_mut_ptr() }));
        ops.executed(&alloc);
        // SAFETY: the array above, written through the pointer the list kept.
        let read = || unsafe { std::ptr::read_volatile(&raw const out) };
        assert_eq!(read()[2][..2], [0, 0], "nothing stands at either name");
        assert_eq!(read()[0][12] >> 24, 0, "hidden");
        let mut name = Ops::default();
        name.push(Op::Name { at: AT, tree: Tree::stand_in(0x600) });
        name.executed(&alloc);
        ops.executed(&alloc);
        assert_eq!((address(&read()[0]), address(&read()[1])), (0x600, 0));
        assert_eq!(read()[2][..3], [0x500, 0, u32::MAX], "the top level's own address, and nothing past it");
    }

    #[test]
    fn names_nothing_uses_end_only_after_long() {
        let mut n = Names::default();
        n.name(0x1000, Tree::stand_in(0x100));
        n.name(0x2000, Tree::stand_in(0x200));
        for _ in 0..=IDLE {
            n.instances(&mut [instance(0x2000)], |_| ());
        }
        assert_eq!(n.idle().iter().map(|t| t.address).collect::<Vec<_>>(), [0x100]);
        assert!(n.bottoms.contains_key(&0x2000) && n.bottoms.len() == 1);
    }
}
