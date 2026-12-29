// 1702071f810bed34, pixel: the clustered deferred lighting of see-through surfaces (leaves, curtains, lamp
// shades) with no directional light. The program is tl_pbr_lighting.hlsli with light from behind (TL_TRANS).
// It reads what 48e74d16cbfa45e3 reads, and the .w of 0xbc0 and the .y of 0xfa0.

#define TL_TRANS 1
#define TL_BACK 1
#include "tl_pbr_lighting.hlsli"

PSOut main(float4 pos : SV_Position) { return tl_main(pos); }
