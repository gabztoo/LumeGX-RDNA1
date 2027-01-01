// What programs of ours share: how they reach the title's data on the descriptor buffer route (RX 5000).
// Words 0..31 of the push data are the title's user words. A table is a 32-bit address in one of them; a table's slot is
// 32 bytes, a sampler's 16.
#extension GL_EXT_buffer_reference : require
#extension GL_EXT_buffer_reference_uvec2 : require
#extension GL_EXT_nonuniform_qualifier : require
#extension GL_EXT_samplerless_texture_functions : require
#extension GL_EXT_control_flow_attributes : require

layout(push_constant) uniform Push { uint user[64]; } push;

const uint HEAPS = 0x80000000u;

// Set 0: the slots of the title's heaps as images and texel buffers. Declare what is needed over the same binding:
//   layout(set = 0, binding = 0) uniform texture2D images[];
//   layout(set = 0, binding = 0, r11f_g11f_b10f) uniform writeonly image2D stores[];
// and index with slot(). Set 1: each slot's second half, a buffer counted in bytes. Set 2: samplers, index sampler_slot().
uint slot(uint word, uint n) { return (push.user[word] - HEAPS) / 32 + n; }
uint sampler_slot(uint word, uint n) { return (push.user[word] - HEAPS) / 16 + n; }
// Sampler k of the program itself: a line "// sampler: w0 w1 w2 w3" for each, in order, in the source.
#define OWN_SAMPLER(k) (0x5EED0000u + (k))

layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer Words { uint w[]; };
layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer Floats { float f[]; };
layout(buffer_reference, std430, buffer_reference_align = 16) readonly buffer Rows { vec4 v[]; };

// Buffers by their descriptors: the card bounds every access (reads past the end give 0, writes go nowhere) and nothing is
// read by hand first. Prefer these to view(). `constants` for all that is alike in a wave and lies in the first 64 KB, also
// in the title's structured buffers: always a scalar load. Index both with slot(), and the words from the buffer's start.
// Not for what the title reads or writes by a typed view (its code has buffer_load_format or buffer_store_format there): only the
// view tells how large an element is, often 16 bits. Those are texel buffers of set 0.
layout(set = 1, binding = 0) uniform Constants { uvec4 v[4096]; } constants[];
layout(set = 1, binding = 0, std430) readonly buffer Reads { uint w[]; } reads[];
uint constant(uint slot, uint word) { return constants[slot].v[word >> 2][word & 3]; }
float constantf(uint slot, uint word) { return uintBitsToFloat(constant(slot, word)); }

// The buffer descriptor in slot n of the table in a user word: address, stride and count of elements. For what the
// buffers above cannot do (64-bit addresses kept in buffers, a count or stride that is needed itself).
struct View { uvec2 at; uint stride; uint count; };
View view(uint word, uint n) {
    uvec4 d = uvec4(0);
    Words w = Words(uvec2(push.user[word] + n * 32, 0));
    d = uvec4(w.w[0], w.w[1], w.w[2], w.w[3]);
    return View(uvec2(d.x, d.y & 0xFFFF), d.y >> 16 & 0x3FFF, d.z);
}
