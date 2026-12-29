# RX 5700 XT: the GPU hang in mesh records draws (investigation log)

Status (2026-12-07): **fixed by `LARP_PS_NONUNIFORM_FIRST_LANE`, on by default on RDNA 1** (run
P16: 22 minutes in the world with peds and vehicles drawn, no hang). Before it, on an AMD Radeon
RX 5700 XT (RDNA 1, Windows, driver amdxc64) the play build lost the device
(`DXGI_ERROR_DEVICE_HUNG`, `0x887A0006`) between a few seconds and about four minutes after the
world was first drawn. After some of these hangs Windows
itself went down (an unexpected shutdown, once a bug check `0xD1`,
`DRIVER_IRQL_NOT_LESS_OR_EQUAL`, one second after the device was removed).

This page records what the test runs of 2026-12-07 established, so that the next attempt starts
from it instead of repeating it.

## The symptom

- The card has no mesh shaders, so the title's mesh programs run as *mesh records*: a compute
  pass writes each group's vertices and primitives into a records buffer, and a vertex shader of
  ours draws them (`crate::meshrecords`, `larp_shader::emit::mesh_records`). Indirect mesh
  dispatches become an indirect execution of the records' compute pass and of their draw
  (`indirect mesh … as records` in the device removal report).
- With `LARP_D3D12_DRED=1` the report names the list and command the GPU stopped at. In 11 of
  the 12 hangs that got a report (P4's ended in the title's own crash first) it was an
  `indirect mesh [mesh …, pixel …] as records` operation: either its
  `ExecuteIndirect` (op 5) or the barrier (op 45) right after an `ExecuteIndirect` and a
  `Dispatch`. The mesh programs were of every kind: vehicles (`MSR_VS_TransformSkinD`,
  `MS_VS_TransformD`), peds, terrain (`MS_VS_TransformTerrainNormalTint`). The one other hang
  was a plain indirect draw (`VS_WaterResolveTiled`, `PS_ResolveDeferred_2`).
- It is not slowness that builds up: frame captures just before a hang show bodies and vehicles
  whole, and one run hung at 6 ms of GPU time per frame. One draw never finishes.
- No page fault is reported (DRED gives no fault address).

Earlier sessions narrowed it with `LARP_SKINNED_RECORDS` test modes: the records' compute pass
alone (`compute`), their draw with no pixel stage (`nops`) and with a pixel program of ours
(`ps`) did not hang. The title's pixel programs are part of it.

## How the runs were made

- The start script of that time (removed in 1.0.15), as a user started it (`target\release\larp.exe`, Series S, stream budget
  2500), run by `target\rx-scratch\run-play.sh <name> <seconds>` with the menu input script, the
  C: free-space guard and DRED on. "W" runs used `run-detached.sh`: the diagnostics build of the
  translator before the ballot (`target\diag\release\larp-old.exe`), `LARP_PIPELINE_HOLD=drawn`,
  `LARP_SHADER_LOOP_LIMIT=2048`, `LARP_LOOP_REPORT=1`, and a replacement folder.
- "Offline forms" are pixel programs translated by `larp translate` (`LARP_EMIT_DUMP`) without a
  host, given back as replacements (`LARP_SHADER_REPLACE`). They differ from what the runtime
  translates on this card in three ways: no view-index clamps (999999 and 606782), the heap view
  slot for tables' constants is 1 instead of 606783 (the constants are read from a wrong view),
  and pixel programs that read barycentrics use `SV_Barycentrics`, which the card refuses
  (0x80070057, those pipelines' draws are dropped).
- "The W5 set" is the 1,210 pixel programs drawn with mesh records whose translation the
  ballot changed (`target\rx-scratch\replace-v5`, with the project's own replacements).
- `larp translate` now translates as the runtime does on a given host with `LARP_TRANSLATE_ONLY`,
  `LARP_HOST_MAX_WAVE=64`, `LARP_HOST_AMD=1`, `LARP_BARYCENTRICS=0`, `LARP_RAY_QUERIES=0` and
  `LARP_HOST_VIEW_LIMITS=999999,606782` (and `LARP_NO_LIVE_QUADS` to match the learned list).

## The runs

Times are minutes after the world was first drawn; "closed" means the window was closed by hand.

| Run | Translator / exe | Pixel programs of the W5 set | Other settings | Result |
|---|---|---|---|---|
| W3 | old diag | live, but peds' `3847458f` offline | skinned drawn | hang 0.3 min (vehicle `19acd330`) |
| W4 | old diag | all 5,322 changed ones offline | skinned drawn | no hang, 20 min |
| W5 | old diag | offline | skinned drawn | no hang, 11 min |
| play1 | release | live | hold `none` | hang while loading (vehicle records) |
| P2 | release | 2 offline | hold `none` | never left the loading screen in 15 min |
| P4 | release | live | hold `drawn` (from here on) | hang 0.5 min, the title crashed on it |
| P5 | release | `19acd330`, `3847458f` offline | | hang 3.5 min (vehicle `4b3d2c8f`) |
| P6 | release | offline | | no hang, 11 min (closed) |
| P7 | release | live | `LARP_QUAD_VARIANTS=0` | hang 2 min (`b8df1385`, reads barycentrics) |
| P8, P8b | release | live | skinned left out | no hang, 2 min and 0.7 min (closed) |
| P8c | release | live | skinned left out | hang 1 min (vehicle `MS_VS_TransformD`, `81f23cdc`) |
| P9 | release | live | `LARP_PS_VIEW_CLAMP=0` | hang while loading (terrain, `d9fcb8a4`, barycentrics) |
| P10 | release | live forms given as replacements | | hang while loading (terrain, `43fc2af1`, barycentrics); Windows bug check `0xD1` |
| P11 | release | live | `LARP_RECORDS_BARYCENTRICS=0` | hang 1.5 min (vehicle `19acd330`, at the `ExecuteIndirect`) |
| P12 | release | live forms with heap view slot 1 | `LARP_RECORDS_BARYCENTRICS=0` | no records hang for 12 min, then a hang in a plain indirect draw (`PS_ResolveDeferred_2`) |
| P13 | release | live | `LARP_HEAP_VIEW=0` | hang 0.5 min (`b8df1385`, barycentrics) |
| P14 | release | live | `LARP_HEAP_VIEW=0`, `LARP_RECORDS_BARYCENTRICS=0` | hang 0.1 min (peds' `43e24028`) |
| P15 | release | live | `LARP_HEAP_FIRST_LANE=1` | hang at once (vehicle `4b3d2c8f`); it was already on: the RX 6000 workarounds go on for an RDNA 1 card without byte offset views |
| P16 | release | live | `LARP_PS_NONUNIFORM_FIRST_LANE=1` | **no hang, 22 min** (closed), peds and vehicles drawn |
| P17 | release, the fix by default | live | no variables at all | no hang, 5 min (stopped) |
| play2 | release + upstream fixes (mimalloc, detour) | live | no variables, played by hand | no hang, 8 min (closed) |

Unless the row says otherwise skinned mesh programs were drawn (`LARP_SKINNED_RECORDS=1`, or the
default of the build at the time).

## What is ruled out (as the one cause)

- **The translator's ballot** for first-lane reads (`emit::lower`, `helper_lane`): the play
  build with it hung in every run that translated the pixel programs itself. Kept: it changes
  nothing but one ballot per program, and waterfall loops of our own do need it in principle.
- **Skinned mesh programs alone**: left out (`LARP_SKINNED_RECORDS` unset, the default again),
  a vehicle's unskinned records hung (P8c).
- **The view-index clamps** in pixel programs (P9), **quad mask variants** (P7), **our
  barycentrics geometry stage** on records draws (P11, P14), **the heap view** that tables'
  constants are read through (P13, P14), **`LARP_HEAP_FIRST_LANE`** (P15), the hold mode, the
  executable, the loop limit and the loop report (P6 ran without them and did not hang).

## The cause and the fix

P16 settled it. In pixel programs, heap indices with the non-uniform mark
(`createHandleFromHeap(…, nonUniformIndex=true)`, which the translator makes where the console
compiler wrote a waterfall loop, `resource::Waterfall`) make AMD's compiler emit waterfall loops
of its own. On this card such a loop does not end in some draws (mostly draws of mesh records,
whose pixel programs pick several views per pixel), and the GPU hangs with no page fault. Read
as one value for the wave (`WaveReadLaneFirst`) and without the mark, an index needs no such
loop: `LARP_PS_NONUNIFORM_FIRST_LANE`, on by default on RDNA 1 hosts (by the card's PCI id,
`larp_shader::emit::set_host_rdna1`). The cost is a view per wave instead of per lane, which is
wrong only where one draw picks different views per pixel within a wave. The exact form would
be the console's own waterfall loops, kept as loops of ours with the helper-safe first-lane read
(`helper_reads_own`).

`LARP_HEAP_FIRST_LANE`, the RX 6000 workaround for indices *without* the mark, was already on
for this card (the RX 6000 workarounds go on for an RDNA 1 card whose driver has no byte offset
views); the indices with the mark were the ones left.

## What the runs had pointed at (before P16)

Only runs whose records pixel programs read their tables' constants from a wrong view (the
offline forms: W4, W5, P6, P12) stayed in the world for 11 to 20 minutes. The same programs with
the right constants hung, whether the constants came through the heap view (P10) or through
views made at each bind (P13, P14). So the hang follows the pixel programs doing their real work
with the real data, at draws of mesh records.

What such a program does with the real constants that it does not with wrong ones is not known
yet. The leading candidate is the views it picks per lane: the vehicles' pixel programs have 8
to 11 non-uniform heap indices (`createHandleFromHeap` with the non-uniform mark). The
translator turns the console's waterfall loops into such indices
(`resource::Waterfall`), and AMD's compiler turns them into waterfall loops of its own. With
wrong constants every lane picks the same view and such a loop runs once. A waterfall loop that
does not end in a draw of mesh records (whose pixels may be helpers of their quad) would hang
the GPU as seen, with no page fault.

## Test switches added for this

| Switch | What it does |
|---|---|
| `LARP_QUAD_VARIANTS=0` | No quad mask variants: draws with a quad sample mask are drawn whole. |
| `LARP_PS_VIEW_CLAMP=0` | Pixel programs do not clamp their view indices (part of the shader cache key). |
| `LARP_RECORDS_BARYCENTRICS=0` | Mesh records drawn with a pixel program that needs our barycentrics stage are left out. |
| `LARP_HEAP_VIEW=0` | No heap view: tables' constants are read through views made at each bind. |
| `LARP_PS_NONUNIFORM_FIRST_LANE=0\|1` | Pixel programs' non-uniform heap indices read as one value for the wave (the fix; on by default on RDNA 1). |
| `larp translate` options | `LARP_TRANSLATE_ONLY`, `LARP_HOST_AMD`, `LARP_HOST_VIEW_LIMITS` (see above). |

## Next steps

1. Longer play sessions with the defaults alone (P17 and play2, 5 and 8 minutes, did not hang).
2. The exact form: keep the console's waterfall loops as loops of ours on RDNA 1, with the
   helper-safe first-lane read the ballot gives (`helper_reads_own`), so that views picked per
   pixel within a wave stay right.
