// What each lamp's pictures let through of its light (LARP_PROBE_LAMP_PICTURES), for the lamps' level
// (`lamp_picture`, screenprobes_lamps.hlsli). The title's light programs multiply a lamp's light by its projector's
// picture where the surface lies in it, and its diffuse light by its emitter's at a strength of the lamp's own; the
// level takes the mean of each: a cube's (a point, a tube) over the sphere, a flat one's over the spot's cone by the
// cone's falloff, or whole (a rectangle). The pictures are found as the title finds them, by the record's number of a
// slot in its view heap, which is bound here. A lamp a group.
cbuffer K : register(b0) {
    // The lamps of this frame (the records past them are leftovers, whose slots may show anything), the null slot that
    // ends the title's, the frame.
    uint live; uint null_slot; uint frame;
};
ByteAddressBuffer lamps : register(t0); // reach: live * 512
// What each slot shows, a byte for each up to the null slot (`descriptor/host/pictures.rs`): 1 a flat picture, 2 a cube.
ByteAddressBuffer kinds : register(t1); // reach: (null_slot + 4) & ~3u
// 32 bytes a lamp: the projector's mean and the frame, the emitter's mean.
RWByteAddressBuffer means : register(u0); // reach: live * 32
Texture2D<float4> flat_pictures[] : register(t0, space1);
TextureCube<float4> cube_pictures[] : register(t0, space2);
SamplerState clamped : register(s0);
SamplerState bordered : register(s1);

// As before for a picture that is not there (a null view has no size).
static const float PROJECTOR_SHARE = 0.3;
static const uint TAPS = 256;

float half_at(uint at, uint b) {
    uint w = lamps.Load(at + (b & ~3u));
    return f16tof32((b & 2) != 0 ? w >> 16 : w);
}

// With a second colour (`tint`) the picture's red is how much passes and its green which of the two colours.
float3 tinted(float3 c, uint tint) {
    return tint != 0 ? saturate(float3(tint & 255, (tint >> 8) & 255, tint >> 16) / 255.0 + 1 - c.g) * c.r : c;
}
// The picture of tap `k`, over the sphere.
float3 cube_tap(uint slot, uint k, float size) {
    float z = 1 - (2 * k + 1) / float(TAPS), turn = k * 2.39996323, s = sqrt(1 - z * z);
    return cube_pictures[NonUniformResourceIndex(slot)].SampleLevel(clamped, float3(s * cos(turn), s * sin(turn), z), max(log2(size) - 3, 0)).rgb;
}
float2 square_tap(uint k) { return (float2(k & 15, k >> 4) + 0.5) / 16; }
// Over the whole picture.
float3 flat_tap(uint slot, uint k, float size) {
    return flat_pictures[NonUniformResourceIndex(slot)].SampleLevel(clamped, square_tap(k), max(log2(size) - 4, 0)).rgb;
}
// Over the cone of a spot whose record is at `at`; w: the cone's falloff there. Black past the picture's edge.
float4 cone_tap(uint slot, uint at, uint k, float size, uint tint) {
    float2 q = square_tap(k), scale = float2(half_at(at, 0x70), half_at(at, 0x72));
    float outer = saturate(half_at(at, 0x28)), rim = max(half_at(at, 0x2a), 1e-4);
    float c = lerp(outer, 1, q.x), turn = 6.2831853 * q.y;
    float t = saturate(c * half_at(at, 28) + half_at(at, 30)), tt = t * t;
    float falloff = t * saturate(t - tt + tt * tt * (3 - 2 * tt));
    float off = sqrt(max(1 - c * c, 0)) / max(c, 1e-4) * outer / rim;
    float2 uv = 0.5 + 0.5 * scale * off * float2(cos(turn), -sin(turn));
    float level = max(log2(max(size * max(abs(scale.x), abs(scale.y)), 1)) - 6, 0);
    return float4(tinted(flat_pictures[NonUniformResourceIndex(slot)].SampleLevel(bordered, uv, level).rgb, tint) * falloff, falloff);
}
// (A slot that shows another kind of view must not even be asked its size: the slot is looked at behind a branch alone.
// Neither buffer has an end: the slot is held to the table's.)
float size_of(uint slot, bool cube) {
    uint w = 0, h = 0, levels = 0, at = min(slot, null_slot);
    uint kind = (kinds.Load(at & ~3u) >> ((at & 3) * 8)) & 255;
    [branch] if (slot >= null_slot || kind != (cube ? 2u : 1u)) w = 0;
    else if (cube) cube_pictures[NonUniformResourceIndex(slot)].GetDimensions(0, w, h, levels);
    else flat_pictures[NonUniformResourceIndex(slot)].GetDimensions(0, w, h, levels);
    return max(w, h);
}

groupshared float4 projector[64];
groupshared float4 emitter[64];

[numthreads(64, 1, 1)]
void lamp_pictures(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    uint at = gid.x * 512;
    uint a = lamps.Load(at + 0x30) & 0xffffff, b = lamps.Load(at + 0x4c) & 0xffffff;
    uint type = lamps.Load(at + 24) >> 30, tint = lamps.Load(at + 0x40) & 0xffffff;
    float strength = ((lamps.Load(at + 0x54) >> 9) & 255) / 255.0;
    bool cube = type == 0 || type == 2;
    float4 pa = 0, pb = 0;
    [branch] if (gid.x < live && a != 0) {
        float size = size_of(a, cube);
        [branch] if (size > 0) {
            for (uint k = gi; k < TAPS; k += 64) {
                float4 tap = 0;
                [branch] if (cube) tap = float4(tinted(cube_tap(a, k, size), tint), 1);
                else if (type == 1) tap = cone_tap(a, at, k, size, tint);
                else tap = float4(tinted(flat_tap(a, k, size), tint), 1);
                pa += tap;
            }
        }
    }
    [branch] if (gid.x < live && b != 0 && strength > 0) {
        float size = size_of(b, cube);
        [branch] if (size > 0) {
            for (uint k = gi; k < TAPS; k += 64) {
                float3 tap = 0;
                [branch] if (cube) tap = cube_tap(b, k, size);
                else tap = flat_tap(b, k, size);
                pb += float4(tap, 1);
            }
        }
    }
    projector[gi] = pa;
    emitter[gi] = pb;
    GroupMemoryBarrierWithGroupSync();
    if (gi != 0) return;
    for (uint i = 1; i < 64; i++) {
        pa += projector[i];
        pb += emitter[i];
    }
    float3 ma = pa.w > 0 ? pa.rgb / pa.w : (a != 0 ? PROJECTOR_SHARE : 1);
    float3 mb = pb.w > 0 ? lerp(1, pb.rgb / pb.w, strength) : 1;
    if (!all(ma >= 0 && ma < 65504)) ma = PROJECTOR_SHARE;
    if (!all(mb >= 0 && mb < 65504)) mb = 1;
    means.Store4(gid.x * 32, uint4(asuint(ma), frame));
    means.Store4(gid.x * 32 + 16, uint4(asuint(mb), 0));
}
