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

Every build appends crashes and host GPU failures to `crashes.log` in the
title's data folder.

Frame recording and replay: [replay.md](replay.md). DLSS log lines:
[dlss.md](dlss.md#log-lines).
