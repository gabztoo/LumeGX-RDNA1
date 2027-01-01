#version 460
// One plane of a depth texture from another texture, or (ROWS) from rows of texels in title memory; STENCIL: the stencil
// plane. After a change: depth_draw.rs says how to compile it.
#ifdef STENCIL
#extension GL_ARB_shader_stencil_export : require
#endif
layout(push_constant) uniform Push {
    // The texel of the source that goes to the target's first one.
    ivec2 from;
    // Rows: the address of their first texel, the bytes from one to the next, and log2 of a texel's.
    uvec2 address;
    uint pitch;
    uint log;
} p;

#ifdef ROWS
#extension GL_EXT_buffer_reference : require
#extension GL_EXT_buffer_reference_uvec2 : require
layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer Words { uint word[]; };

uint texel() {
    ivec2 at = ivec2(gl_FragCoord.xy) + p.from;
    uint byte = uint(at.y) * p.pitch + (uint(at.x) << p.log);
    return Words(p.address).word[byte >> 2] >> ((byte & 3u) * 8u);
}
#else
#extension GL_EXT_samplerless_texture_functions : require
#ifdef STENCIL
layout(set = 0, binding = 0) uniform utexture2D source;
#else
layout(set = 0, binding = 0) uniform texture2D source;
#endif
#endif

void main() {
#if defined(ROWS) && defined(STENCIL)
    gl_FragStencilRefARB = int(texel() & 0xffu);
#elif defined(ROWS)
    gl_FragDepth = p.log == 2u ? uintBitsToFloat(texel()) : float(texel() & 0xffffu) / 65535.0;
#elif defined(STENCIL)
    gl_FragStencilRefARB = int(texelFetch(source, ivec2(gl_FragCoord.xy) + p.from, 0).r);
#else
    gl_FragDepth = texelFetch(source, ivec2(gl_FragCoord.xy) + p.from, 0).r;
#endif
}
