// The light kept (`sky`, past the lamps' level): for each cell of the occupancy grid six slots of 8 bytes, one a side its surface may face
// (+x, -x, +y, -y, +z, -z), so the two sides of a wall are kept apart. A slot is its light (R9G9B9E5, the scene's units)
// and which of the cells that share it wrote it when, and whether the surface stands in a room (`kept_tag`, KEPT_INSIDE).
// reach sky in kept_find, kept_means, kept_groups: SKY_END
// reach words in kept_groups: 12
// reach sky in kept_air: SKY_END
static const uint KEPT_AT = LAMP_AT + 96;
static const uint KEPT_SLOTS = occ_cells * occ_cells * occ_cells * 6;
// Behind them, for up to KEPT_PROBES of the probes, the mean light of the air about them (as a slot's) and where
// they were (1 outside, 2 inside, 0 no probe; and 4 where the light is not known), for the held means.
static const uint KEPT_PROBES_AT = KEPT_AT + KEPT_SLOTS * 8;
static const uint KEPT_PROBES = 4096;
// A slot not written for this long holds nothing (two minutes, in 8 ticks of a 30th of a second).
static const uint KEPT_LIFE = 450;

// In `sky`, past the means kept there and past the light store's words (its counts at 256, the terms' at 512, the
// adaptive emitters' light at 1024-1535), below the lamps' level (LAMP_AT):
// - the mean light of the surfaces about the probes, outside and inside, for what no camera has seen yet;
// - the sky cube's ground (three words) and sky level, and how far it is day (`daylight_gate`: 0 at night or without one);
// - the clock (ticks of a 30th of a second), the time before which nothing kept is read (in 8 ticks), for how many ticks
//   the light in view has been changed (below 0: darker) and by how much it was last frame; this frame's sums for that;
// - whether any surface takes light from the air (not by full day outside), and how far it is night (`street_night`);
// - when a switch was last seen (ticks).
static const uint KEPT_STATE = 2048;
static const uint KEPT_HELD = KEPT_STATE;
static const uint KEPT_CUBE = KEPT_STATE + 32;
static const uint KEPT_CLOCK = KEPT_STATE + 52;
static const uint KEPT_SUMS = KEPT_STATE + 68;
static const uint KEPT_AIR_ON = KEPT_STATE + 76;
static const uint KEPT_NIGHT = KEPT_STATE + 80;
static const uint KEPT_SWITCHED = KEPT_STATE + 84;
// - the sky's level as it was a moment ago, and when the last cut was (ticks): with SIMPLE_FORGET.
static const uint KEPT_SKY_WAS = KEPT_STATE + 88;
// - whether most of what was in view last frame was outside (past the steady light's words).
static const uint KEPT_OUTSIDE = KEPT_STATE + 116;
// - how often what was kept was dropped for an hour skipped, for the log (`simple::DROPPED`).
static const uint KEPT_DROPPED = KEPT_STATE + 120;
// - how many of last frame's probes near the camera (TOLD_NEAR) stood outside (low half) and in rooms (high half), lit or not:
//   with SIMPLE_GLARE, for the processor (`simple::glare`).
static const uint KEPT_VIEW = KEPT_STATE + 124;
// - while no surface takes light from the air: which quarters of its places have been let go since (`kept_groups`, a bit each).
static const uint KEPT_AIR_GONE = KEPT_STATE + 128;
// - how often `kept_means` ran, for its sweep (past the two words of the simple light's list).
static const uint KEPT_SWEPT = KEPT_STATE + 140;
// The share of the light kept that a probe takes (under 1: our own light in it cannot grow without end).
static const float KEPT_SHARE = 0.9;
// A slot's share of the new light a tick, and what bounds that: a pixel's to so many times the mean of its slot's others
// in the group, all of it to so many times what the slot holds, or a level just visible.
static const float KEPT_EASE = 0.2;
static const float KEPT_PIXEL = 8;
static const float KEPT_RISE = 4;
static const float KEPT_LEAST = 0.02;
// A slot counts for no more than this change of its light (`kept_means`): it takes most of what is in view to make a
// switch, and a car's headlights or a sign on one wall, however bright, are none.
static const float KEPT_CHANGE = 0.3;
// Switches closer than this one after the other are one light that flashes (ticks): all but the first drop nothing. What
// is kept then is hardly older than the first.
static const float KEPT_FLASHES = 60;

// 1 by night, 0 by day and at dusk: the sky's level (30 degrees up, the scene's units) is about 0.01 by night, 600 at sunset
// and 7000 at noon; from 20 up the sky outshines what street lamps give by far.
float street_night() { return 1 - saturate(log2(max(cube_level_at(0.5), 1e-9) / 2.5) / 3); }

float kept_night() { return asfloat(sky.Load(KEPT_NIGHT)); }

// A slot's second word: which cell of those that share it (KEPT_MARK), whether its surface stands in a room, and when it was seen: the clock
// round its 2,047 steps of 8 ticks, 1 to 2,047 (0: nothing). The marks are the same again only 16 km along one level axis, 2 km straight up, or 4 km
// along one axis with half a kilometre of height as well: farther than anything goes in the time a slot is read (`KEPT_LIFE`; at 100 m/s that is 12 km). With marks that
// came round after 512 m the day's street lit another one by night. The clock comes round after nine minutes, so what is too old is
// taken out before that (`kept_swept`).
static const uint KEPT_MARK = 0xfffff;
static const uint KEPT_INSIDE = 1u << 20;
static const uint KEPT_ROUND = 2047;
uint kept_tag(int3 c) {
    uint3 w = uint3(c >> 6);
    // (512 along x and y, four upwards; the next two pairs of the height's bits turn over the highest two of the others.)
    uint2 across = (w.xy & 511) ^ uint2((w.z >> 2 & 1) << 8 | (w.z >> 4 & 1) << 7, (w.z >> 3 & 1) << 8 | (w.z >> 5 & 1) << 7);
    return across.x | across.y << 9 | (w.z & 3) << 18;
}
// The clock as a slot has it (never 0).
uint kept_when(uint clock) { return (clock % KEPT_ROUND + 1) << 21; }
// How many steps ago a slot of second word `w` was seen, and whether it is still read.
bool kept_lives(uint w, uint2 clock, out uint age) {
    age = (clock.x % KEPT_ROUND + 1 + KEPT_ROUND - (w >> 21)) % KEPT_ROUND;
    return w >> 21 != 0 && age <= min(KEPT_LIFE, clock.x - min(clock.y, clock.x));
}
// Of the slot read last: whether its surface stands in a room.
static bool kept_inside = false;
// Whether slot `s` holds light for cell `c`: the light, and how long ago it was seen.
bool kept_read(uint s, int3 c, uint2 clock, out float3 light, out uint age) {
    uint2 w = sky.Load2(KEPT_AT + s * 8);
    light = un_e5(w.x);
    kept_inside = (w.y & KEPT_INSIDE) != 0;
    return kept_lives(w.y, clock, age) && (w.y & KEPT_MARK) == kept_tag(c);
}
// The clock and the time before which nothing is read, in 8 ticks.
uint2 kept_clock() {
    uint2 w = sky.Load2(KEPT_CLOCK);
    return uint2(uint(asfloat(w.x) / 8) + 1, w.y);
}

// Whether the simple light's mends are at work (with LARP_SIMPLE_MEND_KEY a key turns them off and on: `HY_MEND`).
#ifdef SIMPLE_MEND_KEY
bool mend_on() { return (hygiene & (1u << 29)) != 0; }
#else
bool mend_on() { return true; }
#endif
#ifdef GLOW_HELD
// How far about a pixel the light is looked at (metres), and from what share of its own light a point there counts as like it.
static const float GLOW_ABOUT = 0.4;
static const float GLOW_ALIKE = 0.25;
// The same by day for what is as bright as the sun may make a surface (these shares of the sky's level: from the first two on,
// up to the last two): a patch of sun in a room is cut into strips by the window's bars and the legs of a table.
static const float GLOW_ABOUT_SUN = 0.12;
static const float4 GLOW_SUN = float4(0.05, 0.1, 8, 12);
// By day: from the first level of the sky on in part, from the second in full (sunset 600, noon 7000).
static const float2 GLOW_SUN_UP = float2(600, 1500);
#endif
#ifdef SIMPLE_SIGNS
// The most light a surface outside is kept with (the scene's units), and how much of the sky's level more. By night the
// brightest hundredth of a street the lamps light has 0.7, only what stands right under a lamp has over 1, and a lit motel
// sign 20 to 3000; by day nothing the sun lights has over 5 times the sky's level, so that nothing is held then.
static const float SIGNS_LAMP = 1;
static const float SIGNS_SKY = 8;
#endif

groupshared uint kept_slot[64];
groupshared float3 kept_light_of[64];
// The slots of the group that stay in view, and how much more light they get than they hold (in 256ths, summed).
groupshared uint kept_seen;
groupshared int kept_more;

// The light of a pixel in every 16 x 16, another each frame, into its slot: last frame's colour of the surface it shows,
// where last frame showed it. The pixels of a slot in the group count as one. Not the figure, people or vehicles; not a
// surface a wall stands on in the grid, a metre and a half high or more (its foot: the ground on both of its sides is in that cell).
[numthreads(8, 8, 1)]
void kept_find(uint3 id : SV_DispatchThreadID, uint gi : SV_GroupIndex)
{
    float2 size = render_size();
    int2 at = int2(id.xy * 16 + uint2(ray_offset(id.y * 256 + id.x) * 16));
    float k = asfloat(k_before.Load(0));
    int3 c = 0;
    uint slot = 0xffffffffu;
    float3 light = 0;
    bool in_room = false;
    if (gi == 0) { kept_seen = 0; kept_more = 0; }
    if (kept_history != 0 && k > 0 && k < 1e20 && (g4_flags & G4_OCC) != 0 && at.x < int(size.x) && at.y < int(size.y)) {
        float d = depth[at];
        uint s = has_stencil != 0 ? stencil[at].g : 0;
        in_room = (s & stencil_bits) != 0;
        if (d > 0 && (s & 3) != 1 && (s & 7) != 2) {
            float3x3 r = basis();
            float z = lin_depth(d);
            float4 kept;
            int2 h = kept_texel(at, d, z, r, size, last_view(), kept);
            float3 p = position(r, at, z, size);
            float3 n = depth_normal(r, at, p, z, size);
            float3 a = abs(n);
            uint axis = a.z >= max(a.x, a.y) ? 2 : a.x >= a.y ? 0 : 1;
            bool back = n[axis] < 0;
            c = int3(floor((eye() + p) / occ_cell));
            int3 over = c + int3(axis == 0, axis == 1, axis == 2) * (back ? -1 : 1);
            int3 origin = occ_origin();
            int cell = occ_at(c, origin);
            bool stands = true;
            [unroll] for (int m = 1; m <= 3; m++) {
                int above = occ_at(c + (over - c) * m, origin);
                stands = stands && above >= 0 && occ.Load(above) == OCC_SOLID;
            }
            light = kept.rgb * k;
#ifdef GLOW_HELD
            // Kept is the light of half a metre of surface, and a lamp's head or tube fills little of that. Kept as if it filled
            // it all, it lit a place in the air or not as one of its ways happened to meet it. So a pixel counts with its own
            // light as far as what lies `about` metres from it on its surface is about as bright (whole from two fifths of it,
            // not at all up to a quarter); else with the light of the rest there. (On the surface, not upright to the view: a patch of
            // sun on a floor is as wide from across the room as from beside it.)
            float bright = dot(light, LUMA);
            [branch] if (bright > 0 && h.x >= 0) {
                float3x3 inv = inverse3(r);
                float level = asfloat(sky.Load(KEPT_CUBE + 12)), share_of = level > 0 ? bright / level : 0;
                float sunlit = saturate(log2(max(level, 1e-9) / GLOW_SUN_UP.x) / log2(GLOW_SUN_UP.y / GLOW_SUN_UP.x)) * smoothstep(GLOW_SUN.x, GLOW_SUN.y, share_of) * (1 - smoothstep(GLOW_SUN.z, GLOW_SUN.w, share_of));
                float about = lerp(GLOW_ABOUT, GLOW_ABOUT_SUN, sunlit);
                float3 u = normalize(a.z < 0.9 ? float3(n.y, -n.x, 0) : float3(0, n.z, -n.y)), v = cross(n, u), dim = 0;
                float seen = 0, alike = 0;
                [unroll] for (uint t = 0; t < 8; t++) {
                    float2 turn;
                    sincos(0.7853982 * t, turn.x, turn.y);
                    float3 q = project(inv, p + about * (turn.x * u + turn.y * v), size);
                    int2 by = int2(round((q.xy - at) * 0.5)), to = h + by;
                    if (!(q.z > 0.05) || all(by == 0) || any(to < 0) || any(to >= int2(history_w, history_h))) continue;
                    float3 l = history[to].rgb;
                    l = all(abs(l) < 1e20) ? max(l, 0) * k : 0;
                    seen += 1;
                    if (dot(l, LUMA) > GLOW_ALIKE * bright) alike += 1;
                    else dim += l;
                }
                float own = alike >= seen ? 1 : smoothstep(0.25, 0.4, alike / seen);
#ifdef SIMPLE_ROOM
                // In a room by day nothing as bright as the sun may make it loses light for being small or patterned: a curtain
                // of leaves before the window is most of the room's light.
                if (has_stencil != 0 && (s & stencil_bits) != 0) own = max(own, sunlit);
#endif
                if (seen >= 2) light = lerp(dim / max(seen - alike, 1), light, own);
            }
#endif
#ifdef SIMPLE_SIGNS
            // Outside, what glows (a sign, a lamp's glass, a fire) counts for no more than a lit surface. (Without a level of
            // the sky nothing says whether it is day.)
            float level_sky = asfloat(sky.Load(KEPT_CUBE + 12));
            if (has_stencil != 0 && (s & stencil_bits) == 0 && level_sky > 0)
                light *= min(1, (SIGNS_LAMP + SIGNS_SKY * level_sky) / max(dot(light, LUMA), 1e-9));
#endif
            if (h.x >= 0 && cell >= 0 && !stands && !thin_at(at, z) && all(light >= 0) && all(light < 1e20))
                slot = uint(cell / 4) * 6 + axis * 2 + (back ? 1 : 0);
        }
    }
    kept_slot[gi] = slot;
    kept_light_of[gi] = light;
    GroupMemoryBarrierWithGroupSync();
    if (slot != 0xffffffffu) {
        float sum = 0, top = 0, n = 0;
        uint first = 64;
        for (uint i = 0; i < 64; i++) {
            if (kept_slot[i] != slot) continue;
            first = min(first, i);
            float l = dot(kept_light_of[i], LUMA);
            sum += l;
            top = max(top, l);
            n += 1;
        }
        if (first == gi) {
            float most = n > 1 ? KEPT_PIXEL * max((sum - top) / (n - 1), KEPT_LEAST * k) : 1e30;
            float3 now = 0;
            for (uint j = 0; j < 64; j++) if (kept_slot[j] == slot) now += sun_held(kept_light_of[j], most) / n;
            uint2 clock = kept_clock();
            float3 old;
            uint age;
            if (kept_read(slot, c, clock, old, age)) {
                // (What has just come into view again may well have changed since; that is no switch.)
                if (age <= 2) {
                    InterlockedAdd(kept_seen, 1);
                    InterlockedAdd(kept_more, int(256 * clamp((dot(now, LUMA) + 1e-3 * k) / (dot(old, LUMA) + 1e-3 * k) - 1, -KEPT_CHANGE, KEPT_CHANGE)));
                }
                now = sun_held(now, KEPT_RISE * max(dot(old, LUMA), KEPT_LEAST * k));
                now = lerp(old, now, (hygiene & HY_RESET) != 0 || abs(asfloat(sky.Load(KEPT_CLOCK + 8))) >= 4 ? 0.5 : eased(KEPT_EASE));
            }
            // Rounded up or down by chance, so that a small step is not lost in the 9 bits.
            float unit = exp2(floor(log2(max(max(now.r, max(now.g, now.b)), 1e-6))) - 8);
            now += (ray_offset(slot).x - 0.5) * unit;
            sky.Store2(KEPT_AT + slot * 8, uint2(e5(max(now, 0)), kept_tag(c) | (in_room ? KEPT_INSIDE : 0) | kept_when(clock.x)));
        }
    }
    GroupMemoryBarrierWithGroupSync();
    if (gi == 0) {
        sky.InterlockedAdd(KEPT_SUMS, kept_seen);
        sky.InterlockedAdd(KEPT_SUMS + 4, asuint(kept_more));
    }
}

groupshared float4 kept_out[64];
groupshared float4 kept_in[64];
// Bit 0: a room is in view. With SIMPLE_FORGET also how many of the probes stand outside (from bit 1 on) and in rooms (from bit 16 on),
// whether they know any light or not: after a cut none does, and the street has to be known as one all the same.
groupshared uint kept_rooms;
#ifdef SIMPLE_GLARE
groupshared uint kept_view;
// A bit of a probe's word: what stands near the camera and is no person and no vehicle.
static const uint TOLD_NEAR = 8;
static bool told_near = false;
#endif

#ifdef SIMPLE_ROOM
// One settled level for the rooms in view, in the place of their held mean: where the logarithms of the air's light about the
// probes in rooms settle, each held within a factor of two of it, so that a window, a lamp or a doorway in view moves it no
// further than any wall does. Where nearly all lie past ROOM_PAST stops of it, to one side, it follows at once: another room, a
// light switched.
// Each takes this share of the way a tick, or of the mean distance of those past it.
static const float ROOM_SETTLES = 0.16;
static const float ROOM_JUMPS = 0.35;
static const float ROOM_PAST = 0.5;
// Downwards sooner and nearly all the way: a level that lags behind a room going dark is light of its own, and comes back in it.
static const float ROOM_FALLS = 0.8;
static const float ROOM_UNDER = 0.15;
static const float ROOM_MOST_PAST = 0.85;
static const float ROOM_FEWEST = 8;
// A room has one level whichever way it is seen; what is in view has not (towards a lit curtain two stops more than away from
// it), and a level that followed the view would turn the room up and down with each look. So each of eight ways the camera faces
// keeps the level seen there, and where the camera stood, and the room's is the mean of theirs: those from more than some
// steps away count less and then not at all, as do those seen a minute or two ago (the day goes), and none after a cut or once a
// light was switched. (`ROOM_BYTES` a way: the level, the place, the level less our own light, when it was seen.)
static const uint ROOM_WAYS_AT = KEPT_STATE + 256;
static const uint ROOM_WAYS = 8;
// The level a way sees holds our own light too: walls lit by the room's level give it back, and would add to it with each look to
// and fro. So a way keeps what it sees less this share of the level the room had then, and the room's level is that brought
// back to the whole: seen one way only it is the level seen there, as without this.
static const float ROOM_ROUND = 0.75;
static const float2 ROOM_STEPS = float2(1.5, 4);
static const float2 ROOM_AGE = float2(1800, 3600);
static const uint ROOM_BYTES = 48;
// Into a darker room the last one's light does not come along: past so many metres a way that is so many stops brighter than
// what is in view counts no more. (Not on the spot: there the other side of a room may well be that much brighter.)
static const float2 ROOM_LEFT = float2(0.7, 1.5);
static const float2 ROOM_BRIGHTER = float2(0.5, 1.5);
uint room_way() {
    float2 f = mul(basis(), float3(0, 0, 1)).xy;
    return uint(floor(atan2(f.y, f.x) / 6.2831853 * ROOM_WAYS + ROOM_WAYS + 0.5)) % ROOM_WAYS;
}
groupshared float4 room_held[64];   // how many, their logarithms held about the level, those past it upwards and downwards
groupshared float4 room_past[64];   // how far those are, all logarithms as they are
groupshared float4 room_hue[64];    // colours at a luminance of 1, those of what is far over the level left out
// The level after last frame's probes. (At a cut there is none: those probes were of the view before it.)
float4 room_settled(float4 old, float4 n, float4 past, float3 hue) {
    bool have = old.w > 0 && dot(old.rgb, LUMA) > 1e-12 && all(abs(old) < 1e30);
    if (n.x < (have ? ROOM_FEWEST : 1)) return have ? old : 0;
    float was = have ? log2(dot(old.rgb, LUMA)) : 0;
    float3 colour = have ? old.rgb / dot(old.rgb, LUMA) : 1, now = dot(hue, LUMA) > 1e-6 ? hue / dot(hue, LUMA) : colour;
    if (!have) return float4(now * exp2(past.z / n.x), 1);
    float moved = n.z > ROOM_MOST_PAST * n.x ? eased(ROOM_JUMPS) * past.x / n.z
        : n.w > ROOM_MOST_PAST * n.x ? eased(ROOM_FALLS) * past.y / n.w : eased(ROOM_SETTLES) * n.y / n.x;
    return float4(lerp(colour, now, eased(ROOM_SETTLES)) * exp2(was + moved), 1);
}
// What a way sees (`s`) less the share of the room's level it gives back.
float room_first(float s, float4 level) {
    return level.w > 0 ? clamp(s - ROOM_ROUND * dot(level.rgb, LUMA), 0.4 * (1 - ROOM_ROUND) * s, 2 * (1 - ROOM_ROUND) * s) : (1 - ROOM_ROUND) * s;
}
#endif

// Takes what is no longer read out of 1,024 of the slots a frame, before the clock comes round to it: all of them in 1,536 frames, which at
// eight ticks each, the most there are (`frame_steps`), are fewer steps than are left from a slot's end to the next round. (Counted here: this
// pass does not run in every frame, and the clock goes on only where it does.)
void kept_swept(uint gi) {
    uint2 clock = kept_clock();
    uint turn = sky.Load(KEPT_SWEPT);
    [loop] for (uint i = 0; i < 16; i++) {
        uint at = KEPT_AT + ((turn % (KEPT_SLOTS / 1024)) * 1024 + i * 64 + gi) * 8, age, w = sky.Load(at + 4);
        if (w != 0 && !kept_lives(w, clock, age)) sky.Store2(at, uint2(0, 0));
    }
}

// Once a frame, for every probe: the held means from what the probes' ways ended on last frame, the sky cube's levels,
// the clock. Where most of the surfaces that stay in view have, from one frame to the next, clearly more or less light
// than is kept for them (a fifth on the mean, `KEPT_CHANGE` at most each), and still have it after a flash's time, a light
// was switched: what is kept off screen from before is not read any more, and what is in view follows quickly.
[numthreads(64, 1, 1)]
void kept_means(uint gi : SV_GroupIndex)
{
    kept_swept(gi);
    float4 o = 0, s = 0;
    uint rooms = 0;
    if (gi == 0) kept_rooms = 0;
#ifdef SIMPLE_FORGET
    uint sides = 0;
#endif
#ifdef SIMPLE_GLARE
    if (gi == 0) kept_view = 0;
    uint view = 0;
#endif
#ifdef SIMPLE_ROOM
    uint room_word = ROOM_WAYS_AT + room_way() * ROOM_BYTES;
    float4 room_old = asfloat(sky.Load4(room_word));
    float room_at = room_old.w > 0 ? log2(max(dot(room_old.rgb, LUMA), 1e-12)) : 0;
    float4 room_n = 0, room_far = 0, room_colour = 0;
#endif
    GroupMemoryBarrierWithGroupSync();
    for (uint i = gi; i < KEPT_PROBES; i += 64) {
        uint2 w = sky.Load2(KEPT_PROBES_AT + i * 8);
#ifdef SIMPLE_GLARE
        if ((w.y & TOLD_NEAR) != 0) view += (w.y & 1) + ((w.y & 2) << 15);
        w.y &= 7;
#endif
#ifdef SIMPLE_FORGET
        sides += (w.y & 1) << 1 | (w.y & 2) << 15;
#endif
        if (w.y == 1) o += float4(un_e5(w.x), 1);
        if (w.y == 2) s += float4(un_e5(w.x), 1);
#ifdef SIMPLE_ROOM
        if (w.y == 2) {
            // (One without any light counts too: a room goes dark with its lamp.)
            float room_l = max(dot(un_e5(w.x), LUMA), 1e-7);
            float at = log2(room_l), off = at - room_at;
            room_n += float4(1, clamp(off, -1, 1), off > ROOM_PAST ? 1 : 0, off < -ROOM_UNDER ? 1 : 0);
            room_far += float4(off > ROOM_PAST ? off : 0, off < -ROOM_UNDER ? off : 0, at, 0);
            room_colour.rgb += un_e5(w.x) / room_l * (room_old.w > 0 ? saturate(2 - exp2(off - 1)) : 1);
        }
#endif
        if ((w.y & 2) != 0) rooms = 1;
    }
#ifdef SIMPLE_GLARE
    InterlockedAdd(kept_view, view);
#endif
    if (rooms != 0) InterlockedOr(kept_rooms, 1);
#ifdef SIMPLE_FORGET
    InterlockedAdd(kept_rooms, sides);
#endif
    kept_out[gi] = o;
    kept_in[gi] = s;
#ifdef SIMPLE_ROOM
    room_held[gi] = room_n;
    room_past[gi] = room_far;
    room_hue[gi] = room_colour;
#endif
    GroupMemoryBarrierWithGroupSync();
    for (uint w = 32; w > 0; w >>= 1) {
        if (gi < w) {
            kept_out[gi] += kept_out[gi + w];
            kept_in[gi] += kept_in[gi + w];
#ifdef SIMPLE_ROOM
            room_held[gi] += room_held[gi + w];
            room_past[gi] += room_past[gi + w];
            room_hue[gi] += room_hue[gi + w];
#endif
        }
        GroupMemoryBarrierWithGroupSync();
    }
    if (gi != 0) return;
    sky.Store(KEPT_SWEPT, sky.Load(KEPT_SWEPT) + 1);
#ifdef SIMPLE_GLARE
    sky.Store(KEPT_VIEW, kept_view);
#endif
#ifdef SKYWARD
    skyward_settled((hygiene & HY_RESET) != 0);
#endif
    CubeLevels cube = cube_levels();
    sky.Store4(KEPT_CUBE, asuint(float4(cube.ground, cube.sky)));
    float day = (g4_flags & G4_CUBE) != 0 ? daylight_gate() : 0;
    sky.Store(KEPT_CUBE + 16, asuint(day));
    sky.Store(KEPT_NIGHT, asuint((g4_flags & G4_CUBE) != 0 ? street_night() : 0));
    sky.Store(KEPT_AIR_ON, (kept_rooms & 1) != 0 || day < 1 ? 1 : 0);
    for (uint m = 0; m < 2; m++) {
        float4 sum = m == 0 ? kept_out[0] : kept_in[0];
        float4 old = asfloat(sky.Load4(KEPT_HELD + m * 16));
#ifdef SIMPLE_ROOM
        if (m == 1) {
            // (At a cut the probes are of the view before; one that is kept on screen while a light is switched goes by itself.)
            bool none = (hygiene & HY_RESET) != 0, switched = abs(asfloat(sky.Load(KEPT_CLOCK + 8))) >= 4;
            float4 mean = 0;
            float levels_of = 0, in_view = asfloat(sky.Load(room_word + 28));
#ifdef SIMPLE_ROOM_LEFT
            // (A way not seen since the last cut has no level yet: what is seen now is, or the last room's would all count for one frame.)
            bool viewed = room_old.w > 0;
            if (!viewed && sum.w > 0) {
                float s = dot(room_settled(room_old, room_held[0], room_past[0], room_hue[0].rgb).rgb, LUMA);
                in_view = room_first(s, old);
                viewed = s > 0;
            }
#endif
            for (uint way = 0; way < ROOM_WAYS; way++) {
                uint word = ROOM_WAYS_AT + way * ROOM_BYTES;
                bool here = word == room_word;
                if (none || (switched && !here)) sky.Store4(word, uint4(0, 0, 0, 0));
                else if (here && sum.w > 0) {
                    float4 seen = room_settled(room_old, room_held[0], room_past[0], room_hue[0].rgb);
                    float s = dot(seen.rgb, LUMA), had = asfloat(sky.Load(word + 28)), first = room_first(s, old);
                    sky.Store(word + 28, asuint(room_old.w > 0 ? lerp(had, first, eased(0.2)) : first));
                    sky.Store4(word, asuint(seen));
                    sky.Store3(word + 16, asuint(eye()));
                    sky.Store(word + 32, sky.Load(KEPT_CLOCK));
                }
                float4 l = asfloat(sky.Load4(word));
                float3 stood = asfloat(sky.Load3(word + 16));
                float most = dot(l.rgb, LUMA), less = max(asfloat(sky.Load(word + 28)), 1e-9), counts = 0;
                if (l.w > 0 && most > 1e-9 && most < 1e20) {
                    float off = distance(eye(), stood), age = asfloat(sky.Load(KEPT_CLOCK)) - asfloat(sky.Load(word + 32));
                    counts = 1 - smoothstep(ROOM_STEPS.x, ROOM_STEPS.y, off);
#ifdef SIMPLE_ROOM_LEFT
                    counts *= 1 - smoothstep(ROOM_AGE.x, ROOM_AGE.y, age);
                    if (!here && viewed) counts *= 1 - smoothstep(ROOM_LEFT.x, ROOM_LEFT.y, off) * smoothstep(ROOM_BRIGHTER.x, ROOM_BRIGHTER.y, log2(less / max(in_view, 1e-9)));
#endif
                }
                if (counts > 0) mean += float4(l.rgb / most, 1) * counts, levels_of += log2(max(less / (1 - ROOM_ROUND), 1e-9)) * counts;
            }
            if (none) sky.Store4(KEPT_HELD + 16, uint4(0, 0, 0, 0));
            else if (sum.w > 0 && mean.w > 0) sky.Store4(KEPT_HELD + 16, asuint(float4(mean.rgb / mean.w * exp2(levels_of / mean.w), 1)));
            continue;
        }
#endif
        if (!(sum.w > 0)) continue;
        float3 now = sum.rgb / sum.w;
        float3 kept = old.w > 0 && all(abs(old) < 1e30) ? lerp(old.rgb, now, (hygiene & HY_RESET) != 0 ? 0.5 : eased(0.4)) : now;
        sky.Store4(KEPT_HELD + m * 16, asuint(float4(kept, 1)));
    }
    float4 t = asfloat(sky.Load4(KEPT_CLOCK));
#ifdef SIMPLE_FORGET
    // (No probe at all: as it was.)
    uint outside = (kept_rooms & 0xffff) >> 1, inside = kept_rooms >> 16;
    if (outside + inside != 0) sky.Store(KEPT_OUTSIDE, outside > inside ? 1 : 0);
    // By night, with the street about the camera in view and no room: a room seen earlier, by day perhaps, is taken for no
    // brighter than the street, for the rooms far off and the ways whose end is not known.
    float4 street = asfloat(sky.Load4(KEPT_HELD)), room = asfloat(sky.Load4(KEPT_HELD + 16));
    float over = dot(room.rgb, LUMA) / max(dot(street.rgb, LUMA), 1e-9);
    if (kept_out[0].w > 0 && !(kept_in[0].w > 0) && street.w > 0 && room.w > 0 && over > 1 && mend_on())
        sky.Store4(KEPT_HELD + 16, asuint(float4(room.rgb / over, 1)));
    // The hour was skipped (a rest, a mission's start, another save): within two seconds of a cut the sky has twice or half the
    // light it had. Nothing kept from before is read any more; the clock goes two steps on, so that what was seen just before
    // goes too.
    float2 sky_was = asfloat(sky.Load2(KEPT_SKY_WAS));
    if ((hygiene & HY_RESET) != 0) sky_was.y = t.x + 1;
    float sky_now = (g4_flags & G4_CUBE) != 0 ? cube.sky : 0;
    if (sky_now > 0 && sky_now < 1e20) {
        bool skipped = mend_on() && sky_was.x > 0 && sky_was.y > 0 && t.x - sky_was.y < 60 && abs(log2(sky_now / sky_was.x)) > 1;
        if (skipped) {
            t.x += 16;
            sky_was.y += 16;
            sky.Store(KEPT_CLOCK + 4, uint(t.x / 8));
            sky.Store4(KEPT_HELD, uint4(0, 0, 0, 0));
            sky.Store4(KEPT_HELD + 16, uint4(0, 0, 0, 0));
#ifdef SIMPLE_ROOM
            for (uint gone = 0; gone < ROOM_WAYS; gone++) sky.Store4(ROOM_WAYS_AT + gone * ROOM_BYTES, uint4(0, 0, 0, 0));
#endif
            sky.Store(KEPT_DROPPED, sky.Load(KEPT_DROPPED) + 1);
        }
        sky_was.x = sky_was.x > 0 && !skipped ? exp2(lerp(log2(sky_was.x), log2(sky_now), eased(0.1))) : sky_now;
    }
    sky.Store2(KEPT_SKY_WAS, asuint(sky_was));
#endif
    uint2 sums = sky.Load2(KEPT_SUMS);
    float more = sums.x >= 16 ? asint(sums.y) / (256.0 * sums.x) : 0;
    float was = t.z;
    t.x += steps_now();
    // From a calm frame to a changed one, not bit by bit as while the camera turns; after a cut, not before it is calm.
    if ((hygiene & HY_RESET) != 0) t.z = 100;
    else if (was == 0) t.z = abs(t.w) < 0.05 && abs(more) > 0.18 ? sign(more) : 0;
    else t.z = more * sign(was) > 0.12 || (was == 100 && more < -0.12) ? was + sign(was) * steps_now() : 0;
    t.w = more;
    if ((hygiene & HY_RESET) == 0) {
        float last = asfloat(sky.Load(KEPT_SWITCHED));
        bool flashes = last > 0 && t.x - last < KEPT_FLASHES;
        bool found = abs(was) < 4 && abs(t.z) >= 4;
        if (found && !flashes) sky.Store(KEPT_CLOCK + 4, uint(t.x / 8));
        // (Not every flash lasts long enough to be found: one that begins goes on with those before it.)
        if (found || (flashes && was == 0 && t.z != 0)) sky.Store(KEPT_SWITCHED, asuint(t.x));
    }
    sky.Store(KEPT_CLOCK, asuint(t.x));
    sky.Store2(KEPT_CLOCK + 8, asuint(t.zw));
    sky.Store2(KEPT_SUMS, uint2(0, 0));
}

// The light in the air (behind the probes' words): two grids about the camera of 32 x 32 x 16 places, 0.5 m and
// 1 m apart, each the centre of a cell of the occupancy grid. A place looks 64 ways round and keeps the light on a surface
// facing each of the six directions (+x, -x, +y, -y, +z, -z: R9G9B9E5, the scene's units), then which place that is and when (as a
// slot's) and a word not used (with KEPT_REST what its sets of ways saw).
// A surface takes its light from the places about it on its own side of the walls, so its light
// has no edge where the grid's cells have one, and what stands close to a wall takes nothing from it.
static const uint AIR_AT = KEPT_PROBES_AT + KEPT_PROBES * 8;
static const int3 AIR_CELLS = int3(32, 32, 16);
static const uint AIR_PLACES = 32 * 32 * 16;
// One in so many of the places looks round in a frame (all of them after a cut).
static const uint AIR_EVERY = 4;
// What an opening no camera has seen gives of the light beyond it: a curtain may hang before it.
static const float AIR_UNSEEN_OPENING = 0.5;
static const float3 AIR_SIDES[6] = { float3(1, 0, 0), float3(-1, 0, 0), float3(0, 1, 0), float3(0, -1, 0), float3(0, 0, 1), float3(0, 0, -1) };

// Place `k` of the grid whose places are `s` cells apart: its bytes, and its tag.
uint air_at(int3 k, int s) {
    uint3 u = uint3(k & (AIR_CELLS - 1));
    return AIR_AT + ((s - 1) * AIR_PLACES + (u.z * 32 + u.y) * 32 + u.x) * 32;
}
// (The height's fifth and sixth bit turn over the highest of the other two, as in `kept_tag`: 256 m up, in either grid, is another place.)
uint air_tag(int3 k) {
    uint3 w = uint3(k.x >> 5 & 15, k.y >> 5 & 15, k.z >> 4 & 63);
    return (w.x | w.y << 4) ^ ((w.z >> 4 & 1) << 3 | (w.z >> 5) << 7) | (w.z & 15) << 8;
}
#ifdef KEPT_REST
// The air at rest: a place looks round in REST_SETS fixed ways by turns, turned by its cell of the world and always the same
// there, not in new ones each time. Whether its light has changed is told by a set of ways against itself, the last time it
// looked: two sets see different walls and lamps, and that is no change. The slot's last word holds for it the mean light each
// set saw (1 to REST_LEVELS - 1, REST_STEPS to a factor of two; 0: not looked yet) and, above them, which way the set before
// this one differed (0 not, 1 darker, 2 brighter): what is kept has noise of its own, so that it takes two sets in a row that
// differ the same way.
static const uint REST_SETS = 4;
static const uint REST_LEVELS = 194;        // (3 x 194^4 is just under 2^32)
static const uint REST_POWERS[5] = { 1, 194, 194 * 194, 194 * 194 * 194, 194u * 194 * 194 * 194 };
static const float REST_STEPS = 9;
// The share of a new look once every set has looked, and where the light has changed.
static const float REST_SHARE = 0.2;
static const float REST_QUICK = 0.8;
// So many steps are no noise: a change at the first look.
static const int REST_LARGE = 4;
uint rest_hash(int3 c) {
    uint h = (uint(c.x) * 73856093u) ^ (uint(c.y) * 19349663u) ^ (uint(c.z) * 83492791u);
    h = h * 747796405u + 2891336453u;
    h = ((h >> ((h >> 28) + 4)) ^ h) * 277803737u;
    return (h >> 22) ^ h;
}
// `ray_offset`'s, by the world's cell and the set in place of the slot and the frame.
float2 rest_offset(int3 c, uint set) {
    uint h = rest_hash(c);
    return frac(float2(h & 0xffffu, h >> 16) / 65536.0 + float(set) * float2(0.7548776662, 0.5698402910));
}
// A light's level: from a 130th of the scene's unit to 20,000 of them.
uint rest_level(float light) { return uint(clamp(round(REST_STEPS * (log2(max(light, 1e-9)) + 7)) + 1, 1, REST_LEVELS - 1)); }
#endif
int3 air_low(float3 e, int s) { return int3(floor(e / (occ_cell * s))) - AIR_CELLS / 2; }

// Of the way looked at last: 1 where the surface it ends on stands outside, -1 in a room, 0 where none is known.
static int kept_side = 0;
// The light kept on the sides of cell `c` that face a ray along `d`, each by how squarely it does. w: 1, less
// where only sides it grazes hold any (a sill says little of the wall under it). With `wide` (a ray's share of the view
// is wider than a cell there) the four cells beside it on the surface it meets most squarely count with it: few of a
// probe's rays meet a patch of sun or the wall behind a lamp, and not the same number each frame.
float4 kept_place(int cell, int3 c, float3 d, bool wide) {
    uint2 clock = kept_clock();
    float3 a = abs(d);
    float4 sum = 0;
    uint face = 6, age;
    float squarest = 0;
    float3 l, own = 0;
    [unroll] for (uint axis = 0; axis < 3; axis++) {
        uint f = axis * 2 + (d[axis] < 0 ? 0 : 1);
        if (!kept_read(uint(cell / 4) * 6 + f, c, clock, l, age)) continue;
        sum += float4(l, 1) * a[axis];
        if (a[axis] > squarest) { squarest = a[axis]; face = f; own = l; kept_side = kept_inside ? -1 : 1; }
    }
    [branch] if (wide && squarest > 0) {
        int3 origin = occ_origin();
        int3 u = face < 2 ? int3(0, 1, 0) : int3(1, 0, 0), v = face < 4 ? int3(0, 0, 1) : int3(0, 1, 0);
        float4 round = float4(own, 1);
        [unroll] for (uint i = 0; i < 4; i++) {
            int3 b = c + (i < 2 ? u : v) * (i % 2 == 0 ? 1 : -1);
            int at = occ_at(b, origin);
            if (at >= 0 && kept_read(uint(at / 4) * 6 + face, b, clock, l, age)) round += float4(l, 1);
        }
        sum.rgb += (round.rgb / round.w - own) * squarest;
    }
    return sum * min(1 / max(sum.w, 1e-6), 4 / (a.x + a.y + a.z));
}

// What a way is; one that is lost ran into what no camera has seen, one that is hidden met a wall behind that.
static const uint KEPT_OPEN = 0;
static const uint KEPT_BLOCKED = 1;
static const uint KEPT_LOST = 2;
static const uint KEPT_HIDDEN = 3;
// The way from a point of the air (the world's) to the first solid cell within 16 m, in steps of a cell, which no wall
// fits between: what it is, and the light kept there as `kept_place`'s. A wall beyond cells never seen may not be the first.
float4 kept_end(float3 from, float3 d, int3 origin, out uint what) {
    what = KEPT_LOST;
    bool lost = false;
    [loop] for (uint i = 0; i < 32; i++) {
        int3 c = int3(floor((from + d * (occ_cell * (0.5 + i))) / occ_cell));
        int cell = occ_at(c, origin);
        if (cell < 0) {
#ifdef KEPT_EDGE
            // A way near level that leaves what is known of the world within 8 m has met nothing only for want of room: far
            // down a hall that is no sky. It counts as one whose end no camera has seen.
            lost = lost || (i < 16 && d.z < 0.25);
#endif
            break;
        }
        uint w = occ.Load(cell);
        lost = lost || OCC_NOT_SEEN(w);
        if (w == OCC_SOLID) {
            if (lost) { what = KEPT_HIDDEN; return 0; }
            what = KEPT_BLOCKED;
            return kept_place(cell, c, d, i >= 3);
        }
    }
    if (!lost) what = KEPT_OPEN;
    return 0;
}

// The room's openings (`portals`, the nearest first): the planes from a place through each one's edges, all facing in,
// and w: whether there is one.
groupshared float4 air_edges[64][4];
groupshared uint air_near;
#if defined(SIMPLE_FORGET) || defined(SIMPLE_STEADY)
// How many of the place's ways end on surfaces outside (low half) and in rooms (high half): which of the two it is, whatever is in view.
groupshared uint air_side;
#endif
groupshared float4 air_ways[64];
groupshared float3 air_dirs[64];
groupshared float4 air_mean;
#ifdef KEPT_OWN
// A place that knows the ends of so many of its 64 ways takes nothing of the held mean.
static const float KEPT_OWN_WAYS = 16;
#endif
#ifdef KEPT_REST
groupshared float rest_share;   // what the new look counts (1: nothing held before)
groupshared uint rest_word;     // the sets' light with it
#endif

// Whether every place of the air looks round afresh in this frame: after a cut. The simple light's do in the frame after that too (the pass's
// bit, `simple::looks_again`), where the cut was known in its own frame: that one had no picture yet, and nothing for them to find.
bool air_anew() {
#ifdef SIMPLE_AGAIN
    return (hygiene & (HY_RESET | 1u << 31)) != 0;
#else
    return (hygiene & HY_RESET) != 0;
#endif
}
// Whether any surface takes light from the air in this frame.
bool air_wanted() { return (g4_flags & G4_OCC) != 0 && sky.Load(KEPT_AIR_ON) != 0; }
// The dispatch of `kept_air` (`words`). Where the air is not wanted each place is looked at once more, a quarter of them a frame, which
// lets go what it holds; from then on every look would write the nothing that is there, and none is started. So the first frame that wants
// the air again finds every place empty, as if all had been looked at all the time, and fills them as after that.
[numthreads(1, 1, 1)]
void kept_groups()
{
    bool all_of_them = air_anew(), wanted = air_wanted();
    uint all_gone = (1u << AIR_EVERY) - 1, gone = sky.Load(KEPT_AIR_GONE);
    bool starts = wanted || gone != all_gone;
    sky.Store(KEPT_AIR_GONE, wanted ? 0 : all_of_them ? all_gone : (gone | 1u << value % AIR_EVERY) & all_gone);
    words.Store3(0, uint3(starts ? 2 * AIR_PLACES / (all_of_them ? 1 : AIR_EVERY) : 0, 1, 1));
}

// A group a place, a thread a way.
[numthreads(64, 1, 1)]
void kept_air(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    bool all_of_them = air_anew();
    uint id = all_of_them ? gid.x : gid.x * AIR_EVERY + value % AIR_EVERY;
    int s = id < AIR_PLACES ? 1 : 2;
    float3 e = eye();
    int3 origin = occ_origin(), low = air_low(e, s);
    int3 k = low + ((int3(id & 31, (id >> 5) & 31, (id >> 10) & 15) - low) & (AIR_CELLS - 1));
    int3 c = k * s;
    // Not where nothing is looked up: by full day outside no surface takes light from the air.
    bool wanted = air_wanted();
    int own = occ_at(c, origin);
    wanted = wanted && own >= 0 && occ.Load(own) == OCC_EMPTY;
    if (gi == 0) air_near = 0;
#if defined(SIMPLE_FORGET) || defined(SIMPLE_STEADY)
    if (gi == 0) air_side = 0;
#endif
    GroupMemoryBarrierWithGroupSync();
    // Only by a surface: a solid cell within two cells.
    if (wanted) {
        int3 o = int3(gi & 3, (gi >> 2) & 3, gi >> 4);
        int at = occ_at(c + o - (o < 2 ? 2 : 1), origin);
        if (at >= 0 && occ.Load(at) == OCC_SOLID) InterlockedOr(air_near, 1);
    }
    GroupMemoryBarrierWithGroupSync();
    wanted = wanted && air_near != 0;
#ifdef KEPT_REST
    uint set = value / AIR_EVERY % REST_SETS;
    float2 u = rest_offset(c * 2 + s, set);
#else
    float2 u = ray_offset(id);
#endif
    float4 way = 0;
    uint what = KEPT_LOST;
    float z = 1 - (gi + u.x) / 32, turn = 2.3999632 * gi + 6.2831853 * u.y;
    float3 d = float3(sqrt(max(1 - z * z, 0)) * float2(cos(turn), sin(turn)), z);
    float3 levels_ground = asfloat(sky.Load3(KEPT_CUBE));
    float level_sky = asfloat(sky.Load(KEPT_CUBE + 12));
    if (wanted) {
        way = kept_end((c + 0.5 + 0.4 * (float3(u, frac(u.x + u.y)) * 2 - 1)) * occ_cell, d, origin, what);
#if defined(SIMPLE_FORGET) || defined(SIMPLE_STEADY)
        InterlockedAdd(air_side, kept_side > 0 ? 1 : kept_side < 0 ? 1 << 16 : 0);
#endif
    }
    // The openings no camera has seen from here: a room whose window has been behind the camera since the start has its
    // light too.
    uint count = wanted && (g4_flags & G4_OPENINGS) != 0 ? min(portal_count, 64u) : 0;
    air_edges[gi][0] = 0;
    if (gi < count) {
        float3 from = (c + 0.5) * occ_cell;
        float4 c0 = asfloat(portals.Load4(gi * 64));
        float3 a = c0.xyz - from, b = asfloat(portals.Load3(gi * 64 + 16)) - from, v = asfloat(portals.Load3(gi * 64 + 32)) - from;
        float3 q = c0.w >= 4 ? asfloat(portals.Load3(gi * 64 + 48)) - from : v;
        float3 middle = (a + b + v) / 3;
        if (dot(middle, middle) < 16 * 16) {
            air_edges[gi][0] = float4(cross(a, b), 1);
            air_edges[gi][1] = float4(cross(b, v), 0);
            air_edges[gi][2] = float4(c0.w >= 4 ? cross(v, q) : cross(v, a), 0);
            air_edges[gi][3] = float4(c0.w >= 4 ? cross(q, a) : cross(v, a), 0);
            // (Its corners go round either way. A way that leads straight away from it is outside all four too, not in it.)
            if (dot(v, air_edges[gi][0].xyz) < 0)
                [unroll] for (int i = 0; i < 4; i++) air_edges[gi][i].xyz = -air_edges[gi][i].xyz;
        }
    }
    GroupMemoryBarrierWithGroupSync();
    float out_of_it = what == KEPT_OPEN ? 1 : 0;
    if (what == KEPT_LOST) {
        [loop] for (uint i = 0; i < count && out_of_it == 0; i++) {
            if (air_edges[i][0].w == 0) continue;
            float4 side = float4(dot(d, air_edges[i][0].xyz), dot(d, air_edges[i][1].xyz), dot(d, air_edges[i][2].xyz), dot(d, air_edges[i][3].xyz));
            if (all(side > 0)) out_of_it = AIR_UNSEEN_OPENING;
        }
    }
    // Out of a room, or up: what lies beyond.
#if defined(SIMPLE_DUSK) && defined(SIMPLE_FORGET)
    // (From a place outside the sky is there down to the houses, not only high up as through a window.)
    bool open_air = what == KEPT_OPEN && (air_side != 0 ? (air_side & 0xffff) >= (air_side >> 16) : sky.Load(KEPT_OUTSIDE) != 0);
    if (open_air) way = float4(level_sky > 0 ? cube_held(d, level_sky) : 0, 1);
    else
#endif
    if (out_of_it > 0) way = float4(level_sky > 0 ? out_of_it * beyond_opening(d, levels_ground * k_street(), level_sky) : 0, 1);
    air_ways[gi] = way;
    air_dirs[gi] = d;
    GroupMemoryBarrierWithGroupSync();
    if (gi == 0) {
        float4 sum = 0;
        for (uint i = 0; i < 64; i++) sum += air_ways[i];
        // What a way takes whose end no camera has seen: the mean of the others, the held one among them as 4 of 64.
        float4 held = asfloat(sky.Load4(KEPT_HELD + 16));
#ifdef KEPT_OWN
        // (There is one held mean for all rooms, that of what is in view: of a dim room seen from a bright one, the bright
        // one's. So it counts less the more a place knows of its own surroundings.)
        float n_held = 4 * saturate(1 - sum.w / KEPT_OWN_WAYS);
#ifdef SIMPLE_ROOM
        // (No level yet, after a cut: the ways that are known, alone.)
        if (!(held.w > 0)) n_held = sum.w > 0 ? 0 : 1;
#endif
        air_mean = float4((sum.rgb + n_held * (all(abs(held.rgb) < 1e30) ? held.rgb : 0)) / (sum.w + n_held), sum.w);
#else
        air_mean = float4((sum.rgb + 4 * (all(abs(held.rgb) < 1e30) ? held.rgb : 0)) / (sum.w + 4), sum.w);
#endif
#if defined(SIMPLE_FORGET) || defined(SIMPLE_STEADY)
        // (That is the room's the camera was in last. By night in a street, before a door too: the street's; and after a cut, which no one can
        // tell from where to where, the others' alone. The cut's flag is a frame late: a jump of the camera is one.)
        float3 jump = eye() - asfloat(sky.Load3(VIEW_AT + 36));
        bool new_place = all_of_them || dot(jump, jump) > 8 * 8;
#ifdef SIMPLE_STEADY
        bool outside = sky.Load(KEPT_STATE + 112) != 0;            // (PLACE_OUTSIDE)
        float4 place = asfloat(sky.Load4(outside ? KEPT_STATE + 96 : KEPT_HELD));   // (PLACE_AT)
#else
        bool outside = sky.Load(KEPT_OUTSIDE) != 0;
        float4 place = asfloat(sky.Load4(KEPT_HELD));
#endif
        // (What is in view says it only of a place that knows no surface; one in a doorway, with as many of both, is outside.)
        if (air_side != 0) outside = (air_side & 0xffff) >= (air_side >> 16);
#ifndef SIMPLE_STEADY
        sum.w = mend_on() ? sum.w : 0;
#endif
        [branch] if ((new_place || outside) && sum.w > 0) {
            float n = place.w > 0 && all(abs(place.rgb) < 1e30) && !new_place ? 4 : 0;
            air_mean.rgb = lerp(air_mean.rgb, (sum.rgb + n * place.rgb) / (sum.w + n), kept_night());
        }
#endif
#ifdef KEPT_REST
        uint2 slot = sky.Load2(air_at(k, s) + 24);
        bool held_here = (slot.x & 0xfff) == air_tag(k) && (slot.x >> 12) != 0 && (slot.x >> 12) >= kept_clock().y && kept_clock().x - (slot.x >> 12) < KEPT_LIFE && !all_of_them;
        uint sets = held_here ? slot.y : 0, looked = 0;
        for (uint j = 0; j < REST_SETS; j++) looked += sets / REST_POWERS[j] % REST_LEVELS != 0 ? 1 : 0;
        uint was = sets / REST_POWERS[set] % REST_LEVELS, is = rest_level(dot(sum.rgb + (64 - sum.w) * air_mean.rgb, LUMA) / 64);
        uint before = sets / REST_POWERS[4], differs = was == 0 || abs(int(is) - int(was)) < 2 ? 0 : is < was ? 1 : 2;
        // (Until every set has looked no change can be told, and what is new is still being found: half.)
        rest_share = !held_here ? 1 : differs != 0 && (differs == before || abs(int(is) - int(was)) >= REST_LARGE) ? REST_QUICK : looked < REST_SETS ? 0.5 : REST_SHARE;
        rest_word = sets - before * REST_POWERS[4] - was * REST_POWERS[set] + is * REST_POWERS[set] + differs * REST_POWERS[4];
#endif
    }
    GroupMemoryBarrierWithGroupSync();
    uint at = air_at(k, s);
    float3 now = 0;
    bool done = wanted && air_mean.w > 0;
    if (done && gi < 6) {
        float n = 0;
        for (uint i = 0; i < 64; i++) {
            float f = max(dot(air_dirs[i], AIR_SIDES[gi]), 0);
            now += f * (air_ways[i].rgb + (1 - air_ways[i].w) * air_mean.rgb);
            n += f;
        }
        now /= n;
        uint2 clock = kept_clock();
        uint w = sky.Load(at + 24);
        if ((w & 0xfff) == air_tag(k) && (w >> 12) != 0 && (w >> 12) >= clock.y && clock.x - (w >> 12) < KEPT_LIFE && !all_of_them) {
            float3 old = un_e5(sky.Load(at + gi * 4));
#ifdef KEPT_REST
            now = lerp(old, now, rest_share);
#else
            float a = dot(now, LUMA), b = dot(old, LUMA);
            now = lerp(old, now, lerp(0.35, 1, saturate(1.5 * abs(a - b) / max(max(a, b), 1e-20) - 0.15)));
#endif
        }
        now = all(now >= 0) && all(now < 1e20) ? now : 0;
        sky.Store(at + gi * 4, e5(now));
    }
    // (The places a wall or a door has come over hold nothing.)
    AllMemoryBarrierWithGroupSync();
#ifdef KEPT_REST
    if (gi == 0 && done) sky.Store(at + 28, rest_word);
#endif
    // (And what no way found light for in all that time is no longer kept.)
    if (gi == 0 && (done || !wanted || kept_clock().x - (sky.Load(at + 24) >> 12) > KEPT_LIFE)) sky.Store(at + 24, done ? air_tag(k) | kept_clock().x << 12 : 0);
}

groupshared float air_weight[64];
groupshared uint air_of[64];
groupshared float3 air_faces[6];
groupshared float air_got;
#ifdef SIMPLE_ROOM
groupshared float3 air_plain[6];    // the air's own light, which the level is made of
// What a side in a room has: the room's level, and only so much of its own difference from that (as a power, colour by
// colour; 0: every side the level). All of the level, not `KEPT_SHARE` of it: it is made of logarithms and lies under the mean, so
// that our own light in it cannot grow over surfaces that keep a part of it.
float3 room_filled(float3 own, float3 level) {
    level = max(level, 1e-9);
    return level * pow(clamp(own / level, 1.0 / 1024, 1024), SIMPLE_ROOM_OWN) / KEPT_SHARE;
}
#endif
#ifdef SIMPLE_STEADY
groupshared float air_far;   // how far a surface goes over to the light of the place
#endif

// Whether the air of two cells is one: a way of single cells along the axes, in one of two orders, meets no solid one.
bool air_joined(int3 a, int3 b, int3 origin) {
    [loop] for (uint first = 0; first < 2; first++) {
        int3 c = a;
        bool clear = true;
        [loop] for (uint i = 0; i < 3 && clear; i++) {
            uint axis = (first + i) % 3;
            int3 one = int3(axis == 0, axis == 1, axis == 2);
            int3 by = one * (b[axis] > a[axis] ? 1 : -1);
            [loop] for (int left = abs(b[axis] - a[axis]); left > 0 && clear; left--) {
                c += by;
                int at = occ_at(c, origin);
                clear = at >= 0 && occ.Load(at) == OCC_EMPTY;
            }
        }
        if (clear) return true;
    }
    return false;
}

// Before a barrier: thread `gi`'s place of the air about the surface of probe `p` (camera-relative), and its share.
void air_about(uint gi, uint p, bool wanted, float3 surface, float3 n) {
    air_weight[gi] = 0;
    air_of[gi] = 0;
    float3 e = eye();
    int3 origin = occ_origin();
    // The places about the surface: of the finer grid near the camera, by chance of either at the border between them.
    float3 off = abs(surface) * float3(1, 1, 2);
#ifdef KEPT_REST
    // (By the surface's cell of the world, so that it does not change from frame to frame.)
    float reach = max(off.x, max(off.y, off.z)) + (rest_hash(int3(floor((e + surface + 0.1 * n) / occ_cell))) & 0xffffu) / 65536.0;
#else
    float reach = max(off.x, max(off.y, off.z)) + ray_offset(p + 7919).x;
#endif
    int s = reach < 6.5 ? 1 : 2;
#ifdef SIMPLE_STEADY
    if (gi == 0) air_far = smoothstep(7, 13, max(off.x, max(off.y, off.z)));
#endif
    [branch] if (wanted && reach < 14) {
        // The air on the surface's own side of every wall: straight off it, or where that is solid for 0.8 m (along a wall)
        // towards the camera, which sees it.
        float3 to_eye = -surface / max(length(surface), 1e-4);
        float far = min(length(surface), 2.5);
        int3 air = 0;
        bool found = false;
        [loop] for (float t = -0.8; t < far && !found; t += 0.2) {
            air = int3(floor((e + surface + (t < -0.05 ? n * (0.85 + t) : n * 0.05 + to_eye * max(t, 0.05))) / occ_cell));
            int at = occ_at(air, origin);
            found = at >= 0 && occ.Load(at) == OCC_EMPTY;
        }
        if (found) {
            float spacing = occ_cell * s;
            // The 4 x 4 x 4 places about a point a third of their spacing off the surface: each counts less with its distance,
            // and nothing where the next surface's four begin.
            float3 mid = (e + surface + n * (0.35 * spacing) - 0.5 * occ_cell) / spacing;
            int3 k = int3(floor(mid)) + int3(gi & 3, (gi >> 2) & 3, gi >> 4) - 1;
            int3 low = air_low(e, s);
            uint at = air_at(k, s);
            uint held = sky.Load(at + 24);
            if (all(k >= low) && all(k < low + AIR_CELLS) && (held & 0xfff) == air_tag(k) && (held >> 12) >= kept_clock().y && held >> 12 != 0) {
                float3 v = (float3(k * s) + 0.5) * occ_cell - e - surface;
                float3 r = float3(k) - mid, fade = saturate(1 - r * r / 4);
                float weight = exp(-1.2 * dot(r, r)) * fade.x * fade.y * fade.z * saturate(dot(v, n) / (0.5 * occ_cell));
                if (weight > 0.004 && air_joined(air, k * s, origin)) {
                    air_weight[gi] = weight;
                    air_of[gi] = at;
                }
            }
        }
    }
}
// Between two barriers, for the first six threads: the light the air about the surface has from a side.
void air_face(uint gi, bool inside) {
    float3 sum = 0;
    float all_w = 0;
    for (uint i = 0; i < 64; i++) {
        if (!(air_weight[i] > 0)) continue;
        sum += air_weight[i] * un_e5(sky.Load(air_of[i] + gi * 4));
        all_w += air_weight[i];
    }
    // Where no place about has light yet, the held mean.
    float4 held = asfloat(sky.Load4(KEPT_HELD + (inside ? 16 : 0)));
#ifdef SIMPLE_STEADY
    float4 place = inside ? 0 : asfloat(sky.Load4(KEPT_STATE + 96));   // (PLACE_AT)
    if (place.w > 0) {
        held = place;
        if (all_w > 0) sum = lerp(sum, place.rgb * all_w, air_far);
    }
#endif
    air_faces[gi] = all_w > 0 ? sum / all_w : all(abs(held.rgb) < 1e30) ? held.rgb : 0;
#ifdef SIMPLE_ROOM
    air_plain[gi] = air_faces[gi];
    if (inside && held.w > 0 && dot(held.rgb, LUMA) > 1e-9 && all(abs(held.rgb) < 1e30)) air_faces[gi] = room_filled(air_faces[gi], held.rgb);
#endif
    if (gi == 0) air_got = all_w;
}
// After them: the light that comes to the surface from `d` (the scene's units).
float3 air_towards(float3 d) {
    float3 d2 = d * d;
    return KEPT_SHARE * (d2.x * air_faces[d.x < 0 ? 1 : 0] + d2.y * air_faces[d.y < 0 ? 3 : 2] + d2.z * air_faces[d.z < 0 ? 5 : 4]);
}
// The mean of the light from all ways, and from the half of them before a surface of normal `n`.
float3 air_round() {
    float3 sum = 0;
    for (uint i = 0; i < 6; i++) sum += air_faces[i];
    return KEPT_SHARE / 6 * sum;
}
float3 air_half(float3 n) {
    float3 sum = 0;
    for (uint i = 0; i < 6; i++) sum += air_faces[i] * (0.5 + 0.5 * dot(n, AIR_SIDES[i]));
    return KEPT_SHARE / 3 * sum;
}
// Whether the air about the surface holds light (else the held mean stands for it).
bool air_known() { return air_got > 0; }
// One thread of a probe: its air's mean light, for the held means.
void air_told(uint p, bool active, bool inside) {
    uint every = (probes + KEPT_PROBES - 1) / KEPT_PROBES;
    if (p % every == 0 && (hygiene & HY_HOLD) == 0) {
        bool known = active && air_got > 0;
        float3 mean = 0;
#ifdef SIMPLE_ROOM
        for (uint i = 0; i < 6; i++) mean += air_plain[i] / 6;
#else
        for (uint i = 0; i < 6; i++) mean += air_faces[i] / 6;
#endif
#ifdef SIMPLE_GLARE
        sky.Store2(KEPT_PROBES_AT + p / every * 8, uint2(known ? e5(mean) : 0, active ? (inside ? 2 : 1) | (known ? 0 : 4) | (told_near ? TOLD_NEAR : 0) : 0));
#else
        sky.Store2(KEPT_PROBES_AT + p / every * 8, uint2(known ? e5(mean) : 0, active ? (inside ? 2 : 1) | (known ? 0 : 4) : 0));
#endif
    }
}
// The same of a room's probe (its record `w`) that no trace looks at, for our own rays light the rooms: the light of the place of the
// air before it, or where that holds none the next one out. (A floor or a wall just above a cell's edge has its own cell, which is solid, for
// the first: most probes of a room built on whole metres knew nothing.)
void air_told_of(uint p, uint3 w) {
    uint every = (probes + KEPT_PROBES - 1) / KEPT_PROBES;
    if (p % every != 0 || (hygiene & HY_HOLD) != 0) return;
    float3 n = unpack_normal(w.z), e = eye(), mean = 0;
    float3 at_it = e + position(basis(), int2(w.x & 0x1fff, (w.x >> 13) & 0x1fff), asfloat(w.y), render_size());
    bool known = false;
    int3 origin = occ_origin();
    [loop] for (uint i = 0; i < 4 && !known; i++) {
        int s = 1 + int(i / 2);
        float spacing = occ_cell * s, off = (i % 2 == 0 ? 0.7 : 1.4) * spacing;
        int3 k = int3(floor((at_it + n * off - 0.5 * occ_cell) / spacing + 0.5)), low = air_low(e, s);
        uint at = air_at(k, s), held = sky.Load(at + 24);
        known = all(k >= low) && all(k < low + AIR_CELLS) && (held & 0xfff) == air_tag(k) && held >> 12 != 0 && (held >> 12) >= kept_clock().y;
        // (The one farther out only through air: past a narrow passage's other wall it is another room's.)
        [loop] for (float t = 0.55; t < off && i % 2 != 0 && known; t += 0.4) {
            int cell = occ_at(int3(floor((at_it + n * t) / occ_cell)), origin);
            known = cell >= 0 && occ.Load(cell) == OCC_EMPTY;
        }
        [branch] if (known) [unroll] for (uint f = 0; f < 6; f++) mean += un_e5(sky.Load(at + f * 4)) / 6;
    }
    sky.Store2(KEPT_PROBES_AT + p / every * 8, uint2(known ? e5(mean) : 0, known ? 2 : 2 | 4));
}
