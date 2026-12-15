# LumeGX-RDNA1 — RX 5000 Rendering & Lighting Research Fork

An experimental AMD RDNA 1 fork of [LumeGX-RDNA1](https://github.com/gabztoo/LumeGX-RDNA1), focused on keeping the game renderer working on Radeon RX 5000 cards and investigating visual problems in lighting, materials, reflections and transparency.

The immediate research target is the **Radeon RX 5700 8 GB**. The goal is not simply to raise FPS or apply a global brightness filter: it is to identify the rendering passes responsible for specific artifacts and make small, testable fixes without breaking the working RDNA 1 compatibility path.

> **Research status:** this fork is being used to investigate rendering and lighting. The reported glass, interior-lighting and white-speck problems are not yet confirmed fixed. A shader name, successful translation or pipeline creation is not proof of a correct in-game result.

This repository contains no game files or proprietary game assets. You must provide your own game files. This project is not affiliated with or endorsed by the game developer or publisher.

[![Discord](https://img.shields.io/badge/Discord-LumeGX-5865F2?logo=discord&logoColor=white)](https://discord.gg/Yhd4Q4PBFr)

**Join the [LumeGX Discord server](https://discord.gg/Yhd4Q4PBFr)** for help, bug reports, performance talk and release news (English and Portuguese).

---

## Project goals

### 1. Correct lighting and exposure

Investigate and, where evidence supports it, improve:

- overly dark indoor scenes and loss of shadow detail;
- furniture or the player character appearing much brighter than the room;
- overexposed glass, especially the terrarium glass walls;
- excessive reflections, bloom or brightness clipping;
- small white points/specks that appear in some scenes and may change with camera movement.

The intention is to preserve believable lighting across interiors and outdoor scenes, not to make every scene brighter.

### 2. Preserve RDNA 1 compatibility

Keep the existing workarounds needed by Radeon RX 5000 cards, including the paths for hardware features unavailable on RDNA 1:

- mesh shader compatibility through mesh records;
- barycentric compatibility;
- ray-tracing-related fallbacks and the ambient-fill path;
- the RX 5000 GPU-hang workaround.

These compatibility paths are foundational. Lighting experiments must not silently remove or destabilize them.

### 3. Maintain performance without sacrificing image quality

Performance work remains relevant, but it must be measured separately from visual changes. A lighting fix should not be described as an FPS improvement unless frametime/FPS measurements support that claim.

---

## Current visual investigation

| Reported symptom | Current status |
|---|---|
| Dark interiors | Investigating; ambient-fill and exposure code paths are relevant, but the cause is not isolated |
| Bright character and furniture indoors | Not yet mapped to a specific shader or pipeline |
| Terrarium glass overexposure | Not yet mapped to the glass material's actual draw and pixel shader |
| Floating white specks | Cause not identified |
| Reflection / bloom / exposure interaction | Candidate area for investigation, not a confirmed root cause |

The evidence collected so far is documented in **[Lighting & Rendering Investigation](docs/lighting-investigation.md)**. That report separates confirmed file/source facts from hypotheses and lists the next read-only analysis steps.

### Important shader leads

A few identifiers are worth investigating, but none is a proven fix:

- `cad3ecfdcdcf2a7d` is associated with the `AMD_GLASS_PREPASS` special path for breakable glass. This does **not** prove it is the terrarium's regular glass shader.
- `dbdbf36298727135` is associated with a `TraceShadowRays_FullAdaptive` candidate; a replacement attempt was reported as unsuccessful. Its connection to the visual artifacts is unknown.
- `0e64f14fae060d04` identifies `CS_TraceShadowRays_Quarter`, a compute shadow-ray path, not a glass shader.
- `7c649c422f6208e4` is a final-composite candidate involving exposure, tonemapping, LUT and bloom. Its presence does not establish that it causes the observed overexposure.

Do not edit these shaders based on their names alone. First establish which pipeline is actually drawn for the affected material.

---

## RDNA 1 rendering background

The RX 5000 / RDNA 1 cards lack several D3D12 features used by the console's rendering path. The existing compatibility layer supplies alternatives.

| Feature unavailable on RDNA 1 | Existing compatibility approach |
|---|---|
| Mesh shaders | Mesh programs are translated through a compute-based mesh-record path |
| Barycentrics | A geometry stage supplies the required barycentric inputs |
| Hardware ray tracing | Ray-query / acceleration-structure workarounds and fallback rendering paths are used |

The source also contains an **ambient-fill** path intended to stand in for ray-traced bounce lighting, plus controls for ray-miss scaling and exposure behavior. These are existing renderer mechanisms, not proof that the reported artifacts have already been corrected.

See [CLI & Environment Variables](docs/environment-variables.md) for the exact switches and defaults, and [RX 5700 XT GPU hang investigation](docs/rx5700xt-records-hang.md) for the RDNA 1 stability work.

---

## Research rules

Changes in this fork should follow these rules:

1. **Identify before editing.** Connect the visible artifact to a real draw/pipeline and its shader/resource bindings before changing HLSL or renderer logic.
2. **Separate evidence from hypotheses.** Record the source file, function, shader hash, pipeline key, runtime log or screenshot supporting each conclusion.
3. **Keep experiments isolated.** One shader or rendering change per test.
4. **Preserve a known-good build.** Do not overwrite the working executable, active shader replacements or user cache during investigation.
5. **Test in the game.** DXIL emission, validation and host pipeline creation do not prove correct rendering.
6. **Compare like with like.** Use the same scene, camera position, time of day and graphics settings for before/after screenshots.
7. **Measure performance separately.** Record FPS/frametime and GPU/CPU behavior so a visual improvement does not hide a performance regression.
8. **Do not claim a fix prematurely.** A change is fixed only after a reproducible in-game test.

### Planned investigation order

1. Reconcile the original 207-dump inventory with the later directory scan that reported 35,826 files.
2. Parse the pipeline cache and validate the mapping between created pipeline records and drawn pipeline keys.
3. Identify the actual transparent/glass draw in the terrarium scene.
4. Trace its pixel shader, blend state, textures/resources and neighboring passes.
5. Investigate interior lighting and white specks independently.
6. Implement and test minimal, reversible changes.

---

## Hardware and test target

Primary test target:

- **GPU:** AMD Radeon RX 5700 8 GB (RDNA 1)
- **Resolution:** 1920 × 1080
- **CPU:** Ryzen 5 5500
- **RAM:** 32 GB
- **OS:** Windows 11

Other RX 5000 cards may behave differently. Results should always include the exact GPU, driver, game settings and build revision.

---

## Building

Requirements and detailed build steps are maintained in the upstream-derived source documentation. The basic release build command is:

```powershell
cargo build --release -p larp
```

The build also compiles replacement shaders into `target\\shader-replace`. Follow the existing RDNA 1 runtime setup instructions before launching; do not assume that copying `larp.exe` into an empty folder is sufficient.

Useful references:

- [CLI & Environment Variables](docs/environment-variables.md)
- [Setup and Quick Start](docs/setup-and-quickstart.md)
- [Troubleshooting and Crashes](docs/troubleshooting-and-crashes.md)
- [CHANGELOG](CHANGELOG.md)

---

## Upstream and credits

This is a research fork of [gabztoo/LumeGX-RDNA1](https://github.com/gabztoo/LumeGX-RDNA1). The upstream project and its contributors provide the underlying RDNA 1 compatibility work. This fork's purpose is to investigate and improve rendering behavior while preserving that foundation.

See [LICENSE](LICENSE) for licensing information. Retain the applicable upstream notices and attributions when redistributing modified source.
