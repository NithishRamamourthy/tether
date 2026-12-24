# Implementation Plan: Tether V1

Source spec: [SPEC.md](../SPEC.md). Task details: [todo.md](todo.md).

## Overview

Prove the latency first, then build the app around it. Phase 1 is a bare video pipeline with a benchmark. If it misses the targets, we change the design before any UI exists.

## Architecture decisions

| Decision | Why |
|---|---|
| egui for UI, separate D3D11 window for video | The framework never touches a video frame |
| FFmpeg for encode and decode | One dependency covers AMD, Intel and decoding, using settings Sunshine already ships |
| Our own protocol, not GameStream | We own both ends, so no legacy handshake is needed |
| QUIC for control, raw UDP for media | Reliable where needed, never blocking where not |
| Separate processes for UI, host and viewer | Isolates faults and allows a privileged service with little code in it |

## Dependency graph

```
T1 workspace
 ├─ T2 capture ─ T3 encode ─ T4 decode + present ─ T5 benchmark
 └─ T6 packets + error correction
                    └─ T7 pairing ─ T8 video over network ─ T9 loss recovery
                                      ├─ T10 keyboard + mouse ─ T11 cursor
                                      ├─ T12 audio
                                      └─ T13 UI ─ T14 overlay
                                           ├─ T15 service ─ T16 lock screen
                                           ├─ T17 display matching
                                           ├─ T18 clipboard ─ T19 files
                                           ├─ T20 gamepad
                                           └─ T21 wake + Tailscale
                                                  └─ T22 security ─ T23 soak ─ T24 installer
```

## Phases

| Phase | Tasks | You can then |
|---|---|---|
| 1. Latency proof | T1–T5 | See measured latency for the pipeline on each machine |
| 2. Secure streaming | T6–T9 | Watch one machine from the other |
| 3. Remote control | T10–T14 | Use it as a daily remote desktop |
| 4. Full feature set | T15–T21 | Unlock, game, move files, connect from away |
| 5. Release | T22–T24 | Install one file on both machines |

T10, T12 and T13 are independent after T8. T17 to T21 are mostly independent after T13.

## Risks

| Risk | Impact | Mitigation |
|---|---|---|
| Stock FFmpeg lacks an encoder option Sunshine relies on | High | T3 tests this first. Fallback: call AMF directly through our own bindings. |
| Iris Xe cannot encode 2880x1800 at 90 fps fast enough | Medium | T5 measures it. Fallback: lower resolution or 60 fps when the laptop hosts. |
| Wi-Fi jitter outweighs all pipeline gains | High | Benchmark wired and Wi-Fi separately; recommend Ethernet for the PC. |
| Tailscale falls back to a relay | High | Show "direct" or "relayed" in the UI. |
| Games with anti-cheat reject injected input or virtual gamepads | Medium | Document it; do not try to bypass it. |
| Virtual display needs a third-party driver | Medium | The laptop already has Virtual Display Driver. Ask before installing it on the PC. |
| ViGEmBus, the usual virtual gamepad driver, is no longer maintained | Medium | Check alternatives at the start of T20. |
| The service runs with high privilege | High | Keep it minimal; review it in T22. |

## Needs both machines

I can build and test on the laptop. You will need to run builds on the PC for T3, T5, and each checkpoint.
