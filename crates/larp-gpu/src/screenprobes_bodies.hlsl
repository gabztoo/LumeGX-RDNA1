// The shade of vehicles and people by formula (`LARP_BODY_SHADE`, `crate::screenprobes::bodyshade`): the share of its
// surroundings that a body hides from a surface, weighted by the cosine, taken out of the light the surface gets from round
// about. `shade` writes the light so shaded and keeps what was there; `back` puts that back. `known` tells the probes' grid
// before their rays look through it that where a body stands is no wall.
cbuffer C : register(b0) { uint width; uint height; uint count; uint rooms; };
// A word a tile of 8 x 8 (1: shaded), then a word a pixel: the light as the title's resolve left it.
RWByteAddressBuffer kept : register(u0); // reach: ((width + 7) / 8) * ((height + 7) / 8) * 4 + width * height * 4
RWTexture2D<uint> light : register(u1);
Texture2D<float> depth : register(t0);
Texture2D<uint2> stencil : register(t1);
// reach given in known: 76
// The camera (the depth's two terms, the size, three rows of four), then 64 bytes a body.
ByteAddressBuffer given : register(t2); // reach: CAMERA + count * BODY
// The same for `known` and `forget`, with the bodies' places in the world and the camera's before them, and the grid (`screenprobes_sky.hlsli`).
ByteAddressBuffer stands : register(t6); // reach: CAMERA + group_x * BODY
RWByteAddressBuffer occ : register(u8); // reach: by its view
// (`known` finds the trace's camera there.)
// reach given in known: 76
struct Body {
    float3 at; uint kind;       // the middle of its foot from the camera; bit 0: a person, bit 1: in a room
    float3 ahead; float half_length;
    float3 right; float half_width;
    float3 up; float height;
};
static const uint CAMERA = 64;
static const uint BODY = 64;
Body body_from(uint4 a, uint4 b, uint4 c, uint4 d) {
    Body o;
    o.at = asfloat(a.xyz); o.kind = a.w;
    o.ahead = asfloat(b.xyz); o.half_length = asfloat(b.w);
    o.right = asfloat(c.xyz); o.half_width = asfloat(c.w);
    o.up = asfloat(d.xyz); o.height = asfloat(d.w);
    return o;
}
Body body_of(uint i) {
    uint at = CAMERA + i * BODY;
    return body_from(given.Load4(at), given.Load4(at + 16), given.Load4(at + 32), given.Load4(at + 48));
}
// How far a body's shade goes, in metres from it: less from the first, none past the second.
static const float2 REACH = float2(2.0, 3.5);
// What a body gives back of the light it hides.
static const float BACK = 0.12;

static const float4 TERMS = asfloat(given.Load4(0));
static const float3x3 ROWS = float3x3(asfloat(given.Load3(16)), asfloat(given.Load3(32)), asfloat(given.Load3(48)));
float lin(float d) { return TERMS.x / (TERMS.y + 1 - d); }
float3 place(float2 p, float z) { return z * mul(ROWS, float3(2 * (p.x + 0.5) / TERMS.z - 1, 1 - 2 * (p.y + 0.5) / TERMS.w, 1)); }
uint tile_at(uint2 group) { return (group.y * ((width + 7) / 8) + group.x) * 4; }
uint pixel_at(uint2 p) { return (((width + 7) / 8) * ((height + 7) / 8) + p.y * width + p.x) * 4; }
float3 d5(uint v) { return float3(v & 511, (v >> 9) & 511, (v >> 18) & 511) * exp2(float(v >> 27) - 24.0); }
uint e5(float3 c) {
    c = clamp(c, 0, 65408.0);
    float m = max(c.r, max(c.g, c.b));
    int e = max(-16, (int)floor(log2(max(m, 1e-30)))) + 16;
    float d = exp2(float(e - 24));
    if (floor(m / d + 0.5) >= 512.0) { d *= 2; e += 1; }
    uint3 q = (uint3)floor(c / d + 0.5);
    return q.r | (q.g << 9) | (q.b << 18) | ((uint)e << 27);
}

// An edge's part of what a polygon hides of a half sphere about n: the angle it is seen under along the normal of its plane, over 2 pi.
float side_of(float3 a, float3 b, float3 n) {
    a = normalize(a);
    b = normalize(b);
    float x = dot(a, b), y = abs(x);
    float v = (0.8543985 + (0.4965155 + 0.0145206 * y) * y) / (3.4175940 + (4.1616724 + y) * y);
    if (x <= 0) v = 0.5 * rsqrt(max(1 - x * x, 1e-7)) - v;
    return dot(cross(a, b), n) * v;
}
// The outline of a convex body as seen from the origin, edge by edge: what is under the horizon of n is cut off, and the
// two places where the outline crosses it are kept for the piece along it.
static float hidden_sum;
static float3 leaves, enters;
void outline(float3 a, float3 b, bool one, bool two, float3 n) {
    if (one == two) return;
    // (Turned the way round of the side that is seen.)
    if (two) { float3 t = a; a = b; b = t; }
    float ha = dot(a, n), hb = dot(b, n);
    if (ha <= 0 && hb <= 0) return;
    if (ha < 0) { a += (b - a) * (ha / (ha - hb)); enters = a; }
    else if (hb < 0) { b = a + (b - a) * (ha / (ha - hb)); leaves = b; }
    hidden_sum += side_of(a, b, n);
}
// What a vehicle hides: its box from a hand's width over the ground, upright to its waist and narrower to the roof. p and n: ahead, right, up.
float vehicle(float3 p, float3 n, float3 size) {
    float low = clamp(size.z * 0.17, 0.1, 0.35), waist = low + (size.z - low) * 0.5;
    // How far the roof stands in: at the front, at the sides, at the rear.
    float3 in_by = float3(size.x * 0.30, size.y * 0.20, size.x * 0.20);
    float rise = size.z - waist;
    float3 lo[4], mid[4], top[4];
    float2 corner[4] = { float2(1, -1), float2(1, 1), float2(-1, 1), float2(-1, -1) };
    float4 off = float4(p.x, p.y, -p.x, -p.y) - size.xyxy;
    float4 slope = float4(in_by.x, in_by.y, in_by.z, in_by.y);
    float4 above = off * rise + slope * (p.z - waist);
    // On the body itself, or so close to it that it is a part of it: nothing.
    float4 out_by = above / sqrt(rise * rise + slope * slope);
    float away = max(max(max(off.x, off.y), max(off.z, off.w)), max(low - p.z, p.z - size.z));
    away = max(away, max(max(out_by.x, out_by.y), max(out_by.z, out_by.w)));
    if (away < 0.05) return 0;
    [unroll] for (uint k = 0; k < 4; k++) {
        float2 c = corner[k] * size.xy;
        lo[k] = float3(c, low) - p;
        mid[k] = float3(c, waist) - p;
        c -= float2(corner[k].x > 0 ? in_by.x : -in_by.z, corner[k].y * in_by.y);
        top[k] = float3(c, size.z) - p;
    }
    bool under = p.z < low, over = p.z > size.z;
    bool4 lower = off > 0, upper = above > 0;
    hidden_sum = 0;
    leaves = 0;
    enters = 0;
    [unroll] for (uint i = 0; i < 4; i++) {
        uint j = (i + 1) & 3, h = (i + 3) & 3;
        outline(lo[i], lo[j], lower[i], under, n);
        outline(mid[i], mid[j], upper[i], lower[i], n);
        outline(top[i], top[j], over, upper[i], n);
        outline(lo[i], mid[i], lower[h], lower[i], n);
        outline(mid[i], top[i], upper[h], upper[i], n);
    }
    if (dot(leaves, leaves) > 0 && dot(enters, enters) > 0) hidden_sum += side_of(leaves, enters, n);
    return saturate(abs(hidden_sum));
}
// What a ball hides: v from the surface to its middle.
float ball(float3 v, float3 n, float r) {
    float l2 = max(dot(v, v), 1e-6), l = sqrt(l2), c = dot(n, v) / l, h2 = l2 / (r * r), k2 = 1 - h2 * c * c;
    if (h2 <= 1.0001) return 0;
    if (k2 <= 0) return max(c, 0) / h2;
    float o = c * acos(clamp(-c * sqrt((h2 - 1) / max(1 - c * c, 1e-6)), -1, 1)) - sqrt(k2 * (h2 - 1));
    return saturate((o / h2 + atan(sqrt(k2 / (h2 - 1)))) / 3.14159265);
}
// A person standing: legs, hips, chest, head.
static const float2 BALLS[5] = { float2(0.137, 0.088), float2(0.330, 0.093), float2(0.549, 0.110), float2(0.725, 0.110), float2(0.923, 0.066) };
float person(float3 p, float3 n, float height) {
    if (length(p.xy) < 0.16 * height && p.z > 0.03 * height && p.z < 1.03 * height) return 0;
    float open = 1;
    [unroll] for (uint k = 0; k < 5; k++) open *= 1 - ball(float3(0, 0, BALLS[k].x * height) - p, n, BALLS[k].y * height);
    return 1 - open;
}

groupshared uint near_bits, far_bits, near_us, changed;
groupshared uint was[64], is[64];

[numthreads(8, 8, 1)]
void shade(uint3 id : SV_DispatchThreadID, uint3 group : SV_GroupID, uint gi : SV_GroupIndex) {
    if (gi == 0) { near_bits = 0; far_bits = 0xffffffff; near_us = 0; changed = 0; }
    GroupMemoryBarrierWithGroupSync();
    bool there = id.x < width && id.y < height;
    float d = 0;
    [branch] if (there) d = depth[id.xy];
    if (d > 0) { InterlockedMax(near_bits, asuint(d)); InterlockedMin(far_bits, asuint(d)); }
    GroupMemoryBarrierWithGroupSync();
    // Which bodies are near what this tile shows.
    [branch] if (gi == 0 && near_bits != 0) {
        float z0 = lin(asfloat(near_bits)), z1 = lin(asfloat(far_bits));
        float3 lo = 1e30, hi = -1e30;
        [unroll] for (uint k = 0; k < 4; k++) {
            float2 c = float2(group.xy * 8) + float2(k & 1, k >> 1) * 8 - 0.5;
            float3 a = place(c, z0), b = place(c, z1);
            lo = min(lo, min(a, b));
            hi = max(hi, max(a, b));
        }
        uint bits = 0;
        [loop] for (uint i = 0; i < count; i++) {
            Body b = body_of(i);
            float3 m = b.at + b.up * (b.height * 0.5);
            float r = length(float3(b.half_length, b.half_width, b.height * 0.5)) + REACH.y;
            float3 o = max(max(lo - m, m - hi), 0);
            if (dot(o, o) < r * r) bits |= 1u << i;
        }
        near_us = bits;
    }
    GroupMemoryBarrierWithGroupSync();
    uint left = near_us;
    float open = 1;
    [branch] if (left != 0 && d > 0) {
        float z = lin(d);
        float3 p = place(id.xy, z);
        // The way the surface faces, from the nearer neighbour of each two.
        float4 e;
        [unroll] for (uint k = 0; k < 4; k++) {
            int2 q = int2(id.xy) + int2(k == 0 ? -1 : k == 1 ? 1 : 0, k == 2 ? -1 : k == 3 ? 1 : 0);
            e[k] = all(q >= 0) && all(q < int2(width, height)) ? depth[q] : 0;
        }
        float4 w = abs(e - d) + (e > 0 ? 0 : 1);
        float3 x = w.x < w.y ? p - place(id.xy + float2(-1, 0), lin(e.x)) : place(id.xy + float2(1, 0), lin(e.y)) - p;
        float3 y = w.z < w.w ? p - place(id.xy + float2(0, -1), lin(e.z)) : place(id.xy + float2(0, 1), lin(e.w)) - p;
        float3 n = cross(y, x);
        n = dot(n, n) > 0 ? normalize(n) : float3(0, 0, 1);
        if (dot(n, p) > 0) n = -n;
        bool room = false;
        [branch] if (rooms != 0) room = (stencil[id.xy].g & 8) != 0;
        [loop] while (left != 0) {
            uint i = firstbitlow(left);
            left &= left - 1;
            Body b = body_of(i);
            // (No body shades through a room's wall.)
            if (rooms != 0 && room != ((b.kind & 2) != 0)) continue;
            float3 v = p - b.at;
            float3 q = float3(dot(v, b.ahead), dot(v, b.right), dot(v, b.up)), m = float3(dot(n, b.ahead), dot(n, b.right), dot(n, b.up));
            float3 size = float3(b.half_length, b.half_width, b.height);
            float away = length(max(float3(abs(q.xy) - size.xy, max(-q.z, q.z - size.z)), 0));
            float share = 1 - smoothstep(REACH.x, REACH.y, away);
            float hides = 0;
            [branch] if (share > 0) {
                [branch] if ((b.kind & 1) != 0) hides = person(q, m, size.z);
                else hides = vehicle(q, m, size);
            }
            open *= 1 - (1 - BACK) * hides * share;
        }
    }
    [branch] if (near_us != 0) {
        uint l = 0;
        [branch] if (there) l = light[id.xy];
        was[gi] = l;
        is[gi] = l;
        if (open < 0.997 && there) { is[gi] = e5(d5(l) * open); InterlockedOr(changed, 1); }
    }
    GroupMemoryBarrierWithGroupSync();
    if (gi == 0) kept.Store(tile_at(group.xy), changed);
    [branch] if (changed != 0 && there) {
        kept.Store(pixel_at(id.xy), was[gi]);
        light[id.xy] = is[gi];
    }
}

[numthreads(8, 8, 1)]
void back(uint3 id : SV_DispatchThreadID, uint3 group : SV_GroupID) {
    [branch] if (kept.Load(tile_at(group.xy)) != 0 && id.x < width && id.y < height) light[id.xy] = kept.Load(pixel_at(id.xy));
}

// A body hides the cells it fills, and the carve stops a cell short of its sides: never seen, they were taken for what may be a
// wall, and every way from the ground beside a body begins in one. Where the body is there is none, and it has its own shade:
// those cells get a value of their own (`OCC_BODY` and one more, by turns), by which a way outside goes on as through an empty
// one. So get only cells that lie whole within the body, and those about it whose middle the camera sees up to the body: what
// the body hides beside itself, a wall it stands against or the floor under it, stays never seen, and a cell seen solid is solid.
// Where a body has been and none is now `forget` makes them never seen again. In rooms they count as that all the time.
static const int CELLS = 64;
static const float CELL = 0.5;
static const uint UNSEEN = 0;
static const uint STANDS = 3;   // and 4
// How far behind the side of a body that is seen a cell's middle may lie: half of its longest way through.
static const float BEHIND = 0.44;
// The camera's place and which of the two values it is this time, before the bodies.
#define SEEN_FROM asfloat(stands.Load3(0))
#define TURN (STANDS + stands.Load(12))
// The cells about a body, one after another.
struct About { int3 lo; int3 n; float3 m; float3 half_size; };
About about(Body b) {
    About a;
    a.m = b.at + b.up * (b.height * 0.5);
    a.half_size = float3(b.half_length, b.half_width, b.height * 0.5);
    float3 h = a.half_size + CELL * 1.5;
    float3 r = abs(b.ahead) * h.x + abs(b.right) * h.y + abs(b.up) * h.z;
    a.lo = int3(floor((a.m - r) / CELL));
    a.n = min(int3(floor((a.m + r) / CELL)) - a.lo + 1, CELLS);
    return a;
}
int3 cell_of(About a, uint i) { return a.lo + int3(i % uint(a.n.x), i / uint(a.n.x) % uint(a.n.y), i / uint(a.n.x * a.n.y)); }
int where_in(int3 c, int3 origin) {
    uint3 u = uint3(c) & uint(CELLS - 1);
    return all(c >= origin) && all(c < origin + CELLS) ? int(((u.z * CELLS + u.y) * CELLS + u.x) * 4) : -1;
}
Body standing(uint i) {
    uint at = CAMERA + i * BODY;
    return body_from(stands.Load4(at), stands.Load4(at + 16), stands.Load4(at + 32), stands.Load4(at + 48));
}
float3x3 inverse_of(float3x3 m) {
    float3 r0 = cross(m[1], m[2]), r1 = cross(m[2], m[0]), r2 = cross(m[0], m[1]);
    return transpose(float3x3(r0, r1, r2)) / dot(m[0], r0);
}
[numthreads(64, 1, 1)]
void known(uint3 group : SV_GroupID, uint gi : SV_GroupIndex) {
    Body b = standing(group.x);
    About a = about(b);
    int3 origin = int3(occ.Load3(CELLS * CELLS * CELLS * 4));
    // The trace's camera: the depth's terms, the rows, the size.
    float2 terms = asfloat(given.Load2(8)), size = asfloat(given.Load2(68));
    float3x3 inv = inverse_of(float3x3(asfloat(given.Load3(16)), asfloat(given.Load3(28)), asfloat(given.Load3(40))));
    float3 eye = SEEN_FROM;
    uint turn = TURN, all_of = uint(a.n.x * a.n.y * a.n.z);
    // A cell's reach along the body's ways.
    float3 reach = CELL * 0.5 * float3(dot(abs(b.ahead), 1), dot(abs(b.right), 1), dot(abs(b.up), 1));
    [loop] for (uint i = gi; i < all_of; i += 64) {
        int3 c = cell_of(a, i);
        int cell = where_in(c, origin);
        if (cell < 0) continue;
        uint w = occ.Load(cell);
        if (w != UNSEEN && w < STANDS) continue;
        float3 p = (float3(c) + 0.5) * CELL, v = p - a.m;
        float3 out_by = abs(float3(dot(v, b.ahead), dot(v, b.right), dot(v, b.up))) - a.half_size;
        if (any(out_by >= CELL * 1.5)) continue;
        // (One that has it keeps it while the body is about: what the camera saw once is not asked again.)
        bool there = w >= STANDS || all(out_by <= -reach);
        [branch] if (!there) {
            float3 s = mul(inv, p - eye);
            [branch] if (s.z > 0.05) {
                float2 at = float2(s.x / s.z + 1, 1 - s.y / s.z) * 0.5 * size;
                [branch] if (all(at >= 0) && all(at < size)) {
                    float d = depth[uint2(at)];
                    uint g = stencil[uint2(at)].g;
                    float seen = d > 0 ? terms.x / (terms.y + 1 - d) : 1e9;
                    there = s.z < seen + ((g & 7) == 2 || (g & 3) == 1 ? BEHIND : 0);
                }
            }
        }
        if (there) occ.Store(cell, turn);
    }
}
// The bodies of the frame before: what they had and none has now.
[numthreads(64, 1, 1)]
void forget(uint3 group : SV_GroupID, uint gi : SV_GroupIndex) {
    About a = about(standing(group.x));
    int3 origin = int3(occ.Load3(CELLS * CELLS * CELLS * 4));
    uint turn = TURN, all_of = uint(a.n.x * a.n.y * a.n.z);
    [loop] for (uint i = gi; i < all_of; i += 64) {
        int cell = where_in(cell_of(a, i), origin);
        [branch] if (cell >= 0) {
            uint w = occ.Load(cell);
            if (w >= STANDS && w != turn) occ.Store(cell, UNSEEN);
        }
    }
}
