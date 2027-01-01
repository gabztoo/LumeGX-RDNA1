# Launcher: console and profile

The launcher's Quality settings are two separate choices. Neither changes the other, but on the cards under [RX 5000](#rx-5000).

- **Console** is how the game looks: Series S, Series X, or PS5 Pro.
- **Profile** is how fast it runs: Optimized, Balanced or High Quality. The launcher shows **Custom** when the current
  values match no profile and none of the player's own configs.

The code is `apps/larp-launcher/src/profiles.rs`. What a profile sets is in
`apps/larp-launcher/data/presets.json`.

## Console

PS5 Pro is the graphics preset of that name in the game's own files, run as a Series X (`larp.exe run --console
ps5-pro`). Some of its options are held at the Series X's values, in the game's `settings.ini`:

| Option | Value | When |
|---|---|---|
| `rt_local_shadows` | low | always: the lamps' ray-traced shadows are unfinished in this version of the game |
| `local_shadow_quality` | high | always |
| `bvh_quality` | high | on a card without ray queries |
| `rt_directional_shadows` | low | on a card without ray queries |
| `rt_lod_light_shadows` | off | on a card without ray queries |

The launcher records what it wrote in its own key `title_options`. Choosing another console sets those options, and no
others, back to `default`. An option changed in F10 since is the player's and is left alone.

## Profiles

| Setting | Optimized | Balanced | High Quality |
|---|---|---|---|
| Upscaler mode | Performance | Balanced | Quality |
| FSR version | newest | newest | newest |
| Sharpening | 0.4 | 0.2 | 0.2 |
| Frame-rate cap | 60 | 30 | 30 |
| Textures | 1 level down | full | full |
| Streaming budget | auto | auto | auto |
| World detail (LOD) | default | default | default |
| Draw distance | 90% | as set in the game | as set in the game |
| Pedestrians and traffic | 85% | as set in the game | as set in the game |
| Simple lighting | on | by the card | by the card |

A profile is not made light by emptying the world: on a card of 8 GB or more no profile and no limit sets the draw distance,
the pedestrians or the traffic below 85%. A test holds the tables to it.

"F10 menu setting" leaves F10's choice alone. Where the launcher itself had written another value, PLAY puts the game's
default back once.

Some values follow the PC, by one rule for all three profiles (`limits`; its numbers are the file's `card_limits`):

- **Upscaler:** DLSS on an NVIDIA card that has it, else the family already chosen if it still runs, else FSR, DLSS or
  XeSS, whichever is there first. The FSR version is set only with FSR. With no upscaler, the upscaler, its version and
  the sharpening are left as they are.
- **Textures** are never fuller than the card allows: one level down under 9 GB or when the memory is not known, two
  under 7 GB.
- **Under 5 GB of card memory**, less than the game needs: a draw distance of 40%, pedestrians and traffic at 25%, a
  frame-rate cap of 30, no frame generation and the upscaler's Ultra Performance mode, a third of each side of the
  picture.
- **On a screen of 2160 lines or more**, the upscaler is one mode lighter, but not below Performance.

There is no frame-rate cap for cards without mesh shaders (RX 5000 and older, GTX): it was taken out until there are safe
numbers for it.

World detail stays at default because an explicit `lod_scale` wins over the draw distance. Simple lighting is a flat
light in place of the game's ray-traced one, on every card; it is written to the game's `settings.ini` (`lighting`), where the
`F10` menu's **Lighting** row changes it too, for the next start. The profiles without it leave the light to the card: with 6 GB or
less it is the simple one until it is switched off here or in F10.

### RX 5000

On an RX 5500, 5600 or 5700 with 5 GB or more the profiles set the graphics backend, the console and the output too
(the file's `cards`), and what the table says in place of the values above:

| Card | Setting | Optimized | Balanced | High Quality |
|---|---|---|---|---|
| all | Graphics backend | Vulkan | Vulkan | Vulkan |
| 7 GB or more | Console | Series S | Series X | Series X |
| | Drawn and put out | 720p to 1080p | 864p to 1440p | 960p to 1440p |
| | Frame-rate cap | 60 | 60 | 30 |
| | Draw distance | 90% | 90% | as set in the game |
| | Pedestrians and traffic | 85% | 85% | as set in the game |
| 5 to under 7 GB | Console | Series S | Series S | Series S |
| | Drawn and put out | 720p to 1080p | 864p to 1080p | 960p to 1440p |

On a screen with fewer lines than that output, the output is the largest that fits the screen and the percentage grows, so that as many
lines are drawn. A larger screen changes nothing. Under 5 GB, or where the memory is not known, they are the profiles of every card.

Nothing else is touched: frame generation (but on a card under 5 GB), resolution, window mode, language, folders and key bindings stay. An existing
install keeps its values until a profile is chosen.

## Defaults

A new install, the launcher's **Default options** and **Restore built-in defaults** in the `F10` menu give the same
values (`play::fresh`). On a card of 7 GB or more, or one whose memory is not known, that is the 16 GB profile, with
DLSS Balanced where DLSS runs, else FSR Balanced. On a card under 7 GB it is that with what its memory holds every choice
to. No profile is applied by itself, on a new install or an update.

| Setting | 7 GB or more, or not known | 5 to under 7 GB | under 5 GB |
|---|---|---|---|
| Upscaler mode | Balanced | Performance | Ultra Performance |
| Textures | 1 level down | 2 levels down | 2 levels down |
| World detail (LOD) | 0.5 | 0.5 | default |
| Draw distance | the game's own | the game's own | 40% |
| Pedestrians and traffic | the game's own | the game's own | 25% |

The rest is the same on all: Series S, FSR 3.1, 30 FPS, borderless, no frame generation, the automatic streaming budget. The
memory is that of the card with the most of it, as Windows lists it. An existing `launcher.ini` is not changed by any
of this. A reset keeps the game folder, the language and the keys.

## The presets' and the ratings' files

What each preset sets, and what a card with less memory takes off it, is in `apps/larp-launcher/data/presets.json`. The
ratings of PC parts are in `system-ratings.json` beside it. The launcher has three copies of each (`shared.rs`):

1. The one built in, for when there is no other.
2. `LumeVista.presets.json` and `LumeVista.ratings.json` beside the launcher, which go before it. They are written when
   they are missing, or older than the ones built in and not changed. An update leaves them alone.
3. The one on `main` of this repository, looked at with the check for updates, at most once a day. When its `revision` is
   higher it is written over the local one, and counts from the next start on. A local file that was changed is left
   alone, whatever its revision: the last line of those the launcher wrote tells. Delete the file for the official one.

The lines at the top that begin with `#` are for people: in `presets.json` they list every setting a preset can have and its
values. Those are the settings a player's own config holds; folders, keys, language, logs and the command line are in none.

To change one: edit it, raise `revision` by one, set `updated` to the day and run the launcher's tests. A file with a
name or a value the launcher does not know is not used at all. A player's own settings never change by it: a preset is
applied by a click alone.

## Best fit

The best fit is an estimate, not a promise. It is shown with its reason and applied only when asked.

- The card, the processor and the memory are rated by `apps/larp-launcher/data/system-ratings.json`
  (`ratings.rs`). The first row that matches is used. The file holds data alone. A new version of the file is copied
  over the old one and the tests run.
- The lowest rating of the parts that have one gives the profile, by the file's `recommend`: Good is High Quality, Okay is
  Balanced, anything lower is Optimized (`best_fit`, the one rule for the presets' list and the PC check).
- The launcher recommends High Quality only when the card has at least 10 GB of VRAM after rounding. An 8 GB RX 5700 XT
  can rate Good and still get Balanced. A lower CPU or memory rating can bring the recommendation down to Optimized.
- A card without a rating gets Balanced, unless another part is rated lower than Okay. It never gets High Quality.
- A card the game does not start on has no rating and no best fit.
- Beside it, where the profile does not set the console itself, the Series X console is suggested with High Quality on a card of 15 GB or more, else Series S. PS5 Pro is a matter
  of taste and never suggested.

## Own configs and history

The code is `apps/larp-launcher/src/configs.rs`. Both files are beside `launcher.ini`; updates leave them alone.

- `LumeVista.configs`: the player's named configs (30 at most, names of 32 letters) what was applied last, and for `about.txt` in an upload of
  the logs the first preset applied and whether the settings are from before an update. A config
  holds the settings of `KEYS`: the ones for how the game looks and runs. Language, folders, keys and the pad are in none.
- `LumeVista.history`: the last 25 states of those settings with the change that led to each. Going back to one adds no
  line, and what came after it can still be gone to. The settings before a profile or a config are always among them.

## Streaming budget

2500 MB is the lowest budget on a card of 5 GB or more, or one whose memory is not known (`play::budget_floor`). With
2000 the game's loads were refused for up to 36 seconds, and models and menus were missing. The list offers 2000 MB only
on a card under 5 GB, and so does the `F10` menu's. On the others a lower saved budget is shown as automatic, and PLAY sends `auto`; the same number
saved by the `F10` menu, which would go before `auto`, is taken out of `menu_style.ini` at PLAY. `play.log` says so
once. `larp.exe` has no such floor: `--stream-budget` takes any number.

## Credits

- Darner (GPL-3.0): Ultra Performance for cards under 5 GB, after its players' reports.
- AURIX RX (GPL-3.0): the card memory limits for textures, the world of cards under 5 GB, and Performance
  with 0.4 sharpening.
- PengVIn (GPL-3.0), after Hufflez's Linux build: where the game chooses the PS5 Pro preset, and the console values
  compared with.
