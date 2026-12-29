// The light in the air that people, vehicles and the player's figure take (`LARP_SWRT_FIGURE=places`, `screenprobes/rays.rs`,
// `crate::swrtfigure`; part of `swrt.hlsl`), in the stead of 64 rays of its own for each probe on them in each frame.
//
// A place is a cell of a quarter of a metre with something that moves in it, and keeps the light from six sides. A few of the probes in it
// are traced and walked each frame, as before, and give the place what they got: so its light starts from the body's own surface,
// in the air of the room the body is in, and holds what the screen, the openings and the tree say, as a probe's own did. Then every
// probe on what moves takes the light of the places about it, traced or not.
//
// Walls: a place has a point, where the first probe in it stood. A probe belongs to the place of its cell whose point it sees through
// the tree; a cell has up to four, for the two sides of a wall, or what stands about somebody on a chair. A probe that sees none of
// them keeps rays of its own. Of the places next to its own a probe takes those whose point its own place's sees. So no light goes
// through a wall, however thin, nor through a table's top.
// New places are traced in the frame they are first seen in, with more probes. A place follows a change of light as fast as the
// surfaces do: its share of new light is theirs, spread over the frames of their turn.
//
// In the tree's buffer behind the surfaces' picks: 64 bytes of head (probes picked, places in use, new ones among them, probes without a place; then the last frame's counts), the place
// of each probe (`figure_home`), the picks, the places in use, the places.
// reach tree in figure_home, figure_pick, figure_args, figure_add, figure_settle, figure_join, figure_read: tree_bytes
// reach sky in figure_home, figure_pick, figure_args, figure_add, figure_settle, figure_join, figure_read: SKY_END
// reach words in figure_args: 100
// reach words in figure_add, figure_read: probes * 512
static const uint FIGURE_USED = 256;
static const uint FIGURE_SLOTS = 1024;
static const uint FIGURE_SLOT = 236;
static const uint FIGURE_SIDES = 4;
static const float FIGURE_CELL = 0.25;
#define FIGURE_USES (FIGURE_PICKS + FIGURE_PICKED * 4)
#define FIGURE_TABLE (FIGURE_USES + FIGURE_USED * 4)
// A place's words: which one it is (its cell and side of a wall, 24 bits, and when it was taken, `figure_when`), the frame a probe
// was last in it, the frame and the tick (`kept_clock`) it was last lit in, its point, how often each side was lit (five bits
// each), its probes this frame, which of the 26 next to it there are and which of them it sees (a bit each, a word for
// each of a cell's four), the light of its sides, and this frame's sums for them with their weights.
static const uint PLACE_KEY = 0, PLACE_SEEN = 4, PLACE_LIT = 8, PLACE_TICK = 12, PLACE_POINT = 16, PLACE_TIMES = 28, PLACE_PROBES = 32;
static const uint PLACE_NEXT = 36, PLACE_JOINED = 52, PLACE_LIGHT = 68, PLACE_SUMS = 140;
// Places of a frame's probes: none yet, none at all, and none but traced for itself.
static const uint HOME_PENDING = 0xffffffffu, HOME_NONE = 0xfffffffeu, HOME_ALONE = 0xfffffffdu;
// A place that no probe was in for so many frames is given up when another wants its slot, and counts for its neighbours for so many.
static const uint FIGURE_LIFE = 120, FIGURE_FRESH = 16;
// The probes traced a frame for a place, and for a new one; and for all places together, of either kind.
static const uint FIGURE_WANT = 2, FIGURE_WANT_NEW = 8, FIGURE_ALL = 128;
// The probes without a place that are traced a frame.
static const uint FIGURE_ALONE = 128;
// The least a side is looked to by the rays of a frame, to count (a probe that faces it gives 32), and a weight's fraction.
static const float FIGURE_LOOKED = 4, FIGURE_WEIGHT = 8;

uint figure_movers() { return min(tree.Load(CACHE_PICKS + 12), figure_mean ? 0 : FIGURE_MOVERS); }
uint figure_place(uint i) { return FIGURE_TABLE + (i & (FIGURE_SLOTS - 1)) * FIGURE_SLOT; }
int3 figure_cell(float3 p) { return int3(floor(p / FIGURE_CELL)); }
uint figure_key(int3 c, uint side) { return ((uint(c.x) & 255) | (uint(c.y) & 255) << 8 | (uint(c.z) & 31) << 16 | side << 21 | 1u << 23) << 8; }
uint figure_first(uint key) { return ((key >> 8) * 2654435761u) >> 22; }
// Which of the frame's two rounds of `figure_home` this is (`count` 1, 2): a place taken in this one has no point to read yet.
uint figure_when() { return (value * 2 + count) & 255; }
uint figure_find(uint key) {
    uint at = figure_first(key);
    [loop] for (uint i = 0; i < 8; i++) {
        uint k = tree.Load(figure_place(at + i));
        if ((k & ~255u) == key) return (at + i) & (FIGURE_SLOTS - 1);
        if (k == 0) break;
    }
    return HOME_NONE;
}
// The place's slot, taken for it where it has none; `mine`: by this thread, `ready`: its point can be read.
uint figure_take(uint key, float3 at, out bool mine, out bool ready) {
    uint first = figure_first(key), now = figure_when();
    mine = false;
    ready = false;
    [loop] for (uint pass = 0; pass < 3; pass++) {
        [loop] for (uint i = 0; i < 8; i++) {
            uint s = (first + i) & (FIGURE_SLOTS - 1), a = figure_place(s), k = tree.Load(a), was;
            // (One taken in this round is somebody's, though what stands for its last use is still the one's before.)
            bool own = (k & ~255u) == key, old = k != 0 && (k & 255) != now && value - tree.Load(a + PLACE_SEEN) > FIGURE_LIFE;
            if (own && !old) { ready = (k & 255) != now; return s; }
            // (Its own of long ago is taken anew: a door may be shut since, and the cells' names repeat.)
            if (!own && (pass == 0 || !(k == 0 || (pass == 2 && old)))) continue;
            tree.InterlockedCompareExchange(a, k, key | now, was);
            if (was == k) {
                tree.Store(a + PLACE_SEEN, value);
                tree.Store2(a + PLACE_LIT, uint2(0, 0));
                tree.Store3(a + PLACE_POINT, asuint(at));
                tree.Store(a + PLACE_TIMES, 0);
                tree.Store4(a + PLACE_NEXT, uint4(0, 0, 0, 0));
                tree.Store4(a + PLACE_JOINED, uint4(0, 0, 0, 0));
                mine = true;
                return s;
            }
            if ((was & ~255u) == key) return s;
        }
    }
    return HOME_NONE;
}
// The share of new light a surface has had by now that was last lit when the place was (its turn: `cache_list`).
float figure_share(uint since) {
    bool quick = (hygiene & HY_RESET) != 0 || abs(asfloat(sky.Load(KEPT_CLOCK + 8))) >= 4;
    float turn = max(sky.Load(LISTS_AT + 12), 1u);
    return 1 - pow(max(1 - (quick ? 0.5 : fill_share), 1e-6), min(float(since), 1e4) / turn);
}
// Whether a place holds light, and light that is not to be thrown away with the next.
bool figure_lit(uint a) {
    uint tick = tree.Load(a + PLACE_TICK);
    uint2 clock = kept_clock();
    return tree.Load(a + PLACE_TIMES) != 0 && tick >= clock.y && clock.x - tick <= KEPT_LIFE;
}
bool figure_new(uint a) { return !figure_lit(a) || figure_share(value - tree.Load(a + PLACE_LIT)) > 0.9; }
// Whether nothing of the tree is between two places in the world. Where the tree is not whole yet on the way there, what is between is
// not known: no.
bool figure_sees(uint lane, bool on, float3 from, float3 to) {
    float3 way = to - from, unused_face;
    float far = length(way), most = max(far - 0.01, 0);
    uint root = tree.Load(0);
    float3 start = from - eye() + tree_shift(), along = way / max(far, 1e-6) + 1e-7;
    bool whole = far <= 0.02 || tree_open(start, along) >= most;
    tree_of_person = true;
    bool closed = tree_walk(lane, on && whole && root != 0 && far > 0.02, root, start, along, true, most, unused_face);
    return on && whole && !closed && !tree_unknown;
}

// 1. The place of each probe on what moves: a thread a probe, twice over. The second time is for those whose place another thread
// took in the first, whose point could not be read yet.
[WaveSize(32)]
[numthreads(64, 1, 1)]
void figure_home(uint3 id : SV_DispatchThreadID, uint gi : SV_GroupIndex)
{
    uint at = FIGURE_HOMES + id.x * 4;
    bool on = id.x < figure_movers() && (count == 1 || tree.Load(at) == HOME_PENDING);
    uint p = on ? min(tree.Load(CACHE_PICKS + 16 + id.x * 4), probes - 1) : 0;
    uint3 w = records.Load3(p * 12);
    float3 x = cache_place(w, unpack_normal(w.z));
    int3 c = figure_cell(x);
    uint home = HOME_NONE;
    bool look = on;
    [loop] for (uint side = 0; side < FIGURE_SIDES && WaveActiveAnyTrue(look); side++) {
        bool mine = false, ready = false;
        uint s = HOME_NONE;
        if (look) s = figure_take(figure_key(c, side), x, mine, ready);
        bool there = look && s != HOME_NONE;
        if (there && mine) home = s;
        if (there && !mine && !ready) home = HOME_PENDING;
        bool sees = figure_sees(gi, there && ready, x, there && ready ? asfloat(tree.Load3(figure_place(s) + PLACE_POINT)) : x);
        if (sees) home = s;
        look = look && home == HOME_NONE;
    }
    if (!on) return;
    [branch] if (home < FIGURE_SLOTS) {
        uint a = figure_place(home), nth, used, was;
        tree.InterlockedAdd(a + PLACE_PROBES, 1, nth);
        tree.Store(a + PLACE_SEEN, value);
        if (nth == 0) {
            tree.InterlockedAdd(FIGURE_AT + 4, 1, used);
            if (used < FIGURE_USED) tree.Store(FIGURE_USES + used * 4, home);
            if (figure_new(a)) tree.InterlockedAdd(FIGURE_AT + 8, 1, was);
        }
        home |= nth << 10;
    }
    tree.Store(at, home);
}

// 2. Which of them are traced: of a place's probes two, others in each frame; of a new one's up to eight; with many places these
// take turns. And those without a place.
[numthreads(64, 1, 1)]
void figure_pick(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= figure_movers()) return;
    uint home = tree.Load(FIGURE_HOMES + id.x * 4), nth;
    if (home >= HOME_ALONE) {
        tree.InterlockedAdd(FIGURE_AT + 12, 1, nth);
        // (Those too whose place another took in the second round: with three sides and more in a cell, in their first frame. More than
        // so many take turns.)
        if (!has_turn(nth, tree.Load(FIGURE_ALONE_LAST), FIGURE_ALONE)) return;
        tree.InterlockedAdd(FIGURE_AT, 1, nth);
        if (nth >= FIGURE_PICKED) return;
        tree.Store(FIGURE_HOMES + id.x * 4, HOME_ALONE);
        tree.Store(FIGURE_PICKS + nth * 4, min(tree.Load(CACHE_PICKS + 16 + id.x * 4), probes - 1) | 1u << 31);
        return;
    }
    uint s = home & (FIGURE_SLOTS - 1), k = home >> 10, a = figure_place(s), all_of = max(tree.Load(a + PLACE_PROBES), 1u);
    uint2 n = tree.Load2(FIGURE_AT + 4);
    bool picked;
    if (figure_new(a)) {
        uint want = clamp(FIGURE_ALL / max(n.y, 1u), 1u, FIGURE_WANT_NEW), step = max(all_of / want, 1u);
        picked = k % step == 0 && k / step < want;
    } else {
        uint turn = max((n.x * FIGURE_WANT + FIGURE_ALL - 1) / FIGURE_ALL, 1u);
        picked = (s + value) % turn == 0 && (k + (value / turn) * FIGURE_WANT) % all_of < FIGURE_WANT;
    }
    if (!picked) return;
    tree.InterlockedAdd(FIGURE_AT, 1, nth);
    if (nth < FIGURE_PICKED) tree.Store(FIGURE_PICKS + nth * 4, min(tree.Load(CACHE_PICKS + 16 + id.x * 4), probes - 1) | s << 17);
}
// 3. The dispatches behind the walk (`words`: the trace's, past its own three): the picks, the places in use, the probes.
[numthreads(1, 1, 1)]
void figure_args()
{
    uint2 n = min(tree.Load2(FIGURE_AT), uint2(FIGURE_PICKED, FIGURE_USED));
    words.Store3(64, uint3(n.x, 1, 1));
    words.Store3(76, uint3(n.y, 1, 1));
    words.Store3(88, uint3(figure_movers(), 1, 1));
}

groupshared float3 figure_light[64];
groupshared float3 figure_way[64];
// 4. What a picked probe's rays got, into its place: a group a probe. A side counts only the rays that look to it.
[numthreads(64, 1, 1)]
void figure_add(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    uint item = tree.Load(FIGURE_PICKS + min(gid.x, FIGURE_PICKED - 1) * 4), p = min(item & 0x1ffff, probes - 1), a = figure_place(item >> 17);
    uint3 w = records.Load3(p * 12);
    figure_light[gi] = sun_held(un_e5(words.Load((p * 64 + gi) * 8)), cache_most());
    figure_way[gi] = texel_direction_at(float2(gi & 7, gi >> 3) + ray_offset_of(p, w), unpack_normal(w.z));
    GroupMemoryBarrierWithGroupSync();
    if (gi > 5 || (item >> 31) != 0) return;
    float4 sum = 0;
    for (uint i = 0; i < 64; i++) sum += max(dot(figure_way[i], CACHE_SIDES[gi]), 0) * float4(figure_light[i], 1);
    uint4 q = uint4(clamp(sum.rgb / cache_unit(), 0, 64 * cache_most() / cache_unit()) * CACHE_UNIT + 0.5, sum.a * FIGURE_WEIGHT + 0.5);
    uint at = a + PLACE_SUMS + gi * 16, was;
    tree.InterlockedAdd(at, q.x, was);
    tree.InterlockedAdd(at + 4, q.y, was);
    tree.InterlockedAdd(at + 8, q.z, was);
    tree.InterlockedAdd(at + 12, q.w, was);
}
// 5. The sums into the light the places hold: a thread a slot.
[numthreads(64, 1, 1)]
void figure_settle(uint3 id : SV_DispatchThreadID)
{
    uint a = figure_place(id.x);
    tree.Store(a + PLACE_PROBES, 0);
    float unit = cache_unit() / (CACHE_UNIT * max(asfloat(k_now.Load(4)), 1e-20));
    uint times = figure_new(a) ? 0 : tree.Load(a + PLACE_TIMES), next = times;
    float share = figure_share(value - tree.Load(a + PLACE_LIT));
    bool lit = false;
    [loop] for (uint f = 0; f < 6; f++) {
        uint4 sum = tree.Load4(a + PLACE_SUMS + f * 16);
        if (sum.w == 0) continue;
        tree.Store4(a + PLACE_SUMS + f * 16, uint4(0, 0, 0, 0));
        if (sum.w < uint(FIGURE_LOOKED * FIGURE_WEIGHT)) continue;
        uint often = times >> (f * 5) & 31, at = a + PLACE_LIGHT + f * 12;
        float3 now = float3(sum.xyz) * unit * (FIGURE_WEIGHT / sum.w);
        if (often != 0) now = lerp(asfloat(tree.Load3(at)), now, max(share, 1.0 / (often + 1)));
        tree.Store3(at, asuint(scrubbed(max(now, 0))));
        next = (next & ~(31u << (f * 5))) | min(often + 1, 31u) << (f * 5);
        lit = true;
    }
    if (lit) {
        tree.Store2(a + PLACE_LIT, uint2(value, kept_clock().x));
        tree.Store(a + PLACE_TIMES, next);
    }
    if (id.x == 0) {
        tree.Store(FIGURE_ALONE_LAST, tree.Load(FIGURE_AT + 12));
        tree.Store4(FIGURE_AT, uint4(0, 0, 0, 0));
    }
}

groupshared uint figure_there[4];
groupshared uint figure_clear[4];
// 6. Which of the places next to it each one sees: a group a place in use, a thread two neighbours. Asked where another has come or
// gone, and now and then, for the doors.
[WaveSize(32)]
[numthreads(64, 1, 1)]
void figure_join(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    uint s = tree.Load(FIGURE_USES + min(gid.x, FIGURE_USED - 1) * 4), a = figure_place(s), was;
    float3 from = asfloat(tree.Load3(a + PLACE_POINT));
    [unroll] for (uint z = 0; z < 4; z++) if (gi == z) { figure_there[z] = 0; figure_clear[z] = 0; }
    GroupMemoryBarrierWithGroupSync();
    uint2 other = HOME_NONE, k = 0, side = 0;
    [unroll] for (uint i = 0; i < 2; i++) {
        uint nth = gi + i * 64;
        if (nth >= 26 * FIGURE_SIDES) continue;
        k[i] = nth % 26 + (nth % 26 >= 13 ? 1 : 0);
        side[i] = nth / 26;
        other[i] = figure_find(figure_key(figure_cell(from) + int3(k[i] % 3, k[i] / 3 % 3, k[i] / 9) - 1, side[i]));
        if (other[i] != HOME_NONE && value - tree.Load(figure_place(other[i]) + PLACE_SEEN) > FIGURE_FRESH) other[i] = HOME_NONE;
        if (other[i] != HOME_NONE) InterlockedOr(figure_there[side[i]], 1u << k[i], was);
    }
    GroupMemoryBarrierWithGroupSync();
    uint4 there = uint4(figure_there[0], figure_there[1], figure_there[2], figure_there[3]);
    bool asks = any(tree.Load4(a + PLACE_NEXT) != there) || (value + s) % 16 == 0;
    [loop] for (uint j = 0; j < 2; j++) {
        bool on = asks && other[j] != HOME_NONE;
        if (figure_sees(gi, on, from, on ? asfloat(tree.Load3(figure_place(other[j]) + PLACE_POINT)) : from)) InterlockedOr(figure_clear[side[j]], 1u << k[j], was);
    }
    GroupMemoryBarrierWithGroupSync();
    if (gi != 0 || !asks) return;
    tree.Store4(a + PLACE_NEXT, there);
    tree.Store4(a + PLACE_JOINED, uint4(figure_clear[0], figure_clear[1], figure_clear[2], figure_clear[3]));
}

groupshared float4 figure_near[32][6];
groupshared float4 figure_face[6];
groupshared float2 figure_gain[64];
groupshared bool figure_held;
// 7. The light of the places about it, for each probe on what moves: a group a probe, a thread a ray.
[numthreads(64, 1, 1)]
void figure_read(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    uint nth = min(gid.x, FIGURE_MOVERS - 1), p = min(tree.Load(CACHE_PICKS + 16 + nth * 4), probes - 1), home = tree.Load(FIGURE_HOMES + nth * 4);
    uint3 w = records.Load3(p * 12);
    float3 n = unpack_normal(w.z);
    float inv_k = asfloat(k_now.Load(4));
    if (gi < 8 * FIGURE_SIDES) {
        // Its own place, and of the seven others nearest those its own sees.
        float3 x = cache_place(w, n), q = x / FIGURE_CELL - 0.5;
        int3 c = int3(floor(q)) + int3(gi & 1, (gi >> 1) & 1, (gi >> 2) & 1), d = c - figure_cell(x) + 1;
        float3 r = saturate(1 - abs(q - c));
        uint side = gi >> 3, k = uint(clamp(d.x + d.y * 3 + d.z * 9, 0, 26)), s = HOME_NONE;
        if (home < HOME_ALONE) {
            if (k == 13) { if (side == 0) s = home & (FIGURE_SLOTS - 1); }
            else if ((tree.Load(figure_place(home) + PLACE_JOINED + side * 4) >> k & 1) != 0) s = figure_find(figure_key(c, side));
        }
        uint a = figure_place(s), times = s != HOME_NONE && figure_lit(a) ? tree.Load(a + PLACE_TIMES) : 0;
        float weight = r.x * r.y * r.z + 1e-3;
        [unroll] for (uint f = 0; f < 6; f++) {
            uint often = times >> (f * 5) & 31;
            figure_near[gi][f] = often != 0 ? weight * min(often, 4u) * float4(asfloat(tree.Load3(a + PLACE_LIGHT + f * 12)), 1) : 0;
        }
    }
    GroupMemoryBarrierWithGroupSync();
    if (gi < 6) {
        float4 sum = 0;
        for (uint i = 0; i < 8 * FIGURE_SIDES; i++) sum += figure_near[i][gi];
        figure_face[gi] = sum.w > 0 ? float4(sum.rgb / sum.w, 1) : 0;
    }
    GroupMemoryBarrierWithGroupSync();
    if (gi == 0) {
        // A side nothing here looks to takes the mean of the others; without any, the rooms' mean.
        float4 all_of = 0, held = cache_rest();
        uint f;
        [unroll] for (f = 0; f < 6; f++) all_of += figure_face[f];
        figure_held = all_of.w > 0;
        float3 rest = all_of.w > 0 ? all_of.rgb / all_of.w : held.w > 0 && all(abs(held.rgb) < 1e20) ? held.rgb : 0;
        [unroll] for (f = 0; f < 6; f++) if (figure_face[f].w == 0) figure_face[f] = float4(rest, 1);
    }
    GroupMemoryBarrierWithGroupSync();
    float3 d = texel_direction(uint2(gi & 7, gi >> 3), n), d2 = d * d, n2 = n * n;
    float3 light = d2.x * figure_face[d.x < 0 ? 1 : 0].rgb + d2.y * figure_face[d.y < 0 ? 3 : 2].rgb + d2.z * figure_face[d.z < 0 ? 5 : 4].rgb;
    figure_gain[gi] = max(dot(d, n), 0) * float2(dot(light, LUMA), 1);
    GroupMemoryBarrierWithGroupSync();
    [unroll] for (uint s2 = 32; s2 > 0; s2 >>= 1) {
        if (gi < s2) figure_gain[gi] += figure_gain[gi + s2];
        GroupMemoryBarrierWithGroupSync();
    }
    if (!(inv_k > 0 && inv_k < 1e20) || home == HOME_ALONE) return;
#ifdef TITLE_LIGHT
    // (Without a place, and its turn for rays of its own has not come, or no place about it was lit yet: it keeps what stands there,
    // for there is no rooms' mean.)
    if (home >= HOME_ALONE || !figure_held) return;
#endif
    // (What falls on the surface stays what it was, as in `cache_read`.)
    float falls = dot(n2.x * figure_face[n.x < 0 ? 1 : 0].rgb + n2.y * figure_face[n.y < 0 ? 3 : 2].rgb + n2.z * figure_face[n.z < 0 ? 5 : 4].rgb, LUMA);
    float spread = figure_gain[0].x / max(figure_gain[0].y, 1e-6);
    light *= spread > 0 ? clamp(falls / spread, 0.5, 2) : 1;
    words.Store2((p * 64 + gi) * 8, uint2(e5(scrubbed(light * inv_k)), asuint(FAR_T)));
}
