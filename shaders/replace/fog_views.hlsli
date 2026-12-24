// The views of the fog's full-screen program 577248728544d74b: it takes two tables, `ud[1].x` (the frame's) and
// `ud[1].y` (the program's own), and reads them as every translation does (README.md, "Descriptors").
#include "view_heap_layout.hlsli"

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };
ByteAddressBuffer table_lists : register(t252, space1);
ByteAddressBuffer view_shifts : register(t253, space1);

#define FRAME ud[1].x
#define OWN ud[1].y

uint entry(uint at) { return table_lists.Load((at >> 5) << 2); }
uint view(uint at) { return min(entry(at), NULL_SLOT); }

// A constant view, or a raw buffer view: the heap slot of the raw view, and the byte its data begins at.
struct Raw { uint slot; uint base; };
Raw raw_view(uint at, bool shifted)
{
    const uint e = entry(at);
    const bool in_heap = (e >> 31) != 0u;
    Raw r;
    r.slot = min(in_heap ? HEAP_VIEW_SLOT : e, NULL_SLOT);
    r.base = in_heap ? e << 4 : shifted ? view_shifts.Load(min(e, 2097151u) << 2) : 0u;
    return r;
}
ByteAddressBuffer bytes_of(Raw r) { return ResourceDescriptorHeap[r.slot]; }
