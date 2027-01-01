// The lens' share of the picture: a factor by the row times one by the column. `b` is a buffer with the numbers from row
// `first` on, `key` the texel (2, 0) for rows and (3, 0) for columns of the picture of keys.

// Three anchors, at 0, the middle and 1, by the title's weights, as one weight for each.
vec3 anchors(vec3 a, vec3 b, vec3 c, float middle, float in_, float out_, float at) {
    float wa = (1.0 - in_) * (1.0 - at), wb = out_ * at, wc = 1.0 - wa - wb, half_ = 0.5 * middle * wc;
    return a * (wa + half_) + b * (wb + half_) + c * (wc - middle * wc);
}

#define C(i) uintBitsToFloat(constants[b].v[first + (i)])
vec3 grade_row(uint b, uint first, vec3 key, float y) {
    float least = C(9).x;
    return anchors(max(C(3).z * key.x + C(0).xyz, least), max(C(4).x * key.z + C(2).xyz, least), max(C(3).w * key.y + C(1).xyz, least),
        C(8).z, saturate(C(0).w + saturate(C(3).y * y)), saturate(saturate(C(3).x * saturate(y - C(1).w)) - C(2).w), y);
}

vec3 grade_column(uint b, uint first, vec3 key, float x) {
    float least = C(9).x;
    return anchors(max(C(7).w * key.x + C(4).yzw, least), max(C(8).y * key.z + C(6).yzw, least), max(C(8).x * key.y + C(5).yzw, least),
        C(8).w, saturate(C(5).x + saturate(C(7).z * x)), saturate(saturate(C(7).y * saturate(x - C(6).x)) - C(7).x), x);
}
#undef C
