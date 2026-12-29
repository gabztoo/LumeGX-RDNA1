// The rays of the screen probes to the picture their filter reads: what the title's own step between the two does, for the few rays a probe
// has here, as `every_keep` leaves them (`swrt_every.hlsli`, `screenprobes/inject.rs`). By its rule each of a probe's 8 x 8 directions takes
// the mean of the rays about it, weighed by how near they are, and where none is near the nearest one's light; the same for how far they went.
cbuffer C : register(b0) {
    uint probes;
    uint row;          // groups in a row of the dispatch
    uint weighed;      // whether the exposure is bound (the back's rays are weighed by how bright they are on it)
    uint each;         // the rays a probe has: 4, 8, 16, 32 or 64
};
ByteAddressBuffer rays : register(t0);      // reach: probes * 512
ByteAddressBuffer records : register(t1);   // reach: probes * 12
ByteAddressBuffer scale : register(t2);     // reach: 4
Texture2D<float> exposure : register(t3);
RWByteAddressBuffer backs : register(u0);   // reach: probes * 4
RWTexture2D<uint> light : register(u1);
RWTexture2D<float> far : register(u2);
RWByteAddressBuffer means : register(u3);   // reach: probes * 4

// A ray is two words: the light, R9G9B9E5; how far it went, in metres (a half; 0: it has no answer, and nothing else is read of it), whether
// it went behind the surface (bit 15), and where in its block of the half sphere it was drawn, in 256ths (8 and 8 bits).
static const uint PLACES = 64, BEHIND = 1u << 15, THROUGH = 1u << 26;
static const float MOST = 65408, HALF_MOST = 65504;

groupshared float4 ray_light[PLACES];       // w: how far
groupshared float4 ray_way[PLACES];         // about the surface's normal; w: 1 over the surface, -1 behind it, 0 none

float3 un_e5(uint w) { return float3(w & 511, (w >> 9) & 511, (w >> 18) & 511) * exp2(float(w >> 27) - 24); }
uint e5(float3 c) {
    c = clamp(c, 0, MOST);
    float m = max(max(c.x, c.y), max(c.z, asfloat(0x37800000)));
    uint e = (asuint(m) + 0x07804000u) & 0x7f800000u;
    float ef = asfloat(e);
    return (asuint(c.z + ef) << 18) | ((e << 4) + 0x10000000u) | (asuint(c.y + ef) << 9) | (asuint(c.x + ef) & 0x1ffu);
}
// A place on the 8 x 8 parts as a direction about the normal, equal in area. (The normal itself is not needed: the rays and the parts turn
// with it alike.)
float3 way_of(float2 t) {
    t = t * 0.25 - 1;
    float2 p = float2(t.x + t.y, t.x - t.y) * 0.5, a = abs(p);
    float r = 1 - abs(1 - a.x - a.y), turn = r > 0 ? ((a.y - a.x) / r + 1) * 0.785398185 : 0, k = sqrt(max(2 - r * r, 0)) * r;
    return float3((p.x < 0 ? -k : k) * cos(turn), (p.y < 0 ? -k : k) * sin(turn), 1 - r * r);
}

[numthreads(8, 8, 1)]
void inject(uint3 group : SV_GroupID, uint gi : SV_GroupIndex, uint2 texel : SV_GroupThreadID) {
    uint probe = group.y * row + group.x;
    // (The last row of groups goes past the probes. By a branch: a choice of two values reads for both, and past a buffer's end.)
    uint3 rec = uint3(0, asuint(-1.0), 0);
    uint2 w = 0;
    [branch] if (probe < probes) {
        rec = records.Load3(probe * 12);
        if (gi < each) w = rays.Load2((probe * PLACES + gi) * 8);
    }
    float went = f16tof32(w.y & 0x7fff);
    uint2 block = uint2(each >= 64 ? 1 : each >= 16 ? 2 : 4, each >= 32 ? 1 : each >= 8 ? 2 : 4);
    float2 at = (float2(gi % (8 / block.x), gi / (8 / block.x)) + (float2(w.y >> 16 & 255, w.y >> 24) + 0.5) / 256) * block;
    ray_way[gi] = went > 0 ? float4(way_of(at), (w.y & BEHIND) != 0 ? -1 : 1) : 0;
    ray_light[gi] = went > 0 ? float4(min(un_e5(w.x), HALF_MOST), went) : 0;
    GroupMemoryBarrierWithGroupSync();
    [branch] if (asfloat(rec.y) < 0) return;   // (No probe.)

    float3 dir = way_of(float2(texel) + 0.5);
    float4 sum = 0, nearest = 0;
    float shares = 0, best = 0;
    uint i;
    [loop] for (i = 0; i < each; i++) {
        float c = ray_way[i].w > 0 ? saturate(dot(ray_way[i].xyz, dir)) : 0, share = saturate(64 * (c - 0.984375));
        if (c > best) { best = c; nearest = ray_light[i]; }
        sum += ray_light[i] * share;
        shares += share;
    }
    if (shares > 0) nearest = sum / shares;
    uint2 to = uint2(probe & 255, probe >> 8) * 8 + texel;
    light[to] = e5(nearest.rgb);
    far[to] = nearest.w;

    [branch] if (gi != 0) return;
    // The mean over the surface; and the light from behind for what lets it through: from right behind nothing yet, and what is bright on the
    // picture counts less. A probe with no ray behind it has its front's mean there.
    float bright = asfloat(scale.Load(0)) * (weighed != 0 ? exposure[uint2(0, 0)] : 0) * 0.01;
    float4 front = 0, back = 0;
    [loop] for (i = 0; i < each; i++) {
        float4 l = ray_light[i];
        front += float4(l.rgb, 1) * (ray_way[i].w > 0);
        float3 c = l.rgb * saturate((l.w - 0.1) * 10);
        back += float4(c, 1) * (ray_way[i].w < 0) / (1 + dot(c, float3(0.2125, 0.7154, 0.0721)) * bright);
    }
    uint mean = e5(front.w > 0 ? front.rgb / front.w : 0);
    means.Store(probe * 4, mean);
    if ((rec.x & THROUGH) != 0) backs.Store(probe * 4, back.w > 0 ? e5(back.rgb / back.w) : mean);
}
