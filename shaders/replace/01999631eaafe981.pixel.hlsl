// 01999631eaafe981, pixel: the clustered deferred lighting of skin with the directional light:
// e3bcc5316b65b7b0 with tl_pbr_sun.hlsli.

#define TL_SUN 1
#define TL_SKIN 1
#define TL_BACK 1
#include "tl_pbr_lighting.hlsli"

PSOut main(float4 pos : SV_Position) { return tl_main(pos); }
