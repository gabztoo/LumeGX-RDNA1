// Whether the sun reaches the cells of the title's irradiance cache (`LARP_SWRT_DAYLIGHT=1`, `crate::swrtsun`; part of `swrt.hlsl`).
// What a ray of its cache or of its world probes meets in a room is lit by the sun or not by a byte of the cell it lies in, for which
// the title asks one ray a frame from the cell's middle. Without ray tracing it writes "lit" for every cell. Behind that program ours
// asks the same ray of our tree, for the cells of the two finest levels as far as the tree reaches: new ones at once, the others a
// sixteenth a frame. The answers are kept by the cells' places in the world (the title counts them from the camera) and written over
// the title's in each frame, "not known" for every other cell: the title then asks the next cell about the hit, and without any there
// is no sun there.
//
// A root signature of its own: the tree at u7 and `unused3` as in the rays' pass, the title's buffers in space 3. `count`: which of the
// title's counts is the list's, `probes`: the words the list has room for, `width`: 0 a list of plain numbers (cells rays have
// asked for that have no light of their own yet), 1 that of all cells in use, two words each: the level in the upper bits, then its tile;
// `value`: the frame.
ByteAddressBuffer sun_list : register(t0, space3); // reach: max(probes, 1) * (width != 0 ? 8 : 4)
ByteAddressBuffer sun_grid : register(t1, space3);      // the frame's constants, as `fill_grid`; reach: 0x734
ByteAddressBuffer sun_many : register(t2, space3);      // the title's counts, a word each; reach: count * 4 + 4
ByteAddressBuffer sun_way : register(t3, space3);       // the constants with the way of the sun's light, at 272; reach: 284
RWByteAddressBuffer sun_own : register(u0, space3);     // ours: `SUN_*`; reach: SUN_KEPT + SUN_LEVELS * SUN_LEVEL * 8
RWBuffer<uint> sun_byte : register(u5, space3);         // a byte a cell: 0 stopped, 128 lit, 255 not known

// reach tree in sun_begin, sun_pick, sun_walk, sun_write: tree_bytes
static const uint SUN_ASKED = 1024;     // rays a frame, half of them at most for new cells, half for the others
static const uint SUN_NEW = 0, SUN_AGAIN = 4;           // in the head: how many ask in this frame
static const uint SUN_LACK = 8;         // and how many new ones had no answer, for the tree is not whole as far as they look
static const uint SUN_COUNTS = 16;      // for the log: rays, those that met something; cells written as lit, stopped, not known; new cells that had to wait; frames with all there
static const uint SUN_GOOD = 44;        // how many frames in a row all were there
// Nothing but the frames with all there is counted for the log in this frame (`uncounted`).
#define sun_uncounted ((unused3 & 16u) != 0)
static const uint SUN_OLDEST = 48;      // of the answers written, how many frames ago the oldest was asked for
static const uint SUN_AGE = 32;         // an answer that old asks again whatever its turn
static const uint SUN_HOLD = 20;        // so many lists of them (two a frame) until the sun is ours again, or it would go to and fro at each step of a walk
static const uint SUN_FEW = 32;         // so many without an answer are no reason to leave it to the cascades
static const uint SUN_DUE = 64;         // for each of the two lists: how many answers are to be asked for again in this frame, and in the last
static const uint SUN_ASKS = 80;
static const uint SUN_KEPT = SUN_ASKS + SUN_ASKED * 4;  // two words a cell: its name, the frame above two bits (1 stopped, 2 lit)
static const uint SUN_LEVELS = 2, SUN_LEVEL = 32768;

// The cell of thread `nth`: its level and its number there; false where the list has none.
bool sun_cell(uint nth, out uint level, out uint at) {
    bool on = nth < min(sun_many.Load(count * 4), probes);
    uint word = sun_list.Load((on ? nth : 0) * (width != 0 ? 8 : 4));
    level = width != 0 ? word >> 29 : word / SUN_LEVEL;
    at = width != 0 ? word & 0x0fffffff : word % SUN_LEVEL;
    return on && at < SUN_LEVEL && level < 5;
}
// Its middle from the tree's camera, where its two words are and its name: by its place in the world counted in cells.
float3 sun_place(uint level, uint at, out uint kept, out uint name) {
    uint2 n = sun_grid.Load2(0x58c);
    uint3 c = uint3(at / (n.x * n.y), at / n.y % n.x, at % n.y);
    float4 mid = asfloat(sun_grid.Load4(0x594 + level * 16));
    float3 half_of = float3(mid.ww, asfloat(sun_grid.Load(0x5f0 + level * 16)));
    float3 p = mid.xyz + half_of * ((c + 0.5) / float3(n.xx, n.y) * 2 - 1) + asfloat(sun_grid.Load3(944));
    int3 w = int3(floor(p / (2 * half_of / float3(n.xx, n.y))));
    kept = SUN_KEPT + (min(level, SUN_LEVELS - 1) * SUN_LEVEL + ((w.x & 31) << 10 | (w.y & 31) << 5 | (w.z & 31))) * 8;
    name = 1u << 31 | (w.x >> 5 & 1023) << 20 | (w.y >> 5 & 1023) << 10 | (w.z >> 5 & 1023);
    return p - asfloat(tree.Load3(16));
}
bool sun_near(uint level, float3 from) {
    float most = min(asfloat(tree.Load(28)), asfloat(tree.Load(12)));
    return level < SUN_LEVELS && dot(from, from) < most * most;
}

[numthreads(1, 1, 1)]
void sun_begin()
{
    // (While cells wait, after a cut, or have no answer, as things are still read in, rooms would be without a sun: until then it stays
    // with the cascades. Said a frame later: the title's passes over its cache see it in the tree's words.)
    uint3 had = sun_own.Load3(SUN_NEW);
    bool all = tree.Load(0) != 0 && had.x <= SUN_ASKED / 2 && had.z <= SUN_FEW;
    uint was, good = all ? min(sun_own.Load(SUN_GOOD) + 1, SUN_HOLD) : 0;
    sun_own.Store(SUN_GOOD, good);
    all = good >= SUN_HOLD;
    tree.Store(SUN_THERE, all ? 1 : 0);
    sun_own.InterlockedAdd(SUN_COUNTS + 24, all && width != 0 ? 1 : 0, was);
    sun_own.Store3(SUN_NEW, uint3(0, 0, 0));
    sun_own.Store(SUN_OLDEST, 0);
    uint due = SUN_DUE + (width != 0 ? 0 : 8);
    sun_own.Store2(due, uint2(0, sun_own.Load(due)));
}

// Which cells ask in this frame: a thread a cell of the title's list, by its own dispatch.
[numthreads(32, 1, 1)]
void sun_pick(uint3 id : SV_DispatchThreadID)
{
    uint level, at, kept, name, nth, was;
    if (!sun_cell(id.x, level, at)) return;
    float3 from = sun_place(level, at, kept, name);
    if (tree.Load(0) == 0 || !sun_near(level, from)) return;
    uint2 had = sun_own.Load2(kept);
    if (had.x != name || had.y == 0) {
        sun_own.InterlockedAdd(SUN_NEW, 1, nth);
        if (nth < SUN_ASKED / 2) sun_own.Store(SUN_ASKS + nth * 4, level << 29 | at);
        else if (!sun_uncounted) sun_own.InterlockedAdd(SUN_COUNTS + 20, 1, was);
        return;
    }
    uint slot = (kept - SUN_KEPT) / 8;
    if (((slot + (slot >> 5) + (slot >> 10) + value) & 15) != 0 && ((value << 2) - (had.y & ~3u)) >> 2 < SUN_AGE) return;
    // (More than there are rays for take turns, or the end of the list would never be asked again.)
    uint due = SUN_DUE + (width != 0 ? 0 : 8);
    sun_own.InterlockedAdd(due, 1, nth);
    if (!has_turn(nth, sun_own.Load(due + 4), SUN_ASKED / 2)) return;
    sun_own.InterlockedAdd(SUN_AGAIN, 1, nth);
    if (nth < SUN_ASKED / 2) sun_own.Store(SUN_ASKS + (SUN_ASKED - 1 - nth) * 4, level << 29 | at);
}

[WaveSize(32)]
[numthreads(64, 1, 1)]
void sun_walk(uint3 id : SV_DispatchThreadID, uint gi : SV_GroupIndex)
{
    uint nth = min(id.x, SUN_ASKED - 1), kept, name, was;
    uint2 asked = min(sun_own.Load2(SUN_NEW), SUN_ASKED / 2);
    bool on = nth < asked.x || SUN_ASKED - 1 - nth < asked.y;
    uint word = sun_own.Load(SUN_ASKS + nth * 4), root = tree.Load(0);
    word = on ? word : 0;
    float3 from = sun_place(word >> 29, word & 0x0fffffff, kept, name), way = -asfloat(sun_way.Load3(272)), face;
    float l = dot(way, way);
    on = on && root != 0 && l > 1e-6 && l < 1e6;
    way *= rsqrt(max(l, 1e-6));
    float most = on ? tree_open(from, way) : 0;
    float to = most;
    tree_still = true;
    // (Anything stops it, a curtain too.)
    bool met = tree_walk(gi, most > 0, root, from, way, true, most, face);
    bool open = tree_left(met, to);
    if (!on) return;
    [branch] if (!sun_uncounted) {
        sun_own.InterlockedAdd(SUN_COUNTS, 1, was);
        if (met) sun_own.InterlockedAdd(SUN_COUNTS + 4, 1, was);
    }
    // (One that ends where the tree is not whole has no answer: what is known stays, and what is new asks again.)
    if (met || open) sun_own.Store2(kept, uint2(name, value << 2 | (met ? 1 : 2)));
    else if (nth < asked.x) sun_own.InterlockedAdd(SUN_LACK, 1, was);
}

// Over the title's answers: a thread a cell of its list, by its own dispatch.
[WaveSize(32)]
[numthreads(32, 1, 1)]
void sun_write(uint3 id : SV_DispatchThreadID)
{
    uint level, at, kept, name, was;
    bool on = sun_cell(id.x, level, at);
    float3 from = sun_place(on ? level : 0, on ? at : 0, kept, name);
    uint2 had = sun_own.Load2(kept);
    uint is = on && sun_near(level, from) && had.x == name ? had.y & 3 : 0;
    if (on) sun_byte[level * SUN_LEVEL + at] = is == 2 ? 128 : is == 1 ? 0 : 255;
    [branch] if (sun_uncounted) return;
    uint oldest = WaveActiveMax(is != 0 ? ((value << 2) - (had.y & ~3u)) >> 2 : 0);
    uint3 n = uint3(WaveActiveCountBits(on && is == 2), WaveActiveCountBits(on && is == 1), WaveActiveCountBits(on && is == 0));
    if (WaveIsFirstLane()) {
        sun_own.InterlockedAdd(SUN_COUNTS + 8, n.x, was);
        sun_own.InterlockedAdd(SUN_COUNTS + 12, n.y, was);
        sun_own.InterlockedAdd(SUN_COUNTS + 16, n.z, was);
        sun_own.InterlockedMax(SUN_OLDEST, oldest, was);
    }
}
