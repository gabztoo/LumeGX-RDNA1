// What the temporal and post programs share. Table A is the title's user word 5, table B word 4.
#include "title.glsl"

const uint A = 5, B = 4;

layout(set = 0, binding = 0) uniform texture2D images[];
layout(set = 0, binding = 0) uniform utexture2D uimages[];
layout(set = 0, binding = 0) uniform writeonly image2D stores[];
layout(set = 0, binding = 0) uniform writeonly uimage2D ustores[];
layout(set = 2, binding = 0) uniform sampler samplers[];

#define IMG(table, n) images[slot(table, n)]
#define UIMG(table, n) uimages[slot(table, n)]
#define OUT(table, n) stores[slot(table, n)]
// Row k and word k of a buffer.
#define ROW(table, n, k) uintBitsToFloat(constants[slot(table, n)].v[k])
#define WORD(table, n, k) constantf(slot(table, n), k)
#define SAMPLE(table, n, s, at) textureLod(sampler2D(images[slot(table, n)], samplers[OWN_SAMPLER(s)]), at, 0.0)

float largest(float a, float b, float c) { return max(max(a, b), c); }
float saturate(float x) { return clamp(x, 0.0, 1.0); }
vec2 saturate(vec2 x) { return clamp(x, 0.0, 1.0); }
vec3 saturate(vec3 x) { return clamp(x, 0.0, 1.0); }
vec4 saturate(vec4 x) { return clamp(x, 0.0, 1.0); }

// Shared-exponent 9-9-9-5 of a colour, as the console packs it.
uint rgb9e5(vec3 c) {
    c = clamp(c, 0.0, 65408.0);
    uint e = (floatBitsToUint(max(largest(c.r, c.g, c.b), 1.52587890625e-5)) + 0x07804000u) & 0x7F800000u;
    uvec3 m = floatBitsToUint(c + uintBitsToFloat(e));
    return bitfieldInsert(bitfieldInsert(bitfieldInsert((e << 4) + 0x10000000u, m.r, 0, 9), m.g, 9, 9), m.b, 18, 9);
}
