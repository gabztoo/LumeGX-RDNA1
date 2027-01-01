# Changelog

Changes of this fork (`iceboerg00/larp-amd`) on top of [gamingwithhomie/larp](https://github.com/gamingwithhomie/larp).
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [1.0.18] - Unreleased

### Stability

#### Fixed
- **No memory for one of the water's textures no longer ends the game** (`WaterTarget`). The water is flat to the game's own sums until there is memory, and the log says so. A photo of the phone's camera with no memory for it is black. By WikiDu.
- **A program noted after a lost graphics card is not forgotten where the PC stopped while an earlier one was written down.** By WikiDu.
- **The launcher opens where Windows' fonts are missing, as under Wine.** By WikiDu.
- **A crash that looks like faulty memory (RAM) is told as one**, in its record and by the launcher, with how to test it. Two more signs of it are known now. By WikiDu.
- **A crash while the world is cleared, as by a teleport or a load** (`+0x43b750`, `+0x15811f3`; `LARP_ENTRY_MADE_FIRST`, on; `0` goes back). The game counted a person or thing that stands around as there before it was made.
- **A start that ran at a few frames a second to its end although the graphics card had room** (`LARP_POOL_SEAT`, on; `0` goes back). Windows had put the memory of the game's render targets in the PC's memory as it was first made. It is now made again behind the loading picture until it lies on the card, and where that fails it is moved in play, with a short stop, once frames are that long.
- **A crash as a save is loaded while a scene's scripts are at work** (`+0x3dde8ad`). `LARP_SESSION_END`, there to try in 1.0.17, is now on; `0` goes back.
- **Scenes with very many objects no longer write past the end of the game's list of what is drawn, or stop the game for good** (`LARP_DRAWN_LIST_ENDS`, on; `0` goes back). What has no place in the list is left out of that frame, and the log says so.
- **More than 255 doors and windows in view are gone through once each** (`LARP_MANY_OPENINGS`, on; `0` goes back), where the game began again at the first and could go on without an end.
- **A save or a photo is not given up as soon at a high frame rate** (`LARP_SAVE_WAIT`, on; `0` goes back). The game counts its wait for memory in frames, and now counts four times as many.
- **A crash at the end of loading, where an entry of one of the game's packs has no type** (`+0x56edab`; `LARP_ENTRY_NO_TYPE`, on; `0` goes back). The game now passes the entry over, as it does others without a type, and the log says to check the game's files.
- **Fewer gaps in the sound on processors with 8 threads or fewer** (`LARP_TITLE_LOCK`, on there; `0` goes back, `1` turns it on for any processor). The thread that mixes the sound could wait behind the game's other work for the lock of the game's main memory, as that lock went to threads that had no processor to run on. It now goes to a thread that runs.
- **Cards without mesh shaders (RX 5000, GTX 10): a very large shape no longer writes past its place in the buffer such shapes are prepared in, or past the buffer's end** (`LARP_MESH_PART_ROOM`, now on; `0` goes back). Such a shape is now drawn whole as well.
- **RX 5000: work whose size comes from a shader that could not be made is checked on the card before it runs** (`LARP_UNMADE_BOUND`, on there; `0` goes back, `1` turns it on for any card). With an old number there it could ask for billions and hang the card. It does nothing while every shader is there.
- **A full drive no longer stops LumeGX's own watch over the game, or ends the game**, when a line of the log cannot be written. The line is passed over.

#### Changed
- **A lost graphics card is noticed sooner**, also where the driver does not say so yet, and its record is then complete.
- **A long wait for the graphics card says in the log what it waits for** (`card wait:` lines after 5, 20 and 30 seconds), so that a card that stands still leaves something to go by.

### Lighting

#### Fixed
- **Fewer pale or bright spots on the water, mostly along a shore** (`LARP_WATER_ASKS_RAYS`, on; `0` goes back; every card, both lights). The game's reflection on the water also looked at places no ray had been sent for, and took what was left in memory there. It now takes only what a ray brought. Found by TibixDev (larp-amd #720).

#### Changed
- **Four switches to try are gone:** `LARP_CACHE_HALF`, `LARP_GRID_HALF`, `LARP_RAY_STEPS` and `LARP_LIGHT_HALF`. They were off by default, and none made frames shorter.
- **Going from *Simple* to *Ray traced* and back takes less waiting for shaders** (by Ticklect, #411). The shaders that are the same with either light are now kept once for both, so the first start with the other light makes only the rest. Going back finds everything as it was.
- **Skin, hair, and surfaces that light comes through (leaves, curtains, lamp shades) are lit by programs of our own** (`LARP_SKIN_LIGHT`, `LARP_HAIR_LIGHT`, `LARP_SEE_THROUGH`; all on, `0` turns each off). They were there to try in 1.0.17. The picture is the same but for rounding, and the graphics card has less to do.

### Frame rate

#### Changed
- **A little less work for the processor in each draw:** what a command list keeps alive is counted in one step (`LARP_KEEP_PLAIN`), and on cards without mesh shaders the draws of a batch are named without a count of their own (`LARP_MESH_LENT`). Both on; `0` goes back.
- **Shaders are translated in less time, and come out the same** (by Ticklect, #410). This shortens the first start after an update, when all of them are made again. What the graphics driver needs for its part of the work is as before.
- ***Ray traced* on cards that run the game's rays as ordinary shaders: less work for the card and the processor.** Each part of the game's ray structures is read once and the short way, also for reflections, the sun's far shadows, smoke, glass and leaves (`LARP_NODE_WALKS`, `LARP_LOADS_TOGETHER`, `LARP_NODE_ONCE`, `LARP_TREE_LOADS`), and building them takes fewer steps when much comes into view at once (`LARP_BUILD_READS`, `LARP_BUILD_BIND`). All on; `0` turns each off. What the rays hit is the same.
- **The short way to choose the rays of the light probes is now used on every card** (`LARP_ROOM_CELLS`, on; `0` goes back), also with ray tracing by the card. The rays are the same.
- **Cards without mesh shaders (RX 5000, GTX 10): shapes are prepared without the values that nothing reads afterwards** (`LARP_READ_OUTPUTS`, on; `0` goes back). The shaders concerned are made anew once.
- **RX 5000: shorter rounding in two more programs of the ray-traced light** (`LARP_HALF_ADDER`, on as before; `0` goes back). **RX 6000 and later have it too now**, in listed programs. Your card is checked at the start, and keeps the longer way if it differs.
- **RX 5000: textures and buffers are found in fewer steps in the dearest shaders** (`LARP_LIST_BASE`, on there; `0` goes back). The picture is the same.
- **RX 5000: less drawing for nothing** (`LARP_MESH_FULLEST`, on there; `0` goes back). A shape is drawn with room for as many triangles as its fullest part has, and no longer with room for the most the game allows. The picture is the same. `1` turns it on for other cards without mesh shaders (GTX 10).
- **RX 5000: steadier frames where the processor is the limit** (`LARP_CARD_AWAKE`, on there; `0` turns it off). After each moment without work the card ran slower for a while, so long and short frames took turns, most of all with few processor threads. It is now kept busy over such moments. There are not more frames, and the card draws a little more power. It rests in menus, on the map, in a pause, while loading, on battery power and while the frame-rate cap is reached, and is off by itself on a PC with a battery. `1` turns it on for other cards.
- **Cards without mesh shaders (RX 5000, GTX 10) with 8 GB or more: less waiting while shapes are prepared** (`LARP_MESH_BATCH_ROOM`, on there; `0` goes back, `1` turns it on for smaller cards). They are prepared in larger groups, which are made smaller only where their buffer is about to run out.
- **Cards with less than 10 GB: less card memory lies unused between the parts of streamed models** (`LARP_MODEL_HEAPS`, now on; `0` goes back). Each part has a small piece of memory of its own, which is given back when the part goes, where one part could hold on to 32 MB before.
- **Less memory made for nothing while many textures stream in** (`LARP_UPLOAD_ARENA_ONCE`, on; `0` goes back). Threads that ran out of upload memory at the same moment each made 32 MB, and all but one of these were thrown away. Now one thread makes it, and no other waits for it.
- **A little less work for the processor with the buffers that shaders choose for themselves** (`LARP_HEAP_HELD_ONCE`, on; `0` goes back). The work lists of a frame now share one record of them.
- **Fewer waits and less bookkeeping for the processor while the world streams in** (all on; `0` turns each off). Sending work to the graphics card no longer waits for a loading thread to be done with the list of streamed buffers (`LARP_PIECES_TAKEN_APART`). The search for room for such a buffer passes over places known to be too small (`LARP_PIECES_FROM`). What a crash report says of a texture's last use is kept with the texture (`LARP_FREED_LISTS`), and views are looked up by a shorter sum (`LARP_SHAPE_PAIRS`). Most of this is for processors with few cores.
- **Processors with more than 8 threads: unpacking of larger files gives way to the game for the first moments after the game asked for them** (`LARP_DSTORAGE_YOUNG_BELOW`, on there; `0` goes back). After that it goes on as before, so that nothing comes late for it.
- **Threads that build the picture wait less for each other** (`LARP_GLOBAL_TABLE_LOCKS`, on; `0` goes back). They wait only for the same table of the game's, not for any of them.
- **The game's buffer for the limbs of people and animals goes to the graphics card only as far as it is used** (`LARP_ENTITY_FRONT`, on; `0` goes back).
- **Without ray tracing: three more loops of the game that record work nobody runs are passed by** (`LARP_RT_HIT_LOOPS`, now `all`; `1` goes back). The picture is the same.
- **RX 5000: a shorter form of more of the fog and cloud programs** (`LARP_FOG_EXITS`, on there; `0` goes back). The picture is the same. These programs are made anew once.
- **Cards without mesh shaders (RX 5000, GTX 10): what a shape's preparation needs is handed over once, not twice** (`LARP_MESH_ARGS_ONCE`, on; `0` goes back). A little less work for the processor.
- **Two small savings for the processor** (`LARP_TASK_BITS`, `LARP_PIPELINE_NAMES_KEPT`; on, `0` turns each off). The game's own list of jobs that wait for each other is gone through in larger steps, and the names kept for crash reports are no longer copied for each list of work.

#### Added
- **"World loading first" in `F10`, on processors with 8 threads or fewer** (Performance; `managed_loading`, off). When the world loads too slowly for such a processor, loading goes first until it has caught up, with what matters most at the front. Streets, buildings and people are there in time more often, but the frame rate is lower. It takes effect at once. On other processors the choice is not there and nothing changes. `LARP_STREAM_MANAGED` (`auto`, `1`, `0`) goes before the menu.
- **To try, all off:**
  - `LARP_CASCADE_TURNS=1` (the sun's far shadows drawn in turns) now also works with the Series X's settings, where it did nothing.
  - `LARP_DEPTH_UPSCALE_LEFT_OUT=1`: leaves out a depth picture that nothing was seen to read. If something does read it, LumeGX makes it again from then on, and the log says so.
  - `LARP_DSTORAGE_READERS=1` (processors with 6 to 12 threads): more reads at once from drives that take long for each, as many SATA drives do.
  - `LARP_FEED_JOB_END=1`: what the game's jobs write for the graphics card is handed over once a job, not piece by piece.

### Streaming

#### Fixed
- **An SSD that is a dynamic disk is read as an SSD.** Windows does not say of such a disk whether it is slow to jump between places, so LumeGX read each of the game's files one read at a time, as on a hard disk, and the world came in late. The disks under it are now asked, and the log says once that they were. By gabztoo.

#### Changed
- **Cards of 6 and 8 GB: textures in full detail more often** (`LARP_POOL_GROWS`, on; `0` goes back). The game's texture budget now goes up by part of what the card was seen to have free over two minutes of play, and back down when the card runs short.

### Sound

#### Changed
- **Processors with 12 threads or fewer: the threads that decode the game's sound no longer stand behind the threads that build the picture** (`LARP_SOUND_HIGH`, on; `0` goes back). They wait less for the processor when it is fully used. Sound can still break up now and then in dense places on 8 threads.
- **A sound that begins while many others do has its turn sooner** (`LARP_XMA_WOKEN`, on; `0` goes back). What is decoded is the same. After a change by trustno1-coder in Darner.

#### Added
- **The log says whether the game's sound mixer kept up** (`mixer:`, after each frame rate line): how many blocks of sound were missing, how much was in hand at the least, and how long the game waited for us. It also says how many turns of the playback device went without sound, and how many of those for want of sound in the buffer.

### Frame generation

#### Changed
- **MVFG: a cleaner picture** (Ticklect, #408). A second shoe or a doubled arm on your character is now rare and there are far fewer dots on them, turns and fast movement leave less ghosting, number plates and other writing stay sharper, and water breaks into dark patches less. Very fast movement can still leave rough edges. MVFG is also ready sooner after the start, as its shaders are compiled side by side.
- ***Auto 30* holds 30 in heavy places too** (Ticklect, #409). It may now make two pictures to one of the game's where one was not enough, down to about 10 of the game's own frames a second; *Auto 40* may make one more as well. More of what you see is then generated, so fast movement looks rougher there. The game's own frame rate is the same.

#### Fixed
- **Generated pictures no longer come in pairs while the graphics card is simply busy** (Ticklect, #409). A long wait for the card was taken for a present that hangs.

#### Added
- **To try: camera reprojection for MVFG** (by Shoro123456789, #398; `F10` → Advanced → Quality, off; `LARP_CAMERA_REPROJECTION=medium`). Each picture is drawn from where the mouse has turned the camera by then, so looking around should feel quicker at a low frame rate. It needs MVFG at Auto or a step such as 1.5x, and does nothing for a pad. It rests where the camera is not the mouse's to turn: cutscenes, menus, the map and the weapon wheel. A turn is shown as your hand made it, on an even clock, though the game's frames come unevenly. Low is the calmest: it runs only a little ahead of the game, and next to nothing is made up at the picture's edges. Medium and high run ahead more: quicker, with more stretched at the edges.
- **Experimental: a turning rate** (`F10` → Advanced → Quality, off; `LARP_TURNING_RATE=50`). While you turn the camera more pictures are shown than frame generation makes, up to the percentage of your screen's refresh rate you set: the last one again, turned on with the mouse. Only the turn is smoother, not what moves by itself. It needs camera reprojection and **Separate queue for frame generation**, and goes lower by itself, or rests, where the graphics card cannot keep up. With frame generation at Auto 30 or 40 the card makes fewer pictures and has more time for the game.
- **Experimental: shorter input delay** (`F10` → Advanced → Quality, off; `LARP_LATE_START=1`). Each of the game's frames begins as late as the graphics card can take it, so what your mouse, keys and pad do is in a newer frame. It follows your frame rate wherever you are, with no cap to set, and works with frame generation.
- **Experimental: match small turns while aiming** (`F10` → Advanced → Quality, off; `LARP_SMALL_TURNS=1`). While you aim a weapon each picture is turned with your newest mouse movement right before it is shown, so small turns go with your hand, slow or quick. Looking around without aiming stays as it is. It needs camera reprojection and **Separate queue for frame generation**.
- The full `F9` panel shows, while camera reprojection is on, how old your mouse movement is in the game's own camera and in camera reprojection's, and the difference.

### Controls and display

#### Added
- **A LumeGX row in the pause menu**, below Settings, opens the settings of `F10` as a page of the game's own Settings screen, so that they can be changed with a controller alone (`LARP_PAUSE_ROW=0` leaves the row out, `LARP_PAUSE_PAGE=0` has it open the `F10` menu; the game's build 1.0.2.1 only). What is done with a press, such as binding a key, stays in `F10`. By gabztoo, after PengVIn's menu.
- **"TAA (Native)" as a choice of upscaler, in `F10` and in the launcher.** The game's own anti-aliasing, with the game drawn at the full resolution and nothing scaled. *Off* is as before: the game's own at two thirds of the resolution. Both go without sharpening and frame generation, which need DLSS, FSR or XeSS. It asks more of the graphics card and its memory than *Off*. Nothing changes unless you choose it.
- **To try: the game's window on a thread of its own** (`LARP_MOUSE_THREAD=window`, off). Windows then does not call the game "not responding" while a frame takes long.
- **The log says how old the mouse's motion was when the camera took it** (`input age`).
- **Quit game** in `F10` → More, under *Restart game* (by Ticklect, #399). It takes two presses, and waits for a save that is being written.
- **The performance overlay (`F9`) on a controller:** LB + RB + Menu (L1 + R1 + Options) does what F9 does, and `F10` → More lets you choose any two or three other buttons (by Ticklect, #399). F10 itself still opens with View + Menu, or LB + RB + View.

#### Fixed
- **With the mouse the camera turns more evenly where the PC is busy** (`LARP_MOUSE_THREAD` and `LARP_MOUSE_EVEN`, on; `0` turns each off). The mouse was read once a frame, and a frame got all the motion there was when the game happened to ask. The mouse is now read as it moves, and each frame gets the motion up to the same moment in it. Nothing is smoothed or lost; the view follows a millisecond or two later. By WikiDu.
- **At the wheel the keys the game shows on screen work.** `Ctrl` and `Shift` only leaned there, so `Ctrl` did not close the phone although the phone showed it. A quick tap of `Ctrl` now goes back, and holding it leans. With the phone open, `Ctrl`, `Shift` and `Q` act as shown, and gas, brake and steering stay. In a shop's menu opened from the seat every key works as on foot. By gabztoo.
- **A movement of the mouse reaches the camera whole.** If the camera asked at the very moment a slanted movement came in, it could take one direction and get the other only at its next turn.

#### Changed
- **The prompts on screen show the key that does the job where you are, as you have it bound.** They named one key a button, the one bound on foot at the start: at the wheel they showed the mouse for gas and brake. Now it is `W` / `S` there, your horn, radio, headlights and handbrake keys, and the flight keys in the pilot's seat. A key changed in `F10` shows in the next prompt; only icons of several keys at once (`W A S D`) wait for the next start. By gabztoo.
- **The performance overlay (`F9`) names the light that is drawn:** *Simple*, or *Ray traced* and whether the card or shaders trace the rays. The row "RT" said "off" on a card without ray tracing with either light.
- **The performance panel's row in `F10` → More shows and hides it at once**, not only from the next start (by Ticklect, #399).
- **`F10` says of more settings what they cost, and says more clearly what they do** (by Ticklect, #393): among them the light, any render size, *Auto* frame generation and upscaling at 1440p. The figures are estimates from players' logs; what your own PC measured still comes first.

### Vulkan backend (beta)

For Radeon RX 5000 cards. DirectX 12 stays the default. With any other card, or a driver that cannot run it, the game starts with DirectX 12 and the log says why.

#### Added
- **A second graphics backend, chosen in the launcher** (*Graphics* > *Graphics backend*). It draws straight from the game's own state, runs the console's own code for many of the game's programs, and has programs written for these cards in place of the dearest ones. What these cards need is set by itself (`LGX_BY_CARD`; `0` leaves it out).
- **A Vulkan driver of its own**, in `bin\lgxdrv`: a build of Mesa's RADV. Only the game uses it. Nothing is installed, and the PC's own driver stays (`LGX_DRIVER`; `0` plays with AMD's).
- **Upscalers: FSR 3.1, HelixSR's FSR 4.1 Lite and XeSS**, by the files the launcher fetches. XeSS asks more of the card than FSR and has no sharpening there.
- **Frame generation: FSR 3.1 at 2x**, off by default, with FSR or XeSS as the upscaler.

What it does not have yet: DLSS, MVFG and other rates of frame generation. A change of the upscaler or its render size is for the next start; `F10` says so. Known: after a graphics setting is changed in play, the picture sometimes goes black and stays black until the game is started again. The *LumeGX* row of the pause menu opens the `F10` menu.

### Launcher 4.0.0

The launcher's window is new throughout (by icy), on the Controls page and the shorter list of tabs by Ticklect.

#### Added

**Finding and changing settings**
- **A search for every setting.** Press `/` or `Ctrl+K`, or just start typing. It takes plain words ("laggy", "stick drift"), forgives a slip of the finger, and the setting can be changed right there with the arrow keys.
- **Pinned settings on the side panel, on every page.** Almost any setting can be pinned. Hold one and drag it to another place, or move it with `Alt` and the arrow keys. A pinned setting's menu stays open while you try its choices. A new install starts with six of them; an update leaves yours as they are.
- **Undo.** A change can be taken back from the page's corner for some seconds, or with `Ctrl+Z`; `Ctrl+Y` brings it back.
- **Tooltips that explain**: what a setting does, when it helps and what it costs, in short lines. That goes for each upscaler, both of HelixSR's networks, *Sharpening*, *Real frame cap* and the consoles too.
- **Keys**: `Alt+1` to `Alt+7` or `Ctrl+1` to `Ctrl+7` for the pages, `Shift+Enter` for PLAY, `N` for the newest note; `?` lists them.

**Graphics backend: DirectX 12 or Vulkan**
- **The Vulkan backend is a choice in the launcher** (*Graphics* > *Graphics backend*). Once Vulkan is chosen, the launcher asks the graphics driver whether this PC can run it and says why not; the game then starts with DirectX. It is a beta and marked as one: if it gives you trouble, go back to DirectX 12. Of the upscalers it has FSR and XeSS; DLSS chosen runs as FSR, and so does any other frame generation.
- **The presets know RX 5000 cards** (5 GB or more): they set the Vulkan backend, the console and the output too. With 8 GB, *Balanced* is a Series X drawn at 864 lines and put out at 1440p, with ray-traced light; with 6 GB, *Optimized*, the one recommended there, is a Series S from 720p to 1080p with simple lighting. Nothing changes until a preset is applied.

**Presets and profiles**
- **Optimized, Balanced and High Quality side by side**, with the one recommended for this PC and what each would change. Nothing changes until one is applied. They are a starting point, not a promise of a frame rate.
- **Profiles of your own**: up to 30 sets of settings, saved by name.
- **A history of the last 25 changes**, with a way back to each.
- **Ratings and presets are files** (`LumeVista.ratings.json` and `LumeVista.presets.json` beside the launcher). Newer ones are fetched. One you changed yourself is left alone, whatever its revision, until you delete it.

**Your PC and the game's files**
- **Your PC** rates the card, the processor and the memory, and looks at the driver, ReBAR, the drive, the page file, the memory in use and its speed (XMP, EXPO or DOCP off), a single stick of memory, power saving, the card's slot, memory integrity and Windows Defender. Each line says why it is looked at and what can be done. None of them keeps the game from starting, and what cannot be read is not guessed.
- **A card LumeGX does not run on is told what it lacks**, and where a newer driver is the cure, which one.
- **Components** lists what the game needs and what is optional: what each is, where it is and where it comes from. What is missing is fetched or repaired from its row, and a download under way can be cancelled there.
- **A window of its own to choose the game's folder.** The folder that holds the game is marked and picked by itself, and one without the game cannot be taken by mistake.

**Controls**
- **The keyboard, the mouse, an Xbox controller and a DualSense as pictures, with every button to change.** Click a key or a button, or press it. Dead zones and stick sensitivity are set per controller, and layouts can be saved by name. The keyboard's keys go to `controls.ini` as before, a controller's to `gamepads.ini` beside it, which larp reads when the game starts.

**Look and sound**
- **Three themes: Original, Cyber noir and Icy**, each painted through the whole day and moving. The light goes by the clock or by a slider, and the car comes in six paints. The movement can be turned off, or left on in the background.
- **A New Year's Eve** for each theme, with fireworks and a greeting in the launcher's language, from noon of December 31 to the end of January 2.
- **Seven new songs**, which can be stepped through and left out one by one. The volume is beside the speaker.
- **A UI scale from 80 to 150 %** (*Tools*).
- **Thirty more languages, forty in all**, among them Arabic, Farsi, Hebrew and Urdu in a window that reads from the right. The new ones are translated by machine and not yet read by native speakers: corrections are welcome.

#### Changed
- **Seven tabs: Home, Game, Graphics, Tools, Controls, Achievements and Community.** Each setting has one place. *Display* and *Quality* are on *Graphics*, what was under *Advanced* is on *Graphics*, *Game* and *Tools*, and what is seldom needed is behind a row that opens more.
- **PLAY is in the middle of the bottom bar, on every page.** To its left are the settings in use, to its right whether the game is ready, the version and an update there is. When something is missing, PLAY's place says what, and a press on it starts the fix.
- **What the first start still needs is listed beside *Components***, in order and each with its button: the game's folder, the LumeGX Compatibility Layer, the DirectX, FSR and DLSS files, and then what is optional. Each step keeps its place and gets a tick when it is done, and a download shows how far it is right there. The list only comes when something needed is missing, and no window is in the way of a look around meanwhile.
- **The *Graphics* page is shorter**: the card's and the processor's settings stand two beside each other, and what there is to know of a choice is in its "?" or under the lists instead of between them.
- **Upscaling is one panel**: *Off*, *DLSS*, *FSR* and *XeSS* as buttons, and under them the modes and the render size's slider, which are the same for all three. Changing the upscaler keeps the size.
- **FSR's version is switched in the upscaling list**, as Model E and Preset K are: AMD's FSR 3.1, or HelixSR's community port of FSR 4.1 on cards AMD doesn't offer FSR 4 on. That comes as *4.1 Lite* and, for the RX 5000, 6000 and 7000, *4.1 Full*: AMD's whole network, sharper and more demanding. One download brings both.
- **Frame generation is a short list**: FSR, DLSS, XeSS or HelixSR, each with its rates as buttons beside it, or a switch where it only does 2×, and MVFG with its slider under it. One whose files are missing is gray, with *Get it* beside it.
- **What there is to say is a note in the corner**, with a button that does something about it. "Installed" waits until you are back at the PC, then goes by itself. A window asks only where an answer is needed.
- **The launcher can be updated without waiting for a release of the game.** Its own releases are offered under *Updates* on *Game*, checked by their SHA-256. An update of the game still brings its own launcher.
- **A launcher alone in a folder can fetch LumeGX.** An install or an update that fails or is cut short leaves the folder as it was, to be tried again. The launcher itself is replaced in one step, also while it runs, so a power cut never leaves the folder without one (on a drive without hard links it still takes two).
- **While the game runs the launcher keeps out of its way**: the music fades and the sound device is closed, and the hidden window draws nothing and gives its memory back.
- ***Make every pipeline at the menu* is on** for a new install and after a reset: a longer first start, and less left to make while you play. A choice already made is kept.
- ***Keep F10* is now called *F10 menu setting*, and shows its value.**
- **"Automatic" and "Default" say what they come to.** *Output resolution* shows the size the console chosen gives, *Streaming budget* the MB for this card, and *World detail* that it goes with *Draw distance*. *FSR default* sharpening was none at all: it is now just *Off*.
- **The launcher is called just that.** *Vista* is gone from the window's title and the texts. The files it keeps have their old names, so backups and settings stay where they are.
- **Automated logs go where they went before**, still only after your yes, and PLAY still stops them at once. The zip now has a short `summary.json` as well: the run, the card and driver, the settings that are not the default, the speed, the commonest warnings, the mods that loaded and those that did not and, of a crash, its kind and place. It holds no path and no user or computer name.

#### Removed
- **RDNative.** The Vulkan backend takes its place on RX 5000 cards (*Graphics* > *Graphics backend*). What an earlier launcher fetched and put beside `larp.exe` is taken away at the first start; files it did not put there stay.
- **The generated pictures** beside the settings, on Community and on the achievements. Without a connection a game put in Steam has Steam's plain tile until the store's own pictures are fetched.

#### Fixed
- **PLAY starts what the launcher shows.** With the game's `data` folder put in from another install, the settings in it could stay in force without a word: *FSR* was shown, and the game ran its own upscaler. A value of F10's that the launcher has no choice for still stays.
- **Your own keys are no longer lost** when a key is changed while another keyboard scheme is chosen: they are kept beside `controls.ini`, and *Custom* has the last ones back. Earlier ones are never overwritten: the latest are in the editor's list of layouts, by their date.
- **A script of yours in the folder stays.** One named `launcher.ps1`, `install-deps.ps1` or `install-deps.cmd` was taken for an old launcher's and deleted at the start.
- **A controller's layout counts with `SDL3.dll` too.** With that optional file in `bin`, larp read the controller through it and passed the changed buttons and dead zones by.
- **The Chinese names in the game's list of languages are readable.** They were boxes unless the launcher itself was in Chinese or its own list had been opened.
- **Community no longer says "Partial refresh" after every check.** It asked GitHub each time for a repository that is gone, and compared the forks' branches with nothing new again each time. Now it goes on where it left off.

## [1.0.17] - 2026-12-28

### Stability

#### Fixed
- **A cause of lost graphics cards on cards without ray tracing in use.** After a cut, a load or a change of resolution, one of our light passes could read memory that was not there. That was seen on RX 5000 cards; there are other causes, so a card can still be lost. LumeGX's reader of packed ray tracing data had the same mistake.
- **Some of the crashes when a script of the game calls something that is already gone** (`+0x3de5cea`; `LARP_TITLE_NULL_CALLS`, on; `0` goes back). Where the script throws the answer away, the game goes on. Everywhere else it still closes there, and the log names the script and its next step.
- **When the PC was very busy the picture could go white, and the game then closed.** LumeGX did not get its finished work back in time, ran out of room for new work, and left out more and more of the picture. The game's own thread helps out now where too much has piled up (`LARP_LAND_HELP`, on; `0` goes back), and the log says if the room runs out all the same. In that case LumeGX also leaves out for a moment the work whose size comes from work that was left out, as that may be what loses the graphics card (`LARP_SLOT_GUARD`, on). We saw this here.
- **A crash record can no longer be overwritten or cut short by another one written at the same moment.** That could happen where two threads failed together, or a lost graphics card was being reported, and one of them waited too long for the other.
- **Two safeguards no longer fail open when memory is short.** A draw or dispatch whose sizes LumeGX was to check first ran unchecked where that check could not be made; it is left out for that frame now, and the log says so. And a shader could be told a wrong end for a buffer that LumeGX had no memory for, and could read past its stand-in. A mesh draw that has to be left out no longer upsets the next one. No lost card is known to come from either.
- **A read past the end of a buffer.** With the highest global illumination quality at some large picture sizes, one of our lighting passes could read past the end of its buffer (1.0.15 and 1.0.16).
- **Shapes that are not loaded yet no longer go into ray tracing with useless positions** (cards with ray tracing). Direct3D does not say what a card does with such numbers. LumeGX now leaves these shapes out of the rays until they are there, and the log says if it happened. We have not seen that this was behind a lost graphics card.
- **A ray tracing structure is no longer updated from a shape it was not built from, and one that is missing is built again** (cards with ray tracing). Direct3D does not allow that, and a card may hang on it. LumeGX now builds the structure anew. Where there is no room for that it leaves the structure as it was until the game builds or updates it again. The log says how often each happened. We have not seen that this was behind a lost graphics card.
- **A lost graphics card that shows first as a picture is put on the screen ends the game at once, with a record.** Before, the game could go on for a moment, and the record then named another place.
- **One crash as a save is loaded** (`+0xfa8aba`; `LARP_TITLE_NULLS`, on as before). A thing of the world that is taken away while its drawing is prepared is passed over.

#### Added
- **To try, if an RX 6600 card is lost: vertices of people and hair are checked before ray tracing uses them** (`LARP_RT_CHECK_POSITIONS=1`, off). Those that are no usable numbers go to a harmless place, and the log says how many were checked and how many were bad. We do not know whether such vertices are behind the lost cards.
- **To try, on AMD cards with ray tracing: its memory stays in place** (`LARP_RT_STAYS_MAPPED=1`, off). LumeGX takes memory away from ray tracing once it stands idle for a moment. With this it stays until the card is short of memory. Other projects report fewer lost cards with it; we have not been able to show that. It takes some more graphics memory.
- **The report of a lost graphics card says more about memory that had just been given back.**
- **Where the game stops at its start because one of its files is missing, damaged or in use by another program, LumeGX now says so** (`+0x1ce6e13` and `+0x2237178`). The crash record names the archive that was opened last and the one Windows would not open, and why. The launcher tells you what to check, and asks about missing or incomplete files again after such a stop, even if you chose to start anyway before. Its check of the files' sizes is now in the log. LumeGX never changes the game's files.
- **Crash records say more about where a crash comes from:** the name of the thread, what Windows found wrong with a damaged heap, and whether a failed division could have failed at all (if not, it was most likely the processor). Of LumeGX's own memory they show a few numbers around the damaged place, never text. Where another program's file, such as a mod, had a part in the crash, the launcher names it, and the record says what part it had. The memory that the registers point to is left out as well where it looks like text.

### Streaming

#### Changed
- **What the game has waited for longest is read from the drive first** (`LARP_DSTORAGE_OLDEST_FIRST`, on; `0` goes back). The game takes what it asked for strictly in that order, so on a drive that falls behind new parts of the world arrive one after another instead of all late together.

#### Added
- **The log says how long animations take to come in** (`animations: the slowest of the last minute ...`), where one takes a second or more. What a character does waits for them, and nothing in the log showed that wait. The log's list of what waited for a full pool also names the right kinds: up to 1.0.16 it named the one before.

#### Fixed
- **A part of the world that fits is no longer left out for a moment** when room was made just as the full pool refused it. LumeGX remembered the pool as it was after the try, with that room in it, and did not ask again until something else changed.

### Graphics memory

#### Changed
- **On a full card textures are lowered by one level at most, not two** (`LARP_TEXTURE_AUTO`). The second level blurred everything near and made next to no room. If your *Texture detail* is already a level or two down, nothing more is taken off.
- **LumeGX itself takes less graphics memory** (`LARP_LIST_BUFFERS_BACK` and `LARP_TWIN_HEAPS`, both on; `0` turns each off). Buffers of work the card is done with are used again instead of standing idle. On cards with less than about 10 GB, the second copies of small shadow maps lie closer together. The picture is the same.

#### Fixed
- **Textures come back after the graphics card's memory was full** (`LARP_TEXTURE_AUTO`, on as before; `0` leaves the textures as set). On a full card LumeGX lowers the detail of the streamed textures. That stayed so until the next start, even where a setting tried for a few seconds had filled the card. The detail now comes back once there has been room for it for a while, and waits longer if it had to go again soon. Full *Texture detail* chosen in `F10` brings it back at once; if the card is still full, it is lowered again.

### Lighting

#### Changed
- **There are two lights to choose from now: *Ray traced* and *Simple*** (**Lighting** in the `F10` menu, **Simple lighting** in the launcher; a change takes a restart). *Ray traced* is the game's own light. On cards without ray tracing LumeGX now runs the game's ray programs as ordinary shaders (`LARP_RT_LOWERED`), in place of the light of our own that stood in for them; cards with ray tracing trace the rays as before. *Simple* is a flat, even light that takes much less time and memory of the card, for cards with little memory. It works on every card now, also on one with ray tracing. With nothing chosen, a card with 6 GB or less of its own memory starts with *Simple*, any other with *Ray traced*. A light that was chosen stays. `LARP_RT_LOWERED=0` brings the earlier light back, `LARP_SIMPLE_FLAT=0` the earlier simple one.
- **To try: reading the nearest pixel for light rays** (`LARP_PROBE_PIXEL_NEAREST`, off), which changes the picture a little along edges.

#### Fixed
- **Ray-traced shadows of lamps: soft edges are smoothed evenly.** With *Ray-traced local shadows* raised, LumeGX judged each small square of the picture by half of its pixels, so some were smoothed that need not be and others were not. The shadows at full size are now judged by the whole square as well.
- **The sparkle of earth and sand near lamps fades as in the game.** On ground with glints, LumeGX faded them too late with the distance from most lamps.

#### The light LumeGX had before
What follows is about the earlier lights, which run with `LARP_RT_LOWERED=0` or `LARP_SIMPLE_FLAT=0` on cards without ray tracing.
- **Full lighting in rooms no longer stays away on a full graphics card** (`LARP_SWRT_EARLY`, on; `0` goes back; cards of 8 GB and more without ray tracing in use). The light rays need a little memory of their own, and LumeGX asked for it only when you first came to a room. By then the game had often filled the card, and the rays stayed off until the next start. The memory is now taken at the start, when normal lighting is chosen. If you change from Simple to normal lighting in play on a full card, the light now comes back as soon as the card has a little room, before the textures do.
- **Normal lighting works in full with "Global illumination quality" on low.** The game then keeps a smaller store of light, which LumeGX took for a wrong one: rooms lost the light that surfaces pass on, the light behind windows and in glass, and the sun's part in it, for as long as the setting was low.
- **Light in the distance is complete at once after "Global illumination quality" goes from low to a higher setting.** The game made its tables of light for the old setting, so the far part was missing until the next change (`LARP_GI_TABLES_TITLE=1` leaves the game as it is).
- **Rooms lit by our own rays keep no old light in their mean level.** The level of the light in a room was still averaged with values from before the rays took over.
- **By night the street, people and cars no longer glow with the light of a room you were in before** (`LARP_PROBE_KEPT_NIGHT`, on; `0` goes back; normal lighting, cards without ray tracing in use). The light of the last room, a sunlit one perhaps, was kept for whatever had no light of its own yet, outdoors too: a glow that went along with you and was strongest on your own figure and car. Simple lighting has been without it since 1.0.14. A lit sign no longer brightens the whole street around it either.
- **Simple lighting: a dark room is dark sooner when you come from a lit one** (`LARP_SIMPLE_ROOM_LEFT`, on; `0` goes back; cards without ray tracing). The bright room's light level used to come along until you were some way in. And what comes into view as you turn in a room starts with its own light, no longer with that of the wall beside it (`LARP_PROBE_FILL_ROOMS=1` goes back), as it already does with normal lighting.
- **Simple lighting: what is far away has a light of its own** (`LARP_PROBE_FAR`, on; `0` goes back; cards without ray tracing). By night it had the light of the street you stood in, or none at all from the air; at dusk and from a plane the ground was far too dark; and by day a road under a bridge was as bright as one in the open.
- **Simple lighting: a street at dusk is no longer too dark** (`LARP_SIMPLE_DUSK`, on; `0` goes back; cards without ray tracing). It had only the light from high up in the sky.
- **Simple lighting: after a cut the light of a new place is there sooner** (`LARP_SIMPLE_AGAIN`, on; `0` goes back; cards without ray tracing). The first picture is still without it.
- **Our lighting does less work that nobody sees.** Simple lighting looks only at the places that need light, not at the empty ones as well. The light kept in the air rests by day, when nothing takes it, and what the light rays count for the log is counted in one frame every four seconds. The picture is the same. The lines about light rays in the log now tell of that one frame.

### Glass

#### Fixed
- **Glass no longer shows fine horizontal bands on AMD cards** (`LARP_HALF_LANES`, on; `0` goes back). Where the card works on 64 pixels at a time, half of them took the light of one and the same place.
- **Lamps no longer miss parts of the picture at many render sizes** (every card). The game sorts its lamps into squares of 32 by 32 pixels. Where a side of the rendered picture is no multiple of 32, as with most upscaler settings, it looked for each square's lamps up to half a square too far to the left or up, more so toward the right and lower edge. A lamp that only touched the part left out was missing there, which can show as dark corners on glass.
- **Fewer black squares in milky glass such as lamp shades and bottles** (every card). What lies behind such glass is blurred, and that blur now multiplies as the console does: a spot too bright for a number drops out there and no longer spreads over a square of the glass. This stops some of these squares, not all: an earlier step can still make such a spot, as on the console. It is a likely cause of lamp shades and bottles going black for a moment, not a proven one.
- **Less haze on shop windows and glass doors** (`LARP_SWRT_WORLD_HOLD`, on; `0` goes back; cards without ray tracing in use, with normal lighting). Near a doorway or a large window the dirt on the glass was lit as if by open sky from every side, because less than half of what stands around it belongs to the room. It now takes the room's light where there is a room.

### Frame generation

#### Added
- **FSR frame generation to a frame rate: Auto 30, 40 and 60** (by Ticklect). FSR adds just the pictures it takes to reach that rate, at even steps, as MVFG does. It needs FSR 3.1.6. On cards that run FSR 4's frame generation (RX 9000), and with AMD's own swap chain (`LARP_FSR_FG_PROXY=1`), FSR stays at 2x, and the log says why. **If your settings already say FSR with Auto, that was 2x until now and aims at the frame rate from this version on.** Choose *2x* to have it as before. Auto shows each of the game's own pictures a little later than 2x does, by up to about half a frame of the game. The first time Auto is used the graphics driver makes its shaders, and the game can stand still for a while, as with FSR 2x. FSR 2x itself is not changed.

#### Fixed
- **MVFG: the game no longer stands still the first time it is used after an update.** Its shaders were compiled in the middle of the game, which took many seconds. They are now made while the game starts, or on the side: until they are ready, which can take a minute or two the first time and longer on small processors, the game goes on without generated pictures (`LARP_MVFG_MAKE_ASIDE`, on; `0` turns it off).
- **FSR and MVFG: pieces of the black bars no longer appear in the middle of the picture** in cutscenes and with the idle camera (`LARP_FG_BARS`, on; `0` goes back). The generator took the bars for a part of the scene and moved them with it. Not with DLSS, HelixSR or FSR under AMD's own swap chain (`LARP_FSR_FG_PROXY=1`), where nothing changes.
- **MVFG: less ghosting and breaking up in motion** (Ticklect, #355). In a very fast turn of the camera the player's body and arms smear less. Barriers and fences you pass at speed no longer come apart into dots, and wheels, passing cars and thin wires stay whole more often. The dark last rows at the bottom of the picture are gone. Compared by its author on recorded frames with an RX 5700 XT. A generated picture can take up to about half a millisecond more of the card's time there. `LARP_MVFG_OFF` with `noflick`, `nowide` or `nowheel` turns the parts off.
- **More of the game's own pictures with MVFG on *Auto 30*, *40* and *60*** (Ticklect, #355). Where the game's rate goes evenly into the target, as 20 into 40 or 30 into 60, one late frame put the game's own pictures out of step for good, and nearly all pictures shown were generated ones. They now come back into step within some frames.
- **Two frames finished at the same moment no longer upset the pace of the generated pictures** (Ticklect, #355). It then counted as a step of 4 ms, and the next pictures came too soon after each other.
- **MVFG: car windows and what lies on them hold together better, and light and shadow on the road are steadier** (Ticklect, #323, #355). Dirt and marks on a window move with the glass, not with what is seen through it (`LARP_MVFG_PANES`, on; `0` goes back). Light and shadow on the road are chosen for a small piece of road, not for each pixel (`LARP_MVFG_ROAD`, on; `0` goes back). Both cost a little of the card's time for each generated picture.

### Frame rate

#### Added
- **The `F10` menu says what its graphics settings do and what they cost** (by Ticklect, #374). The upscaler's modes, frame generation, XeSS and local shadows show about how much of the card's time and memory a value takes, from players' logs of 1.0.16 on cards like yours; what was measured on your own PC goes first and is marked with `*`. Where too little was measured nothing is shown.
- **Field of view is a slider in degrees**, from 70 to 105 in steps of 5; 80 is the game's own view. Before, it was a percentage from 90% to 130%. A value you had set becomes the nearest step.
- **`F10` is complete in German, French, Polish, Turkish and Chinese.** The *Keys* tab was in English in these languages.
- **Real frame cap** (`LARP_REAL_FRAME_CAP`, off; by Ticklect, #346): a second cap on the frames the game itself makes, from 15 to 60 in steps of 1, in `F10` and on the launcher's *Display* page. The lower of the two caps counts, and the frames come at even intervals. At a rate your PC nearly always holds, frame generation runs more evenly and the card has less to do. Loading screens and films outside the game keep the game's own limit. With V-Sync, choose a rate that divides your screen's.

#### Changed
- **RX 5000: shorter shaders** for glass, see-through clothes, distant trees and reflections (`LARP_KILL_SPLITS` and `LARP_HALF_ADDER`), and for buildings, streets, people and cars (`LARP_ALIKE_READS` and `LARP_LOOP_EXITS`). All are on there; `0` turns each off. The picture is the same. For `LARP_HALF_ADDER` your card is checked at the start, and keeps the longer way if it differs.
- **NVIDIA and Intel: limits on numbers in shaders take one step in place of several** (`LARP_MAX_SHORT`, on there; `0` goes back). AMD cards had this already. The picture is the same.
- **Shorter shaders where the game asks whether a number is usable** (`LARP_CLASS_SHORT`, on; `0` goes back; every card). One comparison answers it in place of many steps. The picture is the same.
- **Without ray tracing the game no longer records work for ray-traced hits that cannot happen** (`LARP_RT_HIT_LOOPS`, on; `0` goes back).
- **Shaders no longer count what the card can tell them** (`LARP_LANE_SHORT`, on; `0` goes back; every card). Many ask for their place in a group, and took it from a count of the places before it. The picture is the same.
- **Fewer waits while models load** (`LARP_TEXTURE_STARTS`, on; `0` goes back). The game reads the start of some textures back; LumeGX now keeps those bytes instead of waiting for the card.
- **Packed signed numbers are read in fewer steps** (`LARP_FIELD_SHORT`, on; `0` goes back; every card). The picture is the same.
- **A little less work for the processor** while the game draws and loads. Depth-only draws are bound once on cards without mesh shaders (`LARP_MESH_DEPTH_BIND`), and threads wait less for one another when they write to the game's graphics heap (`LARP_FEED_RANGES`). Both are on; `0` turns each off.
- **The first start after this update takes nearly as long as the very first one.** Most shaders are made again. This happens once. Shaders that take the longest are made first, and where the count stands still for a while it now says that LumeGX is still working: one shader can take over a minute.

### Sound

#### Fixed
- **A sound that cannot be decoded no longer silences others.** A failure in the decoder could end a thread that decodes many voices, which then stayed silent until the next start. Now only that sound is left out.
- **The log no longer reports a failed playback device each time the game is closed**, and its line on sound now counts what really came late.

#### Removed
- `LARP_OPUS_REUSE_STATS`, a count for development.

### Menu and launcher

#### Changed
- **`F10` lists only what your card can use.** DLSS frame generation and MFG Unlocker are not listed on cards of other makers. On an NVIDIA card that cannot run DLSS frame generation, the menu says what is missing.
- **`F5` (on-foot keys in vehicles) shows a notice when it switches.** While it is on, `W` and `S` do not drive. The key is now in [Controls](docs/controls-and-input.md).
- **The option "Light through thin surfaces" is now called "Glass blur"**, which is what it does.
- **Launcher:** the upscaler's sharpening has every step of `F10`, and *Fullscreen* says that it is a borderless window.
- **The menu language *Automatic* now follows Windows** (by WikiDu). It gave the `F10` menu English on every PC. If your Windows is in another language that LumeGX has, `F10` is in that language after this update. A language you picked, in the launcher or in `F10`, stays.
- **On cards with less than 7 GB, the launcher and `F10` say what takes the card's memory:** frame generation, and the upscaler's modes with the largest pictures. The note stands beside the choice. No setting is changed by it.
- **The launcher says whether ReBAR (Resizable BAR) is in use**, on the Game page under Status, as the last session found it. Where it is not, a line says what it needs: the BIOS and the graphics driver, or on Windows before 24H2 Windows' Developer Mode, with a button to its page. Cards that may not support it, and another program's file beside LumeGX, have their own line. This takes the place of the line about Developer Mode. LumeGX changes nothing in Windows.
- **After a crash the launcher asks whether to send the logs to the LumeGX team**, in place of a report on GitHub. It asks once for each crash, and only where automated logs are off: *Send this time* sends your logs once (the last sessions, settings and crash notes), *Always send* turns automated logs on, *No* sends nothing. *Do not ask again* ends it, and a switch in *Tools* brings it back.
- **The logs sent name the DLLs of FSR, DLSS, XeSS and Direct3D that were replaced by another build**, by file name only.
- ***Report a problem* is now *Save logs as ZIP*.** It makes the zip and shows it, and opens no page.

#### Added
- **The upscaler's render size can be set freely**, from 33% to 100% in steps of 1: the slider *Render size* under the upscaler's mode, in `F10` and in the launcher. A mode moves the slider to its place, and you can tune it from there; the mode then reads *Custom*. `F10` shows the size in pixels. The game stops for a moment when it takes a new size, as with a new mode: when you let go of the mouse, at Enter, or two seconds after the last press. Before you go back to 1.0.16 choose one of the modes: its launcher does not know other sizes, and turns the upscaler and frame generation off. The modes give the same sizes as before. With HelixSR each new size needs its shaders made once, which takes some seconds.
- **The launcher says when the shader cache has become large**, and can remove only the shaders this version no longer needs. The next start takes no longer for it.

#### Fixed
- **Restart game in `F10` waits for the running game to end and for a save being written.** Before, the new game started beside the old one and could not use the store of unpacked game data. If a save is not done in time, the game goes on and says so. If the new game cannot start, a message says why. When the game restarts itself, it now also waits longer for a save.
- **Launcher: the mouse sensitivity for Darner's mouse and keyboard is a multiple of the default.** Most values were far too fast.
- **With the upscaler off, F10 shows the size the game really draws.** The game's own upscaler always draws at two thirds of the resolution. The *Render scale* row said 1/1 and the full size, and changed nothing. It is gone; the size now stands beside *Off* in the *Upscaler* row. A value saved for it stays in the settings file.
- **Focus marks people and things again on a Series S with the upscaler off** (`LARP_OWN_UPSCALER_MASK`, on; `0` goes back). What it marks was never brought to the size of the picture there, so nothing was tinted.
- **Launcher: a settings file whose saving was interrupted is put right.** The launcher tries to restore the last good file at the next start, and warns before it goes on if it cannot. If a file cannot be saved, the launcher names it, and the file from before stays.
- **Launcher: PLAY pressed in two windows at the same moment starts the game once**, and the log of the running game stays.
- **Small faults found and mended by WikiDu:**
  - **`F10` in Spanish** is complete, and older texts say what the options do now.
  - **Keys:** a trigger placed on Mouse3 to Mouse5 also works in vehicles. A key changed in `F10` keeps your note behind it in `controls.ini`. The launcher reads that file as the game does, so your own keys are no longer lost where the profile's name was written another way.
  - **Settings:** cleaning up `settings.ini` no longer removes a good value that stands above a bad one.
  - **Launcher:** the *Balanced* profile says 60 FPS, which it sets. The list of reports tells graphics cards from processors with a like number. After a crash inside LumeGX itself the launcher shows the reason.
  - **Downloads:** one that fails now clears its half-written file away, and one that ends before the length its server gave is no longer taken for complete.
  - **Achievements:** the time played is no longer set to 0 after `sessions.json` was saved in some editors.
  - **Button pictures:** a copy of one could take the number of another picture in the game's menus.

### Documents

#### Fixed
- **The guides say what the program does now**, and a switch no longer stands twice in the list with two meanings (by WikiDu). Also by WikiDu: building on Windows no longer downloads Rust during its check and works from any folder, and the log tools read today's logs and hide folder names with spaces.
- **Screens that are not 16:9** (21:9, 32:9, 16:10) show the game's 16:9 picture with black bars. The list of variables promised a native ultrawide picture, which there is not.

## [1.0.16] - 2026-12-26

### Lighting

#### Changed
- **Simple lighting: steadier rooms, with less glare from windows** (`LARP_SIMPLE_ROOM`, on; `0` goes back; cards without ray tracing). A room now has one settled light level that a window or a lamp in view hardly moves, so that light hardly builds up any more as you look from window to window, and fewer light spots show on walls. Rooms look a little flatter. Known: a dark room entered from a bright one stays too bright until you are some way into it.
- **Rooms reflect their own light by night too** (`LARP_NIGHT_REFLECTIONS`, on; `0` goes back). On cards without ray tracing, with our light rays in rooms, reflections that meet nothing on screen showed a dimmed night sky. They now take half the room's light at that place, as they already did by day. Not with Simple lighting.
- **Our light in rooms takes 7.5 MB less on the graphics card, without ray tracing in use** (`LARP_LIGHT_STORE`, now on; `0` goes back).
- **The lamps' mean level is not worked out at full night, when nothing takes it** (`LARP_LAMP_REST`, on; `0` goes back). The picture is the same.

#### Fixed
- **Open water reflects the sky again on cards without ray tracing** (`LARP_WATER_REFLECTIONS`, on; `0` goes back). LumeGX dims reflections there because in rooms they would show the sky, and it dimmed the water with them: too dark by day, black at dusk. Water inside a room stays as it was. The cause was found by Ticklect.
- **Automatic exposure on cards that run work side by side.** The game clears its brightness figures and fills them again without a wait between; on some cards that could turn the picture white. LumeGX now puts the wait there.

### Stability

#### Added
- **RX 5000 cards: a guard where many of them were lost at night** (`LARP_SKIN_LIST_BOUND`, on there; `0` turns it off). The card decides by itself how much of the distant windows' glow and of the light under skin it draws, and sometimes that number was senseless. Such a number now draws nothing and is told in the log. This guards against the hang and does not mend its cause. One cause is taken care of below (`LARP_PRESENT_HOLD`); there may be others, so a card can still be lost there. The report then says at which work and with what numbers.
- **To try: memory of streamed models is used again only when no recorded work can still read it** (`LARP_GEOMETRY_HOLD=1`, off). Against wrong shapes and lost graphics cards; it holds somewhat more video memory.

#### Changed
- **The report of a lost card names the programs of the mesh work that hung** (`LARP_MESH_BATCH_NAMES`, on; `0` goes back; cards without mesh shaders). Until now they stood in front of it, as work already finished. It also costs the processor a little less.

#### Fixed
- **A frame waits for the data the game still has to write** (`LARP_PRESENT_HOLD`, on; `0` goes back). When the processor was busy, a picture could be sent off early and drawn from data two frames old: wrong objects for a moment, and senseless numbers that could hang RX 5000 cards. It now waits for its data, for a tenth of a second at most. If the data is not there by then, the picture is still drawn without it, as before.
- **A possible freeze while the game changes its memory.** Two threads could wait for each other for good.
- **A possible stop of the game while textures stream in.** The count of the memory in use could fall below zero.

### Frame rate

#### Added
- **To try: even steps between pictures at the frame-rate cap** (`LARP_FRAME_PACER=1`, off). With *Allow tearing* off, the cap follows the refreshes of your screen, so that pictures do not stand one refresh too long and the next too short. Does nothing while frames are generated.

#### Changed
- **Less work for the processor in decoding the game's sound** (`LARP_XMA_SIMD`, `LARP_XMA_ACTIVE` and `LARP_XMA_SCRATCH`, all on; `0` turns each off). The sound is the same.
- **Less work where the picture cuts to another place** (`LARP_SLOT_BOOKS`, on; `0` goes back). The notes LumeGX keeps for each streamed texture are shorter, and textures that are already in place are left alone.
- **Less work for the processor in each draw** (`LARP_TABLE_FLAT`, on; `0` goes back). The lists of textures and buffers the game fills for a single draw are gone through once, with nothing kept for later. It helps most where much is drawn, as in the city.

#### Fixed
- **A frame-rate cap picked in the `F10` menu holds at once.** After a change from 30 to 60 the game stayed at 30 until another cap was picked.

### Frame generation

#### Fixed
- **A crash while changing MVFG's rate in the `F10` menu**, as from 1.1x to auto 60.
- **The `F10` menu can no longer start LumeGX's frame generation beside OptiScaler's.** It stays off whatever is picked, and the menu says why. Only `LARP_FG_WITH_OPTISCALER=1` allows both.

#### Removed
- **The frame capture on `F11`**, a tool for development. `F11` can be bound like any other key.

### Start and loading

#### Changed
- **The game's packed data is unpacked with libdeflate** (`LARP_LIBDEFLATE`, on; `0` goes back), which takes less processor time while the game loads and streams. The data is the same.

#### Fixed
- **After a graphics driver change LumeGX no longer makes every pipeline again when the driver still has its compiled shaders.** After a real loss they are all made again, as before.

### Controls

#### Fixed
- **Movement, look and trigger keys in `bindings.ini` count** (Darner's mouse and keyboard). Lines such as `MoveUp = T` or `RT = G` were left out; only those for buttons worked. By Ticklect.
- **The mouse comes back when a plugin or an overlay has taken it** (`LARP_MOUSE_WATCH`, on; `0` goes back). Windows gives a program's raw mouse motion to one window, the last that asked. LumeGX asked once and never looked again, so a plugin that took it, or let it go, left the camera dead until the next start. LumeGX now looks once a second, and when a click comes without motion data, and takes it back, at most three times in a row. If it stays lost, the camera follows the pointer instead. The log names the window and the file that took it.

## [1.0.15] - 2026-12-26

### Controls

#### Added
- **To try: keys and mouse in the game's own input system** (`LARP_CONTROLS=native`, off; game version 1.0.2.1 only). The game maps its controls to actions by name, and this version has no key for any; so far LumeGX pressed the buttons of a gamepad for you. With this it adds your keys and mouse buttons to the actions themselves: the game decides which action of a key counts, as it does for a gamepad. The keys come from `keys.ini`, one line an action, read again when you save it. Prompts show the key of the very action and follow the device you used last, also while they are on screen. Not seen in the game yet. See [Controls](docs/controls-and-input.md). The icons that follow the device are based on [larpcity/larp](https://github.com/larpcity/larp).

#### Changed
- **In vehicles the game waits 1.5 seconds after you last moved the mouse before it turns the camera back** (`vehicle_auto_center = auto`, now the default; game version 1.0.2.1). Before, only its own rules counted. Nothing changes with a gamepad, and a setting in your `controls.ini` stays: with `vehicle_auto_center = 1` the game's own rules alone count, as before. The file may say `1` without your having chosen it, after a reset of the controls in F10 or from the example file; `F10` > Controls > Auto changes it. `F8` or `F10` > Controls changes it while you drive.

#### Fixed
- **Looking round with the mouse over Windows Remote Desktop.** The mouse then gives places on the screen, not movement, and LumeGX left those out: the camera did not turn, with any of the keyboard and mouse modes. It now turns by their differences, and stops where the pointer stops, at the side of the screen too. The same goes for tablets and virtual machines. **The game has the mouse without a click now**, whenever its window is in front and neither the map nor the F10 menu is open; F6 lets it go. If you play with a controller, it stays free until you press a key or click in the picture. While you play, every mouse's pointer is hidden and kept to the game's window, no longer to one point in its middle; a mouse that moves as usual turns the camera as before. The log says now and then what came of the mouse.
- **A key you give another action in `controls.ini` no longer turns the camera as well** (`I` `J` `K` `L`).

### Lighting

#### Added
- **New light in rooms, and by night in the streets near you, on cards without ray tracing** (`LARP_LIGHT_RAYS`, on). LumeGX now follows light rays through the walls, floors and furniture around you, also behind the camera, and the game's own lighting program lights what they meet. So a room's light no longer hangs on where the camera looks, and comes closer to the picture with ray tracing. It needs normal lighting and a card with 8 GB or more; Simple lighting, other cards and ray tracing itself stay as they were. It takes about 140 MB of video memory (125 measured, 16 reckoned) and some time of the graphics card: on an RX 5700 XT 0.4 to 0.8 ms a frame in five scenes, and next to nothing in a furnished house by night (one run each). It was tested on two AMD cards only, an RX 5700 XT and a Radeon AI PRO R9700; if a card cannot run it, LumeGX goes back to the light of before by itself and the log says so. Some rooms are darker than in 1.0.14; in the rooms we compared, the game's own ray tracing is as dark. Still not right: a wall can stay too dark by day until you take a few steps, which ray tracing in the game does as well, and bathrooms can be somewhat too bright by day. **To change it:** choose the lighting in the F10 menu (Simple lighting has no rays), or go back to the light of before with **`LARP_LIGHT_RAYS=0`** in the launcher's **Environment variables** field. See [Lighting](docs/lighting-set.md).
- **To try: the room in a mirror on cards without ray tracing** (`LARP_MIRROR_ROOM=1`, off). A mirror in a room whose lamp is off was black, because the game lights the picture in it with probes that only rays can fill. While a mirror is in view they now get the light last seen about them. Seen with Simple lighting, by day and by night. Known fault: by day a window pane in the same room can show faint level lines.

#### Fixed
- **Turning around in a room no longer makes its light swing** (cards without ray tracing, with the new light in rooms). A wall that came into view took the light of the wall beside it and came right only over about a second; it now starts with its own (`LARP_PROBE_FILL_ROOMS=1` goes back). And a lamp that is switched on or off is told by the walls' own light, so that walls you turn to later have the new light sooner (`LARP_SWRT_SWITCH=0` goes back). Known: on a very fast spin small, faint shadows can still show until you stop.
- **Windows with Simple lighting: the picture opens less in a room by day** (`LARP_SIMPLE_GLARE`, on; `0` leaves it out; cards without ray tracing), and the frames of windows and glass doors are lit as the room. In the game hardly any difference was seen: windows are still too bright by day.
- **Simple lighting is steadier in rooms, and no longer lets daylight through the edge of what it knows** (cards without ray tracing). Three switches are on with it now, and `0` leaves one out. `LARP_KEPT_REST`: the light kept in the air of a room rests while nothing changes, so that walls no longer slowly grow brighter and darker by themselves. `LARP_KEPT_OWN`: a room seen through a doorway is no longer lit with the light of the room you stand in. `LARP_KEPT_EDGE`: long halls are lit more evenly, as their far end takes much less daylight where what is known of the world ends before a wall does. Known: by day windows can still be too bright; the light settles more slowly after a change; and long halls, and rooms seen for the first time after a load or a cut, can be darker for a while, by night above all. On cards with 8 GB or more, Normal lighting is the better choice.
- **Lamps and other small bright things no longer flash or wander over grass and walls, and no longer light the next room** (`LARP_PROBE_GLOW_HELD`, on; `0` leaves it out), with Normal and with Simple lighting on cards without ray tracing. A lamp's head, glass or tube now counts in the light around it only for as much room as it fills. A wide neon sign keeps its light, and so does a patch of sun in a room by day.
- **Old light no longer stays in the bounce light on cards without ray tracing.** After a skip of the game's time by hours a dark room kept the day's light for a while in the simple lighting (a test room was up to 24 times too bright); light kept from before such a skip was blended in again; light that nothing had found for too long never ran out; and trees and buildings at the edge of the sky counted into its mean. Seen in test rooms only, not in the game yet.
- **Trees far off no longer fade in and out as a grid of dots under FSR and DLSS.** The game's own anti-aliasing is off then, and with it the game gave its shaders the same frame number for every frame, so the dots stood still and could not be blended. The number now counts there too (`LARP_FRAME_NUMBER=0`: as before). It also moves the noise other shaders take from it.
- **The light of rays that find nothing is taken from the frame before for certain,** and not at times from the one being drawn; and a way that leads straight away from a window no longer counts as one through it.
- **Hair no longer glows in the shade on cards without ray tracing.** With *Ray-traced sun shadows* above low the game leaves the sun's shadows on people and hair to rays, which an RX 5000 card does not trace: they were missing, and hair in the shade shone orange. On such a card the setting now stays at low, whatever is chosen. Not seen in the game yet.
- **The clear before the reflections' filter takes the texture that filter reads.** It took the last one its thread had seen, on one run 1,414 times of 2,048 the wrong one, and water lost its reflections for a frame. Not proven in the game at the same place yet.

### Launcher

#### Added
- **RDNative (experimental driver), for RX 5000 cards only and off until you turn it on.** It takes the place of AMD's Direct3D driver, for this game alone. It is a separate closed-source program, not part of LumeGX and not in its ZIP: **Tools** > **Get it** downloads its latest release from [its own page](https://github.com/SonicRaT/RDNative/releases), checks the SHA-256 and asks whether to turn it on. One switch turns it off again, **Remove** deletes it, and a newer version is only named, never taken by itself. It can crash the game or lose the graphics card, which then needs a restart of the PC; the launcher turns it off after a lost card. The first start with it takes minutes, and more frames are not promised. Tried only on the RX 5700 XT with 8 GB. Its own logs go into the logs' zip.
- **The launcher says how old an AMD graphics driver is.** The Game page shows the driver, its date and whether it is recent. With one that is more than a year old the launcher recommends an update at the start, once a week at most, with the version found and the one recommended; `Don't tell me again` ends it, and you can play all the same. It says nothing for laptop cards, whose drivers come from the PC's maker. An update may not solve everything: players' logs do not show that newer drivers lose the graphics card less often.

#### Changed
- **The old start scripts are gone from the repository** (`play-rx5700xt.cmd`, with its variable `LARP_STREAM_BUDGET`, and `teste-cpu-i3.ps1`). The launcher starts the game, also from a build of your own; the README says how.
- **The option *Smoother frame generation* is now called *Separate queue for frame generation*,** in the launcher and in the `F10` menu, and its text no longer promises smoother pictures at 60 Hz (`LARP_FG_PRESENT_QUEUE`). When the screen limits the frame rate (60 Hz with 2x, say), the game's frames can come unevenly with it, and it adds input delay. Since 1.0.14 the game's own queue shows even pictures too, so the option is seldom needed. It stays off by default, and your choice is kept.

#### Fixed
- **A graphics card that is too old is told so.** To owners of a Radeon RX 400 or RX 500, or of some older AMD cards (R7 260, R9 285, R9 290 and R9 Fury among them), the launcher recommended the newest driver, though we know of none for these cards that has what the game needs. It now names the card and says that, as the README does. Other refused cards get the message they had.
- **The launcher knows the Radeon VII as a card without mesh shaders**, as the RX Vega, and recommends settings for it accordingly.
- **Home's *Upscaling* list shows both of HelixSR's networks.** With Preset K installed beside Model E the list only said "(HelixSR)", and the choice between them stood on the Quality page alone. Each DLSS mode now has both next to it, and one click picks the mode and the network.

### F10 menu

#### Added
- **How much a graphics setting weighs, beside its name.** Three small bars in the list, and at the right a meter: Low, Medium, High, None or Not measured, whether it loads the graphics card, its memory or the processor, and which values are lighter or heavier than the default. It is a guide, not a promise of frames: the ratings come from what the project has measured and from 1691 players' logs of 1.0.14, most of them from RX 5000 cards. Cards that trace rays have their own ratings for lighting, global illumination and reflections, the last two "Not measured" until there are logs from such cards.
- **What a setting takes of the graphics card's memory, measured on your own PC.** Stand still with F10 open for a few seconds, change a setting and wait about 15 seconds: each value tried then says how many MB more or less it takes than the one set now. The figures are kept in `vram_measured.ini` beside the settings. Settings that go by what is around you (textures, distances, crowds) and those that need a restart have none. Not seen in the game yet.

### Frame rate and frame generation

#### Added
- **To try: even frame generation with OptiScaler or ReShade beside LumeGX** (`LARP_FG_PLACE_GUESTS=1`, off). Since 1.0.14 the generated pictures come at even steps, but not where another program's `dxgi.dll` or `d3d12.dll` lies beside `larp.exe`. To try, seen even beside OptiScaler 0.9.5 and ReShade 6.9.1 on one RX 5700 XT. The log says at the start which way is used and why.
- **Frame generation in small steps, and to a frame rate.** With MVFG the *Frame generation* row of the F10 menu is a slider from 1.1x to 4x, and *Auto 30*, *Auto 40* and *Auto 60* add just the pictures it takes to reach that rate: a game at 22 to 28 frames a second is shown at an even 30. The launcher has the same under Quality. The frame-rate cap is best at the rate chosen or under it. DLSS, FSR and XeSS keep their whole steps.
- **A capture of the last frames, for looking into MVFG's pictures.** With MVFG on, `F11` starts to keep the last 120 frames in memory with the depth, motion and camera it is given; `F11` again writes them to `captures` beside the `bin` folder (some 25 MB a frame at 1920x1080). A recording may go on for longer: of up to 5 minutes before those, half a second of every two is written as it goes, some 7 GB a minute, while 20 GB of the disk stay free (`captures` may be a link to a folder on another disk); below that the picture says so. It keeps fewer where less than 3 GB of memory would stay free. Nothing is sent anywhere, and until the first press nothing is kept.

#### Changed
- **Never two frame generators at once.** Where OptiScaler is loaded and its `OptiScaler.ini` has it generate frames, LumeGX's own frame generation stays off for that run; the log and the `F10` menu say so. To use LumeGX's all the same, choose "off" there and then a value, or set `LARP_FG_WITH_OPTISCALER=1`. LumeGX knows OptiScaler by what its file says of itself, whatever it is called; under a name LumeGX did not know before, the window-size picture, the even steps and the request for upload heaps on Windows before 24H2 are now off beside it too, as beside its `dxgi.dll`. Tried with OptiScaler 0.9.5's FSR frame generation on one RX 5700 XT. The rule is from Mandy (`4fe1419e7`), the way to find OptiScaler from larpcity/larp.
- **MVFG makes no pictures while you look through a scope or binoculars** (game version 1.0.2.1; `LARP_MVFG_SCOPE=1` goes back). The cross came out doubled and outlines wobbled, as a scope's cross and lens are not in the depth and motion the game gives. The game's own frames are shown there, clean, but only as many as the game makes. What was wrong there was found and measured by Ticklect (#322).
- **MVFG frame generation breaks up less in motion.** What stands still is placed by the game's own camera and depth, what neither frame shows is filled from the background beside it, and what moves by itself follows the camera's arc. Fast camera turns tear and flash less, there is less ghosting around the car one drives and the player, shadows on the road drag along less, and passing cars, wires and subtitles smear less. Behind the blades of a helicopter its body has fewer holes (seen on recorded frames only, not in the game yet). Measured on an RX 5700 XT on recorded play, making again every second real frame from its neighbours, which doubles the usual gap: 7.7 % of the pixels clearly wrong in heavy traffic, 13.0 % before; 11.2 % in a lane, 18.4 % before; 11.9 % in traffic at sunset, 13.6 % before; 13.2 % on foot, 13.7 % before; 3.8 % in a long clip at night, 4.5 % before. On a made-up street at a turn of 14 degrees a frame 0.7 %, 7.9 % before. Behind the car one drives at speed, the road it hides in both frames no longer comes out in blocks with pieces of the bumper, and its shadow leaves much less of a second outline behind it (seen on recorded frames only). Trees that pass close by have fewer dots of sky in their leaves, still more than with the generator before. Some single pictures come out worse than before, and hard flicks, leaves, smoke, flashing lights and rotor blades still show faults. It takes some 1 ms more of the card's time a generated frame at 1920x1080, and up to about twice as much as before in the hardest turns. Where the camera does not say what the game's motion vectors say it is not used. Each rule can be turned off (`LARP_MVFG_OFF`).

#### Fixed
- **Frame generation turned on in F10 with the upscaler off now works.** It makes its pictures from the upscaler's, so with that off it was shown as on and did nothing. The upscaler there was before is turned on with it, and the menu says so.
- **The frame-rate cap holds after a slow frame too.** The frame after a late one came sooner, to catch up: at a cap of 30 one of 45 ms was followed by one some 14 to 25 ms later, over the cap for that moment. A frame now comes one interval after the last or, if it is late, at once (`LARP_EVEN_PACING=0`: as before). Near the cap, with uneven frames, the average can fall a little.
- **DLSS, FSR and MVFG frame generation keep their even steps at a low frame rate.** At some 20 to 25 frames a second LumeGX took the ordinary waits for the graphics card for another program holding its presents, and let go of the even placing for a minute, the third time to the end of the run: about half of the pictures then came right behind another. What counts as long now goes by the time between the pictures, and where it does let go it tries again after 2 seconds, then twice as long each time, up to a minute.
- **Fewer loose specks beside thin things in MVFG's pictures.** Beside a rod or a rail some pixels of the background had its colour. A thin thing the game itself draws dotted stays so (seen on recorded frames only).
- **A target such as *Auto 30* no longer makes pictures that are nearly the one before again.** About one in fifty was.

### Stability

#### Added
- **The log says how old the input of a picture is:** every 30 seconds one line with the time from the start of the game's tick, in which it reads the controls, to the present and to the graphics card's end, and how much of it the frame-rate cap slept. Nothing is timed differently for it. The texts of the frame-rate cap and of frame generation now say what each does to the controls: a PC that makes more than 30 frames answers sooner at 60, and with frame generation the controls answer later.
- **Mods' menus and overlays find the right graphics queue more easily.** Some take the first queue of the graphics card they see for the one that shows the picture; with the wrong one the card is lost (0x887A002B). LumeGX now uses that queue first (`LARP_GRAPHICS_FIRST=0` turns it off). This helps only programs that are there from the start, and has not been seen to prevent a loss yet. The log also names the other programs loaded into the game, those beside `larp.exe` too.
- **After a lost graphics card the next start tries the way made for that place, on AMD cards.** For three places where cards hang LumeGX has another way of doing the work: uploads on the copy queue, the lit windows far away at night, and on RX 5000 a part of the light. After losses there (one early in the world for the uploads, else two in a row) the next start on that PC takes that way by itself; the log, the crash record and the launcher say so. After ten hours of play without a loss it is tried the usual way again, and a way that did not help is dropped. Nothing changes on a PC that lost no card. Whether these ways end the losses is not known yet. What was learned is in `lost-places.txt` beside `crashes.log`; `LARP_LOSS_LEARNED=0`: never.
- **The report of a lost graphics card says more, on AMD cards under Windows.** When the card stopped at a memory address, the report now names the places in LumeGX's lists of views that still showed that address, what they belonged to and when they were given back. For this LumeGX reads the address of each block of streamed textures once, when it is first used. It is on for everybody, needs about 2 MB of memory for each large list of views and does nothing in a frame that brings no new block. Checked on an RX 5700 XT and an RX 9000 card. It does not prevent a loss: it is there to find the cause. For an address below 4 GB, where no log so far showed anything of LumeGX or the game, it lists pictures whose entry, read as a buffer's by mistake, could give it. That is a hint, not proof.
- **The log and the crash record say how long Windows has been up at the game's start,** and Windows' own count of its starts. With that the logs can show whether a restart of the PC after a lost graphics card makes a difference, which is not known yet. Read once at the start, nothing during play.
- **The record of what the graphics card was doing when it stopped tells five more works apart:** the depth of field, the light kept for our probes, the upscaler and both sharpening passes. Until now a report could only name four of them together. Found in a log by icyFri.
- **The same record tells the first works of the sky apart,** where an RX 7600 stopped twice, and the report of a memory address says when only the upper half of it is wrong. Until now that read like a wrong number in a list. It helps to find the cause, it is not a cure.
- **RX 5000 cards: the report of a lost card tells the size of one piece of work** that sets its size on the card itself, where two such cards stopped. It shows whether that size was senseless (`LARP_LOST_SIZES=0` leaves it out).
- **RX 5000 cards only: a limit on how often the lit windows of distant houses are drawn at night**, so that a wrong count made by the graphics card draws nothing: a precaution at a place where four such cards stopped, not a proven cure (`LARP_WINDOWS_BOUND=0` leaves it out).

#### Changed
- **`LARP_SMALL_KEEP=1` means something else than in 1.0.14.** There it was a test that never gave small things on the graphics card back; now it keeps them up to a limit, on every card, and only `LARP_SMALL_KEEP=all` is the old test. Found by icyFri.
- **Shutting Windows down with the game running is no crash any more.** The launcher took such a session for one, and its zip said `stopped`; now it says that Windows ended the session, unless the game had crashed, lost the graphics card or stood still. A kept log no longer guesses that the power went where a line above it tells the reason. Found by icyFri.
- **A game that froze is called that.** Where the game's window no longer answers and Windows closes it, the launcher says so in plain words, and no longer `exception 0xcfffffff`. Found by icyFri.
- **A crash for want of a DLL names it.** Where a DLL that is loaded at its first use is missing, or lacks a function, the crash record has the names of both (exceptions 0xc06d007e and 0xc06d007f).
- **A refused graphics card is told of better.** The log gives its number and its driver's version, and the message names Radeon RX Vega and Radeon VII, which have what the game needs with some drivers at most. Found by icyFri.

#### Fixed
- **On a full graphics card, changing the upscaler or its quality could leave the game at about 5 frames per second until the next change. That is far rarer now** (`LARP_TARGETS_BELOW_POOL`, on for cards with less than 10 GB; `0`: as before). The memory most of the game's pictures share now comes before the other pictures when Windows decides what stays on the card. (By icyFri.)
- **After a change of graphics settings on a full card, LumeGX no longer takes slow memory for the card's own.** It checks where Windows put the memory of the game's render targets. On an RX 5700 XT about one bad place in five was called good, as the PC's memory answered hardly at all just then. An answer now counts only if the PC's memory is read about as fast as before on the same PC. And such memory is not made again up to three times any more: that never helped, and took 0.4 to 1.3 seconds (`LARP_POOL_MAKES=3`: as before).
- **After a lost graphics card, the program of a finished draw is no longer blamed for work behind it, on AMD cards.** The next start translates the program of the draw where the card stopped in a safer form. When it stopped in the upscaler instead, LumeGX noted the last draw before that. Such a note of 1.0.14 and before for one program (`456f02b52910aabc`) is taken out of `no-live-quads-learned.txt` once.
- **The log names the upscaler's files:** HelixSR's, and those beside AMD's loader, by version, size and the start of their SHA-256. The names alone do not tell, as other programs' files stand in for them. And after a lost card the record tells the copies made for frame generation apart from the upscaler and the sharpening.
- **On AMD cards with the separate queue for frame generation (`LARP_FG_PRESENT_QUEUE`) the game's window becomes borderless before the first picture.** Otherwise the first pictures go into a window with a frame, and all picture buffers are made again a moment later, in the middle of the load. On one PC with an RX 5700 XT two starts in a row hung there. Until the window has changed, 10 seconds at most, it stays black; the game waits for nothing. Everybody else starts as before. `LARP_BORDERLESS_FIRST=1`: on every card, `0`: never. Not seen in the game yet.
- **A slow start is no longer taken for a hang.** On a PC with a slow disk and little free memory the game's own watchdog closed it while it still opened its files, before the first picture. The watchdog is now told to wait until the first picture, 3 minutes at most, counted from where the game itself begins (`LARP_SLOW_FRAME_FEED=0` leaves it as before); a start that is really stuck is still closed, after some 3 and a half minutes. Not seen in its own case yet.
- **A crash is written down even where its report fails.** The first fault now goes into the crash record, with its code and place, before anything that can fail itself; the full report follows. Before, a crash with damaged memory or a full stack could end the game with no record, or with one that named a fault of the report. On for everybody. If the report could not be made, the record says `the report of it failed itself`. Not seen in the game yet. The same holds where Windows itself fails while it looks for what handles the fault: that ended in a record of a full stack, which said nothing of the cause.
- **The launcher no longer takes a mended fault for a crash.** Where a part of LumeGX fails, gives up its work and the game goes on, no crash record is left.
- **A click on *NVIDIA shader heap* in the `F10` menu could freeze the game for good.** Windows asks for Administrator rights there, and the game's window waited for itself meanwhile. The question now stands apart from the game: the game goes on, the row says that it waits for Windows, and the menu tells you when the rights were given or refused. Four such freezes are in players' logs of 1.0.14. Not seen in the game yet.
- **The sun's far shadows in turns did nothing on PCs with 16 processors (threads) or more** (`LARP_CASCADE_TURNS=1`, off): all four distances were drawn in every frame there. Not seen in the game yet.

### Speed

#### Changed
- **Less work and less waiting in every frame.** Changes that were built for this version and off are now on. `0` turns any of them off, `1` turns it on where it is not by itself; one line of the log (`switches that save time`) says which are on and why the others are not
  - LumeGX no longer sends to the graphics card what no draw reads: `LARP_PAGES_USED` and `LARP_FED_POOL_NARROW`, on every PC. `LARP_PAGES_EARLY` sends some of the rest sooner, where Resizable BAR is in use
  - On cards without ray tracing in use the game no longer writes down its ray-tracing scene (`LARP_RT_BOOKS`) where the new light in rooms does not run, as it needs that scene; and our light there does less work (`LARP_LIGHT_MEANS`, `LARP_LIGHT_EXITS`)
  - On AMD cards without mesh shaders (RX 5000) a checking step no longer holds up the drawing (`LARP_MESH_CLAMP_EARLY`)
- **The longest render passes are begun early enough not to be waited for** (`LARP_PHASE_ORDER`), on PCs with 12 processor threads or more and cards without ray tracing in use; `0` turns it off. City by night, RX 5700 XT and i5-10600K, rendered at 960x544 for 1920x1080: 29.5 to 25.9 ms a frame. With 8 threads frames were shorter too but came less evenly, so it stays off there; with 32 there was no gain and no harm
- **Measured with all of these on, `LARP_LIGHT_STORE` too, no ray tracing in use, and without the new light in rooms, which costs 0.4 to 0.8 ms of that again on the RX 5700 XT:** RX 5700 XT with an i5-10600K: 10.5 % more frames in a scripted city run (32.4 to 29.3 ms a frame), and about 11 % more in the prologue's jail, rendered at 1480x832, where the processor is the limit (30.0 to 27.1 ms). Where the graphics card is the limit there is less to gain. Radeon AI PRO R9700 with 32 processor threads at 1664x936, set to run as a card without ray tracing and mesh shaders: 19.9 to 18.8 ms in the city, 20.4 to 19.0 indoors. With ray tracing in use three of them act at most, and that is not measured. **NVIDIA and Intel cards were not measured**
- **The new light in rooms costs the processor less where it is not needed** (`LARP_RT_BOOKS_HOLD`, on together with `LARP_LIGHT_RAYS`). For that light the game writes down everything around you in every frame. While nothing in view uses it, as outdoors by day, this now rests, with one full look every few seconds, and starts again when a room comes into view. On an RX 5700 XT with an i5-10600K a frame in the city by day is about 1 ms shorter while you stand, and less than that while you move; indoors nothing changes. `LARP_RT_BOOKS_HOLD=0`: as before.
- **Less of the graphics card's memory in use**, by three settings that are on by default now. Measured on one RX 5700 XT in a scripted city run, one run each way: about 230 MB less as a card of 8 GB; with the new light in rooms on, about 90 MB less by our reckoning
  - Small buffers the game uploads share graphics memory on every card with memory of its own, no longer only on those with less than 7 GB (`LARP_SHARE_UPLOADED`). Graphics in the processor stay as they were
  - Small buffers the graphics card writes share it too, on AMD cards with memory of their own (`LARP_SHARE_WRITTEN`). The game's compute work then runs on the main graphics queue. NVIDIA and Intel cards keep the old way for these: they were not measured
  - Without ray tracing, the buffers of our light are made when they are needed and by the size of the picture, on every card (`LARP_LIGHT_BUFFERS`)
  - Back to the way of 1.0.14: `LARP_SHARE_WRITTEN=0;LARP_SHARE_UPLOADED=0;LARP_LIGHT_BUFFERS=both` in the launcher's **Environment variables** field; each can be set alone. `play.log` says at the start which are on and why
- **To try: a smaller store for our light in rooms** (`LARP_LIGHT_STORE=1`, off): 7.5 MB less on the graphics card, for cards without ray tracing in use. The phone's light in a dark room is not checked with it yet

## [1.0.14] - 2026-12-23

Fixes and options on top of 1.0.13, many of them for faults from players' logs: a full memory, frame generation, light at night, less of the card's memory in use, and options that did not do what they said. "Not seen in the game yet" says that nobody has met the fault with the fix to confirm that it is gone. The game's shaders are translated again once after this update.

### Windows' memory

#### Changed
- **Fewer of Direct3D's command lists are kept.** Each holds memory of the graphics driver's. LumeGX kept one for every list the game made and for all the graphics card had not run yet, some 900 for about 200 recorded a frame. The game's lists take one now when they are recorded, and it serves the next as soon as it was sent (`LARP_LIST_BACK_EARLY=0`: once the graphics card has run it).
- **Emptied texture memory no longer counts against Windows' limit (RAM and page file together).** Memory of the game's streamed textures that was already empty still counted against the limit; it is given back whole now, and taken again when the next texture comes (`LARP_ARENA_DECOMMIT=0`: as before). How much it is depends on what is loaded: in one test scene the game's total was the same as before.
- **A changed graphics setting with too little memory left no longer asks for up to 1.65 GB more.** When Windows refuses the memory for the game's picture buffers on cards that share it among them, each buffer was made on its own, which takes more than what was just refused, and the game could close. LumeGX now goes on asking for the shared one. The picture is black or incomplete until it is there, and the notice about the memory says what helps (`LARP_POOL_INSIST=0`: as before). Seen on an RX 5700 XT with the refusal forced: the memory came after 17 seconds, and the picture was whole again. Once the memory is there the game sets its picture up once more, by itself: without that, people could be left with no body and no shadow until the next change of a graphics setting.
  Where Windows is out of memory and refuses such a page at first, LumeGX asks again for up to 8 seconds, and if it stays refused `play.log` and the crash record say so. A copy that passes over such memory while more of it is given back no longer fails.
- **About 0.1 GB of the game's memory that nothing uses no longer counts against Windows' limit** (`LARP_PAGES_ON_MAP=0`: as before).
- **Compiled pipelines no longer pile up in memory as fast on a slow disk.** At a first start they are made faster than some disks take them, and all that waited stood in memory; another project saw 17 GB on one PC. With more than 512 MB waiting, LumeGX now slows down while the game starts, by up to 50 ms a pipeline, so that the disk can catch up. It is a brake, not a hard limit, and it never waits in play (`LARP_PIPELINE_BLOBS_QUEUE_MB`; `0`: no brake). Not seen in its own case yet.
- **The Windows page file is made larger earlier when memory runs low.** LumeGX already had Windows enlarge it with under 1 GB of memory left (RAM and page file together). In players' logs a load took the last 2 GB in about 4 seconds, and the file up to 2 seconds to grow, so it could come too late. It is now asked for from 2 GB left on, by one or two GB. Only where Windows manages the size of the file, and only if its drive keeps 10 GB free; Windows makes it small again at the next start of the PC. `LARP_PAGE_FILE_AHEAD=0`: as before. Not seen in the game yet.
- **You are told of too little memory before a save is loaded, not only once it has run out.** What Windows has left when the game starts decides whether it runs short, not how much the PC has: in players' logs two of three runs that began with under 12 GB left (RAM and page file together) ran short, and next to none with over 16 GB. The launcher now asks before the start when less than 18 GB are left, and without that question a small notice in the game's menu says so once under 12 GB: close other programs before you load a save, or make the page file larger. In every language of each; `LARP_MEMORY_NOTICE=0` turns the one in the game off. Not seen in the game yet.
- **For PCs with little memory, to try:** `LARP_HEAPS_FIRST_TOUCH=auto` takes the game's own fixed memory from Windows as it is used, not whole at the start. It is off, as the game itself may pass some of it to Windows before using it.
- **Cards without mesh shaders (RX 5000) with 6 or 8 GB: less memory for what mesh programs write.** The buffer takes 128 MB on a 6 GB card and 192 on an 8 GB one, in place of 256 (`LARP_MESH_RECORDS_MB=128`: as before).
- **The settings of equal pipelines are kept once.** The game makes some 96,000 pipelines of about 1,600 different settings, and LumeGX kept a copy for each, about 50 MB in all.
- **LumeGX's own memory allocator is mimalloc 3.7.3 (was 3.3.2).** In a test outside the game it held a quarter to a third less memory that nothing uses.
- **Equal pipelines share one object of the graphics driver.** Many of the game's pipelines come out the same on the PC, and each kept its own copy in the driver. On cards without mesh shaders (RX 5000) that was about every second one. Existing caches are used as they are.
- **The sun's shadows need far fewer pipelines, and nothing is made for them when you change the shadow setting.** The game makes each of its pipelines for the sun's shadows sixteen times, for four distances at four shadow settings, and they differ in two numbers. Where the graphics driver can take those numbers while drawing, LumeGX makes one: 1,250 instead of 20,000 over all settings. A change of the shadow setting made about 5,000 anew before, and shadows could be missing meanwhile. The new ones are made once at the first start. The log says `host can: dynamic depth bias` and whether it is used; elsewhere, and with `LARP_DYNAMIC_DEPTH_BIAS=0`, all is as before. Not seen in the game yet.
- **To try: the sun's far shadows drawn in turns** (`LARP_CASCADE_TURNS=1`, off). The game draws all four distances of them every frame. With this the nearest is drawn every frame and the others every second one, which leaves the graphics card less to do. Shadows of people and cars further away are then a frame late in every other frame.

### Stability

#### Fixed
- **RX 6000 and later: one cause of a lost graphics card in streamed geometry closed.** Buffers of streamed geometry have places with no memory behind them. Direct3D promises zeros for a read there, but in our test an RX 9000 card was lost by one kind of read (the same address for a whole group of lanes; AMD's Linux driver has a workaround for the same fault on RX 5000 to RX 9000). On AMD cards from the RX 6000 on these places now show real memory with zeros in it. Whether players' losses came from it is not known. `LARP_ZERO_TILE=0`: as before.
- **GTX 10 cards: textures the game packs while it plays.** NVIDIA's driver refuses the game's two programs that pack textures on these cards, and what they should have made was missing. LumeGX now has a plainer program of its own for each, used only where the driver refused the game's (`LARP_PACK_OWN=0`: as before). Its results were compared with the game's on Windows' software graphics device and are as good; we have no GTX 10 card to try it on.
- **OptiScaler no longer turns off the AMD workarounds.** It can name an AMD or Intel card "NVIDIA GeForce RTX 4090" to the game, so that DLSS is offered. LumeGX believed it and left out everything that keeps AMD cards from being lost, and used what is made for NVIDIA's cards. It now asks Windows itself which card is there, and `play.log` says once where the two differ. DLSS through OptiScaler is offered as before. On such a PC the shaders are made again once.
- **Geometry that shaders pick by a number no longer stays an old copy.** When LumeGX took another copy of such data for the graphics card, the place shaders find it by could go on showing the old one, which nothing brought up to date any more. It is made again now (`LARP_SLOT_REMAKE=0`: as before). Our logs had counted up to 40 such places in a run; what they looked like in the picture is not known.
- **A texture read through a sampler that is not there yet is smooth, not noise.** Such places in the graphics card's list of samplers took the nearest point of the finest level alone, which flickers on anything not close by, though LumeGX meant them to be smooth. Found in the code (another project saw it first); whether it is part of vehicles whose parts turn noisy for a moment is not known.
- **AMD cards with ray tracing: no rays into a scene that is not there yet.** At the first start after a driver update the game sends its first rays before it has built what they go through. Other projects saw AMD cards lost there, at every such start. Those few dispatches are left out now until the scene is built (`LARP_RT_DROP_UNBUILT=0`: as before). We have not seen the loss ourselves.
- **The wait for pipelines before the game starts can no longer last for ever.** A pipeline that was asked for again at the moment another thread was done with it was counted twice and taken off once, and the menu or load screen then waited for one that does not exist. The count is right now, and the wait ends by itself after 3 minutes in which nothing at all was made (a slow first start, where something is made all the time, takes as long as it needs); `play.log` says so. No player's log shows this fault for certain.
- **One large read of the game's files no longer holds up all others.** Packed data goes through a buffer of 32 MB, and a read that had to wait for room in it stopped the reads of every other queue as well, also those that need none of it. They go on now (`LARP_DSTORAGE_PASS=0`: as before). How much sooner models and textures come by it is not measured.
- **The draw of the depth of field is checked before it runs.** The graphics card itself works out how much of it there is to draw, and some players' cards stopped in that draw. A number no picture can need, which could keep the card busy until Windows gives it up, now draws nothing, and the log says so once with the values. We have not seen such a number yet: the line would be the first proof of one (`LARP_INDIRECT_CLAMP=0`: as before).
- **A lost graphics card is told of by its cause, and the picture no longer stands for minutes.** When the card is lost many parts of LumeGX notice at the same moment, and the first to end the game wrote the record, often about something that had only failed because of it. Now the first one reports and all others wait. The record has what the card was at, which lists it had and their programs, also when the graphics driver hangs while it is asked: after 12 seconds the game ends with what is known. And where every part of the game stands in the driver, LumeGX asks after 5 seconds without a picture whether the card is lost; before, that could take three minutes.
- **With frame generation on, a changed graphics setting no longer loses the graphics card on our own test PC (RX 5700 XT).** 1.0.12 and 1.0.13 gave all of frame generation's memory back at such a change, also its smallest parts, a few KB, and the card was lost there within seconds of one of the first changes. Those parts are now kept and used again. What still used their addresses is not known yet, nor whether other losses in players' logs have the same cause (`LARP_FG_KEEP=0`: as before).
- **The small textures the game makes anew all the time keep their memory on the graphics card.** Each had memory of its own that was given back as it went, some fifty times a second in the city, and on our test PC (RX 5700 XT) the card was lost where something still used the address of a small thing that had gone. They now share a few 4 MB heaps that stay for the run. Whether losses in players' logs have this cause is not known (`LARP_SMALL_POOL=0`: as before).
- **A shader left over from version 1.0.0 is no longer used.** Who unpacked a newer version over 1.0.0 kept its file for the sun's shadows, which is slower than what replaced it. LumeGX passes over it, and `play.log` says so.
- **Graphics settings changed quickly one after another no longer pile up memory on the graphics card.** Each change that needs it makes the game's picture buffers and the upscaler anew, while the graphics card may still work with the old ones. LumeGX now leaves 3 seconds between two such changes from its menu and then takes the last value you set. With DLSS the old upscaler goes before the new one is made, so the picture may stand for some frames. Other projects saw several gigabytes too much after five changes in ten seconds; it was not measured in LumeGX.
- **A draw no longer takes its numbers from memory that already belongs to something else.** For some constants and flat shapes LumeGX read the game's streamed memory only when the work was sent to the graphics card, and by then the game could have given that memory to another object: wrong values for one draw. They are read at the draw now, and checked. How often it happened is not known.
- **LumeGX asks the graphics card before it makes a buffer view in a format the card may not have.** Direct3D answers one it does not take by giving the card up, and the game stops. Such a view is left empty now, and `play.log` names the first one's format. Whether the game has any is not known.
- **People and other meshes no longer read past the end of their data on the graphics card.** Their programs find it by an address that has no size, at places other data names. Where that data was wrong or not there yet, such a read could go gigabytes too far, and a card that finds no memory there is lost. The programs now read zeros past the end (`LARP_ROOT_END=0`: as before). All shaders are made again once.
- **AMD cards: a shader that looks for a buffer where the game has put a texture reads zeros.** Some shaders pick what they read by a number they work out. Where that number led to a texture, the texture's description was taken for an address, which can lie anywhere, and a card that finds no memory there is lost. Found in the code; not known to be the cause of losses in players' logs. The same now holds for what shaders write that way, where a wrong slot meant a write to any address: into a texture's slot nothing is written.
- **Render targets that share memory wait for each other.** The game lets them take each other's place within a frame, and says which ends and which begins. LumeGX dropped a part of that wait, so late writes to the old one could land in the new one. Whether that caused wrong pictures or lost cards is not known (`LARP_POOL_HANDOVER=0`: as before).
- **RX 7000 and RX 9000: the cure for a lost card that RX 6000 has is on there too.** AMD's compiler can work out a wrong address where a pixel shader takes a texture's number from a table, and the card then reads outside everything it has. Reading that number as one value for all threads avoids it. Other projects report cards lost in fights with the police on an RX 7900 XTX and RX 7800 XT, and no more with this; we have not seen it. It is on for every AMD card now but an RX 5000 whose driver offers byte offset views, which stays as it was (`LARP_HEAP_FIRST_LANE=0`: off). The shaders are made again once.
- **Shaders with loops inside loops now have one limit for all of them together.** Each loop had its own limit, for the case that the game's data is not there yet, but three inside one another still came to two million rounds for a pixel, and to billions in some computations: enough to lose the graphics card. Loops in which the threads of a group wait for each other keep only their own limits, so that none leaves the others waiting. Correct data stays far below the new limit (`LARP_NEST_LIMIT=0`: as before).
- **The shadows of lamps: the graphics card's walk over a place's lights ends by a count, whatever it finds.** Three loops of the two programs ended only once each thread had said it was done, so a fault in who was still at work could have kept the card in them without end. It is not shown that a card stopped for this. After a lost card, `play.log` now also tells these programs and the two behind them apart.
- **Objects at the edge of the screen are no longer taken for hidden there.** The game leaves out parts of things that stand behind something nearer, and asks a small picture of the depths for it. Where a part reaches past the screen's edge, the console reads "nothing in front" there; LumeGX read the depth at the edge instead, so that a part coming into view as you turn could be missing for a moment. The same test for patches of water is mended too. Tested outside the game only (`LARP_GATHER_BORDER=0`: as before).
- **Many fires at once no longer break the fire's own shape and its place on the map.** The loop that walks the fires near a place was stopped after 256 rounds (128 for a pixel), also with right data where many fires burn: the rest was not drawn, or drawn as long slabs. In the 20 programs with that loop (the map of fires, burning plants near and far) it now has the same limit as in computations, 4,096. Not seen in the game yet.
- **Two places where a shader could read an old value are closed.** Some shaders read a number and change it only if it is still the same, again until it is; the card's nearest cache could answer with the old one each time (`LARP_COHERENT_SWAPS=0`: as before). And where threads of one group share memory, a host compiler was free to read before the write another thread had made (`LARP_GROUP_FENCES=0`: as before). Lens flares, particles and light lists use both.
- **Two more surface shaders take the form that did not lose the graphics card on AMD.** Three had it already; larp-amd found two more in reports from RX 7000 and 9000 cards (`LARP_NO_LIVE_QUADS`).
- **Torn mouths of characters on AMD cards.** The shader that shapes faces hands data from one of its threads to another, which could read what was there before. Other projects saw it as torn mouths and found the cure; ours is for this shader alone, as it makes others slow to build. Not seen in the game yet.
- **The textures of the phone, the menus and the HUD no longer wait behind the world with a full memory for streamed data.** 1.0.13 let the files of screens past, but told them by their kind, so the pictures a screen shows still stood in line with houses and people, and where refused loads filled the game's loader they were not let in at all. They are now told by who asks for them, and may take what the screens may (up to 384 MB past the budget; `LARP_STREAM_LOAN_NEEDED`). Not seen in the game yet.
- **The game no longer writes over its own memory when one of its lists gets very long.** It keeps the size of a list of records in 16 bits, and at 64 KB, about 1,360 records of one kind, wrote the next ones in front of the list, over something else: a crash later, somewhere else. LumeGX keeps such a list below that by letting its oldest records go, and says so in `play.log` (`LARP_RECORD_SETS=0`: as before). Found by GIMZZY; not seen by name in players' logs.
- **A rare cause of crashes in the game itself is gone.** The game shares 40 wait events among its background work. Once 32 were in use together it lost 8 of them for good, and with none free it used one that does not exist, which could end it with a jump to address 0. LumeGX hands them out correctly now, and adds more when all are in use (`LARP_WAIT_POOLS=0`: as before). The fault was found by the PengVIn project; it is very rare in players' logs.
- **A game run under Wine or Proton says so.** The head of `play.log`, every crash record, the launcher's status list and the bug report form name Wine's version, the system under it and whose Direct3D 12 is used. Until now such a report looked like one from Windows.
- **MFG Unlocker is no longer loaded on AMD and Intel cards.** It is made for NVIDIA cards. On an RX 5700 XT the game closed when frame generation was turned on with it, inside Intel's `libxess_fg.dll`. The log and `F10` say that it was left out; the launcher no longer asks for its `winmm.dll` there.
- **XeSS frame generation: the depth and motion vectors it reads are kept until the graphics card is done with them.** They could be let go too early when the picture size changed or frame generation was turned off. No fault is known from it.
- **Rays of the game's shadows and reflections never begin at a distance below zero.** Six of LumeGX's own shaders passed the game's value on unchecked, and Direct3D does not allow one below zero. No fault is known from it.
- **RX 7000 cards: cables and power lines are drawn without one setting that other projects saw such cards hang with.** They lost the graphics card within minutes in places, and no more without it. Far cables can look slightly thinner. We have not seen it ourselves; `LARP_CABLE_CONSERVATIVE=1` draws them as before. Other cards are unchanged.
- **A load screen with a full memory for streamed data no longer ends the game in one more case (exit -2147483645).** The game ends itself when it loads with that memory full and finds nothing more to give back. LumeGX already lent it more memory while the game was held to wait for its streaming; another kind of load, which holds the game without that pause, passes the same check and got nothing. It is now lent for as well, from the first load the full memory refuses in it, up to what the game has on its console, and the loan goes back as the memory is given back after it. A load with room is as before. For cards with a lowered budget for streamed data (`LARP_STREAM_LOAN`). Found in the code; not seen in its own case yet.
- **A load screen that a full memory holds for good now gets past it, on every card.** Where all of the memory the game has for streamed data was in use and nothing came in, the game ended itself (exit -2147483645), or its load screen stood for ever: one of its waits has no end. LumeGX no longer lets it end there, and where a load screen lets nothing in for 3 seconds the game may take up to 1 GB more until it is over, on a full graphics card too. `play.log` says so in either case, and now also says what the game does when that memory is full. `LARP_STREAM_LAST_NET=0` leaves the game to end itself. Seen on an RX 5700 XT with the memory made small on purpose: the game played on where it would have ended. Not confirmed on a player's PC yet.
- **Models and menus are loaded with little of Windows' memory left (RAM and page file together).** 1.0.12 kept the last 256 MB of it for the graphics driver, whose failure had ended games, and held the game's own streamed data to that too: on a PC that rests with less left, loads were refused without Windows being asked. They now go down to 128 MB, and what you wait for (menus, the phone, scripts, and anything that has waited for a second) to 64 MB, with the 128 MB LumeGX holds back let go for it first. The driver keeps the rest, about twice what we measured it to take at once on a Radeon AI PRO R9700. With nothing left at all loads still wait: closing other programs or a larger page file helps. Tried on an RX 5700 XT with Windows' memory made short on purpose.
- **Loads that wait for Windows' memory no longer keep a processor thread busy.** The game's loader ran each of them in full again and again. They are now left out until there is enough for them, and tried within a hundredth of a second then. Not seen in the game yet.
- **A few reads that Windows refuses no longer stop all streaming.** Near the limits of the PC's memory Windows can refuse a read of the game's files for a while (error 1450). The thread that had it slept until it went through, for up to 20 seconds, and on processors with 12 threads or fewer there are four such threads. The read is now put back and tried again at its time while the others go on. Tested outside the game.
- **A change of graphics settings on a full card no longer risks the graphics card's loss.** Textures are moved off the card for a moment while the new pictures are made. Where Windows refused to bring them back for 10 seconds, LumeGX went on without them, which the graphics card does not survive. It now waits for them, says so in `play.log` every 5 seconds, and ends the game after a minute without them, with the reason and what helps in the launcher's message (`LARP_POOL_SEAT=0`: textures are not moved). Not seen in the game yet.
- **The option *Texture memory* is gone from the `F10` menu and the launcher for now.** It can bring very coarse textures and objects that come late, and needs more testing first; a value you saved is no longer used, but stays in your file (*Streaming memory* stays as it is).
- **A cause of graphics card errors one minute after a change of the upscaler, its quality or the resolution is gone.** Since 1.0.12 LumeGX checks for a minute after such a change that the game's picture memory lies on the graphics card. When it was done it gave back the check's own memory, and on an RX 5700 XT the card could still read it: in players' logs the card was lost within a second of that moment, exactly a minute after the change, four times. The check now keeps its 36 MB until the game ends.
- **A Radeon keeps its workarounds where a mod gives it NVIDIA's number.** Some mods tell the game that an AMD card is NVIDIA's, so that it offers DLSS. LumeGX believed it too and left out what it does for AMD cards only, some of it against the loss of the graphics card. It now goes by the card's own number and name, and says so in the log. Not tried with such a mod yet.
- **What was refused memory for a moment comes back once there is some.** An effect whose program the driver had no memory for was missing for the rest of the run, and so were materials, objects and shadows whose data could not go up to the graphics card. They are asked for again now, at a slow pace. If the memory for the game's picture buffers comes late three times in a row, the game sets its picture up again once there is memory, five times at most. The log says every half minute what is still missing. Found in the code and in players' logs; not seen in the game yet.
- **Textures no longer stay blurry after Windows was short of memory for a moment.** The game loads the finer levels of a texture once. Where Windows refused LumeGX the memory to bring them to the graphics card, they were lost, and the texture stayed coarse until the game changed its detail the next time. They are kept now, up to 128 MB, and go up as soon as there is memory; the game does not wait for it. The same holds for video pictures and textures that the game writes itself. Found by an outside review of the code; how often players had it is not known.
- **Models no longer reach the graphics card before their data does.** Where Windows refused LumeGX the memory to bring a newly loaded model's data to the graphics card, the card was given the place for it all the same, and read what lay there before as points and counts until the data came. That can show as torn shapes, and a wrong count can keep the card busy for very long. Such a model is now read from the game's own memory. Found in the code; not known to be the cause of graphics cards lost in players' logs, and not seen in the game yet.
- **The passes of LumeGX's own lighting no longer read or write what is not theirs in the frame.** One could read shadow data of an earlier frame, and one wrote into lighting data the graphics card was still reading. The repeated passes of five other programs now have an upper limit, so that a wrong count cannot keep the graphics card busy without end. Found in the code; whether players saw anything of it is not known.
- **Memory that the graphics card may still read is held longer in three places.** Frame generation now holds the game's picture and its interface until its own work with them is done. What a ray tracing scene is built of stays until the card is done with the scene that takes its place. The lighting leaves out a picture of an earlier frame whose memory may hold something else by now. These gaps were found in the code; none is shown to be the cause of the graphics cards lost in players' logs. Not tried in play yet.
- **A picture where Windows refuses the first one.** In a player's log Windows refused the game's window its swap chain at the start, LumeGX asked for the same again at each of 2,537 frames, and the game ran without a picture. It now asks for plainer ones at once (without tearing, with two buffers, with 8 bits a colour), asks again after short pauses, and after two seconds puts the picture into a window of its own over the game's. The log says what was refused and what worked. The same goes for a change of the picture's format (HDR) that is refused, which left the window without a picture for good, and for XeSS frame generation's swap chain where Intel's code makes only half of it. Not seen in the game yet.

#### Added
- **For vehicles and other things that flash black, noisy or see-through:** once a minute the log says what happened to textures that can look so, if anything did (`textures that may have looked wrong, in the last minute`). It tells the possible causes apart. If you see it, note the time and send `play.log`.
- **The log says how long Windows waits for a graphics card that does not answer** (`TdrDelay` and `TdrLevel` in the registry, which some guides tell players to change). They are only read.
- **The log names what the graphics card was doing when it stopped, at the first failure too.** Until now that needed a second failure: the first log said only that the card was gone. The card now keeps a small record of the pass it has begun and finished, in every run, for less than 0.1 ms a frame (`LARP_CARD_MARKS=0` turns it off).
- **The log says how the game ended when the launcher's window is closed during the game too.** Until now nobody was left to see it (1.0.13 closed the window at the game's start by default; it hides now), and the log of a game that was ended from outside just stopped. A small part of the launcher now waits without a window (about 3 MB) and writes the end's code into `logs\play.log`. The game's log also says when its window loses and regains the focus, is closed by the player, is asked to close by another program, or ends with Windows.
- **A freeze that ends with the game's own watchdog names the unfinished job.** Where a thread of the game waits for a group of the game's jobs for 10 seconds and more, the log says which of them are not finished. Only read, and only then.

### Memory of the graphics card

#### Fixed
- **Less of the card's memory and a sharper picture on screens and windows under 4K.** The game draws its interface for a 4K television, and LumeGX made the whole picture that large for it, also for a window of 1920 x 1080: the game's picture was stretched to twice its size and then scaled down again by Windows. The picture now has the window's own size. At 1080p that frees about 50 MB of the card's memory, and about 100 with frame generation at 2x, whose copy of the interface shrinks too. With the resolution set to the window's size the game's picture reaches the screen pixel for pixel, and only the interface is scaled, once: as sharp as before at 1080p and 1440p, and with cleaner thin lines in smaller windows. A window that you resize is followed half a second after you let go. Where the picture's size changes, LumeGX now also waits for the pictures already on their way to the screen; it did not before, which can lose the graphics card. Should Windows refuse the new size, the old picture stays on, stretched, and the size is asked for again after 5 seconds, then less and less often. At 4K nothing changes, nor with XeSS frame generation or AMD's own swap chain (`LARP_FSR_FG_PROXY=1`). `LARP_WINDOW_PICTURE=0` brings the old way back. The memory figures are calculated. Tried in a window on an RX 5700 XT; not yet borderless, with HDR or beside an overlay. With another program's `dxgi.dll` or `d3d12.dll` in `bin` (OptiScaler) it stays as it was in 1.0.13.

#### Changed
- **The game's small buffers share graphics memory on cards with less than 7 GB.** The game keeps some 2,500 buffers of a few KB, about 11 MB in all, and each took 64 KB or more of the card, as Direct3D places a buffer on 64 KB. On such cards they are now parts of a few larger buffers, which takes about 0.15 GB less of the card and of Windows' limit (RAM and page file together). `LARP_SHARE_UPLOADED=1`: on every card; `0`: as before. Not seen on a 6 GB card yet.
- **A heap of the game's that nothing uses is not made.** It took 194 MB of Windows' limit as a Series S and 563 MB as a Series X, and nothing in the game's code was found to use it. `LARP_SPARE_HEAP=1`: as before.
- **Render targets take a little less of the graphics card's memory** on cards with less than 10 GB for the game. LumeGX places the game's render targets over each other as the game does, and now tries several hundred orders for it instead of one and keeps the smallest. At 1080p on an RX 5700 XT that is 814 MB instead of 866. The log says what it came to (`alias pool: 644 members packed`).

### Loading

#### Changed
- **The first start after an update keeps far more of the shaders it translates.** They were made faster than one thread wrote them to disk, and what found no room was thrown away: on our test PC (RX 5700 XT) 12,000 of 18,000. The next start translated them again, and so did a thread in the background while you played. Now up to four threads write them, and while the game is at its menu or loads the world the translating waits a moment for the disk where it has to (`LARP_CACHE_WAIT=0`: it does not). On a very slow disk, or with little of Windows' memory left, some can still be lost. In play one thread writes what is left, slowly. How long the first start takes with this is not measured yet.
- **Later starts are held shorter at the menu.** LumeGX read the shaders of nearly 90,000 pipelines at every start only to find that they are made already. It now keeps a list of them and looks only at those the game is likely to draw, which also takes less of Windows' memory during the start. The first start after an update of LumeGX or of the graphics driver, or after a setting that changes shaders, looks at all of them once more (`LARP_MADE_LIST=0`: every start does). By estimate from our test PC's logs about 2 of 4.3 seconds there, more on slower processors; not measured in the game yet.
- **To try: a shorter stop as the world appears after a load.** The game uses all its render targets and shadow maps for the first time in the world's first frame, and LumeGX made them there one after another, some 0.2 seconds of a stop of half a second on our test PC. With `LARP_TARGETS_AHEAD=1` those the last run's world used are made while the game still loads, if the graphics card has room for all of them. Off until it is tested in play. The log now says what such a long first frame was spent on.
- **The menu takes input sooner at every start after the first.** LumeGX reads the list of some 88,500 pipelines from earlier runs on several threads and works out each one's name once instead of up to four times: 0.35 seconds instead of 3.8 on a Ryzen 7 5800X. The menu then no longer stands still for three seconds after the last pipeline is made, but for half a second once the game has stopped creating them. The same pipelines are made, in the same order of importance, and the world still waits for all it needs, so the picture is the same. A first start, which has no list, waits as before.
- **A start looks for its saved pipelines in one go.** Each of some 54,000 files was opened to see whether it is there; their 256 folders are listed once now. For 70,000 files that is 16 ms instead of 480 or more on a Ryzen 7 5800X, with the same answer for every one. On that PC the menu comes up no sooner for it, the pipeline threads just have some 40% less to prepare.

#### Fixed
- **A pipeline there was no memory for can no longer be counted twice.** It could where the game asked for it in the very moment it was put off, and the wait at the menu then had no end. Found by reading, not seen in a log.
- **No white flash before the world appears.** The first picture of the world after a start was all white for one frame between the loading screen and the fade-in; the loading screen stays up for that frame.

### Launcher and `F10` menu

#### Changed
- **The startup video is skipped by default.** The **Skip startup video** switch under PLAY is on, and starts the game with its own argument for it (`-skipToIIS`). Turn it off to see the video.
- **Automated logs are kept 7 days, not 90.** The project's intake deletes them sooner now, and the note at the switch on the Tools page says so in every language.

#### Fixed
- **Key caps in the game name the right key.** Keys without a cap of their own (`F1` to `F12`, the numpad, `CapsLock`, `Home`, punctuation) left the Xbox icon or showed another key of the same button; they have one now. A changed aim, shoot or D-pad key is shown before the built-in one, and a trigger bound to a mouse button no longer shows the button it replaced. A key changed in `F10` > Controls still shows from the next start, as the game loads its button icons only once.
- **The *Vehicle detail bias* no longer goes down to -1.** The game multiplies every distance at which a car changes its detail by this value plus one, so -1 made all of them 0. That is the likely cause of cars that a player saw covered in a dot pattern, with a coarse body over the detailed one: their setting was -1. The lowest is now -0.5, which halves the distances. A saved, imported or launcher default of -1 is taken as -0.5, and `play.log` says so. Not seen in its own case yet.
- **The *Draw distance* keeps its part for objects.** The game stores a value of its own over the detail distance of objects when it starts its detail system, and only the *Object detail distance* was put back after that. Now what the *Draw distance* makes of it is put back too, and the log says which of the two options asked. An *Object detail distance* of your own still wins, and with neither set, or the draw distance at 100%, the game's value is left alone. Found in the code; not tried in the game yet.
- **The automatic *Texture memory* limit is switched off where 1.0.13 missed it.** 1.0.13 turned the old default `auto` off once, as it makes textures coarse on full cards, but only where the launcher's own file had it: one in the game's `settings.ini` alone was taken for a choice and stayed. It is now switched off once there too. A launcher that 1.0.13 left at `auto` cannot tell whether that was chosen, so it is switched off once as well, and `play.log` says so; an `auto` chosen after that, in the launcher or in `F10`, stays. An imported settings file never brings this limit, and importing one before the first PLAY does not keep the old `auto`. A limit in MB is not touched.
- **`F10` > *Upscaler* > *Off* is the game's own upscaler on Series S too.** With the console set to Series S, *Off* still ran DLSS, or FSR without DLSS, at the size chosen last, and sharpened it. Now the game's own runs there as it does on Series X, at the game's own render size, without sharpening or generated frames, as the menu says. A saved *Off* acts from the start. The log names what runs.
- **An upscaler that is chosen but not there gives way to DLSS, or FSR without DLSS, on both consoles.** On Series X the game's own ran then. The menu says which one is missing and which runs in its place; only *Off* is the game's own by choice.

#### Added
- **HelixSR's own frame generation in the launcher** (*Quality* > *Frame generation*: HelixSR 2×, experimental). It needs HelixSR and may not be faster than FSR's; no profile or suggestion chooses it. Getting HelixSR brings its file along (checked by its SHA-256). Where HelixSR is there already, *Game* > *Status* offers that part alone: nothing is built again, but the release comes as one file, so it is a download of 281 MB. Without the file the choice is kept and frame generation is off, and the list says so.
- **The launcher's *Sharpening* goes up to 200% too, and shows percents as `F10` does.** A choice kept while its files are missing (DLSS or XeSS, say) is shown by its name instead of the word it is saved as.
- **Field of view**, in the `F10` menu under Controls > Camera: from 90% to 130% of the game's own view in third person, on foot and in a vehicle. On foot 100% is about 79 degrees across at 16:9, 115% about 91 and 130% about 102. It works at once and is saved. Cutscenes, aiming, scopes and first person stay as they are, and 100% (the default) is the game's own picture. A wider view draws more and costs frame rate: by our estimate 15 to 35% more at 115%, 30 to 70% more to draw at 130%. In one run each on an RX 5700 XT, 130% took 32.4 ms a frame where 100% took 30.0. `LARP_FIELD_OF_VIEW` does the same, and `off` leaves the whole thing out. Right after some saves are loaded the game's own view shows until you move the camera.
- **`F10` > *Sharpening* goes up to 200%.** Under DLSS, HelixSR and XeSS 100% sharpens less than FSR's 100%. Above it a second pass adds more under every upscaler, held near the brightness of the pixels around so that edges get no halo. Up to 100% nothing changes, and the game's own upscaler is still not sharpened. (`LARP_SHARPENING` takes up to `2`.)
- **Allow tearing (G-SYNC / FreeSync)**, in the `F10` menu under Picture, off by default and taken at the next start: a picture goes to the screen as soon as it is made instead of at the screen's next refresh. That is less delay, and a screen with variable refresh (G-SYNC, FreeSync) can follow the game. Without variable refresh, tear lines can show in motion. Until now this was so only on 4K screens, as LumeGX's picture was larger than every other one. With it on, a borderless window has exactly the screen's size instead of one row more. It has no effect with XeSS frame generation, AMD's own swap chain or `LARP_WINDOW_PICTURE=0` (4K screens stay as they were), nor with `LARP_NO_TEARING=1`. If a screen says "No signal" with it, turn it off. `LARP_TEARING=1` does the same. With it off no screen under 4K tears any more: where the game's first pictures came without its 4K interface, 1.0.13 let such a screen tear though nobody had asked. Not tried in the game yet.
- **A notice when Windows is out of memory.** With next to none of Windows' memory left (RAM and page file together), models and menus come late, by up to 23 seconds in players' logs, and nothing on the screen said why. A small notice at the right edge now says so, and what helps: closing other programs, or a larger Windows page file. It stays 15 seconds and comes at most once in 5 minutes, never over the notice that shaders compile. A load screen that lets nothing in for 10 seconds for want of that memory shows it too. It is in every language of the menu; `LARP_MEMORY_NOTICE=0` turns it off. It does not make the memory last longer.

### Frame generation

#### Fixed
- **MVFG and XeSS frame generation no longer move or smear the interface at 3840x2160.** As a Series X or PS5 Pro at that size the game draws its interface into the scene's picture; everywhere else it has a picture of its own. DLSS and FSR were given the picture from before that already. MVFG now makes its pictures from it too and puts the interface back where it stands, and XeSS is given it (`LARP_FG_HUDLESS=0`: as before). In players' logs about 50 of 2,900 runs with frame generation were in that case. MVFG's part is tested outside the game, XeSS's is not; neither seen in the game yet. (Found by the Larp-Navi project.)
- **MVFG frame generation: moving outlines no longer shimmer.** Where several moving points of a frame came to the same place in a generated picture and were alike in distance and speed, chance decided whose motion counted, anew in each picture. It is always the same one now. Tested outside the game; not seen in the game yet. (Found by the Larp-Navi project.)
- **The pictures of DLSS, FSR and MVFG frame generation come at even steps on the game's own queue too.** With the graphics card as the limit, LumeGX sent the game's own picture at its time, but the card then had most of the next frame to do before it came to it: the picture was shown right before the next generated one, short and long steps in turn. That was so in 1.0.11 and before, and again in 1.0.13, which took the queue of their own away from the pictures by default. A picture is now put among the game's next work where the card comes to it at its time (`LARP_FG_PLACE`). *Smoother frame generation* is no longer needed for that. With another program's `dxgi.dll` or `d3d12.dll` in `bin` (OptiScaler) they come as in 1.0.13. Where another program holds LumeGX's presents for long (a frame limiter, an overlay), that would hold the game's own work too: after four such waits in two seconds the pictures come as in 1.0.13 for a minute, and `play.log` says so.
- **Turning frame generation on in play no longer leaves the picture standing with *Smoother frame generation* on.** 1.0.13 made a new swap chain for the window then; on a player's PC Windows refused it, and the old one was gone. The one there is stays now, and the pictures go through their own queue from the next start. If the window's picture cannot get another count of buffers for frame generation, the game goes on with those it has.
- **Frame generation comes back sooner after Windows was short of memory.** It went off under 1 GB left to give out (RAM and page file) and asked for 2 GB to come back, which some PCs with 16 GB never had again in play. It now asks for 640 MB over the limit, about what it takes itself at most.

#### Added
- **Experimental: HelixSR's own frame generation (2x) as one more type of frame generation in `F10`, on any card.** It needs HelixSR, with the file of its release in HelixSR's folder `fg` (`LARP_HELIXSR_FG`, docs/environment-variables.md), and may not be faster than FSR's. LumeGX neither ships nor chooses it. It goes off for the run at its first failure. If the game ends while it starts, the next start leaves it off until you choose it again. After it has run, NVIDIA's own frame generation comes back at the next start of the game. Tried so far on an RX 5700 XT and, for a short time, on a card of the RX 9000 generation.

### Graphics

#### Fixed
- **Glowing signs no longer light up everything around them at night with Simple lighting.** A neon sign in view could turn the street about it almost white: the light a street gets from what stands in it counted the sign's tubes as if they were a lit wall. They count for no more than a lit surface now. The signs themselves glow as before, and rooms and the day are as they were (`LARP_SIMPLE_SIGNS=0`: as before).
- **With Simple lighting a street at night no longer glows with the light of the room you came from.** The light of the last room was kept for places whose own light is not known yet, in the street too, so after a sunny or brightly lit room a dark street could be many times too bright and stayed so. And after a rest or another skip of time the light of the hour before went on for several seconds; it is gone much sooner now (`LARP_SIMPLE_FORGET=0`: as before).
- **At a native 4K render size the indirect light is worked out for the whole picture again.** Direct3D runs at most 65,535 groups of a pass in one go. LumeGX ran the last step of the indirect light in two goes, enough for 1440p and for 4K with an upscaler. At native 4K, and on wide screens at full size, only the first quarter of the picture was done and the rest kept old light. It now takes as many goes as the picture needs, and so do the passes of ray-traced reflections and sun shadows that can grow past the limit there. Nothing changes at 1440p and below without ray tracing. If a pass still asks for more, as much as possible is done and the log says so once.
- **Water cannot show pieces of other pictures at its edge on cards with less than 10 GB for the game.** The game's water reads the last frame's copy of the scene, and on such cards LumeGX could put other render targets over that copy. Other projects saw coloured dots along the water's edge and blue water from it; we have no such report. The copy now has its memory to itself, for 6 MB of the card's at 1080p and at most some 22 at 1440p. Not tested in the game. `LARP_ALIAS_OWN=0`: as before.
- **RX 7000 cards: car glass is drawn as on other makers' cards.** One of its shaders crashes AMD's compiler on RX 9000 cards and was left out on every AMD card, so car glass was black, flickered or was missing. Other projects run it on RX 7000 cards without a fault. We have none to test with: should the compiler fault there, LumeGX catches it and leaves the shader out as before. `LARP_AMD_GLASS_PREPASS=0` leaves it out.
- **A flashing sign or a car's headlights no longer make LumeGX's lighting forget the light off screen.** Without ray tracing the light of what the camera has seen is kept for a while, and dropped when a lamp is switched. A bright sign or a car that passes counted as such a switch, so the light in a street could change each time. Most of what is in view must change now, and of lights that flash only the first change counts. For the simple and the normal lighting. Not seen in the game yet.
- **Textures sampled with gradients and 16-bit coordinates are read at the right place.** The translated shader took the gradients for 16-bit values too, and its coordinates from one of them. None of the game's shaders we have use this kind of sample, so nothing should look different. Found by an outside review of the code.

### Performance

#### Changed
- **Cards under 7 GB keep all the shaders of earlier sessions ready again.** 1.0.13 kept 2,048 of them there and 1,536 under 5 GB, to save the card's memory. Another project did the same and took it back: a player's RX 7600 stopped for up to 2.7 seconds in play, and twice for over a minute as the world appeared. Not seen with LumeGX, but not worth the risk. `LARP_DRAWN_CAP=auto` keeps fewer, as 1.0.13 did.
- **Memory for uploads is taken from Windows in parts of 32 MB, not 128, on every PC.** Until now only PCs with less than 40 GB of RAM and page file together had the small parts. Another project measured 50 to 80 ms for a large one, and it is taken whenever the ones there are full, in play too. Not measured in LumeGX. `LARP_SMALL_HEAPS=0`: 128 MB, for the card's own as well.
- **While memory is short, the memory for draws' numbers that a busy scene left over is given back after 10 seconds.** Up to 128 MB of it stayed for the whole run, on the graphics card or in the PC's memory.
- **Memory for uploads is no longer given back and taken again several times a second.** Uploads come in bursts, and each took its memory from Windows anew: some 7 parts of 32 MB a second in the first minute and a half of play in one of our logs, up to 0.1 s for one. Threads that needed one at the same moment took one each, and Windows makes them one after another; now one thread takes it and the others share it. Emptied parts wait 10 seconds for the next burst, at most 256 MB of them, and none while Windows has little memory left. Whether short stops go with it is not measured yet.
- **Nine of the game's compute shaders run faster on the RX 5000 series** (`LARP_HOST_WAVE`): clouds, wind, haze, shadows of animated people and others. They were written for groups of 64 threads and AMD's driver there ran them in halves: together about 0.1 ms a frame. These nine are translated anew once on those cards; no other card's shaders are.

#### Fixed
- **A shorter stop as the world first appears on a new installation, on cards without ray tracing.** Three small programs of LumeGX's own lighting were compiled while the game's first frame of the world waited for them, half a second in the middle in players' logs. They are now made at the start with the others. Not measured in play yet.
- **A change of graphics settings no longer looks through ever longer lists of addresses.** The game shows some of its memory at many addresses, and each one it mapped again had LumeGX gather all the others that show the same bytes, only to leave them aside where they were many. They are now counted first. Not measured in play yet.
- **HelixSR ("DLSS" on AMD and Intel cards) no longer stops the game when it is first used.** The graphics driver compiles its shaders at its first picture: 4 to 10 seconds, and up to 27 in players' logs, each time the driver's own shader cache does not have them (a new installation, a new driver, another quality). LumeGX now has them compiled beside the game: while it loads, or, picked in the `F10` menu, while the upscaler used until then goes on; the menu says so. From *Off*, from one HelixSR quality to another, with another resolution, and where the card has no room for it beside the other upscaler (some 230 MB at 1080p, 400 at 1440p, 900 at 4K), the change comes at once and the game goes on with its own coarser picture, scaled up, until the shaders are there. (In players' logs this was the largest cause of stops of 5 seconds and more: about four in ten.) Frame generation makes no pictures in those seconds. Without HelixSR chosen nothing changes. `LARP_HELIXSR_AHEAD=0` turns it off. Not seen in play yet.
- **To try: `LARP_FG_MAKE_ASIDE=1` starts FSR frame generation without stopping the game.** The first time, the graphics driver compiles its shaders for 12 to 24 seconds in players' logs, and the game stood still for them. With the variable the game goes on and the generated frames come later. Off by default. Not tried in play yet.

### Speed

#### Changed
- **Cars cost the graphics card less.** The game's paint and body programs nest many conditions, and our translation tested all of them again at every step inside. What a pixel's way there has settled is now left out: the four largest car programs come out about 12 to 16% shorter from the card's compiler and need up to 40% fewer registers on an RX 5700 XT. Some 270 pixel programs change in all, and none gives another result. `LARP_PATH_CONDITIONS=0` turns it off.
- **RX 5000: what mesh programs hand to the drawing takes a seventh less memory traffic.** Values the console packs two to a word stay packed (`LARP_MESH_RECORDS_HALVES=0` turns it off).
- **A little less work for the graphics card, with the same picture**: lit surfaces take less of its time, and on cards without mesh shaders (RX 5000 and older) so does the preparation of the models the card decides on itself. Together about 0.1 ms of a frame on an RX 5700 XT, too little to see in the frame rate.
- **The fog over the picture costs the graphics card less on cards with waves of 64 lanes.** Where everything round a pixel is as far away as the pixel, one filtered sample of the far fog takes the place of four moved by noise. Edges take the game's samples as before. The fog can look a little smoother (`LARP_FOG_APPLY=0`: the game's own program).
- **Three pieces of repeated work are left out.** The table of the tone curve is made again only when it changes (`LARP_CURVE_ONCE=0`), a depth plane that nothing is known to read is cleared and not drawn (`LARP_FIRST_PLANE=draw`; photo mode and scopes were not looked at yet), and the entries of a descriptor table are looked at once, not twice (`LARP_TABLE_ONE_PASS=0`). With each switch set so, it is as before.
- **LumeGX's lighting without ray tracing takes less of the graphics card for the same picture.** It is the light in rooms and shade on cards such as the RX 5000 series. Rooms, streets by day and streets by night now each run a program with only what they need; what every ray worked out for itself (a window's curtain, the sky's level, the frame of a door) is worked out once or only where it counts; and the light of ground that a moving car or person uncovers is mended only where there is such ground. How much it gains in the game is not measured yet. `LARP_LIGHT_LEAN=0` brings the old way back, to compare; it is there for one version.
- **The old ambient fill is gone.** It was only drawn with `LARP_SCREEN_PROBES=title` or `LARP_SCREEN_PROBES_TRACE=0`; with these the shade is now darker. Its switches (`LARP_AMBIENT_SKY`, `LARP_AMBIENT_AO`, `LARP_AMBIENT_FLOOR` and others) have no effect any more. Nothing changes with the default settings.

**The game's shaders are translated again once after this update**, on every card; the card's own compiler runs again only for the programs that changed.

## [1.0.13] - 2026-12-23

Fixes on top of 1.0.12, most of them for faults from players' logs: textures cut to mush on full graphics cards, closing with frame generation, loads that wait for a full memory on cards with less of it, resets that left options behind, and reading the game's data. Many of these faults do not happen on our PCs: "not seen in its own case yet" says that nobody has met the fault with the fix to confirm that it is gone. Shaders are not made again for this version.

### Stability

#### Fixed
- **LumeGX no longer cuts textures by itself: the automatic *Texture memory* limit is off.** 1.0.12 had it on for everybody. On a graphics card whose memory stayed full it cut the detail of textures to almost nothing and told the game that its memory was full, even with half of it free: textures were mush, and objects came late or were missing. Off is now the default, in the `F10` menu, in the launcher and after a reset. 1.0.12 saved *Automatic* in every launcher's settings, chosen or not, so a saved *Automatic* is turned off once (`play.log` says so); an amount in MB stays, and *Automatic* can be chosen again (`LARP_TEXTURE_LIMIT=auto`). A card that ran short of memory with it off may do so again: the streaming budget, a lower *Texture detail* or a lighter upscaler mode help there. Objects can still come late for other reasons.
- **The game no longer closes at the start or in play with frame generation on some PCs (error 0x887A002B).** Since 1.0.12 LumeGX showed the pictures of frame generation through a queue of the graphics card of their own. In players' logs the graphics card was lost with it, on some PCs at every start. Frame generation now presents through the game's own queue again, as in 1.0.11. A likely cause, not a proven one, is another program that draws into the picture, such as a mod menu or an overlay: it does so on the game's queue, which may not write the picture while another queue shows it. Those are covered by this too. The steadier pacing at 60 Hz that 1.0.12 brought is still there as an option, **Smoother frame generation**, for PCs where it ran well. Not seen in its own case yet.
- **The game no longer closes at its first pictures with OptiScaler's `dxgi.dll` in `bin` and frame generation on.** This is the same error, there at every start. With such a file beside LumeGX the pictures go through the game's own queue even with `LARP_FG_PRESENT_QUEUE=1`. Not seen in its own case yet. OptiScaler under another name (`version.dll`, `winmm.dll`, `dbghelp.dll`, `wininet.dll`, `winhttp.dll`) is now known by its files and treated the same.
- **The phone, menus and other screens no longer wait behind the world on cards with less memory.** With the memory for streamed data full, the files of a screen stood in line with houses and people: up to 15 seconds in a player's log on a 6 GB card. Only the pause menus, the shops and the map were let past. The files of every screen may now take up to 384 MB more (`LARP_STREAM_LOAN_NEEDED`). Not seen in its own case yet.
- **Clothes, models and the base of textures wait less for a full memory on cards with less memory.** In players' logs on 6 GB cards some of them waited up to 36 seconds. What has waited for more than a second may now take up to 256 MB past the budget for streamed data; the rest of the 384 MB stays for the files of screens. The game is still told that its memory is full, so that it gives back what it no longer needs. For the base of textures LumeGX now also counts the space that textures given back have left free on the card. Where more is wanted than fits even so, waits remain, and a card that is already full can get slower by what is taken (`LARP_STREAM_LOAN_NEEDED`). Not seen in its own case yet.
- **The automatic streaming budget of 6 GB cards is 2500 MB, not 2000.** At 2000 the game's loads waited for more than two seconds on five of six PCs whose logs we have. The card has to hold up to 500 MB more for it: if it stutters, a lighter upscaler mode or a lower texture detail takes load off it. A budget of 2500 MB or more that you chose stays as it is; one of 2000 or less becomes automatic (see below). Cards under 5 GB keep their 1500 (`LARP_STREAM_BUDGET`). Not seen in its own case yet.
- **A high *Texture memory* no longer keeps the game's objects waiting.** With a value set by hand over what the streaming budget has for textures, textures went on taking levels while models, clothes and maps waited for a full memory: over two minutes in a player's log. While something waits, the limit now counts as the textures' share of the budget, or less where the wait is longer than a second, and it comes back once nothing has waited for some seconds (`LARP_TEXTURE_LIMIT`). Not seen in its own case yet.

### Launcher and `F10` menu

#### Added
- **Smoother frame generation (experimental)**, off by default: the pictures of DLSS, FSR and MVFG frame generation go through a queue of their own again, as in 1.0.12, which is steadier, most of all at 60 Hz. It is in the launcher under Quality and in the `F10` menu under Performance, next to frame generation, and takes effect at the next start. What shows the pictures is now made on that queue, or made again on it once when frame generation is turned on in play, and stays there until the game ends; 1.0.12 moved it between the queues. In tests outside the game a program that draws into the picture on the queue it was made on no longer lost the graphics card, and one that keeps to the game's own queue still did. **It can crash the game at the start or in play with mods, mod menus, overlays or OptiScaler, and on some PCs without any of them**: if the game crashes, turn it off first, in the launcher when the game no longer starts. With another program's `dxgi.dll` in `bin` it has no effect, and the launcher says so. A shared settings file does not carry it.

#### Fixed
- **A reset now puts every option back.** The launcher's **Default options** left what was set only in the `F10` menu as it was (lighting, shadows, reflections), and draw distance, people and traffic. It now sets the game's `settings.ini` and `menu_style.ini` aside (they stay beside the new ones as `.oldN.ini`), and its question says what goes back and what stays: the game folder, the language, saves and keys. What it gives is what a new install starts with on that PC: 30 FPS, borderless, textures one level down, and DLSS Balanced where it runs, else FSR Balanced. (It gave 60 FPS, a window and full textures.) It asks to close a running game first, and says so when a file cannot be reset.
- **A new install on a card with less than 7 GB starts on lighter settings**, and a reset gives them too: the Optimized profile with textures two levels down, at 30 FPS and without frame generation. Until now every card started on the settings for 16 GB. Under 5 GB, which is less than the game needs, draw distance is 40 %, people and traffic are 25 % and the upscaler runs in Ultra Performance, and **Recommend for this PC** now gives the same and says why. Settings you already have are not changed. Not tested on such cards.
- **The launcher has the upscalers' Ultra Performance mode too**, for DLSS, FSR and XeSS, which only the `F10` menu had. The game is drawn at a third of each side of the picture: much less of the card's memory and work, and a visibly softer picture. Apart from cards under 5 GB nothing chooses it for you.
- **The launcher says when its folder holds files of two releases.** With a new launcher over an old `larp.exe` the game ended at once with code 2, while the launcher showed the new version. It now looks at the release named in `bin\larp.exe` before a start and says which file is of which release, and that the whole release has to be unpacked again over the folder; saves and settings stay. Where that release can be downloaded, **Repair** does it. From a player's log.
- **2500 MB is the lowest streaming budget on cards of 5 GB and more**, and where the card's memory is not known. With 2000 MB the game's loads were refused for up to 36 seconds in players' logs, and models and menus were missing. Neither the launcher nor the `F10` menu offers 2000 MB there any more. The menu now has 2500 MB, and its help says what does help when the card is full: textures a level down, a lighter upscaler mode or frame generation off. **A 2000 MB or less that you saved, in the launcher or in the `F10` menu, becomes automatic at the next start from the launcher**; `play.log` says so once. This is the only setting of yours that this version changes; 2500 MB and more stay as chosen, and so does everything on cards under 5 GB.
- **Restore built-in defaults in the `F10` menu gives the launcher's defaults** and is kept: the launcher no longer brings back its older console, streaming budget, window, button icons, input or performance panel at the next start. The menu says when a file could not be written.
- **Reset all in a tab of the `F10` menu also resets the rows taken at the next start** (mouse, controller, memory, panels), which it left out. Mouse sensitivity put back there no longer returns with the next key or profile saved, and it and the streaming budget can be changed there when the launcher starts the game.

### Performance
- **Unpacking textures no longer stands back on a fully busy processor.** In 1.0.12 the unpacking offered its processor to other threads after every 32 or 64 KB, and where every processor was busy each offer cost it their whole turns: in a test outside the game, with all of 12 processor threads busy, a burst of packed textures took 0.7 to 4.5 seconds and takes 0.2 to 0.3 without the offers. In the game, a benchmark on a PC with 12 processor threads showed no difference. It concerns textures seen for the first time, whose unpacked data is not in the cache yet. How much of the late textures and models players report this explains is not known.
- **An update no longer throws away the cache of unpacked game data** (`cache\dstorage`). LumeGX emptied it whenever a line of its unpacking code had changed, even a comment. 1.0.12 did so to everybody who updated in place: in the logs we have, 43 of the 61 players of 1.0.12 lost theirs so, half of them more than 2.7 GB. What 1.0.11 and 1.0.12 stored is now kept and used, and later versions keep it as long as the data is the same. A release unpacked into a new folder still starts without it, unless the old folder's `cache\dstorage` is copied over.
- **On processors with more than 12 threads, reading the game's data no longer waits behind everything else.** Since 1.0.11 the 12 threads for it ran below normal priority there; they run at normal again (`LARP_DSTORAGE_PRIORITY=below` puts them back). In a test outside the game with all of 16 processor threads busy, a burst of 2,000 reads took 2.4 seconds below normal and 0.02 at normal; with free processors there was no difference. The larp project had taken the same setting out, as scripted lines and messages came too late with it.
- **The fixed order of the game's threads is now the default only with 12 processor threads or fewer**, which is where we measured it (33.2 to 29.2 ms a frame). On more, the threads have the priorities of 1.0.11 again: the order holds the game's job threads back, and another project lost some 10 frames a second to that on a processor with 16 threads. `LARP_FRAME_THREADS=ranked` turns it on anywhere. Not measured by us on such a processor.
- **LumeGX itself takes less memory on small cards.** Streamed models get the card's memory in smaller parts on cards under 10 GB, so that less is held for nothing (`LARP_GEOMETRY_CHUNK_MB`); under 7 GB fewer of the shaders drawn in earlier sessions are kept ready from the start, and the others come from the disk when they are first drawn (`LARP_DRAWN_CAP`); and RX 5000 cards under 5 GB have a buffer of 128 MB instead of 256 for the game's mesh shaders (`LARP_MESH_RECORDS_MB`). Not tested on such cards.
- **The log says once a minute how long the game's reads waited and ran** (`dstorage: ... reads`): for a worker thread, on a processor and for the drive, and how many textures were unpacked anew. Players' logs can then show whether late models and textures come from there.

### Graphics

#### Fixed
- **Blotches of light in shade no longer flicker with *Global illumination quality* at low** on cards without ray tracing. Low gave the light two sample points in each 32 x 32 pixels where medium and high have four, so surfaces beside one another took turns being without one. It now has the medium's; its other savings stay (`LARP_GI_LOW_TITLE=1`: as before). Seen in play on an RX 5700 XT: the flicker is gone at low.

### Game

#### Fixed
- **Objects no longer stay missing in crowded scenes on cards without mesh shaders** (RX 5000 and older). What the game's mesh programs write goes into a buffer in batches, and the batches got smaller as the buffer filled, but never fewer than 8 objects. In four players' logs (RX 5700 XT) eight large ones asked for up to 187 MB of the 128 there are, and what did not fit was not drawn, for as long as the view stayed. The batches now get as small as it takes, and only where they would not fit. Not seen in its own case yet.
- **Nor for the first frames of a sudden jump in detail**, before the batches have got smaller, in three ways. Batches share the buffer in pairs, so one can take up to all of it where the other leaves it, at no cost. They get smaller from three eighths of their half, not five. And while they ask for much, what still finds no room is drawn right after its batch, one object at a time, in the same frame (`LARP_MESH_RECORDS_AGAIN`); that costs an RX 5700 XT about 1.15 us an object in those frames, and nothing in others. A see-through surface drawn so can come out over others of its batch. A jump past the whole buffer (256 MB for two batches) with nothing before it can still leave objects out for a few frames. Tested on an RX 5700 XT with batches of up to 500 MB made for it, not in the game yet.

## [1.0.12] - 2026-12-23

Played on an RX 5700 XT with a Core i5-10600K and run on a Radeon AI PRO R9700. Many of the fixes below are for faults from players' logs that do not happen on our PCs, or for cards we do not have: "not seen in its own case yet" says that the version runs with the fix, and that nobody has met the fault with it to confirm that it is gone.

### Performance

#### Changed
- **Most of the reverb of speakers, TVs and phone calls is computed ahead on the sound threads** instead of on the game's own sound thread, with no delay added (`LARP_ECHO_THREADS=0`: as before). Against sound that breaks up on slower processors.
- **The game's voice and music streams are spread evenly over the sound threads.** Some could all land on one thread while the other had nothing to do. (By Ticklect.)
- **The list of shaders to prepare at the next start is no longer lost to a passing read error.** When Windows could not hand the file over once (a virus scanner has it open, say), LumeGX took it for empty and wrote over it, and the next start prepared less, with the waits in play that this brings. It now leaves the file and tries again. (By Ticklect.)
- **The processor keeps its speed between frames.** Where the graphics card is the limit, the processor was idle often enough to lower its clock, and single frames then took up to twice as long, several times a second. One thread at the lowest priority now keeps it awake while you play, not on PCs with a battery or with fewer than 8 processor threads (`LARP_KEEP_AWAKE`).
- **The first start on a PC, after an update or with a new graphics driver, prepares many more shaders before you play.** Beside those our own games drew it now makes the ones players' logs show the game stopping for (some 2,800 more), and those of fading objects, before the world or the first scene starts. So are all pipelines of menus, title cards, videos, picture effects, people and shadows, and every shader that takes the graphics driver half a second or more. In a check against logs not used for the choice, such a set covers about 98 % of the time players waited in their first sessions and 87 % in later ones. The start takes longer for it, by our estimate about 8 to 10 minutes in all on processors with six cores, up to 14 with four, 6 to 7 with eight and 4 to 5 with twelve; the starts after it are as short as before. After an update only what is missing is made. Not seen in its own case yet.
- **Tinted glass and see-through hair no longer stop the picture the first time they are drawn.** The game creates the pipelines for them only at that moment, so nothing could prepare them, and the graphics driver took up to 3.7 seconds for one. In players' logs about a quarter of all the time spent waiting for shaders is on the 19 shaders concerned. LumeGX now makes them itself with the others, and so for all others the game creates that late from shaders it had before (some 300). Not seen in its own case yet.
- **All processors work while the game waits for shaders**, also on PCs with 16 GB, where only four threads did: more join in while memory is free. They go on at full width in the menus, on the map and in loads, and only a few beside play (`LARP_PRELOAD_THREADS`, `LARP_PIPELINE_BACKGROUND_THREADS`). Shaders nothing has compiled yet go before further uses of ones that are.
- **A small notice in play says when shaders are being compiled**, at the right edge of the picture: how many the scene waits for, and that objects may be missing until then where they are left out. Until now fewer than ten were never shown, which left freezes and missing objects unexplained. Under *Shader notice* in the `F10` menu and in the launcher it can be off, on when needed (the default), or on also while shaders are compiled in the background (`LARP_SHADER_NOTICE`). A freeze of the whole game shows no new picture, so there it comes right after. The small meter (`F9`) counts the shaders being compiled in a row at its foot, and the large panel at the top is for the waits before play only. Not seen in its own case yet.
- **The shader panel shows about how many minutes are left**, its bar goes by the work and not by the number, and it says that this happens once after an install or update.
- **With frame generation, the game's work no longer stands in line with the pictures shown.** Each picture was put on the screen from the same queue of the graphics card as the game's own work, so either could wait behind the other. In a player's log the frame time went in steps of the screen's refresh with frame generation (33, 50, 67 ms) and not without it; we take this queue for the reason. The pictures now have a queue of their own (`LARP_FG_PRESENT_QUEUE`), as in AMD's own frame generation; the way frames without generated ones go through it is from the larp-more-better project. Tested on a card without the game; not tried in the game yet.
- **Frame generation shows its pictures at even steps also when the graphics card is the limit** (DLSS, FSR and MVFG; `LARP_FG_PACE_MADE=0` times them from the game's frames as they come). With the card a frame behind the processor, the generated picture and the game's own came right after one another, so there were twice the pictures but no smoother motion. Each now waits for its time by the card's own pace; the way frames wait in line is from the larp-more-better project. Tested without the game; not tried in the game yet.
- **Frame generation shows fewer pictures almost together while you drive** (DLSS, FSR and MVFG). In a session through the city up to 11 % of the steps between pictures were next to nothing. The thread that shows them now goes before the game's job threads, and a generated picture keeps its distance from the one before it; for that a few come some milliseconds later. (Both are known from other projects: larp-more-better and AURIX.)
- **An open `F10` menu costs almost nothing on the graphics card.** Its picture lay in the PC's memory and was fetched again for every picture shown, twice as often with frame generation: with a 4K picture 6 to 14 ms each time on our test card, now about 0.1. The full performance panel (`F9`) gains the same way.
- **The small meter (`F9`) shows the frame rate with frame generation too**, in green under the game's own rate, while frame generation runs. Before, only the full panel did.
- **The game's threads run in a fixed order when processors are short**: sound first, then the threads that hand frames to the card and build them, then sound decoding, then the game's job threads, which ask Windows for a high priority and spin while they wait for work. Aimed at processors with four to eight cores (`LARP_FRAME_THREADS`, `record` for as before). The idea of holding the job threads back is from the Darner project, which measured 3 % more frames on an eight-core PC. Not seen in its own case yet.
- **Objects that fade in or out no longer stop the picture while their shader is compiled** (`LARP_QUAD_WAIT=1` waits as before). In players' logs this is a large part of the freezes of 0.3 to 2 seconds, most of all in the first hours on a PC. The object shows without its fade until the shader is ready.
- **The shaders players' logs show the game waiting for are ready sooner on a new PC**: those most often waited for are compiled before the menu lets you go on, which makes the first start somewhat longer, and those a few players waited for, and those of fading objects, are compiled ahead of the rest in the background.
- **The log of a lost graphics card names LumeGX's own passes** and the present, not only the game's programs, so that a report tells which work the card stood in.
- **The log tells more about freezes**: each wait for a shader is written with what it was and how long the graphics driver took, on time, and such freezes no longer use up the five full reports a session has for the unexplained ones.
- **About 150 MB of graphics memory less for LumeGX's own bookkeeping.** Each of the hundreds of command lists had two small buffers of its own that the driver rounded up to 256 KB, and the table lists had 64 MB for the 10 they used at most.
- **Less processor work for each draw in busy scenes**: most of the textures a draw reads need no preparation in its command list, and that is no longer looked up again at every draw (`LARP_TABLE_SETTLED`). Aimed at processors with six cores or fewer; the gain in the game is not measured yet.
- **Threads no longer wait for one another's copies when the game updates its buffers**: each copies its own bytes to the card's side at the same time as the others, and a submission waits for the copies it takes alone. The gain in the game is not measured yet.
- **A full pool of streamed data holds up the other threads less.** The game asks again and again for what does not fit, up to 36 million times a minute in our tests; those retries no longer take the lock that giving memory back needs too. The gain in the game is not measured yet.
- **A full graphics card gets back memory that lay unused between textures** (`LARP_TEXHEAP_COMPACT`, `0` turns it off). On cards with less than 10 GB, LumeGX takes memory for the game's textures in blocks of 32 MB, and a block with one small texture left in it could not be given back: some 450 MB on a full 8 GB card. Now the textures left behind are moved together, a few each frame, and the empty blocks go back. A full card means stutter and blurry textures. Tested on the card without the game; the gain in play is not measured yet. (The approach is from larp's MrHumanRebel branch and from vodka.)
- **Videos play with less strain on processors whose cores are all alike**, such as a six-core i5-10600K: the video player's threads all ran on one processor thread there, as the game asks it of the console. They now share the processor. (By Ticklect.)
- **Less memory and less waiting while textures are read from the drive**: a packed texture is unpacked a piece at a time, where each worker took up to 32 MB for a large one, and a read wakes one worker, not all of them. (By Ticklect.) The gain in the game is not measured yet.
- **LumeGX's lighting without ray tracing reads less for the same picture**: its light for rooms, its sky and its short histories skip what would change nothing. (By Ticklect.) The gain in the game is not measured yet.
- **On a full graphics card, memory for uploads is no longer given up and taken again with every burst.** (By Ticklect.)
- On cards without mesh shaders (RX 5000 and older), the records that stand in for them hold only what the game's programs declare: about a tenth less memory written and read per mesh, with the same picture. (By Ticklect.)
- **LumeGX takes some 400 to 470 MB less memory from Windows**: its own allocator claims memory as it is used and no longer whole pages ahead (in the city on an RX 5700 XT the process went from 14,872 to 14,472 MB, at the same frame time). This helps PCs with 16 GB of RAM. The setting is that of larp, vodka and Larp-Navi; `MIMALLOC_PAGE_COMMIT_ON_DEMAND=0` takes it back.
- **After a change of the settings that rebuilds the picture, and when Windows runs short of memory, LumeGX hands its own unused memory back at once** (`LARP_HEAP_GIVE_BACK`), on a thread of its own and not on one of the game's. The log now says how much LumeGX's own allocator holds and how much of that is in use. The gain in the game is not measured yet.

### Game

#### Added
- **The lighting can be changed in the `F10` menu, while you play**: *Lighting*, normal or simple, on cards without ray tracing (elsewhere the row says it has no effect). It is the launcher's **Simple lighting** switch; a choice in either counts for both, and the launcher no longer sets `LARP_SCREEN_PROBES_LIGHT`, which would fix the row.

#### Fixed
- **The message for a graphics card LumeGX cannot use tells the two cases apart**: a card that can run it but has too old a driver, and one that is too old itself. (By Ticklect.)
- **LumeGX no longer waits for ever for a graphics card that is gone.** With some drivers a lost card never answers; three of the waits had no end then, and the game stood still with nothing in the log. They now look for the loss every second and end with the crash record. What a lost card did not copy is no longer put into the game's memory either. (After an idea of Ticklect's.)
- **A texture whose memory a shader has just written is no longer read half written.** LumeGX told the texture of the new bytes before they were all in place, so it could keep a mix of old and new. (By Ticklect.)
- **An object can no longer be drawn with the values of the one before it.** Where LumeGX had no bytes for a block of a shader's values (the game had set none, or memory for them ran out), the block of the object drawn before stayed in place: a wrong place, colour or material for a frame. It now reads zeros. How often it happened is not known; the log counts it from now on. (By Ticklect.)
- **Depth, masks and small textures are read as sharply as on the console.** Where the game asks for one texel, LumeGX had the card blend it with its neighbours, and with the next smaller version of the texture. That can show as soft or light outlines where near and far meet, and as smeared masks. (`LARP_POINT_SAMPLERS=0`: as before. Found by the Ravana project.)
- **One way to lose the graphics card is closed**: a slot for textures that still held an old entry of another kind made LumeGX give the driver something Direct3D 12 does not allow there. The Ravana project saw AMD's driver fail later from it; whether it was behind any of the losses players reported is not known. The log says when it happens.
- **Three small faults in the order and size of the card's work** are fixed: with ray tracing, LumeGX's reading of a model's packed triangles can no longer run past their end (from a report by the vodka project); values copied on the card wait for the shader that writes them in the form Direct3D 12 asks for (vodka); and the sizes of several resources asked for at once are all right, not only the first (larp).
- **What is hidden is counted right on RX 5000 and other cards without mesh shaders**: models LumeGX had gathered could be drawn after the game's test of what is visible instead of within it. No visible fault is known from it. (Found while reading the Larp-Navi project.)
- **NVIDIA cards: things no longer drawn black, grey or flashing where the driver hands a shader an earlier object's values.** In pipelines with mesh shaders the driver takes some of a pixel shader's constants from an earlier draw where the shader names their place outright. The shaders of the picture now work that place out while they run, which the driver gets right. The game's shaders are translated once more on these cards. (Found by the Larp and Ravana projects; not tried on an NVIDIA card here.)
- **NVIDIA cards: blocky shadows and dark skin from the second start on.** A pipeline kept on disk names its texture samplers by numbers the driver gives out in the order they are first made, and that order was another one at every start, so a kept pipeline could read through the wrong samplers. The game's samplers are now made first and always in one order. Kept pipelines that use them are made once more on these cards. (Found by the Larp project; not tried on an NVIDIA card here.)
- **Smoke and other particles no longer swap places from frame to frame on cards that run 32 lanes at a time (NVIDIA)**: in eleven of the game's shaders for particles and decal trails the two halves of a block took their places in several lists in no fixed order, so one could end up with another's place, texture or position. They now take turns, as on the console. (Found by the Ravana project.)
- **NVIDIA cards: reflections in squares of 4 x 4 pixels at some widths, such as 1968.** The card's division gives some values one step too high, and rounded up that became a whole step. Where the game rounds such a value it is now exact. (Found by the Larp project; not tried on an NVIDIA card here.)
- **Six more of the game's shaders on cards that run 32 lanes at a time (NVIDIA)**, mostly for the sun's shadows and for shallow water. Parts of a block of pixels waited for each other where not all of them come, which has no defined result: missing or wrong squares of shadow, or water that drops out, could follow. They now run as on the console. Found by reading the code; not yet seen in the game on such a card.
- Shadows on cards whose shaders run 32 lanes at a time (NVIDIA): six of the game's shaders for the sun's shadow and two for the lamps' shadow masks judge a block of pixels as a whole, and here each half judged for itself, or the halves waited for each other where not all of them come. They now run as on the console, as their sister shaders already did. Found by reading the code; not yet seen in the game on such a card. Five more of the sun's shaders now run that way as well: one of the same build had shown square blocks in the shadows on an RTX 5070 Ti.
- **Rooms by day are no longer black in some views, and the shade in streets by night is lighter** (without ray tracing; `LARP_PROBE_KEPT_LIGHT=0`: as in earlier versions). Most of the light in a room comes from what is behind the camera, and LumeGX's lighting did not know how bright that was when it was lit by the sun through a curtain or by a patch of sun: a person with a sunlit window behind them was nearly black, the picture was brightened for the dark room and the window flared. It now remembers how bright each surface was, by its place, as Simple lighting does, and uses that for all that is off screen, in the light's own colour and direction. In streets by night the shade gets the light that lit pavement and fronts throw at it, in the lamps' colour, whether they are on screen or not (`LARP_PROBE_STREET_LIGHT=0`: only from up to 16 metres). Lit spots under lamps, and streets by day, stay as they were. Not seen in its own case yet.
- **Fewer single frames without light from the probes** (cards without ray tracing). In up to 1 frame in 25, more often around 1 in 160, the traced light was left at zero: the pass took the picture's depth, the camera and the probes' places from an earlier program's dispatch, but the game records the two in different command lists, on different threads, and either can come first. It now reads them all from the program it stands in for. The log says why, should a frame still have none. Not yet looked at in the game.
- **The game's lamps light rooms and streets at every resolution**: without ray tracing, LumeGX's own lighting only took the game's list of lamps and their shadows when the game rendered at 1920 x 1088 or more. With an upscaler, a lower render scale or a plain 1080p screen it left the lamps' share of the indirect light out. Their shadows are now also found when the game makes them with another of its programs, as it does with its ray-traced lamp shadows set on. Rooms and streets at night can be brighter than before at those settings. Not seen in its own case yet.
- **More of the screen lit and shadowed at high resolutions with changed settings**: Windows runs at most 65,535 groups of a shader in one go, and LumeGX splits what is larger. It only knew the shaders the game uses at its default settings. The ones it uses with ray-traced lamp shadows set on, and some of the reflections' and indirect light's, were cut off instead, which could leave shadows and reflections at the bottom of a large picture unfinished. Not seen in its own case yet.
- **The log names the light settings in force** (quality levels of light, shadows, reflections and fog, gamma, upscaler) in one line, again whenever one changes.
- **Cars darken the road under and beside them in the shade of buildings**, without ray tracing (`LARP_PROBE_CAR_SHADE=1`, off until it has been looked at in the game). The sky's light went on through a car to the road below, and where the car moved the road took the light of the open road beside it, so cars looked pasted on. The shade now belongs to the car and moves with it. With Simple lighting too.
- **With the upscaler off, LumeGX's lighting takes its light from the picture again**: it kept last frame's picture only where DLSS, FSR or XeSS ran, so with the game's own upscaler the bounce light was missing, and with Simple lighting rooms got next to none. Not seen in its own case yet.
- **Global illumination quality works at every resolution and level**: at low with some render sizes (736 x 416, 848 x 480) LumeGX's lighting refused to run and the indirect light went dark; at ultra on a 4K screen it lit only part of the picture (with Simple lighting too), and from about 2224 x 1248 its light was not smoothed. Not seen in its own case yet.
- **The graphics card no longer hangs in the full lighting's room pass**, which ended the game after some seconds without a picture ("the GPU will not respond to more commands"). Where the game's camera held no valid direction for one frame, a loop of LumeGX's own on the card never ended, and the broken place was kept for later frames. In players' logs this fits most of the hangs on processors with eight cores. Shown on a software device; not tried in the game yet.
- **A barrier of the game's that Direct3D 12 refuses no longer ends the game**: one for shader writes on a resource made without them now counts for all resources. Not seen in players' logs. (Found by the Larp-Navi project.)
- **NVIDIA cards: sunlight and its shadows, and the shadows on hair, are drawn again.** Four of the game's compute programs asked for waves of 64 lanes, which NVIDIA has not; the driver refused them and their work was left out (`host pipeline: refused ... 0x80070057`).
- A crash inside a mod's or an overlay's file is said as such: the record names the file, and the launcher tells you after the crash. Crash records also show what the registers point to.
- An upscaler library that fails inside for want of memory (HelixSR in NVIDIA's place, or behind OptiScaler) no longer closes the game with `0x20474343`: that frame is not upscaled, and the next one asks again.
- The game starts with OptiScaler and others whose `dxgi.dll` in `bin` makes a device as it loads: the addresses the game needs below 4 GB are kept before any such file is loaded. The driver took them, and the game ended at once (`+0x19f4f58`).
- After a crash because `appdata0.rpf` is missing or the game's vehicle list cannot be loaded, the launcher says that the game's files are the cause.
- When a script of the game reads from an object that is already gone (a mission's end, most often), or a scene ends while a character still follows it, the game goes on; it closed there with an error in the script interpreter. A call of a missing object's function still closes the game: going on could leave a mission that never moves again in your save. `LARP_TITLE_NULLS=0` turns it off.
- FSR upscaling and frame generation: when AMD's library cannot get memory, that call is refused and the game goes on. It closed the game.
- **The launcher says before the start which files of the game are missing or cut short**, by the sizes of all its archives, once for each finding; and after a crash that comes from a damaged file it names the file to copy again.
- **A damaged game file is named.** `+0x4da6315`, `+0x108557` and `+0x4f28e0f` often come from a damaged `levels.rpf` or `anim.rpf`. LumeGX reads the piece again from the drive itself, in case only the PC's memory had it wrong, and the entry in `crashes.log` names the file to copy again.
- **A file read that Windows refuses for want of memory is tried for up to 20 seconds, not half a second** (`+0x4da6315` minutes into the game). A failed read ends the game; a late one is a texture that comes late.
- **A new folder without Microsoft's Direct3D files no longer starts a game that can only crash** (C++ exception `0x887E0003` within seconds). PLAY offers to download them, also where the `D3D12Core.dll` in `bin\D3D12` is another version, and a game started without them says so.
- **A material's textures and constants stay as they were until the card has finished the frames that use them.** Each time a texture arrives, the game writes a new record for its material and soon gives the old one's place to another. Frames still on their way could then draw a surface with another material's textures. The place now waits for them (`LARP_RECORD_HOLD=0` turns this off), and the log counts how often it would not have been enough. Whether this is behind vehicles that flash is not known.
- **A buffer the game describes again while it is in use no longer reads as empty until the next frame**: it keeps showing what it showed until the new description is looked at.
- **Models no longer lose their data for a moment when the game gives them up while the card still draws them.** Frames already on their way read zeros in its place, which can show as a part that is missing or black for a few frames. Textures were protected from this already; the buffers models are read from are now too. Whether it is behind the vehicles that flash is not known. (Found by larp.)
- **Two cases of texture barriers that Direct3D 12 does not allow are gone**: a texture used again by a later command list of the same submission after an earlier one ended its use (`LARP_BARRIER_SCOPES`), and a depth texture whose next barrier named another read layout than the one it was in, which our captures show once a frame in the city (`LARP_DEPTH_READ_LAYOUT`). What a graphics driver makes of them is its own affair, from nothing to a wrong picture; whether they caused anything players saw is not known. `0` turns either off. Not seen in its own case yet. (From the larp project.)
- **Squares of old fog and cloud in the sky while the camera turns**: a list the fog's passes keep of the screen is one row short, and LumeGX dropped what went past its end, which the console does not. (Found by larp; not yet seen or checked in play here.)
- **Three rare cases of old or invalid data are closed**: a buffer first used while a frame was being sent could show its old contents once, a texture read in two formats could show what was there before the last write, and buffers of vertices could reach past the end of their copy. (From larp.)
- **Several rare ways for the game to wait for something that never comes, or to use memory already given back, are closed.** They were found by reading the code: whether they caused any of the freezes players reported is not known. The end of a background call (saves, the on-screen keyboard, online services) no longer reads the game's memory after the game was told it is over, and a call that was canceled no longer ends the next one. A file with reads still waiting stays open until they are done. The graphics queues keep the fences they wait for, and notice a value a fence had only for a moment. Data the game is still writing is not taken as finished when it is read at the same time. From the larp project.
- **Missing or torn models after a moment without memory are repaired**: geometry for which Windows refused the memory to send it to the card was never sent again. It goes with a later frame now. And what the layer is refused is asked for again after 0.1 to 2 seconds, or as soon as there is room, not up to a thousand times in a row. Not seen in its own case yet.
- **Objects drawn just before the game hands work to another queue stay in their place** (RX 5000 and other cards without mesh shaders). LumeGX gathers such draws, and at that one point it left them for the next part of the work, behind the signal and without keeping what they use alive. A lost card or an object flickering could come of it; no player's report has been traced to it. Found by the Larp-Navi project.
- **Five kinds of waits after depth writes that Windows refuses are asked for in a form it takes.** One of them would end the game with "a host command list did not close". Found by the ravana project.
- **The game no longer ends with "a host command list did not close (Not enough memory resources ...)".** On PCs whose memory and page file were nearly full, mostly right after a graphics change, LumeGX's many small requests used the last of it, and the graphics driver had none left to record a frame. LumeGX now leaves the driver 256 MB, has Windows grow the page file before it is needed, and asks again for up to 8 seconds for what a frame cannot do without. If the driver still runs out, the rest of that one frame is left out and the game goes on; the log says so. The same holds for the other places that ended the game when memory ran out for a moment ("memory allocation of ... bytes failed", "the sends ahead of a submission could not be sent").
- **Less memory taken on PCs with 16 GB, and with 32 GB and a small page file**: render targets and buffers that only the graphics card uses no longer take the same amount again in the PC's memory (`LARP_WC_FIRST_TOUCH`), and LumeGX's own blocks there are smaller. How much it saves in the game is not measured yet.
- **A texture refused for want of memory is asked for again a second later** and no longer stays black.
- **When a graphics card with less than 10 GB is full, Windows moves textures that are only read out of it first**, not the render targets, which made frames many times longer. Not measured yet in the game.
- **When the PC is almost out of memory, a graphics change no longer asks for three times as much.** The game's render targets share one block of memory (some 860 MB); if Windows refused it, every target asked for its own, 2.5 GB in all, and some sessions ended there. Now LumeGX first gives back what it keeps only for speed, takes the block of an earlier change if one is large enough, and asks again for about a second. Not seen in its own case yet.
- **FSR frame generation no longer shows a second, fainter shadow behind your car, or smears the road round it** (`LARP_FG_CAR_FIX`, `0` turns it off). In the generated frames AMD's FSR 3.1 moved the car's shadow along with the road under it. The band that smeared along the edges of the screen while the camera moves is gone as well (`LARP_FG_EDGE_FIX`). For FSR frame generation 3.1.6, which most cards run; FSR 4's (RX 9000) is unchanged. From the larp project (c0ldpiston).
- **A shade's edge, or spots of sun under a tree, no longer show twice next to your car** with FSR 3.1 frame generation. The fix for the car's shadow took everything beside the car that changed between two frames for that shadow, and mixed both frames in place, so that the shade of a house or tree, which moves with the road, left a faint copy of itself. It now does so only where the place is about as bright in both frames, the rule our own generator (MVFG) already had. Tested on a made-up scene on a card; not looked at in the game yet.
- **Frame generation holds the game up less** (DLSS, FSR and MVFG): with only two buffers to show pictures from, the game waited for the screen's refresh behind the generated ones. There is a buffer more for each now (`LARP_SWAP_BUFFERS`). On an RX 5700 XT with FSR and a 60 Hz screen the game's own frames went from 40 to 34.5 ms, with about a fifth of the late ones.
- **A freeze for good when an object's colour is asked for just after the object is gone is fixed** (known from the end of the house repairs task). The game searched its table of colours for it without an end, no frame began again, and its watchdog closed it half a minute later. (Found by dot-mike in larp.)
- **A file read that Windows refuses no longer stops the game for good.** The game tries some of its reads again without an end, holding the lock of all its packed files. A large read on a PC short of memory, or one into memory that LumeGX watches for changes, could be refused every time. Such a read is now done in small pieces another way, and one that fails for good (a failing drive) is written in the log. A slow drive also no longer holds up every thread that maps memory while a read runs.
- **The game no longer stands still while a save is written.** It writes its saves in the background on the console; LumeGX wrote them inside the game's call, with a lock held that the game's main thread needs in every frame. On a busy hard disk, or while a virus scanner looks at the new files, that is a freeze of seconds, and past 30 seconds the game's own watchdog closed it. Saves are written and read on a thread of their own now, in the order the game asks, and leaving the game waits for them. A save that takes longer than a second is written in the log. Not seen in its own case yet.
- **Searches without an end elsewhere in the game no longer end it.** The game has some 170 more searches like the one for colours that never stop when what they look for is gone. When no frame begins for three seconds, LumeGX now looks for a thread caught in one, proves that it has no end, and lets it out with another entry of the same table, where the game would have been closed (`LARP_PROBE_FREE=0` turns it off). The log names the place. If the game's job threads sleep while work is ready for them, they are woken too (`LARP_JOB_WAKE=0`), and a freeze's report says what they were doing.
- **Picking XeSS for the first time no longer freezes the game, or ends it.** The graphics driver compiles XeSS's shaders the first time it is used, 8 to 38 seconds on an RX 5700 in players' logs, and the game stood still for that; past 30 seconds its own watchdog closed it. They are compiled in the background now: the upscaler you had stays until they are ready, and the settings say so. Not seen in its own case yet.
- **A slow change of graphics settings is no longer taken for a hang.** On a PC or card short of memory the game can take more than 30 seconds to make its render targets again, and its watchdog closed it while it was still working. The watchdog is told to wait as long as the work goes on, 3 minutes at most (`LARP_SLOW_FRAME_FEED=0` leaves it as before); a game that is really stuck is still closed. Not seen in its own case yet.
- **Shorter freezes as the world appears after a load, and some seconds later:** LumeGX looked through some 76,000 of the game's references to buffers on one thread while the first frame waited, 0.4 seconds on a Core i5-10600K, and through some 30,000 at once twice more. The first look is now made in small parts during the loading screen (`LARP_HEAP_PASS_AHEAD`), and large ones are shared among threads.
- **A possible cause of freezes of up to a second removed:** when the game changed more than some 4,000 pieces of graphics memory between two frames, every one of the 83,000 places that may name them was looked at again while the frame waited. The list of changes is now sixteen times longer (from larp). Whether this was behind the short freezes players see is not yet known; the log now says when such a long look happens.
- **A frame-rate cap of 40 is a cap of 40.** The game only counts whole refreshes of the 60 Hz screen it is told of, and ran at up to 60 with it, while its own clock went on in steps of at least 1/40 second. New settings and the Balanced profile start at 60 now; a 40 you have saved stays, and holds. Not seen in its own case yet.
- **A slow disk or virus scanner no longer holds up a frame through the log**: a thread of its own writes the log's lines (`LARP_LOG_DIRECT=1` writes them as before). In players' logs some freezes fell between two lines of one report. Errors and crash reports are still written at once.
- **Short freezes name their cause in the log:** a single frame of 0.3 seconds or more in steady play is written down with what every thread was waiting for (`LARP_STALL_SHORT_MS`).
- **Frame generation shows its pictures at a more even pace** (DLSS, FSR and MVFG). The later pictures of a frame are timed from when the card has finished the first (`LARP_FG_PACE_MADE`, `0` turns it off), one long frame no longer upsets the pace of those after it, and generated pictures whose time has passed are dropped instead of being shown in a burst.
- **Frame generation no longer flashes a wrong picture after a cut, a pause or a loading screen**: where the generator starts over, the game's own picture is shown.
- **Turning frame generation off or changing the window's size while the card is behind no longer frees memory the card still uses**, which could lose the card. And when the card was lost already, FSR frame generation is not called any more, so the crash report no longer blames AMD's DLL for it.
- **A change of a graphics setting in the F10 menu no longer crashes the game now and then** (`+0x5387667`, within about 2 s of the change). If the change arrived between the game's two looks for one at a frame's end, the game remade its targets while the next frame was being built from them. A change now waits for the start of the next frame, where the game always sees it in time.
- **Several graphics changes one after the other no longer fill the card's memory.** Each change could leave the memory of its old render targets behind, some 860 MB at 1080p, because only the last change's was used again: 9.5 GB after 150 changes in our test, with the PC nearly out of memory. Now that of any earlier change is used again where it fits.
- **Stepping through a setting's choices in the F10 menu is one graphics change, not one a step**: it is made 0.7 s after the last step.
- **Changing a graphics setting while the game still starts no longer crashes it** (`+0x577d579`, `+0x577d480`). The change is made once the game has built its effects.
- **Closing the window lets the game suspend first, as on the console.** It never finished before: it waited for a notification LumeGX did not send, and was ended after a second each time. It gets up to 5 seconds now, and a save being written is finished before the game ends.
- **The launcher says before the start when `ttdb_graphics.ttpf` is missing or cut short**, the file without which the game stops after its title screen (`+0x3e42541`).
- **After a session that filled the card's memory, the launcher offers the upscaler's next lighter mode**, once for each choice. A full card means stutter and blurry textures.
- **A graphics change no longer waits without a limit for a picture of frame generation being shown.** After half a second it goes on, and frame generation turns off at the next picture.
- **A freeze now says in the log what every thread waited for** before the game's own watchdog ends it (after 25 s without a frame, before after 60 s, which it never reached), and which of the game's threads stood still.
- **Simple lighting no longer washes out the street when the camera faces the sun.** Outside by day the light in the shade came from the sky and the surfaces on screen, so it rose toward the sun and lit every shadow alike. It now comes from the game's own sky where the way to it is open, and from the ground where it is not, whatever the camera looks at.
- **Simple lighting in rooms, and in the street by night, no longer gets brighter or darker as the camera turns.** It took its light from what was on screen, so a room changed as you turned away from its window or lamp. It now remembers how bright each surface was, by its place, and uses that while the surface is out of view, and a room whose window you have not looked at yet has its light too; walls keep it apart, so a dark room stays dark beside a bright street, and a lamp switched off fades in about a second. Rooms can look somewhat dimmer than before. Costs some 14 MB of the card's memory and, on older cards, about 0.1 ms more a frame. The first form left dark square patches on walls behind furniture; this one has none in our tests, and is not yet tried in the game.
- **Dark patches on walls indoors, behind a fan or a board or under a beam (cards without ray tracing)**: there the wall took no light from the windows, because LumeGX looked for them from inside the thing in front of it. It looks from the air before it now (`LARP_PROBE_OCC_START=0` for as before), and an open wall of studs no longer counts as a closed one (`LARP_PROBE_OCC_THIN=0`).
- **Closing the picture's window always ends the game.** Where the picture was shown in a window of LumeGX's own (the game's window was hidden at the start), closing it left the game running unseen.
- **The game's heap of constants for materials can overflow safely** (`LARP_CONSTANT_HEAP_OVERFLOW`, `0` turns it off). When full, the game wrote outside it: freezes of seconds or a lost device, with a far camera and a narrow view (found by ravana). The log now says when it is three quarters full.
- **Room for twice as many of the game's texture records** (`LARP_RECORD_POOL`), which busy scenes could use up. A likely cause of surfaces, vehicles most of all, flashing black, with noise or see-through for a while; not yet confirmed.
- **RX 5000 series: parts of the picture no longer drop out when a scene draws many meshes at once.** Where a batch of meshes outgrew its place in the records buffer, meshes that would still have fitted were left out too, and not the same ones from one frame to the next. Now only what does not fit is left out, and batches get smaller before that happens. A second possible cause of the flashing vehicles on those cards; not yet confirmed.
- **A graphics change needs less memory at its peak**: the old set of render targets leaves the card before the new one is made, and its memory is used again where it fits (`LARP_POOL_LET_GO_STALE`).
- **A graphics change no longer makes the game crawl on a card whose memory is nearly full** (`LARP_POOL_SEAT`, `LARP_POOL_LET_GO_STALE`). The new render targets could end up in the PC's memory, with the card still counting them as its own: on an 8 GB card at 4K 3 to 4 frames per second, for 14 seconds or until the game was closed. The old targets' memory now goes first, room is made for the new ones, and LumeGX checks where they lie, on a card with free memory too, and makes them again if needed. On such a card the change is now one pause of about two seconds.
- **With a small streaming budget, houses, people and objects come first and texture detail gives way.** With `--stream-budget` below the game's own (2000 or 2500 MB, say, or the automatic one) the memory for streamed data can stay full. The game then asks for a model or a character's animations again and again without getting them: houses come late, people stand still in a scene, items are missing. Such loads may now go past the lowered budget by just what they need, as far as the graphics card has room, and by a little where it has none; textures get none of it. What the game's scripts and cutscenes ask for may always go up to the game's own budget. The game's loading thread also no longer spins while everything it holds waits for memory (`LARP_STREAM_LOAN_NEEDED`, `scripts` or `0` for less). Not seen in its own case yet. (The vodka project saw too that a lowered budget can leave loads waiting for ever; that a lowered budget should grow while the card has room is from clancy-larp, ceb155c and 84d6553.)
- **A limit for the memory of textures alone** (*Texture memory* in the `F10` menu and the launcher, `LARP_TEXTURE_LIMIT`): automatic, the default, which acts only when the graphics card runs short of memory, or a number of MB. Until now the one streaming budget held textures, models and all else, so a graphics card short of memory could only be helped at the cost of missing objects. With this limit streamed textures are thinned to it, the farthest first, and the rest keeps the streaming budget. On an RX 5700 XT (8 GB) at 4K the automatic one brought the card from 7,108 MB, over what Windows gives it, to 6,575 MB, at the same frame time. Distant textures may look softer then; *off* is as before.
- **The map and the pause menu no longer get stuck on cards with less memory**: the map could stay on an empty dark screen, and the blurred picture could stay after the menu was closed. Where the game's memory for streamed data is lowered to fit the card, its small shares for the map and the menus were lowered too, and a full pool refused what an open menu was waiting for. Those shares now stay whole, and an open menu or map may take up to 384 MB more until it is closed (`LARP_STREAM_LOAN`).
- **The game no longer stops itself while a save loads on a 6 GB card** (exit `-2147483645`, `+0x2279daa`). Where the pool for streamed data was already full as the loading pause began, the game took it for deadlocked in its first frame, before LumeGX had lent it any memory. The memory is now lent before the game looks (`LARP_STREAM_LOAN`).
- **The game starts again with OptiScaler's `dxgi.dll` in `bin`** on a Windows before 24H2 with Developer Mode on. LumeGX's request for GPU upload heaps, new in 1.0.11, removed the graphics device OptiScaler had made, and the game ended after some seconds with a message about "WaterTarget". The request is now left out where a `dxgi.dll` or `d3d12.dll` in LumeGX's own folder is loaded.
- **A PC whose graphics LumeGX cannot use is told why, before the game starts**: each card and what it lacks, and the D3D12 runtime in use or missing (`bin\D3D12\D3D12Core.dll`), in the launcher's message, `play.log` and `crashes.log`. The game used to end some seconds later with a message about "WaterTarget".
- **The game starts again where the source code's archive was unpacked over LumeGX's folder** ("inside the larp source tree"). Only a real clone of the repository is refused now.
- **A PC with too little free address space below 4 GB is told why the game cannot start** (`+0x19f4f58`), with the most likely cause, OptiScaler's `dxgi.dll`. A smaller piece is now tried too.
- **Particle shadows and tinted see-through shadows take effect at the next start** (F10 > untested options). Turned on in play, they crashed the game at once (`+0x7b5799`): it makes the texture they need only as it starts.
- **Ray-traced local shadows take effect at the next start** (F10 > untested options). The game makes the scene for them once, as it starts, for the value it has then; changed in play and followed by any graphics change, it read past that scene's end and could crash (`+0x4eab97e`, `+0x4eab9b4`). Found by the vodka project. Not every such crash is explained by it. Not seen in its own case yet.
- **The picture goes into the game's own window**, also where a mod's dialog or an overlay has one in front of it at the start, which got the picture (black game window). After vodka, #3996. Not seen in its own case yet.
- **A cause of hair flashing grey is removed** (seen at 30 fps most of all): the game writes the next frame's hair colours over this frame's before its lists reach the card, and LumeGX read them only then. Found by vodka's sanleesam and pedrovl97-netizen (#1881, #4932). Not seen in its own case yet.
- **Water reflections at full resolution no longer smear**: the game's shader is made for half resolution, where a point stands for four, and wrote over its neighbours. Found by Nerr; from larp-more-better and vodka-rdna.
- **Fog at the right and bottom edge**: tiles outside the picture no longer take places in the fog's lists of work. From larp-more-better and vodka-rdna.
- **Wide shadows of ray-traced local lights are smoothed as meant**: the filter added nine samples up without dividing them by nine, and the sum did not fit where it is stored: wrong brightness and speckles. The game's own shader has the fault too. Only with ray-traced local shadows on. Found by Zedjones, from the vodka project. Not seen in its own case yet.
- **Small pieces of streamed data are no longer overwritten by a late read.** A place given back while a file was still being read into it could go to something else, which that read then damaged. A possible cause of pictures or textures that show noise for a while; not yet confirmed.
- **An error of LumeGX's own while it makes a shader no longer freezes the game.** Whatever waited for that shader waited for good; now it is left out, the log says why, and the rest goes on.
- **A texture whose finer detail arrives incomplete keeps the picture it had**, less sharp, in place of showing a finer one with holes in it.
- **Two faults that could let the card read memory already given back are closed**: a copy of a texture the game had just released, and a buffer view that Windows refused, whose slot went on showing the old buffer.
- **Frame generation goes off for a graphics change** and comes back a few seconds after it, so that its pictures do not lie on the card beside the old and the new render targets. Intel XeSS frame generation is not covered.
- **A save waits up to two seconds** for a file another program holds, in place of failing.
- **The game no longer ends where high resolutions and settings need more than 2 GB for its render targets** (`+0x2473E88`, seen on an RX 5700 XT). LumeGX gave the game room for 2 GB where its targets share memory; it is now 4 GB, the most the game can count. Only what a picture needs is taken, so nothing changes at lower settings. Found by larp (#4585). Not seen in its own case yet.
- **A damaged save no longer takes the good one before it with it.** LumeGX removed a save's older version before it had read the newest. Now the older one goes only when the newest is whole, and stands in for it when it is not. A file held by a virus scanner or a sync program no longer makes a save vanish from the list, a new save is read back before the old one is removed, and a save that cannot be read at all is put aside, not written over. Found by the ravana project. Not seen in its own case yet.
- **Sound comes back after the playback device was gone for a moment** (a headset switched off and on, a controller or screen with speakers unplugged, a driver restarting it). The game sets the device up again by itself, but then stayed silent until it was restarted, unless the device had been missing since the start. The log now says whether Windows had no playback device or refused the one it has. vodka and larp pointed at the silence. Not seen in its own case yet.
- **A texture level whose file reads the game drops with their queue no longer stays unfinished for good**: it is told that its data does not come. Found by larp. Not seen in players' logs.
- **Work the game ends is over when it goes on**: where the game shuts one of its background queues down and waits for it, LumeGX returned at once, with callbacks still running or due on memory the game then frees. Found by larp. Not tied to a crash in players' logs. Not seen in its own case yet.
- **The cache of unpacked game data no longer fills the drive**: it stops growing when 10 GB are left (`LARP_DSTORAGE_CACHE_GB` still sets its largest size). Found by larp.
- **Each save keeps the one before it**, which loads if the newest is damaged later (a power cut, a bad drive). It takes the room of what the last save replaced, and the game does not see it. A LumeGX from before this removes it again and reads the newest as ever. Not seen in its own case yet.
- **Mouse movement made during a hitch** of up to a quarter of a second is no longer lost.
- **Frame generation turns itself off while Windows is almost out of memory** (less than 1 GB of RAM and page file together left), and comes back by itself when there is room again (`LARP_FG_LEAST_COMMIT`). AMD's library does not check whether it got the memory it asks for, and closed the game when it had not. The F10 menu and the log say when it is off for this.
- **Fewer crashes when the PC runs out of memory**: LumeGX's own threads now take the memory for their stack as they start. Before, Windows could refuse it in the middle of play, which ended the game with a stack overflow.
- **Textures no longer stay missing after a moment short of memory.** A texture Windows or the card had no memory for stayed black, blurred or invisible until the game loaded it anew. LumeGX now asks for it again, at once and then every few seconds, and shows it as soon as it is there. (After Ticklect.) Not seen in its own case yet.
- **Models and all other work the card decides on itself no longer stay missing for the whole session** when the memory for it was refused once, on cards without mesh shaders most of all. (By Ticklect.)
- **A piece of a model that cannot be read no longer shows as spikes across the picture**: it is empty until it can be. (By Ticklect.)
- **A read error no longer empties LumeGX's cache of unpacked textures.** (By Ticklect.)
- **On cards that share memory between render targets, less of it stays taken after a change of settings.** A picture made just as the game set its targets up anew kept the old memory. (By Ticklect.)
- **When Windows refuses memory, LumeGX also gives back what a load left in the lists for the card**, and the game's own small allocations are asked of Windows a second way before they fail. (After Ticklect.)
- **Anti-aliasing comes back when the upscaler goes back to the game's own.** With DLSS, FSR or XeSS the game's TAA is held at 0; that 0 could be taken for the game's own value, and the picture then stayed without any anti-aliasing after the switch. (Found and fixed by Ticklect.)
- `LARP_FRAME_GENERATOR=3` (MVFG) and `LARP_UPSCALER=4` (XeSS) are taken as the documents say, `LARP_UPSCALER_SCALE` also takes a percentage, and a `LARP_KEEP_GAME_TAA` that is no yes or no is named in the log. (From Ticklect.)
- XeSS: a refusal of its settings is noticed and said, and a context that cannot be started is not tried again at every frame. (From Ticklect.)
- **Frame generation: a frame whose generated picture failed, or that starts after a cut or a new window size, no longer comes right behind the picture before it**, and the pictures that waited keep their times. The log now says why generated pictures were let go. (After ideas of Ticklect's.)
- **Frame generation left on its default now also works where neither DLSS nor FSR can generate**: the layer's own (MVFG) takes over instead of nothing. A generator named in F10 is never switched. (From Ticklect.)

### Logs and reports

#### Added
- **`play.log` tells two things we want to know from your PC**: whether the picture handed to DLSS or FSR ever holds values no upscaler can blend, which can leave black or coloured blocks (`LARP_UPSCALER_CHECK`), and how often LumeGX reads values for a shader before the graphics card has written them (`LARP_FILL_ORDER`), a possible cause of textures or light that go wrong for a moment. Both look at a few frames only and change nothing in the picture. (Both questions come from the Ravana project.)
- **An end that LumeGX cannot see itself** (a driver, a mod or an overlay that stops the game's process at once) is taken from Windows' event log by the launcher and written to `play.log` and `crashes.log`: the module, the place in it and the error.
- **Crashes that left no trace are written to `crashes.log`**: a full stack, damaged program memory, and any crash after a mod or an overlay had put its own crash handler in place of LumeGX's.
- **The log of a game that crashed is kept.** Each start wrote `play.log` anew, so a crash's log was gone once the game was started again. Now the launcher keeps it as `logs\play-<date>-<time>.log` (UTC) where the game crashed, or stopped with no sign of an ordinary end (closed by force, a power cut, the driver taking Windows down). The newest three are kept, and the logs' zip has them.
- **`play.log` says how the game's process ended**: its exit code, and whether it was the launcher that ended it. A game that was killed left no line.
- **`play.log` has the F10 menu's changes with their time**, so that what follows one can be told from it.
- **The detailed graphics diagnostics that a lost graphics card turns on go off again** once the game has run and closed normally (`LARP_D3D12_DRED`). They stayed on for up to three days, and cost some speed.
- **Entries in `crashes.log` no longer run into each other** when several of the game's threads fail at the same moment.
- **Each entry in `crashes.log` says which build wrote it**: LumeGX's version and commit, the run and its log, the card and its driver.
- **The report of a lost graphics card tells more about a texture that was already given back**: where the game last showed it, which of its command lists used it last, and when it was let go. Only while the detailed graphics diagnostics are on, as they are by themselves after such a crash.
- **Every wait of a second or more for a shader is named in the log**, however many came before it, and one that is still going on is named after 10 seconds.
- **The log names the size and the memory left when the game asks for memory and gets none**, which often ends in a crash at a small fixed address. (By Ticklect.)
- The log names the render size that an upscaler really works from, with its part of the output, each time it changes; it names HelixSR where that answers for DLSS, and says once when the game's own sharpening is replaced by the layer's. (From Ticklect.)
- **A guide to what a useful report holds** ([docs/log-submission.md](docs/log-submission.md)), and `tools\log_report.py`, which makes a readable report of frame rates, dropped work and card memory from a log or a log ZIP, without names or paths. (By Ticklect.)
- `build-windows.cmd` checks what building LumeGX needs, names what is missing and builds; it downloads nothing without asking ([docs/building-windows.md](docs/building-windows.md)). (By Ticklect.)
- The keys of a settings file that this version does not know are named together in a few lines, each with the known key it may have meant; before, a file of another build filled the log with a line for each. None of them is used, and all stay in the file. (From Ticklect.)

### Launcher

#### Added
- **The launcher tells you when MFG Unlocker is on but its `winmm.dll` is missing**, and where to put it. Until now only the log said so, and it did nothing.
- **The launcher names the options in your settings file that this version does not know**, once. They belong to an older or newer version and stay in the file; "Clean up" used to take them out.

#### Fixed
- **The list of upscalers shows its names again**, with the render size of each ("FSR Quality (67%)"), in all ten languages. It showed names of the launcher's own, such as `v_fsr_quality`. (Fixed by icy, and by Ticklect in his series.)
- **An upscaler counts as there only when its file is whole.** An empty, cut-off or 32-bit file, or FSR's loader without its upscaler, was offered in the list, and the game then ran without the choice; now it is named as missing before the start. (From Ticklect.)
- **The game's async compute choice is kept** when the recording threads are changed: only opening the Advanced page with another number than 5 used to turn it off for good. (From Ticklect.)
- **Ultra performance reaches the game when its settings file cannot be written**: the launcher now names the mode it starts the game with, and the layer takes it by name. (From Ticklect.)
- **A frame generation choice that cannot run as picked says what runs in its place** ("DLSS 3× (here: MVFG 3×)") in the launcher's list, in the log and in the F10 menu, with the reason there. It ran as something else without a word. The choice itself is kept, also XeSS or FSR past 2×, and counts again where it can run. (From Ticklect.)
- **The launcher's "Render resolution" is called what it is, the output resolution**: with an upscaler the game renders below it. The note of frame generation says that it needs DLSS, FSR or XeSS as the upscaler. (From Ticklect.)

### License

#### Added
- **The [NOTICE](NOTICE) has additional terms under sections 7(b) and 7(c) of the GPL for the material written by the LumeGX contributors**: whoever passes it on keeps LumeGX's copyright notice and project URL, says reasonably and clearly that a modified version is derived from LumeGX-RDNA1, and does not misrepresent where the material comes from. Everything the GPL grants stays as it was, a name and branding of one's own too. The parts from other projects stay under their authors' terms. `play.log` says the copyright and the project's address at the start of each run.

## [1.0.11] - 2026-12-22

### Achievements

#### Added
- **The game's 55 achievements unlock and are kept on this PC.** The game asks Xbox Live to unlock them; that request is read before it fails offline (`XUserGetTokenAndSignatureAsync`), and written to `achievements.json` beside the saves. Each time a save is loaded the game sends the ones it already has, and how far the counted ones are (26 of 100 vehicles), so both show too.
- **A popup in the game, as a console shows one**: the picture leaps up at the foot of the image, a plate opens from behind it with the name, what it was for and the points, with a sound. Gold and platinum ones have a sound, a frame and colours of their own, and stay longer. It stands over the subtitles, in every window mode, with frame generation too. `LARP_ACHIEVEMENT_SOUND=0` keeps it silent. On the launcher's Achievements page it can be turned off (`LARP_ACHIEVEMENT_POPUP=0`), put in any corner or at the top, clear of the game's map, compass and money (`LARP_ACHIEVEMENT_PLACE`), and made smaller or larger (`LARP_ACHIEVEMENT_SIZE`).
- **An Achievements page in the launcher** (Ctrl+8): how far you are, the points, the date of each, the secret ones hidden until you ask. The names are the official ones in Brazilian Portuguese too. The page is in all the launcher's languages; the achievements' own names and texts are in English, Portuguese and Spanish, and in English in the others.
- **A picture for every achievement**, drawn for this and the same in all three places (the popup, the launcher and Steam): a stencil in a deco frame, printed in the colours of a Vice City evening once earned, in grey before, and a padlock for the secret ones. None is the game's.
- **The game in your Steam library**, one button on that page: a shortcut (`LumeGX Launcher.exe --play`) with the game's own cover, background, logo and icon, so Steam counts the hours. The pictures are fetched for the player from the Microsoft Store's public catalogue (none is in this repository or in a release); a picture the player chose is never replaced. Every other shortcut is kept byte for byte and the file is backed up first (`steam-backup`).
- **The achievements on the game's page in Steam**, in Steam's own card and its "My achievements" window, when Steam is opened from that page. The days played stand beside it (`sessions.json`, kept by the game itself: every run counts, not only the ones started from Steam). It uses Steam's debugging port, on this PC only and only while Steam is open that way; no file of Steam's is changed and no Steam achievement is touched.

The achievements' files and the way into Steam's page follow [Cinder Deck](https://github.com/Doug-metria/cinder-deck) (Apache-2.0).

### In-game menu and meters

#### Added
- **A compact frame meter on F9:** the frame rate, the frame time, a short graph, and the use of the processor (with a bar for each core) and of the graphics card. A second press within 5 seconds shows the full performance panel, the next one hides it. `LARP_PERF_OVERLAY=compact` (F10: start option "Compact") shows it from the start. Processor and card use are the whole PC's, as in Task Manager.
- **The mouse works in the F10 menu** (new look): point at a row and press its arrows, switch or value; the wheel scrolls, the right button goes back.
- **Vignette, film grain and lens flares can be turned off** (F10 > Picture > Effects), taken from Larp-Navi (DrinkYourKoolAid, gamingwithhomie). For game build 1.0.2.1; film grain and lens flares are not yet confirmed in the game.
- **Restore starting values and Restore built-in defaults** in F10, each asking for a second press. The first puts back what this session started with. Key bindings, the menu's looks and the shader heap are not touched.
- **Start options that wait for a restart** are marked as such.

#### Changed
- **F10 opens in the new look** unless the classic panel was chosen. It has the launcher's colours and five tabs: Picture, Performance, Controls, Advanced and More. Values are in plain words, off and on are switches, and options that do nothing as things stand are not shown (they stay in `settings.ini` and the classic panel).
- **Texture sharpness** (`manual_mip_bias`) moved from the untested options to Picture.
- **The window's title and the F10 menu say LumeGX** in place of larp.

#### Fixed
- **F10 and the on-screen panels at small and large outputs** (720p to 4K, 16:10, 21:9, 4:3): texts no longer overlap at the large text sizes, and the corner panels fit a small output and grow with a large one.

### Picture

#### Fixed
- **Photos taken with the phone's camera** no longer come out black or partly destroyed. Photos already saved damaged stay as they are.
- **Black squares in sunlight** (found by frizzynero, Whiskey).
- **Far street lamps** light the street, the mist and the water again (found by PandaChanMan).
- **Black pixels that come and go on light hair:** the hair's shaders keep the console's rule for zero times infinity, as in AURIX RX.
- **Far vegetation and other distant textures** have the sharpness the game asks for.
- **Ray tracing on AMD cards** no longer reads a moving shape while it is being written.
- **The game no longer freezes and closes when a graphics setting is changed in its menu** without ray tracing.
- **"Global illumination quality" at low or ultra** without ray tracing: no more haze and glaring windows at low, or a burnt golden picture at ultra. The lighting follows the game's own grid at every quality, also after ultra.
- **Dark streaks under and behind moving vehicles** in the shade of buildings, without ray tracing. `LARP_PROBE_OCC_OWN=0`, `LARP_PROBE_OCC_BODIES=1` and `LARP_PROBE_FILL_FAR=0` bring them back.
- **A room's light no longer swings with the camera** as much, most in rooms with windows, without ray tracing. A room still settles a little while it is first looked round. `LARP_PROBE_ROOM_PLACES=0`: as before.
- **The light at night no longer jumps** with single street lamps and headlights as the camera turns, without ray tracing (`LARP_PROBE_STEADY_LEVEL=0`, `LARP_PROBE_LAMP_OUTLIER=0`: as before).
- **Reflections at "Global illumination quality" ultra:** no lines every 8 pixels, and none that stay behind (by zeldapkmn, MarkPorohnja, sov87, aqu1nex and Nerr).

### Input

#### Fixed
- **Every key press, click and wheel notch reaches the game**, however short it is and however long a frame takes (from larpcity/larp). After Alt+Tab the first mouse move over the window takes the mouse back.

### Launcher

#### Added
- **The game on your Discord profile, with nothing to set up** (`LARP_DISCORD=1`): while you play, Discord shows Grand Theft Auto VI with its icon and the time played; with only the launcher open it shows LumeGX. It comes by itself when the game starts, comes back a few seconds after Discord is opened or restarts, and goes away when they close. A switch on the Game page turns it off, and Reset leaves it off. The game's window is then called Grand Theft Auto VI, without the frame rate (F9 shows it). Discord's own panel above your name, which only you see, still needs the game added once under its Registered Games, while the game runs.
- **Console and Profile are two choices**, in Quick settings on Home. Console is how the game looks: Series S, Series X, or PS5 Pro, the graphics preset of that name in the game's own files (`--console ps5-pro`; found by Hufflez, by way of PengVIn). Profile is how fast it runs: Optimized, Balanced or High Quality, in place of the three upscaler presets. A profile sets the upscaler, the frame-rate cap, textures, draw distance, people and traffic, and simple lighting; Custom shows when the values match none. See `docs/launcher-profiles.md`.
- **Draw distance, pedestrians and traffic** as launcher settings (default: what F10 has).
- **Recommend for this PC** picks a profile by the card, processor, RAM and screen, says why, and applies it only when asked.
- **A check of the settings files**, for players who bring files from another build: once per start, and with the "Check settings files" button. It lists what this build does not take and offers to clean it up, to reset to defaults or to leave it. The old files are kept. Also as `larp settings check`, `clean` and `reset`.
- **A line on the Game page where Windows' Developer Mode is needed** for the faster memory access of Resizable BAR (Windows before 24H2), with a button to Windows' page for it. See `docs/faq.md`.
- **Updates that are safer to take** (launcher 3.1.1): a download can be cancelled until files start to move, the game does not start while they are moved, installing the same version again repairs a damaged folder, and a version can be skipped. A later package may bring new files; the player's own are left alone.
- **Install updates by itself on opening**, a switch, off by default.
- **Automated logs in every build** (by icy): the launcher asks whether the logs may be sent after a session. Nothing is sent without a yes, the Windows user and computer names are taken out, and the project's intake keeps them up to 90 days. The switch is on the Tools page.

#### Changed
- **The menu's music is one song**, "Last Exit Before Dawn" (made with Google's AI), in place of the four before it.
- **The launcher no longer looks for a release of its own** (by icy): it comes with every update of the game. The empty "Vista Community" block is gone.
- **Release notes** are shown as text, without their Markdown marks.
- **Starts wait at the menu only for the pipelines play needs**; the rest are made beside the game. "Make every pipeline at the menu" still waits for all; it is off now, also where an earlier launcher had saved it as on.
- **Recording threads** have an Auto choice, the default. A 5 saved by an earlier version becomes Auto, since it was saved whether chosen or not; choose five again if you want it. 6, 7 and 8 are kept.
- **Pipeline wait per frame** has an Automatic choice, the default: for now every draw waits, as with Off.

#### Fixed
- **The Game page no longer freezes the window** with a large shader cache: Status says whether there is one, without its size.
- **A held Enter** answered every question in a row and could end the running game; Enter during the intro started it.
- **A helper of the launcher** could count as the running game, most with two launchers open.
- **The DualSense adaptive triggers** can be turned off: the switch did nothing with a DualSense connected.

#### Removed
- **The mesh draw batch** on the Advanced page: 128, the default, stays. `LARP_MESH_RECORDS_BATCH` still sets it.

### Speed

#### Added
- **Large cards get more memory for streamed textures** with `--stream-budget auto`: up to the game's own 3977 MB as a Series S (from 12 GB cards on) and 6236 MB as a Series X or PS5 Pro (from about 18 GB). Cards of up to 11 GB keep what they had.
- **GPU upload heaps on Windows before 24H2**, with Developer Mode on (`LARP_UPLOAD_HEAPS_OPT_IN=0` turns it off). Not yet tested on these Windows versions.
- **`LARP_PIPELINE_WAIT_MS=auto`** (off by default): where the graphics driver compiles slowly, an object is left out for a few frames until its pipeline is made, instead of freezing the picture.
- **`LARP_STUTTER`** (off by default): counts late frames in the log and says what the layer was doing in them.

#### Changed
- **Shorter first starts:** the pipelines that take the driver longest are made first, two that took AMD's compiler over a minute each now take a fraction of a second, a list of the pipelines play needs ships with the build, and variants for fading objects are made only where they were needed before (`LARP_QUAD_PRELOAD=targets`: all of them, as before).
- **Shorter loading:** the game's own reads of its archives go through Windows' file cache (`LARP_ARCHIVE_CACHE=0`: as before). Idea from Darner (aidanthehorrible).
- **Less memory in use:** compiled shader code is let go once the start's pipelines are made, some 650 to 850 MB. The idea is clancy-larp's.
- **Recording threads by the PC's processors:** six with 12 logical processors or fewer, eight with more, in place of the game's five (`LARP_SUBRENDER_WORKERS`).
- **The game's async compute is off by default.** It can be turned on with five recording threads (`LARP_ASYNC_COMPUTE=1`).
- **Streamed textures are made ahead of the frame that shows them** (`LARP_MIPS_PRECREATE=0`: as before). The way is larp-more-better's.
- **DirectStorage on more than 12 logical processors:** 12 workers below normal priority, so that loading leaves processors to the game. `LARP_DSTORAGE_WORKERS` still sets any count.
- **On 16 to 23 logical processors, short command lists are recorded by the game's own threads**, for more even frames (`LARP_LIST_THIN_SHARE`, `LARP_LIST_THIN_BOOST`).
- **RX 5000 cards draw world geometry without a geometry shader step** however the game is started (`LARP_RECORDS_CORNER_WEIGHTS=0` turns it off).
- **Cheaper mirror rays** on cards without ray queries; the picture is the same.
- **Shaders in the cache are no longer decoded at a start.** This update translates all shaders once more, in the background; later updates do so only where a shader's output changed (RX 9000 and RX 5000 cards).

#### Fixed
- **Freezes in play after a graphics driver update, or when the driver's shader cache was cleared** (AMD): the start notices it and makes the lost pipelines again. To look at a few is larp-amd's idea.

### Stability

#### Changed
- **Cards under 10 GB lose less memory to nearly empty blocks** of streamed textures (`LARP_SMALL_HEAPS`).
- **Buffers for reading back from the card are released** when they have been idle for a few seconds.

#### Fixed
- **Lost graphics device on an RX 5700 XT:** copies back into depth textures are made at once again (`LARP_TWIN_LATE=1`: as before), and command lists with nothing in them are not sent to the card.
- **A texture is never read as a constant buffer** by programs that pick buffers from the view heap (a page fault on AMD cards), and aliasing barriers the driver refuses are not sent.

### Sound

#### Changed
- **Voices, music and calls are decoded on threads of the layer** (`LARP_OPUS_THREADS=0`: as before), and the reverb of speakers, TVs and phone calls takes about half to a fifth of the time: against sound that breaks up when the processor is busy (issue #182).

#### Fixed
- **Clicks where one sound goes on from another** (XMA): loud ones were cut at full scale at the seam. What is carried over also no longer runs past the end of the game's own buffer. Both found in larp (smacket, s3lverd).
- **The end of a call's or a radio's sound** no longer has a made-up stretch after it.

### Switches

#### Removed
- **On for good:** `LARP_SHADER_CACHE_FACTS`, `LARP_MIRROR_EXIT_FIRST`.
- **Experiments that were off, taken out with their code:** `LARP_TEXTURE_SUBMIT`, `LARP_PLANE_VIEWS_HELD`, `LARP_PIPELINE_SELECTIVE`, `LARP_INDIRECT_CLAMP`, `LARP_SHADER_CACHE_REFUSALS`, `LARP_SMALL_CULL_ALTERNATE`, `LARP_ANTILAG2_ALTERNATE`, `LARP_STREAM_REFUSAL_WAIT`. Setting one does nothing now.

## [1.0.10] - 2026-12-21

The stable release of the work in 1.0.9-beta1 and 1.0.9-beta2 below, with the new launcher.

### Launcher

#### Added
- **A front page that moves**, an intro, sound (four songs with a switch and a volume in the footer, both remembered), new icons and a 100% / 125% scale button.
- **Ten languages**, each with its flag.
- **Report a problem** without a crash: the logs' zip is much smaller, has the Windows user and computer names taken out, goes on the clipboard, and the form opens filled in. A fetched DLL replaced by another build is named in it.
- **Automated logs**, only in a build that names a log intake (`LUMEGX_LOGS_URL`): nothing is sent until the player says yes, and the card that asks comes back until it is answered.

#### Fixed
- **PLAY** no longer crashes the launcher on an accented line in the game's settings.
- **A settings file** is never left empty by a crash or a power cut, and a `controls.ini` saved as ANSI or Unicode is kept instead of wiped.
- **DLSS and frame generation on AMD:** a leftover NVIDIA DLL no longer overrides HelixSR, only cards that are in the PC now count, and DLSS frame generation runs as FSR 2x or on motion vectors.
- **FSR 3x and 4x** picked in F10 are no longer written back over.
- **A dead connection** gives up in seconds, clearing the shader cache no longer freezes the window, and the 80 MB each game update left behind are removed.

#### Changed
- **LUMEGX** stands on the front page in place of the game's name.

#### Removed
- **The Lab**, with a way home for Lab saves.

## [1.0.9-beta2] - 2026-12-18

### Speed

#### Changed
- **Card memory the CPU maps is used again where the host has it** (Resizable BAR on, a recent driver): `LARP_GPU_UPLOAD_HEAPS` and `LARP_FED_MAPPED` are `auto` when not set, as in 1.0.8; `0` keeps the copies through the copy queue. On an RX 5700 XT with a six-core CPU: 39.5 to 35.9 ms a frame in a city scene.
- **Written-down command lists start at 16 processors** (`LARP_LIST_THIN`, `auto`; from 12 before): on a six-core CPU of 12 threads the title's own recording was faster, about 1 ms a frame in a city scene (2 ms where the view is still). `LARP_LIST_THIN=1` keeps them.

#### Added
- **Mirror rays stop looking for openings once one is crossed** (`LARP_MIRROR_EXIT_FIRST=1`, off when not set): in the reflections' exits of our screen-probe pass, a ray that has crossed an opening makes no more frame searches, and still looks for the hit that would undo the crossing; the exits are the same.

### Stability on weaker PCs

#### Fixed
- **Commit refused at the commit limit** (`LARP_COMMIT_RETRY`, `0` leaves it out): a commit Windows refuses while the page file grows is asked again (up to 12 asks in 10 s) before the title sees a failure.
- **Runs ended at the commit limit while the layer still held caches** (`LARP_COMMIT_PRESSURE`, `auto`; `0` leaves the caches as they were): with under 2 GiB of Windows' commit left, kept mip textures are held to 256 MB, empty heaps of placed buffers are released, host copies of title memory go after 2 s idle and idle upload memory goes at once; under 1 GiB no mip texture is kept. The critical cut lifts over 1.5 GiB left, the others over 3 GiB. Not under Wine by default.
- **DirectStorage read refused for system resources** (error 1450): the read is halved, then retried after short waits, within 500 ms; any other error fails at once, as before.
- **A panic on a DirectStorage worker or the texture thread** fails that request or texture alone, instead of leaving its queue waiting forever.
- **Direct dispatches** are cut to D3D12's 65,535 groups a dimension (said once).
- **Pipeline workers** get 8 MiB of stack (the translator's structuring recurses deeply on some programs).
- **Start-up on Visual C++ runtimes older than 14.40:** the allocator's mutex is built at run time (`_DISABLE_CONSTEXPR_MUTEX_CONSTRUCTOR`); a full texture heap now says so at once.
- **A card budget of 0** is no reading, so it never counts as a full card.
- **The null-view zeros buffer** is tried again (at most once a second) after a failure.
- **EcoQoS:** the process opts out of speed throttling on Windows 11.
- **Copy queue on AMD** (`LARP_COPY_ENHANCED_BARRIER`, `1` brings the old way back): overlapping uploads are sent as separate submissions instead of one list behind a global barrier, which AMD's driver can hang on (0x887A0006).
- **An empty pool of the title's 48-byte records** no longer leads to a write at address 0 when a record is rebuilt (crash at `+0x4f3fc13`); said once and at each doubling.
- **A shader making that waits for upload room** is woken when a copy is given up, instead of sleeping a full second.
- **A heap the card refuses for want of memory** is asked for again a second later, instead of never for the rest of the run.
- **A wait for the card that lasts past 5 s** feeds the title's watchdog for up to 60 s more (`LARP_CARD_WAIT_FEED`, `0` leaves it out): one long submission on a card at its memory budget no longer lets the title's 30 s watchdog end a run that would have gone on.
- **Ray tracing's stand-in top level** holds one instance no ray reaches instead of none (`LARP_RT_EMPTY_TOP`, `0` for the old one): a top level of no instances hung RDNA 2 cards on the way into the world.
- **Readback uploads** can be taken as one snapshot no landing ran through (`LARP_READBACK_SNAPSHOT=1`, off), and the depth planes' view slots held by their lists (`LARP_PLANE_VIEWS_HELD=1`, off); the ring's writes into a slot still in use are said in the log.
- **Stutter with the streamed memory pool full:** a thread refused more than 16 times in a row, with nothing given back in between, yields its core after each try instead of retrying at full speed; a placement heap let go, and the zeroing of a mip read, happen after the locks other threads wait on.
- **Audio threads beside the raised recording threads** (`LARP_AUDIO_WITH_RECORDERS=1`, off): where `LARP_FRAME_THREADS=record` raises recording threads to highest (12 logical processors or more), the XMA decoder, above normal until now, and the title's mixer go to at least highest with them; for audio jitter on six-core CPUs since 1.0.9-beta1.
- **A wait that a release wakes** after more than 64 refused streamed-memory hand-outs in a row (`LARP_STREAM_REFUSAL_WAIT=1`, off): the thread waits until a map is given back, at most 1 ms, out of the pager's lock, instead of taking it again at once.

#### Changed
- **Stream budget by the card's memory** (`--stream-budget auto`, what `play-rx5700xt.cmd` passes when `LARP_STREAM_BUDGET` is not set): 3000 MB on a card of 8 GB or more, as before, 2000 on 6 GB, 1500 below; said once in the log. A number on the command line or in the settings menu wins.
- **Pipeline workers** are capped by installed memory: 4 at 16 GB, 6 at 24 GB, 12 at 32 GB (`LARP_PRELOAD_THREADS` still sets any count).
- **DirectStorage workers:** 4 at most on 12 logical processors or fewer, also without the launcher (`LARP_DSTORAGE_WORKERS` still sets any count).
- **Kept texture mip levels:** 512 MB at most on cards with a budget of 8.5 GB or less, the system's or a lower `--card-budget` (`LARP_KEPT_MIPS_MB` still sets any cap); said once when it applies.
- **Worker counts by processor** (pipeline and DirectStorage workers) go by the processors the process may run on, its affinity mask, not the machine's: a launch bound to 8 of 32 processors started 32 storage and 24 pipeline workers on those 8.
- **In the world, a frame's wait for compute pipelines not made yet** can be capped (`LARP_LASTING_LIVE_WAIT_MS`, off): for AMD cards whose compiler froze the world 0.5 to 4.5 s on some programs; culling and lighting programs keep the full wait.
- **Smaller card heaps for placed buffers on small cards** (`LARP_SMALL_HEAPS`, `auto`): 32 MB instead of 128 MB where the card's budget is under 10 GiB, so a heap held by a few long-lived buffers strands less of the card; `0` keeps 128 MB, `1` takes 32 MB on any card. The `card memory:` line counts the heaps made and released.
- **The card's memory reserved for the process on small cards** (`LARP_VRAM_RESERVE`, `auto`): where the card's budget is under 10 GiB, the layer's budget is reserved with the system, which tells the system to keep that much of the card for the title and move its memory to the PC's last, against frames that stay slower after a moment past the budget; `0` reserves nothing, `1` reserves on any card. A refused reservation is said once and changes nothing else.

### AMD shader compiler

#### Added
- **Branches on a negated condition** are rewritten on AMD cards (`LARP_AMD_BRANCHES=0` turns it off): a branch on `not c` branches on `c` with its two destinations exchanged, since AMD's Windows driver compiler can take the wrong side of such a branch. Every translated shader on an AMD host; other hosts translate as before. Part of the shader cache key, so AMD hosts translate the shaders again once.
### Upscaling and frame generation

#### Added
- **Frame generation from the title's motion vectors** (2x to 4x, any card; `LARP_FRAME_GENERATOR=mvfg`, the menu's Frame generator row, the launcher): the launcher offered it before with nothing behind it.
- **Intel XeSS upscaling on any card** (`LARP_UPSCALER=xess`, the menu's Upscaler row, the launcher once `libxess.dll` is fetched into `xess\`).
- **HelixSR's FSR 4 as an FSR choice in the launcher**, once its Get it button has put it beside AMD's files.
- **DLSS frame generation 3x and 4x** in the launcher, on NVIDIA cards (lowered by the layer where the card does less).

#### Fixed
- **XeSS frame generation:** failed calls are said in the log, warnings are not taken for failures, present ids start at 1, depth is tagged at its own size, and the panel no longer keeps a multiplier that stopped. The performance panel shows motion-vector frame generation as frame generation.

### Launcher

#### Changed
- **Recording threads** are a slider from 5 to 8 (`LARP_SUBRENDER_WORKERS`, 5 by default, 8 for CPUs that can take it); **mesh batch** 128 by default (the layer's own, nothing sent); the **streaming budget** is `auto` for new profiles (`--stream-budget auto`, by the card's memory; a saved choice is kept), with a 3500 MB choice; **sharpening** 0.2 by default. The **Simple lighting** switch takes the place of the interior lighting one; the variables it set (`LARP_AMBIENT_DAYLIGHT`, `LARP_AMBIENT_ROOMS`) had no effect on this layer, so the light and exposure are as before.
- **Make every pipeline at the menu** is on by default and on a Reset, as in the one-click profile (`LARP_PIPELINE_HOLD=all`); off makes only the pipelines earlier runs drew at the menu (`drawn`).
- **Simple lighting** says it is for cards running without ray tracing; with ray queries `LARP_SCREEN_PROBES_LIGHT` now does nothing in the layer.
- The storage workers and the pipeline background workers are the layer's own choice: `LARP_DSTORAGE_WORKERS` and `LARP_PIPELINE_BACKGROUND_THREADS` are no longer sent (the extra variables still set them).

#### Fixed
- **Reuse mesh state** and **Defer mesh pipelines** off now turn their feature off (`LARP_MESH_SKIP_BINDS=0`, `LARP_MESH_DEFER_PIPELINE=0`); before, off sent nothing and the layer kept both on. The Lab's plain baseline is now really plain.
- The audio note says what **Automatic** does: off.

#### Removed
- The **Skip the intro movie** switch (`LARP_SKIP_INTRO`: nothing in the layer read it), the `LARP_MESH_REUSE_ARGS` the mesh switch also sent (no reader), the unused keys `hdr`, `screen_size`, `metrics`, `ui_language`, `last_tab` (an older `launcher.ini` with them loads as before, and they are left out at the next save), 24 unused launcher texts, three unused menu texts in every locale, and the rows of 28 variables nothing reads from the variables reference.

### Lighting without ray tracing

#### Fixed
- **Dark copies of a vehicle's or a figure's outline trailing behind it in shade** (`LARP_PROBE_HISTORY_FILL`, on; `0` leaves it out), on cards without ray tracing: the screen probes' resolve starts a pixel's light history afresh where a moving body uncovers the ground, and until that ground caught up with the ground beside it each frame's uncovered strip stood out as a darker copy of the body's outline, a row of them behind a vehicle. Right behind the resolve, ground whose history is clearly shorter than that of ground beside it at its depth now takes that ground's light and its history's length. Settled ground and the bodies themselves are not written. A thin streak can remain behind fast cars.
- **Shadows flashing for a frame on cards without mesh shaders** (20/12/2026): mesh draws gathered into a batch could be overtaken by a barrier, clear, copy or resolve the title recorded after them, so a shadow map could be copied or read before its draws had run and a dark shadow crossed walls and floors for one frame. Commands recorded straight to the host list now send the gathered mesh draws first.
- **A curtained room by day** (`LARP_PROBE_OPENING_PLANE`, `0` leaves it out): a window or door the occupancy grid shows covered at its own plane (most of 3 x 3 points over its face solid just inside it: a curtain, a blind, a shut door) no longer lights the room as an open opening; half covered or less, it stays open. Openings under 1 m across are not tested. `LARP_PROBE_OPENING_LOG=1` says each opening's points shut in the log.

#### Added
- **The phone's screen and other adaptive screens follow the room's light without ray tracing; rooms keep their off-screen light** (`LARP_PROBE_WORLD_CACHE`, on; `0` or `off` leaves it out): without ray queries the title's world light cache holds only a few sky-lit probes, so the phone's screen (an adaptive emitter that reads it at its own place) fell to its floor indoors. A store of ours, laid out as the title's cache window, now takes our probes' light on screen inside a room (blended in at a tenth a frame) and keeps it at its place in the world for 30 s off screen. Our probes' rays inside that reach nothing on screen read it in place of the room's level (without the openings' fill, and leaving the room only by an opening), and every frame each adaptive emitter inside gets the W the title's own curve gives the store's light round its place (the room's mean where the store holds none). The title's cache is not written. `LARP_PROBE_WORLD_CACHE_LOG=1` says once a second what the store holds and answered; `LARP_PROBE_TERMS_LOG=1` logs once a second the probes' light inside split by term (both off when not set).
- **Simple lighting** (`LARP_SCREEN_PROBES_LIGHT=simple`, the launcher's **Simple lighting** switch; off when not set): on cards without ray tracing, each screen probe is lit softly by a coarse grid of last frame's picture in place of the probes' trace and the lighting set. The light store stays on with it, so the phone's screen still follows the room's light.
- **The phone screen's gain rule is gone** (`LARP_PHONE_SCREEN`, 1.0.8): the screen path of `909d7b7af414d9e0` (the phone's and the TV's program) is the title's code again; the store above gives the phone its brightness. With the store off there is no phone correction at all.
- **A light score in the log** (`LARP_LIGHT_SCORE=1`, off when not set), with ray tracing or without: once a second the luminance medians of the lit scene and of the final gather's diffuse light (left third and whole frame), the exposure texel, k, and each adaptive emitter's selector, base, W and the light the store gave it, read from the title's own programs, to set beside the ray-traced picture's numbers without a capture.

### Rendering

#### Fixed
- **Ray-traced replacement shaders read a hit only once they know there is one:** thirteen of our ray query replacements read the committed hit's instance, geometry, primitive, face and barycentrics before testing for a hit, and dropped a miss's values afterwards; D3D12 leaves those reads undefined on a miss, and a card may remove the device on one. The reads now sit in a branch on the hit, with the miss's values set before it, so the picture is unchanged. Only hosts with ray queries run these programs.
- **Distant windows at night flickering or missing:** the compute pass that culls the distant windows' lit cards writes the visibility list and the draw arguments the window draws read, and nothing ordered those writes before the draws. Each of its dispatches, direct or indirect, is now followed by a barrier from its writes to everything after (one a culling dispatch).
- **Shadow casters missing from far cascades:** with a pipeline wait budget (`LARP_PIPELINE_WAIT_MS`), or on a title build whose watchdog is not known, a shadow-map draw whose pipeline was still being made was dropped; the far sun cascades and cached lamp shadows are drawn once and kept, so the caster stayed missing until the map was drawn again. Such draws now wait for a worker to make their pipeline, up to 250 ms a frame for all of them together, and are dropped as before past that; the waits are counted in the "host pipelines: all made" line. Where every draw already waits for its pipeline (the default for the known build), nothing changes.

## [1.0.9-beta1] - 2026-12-18

### RX 5700 XT (SonicRaT)

#### Added
- **Lighting without ray tracing** (18/12/2026): on cards without ray tracing, or with `LARP_RAY_QUERIES=0`, the screen probes are lit by a pass of our own from the scene on screen, the title's lamps, its sky cube and the room's openings, so rooms, windows and covered streets keep their indirect light; floors before a door or window reflect what is seen through it. On by default; `LARP_LIGHT_SET=0` turns it off (`docs/lighting-set.md`).
- **Screen-space reflections of opaque surfaces kept without ray tracing** (18/12/2026), as the lighting set was played (`LARP_SSR=0` leaves them out).

#### Changed
- **Terrain glint lighting replaced** (16/12/2026): our own form of `60aa3af524b8e3d4` (about 0.9 ms less in the city at 1440p).
- **Depth copies back made late** (16/12/2026): a copy of a twin back into its depth texture waits for the first command that names the texture, and is left out where that command ends what it holds (`LARP_TWIN_LATE`, on).
- **Stream budget 3000 MB** in `play-rx5700xt.cmd`: at 2500 MB the title's streaming pool stayed full outdoors and its texture loads waited for seconds.
- **Local shadow hold** (16/12/2026): a local light that got a shadow-map slot keeps first rank for 1 s while it stays in view, so lights near the title's cap stop trading slots (`LARP_SHADOW_HOLD`, `0` for the title's own choice).
- **Recording cost** (16/12/2026): draws and dispatches are counted on each list and added up when it closes, and a mesh dispatch asks the list for no interface.
- **Command recording and submission made cheaper** (18/12/2026), on by default, each switch `0` to turn it off (`docs/environment-variables.md`):
  - recording: record reads wake on their writer (`LARP_RECORD_WAIT`), the fed heap held once a list (`LARP_FED_ONCE`), placed textures kept per thread (`LARP_PLACED_KEPT`), memory asked for ahead (`LARP_READ_AHEAD`), packed table words (`LARP_LIST_WORDS_PACKED`), host lists opened at their first command (`LARP_LIST_OPEN_LATE`), the heap pass under one lock (`LARP_HEAP_PASS_BATCH`, `old`), the per-list bind filter (`LARP_BIND_HEAD`, `old`), recording threads at the job threads' priority (`LARP_FRAME_THREADS`, `off`);
  - descriptor tables: persistent lists shared (`LARP_TABLE_SHARED`), revisions reused (`LARP_TABLE_REVISION`), one read of each record (`LARP_BIND_SNAPSHOT`), published slots for transient tables (`LARP_TABLE_PUBLISHED`), lists published once and bound by offset (`LARP_TABLE_DIRECT`), access work owed again by class and group (`LARP_ACCESS_GPU_WRITE_ONCE`, `LARP_ACCESS_CLASSES`, `LARP_ACCESS_GROUPS`);
  - written-down lists recorded by the layer's own threads (`LARP_LIST_THIN`, `auto`: from 12 processors), their arguments in pages (`LARP_LIST_THIN_PAGES`), the submitting thread records queued lists before it waits (`LARP_SETTLE_HELP`);
  - submissions: freed slots and lingering slots walked once (`LARP_SUBMIT_SLOTFREE_CURSOR`, `LARP_SUBMIT_LINGER_ORDERED`), mip copies with the sends ahead (`LARP_SUBMIT_MIPS_AHEAD`), finished objects let go by submission (`LARP_SUBMIT_BURY_INPLACE`), the fed heap's copies as one pass on the card (`LARP_FEED_SCATTER`), large uploads from kept buffers (`LARP_FEED_BIG_RING`);
  - no ray-tracing structures are built while the host's ray queries are off (`LARP_RT_STRUCTURES`, `1` builds them).
  - uploads go through the copy queue on every card, as the set was played: buffers and the fed heap in card memory the CPU maps only where asked for (`LARP_GPU_UPLOAD_HEAPS`, `LARP_FED_MAPPED`: `auto` or `1`).
- **The title keeps its own five recording threads by default** (18/12/2026): more turn its async compute off; `LARP_SUBRENDER_WORKERS=6..8` or `auto` asks for more.

#### Fixed
- **Crash in AMD's shader compiler on RX 9000 cards** (`amdxc64.dll`, exit `-1073741819` while pipelines are made): the translator no longer makes the forms it faults on, and a pipeline it still faults on is left out and named in the log (`LARP_COMPILER_GUARD`).
- **Local shadow rays left out without ray tracing** (16/12/2026): `CS_TraceShadowRays_Checkerboard` rewrote blocks of the shadow masks from rays that all miss, so lamp shadows flickered with the camera (`LARP_SHADOW_RAYS=1` keeps it).
- **White spots from openings** (16/12/2026): screen-probe rays leave through an opening only once they reach its frame, and are held like bright hits (`LARP_PROBE_EXIT_FRAME`, `LARP_PROBE_EXIT_CAP`).
- **Thick 3D texture layout** (16/12/2026): each depth slab holds its whole mip chain, as AMD's addressing places it (`LARP_THICK_SLAB_CHAINS`).
- **Sun cascade sampling** (16/12/2026): the min/max pyramid's point samples no longer read a neighbouring texel at some sizes (`LARP_CASCADE_POINT`).
- **Upscaler exposure guard**: a pre-exposure that is not finite or not above 0 goes as 1 (`LARP_EXPOSURE_GUARD`).

## [1.0.8] - 2026-12-15

Stable release of the 1.0.8 betas with SonicRaT's RX 5700 XT work (LumeGX-RDNA1 #45).

- Launcher: LumeGX Vista Community 3.1.0 by dgm21, as in beta.3.
- GPU layer: the mesh batches, argument reuse, skipped binds and deferred pipelines of #45 take the place of the betas' own;
  the betas' `LARP_MESH_REUSE_ARGS`, `LARP_MESH_GROUP_DRAWS`, `LARP_MESH_SCALAR`, `LARP_MESH_REUSE_CLAMP` and
  `LARP_MESH_LOCAL_COUNTERS` are gone.
- Interior light: the screen-probe light of #45 takes the place of the betas' daylight profile (`LARP_AMBIENT_DAYLIGHT`,
  `LARP_AMBIENT_ROOMS`, contact shadows, glow and reflection of the fill), which no longer does anything.
- Kept from the betas: DirectStorage failures name their file (#14), texture submit drain, submit gaps, thread CPU
  timings, Anti-Lag 2 and small-cull alternation, the 16 GB profile.

### From #45 (SonicRaT)

#### Changed
- **Phone screen lit** (15/12/2026): the screen path of `909d7b7af414d9e0` (material 24) follows the frame's exposure where the title's colour does not already, so the phone reads indoors, outdoors and in cutscenes (`LARP_PHONE_SCREEN` 1, 2 or 4, default 2; `0` keeps the title's code, black without ray tracing). Its lamp path is left as the title's; the setting keys only that program's cache entry.
- **Composite replaced** (15/12/2026): our own form of `6318f669e4f17d65` (identical output on a recorded frame; 0.70 to 0.33 ms in the prologue at 1440p).
- **Depth twins kept** (15/12/2026): a list leaves out the copies between a depth texture and its twins when they already hold the same (about 0.2 to 0.35 ms at 1440p; `LARP_TWIN_KEEP=0` makes every copy).
- **Uploaded copies packed** (15/12/2026): small uploaded title copies are placed in shared zeroed heaps instead of each being committed (about 450 MB less lost to 256 KiB rounding; `LARP_PACK_UPLOADED=0` commits each). The card memory line also reports how full the streamed texture heaps are.
- **Structured exits for the scattering gathers** (15/12/2026): `LARP_STRUCTURED_EXITS` on by default for the five `CS_Gather_Classified` programs (one wave more each; 1.10 to 1.29 times as fast in a replay, same output). About 0.2 ms a frame at 1440p. `0` turns it off.
- **Deferred lighting replaced** (14/12/2026): our own forms of `48e74d16cbfa45e3` (no sun; 100 VGPRs, was 201; about 1.4 ms faster in the prologue at 1440p) and `1cd9bc634417a981` (sun; 100 VGPRs, was 186).
- **Cloth lighting and shadow masks replaced** (15/12/2026): `21e71a8255a23fba`, `78a7a69c077ecfdc` (sheen; about 119 VGPRs, was 235/248) and the shadow masks `5cf00dc39042edaf`, `0a5ecfee6b79e13b` (structured exits; 128 and 119 VGPRs, was 256 and 203). About 1 ms faster in a shop at 1440p.
- **Plain legacy multiplies** (14/12/2026): `LARP_LEGACY_MUL_PLAIN` on by default (`0` keeps the console's
  0 x anything = 0). Mesh records' vertex shader loads only what the pixel program reads
  (`LARP_RECORDS_VS_BY_USE`, on). About 2.7 ms faster on the city cinematic at 1440p.
- **Fewer lane selects in translated programs** (14/12/2026): `LARP_TRIM_GUARDS` and `LARP_SAME_LOADS`,
  both on by default. Shadow masks and tiled lighting about 4.7 ms faster in the prologue at 1440p.
- **Exposure histogram replaced** (14/12/2026): our own form of `fd46520032208bed`, about 0.4 ms faster.
- **Shadow cascades translated, not replaced** (14/12/2026): the hand-ported replacement of
  `CS_ShadowRenderTiledCascades` (`191ecaed66eea3b1`, 165 VGPRs) is taken out; the translator's own
  form (71 VGPRs) runs instead. On an RX 5700 XT the pass goes from about 4.3 to 0.65 ms a frame
  (same save and route), with no visible difference in the sun's shadows.
- **Screen-probe light without ray tracing** (13/12/2026): on cards without ray queries the screen
  probe rays (`ActivateRays` through `RayMiss`, about 5.5 ms a frame on an RX 5700 XT) are left out.
  Our pass writes their filters' outputs instead: it places the extra probes, traces each probe's 64
  directions against the scene depth, takes last frame's lit colour where a ray hits, the sky in
  view where it leaves through an opening, and the probe's own mean of hits inside rooms (bit 3 of
  the scene stencil). The title's gathers, temporal filter and lighting use that light as their
  own. About 0.3 ms a frame; the probe chain goes from about 7.5 to 2.5 ms. The ambient fill no
  longer draws while it runs; its light levels still feed the holds. `LARP_SCREEN_PROBES=title`
  keeps the title's programs, `LARP_SCREEN_PROBES_TRACE=0` gives back the fill.
- **Light holds on cards without ray tracing** (13/12/2026): the particles' light volume is held at
  twice the light around it (it was the blue haze and floating specks in rooms) and missed
  reflections at the light around them (`LARP_HOLD_PARTICLES`, `LARP_HOLD_REFLECTIONS`).
- **Mesh records: corner weights and partial-sum clamps** (13/12/2026): plain records draws whose
  pixel shader reads barycentrics get them from the vertex shader instead of a geometry stage
  (`LARP_RECORDS_CORNER_WEIGHTS`, set by `play-rx5700xt.cmd`), and the clamps add a batch's costs
  in eight partial sums (`LARP_CLAMP_PARTIALS=0` for the old walk). About 1.2 ms a frame less on an
  RX 5700 XT.
- **Mesh batches set less** (13/12/2026): a batch's replay leaves out the root arguments and the
  pipeline the item before set the same (`LARP_MESH_SKIP_BINDS`), and a gathered execution no
  longer sets its pipelines before the replay does (`LARP_MESH_DEFER_PIPELINE`). Less of the
  recording threads' time.
- **Mesh records: less work for what is not drawn** (13/12/2026): the vertex shader drops a culled
  primitive before it reads its values, and the compute pass writes its index list only with
  `LARP_MESH_RECORDS_INDEXED=1`. A primitive's edge flags are left out of its vertex indices
  (`LARP_MESH_EDGE_FLAGS=0` for the old reading). Shaders are translated again once.
- **Mesh records batches** (12/12/2026): records are stored component-major; batched
  `ExecuteIndirect`s no longer set a root argument; viewport, scissor, blend, depth bounds and
  stencil changes no longer end a batch unless the value changes; direct mesh dispatches join the
  batch; the records buffer is split in two halves so only every other batch waits; and a batch's
  clamps run in one dispatch per argument buffer. Each part can be turned off (see
  `docs/environment-variables.md`).
- **Up to 128 mesh executions a batch** (12/12/2026), up from 32. In the city most batches ended
  only because they were full. The largest batch took 62 MB of its 128 MB half. About +1.5 to
  +2.5 fps in the heaviest scenes on an RX 5700 XT.
- **Fog local lights left out on cards without ray tracing** (12/12/2026): the fog's lamp glow
  cost about 4.3 ms a frame. `LARP_FOG_LOCAL_LIGHTS=1` keeps it.
- **Cheaper shader forms on AMD** (12/12/2026): a legacy multiply by a constant is one exact
  multiply-add, constants stay float constants, AMD's own max/min, fract and clamp, a sign test
  on raw offsets, no 2 GB offset clamp, and four-dword buffer loads. Shaders are translated again
  once.
- **Native half math** (12/12/2026): on cards with native 16-bit shader ops the console's
  16-bit float math runs as half math instead of f32 math plus a long rounding sequence. The
  face rig's matrix programs drop from about 30,000-58,000 card instructions to 1,500-2,600.
- **Half conversions by the card** (12/12/2026): a startup check runs the card's f32 to f16
  conversions on the edge cases, and native half math into the subnormal range, and compares
  them with the console's bits; only what matches is used. On AMD the plain round-to-nearest
  conversion rounds toward zero, so rounding to nearest is the card's toward-zero conversion
  rounded by its remainder (about 17 operations instead of 43). The main mesh pixel shader goes
  from 4,316 to 3,060 card instructions, the tree imposters from 4,222 to 3,005. Shaders are
  translated again once.
- `LARP_MESH_STEPS` now names what ended each mesh batch, and `LARP_CARD_TIMES` reports the most
  records-buffer bytes one batch took.

#### From larpcity/larp (picked, 12/12/2026)
- Loader: `monitorx`/`mwaitx` patched in place, `insertq` run natively (#5559, #5616, #4362), and
  the fence spin at `+0x4FB0AD0` waits on its address (#4477, #5602). Frame prep in the city went
  from 5.9 to 2.6 ms.
- GPU: redundant barriers merged, static root SRVs (#5497), allocators kept on their thread
  (#5573), and AMD root signatures (#5401). About +1 fps in heavy scenes. The pipeline cache is
  rebuilt once.
- Shader fixes: #2068, #3641, #2095, #4584, #4916, #5918, #3832, #1837. Every program is
  translated again once.

## [1.0.8-beta.3] - 2026-12-14

- New launcher: LumeGX Vista Community 3.1.0 by dgm21 (https://github.com/dgm21/LumeGX-Vista, GPL-3.0-or-later), with English, Spanish and Brazilian Portuguese, Community, Lab, Tools, backups and recovery. Credits in `apps/larp-launcher/CREDITS.md`.
- The launcher keeps HelixSR's Preset K "Get it" row and updates itself from this repository; launcher and engine releases are kept apart.
- A failed DirectStorage read names its file and calls a file that does not inflate damaged (LumeGX-RDNA1 #14).
- Interior lighting retuned within the daylight profile (local light grid, contact shadows, highlight reflection and glow, adaptive floor).
- Mesh batch replay reorganized (per-thread argument pool, captured compute roots); new experimental switches stay off by default: grouped draws, scalar clamp, texture submit drain, small-cull trial, Anti-Lag 2 alternation, submit gaps and thread CPU timings.
- See [installation and notes](docs/beta-1.0.8.md) in Portuguese and English.

## [1.0.8-beta.2] - 2026-12-13

- Defer pipeline installation for batched mesh records until replay. Add an independent Advanced toggle and invalidate the cached pipeline even when binding fails.
- Retain a pipeline and its root signature under one lock. Keep the existing memory pressure, mirror, ambient lighting and argument reuse fixes.
- Use the 16 GB reference profile on fresh installs. Keep existing settings on upgrade and offer the same profile in Quality. Prefer Balanced for RX 5000 at 1080p with HelixSR.
- See [installation, profile and limitations](docs/beta-1.0.8.md) in Portuguese and English.

## [1.0.8-beta.1] - 2026-12-13

- Reuse bounded per-thread mesh argument storage and skip unchanged bindings within a pass.
- Adapt ambient lighting and exposure in interiors on cards without ray queries.
- Report FPS, draws and frame costs over the entire reporting window.
- Add an optional four-core, 16 GB launcher profile and separate lighting and CPU controls.
- Allow a stable release to replace its corresponding beta without offering older builds.

[Instalação e opções da beta](docs/beta-1.0.8.md)

## [1.0.7] - 2026-12-11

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
- **A "Get it" button for Preset K in the LumeGX launcher** (13/12/2026): the launcher's HelixSR
  install builds the network only, so a PC that got DLSS from the launcher never had `bin\helixsr\k`
  and never saw the DLSS network choice. With HelixSR in place and Preset K not, Tools, Status has a
  row with its own button: it fetches HelixSR's release again and runs its setup with
  `--fg-only --preset-k` (Preset K alone, NVIDIA's DLL fetched, used once and deleted), checks
  `--status` for `k=1`, and puts `k` in place whole or not at all, keeping an earlier `helixsr.ini`.
  The Quality page says where to get it while it is missing.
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
  `larp.exe` in `target\release` it uses the layer's own folder (`%LOCALAPPDATA%\larp`: settings,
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
- **A failed DirectStorage read names its file, and a game file that does not inflate is called
  damaged** (11/12/2026, LumeGX-RDNA1 #14): a player's RX 5700 XT broke at `+0x4da6315` (`0x80000003`)
  47 minutes into a run, 70 ms after the run's only `dstorage: request failed: zlib` (`offset=18222034960`,
  `hr=0x8007000d`). The line said no file (`name=""` is the request's own name, which the title leaves
  empty). The block at that offset of a good `levels.rpf` inflates to exactly the 262,144 bytes asked, so
  the player's copy was damaged there. The title then fixed up the pointers of a resource built from the
  bytes that did not inflate, and its check (`+0x4da6315`: no chunk of the resource holds the pointer)
  broke. The line now has `file=` (the path the title opened, in lower case). When zlib data from a file
  does not inflate, or a file ends before the read, the line also says the file is most likely damaged
  or cut short and to check the game's files. BCPack's own errors say nothing more (they may be the
  decoder's). `docs/troubleshooting-and-crashes.md` has the offset, with a PowerShell check of that block.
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
