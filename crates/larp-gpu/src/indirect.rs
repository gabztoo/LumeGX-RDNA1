//! Indirect execution's arguments, bounded before the GPU reads them. The
//! title's own compute passes write most of them; a pass we drop or
//! translate wrongly leaves whatever the memory held, and a draw of four
//! billion vertices or a dispatch past the host's limits runs until the
//! host resets the display driver. So active records are copied and clamped
//! on the GPU into a device-local scratch buffer, just before execution, by a
//! compute shader of ours (HLSL compiled by the system's compiler; a 5.1
//! shader with its root signature inside), leaving the title's argument and
//! count buffers untouched.
//!
//! Each clamp of a recording writes a place of the list's scratch buffer
//! of its own (`HostList::indirect_slot`), which stays in the common state
//! as the host copies do: what orders the record's write before the
//! clamp's read is the title's barrier to execute-indirect, widened to the
//! clamp's compute read (`crate::barriers` `Read::widen`), and the clamp's
//! write before the fetch one global barrier after it
//! (`crate::barriers::Wait::ClampAfter`). The budget's words are touched
//! by atomics only (in the source below), between clamps unordered. The
//! executions that read the scratch record no barrier of their own.
//!
//! When a count buffer is given, threads at or past `min(max, count)` return
//! immediately without charging the list's budget or reading uninitialized
//! tail slots. Each list has a budget (2^27 vertex instances or threads,
//! groups counted as 64 threads, mesh groups as 128): active records past it
//! run empty, saturating without 32-bit wraparound so a list of thousands of
//! garbage records cannot run for seconds either.
//!
//! A draw record of 2^23 or more vertices or indices an instance, and a
//! mesh record over 65,535 groups, is a slot the title has not filled (it
//! leaves all ones there): such a record runs empty and charges nothing.
//!
//! shortcut: the bounds (below 2^23 vertices an instance, 2^26 vertex
//! instances, 65,535 groups per dimension and 2^20 per dispatch,
//! one-dimensional mesh dispatches, the budget) cut legitimate work beyond them; raise them if
//! the title needs more.

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::{Interface, s};

use crate::host::{HostList, host};

// Written for both compilers `D3DCompile` may be: Microsoft's and, under
// Wine, vkd3d-shader's, which lacks `ByteAddressBuffer`/`RWByteAddressBuffer`
// methods, `[allow_uav_condition]`, and embedded `[RootSignature(...)]`.
// Root SRVs/UAVs take structured word buffers identically.
const SOURCE: &str = r#"
cbuffer Record : register(b0) {
    uint kind;
    uint stride;
    uint records;
    uint args_offset;
    // Bit 0: a count buffer bounds the records. Bit 2: one dispatch,
    // written as `parts` records of at most 65,535 groups in x each. Bit 3:
    // the check below. Bit 12: draws bounded alone (`bound_alone`).
    uint has_count;
    // (In the check: the program's tag.)
    uint count_offset;
    // Bit 4 of has_count: mesh dispatches of a pipeline run as records
    // (`crate::meshrecords`): each record's groups in parts of at most
    // per_part, each part written as a dispatch (its groups) and a draw
    // (corners vertices, its groups as instances), RECORD_WORDS words a part;
    // parts of them a record (`record_parts`). Of a split dispatch: its parts.
    uint per_part;
    uint corners;
    uint parts;
    // Bit 6 of has_count, with bit 4: the records batched (`crate::draw`
    // `State::flush_mesh`): one part a record, its records' place taken
    // from the counter of `pair` (rb bytes a group, from ring_lo/ring_hi on,
    // at most ring_bytes), its address written before the dispatch's and
    // the draw's words, BATCH_WORDS words a record. Bit 10,
    // in a batched record: a second set of arguments follows those of all
    // the records, with the groups of a record the ring had no room for, at
    // the ring's start (empty for the others): it runs after the batch,
    // alone in the ring. In a
    // batched record `spare` is its index k; its place is also written to
    // alloc[PLACES + k] for the place view.
    uint rb;
    uint ring_lo;
    uint ring_hi;
    uint ring_bytes;
    uint spare;
    // A pair of batches: the first one's records start at the ring's start,
    // the second takes what the first left (bit 11 of has_count). Bits 0 to
    // 15: its counter, bits 24 to 31: a tag, 1 to 255, which the pair that
    // had the counter before it did not have.
    uint pair;
};
StructuredBuffer<uint> src_args : register(t0); // reach: by its records
StructuredBuffer<uint> count_buf : register(t1); // reach: (has_count & 1) != 0 ? count_offset + 4 : 0
RWStructuredBuffer<uint> dst_args : register(u0); // reach: by its records
// The list's work so far (vertex instances, threads): past the budget,
// records run empty.
RWStructuredBuffer<uint> budget : register(u1); // reach: 88
static const uint BUDGET = 1u << 27;
// The vertices or indices an instance from which a draw record runs empty.
static const uint MOST_DRAW = 1u << 23;
// Groups of one dispatch; more run empty.
static const uint GROUPS = 1u << 20;
static const uint RECORD_WORDS = 8;
static const uint BATCH_WORDS = 12;
// From PLACES on: each record's place in bytes (word PLACES - 1 stays 0).
// From COUNTERS on, five words a counter: what of the ring a pair has taken,
// then what its first and its second batch asked for, in ROOM bytes, then
// what each asked for without its records of more than LARGE groups. The
// high byte of each is the tag of the pair that wrote it; with another
// pair's the word counts as 0, so that nothing has to set it back.
RWStructuredBuffer<uint> alloc : register(u2); // reach: by its records
static const uint PLACES = 16;
static const uint COUNTERS = 2064;
static const uint TAG = 0xff000000u;
// Bit 9 of has_count: a whole batch in one dispatch, one record a thread.
// Per record: args offset, count offset, has count, place index, groups a
// part, corners, bytes a group, corners in full.
StructuredBuffer<uint> fold : register(t2); // reach: (has_count & 512) != 0 ? records * FOLD_WORDS * 4 : 0
static const uint FOLD_WORDS = 8;
// Each group charges the budget once: the costs of its records go here,
// one thread charges their sum, saturating as each record would in lane
// order, and every thread then reads whether its own record fitted. A
// compare and swap per record, 64 threads racing for one word, cost a
// round for each record, and in memory the CPU maps (where the
// budget was) every atomic crosses the bus on a card of its own.
#ifdef FAST_FOLDED
groupshared uint partials[8];
groupshared uint need_fits;
#endif
groupshared uint costs[64];
groupshared uint fits[64];
groupshared uint largest_asked;
groupshared uint all_asked;
// Batched records: what each asks of the ring, in ROOM bytes; the group's
// place and whether all of it fitted; else each record's own place.
static const uint ROOM = 256u;
static const uint LARGE = 4096u;
static const uint NO_ROOM = 0xffffffffu;
groupshared uint rooms[64];
groupshared uint room_sums[8];
groupshared uint large_rooms;
groupshared uint room_at;
groupshared uint room_whole;
groupshared uint spots[64];
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID, uint gi : SV_GroupIndex) {
    uint eff_count = records;
    // Bit 3: the check of one dispatch record executed as made (one group,
    // diagnostics): budget word 7 counts a record that asks more than
    // 65,535 groups in a dimension, word 8 takes the largest x, word 9 the
    // tag of a program whose record did. No record is active then: nothing
    // else is charged or written.
    if ((has_count & 8u) != 0) {
        if (id.x == 0) {
            uint at = args_offset / 4u;
            uint3 given = uint3(src_args[at], src_args[at + 1u], src_args[at + 2u]);
            uint was;
            if (max(given.x, max(given.y, given.z)) > 65535u) {
                InterlockedAdd(budget[7], 1u, was);
                InterlockedMax(budget[9], count_offset, was);
            }
            InterlockedMax(budget[8], given.x, was);
        }
        eff_count = 0;
    }
    bool split = (has_count & 4u) != 0;
    bool alone = (has_count & 4096u) != 0;
    if ((has_count & 1u) != 0) {
        eff_count = min(eff_count, count_buf[count_offset / 4u]);
    }
    bool folded = (has_count & 512u) != 0;
    uint my_args = args_offset;
    uint sp = spare;
    uint pp = per_part;
    uint cn = corners;
    uint rbb = rb;
    bool fold_live = true;
    if (folded && id.x < records) {
        uint t = id.x * FOLD_WORDS;
        my_args = fold[t];
        sp = fold[t + 3u];
        pp = fold[t + 4u];
        cn = fold[t + 5u];
        rbb = fold[t + 6u];
        if ((fold[t + 2u] & 1u) != 0) {
            fold_live = count_buf[fold[t + 1u] / 4u] > 0u;
        }
    }
    // Threads past the records take part in the group's charge (cost 0)
    // and store nothing.
    bool active = id.x < eff_count && fold_live;
    uint stride_words = stride / 4u;
    uint src_at = folded ? my_args / 4u : (args_offset / 4u) + id.x * stride_words;
    uint dst_at = id.x * stride_words;
    uint rkind = kind;
    uint cost = 0;
    uint asked = 0;
    uint2 draw_counts = uint2(0, 0);
    uint3 groups = uint3(0, 0, 0);
    if (gi == 0) {
#ifdef FAST_FOLDED
        need_fits = 1u;
#endif
        largest_asked = 0;
        all_asked = 0;
        large_rooms = 0;
    }
    if (active && rkind <= 1) {
        // Draws: vertex or index count, then instances.
        uint2 want = uint2(src_args[src_at], src_args[src_at + 1u]);
        // A record of MOST_DRAW vertices or indices an instance, or more, is
        // no draw of the title's (a slot it has not filled): it runs empty
        // and charges nothing (a window checker found 90 records of 2^24
        // vertices in one list).
        if (want.x >= MOST_DRAW) {
            want = uint2(0, 0);
        }
        uint count = want.x;
        uint instances = min(want.y, (1u << 26) / max(count, 1u));
        cost = count * instances;
        draw_counts = uint2(count, instances);
        if (alone) {
            // Whole or not at all, by itself alone: nothing of the list's
            // budget. Budget word 12 counts those left out, the ones after
            // hold the first one's words (`left_out`).
            uint2 given = uint2(src_args[src_at], src_args[src_at + 1u]);
            draw_counts = given;
            cost = 0u;
            if (given.y > MOST_DRAW / max(given.x, 1u)) {
                draw_counts = uint2(0, 0);
                uint before;
                InterlockedAdd(budget[12], 1u, before);
                if (before == 0u) {
                    for (uint w = 0; w < 4u; w++) budget[13u + w] = src_args[src_at + w];
                    budget[17] = per_part; // whose draw it is
                }
            }
        }
    } else if (active && rkind == 2) {
        uint3 given = uint3(src_args[src_at], src_args[src_at + 1u], src_args[src_at + 2u]);
        uint3 g = min(given, uint3(65535u, 65535u, 65535u));
        // In parts: one dimension. What the parts do not hold is left out, and
        // told in budget word 4 (`past_the_parts`). An argument nothing wrote
        // keeps its garbage up to here and runs empty below.
        if (split && g.y == 1u && g.z == 1u) {
            g.x = given.x > GROUPS ? given.x : min(given.x, parts * 65535u);
            if (given.x > g.x) {
                uint told;
                InterlockedMax(budget[4], given.x, told);
            }
        }
        // x * y fits 32 bits; the whole count may not.
        if (g.z != 0 && g.x * g.y > GROUPS / g.z) {
            g = uint3(0, 0, 0);
        }
        // (a split one is bounded by its parts, and one that fills the screen
        // takes an eighth of the budget: not charged, or those after it in
        // the list would run empty)
        cost = split ? 0u : g.x * g.y * g.z * 64u;
        groups = g;
        if (alone) {
            // Whole or not at all, as the draws bounded alone above: more than a dispatch may have
            // in one dimension, or in all, is no count of the title's.
            groups = given;
            cost = 0u;
            if (max(given.x, max(given.y, given.z)) > 65535u || (given.z != 0u && given.x * given.y > GROUPS / given.z)) {
                groups = uint3(0u, 0u, 0u);
                uint earlier;
                InterlockedAdd(budget[12], 1u, earlier);
                if (earlier == 0u) {
                    budget[13] = given.x; budget[14] = given.y; budget[15] = given.z; budget[16] = 0u;
                    budget[17] = per_part;
                }
            }
        }
    } else if (active) {
        // Mesh dispatches: the console's are one-dimensional.
        uint3 g = uint3(src_args[src_at], src_args[src_at + 1u], src_args[src_at + 2u]);
        // A record over the most a dispatch runs is a slot the title has
        // not filled (all ones): empty, and not counted as asked either.
        // As 65,535 groups, its meshlets would read through the garbage
        // beside it, past every buffer.
        if (g.x > 65535u) {
            g = uint3(0, 0, 0);
        }
        asked = g.x;
        g = uint3(g.x, min(g.y, 1u), min(g.z, 1u));
        cost = g.x * g.y * g.z * 128u;
        groups = g;
    }
    costs[gi] = cost;
    GroupMemoryBarrierWithGroupSync();
#ifdef COUNT_CORNERS
    // Budget words 5 and 6 (`LARP_MESH_FULLEST=check`): triangles launched, and those left out.
    if (active && folded) {
        uint full = fold[id.x * FOLD_WORDS + 7u];
        uint groups_drawn = min(groups.x, pp) * groups.y * groups.z;
        uint counted;
        InterlockedAdd(budget[5], groups_drawn * (cn / 3u), counted);
        InterlockedAdd(budget[6], groups_drawn * ((full - cn) / 3u), counted);
    }
#endif
    if (active && rkind > 2) {
        // Diagnostics, in the budget buffer's next words (below): the
        // largest group count a mesh record asked for, and the groups
        // asked in all.
        uint was;
        InterlockedMax(largest_asked, asked, was);
        InterlockedAdd(all_asked, min(asked, 1u << 24), was);
    }
    // The group's own records: none for a group past a count buffer's
    // count (an execution may ask for thousands and count a few), which
    // touches the budget not at all, as its threads did not before.
    uint first = id.x - gi;
    uint n = eff_count > first ? min(64u, eff_count - first) : 0u;
#ifdef FAST_FOLDED
    // Eight independent partial sums. Inactive lanes wrote zero to costs.
    // 64 * 65535 * 128 < 2^29. Only folded mesh records meet this bound.
    if (folded && rkind == 10u) {
        if (gi < 8u) {
            uint subtotal = 0;
            [unroll] for (uint j = 0; j < 8; ++j) subtotal += costs[gi + 8u*j];
            partials[gi] = subtotal;
        }
        GroupMemoryBarrierWithGroupSync();
        if (gi == 0) {
            uint total = 0;
            [unroll] for (uint j = 0; j < 8; ++j) total += partials[j];
            uint base = 0;
            if (total != 0) {
                InterlockedOr(budget[0], 0, base);
                while (base < BUDGET) {
                    uint old;
                    InterlockedCompareExchange(budget[0], base, min(base + total, BUDGET), old);
                    if (old == base) break;
                    base = old;
                }
            }
            need_fits = (total > BUDGET - min(base, BUDGET)) ? 1u : 0u;
            if (need_fits != 0) {
                for (uint k = 0; k < n; ++k) {
                    uint charge = costs[k];
                    fits[k] = (charge == 0u || base + charge <= BUDGET) ? 1u : 0u;
                    base = min(BUDGET, base + charge);
                }
            }
        }
    } else
#endif
    if (gi == 0 && n > 0) {
        // What the records charge, from `before` on, in lane order: a
        // record that does not fit whole runs empty and takes the rest.
        // Only the group's own records are walked.
        uint before;
        InterlockedOr(budget[0], 0, before);
        while (before < BUDGET) {
            uint next = before;
            for (uint j = 0; j < n; j++) {
                uint c = costs[j];
                if (c > 0 && next < BUDGET) {
                    next = (BUDGET - next <= c) ? BUDGET : (next + c);
                }
            }
            if (next == before) break;
            uint prev;
            InterlockedCompareExchange(budget[0], before, next, prev);
            if (prev == before) break;
            before = prev;
        }
        uint at = before;
        for (uint k = 0; k < n; k++) {
            uint c = costs[k];
            uint fit = 1;
            if (c > 0) {
                fit = (at < BUDGET && BUDGET - at >= c) ? 1u : 0u;
                at = (at >= BUDGET || BUDGET - at <= c) ? BUDGET : (at + c);
            }
            fits[k] = fit;
        }
    }
    GroupMemoryBarrierWithGroupSync();
    if (gi == 0 && n > 0) {
        uint was;
        InterlockedMax(budget[1], largest_asked, was);
        InterlockedAdd(budget[2], all_asked, was);
    }
    bool records_mode = (has_count & 16u) != 0;
    bool batched = records_mode && (has_count & 64u) != 0;
    // Bit 5: the records are drawn indexed, one instance of `corners` indices a group.
    bool indexed = (has_count & 32u) != 0;
    uint record_parts = records_mode ? parts : 0u;
    // A batched record's groups that run, and its place in the ring. The
    // group takes room for all its records at once; where that does not fit,
    // one thread gives it out in lane order, and only what does not fit runs
    // empty (budget word 10; word 3 if it runs after the batch): room is
    // never taken for a record that is left out, and the same records are
    // left out each time. Budget word 11: the most a batch asked for, fitted
    // or not (`crate::meshrecords::asked`).
    bool again = batched && (has_count & 1024u) != 0;
    uint again_n = 0u;
    uint room_n = 0u;
    uint room_spot = 0u;
    if (batched) {
        bool fitted = fits[gi] != 0;
#ifdef FAST_FOLDED
        if (folded && rkind == 10u && need_fits == 0u) fitted = true;
#endif
        if (active && fitted && groups.y * groups.z != 0u) {
            room_n = min(groups.x, pp);
        }
        rooms[gi] = (room_n * rbb + (ROOM - 1u)) / ROOM;
        // Budget word 21: records cut to `pp` groups, the rest of which is drawn nowhere.
        if (room_n != 0u && groups.x > min(LARGE, pp)) {
            uint told;
            if (groups.x > LARGE) InterlockedAdd(large_rooms, rooms[gi], told);
            if (groups.x > pp) InterlockedAdd(budget[21], 1u, told);
        }
        GroupMemoryBarrierWithGroupSync();
        if (gi < 8u) {
            uint sum = 0;
            [unroll] for (uint j = 0; j < 8; ++j) sum += rooms[gi + 8u * j];
            room_sums[gi] = sum;
        }
        GroupMemoryBarrierWithGroupSync();
        if (gi == 0) {
            uint total = 0;
            [unroll] for (uint j = 0; j < 8; ++j) total += room_sums[j];
            uint end = ring_bytes / ROOM;
            uint tag = pair & TAG;
            uint taken = COUNTERS + 5u * (pair & 0xffffu);
            uint held = 0;
            uint at = 0;
            room_whole = total == 0u ? 1u : 0u;
            if (total != 0u) {
                uint word = taken + ((has_count & 2048u) != 0 ? 2u : 1u);
                uint was;
                InterlockedOr(alloc[word], 0, was);
                uint asked;
                [loop] while (true) {
                    asked = min(((was & TAG) == tag ? was & ~TAG : 0u) + min(total, ~TAG), ~TAG);
                    uint old;
                    InterlockedCompareExchange(alloc[word], was, tag | asked, old);
                    if (old == was) break;
                    was = old;
                }
                InterlockedMax(budget[11], asked, was);
                // Budget word 20: the most a batch asked for without its records of more than LARGE
                // groups, which ask for the same in smaller batches. Each batch's own sum, as word 11.
                uint small = total - large_rooms;
                if (small != 0u) {
                    word += 2u;
                    InterlockedOr(alloc[word], 0, was);
                    [loop] while (true) {
                        asked = min(((was & TAG) == tag ? was & ~TAG : 0u) + min(small, ~TAG), ~TAG);
                        uint before;
                        InterlockedCompareExchange(alloc[word], was, tag | asked, before);
                        if (before == was) break;
                        was = before;
                    }
                    InterlockedMax(budget[20], asked, was);
                }
                // (`held`: the word as it is, `at`: what it says)
                InterlockedOr(alloc[taken], 0, held);
                at = (held & TAG) == tag ? held & ~TAG : 0u;
                while (at <= end && end - at >= total) {
                    uint old;
                    InterlockedCompareExchange(alloc[taken], held, tag | (at + total), old);
                    if (old == held) {
                        room_whole = 1u;
                        break;
                    }
                    held = old;
                    at = (held & TAG) == tag ? held & ~TAG : 0u;
                }
            }
            room_at = at;
            if (room_whole == 0u) {
                // (the last pass of the loop below leaves the places it took)
                uint lost = 0;
                [loop] while (true) {
                    uint next = at;
                    lost = 0;
                    for (uint k = 0; k < n; ++k) {
                        uint room = rooms[k];
                        bool in_ring = room != 0u && next <= end && end - next >= room;
                        spots[k] = in_ring ? next : NO_ROOM;
                        if (in_ring) next += room;
                        else if (room != 0u) lost += 1u;
                    }
                    if (next == at) break;
                    uint old;
                    InterlockedCompareExchange(alloc[taken], held, tag | next, old);
                    if (old == held) break;
                    held = old;
                    at = (held & TAG) == tag ? held & ~TAG : 0u;
                }
                uint was;
                if (again) InterlockedAdd(budget[3], lost, was);
                else InterlockedAdd(budget[10], lost, was);
            }
        }
        GroupMemoryBarrierWithGroupSync();
        if (room_n > 0u) {
            if (room_whole != 0u) {
                InterlockedAdd(room_at, rooms[gi], room_spot);
            } else {
                room_spot = spots[gi];
            }
            if (room_spot == NO_ROOM) {
                again_n = room_n;
                room_n = 0u;
                room_spot = 0u;
            }
        }
    }
    if (!active) {
        // Records past the count still run (the CPU executes every part of
        // every record): as nothing.
        if (batched && id.x < records) {
            alloc[PLACES + sp] = 0u;
            uint b = id.x * BATCH_WORDS;
            dst_args[b] = ring_lo; dst_args[b + 1u] = ring_hi; dst_args[b + 2u] = 0u; dst_args[b + 3u] = 0u; dst_args[b + 4u] = 0u;
            dst_args[b + 5u] = ring_lo; dst_args[b + 6u] = ring_hi; dst_args[b + 7u] = cn; dst_args[b + 8u] = 0u;
            dst_args[b + 9u] = 0u; dst_args[b + 10u] = 0u; dst_args[b + 11u] = 0u;
            if (again) {
                for (uint w = 0; w < BATCH_WORDS; w++) dst_args[(records + id.x) * BATCH_WORDS + w] = 0u;
            }
        } else if (records_mode && id.x < records) {
            for (uint k = 0; k < record_parts; k++) {
                uint w = (id.x * record_parts + k) * RECORD_WORDS;
                dst_args[w] = 0u; dst_args[w + 1u] = 0u; dst_args[w + 2u] = 0u;
                dst_args[w + 3u] = indexed ? 0u : corners; dst_args[w + 4u] = 0u; dst_args[w + 5u] = 0u; dst_args[w + 6u] = 0u;
                dst_args[w + 7u] = 0u;
            }
        }
        return;
    }
    bool over;
#ifdef FAST_FOLDED
    if (folded && rkind == 10u && need_fits == 0u) over = false;
    else
#endif
    over = fits[gi] == 0;
#ifdef RECORD_STATS
    {
        // Diagnostics, budget words 5 and 6: the records whose counts
        // leave here other than the title wrote them (5), all (6).
        bool changed;
        if (rkind <= 1) {
            uint2 out2 = over ? uint2(0, 0) : draw_counts;
            changed = out2.x != src_args[src_at] || out2.y != src_args[src_at + 1u];
        } else {
            uint3 out3 = over ? uint3(0, 0, 0) : groups;
            changed = out3.x != src_args[src_at] || out3.y != src_args[src_at + 1u] || out3.z != src_args[src_at + 2u];
        }
        uint noted;
        InterlockedAdd(budget[6], 1u, noted);
        if (changed) {
            InterlockedAdd(budget[5], 1u, noted);
        }
    }
#endif
    if (rkind <= 1) {
        if (over) {
            draw_counts = uint2(0, 0);
        }
        dst_args[dst_at] = draw_counts.x;
        dst_args[dst_at + 1u] = draw_counts.y;
        for (uint off = 2u; off < stride_words; off += 1u) {
            dst_args[dst_at + off] = src_args[src_at + off];
        }
    } else {
        if (over) {
            groups = uint3(0, 0, 0);
        }
        if (batched) {
            // One part, at the place taken above.
            uint n = room_n;
            uint lo = ring_lo + room_spot * ROOM;
            uint hi = ring_hi + (lo < ring_lo ? 1u : 0u);
            alloc[PLACES + sp] = lo - ring_lo;
            uint b = id.x * BATCH_WORDS;
            dst_args[b] = lo; dst_args[b + 1u] = hi; dst_args[b + 2u] = n; dst_args[b + 3u] = 1u; dst_args[b + 4u] = 1u;
            dst_args[b + 5u] = lo; dst_args[b + 6u] = hi; dst_args[b + 7u] = cn; dst_args[b + 8u] = n;
            dst_args[b + 9u] = 0u; dst_args[b + 10u] = 0u; dst_args[b + 11u] = 0u;
            if (again) {
                // (a record left out has its place, above, at the ring's start already)
                uint s = (records + id.x) * BATCH_WORDS;
                dst_args[s] = ring_lo; dst_args[s + 1u] = ring_hi; dst_args[s + 2u] = again_n; dst_args[s + 3u] = 1u; dst_args[s + 4u] = 1u;
                dst_args[s + 5u] = ring_lo; dst_args[s + 6u] = ring_hi; dst_args[s + 7u] = cn; dst_args[s + 8u] = again_n;
                dst_args[s + 9u] = 0u; dst_args[s + 10u] = 0u; dst_args[s + 11u] = 0u;
            }
            return;
        }
        if (records_mode) {
            uint all = groups.y * groups.z == 0u ? 0u : groups.x;
            for (uint k = 0; k < record_parts; k++) {
                uint before = k * per_part;
                uint n = all > before ? min(all - before, per_part) : 0u;
                uint w = (id.x * record_parts + k) * RECORD_WORDS;
                dst_args[w] = n; dst_args[w + 1u] = 1u; dst_args[w + 2u] = 1u;
                if (indexed) {
                    // (index count, one instance, first index, base vertex, first instance)
                    dst_args[w + 3u] = n * corners; dst_args[w + 4u] = n == 0u ? 0u : 1u; dst_args[w + 5u] = 0u; dst_args[w + 6u] = 0u;
                } else {
                    // (vertex count, instances, first vertex, first instance)
                    dst_args[w + 3u] = corners; dst_args[w + 4u] = n; dst_args[w + 5u] = 0u; dst_args[w + 6u] = 0u;
                }
                dst_args[w + 7u] = 0u;
            }
            return;
        }
        if (split) {
            for (uint part = 0; part < parts; part++) {
                uint before = part * 65535u;
                uint x = groups.x > before ? min(groups.x - before, 65535u) : 0u;
                dst_args[dst_at + part * 3u] = x;
                dst_args[dst_at + part * 3u + 1u] = groups.y;
                dst_args[dst_at + part * 3u + 2u] = groups.z;
            }
            return;
        }
        dst_args[dst_at] = groups.x;
        dst_args[dst_at + 1u] = groups.y;
        dst_args[dst_at + 2u] = groups.z;
        for (uint off = 3u; off < stride_words; off += 1u) {
            dst_args[dst_at + off] = src_args[src_at + off];
        }
    }
}
"#;

struct Clamp {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Clamp {}
// SAFETY: as above.
unsafe impl Sync for Clamp {}

fn clamp() -> Option<&'static Clamp> {
    static CLAMP: crate::madeonce::MadeOnce<Clamp> = crate::madeonce::MadeOnce::new();
    CLAMP.get_or_try("the argument clamp of indirect execution", crate::shortmem::Of::Pc, 1 << 16, || Ok(make()?))
}

/// The clamp's pipeline: one of our own that any run can make, for what
/// the host says of itself in a pipeline's cached blob
/// (`crate::pipeline::blobs`).
pub(crate) fn own_pipeline() -> Option<&'static ID3D12PipelineState> {
    clamp().map(|c| &c.pso)
}

fn make() -> windows::core::Result<Clamp> {
    let device = &host().ok_or_else(windows::core::Error::empty)?.device;
    make_for(device)
}

fn make_for(device: &ID3D12Device) -> windows::core::Result<Clamp> {
    // Folded clamps sum their costs in eight partial sums (about 0.55 ms less clamping);
    // LARP_CLAMP_PARTIALS=0 keeps the one ordered walk.
    // The counts of records clamped (budget words 5 and 6), two atomics a record: diagnostics builds only.
    let mut source = String::new();
    if cfg!(feature = "diagnostics") {
        source.push_str("#define RECORD_STATS 1\n");
    } else if crate::pieces::fullest::mode() == crate::pieces::fullest::Mode::Check {
        source.push_str("#define COUNT_CORNERS 1\n");
    }
    if std::env::var("LARP_CLAMP_PARTIALS").as_deref() != Ok("0") {
        source.push_str("#define FAST_FOLDED 1\n");
    }
    source.push_str(SOURCE);
    make_from(device, &source)
}

/// The clamp compiled from `source`.
fn make_from(device: &ID3D12Device, source: &str) -> windows::core::Result<Clamp> {
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    // SAFETY: the source and names live through the call; out pointers ours.
    let compiled = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            s!("clamp"),
            None,
            None,
            s!("main"),
            s!("cs_5_1"),
            0,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(e) = compiled {
        if let Some(errors) = errors {
            // SAFETY: the blob's own bytes.
            let text = unsafe {
                std::slice::from_raw_parts(
                    errors.GetBufferPointer().cast::<u8>(),
                    errors.GetBufferSize(),
                )
            };
            tracing::warn!("argument clamp: its shader did not compile: {}", String::from_utf8_lossy(text));
        }
        return Err(e);
    }
    let code = code.ok_or_else(windows::core::Error::empty)?;
    let root = root_signature(device)?;
    // SAFETY: the blob's own bytes.
    unsafe {
        let bytes =
            std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize());
        #[cfg(any(test, feature = "diagnostics"))]
        crate::rootbounds::compiled(source, "main", "cs_5_1", bytes);
        let pso = device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: bytes.as_ptr().cast(),
                BytecodeLength: bytes.len(),
            },
            ..Default::default()
        })?;
        Ok(Clamp { root, pso })
    }
}

/// Constants b0 ([`CONSTANTS`] words), SRVs t0..t1, UAVs u0..u2, and SRV t2 (the folded records).
fn root_signature(device: &ID3D12Device) -> windows::core::Result<ID3D12RootSignature> {
    crate::host::root_signature_from_params(
        device,
        &[
            crate::host::root_param_constants(0, CONSTANTS as u32),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 1),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 1),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 2),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 2),
        ],
    )
}

/// Minimum record byte stride for a supported PC indirect argument `kind`.
fn min_stride(kind: u32) -> Option<u32> {
    match kind {
        0 => Some(16),
        1 => Some(20),
        2 | 10 => Some(12),
        _ => None,
    }
}

/// Validates record alignment and returns the scratch byte size `stride * records`.
fn validate_layout(
    (kind, stride, records): (u32, u32, u32),
    src_offset: u64,
    count_offset: Option<u64>,
) -> Option<u64> {
    let min = min_stride(kind)?;
    if stride < min || !stride.is_multiple_of(4) || !src_offset.is_multiple_of(4) {
        return None;
    }
    if count_offset.is_some_and(|off| !off.is_multiple_of(4)) {
        return None;
    }
    let bytes = u64::from(stride).checked_mul(u64::from(records))?;
    (bytes <= u64::from(u32::MAX)).then_some(bytes)
}

/// The words of a list's budget and of what the clamp notes beside it (`HostList::budget`).
pub(crate) const BUDGET_WORDS: usize = 23;

/// The most groups of one part of a dispatch [`bound_split`] splits, and the bytes between parts.
pub(crate) const PART: u32 = 65_535;
pub(crate) const PART_BYTES: u64 = 12;
/// The most parts of one dispatch: the 2^20 groups the clamp lets a dispatch have.
const MOST_PARTS: u32 = 16;

/// Parts of the widest split dispatch that asked for more than it was given, so far in the run
/// ([`past_the_parts`]).
static PARTS_ASKED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A list's last run had a split dispatch of `asked` groups in x, more than its parts held: the
/// ones after are given parts enough, up to the most, and the log says so once. 0: none had.
pub(crate) fn past_the_parts(asked: u32) {
    if asked == 0 {
        return;
    }
    PARTS_ASKED.fetch_max(asked.div_ceil(PART).min(MOST_PARTS), std::sync::atomic::Ordering::Relaxed);
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        tracing::warn!(
            groups = asked,
            most = MOST_PARTS * PART,
            "indirect dispatch: more groups than the parts made for it hold; the rest was left out this \
             frame, and later ones get as many parts as that takes, up to the most"
        );
    });
}

/// The parts an indirect dispatch of program `hash` runs in while the title renders at `render`
/// (`None`: it has asked for no size, as with its own upscaler, whose two thirds of a 2160p output
/// are taken then): 1, as the title made it.
///
/// The width of a record is not known while recording, only what its program's records can come to
/// at that size: `n` groups for each 16x16 tile of the picture ([`OVER`], [`WIDE`]). Each part
/// costs an execution, empty or not, so there are no more than that takes.
pub(crate) fn parts_of(hash: &str, render: impl FnOnce() -> Option<[u32; 2]>) -> u32 {
    let (tile_groups, wider, least) = if OVER.binary_search(&hash).is_ok() {
        // (two at least: some of them grow with what is in the picture, not with its size)
        // The target of the wet in-scattering is 32 pixels wider than the picture.
        if FINAL_GATHER.contains(&hash) { (8, 0, 2) } else { (4, 32, 2) }
    } else if let Ok(i) = WIDE.binary_search_by(|(h, _)| (*h).cmp(hash)) {
        (WIDE[i].1, 0, 1)
    } else {
        return 1;
    };
    let [width, height] = render().unwrap_or([2560, 1440]);
    let groups = u64::from(width.saturating_add(wider).div_ceil(16)) * u64::from(height.div_ceil(16)) * tile_groups;
    let parts = groups.div_ceil(u64::from(PART)).clamp(least, u64::from(MOST_PARTS)) as u32;
    if parts == 1 { 1 } else { parts.max(PARTS_ASKED.load(std::sync::atomic::Ordering::Relaxed)) }
}

/// Records, in `list`, the non-destructive clamp of the record at `src` of
/// one dispatch that a program with a group base runs
/// (`larp_shader::emit::USER_GROUP_BASE`), one of [`OVER`], into a
/// device-local scratch buffer ([`record_clamp_at`]): `parts`
/// ([`parts_of`]) records follow each
/// other in the scratch buffer, of which the first has the first [`PART`]
/// groups in x and the next the ones after (empty if there are none). The
/// console runs 115,200 groups in one dispatch (the title's final
/// gather of indirect light: 8 for each 16x16 tile of 2560x1440); clamped
/// to what the host runs, the tiles at the bottom of the screen kept what
/// they showed before. The scratch buffer, and where in it the records are.
pub(crate) fn bound_split(list: &HostList, src: (&ID3D12Resource, u64), parts: u32) -> Option<(ID3D12Resource, u64)> {
    let spec = (2, 12, 1);
    validate_layout(spec, src.1, None)?;
    let (c, budget) = (clamp()?, list.budget()?);
    let bytes = u64::from(parts) * PART_BYTES;
    let (dst, at) = list.indirect_slot(bytes)?;
    clamp_into_at(list, c, (&dst, at), budget, src, None, spec, IN_PARTS, [0, 0, parts, 0, 0, 0, 0, 0, 0]).then_some((dst, at))
}

/// `LARP_INDIRECT_CLAMP`: which indirect draws and dispatches are bounded before the card reads
/// their record, beside those that run in parts and the mesh ones run as records. For a card that
/// is lost in an indirect draw: a record nothing wrote asks for billions of vertices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Which {
    /// `0`.
    Nothing,
    /// Those of [`ALONE`] (the default).
    Alone,
    /// `1`: every one.
    All,
}

impl Which {
    fn of(asked: Option<&str>) -> Self {
        match asked.map(str::trim) {
            Some("0") => Self::Nothing,
            Some("1") => Self::All,
            _ => Self::Alone,
        }
    }
}

fn clamped() -> Which {
    static HOW: std::sync::OnceLock<Which> = std::sync::OnceLock::new();
    *HOW.get_or_init(|| {
        let how = Which::of(std::env::var("LARP_INDIRECT_CLAMP").ok().as_deref());
        match how {
            Which::Nothing => tracing::info!("indirect draws: none is bounded alone (LARP_INDIRECT_CLAMP=0)"),
            Which::Alone => {}
            Which::All => {
                tracing::info!("indirect draws and dispatches: every record is bounded first (LARP_INDIRECT_CLAMP=1)");
            }
        }
        how
    })
}

/// Every record is bounded.
pub(crate) fn clamp_all() -> bool {
    clamped() == Which::All
}

/// The programs whose draw's record is bounded by itself ([`bound_alone`]): a compute pass each and
/// a barrier, so only where a card was lost in the draw.
///
/// The depth of field's tiles put on the picture: one draw a frame, its count of tiles made on the
/// card. The most the title can ask for, a tile for 8x8 pixels at 4320p, is 3.1 million indices.
///
/// Behind it the distant windows' light at night, whose count the card makes too (`crate::barriers`
/// `WINDOW_CULLING`): four players' RX 5000 stopped among four works of which it was one, far more often
/// than the little those take would have it. Not shown to be the cause, and no bound of it is free, as only
/// the card knows the count: on those cards alone ([`windows_wanted`]).
///
/// The rest is one list, where nine RX 5000 stopped: the light under skin, whose two dispatches take their
/// groups from counters the card adds to, and behind it the glow of the same distant windows ([`GLOW`]), drawn
/// by records the same culling adds to. One card's own record of its commands stood at the first of those draws,
/// and one player's log has ten records of [`WINDOWS`] left out in a frame, with fractions where the counts
/// belong: what was in that memory was not the draw's. On an RX 5000 alone ([`skin_list_bound`]).
const ALONE: &[(&str, &str)] = &[
    ("456f02b52910aabc", "the depth of field's tiles"),
    (WINDOWS, "the distant windows"),
    (SKIN_TILES, "the light under skin, its tiles"),
    (SKIN_SPREAD, "the light under skin, its spread"),
    (GLOW, "the distant windows' glow"),
];
pub(crate) const WINDOWS: &str = "81749e9de9a48b7b";
const SKIN_TILES: &str = "e3730d3d043e0d90";
const SKIN_SPREAD: &str = "139e01b0f71621d9";
/// The distant windows once more, on the lit picture; [`WINDOWS`] is their light before that.
pub(crate) const GLOW: &str = "5661fc67ffeefd94";
/// Where in [`ALONE`] the works of [`skin_list_bound`] begin.
const SKIN_FROM: usize = 2;

/// Not one of [`ALONE`]: bounded so while a compute pipeline is missing (`crate::slotsout`). A draw, and a dispatch.
const UNSURE: [u32; 2] = [ALONE.len() as u32, ALONE.len() as u32 + 1];

/// Which an indirect execution is whose record may be one nothing wrote (`crate::slotsout::unsure`), for
/// [`bound_alone`]: only while that lasts, and not with `LARP_INDIRECT_CLAMP=0`.
#[inline]
pub(crate) fn unsure(dispatch: bool) -> Option<u32> {
    (crate::slotsout::unsure() && bounds_at_all()).then_some(UNSURE[usize::from(dispatch)])
}

/// Whether anything is bounded: not with `LARP_INDIRECT_CLAMP=0`.
pub(crate) fn bounds_at_all() -> bool {
    clamped() != Which::Nothing
}

/// Whether the works of the list of the light under skin are bounded, told of and marked:
/// `LARP_SKIN_LIST_BOUND`, where it says 0 or 1; else on an RX 5000 (`rdna1`).
fn skin_list_wanted(set: Option<&str>, rdna1: bool) -> bool {
    match set.map(str::trim) {
        Some("0") => false,
        Some("1") => true,
        _ => rdna1,
    }
}

/// [`skin_list_wanted`] here, chosen once.
pub(crate) fn skin_list_bound() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let set = std::env::var("LARP_SKIN_LIST_BOUND").ok();
        let rdna1 = crate::host::host().is_some_and(|h| h.caps.amd_generation == Some(crate::amdgen::AmdGen::Rdna1));
        let on = skin_list_wanted(set.as_deref(), rdna1);
        if on || set.is_some() {
            tracing::info!(
                on,
                bounded = on && clamped() != Which::Nothing,
                rx_5000 = rdna1,
                set = set.as_deref().unwrap_or("-"),
                "indirect works: the light under skin and the distant windows' glow are bounded alone and marked \
                 (LARP_SKIN_LIST_BOUND; not bounded with LARP_INDIRECT_CLAMP=0)"
            );
        }
        on
    })
}

/// Whether the distant windows' draw is bounded: `LARP_WINDOWS_BOUND`, where it says 0 or 1; else on an
/// RX 5000 (`rdna1`), or `learned` from losses there ([`crate::losslearned`]).
fn windows_wanted(set: Option<&str>, rdna1: bool, learned: bool) -> bool {
    match set.map(str::trim) {
        Some("0") => false,
        Some("1") => true,
        _ => rdna1 || learned,
    }
}

/// [`windows_wanted`] here, chosen once; not with `LARP_INDIRECT_CLAMP=0`.
fn windows_bound() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let set = std::env::var("LARP_WINDOWS_BOUND").ok();
        let rdna1 = crate::host::host().is_some_and(|h| h.caps.amd_generation == Some(crate::amdgen::AmdGen::Rdna1));
        let asked = windows_wanted(set.as_deref(), rdna1, crate::losslearned::on(crate::losslearned::Place::Windows));
        let on = asked && clamped() != Which::Nothing;
        if asked || set.is_some() {
            tracing::info!(
                on,
                rx_5000 = rdna1,
                set = set.as_deref().unwrap_or("-"),
                "indirect draws: the distant windows' is bounded alone (LARP_WINDOWS_BOUND; not with LARP_INDIRECT_CLAMP=0)"
            );
        }
        on
    })
}

/// The indirect dispatch whose sizes a lost card's report tells: two RX 5000 cards stopped at it, and nothing
/// said how many groups they had been given.
pub(crate) const SIZES_OF: &str = "ba8d7e9186d13c60";
/// The works whose records a lost card's report tells, each with a place of its own in a list's words
/// (`crate::cardmarks`): [`SIZES_OF`], and with [`skin_list_bound`] those of that list.
pub(crate) const LOOKED: [&str; 4] = [SIZES_OF, SKIN_TILES, SKIN_SPREAD, GLOW];

/// The place in [`LOOKED`] of an indirect work of these programs that is not [`SIZES_OF`], where its record is kept.
pub(crate) fn looked<'a>(mut programs: impl Iterator<Item = &'a str>) -> Option<usize> {
    if !skin_list_bound() || !sizes_kept() {
        return None;
    }
    programs.find_map(|hash| LOOKED.iter().skip(1).position(|l| *l == hash)).map(|k| k + 1)
}

/// In `list`, before the record at `src` of [`LOOKED`]'s work `which` is bounded and run: its first `words`
/// words, as the title and the card made them, are copied where they can be read after a lost card.
pub(crate) fn keep_record(list: &HostList, which: usize, src: (&ID3D12Resource, u64), words: u32) {
    if let Some(to) = crate::cardzones::card_marks(list).sizes(which) {
        copy_record(list.list(), to, src, words, None);
    }
}
/// Where that program has the counters its sizes are made of, unordered: slot and entry of the table; and the
/// byte of the one that counts its work.
const COUNTERS_IN: (u8, u32) = (1, 15);
const COUNTED_AT: u64 = 28;

/// Whether they are kept: `LARP_LOST_SIZES`, where it says 0 or 1; else on an RX 5000.
fn sizes_wanted(set: Option<&str>, rdna1: bool) -> bool {
    match set.map(str::trim) {
        Some("0") => false,
        Some("1") => true,
        _ => rdna1,
    }
}

/// [`sizes_wanted`] here, chosen once.
pub(crate) fn sizes_kept() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let rdna1 = crate::host::host().is_some_and(|h| h.caps.amd_generation == Some(crate::amdgen::AmdGen::Rdna1));
        sizes_wanted(std::env::var("LARP_LOST_SIZES").ok().as_deref(), rdna1) && crate::cardmarks::on()
    })
}

/// The buffer view of the counters among `views`, those of the dispatch.
pub(crate) fn counters_in<'a>(views: &'a [(&'static str, u8, u32, crate::descriptor::View)]) -> Option<&'a crate::descriptor::View> {
    views.iter().find(|v| (v.1, v.2) == COUNTERS_IN).map(|v| &v.3)
}

/// In `list`, right before the dispatch of [`SIZES_OF`] with the record at `src`: the card copies the record's
/// three words, and the counter from the buffer `counters` begins at, to the marks' memory
/// ([`crate::cardmarks::Marks::sizes`]), which is there after the device is gone.
///
/// The title's barrier before this dispatch has all earlier work done with, so that ours finds nothing to wait
/// for (`b957ea3d24638c72`, which may run beside it, comes after). The dispatch waits for the two copies: they
/// must have landed if it hangs.
pub(crate) fn keep_sizes(list: &HostList, src: (&ID3D12Resource, u64), counters: Option<(&ID3D12Resource, u64)>) {
    if let Some(to) = crate::cardzones::card_marks(list).sizes(0) {
        copy_sizes(list.list(), to, src, counters);
    }
}

/// [`keep_sizes`] into the buffer `words` at byte `at`.
pub(crate) fn copy_sizes(l: &ID3D12GraphicsCommandList, to: (&ID3D12Resource, u64), src: (&ID3D12Resource, u64), counters: Option<(&ID3D12Resource, u64)>) {
    copy_record(l, to, src, 3, counters);
}

/// The record's first `count` words, at most four, to the buffer `words` at byte `at`; and behind three of them
/// the counter of `counters`.
pub(crate) fn copy_record(
    l: &ID3D12GraphicsCommandList,
    (words, at): (&ID3D12Resource, u64),
    src: (&ID3D12Resource, u64),
    count: u32,
    counters: Option<(&ID3D12Resource, u64)>,
) {
    let Ok(list7) = l.cast::<ID3D12GraphicsCommandList7>() else { return };
    let given = |sync: D3D12_BARRIER_SYNC, access: D3D12_BARRIER_ACCESS| {
        [
            D3D12_GLOBAL_BARRIER { SyncBefore: sync, AccessBefore: access, SyncAfter: D3D12_BARRIER_SYNC_COPY, AccessAfter: D3D12_BARRIER_ACCESS_COPY_SOURCE },
            D3D12_GLOBAL_BARRIER { SyncBefore: D3D12_BARRIER_SYNC_COPY, AccessBefore: D3D12_BARRIER_ACCESS_COPY_SOURCE, SyncAfter: sync, AccessAfter: access },
        ]
    };
    let record = given(D3D12_BARRIER_SYNC_EXECUTE_INDIRECT, D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT);
    let counter = given(D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_BARRIER_ACCESS_UNORDERED_ACCESS);
    // What the copies wrote is to leave the card's caches before the dispatch: if that hangs, no list's end does it.
    let wrote = D3D12_GLOBAL_BARRIER {
        SyncBefore: D3D12_BARRIER_SYNC_COPY,
        AccessBefore: D3D12_BARRIER_ACCESS_COPY_DEST,
        // (Behind a record of the skin's list a draw may come, with no dispatch of ours before it.)
        SyncAfter: if count == 3 { D3D12_BARRIER_SYNC_COMPUTE_SHADING } else { D3D12_BARRIER_SYNC_ALL },
        AccessAfter: D3D12_BARRIER_ACCESS_COMMON,
    };
    let (before, behind) = ([record[0], counter[0]], [record[1], counter[1], wrote]);
    let group = |g: &[D3D12_GLOBAL_BARRIER]| D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_GLOBAL,
        NumBarriers: g.len() as u32,
        Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: g.as_ptr() },
    };
    // SAFETY: an open list; groups pointing at live barriers; the title's copies, which the list holds for the
    // dispatch, and the marks' memory, which stays.
    unsafe {
        list7.Barrier(&[group(&before)]);
        l.CopyBufferRegion(words, at, src.0, src.1, u64::from(count.min(4)) * 4);
        if let Some((buffer, begins)) = counters {
            l.CopyBufferRegion(words, at + 12, buffer, begins + COUNTED_AT, 4);
        }
        list7.Barrier(&[group(&behind)]);
    }
}

/// Which of [`ALONE`] the draw or dispatch of a pipeline of these programs is, if it is bounded alone.
pub(crate) fn alone<'a>(programs: impl Iterator<Item = &'a str>) -> Option<u32> {
    alone_of(programs, windows_bound(), skin_list_bound()).filter(|_| clamped() != Which::Nothing)
}

fn alone_of<'a>(mut programs: impl Iterator<Item = &'a str>, windows: bool, skin: bool) -> Option<u32> {
    let list = if skin { ALONE } else { &ALONE[..SKIN_FROM] };
    let of = programs.find_map(|hash| list.iter().position(|a| a.0 == hash))?;
    (ALONE[of].0 != WINDOWS || windows).then_some(of as u32)
}

/// Says once that a draw of the distant windows was bounded.
fn windows_ran(of: u32) {
    if ALONE.get(of as usize).is_some_and(|a| a.0 == WINDOWS) {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::info!("indirect draws: a draw of the distant windows is bounded (LARP_WINDOWS_BOUND)"));
    }
}

/// [`bound`] for a draw of [`ALONE`] or of [`UNSURE`]: the same record, or one that draws nothing if it asks for
/// more vertices than any of the title's draws has. Those are told ([`left_out`]). `of`: [`alone`]'s.
pub(crate) fn bound_alone(
    list: &HostList,
    src: (&ID3D12Resource, u64),
    count: Option<(&ID3D12Resource, u64)>,
    spec: (u32, u32, u32),
    of: u32,
) -> Result<(ID3D12Resource, u64), Unbounded> {
    let place = bound_as(list, src, count, spec, BY_ITSELF, [of, 0, 0, 0, 0, 0, 0, 0, 0])?;
    windows_ran(of);
    Ok(place)
}

/// Why records that were to be bounded are not. Such a draw or dispatch is left out ([`not_bounded`]): as the title made it,
/// it may be just the one the bound is there for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unbounded {
    /// A layout or an address the clamp does not take.
    Layout,
    /// No clamp: it could not be compiled or made.
    Clamp,
    /// No memory for the list's budget.
    Budget,
    /// No memory for the bounded records.
    Place,
}

impl Unbounded {
    fn says(self) -> &'static str {
        match self {
            Self::Layout => "the clamp does not take its layout",
            Self::Clamp => "the clamp could not be made",
            Self::Budget => "no memory for the list's budget",
            Self::Place => "no memory for the bounded record",
        }
    }
}

/// The steps of a bound, each as it is asked for: `bytes` of the records, the clamp, the list's budget, the place, the clamp
/// recorded. The first that fails ends it.
fn bound_steps<C, B, P>(
    bytes: Option<u64>,
    clamp: impl FnOnce() -> Option<C>,
    budget: impl FnOnce() -> Option<B>,
    place: impl FnOnce(u64) -> Option<P>,
    record: impl FnOnce(C, B, &P) -> bool,
) -> Result<P, Unbounded> {
    let bytes = bytes.filter(|&b| b > 0).ok_or(Unbounded::Layout)?;
    let clamp = clamp().ok_or(Unbounded::Clamp)?;
    let budget = budget().ok_or(Unbounded::Budget)?;
    let place = place(bytes).ok_or(Unbounded::Place)?;
    if record(clamp, budget, &place) { Ok(place) } else { Err(Unbounded::Layout) }
}

fn bound_as(
    list: &HostList,
    src: (&ID3D12Resource, u64),
    count: Option<(&ID3D12Resource, u64)>,
    spec: (u32, u32, u32),
    how: u32,
    words: [u32; 9],
) -> Result<(ID3D12Resource, u64), Unbounded> {
    bound_steps(
        validate_layout(spec, src.1, count.map(|c| c.1)),
        clamp,
        || list.budget(),
        |bytes| list.indirect_slot(bytes),
        |c, budget, (dst, at)| clamp_into_at(list, c, (dst, *at), budget, src, count, spec, how, words),
    )
}

/// How an indirect execution runs.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Run<P> {
    /// By the title's own records: no bound was asked for, or there is no record.
    AsMade,
    /// By the bounded ones, there.
    Bounded(P),
    /// Not at all: a bound was asked for and could not be made.
    LeftOut(Unbounded),
}

/// [`Run`] of `records` records, `asked` to be bounded or not, by `bound`.
pub(crate) fn run_of<P>(asked: bool, records: u32, bound: impl FnOnce() -> Result<P, Unbounded>) -> Run<P> {
    if !asked || records == 0 {
        return Run::AsMade;
    }
    bound().map_or_else(Run::LeftOut, Run::Bounded)
}

/// A draw or dispatch of `program` was left out for `why`: counted, and said the 1st, 10th, 100th, ... time.
#[cold]
pub(crate) fn not_bounded(why: Unbounded, program: &str) {
    static LEFT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let left = LEFT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    if said_at(left) {
        tracing::warn!(
            program,
            left,
            "indirect execution: not bounded ({}), so left out; run as it was made it could lose the card (after a lost card \
             this only follows from it)",
            why.says()
        );
    }
}

fn said_at(n: u64) -> bool {
    n > 0 && 10u64.pow(n.ilog10()) == n
}

/// A list's last run left out `records` draws of [`ALONE`], `first` the first one's words, `of` which
/// of them it was: said once for each, with the values.
pub(crate) fn left_out(records: u32, first: [u32; 4], of: u32) {
    if let Some((program, what)) = ALONE.get(of as usize)
        && let Some(said) = said_of(records, first, [SKIN_TILES, SKIN_SPREAD].contains(program))
    {
        static ONCE: [std::sync::Once; ALONE.len()] = [const { std::sync::Once::new() }; ALONE.len()];
        ONCE[of as usize].call_once(|| tracing::warn!(program, "{what}: {said}"));
    } else if UNSURE.contains(&of)
        && let Some(said) = said_of(records, first, of == UNSURE[1])
    {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::warn!("while a compute pipeline is missing (LARP_UNMADE_BOUND): {said}"));
    }
}

fn said_of(records: u32, [count, instances, first, next]: [u32; 4], dispatch: bool) -> Option<String> {
    (records > 0).then(|| {
        if dispatch {
            return format!(
                "indirect dispatch left out: its record asks for more groups than one may have ({records} so; the \
                 first: {count:#x} x {instances:#x} x {first:#x})"
            );
        }
        format!(
            "indirect draw left out: its record asks for more than any draw of the game's, as one nothing wrote \
             does ({records} so; the first: count {count:#x}, instances {instances:#x}, then {first:#x}, {next:#x})"
        )
    })
}

/// Records, in `list`, the clamp of the records `spec` (kind, bytes apart, how many) at `src` into
/// a place of the list's scratch buffer, `count` bounding them: the same records within the
/// bounds above, laid out as the title's. The scratch buffer, and where in it they are.
pub(crate) fn bound(
    list: &HostList,
    src: (&ID3D12Resource, u64),
    count: Option<(&ID3D12Resource, u64)>,
    spec: (u32, u32, u32),
) -> Result<(ID3D12Resource, u64), Unbounded> {
    bound_as(list, src, count, spec, 0, [0; 9])
}

/// Bytes the clamp writes for one part of a mesh record run as records
/// ([`mesh_records_args`]): a dispatch's three words, then a draw's four.
pub(crate) const RECORD_PART_BYTES: u64 = 32;

/// The most groups of one mesh record run as records ([`mesh_records_args`]):
/// `LARP_MESH_RECORDS_GROUPS` (1 to 65,535), else 4,096. A record's groups
/// past them run nothing. Every part a record may take is executed, empty
/// or not (two barriers and two indirect executions each): parts enough for
/// the 65,535 groups the clamp passes made each record 15 to 33 parts of
/// which the title's records (a few hundred groups at most, the report's
/// "largest group count asked") filled the first, and the lists of a frame
/// tens of thousands of commands.
pub(crate) fn most_record_groups() -> u32 {
    static MOST: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *MOST.get_or_init(|| {
        std::env::var("LARP_MESH_RECORDS_GROUPS")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .map_or(4096, |n| n.clamp(1, 65_535))
    })
}

/// The most parts of all the records of one execution; one of more is dropped.
pub(crate) const MOST_RECORD_PARTS: u32 = 4096;

/// The parts of [`mesh_records_args`]: as many as `per_part` groups take of
/// the most groups a mesh record runs ([`most_record_groups`]).
/// With `LARP_MESH_PART_ROOM` of the largest record so far (`largest`), if that is more and the
/// execution's `records` have so many parts within [`MOST_RECORD_PARTS`]; never fewer than without.
/// Asked once an execution: the largest may grow at any time.
pub(crate) fn record_parts(per_part: u32, largest: u32, records: u32) -> u32 {
    let parts = |groups: u32| groups.div_ceil(per_part.max(1));
    parts(largest).min(MOST_RECORD_PARTS / records.max(1)).max(parts(most_record_groups()))
}

/// Records, in `list`, the clamp of the `records` mesh dispatch records at
/// `src` (`stride` bytes apart; `count` bounds them) of a pipeline run as
/// records (`crate::meshrecords`) into a place of the scratch buffer: for
/// each record, [`record_parts`] parts of at most `per_part` groups, each a
/// dispatch of its groups and a draw of `corners` vertices, one instance a
/// group ([`RECORD_PART_BYTES`] each, record by record). Records past the
/// count, and parts past a record's groups, run nothing. The scratch buffer
/// and where in it the parts are.
pub(crate) fn mesh_records_args(
    list: &HostList,
    src: (&ID3D12Resource, u64),
    count: Option<(&ID3D12Resource, u64)>,
    stride: u32,
    records: u32,
    (per_part, parts): (u32, u32),
    corners: u32,
    indexed: bool,
) -> Option<(ID3D12Resource, u64)> {
    let spec = (10, stride, records);
    validate_layout(spec, src.1, count.map(|(_, off)| off))?;
    let (c, budget) = (clamp()?, list.budget()?);
    let bytes = u64::from(records) * u64::from(parts) * RECORD_PART_BYTES;
    let (dst, at) = list.indirect_slot(bytes)?;
    let how = if indexed { RECORDS | RECORDS_INDEXED } else { RECORDS };
    clamp_into_at(list, c, (&dst, at), budget, src, count, spec, how, [per_part, corners, parts, 0, 0, 0, 0, 0, 0])
        .then_some((dst, at))
}

/// Bytes of a batched record's arguments ([`mesh_records_batch_args`]): the
/// records' place (8 bytes) and the dispatch's three words, then the place
/// again and the draw's four words, then a spare word.
pub(crate) const BATCH_RECORD_BYTES: u64 = 48;
/// Where in those the draw's place and words start.
pub(crate) const BATCH_DRAW_AT: u64 = 20;
/// Offsets of the dispatch and draw words, for signatures without a root argument.
pub(crate) const BATCH_DISPATCH_WORDS_AT: u64 = 8;
pub(crate) const BATCH_DRAW_WORDS_AT: u64 = 28;

/// Place words in the allocation buffer: one per record, up to [`MOST_PLACES`] per half.
const PLACES: u64 = 16;
pub(crate) const MOST_PLACES: usize = 1024;
const PLACE_WORDS: usize = 2 * MOST_PLACES;
/// The pairs' counters after them, [`COUNTER_WORDS`] each (`COUNTERS` in the clamp).
const PAIR_COUNTERS: u32 = 2048;
const COUNTER_WORDS: usize = 5;
const COUNTERS_AT: usize = PLACES as usize + PLACE_WORDS;
const _: () = assert!((COUNTERS_AT + COUNTER_WORDS * PAIR_COUNTERS as usize) * 4 <= PLACE_BYTES as usize);
const PLACE_BYTES: u64 = 1 << 16;

/// With `LARP_MESH_CLAMP_EARLY` (`crate::meshrecords::early_made`) each pair has places of its own,
/// after all of those: no batch before still reads them, so a clamp may write them before the wait.
/// So many pairs have them before they come round, each batch [`own_places`].
pub(crate) const OWN_PAIRS: usize = PAIR_COUNTERS as usize / 2;
/// The most records a batch may have then.
pub(crate) const MOST_OWN: usize = 128;
/// The place index of the first of them ([`mesh_place`] counts from [`PLACES`]).
const OWN_FROM: usize = PLACE_BYTES as usize / 4 - PLACES as usize;

fn own_places() -> usize {
    if cfg!(test) { MOST_OWN } else { crate::meshrecords::batch_size().min(MOST_OWN) }
}

fn own_words() -> usize {
    if crate::meshrecords::early_made() { OWN_PAIRS * 2 * own_places() } else { 0 }
}

fn place_bytes() -> u64 {
    PLACE_BYTES + 4 * own_words() as u64
}

/// Place index `k`, inside the buffer.
fn place_index(k: usize) -> usize {
    if k >= OWN_FROM && k - OWN_FROM < own_words() { k } else { k.min(PLACE_WORDS - 1) }
}

/// Address of record `k`'s place word, or of a word that is always 0.
pub(crate) fn mesh_place(k: Option<usize>) -> Option<u64> {
    let word = k.map_or(PLACES - 1, |k| PLACES + place_index(k) as u64);
    alloc_gpu().map(|a| a + 4 * word)
}

fn alloc_gpu() -> Option<u64> {
    place_words().map(|(_, gpu)| *gpu)
}

/// The batched records' place words and counters, and their address, made on first use and zeroed
/// by D3D12.
pub(crate) fn place_words() -> Option<&'static (ID3D12Resource, u64)> {
    static MADE: crate::madeonce::MadeOnce<(ID3D12Resource, u64)> = crate::madeonce::MadeOnce::new();
    MADE.get_or_try("mesh records' batch allocation", crate::shortmem::Of::Card, place_bytes(), || {
        let host = host().ok_or(crate::madeonce::Not::Off)?;
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: place_bytes(),
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a buffer.
        let r = unsafe {
            host.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut made)
        };
        r?;
        let buffer = made.ok_or(crate::madeonce::Not::Off)?;
        crate::bufferbook::made(&buffer, String::new);
        crate::host::name(&buffer, || "mesh records' batch allocation".to_owned());
        // SAFETY: a plain query of a live buffer.
        let gpu = unsafe { buffer.GetGPUVirtualAddress() };
        Ok((buffer, gpu))
    })
}

/// Two batches that share the ring, or one alone: what their records take is counted in words of
/// their own ([`place_words`]), which need no setting back: a word another pair wrote counts as 0.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) struct Pair {
    /// `pair` in the clamp.
    word: u32,
    /// Its batches are clamped before they wait (`crate::meshrecords::early_now`).
    pub early: bool,
    /// The batch is the second: it takes what the first left.
    pub second: bool,
}

/// The numbers of the first pairs of the frame before and of this one. Lists get their pairs while
/// several threads record them, so numbers and the card's order differ within a frame. A clamp that
/// does not wait may write places only if none of the pairs recorded with it has them.
struct Handed {
    frame: u64,
    first: [u32; 2],
}

impl Handed {
    const fn new() -> Self {
        Self { frame: 0, first: [0; 2] }
    }

    /// Whether the places of pair `n`, taken in frame `frame`, were given out last before the frame
    /// before: fewer than [`OWN_PAIRS`] pairs since that one began. Small batches make many pairs;
    /// where no frame ends (a loading screen), all count as one frame's.
    fn free(&mut self, n: u32, frame: u64) -> bool {
        if frame > self.frame {
            self.first = [if frame == self.frame + 1 { self.first[1] } else { n }, n];
            self.frame = frame;
        }
        n.wrapping_sub(self.first[0]) < OWN_PAIRS as u32
    }
}

impl Pair {
    /// The next pair, on its first batch. With `early` its batches are clamped before they wait, if
    /// the places of its own were given out last before the frame before this one ([`Handed`]).
    pub(crate) fn next(early: bool) -> Self {
        static PAIRS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        static HANDED: std::sync::Mutex<Handed> = std::sync::Mutex::new(Handed::new());
        let next = || PAIRS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if !crate::meshrecords::early_made() {
            return Self::numbered(next());
        }
        let mut handed = HANDED.lock().unwrap_or_else(|e| e.into_inner());
        let n = next();
        let free = handed.free(n, crate::frame::current());
        Self { early: early && free, ..Self::numbered(n) }
    }

    /// The counters go round (some thirty frames of play), and with each round the tag changes: it
    /// comes back after 255 rounds.
    fn numbered(n: u32) -> Self {
        Self { word: (n % PAIR_COUNTERS) | ((1 + n / PAIR_COUNTERS % 255) << 24), early: false, second: false }
    }

    /// The place index of the first record of this batch of the pair, in words of its own.
    pub(crate) fn own_places(self) -> usize {
        OWN_FROM + ((self.word & 0xffff) as usize % OWN_PAIRS * 2 + usize::from(self.second)) * own_places()
    }

    fn how(self) -> u32 {
        if self.second { SECOND_OF_PAIR } else { 0 }
    }
}

/// Records, in `list`, the clamp of one mesh dispatch record at `src`
/// (`count` bounds it) of a pipeline run as records, batched
/// (`crate::draw` `State::flush_mesh`): its groups (at most
/// [`most_record_groups`]) take a place of `rb` bytes each in the ring at
/// `ring` (`ring_bytes`), and the place's address with the dispatch's
/// words, then with the draw's (`corners` vertices, the groups as
/// instances), go into a place of the scratch buffer ([`BATCH_RECORD_BYTES`]);
/// at most `per_part` groups. With `again`, the arguments of its run after
/// the batch follow ([`Clamped`]). No barrier: the caller orders the batch's
/// clamps before its executions.
pub(crate) fn mesh_records_batch_args(
    list: &HostList,
    src: (&ID3D12Resource, u64),
    count: Option<(&ID3D12Resource, u64)>,
    stride: u32,
    (per_part, corners, rb): (u32, u32, u32),
    (ring, ring_bytes): (u64, u64),
    k: usize,
    pair: Pair,
    again: bool,
) -> Option<Clamped> {
    let spec = (10, stride, 1);
    validate_layout(spec, src.1, count.map(|(_, off)| off))?;
    crate::meshsteps::lap(crate::meshsteps::Step::F_A_VALIDATE);
    let (c, budget) = (clamp()?, list.budget()?);
    crate::meshsteps::lap(crate::meshsteps::Step::F_A_LOOKUP);
    let (dst, at) = list.indirect_slot(BATCH_RECORD_BYTES * (1 + u64::from(again)))?;
    crate::meshsteps::lap(crate::meshsteps::Step::F_A_SLOT);
    let words = [
        crate::meshrecords::batch_groups(per_part),
        corners,
        1,
        rb,
        ring as u32,
        (ring >> 32) as u32,
        ring_bytes.min(u64::from(u32::MAX)) as u32,
        place_index(k) as u32,
        pair.word,
    ];
    let how = RECORDS | RECORDS_BATCHED | pair.how() | if again { RECORDS_AGAIN } else { 0 };
    record_clamp_at(c, &list.list(), (&dst, at), budget, src, count, spec, how, words)
        // SAFETY: the list holds its scratch until its reset, a smaller one it left too (`HostList::indirect_scratch`).
        .then(|| (unsafe { crate::lent::Lent::lent(&dst) }, at, at + BATCH_RECORD_BYTES))
}

/// A batched record's arguments: the buffer, where its own are, and where those of its run after
/// the batch are (empty unless the ring had no room for it), if they were asked for (`again`).
pub(crate) type Clamped = (crate::lent::Lent<ID3D12Resource>, u64, u64);

/// One record for [`mesh_batch_clamps`].
pub(crate) struct FoldItem<'a> {
    pub src: (&'a ID3D12Resource, u64),
    pub count: Option<(&'a ID3D12Resource, u64)>,
    pub stride: u32,
    /// Groups a part, corners, bytes a group.
    pub sizes: (u32, u32, u32),
    /// Place index ([`mesh_place`]).
    pub k: usize,
    /// Fewer corners, by the mesh's fullest group, and the number they rest on
    /// (`crate::pieces::fullest`): for the batch in one dispatch alone.
    pub fullest: Option<(u32, crate::pieces::fullest::Number)>,
}

const FOLD_WORDS: usize = 8;
/// The word of a record that says its corners (then its bytes a group, and its corners in full).
pub(crate) const CORNERS: usize = 5;

/// What [`mesh_batch_clamps`] works in: a thread keeps one from batch to batch ([`FoldRoom::take`]).
#[derive(Default)]
pub(crate) struct FoldRoom {
    /// Each record's arguments; None where it can't be clamped.
    pub out: Vec<Option<Clamped>>,
    /// With `LARP_MESH_FULLEST=check`: where the card reads each record's words, as `out`.
    pub tables: Vec<u64>,
    addressed: Vec<Option<(u64, u32, u64, u32, bool)>>,
    passes: Vec<Pass>,
    /// The numbers its records rest on.
    used: Vec<crate::pieces::fullest::Used>,
}

thread_local! {
    static FOLD_ROOM: std::cell::Cell<FoldRoom> = const {
        std::cell::Cell::new(FoldRoom { out: Vec::new(), tables: Vec::new(), addressed: Vec::new(), passes: Vec::new(), used: Vec::new() })
    };
}

impl FoldRoom {
    /// The thread's, empty. (A batch has at most [`MOST_PLACES`] records, so it stays small.)
    pub(crate) fn take() -> FoldRoom {
        FOLD_ROOM.take()
    }

    /// Emptied, so that it holds no buffer, for the thread's next batch.
    pub(crate) fn give_back(mut self) {
        self.clear();
        FOLD_ROOM.set(self);
    }

    fn clear(&mut self) {
        self.out.clear();
        self.tables.clear();
        self.addressed.clear();
        self.passes.clear();
        self.used.clear();
    }
}

/// `LARP_MESH_CLAMP_FOLD=0` goes back to one clamp dispatch per record.
fn fold_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("LARP_MESH_CLAMP_FOLD").is_ok_and(|v| v.trim() == "0"))
}

/// Clamps a batch's records in as few dispatches as possible: records whose arguments (and
/// counts) live in the same buffers share one dispatch. Same output as
/// [`mesh_records_batch_args`] per record, in `room.out`; None where a record can't be clamped.
/// `item` gives record `0..count`. `again`: with the arguments of a second run, after the batch,
/// for what the ring has no room for.
pub(crate) fn mesh_batch_clamps<'a>(
    list: &HostList,
    (count, item): (usize, impl Fn(usize) -> FoldItem<'a>),
    (ring, ring_bytes): (u64, u64),
    pair: Pair,
    again: bool,
    room: &mut FoldRoom,
) {
    room.clear();
    let FoldRoom { out, tables, addressed, passes, used } = room;
    if !fold_on() {
        out.extend((0..count).map(&item).map(|it| {
            mesh_records_batch_args(list, it.src, it.count, it.stride, it.sizes, (ring, ring_bytes), it.k, pair, again)
        }));
        return;
    }
    out.resize_with(count, || None);
    let looked = crate::pieces::fullest::mode() == crate::pieces::fullest::Mode::Check;
    if looked {
        tables.resize(count, 0);
    }
    let (Some(c), Some(budget)) = (clamp(), list.budget()) else { return };
    // The last source and count buffer asked, with their addresses: often the next record's too. (The
    // records hold them, so none of them is another at the same place.)
    let once = crate::meshrecords::args_once();
    let mut known = [(0usize, 0u64); 2];
    let mut address = |of: usize, buffer: &ID3D12Resource| {
        let object = buffer.as_raw() as usize;
        if !once || known[of].0 != object {
            // SAFETY: a live D3D12 buffer resource.
            known[of] = (object, unsafe { buffer.GetGPUVirtualAddress() });
        }
        known[of].1
    };
    addressed.extend((0..count).map(&item).map(|it| {
        let bytes = validate_layout((10, it.stride, 1), it.src.1, it.count.map(|(_, off)| off))?;
        let src_base = address(0, it.src.0);
        if !src_base.is_multiple_of(4) {
            return None;
        }
        let (src_gpu, args_off) = match it.src.1.checked_add(bytes).filter(|&end| end <= u64::from(u32::MAX)) {
            Some(_) => (src_base, it.src.1 as u32),
            None => (src_base.checked_add(it.src.1)?, 0),
        };
        let (count_gpu, count_off, has) = match it.count {
            Some((buf, off)) => {
                let base = address(1, buf);
                if !base.is_multiple_of(4) {
                    return None;
                }
                match off.checked_add(4).filter(|&end| end <= u64::from(u32::MAX)) {
                    Some(_) => (base, off as u32, true),
                    None => (base.checked_add(off)?, 0, true),
                }
            }
            None => (0, 0, false),
        };
        Some((src_gpu, args_off, count_gpu, count_off, has))
    }));
    let mut i = 0;
    while i < count {
        let Some((src_gpu, ..)) = addressed[i] else {
            i += 1;
            continue;
        };
        // Find the run of records sharing buffers.
        let mut run_count: Option<u64> = None;
        let mut j = i;
        while j < count {
            let Some((s, _, count_gpu, _, has)) = addressed[j] else { break };
            if s != src_gpu || (has && run_count.is_some_and(|r| r != count_gpu)) {
                break;
            }
            if has {
                run_count = Some(count_gpu);
            }
            j += 1;
        }
        let n = j - i;
        let (Some((dst, at)), Some((table, words))) =
            (list.indirect_slot(BATCH_RECORD_BYTES * n as u64 * (1 + u64::from(again))), list.scratch((n * FOLD_WORDS * 4) as u64))
        else {
            i = j;
            continue;
        };
        // SAFETY: `n * FOLD_WORDS` words of upload memory the list holds until it is reset.
        let table_words = unsafe { std::slice::from_raw_parts_mut(words.cast::<u32>(), n * FOLD_WORDS) };
        for m in 0..n {
            let Some((_, args_off, _, count_off, has)) = addressed[i + m] else { continue };
            let it = item(i + m);
            table_words[m * FOLD_WORDS..(m + 1) * FOLD_WORDS].copy_from_slice(&[
                args_off,
                count_off,
                u32::from(has),
                place_index(it.k) as u32,
                crate::meshrecords::batch_groups(it.sizes.0),
                it.fullest.map_or(it.sizes.1, |(corners, _)| corners),
                it.sizes.2,
                it.sizes.1,
            ]);
            if let Some((_, number)) = it.fullest {
                // SAFETY: a word of the table just written.
                let word = unsafe { words.cast::<u32>().add(m * FOLD_WORDS + CORNERS) };
                used.push(crate::pieces::fullest::Used { number, word, all: it.sizes.1 });
            }
            if looked {
                tables[i + m] = table + (m * FOLD_WORDS * 4) as u64;
            }
            // SAFETY: the list holds its scratch until its reset, a smaller one it left too (`HostList::indirect_scratch`).
            out[i + m] = Some((unsafe { crate::lent::Lent::lent(&dst) }, at + BATCH_RECORD_BYTES * m as u64, at + BATCH_RECORD_BYTES * (n + m) as u64));
        }
        let first = item(i);
        let constants = [
            10,
            first.stride,
            n as u32,
            0,
            RECORDS | RECORDS_BATCHED | RECORDS_FOLDED | pair.how() | if again { RECORDS_AGAIN } else { 0 },
            0,
            crate::meshrecords::batch_groups(first.sizes.0),
            first.sizes.1,
            1,
            first.sizes.2,
            ring as u32,
            (ring >> 32) as u32,
            ring_bytes.min(u64::from(u32::MAX)) as u32,
            0,
            pair.word,
        ];
        // SAFETY: a live D3D12 buffer resource.
        let dst_gpu = unsafe { dst.GetGPUVirtualAddress() } + at;
        passes.push((src_gpu, run_count.unwrap_or(src_gpu), dst_gpu, constants, n as u32, table));
        i = j;
    }
    record_passes(c, &list.list(), budget, passes);
    list.fullest.add(used);
}

/// Words of the clamp's constants (`b0`): the mesh records' three
/// ([`mesh_records_args`]: groups a part, vertices a draw, parts a record),
/// then the batched records' five ([`mesh_records_batch_args`]: bytes a
/// group, the ring's address and bytes, one spare) and their pair ([`Pair`]).
const CONSTANTS: usize = 15;

/// Bits of the clamp's `has_count`.
const IN_PARTS: u32 = 4;
/// Draws bounded alone ([`bound_alone`]).
const BY_ITSELF: u32 = 4096;
/// Mesh records ([`mesh_records_args`]).
const RECORDS: u32 = 16;
/// With [`RECORDS`]: each part's draw is indexed, `corners` indices a group in one instance.
const RECORDS_INDEXED: u32 = 32;
/// With [`RECORDS`]: batched records ([`mesh_records_batch_args`]).
const RECORDS_BATCHED: u32 = 64;
/// With [`RECORDS_BATCHED`]: the whole batch in one dispatch ([`mesh_batch_clamps`]).
const RECORDS_FOLDED: u32 = 512;
/// With [`RECORDS_BATCHED`]: and the arguments of a second run for what the ring has no room for.
const RECORDS_AGAIN: u32 = 1024;
/// With [`RECORDS_BATCHED`]: the second batch of its pair ([`Pair::second`]).
const SECOND_OF_PAIR: u32 = 2048;
/// The check of a record executed as made ([`record_check`]).
#[cfg(feature = "diagnostics")]
const CHECK: u32 = 8;

/// Why an indirect dispatch of a program with a group base is executed as
/// the title made it, not in parts ([`bounded`]): what keeps its record at
/// or below [`PART`] groups in x at every render size the layer gives (at
/// most 3840x2160: 240 x 136 tiles of 16 pixels), or that nothing read
/// says it can pass them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Bound {
    /// The CPU writes the count and caps it: the batch cull's blocks
    /// (at most 17 and 1,024).
    Cpu = 0,
    /// The writer adds a fixed amount once per group of a dispatch of its
    /// own (the classified gathers, at most 9,180 at 2160p; the
    /// reconstruction, 1,170 at 1080p; the water simulation, 1,024).
    Writer = 1,
    /// The writer adds once per 16x16 tile of the screen (at most 32,640).
    Screen = 2,
    /// No bound is read for it, and nothing read says its record can pass
    /// the limit (it is not one of [`OVER`]); a diagnostics build checks
    /// every such record ([`record_check`]).
    Unread = 3,
}

/// The programs whose indirect dispatches are executed in parts
/// ([`bound_split`]): by their writer's arithmetic the record can pass
/// [`PART`] groups in x at a render size the layer gives. Every program made
/// of the same source, for the player's settings pick between them: the
/// lamps' shadow masks are cleaned up by other programs with traced lamp
/// shadows set on, and by programs of one tile a group instead of two.
/// By hash, in order.
///
/// The final gathers ([`FINAL_GATHER`]) ask for 8 groups a 16x16 tile, 259,200 at a native 2160p
/// render size; the others whose record follows the picture for 4.
const OVER: &[&str] = &[
    "04e36794ef6fdf63", // DenoiseShadowMask: as 0ea6fac38d096770
    "0ea6fac38d096770", // DenoiseShadowMaskLDSPacked: by content
    "0f303afc7d91c03a", // TrailMapBlitBlurCombineFade_indirect: 65,536 at any size
    "0ffd3b911e35e7d0", // TemporalResolve1_Opaque_FrameStatistics: as 34992f2b65a789a5
    "1963cfb471a3cf19", // DenoiseShadowMaskPacked: as 0ea6fac38d096770
    "1990de5f0da40d2e", // FinalGather_1_1_0_0: as 940c2635dc1312f4
    "1a90e86251be0059", // IndirectApplyDiffusionInScattering: 58,320 at 2160p Quality, ~130,000 native
    "1f1fbd86759b3da2", // ProjDecalReduceClassification_Scalarized: 129,600 at 2160p
    "20b29129b7ef19a1", // FinalGather_1_1_1_1: as 940c2635dc1312f4
    "280ca1bc1c661b09", // FinalGather_0_0_0_0: as 940c2635dc1312f4
    "2dc364df5d3278b8", // FinalGather_0_1_1_0: 115,200 at 1440p
    "34992f2b65a789a5", // TemporalResolve1_Alpha: 129,600 at 2160p
    "4e816e1ef600ddcf", // TraceShadowRays_Fullres: as 559d9f0184e15fe3
    "4ffbe3ba14ce55f2", // FinalGather_0_0_0_1: as 940c2635dc1312f4
    "50d8d611c254e5ed", // FinalGather_0_1_0_0: as 940c2635dc1312f4
    "559d9f0184e15fe3", // TraceShadowRays_Checkerboard: by content
    "6547aeeef562cc81", // TemporalResolve1_Opaque: as 34992f2b65a789a5
    "6a6ba6d64dfab671", // FinalGather_0_0_1_1: as 940c2635dc1312f4
    "6f2179fb967ad15a", // FinalGather_0_0_1_0: as 940c2635dc1312f4
    "6f6258015564a908", // FinalGather_1_0_1_0: as 940c2635dc1312f4
    "71883e40620a567a", // TemporalResolve2_Opaque_FrameStatistics: 129,600 at 2160p
    "731a39171b568298", // IndirectApplyDiffusionInScattering_HeatHaze: as 1a90e86251be0059
    "743d27046a4314fb", // FinalGather_1_0_1_1: as 940c2635dc1312f4
    "940c2635dc1312f4", // FinalGather_1_1_1_0: 115,200 at 1440p
    "9a33a94e28209a2f", // TemporalResolve2_Water: as 71883e40620a567a
    "a7ea75e2653e54d1", // DenoiseShadowMaskLDS: as 0ea6fac38d096770
    "b1eb5db361c10621", // DenoiseShadowMaskPoissonDisc: as 0ea6fac38d096770
    "b96880482a17f632", // ProjDecalReduceClassification_Vectorized
    "c07823591d4c66c0", // DenoiseShadowMaskPoissonDiscPacked: as 0ea6fac38d096770
    "c4183d3cbee28e8e", // ProjDecalResolve_Vectorized
    "c940b98b5601d7a8", // FinalGather_1_1_0_1: as 940c2635dc1312f4
    "cad2edef5ecea3ba", // Transmission: 129,600 at 2160p
    "cdaa46da629ca631", // TemporalResolve1_Water: as 34992f2b65a789a5
    "d0e2a82c01b3fdf1", // FinalGather_0_1_0_1: as 940c2635dc1312f4
    "d19c3febe49c9d35", // FinalGather_0_1_1_1: as 940c2635dc1312f4
    "dcfecfae48dceed5", // FinalGather_1_0_0_1: as 940c2635dc1312f4
    "e4a9f58e3acfcf7b", // ProjDecalResolve_Scalarized
    "fbfcd5cf080a1ed0", // FinalGather_1_0_0_0: as 940c2635dc1312f4
];

/// The final gathers of indirect light among [`OVER`], one for each set of the player's settings.
const FINAL_GATHER: &[&str] = &[
    "1990de5f0da40d2e", "20b29129b7ef19a1", "280ca1bc1c661b09", "2dc364df5d3278b8", "4ffbe3ba14ce55f2",
    "50d8d611c254e5ed", "6a6ba6d64dfab671", "6f2179fb967ad15a", "6f6258015564a908", "743d27046a4314fb",
    "940c2635dc1312f4", "c940b98b5601d7a8", "d0e2a82c01b3fdf1", "d19c3febe49c9d35", "dcfecfae48dceed5",
    "fbfcd5cf080a1ed0",
];

/// The programs whose record fits [`PART`] at the usual render sizes and can pass it at larger
/// ones, with the most groups they take for each 16x16 tile of the picture; run in parts only at a
/// size where that passes [`PART`] ([`parts_of`]). By hash, in order.
///
/// - 8: a group for 32 rays, a ray a pixel (the reflections' traces, the probes' rays, the sun
///   shadow's rays at full rate, whose programs take an eighth of the group's number for the tile).
/// - 4: a group for an 8x8 tile of a list (the reflections' passes over their tiles, the blur and
///   history of their denoiser), or the sun shadow's rays at half rate.
/// - 2: the sun shadow's rays at a quarter, and those of distant shadows.
const WIDE: &[(&str, u64)] = &[
    ("03e3e26783a5799b", 4), // RayBudgeting_Cull_RayBinning
    ("049459e0c78e0d50", 4), // RayPrePass_Water
    ("0873f80dd84a3c5c", 8), // RaytraceShadows_Mixed
    ("08e50a381bf0a55d", 8), // RaytraceVBuffer_RayBinning_ShaderBinning_Shared
    ("09a73f5bcb3ee2e8", 4), // RayBudgeting_Fill
    ("0fa0a1fcb90a8d21", 8), // RaytraceVBuffer_ShaderBinning
    ("11276d0c8bbe180a", 4), // RayPrePass_Water_SSR
    ("1250dc0656b3c091", 8), // RTShadowTrace32TemporalHQ_Tiled
    ("22f3f0f74693bff9", 2), // RTShadowTrace32TemporalHQ_OneOver4RPP_TiledFarOnly
    ("2d16a9b30ad8b6bb", 4), // BilateralBlurAndUpdateHistory
    ("306e8053bb5c7b83", 8), // ScreenProbes_TraceRays_RayBinning_BVH_Shared_ShaderBinning_WithFar
    ("381ef16494cc782d", 8), // RaytraceVBuffer_ShaderBinning_WithFar
    ("3adb6fc86da11a5b", 8), // ScreenProbes_TraceRays_RayBinning_BVH_Shared_ShaderBinning
    ("41d9434155880e8a", 8), // RaytraceVBuffer_RayBinning_ShaderBinning_Mixed
    ("51ada146938b49a2", 8), // RaytraceShadows_Shared
    ("534b3645dd344ab2", 8), // RTShadowTrace32HQ_TiledFarOnly
    ("693d1d787d4a22eb", 2), // RTShadowTrace32TemporalHQ_OneOver4RPP_Tiled
    ("697f2629f7dc5be0", 8), // RaytraceVBuffer_Voxels_RayBinning
    ("6d7fe7745ab9c6d8", 8), // RaytraceVBuffer_RayBinning_ShaderBinning_Mixed_WithFar
    ("6fad2980c2774c90", 4), // UpdateHistory
    ("7168dd781ca7efb9", 4), // RayPrePass_Opaque_SSR
    ("813783478ebb80e6", 8), // RTShadowTrace32TemporalHQ_TiledFarOnly
    ("8673201660135e58", 4), // DeferredFallbacksWater_SkyProbe
    ("88def822f75bd744", 4), // RayBudgeting_Cull
    ("8e5d070d8d4793ea", 8), // RaytraceVBuffer_RayBinning_ShaderBinning_Shared_WithFar
    ("9ac4b1d124bf5473", 8), // ScreenProbes_TraceRays_RayBinning_BVH_Mixed_ShaderBinning
    ("a1b20bc47e3c9597", 2), // RTDistantShadowTrace32_Tiled
    ("a41f0b553a07e79d", 4), // RTShadowTrace32TemporalHQ_OneOver2RPP_TiledFarOnly
    ("b7953a05b189dfc1", 4), // DeferredFallbacksAlpha_SkyProbe
    ("d2b169b82f67ec5b", 4), // RayPrePass_Alpha
    ("dce085c07b9414b6", 4), // BilateralBlur
    ("dd411d22d78b3625", 4), // GenerateRayBins
    ("e8c962358d862e3f", 2), // RTDistantShadowTraceLeakPlug32_Tiled
    ("edb8e66237fc38e6", 4), // RayPrePass_Alpha_SSR
    ("f22a76fcb967ee59", 8), // ScreenProbes_TraceRays_RayBinning_BVH_Mixed_ShaderBinning_WithFar
    ("fb515ca95d694c18", 8), // RTShadowTrace32HQ_Tiled
    ("fd8393c7f4e0e3da", 4), // RayPrePass_Opaque
    ("ffd9788ba9fec033", 4), // RTShadowTrace32TemporalHQ_OneOver2RPP_Tiled
];

/// The programs whose record's bound is read ([`Bound`]), by hash, in
/// order.
const BOUNDED: &[(&str, Bound)] = &[
    ("0184869d6e47e5fa", Bound::Writer), // Gather_Classified_8
    ("037ba4fa5aecbf89", Bound::Writer), // Gather_Classified_15
    ("06796b9a23b4a7b1", Bound::Writer), // GatherRaymarchedLocalLightsClassified13
    ("0a4eca09cad151c0", Bound::Writer), // Gather_Classified_31
    ("0d6e8ac93ccea91b", Bound::Writer), // GatherRaymarchedLocalLightsClassified6
    ("13f18b271bfdaca6", Bound::Writer), // GatherRaymarchedLocalLightsClassified28
    ("1ac5f63486c4698b", Bound::Writer), // GatherRaymarchedLocalLightsClassified30
    ("20ab5ea44cad8dca", Bound::Writer), // GatherRaymarchedLocalLightsClassified3
    ("26cf79a814c4a7c8", Bound::Writer), // Gather_Classified_25
    ("2854b7f2e22168ed", Bound::Screen), // NearPlaneTileClassificationSingleRender_UseEarlyOut
    ("2862e80ae0bfbd1f", Bound::Writer), // Gather_Classified_5
    ("2d1a812e23c2b70f", Bound::Writer), // GatherRaymarchedLocalLightsClassified11
    ("2dc1a06791036e46", Bound::Writer), // GatherRaymarchedLocalLightsClassified8
    ("374e035a642e7955", Bound::Screen), // NearPlaneTileClassificationSingleRender_BoundsCheck_UseEarlyOut
    ("38c735dff962d023", Bound::Writer), // Sweep
    ("3b471c122be79b3e", Bound::Cpu), // BatchCullMeshlets
    ("481d8caa494c661c", Bound::Writer), // Gather_Classified_22
    ("4a88a9732b2f30c4", Bound::Writer), // GatherRaymarchedLocalLightsClassified10
    ("4c97c2ac777ebc3c", Bound::Writer), // GatherRaymarchedLocalLightsClassified5
    ("4c9cd93d98b9347f", Bound::Writer), // GatherRaymarchedLocalLightsClassified15
    ("4fed4bf6248dbea2", Bound::Writer), // GatherRaymarchedLocalLightsClassified29
    ("542917a7b1af4dcd", Bound::Writer), // GatherRaymarchedLocalLightsClassified21
    ("5b919f378a79b1a1", Bound::Writer), // GatherRaymarchedLocalLightsClassified19
    ("5d31643ffcd84085", Bound::Writer), // Gather_Classified_27
    ("5d6ccbb896943e8f", Bound::Screen), // NearPlaneTileClassificationSingleRender
    ("5e197ce95da2d6ad", Bound::Writer), // GatherRaymarchedLocalLightsClassified22
    ("63381c3250b287fa", Bound::Screen), // SpatialFilter_Std
    ("6697dff15287e544", Bound::Writer), // GatherRaymarchedLocalLightsClassified16
    ("6f47c21364591991", Bound::Screen), // NearPlaneTileClassificationSingleRender_BoundsCheck
    ("7398df71d31fc190", Bound::Writer), // GatherRaymarchedLocalLightsClassified4
    ("756fa3f4e4b4e935", Bound::Writer), // Gather_Classified_29
    ("764ca63daec9c616", Bound::Cpu), // BatchCullMeshlets_ParaboloidShadows
    ("776d835da5ffa646", Bound::Writer), // Gather_Classified_18
    ("782e8e19cfa21ce1", Bound::Writer), // GatherRaymarchedLocalLightsClassified12
    ("7a071f906f98311b", Bound::Writer), // GatherRaymarchedLocalLightsClassified20
    ("7c1419b5888b6d38", Bound::Writer), // Gather_Classified_4
    ("7cd148448c6f5f5e", Bound::Screen), // ClearTileSingleRender
    ("84eafa50504bc9ef", Bound::Writer), // Gather_Classified_16
    ("85f8e9aba7fde2a6", Bound::Writer), // Gather_Classified_20
    ("87df99711607dd60", Bound::Writer), // Gather_Classified_19
    ("8a7b68076089f7a8", Bound::Writer), // Gather_Classified_17
    ("8bbcbda6008eaa37", Bound::Writer), // Gather_Classified_2
    ("8d0899ce5fcf72a7", Bound::Writer), // GatherRaymarchedLocalLightsClassified9
    ("90f66a7ce8cd6085", Bound::Writer), // Gather_Classified_7
    ("9146291b38ea9ce1", Bound::Cpu), // BatchCullInitArgs
    ("915ed81ea580a276", Bound::Writer), // Gather_Classified_3
    ("919bafe017d59512", Bound::Writer), // Gather_Classified_11
    ("95233550c259a69e", Bound::Writer), // GatherRaymarchedLocalLightsClassified31
    ("962a7cfc5520cf4f", Bound::Writer), // GatherRaymarchedLocalLightsClassified7
    ("982f3cccd5c04294", Bound::Writer), // ReconstructRaymarchClassifiedNoAlpha
    ("9c15f00bc28065f6", Bound::Writer), // GatherRaymarchedLocalLightsClassified0
    ("9c6637ef8c1f1d96", Bound::Writer), // Gather_Classified_13
    ("a76402b7158613cf", Bound::Writer), // Gather_Classified_23
    ("a9983f75e1e974a1", Bound::Writer), // GatherRaymarchedLocalLightsClassified14
    ("aa1b3f9d32f16240", Bound::Screen), // FillTileSingleRender
    ("ab8bd5a9904baf76", Bound::Writer), // GatherRaymarchedLocalLightsClassified2
    ("b3077d23eaff71b8", Bound::Writer), // Gather_Classified_14
    ("b461734931c923ed", Bound::Writer), // GatherRaymarchedLocalLightsClassified18
    ("b4939788e50c1ed7", Bound::Writer), // Gather_Classified_12
    ("b90ad53ea8b086b0", Bound::Writer), // GatherRaymarchedLocalLightsClassified26
    ("bba90b2f0ff2eada", Bound::Writer), // Gather_Classified_9
    ("bc6ca78d5425c179", Bound::Writer), // Gather_Classified_1
    ("c33149466b5352ed", Bound::Writer), // Gather_Classified_28
    ("c5c4a7e31b5aa399", Bound::Writer), // GatherRaymarchedLocalLightsClassified27
    ("c7feccae4e01e454", Bound::Writer), // Gather_Classified_0
    ("ce30cb330ef34306", Bound::Writer), // Gather_Classified_10
    ("d1934235b4c1a802", Bound::Writer), // GatherRaymarchedLocalLightsClassified17
    ("d6328cc01ebc6026", Bound::Screen), // FillTileSingleRender_BoundsCheck
    ("d650520811a54b13", Bound::Screen), // ClearTileSingleRender_BoundsCheck
    ("d9978c76c746d809", Bound::Writer), // ReconstructRaymarchClassifiedFull
    ("dafaedf3b3cf3c09", Bound::Writer), // GatherRaymarchedLocalLightsClassified1
    ("db18772fff8e2c62", Bound::Writer), // Gather_Classified_21
    ("dd1a1a8167ae636e", Bound::Writer), // Gather_Classified_24
    ("df3aef23e6df0b24", Bound::Writer), // Gather_Classified_6
    ("e1efefa86dc88889", Bound::Writer), // ComputeTimestep
    ("e5008781a83e9e6d", Bound::Writer), // Gather_Classified_26
    ("e510f34f4e2abadb", Bound::Writer), // GatherRaymarchedLocalLightsClassified23
    ("e71c92f2a86c8760", Bound::Writer), // GatherRaymarchedLocalLightsClassified24
    ("e8dae012dd07a9ba", Bound::Cpu), // BatchCullMeshlets_ParaboloidShadows_Prev
    ("ede59e0c382bd4d9", Bound::Writer), // Gather_Classified_30
    ("fb251bdc3c450bd3", Bound::Writer), // GatherRaymarchedLocalLightsClassified25
    ("fc5e66f8f873d3bb", Bound::Cpu), // BatchCullMeshlets_Prev
    ("ff6fdf23ce0b9048", Bound::Screen), // SpatialFilter
];

/// Whether an indirect dispatch of program `hash` is executed as the title
/// made it, and why: every program but those of [`OVER`] (those of [`WIDE`] at a size they fit).
pub(crate) fn bounded(hash: &str) -> Option<Bound> {
    if OVER.binary_search(&hash).is_ok() {
        return None;
    }
    Some(BOUNDED.binary_search_by(|(h, _)| (*h).cmp(hash)).map_or(Bound::Unread, |i| BOUNDED[i].1))
}

/// Diagnostics: in `list`, before the execution of the record at `src` of a
/// program [`bounded`] exempts, one group of the clamp's pipeline that reads
/// the record and notes in the list's budget words whether a dimension
/// passes [`PART`] (word 7) and the largest x (word 8). It writes no record
/// and charges no budget: no barrier after it. The title's barrier that
/// orders the clamp's read of a record (`crate::barriers` `Read::widen`)
/// orders it. Replaces the list's compute root signature and pipeline
/// (callers bind theirs after). False, with nothing recorded, if the
/// record or the clamp is not there.
#[cfg(feature = "diagnostics")]
pub(crate) fn record_check(list: &HostList, (src, src_offset): (&ID3D12Resource, u64), tag: u32) -> bool {
    let Some(bytes) = validate_layout((2, 12, 1), src_offset, None) else { return false };
    let (Some(c), Some(budget)) = (clamp(), list.budget()) else { return false };
    // SAFETY: a live D3D12 buffer resource.
    let base = unsafe { src.GetGPUVirtualAddress() };
    let (src_gpu, args_offset) = match src_offset.checked_add(bytes).filter(|&end| end <= u64::from(u32::MAX)) {
        Some(_) => (base, src_offset as u32),
        None => (base + src_offset, 0),
    };
    if !src_gpu.is_multiple_of(4) || !budget.is_multiple_of(4) {
        return false;
    }
    list.note_op(|| "check (ours, the group counts of a record executed as made by its count's bound)".to_owned());
    let constants = [2u32, 12, 1, args_offset, CHECK, tag, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    // SAFETY: an open list; our root signature and pipeline; the record's
    // buffer and the list's budget words, live. Nothing is written but the
    // budget's words 7 and 8, by atomics.
    unsafe {
        let l = &list.list();
        l.SetComputeRootSignature(&c.root);
        l.SetPipelineState(&c.pso);
        l.SetComputeRootUnorderedAccessView(4, budget);
        l.SetComputeRootUnorderedAccessView(5, alloc_gpu().unwrap_or(budget));
        l.SetComputeRoot32BitConstants(0, CONSTANTS as u32, constants.as_ptr().cast(), 0);
        l.SetComputeRootShaderResourceView(1, src_gpu);
        l.SetComputeRootShaderResourceView(2, src_gpu);
        // Not written in the check mode.
        l.SetComputeRootUnorderedAccessView(3, budget);
        l.SetComputeRootShaderResourceView(6, src_gpu);
        l.Dispatch(1, 1, 1);
    }
    true
}

/// Diagnostics, from the budget words of a list's last run (word 7: exempt
/// records that asked more than [`PART`] groups in a dimension; word 8: the
/// largest x one asked; word 9: the tag of a program one of them was of,
/// its hash's first eight digits), since the last report.
#[cfg(feature = "diagnostics")]
pub(crate) static EXEMPT_ASKED: [std::sync::atomic::AtomicU64; 3] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 3];

/// The clamp into `list`'s scratch buffer `dst` from `at` bytes on, a place
/// no earlier clamp of the recording wrote (`HostList::indirect_slot`):
/// the scratch stays common, nothing orders the clamp's write after earlier
/// work (the title's barrier, widened, orders the record it reads), and one
/// global barrier orders it before the fetch.
#[allow(clippy::too_many_arguments)]
fn clamp_into_at(
    list: &HostList,
    c: &Clamp,
    (dst, at): (&ID3D12Resource, u64),
    budget: u64,
    src: (&ID3D12Resource, u64),
    count: Option<(&ID3D12Resource, u64)>,
    spec: (u32, u32, u32),
    how: u32,
    records_words: [u32; 9],
) -> bool {
    let recorded = record_clamp_at(c, &list.list(), (dst, at), budget, src, count, spec, how, records_words);
    if recorded {
        crate::barriers::wait(list, crate::barriers::Wait::ClampAfter);
    }
    recorded
}

/// Records the clamp, the records written from `dst_at` bytes into `dst`,
/// with no barrier and no transition ([`record_passes`]). `how`:
/// [`IN_PARTS`], one dispatch in parts ([`bound_split`]); 0, not. False,
/// with nothing recorded, if the layout or the addresses do not fit the
/// clamp.
#[allow(clippy::too_many_arguments)]
fn record_clamp_at(
    c: &Clamp,
    l: &ID3D12GraphicsCommandList,
    (dst, dst_at): (&ID3D12Resource, u64),
    budget: u64,
    (src, src_offset): (&ID3D12Resource, u64),
    count: Option<(&ID3D12Resource, u64)>,
    (kind, stride, records): (u32, u32, u32),
    how: u32,
    records_words: [u32; 9],
) -> bool {
    let Some(bytes) = validate_layout(
        (kind, stride, records),
        src_offset,
        count.map(|(_, off)| off),
    ) else {
        return false;
    };
    crate::meshsteps::lap(crate::meshsteps::Step::F_A_VALIDATE);
    // SAFETY: live D3D12 buffer resources.
    let (src_base, dst_gpu) = unsafe { (src.GetGPUVirtualAddress(), dst.GetGPUVirtualAddress() + dst_at) };
    if !src_base.is_multiple_of(4) || !dst_gpu.is_multiple_of(4) || !budget.is_multiple_of(4) {
        return false;
    }
    let (src_gpu, args_offset) = match src_offset
        .checked_add(bytes)
        .filter(|&end| end <= u64::from(u32::MAX))
    {
        Some(_) => (src_base, src_offset as u32),
        None => {
            let Some(rebased) = src_base.checked_add(src_offset) else {
                return false;
            };
            (rebased, 0)
        }
    };
    let (count_gpu, has_count, count_offset) = match count {
        Some((buf, off)) => {
            // SAFETY: a live D3D12 buffer resource.
            let base = unsafe { buf.GetGPUVirtualAddress() };
            if !base.is_multiple_of(4) {
                return false;
            }
            match off.checked_add(4).filter(|&end| end <= u64::from(u32::MAX)) {
                Some(_) => (base, 1u32, off as u32),
                None => {
                    let Some(rebased) = base.checked_add(off) else {
                        return false;
                    };
                    (rebased, 1u32, 0u32)
                }
            }
        }
        None => (src_gpu, 0u32, 0u32),
    };
    let [per_part, corners, parts, rb, ring_lo, ring_hi, ring_bytes, spare, pair] = records_words;
    let constants = [
        kind,
        stride,
        records,
        args_offset,
        has_count | how,
        count_offset,
        per_part,
        corners,
        parts,
        rb,
        ring_lo,
        ring_hi,
        ring_bytes,
        spare,
        pair,
    ];
    record_passes(c, l, budget, &[(src_gpu, count_gpu, dst_gpu, constants, records, src_gpu)]);
    true
}

/// One pass of the clamp: the source, count (or table) and destination
/// GPU addresses, its constants, and its records.
/// The last address is the fold table (unused when not folded).
type Pass = (u64, u64, u64, [u32; CONSTANTS], u32, u64);

/// Records `passes` into `l`, the passes alone (the caller orders them,
/// [`clamp_into_at`]).
fn record_passes(c: &Clamp, l: &ID3D12GraphicsCommandList, budget: u64, passes: &[Pass]) {
    crate::meshsteps::lap(crate::meshsteps::Step::F_A_PREP);
    // Diagnostics: counted.
    #[cfg(feature = "diagnostics")]
    crate::copystat::add(crate::copystat::C::IndirectBounded, 1);
    // SAFETY: an open list; our root signature and pipeline; live source,
    // count, scratch destination, and budget buffers. `src` and `count` stay
    // in `COMMON` / `GENERIC_READ` via implicit buffer promotion, and the
    // scratch destination stays `COMMON`, as the host copies do.
    unsafe {
        let mut bound = false;
        for &(src_gpu, count_gpu, dst_gpu, constants, records, fold_gpu) in passes {
            if records == 0 {
                continue;
            }
            if crate::meshsteps::active() {
                crate::meshsteps::clamp_pass([budget, alloc_gpu().unwrap_or(budget), src_gpu, count_gpu, dst_gpu], &constants);
            }
            if !bound {
                l.SetComputeRootSignature(&c.root);
                l.SetPipelineState(&c.pso);
                l.SetComputeRootUnorderedAccessView(4, budget);
                l.SetComputeRootUnorderedAccessView(5, alloc_gpu().unwrap_or(budget));
                bound = true;
                crate::meshsteps::lap(crate::meshsteps::Step::F_A_STATE);
            }
            l.SetComputeRoot32BitConstants(0, CONSTANTS as u32, constants.as_ptr().cast(), 0);
            l.SetComputeRootShaderResourceView(1, src_gpu);
            l.SetComputeRootShaderResourceView(2, count_gpu);
            l.SetComputeRootUnorderedAccessView(3, dst_gpu);
            l.SetComputeRootShaderResourceView(6, fold_gpu);
            crate::meshsteps::lap(crate::meshsteps::Step::F_A_CONSTS);
            l.Dispatch(records.div_ceil(64), 1, 1);
            crate::meshsteps::lap(crate::meshsteps::Step::F_A_DISPATCH);
        }
    }
}

/// For a measurement: what a work of the skin's list has recorded before it, on `device`. The record lies in the
/// first buffer, its bounded copy goes to the second at the byte given, the kept words to the third.
#[cfg(test)]
pub(crate) fn guard_on(device: &ID3D12Device) -> impl Fn(&ID3D12GraphicsCommandList, &ID3D12Resource, (&ID3D12Resource, u64), &ID3D12Resource) {
    let c = make_for(device).expect("the clamp");
    move |l, src, (dst, at), kept| {
        copy_record(l, (kept, 1 << 16), (src, 0), 4, None);
        // SAFETY: a plain query of a live buffer.
        let budget = unsafe { dst.GetGPUVirtualAddress() } + (1 << 15);
        assert!(record_clamp_at(&c, l, (dst, at), budget, (src, 0), None, (0, 16, 1), BY_ITSELF, [4, 0, 0, 0, 0, 0, 0, 0, 0]));
        crate::barriers::wait_on(&l.cast().expect("a list"), crate::barriers::Wait::ClampAfter);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lists are binary searched, so they must be sorted, and a program
    /// of both would be run as made.
    #[test]
    fn over_and_bounded_are_sorted_and_apart() {
        assert!(OVER.windows(2).all(|w| w[0] < w[1]), "OVER is not sorted");
        assert!(BOUNDED.windows(2).all(|w| w[0].0 < w[1].0), "BOUNDED is not sorted");
        for hash in OVER {
            assert!(BOUNDED.binary_search_by(|(h, _)| (*h).cmp(hash)).is_err(), "{hash} in both");
            assert_eq!(bounded(hash), None, "{hash}");
        }
        assert!(WIDE.windows(2).all(|w| w[0].0 < w[1].0), "WIDE is not sorted");
        assert!(WIDE.iter().all(|(hash, _)| OVER.binary_search(hash).is_err()), "a program of WIDE is in OVER");
        assert!(FINAL_GATHER.iter().all(|hash| OVER.binary_search(hash).is_ok()), "a final gather not in OVER");
    }

    /// What cleans up and traces the shadow masks is one of several
    /// programs, by the player's settings, over the same records.
    #[test]
    fn each_settings_programs_run_in_parts() {
        let masks = [
            "0ea6fac38d096770", "a7ea75e2653e54d1", "1963cfb471a3cf19", "04e36794ef6fdf63", "b1eb5db361c10621",
            "c07823591d4c66c0", "559d9f0184e15fe3", "4e816e1ef600ddcf",
        ];
        for hash in masks {
            assert_eq!(bounded(hash), None, "{hash}");
        }
    }

    /// The trail map asks for 65,536 groups in x at any size, the two
    /// in-scattering diffusion passes for more than [`PART`] at a native
    /// 2160p render size: run in parts.
    #[test]
    fn trail_map_and_in_scattering_run_in_parts() {
        for hash in ["0f303afc7d91c03a", "1a90e86251be0059", "731a39171b568298"] {
            assert_eq!(bounded(hash), None, "{hash}");
        }
        assert_eq!(bounded("2dc364df5d3278b8"), None);
        assert_eq!(bounded("ff6fdf23ce0b9048"), Some(Bound::Screen));
        assert_eq!(bounded("0000000000000000"), Some(Bound::Unread));
    }

    /// The clamp is compiled at run time, so check it here.
    #[test]
    fn the_clamp_compiles() {
        let (mut code, mut errors): (Option<ID3DBlob>, Option<ID3DBlob>) = (None, None);
        // SAFETY: the source and names live through the call; the out pointers are ours.
        let r = unsafe {
            D3DCompile(SOURCE.as_ptr().cast(), SOURCE.len(), s!("clamp"), None, None, s!("main"), s!("cs_5_1"), 0, 0, &mut code, Some(&mut errors))
        };
        if r.is_err() {
            // SAFETY: the blob's own bytes.
            let text = errors.map(|e| unsafe {
                String::from_utf8_lossy(std::slice::from_raw_parts(e.GetBufferPointer().cast::<u8>(), e.GetBufferSize())).into_owned()
            });
            panic!("the clamp does not compile: {text:?}");
        }
        assert!(code.is_some());
    }

    /// A batch's clamp run on `device`: records asking for `groups` groups of
    /// `rb` bytes, in a ring of `end`. Each record's place and
    /// groups, then budget words 10 (left out) and 11 (asked for).
    fn batch_on(device: &ID3D12Device, groups: &[u32], rb: u32, end: u32) -> (Vec<(u32, u32)>, u32, u32) {
        let (places, budget) = batches_of(device, groups, &[groups.len()], rb, end, false, true, &[7]);
        (places.iter().map(|p| (p.0, p.1)).collect(), budget[10], budget[11])
    }

    /// The clamps of batches of `sizes` records, one after the other, each from where the one
    /// before ended: each record's place, groups, and (with `again`) groups of its second run;
    /// then the budget words.
    fn batches_of(
        device: &ID3D12Device,
        groups: &[u32],
        sizes: &[usize],
        rb: u32,
        end: u32,
        again: bool,
        ordered: bool,
        pairs: &[u32],
    ) -> (Vec<(u32, u32, u32)>, Vec<u32>) {
        use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
        use windows::core::Interface;
        let n = groups.len();
        let buffer = |kind: D3D12_HEAP_TYPE, bytes: usize| -> ID3D12Resource {
            let (flags, state) = match kind {
                D3D12_HEAP_TYPE_DEFAULT => (D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON),
                D3D12_HEAP_TYPE_UPLOAD => (D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ),
                _ => (D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST),
            };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: bytes as u64,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: flags,
                ..Default::default()
            };
            let mut made = None;
            let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
            // SAFETY: plain creation of a buffer.
            unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made) }.expect("a buffer");
            made.expect("a buffer")
        };
        // The records' arguments, then the folded table.
        let mut words: Vec<u32> = groups.iter().flat_map(|&g| [g, 1, 1]).collect();
        let table_at = words.len() * 4;
        for k in 0..n as u32 {
            words.extend([k * 12, 0, 0, k, end / rb, 3, rb, 3]);
        }
        let (dst_bytes, alloc_bytes) = (2 * n * BATCH_RECORD_BYTES as usize, PLACE_BYTES as usize);
        let given = buffer(D3D12_HEAP_TYPE_UPLOAD, words.len() * 4);
        let [dst, budget, alloc] = [dst_bytes, 256, alloc_bytes].map(|b| buffer(D3D12_HEAP_TYPE_DEFAULT, b));
        let back = buffer(D3D12_HEAP_TYPE_READBACK, dst_bytes + 256);
        // SAFETY: plain D3D12 calls on objects made here, which live until the queue is done.
        unsafe {
            let mut to = std::ptr::null_mut();
            given.Map(0, None, Some(&mut to)).expect("mapped");
            std::ptr::copy_nonoverlapping(words.as_ptr(), to.cast(), words.len());
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).expect("a queue");
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
            let l: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).expect("a list");
            let c = make_for(device).expect("the clamp");
            let at = given.GetGPUVirtualAddress();
            l.SetComputeRootSignature(&c.root);
            l.SetPipelineState(&c.pso);
            for (param, gpu) in [(1, at), (2, at)] {
                l.SetComputeRootShaderResourceView(param, gpu);
            }
            for (param, buffer) in [(4, &budget), (5, &alloc)] {
                l.SetComputeRootUnorderedAccessView(param, buffer.GetGPUVirtualAddress());
            }
            let uav = D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() };
            let mut from = 0usize;
            for (batch, &size) in sizes.iter().enumerate() {
                l.SetComputeRootShaderResourceView(6, at + (table_at + from * FOLD_WORDS * 4) as u64);
                l.SetComputeRootUnorderedAccessView(3, dst.GetGPUVirtualAddress() + 2 * from as u64 * BATCH_RECORD_BYTES);
                let how = RECORDS
                    | RECORDS_BATCHED
                    | RECORDS_FOLDED
                    | if again { RECORDS_AGAIN } else { 0 }
                    | if batch % 2 == 1 { SECOND_OF_PAIR } else { 0 };
                let pair = Pair::numbered(pairs[batch / 2]).word;
                let all = [10, 12, size as u32, 0, how, 0, end / rb, 3, 1, rb, 0, 0, end, 0, pair];
                l.SetComputeRoot32BitConstants(0, CONSTANTS as u32, all.as_ptr().cast(), 0);
                l.Dispatch(size.div_ceil(64) as u32, 1, 1);
                if ordered {
                    l.ResourceBarrier(std::slice::from_ref(&uav));
                }
                from += size;
            }
            for (from, at, bytes) in [(&dst, 0, dst_bytes), (&budget, dst_bytes, 256)] {
                l.ResourceBarrier(&[crate::host::transition(from, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                l.CopyBufferRegion(&back, at as u64, from, 0, bytes as u64);
            }
            l.Close().expect("closed");
            queue.ExecuteCommandLists(&[Some(l.cast().expect("a list"))]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
            queue.Signal(&fence, 1).expect("signalled");
            fence.SetEventOnCompletion(1, windows::Win32::Foundation::HANDLE::default()).expect("done");
            let mut from = std::ptr::null_mut();
            back.Map(0, None, Some(&mut from)).expect("mapped");
            let read = std::slice::from_raw_parts(from.cast::<u32>(), (dst_bytes + 256) / 4);
            let mut places = Vec::new();
            let mut from = 0usize;
            for &size in sizes {
                for k in 0..size {
                    let [own, second] = [k, size + k].map(|k| &read[(2 * from + k) * 12..][..12]);
                    for w in [own, second] {
                        assert_eq!((w[0], w[2]), (w[5], w[8]), "record {k}: its draw is not its dispatch's");
                    }
                    assert_eq!(second[0], 0, "record {k}: its second run is not at the ring's start");
                    places.push((own[0], own[2], second[2]));
                }
                from += size;
            }
            (places, read[dst_bytes / 4..].to_vec())
        }
    }

    /// With `again`, what the ring has no room for has its groups in the second run, and nothing
    /// else has; it is told apart from what is not drawn at all.
    fn second_runs_on(device: &ID3D12Device) {
        let (rb, mib) = (1000u32, 1u32 << 20);
        let many: Vec<u32> = (0..128).map(|k| k * 7 % 40).collect();
        let mut one_large = many[..60].to_vec();
        one_large[9] = 1040;
        for groups in [&many, &one_large, &vec![3; 70]] {
            let (places, budget) = batches_of(device, groups, &[groups.len()], rb, mib, true, true, &[0]);
            assert!(places.iter().zip(groups).all(|(p, &g)| p.1 + p.2 == g && (p.1 == 0 || p.2 == 0)));
            let second = places.iter().filter(|p| p.2 > 0).count();
            assert_eq!((budget[3] as usize, budget[10]), (second, 0));
            assert_eq!(second > 0, groups.len() != 70);
        }
    }

    /// The second batch of a pair takes what the first left, more than a half or less, and
    /// touches nothing of the first's.
    fn pairs_share_on(device: &ID3D12Device) {
        let (rb, mib) = (1024u32, 1u32 << 20);
        // (of 1,024 KiB: 700 and 300 fit, and 300 and 700; 700 and 400 do not)
        // (and a batch that asks for more than a half, as on the boat: 118 of 2 x 96 MB, here 630 of 1,024)
        for (sizes, lost, ordered) in [([700u32, 300], 0), ([300, 700], 0), ([700, 400], 1), ([630, 390], 0), ([390, 630], 0), ([630, 400], 1)]
            .into_iter()
            .flat_map(|(sizes, lost)| [(sizes, lost, false), (sizes, lost, true)])
        {
            let groups: Vec<u32> = sizes.iter().flat_map(|&s| [s / 10; 10]).collect();
            let (places, budget) = batches_of(device, &groups, &[10, 10], rb, mib, false, ordered, &[9]);
            let mut taken: Vec<(u32, u32)> = places.iter().filter(|p| p.1 > 0).map(|p| (p.0, p.0 + p.1 * rb)).collect();
            taken.sort_unstable();
            assert!(taken.windows(2).all(|w| w[0].1 <= w[1].0) && taken.iter().all(|t| t.1 <= mib), "{sizes:?}");
            assert_eq!(budget[10] > 0, lost > 0, "{sizes:?}");
            // What one batch asked for, not the pair.
            assert_eq!(budget[11] << 8, sizes[0].max(sizes[1]) * rb, "{sizes:?}");
        }
    }

    /// A pair starts at the ring's start again and its records do not overlap, also for batches of
    /// more than one group of threads: with no barrier in the list while each has a counter of its
    /// own, and on a counter that other pairs left their words in. What a batch asked for is its own.
    fn pairs_start_again_on(device: &ID3D12Device) {
        let (rb, mib) = (1024u32, 1u32 << 20);
        let sizes = [100usize, 20, 128, 128, 7, 65, 64, 1];
        let groups: Vec<u32> = (0..sizes.iter().sum::<usize>() as u32).map(|k| k * 7 % 6).collect();
        let round = PAIR_COUNTERS;
        for k in 0..20 {
            let (pairs, ordered) =
                if k % 2 == 0 { ([k, k + 1, k + 2, k + 3], false) } else { ([k, k + round, k + 254 * round, k + 255 * round], true) };
            let (places, budget) = batches_of(device, &groups, &sizes, rb, mib, false, ordered, &pairs);
            let (mut from, mut most) = (0, 0);
            for (pair, two) in sizes.chunks(2).enumerate() {
                let n = two[0] + two[1];
                let own = from..from + n;
                assert!(own.clone().all(|k| places[k].1 == groups[k]), "pair {pair}: a record without its room");
                let mut taken: Vec<(u32, u32)> =
                    places[own].iter().filter(|p| p.1 > 0).map(|p| (p.0, p.0 + p.1 * rb)).collect();
                taken.sort_unstable();
                assert_eq!(taken[0].0, 0, "pair {pair}: not at the ring's start");
                assert!(taken.windows(2).all(|w| w[0].1 == w[1].0), "pair {pair}: records overlap, or leave a gap");
                let asked = [from..from + two[0], from + two[0]..from + n].map(|r| groups[r].iter().sum::<u32>() * rb);
                most = most.max(asked[0]).max(asked[1]);
                from += n;
            }
            assert_eq!((budget[10], budget[11] << 8), (0, most));
        }
    }

    /// Pairs near each other have other counters, one that takes a counter over has another tag, no
    /// tag is 0 (what the words start with), and the clamp reads them where they are.
    /// Whatever the number of pairs a frame, a pair whose clamp does not wait has places that no pair
    /// of its frame or the one before has. In play all go so, with batches of one or two none past
    /// the places there are.
    #[test]
    fn places_still_in_use_are_not_written_before_the_wait() {
        for a_frame in [1u32, 60, 440, 512, 513, 1_000, 1_750, 3_500] {
            let mut handed = Handed::new();
            let mut early = 0;
            // (the numbers go round their 32 bits on the way)
            let start = u32::MAX - 5 * a_frame;
            for k in 0..20 * a_frame {
                let (n, frame) = (start.wrapping_add(k), 7 + u64::from(k / a_frame));
                if handed.free(n, frame) {
                    early += 1;
                    let before = k.checked_sub(OWN_PAIRS as u32).map(|b| b / a_frame);
                    assert!(before.is_none_or(|b| b + 1 < k / a_frame), "{a_frame} a frame: pair {k} has the places of frame {before:?}");
                }
            }
            assert_eq!(early == 20 * a_frame, a_frame <= 512, "{a_frame} a frame: {early}");
        }
        // Frames that made none, and none that ends.
        let mut handed = Handed::new();
        assert!(handed.free(5_000, 3) && handed.free(5_001, 9));
        assert!((5_002..5_001 + OWN_PAIRS as u32).all(|n| handed.free(n, 9)));
        assert!(!handed.free(5_001 + OWN_PAIRS as u32, 9) && !handed.free(9_000, 10));
        assert!(handed.free(9_001, 11));
    }

    /// The pairs' own places: apart from one another, from the halves' and from the counters, inside
    /// the buffer, and the same again only after [`OWN_PAIRS`].
    #[test]
    fn the_places_of_pairs_are_apart() {
        let mut taken = std::collections::HashSet::new();
        for n in 0..OWN_PAIRS as u32 {
            for second in [false, true] {
                let from = Pair { second, ..Pair::numbered(n) }.own_places();
                for k in from..from + MOST_OWN {
                    assert!(taken.insert(k) && place_index(k) == k, "{n}");
                    assert!(PLACES as usize + k >= COUNTERS_AT + COUNTER_WORDS * PAIR_COUNTERS as usize, "{n}");
                    assert!((PLACES as usize + k + 1) * 4 <= place_bytes() as usize, "{n}");
                }
            }
            assert_eq!(Pair::numbered(n).own_places(), Pair::numbered(n + OWN_PAIRS as u32).own_places());
        }
        // One past them all is no place of another pair's.
        assert_eq!(place_index(OWN_FROM + own_words()), PLACE_WORDS - 1);
        assert_eq!(place_index(7), 7);
    }

    #[test]
    fn a_pair_never_reads_the_words_of_the_one_before() {
        for n in [0, 1, PAIR_COUNTERS * 254 + 5, PAIR_COUNTERS * 255 + 5, u32::MAX - PAIR_COUNTERS] {
            let (a, b) = (Pair::numbered(n).word, Pair::numbered(n + PAIR_COUNTERS).word);
            assert_eq!((a & 0xffff, a & 0xffff), (b & 0xffff, n % PAIR_COUNTERS));
            assert!(a >> 24 != b >> 24 && a >> 24 != 0 && b >> 24 != 0);
            assert_ne!(Pair::numbered(n + 1).word & 0xffff, a & 0xffff);
        }
        assert!(SOURCE.contains(&format!("static const uint COUNTERS = {COUNTERS_AT};")));
    }

    /// Records given room do not overlap and lie in the ring; one that is
    /// left out would not have fitted in what is left; which ones they are
    /// does not change from run to run; what was asked for is told whole.
    fn batches_on(device: &ID3D12Device) {
        let (rb, mib) = (1000u32, 1u32 << 20);
        let size = |g: u32| (g * rb).next_multiple_of(256);
        let small: Vec<u32> = (0..60).map(|k| k % 12).collect();
        // One record in the way that asks for more than is left, among small ones.
        let mut one_large = small.clone();
        one_large[2] = 1000;
        one_large[9] = 900;
        // Two groups of threads, past the room.
        let many: Vec<u32> = (0..128).map(|k| 1 + k * 7 % 40).collect();
        for (name, groups, whole) in [("small", &small, true), ("one large", &one_large, false), ("many", &many, false)] {
            let (places, lost, asked) = batch_on(device, groups, rb, mib);
            let mut taken: Vec<(u32, u32)> =
                places.iter().filter(|p| p.1 > 0).map(|&(at, g)| (at, at + size(g))).collect();
            taken.sort_unstable();
            assert!(taken.iter().all(|t| t.1 <= mib), "{name}: out of the ring");
            assert!(taken.windows(2).all(|w| w[0].1 <= w[1].0), "{name}: records overlap");
            let left = mib - taken.iter().map(|t| t.1 - t.0).sum::<u32>();
            let out: Vec<usize> = (0..groups.len()).filter(|&k| groups[k] > 0 && places[k].1 == 0).collect();
            assert!(places.iter().zip(groups).all(|(p, &g)| p.1 == g || p.1 == 0), "{name}: cut");
            assert_eq!(lost as usize, out.len(), "{name}");
            assert_eq!(out.is_empty(), whole, "{name}");
            assert!(out.iter().all(|&k| size(groups[k]) > left), "{name}: {out:?} left out with {left} bytes free");
            assert_eq!(u64::from(asked) << 8, groups.iter().map(|&g| u64::from(size(g))).sum::<u64>(), "{name}");
            if groups.len() <= 64 {
                // (where each lies may change: a card with several waves a group gives places in their order)
                let groups_of = |places: &[(u32, u32)]| places.iter().map(|p| p.1).collect::<Vec<u32>>();
                let again = batch_on(device, groups, rb, mib).0;
                assert_eq!(groups_of(&again), groups_of(&places), "{name}: another choice");
            }
        }
    }

    /// Records of more than 4,096 groups have their place whole, and what the largest asks for is told
    /// apart; one larger than the whole ring is cut to it, and that is told too.
    fn large_records_are_whole_on(device: &ID3D12Device) {
        for (groups, first) in [([5u32, 4_097, 10_000, 3], 0), ([10_000, 4_097, 5, 3], 0), ([4_097, 5, 3, 12_000], 1)] {
            let (rb, ring) = (100u32, 1_600_000u32.next_multiple_of(256));
            let (places, budget) = batches_of(device, &groups, &[4], rb, ring, first == 1, true, &[3]);
            for (k, (p, &g)) in places.iter().zip(&groups).enumerate() {
                assert_eq!(p.1 + p.2, g, "record {k} of {groups:?}");
                assert!(p.1 == 0 || p.2 == 0);
            }
            let rest: u32 = groups.iter().filter(|&&g| g <= 4_096).map(|g| (g * rb).div_ceil(256)).sum();
            assert_eq!((budget[10], budget[20], budget[21]), (0, rest, 0), "{groups:?}");
        }
        // The rest is each batch's own, not the difference of two batches' most: a large record in one,
        // many small ones in the other, over two groups of threads; in either order.
        let (one, many) = (vec![10_000u32, 7], (0..128).map(|k| 20 + k % 9).collect::<Vec<u32>>());
        let sum = |g: &[u32]| g.iter().filter(|&&g| g <= 4_096).map(|g| (g * 100).div_ceil(256)).sum::<u32>();
        for two in [[&one, &many], [&many, &one]] {
            let (_, budget) = batches_of(device, &two.map(|b| b.clone()).concat(), &two.map(|b| b.len()), 100, 1_600_000, true, true, &[5]);
            assert_eq!((budget[20], budget[11]), (sum(&many), 10_000 * 100 / 256 + 1 + 3), "{} first", two[0].len());
        }
        // One batch with both, its large record in the second group of threads.
        let mut both = many.clone();
        both[90] = 10_000;
        let (_, budget) = batches_of(device, &both, &[128], 100, 1_600_000, true, true, &[5]);
        assert_eq!((budget[20], budget[11]), (sum(&both), sum(&both) + 3_907));
        let (places, budget) = batches_of(device, &[4_097, 10], &[2], 300, 1 << 20, true, true, &[3]);
        assert_eq!((places[0].1, places[1].1 + places[1].2, budget[21]), ((1 << 20) / 300, 10, 1));
    }

    /// The records `words` (`kind`, `stride` bytes apart) through the clamp on `device`.
    fn bounded_on(device: &ID3D12Device, kind: u32, stride: u32, words: &[u32]) -> Vec<u32> {
        clamped_on(device, (kind, stride), words, 0, 0).0
    }

    /// Those, or the one dispatch `words` in `parts` parts (0: not in parts), and the budget's words
    /// after it.
    fn clamped_on(device: &ID3D12Device, (kind, stride): (u32, u32), words: &[u32], how: u32, parts: u32) -> (Vec<u32>, Vec<u32>) {
        use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
        use windows::core::Interface;
        crate::rootbounds::watch(device);
        let bytes = words.len() * 4;
        let out = bytes * parts.max(1) as usize;
        let buffer = |kind: D3D12_HEAP_TYPE, flags, state| -> ID3D12Resource {
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: (out + BUDGET_WORDS * 4).max(256) as u64,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: flags,
                ..Default::default()
            };
            let mut made = None;
            let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
            // SAFETY: plain creation of a buffer.
            unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made) }.expect("a buffer");
            made.expect("a buffer")
        };
        let given = buffer(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ);
        let [dst, budget, alloc] = [(); 3].map(|()| {
            buffer(D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON)
        });
        let back = buffer(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
        // SAFETY: plain D3D12 calls on objects made here, which live until the queue is done.
        unsafe {
            let mut to = std::ptr::null_mut();
            given.Map(0, None, Some(&mut to)).expect("mapped");
            std::ptr::copy_nonoverlapping(words.as_ptr(), to.cast(), words.len());
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).expect("a queue");
            let allocator: ID3D12CommandAllocator =
                device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
            let l: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).expect("a list");
            let c = make_for(device).expect("the clamp");
            let at = given.GetGPUVirtualAddress();
            l.SetComputeRootSignature(&c.root);
            l.SetPipelineState(&c.pso);
            for param in [1, 2, 6] {
                l.SetComputeRootShaderResourceView(param, at);
            }
            for (param, buffer) in [(3, &dst), (4, &budget), (5, &alloc)] {
                l.SetComputeRootUnorderedAccessView(param, buffer.GetGPUVirtualAddress());
            }
            let records = bytes as u32 / stride;
            let mut constants = [0u32; CONSTANTS];
            constants[..3].copy_from_slice(&[kind, stride, records]);
            (constants[4], constants[8]) = (how, parts);
            l.SetComputeRoot32BitConstants(0, CONSTANTS as u32, constants.as_ptr().cast(), 0);
            l.Dispatch(records.div_ceil(64), 1, 1);
            assert_eq!(crate::rootbounds::faults(Some(&l)), []);
            for from in [&dst, &budget] {
                l.ResourceBarrier(&[crate::host::transition(from, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            }
            l.CopyBufferRegion(&back, 0, &dst, 0, out as u64);
            l.CopyBufferRegion(&back, out as u64, &budget, 0, BUDGET_WORDS as u64 * 4);
            l.Close().expect("closed");
            queue.ExecuteCommandLists(&[Some(l.cast().expect("a list"))]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
            queue.Signal(&fence, 1).expect("signalled");
            fence.SetEventOnCompletion(1, windows::Win32::Foundation::HANDLE::default()).expect("done");
            device.GetDeviceRemovedReason().expect("the device stays");
            let mut from = std::ptr::null_mut();
            back.Map(0, None, Some(&mut from)).expect("mapped");
            let read = std::slice::from_raw_parts(from.cast::<u32>(), out / 4 + BUDGET_WORDS);
            (read[..out / 4].to_vec(), read[out / 4..].to_vec())
        }
    }

    fn software_device() -> ID3D12Device {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Dxgi::*;
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain device creation on the software adapter.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
            let adapter: IDXGIAdapter = factory.EnumWarpAdapter().expect("the software adapter");
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device");
        }
        device.expect("a device")
    }

    /// The parts hold every group of the record, in order, and what they cannot hold is told.
    #[test]
    #[ignore = "makes a device"]
    fn a_wide_dispatch_runs_whole_in_its_parts() {
        let device = software_device();
        let run = |given: [u32; 3], parts| {
            let (got, budget) = clamped_on(&device, (2, 12), &given, IN_PARTS, parts);
            assert_eq!(budget[0], 0, "{given:?}: a split dispatch charges nothing");
            let x: Vec<u32> = got.chunks(3).map(|g| if g[1] == 1 && g[2] == 1 { g[0] } else { 0 }).collect();
            (x, budget[4])
        };
        const P: u32 = PART;
        assert_eq!(run([259_200, 1, 1], 4), (vec![P, P, P, 259_200 - 3 * P], 0), "native 2160p");
        assert_eq!(run([115_200, 1, 1], 2), (vec![P, 115_200 - P], 0), "1440p");
        for (x, parts) in [(1, [1, 0]), (P, [P, 0]), (P + 1, [P, 1]), (2 * P, [P, P])] {
            assert_eq!(run([x, 1, 1], 2), (parts.to_vec(), 0), "{x}");
        }
        assert_eq!(run([259_200, 1, 1], 2), (vec![P, P], 259_200), "too few parts: all they hold, and told");
        assert_eq!(run([MOST_PARTS * P, 1, 1], MOST_PARTS), (vec![P; MOST_PARTS as usize], 0), "the most");
        assert_eq!(run([1 << 20, 1, 1], MOST_PARTS), (vec![P; MOST_PARTS as usize], 1 << 20), "past the most");
        assert_eq!(run([0, 1, 1], 4), (vec![0; 4], 0), "none");
        assert_eq!(run([u32::MAX; 3], 4), (vec![0; 4], 0), "one nothing wrote");
        assert_eq!(run([u32::MAX, 1, 1], 4), (vec![0; 4], 0), "garbage in x alone");
    }

    /// A draw bounded alone is the title's to the bit, up to the most it can ask for and whatever
    /// the list has spent; one nothing wrote draws nothing, and the log line has its values.
    #[test]
    #[ignore = "makes a device"]
    fn a_draw_bounded_alone_is_the_titles_or_none() {
        let device = software_device();
        const NONE: u32 = u32::MAX;
        for draw in [
            [6, 33_120, 0, 0, 0],
            [6, 518_400, 3, 7, 9],
            [6 * 518_400, 1, 0, NONE, 5],
            [0, 0, 0, 0, 0],
            [0, 1, 0, 0, 0],
            [6, 0, 1, 2, 3],
        ] {
            let (got, budget) = clamped_on(&device, (1, 20), &draw, BY_ITSELF, 0);
            assert_eq!(got, draw, "the title's draw");
            assert_eq!((budget[0], budget[12]), (0, 0), "{draw:?}: nothing charged, nothing told");
        }
        for (draw, x) in [([NONE; 5], NONE), ([6, NONE, 0, 0, 0], 6), ([1 << 24, 1, 2, 3, 4], 1 << 24), ([6, 1 << 21, 0, 0, 0], 6)] {
            let (got, budget) = clamped_on(&device, (1, 20), &draw, BY_ITSELF, 0);
            assert_eq!(got[..2], [0, 0], "{draw:?}");
            assert_eq!(budget[12..17], [1, x, draw[1], draw[2], draw[3]], "{draw:?}");
            assert_eq!(budget[17], 0, "the first program's");
        }
        assert_eq!(said_of(0, [0; 4], false), None);
        assert!(said_of(1, [6, NONE, 0, 1], false).is_some_and(|s| s.contains("count 0x6, instances 0xffffffff, then 0x0, 0x1")));
    }

    /// A dispatch bounded alone is the title's to the bit or runs nothing, and the log line has its groups.
    fn dispatches_bounded_alone(device: &ID3D12Device) {
        for given in [[1, 1, 1], [32_400, 1, 1], [65_535, 1, 1], [0, 1, 1], [7, 0, 1], [1_024, 1_024, 1]] {
            let (got, budget) = clamped_on(device, (2, 12), &given, BY_ITSELF, 0);
            assert_eq!((got, budget[0], budget[12]), (given.to_vec(), 0, 0), "{given:?}: the title's");
        }
        for given in [[u32::MAX; 3], [65_536, 1, 1], [0xb994_e5d6, 0x3f5f_aabd, 0x402d_a600], [1, u32::MAX, 1], [65_535, 65_535, 1], [2_048, 1_024, 1]] {
            let (got, budget) = clamped_on(device, (2, 12), &given, BY_ITSELF, 0);
            assert_eq!(got, [0; 3], "{given:?}: nothing");
            assert_eq!((budget[12], &budget[13..17]), (1, &[given[0], given[1], given[2], 0][..]), "{given:?}");
        }
        // What the player's log had in the place of a draw.
        let (got, budget) = clamped_on(device, (0, 16), &[0xb994_e5d6, 0x3f5f_aabd, 0x402d_a600, 0x3f58_03de], BY_ITSELF, 0);
        assert_eq!((&got[..2], budget[12]), (&[0, 0][..], 1));
    }

    #[test]
    fn a_dispatch_bounded_alone_is_the_titles_or_none() {
        let _one = crate::softdevice::one();
        dispatches_bounded_alone(&software_device());
        assert!(said_of(2, [9, 1, 1, 0], true).is_some_and(|s| s.ends_with("(2 so; the first: 0x9 x 0x1 x 0x1)")));
    }

    #[test]
    #[ignore = "a check on the card"]
    fn a_dispatch_bounded_alone_is_the_titles_or_none_on_the_card() {
        dispatches_bounded_alone(&crate::softdevice::card());
    }

    #[test]
    fn the_skins_list_is_bounded_on_an_rx_5000_unless_told() {
        for (set, rdna1, on) in [(None, true, true), (None, false, false), (Some("0"), true, false), (Some(" 1 "), false, true), (Some("auto"), true, true)] {
            assert_eq!(skin_list_wanted(set, rdna1), on, "{set:?} {rdna1}");
        }
        for (k, (hash, _)) in ALONE.iter().enumerate().skip(SKIN_FROM) {
            assert_eq!([false, true].map(|skin| alone_of([*hash].into_iter(), true, skin)), [None, Some(k as u32)]);
            // (One that runs in parts is not looked at.)
            assert_eq!(bounded(hash), Some(Bound::Unread), "{hash}");
            assert_eq!(parts_of(hash, || Some([3840, 2160])), 1, "{hash}");
        }
        assert_eq!(LOOKED[1..], [ALONE[SKIN_FROM].0, ALONE[SKIN_FROM + 1].0, GLOW]);
    }

    #[test]
    fn the_sizes_are_kept_on_an_rx_5000_unless_told() {
        assert!(sizes_wanted(None, true) && sizes_wanted(Some("auto"), true) && sizes_wanted(Some(" 1 "), false));
        assert!(!sizes_wanted(None, false) && !sizes_wanted(Some("0"), true));
        assert_eq!(bounded(SIZES_OF), Some(Bound::Unread), "executed where the title's record lies");
    }

    #[test]
    fn the_short_list_is_bounded_unless_switched_off() {
        assert_eq!([None, Some("auto"), Some("0"), Some(" 1 ")].map(Which::of), [
            Which::Alone,
            Which::Alone,
            Which::Nothing,
            Which::All
        ]);
        let of = |programs: &[&'static str], windows| alone_of(programs.iter().copied(), windows, false);
        assert_eq!(of(&["e732a8b4bea4c0dd"], true), None);
        assert_eq!(of(&["e732a8b4bea4c0dd", "456f02b52910aabc"], false), Some(0));
        assert_eq!([false, true].map(|on| of(&[WINDOWS, "cd20e83400000000"], on)), [None, Some(1)]);
    }

    #[test]
    fn the_distant_windows_are_bounded_on_an_rx_5000_unless_told() {
        for (set, rdna1, learned, on) in [
            (None, true, false, true),
            (None, false, false, false),
            (None, false, true, true),
            (Some("0"), true, true, false),
            (Some(" 1 "), false, false, true),
            (Some(""), true, false, true),
        ] {
            assert_eq!(windows_wanted(set, rdna1, learned), on, "{set:?} {rdna1} {learned}");
        }
    }

    /// With nothing set and nothing learned: no other card's pipeline of the windows is one to bound, so its draw is
    /// recorded as it was; and what they learn, they learn as before.
    #[test]
    fn the_distant_windows_are_left_as_they_were_on_every_card_but_rx_5000() {
        use crate::amdgen::{AmdGen, of_ids};
        let rx_5000 = |vendor, device| of_ids(Some((vendor, device))) == Some(AmdGen::Rdna1);
        let bounded = |rdna1, learned| alone_of([WINDOWS].into_iter(), windows_wanted(None, rdna1, learned), false);
        for (device, card) in [(0x731f, "RX 5700 XT"), (0x7340, "RX 5500 XT"), (0x7360, "Navi 12")] {
            assert!(rx_5000(0x1002, device), "{card}");
            assert_eq!(bounded(rx_5000(0x1002, device), false), Some(1), "{card}");
        }
        for (vendor, device, card) in [
            (0x1002, 0x73bf, "RX 6800 XT"),
            (0x1002, 0x73df, "RX 6700 XT"),
            (0x1002, 0x73ff, "RX 6600"),
            (0x1002, 0x743f, "RX 6500 XT"),
            (0x1002, 0x744c, "RX 7900 XTX"),
            (0x1002, 0x747e, "RX 7800 XT"),
            (0x1002, 0x7480, "RX 7600"),
            (0x1002, 0x7550, "RX 9070 XT"),
            (0x1002, 0x7551, "Radeon AI PRO R9700"),
            (0x1002, 0x7590, "RX 9060 XT"),
            (0x1002, 0x1638, "graphics in a Ryzen"),
            (0x10de, 0x1b80, "GTX 1080"),
            (0x10de, 0x2684, "RTX 4090"),
            (0x10de, 0x731f, "another maker's with an RX 5700 XT's number"),
            (0x8086, 0x56a0, "Arc A770"),
            (0x8086, 0xe20b, "Arc B580"),
        ] {
            let rdna1 = rx_5000(vendor, device);
            assert!(!rdna1, "{card}");
            assert_eq!([false, true].map(|learned| bounded(rdna1, learned)), [None, Some(1)], "{card}");
        }
        assert!(of_ids(None).is_none(), "a card that tells no ids");
    }

    /// Whatever a bound fails at, the records do not run as the title made them; the steps behind it are not asked for.
    #[test]
    fn what_was_to_be_bounded_and_is_not_is_left_out() {
        let run = |fails: usize, layout: Option<u64>| {
            let asked = std::cell::Cell::new(0);
            let step = |n: usize| {
                asked.set(n);
                fails != n
            };
            let run = run_of(true, 1, || {
                bound_steps(layout, || step(1).then_some(()), || step(2).then_some(()), |bytes| step(3).then_some(bytes), |(), (), _| step(4))
            });
            (run, asked.get())
        };
        let bytes = validate_layout((1, 20, 1), 64, None);
        assert_eq!(run(0, bytes), (Run::Bounded(20), 4), "a bound that is made is as before");
        assert_eq!(run(1, bytes), (Run::LeftOut(Unbounded::Clamp), 1));
        assert_eq!(run(2, bytes), (Run::LeftOut(Unbounded::Budget), 2));
        assert_eq!(run(3, bytes), (Run::LeftOut(Unbounded::Place), 3));
        assert_eq!(run(4, bytes), (Run::LeftOut(Unbounded::Layout), 4));
        for layout in [validate_layout((1, 20, 1), 66, None), validate_layout((1, 16, 1), 64, None), validate_layout((1, 20, 1), 64, Some(2)), Some(0)] {
            assert_eq!(run(0, layout), (Run::LeftOut(Unbounded::Layout), 0), "{layout:?}");
        }
    }

    /// Without a bound asked for, and without a record, all is as the title made it: nothing is asked of the clamp.
    #[test]
    fn what_is_not_to_be_bounded_runs_as_made() {
        for (asked, records) in [(false, 1), (false, 0), (true, 0)] {
            assert_eq!(run_of::<()>(asked, records, || unreachable!()), Run::AsMade);
        }
    }

    #[test]
    fn those_left_out_are_said_ever_more_seldom() {
        assert_eq!((0..=1_000).filter(|&n| said_at(n)).collect::<Vec<_>>(), [1, 10, 100, 1_000]);
    }

    #[test]
    fn as_many_parts_as_the_picture_takes() {
        let (gather, resolve, ray, tile) = ("940c2635dc1312f4", "34992f2b65a789a5", "0fa0a1fcb90a8d21", "dd411d22d78b3625");
        for (size, parts) in [
            ([1280, 720], [2, 2, 1, 1]),
            ([1920, 1088], [2, 2, 1, 1]),
            ([2560, 1440], [2, 2, 2, 1]),
            // (by its rows of tiles, the last one half a tile: 214 by 90)
            ([3413, 1440], [3, 2, 3, 2]),
            ([3440, 1440], [3, 2, 3, 2]),
            ([5120, 1440], [4, 2, 4, 2]),
            ([3840, 2160], [4, 2, 4, 2]),
            ([3840, 2176], [4, 3, 4, 2]),
            ([5120, 2160], [6, 3, 6, 3]),
            ([7680, 4320], [16, 8, 16, 8]),
            ([15360, 8640], [16, 16, 16, 16]),
        ] {
            assert_eq!([gather, resolve, ray, tile].map(|hash| parts_of(hash, || Some(size))), parts, "{size:?}");
        }
        assert_eq!([gather, tile].map(|hash| parts_of(hash, || None)), [2, 1], "no size asked for");
        assert_eq!(parts_of("0000000000000000", || unreachable!()), 1, "any other program");
        assert!(MOST_PARTS * PART <= 1 << 20, "past what the clamp lets a dispatch have");
    }

    /// What [`bound`] records leaves the title's draws and dispatches as they are, and a record
    /// nothing wrote asks for nothing. (On the software adapter: no card can be lost.)
    #[test]
    #[ignore = "makes a device"]
    fn a_record_nothing_wrote_runs_empty() {
        let device = software_device();
        const NONE: u32 = u32::MAX;
        let draws = [[4, 1200, 0, 7], [NONE, NONE, NONE, NONE], [6, 1, 3, 0], [0, 0, 0, 0]];
        let got = bounded_on(&device, 0, 16, draws.as_flattened());
        assert_eq!(got[..4], draws[0], "the title's draw");
        assert_eq!(got[4..6], [0, 0], "a draw nothing wrote");
        assert_eq!(got[8..], *draws[2..].as_flattened(), "the draws after it");
        // Few vertices, instances nothing wrote: at most 2^26 vertices.
        let got = bounded_on(&device, 0, 16, &[4, NONE, 0, 0]);
        assert_eq!(got, [4, (1 << 26) / 4, 0, 0]);
        assert_eq!(bounded_on(&device, 2, 12, &[120, 68, 1]), [120, 68, 1], "the title's dispatch");
        assert_eq!(bounded_on(&device, 2, 12, &[NONE, NONE, NONE]), [0, 0, 0], "a dispatch nothing wrote");
    }

    #[test]
    #[ignore = "makes a device"]
    fn a_batch_leaves_out_only_what_does_not_fit() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIFactory4};
        // Every card of the machine. (Not the software adapter, which faults on the clamp, as on
        // the one before this test.)
        // SAFETY: plain DXGI and D3D12 calls with valid out pointers.
        let devices: Vec<(String, ID3D12Device)> = unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
            (0..)
                .map_while(|i| factory.EnumAdapters1(i).ok())
                .filter_map(|adapter| {
                    let desc = adapter.GetDesc1().ok().filter(|d| d.Flags & 2 == 0 && d.VendorId != 0x1414)?;
                    let mut device: Option<ID3D12Device> = None;
                    D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).ok()?;
                    Some((String::from_utf16_lossy(&desc.Description), device?))
                })
                .collect()
        };
        assert!(!devices.is_empty(), "a device");
        for (name, device) in &devices {
            println!("{}", name.trim_end_matches('\0'));
            batches_on(device);
            second_runs_on(device);
            pairs_share_on(device);
            large_records_are_whole_on(device);
            pairs_start_again_on(device);
        }
    }
}
