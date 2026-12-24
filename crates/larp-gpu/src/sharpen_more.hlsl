// The second sharpening pass of ours, for strengths above 1 (sharpen.rs, "Above 1").
// The cross of four neighbours and the limit of the lobe follow AMD's Robust Contrast Adaptive
// Sharpening (FidelityFX FSR 1, Copyright (c) 2021 Advanced Micro Devices, Inc., MIT: see NOTICE).
// Of ours: it works on brightness alone, so that no colour shifts; on its square root in linear HDR,
// where no value is a ceiling, so that the picture's scale does not matter; and the result stays
// near the range of the five pixels.
cbuffer Constants : register(b0) {
    float strength; // over 0, to 1
    uint width;
    uint height;
};
Texture2D<float4> from : register(t0);
RWTexture2D<float4> to : register(u0);

float bright(float3 c) {
    float y = dot(max(c, 0.0), float3(0.2126, 0.7152, 0.0722));
#if HDR
    y = sqrt(y);
#endif
    return y;
}
float at(int2 p) {
    return bright(from.Load(int3(clamp(p, int2(0, 0), int2(width, height) - 1), 0)).rgb);
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (id.x >= width || id.y >= height) return;
    int2 p = int2(id.xy);
    float4 c = from.Load(int3(p, 0));
    float e = bright(c.rgb);
    float n = at(p - int2(0, 1)), s = at(p + int2(0, 1)), w = at(p - int2(1, 0)), o = at(p + int2(1, 0));
    float least = min(min(n, s), min(w, o)), most = max(max(n, s), max(w, o));
    float low = min(least, e), high = max(most, e);
    // Black, and what is no number or no end, stay as they are.
    if (e > 1e-4 && high < 1e4) {
        // RCAS's limits: at most 3/16, and no further than black (and white, where there is one).
        float lobe = min(0.1875, least / max(4.0 * most, 1e-6));
#if !HDR
        lobe = min(lobe, saturate(1.0 - most) / max(4.0 - 4.0 * least, 1e-6));
#endif
        lobe *= strength;
        float y = (e - lobe * (n + s + w + o)) / (1.0 - 4.0 * lobe);
        // No halo: a small part of the range past its ends. A lone bright pixel gets no brighter,
        // a lone dark one no darker.
        float range = high - low;
        float up = 0.1 * saturate(4.0 * (1.42 * most / e - 1.0));
        float down = 0.15 * saturate(4.0 * (1.42 * e / max(least, 1e-6) - 1.0));
        y = clamp(y, max(low - down * range, 0.0), high + up * range);
#if HDR
        float by = 1.0 + (y - e) / e; // exactly 1 where nothing changes
        c.rgb *= by * by;
#else
        c.rgb = saturate(c.rgb + (y - e));
#endif
    }
    to[p] = c;
}
