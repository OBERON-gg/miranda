# Miranda

Miranda is based on
[VIctory on NVIDIA](https://github.com/trustno1-coder/VIctory-NVIDIA) by
[trustno1-coder](https://github.com/trustno1-coder), with its history kept.

**Discord: [discord.gg/PAx54BuRSd](https://discord.gg/PAx54BuRSd)**. Ask
questions and report problems there.

## Current status

### 2026-11-28, 16:10 CST

**Upstream merged: 262 commits of VIctory-NVIDIA.** Among them: bakes no longer
sample textures before their uploads when lists are translated out of order
(#620), small textures no longer blank their neighbours (#1264), and a DXIL
optimizer for the translated shaders. Two upstream fixes that are not merged
upstream yet came with it: known compute kernels that the stricter shader
analysis refused on NVIDIA (water, vegetation, decals) translate again
(#1450), and trees and bushes no longer vanish at a distance (#1571). Where
upstream had fixed what Miranda had fixed too (the cell block's 12 ms wait,
the speckled skin), upstream's version is kept.

**Performance**, opening cutscene, Series X profile, 2560x1440, DLSS Quality,
frame generation off, at 5,000-8,000 draws a frame:

| | Before the merge | Merged (first run) |
|---|---|---|
| GPU time per frame in the game's lists | 26.3 ms | 22.5 ms |
| Submissions held back (the old 12 ms wait) | 0.10 a frame | none in the whole run |
| Frame rate | 27.1 fps | 27.1 fps |

The picture is right in both test runs: skin, faces, wall paint. The frame
rate is unchanged because the CPU thread that submits each frame (about 32 ms)
sets the pace, not the GPU. A second run with #1571 measured more GPU time in
the same range; whether that is the trees now drawn or just a different
moment of the scene is being checked at one fixed spot.

**Colour faults:** decals sometimes drawn black where white paint belongs
(about 3 of 4 release runs before the merge); none in the two runs since.
A new check (`VICTORY_STALE_CHECK`, on by default) logs textures whose GPU copy
lags the game's memory.

### 2026-11-28, 15:05 CST

**A quarter less GPU time in the heaviest scene: more of the game's memory now
lives in VRAM.** The game keeps vertices, indices and shader constants in one
big memory pool (about 3.7 GB in the cell block). The layer copied only the
first 1 GB of it into VRAM, so the GPU read the other 2.6 GB from PC memory over
PCIe on every draw. On cards with 24 GB or more, the layer now copies up to
4 GB (13% of the card's memory budget; smaller cards keep the old rule).
`VICTORY_CARD_WINDOWS_MB` still sets it by hand.

**Performance**, same spot in the cell block (about 10,000 draws a frame),
Series X profile, 2560x1440, DLSS Quality, frame generation off, one minute
each:

| Cell block | Before (1 GB) | Now (4 GB) |
|---|---|---|
| GPU time per frame in the game's lists | 34.1 ms | 25.5 ms |
| Frame rate | 23.9 fps | 24.2 fps |

The picture is unchanged. The frame rate barely moved because the GPU is no
longer the limit there: the CPU thread that prepares and submits each frame
now sets the pace (about 32 ms a frame). Most of its time goes to checking
about 10,000 memory ranges a frame for changes, and 9 in 10 of those checks
find nothing. Next: skip checks of ranges already brought up to date in the
same submission, and try a faster memory allocator and link-time optimisation.

**Colour banding** (posterised shirts, faces and light glows): still open.
Measured so far, the game's colour grading output, its dither noise and the
final 8-bit image are all correct where checked; next is a check at the exact
spot where the bands show.

> **Reporting a problem?** Post it on the
> [Miranda Discord](https://discord.gg/PAx54BuRSd) and attach **both** logs
> from the run that went wrong. Without them we can only guess. Paste
> `%LOCALAPPDATA%` into the address bar of File Explorer to get there.
>
> 1. **The play log**, in `%LOCALAPPDATA%\victory\logs\`: the newest
>    `victory-nvidia-play-<date>-<time>-<number>.log` (from `victory.exe`) or
>    `victory-nvidia-<date>-<time>.log` (from the script launcher). The window
>    shows its path at the start, on the line `Log: ...`.
> 2. **The crash log**: `%LOCALAPPDATA%\VIctory\data\7952987A\crashes.log`, and,
>    if there is one from that run, the newest `victory-<date>-<time>-<number>.crash.log`
>    in `%LOCALAPPDATA%\VIctory\data\7952987A\temp\`.
>
> Also say which GPU, Windows version (10 or 11) and release you used.
>
> **Labels.** Please label your issue or pull request so it reaches the right
> list. If GitHub doesn't let you set labels, put the label in your title instead,
> for example `[crash] Stops after the first cutscene`: a bot turns the
> tags into labels and takes them out of the title.
>
> - **What it is:** `bug`, `crash`, `performance`, `enhancement`, `question`,
>   `documentation` or `report` (a test report or results, nothing to fix).
> - **Where it shows:** `rendering`, `lighting`, `shaders`, `dlss`,
>   `frame-generation`, `memory`, `startup`, `audio`, `input` or `cutscene`.
> - **Your setup:** `NVIDIA`, `AMD` or `INTEL`, plus `RAYTRACING` if ray tracing
>   was on, `series-s` for the Series S profile and `linux-proton` on Linux.
>
> **Opening a pull request?** Label it with what it does: `pr-fix`,
> `pr-feature`, `pr-performance`, `pr-diagnostics`, `pr-refactor`, `pr-docs` or
> `pr-tests`. Add the area labels above too, and link the issue it fixes
> (`Fixes #123`). Say how you tested it: your GPU, and what you saw before and
> after.
>
> **Before you start on a fix,** search the open pull requests (and #1138) for
> the issue number and the files you plan to change, and comment `/claim` on the
> issue so others know you're on it. Opening a draft pull request early works too.

## This PC

This copy is built and played on:

| | |
| --- | --- |
| CPU | Intel Core i9-13900K (24 cores, 32 threads) |
| GPU | **NVIDIA GeForce RTX 5090 32 GB**, driver 621.24 |
| RAM | 32 GB DDR5 (2 x 16 GB) at 6600 MT/s |
| OS | Windows 11 Pro, build 26300 |

On 2026-11-28, with the Series X profile at 2560x1440 and DLSS Quality, it rendered
about 25-27 frames a second in play without frame generation. DLSS frame
generation at 2x loaded and ran on top of that. The latest numbers and findings
on this PC are under [Current status](#current-status), at the top.

## Frame generation: what your card supports

| Your card | Frame generation | Limits |
| --- | --- | --- |
| GeForce RTX 40 and RTX 50 | **DLSS frame generation** | 2x on RTX 40; more than 2x (up to 6x) needs an RTX 50 |
| GeForce RTX 20 and RTX 30 | **AMD FSR 3 frame generation**, or **DLSS multi frame generation (MFG) through the [MFG Unlocker](https://github.com/dashdogy/MFG-Unlocker) mod** (F1, MFG UNLOCKER; see [below](#mfg-unlocker)) | FSR 3: **2x at most**. MFG Unlocker: a third-party mod, not made or supported by NVIDIA or by Miranda; NVIDIA itself offers DLSS frame generation only on RTX 40 and later. DLSS upscaling works on these cards either way, so the Series X profile is fine |
| Other cards (no DLSS) | **AMD FSR 3 frame generation** | **2x at most, Series S profile only** (F1 menu, CONSOLE): without DLSS the game's own upscaler, which FSR 3 needs, only takes the Series S sizes. Not tested here |

- **At every start the game tells you** which one your card runs, and why
  not if it can't, at the top of the picture for the first 30 seconds (and
  in the console window).
- **F1 menu, FRAME GEN TYPE**: AUTO (DLSS where the card has it, else FSR 3),
  DLSS, or FSR 3 (also on an RTX 40/50, if you prefer it). FRAME GENERATION
  switches it off or on.
- FSR 3 needs AMD's FidelityFX DLLs (`amd_fidelityfx_loader_dx12.dll` and
  `amd_fidelityfx_framegeneration_dx12.dll`, about 30 MB). They are AMD's and
  not part of this program. On a card without DLSS frame generation (or with
  FSR 3 chosen in F1) the first start of `victory.exe` asks once whether to
  download them from AMD's own GitHub (the FidelityFX SDK);
  `victory.exe get-fsr` does it later, and `Get-AMD-FSR.cmd` does it for the
  script launcher. Each file is checked against the copy Miranda is tested
  with, and only loaded with AMD's valid signature. A `fidelityfx` folder next
  to `victory.exe`, or `VICTORY_FIDELITYFX_DIR`, works too.

## Quick start: how to run it

**The easy way: one file, nothing to build**

1. Download `victory.exe` from the
   [latest release](https://github.com/OBERON-gg/miranda/releases/latest).
2. Put it into the folder of **your own dump** of the title's Xbox Series
   build v1.0.2.1, next to `game_scarlett_master.exe`.
3. Double-click it. Windows may say the publisher is unknown (the file is not
   signed): "More info", then "Run anyway".

- The first start asks once whether to download NVIDIA's DLSS and frame
  generation files (about 70 MB) from NVIDIA's own GitHub. They are NVIDIA's
  and are not part of this program; say no and the game still runs, with its
  own upscaling and no frame generation.
- Settings, saves, caches, logs and NVIDIA's and AMD's files are kept under
  `%LOCALAPPDATA%\victory`. The one exception is on Windows 10. Its own Direct3D 12
  stops at shader model 6.5, and the game's translated shaders need 6.6. Without
  6.6 the game shows a black screen and closes within seconds. So the first start
  there offers to fetch Microsoft's newer Direct3D 12 runtime (the D3D12 Agility
  SDK, `D3D12Core.dll`, about 22 MB from nuget.org). It goes into a `D3D12`
  folder beside `victory.exe`. `victory.exe get-d3d12` does the same by hand.
  The file is checked against Microsoft's signature and the tested SHA-256.
  Windows 11 keeps using its own runtime. A `D3D12` folder that is already
  there, for example from a repack or another guide (1.618, 1.620), is used
  at the version of its `D3D12Core.dll`. Before v2026.11.27.6 that version
  had to be 1.614, or Windows refused Direct3D 12 with `0x887E0003` (the
  fix in .4 and .5 did not take effect).
- C: drive full? Set `VICTORY_HOME` to another folder, once, in a command
  prompt: `setx VICTORY_HOME D:\victory`. Then start victory.exe from a new
  window. Settings, saves, caches, logs and the downloads all go there
  instead of `%LOCALAPPDATA%\victory`. To keep what you have, move that
  folder's contents there first.
- You need Windows 10 or 11, 32 GB of RAM or more, an SSD and an NVIDIA
  GeForce RTX card with a recent driver. This repository and its releases
  contain no game files.
- **The first start of each new version restarts by itself once.** A new
  `victory.exe` runs at about 14 fps on its first start, and normally from then
  on. So the first start plays about 20 seconds, says so at the top of the
  picture, and starts the game again. It doesn't happen again for that version
  (a mark is kept in `%LOCALAPPDATA%\victory\warmed`).
- <a id="mfg-unlocker"></a>**RTX 20 and 30 cards: DLSS multi frame generation
  (MFG) works through the [MFG Unlocker](https://github.com/dashdogy/MFG-Unlocker)
  mod.** The fork supports loading it, but the mod is someone else's: it is not
  made or supported by NVIDIA (whose DLSS frame generation is for RTX 40 and
  later) or by Miranda, and we have not tested it on an RTX 20 or 30
  ourselves. It is an option, off by default: **F1, MFG UNLOCKER, ON**, then
  restart. On, the next start
  downloads it by itself from the mod's own GitHub release (v1.7.2, about 5 MB,
  checked against the SHA-256 its author published) into
  `%LOCALAPPDATA%\victory\mfg-unlocker`, and every start loads it. Nothing is
  renamed or copied. On an RTX 20 or 30 the first start also asks once (No unless
  you type y). `victory.exe get-mfg` downloads it by hand. The mod writes its own
  `RTXMFG-...` logs and settings beside `victory.exe`, and Backspace opens its
  menu. The start's notice says "UNLOCKED BY A MOD" and the log says it was
  loaded. If the game crashes or frame generation fails, turn it off in F1 (or
  add `VICTORY_MFG_UNLOCKER=` to `%LOCALAPPDATA%\victory\victory-settings.txt`).
  FSR 3 frame generation (2x) is the fully supported way on those cards. A
  `winmm.dll` copy of the mod beside `victory.exe` still works too.

**In the game**

- **F1** brings up the settings menu (arrow keys pick and change, Enter does
  it): DLSS, frame generation, frame rate cap and more.
- **F3** shows the stats panel (frame rate, frame generation, draws, GPU and
  memory numbers).

**Building it yourself instead**

Install [Rust](https://rustup.rs) and the
[Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/)
with "Desktop development with C++", then in PowerShell:

```powershell
git clone https://github.com/OBERON-gg/miranda
cd miranda
.\Get-NVIDIA-DLSS.cmd
powershell -ExecutionPolicy Bypass -File scripts\play-nvidia.ps1 -Exe 'D:\Games\MyDump\game_scarlett_master.exe'
```

Put the path to **your** `game_scarlett_master.exe` in the last line. The
first start builds the layer, which takes a few minutes.

Options, requirements in full and the details are under
[How to run it](#how-to-run-it).

Miranda is a fork of
[trustno1-coder's VIctory on NVIDIA](https://github.com/trustno1-coder/VIctory-NVIDIA),
which is a fork of [VIctory](https://github.com/Marvisak/VIctory), a compatibility layer
that runs an Xbox Series title natively on Windows from files **you** supply,
tuned for **NVIDIA RTX** cards.

> **This repository contains no game files, code or assets.** You need your
> own legally obtained copy of the title. It is not affiliated with or endorsed
> by the title's developer or publisher, nor by NVIDIA. See
> [docs/asset-policy.md](docs/asset-policy.md).

## What Miranda changes

Miranda changes the script launcher, `scripts\play-foxhound.ps1` (also
started as `scripts\play-nvidia.ps1`):

- **The same three switches as `victory.exe`.** A frame's texture passes go
  through within 8 ms together (`VICTORY_TEXSPK_PASS_MS=8`), helper threads
  wake at the start of each submission (`VICTORY_PASSES_HOT=1`), and the
  layer's threads that a frame waits for run above normal priority
  (`VICTORY_HELPER_PRIORITY=1`). With these, the worst second in cutscenes
  went from 74.8 to 63.8 ms, from Miranda's and foxhound's work.
- **Fills kept in order on the card.** A fill behind a title copy goes into
  its place in an ordered list on the card, and is not refused and waited for
  (`VICTORY_PLACED_ORDER=1`).
- **Larger worker pools on CPUs with 16 or more logical processors.** The
  defaults are sized for 8 threads. From 16 the launcher sets
  `VICTORY_THIN_THREADS=12`, `VICTORY_UNDER_THREADS=8` and
  `VICTORY_LAND_THREADS=6`, and from 24 `VICTORY_LAND_THREADS=8`.

`victory.exe` does not set the last 2. The PC Miranda is built and played on
is under [This PC](#this-pc).

Miranda also changes the layer itself: the fix for speckled skin on hands and
forearms (`VICTORY_KEEP_CARD_WRITES`), and `VICTORY_PIX=1` for PIX GPU captures.
See [Current status](#current-status).

## Known problems

- **No ray tracing.** The title's own is off (`VICTORY_BVH_BUILDER=1`, or the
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
  pipelines (foxhound's README, *Warming up*, says how to make them ahead).
- "SAVE AND RESTART NOW" can leave the old game's process behind without a
  window; it goes when the PC restarts.
- What foxhound lists as wrong (the heat-haze pass left out, hitches in
  cutscenes) applies here too.

## How to run it

You need Windows 10 or 11 (x64), a CPU with AVX2, 32 GB of RAM or more, an
SSD, an NVIDIA GeForce RTX card with a recent driver (RTX 40 or later for frame
generation, with hardware-accelerated GPU scheduling on; more than 2x needs an
RTX 50), [Rust](https://rustup.rs) (the toolchain is pinned), the Visual Studio
Build Tools with "Desktop development with C++", and **your own dump** of the
title's Xbox Series build v1.0.2.1 (the folder with
`game_scarlett_master.exe`).

```powershell
git clone https://github.com/OBERON-gg/miranda
cd miranda
copy victory.example.toml victory.toml      # then set game_dir to your dump's folder, outside this one
.\Get-NVIDIA-DLSS.cmd                        # once: NVIDIA's DLSS and frame generation files, about 70 MB
scripts\play-nvidia.ps1 -Exe 'D:\Games\MyDump\game_scarlett_master.exe'
```

The first start builds the layer (a few minutes). `Get-NVIDIA-DLSS.cmd` gets
NVIDIA's files from
[NVIDIA-RTX/Streamline](https://github.com/NVIDIA-RTX/Streamline) into
`nvidia-sdk\` (git-ignored). They are NVIDIA's, under NVIDIA's licences, which
are saved beside them; this repository does not carry them and may not. Nothing
is downloaded unless you run that file; `VICTORY_STREAMLINE_DIR` names another
folder if you have the Streamline SDK already.

`scripts\play-nvidia.ps1` is `scripts\play-foxhound.ps1` under the name this
fork has always had; its options:

| Option | What |
|---|---|
| *(none)* | Series X profile, 2560x1440, DLSS Quality, no frame rate cap, frame generation ready but off |
| `-FrameGen`, `-FrameGenX 4` | frame generation on from the start, 2 to 6 frames shown for each one rendered |
| `-Dlss off` / `dlaa` / `balanced` / `performance` | the title's own upscaling, or another DLSS mode |
| `-Fps 60` | a frame rate cap (30 is the title's own) |
| `-SeriesS` | the Series S profile: 1280x720 inside, faster, softer |
| `-Res 1080to1440` / `4k` | scene at 1080p upscaled by the title / the stock 3840x2160 output |
| `-FrameGenReady` | frame generation made ready but off, so the F1 menu can switch it while playing (costs frame rate: ready, frames go through Streamline's swap chain; without it, a change in F1 takes effect at the next start) |
| `-FgType auto` / `dlss` / `fsr` | which frame generation (see the top of this page); FSR 3's DLLs from `VICTORY_FIDELITYFX_DIR`, else `amd-sdk\FidelityFX\bin` here |
| `-Build diag` | the diagnostics build (slower; captures, timelines, recording time in the F3 panel) |
| `-More @{VICTORY_X='1'}` | add or override any switch |

What the F1 menu saved (`victory-settings.txt`) goes over these at every start;
delete that file to go back to them. Full screen: start the game, then run
`.\scripts\fullscreen.ps1` in another window. Logs go to
`%LOCALAPPDATA%\victory\logs`, saves to `%LOCALAPPDATA%\victory\data`.

If the menu works but loading a scene closes the game, see the
[Windows memory troubleshooting guide](docs/windows-memory.md). It shows how
to check memory on systems with 32 GB of RAM or GPUs with 8 GB of VRAM.

## How it works, and the findings

- [docs/README-foxhound.md](docs/README-foxhound.md): foxhound's own README
  (set-up by hand, warming up, its switches).
- [docs/architecture.md](docs/architecture.md): the layer's parts.
- [docs/findings.md](docs/findings.md): measurements behind the choices.
- [docs/dlss.md](docs/dlss.md): DLSS and Frame Generation.
- [docs/linux-proton.md](docs/linux-proton.md): building on Linux and first
  runs under Proton (experimental).
- [docs/fork-ray-tracing.md](docs/fork-ray-tracing.md): the title's ray tracing
  and the light estimate.
- [docs/asset-policy.md](docs/asset-policy.md): what may and may not be in this
  repository.

## Credits

Miranda is built on other people's work; the history is kept.

- **[VIctory on NVIDIA](https://github.com/trustno1-coder/VIctory-NVIDIA)** by
  trustno1-coder: the project Miranda is based on.
- **[foxhound](https://github.com/readmet3xt-lab/foxhound)** by
  readmet3xt-lab: the base of VIctory on NVIDIA since 2026-11-26.
- **[VIctory](https://github.com/Marvisak/VIctory)** by Marvisak and its
  contributors: the loader, the runtime services, the Direct3D 12 back end and
  the shader recompiler.
- **[fxceless/victory-fork](https://github.com/fxceless/victory-fork)**,
  **[avatarmanz/VIctory-7900XTX](https://github.com/avatarmanz/VIctory-7900XTX)**,
  **[codec-d/cool_fox](https://github.com/codec-d/cool_fox)**,
  **[DexNom/VIctory](https://github.com/DexNom/VIctory)**,
  **[Belobug/VIctory-Belobug-AMD](https://github.com/Belobug/VIctory-Belobug-AMD)**
  and the others foxhound's README names.
- NVIDIA Streamline, DLSS and Reflex are NVIDIA's; they are loaded at run time
  from a folder you supply.

## License

GPL-3.0-or-later, as VIctory and foxhound. See [LICENSE](LICENSE); the one file
that is not covered is named in [docs/asset-policy.md](docs/asset-policy.md).
