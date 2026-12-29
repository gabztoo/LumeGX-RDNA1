// At most so many of a probe's rays (`LARP_PROBE_RAYS`, `screenprobes/raycap.rs`): the last ones are marked as the title marks a ray that a
// probe has not. Always the last, without a gap: the title's filter counts the rays and then reads that many from the first.
cbuffer Told : register(b0)
{
    uint count;     // probes
    uint most;      // rays one keeps
};
// How far each goes in a buffer (`crate::rootbounds`):
// reach probes: count * 12
// reach rays: count * 512
ByteAddressBuffer probes : register(t0);    // three words each: place in the picture and marks, depth (below 0: none), normal; reach: count * 12
RWByteAddressBuffer rays : register(u0);    // 128 words a probe; reach: count * 512

// The first 32 are every probe's: 96 that may go. A group a probe.
[numthreads(32, 3, 1)]
void cap(uint3 at : SV_GroupID, uint lane : SV_GroupIndex)
{
    uint ray = 32 + lane;
    if (at.x >= count || ray < most) return;
    uint2 probe = probes.Load2(at.x * 12);
    // (Of a surface with two sides the last eight are the back's, wherever the front's end: such a probe keeps all it has.)
    if (asfloat(probe.y) < 0 || (probe.x >> 26 & 1) != 0) return;
    uint word = (at.x * 128 + ray) * 4;
    uint has = rays.Load(word);
    if (has >> 31 == 0) rays.Store(word, has | 0x80000000u);
}
