//! The hooks we place in the title's own code, by build: where each
//! function is, what its first instructions are (the signature a detour
//! checks before it writes, and what it moves), and what the function
//! means to us. Offsets are for one exact executable.

/// The ray-tracing scene's GPU pass (`larp_gpu::scenepass`): render phase 78's function
/// (0x1416EF290, from 0x14093CD10 with its argument 1) calls it once a frame, after its own bookkeeping and
/// before its tail (the structure memory freed two frames on, the frame's sets flipped), on the
/// async queue between the phase's wait and signal when the title skins its structures there, else
/// on the graphics queue. It records the skinning of the bottom levels' vertices, the rotation of
/// the top level's instance records and the top level's build; neither caller reads what it
/// returns, and it touches none of the scene's three fences.
#[derive(Debug, Clone, Copy)]
pub struct RtScenePass {
    /// `rt_scene_fill(context, a, b, c, d)`, five arguments, the fifth on the stack.
    pub fill: Function,
    /// Offsets in the image of the two lists it works through (16-byte list heads, their count
    /// the dword at +4): the frame's objects, then the objects of its second loop.
    pub lists: [usize; 2],
    /// Offsets in the image of its two calls (`call rel32`, one a queue); the instruction after
    /// each reads no register the call returns.
    pub calls: [usize; 2],
    pub scene: RtScene,
}

/// Where the title keeps the ray-tracing scene that pass would build (`larp_gpu::swrt`): offsets in the image, read only.
#[derive(Debug, Clone, Copy)]
pub struct RtScene {
    /// The tables of the objects' records, those of listed objects with the flag 1 first, each with a 16-byte head for
    /// either of two sets; and the dword that says which set is the frame's.
    pub tables: [usize; 2],
    pub set: usize,
    /// The look-up in each: `(table, out: record group and place, key address)`.
    pub find: [Function; 2],
    /// The camera's place: within its sector, and whole (four floats each).
    pub camera: [usize; 2],
    /// The address of the frame's material records (116 bytes each, one a geometry of an instance), and their count, 16 bits.
    /// Up to three of the update's come first, then the record of nothing, then those of the instances.
    pub materials: [usize; 2],
    /// Where the address of the objects' records stands (68 bytes each; the word at +52 has the object's room in its low 13 bits),
    /// and how many of them the frame took, 16 bits.
    pub objects: [usize; 2],
    pub paint: RtPaint,
    /// Where the address of the table of bones' matrices stands (48 bytes each; 0x144E333C0 gives it).
    pub bones: usize,
    /// The record of the title's own cube (0x145C0C2B0 fills it, once, at the start).
    pub own: usize,
}

/// What the title's materials are made of (`larp_gpu::swrt`, their colours): offsets in the image, read only.
#[derive(Debug, Clone, Copy)]
pub struct RtPaint {
    /// Where the address of the memory stands that material records name constants in by an offset.
    pub constants: usize,
    /// Where the address of the view heap's first slot stands.
    pub pictures: usize,
    /// The table of what the title's ray programs take of each kind of material, 48 bytes each: its count is the dword at +4, its
    /// address at +8.
    pub kinds: usize,
    /// All kinds by name, pairs of a hash and an offset: the count at +0, the address at +8; and where the address of what the
    /// offsets are from stands.
    pub names: usize,
    pub from: usize,
    /// The game clock: hour, minute and second are i32 at +0x10, +0x14, +0x18.
    pub clock: usize,
}

impl RtScenePass {
    /// Whether the bytes at `calls` are each a `call rel32` to `fill`, as `read(offset, len)` gives
    /// the image's bytes.
    pub fn calls_hold(&self, read: impl Fn(usize, usize) -> Option<Vec<u8>>) -> bool {
        self.calls.iter().all(|&at| {
            read(at, 5).is_some_and(|b| {
                let rel = i32::from_le_bytes([b[1], b[2], b[3], b[4]]) as i64;
                b[0] == 0xE8 && at as i64 + 5 + rel == self.fill.rva as i64
            })
        })
    }
}

/// Where the title decides whether a character's hair gets a box of its own in the sun's shadow tiles
/// (`apps/larp` `hairbox.rs`).
#[derive(Debug, Clone, Copy)]
pub struct HairBox {
    /// Offset in the image of the block (0x1403B10A5, entered at its first byte alone), which makes bit 28 of the hair's
    /// draw flags of three bytes that say whether the lamps' shadows are ray traced.
    pub block: usize,
    pub code: [u8; 35],
    /// Offset in the image of the pointer to the shadow map that holds only hair (0x1484DCC00). The title makes the map with
    /// its other shadow textures (0x140CC3A85), and only with ray-traced sun shadows above low; else the pointer is 0.
    pub map: usize,
}
impl HairBox {
    /// The block's first instructions asking for the map in place of the first two of the bytes: `cmp qword [map], 0;
    /// setne cl; nop`. What stands behind them stays: `or cl, [the third]`, and bit 28 made of `cl`.
    pub fn asks_for_the_map(&self) -> [u8; 15] {
        let mut c = [0x48, 0x83, 0x3D, 0, 0, 0, 0, 0x00, 0x0F, 0x95, 0xC1, 0x0F, 0x1F, 0x40, 0x00];
        c[3..7].copy_from_slice(&((self.map as i64 - (self.block as i64 + 8)) as i32).to_le_bytes());
        c
    }
}

/// The title's loops over the materials of ray-traced hits that are left out where nothing shades
/// the hits (`larp_gpu::hitloops`).
#[derive(Debug, Clone, Copy)]
pub struct HitLoops {
    /// The screen probes' call (0x14356BD00) of `bins`, whose answer 1 leads past their loop.
    pub probes: CallSite,
    /// `() -> u32`: the kinds of material, and one more for the misses.
    pub bins: Function,
    /// Behind the call: `cmp eax, 1`, and the branch into the loop where it is not.
    pub probes_way: &'static [u8],
    /// The reflections' `cmp dword [count], 0` (0x143594A70), and the branch behind it past their loop where it is.
    pub reflections: usize,
    pub asks: [u8; 7],
    pub reflections_way: &'static [u8],
    /// Offset in the image of the number of kinds of material.
    pub count: usize,
    /// The light cache's three loops (0x143575930, 0x14357B990, 0x143582A00): the call of `kinds` before each, whose
    /// answer 0 leads past it.
    pub cache: [CallSite; 3],
    /// `() -> u32`: the kinds of material.
    pub kinds: Function,
    /// Behind each of the three calls: `test eax, eax`, and the first two bytes of the branch past the loop where it is 0.
    pub cache_way: [u8; 4],
}
impl HitLoops {
    /// [`HitLoops::holds`] for the light cache's three.
    pub fn cache_holds(&self, read: impl Fn(usize, usize) -> Option<Vec<u8>>) -> bool {
        let is = |at: usize, bytes: &[u8]| read(at, bytes.len()).as_deref() == Some(bytes);
        let to = |end: usize, d: &[u8]| end as i64 + i64::from(i32::from_le_bytes([d[0], d[1], d[2], d[3]]));
        is(self.kinds.rva, self.kinds.entry)
            && to(self.kinds.rva + 6, &self.kinds.entry[2..]) == self.count as i64
            && self.cache.iter().all(|c| {
                is(c.rva, &c.bytes) && is(c.rva + 5, &self.cache_way) && to(c.rva + 5, &c.bytes[1..]) == self.kinds.rva as i64
            })
    }

    /// Whether both places are as told, as `read(offset, len)` gives the image's bytes, and name the same number.
    pub fn holds(&self, read: impl Fn(usize, usize) -> Option<Vec<u8>>) -> bool {
        let is = |at: usize, bytes: &[u8]| read(at, bytes.len()).as_deref() == Some(bytes);
        let to = |end: usize, d: &[u8]| end as i64 + i64::from(i32::from_le_bytes([d[0], d[1], d[2], d[3]]));
        is(self.probes.rva, &self.probes.bytes)
            && is(self.probes.rva + 5, self.probes_way)
            && is(self.bins.rva, self.bins.entry)
            && is(self.reflections, &self.asks)
            && is(self.reflections + 7, self.reflections_way)
            && to(self.probes.rva + 5, &self.probes.bytes[1..]) == self.bins.rva as i64
            && to(self.bins.rva + 6, &self.bins.entry[2..]) == self.count as i64
            && to(self.reflections + 7, &self.asks[2..]) == self.count as i64
    }
}

/// The title's pools of vehicles and people and what is read of one (`larp_gpu::bodies`): offsets in the image, then in an
/// entity, in what it is drawn by, and in its model. Nothing is placed or called.
#[derive(Debug, Clone, Copy)]
pub struct Bodies {
    /// The pointers to the pools of vehicles and of people. A pool begins with the address of its slots, a slot's bytes and
    /// how many there are (two dwords).
    pub pools: [usize; 2],
    /// What `kind` holds in one of each.
    pub kinds: [u8; 2],
    /// The dword that numbers the frame being drawn (0x144EE1290 returns it).
    pub frame: usize,
    /// In an entity: the byte that says what it is, its model, and what it is drawn by.
    pub kind: usize,
    pub model: usize,
    pub drawn_by: usize,
    /// In an entity and in what draws it: four rows of 16 bytes (right, ahead, up, place), the place's last word whole sectors.
    pub matrix: usize,
    /// In what draws it: the number of the last frame it was drawn in, a dword that is -1 while it is not, and where it stands
    /// ([`RtObject::location`]).
    pub drawn_in: usize,
    pub index: usize,
    pub location: usize,
    /// In a model: its box, two places of 16 bytes (0x1420A1740 hands them out).
    pub box_of_model: usize,
    /// In a pool: the address of a dword for each slot, and the bits that are all set in it while the slot is in use (0x140008BD0 asks so).
    pub states: usize,
    pub live: usize,
}

/// The title's records of its ray-tracing scene (`larp_gpu::rtbooks`): the three calls that make
/// them or feed them, and what the hooks read.
#[derive(Debug, Clone, Copy)]
pub struct RtBooks {
    /// Phase 78's own question whether a scene is there, `(set) -> u8`; without one the phase goes
    /// on to the next set. The light passes ask the same function elsewhere and must go on being
    /// told the truth.
    pub asks: CallSite,
    /// Phase 78's call of the function `(set)` that writes a set's batched geometry down.
    pub batched: CallSite,
    /// The update's call of the function `(set)` that lists the light meshes near the camera for
    /// phase 78. It copies the vertices of each mesh phase 78 has no record of.
    pub light_meshes: CallSite,
    /// Where the three calls go.
    pub calls: [usize; 3],
    /// Offsets in a set of the counts of its two lists of objects: the second has the larger ones of the interior the camera is
    /// in (0x14022C3E0), the first all others.
    pub objects: [usize; 2],
    /// Offset in a set of the count of its light meshes.
    pub listed: usize,
    /// Offset in a set of the byte that has it ask for pictures of far trees (1).
    pub tree_pictures: usize,
    /// Offset in the image of the pointer to the frame's material records (locked at `asks`).
    pub materials: usize,
    /// Offset in the image of the word that counts the records written so far this frame.
    pub materials_used: usize,
    /// `() -> u32`: how many records there is room for. Compared, then called.
    pub materials_room: Function,
    /// The bytes of a record, and the first dword of the title's own record for "no material".
    pub material: (usize, u32),
    pub near: RtNear,
    pub hold: RtHold,
}

/// Where phase 78 frees the records that no object of the frame took over, for holding them instead (`larp_gpu::rthold`).
#[derive(Debug, Clone, Copy)]
pub struct RtHold {
    /// The call of the function `(other half, free queue)`, and where it goes. It is the phase's last with the records.
    pub frees: CallSite,
    pub call: usize,
    /// Offsets in the image of the two tables' heads: two each, one a half, of 16 bytes (groups and count, two dwords, then the
    /// address of the groups); and of the dword that says which half is the frame's.
    pub tables: [usize; 2],
    pub half: usize,
    /// Offset in the image of the dword that says which half of the area the build inputs of changing things are copied into. Each run
    /// turns it, and the walk copies from the half of the run before.
    pub inputs: usize,
}
impl RtHold {
    /// As [`RtBooks::holds`], for that call.
    pub fn holds(&self, read: impl Fn(usize, usize) -> Option<Vec<u8>>) -> bool {
        let [call, a, b, c, d] = self.frees.bytes;
        read(self.frees.rva, 5).as_deref() == Some(&self.frees.bytes[..]) && call == 0xE8 && self.frees.rva as i64 + 5 + i64::from(i32::from_le_bytes([a, b, c, d])) == self.call as i64
    }
}

/// Phase 78's walk over the objects of a set, for handing it the near ones only (`larp_gpu::rtbooks`).
#[derive(Debug, Clone, Copy)]
pub struct RtNear {
    /// The call of the walk `(set)`, and where it goes.
    pub walk: CallSite,
    pub call: usize,
    /// `() -> u32`: the frame's number, which the walk compares with an object's own. Compared, then called.
    pub frame: Function,
    /// Offsets in a set of the addresses of its two lists of objects ([`RtBooks::objects`]): 24 bytes each, the object's address first.
    pub entries: [usize; 2],
    /// The camera's place that the walk measures from (three floats, whole). The sixteen bytes before it hold the same split into
    /// sectors: three floats within one, and the sector's number.
    pub camera: usize,
    /// The walk's instruction that reads it there: `vmovaps xmm0, [the place]`, its address relative to its end.
    pub measures: CallSite8,
    pub object: RtObject,
}

/// An instruction of eight bytes that ends in an address relative to its end.
#[derive(Debug, Clone, Copy)]
pub struct CallSite8 {
    pub rva: usize,
    pub bytes: [u8; 8],
}
impl CallSite8 {
    /// What it names.
    pub fn names(&self) -> i64 {
        let [.., a, b, c, d] = self.bytes;
        self.rva as i64 + 8 + i64::from(i32::from_le_bytes([a, b, c, d]))
    }
}

/// An object as the walk reads it: offsets in it, and in its table of functions.
#[derive(Debug, Clone, Copy)]
pub struct RtObject {
    pub frame: usize,
    /// A dword that is -1 in an object passed over.
    pub index: usize,
    pub kind: usize,
    /// Kinds passed over (as bits) unless bit 3 of the byte at `shown` is set.
    pub hidden: u32,
    pub shown: usize,
    pub radius: usize,
    /// A dword that says where it stands: the low half the number of an interior, below 0 outdoors (0x14022C3E0 asks it so).
    pub location: usize,
    /// `(object, out: four floats)`: the middle of its ball.
    pub middle: usize,
}

impl RtBooks {
    /// Whether the three calls and the function called are as named, as `read(offset, len)` gives
    /// the image's bytes.
    pub fn holds(&self, read: impl Fn(usize, usize) -> Option<Vec<u8>>) -> bool {
        let entry = self.materials_room.entry;
        [self.asks, self.batched, self.light_meshes].iter().zip(self.calls).all(|(site, to)| {
            let [_, a, b, c, d] = site.bytes;
            read(site.rva, 5).as_deref() == Some(&site.bytes[..])
                && site.bytes[0] == 0xE8
                && site.rva as i64 + 5 + i64::from(i32::from_le_bytes([a, b, c, d])) == to as i64
        }) && read(self.materials_room.rva, entry.len()).as_deref() == Some(entry)
    }
}

impl RtNear {
    /// As [`RtBooks::holds`], for the walk's call, the frame's number and the place the walk measures from.
    pub fn holds(&self, read: impl Fn(usize, usize) -> Option<Vec<u8>>) -> bool {
        let [call, a, b, c, d] = self.walk.bytes;
        read(self.walk.rva, 5).as_deref() == Some(&self.walk.bytes[..])
            && call == 0xE8
            && self.walk.rva as i64 + 5 + i64::from(i32::from_le_bytes([a, b, c, d])) == self.call as i64
            && read(self.frame.rva, self.frame.entry.len()).as_deref() == Some(self.frame.entry)
            && read(self.measures.rva, 8).as_deref() == Some(&self.measures.bytes[..])
            && self.measures.names() == self.camera as i64
    }
}

/// Where the title decides on a lamp's kept shadow map (`larp_gpu::lampmaps`): the four calls that
/// ask of a lamp marked "moving", and the data the hooks read.
#[derive(Debug, Clone, Copy)]
pub struct LampMaps {
    /// Two calls in the shadow manager's update of the function `(flags, flags 2) -> u8` that tells
    /// whether a lamp is marked: where the lamps are gathered, and where those with a slot get a kept
    /// map. The scene light is in rbx at both, and at the second r13 has the lamp's place in the
    /// sorted list.
    pub marked: [CallSite; 2],
    /// Two calls of the function `(kept map's or slot's record, scene light) -> u8` that tells
    /// whether the lamp changed against it: in the update, and for the lamps that come after it.
    pub changed: [CallSite; 2],
    /// Where the two pairs go.
    pub calls: [usize; 2],
    /// The records of the kept maps: their offset, how many are for lamps without a slot of their
    /// own (they come first), and the size of one.
    pub maps: usize,
    pub maps_kept: usize,
    pub map_size: usize,
    /// In a record: the lamp's key, the updates since it was seen (u16), the state (u8, 3 new or
    /// changed).
    pub map_key: usize,
    pub map_unseen: usize,
    pub map_state: usize,
    /// Offset of the counts (u16) of kept maps of the three upper sizes, the smallest first.
    pub sizes: usize,
    /// In a slot: the number of its kept map (i16, -1 none).
    pub slot_map: usize,
    /// In a place in the sorted list: the number of the kept map (i16, -1 none) and the size meant
    /// for the lamp (u8, 3 large, 2 middle, 1 small).
    pub place_map: usize,
    pub place_size: usize,
    /// In a scene light: its two words of flags, its key, and all that a shadow map depends on.
    pub light_flags: [usize; 2],
    pub light_key: usize,
    pub light_figures: [usize; 16],
    pub light_size: usize,
}

impl LampMaps {
    /// Whether the four calls are in the image as the table has them, as `read(offset, len)` gives
    /// its bytes, and go where it says.
    pub fn holds(&self, read: impl Fn(usize, usize) -> Option<Vec<u8>>) -> bool {
        let sites = self.marked.iter().map(|s| (s, self.calls[0])).chain(self.changed.iter().map(|s| (s, self.calls[1])));
        sites.into_iter().all(|(site, to)| {
            let [call, a, b, c, d] = site.bytes;
            read(site.rva, 5).as_deref() == Some(&site.bytes[..])
                && call == 0xE8
                && site.rva as i64 + 5 + i64::from(i32::from_le_bytes([a, b, c, d])) == to as i64
        })
    }
}

/// The title's buffer of the limbs of people and animals (`larp_gpu::entityfront`), and its table of
/// the ranges it has handed out of it.
#[derive(Debug, Clone, Copy)]
pub struct EntityBuffer {
    /// Offset in the image of the lock that is held while it is written.
    pub lock: usize,
    /// Offset in the image of the pointer to the table, made once; its entries and their bytes.
    pub ranges: usize,
    pub count: usize,
    pub stride: usize,
    /// In an entry: where the range ends (a dword), in units of `unit` bytes from the buffer's start.
    pub end_at: usize,
    pub unit: usize,
    /// The buffer's size.
    pub bytes: usize,
}

/// The two bit loops of the title's task graph (`apps/larp` `taskbits`).
#[derive(Debug, Clone, Copy)]
pub struct TaskBits {
    /// `sub_144E53AD0(graph, task)`, replaced whole: a task ended.
    pub ends: Function,
    /// Offset in the image of the instruction before the loop that adds a started task's row, in
    /// `sub_144E53EF0` (r11 made 0), the code from there on, and where the code goes on behind the loop.
    pub starts: usize,
    pub starts_code: &'static [u8],
    pub starts_after: usize,
    /// The loop's end: its count, its branch back, and what stands behind it.
    pub starts_end: &'static [u8],
}
impl TaskBits {
    /// Whether both places are as told, as `read(offset, len)` gives the image's bytes.
    pub fn holds(&self, read: impl Fn(usize, usize) -> Option<Vec<u8>>) -> bool {
        let is = |at: usize, bytes: &[u8]| read(at, bytes.len()).as_deref() == Some(bytes);
        is(self.ends.rva, self.ends.entry)
            && is(self.starts, self.starts_code)
            && is(self.starts_after - 17, self.starts_end)
    }
}

/// A title function to detour.
#[derive(Debug, Clone, Copy)]
pub struct Function {
    /// Its offset in the image.
    pub rva: usize,
    /// Its first whole instructions, five bytes or more: what the detour's
    /// jump displaces. None is a relative branch or a branch's target.
    pub entry: &'static [u8],
    /// Offsets in `entry` of the 32-bit displacements of RIP-relative
    /// operands.
    pub rip_relative: &'static [usize],
}

/// Streamed buffers on the card as pieces of the layer's buffers
/// (`larp_gpu` `pieces`, `apps/larp` `pieces.rs`): the title functions
/// that give a buffer object its GPU address or read one, replaced whole
/// (each with its first instructions, compared before the replacement's
/// jump is written over them), the loads of +0x18 as a GPU address
/// rewritten to read +0x38, and the title functions, globals and offsets the
/// replacements use.
#[derive(Debug, Clone, Copy)]
pub struct Pieces {
    /// `gbuf_create_resource(buf, init) -> byte`: the buffer's memory (its
    /// own allocation when `init` is null or its +0x10 is 0, with `init`'s
    /// +0 source of +8 bytes copied in), a resource object at its GPU
    /// address for a buffer that wants one, +0x18 the memory, +0x38 the GPU
    /// address or, for bind & 4, a constant-view record made from it.
    pub create: Function,
    /// `tex_lock(lock) -> byte`: points the lock at a texture's or a
    /// buffer's memory (`rage_tex_lock`: +0 the pointer, +8 and +0xC the
    /// pitches, +0x10 the resource to unmap, +0x18 the size, +0x30 the
    /// resource, +0x38 the subresource).
    pub lock: Function,
    /// `gctx_set_root_srv(context, address, size) -> size` and
    /// `cctx_set_root_srv`: store a root shader resource view's address and
    /// size in the recording context.
    pub graphics_root_view: Function,
    pub compute_root_view: Function,
    /// `xmem_bvh_title_geometry_from_drawable_q(out, geometry, opaque,
    /// own_format)`: a 48-byte ray-tracing geometry from a drawable's.
    pub bvh_geometry: Function,
    /// `gbuf_uav_alias_slot_create_q(slot, key, source) -> byte`: an
    /// unordered-access buffer over the compute graph's constants.
    pub uav_alias: Function,
    /// The thirteen `mov rdx, [reg+18h]` that load a buffer's memory as the
    /// address given to a root view setter.
    pub loads: &'static [Load],
    pub calls: PiecesCalls,
    pub globals: PiecesGlobals,
    /// In the graphics context: the root view's address and size, the
    /// dirty byte (bit 0x10), the transient page whose reference the setter
    /// lets go. In the compute context: the address, the size, the dirty
    /// byte.
    pub graphics_address_at: usize,
    pub graphics_size_at: usize,
    pub graphics_dirty_at: usize,
    pub graphics_page_at: usize,
    pub compute_address_at: usize,
    pub compute_size_at: usize,
    pub compute_dirty_at: usize,
}

/// A load in title code rewritten in place: its bytes and what they become
/// (the same length).
#[derive(Debug, Clone, Copy)]
pub struct Load {
    pub rva: usize,
    pub old: &'static [u8],
    pub new: &'static [u8],
}

/// Title functions the pieces' replacements call, by offset in the image.
#[derive(Debug, Clone, Copy)]
pub struct PiecesCalls {
    /// `xmem_alloc_gpu_memory(gpu_kind, cpu_kind, size, align) -> memory`.
    pub alloc_gpu_memory: usize,
    /// `xmem_free_gpu_memory(cpu_kind, memory)`.
    pub free_gpu_memory: usize,
    /// `gbuf_wants_d3d_resource(buf) -> byte`.
    pub wants_d3d_resource: usize,
    /// `rdev_check_hresult_fatal_q(hr)`.
    pub check_hresult: usize,
    /// `desc_view_pool_alloc_thunk(out)`: a slot of the view pool, its
    /// record's address at `out+0` (56 bytes of room).
    pub view_pool_alloc: usize,
    /// `gctx_transient_page_release_ref(context, page) -> byte`.
    pub transient_page_release: usize,
    /// `tex_get_plane_layout_cached(out, desc, bind, swizzle, plane)`: a
    /// plane's layout (0x6C8 bytes): +0x10 an array slice's bytes; per mip
    /// from +0x38, 0x70 apart: +0 the size, +8 the offset, +0x10 the dword
    /// the lock takes at +0xC, +0x1C the one it takes at +8 (the pitches).
    pub plane_layout: usize,
    /// `d3dx_format_bits_per_element_q(format) -> bits`.
    pub bits_per_element: usize,
    /// `gbuf_new_rw(count, stride, cpu_kind, init, bind, gpu_kind, format,
    /// format2, owner) -> buffer`.
    pub new_rw: usize,
    /// `gbuf_uav_alias_slot_make_views_q(views, buffer)`; the views' release
    /// `sub_141190230(views)`; `gbuf_release_q(buffer)`.
    pub alias_make_views: usize,
    pub alias_views_release: usize,
    pub buffer_release: usize,
}

/// Title globals the pieces' replacements read, by offset in the image.
#[derive(Debug, Clone, Copy)]
pub struct PiecesGlobals {
    /// `g_rdev_device` (its method +0x428 makes a resource at an address)
    /// and `g_rdev_device_main` (byte +0x18: its method +0x88 writes a
    /// constant-view record; else the record is written inline).
    pub device: usize,
    pub device_main: usize,
    /// The resource interface's identifier the creation passes, and the
    /// qword of the buffer description's format, sample count, quality and
    /// layout (`qword_14615C080`).
    pub resource_iid: usize,
    pub buffer_desc: usize,
    /// The pager's windows: A's base, their size, B's base.
    pub window_a: usize,
    pub window_size: usize,
    pub window_b: usize,
    /// The vtables a buffer object has at its creation when placed in a
    /// streamed resource (`gbuf_place_from_resource`) and when a vertex
    /// buffer (`gbuf_vertex_buffer_create`, a vertex copy's in the arena).
    pub placed_vtable: usize,
    pub vertex_vtable: usize,
}

/// The streaming pager's statements about its physical chunks, the bytes
/// the GPU reads of a streamed resource.
#[derive(Debug, Clone, Copy)]
pub struct StreamedChunks {
    /// `xmem_pager_writeback_ranges_if_unaliased_q(map)`: every store's
    /// place function ends with it, on the resource's map, once the
    /// resource is built. It walks the map's physical chunks and on the
    /// console writes their cache lines back only when the pager's two
    /// windows are one: the title's own point at which those chunks are
    /// final. The map: byte +0 the virtual chunks' count, +1 the physical
    /// chunks', chunks of 24 bytes `{source, destination, size}` from +16,
    /// the physical ones after the virtual ones; a destination is an
    /// address in window A.
    pub place: Function,
    /// Where calls of `place` return to whose physical chunks nothing on the
    /// CPU writes afterwards but through `HeapEvents::writeback`'s callers,
    /// and the resource's kind: the store's place function fixes the
    /// pointers up, calls `place` last and clears the map.
    pub final_places: &'static [(usize, &'static str)],
    /// Where the calls return to that place textures and nothing else.
    pub texture_places: &'static [usize],
    /// Where the calls return to that place ray-tracing structures: the
    /// title writes them again after that, and tells nobody.
    pub tree_places: &'static [usize],
    /// `xmem_stream_free_single_chunk_q(address, size, is_physical)`:
    /// gives one chunk's range back to the pager (its address space is
    /// free at once, for the next hand-out).
    pub release: Function,
    /// `xmem_resource_map_release_q(manager, map)`: releases a resource's
    /// chunks, the last first. Chunks under 0x801 bytes go back to the tiny
    /// slab one by one (`release` sees only a slab block that empties),
    /// and a map with a page count at +2 goes back whole
    /// (`xmem_stream_free_resource_map`), neither through `release`.
    pub release_map: Function,
    /// Offsets in the image of the title's globals: window A's base (the
    /// CPU's), the windows' size, window B's base (the GPU's).
    pub window_a: usize,
    pub window_size: usize,
    pub window_b: usize,
    /// The three functions that write the vertices of a vertex-buffer
    /// editor copy, each `fn(owner, ...)` of at most four integer
    /// arguments: `gbuf_vertex_copy_fill_q`,
    /// `gbuf_vertex_copy_fill_from_editor_q`, `gbuf_vertex_copy_fill_b_q`.
    /// The copy's memory is an allocation in the pager's windows that its
    /// vertex buffer uses in place (made before any vertex is written); the
    /// bytes are final when the function returns, with the copy at
    /// owner +32 and its memory at copy +24.
    pub vertex_copy_fills: [Function; 3],
}

/// The write-combined heap's write windows: where a buffer there is
/// written by the CPU and where it stops being written (`larp_gpu`
/// `wcheap`). `tex_lock` and `gbuf_create_resource`, whose events it hears
/// too, are replaced whole with them inside ([`Pieces`]). The lock (`rage_tex_lock`, 64 bytes): +0 the pointer, +0x18
/// the size (four bytes), +0x30 the resource, +0x3C the mode (a byte: 1
/// read, 2 write, 3 read-write, 4 discard, 5 no-overwrite). The buffer
/// (`rage_gpu_buffer`): +8 the count (four bytes), +0xC the stride (low 12
/// bits of two bytes), +0x10 mem_flags (two bytes: cpu_kind in bits 0-1,
/// bit 2 memory it owns, & 0x1F80 is 0x980 for a texture), +0x18 the
/// memory.
#[derive(Debug, Clone, Copy)]
pub struct WcHeapWrites {
    /// `gbuf_ring_lock_write(ring, lock) -> bool`: sets the lock's resource
    /// to the ring's member for this frame and mode 2, then jumps to
    /// `tex_lock`. Detoured in diagnostics builds only, for the watched
    /// rings below.
    pub ring_lock: Function,
    /// `tex_unlock(lock)`: the end of every write window; called even when
    /// the lock failed (the caller zeroed the lock).
    pub unlock: Function,
    /// `gbuf_release_parts(parts)`: gives a buffer's memory back (+0x18,
    /// the memory if the buffer owns it, else 0; +0x10 cpu_kind, a byte).
    pub release: Function,
    /// `gbuf_ring_fill(ring, flags, factory) -> bool` (a byte): makes the
    /// ring's two or three members through `factory->make`, synchronously
    /// on the calling thread; every buffer ring makes its members here,
    /// whatever their bind: ring members are told apart by it.
    pub ring_fill: Function,
    /// The functions that make rings whose members are the GPU's from their
    /// creation (each at most three arguments): the ring members with a
    /// GPU-write bind made while one runs on its thread are taken; a write
    /// lock's close sends the whole member up, and shader writes stay on the
    /// card. Each makes its rings through `gbuf_ring_create` and so
    /// `gbuf_ring_fill`, synchronously on its thread:
    /// - `sub_145D158A0(sim)`, the shallow-water simulation's two rings
    ///   (`gbuf_ring_create_rw_q`, two members, bind 0x88): no CPU code
    ///   writes or locks them after their creation; shaders write them and
    ///   read them;
    /// - `gbuf_rtobj_create_instance_rings_q(object)`, the ray-tracing
    ///   scene object's instance rings (+104[i], `gbuf_ring_create_rw_q`):
    ///   the CPU writes whole instance descriptions under the ring lock in
    ///   `rt_MakeBvhRecord_Prebuild`, then in the same `rt_scene_fill` the
    ///   top-level build reads them and `instance_rotation_fixup` rewrites
    ///   them in place, which the frame's resolve programs read; no CPU code
    ///   reads them. It also makes each object's u16 index rings (+120[i],
    ///   bind 8), which are not taken;
    /// - `gbuf_ring_create_rw_uav3_q(ring, count, stride)`, one ring of three
    ///   members, bind 0x88, per call; its only callers make ring
    ///   14AB1A5A8+0x10 (`sub_1415E2A60`, 128 records of 1472 B) and the
    ///   per-view record writer's ring (`sub_14577D1E0`, writer+40, 6976
    ///   records of 164 B). The CPU writes each between a lock and its
    ///   unlock in one render-update run (nodes 44 and 103) or one run of
    ///   graph b (nodes 228 and 235), before the frame that dispatches the
    ///   programs reading it is recorded; programs rewrite +180 of each
    ///   record (`BuildProjDecalTrailProjectionBoxInstances`) or whole
    ///   records below the count (`FarScatter`); no CPU code reads them.
    pub taken_rings: [Function; 4],
    /// The functions that make rings whose members are buffer objects of
    /// the CPU-written class despite a
    /// copy-destination bind (each at most three arguments): the ring
    /// members made while one runs on its thread are in the class, so the
    /// whole member goes up at each close of a write lock on it and nothing
    /// asks the write watch for it. Each makes its ring through
    /// `gbuf_ring_create` and so `gbuf_ring_fill`, synchronously on its
    /// thread:
    /// - `gbuf_rec64_ring_create()`, the rec64 ring (`g_gbuf_rec64_ring`,
    ///   two members of 24,000 x 64 B, bind 0x108, so a resource and a
    ///   state-track slot) and nothing else that reaches
    ///   `gbuf_create_resource`; one caller. The CPU writes a member whole
    ///   from its shadow between `gbuf_ring_lock_write` and `tex_unlock` in
    ///   `gbuf_rec64_ring_upload_shadow`; the ring's other users bind the
    ///   current member's SRV, transition it to the SRV state, or release
    ///   it: no copy or unordered view reaches a member.
    pub object_rings: [Function; 1],
    /// `gbuf_release(buf)`: what a buffer object's destructor calls while
    /// its memory or resource is set; passes `gbuf_release_parts` the
    /// memory only when the buffer allocated it (mem_flags bit 2), so a
    /// buffer on borrowed memory is named here only.
    pub buffer_release: Function,
    /// The rings and the thread state of the open-lock diagnostic.
    pub watched_rings: WatchedRings,
}

/// The two rings whose write lock stays open while the render side
/// records and submits, and what the ring functions read of the calling
/// thread to choose a member (`gbuf_ring_lock_write`, `gbuf_ring_current_index`).
#[derive(Debug, Clone, Copy)]
pub struct WatchedRings {
    /// Offsets in the image of the globals that hold them
    /// (`rage_gpu_buffer_ring *`: members +0, flags +0x18, counter +0x20).
    pub rings: &'static [usize],
    /// The thread's flags byte in the title's static TLS block, and the
    /// bits tested: set, the snapshot count is used, else the live one.
    pub thread_flags: usize,
    pub thread_mask: u8,
    /// Offsets of the live game tick count (a dword) and of the pointer to
    /// the snapshot count.
    pub live_counter: usize,
    pub snapshot_counter: usize,
}

/// The title's viewport records (`g_frame_viewports_q`), from which its
/// post-processing pass takes the planes and the field of view it gives
/// its upscaler: the camera of the frame being drawn, for frame generation
/// (`larp_gpu::dlssfg`).
#[derive(Debug, Clone, Copy)]
pub struct Viewports {
    /// Offset in the image of the records, and the size of one.
    pub table: usize,
    pub record: usize,
    /// Offsets in the image of the two indices of the record in use (two
    /// dwords): the first for a thread whose flags have none of
    /// `thread_mask`, the second for the others (the threads that draw).
    pub index: [usize; 2],
    /// The thread's flags in the title's static TLS block.
    pub thread_flags: usize,
    pub thread_mask: u32,
    /// In a record: the camera matrix (sixteen floats: the rows right, up,
    /// back and position in the world), and the near and far distance, the
    /// vertical field of view in degrees and the aspect (four floats).
    pub camera: usize,
    pub perspective: usize,
}

/// The title's two stores of render-target memory sized for the console
/// it sees, each fixed at start and never grown, each ending the title at
/// a break when a set of targets does not fit. Offsets in the image.
#[derive(Debug, Clone, Copy)]
pub struct Capacities {
    /// The write-combined heap's size (memtype 2) in the two rows of
    /// `g_mem_memtype_size_table`, Series S then Series X: the u64 and its
    /// value. `xmem_init_memtype_heaps` commits that much once and gives
    /// it to the heap's allocator (`xmem_extheap_ctor`), which keeps
    /// offsets and lengths as u32: under 4 GiB. Every dedicated render
    /// target, and every buffer and texture made with CPU kind 0 or 1,
    /// draws on it; `xmem_allocator_alloc_or_break` breaks when no free
    /// range fits.
    pub wc_heap: [(usize, u64); 2],
    /// The size of the title's heap of arena 4 in the same two rows: committed whole at the start,
    /// with no code found that allocates from it. A size of 0 gives the arena the object the title
    /// makes for its arenas of no size (1, 3, 6 to 8), which hands out nothing; the sizes are read
    /// by nothing else (`LARP_SPARE_HEAP`).
    pub spare_heap: [(usize, u64); 2],
    /// `g_mem_wc_heap_allocator`, that heap's allocator object: +48 the
    /// heap's size, +88 the bytes handed out (what its entry +0x60
    /// returns), +128 the largest allocation made.
    pub wc_heap_allocator: usize,
    /// `xmem_extheap_alloc_vfn(allocator, size, align) -> address` and
    /// `xmem_extheap_free_vfn(allocator, address)`: the two entries of the
    /// allocator's class (the heap's object and the ray-tracing structure
    /// arena's) that every allocation and every free of the heap ends in;
    /// the alloc returns 0 when no range fits, the free takes no size.
    pub wc_heap_alloc: Function,
    pub wc_heap_free: Function,
    /// The same class's allocation from the heap's high end (its entry
    /// +0x138), with the same arguments. What it hands out is never freed.
    pub wc_heap_alloc_high: Function,
    /// The class's other two that take its lock: an allocation's size by its address, and the
    /// longest free range.
    pub wc_heap_size_of: Function,
    pub wc_heap_longest: Function,
    /// Who allocates in that heap what the card does not read there: the loader of the shader code
    /// (one argument), the maker of textures (four), the maker of the dedicated targets (four).
    pub wc_heap_code: Function,
    pub wc_heap_texture: Function,
    pub wc_heap_target: Function,
    /// The maker of the ray-tracing structures' area, one allocation of the heap's (two arguments).
    pub wc_heap_rays: Function,
    /// `gbuf_create_resource(buffer, initial)`; the buffer's flags at +16, whose bit 4 says that
    /// the processor reads it back.
    pub wc_heap_buffer: Function,
    /// The alias pool's count of 64 KiB pages, Series S then Series X: the
    /// instruction that loads it (`mov eax, imm32`, `mov esi, imm32`, in
    /// the pool's page allocation called from `rdev_graphics_init_q`), its
    /// opcode byte and the count. The count goes through a 32-bit `shl 16`
    /// to bytes: under 0x10000. `xmem_aliaspool_place_resources_q` breaks
    /// when the most bytes of aliased targets and buffers alive at one
    /// render step pass it.
    pub alias_pages: [(usize, u8, u32); 2],
    /// `g_mem_aliaspool_pages`, the pool's page numbers: a u64 a page, with
    /// room for 0x4000 before the next global.
    pub alias_page_table: usize,
    /// The four instructions that address that table, each `lea reg,
    /// [rip + disp32]` of seven bytes: its offset and its first three
    /// bytes (three in the placer, one in the page allocation). No other
    /// code names the table.
    pub alias_page_table_uses: [(usize, [u8; 3]); 4],
    /// `xmem_aliaspool_place_resources_q(group, entries, n) -> bytes`: gives
    /// one group's resources their addresses and pages. An entry is three
    /// words: a record (at +0 the resource, at +16 and +20 the first and the
    /// last render step that uses it, u32), the bytes (u32), and the address,
    /// which it writes.
    pub alias_place: Function,
}

/// The title's range allocator with 16-bit node indices (its node array
/// `[+0x908F020]`, 20-byte nodes on two doubly linked lists between a head
/// and a tail sentinel; each slot's 48-byte record at `[+0x908EFF0]` names
/// a node for each of its two ranges), and the race that breaks its lists.
///
/// `slot_ensure(owner, size, slot)` reads a slot's two range sizes with no
/// lock held, then frees and allocates each range through functions that
/// each take the allocator's lock for themselves. Two worker threads that
/// ensure the same slot at once both find it too small and both allocate its
/// node, which links a live node twice; the lists then hold a cycle (a worker
/// walks it forever, the frame never begins and the title's watchdog ends it
/// with a write to 0 at +0x2215C35) or a -1 link. Holding the allocator's own
/// recursive lock across the whole of `slot_ensure` keeps the lists whole.
///
/// Found and fixed in VIctory (pull request 466), ported through larp-linux;
/// the lock functions are the pager's (`StreamPager::lock_fn`, `unlock_fn`).
#[derive(Debug, Clone, Copy)]
pub struct RangeAllocator {
    /// `slot_ensure(owner, size, slot) -> u64`, whose only caller is `+0x82CD41`.
    pub slot_ensure: Function,
    /// Offsets in the image of the allocator's lock token and of the title's
    /// recursive lock's enter and leave functions.
    pub lock: usize,
    pub lock_fn: usize,
    pub unlock_fn: usize,
}

/// The title's heap of constant blocks (`apps/larp` `constant_heap.rs`): 16-byte
/// units in the first graphics arena, a bit for each in a bitmap (set while
/// free), taken and freed with no lock by threads of all kinds. All are offsets
/// in the image.
#[derive(Debug, Clone, Copy)]
pub struct ConstantHeap {
    /// The heap's address and bytes (both u64).
    pub start: usize,
    pub bytes: usize,
    /// The bitmap's address, its 32-bit words and the heap's units (u32 each).
    pub bitmap: usize,
    pub bitmap_words: usize,
    pub units: usize,
    /// Once a frame, on the render thread: frees the blocks given back three
    /// flips ago.
    pub release: Function,
    /// `free(block, bytes, unit)`: sets the bits of a block, wherever it lies.
    pub free: Function,
    /// In the allocator (`+0xF9F00`, `alloc(&block, bytes)`): where it found
    /// every unit taken (`mov r14d, -1; jmp`), which then reads far past the
    /// bitmap; and where it found no run long enough (`mov r8d, -1; mov r14d,
    /// r15d`), which then takes the whole heap and gives the 16 bytes before
    /// it. No branch enters either but at its start. `edx` holds the units
    /// asked for, `rcx` where the block goes, seven registers are pushed.
    pub all_taken: usize,
    pub all_taken_code: [u8; 8],
    pub no_run: usize,
    pub no_run_code: [u8; 9],
    /// The allocator's end: `mov [rcx], rax; mov qword [rcx+8], 0`, the seven
    /// pops, `ret`.
    pub end: usize,
    pub end_code: [u8; 22],
}

/// The title's own watchdog (title+0x2215A60, a thread of its own): it ends the
/// game about 30 s after its update thread last fed it. Offsets in the image, all
/// only read.
#[derive(Debug, Clone, Copy)]
pub struct Watchdog {
    /// When it was fed last, in the performance counter's ticks.
    pub fed: usize,
    /// What it calls first before it ends the game, or null: the update thread sets
    /// it for some of its waits. Without it the game ends at +0x2215C35.
    pub told: usize,
    /// The one set for the wait for the render thread; it ends the game at +0x23CF683.
    pub for_render: usize,
}

/// Where the title waits for a job graph of its own (`larp`'s `stuck` reads the graph there): the
/// return addresses of the wait in its join (`0x145098940`) and in its start (`0x14509B3E0`), which
/// waits for the run before. The graph is in `rsi` at both.
#[derive(Debug, Clone, Copy)]
pub struct JobJoin {
    pub waits: [usize; 2],
}

/// The title's own lock, which one thread may take several times (`apps/larp` `title_lock.rs`), and
/// all the code that takes or gives it. 32 bytes: +0 the word, its high half the thread that has it
/// (-1: nobody) and its low half how many have or want it; +8 a semaphore; +0x10 how often it was
/// taken; +0x1C how often to look again before sleeping. `title+0x1CD7940` sets one up. One more
/// function takes it only when it is free, by one exchange of the whole word (`title+0x54F50F0`).
#[derive(Debug, Clone, Copy)]
pub struct TitleLock {
    /// `take(lock)` and `give(lock)`, each with its first whole instructions.
    pub take: (usize, &'static [u8]),
    pub give: (usize, &'static [u8]),
    /// The same for a lock that may not be set up yet: its word is 0, and nothing is done.
    pub take_made: (usize, &'static [u8]),
    pub give_made: (usize, &'static [u8]),
}

/// The title's pools of job workers, one after the other (0x40 bytes each; four, made by
/// `job_pools_init`, title+0x221EDC0, and ended at title+0x221C480), and the function
/// that wakes a pool's workers until so many are busy (`job_wake(pool, busy)`). Its workers mark
/// themselves asleep, look at their queues once more and wait for an event each.
#[derive(Debug, Clone, Copy)]
pub struct JobPools {
    pub pools: usize,
    pub count: u32,
    pub wake: Function,
}

/// The title's two pools with a 64-bit mask of what is free (`apps/larp` `wait_pools.rs`): the events
/// batches of jobs wait on, and the locks of its shared hash tables. Set up together at
/// title+0x1CD7940, a bit set for each that is free.
#[derive(Debug, Clone, Copy)]
pub struct WaitPools {
    pub events: WaitPool,
    pub locks: WaitPool,
}

/// One of them. All are offsets in the image.
#[derive(Debug, Clone, Copy)]
pub struct WaitPool {
    /// `take() -> address` and `give(address)`, each with all its bytes, which are compared before
    /// it is replaced. The first instruction is seven bytes long. No other code touches the mask but
    /// what sets it up.
    pub take: (usize, &'static [u8]),
    pub give: (usize, &'static [u8]),
    pub mask: usize,
    /// The first event or lock, the bytes from one to the next and how many there are.
    pub first: usize,
    pub stride: usize,
    pub count: usize,
}

/// The title's sets of records and their growth (`apps/larp` `record_sets.rs`). A set has its
/// buffer at +8, the count of its records at +0x24, their bytes at +0x26 and the buffer's bytes at
/// +0x28, u16 each; the records lie at the buffer's end, the newest first, each with its bytes at
/// +0xE and its kind at +0xF (0: taken out). Each function with bytes that are compared before
/// anything is written.
#[derive(Debug, Clone, Copy)]
pub struct RecordSets {
    /// `grow(set, bytes)`, whole: room for `bytes` more, which are then counted as used.
    pub grow: (usize, &'static [u8]),
    /// `compact(set)`: takes duplicates out where the set asks for it, then moves what is left to a
    /// buffer of its size. And its call in `grow`, for a set of 65 records or more with too little
    /// room, with `grow`'s own arguments still in place.
    pub compact: (usize, &'static [u8]),
    pub compact_call: usize,
    /// `size(size now, bytes needed) -> size`, and its call in `grow`, which stores 16 bits of it.
    pub size: (usize, &'static [u8]),
    pub size_call: usize,
    /// `kill(record)`, whole: takes a record out, with what it holds.
    pub kill: (usize, &'static [u8]),
}

/// The title's lookup of an object's tint (title+0x50EB750) in a table of 16-slot groups. It
/// looks at group after group until it finds the object and does not stop at a free slot, so an
/// object still drawn after its entry went turns its render worker for ever and no frame begins
/// again (seen by others as the house repairs task ends). Found by dot-mike (gamingwithhomie/larp
/// #553).
#[derive(Debug, Clone, Copy)]
pub struct TintLookup {
    /// The step to the next group (`inc eax; jmp head`), taken with no match in this one.
    pub step: usize,
    pub head: usize,
    /// The function's exit that draws nothing of a tint.
    pub exit: usize,
    /// Padding (`int3`) near it with room for [`Self::check`].
    pub room: usize,
}

impl TintLookup {
    pub const STEP: [u8; 7] = [0xFF, 0xC0, 0xE9, 0x37, 0xFE, 0xFF, 0xFF];

    fn rel(from_end: usize, to: usize) -> [u8; 4] {
        ((to as i64 - from_end as i64) as i32).to_le_bytes()
    }

    /// The jump to [`Self::room`] in place of [`Self::STEP`].
    pub fn jump(&self) -> [u8; 7] {
        let [a, b, c, d] = Self::rel(self.step + 5, self.room);
        [0xE9, a, b, c, d, 0x90, 0x90]
    }

    /// What stands at [`Self::room`]: the exit where the group has a free slot (the object is not
    /// in the table), else the step as it was. A free slot is one of tag 0x80, told as the title's
    /// other lookups of this table do (title+0x56C63E1): the sign of a tag times its sign, which
    /// only 0x80 keeps negative. A slot whose entry was taken out (another negative tag) does not
    /// end a search: the object may stand in a later group.
    pub fn check(&self) -> [u8; 39] {
        let mut code = [0; 39];
        // lea r11, [rax+rax*8]; shl r11, 4; vmovdqu xmm1, [rdx+r11]; vpsignb xmm1, xmm1, xmm1;
        // vpmovmskb r11d, xmm1; test r11d, r11d; jne exit.
        code[..28].copy_from_slice(&[
            0x4C, 0x8D, 0x1C, 0xC0, 0x49, 0xC1, 0xE3, 0x04, 0xC4, 0xA1, 0x7A, 0x6F, 0x0C, 0x1A, 0xC4, 0xE2, 0x71, 0x08, 0xC9,
            0xC5, 0x79, 0xD7, 0xD9, 0x45, 0x85, 0xDB, 0x0F, 0x85,
        ]);
        code[28..32].copy_from_slice(&Self::rel(self.room + 32, self.exit));
        // inc eax; jmp head.
        code[32..35].copy_from_slice(&[0xFF, 0xC0, 0xE9]);
        code[35..].copy_from_slice(&Self::rel(self.room + 39, self.head));
        code
    }
}

/// The end of a session (a save is loaded, the way back to the menu): the title collects its
/// scripts' objects once, then takes their pools down, and stops for a debugger (`int3`) where a
/// pool still has an object. A collection keeps what an object's last call can still reach, and it
/// tells whether there were such calls: everywhere else the title collects until there are none.
#[derive(Debug, Clone, Copy)]
pub struct SessionEnd {
    /// The one call of `collector() -> bool`, its answer not looked at.
    pub collect: CallSite,
    pub collector: usize,
    /// A pool's marks cleared where any was left, the stop, and the pool taken down.
    pub stop_at: usize,
    pub stop: &'static [u8],
    /// Where in `stop` the `int3` is.
    pub int3: usize,
    /// How many pools (32 bits), and the first; each `pool` bytes, with the address of its marks
    /// (a bit an object) and how many words of 32 bits those are.
    pub count: usize,
    pub pools: usize,
    pub pool: usize,
    pub marks: usize,
    pub words: usize,
}
impl SessionEnd {
    /// Whether the code is what the table says, by `read` of `len` bytes at an offset.
    pub fn holds(&self, read: impl Fn(usize, usize) -> Option<Vec<u8>>) -> bool {
        let [call, a, b, c, d] = self.collect.bytes;
        read(self.collect.rva, 5).as_deref() == Some(&self.collect.bytes[..])
            && read(self.stop_at, self.stop.len()).as_deref() == Some(self.stop)
            && call == 0xE8
            && self.collect.rva as i64 + 5 + i64::from(i32::from_le_bytes([a, b, c, d])) == self.collector as i64
            && self.stop.get(self.int3) == Some(&0xCC)
    }
}

/// Places where the title's code runs past an end of its own, or ahead of itself (`apps/larp`
/// `title_ends`).
#[derive(Debug, Clone, Copy)]
pub struct TitleEnds {
    pub openings: Openings,
    pub drawn: DrawnLists,
    pub entry: PoolEntry,
    pub save_wait: SaveWait,
    pub entry_type: EntryType,
}

/// Whole instructions at an offset in the image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Site {
    pub rva: usize,
    pub bytes: &'static [u8],
}

/// The title's walk (title+0x4db220) over the doors and windows in view, up to 350, by a number it
/// keeps in the low 8 bits of `r14`; the rest of the register is 0.
#[derive(Debug, Clone, Copy)]
pub struct Openings {
    /// `movzx eax, r14b`: the number as an index.
    pub index: Site,
    /// `inc r14b; movzx eax, r14b`: the next one, compared with the count in 32 bits behind it.
    pub next: Site,
    /// `mov r12d, [count]`, once before the walk.
    pub read: Site,
    /// Offset in the image of the count (`i32`).
    pub count: usize,
}
impl Openings {
    /// `mov eax, r14d; nop`.
    pub const INDEX: [u8; 4] = [0x44, 0x89, 0xF0, 0x90];
    /// `inc r14d; mov eax, r14d; nop`.
    pub const NEXT: [u8; 7] = [0x41, 0xFF, 0xC6, 0x44, 0x89, 0xF0, 0x90];
}

/// The frame's list of the objects drawn, 47,500 places of 32 bytes, and the notes of their batches,
/// 5,500 of 16 bytes. The address behind the last object is right behind the last place, the number of
/// notes right behind the last note. Nothing compares either, and nothing reads the notes.
#[derive(Debug, Clone, Copy)]
pub struct DrawnLists {
    /// The beginnings of the two functions, for what they push.
    pub entries: [Site; 2],
    /// `lock xadd [end], rax` in the one that adds an object.
    pub one: Site,
    /// `lock xadd [rax], rsi` in the one that adds a batch.
    pub batch: Site,
    /// `mov ecx, [rdi+4]` there, behind the copy of the objects: the note of the batch begins.
    pub note: Site,
    /// Offsets in the image of the first place and of the address behind the last object.
    pub first: usize,
    pub end: usize,
}
impl DrawnLists {
    /// `jmp` to that function's end, 40h bytes on; `nop`.
    pub const NO_NOTE: [u8; 3] = [0xEB, 0x3E, 0x90];
}

/// The making (title+0xe50f40) of an entry in the pool of the people and things that stand around.
#[derive(Debug, Clone, Copy)]
pub struct PoolEntry {
    /// The place's mark, right behind its taking: `mov eax, [rcx+30h]; mov r8, [rcx+28h]; or [r8+r9*4], eax`.
    pub mark: Site,
    /// The last step, a call of `mov [rcx], rdx; ret` with the place's number in `rdx`.
    pub last: Site,
    /// What must be there too: the taking before the mark, that number, what follows the last step, and
    /// the function it calls.
    pub around: [Site; 4],
    /// Offset in the image of the pool's address, and offsets in the pool of its marks' address (a word
    /// a place) and of the mark for a place in use.
    pub pool: usize,
    pub marks_at: usize,
    pub mask_at: usize,
}

/// The two readers of what the last of three tables says of a pack's entry, `(tables, entry) -> record or
/// null`: its type (title+0x56ed70) and its size (title+0x28cde50). Both compare the first two answers with
/// null and read the third as it comes.
#[derive(Debug, Clone, Copy)]
pub struct EntryType {
    /// The two calls of the last table's lookup, and where they go.
    pub asks_type: Site,
    pub asks_size: Site,
    pub lookup: usize,
    /// The call that registers a pack itself, `(handle out, entry)`, and where it goes. An array is written
    /// at a number made from the handle behind it, also where that is "none".
    pub own: Site,
    pub register: usize,
    /// What must be there too: the reads behind the two calls, and that the type's module is looked up by a
    /// function that answers null for [`Self::NO_TYPE`].
    pub around: [Site; 3],
}
impl EntryType {
    /// Where a record of the last table has the type, and whether it has a size.
    pub const TYPE_AT: usize = 0xE;
    pub const SIZED_AT: usize = 0xF;
    /// The title's own "no type".
    pub const NO_TYPE: u8 = 0xFF;
}

/// The title's waits for the memory of a save or a photo.
#[derive(Debug, Clone, Copy)]
pub struct SaveWait {
    /// Where the four that end say after how many frames: [`Self::TITLES`].
    pub frames: [usize; 4],
    /// The call that asks whether the memory is there, `(handle) -> bool`, only made for a wait that
    /// ends, and where it goes. The second word of a handle is the last frame of its wait.
    pub ready: Site,
    pub asks: usize,
    /// Offset in the image of the count of frames (`u32`).
    pub frame: usize,
}
impl SaveWait {
    pub const WAS: u32 = 100;
    pub const OURS: u32 = 400;
    pub const TITLES: [u8; 8] = Self::frames(Self::WAS);
    /// `mov dword [rsp+20h], n`.
    pub const fn frames(n: u32) -> [u8; 8] {
        let [a, b, c, d] = n.to_le_bytes();
        [0xC7, 0x44, 0x24, 0x20, a, b, c, d]
    }
}

/// The title's pick of its upscaler (`LARP_UPSCALER`, `larp_gpu::dlss`).
#[derive(Debug, Clone, Copy)]
pub struct UpscalerMode {
    /// `frame_upscaler_pick_mode() -> u32`: 7 (FidelityFX) when the device
    /// class is 6 (a Series S) and the caps have 0x40, else 6 (the title's
    /// own temporal upscaler). It fills the caps on first use.
    pub pick: Function,
    /// Offset in the image of `g_frame_upscaler_caps` (a byte is enough).
    pub caps: usize,
    /// `frame_upscaler_fsr_render_size(fsr, *width, *height, output width,
    /// output height)`, the FidelityFX object's render size: the output
    /// size times 0.6667 when the device class is 6, times 1.0 otherwise.
    pub render_size: Function,
    /// `frame_reset_cb_output_render_size()`, the frame reset's callback
    /// that sets the output and the render size from the current settings
    /// and the upscaler's answer: the first that makes anything again
    /// (after the one that commits the settings), called only by the
    /// reset.
    pub reset_sizes: Function,
    /// Offset in the image of `g_frame_reset_request`, the byte the
    /// title's settings set to 1 to have the frame reset run.
    pub reset_request: usize,
    /// `frame_reset_ask(reset)`, the reset's vt+0x98: sets that byte and
    /// nothing else. The one caller is the settings manager's set
    /// (`SettingsManager::set_slot`), for a change of the restart list, on
    /// whichever thread made the change.
    pub reset_ask: Function,
    pub own_mask: OwnUpscalerMask,
    pub own_scale: OwnUpscalerScale,
}

/// The parts of the output size the title's own upscaler renders at and resolves to.
///
/// `set(upscaler)` writes both into the upscaler's object: two thirds for the render size, and for
/// what it makes 1 on a Series S and two thirds on a Series X, where the picture is stretched
/// afterwards. The title calls it each time it works its sizes out, right before it asks the
/// upscaler for either (title+0x7E92F0), with the output's size already in `output`. With both
/// parts 1 its render size is the output's, and it takes its form without upscaling.
#[derive(Debug, Clone, Copy)]
pub struct OwnUpscalerScale {
    pub set: Function,
    /// In the upscaler's object: the render size's part and the made picture's, an `f32` each.
    pub render_part: usize,
    pub made_part: usize,
    /// The output's width and height, a 32-bit number each.
    pub output: [usize; 2],
}

/// The mask of marked things (what Focus tints) on the way of the title's own upscaler.
///
/// Where the render and the output size differ, both upscalers have the mask written at the render
/// size, into two textures between. The FidelityFX run then calls `spread`, which makes the mask
/// there, draws it into the output's two mask textures and ends in `plain`, the mask's history. The
/// title's own run calls `plain` alone: nothing writes the output's mask. (A Series X has both sizes
/// the same there, so its mask is written straight to the output's.)
#[derive(Debug, Clone, Copy)]
pub struct OwnUpscalerMask {
    /// The call of `plain(run)` in the title's own upscaler's run.
    pub site: CallSite,
    pub plain: usize,
    /// `spread(run)`, whole: its two calls, the second a jump to `plain`.
    pub spread: Function,
    /// The render and the output size, two 32-bit numbers each: what the title compares to choose
    /// the textures between.
    pub render: usize,
    pub output: usize,
    /// In the run's record: whether there is a mask at all (a byte).
    pub masked: usize,
}
impl OwnUpscalerMask {
    /// Whether the code is what the table says, by `read` of `len` bytes at an offset: the call goes
    /// to `plain`, and `spread` ends in it.
    pub fn holds(&self, read: impl Fn(usize, usize) -> Option<Vec<u8>>) -> bool {
        let names = |end: usize, d: &[u8]| end as i64 + i64::from(i32::from_le_bytes([d[0], d[1], d[2], d[3]]));
        let (site, entry) = (&self.site.bytes, self.spread.entry);
        let Some(tail) = entry.len().checked_sub(5) else { return false };
        read(self.site.rva, 5).as_deref() == Some(&site[..])
            && read(self.spread.rva, entry.len()).as_deref() == Some(entry)
            && site[0] == 0xE8
            && names(self.site.rva + 5, &site[1..]) == self.plain as i64
            && entry[tail] == 0xE9
            && names(self.spread.rva + entry.len(), &entry[tail + 1..]) == self.plain as i64
    }
}

/// The textures the card writes and the title's CPU reads by address
/// (`larp_gpu` `copyback::buffers`): the title functions
/// `apps/larp` `copyback.rs` replaces whole (each with its first
/// instructions, compared before the replacement's jump is written), the
/// query step's call it retargets, the title functions and globals the
/// replacements use, and the points where the diagnostics check judges the
/// water's reads.
#[derive(Debug, Clone, Copy)]
pub struct CopyBack {
    /// `tex_rtgt_cpu_view_init_q(view, rtgt, _)`: a region map's CPU view.
    pub view_init: Function,
    /// `tex_water_query_cpu_views_setup_q(query, slots, f, f, f) -> byte`
    /// (its one caller drops the result).
    pub views_setup: Function,
    /// `tex_water_uav_target_create_cpu_view_q(object, format, width,
    /// height, cpu)`: a water set target with its CPU pointer (+0x10).
    pub target_create: Function,
    /// `tex_water_targets_a_clear_cpu_q()`: set A's ten targets zeroed
    /// through their pointers.
    pub targets_a_clear: Function,
    /// `gctx_copy_from_texture_memory_q(context, item)`: a readback item's
    /// copy into its destination (+0x50).
    pub copy_from_texture: Function,
    /// `tex_readback_item_free_copy_dest_q(item)`: frees +0x50.
    pub free_copy_dest: Function,
    /// `tex_water_query_item_create(item, layout)`: one of the 32 water
    /// query items, with its target (+0x278 the target object, +0x288 its
    /// texture).
    pub query_item_create: Function,
    /// The call of `tex_cpu_address_of_q(memory, resource)` in
    /// `tex_water_query_readback_step_q` (state 3): a query target's address,
    /// read right after.
    pub query_read: CallSite,
    /// The calls of `tex_linear_layout_init_q(layout, item + 8)`
    /// ([`CopyBackCalls::linear_layout_init`]) in the three readers of the
    /// phone camera's picture: the PNG export 0x14249AB60, the JPEG
    /// 0x14249C220 and the square JPEG 0x14249C710. Each reads the item's
    /// source (+0x18) at the offsets this layout gives.
    pub photo_layouts: [CallSite; 3],
    pub calls: CopyBackCalls,
    pub globals: CopyBackGlobals,
    /// The read points the check judges: `tex_water_region_map_sample_q(query,
    /// out, xy)`, whose query holds the views' count at +12 and their CPU
    /// addresses at +24 and +120, 32 bytes apart.
    pub region_sample: Function,
    /// The CPU water query's samplers, which the check judges:
    /// `tex_water_set_b_sample_cpu(kind, cells, count, out)` reads set B's
    /// slot `(slot + 1) % 3` ([`WaterSetB`]); `tex_water_query_sample_set_a_q(entry,
    /// xy, out, out)` reads set A through the CPU pointers in `entry` at
    /// `set_a_pointers` (the current and the previous slot of each of its
    /// three samplers).
    pub set_b_sample: Function,
    pub set_b: WaterSetB,
    pub set_a_sample: Function,
    pub set_a_pointers: &'static [usize],
}

/// A direct call in title code: where it is and its five bytes.
pub use crate::mips::CallSite;

/// The rain collision volume's height range, read by the height map's
/// build after the next tick may have rewritten it
/// (`larp_hle::rainrange`): where the layer copies it and the two reads
/// it points at the copy.
#[derive(Debug, Clone, Copy)]
pub struct RainHeightRange {
    /// `pass_rain_collision_render_prepare_q(phase) -> byte`, the phase's
    /// vt+0x88, run for every phase at the update/render sync: copies the
    /// phase's view (+32) to the copy its depth draws use (+1984).
    pub prepare: Function,
    /// The two calls of `pass_rain_collision_phase_get()` in
    /// `pass_weathering_heightmap_build`, each followed by one load from
    /// what it returns: the top (`[rax+range_at]`), then the bottom
    /// (`[rax+range_at+4]`). The function's other reads are of the render
    /// index's viewport.
    pub reads: [CallSite; 2],
    /// In the phase object: the top, then the bottom (two floats, world
    /// heights), written only by the phase's update
    /// (`pass_rain_collision_update_view`).
    pub range_at: usize,
}

/// Title functions the copy-back replacements call, by offset in the image.
#[derive(Debug, Clone, Copy)]
pub struct CopyBackCalls {
    /// `d3dx_format_bits_per_element_q(format) -> bits`.
    pub bits_per_element: usize,
    /// `sub_1400063F0() -> thread id` (`GetCurrentThreadId`, zero-extended),
    /// which the title keeps in its TLS block.
    pub thread_id: usize,
    /// `tex_water_uav_target_create_q(object, format, width, height, lifetime,
    /// cpu, _)`.
    pub uav_target_create: usize,
    /// `tex_water_uav_target_create_square_q(object, format, size, lifetime,
    /// bind)`.
    pub uav_target_create_square: usize,
    /// `sub_141FB66C0(buffer, layout)`: one of a query item's two plain
    /// CPU buffers.
    pub query_item_buffer: usize,
    /// The three CPU sampler view fills the query setup calls first:
    /// `tex_cpu_view_fill_watersystemheightmap_q`,
    /// `tex_cpu_view_fill_heightmap_bc7_q`, `tex_cpu_view_fill_rgba8_256x128_q`.
    pub fill_watersystemheightmap: usize,
    pub fill_heightmap_bc7: usize,
    pub fill_rgba8_256x128: usize,
    /// `tex_get_gpu_address(texture) -> address`.
    pub gpu_address: usize,
    /// `gctx_cmdlist_begin(context + list_begin_at)`.
    pub cmdlist_begin: usize,
    /// `j_j_xmem_free_any_allocator_0(memory)`.
    pub free: usize,
    /// `tex_linear_layout_init_q(layout, description)`: rows one after
    /// another with nothing between them. +8 and +0x18 the bytes from row to
    /// row, +0xC and +0x1C from slice to slice, +0x20 the rows; its texel
    /// offset (vt+0x10) uses +0x18 and +0x1C.
    pub linear_layout_init: usize,
}

/// Title globals and offsets the copy-back replacements read.
#[derive(Debug, Clone, Copy)]
pub struct CopyBackGlobals {
    /// `g_tex_region_map_layout_q`: the region views' layout object.
    pub region_map_layout: usize,
    /// The three sampler views the query setup needs filled (their first
    /// qword: the view's address field is tested): `xmmword_147ED03D0`,
    /// `qword_147EC8950`, `xmmword_147ED0410`.
    pub views: [usize; 3],
    /// `qword_147EC8678`: what the setup puts at query+0xD0; and the float
    /// at `qword_14A91D740` it puts at query+0xD8.
    pub query_sampler: usize,
    pub query_scale: usize,
    /// In the graphics context: its command list (`+0x127C8`) and what
    /// `gctx_cmdlist_begin` takes (`+0x12780`).
    pub context_list: usize,
    pub context_begin: usize,
    /// In the calling thread's TLS block 0: the thread id cached (`+0x1438`)
    /// and its flag (`+0x1440`).
    pub tls_thread_id: usize,
    pub tls_thread_id_set: usize,
}

/// Water set B as `tex_water_set_b_sample_cpu` reads it: a ring of three
/// slots of records `{+0x10 CPU pointer, +0x28 CPU pointer, +0x30 written
/// flag}`; the GPU writes slot `[slot]`, the CPU reads `(slot + 1) % 3`.
#[derive(Debug, Clone, Copy)]
pub struct WaterSetB {
    /// Offset in the image of `g_tex_water_set_b_slot`.
    pub slot: usize,
    /// Per kind (0, 1, 2; a kind past 1 reads as 2): offset in the image of
    /// slot 0's first record, the stride of the slots, and the records a
    /// slot has, `record` apart.
    pub kinds: [(usize, usize, usize); 3],
    pub record: usize,
    /// Offsets in a record of its targets' CPU pointers and of its written
    /// flag (1 once the slot's write is recorded).
    pub pointers: [usize; 2],
    pub written: usize,
}

/// The video player's statement that a decoded frame is complete, which
/// the texture events (`larp_gpu` `texevents`) hear for the movie's
/// planes: the decoder writes them through pointers it keeps, with no
/// lock.
#[derive(Debug, Clone, Copy)]
pub struct VideoPlanes {
    /// `tex_bink_writeback_frame_planes(player)`: called at the end of
    /// `tex_bink_decode_frame` after the decode was waited for; it covers
    /// every present plane of the set just decoded (CLWB), and does nothing
    /// unless the player has plane textures of its own and plays. One
    /// argument in rcx.
    pub writeback: Function,
    /// Offsets in the player: a byte that is 0 when the player has plane
    /// textures of its own (1: none, nothing is decoded), the state byte and
    /// its value while playing (the only state in which frames are decoded),
    /// the set just decoded (a dword, Bink's `FrameNum`), and the sets'
    /// planes: plane `p` of set `i` at `sets_at + set_stride * i +
    /// plane_stride * p`, its pointer (window A) at +0 and, present when not
    /// 0, its `Allocate` dword at +8.
    pub no_textures_at: usize,
    pub state_at: usize,
    pub playing: u8,
    pub set_at: usize,
    pub sets_at: usize,
    pub set_stride: usize,
    pub plane_stride: usize,
    /// Sets and planes a set the player has at most.
    pub sets: u32,
    pub planes: u32,
}

/// Mip streaming's decisions, for the diagnostics counts that follow each
/// mip slot (`larp_gpu` `texevents` `mips`). Read in the title's code;
/// a mip slot is named by the u16 at texinfo+6, the index into the slot array.
#[derive(Debug, Clone, Copy)]
pub struct MipCounts {
    /// `tex_mip_job_add_entry_q(job, texinfo, target, prio) -> u32`: adds
    /// one entry to the job, cur = the slot's +13 byte, wanted = r8b
    /// `target` (a level count; more is a load). Returns 0 added, 1 the
    /// job's page budget (job+36) passed, 2 its ring full. Four register
    /// arguments, none on the stack; one caller,
    /// `tex_mip_job_fill_from_requests_q` @0x144F9A598, which sets
    /// `starved` on a 1.
    pub add_entry: Function,
    /// `tex_mip_request_eligible_q(class, slot, job, target, force) -> u8`:
    /// ecx the class key (low 12 bits the class), dx the slot, r8 the job,
    /// r9b the target, the fifth (force) on the stack. Unless force, 0
    /// when `(slot+12 == 0 || n >= target) && job+0x90 >= limits[0]`, or
    /// `job+0x70 >= limits[1]`, or `job+0x74 > limits[2]`, in that order
    /// (n = class word +4 bits 24-26); then 0 when the slot's +10 word is
    /// nonzero and the class has n >= 2 (or n == 1 with more than one
    /// level entry): one job per texture. One caller, the same @0x144F9A4C8.
    pub eligible: Function,
    /// `tex_stream_budget_lower_caps(&saved, shortfall, lo, hi) -> u32`:
    /// lowers the lowest-priority owners' caps one band until the
    /// shortfall (rdx, bytes) is covered, adding what it saves to the i64
    /// at rcx; does nothing for a shortfall of 0. Four register arguments.
    pub lower_caps: Function,
    /// `tex_stream_records_expire_q(map)`: ages every record and releases
    /// the handle of each whose age reached its timeout, through
    /// `release`. One argument.
    pub expire: Function,
    /// `tex_stream_handle_release(&handle)`: a live handle (low 29 bits
    /// nonzero) leaves its owner's band; the handle := 0x80000000. One
    /// argument; called from many sites.
    pub release: Function,
    /// `tex_stream_record_init_q(record, handle, band, ...)`: a stream
    /// record made (seven arguments, three on the stack, the sixth a float).
    pub record_init: Function,
    /// `tex_stream_owner_set_band(owner, band)`: the owner's band (byte
    /// +13 bits 4-6) moves to dl (0..3, 3 the finest; 4 none); returns at
    /// once when it is already that band. Two arguments.
    pub set_band: Function,
    /// Offsets in the image: `g_tex_mip_slots` (a pointer to the 16-byte
    /// slots: +0 texture, +10 load / +11 drop counters, +12 requested,
    /// +13 last queued, +14 resident), `g_tex_mip_class_table` (56-byte
    /// classes), the three job limits (u32 each, 4 apart), and
    /// `g_mem_stream_starved` (byte, set when a job's page budget refused
    /// an entry; cleared once a frame by `xmem_stream_pressure_frame_update_q`).
    /// The texture's `rage_tex_desc` is at +0x38 (u16 width, height, u8
    /// format at +7, mip levels at +0xA). Then `g_mem_stream_pressure`
    /// (byte, 1 while frames are starved), `g_mem_stream_pressure_reserve`,
    /// `g_mem_stream_pool_used`, `g_mem_stream_pool_budget` (u64 bytes
    /// each), `g_frame_step_ms_q` (u32). Then what scales the stream
    /// distance and the bands (`tex_stream_frame_tick_q`): `view`, the
    /// streaming tick's viewport (f32 field of view, f32 aspect, u32
    /// width); `scales`, four f32 (the projected scale at 3840x2160, the
    /// current viewport's, s = exp2(-mip bias) and s squared); and
    /// `mip_bias`, the samplers' global mip bias the upscaler sets (f32).
    /// `motion`, the streaming motion state: +0x10 the speed (f32), +0x1D
    /// the byte that lets `tex_stream_band_motion_demote_q` lower a rising
    /// band, +0x30 `g_tex_stream_speed_threshold_q` (f32).
    pub slots: usize,
    pub classes: usize,
    pub limits: usize,
    pub starved: usize,
    pub pressure: usize,
    pub reserve: usize,
    pub used: usize,
    pub budget: usize,
    pub step: usize,
    pub view: usize,
    pub scales: usize,
    pub mip_bias: usize,
    pub motion: usize,
}

/// The title's own globals for the world LOD scale and the distance made of
/// it (`larp_hle::settings` `lod_scale_once`): the scale is a f32 at
/// +0xa15e200, reset to 1.0 by the LOD start-up (+0x1df5040, `vmovups
/// [0xa15e200], xmm0` at +0x1df504d) and to 0.0 by a subsystem init
/// (+0x5c7c855), while the layer's `lod_scale` option (or `draw_scale`)
/// wanted another value for the whole session. The hold puts that value back where the title's
/// per-frame consumer divides by it. The metres global at +0x6b520b0 is
/// written only by the title's settings apply and never clobbered, so the
/// hold never writes it.
///
/// From larpcity 58a733cb (#1937); the places and globals are
/// ToLIManl/VIctory-Hydra's (ecbd78be7, "Stage 14").
#[derive(Debug, Clone, Copy)]
pub struct LodScale {
    /// Offset in the image of the world LOD scale (a f32).
    pub scale: usize,
    /// Offset in the image of the distance made of it (a f32).
    pub metres: usize,
}

/// The title's settings manager, through which the layer's settings
/// (`crate::settings`) reach it: at every apply of a settings block, and
/// for a change made while the game runs, by the route the title's own
/// changes take.
#[derive(Debug, Clone, Copy)]
pub struct SettingsManager {
    /// `frame_settings_mgr_apply(manager, settings, flag)`: copies a settings
    /// block (0x6F8 bytes) over the manager's current one and applies it. The
    /// only writer of the current block: the boot preset, the pending and the
    /// restart-pending blocks all go through it, the boot one before the
    /// device's frame interval and the game timer's least step are made from
    /// the frame-rate cap.
    pub apply: Function,
    /// `frame_settings_mgr_update(manager)`, the manager's vt+0x18: commits
    /// the pending block when its flag is set (`frame_settings_mgr_commit_pending`,
    /// then `apply`) and clears the flag. One argument; `al` returned.
    pub update: Function,
    /// `frame_settings_mgr_needs_update(manager) -> bool`, the manager's
    /// vt+0x20: the condition of the update's node in a job graph the title
    /// begins every frame. True while the settings file is being read or
    /// written or a pending block waits; in the world neither holds and
    /// the update is not entered.
    pub needs_update: Function,
    /// Offsets in the manager: the current block, the pending block's flag
    /// (a byte, 1 while a pending block waits for the update) and the
    /// restart-pending flag (a byte; while it is 1 the update commits
    /// nothing).
    pub current_at: usize,
    pub pending_flag_at: usize,
    pub restart_flag_at: usize,
    /// The manager's vtable slot of `frame_settings_mgr_set(manager, settings)
    /// -> bool`: nothing when the block equals the current one; else a copy
    /// of it becomes the restart-pending block when a field of the title's
    /// restart list differs (`frame_settings_needs_restart_cmp`), the pending
    /// block otherwise. The title's menu pages change a setting so: a copy
    /// of the current block, the field changed, this call.
    pub set_slot: usize,
}

/// Where the resource map and the request's source (two bytes) lie in a load's
/// record; its number (four bytes) is at the start.
pub const LOAD_MAP_AT: usize = 8;
pub const LOAD_SOURCE_AT: usize = 140;

/// The streaming pager's entry points, which the layer's allocator
/// (`larp_gpu::pager`) replaces whole: every call the rest of the title
/// makes into the pager for memory, and the readback's destination, which
/// decides between a copy and a read in place by the pager's windows. Each
/// `entry` is the function's first whole instructions, compared before the
/// replacement's jump is written over them.
#[derive(Debug, Clone, Copy)]
pub struct StreamPager {
    /// `xmem_pager_init(window_size, pool_size) -> bool`: reserves (or takes
    /// the prereserved) windows, the pool's physical pages, its view and the
    /// pager's copy queue; 0 if window A is already set. Its one caller is
    /// `xmem_pager_init_from_budget`, at the graphics init, after the device.
    pub init: Function,
    /// `xmem_pager_alloc_resource_map(cmds, map) -> bool` and
    /// `xmem_pager_free_resource_map(cmds, map)`, under `g_xmem_pager_lock`;
    /// reached through the stream devices' vfns.
    pub alloc_map: Function,
    pub free_map: Function,
    /// `xmem_pager_span_encode(address, size) -> u64`: a read's destination
    /// as a span of pool pages, 0 for none (the read then names the address).
    pub span_encode: Function,
    /// `xmem_readback_item_alloc_dest_q(item) -> i64`, and the title
    /// functions it calls: the format substitution, the blocks of a
    /// dimension, the bits per element, the getter's make and set, whether
    /// a copy is wanted, `xmem_new16`, the size of a plain texture.
    pub readback_dest: Function,
    pub readback_calls: ReadbackCalls,
    /// The pool's own block calls, reached without the pager's map functions (the title's mip residency and video
    /// memory, through `0x1443C4830` / `0x14041DBE0`), replaced under lgx only, where the pager init builds no pool:
    /// `pool_block_alloc(bytes) -> window A address` (0 for none; the pool's buddy table), `pool_block_free(address,
    /// bytes)`, and `pager_queue_map(op, address, bytes) -> bool`, the page mapping on the pager's copy queue (its
    /// slot 0x250) that follows an allocation and precedes a free.
    pub pool_block_alloc: Function,
    pub pool_block_free: Function,
    pub pager_queue_map: Function,
    /// `pool_table_init(pages)` `0x14555B0F0`: the pool's page table (`0x1471BFB08`, every entry free), which the
    /// title's pool init builds and some twenty of its functions read (residency checks, the physical-page map);
    /// called, not replaced, by the lgx pager init, which takes the title's init's place.
    pub pool_table_init: Function,
    /// The title's mip residency's calls into the stream pool, replaced under lgx only (`larp_hle::lgx::mips`):
    /// `mip_charge(bytes) -> bool` `0x14221C0C0` (used += bytes, or `starved` set; one caller,
    /// `tex_lower_resident_mip`), `mip_release(bytes)` `0x14221C130` (used -= bytes, a trap under 0; callers the
    /// residency update, release levels and slot free memory), and `range_busy(address, bytes) -> bool`
    /// `0x144FD2870` (a storage read in flight into the range's pool pages; callers release ready and drop ready).
    pub mip_charge: Function,
    pub mip_release: Function,
    pub range_busy: Function,
    /// The pool's block totals the block calls keep (`0x1471BFAF8` bytes asked, `0x1471BFB00` the buddy rounding's
    /// slack); no title code reads them.
    pub block_bytes: usize,
    pub block_slack: usize,
    /// `xmem_stream_pressure_frame_update_q(streaming)`: once a frame, takes
    /// `g_mem_stream_starved` and breaks into the debugger where the pool was
    /// refused too often in a streaming pause (`larp_gpu::pager`
    /// `before_pressure_check`). Detoured, not replaced.
    pub pressure_check: Function,
    /// The loader's step that gets the memory of one load, `fn(loader, map,
    /// flag) -> bool`: the resource map lies in the load's record
    /// ([`LOAD_MAP_AT`]). Its one caller tries every load that waits for memory
    /// again at each pass. Detoured (`larp_gpu::pager::needed`).
    pub load_memory: Function,
    /// The title's hand-over of its requests to the loader, `fn(manager)`,
    /// once an update. Detoured (`larp_gpu::pager::needed`).
    pub issue_requests: Function,
    /// The loader's pass over the loads that wait for memory, `fn(queue) ->
    /// bool`: on its thread, made again at once while any waits. Detoured
    /// (`larp_gpu::pager::needed::pass`).
    pub load_pass: Function,
    /// The title's two streaming threads (`larp_gpu::threadpol::streaming`).
    pub stream_threads: StreamThreads,
    /// The table of the loads' numbers (a pointer to entries of 16 bytes: the
    /// store, the number its range ends before at +8, its index at +12) and its count (two
    /// bytes), and the bytes of texture detail in use, eight for each category
    /// (`larp_gpu::pager::needed::Stores`).
    pub store_ranges: usize,
    pub store_count: usize,
    pub texture_detail: usize,
    /// The texture fit's own reckoning of what it is to leave free, `fn()`: it
    /// writes `fit_reserve` (eight bytes). The fit runs while `fit_flag` (a
    /// byte) is up. Detoured (`larp_gpu::pager::limit`).
    pub fit_reserve_of: Function,
    pub fit_reserve: usize,
    pub fit_flag: usize,
    /// Offsets in the image of `g_xmem_pager_lock` and the functions that
    /// take and give it.
    pub lock: usize,
    pub lock_fn: usize,
    pub unlock_fn: usize,
    /// `g_mem_stream_pool_used`, `g_mem_stream_pool_budget`,
    /// `g_mem_stream_starved`, the used count's peak.
    pub used: usize,
    pub budget: usize,
    pub starved: usize,
    pub peak: usize,
    /// `g_mem_stream_category_budgets`: ten budgets of eight bytes each,
    /// set with the pool's by `xmem_set_stream_budgets`.
    pub categories: usize,
    /// `g_sys_pause_q`: the title's pause reasons, a byte. Under its own
    /// lock `sys_pause_update_q` counts the pause requests held by kind and
    /// holds bit 0 while one of kind 1 is held, bit 1 while one of kind 2
    /// is; the one site that makes a request of kind 2 is the wait for the
    /// streaming around a point, while some of what it counts there is not
    /// in (`larp_gpu::pager` `STREAMING_PAUSE`). `xmem_stream_pressure_frame_update_q`
    /// breaks into the debugger over a starved pool while the byte is over 1.
    pub pause: usize,
    /// The title's flag of a blocking load, a byte: 1 from the start of a load it does with its
    /// game held to its end (one function writes it, +0x1C82B20), with no pause request held.
    /// `xmem_stream_pressure_frame_update_q` breaks over a starved pool while bit 0 is up too.
    pub blocking: usize,
    /// That break.
    pub starved_break: StarvedBreak,
    /// The table of the title's nine heaps by arena number (pointers), and the classes of those
    /// that keep their size, use, free bytes and the least ever free at +0x1230: the main heap's
    /// and the general one's. (An arena of no size is an object of a third class.)
    pub arenas: usize,
    pub heap_classes: [usize; 2],
    /// `g_mem_pager_window_A_prereserved` and
    /// `g_mem_pager_window_size_prereserved`: the windows the boot reserved
    /// (`xmem_init_memtype_heaps`), whose size overrides the init's argument.
    pub prereserved: usize,
    pub prereserved_size: usize,
    /// The windows' bases and size.
    pub window_a: usize,
    pub window_size: usize,
    pub window_b: usize,
}

/// The break of `xmem_stream_pressure_frame_update_q` over a starved pool: `int3`, the jump to the
/// function's plain exit that follows it, and two bytes of the padding after the function. The
/// `int3` is entered by a jump or from before, nothing enters past it.
#[derive(Debug, Clone, Copy)]
pub struct StarvedBreak {
    pub rva: usize,
    pub bytes: [u8; 5],
    /// The exit: it reads the stack alone.
    pub exit: usize,
}

/// Title functions `xmem_readback_item_alloc_dest_q` calls, by offset.
#[derive(Debug, Clone, Copy)]
pub struct ReadbackCalls {
    /// `fn(format) -> format`, for formats 20, 40, 55 and 118.
    pub substitute: usize,
    /// `fn(dimension, format, 0) -> blocks`.
    pub blocks: usize,
    /// `d3dx_format_bits_per_element_q(format)`.
    pub bits: usize,
    /// `fn(&block) -> getter` and `fn(item, getter)`.
    pub getter: usize,
    pub set_getter: usize,
    /// `tex_readback_copy_wanted_q(attributes, flags)`.
    pub copy_wanted: usize,
    /// `xmem_new16(size)`.
    pub new16: usize,
    /// `fn(&item.desc) -> bytes`.
    pub plain_size: usize,
}

/// The title's shared tables of views, one per global shader block and
/// frame half (`g_desc_global_tables`): the first bind of a block in a
/// frame runs the block's setter and rewrites every entry of its table,
/// then sets the block's byte in `g_desc_global_table_written`; a bind
/// that finds the byte set binds the table's address alone. Nothing orders
/// the threads that record: each that binds a block before the first has
/// set its byte rewrites the same table, while one that has finished may be
/// recording draws that name it. The console reads the entries when the
/// card runs the draws; we read them when a draw is recorded.
#[derive(Debug, Clone, Copy)]
pub struct GlobalTables {
    /// `desc_global_table_bind_gfx_q(context, block)` and
    /// `desc_global_table_bind_compute_q(context, block)`, two integer
    /// arguments each.
    pub binds: [Function; 2],
    /// Offset in the image of `g_desc_global_table_written`, a byte per
    /// block (bit 0: written this frame), and the number of blocks.
    pub written: usize,
    pub blocks: usize,
}

/// What describes the title's descriptor tables to the layer
/// (`larp_gpu` `tablefill`).
/// A transient table is filled whole by one of two functions and
/// bound right after, in the same call on the same thread; the persistent
/// tables of the global blocks are objects made once at the title's init.
#[derive(Debug, Clone, Copy)]
pub struct DescriptorTables {
    /// `descriptor_table_fill(binding block, layout, table)` (graphics, and
    /// dispatches on a graphics context) and
    /// `cctx_descriptor_table_fill_impl` (async compute), the same
    /// arguments; neither returns a value. Each is reached only through the
    /// jump of its thunk, and writes every entry the layout names into the
    /// table, which nothing writes after.
    pub fills: [Function; 2],
    /// Offset in the image of `g_desc_global_tables`, `count` pointers to
    /// the table objects (null until the title's init makes them, and for
    /// a block whose hash has no layout); of the byte
    /// `desc_global_tables_create_q` sets when it has made them all; in an
    /// object, the layout pointer (its low two bits the root table index)
    /// and the table's address.
    pub objects: usize,
    pub count: usize,
    pub made: usize,
    pub layout_at: usize,
    pub table_at: usize,
}

/// The records of the lamps the card lights with.
#[derive(Debug, Clone, Copy)]
pub struct LightRecords {
    /// Offset in the image of the pointer to their ring (two buffers of 384 records of 512 bytes,
    /// one a frame; made by `light_create_resources`): its first words point to the buffers, each
    /// with its memory at +0x18.
    pub ring: usize,
    /// Offset in the image of how many records the last pass wrote (u32). `light_pass_deferred`
    /// writes records 0 to that number in order, closes its lock, and then stores the number.
    pub count: usize,
}

/// The render phases of a frame: the stretches the title's render thread
/// and its recording workers record one after another, each a numbered
/// kind of work.
#[derive(Debug, Clone, Copy)]
pub struct RenderPhases {
    /// `frame_render_phase_invoke(phase)`: calls a phase's function with
    /// its arguments, on the thread that records the phase into its
    /// contexts; the runner of serial phases and the workers' task
    /// function both go through it, and nothing else does.
    pub invoke: Function,
    /// The offset of the phase's number (32 bits) in the record it is
    /// called with.
    pub id: usize,
    /// Our names for the numbers we know.
    pub names: &'static [(u32, &'static str)],
}

/// The functions that write streamed memory with no write-back of its cache lines and no lock.
#[derive(Debug, Clone, Copy)]
pub struct StreamWrites {
    /// `(entity, index, matrix)`: packs the matrix into record `index` of the entity's batch. (The batch is at entity+110h,
    /// its count of 16 bits at +98h, its records of 64 bytes at +90h.)
    pub batch_transform: Function,
    /// `(child, index, up)`: moves the height in a record of the parent's batch. (The parent is at child+80h; the record's
    /// number is `i16` `index` of the list at +80h of the child's batch, which has as many as its +88h says.)
    pub batch_height: Function,
    /// `(child, parent)`: the child's distance into the parent's record that child+92h names (none: below 0).
    pub batch_distance: Function,
    /// `(chunks, stream) -> bool` and `(kind, stream) -> bool`: unpack to where the stream's +18h says, and move it on.
    pub unpack_parts: Function,
    pub unpack_one: Function,
}

/// The title's statements that a range of its graphics heap (regions R2 to
/// R4) is written, for the heap as a card buffer (`larp_gpu` `heapfeed`).
/// Each function is reached only by direct
/// calls, a function pointer or a jump to its entry, and none has an
/// inlined copy, so a detour at the entry sees every call.
#[derive(Debug, Clone, Copy)]
pub struct HeapEvents {
    /// `xmem_cache_writeback_range(address, len) -> u64`: the only cache
    /// write-back form for R4; [address, address + len) is final at the
    /// call (a len of 0 still writes one line back: empty). The frame
    /// heaps' write-back job calls it with [base, base + bottom cursor) of
    /// heaps 1 to 3 and the whole gpupool region.
    pub writeback: Function,
    /// `frameheap_flip()`: moves each frame heap to its next buffer (new
    /// base, cursors reset). Runs on the update thread at the sync with the
    /// render thread idle; at its entry base and cursors of the ending
    /// frame still stand.
    pub flip: Function,
    /// `frame_gpuqueue_enqueue_lists(batch, ...) -> u64`: the graphics
    /// queue's enqueue. At its entry the pages on the freed chains of the
    /// batch's entries are final. Also the nested enqueue of `kick` and
    /// `end_phase_submit`, on their thread, after the list close and the
    /// trim of the cursor and before anything is posted.
    pub enqueue_lists: Function,
    /// `frame_gpuqueue_enqueue_batch(queue, batch, ...) -> u64`: the compute
    /// queues' enqueue (from the async scheduler); the same chains.
    pub enqueue_batch: Function,
    /// `frame_gpuqueue_discard_batch_items_q(queue, batch) -> u64`: a batch
    /// that is never executed (an async context that recorded nothing): the
    /// pages on its entries' freed chains go back to the free list through
    /// `transient_pages_release_marked_q`, the one release besides the
    /// enqueues'. The same chains as the enqueues; nothing is read there.
    pub discard_batch: Function,
    /// `gctx_kick_q(cmdbuf, &token, ctx) -> u64`: a graphics context's
    /// mid-frame enqueue that keeps its page; closes the list, trims the
    /// cursor, then calls `enqueue_lists` on the same thread.
    pub kick: Function,
    /// `cctx_kick_async_q(cmdbuf, &token, cctx) -> u64`: an async compute
    /// context's enqueue that keeps its page; hands the batch to the async
    /// scheduler, which may enqueue it later on another thread.
    pub kick_async: Function,
    /// `gctx_end_phase_submit(ctx)`: when the context's flag byte at
    /// `submit_flag_at` is 1, closes its lists keeping the page and calls
    /// `enqueue_lists` on the same thread.
    pub end_phase_submit: Function,
    /// The four writers of material constants in the matcb pool (R3), each
    /// `fn(material, ...)`, whose bytes are final at their return:
    /// `gbuf_material_cb_instances_create_q(material)` (every block and the
    /// texture-index table), `gbuf_material_set_cb_param_q(material, u8
    /// param, source, size)` (one block, copy-on-write when stamped),
    /// `gbuf_material_set_texture_index_q(material, slot) -> u64` and
    /// `gbuf_material_rebuild_texture_indices_q(material)` (the table).
    pub material_create: Function,
    pub material_set_param: Function,
    /// `gbuf_material_copy_param_q(material, u8 param, source material, u8
    /// source param)`: a fifth writer. It copies one parameter from another
    /// material; for a constant parameter it writes the parameter's whole
    /// block in place into the pool, whatever the instance's stamp (its
    /// callers write a material they have just made or cloned). The block
    /// is final at its return. (For a texture parameter it goes on into
    /// `gbuf_material_set_texture_index_q`.)
    pub material_copy_param: Function,
    pub material_set_texture: Function,
    pub material_rebuild_textures: Function,
    /// `gbuf_material_bind_instances_q(material, ctx, descriptor)`: binds
    /// the table and the blocks the descriptor names and stamps each named
    /// handle with the frame counter, bound or not; a handle not stamped
    /// since it was written is bound for the first time. Once per draw.
    pub material_bind: Function,
    /// `sub_144EE0570(geometry, record, ..)` (six arguments): writes one
    /// 116-byte ray-tracing hit record at `record`; `*geometry` is the
    /// material, and the record's dword at `hit_table_at` is not 0 when it
    /// names the material's texture-index table (H[n], which it stamps).
    /// Detoured in diagnostics builds only (`larp_gpu` `tableslots`).
    pub hit_record: Function,
    pub hit_table_at: usize,
    /// `gpupool_record48_rebuild_q(set) -> u64`: writes one 48-byte record
    /// of the record pool (R3) when the set's word at `rebuild_at` is
    /// negative at entry; returns the record's index in its low bits.
    pub record_rebuild: Function,
    /// `drawpacket_build(item, model, u8, u32, u8 on the stack) -> u64`:
    /// writes the 92-byte draw record at item `record_at` (heap 1, top
    /// down) after its own write-backs, on every path; nothing writes it
    /// back.
    pub drawpacket_build: Function,
    /// `(job) -> bool`: the two jobs that build the draw records of a part of a view's entities,
    /// each through `drawpacket_build` (0x144EB1340, 0x145563920). A job's followers are let go only
    /// after its return, and a view's phases are recorded only after those.
    pub record_jobs: [Function; 2],
    /// `frameheap_view_finish_fill_items(vis) -> u64`: the first call of a
    /// view's finish job, on a job worker. For the view's entities that are
    /// not culled on the card it stores their instances into the per-LOD
    /// lists of their drawpacket items, which lie in frame heap 5 (R3,
    /// write-combined: no write-back announces them); the view's phases are
    /// recorded only after the job that follows releases the view's
    /// waiters, so at the function's return those lists are final. It ends
    /// in a jump to another function, whose return is its own.
    pub view_finish: Function,
    pub view_items: ViewItems,
    pub frame_heaps: FrameHeapGlobals,
    pub transient: TransientPages,
    pub page_ends: PageEnds,
    pub materials: MaterialInstances,
    pub record_pool: RecordPool,
    pub memory_pools: MemoryPools,
    pub record_frees: RecordFrees,
    /// Offset in the drawpacket item of the 92-byte record's address, and
    /// the record's size.
    pub draw_record_at: usize,
    pub draw_record: usize,
}

/// The instance lists a view's finish job fills on the CPU
/// (`HeapEvents::view_finish`), as the title's structures hold them.
#[derive(Debug, Clone, Copy)]
pub struct ViewItems {
    /// Offset in `vis` of the view's id (an i32).
    pub view_at: usize,
    /// `g_frameheap_view_cpu_instance_lists` (offset in the image): per
    /// view, `list_stride` bytes apart, a u32 count at `count_at` and the
    /// address of the entries at `entries_at`.
    pub lists: usize,
    pub list_stride: usize,
    pub count_at: usize,
    pub entries_at: usize,
    /// An entry's size, and where it holds its entity.
    pub entry: usize,
    pub entry_entity_at: usize,
    /// An entity is passed over when the byte at `skip_at` has `skip_bit`.
    pub skip_at: usize,
    pub skip_bit: u8,
    /// An entity's drawpacket items: a u32 count at `item_count_at`, their
    /// addresses from `items_at`, at most `items_most` stored; an address
    /// of 0 is no item.
    pub item_count_at: usize,
    pub items_at: usize,
    pub items_most: usize,
    /// The u32 of an item that names its view (the bits from `view_shift`
    /// up) and its sub-item (`sub_mask` at `sub_shift`): the finish job
    /// takes the view's item with sub-item 0
    /// (`pass_entity_view_item_find(entity, view, 0)`).
    pub item_key_at: usize,
    pub view_shift: u32,
    pub sub_shift: u32,
    pub sub_mask: u32,
    /// An item's per-LOD lists: `lods` addresses from `lod_lists_at` (0: no
    /// list), each of as many `list_entry`-byte entries as the u32 at
    /// `record_count_at` of the item's draw record
    /// (`HeapEvents::draw_record_at`) says.
    pub lod_lists_at: usize,
    pub lods: usize,
    pub list_entry: usize,
    pub record_count_at: usize,
    /// The frame's instance map, which the finish job asks for the slot of
    /// each listed object whose entity has an item, and asks without an end:
    /// its probe goes on to the next group until it finds the key, so an
    /// object the map does not hold keeps the job (and with it the frame)
    /// turning for ever. Offset in the image of the map's u32 count of
    /// groups (a power of two); its u32 count of entries follows, its
    /// groups' address at `map + 8`. A group is `map_group` bytes: 16
    /// control bytes (the hash's low 7 bits, 0x80 empty), then 16 slots of
    /// 8 bytes whose u32 key comes first.
    pub map: usize,
    pub map_group: usize,
    /// Where an entry holds the object whose key the job asks for (the
    /// entity is at `entry_entity_at`).
    pub entry_object_at: usize,
    /// The object's key: its pool's index is the byte at `pool_at`; the
    /// pools' descriptors are eight bytes apart from `pools` (offset in the
    /// image), each with the pool's base at 0, its u32 stride at
    /// `pool_stride_at` and the address of its u32 generations at
    /// `pool_generations_at`. The key is the object's index in the pool (17
    /// bits), the pool's index (5 bits) above it and the index's
    /// generation shifted left by five in the top ten bits; an entry
    /// without an object has key 0x1FFFF.
    pub pool_at: usize,
    pub pools: usize,
    pub pool_stride_at: usize,
    pub pool_generations_at: usize,
}

/// The frame heaps as the title's globals hold them (offsets in the image),
/// valid once `frameheap_init_layout` has run.
#[derive(Debug, Clone, Copy)]
pub struct FrameHeapGlobals {
    /// `g_frameheap_base`: per heap (index 0 to 5) the current buffer's
    /// base, eight bytes; written only by plain stores (the flip, the
    /// layout).
    pub base: usize,
    /// `g_frameheap_state`: per heap eight bytes, the low dword the bottom
    /// cursor and the high dword the top cursor, both byte offsets from
    /// the base; written only by `lock cmpxchg` and the flip.
    pub state: usize,
    /// `g_frameheap_buffers`: per heap `buffer_slots` buffers of eight
    /// bytes, `buffer_stride` apart; a slot past the heap's count is 0.
    pub buffers: usize,
    pub buffer_stride: usize,
    pub buffer_slots: usize,
    /// Per heap its size in bytes and its count of buffers (u32 each).
    pub sizes: usize,
    pub counts: usize,
    /// The heaps the CPU writes bottom up and the write-back job writes
    /// back (1 to 3, in R4), and the one only the card writes (4, in R3).
    /// Heap 5 (R3) the CPU writes: the instance lists of [`ViewItems`].
    pub written_back: [usize; 3],
    pub cards: [usize; 1],
    /// The gpupool region (in R4): its address and its size in bytes (u64
    /// each), which the write-back job writes back whole.
    pub gpupool: usize,
    pub gpupool_size: usize,
}

/// The transient pool (R2) and what the enqueues read of its pages.
#[derive(Debug, Clone, Copy)]
pub struct TransientPages {
    /// Offsets in the image, written once by `transient_pool_init`:
    /// `g_transient_pool_base` (u64, page 0's address), `g_transient_pool_size`
    /// (u64 bytes), `g_transient_page_count` and `g_transient_page_size`
    /// (u32 each). Page i is [base + i * size, + size).
    pub pool_base: usize,
    pub pool_size: usize,
    pub page_count: usize,
    pub page_size: usize,
    /// In a submit batch: its first entry (a pointer). In an entry: the
    /// next entry and the head of its freed page chain (pointers; both
    /// chains end at 0). In a page record: the next record and the page's
    /// memory.
    pub batch_entries_at: usize,
    pub entry_next_at: usize,
    pub entry_freed_at: usize,
    pub page_next_at: usize,
    pub page_memory_at: usize,
    /// In an entry: the head of the chain of pages first taken while it was
    /// its context's newest entry; in a page record: the next on that chain
    /// (`transient_page_take` links them; the chain ends at 0).
    pub entry_taken_at: usize,
    pub page_next_taken_at: usize,
    /// In a context's page state (`cmdbuf`): the current page record (0
    /// none), the top-down cursor (a pointer) and the bytes left (u32).
    pub page_at: usize,
    pub cursor_at: usize,
    pub left_at: usize,
    /// The granule of the trim before a keep-enqueue: the cursor is lowered
    /// by `min(cursor % trim, bytes left)`.
    pub trim: usize,
    /// In a graphics context: its page state, and the byte
    /// `gctx_end_phase_submit` acts on when it is `submit_flag`.
    pub context_cmdbuf_at: usize,
    pub submit_flag_at: usize,
    pub submit_flag: u8,
}

/// Where a context lets go of its transient page, with its cursor still to
/// be read: the last byte handed out of the page (the title hands them out
/// from the page's end down, and only the context that holds a page hands
/// out of it).
#[derive(Debug, Clone, Copy)]
pub struct PageEnds {
    /// The takes of a new page when the current one has no room,
    /// `ring_page_refill_wait(context, ..) -> page record` for graphics and
    /// its twin for compute, each with the offset of the page state in its
    /// context. At the entry the state is still the old page's; the caller
    /// stores the new one after the return. Nothing else takes a page.
    pub takes: [(Function, usize); 2],
    /// `sub_140007270(cmdbuf)`: closes a graphics context's list, and is the
    /// last that can hand out bytes before the context gives its page back
    /// (`sub_144DAA110`, which clears the state).
    pub list_close: Function,
    /// `sub_144DA9E70(context, u8 keep) -> batch`: closes a graphics context
    /// and returns the batch of its lists; with `keep` 0 its page is given
    /// back.
    pub context_close: Function,
    /// Offset in the image of the pointer to the page records (record i is
    /// page i's), a record's size, and the offset in it of the count of
    /// references (u32).
    pub records: usize,
    pub record: usize,
    pub refs_at: usize,
}

/// A material's constant instances in the matcb pool. P = *material,
/// S = *P; the handles H at `handles_at` in the material (16 bytes each,
/// `{ptr, stamp}`; 0 none): block i at H[i], the texture-index table at
/// H[n] when the table has slots.
#[derive(Debug, Clone, Copy)]
pub struct MaterialInstances {
    pub handles_at: usize,
    pub handle: usize,
    pub stamp_at: usize,
    /// In S: n, the count of constant blocks (a byte); the pointer to their
    /// sizes (u16 each); the pointer to the parameter table, whose entry
    /// for parameter p (from 1) is at `param_stride * (p - 1)` and holds
    /// its block's index (u16) at `param_block_at`.
    pub block_count_at: usize,
    pub block_sizes_at: usize,
    pub params_at: usize,
    pub param_stride: usize,
    pub param_block_at: usize,
    /// In a parameter's record: its kind (a byte) at `param_kind_at`;
    /// `param_constant` is a constant parameter, whose bytes lie in a block.
    pub param_kind_at: usize,
    pub param_constant: u8,
    /// In P: t, the texture-index table's slots (a byte; 4 bytes each).
    pub table_slots_at: usize,
    pub table_slot: usize,
    /// The title's global `g_desc_view_index_base`: the record of view slot
    /// 0, from which a table's slot numbers count in records.
    pub view_index_base: usize,
    /// In the bind descriptor (bytes): the table's root constant
    /// (`no_root_constant`: none) and its view flag (non-zero: bound as a
    /// view); either names the table. Then the count c of texture indices,
    /// the c indices, the count m of blocks and the m block indices.
    pub bind_root_at: usize,
    pub bind_view_at: usize,
    pub bind_textures_at: usize,
    pub no_root_constant: u8,
}

/// The title's memory pools (`atMemoryPool`, 24 made at render init by
/// `0x140CC0F80`): fixed-stride records carved from the gpupool region, each
/// pool with a byte per record whose bit 0 is set while the record is in
/// use. The allocator `0x144F3F960` pops the free list and sets the bit
/// before its caller writes the record; the deferred free `0x145244D50`
/// clears it and writes the free-list link into the record's first dword.
/// Read only by `LARP_FED_POOL_NARROW` (`apps/larp` `heap_events`).
#[derive(Debug, Clone, Copy)]
pub struct MemoryPools {
    /// Offset in the image of the pools' count (u32) and of their
    /// descriptors' table (a pointer each, 0 none).
    pub count: usize,
    pub table: usize,
    /// The pools the table has room for.
    pub most: usize,
    /// In a descriptor: the in-use byte map (a pointer), the records' base
    /// (a pointer), the stride and the count of records (u32 each).
    pub map_at: usize,
    pub records_at: usize,
    pub stride_at: usize,
    pub count_at: usize,
}

/// The record pool (R3) as `gpupool_record48_rebuild_q` writes it.
#[derive(Debug, Clone, Copy)]
pub struct RecordPool {
    /// In the set: the word that is negative when a record is to be
    /// written (i64).
    pub rebuild_at: usize,
    /// The bits of the return value that are the record's index.
    pub index_mask: u64,
    /// Offset in the image of the pool's descriptor Q (a pointer); in Q the
    /// records' base (a pointer) and their stride (u32); a record's size.
    pub pool: usize,
    pub records_at: usize,
    pub stride_at: usize,
    pub record: usize,
    /// In Q: the address of a byte for each record, its low bit set while
    /// the record is taken, and the count of records (u32).
    pub taken_at: usize,
    pub count_at: usize,
    pub room: RecordRoom,
}

/// How graphics records and the parts they name go back to their pools
/// (`larp_gpu::recfree`). A set names its parts by pointers; a part holds
/// its constants, its pool and its index there.
#[derive(Debug, Clone, Copy)]
pub struct RecordFrees {
    /// `sub_1400B4480(index)`: adds a 48-byte record to the current of two
    /// lists of records given back.
    pub record: Function,
    /// `sub_1400B44B0(pool: u8, index)`: the same for a part.
    pub part: Function,
    /// `sub_145244D50()`: makes the other two lists current and frees what is
    /// on them; once an update, before the update's rebuilds.
    pub swap: Function,
    /// Offset in the image of the parts' pools' descriptors, 24 pointers;
    /// each is laid out as the record pool's.
    pub part_pools: usize,
    /// In a pool's descriptor: the word of its free list (u64), and the
    /// lowest of the 17 bits of it that count the records taken.
    pub head_at: usize,
    pub taken_shift: u32,
    /// In the set: the count of its parts (u32), and the address of their
    /// pointers.
    pub parts_count_at: usize,
    pub parts_at: usize,
    /// In a part: its pool (u32), its index there (i32, negative: none), and
    /// the byte whose bit `part_changed` asks for the part to be written
    /// again.
    pub part_pool_at: usize,
    pub part_index_at: usize,
    pub part_flags_at: usize,
    pub part_changed: u8,
}

/// Where the title lays out the record pool's memory, before it makes the
/// pool there: the last of what it lays out in its first graphics arena.
#[derive(Debug, Clone, Copy)]
pub struct RecordRoom {
    /// The call of the function that lays the arena out; the pool is made
    /// by the call after it, from the two globals below.
    pub laid_out: CallSite,
    /// Offsets in the image of the records' address (a pointer) and bytes
    /// (u32), and of the arena's address and bytes (both u64).
    pub records: usize,
    pub bytes: usize,
    pub arena: usize,
    pub arena_bytes: usize,
    /// The records the title asks for.
    pub stock: usize,
    /// The most to make it: as many as the title's list of the records given
    /// back in a frame has places, which it fills with no check.
    pub most: usize,
}

/// TEMPORARY (phone audio): the title's speech functions, detoured in a
/// diagnostics build to log each line played and each change of a speech
/// sound's prepare result (`apps/larp` `hooks.rs` `speech`).
#[derive(Debug, Clone, Copy)]
pub struct Speech {
    /// `aud_speech_line_play_q(line, params) -> byte`: `line+48` points at
    /// the line's description (+0 and +8 its two names, +16 its volume
    /// type), `params+96` the route object's hash, `params+404` the player
    /// index the route set; after it, `line+24` holds the speech sound
    /// (state +532, 6 is dead) and that its owner at +456. 0 is failure.
    pub line_play: Function,
    /// `aud_speech_prepare_sound_q(owner, slot, a3)` and its override
    /// `aud_speech_prepare_with_dsp_q`: 0 ready, 1 pending, 2 failed.
    pub prepare_sound: Function,
    pub prepare_with_dsp: Function,
}

/// The audio mixer's lock leak, and the title's mode without an audio
/// output (`apps/larp` `hooks.rs` `audio_mix_unlock`).
///
/// `aud_mix_output_streams_q(manager, params)` (title+0x526_7720) takes
/// the stream manager's lock (`manager+0`, a recursive lock of the title's)
/// and, when the manager has no output stream (`manager+0x52C` is 0),
/// returns at once without giving it back. It is the engine's vtable
/// +0x80 (`aud_engine_mix_q`, title+0x526_7350), which every engine update
/// (`aud_engine_update_q`, title+0x6D_8DA0, run on a job worker) calls
/// last; the output setup also calls it to prefill, once the streams
/// exist. The manager has no stream when the title's setup of the default
/// playback device failed (`aud_engine_init_devices_q`, title+0x43A_EA20:
/// the endpoint enumeration, then `ISpatialAudioClient` and its render
/// stream, all the host's own COM): the engine then runs in its mode
/// without an output (`aud_engine_set_no_output_q(engine, on)`,
/// title+0x5A6_5430, `engine+0x3CDF9`). Its first update leaves the lock
/// held by the job worker, the audio thread (title+0x1E9_5040) waits for it
/// forever on its next pass, nothing empties the effect command buffers the
/// game thread fills each tick, and the title breaks in
/// `aud_cmdbuf_write_q` (title+0x4DC_BC9D) once one is full, about 15 s in
/// (frame 82). On the console the setup does not fail, so the path is not
/// taken. The early return is pointed at the function's own unlocking
/// exit, which ends the same way otherwise: the title then runs, without
/// sound, and the layer says so when it enters that mode. Whether sound
/// comes back is up to the title: its recovery thread (title+0x1DA_8740)
/// sets the outputs up again on a device change, every 100 ms until that
/// succeeds, and leaves the mode then only if a flag says that the setup
/// had failed at init (`recovery_flag`). Entered from the audio loop, as it
/// is when Windows has no active playback device for a moment (`engine+
/// 0x3DD80`, the count of them, is 0), the flag is not set: the devices are
/// set up again and the mix stays silent until the title restarts. The hook
/// sets the flag whenever the mode is entered, so both ways end alike. The
/// mode is also the engine's vtable +0x10, so a virtual call elsewhere would
/// reach the hook too; none was found.
///
/// Seen on one PC on its first runs, with the default playback device's
/// spatial sound never set; after it was set once (Windows Sonic for
/// Headphones, then Off again) the setup succeeded every time. Which call
/// failed is not known.
#[derive(Debug, Clone, Copy)]
pub struct AudioMixUnlock {
    /// Offset in the image of the early return's `je rel32` (after the
    /// lock and `cmp dword [rdi+52Ch], 0`), with its bytes.
    pub rva: usize,
    pub bytes: [u8; 6],
    /// Offset in the image of the function's unlocking exit (`mov rcx,
    /// rdi`, the epilogue, `vzeroupper` and a jump to the unlock; `rdi`
    /// holds the manager from before the lock on), with all its bytes. The
    /// early return's epilogue is the same but for the unlock, so the frame
    /// is as the exit expects it.
    pub tail: usize,
    pub tail_bytes: [u8; 30],
    /// `aud_engine_set_no_output_q(engine, on)`: `on` (dl) 1 when the
    /// title gives up on an output, 0 when it has one again; hooked to say
    /// so, every register kept.
    pub no_output: Function,
    /// Offset in the image of the recovery thread's `cmp byte [flag], 1`,
    /// with its bytes: they are how the flag is known to be the one meant.
    pub recovery_check: usize,
    pub recovery_bytes: [u8; 7],
    /// Offsets in the image of the call that the set-up of the output stream (title+0x1E7_F580)
    /// makes where a call of `ISpatialAudioClient`'s was refused, and of the teardown it calls.
    /// Every refusal jumps there with the call's HRESULT still in `eax` ([`AudioSetup`]).
    pub refused: usize,
    pub teardown: usize,
}

/// What the title's set-up of the output stream had got when a call was refused, read at
/// [`AudioMixUnlock::refused`]: `client` and `streams` from the stream manager (`rcx`), the
/// others from the set-up's frame. Each is cleared before the call that fills it.
///
/// Calls before it (the list of devices, the default one, its activation as a whole) end in
/// other places and are not seen here.
#[derive(Debug, Clone, Copy)]
pub struct AudioSetup {
    /// The `ISpatialAudioClient`.
    pub client: u64,
    /// Its enumerator of object formats, and the first format.
    pub formats: u64,
    pub format: u64,
    /// Streams asked for.
    pub streams: u32,
    pub hresult: i32,
}

impl AudioSetup {
    /// Offsets in the stream manager.
    pub const CLIENT: usize = 0x4F0;
    pub const STREAMS: usize = 0x4FC;
    /// Offsets from the return address of the call at [`AudioMixUnlock::refused`]. The frame's
    /// `rbp` is 0xA8 above it (`lea rbp, [rsp+80h]`, `sub rsp, 20h`, the address itself).
    pub const FORMATS: usize = 0xA8 - 0x38;
    pub const FORMAT: usize = 0xA8 - 0x28;

    /// The call that was refused.
    pub fn call(&self) -> &'static str {
        match self {
            Self { client: 0, .. } => "IMMDevice::Activate(ISpatialAudioClient)",
            Self { formats: 0, .. } => "ISpatialAudioClient::GetSupportedAudioObjectFormatEnumerator",
            Self { format: 0, hresult: 0.., .. } => "IAudioFormatEnumerator::GetCount (no format)",
            Self { format: 0, .. } => "IAudioFormatEnumerator::GetCount or GetFormat",
            Self { streams: 0, .. } => "ISpatialAudioClient::IsAudioObjectFormatSupported",
            _ => "ISpatialAudioClient::ActivateSpatialAudioStream",
        }
    }
}

impl AudioMixUnlock {
    /// Where in the engine the count of active playback devices is (u32).
    pub const DEVICES: usize = 0x3_DD80;

    /// Offset in the image of the flag that lets the recovery thread leave the mode without
    /// an output: the operand of [`Self::recovery_check`].
    pub fn recovery_flag(&self) -> usize {
        let [_, _, rel @ .., _] = self.recovery_bytes;
        (self.recovery_check + self.recovery_bytes.len()).wrapping_add_signed(i32::from_le_bytes(rel) as isize)
    }

    /// The `je rel32` that goes to [`Self::tail`] in place of
    /// [`Self::bytes`]; `None` if the distance does not fit.
    pub fn patched(&self) -> Option<[u8; 6]> {
        let rel = i32::try_from(self.tail as i64 - (self.rva as i64 + 6)).ok()?;
        let mut code = [0x0F, 0x84, 0, 0, 0, 0];
        code[2..].copy_from_slice(&rel.to_le_bytes());
        Some(code)
    }
}

/// The title's fence wait and its default comparison helper.
#[derive(Debug, Clone, Copy)]
pub struct FenceWait {
    pub wait: Function,
    pub default_compare: usize,
}

/// The title's store of its memory-gate word: `*word = counter` when the
/// word exists (0x14044B6B0, called once a frame through the arena
/// system's callback 0x142678250), the release of the card waits its
/// lists put on that word (0x14031A6F0, `ctx_wait_frame_counter`:
/// `wait(word, GREATER_EQUAL, counter)`). Replaced whole under lgx so the
/// layer's held gates are checked right after the store
/// (`larp_hle::lgx::gate`).
#[derive(Debug, Clone, Copy)]
pub struct GateStore {
    pub store: Function,
    /// Where the title keeps the word's address (8 bytes from its own heap,
    /// made in `D3D12XboxCreateDevice`).
    pub word: usize,
    /// The counter the store writes.
    pub counter: usize,
}

/// The hooks of one build.
#[derive(Debug, Clone, Copy)]
pub struct Hooks {
    /// BLAKE3 of the original executable, hex.
    pub blake3: &'static str,
    pub pieces: Option<Pieces>,
    pub streamed: Option<StreamedChunks>,
    pub stream_pager: Option<StreamPager>,
    pub render_phases: Option<RenderPhases>,
    /// `frame_render_phases_create()`: builds every render phase once, in
    /// the session start that follows the start press. Its constructors
    /// create the title's second batch of pipelines, and it ends by
    /// waiting for all its pipeline jobs (`shd_pso_jobs_wait_all`).
    pub render_phases_create: Option<Function>,
    pub watchdog: Option<Watchdog>,
    pub job_pools: Option<JobPools>,
    pub job_join: Option<JobJoin>,
    pub tint_lookup: Option<TintLookup>,
    pub wait_pools: Option<WaitPools>,
    pub title_lock: Option<TitleLock>,
    pub record_sets: Option<RecordSets>,
    /// `frame_game_state_ingame_tick_q(state)`: one frame of the game in
    /// play, on the title's update thread, called by its state machine
    /// with the state object alone. It runs the tick's job graph (the pads
    /// are read in it, then the game updates), waits for the render thread
    /// and builds the frame's draws. The loading screen does not come
    /// through it.
    pub ingame_tick: Option<Function>,
    /// `frame_post_frame_token(token)`: the render thread, at the start of
    /// each of its frames (`frame_new_gpu_frame_q`, its one caller), posts
    /// the frame's token item to the submit thread. `token` is 0 for a
    /// frame whose record has none: the submit thread then runs the item as
    /// `WaitFrameEventX(origin)`. A record that has its token passes it,
    /// and the item makes no device call.
    pub post_frame_token: Option<Function>,
    /// The number of the frame, as the title's shaders have it (`+0x5f0` of the frame's constants): it moves their
    /// dither and noise on, for its own anti-aliasing to blend. Without that (the byte at the second address is not 1)
    /// the function gives 0 for every frame and the title counts none.
    pub frame_number: Option<(Function, usize)>,
    /// `job_group_join_q(group)`: waits until the jobs of a group are done
    /// (its count at +0x48, its event at +0x50), then calls the group's own
    /// function at +0x40 of its table. It takes the group alone.
    pub job_group_join: Option<Function>,
    /// `sem_render_done_wait()`: the update thread, in each tick, until the
    /// render thread is done with the frame before. Its one caller is the
    /// hand-over of the frame.
    pub render_done_wait: Option<Function>,
    /// `job_run(job, _, _, _)`: runs a job of the title's on the thread that took it, then those it
    /// leaves to that thread, one after another. A job: its function at +0x50, its group at +0x80.
    pub job_run: Option<Function>,
    /// `job_told(told, job)`: a job is done, its group not yet told (its count goes down after).
    /// Called by [`Hooks::job_run`] for each job done in it, and by the function that ends a job
    /// which waited for something else. It stores the job and returns.
    pub job_told: Option<Function>,
    /// `part_run(item)`: runs one part of a job that was split over the workers. The item has the job at
    /// +0x18, and that the parts' function at +0x30. After the last part it goes on with [`Hooks::job_run`].
    pub part_run: Option<Function>,
    pub fence_wait: Option<FenceWait>,
    pub gate_store: Option<GateStore>,
    pub global_tables: Option<GlobalTables>,
    pub descriptor_tables: Option<DescriptorTables>,
    pub light_records: Option<LightRecords>,
    pub wcheap: Option<WcHeapWrites>,
    pub upscaler_mode: Option<UpscalerMode>,
    pub capacities: Option<Capacities>,
    pub range_allocator: Option<RangeAllocator>,
    pub constant_heap: Option<ConstantHeap>,
    /// More recording threads than the build's five (`crate::subrender`).
    pub subrender: Option<&'static crate::subrender::Subrender>,
    /// The sun's shadow cascades (`crate::cascades`).
    pub cascades: Option<&'static crate::cascades::Cascades>,
    pub viewports: Option<Viewports>,
    /// `xmem_alloc_wc_256_or_break(size) -> address`: a block of ray-tracing structure memory
    /// from the write-combined heap (it calls `xmem_alloc_bvh_q(size, 1)` and breaks on a null
    /// return). Its callers: the structure arena's block (`xmem_bvh_arena_create_q`), each top
    /// level's block (`gbuf_rtobj_create_instance_rings_q`), the cube's and the quad's
    /// (`rt_make_single_geometry_bvh_record_q`). Its entry displaces the frame's allocation and
    /// `mov dl, 1`; the relative call after them cannot be displaced. Detoured with
    /// `bvh_free`, or neither is.
    pub bvh_alloc: Option<Function>,
    /// `xmem_free_bvh(memory)`: gives the memory of a ray-tracing structure back (to the
    /// structure arena when the arena's owns entry says it holds it, else to the
    /// write-combined heap); every caller delays it past the GPU's last use. Its callers are
    /// reached through a jump to it.
    pub bvh_free: Option<Function>,
    /// Offset in the image of `g_mem_bvh_arena_q`: the ray-tracing structure arena, an
    /// allocator object (null before it is made and after the device's end) whose vtable entry
    /// +0x48 takes (this, address) and returns, under a lock of the title's, the size of the
    /// range it handed out there, 0 for an address it did not hand out, and entry +0xC0 (this,
    /// address) whether the address lies in its block (`larp_gpu::bvh`).
    pub bvh_arena: Option<usize>,
    /// Offset in the image of `g_mem_bvh_alloc_fail_count_q`: two qwords counting the title's
    /// failed allocations of structure memory (read by diagnostics builds).
    pub bvh_alloc_fail: Option<usize>,
    pub rt_scene_pass: Option<RtScenePass>,
    pub rt_books: Option<RtBooks>,
    pub bodies: Option<Bodies>,
    pub hit_loops: Option<HitLoops>,
    pub task_bits: Option<TaskBits>,
    pub entity_buffer: Option<EntityBuffer>,
    /// A character's hair in the sun's shadow tiles.
    pub hair_box: Option<HairBox>,
    /// `desc_view_pool_free(slot)`: gives a slot of the view heap's pool of
    /// single views back by storing the free list's link into the first
    /// dword of the slot's 32-byte record; no device call. The only writer
    /// of the free list besides the pool's init and its alloc; its callers
    /// reach it through a jump and a tail call.
    pub view_pool_free: Option<Function>,
    /// `tex_stream_band_from_thresholds(d2, thresholds, n, scale) -> band`
    /// (xmm0, rdx, r8d, xmm3; the band in eax): the first `i` below `n`
    /// with `thresholds[i] > d2 * scale` (an unordered compare is not
    /// above), else `n`, through the byte table {3, 2, 1, 0, 0, 0, 0, 0}.
    /// A leaf, and the one place every streamed texture's band is chosen:
    /// its five callers are the entity, sized, type-2 and drawable request
    /// paths, which cap the result by the view afterwards.
    /// Replaced whole (`apps/larp` `hooks.rs`
    /// `stream_band`).
    pub stream_band: Option<Function>,
    pub settings: Option<SettingsManager>,
    /// The title's world LOD scale and the metres global beside it, which
    /// the layer's `lod_scale` option holds (`apps/larp` `hooks.rs`
    /// `lod_scale`).
    pub lod_scale: Option<LodScale>,
    pub copy_back: Option<CopyBack>,
    pub mip_counts: Option<MipCounts>,
    pub video_planes: Option<VideoPlanes>,
    pub heap_events: Option<HeapEvents>,
    /// Read only where streamed memory lies on the card (`LGX_STREAM_ON_CARD`, `apps/larp` `stream_writes`).
    pub stream_writes: Option<StreamWrites>,
    pub rain_height_range: Option<RainHeightRange>,
    pub session_end: Option<SessionEnd>,
    pub title_ends: Option<TitleEnds>,
    pub speech: Option<Speech>,
    pub audio_mix_unlock: Option<AudioMixUnlock>,
    pub first_person: Option<FirstPerson>,
    pub population: Option<Population>,
    pub local_shadows: Option<LocalShadows>,
    /// The lamps' kept shadow maps.
    pub lamp_maps: Option<LampMaps>,
    pub frame_counters: Option<FrameCounters>,
    pub light_cut: Option<LightCut>,
    /// Offsets in the image of `mov r8d, 10h` (`41 B8 10 00 00 00`), the
    /// alignment each function that uploads a constant buffer passes to
    /// the transient pool's allocator for it: the deferred uploads
    /// (`gctx_upload_cbv_slot_impl`, `cctx_upload_cbv_slot_impl_q`), the
    /// immediate ones (`gctx_upload_cbv_now_impl`,
    /// `cctx_upload_cbv_now_impl`) and the ranges the caller fills
    /// (`gctx_fill_cbv_now_impl`, `cctx_fill_cbv_now_impl`). The
    /// allocator aligns from the pool's base, top down, and nothing else
    /// reads the alignment: the view's size is rounded by other code, no
    /// two allocations are taken to be adjacent, and a page that fills
    /// earlier is followed by a new one. With 100h the constants lie on
    /// 256 bytes, which a constant buffer view on the PC must.
    pub constant_alignments: &'static [usize],
}

const HOOKS: &[Hooks] = &[Hooks {
    blake3: "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93",
    fence_wait: Some(FenceWait {
        wait: Function {
            rva: 0x4FB_0AD0,
            entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x58],
            rip_relative: &[],
        },
        default_compare: 0x10_A330,
    }),
    gate_store: Some(GateStore {
        // mov rax, [rip + word] (compared only: the function is replaced, not run).
        store: Function { rva: 0x44_B6B0, entry: &[0x48, 0x8B, 0x05, 0x19, 0xBF, 0x19, 0x07], rip_relative: &[3] },
        word: 0x75E_75D0,
        counter: 0x689_1A00,
    }),
    constant_alignments: &[0x4D9_F530, 0x4EE_CCD0, 0x3_78DD, 0x4_C11D, 0x248_D6ED, 0x248_D79D],
    pieces: Some(Pieces {
        create: Function {
            rva: 0x006_DC20,
            // Three pushes.
            entry: &[0x41, 0x57, 0x41, 0x56, 0x56],
            rip_relative: &[],
        },
        lock: Function {
            rva: 0x512_1690,
            // Three pushes.
            entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55],
            rip_relative: &[],
        },
        graphics_root_view: Function {
            rva: 0x4F8_0240,
            // Three pushes and the frame's allocation.
            entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20],
            rip_relative: &[],
        },
        compute_root_view: Function {
            rva: 0x248_FF90,
            // The load of window A's base, RIP-relative.
            entry: &[0x4C, 0x8B, 0x0D, 0x29, 0xDB, 0x98, 0x07],
            rip_relative: &[3],
        },
        bvh_geometry: Function {
            rva: 0x4EE_0430,
            // Three pushes.
            entry: &[0x41, 0x57, 0x41, 0x56, 0x56],
            rip_relative: &[],
        },
        uav_alias: Function {
            rva: 0x06E_B570,
            // Four pushes.
            entry: &[0x41, 0x56, 0x56, 0x57, 0x53],
            rip_relative: &[],
        },
        loads: &[
            // sub_140033CC0, twice.
            Load { rva: 0x003_3EF9, old: &[0x48, 0x8B, 0x50, 0x18], new: &[0x48, 0x8B, 0x50, 0x38] },
            Load { rva: 0x003_433E, old: &[0x49, 0x8B, 0x51, 0x18], new: &[0x49, 0x8B, 0x51, 0x38] },
            // sub_1409D3540.
            Load { rva: 0x09D_3995, old: &[0x48, 0x8B, 0x50, 0x18], new: &[0x48, 0x8B, 0x50, 0x38] },
            // xmem_vglass_draw_vertex_copy_q.
            Load { rva: 0x0EF_5F6F, old: &[0x48, 0x8B, 0x50, 0x18], new: &[0x48, 0x8B, 0x50, 0x38] },
            // sub_14141F930.
            Load { rva: 0x142_01C5, old: &[0x48, 0x8B, 0x56, 0x18], new: &[0x48, 0x8B, 0x56, 0x38] },
            // sub_1439DAA00.
            Load { rva: 0x39D_B069, old: &[0x49, 0x8B, 0x57, 0x18], new: &[0x49, 0x8B, 0x57, 0x38] },
            // xmem_vglass_entry_draw_vertex_copy_q.
            Load { rva: 0x39D_B2F6, old: &[0x48, 0x8B, 0x57, 0x18], new: &[0x48, 0x8B, 0x57, 0x38] },
            // gbuf_thread_ring_draw_all_q.
            Load { rva: 0x3A0_0EFC, old: &[0x48, 0x8B, 0x50, 0x18], new: &[0x48, 0x8B, 0x50, 0x38] },
            // pass_geom_draw_vb_override_q (displacement at +4).
            Load { rva: 0x43C_5937, old: &[0x49, 0x8B, 0x54, 0x24, 0x18], new: &[0x49, 0x8B, 0x54, 0x24, 0x38] },
            // gctx_bind_vpull_vb_and_ib_q.
            Load { rva: 0x4B9_5C27, old: &[0x48, 0x8B, 0x57, 0x18], new: &[0x48, 0x8B, 0x57, 0x38] },
            // pass_vfxvbuffer_draw_geom_cb.
            Load { rva: 0x4E9_6CBB, old: &[0x48, 0x8B, 0x50, 0x18], new: &[0x48, 0x8B, 0x50, 0x38] },
            // sub_144F80120.
            Load { rva: 0x4F8_01C6, old: &[0x48, 0x8B, 0x50, 0x18], new: &[0x48, 0x8B, 0x50, 0x38] },
            // The compute setter's one caller.
            Load { rva: 0x325_A33B, old: &[0x48, 0x8B, 0x50, 0x18], new: &[0x48, 0x8B, 0x50, 0x38] },
        ],
        calls: PiecesCalls {
            alloc_gpu_memory: 0x247_4690,
            free_gpu_memory: 0x010_86B0,
            wants_d3d_resource: 0x55A_C2B0,
            check_hresult: 0x4E9_B660,
            view_pool_alloc: 0x006_DE60,
            transient_page_release: 0x4DA_9F50,
            plane_layout: 0x512_1980,
            bits_per_element: 0x4D9_F3C0,
            new_rw: 0x06E_BAA0,
            alias_make_views: 0x06E_B6B0,
            alias_views_release: 0x119_0230,
            buffer_release: 0x4FA_F600,
        },
        globals: PiecesGlobals {
            device: 0x75D_F048,
            device_main: 0x875_9D00,
            resource_iid: 0x63F_A690,
            buffer_desc: 0x615_C080,
            window_a: 0x9E1_DAC0,
            window_size: 0x9E1_DAC8,
            window_b: 0x9E1_DAD0,
            placed_vtable: 0x61E_0350,
            vertex_vtable: 0x65F_6FB0,
        },
        graphics_address_at: 0xDA40,
        graphics_size_at: 0xDA60,
        graphics_dirty_at: 0x24,
        graphics_page_at: 0x4_7A00,
        compute_address_at: 0xDAC0,
        compute_size_at: 0xDAE0,
        compute_dirty_at: 0x1_252C,
    }),
    streamed: Some(StreamedChunks {
        place: Function {
            rva: 0x50F_75C0,
            // The load of window A's base, RIP-relative (then the compare
            // with window B's, a short branch and a return).
            entry: &[0x48, 0x8B, 0x05, 0xF9, 0x64, 0xD2, 0x04],
            rip_relative: &[3],
        },
        // The place functions 0x54BCA0, 0x794690 and 0x50EA770.
        final_places: &[(0x54_BCDC, "drawable"), (0x79_46CC, "fragment"), (0x50E_A7F8, "drawable dictionary")],
        // The texture dictionaries' place function 0x23C5540: it fixes up a list of texture objects (0x324F20) only.
        texture_places: &[0x23C_55C8],
        // The ray-tracing structures' place function 0x4B2160 (the place slots of both of their stores lead there).
        tree_places: &[0x4B_2199],
        release: Function {
            rva: 0x4F8_EB60,
            // The frame's allocation.
            entry: &[0x48, 0x81, 0xEC, 0x98, 0x00, 0x00, 0x00],
            rip_relative: &[],
        },
        release_map: Function {
            rva: 0x4F8_EA40,
            // Five pushes.
            entry: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53],
            rip_relative: &[],
        },
        window_a: 0x9E1_DAC0,
        window_size: 0x9E1_DAC8,
        window_b: 0x9E1_DAD0,
        // Each begins with four pushes (r15, r14, r13, r12).
        vertex_copy_fills: [
            Function { rva: 0x9B_1CC0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54], rip_relative: &[] },
            Function { rva: 0xF8_33E0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54], rip_relative: &[] },
            Function { rva: 0x336_1680, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54], rip_relative: &[] },
        ],
    }),
    stream_pager: Some(StreamPager {
        // Four pushes (r15, r14, r13, r12).
        init: Function { rva: 0x1E6_C110, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54], rip_relative: &[] },
        // Four pushes (r14, rsi, rdi, rbx).
        alloc_map: Function { rva: 0x14_C640, entry: &[0x41, 0x56, 0x56, 0x57, 0x53], rip_relative: &[] },
        // Three pushes (r15, r14, r13).
        free_map: Function { rva: 0x4F8_ED40, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
        // Four pushes (r14, rsi, rdi, rbx).
        span_encode: Function { rva: 0x4FF_D920, entry: &[0x41, 0x56, 0x56, 0x57, 0x53], rip_relative: &[] },
        // Six pushes (r15, r14, rsi, rdi, rbp, rbx).
        readback_dest: Function {
            rva: 0x97_99E0,
            entry: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53],
            rip_relative: &[],
        },
        // Two pushes (rsi, rdi), then sub rsp, 0x28.
        pool_block_alloc: Function { rva: 0x221_B9E0, entry: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28], rip_relative: &[] },
        // Three pushes (rsi, rdi, rbx), then sub rsp, 0x20.
        pool_block_free: Function { rva: 0x4F8_F330, entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20], rip_relative: &[] },
        // Three pushes (rsi, rdi, rbx), then sub rsp, 0x30.
        pager_queue_map: Function { rva: 0x28C_B9B0, entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30], rip_relative: &[] },
        // Five pushes (r15, r14, rsi, rdi, rbx), then sub rsp, 0x20.
        pool_table_init: Function { rva: 0x555_B0F0, entry: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53], rip_relative: &[] },
        // Two pushes (rsi, rbx), then sub rsp, 0x28.
        mip_charge: Function { rva: 0x221_C0C0, entry: &[0x56, 0x53, 0x48, 0x83, 0xEC, 0x28], rip_relative: &[] },
        // A push (rsi), then sub rsp, 0x20.
        mip_release: Function { rva: 0x221_C130, entry: &[0x56, 0x48, 0x83, 0xEC, 0x20], rip_relative: &[] },
        // Four pushes (r14, rsi, rdi, rbx).
        range_busy: Function { rva: 0x4FD_2870, entry: &[0x41, 0x56, 0x56, 0x57, 0x53], rip_relative: &[] },
        block_bytes: 0x71B_FAF8,
        block_slack: 0x71B_FB00,
        readback_calls: ReadbackCalls {
            substitute: 0x248_4B20,
            blocks: 0x515_1F10,
            bits: 0x4D9_F3C0,
            getter: 0x97_9BC0,
            set_getter: 0x19_C380,
            copy_wanted: 0x4F6_68F0,
            new16: 0x4F9_7130,
            plain_size: 0x97_9820,
        },
        // `push rsi`, `push rdi`, `push rbx`, `mov eax, 10B0h`; the call of the
        // stack probe follows.
        pressure_check: Function {
            rva: 0x227_9A30,
            entry: &[0x56, 0x57, 0x53, 0xB8, 0xB0, 0x10, 0x00, 0x00],
            rip_relative: &[],
        },
        // Four pushes (r15, r14, r13, r12); rsi, rdi, rbp, rbx follow.
        load_memory: Function {
            rva: 0x501_41E0,
            entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54],
            rip_relative: &[],
        },
        // `push rbp` and four pushes (r15, r14, r13, r12).
        issue_requests: Function {
            rva: 0x544_27B0,
            entry: &[0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54],
            rip_relative: &[],
        },
        // Four pushes (r15, r14, r13, r12); rsi, rdi, rbp, rbx follow.
        load_pass: Function {
            rva: 0x259_0E60,
            entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54],
            rip_relative: &[],
        },
        stream_threads: StreamThreads {
            // `push rsi`, `sub rsp, 20h`. (A read of `gs:[58h]` follows, which the loader has written over.)
            start: Function { rva: 0x221_5EA0, entry: &[0x56, 0x48, 0x83, 0xEC, 0x20], rip_relative: &[] },
            // Four pushes (r15, r14, r13, r12), rsi, rdi, rbx, `sub rsp, 60h`.
            streamer: Function { rva: 0x2A8_B060, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x60], rip_relative: &[] },
            // A jump to the function behind it.
            loader: Function { rva: 0x259_2C40, entry: &[0xE9, 0x0B, 0x00, 0x00, 0x00], rip_relative: &[1] },
            object: 0x7BC_5D90,
            first_queue: 176,
            states: 560,
            waits_not: [632, 752, 920],
        },
        store_ranges: 0xABC_D200,
        store_count: 0xABC_D208,
        texture_detail: 0x9C3_E120,
        // `push rsi`, `sub rsp, 40h`; the save of xmm6 follows.
        fit_reserve_of: Function { rva: 0x3E4_46E0, entry: &[0x56, 0x48, 0x83, 0xEC, 0x40], rip_relative: &[] },
        fit_reserve: 0x98C_C298,
        fit_flag: 0x98C_C2A6,
        lock: 0x71B_FAD8,
        lock_fn: 0x4B40,
        unlock_fn: 0x4D9_DAB0,
        used: 0x98D_26D8,
        budget: 0x9C3_E060,
        starved: 0x98D_26D0,
        peak: 0x75D_DB98,
        categories: 0x98D_26E0,
        // `sys_pause_update_q` at title+0x22264D0 (`or`/`and` of the byte at
        // +0x2226990/+0x22269A0); the kind 2 request at +0x23D5232.
        pause: 0x744_6278,
        blocking: 0xAB7_31E0,
        starved_break: StarvedBreak { rva: 0x227_9DAA, bytes: [0xCC, 0xEB, 0x94, 0xCC, 0xCC], exit: 0x227_9D41 },
        arenas: 0xAAD_45B8,
        heap_classes: [0x62F_C060, 0x618_7FE0],
        prereserved: 0x71B_F970,
        prereserved_size: 0x71B_F980,
        window_a: 0x9E1_DAC0,
        window_size: 0x9E1_DAC8,
        window_b: 0x9E1_DAD0,
    }),
    // `push r15`, `push r14`, `push rsi`, `push rdi`; `push rbx` and
    // `sub rsp, 40h` follow.
    render_phases_create: Some(Function { rva: 0x1D8_7EF0, entry: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57], rip_relative: &[] }),
    watchdog: Some(Watchdog { fed: 0x71B_6338, told: 0x71B_6348, for_render: 0x23C_F620 }),
    job_pools: Some(JobPools {
        pools: 0x71B_FD00,
        count: 4,
        // push r14, rsi, rdi, rbp, rbx; sub rsp, 20h; mov esi, [rcx+14h].
        wake: Function { rva: 0x4DA_4240, entry: &[0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x8B, 0x71, 0x14], rip_relative: &[] },
    }),
    job_join: Some(JobJoin { waits: [0x509_898D, 0x509_B6FB] }),
    tint_lookup: Some(TintLookup { step: 0x50E_B9D1, head: 0x50E_B80F, exit: 0x50E_B910, room: 0x55E_824D }),
    #[rustfmt::skip]
    record_sets: Some(RecordSets {
        grow: (0x4DA_2E30, &[
            0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x0F, 0xB7, 0x69, 0x26, 0x0F, 0xB7, 0x41, 0x28, 0x89, 0xEE,
            0x01, 0xD6, 0x39, 0xC6, 0x76, 0x07, 0x66, 0x83, 0x79, 0x24, 0x41, 0x73, 0x66, 0x39, 0xC6, 0x77, 0x0F, 0x66, 0x89, 0x71,
            0x26, 0x48, 0x83, 0xC4, 0x20, 0x5B, 0x5D, 0x5F, 0x5E, 0x41, 0x5E, 0xC3, 0x49, 0x89, 0xCE, 0x89, 0xC1, 0x89, 0xF2, 0xE8,
            0x30, 0x01, 0x00, 0x00, 0x89, 0xC7, 0x48, 0x89, 0xF9, 0xE8, 0x76, 0x4B, 0x39, 0xFB, 0x48, 0x89, 0xC3, 0x66, 0x85, 0xED,
            0x74, 0x1E, 0x41, 0x0F, 0xB7, 0x56, 0x28, 0x49, 0x03, 0x56, 0x08, 0x48, 0x89, 0xD9, 0x44, 0x0F, 0xB7, 0xC5, 0x48, 0x01,
            0xF9, 0x4C, 0x29, 0xC1, 0x4C, 0x29, 0xC2, 0xE8, 0xC0, 0xD6, 0x19, 0x01, 0x49, 0x8B, 0x4E, 0x08, 0xE8, 0x37, 0x5E, 0x27,
            0xFB, 0x4C, 0x89, 0xF1, 0x49, 0x89, 0x5E, 0x08, 0x66, 0x41, 0x89, 0x7E, 0x28, 0xEB, 0x9E, 0x48, 0x89, 0xCE, 0x89, 0xD7,
            0xE8, 0x3F, 0x37, 0x4F, 0x00, 0x0F, 0xB7, 0x6E, 0x26, 0x0F, 0xB7, 0x46, 0x28, 0x48, 0x89, 0xF1, 0x01, 0xEF, 0x89, 0xFE,
            0xE9, 0x7C, 0xFF, 0xFF, 0xFF,
        ]),
        compact: (0x529_6600, &[0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x18]),
        compact_call: 0x4DA2_EBC,
        size: (0x4DA_2FA0, &[0x56, 0x48, 0x83, 0xEC, 0x20, 0x89, 0xD6, 0xE8, 0x14, 0x00, 0x00, 0x00, 0x39, 0xF0, 0x0F, 0x47, 0xF0, 0x89, 0xF1, 0x48, 0x83, 0xC4, 0x20, 0x5E, 0xE9, 0x23, 0x00, 0x00, 0x00]),
        size_call: 0x4DA2_E6B,
        kill: (0x4E4_E790, &[
            0x56, 0x48, 0x83, 0xEC, 0x20, 0x0F, 0xB7, 0x41, 0x0C, 0xA9, 0x00, 0x10, 0x00, 0x00, 0x75, 0x1A, 0x25, 0xFF, 0xEF, 0x00,
            0x00, 0xC7, 0x41, 0x08, 0x00, 0x00, 0x00, 0x00, 0xC6, 0x41, 0x0F, 0x00, 0x66, 0x89, 0x41, 0x0C, 0x48, 0x83, 0xC4, 0x20,
            0x5E, 0xC3, 0x48, 0x89, 0xCE, 0xE8, 0xDE, 0x34, 0xF8, 0xFF, 0x0F, 0xB7, 0x46, 0x0C, 0x48, 0x89, 0xF1, 0xEB, 0xD5,
        ]),
    }),
    // take: mov rax, [mask]; tzcnt rcx, rax; mov edx, -2; rol edx, cl; movsxd rdx, edx; and rdx, rax;
    // lock cmpxchg [mask], rdx; jne; the address of place rcx. give: the place from the address,
    // shlx, lock or [mask], rax. (The events' `give` is the second half of title+0x5030CB0, which
    // jumps to it with the batch's event.)
    #[rustfmt::skip]
    wait_pools: Some(WaitPools {
        events: WaitPool {
            take: (0x55D_43A0, &[0x48, 0x8B, 0x05, 0x59, 0x1B, 0xA1, 0x04, 0xF3, 0x48, 0x0F, 0xBC, 0xC8, 0xBA, 0xFE, 0xFF, 0xFF, 0xFF, 0xD3, 0xC2, 0x48, 0x63, 0xD2, 0x48, 0x21, 0xC2, 0xF0, 0x48, 0x0F, 0xB1, 0x15, 0x3E, 0x1B, 0xA1, 0x04, 0x75, 0xE3, 0x48, 0x8D, 0x05, 0xF5, 0x17, 0xA1, 0x04, 0x48, 0x8D, 0x04, 0xC8, 0xC3]),
            give: (0x503_0CD0, &[0x48, 0x8D, 0x05, 0xE9, 0x4E, 0xFB, 0x04, 0x29, 0xC1, 0xB8, 0x01, 0x00, 0x00, 0x00, 0xC1, 0xE9, 0x03, 0xC4, 0xE2, 0xF1, 0xF7, 0xC0, 0xF0, 0x48, 0x09, 0x05, 0x12, 0x52, 0xFB, 0x04, 0xC3]),
            mask: 0x9FE_5F00, first: 0x9FE_5BC0, stride: 8, count: 40,
        },
        locks: WaitPool {
            take: (0xAD_5DB0, &[0x48, 0x8B, 0x05, 0x51, 0x01, 0x51, 0x09, 0xF3, 0x48, 0x0F, 0xBC, 0xC8, 0xBA, 0xFE, 0xFF, 0xFF, 0xFF, 0xD3, 0xC2, 0x48, 0x63, 0xD2, 0x48, 0x21, 0xC2, 0xF0, 0x48, 0x0F, 0xB1, 0x15, 0x36, 0x01, 0x51, 0x09, 0x75, 0xE3, 0xC1, 0xE1, 0x05, 0x48, 0x8D, 0x05, 0xE2, 0xFD, 0x50, 0x09, 0x48, 0x8D, 0x84, 0x01, 0x40, 0x01, 0x00, 0x00, 0xC3]),
            give: (0x44_8320, &[0x48, 0x8D, 0x05, 0x99, 0xD8, 0xB9, 0x09, 0x29, 0xC1, 0xB8, 0x01, 0x00, 0x00, 0x00, 0x81, 0xC1, 0xC0, 0xFE, 0xFF, 0xFF, 0xC1, 0xE9, 0x05, 0xC4, 0xE2, 0xF1, 0xF7, 0xC0, 0xF0, 0x48, 0x09, 0x05, 0xC4, 0xDB, 0xB9, 0x09, 0xC3]),
            mask: 0x9FE_5F08, first: 0x9FE_5D00, stride: 32, count: 16,
        },
    }),
    // take: push r15, r14, rsi, rdi. give: mov rax, [rcx]; dec dword [rcx+10h]. take_made: push r14, rsi, rdi,
    // rbx. give_made: mov rax, [rcx]; test rax, rax.
    title_lock: Some(TitleLock {
        take: (0x4B40, &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57]),
        give: (0x4D9_DAB0, &[0x48, 0x8B, 0x01, 0xFF, 0x49, 0x10]),
        take_made: (0x1_9BA0, &[0x41, 0x56, 0x56, 0x57, 0x53]),
        give_made: (0x4DE_B500, &[0x48, 0x8B, 0x01, 0x48, 0x85, 0xC0]),
    }),
    // `push rsi`, `sub rsp, 30h`; `mov rsi, rcx` and a call follow.
    ingame_tick: Some(Function { rva: 0x81_2620, entry: &[0x56, 0x48, 0x83, 0xEC, 0x30], rip_relative: &[] }),
    // `push rsi`, `sub rsp, 20h`; `cmp cs:g_taa, 1` follows.
    frame_number: Some((Function { rva: 0x4E5_8110, entry: &[0x56, 0x48, 0x83, 0xEC, 0x20], rip_relative: &[] }, 0xAB4_6648)),
    // `sub rsp, 58h`, `mov rax, cs:g_frame_index`.
    post_frame_token: Some(Function {
        rva: 0x248_44D0,
        entry: &[0x48, 0x83, 0xEC, 0x58, 0x48, 0x8B, 0x05, 0x2D, 0x9E, 0x86, 0x04],
        rip_relative: &[7],
    }),
    // `push rsi`, `sub rsp, 20h`; `mov eax, [rcx+48h]` follows. The one
    // branch back goes to offset 12.
    job_group_join: Some(Function { rva: 0x509_8940, entry: &[0x56, 0x48, 0x83, 0xEC, 0x20], rip_relative: &[] }),
    // `mov rcx, cs:g_render_done`; `mov edx, 1` and a jump follow.
    render_done_wait: Some(Function {
        rva: 0x23C_EEB0,
        entry: &[0x48, 0x8B, 0x0D, 0x41, 0x1E, 0xE4, 0x07],
        rip_relative: &[3],
    }),
    // `push r15`, `push r14`, `push r13`; its loop goes back past the prologue.
    job_run: Some(Function { rva: 0x6_3CD0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] }),
    // `mov [rcx+0A88h], rdx`; the return follows.
    job_told: Some(Function { rva: 0x55A_D980, entry: &[0x48, 0x89, 0x91, 0x88, 0x0A, 0x00, 0x00], rip_relative: &[] }),
    // `push r14`, `push rsi`, `push rdi`, `push rbx`.
    part_run: Some(Function { rva: 0x257_0310, entry: &[0x41, 0x56, 0x56, 0x57, 0x53], rip_relative: &[] }),
    render_phases: Some(RenderPhases {
        // Two loads from the record (`mov edx, [rcx+18h]`, `mov rax,
        // [rcx+8]`); a third and a jump follow.
        invoke: Function { rva: 0x43C_3890, entry: &[0x8B, 0x51, 0x18, 0x48, 0x8B, 0x41, 0x08], rip_relative: &[] },
        id: 0x1C,
        names: &[
            (1, "lighting"),
            (2, "radar"),
            (6, "video"),
            (7, "script"),
            (9, "trees"),
            (10, "scene"),
            (11, "scene, water"),
            (15, "scene, post effects"),
            (17, "water surface"),
            (18, "reflection map"),
            (19, "indirect lighting"),
            (21, "paraboloid shadows"),
            (22, "cascade shadows"),
            (23, "cascade shadows 0"),
            (24, "cascade shadows 1"),
            (25, "cascade shadows 2"),
            (26, "cascade shadows 3"),
            (29, "phone"),
            (30, "hud"),
            (31, "front end"),
            (32, "preamble"),
            (33, "terrain virtual texture"),
            (34, "height map"),
            (35, "g-buffer"),
            (38, "ped damage"),
            (40, "rain update"),
            (41, "rain collision map"),
            (43, "mirror reflection"),
            (44, "trail map"),
            (45, "meshlet flush"),
            (46, "ray-traced local shadows"),
            (47, "ray-traced directional shadows"),
            (48, "hair cascade shadows"),
            (59, "lens distortion"),
            (62, "begin of the frame's draws"),
            (64, "end of the frame's draws"),
            (65, "g-buffer, depth prepass"),
            (66, "g-buffer, first"),
            (69, "g-buffer, batch lod"),
            (70, "g-buffer, lod"),
            (73, "g-buffer, cutout"),
            (74, "g-buffer, decals"),
            (76, "g-buffer, trees"),
            (77, "g-buffer, grass"),
            (79, "g-buffer, hair"),
            (82, "g-buffer, last"),
        ],
    }),
    global_tables: Some(GlobalTables {
        // Each begins with four pushes (r15, r14, r13, r12).
        binds: [
            Function { rva: 0x4D_5880, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54], rip_relative: &[] },
            Function { rva: 0x10_2830, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54], rip_relative: &[] },
        ],
        written: 0x765_1190,
        blocks: 62,
    }),
    light_records: Some(LightRecords { ring: 0x8FD_C530, count: 0x876_9D2C }),
    descriptor_tables: Some(DescriptorTables {
        // Each begins with eight pushes and the frame's allocation; the
        // first four pushes (r15, r14, r13, r12) are displaced.
        fills: [
            Function { rva: 0x4D9_EFD0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54], rip_relative: &[] },
            Function { rva: 0x4EE_C8E0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54], rip_relative: &[] },
        ],
        objects: 0x765_0D90,
        count: 124,
        made: 0x765_118C,
        layout_at: 8,
        table_at: 0x10,
    }),
    wcheap: Some(WcHeapWrites {
        ring_lock: Function {
            rva: 0x512_1550,
            // Three pushes and the frame's allocation.
            entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20],
            rip_relative: &[],
        },
        unlock: Function {
            rva: 0x4E8_ABE0,
            // The lock kept in r8, the load of its unmap resource.
            entry: &[0x49, 0x89, 0xC8, 0x48, 0x8B, 0x49, 0x10],
            rip_relative: &[],
        },
        release: Function {
            rva: 0x4FA_FE10,
            // A push and the frame's allocation.
            entry: &[0x56, 0x48, 0x83, 0xEC, 0x20],
            rip_relative: &[],
        },
        ring_fill: Function {
            rva: 0x249_59D0,
            // Three pushes.
            entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54],
            rip_relative: &[],
        },
        taken_rings: [
            Function {
                rva: 0x5D1_58A0,
                // Three pushes and the frame's allocation.
                entry: &[0x56, 0x57, 0x53, 0x48, 0x81, 0xEC, 0x80, 0x00, 0x00, 0x00],
                rip_relative: &[],
            },
            Function {
                rva: 0x22_C990,
                // Four pushes (r15, r14, r13, r12).
                entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54],
                rip_relative: &[],
            },
            Function {
                rva: 0x15E_1170,
                // Three pushes and the frame's allocation.
                entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x60],
                rip_relative: &[],
            },
            // `gbuf_ring_1498FB580_create`: ring 1498FB580's three members
            // and nothing else; one caller. Its window opens in the game
            // tick and closes before the frame that names the member is
            // recorded.
            Function {
                rva: 0xCB_C970,
                // Three pushes and the frame's allocation.
                entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x50],
                rip_relative: &[],
            },
        ],
        object_rings: [
            // `gbuf_rec64_ring_create`: the rec64 ring's two members.
            Function {
                rva: 0xCB_BFE0,
                // Two pushes and the frame's allocation.
                entry: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x58],
                rip_relative: &[],
            },
        ],
        buffer_release: Function {
            rva: 0x4FA_FDB0,
            // A push and the frame's allocation.
            entry: &[0x56, 0x48, 0x83, 0xEC, 0x40],
            rip_relative: &[],
        },
        watched_rings: WatchedRings {
            // ymmword_147BE0328 (per-entity slots), g_gbuf_ring_14AB56208_q
            // (fire voxel records).
            rings: &[0x7BE_0328, 0xAB5_6208],
            thread_flags: 0x12D8,
            thread_mask: 6,
            // g_frame_game_tick_count, g_frame_tick_count_render_ptr.
            live_counter: 0xABC_E29C,
            snapshot_counter: 0xABC_E2A8,
        },
    }),
    viewports: Some(Viewports {
        // g_frame_viewports_q; g_frame_render_thread +0x58 and +0x5C, as
        // pass_postfx_chain_q picks between them.
        table: 0xA94_BBB0,
        record: 0x730,
        index: [0xA21_0D10, 0xA21_0D14],
        thread_flags: 0x12D8,
        thread_mask: 0x26,
        camera: 0xC0,
        perspective: 0x6D0,
    }),
    subrender: Some(&crate::subrender::SUBRENDER),
    cascades: Some(&crate::cascades::CASCADES),
    capacities: Some(Capacities {
        wc_heap: [(0x618_6268, 0x4FD0_0000), (0x618_62B8, 0x8970_0000)],
        spare_heap: [(0x618_6278, 0x0C20_0000), (0x618_62C8, 0x2330_0000)],
        wc_heap_allocator: 0x71C_2808,
        // Four pushes and the frame's allocation.
        wc_heap_alloc: Function {
            rva: 0x221_A620,
            entry: &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x28],
            rip_relative: &[],
        },
        // Three pushes and the frame's allocation.
        wc_heap_free: Function { rva: 0x53E_A000, entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20], rip_relative: &[] },
        wc_heap_alloc_high: Function {
            rva: 0x221_A6E0,
            entry: &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x28],
            rip_relative: &[],
        },
        // Three pushes and the frame's allocation; two and the same.
        wc_heap_size_of: Function { rva: 0x509_2470, entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20], rip_relative: &[] },
        wc_heap_longest: Function { rva: 0x4EE_2960, entry: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28], rip_relative: &[] },
        // Pushes alone: r15, r14, r13, r12, rsi, rdi, rbp, rbx, without r13 in the texture's, without
        // r13 and r12 in the buffer's.
        wc_heap_code: Function { rva: 0x248_E070, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
        wc_heap_texture: Function { rva: 0x193_DE10, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54], rip_relative: &[] },
        wc_heap_target: Function { rva: 0xF7_C7B0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
        // Three pushes and the frame's allocation.
        wc_heap_rays: Function { rva: 0x5B1_A6E0, entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30], rip_relative: &[] },
        wc_heap_buffer: Function { rva: 0x6_DC20, entry: &[0x41, 0x57, 0x41, 0x56, 0x56], rip_relative: &[] },
        alias_pages: [(0x1D4_88AC, 0xB8, 0x1290), (0x1D4_88B1, 0xBE, 0x2C60)],
        alias_page_table: 0x75E_AEE0,
        alias_page_table_uses: [
            (0x247_3FA1, [0x4C, 0x8D, 0x1D]),
            (0x247_4079, [0x4C, 0x8D, 0x1D]),
            (0x247_40EC, [0x4C, 0x8D, 0x1D]),
            (0x5EB_278D, [0x4C, 0x8D, 0x05]),
        ],
        // push rbp, r15, r14, r13, r12, rsi, rdi, rbx.
        alias_place: Function {
            rva: 0x247_3E20,
            entry: &[0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53],
            rip_relative: &[],
        },
    }),
    range_allocator: Some(RangeAllocator {
        // push rsi; push rdi; push rbp; push rbx; sub rsp, 28h.
        slot_ensure: Function { rva: 0xBC_0380, entry: &[0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x28], rip_relative: &[] },
        lock: 0x76B_8E70,
        lock_fn: 0x4B40,
        unlock_fn: 0x4D9_DAB0,
    }),
    constant_heap: Some(ConstantHeap {
        start: 0x760_E158,
        bytes: 0x760_E160,
        bitmap: 0x760_E170,
        bitmap_words: 0x760_E178,
        units: 0x760_E17C,
        // push r14, rsi, rdi, rbx; sub rsp, 28h.
        release: Function { rva: 0x1F7_7EC0, entry: &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x28], rip_relative: &[] },
        // lea rax, [rdx+r8-1].
        free: Function { rva: 0x4FB_0330, entry: &[0x4A, 0x8D, 0x44, 0x02, 0xFF], rip_relative: &[] },
        all_taken: 0xF_9FE9,
        all_taken_code: [0x41, 0xBE, 0xFF, 0xFF, 0xFF, 0xFF, 0xEB, 0x14],
        no_run: 0xF_A018,
        no_run_code: [0x41, 0xB8, 0xFF, 0xFF, 0xFF, 0xFF, 0x45, 0x89, 0xFE],
        end: 0xF_A09A,
        end_code: [
            0x48, 0x89, 0x01, 0x48, 0xC7, 0x41, 0x08, 0x00, 0x00, 0x00, 0x00, 0x5B, 0x5D, 0x5F, 0x5E, 0x41, 0x5C, 0x41, 0x5E,
            0x41, 0x5F, 0xC3,
        ],
    }),
    upscaler_mode: Some(UpscalerMode {
        pick: Function {
            rva: 0x7E_93F0,
            // The frame's allocation and the compare of the caps' guard
            // byte, RIP-relative (an 8-bit immediate after it).
            entry: &[0x48, 0x83, 0xEC, 0x28, 0x80, 0x3D, 0x6D, 0xF0, 0x3A, 0x07, 0x00],
            rip_relative: &[6],
        },
        caps: 0x7B9_846C,
        render_size: Function {
            rva: 0x28E_F680,
            // push r14, rsi, rdi, rbx.
            entry: &[0x41, 0x56, 0x56, 0x57, 0x53],
            rip_relative: &[],
        },
        reset_sizes: Function {
            rva: 0x261_92A0,
            // push rsi; sub rsp, 0x210.
            entry: &[0x56, 0x48, 0x81, 0xEC, 0x10, 0x02, 0x00, 0x00],
            rip_relative: &[],
        },
        reset_request: 0x75D_E420,
        // The whole of it but the return: mov byte [rip+...], 1.
        reset_ask: Function { rva: 0x247_3670, entry: &[0xC6, 0x05, 0xA9, 0xAD, 0x16, 0x05, 0x01], rip_relative: &[2] },
        own_mask: OwnUpscalerMask {
            site: CallSite { rva: 0x28F_3B30, bytes: [0xE8, 0x2B, 0xD8, 0xFF, 0xFF] },
            plain: 0x28F_1360,
            spread: Function {
                rva: 0x28F_0D50,
                // The whole of it: push rsi; sub rsp, 20h; mov rsi, rcx; call; mov rcx, rsi;
                // add rsp, 20h; pop rsi; jmp title+0x28F_1360.
                entry: &[
                    0x56, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x89, 0xCE, 0xE8, 0x13, 0x00, 0x00, 0x00, 0x48, 0x89, 0xF1, 0x48, 0x83,
                    0xC4, 0x20, 0x5E, 0xE9, 0xF6, 0x05, 0x00, 0x00,
                ],
                rip_relative: &[],
            },
            render: 0x99F_ECF8,
            output: 0x8FD_C558,
            masked: 96,
        },
        own_scale: OwnUpscalerScale {
            // push rsi; sub rsp, 20h; mov rsi, rcx; mov dword [rcx+90h], 2/3.
            set: Function {
                rva: 0x28F_1E70,
                entry: &[
                    0x56, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x89, 0xCE, 0xC7, 0x81, 0x90, 0x00, 0x00, 0x00, 0xAB, 0xAA, 0x2A, 0x3F,
                ],
                rip_relative: &[],
            },
            render_part: 0x90,
            made_part: 0x94,
            output: [0x8FD_C560, 0x91A_C9FC],
        },
    }),
    // sub rsp, 28h; mov dl, 1.
    bvh_alloc: Some(Function { rva: 0x56A_BF90, entry: &[0x48, 0x83, 0xEC, 0x28, 0xB2, 0x01], rip_relative: &[] }),
    // A push and the frame's allocation.
    bvh_free: Some(Function { rva: 0xBF_AFB0, entry: &[0x56, 0x48, 0x83, 0xEC, 0x20], rip_relative: &[] }),
    bvh_arena: Some(0x842_0808),
    bvh_alloc_fail: Some(0x840_DB20),
    // Three pushes.
    rt_scene_pass: Some(RtScenePass {
        fill: Function { rva: 0x326_0DB0, entry: &[0x55, 0x41, 0x57, 0x41, 0x56], rip_relative: &[] },
        lists: [0x840_6348, 0x840_6358],
        calls: [0x16F_20DA, 0x16F_221B],
        scene: RtScene {
            tables: [0x840_D870, 0x840_D850],
            set: 0x840_D8A8,
            // Three pushes each.
            find: [
                Function { rva: 0x4EE_2B60, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
                Function { rva: 0x55B_B360, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
            ],
            camera: [0x840_D8C0, 0x840_D8D0],
            materials: [0x840_63D8, 0x840_D918],
            objects: [0x840_6440, 0x840_6478],
            paint: RtPaint {
                constants: 0x75D_F140,
                pictures: 0xA94_3AA8,
                kinds: 0x842_0A40,
                names: 0x842_0AA0,
                from: 0xAB8_3EC0,
                clock: 0xAB5_CDC0,
            },
            bones: 0x77A_E218,
            own: 0x840_DB40,
        },
    }),
    task_bits: Some(TaskBits {
        // movsx rax, dx; mov rdx, -220h.
        ends: Function { rva: 0x4E5_3AD0, entry: &[0x48, 0x0F, 0xBF, 0xC2, 0x48, 0xC7, 0xC2, 0xE0, 0xFD, 0xFF, 0xFF], rip_relative: &[] },
        starts: 0x4E5_4033,
        // xor r11d, r11d; a no-op; vmovaps xmm0, [r10+r11].
        #[rustfmt::skip]
        starts_code: &[0x45, 0x31, 0xDB, 0x66, 0x2E, 0x0F, 0x1F, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC4, 0x81, 0x78, 0x28, 0x04, 0x1A],
        starts_after: 0x4E5_4135,
        // add r11, 10h; cmp r11, 220h; jne; mov r10d, eax.
        #[rustfmt::skip]
        starts_end: &[0x49, 0x83, 0xC3, 0x10, 0x49, 0x81, 0xFB, 0x20, 0x02, 0x00, 0x00, 0x0F, 0x85, 0x0B, 0xFF, 0xFF, 0xFF, 0x41, 0x89, 0xC2],
    }),
    // The buffer (0x140CBC810 makes it) and what its close (0x142BD2570) and its writers (0x144F9A2E0) read.
    entity_buffer: Some(EntityBuffer {
        lock: 0x7BE_0330,
        ranges: 0x7BE_02C8,
        count: 1280,
        stride: 20,
        end_at: 12,
        unit: 16,
        bytes: 163_840 * 16,
    }),
    hit_loops: Some(HitLoops {
        probes: CallSite { rva: 0x356_C28E, bytes: [0xE8, 0xFD, 0x2B, 0x05, 0x02] },
        bins: Function { rva: 0x55B_EE90, entry: &[0x8B, 0x05, 0xBE, 0x1B, 0xE6, 0x02, 0xFF, 0xC0, 0xC3], rip_relative: &[] },
        probes_way: &[0x83, 0xF8, 0x01, 0x0F, 0x85, 0x65, 0x01, 0x00, 0x00],
        reflections: 0x359_4F0C,
        asks: [0x83, 0x3D, 0x41, 0xBB, 0xE8, 0x04, 0x00],
        reflections_way: &[0x0F, 0x84, 0x5C, 0x02, 0x00, 0x00],
        count: 0x842_0A54,
        cache: [
            CallSite { rva: 0x357_5F2E, bytes: [0xE8, 0x7D, 0x48, 0xEF, 0x01] },
            CallSite { rva: 0x357_BF02, bytes: [0xE8, 0xA9, 0xE8, 0xEE, 0x01] },
            CallSite { rva: 0x358_2D4C, bytes: [0xE8, 0x5F, 0x7A, 0xEE, 0x01] },
        ],
        kinds: Function { rva: 0x546_A7B0, entry: &[0x8B, 0x05, 0x9E, 0x62, 0xFB, 0x02, 0xC3], rip_relative: &[] },
        cache_way: [0x85, 0xC0, 0x0F, 0x84],
    }),
    hair_box: Some(HairBox {
        block: 0x3B_10A5,
        #[rustfmt::skip]
        code: [
            0x80, 0x3D, 0x34, 0x9A, 0x9C, 0x08, 0x00, // cmp byte [the first], 0
            0x74, 0x1A,                               // je: bit 28 is 0
            0x8A, 0x0D, 0x75, 0x8B, 0x9A, 0x08,       // mov cl, [the second]
            0x0A, 0x0D, 0x6E, 0x8B, 0x9A, 0x08,       // or cl, [the third]
            0x8B, 0x45, 0xF0,                         // mov eax, [rbp-10h]
            0x0F, 0xB6, 0xC9,                         // movzx ecx, cl
            0x83, 0xE1, 0x01,                         // and ecx, 1
            0xC1, 0xE1, 0x1C,                         // shl ecx, 28
            0xEB, 0x05,                               // jmp behind the other way
        ],
        map: 0x84D_CC00,
    }),
    bodies: Some(Bodies {
        pools: [0xABB_E8C8, 0xABB_6918],
        kinds: [2, 3],
        frame: 0x77A_E494,
        kind: 0x30,
        model: 0x20,
        drawn_by: 0x28,
        matrix: 0x40,
        drawn_in: 0x10,
        index: 0xC0,
        location: 0xA0,
        box_of_model: 0x30,
        states: 0x28,
        live: 0x30,
    }),
    rt_books: Some(RtBooks {
        asks: CallSite { rva: 0x16E_FAA6, bytes: [0xE8, 0xE5, 0x8A, 0x8E, 0x03] },
        batched: CallSite { rva: 0x16F_014C, bytes: [0xE8, 0x0F, 0x5F, 0xB7, 0x01] },
        light_meshes: CallSite { rva: 0x325_EE90, bytes: [0xE8, 0x3B, 0x84, 0xC5, 0xFE] },
        calls: [0x4FD_8590, 0x326_6060, 0x1EB_72D0],
        objects: [0x9C, 0xAC],
        listed: 0x134,
        tree_pictures: 0x409,
        materials: 0x840_63D8,
        materials_used: 0x840_D918,
        materials_room: Function { rva: 0x4EE_01B0, entry: &[0x48, 0x83, 0xEC, 0x28, 0xE8, 0x87, 0x4F, 0x19, 0xFB, 0x84, 0xC0], rip_relative: &[] },
        material: (116, 0xFFC0_0000),
        near: RtNear {
            walk: CallSite { rva: 0x16E_FAB6, bytes: [0xE8, 0x15, 0x25, 0xB7, 0x01] },
            call: 0x326_1FD0,
            // mov eax, [the number]; ret.
            frame: Function { rva: 0x4EE_1290, entry: &[0x8B, 0x05, 0xFE, 0xD1, 0x8C, 0x02, 0xC3], rip_relative: &[] },
            entries: [0xA0, 0xB0],
            camera: 0x840_D8D0,
            measures: CallSite8 { rva: 0x326_2842, bytes: [0xC5, 0xF8, 0x28, 0x05, 0x86, 0xB0, 0x1A, 0x05] },
            object: RtObject { frame: 0x10, index: 0xC0, kind: 0x138, hidden: 0x12002, shown: 0xB16, radius: 0xF0, location: 0xA0, middle: 0xC0 },
        },
        hold: RtHold {
            frees: CallSite { rva: 0x16F_2231, bytes: [0xE8, 0x8A, 0x11, 0xDA, 0x03] },
            call: 0x549_33C0,
            tables: [0x840_D870, 0x840_D850],
            half: 0x840_D8A8,
            inputs: 0x840_A4C0,
        },
    }),
    // mov rax, rcx; sub rax, [the pool's base], RIP-relative.
    view_pool_free: Some(Function {
        rva: 0x4FB_0580,
        entry: &[0x48, 0x89, 0xC8, 0x48, 0x2B, 0x05, 0x5E, 0x6F, 0x63, 0x02],
        rip_relative: &[6],
    }),
    // test r8d, r8d; jz short (compared only: the function is replaced, not
    // run).
    stream_band: Some(Function { rva: 0x4F5_0520, entry: &[0x45, 0x85, 0xC0, 0x74, 0x2C], rip_relative: &[] }),
    settings: Some(SettingsManager {
        apply: Function {
            rva: 0x1D7_0C40,
            // push r15, r14, r13, r12, rsi, rdi, rbp, rbx.
            entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53],
            rip_relative: &[],
        },
        // push rsi; sub rsp, 20h.
        update: Function { rva: 0xCA_B420, entry: &[0x56, 0x48, 0x83, 0xEC, 0x20], rip_relative: &[] },
        // mov edx, [rcx+840h]; mov al, 1.
        needs_update: Function { rva: 0x4F_6C90, entry: &[0x8B, 0x91, 0x40, 0x08, 0x00, 0x00, 0xB0, 0x01], rip_relative: &[] },
        current_at: 0x848,
        pending_flag_at: 0x2488,
        restart_flag_at: 0x248B,
        set_slot: 0x40,
    }),
    // The world LOD scale (a f32, reset to 1.0 at +0x1df504d and zeroed at
    // +0x5c7c855) and the metres global it is made into. The latter is
    // never clobbered: the hold does not write it.
    lod_scale: Some(LodScale { scale: 0x0A15_E200, metres: 0x06B5_20B0 }),
    copy_back: Some(CopyBack {
        // push rsi, rdi, rbx; sub rsp, 20h.
        view_init: Function { rva: 0x1FE_2E30, entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20], rip_relative: &[] },
        // push r15, r14, rsi, rdi, rbp, rbx.
        views_setup: Function { rva: 0x4F4_1850, entry: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53], rip_relative: &[] },
        // push rsi, rdi; sub rsp, 38h.
        target_create: Function { rva: 0x291_3410, entry: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x38], rip_relative: &[] },
        // sub rsp, 28h; movsxd rax, [rip+disp] (never run again: its
        // displacement needs no fixing).
        targets_a_clear: Function {
            rva: 0x5EB_EA10,
            entry: &[0x48, 0x83, 0xEC, 0x28, 0x48, 0x63, 0x05, 0xBD, 0x57, 0x7F, 0x01],
            rip_relative: &[],
        },
        // push rsi, rdi, rbx; sub rsp, 30h.
        copy_from_texture: Function { rva: 0x97_9650, entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30], rip_relative: &[] },
        // push rsi; sub rsp, 20h.
        free_copy_dest: Function { rva: 0x1F7_9130, entry: &[0x56, 0x48, 0x83, 0xEC, 0x20], rip_relative: &[] },
        // push rsi, rdi, rbx; sub rsp, 30h.
        query_item_create: Function { rva: 0x292_60E0, entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30], rip_relative: &[] },
        query_read: CallSite { rva: 0x149_1356, bytes: [0xE8, 0xE5, 0x15, 0xB4, 0x03] },
        photo_layouts: [
            CallSite { rva: 0x249_ABBA, bytes: [0xE8, 0x61, 0xF6, 0xAD, 0xFF] },
            CallSite { rva: 0x249_C28C, bytes: [0xE8, 0x8F, 0xDF, 0xAD, 0xFF] },
            CallSite { rva: 0x249_C75B, bytes: [0xE8, 0xC0, 0xDA, 0xAD, 0xFF] },
        ],
        calls: CopyBackCalls {
            bits_per_element: 0x4D9_F3C0,
            thread_id: 0x63F0,
            uav_target_create: 0x291_34E0,
            uav_target_create_square: 0x291_34B0,
            query_item_buffer: 0x1FB_66C0,
            fill_watersystemheightmap: 0xB_4760,
            fill_heightmap_bc7: 0xB_46E0,
            fill_rgba8_256x128: 0xB_4670,
            gpu_address: 0x4EC_C8F0,
            cmdlist_begin: 0x18_8430,
            free: 0x4D9_C130,
            linear_layout_init: 0x1F7_A220,
        },
        globals: CopyBackGlobals {
            region_map_layout: 0x7EC_8940,
            views: [0x7ED_03D0, 0x7EC_8950, 0x7ED_0410],
            query_sampler: 0x7EC_8678,
            query_scale: 0xA91_D740,
            context_list: 0x1_27C8,
            context_begin: 0x1_2780,
            tls_thread_id: 0x1438,
            tls_thread_id_set: 0x1440,
        },
        // push r15, r14, r13, r12.
        region_sample: Function { rva: 0x51D_CFF0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54], rip_relative: &[] },
        // push r14, rsi, rdi, rbp, rbx.
        set_b_sample: Function { rva: 0x4_7640, entry: &[0x41, 0x56, 0x56, 0x57, 0x55, 0x53], rip_relative: &[] },
        set_b: WaterSetB {
            slot: 0x7B9_9A38,
            kinds: [(0x7B9_96B0, 0x40, 1), (0x7B9_9770, 0x78, 2), (0x7B9_98D8, 0x40, 1)],
            record: 0x38,
            pointers: [0x10, 0x28],
            written: 0x30,
        },
        // push r15, r14, r13.
        set_a_sample: Function { rva: 0x124_E100, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
        set_a_pointers: &[0x20, 0x38, 0x60, 0x78, 0xA0, 0xB8],
    }),
    mip_counts: Some(MipCounts {
        // push r15, r14, r13.
        add_entry: Function { rva: 0xF_CFB0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
        // push rsi; push rdi; and ecx, 0FFFh.
        eligible: Function { rva: 0xF_CF00, entry: &[0x56, 0x57, 0x81, 0xE1, 0xFF, 0x0F, 0x00, 0x00], rip_relative: &[] },
        // push r15, r14, r13.
        lower_caps: Function { rva: 0x3E4_5000, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
        // push r15, r14, r13.
        expire: Function { rva: 0x4E4_63F0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
        // push rsi; sub rsp, 20h.
        release: Function { rva: 0x4E3_AF50, entry: &[0x56, 0x48, 0x83, 0xEC, 0x20], rip_relative: &[] },
        // push r14, rsi, rdi, rbp.
        record_init: Function { rva: 0x51A_C1F0, entry: &[0x41, 0x56, 0x56, 0x57, 0x55], rip_relative: &[] },
        // push r15, r14, rsi, rdi.
        set_band: Function { rva: 0x4DA_C230, entry: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57], rip_relative: &[] },
        slots: 0x9C3_E108,
        classes: 0x9C3_E1D0,
        limits: 0x9C3_E1C0,
        starved: 0x98D_26D0,
        pressure: 0x98C_C2A6,
        reserve: 0x98C_C298,
        used: 0x98D_26D8,
        budget: 0x9C3_E060,
        step: 0xAB5_D020,
        view: 0x712_8818,
        scales: 0x712_8834,
        mip_bias: 0x75B_3120,
        motion: 0x98D_7800,
    }),
    video_planes: Some(VideoPlanes {
        // push rsi, rdi, rbx; sub rsp, 20h.
        writeback: Function { rva: 0x532_F140, entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20], rip_relative: &[] },
        no_textures_at: 408,
        state_at: 452,
        playing: 9,
        set_at: 108,
        sets_at: 112,
        set_stride: 80,
        plane_stride: 16,
        sets: 3,
        planes: 5,
    }),
    stream_writes: Some(StreamWrites {
        // push rsi, rdi; sub rsp, 28h.
        batch_transform: Function { rva: 0x4FB_BEC0, entry: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28], rip_relative: &[] },
        // mov rax, [rcx+80h].
        batch_height: Function { rva: 0xA1_24E0, entry: &[0x48, 0x8B, 0x81, 0x80, 0, 0, 0], rip_relative: &[] },
        // test byte [rdx+94h], 1.
        batch_distance: Function { rva: 0x55C_76F0, entry: &[0xF6, 0x82, 0x94, 0, 0, 0, 1], rip_relative: &[] },
        // push r15, r14, r13.
        unpack_parts: Function { rva: 0x133_0CD0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
        // push rsi, rdi, rbx; sub rsp, 20h.
        unpack_one: Function { rva: 0x133_1380, entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20], rip_relative: &[] },
    }),
    heap_events: Some(HeapEvents {
        // lea rax, [rdx+rcx-1].
        writeback: Function { rva: 0x4E4_B670, entry: &[0x48, 0x8D, 0x44, 0x0A, 0xFF], rip_relative: &[] },
        // movzx eax, byte [rip+...] (a buffer index), RIP-relative.
        flip: Function { rva: 0x267_84B0, entry: &[0x0F, 0xB6, 0x05, 0x4D, 0x5E, 0x13, 0x05], rip_relative: &[3] },
        // push r15, r14, r13.
        enqueue_lists: Function { rva: 0x2A_42D0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
        // push r15, r14, r13.
        enqueue_batch: Function { rva: 0x60_7530, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
        // push r15, r14, r13.
        discard_batch: Function { rva: 0x1F_6130, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
        // push r15, r14, rsi.
        kick: Function { rva: 0x5_7300, entry: &[0x41, 0x57, 0x41, 0x56, 0x56], rip_relative: &[] },
        // push r15, r14, rsi.
        kick_async: Function { rva: 0x9_4460, entry: &[0x41, 0x57, 0x41, 0x56, 0x56], rip_relative: &[] },
        // push rsi, rbx; sub rsp, 28h.
        end_phase_submit: Function { rva: 0x6_0780, entry: &[0x56, 0x53, 0x48, 0x83, 0xEC, 0x28], rip_relative: &[] },
        // push r15, r14, r13.
        material_create: Function { rva: 0x4F9_66A0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
        // push r15, r14, r13.
        material_set_param: Function { rva: 0x4F9_6890, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
        // push r15, r14, r12.
        material_copy_param: Function { rva: 0x128_08C0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54], rip_relative: &[] },
        // push r15, r14, r12.
        material_set_texture: Function { rva: 0x4F6_69B0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54], rip_relative: &[] },
        // push rbp, r15, r14.
        material_rebuild_textures: Function { rva: 0x249_A790, entry: &[0x55, 0x41, 0x57, 0x41, 0x56], rip_relative: &[] },
        // push r15, r14, r13.
        material_bind: Function { rva: 0x4DA_8BD0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
        // push r15, r14, r13.
        hit_record: Function { rva: 0x4EE_0570, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
        hit_table_at: 64,
        // push r14, rsi, rdi, rbx.
        record_rebuild: Function { rva: 0x4F3_F640, entry: &[0x41, 0x56, 0x56, 0x57, 0x53], rip_relative: &[] },
        // push r15, r14, r13.
        drawpacket_build: Function { rva: 0x35A_3B80, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
        // push rsi, rdi, rbx; sub rsp, 20h.
        record_jobs: [
            Function { rva: 0x25D_7F80, entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20], rip_relative: &[] },
            Function { rva: 0x25D_7FC0, entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20], rip_relative: &[] },
        ],
        // push r15, r14, r13.
        view_finish: Function { rva: 0x3_1890, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
        view_items: ViewItems {
            view_at: 0x184,
            lists: 0x856_3F08,
            list_stride: 16,
            count_at: 4,
            entries_at: 8,
            entry: 24,
            entry_entity_at: 8,
            skip_at: 0x33C,
            skip_bit: 4,
            item_count_at: 0x2B0,
            items_at: 0x160,
            items_most: 23,
            item_key_at: 0xA0,
            view_shift: 25,
            sub_shift: 23,
            sub_mask: 3,
            lod_lists_at: 0x28,
            lods: 4,
            list_entry: 4,
            record_count_at: 32,
            map: 0x876_FC48,
            map_group: 0x90,
            entry_object_at: 0,
            pool_at: 0x30,
            pools: 0xABB_E7C0,
            pool_stride_at: 8,
            pool_generations_at: 0x28,
        },
        frame_heaps: FrameHeapGlobals {
            base: 0x77A_E310,
            state: 0x77A_E340,
            buffers: 0x77A_E1D0,
            buffer_stride: 0x18,
            buffer_slots: 3,
            sizes: 0x77A_E260,
            counts: 0x77A_E280,
            written_back: [1, 2, 3],
            cards: [4],
            gpupool: 0x77A_E390,
            gpupool_size: 0x77A_E398,
        },
        transient: TransientPages {
            pool_base: 0x75D_F1B8,
            pool_size: 0x75D_F1D0,
            page_count: 0x75D_F1C8,
            page_size: 0x75D_F1CC,
            batch_entries_at: 0x58,
            entry_next_at: 0x70,
            entry_freed_at: 0x68,
            page_next_at: 0x38,
            page_memory_at: 0x10,
            entry_taken_at: 0x60,
            page_next_taken_at: 0x30,
            page_at: 0x88,
            cursor_at: 0x90,
            left_at: 0x98,
            trim: 0x80,
            context_cmdbuf_at: 0x1_2780,
            submit_flag_at: 0xC,
            submit_flag: 1,
        },
        page_ends: PageEnds {
            // push r15, r14, rsi (both).
            takes: [
                (Function { rva: 0x49B0, entry: &[0x41, 0x57, 0x41, 0x56, 0x56], rip_relative: &[] }, 0x1_2780),
                (Function { rva: 0x3_1B90, entry: &[0x41, 0x57, 0x41, 0x56, 0x56], rip_relative: &[] }, 0x1_2300),
            ],
            // push rsi, rdi, rbx; sub rsp, 20h (both).
            list_close: Function { rva: 0x7270, entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20], rip_relative: &[] },
            context_close: Function { rva: 0x4DA_9E70, entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20], rip_relative: &[] },
            records: 0x75D_F1C0,
            record: 88,
            refs_at: 0x20,
        },
        materials: MaterialInstances {
            handles_at: 0x30,
            handle: 16,
            stamp_at: 8,
            block_count_at: 0,
            block_sizes_at: 24,
            params_at: 80,
            param_stride: 16,
            param_block_at: 8,
            param_kind_at: 12,
            param_constant: 3,
            table_slots_at: 3325,
            table_slot: 4,
            view_index_base: 0xA94_3AA8,
            bind_root_at: 0,
            bind_view_at: 1,
            bind_textures_at: 2,
            no_root_constant: 0xFF,
        },
        record_pool: RecordPool {
            rebuild_at: 16,
            index_mask: 0x3F_FFFF,
            pool: 0x8F2_37C8,
            records_at: 16,
            stride_at: 32,
            record: 48,
            taken_at: 0,
            count_at: 0x24,
            room: RecordRoom {
                laid_out: CallSite { rva: 0xCB_A720, bytes: [0xE8, 0x4B, 0xDA, 0x00, 0x00] },
                records: 0x77A_E2F8,
                bytes: 0x77A_E300,
                arena: 0x77A_EB08,
                arena_bytes: 0x77A_EB18,
                stock: 20_000,
                most: 40_000,
            },
        },
        memory_pools: MemoryPools {
            count: 0x8F2_3604,
            table: 0x8F2_3608,
            most: 24,
            map_at: 0,
            records_at: 16,
            stride_at: 32,
            count_at: 36,
        },
        record_frees: RecordFrees {
            // mov eax, 1.
            record: Function { rva: 0xB_4480, entry: &[0xB8, 0x01, 0x00, 0x00, 0x00], rip_relative: &[] },
            part: Function { rva: 0xB_44B0, entry: &[0xB8, 0x01, 0x00, 0x00, 0x00], rip_relative: &[] },
            // push r15, r14, r12.
            swap: Function { rva: 0x524_4D50, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54], rip_relative: &[] },
            part_pools: 0x8F2_3608,
            head_at: 24,
            taken_shift: 17,
            parts_count_at: 4,
            parts_at: 8,
            part_pool_at: 16,
            part_index_at: 20,
            part_flags_at: 24,
            part_changed: 2,
        },
        draw_record_at: 0x60,
        draw_record: 92,
    }),
    session_end: Some(SessionEnd {
        collect: CallSite { rva: 0x29D_FB69, bytes: [0xE8, 0xB2, 0x70, 0x66, 0x01] },
        collector: 0x404_6C20,
        // cmp dword [rsi+2Ch], 0; je +0Bh; shl r8, 2; xor edx, edx; call memset; int3; mov edi, [rsi].
        stop_at: 0x3DD_E89C,
        stop: &[
            0x83, 0x7E, 0x2C, 0x00, 0x74, 0x0B, 0x49, 0xC1, 0xE0, 0x02, 0x31, 0xD2, 0xE8, 0xD3, 0x1C, 0x16, 0x02, 0xCC, 0x8B, 0x3E,
        ],
        int3: 17,
        count: 0x98C_16EC,
        pools: 0x98C_16F0,
        pool: 48,
        marks: 32,
        words: 40,
    }),
    title_ends: Some(TitleEnds {
        openings: Openings {
            index: Site { rva: 0x4D_B4E2, bytes: &[0x41, 0x0F, 0xB6, 0xC6] },
            next: Site { rva: 0x4D_BD4E, bytes: &[0x41, 0xFE, 0xC6, 0x41, 0x0F, 0xB6, 0xC6] },
            read: Site { rva: 0x4D_B3BC, bytes: &[0x44, 0x8B, 0x25, 0xF5, 0x74, 0x05, 0x07] },
            count: 0x753_28B8,
        },
        drawn: DrawnLists {
            entries: [
                // push rsi, rdi, rbx; mov eax, 20h.
                Site { rva: 0x25E_6310, bytes: &[0x56, 0x57, 0x53, 0xB8, 0x20, 0x00, 0x00, 0x00] },
                // push rsi, rdi, rbx; sub rsp, 20h; mov esi, [rdx+4].
                Site { rva: 0x4F2_AAD0, bytes: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x8B, 0x72, 0x04] },
            ],
            one: Site { rva: 0x25E_6326, bytes: &[0xF0, 0x48, 0x0F, 0xC1, 0x05, 0x41, 0x8E, 0xF9, 0x06] },
            batch: Site { rva: 0x4F2_AAF7, bytes: &[0xF0, 0x48, 0x0F, 0xC1, 0x30] },
            note: Site { rva: 0x4F2_AB0C, bytes: &[0x8B, 0x4F, 0x04] },
            first: 0x940_BFF0,
            end: 0x957_F170,
        },
        entry: PoolEntry {
            mark: Site { rva: 0xE5_0F92, bytes: &[0x8B, 0x41, 0x30, 0x4C, 0x8B, 0x41, 0x28, 0x43, 0x09, 0x04, 0x88] },
            last: Site { rva: 0xE5_1040, bytes: &[0xE8, 0xBB, 0x2E, 0x05, 0x04] },
            around: [
                // lock cmpxchg [rcx+20h], r11; jne back; lock inc dword [rcx+10h].
                Site { rva: 0xE5_0F86, bytes: &[0xF0, 0x4C, 0x0F, 0xB1, 0x59, 0x20, 0x75, 0xD0, 0xF0, 0xFF, 0x41, 0x10] },
                // mov edx, eax.
                Site { rva: 0xE5_1011, bytes: &[0x89, 0xC2] },
                // mov rax, rdi; add rsp, 28h; pop rdi, rsi; ret.
                Site { rva: 0xE5_1045, bytes: &[0x48, 0x89, 0xF8, 0x48, 0x83, 0xC4, 0x28, 0x5F, 0x5E, 0xC3] },
                // mov [rcx], rdx; ret.
                Site { rva: 0x4EA_3F00, bytes: &[0x48, 0x89, 0x11, 0xC3] },
            ],
            pool: 0xA04_EC10,
            marks_at: 0x28,
            mask_at: 0x30,
        },
        save_wait: SaveWait {
            frames: [0x262_7D9D, 0x289_9578, 0x289_B612, 0x289_CB3E],
            ready: Site { rva: 0x259_67DE, bytes: &[0xE8, 0xFD, 0xDF, 0xF9, 0x02] },
            asks: 0x553_47E0,
            frame: 0xABB_EF44,
        },
        entry_type: EntryType {
            asks_type: Site { rva: 0x56_EDA6, bytes: &[0xE8, 0x75, 0xE4, 0x35, 0x02] },
            asks_size: Site { rva: 0x28C_DEB8, bytes: &[0xE8, 0x63, 0xF3, 0xFF, 0xFF] },
            lookup: 0x28C_D220,
            own: Site { rva: 0x1DE_EAEA, bytes: &[0xE8, 0x31, 0xF7, 0x79, 0x00] },
            register: 0x258_E220,
            around: [
                // mov al, [rax+0Eh]; movzx eax, al.
                Site { rva: 0x56_EDAB, bytes: &[0x8A, 0x40, 0x0E, 0x0F, 0xB6, 0xC0] },
                // cmp byte [rax+0Fh], 0; jne +9; xor eax, eax.
                Site { rva: 0x28C_DEBD, bytes: &[0x80, 0x78, 0x0F, 0x00, 0x75, 0x09, 0x31, 0xC0] },
                // cmp ecx, 0FFh; je to xor eax, eax; ret.
                Site { rva: 0x55A_EC90, bytes: &[0x81, 0xF9, 0xFF, 0x00, 0x00, 0x00, 0x74, 0x0F] },
            ],
        },
    }),
    rain_height_range: Some(RainHeightRange {
        // push rsi, rdi; sub rsp, 38h.
        prepare: Function { rva: 0x200_E050, entry: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x38], rip_relative: &[] },
        reads: [
            CallSite { rva: 0x359_DEFD, bytes: [0xE8, 0x2E, 0xB5, 0xC0, 0xFD] },
            CallSite { rva: 0x359_DF10, bytes: [0xE8, 0x1B, 0xB5, 0xC0, 0xFD] },
        ],
        range_at: 0xF50,
    }),
    speech: Some(Speech {
        // push r15, r14, r13 / push r15, r14, r12 / push r14, rsi, rdi, rbp, rbx.
        line_play: Function { rva: 0x1AA_9BB0, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55], rip_relative: &[] },
        prepare_sound: Function { rva: 0x2A9_B810, entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54], rip_relative: &[] },
        prepare_with_dsp: Function { rva: 0x2A9_C100, entry: &[0x41, 0x56, 0x56, 0x57, 0x55, 0x53], rip_relative: &[] },
    }),
    audio_mix_unlock: Some(AudioMixUnlock {
        // je title+0x526_7CFB (the epilogue and ret that skip the unlock).
        rva: 0x526_7747,
        bytes: [0x0F, 0x84, 0xAE, 0x05, 0x00, 0x00],
        // mov rcx, rdi; add rsp, 468h; pop rbx, rbp, rdi, rsi, r12, r13,
        // r14, r15; vzeroupper; jmp title+0x4D9_DAB0 (the unlock).
        tail: 0x526_7C7F,
        tail_bytes: [
            0x48, 0x89, 0xF9, 0x48, 0x81, 0xC4, 0x68, 0x04, 0x00, 0x00, 0x5B, 0x5D, 0x5F, 0x5E, 0x41, 0x5C, 0x41, 0x5D,
            0x41, 0x5E, 0x41, 0x5F, 0xC5, 0xF8, 0x77, 0xE9, 0x13, 0x5E, 0xB3, 0xFF,
        ],
        // push rsi, rdi, rbx; sub rsp, 20h.
        no_output: Function { rva: 0x5A6_5430, entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20], rip_relative: &[] },
        // cmp byte [title+0x9AE_A330], 1.
        recovery_check: 0x1DA_87CC,
        recovery_bytes: [0x80, 0x3D, 0x5D, 0x1B, 0xD4, 0x07, 0x01],
        refused: 0x1E7_FC8E,
        teardown: 0x5BB_64A0,
    }),
    first_person: Some(FirstPerson {
        // push r15, r14, rsi, rdi, rbx.
        select: Function { rva: 0x83_17A0, entry: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53], rip_relative: &[] },
        view_state: 0x507_3C20,
        view_mode_at: 0x98,
    }),
    population: Some(Population {
        // sub rsp, 48h; vmovaps [rsp+30h], xmm7.
        ped_desired_scale: Function {
            rva: 0x4_0580,
            entry: &[0x48, 0x83, 0xEC, 0x48, 0xC5, 0xF8, 0x29, 0x7C, 0x24, 0x30],
            rip_relative: &[],
        },
        // vmovss xmm0, [rip+disp32] (leaf returning density multiplier in xmm0).
        ped_density: Function {
            rva: 0x4ED_4F00,
            entry: &[0xC5, 0xFA, 0x10, 0x05, 0x78, 0x09, 0xF0, 0x01],
            rip_relative: &[4],
        },
        // vmovss xmm0, [rip+disp32] (leaf returning scenario density multiplier in xmm0).
        ped_scenario_density: Function {
            rva: 0xE_9F40,
            entry: &[0xC5, 0xFA, 0x10, 0x05, 0x3C, 0xB9, 0xCE, 0x06],
            rip_relative: &[4],
        },
        // vmovss xmm0, [rip+disp32] (leaf returning road vehicle density multiplier in xmm0).
        vehicle_density: Function {
            rva: 0x513_F300,
            entry: &[0xC5, 0xFA, 0x10, 0x05, 0x0C, 0x8A, 0x36, 0x05],
            rip_relative: &[4],
        },
        // vmovss xmm0, [rip+disp32] (leaf returning parked vehicle density multiplier in xmm0).
        vehicle_parked_density: Function {
            rva: 0x4F5_66A0,
            entry: &[0xC5, 0xFA, 0x10, 0x05, 0x78, 0x16, 0x55, 0x05],
            rip_relative: &[4],
        },
    }),
    local_shadows: Some(LocalShadows {
        // sub rsp, 28h; call update; mov al, 1; add rsp, 28h; ret.
        task: Function {
            rva: 0x151_8420,
            entry: &[0x48, 0x83, 0xEC, 0x28, 0xE8, 0x07, 0x00, 0x00, 0x00, 0xB0, 0x01, 0x48, 0x83, 0xC4, 0x28, 0xC3],
            rip_relative: &[],
        },
        update: 0x151_8430,
        slots: 0x84B_E240,
        wanting: 0x849_C0B0,
        wanting_index: 0x849_C0D0,
        cap: 0x6AD_D8F4,
        // Eight pushes.
        score: Function {
            rva: 0x328_1320,
            entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53],
            rip_relative: &[],
        },
        cover: 0x4F1_C930,
        same_room: 0x4F1_C8F0,
        cut: 0x84A_1025,
    }),
    lamp_maps: Some(LampMaps {
        marked: [
            CallSite { rva: 0x151_8B8D, bytes: [0xE8, 0xEE, 0x0D, 0xDF, 0xFE] },
            CallSite { rva: 0x151_95C0, bytes: [0xE8, 0xBB, 0x03, 0xDF, 0xFE] },
        ],
        changed: [
            CallSite { rva: 0x151_8CE0, bytes: [0xE8, 0x3B, 0x46, 0xCB, 0x03] },
            CallSite { rva: 0x50C_AB8D, bytes: [0xE8, 0x8E, 0x27, 0x10, 0x00] },
        ],
        calls: [0x030_9980, 0x51C_D320],
        maps: 0x84C_57C0,
        maps_kept: 84,
        map_size: 336,
        map_key: 304,
        map_unseen: 316,
        map_state: 330,
        sizes: 0x84A_5A02,
        slot_map: 0x244,
        place_map: 14,
        place_size: 17,
        light_flags: [0x7C, 0x80],
        light_key: 0x340,
        // Place, axis, tangent; radius, cone inside and outside, length, kind, near, near fade.
        light_figures: [
            0x00, 0x04, 0x08, 0x20, 0x24, 0x28, 0x30, 0x34, 0x38, 0x40, 0x60, 0x64, 0x70, 0x84, 0x374, 0x378,
        ],
        light_size: 976,
    }),
    frame_counters: Some(FrameCounters { frame: 0xABB_EF44, clock_ms: 0xABB_EF40 }),
    light_cut: Some(LightCut { ran: 0x876_D283, cut: 0x876_D282, turn: 0x876_A1C0, sun: 0xAB4_BA10 }),
}];

/// The title's own word for a cut, as its light is told of it (`larp_gpu` `screenprobes::cutword`). Written once a frame, between two
/// frames' recordings: by the light cache's update (title+0x22CBA0) the two bytes, by the probes' (title+0x22A3B0) the count.
#[derive(Debug, Clone, Copy)]
pub struct LightCut {
    /// Offset in the image of the byte that says the light's part of the frame ran: without it the other two are of an older frame.
    pub ran: usize,
    /// Offset in the image of the byte that says the frame is a cut (the answer of title+0x202E660).
    pub cut: usize,
    /// Offset in the image of the count of those frames, a u32 that begins again after 32 or 65,536.
    pub turn: usize,
    /// Offset in the image of the sun's direction, four f32: in the render's copy of the time of day's figures, made in the same place
    /// (title+0x229B00). The moon's and that of the light in use follow it.
    pub sun: usize,
}

/// What the title counts of its frames, read at each present for the rows of `LARP_STUTTER`
/// (`larp_gpu::stutter`). Its timers (title+0x2226040) add 1 to the number each time they advance
/// the game clock, so neither moves in a pause.
#[derive(Debug, Clone, Copy)]
pub struct FrameCounters {
    /// Offset in the image of the number of its frame, a u32.
    pub frame: usize,
    /// Offset in the image of its game clock in ms, a u32.
    pub clock_ms: usize,
}

/// The local lights' shadow choice (`apps/larp` `hooks::local_shadows`,
/// `larp_gpu::shadowslots`). The shadow manager's update scores the lights
/// in view that want a shadow (size over distance, times their screen
/// cover to the 1/4, and flag terms; 15 % more for one shadowed last frame),
/// sorts them and gives the first ones a slot, at most the cap less a few
/// kept back (title+0x1518430: the gather, two sorts, the slot loop).
#[derive(Debug, Clone, Copy)]
pub struct LocalShadows {
    /// The task that runs the update and returns 1, replaced whole.
    pub task: Function,
    /// Offset in the image of the update (no arguments, its result unread).
    pub update: usize,
    /// The 20 slot records, [`SLOT_SIZE`] bytes each, of the update just made:
    /// the light's key (its scene light's +0x340) at [`SLOT_KEY_AT`], flags
    /// at [`SLOT_FLAGS_AT`] (bit 0 in use); the update zeroes both in the
    /// slots it leaves free.
    pub slots: usize,
    /// Two lists of the lights in view that want a shadow, one an update
    /// (16 bytes each: the entries' address, their count a u16 at +8), and
    /// the index (u32) of the list the last update wrote. An entry is 24
    /// bytes: the light's key at +0, its state (u32) at +0xC (read as 0 on, 1
    /// fading in, 2 off, 3 fading out), its fade (u8) at +0x14.
    pub wanting: usize,
    pub wanting_index: usize,
    /// The cap (u8): 16, 12 at the lowest local shadow quality, set when the
    /// settings are applied.
    pub cap: usize,
    /// The score of one light, called by the update for each light that
    /// wants a shadow (title+0x3281320), detoured for the trace and the hold
    /// (`apps/larp` `hooks::local_shadow_score`). Arguments: the light, the
    /// camera's position, the view, a second view (or null), its position,
    /// out: in view (u8), out: in the second view (u8), out: the distance
    /// (f32), a float, in last update's list and not off (u8), four flags,
    /// the camera's room ids; the score is returned in xmm0.
    pub score: Function,
    /// The light's screen cover (out: f32 at +0, the light, the view, 32
    /// bytes of scratch), as the score reads it before the 1/4 power.
    pub cover: usize,
    /// Whether the light (its room id, +0x348) is in the camera's room (the
    /// score's room ids), the score's x1.3 test.
    pub same_room: usize,
    /// The camera-cut byte the view setup writes before the update: 1 when
    /// the camera moved 0.84 m or turned 8 degrees since the last update,
    /// or changed interior. Then the update forgets last update's list (no
    /// x1.15 margin, no fades, states start over).
    pub cut: usize,
}

/// The slots of [`LocalShadows::slots`], their size and fields.
pub const SLOTS: usize = 20;
pub const SLOT_SIZE: usize = 752;
pub const SLOT_KEY_AT: usize = 0x238;
pub const SLOT_FLAGS_AT: usize = 0x240;

/// The title's first-person view, which no control of its reaches
/// (`larp_hle::firstperson`). Seen working in this build on foot and in a
/// car (2026-12-04, under another layer, from the same hook). What did not
/// work there: asking for the camera's hash at the camera switch
/// (title+0x1DBBD50) or holding the director's phone flags (+0xBEB to
/// +0xBEE) leaves the camera at the hips; the class
/// `camFirstPersonOrFreeCam` (factory title+0x3236360) ships no metadata.
#[derive(Debug, Clone, Copy)]
pub struct FirstPerson {
    /// The camera selector, on the title's camera thread: it picks the
    /// first-person camera (metadata hash 0xE7F48565, the one the phone
    /// uses in a car) when the title's own test (title+0xB79480) finds the
    /// view mode 2. Its arguments are not known: the hook keeps every
    /// register.
    pub select: Function,
    /// Offset in the image of the accessor (no arguments) of the object
    /// that holds the view mode, a u32 at `view_mode_at` in it.
    pub view_state: usize,
    pub view_mode_at: usize,
}

/// Where the title's streaming threads begin, and what its loader's object says of a turn.
#[derive(Debug, Clone, Copy)]
pub struct StreamThreads {
    /// The start routine of every thread the title makes; its parameter begins with the function.
    pub start: Function,
    /// The streamer: it sends the batches of reads and takes them when they are done.
    pub streamer: Function,
    /// The loader: it makes the loads of them and puts them in place.
    pub loader: Function,
    /// The pointer to the loader's object.
    pub object: usize,
    /// In it: the queue whose pass ([`load_pass`](StreamPager::load_pass)) begins a turn; the table of its
    /// loads by state, as the last turn left them; and the counts in it that must all be zero for
    /// the loader to wait after a turn.
    pub first_queue: usize,
    pub states: usize,
    pub waits_not: [usize; 3],
}

/// Population density getter functions in the title executable (`larp_hle::population`),
/// scaled on return to adjust ambient pedestrian crowds and road/parked traffic live.
#[derive(Debug, Clone, Copy)]
pub struct Population {
    /// `CPedPopulation` desired active ped count fraction (`0..=1.0` returned in `xmm0`).
    pub ped_desired_scale: Function,
    /// `CPedPopulation` ambient/zone ped density multiplier (leaf returning `f32` in `xmm0`).
    pub ped_density: Function,
    /// `CPedPopulation` scenario cluster ped density multiplier (leaf returning `f32` in `xmm0`).
    pub ped_scenario_density: Function,
    /// `CVehiclePopulation` road vehicle density multiplier (leaf returning `f32` in `xmm0`).
    pub vehicle_density: Function,
    /// `CVehiclePopulation` parked/ambient vehicle density multiplier (leaf returning `f32` in `xmm0`).
    pub vehicle_parked_density: Function,
}

/// The hooks of the build with this BLAKE3 hash, if we have any for it.
pub fn hooks(blake3_hex: &str) -> Option<&'static Hooks> {
    HOOKS.iter().find(|h| h.blake3.eq_ignore_ascii_case(blake3_hex))
}

/// Whether the places are known that `LARP_RT_LOWERED=1` needs in this build; a run with it ends at its start without them.
pub fn structure_memory_known(blake3_hex: &str) -> bool {
    hooks(blake3_hex).is_some_and(|h| h.bvh_alloc.is_some() && h.bvh_free.is_some() && h.bvh_arena.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The title's own upscaler's mask call and the function put in its place are what the table
    /// says, by their bytes always, and in the executable `LARP_TITLE_EXE` names (not compared when
    /// it names none); one byte different at either, or another target, refuses it.
    #[test]
    fn the_own_upscalers_mask_call_holds() {
        let m = HOOKS[0].upscaler_mode.expect("the build's upscaler").own_mask;
        let table = |at: usize, len: usize| {
            [(m.site.rva, &m.site.bytes[..]), (m.spread.rva, m.spread.entry)]
                .iter()
                .find(|(rva, b)| *rva == at && b.len() == len)
                .map(|(_, b)| b.to_vec())
        };
        assert!(m.holds(table));
        for at in [m.site.rva, m.spread.rva] {
            assert!(!m.holds(|rva, len| {
                let mut v = table(rva, len)?;
                v[4] ^= u8::from(rva == at);
                Some(v)
            }));
        }
        assert!(!m.holds(|_, _| None));
        assert!(!OwnUpscalerMask { plain: m.plain + 1, ..m }.holds(table));
        let Some(image) = std::env::var("LARP_TITLE_EXE").ok().and_then(|p| std::fs::read(p).ok()) else {
            eprintln!("LARP_TITLE_EXE names no executable: the call is not compared");
            return;
        };
        assert!(m.holds(|at, len| image_bytes(&image, at, len)));
    }

    /// The streaming threads' places are what the table says in the executable `LARP_TITLE_EXE` names
    /// (not compared when it names none), and hold no read of `gs:[58h]`: the loader writes over those
    /// (`larp_loader`'s `tls`), so the mapped image has other bytes there.
    #[test]
    fn the_streaming_threads_places_hold_as_mapped() {
        let t = HOOKS[0].stream_pager.as_ref().expect("the build's pager").stream_threads;
        let image = std::env::var("LARP_TITLE_EXE").ok().and_then(|p| std::fs::read(p).ok());
        for f in [t.start, t.streamer, t.loader] {
            assert!(!f.entry.contains(&0x65), "{:#x}", f.rva);
            if let Some(image) = &image {
                assert_eq!(image_bytes(image, f.rva, f.entry.len()).as_deref(), Some(f.entry), "{:#x}", f.rva);
            }
        }
    }

    /// The own upscaler's setting of its parts is the code the table names, whole, in the executable `LARP_TITLE_EXE`
    /// names (not compared when it names none), and what it leaves in the object is where the table says.
    #[test]
    fn the_own_upscalers_scale_is_set_where_the_table_says() {
        let s = HOOKS[0].upscaler_mode.expect("the build's upscaler").own_scale;
        let part = |at: usize| u32::from_le_bytes(s.set.entry[at..at + 4].try_into().unwrap());
        assert_eq!((part(10) as usize, f32::from_bits(part(14))), (s.render_part, 2.0 / 3.0));
        assert_eq!(s.made_part, s.render_part + 4);
        let Some(image) = std::env::var("LARP_TITLE_EXE").ok().and_then(|p| std::fs::read(p).ok()) else {
            eprintln!("LARP_TITLE_EXE names no executable: the function is not compared");
            return;
        };
        assert_eq!(image_bytes(&image, s.set.rva, s.set.entry.len()).as_deref(), Some(s.set.entry));
        // vmovss [rsi+94h], xmm0, its last write.
        assert_eq!(image_bytes(&image, s.set.rva + 31, 8).as_deref(), Some(&[0xC5, 0xFA, 0x11, 0x86, 0x94, 0, 0, 0][..]));
        // title+0x1DE4030 stores the output's width and height before it asks (title+0x7E92F0): mov [rip+..], ebp and r12d.
        for (at, head, len) in [(0x1DE_409F, &[0x89, 0x2D][..], 6), (0x1DE_40B0, &[0x44, 0x89, 0x25][..], 7)] {
            let code = image_bytes(&image, at, len).expect("the code");
            assert!(code.starts_with(head), "{at:#x}: {code:02X?}");
            let to = at as i64 + len as i64 + i64::from(i32::from_le_bytes(code[len - 4..].try_into().unwrap()));
            assert!(s.output.contains(&(to as usize)), "{at:#x} writes {to:#x}");
        }
    }

    /// The title's ends fit together by their bytes, and are what the executable `LARP_TITLE_EXE` names
    /// has there (not compared when it names none).
    #[test]
    fn the_titles_ends_hold() {
        let t = HOOKS[0].title_ends.expect("the build's own ends");
        let names = |s: &Site| s.rva + s.bytes.len();
        let to = |s: &Site| names(s).wrapping_add_signed(i32::from_le_bytes(s.bytes[s.bytes.len() - 4..].try_into().unwrap()) as isize);
        let (o, d, e, s) = (t.openings, t.drawn, t.entry, t.save_wait);
        assert_eq!((o.index.bytes.len(), o.next.bytes.len()), (Openings::INDEX.len(), Openings::NEXT.len()));
        assert_eq!((to(&o.read), to(&d.one), to(&e.last), to(&s.ready)), (o.count, d.end, e.around[3].rva, s.asks));
        assert_eq!(d.end - d.first, 47_500 * 32);
        assert_eq!((names(&e.around[0]), names(&e.last), e.mark.bytes.len()), (e.mark.rva, e.around[2].rva, 11));
        assert_eq!((d.note.bytes.len(), SaveWait::TITLES[4..].to_vec()), (DrawnLists::NO_NOTE.len(), vec![100, 0, 0, 0]));
        let Some(image) = std::env::var("LARP_TITLE_EXE").ok().and_then(|p| std::fs::read(p).ok()) else {
            eprintln!("LARP_TITLE_EXE names no executable: the title's ends are not compared");
            return;
        };
        let frames = s.frames.map(|rva| Site { rva, bytes: &SaveWait::TITLES });
        let sites = [o.index, o.next, o.read, d.one, d.batch, d.note, e.mark, e.last, s.ready];
        for s in sites.iter().chain(&d.entries).chain(&e.around).chain(&frames) {
            assert_eq!(image_bytes(&image, s.rva, s.bytes.len()).as_deref(), Some(s.bytes), "{:#x}", s.rva);
        }
        // Where the note's jump goes: add rsp, 20h; pop rbx, rdi, rsi; ret.
        let end = d.note.rva + 2 + usize::from(DrawnLists::NO_NOTE[1]);
        assert_eq!(image_bytes(&image, end, 8).as_deref(), Some(&[0x48, 0x83, 0xC4, 0x20, 0x5B, 0x5F, 0x5E, 0xC3][..]));
        // Behind the walk's step: cmp [rsp+0ACh], eax; jg.
        assert_eq!(image_bytes(&image, names(&o.next), 9).as_deref(), Some(&[0x39, 0x84, 0x24, 0xAC, 0, 0, 0, 0x0F, 0x8F][..]));
        // What the title does with the answer: cmp eax, [rsi+4]; jbe.
        assert_eq!(image_bytes(&image, s.ready.rva + 0xF, 4).as_deref(), Some(&[0x3B, 0x46, 0x04, 0x76][..]));
        // `r8d` and `eax`, which the mark set, are set again behind it: mov eax, [rcx+8]; xor r8d, r8d.
        assert_eq!(image_bytes(&image, 0xE5_0FA9, 3).as_deref(), Some(&[0x8B, 0x41, 0x08][..]));
        assert_eq!(image_bytes(&image, 0xE5_0FD5, 3).as_deref(), Some(&[0x45, 0x31, 0xC0][..]));
    }

    /// The session's end is what the table says, by its bytes always, and in the executable
    /// `LARP_TITLE_EXE` names (not compared when it names none); one byte different refuses it.
    #[test]
    fn the_sessions_end_holds() {
        let e = HOOKS[0].session_end.expect("the build's session end");
        let table = |at: usize, len: usize| {
            [(e.collect.rva, &e.collect.bytes[..]), (e.stop_at, e.stop)]
                .iter()
                .find(|(rva, b)| *rva == at && b.len() == len)
                .map(|(_, b)| b.to_vec())
        };
        assert!(e.holds(table));
        for at in [e.collect.rva, e.stop_at] {
            assert!(!e.holds(|rva, len| {
                let mut v = table(rva, len)?;
                v[4] ^= u8::from(rva == at);
                Some(v)
            }));
        }
        assert!(!e.holds(|_, _| None));
        assert!(!SessionEnd { collector: e.collector + 1, ..e }.holds(table) && !SessionEnd { int3: e.int3 + 1, ..e }.holds(table));
        let Some(image) = std::env::var("LARP_TITLE_EXE").ok().and_then(|p| std::fs::read(p).ok()) else {
            eprintln!("LARP_TITLE_EXE names no executable: the session's end is not compared");
            return;
        };
        assert!(e.holds(|at, len| image_bytes(&image, at, len)));
        // The draw record's read that is passed over (`crate::faults`): test byte [rax+2Bh], 2 behind
        // the call whose answer it reads, and where it goes on: mov rcx, rdi before a call.
        assert_eq!(image_bytes(&image, 0xFA_8ABA, 4).as_deref(), Some(&[0xF6, 0x40, 0x2B, 0x02][..]));
        assert_eq!(image_bytes(&image, 0xFA_8B4D, 4).as_deref(), Some(&[0x48, 0x89, 0xF9, 0xE8][..]));
    }

    /// The three calls for the ray-tracing scene's records go where the table says: by their bytes
    /// always, and in the executable `LARP_TITLE_EXE` names (not compared when it names none).
    #[test]
    fn the_calls_for_the_scenes_records_hold() {
        let b = HOOKS[0].rt_books.expect("the build's scene records");
        let entry = b.materials_room.entry;
        let table = |at: usize, len: usize| {
            [b.asks, b.batched, b.light_meshes]
                .iter()
                .find(|s| s.rva == at)
                .map(|s| s.bytes.to_vec())
                .or_else(|| (at == b.materials_room.rva).then(|| entry.to_vec()))
                .filter(|v| v.len() == len)
        };
        assert!(b.holds(table));
        // One byte different at any of the four places refuses all of them.
        for at in [b.asks.rva, b.batched.rva, b.light_meshes.rva, b.materials_room.rva] {
            assert!(!b.holds(|rva, len| {
                let mut v = table(rva, len)?;
                v[4] ^= u8::from(rva == at);
                Some(v)
            }));
        }
        assert!(!b.holds(|_, _| None));
        let moved = RtBooks { calls: [b.calls[0] + 1, b.calls[1], b.calls[2]], ..b };
        assert!(!moved.holds(table));
        let h = b.hold;
        let freeing = |at: usize, _: usize| (at == h.frees.rva).then(|| h.frees.bytes.to_vec());
        assert!(h.holds(freeing) && !h.holds(|_, _| None) && !RtHold { call: h.call + 1, ..h }.holds(freeing));
        let s = HOOKS[0].rt_scene_pass.expect("the build's pass").scene;
        assert_eq!((h.tables, h.half), (s.tables, s.set));
        let n = b.near;
        let its = |at: usize, _: usize| match at {
            _ if at == n.walk.rva => Some(n.walk.bytes.to_vec()),
            _ if at == n.measures.rva => Some(n.measures.bytes.to_vec()),
            _ => (at == n.frame.rva).then(|| n.frame.entry.to_vec()),
        };
        // (Sixteen bytes before stands the camera within its sector: measured from there the house was gone.)
        assert!(!RtNear { camera: n.camera - 16, ..n }.holds(its));
        assert!(n.holds(its) && !n.holds(|_, _| None) && !RtNear { call: n.call + 1, ..n }.holds(its));
        let Some(image) = std::env::var("LARP_TITLE_EXE").ok().and_then(|p| std::fs::read(p).ok()) else {
            eprintln!("LARP_TITLE_EXE names no executable: the sites are not compared");
            return;
        };
        assert!(b.holds(|at, len| image_bytes(&image, at, len)));
        assert!(b.near.holds(|at, len| image_bytes(&image, at, len)));
        assert!(b.hold.holds(|at, len| image_bytes(&image, at, len)));
    }

    /// The frame's number that the vehicles and people are told by is the one the title's own function returns.
    #[test]
    fn the_bodies_are_told_by_the_titles_frame() {
        let (b, n) = (HOOKS[0].bodies.expect("the build's bodies"), HOOKS[0].rt_books.expect("the build's scene records").near);
        let [_, _, a, c, d, e, _] = n.frame.entry else { panic!("mov eax, [the number]; ret") };
        assert_eq!(b.frame as i64, n.frame.rva as i64 + 6 + i64::from(i32::from_le_bytes([*a, *c, *d, *e])));
        assert_eq!((b.drawn_in, b.index, b.location), (n.object.frame, n.object.index, n.object.location));
    }

    /// The hair's block and the place that makes its shadow map are in the executable `LARP_TITLE_EXE` names what the table
    /// says (not compared when it names none), and the new code names the same map.
    #[test]
    fn the_hairs_box_holds() {
        let h = HOOKS[0].hair_box.expect("the build's hair");
        let names = |end: usize, d: &[u8]| (end as i64 + i64::from(i32::from_le_bytes([d[0], d[1], d[2], d[3]]))) as usize;
        let new = h.asks_for_the_map();
        assert_eq!(names(h.block + 8, &new[3..7]), h.map);
        // (Whole instructions for whole ones: the compare, the branch and the load.)
        assert_eq!((new.len(), h.code[7], h.code[9], h.code[15]), (15, 0x74, 0x8A, 0x0A));
        let Some(image) = std::env::var("LARP_TITLE_EXE").ok().and_then(|p| std::fs::read(p).ok()) else {
            eprintln!("LARP_TITLE_EXE names no executable: the block is not compared");
            return;
        };
        assert_eq!(image_bytes(&image, h.block, h.code.len()).as_deref(), Some(&h.code[..]));
        // `return [map]` (0x14525BFF0), which the pass that draws the map and the binding of the sun's programs both call.
        let reads = image_bytes(&image, 0x525_BFF0, 8).unwrap();
        assert_eq!((&reads[..3], reads[7], names(0x525_BFF7, &reads[3..7])), (&[0x48, 0x8B, 0x05][..], 0xC3, h.map));
    }

    /// The title's lock, and its run of a part of a split job, are where the table says, in the
    /// executable `LARP_TITLE_EXE` names (not compared when it names none).
    #[test]
    fn the_titles_lock_is_there() {
        let l = HOOKS[0].title_lock.expect("the build's lock");
        let Some(image) = std::env::var("LARP_TITLE_EXE").ok().and_then(|p| std::fs::read(p).ok()) else {
            eprintln!("LARP_TITLE_EXE names no executable: the lock is not compared");
            return;
        };
        let part = HOOKS[0].part_run.expect("the build's parts");
        for (rva, code) in [l.take, l.give, l.take_made, l.give_made, (part.rva, part.entry)] {
            assert_eq!(image_bytes(&image, rva, code.len()).as_deref(), Some(code), "{rva:#x}");
        }
    }

    /// The two loops over ray-traced hits' materials are where the table says, by their bytes always,
    /// and in the executable `LARP_TITLE_EXE` names (not compared when it names none).
    #[test]
    fn the_loops_over_hits_hold() {
        let h = HOOKS[0].hit_loops.expect("the build's loops");
        let places: [(usize, &[u8]); 5] = [
            (h.probes.rva, &h.probes.bytes),
            (h.probes.rva + 5, h.probes_way),
            (h.bins.rva, h.bins.entry),
            (h.reflections, &h.asks),
            (h.reflections + 7, h.reflections_way),
        ];
        let table = |at: usize, _: usize| places.iter().find(|p| p.0 == at).map(|p| p.1.to_vec());
        assert!(h.holds(table) && !h.holds(|_, _| None));
        for (place, _) in places {
            assert!(!h.holds(|at, len| {
                let mut v = table(at, len)?;
                v[1] ^= u8::from(at == place);
                Some(v)
            }));
        }
        assert!(!HitLoops { count: h.count + 4, ..h }.holds(table));
        let mut cache = vec![(h.kinds.rva, h.kinds.entry.to_vec())];
        for c in h.cache {
            cache.extend([(c.rva, c.bytes.to_vec()), (c.rva + 5, h.cache_way.to_vec())]);
        }
        let of_cache = |at: usize, _: usize| cache.iter().find(|p| p.0 == at).map(|p| p.1.clone());
        assert!(h.cache_holds(of_cache) && !h.cache_holds(|_, _| None));
        for (place, _) in &cache {
            assert!(!h.cache_holds(|at, len| {
                let mut v = of_cache(at, len)?;
                v[1] ^= u8::from(at == *place);
                Some(v)
            }));
        }
        assert!(!HitLoops { count: h.count + 4, ..h }.cache_holds(of_cache));
        let Some(image) = std::env::var("LARP_TITLE_EXE").ok().and_then(|p| std::fs::read(p).ok()) else {
            eprintln!("LARP_TITLE_EXE names no executable: the places are not compared");
            return;
        };
        assert!(h.holds(|at, len| image_bytes(&image, at, len)));
        assert!(h.cache_holds(|at, len| image_bytes(&image, at, len)));
    }

    /// The four calls for the lamps' kept maps go where the table says, by their bytes always, and
    /// in the executable `LARP_TITLE_EXE` names (not compared when it names none).
    #[test]
    fn the_calls_for_the_lamps_kept_maps_hold() {
        let m = HOOKS[0].lamp_maps.expect("the build's kept lamp maps");
        let sites = [m.marked[0], m.marked[1], m.changed[0], m.changed[1]];
        let table = |at: usize, _| sites.iter().find(|s| s.rva == at).map(|s| s.bytes.to_vec());
        assert!(m.holds(table));
        for site in sites {
            assert!(!m.holds(|at, len| {
                let mut v = table(at, len)?;
                v[1] ^= u8::from(at == site.rva);
                Some(v)
            }));
        }
        assert!(!LampMaps { calls: [m.calls[0], m.calls[1] + 1], ..m }.holds(table));
        assert!(m.light_figures.iter().all(|at| at + 4 <= m.light_size));
        let Some(image) = std::env::var("LARP_TITLE_EXE").ok().and_then(|p| std::fs::read(p).ok()) else {
            eprintln!("LARP_TITLE_EXE names no executable: the sites are not compared");
            return;
        };
        assert!(m.holds(|at, len| image_bytes(&image, at, len)));
    }

    /// The bytes at `rva` of the executable `image` (a PE file), `len` of them, through its section
    /// table; `None` outside its sections.
    fn image_bytes(image: &[u8], rva: usize, len: usize) -> Option<Vec<u8>> {
        let word = |at: usize| u16::from_le_bytes([image[at], image[at + 1]]) as usize;
        let dword = |at: usize| u32::from_le_bytes(image[at..at + 4].try_into().unwrap()) as usize;
        let pe = dword(0x3C);
        let sections = pe + 24 + word(pe + 20);
        (0..word(pe + 6)).find_map(|i| {
            let s = sections + 40 * i;
            let (size, at, raw, file) = (dword(s + 8), dword(s + 12), dword(s + 16), dword(s + 20));
            (at <= rva && rva + len <= at + size.max(raw)).then(|| image[file + rva - at..file + rva - at + len].to_vec())
        })
    }

    /// The update's two waits and the title's run of a job begin as the table says, in the executable `LARP_TITLE_EXE` names.
    #[test]
    fn the_updates_waits_hold() {
        let Some(image) = std::env::var("LARP_TITLE_EXE").ok().and_then(|p| std::fs::read(p).ok()) else {
            eprintln!("LARP_TITLE_EXE names no executable: the entries are not compared");
            return;
        };
        for f in [HOOKS[0].job_group_join, HOOKS[0].render_done_wait, HOOKS[0].job_run, HOOKS[0].job_told].map(Option::unwrap) {
            assert_eq!(image_bytes(&image, f.rva, f.entry.len()).as_deref(), Some(f.entry), "{:#x}", f.rva);
        }
    }

    /// The ray-tracing scene pass's entry and both calls of it, against the executable `LARP_TITLE_EXE`
    /// names (not compared when it names none); the list heads are data the title fills.
    #[test]
    fn the_rt_scene_pass_sites_hold_in_the_executable() {
        let Ok(path) = std::env::var("LARP_TITLE_EXE") else {
            eprintln!("LARP_TITLE_EXE names no executable: the sites are not compared");
            return;
        };
        let Ok(image) = std::fs::read(&path) else {
            eprintln!("no executable at {path}: the sites are not compared");
            return;
        };
        let p = HOOKS[0].rt_scene_pass.expect("the build's scene pass");
        assert_eq!(image_bytes(&image, p.fill.rva, p.fill.entry.len()).as_deref(), Some(p.fill.entry));
        assert!(p.calls_hold(|at, len| image_bytes(&image, at, len)));
        for f in p.scene.find {
            assert_eq!(image_bytes(&image, f.rva, f.entry.len()).as_deref(), Some(f.entry));
        }
        // A call elsewhere, or other bytes, is refused.
        let moved = RtScenePass { calls: [p.calls[0] + 1, p.calls[1]], ..p };
        assert!(!moved.calls_hold(|at, len| image_bytes(&image, at, len)));
    }

    /// Phase 78 writes the record of nothing at the count it finds, which the update has raised before for records of its own: in
    /// the executable `LARP_TITLE_EXE` names (not compared when it names none).
    #[test]
    fn the_record_of_nothing_comes_behind_the_updates_own() {
        let Some(image) = std::env::var("LARP_TITLE_EXE").ok().and_then(|p| std::fs::read(p).ok()) else {
            eprintln!("LARP_TITLE_EXE names no executable: the sites are not compared");
            return;
        };
        let (h, none) = (&HOOKS[0], HOOKS[0].rt_books.expect("the build's scene records").material.1);
        let [table, count] = h.rt_scene_pass.expect("the build's scene pass").scene.materials;
        let bytes = |at: usize, len: usize| image_bytes(&image, at, len).expect("in the image");
        // An instruction of these bytes, then the place it names from its end on.
        let names = |at: usize, op: &[u8]| {
            let b = bytes(at, op.len() + 4);
            assert_eq!(&b[..op.len()], op, "at {at:#x}");
            (at + b.len()).wrapping_add_signed(i32::from_le_bytes(b[op.len()..].try_into().unwrap()) as isize)
        };
        const LOAD: [u8; 3] = [0x0F, 0xB7, 0x05];
        // The phase: the count to rax, the table kept, the count and one put back; the word at the record of the old count.
        assert_eq!(names(0x16E_F919, &LOAD), count);
        assert_eq!(names(0x16E_F933, &[0x48, 0x89, 0x35]), table);
        assert_eq!(names(0x16E_F93A, &[0x66, 0x89, 0x0D]), count);
        assert_eq!(bytes(0x16E_F941, 7), [&[0xC7, 0x04, 0x06][..], &none.to_le_bytes()].concat());
        // The update's three: each takes the count for its number and puts one more back.
        for (load, store) in [(0x557_5265, 0x557_527C), (0x325_FD4F, 0x325_FD5F), (0x4E9_32C9, 0x4E9_32E0)] {
            assert_eq!((names(load, &LOAD), names(store, &[0x66, 0x89, 0x05])), (count, count));
        }
    }

    /// The break over a starved pool is followed by the jump to the exit named, and is in the
    /// executable `LARP_TITLE_EXE` names (not compared when it names none).
    #[test]
    fn the_starved_pools_break_is_followed_by_the_exit() {
        let b = HOOKS[0].stream_pager.expect("the build's pager").starved_break;
        assert_eq!(b.bytes[..2], [0xCC, 0xEB]);
        assert_eq!((b.rva + 3).wrapping_add_signed(b.bytes[2] as i8 as isize), b.exit);
        if let Ok(image) = std::env::var("LARP_TITLE_EXE").map_err(drop).and_then(|p| std::fs::read(p).map_err(drop)) {
            assert_eq!(image_bytes(&image, b.rva, 5).as_deref(), Some(&b.bytes[..]));
        }
    }

    /// The heaps' sizes lie in the two rows of the table, sixteen bytes apart, and are those of the
    /// executable `LARP_TITLE_EXE` names (not compared when it names none).
    #[test]
    fn the_heaps_sizes_are_in_the_consoles_rows() {
        let c = HOOKS[0].capacities.as_ref().expect("the build's capacities");
        for (wc, spare) in c.wc_heap.iter().zip(&c.spare_heap) {
            assert_eq!(wc.0 + 16, spare.0, "arena 2, then arena 4");
        }
        assert_eq!(c.spare_heap[0].0 + 0x50, c.spare_heap[1].0);
        if let Ok(image) = std::env::var("LARP_TITLE_EXE").map_err(drop).and_then(|p| std::fs::read(p).map_err(drop)) {
            for (rva, size) in c.wc_heap.into_iter().chain(c.spare_heap) {
                assert_eq!(image_bytes(&image, rva, 8).as_deref(), Some(&size.to_le_bytes()[..]));
            }
        }
    }

    /// The three calls name the one layout initializer, and hold in the
    /// executable `LARP_TITLE_EXE` names (not compared when it names none).
    #[test]
    fn the_photo_readers_calls_go_to_the_layout_initializer() {
        let c = HOOKS[0].copy_back.expect("the build's copies back");
        for site in c.photo_layouts {
            let far = i32::from_le_bytes(site.bytes[1..].try_into().unwrap()) as i64;
            assert_eq!((site.bytes[0], site.rva as i64 + 5 + far), (0xE8, c.calls.linear_layout_init as i64));
        }
        if let Ok(image) = std::env::var("LARP_TITLE_EXE").map_err(drop).and_then(|p| std::fs::read(p).map_err(drop)) {
            for site in c.photo_layouts {
                assert_eq!(image_bytes(&image, site.rva, 5).as_deref(), Some(&site.bytes[..]));
            }
        }
    }

    /// The early return's `je` is retargeted from the plain epilogue to the
    /// unlocking exit, and nothing else about the instruction changes.
    #[test]
    fn the_audio_mix_early_return_goes_to_the_unlocking_exit() {
        for h in HOOKS {
            let Some(p) = h.audio_mix_unlock else { continue };
            let next = p.rva as i64 + 6;
            let old = i32::from_le_bytes(p.bytes[2..].try_into().unwrap()) as i64;
            assert_eq!(p.bytes[..2], [0x0F, 0x84], "a je rel32");
            assert!(next + old > p.tail as i64, "the plain epilogue follows the unlocking exit");
            let new = p.patched().expect("in reach");
            assert_eq!(new[..2], [0x0F, 0x84]);
            let rel = i32::from_le_bytes(new[2..].try_into().unwrap()) as i64;
            assert_eq!(next + rel, p.tail as i64);
        }
        let p = hooks("b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93")
            .and_then(|h| h.audio_mix_unlock)
            .expect("the build's entry");
        assert_eq!(p.patched(), Some([0x0F, 0x84, 0x32, 0x05, 0x00, 0x00]));
        // The flag is the one the thread clears next: mov byte [flag], 0 at title+0x1DA_87E6.
        assert_eq!(p.recovery_flag(), 0x1DA_87E6 + 7 + 0x7D4_1B43);
        assert_eq!(p.recovery_flag(), 0x9AE_A330);
        // Against the executable `LARP_TITLE_EXE` names, if it names one.
        if let Ok(image) = std::env::var("LARP_TITLE_EXE").map_err(drop).and_then(|p| std::fs::read(p).map_err(drop)) {
            let bytes = |rva, len| image_bytes(&image, rva, len).unwrap();
            assert_eq!(bytes(p.recovery_check, 7), p.recovery_bytes);
            // sub rsp, 20h; mov rcx, rsi; call teardown.
            assert_eq!(bytes(p.refused - 7, 8), [0x48, 0x83, 0xEC, 0x20, 0x48, 0x89, 0xF1, 0xE8]);
            let rel = i32::from_le_bytes(bytes(p.refused + 1, 4).try_into().unwrap());
            assert_eq!((p.refused + 5).wrapping_add_signed(rel as isize), p.teardown);
        }
    }

    /// Each call of the title's set-up of its output stream, by what it had when it was refused.
    #[test]
    fn the_refused_audio_call_is_named() {
        let at = |client, formats, format, streams, hresult| AudioSetup { client, formats, format, streams, hresult }.call();
        // (What the frame holds before a call is not cleared yet: any value.)
        assert!(at(0, 7, 7, 0, -1).ends_with("Activate(ISpatialAudioClient)"));
        assert!(at(1, 0, 7, 0, -1).ends_with("GetSupportedAudioObjectFormatEnumerator"));
        assert!(at(1, 1, 0, 0, 0).ends_with("(no format)"));
        assert!(at(1, 1, 0, 0, -1).ends_with("GetFormat"));
        assert!(at(1, 1, 1, 0, -1).ends_with("IsAudioObjectFormatSupported"));
        assert!(at(1, 1, 1, 1, -1).ends_with("ActivateSpatialAudioStream"));
    }
}
