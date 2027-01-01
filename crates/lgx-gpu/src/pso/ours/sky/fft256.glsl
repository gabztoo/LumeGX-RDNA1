// The sum over n of x[n] e^(2 pi i n k / 256) for all k, FFTS of them at once: 8 x 8 x 4 points in a group of 32 threads,
// which is one wave, with two exchanges through shared memory.
layout(local_size_x = 32) in;

shared vec2 kept[FFTS][256];

const float TAU = 6.283185307179586;

vec2 times(vec2 a, vec2 b) { return vec2(fma(a.x, b.x, -(a.y * b.y)), fma(a.x, b.y, a.y * b.x)); }
vec2 turned(vec2 a) { return vec2(-a.y, a.x); }

// Four points in place, in order.
#define FOUR(a, b, c, d) { \
    const vec2 s0 = a + c, s1 = a - c, s2 = b + d, s3 = turned(b - d); \
    a = s0 + s2; b = s1 + s3; c = s0 - s2; d = s1 - s3; }

// Eight points in place, in order.
void eight(inout vec2 v[8])
{
    vec2 a0 = v[0], a1 = v[2], a2 = v[4], a3 = v[6];
    vec2 b0 = v[1], b1 = v[3], b2 = v[5], b3 = v[7];
    FOUR(a0, a1, a2, a3)
    FOUR(b0, b1, b2, b3)
    const vec2 half_root = vec2(0.70710678118654752);
    const vec2 t1 = vec2(b1.x - b1.y, b1.y + b1.x);
    const vec2 t3 = vec2(b3.x + b3.y, b3.y - b3.x);
    v[0] = a0 + b0;
    v[4] = a0 - b0;
    v[1] = fma(half_root, t1, a1);
    v[5] = fma(-half_root, t1, a1);
    v[2] = a2 + turned(b2);
    v[6] = a2 - turned(b2);
    v[3] = fma(-half_root, t3, a3);
    v[7] = fma(half_root, t3, a3);
}

// v[k] times e^(i turn k).
void turns(inout vec2 v[8], vec2 w[8])
{
    [[unroll]] for (uint k = 1; k < 8; ++k)
        v[k] = times(v[k], w[k]);
}
void powers(float turn, out vec2 w[8])
{
    w[0] = vec2(1.0, 0.0);
    w[1] = vec2(cos(turn), sin(turn));
    w[2] = times(w[1], w[1]);
    w[3] = times(w[2], w[1]);
    w[4] = times(w[2], w[2]);
    w[5] = times(w[3], w[2]);
    w[6] = times(w[3], w[3]);
    w[7] = times(w[4], w[3]);
}

// In: v[f][j] = x[32 j + t]. Out: v[f][j] = the sum k = place(t, j).
uint place(uint t, uint j) { return t + 32u * j; }
void fft256(uint t, inout vec2 v[FFTS][8])
{
    vec2 w[8];
    powers(TAU / 256.0 * float(t), w);
    [[unroll]] for (uint f = 0; f < FFTS; ++f) {
        eight(v[f]);
        turns(v[f], w);
        [[unroll]] for (uint k = 0; k < 8; ++k)
            kept[f][t + 32 * k] = v[f][k];
    }
    barrier();
    const uint low = t & 7u, high = t >> 3;
    const uint from = low * 32u + high;
    powers(TAU / 32.0 * float(high), w);
    [[unroll]] for (uint f = 0; f < FFTS; ++f) {
        [[unroll]] for (uint k = 0; k < 8; ++k)
            v[f][k] = kept[f][from + 4 * k];
        eight(v[f]);
        turns(v[f], w);
    }
    barrier();
    [[unroll]] for (uint f = 0; f < FFTS; ++f)
        [[unroll]] for (uint k = 0; k < 8; ++k)
            kept[f][t + 32 * k] = v[f][k];
    barrier();
    // Element low + 8 part + 32 k holds part `part` of four of the sums low + 8 k + 64 (0..3). Here k = high + 4 h.
    const uint next = low + 32u * high;
    [[unroll]] for (uint f = 0; f < FFTS; ++f)
        [[unroll]] for (uint h = 0; h < 2; ++h) {
            vec2 a = kept[f][next + 128 * h], b = kept[f][next + 128 * h + 8], c = kept[f][next + 128 * h + 16],
                 d = kept[f][next + 128 * h + 24];
            FOUR(a, b, c, d)
            v[f][h] = a;
            v[f][h + 2] = b;
            v[f][h + 4] = c;
            v[f][h + 6] = d;
        }
}
