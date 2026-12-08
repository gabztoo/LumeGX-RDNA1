# Old Wolf v0.3.3: what applies to larp-amd

Read: [bymsec/victory-rx580](https://github.com/bymsec/victory-rx580) tag `v0.3.3` (`79a8f7a`), source only, nothing
built or run. Old Wolf is a VIctory fork for the RX 580 (no mesh shaders, no ray tracing), so nothing cherry-picks;
it runs the same game build as ours (`b99f876b…`: its `crates/victory-game/src/lib.rs:23`, ours
`crates/larp-game/src/lib.rs:26`). Our side: `lumegx` at `8718941`. Program names come from the list of our build's
programs (`all-names.txt`, made by translating `shaders.rpf`).

| Item | Old Wolf's cause and fix | Same problem here? | Ported |
|---|---|---|---|
| 1. Trees and leaves vanish every few seconds | its own threads raised above the title's; fix: back to normal | no | nothing |
| 2. Hand-written shaders (`shader_replace`) | 21 machine-lifted HLSL files for VIctory's heap layout | all 21 programs are in our build; the files do not fit our layout and are dangerous here | nothing |
| 3. Glowing eyes, wet floors indoors, white squares | interior mask, rough-specular clamp, NaN guard; squares were its own barrier shortcut | partly: ours handles smooth reflections only, everywhere | NaN/Inf guard (`LARP_RT_FINITE`) |
| 4. Dark screen looking down; half-rate shadows | guards on its screen-estimated ambient; half-rate shadows off by default | no | nothing |

## 1. Trees and leaves vanishing

**Old Wolf.** `4209798` ("12-08 regression fixes"), `crates/victory-gpu/src/cores.rs:433-452` and `:538-552`. On 12-07
it raised the threads a frame waits for (`victory-submit`, `-heap-sync`, `-records`, `-views`, `-list`) to
`THREAD_PRIORITY_HIGHEST` (`VICTORY_CRIT_PRIORITY=2`) and the submit helpers to `ABOVE_NORMAL`
(`VICTORY_HELPER_PRIORITY`). On an i5-9600K (6 cores, 6 threads) that starved the title's own normal-priority threads:
leaves and clothing patterns vanished for about 0.5 s every few seconds and trees swayed in jerks. A source bisect found
it; both switches went back to off.

**Here: not the same cause.** No thread of the layer runs above normal except the XMA decoder:

- normal (never raised): relay, land, late-wait (`crates/larp-gpu/src/host.rs:5801-5810`), wide (`shadow.rs:870`),
  textures (`texevents.rs:971`);
- lowered: reaper `host.rs:1040-1048` (below normal), blob writer `pipeline/blobs.rs:593-598` (below normal), pipeline
  workers `pipeline/make.rs:1695-1732` (below normal or lowest, raised back to normal at most, `make.rs:524-533`),
  shader check `shader_cache.rs:333-337` (lowest);
- the XMA decoder, `crates/larp-hle/src/modules/audio.rs:1153-1179`: `LARP_XMA_PRIORITY`, default +1 (above normal). One
  thread, not Old Wolf's five plus helpers. Its comment (`audio.rs:1155-1158`) says the GPU's helper and submission
  threads run above normal through `LARP_HELPER_PRIORITY=1`; no such switch exists in this tree, so the reason given for
  the default is stale;
- the title's own `SetThreadPriority` calls reach Windows unchanged (`larp-hle` hooks only affinity and `CreateThread`,
  `crates/larp-hle/src/modules/placement.rs:511`).

Old Wolf's other "models vanish" fixes, checked too:

- `VICTORY_MESH_SLOT_MB` (`victory-gpu/src/host.rs:82-95`): an emulated mesh draw's groups past an 8 MB slot were dropped
  without a word. Ours runs a dispatch whose records do not fit in parts (`crates/larp-gpu/src/meshrecords.rs:1-8`,
  `:27-35`): nothing dropped.
- "AMD tree flicker" (`e95a569`): unaligned raw twins of a list's views were left null, the tree culling's lists among
  them. We have no such twins: a raw view starts on the 16 bytes below and the shader adds the shift
  (`descriptor/host.rs:2429`), written for heap slots and list (staged) slots alike (`descriptor/stage.rs:1748`, `:1996`).

**Plan.** Nothing to port. If leaves do vanish on the RX 5700 XT, the first A/B is `LARP_XMA_PRIORITY=0` (risk: the
audio stutter of #1970 may come back). The stale comment can be corrected any time.

## 2. Hand-written shaders (`shader_replace`)

**Old Wolf.** `4209798` (17 files) and `591b5e5` (4 more) in `shaders/replace/`, loaded by its `shader_replace.rs`
(adapted from larp's), on by default, live switch `@shader_replace`; RX 580 still camera 7.3 to 8.4 fps, GPU 20 ms less
a frame. They are not hand-written: every file starts "Auto-lifted & GCN-optimized HLSL replacement", lifted by a tool
that is not in the repository from the console's GCN code.

All 21 are programs of our build:

| Hash | Program | Ours |
|---|---|---|
| `22f4971293b8fdcc` | `CS_TAA2_Resolve` | translated |
| `2dc364df5d3278b8` | `CS_FinalGather_0_1_1_0` | translated |
| `940c2635dc1312f4` | `CS_FinalGather_1_1_1_0` | translated (`ambient.rs` takes the G-buffer colour from its views) |
| `577248728544d74b` | `CS_ApplyCombinedDeferred` | translated (`ambient.rs` fills behind it) |
| `34fb51b8a0312e82` | `CS_ScreenProbes_TemporalResolve_ReflectiveCaustics` | translated |
| `39f0e9aeb156a61c` | `CS_ScreenProbes_ActivateRays` | translated |
| `8cb27ccf2d50c606` | `CS_ScreenProbes_RadianceSpatialFilter` | translated |
| `f22a76fcb967ee59` | `CS_ScreenProbes_TraceRays_RayBinning_BVH_Mixed_ShaderBinning_WithFar` | **our own replacement** |
| `c7feccae4e01e454`, `8bbcbda6008eaa37`, `776d835da5ffa646`, `87df99711607dd60` | `CS_Gather_Classified_0`, `_2`, `_18`, `_19` | translated |
| `7c1419b5888b6d38` | `CS_Gather_Classified_4` | **our own replacement** |
| `6697dff15287e544`, `e71c92f2a86c8760` | `CS_GatherRaymarchedLocalLightsClassified16`, `24` | translated |
| `982f3cccd5c04294` | `CS_ReconstructRaymarchClassifiedNoAlpha` | translated |
| `5cf00dc39042edaf` | `CS_GenerateShadowMasks_Checkerboard_NoHair` | translated |
| `be6ce5d849d51127` | `CS_ShadowRenderTiledCascadesCB` | translated |
| `a3d1a26ad0c8c2cd` | `CS_GeneratePrecisionVolume` | translated |
| `a1f6cdf8874960a9` | `CS_DistanceWindowEmissivesCulling` | translated |
| `8f9eb68d0c6dd5cf` | `CSComputeSkinningRigidVelocity` | translated |

**The files do not fit our layer, and must not be copied into `shaders/replace/`.** They compute view heap indices
straight from the console descriptor's address: `min(address >> 5, 2^21 - 1)` for a typed view and
`(address >> 5) | 2^21` for a raw twin, VIctory's AMD heap layout (Old Wolf's own `bundled_nvidia_layout_compatible`,
`shader_replace.rs:365-398`, refuses them on any other layout). We read a table through its list of host slots in
`t252`, title slots end at 606,782 and the heap has 1,000,000 views (`shaders/replace/README.md`, "Descriptors"): index
2^21 + n is past its end. Our check (`crates/larp-gpu/src/shader_replace.rs:458-509`, bindings a subset of the
translation's) would **accept** them, since they bind only `b0 space0`, samplers in `space0` and
`ResourceDescriptorHeap` (one file also `t254`/`u253 space1`, title memory in both layers); they would then read past
the heap. On RDNA 1 that is a likely device removal, and here hangs
have taken Windows down.

**Plan.** Not ported. The gain needs these programs lifted again for our interface (`t252` lists, `t253` shifts, our
user-data dwords): large work, high risk, one A/B run each. Measure first with `LARP_CARD_TIMES=1` which of the 19 cost
the most on the RX 5700 XT. A replacement keeps the program's hash, so `ambient.rs`'s hooks on `577248728544d74b` and
`940c2635dc1312f4` would keep working.

## 3. Glowing eyes and wet floors indoors; white squares in reflections

**Old Wolf.** `6f69333` (`@floor_gloss_fix`), `644f1c2`, and for the squares `4209798`:

- depth slot: its screen-probe stand-in read the stencil, `(0, 464)` of `CS_ScreenProbes_TemporalResolve`, as depth; now
  `(0, 688)`. A bug of its own stand-in.
- interior mask: Scene Stencil bit 3 (`0x08`, interior), an `X32_TYPELESS_G8X24_UINT` view at `(0, 464)`, cached at
  160x90. Every correction below applies only where it says interior (blended in from 0.20 to 0.55).
- rough specular: the screen probes' rough-specular light (R9G9B9E5 image, `(1, 160)`, `(1, 168)` for the `_CB`
  variant) bounded indoors at 1.7 times a local light estimate, sky-blue tint swapped for the room's.
- smooth reflections: `CS_TemporalResolve{,1,2}_Opaque*` output bounded the same way (2.0 times).
- garbage: NaN or infinite texels, and magenta ones (`g < 0.5 * min(r, b)`), set to zero.
- `644f1c2`: depth and stencil read at the image's own size (half-size reflections, checkerboard).
- white squares: `VICTORY_TEX_BARRIER_TARGETED` back off (`list.rs:2609-2628`): its translation of texture barrier
  groups into per-texture transitions let a texture be read before its write was ordered.

**Ours** (`crates/larp-gpu/src/ambient.rs` at `8718941`, before the ports below): a fill behind `CS_ApplyCombinedDeferred` (`:55`, `:450-472`); reflection
hit shading left out, the reflections' colour scaled by `LARP_RT_MISS_SCALE` 0.25 behind `CS_RayMiss` and cleared behind
`CS_SpatialFilter` (`:68-82`, `:269-280`, `:380-447`).

**What theirs adds:**

1. An interior mask. Ours scales the misses everywhere, outdoors too (the outdoor look has not been checked): car paint,
   windows and wet roads outdoors reflect a quarter of the sky.
2. A fix for the screen probes' rough specular, which ours does not touch. With empty walks every probe ray misses, so
   on rough floors indoors that light is the sky's: the likely source of any wet-floor look left.
3. A guard against NaN and infinity in the images it rewrites.

Not for us: the depth slot (their stand-in), the magenta filter (it would also remove magenta neon), the barrier fix (our
barriers pass the title's texture barriers as texture barriers of the same textures, `barriers.rs:1-17`; there is no
shortcut to undo).

**Plan:**

- Guard: **ported**, `LARP_RT_FINITE` (on; `0` off). In our own scaling pass behind `CS_RayMiss` a texel holding an
  infinity or NaN becomes black instead of scaled, so the spatial filter and temporal resolve do not spread it. Finite
  texels are unchanged; our runtime pass, not the shader cache. Risk: very low. No evidence yet that such texels occur.
- Interior mask for `LARP_RT_MISS_SCALE`: **implemented**, `LARP_RT_MISS_INTERIOR` (on; `0` off) and
  `LARP_RT_INTERIOR_BITS` (8). A shader view of the stencil plane (title view format 22 or 47) is made on the
  depth-stencil texture itself (`descriptor/host.rs:3293-3330`; the R8 twin is for unordered views only), so
  `draw.rs` `readable` hands that texture and view format to `ambient::stencil_read`. Behind the first dispatch in a
  frame that read the stencil of such a texture of the reflections' shape (the title has the plane readable there), a
  pass of ours counts, per 2 x 2 texels, those with the bit (a byte a cell, 4 MiB buffer); the scaling behind
  `CS_RayMiss` reads the cell under each pixel at the stencil-to-reflections size ratio (`644f1c2`'s lesson) and
  blends the scale from full inside to none outside. No mask yet, or `0`: scaled everywhere, as before. The first
  game test (play25) chose the stencil by size alone and took a 1024 x 1024 one read in the menus, not the scene's
  (1120 x 624, reflections 560 x 312); the choice is now by the reflections' shape. The second test (play26) took the
  scene's stencil (1120 x 624, R32G8X24) and still showed shining eyes and a beach in the glasses in the interview
  room: bit 3 is not set on those faces (peds may not carry it, or it does not mean inside here). So the mask is off
  by default (`LARP_RT_MISS_INTERIOR=1` turns it on) and `show` tints the scene green where it says inside: one run in
  it tells whether the walls carry the bit (then a frame-wide "the camera is inside" share can stand in for the
  faces) or not (then the bit is not Old Wolf's "inside" here, and `LARP_RT_INTERIOR_BITS` can try others).
- Rough specular: first confirm in a run that the floors come from it (a sweep on that image, as
  `LARP_RT_MISS_SWEEP`); then scale the R9G9B9E5 image behind `CS_ScreenProbes_TemporalResolve` on interior pixels.
  Medium risk; needs the mask.

## 4. Dark screen looking down; half-rate shadows

**Dark screen guard.** Old Wolf `7def546` (`@ambient_safe`, "Dark screen guard" in its menu): its ambient stand-in takes
the light around from the screen, so looking down at dark ground pulled it, and every shade, to black or brown. The guard
follows upward jumps only, keeps a floor of 0.04 and scrubs NaN. **Here: no.** Our fill is a constant times the pixel's
own colour and occlusion (`ambient.rs` `SOURCE`), nothing from the rest of the screen and nothing kept across frames.
Nothing to port.

**Half-rate shadow maps.** Old Wolf `52be671` took `VICTORY_HALF_SHADOW` from spoffer/larp-gtx-edition `e97fe39` (draws
to a square depth-only target of 256 or more skipped on odd frames, `draw.rs:5960-5978`); `f94f485` turned it off by
default because character shadows flickered. **Here: no.** larp-gpu skips no draws by frame parity. Do not port it.

## Done here

- `ambient: LARP_RT_FINITE` (separate commit): the guard above, a test that the pass's two programs compile, the switch
  in `docs/environment-variables.md`.
- `ambient: LARP_RT_MISS_INTERIOR` (separate commit): the interior mask above, tests for its program, its rows and its
  view formats, both switches in `docs/environment-variables.md`.
- Not done: no game run, so nothing here is checked on screen.

Follow-ups outside these four items: Old Wolf lowers the title's "highest" threads
(`VICTORY_TITLE_HIGHEST`, `VICTORY_TITLE_PRIORITY_MAX`, its `victory-hle/src/modules/kernel.rs:428-497`) against
2-17 s stalls on 6-core CPUs; worth a look for the 4-core i3-10105 if stalls show.
