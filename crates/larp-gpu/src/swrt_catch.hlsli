// One still view, each kind of ray by itself (`LARP_SWRT_CATCH`; part of `swrt.hlsl`): for data, no light of the picture's. From the
// surfaces the first frame shows, a cell of 4 x 4 pixels each, a ray of each kind a frame, summed over many frames in `words`, 128
// bytes a cell:
// - 0: the surface's place in the world and its depth; 16: its normal and its stencil;
// - 32: bounce, the light that comes to it off the tree's surfaces, by the cosine (three sums), and the rays;
// - 48: ways open to the outside low, high (`cache_sky`'s test), ways closed within a metre, ways the tree leaves open;
// - 64: the light its mirror ray meets (three sums), and how far off;
// - 80: its lamps' light without shadows, with them, sun rays that get out, the cosine to the sun;
// - 96: the bounce rays' distances, how many ended on a surface seen before, mirror rays that met nothing;
// - 112: the sun's way (the sky cube's brightest place) and that place's light, the same in every cell.
// Everything past the tree's reach is open to it.
// Behind the cells: 24 x 24 x 8 places in the air a metre apart about the camera, six sides of 16 bytes each: the light from there
// (three sums) and the rays' weight; then the first place.
// reach words in catch_first, catch_sun, catch_rays, catch_air: (width / 4) * (height / 4) * CATCH_CELL + 24 * 24 * 8 * 96 + 32
// reach tree in catch_rays, catch_air: tree_bytes
// reach sky in catch_rays, catch_air: SKY_END
static const uint CATCH_CELL = 128;
#define catch_cells (uint2(width, height) / 4)
#define CATCH_AIR (catch_cells.x * catch_cells.y * CATCH_CELL)
void catch_add(uint at, float4 v) { words.Store4(at, asuint(asfloat(words.Load4(at)) + v)); }

[numthreads(8, 8, 1)]
void catch_first(uint3 id : SV_DispatchThreadID)
{
    if (all(id.xy == 0)) words.Store4(CATCH_AIR + 24 * 24 * 8 * 96, asuint(float4(floor(eye()) - float3(12, 12, 2) + 0.5, 1)));
    if (any(id.xy >= catch_cells)) return;
    int2 pixel = int2(id.xy) * 4 + 2;
    uint at = (id.y * catch_cells.x + id.x) * CATCH_CELL;
    float d = depth[pixel];
    float3x3 r = basis();
    float z = d > 0 ? lin_depth(d) : 0;
    float3 x = position(r, pixel, z, render_size());
    words.Store4(at, asuint(float4(d > 0 ? eye() + x : 0, z)));
    words.Store4(at + 16, uint4(asuint(d > 0 ? depth_normal(r, pixel, x, z, render_size()) : 0), has_stencil != 0 ? stencil[pixel].g : 0));
}
// The sky cube's brightest place: its light and which it is in one word.
[numthreads(8, 8, 6)]
void catch_sun(uint3 id : SV_DispatchThreadID)
{
    if (any(id.xy >= 64)) return;
    float l = dot(sky_cube.Load(int4(id.xy * 2, id.z, 0)).rgb, LUMA);
    uint was, w = uint(clamp((log2(max(l, 1e-9)) + 30) * 2000, 0, 131071)) << 15 | id.z << 12 | id.y << 6 | id.x;
    words.InterlockedMax(CATCH_AIR + 24 * 24 * 8 * 96 + 16, w, was);
}
float3 catch_sun_way(out float light) {
    uint w = words.Load(CATCH_AIR + 24 * 24 * 8 * 96 + 16), f = w >> 12 & 7;
    light = exp2((w >> 15) / 2000.0 - 30);
    float2 u = (float2(w & 63, w >> 6 & 63) * 2 + 0.5) / 64 - 1;
    return normalize(f == 0 ? float3(1, -u.y, -u.x) : f == 1 ? float3(-1, -u.y, u.x) : f == 2 ? float3(u.x, 1, u.y) : f == 3 ? float3(u.x, -1, -u.y) : f == 4 ? float3(u.x, -u.y, 1) : float3(-u.x, -u.y, -1));
}
void catch_lamps(uint gi, bool on, float3 x, float reach_most, inout uint seed) {
    float2 mine = 0;
    uint n = on ? min(count, 384u) : 0;
    for (uint i = gi; i < n; i += 64) {
        float l = lamp_reach(i, x, reach_most);
        mine.x += l;
        if (l > 0 && room_random(seed) * mine.x < l) mine.y = i;
    }
    room_lamps[gi] = mine;
}
void catch_lamps_sum() {
    float sum = 0;
    for (uint j = 0; j < 64; j++) { sum += room_lamps[j].x; room_lamps_to[j] = sum; }
}
// The light of a surface a ray met (the scene's units): what was seen on it, else grey under a lamp and the sky one way, no more.
float3 catch_hit(uint gi, bool met, uint root, float3 x, float3 at, float3 face, float reach_most, inout uint seed, out bool known) {
    known = false;
    float3 light = 0, a = abs(face), unused_face, to;
    uint axis = a.z >= max(a.x, a.y) ? 2 : a.x >= a.y ? 0 : 1, side = axis * 2 + (face[axis] < 0 ? 1 : 0);
    [loop] for (uint k = 0; k < 2 && met && !known; k++) {
        int3 c = int3(floor((eye() + at - face * (0.15 * k)) / occ_cell));
        int cell = occ_at(c, occ_origin());
        uint age;
        if (cell >= 0) known = kept_read(uint(cell / 4) * 6 + side, c, kept_clock(), light, age);
    }
    float far, reach_sky = reach_most;
    float3 lamp = lamp_drawn(met && !known, x, at, face, reach_most, seed, to, far), start = at + face * 0.02, off = way_off(face, seed);
    bool shade = met && !known && dot(lamp, LUMA) > 0 && far > 0.05;
    bool hidden = tree_walk(gi, shade, root, start + tree_shift(), to * rsqrt(max(dot(to, to), 1e-12)), true, far, unused_face);
    bool closed = tree_walk(gi, met && !known, root, start + tree_shift(), off, true, reach_sky, unused_face);
    if (known) return light;
    if (!met) return 0;
    return GREY * ((hidden ? 0 : lamp) + (!closed && !curtained(eye() + start, off) ? outside_light(off) : 0));
}

[WaveSize(32)]
[numthreads(8, 8, 1)]
void catch_rays(uint3 id : SV_DispatchThreadID, uint gi : SV_GroupIndex)
{
    uint root = tree.Load(0);
    bool on = all(id.xy < catch_cells) && root != 0;
    uint at = on ? (id.y * catch_cells.x + id.x) * CATCH_CELL : 0;
    float4 place = on ? asfloat(words.Load4(at)) : 0;
    float3 n = on ? asfloat(words.Load3(at + 16)) : float3(0, 0, 1);
    on = on && place.w > 0;
    float3 x = place.xyz - eye(), shift = tree_shift(), face, unused_face, to;
    float reach_most = asfloat(tree.Load(28)), far;
    uint seed = (id.y * 4096 + id.x) * 1973u + value * 9277u + 26699u;
    catch_lamps(gi, on, x, reach_most, seed);
    GroupMemoryBarrierWithGroupSync();
    if (gi == 0) catch_lamps_sum();
    GroupMemoryBarrierWithGroupSync();
    float3 o = x + n * (0.02 + 0.004 * place.w);
    // The bounce, and with the same ray what is near and what is open.
    float3 d = way_off(n, seed);
    float t = reach_most;
    bool met = tree_walk(gi, on, root, o + shift, d, false, t, face), known;
    float3 light = catch_hit(gi, met, root, x, o + d * t, face, reach_most, seed, known);
    bool out_of_it = on && !met && !curtained(eye() + o, d);
    float high = smoothstep(WINDOW_SKY_LOW, WINDOW_SKY_HIGH, d.z);
    // The mirror's ray (the camera has not moved).
    float3 m = reflect(x * rsqrt(max(dot(x, x), 1e-12)), n);
    float tm = reach_most;
    bool mirrored = tree_walk(gi, on, root, o + shift, m, false, tm, face), known_too;
    float3 shown = catch_hit(gi, mirrored, root, x, o + m * tm, face, reach_most, seed, known_too);
    if (!mirrored) shown = outside_light(m);
    // A lamp's shadow on the surface itself.
    float3 lamp = lamp_drawn(on, x, o, n, reach_most, seed, to, far);
    bool lit = dot(lamp, LUMA) > 0;
    bool hidden = tree_walk(gi, lit && far > 0.05, root, o + shift, to * rsqrt(max(dot(to, to), 1e-12)), true, far, unused_face);
    // The sun's.
    float bright, ts = reach_most;
    float3 s = catch_sun_way(bright);
    float cs = dot(n, s);
    bool shut = tree_walk(gi, on && cs > 0, root, o + shift, normalize(s + 0.0047 * way_off(s, seed)), true, ts, unused_face);
    if (!on) return;
    catch_add(at + 32, float4(light, 1));
    catch_add(at + 48, float4(out_of_it ? 1 - high : 0, out_of_it ? high : 0, met && t < 1 ? 1 : 0, met ? 0 : 1));
    catch_add(at + 64, float4(shown, tm));
    catch_add(at + 80, float4(dot(lamp, LUMA), hidden ? 0 : dot(lamp, LUMA), cs > 0 && !shut ? 1 : 0, 0));
    words.Store(at + 92, asuint(cs));
    catch_add(at + 96, float4(t, met && known ? 1 : 0, mirrored ? 0 : 1, 0));
    words.Store4(at + 112, asuint(float4(s, bright)));
}

groupshared float4 catch_way[64];
groupshared float3 catch_light[64];
[WaveSize(32)]
[numthreads(64, 1, 1)]
void catch_air(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    uint root = tree.Load(0), nth = gid.x;
    float4 low = asfloat(words.Load4(CATCH_AIR + 24 * 24 * 8 * 96));
    bool on = root != 0 && low.w != 0;
    float3 x = low.xyz + float3(nth % 24, nth / 24 % 24, nth / 576) - eye(), face;
    float reach_most = asfloat(tree.Load(28));
    uint seed = (nth * 64 + gi) * 1973u + value * 9277u + 26699u;
    catch_lamps(gi, on, x, reach_most, seed);
    GroupMemoryBarrierWithGroupSync();
    if (gi == 0) catch_lamps_sum();
    GroupMemoryBarrierWithGroupSync();
    float z = 1 - 2 * room_random(seed), turn = 6.2831853 * room_random(seed), t = reach_most;
    float3 d = float3(sqrt(max(1 - z * z, 0)) * float2(cos(turn), sin(turn)), z);
    bool met = tree_walk(gi, on, root, x + tree_shift(), d, false, t, face), known;
    float3 light = catch_hit(gi, met, root, x, x + d * t, face, reach_most, seed, known);
    if (on && !met && !curtained(eye() + x, d)) light = outside_light(d);
    catch_way[gi] = float4(d, 0);
    catch_light[gi] = light;
    GroupMemoryBarrierWithGroupSync();
    if (!on || gi >= 6) return;
    float4 sum = 0;
    for (uint i = 0; i < 64; i++) sum += max(dot(catch_way[i].xyz, CACHE_SIDES[gi]), 0) * float4(catch_light[i], 1);
    catch_add(CATCH_AIR + nth * 96 + gi * 16, sum);
}
