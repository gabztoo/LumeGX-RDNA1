// The simple light held steady (`LARP_SIMPLE_STEADY`, `screenprobes/simple/steady.rs`): what each surface gets stays what the
// air about it has, but
// - outside a surface too far for the air (past 14 m) takes the level of the place about the camera, whatever way it looks, in
//   place of the mean of what is on screen, and those before it go over to that little by little (`air_far`);
// - by night a surface whose light is far over what such places have is brought nearer to them, all its ways by one factor,
//   the same from every view. Under that nothing changes, nor in rooms while there is daylight.
// With SIMPLE_STEADY; with SIMPLE_LEVELS the levels are counted for the log. Pasted before the simple light's own text.

// In `sky`, past `KEPT_SWITCHED`: the place's light (three words, then 1 where there is one), and whether the camera is
// outside (1).
static const uint PLACE_AT = KEPT_STATE + 96;
static const uint PLACE_OUTSIDE = PLACE_AT + 16;
// The light no surface is changed under (the scene's units), and the most EV one gets past it. Outside by night: ray-traced
// streets have 0.02 in the middle and 0.08 to 0.19 for the brightest hundredth, beside a lit motel sign up to 4.6; with the
// day a share of the sky more. In rooms: of 40 ray-traced looks at night the brightest room has 2.0 in the middle and 2.5
// for its brightest hundredth, and that light is right: only what is over it is held.
static const float STEADY_OUTSIDE = 0.3;
static const float STEADY_SKY = 1.4;
static const float STEADY_ROOM = 2.5;
static const float STEADY_OVER = 1.0;

// What the light of a surface of level `l` is multiplied by; `day`: outside, how far it is day.
float steady_factor(float l, bool inside, float level_sky, float day) {
    float share = inside ? kept_night() : 1 - day;
    if (!(l > 1e-9) || !(l < 1e20) || !(share > 0)) return 1;
    float x = log2(l / (inside ? STEADY_ROOM : STEADY_OUTSIDE + STEADY_SKY * level_sky));
    return x > 0 ? lerp(1, exp2(STEADY_OVER * (1 - exp(-x / STEADY_OVER)) - x), share) : 1;
}

#ifdef SIMPLE_LEVELS
// Four counts of 64 levels a quarter of an EV apart, from 2^-12 on: outside before and after, inside before and after.
// reach sky in simple_level: SKY_END
static const uint LEVELS_AT = 4096;
// Then the surfaces seen, by a hash of the metre of the world and the side they face: the key, bit 0 where it was ever past
// 14 m, and for each twelfth of a turn the light shown there (how often in the high 10 bits, the sum of `levels_word`).
static const uint SURFACES_AT = LEVELS_AT + 1024;
static const uint SURFACES = 1024;
static const uint SURFACE_WORDS = 14;
uint levels_word(float l) { return uint(clamp((log2(max(l, 1e-9)) + 16) * 170, 0, 4095)); }
void levels_count(float before, float after, bool inside, float3 surface, float3 n, uint material) {
    uint old;
    uint2 bin = uint2(clamp((log2(max(float2(before, after), 1e-9)) + 12) * 4, 0, 63));
    sky.InterlockedAdd(LEVELS_AT + (inside ? 512 : 0) + bin.x * 4, 1, old);
    sky.InterlockedAdd(LEVELS_AT + (inside ? 768 : 256) + bin.y * 4, 1, old);
    // Not the first half minute, while the light still comes; one frame in eight; no figure, person or vehicle.
    if (asfloat(sky.Load(KEPT_CLOCK)) < 900 || value % 8 != 0 || (material & 3) == 1 || (material & 7) == 2) return;
    int3 c = int3(floor(eye() + surface + 0.02 * n));
    float3 a = abs(n);
    if (max(a.x, max(a.y, a.z)) < 0.9) return;   // (one side, not a corner's or a leaf's)
    uint side = a.z >= max(a.x, a.y) ? (n.z < 0 ? 5 : 4) : a.x >= a.y ? (n.x < 0 ? 1 : 0) : (n.y < 0 ? 3 : 2);
    uint key = ((c.x & 1023) | (c.y & 1023) << 10 | (c.z & 255) << 20 | side << 28) + 1;
    uint at = SURFACES_AT + (key * 2654435761u >> 22) * SURFACE_WORDS * 4;
    sky.InterlockedCompareExchange(at, 0, key, old);
    if (old != 0 && old != key) return;
    if (max(abs(surface.x), abs(surface.y)) > 14) sky.InterlockedOr(at + 4, 1, old);
    float3x3 b = basis();
    at += 8 + uint((atan2(b[1].z, b[0].z) / 6.2831853 + 0.5) * 12) % 12 * 4;
    if (sky.Load(at) >> 22 < 960) sky.InterlockedAdd(at, 1u << 22 | levels_word(after), old);
}
#endif

groupshared float4 place_sum[64];
groupshared int place_outside;

// Once a frame, before the probes: the light of the place about the camera, the mean over places of the air all round
// (by the logarithm, so that no one lamp is the level), whatever is on screen. While the camera is outside: as the probes of
// the frame before were.
[numthreads(64, 1, 1)]
void simple_level(uint gi : SV_GroupIndex)
{
    bool anew = (hygiene & HY_RESET) != 0;
    uint2 clock = kept_clock();
    float3 e = eye();
    float4 sum = 0;
    float n = 0;
    int outside = 0;
    if (gi == 0) place_outside = 0;
    GroupMemoryBarrierWithGroupSync();
    [loop] for (uint i = 0; i < 8; i++) {
        uint nth = gi * 8 + i;
        uint id = nth * 64 + value * 37 % 64;
        int s = id < AIR_PLACES ? 1 : 2;
        int3 low = air_low(e, s);
        int3 k = low + ((int3(id & 31, (id >> 5) & 31, (id >> 10) & 15) - low) & (AIR_CELLS - 1));
        uint at = air_at(k, s);
        uint held = sky.Load(at + 24), when = held >> 12;
        if (when != 0 && (held & 0xfff) == air_tag(k) && when >= clock.y && clock.x - when <= (anew ? 2u : KEPT_LIFE)) {
            float3 l = 0;
            [unroll] for (uint f = 0; f < 6; f++) l += un_e5(sky.Load(at + f * 4)) / 6;
            float y = dot(l, LUMA);
            if (y > 1e-9 && y < 1e20) { sum += float4(l / y, log2(y)); n += 1; }
        }
        uint told = sky.Load(KEPT_PROBES_AT + nth * 64 + 4) & 3;
        outside += told == 1 ? 1 : told == 2 ? -1 : 0;
    }
    InterlockedAdd(place_outside, outside);
    // (64 more with each logarithm, so that none is below nothing; taken off with the count.)
    place_sum[gi] = float4(sum.rgb, sum.w + 64 * n);
    GroupMemoryBarrierWithGroupSync();
#ifdef SIMPLE_LEVELS
    if (anew) [loop] for (uint c = gi; c < SURFACES * SURFACE_WORDS; c += 64) sky.Store(SURFACES_AT + c * 4, 0);
#endif
    if (gi != 0) return;
    sky.Store(PLACE_OUTSIDE, place_outside > 0 ? 1 : 0);
    if ((hygiene & HY_HOLD) != 0) return;
    float4 all_of = 0;
    [loop] for (uint j = 0; j < 64; j++) all_of += place_sum[j];
    // Each place's colour has the luminance 1: their sum's is their number.
    float count = dot(all_of.rgb, LUMA);
    float4 old = asfloat(sky.Load4(PLACE_AT));
    bool have = !anew && old.w > 0 && all(old.rgb >= 0) && all(old.rgb < 1e20);
    if (count >= (have ? 8 : 1) && place_outside >= 0) {
        float3 now = all_of.rgb / count * exp2(all_of.w / count - 64);
        // Some three seconds, so that a step from a dark alley into a lit street is none far off; another place's or another hour's is not gone to by and by.
        bool near = have && abs(log2(max(dot(now, LUMA), 1e-9) / max(dot(old.rgb, LUMA), 1e-9))) < 4;
        old = float4(near ? lerp(old.rgb, now, eased(0.011)) : now, 1);
    } else if (!have) old = 0;
    sky.Store4(PLACE_AT, asuint(old));
}
