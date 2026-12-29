// The light kept on surfaces (`LARP_SWRT_CACHE`, `screenprobes/rays.rs`; part of `swrt.hlsl`): each piece of a room's surfaces,
// a quarter of a metre wide and facing one of six ways, keeps the light that comes to it from six directions. In a frame only the
// probes whose piece has its turn are traced and walked, as many as the frame's rays allow (`count`, in probes), and those on a
// piece that holds nothing yet. What they got goes into their pieces; then every probe in the room takes the light of the pieces
// about it, traced or not. So a surface's light does not hang on which probe stood on it in which frame.
// People, vehicles and the player's figure move: their probes are traced every frame and take their own light.
//
// In the tree's buffer before its last 256 KB (`swrt_even`):
// - the pieces, 48 bytes each in a table by hash: the light from +x, -x, +y, -y, +z, -z (R9G9B9E5, the scene's units), which piece
//   it is, when it was last lit (as the kept light's clock, 20 bits), how often its sky was asked (4) and how often it was lit (8),
//   how much it sees from each side of the outside low and high (`cache_sky`, twelve bytes), a point on it within its cell;
// - this frame's sums for each, 80 bytes, the last word the frame its sky was last asked in;
// - the picks: their number, the probes that could have been picked, the frames a turn takes, those picked whatever the turn;
//   then the probes.
// reach tree in cache_pick, cache_list, cache_add, cache_settle, cache_sky, cache_read: tree_bytes
// reach sky in cache_pick, cache_list, cache_add, cache_settle, cache_sky, cache_read: SKY_END
// reach words in cache_pick, cache_add, cache_sky, cache_read: probes * 512
static const uint CACHE_SLOTS = 32768;
static const uint CACHE_SLOT = 48;
static const uint CACHE_SUM = 80;
static const float CACHE_CELL = 0.25;
#define CACHE_AT (tree_bytes - 5242880u)
#define CACHE_SUMS (CACHE_AT + CACHE_SLOTS * CACHE_SLOT)
#define CACHE_PICKS (CACHE_SUMS + CACHE_SLOTS * CACHE_SUM)
// A piece's share of new light each time it is lit, once it has been lit that often; and the most frames of a turn.
static const float CACHE_SHARE = 0.25;
static const uint CACHE_TURNS = 16;
// The most probes on what moves a frame.
static const uint CACHE_MOVING = 1024;
// The same where they read places in the air (`swrt_figure.hlsli`, with FIGURE_PLACES), those of them that are traced, and where
// the words for it are.
static const uint FIGURE_MOVERS = 4096;
static const uint FIGURE_PICKED = 384;
#define FIGURE_AT (CACHE_PICKS + 16 + LISTED * 4 + 16)
// Counts that only grow, for the title's light's line in the log: probes whose piece found no place, a room's and the street's; and
// the places taken in each frame, in either table.
#define CACHE_LOST (FIGURE_AT - 16)
#define CACHE_TAKEN (FIGURE_AT - 8)
#define FIGURE_HOMES (FIGURE_AT + 64)
// And a few words behind the places of what moves, before the last 256 KB. Of them the last four are the sun's: whether every cell of the
// title's cache that can has its answer (`swrt_sun.hlsli`).
#define SPARE_AT (tree_bytes - 262144u - 64u)
// (1: day, for the passes that see no light kept, as the last picks found it.)
#define DAY_THERE (SPARE_AT + 44)
#define SUN_THERE (SPARE_AT + 48)
// Whether a light in the rooms was switched, by what the same pieces had before (`switch_found`): the pieces lit in this while and those
// clearly brighter than before (in the upper half); those clearly darker, with the frames of the while, what the last one said and how
// many switches there were (six bits, round and round); and from when on what a piece has is of now, in 8 ticks (20 bits), with when the
// last switch was (its low 8), whether that is not long ago, and whether it waits.
#define SWITCH_SEEN (SPARE_AT + 52)
#define SWITCH_DARKER (SPARE_AT + 56)
#define SWITCH_AT (SPARE_AT + 60)
// In that head: the last frame's probes without a place; the probes on what moves this frame has come to yet, and those of the last.
#define FIGURE_ALONE_LAST (FIGURE_AT + 16)
#define MOVING_SEEN (FIGURE_AT + 20)
#define MOVING_LAST (FIGURE_AT + 24)
// Whether the `nth` of what there were `last` of in the last frame has its turn in this one, `most` a frame.
bool has_turn(uint nth, uint last, uint most) { return last <= most || (nth + value * most) % last < most; }
#define FIGURE_PICKS (FIGURE_HOMES + FIGURE_MOVERS * 4)
// `LARP_SWRT_FIGURE=mean`, to time the rays without what moves: it takes the rooms' mean light.
#define figure_mean ((fill & (1u << 20)) != 0)
static const float CACHE_UNIT = 1024;
// The most one ray counts for, in the rooms' mean light.
static const float CACHE_MOST = 40;
static const float3 CACHE_SIDES[6] = { float3(1, 0, 0), float3(-1, 0, 0), float3(0, 1, 0), float3(0, -1, 0), float3(0, 0, 1), float3(0, 0, -1) };

uint cache_side(float3 n) {
    float3 a = abs(n);
    uint axis = a.z >= max(a.x, a.y) ? 2 : a.x >= a.y ? 0 : 1;
    return axis * 2 + (n[axis] < 0 ? 1 : 0);
}
int3 cache_cell(float3 p) { return int3(floor(p / CACHE_CELL)); }
uint cache_key(int3 c, uint side) {
    return max(((uint(c.x) & 1023) | (uint(c.y) & 1023) << 10 | (uint(c.z) & 511) << 20) * 8 + side + 1, 1u);
}
#ifdef STREET_RAYS
// The street's pieces have a table of their own as large as the rooms', before it (`STREET_BYTES` in `crate::swrtstreet`): its slots are
// numbered on from the rooms'. Behind it the light of the street's rays of this frame, 64 words a probe, the other way round (0: none).
static const uint STREET_PROBES = 256;
#define STREET_AT (CACHE_AT - 4456448u)
#define STREET_SUMS (STREET_AT + CACHE_SLOTS * CACHE_SLOT)
#define STREET_LIGHT (STREET_SUMS + CACHE_SLOTS * CACHE_SUM)
uint cache_slot(uint i) { return i < CACHE_SLOTS ? CACHE_AT + i * CACHE_SLOT : STREET_AT + min(i - CACHE_SLOTS, CACHE_SLOTS - 1) * CACHE_SLOT; }
uint cache_sum(uint i) { return i < CACHE_SLOTS ? CACHE_SUMS + i * CACHE_SUM : STREET_SUMS + min(i - CACHE_SLOTS, CACHE_SLOTS - 1) * CACHE_SUM; }
#else
uint cache_slot(uint i) { return CACHE_AT + i * CACHE_SLOT; }
uint cache_sum(uint i) { return CACHE_SUMS + i * CACHE_SUM; }
#endif
uint cache_first(uint key) { return (key * 2654435761u) >> 17; }
bool cache_lit(uint state, uint2 clock) {
    uint when = state >> 12;
    return when != 0 && when >= clock.y && clock.x - when <= KEPT_LIFE;
}
#ifdef TITLE_LIGHT
// `LARP_SWRT_SWITCH=0`: a switch is what the picture says (`kept_means`), after which a piece takes in its next light by half.
#define switch_by_pieces ((fill & (1u << 22)) == 0)
#endif
#ifdef AFTER_CUT
// `LARP_SWRT_SEEN_AGAIN=1` (`crate::screenprobes::aftercut`), in a program of its own: the frame the last camera cut was told in, for some
// seconds after it (else 0). At its first look since then, and at no other, a piece whose light is clearly another takes it whole. By
// quarters, a turn of up to 16 frames apart, a wall a cut brings back had an earlier view's light for some seconds. A room's piece keeps
// the frame of its last look at byte 36, which is the sky's (`cache_sky`) without the title's light alone.
#define cut_frame g4_unused1
static const float CUT_CLEAR = 0.5;         // stops
#endif
// Whether a room's piece may be read. With the title's light what it had before a light was switched still stands until it is lit
// again, which is then soon: the title's own light forgets nothing there, and a picture that changes because the camera turns must not
// leave the walls behind it without any.
bool cache_stands(uint state, uint2 clock) {
#ifdef TITLE_LIGHT
    uint when = state >> 12;
    return when != 0 && clock.x - when <= KEPT_LIFE;
#else
    return cache_lit(state, clock);
#endif
}
// Whether what a room's piece has is of now, and not of before a switch.
bool cache_fresh(uint state, uint2 clock) {
#ifdef TITLE_LIGHT
    if (switch_by_pieces) return cache_stands(state, clock) && state >> 12 >= (tree.Load(SWITCH_AT) & 0xfffff);
#endif
    return cache_lit(state, clock);
}
static const uint CACHE_NONE = 0xffffffffu;
#ifdef TITLE_LIGHT
// With the title's light no surface is left black for want of a piece. A full table gives the place of the piece longest unlit, once
// that is so many times 8 ticks (1.9 seconds: longer than a turn, unless many more are due than there are rays); a probe with no lit piece next to it takes those of its surface
// farther off (`cache_read`); and where there are none either, the mean of the pieces lit in the last frames. At SPARE_AT: this frame's
// sums and their number, the mean and whether there is one, the exposure the sums were made under.
static const uint CACHE_SPARE = 7;
#define CACHE_MEAN SPARE_AT
// The probes due this frame, and in the last.
#define CACHE_DUE (SPARE_AT + 36)
static const float MEAN_STEP = 8;
float3 mean_of_sums() {
    uint4 s = tree.Load4(CACHE_MEAN);
    return float3(s.rgb) * (MEAN_STEP / 64 / CACHE_UNIT) / (max(s.w, 1u) * max(asfloat(tree.Load(CACHE_MEAN + 32)), 1e-20));
}
void mean_add(uint3 light) {
    uint was;
    tree.InterlockedAdd(CACHE_MEAN, light.r, was);
    tree.InterlockedAdd(CACHE_MEAN + 4, light.g, was);
    tree.InterlockedAdd(CACHE_MEAN + 8, light.b, was);
    tree.InterlockedAdd(CACHE_MEAN + 12, 1, was);
}
// (After a cut the last frames were of somewhere else: this frame's own.)
float3 cache_mean() {
    float4 held = asfloat(tree.Load4(CACHE_MEAN + 16));
    float3 v = held.w > 0 ? held.rgb : mean_of_sums();
    return all(abs(v) < 1e20) ? max(v, 0) : 0;
}
// The last frame's sums into the mean, before this frame's are made.
void mean_settle() {
    float4 held = asfloat(tree.Load4(CACHE_MEAN + 16));
    float3 now = mean_of_sums();
    if ((hygiene & HY_RESET) != 0) held = 0;
    else if (tree.Load(CACHE_MEAN + 12) != 0 && all(abs(now) < 1e20)) held = float4(held.w > 0 && all(abs(held.rgb) < 1e20) ? lerp(held.rgb, now, 0.25) : now, 1);
    tree.Store4(CACHE_MEAN, uint4(0, 0, 0, 0));
    tree.Store4(CACHE_MEAN + 16, asuint(held));
    tree.Store(CACHE_MEAN + 32, k_now.Load(4));
}
#endif
#ifdef TITLE_LIGHT
// A light switched for good, told from a turn of the camera: every piece that is lit again is held against what it had itself, wherever
// it is, so a view that changes says nothing. When of the pieces lit in one turn of them all two in five more got clearly brighter than
// darker, or the other way round, and in the turn after it again, then all that was lit before is old: each piece takes its next light
// whole, also one that comes into view a minute later. A piece's own light goes on at its usual share meanwhile. Once a frame, before
// any is lit.
//
// A lamp that flickers, a television: only the first switch after a while of rest makes what is in view old at once. The ones behind it
// leave that to its usual share, wait until all in view was lit again, and then make old only what was not: so however often they
// come, no light grows grainy by them and no more rays are asked for.
static const float SWITCH_CLEAR = 0.3;      // stops
static const uint SWITCH_LEAST = 48;        // pieces a while needs, or it goes on
static const uint SWITCH_RESTS = 8;         // of 8 ticks: two seconds
static const uint SWITCH_WAITS = 3;
static const float SWITCH_HOLD = 2;
static const uint SWITCH_TURNS = 8;
void switch_found() {
    uint seen = tree.Load(SWITCH_SEEN), darker = tree.Load(SWITCH_DARKER), pieces_lit = seen & 0xffff, times = darker >> 26;
    uint frames = min((darker >> 16 & 0xff) + 1, 255), said = darker >> 24 & 3;
    uint clock = kept_clock().x, held = tree.Load(SWITCH_AT), from = held & 0xfffff, last = held >> 20 & 0xff;
    bool rests = (held >> 28 & 1) != 0, waits = (held >> 29 & 1) != 0;
    // (The clock begins anew where the light is changed while the game runs: nothing is of before then.)
    if (from > clock + 1) { from = 0; rests = false; waits = false; }
    uint ago = (clock - last) & 0xff;
    if (waits && ago >= SWITCH_WAITS) { from = clock - min(ago, clock) + 1; waits = false; }
    if (ago >= SWITCH_RESTS) rests = false;
    bool goes_on = (frames < max(tree.Load(CACHE_PICKS + 8), 2u) || pieces_lit < SWITCH_LEAST) && frames < 60 && pieces_lit < 0x4000;
    if ((hygiene & HY_RESET) != 0) tree.Store2(SWITCH_SEEN, uint2(0, times << 26));
    else if (goes_on) tree.Store(SWITCH_DARKER, (darker & 0xffff) | frames << 16 | said << 24 | times << 26);
    else {
        int more = int(seen >> 16) - int(darker & 0xffff);
        uint says = pieces_lit < SWITCH_LEAST || abs(more) * 5 < int(pieces_lit) * 2 ? 0 : more > 0 ? 1 : 2;
        if (says != 0 && says == said) {
            // (What this very step of the clock has lit already is of before too.)
            if (rests) waits = true;
            else from = clock + 1;
            last = clock & 0xff;
            rests = true;
            times = (times + 1) & 63;
            says = 0;
        }
        tree.Store2(SWITCH_SEEN, uint2(0, says << 24 | times << 26));
    }
    tree.Store(SWITCH_AT, from | last << 20 | (rests ? 1u << 28 : 0) | (waits ? 1u << 29 : 0));
}
#endif
uint cache_find(uint key) {
    uint at = cache_first(key);
    [loop] for (uint i = 0; i < 8; i++) {
        uint k = tree.Load(cache_slot((at + i) & (CACHE_SLOTS - 1)) + 24);
        if (k == key) return (at + i) & (CACHE_SLOTS - 1);
        if (k == 0) break;
    }
    return CACHE_NONE;
}
// The piece's slot, taken for it where it has none: an empty one, or one not lit for twenty seconds.
uint cache_take(uint key, uint2 clock) {
    uint at = cache_first(key);
#ifdef TITLE_LIGHT
    // (An empty one, or the one longest unlit that has no light to settle in this frame. Again where another was quicker.)
    [loop] for (uint again = 0; again < 8; again++) {
        uint best = CACHE_NONE, held = 0, age = CACHE_SPARE;
        [loop] for (uint j = 0; j < 8; j++) {
            uint s = (at + j) & (CACHE_SLOTS - 1);
            uint2 of = tree.Load2(cache_slot(s) + 24);
            uint adds = tree.Load(cache_sum(s) + 72);
            if (of.x == key) return s;
            uint old = of.x == 0 ? 0xffffffffu - j : clock.x - min(of.y >> 12, clock.x);
            if (old > age && (of.x == 0 || adds == 0)) { best = s; held = of.x; age = old; }
        }
        if (best == CACHE_NONE) return CACHE_NONE;
        uint a = cache_slot(best), was;
        tree.InterlockedCompareExchange(a + 24, held, key, was);
        if (was == key) return best;
        if (was != held) continue;
        // (Not lit yet, but from now on nobody else's.)
        tree.Store(a + 28, clock.x << 12);
        tree.Store3(a + 32, uint3(0, 0, 0));
        return best;
    }
    return CACHE_NONE;
#else
    [loop] for (uint pass = 0; pass < 3; pass++) {
        [loop] for (uint i = 0; i < 8; i++) {
            uint s = (at + i) & (CACHE_SLOTS - 1), a = cache_slot(s), k = tree.Load(a + 24), was;
            if (k == key) return s;
            uint when = tree.Load(a + 28) >> 12;
            if (pass == 0 || !(k == 0 || (pass == 2 && clock.x - when > 75))) continue;
            tree.InterlockedCompareExchange(a + 24, k, key, was);
            if (was == key) return s;
            if (was != k) continue;
            tree.Store(a + 28, 0);
            tree.Store3(a + 32, uint3(0, 0, 0));
            return s;
        }
    }
    return CACHE_NONE;
#endif
}
// What a probe stands on: 0 nothing of a room's, 1 what moves, 2 a piece of a surface.
uint cache_kind(uint3 w) {
    if (!(asfloat(w.y) >= 0)) return 0;
    int2 pixel = int2(w.x & 0x1fff, (w.x >> 13) & 0x1fff);
    if (!room_at(pixel)) return 0;
    return moves_of(stencil[clamp(pixel, 0, int2(render_size()) - 1)].g) ? 1 : 2;
}
// Whether it is night, for the passes that see no light kept (`swrt_fill.hlsli`, `swrt_world.hlsli`): as the last picks found it, or `every_args`.
#define STREET_NIGHT (FIGURE_AT + 28)
#ifdef STREET_RAYS
// The near street by night (`LARP_SWRT_STREET`, `crate::swrtstreet`): what stands outdoors within STREET_ENDS metres of the camera has
// pieces too, lit by the same rays and the same program as a room's. Their light comes in as they have been lit often enough and goes
// out towards the end; the rest of each ray is the light the trace gave it. Nothing in it hangs on where the player stands.
static const uint KIND_OUTDOORS = 3;
// Its own picks, apart from the rooms': the probes due, those that could have been, the frames a turn takes, those due in the last
// frame, the camera's speed, the first of the street's in the rays' list, those picked. The picks lie amid the rooms' and what moves'.
#define STREET_DUE (FIGURE_AT + 32)
#define STREET_SEEN (FIGURE_AT + 36)
#define STREET_TURN (FIGURE_AT + 40)
#define STREET_LAST (FIGURE_AT + 44)
#define STREET_SPEED (FIGURE_AT + 48)
#define STREET_FIRST (FIGURE_AT + 52)
#define STREET_PICKED (FIGURE_AT + 56)
#define STREET_PICKS (CACHE_PICKS + 16 + 65536 * 4)
static const uint STREET_TURNS = 32;
// A place may be taken from a piece this long unlit, in 8 ticks: 1.9 seconds. (No turn is as long.)
static const uint STREET_LIFE = 7;
// In a car, from so many metres a second on, the light goes back to the trace's, and from the second on no ray is spent: pieces come
// into view faster than they can be lit.
static const float STREET_SLOW = 8, STREET_FAST = 14;
// How much of it the speed takes, 0 to 1.
#define STREET_LOSS (FIGURE_AT + 60)
static const float STREET_FADES = 12, STREET_ENDS = 16;
// `LARP_SWRT_STREET_DRIVE=1`: the street keeps this light at any speed. What a car comes to is lit in time because
// - its pieces are wider the faster the camera is: up to a metre and two, for a quarter and a half on foot (STREET_LOSS then holds the steps, 0 to 2);
// - each probe lights the piece twice as wide about its own too, which stands in while the finer one is not known;
// - a piece is known by how many probes lit it, not by how many frames: one look at a wide one is many;
// - rays go to what lies a little past the end, before it counts.
// (Eight pieces about a place are read: from 28 m a second on light can come from up to some 3 m away along each axis, from a face outdoors that looks
// the same way; a wall's two sides share none, two fences beside each other can.)
// So how much of the light shows hangs on how well its piece is known, and not on the speed.
#define street_drives ((fill & (1u << 31)) != 0)
static const float STREET_NARROWS = 1;      // steps a second back to finer pieces: the wider ones stand until those are lit
static const float STREET_AHEAD = 0.15, STREET_AHEAD_MOST = 4;     // seconds of the way, and metres
// For the log (`swrtstreet/spells.rs`), behind the light of the street's rays: probes within STREET_FADES metres and those that show the rays'
// light more than half, which only grow; the camera's speed and the night's share, of now. (In the tree's buffer: `means` is the title's own here.)
#define STREET_COUNTS (STREET_LIGHT + STREET_PROBES * 256)
float street_steps(float speed) { return smoothstep(4, 12, speed) + smoothstep(14, 28, speed); }
float street_loss_now() { return street_drives ? 0 : asfloat(tree.Load(STREET_LOSS)); }
float street_ends() { return street_drives ? STREET_ENDS + min(asfloat(tree.Load(STREET_SPEED)) * STREET_AHEAD, STREET_AHEAD_MOST) : STREET_ENDS; }
// Pieces are twice as wide past this many metres; between the two both sizes are lit and read.
static const float STREET_WIDER = 7, STREET_WIDE = 9;
// How often a piece must have been lit before it counts, and until it counts whole.
static const float STREET_COMES = 3, STREET_WHOLE = 8;
// The rays' list has a place of its own, behind the trace's: the street's probes are in that one until its trace has run.
bool street_room() { return probes + 2048 <= LISTED; }
#define LIST_OF_RAYS (LIST_AT + (street_room() ? probes * 4 : 0))
#define LIST_RANK(nth) min(nth, 2047u)
float street_away(uint3 w) { return length(position(basis(), int2(w.x & 0x1fff, (w.x >> 13) & 0x1fff), asfloat(w.y), render_size())); }
uint street_kind(uint3 w) {
    if (has_stencil == 0 || !(asfloat(w.y) >= 0) || !street_room() || !(kept_night() > 0) || street_loss_now() >= 1 || street_away(w) >= street_ends()) return 0;
    int2 pixel = int2(w.x & 0x1fff, (w.x >> 13) & 0x1fff);
    return room_at(pixel) || moves_of(stencil[clamp(pixel, 0, int2(render_size()) - 1)].g) ? 0 : KIND_OUTDOORS;
}
// (The numbers of rooms' pieces leave 1 to 6 over eight: 7 is the street's.)
float street_wide(uint level) { return CACHE_CELL * (1u << level); }
// The two sizes in use at a distance, and how much of the second one is read there.
void street_sizes(float away, out uint2 levels, out float second) {
    second = smoothstep(STREET_WIDER, STREET_WIDE, away);
    levels = uint2(0, 1);
    if (!street_drives) return;
    float at = min(second + max(asfloat(tree.Load(STREET_LOSS)), 0), 3);
    levels.x = min(uint(at), 2u);
    levels.y = levels.x + 1;
    second = at - levels.x;
}
uint street_key(int3 c, uint side, uint level) {
    return ((uint(c.x) & 1023) | (uint(c.y) & 1023) << 10 | (uint(c.z) & 127) << 20 | side << 27 | level << 30) + 1;
}
uint street_find(uint key) {
    uint at = cache_first(key);
    [loop] for (uint i = 0; i < 8; i++) {
        uint s = CACHE_SLOTS + ((at + i) & (CACHE_SLOTS - 1)), k = tree.Load(cache_slot(s) + 24);
        if (k == key) return s;
        if (k == 0) break;
    }
    return CACHE_NONE;
}
// As `cache_take`, among the street's; a place that has light to settle in this frame is nobody else's.
uint street_take(uint key, uint2 clock) {
    uint at = cache_first(key);
    [loop] for (uint pass = 0; pass < 3; pass++) {
        [loop] for (uint i = 0; i < 8; i++) {
            uint s = CACHE_SLOTS + ((at + i) & (CACHE_SLOTS - 1)), a = cache_slot(s), k = tree.Load(a + 24), was;
            if (k == key) return s;
            uint when = tree.Load(a + 28) >> 12, adds = tree.Load(cache_sum(s) + 72);
            if (pass == 0 || !(k == 0 || (pass == 2 && clock.x - when > STREET_LIFE && adds == 0))) continue;
            tree.InterlockedCompareExchange(a + 24, k, key, was);
            if (was == key) return s;
            if (was != k) continue;
            tree.Store(a + 28, 0);
            return s;
        }
    }
    return CACHE_NONE;
}
// The light its sums count in: a fixed step too, eight times a room's, for lamps close to the pavement.
static const float STREET_UNIT = 1.0 / 8;
// Where a ray's light waits for its piece, by its probe's place in the rays' list.
// (0: none was left there; STREET_NO_ANSWER: the ray has none, which no light's word is.)
static const uint STREET_NO_ANSWER = 1;
static const uint STREET_ANSWERS = 16;
uint street_ray(uint nth, uint gi) { return STREET_LIGHT + (min(nth - tree.Load(STREET_FIRST), STREET_PROBES - 1) * 64 + gi) * 4; }
#else
#define LIST_OF_RAYS LIST_AT
#define LIST_RANK(nth) nth
#endif
// How open a side is, in a byte: by the root, or a window far off would be none.
uint sky_byte(float v, float chance) { return uint(clamp(sqrt(saturate(v)) * 255 + chance, 0, 255)); }
float sky_open(uint slot, uint k) { float v = (tree.Load(slot + 32 + (k & ~3u)) >> (8 * (k & 3)) & 255) / 255.0; return v * v; }
float3 cache_place(uint3 w, float3 n) {
    float z = asfloat(w.y);
    return eye() + position(basis(), int2(w.x & 0x1fff, (w.x >> 13) & 0x1fff), z, render_size()) + n * 0.02;
}
// The rooms' mean light, for what nothing else lights. With the title's light there is no such stand-in: it stays dark.
float4 cache_rest() {
#ifdef TITLE_LIGHT
    return 0;
#else
    return asfloat(sky.Load4(KEPT_HELD + 16));
#endif
}
// The light the sums count in: the rooms' mean, this frame's units. With the title's light a fixed step: that mean is of our own light,
// and where it was too dark a ray was cut at 40 times too little, by which the room, and with it the mean, stayed dark.
float cache_unit() {
#ifdef TITLE_LIGHT
    return 1.0 / 64;
#else
    float4 held = asfloat(sky.Load4(KEPT_HELD + 16));
    float l = dot(held.rgb, LUMA) * asfloat(k_now.Load(4));
    return held.w > 0 && l > 1e-6 && l < 1e20 ? l : 1;
#endif
}
// The most of one ray. (With the title's light only what the sums have room for: few rays that meet something close to a lamp bring
// much of a room's light, and what is cut off them is missing.)
float cache_most() {
#ifdef TITLE_LIGHT
    return 2000 * cache_unit();
#else
    return CACHE_MOST * cache_unit();
#endif
}

// Which probes are traced: a thread a probe, in the stead of the room's list of all.
[numthreads(64, 1, 1)]
void cache_pick(uint3 id : SV_DispatchThreadID)
{
    uint p = id.x;
    if (p >= probes) return;
#ifdef STREET_RAYS
    if (p == 0) tree.Store(STREET_NIGHT, asuint(street_room() ? kept_night() : 0));
#endif
#ifdef TITLE_LIGHT
    if (p == 0) {
        mean_settle();
        switch_found();
        tree.Store(DAY_THERE, kept_night() > 0 ? 0 : 1);
    }
#endif
    uint3 w = records.Load3(p * 12);
    uint kind = cache_kind(w), nth;
#ifdef STREET_RAYS
    if (kind == 0) kind = street_kind(w);
#endif
    if (kind == 0) return;
    // What moves has places of its own: taken from the frame's rays, one figure close by left the room next to none. The
    // surfaces have no more than twice the frame's rays, whatever comes into view.
    uint most = min(count * 2, LISTED);
#ifdef STREET_RAYS
    [branch] if (kind == KIND_OUTDOORS) {
        // The street's turns and picks are its own; more than there is room for take turns too, whoever comes first.
        tree.InterlockedAdd(STREET_SEEN, 1, nth);
        float3 n = unpack_normal(w.z), at = cache_place(w, n);
        float away = street_away(w), part;
        uint2 sizes;
        street_sizes(away, sizes, part);
        uint side = cache_side(n), level = street_drives ? sizes.x : away < STREET_WIDER ? 0 : 1;
        int3 c = int3(floor(at / street_wide(level)));
        uint s = street_find(street_key(c, side, level)), state = 0;
        if (s != CACHE_NONE) state = tree.Load(cache_slot(s) + 28);
        // (Of the two sizes both must be lit where both are read.)
        if ((street_drives || (level == 1 && away < STREET_WIDE)) && cache_lit(state, kept_clock())) {
            uint other = street_drives ? sizes.y : 0;
            s = street_find(street_key(int3(floor(at / street_wide(other))), side, other));
            uint too = 0;
            if (s != CACHE_NONE) too = tree.Load(cache_slot(s) + 28);
            state = !street_drives || !cache_lit(too, kept_clock()) || (too & 0xff) < (state & 0xff) ? too : state;
        }
        if (cache_lit(state, kept_clock()) && (!street_drives || (state & 0xff) >= uint(STREET_WHOLE)) && (uint(c.x + 2 * c.y + 3 * c.z) + side + value) % max(tree.Load(STREET_TURN), 1u) != 0) return;
        tree.InterlockedAdd(STREET_DUE, 1, nth);
        if (!has_turn(nth, tree.Load(STREET_LAST), STREET_PROBES)) return;
        tree.InterlockedAdd(STREET_PICKED, 1, nth);
        if (nth < STREET_PROBES) tree.Store(STREET_PICKS + nth * 4, p);
        return;
    }
#endif
    if (kind == 1) {
#ifdef TITLE_LIGHT
        // (More than there is room for take turns. Until its own comes a probe keeps what stands at its place in the picture: nothing
        // else lights it, and it would be black.)
#ifdef FIGURE_PLACES
        uint room = figure_mean ? 0 : FIGURE_MOVERS;
#else
        uint room = CACHE_MOVING;
#endif
        tree.InterlockedAdd(MOVING_SEEN, 1, nth);
        if (room != 0 && !has_turn(nth, tree.Load(MOVING_LAST), room)) return;
        tree.InterlockedAdd(CACHE_PICKS + 12, 1, nth);
        if (nth < room) tree.Store(CACHE_PICKS + 16 + nth * 4, p);
        if (room != 0) return;
#else
        tree.InterlockedAdd(CACHE_PICKS + 12, 1, nth);
#ifdef FIGURE_PLACES
        // (Those of `figure_pick` are traced, all of these take the light of the places about them.)
        if (nth < (figure_mean ? 0 : FIGURE_MOVERS)) {
#else
        if (nth < CACHE_MOVING) {
#endif
            tree.Store(CACHE_PICKS + 16 + nth * 4, p);
            return;
        }
#endif
        // (Not traced: the rooms' mean, or it would keep what another probe left there in an earlier frame.)
        float4 held = cache_rest();
        float inv_k = asfloat(k_now.Load(4));
        float3 mean = held.w > 0 && all(abs(held.rgb) < 1e20) && inv_k > 0 && inv_k < 1e20 ? held.rgb * inv_k : 0;
        for (uint i = 0; i < 64; i++) words.Store2((p * 64 + i) * 8, uint2(e5(scrubbed(mean)), asuint(FAR_T)));
        return;
    }
    bool due;
    {
        tree.InterlockedAdd(CACHE_PICKS + 4, 1, nth);
        float3 n = unpack_normal(w.z);
        int3 c = cache_cell(cache_place(w, n));
        uint side = cache_side(n), s = cache_find(cache_key(c, side));
        uint turn = max(tree.Load(CACHE_PICKS + 8), 1u);
        uint state = s != CACHE_NONE ? tree.Load(cache_slot(s) + 28) : 0;
#ifdef STREET_RAYS
        // (Of the two sizes both must be lit where both are read.)
        [branch] if (kind == KIND_OUTDOORS) {
            float away = street_away(w);
            uint level = away < STREET_WIDER ? 0 : 1;
            c = int3(floor(cache_place(w, n) / street_wide(level)));
            s = cache_find(street_key(c, side, level));
            state = s != CACHE_NONE ? tree.Load(cache_slot(s) + 28) : 0;
            if (level == 1 && away < STREET_WIDE && cache_lit(state, kept_clock())) {
                s = cache_find(street_key(int3(floor(cache_place(w, n) / street_wide(0))), side, 0));
                state = s != CACHE_NONE ? tree.Load(cache_slot(s) + 28) : 0;
            }
        }
#endif
#ifdef STREET_RAYS
        bool now = kind == KIND_OUTDOORS ? cache_lit(state, kept_clock()) : cache_fresh(state, kept_clock());
#else
        bool now = cache_fresh(state, kept_clock());
#endif
        due = !now || (uint(c.x + 2 * c.y + 3 * c.z) + side + value) % turn == 0;
    }
    if (!due) return;
#ifdef TITLE_LIGHT
    // (More than there are rays for take turns too: those without a place are due in every frame, and would leave the others none.)
    tree.InterlockedAdd(CACHE_DUE, 1, nth);
    if (!has_turn(nth, tree.Load(CACHE_DUE + 4), most)) return;
#endif
    tree.InterlockedAdd(CACHE_PICKS, 1, nth);
    // (From the picks' end. `cache_read` has a stand-in for the rest.)
    if (nth < most) tree.Store(CACHE_PICKS + 16 + (LISTED - 1 - nth) * 4, p);
}
[numthreads(64, 1, 1)]
void cache_list(uint3 id : SV_DispatchThreadID)
{
#ifdef FIGURE_PLACES
    uint most = min(count * 2, LISTED), first = min(tree.Load(FIGURE_AT), FIGURE_PICKED);
#else
    uint most = min(count * 2, LISTED), first = min(tree.Load(CACHE_PICKS + 12), CACHE_MOVING);
#endif
    uint n = min(first + min(tree.Load(CACHE_PICKS), most), LISTED);
#ifdef STREET_RAYS
    // What moves, then the rooms, then the street: at most its own, and no more than the rooms leave of what is theirs in the worst frame.
    uint rooms_end = min(n, 2048), theirs = min(tree.Load(CACHE_PICKS), most);
    n = min(rooms_end + min(min(tree.Load(STREET_PICKED), min(STREET_PROBES, count)), most - theirs), 2048);
    if (id.x == 0) tree.Store(STREET_FIRST, rooms_end);
#endif
    if (id.x == 0) {
        sky.Store(LISTS_AT + KIND_ROOM * 4, n);
        sky.Store(LISTS_AT + 12, max(tree.Load(CACHE_PICKS + 8), 1u));
    }
#ifdef FIGURE_PLACES
    if (id.x < first) { sky.Store(LIST_OF_RAYS + id.x * 4, tree.Load(FIGURE_PICKS + id.x * 4) & 0x1ffff); return; }
#endif
#ifdef STREET_RAYS
    if (id.x >= rooms_end) {
        if (id.x < n) sky.Store(LIST_OF_RAYS + id.x * 4, tree.Load(STREET_PICKS + (id.x - rooms_end) * 4));
        return;
    }
#endif
    if (id.x < n) sky.Store(LIST_OF_RAYS + id.x * 4, tree.Load(CACHE_PICKS + 16 + (id.x < first ? id.x : LISTED - 1 - (id.x - first)) * 4));
}

groupshared float3 cache_light[64];
groupshared float3 cache_way[64];
groupshared uint cache_into;
#ifdef TITLE_LIGHT
// The brightness of each, for the level by which a switch is told.
groupshared float cache_bright[64];
groupshared bool cache_lost;
#endif
#ifdef STREET_RAYS
groupshared uint street_into;
#endif
#ifdef RAY_WEIGHT
// `LARP_SWRT_RAY_WEIGHT`: a ray counts as the title's own filter of its probes' light (`CS_ScreenProbes_RadianceSpatialFilter`) has it
// count, by 1 / (1 + k L): L its light in the scene's units, k a twentieth of the exposure, which that filter reads from the picture of
// one texel that is bound here as `colour`. So a few very bright rays, the sun on a blind, do not outweigh the rest. Without the
// picture, with none or nothing sound in it, k is 0 and every ray counts the same.
float weight_scale() {
    float k = 0.05 * colour.Load(int3(0, 0, 0)).r * asfloat(k_now.Load(0));
    return k > 0 && k < 1e20 ? k : 0;
}
groupshared float cache_weight[64];
#endif
// What a traced probe's rays got, into its piece: a group a probe of the list.
[numthreads(64, 1, 1)]
void cache_add(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    uint nth = probe_of(gid);
    bool on = nth < sky.Load(LISTS_AT + KIND_ROOM * 4);
    uint p = on ? min(sky.Load(LIST_OF_RAYS + LIST_RANK(nth) * 4), probes - 1) : 0;
    uint3 w = records.Load3(p * 12);
    float3 n = unpack_normal(w.z);
#ifdef STREET_RAYS
    bool street = on && cache_kind(w) == 0 && street_kind(w) != 0;
    on = on && (street || cache_kind(w) == 2);
#else
    on = on && cache_kind(w) == 2;
#endif
    uint2 got = on ? words.Load2((p * 64 + gi) * 8) : 0;
    // (What came from outside is the sky's rays' to say, once there is a tree.)
    cache_light[gi] = on && !(sky_on && got.y >= asuint(FAR_T) && tree.Load(0) != 0) ? sun_held(un_e5(got.x), cache_most()) : 0;
#ifdef STREET_RAYS
    // (`title_take` leaves a street ray's light apart: the ray's own words stay the trace's. Taken once: in a frame the title does not
    // light there is none.)
    bool none = false, answered = true;
    [branch] if (street) {
        uint from = street_ray(nth, gi), got_light = tree.Load(from);
        answered = got_light != STREET_NO_ANSWER;
        cache_light[gi] = answered ? un_e5(~got_light) : 0;
        none = got_light == 0;
        tree.Store(from, 0);
    }
#endif
#ifdef TITLE_LIGHT
    cache_bright[gi] = dot(cache_light[gi], LUMA);
#endif
    cache_way[gi] = texel_direction_at(float2(gi & 7, gi >> 3) + ray_offset_of(p, w), n);
#ifdef STREET_RAYS
    // (No way at all: it looks to no side.)
    if (!answered) cache_way[gi] = 0;
#endif
#ifdef RAY_WEIGHT
    // (Rooms' rays alone.)
    float counts = 1 / (1 + weight_scale() * max(dot(cache_light[gi], LUMA), 0));
#ifdef STREET_RAYS
    if (street) counts = 1;
#endif
    cache_weight[gi] = counts;
#endif
    if (gi == 0) {
        cache_into = CACHE_NONE;
#ifdef TITLE_LIGHT
        cache_lost = false;
#endif
#ifdef STREET_RAYS
        street_into = CACHE_NONE;
        if (none) {
        } else if (street) {
            float away = street_away(w), part;
            float3 at = cache_place(w, n);
            uint2 sizes;
            street_sizes(away, sizes, part);
            uint side = cache_side(n), level = street_drives ? sizes.x : away < STREET_WIDER ? 0 : 1, other = street_drives ? sizes.y : 0;
            cache_into = street_take(street_key(int3(floor(at / street_wide(level))), side, level), kept_clock());
            if (cache_into == CACHE_NONE) { uint lost; tree.InterlockedAdd(CACHE_LOST + 4, 1, lost); }
            if (street_drives || (level == 1 && away < STREET_WIDE)) street_into = street_take(street_key(int3(floor(at / street_wide(other))), side, other), kept_clock());
            [unroll] for (uint two = 0; two < 2; two++) {
                uint into = two == 0 ? cache_into : street_into;
                uint3 q = uint3(frac(at / street_wide(two == 0 ? level : other)) * 255.99);
                if (into != CACHE_NONE) tree.Store(cache_slot(into) + 44, q.x | q.y << 8 | q.z << 16);
            }
        } else
#endif
        if (on) {
            float3 at = cache_place(w, n) / CACHE_CELL;
            cache_into = cache_take(cache_key(int3(floor(at)), cache_side(n)), kept_clock());
            if (cache_into != CACHE_NONE) {
                uint3 q = uint3(frac(at) * 255.99);
                tree.Store(cache_slot(cache_into) + 44, q.x | q.y << 8 | q.z << 16);
            }
#ifdef TITLE_LIGHT
            else { uint lost; tree.InterlockedAdd(CACHE_LOST, 1, lost); cache_lost = true; }
#endif
        }
    }
    GroupMemoryBarrierWithGroupSync();
#ifdef TITLE_LIGHT
    // (Without a place its light still counts in the mean that such a piece takes.)
    if (cache_lost) {
        if (gi != 0) return;
        float3 all_light = 0;
#ifdef RAY_WEIGHT
        float all_counts = 0;
        for (uint r = 0; r < 64; r++) { all_light += cache_weight[r] * cache_light[r]; all_counts += cache_weight[r]; }
        all_light *= 64 / all_counts;
#else
        for (uint r = 0; r < 64; r++) all_light += cache_light[r];
#endif
        mean_add(uint3(clamp(all_light / 64 / cache_unit(), 0, 2000) * (CACHE_UNIT / MEAN_STEP) + 0.5));
        return;
    }
#endif
#ifdef STREET_RAYS
    // (Where the first of the two has no place left the second is still lit.)
    if ((cache_into & street_into) == CACHE_NONE || gi > 6) return;
    // (A look of which few rays have an answer is none: the piece keeps what it has, or stays unlit.)
    uint answers = 0;
    for (uint a = 0; a < 64; a++) answers += any(cache_way[a] != 0) ? 1 : 0;
    if (answers < STREET_ANSWERS) return;
    uint first_into = cache_into != CACHE_NONE ? cache_into : street_into, second_into = cache_into != CACHE_NONE ? street_into : CACHE_NONE;
    uint at = cache_sum(first_into), too = second_into != CACHE_NONE ? cache_sum(second_into) : at, was;
    if (gi == 6 && too != at) tree.InterlockedAdd(too + 72, 1, was);
    float unit = street ? STREET_UNIT : cache_unit();
#else
    if (cache_into == CACHE_NONE || gi > 6) return;
    uint at = cache_sum(cache_into), was;
#endif
    if (gi == 6) {
        tree.InterlockedAdd(at + 72, 1, was);
#ifdef TITLE_LIGHT
        // The light by which a switch is told (`switch_found`): every ray counts the same in it, for a ray's weight goes with the exposure,
        // and so would a piece's light where an eye turns from a window to a dark corner. (A word the sky's rays have where they run.)
        [branch] if (!sky_on && at < CACHE_SUMS + CACHE_SLOTS * CACHE_SUM && at >= CACHE_SUMS) {
            // Nor is it a mean: a small far lamp, or a window from across the room, is met by few rays, and by none in most looks at a
            // wall, which then all were darker than the wall had been. So no ray counts for more than SWITCH_HOLD times the level that
            // comes out, and those that end in the dark not at all: the level of what most rays with light meet, which one ray more or
            // less hardly moves, and which goes down with a lamp that goes off as all it lit does.
            float plain = 1e20, with_light = 0;
            // (From the brightnesses each thread has worked out for itself.) A turn that comes out as the one before it ends
            // them: every other would too. (Where no ray is held, as in most looks, that is the second.)
            for (uint d = 0; d < 64; d++) with_light += cache_bright[d] > 0 ? 1 : 0;
            float before = 0;
            [loop] for (uint turn = 0; turn < SWITCH_TURNS && plain != before; turn++) {
                before = plain;
                float most = SWITCH_HOLD * plain;
                plain = 0;
                for (uint r = 0; r < 64; r++) plain += min(cache_bright[r], most);
                plain /= max(with_light, 1);
            }
            tree.InterlockedAdd(at + 76, uint(clamp(plain / cache_unit(), 0, 2000) * CACHE_UNIT + 0.5), was);
        }
#endif
        return;
    }
    float3 sum = 0;
    float all_w = 0;
    for (uint i = 0; i < 64; i++) {
        // (A side no ray looks to takes the mean of all.)
        float f = max(dot(cache_way[i], CACHE_SIDES[gi]), 0) + 0.01;
#ifdef RAY_WEIGHT
        f *= cache_weight[i];
#endif
        sum += f * cache_light[i];
        all_w += f;
    }
#ifndef STREET_RAYS
    uint3 q = uint3(clamp(sum / all_w / cache_unit(), 0, 2000) * CACHE_UNIT + 0.5);
#else
    uint3 q = uint3(clamp(sum / all_w / unit, 0, 2000) * CACHE_UNIT + 0.5);
    if (too != at) {
        tree.InterlockedAdd(too + gi * 12, q.x, was);
        tree.InterlockedAdd(too + gi * 12 + 4, q.y, was);
        tree.InterlockedAdd(too + gi * 12 + 8, q.z, was);
    }
#endif
    tree.InterlockedAdd(at + gi * 12, q.x, was);
    tree.InterlockedAdd(at + gi * 12 + 4, q.y, was);
    tree.InterlockedAdd(at + gi * 12 + 8, q.z, was);
}

// The sums into the light the pieces hold, and how long the next turn is: a thread a slot.
[numthreads(64, 1, 1)]
void cache_settle(uint3 id : SV_DispatchThreadID)
{
    uint at = cache_sum(id.x), slot = cache_slot(id.x);
    uint lit = tree.Load(at + 72);
#ifdef TITLE_LIGHT
    // (How full the table is: places no other piece could have now.)
    [branch] if (!uncounted) {
#ifdef STREET_RAYS
        bool street = id.x >= CACHE_SLOTS;
        uint life = street ? STREET_LIFE : CACHE_SPARE;
#else
        const bool street = false;
        const uint life = CACHE_SPARE;
#endif
        uint2 holds = tree.Load2(slot + 24);
        bool taken = holds.x != 0 && kept_clock().x - (holds.y >> 12) <= life;
        uint n = WaveActiveCountBits(!street && taken), before;
        if (WaveIsFirstLane() && n != 0) tree.InterlockedAdd(CACHE_TAKEN, n, before);
#ifdef STREET_RAYS
        n = WaveActiveCountBits(street && taken);
        if (WaveIsFirstLane() && n != 0) tree.InterlockedAdd(CACHE_TAKEN + 4, n, before);
#endif
    }
#endif
    if (lit != 0) {
        uint2 clock = kept_clock();
        uint state = tree.Load(slot + 28), often = cache_lit(state, clock) ? state & 0xff : 0;
        // A light switched, a cut: quickly.
        bool quick = (hygiene & HY_RESET) != 0 || abs(asfloat(sky.Load(KEPT_CLOCK + 8))) >= 4;
#ifdef TITLE_LIGHT
        if (id.x < CACHE_SLOTS) {
            if (switch_by_pieces) {
                often = cache_fresh(state, clock) ? state & 0xff : 0;
                quick = (hygiene & HY_RESET) != 0;
            } else if (often == 0 && cache_stands(state, clock)) often = min(state & 0xff, 1u);
        }
#endif
        uint looks = 1;
#ifdef STREET_RAYS
        // (The probes that lit it, not the frame.)
        bool by_looks = street_drives && id.x >= CACHE_SLOTS;
        if (by_looks) looks = min(lit, 32u);
#endif
        float share = max(quick ? 0.5 : fill_share, float(looks) / (often + looks));
#ifdef AFTER_CUT
        bool whole_now = false;
#endif
#ifdef STREET_RAYS
        float unit = (id.x >= CACHE_SLOTS ? STREET_UNIT : cache_unit()) / (CACHE_UNIT * lit * max(asfloat(k_now.Load(4)), 1e-20));
#else
        float unit = cache_unit() / (CACHE_UNIT * lit * max(asfloat(k_now.Load(4)), 1e-20));
#endif
#ifdef TITLE_LIGHT
        if (id.x < CACHE_SLOTS) {
            float3 all_sides = 0;
            [unroll] for (uint g = 0; g < 6; g++) all_sides += float3(tree.Load3(at + g * 12));
            mean_add(uint3(all_sides / (6 * MEAN_STEP * lit) + 0.5));
        }
#endif
#ifdef TITLE_LIGHT
        [branch] if (id.x < CACHE_SLOTS && !sky_on) {
            // (`unit` takes the exposure out. Against a hundredth of the rooms' mean, so that next to nothing does not count as twice
            // next to nothing.)
            float plain = float(tree.Load(at + 76)) * unit, had = asfloat(tree.Load(slot + 32));
            had = had >= 0 && had < 1e20 ? had : 0;
            // (And its light itself must say the same: that is steady where a wall sees as much bright as dark, and the level is not.)
            float2 whole = 0;
            [unroll] for (uint g = 0; g < 6; g++) whole += float2(dot(float3(tree.Load3(at + g * 12)) * unit, LUMA), dot(un_e5(tree.Load(slot + g * 4)), LUMA)) / 6;
            float least = max(dot(cache_mean(), LUMA), 0) * 0.01 + 1e-9, by = log2((plain + least) / (had + least)), of_all = log2((whole.x + least) / (whole.y + least));
            uint was;
#ifdef AFTER_CUT
            // (Both must say it, and the same way: a look is 64 rays or a few times that, and one bright ray more is no other light.)
            uint looked = tree.Load(slot + 36);
            whole_now = often != 0 && looked < cut_frame && (min(by, of_all) > CUT_CLEAR || max(by, of_all) < -CUT_CLEAR);
            if (whole_now) share = 1;
            tree.Store(slot + 36, value);
#endif
            [branch] if (switch_by_pieces && often >= 4) {
                tree.InterlockedAdd(SWITCH_SEEN, 1 + (min(by, of_all) > SWITCH_CLEAR ? 0x10000 : 0), was);
                if (max(by, of_all) < -SWITCH_CLEAR) tree.InterlockedAdd(SWITCH_DARKER, 1, was);
            }
            tree.Store(slot + 32, asuint(often != 0 ? lerp(had, plain, share) : plain));
            tree.Store(at + 76, 0);
        }
#endif
        [unroll] for (uint f = 0; f < 6; f++) {
            float3 now = float3(tree.Load3(at + f * 12)) * unit;
            if (often != 0) now = lerp(un_e5(tree.Load(slot + f * 4)), now, share);
            // (Rounded up or down by chance, or a small step is lost in the nine bits.)
            float step = exp2(floor(log2(max(max(now.r, max(now.g, now.b)), 1e-6))) - 8);
            now += (ray_offset(id.x * 6 + f).x - 0.5) * step;
            tree.Store(slot + f * 4, e5(max(now, 0)));
            tree.Store3(at + f * 12, uint3(0, 0, 0));
        }
        tree.Store(at + 72, 0);
        // (The count goes on past its end, for the sky's turns.)
        uint now_often = often == 255 ? 248 : often + 1;
#ifdef AFTER_CUT
        if (whole_now) now_often = 1;
#endif
#ifdef STREET_RAYS
        if (by_looks) now_often = min(often + looks, 255u);
#endif
        tree.Store(slot + 28, clock.x << 12 | (often == 0 ? 0 : state & 0xf00) | now_often);
    }
#ifdef STREET_RAYS
    if (id.x == 0) {
        uint2 n = tree.Load2(STREET_DUE);
        uint each = min(STREET_PROBES, max(count, 1u));
        tree.Store4(STREET_DUE, uint4(0, 0, clamp((n.y + each - 1) / each, 1u, STREET_TURNS), n.x));
        tree.Store(STREET_PICKED, 0);
        // The camera's speed, over some frames; a cut counts for little.
        float now = (hygiene & HY_EYE) != 0 && sky.Load(VIEW_AT + 56) == 1 ? min(length(eye() - asfloat(sky.Load3(VIEW_AT + 36))) * 30 / steps_now(), 30.0) : 0;
        float held = asfloat(tree.Load(STREET_SPEED));
        held = now >= 0 ? lerp(held, now, eased(0.15)) : held;
        tree.Store(STREET_SPEED, asuint(held));
        float was = asfloat(tree.Load(STREET_LOSS));
        tree.Store(STREET_LOSS, asuint(street_drives ? max(street_steps(held), was - STREET_NARROWS * steps_now() / 30) : smoothstep(STREET_SLOW, STREET_FAST, held)));
    }
#endif
    if (id.x == 0) {
        uint4 n = tree.Load4(CACHE_PICKS);
        tree.Store4(CACHE_PICKS, uint4(0, 0, clamp((n.y + count - 1) / max(count, 1u), 1u, CACHE_TURNS), 0));
#ifdef TITLE_LIGHT
        // (Not in a frame without picks.)
        if ((n.y | n.w) != 0) tree.Store2(MOVING_SEEN, uint2(0, tree.Load(MOVING_SEEN)));
        if ((n.y | n.w) != 0) tree.Store2(CACHE_DUE, uint2(0, tree.Load(CACHE_DUE)));
#endif
    }
}

groupshared float4 sky_ways[64];
groupshared uint sky_into;
// The second kind of rays: how much of the outside each piece sees from each of its six sides, low down (the street) and high up
// (the sky), whatever light is there now. For a few of the pieces lit this frame, by the same list: each new one eight times, then
// one time in eight. A blind or a curtain the camera has seen closes a way too.
[WaveSize(32)]
[numthreads(64, 1, 1)]
void cache_sky(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    uint nth = probe_of(gid);
    uint4 head = tree.Load4(0);
    bool on = head.x != 0 && nth < sky.Load(LISTS_AT + KIND_ROOM * 4);
    uint p = on ? min(sky.Load(LIST_AT + nth * 4), probes - 1) : 0, was;
    uint3 w = records.Load3(p * 12);
    float3 n = unpack_normal(w.z), at = cache_place(w, n);
    if (gi == 0) {
        sky_into = CACHE_NONE;
        if (on && cache_kind(w) == 2) {
            uint s = cache_find(cache_key(cache_cell(at), cache_side(n)));
            uint state = s != CACHE_NONE ? tree.Load(cache_slot(s) + 28) : 0;
            if (s != CACHE_NONE && ((state >> 8 & 15) < 8 || (state & 7) == 0)) {
                // (One probe a piece.)
                tree.InterlockedMax(CACHE_SUMS + s * CACHE_SUM + 76, value, was);
                if (was < value) sky_into = s;
            }
        }
    }
    GroupMemoryBarrierWithGroupSync();
    bool asks = sky_into != CACHE_NONE;
    float3 d = texel_direction_at(float2(gi & 7, gi >> 3) + ray_offset(p + value * 31), n), face;
    float t = asfloat(tree.Load(28));
    bool closed = tree_walk(gi, asks, head.x, at - eye() + n * 0.01 + tree_shift(), d, true, t, face) || tree_unknown;
    float high = smoothstep(WINDOW_SKY_LOW, WINDOW_SKY_HIGH, d.z);
    sky_ways[gi] = float4(d, asks && !closed && !curtained(at, d) ? 1 + high : 0);
    GroupMemoryBarrierWithGroupSync();
    if (!asks || gi != 0) return;
    uint slot = cache_slot(sky_into), state = tree.Load(slot + 28), times = state >> 8 & 15;
    uint3 q = 0;
    [loop] for (uint f = 0; f < 6; f++) {
        float2 open = 0;
        float all_w = 0;
        [loop] for (uint i = 0; i < 64; i++) {
            float4 r = sky_ways[i];
            float c = max(dot(r.xyz, CACHE_SIDES[f]), 0) + 0.01;
            all_w += c;
            if (r.w > 0) open += c * float2(2 - r.w, r.w - 1);
        }
        open /= all_w;
        float share = max(1.0 / 8, 1.0 / (times + 1));
        [unroll] for (uint b = 0; b < 2; b++) {
            uint k = f + b * 6;
            float v = times != 0 ? lerp(sky_open(slot, k), open[b], share) : open[b];
            q[k >> 2] |= sky_byte(v, ray_offset(sky_into * 12 + k).x) << (8 * (k & 3));
        }
    }
    tree.Store3(slot + 32, q);
    tree.Store(slot + 28, (state & ~0xf00u) | min(times + 1, 15u) << 8);
}

groupshared float4 cache_near[8][6];
groupshared float3 cache_open[8][6];
groupshared float3 cache_face[6];
groupshared float2 cache_gain[64];
groupshared bool cache_held;
#ifdef TITLE_LIGHT
groupshared uint cache_wide[64];
groupshared bool cache_alone;
#endif
// While our rays have just stopped (`screenprobes/rays/ease.rs`): how much of the light still is what the pieces hold, in 255ths; the
// rest, and all of it where no piece holds any, is the light the trace gave the probe. 0: they run, and all of it is the pieces'.
#define cache_left (fill >> 8 & 255u)
#ifdef STREET_RAYS
groupshared float street_near[8];
#endif
// The light of the pieces about it, for each probe on a surface: a group a probe, a thread a ray.
[numthreads(64, 1, 1)]
void cache_read(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    uint p = probe_of(gid);
    uint3 w = p < probes ? records.Load3(min(p, probes - 1) * 12) : uint3(0, asuint(-1.0), 0);
    bool on = cache_kind(w) == 2;
    float3 n = unpack_normal(w.z);
    float inv_k = asfloat(k_now.Load(4));
#ifdef STREET_RAYS
    bool street = !on && cache_kind(w) == 0 && street_kind(w) != 0;
    [branch] if (street && gi < 8) {
        // The same of the street's pieces, of either size; and how far
        // in they are, by how often they were lit: as the best of those that count here, for beside a kerb some are never lit.
        float wide, finer = 0;
        uint2 sizes;
        street_sizes(street_away(w), sizes, wide);
        float4 sums[6] = { (float4)0, (float4)0, (float4)0, (float4)0, (float4)0, (float4)0 };
        float has = 0;
        [loop] for (uint nth_size = 0; nth_size < 2; nth_size++) {
            uint level = nth_size == 0 ? sizes.x : sizes.y;
            // (In a car the wider piece stands in for as much of the finer one as is not known of it.)
            float part = nth_size == 0 ? 1 - wide : street_drives ? wide + (1 - wide) * (1 - finer) : wide;
            if (part <= 0) continue;
            float3 q = cache_place(w, n) / street_wide(level) - 0.5;
            int3 c = int3(floor(q)) + int3(gi & 1, (gi >> 1) & 1, gi >> 2);
            float3 r = saturate(1 - abs(q - c));
            float weight = part * (r.x * r.y * r.z + 1e-3);
            uint s = street_find(street_key(c, cache_side(n), level)), state = s != CACHE_NONE ? tree.Load(cache_slot(s) + 28) : 0;
            float often = s != CACHE_NONE && cache_lit(state, kept_clock()) ? float(state & 0xff) : 0;
            // (The piece the place lies in has an eighth of the weight at least, half of that where both sizes are read alike.)
            float known = saturate((often - STREET_COMES) / (STREET_WHOLE - STREET_COMES));
            has = max(has, known * saturate(weight * 16));
            if (nth_size == 0) finer = known;
            if (street_drives) weight *= max(known, 1e-2);
            weight *= min(often, 4);
            if (weight > 0) { [unroll] for (uint e = 0; e < 6; e++) sums[e] += weight * float4(un_e5(tree.Load(cache_slot(s) + e * 4)), 1); }
        }
        [unroll] for (uint h = 0; h < 6; h++) { cache_near[gi][h] = sums[h]; cache_open[gi][h] = 0; }
        street_near[gi] = has;
    } else
#endif
    if (gi < 8) {
        // The eight pieces of the same side about the probe's place, by how near their middles are.
        float3 q = cache_place(w, n) / CACHE_CELL - 0.5;
        int3 c = int3(floor(q)) + int3(gi & 1, (gi >> 1) & 1, gi >> 2);
        float3 r = saturate(1 - abs(q - c));
        float weight = on ? r.x * r.y * r.z + 1e-3 : 0;
        uint s = weight > 0 ? cache_find(cache_key(c, cache_side(n))) : CACHE_NONE, state = s != CACHE_NONE ? tree.Load(cache_slot(s) + 28) : 0;
        weight *= s != CACHE_NONE && cache_stands(state, kept_clock()) ? min(state & 0xff, 4u) : 0;
        [unroll] for (uint f = 0; f < 6; f++) cache_near[gi][f] = weight > 0 ? weight * float4(un_e5(tree.Load(cache_slot(s) + f * 4)), 1) : 0;
        [unroll] for (uint g = 0; g < 6; g++) cache_open[gi][g] = sky_on && weight > 0 && (state >> 8 & 15) != 0 ? weight * float3(sky_open(cache_slot(s), g), sky_open(cache_slot(s), g + 6), 1) : 0;
    }
    GroupMemoryBarrierWithGroupSync();
#ifdef TITLE_LIGHT
    if (gi == 0) {
        float lit = 0;
        for (uint i = 0; i < 8; i++) lit += cache_near[i][0].w;
        cache_alone = cache_kind(w) == 2 && lit == 0 && cache_left == 0;
    }
    GroupMemoryBarrierWithGroupSync();
    cache_wide[gi] = CACHE_NONE;
    [branch] if (cache_alone) {
        // The lit pieces in its own plane, eight by eight about it: none next to it is lit.
        uint side = cache_side(n), axis = side >> 1;
        int2 off = int2(gi & 7, gi >> 3) - 4;
        int3 c = cache_cell(cache_place(w, n)) + (axis == 0 ? int3(0, off) : axis == 1 ? int3(off.x, 0, off.y) : int3(off, 0));
        uint s = cache_find(cache_key(c, side)), state = s != CACHE_NONE ? tree.Load(cache_slot(min(s, CACHE_SLOTS - 1)) + 28) : 0;
        if (s != CACHE_NONE && cache_stands(state, kept_clock()) && (state & 0xff) != 0) cache_wide[gi] = s;
    }
    GroupMemoryBarrierWithGroupSync();
#endif
    if (gi < 6) {
        float4 sum = 0;
        float3 open = 0;
        for (uint i = 0; i < 8; i++) { sum += cache_near[i][gi]; open += cache_open[i][gi]; }
        // (Nothing about holds light yet and there were no rays left for it: the rooms' mean.)
        float4 held = cache_rest();
        if (gi == 0) cache_held = sum.w > 0;
#ifdef TITLE_LIGHT
        [branch] if (cache_alone) {
            [loop] for (uint k = 0; k < 64; k++) {
                uint s = cache_wide[k];
                if (s == CACHE_NONE) continue;
                float2 off = float2(k & 7, k >> 3) - 4;
                float far = 0.5 + dot(off, off);
                sum += float4(un_e5(tree.Load(cache_slot(min(s, CACHE_SLOTS - 1)) + gi * 4)), 1) / (far * far);
            }
            if (!(sum.w > 0)) sum = float4(cache_mean(), 1);
        }
#endif
        cache_face[gi] = sum.w > 0 ? sum.rgb / sum.w : held.w > 0 && all(abs(held.rgb) < 1e20) ? held.rgb : 0;
        // What comes in from outside is worked out now, from the sky there is.
        if (sky_on && sum.w > 0 && open.z > 0) {
            float3 over = normalize(CACHE_SIDES[gi] + float3(0, 0, 2.5));
            cache_face[gi] += (open.x * outside_light(float3(1, 0, 0)) + open.y * outside_light(over)) / open.z;
        }
    }
    GroupMemoryBarrierWithGroupSync();
#ifdef STREET_RAYS
    float street_share = 0;
    if (street) {
        for (uint j = 0; j < 8; j++) street_share = max(street_share, street_near[j]);
        street_share *= (1 - smoothstep(STREET_FADES, STREET_ENDS, street_away(w))) * (1 - street_loss_now()) * saturate(kept_night()) * (cache_left != 0 ? cache_left / 255.0 : 1);
        on = street_share > 0;
    }
#ifdef TITLE_LIGHT
    // (All that stands outdoors and does not move, also where the speed or the hour leaves it to the trace.)
    if (gi == 0 && p < probes && cache_kind(w) == 0 && asfloat(w.y) >= 0) {
        int2 pixel = int2(w.x & 0x1fff, (w.x >> 13) & 0x1fff);
        if (street_away(w) < STREET_FADES && !room_at(pixel) && !(has_stencil != 0 && moves_of(stencil[clamp(pixel, 0, int2(render_size()) - 1)].g))) {
            uint was;
            tree.InterlockedAdd(STREET_COUNTS, 1, was);
            if (street_share > 0.5) tree.InterlockedAdd(STREET_COUNTS + 4, 1, was);
        }
    }
    if (gi == 0 && p == 0) tree.Store2(STREET_COUNTS + 8, uint2(tree.Load(STREET_SPEED), asuint(kept_night())));
#endif
#endif
    on = on && inv_k > 0 && inv_k < 1e20;
    float3 d = texel_direction(uint2(gi & 7, gi >> 3), n), d2 = d * d, n2 = n * n;
    float3 light = d2.x * cache_face[d.x < 0 ? 1 : 0] + d2.y * cache_face[d.y < 0 ? 3 : 2] + d2.z * cache_face[d.z < 0 ? 5 : 4];
    cache_gain[gi] = max(dot(d, n), 0) * float2(dot(light, LUMA), 1);
    GroupMemoryBarrierWithGroupSync();
    [unroll] for (uint s = 32; s > 0; s >>= 1) {
        if (gi < s) cache_gain[gi] += cache_gain[gi + s];
        GroupMemoryBarrierWithGroupSync();
    }
    if (!on) return;
    // Spread over the ways again the six sides say less than they were told; what falls on the surface is what it was.
    float falls = dot(n2.x * cache_face[n.x < 0 ? 1 : 0] + n2.y * cache_face[n.y < 0 ? 3 : 2] + n2.z * cache_face[n.z < 0 ? 5 : 4], LUMA);
    float spread = cache_gain[0].x / max(cache_gain[0].y, 1e-6);
    light *= spread > 0 ? clamp(falls / spread, 0.5, 2) : 1;
    light = scrubbed(light * inv_k);
    uint far_word = asuint(FAR_T);
#ifdef STREET_RAYS
    [branch] if (street) {
        uint2 old = words.Load2((p * 64 + gi) * 8);
        words.Store2((p * 64 + gi) * 8, uint2(e5(lerp(un_e5(old.x), light, street_share)), street_share > 0.5 ? far_word : old.y));
        return;
    }
#endif
    [branch] if (cache_left != 0) {
        if (!cache_held) return;
        uint2 had = words.Load2((p * 64 + gi) * 8);
        light = lerp(un_e5(had.x), light, cache_left / 255.0);
        far_word = had.y;
    }
    words.Store2((p * 64 + gi) * 8, uint2(e5(light), far_word));
}
