// 577248728544d74b, compute: CS_ApplyCombinedDeferred, the fog and the clouds laid over the lit picture at every pixel.
// 8 x 8 threads, one console wave of 64.
//
// Written by hand from the console listing (addresses below). What is not the console's:
// - Where the four texels of the far fog round the pixel all have the pixel's distance, one filtered sample of them,
//   in place of the four moved by noise. The console leaves the noise to the passes after it to smooth; the filtered
//   sample is what they come to. All other pixels, edges and what is near, take the console's samples.
// - Its body stands twice, for the pixels whose bit of the mask (frame +0x8e0) is clear (0x114-0xc00) and for the
//   others (0xc0c-0x1748), the second only where the second depth (own +0xa0) is no farther than the first. The two
//   are the same instructions but for one test, which `masked` stands for; here it is one body.
// - Its samples of the far fog take a level of detail from the pixels beside them. The three textures have one level
//   and the sampler takes the nearest texel in any case, so level 0 is the same texel; the translation works the
//   derivatives out of other lanes for every sample.
//
// - Four samples of the far fog round the pixel, moved by noise (frame +0x960) by less where the fog is thick (0x180-
//   0x244): the mean of those whose distance is within a quarter of the pixel's (0x38c-0x6ac).
// - With none: the first four such of nine places round the pixel (0x6b8-0x9e0), and with none of those the fog
//   volume at the pixel (0x9ec-0xa7c).
// - The sky's pixels take the distance at which the view leaves the cloud layer (0x258-0x380).
// - A material's own share of the fog, where the picture's surfaces ask for one (0xab8-0xbfc).
#include "fog_views.hlsli"

SamplerState linear_clamp : register(s0, space0);
SamplerState point_clamp : register(s1, space0);

static const float LEAST = asfloat(0x3727c5acu);

static const float2 PLACES[9] = {
    float2(-0.5, 0.5), float2(0.5, 0.5), float2(0.5, -0.5), float2(-0.5, -0.5), float2(-0.5, 0.0),
    float2(0.0, 0.5), float2(0.5, 0.0), float2(0.0, -0.5), float2(0.0, 0.0) };

uint element(Raw r, uint at)
{
    const uint sum = at + r.base;
    ByteAddressBuffer b = bytes_of(r);
    return b.Load((int)at < 0 ? at : sum);
}

// Whether far fog found at the distances `found` is a pixel's that looks `held` far: within a quarter.
bool4 agrees(float4 found, float held, float beyond)
{
    precise float4 apart = abs(found - held);
    apart = select(and(beyond < held, !(beyond >= found)), 0.0, apart);
    return asfloat(0x3e800000u) > apart * (1.0 / max(LEAST, found));
}

[WaveSize(64)]
[numthreads(8, 8, 1)]
void main(uint3 group : SV_GroupID, uint3 thread : SV_GroupThreadID)
{
    const uint2 pixel = group.xy * 8u + thread.xy;

    const Raw frame_view = raw_view(FRAME + 288u, true);
    const Raw own_view = raw_view(OWN, true);
    const Raw fog_view = raw_view(FRAME + 3232u, false);
    ByteAddressBuffer frame = bytes_of(frame_view);
    ByteAddressBuffer own = bytes_of(own_view);
    ByteAddressBuffer fog = bytes_of(fog_view);

    const uint2 mask_at = min(frame.Load2(frame_view.base + 900u) - 1u, uint2(pixel.x, pixel.y >> 4));
    const uint mask_bit = 1u << (pixel.y & 15u);
    Texture2D<uint4> masks = ResourceDescriptorHeap[view(FRAME + 2272u)];
    const bool masked = (masks.Load(int3(mask_at, 0)).x & mask_bit) != 0u;

    const float4 view_terms = asfloat(fog.Load4(fog_view.base + 416u));
    Texture2D<float4> depths = ResourceDescriptorHeap[view(OWN + 32u)];
    const float depth = depths.Load(int3(pixel, 0)).x;
    const bool sky = 0.0 >= depth;
    const precise float distance = view_terms.z * (1.0 / ((view_terms.w + 1.0) - depth));

    precise float3 light = 0.0;
    precise float3 kept = 1.0;
    bool covered = true;
    [branch] if (masked)
    {
        const float2 terms = asfloat(own.Load2(own_view.base + 8u));
        Texture2D<float4> second = ResourceDescriptorHeap[view(OWN + 160u)];
        const precise float other = terms.x * (1.0 / ((terms.y + 1.0) - second.Load(int3(pixel, 0)).x));
        covered = !(other > distance);
    }

    [branch] if (covered)
    {
        const precise float2 uv = asfloat(own.Load2(own_view.base + 76u)) * (0.5 + float2(pixel));
        Texture2D<float4> far_kept = ResourceDescriptorHeap[view(OWN + 96u)];
        Texture2D<float4> far_light = ResourceDescriptorHeap[view(OWN + 64u)];
        Texture2D<float4> far_distance = ResourceDescriptorHeap[view(OWN + 128u)];

        // The distance the samples are held to.
        precise float held = distance;
        [branch] if (sky)
        {
            const float radius = asfloat(fog.Load(fog_view.base + 2332u));
            const Raw layer_view = raw_view(OWN + 224u, false);
            const float height = asfloat(bytes_of(layer_view).Load(layer_view.base + 200u));
            const precise float2 ndc = float2(mad(uv.x, 2.0, -1.0), mad(uv.y, -2.0, 1.0));
            const precise float up = ((radius + 1.0) + max(height, 0.0)) - height;
            const float3 row_x = asfloat(own.Load3(own_view.base + 16u));
            const float3 row_y = asfloat(own.Load3(own_view.base + 28u));
            const float3 row_z = asfloat(own.Load3(own_view.base + 40u));
            const precise float dx = mad(row_x.x, ndc.x, mad(ndc.y, row_x.y, row_x.z));
            const precise float dy = mad(row_y.x, ndc.x, mad(ndc.y, row_y.y, row_y.z));
            const precise float dz = mad(row_z.x, ndc.x, mad(ndc.y, row_z.y, row_z.z));
            const precise float inside = mad(up, up, -(radius * radius));
            const precise float b = mad(up, dz, up * dz);
            const precise float a = mad(dz, dz, mad(dx, dx, dy * dy));
            const precise float root = mad(b, b, (-4.0 * a) * inside);
            precise float2 cuts = -1.0;
            if (0.0 <= root && (a < 0.0 || a > 0.0))
            {
                const precise float over = 1.0 / (a + a);
                cuts = float2(-b - sqrt(root), sqrt(root) - b) * over;
            }
            held = 0.0 > cuts.x && 0.0 > cuts.y ? radius + radius : min(min(radius + radius, cuts.x), cuts.y);
        }

        const float beyond = asfloat(own.Load(own_view.base + 56u));
        precise float count = 0.0;
        [branch] if (all(agrees(far_distance.GatherRed(linear_clamp, uv), held, beyond)))
        {
            light = far_light.SampleLevel(linear_clamp, uv, 0.0).xyz;
            kept = far_kept.SampleLevel(linear_clamp, uv, 0.0).xyz;
            count = 1.0;
        }
        else
        {
            // How far the four samples are moved.
            const float2 texel = asfloat(fog.Load2(fog_view.base + 432u));
            const float2 widths = asfloat(fog.Load2(fog_view.base + 1264u));
            const float3 widening = asfloat(fog.Load3(fog_view.base + 1280u));
            const precise float4 around = mad(3.0, far_kept.GatherAlpha(linear_clamp, uv), 1.0);
            const precise float thin =
                mad(asfloat(0xbeaaaaabu), min(3.0, -1.0 + max(max(max(around.x, around.y), around.z), around.w)), 1.0);
            const precise float width =
                mad(mad(widening.x - widths.y, saturate(mad(distance, widening.y, widening.z)), widths.y - widths.x), thin,
                    widths.x);
            Texture2DArray<float4> noise = ResourceDescriptorHeap[view(FRAME + 2400u)];
            const float turn = float(frame.Load(frame_view.base + 1520u) & 15u);
            const uint2 tile = pixel & 63u;
            const precise float2 step =
                texel * (frac(mad(asfloat(0x3f1e377au), turn,
                                  float2(noise.Load(int4(tile, 0, 0)).x, noise.Load(int4(tile.yx, 0, 0)).x))) * width);

            const precise float4 places = float4(mad(float2(-0.5, 0.5), step.x, uv.x), mad(float2(0.5, -0.5), step.y, uv.y));
            const float4 found = float4(far_distance.SampleLevel(point_clamp, places.xz, 0.0).x,
                                        far_distance.SampleLevel(point_clamp, places.yz, 0.0).x,
                                        far_distance.SampleLevel(point_clamp, places.yw, 0.0).x,
                                        far_distance.SampleLevel(point_clamp, places.xw, 0.0).x);
            const bool4 near = agrees(found, held, beyond);
            [branch] if (any(near))
            {
                [branch] if (near.x)
                {
                    light = far_light.SampleLevel(point_clamp, places.xz, 0.0).xyz;
                    kept = far_kept.SampleLevel(point_clamp, places.xz, 0.0).xyz;
                    count = 1.0;
                }
                else
                    kept = 0.0;
                [branch] if (near.y)
                {
                    light += far_light.SampleLevel(point_clamp, places.yz, 0.0).xyz;
                    kept += far_kept.SampleLevel(point_clamp, places.yz, 0.0).xyz;
                    count += 1.0;
                }
                [branch] if (near.z)
                {
                    light += far_light.SampleLevel(point_clamp, places.yw, 0.0).xyz;
                    kept += far_kept.SampleLevel(point_clamp, places.yw, 0.0).xyz;
                    count += 1.0;
                }
                [branch] if (near.w)
                {
                    light += far_light.SampleLevel(point_clamp, places.xw, 0.0).xyz;
                    kept += far_kept.SampleLevel(point_clamp, places.xw, 0.0).xyz;
                    count += 1.0;
                }
            }
            else
            {
                kept = 0.0;
                [loop] for (uint n = 0u; n < 9u && count != 4.0; ++n)
                {
                    const precise float2 at = mad(texel, PLACES[n] + PLACES[n], uv);
                    const float there = far_distance.SampleLevel(point_clamp, at, 0.0).x;
                    const precise float off = abs(there - held) * (1.0 / max(LEAST, there));
                    [branch] if (asfloat(0x3e800000u) > off)
                    {
                        light += far_light.SampleLevel(point_clamp, at, 0.0).xyz;
                        kept += far_kept.SampleLevel(point_clamp, at, 0.0).xyz;
                        count += 1.0;
                    }
                }
            }
        }

        const Raw scale_view = raw_view(FRAME + 192u, true);
        const float2 scales = asfloat(bytes_of(scale_view).Load2(scale_view.base));
        [branch] if (count > 0.0)
        {
            const precise float share = 1.0 / count;
            light *= share;
            kept *= share;
        }
        else
        {
            const Raw volume_view = raw_view(FRAME + 256u, true);
            ByteAddressBuffer volume = bytes_of(volume_view);
            const float reach = asfloat(volume.Load(volume_view.base + 576u));
            const float2 slices = asfloat(volume.Load2(volume_view.base + 592u));
            const precise float3 at =
                float3(uv, slices.x * log2(mad(saturate(held * (1.0 / reach)), slices.y, 1.0)));
            Texture3D<float4> volume_light = ResourceDescriptorHeap[view(FRAME + 2496u)];
            Texture3D<float4> volume_kept = ResourceDescriptorHeap[view(FRAME + 1216u)];
            light = scales.y * volume_light.SampleLevel(point_clamp, at, 0.0).xyz;
            kept = volume_kept.SampleLevel(point_clamp, at, 0.0).xyz;
        }
        light = scales.y * (scales.x * light);

        // A surface's own share.
        [branch] if (!sky)
        {
            const float4 own_share = asfloat(fog.Load4(fog_view.base + 2944u));
            Texture2D<float4> surfaces = ResourceDescriptorHeap[view(FRAME + 2208u)];
            const uint2 id = uint2(255.0 * surfaces.Load(int3(pixel, 0)).zw);
            const uint surface = (id.y << 8) | id.x;
            [branch] if (surface != 65535u && own_share.x > 0.0)
            {
                const uint material = element(raw_view(FRAME + 512u, true), surface * 48u + 12u) >> 16;
                [branch] if ((element(raw_view(FRAME + 32u, true), material * 32u + 4u) & 0x8004u) == 4u)
                {
                    Texture2D<uint4> others = ResourceDescriptorHeap[view(FRAME + 736u)];
                    [branch] if (((others.Load(int3(mask_at, 0)).x & mask_bit) != 0u) == masked)
                    {
                        const precise float full =
                            mad(own_share.y + -1.0,
                                saturate((distance - own_share.z) *
                                         (1.0 / max(asfloat(0x38d1b717u), own_share.w - own_share.z))),
                                1.0);
                        light = mad(-full, own_share.x, 1.0) * light;
                        kept = mad(own_share.x * full, 1.0 - kept, kept);
                    }
                }
            }
        }
    }

    RWTexture2D<float4> picture = ResourceDescriptorHeap[view(OWN + 192u)];
    const float4 lit = picture[pixel];
    precise float4 result;
    result.xyz = mad(lit.xyz, kept, light);
    const precise float brightness = mad(asfloat(0x3d93a92au), light.z,
                                         mad(asfloat(0x3e59999au), light.x, asfloat(0x3f372474u) * light.y));
    result.w = mad(lit.w, max(max(kept.x, kept.y), kept.z), brightness);
    picture[pixel] = result;
}
