#version 460
// The ghosts that a bright light throws across the lens, then the coloured halos, both broken by a pattern of rays.
// program: 02568b8c2f54b8c642141aa3046c649d 64
// sampler: 0x92 0x00c00000 0x18500000 0
// sampler: 0x92 0x00c00000 0x14500000 0
//
// Against the title's: a ghost's rim is tested before the picture is read, so nothing is read outside the ghosts; the
// fall-off from the middle of the picture is found once; halos that weigh nothing are left out.
#include "post.glsl"

const uint TB = 41;    // table: the title's user word 9 of the pixel program

layout(location = 0) in vec2 i_uv;
layout(location = 0) out vec4 o_colour;

uint numbers;
#define R(k) uintBitsToFloat(constants[numbers].v[k])

float grain(vec2 p) { return fract(sin(p.y * 78.2330017 + p.x * 12.9898005) * 43758.5469); }
vec3 scene(vec2 at, float level) { return textureLod(sampler2D(images[slot(TB, 0)], samplers[OWN_SAMPLER(0)]), at, level).rgb; }
float rays(float at) { return texture(sampler2D(images[slot(TB, 1)], samplers[OWN_SAMPLER(1)]), vec2(at)).x; }

float angle(vec2 d) {
    vec2 a = abs(d);
    float t = min(a.x, a.y) / max(a.x, a.y), s = t * t;
    float r = t * ((((0.0208350997 * s - 0.0851330012) * s + 0.180141002) * s - 0.330299497) * s + 0.999866009);
    if (a.y > a.x) r = 1.57079637 - r;
    if (d.x < 0.0) r = 3.14159274 - r;
    return d.y < 0.0 ? -r : r;
}

void main() {
    numbers = slot(TB, 2);
    vec2 d = i_uv - 0.5, texel = R(1).zw;
    vec4 rim = R(73), ray = R(75), ray2 = R(76), lens = R(77);
    uvec2 count = constants[numbers].v[74].zw;    // ghosts (three rows each), halos
    float share = 1.0 / float(int(count.x + count.y)), spread = constantf(numbers, 313);

    vec3 sum = vec3(0.0);
    float middle = saturate(0.6 - length(d));
    if (middle > 0.0) {
        for (uint g = 0; g < min(count.x, 96u); g += 3) {
            // Each ghost goes from a through b to c: size, level and place, and a colour.
            vec4 a = R(3 + g), b = R(4 + g), c = R(5 + g);
            vec4 ka = R(97 + g), ka2 = vec4(a.w * a.w, ka.yzw);
            vec4 kb = vec4(b.w * b.w, R(98 + g).yzw), kc = vec4(c.w * c.w, R(99 + g).yzw);
            vec2 ab = abs((kb.x + kb.zw) - (ka2.x + ka2.zw)), bc = abs((kc.x + kc.zw) - (kb.x + kb.zw));
            float steps = 1.0 + ka.x * (ab.x + ab.y + bc.x + bc.y), middle_step = steps * 0.5, inverse = 1.0 / middle_step;
            vec2 from = b.w < 0.0 ? -d : d;
            vec4 k0 = ka2, kd = kb - ka2;
            vec3 c0 = a.rgb, cd = b.rgb - a.rgb;
            float start = 0.0;
            for (uint i = 0; i < 1024 && float(i) < steps; i++) {
                float f = (float(i) - start) * inverse;
                [[branch]] if (start == 0.0 && float(i) >= middle_step) {
                    start = middle_step;
                    f = (float(i) - start) * inverse;
                    k0 = kb; kd = kc - kb;
                    c0 = b.rgb; cd = c.rgb - b.rgb;
                }
                vec4 k = k0 + kd * f;
                vec2 at = from * k.x + k.zw;
                float edge = saturate(1.0 - (2.0 * length(at) - rim.x) * rim.y);
                if (edge > 0.0) {
                    at += 0.5;
                    if (any(greaterThan(scene(at, 5.0), vec3(0.0)))) {
                        at += texel * ((spread + spread * 0.142857149 * k.y) * (grain(at) * 2.0 - 1.0));
                        sum += scene(at, k.y) * (c0 + cd * f) * edge;
                    }
                }
            }
        }
        sum *= share * middle * middle;
    }

    vec2 way = -d * inversesqrt(max(dot(d, d), 1e-30));
    float turn = angle(way);
    turn += ray2.y * grain(turn * ray.xy);
    float one = rays((turn + ray.x) * ray.z), two = rays((turn + ray.y) * ray.w), both = one * two;
    sum *= (1.0 - ray2.x) * both + ray2.x;

    vec2 q = d * lens.yz;
    float weight = (saturate((dot(q, q) - ray2.z) * ray2.w) - 1.0) * lens.x + 1.0;
    if (weight != 0.0) {
        float off = (one - 0.5) * (two - 0.5);
        vec3 halos = vec3(0.0);
        for (uint h = 0; h < min(count.y, 32u); h++) {
            vec4 colour = R(67 + h), set = R(161 + 2 * h);    // set: the level, then how far each channel is moved
            vec2 mixed = R(162 + 2 * h).xy;
            vec2 at = i_uv + way * (mixed.x * off + colour.w), move = way * texel;
            vec3 c = vec3(scene(at + move * set.y, set.x).r, scene(at + move * set.z, set.x).g, scene(at + move * set.w, set.x).b);
            float e = 1.0 - 1.41421354 * length(0.5 - fract(at)), e2 = e * e;
            halos += c * colour.rgb * (e2 * e2 * e * ((1.0 - mixed.y) * both + mixed.y));
        }
        sum += halos * (weight * share);
    }
    o_colour = vec4(sum, 1.0);
}
