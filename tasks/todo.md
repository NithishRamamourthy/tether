# Tasks: Tether V1

Every task also requires: `cargo test --workspace`, clippy and fmt pass.
Sizes: S = 1–2 files, M = 3–5 files.

This list is from building V1 in December 2025 and says what was open then. What came later is in the [README](../README.md), and what is open in newer parts in [HANDOFF.md](../HANDOFF.md).

## Phase 1: Latency proof

- [x] **T1. Workspace** (S, no dependencies)
  - Accept: git repository, the crates Phase 1 needs (others are added when used), and FFmpeg fetched by `scripts/setup.ps1`
  - Verify: `cargo build --release` succeeds from a clean clone
- [x] **T2. Screen capture** (M, needs T1)
  - Accept: Desktop Duplication delivers D3D11 textures with timestamps; survives a resolution change; CPU never reads pixels
  - Verify: a 60-second run reports frame count, drops and capture time
  - Still to check by hand: a real resolution change, UAC prompt and Win+L while `capture_stats` runs
- [ ] **T2b. Portrait displays** (S, needs T2, T3)
  - Accept: a rotated display is captured upright through a GPU rotation pass; today it returns an error
  - Verify: `capture_stats` and the benchmark on a display set to portrait
  - Built on 2026-12-25; exact pixels checked on made-up pictures. Open: a display that is really turned
- [x] **T3. Hardware encode** (M, needs T2)
  - Accept: HEVC through AMF on the PC and Quick Sync on the laptop; GPU colour conversion; one frame in gives one frame out; AV1 on the PC is measured
  - Verify: output file plays correctly; encode time p50/p95 recorded on both machines
- [x] **T4. Decode and present** (M, needs T3)
  - Accept: D3D11VA decode, straight to a flip-model swapchain; newest frame wins; tearing and V-sync modes both work
  - Verify: live desktop mirror in a window on one machine
- [x] **T5. Benchmark** (M, needs T4)
  - One PC run per setting so far. The AV1 immediate run reached only 193 fps for an unknown reason
  - Accept: per-stage p50/p95/p99 as text and CSV; 2880x1800 at 90 fps; HEVC against AV1 where supported
  - Verify: results from both machines saved in `docs/benchmarks/`

### Checkpoint 1: go or no-go
- [x] Capture + encode + decode + present fits the 16 ms median target with room for the network
  - Laptop, HEVC 2880x1800 at 90 fps, one GPU doing both sides: 11.9 to 12.7 ms median, 14.9 to 15.4 ms p95 over four runs
  - PC, HEVC 2560x1440 at 280 fps: 3.6 to 3.7 ms median, 4.2 ms p95
- [x] Codec chosen: HEVC in both directions. On the PC it is slightly faster than AV1, and the laptop cannot encode AV1. The spec targets stay until T8 measures a real network
- [ ] You review the numbers before Phase 2

## Phase 2: Secure streaming

- [x] **T6. Packets and error correction** (M, needs T1)
  - Accept: versioned headers, AES-GCM with replay protection, Reed-Solomon recovery; malformed input returns an error, never a panic
  - Verify: unit tests plus a fuzz run on every parser
- [x] **T7. Discovery and pairing** (M, needs T6)
  - Still to check by hand: the same between the PC and the laptop, with `tether.exe` from the kit
  - Accept: devices appear on LAN; a one-time PIN pairs them through a password-authenticated exchange; keys stored with Windows DPAPI; guesses are rate limited
  - Verify: tests for wrong PIN, reused PIN, changed identity and unpaired connection
- [ ] **T8. Video over the network** (M, needs T5, T7)
  - Accept: PC to laptop and laptop to PC; paced sending; reconnects after a network drop
  - Verify: benchmark over wired LAN and Wi-Fi, both directions
  - Built. On the laptop alone, streaming to itself: 90 fps, 14.0 ms captured to presented (p50, GPU finished), and it reconnects by itself after the host is killed and restarted
  - 2026-12-25, laptop to PC, laptop on 5 GHz Wi-Fi, 239 s of ordinary use: captured to presented 9.2 ms p50, 15.5 p95, 25.5 p99 (without `--wait-gpu`, so decoding on the GPU is not included); no packets lost, one connection, one freeze above 100 ms (132 ms, while packets came late, cause unknown). Sound waited up to 39 ms, 2 gaps
  - 2026-12-25, PC to laptop, laptop on Wi-Fi, 301 s of ordinary use: captured to presented 4.8 ms p50, 8.2 p95, 18.0 p99 (without `--wait-gpu`); no packets lost, one connection, but 10 freezes above 100 ms (longest 122 ms), in two clusters about two minutes apart. No sound was received; unclear whether any was playing
  - Suspected cause of the freezes: Windows scanning for other Wi-Fi networks. Without Tether, 400 s of pings from the laptop to the router showed the same kind of clusters, 50 to 61 ms, three minutes apart. To try: turn off background scans and turn on media streaming mode (`WlanSetInterface`) while a session runs
  - Still to do with both machines: the runs over wired LAN and Wi-Fi, in both directions
- [x] **T9. Loss recovery and bitrate** (M, needs T8)
  - Accept: error correction adapts to loss; keyframe requested only when repair fails; bitrate falls before delay builds up
  - Verify: 2% loss test shows no freeze above 100 ms
  - Simulated for 20 s each: 2% loss, longest freeze 19 ms and nothing beyond repair; 20 Mbit/s limit, 40 ms; 10% loss, 161 ms once; 8 Mbit/s with 1% loss, 191 ms
  - AMD cannot change its bitrate while running, so the encoder restarts instead. Imitated on the laptop, that froze the picture for up to 145 ms per change

### Checkpoint 2
- [ ] Success criteria 1, 2 and 3 measured, including against Sunshine + Moonlight

## Phase 3: Remote control

- [ ] **T10. Keyboard and mouse** (M, needs T8)
  - Accept: absolute and relative mouse, scroll, scan codes, Win key and Alt+Tab capture; all keys released on disconnect
  - Verify: injection tests plus a manual check in a text editor and a game
  - Built. Injection tests pass for keys, buttons, wheels, exact positions and release at the end
  - Through a real stream on the laptop: 200 of 200 keys (median 0.6 ms) and 100 of 100 movements (1.5 ms) arrived; the Windows key and Alt+Tab stayed off the viewer's machine; with a hidden pointer, raw movements arrived
  - Unconfirmed: after the host's pointer was hidden and shown again, normal movements once stopped arriving. Raw input now stays registered, which should cure it, but the laptop locked before that could be tested
  - Still to do by hand: a text editor and a game, from the other machine. Check that the mouse still works after the game has closed
- [ ] **T11. Local cursor** (S, needs T10)
  - Accept: viewer draws the host's cursor shape without waiting for video; hidden when a game hides it
  - Verify: text, resize, custom and hidden cursors checked
  - Built. Tests copy the arrow, text, resize, hand, wait and cross pointers, and a custom one, without change
  - Still to do by hand: the same by eye from the other machine, and a game that hides it. An animated pointer stands still
- [ ] **T12. Audio** (M, needs T8)
  - Accept: system audio through Opus; small adaptive buffer; follows output device changes
  - Verify: 30-minute drift test stays under 50 ms
  - Built. Simulated for 30 minutes at 150 ppm either way: at most 13 ms, no gaps. On uneven Wi-Fi: 47 ms, 12 gaps. It also runs through the laptop's real devices
  - Still to do with both machines: a real half hour, and switching the output device
- [ ] **T12b. Second monitor** (M, needs T8, T11; the user's main use of TailRemote, missing from the first plan)
  - Accept: `tether view --second-monitor` adds a virtual display on the host in the viewer's resolution and refresh rate, extends the desktop and streams it; the host's own mouse and keyboard work on it, with the pointer drawn by the viewer; the layout returns after a disconnect or a crash. The one-click button comes with T13
  - Verify: PC to laptop at 2880x1800 and 90 Hz, delay within 2 ms of plain viewing; kill the host and confirm that the layout returns
  - Built on 2026-12-25, but **never run with the driver**: the Windows prompt on the laptop timed out. The user agreed to test there first. Next: `tether display install`, then `tether view --second-monitor`, check mode, position, pointer, removal, a killed host and a lost connection
  - Also done: `tether display remove` and `uninstall`, asked for by the user. Ordinary viewing checked again afterwards on the laptop alone: 90 fps, no regression
  - After a restart the display should stay off the desktop, because only the layout without it is saved. Check this too
- [ ] **T13. Main UI** (M, needs T8)
  - Accept: device list, pairing, connect, "Use as second monitor", quality settings and tray icon; keyboard navigable
  - Verify: pair and connect from a fresh state without the command line
  - Built on 2026-12-25 and tested with two copies on the laptop: wrong and right code, connect, disconnect, restart, tray, second start, quit, both bitrate lists. Open: by hand on both machines, and "Extend" with the real driver
- [ ] **T14. In-stream overlay** (S, needs T13)
  - Accept: shortcut shows latency by stage, fps, loss, bitrate, fullscreen and disconnect; costs under 0.5 ms per frame
  - Verify: benchmark with overlay on and off
  - Built: about 0.12 ms per frame while shown (debug build, Iris Xe). Open: a real session by hand, the PC, and as second monitor

### Checkpoint 3
- [ ] You use it as a daily remote desktop for a few days and report problems

## Phase 4: Full feature set

- [ ] **T15. Windows service** (M, needs T13)
  - Decide first: T7 encrypts the identity for the signed-in Windows user, so a service cannot read it before sign-in. Connecting at the lock screen after a reboot needs a store the service owns
  - Accept: starts at boot, launches the agent in the active session, follows user switching; clean uninstall
  - Verify: reboot, then connect without touching the host
  - Built: the service starts an agent with the rights of the system, which owns its keys in ProgramData and runs the sessions. **Nothing of it has ever run as a service.** Open: everything by hand. The clipboard helper with the user's rights came in 0.4.7
- [ ] **T16. Lock screen and UAC** (M, needs T15)
  - Accept: view and control both screens; Ctrl+Alt+Del can be sent
  - Verify: unlock and approve a UAC prompt remotely on both machines
  - Built, never tried. Ctrl+Alt+Shift+End or Delete sends Ctrl+Alt+Del
- [ ] **T17. Display matching** (M, needs T13)
  - Accept: host switches to the viewer's resolution and refresh rate, using a virtual display when needed; original layout is always restored
  - Verify: kill the agent mid-stream and confirm the layout returns
  - Built: real mode first, then the virtual display. A guard process restores the layout. No display has really been changed yet
- [ ] **T18. Clipboard** (S, needs T13)
  - Accept: text and images both ways, no echo loops, can be disabled, size limit enforced
  - Verify: unit tests plus manual copy in both directions
  - Built and tested with Windows' real clipboard on a hidden desktop. Open: two machines
- [ ] **T19. File transfer** (M, needs T18)
  - Accept: drag and drop with progress and cancel; transfers never delay video; unsafe paths rejected
  - Verify: hash match on a 5 GB file while benchmarking the stream; path traversal tests
  - Built as copy and paste of files and folders: 5.4 GB arrived intact over loopback. Open: beside a live stream over Wi-Fi. Dropping files on the viewer came in 0.4.7
- [ ] **T20. Gamepad** (M, needs T10)
  - Accept: viewer's controller appears on the host as an Xbox pad, with rumble; driver installed only with consent
  - Verify: play a game for 15 minutes
  - Built with XInput and ViGEmBus, which the user installs from its own page. Never tried with a real pad or the driver
- [ ] **T21. Wake and remote access** (M, needs T13)
  - Accept: Wake-on-LAN; Tailscale devices listed; connection labelled direct or relayed
  - Verify: connect from a phone hotspot; wake the PC from sleep
  - Built, never tried with a sleeping machine or with Tailscale

### Checkpoint 4
- [ ] Success criteria 4 and 5 pass on both machines

## Phase 5: Release

- [ ] **T22. Security review** (M, needs T7, T16, T19)
  - Accept: service, pairing, parsers and file handling reviewed; dependency audit clean; all high findings fixed
  - Verify: success criterion 6 demonstrated by tests
  - Each part was read before merging. Audit of 2026-12-25 against osv.dev: one finding in `curve25519-dalek` 4.1.3 (RUSTSEC-2026-0620) that needs a nightly compiler, so `rust-toolchain.toml` keeps us on stable; three unmaintained crates that are not built on Windows. Open: the service while it runs, and unsigned files
- [ ] **T23. Soak and tuning** (M, needs T22)
  - Accept: two-hour session meets success criterion 7; no latency regression from Checkpoint 2
  - Verify: saved soak log and benchmark comparison
- [ ] **T24. Installer** (M, needs T23)
  - Accept: one installer for both machines; adds the service and a private-network firewall rule; full uninstall
  - Verify: install, use and uninstall on both machines
  - Built: `Install.cmd` in the kit, and an .msi. The .msi was installed on the laptop on 2026-12-25: files, firewall rule and Start menu entry are right. Open: updating, removing, the PC, and `Install.cmd`

### Checkpoint 5
- [ ] All seven success criteria pass
