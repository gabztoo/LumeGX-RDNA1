//! The means and the light grid as they were before they ran in one chain (`LARP_LIGHT_LEAN=0`, [`crate::screenprobes::whole`]):
//! two depth layers a cell, always the same value, a sky mean nothing reads any more, and a wait on everything before, between
//! and behind. For one version, to compare; the holds read either grid by its own [`GRID`].

/// Each cell and each spread cell: three float4.
const CELL_BYTES: u32 = 48;
pub(super) const LEVEL_BYTES: u64 = (super::CELLS_AT + 2 * super::CELLS_WIDE * super::CELLS_HIGH * CELL_BYTES) as u64;

pub(super) const GRID: &str = r"
#define CELLS_WIDE 64
#define CELLS_HIGH 36
#define CELLS_AT 256
#define CELL_BYTES 48
#define SPREAD_AT (256 + 64 * 36 * 48)
// The depth of a layer that is not there: none agrees with it.
#define NO_LAYER 1.0e30
// Fading from the half of what splits a cell, not at all from some three times as far.
float agree(float a, float b) { return 1.0 - smoothstep(0.5, 1.5, abs(a - b)); }
";

pub(super) const CELLS: &str = r"
RWTexture2D<float4> scene : register(u0);
Texture2D<float4> albedo : register(t0);
RWByteAddressBuffer level : register(u1);
cbuffer C : register(b0) { float factor; uint width; uint height; float power; float low; uint use_local; uint use_mask; float most_times; };
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= CELLS_WIDE || id.y >= CELLS_HIGH) return;
    float2 size = float2(width, height) / float2(CELLS_WIDE, CELLS_HIGH);
    float3 lit[16];
    float deep[16];
    // No texel counts for more than this many times the whole screen's eased light: a lamp's
    // bulb or a neon sign is a light, not a lit surface, and one texel on it made its cell
    // the brightest place around (the sign's colour in blocks on its wall, a lamp's post
    // flashing in the frames a texel fell on the bulb).
    float most = most_times * asfloat(level.Load(8));
    if (!(most > 0.0 && most < 65504.0)) most = 65504.0;
    uint k;
    for (k = 0; k < 16; k++) {
        uint2 at = uint2((float2(id.xy) + (float2(k & 3, k >> 2) + 0.5) / 4.0) * size);
        at = min(at, uint2(width - 1, height - 1));
        lit[k] = 0.0;
        deep[k] = NO_LAYER;
        float3 a = albedo[at].rgb;
        if (max(a.r, max(a.g, a.b)) < 0.02) continue;
        float3 c = scene[at].rgb;
        float l = dot(c, float3(0.2126, 0.7152, 0.0722));
        if (!(l >= 0.0 && l < 65504.0)) continue;
        // (and the further past it, the less of its colour: a red and a blue tube under a
        // cell's texels in turn tinted the wall red and blue in turn)
        lit[k] = l > most ? lerp(c * (most / l), most.xxx, 1.0 - most / l) : c;
        deep[k] = 0.0;
    }
    // No depth is read (`depth_on` is off: the plane came back all zeros),
    // so every counted texel's depth is 0, the middle of the cell's depths
    // is 0 and its share in each layer was `smoothstep(-0.25, 0.25, 0)`,
    // exactly one half: the near and far sums, layers and depths were the
    // same value twice. One sum is kept and stored in both places, so the
    // buffer holds what it held, word for word, until depth returns.
    float4 near_sum = 0.0;
    for (k = 0; k < 16; k++) {
        if (deep[k] == NO_LAYER) continue;
        near_sum += float4(lit[k], 1.0) * 0.5;
    }
    float4 near_layer = 0.0;
    float2 at_depth = NO_LAYER;
    if (near_sum.a > 0.001) {
        near_layer = float4(near_sum.rgb / near_sum.a, near_sum.a / 16.0);
        at_depth = 0.0;
    }
    uint cell = CELLS_AT + (id.y * CELLS_WIDE + id.x) * CELL_BYTES;
    level.Store4(cell, asuint(near_layer));
    level.Store4(cell + 16, asuint(near_layer));
    level.Store2(cell + 32, asuint(at_depth));
}
";

pub(super) const SPREAD: &str = r"
RWByteAddressBuffer level : register(u1);
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= CELLS_WIDE || id.y >= CELLS_HIGH) return;
    // The cell's two depths are one (`CELLS`: no depth is read), as are
    // every neighbour's two layers, so the near and far layer sums below
    // were the same accumulation twice: one is kept and stored in both
    // places. The whole-cell `sum`/`weight` still add both layers in
    // their old order, so their rounding is unchanged.
    float mine = asfloat(level.Load(CELLS_AT + (id.y * CELLS_WIDE + id.x) * CELL_BYTES + 32));
    float3 sum = 0.0;
    float weight = 0.0;
    float3 near_sum = 0.0;
    float weights = 0.0;
    for (int y = -3; y <= 3; y++) {
        for (int x = -3; x <= 3; x++) {
            int2 c = int2(id.xy) + int2(x, y);
            if (any(c < 0) || c.x >= CELLS_WIDE || c.y >= CELLS_HIGH) continue;
            uint at = CELLS_AT + uint(c.y * CELLS_WIDE + c.x) * CELL_BYTES;
            float theirs = asfloat(level.Load(at + 32));
            float bell = exp(-0.22 * float(x * x + y * y));
            float agree_mine = agree(mine, theirs);
            // Both layers hold this one value (`CELLS`): read once, added
            // twice in the old order, so every sum rounds as it did.
            float4 cell = asfloat(level.Load4(at));
            if (cell.a > 0.0 && all(cell.rgb >= 0.0) && all(cell.rgb < 65504.0)) {
                float w = bell * cell.a;
                float k = w * agree_mine;
                for (uint j = 0; j < 2; j++) {
                    sum += cell.rgb * w;
                    weight += w;
                    if (k > 0.0) {
                        near_sum += cell.rgb * k;
                        weights += k;
                    }
                }
            }
        }
    }
    float mean = asfloat(level.Load(8));
    if (!(mean >= 0.0 && mean < 65504.0)) mean = 0.0;
    float3 around = weight > 0.001 ? sum / weight : mean.xxx;
    uint out_at = SPREAD_AT + (id.y * CELLS_WIDE + id.x) * CELL_BYTES;
    level.Store3(out_at, asuint(around));
    float4 near_layer = float4(around, NO_LAYER);
    // A layer few texels stand for (a lamp's bulb before a far street, one texel of a cell)
    // is not the light of its depth: by its weight around, up to one whole cell's, it goes
    // from the light of every depth to its own. On its own it lit the lamp's post with the
    // bulb's light in the frames a texel fell on the bulb.
    if (mine != NO_LAYER && weights > 0.0001) near_layer = float4(lerp(around, near_sum / weights, saturate(weights)), mine);
    level.Store4(out_at + 16, asuint(near_layer));
    level.Store4(out_at + 32, asuint(near_layer));
}
";

pub(super) const AVERAGE: &str = r"
// The share of a new level taken each frame: about half a second to follow a
// change at 30 frames a second.
#define ADAPT 0.06
RWTexture2D<float4> scene : register(u0);
Texture2D<float4> albedo : register(t0);
RWByteAddressBuffer level : register(u1);
cbuffer C : register(b0) { float factor; uint width; uint height; float power; float low; uint use_local; uint flags; };
groupshared float sums[256];
groupshared float colours[256];
groupshared float counts[256];
groupshared float3 skies[256];
groupshared float2 seen[256];
// The sky is in view where this share of the texels looked at show it.
#define SKY_IN_VIEW 0.03
[numthreads(16, 16, 1)]
void main(uint3 t : SV_GroupThreadID)
{
    uint i = t.y * 16 + t.x;
    float s = 0.0;
    float r = 0.0;
    float n = 0.0;
    // The sky: the texels the G-buffer holds nothing for (its colour all zero), none counted for
    // more than four times the sky kept (the sun's disc is not the sky).
    float3 sky = 0.0;
    float2 saw = 0.0;
    float3 kept = asfloat(level.Load3(16));
    float most = 4.0 * dot(kept, float3(0.2126, 0.7152, 0.0722));
    if (!(most > 0.0 && most < 65504.0)) most = 65504.0;
    for (uint y = t.y * 8 + 4; y < height; y += 128) {
        for (uint x = t.x * 8 + 4; x < width; x += 128) {
            float3 a = albedo[uint2(x, y)].rgb;
            saw.y += 1.0;
            if (max(a.r, max(a.g, a.b)) == 0.0) {
                float3 c = scene[uint2(x, y)].rgb;
                float l = dot(c, float3(0.2126, 0.7152, 0.0722));
                if (l >= 0.0 && l < 65504.0 && all(c >= 0.0)) {
                    sky += l > most ? c * (most / l) : c;
                    saw.x += 1.0;
                }
            }
            if (max(a.r, max(a.g, a.b)) < 0.02) continue;
            float lit = dot(scene[uint2(x, y)].rgb, float3(0.2126, 0.7152, 0.0722));
            // Not finite, or a texel the title wrote no light into: out.
            if (!(lit >= 0.0 && lit < 65504.0)) continue;
            s += lit;
            // The colour squared, near enough to linear (as the fill takes it).
            r += dot(a * a, float3(0.2126, 0.7152, 0.0722));
            n += 1.0;
        }
    }
    sums[i] = s;
    colours[i] = r;
    counts[i] = n;
    skies[i] = sky;
    seen[i] = saw;
    GroupMemoryBarrierWithGroupSync();
    for (uint k = 128; k > 0; k >>= 1) {
        if (i < k) {
            sums[i] += sums[i + k];
            colours[i] += colours[i + k];
            counts[i] += counts[i + k];
            skies[i] += skies[i + k];
            seen[i] += seen[i + k];
        }
        GroupMemoryBarrierWithGroupSync();
    }
    if (i == 0) {
        float2 now = counts[0] > 0.0 ? float2(sums[0], colours[0]) / counts[0] : 0.0;
        // The fill and the holds read the level eased over some frames (bytes 8
        // and 12), as an eye adapts: taken fresh each frame, a lamp or a sunlit
        // window turning into view lifted every shadow at once and dropped them
        // as it left.
        float2 was = float2(asfloat(level.Load(8)), asfloat(level.Load(12)));
        bool have = all(was >= 0.0) && all(was < 65504.0) && was.x > 0.0;
        float2 eased = have ? lerp(was, now, ADAPT) : now;
        level.Store(0, asuint(now.x));
        level.Store(4, asuint(now.y));
        level.Store(8, asuint(eased.x));
        level.Store(12, asuint(eased.y));
        // The sky's light, kept while no sky is in view (looking down, under a roof) and eased
        // towards what is seen while it is.
        // Not in a room (flag 2): what shows no surface there is a window, a lamp or a sign, and
        // taken for the sky each raised the sky kept, which then stayed raised out of view.
        if ((flags & 2u) == 0 && seen[0].y > 0.0 && seen[0].x >= SKY_IN_VIEW * seen[0].y) {
            float3 sky_now = skies[0] / seen[0].x;
            float3 sky_was = asfloat(level.Load3(16));
            bool sky_have = all(sky_was >= 0.0) && all(sky_was < 65504.0) && any(sky_was > 0.0);
            level.Store3(16, asuint(sky_have ? lerp(sky_was, sky_now, ADAPT) : sky_now));
        }
    }
}
";
