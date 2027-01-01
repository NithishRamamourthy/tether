# Handoff: Tether

The latest release is 0.4.11, and the code is at 0.4.12, which is not released. Release files come from `scripts/package.ps1` and the workflow below.
The [README](README.md) says what each version brought. The states and measurements under "Where things stand" are from 0.4.0 (2026-12-26) unless they say otherwise. The code map and the facts below it are current.
Read this first, then [SPEC.md](SPEC.md) for decisions and [tasks/todo.md](tasks/todo.md) for acceptance criteria. If this file disagrees with the code or `git log`, trust those.

## What this is

One Windows app in Rust, installed on both of the user's machines, for low-latency remote desktop. It combines the features of Sunshine (host), Moonlight (viewer) and TailRemote (remote access). Latency is the top priority. It is public under the MIT licence, and no code is copied from those projects.

| | PC | Laptop (where this repo lives) |
|---|---|---|
| CPU | AMD | Intel, 13th generation |
| GPU | AMD, encodes AV1 | Intel, built in |
| Display | 2560x1440, 280 Hz | 2880x1800, 90 Hz |
| Encoders | `hevc_amf`, `av1_amf`: both work | `hevc_qsv` only (no AV1 encode) |
| Access | Only the user can run things there | Direct |

## Where things stand

New in the code for 0.4.12: clicks and keys are sent a second time, pairing by QR code, and the PC in a web browser (`crates/web`). Automatic tests only, with a stand-in for the PC and real browsers on GitHub. **Nothing of it has run on a real PC, phone or TV.**

`tether.exe` without arguments opens the window; `tether host` and `tether view` do the same from a terminal. The look is "Dusk", which the user chose; see [DESIGN.md](DESIGN.md). Both directions work over Wi-Fi and are measured (see T8 in `tasks/todo.md`): laptop to PC 9.2 ms median and 15.5 ms p95, PC to laptop 4.8 and 8.2 ms. **Open: short clusters of 115 ms freezes on Wi-Fi**, probably network scans. A wired connection is untried. The other measurements ran with both ends on the laptop.

| Task | State |
|---|---|
| T1 to T7, T9 loss recovery | Done |
| T8 video, T10 input, T11 pointer, T12 sound | Built and tested on the laptop alone; checks with both machines are open |
| **T12b second monitor** | The main use. Built, and used briefly with the real driver; see `tasks/todo.md` |
| T13 main UI | Built. Pairing, connecting, settings, tray and quitting tested with two copies on the laptop. Open: the tray menu by hand, both machines, and the second monitor from the window. Moonlight and Sunshine settings that Tether lacks come later, each only once it does something |
| T2b, T14 to T21, T24 | Built by five agents on 2026-12-25, reviewed and merged. Automatic tests only: **no real service, installer run, mode change, sleeping machine, Tailscale, gamepad or second machine yet**. `tasks/todo.md` lists what is open for each |
| New Home, Start with Windows, Pause | Built and tried with two copies on the laptop |
| Shared mouse and keyboard | Built. Tried on the laptop with `crates/mouse/examples/stand_in.rs` and with two copies: crossing both ways, keys, Q, Z, silence, starting by itself. **Open: two real machines, the service's agent, games, displays of different scales, several others around one PC, gamepads that go along, phones and TVs as neighbours** |
| Display driver | Installed on a real PC with an AMD card on 2026-12-31, with 0.4.9: it crashed the graphics driver. Since 0.4.11 it is installed with one display and Direct3D 11. **Open: whether that cures it** |
| Phone's screen on the PC | Built, never run: Android records, `crates/android/src/{shown,encoder}.rs` and `Showing.kt` send it with `stream::serve`, and the PC uses its usual viewer. **Open: everything on a real phone** |
| T22 security review | Code read and packages audited. The running service is still to be checked |
| T23 soak and tuning | Not started; needs both machines |

### Measured on the laptop, streaming to itself through the real network path
- 2880x1800 at 90 fps, 58 Mbit/s: 14.0 ms captured to presented (median, GPU finished), 17.1 ms p95.
- Simulated 2% loss: longest freeze 19 ms, nothing beyond repair. 20 Mbit/s limit: 40 ms.
- Input: 0.6 ms (keys) and 1.5 ms (mouse) from the viewer to its injection on the host, medians.
- Sound: about 18 ms buffered on the real device. A simulated half hour with 150 ppm of drift stayed at 13 ms.

### Measured on the laptop
Loopback, one GPU doing both sides, HEVC 2880x1800 at 90 fps, clock stopped when the GPU finished:
- Capture to present: 11.9 to 12.7 ms median, 14.9 to 15.4 ms p95 (targets 16 and 25). Encode is about 7 ms of it.
- 2560x1440 encode reached about 157 to 180 fps, so the laptop cannot fill 280 Hz.
- Error correction and encryption: 0.04 ms to send a 73 kB frame, 0.26 ms to receive it with 20% loss.

### Measured on the PC
Same loopback, 2560x1440 at 280 fps, one run each ([details](docs/benchmarks/README.md)):
- HEVC: 3.6 to 3.7 ms median and 4.2 ms p95, no frame dropped. Encode is 2.3 ms.
- AV1: 3.9 to 4.2 ms median. One of the two runs reached only 193 fps, cause unknown.
- Decision: HEVC in both directions. AV1 stays available for PC to laptop, but its picture quality has not been compared.

### Still to check by hand
1. Measuring over a cable, in both directions.
2. Between two machines: typing, Win key, Alt+Tab, a game, pointer shapes, and switching the output device during sound.
3. While streaming: a resolution change, a UAC prompt, Win+L.

### Open question
After the host's pointer was hidden and shown again, normal mouse movements once stopped reaching the viewer's window. The suspect was unregistering raw input, so it now stays registered. **Not yet confirmed**: the laptop locked first. To check: play a game that hides the pointer, close it, and see whether the mouse still works.

## Commands

```powershell
powershell -ExecutionPolicy Bypass -File scripts/setup.ps1   # FFmpeg + libclang into third_party/, pinned by checksum
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
cargo run --release -p bench -- loopback --wait-gpu --fullscreen
cargo run --release -p tether -- help
cargo run --release -p audio --example devices               # sound through the real devices, inaudible
powershell -ExecutionPolicy Bypass -File scripts/package.ps1   # rebuilds dist/tether.zip and the .msi (Python 3.12)
```

Ignored tests: `long_run` and `cost_per_frame` (proto), `two_devices_see_each_other_and_leave` (net, real multicast), `animates` (bench), `real_browsers_show_the_picture` (web, needs Node and browsers with their drivers), and several that read or change the real PC (clipboard, panel, audio). Hardware tests open small windows.

To test both ends on one machine, give each its own folder in `TETHER_FOLDER`, both the same `TETHER_PORT` if Tether already runs there, and run `tether view 127.0.0.1 --hide-from-capture --mute`. `bench motion` gives it something to show, `--simulate loss=2,mbps=20` makes the network bad, and `cargo run -p input --example echo` checks the input's round trip (use `--windowed`). These take the keyboard and mouse, so not while the user is working.

### On GitHub

`.github/workflows/build.yml` builds both apps and tries the page for browsers in Chrome, Edge and Firefox. It is started by hand on the page Actions or by pushing a branch named `build`. The repository is public, so these builds are free. Without the secret `TETHER_KEYSTORE`, its APKs have a key of their own each time, and cannot update an installed app.

The secret is the file that signed the releases until 0.4.0, as Base64. The apps of 0.4.9 and 0.4.11 have temporary keys. In PowerShell on the PC that has it:

```powershell
[Convert]::ToBase64String([IO.File]::ReadAllBytes('PATH\TO\debug.keystore')) | Set-Clipboard
```

Then on GitHub: Settings, Secrets and variables, Actions, New repository secret, with the name `TETHER_KEYSTORE`. The build fails if it is another key than that of those releases. Never put the file or its text into the repo or a message.

### Android

An `env.sh` outside the repo sets everything up; nothing is installed system-wide.

```
export CARGO_BUILD_JOBS=4 CARGO_TARGET_DIR=target/android
cargo ndk -t arm64-v8a -t x86_64 -t armeabi-v7a -P 29 -o android/app/src/main/jniLibs build -p android --release
cd android && gradle.bat assembleRelease testDebugUnitTest
```

`crates/stream` holds what both viewers share, `crates/android` the Rust side of the app, `android/`
the Kotlin side. Plan and state: `tasks/android.md`. A local build signs the APK with
a `debug.keystore` that is not in the repo. Updates only install over the app with that same key, so
keep a copy of it, outside the repo. TV interface: `tasks/tv.md`.
The look is "Dusk landscape", see the end of `DESIGN.md`; built on 2026-12-26,
tested in the emulator only. Reading QR codes (`Scan.kt`) is tested without a camera: `crates/net/src/ticket.rs`
makes the code in `android/app/src/test/resources/code.txt`, and the phone's reader reads it.
From the emulator this machine is `10.0.2.2`. Unset `CMAKE` again before building for Windows.

## Code map

| Crate | Contents |
|---|---|
| `crates/media` | `Gpu`, `capture::Capturer`, `encode::Encoder` (HEVC, AV1, and H.264 for browsers), `decode::Decoder`, `present::Presenter`, `opus`, `handoff::Handoff`, `clock`. Examples: `capture_stats`, `encode_stats`, `play` |
| `crates/proto` | `packet::{Sealer, Opener, Secret}`, `fec::{Splitter, Joiner}`, `wire` (all messages). No I/O, no unsafe |
| `crates/net` | `Node` (one UDP port, accepts and dials), `Session`, `Store`, `discovery::Discovery`, `ticket` (QR codes for pairing), `web` (the certificate for browsers), `media` (sealed UDP), `control` (messages on QUIC) |
| `crates/host` | `serve(session, options)`: one thread each for video, sending, receiving, sound and the pointer. `rate.rs` chooses bitrate and parity |
| `crates/monitor` | The virtual display: installs the driver, edits its settings, `attach`, `detach`. `host/src/second.rs` decides when, asks for administrator rights, runs a guard process that removes the display if the host dies, and brings the display back when Windows drops it. `removal.rs` tells that apart from a person's removal, so people's removals must go through `monitor::remove` |
| `crates/web` | The PC in a web browser: `door` (who may come in), `http`, `show` (one browser: WebRTC on one side, `stream::Link` on the other), and the page in `src/page`. `app/src/backend/browsers.rs` runs it with a host of its own. Its tests have a WebRTC client and a stand-in for the PC, and run on Linux too. `real_browsers_show_the_picture` is run by GitHub with Chrome, Edge and Firefox. **Open: a real PC, its encoders in H.264, phones, iPads, HEVC in a browser** |
| `crates/mouse` | One mouse and keyboard for several devices, one connection each (`tether-mouse/1`): `hands` (hooks, runs on its own thread), `desk` (who has the mouse, and what other hands do here), `layout` (edges), `pads` (gamepads, in QUIC datagrams), `field` (files at the edge). The messages are in `proto::mouse`. The others stand around one PC and know nothing of each other, so older versions, phones and TVs (`stream::guest`) can be among them. Whoever shares already lets nobody else in, so that no ring can form. `app/src/mice.rs` starts, accepts and reconnects; the window and the agent each have one |
| `crates/stream` | What the Windows and Android viewers share: `link` (one connection), `assembler`, `sync`, `order` (`Outbox`/`Inbox`: input in order over UDP, clicks and keys twice), `jitter` and `sound`, `clock`, `handoff`, `typing`. Example `hear`: a stand-in PC that only prints input, and can show one HEVC picture |
| `crates/viewer` | `run(...)`: window, `controls.rs` (hook, raw input, pointer), `render.rs`, reconnecting in `lib.rs` |
| `crates/android` | The Rust side of the Android app: `app`, `play`, `video` (MediaCodec), `sound` (AAudio), `others` (who may work here, and the remote for a TV), `shown` and `encoder` (this phone's screen on a PC), `bridge` (JNI) |
| `crates/input` | `Injector`, `keys`, `cursor`, `touch`, `gamepad` (XInput, and ViGEmBus on the host) |
| `crates/audio` | `programs` (records programs before the volume applies; the output device is only the fallback, because its recording is as quiet as the PC), `capture`, `playback`, `Sound` (decoder and jitter buffer) |
| `crates/clipboard` | `board` (Windows' clipboard), `link` (requests on the connection), `files` and `names` (what may be read and created), `object` (what Explorer pastes), `pace` (keeps transfers from delaying the video) |
| `crates/panel` | What a phone's panel shows and does. `MESSAGES.md` has the messages, `source.rs` runs one thread per topic. Runs as `tether panel`, always with the rights of the signed-in user |
| `crates/app` | The `tether` program: window, `backend`, `service` and `agent` (before sign-in), `install`, `rights` and `vault` (access lists, keys of the agent), `tailscale` |
| `tools/bench` | Loopback benchmark. `loopback.rs` is the model for the host and viewer threads |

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
- NVENC (`hevc_nvenc`) needs driver 570 or newer with this FFmpeg. `delay=0` is a must, or it holds frames back, and a `gop_size` of 0 would make every frame a keyframe. **Not yet tried on a real NVIDIA PC.** AV1 is not offered there.
- The process must be per-monitor DPI aware.
- Windows allows one capture of a display per process. `media/src/hub.rs` lets several viewers share it: whoever waits first captures for all. Each viewer has its own encoder. `app/src/share.rs` allows four. **Not yet tried with two real viewers.**

- FFmpeg can change a running bitrate for Quick Sync and NVENC only, and that costs a keyframe. For AMD the encoder restarts. So `Steps` makes few, coarse changes.

**Input and sound**
- While a viewer controls a machine, `host/src/speaker.rs` makes Steam's virtual speaker the usual output there, and a guard process restores the old one if the host dies. With a second monitor this happens only without any other output. A power cut leaves the virtual one as the usual device until the next session ends.
- Programs that play already may stay on their old device. So the recording covers all programs first, and only the device if that stays silent. Recording just the virtual speaker lost them in a test.
- The driver is Valve's and must not be in our releases. `audio/src/speaker.rs` installs it from Steam's folder; the .msi does that by itself. Its installation has never run: the laptop had the driver already.
- Recording the programs can deliver silence without an error. `capture.rs` then compares with the volume mixer (`meters.rs`) and records the device instead. `tether sound` shows both. With 0.1.3, sound works between the PC and the laptop, as the other session heard from the user on 2026-12-25.
- Everything we inject carries `input::TAG`, and the viewer ignores it. Otherwise two ends on one machine would loop.
- The keyboard hook and window procedure run on the window's thread and can be re-entered, so `Controls` uses only `Cell`s.
- A hidden pointer on the host switches the viewer to raw movements. On a single machine this latches, because the viewer then hides the pointer itself.
- Num Lock, Pause and right Shift need special scan codes (`keys.rs`).
- A PlayStation controller of a phone or TV is a DualShock 4 for the host's programs (`gamepad/vigem.rs`). It is sent as one only after the host's `Abilities` said so, and its first change is `PadChange::PlayStation`. Checked against the driver's source, **never run with the real driver**. XInput does not know such a pad, so games that know only XInput need Steam's translation, or the app's choice "Xbox".
- The driver takes a state of a DualShock 4 only while Windows waits for one. It then says "no more items", which is no failure (`PadError::Unread`).
- Of an animated pointer only the first picture is sent.
- Windows ignores injected input while an elevated program is in front, unless the host is elevated.

**Shared mouse**
- Exactly one PC has the mouse after it has crossed once. The other swallows its own input and sends it. Only the one that has it checks the edge.
- Windows does not call the keyboard hook of a program that is in front and registered for raw input. winit registers, so `hands.rs` takes that back. Without this, keys are lost only while Tether's own window is in front.
- Silence for 2 seconds gives both their own mouse back. Close code 0 means that a person stopped it, so nobody reconnects.
- Viewing ends the shared mouse, and it starts again afterwards by itself.
- Pausing a stream only makes the viewer silent. The host then stops video, sound and held keys by itself, so older hosts work too.
- The agent never touches the clipboard itself, here as well: `tether clipboard` does.

**Second monitor**
- The driver (Virtual Display Driver 26.12.3) is in `third_party/vdd`, fetched by `scripts/package.ps1`, and must lie in `driver/` beside `tether.exe`. Hashes are in `monitor/src/driver.rs`.
- It is installed with one display and with Direct3D 11 (`settings.rs`). Until 0.4.9 it was four displays with the driver's new Direct3D 12, and the user's AMD graphics driver crashed at every installation. The first try ended in a driver timeout, the second froze Windows. **Which of the two was the reason, if any, is not known yet.** So `install` tries once per start of Windows (`note_try`), and only removes what an earlier try has left.
- Never send the driver `RELOAD_DRIVER`: it takes the pipe's handle for one of its own objects and crashes (its issue 545). It reads its settings only when it starts.
- Its display counts as plugged in from installation on. So only the layout without it is saved in Windows, and the one with it is applied without saving.
- The viewer moves its own pointer to the host's position instead of drawing one, and starts without taking keyboard and mouse.
- The laptop has an older copy of this driver (11.30.4.434, installed on 2026-10-31, disabled), not from Tether. "Install" would replace it and keep its settings as `vdd_settings.before-tether.xml`.
- `HardwareCursor` must stay on in the driver's settings, or the pointer is painted into the picture.
- Both machines need the same kit: the session protocol was version 3 then (`tether-session/3`), and is 5 now, which still talks to older ones.

**Protocol and network**
- What a viewer asks for (`Control::Look`) and what a host can take (`Control::Abilities`) goes over the control stream, and only from `tether-session/5` on. `InputEvent::Touch`, `Pen` and `PenAt` make an older host drop the whole packet, so they are sent only after `Abilities`.
- `cable.rs` gives addresses on a cable a head start of 150 ms. Android shares USB as an ordinary network.
- A datagram is at most 1200 bytes, to fit Tailscale's 1280 MTU.
- Each direction needs its own `Secret` and exactly one `Sealer`, or nonces repeat.
- `Joiner` returns frames in completion order, not id order, and cannot see a frame of which nothing arrived.
- Trust is the certificate hash (`DeviceId`), never the name. Pairing is mutual.
- IPv4 only. Control on UDP port 48710; media on a port the host picks per session. The viewer sends first, so only the host needs a firewall rule for UDP. Browsers use TCP port 48711 for the page, with a rule of its own that is added when the user turns that on, and UDP on a port for each session.
- Reading a control message must not be cancelled halfway, so it has its own task.
- Do not poll a UDP socket with a short timeout: Windows can lose the packet that arrives just then.
- The user's keys are encrypted for the signed-in Windows user (DPAPI). The service's agent has its own copy in `%ProgramData%\Tether`, protected by that folder's access list (`app/src/vault.rs`).
- TLS uses `aws-lc-rs` for post-quantum key exchange; media packets and pairing proofs use `ring`.

**HDR and sharp colours**
- A stream describes itself: P010 with PQ is HDR, and a picture at least twice as high as stated has two halves (`encode/look.hlsl`, put together in `present.hlsl`). Nothing else says so.
- With HDR the capture is linear 16-bit floats, where 1 is 80 nits. One capture serves all viewers, so a single viewer without HDR turns it off for all (`hub.rs`).
- If the encoder refuses a look, the host goes on without it and tells the viewer (`Shared::refuse_look`).

**Clipboard, matching, service**
- On a session's connection, every incoming two-way stream after the control stream belongs to the host's clipboard. Nothing else may call `accept_bi`.
- The clipboard is off when a machine views itself, at whatever address, since both ends would share one. So it can be tried only with two machines.
- It must never run with the rights of the system: it would read files that the user may not. The agent sets it off, and `host::stream` checks again.
- With the service on, `tether clipboard` runs as the signed-in user and does the clipboard for the agent. The two talk through `net/src/local.rs`. The agent only passes bytes on (`clipboard/src/bridge.rs`).
- Cut files go to the recycle bin only after the other end has acknowledged every one and a new walk finds nothing else (`Listing::is_whole`). Through the helper that acknowledgement means nothing, so `ONLY_COPY` is set there.
- From `tether-session/5` on (`Session.more`), an unknown control message is ignored. New ones need no new version, but must not be sent to older ones.
- `Successor` in `host/src/video.rs` opens the next encoder on its own thread, so that a change of quality does not stop the picture.
- An older copy's files are served only to a paste that had already listed them.
- Control tags: 7 Ctrl+Alt+Del, 8 rumble and missing gamepad driver, 9 a note for the viewer.
- `host::Options` in `app/src/agent.rs` names every field on purpose: each new one needs a decision about running with all rights.
- With the service on, the window never takes the port. It asks the agent through a pipe.
- A mode change is never saved in Windows. `host/src/matching.rs` starts a guard process first, which restores the layout if the host dies.
- `scripts/msi.py` builds the .msi with Python's msilib. Windows Installer copies the files; `tether msi add` and `remove` do the firewall and the service. The .msi and Install.cmd refuse to change each other's installation, except that the .msi may take over from Install.cmd.
- To undo the service by hand, see the end of this file.

**Panel**
- `app/src/deck.rs` only passes bytes between the phone and `tether panel`. It may run as the system, so it must never understand them.
- `tether panel` refuses to run as the system or raised to administrator. The service starts it with the user's token.
- What is allowed is checked in `source.rs` and `actions.rs` at the moment of the action, from `panel.json`, which only the window writes.
- Claude's sign-in must not be used: Anthropic forbids it. `ai/claude.rs` reads percentages that Claude leaves in two undocumented files.
- Discord undoes a mute when we disconnect, so its topic goes on while the panel is open.
- Stand-ins: `crates/net/examples/panel.rs` is a PC with made-up data for the app, `ask.rs` a phone for the PC.

**Tooling**
- Each new path of a listening program brings up a Windows Firewall prompt, which only the user should answer. The laptop's Wi-Fi is marked public.
- The Rust crates `shiguredo_amf` and `shiguredo_vpl` are Linux-only, so encoding goes through FFmpeg.
- `egui-directx11` 0.13 targets egui 0.35. Keep egui and eframe at 0.35.
- `windows` is 0.101 and rustls is 0.23. Check signatures in `~/.cargo/registry`.

## Undoing the service and the installation by hand

Only if "Remove" and "Uninstall" fail. In a terminal with administrator rights:

```powershell
sc.exe stop Tether
sc.exe delete Tether
```

Then delete `%ProgramData%\Tether`, `%ProgramFiles%\Tether`, the firewall rules "Tether (incoming)" and "Tether in a browser (incoming)", `Tether.lnk` in the common Start menu, and `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Tether`. The value `SoftwareSASGeneration` in `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System` goes back to what `HKLM\SOFTWARE\Tether` notes as `SoftwareSASGenerationBefore` (4294967295 means: delete it); then delete that key too. In safe mode the service does not start.
