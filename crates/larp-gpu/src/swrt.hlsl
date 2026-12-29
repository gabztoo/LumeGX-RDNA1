// Our own rays inside rooms (`LARP_SWRT`, `crate::swrt`), for cards without ray tracing: after the probes' trace and before
// their filter, a ray of a probe inside a room that reached nothing on screen is walked through our own tree of the static
// geometry about the camera. Where it meets a surface it takes that surface's light: what was last seen on it, kept by its
// place (`screenprobes_kept.hlsli`), else a grey surface lit by one of the title's lamps, drawn by its light there and with
// a shadow ray to it, over the light the ray had. Where it meets nothing the ray keeps what it had.
//
// Built by build.rs with dxc (the walk asks what the other lanes of its wave do), over the probes' own text, whose bindings
// it takes: the tree is at u7, `count` holds the title's lamps, `unused3` the tree's bytes.
#define KEPT_LIGHT 1
#include "screenprobes.hlsl"
#include "screenprobes_kept.hlsli"

// How far the programs of all these files go in the buffers they share (`crate::rootbounds`): `words` are the probes' rays for most.
// reach words in swrt_room, swrt_even: probes * 512
// reach words in swrt_view: (width / 4) * (height / 4) * 8
// reach words in swrt_rays: count * 32
// reach sky in swrt_room, swrt_even: SKY_END
// reach sky in swrt_room_pictures, swrt_room_pictures_small, catch_rays_pictures, catch_air_pictures: SKY_END + 384 * 32
RWByteAddressBuffer tree : register(u7); // reach: tree_bytes
// The tree's first bytes (`crate::swrt::tree::Header`): the root's word (0: no tree), triangles, instances, how far about the
// camera nothing is missing in metres, then the camera the tree's places are about, and a ray's reach in metres.
#define tree_bytes (unused3 & ~31u)
// Whether what the rays meet is counted (`LARP_SWRT_VIEW`), in the header's second half, which each new top level clears.
#define counts_on ((unused3 & 1u) != 0)
// `LARP_SWRT_KEEP=day`: a lamp's light on a surface out of view comes on top of all the light the ray had by day.
#define keep_day ((unused3 & 2u) != 0)
// `LARP_SWRT_SKY`: what a room gets from outside is the sky its surfaces see (`cache_sky`), not what the rays had for it.
#define sky_on ((unused3 & 4u) != 0)
// For timing alone (`LARP_SWRT_PARTS`): the rays without lamps, or without the second ray to one.
#define no_lamps ((unused3 & 8u) != 0)
#define no_second ((unused3 & 16u) != 0)
// How the surfaces are filled (`crate::swrt::Fill`; 0: as built).
#define fill g4_unused0
// Nothing is counted for the log in this frame (`crate::swrttitle::counts`): its lines take one frame in some seconds.
#define uncounted ((fill & (1u << 23)) != 0)
#define fill_share ((fill & 63u) != 0 ? 1.0 / (fill & 63u) : CACHE_SHARE)
// `LARP_SWRT_NIGHT`: how much of the light a ray had a surface nobody has seen sends by night, told as hundredths above `GREY`.
#define night_share (GREY + (fill >> 24 & 127u) * 0.01)
bool moves_of(uint g) { return (g & 3) == 1 || (g & 7) == 2 || (g & 0x43) == 0x41; }
// Where in its texel a probe's ray is drawn: `ray_offset` by the turn, not the frame, for what has turns (kept on surfaces). By
// the frame every fourth place of the pattern lies a fiftieth of a texel from the last.
float2 ray_offset_of(uint p, uint3 w) {
    if ((hygiene & HY_JITTER) == 0) return 0.5;
    uint g = stencil[clamp(int2(w.x & 0x1fff, (w.x >> 13) & 0x1fff), 0, int2(render_size()) - 1)].g;
#ifdef STREET_RAYS
    // (That is the rooms' turn. The street's is another, and by the frame its places differ too.)
    float step = float((moves_of(g) || !room_at(int2(w.x & 0x1fff, (w.x >> 13) & 0x1fff)) ? value : value / max(sky.Load(LISTS_AT + 12), 1u)) & 0xfffu);
#else
    float step = float((moves_of(g) ? value : value / max(sky.Load(LISTS_AT + 12), 1u)) & 0xfffu);
#endif
    return frac(ray_offset(p) + (step - float(value & 0xfffu)) * float2(0.7548776662, 0.5698402910));
}
void tally(uint k, bool one) {
    uint n = WaveActiveCountBits(one);
    if (WaveIsFirstLane() && n != 0) tree.InterlockedAdd(32 + k * 4, n);
}

// A word names a node by its place in 16 bytes and, in the low three bits, its kind: 0 to 3 so many triangles and one more,
// 4 two triangles that share an edge (corners a, b, c, d: a b c and d c b), 5 four boxes, 6 an instance. An instance without a structure
// is a thing that is not built yet: the corners of its box, from the tree's camera, stand in its first and second row.
static const uint NODE_PAIR = 4, NODE_BOXES = 5, NODE_INSTANCE = 6, NODE_NONE = 7;
// The stack's places a lane. (Group memory bounds how many waves the card has at once: 48 took 30 % longer, 16 lost surfaces.)
static const uint DEEP = 24;
// Rounds of a walk at most: no tree of ours takes a tenth of that, and what is no tree must not hold the card.
static const uint ROUNDS = 1024;
groupshared uint walk_stack[64 * DEEP];

// A root view has no end: nothing past the tree is read, whatever a word says.
uint tree_at(uint word) { return min((word >> 3) << 4, tree_bytes - 256); }

void tree_box(uint child, float3 a, float3 b, float most, out uint key, out uint found) {
    float enter = max(max(max(a.x, a.y), a.z), 0), leave = min(min(b.x, b.y), b.z);
    bool met = child != 0 && leave >= enter && enter <= most;
    key = met ? asuint(enter) : ~0u;
    found = met ? child : 0;
}
// One over the way: along an axis it does not go at all it goes a hair, so that no sum of the boxes' is without a value.
float3 tree_inverse(float3 way) { return 1 / (abs(way) < 1e-12 ? 1e-12 : way); }
void tree_order(inout uint ka, inout uint kb, inout uint fa, inout uint fb) {
    bool s = kb < ka;
    uint k = ka, f = fa;
    ka = s ? kb : ka; kb = s ? k : kb;
    fa = s ? fb : fa; fb = s ? f : fb;
}
// The children the ray meets, the nearest first (0: none), for a walk for any surface too: it ends sooner.
uint4 tree_boxes(uint at, float3 o, float3 inv, float most) {
    // (`tree::node_of`: 64 bytes, the four words, the low corner of all, the steps' exponents, and each box's sides in steps, a byte each.)
    uint4 child = tree.Load4(at), all = tree.Load4(at + 16), q0 = tree.Load4(at + 32);
    uint2 q1 = tree.Load2(at + 48);
    float3 step_of = asfloat((uint3(all.w, all.w >> 8, all.w >> 16) & 255) << 23) * inv, first = (asfloat(all.xyz) - o) * inv;
    bool3 back = inv < 0;
    uint3 low = q0.xyz, high = uint3(q0.w, q1), near = back ? high : low, last = back ? low : high;
    uint4 k, f;
    tree_box(child.x, first + float3(near & 255) * step_of, first + float3(last & 255) * step_of, most, k.x, f.x);
    tree_box(child.y, first + float3(near >> 8 & 255) * step_of, first + float3(last >> 8 & 255) * step_of, most, k.y, f.y);
    tree_box(child.z, first + float3(near >> 16 & 255) * step_of, first + float3(last >> 16 & 255) * step_of, most, k.z, f.z);
    tree_box(child.w, first + float3(near >> 24) * step_of, first + float3(last >> 24) * step_of, most, k.w, f.w);
    tree_order(k.x, k.z, f.x, f.z); tree_order(k.y, k.w, f.y, f.w); tree_order(k.x, k.y, f.x, f.y);
    tree_order(k.z, k.w, f.z, f.w); tree_order(k.y, k.z, f.y, f.z);
    return f;
}
float tree_pick(float3 v, bool x, bool y, uint s) {
    return s == 0 ? (x ? v.x : y ? v.y : v.z) : s == 1 ? (x ? v.y : y ? v.z : v.x) : (x ? v.z : y ? v.x : v.y);
}
// Whether the ray starts on a person or beside one: then the standing shape that is about its start is not there for it (bit 31 of an
// instance's number, `tree::PERSON`), or people would stand in their own shade.
static bool tree_of_person = false;
// Whether the ray meets the triangle whose corners lie `step` bytes apart from `at` on nearer than `most`, which is then its
// distance. `whose`: the instance's place and one, 4 for none.
bool tree_triangle(uint at, int step, float3 o, float3 d, uint whose, inout float most) {
    float3 p0 = asfloat(tree.Load3(at)) - o, p1 = asfloat(tree.Load3(at + step)) - o, p2 = asfloat(tree.Load3(at + 2 * step)) - o;
    float3 w = abs(d);
    bool kx = w.x >= w.y && w.x >= w.z, ky = !kx && w.y >= w.z;
    float dz = tree_pick(d, kx, ky, 0), dx = tree_pick(d, kx, ky, 1), dy = tree_pick(d, kx, ky, 2);
    float3 fz = float3(tree_pick(p0, kx, ky, 0), tree_pick(p1, kx, ky, 0), tree_pick(p2, kx, ky, 0));
    float3 fx = float3(tree_pick(p0, kx, ky, 1), tree_pick(p1, kx, ky, 1), tree_pick(p2, kx, ky, 1));
    float3 fy = float3(tree_pick(p0, kx, ky, 2), tree_pick(p1, kx, ky, 2), tree_pick(p2, kx, ky, 2));
    float3 x = fx * dz - dx * fz, y = fy * dz - dy * fz;
    float3 e = x.zxy * y.yzx - y.zxy * x.yzx;
    float det = (e.x + e.y + e.z) * dz;
    if (det == 0 || (any(e < 0) && any(e > 0))) return false;
    float t = dot(e, fz) / det;
    if (!(t >= 0 && t < most)) return false;
    // (A vehicle's shape is drawn together, `tree::CAR`: a ray off its paint may start just inside of it. That back is let go here, before it
    // hides what lies behind it. Its roof from below is farther off, and its front stops a ray at any distance.)
    [branch] if (t < 0.15 && tree_of_person && whose > 4) {
        if ((tree.Load(whose - 1 + 52) >> 30 & 1) != 0 && dot(cross(p1 - p0, p2 - p0), d) > 0) return false;
    }
    most = t;
    return true;
}

// The instance the lane's last walk met, as its matrix's place in the tree.
static uint tree_own = 0;
// The triangle it met there: the place of its leaf's word of geometry numbers, a byte each, and in the low two bits which byte.
static uint tree_part = 0;
// Whether it met that from behind: the title's triangles face where `cross(p1 - p0, p2 - p0)` points.
static bool tree_back = false;
// The last walk has no answer: the ray meets the box of a thing that is not built yet before any surface, or starts in one and meets nothing,
// or the walk ran out of places. It then says that nothing was met, and `most` is how far the way is known.
static bool tree_unknown = false;
// The walk passes by vehicles and people (`tree::CAR`, `tree::PERSON`), and by their boxes where they are not built: for what is kept by its
// place, where they would stay in the light long after they are gone. It sees what is behind them.
static bool tree_still = false;
// Which instances the walk meets: those whose mask (eight bits of their number, `tree::MASK_AT`) has one of these. The title's screen probes
// ask with DA, its world probes and the rays of its cache with 58.
static const uint RAYS_SCREEN = 0xda, RAYS_WORLD = 0x58;
static uint tree_mask = RAYS_SCREEN;
// The nearest surface the ray meets within `most` (any one with `any_one`): its distance in `most` and its unit normal
// towards the ray's start. `on`: whether the lane has a ray. The lanes go on through boxes together until more than a
// quarter of them wait at something else.
// What a lane of the walk carries is little, for that is what it costs: a box that is not built yet ends the reach as a surface does, and what
// was met is a word (its leaf, which triangle of it, and whether the ray starts within such a box) that is looked up at the end.
static const uint MET_NONE = 0, MET_GAP = 2;    // (else an instance's place and one, or 4)
static const uint LEAF_WITHIN = 1u << 29, LEAF_NODE = LEAF_WITHIN - 1;
bool tree_walk(uint lane, bool on, uint root, float3 from, float3 way, bool any_one, inout float most, out float3 normal) {
    float3 o = from, d = way, inv = tree_inverse(way);
    uint node = on ? root : NODE_NONE, sp = 0, below = ~0u, own = 4, into = MET_NONE, leaf = 0, rounds = 0;
#define TREE_POP { if (sp == 0) node = NODE_NONE; else { if (sp == below) { o = from; d = way; inv = tree_inverse(way); below = ~0u; } sp--; node = walk_stack[lane * DEEP + sp]; } }
    [loop] while ((node & 7) != NODE_NONE && rounds < ROUNDS) {
        uint alive = WaveActiveCountBits(true);
        [loop] while ((node & 7) == NODE_BOXES && rounds < ROUNDS) {
            rounds++;
            uint4 f = tree_boxes(tree_at(node), o, inv, most);
            // (As many places as there are others: at the end of the stack two may be enough.)
            [branch] if (sp + 3 <= DEEP || sp + (f.y != 0 ? 1 : 0) + (f.z != 0 ? 1 : 0) + (f.w != 0 ? 1 : 0) <= DEEP) {
                if (f.w != 0) { walk_stack[lane * DEEP + sp] = f.w; sp++; }
                if (f.z != 0) { walk_stack[lane * DEEP + sp] = f.z; sp++; }
                if (f.y != 0) { walk_stack[lane * DEEP + sp] = f.y; sp++; }
            } else rounds = 2 * ROUNDS;
            if (f.x != 0) node = f.x; else TREE_POP
            if (WaveActiveCountBits((node & 7) == NODE_BOXES) * 4 < alive * 3) break;
        }
        rounds++;
        uint kind = node & 7;
        if (kind <= NODE_PAIR) {
            uint at = tree_at(node), last = kind == NODE_PAIR ? 1 : kind;
            bool hit = false;
            [loop] for (uint i = 0; i <= last && !(hit && any_one); i++) if (tree_triangle(at + 36 * i, kind == NODE_PAIR && i == 1 ? -12 : 12, o, d, own, most)) { hit = true; leaf = leaf & LEAF_WITHIN | node | i << 30; }
            if (hit) into = own;
            if (hit && any_one) node = NODE_NONE;
            else TREE_POP
        } else if (kind == NODE_INSTANCE) {
            uint at = tree_at(node);
            float4 m0 = asfloat(tree.Load4(at)), m1 = asfloat(tree.Load4(at + 16)), m2 = asfloat(tree.Load4(at + 32));
            own = at + 1;
            below = sp;
            uint2 what = tree.Load2(at + 48);
            bool passed = (tree_still && what.y >> 30 != 0) || (what.y >> 22 & tree_mask) == 0;
            node = passed ? 0 : what.x;
            [branch] if (node == 0 && !passed) {
                float3 a = (m0.xyz - from) * inv, b = (m1.xyz - from) * inv;
                float enter = max(max(min(a.x, b.x), min(a.y, b.y)), min(a.z, b.z)), leave = min(min(max(a.x, b.x), max(a.y, b.y)), max(a.z, b.z));
                // (Any surface shuts a way for `any_one`, also one behind a gap: the reach stays as it was.)
                if (leave >= max(enter, 0) && enter < most) {
                    if (enter <= 0) leaf |= LEAF_WITHIN;
                    else if (!any_one) {
                        // (A surface where the box begins is met, whichever of them comes first: a hair for rounding, only for who is nearer.)
                        bool nearer = enter * 1.00001 < most;
                        if (nearer) most = enter * 1.00001;
                        if (nearer || into < 4) into = MET_GAP;
                    }
                    else if (into == MET_NONE) into = MET_GAP;
                }
            }
            o = float3(dot(m0, float4(from, 1)), dot(m1, float4(from, 1)), dot(m2, float4(from, 1)));
            d = float3(dot(m0.xyz, way), dot(m1.xyz, way), dot(m2.xyz, way));
            inv = tree_inverse(d);
            if (node == 0 || (tree_of_person && what.y >> 31 != 0 && dot(o.xy, o.xy) < 0.8 * 0.8 && abs(o.z) < 1.4)) TREE_POP
        } else if (kind != NODE_BOXES) node = NODE_NONE;
    }
#undef TREE_POP
    // (Where places or rounds ran out what was met need not be the nearest.)
    bool short_of = (node & 7) != NODE_NONE || rounds >= 2 * ROUNDS, met = into >= 4 && !(short_of && !any_one);
    bool within = (leaf & LEAF_WITHIN) != 0;
    tree_unknown = !met && (short_of || within || into != MET_NONE);
    if (tree_unknown && (short_of || within)) most = 0;
    normal = 0;
    [branch] if (met) {
        uint first = tree_at(leaf & LEAF_NODE), kind = leaf & 7, nth = leaf >> 30;
        tree_part = first + (kind == NODE_PAIR ? 48 : 36 * (kind + 1)) + nth;
        first += 36 * nth;
        int step = kind == NODE_PAIR && nth == 1 ? -12 : 12;
        float3 p0 = asfloat(tree.Load3(first)), n = cross(asfloat(tree.Load3(first + step)) - p0, asfloat(tree.Load3(first + 2 * step)) - p0);
        if (into == 4) return true;
        // A normal goes to the world by the transpose of the way in.
        uint at = into - 1;
        tree_own = at;
        float3 m0 = asfloat(tree.Load3(at)), m1 = asfloat(tree.Load3(at + 16)), m2 = asfloat(tree.Load3(at + 32));
        normal = m0 * n.x + m1 * n.y + m2 * n.z;
        normal *= rsqrt(max(dot(normal, normal), 1e-30));
        tree_back = dot(normal, way) > 0;
        if (tree_back) normal = -normal;
    }
    return met;
}

// From this frame's camera to the one the tree is about.
float3 tree_shift() { return eye() - asfloat(tree.Load3(16)); }
// How far a ray goes: the reach, or to where it leaves the ball about the tree's camera in which nothing is missing, which is no larger
// than the reach either: farther off nothing is in the tree. 0 for one that starts outside.
float tree_open(float3 from, float3 way) {
    float most = asfloat(tree.Load(28)), whole = min(asfloat(tree.Load(12)), most);
    float b = dot(from, way), inside = whole * whole - dot(from, from);
    return inside > 0 ? min(sqrt(b * b + inside) - b, most) : 0;
}
// After a walk to `most` (`tree_open`): the ray left what the tree knows, and nothing is missing up to there. What it meets farther off is
// not known here: another's answer, no sky by itself.
bool tree_left(bool met, float most) { return !met && !tree_unknown && most > 0 && asfloat(tree.Load(12)) >= asfloat(tree.Load(28)); }

// What stands still farther off, coarse (`swrt/ring.rs`): its header, as the tree's own.
static const uint RING_AT = 655296;
// Behind a walk to `most`: a ray that left what the tree knows goes on among what stands farther off, to the ring's end. `from`: from the
// tree's camera; `shift`: from this frame's camera to that one, by the frame's constants as each pass has them bound; `most` is then
// how far the way is known, `t` and `face` as of the walk, if it meets anything there; `met`: what the walk
// said. All else that a walk leaves behind (`tree_own`, `tree_unknown`) is of the surface met, whichever it is.
bool tree_beyond(uint lane, bool met, float3 from, float3 shift, float3 way, inout float most, inout float t, inout float3 face) {
    uint root = tree.Load(RING_AT);
    float3 o = from + asfloat(tree.Load3(16)) - asfloat(tree.Load3(RING_AT + 16));
    // (From a little before the tree's end: what is coarse may stand nearer than it does.)
    float start = max(most - 0.5, 0), reach = asfloat(tree.Load(RING_AT + 28)), ball = asfloat(tree.Load(RING_AT + 12));
    // The whole scene's (`swrt/whole.rs`): the title's far array, from where the ray leaves a ball about this frame's camera, as its programs go on.
    if (ball < reach) {
        float3 seen = from - shift;
        float along = dot(seen, way), within = ball * ball - dot(seen, seen);
        start = within > 0 ? sqrt(along * along + within) - along : 0;
    }
    o += way * start;
    float b = dot(o, way), inside = reach * reach - dot(o, o), far = inside > 0 ? sqrt(b * b + inside) - b : 0;
    bool goes = tree_left(met, most) && root != 0 && far > 0.5;
    [branch] if (WaveActiveAnyTrue(goes)) {
        uint own = tree_own, part = tree_part;
        bool back = tree_back, unknown = tree_unknown;
        float to = far;
        float3 its;
        bool there = tree_walk(lane, goes, root, o, way, false, to, its);
        if (goes) {
            met = there;
            most = start + to;
            t = most;
            face = its;
        } else {
            tree_own = own;
            tree_part = part;
            tree_back = back;
            tree_unknown = unknown;
        }
    }
    return met;
}

// The probe's lamps: each lane keeps one of its own by chance, by the light it can give near the probe, with the sum of what
// its lamps can give; then the sums up to each lane's.
groupshared float2 room_lamps[64];
groupshared float room_lamps_to[64];
static const uint LAMP_DRAWS = 4;
static const float GREY = 0.3;

float room_random(inout uint s) {
    s = s * 747796405u + 2891336453u;
    uint w = ((s >> ((s >> 28) + 4)) ^ s) * 277803737u;
    return (((w >> 22) ^ w) >> 8) * (1.0 / 16777216);
}
// What lamp `i` can give two metres and more from it, about `p`.
float lamp_reach(uint i, float3 p, float most) {
    uint at = i * 512, bits = lamps.Load(at + 24);
    if (((bits >> 17) & 1) != 0 || ((bits >> 21) & 1) != 0) return 0;
    float4 col = asfloat(lamp_colours.Load4(min(lamps.Load(at + 16) & 0x1ff, 383u) * 16));
    float3 v = asfloat(lamps.Load3(at)) - p;
    float d2 = dot(v, v), r = lamp_half(at, 0x2c);
    if (d2 > (most + 20) * (most + 20)) return 0;
    float l = dot(max(col.rgb, 0), LUMA) * col.w * asfloat(lamps.Load(at + 0x58)) * r * r / max(d2, 4);
    return l > 0 && l < 1e20 ? l : 0;
}

// One lamp of a few drawn from the group's (`room_lamps`, made about `x`) by the light each gives at `at` on a surface that faces
// `face`: its light there for all of them, the way to it, and how far it is short of its own size.
float3 lamp_drawn(bool ask, float3 x, float3 at, float3 face, float reach_most, inout uint seed, out float3 to, out float far) {
    float3 lamp = 0;
    to = 0;
    far = 0;
    float all_lamps = room_lamps_to[63];
    [branch] if (ask && all_lamps > 0) {
        float sum = 0, own = 0;
        [loop] for (uint k = 0; k < LAMP_DRAWS; k++) {
            float u = room_random(seed) * all_lamps;
            uint j = 0;
            [unroll] for (uint half_of = 32; half_of > 0; half_of >>= 1) if (room_lamps_to[j + half_of - 1] <= u) j += half_of;
            uint i = uint(room_lamps[j].y);
            float reach_of = lamp_reach(i, x, reach_most);
            if (!(reach_of > 0)) continue;
            float3 e = lamp_light(i, at, face, true);
            // (A lamp's chance: its lane's share, then its own among the lane's.)
            float weight = dot(e, LUMA) * all_lamps / reach_of;
            sum += weight;
            if (weight > 0 && room_random(seed) * sum < weight) {
                own = dot(e, LUMA);
                lamp = e;
                to = asfloat(lamps.Load3(i * 512)) - at;
                far = length(to) - max(lamp_half(i * 512, 0x2c), 0.35);
            }
        }
        lamp *= own > 0 ? sum / (LAMP_DRAWS * own) : 0;
    }
    return lamp;
}
// A way off a surface that faces `n`, by the cosine.
float3 way_off(float3 n, inout uint seed) {
    float z = 1 - 2 * room_random(seed), turn = 6.2831853 * room_random(seed);
    float3 d = n + float3(sqrt(max(1 - z * z, 0)) * float2(cos(turn), sin(turn)), z);
    return d * rsqrt(max(dot(d, d), 1e-8));
}
// The light the title's sky and ground send into a room along `d` (the scene's units), as a ray that leaves one takes it.
float3 outside_light(float3 d) { return beyond_opening(d, asfloat(sky.Load3(KEPT_CUBE)) * k_street(), asfloat(sky.Load(KEPT_CUBE + 12))); }
// Whether something the camera has seen stands in a way the tree leaves open: a blind, a curtain (the occupancy grid's cells).
bool curtained(float3 from, float3 d) {
    int3 origin = occ_origin();
    [loop] for (uint i = 2; i < 32; i++) {
        int cell = occ_at(int3(floor((from + d * (occ_cell * i)) / occ_cell)), origin);
        if (cell < 0) return false;
        if (occ.Load(cell) == OCC_SOLID) return true;
    }
    return false;
}
#include "swrt_cache.hlsli"
#include "swrt_figure.hlsli"
#include "swrt_title.hlsli"
#include "swrt_every.hlsli"
#include "swrt_fill.hlsli"
#include "swrt_world.hlsli"
#include "swrt_sun.hlsli"
#include "swrt_cloth.hlsli"

[WaveSize(32)]
[numthreads(64, 1, 1)]
void swrt_room(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    // No return before the group's barriers. (More probes than the trace's lists hold: none.)
    uint nth = probe_of(gid);
    bool listed = probes <= LISTED && nth < sky.Load(LISTS_AT + KIND_ROOM * 4);
    uint p = listed ? min(sky.Load(LIST_AT + nth * 4), probes - 1) : 0;
    uint3 w = records.Load3(p * 12);
    float z = asfloat(w.y), inv_k = asfloat(k_now.Load(4));
    uint4 head = tree.Load4(0);
    float reach_most = asfloat(tree.Load(28));
    bool active = listed && z >= 0 && head.x != 0 && inv_k > 0 && inv_k < 1e20;
    float3 n = unpack_normal(w.z);
    float3 x = position(basis(), int2(w.x & 0x1fff, (w.x >> 13) & 0x1fff), z, render_size());
    uint seed = (p * 64 + gi) * 1973u + value * 9277u + 26699u;
    float2 mine = 0;
    uint lamp_count = active && !no_lamps ? min(count, 384u) : 0;
    for (uint i = gi; i < lamp_count; i += 64) {
        float l = lamp_reach(i, x, reach_most);
        mine.x += l;
        if (l > 0 && room_random(seed) * mine.x < l) mine.y = i;
    }
    room_lamps[gi] = mine;
    GroupMemoryBarrierWithGroupSync();
    if (gi == 0) {
        float sum = 0;
        for (uint j = 0; j < 64; j++) { sum += room_lamps[j].x; room_lamps_to[j] = sum; }
    }
    GroupMemoryBarrierWithGroupSync();
    if (!active) return;
    // The ray as the trace drew it (its place within the texel too).
    bool still = active && cache_kind(w) == 2;
    uint slot = (p * 64 + gi) * 8;
    uint2 had = words.Load2(slot);
    // (With the sky's own rays those too that left through an opening on screen, or had their light from one.
    // What moves has no piece to give it the sky, so it keeps what they gave it.
    bool sky_here = sky_on && still;
    bool lost = sky_here ? had.y >= asuint(FAR_T) : had.y == asuint(FAR_T);
    float3 dir = texel_direction_at(float2(gi & 7, gi >> 3) + ray_offset_of(p, w), n);
    float3 shift = tree_shift();
    float t = tree_open(x + n * (0.02 + 0.004 * z) + shift, dir);
    float3 face;
    bool met = tree_walk(gi, lost, head.x, x + n * (0.02 + 0.004 * z) + shift, dir, false, t, face);
    // What was last seen on the surface there.
    float3 at = x + n * (0.02 + 0.004 * z) + dir * t, light = 0;
    bool known = false;
    float day = asfloat(sky.Load(KEPT_CUBE + 16));
    [branch] if (met && (hygiene & HY_KEPT) != 0 && (g4_flags & G4_OCC) != 0) {
        float3 a = abs(face);
        uint axis = a.z >= max(a.x, a.y) ? 2 : a.x >= a.y ? 0 : 1;
        uint side = axis * 2 + (face[axis] < 0 ? 1 : 0);
        int3 origin = occ_origin();
        uint2 clock = kept_clock();
        [loop] for (uint k = 0; k < 2 && !known; k++) {
            int3 c = int3(floor((eye() + at - face * (0.15 * k)) / occ_cell));
            int cell = occ_at(c, origin);
            uint age;
            if (cell >= 0) known = kept_read(uint(cell / 4) * 6 + side, c, clock, light, age);
        }
        light *= inv_k;
    }
    // Not seen: one lamp of a few drawn, by the light each gives there, and a shadow ray to it.
    float3 to = 0;
    float far = 0;
    bool ask = met && !known && room_lamps_to[63] > 0;
    float3 lamp = lamp_drawn(ask, x, at, face, reach_most, seed, to, far);
    bool shade = ask && dot(lamp, LUMA) > 0 && far > 0.05 && !no_second;
    float3 unused_face;
    float3 start = at + face * (0.01 + 0.002 * t);
    bool hidden = tree_walk(gi, shade, head.x, start + shift, to * rsqrt(max(dot(to, to), 1e-12)), true, far, unused_face);
    // With the sky's own rays such a surface has the sky it sees, one way of its, and the light its room has.
    float3 around = 0;
    [branch] if (sky_here) {
        bool look = met && !known;
        float3 off = way_off(face, seed);
        float reach_sky = reach_most;
        bool closed = tree_walk(gi, look, head.x, start + shift, off, true, reach_sky, unused_face);
        if (look && !closed && !curtained(eye() + start, off)) around = outside_light(off);
        uint s = look ? cache_find(cache_key(cache_cell(cache_place(w, n)), cache_side(n))) : CACHE_NONE;
        if (s != CACHE_NONE && cache_lit(tree.Load(cache_slot(s) + 28), kept_clock()))
            [unroll] for (uint f = 0; f < 6; f++) around += un_e5(tree.Load(cache_slot(s) + f * 4)) / 6;
        around *= inv_k;
    }
    [branch] if (counts_on) {
        tally(0, true);
        tally(1, lost);
        tally(2, met);
        tally(3, known);
        tally(4, ask);
        tally(5, shade);
        tally(6, shade && !hidden);
        tally(7, gi == 0 && nth == 0);
    }
    if (!met) return;
    if (!known && sky_here) light = GREY * ((hidden ? 0 : lamp) * inv_k + around);
    else if (!known) {
        // By day the light the windows give surfaces out of view is not known: they keep the light the ray had. That is all
        // such a surface sends, its lamps' light too, so the lamp does not come on top: the brighter of the two.
        float3 before = un_e5(had.x), lit = GREY * (hidden ? 0 : lamp) * inv_k;
        float3 found = lit + GREY * before, stands = lerp(night_share, 1, saturate(day)) * before;
        light = keep_day ? lit + stands : dot(found, LUMA) >= dot(stands, LUMA) ? found : stands;
    }
    light = scrubbed(light);
    // (Looked at, the distance's last two bits say what the light is: 1 seen before, 2 a lamp that reaches it, 3 neither.)
    uint far_word = asuint(max(t, 0.03));
    if (counts_on) far_word = (far_word & ~3u) | (known ? 1 : shade && !hidden ? 2 : 3);
    words.Store2(slot, uint2(e5(light), far_word));
}

// How even the light is (`LARP_SWRT_VIEW` with a folder): 64 bytes for each probe in a room at the tree's end, over the same
// list, before our rays (`count` 0) and after them (1): the probe and the frame, its pixel, depth and normal, its place in the
// world, the exposure's inverse, then sums of luminance over its rays: those that met something on screen or left, the others
// before and after our rays, of these the lamps' and the ones seen before; the brightest ray after; and the counts.
static const uint EVEN_PROBES = 4096;
groupshared float4 even_sum[64];
groupshared float4 even_more[64];
[numthreads(64, 1, 1)]
void swrt_even(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    uint nth = probe_of(gid);
    bool on = probes <= LISTED && nth < min(sky.Load(LISTS_AT + KIND_ROOM * 4), EVEN_PROBES);
    uint p = on ? min(sky.Load(LIST_AT + nth * 4), probes - 1) : 0;
    uint at = tree_bytes - (EVEN_PROBES - min(nth, EVEN_PROBES - 1)) * 64;
    uint2 had = on ? words.Load2((p * 64 + gi) * 8) : 0;
    float l = dot(un_e5(had.x), LUMA);
    uint was = on && count != 0 ? tree.Load(at + 56 + (gi / 32) * 4) : 0;
    // (Which rays had met nothing is kept from the first time, a bit each.)
    bool lost = count == 0 ? had.y == asuint(FAR_T) : ((was >> (gi % 32)) & 1) != 0;
    uint kind = lost && had.y != asuint(FAR_T) ? had.y & 3 : 0;
    even_sum[gi] = float4(lost ? 0 : l, lost ? l : 0, kind == 2 ? l : 0, kind == 1 ? l : 0);
    even_more[gi] = float4(l, lost ? 1 : 0, kind == 2 ? 1 : 0, kind == 1 ? 1 : 0);
    GroupMemoryBarrierWithGroupSync();
    if (gi != 0 || !on) return;
    float4 sum = 0, more = 0;
    uint2 bits = 0;
    for (uint i = 0; i < 64; i++) {
        sum += even_sum[i];
        more = float4(max(more.x, even_more[i].x), more.yzw + even_more[i].yzw);
        if (even_more[i].y > 0) bits[i / 32] |= 1u << (i % 32);
    }
    if (count == 0) {
        uint3 w = records.Load3(p * 12);
        float3 x = position(basis(), int2(w.x & 0x1fff, (w.x >> 13) & 0x1fff), asfloat(w.y), render_size());
        tree.Store4(at, uint4(p | value << 16, w));
        tree.Store4(at + 16, asuint(float4(eye() + x, asfloat(k_now.Load(4)))));
        tree.Store2(at + 32, asuint(sum.xy));
        tree.Store2(at + 56, bits);
    } else {
        tree.Store3(at + 40, asuint(float3(sum.yzw)));
        tree.Store(at + 52, asuint(more.x));
        tree.Store2(at + 56, uint2(uint(more.y) | uint(more.z) << 8 | uint(more.w) << 16, 0));
    }
}

// The tree against the picture (`LARP_SWRT_VIEW`): camera rays, one in 4 x 4 pixels. Eight bytes each into `words`: the
// distance along the view the tree has there and the depth's, as halves, then the normal and whether the tree was met.
[WaveSize(32)]
[numthreads(8, 8, 1)]
void swrt_view(uint3 id : SV_DispatchThreadID, uint gi : SV_GroupIndex)
{
    float2 size = render_size();
    uint2 cells = uint2(size) / 4;
    if (any(id.xy >= cells)) return;
    int2 pixel = int2(id.xy) * 4 + 2;
    float3x3 r = basis();
    float3 way = position(r, pixel, 1, size);
    float scale = length(way), d = depth[pixel], t = 200;
    float3 face;
    uint root = tree.Load(0);
    bool met = tree_walk(gi, root != 0, root, tree_shift(), way / scale, false, t, face);
    uint3 c = uint3(saturate(face * 0.5 + 0.5) * 255);
    uint g = has_stencil != 0 ? stencil[pixel].g & 0xff : 0;
    words.Store2((id.y * cells.x + id.x) * 8, uint2(f32tof16(met ? t / scale : 0) | f32tof16(d > 0 ? min(lin_depth(d), 60000) : 0) << 16, c.x | c.y << 8 | c.z << 16 | g << 24));
}

// For the tests: `count` rays in `words`, 32 bytes each (start, reach, way, 1: any surface will do, 2: it starts on something that moves, 4: it ends where the
// tree does, 8: vehicles and people are passed by, 16: it goes on in what stands farther off; bits 8 to 15: its mask, 0 for the screen's), answered in place
// with the distance (how far the way is known in the last word; -1: nothing met; -2: not known, `tree_unknown`; -3: it left the tree) and the normal.
[WaveSize(32)]
[numthreads(64, 1, 1)]
void swrt_rays(uint3 id : SV_DispatchThreadID, uint gi : SV_GroupIndex)
{
    bool on = id.x < count;
    uint own_at = (on ? id.x : 0) * 32;
    float4 a = asfloat(words.Load4(own_at));
    uint4 b = words.Load4(own_at + 16);
    a = on ? a : 0;
    b = on ? b : asuint(float4(0, 0, 1, 0));
    float t = a.w;
    float3 face;
    tree_of_person = (b.w & 2) != 0;
    tree_still = (b.w & 8) != 0;
    if ((b.w & 4) != 0) t = min(t, tree_open(a.xyz, asfloat(b.xyz)));
    float most = t;
    if ((b.w >> 8 & 255) != 0) tree_mask = b.w >> 8 & 255;
    bool met = tree_walk(gi, on && t > 0, tree.Load(0), a.xyz, asfloat(b.xyz), (b.w & 1) != 0, t, face);
    if ((b.w & 16) != 0) met = tree_beyond(gi, met, a.xyz, tree_shift(), asfloat(b.xyz), most, t, face);
    if (on) words.Store4(id.x * 32, asuint(float4(met ? t : tree_unknown || most <= 0 ? -2 : (b.w & 4) != 0 && tree_left(met, most) ? -3 : -1, face)));
    if (on) words.Store(id.x * 32 + 28, asuint(t));
}
#include "swrt_catch.hlsli"
