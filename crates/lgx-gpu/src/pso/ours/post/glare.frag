#version 460
// The glare around bright places: rings of reads along the directions that a mask gives for each part of the picture.
// program: b38e771518118ba68a4e56527bd7949c 64
// sampler: 0x1b6 0x00c00000 0x18500000 0
//
// Against the title's: rings outside, directions inside, so what a ring is worth is found once and not for each
// direction; the innermost ring, a single place, is read once; rings that weigh nothing are not read.
#include "post.glsl"

const uint TB = 41;    // table: the title's user word 9 of the pixel program

layout(location = 0) in vec2 i_uv;
layout(location = 0) out vec4 o_colour;

uint numbers;
#define R(k) uintBitsToFloat(constants[numbers].v[k])

vec3 tap(vec2 at, vec2 spread, float level) {
    float grain = fract(sin(at.y * 78.2330017 + at.x * 12.9898005) * 43758.5469);
    at += spread * (grain * 2.0 - 1.0);
    return textureLod(sampler2D(images[slot(TB, 0)], samplers[OWN_SAMPLER(0)]), at, level).rgb;
}

void main() {
    numbers = slot(TB, 2);
    uint ways = constant(numbers, 327);
    uint mask = texelFetch(uimages[slot(TB, 1)], ivec2(uvec2(R(0).xy * i_uv)), 0).x & ways;
    o_colour = vec4(0.0);
    if (mask == 0) return;
    o_colour.a = 1.0;

    vec2 texel = R(1).zw;
    vec4 a = R(78), b = R(81), tint = R(82);    // a.y spread, a.z first level, a.w growth; b.x levels, b.y reach, b.z turn
    float end = constantf(numbers, 316), stride = constantf(numbers, 317);
    if (!(end > 0.0) || !(b.y > 0.0)) return;
    uint count = bitCount(ways), first = findLSB(ways);
    float turn = 6.28299999 / float(count);
    vec2 start = vec2(cos(b.z), sin(b.z)), by = vec2(cos(turn), sin(turn));

    vec3 sum = tap(i_uv, texel * (a.y + a.y * 0.142857149 * a.z), a.z) * (exp2(a.z) * float(bitCount(mask)));
    float r = stride + a.z * a.z;
    for (uint ring = 0; ring < 512 && r < end; ring++) {
        float t = r / b.y, weight = 1.0 - 1.5 * t * t;
        if (!(weight > 0.0)) break;
        float level = b.x * t + a.z;
        vec2 spread = texel * (a.y + a.y * 0.142857149 * level);
        vec2 p = start * r;
        vec3 ringed = vec3(0.0);
        for (uint i = 0; i < count; i++) {
            if ((mask >> (i + first & 31) & 1) != 0) ringed += tap(i_uv + p * texel, spread, level);
            p = vec2(p.x * by.x - p.y * by.y, p.x * by.y + p.y * by.x);
        }
        sum += ringed * (weight * exp2(level)) * (1.0 + sqrt(t) * (tint.yzw - 1.0));
        float grow = a.w * (r / end) + a.z;
        r += stride + grow * grow;
    }
    o_colour.rgb = sum * (tint.x * 0.125 * stride / end);
}
