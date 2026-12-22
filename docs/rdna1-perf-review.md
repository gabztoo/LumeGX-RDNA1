# RDNA1 performance and correctness changes for review

Base: [LumeGX 1.0.11 (`639af72`)](https://github.com/gabztoo/LumeGX-RDNA1/commit/639af729ff90d8241d82d04825c17ad79a7a0f98). These changes do not alter profiles, render settings, shader code, mesh-shader requirements, resolution or frame generation. No new dependency or configuration switch is required.

| Area | Change | What stays the same |
| --- | --- | --- |
| Pipeline catalogue | Distinguish a missing file from a read error; do not drain pending records when the initial catalogue cannot be read. Avoid resizing an unchanged prefix or extending to a stale offset. | The on-disk format, shader hashes and ordinary appends. |
| Pipeline blobs | A definite missing file on a background warm-up no longer needs another failed open. Completing an older queued write cannot remove the in-memory repair that replaced it. | Demand and compute use the usual lookup. Short or unreadable entries still use the normal validation path. |
| DirectStorage cache | An unreadable cache header is not proof of a version mismatch. Return the error rather than clearing the files. | Fresh, truncated and known-incompatible headers still follow the original initialisation policy. |
| Texture uploads | Compute the writable span from the reported useful bytes in the last row, while retaining the full stride between rows and depth slices. Check offsets and allocation bounds before borrowing the upload memory. | The detiling algorithm, useful texels, pitches and format. |
| Alias heap placement | Find the same first legal offset by walking sorted spans rather than rechecking every previous span for each candidate offset. | Resource order, alignment, heap classes and permitted overlap. Overflow fails rather than placing a resource at a wrapped address. |
| Empty heap classes | Skip creating a heap for a class containing no resources; remap occupied classes to their compact indices. An unnecessary empty-class allocation can no longer make a valid layout fail. | Every required heap is still created, with the same flags, size and member offsets. Residency priority does not change. |
| Silent reverb | If an immutable impulse response has **no audible partition after the existing DSP rules**, use the existing zero-output route. A nonzero late reflection keeps the original convolver. | Samples, channel layout, tickets and completion; this is not a test for silence in the *incoming audio*. |

## What was tested

Cloud checks ran with Rust 1.98.1. Standalone tests exercised the affected production functions, substituting mock native/device calls where necessary. They are not a full Windows workspace build.

- Cache: four targeted regression cases passed. In a filesystem microbenchmark with 22,475 missing paths, median lookup time went from **22.82 to 11.25 ms**; the all-present control was **1.67 vs 1.70 ms** for 3,000 paths. This measures file lookup, not startup time or FPS.
- Texture: 18 format, span and comparison tests passed. The added comparisons checked exact output and untouched guard/padding bytes across four shapes, including compressed arrays and 3D mip chains.
- Heap: the first-fit reference tests covered 12,800 placements with varying alignment and overlap, plus overflow rejection. In 80 mocked heap-class/failure cases, required placements remained valid; nine nonempty Tier-1 layouts that previously failed on an **unused** class succeeded.
- DSP: nine DSP tests passed on both baseline and candidate. Four deterministic fixtures produced **789,504 identical captured bytes** in total, including submit/status and PCM. This is not an audio-device or underrun test.

## Maintainer validation

On Windows, run a full workspace check, then the GPU and HLE regression suites on this exact revision. In particular, exercise the mapped-file append test, D3D12 copyable footprints, resource-heap Tier 1 and Tier 2, and audible as well as silent reverb. For gameplay, compare identical saves, routes, graphics settings, cache state and driver on RDNA1, recording raw frame times, picture parity, memory and audio continuity. Separate cold-cache from warm-cache results.

No stable-30-FPS, VRAM-saving or frame-pacing claim is made for this subset. Settings changes, optional renderer experiments and broader scheduling rewrites are outside this review.
