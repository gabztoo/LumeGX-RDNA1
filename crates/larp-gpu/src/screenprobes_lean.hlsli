// Passes that give what others of the lighting give with less work (`crate::screenprobes::lean`), each behind a switch.
// Pasted behind the pass's text for these programs alone, so the text and the programs of the others stay as they are.

// ---- The mirror rays' exits (LARP_LIGHT_EXITS). A ray's way over the picture is a straight line. It leaves the room only
// where it passes sky or a surface outside, so one whose box on the picture holds none has no exit, whatever it meets.
//   view_rows    `keep_view`, and for 32 x 32 cells of the picture whether sky or a surface outside shows there;
//   rows_table   for each pair of rows the cells of all rows between them, so a box is one read;
//   exits_near   `reflect_exits`, but a ray whose box holds none is not marched: its word is 0.
// (Tried: the rays left put in a list and marched 64 a group. The march then takes 0.39 of the steps and not 0.48, but the
// pass that lists them and the second set-up cost more than that on a card.)
// In the words of `sky` that nothing else reads: a word a row, then the table.
// reach words in exits_near: ((width + 1) / 2) * ((height + 1) / 2) * 4
// reach sky in view_rows, rows_table, exits_near, cache_fill_mean: SKY_END
// reach words in cache_fill_mean: (wc_store_bits & WC_READ) != 0 ? WC_HEAD + 272 : 0
// reach lamp_colours in cache_fill_mean: (wc_store_bits & WC_READ) != 0 ? 0x740 : 0
// reach means in cache_fill_mean: probes * 4
static const uint ROWS_AT = 16384;
static const uint ROWS_TABLE_AT = ROWS_AT + 128;

bool outside_px(float d, uint g) { return !(d > 0) || ((g & stencil_bits) == 0 && !figure_of(g)); }
uint2 rows_cell(float2 p, float2 size) { return uint2(clamp(p * 32 / size, 0, 31)); }

groupshared uint row_bits[4];
[numthreads(8, 8, 1)]
void view_rows(uint3 id : SV_DispatchThreadID, uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    if (gi < 4) row_bits[gi] = 0;
    GroupMemoryBarrierWithGroupSync();
    float2 size = render_size();
    // (history_w 0: the view is not kept, only the rows are made.)
    if (all(id.xy == 0) && history_w != 0) {
        float3x3 r = basis();
        sky.Store3(VIEW_AT, asuint(r[0]));
        sky.Store3(VIEW_AT + 12, asuint(r[1]));
        sky.Store3(VIEW_AT + 24, asuint(r[2]));
        sky.Store3(VIEW_AT + 36, asuint((hygiene & HY_EYE) != 0 ? eye() : float3(0, 0, 0)));
        sky.Store2(VIEW_AT + 48, asuint(size));
        sky.Store(VIEW_AT + 56, 1);
    }
    // A group is 16 pixels high: no more than two rows of a picture of 512 or more, four of one of 171.
    uint first = rows_cell(float2(gid.xy) * 16, size).y;
    int2 at = min(int2(id.xy) * 2, int2(size) - 1);
    float d = depth[at];
    if (id.x < history_w && id.y < history_h) history[id.xy] = float4(history[id.xy].rgb, d > 0 ? lin_depth(d) : 0);
    if (all(float2(id.xy) * 2 < size) && outside_px(d, stencil[at].g)) {
        uint2 c = rows_cell(at, size);
        InterlockedOr(row_bits[min(c.y - first, 3)], 1u << c.x);
    }
    GroupMemoryBarrierWithGroupSync();
    uint was;
    if (gi < 4 && row_bits[gi] != 0) sky.InterlockedOr(ROWS_AT + min(first + gi, 31) * 4, row_bits[gi], was);
}

groupshared uint row_of[32];
[numthreads(32, 32, 1)]
void rows_table(uint3 t : SV_GroupThreadID)
{
    if (t.y == 0) row_of[t.x] = sky.Load(ROWS_AT + t.x * 4);
    GroupMemoryBarrierWithGroupSync();
    uint any_of = 0;
    [loop] for (uint k = t.y; k <= t.x; k++) any_of |= row_of[k];
    sky.Store(ROWS_TABLE_AT + (t.y * 32 + t.x) * 4, any_of);
    // The rows are empty for the next frame.
    if (t.y == 0) sky.Store(ROWS_AT + t.x * 4, 0);
}

// Whether the outside shows anywhere in the box between two pixels.
bool outside_between(float2 a, float2 b, float2 size) {
    uint2 lo = rows_cell(min(a, b), size), hi = rows_cell(max(a, b), size);
    uint columns = (0xffffffffu >> (31 - (hi.x - lo.x))) << lo.x;
    return (sky.Load(ROWS_TABLE_AT + (lo.y * 32 + hi.y) * 4) & columns) != 0;
}

[numthreads(8, 8, 1)]
void exits_near(uint3 id : SV_DispatchThreadID)
{
    uint hw = (width + 1) / 2, hh = (height + 1) / 2;
    if (id.x >= hw || id.y >= hh) return;
    float2 size = render_size();
    int2 hi = int2(size) - 1;
    int2 c = clamp(int2((float2(id.xy) + 0.5) / float2(hw, hh) * size), 0, hi);
    uint leaves = 0;
    float d = 0;
    // No outside in the picture at all: nothing more is read.
    [branch] if (sky.Load(ROWS_TABLE_AT + 31 * 4) != 0) {
        if ((stencil[c].g & stencil_bits) != 0) d = depth[c];
    }
    [branch] if (d > 0) {
        float3x3 r = basis();
        float3x3 inv = inverse3(r);
        float z = lin_depth(d);
        float3 p = position(r, c, z, size);
        float3 n = depth_normal(r, c, p, z, size);
        float3 dir = reflect(normalize(p), n);
        // The ray as the eye sees it, a straight line: a step is no more than a multiply and a division.
        float3 v0 = mul(inv, p + n * (0.02 + 0.004 * z)), vd = mul(inv, dir);
        float2 by = float2(0.5, -0.5) * size, add = 0.5 * size - PIXEL_OFF;
        // Its first step and its last, or where it comes to the eye's plane; a pixel more on each side for the rounding.
        float t1 = vd.z < 0 ? min(12.03, (v0.z - 0.05) / -vd.z) : 12.03;
        float3 e0 = v0 + vd * 0.03, e1 = v0 + vd * max(t1, 0.03);
        float2 a = e0.xy / max(e0.z, 0.05) * by + add, b = e1.xy / max(e1.z, 0.05) * by + add;
        [branch] if (outside_between(clamp(min(a, b) - 1, 0, size - 1), clamp(max(a, b) + 1, 0, size - 1), size)) {
            // From here on as in `reflect_exits`.
            float last = 0;
            uint over = 0;
            bool hit = false;
            float4 ahead = 0;
            uint4 ahead_g = 0;
            [loop] for (uint i = 1; i <= 32; i++) {
                float f = float(i) / 32;
                float t = 12 * f * f + 0.03;
                float3 q = v0 + vd * t;
                q.xy = q.xy / q.z * by + add;
                if (q.z <= 0.05 || any(q.xy < 0) || any(q.xy > size - PIXEL_LAST)) break;
                uint lane = (i - 1) & 3;
                [branch] if (lane == 0) {
                    [unroll] for (uint m = 0; m < 4; m++) {
                        float fm = float(i + m) / 32;
                        float3 qm = v0 + vd * (12 * fm * fm + 0.03);
                        int2 at = int2(clamp(qm.xy / qm.z * by + add, 0, size - PIXEL_LAST));
                        ahead[m] = depth[at];
                        ahead_g[m] = stencil[at].g;
                    }
                }
                float ds = ahead[lane];
                uint g = ahead_g[lane];
                bool figure = ds > 0 && figure_of(g);
                float zs = ds > 0 ? lin_depth(ds) : 0;
                if (!figure && (ds <= 0 || (q.z < zs && (g & stencil_bits) == 0))) over |= 1u << (i - 1);
                float thick = max(0.15, (t - last) * 1.5 + 0.02 * zs);
                hit = !figure && ds > 0 && q.z > zs + 0.01 && q.z < zs + thick;
                if (hit) break;
                last = t;
            }
            [loop] while (over != 0 && !hit && leaves == 0) {
                uint nth = firstbithigh(over);
                over &= ~(1u << nth);
                float f = float(nth + 1) / 32;
                float3 q = v0 + vd * (12 * f * f + 0.03);
                int2 at = int2(q.xy / q.z * by + add);
                float frame = frame_depth(at, hi, 6, q.z, depth[at] > 0);
                leaves = frame > 0 && q.z >= 1.1 * frame ? 1 : 0;
            }
        }
    }
    words.Store((id.y * hw + id.x) * 4, leaves);
}

// ---- The light store's fill for the one term that is read of it (LARP_LIGHT_STORE): a slot is 16 bytes (the L00 as three
// halves, then the tag's two words). That term is the probe's mean times a constant, and the mean is there already (u4).
#if defined(WC_SMALL)
[numthreads(64, 1, 1)]
void cache_fill_mean(uint3 id : SV_DispatchThreadID)
{
    uint cell = id.x;
    if ((wc_store_bits & WC_READ) == 0) return;
    uint2 n;
    uint levels = wc_window(n);
    uint per = n.x * n.x * n.y;
    if (cell >= per * levels) return;
    uint level = cell / per, rest = cell % per;
    uint3 c = uint3(rest / (n.y * n.x), (rest / n.y) % n.x, rest % n.y);
    float4 box = asfloat(wc_consts.Load4(0x594 + 16 * level));
    float half_z = asfloat(wc_consts.Load(0x5e4 + 16 * level + 12));
    float3 u = (float3(c) + 0.5) / float3(n.x, n.x, n.y) * 2 - 1;
    float3 centre = box.xyz + float3(box.w * u.x, box.w * u.y, half_z * u.z);
    float size_m = 2 * max(box.w / n.x, half_z / n.y);
    float3 cell_size = float3(2 * box.w / n.x, 2 * box.w / n.x, 2 * half_z / n.y);
    if (!all(cell_size > 0)) return;
    uint slot;
    uint2 tag;
    wc_world(centre, eye(), cell_size, n, level, slot, tag);
    if (slot >= WC_SLOTS) return;
    uint4 s = wc_store.Load4(slot * WC_SLOT);
    bool mine = s.z == tag.x && (s.w & 0x1ffffu) == tag.y;
    bool held = mine && (((value & 0x7fffu) - (s.w >> 17)) & 0x7fffu) <= WC_LIFE;
    if (held && wc_counting != 0) sky.InterlockedAdd(WC_HELD, 1);
    // This cell's light past its lifetime: the tag cleared, so its frame cannot wrap round to look recent again.
    if (mine && !held) wc_store.Store(slot * WC_SLOT + 12, 0);
    float2 size = render_size();
    float3x3 r = basis();
    float3 v = project(inverse3(r), centre, size);
    if (!(v.z > 0.05 && all(v.xy >= 0) && v.x < size.x && v.y < size.y)) return;
    float k = asfloat(k_now.Load(0)), eighth = asfloat(k_now.Load(12));
    float to_cache = k > 0 && k < 1e20 && eighth > 0 && eighth < 1 ? k * eighth : 0;
    if (to_cache == 0) return;
    // The nearest probe, as `cache_fill` looks for it.
    uint near_p = 0xffffffffu, near_at = 0;
    float near_d = 1e30, near_z = 0;
    uint across = (uint(size.x) + probe_tile - 1) / probe_tile;
    int2 tile = int2(uint2(v.xy) / probe_tile);
    int apart = max(1, int(32 / probe_tile));
    [loop] for (uint j = 0; j < 9 * probe_sets; j++) {
        int2 tc = tile + (int2(int(j % 3), int((j / 3) % 3)) - 1) * apart;
        uint t = uint(tc.y) * across + uint(tc.x);
        [branch] if (all(tc >= 0) && tc.x < int(across) && t < tiles) {
            uint q = t + tiles * (j / 9);
            uint2 w = records.Load2(q * 12);
            float zq = asfloat(w.y);
            float3 off = position(r, float2(w.x & 0x1fff, (w.x >> 13) & 0x1fff), zq, size) - centre;
            float d = dot(off, off);
            if (zq >= 0 && d < near_d) {
                near_d = d;
                near_p = q;
                near_z = zq;
                near_at = w.x;
            }
        }
    }
    if (!(near_p != 0xffffffffu && near_d <= 4 * size_m * size_m && v.z <= near_z + size_m)) return;
    int2 px = clamp(int2(near_at & 0x1fff, (near_at >> 13) & 0x1fff), 0, int2(size) - 1);
    if (!(has_stencil != 0 && (stencil[px].g & stencil_bits) != 0)) return;
    // Its 64 texels and the other half of the ways at their mean: 128 times the mean, by Y00 and a texel's solid angle.
    float3 l = wc_safe(un_e5(means.Load(near_p * 4))) * (to_cache * 128 * 0.282095 * (2 * WC_PI / 64));
    if (held) l = lerp(float3(wc_two(s.x), f16tof32(s.y & 0xffffu)), l, eased(WC_BLEND));
    wc_store.Store4(slot * WC_SLOT, uint4(wc_halves(l.r, l.g), f32tof16(clamp(l.b, -65000, 65000)), tag.x, tag.y | ((value & 0x7fffu) << 17)));
    if (wc_counting != 0) {
        sky.InterlockedAdd(WC_FROM_PROBE, 1);
        sky.InterlockedAdd(WC_L0, uint(clamp(dot(l, float3(0.2126, 0.7152, 0.0722)) * 16, 0, 65535)));
    }
}
#endif
