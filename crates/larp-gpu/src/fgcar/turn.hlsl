// turn.hlsl - the motion vectors for FSR's frame generation in a flick of the camera (fgcar/turn.rs).
// PASS 0, one thread, every frame: are the title's vectors for another view? And keeps this frame's depth at 144 places.
// PASS 1, in a hard turn alone: the title's vectors as they are, or the camera's where they are.
// As MVFG does it (mvfg.hlsl, PASS 1), but for A's depth, which is kept at 144 places and carried on to B.

cbuffer Constants : register(b0)
{
    float4 toA[3];  // from this frame's clip space (no jitter) to the frame's before: of x, y and w what each takes of a row vector
    float4 toB[3];  // and back
    uint2 rsz;      // the size of the depth in use (render pixels)
    uint2 vsz;      // the vectors'
    float2 vscale;  // the vectors to render pixels
    float2 jit;     // texel q shows q + 0.5 - jit
    float2 jitA;    // in the frame before
    float nearp;
    float farp;
    uint inverted;
    uint turning;   // whether the camera turned hard since the frame before
};
Texture2D<float4> depthB : register(t0);
Texture2D<float4> mvB : register(t1);
RWTexture2D<float> kept : register(u0); // 16 x 10: the depth of the frame before, and at (0, 9) whether the vectors are lost
RWTexture2D<float2> vectors : register(u1);

float meters(float d)
{
    const float rz = inverted != 0u ? d : 1.0 - d, n = min(nearp, farp), f = max(nearp, farp);
    return rz <= 0.0 ? 1e5 : ((f > 1e6 || f <= n) ? n / max(rz, 1e-9) : n * f / (n + rz * (f - n)));
}
float3 by_camera(float4 m[3], float2 u, float d)
{
    const float4 p = float4(u.x / float(rsz.x) * 2.0 - 1.0, 1.0 - u.y / float(rsz.y) * 2.0, d, 1.0);
    const float3 c = float3(dot(p, m[0]), dot(p, m[1]), dot(p, m[2]));
    if (c.z < 1e-4)
        return float3(-1e5, -1e5, 1.0);
    return float3(float2(c.x / c.z * 0.5 + 0.5, 0.5 - c.y / c.z * 0.5) * float2(rsz), c.z);
}
bool within(float2 p) { return all(p >= 0.0) && all(p < float2(rsz)); }
float deep(int2 q) { return depthB.Load(int3(clamp(q, int2(0, 0), int2(rsz) - 1), 0)).x; }

#if PASS == 0
[numthreads(1, 1, 1)] void main()
{
    uint seen = 0u, same = 0u, seenA = 0u, fit = 0u;
    for (uint i = 0u; i < 144u; ++i)
    {
        const uint2 cell = uint2(i % 16u, i / 16u);
        const int2 q = int2((float2(cell) + 0.5) / float2(16.0, 9.0) * float2(rsz));
        const float d = deep(q);
        [branch] if (turning != 0u)
        {
            // Do the camera's matrices say what the title's vectors say? (Not of what was outside the frame.)
            const float2 u = float2(q) + 0.5 - jit, to = by_camera(toA, u, d).xy;
            const float2 own = mvB.Load(int3(clamp(int2((float2(q) + 0.5) * float2(vsz) / float2(rsz)), int2(0, 0), int2(vsz) - 1), 0)).xy * vscale;
            const bool in_ = within(to);
            seen += in_ ? 1u : 0u;
            same += in_ && length(to - u - own) < 1.0 + 0.03 * length(own) ? 1u : 0u;
            // And is what was seen there where they say?
            const float before = kept[cell];
            const float3 at = by_camera(toB, float2(q) + 0.5 - jitA, before);
            const float z = meters(before) * at.z;
            const bool inB = within(at.xy);
            seenA += inB ? 1u : 0u;
            fit += inB && abs(meters(deep(int2(floor(at.xy + jit)))) - z) < 0.06 * z + 0.03 ? 1u : 0u;
        }
        kept[cell] = d;
    }
    kept[uint2(0u, 9u)] = same * 6u < seen && seen >= 6u && fit * 5u >= seenA && fit > 0u ? 1.0 : 0.0;
}
#else
// The player, whom the camera goes round `z` metres off: about as far away, and no level surface that goes on to either
// side; low in the picture only below something as near in its middle, or beside that, as a swinging arm is: a fence does
// not reach up there.
// (After MVFG's `body`.)
bool body(int2 q, float d, float z)
{
    if (z < 0.5 || abs(meters(d) - z) > min(0.5, z * 0.3))
        return false;
    const int2 dx = int2(16, 0);
    [unroll] for (int side = -1; side <= 1; side += 2)
        if (max(abs(deep(q + side * dx) - d), abs(deep(q + 2 * side * dx) - d)) < d * 1e-6)
            return false;
    const int2 h = int2(float(rsz.x) * 0.16 / z, 0), u = int2(q.x, rsz.y * 3u / 5u);
    return q.y <= u.y || abs(meters(deep(u)) - z) < 0.5 || abs(meters(deep(u + h)) - z) < 0.5 || abs(meters(deep(u - h)) - z) < 0.5;
}
[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID)
{
    if (any(id.xy >= vsz))
        return;
    const float2 own = mvB.Load(int3(id.xy, 0)).xy;
    float2 m = own;
    [branch] if (kept[uint2(0u, 9u)] != 0.0)
    {
        const float2 q = (float2(id.xy) + 0.5) * float2(rsz) / float2(vsz), u = q - jit;
        const float d = deep(int2(q)), around = length(float2(toA[0].z, toA[1].z)) * min(nearp, farp) / max(length(float2(toA[0].w, toA[1].w)), 1e-5);
        // (The player stays where they are in the picture.)
        m = body(int2(q), d, around) ? float2(0.0, 0.0) : clamp((by_camera(toA, u, d).xy - u) / vscale, -6e4, 6e4);
    }
    vectors[id.xy] = m;
}
#endif
