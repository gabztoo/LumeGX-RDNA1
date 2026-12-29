// The rooms' light by the title's own program (`LARP_SWRT_LIGHT=title`, `crate::swrttitle`; part of `swrt.hlsl`). The probes whose
// turn it is send all their rays through the tree. What each ray meets goes into a record as the title's program for the hits of its
// irradiance cache reads it (`larp_shader::emit::translate_own_hits`); that program lights them, with the title's lamps, their shadow
// maps, the rooms, the sun and the cache's bounce; and what it wrote is each ray's light, which goes into the surfaces' pieces.
// Nothing of ours is added: a ray the tree has no answer for yet is dark, and so is one that leaves it.
//
// `hits`, in the place of the probes' means, which nothing reads meanwhile: twelve words a ray, by the probe's place in the list;
// then the list of the title's program, two words a probe; then the counts.
// reach means in title_walk, title_take: TITLE_COUNTS + 32 * 4
// reach tree in title_walk, title_take: tree_bytes
// reach sky in title_walk, title_take: SKY_END
// reach words in title_walk, title_take: probes * 512
// reach flags in title_take: probes * 2
#define hits means
static const uint TITLE_PROBES = 2048;
static const uint TITLE_RAY = 48;
static const uint TITLE_LIST = TITLE_PROBES * 64 * TITLE_RAY;
static const uint TITLE_COUNTS = TITLE_LIST + TITLE_PROBES * 8;
// The title's program lies them in tiles of ten texels, a border about eight by eight, 128 in a row.
Texture2D<float3> title_light : register(t14);
// What stands in the title's record of a hit where no room is known.
static const uint NO_ROOM = 0x1ffd;

void title_count_always(uint k, bool one) {
    uint n = WaveActiveCountBits(one), was;
    if (WaveIsFirstLane() && n != 0) hits.InterlockedAdd(TITLE_COUNTS + k * 4, n, was);
}
void title_count(uint k, bool one) {
    [branch] if (!uncounted) title_count_always(k, one);
}
// A unit vector as the record has it: the octahedron's y in bits 6 to 10, its x in 11 to 15.
uint title_normal(float3 n) {
    n /= abs(n.x) + abs(n.y) + abs(n.z);
    float over = saturate(-n.z);
    float2 q = n.xy + float2(n.x >= 0 ? over : -over, n.y >= 0 ? over : -over);
    uint2 b = min(uint2(clamp(q * 15.5 + 16, 0, 31.5)), 31u);
    return b.y << 6 | b.x << 11;
}

// The surface the lane's last walk met, as the title's record of a hit has it: its geometry's colour, or what it glows with, from the
// run of words the instance names (`swrt/colour.rs`: the mean of all first, then one a geometry), with the normal; without a run the
// mean of what the title's own rays meet in a house. (The tree says each triangle's geometry wherever the title's light is on.)
// Bit 2 of a colour is ours (`ONE_SIDED` in `swrt/colour.rs`): a wall, whose back only what is inside it sees.
static bool title_from_within = false;
uint title_surface(float3 face) {
    uint run = tree.Load(tree_own + 60), w = 0x80000000u | 10u << 26 | 12u << 21 | 14u << 16;
    // (Nothing past the tree, whatever its words say, also for a lane that met nothing: a choice between two works out both.)
    [branch] if (run != 0) w = tree.Load(min(run & ~3u, tree_bytes - 1024) + 4 * (tree.Load(tree_part & ~3u) >> (tree_part & 3) * 8 & 255));
    title_from_within = tree_back && (w & 5) == 4;
    return (w & 1) != 0 ? w : w & 0xffff0038u | title_normal(face);
}

// What each ray of the probe met, for the probe's room: how far, and the room of its thing.
groupshared float title_far[64];
groupshared uint title_rooms[64];
bool title_numbered(uint room) { return room != 0 && room < NO_ROOM; }

// With `LARP_SWRT_LIGHT_LOG=1`: in one frame of 64 the light the rays bring home is summed up, and in the next one that of the lamps and
// the sun alone, for which that frame's hits have none of the cache's light. Words from TITLE_SUMS on, light in 16384ths of the title's
// units: rays, their light, the same as far as the pieces take it (`cache_add`), rays cut there; then rays and light of the other frame;
// then what the pieces count in, the exposure's three words, and how many probes stood on what moves.
#define title_summed ((fill & (1u << 21)) != 0)
static const uint TITLE_SUMS = 8;
static const uint TITLE_STATE = 14;
static const uint TITLE_VIEW = 20;
// And one by one: rays that end on the title's world probes, those that met something and are dark, and the first ones' light (summed).
static const uint TITLE_WORLD = 19, TITLE_DARK = 22, TITLE_WORLD_SUM = 23;
// The most probes one frame has asked for since the start, also those there was no room for.
static const uint TITLE_MOST = 24;
// What the pieces had no place for, and the places taken, as counted there (`CACHE_LOST`).
static const uint TITLE_PIECES = 25;
// The street's rays among all, and those of them that left the tree.
static const uint TITLE_STREET = 29;
// How often a light was switched, as counted there (`SWITCH_DARKER`, six bits).
static const uint TITLE_SWITCHES = 31;
void title_sum(uint k, uint one) {
    uint n = WaveActiveSum(one), was;
    if (WaveIsFirstLane() && n != 0) hits.InterlockedAdd(TITLE_COUNTS + k * 4, n, was);
}

[WaveSize(32)]
[numthreads(64, 1, 1)]
void title_walk(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    uint nth = probe_of(gid);
    if (nth >= TITLE_PROBES) return;
    bool listed = probes <= LISTED && nth < sky.Load(LISTS_AT + KIND_ROOM * 4);
    uint p = listed ? min(sky.Load(LIST_OF_RAYS + LIST_RANK(nth) * 4), probes - 1) : 0;
    uint3 w = records.Load3(p * 12);
    float z = asfloat(w.y);
    uint root = tree.Load(0);
    bool active = listed && z >= 0 && root != 0;
    float3 n = unpack_normal(w.z);
    float3 from = position(basis(), int2(w.x & 0x1fff, (w.x >> 13) & 0x1fff), z, render_size()) + n * (0.02 + 0.004 * z);
    float3 dir = texel_direction_at(float2(gi & 7, gi >> 3) + ray_offset_of(p, w), n), face;
    float most = tree_open(from + tree_shift(), dir), t = most;
    tree_of_person = active && cache_kind(w) == 1;
    bool met = tree_walk(gi, active && most > 0, root, from + tree_shift(), dir, false, t, face);
    if (tree_unknown) most = t;
    // (An instance's own words: the third behind its matrix is the room.)
    uint room = met ? tree.Load(tree_own + 56) & 0x1fff : 0;
    // (A thing in no known room has the probe's: that of the nearest thing with one that its rays meet.)
    title_far[gi] = met && title_numbered(room) ? t : 1e9;
    title_rooms[gi] = room;
    GroupMemoryBarrierWithGroupSync();
    // (0 is the title's own word for some things, in houses too, and stays.)
#ifdef STREET_RAYS
    // (Seen from the street a thing in no known room stands outdoors.)
    bool street = active && cache_kind(w) == 0;
    if (street && room >= NO_ROOM) room = 0;
#endif
    bool none = met && (room == NO_ROOM || room == 0);
    if (met && room == NO_ROOM) {
        float nearest = 1e9;
        for (uint i = 0; i < 64; i++) if (title_far[i] < nearest) { nearest = title_far[i]; room = title_rooms[i]; }
    }
    // (A ray that ends where the tree is not whole has no answer; one that goes all the way and meets nothing is dark too: in rooms the
    // title's sky for it, which a white record would ask for, came out worse than none, for what the tree lacks.)
    bool left = active && tree_left(met, most);
    uint surface = met ? title_surface(face) : 0;
    uint at = (nth * 64 + gi) * TITLE_RAY;
    // (From the camera, as the title's lamps and its cache's grid are.)
    float3 start = from;
    hits.Store4(at, uint4(asuint(start), asuint(dir.x)));
    hits.Store4(at + 16, uint4(asuint(dir.yz), asuint(met ? t : 10000.0), surface));
    // (The way of the light to the eye, as the title's program for the hits of the probes' rays has it: the ray and the hit's depth. And as
    // there none of the cache's light where a ray ends within half a metre, all of it from three quarters on, here as its root.)
    float way = met ? t + max(dot(from + dir * t, normalize(mul(basis(), float3(0, 0, 1)))), 0) : 0;
#ifdef STREET_RAYS
    // (Other words outdoors, 5 what met something, 6 what went all the way, 8 what has no answer, and 7 where `world_end` found one: the
    // cells of the title's cache that ours fill are rooms'.)
    uint code = street ? (met ? 5 : left ? 6 : 8) : met ? 1 : left ? 2 : 3;
    hits.Store4(at + 32, uint4((room & 63) | (room >> 6) << 8, code, asuint(way), asuint(title_summed && (value & 63) == 1 ? 0 : sqrt(saturate((t - 0.5) * 4)))));
#else
    hits.Store4(at + 32, uint4((room & 63) | (room >> 6) << 8, met ? 1 : left ? 2 : 3, asuint(way), asuint(title_summed && (value & 63) == 1 ? 0 : sqrt(saturate((t - 0.5) * 4)))));
#endif
    // (The probe stands inside: its room's number is only asked whether it is one.)
#ifdef STREET_RAYS
    if (gi == 0) hits.Store2(TITLE_LIST + nth * 8, uint2(street ? 0 : 1u << 17, nth));
#else
    if (gi == 0) hits.Store2(TITLE_LIST + nth * 8, uint2(1u << 17, nth));
#endif
    title_count(0, active);
    title_count(1, met);
    title_count(2, left);
    title_count(3, active && !met && !left);
#ifdef STREET_RAYS
    title_count(TITLE_STREET, street);
    title_count(TITLE_STREET + 1, street && left);
#endif
    // (More than the log asks for these: `crate::rthold`, `title::indoors`.)
    title_count_always(4, active && gi == 0);
    title_count(5, none);
    title_count(7, none && title_numbered(room));
}

// The light the title's program wrote for each ray, in the scene's units, where our own rays leave theirs.
[WaveSize(32)]
[numthreads(64, 1, 1)]
void title_take(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    uint nth = probe_of(gid);
    if (nth >= TITLE_PROBES || nth >= sky.Load(LISTS_AT + KIND_ROOM * 4)) return;
    uint p = min(sky.Load(LIST_OF_RAYS + LIST_RANK(nth) * 4), probes - 1), at = (nth * 64 + gi) * TITLE_RAY;
    // (4: past the title's own length of a ray, where its world probe answered. The record then holds that light in the place of the
    // ray's start, and the length in its eleventh word.)
    uint answer = hits.Load(at + 36);
#ifdef STREET_RAYS
    bool street = answer >= 5;
    bool met = answer == 1 || answer == 5, world = answer == 4 || answer == 7;
#else
    bool met = answer == 1, world = answer == 4;
#endif
    // (Its picture holds the light over the third word of the exposure's record, the scene's is over the first.)
    float3 light = met ? title_light[uint2(nth & 127, nth >> 7) * 10 + 1 + uint2(gi & 7, gi >> 3)] : world ? asfloat(hits.Load3(at)) : 0;
    light *= asfloat(k_now.Load(8)) * asfloat(k_now.Load(4));
    // (No broken value, and none past what the pieces have room for.)
    light = all(abs(light) < 1e20) ? max(light, 0) : 0;
#ifdef STREET_RAYS
    // Outdoors a ray that no surface and no world probe has an answer for keeps what the trace had for it. In the pieces that counts only of
    // one that went all the way, for what lies farther off; one that stopped where the tree is not whole yet leaves them nothing.
    [branch] if (street) {
        if (!met && !world) light = un_e5(words.Load((p * 64 + gi) * 8));
        tree.Store(street_ray(nth, gi), answer == 8 ? STREET_NO_ANSWER : ~e5(sun_held(light, 2000 * STREET_UNIT)));
    }
    float3 bounded = sun_held(light, street ? 2000 * STREET_UNIT : cache_most());
    if (!street)
#else
    float3 bounded = sun_held(light, cache_most());
#endif
    words.Store2((p * 64 + gi) * 8, uint2(e5(bounded), met ? asuint(max(asfloat(hits.Load(at + 24)), 0.03)) : world ? asuint(clamp(asfloat(hits.Load(at + 40)), 0.03, FAR_T)) : asuint(FAR_T)));
    title_count(6, met && dot(light, LUMA) > 0);
    title_count(TITLE_WORLD, world);
    title_count(TITLE_DARK, met && !(dot(light, LUMA) > 0));
    if (title_summed && (value & 63) < 2) {
        // (Back in the title's own units, as recordings of it have them.)
        float unit = asfloat(k_now.Load(4)), l = dot(light, LUMA), to = unit > 0 ? 16384 / unit : 0;
        float held = dot(bounded, LUMA);
        bool all = (value & 63) == 0;
        title_sum(TITLE_SUMS + (all ? 0 : 4), 1);
        // (The lamps' frame is of what the hits have straight from them: a world probe's light is not that.)
        title_sum(TITLE_SUMS + (all ? 1 : 5), all || !world ? uint(min(l * to, 4e6)) : 0);
        if (all) title_sum(TITLE_WORLD_SUM, world ? uint(min(l * to, 4e6)) : 0);
        if (all) {
            title_sum(TITLE_SUMS + 2, uint(min(held * to, 4e6)));
            title_sum(TITLE_SUMS + 3, held < l * 0.999 ? 1 : 0);
        }
        if (gi == 0 && nth == 0) {
            hits.Store4(TITLE_COUNTS + TITLE_STATE * 4, uint4(asuint(cache_unit()), k_now.Load3(0)));
            hits.Store(TITLE_COUNTS + TITLE_STATE * 4 + 16, tree.Load(CACHE_PICKS + 12));
        }
    }
    // How many probes stand in no room, of how many: with next to none our own light for streets need not go on (`title::indoors`).
    if (gi == 0 && nth == 0) {
        uint before;
        hits.InterlockedMax(TITLE_COUNTS + TITLE_MOST * 4, sky.Load(LISTS_AT + KIND_ROOM * 4), before);
    }
    if (gi == 0 && nth == 0) hits.Store4(TITLE_COUNTS + TITLE_PIECES * 4, tree.Load4(CACHE_LOST));
    if (gi == 0 && nth == 0) hits.Store(TITLE_COUNTS + TITLE_SWITCHES * 4, tree.Load(SWITCH_DARKER) >> 26);
    if (gi == 0 && nth == 0) hits.Store2(TITLE_COUNTS + TITLE_VIEW * 4, uint2(sky.Load(LISTS_AT + KIND_STREET * 4) + sky.Load(LISTS_AT + KIND_NIGHT * 4), probes));
    if (gi == 0) {
        // (As the trace marks a probe it traced.)
        uint was;
        flags.InterlockedOr((p / 2) * 4, 8u << ((p & 1) * 16), was);
    }
}
