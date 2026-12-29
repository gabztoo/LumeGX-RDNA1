// a9a0b814cd938ec0, pixel: the clustered deferred lighting of see-through surfaces with the directional light:
// 1702071f810bed34 with tl_pbr_sun.hlsli.

#define TL_SUN 1
#define TL_TRANS 1
#define TL_BACK 1
#include "tl_pbr_lighting.hlsli"

PSOut main(float4 pos : SV_Position) { return tl_main(pos); }
