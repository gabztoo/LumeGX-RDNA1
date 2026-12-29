// The flat fill (`LARP_SIMPLE_FLAT=1` with the simple light, `screenprobes/simple/flat.rs`): the probes' light from this
// frame's sky cube and fixed levels alone. A probe's light hangs on two things of its place, the way its surface faces and
// whether the title marks it as a room's, and on nothing about the camera: nothing is measured about a place, nothing is
// read from the picture or kept, so no shade can move, step or climb as the camera does. Outdoors each way has the sky's
// light that way as in an open street everywhere, the rest is the ground's: also under a roof or a tree, whose shade is the
// sun's and the title's own contact shade. A room has one even light, the same every way, up to its doors: the title does
// not say whether one stands open. Appended to `screenprobes.hlsl`, whose declarations it uses.

// The levels, in the scene's units (`flat.rs` gives FLAT_*): a room's own light, and what a room has of the ground's
// light outside; the street's own light by night; what the ground outside gives back.
static const float3 FLAT_WARM = float3(1.12, 0.98, 0.78);
static const float FLAT_GROUND = 0.3;
// How much of the sky a street sees.
static const float FLAT_OPEN = 0.7;

groupshared float3 flat_ground;
groupshared float flat_sky;

// How much of the sky a way this steep has: along the ground it ends on what stands farther off.
float flat_up(float z) { return smoothstep(-0.05, 0.4, z); }

// reach means in flat_probes: probes * 4
// reach flags in flat_probes: probes * 2
[numthreads(8, 8, 1)]
void flat_probes(uint3 gid : SV_GroupID, uint3 tid : SV_GroupThreadID, uint gi : SV_GroupIndex)
{
    // No return before the group's barriers.
    uint p = probe_of(gid);
    uint3 w = p < probes ? records.Load3(min(p, probes - 1) * 12) : uint3(0, asuint(-1.0), 0);
    bool active = asfloat(w.y) >= 0;
    int2 pixel = int2(w.x & 0x1fff, (w.x >> 13) & 0x1fff);
    bool inside = has_stencil != 0 && (stencil[clamp(pixel, 0, int2(render_size()) - 1)].g & stencil_bits) != 0;
    if (gi == 0) {
        CubeLevels c = (CubeLevels)0;
        [branch] if (active) c = cube_levels();
        flat_ground = c.ground;
        flat_sky = c.sky;
    }
    GroupMemoryBarrierWithGroupSync();
    float3 light = FLAT_ROOM * FLAT_WARM + FLAT_ROOM_DAY * flat_ground;
    [branch] if (active && !inside) {
        float3 dir = texel_direction(tid.xy, unpack_normal(w.z));
        light = FLAT_STREET * FLAT_WARM + lerp(FLAT_GROUND * flat_ground, cube_held(dir, flat_sky), flat_up(dir.z) * FLAT_OPEN);
    }
    float inv_k = asfloat(k_now.Load(4));
    light *= inv_k > 0 && inv_k < 1e20 ? inv_k : 0;
    light = all(abs(light) < 1e30) ? light : 0;
    uint2 at;
    if (active && atlas_at(p, tid.xy, at)) image[at] = e5(light);
    lights[gi] = float4(light, 1);
    GroupMemoryBarrierWithGroupSync();
    for (uint b = 32; b > 1; b >>= 1) {
        if (gi < b) lights[gi] += lights[gi + b];
        GroupMemoryBarrierWithGroupSync();
    }
    if (gi == 0 && active) {
        means.Store(p * 4, e5((lights[0].rgb + lights[1].rgb) / 64));
        uint old;
        flags.InterlockedOr((p / 2) * 4, 8u << (p & 1) * 16, old);
    }
}
