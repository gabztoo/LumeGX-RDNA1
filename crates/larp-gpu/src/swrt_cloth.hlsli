// The light behind cloth in rooms (`LARP_SWRT_CLOTH_BACK=1` with the title's light, `screenprobes/cloth.rs`; part of `swrt.hlsl`).
// The title sends eight of a probe's 128 rays out of the back of a surface that lets light through (bit 26 of its record), within 45
// degrees of the way straight through, and its gather adds their mean, times what the material lets through, to the surface's light:
// a blind in front of a bright window glows. Our probes' rays all go to the front, and `filter` leaves the front's mean in that word.
// Here the eight go through our tree, the title's program lights what they meet as it does for the rooms' rays, and their mean goes
// over that word, for these probes alone, after it is mixed with that of the marked probes about and of the frames before.
//
// A ray that goes its whole length and meets nothing takes the title's sky, as the title's own does, if it goes upwards, starts well
// inside the tree, and at least three of the probe's eight leave: a wall the tree lacks must not make a curtain glow. All else that
// meets nothing is dark, and so are the probes' other rays: nothing here gives a room's surfaces any sky.
//
// `cloth` (in the place of the rays' words): the counts, the list of probes, then two frames' halves in turns (`cloth_turn`), each
// its frame, what each listed probe had, and which of them stands in a tile.
//
// The buffers here have no end the card knows of, and both sides of a `?:` or an `&&` are worked out whatever the first part says, a
// load among them: so every place in one is held within it where it is made, not by a question about it.
// reach words in cloth_pick, cloth_groups, cloth_walk, cloth_take, cloth_mix: CLOTH_HALVES + 2 * CLOTH_HALF
// reach means in cloth_groups: 24
// reach means in cloth_walk, cloth_take: CLOTH_GROUPS * (64 * TITLE_RAY + 8)
// reach means in cloth_mix: probes * 4
// reach tree in cloth_pick, cloth_walk: tree_bytes
// reach sky in cloth_mix, cloth_pick, cloth_take, cloth_walk: SKY_END
// reach globals in cloth_take: 0x72c
#define cloth words
static const uint CLOTH_MOST = 2048;
static const uint CLOTH_RAYS = 8;
static const uint CLOTH_GROUPS = CLOTH_MOST * CLOTH_RAYS / 64;
static const uint CLOTH_TILES = 32768;
static const uint CLOTH_COUNT = 0, CLOTH_LISTED = 4, CLOTH_FRAMES = 32, CLOTH_SUMS = 40;
static const uint CLOTH_LIST = 64;
static const uint CLOTH_HALVES = CLOTH_LIST + CLOTH_MOST * 4;
static const uint CLOTH_ENTRY = 48;
static const uint CLOTH_HALF = CLOTH_MOST * CLOTH_ENTRY + CLOTH_TILES * 4;
// As many frames at most count in what is kept (the title's filter), and it may be so many frames old.
static const float CLOTH_KEPT = 16;
static const uint CLOTH_AGE = 3;
#define cloth_turn (count & 1u)
uint cloth_entry(uint turn, uint nth) { return CLOTH_HALVES + (turn & 1) * CLOTH_HALF + min(nth, CLOTH_MOST - 1) * CLOTH_ENTRY; }
uint cloth_tile(uint turn, uint tile) { return CLOTH_HALVES + (turn & 1) * CLOTH_HALF + CLOTH_MOST * CLOTH_ENTRY + min(tile, CLOTH_TILES - 1) * 4; }
uint cloth_place(uint nth) { return CLOTH_LIST + min(nth, CLOTH_MOST - 1) * 4; }
// The record of probe `p`, or of the last one.
uint3 cloth_record(uint p) { return records.Load3(min(p, max(probes, 1u) - 1) * 12); }
// The probe at place `nth` of the list.
uint cloth_probe(uint nth) { return min(cloth.Load(cloth_place(nth)), max(probes, 1u) - 1); }
uint cloth_tag(uint frame) { return (frame & 0xfffffu) << 12; }
// Which listed probe stood in a tile in the frame that half is of, or ~0.
uint cloth_found(uint turn, uint tile) {
    uint w = tile < CLOTH_TILES ? cloth.Load(cloth_tile(turn, tile)) : 0;
    return (w & 0xfff) != 0 && (w & ~0xfffu) == cloth_tag(cloth.Load(CLOTH_FRAMES + (turn & 1) * 4)) ? (w & 0xfff) - 1 : ~0u;
}
uint cloth_across(float width) { return (uint(width) + probe_tile - 1) / probe_tile; }
float3 cloth_at(uint3 w) { return position(basis(), int2(w.x & 0x1fff, (w.x >> 13) & 0x1fff), asfloat(w.y), render_size()); }

// Whether light comes through the surface the probe stands on. The title says it of the tile's first probe; those `place` puts beside
// it stand off its plane, so they are asked by the marked ones of the tiles about: in the plane of one, and facing its way.
bool cloth_marked(uint p, uint3 w) {
    if ((w.x >> 26 & 1) != 0) return true;
    if (p < tiles) return false;
    float z = asfloat(w.y);
    float3 x = cloth_at(w), n = unpack_normal(w.z);
    uint across = cloth_across(render_size().x);
    int2 tile = int2(p % tiles % across, p % tiles / across);
    [loop] for (uint i = 0; i < 9; i++) {
        int2 c = tile + int2(i % 3, i / 3) - 1;
        uint q = uint(c.y) * across + uint(c.x);
        if (any(c < 0) || c.x >= int(across) || q >= tiles) continue;
        uint3 v = cloth_record(q);
        if (!(asfloat(v.y) >= 0) || (v.x >> 26 & 1) == 0) continue;
        if (abs(dot(n, cloth_at(v) - x)) < 0.03 * z && dot(n, unpack_normal(v.z)) > 0.9) return true;
    }
    return false;
}

[numthreads(64, 1, 1)]
void cloth_pick(uint3 id : SV_DispatchThreadID)
{
    uint p = id.x, nth;
    if (p >= probes) return;
    uint3 w = cloth_record(p);
    // (Not on what moves: its places are not those of the frame before.)
    if (cache_kind(w) != 2 || !cloth_marked(p, w)) return;
    cloth.InterlockedAdd(CLOTH_COUNT, 1, nth);
    if (nth < CLOTH_MOST) cloth.Store(cloth_place(nth), p);
}
// The two dispatches (`means`): eight probes a group for the rays, 64 for the rest.
[numthreads(1, 1, 1)]
void cloth_groups()
{
    uint n = min(cloth.Load(CLOTH_COUNT), CLOTH_MOST);
    cloth.Store2(CLOTH_COUNT, uint2(0, n));
    cloth.Store(CLOTH_FRAMES + cloth_turn * 4, value);
    means.Store3(0, uint3((n + 7) / 8, 1, 1));
    means.Store3(12, uint3((n + 63) / 64, 1, 1));
}

groupshared float cloth_far[64];
groupshared uint cloth_rooms[64];
// The way of ray `i`: even over the cap within 45 degrees of `n`.
float3 cloth_way(uint p, uint i, float3 n) {
    float2 o = ray_offset(p);
    float c = lerp(1, 0.70710678, (float(i) + o.x) / CLOTH_RAYS), turn = 6.2831853 * frac(i * 0.61803399 + o.y), s = sqrt(max(1 - c * c, 0));
    float3 a = normalize(cross(n, abs(n.z) < 0.9 ? float3(0, 0, 1) : float3(1, 0, 0)));
    return normalize(n * c + (a * cos(turn) + cross(n, a) * sin(turn)) * s);
}
// (The records are those of `title_walk`, in a buffer of their own.)
[WaveSize(32)]
[numthreads(64, 1, 1)]
void cloth_walk(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    if (gid.x >= CLOTH_GROUPS) return;
    uint nth = gid.x * 8 + gi / CLOTH_RAYS, root = tree.Load(0);
    bool on = nth < min(cloth.Load(CLOTH_LISTED), CLOTH_MOST) && root != 0;
    uint p = cloth_probe(nth);
    uint3 w = cloth_record(p);
    float z = asfloat(w.y);
    on = on && z >= 0;
    float3 back = -unpack_normal(w.z), from = cloth_at(w) + back * (0.02 + 0.004 * z), dir = cloth_way(p, gi % CLOTH_RAYS, back), face;
    float most = on ? tree_open(from + tree_shift(), dir) : 0, t = most, reach = asfloat(tree.Load(28));
    bool met = tree_walk(gi, on && most > 0, root, from + tree_shift(), dir, false, t, face);
    if (tree_unknown) most = t;
    uint room = met ? tree.Load(tree_own + 56) & 0x1fff : 0;
    cloth_far[gi] = met && title_numbered(room) ? t : 1e9;
    cloth_rooms[gi] = room;
    GroupMemoryBarrierWithGroupSync();
    if (met && room == NO_ROOM) {
        float nearest = 1e9;
        uint first = gi & ~(CLOTH_RAYS - 1);
        for (uint i = first; i < first + CLOTH_RAYS; i++) if (cloth_far[i] < nearest) { nearest = cloth_far[i]; room = cloth_rooms[i]; }
    }
    // (2: it left the tree, its whole length and from well inside. 3: no answer.)
    bool left = on && tree_left(met, most) && length(from + tree_shift()) <= 0.5 * reach;
    uint surface = 0, at = (gid.x * 64 + gi) * TITLE_RAY;
    [branch] if (met) surface = title_surface(face);
    float way = met ? t + max(dot(from + dir * t, normalize(mul(basis(), float3(0, 0, 1)))), 0) : 0;
    hits.Store4(at, uint4(asuint(from), asuint(dir.x)));
    hits.Store4(at + 16, uint4(asuint(dir.yz), asuint(met ? t : 10000.0), surface));
    hits.Store4(at + 32, uint4((room & 63) | (room >> 6) << 8, met ? 1 : left ? 2 : 3, asuint(way), asuint(sqrt(saturate((t - 0.5) * 4)))));
    if (gi == 0) hits.Store2(CLOTH_GROUPS * 64 * TITLE_RAY + gid.x * 8, uint2(1u << 17, gid.x));
}

// The title's sky along `d` for what starts at `from` (from the camera), in the units the probes' light is kept in: its sky cube, and
// by the frame's constants how much of it counts near the camera and how far that goes, as its program for rays that meet nothing.
float3 cloth_sky(float3 d, float3 from) {
    float3 by = asfloat(uint3(globals.Load(0x71c), globals.Load(0x720), globals.Load(0x728)));
    float much = by.z * lerp(by.x, 1, by.y > 0 ? saturate(length(from) / by.y) : 1);
    return (hygiene & HY_SKY_CUBE) != 0 && much >= 0 && much < 1e4 ? cube_sky(d) * much * asfloat(k_now.Load(4)) : 0;
}

groupshared uint cloth_left[8];
groupshared float3 cloth_got[64];
[numthreads(64, 1, 1)]
void cloth_take(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    if (gid.x >= CLOTH_GROUPS) return;
    uint probe = gi / CLOTH_RAYS, nth = gid.x * 8 + probe, at = (gid.x * 64 + gi) * TITLE_RAY, was;
    if (gi < 8) cloth_left[gi] = 0;
    GroupMemoryBarrierWithGroupSync();
    bool on = nth < min(cloth.Load(CLOTH_LISTED), CLOTH_MOST);
    uint code = hits.Load(at + 36);
    if (code == 2) InterlockedAdd(cloth_left[probe], 1);
    GroupMemoryBarrierWithGroupSync();
    float3 from = asfloat(hits.Load3(at)), dir = asfloat(hits.Load3(at + 12)), light = 0;
    // (What is met within a tenth of a metre is a fold of the same cloth: none of its light, as the title has it.)
    if (code == 1) light = title_light[uint2(gid.x & 127, gid.x >> 7) * 10 + 1 + uint2(gi & 7, gi >> 3)] * asfloat(k_now.Load(8)) * asfloat(k_now.Load(4)) * saturate(10 * (asfloat(hits.Load(at + 24)) - 0.1));
    bool sees = code == 2 && dir.z > 0 && cloth_left[probe] >= 3;
    if (sees) light = cloth_sky(dir, from);
    cloth_got[gi] = all(abs(light) < 1e20) ? max(light, 0) : 0;
    GroupMemoryBarrierWithGroupSync();
    // (For the log: rays, those that met something, that left, that took the sky; probes.)
    [branch] if (on && !uncounted) {
        cloth.InterlockedAdd(CLOTH_SUMS + (code == 1 ? 0 : code == 2 ? 4 : 8), 1, was);
        if (sees) cloth.InterlockedAdd(CLOTH_SUMS + 12, 1, was);
    }
    if (!on || gi % CLOTH_RAYS != 0) return;
    [branch] if (!uncounted) cloth.InterlockedAdd(CLOTH_SUMS + 16, 1, was);
    float3 sum = 0;
    [unroll] for (uint i = 0; i < CLOTH_RAYS; i++) sum += cloth_got[gi + i];
    uint p = cloth_probe(nth), to = cloth_entry(cloth_turn, nth);
    uint3 w = cloth_record(p);
    // (In the scene's units: the exposure is another in the next frame.)
    cloth.Store4(to, uint4(asuint(eye() + cloth_at(w)), w.z));
    cloth.Store4(to + 16, uint4(asuint(sum / CLOTH_RAYS * asfloat(k_now.Load(0))), 0));
    if (p % tiles < CLOTH_TILES) cloth.Store(cloth_tile(cloth_turn, p % tiles), cloth_tag(value) | (nth + 1));
}

// The title's filter mixes what is above 1 by its root: a ray that met something bright counts for less, and flickers less.
float3 cloth_in(float3 c) { return c > 1 ? sqrt(max(c, 0)) : c; }
float3 cloth_out(float3 c) { return c > 1 ? c * c : c; }
// How much a probe at `y` that faces `m` says of one at `x` that faces `n`, `z` away (as `filter`).
float cloth_like(float3 x, float3 n, float z, float3 y, float3 m) {
    float off = dot(n, y - x) / max(z, 0.05);
    return exp2(-FILTER_PLANE * off * off) * saturate((dot(n, m) - 0.8) * (1 / 0.15));
}
// Behind `filter`, which has written the front's mean there.
[numthreads(64, 1, 1)]
void cloth_mix(uint3 id : SV_DispatchThreadID)
{
    uint nth = id.x;
    if (nth >= min(cloth.Load(CLOTH_LISTED), CLOTH_MOST)) return;
    uint p = cloth_probe(nth), own = cloth_entry(cloth_turn, nth);
    uint3 w = cloth_record(p);
    float z = asfloat(w.y), unit = asfloat(k_now.Load(4));
    float3 x = asfloat(cloth.Load3(own)), n = unpack_normal(w.z), sum = cloth_in(asfloat(cloth.Load3(own + 16)) * unit);
    float all_w = 1;
    uint across = cloth_across(render_size().x);
    int2 tile = int2(p % tiles % across, p % tiles / across);
    [loop] for (uint i = 0; i < 25; i++) {
        int2 c = tile + int2(i % 5, i / 5) - 2;
        uint q = uint(c.y) * across + uint(c.x);
        if (any(c < 0) || c.x >= int(across) || q >= tiles) continue;
        uint other = cloth_found(cloth_turn, q);
        if (other >= CLOTH_MOST || other == nth) continue;
        uint at = cloth_entry(cloth_turn, other);
        float much = cloth_like(x, n, z, asfloat(cloth.Load3(at)), unpack_normal(cloth.Load(at + 12)));
        sum += much * cloth_in(asfloat(cloth.Load3(at + 16)) * unit);
        all_w += much;
    }
    float3 now = sum / all_w;
    // The nearest marked probe about the place where this one was in the last frame's view.
    float often = 0;
    View before = last_view();
    uint last = 1 - cloth_turn, age = value - cloth.Load(CLOTH_FRAMES + last * 4);
    [branch] if ((hygiene & HY_RESET) == 0 && before.ok && age >= 1 && age <= CLOTH_AGE) {
        float3 q = project(before.inv, x - eye() + before.moved, before.size);
        if (q.z > 0.01 && all(q.xy > -0.5) && all(q.xy < before.size)) {
            uint wide = cloth_across(before.size.x), had = ~0u;
            int2 there = int2(uint2(max(q.xy, 0)) / probe_tile);
            float nearest = 1e9;
            [loop] for (i = 0; i < 9; i++) {
                int2 c = there + int2(i % 3, i / 3) - 1;
                if (any(c < 0) || c.x >= int(wide) || c.y >= int(cloth_across(before.size.y))) continue;
                uint other = cloth_found(last, uint(c.y) * wide + uint(c.x));
                if (other >= CLOTH_MOST) continue;
                uint at = cloth_entry(last, other);
                float3 y = asfloat(cloth.Load3(at));
                float far = distance(x, y);
                if (far < nearest && cloth_like(x, n, z, y, unpack_normal(cloth.Load(at + 12))) > 0.5) { nearest = far; had = at; }
            }
            if (had != ~0u) {
                float4 kept = asfloat(cloth.Load4(had + 32));
                often = min(kept.w, CLOTH_KEPT - 1);
                if (often > 0) now = lerp(cloth_in(kept.rgb * unit), now, 1 / (often + 1));
            }
        }
    }
    float3 light = cloth_out(now);
    light = all(abs(light) < 1e20) ? max(light, 0) : 0;
    cloth.Store4(own + 32, asuint(float4(light * asfloat(k_now.Load(0)), often + 1)));
    means.Store(p * 4, e5(light));
}
