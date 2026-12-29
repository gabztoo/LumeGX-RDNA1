// e5a6ec7657990b89, pixel: the clustered deferred lighting of hair with the directional light:
// a944b2f732760372 with tl_pbr_sun.hlsli.

#define TL_SUN 1
#define TL_HAIR 1
#include "tl_pbr_lighting.hlsli"

PSOut main(float4 pos : SV_Position) { return tl_main(pos); }
