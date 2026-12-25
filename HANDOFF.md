# Handoff: Tether

Last updated 2026-12-25, at commit 4b23726 on `main` (clean tree, local only, no remote).
Read this first, then [SPEC.md](SPEC.md) for decisions and [tasks/todo.md](tasks/todo.md) for acceptance criteria. If this file disagrees with the code or `git log`, trust those.

## What this is

One Windows app in Rust, installed on both of the user's machines, for low-latency remote desktop. It combines the features of Sunshine (host), Moonlight (viewer) and TailRemote (remote access). Latency is the top priority. "Tether" is a working name. Private use only, and no code is copied from those projects.

| | PC | Laptop (where this repo lives) |
|---|---|---|
| CPU | Ryzen 7 9800X3D | Core i7-13700H |
| GPU | Radeon RX 9070 XT | Iris Xe |
| Display | "2K" (assumed 2560x1440), 280 Hz | 2880x1800, 90 Hz |
| Encoders | `hevc_amf`, `av1_amf`: **never run** | `hevc_qsv` only (no AV1 encode) |
| Access | Only the user can run things there | Direct |

## Where things stand

There is **no usable app yet**: only libraries, a benchmark and a pairing tool.

| Task | State |
|---|---|
| T1 workspace, T2 capture, T4 decode/present, T6 packets + error correction, T7 discovery + pairing | Done |
| T3 encode, T5 benchmark | Done on the laptop; waiting for the PC |
| T2b portrait displays | Open: a rotated display returns `Unsupported` |
| **T8 video over the network** | **Next, not started** |
| T9 to T24 | Not started |

At the last commit, 117 tests passed and clippy and fmt were clean.

### Measured on the laptop
Loopback, one GPU doing both sides, HEVC 2880x1800 at 90 fps, clock stopped when the GPU finished:
- Capture to present: 11.9 to 12.7 ms median, 14.9 to 15.4 ms p95 (targets 16 and 25). Encode is about 7 ms of it.
- 2560x1440 encode reached about 157 to 180 fps, so the laptop cannot fill 280 Hz.
- Error correction and encryption: 0.04 ms to send a 73 kB frame, 0.26 ms to receive it with 20% loss.

### Waiting on the user
1. Run `pc-benchmark.cmd` from `dist/tether-bench.zip` on the PC, and copy its `results` folder to `docs/benchmarks/pc`. It is the first test of the AMD encoder and decides HEVC or AV1 for PC to laptop. AMF can reject settings without reporting an error, so read `log.txt` as well.
2. Pair the two machines with `devices.exe` from the same kit. So far only two instances on the laptop have been paired.
3. By hand, while `capture_stats` runs: a resolution change, a UAC prompt, Win+L.

The user was last asked whether to start T8 and has not answered. T8 need not wait for the PC: start with HEVC and allow AV1 later.

## Commands

```powershell
powershell -ExecutionPolicy Bypass -File scripts/setup.ps1   # FFmpeg + libclang into third_party/, pinned by checksum
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
cargo run --release -p bench -- loopback --wait-gpu --fullscreen
cargo run --release -p net --example devices                 # prints help
powershell -ExecutionPolicy Bypass -File scripts/package-bench.ps1   # rebuilds dist/tether-bench.zip for the PC
```

Ignored tests: `long_run` and `cost_per_frame` (proto), `two_devices_see_each_other_and_leave` (net, real multicast), `animates` (bench). Hardware tests open small windows.

## Code map

| Crate | Contents |
|---|---|
| `crates/media` | `Gpu`, `capture::Capturer`, `encode::Encoder`, `decode::Decoder`, `present::Presenter`, `clock`. Examples: `capture_stats`, `encode_stats`, `play` |
| `crates/proto` | `packet::{Sealer, Opener, Secret}`, `fec::{Splitter, Joiner}`. No I/O, no unsafe |
| `crates/net` | `Node` (one UDP port, accepts and dials), `Session`, `Store`, `discovery::Discovery`. Example: `devices` |
| `tools/bench` | Loopback benchmark. `loopback.rs` is the model for the host and viewer threads |

`host`, `viewer`, `input`, `audio` and `app` from the spec do not exist yet. Create each when its task needs it.

## Facts that are easy to get wrong

**Media**
- Host and viewer each need their own `Gpu`. Windows allows one `Capturer` per display per process.
- A `CapturedFrame` texture is valid only until the next `next_frame`.
- Never drop an encoded frame: each one references the previous. Drop before encoding or after decoding.
- After any decode error, `Decoder` refuses everything until a keyframe. It may not notice a lost AV1 frame, so the network layer must detect gaps and ask for a keyframe.
- Call `Presenter::ready`, then present the newest frame. `present` returns `None` if nothing was shown.
- `Present` returns before the GPU finishes. Use `--wait-gpu` for honest numbers.
- V-sync timing in the benchmark leaves out the wait for the refresh. Immediate mode is the intended default.
- Colour is BT.709 limited range with left-sited chroma, on both sides.
- Quick Sync uses VBR with a large buffer on purpose: CBR disables `low_delay_brc`, and a one-frame buffer makes large keyframes fail.
- The process must be per-monitor DPI aware.

**Protocol and network**
- A datagram is at most 1200 bytes, to fit Tailscale's 1280 MTU.
- Each direction needs its own `Secret` and exactly one `Sealer`, or nonces repeat.
- `Joiner` returns frames in completion order, not id order, and cannot see a frame of which nothing arrived.
- Trust is the certificate hash (`DeviceId`), never the name. Pairing is mutual.
- IPv4 only. UDP port 48710.
- Keys are encrypted for the signed-in Windows user (DPAPI), so a service cannot read them before sign-in. T15 must solve this.
- TLS uses `aws-lc-rs` for post-quantum key exchange; media packets and pairing proofs use `ring`.

**Tooling**
- The Rust crates `shiguredo_amf` and `shiguredo_vpl` are Linux-only, so encoding goes through FFmpeg.
- `egui-directx11` 0.13 targets egui 0.35. Pin egui and eframe to 0.35 for T13 and T14.
- `windows` is 0.101 and rustls is 0.23. Check signatures in `~/.cargo/registry`.

## Starting T8

Accept (from todo.md): PC to laptop and laptop to PC; paced sending; reconnects after a network drop. Verify with benchmarks on wired LAN and Wi-Fi, both directions.

Proposed design, not yet agreed or built:
1. Media on its own UDP socket. Agree on the port over `Session::control`.
2. Derive one 32-byte secret per direction with `connection.export_keying_material`.
3. The viewer sends the first authenticated packet, so the host learns its real address and firewalls open.
4. Put size, keyframe flag, codec and timestamps in front of the encoded bytes, before `Splitter`.
5. Run capture/encode and decode/present on their own threads as in `loopback.rs`; keep Tokio to control traffic.
6. Estimate the clock offset between machines, or cross-machine latency cannot be measured.
7. Request a keyframe over control on a gap. Tuning loss recovery and bitrate is T9.
8. Ship a runnable tool in the PC kit, since the user has to test the other end.

## Working with this user

- Wants the plan followed in order, and to be told plainly what works and what does not.
- Asked for parallel agents in Phase 1. Agents worked in git worktrees and were reviewed before merging. Don't spawn agents unless asked.
- Approved: the plan, egui, Tailscale as a separate install, private use, support for all resolutions.
- Ask before installing drivers or services, changing firewall rules, or pushing anywhere.
