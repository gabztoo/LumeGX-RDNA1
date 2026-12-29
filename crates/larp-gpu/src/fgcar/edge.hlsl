// edge.hlsl - the picture's edges in a fast drive, after FSR's passes (fgcar/edge.rs).
// What stands beside the road leaves the picture between two frames: only the frame before (A) still shows it, and
// FSR's vectors, which start at this frame (B), do not know of it. Its pixels are carried on by the camera instead.
// PASS 0 clears, PASS 1 puts A's pixels where they are at the moment `t` (the nearest wins), PASS 2 blends them in.

cbuffer Constants : register(b0)
{
    float4 toB[3];  // from A's clip space (no jitter) to B's: of x, y and w what each takes of a row vector
    float4 toA[3];  // and back
    float4 toAA[3]; // from A's to the clip space of the frame before it
    float t;
    uint masked;    // whether there is a field of the car
    float travel;   // metres gone ahead since A
    float unit;     // the near plane, of the 0.05 m the depths below are for (inverted depth is near / metres)
    uint2 rsz;      // the size of the depth in use (render pixels)
    uint2 osz;      // the picture's
    uint2 vsz;      // the vectors'
    float2 vscale;  // the vectors to render pixels
};
Texture2D<float4> depthA : register(t0);
Texture2D<float4> pictureA : register(t1);
Texture2D<float4> mvA : register(t2);
Texture2D<float4> depthB : register(t3);
Texture2D<float4> mvB : register(t4);
Texture2D<float2> car : register(t5);
Texture2D<float4> pictureB : register(t6);
// Per picture pixel: 10 bits of nearness, one for a pixel of B, 21 for which (NOTHING: B's surface, left as it is).
RWTexture2D<uint> keys : register(u0);
RWTexture2D<float4> result : register(u1);

#define OF_B 2097152u
#define NOTHING 4194303u
// Metres between two frames from which on it is blended in, fully 0.35 on (`TRAVEL` in edge.rs).
#define FROM 0.6

static const float2 size = float2(rsz), scale = float2(osz) / float2(rsz);
static const float2 ref = float2(1920.0, 1072.0) / size; // the bands below are in pixels of this size

float zA(int2 q) { return depthA.Load(int3(q, 0)).x; }
float zB(int2 q) { return depthB.Load(int3(q, 0)).x; }
float2 vector_of(Texture2D<float4> mv, float2 u)
{
    return mv.Load(int3(clamp(int2(u * float2(vsz) / size), int2(0, 0), int2(vsz) - 1), 0)).xy * vscale;
}
float2 car_at(int2 q) { return masked != 0u ? car.Load(int3(q, 0)) * float(max(rsz.x, rsz.y)) : 0.0; }
// Where the camera sees render pixel `u` of depth `d` at the share `f` of the way `m` goes; and its w there.
float3 by_camera(float4 m[3], float2 u, float d, float f)
{
    const float4 p = float4(u / size * float2(2.0, -2.0) + float2(-1.0, 1.0), d, 1.0);
    const float3 c = lerp(p.xyw, float3(dot(p, m[0]), dot(p, m[1]), dot(p, m[2])), f);
    return float3((c.xy / max(c.z, 0.001) * float2(0.5, -0.5) + 0.5) * size, c.z);
}
float border(float2 u)
{
    const float2 b = min(u, size - u);
    return min(b.x, b.y);
}
// Whether what is at `u` moves by itself: `mv` is not the camera's.
bool moving(float2 u, float2 mv, float2 camera)
{
    const float2 e = mv - (camera - u);
    const float most = 1.4 + 0.012 * length(camera - u);
    return dot(e, e) > most * most;
}
uint nearness(float d) { return uint(clamp(750.0 + 50.0 * log2(max(d / unit, 0.00004)), 1.0, 1023.0)) << 22; }
// 1 at the picture's edges, 0 in its middle.
float fade(float2 u)
{
    const float2 b = min(u, size - u) * ref;
    return saturate(max((490.0 - b.x) / 112.0, (224.0 - b.y) / 72.0));
}
float2 from_middle(float2 u) { return abs((u - size * 0.5) * ref); }

float3 smooth(Texture2D<float4> x, float2 p)
{
    const float2 q = clamp(p, 0.0, float2(osz) - 1.01);
    const int3 l = int3(int2(q), 0);
    const float2 f = frac(q);
    return lerp(lerp(x.Load(l).rgb, x.Load(l + int3(1, 0, 0)).rgb, f.x),
                lerp(x.Load(l + int3(0, 1, 0)).rgb, x.Load(l + int3(1, 1, 0)).rgb, f.x), f.y);
}
// The light around `p`: of a few pixels, to tell sun from shadow and not grain.
float light(Texture2D<float4> x, float2 p)
{
    float3 sum = 0.0;
    [unroll] for (int k = 0; k < 8; ++k)
    {
        const float2 o = float2(float((k * 3) % 8) - 3.5, float(k) - 3.5) * 2.3;
        sum += x.Load(int3(clamp(p + o, 0.0, float2(osz) - 1.0), 0)).rgb;
    }
    return dot(sum / 8.0, float3(0.3, 0.6, 0.1)) + 0.01;
}

[numthreads(8, 8, 1)] void main(uint3 thread : SV_DispatchThreadID)
{
    const uint2 id = thread.xy;
    const int2 i = int2(id);
#if PASS == 0
    if (all(id < osz))
        keys[id] = 0u;
#elif PASS == 1
    const float2 u = float2(id) + 0.5;
    if (any(id >= rsz) || all(from_middle(u) < float2(320.0, 190.0)))
        return;
    // B's own surface: it wins a tie, and one that moves by itself wins always.
    const float z = zB(i);
    const float3 b = by_camera(toA, u, z, 1.0 - t);
    if (fade(b.xy) > 0.0 && border(b.xy) >= 0.0)
    {
        const float2 mv = vector_of(mvB, u);
        const float2 inA = by_camera(toA, u, z, 1.0).xy;
        const bool own = moving(u, mv, inA);
        const float2 p = own ? u + (1.0 - t) * mv : b.xy;
        if (border(p) >= 0.0)
        {
            const bool uncovered = (border(inA) > 0.0 && zA(int2(inA)) > z * 1.2 + 0.00008 * unit) ||
                                   (z < 0.002 * unit && from_middle(b.xy).x > 470.0);
            const uint low = uncovered ? OF_B + id.x + rsz.x * id.y : NOTHING;
            const uint order = own ? 0xffffffffu : nearness(z / b.z * 1.04) | low;
            const int2 at = int2(p * scale), n = int2(ceil(scale - 0.01)); // (no holes in a larger picture)
            for (int y = 0; y < n.y; ++y)
                for (int x = 0; x < n.x; ++x)
                    if (all(at + int2(x, y) < int2(osz)))
                        InterlockedMax(keys[at + int2(x, y)], order);
        }
    }
    // A's, if B does not show it.
    const float d = zA(i);
    const float3 end = by_camera(toB, u, d, 1.0);
    if (border(end.xy) > 0.0 ? zB(int2(end.xy)) * end.z <= d * 1.08 + 0.00005 * unit : d <= 0.0)
        return;
    const float3 a = by_camera(toB, u, d, t);
    if (a.z < 0.32 || border(a.xy) < -2.0 || fade(a.xy) <= 0.0)
        return;
    if (moving(u, vector_of(mvA, u), by_camera(toAA, u, d, 1.0).xy) || car_at(i).y > 0.25)
        return;
    // As large as it is there, along its surface (not over a jump in depth).
    const float2 plus = float2(zA(i + int2(1, 0)), zA(i + int2(0, 1))) - d;
    const float2 minus = d - float2(zA(i - int2(1, 0)), zA(i - int2(0, 1)));
    float2 slope = abs(plus) < abs(minus) ? plus : minus;
    slope = abs(slope) < 0.05 * d ? slope : 0.0;
    const float2 dx = by_camera(toB, u + float2(1.0, 0.0), d + slope.x, t).xy - a.xy;
    const float2 dy = by_camera(toB, u + float2(0.0, 1.0), d + slope.y, t).xy - a.xy;
    const float2 radius = clamp((abs(dx) + abs(dy)) * scale * 0.5 + 0.14, 0.72, 3.0);
    const float2 at = a.xy * scale - 0.5;
    const int2 lo = max(int2(0, 0), int2(ceil(at - radius))), hi = min(int2(osz) - 1, int2(floor(at + radius)));
    const uint k = nearness(d / a.z) | (id.x + rsz.x * id.y);
    [loop] for (int y2 = lo.y; y2 <= hi.y; ++y2)
        [loop] for (int x2 = lo.x; x2 <= hi.x; ++x2)
            InterlockedMax(keys[int2(x2, y2)], k);
#else
    if (any(id >= osz))
        return;
    const float2 q = (float2(id) + 0.5) / scale;
    if (fade(q) <= 0.0)
        return;
    const uint k = keys[id], n = k & (OF_B - 1u);
    if (k == 0u || n >= rsz.x * rsz.y)
        return;
    const int2 from = int2(n % rsz.x, n / rsz.x);
    const bool ofB = (k & OF_B) != 0u;
    if (any(car_at(int2(q)) > 0.25))
        return;
    const float2 src = float2(from) + 0.5;
    float w = fade(q) * smoothstep(FROM, FROM + 0.35, travel);
    float3 c;
    if (ofB)
    {
        const float d = zB(from);
        const float3 b = by_camera(toA, src, d, 1.0 - t);
        w *= saturate((from_middle(q).x - 470.0) / 100.0 + (zA(int2(by_camera(toA, src, d, 1.0).xy)) > d * 1.2 + 0.00008 * unit ? 1.0 : 0.0));
        c = smooth(pictureB, (src + (q - b.xy) * b.z) * scale - 0.5);
    }
    else
    {
        const float d = zA(from);
        const float3 a = by_camera(toB, src, d, t);
        const float out_by = -border(by_camera(toB, src, d, 1.0).xy);
        if (out_by >= 0.0)
            w *= smoothstep(0.0, 7.0, out_by);
        const float2 p = (src + (q - a.xy) * a.z) * scale - 0.5;
        c = smooth(pictureA, p);
        // The car's shadow goes along with it: low in the picture, where both frames show the same light here and the
        // road carried on another, the light stays.
        const float low = smoothstep(560.0, 700.0, q.y * ref.y);
        [branch] if (low > 0.0 && w > 0.0)
        {
            const float hereA = light(pictureA, float2(id)), hereB = light(pictureB, float2(id)), there = light(pictureA, p);
            const float here = lerp(hereA, hereB, t);
            w *= 1.0 - low * (1.0 - smoothstep(1.25, 1.6, max(hereA, hereB) / min(hereA, hereB))) *
                           smoothstep(1.3, 1.7, max(here, there) / min(here, there));
        }
    }
    const float4 old = result[id];
    const float3 off = abs(old.rgb - c);
    w *= lerp(1.0, 0.45, smoothstep(580.0, 860.0, q.y * ref.y) * (1.0 - smoothstep(0.06, 0.18, max(off.r, max(off.g, off.b)))));
    result[id] = float4(lerp(old.rgb, c, w), old.a);
#endif
}
