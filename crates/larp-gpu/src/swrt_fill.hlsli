// The further bounce (`LARP_SWRT_LIGHT=title`, `crate::swrtfill`; part of `swrt.hlsl`): the title's irradiance cache given what its
// own rays would meet. Without ray tracing the title writes "nothing met" for every ray of its cache; behind that program ours
// walks the same rays through our tree and writes the hits in the title's own form, for cells inside rooms alone. The title's
// programs do the rest as ever: they light those hits, filter them, and hand them to the hits of the next rays.
//
// A root signature of its own: the tree at u7 and `unused3` as in the rays' pass, the title's buffers in space 1.
ByteAddressBuffer fill_list : register(t0, space1);     // the title's list: a cell (level in bits 29 to 31) and its tile; reach: FILL_MOST * 8
ByteAddressBuffer fill_grid : register(t1, space1);     // the frame's constants: the cache's grid, the camera's place at 944; reach: 0x734
ByteAddressBuffer fill_args : register(t3, space1);     // the title's dispatch: two groups a probe; reach: 4
ByteAddressBuffer fill_hits : register(t4, space1);     // our rooms' rays (`hits` of `swrt_title.hlsli`), for the marks; reach: TITLE_COUNTS
RWByteAddressBuffer fill_records : register(u0, space1);// six bytes a ray, by tile; reach: title_entries * 384
RWByteAddressBuffer fill_counts : register(u1, space1); // the hits of each tile; reach: title_entries * 4
RWByteAddressBuffer fill_own : register(u2, space1);    // ours: `FILL_*`; reach: FILL_ROWS + FILL_MOST * 12
RWByteAddressBuffer fill_told : register(u3, space1);   // the cache's own constants; reach: 0x58
RWByteAddressBuffer fill_rooms : register(u4, space1);  // how many hits of a tile have a room; reach: title_entries * 4
RWByteAddressBuffer fill_nearest : register(u5, space1);// the nearest of those: half its distance's bits above its room; reach: title_entries * 4
RWBuffer<uint> fill_marks : register(u6, space1);       // a byte a cell: 64 = asked for in this frame
RWTexture2D<float> fill_far : register(u7, space1);     // the distances, tiles of ten with their border

// (The harmonics of a cell's light, there.)
// reach fill_records in fill_sum: title_entries * 56
// reach tree in fill_walk: tree_bytes
static const uint FILL_MOST = 1024;     // probes a frame
static const uint FILL_COUNTS = 0;      // 48 words of counts, of which the ninth is the probes of this frame
static const uint FILL_PROBES = 32;
static const uint FILL_LIGHT = 64;      // cells whose light is summed, the sum, then how many by doublings of it
static const uint FILL_ROWS = 192;      // three words a probe: tile, hits with a room (then bit 31: told), the nearest
#ifdef STREET_RAYS
static const uint FILL_OUTDOORS = 48;   // cells outdoors, their hits, their rays that met the sky
#endif
// `LARP_SWRT_DAYLIGHT` (`swrt_sun.hlsli`), told in the low bits beside the tree's bytes: the bytes for the sun in the title's cells are
// ours; and a room's ray that goes up, over the tree's whole length, meets nothing and starts well inside the tree has met the sky.
#define sun_ours ((unused3 & 1u) != 0 && tree.Load(SUN_THERE) == 1)
#define sky_above ((unused3 & 2u) != 0)
// `LARP_SWRT_DAYLIGHT_CLOTH=1`: cloth with the sun behind it is lit from there too. The title's record says so of it in bit 1, which
// ours never has; and it says that a good third of the light goes through (bits 3 to 5: 2), of which the title's program then takes
// too much, so 1 there; and its normal is on either side by chance. Ours is turned round in every other of a cell's rays, as the
// squares of a chessboard over its ways: so whatever part of them ends on cloth has both sides alike, in every cell and for every wall.
// For the cache and the world probes alone, by day, and with the sun ours.
#define cloth_behind ((unused3 & 4u) != 0 && sun_ours && tree.Load(DAY_THERE) == 1)
// (`place`: the cell's middle in the world, for its neighbours begin with the other side; `wide`: rays in a row.)
uint cloth_lit(uint surface, float3 face, float3 place, uint ray, uint wide) {
    if ((surface & 0x80000039u) != 0x80000010u) return surface;
    int3 c = int3(floor(place * 8 + 0.5)) >> 3;
    return surface & 0xffff0000u | title_normal(((ray % wide + ray / wide + uint(c.x + c.y + c.z)) & 1) != 0 ? -face : face) | 1u << 3 | 2u;
}
// `LARP_SWRT_INSIDE=1`: what lies inside a wall is known by the backs its rays meet, as the title knows it: its own rays count them in
// the higher digits of a cell's hits, and its program marks a cell with enough of them as inside, which then has no light and no room
// until its rays go out again, a second or so later, and it is judged anew. (The title takes one in sixteen or eight; ours are not to the millimetre where its things are, so a quarter.)
#define inside_known ((unused3 & 8u) != 0)
static const float SKY_LEAST = 0;       // how far up, of 1
// Outdoors a ray that left the tree is taken for the sky's from so steep on. A lower one meets something farther off than the tree knows: a
// world probe has no answer for it, and a cell of the cache, for which the title has no word that says so, takes something black at the
// end of what the tree knows (`far_wall`): it brings no light that nobody traced, and no sky under a street's roofs.
// That is the night's: what is missing then is a lit front, and the sky gives nothing. By day the low sky is half of a street's light and
// what stands farther off hardly any, so there the sky begins at the level. In between it goes by how far it is night, by the sky's own
// light (`street_night`): each ray changes over at its own moment, and the light does not step at dusk.
static const float SKY_STEEP = 0.5;
#ifdef STREET_RAYS
float sky_steep() { return SKY_STEEP * saturate(asfloat(tree.Load(STREET_NIGHT))); }
#else
float sky_steep() { return SKY_STEEP; }
#endif
static const uint FILL_SKY = 60;        // those rays, for the log
bool sky_from(float3 from) { float most = asfloat(tree.Load(28)) * 0.5; return sky_above && dot(from, from) < most * most; }
// The entries the title's buffers have (`C_ENTRIES` in `places.rs`): a tile past them is no place of theirs.
#define title_entries (unused5 & 0x7fffffffu)
// `LARP_SWRT_OUTDOORS=1`: outdoors by day as by night, whatever else runs in the frame. Told with each of these passes.
#define outdoors_filled ((unused5 >> 31) != 0 || asfloat(tree.Load(STREET_NIGHT)) > 0)
// Nothing is counted for the log in this frame (`uncounted`).
#define fill_uncounted ((unused3 & 16u) != 0)
static const uint FILL_K = 0x00c083c5, FILL_C = 0x3c6ef35f;

groupshared uint2 fill_words[64];
groupshared float fill_away[64];
groupshared uint fill_said[64];         // room, bit 16 met, bit 17 no answer, bit 18 it goes up, bit 19 a wall's back

uint mad24(uint a, uint b, uint c) { return (a & 0xffffff) * (b & 0xffffff) + c; }
// The middle of a cell, from the camera, as the title reckons it.
float3 fill_place(uint cell, out uint level) {
    level = cell >> 29;
    uint2 n = fill_grid.Load2(0x58c);
    uint at = cell & 0x0fffffff;
    uint3 c = uint3(at / (n.x * n.y), at / n.y % n.x, at % n.y);
    float4 mid = asfloat(fill_grid.Load4(0x594 + level * 16));
    float high = asfloat(fill_grid.Load(0x5f0 + level * 16));
    return mid.xyz + float3(mid.ww, high) * ((c + 0.5) / float3(n.xx, n.y) * 2 - 1);
}
// The way of a probe's ray: its texel, moved by a number made of the cell's place in the world. The title's program for the light
// works the same out again, so it has to be the same to the bit.
float3 fill_way(float3 at, uint lane) {
    float3 less = -asfloat(fill_grid.Load3(944));
    // (Of the floats' own bits.)
    precise float3 whole = floor((at - 0.25) - less);
    uint3 h = FILL_C + (asuint(whole) & 0xffffff) * FILL_K;
    uint a = mad24(lane, FILL_K, FILL_C);
    uint x = mad24(h.y, a, h.x), y = mad24(x, h.z, h.y), z = mad24(x, y, h.z), w = mad24(y, z, a);
    y ^= y >> 12;
    x = mad24(y, w >> 12 ^ w, x >> 12 ^ x);
    y = mad24(x, z >> 12 ^ z, y);
    float2 moved = (float2(uint2(x, y) & 0xffffff) / 16777216.0 - 0.5) * asfloat(fill_told.Load(8));
    float2 p = (float2(lane & 7, lane >> 3) + 0.5 + moved) * 0.25 - 1;
    float d = 1 - abs(p.x) - abs(p.y), r = 1 - abs(d);
    float turn = r > 0 ? 0.7853982 * ((abs(p.y) - abs(p.x)) / r + 1) : 0, k = r * sqrt(2 - r * r);
    return float3((p.x < 0 ? -1 : 1) * abs(cos(turn)) * k, (p.y < 0 ? -1 : 1) * abs(sin(turn)) * k, (d < 0 ? -1 : 1) * abs(1 - r * r));
}
bool fill_numbered(uint room) { return room != 0 && room < 0x1ffd; }
#ifdef STREET_RAYS
uint far_wall(float3 way) { return 0x80000000u | title_normal(way.z < -0.1 ? float3(0, 0, 1) : normalize(float3(-way.xy, 1e-3))); }
bool far_low(uint said) { return (said >> 16 & 3) == 0 && (said >> 20 & 1) != 0; }
uint2 open_or(uint said, uint2 word, float3 way) {
    if ((said >> 16 & 3) == 0) return far_low(said) ? uint2(far_wall(way), 0) : uint2(0xffff0000u, 0);
    return uint2(word.x, fill_numbered(word.y) ? word.y : 0);
}
#endif

// The cells round `at`, a quarter of a metre before a hit, that a ray came to along `way`: the one of the eight that lies most to where it came from is asked
// for, as the title's own rays do.
void fill_mark(float3 at, float3 way) {
    uint2 n = fill_grid.Load2(0x58c);
    uint levels = fill_grid.Load(0x730);
    float3 g = 0;
    uint level = 0;
    [loop] for (; level < min(levels, 5u); level++) {
        float4 mid = asfloat(fill_grid.Load4(0x594 + level * 16));
        g = (at - mid.xyz) / float3(mid.ww, asfloat(fill_grid.Load(0x5f0 + level * 16)));
        if (all(abs(g) < 1)) break;
    }
    if (level >= min(levels, 5u)) return;
    float3 size = float3(n.xx, n.y);
    g = (g * 0.5 + 0.5) * size - 0.5;
    int3 low = int3(floor(g));
    float best = 0;
    int cell = -1;
    [loop] for (uint k = 0; k < 8; k++) {
        int3 c = low + int3(k >> 2, k >> 1 & 1, k & 1);
        if (any(c < 0) || any(c >= int3(size))) continue;
        float3 to = float3(c) - g;
        float along = dot(to, -way) * rsqrt(max(dot(to, to), 1e-8));
        if (along > best) { best = along; cell = c.z + int(n.y) * (c.y + int(n.x) * (c.x + int(n.x * level))); }
    }
    if (cell >= 0) fill_marks[cell] = 64;
}
void fill_count(uint at, uint n) {
    uint was;
    [branch] if (!fill_uncounted) fill_own.InterlockedAdd(at, n, was);
}
[WaveSize(32)]
[numthreads(64, 1, 1)]
void fill_walk(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    uint nth = gid.x, probes_now = min(fill_args.Load(0) / 2, FILL_MOST);
    bool on = nth < probes_now;
    // (Read whatever `on` says, so at a place that is there: a root view has no end.)
    uint2 item = fill_list.Load2((on ? nth : 0) * 8);
    bool out_of = on && (item.y & 0x7fff) >= title_entries;
    if (out_of && gi == 0) {
        fill_own.Store3(FILL_ROWS + nth * 12, 0);
        if (nth == 0) fill_own.Store(FILL_PROBES, probes_now);
    }
    on = on && !out_of;
    item = on ? item : 0;
    uint level, tile = item.y & 0x7fff, root = tree.Load(0);
    float3 at = fill_place(item.x, level), way = fill_way(at, gi), face;
    // From the tree's camera: the title's places are from this frame's.
    float3 shift = asfloat(fill_grid.Load3(944)) - asfloat(tree.Load3(16)), from = at + shift;
    float most = on && root != 0 ? tree_open(from, way) : 0, t = most;
    tree_still = true;
    tree_mask = RAYS_WORLD;
    bool met = tree_walk(gi, most > 0, root, from, way, false, t, face);
    if (tree_unknown) most = t;
    met = tree_beyond(gi, met, from, shift, way, most, t, face);
    uint room = met ? tree.Load(tree_own + 56) & 0x1fff : 0;
    uint surface = met ? title_surface(face) : 0;
    [branch] if (cloth_behind) surface = cloth_lit(surface, face, at + asfloat(fill_grid.Load3(944)), gi, 8);
    fill_words[gi] = uint2(surface, room);
    fill_away[gi] = met ? t : max(most, 0.05);
    fill_said[gi] = room | (met ? 1u << 16 : 0) | (!met && !tree_left(met, most) ? 1u << 17 : 0) | (way.z > SKY_LEAST ? 1u << 18 : 0) | (met && title_from_within ? 1u << 19 : 0) | (way.z <= sky_steep() ? 1u << 20 : 0);
    GroupMemoryBarrierWithGroupSync();
    uint hits_all = 0, rooms = 0, unknown = 0, nearest = ~0u, skies = 0, backs = 0, walls = 0;
    [loop] for (uint i = 0; i < 64; i++) {
        uint s = fill_said[i];
        hits_all += s >> 16 & 1;
        unknown += s >> 17 & 1;
        backs += s >> 19 & 1;
        skies += (s >> 16 & 7) == 4 ? 1 : 0;
#ifdef STREET_RAYS
        walls += far_low(s) ? 1 : 0;
#endif
        if ((s >> 16 & 1) != 0 && fill_numbered(s & 0x1fff)) {
            rooms++;
            nearest = min(nearest, f32tof16(fill_away[i]) << 16 | (s & 0x1fff));
        }
    }
    // Only a cell of a room, by the title's own rule (more than 31 of its 64 rays end on things of rooms), and only where the tree is
    // whole. Every other one keeps what the title wrote: a ray that leaves the tree outdoors has met the sky. Inside it is dark.
    bool walled = on && inside_known && backs >= 16 && unknown <= 8, inside = on && rooms > 31 && unknown <= 8 && !walled, sky = inside && sky_from(from);
#ifdef STREET_RAYS
    // By night one outdoors too, where the tree reaches as far as the title's own world probes are filled. (Of its room nothing is told.)
    bool outdoors = on && !walled && rooms <= 31 && unknown <= 8 && outdoors_filled && length(at) < asfloat(tree.Load(12));
#endif
    if (gi == 0 && on) {
        fill_own.Store3(FILL_ROWS + nth * 12, uint3(tile, inside ? rooms : 0, nearest));
        uint was;
#ifdef STREET_RAYS
        if (outdoors) {
            fill_count(FILL_OUTDOORS, 1);
            fill_count(FILL_OUTDOORS + 4, hits_all);
            fill_count(FILL_OUTDOORS + 8, 64 - hits_all - unknown);
            fill_counts.InterlockedAdd(tile * 4, hits_all + walls, was);
        }
#endif
        fill_count(FILL_COUNTS, 1);
        // (128: the higher digit in the title's count.)
        if (walled) fill_counts.InterlockedAdd(tile * 4, backs * 128 + hits_all - backs, was);
        else if (inside) {
            fill_count(FILL_COUNTS + 4, 1);
            fill_count(FILL_COUNTS + 8, hits_all);
            fill_count(FILL_COUNTS + 12, 64 - hits_all - unknown);
            fill_counts.InterlockedAdd(tile * 4, hits_all, was);
            if (sky) fill_count(FILL_SKY, skies);
            // Where those are whose rays leave: far from the tree's middle, more than a quarter of a cell's, on the grid's coarser levels.
            uint left_it = 64 - hits_all - unknown;
            if (dot(from, from) > 16.0 * 16.0) {
                fill_count(FILL_COUNTS + 20, 1);
                fill_count(FILL_COUNTS + 24, left_it);
            }
            if (left_it > 16) {
                fill_count(FILL_COUNTS + 28, 1);
                fill_count(FILL_COUNTS + 36, left_it);
            }
            if (level > 0) {
                fill_count(FILL_COUNTS + 40, 1);
                fill_count(FILL_COUNTS + 44, left_it);
            }
        } else if (rooms > 31) fill_count(FILL_COUNTS + 16, 1);
        if (nth == 0) {
            fill_own.Store(FILL_PROBES, probes_now);
            // The sun at a hit from the cascades: the title's bit for it says "lit" everywhere without its sun ray. Where those are ours
            // it takes them.
            if (sun_ours) fill_told.InterlockedOr(0x54, 1u << 28, was);
            else fill_told.InterlockedAnd(0x54, ~(1u << 28), was);
        }
    }
#ifdef STREET_RAYS
    if (!inside && !outdoors) return;
#else
    if (!inside) return;
#endif
    // (What this cell's hits will ask in their turn.)
    if (met) fill_mark(at + way * (t - 0.25), way);
    // Two rays are three words. (What stands in no known room takes the cell's.)
    [branch] if ((gi & 1) == 0) {
        uint2 a = fill_words[gi], b = fill_words[gi + 1];
#ifdef STREET_RAYS
        if (outdoors) {
            // What leaves the tree steeply has met the sky, as the title's own record of such a ray says it; a thing in no known room stands outdoors.
            a = open_or(fill_said[gi], a, fill_way(at, gi));
            b = open_or(fill_said[gi + 1], b, fill_way(at, gi + 1));
        }
#endif
        // (As the title's own record of a ray that met nothing: its program then takes its sky that way.)
        if (sky && (fill_said[gi] >> 16 & 7) == 4) a = uint2(0xffff0000u, 0);
        if (sky && (fill_said[gi + 1] >> 16 & 7) == 4) b = uint2(0xffff0000u, 0);
        a.y = a.y == NO_ROOM ? nearest & 0x1fff : a.y;
        b.y = b.y == NO_ROOM ? nearest & 0x1fff : b.y;
        uint2 r = uint2((a.y & 63) | a.y >> 6 << 8, (b.y & 63) | b.y >> 6 << 8);
        fill_records.Store3(tile * 384 + gi * 6, uint3(a.x, r.x | b.x << 16, b.x >> 16 | r.y << 16));
    }
    uint2 c = uint2(gi & 7, gi >> 3), corner = uint2(tile & 127, tile >> 7) * 10;
    float away = fill_away[gi];
#ifdef STREET_RAYS
    if (outdoors && (fill_said[gi] >> 16 & 3) == 0 && !far_low(fill_said[gi])) away = 10000;
#endif
    if (sky && (fill_said[gi] >> 16 & 7) == 4) away = 10000;
    fill_far[corner + 1 + c] = away;
    // The border: the edge's texels, the other way round.
    bool left = c.x == 0, right = c.x == 7, top = c.y == 0, low = c.y == 7;
    if (left || right) fill_far[corner + uint2(left ? 0 : 9, 8 - c.y)] = away;
    if (top || low) fill_far[corner + uint2(8 - c.x, top ? 0 : 9)] = away;
    if ((left || right) && (top || low)) fill_far[corner + uint2(left ? 9 : 0, top ? 9 : 0)] = away;
}

// Before the title gives each cell its room: how many of its hits have one, and the nearest's, as its materials would have.
[numthreads(64, 1, 1)]
void fill_vote(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= min(fill_own.Load(FILL_PROBES), FILL_MOST)) return;
    uint3 row = fill_own.Load3(FILL_ROWS + id.x * 12);
    if (row.y == 0 || row.y >> 31 != 0 || row.x >= title_entries) return;
    // (Told once: in a frame without rays the title's cells get nothing of these.)
    fill_own.Store(FILL_ROWS + id.x * 12 + 4, 1u << 31);
    uint was;
    fill_rooms.InterlockedAdd(row.x * 4, row.y, was);
    fill_nearest.InterlockedMin(row.x * 4, row.z, was);
}

// For the log: the mean light of the cells filled in this frame, from the first of the harmonics the title has just made of it (28 halves
// a tile, here in the records' place), in the units of its own picture.
[numthreads(64, 1, 1)]
void fill_sum(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= min(fill_own.Load(FILL_PROBES), FILL_MOST)) return;
    uint2 row = fill_own.Load2(FILL_ROWS + id.x * 12);
    if (row.y != 1u << 31 || row.x >= title_entries) return;
    fill_own.Store(FILL_ROWS + id.x * 12 + 4, 0);
    uint2 h = fill_records.Load2(row.x * 56);
    float l = max(dot(f16tof32(uint3(h.x, h.x >> 16, h.y)), LUMA) / 3.5449077, 0);
    uint was;
    fill_own.InterlockedAdd(FILL_LIGHT, 1, was);
    fill_own.InterlockedAdd(FILL_LIGHT + 4, uint(min(l, 16.0) * 65536 + 0.5), was);
    // (Thirty steps of a doubling each from 2^-20 on; darker ones in the first.)
    fill_own.InterlockedAdd(FILL_LIGHT + 8 + 4 * uint(clamp(floor(log2(max(l, 1e-9))) + 20, 0, 29)), 1, was);
}

// The cells our rooms' hits will ask.
[WaveSize(32)]
[numthreads(64, 1, 1)]
void fill_ask(uint3 id : SV_DispatchThreadID, uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    uint nth = probe_of(gid);
    if (nth >= TITLE_PROBES) return;
    uint at = (nth * 64 + gi) * TITLE_RAY;
#ifdef STREET_RAYS
    uint code = fill_hits.Load(at + 36);
    if (code != 1 && code != 5) return;
#else
    if (fill_hits.Load(at + 36) != 1) return;
#endif
    float4 a = asfloat(fill_hits.Load4(at));
    float3 b = asfloat(fill_hits.Load3(at + 16)), way = float3(a.w, b.xy);
    fill_mark(a.xyz + way * (b.z - 0.25), way);
}
