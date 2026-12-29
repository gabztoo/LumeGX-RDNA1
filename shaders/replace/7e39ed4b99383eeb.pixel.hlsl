// 7e39ed4b99383eeb, pixel: TL_PS_NoDir_PBR_MATERIAL_TERRAIN_GLINTS, the clustered deferred lighting of
// terrain with glints with no directional light. The program is tl_pbr_lighting.hlsli with tl_pbr_glint.hlsli.
// It reads what 48e74d16cbfa45e3 reads and what the glints add to it in 60aa3af524b8e3d4, but the sun's fade.

#define TL_GLINT 1
#include "tl_pbr_lighting.hlsli"

PSOut main(float4 pos : SV_Position) { return tl_main(pos); }
