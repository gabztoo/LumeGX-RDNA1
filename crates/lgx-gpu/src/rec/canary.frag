#version 460
// After a change: canary.rs says how to compile it.
layout(location = 0) in vec2 uv;
layout(location = 0) out vec4 colour;
void main() { colour = vec4(uv, 0.5, 1.0); }
