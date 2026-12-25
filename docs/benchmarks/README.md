# Latency benchmarks

`bench loopback` runs capture, encode, decode and present on one machine and times every stage. Results from both machines belong in this folder.

## Results so far (2026-12-25)

Median / p95 in ms, taken when the GPU had finished each frame. The laptop row is the range over four runs. Each PC row is a single run, not the three asked for below.

| Machine | Stream | Encode | Captured -> presented | Shown |
|---|---|---|---|---|
| PC | HEVC 2560x1440 at 280, immediate | 2.34 / 2.77 | 3.64 / 4.20 | 279.9 fps |
| PC | HEVC 2560x1440 at 280, vsync | 2.34 / 2.73 | 3.69 / 4.23 | 279.9 fps |
| PC | AV1 2560x1440 at 280, immediate | 2.65 / 3.25 | 4.23 / 4.95 | 193.4 fps |
| PC | AV1 2560x1440 at 280, vsync | 2.44 / 3.08 | 3.92 / 4.71 | 279.9 fps |
| Laptop | HEVC 2880x1800 at 90 | about 7 | 11.9 to 12.7 / 14.9 to 15.4 | 87.5 to 89.3 fps |

- Flat out at 2560x1440, the PC encodes 430 fps in HEVC and 392 fps in AV1 (`pc-log-1.txt`).
- In the slow AV1 run, Windows composed the desktop less often: the motion window itself drew only 198 fps. The pipeline dropped nothing. The cause is unknown, and the other AV1 run held 280 fps, so repeat it before blaming AV1.
- Picture quality has not been compared.

## Run it

Once per machine, from the repository root:

```
powershell -ExecutionPolicy Bypass -File scripts/setup.ps1
```

Then, for each run:

```
cargo run --release -p bench -- loopback --codec hevc --present immediate --csv docs/benchmarks/<name>.csv
```

`cargo run --release -p bench -- --help` lists every option. A run lasts about 22 seconds: 2 of warm-up and 20 measured. Press Esc in the stream window, or close it, to stop early; what was measured so far is still reported.

Before a run: plug in the laptop, set the display to its native resolution and highest refresh rate, close other programs that use the GPU, and leave the machine alone until it finishes. Two windows open on the captured display. The left one is an animation that gives capture something to do. The right one shows the decoded stream and is hidden from capture, so it does not mirror itself.

## Runs to do

At native resolution, with the default bitrate and frame rate:

| Machine | Codec | Present modes |
|---|---|---|
| PC (Radeon RX 9070 XT) | `hevc` | `immediate`, `vsync` |
| PC (Radeon RX 9070 XT) | `av1` | `immediate`, `vsync` |
| Laptop (Iris Xe) | `hevc` | `immediate`, `vsync` |

Repeat each run three times. If the results differ by more than about a millisecond, something else is using the machine.

HEVC and AV1 get the same default bitrate, so their latencies can be compared directly. Picture quality is not measured.

## File names

`<machine>-<codec>-<width>x<height>-<fps>-<present>-<run>.csv`, for example `laptop-hevc-2880x1800-90-vsync-1.csv`.

The bench writes the printed report next to it with the extension `.txt`. Existing files are overwritten. Commit both.

## Read the numbers

| Stage | What it covers |
|---|---|
| composed -> captured | Windows finished the desktop image until we own a copy |
| captured -> encoded | Colour conversion and encoding |
| encoded -> decoded | Hand-off to the viewer thread, waiting for it, and decoding |
| decoded -> presented | Drawing, and the `Present` call. With `vsync` this can include waiting for the display. |
| captured -> presented | The total that the spec limits: 16 ms median, 25 ms p95 |
| composed -> presented | The same, plus capture |

- **Percentiles** use the nearest-rank method: p95 is the smallest measured value that at least 95% of the frames do not exceed. The stages' percentiles do not add up to the total's, because they come from different frames.
- **frames** is the number of frames that have both timestamps. A dash means there were none.
- **Dropped, replaced by a newer frame:** two frames were waiting, so both were decoded and only the newer was shown.
- **Held back:** two compressed frames were already waiting, so the host paused before capturing. Compressed frames are never dropped, because each needs the one before it. A high count means the viewer cannot keep up: the latency then applies to the achieved frame rate, not the requested one.
- **Achieved fps** can be below the limit simply because the desktop changed less often. Compare it with the rate of the motion window.
- The **target line** does not change the exit code. Only errors do.

The CSV has one row per encoded frame, warm-up included. Times are nanoseconds on the machine's QueryPerformanceCounter clock, and a time that was not recorded is empty. `measured` is 1 for the frames used in the report, chosen by capture time.

## What loopback does not measure

- **The network.** There is none. A real connection adds its own delay, plus packet pacing and error correction.
- **Light leaving the screen.** `presented` means that the `Present` call returned. Add `--wait-gpu` to take that time once the GPU has finished the frame, which is the truer figure and the one to compare with the target. Composition, scan-out and the panel's response come after it. Only a camera or a light sensor can measure those.
- **Exact GPU completion.** The GPU may still be working on a frame when a timestamp is taken, so part of one stage's cost can show up in the next.
- **Two separate machines.** Here one GPU encodes, decodes and draws at the same time, which can be slower than the real case. It also hides that the other machine's encoder or decoder may be faster or slower.
- **Desktop images that were skipped.** If Windows composed several images between two captures, only the newest is seen and the others are not counted.
- **Input, audio and picture quality.**

The motion window shares the GPU too. It costs a few texture copies per refresh, which is small but not zero. `--no-motion` removes it, but then frames arrive only when something else on the desktop changes. With `--fps` below the refresh rate, the captured image can already be up to one refresh old, and that shows in composed -> captured. `--fullscreen` covers the display with the stream; capture still sees the motion window beneath it.
