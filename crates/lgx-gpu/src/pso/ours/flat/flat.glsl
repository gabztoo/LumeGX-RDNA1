// What the programs of the simple light share: a flat fill, as on our D3D12 path (larp-gpu, screenprobes_flat.hlsl). No rays:
// outdoors each way has the sky's light that way, as in an open street everywhere; a room has one even light. Nothing hangs
// on where the camera is, and nothing is kept, so no shade moves with it.
#extension GL_GOOGLE_include_directive : require
#include "../gi/common.glsl"

layout(set = 0, binding = 0) uniform textureCube cubes[];

// Slots of the layer's own (pso/simple.rs): the stencil beside the scene's depth, and the game's cube of sky and ground.
const uint STENCIL = 3, CUBE = 2;

// A room's own light and its part of the ground's outside; the street's own by night; what the ground gives back; how much
// of the sky a street sees. In the scene's units.
const float ROOM = 0.03, ROOM_DAY = 0.05, STREET = 0.015, GROUND = 0.3, OPEN = 0.7;
const vec3 WARM = vec3(1.12, 0.98, 0.78), LUMA = vec3(0.2126, 0.7152, 0.0722);

bool sound(vec3 c) { return !any(isnan(c)) && !any(isinf(c)); }
// (The cube holds an eighth of it.)
vec3 cube(vec3 d) {
    vec3 c = textureLod(samplerCube(cubes[CUBE], samplers[OWN_SAMPLER(0)]), d, 0.0).rgb * 8.0;
    return sound(c) ? max(c, vec3(0.0)) : vec3(0.0);
}
vec3 around(float z) {
    float r = sqrt(1.0 - z * z);
    return 0.25 * (cube(vec3(r, 0.0, z)) + cube(vec3(-r, 0.0, z)) + cube(vec3(0.0, r, z)) + cube(vec3(0.0, -r, z)));
}
// The light of the ground, and how bright the sky is without its sun in w.
vec4 levels() { return vec4(around(-0.5), dot(around(0.5), LUMA)); }
// How much of the sky a way this steep has: along the ground it ends on what stands farther off.
float above(float z) { return smoothstep(-0.05, 0.4, z); }

vec3 in_room(vec4 level) { return ROOM * WARM + ROOM_DAY * level.rgb; }
vec3 in_street(vec3 d, vec4 level, float open) {
    vec3 sky = cube(d);
    float l = dot(sky, LUMA), most = 4.0 * level.w;
    if (most > 0.0 && l > most) sky *= most / l;
    return STREET * WARM + mix(GROUND * level.rgb, sky, above(d.z) * open);
}
// Whether the title marks what is seen at this pixel as a room's.
bool room(ivec2 at) {
    ivec2 size = textureSize(uimages[STENCIL], 0);
    uvec2 s = texelFetch(uimages[STENCIL], clamp(at, ivec2(0), size - 1), 0).rg;
    return ((s.r | s.g) & 8) != 0;
}
