# Changelog

Changes of this fork (`iceboerg00/larp-amd`) on top of [gamingwithhomie/larp](https://github.com/gamingwithhomie/larp).
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added
- **Counts by the title's render phase** (11/12/2026, diagnostics): `LARP_PHASE_COUNTS=1` prints per frame each
  phase's draws, mesh dispatches, indirect executions and dispatches, its recording threads' time and the part
  of it they ran, and per recording thread its time in phases; with `LARP_CARD_TIMES` the card's time by phase.
  On an i3-10105 the eight recording threads ran only 31 to 53% of their time in phases: the processor, not one
  thread, sets the frame. Device-removed reports now carry the addresses a batched mesh records command reads.
- **Four storage workers on processors of 5 to 8 threads, from the LumeGX launcher** (11/12/2026): the
  layer starts one DirectStorage worker per logical processor (8 on an i3-10105). In one run on that PC
  with an RX 5700 XT, 8 workers and 4 taking reads in turn every 10 s (`LARP_DSTORAGE_WORKERS_ALTERNATE`,
  120 windows in the world), 4 served the same bytes (some 268 MB a window) in half the workers' time
  (6.5 to 3.6 s a window), reads waited less for a worker (50 to 36 ms on average) and the slow windows
  were faster (90th percentile 99 to 82 ms). The median frame moved -0.7%, inside the noise. The launcher
  now asks for 4 on a PC with 5 to 8 logical processors (VODKA runs 4 on PCs with 16 GB or less); a
  bigger processor keeps one per thread, as nothing was measured there. `extra` still overrides it.
  `LARP_DSTORAGE_WORKERS_ALTERNATE=<n>` (with `LARP_DSTORAGE_WORKERS_LOW`) is the measuring switch.
- **The mesh records' batch flush asks for a command signature once per run of equal keys** (11/12/2026):
  `flush_mesh` asked `batch_signature` (a mutex and a linear search) for the signature of every item's
  compute and draw ExecuteIndirect, some 7,000 to 8,000 calls a frame in the street, though most items
  have the key (root signature, root parameter, draw or not) of the item before. Each loop now keeps the
  last key and signature for the length of one flush and answers an equal key from it. In two 4-minute
  runs on an RX 5700 XT, with the old and the new path alternating by frame-rate window (windows of
  3,000 draws a frame and more, 13 and 17 adjacent old/new pairs), the step row of `LARP_MESH_STEPS`
  fell in every pair: 4.1 to 5.3 ms a frame with the old path, 0.9 to 1.0 ms with the new (paired
  difference -2.8 ms, sd 1.4, and -4.1 ms, sd 2.4). The frame time is inside the noise (adjacent
  windows differ by 15 to 20 ms, sd), so no gain in frame rate is claimed. `LARP_RECORD_SHORTCUTS=old`
  gives the old path back; `LARP_RECORD_SHORTCUTS_ALTERNATE=<n>` alternates them for measuring.
- **The title's own crash reports in the logs' zip** (10/12/2026): `larp zip-logs` adds the newest
  three `data\<title>\temp\*.crash.log`, which the title's Breakpad writes at each crash (some 2.5 KB:
  the script program running, the mission and its stage, the animated scene, the player's position).
  A crash inside the title's script interpreter (`+0x3de5030`, `+0x3de5cea`, LumeGX-RDNA1 #7, #8)
  names nothing else. The minidump beside them is left out.
- **HelixSR's Preset K as the DLSS network in the LumeGX launcher** (10/12/2026): once HelixSR's
  setup has built its optional Preset K (NVIDIA's DLSS 4 transformer network, `--preset-k`) into
  `bin\helixsr\k`, the Quality page shows a DLSS network choice: Model E (HelixSR's DLSS network, the
  default) or Preset K, whose DLL is then NGX's core (`LARP_NGX_CORE`). `launcher.ini` keeps it as
  `dlss_model`. Without the folder nothing changes, and a `k` choice falls back to Model E.
- **The title's `clzero` loops run natively on an Intel host** (10/12/2026): `clzero` is the console
  processor's, and on a host without it every zeroing loop of the title's was one illegal-instruction
  exception done by the vectored handler, with a `VirtualQuery` wherever the thread remembered no
  region. A sampled profile of a street on an i3-10105 had about 2.7% of the process's busy samples in
  that path (221 of 9,442 in `VirtualQuery` alone). Before the title runs, the loops of the form the
  handler knows are now replaced by a call to a stub near the image that zeroes the same lines with
  plain 32-byte stores (`larp_loader::clzero`; 6 of 6 loops in this build); afterwards the profile has
  none of those samples. Other `clzero` sites stay with the handler. `LARP_CLZERO_NATIVE=0` leaves all
  to it. A host with `clzero` (AMD Zen) is not touched.
- **The launcher's recommended settings for cards without mesh shaders** (10/12/2026): with
  HelixSR built, DLSS (at most quality) in place of FSR, as on an RTX card: on the RX 5700 XT DLSS
  quality ran at FSR balanced's frame rate with a cleaner picture (LumeGX-RDNA1 issue 2); without it,
  FSR balanced as before, and the suggestion says where HelixSR is got. A frame-rate cap of 30 in
  place of 40, which these cards did not reach. Streamed textures full on cards of 8 GB (1 level
  down under that), now that the layer takes a level off by itself on a card that stays full (1.0.3;
  taken back, see Fixed).
- **Mesh draw batch in the LumeGX launcher** (10/12/2026): the Advanced page's Draws group picks 32
  (the layer's own), 64 or 128 for `LARP_MESH_RECORDS_BATCH`; `launcher.ini` keeps it as `mesh_batch`,
  and a `LARP_MESH_RECORDS_BATCH` in More variables still wins. For measuring on other processors: on
  an i3-10105 the three gave the same frame rate.
- **A full card says so, and gives up a texture level by itself** (10/12/2026, LumeGX-RDNA1 issue 2):
  with the card's memory more than 128 MB past the system's budget for five seconds in a row (an RX
  5700 XT with FSR Quality at 1080p: 6,996 of 6,803 MB, 4 to 5 frames a second with 150 to 190 ms of
  the card's time a frame, where 20 and 37 MB past ran as under it), the layer takes one level off the
  streamed textures for the run, another 30 seconds later while the card stays full, and says so in
  the log (a warning), under the panel's VRAM row (F9) and in the texture detail's line of the menu.
  With no level left, or on a build where the texture detail does nothing, the warning names what the
  player can lower. `LARP_TEXTURE_AUTO=0` leaves the textures as set and only warns. `settings.ini`
  is not changed. Not run on a card yet: the watch's steps are tested, the thresholds are from that
  one report.
- **F10 settings exported and imported from the new look and the launcher** (09/12/2026): the
  export/import the classic panel had (`settings/share.rs`: F10's options, the menu's and the keys in
  one `.ini`, checked value by value on import) gets its two rows in the new look's Display tab, Menu
  section. `larp.exe settings export --settings <settings.ini> --out <file>` and `settings import
  --settings <settings.ini> --file <file>` do the same with the game not running, and the LumeGX
  launcher's Tools tab calls them from Export... and Import... (Windows' file dialogs), then takes the
  imported values in so PLAY keeps them. The menus' language and the output size are no longer in an
  export (someone else's would land on the player), nor taken from one.
- **DLSS on the RX 5700 XT through HelixSR** (09/12/2026): `LARP_NGX_CORE` names an NGX core to load
  before NVIDIA's, and [HelixSR](https://github.com/lonewolf0622/HelixSR)'s `helixsr.dll` is one (NGX's
  D3D12 exports, DLSS's network run as compute shaders on cards without Tensor Cores). The LumeGX
  launcher finds it in `bin\helixsr\` (the folder HelixSR's setup builds on the PC; not shipped, its
  license and NVIDIA's do not allow it), lists the DLSS modes as "(HelixSR)" and passes the variable.
  On the RX 5700 XT, DLSS Quality (720p to 1080p) at the frame rate FSR Balanced had, and a cleaner
  picture. On a card without NVIDIA's DLSS, the Game tab's status has "DLSS by HelixSR, Get it": after
  a question that says what is fetched from where, NVIDIA's license and the build time, the launcher
  fetches HelixSR 3.4.1's release (SHA-256 pinned), Python, numpy and DXC as HelixSR's setup does (same
  sources and SHA-256, into `%LOCALAPPDATA%\HelixSR`), runs `setup\helixsr_setup.py --no-fg --no-hlx
  --yes` (the network alone; not `helixsr-setup.ps1`, whose game installer would update the games that
  have HelixSR), checks `--status` and puts the built `HelixSR` folder in `bin\helixsr`. The build's
  output stays in `bin\helixsr\setup.log`.
- **Crowd, traffic and draw distance in F10** (09/12/2026, from larpcity a55161f6): a Performance
  tab with live sliders for pedestrian density, vehicle density (the title's density getters'
  results scaled, build 1.0.2.1) and a draw distance scale over the object and grass detail
  distances and the small object cull size (`LARP_CROWD_DENSITY`, `LARP_TRAFFIC_DENSITY`,
  `LARP_DRAW_SCALE`). On the RX 5700 XT the frame grows some 10 ms per thousand draws on the CPU
  and the card alike (play52), so fewer things on screen is the largest lever left.
- **A ceiling for the title's auto exposure** (09/12/2026, RX 5700 XT): rooms in daylight blew out
  white, the exposure opening without the bounce light ray tracing gives them (F10 Exposure -2 put
  them right and darkened the street). `LARP_EXPOSURE_DROP` lowers the upper bound in
  `PS_CalculateExposure`'s constants by some EV, so the title's own shader clamps to it;
  `LARP_EXPOSURE_SWEEP=1` steps 0-5 EV for choosing by eye.
- **LumeGX launcher** (09/12/2026, `apps/larp-launcher`, `crates/larp-net`): Clancy's native
  launcher (ka1qux/clancy-larp v1.6.2, `clancy-launcher` and `clancy-net`) ported: a window for the
  game folder, the options, the downloads (Agility SDK, FSR, DLSS, Intel XeSS frame generation from
  Intel's XeSS SDK v3.0.2 release, checked by SHA-256 and signature) and PLAY. The XeSS picker (2x to
  4x) sets `LARP_XESS_FG` and `LARP_XESS_PATH` (`crates/larp-gpu/src/xefg.rs`, already here). Beside
  `larp.exe` in `targetelease` it uses the layer's own folder (`%LOCALAPPDATA%\larp`: settings,
  pipelines and logs kept) and starts the game as `play-rx5700xt.cmd` does (Series S, stream budget
  2500, `LARP_PIPELINE_HOLD=drawn`, two background workers, the replacement shaders, FSR from
  `binsr`). Its defaults are the RX 5700 XT's (FSR balanced, 40 FPS, sharpening 1, key prompts, a
  framed window), and its recommendation keeps a card without mesh shaders (RX 5000, Vega,
  Polaris, GTX) at FSR balanced and 40 FPS at most. Left out: Clancy's intro skip, screen-size,
  HDR and metrics rows (no such switches in this layer); updates are only offered to a packaged
  folder.
- **Upstream's mouse and keyboard controls, as Larp-Fall's `controls.ini` has them** (09/12/2026):
  the built-in mouse and keyboard (`gameinput::mouse`, `vehicle`, `mapmouse`) brought up to
  gamingwithhomie/larp main: Classic PC / Modern PC / Custom profiles (Classic PC the default: the game's
  own scheme, Space jumps, Shift runs, Ctrl crouches), keyboard driving, mouse buttons Mouse1-Mouse5 as keys, several keys per action, horn /
  radio / headlights at the wheel, walk, aim sensitivity, puzzle stick drag, pilot-seat flight keys
  and `flight_mouse`, the mouse on the world map, and F10 -> Controls (keyboard driving, controls
  mode, the classic menu's rebinding and export / import). Darner's mouse and keyboard stays as the
  other mode: while it is on the built-in one takes no window message; the 1:1 camera hook serves
  whichever is on. Left out: upstream's HUD panels, virtual HUD, Alt+Enter display mode, the
  performance preset and the DualSense rows of F10. Larp-Fall's own `controls.ini` (the Modern
  layout) reads as written: its `sprint` presses A, which this title's Default scheme makes jump.
- **A census of the layer's time by pipeline** (09/12/2026, `LARP_CENSUS=1`): the street on the RX 5700 XT
  is bound by the processor, the layer's recording some 180 ms a frame summed over the title's threads,
  dispatches (1,223 a frame) and indirect executions (5,205) the largest parts. Every ten seconds the log
  names the forty heaviest pipelines and splits an indirect execution's time into its steps.
- **No white glare from windows indoors** (09/12/2026, RX 5700 XT): on a host without ray queries
  the title's local fog volumes (`PS_FogVolumeProxy`) are left out. The haze inside houses lit up as
  if no wall held the sun back, and facing a window or a door the sun came through the whole room went
  white; bloom, glare, flares, volumetric light and the diffusion in-scattering were left out in turn
  without effect (play65-play72), the fog volumes alone took it away (play73) and the world's fog
  stays. `LARP_FOG_VOLUMES=1` keeps them.
- **A sweep over the passes that add light to the finished frame** (09/12/2026, test switch
  `LARP_POST_SWEEP=1`): a house in daylight stood under a white veil with streaks of light on the
  RX 5700 XT, with the ambient fill at 0 and with the exposure 5 EV lower alike (play63, play64).
  Every five seconds one group is left out (fog, the diffusion in-scattering, volumetric light,
  the wide bloom, the glare), named in the window's title.
- **The heap pass can look at its slots on several threads** (09/12/2026, `LARP_HEAP_PASS_THREADS`,
  off by default): the once-a-frame pass over the view heap's buffer views (shaders that pick buffers
  by an index) was 17 ms a frame on one of the title's recording threads (play45: some 800 slots at
  11.5 us, 6,000 copies asked at 0.7 us). On four threads the RX 5700 XT's i3 made it slower (play46:
  26 us a slot, the pass 33 ms), so one thread stays the default. `LARP_RECORD_TIMES` sums the pass
  and its parts.
- **Table lists built from the best of the recent ones** (09/12/2026): a root slot keeps the lists
  of its last four fills (`LARP_TABLE_SHELF`), and a new fill's list is built from the one that names
  most of its records, under the same rules as a build from the list of the fill before. Measured
  before it (play43, the street by car at night, 5-7 thousand draws): of the layer's 199 ms a frame
  over all the title's threads, binds were 124 ms, and lists built at a fill's first bind 43 ms (8,900
  a frame, 4.8 us each). `LARP_RECORD_TIMES` now splits the binds into their parts, the tables by
  how each list was had and the root views by kind.
- **Faster mesh records on the RX 5700 XT** (08/12/2026): the barriers between a part's compute pass
  and its draw name their stages (`LARP_MESH_RECORDS_SYNC`; the street from 12.0 to 13.5 fps, a
  draw part 6.0 to 4.1 us, play31), and the records' buffer is 128 MB by default (a quarter of the
  parts were extra parts of large records; the card's time in the street 70 to 59 ms, play32). With
  `lod_scale` 0.5, now held (larpcity #1937), the same spot went from 14.8 to 18-20 fps.
- **Mesh records drawn indexed** (cards without mesh shaders, RX 5700 XT): the compute form of a mesh
  program also writes an index list, and its records are drawn with one indexed draw, so the card
  shades each vertex of a group once instead of three corners of every primitive the program may
  declare (378 vertex shader runs for a group of 64 vertices and 126 primitives, also for groups it
  culled whole). Programs with per-primitive outputs, or whose pixel shader reads the primitive id,
  keep the plain draw. Measured before it (play27, play28): the street's frame stayed at 83 ms with a
  third of the pixels, and the records' draws were 22 ms of the frame against 15 for their compute.
  Off by default (`LARP_MESH_RECORDS_INDEXED=1`): in play29 the street drew slower with it, 27 ms a
  frame of records' draws against 22, its transitions adding to what costs there, some 3,750 parts a
  frame of about 12 us each whatever they draw. `LARP_MESH_INDICES_MB` sizes the list.
- **Mesh records in a ring** (cards without mesh shaders, RX 5700 XT): each part of a mesh dispatch
  writes its records at a place of its own in the records' buffer, so its compute pass no longer
  waits for the draw before it: one GPU drain a mesh dispatch instead of two. Measured before it
  (play24, `LARP_CARD_TIMES`): the card 90% busy, mesh record draws 19 of the 32 ms named a frame.
  `LARP_MESH_RECORDS_RING=0` keeps the old order.
- **The title's graphics heap written straight into card memory** where the host has CPU-visible card
  heaps (Resizable BAR / Smart Access Memory): no copy-queue copies of the heap (some 28 MB in about
  3,600 copies a frame) and no submission waiting on them; fewer long frames. `LARP_FED_MAPPED=0` keeps
  the copies. From ka1qux/clancy-larp 25f21397.
- **Streaming pause loan**: while the title waits on its streaming pause, the lowered pool budget
  (`--stream-budget`) is raised as far as the title's own budget and given back after, so loading a
  save on an 8 GB card no longer ends in the title's deadlock check (`0x80000003` at `+0x2279daa`).
  `LARP_STREAM_LOAN=0` / `LARP_STREAM_LOAN_PAST_ROOM=0`. From ka1qux/clancy-larp 90e0fa9e, cb4f26e5
  (larpcity PR #2203).
- Device-removed data (`LARP_D3D12_DRED`) turns on by itself for one run after a run that ended in a
  host GPU failure, so the next failure names the commands and the faulting address;
  `LARP_D3D12_DRED=0` keeps it off. From ka1qux/clancy-larp 90dc05b4.
- The card's memory in the log of every build, every 10 seconds and when its use first passes the
  budget: the system's count of the card's own memory and of the PC's memory shared with it, the
  layer's account on the card with its five largest pools, and what of the alias pool's earlier
  placements is still alive (`card memory:` lines, `crates/larp-gpu/src/hostmem.rs`).
- **Graphics cards without mesh shaders** (D3D12 mesh shader tier 0: AMD Radeon RX 5000 / RDNA 1 such
  as the RX 5700 XT, NVIDIA before Turing). Every mesh dispatch was dropped there (no host pipeline).
  The game's mesh programs now run as **mesh records**: each is translated a second way, as a compute
  program whose thread groups write what they output (counts, primitives' indices, per-primitive and
  per-vertex values) into a buffer of ours, then a vertex shader of ours draws those records, one
  instance a group, with the game's pixel shader (`larp_shader::emit::mesh_records`,
  `crates/larp-gpu/src/meshrecords.rs`). Indirect mesh dispatches (ExecuteIndirect) go through the
  argument clamp, which writes each record's parts as a dispatch and a draw. On by itself on such a
  card; `LARP_MESH_RECORDS=1` forces it elsewhere (and makes `larp translate` check the corpus that
  way: all 8,765 mesh programs validate and get pipelines on an RX 5700 XT).
  `LARP_MESH_RECORDS_MB` sets the records' buffer (default 64 MB; a dispatch whose records do not fit
  runs in parts). An indirect mesh dispatch runs at most `LARP_MESH_RECORDS_GROUPS` groups a record
  (default 4,096; the game's largest asked a few hundred): every part a record may take is executed,
  so parts for 65,535 groups made frame lists of tens of thousands of commands.
- **Graphics cards without barycentrics** (`D3D12_OPTIONS3.BarycentricsSupported` false: RX 5000 /
  RDNA 1). The pixel programs that read the console's barycentrics or one vertex's value
  (`SV_Barycentrics`, `GetAttributeAtVertex`) were refused by the driver there (`E_INVALIDARG`, 33
  programs in about 320 pipelines in the first minutes), and their draws dropped. They are now
  translated to read inputs of ours, which a geometry stage of ours writes from the vertex stage's
  outputs: the three vertices' weights (1 at the vertex, 0 at the others, interpolated by the
  rasterizer) and attributes' values at vertices 1 and 2 (`larp_shader::emit::barycentrics_gs`).
  `LARP_BARYCENTRICS=0` forces this on a card that has barycentrics.
- **Graphics cards without ray tracing** (`D3D12_OPTIONS5.RaytracingTier` below 1.1: RX 5000 / RDNA 1).
  The programs whose structure walks become host ray queries (`sites`) made pipelines the driver
  refused there (64 compute programs in the world: ray-traced shadows, GI, reflections, collision
  traces), and their passes were dropped, leaving what they write as it was. Their query sites now
  miss on such a card (no query, no structure view): the passes run and find nothing. Replacements
  that trace with ray queries are not used there. `LARP_RAY_QUERIES=0` forces this on a card that
  has ray tracing.
- `play-rx5700xt.cmd`: starts the game with this build on an 8 GB RX 5700 XT (Series S, stream budget
  2500 MB, `LARP_PIPELINE_HOLD=none`). It points `LARP_FSR_PATH` at `target\release\fsr` when AMD's
  `amd_fidelityfx_loader_dx12.dll` is there (larp v1.2.0's release has the three DLLs in
  `Larp\bin\fsr`): FSR 3.1 then answers the Series S's FidelityFX pick.
- `LARP_PIPELINE_HOLD=none`: the game is not held at its menu; every pipeline is made beside the game
  and a draw whose pipeline is not made yet is skipped until it is. On a 4-core i3 with an RX 5700 XT
  `all` held the menu for over 20 minutes on a first start; `none` reached the world in about 6, but
  each one-time pass of the loading screen waits for its own pipeline on the game's thread, and with
  about 80,000 pipelines to make after a translator change a run was still loading (window not
  responding) after 15 minutes. `play-rx5700xt.cmd` uses `drawn` with two background workers (six
  took the four cores the game needs: a light scene ran at 19 frames a second with six and at the
  30 cap with two).
- `LARP_QUAD_VARIANTS=0` (test switch): draws with a quad sample mask are drawn whole, without the
  quad mask variant of their pipeline (whose pixels killed at the start go on as helpers of their
  quad), and no variant is made at the start.
- `LARP_PS_VIEW_CLAMP=0`, `LARP_RECORDS_BARYCENTRICS=0`, `LARP_HEAP_VIEW=0` (test switches for the
  RX 5700 XT's mesh records hang): pixel programs without view-index clamps (part of the shader
  cache key); mesh records drawn with a pixel program that needs our barycentrics stage left out;
  no heap view, tables' constants read through views made at each bind. None of them ended it;
  `docs/rx5700xt-records-hang.md` records the runs.
- `larp translate`: `LARP_TRANSLATE_ONLY=<hash>,...` translates only those containers;
  `LARP_HOST_AMD=1` and `LARP_HOST_VIEW_LIMITS=<heap>,<title>` (999999,606782 as every host's heaps
  are) translate as the runtime does on such a host, with `LARP_HOST_MAX_WAVE`, `LARP_BARYCENTRICS=0`
  and `LARP_RAY_QUERIES=0` for a card without them (RX 5700 XT).
- `LARP_LEAVE_OUT_NAMED=<part>,...` (test switch): pipelines whose mesh program's name holds a part
  are left out, as `LARP_LEAVE_OUT` does by hash (`Skin` names every skinned ped and vehicle).
- `LARP_INDIRECT_CLAMP=1` (test switch): every indirect record is clamped before it runs, not only
  those of mesh programs run as records.

### Fixed
- **Jason's bathroom (and a trailer in the first mission) no longer removes the device on cards without mesh
  shaders** (11/12/2026): entering the bathroom starts the mirror's reflection, whose stencil prepass
  `95a773fcf109943d` (`MS_VS_TransformD_PositionOnly` with `PS_Prepass_StencilCulling`), run as mesh records,
  read at an address no memory holds and the card was lost (four removals on an RX 5700 XT, reproduced from the
  player's save; issue #11 is the same program). It is now left out on such cards from the start
  (`LARP_MIRROR_PREPASS=1` draws it); nothing was seen missing in the mirror. Ruled out by runs: card memory,
  heap slots reused early, textures read as buffers, its root arguments, the card running behind the title.
  The root cause in the shader is still open.
- **A card that stalls near its budget counts as full** (11/12/2026): the automatic texture drop
  (`LARP_TEXTURE_AUTO`) waited for 128 MB past the budget for 5 s; it now also acts after 2 s within 160 MB of
  the budget with the layer waiting 250 ms or more of each second on the card, the sign of the system paging
  the card's memory. `LARP_TEXTURE_AUTO_STALL=0` leaves this out.
- **The alias pool stays in card memory when the card runs full** (11/12/2026, cards of 8 GB): the pool's
  heaps (the title's render targets and depth buffers) are now at `D3D12_RESIDENCY_PRIORITY_HIGH`, as
  LarpCity (#3789, #4650) and VODKA 0.5.3 have them: at the default priority they were the first thing
  Windows moved to PC memory when a new heap needed room, and the card then waited on them every frame.
  In a run on an RX 5700 XT, each setting change that rebuilds the frame put the card over its budget for
  some 15 s at 2.5 fps and the game came back to 12-19 fps, where it used to stay at ~5 fps until a
  restart; a run with the old priority to compare is still to be made. `LARP_RESIDENCY_ALIAS_POOL=0`
  leaves the default.
- **A GPU crash in a mesh program run as records leaves its pipelines out at the next start**
  (11/12/2026, a player's RX 5700 on LumeGX 1.0.3): entering a trailer in the first mission (the
  pilot's rescue) removed the device three times, each at `95a773fcf109943d`
  (`MS_VS_TransformD_PositionOnly` with `PS_Prepass_StencilCulling`, an interior's stencil prepass) in
  the batch's clamp or compute pass, reading at an address terabytes past any memory. The removal
  learning took the pixel program of the stopped command's note for `no-live-quads-learned.txt`, a
  program the records' compute pass does not run: the next run translated it in the safer form and
  lost the device at the same command. A stop in a pipeline run as records now writes its mesh program
  to `records-leave-out-learned.txt` (in `cache\shaders`), and the next start on a card without mesh
  shaders leaves its pipelines out (`LARP_RECORDS_LEARNED=0` keeps them). With device-removed data on,
  each clamp, compute pass and draw of a batch of mesh records has a note of its own execution's
  pipeline: before, every command of a batch stood under the last gathered execution's note, so a
  batch of several pipelines named the wrong one. Why that prepass reads so far out there is not
  known yet.
- **The launcher suggests streamed textures a level down on cards of 8 GB again** (10/12/2026,
  LumeGX-RDNA1 #6): 1.0.3 suggested full there, leaving the level to the layer's own step
  (`LARP_TEXTURE_AUTO`), which comes only once the card has stayed full. In #6's log an RX 5700 XT at
  full and 1440p stayed over its budget for 40 s through both of the layer's steps (one level, then
  two), and its device was removed 11 s after the second. Under 9 GB the suggestion is 1 level down,
  as before 1.0.3; a launcher folder opened before keeps its choice until the suggestion is asked for.
- **A GPU hang no longer ends the run as "WaterTarget"** (10/12/2026, LumeGX-RDNA1 #4, #5, #6): a
  removed host device refuses every texture made after it, and when the first such texture was one the
  title's CPU reads (the water's targets, at the first cutscene) the run stopped with `copies back: no
  readback buffer ... (WaterTarget): no host copy of the texture`, with no removal reason, no
  device-removed data and no DRED for the next run (#6's log: a 1504x832 texture refused with
  `0x887A0005` at the hang). Before stopping, the copies back now ask whether the device was removed
  and, if so, end as a host GPU failure (`copyback::buffers::before_stopping`); otherwise the crash
  line names the last texture the device refused, its size, format and D3D12 error.
- **A room no longer turns blue and dark when the camera holds no light, on a card without ray tracing**
  (10/12/2026): with no lit surface in view the ambient fill (a share of the light in view) was nothing
  and the title's exposure opened as far as it goes, 6 EV inside the first house, over the haze alone.
  The exposure's upper bound is now held to 3 EV there (`LARP_EXPOSURE_CEILING`), and the fill has a
  floor given as what it shows with the exposure that far open (`LARP_AMBIENT_FLOOR`, 0.1;
  `LARP_AMBIENT_FLOOR_SWEEP=1` to pick one by eye), which fades as the exposure closes. Not yet
  checked in the game.
- **No more white specks on floors indoors** (09/12/2026, RX 5700 XT): on a host without ray tracing
  the screen-space reflections of opaque surfaces are left out (`LARP_SSR=1` keeps them). The
  reflections' filtered colour is cleared there, and their resolve added the raw screen-space hits
  of bright windows on wooden floors and counters. Found by elimination: clearing each of the screen probes' eight images changed nothing (`LARP_RT_PROBE_SWEEP`), leaving the two SSR passes out
  cleaned the floors (play60).
- **Fixes and CPU cuts from larpcity and larp-amd 4.6.1** (09/12/2026, the ones Larp-Fall v3.0.0 lists
  for the RX 5700 XT): enhanced barrier scopes normalized (#2389), sparse unmaps after the copy
  queue's writes (#2378) and the graphics queue behind the copies before tile mappings (issue 698),
  the local placement budget reserved atomically (pull request 727), a reallocated big block's
  entry dropped first (#2537); redundant fixed-function state calls left out (#1557), untouched empty command lists not submitted (#1230, `LARP_OPT_SKIP_UNTOUCHED_LISTS=0` turns it off), small
  GPU-owned host copies placed in shared 16 MB heaps (#1717).
- **Rooms in daylight no longer blow out white** (09/12/2026, RX 5700 XT): the ambient fill that
  stands in for ray-traced bounce light was a constant in the scene's units, and the title's auto
  exposure, which does not measure it, opened over it in rooms a window lights: any fill made them
  white, none left them dark but for the sun's patch (play49). The fill is now a share
  (`LARP_AMBIENT_FILL`, 0.15) of the mean light of the surfaces in view divided by 1 - their mean
  colour (a white bathroom stayed dark where a green kitchen was right at a plain share, play50),
  worked out on the card by a dispatch of ours before it.
- **Keyboard prompts show Darner's keys** (09/12/2026): with mouse and keyboard on, the key caps
  showed the stand-in pad's keys ("press Tab to open the map", where Tab is the weapon wheel and V
  the map in Darner's bindings): the hand-over of the bound keys to the prompts had been lost, and it came before the settings switched mouse and keyboard on. The prompts now ask for the bound keys when
  the icon movie is drawn. The F10 option "Mouse and keyboard (Darner)" has its text in every
  language.
- **Interiors black or washed out on a card without ray tracing** (RX 5700 XT; seen in the prologue's
  interview room). Three causes, one after another:
  - The console's structure walks of the programs not in the site table read title memory where
    nothing builds a structure, and found hits in what lay there (the glasses reflected a beach,
    the bounce light read garbage). On a host without ray queries a node test of title memory now
    answers as a node of an empty structure (`larp_shader` `empty_walks`, `LARP_EMPTY_WALKS`): every
    such walk misses.
  - Four of the local lights' shadow-ray passes (`CS_TraceShadowRays_Full`, `_Half`, `_Quarter`,
    `_Eighth`) did not translate (a structure view picked from the heap by index, read only for its
    address) and were dropped, leaving their shadow mask stale: the room's air and walls took a
    milky veil. With the walks empty that view's address is taken as 0 (an empty structure), and
    the passes run.
  - What remained is the light the title's global illumination bounces into what the sun does not
    reach, which comes from rays alone: everything outside the window's beam was black (a coat rack,
    the clothes on it, frames, a painting: all drawn, the G-buffer has them). A pass of ours behind
    `CS_ApplyCombinedDeferred` adds to each pixel its G-buffer colour times a fill, times the
    title's own screen-space ambient occlusion (its bent cones, made without rays), into the
    shadows only (`crates/larp-gpu/src/ambient.rs`, `LARP_AMBIENT_FILL`, default 0.3 on such a
    card; `LARP_AMBIENT_AO`; `LARP_AMBIENT_FILL_SWEEP=1` steps through fills shown in the window's
    title). Not the console's light: a fill, chosen by eye against the console's picture.
  - Reflections: eyes sparkled and glasses showed a beach, the hit shading of the ray-traced
    reflections (`CS_RaytracingResolve_<material>`) shading the stale hits other scenes left in its
    buffers (no ray hits on such a card). Those passes are left out there (`LARP_RT_RESOLVES=1` keeps
    them), the reflections' colour is cleared behind its filter each frame, and the misses' reflection
    (the sky, for every ray on such a card, which made eyes in a room's shadow shine) is scaled by
    0.25 (`LARP_RT_MISS_SCALE`, `LARP_RT_MISS_SWEEP=1`); the screen-space reflections stay whole.
- **Card memory lost at every change of a setting that rebuilds the frame** (the upscaler, its mode,
  TAA, motion blur, shadow and mirror quality... in the layer's menu, F10). The title then gives its
  alias pool back and makes every target in a new one; the host copies of the earlier pool stayed
  held by view slots the title did not write again (a title slot holds the resource it shows), and
  with them that pool's heap: some 620 MB. On an 8 GB RX 5700 XT that put the card's use 500 MB past
  its budget. Once the title has released every object of an earlier placement, the slots still
  showing its copies are now made null (a shader that reads one reads nothing), and the copies and
  the heap go (`crates/larp-gpu/src/poolheap.rs`, `let_go_stale`; measured: one pool's heap held
  after 11 such changes). `LARP_POOL_LET_GO_STALE=0` keeps them as before. The frame rate still
  falls after the first such change (11 to 5 frames a second in one street on an RX 5700 XT): the
  title runs some 15 passes more from then on (its temporal resolve, clouds, water, weathering,
  final gather); not solved yet.
- **Black world on a Series S run without DLSS or FSR** (`--console series-s`, no NGX and no
  `LARP_FSR_PATH`, or `LARP_UPSCALER=off`). A Series S picks FidelityFX (mode 7), and with nothing on
  the host to answer it the console's own FidelityFX library ran: its FSR 4 passes do not translate
  (`no DXIL part`), so nothing wrote the upscaled picture and only the HUD and film grain showed. The
  title's pick is now detoured to its own upscaler there (mode 6, the one it takes on a Series X;
  0.6667 of the output). The log says `dlss the title's own upscaler where it would take the
  console's FidelityFX`.
- RX 5700 XT (mesh records): `CS_ProjDecalCut` (`3e28ebd6128bd351`) is left out where mesh programs
  run as records: its dispatches read unmapped memory and removed the device 20 s to 10 minutes into
  the world. `LARP_DECAL_CUT=1` keeps it.
- **RX 5700 XT (RDNA 1): the GPU hang in the world** (`DXGI_ERROR_DEVICE_HUNG`, no page fault,
  seconds to minutes in, mostly at draws of mesh records; Windows went down after some of them).
  AMD's compiler makes a waterfall loop of its own for each heap index a pixel program marks
  non-uniform, and on RDNA 1 such loops did not end. Pixel programs now read those indices as one
  value for the wave and drop the mark (`LARP_PS_NONUNIFORM_FIRST_LANE`, on by default on RDNA 1
  by the card's PCI id; part of the shader cache key): a run drew the world, peds and vehicles for
  22 minutes without a hang, against 5 s to 4 minutes in 13 runs before. Skinned mesh programs are
  drawn again by default (`LARP_SKINNED_RECORDS=0` leaves them out). The 18 runs that narrowed it
  down are in `docs/rx5700xt-records-hang.md`.
- RX 5700 XT (mesh records): peds and vehicles hung the GPU (`DXGI_ERROR_DEVICE_HUNG`) in every
  run that drew them, minutes or seconds into the world (the hang above). Narrowed down with
  `LARP_SKINNED_RECORDS` test switches: their compute pass alone, their records drawn with no pixel
  stage and drawn with a pixel program of ours did not hang (`compute`, `nops`, `ps`); with the
  title's pixel programs they did. A lane missing from its wave's `WaveActiveBallot(true)` at the
  entry now takes its own value in a first-lane read, as `IsHelperLane()` lanes already did
  (`emit::lower`, `helper_lane`), for the waterfall loops of pixel programs such as the peds'
  (`3847458f4cebb0ba`, nine nested); about half of the title's pixel programs change by that one
  ballot, taken once at the entry (one at each of the 21 reads of the peds' program made the
  driver take 26 s per pipeline of it, 4 s at the entry). That is not the whole fix: runs with the
  changed pixel programs given as offline translations went 11 to 20 minutes in the world without
  a hang, but four runs of the play build, which translates them itself, lost the device 30 s to
  3.5 minutes in, each at the barrier after an indirect mesh execution of a `TransformSkinD`
  program run as records, with a different pixel program each time. With skinned mesh programs
  left out a vehicle's unskinned records hung too: the hang was in draws of mesh records in general
  (fixed above).
- Device removal learning (`no-live-quads-learned.txt`): a program named by several stopped lists
  is written once, not once per list.
- Device removal report (`LARP_D3D12_DRED=1`): when the GPU stopped at a barrier, the pixel program
  of the draw that barrier waits for is the one learned for `no-live-quads-learned.txt`, not only a
  draw the GPU stopped in; the report lists the commands after that barrier.

### From gamingwithhomie/larp v1.2.0
On top of larp-amd 4.5.1, which has most of v1.2.0's shader batch:
- A descriptor join's skip is taken wave-wide only in a thread group of one console wave, so a group
  barrier in the skipped region cannot deadlock (214411c, review of #1347; 4.5.1 had the first form).
- Permlane, `ds_swizzle`/`ds_bpermute` and scalar bitwise passthroughs, and float sign-bit idioms
  (`v_bfi_b32`, `v_and_or_b32`), are typed right for integer image loads (8f45a5c).
- Faster shader translation, output bit-exact (SteamEngineAmur #1092/#1140: 5ed69ae, 17f7c2f,
  5da0942, 2c7209f, 841b670; ExzoTikStyle: efc9db1, b4c4d59).

## [2026.12.06-amd-4.3-test1] – 2026-12-06 (pre-release)

Test build for AMD Radeon RX 6000 (RDNA 2), on top of 2026.12.05-amd-4.2. Shader recompile: yes.

### Fixed
- RX 6000: the AMD crash fix (`heap_first_lane`) only in pixel shaders; in compute shaders the first
  thread's texture index went to every thread (crashes with damage effects and in cutscenes, #13;
  probably the green water and lights) (5d7f95f).
- RX 6000: compute 3e28ebd6128bd351 (first-cutscene crash) has its heap indices marked non-uniform,
  on by default on RX 6000; `LARP_HEAP_NONUNIFORM` / `heap_nonuniform` to change the list (39da78c).
- A second descriptor heap keeps its table until the GPU has run the list (22dd01b, from
  gamingwithhomie/larp a3eef66).
- Unfilled indirect draw and mesh records run empty; direct mesh dispatches are capped (e670613,
  from gamingwithhomie/larp 037e2b7).
- Boat mission: no hang after the binoculars scene (a128ae1, from gamingwithhomie/larp PR #103).
- Pipeline wait no longer drops one-time colour-table and skin draws (fea84bb, from
  gamingwithhomie/larp c048b3a, #335).
- The device-removed data is logged before a crash stops the game (464871e).

### Added
- First-person view: F7 or the F10 menu (1337ebc, from gamingwithhomie/larp PR #86).
- F10 menu: mouse and keyboard (Darner) on and off (464871e).
- Frame generation without the HUD in the generated frames (d2a20de, from gamingwithhomie/larp
  PR #84); off by default in the package (`fg_hudless`) after a crash report (#56).
- `LARP_DSP_GAIN` and `LARP_DSP_CONVOLVE=0` against crackling sound (e49298a).
- Package: launcher options Pipeline wait, CPU cores, Shader compile threads; `options.ini` keys
  `pipeline_wait`, `cpu_cores`, `compile_threads`, `heap_nonuniform`, `fg_hudless`, `leave_out`.

## [2026.12.05-amd-4.2] – 2026-12-05

Back to the base that worked: **2026.12.05-amd-3 with the RX 6000 fix of test build 3**. amd-4 and
amd-4.1 (upstream v1.1.0 merged) left characters drawn as their hair alone for some players and are
withdrawn; their changes come back one at a time once that is found. Built on gamingwithhomie/larp
v1.0.10.

### Fixed
- **AMD Radeon RX 6000 (RDNA 2) crash** ("device removed", exit -2005270523) a few seconds after
  entering the world: descriptor heap indices are read as one value for the wave before their handle
  is made (`heap_first_lane`, `LARP_HEAP_FIRST_LANE`). On by default on RX 6000 (AMD cards without
  byte offset views); `on` in `options.ini` (or the launcher) also on other AMD cards, which helped an
  RX 9000 that crashed at the gun shop. Found and measured on an RX 6750 XT by a tester.

### Added
- **Launcher** (`launcher.cmd`): a window to pick the console, frame rate, the AMD crash fix, mouse and
  keyboard, shader wave width, FSR frame generation version and GPU crash data, then start the game;
  it can also zip the logs for a bug report. Everything is kept in `options.ini`.
- `logs\system.log` at each start: graphics card and driver, CPU, RAM, Windows (no user names).
- `mesh_counts = exact` (`LARP_MESH_COUNTS`), a test switch ported from Darner; off, it did not fix
  the RX 6000 crash.

## [2026.12.05-amd-3] – 2026-12-05

Same `larp.exe` as 2026.12.05-amd-2; the package changes.

### Added
- **`gpu_debug = on`** in `options.ini` (`LARP_D3D12_DRED=1`): for each list of commands the runtime
  keeps how far the card came and the shader programs it ran, so a crash ("device removed",
  "device hung") names them in `logs\play.log` instead of "no breadcrumbs". Costs some speed;
  turn it on only to send a log of a crash. Off by default.

## [2026.12.05-amd-2] – 2026-12-05

Based on gamingwithhomie/larp up to **v1.0.10**.

### Added
- **Darner mouse and keyboard** as an option (`darner_mouse = on` in `options.ini`, or `LARP_MNK=1`):
  the mouse turns the camera 1:1 instead of emulating the right stick; mouse buttons follow the seat
  (on foot, driving, flying). Click into the window to capture the mouse, **F6** lets it go and takes it
  back, **[** and **]** change the sensitivity. Off by default; when on, the built-in mouse and keyboard
  is not used. Port by IndianStalker of Darner's code (GPL-3.0).
- **`bindings.ini`** beside `series-x.cmd` is read for the Darner keys without a switch
  (`LARP_MNK_BINDINGS` still wins). The package ships one with Darner's defaults.
- **Borderless fullscreen** in the F10 menu (on/off, takes effect at once, `LARP_BORDERLESS`).
  Alt+Enter still switches.
- **FSR frame generation version** can be pinned: `fsr_fg_version = 3.1 | 4.0` in `options.ini`
  (`LARP_FSR_FG_VERSION`). A pin the runtime refuses falls back to its own pick.
- **`LARP_FSR_VERSION=3`** pins the FSR upscaler to 3.1.6 (from gamingwithhomie's `amd-test`).
- `options.ini`: `wave_lanes`, `darner_mouse`, `fsr_fg_version`.
- The pipeline progress panel says that you can continue once the pipelines are compiled.

### Changed
- **English is the default language.** The OS language only when asked for (`LARP_LANGUAGE=auto`);
  any language can still be picked in F10.
- Merged gamingwithhomie/larp v1.0.7 to v1.0.10: water surface mosaic fix, letterbox/pillarbox on
  16:10, 21:9 and 32:9 monitors, faster pipeline prewarm, indexed DirectStorage checks, phone call
  audio, custom resolution fix, 7 UI languages, smoother built-in mouse look, stable shader cache keys
  across line endings.

### Fixed (AMD Radeon)
- **Faces and water:** compute programs that a card with 64-lane waves refused to translate (they were
  dropped, 14 dispatches per frame) are now tried without their early-outs and skips, and, if still
  refused, translated with the forms for 32-lane waves that are tested on NVIDIA. Every program that
  translated before stays as it was.
- Four replacement shaders made for 32-lane waves declare `WaveSize(32)`, so an AMD card runs them as
  NVIDIA does.
- **BVH builder atomic UAV fences** on AMD (`LARP_BVH_FENCES=0|1` overrides; from gamingwithhomie's
  `amd-test`, a port of VIctory-Belobug-AMD / Darner).

### Notes
- Use the **complete ZIP**: `bin\larp.exe` belongs to the `bin\shader-replace` of the same package.
- The first start translates every shader once (20 to 30 minutes).
- Known: with frame generation on as a Series X, the HUD wobbles (it goes through the interpolation);
  as a Series S it does not.
- Tested on an AMD Radeon RX 7800 XT (RDNA 3) with ray tracing on.

## [2026.12.05-amd-fix] – 2026-12-05

Based on gamingwithhomie/larp `1c2a608` with its changes up to `d5656ef3`.

### Fixed (AMD Radeon)
- **Black picture:** the descriptor heap is 1,000,000 views on every card, as on NVIDIA. On AMD it was
  2,097,152, while the replacement shaders have the slots of a 1,000,000-view heap built in (the null
  slots 606,782 and 999,999 and the heap view at 606,783): lighting and ray-traced shadows read other
  views and the picture came out black. `LARP_VIEW_HEAP=uncapped` keeps the larger heap.

### Added
- `LARP_HOST_MAX_WAVE` (32 or 64): the wave width the shader translator assumes; the card's widest by
  default.

### Notes
- The first start translates every shader once.
- Tested on an AMD Radeon RX 7800 XT (RDNA 3) with ray tracing on.
