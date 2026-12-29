// The title's world probes filled by our rays (`LARP_SWRT_WORLD=1` with the title's light, `crate::swrtworld`; part of `swrt.hlsl`):
// 256 rays each, a few probes a frame, which its own program for them traces and without ray tracing says "nothing met" of. Here they
// go through our tree, and what they meet is written as the title's records say it (as `swrt_fill.hlsli` does for its cache); its own
// programs light them. Then a ray of ours that goes farther than the title's own would ends where the title's would, and takes its
// light from there: from the probes about its start, by its direction, as the title's program for rays that meet nothing does.
//
// A root signature of its own: the tree at u7 as in the rays' pass, the title's buffers in space 2.
ByteAddressBuffer world_list : register(t0, space2);    // the title's list: a cell (level in bits 29 to 31) and its tile; reach: max(WORLD_MOST, world_listed) * 8
ByteAddressBuffer world_grid : register(t1, space2);    // the frame's constants: the probes' grid, the camera's place at 944; reach: 0x734
ByteAddressBuffer world_args : register(t2, space2);    // the title's dispatch: eight groups a probe; reach: 4
ByteAddressBuffer world_cells : register(t3, space2);   // the word of each cell: its tile, its room, whether it lies in something; reach: max(title_entries, 1) * 4
RWByteAddressBuffer world_records : register(u0, space2); // reach: title_entries * 1536
RWByteAddressBuffer world_counts : register(u1, space2); // reach: title_entries * 4
RWByteAddressBuffer world_own : register(u2, space2);   // ours: `WORLD_*`, its head as `swrt_fill.hlsli` has it; reach: WORLD_HELD + (world_holds ? WORLD_HELD_SLOTS * WORLD_HELD_BYTES : 0)
RWByteAddressBuffer world_told : register(u3, space2); // reach: 0x58
RWByteAddressBuffer world_hits : register(u4, space2);  // our rooms' rays (`hits` of `swrt_title.hlsli`); reach: TITLE_COUNTS
RWBuffer<uint> world_marks : register(u5, space2);      // a byte a cell: frames it is asked for yet (the title has two, in turns)
RWBuffer<uint> world_marks_too : register(u6, space2);
RWTexture2D<float> world_far : register(u7, space2);    // the distances, tiles of eighteen with their border
Texture2D<float> world_depth : register(t4, space2);    // the same to read
Texture2D<uint> world_light : register(t5, space2);     // the light behind the title's filter, tiles as those

// reach tree in world_walk, world_settle, world_end: tree_bytes
// (The camera's rows, and a word a place of the volume.)
// reach world_list in world_smoke: 0x34
// reach world_records in world_smoke: SMOKE_MOST * 4
// reach world_hits in world_clear, world_walk, world_settle: world_marks_open ? 4096 * 32 : 0
// reach world_hits in world_mirror: 4096 * 32
// reach world_list in world_mirror: 0x34
// reach world_args in world_mirror: 12
// reach world_records in world_mirror: MIRROR_SPREAD + MIRROR_WIDE * MIRROR_HIGH * 16
static const uint WORLD_MOST = 128;                     // probes a frame
static const uint WORLD_TALLY = 12480;                  // four words a probe: hits (backs of walls in the high half), those in rooms, no answer, ~ the nearest
static const uint WORLD_RAYS = WORLD_TALLY + WORLD_MOST * 16;       // three words a ray: surface, room, how far
static const uint WORLD_TAGS = WORLD_RAYS + WORLD_MOST * 256 * 12;  // which cells hold light of ours: name, frame
static const uint WORLD_SETS = 4096;                    // of four each
static const uint WORLD_MARK = 8;
#ifdef STREET_RAYS
// Cells outdoors have ours too (`LARP_SWRT_STREET`): their count in the head.
static const uint WORLD_OUTDOORS = 44;
#endif
// In a ray's room: it went all the way and met nothing; and it went up.
static const uint WORLD_OPEN = 0x10000, WORLD_UP = 0x20000, WORLD_STEEP = 0x40000;
static const uint WORLD_SKY = 48;       // in the head: a room's rays that met the sky (`sky_above`)
static const uint WORLD_WALLED = 52;    // in the head: probes inside walls (`inside_known`)
static const uint WORLD_LISTED = 36, WORLD_ASKED = 40;   // counts, in the head: probes in the title's list, cells asked for (with repeats)
#define world_frame exit_frame
// A probe that was ours keeps what its rays met last where they cannot answer for a while (`LARP_SWRT_WORLD_HOLD`): the tree is not
// whole about it, as with a door that opens on things not built yet, and the title would say "nothing met", the sky, of a room. Kept a
// slot, by tile: the cell's name, the frame, its hits with a room (bit 16: a probe outdoors, 17: partly in a room), the nearest; its hits, whose the slot is
// in this frame; then sixteen bytes two rays: their record and their distances. For the title's lights they are lit anew each time.
#define world_holds ((unused3 & 16u) != 0)
// (Hits from before this frame are let go: the camera was cut to another view, or a save was loaded.)
#define world_anew unused4
// Entries of the title's list whose tags are to be right though this frame's rays do not reach them (0: they are left as they are).
#define world_listed (probe_sets & 0x3fffffffu)
// Nothing is counted for the log in this frame (`uncounted`).
#define world_uncounted ((probe_sets >> 30 & 1) != 0)
// And whether the rays that left the tree without an answer are marked (`world_mirror`; the marks are at `world_hits` then).
#define world_marks_open ((probe_sets >> 31) != 0)
static const uint WORLD_HELD = WORLD_TAGS + WORLD_SETS * 32, WORLD_HELD_SLOTS = 1024, WORLD_HELD_BYTES = 2080;
static const uint WORLD_HOLDS = 600;    // frames
static const uint WORLD_STAYS = 96;     // of 256 hits with a room a room's probe stays one, of 128 it becomes one
// A probe by a large window or in a doorway meets the room in less than half of its rays, so it is none of the room's; the title would
// say the sky for all of them. What it meets of a room is told, and the sky stays where its rays leave (bit 17 of the slot's word).
static const uint WORLD_PARTLY = 24, WORLD_PARTLY_STAYS = 16, WORLD_IS_PARTLY = 0x20000;
static const uint WORLD_KEPT = 56, WORLD_BACK = 64, WORLD_HALVES = 68;   // in the head: probes that kept theirs, that went back to the title's word, and those partly in a room
uint world_slot(uint tile) { return WORLD_HELD + (tile & (WORLD_HELD_SLOTS - 1)) * WORLD_HELD_BYTES; }

// A cell's middle, from the camera.
float3 world_place(uint level, int3 c) {
    uint2 n = world_grid.Load2(0x408);
    float4 mid = asfloat(world_grid.Load4(0x410 + level * 16));
    float high = asfloat(world_grid.Load(0x46c + level * 16));
    return mid.xyz + float3(mid.ww, high) * ((float3(c) + 0.5) / float3(n.xx, n.y) * 2 - 1);
}
uint3 world_cell(uint cell, out uint level) {
    level = cell >> 29;
    uint2 n = world_grid.Load2(0x408);
    uint at = cell & 0x0fffffff;
    return uint3(at / (n.x * n.y), at / n.y % n.x, at % n.y);
}
// A cell's name wherever the camera is: its place in the world counted in cells, and its level. (Two of one name are over 250 cells apart.)
uint world_name(uint level, float3 at) {
    uint2 n = world_grid.Load2(0x408);
    float3 size = 2 * float3(asfloat(world_grid.Load(0x41c + level * 16)).xx, asfloat(world_grid.Load(0x46c + level * 16))) / float3(n.xx, n.y);
    int3 c = int3(floor((at + asfloat(world_grid.Load3(944))) / size));
    return 1u << 31 | level << 28 | (c.x & 1023) << 18 | (c.y & 1023) << 8 | (c.z & 255);
}
uint world_set(uint name) { return WORLD_TAGS + (((name * 0x9e3779b1u) >> 20) & (WORLD_SETS - 1)) * 32; }
// Whether the light of cell `name` is what our rays met: the frame it was last lit in, or 0.
uint world_lit(uint name) {
    uint at = world_set(name);
    [loop] for (uint k = 0; k < 4; k++) if (world_own.Load(at + k * 8) == name) return world_own.Load(at + k * 8 + 4);
    return 0;
}
bool world_ours(uint name) { return world_lit(name) != 0; }
void world_tag(uint name, uint frame) {
    uint at = world_set(name), was;
    [loop] for (uint k = 0; k < 4; k++) {
        world_own.InterlockedCompareExchange(at + k * 8, 0, name, was);
        if (was == 0 || was == name) { world_own.Store(at + k * 8 + 4, frame); return; }
    }
    if (frame == 0) return;
    // (All four taken: the one longest without news gives its place.)
    uint oldest = 0, age = 0;
    [loop] for (k = 0; k < 4; k++) {
        uint a = world_frame - world_own.Load(at + k * 8 + 4);
        if (a > age) { age = a; oldest = k; }
    }
    world_own.Store2(at + oldest * 8, uint2(name, frame));
}

// The way of a probe's ray: its texel of sixteen by sixteen, moved by a number made of the cell's place in the world, to the bit as
// the title's programs work it out.
float3 world_way(float3 at, uint2 texel) {
    precise float3 whole = floor((at - 0.25) + asfloat(world_grid.Load3(944)));
    uint3 h = FILL_C + (asuint(whole) & 0xffffff) * FILL_K;
    uint a = mad24(16 * texel.x + texel.y, FILL_K, FILL_C);
    uint x = mad24(h.y, a, h.x), y = mad24(x, h.z, h.y), z = mad24(x, y, h.z), w = mad24(y, z, a);
    y ^= y >> 12;
    x = mad24(y, w >> 12 ^ w, x >> 12 ^ x);
    y = mad24(x, z >> 12 ^ z, y);
    float2 moved = (float2(uint2(x, y) & 0xffffff) / 16777216.0 - 0.5) * asfloat(world_told.Load(8));
    float2 p = (float2(texel) + 0.5 + moved) * 0.125 - 1;
    float d = 1 - abs(p.x) - abs(p.y), r = 1 - abs(d);
    float turn = r > 0 ? 0.7853982 * ((abs(p.y) - abs(p.x)) / r + 1) : 0, k = r * sqrt(2 - r * r);
    return float3((p.x < 0 ? -1 : 1) * abs(cos(turn)) * k, (p.y < 0 ? -1 : 1) * abs(sin(turn)) * k, (d < 0 ? -1 : 1) * abs(1 - r * r));
}
// And back: where in the picture (0 to 1) a way lies.
float2 world_texel(float3 d) {
    float r = sqrt(max(1 - abs(d.z), 0)), turn = any(d.xy != 0) ? atan2(abs(d.y), abs(d.x)) * 0.63661977 : 0;
    float2 p = float2((1 - turn) * r, turn * r);
    if (d.z < 0) p = 1 - p.yx;
    return float2(d.x < 0 ? -p.x : p.x, d.y < 0 ? -p.y : p.y) * 0.5 + 0.5;
}

[numthreads(64, 1, 1)]
void world_clear(uint3 id : SV_DispatchThreadID)
{
    if (id.x < WORLD_MOST) world_own.Store4(WORLD_TALLY + id.x * 16, 0);
}

[WaveSize(32)]
[numthreads(64, 1, 1)]
void world_walk(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    // (Four groups of ours a probe, of the title's eight.)
    uint nth = gid.x / 4, ray = (gid.x & 3) * 64 + gi, level;
    bool on = nth < min(world_args.Load(0) / 8, WORLD_MOST);
    uint2 item = world_list.Load2((on ? nth : 0) * 8);
    on = on && (item.y & 0xfff) < title_entries;
    item = on ? item : 0;
    uint root = tree.Load(0);
    float3 at = world_place(item.x >> 29, world_cell(item.x, level)), way = world_way(at, uint2(ray & 15, ray >> 4)), face;
    float3 shift = asfloat(world_grid.Load3(944)) - asfloat(tree.Load3(16)), from = at + shift;
    float most = on && root != 0 ? tree_open(from, way) : 0, t = most;
    tree_still = true;
    tree_mask = RAYS_WORLD;
    bool met = tree_walk(gi, most > 0, root, from, way, false, t, face);
    if (tree_unknown) most = t;
    met = tree_beyond(gi, met, from, shift, way, most, t, face);
    uint room = met ? tree.Load(tree_own + 56) & 0x1fff : 0;
    uint surface = met ? title_surface(face) : 0;
    [branch] if (cloth_behind) surface = cloth_lit(surface, face, at + asfloat(world_grid.Load3(944)), ray, 16);
    bool unknown = on && !met && !tree_left(met, most), numbered = met && fill_numbered(room);
    uint4 tally = uint4(WaveActiveCountBits(met) | WaveActiveCountBits(met && title_from_within) << 16, WaveActiveCountBits(numbered), WaveActiveCountBits(unknown), WaveActiveMax(numbered ? ~(f32tof16(t) << 16 | room) : 0));
    if (!on) return;
    if (!met && !unknown && most > 0) room = WORLD_OPEN | (way.z > SKY_LEAST ? WORLD_UP : 0) | (way.z > sky_steep() ? WORLD_STEEP : 0);
    world_own.Store3(WORLD_RAYS + (nth * 256 + ray) * 12, uint3(surface, room, asuint(met ? t : max(most, 0.05))));
    if (WaveIsFirstLane()) {
        uint was, to = WORLD_TALLY + nth * 16;
        world_own.InterlockedAdd(to, tally.x, was);
        world_own.InterlockedAdd(to + 4, tally.y, was);
        world_own.InterlockedAdd(to + 8, tally.z, was);
        world_own.InterlockedMax(to + 12, tally.w, was);
        // (Two tiles of a frame can want one slot.)
        [branch] if (world_holds) world_own.InterlockedMax(world_slot(item.y & 0xfff) + 20, world_frame * WORLD_MOST + nth, was);
    }
}

void world_count(uint at, uint n) {
    uint was;
    [branch] if (!world_uncounted) world_own.InterlockedAdd(at, n, was);
}
// A ray's distance into the title's picture, with the border of its tile.
void world_away(uint tile, uint ray, float away)
{
    uint2 c = uint2(ray & 15, ray >> 4), corner = uint2(tile & 127, tile >> 7) * 18;
    world_far[corner + 1 + c] = away;
    bool left = c.x == 0, right = c.x == 15, top = c.y == 0, low = c.y == 15;
    if (left || right) world_far[corner + uint2(left ? 0 : 17, 16 - c.y)] = away;
    if (top || low) world_far[corner + uint2(16 - c.x, top ? 0 : 17)] = away;
    if ((left || right) && (top || low)) world_far[corner + uint2(left ? 17 : 0, top ? 17 : 0)] = away;
}

// Whether a probe's ray has an answer: a surface or the sky. One that left the tree level or downwards has neither, and is dark in the
// probe's picture; a bit a ray, 32 bytes a tile.
void world_open(uint tile, uint ray, uint surface)
{
    uint at = tile * 32 + (ray >> 5) * 4, bit = 1u << (ray & 31), was;
    if (surface == 0) world_hits.InterlockedOr(at, bit, was);
    else world_hits.InterlockedAnd(at, ~bit, was);
}

[numthreads(64, 1, 1)]
void world_settle(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    uint nth = gid.x / 4, ray = (gid.x & 3) * 64 + gi, probes_now = min(world_args.Load(0) / 8, WORLD_MOST), was;
    if (nth == 0 && ray == 0) {
        world_own.Store(FILL_PROBES, probes_now);
        world_count(WORLD_LISTED, world_args.Load(0) / 8);
    }
    if (nth >= probes_now) {
        // (Listed and not walked: the title has written its own word over such a probe, so no light of ours is there any more.)
        if (ray == 0 && nth < min(world_args.Load(0) / 8, world_listed)) {
            uint its = world_list.Load(nth * 8), of_level;
            world_tag(world_name(its >> 29, world_place(its >> 29, world_cell(its, of_level))), 0);
        }
        return;
    }
    uint2 item = world_list.Load2(nth * 8);
    uint tile = item.y & 0xfff, level;
    if (tile >= title_entries) {
        if (ray == 0) world_own.Store3(FILL_ROWS + nth * 12, 0);
        return;
    }
    uint4 tally = world_own.Load4(WORLD_TALLY + nth * 16);
    uint nearest = ~tally.w, backs = tally.x >> 16;
    tally.x &= 0xffff;
    // A room's by the title's own rule: half of its rays end on things of rooms; and only where the tree is whole. Of a probe outdoors
    // or half seen the title's own word stands, and no ray of ours asks it.
    bool walled = inside_known && backs >= 64 && tally.z <= 32, inside = tally.y >= 128 && tally.z <= 32 && !walled;
    uint slot = world_slot(tile), name = world_name(item.x >> 29, world_place(item.x >> 29, world_cell(item.x, level)));
    uint4 held = 0;
    bool mine = false, same = false;
    [branch] if (world_holds) {
        mine = world_own.Load(slot + 20) == world_frame * WORLD_MOST + nth;
        held = world_own.Load4(slot);
        same = mine && held.x == name && held.y != 0 && held.y >= world_anew && world_frame - held.y <= WORLD_HOLDS && !walled;
        // (At a doorway about half of the rays end in the room: it does not go to and fro by a few.)
        if (same && held.z < 0x10000 && !inside && tally.z <= 32 && tally.y >= WORLD_STAYS) {
            inside = true;
            tally.y = 128;
        }
    }
#ifdef STREET_RAYS
    // Outdoors by night every one that stands where our tree reaches. (Of its room nothing is told: the title finds none.)
    uint its_level;
    uint3 its_cell = world_cell(item.x, its_level);
    bool outdoors = !walled && outdoors_filled && tally.y < 128 && tally.z <= 32 && length(world_place(item.x >> 29, its_cell)) < asfloat(tree.Load(12));
    bool stays = same && !inside && !outdoors && (held.z < 0x10000 || (held.z & WORLD_IS_PARTLY) != 0 ? tally.z > 32 : outdoors_filled && (tally.z > 32 || tally.y < 128));
    bool partly = world_holds && !inside && !outdoors && !stays && !walled && tally.z <= 32 && tally.y >= (same && (held.z & WORLD_IS_PARTLY) != 0 ? WORLD_PARTLY_STAYS : WORLD_PARTLY);
    if (ray == 0) {
        world_own.Store3(FILL_ROWS + nth * 12, stays ? uint3(tile, held.zw & uint2(0xffff, ~0u)) : uint3(tile, inside ? tally.y : 0, nearest));
        if (outdoors) world_count(WORLD_OUTDOORS, 1);
    }
    bool sky = inside;
    inside = inside || outdoors;
    uint its_kind = outdoors ? 0x10000 : partly ? WORLD_IS_PARTLY : 0;
    if (ray == 0) {
#else
    uint its_kind = 0;
    bool sky = inside, stays = same && !inside && tally.z > 32;
    bool partly = world_holds && !inside && !stays && !walled && tally.z <= 32 && tally.y >= (same && (held.z & WORLD_IS_PARTLY) != 0 ? WORLD_PARTLY_STAYS : WORLD_PARTLY);
    if (partly) its_kind = WORLD_IS_PARTLY;
    if (ray == 0) {
        world_own.Store3(FILL_ROWS + nth * 12, stays ? uint3(tile, held.zw & uint2(0xffff, ~0u)) : uint3(tile, inside ? tally.y : 0, nearest));
#endif
        if (partly) world_count(WORLD_HALVES, 1);
        world_tag(name, inside || (stays && (held.z & WORLD_IS_PARTLY) == 0) ? max(world_frame, 1u) : 0);
        if (same && !inside && !partly) world_count(stays ? WORLD_KEPT : WORLD_BACK, 1);
        if (stays) world_counts.InterlockedAdd(tile * 4, world_own.Load(slot + 16), was);
        world_count(FILL_COUNTS, 1);
        // (512: the higher digit in the title's count.)
        if (walled) {
            world_counts.InterlockedAdd(tile * 4, backs * 512 + tally.x - backs, was);
            world_count(WORLD_WALLED, 1);
        } else if (inside) {
            world_count(FILL_COUNTS + 4, 1);
            world_count(FILL_COUNTS + 8, tally.x);
            world_count(FILL_COUNTS + 12, 256 - tally.x - tally.z);
            world_counts.InterlockedAdd(tile * 4, tally.x, was);
        } else if (partly) world_counts.InterlockedAdd(tile * 4, tally.y, was);
        else if (tally.y >= 128) world_count(FILL_COUNTS + 16, 1);
        // (The sun at a hit from the cascades, as for the cache: these are the same constants.)
        if (nth == 0) {
            if (sun_ours) world_told.InterlockedOr(0x54, 1u << 28, was);
            else world_told.InterlockedAnd(0x54, ~(1u << 28), was);
        }
    }
    [branch] if (stays) {
        uint4 two = world_own.Load4(slot + 32 + (ray >> 1) * 16);
        if ((ray & 1) == 0) world_records.Store3(tile * 1536 + ray * 6, two.xyz);
        world_away(tile, ray, f16tof32(two.w >> (16 * (ray & 1))));
        [branch] if (world_marks_open) world_open(tile, ray, (ray & 1) == 0 ? two.x : two.y >> 16 | two.z << 16);
        return;
    }
    if (!inside && !partly) return;
    [branch] if (mine && ray == 0) {
        world_own.Store4(slot, uint4(name, max(world_frame, 1u), sky ? tally.y : its_kind, nearest));
        world_own.Store(slot + 16, partly ? tally.y : tally.x);
    }
    uint3 r = world_own.Load3(WORLD_RAYS + (nth * 256 + ray) * 12);
    // (Partly in a room: all but the room's things is the sky, as the title has it.)
    if (partly && !fill_numbered(r.y)) r = uint3(0xffff0000u, 0, asuint(10000.0));
#ifdef STREET_RAYS
    if (outdoors) {
        // What leaves the tree steeply has met the sky, as the title's own record and distance of such a ray say it; a thing in no known
        // room stands outdoors.
        if ((r.y & WORLD_OPEN) != 0) r = (r.y & WORLD_STEEP) != 0 ? uint3(0xffff0000u, 0, asuint(10000.0)) : uint3(0, 0, r.z);
        else if (r.y >= NO_ROOM) r.y = 0;
    }
#endif
    // A ray that leaves the tree is dark, no sky: its record says no surface and its distance is the tree's end. (But for those up from
    // well inside it, with `sky_above`.)
    uint of;
    sky = sky && sky_from(world_place(item.x >> 29, world_cell(item.x, of)) + asfloat(world_grid.Load3(944)) - asfloat(tree.Load3(16)));
    if (sky && (r.y & WORLD_UP) != 0) {
        r = uint3(0xffff0000u, 0, asuint(10000.0));
        world_count(WORLD_SKY, 1);
    }
    [branch] if (world_marks_open) world_open(tile, ray, r.x);
    r.y &= 0x1fff;
    if ((ray & 1) == 0) {
        uint3 s = world_own.Load3(WORLD_RAYS + (nth * 256 + ray + 1) * 12);
        if (partly && !fill_numbered(s.y)) s = uint3(0xffff0000u, 0, asuint(10000.0));
#ifdef STREET_RAYS
        if (outdoors && (s.y & WORLD_OPEN) != 0) s = (s.y & WORLD_STEEP) != 0 ? uint3(0xffff0000u, 0, asuint(10000.0)) : uint3(0, 0, s.z);
        else if (outdoors && s.y >= NO_ROOM) s.y = 0;
#endif
        if (sky && (s.y & WORLD_UP) != 0) s = uint3(0xffff0000u, 0, asuint(10000.0));
        s.y &= 0x1fff;
        uint a = r.y == NO_ROOM ? nearest & 0x1fff : r.y, b = s.y == NO_ROOM ? nearest & 0x1fff : s.y;
        uint2 q = uint2((a & 63) | a >> 6 << 8, (b & 63) | b >> 6 << 8);
        uint3 record = uint3(r.x, q.x | s.x << 16, s.x >> 16 | q.y << 16);
        world_records.Store3(tile * 1536 + ray * 6, record);
        [branch] if (mine) world_own.Store4(slot + 32 + (ray >> 1) * 16, uint4(record, f32tof16(asfloat(r.z)) | f32tof16(asfloat(s.z)) << 16));
    }
    world_away(tile, ray, asfloat(r.z));
}

// The finest level about a place (from the camera); as many as there are where it lies in none.
uint world_level(float3 p, uint levels) {
    uint level = 0;
    [loop] for (; level < levels; level++) {
        float4 mid = asfloat(world_grid.Load4(0x410 + level * 16));
        if (all(abs(p - mid.xyz) <= float3(mid.ww, asfloat(world_grid.Load(0x46c + level * 16))))) break;
    }
    return level;
}
float3 world_spot(float3 p, uint level, uint2 n) {
    float4 mid = asfloat(world_grid.Load4(0x410 + level * 16));
    return ((p - mid.xyz) / float3(mid.ww, asfloat(world_grid.Load(0x46c + level * 16))) * 0.5 + 0.5) * float3(n.xx, n.y) - 0.5;
}
// The levels whose cells are all in the title's table. (It may be of a frame before, with fewer than the grid has now: `title_entries`,
// which every pass that asks the table sets, are its own cells.)
uint world_levels(uint2 n) { return min(min(world_grid.Load(0x72c), 5u), title_entries / max(n.x * n.x * n.y, 1u)); }
uint world_word(int3 c, uint level, uint2 n) {
    // (Both sides of a choice are worked out, and the table is read without a check of its bounds: outside, its first word.)
    bool off = any(c < 0) || any(c >= int3(n.xx, n.y));
    uint at = off ? 0 : uint(c.z + int(n.y) * (c.y + int(n.x) * (c.x + int(n.x * level)))), w = world_cells.Load(min(at, max(title_entries, 1u) - 1) * 4);
    return off ? ~0u : w;
}

groupshared float3 world_ways[64];
groupshared float3 world_starts[64];

// Our rooms' rays, over their records before they are lit: one that goes farther than the title's own ends there (code 4).
[numthreads(64, 1, 1)]
void world_end(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    uint nth = probe_of(gid);
    if (nth >= TITLE_PROBES) return;
    uint at = (nth * 64 + gi) * TITLE_RAY, code = world_hits.Load(at + 36), was;
    float4 a = asfloat(world_hits.Load4(at));
    float3 b = asfloat(world_hits.Load3(at + 16)), from = a.xyz, way = float3(a.w, b.xy);
#ifdef STREET_RAYS
    bool street = code >= 5 && code != 9;
    world_ways[gi] = code == 1 || code == 2 || code == 9 || street ? way : 0;
#else
    world_ways[gi] = code == 1 || code == 2 ? way : 0;
#endif
    world_starts[gi] = from;
    GroupMemoryBarrierWithGroupSync();
    // (The probe's normal: its rays lie evenly about it. With `LARP_SWRT_EVERY` several probes share the 64, each with a start of its own.)
    float3 normal = 0;
    uint rank = 0, alike = 0;
    [loop] for (uint i = 0; i < 64; i++) {
        if (any(world_starts[i] != from)) continue;
        normal += world_ways[i];
        rank += i < gi ? 1 : 0;
        alike++;
    }
    if (dot(normal, normal) < 1e-6) return;
    normal = normalize(normal);
    uint2 n = world_grid.Load2(0x408);
    uint levels = world_levels(n), start = world_level(from, levels);
    if (start >= levels) return;
    // The cells about the probe, asked for as the title's own rays do. (Fewer rays than cells ask in turns.)
    if (alike < 8) rank += world_frame % ((7 + alike) / alike) * alike;
    if (rank < 8) {
        int3 c = int3(floor(world_spot(from, start, n))) + int3(rank >> 2, rank >> 1 & 1, rank & 1);
        if (all(c >= 0) && all(c < int3(n.xx, n.y)) && dot(world_place(start, c) - from, normal) > 0) {
            uint cell = c.z + n.y * (c.y + n.x * (c.x + n.x * start));
            world_marks[cell] = WORLD_MARK;
            world_marks_too[cell] = WORLD_MARK;
            world_count(WORLD_ASKED, 1);
        }
    }
#ifdef STREET_RAYS
    if (code != 1 && code != 2 && code != 5 && code != 6) return;
#else
    if (code != 1 && code != 2) return;
#endif
    float size = asfloat(world_grid.Load(0x41c + start * 16)) / n.x, most = 6.928203 * size;
    // (One that met nothing asks however long the title's would have been: past our tree there is no other answer. One that met something
    // farther than that ends there too, but on the levels whose length our tree does not reach.)
    bool nothing = code == 2 || code == 6;
    if (!nothing && (most >= asfloat(tree.Load(28)) || b.z <= most)) return;
    world_count(FILL_COUNTS + 20, 1);
    // The texel the ray's way lies in: the title takes that one, unmixed.
    uint2 texel = 1 + min(uint2(world_texel(way) * 16), 15u);
    float4 sum = 0;
    // From the probes about the start; where none of them counts, from those about a place farther along.
    [loop] for (uint turn = 0; turn < 2 && sum.w == 0; turn++) {
        float3 p = turn == 0 ? from : from + way * size * 1.7320508, seen_from = turn == 0 ? from + way * size : p;
        uint level = world_level(p, levels);
        if (level >= levels) break;
        float3 spot = world_spot(p, level, n), share = frac(spot);
        [loop] for (i = 0; i < 8; i++) {
            int3 off = int3(i >> 2, i >> 1 & 1, i & 1), c = int3(floor(spot)) + off;
            uint w = world_word(c, level, n), its = w >> 17 & 0xfff, tile = w & 0x1ffff;
            // (A room's ray takes those of rooms: of any, but none without a number.)
#ifdef STREET_RAYS
            // (And one outdoors those of no room.)
            if (w == ~0u || (w >> 29 & 1) != 0 || ((w >> 31) != 0 || its == 0) != street || tile >= 4096) continue;
#else
            if (w == ~0u || (w >> 29 & 5) != 0 || its == 0 || tile >= 4096) continue;
#endif
            float3 x = world_place(level, c), to = x - seen_from, dir = x - p;
            // (Nor one lit before the clock was set to another hour, `world::hour`: the title keeps those as they were.)
            uint lit_in = world_lit(world_name(level, x));
            if (lit_in == 0 || lit_in < world_anew) continue;
            float far = length(to), facing = max(dot(dir, normal) * rsqrt(max(dot(dir, dir), 1e-12)), 0);
            float2 v = world_texel(-to / max(far, 1e-6)) * 16 + 0.5;
            uint2 v0 = min(uint2(v), 16u), corner = uint2(tile & 127, tile >> 7) * 18;
            float2 vp = v - v0;
            float seen = lerp(lerp(float(world_depth[corner + v0] >= far), float(world_depth[corner + v0 + uint2(1, 0)] >= far), vp.x),
                              lerp(float(world_depth[corner + v0 + uint2(0, 1)] >= far), float(world_depth[corner + v0 + 1] >= far), vp.x), vp.y);
            float weight = seen * facing;
            weight = weight < 0.2 ? 25 * weight * weight * weight : weight;
            float3 trio = lerp(1 - share, share, float3(off));
            weight *= trio.x * trio.y * trio.z;
            if (weight <= 0) continue;
            float3 light = un_e5(world_light[corner + texel]);
            sum += float4(light, 1) * weight;
        }
    }
    if (sum.w <= 0) return;
    float3 light = sum.xyz / sum.w;
    world_count(FILL_COUNTS + 24, 1);
    world_count(FILL_COUNTS + 28, uint(min(dot(light, LUMA), 16.0) * 65536 + 0.5));
    world_hits.Store3(at, asuint(light));
#ifdef STREET_RAYS
    world_hits.Store4(at + 24, uint4(asuint(10000.0), 0, 0, street ? 7 : 4));
#else
    world_hits.Store4(at + 24, uint4(asuint(10000.0), 0, 0, 4));
#endif
    world_hits.Store(at + 40, asuint(most));
}

// The volume the title lights smoke, dust and cars' glass by (32 by 16 by 64 places before the camera): where it takes that light from
// our rooms' probes (`LARP_SMOKE_ROOMS`, `crate::screenprobes::smoke`). By the title's rule (`CS_Alpha_Schedule`, `CS_ShadeAlpha`): of the
// eight probes about a place those of a room alone, where there is one; where there is none, the sky or a ray, which finds nothing
// without ray tracing. `world_records` is ours here, a word a place: the frame, whether a room's probe is there (bit 6), and for how
// many frames all of those have held what our rays met. `world_list` is the camera's three rows, as the title's program has them.
static const uint SMOKE_MOST = 32768;
static const uint SMOKE_ROOM = 64, SMOKE_LONG = 32;
[numthreads(64, 1, 1)]
void world_smoke(uint3 id : SV_DispatchThreadID)
{
    uint i = id.x;
    uint3 n = world_grid.Load3(0x3ec);
    if (i >= SMOKE_MOST || any(n == 0) || any(n > 256) || i >= n.x * n.y * n.z) return;
    float3 at = float3(i % n.x, i / n.x % n.y, i / (n.x * n.y)) + 0.5;
    float2 z = asfloat(world_grid.Load2(0x3f8));
    float3 way = float3(at.x / n.x * 2 - 1, 1 - at.y / n.y * 2, 1);
    float3 p = z.x * (exp2(z.y * at.z) - 1) * float3(dot(asfloat(world_list.Load3(0x10)), way), dot(asfloat(world_list.Load3(0x1c)), way), dot(asfloat(world_list.Load3(0x28)), way));
    uint2 wide = world_grid.Load2(0x408);
    uint levels = world_levels(wide), level = world_level(p, levels);
    bool room = false, ours = true;
    if (level < levels) {
        int3 first = int3(floor(world_spot(p, level, wide)));
        [loop] for (uint k = 0; k < 8; k++) {
            int3 c = first + int3(k >> 2, k >> 1 & 1, k & 1);
            uint w = world_word(c, level, wide);
            // (None there, or one inside something; and those of no room.)
            if (w == ~0u || (w >> 29 & 1) != 0 || (w & 0x9ffe0000u) == 0) continue;
            room = true;
            // (Not both in one test: each side of one is read whatever the other says.)
            if ((w & 0x1ffff) >= 4096) ours = false;
            if (!world_ours(world_name(level, world_place(level, c)))) ours = false;
        }
    }
    uint old = world_records.Load(i * 4), since = (world_frame - (old >> 8)) & 0xffffff;
    // (A cut or a load since: what the title keeps from frame to frame is not of here.)
    uint run = since > 2 || (((old >> 8) - world_anew) & 0x800000) != 0 ? 0 : old & 63;
    // (A frame can ask twice.)
    if (since != 0) run = room && ours ? min(run + 1, SMOKE_LONG) : max(run, 8u) - 8;
    world_records.Store(i * 4, world_frame << 8 | (room ? SMOKE_ROOM : 0) | run);
}

// What the reflections' rays that met nothing reflect (`LARP_REFLECTIONS_PROBES`, `crate::screenprobes::mirror`), behind the title's
// program for them and in place of our four passes there: in a room the light of the filled probes about the surface along the mirror
// ray. A root signature of its own; of the names above `world_list` is the camera's rows, `world_args` the exposure's record,
// `world_records` the light around each place of the screen (`crate::ambient`), `world_hits` the marks of `world_open`.
Texture2D<uint> mirror_rays : register(t6, space2);     // a texel's half way between eye and mirror ray, 12 and 12 bits; what kind
Texture2D<float> mirror_deep : register(t7, space2);    // how deep its surface lies
Texture2D<uint2> mirror_rooms : register(t8, space2);   // the stencil
Texture2D<uint> mirror_resolved : register(t9, space2); // the diffuse light there
RWTexture2D<float4> mirror_light : register(u8, space2);
SamplerState mirror_four : register(s0, space2);        // four texels at once
#define mirror_flags value
#define mirror_scale loop_share
#define mirror_hold reach
#define mirror_fill frame_steps
static const uint MIRROR_WATER = 1, MIRROR_WATER_MARKS = 2;     // the see-through surfaces' picture; and the stencil is there
static const uint MIRROR_WIDE = 64, MIRROR_HIGH = 36, MIRROR_SPREAD = 256 + 64 * 36 * 16;

float3 mirror_cell(int2 c) {
    c = clamp(c, 0, int2(MIRROR_WIDE, MIRROR_HIGH) - 1);
    return asfloat(world_records.Load3(MIRROR_SPREAD + (c.y * MIRROR_WIDE + c.x) * 16));
}
// Today's word for a texel (`HOLD` and `CLEAR` of `crate::ambient`, `reflection_fill`), without what the mirror ray sees through an
// opening: the title's light scaled, in a room the surface's own diffuse light in its place, neither brighter than the light around.
float3 mirror_before(float3 light, float2 uv, bool room)
{
    light *= mirror_scale;
    uint2 size;
    mirror_resolved.GetDimensions(size.x, size.y);
    [branch] if (room && mirror_fill > 0 && size.x != 0) {
        float3 own = un_e5(mirror_resolved[min(uint2(uv * size), size - 1)]) * mirror_fill;
        if (all(own < 1e30)) light = own;
    }
    [branch] if (mirror_hold > 0) {
        float mean = asfloat(world_records.Load(8));
        if (mean > 0 && mean < 65504) {
            float2 p = uv * float2(MIRROR_WIDE, MIRROR_HIGH) - 0.5, f = frac(p);
            int2 c = int2(floor(p));
            float near = dot(lerp(lerp(mirror_cell(c), mirror_cell(c + int2(1, 0)), f.x), lerp(mirror_cell(c + int2(0, 1)), mirror_cell(c + 1), f.x), f.y), LUMA);
            if (near > 0 && near < 65504) mean = near;
            float lit = dot(light, LUMA);
            if (lit > mirror_hold * mean) light *= mirror_hold * mean / lit;
        }
    }
    return light;
}
// The light the filled rooms' probes about `from` have along `way`, and in w for how much of what counts there it stands (0 to 1).
// `h`: the surface's way out, as the ray has it. `room`: the surface is marked as a room's.
float4 mirror_probes(float3 from, float3 h, float3 way, bool room)
{
    uint2 n = world_grid.Load2(0x408);
    uint levels = world_levels(n), level = world_level(from, levels);
    if (level >= levels) return 0;
    // (Seen from a little off the surface, on its own side: how far the mirror ray goes is not known, so not from along it, where a wall
    // may lie between.)
    float cell = asfloat(world_grid.Load(0x41c + level * 16)) / n.x;
    float3 seen_from = from + h * (0.25 * cell), spot = world_spot(from, level, n), share = frac(spot), sum = 0;
    float good = 0, all_of = 0;
    // The four texels the way lies between, in a tile with its border.
    float2 t = 1 + world_texel(way) * 16 - 0.5, tf = frac(t);
    // (In the order a gather gives them.)
    float4 parts = float4((1 - tf.x) * tf.y, tf.x * tf.y, tf.x * (1 - tf.y), (1 - tf.x) * (1 - tf.y));
    uint rays[4];
    [unroll] for (uint q = 0; q < 4; q++) {
        // (Whose ray a texel of the border is: `world_away`.)
        uint2 e = uint2(t) + uint2(q == 1 || q == 2, q < 2);
        if (e.x == 0 || e.x == 17) e = uint2(clamp(e.x, 1u, 16u), 17 - e.y);
        if (e.y == 0 || e.y == 17) e = uint2(17 - e.x, clamp(e.y, 1u, 16u));
        rays[q] = (e.y - 1) * 16 + e.x - 1;
    }
    float2 whole;
    world_depth.GetDimensions(whole.x, whole.y);
    [loop] for (uint k = 0; k < 8; k++) {
        int3 off = int3(k >> 2, k >> 1 & 1, k & 1), c = int3(floor(spot)) + off;
        uint w = world_word(c, level, n), tile = w & 0x1ffff;
        if (w == ~0u || (w >> 29 & 1) != 0) continue;
        bool no_room = (w & 0x9ffe0000u) == 0;
        // (Beside a room's own surface those outdoors stand behind its wall; beside any other, in a doorway, they count.)
        if (no_room && room) continue;
        float3 x = world_place(level, c), to = x - seen_from, trio = lerp(1 - share, share, float3(off));
        float weight = trio.x * trio.y * trio.z * max(dot(normalize(x - from), h), 0);
        if (weight < 0.005) continue;
        if (no_room || tile >= 4096) { all_of += weight; continue; }
        if (!world_ours(world_name(level, x))) { all_of += weight; continue; }
        float far = length(to);
        float2 v = world_texel(-to / max(far, 1e-6)) * 16 + 0.5;
        float2 corner = float2(tile & 127, tile >> 7) * 18;
        // (In view by all four of the distances the place lies between: by a part of them a bright room shows through a wall.)
        if (any(world_depth.GatherRed(mirror_four, (corner + min(floor(v), 16) + 1) / whole) < far)) continue;
        all_of += weight;
        uint4 four = world_light.GatherRed(mirror_four, (corner + floor(t) + 1) / whole);
        [unroll] for (q = 0; q < 4; q++) {
            // (Where its ray that way left the tree, what it holds is no light of anything.)
            if ((world_hits.Load(tile * 32 + (rays[q] >> 5) * 4) >> (rays[q] & 31) & 1) != 0) continue;
            sum += weight * parts[q] * un_e5(four[q]);
            good += weight * parts[q];
        }
    }
    return good > 0 && all_of > 1e-4 ? float4(sum / good, good / all_of) : 0;
}
// Whether water there is outdoors (`water_outdoors` of `crate::ambient`).
bool mirror_outdoors(uint2 at, uint2 size)
{
    uint g = mirror_rooms[at].g;
    if ((g & 8) != 0) return false;
    if (!((g & 3) == 1 || (g & 7) == 2 || (g & 0x43) == 0x41)) return true;
    int step = max(int(size.y) / 24, 1);
    int2 most = int2(size) - 1, a = int2(at);
    [unroll] for (int i = 1; i <= 3; i++) {
        int s = step * i;
        if (((mirror_rooms[clamp(a + int2(s, 0), 0, most)].g | mirror_rooms[clamp(a - int2(s, 0), 0, most)].g
            | mirror_rooms[clamp(a + int2(0, s), 0, most)].g | mirror_rooms[clamp(a - int2(0, s), 0, most)].g) & 8) != 0) return false;
    }
    return true;
}

[numthreads(8, 8, 1)]
void world_mirror(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= width || id.y >= height) return;
    uint ray = mirror_rays[id.xy];
    // No ray was sent: nothing there reflects.
    if ((ray & 0x20000000u) != 0) { mirror_light[id.xy] = 0; return; }
    float2 uv = (float2(id.xy) + 0.5) / float2(width, height);
    float4 was = mirror_light[id.xy];
    if (any((asuint(was.rgb) & 0x7f800000u) == 0x7f800000u)) was = 0;
    uint2 size = 0;
    if ((mirror_flags & MIRROR_WATER_MARKS) != 0) mirror_rooms.GetDimensions(size.x, size.y);
    uint2 at = min(uint2(uv * size), max(size, 1u) - 1);
    [branch] if ((mirror_flags & MIRROR_WATER) != 0 && (size.x == 0 || mirror_outdoors(at, size))) { mirror_light[id.xy] = was; return; }
    bool room = size.x != 0 && (mirror_rooms[at].g & stencil_bits) != 0;
    float4 got = 0;
    [branch] if ((ray >> 30) != 1) {
        float3 px = float3(uv.x * 2 - 1, 1 - uv.y * 2, 1);
        float3 from = float3(dot(asfloat(world_list.Load3(0x10)), px), dot(asfloat(world_list.Load3(0x1c)), px), dot(asfloat(world_list.Load3(0x28)), px));
        float2 o = float2(ray & 0xfff, ray >> 12 & 0xfff) * (2.0 / 4095) - 1;
        float3 h = float3(o, 1 - abs(o.x) - abs(o.y));
        float over = saturate(-h.z);
        h.xy += float2(h.x >= 0 ? -over : over, h.y >= 0 ? -over : over);
        h = normalize(h);
        float3 way = normalize(from);
        way -= 2 * dot(way, h) * h;
        got = mirror_probes(from * mirror_deep[id.xy], h, way, room);
        // The probes' picture is over the record's third word (k), the reflections' over its first (c).
        got.rgb *= asfloat(world_args.Load(8)) * asfloat(world_args.Load(4));
        if (!all(got.rgb < 1e30)) got = 0;
    }
    float3 light = got.rgb;
    [branch] if (got.w < 1) light = lerp(mirror_before(was.rgb, uv, room), light, got.w);
    mirror_light[id.xy] = float4(light, was.a);
}
