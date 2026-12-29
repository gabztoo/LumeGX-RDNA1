// Every probe's own rays in every frame (`LARP_SWRT_EVERY`, `crate::swrtevery`; part of `swrt.hlsl`), on the ground, on people, cars and in
// rooms, by day and by night: as the title's own trace gives them. Nothing has to be known of a place before, and nothing kept there is
// read. Each ray walks our tree; one that meets nothing there is looked for in the picture; what the tree gave is lit by the title's own
// program, as in `swrt_title.hlsli`, whose records these are.
//
// `count` (its low byte) says how many rays a probe has, 64, 32, 16, 8 or 4: so many probes share a tile of 64, rooms' and the others' apart, for the title's list says of
// a tile whether it is in a room. The probes are those of the trace's own lists: rooms' from the front, the others from the end.
// Of the 64 parts of its half sphere a probe asks one in each block of them, another in each frame; the block has the light of its ray, as the
// title's own program for its rays gives a part without one that of the nearest.
// reach words in every_args: 12
// reach means in every_walk, every_take, every_keep: TITLE_COUNTS + 32 * 4
// reach globals in every_walk: (count & 128) != 0 ? 0x734 : 956
// reach tree in every_args, every_walk, every_take: tree_bytes
// reach sky in every_args, every_walk, every_take, every_keep: SKY_END
// reach words in every_walk, every_take, every_keep: probes * 512
// reach flags in every_take: probes * 2
uint every_rooms() { return min(sky.Load(LISTS_AT + KIND_ROOM * 4), LISTED); }
uint every_others() { return min(sky.Load(LISTS_AT + KIND_STREET * 4) + sky.Load(LISTS_AT + KIND_NIGHT * 4), LISTED); }
uint every_count() { return clamp(count & 127u, 4u, 64u); }
// The tiles go in turns of `TITLE_PROBES`, each lit before the next is walked: the turn is in the bits above.
uint every_before() { return (count >> 8) * TITLE_PROBES; }
uint every_tiles(uint n) { return (n * every_count() + 63) / 64; }
uint every_all() { return every_tiles(every_rooms()) + every_tiles(every_others()); }
// The probe of a lane, `probes` for none; `outdoors`: its tile is of those in no room.
uint every_probe(uint tile, uint gi, out bool outdoors) {
    uint each = 64 / every_count(), rooms = every_rooms(), first = every_tiles(rooms);
    tile += every_before();
    outdoors = tile >= first;
    uint nth = (outdoors ? tile - first : tile) * each + gi / every_count();
    if (probes > LISTED || nth >= (outdoors ? every_others() : rooms)) return probes;
    return min(sky.Load(LIST_AT + (outdoors ? probes - 1 - nth : nth) * 4), probes - 1);
}
// A block's size in parts.
uint2 every_block() { uint c = every_count(); return uint2(c >= 64 ? 1 : c >= 16 ? 2 : 4, c >= 32 ? 1 : c >= 8 ? 2 : 4); }
uint2 every_first(uint k) { uint2 b = every_block(); uint row = 8 / b.x; return uint2(k % row, k / row) * b; }
// Where in its block a ray is drawn, in parts of the half sphere.
float2 every_place(uint p, uint k) {
    uint2 b = every_block();
    uint seed = p * 64 + k, nth = (value * 5 + (seed * 2654435761u >> 20)) % (b.x * b.y);
    return float2(nth % b.x, nth / b.x) + ray_offset(seed);
}
float3 every_way(uint p, uint k, float3 n) { return texel_direction_at(float2(every_first(k)) + every_place(p, k), n); }

// How far a ray goes by the title's rule: twice the diagonal of a cell of its world probes about the start, where those hold light about the
// probe (bit 29 of its record); they answer for what is behind (`world_end`). Without them (bit 7 of `count` is not set) as far as the tree.
float every_length(float3 from, uint w) {
    float far = 1e9;
    [branch] if ((count & 128u) != 0 && (w >> 29 & 1) != 0) {
        uint n = max(globals.Load(0x408), 1u), levels = min(globals.Load(0x72c), 5u);
        [loop] for (uint i = 0; i < levels; i++) {
            float4 mid = asfloat(globals.Load4(0x410 + i * 16));
            if (all(abs(from - mid.xyz) <= float3(mid.ww, asfloat(globals.Load(0x46c + i * 16))))) { far = 6.928203 * mid.w / n; break; }
        }
    }
    return far;
}

[numthreads(1, 1, 1)]
void every_args()
{
    // What the street's and the rooms' picks say of the hour, which do not run then: the passes that fill the title's world probes and its
    // cache read it, in this frame behind here and in the next one.
    if ((count >> 8) == 0) {
        tree.Store(STREET_NIGHT, asuint(kept_night()));
        tree.Store(DAY_THERE, kept_night() > 0 ? 0 : 1);
    }
    words.Store3(0, uint3(min(max(every_all(), every_before()) - every_before(), TITLE_PROBES), 1, 1));
}

// What stands on screen where the ray comes by, no farther than `known`, as the trace marches it, with the light it had in the last picture less our own that came round.
bool every_on_screen(float3 origin, float3 dir, float3x3 r, float3x3 inv, float2 size, View before, float known, out float3 light, out float met_at) {
    light = 0;
    met_at = FAR_T;
    float ratio = asfloat(k_before.Load(0)) * asfloat(k_now.Load(4)), last = 0;
    if (have_history == 0 || !(ratio > 1.0 / 256 && ratio < 256)) return false;
    [loop] for (uint i = 1; i <= steps; i++) {
        float f = float(i) / steps, t = reach * f * f + 0.03;
        if (t > known) return false;
        float3 q = project_on(inv, origin + dir * t, size);
        if (q.z <= 0.05 || any(q.xy < 0) || any(q.xy > size - PIXEL_LAST)) return false;
        float d = depth[int2(q.xy)];
        if (d > 0) {
            float zs = lin_depth(d), thick = max(0.15, (t - last) * 1.5 + 0.02 * zs);
            if (q.z > zs + 0.01 && q.z < zs + thick && !figure_at(int2(q.xy))) {
                float4 kept;
                int2 kt = kept_texel(int2(q.xy), d, zs, r, size, before, kept);
                if (kt.x < 0) return false;
                light = scrubbed(kept_light(kept.rgb, kt, albedo[int2(q.xy)].rgb, loop_share) * ratio);
                met_at = t;
                return true;
            }
        }
        last = t;
    }
    return false;
}

// The words of a ray's end: 1 to 8 as `title_walk` has them; 9 and 10, in a room and outside, one the picture had: its light, as the
// probes hold it, in the place of the surface, for the start is asked for by others (`world_end`). 3 and 8 are unfinished: the tree is not
// whole there, or does not know (`tree_unknown`). That is no miss, and nothing behind it is looked for in the picture.
[WaveSize(32)]
[numthreads(64, 1, 1)]
void every_walk(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    uint nth = probe_of(gid);
    if (nth >= TITLE_PROBES) return;
    bool outdoors;
    uint p = every_probe(nth, gi, outdoors);
    bool active = p < probes;
    uint3 w = records.Load3((active ? p : 0) * 12);
    float z = asfloat(w.y);
    uint root = tree.Load(0);
    active = active && z >= 0;
    int2 pixel = int2(w.x & 0x1fff, (w.x >> 13) & 0x1fff);
    float2 size = render_size();
    float3x3 r = basis();
    float3 n = unpack_normal(w.z), face;
    float3 from = position(r, pixel, z, size) + n * (0.02 + 0.004 * z), dir = every_way(p, gi % every_count(), n);
    float known = root != 0 ? tree_open(from + tree_shift(), dir) : 0, asked = every_length(from, w.x), most = min(known, asked), t = most;
    tree_of_person = active && has_stencil != 0 && moves_of(stencil[clamp(pixel, 0, int2(size) - 1)].g);
    bool met = tree_walk(gi, active && most > 0, root, from + tree_shift(), dir, false, t, face), unknown = tree_unknown;
    uint room = met ? tree.Load(tree_own + 56) & 0x1fff : 0;
    title_far[gi] = met && title_numbered(room) ? t : 1e9;
    title_rooms[gi] = room;
    GroupMemoryBarrierWithGroupSync();
    if (outdoors && room >= NO_ROOM) room = 0;
    bool none = met && (room == NO_ROOM || room == 0);
    if (met && room == NO_ROOM) {
        float nearest = 1e9;
        uint begins = gi / every_count() * every_count();
        for (uint i = begins; i < begins + every_count(); i++) if (title_far[i] < nearest) { nearest = title_far[i]; room = title_rooms[i]; }
    }
    // (It left what the tree knows, or starts outside of it: then what is there is for the world probes to say, as at the end of a short way.)
    bool outside = known <= 0 && asfloat(tree.Load(12)) >= asfloat(tree.Load(28));
    bool left = active && !met && !unknown && root != 0 && (asked <= known || outside || tree_left(met, most)), seen = false;
    float3 light = 0;
    float seen_at = FAR_T;
    [branch] if (active && !met) seen = every_on_screen(from, dir, r, frame_inverse(), size, frame_view(), left && asked > known ? FAR_T : t, light, seen_at);
    uint surface = met ? title_surface(face) : seen ? e5(light) : 0, at = (nth * 64 + gi) * TITLE_RAY;
    // (Without an answer: how far it is known that nothing stands in its way, where another's answer goes on.)
    float way = !met ? t : t + max(dot(from + dir * t, normalize(mul(r, float3(0, 0, 1)))), 0);
    uint code = seen ? 9 : met ? 1 : left ? 2 : 3;
    if (outdoors) code += seen ? 1 : met ? 4 : left ? 4 : 5;
    // (A lane without a probe has a record too: a miss.)
    hits.Store4(at, uint4(asuint(from), asuint(dir.x)));
    hits.Store4(at + 16, uint4(asuint(dir.yz), asuint(met ? t : 10000.0), surface));
    hits.Store4(at + 32, uint4((room & 63) | (room >> 6) << 8, active ? code : 0, asuint(seen ? seen_at : way), asuint(sqrt(saturate((t - 0.5) * 4)))));
    if (gi == 0) hits.Store2(TITLE_LIST + nth * 8, uint2(outdoors ? 0 : 1u << 17, nth));
    title_count(0, active);
    title_count(1, met);
    title_count(2, left);
    title_count(3, active && !met && !left);
    title_count(TITLE_STREET, active && outdoors);
    title_count(TITLE_STREET + 1, outdoors && left);
    title_count_always(4, active && !outdoors && gi % every_count() == 0);
    title_count(5, none);
    title_count(7, none && title_numbered(room));
}

groupshared float4 every_light[64];
groupshared float every_far[64];
groupshared float3 every_ways[64];
// What a lane's ray brought home, in the unit of the probes' own light (w: 1; all 0 where it has no answer), and how far it went.
float4 every_answer(uint nth, uint gi, uint p, out float far) {
    uint at = (nth * 64 + gi) * TITLE_RAY, answer = p < probes ? hits.Load(at + 36) : 0;
    bool met = answer == 1 || answer == 5, world = answer == 4 || answer == 7, seen = answer == 9 || answer == 10;
    float3 light = met ? title_light[uint2(nth & 127, nth >> 7) * 10 + 1 + uint2(gi & 7, gi >> 3)] : seen ? un_e5(hits.Load(at + 28)) : world ? asfloat(hits.Load3(at)) : 0;
    if (!seen) light *= asfloat(k_now.Load(8)) * asfloat(k_now.Load(4));
    bool has = (met || world || seen) && all(abs(light) < 1e20);
    far = met ? max(asfloat(hits.Load(at + 24)), 0.03) : world || seen ? clamp(asfloat(hits.Load(at + 40)), 0.03, FAR_T) : FAR_T;
    title_count(6, met && dot(light, LUMA) > 0);
    title_count(TITLE_WORLD, world);
    title_count(TITLE_DARK, met && !(dot(light, LUMA) > 0));
    if (gi == 0 && nth + every_before() == 0) {
        uint before;
        hits.InterlockedMax(TITLE_COUNTS + TITLE_MOST * 4, every_all(), before);
        hits.Store2(TITLE_COUNTS + TITLE_VIEW * 4, uint2(every_others(), probes));
    }
    return has ? float4(max(light, 0), 1) : 0;
}

// Each ray's light into the parts of its block.
[WaveSize(32)]
[numthreads(64, 1, 1)]
void every_take(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    uint nth = probe_of(gid);
    if (nth >= TITLE_PROBES) return;
    bool outdoors;
    uint p = every_probe(nth, gi, outdoors);
    every_light[gi] = every_answer(nth, gi, p, every_far[gi]);
    every_ways[gi] = asfloat(hits.Load3((nth * 64 + gi) * TITLE_RAY + 12));
    GroupMemoryBarrierWithGroupSync();
    // One without an answer (it stopped where the tree is not whole, or no world probe about it counts: `world_end`) is no ray: its part has the
    // light of the nearest way that has one, as the title's own program gives a part without a ray. Not the sky, and no mean of all.
    float4 mine = every_light[gi];
    [branch] if (mine.w == 0) {
        uint begins = gi / every_count() * every_count();
        float nearest = -2;
        for (uint i = begins; i < begins + every_count(); i++) {
            float close = dot(every_ways[i], every_ways[gi]);
            if (every_light[i].w > 0 && close > nearest) { nearest = close; mine = every_light[i]; }
        }
    }
    if (p >= probes) return;
    uint2 b = every_block(), first = every_first(gi % every_count());
    uint word = e5(scrubbed(mine.rgb)), far = asuint(every_far[gi]);
    [loop] for (uint k = 0; k < b.x * b.y; k++) {
        uint2 e = first + uint2(k % b.x, k / b.x);
        words.Store2((p * 64 + e.y * 8 + e.x) * 8, uint2(word, far));
    }
    if (gi % every_count() == 0) {
        uint was;
        flags.InterlockedOr((p / 2) * 4, 8u << ((p & 1) * 16), was);
    }
}

// The rays as they are, for the picture the title's own filter reads (`screenprobes_inject.hlsl`): a probe has 64 places of two words. The
// light; then how far the ray went (a half: 0 is a ray without an answer, black light is one with), whether it went behind the surface
// (bit 15) and where in its block it was drawn (8 and 8 bits). All 64 are written in every frame, so that none of an older one stays.
// Nothing is made up for a ray without one: the step behind this takes the probe's nearest that has.
[WaveSize(32)]
[numthreads(64, 1, 1)]
void every_keep(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    uint nth = probe_of(gid);
    if (nth >= TITLE_PROBES) return;
    bool outdoors;
    uint p = every_probe(nth, gi, outdoors), k = gi % every_count();
    float far;
    float4 mine = every_answer(nth, gi, p, far);
    if (p >= probes) return;
    uint2 kept = 0;
    [branch] if (mine.w != 0) {
        uint at = (nth * 64 + gi) * TITLE_RAY;
        bool behind = dot(asfloat(hits.Load3(at + 12)), unpack_normal(records.Load(p * 12 + 8))) < 0;
        uint2 place = min(uint2(every_place(p, k) * 256 / every_block()), 255u);
        kept = uint2(e5(scrubbed(mine.rgb)), f32tof16(far) | (behind ? 1u << 15 : 0) | place.x << 16 | place.y << 24);
    }
    [loop] for (uint e = k; e < 64; e += every_count()) words.Store2((p * 64 + e) * 8, e == k ? kept : 0);
}
