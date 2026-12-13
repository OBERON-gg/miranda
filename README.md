<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/miranda-banner-dark.png">
  <img alt="Miranda" src="docs/images/miranda-banner-light.png" width="600">
</picture>

**Runs an Xbox Series title natively on Windows, from files you supply.**<br>
Tuned for NVIDIA RTX cards.

[![Latest release](https://img.shields.io/github/v/release/OBERON-gg/miranda?style=flat-square&label=release&color=2f81f7)](https://github.com/OBERON-gg/miranda/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/OBERON-gg/miranda/total?style=flat-square&color=2f81f7)](https://github.com/OBERON-gg/miranda/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/OBERON-gg/miranda/ci.yml?branch=main&style=flat-square&label=CI)](https://github.com/OBERON-gg/miranda/actions/workflows/ci.yml)
[![Discord](https://img.shields.io/badge/Discord-join-5865F2?style=flat-square&logo=discord&logoColor=white)](https://discord.gg/PAx54BuRSd)
[![License: GPL-3.0](https://img.shields.io/badge/license-GPL--3.0-555?style=flat-square)](LICENSE)
<br>
![Windows 10 / 11](https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4?style=flat-square&logo=windows&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-000?style=flat-square&logo=rust&logoColor=white)
![Direct3D 12](https://img.shields.io/badge/Direct3D-12-76B900?style=flat-square)

[Quick start](#quick-start) · [In the game](#in-the-game) · [Frame generation](#frame-generation) · [Known problems](#known-problems) · [Build it yourself](#building-it-yourself) · [Docs](#docs)

</div>

Ask questions and report problems on [Discord](https://discord.gg/PAx54BuRSd).

> **This repository contains no game files, code or assets.** You need your
> own legally obtained copy of the title. It is not affiliated with or endorsed
> by the title's developer or publisher, nor by NVIDIA. See
> [docs/asset-policy.md](docs/asset-policy.md).

## Current status

**Status as of 2026-12-13, 04:02 UTC.** Fewer stutters when driving into new places: about
1,800 pipelines that use static samplers were made again in every run, and frames
waiting for them were three quarters of the stalled time (103 of 128 frames over
100 ms). Those whose samplers are made first in a fixed order are now kept in the
pipeline library (`MIRANDA_LIBRARY_STATIC_SAMPLERS=0`: not). In one measured run
after the library was filled, 74 were made instead of about 1,800, frames over
100 ms fell from 40 to 6 a minute (stalled time from 15 to 2.5 s a minute), and
the game rendered about 21 frames a second with frame generation instead of 16;
the route was not the same, so the numbers are rough. The picture looked right in
both runs. Some stalls remain (a few of about 900 ms on our submitting thread).

Status as of 2026-12-13, 02:52 UTC. The white 8x8 blocks on car windscreens (NVIDIA) are
gone: the game marks some textures "contents don't matter" (a discard) and then writes
only part of them, and the console's reads of the rest see zero while ours kept old
texels. Those textures are now set to zero at the discard (`MIRANDA_DISCARD_ZERO=0`:
not). In two runs the blocks were gone and nothing else looked different; the frame
rate was the same or higher (not a controlled A/B). Stutters and late textures when
entering new areas remain.

Status as of 2026-12-10, 20:46 UTC. The game's insertq/extrq instructions,
which this CPU lacks, now run as native code after their first fault: about 1,750
exceptions a second fell to 0-1 in three runs, with no crash (`MIRANDA_PATCH_INSERTQ=0`
emulates them as before). With frame generation made ready the swap chain has 3
buffers instead of 2; it felt smoother at 2x in two runs, but this was not measured
(`MIRANDA_SL_BUFFERS=2` sets it back). The display and the PC stay awake while the
game runs (`MIRANDA_KEEP_AWAKE=0`: not). New, off by default: `MIRANDA_AUDIO_PRIORITY=1`
(the audio decoder thread in the system's "Pro Audio" class), `MIRANDA_FG_CAMERA=1`
(frame generation gets the game's own camera instead of a still one; it reads right,
but a benefit is not shown yet), and `MIRANDA_UI_MOUSE=1` (the mouse is let go in
the map, pause menu and phone, clicks confirm and go back, the wheel zooms the map;
the highlight does not follow the cursor yet). Stutters and late textures when
entering new areas remain.

Status as of 2026-12-09, 02:55 UTC: Fewer stutters: the frames over 50 ms fell from
about 5 % to under 1 % in two benches of three runs each way (the slowest 5 % of
frames about 5 ms faster; the middle frame time did not change, about 39 ms). The
layer checks some of the game's textures for changes every eighth frame, and about
60 % of the bytes checked were checked in the same frame of the eight; the checks
are now spread over all eight. `MIRANDA_TURN_SPREAD=0` puts them back as before.

Status as of 2026-12-07, 04:00 UTC: Mouse and keyboard can drive: in the
driver's seat of a car, a bike or a boat, W and S accelerate and brake, A and D
steer, E sounds the horn, Space is the handbrake and Ctrl ducks; on foot the keys
stay as they were, and F5 turns the driving keys off or on if the seat is read
wrong. The seat is read from the game's memory (checked for a car and a bike, no
failed reads). New default keys: R punches and Ctrl crouches.

Status as of 2026-12-07, 03:00 UTC: The project is Miranda everywhere now:
`miranda.exe`, `MIRANDA_` switches and the `%LOCALAPPDATA%\miranda` folder. The
first start moves your old folder there (saves, settings, key bindings and
caches); if a file in it is in use, a dialog lets you try again, copy it or stop.
Old switch names still work for now. In one played run after updating, shaders
were translated again for about 2 minutes (stutter), then frame time was as
before.

Tested on an Intel Core i9-13900K, an RTX 5090 32 GB (driver 621.24), 32 GB of
DDR5 and Windows 11. The full history of these notes is in the git log of this
file.

## Quick start

1. Download `miranda.exe` from the
   [latest release](https://github.com/OBERON-gg/miranda/releases/latest).
2. Put it into the folder of **your own dump** of the title's Xbox Series
   build, next to the title's main executable.
3. Double-click it. Windows may say the publisher is unknown (the file is not
   signed). Before you choose "More info", then "Run anyway", check that the
   file's SHA-256 is the one on the release page:
   `(Get-FileHash .\miranda.exe -Algorithm SHA256).Hash.ToLower()`. If it is
   different, don't run the file. A match shows that it is the published file,
   not that it is safe. Don't run it as administrator, and don't turn off your
   antivirus for it.

What to expect:

- The first start asks once whether to download NVIDIA's DLSS and frame
  generation files (about 70 MB) from NVIDIA's own GitHub. They are NVIDIA's
  and are not part of this program; say no and the game still runs, with its
  own upscaling and no frame generation.
- **The first start of each new version restarts by itself once.** A new
  `miranda.exe` runs at about 14 fps on its first start, and normally from then
  on. So the first start plays about 20 seconds, says so at the top of the
  picture, and starts the game again.
- Settings, saves, caches, logs and the downloaded files are kept under
  `%LOCALAPPDATA%\miranda` (set `MIRANDA_HOME` to move them).
- The program was called `victory.exe` before the rename (December 2026). The first start of
  `miranda.exe` moves your old folder to the new name, and the old switch
  names still work for now; see
  [troubleshooting](docs/troubleshooting.md#the-program-was-called-victoryexe).

On Windows 10, with a full C: drive, or if loading a scene closes the game, see
[docs/troubleshooting.md](docs/troubleshooting.md).

### Requirements

- Windows 10 or 11 (x64), a CPU with AVX2, 32 GB of RAM or more and an SSD.
- An NVIDIA GeForce RTX card with a recent driver. Other cards run without
  DLSS, on the Series S profile only, and are not tested here.
- For frame generation: hardware-accelerated GPU scheduling on. See
  [Frame generation](#frame-generation) for which cards get which.

## In the game

- **F1** brings up the settings menu (arrow keys pick and change, Enter does
  it): DLSS, frame generation, frame rate cap, key bindings and more.
- **F3** shows the stats panel (frame rate, frame generation, draws, GPU and
  memory numbers).

### Mouse and keyboard

Turn on MOUSE AND KEYBOARD in F1. The default keys are written to
`%LOCALAPPDATA%\miranda\bindings.ini` at the first start with it on; delete
that file to get the defaults again, or rebind in F1 > KEY BINDINGS.
"Checked" means tried in the game:

| Key | Does | |
|---|---|---|
| W A S D | move | checked |
| Mouse | camera | checked |
| Space | jump (Enter selects in menus) | checked |
| Shift | run with one tap, sprint by tapping on | checked |
| Left / right mouse button | fire with a weapon (unarmed, it grapples: checked) / aim | fire not checked |
| Tab (held) | weapon wheel; Q turns its pages | checked |
| Middle mouse button | focus (both stick clicks) | checked |
| M (or V) | map | checked |
| Esc (or P) | pause; Backspace also unpauses | checked |
| Up arrow | phone | checked |
| R (or G) | punch | checked |
| Ctrl | crouch, or duck in a vehicle (Backspace: back in menus and unpause) | checked |
| F | enter or leave a vehicle | checked |
| C | look behind | not checked |
| Down / Z, Left, Right / E | the other D-pad directions | not checked |

In the driver's seat of a car, a bike or a boat the keys change (the "driving
layout"; it needs the game's seat to be read, which only a known build of the
game allows). On foot, in an aircraft and as a passenger the keys above stay.

| Key, driving | Does | |
|---|---|---|
| W / S | accelerate / brake and reverse (the triggers, fully) | checked |
| A D | steer | checked |
| E | horn (left stick click) | checked |
| Space | handbrake (A; RB plays a gesture) | checked |
| Shift | does nothing (no run, so no horn) | |
| Ctrl | duck | checked |
| F | leave the vehicle | checked |
| F5 | turns the driving layout off, or on again, while in a driver's seat; it goes back to automatic when the seat changes | checked |

Checked in the game in a car (the keys) and a car and a bike (the seat read); a
boat, other vehicles and passenger seats were not seen yet. The mouse, the camera and
the other keys stay as above. The keys are the `DriveAccelerate`, `DriveBrake`,
`Horn`, `Handbrake` and `DriveToggle` lines of `bindings.ini` (also in F1 > KEY
BINDINGS); a file without them uses W, S, E, Space and F5.

- Button prompts show the bound keys as key caps in place of the gamepad
  pictures. They are drawn at the start, so a key bound while playing shows
  after a restart; animated hold prompts keep their gamepad pictures.
  `MIRANDA_PROMPTS=gamepad` keeps the gamepad pictures.
- Known limit: in a vehicle the prompts show the on-foot keys. Three of them
  differ while driving: accelerate shows the left mouse button (drive: W),
  brake the right mouse button (S) and the horn Shift (E); leave (F),
  handbrake (Space) and duck (Ctrl) are the same keys. The game loads its
  button pictures when it starts and when the pause menu opens, not on getting
  into a vehicle (checked in the game), so they can't follow the seat.
- The mouse is let go while the game is paused or before a player exists, so
  the window's X and other windows can be reached, and taken back when play
  goes on.
- While the game runs, Windows' Sticky Keys, Toggle Keys and Filter Keys
  shortcuts are off; they come back as the game ends.

## Frame generation

| Your card | Frame generation | Limits |
| --- | --- | --- |
| GeForce RTX 40 and RTX 50 | **DLSS frame generation** | 2x on RTX 40; more than 2x (up to 6x) needs an RTX 50 |
| GeForce RTX 20 and RTX 30 | **AMD FSR 3 frame generation**, or DLSS multi frame generation through the third-party [MFG Unlocker](docs/frame-generation.md#rtx-20-and-30-dlss-multi-frame-generation-through-the-mfg-unlocker) mod | FSR 3: **2x at most**. The mod is not made or supported by NVIDIA or by Miranda, and is off by default. DLSS upscaling works on these cards either way |
| Other cards (no DLSS) | **AMD FSR 3 frame generation** | **2x at most, Series S profile only**. Not tested here |

- **At every start the game tells you** which one your card runs, and why
  not if it can't, at the top of the picture for the first 30 seconds (and
  in the console window).
- **F1 menu, FRAME GEN TYPE**: AUTO (DLSS where the card has it, else FSR 3),
  DLSS, or FSR 3. FRAME GENERATION switches it off or on.
- FSR 3 needs AMD's DLLs (about 30 MB). The first start that needs them asks
  once whether to download them from AMD's own GitHub. Details, and the MFG
  Unlocker: [docs/frame-generation.md](docs/frame-generation.md).

## Known problems

- **No ray tracing.** The title's own is off (`MIRANDA_BVH_BUILDER=1`, or the
  menu's RAY TRACING, turns it on: slow and with a broken picture on this
  base). An estimate stands in for indirect light and reflections.
- **Frame generation needs room in the card's memory.** The layer fills the
  card with textures up to its budget; with frame generation on from the start
  the launcher holds a fifth of the budget back (a little less while it is only
  ready), so a few more textures can come late. Switched on from the menu on a
  full 12 GB card it can still say that memory is past the budget; it then
  runs, perhaps unevenly.
- **Frames are only generated while the game's window has the focus**, and
  about a second passes after a change before they come.
- **The first run of every new build stutters** while the driver compiles
  pipelines.
- "SAVE AND RESTART NOW" can leave the old game's process behind without a
  window; it goes when the PC restarts.
- The heat-haze pass is left out, and cutscenes have hitches.

Open faults, causes not known:

- Painted walls in an indoor scene show as green, black, or with wrong
  blocks in some runs. In one recorded frame, 5 of the wall textures on the
  card had wrong contents.
- Square tiles on objects seen through window glass, and white blocks on
  clothing, were seen in earlier runs. The current launcher defaults
  (`MIRANDA_ALIAS_TARGETS=0`, `MIRANDA_PARTIAL_WRITTEN=1`) did not show them
  in one run each.
- Colored dots on skin were seen once. They went away without a change.

## Building it yourself

You need the [requirements](#requirements) above, plus
[Rust](https://rustup.rs) (the toolchain is pinned) and the
[Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/)
with "Desktop development with C++". Then in PowerShell:

```powershell
git clone https://github.com/OBERON-gg/miranda
cd miranda
.\Get-NVIDIA-DLSS.cmd      # once: NVIDIA's DLSS and frame generation files, about 70 MB
powershell -ExecutionPolicy Bypass -File scripts\play-nvidia.ps1 -Exe 'D:\Games\MyDump\<main executable>.exe'
```

Put the path to **your** main executable in the last line. The first start
builds the layer, which takes a few minutes.

`Get-NVIDIA-DLSS.cmd` gets NVIDIA's files from
[NVIDIA-RTX/Streamline](https://github.com/NVIDIA-RTX/Streamline) into
`nvidia-sdk\` (git-ignored). They are NVIDIA's, under NVIDIA's licences, which
are saved beside them; this repository does not carry them and may not.
`MIRANDA_STREAMLINE_DIR` names another folder if you have the Streamline SDK
already. `miranda.toml` (copied from `miranda.example.toml`) is optional for
playing; the shader, translate, census and replay tools take the game folder
from it when no path is given.

`scripts\play-nvidia.ps1`'s options:

| Option | What |
|---|---|
| *(none)* | Series X profile, 2560x1440, DLSS Quality, no frame rate cap, frame generation ready but off |
| `-FrameGen`, `-FrameGenX 4` | frame generation on from the start, 2 to 6 frames shown for each one rendered |
| `-Dlss off` / `dlaa` / `balanced` / `performance` | the title's own upscaling, or another DLSS mode |
| `-Fps 60` | a frame rate cap (30 is the title's own) |
| `-SeriesS` | the Series S profile: 1280x720 inside, faster, softer |
| `-Res 1080to1440` / `4k` | scene at 1080p upscaled by the title / the stock 3840x2160 output |
| `-FrameGenReady` | frame generation ready but off, so F1 can switch it while playing; costs some frame rate |
| `-FgType auto` / `dlss` / `fsr` | which frame generation; FSR 3's DLLs come from `Get-AMD-FSR.cmd` |
| `-Build diag` | the diagnostics build (slower; captures, timelines, recording time in the F3 panel) |
| `-More @{MIRANDA_X='1'}` | add or override any switch |

- What the F1 menu saved (`miranda-settings.txt`) goes over these at every
  start; delete that file to go back to them.
- On CPUs with 16 or more logical processors the launcher sets larger worker
  pools than `miranda.exe` does (`MIRANDA_THIN_THREADS=12`,
  `MIRANDA_UNDER_THREADS=8`, `MIRANDA_LAND_THREADS=6`, and 8 from 24), and
  keeps fills in order on the card (`MIRANDA_PLACED_ORDER=1`).
- Full screen: start the game, then run `.\scripts\fullscreen.ps1` in another
  window.
- Logs go to `%LOCALAPPDATA%\miranda\logs`, saves to
  `%LOCALAPPDATA%\miranda\data`.

## Docs

- [docs/architecture.md](docs/architecture.md): the layer's parts.
- [docs/findings.md](docs/findings.md): measurements behind the choices.
- [docs/dlss.md](docs/dlss.md): DLSS and DLSS frame generation.
- [docs/frame-generation.md](docs/frame-generation.md): FSR 3 and the MFG
  Unlocker.
- [docs/troubleshooting.md](docs/troubleshooting.md) and
  [docs/windows-memory.md](docs/windows-memory.md): when it doesn't start or
  closes.
- [docs/debugging.md](docs/debugging.md): the diagnostics build and its
  switches; [docs/replay.md](docs/replay.md): frame recording.
- [docs/linux-proton.md](docs/linux-proton.md): building on Linux and first
  runs under Proton (experimental).
- [docs/fork-ray-tracing.md](docs/fork-ray-tracing.md): the title's ray tracing
  and the light estimate.
- [docs/asset-policy.md](docs/asset-policy.md): what may and may not be in this
  repository.

## Credits

Miranda is built on the work of other open-source contributors. The git
history of this repository keeps their commits.

- NVIDIA Streamline, DLSS and Reflex are NVIDIA's; they are loaded at run time
  from a folder you supply.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE); the one file
that is not covered is named in [docs/asset-policy.md](docs/asset-policy.md).
