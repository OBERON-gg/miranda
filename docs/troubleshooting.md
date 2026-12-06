# Troubleshooting

## Black screen and a close within seconds on Windows 10

Windows 10's own Direct3D 12 stops at shader model 6.5, and the game's
translated shaders need 6.6. Without 6.6 the game shows a black screen and
closes within seconds.

- So the first start there offers to fetch Microsoft's newer Direct3D 12
  runtime (the D3D12 Agility SDK, `D3D12Core.dll`, about 22 MB from
  nuget.org). It goes into a `D3D12` folder beside `miranda.exe`.
- `miranda.exe get-d3d12` does the same by hand.
- The file is checked against Microsoft's signature and the tested SHA-256.
- Windows 11 keeps using its own runtime.
- A `D3D12` folder that is already there, for example from a repack or
  another guide (1.618, 1.620), is used at the version of its
  `D3D12Core.dll`. Before v2026.11.27.6 that version had to be 1.614, or
  Windows refused Direct3D 12 with `0x887E0003` (the fix in .4 and .5 did not
  take effect).

## C: drive full

Set `MIRANDA_HOME` to another folder, once, in a command prompt:
`setx MIRANDA_HOME D:\miranda`. Then start `miranda.exe` from a new window.
Settings, saves, caches, logs and the downloads all go there instead of
`%LOCALAPPDATA%\miranda`. To keep what you have, move that folder's contents
there first.

## The menu works but loading a scene closes the game

See the [Windows memory troubleshooting guide](windows-memory.md). It shows
how to check memory on systems with 32 GB of RAM or GPUs with 8 GB of VRAM.

## The program was called `victory.exe`

Before the rename (December 2026) the program, its folder and its switches were named "victory".
`miranda.exe` is the same program (a build from source is
`target\release\miranda.exe`, or in `target\dist`).

- **Your folder moves by itself.** The first start of `miranda.exe` renames
  `%LOCALAPPDATA%\victory` (settings, saves, caches, logs, downloads) to
  `%LOCALAPPDATA%\miranda`. If Windows refuses the rename (a file in it is open), the
  settings, `bindings.ini`, `data` and `save-sets` are copied instead, with
  their sizes checked, and the rest stays in the old folder. Nothing is
  deleted: a `MOVED-TO-miranda.txt` is left in the old folder, which you can
  delete yourself once you have checked. With `MIRANDA_HOME` (or the old
  `VICTORY_HOME`) set, nothing is moved.
- **Old switch names still work, for now.** A `VICTORY_...` switch in the F1
  menu's file, in `--set` or in the environment is read as `MIRANDA_...` (the
  new name wins if both are given). The start prints one line naming the old
  names it found; use the new ones, the old ones go in a later release.
- **Old file names are still read** while the new ones are missing:
  `victory-settings.txt` (now `miranda-settings.txt`) and `victory.toml` (now
  `miranda.toml`).
- **Shaders may be translated once more**, and the first start of the
  renamed program may take longer: the switch names are part of the shader
  cache's keys, and the program's path changed.
