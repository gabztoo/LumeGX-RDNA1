// Packs a texture into BC1 or BC3, one block a thread: ours, for cards whose compiler refuses the
// title's two programs of this (`packbc.rs`). It takes their views and constants:
//
//   the table `ud[1].x`: the texture to pack at byte 0; the packed blocks, one texel each, at byte 64
//   (BC1) or 32 (BC3); its constants at byte 96 or 64: one texel's size in the texture's coordinates,
//   and at byte 8 whether colours are stored as sRGB.
//
// Plain on purpose: every loop is written out and no array is read at a place found while the
// program runs. The colours lie on the line through their mean along which they spread most.
//
//   dxc -T cs_6_6 -E main -D BC3=0|1
#include "view_heap_layout.hlsli"

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };
ByteAddressBuffer table_lists : register(t252, space1);
SamplerState nearest : register(s0, space0);

#if BC3
#define PACKED 32u
#define CONSTANTS 64u
#define BLOCK uint4
#else
#define PACKED 64u
#define CONSTANTS 96u
#define BLOCK uint2
#endif

uint entry(uint at) { return table_lists.Load(((ud[1].x + at) >> 5) << 2); }
uint view(uint at) { return min(entry(at), NULL_SLOT); }

float3 stored(float3 c, bool srgb)
{
    const float3 bent = 1.055 * pow(max(c, 0.0031308), 1.0 / 2.4) - 0.055;
    return saturate(srgb ? select(c > 0.0031308, bent, 12.92 * c) : c);
}

int apart(int3 a, int3 b)
{
    const int3 d = a - b;
    return dot(d, d);
}

// The 565 number of a colour, and the colour the card makes of it.
uint coded(float3 c)
{
    const uint3 q = uint3(round(c * float3(31.0, 63.0, 31.0)));
    return q.x << 11 | q.y << 5 | q.z;
}
int3 shown(uint c)
{
    const uint3 q = uint3(c >> 11, c >> 5 & 63u, c & 31u);
    return int3(q.x << 3 | q.x >> 2, q.y << 2 | q.y >> 4, q.z << 3 | q.z >> 2);
}

// Endpoints and indices of the 16 colours. `clear`: three colours and black, which the card shows
// as see-through.
uint2 colours(float3 texel[16], bool clear)
{
    uint i;
    float3 mean = 0.0;
    [unroll] for (i = 0u; i < 16u; i++) mean += texel[i];
    mean /= 16.0;
    float3 squares = 0.0;
    float3 mixed = 0.0; // rg, rb, gb
    [unroll] for (i = 0u; i < 16u; i++)
    {
        const float3 d = texel[i] - mean;
        squares += d * d;
        mixed += d.xxy * d.yzz;
    }
    // The spread's main direction, from the row of the channel that varies most (which no direction
    // at right angles to the main one can be).
    float3 along = squares.x >= squares.y && squares.x >= squares.z ? float3(squares.x, mixed.x, mixed.y)
        : squares.y >= squares.z ? float3(mixed.x, squares.y, mixed.z) : float3(mixed.y, mixed.z, squares.z);
    [unroll] for (i = 0u; i < 6u; i++)
    {
        along = float3(dot(along, float3(squares.x, mixed.xy)), dot(along, float3(mixed.x, squares.y, mixed.z)),
                       dot(along, float3(mixed.yz, squares.z)));
        along /= max(max(max(abs(along.x), abs(along.y)), abs(along.z)), 1e-20);
    }
    along /= max(length(along), 1e-10);
    float least = 0.0;
    float most = 0.0;
    [unroll] for (i = 0u; i < 16u; i++)
    {
        const float at = dot(texel[i] - mean, along);
        least = min(least, at);
        most = max(most, at);
    }
    const uint one = coded(saturate(mean + along * most));
    const uint other = coded(saturate(mean + along * least));
    // Four colours where the first number is the larger, three and black where it is not.
    const uint first = clear ? min(one, other) : max(one, other);
    const uint second = clear ? max(one, other) : min(one, other);
    const int3 a = shown(first);
    const int3 b = shown(second);
    const int3 c = clear ? (a + b) / 2 : (2 * a + b) / 3;
    const int3 d = clear ? int3(0, 0, 0) : (a + 2 * b) / 3;
    uint which = 0u;
    [unroll] for (i = 0u; i < 16u; i++)
    {
        const int3 t = int3(round(texel[i] * 255.0));
        const int4 off = int4(apart(t, a), apart(t, b), apart(t, c), apart(t, d));
        const int near = min(min(off.x, off.y), min(off.z, off.w));
        // (a black texel beside a black endpoint is the see-through one, as the title has it)
        which |= (near == off.w ? 3u : near == off.x ? 0u : near == off.y ? 1u : 2u) << (2u * i);
    }
    // (four colours of one number would be read as three and black)
    return uint2(first | second << 16, first == second && !clear ? 0u : which);
}

// Eight steps from the most opaque to the least.
uint2 opacity(float alpha[16])
{
    uint i;
    float least = 1.0;
    float most = 0.0;
    [unroll] for (i = 0u; i < 16u; i++)
    {
        least = min(least, alpha[i]);
        most = max(most, alpha[i]);
    }
    const uint first = uint(round(saturate(most) * 255.0));
    const uint second = uint(round(saturate(least) * 255.0));
    uint2 packed = uint2(first | second << 8, 0u);
    if (first > second)
    {
        const float scale = 7.0 / (float(first) - float(second));
        [unroll] for (i = 0u; i < 16u; i++)
        {
            const uint down = uint(clamp(round((float(first) - saturate(alpha[i]) * 255.0) * scale), 0.0, 7.0));
            const uint code = down == 0u ? 0u : down == 7u ? 1u : down + 1u;
            const uint at = 16u + 3u * i;
            if (at < 32u) packed.x |= code << at;
            if (at == 31u) packed.y |= code >> 1;
            if (at > 31u) packed.y |= code << (at - 32u);
        }
    }
    return packed;
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    // (the constants lie in the title's heap, or in a view of their own: README.md of the replacements)
    const uint e = entry(CONSTANTS);
    const bool in_heap = (e >> 31) != 0u;
    ByteAddressBuffer constants = ResourceDescriptorHeap[min(in_heap ? HEAP_VIEW_SLOT : e, NULL_SLOT)];
    const uint3 given = constants.Load3(in_heap ? e << 4 : 0u);
    const bool srgb = asfloat(given.z) != 0.0;
    Texture2D<float4> from = ResourceDescriptorHeap[view(0u)];
    const float2 at = asfloat(given.x) * (float2(id.xy * 4u) + 0.5);

    const float4 r[4] = { from.GatherRed(nearest, at), from.GatherRed(nearest, at, int2(2, 0)),
                          from.GatherRed(nearest, at, int2(0, 2)), from.GatherRed(nearest, at, int2(2, 2)) };
    const float4 g[4] = { from.GatherGreen(nearest, at), from.GatherGreen(nearest, at, int2(2, 0)),
                          from.GatherGreen(nearest, at, int2(0, 2)), from.GatherGreen(nearest, at, int2(2, 2)) };
    const float4 b[4] = { from.GatherBlue(nearest, at), from.GatherBlue(nearest, at, int2(2, 0)),
                          from.GatherBlue(nearest, at, int2(0, 2)), from.GatherBlue(nearest, at, int2(2, 2)) };
    const float4 a[4] = { from.GatherAlpha(nearest, at), from.GatherAlpha(nearest, at, int2(2, 0)),
                          from.GatherAlpha(nearest, at, int2(0, 2)), from.GatherAlpha(nearest, at, int2(2, 2)) };
    // A gather's four texels: x below left, y below right, z above right, w above left.
    float3 texel[16];
    float alpha[16];
    [unroll] for (uint q = 0u; q < 4u; q++)
    {
        const uint i = (q & 1u) * 2u + (q >> 1) * 8u;
        texel[i] = stored(float3(r[q].w, g[q].w, b[q].w), srgb);
        texel[i + 1u] = stored(float3(r[q].z, g[q].z, b[q].z), srgb);
        texel[i + 4u] = stored(float3(r[q].x, g[q].x, b[q].x), srgb);
        texel[i + 5u] = stored(float3(r[q].y, g[q].y, b[q].y), srgb);
        alpha[i] = a[q].w;
        alpha[i + 1u] = a[q].z;
        alpha[i + 4u] = a[q].x;
        alpha[i + 5u] = a[q].y;
    }
    RWTexture2D<BLOCK> to = ResourceDescriptorHeap[view(PACKED)];
#if BC3
    to[id.xy] = uint4(opacity(alpha), colours(texel, false));
#else
    const float4 least = min(min(a[0], a[1]), min(a[2], a[3]));
    to[id.xy] = colours(texel, min(min(least.x, least.y), min(least.z, least.w)) < 1.0);
#endif
}
