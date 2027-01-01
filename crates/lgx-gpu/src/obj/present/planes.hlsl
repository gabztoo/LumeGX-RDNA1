// planes.frag for a compute queue: a display plane stretched over a picture of sRGB values, its colours as they are.
// After a change: planes.rs says how to compile it.
[[vk::binding(0)]] [[vk::combinedImageSampler]] Texture2D<float4> plane;
[[vk::binding(0)]] [[vk::combinedImageSampler]] SamplerState edge;
[[vk::binding(1)]] [[vk::image_format("rgba8")]] RWTexture2D<float4> picture;
struct Push {
    // The part shown, in texels: left, top, right, bottom.
    float4 part;
    // Texels of the plane for each pixel.
    float2 each;
    // The picture's pixels.
    uint2 size;
};
[[vk::push_constant]] Push push;

float4 shown(float2 at) {
    float2 across;
    plane.GetDimensions(across.x, across.y);
    if (max(push.each.x, push.each.y) <= 1.5)
        return plane.SampleLevel(edge, clamp(at, push.part.xy + 0.5, push.part.zw - 0.5) / across, 0.0);
    // Scaled down further: the mean of a box, as planes.frag has it.
    float2 reach = 0.5 * max(push.each - 0.5, 1.0), from = at - reach, to = at + reach;
    int2 first = int2(floor(from)), last = int2(ceil(to)) - 1;
    float4 sum = 0.0;
    float weight = 0.0;
    for (int y = first.y; y <= last.y; y++) {
        for (int x = first.x; x <= last.x; x++) {
            float2 share = max(min(to, float2(x, y) + 1.0) - max(from, float2(x, y)), 0.0);
            float w = share.x * share.y;
            sum += w * plane.Load(int3(clamp(int2(x, y), int2(push.part.xy), int2(push.part.zw) - 1), 0));
            weight += w;
        }
    }
    return sum / max(weight, 1e-6);
}

[numthreads(8, 8, 1)]
void main(uint2 pixel : SV_DispatchThreadID) {
    if (any(pixel >= push.size))
        return;
    float4 over = shown(push.part.xy + (float2(pixel) + 0.5) * push.each);
    // (Most of the screen has nothing of the interface.)
    if (any(over != 0.0))
        picture[pixel] = saturate(over + picture[pixel] * (1.0 - over.a));
}
