# Spec: Tether (working name) — V1

Status: approved 2026-12-25

## Objective

One Windows app, written in Rust, installed on both the PC and the laptop. Either machine can view and control the other. Low latency takes priority over every other quality.

It combines what the three reference projects do:

| Source | What we take from it |
|---|---|
| Sunshine | GPU capture, hardware encoding, audio capture, input injection, gamepad emulation |
| Moonlight | Hardware decoding, low-latency presentation, frame pacing, loss recovery, stats overlay |
| TailRemote | **One-click virtual display: the viewer as a second monitor (main feature)**, remote access over Tailscale or LAN, lock screen/UAC control, display matching, clipboard, file transfer, Wake-on-LAN |

### Second monitor

A main use, added 2026-12-25 because the first version of this spec left it out: the laptop becomes a real second monitor of the PC, with one click and the lowest possible delay.

- The host adds a virtual display in the viewer's own resolution and refresh rate, extends the desktop onto it and streams only that display.
- The PC's mouse and keyboard stay in use. The viewer draws the PC's pointer and does not capture the keyboard.
- When the viewer leaves or the host crashes, the virtual display goes away and the layout returns.

Windows needs a display driver for this. Candidate: Virtual Display Driver (MIT, signed releases). It is installed only with the user's consent.

### Target machines

| | PC | Laptop |
|---|---|---|
| CPU | AMD | Intel, 13th generation |
| GPU | AMD, encodes AV1 | Intel, built in |
| Display | 2K (assumed 2560x1440), 280 Hz | 2880x1800, 90 Hz |
| Encoder when hosting | AMD AMF (HEVC, AV1) | Intel Quick Sync (HEVC) |
| Decoder when viewing | D3D11VA | D3D11VA |

Neither machine needs NVIDIA support. It was added on 2026-12-30 for other PCs (NVENC, HEVC only), and has not run on a real one yet.

## Tech stack

### Framework: egui (eframe) for the UI, raw Direct3D 11 for the stream

The GUI framework must not sit in the video path. The stream gets its own Win32 window and D3D11 swapchain, so the framework only draws the device list, pairing, settings and in-stream overlay.

| Option | Verdict | Reason |
|---|---|---|
| **egui / eframe** | **Chosen** | Pure Rust, MIT/Apache, small. The same UI code can be drawn over our D3D11 stream through `egui-directx11`. |
| Slint | Runner-up | More polished look. GPL, royalty-free or commercial licence. No equally direct route to a D3D11 overlay was found. |
| Tauri | Rejected | WebView UI. Video would need a separate native window anyway, and the overlay would need a second UI system. |
| iced | Rejected | Built on wgpu, so sharing D3D11 decoder textures adds interop work. |

### Libraries

| Concern | Choice | Note |
|---|---|---|
| Windows APIs | `windows` | Capture, D3D11, input, audio, services |
| Encode and decode | FFmpeg (LGPL shared build): `hevc_amf`, `av1_amf`, `hevc_qsv`, `hevc_nvenc`, D3D11VA; for browsers also `h264_amf`, `h264_qsv`, `h264_nvenc` | Sunshine uses this route for AMD and Intel; Moonlight uses it to decode. The Rust crates `shiguredo_amf` and `shiguredo_vpl` support Linux only. |
| Control channel | `quinn` (QUIC, TLS 1.3) | Pairing, settings, clipboard, files |
| Media and input | Raw UDP, AES-GCM | Avoids QUIC congestion control delaying frames. Keys derive from the QUIC session. |
| Loss recovery | `reed-solomon-simd` | Forward error correction |
| Audio | WASAPI + Opus | |
| Discovery | `mdns-sd` | LAN only |

`egui-directx11` 0.13 targets egui 0.35 while eframe is at 0.38, so both are pinned to 0.35 until it catches up.

## Architecture

One executable with several roles, so a crash or stall in the UI cannot affect a stream.

```
tether.exe               UI: devices, pairing, settings
                         without the service also the host, and the page for browsers
tether.exe service run   Windows service: starts the agent, lock screen, UAC
tether.exe agent         Host: capture -> convert -> encode -> send; receives input
tether.exe view          Viewer: receive -> decode -> present; sends input
```

### Capability map

| Module | Responsibility | Depends on |
|---|---|---|
| `proto` | Packet formats, crypto, error correction | none |
| `media` | Capture, encode, decode, present | none |
| `net` | QUIC control, UDP media, discovery, pairing | `proto` |
| `input` | Keyboard, mouse and gamepad capture and injection | `proto` |
| `audio` | Loopback capture, Opus, playback | `proto` |
| `host` | Agent and service | all above |
| `viewer` | Stream window and overlay | all above |
| `web` | The PC in a web browser | `net`, `stream`, `proto` |
| `app` | egui UI and entry point | `host`, `viewer`, `web` |

### Latency rules

1. Frames stay on the GPU from capture to encode, and from decode to display.
2. Encoders run in lowest-latency mode, async depth 1, no B-frames, no lookahead.
3. No queue holds more than one frame. When late, drop the old frame and show the newest.
4. Send only when the desktop changes; send input immediately, never batched per frame.
5. Presentation uses a flip-model swapchain with tearing allowed. V-sync is optional.
6. The cursor is drawn by the viewer, so pointer movement does not wait for video.
7. Lost packets are repaired by error correction first; a new keyframe is the last resort.
8. Media threads run at raised CPU and GPU priority.
9. Every frame carries timestamps for each stage. No latency claim without a measurement.

## Commands

```
Setup:   powershell -ExecutionPolicy Bypass -File scripts/setup.ps1
Build:   cargo build --release
Test:    cargo test --workspace
Lint:    cargo clippy --workspace --all-targets -- -D warnings
Format:  cargo fmt --all --check
Run:     cargo run --release -p tether
Bench:   cargo run --release -p bench -- loopback
```

## Project structure

```
crates/{proto,media,net,input,audio,host,viewer,app}
tools/bench/       Latency harness
installer/         Windows installer
docs/decisions/    Architecture decision records
tasks/             Plan and task list
```

## Code style

`unsafe` stays inside small wrappers in `media`, `input` and `host`, each with a `// SAFETY:` note. Errors are typed, and there is no `unwrap()` outside tests.

```rust
/// Holds at most one frame. A newer frame replaces an unread one.
pub struct LatestSlot<T> {
    slot: Mutex<Option<T>>,
    ready: Condvar,
}

impl<T> LatestSlot<T> {
    /// Returns the frame that was dropped, if any, so callers can count it.
    pub fn publish(&self, frame: T) -> Option<T> {
        let dropped = self.slot.lock().replace(frame);
        self.ready.notify_one();
        dropped
    }
}
```

## Testing strategy

- **Unit:** packet parsing, error correction, crypto, pairing, pacing. Written test-first.
- **Fuzz:** every parser that reads network bytes.
- **Loopback:** the full pipeline on one machine, with injected loss, jitter and reordering.
- **Two machines:** a manual checklist and the benchmark at each checkpoint, in both directions.

## Boundaries

- **Always:** test before committing; measure latency before and after media changes; authenticate a peer before accepting input from it.
- **Ask first:** installing drivers or services, opening firewall ports, adding dependencies, changing the packet format after V1.
- **Never:** accept input from an unpaired device; expose a port to the internet through UPnP; log keystrokes or clipboard contents; copy source from the reference projects without settling the licence.

## Success criteria

Targets, not measurements. Phase 1 confirms or corrects them.

1. On wired LAN at 2880x1800, 90 fps, PC to laptop: capture to present is 16 ms or less at the median and 25 ms or less at p95.
2. On the same machines and settings, median latency is within 2 ms of Sunshine + Moonlight, or better.
3. With 2% random packet loss, video continues with no freeze longer than 100 ms.
4. It works in both directions from the same installer.
5. After a reboot, the user can connect and sign in from the Windows lock screen.
6. An unpaired device cannot see the screen, send input or read the clipboard.
7. A two-hour session has no crash, no growing memory use and no audio drift above 50 ms.
8. Second monitor: one click adds the laptop as an extra display of the PC at 2880x1800 and 90 Hz, with a delay within 2 ms of plain viewing. Disconnecting restores the layout.

## Out of scope of V1 (deferred)

This is the list from 2025-12-25. Some of it was built later, which each line says.

- macOS and Linux clients: not needed for these machines. Browsers can view a PC since 2027-01-01, see decision 15. Android phones and TVs were added later, see `tasks/android.md`.
- Compatibility with existing Sunshine or Moonlight installs: ties us to the GameStream protocol.
- HDR: adds colour work to every stage. Built in 0.4.9, between two Windows PCs and for the phone, and not tried on real screens yet.
- 4:4:4 colour: Sunshine offers no 4:4:4 mode for AMD, so small coloured text is slightly soft. Since 0.4.9 "Sharper colored text" sends the missing colour as a second half of the picture.
- Built-in Tailscale: the official Rust library is a preview, and its documentation called it unstable and insecure (v0.5.0 page; latest is 0.8.1).
- Microphone passthrough, multi-monitor, multiple viewers. Built: up to four viewers (0.4.2), switching between screens (0.4.7), the microphone through Steam's virtual one (0.4.9).

## Decisions (2026-12-25)

1. **Displays:** the PC monitor is 2K at 280 Hz. No resolution or refresh rate is hard-coded; any mode the encoder and decoder support must work, including odd sizes and portrait. The stream rate is capped by the viewer's display.
2. **Away-from-home access:** Tailscale, installed separately on both machines.
3. **Distribution:** first for private use, public since 2026-12-30. No code is copied from the reference projects.
4. **Trust:** a device is its TLS key, not its name. Pairing trusts both ways. The PIN is six digits and works once, for two minutes and three attempts.
5. **Cryptography:** TLS 1.3 with post-quantum key exchange enabled (`aws-lc-rs`) for control, AES-256-GCM (`ring`) for media with a new key every 2^24 packets, SPAKE2 for the PIN.
6. **Addresses:** IPv4 only for now, which covers LAN and Tailscale. Control uses UDP port 48710; each session's media uses a port that the host picks and announces.
7. **Codec:** HEVC in both directions. AV1 stays an option when the PC is the host. H.264 is for browsers only.
8. **Bad networks:** parity grows with random loss, and the bitrate falls when packets start to queue. The bitrate changes in few, coarse steps, because each step costs a keyframe, and on AMD a new encoder. A keyframe is requested only when repair fails.
9. **Pointer:** the viewer's own pointer takes the host's image, so it never waits for video. If a program on the host hides the pointer, raw movements are sent instead of positions.
10. **Sound:** Opus at 160 kbit/s in 5 ms slices, each packet with a copy of the slice before it. While a machine is controlled, its sound goes to Steam's virtual speaker if that is installed, so it is heard only at the viewer. Otherwise, as a second monitor and for a browser, the host stays audible.
11. **Clipboard and files:** only what was copied is offered, and it is sent when somebody pastes. The receiver asks for files by number, never by path, and one unsafe name refuses the whole list. Transfers slow down before they delay the video.
12. **Before sign-in:** only an installed copy in Program Files can add the service. Its agent has the rights of the system, so it never touches the clipboard or files, and only an administrator can let a new device in.
13. **Matching:** the real display changes first, the virtual one stands in if it cannot. Nothing is saved in Windows, and a guard process restores the layout.
14. **Gamepads:** ViGEmBus (retired, BSD-3). Tether only opens its page; the user installs it. It makes Xbox 360 pads, and DualShock 4 for PlayStation controllers on a phone or TV. It cannot make a DualSense.
15. **Browsers** (2027-01-01, asked for by the user): `crates/web` is a gateway in the window's process, off until the user turns it on. To the PC it is an ordinary viewer, so a browser pairs with the usual PIN, and the host decides what it may see and do. It has a host of its own on the loopback interface, never the service's: a browser's key has to lie where the user's other programs can read it, and with the service it would open the lock screen and permission prompts to them.
    - *To the browser:* HTTPS on TCP port 48711 with a certificate of its own, and WebRTC (`str0m`, ICE-lite) straight to the address that the browser used. No STUN, TURN or other server, and nothing in the router.
    - *Who gets in:* a browser keeps a random token in a cookie that scripts cannot read, and the PC keeps its hash. Before the token is found and the host has agreed, nothing of a browser's WebRTC offer is read, and no media port is open. Requests count only from the page itself (`Origin`, a header of our own, `SameSite=Strict`).
    - *What remains:* the certificate is not signed by anyone, so someone who controls the network can stand in between, unless the user compares the fingerprint. Programs of the same user can use a browser's key, but reach nothing with it that they could not reach before.
    - *Codec:* H.264, or HEVC where the browser decodes it in hardware. No clipboard, files or gamepads.
16. **QR codes** (2027-01-01): they replace typing and nothing else. The PC's code holds its id, the PIN and its addresses, and pairing is the same SPAKE2 as with typed digits, with the id pinned. A device without a camera shows a request with a secret of its own; a phone that has scanned both hands the PC's code over, and gets no access by that. `net/src/ticket.rs`.
17. **Clicks twice** (2027-01-01): a click, key or button that is still unconfirmed goes out again 2 ms later. Not at once, because what loses one packet on Wi-Fi often loses the next one too. Movements are not repeated that early.
