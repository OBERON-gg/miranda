# Frame generation: FSR 3 and the MFG Unlocker

Which frame generation each card runs is in the
[README](../README.md#frame-generation). DLSS frame generation itself is in
[dlss.md](dlss.md). This page has the details of the other two ways.

## AMD FSR 3 frame generation

FSR 3 needs AMD's FidelityFX DLLs (`amd_fidelityfx_loader_dx12.dll` and
`amd_fidelityfx_framegeneration_dx12.dll`, about 30 MB). They are AMD's and
not part of this program.

- On a card without DLSS frame generation (or with FSR 3 chosen in F1) the
  first start of `miranda.exe` asks once whether to download them from AMD's
  own GitHub (the FidelityFX SDK).
- `miranda.exe get-fsr` does it later, and `Get-AMD-FSR.cmd` does it for the
  script launcher.
- Each file is checked against the copy Miranda is tested with, and only
  loaded with AMD's valid signature.
- A `fidelityfx` folder next to `miranda.exe`, or `MIRANDA_FIDELITYFX_DIR`,
  works too. The script launcher otherwise looks in `amd-sdk\FidelityFX\bin`
  in the repository.

FSR 3 gives 2x at most. On cards without DLSS it needs the Series S profile
(F1 menu, CONSOLE): without DLSS the game's own upscaler, which FSR 3 needs,
only takes the Series S sizes.

## RTX 20 and 30: DLSS multi frame generation through the MFG Unlocker

DLSS multi frame generation (MFG) works on RTX 20 and 30 cards through the
[MFG Unlocker](https://github.com/dashdogy/MFG-Unlocker) mod. Miranda supports
loading it, but the mod is someone else's: it is not made or supported by
NVIDIA (whose DLSS frame generation is for RTX 40 and later) or by Miranda,
and we have not tested it on an RTX 20 or 30 ourselves.

- It is an option, off by default: **F1, MFG UNLOCKER, ON**, then restart.
- On, the next start downloads it by itself from the mod's own GitHub release
  (v1.7.2, about 5 MB, checked against the SHA-256 its author published) into
  `%LOCALAPPDATA%\victory\mfg-unlocker`, and every start loads it. Nothing is
  renamed or copied.
- On an RTX 20 or 30 the first start also asks once (No unless you type y).
  `miranda.exe get-mfg` downloads it by hand.
- The mod writes its own `RTXMFG-...` logs and settings beside `miranda.exe`,
  and Backspace opens its menu.
- The start's notice says "UNLOCKED BY A MOD" and the log says it was loaded.
- If the game crashes or frame generation fails, turn it off in F1 (or add
  `MIRANDA_MFG_UNLOCKER=` to `%LOCALAPPDATA%\victory\victory-settings.txt`).
- A `winmm.dll` copy of the mod beside `miranda.exe` still works too.

FSR 3 frame generation (2x) is the fully supported way on those cards.
