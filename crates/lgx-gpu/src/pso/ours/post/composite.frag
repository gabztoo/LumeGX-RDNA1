#version 460
// The picture put together: the scene under the layer over it, the lens' share, a blur, exposure, glow, the tone curves,
// then vignette, the eye in the dark, dirt on the lens and dither.
// program: a234cac56973185e15c3202ab85690e7 64
// sampler: 0x92 0x00c00000 0x14000000 0
// sampler: 0x92 0x00c00000 0x14500000 0
// sampler: 0x92 0x00c00000 0x18500000 0
//
// Against the title's: the shares are sums of three weights; the radial weight is worked out once for its two uses; the
// exposures are multiplied in once; the depth is read only for the tables that fade with it; the step out of the tables'
// scale and back into it is left out, as it gives the same number; the eye in the dark only where it is dark.
#include "post.glsl"
#include "grade.glsl"

const uint TA = 40, TB = 41;    // tables: the title's user words 8 and 9 of the pixel program
const vec3 LUMA = vec3(0.2125, 0.7154, 0.0721);

layout(set = 0, binding = 0) uniform texture1D lines[];
layout(set = 0, binding = 0) uniform texture3D volumes[];
layout(set = 0, binding = 0) uniform texture2DArray layers[];
layout(set = 0, binding = 0) uniform textureBuffer texels[];

layout(location = 0) in vec3 i_place;    // the place in the picture, and the exposure
layout(location = 1) in float i_level;    // what the eye is used to
layout(location = 0) out vec4 o_colour;

#define POINT samplers[OWN_SAMPLER(0)]
#define LINEAR samplers[OWN_SAMPLER(1)]
#define SMOOTH samplers[OWN_SAMPLER(2)]
#define PICTURE(n, s, at) texture(sampler2D(images[slot(TB, n)], s), at)
#define TABLE(n, at) textureLod(sampler3D(volumes[slot(TB, n)], LINEAR), at, 0.0).rgb
#define LINE(n, at) textureLod(sampler1D(lines[slot(TB, n)], LINEAR), at, 0.0).x

uint numbers;
#define C(k) constantf(numbers, k)
#define R(k) uintBitsToFloat(constants[numbers].v[k])

// The square of the distance from a centre, turned and stretched: rows `r` (centre, sizes) and `r` + `to` (turn).
float radial(vec2 uv, vec4 centre, vec4 turn, float least) {
    vec2 d = uv - centre.xy;
    float a = (turn.x * d.x + turn.y * d.y) * centre.z, b = (turn.z * d.x + turn.w * d.y) * centre.w;
    return a * a + b * b - least;
}

// The exposure for a brightness, as an exponent.
float exposure(float light, bool measured) {
    float v;
    if (measured) {
        v = log2(C(256) / max(light, 1e-6));
        float more = C(258);
        if (constant(numbers, 259) == 0) {
            vec4 r = R(63);
            more = clamp(LINE(14, (clamp(v, r.x, r.y) - r.x) / (r.y - r.x)), r.z, r.w);
        }
        v += C(257) * more;
    } else {
        v = C(225) * (log2(light + C(227)) * 0.693147182) + (C(226) + C(228) * light - 10.0);
    }
    vec4 r = R(66);
    v = clamp(v, r.x, r.y);
    return clamp(v + r.w * abs(v) * sign(v) + r.z, r.x, r.y);
}

// One channel of the output curve: lines below and above, a table between.
float curved(float x) {
    vec4 r = R(83);
    if (x < r.x) return C(336) * (x - r.x) + r.z;
    if (x > r.y) return C(337) * (x - r.y) + r.w;
    return LINE(22, C(321) * x + C(322));
}

// Fades in by distance from a start and out from an end.
float faded(float z, float from, float rise, float end, float fall) {
    return end > z ? saturate((z - from) * rise) : saturate(1.0 - fall * (z - end));
}

void main() {
    numbers = slot(TB, 42);
    vec2 uv = i_place.xy;
    float exposed = i_place.z;
    bool tables = constant(numbers, 325) != 0, measured = constant(numbers, 260) != 0;

    vec4 over = textureLod(sampler2D(images[slot(TB, 10)], SMOOTH), uv, 0.0);
    vec3 colour = (1.0 - over.a) * PICTURE(38, LINEAR, uv).rgb + over.rgb;
    colour *= grade_row(numbers, 41, texelFetch(images[slot(TB, 4)], ivec2(2, 0), 0).rgb, uv.y)
        * grade_column(numbers, 41, texelFetch(images[slot(TB, 4)], ivec2(3, 0), 0).rgb, uv.x);

    vec4 tint = R(38);
    bool tinted = floatBitsToUint(tint.w) != 0;
    float falls = 0.0;
    if (tinted) {
        vec4 end = R(40);
        float d = max(end.w * radial(uv, R(37), R(39), end.x), 0.0);
        bool first = d < 1.0;
        float e = exp2(first ? -10.0 * d : 10.0 * d - 20.0);
        falls = tint.w * (first ? 1.0 - e : 0.99805 + (d > 1.0 ? e : 0.0));
    }
    if (constant(numbers, 20) != 0) {
        colour = mix(colour, PICTURE(36, LINEAR, uv).rgb, saturate(saturate(falls) * C(21) + C(20)));
    }
    float scale = constantf(slot(TA, 4), 0);
    vec3 luma = LUMA * scale;
    float light = dot(colour, luma);
    if (tinted) {
        colour *= (tint.rgb - 1.0) * falls + 1.0;
    }

    uint shown = constant(slot(TA, 6), 380) & 31u;
    uvec2 cell = uvec2(gl_FragCoord.xy) & 63u;
    float noise = texelFetch(layers[slot(TA, 21)], ivec3(cell, shown), 0).x * 2.0 - 1.0;

    vec3 c;
    if (tables) {
        // The tone of the neighbourhood, from the means of its brightness by brightness.
        float raise = 1.0;
        if (constant(numbers, 240) != 0) {
            vec2 range = log2(texelFetch(images[slot(TB, 4)], ivec2(4, 0), 0).yz + 1e-8);
            float e = log2(exposed), l = log2(light + 1e-8);
            float at = 0.96875 * (l - range.x) / max(range.y - range.x, 1e-8) + 0.015625;
            vec2 held = texture(sampler3D(volumes[slot(TB, 37)], LINEAR), vec3(uv, at)).xy;
            float plain = PICTURE(29, LINEAR, uv).x;
            float mean = held.y < 0.001 ? plain : held.x / held.y;
            float base = mix(mean, plain, C(244)) + e, all_ = e + l, high = base + 2.47393107;
            raise = exp2((high > 0.0 ? C(242) : C(241)) * high + C(243) * (all_ - base) - 2.47393107 - all_);
        }
        vec2 off = vec2(noise, texelFetch(layers[slot(TA, 21)], ivec3(cell.yx, shown), 0).x * 2.0 - 1.0);
        vec2 reach = vec2(constantf(slot(TB, 41), 16), constantf(slot(TB, 41), 17)) * C(17);
        vec3 glow = PICTURE(39, SMOOTH, reach * off + uv).rgb;
        c = max((raise * colour + C(16) * glow) * (exposed * scale), 0.0);

        if (constant(numbers, 329) != 0) {
            c = C(328) * exp2(C(327) * log2(c / C(328)));
        }
        if (constant(numbers, 320) != 0) {
            c = vec3(curved(c.r), curved(c.g), curved(c.b));
        }
        vec3 g = TABLE(18, log2(c + 0.00310505205) * 0.0692640767 + 0.592205286);
        uint fades = slot(TB, 3);
        if (int(constant(fades, 0)) > 0) {
            float depth = textureLod(sampler2D(images[slot(TB, 32)], POINT), uv, 0.0).x;
            float z = C(2) / (C(3) + 1.0 - depth);
#define D(k) constantf(fades, k)
            g = mix(g, TABLE(24, g * 0.969696999 + 0.0151515156), saturate(faded(z, D(4), D(5), D(6), D(7)) + D(8)));
            float w = saturate(faded(z, D(9), D(10), D(11), D(12)) + D(13));
            g += (TABLE(6, g * 0.969696999 + 0.0151515156) - g) * (w * dot(PICTURE(35, LINEAR, uv).rgb, vec3(0.2126, 0.7152, 0.0722)));
        }
        // (The title takes g out of the logarithm and puts it back with the same numbers: at most 4e-6 apart.)
        float per = 1.0 / C(330);
        c = TABLE(31, (1.0 - per) * g + 0.5 * per);
    } else {
        // How far the eye follows the glow's brightness and the pixel's own.
        vec2 follows = saturate(measured ? texelFetch(texels[slot(TB, 0)], 0).xy : vec2(C(250), C(251)));
        float level = exposed;
        if (follows.x != 0.0 || follows.y != 0.0) {
            float glow = clamp(dot(PICTURE(8, LINEAR, uv).rgb, luma), C(269), C(270));
            level = exp2(mix(mix(i_level, exposure(glow, measured), follows.x), exposure(light, measured), follows.y));
        }
        vec3 x = max(colour * (level * scale), 0.0);
        vec3 a = texelFetch(texels[slot(TB, 1)], 0).xyz;
        vec4 b = texelFetch(texels[slot(TB, 1)], 1);
        vec3 ax = x * a.x;
        c = saturate((((ax + b.x) * x + b.y) / ((ax + a.y) * x + b.z) - b.w) * a.z);
    }

    vec4 edge = R(34);
    if (floatBitsToUint(edge.w) != 0) {
        vec4 end = R(36);
        float w = edge.w * texture(sampler1D(lines[slot(TB, 5)], LINEAR), saturate(radial(uv, R(33), R(35), end.x) * end.w)).w;
        if (end.z > 1.0) {
            c /= end.z + c;
            c = mix(c, clamp(edge.rgb, 0.0, 0.5), w);
            c = end.z * c / max(1.0 - c, 1e-6);
        } else {
            c = mix(c, edge.rgb, w);
        }
    }

    uint shows = slot(TB, 40);
    if (!tables) {
        vec3 power = exp2(constantf(shows, 12) * log2(c)) * constantf(shows, 13) - constantf(shows, 14);
        c = mix(power, c * constantf(shows, 11), lessThan(c, vec3(0.00313080009)));
    }

    float dark = saturate(C(280) * (0.04 / (light + 0.04)) + C(281));
    if (dark > 0.0) {
        float a = max(dot(c, vec3(0.5149, 0.3244, 0.1607)), 0.01);
        float b = max(dot(c, vec3(0.2654, 0.6704, 0.0642)), 0.0), d = max(dot(c, vec3(0.0248, 0.1248, 0.8504)), 0.0);
        float rods = C(279) * b * (((b + d) / a + 1.0) * 1.33 - 1.68);
        c = mix(c, rods * vec3(C(276), C(277), C(278)), dark);
    }

    vec4 dirt = R(72);
    if (floatBitsToUint(dirt.w) != 0) {
        vec4 lean = R(73);
        vec2 at = dirt.z * (uv - 0.5) / mix(lean.wx, lean.zy, uv.yx) + 0.5 - dirt.xy;
        c = mix(c, PICTURE(33, LINEAR, at).rgb, dirt.w);
    }

    float a = dot(c, LUMA);
    bool held = constant(shows, 3) == 0;
    if (!held) {
        noise = (1.0 - sqrt(1.0 - abs(noise))) * sign(noise);
    }
    c += vec3(C(96), C(97), C(98)) * noise;
    o_colour = held ? saturate(vec4(c, a)) : vec4(c, a);
}
