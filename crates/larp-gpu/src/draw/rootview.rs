//! `LARP_ROOT_VIEW_ONCE`: a stage's root shader resource views, each looked up once for a bind.
//!
//! A bind needs three things of such a view: the bytes it begins early by (`USER_VIEW_BIAS`), how far it goes
//! (`USER_VIEW_END`) and where it is bound. Each found the host copy by the address again, and asked the runtime where that
//! copy's buffer begins, which the copy knows. Here all three come from one look-up a stage and view, before the stage's
//! user data is laid out. What is bound, told and brought up to date is the same.

use super::*;

pub(super) static ONCE: larp_core::turns::Switch = larp_core::turns::Switch::new("LARP_ROOT_VIEW_ONCE", false);

/// Where `address` lies in the host buffer of its copy `s`.
pub(super) fn place(s: &crate::shadow::Shadow, address: u64) -> u64 {
    if ONCE.on() || crate::cardspace::settles() {
        return s.offset(address);
    }
    // SAFETY: a live buffer.
    s.gpu(address) - unsafe { s.buffer.GetGPUVirtualAddress() }
}

/// A root shader resource view as one look-up found it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Seen {
    slot: u8,
    /// Its address past 16 bytes, where its bytes lie.
    early: u8,
    /// Its address on the card; none where it has no copy, and reads zeros.
    gpu: Option<u64>,
    /// The bytes from its address to the copy's end.
    left: u64,
}

impl Seen {
    /// As [`view_bias`].
    pub(super) fn early(&self) -> u32 {
        self.early.into()
    }

    /// As [`view_end`].
    pub(super) fn end(&self, biased: bool) -> u32 {
        if self.gpu.is_some() { end_word(self.early.into(), self.left, biased) } else { 0 }
    }

    /// The host address it is bound at ([`State::root_srv`] says when there is none).
    pub(super) fn bound(&self, address: u64, biased: bool) -> Option<u64> {
        #[cfg(feature = "diagnostics")]
        let null = |why: u8| {
            crate::nullviews::path(crate::nullviews::PATH_ROOT);
            crate::nullviews::made_null(why);
        };
        #[cfg(feature = "diagnostics")]
        use crate::descriptor::host::buffer_null;
        let Some(gpu) = self.gpu else {
            #[cfg(feature = "diagnostics")]
            if !crate::shadow::in_null_page(address) {
                null(buffer_null::NO_COPY);
            }
            return None;
        };
        match (biased, self.early) {
            (true, early) => Some(gpu - u64::from(early)),
            (false, 0) => Some(gpu),
            (false, _) => {
                once!(address = format_args!("{address:#x}"), "root SRV: not on 16 bytes, it reads zeros");
                #[cfg(feature = "diagnostics")]
                null(buffer_null::ROOT_OFF_16);
                None
            }
        }
    }
}

/// The view at `slot` among those looked up.
#[inline]
pub(super) fn seen(views: &[Seen], slot: u8) -> Option<&Seen> {
    views.iter().find(|v| v.slot == slot)
}

impl State {
    /// The root shader resource views a stage reads that the title has set, into the bind's own.
    pub(super) fn see_root_srvs(&mut self, list: &HostList, srvs: &[(u8, u32)], compute: bool) {
        for &(slot, _) in srvs {
            // (Ours have numbers the title sets no root argument at.)
            if let Some(&Root::View(address, size)) = self.roots_ref(compute).get(usize::from(slot)) {
                let seen = self.see_root_srv(list, slot, address, size);
                self.scratch.views.push(seen);
            }
        }
    }

    /// The root shader resource view at `address`: its bytes in a block the list handed out ([`UploadBlock`]), or in the
    /// host copy, brought up to date and held by the list.
    pub(super) fn see_root_srv(&mut self, list: &HostList, slot: u8, address: u64, size: u64) -> Seen {
        let nothing = Seen { slot, early: 0, gpu: None, left: 0 };
        if crate::shadow::in_null_page(address) {
            return nothing;
        }
        if self.in_upload_block(address) {
            // (On 16 bytes in title memory and in the list's alike, so its early bytes are known without memory for it.)
            let early = (address & 15) as u8;
            return match self.upload_view(list, address) {
                Some((_, _, gpu, left)) => Seen { slot, early, gpu: Some(gpu), left },
                None => {
                    once!("root view: no memory for a block the list handed out, it reads zeros");
                    Seen { early, ..nothing }
                }
            };
        }
        let Some(s) = self.memo.named(address, 1, Asker::RootSrv) else { return nothing };
        let left = s.left(address);
        refresh_root_srv(list, &s, address, size, left);
        Seen { slot, early: (place(&s, address) & 15) as u8, gpu: Some(s.gpu(address)), left }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Views in copies at the start of a buffer, behind others' bytes and off 16 bytes there, in blocks the list handed
    /// out, in memory without a copy and in the null page, for programs that add the early bytes and programs that do not:
    /// words and binds are those of a look-up for each.
    #[test]
    #[ignore = "the software device: LARP_WARP=1; run alone"]
    fn one_look_up_gives_what_three_gave() {
        let _one = crate::softdevice::one();
        let (buffer, _) = crate::host::host().unwrap().upload_buffer(crate::hostmem::Pool::Bind, 65536).unwrap();
        const COPIES: [(u64, u64, u64); 3] = [(0, 0x00e7_0000_0000, 0x1000), (0x2000, 0x00e7_0001_0000, 0x0ff4), (0x4008, 0x00e7_0002_0000, 0x1000)];
        for (base, start, len) in COPIES {
            crate::shadow::Shadow::known_for_test(&buffer, base, start, len);
        }
        const BLOCK: u64 = 0x00e8_0000_0000;
        let mut addresses: Vec<u64> = COPIES.iter().flat_map(|c| [0, 4, 8, 16, 0x7F0, c.2 - 4].map(|at| c.1 + at)).collect();
        addresses.extend([0, 4, 32, 0x7FC].map(|at| BLOCK + at));
        addresses.extend([0, 0x20, 0xFFFF]);

        let this = crate::list::test_list_on_card();
        crate::list::with_state_lazy(this, |list, state| {
            state.upload_block(BLOCK, 0x800);
            let (mut bound, mut zeros) = (0, 0);
            // (The first round meets the block without its copy, once for each way.)
            for first in [false, true] {
                state.upload_blocks[0].copy = None;
                for &address in &addresses {
                    for biased in [false, true] {
                        let roots = [Root::View(address, 0)];
                        *state.roots(false) = vec![Root::View(address, 0)];
                        let before = |state: &mut State| {
                            ONCE.set(false);
                            state.upload_placed(list, false, 0);
                            let (blocks, memo) = (&state.upload_blocks, &mut state.memo);
                            let early = view_bias(&roots, blocks, 0, |a| memo.named(a, 1, Asker::ViewBias));
                            let end = view_end(&roots, blocks, 0, biased, |a| memo.named(a, 1, Asker::ViewBias));
                            (early, end, state.root_srv(list, address, 0, biased))
                        };
                        let once = |state: &mut State| {
                            ONCE.set(true);
                            state.scratch.views.clear();
                            state.see_root_srvs(list, &[(0, 3), (252, 4)], false);
                            assert_eq!(state.scratch.views.len(), 1);
                            let seen = *seen(&state.scratch.views, 0).unwrap();
                            (seen.early(), seen.end(biased), seen.bound(address, biased))
                        };
                        let (a, b) = if first {
                            let b = once(state);
                            (before(state), b)
                        } else {
                            let a = before(state);
                            (a, once(state))
                        };
                        assert_eq!(a, b, "{address:#x} biased {biased}");
                        *if a.2.is_some() { &mut bound } else { &mut zeros } += 1;
                    }
                }
            }
            ONCE.set(false);
            assert!(bound > 40 && zeros > 10, "{bound} {zeros}");
            state.clear();
            list.reset();
        });
    }

    /// A view that is off 16 bytes is bound from the 16 below for a program that adds the rest, else to zeros, and one
    /// without a copy has no end.
    #[test]
    fn a_view_seen_once_says_its_words() {
        let view = Seen { slot: 2, early: 4, gpu: Some(0x1004), left: 60 };
        assert_eq!((view.early(), view.end(true), view.bound(0x5004, true)), (4, 64, Some(0x1000)));
        assert_eq!((view.end(false), view.bound(0x5004, false)), (0, None));
        let none = Seen { gpu: None, left: 0, ..view };
        assert_eq!((none.early(), none.end(true), none.bound(0x5004, true)), (4, 0, None));
        let views = [view, Seen { slot: 7, ..none }];
        assert_eq!((seen(&views, 7), seen(&views, 3)), (Some(&views[1]), None));
    }
}
