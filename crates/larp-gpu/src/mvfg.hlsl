// mvfg.hlsl - the layer's own frame generation from the title's motion vectors and depth (crate::mvfg). From
// Larp-Navi (kazin1898/Larp-Navi, GPL-3.0-or-later), where Yve added it (8f9b63f), ported from the PS5 frame generator
// ps5-mvfg (Swordpdf/ps5-mvfg, now ps5-fgng, GPL-3.0-or-later; native/m3b3/mvfg.comp) by Swordpdf and contributors.
// Changed in LumeGX by SonicRaT, Ticklect and gabztoo. One source, compiled once per pass with PASS defined.
//
// Convention: motion vectors in render pixels after the title's scale, pointing from frame B (the newer, t = 1) to
// frame A (the older, t = 0): A(p + m(p)) = B(p). Depth is kept as rz, 1 at the near plane and 0 at the far one
// (the title's own depth where it is inverted, else 1 - depth), so "farther" is "smaller" in every comparison.
//
// passes: 1 prep (B's motion dilated by nearest depth), 0 clear (keys and level 0, before each generated frame),
// 2 scatter keys (B's texels to time t, 2x2 footprint, the nearest wins; then A's that B does not show, where the title's
// camera is known), 3 scatter motion (the winners),
// 4 pyramid down (farthest valid child), 5 pyramid up (holes take the parent), 6 resolve at the picture's size, with the
// title's interface over it where the frames are given without (F_BARE), but for the few pixels that need more work: it notes
// those, and with REST defined it makes them, 7 and 8 where text stands still in the picture (once a frame of the title's),
// 9 how bright the ground is by blocks (likewise), 10 by how much that differs at time t from where the ground comes from (before 6).
// With PLAYER defined 6 lays the player over the picture in a flick, last of all.
// HDR: compiled for a linear HDR picture (6 and on).
// LENS: compiled for a narrow view, where the title may look through a scope: 11, before all others, finds out. Before that
// 12 finds the scope's cross in both frames and 13 takes it out of them; 6 lays it over what is made.

cbuffer Constants : register(b0)
{
    uint2 rsz;      // the size of B's motion and depth in use (render pixels)
    uint2 rszA;     // A's
    uint2 osz;      // the picture's size
    float2 vscale;  // B's motion vectors to render pixels
    float2 vscaleA; // A's
    float t;        // this generated frame's time, 0 (A) to 1 (B)
    uint level;     // passes 4 and 5: the finer level of the two
    uint flags;
    float nearp;    // the near and far plane distances
    float farp;
    uint ofA;       // passes 2 and 3: A's texels, which only the camera can place (cam: A's to B's, camAt: to that at time t)
    uint2 vsz;
    uint2 vszA;
    float2 jit;     // the jitter B's depth and motion were drawn with, in render pixels: texel q shows q + 0.5 - jit
    float2 jitA;    // A's
    // F_CAMERA: from one frame's clip space (no jitter) to another's: of x, y and w what each takes of a row vector.
    float4 cam[3];     // pass 1: B's to A's; pass 6: that at time t to A's
    float4 camAt[3];   // pass 1: its first number how far off what the camera goes round is, where that is known (else 0); passes 2 and 3: B's to that at time t; pass 6: that at time t to B's. The camera turns about
                       // something (the player), so the way between is an arc
    float4 camOld[3];  // F_OLDER: A's to that of the frame before A
    uint bars;      // the title's black bars: rows at the top, and as many at the bottom, of A (the low half) and of B
};
// What lies under a bar is no part of the picture, though the depth and the motion go on there: a sample that lands there
// takes the picture's nearest row, and such a frame does not show the place.
uint barA() { return bars & 0xFFFFu; }
uint barB() { return bars >> 16; }
bool barred(uint bar, int y) { return y < int(bar) || y >= int(osz.y - bar); }

// flags
#define F_DEPTH_INVERTED 1u
#define F_SHOW_B 4u    // no history (first frame, reset): the generated frame is B
#define F_NOGAP 8u
#define F_NOEDGE 16u
#define F_NOSHADE 32u
#define F_NOCORE 64u
#define F_NOBOTH 128u
#define F_MVFLIP 256u  // the title's vectors point the other way
#define F_BARE 512u    // frames A and B are without the title's interface; `shown` is B with it
#define F_CAMERA 1024u // cam is the title's camera
#define F_OLDER 16384u // and camOld
#define F_CURVE 65536u // the camera goes on along a curve
#define F_NOPATH 2048u
#define F_NOSTILL 4096u
#define F_NOSHARP 8192u
#define F_NOEXACT 32768u
#define F_NOFRINGE 0x80000000u
#define F_NOFLICK 262144u  // the title's vectors are never taken for lost in a hard turn
#define F_NOWIDE 1048576u  // nor does a texel of A cover more than itself come nearer,
#define F_NOWHEEL 4194304u // nor a wheel before the road by both frames
#define F_LATE 16777216u   // camAt (cam in pass 6 too) leads to a camera turned on from that at time t
#define F_PANES 524288u    // a pane of glass is looked for, and what lies on it moves with it
#define F_ROAD 2097152u    // light and shadow on the road go by its look about a place and its colours
#define F_APART 8388608u   // the title's interface is on a plane of its own, or in `shown`: the frames have none of it
#define F_CROSS 131072u // LENS: frames A and B are without the scope's cross; B's alpha is how much of the picture it lets through

Texture2D<float4> frameA : register(t0);
Texture2D<float4> frameB : register(t1);
Texture2D<float4> depthB : register(t2);
Texture2D<float4> mvB : register(t3);
Texture2D<float4> depthA : register(t4);
Texture2D<float4> mvA : register(t5);
Texture2D<float4> shown : register(t6);  // F_BARE: B with the title's interface
RWTexture2D<float4> dil : register(u0);
#ifdef __spirv__
[[vk::image_format("r32ui")]] // (Or nothing could be added to it at once.)
#endif
RWBuffer<uint> keys : register(u1);
RWTexture2D<float4> lvl[7] : register(u2);
RWTexture2D<float4> outImg : register(u9);
SamplerState linearClamp : register(s0);

// Behind the keys: whether the camera is told (1), B's and A's way to the time generated (24), then by blocks
uint blocks(uint2 size, uint of) { const uint2 n = (size + of - 1u) / of; return n.x * n.y; }
uint block_at(uint2 p, uint2 size, uint of) { return p.y / of * ((size.x + of - 1u) / of) + p.x / of; }
// which of A's texels are carried (8 x 8 of them, a bit each),
uint a_used(uint2 p) { return rsz.x * rsz.y + 25u + 2u * block_at(p, rszA, 8u); }
// which pixels REST makes (likewise),
uint left_over(uint2 p) { return rsz.x * rsz.y + 25u + 2u * (blocks(rszA, 8u) + block_at(p, osz, 8u)); }
// the darkest and the brightest of what stands unchanged in 16 x 16 pixels (and, bit 24, whether text stands there),
uint standing(uint2 p) { return rsz.x * rsz.y + 25u + 2u * (blocks(rszA, 8u) + blocks(osz, 8u) + block_at(p, osz, 16u)); }
// and which pixels are such text.
uint letters(uint2 p) { return rsz.x * rsz.y + 25u + 2u * (blocks(rszA, 8u) + blocks(osz, 8u) + blocks(osz, 16u) + block_at(p, osz, 8u)); }
// Which of A's texels B shows as well (likewise), and by 2 x 2 of A's one of B's texels that was there: 1 and its place.
uint after() { return rsz.x * rsz.y + 25u + 2u * (blocks(rszA, 8u) + 2u * blocks(osz, 8u) + blocks(osz, 16u)); }
uint in_both(uint2 p) { return after() + 2u * block_at(p, rszA, 8u); }
uint partner(uint2 p) { return after() + 2u * blocks(rszA, 8u) + block_at(p, rszA, 2u); }
// Whether the player turned with the camera (PASS 1).
uint turns_too() { return after() + 2u * blocks(rszA, 8u) + blocks(rszA, 2u); }
// How bright what stands still is in 8 x 8 pixels of A and of B (PASS 9).
uint bright(uint2 cell) { return turns_too() + 1u + 2u * (cell.y * ((osz.x + 7u) / 8u) + cell.x); }
// And, last, how much brighter than there what comes from A, and from B, is at time t (PASS 10).
uint brighter(uint2 cell) { return bright(cell) + 2u * blocks(osz, 8u); }
// Through a scope the title draws what is seen larger than its depth and motion vectors have it, about the middle, and lays the
// scope's tube and cross over that; neither is in them. It also bends it, as a lens does: 1.49 times in the middle, 1.34 near
// the tube. How much larger in the middle (1: no scope), PASS 11 leaves behind all that.
#define BENDS 0.44
uint lens_at() { return bright(uint2(0u, 0u)) + 4u * blocks(osz, 8u); }
// Behind that where the middle of the scope's cross is in A (0) and in B (1), and whether it was found in both (PASS 12).
uint cross_at(uint of) { return lens_at() + 1u + 2u * of; }
uint crossed() { return lens_at() + 5u; }
// Without a scope that word says whether one goes over water (PASS 1).
#ifdef LENS
bool on_water() { return false; }
#else
bool on_water() { return keys[crossed()] == 3u; }
#endif
// cam as PASS 1 has it, B's to A's: 12.
uint whole_way(uint i) { return lens_at() + 6u + i; }
#ifdef LENS
static const float lens = asfloat(keys[lens_at()]);
#define jit (lens * jit)
#define jitA (lens * jitA)
// Where in the title's own view a place `u` as seen through the scope is (from its middle, in heights of the picture), `by`
// times as large in the middle, and back.
float2 under(float2 u, float by) { return by > 1.0 ? u * (1.0 + BENDS * dot(u, u)) / by : u; }
float2 above(float2 v, float by)
{
    const float far_ = length(v) * by;
    float r = far_ / (1.0 + BENDS * min(far_ * far_, 0.5));
    [unroll] for (int i = 0; i < 3; ++i)
        r -= (r * (1.0 + BENDS * r * r) - far_) / (1.0 + 3.0 * BENDS * r * r);
    return by > 1.0 ? v * (far_ > 1e-6 ? r * by / far_ : by) : v;
}
// The texel of the title's depth and motion for a texel as seen.
int2 unseen(int2 q, uint2 size) { const float2 c = 0.5 * float2(size); return clamp(int2(floor(c + under((float2(q) + 0.5 - c) / float(size.y), lens) * float(size.y))), int2(0, 0), int2(size) - 1); }
// The motion of what is seen at texel `q`, from that in the title's own view.
float2 as_seen(float2 m, int2 q, uint2 size)
{
    const float2 u = (float2(q) + 0.5 - 0.5 * float2(size)) / float(size.y);
    return (above(under(u, lens) + m / float(size.y), lens) - u) * float(size.y);
}
#else
#define lens 1.0
int2 unseen(int2 q, uint2 size) { return q; }
float2 as_seen(float2 m, int2 q, uint2 size) { return m; }
#endif

float rz_of(float d) { return (flags & F_DEPTH_INVERTED) != 0u ? d : 1.0 - d; }
float meters(float rz)
{
    const float n = min(nearp, farp), f = max(nearp, farp);
    const float far_inf = n / max(rz, 1e-9);
    const float finite = n * f / (n + max(rz, 0.0) * (f - n));
    return rz <= 0.0 ? 1e5 : ((f > 1e6 || f <= n) ? far_inf : finite);
}
float2 mv_of(Texture2D<float4> tex, int2 q, float2 s)
{
    const float2 m = tex.Load(int3(q, 0)).xy * s;
    return (flags & F_MVFLIP) != 0u ? -m : m;
}
float rzB(int2 q) { return rz_of(depthB.Load(int3(unseen(clamp(q, int2(0, 0), int2(rsz) - 1), rsz), 0)).x); }
float rzA(int2 q) { return rz_of(depthA.Load(int3(unseen(clamp(q, int2(0, 0), int2(rszA) - 1), rszA), 0)).x); }
int2 motion_coord(int2 q, uint2 r, uint2 v)
{
    const int2 p = clamp(q, int2(0, 0), int2(r) - 1);
    if (all(r == v))
        return p;
    return clamp(int2((float2(p) + 0.5) * float2(v) / float2(r)), int2(0, 0), int2(v) - 1);
}
// The texel of B's (A's) depth and motion that shows a place of the picture, in render pixels.
int2 texB(float2 u) { return int2(floor(u + jit)); }
int2 texA(float2 u) { return int2(floor(u + jitA)); }
float2 mB(int2 q) { return as_seen(mv_of(mvB, motion_coord(unseen(q, rsz), rsz, vsz), vscale), q, rsz); }
float2 mA(int2 q) { return as_seen(mv_of(mvA, motion_coord(unseen(q, rszA), rszA, vszA), vscaleA), q, rszA); }

// By the title's camera alone: where a place `u` of one frame (render pixels of a frame of `from`), `rz` deep, is in the
// other (of `to`), and how much farther from the camera it is there.
float3 by_camera(float4 m[3], float2 u, float rz, uint2 from, uint2 to)
{
#ifdef LENS
    const float2 at = 0.5 + under((u - 0.5 * float2(from)) / float(from.y), lens) * float(from.y) / float2(from);
#else
    const float2 at = u / float2(from);
#endif
    const float4 p = float4(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, rz_of(rz), 1.0);
    const float3 c = float3(dot(p, m[0]), dot(p, m[1]), dot(p, m[2]));
    if (c.z < 1e-4)
        return float3(-1e5, -1e5, 1.0);
    const float2 is = float2(c.x / c.z * 0.5 + 0.5, 0.5 - c.y / c.z * 0.5) * float2(to);
#ifdef LENS
    return float3(0.5 * float2(to) + above((is - 0.5 * float2(to)) / float(to.y), lens) * float(to.y), c.z);
#else
    return float3(is, c.z);
#endif
}
// A depth in B is kept as rz; 1 / z is that and a bit. `z` times `by` as far from the camera:
float beyond() { const float n = min(nearp, farp); return n / max(max(nearp, farp) - n, 1e-9); }
float farther(float rz, float by) { return rz > 0.0 ? max((rz + beyond()) / max(by, 1e-4) - beyond(), 1e-9) : 0.0; }
// How far along its line on the screen from A to B a thing is at time t, being `k` times as far from the camera in A as
// in B: even steps in the world are not even on the screen, least so near its sides in a fast turn.
float along(float k) { return t / ((1.0 - t) * k + t); }
// In a flick the title may give motion for another view. PASS 1 then checks the camera against depth instead.
static const uint camera_mode = keys[rsz.x * rsz.y];
bool by_depth() { return camera_mode == 3u; }
// How far what is at a place of A goes by itself in a frame, beside what the camera makes of it: 0 where it stands still.
float2 own_way(float2 q, float d)
{
    if ((flags & F_OLDER) == 0u || by_depth())
        return float2(0.0, 0.0);
    const float2 own = mA(texA(q)), said = by_camera(camOld, q, d, rszA, rszA).xy - q;
    return length(own - said) < 0.8 + 0.02 * length(said) ? float2(0.0, 0.0) : said - own;
}
bool stands(float2 q, float d) { return all(own_way(q, d) == 0.0); }
// The same without a limit below which it is none.
float2 own_way_exact(float2 q, float d) { return by_camera(camOld, q, d, rszA, rszA).xy - q - mA(texA(q)); }
// When the turn itself accounts for most of the motion, or close leaves go by fast, the other frame left a second edge.
bool past_sky(float2 u, float2 to, float2 sky, float part)
{
    const float past = length(to - sky);
    return past > max(4.0 * part, length(sky - u)) && past < 0.04 * part * float(rsz.x);
}
// Whether the camera's matrices are this frame's: PASS 1 leaves it behind the keys.
#define FROM_A 8.0 // (as k: a texel of A; -8 one that stands still)
float k_of(float4 v) { return abs(v.w) == FROM_A ? 1.0 : abs(v.w); }
// What moves by itself: B's texel at `u`, `d` deep, that was `m` farther on in A. Where it was and where it is, both as
// the camera at time t has them, and evenly from one to the other: the camera's arc and its own way. xy the place at
// time t, z how far from the camera there, w how far it was in A.
float4 carried(float4 fromB[3], float4 fromA[3], float2 u, float d, float2 m, float k)
{
    const float zB = meters(d), dA = farther(d, k);
    const float3 a = by_camera(fromA, u + m, dA, rszA, rsz), b = by_camera(fromB, u, d, rsz, rsz);
    const float2 z = float2(a.z * meters(dA), b.z * zB);
    if (a.x == -1e5 || b.x == -1e5 || any(z <= 0.0))
        return float4(u + (1.0 - t) * m, zB, zB);
    const float at = lerp(z.x, z.y, t);
    return float4(lerp(a.xy * z.x, b.xy * z.y, t) / at, at, meters(dA));
}
bool camera_told() { return (flags & F_CAMERA) != 0u && (camera_mode & 1u) != 0u; }

// A place (render pixels) `z` metres deep as a vector even in the world, and back.
float3 whole(float2 u, float z, uint2 of) { return float3((u / float2(of) * 2.0 - 1.0) * z, z); }
float2 place(float3 v, uint2 of) { return (v.xy / v.z * 0.5 + 0.5) * float2(of); }

// What the camera follows (the player, their limbs): it moves far less on the screen than what is far away. `m`: cam.
bool follows(float4 m[3], float2 u, float2 own) { return length(own) < 0.5 * length(by_camera(m, u, 0.0, rsz, rsz).xy - u); }
// The same over the whole way to A, `own` too. (F_LATE: what is turned on from time t says nothing of how the camera went.)
bool follows_whole(float2 u, float2 own)
{
    float4 m[3];
    [unroll] for (uint i = 0u; i < 3u; ++i)
        m[i] = asfloat(uint4(keys[whole_way(i * 4u)], keys[whole_way(i * 4u + 1u)], keys[whole_way(i * 4u + 2u)], keys[whole_way(i * 4u + 3u)]));
    return follows(m, u, own);
}
// How much farther what moves by itself was in A. A depth read off beside an outline is a hand's breadth out, in a flick
// several pixels, of each texel another way (shreds of hair and arms): of a player who turned with the camera, as far as now.
// `m`: B's to that at time t.
bool goes_along(float4 m[3], float2 u, float4 v)
{
    if (v.w <= 0.0 || keys[turns_too()] == 0u)
        return false;
    [branch] if ((flags & F_LATE) != 0u)
        return follows_whole(u, v.xy);
    return follows(m, u, (1.0 - t) * v.xy);
}
float k_then(float4 m[3], float2 u, float4 v) { return goes_along(m, u, v) ? 1.0 : v.w; }
// Where such a thing is at time t, as `carried`: it keeps its place before the camera, on whatever arc the two go.
float4 kept(float2 u, float d, float2 m) { return float4(u + (1.0 - t) * m, meters(d), meters(d)); }

// A limb swings, a plane rolls, a car goes round the camera: from how a thing went on the screen before and how it goes now, the
// curve through its three places. Where A shows it, and it went about alike; what the camera does not follow only while the
// camera's own way is as smooth. (`to`: as `carried`.)
// Whose motion says how it went before, PASS 0 finds once (`by`): 0 the texel it leads to in A, 1 to 8 one beside that, 9 to 40 what is
// beside it in B, NO_CURVE nobody. Level 1 holds it for PASS 2 and 3 by 2 x 2 texels, the low bits of level 0's k for PASS 6.
#define NO_CURVE 63u
int2 step_of(uint e) { return int2(e & 1u, (e & 1u) ^ 1u) * ((e & 2u) != 0u ? 1 : -1) * (1 + int(e >> 2)); }
float2 ring_of(uint i)
{
    const float2 way = (i & 4u) == 0u ? float2(step_of(i & 3u)) : float2((i & 1u) != 0u ? 1.0 : -1.0, (i & 2u) != 0u ? 1.0 : -1.0);
    return way * float(8u << (i >> 3)) * float(rsz.y) / 720.0;
}
void bent(float2 u, float2 m, uint by, inout float4 to)
{
    if (by == NO_CURVE)
        return;
    // (The curve is one on the screen, which the camera turned on leaves behind: only for what keeps its place there.)
    if ((flags & F_LATE) != 0u && !(keys[turns_too()] != 0u && follows_whole(u, m)))
        return;
    int2 on = texA(u + m);
    float2 from = m;
    if (by > 8u)
    {
        const float2 ub = u + ring_of(by - 9u);
        from = mB(texB(ub));
        on = texA(ub + from);
    }
    else if (by > 0u)
        on += step_of(by - 1u);
    const float2 more = mA(on) - from;
    const float share = saturate(2.0 - length(more) / (0.5 * max(length(m), length(m + more)) + 4.0));
    to.xy = lerp(to.xy, u + (1.0 - t) * m + 0.5 * t * (t - 1.0) * more, share);
}

#if PASS == 12 // ---------------- where is the scope's cross ----------------
// A thin black line down and one across, near the middle, each in both frames; it sways with the scope, not with the scene.
#define WIDE 64
groupshared uint hits_[4][2 * WIDE];
float lit(Texture2D<float4> s, float2 q) { const float3 c = s.Load(int3(clamp(int2(q), int2(0, 0), int2(osz) - 1), 0)).rgb; return max(c.r, max(c.g, c.b)); }
[numthreads(2 * WIDE, 4, 1)] void main(uint3 id : SV_DispatchThreadID)
{
    const float px = float(osz.y) / 1080.0;
    const float at = float(int(id.x) - WIDE), beside = max(round(7.0 * px), 3.0);
    const bool across = id.y >= 2u;
    uint n = 0u;
    for (int i = -20; i < 20; ++i)
    {
        // (Not where the line has its gap, about the middle.)
        const float along_ = (i < 0 ? -0.12 : 0.12) * float(osz.y) + float(i) * 0.011 * float(osz.y);
        const float2 q = 0.5 * float2(osz) + (across ? float2(along_, at) : float2(at, along_));
        const float2 d = across ? float2(0.0, beside) : float2(beside, 0.0);
        float c, l, r;
        if ((id.y & 1u) == 0u) { c = lit(frameA, q); l = lit(frameA, q - d); r = lit(frameA, q + d); }
        else { c = lit(frameB, q); l = lit(frameB, q - d); r = lit(frameB, q + d); }
        n += c < 0.1 && min(l, r) > c + 0.08 ? 1u : 0u;
    }
    hits_[id.y][id.x] = n;
    GroupMemoryBarrierWithGroupSync();
    if (id.x != 0u)
        return;
    uint most_ = 0u;
    for (uint k = 0u; k < 2u * WIDE; ++k)
        most_ = max(most_, hits_[id.y][k]);
    // Its middle: of all its columns (rows).
    float sum = 0.0, weight = 0.0;
    for (uint j = 0u; j < 2u * WIDE; ++j)
        if (hits_[id.y][j] * 2u > most_)
        {
            sum += float(j);
            weight += 1.0;
        }
    const bool there = most_ >= 12u && weight <= 6.0 * max(px, 1.0);
    keys[cross_at(id.y & 1u) + (id.y >> 1)] = asuint(there ? 0.5 * float(across ? osz.y : osz.x) - float(WIDE) + sum / weight + 0.5 : -1.0);
}
#elif PASS == 13 // ---------------- a frame (level: A, B) without the scope's cross ----------------
static const float2 midA = float2(asfloat(keys[cross_at(0u)]), asfloat(keys[cross_at(0u) + 1u]));
static const float2 midB = float2(asfloat(keys[cross_at(1u)]), asfloat(keys[cross_at(1u) + 1u]));
static const int2 to_other = int2(round(level == 0u ? midB - midA : midA - midB));
float4 mine(int2 q) { q = clamp(q, int2(0, 0), int2(osz) - 1); return level == 0u ? frameA.Load(int3(q, 0)) : frameB.Load(int3(q, 0)); }
float lit(int2 q) { const float3 c = mine(q).rgb; return max(c.r, max(c.g, c.b)); }
float lit_other(int2 q)
{
    q = clamp(q + to_other, int2(0, 0), int2(osz) - 1);
    const float3 c = (level == 0u ? frameB.Load(int3(q, 0)) : frameA.Load(int3(q, 0))).rgb;
    return max(c.r, max(c.g, c.b));
}
// Black in both frames at the same place of the cross, and thin: brighter to both sides.
bool black(int2 q)
{
    bool is = false;
    [branch] if (lit(q) <= 0.11)
    {
        // (Over dark ground too: the cross itself is as good as black.)
        const float beyond_ = max(1.3 * lit(q) + 0.007, 0.05);
        const int r = max(int(round(12.0 * float(osz.y) / 1080.0)), 4);
        const int2 ways[4] = { int2(1, 0), int2(0, 1), int2(1, 1), int2(1, -1) };
        bool4 thin;
        [unroll] for (int w = 0; w < 4; ++w)
            thin[w] = min(lit(q + ways[w] * r), lit(q - ways[w] * r)) > beyond_;
        [branch] if (any(thin))
        {
            [unroll] for (int o = 0; o < 4; ++o)
                is = is || thin[o] && min(lit_other(q + ways[o] * r), lit_other(q - ways[o] * r)) > beyond_;
            // (It sways by parts of a pixel.)
            is = is && min(lit_other(q), min(min(lit_other(q + int2(1, 0)), lit_other(q - int2(1, 0))), min(lit_other(q + int2(0, 1)), lit_other(q - int2(0, 1))))) <= 0.11;
        }
    }
    return is;
}
// On the cross or its soft edge.
bool beside(int2 q)
{
    bool is = black(q) || black(q + int2(2, 0)) || black(q - int2(2, 0)) || black(q + int2(0, 2)) || black(q - int2(0, 2));
    return is;
}
[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID)
{
    if (any(id.xy >= osz))
        return;
    const int2 p = int2(id.xy);
    const bool found = min(min(midA.x, midA.y), min(midB.x, midB.y)) > 0.0;
    if (level == 1u && all(p == 0))
    {
        // (2: only now.)
        const uint before = nearp < 0.0 ? 0u : keys[crossed()];
        keys[crossed()] = found ? before == 0u ? 2u : 1u : 0u;
    }
    float4 c = mine(p);
    c.a = 1.0;
    // Where a cross has its lines and marks: a strip down, wide below the middle, and one across.
    const float2 from_mid = (float2(p) + 0.5 - (level == 0u ? midA : midB)) / float(osz.y);
    [branch] if (found && min(abs(from_mid.x) - (from_mid.y > 0.09 ? 0.22 : 0.04), abs(from_mid.y) - 0.03) < 0.0 && length(float2(p) + 0.5 - 0.5 * float2(osz)) < 0.68 * float(osz.y))
    {
        // It and its soft edge, two pixels wide at most.
        bool at = false;
        // (Its lines are two pixels wide at least: every other one tells.)
        [loop] for (int k = 0; k < 9 && !at; ++k)
            at = black(p + 2 * int2(k % 3 - 1, k / 3 - 1));
        [branch] if (at)
        {
            const int2 ways[4] = { int2(1, 0), int2(0, 1), int2(1, 1), int2(1, -1) };
            bool filled = false;
            [loop] for (int r = 4; r < 16 && !filled; r += r < 8 ? 2 : 4)
                [loop] for (int w = 0; w < 4 && !filled; ++w)
                {
                    const int2 a = p + ways[w] * r, b = p - ways[w] * r;
                    const bool clear = !beside(a) && !beside(b);
                    if (clear)
                    {
                        filled = true;
                        const float3 behind = 0.5 * (mine(a).rgb + mine(b).rgb);
                        const float through = saturate(lit(p) / max(max(behind.r, max(behind.g, behind.b)), 1e-3));
                        if (through < 0.96)
                            c = float4(behind, through);
                    }
                }
        }
    }
    outImg[p] = c;
}
#elif PASS == 11 // ---------------- is it seen through a scope, and how much larger ----------------
// By which of these many times larger does B's middle come out of A along the motion vectors?
#define SIZES 32
groupshared float wrong_[SIZES];
groupshared float moved_[SIZES];
groupshared float seen_[SIZES];
[numthreads(SIZES, 1, 1)] void main(uint3 id : SV_DispatchThreadID)
{
    const float by = id.x == 0u ? 1.0 : 1.1 + 0.05 * float(id.x);
    const float2 sc = float2(osz) / float2(rsz), c = 0.5 * float2(rsz);
    float wrong = 0.0, n = 0.0, moved = 0.0;
    for (uint i = 0u; i < 384u; ++i)
    {
        const float2 u = c + ((float2(i % 24u, i / 24u) + 0.5) / float2(24.0, 16.0) - 0.5) * 0.6 * float(rsz.y);
        const float3 b = frameB.SampleLevel(linearClamp, u / float2(rsz), 0.0).rgb;
        const float2 own_at = under((u - c) / float(rsz.y), by);
        const int2 q = motion_coord(int2(c + own_at * float(rsz.y)), rsz, vsz);
        const float2 own = mvB.Load(int3(q, 0)).xy * vscale * ((flags & F_MVFLIP) != 0u ? -1.0 : 1.0), was = c + above(own_at + own / float(rsz.y), by) * float(rsz.y);
        if (max(b.r, max(b.g, b.b)) < 0.1 || any(was < 0.0) || any(was >= float2(rsz)))
            continue;
        const float3 off = abs(frameA.SampleLevel(linearClamp, was / float2(rsz), 0.0).rgb - b);
        wrong += min((off.r + off.g + off.b) / 3.0, 0.25);
        moved += length(own);
        n += 1.0;
    }
    wrong_[id.x] = n < 60.0 ? 1.0 : wrong / n;
    seen_[id.x] = n;
    moved_[id.x] = n < 60.0 ? 0.0 : moved / n;
    GroupMemoryBarrierWithGroupSync();
    if (id.x != 0u)
        return;
    uint best = 1u;
    for (uint k = 2u; k < SIZES; ++k)
        best = wrong_[k] < wrong_[best] ? k : best;
    // (`level`: the view was not narrow before.)
    float now = level != 0u ? 1.0 : asfloat(keys[lens_at()]);
    now = now >= 1.0 && now < 4.0 ? now : 1.0;
    // (With the scope's cross just come into view: as large as the title's scopes show it, until motion tells.)
    if ((flags & F_CROSS) != 0u && keys[crossed()] == 2u && now == 1.0)
        now = 1.49;
    // It tells only while something moves; else it stays as it was.
    // (Found anew only from most of the places seen without it: in a hard turn a size that loses many of them past
    // the frame's edge looks better than it is.)
    if (moved_[0] > 3.0 && wrong_[best] < 0.7 * wrong_[0] && (now > 1.0 || seen_[best] >= 0.75 * seen_[0]))
    {
        // (Near it: as its scopes have it, measured by the outlines, which tell more than motion.)
        const float told = 1.1 + 0.05 * float(best), found = abs(told - 1.49) < 0.12 ? 1.49 : told;
        now = now > 1.0 && abs(found - now) < 0.15 ? lerp(now, found, 0.2) : found;
    }
    // (In a flick nothing fits, and a scope found stays.)
    else if (moved_[0] > 3.0 && moved_[0] < 0.06 * float(rsz.x) && wrong_[0] < 0.9 * wrong_[best])
        now = 1.0;
    keys[lens_at()] = asuint(now);
}
#elif PASS == 1 // ---------------- prep: dilate B's motion by nearest depth ----------------
// Does A show another thing there, nearer or farther by a hand's breadth at arm's length?
bool other_(float far_) { return far_ > 0.6 && far_ < 0.93 || far_ > 1.07 && far_ < 1.6; }
uint2 pack(float3 v, bool on) { return uint2(f32tof16(v.x) | f32tof16(v.y) << 16, f32tof16(v.z) | (on ? 65536u : 0u)); }
float3 step_of_(uint2 v) { return f16tof32(uint3(v.x & 65535u, v.x >> 16, v.y & 65535u)); }
// A change of view about the eye maps one image plane to another. In this basis the fourth point is the sum of the first three.
float3x3 basis_(float3 a, float3 b, float3 c, float3 d)
{
    return float3x3(a * dot(d, cross(b, c)), b * dot(d, cross(c, a)), c * dot(d, cross(a, b)));
}
float3x3 adj_(float3x3 m) { return transpose(float3x3(cross(m[1], m[2]), cross(m[2], m[0]), cross(m[0], m[1]))); }
// In a turn the vectors may be right but for a turn of the view they point to. Test that on other points across the picture.
bool realign()
{
    float3 a[4], b[4];
    [unroll] for (int j = 0; j < 4; ++j)
    {
        const int2 q = int2((0.125 + 0.75 * float2(j & 1, j >> 1)) * float2(rsz));
        const float2 u = float2(q) + 0.5 - jit;
        a[j] = float3((u + mB(q)) / float2(rsz), 1.0);
        b[j] = float3(by_camera(cam, u, rzB(q), rsz, rsz).xy / float2(rsz), 1.0);
    }
    const float3x3 h = mul(adj_(basis_(a[0], a[1], a[2], a[3])), basis_(b[0], b[1], b[2], b[3]));
    // No horizon through either picture, nor close by.
    if (!(abs(h[2].z) > 1e-8 && abs(h[0].z) + abs(h[1].z) < 0.5 * abs(h[2].z)))
        return false;
    uint fits = 0u;
    [loop] for (int k = 0; k < 25; ++k)
    {
        const int2 q = int2((float2(k % 5, k / 5) + 0.5) * float2(rsz) / 5.0);
        const float2 u = float2(q) + 0.5 - jit;
        const float3 at = mul(float3((u + mB(q)) / float2(rsz), 1.0), h);
        fits += length(at.xy / at.z * float2(rsz) - by_camera(cam, u, rzB(q), rsz, rsz).xy) < 0.5 ? 1u : 0u;
    }
    if (fits < 18u)
        return false;
    // Until CLEAR these words are free.
    [unroll] for (uint i = 0u; i < 3u; ++i)
    {
        const uint base = rsz.x * rsz.y + 1u + 4u * i;
        [unroll] for (uint l = 0u; l < 4u; ++l)
            keys[base + l] = asuint(cam[i][l]);
        [unroll] for (uint j = 0u; j < 3u; ++j)
            keys[base + 12u + j] = asuint(h[i][j]);
    }
    return true;
}
[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID)
{
    const int2 o = int2(id.xy);
    if (all(id.xy == 0u))
    {
        [unroll] for (uint c = 0u; c < 12u; ++c)
            keys[whole_way(c)] = asuint(cam[c / 4u][c % 4u]);
        // Do the camera's matrices say what the title's own motion vectors say, over most of the picture?
        uint seen = 0u, same = 0u, fit = 0u;
        uint4 waves = uint4(0u, 0u, 0u, 0u); // of so many places close by that go past so many go a little way by themselves, too: left, right
        uint3 lit = uint3(0u, 0u, 0u); // of so many places so many are far brighter, and far darker, than in A
        for (uint i = 0u; i < 144u && (flags & F_CAMERA) != 0u; ++i)
        {
            const int2 q = int2((float2(i % 16u, i / 16u) + 0.5) / float2(16.0, 9.0) * float2(rsz));
            const float2 u = float2(q) + 0.5 - jit, own = mB(q);
            const float3 at = by_camera(cam, u, rzB(q), rsz, rsz);
            const float2 to = at.xy, said = to - u;
            // (Not what was outside the frame, in a hard turn most of it: titles write anything there.)
            if (any(to < 0.0) || any(to >= float2(rsz)))
                continue;
            const float z = meters(rzB(q)) * at.z;
            fit += abs(meters(rzA(texA(to))) - z) < 0.06 * z + 0.03 ? 1u : 0u;
            ++seen;
            same += length(said - own) < 1.0 + 0.03 * length(own) ? 1u : 0u;
            const float goes = length(said), off = length(said - own);
            if (goes > float(rsz.x) / 160.0 && length(own) > 0.5 * goes && z < 20.0)
            {
                const uint wave = off > 0.3 + 0.005 * goes && off < 0.12 * goes + 2.0 ? 1u : 0u;
                waves += i % 16u < 8u ? uint4(1u, wave, 0u, 0u) : uint4(0u, 0u, 1u, wave);
            }
#if !HDR
            [branch] if (i % 3u == 0u && !barred(barA(), int(to.y / float(rsz.y) * float(osz.y))) && !barred(barB(), int(u.y / float(rsz.y) * float(osz.y))))
            {
                const float a = dot(frameA.SampleLevel(linearClamp, to / float2(rsz), 0.0).rgb, 1.0), b = dot(frameB.SampleLevel(linearClamp, u / float2(rsz), 0.0).rgb, 1.0);
                lit += uint3(1u, b > 1.6 * a && b > a + 0.3 ? 1u : 0u, a > 1.6 * b && a > b + 0.3 ? 1u : 0u);
            }
#endif
        }
        // All of the picture at once: a flash, a cut to black. What only the dark one shows stood as a black frame about the
        // picture then, and as black outlines: B as it is.
        const bool flash = lit.x >= 16u && max(lit.y, lit.z) * 10u > lit.x * 7u;
        // In a flick the vectors may be for another view, tearing the whole picture. Trust the camera where
        // depth agrees with it, but only in a turn about something close. Driving on, the car would split in two.
        const float2 middle = float2(rsz) * 0.5;
        const float turn = length(by_camera(cam, middle, 0.0, rsz, rsz).xy - middle);
        const float travel = abs(cam[2].z) * min(nearp, farp);
        // (What the camera goes round is itself on its way, a player who walks: in one frame that looks like another distance.)
        const float known = camAt[0].x;
        const bool pivot = known > 0.0 ? known < 4.0 : length(float2(cam[0].z, cam[1].z)) * min(nearp, farp) < 4.0 * length(float2(cam[0].w, cam[1].w));
        const bool lost = (flags & F_NOFLICK) == 0u && same * 6u < seen && fit * 5u >= seen && turn > 0.1 * float(rsz.x) && pivot && travel < 3.0;
        bool aligned = false;
        [branch] if ((flags & F_NOFLICK) == 0u && !lost && same * 6u < seen && fit * 2u > seen && turn > 0.1 * float(rsz.x) && travel < 3.0 && all(rsz <= osz) && all(rsz == rszA))
            aligned = realign();
        // (2: the two frames show next to nothing in common.)
        keys[rsz.x * rsz.y] = (flags & F_CAMERA) != 0u && (seen < 6u || flash) ? 2u : same * 2u > seen ? 1u : lost ? 3u : aligned ? 5u : 0u;
#ifndef LENS
        keys[crossed()] = waves.x + waves.z >= 6u && waves.y * 16u > waves.x && waves.w * 16u > waves.z && (waves.y + waves.w) * 8u > waves.x + waves.z ? 3u : 0u;
#endif
        // Did the player turn with the camera, or go on facing the same way while it went around them? By which of the two
        // the ways of all the parts of them are more alike.
        uint with_it = 0u;
        // (F_LATE: in a slow turn too, as they would lag behind what is turned on.)
        [branch] if ((flags & F_CAMERA) != 0u && turn > ((flags & F_LATE) != 0u ? 0.008 : 0.04) * float(rsz.x))
        {
            float n = 0.0;
            float3 w = float3(0.0, 0.0, 0.0), e = w, w2 = w, e2 = w;
            [loop] for (uint i = 0u; i < 160u; ++i)
            {
                const int2 q = int2((float2(0.25, 0.1) + float2(0.5, 0.85) * (float2(i % 16u, i / 16u) + 0.5) / float2(16.0, 10.0)) * float2(rsz));
                const float d = rzB(q), z = meters(d);
                if (d <= 0.0 || z > 10.0)
                    continue;
                const float2 u = float2(q) + 0.5 - jit, own = mB(q), a = u + own;
                const float zA = meters(rzA(texA(a)));
                const float3 to = by_camera(cam, u, d, rsz, rsz);
                if (any(a < 0.0) || any(a >= float2(rszA)) || abs(zA - z) > 0.15 * z || !follows(cam, u, own) || length(to.xy - u - own) < 2.0)
                    continue;
                const float3 was = whole(a, zA, rszA), world = was - whole(to.xy, to.z * z, rsz), eye = was - whole(u, z, rsz);
                n += 1.0;
                w += world;
                w2 += world * world;
                e += eye;
                e2 += eye * eye;
            }
            with_it = n > 7.0 && dot(e2 - e * e / n, 1.0) < dot(w2 - w * w / n, 1.0) ? 1u : 0u;
        }
        // With no vectors, the distance the camera goes round.
        const float around = known > 0.0 ? known : length(float2(cam[0].z, cam[1].z)) * min(nearp, farp) / max(length(float2(cam[0].w, cam[1].w)), 1e-5);
        keys[turns_too()] = lost && all(rsz == rszA) ? asuint(around) : with_it;
    }
    if (o.x >= int(rsz.x) || o.y >= int(rsz.y))
        return;
    // What stands still in the world, by the camera, is marked (a negative k). Its motion is its own, no mix, and its exact
    // place at any time is known.
    [branch] if ((flags & F_CAMERA) != 0u && (flags & F_NOEXACT) == 0u)
    {
        const float2 u = float2(o) + 0.5 - jit, own = mB(o);
        const float d = max(rzB(o), 0.0);
        const float3 was = by_camera(cam, u, d, rsz, rsz);
        // (So far outside A, or behind it, the title's vector says nothing: most likely it stands still.)
        const float2 past = max(max(-was.xy, was.xy - float2(rsz)), 0.0) / float2(rsz);
        // (The sky is beyond the far plane, where the camera's own way still shows a little.)
        if (length(was.xy - u - own) < (0.6 + 0.005 * length(own)) * (d > 0.0 ? 1.0 : 4.0) || max(past.x, past.y) > 0.5)
        {
            dil[o] = float4(own, d, -clamp(was.z, 0.25, 4.0));
            return;
        }
    }
    float bd = -1.0;
    float2 bm = float2(0.0, 0.0);
    int2 bq = o;
    float near9[9]; // (row by row)
    [unroll] for (int i9 = 0; i9 < 9; ++i9)
    {
        const int2 q = o + int2(i9 % 3, i9 / 3) - 1;
        near9[i9] = rzB(q);
        if (near9[i9] > bd)
        {
            bd = near9[i9];
            bq = q;
        }
    }
    bm = mB(bq);
    // Beside an outline: how what is farther moves.
    float2 behind = bm;
    bool rim_ = false;
    // An object's edge texels carry a mix of its motion and the background's; they scattered half-way into the gap
    // beside it as a streak in the object's color. Where something clearly farther is within 2 texels, take, of the
    // texels about as near as the nearest, the one whose motion differs most from that farther thing's.
    if (bd > 0.0 && (flags & F_NOEDGE) == 0u)
    {
        const int2 DIRS[8] = { int2(1, 0), int2(1, 1), int2(0, 1), int2(-1, 1), int2(-1, 0), int2(-1, -1), int2(0, -1), int2(1, -1) };
        const int AT9[9] = { 4, 5, 8, 7, 6, 3, 0, 1, 2 };
        float ds[17];
        float fd = 1e30;
        int2 fq = o;
        [unroll] for (int i = 0; i < 17; ++i)
        {
            const int2 q = o + (i == 0 ? int2(0, 0) : DIRS[(i - 1) & 7] * (1 + ((i - 1) >> 3)));
            ds[i] = i < 9 ? near9[AT9[i % 9]] : rzB(q);
            if (i > 0 && max(ds[i], 0.0) < fd)
            {
                fd = max(ds[i], 0.0);
                fq = q;
            }
        }
        const float zn = meters(bd), zf = meters(fd);
        [branch] if (zf > zn * 1.05)
        {
            const float2 fm = mB(fq);
            behind = fm;
            rim_ = true;
            float best = -1.0;
            for (int j = 0; j < 17; ++j)
                [branch] if (ds[j] > bd * 0.9)
                {
                    const float2 mj = mB(o + (j == 0 ? int2(0, 0) : DIRS[(j - 1) & 7] * (1 + ((j - 1) >> 3))));
                    const float e = length(mj - fm);
                    if (e > best)
                    {
                        best = e;
                        bm = mj;
                    }
                }
        }
    }
    // Hair over a shoulder, an arm before the chest: all of it moves by itself, each its own way.
    if (near9[4] > 0.0 && meters(near9[4]) < meters(bd) * (1.0 + 0.1))
    {
        bd = near9[4];
        bq = o;
        bm = mB(o);
    }
    [branch] if (rim_)
    {
        // (Not that mix, a quarter of the way to what is behind: in a turn the outline of an arm and the hairs on it stood beside
        // it as a second, thin one. What is further in says how it goes; a limb's own swing changes by less across its edge.)
        const float2 u_ = float2(o) + 0.5 - jit;
        [branch] if (length(bm - behind) > 4.0 && length(by_camera(cam, u_, bd, rsz, rsz).xy - u_ - bm) > 2.0)
        {
            const int2 DIRS[8] = { int2(1, 0), int2(1, 1), int2(0, 1), int2(-1, 1), int2(-1, 0), int2(-1, -1), int2(0, -1), int2(1, -1) };
            const float2 own = bm;
            float2 inside_ = own;
            float most = length(own - behind);
            for (int l = 0; l < 16; ++l)
            {
                const int2 q = o + DIRS[l & 7] * (l < 8 ? 2 : 5);
                const float d = rzB(q);
                [branch] if (d > bd * 0.9 && d < bd * 1.1)
                {
                    const float2 ml = mB(q);
                    const float e = length(ml - behind);
                    if (e > most)
                    {
                        most = e;
                        inside_ = ml;
                    }
                }
            }
            const float2 way_ = behind - inside_;
            const float part_ = dot(own - inside_, way_) / max(dot(way_, way_), 1.0);
            if (part_ > 0.2 && part_ < 0.85 && length(own - inside_ - part_ * way_) < 0.1 * length(way_))
                bm = inside_;
        }
    }
    // How much farther it was in A, where the camera's word for this texel is about the title's.
    float k = 1.0;
    if ((flags & F_CAMERA) != 0u && (flags & F_NOPATH) == 0u)
    {
        const float2 u = float2(bq) + 0.5 - jit;
        const float3 was = by_camera(cam, u, max(bd, 0.0), rsz, rsz);
        // (Water behind a boat goes about as the camera says, and where it leads A shows the boat: the depth there is not its own.)
        const bool as_said = length(was.xy - u - bm) < 2.0 + 0.1 * length(bm);
        if (as_said)
            k = clamp(was.z, 0.25, 4.0);
        bool covered = false;
        [branch] if (as_said && bd > 0.0 && length(bm) > float(rsz.x) / 160.0)
            covered = meters(rzA(texA(u + bm))) < 0.95 * was.z * meters(bd) && length(mB(texB(u + bm))) < 0.25 * length(bm);
        // What moves by itself was as deep as A is where its motion leads, if A shows it there and not another side of it.
        // The way most of the texels around agree on, of those that lead this one where its own motion does.
        [branch] if (bd > 0.0 && !covered)
        {
            const int2 RING[8] = { int2(1, 0), int2(-1, 0), int2(0, 1), int2(0, -1), int2(1, 1), int2(-1, -1), int2(1, -1), int2(-1, 1) };
            uint2 ways[12]; // (as halves: twice as large it took the room of every other texel's work)
            float own_ = 1.0, beside_ = 1e30; // how much farther A is where it leads, and of what is beside it where that is least
            float2 turn_ = 0.0;               // how much more it went before
            const float3 line_ = float3(cam[0].z, -cam[1].z, cam[2].z);
            const float unit = float(rsz.y) / 720.0;
            int n_ = 0; // (those that vote, first ones first)
            int agree_ = 0;        // how many go as this one does: where nearly all beside it do, no more are asked
            bool own_told = false;
            [loop] for (int i = 0; i < 17; ++i)
            {
                if (i == 5 && agree_ >= 3 || i == 9 && agree_ >= 4 || n_ == 12)
                    break;
                const int2 q = i == 0 ? bq : bq + int2(float2(RING[(i - 1) & 7]) * (i > 8 ? 80.0 : 40.0) * unit);
                const float dq = max(rzB(q), 0.0), zq = meters(dq);
                [branch] if (any(q < 0) || any(q >= int2(rsz)) || abs(zq - meters(bd)) >= 0.3 * zq)
                    continue;
                const float2 uq = float2(q) + 0.5 - jit, mq = i == 0 ? bm : mB(q), a = uq + mq;
                [branch] if (any(a < 0.0) || any(a >= float2(rszA)))
                    continue;
                float zA = meters(rzA(texA(a)));
                // (An outline's texel leads a texel past the outline in A, to what is behind: an arm's stood off it as a dotted line,
                // as if it had come from there.)
                [branch] if (i == 0 && zA > 1.012 * zq)
                {
                    float beside = zA;
                    [loop] for (int e = 0; e < 8; ++e)
                    {
                        const float z = meters(rzA(texA(a) + int2(e & 1, (e & 1) ^ 1) * ((e & 2) != 0 ? 1 : -1) * (1 + (e >> 2))));
                        beside = abs(z - zq) < abs(beside - zq) ? z : beside;
                    }
                    zA = abs(beside - zq) < 0.15 * zq ? beside : zA;
                }
                const float3 to = by_camera(cam, uq, dq, rsz, rszA);
                const float3 step_ = whole(a, zA, rszA) - whole(to.xy, to.z * zq, rszA);
                // (A car close by that one passes was up to some times as far. It goes along the camera's own line.)
                const bool on = length(step_ - line_ * (dot(step_, line_) / max(dot(line_, line_), 1e-12))) < 0.2 * length(step_) + 0.01 * zA;
                if (abs(zA - zq) < 0.4 * zq || on && to.z > 1.25 && zA > zq && zA < min(to.z + 0.2, 4.0) * zq)
                {
                    ways[min(n_++, 11)] = pack(step_, on);
                    agree_ += own_told && length(step_ - step_of_(ways[0])) < 0.006 * meters(bd) ? 1 : 0;
                    own_told = own_told || i == 0;
                }
                [branch] if (i == 0)
                {
                    own_ = zA / zq;
                    [branch] if (other_(own_))
                        turn_ = mA(texA(a)) - mq;
                }
                else [branch] if (other_(own_) && abs(zA / zq - 1.0) < min(abs(beside_ - 1.0), 0.05) && abs(zq - meters(bd)) < 0.05 * zq && length(mq - bm) < 8.0 + 0.2 * length(bm))
                    [branch] if (length(mA(texA(a)) - mq - turn_) > 8.0)
                        beside_ = zA / zq;
            }
            const float3 here = whole(was.xy, was.z * meters(bd), rszA);
            int most_ = 0;
            float2 way = bm;
            [branch] if (agree_ >= 3)
                k = clamp((here.z + step_of_(ways[0]).z) / meters(bd), 0.25, 4.0);
            else
                [loop] for (int j = 0; j < min(n_, 12); ++j)
                {
                    const float3 then = here + step_of_(ways[j]);
                    const float off = then.z <= 0.0 ? 1e30 : length(place(then, rszA) - u - bm);
                    // (A wheel of a car one passes turns as well: where nothing goes its way it goes with the car, not with the road.)
                    const bool same = off <= 1.5 + 0.01 * length(bm), passed = (ways[j].y >> 16) != 0u && then.z > 1.25 * meters(bd), goes = length(step_of_(ways[j])) > 0.03 * then.z;
                    if (!same && (most_ >= 40 || !(passed && off < 0.2 * length(bm))))
                        continue;
                    int votes = 0;
                    [loop] for (int l = 0; l < min(n_, 12); ++l)
                        votes += length(step_of_(ways[l]) - step_of_(ways[j])) < (passed ? 0.01 * then.z : 0.006 * meters(bd)) ? 1 : 0;
                    if (passed && votes < (goes ? 2 : 3))
                        continue;
                    votes += same ? 40 : goes ? 20 : 0;
                    if (votes > most_)
                    {
                        most_ = votes;
                        k = clamp(then.z / meters(bd), 0.25, 4.0);
                        way = same || !goes ? bm : place(then, rszA) - u;
                    }
                }
            bm = way;
            // An arm was before the chest there, a hand's breadth nearer: not how deep the chest was. (It went off to one side
            // by some pixels, a slit between it and the chest that both show.) What is beside it says that. (What went on before as it
            // goes now is itself, a hand that swings to the camera.)
            if (other_(own_) && abs(k - own_) < 0.02 && abs(beside_ - 1.0) < 0.05)
                k = beside_;
        }
    }
    dil[o] = float4(bm, max(bd, 0.0), k);
}
#elif PASS == 0 // ---------------- clear: keys and level 0 ----------------
// A body near the pivot. Exclude horizontal surfaces which go on level to either side.
bool body(bool a, int2 q, float z)
{
    const float d = a ? rzA(q) : rzB(q);
    if (z < 0.5 || abs(meters(d) - z) > min(0.50, z * 0.30))
        return false;
    const int2 dx = int2(16, 0);
    [unroll] for (int side = -1; side <= 1; side += 2)
    {
        const int2 r = q + side * dx, s = r + side * dx;
        if (max(abs((a ? rzA(r) : rzB(r)) - d), abs((a ? rzA(s) : rzB(s)) - d)) < d * 1e-6)
            return false;
    }
    // Low in the picture only below something as near in its middle, or beside that, as a swinging arm is: a fence
    // does not reach up there.
    const int2 h = int2(float(rsz.x) * 0.16 / z, 0);
    const int2 u = int2(q.x, rsz.y * 3u / 5u);
    return q.y <= u.y || abs(meters(a ? rzA(u) : rzB(u)) - z) < 0.5
        || abs(meters(a ? rzA(u + h) : rzB(u + h)) - z) < 0.5 || abs(meters(a ? rzA(u - h) : rzB(u - h)) - z) < 0.5;
}
// By whom the curve is known (`bent`): where A shows it, and it went about alike; what the camera does not follow only while
// the camera's own way is as smooth.
uint curve_by(int2 o, float4 v)
{
    const float2 u = float2(o) + 0.5 - jit, m = v.xy, a = u + m;
    [branch] if (any(a < 0.0) || any(a >= float2(rszA)) || (flags & F_CURVE) == 0u && !follows(camAt, u, (1.0 - t) * m) && !(length((1.0 - t) * m) < 0.5 * length(by_camera(camAt, u, v.z, rsz, rsz).xy - u)))
        return NO_CURVE;
    // (as deep as it was there)
    const float z = meters(farther(v.z, k_then(camAt, u, v)));
    float off = abs(meters(rzA(texA(a))) - z), first = meters(rzA(texA(a)));
    uint by = 0u;
    // (B's outlines are a texel wider than what is in them: where such a texel was, A shows what is behind. The texel beside that
    // is as deep as this one was says how it went. A dotted line stood off an arm before a shirt.)
    [branch] if (off > 0.01 * z)
        [loop] for (uint e = 0u; e < 8u; ++e)
        {
            const float off_ = abs(meters(rzA(texA(a) + step_of(e))) - z);
            if (off_ < off - 0.005 * z)
            {
                off = off_;
                by = e + 1u;
            }
        }
    [branch] if (off <= 0.05 * z)
        return by;
    // (An arm was before it there: the chest beside it says. Of one half on the curve and one straight on a slit was left.)
    [branch] if (first > 1.6 * z || first < 0.6 * z || meters(v.z) > 4.0)
        return NO_CURVE;
    [loop] for (uint n = 0u; n < 32u; ++n)
    {
        const float2 ub = u + ring_of(n);
        const int2 qb = texB(ub);
        const float db = rzB(qb);
        if (any(ub < 0.0) || any(ub >= float2(rsz)) || abs(db - v.z) > 0.07 * v.z)
            continue;
        const float2 mb = mB(qb), ab = ub + mb;
        if (all(ab >= 0.0) && all(ab < float2(rszA)) && abs(rzA(texA(ab)) - db) <= 0.05 * db && length(mb - m) <= 0.5 * length(m) + 8.0)
            return n + 9u;
    }
    return NO_CURVE;
}
groupshared uint by_[64];
void wipe(int2 o)
{
    // (Pass 6 has no room for these.)
    if (all(o == 0))
        [unroll] for (uint i = 0u; i < 12u; ++i)
        {
            keys[rsz.x * rsz.y + 1u + i] = asuint(camAt[i / 4u][i % 4u]);
            keys[rsz.x * rsz.y + 13u + i] = asuint(cam[i / 4u][i % 4u]);
        }
    if (o.x >= int(rsz.x) || o.y >= int(rsz.y))
        return;
    const uint i_ = uint(o.y) * rsz.x + uint(o.x);
    for (uint j = i_; j < 2u * blocks(rszA, 8u) + blocks(rszA, 2u); j += rsz.x * rsz.y)
        keys[after() + j] = 0u;
    // In a flick scatter neither pose as scenery. Its two masks take the place of the unused dilated depth.
    [branch] if (by_depth())
    {
        const float z = asfloat(keys[turns_too()]);
        float4 mask = dil[o];
        mask.z = (body(true, o, z) ? 1.0 : 0.0) + (body(false, o, z) ? 2.0 : 0.0);
        dil[o] = mask;
    }
    keys[i_] = 0u;
    lvl[0][o] = float4(0.0, 0.0, 0.0, 0.0);
}
[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID, uint i : SV_GroupIndex)
{
    const int2 o = int2(id.xy);
    uint by = NO_CURVE;
    const float4 v = dil[o];
    [branch] if (v.w > 0.0 && v.z > 0.0 && (flags & (F_OLDER | F_NOPATH)) == F_OLDER && camera_told() && !by_depth() && all(o < int2(rsz)))
        by = curve_by(o, v);
    by_[i] = by;
    GroupMemoryBarrierWithGroupSync();
    wipe(o);
    if (((id.x | id.y) & 1u) == 0u && all(o < int2(rsz)))
        lvl[1][o >> 1] = float4(by_[i], by_[i + 1u], by_[i + 8u], by_[i + 9u]);
}
#elif PASS == 2 || PASS == 3 // ---------------- scatter: B's texels to their place at time t ----------------
// The nearest texel wins a place, but depth is B's, and the road just behind a car has come nearer since the time being
// generated: depths within 20 % tie (log steps), and of those the slower texel wins - what stands still on screen is what
// was in front. The low half is the texel's own place, so that of several alike it is always the same one that wins: with
// equal keys each of them wrote its motion in pass 3, and which came last was chance, a shimmer on moving outlines.
// Bits 24-31 the depth's step, 16-23 the slowness (with the camera 22-31 and 16-17), 8-15 and 0-7 the low bits of y and x,
// by which pass 6 finds the texel again. 0 is a hole.
uint key_of(int2 o, float4 v)
{
    const uint place = ((uint(o.y) & 255u) << 8) | (uint(o.x) & 255u);
    if (!(v.z > 0.0))
        return (1u << 24) | place; // the sky (depth 0) still counts, whatever its speed
    // (With the camera the depth is that at time t, and exact: finer steps, and less for the slowness.)
    if (camera_told())
        return (uint(clamp(int((log2(v.z) + 20.0) * 47.95) + 64, 64, 1023)) << 22) | ((uint(255 - min(int(length(v.xy)), 255)) >> 6) << 16) | place;
    const uint q = uint(clamp(int(floor((log2(v.z) + 40.0) * 3.8018)) + 2, 2, 255)); // 1 / log2(1.2)
    return (q << 24) | (uint(255 - min(int(length(v.xy)), 255)) << 16) | place;
}
groupshared uint used[2];
void splat(float2 pos, uint key, float4 v)
{
    const int2 f = int2(floor(pos));
    for (int j = 0; j < 4; ++j)
    {
        const int2 q = f + int2(j & 1, j >> 1);
        // (Not the ones it barely touches: they widened every outline by a fringe of what is behind it.)
        if (any(abs(pos - float2(q)) > 0.75))
            continue;
        if (q.x < 0 || q.y < 0 || q.x >= int(rsz.x) || q.y >= int(rsz.y))
            continue;
        const uint i = uint(q.y) * rsz.x + uint(q.x);
#if PASS == 2
        uint was;
        InterlockedMax(keys[i], key, was);
#else
        if (keys[i] == key)
            lvl[0][q] = v;
#endif
    }
}
// What has come much nearer since A covers more than a texel: all within `half_` of its place.
void cover(float2 pos, float2 half_, uint key, float4 v)
{
    const int2 from = max(int2(ceil(pos - half_)), int2(0, 0)), to = min(int2(floor(pos + half_)), int2(rsz) - 1);
    [loop] for (int y = from.y; y <= to.y; ++y)
        [loop] for (int x = from.x; x <= to.x; ++x)
        {
            const uint i = uint(y) * rsz.x + uint(x);
#if PASS == 2
            uint was;
            InterlockedMax(keys[i], key, was);
#else
            if (keys[i] == key)
                lvl[0][int2(x, y)] = v;
#endif
        }
}
bool is_in_both(int2 o)
{
    const uint2 in_ = uint2(o) & 7u;
    const uint i = in_.y * 8u + in_.x;
    return (keys[in_both(uint2(o)) + (i >> 5)] >> (i & 31u) & 1u) != 0u;
}
// B's texel `o` was in A: notes where, if A shows it there.
void note(int2 o, float4 is)
{
    const float d = max(rzB(o), 0.0), k = abs(k_then(camAt, float2(o) + 0.5 - jit, is));
    const float2 ownB = camera_mode == 5u ? is.xy : mB(o);
    const float2 was = float2(o) + 0.5 - jit + ownB, at = was + jitA - 0.5;
    [branch] if (any(was < 0.0) || any(was >= float2(rszA)))
        return;
    // (At an outline a texel goes with what is before it, and does not show there what it is itself: A's is still wanted.)
    const float2 with = is.xy - ownB;
    [branch] if (is.w > 0.0 && dot(with, with) > 4.0)
        return;
    const float z = meters(d) * (k > 0.0 ? k : 1.0), zA = meters(rzA(texA(was)));
    [branch] if (abs(zA - z) > 0.04 * z + 0.02)
        return;
    // (A blade that has just left a cabin leads back into it, and took it along: the one goes, the other hardly.)
    // (Its own way in this frame: where the camera of time t has it from A, and from B.)
    const float2 goes = float2(length(mA(texA(was))), length(ownB));
    [branch] if ((flags & F_OLDER) != 0u && max(goes.x, goes.y) > float(rsz.y) / 36.0 && min(goes.x, goes.y) < 0.25 * max(goes.x, goes.y))
    {
        const float2 own = float2(length(own_way(was, rzA(texA(was)))), length(by_camera(cam, was, rzA(texA(was)), rszA, rsz).xy - by_camera(camAt, float2(o) + 0.5 - jit, d, rsz, rsz).xy));
        if (min(own.x, own.y) < 0.25 * max(own.x, own.y))
            return;
    }
    uint was_;
    const uint2 on = uint2(clamp(texA(was), int2(0, 0), int2(rszA) - 1));
    InterlockedMax(keys[partner(on)], (1u << 28) | (uint(o.y) << 14) | uint(o.x), was_);
    const int2 f = int2(floor(at));
    for (int j = 0; j < 4; ++j)
    {
        const int2 q = f + int2(j & 1, j >> 1);
        if (any(q < 0) || any(q >= int2(rszA)))
            continue;
        const uint2 in_ = uint2(q) & 7u;
        const uint i = in_.y * 8u + in_.x;
        InterlockedOr(keys[in_both(uint2(q)) + (i >> 5)], 1u << (i & 31u), was_);
    }
}
// Come nearer a texel covers more, most of a side seen at a slant: as far as its neighbours in A are from it now.
float2 half_of(int2 o, float2 u, float d, float3 at)
{
    const float2 to_x = float2(2.0, 0.0) / float2(rszA), to_y = float2(0.0, -2.0) / float2(rszA);
    const float4 s = float4(u.x * to_x.x - 1.0, 1.0 + u.y * to_y.y, rz_of(d), 1.0);
    const float3 now = float3(at.xy / float2(rsz) * float2(2.0, -2.0) + float2(-1.0, 1.0), 1.0) * at.z;
    const float3 deeper = float3(camAt[0].z, camAt[1].z, camAt[2].z) + (now - float3(dot(s, camAt[0]), dot(s, camAt[1]), dot(s, camAt[2]))) * ((rz_of(1.0) - rz_of(0.0)) / d);
    // (By the side that is of the same surface.)
    const float2 on = float2(rzA(o + int2(1, 0)), rzA(o + int2(0, 1))) - d, off = d - float2(rzA(o - int2(1, 0)), rzA(o - int2(0, 1)));
    float2 by = abs(on) < abs(off) ? on : off;
    by = (abs(by) < 0.05 * d ? by : 0.0) * (rz_of(1.0) - rz_of(0.0));
    const float3 x = now + float3(camAt[0].x, camAt[1].x, camAt[2].x) * to_x.x + deeper * by.x, y = now + float3(camAt[0].y, camAt[1].y, camAt[2].y) * to_y.y + deeper * by.y;
    if (min(x.z, y.z) <= 0.0)
        return float2(0.75, 0.75);
    const float2 span = abs(x.xy / x.z - now.xy / now.z) + abs(y.xy / y.z - now.xy / now.z);
    return clamp(0.25 * span * float2(rsz) + 0.15, 0.75, 4.0);
}
// A's texels. (Whether it went anywhere.)
bool place_a(int2 o, float2 u, float d, out float3 at, out float4 v, out bool wide)
{
    at = 0.0;
    v = 0.0;
    wide = false;
    {
        // What stands still in A and B does not show: it was hidden there or has left the frame. (Not what is gone from
        // where B looks past it.)
        if (!camera_told())
            return false;
        [branch] if (by_depth() && all(rsz == rszA))
            if ((uint(dil[o].z) & 1u) != 0u)
                return false;
        float3 to = by_camera(cam, u, d, rszA, rsz);
        // What moves by itself goes on as it did, where that takes it out of the frame. (Else it is in B. What the camera
        // follows hardly moves on the screen, and stays.)
        float2 way = own_way(u, d);
        bool moves = any(way != 0.0);
        const bool inside = all(to.xy >= 0.0) && all(to.xy < float2(rsz));
        // (After a cut nothing says yet what moves by itself: all that B shows as well may.)
        [branch] if ((moves || (flags & F_OLDER) == 0u) && is_in_both(o))
            return false;
        // (Where hardly anything had moved on the screen before, the player looks like the world: a flick took them along with it, large
        // and in pieces. Asked of what is around it too, for their outline.)
        [branch] if (!moves && length(mA(o)) < 2.0 && length(to.xy - u) > 8.0)
            if (is_in_both(o) || is_in_both(max(o - int2(5, 0), 0)) || is_in_both(min(o + int2(5, 0), int2(rszA) - 1)) || is_in_both(max(o - int2(0, 5), 0)) || is_in_both(min(o + int2(0, 5), int2(rszA) - 1)))
                return false;
        // A limb that went behind the body, the side a body turned away: B does not show it, and at time t it is still there.
        // It went on with what is beside it in A and is in B, and as it went before.
        [branch] if (!by_depth() && d > 0.0 && (moves || inside && meters(rzB(texB(to.xy))) > meters(d) * to.z * 1.015 + 0.02))
        {
            const float zA = meters(d), unit = float(rszA.y) / 720.0;
            const int2 DIRS[8] = { int2(1, 0), int2(-1, 0), int2(0, 1), int2(0, -1), int2(1, 1), int2(-1, -1), int2(1, -1), int2(-1, 1) };
            const float2 before = mA(o);
            float best = 1e30, all_ = 0.0;
            float4 b = float4(0.0, 0.0, 0.0, 0.0); // where the one beside it is in B, how far it went more than before, how deep
            float2 at_b = float2(0.0, 0.0);
            // (What the camera does not follow, a car that passes, goes as a whole: in the world, not on the screen.)
            const bool drives = moves && length(before + way) > 0.005 * float(rszA.x) && length(before) >= 0.5 * length(before + way);
            const float3 stood = whole(to.xy, zA * to.z, rsz);
            [loop] for (int ring = 0; ring < 6 && best > 1e29; ++ring)
                [loop] for (int n = 0; n < 8; ++n)
                {
                    const int2 qa = o + int2(float2(DIRS[n]) * (n < 4 ? 1.0 : 0.7) * float(2 << ring) * unit);
                    if (any(qa < 0) || any(qa >= int2(rszA)))
                        continue;
                    const uint p_ = keys[partner(uint2(qa))];
                    [branch] if (p_ == 0u)
                        continue;
                    const int2 q = int2(p_ & 0x3FFFu, (p_ >> 14) & 0x3FFFu);
                    const float4 w = dil[q];
                    const float2 uq = float2(q) + 0.5 - jit, was = uq + (camera_mode == 5u ? w.xy : mB(q));
                    const float zq = meters(rzA(texA(was)));
                    [branch] if (w.w <= 0.0 || abs(zq - zA) > 0.15 * zA)
                        continue;
                    const float2 more = mA(texA(was)) - before;
                    if (length(more) > 30.0 * unit && !drives)
                        continue;
                    const float e = (drives ? 0.0 : length(more) / unit) + 200.0 * abs(zq - zA) / zA;
                    const float share = exp2(-e * 0.1) + 1e-6;
                    if (drives)
                    {
                        const float3 c = by_camera(cam, was, rzA(texA(was)), rszA, rsz);
                        const float3 there = stood + whole(uq, meters(rzB(q)), rsz) - whole(c.xy, zq * c.z, rsz);
                        if (there.z <= 0.0)
                            continue;
                        b += share * float4(place(there, rsz) - u, there.z / zA, 0.0);
                    }
                    else
                        b += share * float4(uq - was + more, meters(rzB(q)) / zq, 0.0);
                    all_ += share;
                    if (e < best)
                    {
                        best = e;
                        at_b = uq;
                    }
                }
            if (best < 1e29)
            {
                b /= all_;
                float2 uB = u + b.xy;
                const float zB = zA * b.z;
                // It is hidden there: behind the edge of what is in front, not beside it.
                bool hidden = false;
                [loop] for (int s = 0; s < 5 && !hidden; ++s)
                {
                    const float2 x = lerp(u + b.xy, at_b, float(s) * 0.25);
                    if (any(x < 0.0) || any(x >= float2(rsz)) || meters(rzB(texB(x))) < zB * 1.03 + 0.02)
                    {
                        hidden = true;
                        uB = x;
                    }
                }
                float4 toT[3];
                for (int i = 0; i < 3; ++i)
                {
                    const uint at_ = rsz.x * rsz.y + 1u + uint(i) * 4u;
                    toT[i] = asfloat(uint4(keys[at_], keys[at_ + 1u], keys[at_ + 2u], keys[at_ + 3u]));
                }
                const float dB = farther(d, b.z);
                // (On the same curve as what B shows of it: the side of an arm turned away stood off the arm in a flick. Not a car, that no turn of the camera explains.)
                float4 x = carried(toT, camAt, uB, dB, u - uB, zA / zB);
                // (F_LATE: with a body that keeps its place before the camera; else a second arm stood beside it.)
                if ((flags & F_LATE) != 0u && keys[turns_too()] != 0u && follows_whole(uB, u - uB))
                    x = float4(uB + (1.0 - t) * (u - uB), lerp(zA, zB, t), zA);
                if (!drives || follows(toT, uB, (1.0 - t) * (u - uB)))
                {
                    const float2 mA_ = u - uB;
                    if ((flags & F_OLDER) != 0u && ((flags & F_CURVE) != 0u || follows(toT, uB, (1.0 - t) * mA_) || length((1.0 - t) * mA_) < 0.5 * length(by_camera(toT, uB, dB, rsz, rsz).xy - uB))
                        && abs(meters(rzA(o)) - x.w) <= 0.05 * x.w)
                        bent(uB, mA_, 0u, x);
                }
                const float2 p = x.xy;
                v = float4((u - p) / max(t, 0.01), farther(d, x.z / zA), FROM_A);
                at = float3(p, x.z / zA);
                wide = drives;
                return true;
            }
        }
        const bool follows = length(mA(o)) < 0.5 * length(mA(o) + way);
        if (length(way) > 0.1 * float(rsz.x))
            return false;
        // A car one passes goes along the camera's own line: it is seen where what stands still would be at `pace` times its
        // 1 / depth. How it went before says at what pace, and whether.
        float pace = 1.0;
        [branch] if (moves && !follows && d > 0.0)
        {
            const float2 r = (u + mA(o)) / float2(rszA) * float2(2.0, -2.0) + float2(-1.0, 1.0);
            const float4 s = float4(u / float2(rszA) * float2(2.0, -2.0) + float2(-1.0, 1.0), rz_of(d), 1.0);
            const float3 c = float3(dot(s, camOld[0]), dot(s, camOld[1]), dot(s, camOld[2])), go = float3(camOld[0].z, camOld[1].z, camOld[2].z) * (rz_of(d) - rz_of(0.0));
            const float2 off = c.xy - r * c.z, by = go.xy - r * go.z;
            const float p = 1.0 - dot(off, by) / max(dot(by, by), 1e-9), z = c.z + (p - 1.0) * go.z;
            if (z > 0.0 && length(by) > 0.04 * z && length((off + (p - 1.0) * by) * float2(rszA)) < (4.0 + 0.06 * length(mA(o))) * z)
                pace = p;
        }
        const bool car = pace != 1.0;
        [branch] if (car)
        {
            way = 0.0;
            to = by_camera(cam, u, d * pace, rszA, rsz);
        }
        to.xy += way;
        if (moves && (follows || all(to.xy >= 0.0) && all(to.xy < float2(rsz))))
            return false;
        [branch] if (all(to.xy >= 0.0) && all(to.xy < float2(rsz)) && meters(rzB(texB(to.xy))) > meters(d) * to.z * 0.98)
        {
            // A wire can fall between B's depth samples. Keep A where the sky has gone past it.
            if (moves || d <= 0.0 || rzB(texB(to.xy)) > 0.0 || meters(d) * to.z < 20.0)
                return false;
            if (!past_sky(u, to.xy, by_camera(cam, u, 0.0, rszA, rsz).xy, 1.0))
                return false;
        }
        at = by_camera(camAt, u, d * pace, rszA, rsz);
        at.xy += t * way;
        // (Pass 6 goes back along a line: to this very texel, also where the way on the screen is none, as close by.)
        v = float4(moves ? (u - at.xy) / max(t, 0.01) : u - to.xy, farther(d, at.z), moves ? FROM_A : -FROM_A);
        // (What stands still and comes close at speed too: a barrier came apart into dots, the dark behind it between them.)
        wide = car || !moves && d > 0.0 && at.z < 0.9;
        return true;
    }
}
bool carry_a(int2 o)
{
    const float2 u = float2(o) + 0.5 - jitA;
    const float d = max(rzA(o), 0.0);
    float3 at;
    float4 v;
    bool wide;
    if (!place_a(o, u, d, at, v, wide))
        return false;
    const uint depth = v.z > 0.0 ? uint(clamp(int((log2(v.z) + 20.0) * 47.95) + 64, 64, 1023)) : 4u;
    const uint key = (depth << 22) | ((uint(o.y) & 255u) << 8) | ((uint(o.x) & 255u) ^ 128u);
    [branch] if (wide && (flags & F_NOWIDE) == 0u)
        cover(at.xy - 0.5, half_of(o, u, d, at), key, v);
    else
        splat(at.xy - 0.5, key, v);
    return true;
}
// Where B's texel is at time t (less half a texel), and what it leaves there. (Whether it goes anywhere.)
bool place_b(int2 o, float4 is, out float3 at, out float4 v)
{
    at = 0.0;
    uint by = NO_CURVE;
    v = is;
    [branch] if (by_depth())
    {
        if (v.z >= 2.0)
            return false;
        v = float4(0.0, 0.0, max(rzB(o), 0.0), -1.0);
    }
    if (v.w == 0.0)
        return false;
    bool with_us = false;
    if (!camera_told())
        v.w = abs(v.w);
    else
    {
        with_us = goes_along(camAt, float2(o) + 0.5 - jit, v);
        v.w = with_us ? 1.0 : v.w;
    }
    at = float3(float2(o) - jit + (1.0 - along(abs(v.w))) * v.xy, (1.0 - t) * abs(v.w) + t);
    [branch] if (v.w < 0.0)
        at = by_camera(camAt, float2(o) + 0.5 - jit, v.z, rsz, rsz) - float3(0.5, 0.5, 0.0);
    else if (camera_told() && v.z > 0.0 && (flags & F_NOPATH) == 0u)
    {
        const float2 u = float2(o) + 0.5 - jit;
        float4 to = kept(u, v.z, v.xy);
        [branch] if (!with_us)
            to = carried(camAt, cam, u, v.z, v.xy, v.w);
        by = uint(lvl[1][o >> 1][(uint(o.y) & 1u) * 2u + (uint(o.x) & 1u)]);
        bent(u, v.xy, by, to);
        at = float3(to.xy - 0.5, to.z / meters(v.z));
    }
    if (v.w > 0.0 && abs(at.z - 1.0) < 0.05)
        at.z = 1.0;
    v.z = farther(v.z, at.z); // (from here on as deep as it is at time t)
    if (v.w > 0.0 && camera_told())
        v.w = f16tof32(f32tof16(v.w) & ~63u | by);
    return true;
}
// (Of the 8 x 8 texels of a group each its own first, so that its neighbours need not find it again.)
groupshared float4 is_[64], went_[64];
groupshared float3 at_[64];
void carry_b(int2 o, uint i)
{
    const float3 at = at_[i];
    const float4 v = went_[i], is = is_[i];
    [branch] if (v.w == 0.0)
        return;
    const uint key = key_of(o, v);
    splat(at.xy, key, v);
    // A side that turns away goes ever faster towards its edge, and what an arm hid is less well known: two texels beside
    // each other land apart, and what is behind showed between them as holes and slits. So up to its neighbour to the right and
    // below. (Farther by a little than either: whatever else is there goes first. Close by: farther off they land side by side.)
    [branch] if (v.w > 0.0 && v.z > 0.0 && camera_told() && meters(v.z) < 4.0)
        [loop] for (uint n = 0u; n < 2u; ++n)
        {
            const int2 q = min(o + int2(1u - n, n), int2(rsz) - 1);
            const uint j = i + (n == 0u ? 1u : 8u);
            const bool here_ = (n == 0u ? i & 7u : i >> 3) < 7u && any(q != o);
            float4 w = is_[j & 63u], vn = went_[j & 63u];
            float3 to = at_[j & 63u];
            [branch] if (!here_)
                w = dil[q];
            [branch] if (w.w > 0.0 && abs(w.z - is.z) < 0.04 * w.z)
            {
                [branch] if (!here_)
                    place_b(q, w, to, vn);
                const float2 d = to.xy - at.xy;
                const float far_ = max(abs(d.x), abs(d.y));
                [branch] if (far_ > 1.4 && far_ < 7.0)
                {
                    const int steps = int(ceil(far_));
                    const uint key_ = key_of(q, vn), under = min(key, key_) - (3u << 22);
                    [loop] for (int s = 1; s < steps; ++s)
                        splat(at.xy + d * float(s) / float(steps), under, float4(lerp(v.xy, vn.xy, float(s) / float(steps)), v.z, key < key_ ? v.w : vn.w));
                }
            }
        }
}
[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID, uint i : SV_GroupIndex)
{
    const int2 o = int2(id.xy);
    const uint2 size = ofA != 0u ? rszA : rsz;
    const bool inside = id.x < size.x && id.y < size.y;
    [branch] if (ofA == 0u)
    {
        float4 v = 0.0;
        float3 at = 0.0;
        const float4 is = inside ? dil[o] : 0.0;
        [branch] if (inside)
            if (!place_b(o, is, at, v))
                v = 0.0;
        is_[i] = is;
        at_[i] = at;
        went_[i] = v;
        GroupMemoryBarrierWithGroupSync();
        [branch] if (inside)
            carry_b(o, i);
#if PASS == 2
        [branch] if (is.w > 0.0 && camera_told() && !by_depth())
            note(o, is);
#endif
        return;
    }
    // Hardly any of A's texels goes anywhere: pass 2 notes which, for pass 3.
    const uint noted = a_used(id.xy - (id.xy & 7u));
#if PASS == 2
    if (i < 2u)
        used[i] = 0u;
    GroupMemoryBarrierWithGroupSync();
    [branch] if (ofA != 0u && inside)
        if (carry_a(o))
            InterlockedOr(used[i >> 5], 1u << (i & 31u));
    GroupMemoryBarrierWithGroupSync();
    if (ofA != 0u && i < 2u && all(id.xy - uint2(i, 0u) < size))
        keys[noted + i] = used[i];
#else
    [branch] if (ofA != 0u && inside && (keys[noted + (i >> 5)] >> (i & 31u) & 1u) != 0u)
        carry_a(o);
#endif
}
#elif PASS == 14 // ---------------- spread: no made-up strip at the edges a camera turned on uncovers ----------------
// Neither frame has what comes in there: it was the picture beside it, mirrored, a boat with two bows. What there is goes
// out to the edge instead, wider the nearer to it, within a fifth of the picture or two and a half times what there is not. frameA: the picture as made.
// cam[0]: how far in what there is ends at the left and at the right, each as a line down the picture (at its top, and by
// how much more a pixel farther down); cam[1]: at the top and at the bottom, along it.
// x: how far in; y: how many times as wide what is there gets.
float2 inward(float from_edge, float ends, float size)
{
    ends = clamp(ends, 0.0, 0.2 * size);
    if (ends < 0.5)
        return float2(0.0, 1.0);
    const float zone = clamp(2.5 * ends, 0.2 * size, 0.38 * size), k = saturate(1.0 - from_edge / zone), root = sqrt(k);
    // (And a pixel and a half past the end, which is mixed. Not by k squared: at the edge itself it would get up to three
    // times as wide, and as soft, instead of twice.)
    const float by = ends + 1.5;
    return float2(by * k * root, 1.0 / max(1.0 - 1.5 * by * root / zone, 0.25));
}
// The picture at `q`, spread `wide` times: with a bilinear sample it was soft all over, and the softer the wider. As sharp as
// the picture (Catmull-Rom, as `sharp`), and from one of its pixels to the next no slower for being spread.
float4 crisp(float2 q, float2 wide)
{
    const float2 c = floor(q - 0.5) + 0.5, size = 1.0 / float2(osz);
    const float2 f = saturate((q - c - 0.5) * (1.0 + 1.5 * (wide - 1.0)) + 0.5), g = 1.0 - f;
    if (HDR)
        return frameA.SampleLevel(linearClamp, (c + f) * size, 0.0);
    const float SH = 0.65;
    const float2 w0 = -SH * f * g * g, w3 = -SH * g * f * f;
    const float2 w2 = f * (SH + f * (3.0 - 2.0 * SH + (SH - 2.0) * f)), w12 = 1.0 - w0 - w3;
    const float2 lo = (c - 1.0) * size, mid = (c + w2 / w12) * size, hi = (c + 2.0) * size;
    const float4 a = frameA.SampleLevel(linearClamp, mid, 0.0) * (w12.x * w12.y)
        + frameA.SampleLevel(linearClamp, float2(lo.x, mid.y), 0.0) * (w0.x * w12.y)
        + frameA.SampleLevel(linearClamp, float2(hi.x, mid.y), 0.0) * (w3.x * w12.y)
        + frameA.SampleLevel(linearClamp, float2(mid.x, lo.y), 0.0) * (w12.x * w0.y)
        + frameA.SampleLevel(linearClamp, float2(mid.x, hi.y), 0.0) * (w12.x * w3.y);
    return saturate(a / (w12.x * w12.y + (w0.x + w3.x) * w12.y + w12.x * (w0.y + w3.y)));
}
[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID)
{
    if (any(id.xy >= osz))
        return;
    const float2 size = float2(osz);
    float2 q = float2(id.xy) + 0.5;
    const float2 left = inward(q.x, cam[0].x + cam[0].y * q.y, size.x), right = inward(size.x - q.x, cam[0].z + cam[0].w * q.y, size.x);
    q.x += left.x - right.x;
    const float2 top = inward(q.y, cam[1].x + cam[1].y * q.x, size.y), bottom = inward(size.y - q.y, cam[1].z + cam[1].w * q.x, size.y);
    q.y += top.x - bottom.x;
    if (any(abs(q - float2(id.xy) - 0.5) > 0.01))
        outImg[id.xy] = crisp(q, float2(max(left.y, right.y), max(top.y, bottom.y)));
}
#elif PASS == 15 // ---------------- how deep a made picture is, for crate::betweens (outImg: a third of its size) ----------------
// The nearest about each place: a thin rim goes with what is before it.
[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID)
{
    uint w, h;
    outImg.GetDimensions(w, h);
    if (id.x >= w || id.y >= h)
        return;
    const int2 o = int2((float2(id.xy) + 0.5) / float2(w, h) * float2(rsz));
    float near_ = 0.0;
    if ((flags & F_SHOW_B) == 0u)
        for (int i = 0; i < 9; ++i)
        {
            const float4 v = lvl[0][clamp(o + int2(i % 3 - 1, i / 3 - 1), int2(0, 0), int2(rsz) - 1)];
            if (v.w != 0.0)
                near_ = max(near_, v.z);
        }
    outImg[id.xy] = float4(near_, 0.0, 0.0, 0.0);
}
#elif PASS == 4 // ---------------- pyramid down: each cell = its farthest valid child ----------------
[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID)
{
    uint sw, sh, dw, dh;
    lvl[level].GetDimensions(sw, sh);
    lvl[level + 1].GetDimensions(dw, dh);
    const int2 o = int2(id.xy);
    if (o.x >= int(dw) || o.y >= int(dh))
        return;
    float4 best = float4(0.0, 0.0, 0.0, 0.0);
    float bd = 1e30;
    for (int j = 0; j < 4; ++j)
    {
        const int2 q = o * 2 + int2(j & 1, j >> 1);
        if (q.x >= int(sw) || q.y >= int(sh))
            continue;
        const float4 v = lvl[level][q];
        if (v.w != 0.0 && v.z < bd)
        {
            bd = v.z;
            best = v;
        }
    }
    lvl[level + 1][o] = best;
}
#elif PASS == 5 // ---------------- pyramid up: a hole takes its parent ----------------
[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID)
{
    uint fw, fh, pw, ph;
    lvl[level].GetDimensions(fw, fh);
    lvl[level + 1].GetDimensions(pw, ph);
    const int2 o = int2(id.xy);
    if (o.x >= int(fw) || o.y >= int(fh))
        return;
    if (lvl[level][o].w != 0.0)
        return;
    const float4 p = lvl[level + 1][min(o / 2, int2(pw, ph) - 1)];
    if (p.w != 0.0)
        lvl[level][o] = p;
}
#elif PASS == 6 || PASS == 7 || PASS == 8 || PASS == 9 || PASS == 10 // ---------------- resolve: the generated frame at time t ----------------
// Colors are worked on in "8-bit units", 0..255 of a display encoding (as stored for the title's 8-bit pictures, PQ
// for a linear HDR one), so every threshold means what it meant on the PS5.
float3 pq_encode(float3 lin)
{
    const float3 y = pow(max(lin * (80.0 / 10000.0), 0.0), 0.1593017578);
    return pow((0.8359375 + 18.8515625 * y) / (1.0 + 18.6875 * y), 78.84375);
}
float3 pq_decode(float3 e)
{
    const float3 p = pow(max(e, 0.0), 1.0 / 78.84375);
    return pow(max(p - 0.8359375, 0.0) / (18.8515625 - 18.6875 * p), 1.0 / 0.1593017578) * (10000.0 / 80.0);
}
float4 enc(float4 c) { return HDR ? float4(pq_encode(c.rgb) * 255.0, c.a) : c * 255.0; }
float4 fetch(Texture2D<float4> s, uint bar, int2 q) { return enc(s.Load(int3(clamp(q, int2(0, bar), int2(osz.x, osz.y - bar) - 1), 0))); }
float in_rows(uint bar, float y) { return bar != 0u ? clamp(y, float(bar) + 0.5, float(osz.y - bar) - 0.5) : y; }
float4 bilinear(Texture2D<float4> s, uint bar, float2 q) { return enc(s.SampleLevel(linearClamp, float2(q.x, in_rows(bar, q.y)) / float2(osz), 0.0)); }
// A sample as sharp as the picture (Catmull-Rom, five taps of the sampler: its corners weigh next to nothing): with plain bilinear ones the generated
// frames are softer than the title's between them, which flickers on all fine detail in motion. Not of a linear picture:
// beside a light many times as bright as white it would leave a dark ring.
float4 sharp(Texture2D<float4> s, uint bar, float2 q)
{
    q.y = in_rows(bar, q.y);
    if (HDR || (flags & F_NOSHARP) != 0u)
        return bilinear(s, bar, q);
    const float2 c = floor(q - 0.5) + 0.5, f = q - c;
    const float2 g = 1.0 - f;
    const float SH = 0.65; // (0.5: Catmull-Rom; more is sharper)
    const float2 w0 = -SH * f * g * g, w3 = -SH * g * f * f;
    const float2 w2 = f * (SH + f * (3.0 - 2.0 * SH + (SH - 2.0) * f)), w12 = 1.0 - w0 - w3;
    const float2 size = 1.0 / float2(osz);
    float2 lo = c - 1.0, mid = c + w2 / w12, hi = c + 2.0;
    lo.y = in_rows(bar, lo.y);
    mid.y = in_rows(bar, mid.y);
    hi.y = in_rows(bar, hi.y);
    lo *= size;
    mid *= size;
    hi *= size;
    const float4 a = s.SampleLevel(linearClamp, mid, 0.0) * (w12.x * w12.y)
        + s.SampleLevel(linearClamp, float2(lo.x, mid.y), 0.0) * (w0.x * w12.y)
        + s.SampleLevel(linearClamp, float2(hi.x, mid.y), 0.0) * (w3.x * w12.y)
        + s.SampleLevel(linearClamp, float2(mid.x, lo.y), 0.0) * (w12.x * w0.y)
        + s.SampleLevel(linearClamp, float2(mid.x, hi.y), 0.0) * (w12.x * w3.y);
    return enc(saturate(a / (w12.x * w12.y + (w0.x + w3.x) * w12.y + w12.x * (w0.y + w3.y))));
}
float most(float3 v) { return max(v.r, max(v.g, v.b)); }
#if PASS == 7
groupshared uint least_[3], most_[3], alike;
[numthreads(16, 16, 1)] void main(uint3 id : SV_DispatchThreadID, uint i : SV_GroupIndex)
{
    if (i < 3u)
    {
        least_[i] = 255u;
        most_[i] = 0u;
    }
    if (i == 0u)
        alike = 0u;
    GroupMemoryBarrierWithGroupSync();
    // PREP found a common turn. Correct B's vectors once, before either frame is scattered.
    [branch] if (camera_mode == 5u && all(id.xy < rsz))
    {
        float4 m[3];
        float3x3 h;
        [unroll] for (uint j = 0u; j < 3u; ++j)
        {
            const uint base = rsz.x * rsz.y + 1u + 4u * j;
            m[j] = asfloat(uint4(keys[base], keys[base + 1u], keys[base + 2u], keys[base + 3u]));
            h[j] = asfloat(uint3(keys[base + 12u], keys[base + 13u], keys[base + 14u]));
        }
        const int2 q = int2(id.xy);
        const float2 u = float2(q) + 0.5 - jit;
        const float3 hq = mul(float3((u + mB(q)) / float2(rsz), 1.0), h);
        const float2 a = abs(hq.z) > 0.1 * abs(h[2].z) ? hq.xy / hq.z * float2(rsz) : u;
        const float d = rzB(q);
        const float3 was = by_camera(m, u, d, rsz, rsz);
        const float k = clamp(was.z, 0.25, 4.0);
        dil[q] = float4(a - u, d, length(a - was.xy) < 0.8 ? -k : k);
    }
    const float3 a = fetch(frameA, barA(), int2(id.xy)).rgb;
    [branch] if (all(id.xy < osz) && !barred(max(barA(), barB()), int(id.y)) && most(abs(a - fetch(frameB, barB(), int2(id.xy)).rgb)) < 2.5)
    {
        InterlockedAdd(alike, 1u);
        [unroll] for (uint k = 0u; k < 3u; ++k)
        {
            InterlockedMin(least_[k], uint(clamp(a[k], 0.0, 255.0)));
            InterlockedMax(most_[k], uint(clamp(ceil(a[k]), 0.0, 255.0)));
        }
    }
    GroupMemoryBarrierWithGroupSync();
    // (Pass 8's, of four blocks.)
    const uint2 block = id.xy - uint2(i & 15u, i >> 4) + uint2(i >> 1 & 1u, i >> 2) * 8u;
    if (i < 8u && all(block < osz))
        keys[letters(block) + (i & 1u)] = 0u;
    if (i == 0u)
    {
        // (A few pixels are alike by chance anywhere.)
        const bool enough = alike >= 24u;
        keys[standing(id.xy)] = enough ? least_[0] | least_[1] << 8 | least_[2] << 16 : 0xFFFFFFu;
        keys[standing(id.xy) + 1u] = enough ? most_[0] | most_[1] << 8 | most_[2] << 16 : 0u;
    }
}
#elif PASS == 8
// The darkest and the brightest, by pass 7, of what stands unchanged around the 8 x 8 pixels at `p`.
void around(uint2 p, int reach, out float3 least, out float3 most_)
{
    const uint2 lo = uint2(max(int2(p) - reach, 0)) / 16u, hi = min(p + 7u + uint(reach), osz - 1u) / 16u;
    least = float3(255.0, 255.0, 255.0);
    most_ = float3(0.0, 0.0, 0.0);
    for (uint y = lo.y; y <= hi.y; ++y)
        for (uint x = lo.x; x <= hi.x; ++x)
        {
            const uint at = standing(uint2(x, y) * 16u), l = keys[at], m = keys[at + 1u];
            least = min(least, float3(l & 255u, l >> 8 & 255u, l >> 16 & 255u));
            most_ = max(most_, float3(m & 255u, m >> 8 & 255u, m >> 16));
        }
}
// Text that is not in the title's interface plane (subtitles): the place and at least two of its four neighbors 2 px away
// unchanged between A and B, and an edge beside it. A plain surface is unchanged too, however it moves; text has an edge,
// and that stands still with it.
bool is_text(int2 p, float3 darkest, float3 brightest)
{
    const int reach = max(int(osz.y) / 180, 3);
    const bool plain = (flags & F_NOSTILL) != 0u;
    [branch] if (barred(max(barA(), barB()), p.y))
        return false;
    const float3 a0 = fetch(frameA, barA(), p).rgb;
    [branch] if (!plain && max(most(brightest - a0), most(a0 - darkest)) <= 80.0)
        return false;
    [branch] if (most(abs(a0 - fetch(frameB, barB(), p).rgb)) >= 2.5)
        return false;
    bool edge = plain;
    [loop] for (int e = 0; e < 16 && !edge; ++e)
    {
        const int2 d = int2(e & 1, (e >> 1) & 1) * 2 - 1;
        const int2 n = p + ((e & 4) != 0 ? d * reach : (e & 1) != 0 ? int2(d.y * reach, 0) : int2(0, d.y * reach)) / ((e & 8) != 0 ? 2 : 1);
        const float3 an = fetch(frameA, barA(), n).rgb;
        [branch] if (most(abs(an - a0)) > 80.0)
            edge = most(abs(an - fetch(frameB, barB(), n).rgb)) < 2.5;
    }
    if (!edge)
        return false;
    int ns = 0;
    for (int k = 0; k < 4; ++k)
    {
        const int2 n = p + (k == 0 ? int2(2, 0) : k == 1 ? int2(-2, 0) : k == 2 ? int2(0, 2) : int2(0, -2));
        ns += most(abs(fetch(frameA, barA(), n).rgb - fetch(frameB, barB(), n).rgb)) < 2.5 ? 1 : 0;
    }
    return ns >= (plain ? 3 : 2);
}
[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID, uint i : SV_GroupIndex)
{
    if (any(id.xy >= osz))
        return;
    float3 darkest, brightest;
    around(id.xy & ~7u, max(int(osz.y) / 180, 3), darkest, brightest);
    if ((flags & F_NOSTILL) == 0u && most(brightest - darkest) <= 80.0)
        return;
    if (!is_text(int2(id.xy), darkest, brightest))
        return;
    uint was;
    InterlockedOr(keys[letters(id.xy) + (i >> 5)], 1u << (i & 31u), was);
    const uint more = countbits(was) + 1u; // (of its half of the block)
    InterlockedOr(keys[standing(id.xy)], (more >= 12u ? 3u : 1u) << 24);
}
#elif PASS == 9
// How bright the world is, whatever its surface: the mean of 8 x 8 pixels, without what moves by itself (a car, in its own
// shadow). In bits of 10 each, and above them whether anything there stands still.
[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID)
{
    if (any(id.xy * 8u >= osz))
        return;
    float4 a = float4(0.0, 0.0, 0.0, 0.0), b = a;
    [unroll] for (int k = 0; k < 2; ++k)
    {
        const float2 q = float2(id.xy * 8u) + float(k) * 4.0 + 2.0;
        const float2 uA = q * float2(rszA) / float2(osz), uB = q * float2(rsz) / float2(osz);
        if (!barred(barA(), int(q.y)) && stands(uA, rzA(texA(uA))))
            a += float4(bilinear(frameA, barA(), q).rgb, 1.0);
        if (!barred(barB(), int(q.y)) && dil[clamp(texB(uB), int2(0, 0), int2(rsz) - 1)].w < 0.0)
            b += float4(bilinear(frameB, barB(), q).rgb, 1.0);
    }
    const uint3 a_ = uint3(clamp(a.rgb / max(a.w, 1.0) * 4.0 + 0.5, 0.0, 1023.0)), b_ = uint3(clamp(b.rgb / max(b.w, 1.0) * 4.0 + 0.5, 0.0, 1023.0));
    keys[bright(id.xy)] = a_.r | a_.g << 10 | a_.b << 20 | (a.w > 0.0 ? 1u : 0u) << 30;
    keys[bright(id.xy) + 1u] = b_.r | b_.g << 10 | b_.b << 20 | (b.w > 0.0 ? 1u : 0u) << 30;
}
#else
// (F_LATE: of a camera that stood still until now all of the picture is unchanged, and none of it is to stay where it is.)
bool text_block(float2 q) { return (flags & F_LATE) == 0u && (keys[standing(uint2(clamp(q, 0.0, float2(osz) - 1.0)))] >> 24 & 1u) != 0u; }
// (Letters fill a good part of a block; of a far window that happens to look alike in both hardly a pixel is marked.)
bool much_text(float2 q) { return (flags & F_LATE) == 0u && (keys[standing(uint2(clamp(q, 0.0, float2(osz) - 1.0)))] >> 25 & 1u) != 0u; }
bool text_at(int2 q)
{
    const uint2 p = uint2(clamp(q, int2(0, 0), int2(osz) - 1)), in_ = p & 7u;
    const uint i = in_.y * 8u + in_.x;
    return (keys[letters(p) + (i >> 5)] >> (i & 31u) & 1u) != 0u;
}
// Whether a sample there takes from text.
bool on_text(float2 q)
{
    const int2 c = int2(floor(q - 0.5));
    return text_at(c) || text_at(c + int2(1, 0)) || text_at(c + int2(0, 1)) || text_at(c + 1);
}
float3 lp5(Texture2D<float4> s, uint bar, float2 q)
{
    const int2 c = int2(q);
    float3 a = float3(0.0, 0.0, 0.0);
    for (int k = 0; k < 5; ++k)
    {
        const int2 off = k == 0 ? int2(0, 0) : int2((k & 1) != 0 ? 8 : -8, k > 2 ? 8 : -8);
        a += fetch(s, bar, c + off).rgb;
    }
    return a / 5.0;
}
#if PASS == 10
// How bright it is around there in A (0) or B (1), and how much of that stands still.
float4 light(uint of, float2 q)
{
    const float2 g = q / 8.0, f = frac(g) - 0.5;
    const float2 ws[3] = { 0.5 * (0.5 - f) * (0.5 - f), 0.75 - f * f, 0.5 * (0.5 + f) * (0.5 + f) };
    const int2 most_ = int2((osz + 7u) / 8u) - 1;
    float4 a = float4(0.0, 0.0, 0.0, 0.0);
    [unroll] for (int k = 0; k < 9; ++k)
    {
        const int2 d = int2(k % 3, k / 3) - 1;
        const float w0 = ws[d.x + 1].x * ws[d.y + 1].y;
        const uint v = keys[bright(uint2(clamp(int2(floor(g)) + d, int2(0, 0), most_))) + of];
        const float w = w0 * float(v >> 30);
        a += float4(float3(v & 1023u, v >> 10 & 1023u, v >> 20 & 1023u) * 0.25, 1.0) * w;
    }
    return float4(a.rgb / max(a.w, 1e-4) + 2.0, a.w);
}
float unlike(float4 a, float4 b) { return min(a.w, b.w) < 0.05 ? 1e3 : most(abs(log(a.rgb / b.rgb))); }
#else
// By how much what comes from A (0) or B (1) to a place is brighter there: PASS 10's, between its blocks.
float3 gain(uint of, float2 q)
{
    const float2 g = q / 8.0 - 0.5, f = frac(g);
    const int2 most_ = int2((osz + 7u) / 8u) - 1;
    uint4 v;
    [unroll] for (int k = 0; k < 4; ++k)
        v[k] = keys[brighter(uint2(clamp(int2(floor(g)) + int2(k & 1, k >> 1), int2(0, 0), most_))) + of];
    v = v >> 31 != 0u ? uint4(0u, 0u, 0u, 0u) : v & 0x3fffffffu; // (a pane's; and `beside_here`)
    if (all(v == 0u))
        return float3(1.0, 1.0, 1.0);
    float4 a = float4(0.0, 0.0, 0.0, 0.0);
    [unroll] for (int j = 0; j < 4; ++j)
        a += float4(float3(v[j] & 1023u, v[j] >> 10 & 1023u, v[j] >> 20 & 1023u), 1.0) * ((j & 1) != 0 ? f.x : 1.0 - f.x) * (j > 1 ? f.y : 1.0 - f.y) * (v[j] != 0u ? 1.0 : 0.0);
    return a.w < 0.02 ? float3(1.0, 1.0, 1.0) : exp2((a.rgb / a.w - 512.0) / 146.0);
}
// How deep the pane of glass is that one looks through there, by PASS 10; 0 where there is none, or nothing on it.
static bool hull_here = false; // (whether `hull_above` finds something for them)
static bool beside_here = false; // (whether `by_mover` may find something for these four blocks' pixels: PASS 10's, in the same word)
static bool pane_here = false; // (asked once for a group's pixels: a load for each of them showed in the time)
float pane(float2 q)
{
    const float2 g = q / 16.0, f = frac(g) - 0.5;
    const int2 most_ = int2((osz + 7u) / 16u) - 1;
    // (A pane is wide; a lone block or two is scenery that agreed by chance.)
    const float2 ws[3] = { 0.5 * (0.5 - f) * (0.5 - f), 0.75 - f * f, 0.5 * (0.5 + f) * (0.5 + f) };
    float2 a = float2(0.0, 0.0);
    [unroll] for (int k = 0; k < 9; ++k)
    {
        const uint v = keys[brighter(uint2(clamp(int2(g) + int2(k % 3, k / 3) - 1, int2(0, 0), most_)) * 2u)];
        a += float2(asfloat(v & 0x7FFFFFFFu), 1.0) * (ws[k % 3].x * ws[k / 3].y * float(v >> 31));
    }
    return a.y < 0.7 ? 0.0 : a.x / a.y;
}
#endif
float4 out_of(float3 c, float a)
{
    if (HDR)
        return float4(pq_decode(c / 255.0), a);
    return float4(saturate(c / 255.0), a / 255.0);
}
// A pixel of the generated frame; through a scope its cross is laid over it, at its own place at time t.
void put(int2 p, float4 c)
{
#ifdef LENS
    [branch] if ((flags & F_CROSS) != 0u)
    {
        const float2 was = float2(asfloat(keys[cross_at(0u)]), asfloat(keys[cross_at(0u) + 1u])), is = float2(asfloat(keys[cross_at(1u)]), asfloat(keys[cross_at(1u) + 1u]));
        c.a = shown.Load(int3(p, 0)).a;
        if (keys[crossed()] != 0u)
            c.rgb *= frameB.SampleLevel(linearClamp, (float2(p) + 0.5 + (1.0 - t) * (is - was)) / float2(osz), 0.0).a;
    }
#endif
    outImg[p] = c;
}
// is a texel next to this one clearly nearer than zP? (a background sample taken right beside something nearer
// carries its color: soft edges)
float3 near_edge(bool inA_, int2 q, float zP, bool close, bool own)
{
    float3 at = float3(0.0, 0.0, 0.0); // (which way that is; z: on how many sides, as two opposite ones are no way)
    for (int k = 0; k < 4; ++k)
    {
        const int2 d = k < 2 ? int2(k * 2 - 1, 0) : int2(0, k * 2 - 5);
        // (A bumper is hardly nearer than the road behind it. Far away the ground itself goes on by more from texel to texel.)
        if (meters(inA_ ? rzA(q + d) : rzB(q + d)) < (own ? zP * 0.97 - 0.01 : close && zP < 12.0 ? zP * 0.95 - 0.03 : zP * 0.8 - 0.1))
            at += float3(float2(d), 1.0);
    }
    return at;
}
// The other way about: which way a thing `z` deep goes on from beside its outline, where its colour has none of what was
// behind it. 0 inside it, and in what is as thin as a hair.
float2 inward(bool inA_, int2 q, float z)
{
    float2 at = float2(0.0, 0.0);
    for (int k = 0; k < 4; ++k)
    {
        const int2 d = k < 2 ? int2(k * 2 - 1, 0) : int2(0, k * 2 - 5);
        if (meters(inA_ ? rzA(q + d) : rzB(q + d)) > z * 1.15 + 0.1)
            at -= float2(d);
    }
    return at;
}
// How deep a thing at `u` of the time generated is at least, that is `z` metres deep or more in the frame `m` leads to (the
// two are not alike: at speed that is some metres on).
float from_there(float4 m[3], float2 u, float z, uint2 to)
{
    const float near_ = 0.01, turned = by_camera(m, u, 0.0, rsz, to).z;
    return (z - (by_camera(m, u, near_, rsz, to).z - turned) * meters(near_)) / max(turned, 0.01);
}
// The picture at time t at a place `u` (render pixels) where B has a thing that stands still: how deep, or -1.
float bare_at(float2 u, float behind)
{
    const int2 n = int2(floor(u));
    if (any(n < 0) || any(n >= int2(rsz)))
        return -1.0;
    if (keys[uint(n.y) * rsz.x + uint(n.x)] == 0u)
        return -1.0;
    const float4 v = lvl[0][n];
    return v.w < 0.0 && meters(v.z) > behind ? v.z : -1.0;
}
// Whether A shows ground there, which comes nearer down the picture: not the windows of a wall that passes.
bool lies(float2 u)
{
    const float down = float(rsz.y) / 180.0;
    u.y = min(u.y, float(rszA.y) - down - 1.0); // (In the last rows both would be the same place.)
    return meters(rzA(texA(u))) > meters(rzA(texA(u + float2(0.0, down)))) * (1.0 + 0.9 * down / float(rsz.y));
}
bool stands_in_b(float2 u) { return dil[clamp(texB(u), int2(0, 0), int2(rsz) - 1)].w < 0.0; }
float4 there_at(float2 u, float rz, float2 sc, float2 scA)
{
    const float4 v = lvl[0][int2(floor(u))];
    return v.w == -FROM_A ? sharp(frameA, barA(), by_camera(cam, u, rz, rsz, rszA).xy * scA) : sharp(frameB, barB(), by_camera(camAt, u, rz, rsz, rsz).xy * sc);
}
// How near what moves by itself stands in A to a place on the road, before it: beside it or above. 1 to 0, over 1 / 18 of the height.
float by_mover(float2 u, float least, int by)
{
    const float step_ = float(rszA.y) / 180.0;
    const float2 side = float2(u.x < 0.5 * float(rszA.x) ? step_ : -step_, 0.0);
    float near_ = 0.0;
    [loop] for (int e = 1; e <= 10 && near_ == 0.0; e += by)
        [unroll] for (int k = 0; k < 2; ++k)
        {
            const float2 q = u + float(e) * (k == 0 ? side : float2(0.0, -step_));
            const float d = rzA(texA(q));
            [branch] if (near_ == 0.0 && all(q >= 0.0) && all(q < float2(rszA)) && meters(d) < least)
                near_ = stands(q, d) ? 0.0 : 1.1 - 0.1 * float(e);
        }
    return near_ * near_ * (3.0 - 2.0 * near_);
}
// By how much a place is brighter than what is on both sides of it, as a painted line is.
float stripe(Texture2D<float4> s, uint bar, float2 q, float3 here_)
{
    const float wide = float(osz.y) / 30.0;
    const float it = dot(here_, 1.0), a = dot(lp5(s, bar, q - float2(wide, 0.0)), 1.0), b = dot(lp5(s, bar, q + float2(wide, 0.0)), 1.0);
    const float c = dot(lp5(s, bar, q - float2(0.0, wide)), 1.0), d = dot(lp5(s, bar, q + float2(0.0, wide)), 1.0);
    return (it - min(max(a, b), max(c, d))) / (it + 72.0);
}
// How far a place of B may stand for one of A, on the road. Not where they differ as sun and shade do, or one has paint: that has
// gone on. Dust only makes A the brighter one.
float stands_for(float2 a, float3 mine, float2 b)
{
    const float3 other = lp5(frameB, barB(), b), more = (other - mine) / (0.5 * (mine + other) + 24.0);
    const float alike = saturate(6.0 - 10.0 * most(abs(more))) * saturate(2.0 - 10.0 * max(more.r, max(more.g, more.b)));
    [branch] if (alike <= 0.0)
        return 0.0;
    return alike * saturate(2.0 - 10.0 * max(stripe(frameA, barA(), a, mine), stripe(frameB, barB(), b, other)));
}
// The hull of a boat goes on under the water. There the title's depth and motion are the water's, and the hull seen through it
// was carried off with the waves in pieces. Close below what the camera follows it goes with that. z: how much, xy: its way.
float3 hull_above(float2 here)
{
    const float unit = float(rsz.y) / 135.0;
    const int2 last = int2(rsz) - 1;
    float2 ride = float2(0.0, 0.0);
    float far_ = -1.0;
    [loop] for (int e = 0; e <= 16 && far_ < 0.0; ++e)
    {
        const float2 u = here - float2(0.0, float(e) * unit);
        const int2 n = clamp(int2(u), int2(0, 0), last);
        const float4 v = lvl[0][n];
        if (u.y < 0.0 || v.w <= 0.0 || v.w == FROM_A || v.z <= 0.0 || meters(v.z) > 12.0 || keys[uint(n.y) * rsz.x + uint(n.x)] == 0u)
            continue;
        const float goes = length(by_camera(cam, u, v.z, rsz, rsz).xy - by_camera(camAt, u, v.z, rsz, rsz).xy);
        if (goes > float(rsz.x) / 160.0 && length(v.xy) < (e == 0 ? 0.5 : 0.3) * goes) // (the boat itself, if e is 0)
        {
            far_ = float(e);
            ride = v.xy;
        }
    }
    const float2 a = here + t * ride, b = here - (1.0 - t) * ride;
    const bool in_ = all(min(a, b) >= 0.0) && all(max(a, b) < float2(rsz));
    return float3(ride, far_ <= 0.0 || !in_ ? 0.0 : saturate((16.5 - far_) / 5.0));
}
#if PASS == 10
// Whether the eye has gone half a metre on since A (`travel` in PASS 0): on foot there is no dust to take out, and the search showed in the time.
bool drives()
{
    return (abs(cam[2].z) + abs(camAt[2].z)) * min(nearp, farp) > 0.5;
}
// The ground right behind the car one drives at speed: what was under it in A and is out of the picture by B is in neither, and
// is as in B (`same_ground`). Above that it came from B and below it from A, each moved: paint and kerbs were cut at two hard lines.
// Whether `u` is in such a gap. (Not one between blades of grass or left by a post: the car stood before it in A and still stands there.)
bool in_gap(float2 u)
{
    [branch] if (keys[uint(u.y) * rsz.x + uint(u.x)] != 0u || !stands_in_b(u))
        return false;
    const float d = rzB(texB(u));
    const float3 was = by_camera(cam, u, d, rsz, rszA);
    const float dA = rzA(texA(was.xy));
    return d > 0.0 && by_camera(camAt, u, d, rsz, rsz).y >= float(rsz.y) && meters(d) < 12.0 && all(was.xy >= 0.0) && all(was.xy < float2(rszA)) && meters(dA) < 0.9 * meters(d) * was.z && lvl[0][int2(was.xy / float2(rszA) * float2(rsz))].w > 0.0;
}
// Whether one is on the way of the ground from `here`, along `go`, and the last place before it.
bool at_gap(float2 here, float2 go, out float2 edge)
{
    const float step_ = float(rsz.y) / 90.0;
    edge = here;
    if (abs(go.y) < 0.3 * length(go))
        return false;
    // (At the same rows for all: else a thin gap was found from one row and missed from the next, a comb along its side.)
    const float2 by = go / abs(go.y) * step_;
    const float first = go.y > 0.0 ? 1.0 - frac(here.y / step_) : frac(here.y / step_);
    [loop] for (int e = 0; e < 15; ++e)
    {
        const float2 u = here + (float(e) + first) * by;
        [branch] if (any(u < 0.0) || any(u >= float2(rsz)))
            break;
        [branch] if (in_gap(u))
            return true;
        edge = u;
    }
    return false;
}
#endif
#if PASS == 10
// The shadow of the car one drives keeps its place on the screen, and so do dark corners of the picture, while the ground
// goes by under them, and what is warped takes them along. Where it is as bright in both frames now, and also where the
// ground here was, but not as bright as there: how much brighter it is here. For 8 x 8 pixels; 0 where no ground is.
uint brighter_by(float4 there, float loose, float4 A0, float4 B0, float same, float2 stays)
{
    const float3 by = lerp(A0.rgb, B0.rgb, t) / there.rgb;
    const float off = most(abs(log(by)));
    // (What the ground has in both is the ground's: paint, dirt.)
    const float k = saturate((off - 1.5 * max(loose, unlike(A0, B0)) - 0.15) / 0.15) * saturate(same / max(off, 1e-3) * 2.0 - 0.5);
    const float3 clear = lerp(float3(1.0, 1.0, 1.0), by * dot(there.rgb, 1.0) / dot(there.rgb * by, 1.0), stays.y); // (only its tint)
    const uint3 v = uint3(clamp(log2(lerp(clear, by, max(k, stays.x))), -3.5, 3.5) * 146.0 + 512.5);
    return v.r | v.g << 10 | v.b << 20;
}
float tint(float4 a) { return 8.0 * (a.b - a.r) / (dot(a.rgb, 1.0) + 66.0); }
float differ(float4 a, float4 b) { return most(abs(a.rgb - b.rgb) / (0.5 * (a.rgb + b.rgb) + 22.0)); }
// How much brighter or bluer a is than b.
float2 dusty(float4 a, float4 b)
{
    const float blue = tint(a) - tint(b);
    return float2(max(dot(a.rgb, 1.0) > dot(b.rgb, 1.0) ? differ(a, b) : 0.0, blue), blue);
}
// The tyre dust and the shadow of the car one drives stay with the car, and the road goes by under them, whatever the title's
// motion says. Road that is gone from the picture by B comes from A alone, and brought them along: streaks of dust, and a
// lighter piece in the shadow, with hard edges. (On what lies: a truck's side got red dots.) How much of what comes from A is that, x: in all its look, y: in its tint
// alone. This place looks alike in A and B, and what comes there is brighter or bluer all around, which paint is not.
float2 stays(float2 qA, float2 qB, float4 A0, float4 B0, float4 a_)
{
    const float2 edge = min(qB, float2(osz) - qB);
    const float leaves = saturate(1.0 - min(edge.x, edge.y) * 15.0 / float(osz.y));
    if (leaves <= 0.0 || min(a_.w, min(A0.w, B0.w)) < 0.2)
        return float2(0.0, 0.0);
    const float cool = abs(tint(A0) - tint(B0)), loose = 1.2 * max(differ(A0, B0), cool) + 0.1;
    const float2 by = dusty(a_, B0);
    if (by.x < loose && by.y < cool + 0.03)
        return float2(0.0, 0.0);
    float2 least = by;
    [unroll] for (int k = 0; k < 4; ++k)
        least = min(least, dusty(light(0u, qA + float2(k < 2 ? k * 48 - 24 : 0, k < 2 ? 0 : k * 48 - 120)), B0));
    // (Lit road between two shadows goes by. It is much brighter than dust in a shadow, and B has it no more at its place.)
    const float4 b_ = light(1u, qA);
    const float off = differ(a_, B0);
    const float all_ = saturate((least.x - loose) / 0.1) * (b_.w >= 0.2 && dusty(b_, B0).x > 0.5 * by.x ? 1.0 : saturate(5.0 - 10.0 * off));
    const float its = b_.w < 0.2 ? 0.0 : saturate((least.y - cool - 0.3 * abs(tint(a_) - tint(b_)) - 0.03) / 0.06) * saturate(4.5 - 10.0 * off);
    return float2(all_, its) * leaves;
}
// How badly A and B agree around a place, were it `rz` deep: whatever the light, 24 x 24 pixels.
float apart(float2 u, float rz, float2 sc, float2 scA)
{
    const float2 a = by_camera(cam, u, rz, rsz, rszA).xy * scA, b = by_camera(camAt, u, rz, rsz, rsz).xy * sc;
    if (any(min(a, b) < 12.0) || any(max(a, b) > float2(osz) - 12.0))
        return 1e3;
    if (min(a.y - float(barA()), b.y - float(barB())) < 12.0 || max(a.y + float(barA()), b.y + float(barB())) > float(osz.y) - 12.0)
        return 1e3;
    float d[16], mean = 0.0;
    [unroll] for (int k = 0; k < 16; ++k)
    {
        const float2 by = float2(k % 4, k / 4) * 6.0 - 9.0;
        d[k] = dot(bilinear(frameA, barA(), a + by).rgb - bilinear(frameB, barB(), b + by).rgb, float3(0.3, 0.59, 0.11));
        mean += d[k] / 16.0;
    }
    float off = 0.0;
    [unroll] for (int i = 0; i < 16; ++i)
        off += abs(d[i] - mean) / 16.0;
    return off;
}
// Dirt on a window: the title's depth and motion are those of the room behind it, and the dirt slid about on the glass. The
// pane is as deep as its frame, to the left and right or above and below, and even between (as 1 / z is over anything
// flat). It is taken where the frames agree clearly better on that than on the room. 0: none.
float pane_at(float2 u, float2 sc, float2 scA)
{
    const float4 v = lvl[0][clamp(int2(u), int2(0, 0), int2(rsz) - 1)];
    if (v.w >= 0.0 || v.z <= 0.0 || meters(v.z) > 60.0)
        return 0.0;
    const float unit = max(float(rsz.x) / 240.0, 4.0);
    const float2 room = by_camera(cam, u, v.z, rsz, rszA).xy - by_camera(camAt, u, v.z, rsz, rsz).xy;
    float found = 0.0, least = 1e3;
    [loop] for (int way = 0; way < 2; ++way)
    {
        float2 z = float2(0.0, 0.0), far_ = float2(1.0, 1.0);
        [loop] for (int e = 1; e < 36; e += e < 5 ? 1 : 2)
        {
            const float2 by = float(e) * unit * (way == 0 ? float2(1.0, 0.0) : float2(0.0, 1.0));
            const int2 n0 = int2(u - by), n1 = int2(u + by), last = int2(rsz) - 1;
            const float4 v0 = lvl[0][max(n0, 0)], v1 = lvl[0][min(n1, last)];
            const bool2 nearer = bool2(all(n0 >= 0) && v0.w < 0.0, all(n1 <= last) && v1.w < 0.0) && float2(v0.z, v1.z) > z * 1.02;
            z = nearer ? float2(v0.z, v1.z) : z;
            far_ = nearer ? float2(e, e) : far_;
        }
        const float zg = lerp(z.x, z.y, far_.x / (far_.x + far_.y));
        if (min(z.x, z.y) < 0.6 * max(z.x, z.y) || min(z.x, z.y) <= v.z * 1.08)
            continue;
        // (No farther off than that it does not show.)
        if (length(by_camera(cam, u, zg, rsz, rszA).xy - by_camera(camAt, u, zg, rsz, rsz).xy - room) < 1.0)
            continue;
        if (least == 1e3)
            least = apart(u, v.z, sc, scA);
        const float off = apart(u, zg, sc, scA);
        if (found == 0.0 ? off < min(least * 0.8, least - 0.6) : off < least)
        {
            found = zg;
            least = off;
        }
    }
    return found;
}
[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID)
{
    if (any(id.xy * 8u >= osz))
        return;
    uint2 out_ = uint2(0u, 0u);
    [branch] if (on_water() && all((id.xy & 1u) == 0u) && camera_told())
    {
        bool hull = false;
        [loop] for (int e = 0; e < 4 && !hull; ++e)
            hull = hull_above((float2(id.xy * 8u) + float2(e & 1, e >> 1) * 15.0 + 0.5) * float2(rsz) / float2(osz)).z > 0.0;
        [branch] if (hull)
        {
            keys[brighter(id.xy)] = 0xC0000000u;
            keys[brighter(id.xy) + 1u] = 0u;
            return;
        }
    }
    [branch] if ((flags & F_PANES) != 0u && all((id.xy & 1u) == 0u) && camera_told()) // (of each four blocks for all)
    {
        const float zg = pane_at((float2(id.xy * 8u) + 8.0) * float2(rsz) / float2(osz), float2(osz) / float2(rsz), float2(osz) / float2(rszA));
        [branch] if (zg > 0.0)
        {
            keys[brighter(id.xy)] = asuint(zg) | 0x80000000u;
            keys[brighter(id.xy) + 1u] = 0u;
            return;
        }
    }
    // (None that high up is asked for, nor is it for the one below it.)
    if (float(id.y) * 8.0 + 16.0 < 0.28 * float(osz.y))
    {
        keys[brighter(id.xy)] = 0u;
        keys[brighter(id.xy) + 1u] = 0u;
        return;
    }
    const float2 sc = float2(osz) / float2(rsz), scA = float2(osz) / float2(rszA);
    // Whether some pixel of these four blocks is beside what moves by itself in A (`by_mover`), and the camera in no hard turn.
    bool beside = false;
    [branch] if ((flags & F_ROAD) != 0u && all((id.xy & 1u) == 0u) && camera_told() && drives())
    {
        // (One search for the four, from the first that is road; then whether they look alike in any of them: no line there.)
        bool near_ = false;
        [loop] for (int e = 0; e < 4 && !beside; ++e)
        {
            const float2 here = (float2(id.xy * 8u) + float2(e & 1, e >> 1) * 15.0 + 0.5) / sc;
            const float4 v = lvl[0][clamp(int2(here), int2(0, 0), int2(rsz) - 1)];
            const float zP = meters(v.z);
            if (v.w >= 0.0 || v.z <= 0.0 || zP >= 40.0 || here.y <= 0.3 * float(rsz.y))
                continue;
            const float3 a = by_camera(cam, here, v.z, rsz, rszA);
            if (any(a.xy < 0.0) || any(a.xy >= float2(rszA)) || length(a.xy * float(rsz.y) / float(rszA.y) - here) < float(rsz.y) / 90.0)
                continue;
            [branch] if (!near_)
                near_ = by_mover(a.xy, zP * a.z * 0.9 - 0.05, 3) > 0.0;
            if (!near_)
                break;
            beside = differ(light(0u, a.xy * scA), light(1u, here * sc)) > 0.1 && length(by_camera(camAt, here, 0.0, rsz, rsz).xy - here) < 0.1 * (1.0 - t) * float(rsz.x);
        }
    }
    // Whether these four blocks are ground above or below such a gap (`at_gap`), and look another way as they are in B.
    bool whole_ = false, other = false;
    [branch] if ((flags & F_ROAD) != 0u && all((id.xy & 1u) == 0u) && id.y * 16u > osz.y && camera_told() && drives())
    {
        float2 mid = (float2(id.xy * 8u) + 8.0) / sc;
        float4 v = lvl[0][clamp(int2(mid), int2(0, 0), int2(rsz) - 1)];
        [branch] if (v.w > 0.0) // (the car's own: below it)
        {
            mid.y = min(mid.y + 7.0 / sc.y, float(rsz.y) - 1.0);
            v = lvl[0][int2(mid)];
        }
        [branch] if (length(by_camera(camAt, mid, 0.0, rsz, rsz).xy - mid) >= 0.1 * (1.0 - t) * float(rsz.x)) {}
        else [branch] if (keys[uint(mid.y) * rsz.x + uint(mid.x)] == 0u)
            whole_ = other = in_gap(mid);
        else [branch] if (v.w < 0.0 && v.z > 0.0 && meters(v.z) < 12.0)
        {
            const float2 a = by_camera(cam, mid, v.z, rsz, rszA).xy, b = by_camera(camAt, mid, v.z, rsz, rsz).xy;
            const bool inB = all(b >= 0.0) && all(b < float2(rsz));
            const float2 go = (b - mid) * (inB ? 1.0 : -1.0);
            [branch] if (length(go) > float(rsz.y) / 24.0)
            {
                float2 edge = mid;
                whole_ = at_gap(mid, go, edge);
                // (Only where the ground does not go on into the gap, that is as in B, there or some way beside it: else a line that
                // was whole was broken by it. By this place alone it was in strips.)
                [loop] for (int c_ = 0; c_ < 5 && whole_ && !other; ++c_)
                {
                    const float2 u = clamp(edge + float2(float(c_ - 2) * float(rsz.y) / 12.0, 0.0), 0.0, float2(rsz) - 1.0);
                    const float4 e_ = lvl[0][int2(u)];
                    [branch] if (e_.w < 0.0 && e_.z > 0.0 && keys[uint(u.y) * rsz.x + uint(u.x)] != 0u)
                        other = differ(inB ? light(1u, by_camera(camAt, u, e_.z, rsz, rsz).xy * sc) : light(0u, by_camera(cam, u, e_.z, rsz, rszA).xy * scA), light(1u, u * sc)) > 0.15;
                }
            }
        }
    }
    [loop] for (int k = 0; k < 5 && all(out_ == 0u) && camera_told(); ++k)
    {
        const float2 c = float2(id.xy * 8u) + (k == 0 ? float2(4.0, 4.0) : float2(k & 1, (k - 1) >> 1) * 6.0 + 1.0), here = c / sc;
        const int2 r = clamp(int2(here), int2(0, 0), int2(rsz) - 1);
        const float4 v = lvl[0][r];
        const float zP = meters(v.z);
        if (v.w >= 0.0 || v.z <= 0.0 || zP > 45.0 || here.y < 0.28 * float(rsz.y))
            continue;
        const float2 deep = float2(meters(rzA(texA(c / scA))), meters(rzB(texB(here))));
        if (any(abs(deep - zP) >= 0.25 * zP + 0.1))
            continue;
        const float3 a = by_camera(cam, here, v.z, rsz, rszA), b = by_camera(camAt, here, v.z, rsz, rsz);
        const bool inA = all(a.xy >= 0.0) && all(a.xy < float2(rszA)), inB = all(b.xy >= 0.0) && all(b.xy < float2(rsz));
        const float2 qA = a.xy * scA, qB = b.xy * sc;
        const float4 A0 = light(0u, c), B0 = light(1u, c), a_ = light(0u, qA), b_ = light(1u, qB);
        const bool seen = inA && inB && abs(meters(rzA(texA(a.xy))) - zP * a.z) < 0.1 * zP * a.z && abs(meters(rzB(texB(b.xy))) - zP * b.z) < 0.1 * zP * b.z;
        const float same = seen ? unlike(a_, b_) : 1e3;
        // Where the shadow of a mover falls between the frames both see the road beside it in the sun, and look alike. It is
        // taken for one only where B's own piece of road under it was in the sun in A: a tree's shadow or paint was not.
        bool cast = false;
#if !HDR && !defined(LENS)
        const float sun = min(a_.r, b_.r), dark = max(A0.r, B0.r);
        const float warm = min(a_.r - a_.b, b_.r - b_.b), cool = max(A0.r - A0.b, B0.r - B0.b);
        [branch] if ((flags & F_ROAD) != 0u && seen && sun > dark + 60.0 && warm > 30.0 && cool < 4.0)
        {
            const float4 road = dil[clamp(texB(here), int2(0, 0), int2(rsz) - 1)];
            const float2 then = (here + road.xy) * scA;
            [branch] if (road.w < 0.0 && all(then >= 0.0) && all(then < float2(osz)) && dot(road.xy, road.xy) > 256.0)
            {
                const uint old = keys[bright(uint2(then / 8.0))];
                const float red = float(old & 1023u) * 0.25 + 2.0, blue = float((old >> 20) & 1023u) * 0.25 + 2.0;
                cast = (old >> 30) != 0u && red > B0.r + 60.0 && red - blue > 20.0;
            }
        }
#endif
        [branch] if (cast)
        {
            const float4 target = lerp(A0, B0, t);
            out_.x = brighter_by(a_, 0.0, target, target, 1e3, float2(0.0, 0.0));
            out_.y = brighter_by(b_, 0.0, target, target, 1e3, float2(0.0, 0.0));
        }
        else
        {
            if (inA)
                out_.x = brighter_by(a_, unlike(a_, light(1u, qA)), A0, B0, same, (flags & F_ROAD) != 0u && !by_depth() && lies(a.xy) ? stays(qA, qB, A0, B0, a_) : float2(0.0, 0.0));
            if (inB)
                out_.y = brighter_by(b_, unlike(b_, light(0u, qB)), A0, B0, same, float2(0.0, 0.0));
        }
    }
    keys[brighter(id.xy)] = out_.x | (beside ? 0x40000000u : 0u);
    keys[brighter(id.xy) + 1u] = out_.y | (whole_ && other ? 0x40000000u : 0u); // (`whole`)
}
#elif defined(PLAYER)
// In a flick the player is as in the frame nearer in time, except where something nearer stands in front, or the
// interface is over them. (A pass of its own, after the picture is made: in the others it slowed every picture down.)
[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID)
{
    if (any(id.xy >= osz) || !by_depth() || any(rsz != rszA))
        return;
    const int2 p = int2(id.xy);
    if (barred(max(barA(), barB()), p.y))
        return;
    const float2 u = (float2(p) + 0.5) * float2(rsz) / float2(osz);
    const int2 r = clamp(int2(u), int2(0, 0), int2(rsz) - 1), q = clamp(t < 0.5 ? texA(u) : texB(u), int2(0, 0), int2(rsz) - 1);
    if ((uint(dil[q].z) & (t < 0.5 ? 1u : 2u)) == 0u || keys[uint(r.y) * rsz.x + uint(r.x)] != 0u && lvl[0][r].z > (t < 0.5 ? rzA(q) : rzB(q)))
        return;
    const float4 b = frameB.Load(int3(p, 0));
    const float3 adds = abs(enc(shown.Load(int3(p, 0))).rgb - enc(b).rgb);
    if ((flags & F_BARE) != 0u && max(adds.r, max(adds.g, adds.b)) > 1.0)
        return;
    put(p, t < 0.5 ? frameA.Load(int3(p, 0)) : b);
}
#else
#ifdef REST
// Whether the four blocks of this one are of the ground right behind the car, that is as in B (PASS 10, `at_gap`).
bool whole(uint2 block) { return (keys[brighter(min(block / 2u, (osz + 7u) / 16u - 1u) * 2u) + 1u] >> 30 & 1u) != 0u; }
// Behind the car one drives the ground is as in B, not a piece of each (`at_gap`): whether this pixel is of it, and then it is done.
bool as_in_b(int2 p)
{
    const float2 here = (float2(p) + 0.5) / (float2(osz) / float2(rsz));
    const int2 r = clamp(int2(here), int2(0, 0), int2(rsz) - 1);
    const float4 v = lvl[0][r];
    const bool none = keys[uint(r.y) * rsz.x + uint(r.x)] == 0u;
    [branch] if (barred(barB(), p.y) || !none && (v.w >= 0.0 || v.z <= 0.0))
        return false;
    // (Even across the blocks, over three each way: their steps make a straight edge.)
    const float2 g = (float2(p) + 0.5) / 16.0, f = frac(g);
    const int2 most_ = int2((osz + 7u) / 16u) - 1;
    const float2 w[3] = { 0.5 * (1.0 - f) * (1.0 - f), 0.75 - (f - 0.5) * (f - 0.5), 0.5 * f * f };
    float a = 0.0;
    [unroll] for (int k = 0; k < 9; ++k)
        a += float(keys[brighter(uint2(clamp(int2(g) + int2(k % 3, k / 3) - 1, int2(0, 0), most_)) * 2u) + 1u] >> 30 & 1u) * w[k % 3].x * w[k / 3].y;
    const float z = none ? 0.0 : meters(v.z), zB = meters(rzB(texB(here)));
    const bool is = a > 0.6 && stands_in_b(here) && zB < 12.0 && (none || abs(zB - z) < 0.25 * z + 0.1) && lies(here);
    [branch] if (is)
        outImg[p] = shown.Load(int3(p, 0));
    return is;
}
#endif
#ifdef REST
void finish(int2 p, float3 c, float4 b0)
{
    // The interface over it, unmoved: where the picture with it is clearly another than the one without, that picture;
    // where it is a trace (a letter's soft edge), what it adds here goes over the generated scene.
    if ((flags & F_BARE) != 0u)
    {
        const float4 own = shown.Load(int3(p, 0));
        const float3 adds = enc(own).rgb - b0.rgb;
        const float there = saturate(max(abs(adds.r), max(abs(adds.g), abs(adds.b))) / 4.0);
        if (there >= 1.0)
        {
            outImg[p] = own;
            return;
        }
        c = lerp(c + adds, enc(own).rgb, there);
    }
    put(p, out_of(c, b0.a));
}
#endif
// False: it needs more work than most, and REST makes it.
#ifdef REST
static float3 made_ = 0.0; // (what `made` ends with here: `main` puts it)
static bool ended = false;
#endif
bool made(int2 p)
{
    // The bars are those of the title's newer picture, as its interface over it is.
    if (barred(barB(), p.y))
    {
        outImg[p] = shown.Load(int3(p, 0));
        return true;
    }
    // (After a turn so hard that the frames have nothing in common any picture between them is a flash of pieces.)
    if ((flags & F_SHOW_B) != 0u || (flags & F_CAMERA) != 0u && camera_mode == 2u)
    {
        outImg[p] = shown.Load(int3(p, 0)); // (without F_BARE that is frame B)
        return true;
    }
    const float2 sc = float2(osz) / float2(rsz);
    const float2 scA = float2(osz) / float2(rszA);
#ifdef LENS
    // What the scope itself is stays where it is: its tube and all around it, and its cross; in a flick everything does.
    [branch] if (lens > 1.05)
    {
        const float4 b = frameB.Load(int3(p, 0)), a = barred(barA(), p.y) ? b : frameA.Load(int3(p, 0)), own = shown.Load(int3(p, 0));
        const bool flick = length(mB(int2(rsz / 2u))) > 0.15 * float(rsz.x);
        const float3 ea = enc(a).rgb, eb = enc(b).rgb, off = abs(ea - eb), top = max(ea, eb);
        if (flick || length(float2(p) + 0.5 - 0.5 * float2(osz)) > 0.63 * float(osz.y) || max(top.r, max(top.g, top.b)) < 32.0)
        {
            const float alike = flick ? 0.0 : 1.0 - smoothstep(24.0, 72.0, max(off.r, max(off.g, off.b)));
            put(p, ((flags & F_CROSS) != 0u ? float4(b.rgb, own.a) : own) + float4((a - b).rgb, 0.0) * ((1.0 - t) * alike));
            return true;
        }
    }
#endif
    int2 r = clamp(int2((float2(p) + 0.5) / sc), int2(0, 0), int2(rsz) - 1);
    float4 v = lvl[0][r];
    // The nearer pose in time, except where something nearer stands in front.
#ifndef REST
    if (keys[uint(r.y) * rsz.x + uint(r.x)] == 0u)
        return false;
#endif
    // A crack in a thing that moves, whose texels came apart: of two opposite ones beside it that are clearly nearer, one.
    // (The keys' upper bits are the depth: nearly everywhere nothing beside it is nearer, and that is all there is to ask.)
    const uint own_key = keys[uint(r.y) * rsz.x + uint(r.x)];
    const bool hard = own_key == 0u || length(v.xy) > 0.08 * float(rsz.x);
    bool nearer_ = own_key == 0u;
    [branch] if (camera_told() && v.w <= 0.0 && !nearer_)
    {
        const uint c_ = uint(clamp(r.y, 1, int(rsz.y) - 2)) * rsz.x + uint(clamp(r.x, 1, int(rsz.x) - 2));
        const uint4 row = uint4(keys[c_ - 1u], keys[c_ - rsz.x], keys[c_ - rsz.x - 1u], keys[c_ + rsz.x - 1u]), row2 = uint4(keys[c_ + 1u], keys[c_ + rsz.x], keys[c_ + rsz.x + 1u], keys[c_ - rsz.x + 1u]);
        nearer_ = any(min(row, row2) >> 22 > own_key >> 22);
    }
    [branch] if (camera_told() && (v.w <= 0.0 || own_key == 0u) && (nearer_ || hard))
    {
        const float far_ = own_key == 0u ? 1e5 : meters(v.z);
        const int2 r0 = r;
        bool found = false;
        [loop] for (int e = 0; e < 4 && !found && nearer_; ++e)
        {
            const int2 d = e == 0 ? int2(1, 0) : e == 1 ? int2(0, 1) : e == 2 ? int2(1, 1) : int2(1, -1);
            const int2 a = clamp(r0 - d, int2(0, 0), int2(rsz) - 1), b = clamp(r0 + d, int2(0, 0), int2(rsz) - 1);
            const float4 va = lvl[0][a];
            // (Or in what stands still and only A shows, that has come nearer since: a wall one goes along.)
            if (va.w <= 0.0 && va.w != -FROM_A)
                continue;
            const float4 vb = lvl[0][b];
            if (keys[uint(a.y) * rsz.x + uint(a.x)] != 0u && keys[uint(b.y) * rsz.x + uint(b.x)] != 0u && (va.w > 0.0 ? vb.w > 0.0 : vb.w == va.w)
                && max(meters(va.z), meters(vb.z)) < far_ * (abs(meters(va.z) - meters(vb.z)) < 0.02 * meters(va.z) ? 0.97 : 0.8) && abs(meters(va.z) - meters(vb.z)) < 0.1 * meters(va.z))
            {
                found = true;
                r = vb.w == FROM_A ? a : b;
                v = lvl[0][r];
            }
        }
        // In a hard turn it comes apart by more: what is this far apart here and was next to each other in B.
        [branch] if (!found && (far_ == 1e5 || length(v.xy) > 0.08 * float(rsz.x)))
            [loop] for (int w = 0; w < 4 && !found; ++w)
            {
                // (By the keys first, four at once: hardly ever is any of them that much nearer.)
                const int wide = w == 0 ? 2 : w == 1 ? 3 : w == 2 ? 5 : 8;
                const int2 lo = max(r0 - wide, 0), hi = min(r0 + wide, int2(rsz) - 1);
                const uint4 there = uint4(keys[uint(r0.y) * rsz.x + uint(lo.x)], keys[uint(lo.y) * rsz.x + uint(r0.x)], keys[uint(lo.y) * rsz.x + uint(lo.x)], keys[uint(hi.y) * rsz.x + uint(lo.x)]);
                const bool4 may = there >> 22 > (own_key == 0u ? 0u : (own_key >> 22) + 3u);
                [branch] if (any(may))
                    [loop] for (int n = 0; n < 4 && !found; ++n)
                    {
                        const int2 d = (n == 0 ? int2(1, 0) : n == 1 ? int2(0, 1) : n == 2 ? int2(1, 1) : int2(1, -1)) * wide;
                        const int2 a = clamp(r0 - d, int2(0, 0), int2(rsz) - 1), b = clamp(r0 + d, int2(0, 0), int2(rsz) - 1);
                        const uint ka = there[n], kb = keys[uint(b.y) * rsz.x + uint(b.x)];
                        if (!may[n] || kb == 0u)
                            continue;
                        const int2 was = ((int2(kb & 255u, kb >> 8 & 255u) - int2(ka & 255u, ka >> 8 & 255u) + 128) & 255) - 128;
                        if (float(max(abs(was.x), abs(was.y))) > 1.5 * float(wide))
                            continue;
                        const float4 va = lvl[0][a], vb = lvl[0][b];
                        if (va.w > 0.0 && vb.w > 0.0 && va.w != FROM_A && vb.w != FROM_A && max(meters(va.z), meters(vb.z)) < far_ * 0.9 && abs(meters(va.z) - meters(vb.z)) < 0.1 * meters(va.z))
                        {
                            found = true;
                            r = a;
                            v = va;
                        }
                    }
            }
    }
    // no motion found at any pyramid level (a band wider than the coarsest cell where the scene enters the frame while
    // turning): B's own motion here
    const bool nowhere = v.w == 0.0;
    if (nowhere)
        v = float4(mB(texB(float2(r) + 0.5)), rzB(texB(float2(r) + 0.5)), 1.0);
    // Leaves come apart as they pass, and what is far behind shone through as dots of sky: between two that stand still and
    // are much nearer it is as they are. (By the keys first, whose upper bits are the depth. Empty gaps, that only the pass
    // with REST makes, may be wider.)
    const uint key_ = keys[uint(r.y) * rsz.x + uint(r.x)] >> 22;
#ifndef REST
    if (key_ == 0u)
        return false;
#endif
    const uint i_k = uint(clamp(r.y, 1, int(rsz.y) - 2)) * rsz.x + uint(clamp(r.x, 1, int(rsz.x) - 2));
    [branch] if (camera_told() && (key_ == 0u || max(max(keys[i_k - 1u], keys[i_k + 1u]), max(keys[i_k - rsz.x], keys[i_k + rsz.x])) >> 22 > key_ + 2u))
    {
        const int2 r0 = r;
        const float zv = v.z <= 0.0 || key_ == 0u ? 1e30 : meters(v.z);
        bool found = false;
        // (How far to each side.)
#ifdef REST
        const int LO[12] = { 1, 1, 2, 2, 1, 3, 2, 3, 3, 4, 5, 6 }, HI[12] = { 1, 2, 1, 2, 3, 1, 3, 2, 3, 4, 5, 6 };
        [loop] for (int e = 0; e < (key_ == 0u ? 24 : 6) && !found; ++e)
#else
        const int LO[3] = { 1, 1, 2 }, HI[3] = { 1, 2, 1 };
        for (int e = 0; e < 6 && !found; ++e)
#endif
        {
            const int2 d = (e & 1) == 0 ? int2(1, 0) : int2(0, 1);
            const int2 a = clamp(r0 - d * LO[e >> 1], int2(0, 0), int2(rsz) - 1), b = clamp(r0 + d * HI[e >> 1], int2(0, 0), int2(rsz) - 1);
            const float4 va = lvl[0][a], vb = lvl[0][b];
            const float za = meters(va.z), zb = meters(vb.z);
            if (va.w < 0.0 && vb.w < 0.0 && va.z > 0.0 && vb.z > 0.0 && max(za, zb) < zv * 0.97 && abs(za - zb) < 0.3 * za
                && keys[uint(a.y) * rsz.x + uint(a.x)] != 0u && keys[uint(b.y) * rsz.x + uint(b.x)] != 0u)
            {
                found = true;
                r = a;
                v = va;
            }
        }
    }
    const bool still = v.w < 0.0;
    bool none = keys[uint(r.y) * rsz.x + uint(r.x)] == 0u;
#ifdef REST
    [branch] if (none && v.w == FROM_A && abs(v.x) > abs(v.y) && camera_told() && !by_depth() && cam[2].z * min(nearp, farp) > 0.25)
    {
        // Only as it goes by sideways. A wake moving down the picture has such gaps too.
        // A wheel turns and the title sees through the glass. Where both sides of a gap went out of B with the car,
        // its motion there is between theirs. Use the nearer pair.
        float span = 1e5;
        [loop] for (int axis = 0; axis < 2; ++axis)
        {
            const int2 d = axis == 0 ? int2(0, 1) : int2(1, 0);
            float4 a = 0.0, b = 0.0;
            int lo = 0, hi = 0;
            [loop] for (int k = 1; k <= 0.1 * float(rsz.y) && k < span; k += 1 + k / 3)
            {
                int2 l = r - k * d, h = r + k * d;
                if (lo == 0 && all(l >= 0) && keys[uint(l.y) * rsz.x + uint(l.x)] != 0u)
                {
                    a = lvl[0][l];
                    lo = k;
                }
                if (hi == 0 && all(h < int2(rsz)) && keys[uint(h.y) * rsz.x + uint(h.x)] != 0u)
                {
                    b = lvl[0][h];
                    hi = k;
                }
                if (lo != 0 && hi != 0 || lo != 0 && a.w != FROM_A || hi != 0 && b.w != FROM_A)
                    break;
            }
            if (a.w == FROM_A && b.w == FROM_A && min(a.z, b.z) > 0.55 * max(a.z, b.z)
                && min(length(a.xy), length(b.xy)) > 0.035 * float(rsz.x) && dot(a.xy, b.xy) > 0.88 * length(a.xy) * length(b.xy)
                && float(lo + hi) < span)
            {
                span = float(lo + hi);
                v = lerp(a, b, float(lo) / span);
                none = false;
            }
        }
    }
#endif
#ifndef REST
    // (None never, but it keeps all that is for gaps out of this pass. Beside a mover: see `beside`; a `return` of its own
    // slowed every pixel down.)
    if (none)
        return false;
#endif
    // (told: only A may have it, and the camera says where.)
    const bool told = !none && abs(v.w) == FROM_A, hole = none || told;
    const float2 here = (float2(p) + 0.5) / sc;
    const bool knows = camera_told();
    // A gap because B's part has left the frame, not because something covers it (at speed: a line and a box along the
    // bottom and right): B's own motion continued past the frame edge, followed back to the last place inside the frame.
    bool offB = false;
    if (hole && !told && (flags & F_NOCORE) == 0u && !knows)
    {
        float2 M = v.xy;
        const float2 pr = (float2(p) + 0.5) / sc, rlim = float2(rsz);
        for (int it = 0; it < 4 && !offB; ++it)
        {
            const float2 d = (1.0 - t) * M;
            float2 q = pr - d;
            const bool out_ = !(all(q >= float2(0.0, 0.0)) && all(q < rlim));
            if (out_)
            {
                float s = 1.0;
                if (q.x < 0.5)
                    s = min(s, (pr.x - 0.5) / max(d.x, 1e-3));
                if (q.x > rlim.x - 0.5)
                    s = min(s, (pr.x - (rlim.x - 0.5)) / min(d.x, -1e-3));
                if (q.y < 0.5)
                    s = min(s, (pr.y - 0.5) / max(d.y, 1e-3));
                if (q.y > rlim.y - 0.5)
                    s = min(s, (pr.y - (rlim.y - 0.5)) / min(d.y, -1e-3));
                q = pr - max(s, 0.0) * d;
            }
            const int2 iq = clamp(texB(q), int2(0, 0), int2(rsz) - 1);
            const float2 n = mB(iq);
            if (out_ && length(n - M) < 0.25 * length(M) + 2.0)
            {
                offB = true;
                v.xyz = float3(n, rzB(iq));
            }
            M = n;
        }
    }
    // A gap (nothing of B lands here: it was hidden in B, so it is background). The pyramid's fill often hands it the
    // motion of the object that left, a block-shaped ghost beside the character on camera turns. Candidates: that fill,
    // then A's own motion followed to this place; a candidate is valid when A, where it lands, moves the way it
    // assumes; of the valid ones the farthest wins.
    if (hole && !told && !offB && (flags & F_NOGAP) == 0u && !(knows && v.w < 0.0))
    {
        float2 cm = v.xy;
        float3 best = v.xyz, near_ = v.xyz;
        float best_z = -1.0, near_r = 1e30;
        for (int it = 0; it < 5; ++it)
        {
            const float2 q = ((float2(p) + 0.5) / sc + t * cm) * (sc / scA);
            const bool in_ = all(q >= float2(0.0, 0.0)) && all(q < float2(rszA));
            const int2 iq = clamp(texA(q), int2(0, 0), int2(rszA) - 1);
            const float2 am = mA(iq);
            const float ad = rzA(iq);
            const bool still_ = !knows || stands(q, ad); // (what moves by itself is what left the gap)
            const float rr = length(am - cm);
            if (in_ && still_ && rr < near_r)
            {
                near_r = rr;
                near_ = float3(cm, ad);
            }
            if (in_ && still_ && rr < max(2.0, 0.25 * length(cm)) && meters(ad) > best_z)
            {
                best_z = meters(ad);
                best = float3(cm, ad);
            }
            cm = am;
        }
        v.xyz = best_z >= 0.0 ? best : near_;
    }
    // What stands still left and right of a gap: how deep the gap is (even across anything flat), and what fills it where
    // neither frame has it.
    float2 at[2] = { here, here };
    float z[2] = { -1.0, -1.0 }, far_[2] = { 1.0, 1.0 }, behind = 0.0, ground = -1.0;
    [branch] if (none && knows)
    {
        const float unit = max(float(rsz.x) / 640.0, 1.0);
        // (Behind what hides it: that may stand still too.)
        const float2 a = by_camera(cam, here, v.z, rsz, rszA).xy, b = by_camera(camAt, here, v.z, rsz, rsz).xy;
        const bool ia = all(a >= 0.0) && all(a < float2(rszA)), ib = all(b >= 0.0) && all(b < float2(rsz));
        behind = ia || ib ? min(ia ? from_there(cam, here, meters(rzA(texA(a))) * 1.2 + 0.1, rszA) : 1e5, ib ? from_there(camAt, here, meters(rzB(texB(b))) * 1.2 + 0.1, rsz) : 1e5) : 0.0;
        // (Both ways at once, and no farther than some times the nearer: what is that much farther hardly counts.)
        int most_e = 96;
        [loop] for (int e = 1; e <= most_e && any(float2(z[0], z[1]) < 0.0); e += e < 24 ? 1 : 3)
            [unroll] for (int side = 0; side < 2; ++side)
                [branch] if (z[side] < 0.0)
                {
                    const float way = float(e) * unit;
                    float2 to = here + float2(side == 0 ? -way : way, 0.0);
                    float zt = bare_at(to, behind);
                    far_[side] = way;
                    at[side] = to;
                    [branch] if (zt >= 0.0)
                    {
                        // (a bit past the outline: beside it the color is mixed; a lone one is the soft edge of what hid the rest)
                        // (Its very edge: found in steps, what is mirrored there jumped from pixel to pixel, dots in leaves.)
                        const float2 back = float2(side == 0 ? 1.0 : -1.0, 0.0);
                        [loop] for (int n = 1; n < int(unit) && bare_at(to + back, behind) >= 0.0; ++n)
                            to += back;
                        const float2 past = to + float2(side == 0 ? -2.0 : 2.0, 0.0);
                        zt = bare_at(past, behind);
                        at[side] = past;
                        z[side] = zt;
                        if (zt >= 0.0)
                            most_e = min(most_e, e * 4 + 8);
                    }
                }
        const float2 deep_ = float2(z[0] >= 0.0 ? meters(z[0]) : 0.0, z[1] >= 0.0 ? meters(z[1]) : 0.0);
        const bool flat_ = min(deep_.x, deep_.y) > max(deep_.x, deep_.y) * 0.5;
        ground = any(deep_ > 0.0) ? flat_ ? lerp(z[0], z[1], far_[0] / (far_[0] + far_[1])) : deep_.x > deep_.y ? z[0] : z[1] : -1.0;
        if ((nowhere || still) && ground >= 0.0)
        {
            v.z = ground;
            v.w = -1.0;
        }
    }
    const float2 c = float2(p) + 0.5;
    const float s = hole && !told ? t : along(k_of(v));
    float2 qA = c + s * v.xy * sc, qB = c - (1.0 - s) * v.xy * sc;
    // What stands still in the world has an exact place in both, by the camera and its depth.
    const bool exact = v.w < 0.0 && (knows || !hole);
#ifndef REST
    [branch] if (v.w == -FROM_A && knows && meters(v.z) < 12.0)
        if (keys[uint(r.y) * rsz.x + uint(max(r.x - 3, 0))] == 0u || keys[uint(r.y) * rsz.x + uint(min(r.x + 3, int(rsz.x) - 1))] == 0u)
            return false;
    [branch] if (pane_here && exact && knows && pane(float2(p) + 0.5) > v.z * 1.04)
        return false;
#endif
    const float zP = meters(v.z), mid = (1.0 - t) * k_of(v) + t;
    float zinA = zP * k_of(v) / mid, zinB = zP / mid; // as far as it should be there
    if (exact)
    {
        const float3 a = by_camera(cam, here, v.z, rsz, rszA), b = by_camera(camAt, here, v.z, rsz, rsz);
        qA = a.xy * scA;
        qB = b.xy * sc;
        v.xy = (qA - qB) / sc;
        zinA = zP * a.z;
        zinB = zP * b.z;
    }
    // What moves by itself: the texel of B that came here, and where that was and is.
    const bool carry = !hole && !exact && knows && v.z > 0.0 && (flags & F_NOPATH) == 0u;
    // (No interface can be what looks the same here in both, and no shadow of the ground: by chance alone it does, and bits of
    // road and of the arm stood on the player as dots.)
    [branch] if (carry)
    {
        const uint key = keys[uint(r.y) * rsz.x + uint(r.x)];
        const int2 about = int2(floor(qB / sc + jit));
        const int2 o = about + ((int2(key & 255u, (key >> 8) & 255u) - about + 128) & 255) - 128;
        float4 ways[2][3];
        [unroll] for (int i = 0; i < 3; ++i)
            [unroll] for (int k = 0; k < 2; ++k)
            {
                const uint at = rsz.x * rsz.y + 1u + uint(k) * 12u + uint(i) * 4u;
                ways[k][i] = asfloat(uint4(keys[at], keys[at + 1u], keys[at + 2u], keys[at + 3u]));
            }
        float4 was = dil[clamp(o, int2(0, 0), int2(rsz) - 1)];
        const float2 u = float2(o) + 0.5 - jit;
        float4 to = kept(u, was.z, was.xy);
        [branch] if (!goes_along(ways[0], u, was))
            to = carried(ways[0], ways[1], u, was.z, was.xy, was.w);
        bent(u, was.xy, f32tof16(v.w) & 63u, to);
        const float2 uB = u + here - to.xy;
        v.xy = was.xy;
        qB = uB * sc;
        qA = (uB + was.xy) * sc;
        zinA = to.w;
        zinB = meters(was.z);
    }
    const float2 m = v.xy * sc;
    // (Goes clearly another way than what stands still there: the player, not a wave, of which both frames show the same piece
    // in another light and one alone was hard dark and bright pieces.)
    bool apart_ = false;
    [branch] if (carry)
    {
        const float own_ = length(by_camera(cam, here, v.z, rsz, rszA).xy - by_camera(camAt, here, v.z, rsz, rsz).xy - v.xy) * 1280.0 / float(rsz.x);
        apart_ = own_ > 1.5;
        [branch] if (apart_ && own_ < 6.0)
            apart_ = !on_water();
    }
    const bool own_look = apart_ && (flags & F_APART) != 0u;
    const float2 lim = float2(osz);
    const float2 loA = float2(0.0, barA()), hiA = lim - loA, loB = float2(0.0, barB()), hiB = lim - loB;
    // (What came from B's last row may land a trace past it: that is its edge, not outside. A stood in for it, with the car
    // before the road, a bright line behind it.)
    if (!hole && all(abs(qB - 0.5 * lim) < 0.5 * (hiB - loB) + 1.5))
        qB = clamp(qB, loB + 0.5, hiB - 0.5);
    const bool inA = all(qA >= loA) && all(qA < hiA);
    const bool inB = all(qB >= loB) && all(qB < hiB);
    bool visA = inA;
    float softA = 1.0; // A's share, lowered step by step as A's own motion disagrees (a hard switch showed as outlines)
    float2 mA_land = float2(1e4, 1e4); // A's own motion where the A sample lands (unknown: huge)
    const float zB = meters(rzB(texB(qB / sc)));
    // On that edge the picture can show the wire even where the depth says sky.
    const int2 ra = clamp(texA(qA / scA), int2(0, 0), int2(rszA) - 1);
    const float zA = meters(rzA(ra));
    bool fine = false;
    [branch] if (exact && !none && v.z > 0.0 && zinB >= 20.0 && (zB == 1e5 || zA == 1e5))
        fine = past_sky(here, qB / sc, by_camera(camAt, here, 0.0, rsz, rsz).xy, 1.0 - t);
    bool visB0 = inB && (!hole || told && v.w < 0.0 && zB > zinB * 0.9 - 0.05 && (zB < zinB * 1.2 + 0.5 || fine && zB == 1e5));
    // (A shoe is hardly nearer than the road under it: half of it stood there a second time, see-through.)
    [branch] if (told && visB0 && zB != 1e5)
        visB0 = stands_in_b(qB / sc);
    [branch] if (visA)
    {
        // is the point hidden in A by something nearer, or did A show something much farther there?
        mA_land = mA(ra);
        // the far limit grows with the motion: a road rushing at the camera is 2-3 m farther in A than in B
        const float far_k = (flags & F_NOCORE) == 0u ? length(m) / 150.0 : 0.0;
        visA = zA > zinA * (carry ? 0.985 : 0.95) - (carry ? 0.01 : 0.05) && (fine && zA == 1e5 || zA < zinA * (exact ? 1.2 : carry && visB0 ? 1.03 : 1.3 + far_k) + (exact ? 0.5 : carry && visB0 ? 0.03 : 1.0));
        // a car's bumper and the road under it are almost equally far: compare A's own motion there too
        // (Where nothing leads here only the ground does, and a car is no ground.)
        if (visA && none && exact && !stands(qA / scA, rzA(ra)))
            visA = false;
        if (visA && visB0 && exact)
        {
            // (By steps: waves go a pixel or two by themselves, about as much as that limit, and water was in pieces.)
            softA = stands(qA / scA, rzA(ra)) ? 1.0 : 1.0 - saturate(length(own_way_exact(qA / scA, rzA(ra))) / 3.0 - 0.7);
        }
        else if (visA && visB0)
        {
            const float lim_m = max(4.0, 0.6 * length(v.xy));
            softA = 1.0 - saturate((length(mA_land - v.xy) - lim_m) / (0.5 * lim_m));
            // Or it hardly goes by itself in the world (a wave): how it goes on the screen is the camera's doing, that goes ever faster
            // or slower. Water came from one frame here and from the other there, in hard dark and bright pieces.
            [branch] if (softA < 1.0 && knows && (flags & F_OLDER) != 0u && !by_depth() && rzA(ra) > 0.0)
            {
                const float2 wayB = by_camera(cam, here, v.z, rsz, rszA).xy - by_camera(camAt, here, v.z, rsz, rsz).xy - v.xy;
                softA = max(softA, 1.0 - saturate(length(own_way_exact(qA / scA, rzA(ra)) - wayB) / 4.0 - 1.0));
            }
        }
    }
    const float dA0 = rzA(texA((float2(p) + 0.5) / scA));
    bool visB = visB0;
    // (What stands still and A shows is hidden in B where something clearly nearer has come before it: a rod's colour stood as
    // specks beside it. Right behind it `near_edge` has it on both sides, and says nothing.)
    if (exact && knows && !hole && visA && softA > 0.99 && zB < 0.8 * zinB - 0.1)
        visB = false;
    // the character's outline as a hairline in the sky on both sides on camera turns: one sample lands right beside
    // the character in its frame and carries the soft edge; the other frame has a clean sample: use that one alone
    float2 awayA = float2(0.0, 0.0), awayB = awayA;
    if ((visA || visB) && (flags & F_NOFRINGE) == 0u)
    {
        float3 byA = float3(0.0, 0.0, 0.0), byB = byA;
        // (The sleeve is hardly nearer than the bag behind it: its rim stood on the bag as a dotted line.)
        const bool both_ = visA && visB;
        [branch] if (visA)
            byA = near_edge(true, texA(qA / scA), zinA, told || !visB0 || exact, apart_ && both_);
        [branch] if (visB)
            byB = near_edge(false, texB(qB / sc), zinB, exact, apart_ && both_);
        awayA = byA.xy;
        awayB = byB.xy;
        const bool eA = byA.z > 0.0, eB = byB.z > 0.0;
        if (visA && visB && eA && !eB)
            visA = false;
        else if (visA && visB && eB && !eA)
            visB = false;
        // Only one frame has this place, and there right beside something nearer, whose soft edge is a pixel wide: a sample
        // a pixel farther from it. (Beside it in both, it is beside it now too.)
        [branch] if ((visA != visB) && (eA || eB))
            for (int k = 0; k < 4; ++k)
            {
                const int2 n = clamp(r + (k < 2 ? int2(k * 2 - 1, 0) : int2(0, k * 2 - 5)), int2(0, 0), int2(rsz) - 1);
                if (meters(lvl[0][n].z) < zP * 0.8 - 0.1 && keys[uint(n.y) * rsz.x + uint(n.x)] != 0u)
                    awayA = awayB = float2(0.0, 0.0);
            }
        awayA *= visA && !visB ? 1.0 : 0.0;
        awayB *= visB && !visA ? 1.0 : 0.0;
    }
    // Before the ground that one frame alone shows here both have something about as near: REST looks whether it is a wheel.
    bool covered = false, before_it = false;
    [branch] if (exact && knows && !by_depth() && visA != visB && dA0 > v.z * 1.06)
    {
        const float dB0 = rzB(texB(here));
        covered = (flags & F_NOWHEEL) == 0u && dB0 > v.z * 1.06 && abs(dA0 - dB0) < 0.2 * dA0;
#ifndef REST
        // Outside a gap only the wheel itself can change this pixel.
        if (covered && (hole || ((flags & F_OLDER) != 0u && meters(dA0) / meters(dB0) > 0.96)))
            return false;
#endif
    }
    [branch] if (exact && knows && !by_depth() && !visA && !visB && dA0 > v.z * 1.06)
    {
        before_it = abs(dA0 - rzB(texB(here))) < 0.1 * dA0;
#ifndef REST
        if (before_it)
            return false;
#endif
    }
    // The outline of what moves by itself: a soft edge has the colour of what was behind it then, not of what is now, and
    // as the depth's samples change from frame to frame those pixels shook. From a pixel further in, and over what is behind
    // it now.
    const bool mover = knows && !exact && v.z > 0.0 && (!hole || told);
    float slid = 0.0; // how far what is behind it has gone past it, the share of a full correction
    float2 back_at = here;
    float back_z = -1.0;
    [branch] if (mover)
    {
        [unroll] for (int k = 0; k < 4; ++k)
        {
            const float2 to = here + (k < 2 ? float2(k * 2 - 1, 0.0) : float2(0.0, k * 2 - 5));
            const float zt = bare_at(to, zP * 1.15 + 0.1);
            if (zt >= 0.0)
            {
                back_at = to;
                back_z = zt;
            }
        }
        [branch] if (back_z >= 0.0)
        {
            const float2 pA = by_camera(cam, here, back_z, rsz, rszA).xy * scA, pB = by_camera(camAt, here, back_z, rsz, rsz).xy * sc;
            const float far_off = visA && visB ? lerp(length(pA - qA), length(pB - qB), t) : visA ? length(pA - qA) : length(pB - qB);
            slid = saturate((far_off - 10.0) / 10.0);
            if (visA)
                awayA = -slid * inward(true, texA(qA / scA), zinA);
            if (visB)
                awayB = -slid * inward(false, texB(qB / sc), zinB);
        }
    }
    // near the edge of the frame a sample fades out, so the line where one frame stops having the scene does not show
    const float few = (flags & F_NOCORE) == 0u ? 16.0 : 48.0;
    const float inwardA = min(min(qA.x, lim.x - qA.x), min(qA.y - loA.y, hiA.y - qA.y)), inwardB = min(min(qB.x, lim.x - qB.x), min(qB.y - loB.y, hiB.y - qB.y));
    const float fA = saturate(inwardA / few), fB = saturate(inwardB / few);
    const float shA = visA ? (1.0 - t) * softA * max(fA, 0.02) : 0.0;
    const float shB = visB ? t * max(fB, 0.02) : 0.0;
    // neither usable: if only one of the two samples is inside the frame, take that one
    const float wNone = inA != inB ? (inA ? 1.0 : 0.0) : told ? 1.0 : exact && !none ? 0.0 : 1.0 - t;
    const float wA = (shA + shB) > 0.0 ? shA / (shA + shB) : wNone;
    // (Compared below where both are visible, also where one of them has no share.)
    const bool both = visA && visB;
    float4 cA = float4(0.0, 0.0, 0.0, 0.0), cB = cA;
    [branch] if (both || wA > 0.0)
        cA = sharp(frameA, barA(), qA - awayA);
    [branch] if (both || wA < 1.0)
        cB = sharp(frameB, barB(), qB - awayB);
    // (Where a shadow has gone on over what stands still, both mixed are two faint shadows: there the nearer frame alone.)
    // (Told for a piece of road, not for a pixel: a rough one came out as black specks. And where the shadow keeps its place
    // on the screen, that of the car one drives, the frame that has it here as both have it here now.)
    float wO = wA, sunny = 0.0;
    [branch] if ((flags & F_ROAD) == 0u)
        wO = lerp(wA, saturate(wA * 8.0 - 3.5), both && exact ? saturate(most(abs(cA.rgb - cB.rgb)) / 48.0 - 1.0) : 0.0);
    else [branch] if (both && exact && most(abs(cA.rgb - cB.rgb)) > 16.0)
    {
        const float3 Aw = lp5(frameA, barA(), qA), Bw = lp5(frameB, barB(), qB), A0 = lp5(frameA, barA(), float2(p)), B0 = lp5(frameB, barB(), float2(p));
        const float3 now = lerp(A0, B0, t);
        const bool alike = most(max(A0, B0)) < 3.0 * most(min(A0, B0)); // (paint and road, not the dark rim of a scope)
        const float3 one = alike ? A0 : now, two = alike ? B0 : now;
        const float apart = most(abs(Aw - Bw)), offA = min(most(abs(Aw - one)), most(abs(Aw - two))), offB = min(most(abs(Bw - one)), most(abs(Bw - two)));
        const float2 deep = float2(meters(dA0), meters(rzB(texB(here))));
        const float stays = zP < 40.0 && here.y > 0.3 * float(rsz.y) && all(abs(deep - zP) < 0.25 * zP + 0.1) ? saturate((abs(offA - offB) - (alike ? 0.3 : 1.0) * most(abs(A0 - B0)) - 8.0) / 16.0) : 0.0;
        wO = lerp(wO, saturate(wA * 8.0 - 3.5), saturate(apart / 48.0 - 1.0));
        wO = lerp(wO, offA < offB ? 1.0 : 0.0, stays);
#ifdef REST
        // (B's road in the sun, and here is shade as in A: a light patch in the car's shadow, and specks of paint.)
        const float a = dot(Aw, 1.0) + 24.0, b = dot(Bw, 1.0) + 24.0, n = dot(now, 1.0) + 24.0;
        sunny = saturate(4.0 * log2(b / a) - 1.0) * saturate(2.0 * log2(b * a / (n * n)) + 0.5);
#endif
    }
    // Beside ground that is as in B, as the car stood before it in A (`same_ground`), the road goes over to B's as well, the
    // nearer to the car's outline in A the more: they met in a hard line down the road. (Not in a hard turn.)
    // (REST does: in this pass it slowed every pixel down. PASS 10 has looked in which blocks.)
#ifdef REST
    // 1 to 0: how much of it is B's: of the mix where both have it, else, at the end, B's own place, as in `same_ground`.
    float beside = 0.0;
    [branch] if (beside_here && knows && exact && v.w < 0.0 && v.z > 0.0 && visA && wO > 0.0 && zP < 40.0)
    {
        [branch] if (both)
            beside = most(abs(cA.rgb - cB.rgb)) > 3.0 ? 1.0 - sunny : 0.0;
        else [branch] if (stands_in_b(here) && abs(meters(rzB(texB(here))) - zP) < 0.25 * zP + 0.1 && lies(here))
            // (Beside the car the mean has some of it: not darker than the pixel.)
            beside = stands_for(qA, max(lp5(frameA, barA(), qA), cA.rgb), float2(p));
        [branch] if (beside > 0.0)
            beside *= by_mover(qA / scA, zinA * 0.9 - 0.05, 1);
        wO *= both ? 1.0 - beside : 1.0;
    }
#endif
    // (What moves by itself came from B: where A shows another thing as deep there, the arm that was before the shirt, B alone.)
    if (apart_ && both)
        wO *= 1.0 - saturate(most(abs(cA.rgb - cB.rgb)) / 24.0 - 1.0);
    float4 o = cA * wO + cB * (1.0 - wO);
    // What moves behind text that stands still (subtitles) is not that text: bits of its letters stood around it in every
    // turn. Of two samples that differ the one that is not text; of none, the same place in both.
    bool behind_text = false;
    [branch] if (both && length(m) > 2.0 && (flags & F_NOSTILL) == 0u)
    {
        const float differ = most(abs(cA.rgb - cB.rgb));
        bool onA = much_text(qA), onB = much_text(qB);
        [branch] if ((onA || onB) && (differ > 8.0 || onA && onB))
        {
#ifndef REST
            return false;
#endif
            onA = onA && on_text(qA - awayA);
            onB = onB && on_text(qB - awayB);
            if (onA != onB && differ > 8.0)
                o = onA ? cB : cA;
            behind_text = onA && onB;
        }
    }
    // Neither frame has it (behind the player in both): what stands still on both sides of it, mirrored into the gap, the
    // farther the better. Else pieces of the player stood there, a flash beside them in every hard turn.
    bool filled = false, body = false;
    // Going forward, the ground close behind a car: gone from B, below it, and in A the car stood before it, a second bumper on
    // the road. The same place of B is that ground too, with the shadow that goes along.
    const float z_same = meters(rzB(texB(here)));
    bool onward = false;
#ifdef REST
    [branch] if (none && knows)
    {
        const float2 far_to = by_camera(camAt, here, 0.0, rsz, rsz).xy;
        onward = length(far_to - here) < min(0.1 * (1.0 - t) * float(rsz.x), length(by_camera(camAt, here, v.z, rsz, rsz).xy - far_to));
    }
#endif
    // (Whatever the guessed depth leads to: that is a guess for a block at a time, and stood there as patches.)
    const bool same_ground = onward && stands_in_b(here)
        && (ground >= 0.0 && abs(z_same - meters(ground)) < 0.1 * z_same || z_same < 40.0 && here.y > 0.3 * float(rsz.y) && lies(here));
#ifdef REST
    // A leg behind the hand in both, seen as the hand goes on: the two touch in B, and nothing behind them is between them. (The
    // road stood there in pieces.) What of the farther one is next to it goes on.
    [branch] if (knows && (none || v.w == -FROM_A) && (flags & F_OLDER) != 0u && zP < 12.0)
    {
        const uint row = uint(r.y) * rsz.x;
        int la = 0, lb = 0, ra_ = 0, rb = 0; // how far the first that moves is to the left, and the first of B; to the right
        [loop] for (int i = 1; i <= min(16, r.x) && lb == 0; ++i)
            [branch] if (keys[row + uint(r.x - i)] != 0u)
            {
                const float w = lvl[0][r - int2(i, 0)].w;
                if (w < 0.0 && w != -FROM_A)
                    break;
                la = la == 0 && w > 0.0 ? i : la;
                lb = w > 0.0 && w != FROM_A ? i : 0;
            }
        [branch] if (lb != 0)
            [loop] for (int i = 1; i <= min(16, int(rsz.x) - 1 - r.x) && rb == 0; ++i)
                [branch] if (keys[row + uint(r.x + i)] != 0u)
                {
                    const float w = lvl[0][r + int2(i, 0)].w;
                    if (w < 0.0 && w != -FROM_A)
                        break;
                    ra_ = ra_ == 0 && w > 0.0 ? i : ra_;
                    rb = w > 0.0 && w != FROM_A ? i : 0;
                }
        [branch] if (rb != 0)
        {
            const uint ka = keys[row + uint(r.x - lb)], kb = keys[row + uint(r.x + rb)];
            const int2 was = ((int2(kb & 255u, kb >> 8 & 255u) - int2(ka & 255u, ka >> 8 & 255u) + 128) & 255) - 128;
            const float za = meters(lvl[0][r - int2(lb, 0)].z), zb = meters(lvl[0][r + int2(rb, 0)].z);
            [branch] if (max(abs(was.x), abs(was.y)) <= 4 && abs(za - zb) < 0.3 * min(za, zb))
            {
                // (Not its rim, that has some of the hand.)
                const int2 u = int2(clamp(za > zb ? r.x - la - 2 : r.x + ra_ + 2, 0, int(rsz.x) - 1), r.y), n = keys[row + uint(u.x)] != 0u && lvl[0][u].w > 0.0 ? u : int2(za > zb ? r.x - la : r.x + ra_, r.y);
                const float4 w = lvl[0][n];
                const float2 at_ = float2(n) + 0.5;
                o = w.w == FROM_A ? sharp(frameA, barA(), (at_ + t * w.xy) * scA) : sharp(frameB, barB(), (at_ - (1.0 - t) * w.xy) * sc);
                filled = body = true;
            }
        }
    }
    // Behind the blades of a helicopter in both, its body: what goes on on both sides of a gap, and would be hidden here in
    // both by something nearer.
    [branch] if (!body && none && knows && (flags & F_OLDER) != 0u && !stands_in_b(here) && !stands((float2(p) + 0.5) / scA, dA0))
        [loop] for (int e = 0; e < 4 && !filled; ++e)
        {
            const float2 d = e == 0 ? float2(1.0, 0.0) : e == 1 ? float2(0.0, 1.0) : float2(0.7, e == 2 ? 0.7 : -0.7);
            float2 found = float2(0.0, 0.0);
            float4 sum = float4(0.0, 0.0, 0.0, 0.0);
            [loop] for (int i = 2; i < 34 && any(found == 0.0); ++i)
            {
                const bool left = (i & 1) == 0;
                const float2 u = here + (left ? -d : d) * float(i >> 1) * 4.0;
                const int2 n = int2(floor(u));
                if (any(n < 0) || any(n >= int2(rsz)))
                    continue;
                if ((left ? found.x : found.y) == 0.0 && keys[uint(n.y) * rsz.x + uint(n.x)] != 0u)
                {
                    const float4 w = lvl[0][n];
                    const float2 pA = here + t * w.xy, pB = here - (1.0 - t) * w.xy;
                    if (w.w > 0.0 && all(pA >= 0.0) && all(pA < float2(rszA)) && all(pB >= 0.0) && all(pB < float2(rsz))
                        && max(meters(rzA(texA(pA))), meters(rzB(texB(pB)))) <= meters(w.z) * 0.98 - 0.02)
                    {
                        const float share = 1.0 / float(i >> 1);
                        found = left ? float2(share, found.y) : float2(found.x, share);
                        sum += share * (w.w == FROM_A ? sharp(frameA, barA(), (u + t * w.xy) * scA) : sharp(frameB, barB(), (u - (1.0 - t) * w.xy) * sc));
                    }
                }
            }
            if (all(found > 0.0))
            {
                o = sum / (found.x + found.y);
                filled = true;
            }
        }
#endif
    if (filled) {}
    else if (same_ground)
    {
        o = fetch(frameB, barB(), p);
        filled = true;
    }
    else [branch] if (none && knows && !visA && !visB)
    {
        float share[2] = { 0.0, 0.0 };
        const float most_far = max(meters(z[0]) * (z[0] >= 0.0 ? 1.0 : 0.0), meters(z[1]) * (z[1] >= 0.0 ? 1.0 : 0.0));
        o = float4(0.0, 0.0, 0.0, 0.0);
        [unroll] for (int k = 0; k < 2; ++k)
            [branch] if (z[k] >= 0.0 && meters(z[k]) > most_far * 0.5)
            {
                const float2 mirrored = at[k] + (at[k] - here);
                const float zm = bare_at(mirrored, behind);
                const bool fits = zm >= 0.0 && meters(zm) > most_far * 0.5;
                share[k] = 1.0 / far_[k];
                o += share[k] * (fits ? there_at(mirrored, zm, sc, scA) : there_at(at[k], z[k], sc, scA));
            }
        filled = share[0] + share[1] > 0.0;
        o = filled ? o / (share[0] + share[1]) : cA * wA + cB * (1.0 - wA);
    }
    [branch] if (slid > 0.0 && (any(awayA != 0.0) || any(awayB != 0.0)))
        o = lerp(o, there_at(back_at, back_z, sc, scA), 0.35 * slid);
    // (Where a bar has just gone from, A shows nothing.)
    const float4 b0 = fetch(frameB, barB(), p), a0 = barred(barA(), p.y) ? b0 : fetch(frameA, barA(), p);
    const float3 dd = abs(a0.rgb - b0.rgb);
    const float du = max(dd.r, max(dd.g, dd.b));
    // Hidden in both frames (road seen between two legs in a turn): what is in front of it there is no picture of it. The
    // same place is, in the frames that show something about as far there.
    if (behind_text)
        o = a0 * (1.0 - t) + b0 * t;
    // (Nor is it where A alone has the place, and the car before it: its dark edge was left on the road as a thin broken line.)
    // A stationary texel from A already landed here. A leaf can miss the depth sample in both
    // frames: keep its projected colour unless what is in front of it in A moves by itself.
    else [branch] if ((flags & F_NOSTILL) == 0u && shA + shB <= 0.0 && (inA && inB && !(told && exact && v.z > 0.0 && zA < 1e5 && zP >= 12.0) || onward || (flags & F_ROAD) != 0u && (told || exact && knows && !inB) && inA && zP < 40.0 && meters(rzA(texA(qA / scA))) < zinA * 0.95 - 0.05 && !stands(qA / scA, rzA(texA(qA / scA)))) && !filled)
    {
        const float least = zP * 0.8 - 0.1;
        // (Never what moves by itself: it has gone on from there, the car whose own place the gap is.)
        const bool own_ = onward;
        const float sA = meters(dA0) > least && !(own_ && !stands((float2(p) + 0.5) / scA, dA0)) ? 1.0 - t : 0.0;
        const float sB = meters(rzB(texB((float2(p) + 0.5) / sc))) > least && !(own_ && !stands_in_b(here)) ? t : 0.0;
        if (sA + sB > 0.0)
            o = (a0 * sA + b0 * sB) / (sA + sB);
        else if (own_)
            o = b0;
    }
    // Right after a cut nothing says yet what moves by itself, and the car one drives stood on the road in pieces: what
    // neither frame leads to is as in B.
    if (none && knows && (flags & F_OLDER) == 0u)
    {
        o = b0;
        filled = true;
    }
    // The shadow of the car one drives stays where it is on the screen (PASS 10): the ground's own look, as bright as here.
    // (On a wall close by too. Farther ones have windows, that are alike in both by chance.)
    bool shaded = false;
    [branch] if (knows && exact && v.z > 0.0 && !filled && !behind_text && (visA || visB) && zP < 40.0 && here.y > 0.3 * float(rsz.y) && (zP < 10.0 || lies(visA ? qA / scA : here)))
    {
        const float w_ = visA && visB ? ((flags & F_ROAD) != 0u ? wO : wA) : visA ? 1.0 : 0.0;
        float3 by = lerp(w_ < 1.0 ? gain(1u, c) : 1.0, w_ > 0.0 ? gain(0u, c) : 1.0, w_);
        // (What is as bright as here already, in a block that is not: a glow stood about painted lines.)
        [branch] if ((flags & F_ROAD) != 0u && most(abs(by - 1.0)) > 0.15)
        {
            const float now = dot(lerp(lp5(frameA, barA(), float2(p)), lp5(frameB, barB(), float2(p)), t), 1.0) + 6.0, it = dot(o.rgb, 1.0) + 6.0;
            by = lerp(1.0, by, dot(by, 1.0) > 3.0 ? saturate((0.95 - it / now) / 0.25) : saturate((0.95 - now / it) / 0.25));
        }
        // (Little past what the frames show there: in smoke the ground's look says nothing, and it lit up in a ring. And by
        // a trace more than nothing, as it came out by rounding, is not shaded: that switched the rules below in a pattern.)
        o.rgb = clamp(o.rgb * by, min(o.rgb, min(a0.rgb, b0.rgb) - 16.0), max(o.rgb, max(a0.rgb, b0.rgb) + 16.0));
        shaded = any(abs(by - 1.0) > 0.02);
    }
    // Its outline, which 8 x 8 pixels do not follow: a second one trailed over the road behind the car. What is there at that
    // place of the screen in both frames, and here in neither, is no paint on the road, which would have gone on.
    [branch] if (knows && exact && v.z > 0.0 && !filled && !behind_text && visA != visB && zP < 40.0 && here.y > 0.3 * float(rsz.y))
    {
        const float2 from = visA ? qA : qB;
        const float2 deep = float2(meters(dA0), meters(rzB(texB(here))));
        const float unlike_ = min(most(abs(o.rgb - a0.rgb)), most(abs(o.rgb - b0.rgb)));
        // (Not in a hard turn, that has little in common from place to place.)
        [branch] if (unlike_ > 8.0 && (du < 2.0 * unlike_ || (flags & F_ROAD) != 0u && unlike_ > 40.0) && length(by_camera(camAt, here, 0.0, rsz, rsz).xy - here) < 0.1 * (1.0 - t) * float(rsz.x) && all(abs(deep - zP) < 0.25 * zP + 0.1) && length(from - c) > 3.0
            && stands_in_b(here)) // (not a leg close before the road: a thin line of it stood beside it)
        {
#ifndef REST
            return false;
#endif
            const float3 A0 = lp5(frameA, barA(), float2(p)), B0 = lp5(frameB, barB(), float2(p)), A1 = lp5(frameA, barA(), from), B1 = lp5(frameB, barB(), from);
            const float3 mine = visA ? A1 : B1;
            const bool flat_ = lies(visA ? qA / scA : here);
            float off = du < 2.0 * unlike_ ? min(most(abs(mine - A0)), most(abs(mine - B0))) - max(most(abs(A0 - B0)), most(abs(A1 - B1))) : 0.0;
#if !HDR
            [branch] if ((flags & F_ROAD) != 0u && flat_)
            {
                // Beside a painted line the two differ by that: there by the sun, that is warm, and its shadows, that are not. (Where
                // it came from there is shadow in both, too: that of a tree has gone on.)
                const float3 low = min(A0, B0), high = max(A0, B0), a1 = fetch(frameA, barA(), int2(from)).rgb, b1 = fetch(frameB, barB(), int2(from)).rgb;
                // (Or in that very pixel: near its edge the look about it has both.)
                const float dark1 = min(max(A1.r, B1.r), max(a1.r, b1.r)), lit1 = max(min(A1.r, B1.r), min(a1.r, b1.r));
                const float warm = o.r - o.b;
                // The road has gone out of B, and the car's shadow has moved off its place in A too, but not far: B has it close by.
                bool by_car = false;
                [branch] if (visA && !inB && abs(here.x / float(rsz.x) - 0.5) < 0.24 && low.r > o.r * 1.3 + 16.0 && warm < 20.0 && max(A0.r - A0.b, B0.r - B0.b) > 15.0)
                {
                    const float side = (from.x < 0.5 * float(rsz.x) * scA.x ? 0.006 : -0.006) * float(rsz.x) * scA.x;
                    float least = 255.0;
                    [unroll] for (int s = 1; s <= 3; ++s)
                        least = min(least, fetch(frameB, barB(), int2(from + float2(side * float(s), 0.0))).r);
                    by_car = least < low.r * 0.5 && b1.r > low.r * 0.75;
                }
                if (by_car || low.r > max(dark1 + 25.0, o.r + 50.0) && min(A0.r - A0.b, B0.r - B0.b) > 15.0 && warm < 20.0
                    || min(lit1 - 25.0, o.r - 50.0) > high.r && max(A0.r - A0.b, B0.r - B0.b) < 8.0 && warm > 20.0)
                    off = 1e3;
            }
#endif
            [branch] if (off > 10.0 && (flat_ || zP < 10.0 && abs(meters(rzA(texA(from / scA))) - meters(rzB(texB(from / sc)))) < 0.1 * zP))
            {
                // (A painted line goes aside on the screen as it comes nearer: one frame has it here, the other the road beside it, and
                // both mixed were a grey piece of it. Whether this is paint: brighter than the road to its left and right.)
                float w0 = 1.0 - t;
                [branch] if (du > 24.0)
                {
                    const float a = dot(a0.rgb, 1.0) + 24.0, b = dot(b0.rgb, 1.0) + 24.0;
                    float least = 1e3;
                    [loop] for (int s = 0; s < 2; ++s)
                    {
                        const float2 to = from + float2(s == 0 ? -60.0 : 60.0, 0.0);
                        least = min(least, dot(visA ? lp5(frameA, barA(), to) : lp5(frameB, barB(), to), 1.0) + 24.0);
                    }
                    const bool paint = (dot(mine, 1.0) + 24.0) / least > pow(max(a, b) / min(a, b), 0.75);
                    w0 = lerp(w0, paint == a > b ? 1.0 : 0.0, saturate(du / 24.0 - 1.0));
                }
                o.rgb = lerp(o.rgb, a0.rgb * w0 + b0.rgb * (1.0 - w0), saturate((off - 10.0) / 12.0));
                shaded = true;
            }
        }
    }
    // Shading that stays in place on screen while the ground under it moves (the car's shadow, its contact strip): the
    // title's motion is the ground's, so the warp carries lit road into the shadow and the dark strip down the road.
    // Where only one frame gives the sample, or the two disagree, and the same place is about equally bright in both
    // real frames, take that place itself.
    if (!shaded && !own_look && (flags & F_NOSHADE) == 0u && v.z > 0.0 && !filled && !behind_text) // (No shadow falls on the sky.)
    {
        bool want = false;
        float kdis = 1.0;
        if (visA && visB && wA > 0.05 && wA < 0.95 && (flags & (F_NOCORE | F_NOBOTH)) == 0u)
        {
            const float3 dw3 = abs(cA.rgb - cB.rgb);
            kdis = saturate((max(dw3.r, max(dw3.g, dw3.b)) - 20.0) / 10.0);
            // (Not `fA < 1`: compiled into the pass without REST that came out true everywhere.)
            if (min(inwardA, inwardB) < few)
                kdis = max(kdis, saturate((abs(wA - 0.5) * 2.0 - 0.1) / 0.8));
            want = kdis > 0.0;
        }
        else if (wA <= 0.05 && !hole && inA && inB)
            want = length(mA_land) * sc.x < 16.0;
        else if (wA >= 0.95 && hole && inA)
        {
            want = !inB;
            if (inB && !told)
            {
                const float2 mBq = mB(texB(qB / sc));
                want = length(mBq - v.xy) < 0.35 * length(v.xy) + 2.0;
                // B moves faster there than the guess: followed with B's own motion, this place is past the frame edge
                if (!want && (flags & F_NOCORE) == 0u)
                {
                    const float2 u = c - (1.0 - t) * mBq * sc;
                    want = !(all(u >= loB) && all(u < hiB));
                }
            }
        }
        // It lies on the same ground there: not a dark thing in front of it in one, and another dark thing in the other.
        const float2 deep = float2(meters(dA0), meters(rzB(texB((float2(p) + 0.5) / sc))));
        if (exact && any(abs(deep - zP) > 0.15 * zP + 0.1))
            want = false;
#ifdef REST
        if (want && told)
            want = !on_water() && lies(visA ? qA / scA : here); // (waves: dark dotted pieces of the one frame's in the other's)
#endif
        [branch] if (want)
        {
            const float3 A0 = lp5(frameA, barA(), float2(p)), B0 = lp5(frameB, barB(), float2(p));
            const float3 d0 = abs(A0 - B0);
            float kst = kdis * (1.0 - saturate((most(d0) - (told ? 2.0 : 6.0)) / (told ? 3.0 : 6.0)));
            // An outline differs too, but only there, not what is around it; and what comes from A alone may be right.
            [branch] if (kst > 0.0 && (flags & F_NOSTILL) == 0u)
            {
#ifndef REST
                if (told)
                    return false;
#endif
                const bool fromB = !(visA && visB) && wA < 0.5;
                const float3 other = visA && visB ? lp5(frameB, barB(), qB) : fromB ? B0 : A0;
                const float3 mine = fromB ? lp5(frameB, barB(), qB) : lp5(frameA, barA(), qA);
                // (A line painted on the road is brighter than the road on both sides of it; that is no sunlight beside a shadow.)
#ifdef REST
                if (told)
                {
                    const float wide = float(osz.y) / 720.0 * 24.0;
                    const float3 l = lp5(frameA, barA(), qA - float2(wide, 0.0)), r_ = lp5(frameA, barA(), qA + float2(wide, 0.0));
                    const float3 l2 = lp5(frameA, barA(), qA - float2(wide * 2.0, 0.0)), r2 = lp5(frameA, barA(), qA + float2(wide * 2.0, 0.0));
                    kst *= 1.0 - saturate((dot(mine, 1.0) - max(min(dot(l, 1.0), dot(l2, 1.0)), min(dot(r_, 1.0), dot(r2, 1.0))) - 24.0) / 24.0);
                }
#endif
                if (told) // (a shadow is darker)
                    kst *= dot(min(A0, B0), 1.0) < dot(visA && visB ? max(mine, other) : mine, 1.0) - 24.0 ? 1.0 : 0.0;
                kst *= saturate((most(abs(mine - other)) - 2.0 * most(d0) - 16.0) / 8.0);
            }
            if (kst > 0.0 && (flags & F_NOCORE) == 0u)
                o.rgb = lerp(o.rgb, a0.rgb * (1.0 - t) + b0.rgb * t, kst);
            else if (kst > 0.0)
            {
                const float3 Aw = lp5(frameA, barA(), qA), Bw = lp5(frameB, barB(), qB);
                o.rgb = clamp(o.rgb + kst * ((A0 * (1.0 - t) + B0 * t) - (Aw * wA + Bw * (1.0 - wA))), 0.0, 255.0);
            }
        }
    }
#ifdef REST
    // The shadow under a car goes with the car, whose way the title's vectors do not say of the road: what the road looks like
    // that far from the car in both, where that is alike.
    [branch] if (!body && !covered && (!shaded || none) && knows && hole && v.z > 0.0 && !behind_text && (exact || none) && zP < 40.0 && here.y > 0.3 * float(rsz.y) && (none || lies(visA ? qA / scA : here)))
    {
        const float step_ = max(float(rsz.y) / 90.0, 1.0);
        float2 ride = float2(0.0, 0.0);
        float least_ = 1e30;
        [loop] for (int e = 1; e <= 14; ++e)
        {
            const int2 n = int2(here - float2(0.0, float(e) * step_));
            if (n.y < 0)
                break;
            const float4 vn = lvl[0][n];
            if (keys[uint(n.y) * rsz.x + uint(n.x)] != 0u && vn.w > 0.0 && vn.w != FROM_A && meters(vn.z) < zP * 1.1 && length(vn.xy) < least_)
            {
                least_ = length(vn.xy);
                ride = vn.xy;
            }
        }
        const float2 pA = here + t * ride, pB = here - (1.0 - t) * ride;
        [branch] if (least_ < 1e29 && all(pA >= 0.0) && all(pA < float2(rszA)) && all(pB >= 0.0) && all(pB < float2(rsz)))
        {
            const float zg = none && ground >= 0.0 ? meters(ground) : zP;
            const float2 deep = float2(meters(rzA(texA(pA))), meters(rzB(texB(pB))));
            const bool gA = abs(deep.x - zg) < 0.25 * zg && stands(pA, rzA(texA(pA))), gB = abs(deep.y - zg) < 0.25 * zg && stands_in_b(pB);
            const float3 sA = lp5(frameA, barA(), pA * scA), sB = lp5(frameB, barB(), pB * sc);
            const float off = abs(dot(o.rgb, 1.0) - dot(gA && gB ? lerp(sA, sB, t) : gA ? sA : sB, 1.0));
            const float alike = gA && gB ? saturate(2.0 - most(abs(sA - sB)) / 20.0) : 1.0;
            if (gA || gB)
                o.rgb = lerp(o.rgb, (gA && gB ? sharp(frameA, barA(), pA * scA) * (1.0 - t) + sharp(frameB, barB(), pB * sc) * t : gA ? sharp(frameA, barA(), pA * scA) : sharp(frameB, barB(), pB * sc)).rgb, alike * saturate(off / 20.0));
        }
    }
#endif
    // B's part is past the frame edge and A, where the sample lands, shows something that stands still on screen (the
    // car): neither frame has this place, so the same place in both
    if (offB && inA && length(mA_land) * sc.x < 24.0 && length(mA_land - v.xy) > 0.6 * length(v.xy))
        o = a0 * (1.0 - t) + b0 * t;
    // a thin near thing (a pole, a wire) passing between its places in A and B: both frames show the far background
    const float z0 = min(meters(dA0), meters(rzB(texB((float2(p) + 0.5) / sc))));
    const bool thin = visA && visB && z0 > 15.0 && meters(v.z) < z0 * 0.9;
    // text that is not in the title's interface plane (subtitles)
    bool text_here = false;
    // (Where the warp gives what stands there anyway there is nothing to keep.)
    const bool moved = (flags & F_NOSTILL) != 0u || most(abs(o.rgb - a0.rgb)) > 4.0;
    [branch] if (du < 2.5 && moved && !thin)
    {
#ifndef REST
        if (text_block(float2(p) + 0.5))
            return false;
#else
        text_here = text_at(p);
#endif
    }
    if (text_here)
        o = (a0 + b0) * 0.5;
    // overlays the vectors do not describe: both warped samples valid but clearly disagreeing while the same place
    // barely changed -> the same place
    else if (visA && visB && !thin)
    {
        const float3 dwv = abs(cA.rgb - cB.rgb);
        const float dw = max(dwv.r, max(dwv.g, dwv.b));
        // A nearby rail may expose the same shadow in both frames. Keep the projected
        // rail when either shows a deeper gap, after checking for stationary text above.
        if (du < 0.25 * dw && du < 24.0 && dw > 48.0 && !own_look
            && !(exact && knows && zP < 5.0 && max(meters(dA0), z_same) > 1.1 * zP))
            o = a0 * (1.0 - t) + b0 * t;
    }
#ifdef REST
    // What is on a pane of glass, not the room behind it.
    [branch] if (pane_here && exact && knows && !none && !text_here && !behind_text)
    {
        const float zg = pane(float2(p) + 0.5);
        [branch] if (zg > v.z * 1.04)
        {
            const float2 a = by_camera(cam, here, zg, rsz, rszA).xy, b = by_camera(camAt, here, zg, rsz, rsz).xy;
            // (Seen there: nothing nearer than the pane is before it.)
            const bool seenA = all(a >= 1.0) && all(a < float2(rszA) - 1.0) && rzA(texA(a)) < zg * 1.04;
            const bool seenB = all(b >= 1.0) && all(b < float2(rsz) - 1.0) && rzB(texB(b)) < zg * 1.04;
            if (seenA && seenB)
            {
                // (A lamp or a bright window in that room goes with the room: what agrees worse on the pane is not on it.)
                float2 off = float2(0.0, both ? 0.0 : 100.0);
                [unroll] for (int k = 0; k < 5; ++k)
                {
                    const float2 by = k == 0 ? float2(0.0, 0.0) : float2((k & 1) != 0 ? 3.0 : -3.0, k > 2 ? 3.0 : -3.0);
                    off.x += most(abs(bilinear(frameA, barA(), a * scA + by).rgb - bilinear(frameB, barB(), b * sc + by).rgb)) / 5.0;
                    if (both)
                        off.y += most(abs(bilinear(frameA, barA(), qA + by).rgb - bilinear(frameB, barB(), qB + by).rgb)) / 5.0;
                }
                const float4 on = lerp(sharp(frameA, barA(), a * scA), sharp(frameB, barB(), b * sc), t);
                // (Nor is a streak of light there that has gone by behind it, and that neither shows on it here.)
                const float gone = saturate((40.0 + (both ? 2.0 * off.y : 0.0) - most(abs(o.rgb - on.rgb))) / 16.0);
                o = lerp(o, on, gone * saturate((min(off.y, 28.0) + 2.0 - off.x) / 4.0));
            }
            else if (seenA || seenB)
                o = seenA ? sharp(frameA, barA(), a * scA) : sharp(frameB, barB(), b * sc);
        }
    }
#endif
#ifdef REST
    // A wheel turns under the car one drives: between its texels, that go round, the road came through, which only one frame
    // shows here. Where both have a thing before it that does not go by as the ground does, it is still there: the same one, or
    // the one of A that something nearer hides in B (the tyre, the car's side). (Not two cars that pass, nor an arm of A that B
    // shows elsewhere. What is farther in B would have come here by itself: a leg that swings.)
    const float by = meters(dA0) / z_same;
    [branch] if (covered && knows && (by > 1.04 || by > 0.96 && du < 24.0))
    {
        const float2 uA = c / scA, ownA = mA(texA(uA)), ownB = mB(texB(here));
        const float2 goA = ownA + own_way(uA, dA0), goB = by_camera(cam, here, rzB(texB(here)), rsz, rsz).xy - here;
        const uint2 qa = uint2(clamp(texA(uA), int2(0, 0), int2(rszA) - 1)), in_ = qa & 7u;
        const uint bit = in_.y * 8u + in_.x;
        const bool elsewhere = by > 1.04 && (keys[in_both(qa) + (bit >> 5)] >> (bit & 31u) & 1u) != 0u;
        if (!elsewhere && length(ownA) < length(goA) && length(goA - ownA) > 0.5 * length(goA) + 2.0 && length(ownB) < length(goB) && length(goB - ownB) > 0.5 * length(goB) + 2.0)
            o = by > 1.04 ? a0 : lerp(a0, b0, t);
    }
#endif
#ifdef REST
    // A wall or a rail one drives along: a piece of it that the car hid in A has left the frame in B, and what is far behind it
    // showed through in the car's outline. It is as deep here in both, and goes on in between.
    [branch] if ((none || covered || before_it) && knows && !by_depth() && (flags & F_OLDER) != 0u && !behind_text && !text_here && abs(dA0 - rzB(texB(here))) < 0.1 * dA0)
    {
        const float d = lerp(dA0, rzB(texB(here)), t);
        const float3 b = by_camera(camAt, here, d, rsz, rsz);
        [branch] if (any(b.xy < 0.0) || any(b.xy >= float2(rsz)))
        {
            const float3 a = by_camera(cam, here, d, rsz, rszA);
            const float least = meters(d) * a.z * 0.94 - 0.05;
            // (Beside the car's outline too, where its soft edge has kept the wall from going on.)
            bool hid = false;
            [branch] if (all(a.xy >= 0.0) && all(a.xy < float2(rszA)))
                hid = meters(max(rzA(texA(a.xy)), max(max(rzA(texA(a.xy + float2(2.0, 0.0))), rzA(texA(a.xy - float2(2.0, 0.0)))), max(rzA(texA(a.xy + float2(0.0, 2.0))), rzA(texA(a.xy - float2(0.0, 2.0))))))) < least;
            [branch] if (hid)
                if (stands_in_b(here) && stands(c / scA, dA0) && !lies(c / scA))
                    o = b0;
        }
    }
#endif
#ifdef REST
    // (B has that road no more: its own place, see `beside`.)
    if (!visB && !filled && !behind_text)
        o.rgb = lerp(o.rgb, b0.rgb, beside);
#endif
#ifdef REST
    [branch] if (keys[brighter(min(uint2(p) / 16u, (osz + 7u) / 16u - 1u) * 2u)] >> 30 == 3u)
    {
        made_ = o.rgb;
        ended = true;
        return true;
    }
#endif
    // The interface over it, unmoved: where the picture with it is clearly another than the one without, that picture;
    // where it is a trace (a letter's soft edge), what it adds here goes over the generated scene.
    if ((flags & F_BARE) != 0u)
    {
        const float4 own = shown.Load(int3(p, 0));
        const float3 adds = enc(own).rgb - b0.rgb;
        const float there = saturate(max(abs(adds.r), max(abs(adds.g), abs(adds.b))) / 4.0);
        if (there >= 1.0)
        {
            outImg[p] = own;
            return true;
        }
        o.rgb = lerp(o.rgb + adds, enc(own).rgb, there);
    }
    put(p, out_of(o.rgb, b0.a));
    return true;
}
#ifdef REST
// Few pixels of a block are left, and the card works on 64 at a time: those of 2 x 2 blocks are counted through, and each
// group of the 4 takes the next 64 of them. (At the right and the bottom there are fewer blocks, and as many groups.)
groupshared uint left_[8];
groupshared uint own_[8];
[numthreads(8, 8, 1)] void main(uint3 group : SV_GroupID, uint i : SV_GroupIndex)
{
    const uint2 first = group.xy & ~1u, all_ = (osz + 7u) / 8u;
    if (i < 8u)
    {
        const uint2 block = first + uint2(i >> 1 & 1u, i >> 2);
        own_[i] = all(block < all_) ? keys[left_over(block * 8u) + (i & 1u)] : 0u;
        // (All of what is close below a hull, or beside a mover. Told here: the pass before kept the mark through all its work,
        // for every pixel.)
        if (all(block < all_) && (keys[brighter(min(block / 2u, (osz + 7u) / 16u - 1u) * 2u)] >> 30 & 1u) != 0u)
            own_[i] = 0xffffffffu;
        // (And all of the ground right behind the car, `as_in_b`.)
        left_[i] = all(block < all_) && whole(block) ? 0xffffffffu : own_[i];
    }
    GroupMemoryBarrierWithGroupSync();
    uint n = ((group.y & 1u) * min(all_.x - first.x, 2u) + (group.x & 1u)) * 64u + i, k = 0u;
    [loop] for (; k < 8u; ++k)
    {
        const uint of = countbits(left_[k]);
        if (n < of)
            break;
        n -= of;
    }
    if (k >= 8u)
        return;
    // Its bit, the n-th that is set.
    uint word = left_[k], bit = 0u;
    [unroll] for (uint half_ = 16u; half_ > 0u; half_ >>= 1)
    {
        const uint low = countbits(word & ((1u << half_) - 1u));
        if (n >= low)
        {
            n -= low;
            word >>= half_;
            bit += half_;
        }
    }
    bit += (k & 1u) * 32u;
    const uint2 block = first + uint2(k >> 1 & 1u, k >> 2), p = block * 8u + uint2(bit & 7u, bit >> 3);
    const uint word_ = keys[brighter(min(block / 2u, (osz + 7u) / 16u - 1u) * 2u)] >> 30;
    pane_here = word_ == 2u;
    hull_here = word_ == 3u;
    beside_here = word_ == 1u;
    // (What is close below a hull goes with that, toward the end of it over into what `made` has. Asked again after `made`: kept
    // through it, it slowed every pixel down.)
#ifndef LENS
    [branch] if (hull_here && !barred(barB(), int(p.y)))
    {
        const float2 here = (float2(p) + 0.5) * float2(rsz) / float2(osz);
        const float3 hull = hull_above(here);
        [branch] if (hull.z >= 1.0)
        {
            finish(int2(p), lerp(sharp(frameA, barA(), (here + t * hull.xy) * float2(osz) / float2(rszA)), sharp(frameB, barB(), (here - (1.0 - t) * hull.xy) * float2(osz) / float2(rsz)), t).rgb, fetch(frameB, barB(), int2(p)));
            return;
        }
    }
#endif
    [branch] if (any(p >= osz))
        return;
    [branch] if (whole(block))
    {
        [branch] if (as_in_b(int2(p)) || (own_[k] >> (bit & 31u) & 1u) == 0u)
            return;
    }
    made(int2(p));
    [branch] if (ended) // (only below a hull)
    {
        float3 c = made_;
#ifndef LENS
        [branch] if (!barred(barB(), int(p.y)))
        {
            const float2 here = (float2(p) + 0.5) * float2(rsz) / float2(osz);
            const float3 hull = hull_above(here);
            [branch] if (hull.z > 0.0)
                c = lerp(c, lerp(sharp(frameA, barA(), (here + t * hull.xy) * float2(osz) / float2(rszA)), sharp(frameB, barB(), (here - (1.0 - t) * hull.xy) * float2(osz) / float2(rsz)), t).rgb, hull.z);
        }
#endif
        finish(int2(p), c, fetch(frameB, barB(), int2(p)));
    }
}
#else
groupshared uint left_[2];
[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID, uint3 group : SV_GroupID, uint i : SV_GroupIndex)
{
    const uint word_ = keys[brighter(min(group.xy / 2u, (osz + 7u) / 16u - 1u) * 2u)] >> 30;
    pane_here = word_ > 1u;
    const uint at = left_over(id.xy - (id.xy & 7u));
    const bool inside = all(id.xy < osz);
    if (i < 2u)
        left_[i] = 0u;
    GroupMemoryBarrierWithGroupSync();
    if (inside)
        if (!made(int2(id.xy)))
            InterlockedOr(left_[i >> 5], 1u << (i & 31u));
    GroupMemoryBarrierWithGroupSync();
    if (i < 2u && all(id.xy - uint2(i, 0u) < osz))
        keys[at + i] = left_[i];
}
#endif
#endif
#endif

#endif
