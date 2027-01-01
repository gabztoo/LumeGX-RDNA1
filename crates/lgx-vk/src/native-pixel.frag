#version 460
// The pixel stage of native.rs's graphics pipelines, for what the driver makes of the stages before it: read by an index,
// the inputs keep their locations; the discard keeps them read where no colour is written. The first discard keeps the
// address of the constants where the driver finds nothing to do for the inputs. The array's length is set per pipeline.
// glslc native-pixel.frag -o native-pixel.spv
layout(location = 0) in vec4 a[31];
layout(location = 0) out vec4 o;
layout(push_constant) uniform P { uint w[64]; };
void main() {
    if (w[62] == 12345u) discard;
    vec4 v = a[w[63]];
    if (v.x + v.y * 3.0 + v.z * 5.0 + v.w * 7.0 == 12345.0) discard;
    o = v;
}
