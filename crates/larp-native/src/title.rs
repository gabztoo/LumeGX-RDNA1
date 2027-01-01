//! The title's own functions and globals a draw of ours goes on using, by offset in the image of the one supported
//! build. They are called on the title's recording thread, with the context they belong to, and never while the host
//! list is lent (some call back into the title's list).

use crate::border::Work;
use crate::context::{Context, at};
use crate::cut::CUTS;

/// A function of the title's, with its first bytes, which are compared before it is called for the first time.
#[derive(Clone, Copy, Debug)]
pub struct Named {
    pub rva: u32,
    pub entry: &'static [u8],
}

const fn named(rva: u32, entry: &'static [u8]) -> Named {
    Named { rva, entry }
}

/// Opens a list for a context's queue; everything counts as changed then.
const OPEN_LIST: Named = named(0x018_8430, &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x28]);
/// Finds or makes a pipeline by its key.
const LOOK_UP: Named = named(0x0B5_A5D0, &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x58]);
/// Give a slot's bytes that are still to be sent a place in the context's page, and an object over them.
const SEND_VIEW: Named = named(0x4D9_F1F0, &[0x48, 0x81, 0xC1, 0x80, 0x27, 0x01, 0x00, 0xE9, 0x04, 0, 0, 0]);
const SEND_CONSTANTS: Named = named(0x4D9_F500, &[0x48, 0x81, 0xC1, 0x80, 0x27, 0x01, 0x00, 0xE9, 0x04, 0, 0, 0]);
/// Sends a queue's waiting barriers.
const SEND_BARRIERS: Named = named(0x4E3_4010, &[0xE9, 0x0B, 0, 0, 0]);
/// Notes that a context needs a part of a texture in a state from here on.
const TRANSITION: Named = named(0x4DB_CE00, &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0x08, 0x01, 0, 0]);

/// The functions, for the check of the image.
pub const FUNCTIONS: [Named; 6] = [OPEN_LIST, LOOK_UP, SEND_VIEW, SEND_CONSTANTS, SEND_BARRIERS, TRANSITION];

/// Globals: null records (addresses of five of views, five of unordered ones, one of constants); index buffers that
/// make triangles of fans and of quads; the buffer the title's addresses lie in, and the address it begins at; the depth
/// states by their row; how many textures have their states followed.
const NULL_VIEWS: u32 = 0x75E_7540;
const NULL_UNORDERED: u32 = 0x75E_7570;
const NULL_CONSTANTS: u32 = 0x75E_7598;
const QUAD_INDICES: u32 = 0x75E_77C8;
const FAN_INDICES: u32 = 0x75E_77D0;
const HEAP_BUFFER: u32 = 0x75D_F108;
const HEAP_BASE: u32 = 0x75D_F140;
const DEPTH_STATES: u32 = 0x75A_58D0;
const FOLLOWED: u32 = 0xA94_3AB8;
/// Command signatures of one draw, one indexed draw, one mesh dispatch, one dispatch.
const SIGNATURES: [u32; 4] = [0x75E_75D8, 0x75E_75E0, 0x75E_75F8, 0x75E_75F0];

type OpenList = extern "system" fn(u64) -> u64;
type LookUp = extern "system" fn(*const [u32; 8], u8) -> u64;
type Send = extern "system" fn(u64, u64, u64, u64) -> u64;
type SendBarriers = extern "system" fn(u64);
type Transition = extern "system" fn(u64, u8, u64, *const [u16; 3], u32);

/// Where they lie in a mapped image, or a test's stand-ins.
#[derive(Clone, Copy)]
pub struct Title {
    pub open_list: OpenList,
    pub look_up: LookUp,
    pub send_view: Send,
    pub send_constants: Send,
    pub send_barriers: SendBarriers,
    pub transition: Transition,
    pub null_views: usize,
    pub null_unordered: usize,
    pub null_constants: usize,
    pub quad_indices: usize,
    pub fan_indices: usize,
    pub heap_buffer: usize,
    pub heap_base: usize,
    pub depth_states: usize,
    pub followed: usize,
    pub signatures: [usize; 4],
}

/// Reads the global at `at`.
fn global<T: Copy>(at: usize) -> T {
    // SAFETY: a global of the title's image, by [`Title::of`]'s contract.
    unsafe { (at as *const T).read_volatile() }
}

impl Title {
    /// # Safety
    /// The one supported build is mapped at `base` for the rest of the run.
    pub unsafe fn of(base: usize) -> Title {
        let f = |n: Named| base + n.rva as usize;
        let g = |rva: u32| base + rva as usize;
        // SAFETY: the functions' own types, as their callers in the title use them.
        unsafe {
            use std::mem::transmute as of;
            Title {
                open_list: of::<usize, OpenList>(f(OPEN_LIST)),
                look_up: of::<usize, LookUp>(f(LOOK_UP)),
                send_view: of::<usize, Send>(f(SEND_VIEW)),
                send_constants: of::<usize, Send>(f(SEND_CONSTANTS)),
                send_barriers: of::<usize, SendBarriers>(f(SEND_BARRIERS)),
                transition: of::<usize, Transition>(f(TRANSITION)),
                null_views: g(NULL_VIEWS),
                null_unordered: g(NULL_UNORDERED),
                null_constants: g(NULL_CONSTANTS),
                quad_indices: g(QUAD_INDICES),
                fan_indices: g(FAN_INDICES),
                heap_buffer: g(HEAP_BUFFER),
                heap_base: g(HEAP_BASE),
                depth_states: g(DEPTH_STATES),
                followed: g(FOLLOWED),
                signatures: SIGNATURES.map(g),
            }
        }
    }

    /// The draw or dispatch that function `n` of [`CUTS`] is called for, with the arguments behind the context.
    pub fn work(&self, n: usize, [a, b, c, d]: [u64; 4]) -> Work {
        let kind = CUTS[n].kind;
        let read = |signature: usize, (buffer, offset): (u64, u64)| Work::Arguments { kind, signature: self.signature(signature), buffer, offset };
        match n {
            0 => Work::Vertices { vertices: a as u32, instances: b as u32, first: c as u32 },
            1 => Work::Indices { indices: a as u32, instances: 1, first: b as u32, base: c as i32 },
            2 => Work::Indices { indices: a as u32, instances: b as u32, first: c as u32, base: d as i32 },
            3 => Work::Groups(a as u32),
            4 | 6 | 8 => read((n - 4) / 2, self.in_buffer(a, b as u32)),
            5 | 7 | 9 => read((n - 5) / 2, self.in_heap(a)),
            10 => Work::Dispatch([a as u32, b as u32, c as u32]),
            11 => read(3, self.in_buffer(a, b as u32)),
            12 => read(3, self.in_heap(a.wrapping_add(u64::from(b as u32)))),
            _ => unreachable!("no such function"),
        }
    }

    /// The buffer that buffer object `object` lies in, and how far into it `offset` bytes of the object are.
    fn in_buffer(&self, object: u64, offset: u32) -> (u64, u64) {
        // SAFETY: a buffer object of the title's.
        unsafe {
            let flags = ((object + 0x10) as *const u16).read();
            let own = if flags & 0x2040 != 0 { ((object + 0x14) as *const u32).read() } else { 0 };
            (((object + 0x20) as *const u64).read(), own.wrapping_add(offset).into())
        }
    }

    /// The null record at place `n` of the row at `row`.
    pub(crate) fn null(&self, row: usize, n: usize) -> u64 {
        global(row + 8 * n)
    }

    /// The index buffer that makes triangles of a fan, or of quads.
    pub(crate) fn indices(&self, fan: bool) -> u64 {
        global(if fan { self.fan_indices } else { self.quad_indices })
    }

    /// The buffer an address of the title's heap lies in, and how far into it.
    pub(crate) fn in_heap(&self, address: u64) -> (u64, u64) {
        (global(self.heap_buffer), address.wrapping_sub(global(self.heap_base)))
    }

    pub(crate) fn signature(&self, n: usize) -> u64 {
        global(self.signatures[n])
    }

    /// Whether the context's depth state takes the depth bounds it has.
    pub(crate) fn takes_bounds(&self, c: Context) -> bool {
        let state: usize = global(self.depth_states + 8 * usize::from(c.get::<u16>(at::DEPTH_STATE)));
        state != 0 && global::<u32>(state + 0x44) != 0
    }

    /// Whether the title follows the states of the texture with this number.
    pub(crate) fn follows(&self, number: u16) -> bool {
        number.wrapping_sub(1) < global::<u16>(self.followed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cut::Kind;

    /// Each is asked for work of its own kind: the numbers in [`Title::work`] are places in [`CUTS`].
    #[test]
    fn each_draw_is_read_as_its_own_kind() {
        extern "system" fn none(_: u64) -> u64 {
            0
        }
        extern "system" fn look(_: *const [u32; 8], _: u8) -> u64 {
            0
        }
        extern "system" fn send(_: u64, _: u64, _: u64, _: u64) -> u64 {
            0
        }
        extern "system" fn barriers(_: u64) {}
        extern "system" fn transition(_: u64, _: u8, _: u64, _: *const [u16; 3], _: u32) {}
        let globals: [u64; 6] = [0x7000, 0x1_0000, 11, 12, 13, 14];
        let at = |n: usize| std::ptr::from_ref(&globals[n]) as usize;
        let title = Title {
            open_list: none,
            look_up: look,
            send_view: send,
            send_constants: send,
            send_barriers: barriers,
            transition,
            null_views: 0,
            null_unordered: 0,
            null_constants: 0,
            quad_indices: 0,
            fan_indices: 0,
            heap_buffer: at(0),
            heap_base: at(1),
            depth_states: 0,
            followed: 0,
            signatures: [at(2), at(3), at(4), at(5)],
        };
        // A buffer object with an offset of its own, and one whose offset does not count.
        let mut object = [0u64; 5];
        (object[2], object[4]) = (0x40 | 0x100 << 32, 0x9000);
        let plain = [0, 0, 0x100 << 32, 0, 0x9000u64];
        let (with, without) = (object.as_ptr() as u64, plain.as_ptr() as u64);
        for n in 0..CUTS.len() {
            let of_a_buffer = matches!(n, 4 | 6 | 8 | 11);
            // (The last is given the address in two parts.)
            let work = title.work(n, [if of_a_buffer { with } else if n == 12 { 0x1_0020 } else { 0x1_0040 }, 0x20, 3, 4]);
            assert_eq!(work.kind(), CUTS[n].kind, "{n}");
            if let Work::Arguments { signature, buffer, offset, .. } = work {
                let of = match CUTS[n].kind {
                    Kind::DrawIndirect => 11,
                    Kind::DrawIndexedIndirect => 12,
                    Kind::DispatchIndirect => 14,
                    _ => 13,
                };
                assert_eq!((signature, buffer, offset), if of_a_buffer { (of, 0x9000, 0x120) } else { (of, 0x7000, 0x40) }, "{n}");
            }
        }
        let Work::Arguments { offset, .. } = title.work(4, [without, 0x20, 0, 0]) else { panic!() };
        assert_eq!(offset, 0x20);
    }
}
