# Miranda

Miranda is based on
[VIctory on NVIDIA](https://github.com/trustno1-coder/VIctory-NVIDIA) by
[trustno1-coder](https://github.com/trustno1-coder), with its history kept.

**Discord: [discord.gg/PAx54BuRSd](https://discord.gg/PAx54BuRSd)**. Ask
questions and report problems there.

## Current status

### 2026-11-29, 01:13 CST

**Small fixes and offline checks. No frame rate or memory gain in the game is
claimed here: none was measured.**

- **In main (478e624):** when showing the picture fails in three places, the
  presenter's lock is now let go first, as in upstream's PR #1993. Otherwise
  the thread could wait on itself. The messages of these failures are in none
  of the 135 logs kept here. 604 tests of the GPU layer passed.
- **Two shader changes, compared offline** on 19,104 shaders from this PC's
  play. Upstream's PR #1972 changes none of them, so it is not taken.
  `VICTORY_FP16_ROUND_MODES=1` changes 1,374, among them 326 of the 2,739
  that seven runs used. Which of the two pictures is better is not known.
  **Correction, 02:10 CST:** the tool for this didn't tell the translator the
  shaders' names, so the 25 face shaders were not the game's versions (with
  a shared memory limit the game leaves out for them), and versions for
  draws under a sample mask were not counted. Both sides had the same
  versions, and none of the 25 was counted as changed, but that doesn't show
  that the game's versions don't change.
- **Memory for a submission's data in steps of 64 MiB**
  (`VICTORY_SEND_FINE=1`, off by default, on a local branch): in a test
  program, making and first writing these buffers was faster at each size
  where the two ways differ, in two sets of three runs: in the second set
  about 24 ms less for 620 MB and 36-37 ms for 1,448 MB. None over 512 MiB
  is kept now. Its effect in the game is not known, and it doesn't solve the
  low memory while loading.
- **The title's audio memory:** at least 170 of its 401 MB were in RAM in one
  reading, so committing it only when it is used could save at most about
  231 MB. Not worth its risk.
- **Recording a frame (diagnostics build only; in main since 02:38 CST,
  1fc61231):** the
  first session gave no frame. The capture was not tried, as only about 3 GB
  could still be committed. The recorder now keeps only the 1 MiB blocks that
  hold something where a frame reads them, reads slow memory back through one
  256 MiB buffer, and checks its own estimate before it copies anything.
  The estimate can't count all that copies read, so a capture can still stop
  part way. Tests: 661 of the GPU layer's passed; the changes it finds are the
  same as before in 200 rounds of made-up changes; a small frame was recorded
  and replayed, also when forced to take two reads.
- **A frame of the game was captured with it (added 02:10 CST):** 11.7 GB in
  8.2 s. Of 8,492 MiB of the buffers it follows, it kept 490 MiB. By its
  code, the old recorder would have needed all of it, with 3.4 GB left to
  commit; it was not run to compare. **The capture lacks the work of DLSS**
  (its commands don't reach the recorder), so its final picture can't be
  used. The replay's shaders are now the same as the captured ones, byte for
  byte (1,266 of 1,266; at first 16 of 1,256 weren't, because of two faults
  in the replay tool). The first replay was ended after 6.7 s by our memory
  limit, with no picture. With only the resources that commands, views or
  the CPU's changes name (34,085 of 93,382), it can be replayed up to just
  before DLSS.
- **FP16 rounding modes, compared on that frame (added 02:27 CST; off by
  default, and it stays off).** What was compared is the 1706x960 picture
  just before DLSS, in six replays with `VICTORY_FP16_ROUND_MODES=1` and six
  without. The rules were set before. 0.79-0.81% of the pixels differ by more
  than 2% between the two (36 pairs), mostly in hair; between replays with
  the same setting it is at most 0.055% (30 pairs). The player saw no better
  side in six pairs of pictures, without knowing which was which. **Not
  shown:** other scenes, motion, what builds up over frames, the picture
  after DLSS, and speed. Gaps in the replay: predication isn't recorded (in
  another run it was only ever turned off), and constant buffer views saved
  empty and addresses inside buffers can't be checked.
- **A test that sometimes fails on main:**
  `views_off_their_elements_get_a_copy_of_their_bytes` failed in 3 of 40 runs
  (it got a buffer of 6 MiB instead of 64 KiB). Cause unknown, and so is
  whether the game is affected. The recorder branch failed none of its 40, but
  once before them.
- **A smaller gap in the write watch: not tested (02:38 CST).** A switch for
  it (`VICTORY_AHEAD_GAP_KB`) is on a local branch. Before any run, the
  planned test was tried on old logs, where the gap never changed: with a
  made-up gain of 0.5 ms it would find it in both runs only about 14% of the
  time (a rough figure; 50% was wanted), so it was dropped. Whether a smaller
  gap helps is not known.
- **All tests passed before the recorder went to main:** 666 of the GPU
  layer's with diagnostics and 604 without (44 are skipped in each), the
  test that records and replays a frame, and the program's own. The test
  that sometimes fails (above) didn't fail this time.

**Open faults, causes not proven:**

- Hard bands on walls, skin and clothes: **no longer shown to be in the
  game** (see the correction under 23:05).
- Trees and blocks on the cell's painted walls: one run of a test branch.
- **Green blocks over most of the cell's painted walls, and a purple pipe and
  box (added 02:46 CST): one run so far, the first of main's 1fc61231.** The
  one copy of each window was off. In a full-colour F9 capture it is already
  in the scene's base colour, before the lighting. Nothing was lost by work
  without a pipeline (as far as that log follows it), no shader was new, and
  the log's warnings are like those of runs with normal walls. The played
  code differs from the build before only in the three lines of #1993,
  which makes that an unlikely cause, not an excluded one. Textures seen in
  the window also popped in, says the player. Cause unknown.
- **A check for that fault (added 03:35 CST; diagnostics only, local branch,
  off by default).** It compares what each texture's copy was filled from
  with the title's memory now, in two looks, and reads the memory in two
  ways. Three launches had normal walls, so it hasn't run on the fault:
  **the cause is still unknown, and three normal runs don't show that it is
  gone.** In each, 25,776-26,140 textures were the same and 9-29 small ones
  were out of date (at most 172 KB), although nothing was reported wrong
  with the walls. 159-397 could not be read whole, and about 1,400 more
  could not be checked.
  **Correction (03:59 CST): the check can't see everything.** It takes a
  slot's texture from the game's record, not from what the card's slot
  shows. If a slot stays on an older texture, the check doesn't see it:
  "the same" means that the copy is right, not that it is what is shown.
  **Closed in the code (04:20 CST; local branch, not run in the game
  yet):** the check now also compares, for each texture slot, the game's
  record with what our books say the slot shows and holds, in two looks,
  and tells of those that stay wrong. It changes nothing there. 12 of 12
  deliberate bugs were caught, the old gap among them. A wrong book, or a
  wrong descriptor with right books, is still not seen, and a slot that
  stays wrong wouldn't by itself be the cause of the green walls.
- **Black walls in one run (04:31 CST, diagnostics build), cause unknown.**
  The painted parts of the cell's walls look black in the base colour
  target, before lighting. One wall is black by the measure (100%); the
  other is unclear (47-48% against a limit of 50%); door and floor have 0%.
  Nothing shows that this and the green walls are one fault. **A frame of
  it is recorded**, the first one of such a fault; the recorder notes that
  a resource went as it began, so some contents may be missing.
  The texture check ran in that session: 23 small copies were out of date
  (9-29 in the normal runs), and the two ways of reading agreed. **Its new
  part gives no lead yet:** it had no normal run to compare with, and it
  counted the game's own empty views as placeholders (all 100 it named),
  which is now fixed (local branch, not run in the game).
- **Five of the black walls' textures are wrong on the card (05:03 CST).**
  In the recorded frame, three near-black wall points are drawn with the
  same shader code, root signature and pipeline state as the normal walls
  of an older recording. Four large textures are identical, block for
  block, which is strong evidence of the same material. **Of the eleven
  textures, four are all zeros in every level (which decodes to black), and
  one has other contents and empty small levels.** One more, a texture
  array, has other bytes and wasn't judged. **Not known:** why they are
  wrong. **Not proven:** that this makes the walls black, or that the green
  walls have the same cause. The texture check named none of the five;
  that doesn't show that they were right.
- **A fault in how title memory is read (the one of upstream's open PR
  #2062) is in our code too, shown by a test on Windows memory:** where
  views of physical pages cover only part of a range, ordinary committed
  memory beside them is read as zeros. In the three launches the two ways
  of reading agreed for every texture that could be compared. It isn't
  shown to affect the game, or to cause the green walls; no fix is in.
  **Added 03:48 CST:** in the 141 saved logs, no logged request of the
  game's to XMem asks for that mix of memory, and on Windows a plain
  `VirtualAlloc` can't make it inside such a reservation (6 ways failed, 2
  control calls worked). That makes the fault less likely to matter here;
  it doesn't exclude it.
- **The check can be built for play (added 03:48 CST; local branch, not
  installed).** It is in the build of the played code
  without the recorder or the other diagnostics, and off unless a variable
  is set. Its tests pass, and the shader cache key is the same. Set and
  waiting, it looks for three files every 30 frames: 28 us each time (the
  median of each of 3 runs, outside the game). **One launch (03:57 CST):**
  the check ran in 5 s, with nothing wrong in the picture and no crash, but
  its effect on the game's speed is **not known**: the run had 32.8 ms a
  frame where 13 earlier runs had 28.7-31.9, but with other settings, and
  probably other builds, so no cause is shown. It was taken out again.
- Square tiles on what is seen through window glass, and white blocks on a
  hoodie: none in the first run with `VICTORY_ALIAS_TARGETS=0` and with
  `VICTORY_PARTIAL_WRITTEN=1` (the launchers' defaults now). One run each.

### 2026-11-28, 23:05 CST

**Lower memory use with one copy of each window, tested in one scene.** For
title memory outside its buffers, the layer copies whole windows of 4 or
6 MiB, and can keep each twice: in the PC's memory and on the card. (The
log doesn't name them; that they made up most of the PC-side buffers below
follows from what changed when the setting did.)
`VICTORY_WINDOWS_BAR_MB=12288` keeps one copy on the card, which the CPU
writes directly. Four runs, two with it off and two with it on; only that
setting changed, and the rules were set before the runs:

| | Off (2 runs) | On (2 runs) |
|---|---|---|
| Most memory the game committed, up to the same point | 37.0 and 40.5 GB | 29.4 and 31.8 GB |
| RAM it used at that point | 22.0 and 21.8 GB | 17.6 and 18.3 GB |
| PC-side buffers asked for in the load's jump | 4.8 and 4.8 GB | 0.7 and 0.7 GB |
| Work of the thread that submits, per frame, at ~7,200-7,400 draws | 29.5 and 29.6 ms | 28.6 and 29.1 ms |

(GB here are the readings in MB divided by 1,000.)

- None of the four used a shader that no earlier run of the same build had
  used (checked again at 23:49 CST, as the log's own count can miss
  shaders that come late in a run). The picture looked right to the
  player in both runs with it on (walls, clothes, skin, glass, nothing
  flickering or out of place), and no run crashed. **It is off by default,**
  and off again in this PC's own settings since 23:40 CST (see the wall fault
  below).
- **Not shown:** that it raises the frame rate (the differences above are too
  small for two runs each), or how it does in other scenes or on other cards.
  A rare fault is not ruled out. With one copy, the CPU writes it at once, so
  work the card has not done yet could read newer data. No fault has been
  traced to that so far.
- **It does not solve the low memory while loading.** The least memory
  Windows still had to commit during the load was 73-123 MB with it off and
  52-873 MB with it on. The game and everything else took up to 62-65 GB in
  all with it off and 54-57 GB with it on, against a limit of 49.9 GB when
  the game starts. The readings fit Windows making the page file bigger only
  when little is left (not tested). To stay below that first limit here, the
  peak would have to fall by another 4.5-7.0 GB, and some more to spare.
- Buffers that send a submission's data up are rounded up to a power of two.
  In the one run where this was read while loading, three of them took 3.6 GB
  for 2.7 GB of data. A change that rounds to the next 64 MiB above 64 MiB
  (`VICTORY_SEND_FINE=1`, off by default) is on a local branch. Its sizes
  came out as designed, but its test is not complete: only one run with it
  off counts (two others used new shaders). Runs at one setting were 1.1 to
  2.3 ms apart, more than the 1 ms its speed rule allowed, so its effect on
  speed is not judged, and it is not kept for now.
- **Wall paint missing or wrong in one later run with the setting on (S2,
  added 23:40 CST), cause not known.** A full-colour screenshot shows
  darker blocks with patches of paint where our captures of six runs with
  normal walls show plain cream paint. Five more runs of the same build,
  with the same setting on, were reported clean. S2 also used a shader that
  no earlier run had, and its pipeline was ready 1.3 s late; by its name it
  is unlikely to be the paint, so this is a lead only. The setting is off until
  this is looked into, as agreed for picture faults; nothing shows that it
  causes it. An earlier run with it off had a fault on the same painted
  walls (the trees and blocks); whether they are one fault isn't known.
- **Correction, 23:35 CST: the "hard bands" may come from the screenshots, not
  from the game.** The full-size pictures of them checked so far are PNG
  files with at most 256 colours. Every full-colour picture checked is
  smaller than the 3.93 million bytes that 5 MiB holds in base64, so large
  ones were probably reduced when they were pasted (inferred, not
  confirmed as the rule). For one picture it is confirmed: the player's
  own file of S2's has 122,454 colours and is smooth, and the pasted copy
  has 222 and hard bands. Reducing a clean one made similar bands, and
  raw dumps of the layer's own targets in two earlier runs were smooth. So
  those pictures can't show that the game draws bands, and tests judged by
  them (the FP16 rounding modes among them) say nothing about it. Some
  bands were also reported in words, so whether the game ever draws them is
  open. It takes a full-colour file to tell. Faults seen as shapes (trees
  on walls, square tiles) are not explained by this.
- **What the windows hold, with the setting on (added 23:12 CST, one run
  with a log of them):** all were single copies. Just after the jump they
  took 4.2 GB, about what the PC-side buffers had lost. At the mark, 943 of
  them took 5.7 GB; 26% of that (1.5 GB) was never copied from the title's
  memory (2.3 GB of 6.4 at the highest reading). So smaller windows alone
  can't save the 4.5-7.0 GB needed.
- **Textures count towards committed memory too, and evicting them doesn't
  give it back** (a small test program, two runs). So do empty blocks of
  memory kept for textures. Only releasing them gives it back.
- Coloured dots on one person's skin in the diner scene: once, with the
  setting off; they went away by themselves. Cause unknown.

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
  FSR 3 chosen in F1) the first start of `miranda.exe` asks once whether to
  download them from AMD's own GitHub (the FidelityFX SDK);
  `miranda.exe get-fsr` does it later, and `Get-AMD-FSR.cmd` does it for the
  script launcher. Each file is checked against the copy Miranda is tested
  with, and only loaded with AMD's valid signature. A `fidelityfx` folder next
  to `miranda.exe`, or `VICTORY_FIDELITYFX_DIR`, works too.

## Quick start: how to run it

**The easy way: one file, nothing to build**

1. Download `miranda.exe` from the
   [latest release](https://github.com/OBERON-gg/miranda/releases/latest).
2. Put it into the folder of **your own dump** of the title's Xbox Series
   build v1.0.2.1, next to `game_scarlett_master.exe`.
3. Double-click it. Windows may say the publisher is unknown (the file is not
   signed). Before you choose "More info", then "Run anyway", check that the
   file's SHA-256 is the one on the release page:
   `(Get-FileHash .\miranda.exe -Algorithm SHA256).Hash.ToLower()`. If it is
   different, don't run the file. A match shows that it is the published file,
   not that it is safe. Don't run it as administrator, and don't turn off your
   antivirus for it.

The download is named `miranda.exe`. A build from source is still named
`victory.exe` (in `target\release` or `target\dist`), and some messages in the
program and other docs still say `victory.exe`. With the download, use
`miranda.exe` there, also in commands. Its folder is still
`%LOCALAPPDATA%\victory`.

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
  folder beside `miranda.exe`. `miranda.exe get-d3d12` does the same by hand.
  The file is checked against Microsoft's signature and the tested SHA-256.
  Windows 11 keeps using its own runtime. A `D3D12` folder that is already
  there, for example from a repack or another guide (1.618, 1.620), is used
  at the version of its `D3D12Core.dll`. Before v2026.11.27.6 that version
  had to be 1.614, or Windows refused Direct3D 12 with `0x887E0003` (the
  fix in .4 and .5 did not take effect).
- C: drive full? Set `VICTORY_HOME` to another folder, once, in a command
  prompt: `setx VICTORY_HOME D:\victory`. Then start miranda.exe from a new
  window. Settings, saves, caches, logs and the downloads all go there
  instead of `%LOCALAPPDATA%\victory`. To keep what you have, move that
  folder's contents there first.
- You need Windows 10 or 11, 32 GB of RAM or more, an SSD and an NVIDIA
  GeForce RTX card with a recent driver. This repository and its releases
  contain no game files.
- **The first start of each new version restarts by itself once.** A new
  `miranda.exe` runs at about 14 fps on its first start, and normally from then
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
  you type y). `miranda.exe get-mfg` downloads it by hand. The mod writes its own
  `RTXMFG-...` logs and settings beside `miranda.exe`, and Backspace opens its
  menu. The start's notice says "UNLOCKED BY A MOD" and the log says it was
  loaded. If the game crashes or frame generation fails, turn it off in F1 (or
  add `VICTORY_MFG_UNLOCKER=` to `%LOCALAPPDATA%\victory\victory-settings.txt`).
  FSR 3 frame generation (2x) is the fully supported way on those cards. A
  `winmm.dll` copy of the mod beside `miranda.exe` still works too.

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

- **The same three switches as `miranda.exe`.** A frame's texture passes go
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

`miranda.exe` does not set the last 2. The PC Miranda is built and played on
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
