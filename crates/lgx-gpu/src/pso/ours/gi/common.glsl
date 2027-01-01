// What the programs of the indirect light share.
#extension GL_GOOGLE_include_directive : require
#include "title.glsl"

layout(set = 0, binding = 0) uniform texture2D images[];
layout(set = 0, binding = 0) uniform utexture2D uimages[];
layout(set = 0, binding = 0) uniform utextureBuffer lists[];
layout(set = 0, binding = 0) uniform writeonly image2D stores[];
layout(set = 0, binding = 0) uniform writeonly uimage2D ustores[];
layout(set = 2, binding = 0) uniform sampler samplers[];

// A constant by table word, slot and byte.
#define U(word, n, byte) constant(slot(word, n), (byte) / 4)
#define F(word, n, byte) constantf(slot(word, n), (byte) / 4)
#define F2(word, n, byte) vec2(F(word, n, byte), F(word, n, (byte) + 4))
#define F3(word, n, byte) vec3(F(word, n, byte), F(word, n, (byte) + 4), F(word, n, (byte) + 8))
#define F4(word, n, byte) vec4(F2(word, n, byte), F2(word, n, (byte) + 8))

// The logarithm of something that may be 0, so that 0 to the power of 0 is 1.
float log2z(float x) { return log2(max(x, 1.17549435e-38)); }

// A normal of 12 bits a direction, not yet of length 1; and the same bits from three channels of 8.
vec3 long12(uint v) {
    vec2 o = vec2(v & 0xFFFu, bitfieldExtract(v, 12, 12)) * uintBitsToFloat(0x3a000801u) - 1.0;
    float z = 1.0 - abs(o.x) - abs(o.y), t = clamp(-z, 0.0, 1.0);
    return vec3(o.x + (o.x >= 0.0 ? -t : t), o.y + (o.y >= 0.0 ? -t : t), z);
}
uint bits12(vec3 c) { uvec3 u = uvec3(c * 255.0); return u.x | u.y << 8 | u.z << 16; }
vec3 normal12(vec3 c) { return normalize(long12(bits12(c))); }

// The console's shared exponent: 9 bits a colour, 5 of exponent.
uint pack9995(vec3 c) {
    c = clamp(c, vec3(0.0), vec3(65408.0));
    float m = max(max(max(c.r, c.g), c.b), uintBitsToFloat(0x37800000u));
    uint e = (floatBitsToUint(m) + 0x07804000u) & 0x7F800000u;
    uvec3 b = floatBitsToUint(c + uintBitsToFloat(e));
    return (e << 4) + 0x10000000u | b.b << 18 | b.g << 9 | b.r & 0x1FFu;
}
vec3 unpack9995(uint v) {
    return vec3(v & 0x1FFu, bitfieldExtract(v, 9, 9), bitfieldExtract(v, 18, 9)) * exp2(float(int(v >> 27) - 24));
}

// How light of the probes is summed: roots above 1.
float squeeze(float v) { return v > 1.0 ? sqrt(v) : v; }
float unsqueeze(float v) { return v > 1.0 ? v * v : v; }
vec3 squeeze(vec3 v) { return mix(v, sqrt(v), greaterThan(v, vec3(1.0))); }
vec3 unsqueeze(vec3 v) { return mix(v, v * v, greaterThan(v, vec3(1.0))); }
float grey(vec3 c) { return dot(c, vec3(uintBitsToFloat(0x3E59999Au), uintBitsToFloat(0x3F372474u), uintBitsToFloat(0x3D93A92Au))); }

// A direction against a normal: t and b along its two axes, up along it. Folded, each side of the square is 1 long.
vec2 folded(float t, float b, float up) {
    float l = sqrt(max(1.0 - abs(up), 0.0)), q = min(abs(t), abs(b)) / (max(abs(t), abs(b)) + uintBitsToFloat(0x1F800000u));
    float phi = ((((-0.025139097 * q + 0.041903883) * q + 0.08817707) * q - 0.24733374) * q + 0.0061572017) * q + 0.63622653;
    phi = abs(t) < abs(b) ? 0.99999595 - phi * q : phi * q + 4.0675855e-6;
    vec2 o = vec2(l - phi * l, phi * l);
    if (up < 0.0) o = 1.0 - o.yx;
    return uintBitsToFloat(floatBitsToUint(o) ^ floatBitsToUint(vec2(t, b)) & 0x80000000u);
}
vec3 unfolded(vec2 o) {
    float side = 1.0 - abs(o.x) - abs(o.y), r = 1.0 - abs(side);
    float phi = r != 0.0 ? ((abs(o.y) - abs(o.x)) / r + 1.0) * 0.78539819 : 0.0;
    vec2 f = r * sqrt(2.0 - r * r) * abs(vec2(cos(phi), sin(phi)));
    f = uintBitsToFloat(floatBitsToUint(f) | floatBitsToUint(o) & 0x80000000u);
    return vec3(f, side < 0.0 ? -abs(1.0 - r * r) : abs(1.0 - r * r));
}
// A direction in the square of a probe with this normal, -1 to 1; up is their dot product.
vec2 in_square(vec3 d, vec3 axis, float up) {
    float s = axis.z >= 0.0 ? 1.0 : -1.0, q = (up + s * d.z) / (axis.z + s);
    vec2 o = folded(s * axis.x * q - d.x, axis.y * q - s * d.y, up);
    return vec2(o.x + o.y, o.x - o.y);
}
// And back: the direction of a place in the square.
vec3 from_square(vec2 p, vec3 axis) {
    vec3 f = unfolded(0.5 * vec2(p.x + p.y, p.x - p.y));
    float s = axis.z >= 0.0 ? 1.0 : -1.0, q = (axis.x * s * f.x + axis.y * f.y) / (axis.z + s);
    return vec3(axis.x * q - f.x, axis.y * q - s * f.y, s * axis.x * f.x + axis.y * f.y) + axis * f.z;
}
vec3 normal8(uint v) {
    vec3 n = vec3(v & 0xFFu, bitfieldExtract(v, 8, 8), bitfieldExtract(v, 16, 8)) - 127.5;
    return n * inversesqrt(dot(n, n));
}
// A probe's 8 x 8 in the atlas of 256 a row.
uvec2 corner_of(uint k) { return uvec2(k << 3 & 0x7F8u, k >> 5 & 0x7FFFFF8u); }

// Brightness and two colours of a light pressed together by the exposure.
vec3 pressed(vec3 c, float exposure) {
    float t = 1.0 / (grey(c) * exposure + 1.0);
    return t * vec3(0.5 * c.g + 0.25 * (c.r + c.b), 0.5 * (c.r - c.b), 0.5 * c.g - 0.25 * (c.r + c.b));
}
// Which pixel of a block of 2 x 2 has its ray traced in this frame.
uvec2 traced_of(uvec2 block, uvec2 frame) {
    const uint K = 0x19660D, C = 0x3C6EF35F;
    uint a = block.y * K + C, b = (a + block.x) * K + C;
    a += b * K;
    a ^= a >> 16;
    b = (b >> 16 ^ b) + a * K;
    a += b * K;
    return uvec2((b >> 16 ^ b) + frame.x, (a >> 16 ^ a) + frame.y) & 1;
}
