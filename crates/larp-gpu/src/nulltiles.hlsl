// Reads of a reserved buffer's tiles that have no memory, one form a dispatch (`crate::nulltiles`).
cbuffer Ask : register(b0) {
    uint past;    // the byte asked for
    uint form;
    uint raw_t, raw_u, cbv;    // slots: views of the whole buffer (constants: of 64 KiB from `past`)
    uint zero;    // 0: what keeps an offset from being known when the program is compiled
};
ByteAddressBuffer root_view : register(t0);
RWByteAddressBuffer result : register(u0);
struct Rows { uint4 row[4096]; };

[RootSignature("RootFlags(CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED), RootConstants(num32BitConstants=6, b0), SRV(t0), UAV(u0)")]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint own = past + zero * id.x;                      // the same for all, not known to be
    uint4 a = 0xffffffff;
#if FORM == 0
    ByteAddressBuffer raw = ResourceDescriptorHeap[raw_t];
    a = raw.Load4(own);                                 // a lane's address: a vector load
#elif FORM == 1
    RWByteAddressBuffer raw = ResourceDescriptorHeap[raw_u];
    a = raw.Load4(own);
#elif FORM == 2
    ByteAddressBuffer raw = ResourceDescriptorHeap[raw_t];
    a = raw.Load4(past);                                // one address for the wave: a scalar load on AMD
#elif FORM == 3
    a = root_view.Load4(past);
#else
    ConstantBuffer<Rows> rows = ResourceDescriptorHeap[cbv];
    a = rows.row[zero + 1];
#endif
    if (id.x == 0) result.Store4(0, a);
}
