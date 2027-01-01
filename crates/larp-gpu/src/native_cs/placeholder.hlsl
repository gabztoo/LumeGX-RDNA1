// The placeholder whose compiled code (placeholder.dxil, of this file) is overwritten with the console's before it first
// runs (`crate::native_cs`): never run as it stands, so its buffer is reached by nothing. Not rebuilt by the build: the
// three register instructions searched for are those of this code.
#define RS "RootConstants(num32BitConstants=3, b0), UAV(u0)"
cbuffer C : register(b0) { uint tableA, tableB, hi; };
RWByteAddressBuffer u : register(u0); // reach: 0
groupshared uint g[128];
[RootSignature(RS)]
[WaveSize(32)]
[numthreads(8, 8, 1)]
void main(uint3 gid : SV_GroupID, uint3 tid : SV_GroupThreadID) {
    u.Store(0, 0x5EED7A11);
    uint v[64];
    uint base = tableA ^ tableB * 3 ^ hi * 5 ^ gid.x * 19 ^ gid.y * 23;
    [unroll] for (uint i = 0; i < 64; i++) v[i] = u.Load(4 * (base + tid.x + i * 37 + tid.y * 8));
    g[(tid.x + gid.x) & 127] = v[0];
    GroupMemoryBarrierWithGroupSync();
    uint sum = g[(tid.y * 8 + tid.x) & 127];
    [unroll] for (uint j = 0; j < 64; j++) {
        uint x = v[63 - j] * v[j] + sum;
        [unroll] for (uint k = 1; k < 12; k++) x = x * v[(j + k) & 63] + (x >> (k + 3));
        u.Store(4 * (base + j * 64 + tid.x), x);
    }
}
