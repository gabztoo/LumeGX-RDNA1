#version 460
// A display plane stretched over the picture. After a change: planes.rs says how to compile it.
layout(set = 0, binding = 0) uniform sampler2D plane;
layout(push_constant) uniform Push {
    // The part shown, in texels: left, top, right, bottom.
    vec4 part;
    // Texels of the plane for each pixel.
    vec2 step_;
    // Bits 0-1: the colours as they are (0), sRGB to PQ (1), PQ to sRGB (2). Bit 2: nothing under it, alpha means nothing.
    uint way;
    // Nits of SDR white on an HDR screen.
    float white;
};
layout(location = 0) in vec2 uv;
layout(location = 0) out vec4 colour;
// SMPTE ST 2084.
const float M1 = 0.1593017578125, M2 = 78.84375, C1 = 0.8359375, C2 = 18.8515625, C3 = 18.6875;
vec3 to_pq(vec3 nits) {
    vec3 p = pow(clamp(nits / 10000.0, 0.0, 1.0), vec3(M1));
    return pow((C1 + C2 * p) / (1.0 + C3 * p), vec3(M2));
}
vec3 from_pq(vec3 pq) {
    vec3 p = pow(clamp(pq, 0.0, 1.0), vec3(1.0 / M2));
    return pow(max(p - C1, 0.0) / (C2 - C3 * p), vec3(1.0 / M1)) * 10000.0;
}
// Linear light between the BT.709 and BT.2020 primaries (columns).
const mat3 WIDE = mat3(0.6274, 0.0691, 0.0164, 0.3293, 0.9195, 0.0880, 0.0433, 0.0114, 0.8956);
const mat3 NARROW = mat3(1.6605, -0.1246, -0.0182, -0.5876, 1.1329, -0.1006, -0.0728, -0.0083, 1.1187);

// The plane's texel as the picture takes it. The colours stay weighted by alpha: converted without the weight, then
// weighted again.
vec4 shown(vec4 c) {
    if ((way & 4u) != 0u) c.a = 1.0;
    uint how = way & 3u;
    if (how == 0u) return c;
    vec3 v = c.a > 0.0 ? clamp(c.rgb / c.a, 0.0, 1.0) : vec3(0.0);
    if (how == 1u) {
        v = to_pq(WIDE * pow(v, vec3(2.2)) * white);
    } else {
        v = max(NARROW * (from_pq(v) / white), 0.0);
        // Up to 0.8 of SDR white as it is, what is brighter rolled off towards 1.
        v = mix(v, 0.8 + 0.2 * (1.0 - exp(-(v - 0.8) / 0.2)), greaterThan(v, vec3(0.8)));
        v = pow(v, vec3(1.0 / 2.2));
    }
    return vec4(v * c.a, c.a);
}

void main() {
    vec2 at = mix(part.xy, part.zw, uv);
    if (max(step_.x, step_.y) <= 1.5) {
        colour = shown(textureLod(plane, clamp(at, part.xy + 0.5, part.zw - 0.5) / vec2(textureSize(plane, 0)), 0.0));
        return;
    }
    // Scaled down further: the mean of a box half a texel narrower than what the pixel stands for (one sample would
    // leave thin strokes out).
    vec2 reach = 0.5 * max(step_ - 0.5, vec2(1.0));
    vec2 from = at - reach, to = at + reach;
    ivec2 first = ivec2(floor(from)), last = ivec2(ceil(to)) - 1;
    vec4 sum = vec4(0.0);
    float weight = 0.0;
    for (int y = first.y; y <= last.y; y++) {
        for (int x = first.x; x <= last.x; x++) {
            vec2 share = max(min(to, vec2(x, y) + 1.0) - max(from, vec2(x, y)), vec2(0.0));
            float w = share.x * share.y;
            sum += w * texelFetch(plane, clamp(ivec2(x, y), ivec2(part.xy), ivec2(part.zw) - 1), 0);
            weight += w;
        }
    }
    colour = shown(sum / max(weight, 1e-6));
}
