// The mean colour of pictures the title's materials name by their slots in its view heap, which is bound here
// (`screenprobes/means.rs`, `LARP_SWRT_LIGHT=title`). An ask a group.
cbuffer K : register(b0) {
    // The asks, and the null slot that ends the title's.
    uint live; uint null_slot;
};
// 32 bytes an ask: slot, how, six words more. How 0: the mean of the whole picture. 1: a table of tints, 16 columns a byte each in
// four words, then the row. 2: the mean of (texel * colour) ^ exponent, a colour and three exponents.
// 3: the light that comes through by the picture's alpha, two constants. 4: the mean of the texels whose alpha is a constant at least.
ByteAddressBuffer asks : register(t0); // reach: live * 32
// What each slot shows, a byte for each up to the null slot (`descriptor/host/pictures.rs`): 1 a flat picture, 4 a line.
ByteAddressBuffer kinds : register(t1); // reach: (null_slot + 4) & ~3u
// 16 bytes an ask: the mean, linear; its fourth -1 where there is no picture (yet).
RWByteAddressBuffer means : register(u0); // reach: live * 16
Texture2D<float4> flat_pictures[] : register(t0, space1);
Texture1D<float4> lines[] : register(t0, space2);
SamplerState clamped : register(s0);

groupshared float4 taps[64];
// The light the title's program for hits lets through for each share of a record, in sevenths.
static const float THROUGH[8] = { 0, 0.084, 0.342, 0.684, 0.914, 0.92, 0.92, 0.92 };

// (A slot of another kind must not even be asked its size.)
uint kind_of(uint slot) {
    uint at = min(slot, null_slot);
    return slot >= null_slot ? 0 : (kinds.Load(at & ~3u) >> ((at & 3) * 8)) & 255;
}
// Texel `x` of a line, or of a flat picture's first row.
float4 along(uint slot, bool flat_one, uint x) {
    float4 c;
    [branch] if (flat_one) c = flat_pictures[NonUniformResourceIndex(slot)].Load(int3(x, 0, 0));
    else c = lines[NonUniformResourceIndex(slot)].Load(int2(x, 0));
    return c;
}

[numthreads(64, 1, 1)]
void picture_means(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    uint at = gid.x * 32, slot = asks.Load(at), how = asks.Load(at + 4), kind = 0;
    [branch] if (gid.x < live) kind = kind_of(slot);
    bool flat_one = kind == 1;
    uint w = 0, h = 0, levels = 0;
    [branch] if (flat_one) flat_pictures[NonUniformResourceIndex(slot)].GetDimensions(0, w, h, levels);
    else if (kind == 4) lines[NonUniformResourceIndex(slot)].GetDimensions(0, w, levels);
    // (A null view has no size.)
    float4 tap = 0;
    bool any_one = w != 0;
    [branch] if (any_one && how == 1) {
        // The title's own reading: the low three bits of the width say how long a row is.
        uint k = w & 7, row = 256u >> k, rows = max(w >> (8 - k), 1);
        if (gi < 16) {
            uint column = (asks.Load(at + 8 + (gi & ~3u)) >> ((gi & 3) * 8)) & 255;
            tap = float4(along(slot, flat_one, min(min(asks.Load(at + 24), rows - 1) * row + column, w - 1)).rgb, 1);
        }
    } else if (any_one && flat_one && how >= 3) {
        // (Texel by texel, of a level fine enough to have the pattern of a weave or a print: a mean of the alpha would not do.)
        uint level = min((uint)max((int)firstbithigh(max(w, h)) - 6, 0), max(levels, 1) - 1);
        uint2 size = max(uint2(w, h) >> level, 1);
        float4 c = flat_pictures[NonUniformResourceIndex(slot)].Load(int3(frac(0.5 + gi * float2(0.7548777, 0.5698403)) * size, level));
        float2 k = asfloat(asks.Load2(at + 8));
        tap = how == 3 ? float4(THROUGH[(uint)(7 * saturate(saturate(1 - c.a - k.x) + k.y))].xxx, 1) : c.a >= k.x ? float4(c.rgb, 1) : 0;
    } else if (any_one && flat_one) {
        float2 uv = (float2(gi & 7, gi >> 3) + 0.5) / 8;
        tap = flat_pictures[NonUniformResourceIndex(slot)].SampleLevel(clamped, uv, max(log2(float(max(w, h))) - 3, 0));
        if (how == 2) tap = float4(pow(max(tap.rgb * asfloat(asks.Load3(at + 8)), 1e-6), asfloat(asks.Load3(at + 20))), tap.a);
    } else any_one = false;
    taps[gi] = tap;
    GroupMemoryBarrierWithGroupSync();
    if (gi != 0 || gid.x >= live) return;
    for (uint i = 1; i < 64; i++) tap += taps[i];
    // (Nothing there at all: black, as good as any.)
    tap /= how == 1 ? 16 : how == 4 ? max(tap.a, 1) : 64;
    if (!any_one || !all(tap >= 0 && tap < 1e9)) tap = -1;
    means.Store4(gid.x * 16, asuint(tap));
}
