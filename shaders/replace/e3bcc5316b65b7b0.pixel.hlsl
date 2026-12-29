// e3bcc5316b65b7b0, pixel: the clustered deferred lighting of skin with no directional light. The program is
// tl_pbr_lighting.hlsli with two highlights, a second normal and light from behind (TL_SKIN).

#define TL_SKIN 1
#define TL_BACK 1
#include "tl_pbr_lighting.hlsli"

PSOut main(float4 pos : SV_Position) { return tl_main(pos); }
