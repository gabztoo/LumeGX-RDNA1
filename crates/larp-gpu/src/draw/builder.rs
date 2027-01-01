//! A short way to bind the programs of the title's own ray-structure builder (`crate::trees`), `LARP_BUILD_BIND`
//! (on; `0`: off; `turns`: by turns, `larp_core::turns`).
//!
//! The builder has 52 small programs. A usual frame dispatches some 230 of them, one with many new structures many times
//! that, all on the thread that records the scene of rays, and each took the way of any draw or dispatch of the title's.
//! They need little of it: constants, root views, and title memory by address; no table, sampler, constant buffer or
//! structure view ([`takes`]). Here each is bound with the same calls and values in the same order, and
//! - a root view's copy is looked up once and kept from dispatch to dispatch ([`Near`]). The way of the others asks for it
//!   up to three times a view, and forgets all it knows whenever any address of the title's gets another copy;
//! - what a program that reads by address needs is taken from the dispatch before where nothing it rests on has changed
//!   (`crate::memory::again`), and not gone through again under the table's lock.
//!
//! What a view needs brought up to date, and what a program writes, is told to the list each time as before, and barriers
//! are not touched. A dispatch with anything unusual takes the long way ([`State::bind_short`]).

use super::*;
use crate::pipeline::host::{Stage, UserWord};
use larp_shader::emit::{SLOT_FAULTS, SLOT_MEMORY, SLOT_MESH_PLACE, USER_BOX_THREADS, USER_GROUP_BASE, USER_MEMORY_BASE, USER_ROOT_VIEW};

pub(crate) static SHORT: larp_core::turns::Switch = larp_core::turns::Switch::new("LARP_BUILD_BIND", true);

/// Whether `p` asks for nothing but what [`State::bind_short`] gives.
fn takes(p: &HostPipeline) -> bool {
    p.compute && p.stages.len() == 1 && p.stages.iter().all(stage_takes)
}

fn stage_takes(stage: &Stage) -> bool {
    let plan = &stage.plan;
    let word = |w: &UserWord| match *w {
        UserWord::Bias { .. } | UserWord::End { .. } => true,
        UserWord::Value { root, .. } => root == RootType::Constants,
        UserWord::Host { kind, .. } => matches!(kind, USER_ROOT_VIEW | USER_MEMORY_BASE | USER_GROUP_BASE | USER_BOX_THREADS),
        UserWord::Table { .. } => false,
    };
    !(stage.walks_listed || stage.heap_structures || plan.lists || plan.structures || plan.exposure)
        && plan.table_used.is_empty()
        && plan.tables.is_empty()
        && plan.user.iter().all(word)
        && stage.root_cbvs.is_empty()
        // (Under the first slot of the layer's own.)
        && stage.root_srvs.iter().all(|&(slot, _)| slot == SLOT_MEMORY || slot < SLOT_MESH_PLACE)
        && stage.root_uavs.iter().all(|&(slot, _)| slot == SLOT_FAULTS)
}

const SLOTS: usize = 64;

/// The host copies of the last addresses bound this way, one a slot by a hash of the address, and where a structure of the
/// title's that holds the address ends.
///
/// A copy stands in the frame it was found in, while no change was told for its address
/// (`crate::descriptor::stage::changes_in`) and nothing came into or left the memory of the title's structures
/// (`crate::trees::held_changes`; what leaves it is not told whole). An end is of that memory alone.
#[derive(Default)]
pub(super) struct Near {
    copies: Vec<Option<(u64, std::sync::Arc<crate::shadow::Shadow>)>>,
    filled: bool,
    ends: Vec<Option<(u64, Option<u64>)>>,
    frame: u64,
    seq: u64,
    held: u64,
    ready: Option<crate::memory::Kept>,
}

impl Near {
    /// What a program finds title memory by, where what it was given last stands.
    pub(super) fn again(&self, list: &HostList, heap: &crate::descriptor::host::HostHeap, writes: bool) -> Option<crate::memory::Ready> {
        self.ready.as_ref().and_then(|kept| crate::memory::again(kept, list, heap, writes))
    }

    pub(super) fn keep(&mut self, list: &HostList, heap: &crate::descriptor::host::HostHeap, writes: bool, ready: Option<crate::memory::Ready>) {
        self.ready = ready.map(|ready| crate::memory::Kept::new(list, heap, writes, ready));
    }

    pub(super) fn clear(&mut self) {
        if std::mem::take(&mut self.filled) {
            self.copies.iter_mut().for_each(|c| *c = None);
        }
        self.ready = None;
    }

    fn slot(address: u64) -> usize {
        ((address ^ address >> 17).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 58) as usize % SLOTS
    }

    /// Lets go what does not stand any more.
    fn look(&mut self) {
        // (Each read before anything is asked for: a change not seen here moves its count after.)
        let (held, seq, frame) = (crate::trees::held_changes(), crate::descriptor::stage::seq(), crate::frame::current());
        if self.ends.is_empty() {
            self.copies.resize_with(SLOTS, || None);
            self.ends.resize(SLOTS, None);
        }
        if held != self.held {
            self.ends.fill(None);
        }
        if (held, frame) != (self.held, self.frame) {
            self.copies.iter_mut().for_each(|c| *c = None);
            self.filled = false;
        } else if seq != self.seq && self.filled {
            let told = crate::descriptor::stage::changes_in(self.seq, seq);
            for copy in &mut self.copies {
                let met = |at: u64| told.as_ref().is_none_or(|told| told.iter().any(|&(start, end)| start <= at && at < end));
                if copy.as_ref().is_some_and(|(at, _)| met(*at)) {
                    *copy = None;
                }
            }
        }
        (self.held, self.seq, self.frame) = (held, seq, frame);
    }

    /// What `crate::shadow::find(address, 1)` gives.
    pub(super) fn find(&mut self, address: u64) -> Option<&std::sync::Arc<crate::shadow::Shadow>> {
        // (As [`Memo::find_kept`]: the one copy of the fed heap.)
        if let Some(fed) = crate::heapfeed::copy_holding(address, 1) {
            return Some(fed);
        }
        self.look();
        let i = Near::slot(address);
        match &self.copies[i] {
            Some((at, copy)) if *at == address => copy.used_again(),
            _ => {
                self.copies[i] = Some((address, crate::shadow::find(address, 1)?));
                self.filled = true;
            }
        }
        self.copies[i].as_ref().map(|(_, copy)| copy)
    }

    /// `crate::trees::end_at`.
    pub(super) fn end_at(&mut self, address: u64) -> Option<u64> {
        self.look();
        let i = Near::slot(address);
        match self.ends[i] {
            Some((at, end)) if at == address => end,
            _ => {
                let end = crate::trees::end_at(address);
                self.ends[i] = Some((address, end));
                end
            }
        }
    }

    /// The bytes a root view of `address` begins early by, on 16 ([`view_bias`]). (A buffer begins on 64 KiB.)
    fn early(&mut self, address: u64) -> Option<(u64, u64)> {
        let copy = self.find(address)?;
        Some((copy.gpu(address) & 15, copy.left(address)))
    }
}

impl State {
    /// [`State::bind`] of a dispatch of the title's own structure builder behind the head ([`State::bind_head`]). `None`,
    /// with nothing done: it is to take the long way.
    pub(super) fn bind_short(&mut self, list: &HostList, p: &HostPipeline) -> Option<bool> {
        if !*p.short.get_or_init(|| takes(p)) {
            return None;
        }
        let heap = match self.heaps[0] {
            0 => return None,
            h => crate::descriptor::heap(h as This),
        };
        let host = heap.host()?;
        // (Lent out: what follows needs the rest of the state.)
        let mut near = std::mem::take(&mut self.near);
        let bound = self.bind_near(list, &p.stages[0], (heap, host), &mut near);
        self.near = near;
        Some(bound)
    }

    fn view_at(&self, slot: u8) -> Option<u64> {
        match self.compute.get(usize::from(slot)) {
            Some(&Root::View(address, _)) => Some(address),
            _ => None,
        }
    }

    fn bind_near(
        &mut self,
        list: &HostList,
        stage: &Stage,
        heap: (&crate::descriptor::Heap, &crate::descriptor::host::HostHeap),
        near: &mut Near,
    ) -> bool {
        let (t, plan) = (stage.translated(), &stage.plan);
        let writes = t.stores;
        let memory = if plan.memory {
            let by_address = writes && t.stores_by_address;
            let kept = near.ready.as_ref().and_then(|kept| crate::memory::again(kept, list, heap.1, by_address));
            let Some(ready) = kept.or_else(|| self.memory_ready(list, true, by_address, &t.host.user_data)) else {
                once!("draw: dropped, its shader reads title memory by address and no view heap holds its views");
                return false;
            };
            if kept.is_none() {
                near.ready = Some(crate::memory::Kept::new(list, heap.1, by_address, ready));
            }
            Some(ready)
        } else {
            None
        };
        if let Some((param, dwords)) = stage.user_data {
            let mut values = std::mem::take(&mut self.scratch.values);
            values.clear();
            values.resize(dwords as usize, 0);
            let mut whole = true;
            for &w in &plan.user {
                let (index, value) = match w {
                    UserWord::Bias { index, slot } => (index, self.early_word(slot, near)),
                    UserWord::End { index, slot, biased } => {
                        self.upload_placed(list, true, slot);
                        (index, self.end_word(slot, biased, near))
                    }
                    UserWord::Host { index, kind: USER_ROOT_VIEW, slot, .. } => {
                        let address = self.view_at(slot).filter(|&a| a != 0);
                        let Some((view, _, there)) = self.root_uav_slot_in(list, heap, address, writes, Some(near)) else {
                            whole = false;
                            break;
                        };
                        if !there && address.is_some() {
                            once!(slot, address = format_args!("{address:x?}"), "root view: the title's structure builder writes memory that has no copy; that stage is left out");
                            whole = false;
                            break;
                        }
                        (index, view)
                    }
                    UserWord::Host { index, kind, .. } if kind == USER_MEMORY_BASE => (index, memory.map_or(0, |m| m.base)),
                    // (Set between the parts of a large dispatch, or by the dispatch itself.)
                    UserWord::Host { index, .. } => (index, 0),
                    UserWord::Value { index, slot, root, dword } => (index, self.user_value(true, slot, root, dword)),
                    // (None: [`takes`].)
                    UserWord::Table { index, slot, dword } => (index, self.user_value(true, slot, RootType::Table, dword)),
                };
                values[index as usize] = value;
            }
            if whole {
                // SAFETY: an open list; `values` covers the parameter.
                unsafe { self.sent.constants(list, true, param, &values) };
            }
            self.scratch.values = values;
            if !whole {
                return false;
            }
        }
        for &(slot, param) in &stage.root_srvs {
            if slot == SLOT_MEMORY {
                if let Some(m) = &memory {
                    // SAFETY: an open list; the directory lives as long as the process and the list holds it.
                    unsafe { self.sent.set(list, true, param, Arg::Srv, m.directory) };
                }
                continue;
            }
            let gpu = match self.compute.get(usize::from(slot)) {
                Some(&Root::View(address, size)) => self.near_srv(list, (address, size), plan.biased(slot), near),
                _ => {
                    once!(slot, "root view: a shader reads one the title did not set");
                    None
                }
            };
            if !root_srv_at(&mut self.sent, list, gpu, param, true) {
                return false;
            }
        }
        for &(_, param) in &stage.root_uavs {
            if let Some(m) = &memory {
                // SAFETY: an open list; the buffer lives as long as the process and the list holds it.
                unsafe { self.sent.set(list, true, param, Arg::Uav, m.faults) };
            }
        }
        true
    }

    /// [`view_bias`].
    fn early_word(&self, slot: u8, near: &mut Near) -> u32 {
        let Some(address) = self.view_at(slot) else { return 0 };
        if self.in_upload_block(address) {
            return (address & 15) as u32;
        }
        near.early(address).map_or(0, |(early, _)| early as u32)
    }

    /// [`view_end`].
    fn end_word(&self, slot: u8, biased: bool, near: &mut Near) -> u32 {
        match self.view_at(slot) {
            Some(address) if !crate::shadow::in_null_page(address) && !self.in_upload_block(address) => {
                near.early(address).map_or(0, |(early, left)| end_word(early, left, biased))
            }
            _ => view_end(&self.compute, &self.upload_blocks, slot, biased, |_| None),
        }
    }

    /// [`State::root_srv`].
    fn near_srv(&mut self, list: &HostList, (address, size): (u64, u64), biased: bool, near: &mut Near) -> Option<u64> {
        if crate::shadow::in_null_page(address) || self.in_upload_block(address) {
            return self.root_srv(list, address, size, biased);
        }
        let copy = near.find(address)?;
        refresh_root_srv(list, copy, address, size, copy.left(address));
        let gpu = copy.gpu(address);
        match (biased, gpu & 15) {
            (true, early) => Some(gpu - early),
            (false, 0) => Some(gpu),
            (false, _) => {
                once!(address = format_args!("{address:#x}"), "root SRV: not on 16 bytes, it reads zeros");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use larp_shader::emit::{HostShader, USER_VIEW_BIAS, USER_VIEW_END, UserData};

    const CONSTANTS: RootType = RootType::Constants;
    const EARLY: RootType = RootType::Other(USER_VIEW_BIAS);
    const VIEW: RootType = RootType::Other(USER_ROOT_VIEW);
    const END: RootType = RootType::Other(USER_VIEW_END);
    const BASE: RootType = RootType::Other(USER_MEMORY_BASE);
    const THREADS: RootType = RootType::Other(USER_BOX_THREADS);

    /// Bindings of the builder's programs, as translated: root views read (by address: 254), and the user data's words.
    #[allow(clippy::type_complexity)]
    fn layouts() -> Vec<(&'static [u8], Vec<(RootType, u8, u32)>)> {
        let c = |slot, n: u32| (0..n).map(move |k| (CONSTANTS, slot, k));
        let views = |slots: &'static [u8]| slots.iter().flat_map(|&s| [(EARLY, s, 0), (VIEW, s, 0)]);
        let read = |slots: &'static [u8]| slots.iter().flat_map(|&s| [(EARLY, s, 0), (END, s, 0)]);
        let base = || [(BASE, 0, 0)];
        vec![
            (&[], c(2, 1).chain(views(&[0, 1])).collect()),
            (&[], c(6, 1).chain(views(&[0])).collect()),
            (&[], c(8, 2).chain(views(&[0, 7, 6, 2, 3, 1, 5, 4])).collect()),
            (&[], c(0, 4).chain([(THREADS, 0, 0)]).chain(views(&[1, 2])).collect()),
            (&[254], c(3, 3).chain(base()).chain(views(&[0, 1, 2])).collect()),
            (&[254], c(2, 6).chain(base()).collect()),
            (&[0, 254], [(EARLY, 0, 0), (BASE, 0, 0)].to_vec()),
            (&[0, 254], c(2, 1).chain(views(&[1])).chain(read(&[0])).chain(base()).collect()),
            (&[0], c(2, 2).chain(read(&[0])).chain(views(&[1])).collect()),
            (&[5, 254], c(8, 13).chain([(THREADS, 0, 0)]).chain(views(&[4])).chain(read(&[5])).chain(base()).collect()),
            (&[6, 5, 7, 254], c(8, 13).chain(read(&[6, 5])).chain([(EARLY, 7, 0)]).chain(base()).chain(views(&[0, 4])).collect()),
        ]
    }

    fn program((srvs, words): (&[u8], Vec<(RootType, u8, u32)>)) -> HostShader {
        let mut host = Stage::nothing_for_test();
        host.root_srvs = srvs.to_vec();
        host.root_uavs = if srvs.contains(&SLOT_MEMORY) { vec![SLOT_FAULTS] } else { Vec::new() };
        host.user_data = words.into_iter().zip(0..).map(|((root, slot, dword), index)| UserData { index, root, slot, dword }).collect();
        host
    }

    /// The builder's own, where `BVH_DLL` names its library and `LARP_RT_LOWERED=1` is set.
    fn real_programs() -> Vec<HostShader> {
        let Some(path) = std::env::var_os("BVH_DLL").filter(|_| larp_shader::emit::lowered_walks()) else { return Vec::new() };
        let dll = std::fs::read(path).expect("the builder's library");
        let (mut at, mut all) = (0, Vec::new());
        while let Some(n) = dll[at..].windows(4).position(|w| w == b"DXBC") {
            at += n;
            let size = u32::from_le_bytes(dll[at + 24..at + 28].try_into().unwrap()) as usize;
            all.push(larp_shader::emit::translate(&dll[at..at + size]).expect("the program translates"));
            at += size;
        }
        assert_eq!(all.len(), 52);
        all
    }

    struct Random(u64);
    impl Random {
        fn below(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) % n
        }
        fn one<T: Copy>(&mut self, of: &[T]) -> T {
            of[self.below(of.len() as u64) as usize]
        }
    }

    fn title_memory(len: usize) -> u64 {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        let at = (0x9_0000_0000usize..0xD_0000_0000).step_by(1 << 28).find(|&at| {
            // SAFETY: new memory, where the addresses are free; never given back (a test's).
            !unsafe { VirtualAlloc(at as *const _, len, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) }.is_null()
        });
        at.expect("addresses below 64 GiB") as u64
    }

    /// What a bind gave the list, its slots by the order they were taken in.
    #[derive(Debug, PartialEq)]
    struct Gave {
        bound: bool,
        asked: Vec<(u32, u8, u64)>,
        words: Vec<u32>,
        slots: Vec<(u64, usize, Option<usize>)>,
        steps: [usize; 5],
    }

    fn bind(state: &mut State, list: &HostList, stage: &Stage, short: bool) -> Gave {
        ASKED_FOR_TEST.take();
        let bound = if short {
            assert!(stage_takes(stage));
            let heap = crate::descriptor::heap(state.heaps[0] as This);
            let mut near = std::mem::take(&mut state.near);
            let bound = state.bind_near(list, stage, (heap, heap.host().unwrap()), &mut near);
            state.near = near;
            bound
        } else {
            state.bind_stages(list, std::slice::from_ref(stage), "a test's", true)
        };
        let nth = |slot: u32| state.dynamic.iter().position(|d| d.1 == slot).expect("a slot of the list's");
        // (One left out has not come to its own.)
        let mut words = stage.user_data.filter(|_| bound).map_or(Vec::new(), |(param, _)| state.sent.at(true, param).words.clone());
        for w in &stage.plan.user {
            if let UserWord::Host { index, kind: USER_ROOT_VIEW, .. } = *w
                && let Some(word) = words.get_mut(index as usize)
            {
                *word = nth(*word) as u32;
            }
        }
        let mut slots: Vec<_> = state
            .root_uav_slots
            .iter()
            .map(|(&(_, at, _), (slot, copy))| (at, nth(*slot), copy.as_ref().map(|c| std::sync::Arc::as_ptr(c) as usize)))
            .collect();
        slots.sort_unstable();
        // (The block the list handed out lies in memory of its own list.)
        let mut asked = ASKED_FOR_TEST.take();
        for (.., value) in &mut asked {
            let block = state.upload_blocks.iter().filter_map(|b| Some((b.copy.as_ref()?.2, b.len)));
            if let Some((at, _)) = block.into_iter().find(|&(at, len)| at <= *value && *value - at < len) {
                *value = 1 << 60 | (*value - at);
            }
        }
        Gave { bound, asked, words, slots, steps: list.steps_for_test() }
    }

    /// The builder's recorded bindings and, where they are there, its own programs, each many times with addresses of all
    /// kinds, while structures come and go: the long way and the short one give the list the same, in the same order.
    #[test]
    fn the_short_way_gives_what_the_long_one_does() {
        let _alone = crate::memory::alone_for_test();
        let Some(host) = crate::host::host() else {
            assert!(std::env::var_os("LARP_WARP").is_none(), "LARP_WARP is set, and no software device was made");
            return;
        };
        let real = real_programs();
        let mut programs: Vec<HostShader> = layouts().into_iter().map(program).collect();
        programs.extend(real);
        let mut stages = Vec::new();
        for p in programs {
            for (stores, by_address) in [(true, true), (true, false), (false, false)] {
                stages.push(Stage::of_host_for_test(p.clone(), stores, by_address));
            }
        }
        assert!(stages.iter().all(stage_takes));

        let mut random = Random(0x5EED_1234_ABCD);
        // Memory of each kind: the structures', a buffer the card owns, the title's own with its buffers.
        let trees = (0xD_4000_0000u64, 0xD_4800_0000u64);
        let pool = 0xC_7000_0000u64;
        let (buffer, _heap) = host.uav_buffer_in_heap(crate::hostmem::Pool::Copies, 1 << 20, 0).expect("a buffer");
        crate::shadow::Shadow::known_for_test(&buffer, 0x100, pool, 0xF_0000);
        let own = title_memory(4 << 20);
        let title_buffer = |n: u64| crate::shadow::register(0x5150_0000 + n as usize, own + n * 0x4_0000, 0x2_0000);
        (0..4).for_each(title_buffer);
        let block = 0xF_1234_0000u64;
        let tree = |k: u64| trees.0 + 0x1_0000 * 3 * k + 0x100 * k;
        (0..16).for_each(|k| crate::trees::hold_for_test(trees, tree(k), Some(0x8000)));
        let mut places: Vec<u64> = (0..16).flat_map(|k| [tree(k), tree(k) + 0x40, tree(k) + 0x7FFC]).collect();
        places.extend((0..4).flat_map(|k| [pool + k * 0x3_0000, pool + k * 0x3_0000 + 0x1_0004, own + k * 0x4_0000 + 0x40, own + k * 0x4_0000 + 0x1_0004]));
        places.extend([own, own + 0x1234, own + 0x3F_FFF0, block, block + 0x24, 0, 0x8, 0x7_0000_0000_0000]);

        // Without windows made for what a dispatch names, as in play; and with them.
        for guessed in [false, true] {
            crate::memory::GUESSED_FOR_TEST.set(Some(guessed));
            let heap = crate::descriptor::test_view_heap();
            let mut sides = [(State::default(), host.new_list().unwrap()), (State::default(), host.new_list().unwrap())];
            for (state, _) in &mut sides {
                state.set_heaps(&[std::ptr::from_ref(heap.as_ref()).cast()]);
                // (No root signature is set: what goes to the list is noted alone.)
                state.sent.quiet = true;
                state.upload_block(block, 0x4000);
            }
            let other = host.new_list().unwrap();
            let (mut ran, mut left_out, mut kept) = (0, 0, 0);
            for step in 0..6_000 {
                if random.below(4) == 0 {
                    for slot in 0..9 {
                        let root = match random.below(12) {
                            0 => Root::None,
                            1 | 2 => Root::Constants((0..20).map(|_| random.below(1 << 32) as u32).collect()),
                            _ => Root::View(random.one(&places), random.one(&[0, 0, 0x40, 0x9000])),
                        };
                        sides.iter_mut().for_each(|(state, _)| set(&mut state.compute, slot, root.clone()));
                    }
                }
                match random.below(40) {
                    0 => crate::trees::hold_for_test(trees, tree(random.below(16)), Some(random.one(&[0x8000, 0x4000, 0x2_8000]))),
                    1 => crate::trees::hold_for_test(trees, tree(random.below(16)), None),
                    2 => title_buffer(random.below(4)),
                    // What the title's work has a list do between two dispatches.
                    3 => sides.iter().for_each(|(_, list)| list.defer(|| {})),
                    // Another list has memory reached by address: a copy with a number both lists have not seen.
                    4..6 => {
                        let _ = crate::memory::stand_in(&other, own + 0x4_0000 * random.below(4), 0x80);
                    }
                    _ => {}
                }
                let stage = &stages[random.below(stages.len() as u64) as usize];
                let short_first = random.below(2) == 0;
                let mut gave = [None, None];
                for short in [short_first, !short_first] {
                    let (state, list) = &mut sides[usize::from(short)];
                    if short && let Some(k) = &state.near.ready {
                        kept += u32::from(crate::memory::again(k, list, heap.host().unwrap(), false).is_some());
                    }
                    gave[usize::from(short)] = Some(bind(state, list, stage, short));
                }
                let [long, short] = gave.map(Option::unwrap);
                assert_eq!(long, short, "step {step}, guessed {guessed}, words {:?}", stage.plan.user);
                if long.bound { ran += 1 } else { left_out += 1 }
            }
            println!("guessed {guessed}: {ran} bound, {left_out} left out both ways, {kept} times nothing by address had changed");
            assert!(ran > 500 && left_out > 100 && (kept > 500) != guessed);
        }
        crate::memory::GUESSED_FOR_TEST.set(None);
        crate::trees::hold_for_test(trees, trees.0, None);
    }

    /// Another thread changes what the short way keeps while it binds: structures come and go, buffers get other copies, a list
    /// has memory reached by address. What was found in the middle of a change is not compared, but it may not
    /// be held on to: with that thread at rest both ways give the same places, and no page waits to be shown.
    #[test]
    fn nothing_found_during_another_threads_change_is_kept() {
        let _alone = crate::memory::alone_for_test();
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
        let Some(host) = crate::host::host() else {
            assert!(std::env::var_os("LARP_WARP").is_none(), "LARP_WARP is set, and no software device was made");
            return;
        };
        crate::memory::GUESSED_FOR_TEST.set(Some(false));
        let trees = (0xD_6000_0000u64, 0xD_6800_0000u64);
        let tree = |k: u64| trees.0 + 0x3_0000 * k;
        let own = title_memory(1 << 20);
        let title_buffer = |n: u64, len: u64| crate::shadow::register(0x5250_0000 + n as usize, own + n * 0x4_0000, len);
        (0..8).for_each(|k| crate::trees::hold_for_test(trees, tree(k), Some(0x8000)));
        (0..4).for_each(|n| title_buffer(n, 0x2_0000));
        let mut places: Vec<u64> = (0..8).flat_map(|k| [tree(k), tree(k) + 0x40, tree(k) + 0x7FFC]).collect();
        places.extend((0..4).flat_map(|n| [own + n * 0x4_0000 + 0x40, own + n * 0x4_0000 + 0x1_8004]));
        let stages: Vec<Stage> = layouts().into_iter().map(|l| Stage::of_host_for_test(program(l), true, true)).collect();

        // Odd: in the middle of a change.
        let (turn, over) = (AtomicU64::new(0), AtomicBool::new(false));
        let (mut quiet, mut met, mut stood) = (0u32, 0u32, 0u32);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let (mut random, other) = (Random(0xC4A9_6E55), host.new_list().unwrap());
                // (Each takes a number of the table for a new copy, and with no frame's end none comes back: other tests need some.)
                let mut stand_ins = 0;
                while !over.load(SeqCst) {
                    turn.fetch_add(1, SeqCst);
                    match random.below(6) {
                        0 | 1 => crate::trees::hold_for_test(trees, tree(random.below(8)), None),
                        2 | 3 => crate::trees::hold_for_test(trees, tree(random.below(8)), Some(random.one(&[0x8000, 0x4000, 0x2_8000]))),
                        4 => title_buffer(random.below(4), random.one(&[0x2_0000, 0x1_0000])),
                        _ if stand_ins < 100 => {
                            stand_ins += 1;
                            let _ = crate::memory::stand_in(&other, own + 0x4_0000 * random.below(4), 0x80);
                        }
                        _ => {}
                    }
                    turn.fetch_add(1, SeqCst);
                    // Long enough at rest for some binds.
                    let until = std::time::Instant::now() + std::time::Duration::from_micros(random.below(120));
                    while std::time::Instant::now() < until {
                        std::hint::spin_loop();
                    }
                }
            });
            // (Whatever fails, the other thread ends.)
            struct End<'a>(&'a AtomicBool);
            impl Drop for End<'_> {
                fn drop(&mut self) {
                    self.0.store(true, SeqCst);
                }
            }
            let _end = End(&over);
            let mut random = Random(0x7EAD_0002);
            let heap = crate::descriptor::test_view_heap();
            for round in 0..60 {
                let mut sides = [(State::default(), host.new_list().unwrap()), (State::default(), host.new_list().unwrap())];
                for (state, _) in &mut sides {
                    state.set_heaps(&[std::ptr::from_ref(heap.as_ref()).cast()]);
                    state.sent.quiet = true;
                }
                for step in 0..400 {
                    // (Either way a list keeps a view's slot, with the copy it was made of, to its end: one made in the middle
                    // of a change would tell the two lists apart from then on.)
                    sides.iter_mut().for_each(|(state, _)| state.root_uav_slots.clear());
                    for slot in 0..9 {
                        let root = if random.below(4) == 0 { Root::Constants(vec![step; 20]) } else { Root::View(random.one(&places), 0) };
                        sides.iter_mut().for_each(|(state, _)| set(&mut state.compute, slot, root.clone()));
                    }
                    let stage = &stages[random.below(stages.len() as u64) as usize];
                    // The words with, for a view's slot, what the slot shows.
                    let mut gave = |short: bool| {
                        let (state, list) = &mut sides[usize::from(short)];
                        let bound = bind(state, list, stage, short).bound;
                        let words = stage.user_data.filter(|_| bound).map_or(Vec::new(), |(param, _)| state.sent.at(true, param).words.clone());
                        let shown = |word: u32| {
                            let of = state.root_uav_slots.iter().find(|(_, (slot, _))| *slot == word);
                            of.map(|(&(_, at, _), (_, copy))| (at, copy.as_ref().map(|c| std::sync::Arc::as_ptr(c) as usize)))
                        };
                        let view = |n: usize| stage.plan.user.iter().any(|w| matches!(*w, UserWord::Host { index, kind: USER_ROOT_VIEW, .. } if index as usize == n));
                        let words: Vec<_> = words.iter().enumerate().map(|(n, &w)| if view(n) { (0, shown(w)) } else { (w, None) }).collect();
                        (bound, words)
                    };
                    let before = (turn.load(SeqCst), crate::trees::held_changes());
                    let short = gave(true);
                    let waits = crate::trees::pages_wait();
                    // (Another test's structures count as well.)
                    let same = before == (turn.load(SeqCst), crate::trees::held_changes()) && before.0 % 2 == 0;
                    if same && stage.plan.memory {
                        assert!(!waits, "round {round}, step {step}: a page is not shown yet");
                        stood += 1;
                    }
                    let long = gave(false);
                    if same && before == (turn.load(SeqCst), crate::trees::held_changes()) {
                        assert_eq!(short, long, "round {round}, step {step}, words {:?}", stage.plan.user);
                        quiet += 1;
                    } else {
                        met += 1;
                    }
                }
            }
        });
        println!("{quiet} binds compared with the other thread at rest ({stood} by address looked at), {met} met a change");
        assert!(quiet > 1_000 && met > 1_000 && stood > 300);
        crate::memory::GUESSED_FOR_TEST.set(None);
        (0..8).for_each(|k| crate::trees::hold_for_test(trees, tree(k), None));
    }

    /// What a bind takes each way, in structures' memory, with a call of 16 new structures every 60 dispatches.
    #[test]
    #[ignore = "a benchmark"]
    fn benchmark_both_ways() {
        let host = crate::host::host().expect("a device");
        crate::memory::GUESSED_FOR_TEST.set(Some(false));
        let trees = (0xD_5000_0000u64, 0xD_5800_0000u64);
        let stages: Vec<Stage> = layouts().into_iter().map(|l| Stage::of_host_for_test(program(l), true, false)).collect();
        let mut took = [std::time::Duration::ZERO; 2];
        const ROUNDS: u64 = 400;
        let heap = crate::descriptor::test_view_heap();
        for round in 0..ROUNDS {
            let short = round % 2 == 1;
            let (mut state, list) = (State::default(), host.new_list().unwrap());
            state.set_heaps(&[std::ptr::from_ref(heap.as_ref()).cast()]);
            state.sent.quiet = true;
            (0..16).for_each(|k| crate::trees::hold_for_test(trees, trees.0 + 0x3_0000 * k, Some(0x8000)));
            let mut at = 0u64;
            for n in 0..60usize {
                for slot in 0..9 {
                    at = (at + 7) % 16;
                    let root = if slot == 8 || slot == 2 && n % 3 != 0 { Root::Constants(vec![n as u32; 20]) } else { Root::View(trees.0 + 0x3_0000 * at + 0x40 * u64::from(slot), 0) };
                    set(&mut state.compute, slot, root);
                }
                let stage = &stages[n % stages.len()];
                let from = std::time::Instant::now();
                if short {
                    let heap = crate::descriptor::heap(state.heaps[0] as This);
                    let mut near = std::mem::take(&mut state.near);
                    state.bind_near(&list, stage, (heap, heap.host().unwrap()), &mut near);
                    state.near = near;
                } else {
                    state.bind_stages(&list, std::slice::from_ref(stage), "a test's", true);
                }
                took[usize::from(short)] += from.elapsed();
                ASKED_FOR_TEST.take();
            }
        }
        println!("us a bind, long and short: {:?}", took.map(|t| t.as_secs_f64() * 1e6 / (ROUNDS / 2 * 60) as f64));
    }

    /// Anything the short way does not give has the stage take the long one.
    #[test]
    fn a_stage_with_anything_else_takes_the_long_way() {
        let of = |change: fn(&mut HostShader)| {
            let mut host = program(layouts().swap_remove(4));
            change(&mut host);
            stage_takes(&Stage::of_host_for_test(host, true, true))
        };
        assert!(of(|_| {}));
        assert!(!of(|h| h.root_srvs.push(larp_shader::emit::SLOT_TABLES)));
        assert!(!of(|h| h.root_srvs.push(larp_shader::emit::SLOT_STRIDES)));
        assert!(!of(|h| h.root_srvs.push(larp_shader::emit::sites::SLOT_RTAS)));
        assert!(!of(|h| h.root_uavs.push(1)));
        assert!(!of(|h| h.user_data.push(UserData { index: 30, root: RootType::Table, slot: 1, dword: 0 })));
        assert!(!of(|h| h.user_data.push(UserData { index: 30, root: RootType::Other(larp_shader::emit::USER_VIEW_ADDRESS), slot: 1, dword: 0 })));
        let with = |change: fn(&mut Stage)| {
            let mut stage = Stage::of_host_for_test(program(layouts().swap_remove(0)), true, true);
            change(&mut stage);
            stage_takes(&stage)
        };
        assert!(with(|_| {}));
        assert!(!with(|s| s.root_cbvs.push((1, 9))));
        assert!(!with(|s| s.walks_listed = true));
        assert!(!with(|s| s.heap_structures = true));
        assert!(!with(|s| s.plan.exposure = true));
    }
}
