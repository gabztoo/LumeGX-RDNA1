// a944b2f732760372, pixel: the clustered deferred lighting of hair with no directional light. The program is
// tl_pbr_lighting.hlsli with the lobes of a strand from the title's tables (TL_HAIR).

#define TL_HAIR 1
#include "tl_pbr_lighting.hlsli"

PSOut main(float4 pos : SV_Position) { return tl_main(pos); }
