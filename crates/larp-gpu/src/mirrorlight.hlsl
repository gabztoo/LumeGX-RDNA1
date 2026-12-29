// The room in a mirror without ray tracing (`LARP_MIRROR_ROOM=1`, `screenprobes/mirrorroom.rs`). The title draws a mirror's picture
// again from behind the mirror, and lights it but for its lamps from its world probes, a thing by those of its own room's number.
// Without rays no probe has a number, and each holds the sky's light. While a mirror is in view and the camera is indoors, the finest probes
// about the camera are given the number of the things about them that the camera has seen (as the title's rays would: each probe its own, so
// a mirror that shows two rooms has both), and the light kept by its place for the way each of their texels looks.
#define NEAR 8u     // groups across and down over the mirror's picture
cbuffer Told : register(b0)
{
    uint now;               // the frame
    uint portal_count;
    uint thing_stride;      // bytes of an instance's record, and of an object's; for `ask`, in how many of a cell's turns it is searched for once
    uint object_stride;     // and which of these this is
    uint things;            // how many of each there are; for `ask`, in how many frames every cell has a turn; for `fill`, the groups the title has a probe
    uint objects;           // and which of these this is
    uint kept_there;        // the light by place is kept in this run; for `ask`: a mirror has just come into view; when a picture is looked at: its depth and view are bound
    uint side;              // whose picture is looked at: 0 the mirror's, 1 the camera's; for `fill`: 1 behind the filter, 0 behind the last step
};
// How far each goes in a buffer (`crate::rootbounds`):
// reach listed in vote: kept_there != 0 ? 52 : 0
// reach listed in pick: MOST * 8
// reach listed in turned: FINEST * 4
// reach listed in fill: SHADED * 8
// reach grid in vote: kept_there != 0 ? (side == 0 ? 0xcc : 956) : 0
// reach args in vote: kept_there != 0 && side == 0 ? 0x2d4 : 0
// reach counts in number: TILES * 4
// reach counts in fill: side == 1 ? 0 : TILES * 56
ByteAddressBuffer listed : register(t0);        // the title's probes: cell, tile; for `turned` its table, a word a cell; when a picture is looked at, its view; reach: 0
ByteAddressBuffer grid : register(t1);          // the title's frame constants; for the mirror's picture, where it is drawn from; reach: 0x56c
ByteAddressBuffer args : register(t2);          // that list's arguments: eight groups a probe (behind the last step one); for the mirror's picture, its view's ways; reach: 4
ByteAddressBuffer thing_records : register(t3); // reach: things * thing_stride
ByteAddressBuffer object_records : register(t4); // reach: objects * object_stride
ByteAddressBuffer openings : register(t5);      // `crate::portals::Portal::record`; reach: portal_count * 64
ByteAddressBuffer exposure : register(t6); // reach: side == 0 ? 16 : 0
RWByteAddressBuffer own : register(u0); // reach: TURNED_AT + FINEST / TURNS * 8
RWByteAddressBuffer counts : register(u1);      // behind the title's last step: what a probe gives a surface of each way (`write_even`); reach: 0
RWByteAddressBuffer nearest : register(u2); // reach: TILES * 4
RWByteAddressBuffer sky : register(u3);         // what our light keeps (`screenprobes_kept.hlsli`); reach: kept_there != 0 ? AIR_AT + 2 * 16384 * 32 : 0
RWByteAddressBuffer grid_seen : register(u7);   // the occupancy grid (`screenprobes_sky.hlsli`); reach: SEEN_CELLS * 4 + 16
Texture2D<float4> ids : register(t7);           // which thing a pixel shows, in its last two bytes
Texture2D<uint2> classes : register(t8);        // the stencil, its value second
Texture2D<float> depth : register(t9);
RWBuffer<uint> marks : register(u4);            // a byte a cell: frames it is asked for yet (the title has two, in turns)
RWBuffer<uint> marks_too : register(u5);
// The light of the probes by way as the title's materials read it, a tile a probe with a border of one: 16, 8 and 4 texels across.
RWTexture2D<uint> sharp : register(u6);
RWTexture2D<uint> softer : register(u8);
RWTexture2D<uint> softest : register(u9);

// Ours. For the mirror, then for the camera: the room most things are in (0: too few are in any), the frame it was looked at, how
// many places showed that room (upper half) and were counted at all, whether the picture is of indoors (and above that bit how many places
// were). Then this frame's list: the frame, the title's turn, and for the log the probes picked and lit since the start, and the sums of
// the light they had from the title and have from us (`level_of`), then how many things' places either picture gave, how often a probe of ours was found with
// other light at its turn, and the title's unit for a probe's light. The rows of the list (tile, cell, none, room); the votes by
// number, places counted, those indoors. Then, all by place in the world:
// - half a metre of air before a thing the camera saw: that thing's room (`word_of`);
// - a metre: the room of the probe there, and the half metre whose light it has;
// Last, the cells whose turn it is in this frame: their probes' tiles, and which cells. (By tile nothing can be kept: the title gives every
// probe another in each frame, and carries its light over.)
static const uint SIDE = 16, LIST_AT = 32, PICKED_AT = 40, LIT_AT = 44, HAD_AT = 48, HAS_AT = 52, PLACED_AT = 56, LOST_AT = 64, UNIT_AT = 68, ROWS_AT = 80, MOST = 128;
static const uint NUMBERS = 4096, VOTES = (NUMBERS + 64) * 4, VOTES_AT = ROWS_AT + MOST * 16, COUNTED = NUMBERS * 4, INDOORS = COUNTED + 4;
static const uint SEEN_AT = VOTES_AT + 2 * VOTES, ROOM_AT = SEEN_AT + 32 * 32 * 32 * 4, TURNED_AT = ROOM_AT + 32 * 32 * 32 * 8;
static const uint SHADED = 256, TURNS = 64;
static const uint TURN_AT = 0x568;              // in the frame's constants: which of its two sets of probes is this frame's
static const uint TAKEN = 1u << 31, LISTED = 1u << 30;
static const uint FEWEST = 8, ENOUGH = 256;     // of 4,096 places of the picture: with a number (a small mirror's are few), and counted at all
static const uint FRESH = 30;                   // frames a room stands without a mirror
static const uint TILES = 4096, FINEST = 32768;
static const uint MARK = 8;
static const float REACH = 6, REACH_UP = 2.5;     // metres about the camera
static const float BEFORE = 0.6;                // so far before a surface, towards the camera, the air is its room's
static const uint ROOM_LIFE = 120;              // in 64 frames: so long a place keeps its room unseen

// As `screenprobes_kept.hlsli` has them.
static const float KEPT_SHARE = 0.9;
static const uint KEPT_HELD = 2048, KEPT_CLOCK = 2100, KEPT_LIFE = 450;
static const uint AIR_AT = 65888 + 64 * 64 * 64 * 6 * 8 + 4096 * 8;
static const int3 AIR_CELLS = int3(32, 32, 16);
static const float CELL = 0.5;
static const uint SEEN_CELLS = 64 * 64 * 64, SOLID = 2;

float3 un_e5(uint w) { return float3(w & 511, (w >> 9) & 511, (w >> 18) & 511) * exp2(float(w >> 27) - 24); }
uint e5(float3 c) {
    c = clamp(c, 0, 65408.0);
    float m = max(max(c.x, c.y), max(c.z, asfloat(0x37800000)));
    uint e = (asuint(m) + 0x07804000u) & 0x7f800000u;
    float ef = asfloat(e);
    return (asuint(c.z + ef) << 18) | ((e << 4) + 0x10000000u) | (asuint(c.y + ef) << 9) | (asuint(c.x + ef) & 0x1ffu);
}
float3 eye() { return asfloat(grid.Load3(944)); }

// A place in the world (cells of any size, 32 a side about the camera) and what is known of it in a word: a number, which of the places
// that share the slot it is, and when.
uint slot_of(int3 c) { uint3 u = uint3(c & 31); return (u.z * 32 + u.y) * 32 + u.x; }
uint word_of(int3 c, uint room) { uint3 t = uint3(c >> 5) & 15; return room | (t.x | t.y << 4 | t.z << 8) << 12 | (now >> 6 & 255) << 24; }
uint room_in(uint w, int3 c) {
    return (w & 0xfff) != 0 && ((w ^ word_of(c, 0)) & 0xfff000) == 0 && ((now >> 6) - (w >> 24) & 255) <= ROOM_LIFE ? w & 0xfff : 0;
}
uint key_of(int3 c) { uint3 u = uint3(c) & 1023; return TAKEN | u.x | u.y << 10 | u.z << 20; }
// (The cell near the camera a key stands for.)
int3 of_key(uint k, int3 near) { int3 d = int3(k & 1023, k >> 10 & 1023, k >> 20 & 1023) - (near & 1023); return near + ((d + 512 & 1023) - 512); }

// What the mirror's picture, or the camera's, shows: rooms' numbers, and whether it is of indoors, which the title marks in bit 3 of the
// stencil while the camera is in a building. Not by figures and vehicles.
[numthreads(8, 8, 1)]
void vote(uint3 id : SV_DispatchThreadID)
{
    uint w, h, was, votes = VOTES_AT + side * VOTES;
    ids.GetDimensions(w, h);
    int3 at = int3((float2(id.xy) + frac(0.5 + now / 8 * float2(0.7548776662, 0.5698402910))) / (8 * NEAR) * float2(w, h), 0);
    uint mark = classes.Load(at).g;
    if ((mark & 3) != 1 && (mark & 7) != 2) {
        own.InterlockedAdd(votes + COUNTED, 1, was);
        if ((mark & 8) != 0) own.InterlockedAdd(votes + INDOORS, 1, was);
    }
    float4 v = ids.Load(at);
    uint thing = uint(v.b * 255 + 0.5) | uint(v.a * 255 + 0.5) << 8;
    if (thing == 0xffff || thing >= things) return;
    uint object = thing_records.Load(thing * thing_stride + 12) >> 16;
    if (object >= objects) return;
    uint room = object_records.Load(object * object_stride + 8) >> 8 & 0x1fff;
    if (room == 0 || room >= NUMBERS - 1) return;
    own.InterlockedAdd(votes + room * 4, 1, was);
    // The air a little before the thing is of its room. (The mirror's picture is drawn from behind the mirror, of the things where they are.)
    if (kept_there == 0 || (mark & 8) == 0 || (mark & 3) == 1 || (mark & 7) == 2) return;
    float d = depth.Load(at);
    float2 terms = asfloat(listed.Load2(8));
    float z = terms.x / (terms.y + 1 - d);
    if (!(d > 0) || !(z > 0.05)) return;
    float4 window = float4(0, 0, w, h);
    float3x3 view;
    float3 from;
    [branch] if (side == 0) {
        window = asfloat(args.Load4(0x2c4));
        view = float3x3(asfloat(args.Load3(0x1b4)), asfloat(args.Load3(0x1c4)), asfloat(args.Load3(0x1d4)));
        from = -asfloat(grid.Load3(0xc0));
    } else {
        view = float3x3(asfloat(listed.Load3(16)), asfloat(listed.Load3(28)), asfloat(listed.Load3(40)));
        from = eye();
    }
    float2 on = (float2(at.xy) + 0.5 - window.xy) / window.zw;
    float3 p = z * mul(view, float3(2 * on.x - 1, 1 - 2 * on.y, 1));
    float far = length(p);
    // (The cells kept are 16 m across: what is farther would push out what is near. The mirror's picture is drawn from behind it.)
    if (!(far > 0.05) || !(far < (side == 0 ? 9 : 7))) return;
    int3 c = int3(floor((from + p * (max(far - BEFORE, far * 0.75) / far)) / CELL));
    own.Store(SEEN_AT + slot_of(c) * 4, word_of(c, room));
    own.InterlockedAdd(PLACED_AT + side * 4, 1, was);
}

groupshared uint best;
[numthreads(64, 1, 1)]
void settle(uint gi : SV_GroupIndex)
{
    if (gi == 0) best = 0;
    GroupMemoryBarrierWithGroupSync();
    uint mine = 0, votes = VOTES_AT + side * VOTES;
    for (uint n = gi; n < NUMBERS; n += 64) {
        mine = max(mine, own.Load(votes + n * 4) << 13 | n);
        own.Store(votes + n * 4, 0);
    }
    InterlockedMax(best, mine);
    GroupMemoryBarrierWithGroupSync();
    if (gi != 0) return;
    uint2 places = own.Load2(votes + COUNTED);
    own.Store2(votes + COUNTED, uint2(0, 0));
    uint found = best >> 13 >= FEWEST && (best >> 13) * 8 >= places.y ? best & 0x1fff : 0;
    own.Store4(side * SIDE, uint4(found, now, best >> 13 << 16 | places.x, places.y << 1 | (places.x >= ENOUGH && places.y * 2 >= places.x ? 1 : 0)));
}

// Whether the probes get rooms: a mirror shows things that are in one, and the camera is indoors.
bool at_work() {
    uint4 mirror = own.Load4(0), camera = own.Load4(SIDE);
    return now - mirror.y <= FRESH && now - camera.y <= FRESH && (camera.w & 1) != 0 && mirror.x != 0;
}
// The room of both pictures, or 0: what stands in full view of the camera is in it.
uint room_of_both() { uint a = own.Load(0); return a == own.Load(SIDE) ? a : 0; }
// Whether the list is of the title's frame that asks, not one left from a frame whose probes were not picked. (Our count of frames may move
// on between two lists of one frame; the title's turn does not.)
bool list_now() {
    uint2 w = own.Load2(LIST_AT);
    return now - w.x <= 1 && w.y == grid.Load(TURN_AT);
}
// A cell of the finest level, from the camera.
float3 place_of(uint cell) {
    uint2 n = max(grid.Load2(0x408), 1);
    uint3 c = uint3(cell / (n.x * n.y), cell / n.y % n.x, cell % n.y);
    float4 mid = asfloat(grid.Load4(0x410));
    return mid.xyz + float3(mid.ww, asfloat(grid.Load(0x46c))) * ((float3(c) + 0.5) / float3(n.xx, n.y) * 2 - 1);
}
// Whether the straight way from the camera to `p` leaves the room by one of its openings.
bool outside(float3 p) {
    float3 e = eye();
    [loop] for (uint i = 0; i < portal_count; i++) {
        float4 c0 = asfloat(openings.Load4(i * 64));
        float3 a = c0.xyz - e, b = asfloat(openings.Load3(i * 64 + 16)) - e, v = asfloat(openings.Load3(i * 64 + 32)) - e;
        float3 q = asfloat(openings.Load3(i * 64 + 48)) - e;
        float3 up = cross(b - a, v - a);
        float to = dot(up, a), along = dot(up, p);
        if (abs(along) < abs(to) || to * along <= 0) continue;
        bool four = c0.w >= 4;
        float4 side = float4(dot(p, cross(a, b)), dot(p, cross(b, v)), dot(p, four ? cross(v, q) : cross(v, a)), dot(p, four ? cross(q, a) : cross(v, a)));
        if (all(side >= 0) || all(side <= 0)) return true;
    }
    return false;
}
// Whether a wall, or anything else the camera has seen, stands between it and `p`.
bool behind_a_wall(float3 p) {
    if (grid_seen.Load(SEEN_CELLS * 4 + 12) != 1) return false;
    float3 e = eye();
    int3 low = int3(floor(e / CELL)) - 32;
    float far = length(p);
    [loop] for (float t = CELL; t < far; t += CELL / 2) {
        int3 c = int3(floor((e + p * (t / far)) / CELL));
        if (any(c < low) || any(c >= low + 64)) return false;
        uint3 u = uint3(c & 63);
        if (grid_seen.Load(((u.z * 64 + u.y) * 64 + u.x) * 4) == SOLID) return true;
    }
    return false;
}
bool near_enough(float3 p) { return dot(p.xy, p.xy) <= REACH * REACH && abs(p.z) <= REACH_UP; }
// Whether something solid lies between two places of the world, but for the cells they are in.
bool between(float3 a, float3 b) {
    if (grid_seen.Load(SEEN_CELLS * 4 + 12) != 1) return false;
    int3 first = int3(floor(a / CELL)), last = int3(floor(b / CELL)), low = int3(floor(eye() / CELL)) - 32;
    [loop] for (uint i = 1; i < 12; i++) {
        int3 c = int3(floor(lerp(a, b, i / 12.0) / CELL));
        if (all(c == first) || all(c == last) || any(c < low) || any(c >= low + 64)) continue;
        uint3 u = uint3(c & 63);
        if (grid_seen.Load(((u.z * 64 + u.y) * 64 + u.x) * 4) == SOLID) return true;
    }
    return false;
}
// The room of place `w` of the world: that of the nearest thing seen within a metre or so with nothing between, and by which air it was told.
uint room_about(float3 w, out int3 by) {
    int3 mid = int3(floor(w / CELL));
    float nearest_yet = 1e9;
    uint room = 0;
    by = mid;
    [loop] for (uint i = 0; i < 125; i++) {
        int3 c = mid + int3(i % 5, i / 5 % 5, i / 25) - 2;
        uint is = room_in(own.Load(SEEN_AT + slot_of(c) * 4), c);
        float3 to = (float3(c) + 0.5) * CELL - w;
        float d = dot(to, to);
        [branch] if (is != 0 && d < nearest_yet && !between(w, w + to)) { nearest_yet = d; room = is; by = c; }
    }
    return room;
}

// The cells about the camera whose room is known are asked for, as the title's own rays ask; what was found of a place stays while nothing
// newer is, wherever the camera looks.
[numthreads(64, 1, 1)]
void ask(uint3 id : SV_DispatchThreadID)
{
    // (A cell has its turn in one frame of a few: what it asks for stands for `MARK` of them.)
    uint cell = id.x * max(things, 1) + objects;
    if (cell >= FINEST || !at_work()) return;
    float3 p = place_of(cell), w = eye() + p;
    if (!near_enough(p)) return;
    int3 c = int3(floor(w)), by = c;
    uint at = ROOM_AT + slot_of(c) * 8, room = 0, had = room_in(own.Load(at), c);
    // (The search is what this costs. Once in a few turns will do, but for what has no room yet when a mirror comes into view.)
    bool turn = id.x % max(thing_stride, 1) == object_stride || (kept_there != 0 && had == 0);
    [branch] if (turn) room = room_about(w, by);
    [branch] if (turn && room == 0 && had == 0) {
        room = room_of_both();
        by = int3(floor(w / CELL));
        if (room != 0 && (outside(p) || behind_a_wall(p))) room = 0;
    }
    if (room != 0) own.Store2(at, uint2(word_of(c, room), key_of(by)));
    else if (had == 0) return;
    marks[cell] = MARK;
    marks_too[cell] = MARK;
}

// This frame's probes (behind `ask`): those that get a room.
[numthreads(64, 1, 1)]
void pick(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= MOST) return;
    if (id.x == 0) own.Store2(LIST_AT, uint2(now, grid.Load(TURN_AT)));
    uint4 row = 0;
    uint was;
    if (id.x < args.Load(0) / 8) {
        uint2 item = listed.Load2(id.x * 8);
        row.x = LISTED | item.y & (TILES - 1);
        float3 p = place_of(item.x & 0x0fffffff);
        int3 c = int3(floor(eye() + p));
        uint2 held = own.Load2(ROOM_AT + slot_of(c) * 8);
        uint room = room_in(held.x, c);
        if (item.x >> 29 == 0 && item.x < FINEST && near_enough(p) && room != 0 && at_work()) row = uint4(TAKEN | row.x, item.x, 0, room);
    }
    own.Store4(ROWS_AT + id.x * 16, row);
    if ((row.x & TAKEN) != 0) own.InterlockedAdd(PICKED_AT, 1, was);
}

// Before the title gives them their rooms: all of their rays met things of one.
[numthreads(64, 1, 1)]
void number(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= MOST) return;
    uint4 row = own.Load4(ROWS_AT + id.x * 16);
    if ((row.x & TAKEN) == 0 || !list_now()) return;
    uint tile = row.x & (TILES - 1), was;
    counts.InterlockedAdd(tile * 4, 256, was);
    nearest.InterlockedMin(tile * 4, row.w, was);
}

// Whether the probe of a cell of the finest level is to have a room's light, and whose air's (`key_of`).
bool has_room(uint cell, out float3 w, out uint by) {
    float3 p = place_of(cell);
    w = eye() + p;
    int3 c = int3(floor(w));
    uint2 held = own.Load2(ROOM_AT + slot_of(c) * 8);
    by = held.y;
    return near_enough(p) && room_in(held.x, c) != 0;
}
// With them: the cells whose turn it is, by the title's table of this frame, which it does not bind later.
[numthreads(64, 1, 1)]
void turned(uint3 id : SV_DispatchThreadID)
{
    uint cell = id.x * TURNS + now % TURNS, by;
    if (cell >= FINEST) return;
    uint word = listed.Load(cell * 4), tile = word & 0x1ffff;
    float3 w;
    bool ours = at_work() && word != 0xffffffff && tile < TILES && has_room(cell, w, by);
    own.Store2(TURNED_AT + id.x * 8, ours ? uint2(TAKEN | tile, cell) : uint2(0, 0));
}

// The way a probe's map looks at `p` (both from -1 to 1).
float3 way_at(float2 p) {
    float d = 1 - abs(p.x) - abs(p.y), r = 1 - abs(d);
    float turn = r > 0 ? 0.7853982 * ((abs(p.y) - abs(p.x)) / r + 1) : 0, k = r * sqrt(2 - r * r);
    return float3((p.x < 0 ? -1 : 1) * abs(cos(turn)) * k, (p.y < 0 ? -1 : 1) * abs(sin(turn)) * k, (d < 0 ? -1 : 1) * abs(1 - r * r));
}
// The place in the air about `p` (the world's metres) of the grid whose places are `s` cells apart: its bytes, or 0 where it holds nothing.
uint air_about(float3 p, int s) {
    int3 k = int3(floor(p / (CELL * s))), low = int3(floor(eye() / (CELL * s))) - AIR_CELLS / 2;
    if (any(k < low) || any(k >= low + AIR_CELLS)) return 0;
    uint3 u = uint3(k & (AIR_CELLS - 1)), t = uint3(k.x >> 5, k.y >> 5, k.z >> 4) & 15;
    uint at = AIR_AT + ((s - 1) * 16384 + (u.z * 32 + u.y) * 32 + u.x) * 32, held = sky.Load(at + 24), when = held >> 12;
    uint2 clock = sky.Load2(KEPT_CLOCK);
    uint tick = uint(asfloat(clock.x) / 8) + 1;
    return (held & 0xfff) == (t.x | t.y << 4 | t.z << 8) && when != 0 && when >= clock.y && tick - when <= KEPT_LIFE ? at : 0;
}


// Where the light at `by`, the half metre of air that told a probe's room, is kept. (A probe in a wall, or behind one, has none of its own
// or another's.)
uint air_of(float3 w, uint by) {
    float3 p = (float3(of_key(by, int3(floor(w / CELL)))) + 0.5) * CELL;
    uint at = air_about(p, 1);
    return at != 0 ? at : air_about(p, 2);
}
// The light from the way `d` there, in the scene's units.
float3 light_from(uint at, float3 d) {
    float3 l;
    [branch] if (at != 0) {
        // (A place keeps the light on a surface that faces each side; a way takes it from the three it looks towards.)
        float3 d2 = d * d;
        l = d2.x * un_e5(sky.Load(at + (d.x < 0 ? 4 : 0))) + d2.y * un_e5(sky.Load(at + (d.y < 0 ? 12 : 8))) + d2.z * un_e5(sky.Load(at + (d.z < 0 ? 20 : 16)));
    } else {
        // (The mean of the rooms in view.)
        float4 held = asfloat(sky.Load4(KEPT_HELD + 16));
        l = held.w > 0 ? held.rgb : 0;
    }
    return all(l >= 0) && all(l < 1e20) ? l * KEPT_SHARE : 0;
}
// The way of texel `at` of a tile `n` across with its border, in which the title repeats the texels beyond the map's fold.
float3 way_in(uint2 at, uint n) {
    int2 p = int2(at) - 1, last = int(n) - 1;
    if (p.x < 0 || p.x > last.x) { p.x = clamp(p.x, 0, last.x); p.y = last.y - p.y; }
    if (p.y < 0 || p.y > last.y) { p.y = clamp(p.y, 0, last.y); p.x = last.x - p.x; }
    p = clamp(p, 0, last);
    return way_at((float2(p) + 0.5) * (2.0 / n) - 1);
}
// What a surface gets from a probe, by its normal, as the title's materials have it: nine terms of three halves in 56 bytes.
uint2 half_at(uint k) { return uint2(k / 2, k % 2 * 16); }
void write_even(uint tile, uint at, float unit) {
    float3 c[9];
    uint i, k;
    [unroll] for (i = 0; i < 9; i++) c[i] = 0;
    [loop] for (i = 0; i < 64; i++) {
        float3 d = way_at((float2(i % 8, i / 8) + 0.5) / 4 - 1), l = light_from(at, d) * (unit * 12.566371 / 64);
        c[0] += 0.282095 * l;
        c[1] += 0.488603 * d.x * l;
        c[2] += 0.488603 * d.y * l;
        c[3] += 0.488603 * d.z * l;
        c[4] += 1.092548 * d.x * d.z * l;
        c[5] += 0.546274 * (d.x * d.x - d.y * d.y) * l;
        c[6] += 1.092548 * d.y * d.z * l;
        c[7] += 1.092548 * d.x * d.y * l;
        c[8] += (0.946176 * d.z * d.z - 0.315392) * l;
    }
    // (Which half holds which term's red, green and blue.)
    static const uint3 PLACES[9] = { uint3(0, 1, 2), uint3(3, 7, 11), uint3(4, 5, 6), uint3(8, 9, 10), uint3(12, 13, 14), uint3(15, 19, 23), uint3(16, 17, 18), uint3(20, 21, 22), uint3(24, 25, 26) };
    uint words[14];
    [unroll] for (i = 0; i < 14; i++) words[i] = 0;
    [unroll] for (i = 0; i < 9; i++) [unroll] for (k = 0; k < 3; k++) {
        uint2 to = half_at(PLACES[i][k]);
        words[to.x] |= f32tof16(clamp(c[i][k], -65504, 65504)) << to.y;
    }
    [unroll] for (i = 0; i < 14; i++) counts.Store(tile * 56 + i * 4, words[i]);
}
float level_of(float3 l) { return clamp((log2(max(dot(l, float3(0.2126, 0.7152, 0.0722)), 1e-6)) + 20) * 16, 0, 1023); }

// Every probe with a room holds the room's light and nothing else, in all that a material reads of it: the title shades probes by lists of its
// own, whose rays met nothing, so that what it writes is the sky's light, and mixes the probes of a room with each other. First those of the list
// it just went through, then this frame's rows, whose number is new, then the cells whose turn it is, so that they follow the room. The
// title carries on from frame to frame what the others hold. Behind its filter the picture of 16 texels across, which it makes the rest from,
// and behind its last step that rest: each where the title has it bound to be written.
[numthreads(18, 18, 1)]
void fill(uint3 id : SV_GroupThreadID, uint3 gid : SV_GroupID)
{
    if (kept_there == 0 || !at_work()) return;
    uint2 item = 0;
    [branch] if (gid.x < SHADED) {
        if (gid.x >= args.Load(0) / max(things, 1)) return;
        uint2 of_list = listed.Load2(gid.x * 8);
        if (of_list.y < TILES) item = uint2(TAKEN | of_list.y, of_list.x);
    } else [branch] if (gid.x < SHADED + MOST) {
        if (list_now()) item = own.Load2(ROWS_AT + (gid.x - SHADED) * 16);
    } else {
        if (list_now()) item = own.Load2(TURNED_AT + (gid.x - SHADED - MOST) * 8);
    }
    if ((item.x & TAKEN) == 0 || item.y >= FINEST) return;
    float3 w;
    uint by, was, tile = item.x & (TILES - 1);
    if (!has_room(item.y, w, by)) return;
    uint air = air_of(w, by);
    uint2 corner = uint2(tile & 127, tile >> 7);
    // The unit the title keeps its probes' light in: the fourth of its exposure's words of the scene's (its materials multiply by the third,
    // the inverse, when they read a probe). Its filter does not have them bound: there it is that of the last step before.
    [branch] if (side == 1) {
        float unit = asfloat(own.Load(UNIT_AT));
        if (!(unit > 0) || !(unit < 1e6)) unit = 0.125;
        float3 l = light_from(air, way_in(id.xy, 16));
        if (all(id.xy == 9) && any(l > 0)) {
            float had = level_of(un_e5(sharp[corner * 18 + id.xy]) / unit), has = level_of(l);
            [branch] if (gid.x < SHADED + MOST) {
                own.InterlockedAdd(LIT_AT, 1, was);
                own.InterlockedAdd(HAD_AT, uint(had), was);
                own.InterlockedAdd(HAS_AT, uint(has), was);
            } else if (had > has + 32) own.InterlockedAdd(LOST_AT, 1, was);      // (four times ours)
        }
        sharp[corner * 18 + id.xy] = e5(l * unit);
    } else {
        float unit = asfloat(exposure.Load(12));
        if (all(id.xy < 10)) softer[corner * 10 + id.xy] = e5(light_from(air, way_in(id.xy, 8)) * unit);
        if (all(id.xy < 6)) softest[corner * 6 + id.xy] = e5(light_from(air, way_in(id.xy, 4)) * unit);
        if (all(id.xy == 0)) {
            own.Store(UNIT_AT, asuint(unit));
            write_even(tile, air, unit);
        }
    }
}
