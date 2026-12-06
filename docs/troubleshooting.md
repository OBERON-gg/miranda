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

Set `VICTORY_HOME` to another folder, once, in a command prompt:
`setx VICTORY_HOME D:\victory`. Then start `miranda.exe` from a new window.
Settings, saves, caches, logs and the downloads all go there instead of
`%LOCALAPPDATA%\victory`. To keep what you have, move that folder's contents
there first.

## The menu works but loading a scene closes the game

See the [Windows memory troubleshooting guide](windows-memory.md). It shows
how to check memory on systems with 32 GB of RAM or GPUs with 8 GB of VRAM.

## `miranda.exe` or `miranda.exe`?

The download is named `miranda.exe`. A build from source is still named
`miranda.exe` (in `target\release` or `target\dist`), and some messages in the
program and other docs still say `miranda.exe`. With the download, use
`miranda.exe` there, also in commands. Its folder is still
`%LOCALAPPDATA%\victory`.
