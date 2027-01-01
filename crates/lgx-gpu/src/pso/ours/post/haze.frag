#version 460
// The haze over hot places: where and how strongly the picture is to shimmer, mixed with what was there last frame.
// program: 62ea5e047aec99b706a1de3946e5b0d9 64
// sampler: 0x92 0x00c00000 0x14000000 0
// sampler: 0 0x00c00000 0x14500000 0
// sampler: 0x92 0x00c00000 0x18500000 0
// sampler: 0x92 0x00c00000 0x14500000 0
//
// Against the title's: surfaces, places outside the bands of distance and places facing away leave before anything dear
// is read; the kinds of surface are one word of bits; the depths around come from four gathers; the slope of the ground
// is worked out without going back to places; the fourth value's tests are left out where that value is zero.
#include "post.glsl"

const uint TA = 40, TB = 41;    // tables: the title's user words 8 and 9 of the pixel program
// Kinds of surface, by their number, that count as hot where the surface's last value is above zero.
const uint HOT = 0x103C18FCu;

layout(set = 0, binding = 0) uniform texture3D volumes[];
layout(set = 0, binding = 0) uniform texture2DArray layers[];

layout(location = 0) in vec2 i_uv;
layout(location = 0) out vec4 o_colour;

#define READ(n) texelFetch(images[slot(TA, n)], px, 0)
#define H(k) ROW(TB, 3, k)

float falloff(float x, float end) { return x > 0.0 ? saturate(1.0 - x / end) : 1.0; }
float ramp(float x, float from, float to) { return saturate((x - from) / (to - from)); }

// The ground's slope at a pixel from the depths around: the nearer fit of each two sides, as the vector across both.
vec3 slope(ivec2 px, float depth) {
    uint view = slot(TB, 0), image = slot(TA, 19);
    vec4 a = uintBitsToFloat(constants[view].v[0]), b = uintBitsToFloat(constants[view].v[1]);
    vec4 c = uintBitsToFloat(constants[view].v[2]), e = uintBitsToFloat(constants[view].v[3]);
    vec2 inverse = vec2(uintBitsToFloat(constants[view].v[4].w), uintBitsToFloat(constants[view].v[5].x));
    ivec2 last = ivec2(uintBitsToFloat(constants[view].v[4].yz)) - 1;
    vec2 p = vec2(px), to = 1.0 / vec2(textureSize(images[image], 0));
#define NEAR(x, y) textureGather(sampler2D(images[image], samplers[OWN_SAMPLER(0)]), (p + vec2(x, y)) * to)
    vec2 l = NEAR(-1.0, 1.0).zw, r = NEAR(2.0, 1.0).wz, t = NEAR(1.0, -1.0).xw, u = NEAR(1.0, 2.0).wx;    // one and two away
#undef NEAR
    if (px.x >= last.x) r.x = depth;
    if (px.x + 1 >= last.x) r.y = r.x;
    if (px.y >= last.y) u.x = depth;
    if (px.y + 1 >= last.y) u.y = u.x;
    vec4 over = 2.0 * vec4(l.y, r.y, t.y, u.y) - vec4(l.x, r.x, t.x, u.x);
    vec4 miss = abs(vec4(l.x, r.x, t.x, u.x) * vec4(l.y, r.y, t.y, u.y) - depth * over);
    over = abs(over);
    bool left = miss.x * over.y < miss.y * over.x, top = miss.z * over.w < miss.w * over.z;
    vec2 step_ = vec2(left ? depth - l.x : r.x - depth, top ? depth - t.x : u.x - depth) / (1.0 + a.w - depth);

    vec3 cx = vec3(b.x, b.w, c.z), cy = vec3(b.y, c.x, c.w), cz = vec3(b.z, c.y, e.x);
    vec2 n = (2.0 * p + 1.0) * inverse * vec2(1.0, -1.0) + vec2(-1.0, 1.0);
    vec3 ray = cx * n.x + cy * n.y + cz;
    return cross(cx * (2.0 * inverse.x) + ray * step_.x, cy * (-2.0 * inverse.y) + ray * step_.y);
}

vec4 haze(ivec2 px, float depth, float z, vec3 at, vec3 view) {
    uint mark = texelFetch(uimages[slot(TA, 11)], px, 0).g;
    if ((mark & 23) == 16 || (mark & 3) == 1 || (mark & 0x88) != 0) return vec4(0.0);

    vec4 rise = H(0), fall = H(2);
    vec4 fade = saturate((z - rise) / (H(1) - rise)) * (1.0 - mix(vec4(0.0), saturate((z - fall) / (H(3) - fall)), greaterThan(fall, vec4(0.0))));
    if (all(equal(fade, vec4(0.0)))) return vec4(0.0);

    vec4 m = READ(15), q = READ(17);
    uint kind = uint(255.0 * m.a), number = kind & 31, way = mark & 7;
    if (way == 4 && (number == 27 ? (uint(255.0 * q.a) & 0xF0) != 0 : q.a > 0.0 && (HOT >> number & 1) != 0)) return vec4(0.0);
    if (way == 0 && number == 0 && (kind & 0x80) != 0) return vec4(0.0);

    vec4 ends = H(15);
    if (way == 3) return H(13) * fade * falloff(saturate(view.z), ends.w);

    // The surface's own direction, two times twelve bits folded into a square.
    uvec3 bytes = uvec3(255.0 * READ(23).gba);
    uint folded = bytes.x | bytes.y << 8 | bytes.z << 16;
    vec3 n;
    n.xy = vec2(folded & 0xFFF, folded >> 12) * 0.000488400517 - 1.0;
    n.z = 1.0 - abs(n.x) - abs(n.y);
    vec2 back = vec2(saturate(-n.z));
    n.xy += mix(back, -back, greaterThanEqual(n.xy, vec2(0.0)));
    n = normalize(n);

    vec4 side = H(14);
    float facing = ramp(saturate(dot(n, side.xyz)), ends.x, ends.y);
    vec4 heat = H(12) * fade * (falloff(saturate(view.z), ends.z) * (facing > 0.0 ? exp2(side.w * log2(facing)) : side.w == 0.0 ? 1.0 : 0.0));
    if (all(equal(heat, vec4(0.0)))) return vec4(0.0);

    uint set = slot(TA, 6);
    vec4 s = uintBitsToFloat(constants[set].v[105]), s2 = uintBitsToFloat(constants[set].v[106]), s3 = uintBitsToFloat(constants[set].v[107]);
    float most = largest(q.r, q.g, q.b);
    most *= most;
    float worth = (1.0 - s2.x) * saturate((most * (2.0 - most) - 0.0799999982) * 2.70270276) + s2.x;
    worth *= (s2.y - 1.0) * ramp(dot(m.rgb, vec3(0.212500006, 0.715399981, 0.0720999986)), s2.z, s2.w) + 1.0;
    heat *= worth;
    if (heat.w == 0.0) return heat;

    // The last value only on ground that lies flat enough against the view, broken up by a drifting pattern.
    vec3 up = slope(px, depth);
    float size = inversesqrt(dot(up, up));
    float level = saturate(-dot(up, view) * size), seen = saturate(dot(n, view));
    vec4 wind = ROW(TA, 2, 10);
    vec2 gusts = ROW(TA, 2, 11).xy;
    float gust = (gusts.y - gusts.x) * saturate(at.z * wind.w) + gusts.x;
    vec2 blown = (at.xy - s3.x * (wind.xy * gust * constantf(set, 386))) * s3.y;
    float pattern = textureLod(sampler2DArray(layers[slot(TA, 21)], samplers[OWN_SAMPLER(1)]), vec3(blown, 0.0), 0.0).x;
    float limit = saturate(saturate(worth + s3.z * (2.0 * pattern - 1.0)) * s.w * saturate(-up.z * size) * s.y);
    if (!(level <= limit && seen <= saturate(limit * s.z))) heat.w = 0.0;
    return heat;
}

void main() {
    vec4 size = ROW(TB, 0, 4), lens = H(9), eye = H(4);
    ivec2 px = ivec2(i_uv * vec2(size.y, constantf(slot(TB, 0), 18)));
    float depth = READ(19).r, far = lens.w + 1.0, z = lens.z / (far - depth);
    vec2 p = (vec2(2.0, -2.0) * i_uv + vec2(-1.0, 1.0) + H(11).xy) * lens.xy;
    vec3 ray = ROW(TB, 2, 8).xyz * p.x + ROW(TB, 2, 9).xyz * p.y - ROW(TB, 2, 10).xyz;
    vec3 at = ray * z + eye.xyz;

    vec4 now = vec4(0.0);
    if (z < lens.z / far) {
        now = haze(px, depth, z, at, normalize(-ray));
        if (any(notEqual(now, vec4(0.0)))) {
            uint air = slot(TA, 5);
            vec2 depths = uintBitsToFloat(constants[air].v[37].xy);
            float layer = log2(saturate(z / constantf(air, 144)) * depths.y + 1.0) * depths.x;
            vec3 clear = textureLod(sampler3D(volumes[slot(TA, 16)], samplers[OWN_SAMPLER(2)]), vec3(i_uv, layer), 0.0).rgb;
            now *= largest(clear.r, clear.g, clear.b);
        }
    }

    vec3 was = H(5).xyw * at.x + H(6).xyw * at.y + H(7).xyw * at.z + H(8).xyw;
    vec2 uv = was.xy / was.z * vec2(0.5, -0.5) + 0.5;
    vec4 before = now;
    if (!(any(lessThan(uv, vec2(0.0))) || any(greaterThan(uv, vec2(1.0)))))
        before = texture(sampler2D(images[slot(TB, 1)], samplers[OWN_SAMPLER(3)]), uv);
    o_colour = now + H(10) * (before - now);
}
