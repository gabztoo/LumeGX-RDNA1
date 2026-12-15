# Lighting and Rendering Investigation

**Status:** research notes; not a claim that the listed visual issues are fixed.  
**Snapshot:** OpenCode read-only investigation recorded on 2026-12-15.  
**Target:** AMD Radeon RX 5700 8 GB (RDNA 1), with the fork's existing RDNA 1 compatibility path.

This document records what was actually inspected, what the evidence supports, and what remains unproven. It is intended to keep future shader and rendering changes evidence-based.

## 1. Visual issues being investigated

The reported in-game symptoms are:

- Indoor scenes can be excessively dark.
- Some furniture and the player character appear much brighter than the surrounding room, including daytime interiors.
- Glass surfaces can be strongly overexposed; terrarium glass is the clearest reported example.
- Small white points or specks appear in space in some scenes and can change with camera movement.

These are observations from gameplay, not yet mapped to specific shaders or passes. A visual symptom alone does not identify its cause.

## 2. Existing RDNA 1 rendering path

The upstream-derived RDNA 1 path works around missing D3D12 features on RDNA 1, including mesh shaders, barycentrics and hardware ray tracing.

Relevant existing behavior documented in the source tree:

- Mesh programs can be run through the mesh-record path.
- Barycentric inputs are supplied through a geometry stage.
- Ray-query and acceleration-structure workarounds are used on hardware without the required ray-tracing support.
- An ambient-fill path is used as a stand-in for ray-traced bounce lighting.
- Ray-tracing reflection misses can be scaled down.

Relevant code areas identified during the source review:

- `crates/larp-gpu/src/ambient.rs` — ambient fill and related ray-miss/filter/combine paths.
- `crates/larp-gpu/src/exposure.rs` — exposure calculation and exposure-related limits.
- `crates/larp-gpu/src/pipeline/make.rs` — pipeline creation, special left-out paths and pipeline-key generation.
- `shaders/replace/` — replacement shader sources and their metadata.

The existence of these paths does **not** prove that one of them causes the reported glass, interior or white-speck artifacts.

## 3. Shader cache findings

The inspected runtime cache directory was `cache/shaders`.

Observed facts from the investigation:

- 22,894 files were counted in the inspected cache directory (approximately 919 MB).
- The inspected files began with the `VSH1` entry signature.
- One examined entry had this layout:
  - bytes 0–3: `VSH1`;
  - bytes 4–7: stage value;
  - bytes 8–11: payload length (little-endian);
  - bytes 12 onward: a DXBC container.
- In the examined example, stage value `4` maps to Vertex in the source's stage mapping.
- The source code uses a content-addressed cache layout of `<first-two-hex>/<remaining-hex>`.

The source review found that the cache key is derived from the converter identity, a separator, a version value and the input bytes. Therefore a cache filename should not be assumed to equal a shader-dump hash. A direct filename-to-dump-hash lookup is not a valid correlation method.

The stage counts observed in that cache snapshot were:

| Stage | Files |
|---|---:|
| Pixel | 13,457 |
| Compute | 8,271 |
| Vertex | 1,166 |
| **Total** | **22,894** |

These counts describe that inspected directory snapshot only. They do not prove that the game uses no other shader stages; for example, some stages may be represented through translated paths.

## 4. Pipeline cache findings

The inspected `cache/pipelines` directory contained these artifacts:

| Artifact | Observed information |
|---|---|
| `created-pipelines.bin` | About 53 MB; signature `VICPSOS1` |
| `created-shaders.bin` | About 196 MB; signature `VICPSHD1` |
| `blobs/` | 77,366 files, about 73 MB; checked blob began with `VICBLOB1` |
| `drawn-pipelines.txt` | 6,905 lines in the inspected snapshot |

The source code in `crates/larp-gpu/src/pipeline/created.rs` documents the purpose and record structure:

- Pipeline creation records store shader stages and their container hashes, together with graphics-state subobjects.
- Shader container data is stored separately in `created-shaders.bin`.
- `drawn-pipelines.txt` records graphics pipeline keys requested by draws.
- Compute dispatch keys are tracked separately.
- The source defines a 6,000-entry cap for the retained drawn-pipeline list. The observed 6,905 lines are a snapshot count and should not be silently treated as 6,905 unique active pipelines.

The pipeline key is generated in `crates/larp-gpu/src/pipeline/make.rs` by hashing, in order, each shader stage name and container hash, followed by the textual description returned by `GraphicsState::describe()`. Thus the key is not simply a shader hash.

The record format inspected in source is length-prefixed. The record body contains a shader count, per-shader stage plus an 8-byte little-endian hash, a state-present flag, and serialized graphics-state subobjects.

### Important limitation

The investigation identified a plausible offline join:

`created-pipelines.bin` → shader stage/hash → graphics state → recomputed pipeline key → `drawn-pipelines.txt`.

However, the exact `GraphicsState::describe()` behavior had not been reimplemented and validated against the stored drawn keys. A complete parser and verified join were **not** produced. Therefore no specific glass draw or material was identified from the pipeline cache.

An ASCII search for shader hashes in the binary cache files was attempted. That search is not valid evidence of absence because the pipeline records store hashes as binary little-endian integers, not necessarily as ASCII hex strings.

## 5. Shader dump inventory and translation evidence

The investigation brief referred to 207 shader dumps in `C:\\LumeGX-shader-dump`. During the later inventory, the directory scan reported 35,826 files:

- 17,891 `.cdxil`;
- 17,891 `.dxil`;
- 43 `.txt`;
- plus analysis summaries and an archive.

The discrepancy between the earlier 207-file count and the later 35,826-file inventory was not resolved. The paired extension counts may represent related versions of shaders, but this was not proven. The investigation did not establish that all 207 originally referenced dumps, or all files in the later inventory, were individually analyzed.

Several individual `larp translate --list` outputs were inspected, including:

- `07e866daa9fbda31.pixel.cdxil`;
- `0c0a37d285ecf485.pixel.cdxil`;
- `0c1eca6cd3b0350e.pixel.cdxil`;
- `0c1ef2458fee6f0c.pixel.cdxil`.

Previously observed replacement-loader statistics were:

- 86 usable replacements;
- 64 with structure-view metadata;
- 5 with interface metadata;
- 0 refused in that particular summary.

These figures describe loader/metadata recognition. They do **not** prove that every replacement was selected and applied during the game run, nor that the resulting rendering was correct.

Keep these outcomes separate when reading translation logs:

- **DXIL emitted** — the translator emitted DXIL.
- **Validated** — validation was reported as successful; zero must not be interpreted without the corresponding diagnostic.
- **Pipelines created** — a host pipeline was created.
- **Rendered correctly** — requires an in-game visual test and is not established by the previous three statuses.

## 6. Shader candidates: what is and is not established

| Identifier | Evidence found | What it does not prove |
|---|---|---|
| `cad3ecfdcdcf2a7d` | Connected in source to the `AMD_GLASS_PREPASS` special path for breakable glass. | It is not proof that this is the terrarium's ordinary glass pixel shader or the cause of its overexposure. |
| `dbdbf36298727135` | Candidate named `TraceShadowRays_FullAdaptive`; a translation/replacement attempt was reported as unsuccessful/refused. | The exact refusal cause and any connection to glass, white specks or exposure were not established. |
| `0e64f14fae060d04` | Replacement source identifies `CS_TraceShadowRays_Quarter`. | This is a compute shadow-ray path, not evidence of a glass shader. |
| `7c649c422f6208e4` | Replacement source is a final composite path involving exposure, tonemapping, LUT and bloom. | Its presence does not establish that it causes a particular scene's brightness problem. |
| `c3f65a5eb6b8cbb3` | Identified as a depth-slice binning path. | No direct connection to the reported visual artifacts was established. |

Shader names and source comments are useful leads, not proof of the material rendered by a particular draw.

## 7. Confirmed vs. unconfirmed conclusions

### Confirmed by the inspected source or artifacts

- The shader cache uses a `VSH1` entry format with a stage field and payload length.
- Pipeline cache files have the signatures listed above.
- Pipeline records include shader stage/hash information and graphics-state data.
- Drawn pipeline keys are tracked separately.
- Pipeline keys include shader stage/hash data and a graphics-state description.
- The investigated source contains ambient-fill and exposure-related rendering paths.
- The named shader candidates have the source associations listed in the table above.

### Not yet demonstrated

- Which pipeline actually draws the terrarium glass.
- Which pixel shader shades that glass in the problematic scene.
- Whether the overexposure comes from material shading, blending, reflection, exposure, bloom, tone mapping, or an interaction between passes.
- Which shader or resource causes the floating white specks.
- Whether the `dbdb...` replacement refusal is relevant to the visual artifacts.
- A complete mapping from all shader dumps to shader cache entries and drawn pipelines.
- A successful visual fix or a measured performance improvement from a lighting change.

## 8. Next investigation steps

The next work should remain read-only until a candidate is supported by evidence.

1. Reconcile the 207-dump inventory with the later 35,826-file inventory. Record paths, extensions, sizes and hashes; do not assume that paired `.cdxil` and `.dxil` files are unique shaders.
2. Implement a parser for `created-pipelines.bin` from the exact source format. Validate record boundaries and stage/hash decoding.
3. Reproduce `GraphicsState::describe()` exactly and verify recomputed keys against entries in `drawn-pipelines.txt`.
4. Join drawn pipeline keys to shader stage/hash records. Inspect blend state and render-target formats to shortlist transparent draws; do not label a draw as glass based on blending alone.
5. Correlate shader hashes with the stored shader containers and dump files using the correct binary representation and/or exact cache-key algorithm.
6. Capture a controlled in-game run in the affected terrarium scene. If available, use diagnostics that associate draws/pipelines with shader entry names and resources.
7. Only after identifying the relevant draw, inspect its shader inputs, texture/resource bindings, blend state and neighboring passes.
8. Change one rendering variable at a time. Preserve a known-good build and compare the same camera position, scene, time of day and settings.
9. Record build status, runtime logs, screenshots and FPS/frametime before claiming a fix.

## 9. Test matrix

Use the same settings and camera position for before/after comparisons.

| Scene | What to inspect |
|---|---|
| Terrarium glass | Glass brightness, transparency, reflections and background visibility |
| Daytime interior | Shadow detail, exposure, white clipping and light balance |
| Character and furniture indoors | Whether objects are brighter than their surroundings |
| Windows and reflective surfaces | Reflection intensity and clipping |
| Open outdoor area | Whether an interior lighting change breaks daylight |
| Populated area | Frame time and performance regressions |

Do not combine several shader or lighting changes in one test. A successful build is not a successful visual fix.

## 10. Safety and scope

- Do not delete or rewrite the user's shader or pipeline caches as part of analysis.
- Do not overwrite the working `larp.exe` or the active `bin/shader-replace` directory during investigation.
- Keep experimental changes on a separate branch and make them independently reversible.
- Do not claim a visual fix without an in-game test on the target RDNA 1 hardware.
- This repository contains no game files or proprietary game assets. Use only files supplied by the user and respect the upstream project's license.
