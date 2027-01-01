# RDNative Graphics API (experimental)

RDNative takes the place of AMD's Direct3D driver, for this game only, on RX 5000 (RDNA 1) cards. Nothing is installed in
Windows, and no other program sees it.

**It is not part of LumeGX.** It is a separate closed-source program by SonicRaT with a licence of its own, and it is not in
LumeGX's ZIP. The launcher downloads it from [its release page](https://github.com/SonicRaT/RDNative/releases) when you ask
for it. Its author permits this to the launcher of LumeGX's official releases, not to forks or bundles.

## Before you turn it on

- It is experimental and was tried only on the RX 5700 XT with 8 GB. On other cards than the RX 5000 the launcher does not show it.
- The graphics card can be lost: the screen goes black, the game closes, and the PC then needs a restart. Save your work in
  other programs first.
- The first start takes minutes, 6 or more, while it makes its shaders.
- More frames per second are not promised. There is no HDR, and Intel XeSS frame generation is off with it.

## Get it, turn it on

1. Launcher > **Tools** > **RDNative Graphics API (experimental)** > **Get it** (about 12 MB). The launcher compares the download with
   the SHA-256 of its release. The files are not signed.
2. Read the question that follows and answer **Yes**. The launcher checks your PC (up to 40 seconds) and says whether it can be used.
3. Press **PLAY**. The check runs again before every start.

It needs version 0.9.11 or later. A newer version is only named on the page; **Update to ...** fetches it.

## Turn it off, remove it

- **Off:** the same switch. The next start runs on AMD's driver. After a crash with it, the launcher's message has a button for that too.
- **After a lost graphics card** it is off by itself. Restart the PC (Restart, not Shut down) before you play again.
- **After two failed starts in a row** (the graphics card lost, or the game ended within its first minute, also when you close it
  by force) it turns itself off too. Turning it on again clears the count and checks the PC anew.
- **Remove** deletes its files, settings, logs and shaders, also those in `%LOCALAPPDATA%\RDNative` and `%ProgramData%\RDNative\cache`.

Its three DLLs lie beside `larp.exe` only while its check or the game runs. If a `d3d12.dll`, `dxgi.dll` or `d3d11.dll` of
another program (ReShade, OptiScaler) or a mod loader's `xinput1_4.dll` is there, RDNative is not used, and the file is left alone.

## Its logs

After a session with it, its own logs go into the same zip as LumeGX's, under the same answer about sending logs and with your
Windows user and computer names removed: its log, what it noted of a lost graphics card, and the log of its check. They hold
its version, the ids of the graphics card, AMD's driver version, results, times and memory addresses. Its settings file
(`state.ini`) is not taken.
