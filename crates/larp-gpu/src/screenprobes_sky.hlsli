// The sky and the room's openings for the probes' rays (`crate::probesky`): pasted into screenprobes.hlsl where it
// names this file, after the camera, the grids and the sky cube's reader. Light comes only from the title's sky cube
// (this frame's, x 8 to the scene's units, / k to the probes'); what persists from frame to frame is geometry alone:
// an occupancy grid of the world about the camera, and the openings' list.
// Its constants (`cbuffer G4`) are declared at the head of screenprobes.hlsl.
// The occupancy grid's side in cells (a power of two) and a cell's size in metres (`crate::screenprobes::sky`).
// reach sky in trace_planes, occ_scroll, occ_carve, occ_solid: SKY_END
// reach words in car_shade: count + CAR_HEAD + tiles * 8
// reach words in reflection_fill: (g4_flags & G4_EXITS) != 0 ? (g4_exits & 0xffff) * (g4_exits >> 16) * 4 : 0
static const uint occ_cells = 64;
static const float occ_cell = 0.5;
// the set's sky term: a ray that reaches nothing on screen takes the sky cube that way where the occupancy grid lets
// it through, and the ground's bounce where it is blocked.
static const uint G4_SKY = 1;
// the set's openings: a probe inside takes the room's openings as area lights.
static const uint G4_OPENINGS = 2;
// The sky cube is bound (t11).
static const uint G4_CUBE = 4;
// The occupancy grid is filled this frame (u8).
static const uint G4_OCC = 8;
// The occupancy grid: occ_cells^3 words, a cell's slot its world index wrapped (as `grid`'s), 0 never seen, 1 seen
// empty (a camera ray crossed it), 2 seen solid (a surface the depth showed in it). Its window's origin (a cell index)
// is at byte occ_cells^3 * 4, then 1 once set. Never light: only what is where.
RWByteAddressBuffer occ : register(u8); // reach: by its view
// The room's openings: 64 bytes each, four float4s, a corner's world position each (`crate::portals::Portal::record`).
ByteAddressBuffer portals : register(t12); // reach: by its view

static const uint OCC_UNSEEN = 0;
static const uint OCC_EMPTY = 1;
static const uint OCC_SOLID = 2;
#ifdef BODY_PASS
// Where a body with a shade of its own stands (`known` in `screenprobes_bodies.hlsl`; 3 and 4): as empty outside, in rooms as
// never seen, so that none opens a wall.
#define OCC_NOT_SEEN(w) ((w) == OCC_UNSEEN || (w) > OCC_SOLID)
#else
#define OCC_NOT_SEEN(w) ((w) == OCC_UNSEEN)
#endif
uint occ_origin_at() { return occ_cells * occ_cells * occ_cells * 4; }
int3 occ_origin() { return int3(floor(eye() / occ_cell)) - int(occ_cells / 2); }
int occ_at(int3 c, int3 origin) {
    int3 r = c - origin;
    if (any(r < 0) || any(r >= int(occ_cells))) return -1;
    uint3 u = uint3(c) & (occ_cells - 1);
    return int(((u.z * occ_cells + u.y) * occ_cells + u.x) * 4);
}

// The cells new to the window since the frame before are cleared (their slots held cells now outside it).
[numthreads(4, 4, 4)]
void occ_scroll(uint3 id : SV_DispatchThreadID)
{
    if (any(id >= occ_cells)) return;
    int3 origin = occ_origin();
    int3 old = int3(occ.Load3(occ_origin_at()));
    bool had = occ.Load(occ_origin_at() + 12) == 1;
    int3 c = origin + int3((id - uint3(origin)) & (occ_cells - 1));
    if (!had || any(c < old) || any(c >= old + int(occ_cells))) occ.Store(((id.z * occ_cells + id.y) * occ_cells + id.x) * 4, OCC_UNSEEN);
}

// The cells between the camera and what every fourth pixel shows are empty (a cell short of the surface).
// HY_OCC_QUICK: a quarter of those pixels a frame, another quarter each frame (`value`: the frame; the layer
// dispatches half as many groups across and down), stepped a whole cell at a time, and a cell already empty is not
// written again.
static const uint HY_OCC_QUICK = 1u << 22;
[numthreads(8, 8, 1)]
void occ_carve(uint3 id : SV_DispatchThreadID)
{
    float2 size = render_size();
    int3 origin = occ_origin();
    if (all(id.xy == 0)) occ.Store4(occ_origin_at(), uint4(uint3(origin), 1));
    bool quick = (hygiene & HY_OCC_QUICK) != 0;
    uint quarter = value & 3;
    int2 at = quick ? int2(id.xy) * 8 + int2(quarter & 1, quarter >> 1) * 4 + 2 : int2(id.xy) * 4 + 2;
    if (at.x >= int(size.x) || at.y >= int(size.y)) return;
    float d = depth[at];
    float3 v = mul(basis(), float3(ndc_of(at, size), 1));
    float len = length(v);
    float far = (d > 0 ? lin_depth(d) : 1e4) * len - occ_cell;
    float3 e = eye();
    float3 u = v / len;
    float step = quick ? occ_cell : occ_cell * 0.5;
    for (uint i = 0; i < (quick ? occ_cells : occ_cells * 2); i++) {
        float t = (i + 0.5) * step;
        if (t >= far) break;
        int cell = occ_at(int3(floor((e + u * t) / occ_cell)), origin);
        if (cell < 0) break;
        if (quick && occ.Load(cell) == OCC_EMPTY) continue;
        occ.Store(cell, OCC_EMPTY);
    }
}

#ifdef OCC_NO_BODIES
// A figure or a vehicle, by the title's stencil classes (bits 0 to 2: (s & 3) == 1 or (s & 7) == 2;
// `LARP_PROBE_OCC_BODIES=1` marks them). It moves, and the carve, which stops a cell short of what a pixel shows and takes a
// quarter of its pixels a frame, empties the cells it left only frames later: the road just behind a vehicle started
// its rays among them and lost the whole sky, a thin black strip that followed the vehicle. The march on screen still
// meets the body, so its shade on the ground stays.
bool body_at(int2 at) {
    if (has_stencil == 0) return false;
    uint s = stencil[at].g;
    return (s & 3u) == 1u || (s & 7u) == 2u;
}
#endif

// Whether what a pixel shows (linear depth z) is narrower than some 0.3 m one way or another, with what lies behind it a
// good way off on both sides: a fan's bars, a stud, a rail, a lamp's bulb.
bool thin_at(int2 at, float z) {
    float2 size = render_size();
    float3x3 r = basis();
    int px = int(0.15 * size.x / (2 * z * length(float3(r[0].x, r[1].x, r[2].x))));
    if (px < 1) return false;
    int2 a = max(at - px, 0), b = min(at + px, int2(size) - 1);
    // (The slanted pairs for where two bars cross.)
    float4 d = float4(depth[int2(a.x, at.y)], depth[int2(b.x, at.y)], depth[int2(at.x, a.y)], depth[int2(at.x, b.y)]);
    float4 s = float4(depth[a], depth[b], depth[int2(a.x, b.y)], depth[int2(b.x, a.y)]);
    bool4 behind = d <= 0 || DEPTH_TERMS.x / (DEPTH_TERMS.y + 1 - d) > z + 0.2;
    bool4 slanted = s <= 0 || DEPTH_TERMS.x / (DEPTH_TERMS.y + 1 - s) > z + 0.2;
    return all(behind.xy) || all(behind.zw) || all(slanted.xy) || all(slanted.zw);
}

// The cell of the surface every second pixel shows is solid. (OCC_THIN: not in a room for what `thin_at` finds: it stops
// little of the light, and its cell, half a metre a side, stopped all of it: a dark patch on the wall behind it, and a
// frame wall one sees through was a wall. `LARP_PROBE_OCC_THIN`.)
[numthreads(8, 8, 1)]
void occ_solid(uint3 id : SV_DispatchThreadID)
{
    float2 size = render_size();
    int2 at = int2(id.xy) * 2;
    if (at.x >= int(size.x) || at.y >= int(size.y)) return;
    float d = depth[at];
    if (d <= 0 || figure_at(at)) return;
#ifdef OCC_NO_BODIES
    if (body_at(at)) return;
#endif
    float z = lin_depth(d);
#ifdef OCC_THIN
    if (has_stencil != 0 && (stencil[at].g & stencil_bits) != 0 && thin_at(at, z)) return;
#endif
    float3 p = eye() + position(basis(), at, z, size);
    int cell = occ_at(int3(floor(p / occ_cell)), occ_origin());
    if (cell >= 0) occ.Store(cell, OCC_SOLID);
}

#ifdef OCC_START
// Where the ways of a probe inside at `o` (camera-relative, normal n) start in the grid (the world's): half a cell off the
// surface, or where that cell is solid (a fan before the wall, a beam under the ceiling, a wall beside it: any of them fills
// the cell it is in) the first cell that is not on the way to the camera, which sees the surface, so no wall lies between
// (`LARP_PROBE_OCC_START`). Started in a solid cell every way was blocked, and the wall there took no light from a window:
// a black patch with the cell's edges.
float3 occ_start(float3 e, float3 o, float3 n, int3 origin) {
    float3 from = e + o + n * (0.5 * occ_cell);
    float far = length(o);
    float3 to_eye = far > 1e-4 ? -o / far : n;
    float3 p = from;
    [loop] for (float t = 0.1; t < min(far, 2.5); t += 0.2) {
        int cell = occ_at(int3(floor(p / occ_cell)), origin);
        if (cell < 0 || occ.Load(cell) != OCC_SOLID) return p;
        p = e + o + n * 0.05 + to_eye * t;
    }
    return from;
}
// The `i`th start about `start` (from `occ_start`), somewhere else on the surface's plane each frame, up to 0.35 m either
// way: less than a cell, so no wall lies between. From one point all the probes over a cell saw a window or none did, and
// what stands beside them threw the shadow of whole cells; so the shadow goes softly, about as wide as the cells are.
float3 occ_start_about(float3 start, float3 n, uint i, int3 origin) {
    float2 u = frac(ray_offset(asuint(start.x) ^ asuint(start.y) * 3 ^ asuint(start.z) * 5) + i * float2(0.7548776662, 0.5698402910)) * 0.7 - 0.35;
    float3 a = normalize(cross(n, abs(n.z) < 0.9 ? float3(0, 0, 1) : float3(1, 0, 0)));
    float3 p = start + a * u.x + cross(n, a) * u.y;
    int cell = occ_at(int3(floor(p / occ_cell)), origin);
    return cell >= 0 && occ.Load(cell) == OCC_SOLID ? start : p;
}
// The way from there to `v` from the probe at `at` (both the world's).
float opening_way(float3 from, float3 v, int3 origin);
float start_way(float3 start, float3 n, uint i, float3 at, float3 v, int3 origin) {
    float3 from = occ_start_about(start, n, i, origin);
    return opening_way(from, at + v - from, origin);
}
#endif

// Whether a ray from a camera-relative place on a surface (normal n) reaches the open sky through the grid: 16 coarse
// steps out to about 15 metres, started half a cell off the surface. A solid cell blocks it; a cell never seen blocks
// it from a probe inside a room (the room's walls not yet seen) and lets it through outside. Past the window it is open.
// (The cells of four steps are read together, here and in the walks below: read one at a time each step waited for its own.)
bool occ_open(float3 o, float3 n, float3 d, bool inside) {
    if ((g4_flags & G4_OCC) == 0) return !inside;
    float3 e = eye();
    int3 origin = int3(floor(e / occ_cell)) - int(occ_cells / 2);
    float3 from = e + o + n * (0.5 * occ_cell);
    [loop] for (uint i = 0; i < 16; i += 4) {
        int4 cells;
        uint4 ws;
        [unroll] for (uint m = 0; m < 4; m++) {
            float t = occ_cell * (0.7 + 1.1 * (i + m)) + 0.03 * (i + m) * (i + m);
            cells[m] = occ_at(int3(floor((from + d * t) / occ_cell)), origin);
            ws[m] = occ.Load(max(cells[m], 0));
        }
        // The first of the four that settles it (1: open, 2: blocked).
        uint4 said = cells < 0 ? 1 : (ws == OCC_SOLID || (OCC_NOT_SEEN(ws) && inside) ? 2 : 0);
        uint first = said.x != 0 ? said.x : (said.y != 0 ? said.y : (said.z != 0 ? said.z : said.w));
        if (first != 0) return first == 1;
    }
    return true;
}

// The way of a ray from a probe outside through the grid (the steps of `occ_open`): open through cells seen empty,
// blocked by a solid cell, or open only through cells never seen (above an awning the camera stands under, behind
// the camera). Open where the grid is not filled or the sky term is off, as before.
static const uint OCC_WAY_OPEN = 0;
static const uint OCC_WAY_BLOCKED = 1;
static const uint OCC_WAY_UNSEEN = 2;
#ifdef SKYWARD
// By day outside a way whose end no camera has seen took the share of the probe's ways that are open among those known. Those are the
// level ones: between houses they are blocked, and what is over the houses is seldom looked at, so the ground there had a third to a
// tenth of its daylight. With this it goes by the ways known that are as steep as it or more, and where the probe has few of them by
// those of all probes in view, by how steep they are: under a roof or a crown the camera sees ahead of it they are blocked. For
// that a way that was seen empty up to a roof's height counts as open. (UP_AT: for each of four steepnesses this frame's open ways and all, then
// 1 and the share of those open, 0 where nothing is known.)
static const uint UP_AT = 2752;
static const float UP_ROOF = 3.2;
static const float UP_ALIKE = 0.1;
groupshared float up_known[64];     // how steep and 2, below nothing where it is blocked; 0: not known, or not asked
groupshared float2 up_told[64];     // how steep, -1 where not asked, and how high it was seen empty (metres)
groupshared uint up_room;           // whether the probe is by a room (`by_a_room`), looked at once
#ifndef UP_STEP
#define UP_STEP(i) i                // the threads that have a way each
#define UP_COUNT 64
#endif
// Before a barrier: a thread's way.
void up_way(uint gi, bool asked, float2 known, float up, float clear) {
    up_known[gi] = !asked ? 0 : known.x > 0 ? up + 2 : known.y > 0 ? -(up + 2) : 0;
    up_told[gi] = float2(asked ? up : -1, clear);
}
static float up_clear;              // that of the last way walked
// Whether a surface outside has one of a room beside it (within UP_ROOM metres in the picture): a door's frame, a window's. It goes by the share of
// all its ways as before, and tells nothing: its light goes into the room.
static const float UP_ROOM = 0.5;
bool by_a_room(int2 pixel, float z, float2 size) {
    if (has_stencil == 0) return false;
    float wide = UP_ROOM / max(z, 0.1) * 0.5 * size.x / max(length(mul(basis(), float3(1, 0, 0))), 1e-3);
    uint any_ = 0;
    [unroll] for (uint i = 0; i < 4; i++) {
        int2 by = pixel + int2(round((i < 2 ? float2(1, 0) : float2(0, 1)) * (i % 2 == 0 ? wide : -wide)));
        any_ |= stencil[clamp(by, 0, int2(size) - 1)].g & stencil_bits;
    }
    return any_ != 0;
}
uint up_band(float up) { return min(uint(max(up, 0) * 4), 3); }
// The share of the probe's ways as steep as `up` that are open, the one of the last frame counting for `n` of them. (Counted in whole
// numbers, not summed one by one: the share differs by rounding alone, under a millionth, far less than is stored or shown.)
float skyward(float up, float n) {
    float least = up - UP_ALIKE + 2;
    // (Those open, and above 16 bits all there are.)
    uint counted = 0;
    for (uint i = 0; i < UP_COUNT; i++) {
        float w = up_known[UP_STEP(i)];
        if (abs(w) >= least) counted += w > 0 ? 0x10001 : 0x10000;
    }
    float share = asfloat(sky.Load(UP_AT + 32 + up_band(up) * 4));
    return (n * (share > 0 ? share - 1 : 1) + (counted & 0xffff)) / (n + (counted >> 16));
}
// One probe in four tells its ways: enough to know the shares by, and all of them adding to the same few words held the card up.
bool up_tells(uint p) { return (p & 3) == 0; }
// Once a group, after the ways are there: its ways into this frame's count.
void skyward_told() {
    uint2 n[4] = { uint2(0, 0), uint2(0, 0), uint2(0, 0), uint2(0, 0) };
    for (uint i = 0; i < UP_COUNT; i++) {
        float2 w = up_told[UP_STEP(i)];
        float known = up_known[UP_STEP(i)];
        if (!(w.x > 0)) continue;
        bool open = known > 0 || (known == 0 && w.y > UP_ROOF);
        uint k = up_band(w.x);
        [unroll] for (uint b = 0; b < 4; b++) if (b == k && (open || known < 0)) n[b] += uint2(open ? 1 : 0, 1);
    }
    [unroll] for (uint k = 0; k < 4; k++) if (n[k].y != 0) {
        sky.InterlockedAdd(UP_AT + k * 8, n[k].x);
        sky.InterlockedAdd(UP_AT + k * 8 + 4, n[k].y);
    }
}
// Once a frame, before the probes: the shares of the ways of the frame before.
void skyward_settled(bool anew) {
    for (uint k = 0; k < 4; k++) {
        uint2 n = sky.Load2(UP_AT + k * 8);
        float was = asfloat(sky.Load(UP_AT + 32 + k * 4)), now = 1 + n.x / float(max(n.y, 1));
        if (n.y >= 32) sky.Store(UP_AT + 32 + k * 4, asuint(was > 0 && !anew ? lerp(was, now, eased(0.2)) : now));
        sky.Store2(UP_AT + k * 8, uint2(0, 0));
    }
}
#endif
#ifdef OCC_OWN
// Whether the solid cell c holds only the surface the ray starts on (at o from the camera e, normal n), and so does not
// block it (`LARP_PROBE_OCC_OWN`): some of the cell lies under that surface's plane, or less than OCC_OWN_CLEAR above it,
// and the cell over it is not solid. A road a few centimetres above a cell's edge makes the cell its own rays start in
// solid: a third to a half of them stopped there, and a soft dark lane lay along the road's crown. A wall or a vehicle
// stands more than a cell high and still blocks.
static const float OCC_OWN_CLEAR = 0.1;
bool occ_own(int3 c, float3 e, float3 o, float3 n, int3 origin) {
    float3 a = abs(n);
    float lowest = dot(n, (float3(c) + 0.5) * occ_cell - e - o) - 0.5 * occ_cell * (a.x + a.y + a.z);
    if (lowest > OCC_OWN_CLEAR) return false;
    int3 over = a.z >= max(a.x, a.y) ? int3(0, 0, n.z < 0 ? -1 : 1) : (a.x >= a.y ? int3(n.x < 0 ? -1 : 1, 0, 0) : int3(0, n.y < 0 ? -1 : 1, 0));
    int cell = occ_at(c + over, origin);
    return cell < 0 || occ.Load(cell) != OCC_SOLID;
}
#endif
uint occ_way_from(float3 e, float3 o, float3 n, float3 d) {
    if ((g4_flags & G4_OCC) == 0 || (g4_flags & G4_SKY) == 0) return OCC_WAY_OPEN;
    int3 origin = int3(floor(e / occ_cell)) - int(occ_cells / 2);
    float3 from = e + o + n * (0.5 * occ_cell);
    uint way = OCC_WAY_OPEN;
#ifdef SKYWARD
    up_clear = 16 * d.z;
#endif
    int4 cells = 0;
    uint4 ws = 0;
    [loop] for (uint i = 0; i < 16; i++) {
        [branch] if ((i & 3) == 0) {
            [unroll] for (uint m = 0; m < 4; m++) {
                float tm = occ_cell * (0.7 + 1.1 * (i + m)) + 0.03 * (i + m) * (i + m);
                cells[m] = occ_at(int3(floor((from + d * tm) / occ_cell)), origin);
                ws[m] = occ.Load(max(cells[m], 0));
            }
        }
        if (cells[i & 3] < 0) break;
        uint w = ws[i & 3];
#ifdef OCC_OWN
        [branch] if (w == OCC_SOLID) {
            float t = occ_cell * (0.7 + 1.1 * i) + 0.03 * i * i;
            if (occ_own(int3(floor((from + d * t) / occ_cell)), e, o, n, origin)) continue;
        }
#endif
        if (w == OCC_SOLID) return OCC_WAY_BLOCKED;
#ifdef SKYWARD
        if (w == OCC_UNSEEN && way == OCC_WAY_OPEN) up_clear = (occ_cell * (0.7 + 1.1 * i) + 0.03 * i * i) * d.z;
#endif
        if (w == OCC_UNSEEN) way = OCC_WAY_UNSEEN;
    }
    return way;
}
uint occ_way(float3 o, float3 n, float3 d) { return occ_way_from(eye(), o, n, d); }

// The cube's light that way (the scene's units), its sun held: no more than four times the luminance of the sky's
// level (the cube 30 degrees up, four ways round).
float cube_level_at(float z) {
    float r = sqrt(1 - z * z);
    float3 s = cube_sky(float3(r, 0, z)) + cube_sky(float3(-r, 0, z)) + cube_sky(float3(0, r, z)) + cube_sky(float3(0, -r, z));
    return dot(s * 0.25, float3(0.2126, 0.7152, 0.0722));
}
float3 cube_held(float3 d, float sky_level) {
    float3 c = cube_sky(d);
    return sky_level > 0 ? sun_held(c, 4 * sky_level) : c;
}
// The ground's level (the scene's units): the cube 30 degrees down, four ways round (the title's distant ground).
float3 cube_ground() {
    const float r = 0.8660254, z = -0.5;
    return 0.25 * (cube_sky(float3(r, 0, z)) + cube_sky(float3(-r, 0, z)) + cube_sky(float3(0, r, z)) + cube_sky(float3(0, -r, z)));
}
// The cube's ground level and its sky level 30 degrees up (the scene's units), read once a trace thread.
struct CubeLevels { float3 ground; float sky; };
CubeLevels cube_levels() {
    CubeLevels c;
    c.ground = cube_ground();
    c.sky = cube_level_at(0.5);
    return c;
}
// The mean albedo about a probe's pixel (nine G-buffer reads 32 pixels apart), or 0.3 where the G-buffer's colour is not bound.
float local_albedo(int2 pixel) {
    uint w, h;
    albedo.GetDimensions(w, h);
    if (w == 0 || h == 0) return 0.3;
    float s = 0;
    [unroll] for (int y = -1; y <= 1; y++)
        [unroll] for (int x = -1; x <= 1; x++)
            s += dot(albedo[clamp(pixel + int2(x, y) * scaled_px(32, pixel_scale()), 0, int2(w, h) - 1)].rgb, 1.0 / 3);
    return saturate(s / 9);
}

// The room's openings, per probe: a slot an opening (of the 64 looked at together): the way to it and how narrow its light
// is about that way, and its light (0: none; below 0: with the open sky beyond it).
groupshared float4 opening_dir[64];
groupshared float opening_light_of[64];
// Bits 0-7: a list of the openings whose ways are looked at. Bits 8-12: which of the ways to the opening of the slot's own
// number are open.
groupshared uint opening_ways[64];
groupshared uint opening_listed;

// The solid angle of the triangle (a, b, c) seen from the origin (Van Oosterom and Strackee).
float triangle_angle(float3 a, float3 b, float3 c) {
    float la = length(a), lb = length(b), lc = length(c);
    float num = dot(a, cross(b, c));
    float den = la * lb * lc + dot(a, b) * lc + dot(a, c) * lb + dot(b, c) * la;
    return abs(2 * atan2(num, den));
}

// The light of the room's openings on the ray `d` of a probe inside a room at `o` (camera-relative, normal n): each
// opening seen from the probe is an area light of its solid angle, its radiance, where the grid shows open sky beyond,
// what the ray meets that way (`beyond_opening`: the street, or the sky for a ray steep enough), else the street's
// level (the view through a window is mostly the street and the houses across): the cube's ground level times
// OPENING_STREET. An opening's light is spread over the probe's rays about its direction (a lobe as wide as the
// opening or a texel, whichever is wider, whose integral over the sphere is the radiance times the solid angle); the
// title's gather then weighs it by the cosine. The part of an opening the grid shows behind a solid cell is left out. Every thread
// of the group calls this (it has barriers); `use` false gives 0.
// The mean light of the surfaces outside, seen on screen by day, to the cube's ground level (the cube 30 degrees
// down): 0.39 and 0.45 in the street at 13:00 and 18:30, 0.65 through a living room's windows at 13:00.
static const float OPENING_STREET = 0.5;
float k_street() { return OPENING_STREET; }
// What a ray that leaves a room (through an opening, or out through the grid) meets beyond, by its own direction:
// the street and the houses across (the cube's ground level x OPENING_STREET) up to WINDOW_SKY_LOW of the ray's
// height, the sky cube that way above WINDOW_SKY_HIGH, blended between. Through the windows of a living room at
// 13:00 the ray-traced rays that left on screen came back at about the street's level (0.1 to 0.6 x the cube's
// ground) even at more than 24 degrees up, not at the sky's (6 to 8 x the cube's ground near the horizon): so a floor
// or a table below a window, whose rays meet it from below, no longer takes the horizon's sky over the whole window,
// while the walls level with it took the street's.
static const float WINDOW_SKY_LOW = 0.5;
static const float WINDOW_SKY_HIGH = 0.87;
float3 beyond_opening(float3 d, float3 street, float sky_level) {
    float s = smoothstep(WINDOW_SKY_LOW, WINDOW_SKY_HIGH, d.z);
    return s > 0 ? lerp(street, cube_held(d, sky_level), s) : street;
}
// 1 where no solid cell of the grid lies on the way from `from` (world) to the point `v` (from the probe) short of
// it by a cell and a half, else 0.
float opening_way(float3 from, float3 v, int3 origin) {
    float dist = length(v);
    float3 dv = dist > 0 ? v / dist : 0;
    float reach = dist - 1.5 * occ_cell;
    [loop] for (uint i = 0; i < 16; i += 4) {
        uint4 said;
        [unroll] for (uint m = 0; m < 4; m++) {
            float t = occ_cell * (0.7 + 1.1 * (i + m));
            int cell = occ_at(int3(floor((from + dv * t) / occ_cell)), origin);
            uint w = occ.Load(max(cell, 0));
            said[m] = t >= reach || cell < 0 ? 1 : (w == OCC_SOLID ? 2 : 0);
        }
        uint first = said.x != 0 ? said.x : (said.y != 0 ? said.y : (said.z != 0 ? said.z : said.w));
        if (first != 0) return first == 1 ? 1 : 0;
    }
    return 1;
}
// The set's opening plane (`LARP_PROBE_OPENING_PLANE`, `0` leaves it out) and its log: set true in the text the pass is compiled from
// (`crate::screenprobes::source`), so with the switch off the pass is the code it was.
static const bool OPEN_PLANE = false;
static const bool OPEN_PLANE_LOG = false;
// The log's word of opening k, after the grid's origin: the frame's low 16 bits, then the points tested and shut.
uint occ_plane_at(uint k) { return occ_origin_at() + 16 + k * 4; }
// The share of an opening (world corners w0..w3, round it; a triangle without w3) left open by what the grid holds at
// its own plane: a curtain, a blind or a shut door, which the ways to it (`opening_way`, short of it by a cell and a
// half) never reach. Points over its face, 3 x 3 on a quad (a cell in from its edges, where the wall round it shares
// the cells) and the centre and three between it and the corners on a triangle, each read just inside the plane on
// the probe's side (0.1 and 0.35 m): a point is shut where either cell is solid. Half of the points shut or fewer: 1;
// all: 0; between, in proportion. An opening under two cells across either way is not tested (1): no point of it
// is a cell from its frame. Cells never seen or empty leave it open.
// It depends on the opening and on which side of it the probe is, nothing else: `trace_planes` counts the shut points of
// both sides once a trace, 16 bytes an opening in the trace's record (the plane's normal; then the points shut on the
// normal's side and on the other, 8 bits each, and the points tested, 0: not tested), and the trace looks them up.
static const uint PLANES_AT = TRACE_AT + 256;
float3 opening_centre(float3 w0, float3 w1, float3 w2, float3 w3, bool quad) {
    return quad ? (w0 + w1 + w2 + w3) * 0.25 : (w0 + w1 + w2) / 3;
}
uint openings_count() { return (g4_flags & G4_OPENINGS) != 0 && (g4_flags & G4_CUBE) != 0 ? min(portal_count, 256u) : 0; }
uint4 opening_plane(float3 w0, float3 w1, float3 w2, float3 w3, bool quad, int3 origin) {
    float3 u = w1 - w0, v = (quad ? w3 : w2) - w0;
    float lu = length(u), lv = length(v);
    float3 nrm = cross(w1 - w0, w2 - w0);
    float ln = length(nrm);
    if (ln <= 0 || (quad && min(lu, lv) < 2 * occ_cell)) {
        return 0;
    }
    float3 centre = opening_centre(w0, w1, w2, w3, quad);
    nrm /= ln;
    float su = quad ? occ_cell / lu : 0, sv = quad ? occ_cell / lv : 0;
    uint total = quad ? 9 : 4, shut = 0;
    [loop] for (uint i = 0; i < total * 2; i++) {
        uint at = i % total;
        float3 p, side = i < total ? nrm : -nrm;
        if (quad) {
            float s = at % 3 == 0 ? su : (at % 3 == 1 ? 0.5 : 1 - su);
            float t = at / 3 == 0 ? sv : (at / 3 == 1 ? 0.5 : 1 - sv);
            p = w0 + u * s + v * t;
        } else {
            p = at == 0 ? centre : lerp(at == 1 ? w0 : (at == 2 ? w1 : w2), centre, 0.5);
        }
        int near_cell = occ_at(int3(floor((p + side * 0.1) / occ_cell)), origin);
        int deep_cell = occ_at(int3(floor((p + side * 0.35) / occ_cell)), origin);
        bool solid = (near_cell >= 0 && occ.Load(near_cell) == OCC_SOLID) || (deep_cell >= 0 && occ.Load(deep_cell) == OCC_SOLID);
        shut += solid ? (i < total ? 1 : 256) : 0;
    }
    return uint4(asuint(nrm), shut | total << 16);
}
[numthreads(64, 1, 1)]
void trace_planes(uint3 id : SV_DispatchThreadID)
{
    uint k = id.x;
    if (!OPEN_PLANE || k >= openings_count() || (g4_flags & G4_OCC) == 0) return;
    float4 c0 = asfloat(portals.Load4(k * 64));
    float3 w0 = c0.xyz, w1 = asfloat(portals.Load3(k * 64 + 16)), w2 = asfloat(portals.Load3(k * 64 + 32)), w3 = asfloat(portals.Load3(k * 64 + 48));
    bool quad = c0.w >= 4;
    sky.Store4(PLANES_AT + k * 16, opening_plane(w0, w1, w2, w3, quad, occ_origin()));
}
// The share of an opening left open for a probe at `probe` (the world's), from its record `w` (`opening_plane`).
float opening_plane_open(uint4 w, float3 centre, float3 probe, out uint shut, out uint total) {
    total = w.w >> 16;
    shut = dot(asfloat(w.xyz), probe - centre) < 0 ? w.w >> 8 & 255 : w.w & 255;
    return total == 0 ? 1 : saturate(2 - 2 * float(shut) / float(total));
}
// `any`: some ray of the probe may take them (an active probe inside); the group's openings are not looked at otherwise.
// With HY_OPEN_SOLID each opening is looked at for the probe whether or not the ray of the thread that looks at it
// reached a surface (else an opening was left out of every ray of the probe when that one ray hit), and `level` is this
// thread's openings' share of the probe's mean light from them, worked out from their solid angles: the sum of seen x
// omega x their light / 2 pi (the scene's units), whatever the probe's rays reach on screen.
//
// A thread an opening finds which of them count and lists their ways through the grid (five an opening), then the group's
// threads walk those side by side, a way a thread: walked by the opening's own thread one after the other they kept the
// whole group waiting for five walks, most of its threads idle. Past 64 openings (256 at most) they take turns: the group's
// memory for all of them at once would keep other groups from running beside it, in every room.
void openings_begin(uint gi) {
    opening_ways[gi] = 0;
    if (gi == 0) opening_listed = 0;
}
float3 openings_light(uint gi, bool use, bool any, float3 o, float3 n, float3 d, float inv_k, CubeLevels cube, out float3 level) {
    level = 0;
    uint count = openings_count();
    if (count == 0) return 0;
    bool solid = (hygiene & HY_OPEN_SOLID) != 0;
    bool filled = (g4_flags & G4_OCC) != 0;
    float sky_level = cube.sky;
    float3 ground = cube.ground * k_street();
    float3 e = eye();
    int3 origin = occ_origin();
    float all_w = 0, sky_w = 0;
    [loop] for (uint first = 0; first < count; first += 64) {
        if (first > 0) {
            GroupMemoryBarrierWithGroupSync();
            openings_begin(gi);
            GroupMemoryBarrierWithGroupSync();
        }
        uint k = first + gi;
        bool mine = any && k < count;
        if (mine) {
            float4 c0 = asfloat(portals.Load4(k * 64)), c1 = asfloat(portals.Load4(k * 64 + 16));
            float4 c2 = asfloat(portals.Load4(k * 64 + 32)), c3 = asfloat(portals.Load4(k * 64 + 48));
            float3 a = c0.xyz - e - o, b = c1.xyz - e - o, c = c2.xyz - e - o, q = c3.xyz - e - o;
            bool quad = c0.w >= 4;
            float3 centre = (quad ? (a + b + c + q) * 0.25 : (a + b + c) / 3);
            float dist = length(centre);
            float3 dc = dist > 0 ? centre / dist : 0;
            // The cheap culls first (as `rp_openings`): the solid angle's atan2s only for an opening that can count.
            float omega = 0;
            [branch] if ((solid ? any : use) && dist < 40 && dot(dc, n) > -0.1)
                omega = triangle_angle(a, b, c) + (quad ? triangle_angle(a, c, q) : 0);
            // What hangs at the opening itself (`opening_plane_open`): shut there, the ways to it would be multiplied by 0
            // and are not walked. The log is kept either way.
            float plane = omega > 1e-5 ? 1 : 0;
            if (omega > 1e-5 && filled) {
                if (OPEN_PLANE) {
                    uint shut, total;
                    plane = opening_plane_open(sky.Load4(PLANES_AT + k * 16), opening_centre(c0.xyz, c1.xyz, c2.xyz, c3.xyz, quad), e + o, shut, total);
                    if (OPEN_PLANE_LOG) occ.Store(occ_plane_at(k), (value & 0xffffu) << 16 | total << 8 | shut);
                }
                if (plane > 0) {
                    uint nth, old;
                    InterlockedAdd(opening_listed, 1, nth);
                    InterlockedOr(opening_ways[nth], gi, old);
                }
            }
            opening_dir[gi] = float4(dc, omega);
            opening_light_of[gi] = plane;
        }
        GroupMemoryBarrierWithGroupSync();
        // The share of an opening not behind a solid cell short of it (the grid, if filled): the ways to its centre and to
        // its corners a quarter of the way in. A couch in front of a window, which the grid holds once seen, shades the part
        // of it it covers, not the whole (the player's figure is not held). A bit a way that is open.
        uint ways = filled && any ? opening_listed * 5 : 0;
        if (gi < ways) {
#ifdef OCC_START
            float3 start = occ_start(e, o, n, origin);
#else
            float3 from = e + o + n * (0.5 * occ_cell);
#endif
            for (uint i = gi; i < ways; i += 64) {
                uint slot = opening_ways[i / 5] & 255, at = (first + slot) * 64, way = i % 5;
                float4 c0 = asfloat(portals.Load4(at));
                float3 a = c0.xyz - e - o, b = asfloat(portals.Load3(at + 16)) - e - o;
                float3 c = asfloat(portals.Load3(at + 32)) - e - o, q = asfloat(portals.Load3(at + 48)) - e - o;
                bool quad = c0.w >= 4;
                float3 centre = (quad ? (a + b + c + q) * 0.25 : (a + b + c) / 3);
                if (way == 4 && !quad) continue;
                float3 to = way == 0 ? centre : lerp(way == 1 ? a : (way == 2 ? b : (way == 3 ? c : q)), centre, 0.25);
#ifdef OCC_START
                bool open = start_way(start, n, way, e + o, to, origin) > 0;
#else
                bool open = opening_way(from, to, origin) > 0;
#endif
                uint old;
                if (open) InterlockedOr(opening_ways[slot], 256u << way, old);
            }
        }
        GroupMemoryBarrierWithGroupSync();
        if (mine) {
            float seen = opening_light_of[gi];
            float3 dc = opening_dir[gi].xyz;
            float omega = opening_dir[gi].w;
            float4 dir_out = 0;
            float light_out = 0;
            if (seen > 0) {
                float4 c0 = asfloat(portals.Load4(k * 64));
                if (filled) seen *= float(countbits(opening_ways[gi] >> 8)) / (c0.w >= 4 ? 5 : 4);
                [branch] if (seen > 0) {
                    float3 a = c0.xyz - e - o, b = asfloat(portals.Load3(k * 64 + 16)) - e - o;
                    float3 c = asfloat(portals.Load3(k * 64 + 32)) - e - o, q = asfloat(portals.Load3(k * 64 + 48)) - e - o;
                    float3 centre = (c0.w >= 4 ? (a + b + c + q) * 0.25 : (a + b + c) / 3);
                    // Beyond the opening: the open sky where the grid lets the way out through (outside rules: unseen is
                    // open). What the ray meets there goes by the ray's own direction (`beyond_opening`), below.
                    bool sky_way = dc.z > 0.05 && occ_open(o + centre, dc, dc, false);
                    // A lobe as wide as the opening, or as a probe's texel (about 0.35 rad) where the opening is smaller.
                    float s2 = max(omega / 3.14159265, 0.35 * 0.35);
                    float kappa = 1 / s2;
                    dir_out = float4(dc, kappa);
                    light_out = seen * omega * kappa / (2 * 3.14159265 * (1 - exp(-2 * kappa))) * (sky_way ? -1 : 1);
                    level += seen * omega / (2 * 3.14159265) * (sky_way ? beyond_opening(dc, ground, sky_level) : ground);
                }
            }
            opening_dir[gi] = dir_out;
            opening_light_of[gi] = light_out;
        }
        GroupMemoryBarrierWithGroupSync();
        if (use) {
            // The openings' lobes on this ray, all and those with the open sky beyond.
            for (uint j = 0; j < min(count - first, 64); j++) {
                float l = opening_light_of[j];
                if (l == 0) continue;
                float4 od = opening_dir[j];
                float w = abs(l) * exp(od.w * (dot(d, od.xyz) - 1));
                all_w += w;
                sky_w += l < 0 ? w : 0;
            }
        }
    }
    float3 sum = 0;
    if (use) {
        sum = (all_w * ground + sky_w * (beyond_opening(d, ground, sky_level) - ground)) * inv_k;
    }
    return all(sum == sum) && all(sum < 1e30) ? sum : 0;
}

#ifdef CAR_SHADE
// The shade of vehicles on the ground (`LARP_PROBE_CAR_SHADE`, `crate::screenprobes::carshade`). A pixel of a vehicle
// (the title's stencil class 2) shows its near side alone, and the march takes a surface for a few decimetres thick: a
// ray from the road beside or under a car that passed behind that side went on through the car to the open sky. For
// rays of the ground a vehicle is solid to CAR_DEPTH behind what is seen of it.
static const float CAR_DEPTH = 2.0;
// Ground: a surface that looks up.
static const float CAR_GROUND = 0.5;
// The simple light, which marches nothing on screen: its rays look for vehicles here (`behind_vehicle`).
static const uint HY_CAR_SKY = 1u << 26;
bool vehicle_at(int2 at) { return has_stencil != 0 && (stencil[at].g & 7u) == 2u; }
// Whether a ray from the ground meets a vehicle on screen within CAR_REACH metres: past that it is over the roof.
static const float CAR_REACH = 4.0;
static const uint CAR_STEPS = 8;
bool behind_vehicle(float3x3 inv, float3 o, float3 d, float2 size) {
    [loop] for (uint i = 1; i <= CAR_STEPS; i++) {
        float f = float(i) / CAR_STEPS;
        float3 q = project_on(inv, o + d * (CAR_REACH * f * sqrt(f) + 0.03), size);
        if (q.z <= 0.05 || any(q.xy < 0) || any(q.xy > size - PIXEL_LAST)) return false;
        float s = depth[int2(q.xy)];
        if (s <= 0) continue;
        float zs = lin_depth(s);
        if (q.z > zs + 0.01 && q.z < zs + CAR_DEPTH && vehicle_at(int2(q.xy))) return true;
    }
    return false;
}
// The light of a ray that ends on a vehicle's unseen side: the ground's bounce, as from any other surface in shade, or
// by night the lamps' on it.
float3 vehicle_light(float3 ground, float albedo, float inv_k) {
    return max(ground * albedo * inv_k, albedo * lamp_term_miss(0, false, 0, inv_k, 0));
}

// How much of its light vehicles leave each tile's ground, for the history fill (`screenprobes/histfill.rs`), which
// moves a vehicle's shade with it. `words`: two halves, this frame's at byte `count` and the frame before's in the
// other. A half: this frame's ray basis (36 bytes), the camera's place (12), the render size (8), then the frame, 1
// after a camera cut, the tile's side, the tiles across, 1 once the fill has used it (76), to 80; then a tile's share
// (0..1; 2: no ground there) and the ground's height, 8 bytes.
static const uint CAR_HEAD = 80;
// The light of a ray that meets a vehicle, to that of one that does not.
static const float CAR_BOUNCE = 0.15;
groupshared uint car_met;
groupshared uint car_all;
[numthreads(32, 1, 1)]
void car_shade(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    uint t = probe_of(gid);
    float2 size = render_size();
    float3x3 r = basis();
    float3x3 inv = inverse3(r);
    int2 hi = int2(size) - 1;
    if (gi == 0) { car_met = 0; car_all = 0; }
    // The tile's first probe on the ground outside.
    bool ground = false;
    float3 x = 0, n = 0;
    float z = 0;
    for (uint k = 0; t < tiles && k < min(probe_sets, 4u) && !ground; k++) {
        uint3 w = records.Load3((t + tiles * k) * 12);
        z = asfloat(w.y);
        n = unpack_normal(w.z);
        int2 pixel = clamp(int2(w.x & 0x1fff, (w.x >> 13) & 0x1fff), 0, hi);
        ground = z >= 0 && (w.x >> 31) != 0 && n.z > CAR_GROUND && !vehicle_at(pixel) && (stencil[pixel].g & stencil_bits) == 0;
        x = position(r, pixel, z, size);
    }
    GroupMemoryBarrierWithGroupSync();
    if (ground) {
        // Every second of the trace's directions.
        float3 d = texel_direction(uint2((gi & 3) * 2 + ((gi >> 2) & 1), gi >> 2), n);
        // By the cosine, and more the higher: what blocks a low ray in a street is mostly dark already.
        float c = saturate(dot(d, n));
        uint weight = uint(c * c * 4096);
        InterlockedAdd(car_all, weight);
        if (behind_vehicle(inv, x + n * (0.02 + 0.004 * z), d, size)) InterlockedAdd(car_met, weight);
    }
    GroupMemoryBarrierWithGroupSync();
    if (gi != 0) return;
    if (t == 0) {
        words.Store3(count, asuint(r[0]));
        words.Store3(count + 12, asuint(r[1]));
        words.Store3(count + 24, asuint(r[2]));
        words.Store3(count + 36, asuint(eye()));
        words.Store2(count + 48, asuint(size));
        words.Store4(count + 56, uint4(value, (hygiene & HY_RESET) != 0 ? 1 : 0, probe_tile, (uint(size.x) + probe_tile - 1) / probe_tile));
        words.Store(count + 72, 0);
    }
    if (t < tiles) {
        float open = ground && car_all > 0 ? 1 - (1 - CAR_BOUNCE) * car_met / car_all : 2;
        words.Store2(count + CAR_HEAD + t * 8, asuint(float2(open, eye().z + x.z)));
    }
}
#endif

// The sky term for a ray that reached nothing on screen and did not leave through an opening on it (`light`: what
// the pass gave it so far; `openings`: [`openings_light`] for this ray; outside, `way` its [`occ_way`] and `p_open`
// the probe's share of open sky among its settled rays). Open to the sky through the grid: the cube that way. Blocked
// outside: the ground's bounce, the cube's ground level times the mean albedo about the probe (the surfaces that block
// the ray, an awning's underside or a wall in shade, are lit by about the ground's light). Outside through cells never
// seen: the two mixed by `p_open` (under an awning most settled rays are blocked; in the open street most are open).
// Inside, open through the grid: what the ray meets beyond (`beyond_opening`). Blocked inside: the room's light as
// before, with the openings' light added.
// (`levels`: [`cube_levels`]; `albedo`: [`local_albedo`] about the probe's pixel.)
float3 sky_term(float3 light, bool inside, float3 o, float3 n, float3 d, float albedo, float inv_k, float3 openings, uint way, float p_open, CubeLevels levels) {
    bool cube = (g4_flags & G4_CUBE) != 0 && inv_k > 0 && inv_k < 1e20;
    if ((g4_flags & G4_SKY) == 0 || !cube) return inside ? light + openings : light;
#ifdef OCC_START
    if (inside && (g4_flags & G4_OCC) != 0) o = occ_start(eye(), o, n, occ_origin()) - eye() - n * (0.5 * occ_cell);
#endif
#ifdef KEPT_LIGHT
    // (The air has looked out through the grid: `kept_air`.)
    if (inside && (hygiene & (1u << 27)) != 0) return light + openings;
#endif
    if (inside && occ_open(o, n, d, true)) {
        // Out of the room through the grid: what the ray meets beyond; with HY_OPEN_SOLID, the room's level where that is
        // brighter (a long open line inside, through a door left open, does not take a room lit by its lamps below it).
        float3 beyond = beyond_opening(d, levels.ground * k_street(), levels.sky) * inv_k;
        return (hygiene & HY_OPEN_SOLID) == 0 || dot(beyond, LUMA) >= dot(light, LUMA) ? beyond : light;
    }
    if (inside) return light + openings;
    float3 ground = levels.ground * albedo * inv_k;
    if (way == OCC_WAY_BLOCKED) return ground;
#ifdef CAR_SHADE
    if ((hygiene & HY_CAR_SKY) != 0 && n.z > CAR_GROUND) {
        float2 size = render_size();
        if (behind_vehicle(inverse3(basis()), o, d, size)) return ground;
    }
#endif
    float3 open = cube_held(d, levels.sky) * inv_k;
    return way == OCC_WAY_UNSEEN ? lerp(ground, open, saturate(p_open)) : open;
}

// the reflections' fill: the reflections' misses inside a room take the probes' light (the resolved diffuse light at
// the pixel, times refl_share, at most 1) in place of the scaled sky, by daylight only: the gate goes from 0 at a sky
// level (8 x the cube 30 degrees up, the scene's units) of 50 to 1 at 400, so rooms by night, lit by their lamps, keep
// the scaled sky unless G4_REFL_NIGHT is set. Read in `reflection_fill`'s own pass (`crate::probesky`).
float daylight_gate() {
    float l = cube_level_at(0.5);
    return l > 0 ? saturate(log2(l / 50) / 3) : 0;
}
// The reflections' exits are bound (u0, cells across and down in g4_exits): where the mirror ray leaves the room the
// reflection keeps the sky.
static const uint G4_EXITS = 16;
// The fill is whole at any hour (`LARP_NIGHT_REFLECTIONS`, while our own rays light the rooms: their light is right by night too).
static const uint G4_REFL_NIGHT = 32;
// A thread a texel of the reflections (u2, as the title's ray misses wrote them, scaled): inside a room (the stencil's
// interior bit), by daylight, the probes' resolved diffuse light there (t10) times refl_share in place of the scaled sky.
[numthreads(8, 8, 1)]
void reflection_fill(uint3 id : SV_DispatchThreadID)
{
    uint w, h;
    history.GetDimensions(w, h);
    if (id.x >= w || id.y >= h || (g4_flags & G4_CUBE) == 0) return;
    // The interior test first: outdoors the whole dispatch was the gate's four cube loads a pixel for
    // pixels that then returned. The gate (a frame-uniform value) is read only inside a room.
    uint sw, sh;
    stencil.GetDimensions(sw, sh);
    if (sw == 0) return;
    float2 uv = (float2(id.xy) + 0.5) / float2(w, h);
    if ((stencil[min(uint2(uv * float2(sw, sh)), uint2(sw, sh) - 1)].g & stencil_bits) == 0) return;
    float gate = 1;
    [branch] if ((g4_flags & G4_REFL_NIGHT) == 0) gate = daylight_gate();
    if (!(gate > 0)) return;
    uint rw, rh;
    resolved.GetDimensions(rw, rh);
    if (rw == 0) return;
    if ((g4_flags & G4_EXITS) != 0) {
        uint2 cells = uint2(g4_exits & 0xffffu, g4_exits >> 16);
        uint2 e = min(uint2(uv * float2(cells)), cells - 1);
        if (words.Load((e.y * cells.x + e.x) * 4) != 0) return;
    }
    float3 fill = un_e5(resolved[min(uint2(uv * float2(rw, rh)), uint2(rw, rh) - 1)]) * saturate(refl_share);
    float4 c = history[id.xy];
    if (!all(fill == fill) || !all(fill < 1e30)) return;
    history[id.xy] = float4(lerp(c.rgb, fill, gate), c.a);
}
