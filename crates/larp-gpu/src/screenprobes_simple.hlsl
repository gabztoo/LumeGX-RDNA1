// The probes' light without a trace (`LARP_SCREEN_PROBES_LIGHT=simple`, `screenprobes/simple.rs`): it depends on the
// place alone, not on where the camera looks. Outside by day each probe looks round through the occupancy grid of the
// world: a way that is open takes the title's sky cube, one that is blocked the ground's bounce (`sky_term`, as the
// trace's rays that reach nothing on screen). In rooms, and outside as the day goes, places in the air do the looking: what
// the camera sees lit is kept by its place in the world and stays while it is off screen (`kept_find`), the air takes it
// from there (`kept_air`), and each probe from the air about it, so no wall shows the grid's cells. The title's own gathers and temporal resolve then filter and apply it. Appended to `screenprobes.hlsl`, whose
// declarations it uses.

// What a thread met on its quarter of a way (`OCC_WAY_*` by bit); the ways open and blocked, and the light on the surface.
groupshared uint simple_met[64];
groupshared float4 simple_open[64];
#ifdef SKYWARD
groupshared float simple_clear[64];  // how high a thread's steps of its way were seen empty
#endif

// By day outside only whether a way is blocked counts: four of the sixteen steps of `occ_way`, every fourth from `first`, so
// the four threads of 2 x 2 texels walk one way between them.
uint simple_steps(float3 o, float3 n, float3 d, uint first) {
    if ((g4_flags & G4_OCC) == 0) return 0;
    float3 e = eye();
    int3 origin = int3(floor(e / occ_cell)) - int(occ_cells / 2);
    float3 from = e + o + n * (0.5 * occ_cell);
    uint met = 0;
#ifdef SKYWARD
    up_clear = 16 * d.z;
#endif
    for (uint i = first; i < 16; i += 4) {
        float t = occ_cell * (0.7 + 1.1 * i) + 0.03 * i * i;
        int3 c = int3(floor((from + d * t) / occ_cell));
        int cell = occ_at(c, origin);
        if (cell < 0) break;
        uint w = occ.Load(cell);
#ifdef SKYWARD
        if (w == OCC_UNSEEN && (met & (1u << OCC_WAY_UNSEEN)) == 0) up_clear = t * d.z;
#endif
        if (w == OCC_UNSEEN) met |= 1u << OCC_WAY_UNSEEN;
#ifdef OCC_OWN
        if (w == OCC_SOLID && occ_own(c, e, o, n, origin)) continue;
#endif
        if (w == OCC_SOLID) met |= 1u << OCC_WAY_BLOCKED;
    }
    return met;
}

#ifdef SIMPLE_COLOUR
// Light `c` with its colour at a share of its strength, its luminance as it is. The light that goes round a room comes from
// what the camera saw of it, over and over off the same coloured surfaces: it has about twice the colour (in EV) of the
// ray-traced light of the same rooms.
static const float COLOUR_SHARE = 0.6;
float3 less_coloured(float3 c) {
    float l = dot(c, LUMA);
    if (!(l > 1e-12) || !(l < 1e20)) return c;
    float3 x = pow(max(c / l, 1e-3), COLOUR_SHARE);
    return x * (l / dot(x, LUMA));
}
#endif

#ifdef SIMPLE_GLARE
// The camera is in a room (`simple::glare`), which is told by what stands within so many metres of it.
static const uint HY_ROOM = 1u << 30;
static const float NEAR_IT = 6;
groupshared uint simple_framed;
// Whether opening `k` of the room has the surface at `s` (camera-relative) in it: a window's sash, a door's leaf. The title's
// stencil has these as outside, their side to the room too. So much round the opening's edges, on its side to the camera and
// on the other counts, in metres.
static const float FRAME_ROUND = 0.25;
static const float FRAME_NEAR = 0.3;
static const float FRAME_BEYOND = 0.15;
bool in_an_opening(uint k, float3 s) {
    float3 e = eye();
    float4 c0 = asfloat(portals.Load4(k * 64));
    float3 c[4];
    c[0] = c0.xyz - e;
    c[1] = asfloat(portals.Load3(k * 64 + 16)) - e;
    c[2] = asfloat(portals.Load3(k * 64 + 32)) - e;
    c[3] = c0.w >= 4 ? asfloat(portals.Load3(k * 64 + 48)) - e : c[0];
    float3 n = cross(c[1] - c[0], c[2] - c[0]);
    float l = length(n);
    if (!(l > 1e-6)) return false;
    n /= l;
    float to_eye = -dot(c[0], n), off = dot(s - c[0], n) * (to_eye < 0 ? -1 : 1);
    bool in_it = off > -FRAME_BEYOND && off < FRAME_NEAR && abs(to_eye) > 0.05;
    [unroll] for (uint i = 0; i < 4; i++) {
        float3 edge = c[(i + 1) & 3] - c[i];
        float long_ = length(edge);
        if (long_ > 1e-4) in_it = in_it && dot(cross(edge, s - c[i]), n) > -FRAME_ROUND * long_;
    }
    return in_it;
}
#endif

#ifdef SIMPLE_FAR
// What is far off, past the places in the air (14 m), has no light of the street at the camera (the normal light's `FAR_LIGHT`): the
// mean light of the surfaces the picture shows about it, so many metres wide, and the hour's sky from above.
static const float AFAR_ABOUT = 12;
// How steep a way is there that ends in the sky, not at all and always: over open country, and where what is about it is lit by far more
// than the sky gives, so that lamps stand there, and houses.
static const float4 AFAR_UP = float4(0, 0.2, 0.4, 1);
// Past the grid (16 m from the camera) a way is followed in the picture, so far of the surface's distance (metres at least, at most), and
// what it goes behind is taken to stand so deep.
static const float3 AFAR_WAY = float3(0.4, 12, 60);
static const float AFAR_DEEP = 40;
// Four of its sixteen steps, as `simple_steps`.
uint afar_steps(float3 o, float3 d, float z, float2 size, uint first) {
    float3x3 inv = inverse3(basis());
    float reach = clamp(AFAR_WAY.x * z, AFAR_WAY.y, AFAR_WAY.z);
    [loop] for (uint i = first; i < 16; i += 4) {
        float f = (i + 1) / 16.0;
        float3 q = project(inv, o + d * (reach * f * f), size);
        if (!(q.z > 0.05) || any(q.xy < 0) || any(q.xy >= size)) break;
        float at = depth[int2(q.xy)];
        if (!(at > 0)) continue;
        float stands = lin_depth(at), over = q.z - stands;
        if (over > 0.3 + 0.01 * q.z && over < AFAR_DEEP && stands > 0.5 * z) return 1u << OCC_WAY_BLOCKED;
    }
    return 0;
}
groupshared float4 afar_seen[64];
groupshared float afar;
// Thread `gi`'s look at the picture about the surface at `place`, nothing where it shows something else.
float4 afar_look(uint gi, int2 pixel, float3 place, float3 n, float z, float2 size) {
    float3x3 r = basis();
    float turn = 2.39996323 * gi;
    float wide = AFAR_ABOUT / z * 0.5 * size.x / max(length(mul(r, float3(1, 0, 0))), 1e-3);
    int2 c = int2(pixel + float2(cos(turn), sin(turn)) * sqrt((gi + 0.5) / 64) * wide);
    float d = all(c >= 0) && all(c < int2(size)) ? depth[c] : 0;
    if (!(d > 0)) return 0;
    float zs = lin_depth(d), k = asfloat(k_before.Load(0));
    float3 v = position(r, c, zs, size) - place;
    float4 kept;
    // (What lies behind the surface gives it nothing: the room of an outer wall, seen through its window.)
    if (dot(v, n) < -0.5) return 0;
    if (!(k > 0 && k < 1e20) || dot(v, v) > 4 * AFAR_ABOUT * AFAR_ABOUT || kept_texel(c, d, zs, r, size, last_view(), kept).x < 0) return 0;
    float3 l = scrubbed(kept.rgb) * k;
#ifdef SIMPLE_SIGNS
    float level_sky = asfloat(sky.Load(KEPT_CUBE + 12));
    if (level_sky > 0) l *= min(1, (0.5 * SIGNS_LAMP + SIGNS_SKY * level_sky) / max(dot(l, LUMA), 1e-9));
#endif
    return float4(l, 1) / (1 + dot(v, v) / (AFAR_ABOUT * AFAR_ABOUT));
}
#endif

#ifdef SIMPLE_LISTED
// The placed probes alone (`simple_probes` runs over their list, in the trace's place for its own), for a slot
// without one costs its group and lights nothing. How many so far in this frame, and how many `simple_probes` has: words of these passes.
static const uint SIMPLE_COUNT = KEPT_STATE + 132, SIMPLE_HAS = KEPT_STATE + 136;
// reach sky in simple_lists, simple_groups: SKY_END
// reach words in simple_groups: 12
[numthreads(64, 1, 1)]
void simple_lists(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    uint p = probe_of(gid) * 64 + gi, n;
    if (p >= probes) return;
    if (!(asfloat(records.Load(p * 12 + 4)) >= 0)) {
        // (All that `simple_probes` does for such a one.)
        air_told(p, false, false);
        return;
    }
    if (probes > LISTED) return;
    sky.InterlockedAdd(SIMPLE_COUNT, 1, n);
    sky.Store(LIST_AT + n * 4, p);
}
[numthreads(1, 1, 1)]
void simple_groups()
{
    uint n = probes > LISTED ? probes : sky.Load(SIMPLE_COUNT);
    sky.Store2(SIMPLE_COUNT, uint2(0, n));
    words.Store3(0, uint3(min(n, GROUPS_ROW), (n + GROUPS_ROW - 1) / GROUPS_ROW, 1));
}
#endif

// A group a probe slot, a thread a texel. By full day outside each four threads look one way, somewhere else within it each
// frame; otherwise the light of the air about the surface.
// reach means in simple_probes: probes * 4
// reach flags in simple_probes: probes * 2
// reach sky in simple_probes: SKY_END
[numthreads(8, 8, 1)]
void simple_probes(uint3 gid : SV_GroupID, uint3 tid : SV_GroupThreadID, uint gi : SV_GroupIndex)
{
    // No return before the group's barriers.
    uint p = probe_of(gid);
#ifdef SIMPLE_LISTED
    if (probes <= LISTED) p = p < sky.Load(SIMPLE_HAS) ? sky.Load(LIST_AT + min(p, LISTED - 1) * 4) : probes;
#endif
    uint3 w = p < probes ? records.Load3(min(p, probes - 1) * 12) : uint3(0, asuint(-1.0), 0);
    float z = asfloat(w.y);
    bool active = z >= 0;
    float2 size = render_size();
    int2 pixel = int2(w.x & 0x1fff, (w.x >> 13) & 0x1fff);
    float3 n = unpack_normal(w.z);
    bool inside = has_stencil != 0 && (stencil[clamp(pixel, 0, int2(size) - 1)].g & stencil_bits) != 0;
    float day = !inside ? asfloat(sky.Load(KEPT_CUBE + 16)) : 0;
#ifdef SIMPLE_GLARE
    // (What stands in an opening, seen from the room: lit as the room is.)
    if (gi == 0) simple_framed = 0;
    GroupMemoryBarrierWithGroupSync();
    if ((hygiene & HY_ROOM) != 0 && active && day > 0 && z < 20 && (g4_flags & G4_OPENINGS) != 0 && gi < min(portal_count, 64u)
        && in_an_opening(gi, position(basis(), pixel, z, size)))
        InterlockedOr(simple_framed, 1);
    GroupMemoryBarrierWithGroupSync();
    if (simple_framed != 0) {
        inside = true;
        day = 0;
    }
#endif
    CubeLevels levels;
    levels.ground = asfloat(sky.Load3(KEPT_CUBE));
    levels.sky = asfloat(sky.Load(KEPT_CUBE + 12));
    float3 surface = active ? position(basis(), pixel, z, size) : 0;
    simple_met[gi] = 0;
#ifdef SIMPLE_FAR
    // (There the ways stay as they are from frame to frame: they are few.)
    bool distant = active && !inside && length(surface) > 16;
    float2 within = distant ? 0.5 : ray_offset(p);
#else
    const bool distant = false;
    float2 within = ray_offset(p);
#endif
    [branch] if (active && (day > 0 || distant)) {
        float3 look = texel_direction_at(float2(tid.xy & 6) + 2 * within, n);
#ifdef SIMPLE_FAR
        if (distant) simple_met[gi] = afar_steps(surface + n * (0.02 + 0.004 * z), look, z, size, (tid.x & 1) + (tid.y & 1) * 2);
#endif
        [branch] if (day > 0) simple_met[gi] |= simple_steps(surface + n * (0.02 + 0.004 * z), n, look, (tid.x & 1) + (tid.y & 1) * 2);
#ifdef SKYWARD
        simple_clear[gi] = up_clear;
#endif
    }
    air_about(gi, p, active && day < 1, surface, n);
#ifdef SIMPLE_FAR
    float3 afar_off = abs(surface) * float3(1, 1, 2);
    // (By night up to some way past the air the mean held for the outside stands, the street's at the camera: nothing of it from 27 metres on, or 10
    // under the camera, as the normal light has it.)
    float beyond_air = smoothstep(9, 13, max(afar_off.x, max(afar_off.y, afar_off.z)));
    float beyond_street = 1 - (1 - smoothstep(17, 27, length(surface.xy))) * (1 - smoothstep(5, 10, -surface.z)) * (1 - smoothstep(5, 15, surface.z));
    if (gi == 0) afar = active && !inside && day < 1 ? beyond_air * lerp(1, beyond_street, kept_night()) : 0;
    afar_seen[gi] = 0;
    [branch] if (active && !inside && day < 1 && max(afar_off.x, max(afar_off.y, afar_off.z)) > 9 && kept_history != 0) afar_seen[gi] = afar_look(gi, pixel, surface, n, z, size);
#endif
    if (gi == 0) probe_albedo = active && day > 0 ? local_albedo(pixel) : 0;
#ifdef SKYWARD
    if (gi == 0) up_room = active && day > 0 && by_a_room(pixel, z, size) ? 1 : 0;
#endif
    GroupMemoryBarrierWithGroupSync();
    if (gi < 6) air_face(gi, inside);
    // By day outside, what each four threads' way met.
    uint quad = gi & ~9u;
    uint met = simple_met[quad] | simple_met[quad + 1] | simple_met[quad + 8] | simple_met[quad + 9];
    bool blocked = (met & (1u << OCC_WAY_BLOCKED)) != 0;
#ifdef SKYWARD
    // (One of the four threads of a way counts for it.)
    float way_up = active && day > 0 ? texel_direction_at(float2(tid.xy & 6) + 2 * within, n).z : -1;
    up_way(gi, active && day > 0 && gi == quad && up_room == 0, float2(met == 0 ? 1 : 0, blocked ? 1 : 0), way_up,
        min(min(simple_clear[quad], simple_clear[quad + 1]), min(simple_clear[quad + 8], simple_clear[quad + 9])));
#endif
    GroupMemoryBarrierWithGroupSync();
    float3 dir = texel_direction(tid.xy, n);
    // The light from each way as the sides have it, brought to what the six give a surface of this normal: they are too few to
    // keep the light level with the surface apart from what is under it.
    float3 light = air_towards(dir), due = air_towards(n);
    float facing = max(dot(dir, n), 0);
    simple_open[gi] = float4(met == 0 ? 1 : 0, blocked ? 1 : 0, facing * dot(light, LUMA), facing);
    GroupMemoryBarrierWithGroupSync();
    for (uint a = 32; a > 0; a >>= 1) {
        if (gi < a) simple_open[gi] += simple_open[gi + a];
#ifdef SIMPLE_FAR
        if (gi < a) afar_seen[gi] += afar_seen[gi + a];
#endif
        GroupMemoryBarrierWithGroupSync();
    }
#ifdef SIMPLE_COLOUR
    if (inside && mend_on()) light = less_coloured(light);
#endif
    float2 on_it = simple_open[0].zw;
    if (on_it.x > 0) light *= clamp(dot(due, LUMA) * on_it.y / on_it.x, 0.25, 4);
#ifdef SIMPLE_STEADY
    float steady = steady_factor(dot(due, LUMA), inside, levels.sky, day);
    light *= steady;
#endif
#ifdef SIMPLE_FAR
    [branch] if (afar > 0) {
        float3 level = afar_seen[0].w > 0 ? KEPT_SHARE * afar_seen[0].rgb / afar_seen[0].w : 0;
        float built = saturate(0.5 * log2(max(dot(level, LUMA), 1e-9) / max(2 * levels.sky, 1e-9)));
        float2 steep = lerp(AFAR_UP.xy, AFAR_UP.zw, built);
        float up = blocked ? 0 : smoothstep(steep.x, steep.y, dir.z);
        // (The hour's ground where the way goes down to it, a surface's share of that where it meets one.)
        level = max(level, (blocked || dir.z > 0 ? 0.3 : 1) * levels.ground);
        light = lerp(light, levels.sky > 0 ? lerp(level, cube_held(dir, levels.sky), up) : level, afar);
    }
#endif
    if (day > 0 && levels.sky > 0) {
        float2 open = simple_open[0].xy;
        uint way = met == 0 ? OCC_WAY_OPEN : blocked ? OCC_WAY_BLOCKED : OCC_WAY_UNSEEN;
        float p_open = open.x + open.y > 0 ? open.x / (open.x + open.y) : 0.5;
#ifdef SKYWARD
        if (gi == 0 && up_tells(p) && (hygiene & HY_HOLD) == 0) skyward_told();
        [branch] if (way == OCC_WAY_UNSEEN && up_room == 0 && way_up > 0) p_open = skyward(way_up, 2);
#endif
        // (In the scene's units, as the rest: to the probes' below.)
        light = lerp(light, sky_term(light, false, surface + n * (0.02 + 0.004 * z), n, dir, probe_albedo, 1, 0, way, p_open, levels), day);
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
    if (gi != 0) return;
#ifdef SIMPLE_LISTED
    if (p >= probes) return;
#endif
#ifdef SIMPLE_LEVELS
    if (active && inv_k > 0 && inv_k < 1e20 && (hygiene & HY_HOLD) == 0) {
        uint material = has_stencil != 0 ? stencil[clamp(pixel, 0, int2(size) - 1)].g : 0;
        float level = dot((lights[0].rgb + lights[1].rgb) / 64, LUMA) / inv_k;
#ifdef SIMPLE_STEADY
        levels_count(day < 1 ? level / steady : level, level, inside, surface, n, material);
#else
        levels_count(level, level, inside, surface, n, material);
#endif
    }
#endif
#ifdef SIMPLE_GLARE
    uint kind = has_stencil != 0 ? stencil[clamp(pixel, 0, int2(size) - 1)].g : 0;
    told_near = active && has_stencil != 0 && length(surface) < NEAR_IT && simple_framed == 0 && (kind & 3) != 1 && (kind & 7) != 2;
#endif
    air_told(p, active, inside);
    if (active) {
        means.Store(p * 4, e5((lights[0].rgb + lights[1].rgb) / 64));
        uint shift = (p & 1) * 16;
        uint old;
        flags.InterlockedOr((p / 2) * 4, 8u << shift, old);
    }
}
