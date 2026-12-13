# Debugging

A release build has no debugging aids. Build them in with

```powershell
cargo build --profile diag -p miranda --features diagnostics   # target\diag\miranda.exe
```

or start the launcher with `-Build diag`.

The on/off switches below (`...=1`) are off when unset or set to `0`.

| Variable | Effect |
|----------|--------|
| `MIRANDA_LOG=<target>=debug,...` | debug and trace output |
| `MIRANDA_STACKS=20,60` | every thread's stack at those seconds |
| `MIRANDA_STACKS_ON_GAP=1000` | (diagnostics builds) every thread's stack when no frame has been presented for that many ms; at most three times a run |
| `MIRANDA_SLOW_FRAMES=1` | every ten seconds, what the slowest frames spent their time on against the usual ones (submissions, texture refreshes, pipelines made and waited for, file streaming, new memory made resident); and each frame of `MIRANDA_SLOW_FRAMES_HITCH_MS` (100) or more on its own line, with every part that grew in it |
| `MIRANDA_LIBRARY_STATIC_SAMPLERS=0` | pipelines with static samplers are made in every run instead of kept in the pipeline library. Default `primed`: those whose samplers are made first in a fixed order are kept (about 1,800 pipelines less to make a run; most stalls entering new places were waits for them). `1` keeps all of them (solid green vehicles were seen that way) |
| `MIRANDA_WATCH=<rva>,...` | logs a title u32 when it changes |
| `MIRANDA_POKE=<rva>:<byte>,...` | writes a title byte twice a second (a hang watchdog's tick, say) |
| `MIRANDA_KEYS=30:Enter,35:X` | presses keys at those seconds, focus or not |
| `MIRANDA_CRASH_SAVE=<rva>:<len>,...` | saves title memory to the cache folder on a crash |
| `MIRANDA_CAPTURE=<dir>` | saves presented frames (powers of two, or `MIRANDA_CAPTURE_FRAMES=<list>`) |
| `MIRANDA_DUMP_TARGETS=1` | with the two above, saves every render target of those frames |
| `MIRANDA_D3D12_DEBUG=1` | host debug layer |
| `MIRANDA_D3D12_GBV=1` | with the above, GPU-based validation (bad descriptor use reported, not faulted; slow) |
| `MIRANDA_D3D12_DRED=1` | on a GPU failure, the allocation hit and the commands in flight |
| `MIRANDA_PIPELINE_WAIT_MS=24` | reduce the per-frame wait for background pipeline creation from the default of 500 ms. A draw can be omitted until its pipeline is ready |
| `MIRANDA_PIPELINE_WAIT_NEWEST=1` | a frame's pipeline wait budget stays with the newest frame: a recording thread still on an older frame waits out of what is left instead of starting the budget again. Off by default; each time an older frame meets a newer frame's budget is logged either way (rare with `MIRANDA_THIN`) |
| `MIRANDA_DISCARD_ZERO=0` | on by default: a texture the title discards (barrier from the undefined layout with the discard flag) into a layout a pass may write only in part (unordered access, shader resource) is set to zero bits there, as the console's reads see it; `0` leaves the old contents (white 8x8 blocks on car glass, seen on NVIDIA). `all` zeroes for every layout; `26,10` only those DXGI formats |
| `MIRANDA_DISCARD_LOG=1` | logs each new description of a discarded texture once, and counts of all texture barriers by layouts and flags |
| `MIRANDA_SKIP_PIPELINES=<hash>,...` | omit draws and dispatches, including indirect ones, whose pipeline contains a listed 16-digit shader hash |
| `MIRANDA_GPU_TIMING=1` | with the above, each list of a submission run and timed on its own; slow lists logged with their slowest commands |
| `MIRANDA_D3D12_WARP=1` | host device on the software adapter (slow; cannot reset the driver) |
| `MIRANDA_SHADER_LOOP_LIMIT=<n>` | translated shader loops stop after `n` iterations per lane instead of 2^20 (own shader cache entries); if a lower `n` makes world frames much faster, loops hitting the limit are what makes them slow |
| `MIRANDA_AUDIO_CAPTURE=<file.wav>` | records what the title plays (our process only) |
| `MIRANDA_XMA_DUMP=<dir>` | saves the first 32 XMA voices' context and input |
| `MIRANDA_AUDIO_PRIORITY=1` | the XMA decoder thread joins the system's "Pro Audio" scheduling class (MMCSS; "Audio" if that fails) so it runs on time on a busy PC; the outcome is logged; off by default |
| `MIRANDA_KEEP_AWAKE=0` | on by default: the display and system are kept from sleeping while the title runs (`SetThreadExecutionState`); `0` leaves that to the system's timers |
| `MIRANDA_PIX=1` | lets PIX take GPU captures |
| `MIRANDA_FG_CAMERA_LOG=1` | logs the title's camera (matrix, perspective, sanity verdicts) as read from its memory, the first five frames and then once a second; nothing sent changes. The offsets are for one build; every read is guarded |
| `MIRANDA_FG_CAMERA=1` | gives Streamline's DLSS and frame generation the title's camera (position, axes, clip-to-previous-clip matrices, a reset on a camera cut) in place of the identity one; falls back to the identity on any odd read and logs counts once a second. `MIRANDA_FG_CAMERA_FLIP=1` turns the forward axis round (for a comparison). The offsets are for one build; every read is guarded and checked |
| `MIRANDA_KEYBOARD_DRIVING=1` | logs where the player sits (`seat: on foot`, `seat: driver (car)`, `seat: passenger (boat)`, `seat: pilot (aircraft)`, ...) on each change, with the count of reads that failed; known build only; also changes the keys in a driver's seat of a car, bike or boat (the driving layout: W/S the triggers, E horn, Space handbrake, Shift no run; F5 turns it off or on, see README "Mouse and keyboard"); on by itself with `MIRANDA_MNK=1`, `=0` turns it off (then no key changes and no seat is logged) |
| `MIRANDA_UI_MOUSE=1` | the mouse works in the title's own menus (pause, map, shops, dialogs; MOUSE AND KEYBOARD on, known build): the title's menu flags (the pause ones, a front-end flag, the modal dialogs) let the mouse go as a pause does, left click is A, right click B, the side buttons LB and RB, the wheel the D-pad up and down, and moving the cursor puts the title's focus on the item under it (a hook on the loop over its UI screens). Logs `menu mouse: the title's menu flags changed` (frontend, modal) so a run shows which flags each menu raises. Off by default; every offset is unverified. The hover (focus following the cursor) is parked, off unless `MIRANDA_UI_MOUSE_HOVER=1`: in four runs it never put a focus. On the map the wheel presses the triggers (zoom), elsewhere the D-pad. While a menu is up it logs once a second `menu mouse report: ...` (calls of each hooked function, what each stage of the hover did, the cursor and the point in the screen's coordinates, the threads), and each change of the shown HUD components `MIRANDA_UI_MOUSE_TICK=0` leaves out the per-frame hover (slot 7 of the focus controllers' and managers' vtables, a bare `ret` in the title, is replaced), `MIRANDA_UI_MOUSE_PORTRAIT_AREA=x,y,w,h` (fractions of the window) says where a screen taller than wide (the phone) is drawn. |
| `MIRANDA_MOUSE_LOOK_LOG=1` | log only, nothing is hooked or patched: searches the image's code for the first 32 bytes of the title's look (camera input) function and logs `mouse look probe: ... begin once\|many\|none (n places: title+0x...)` and whether the build table's offset is among them; the first step of a native 1:1 mouse look |

Every build appends crashes and host GPU failures to `crashes.log` in the
title's data folder.

Frame recording and replay: [replay.md](replay.md). DLSS log lines:
[dlss.md](dlss.md#log-lines).
