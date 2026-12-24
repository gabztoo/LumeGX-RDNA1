// Reads past the end of a small view that has a known pattern behind it, in each form a program of ours can
// have them (`crate::bounds`). Each read's answer goes to four words of `result`.
cbuffer Ask : register(b0) {
    uint past;    // the byte asked for, from the view's start
    uint raw_t, typed_t, struct_t, wide_t;   // slots: views of the same bytes for reading
    uint raw_u, typed_u, struct_u;           // and for writing
    uint cbv;
    uint zero;    // 0: what keeps an offset from being known when the program is compiled
};
ByteAddressBuffer root_view : register(t0);
RWByteAddressBuffer result : register(u0);

struct Wide { uint4 head; uint4 rows[2]; };
struct Rows { uint4 row[256]; };

void say(uint at, uint4 words) { result.Store4(at * 16, words); }

[RootSignature("RootFlags(CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED), RootConstants(num32BitConstants=10, b0), SRV(t0), UAV(u0)")]
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    // The first half of the forms with an address the whole wave has, the second with a lane's own.
    uint lane = id.x & 3;
    uint own = past + zero * id.x;                      // the same for all, not known to be
    ByteAddressBuffer raw = ResourceDescriptorHeap[raw_t];
    Buffer<uint> typed = ResourceDescriptorHeap[typed_t];
    StructuredBuffer<uint4> rows = ResourceDescriptorHeap[struct_t];
    StructuredBuffer<Wide> wide = ResourceDescriptorHeap[wide_t];
    RWByteAddressBuffer raw_w = ResourceDescriptorHeap[raw_u];
    RWBuffer<uint> typed_w = ResourceDescriptorHeap[typed_u];
    RWStructuredBuffer<uint4> rows_w = ResourceDescriptorHeap[struct_u];
    ConstantBuffer<Rows> constants = ResourceDescriptorHeap[cbv];

    // An address before the view's start (from 2 GiB on) is an index before its first element as well.
    bool before = past >> 31;
    uint i4 = before ? past : past / 4, i16 = before ? past : past / 16, i48 = before ? past : past / 48;
    uint o4 = before ? own : own / 4, o16 = before ? own : own / 16, o48 = before ? own : own / 48;
    uint4 a[24];
    a[0] = raw.Load(past);                              // one word, uniform
    a[1] = raw.Load4(past);                             // four, uniform
    a[2] = raw.Load(own);                               // one, a lane's
    a[3] = raw.Load4(own);
    a[4] = raw.Load4(past - 2048 + 2048 * (zero + 1));  // a constant part and one known when it runs
    a[5] = raw.Load(own - 64 + zero + 64);
    a[6] = uint4(raw.Load(own), raw.Load(own + 4), raw.Load(own + 8), raw.Load(own + 12)); // may be joined
    a[7] = typed[i4];
    a[8] = typed[o4];
    a[9] = rows[i16];
    a[10] = rows[o16];
    a[11] = uint4(rows[o16].x, rows[o16 + 1].y, rows[o16 + 2].z, rows[o16 + 3].w);
    a[12] = wide[i48].rows[1];
    a[13] = wide[o48].rows[(past >> 4) & 1];
    a[14] = wide[zero].rows[(own / 16) & 0xffff];                  // the row past the element's end, not the element
    a[15] = raw_w.Load4(past);
    a[16] = raw_w.Load(own);
    a[17] = typed_w[i4];
    a[18] = typed_w[o4];
    a[19] = rows_w[i16];
    a[20] = rows_w[o16];
    a[21] = constants.row[(past / 16) & 1023];
    a[22] = root_view.Load4(own & 0xffff0);             // no limit at all: kept in the buffer
    a[23] = raw.Load4(own - 8);                         // over the end
    if (id.x == 0) {
        [unroll] for (uint k = 0; k < 24; ++k) say(k, a[k]);
    }
}
