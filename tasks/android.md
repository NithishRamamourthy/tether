# Plan: Tether for Android phones and Android TV

Status: phone app built 2026-12-25 and tried mostly in emulators. In use on a real phone since, but most parts have not been checked there one by one. Asked for by the user: control the PC from a phone, play games with an
on-screen gamepad, type from the phone, and a TV app that a controller can operate completely.

## Decisions

- **One app for both.** One APK starts on phones and in the TV launcher, and shows the touch or the
  TV interface. The PC keeps running the normal Tether; the phone is one more paired viewer.
- **Rust core, Kotlin around it.** `proto` has no Windows code. `net` has some in four files
  (`error`, `media`, `store`, `wake`), which get Android versions. The platform-free parts of
  `viewer`, `input` and `audio` (assembler, link, input order, jitter buffer) move to where both
  viewers can use them. Kotlin draws the interface and handles touch, keyboard and controllers.
- **Pairing:** by typing six digits, or from 0.4.12 on by scanning the PC's code with the camera
  (ZXing, `Scan.kt`). A TV shows a code that the phone scans first.
- **Video:** `MediaCodec` straight onto a `SurfaceView`, in low-latency mode where the chip has it.
  HEVC first, AV1 where the device decodes it. The device's codec list decides, not its model.
- **Sound:** Opus decoded in Rust, played through AAudio in low-latency mode.
- **Keys:** the device's private key is wrapped by the Android Keystore, as DPAPI does on Windows.
- **Typing:** the protocol only knows key positions. A new input event carries text, which the PC
  types as Unicode. Android keyboards send words, corrections and emoji, not keys. This needs an
  updated Tether on the PC, and a viewer must not send it to one that does not know it.
- **Gamepads** reach the PC through the pad events that exist already, so games see an Xbox
  controller, or since 0.4.11 a DualShock 4 for a PlayStation controller. The PC needs ViGEmBus, which the user installs.
- Android 10 (API 29) or later; 64-bit ARM, plus 32-bit ARM because many TV boxes still use it.
- Outside the shop: an APK on the GitHub release, signed with a key that never enters the
  repository. Losing it means reinstalling. 0.4.9, 0.4.11 and 0.4.12 have temporary keys.

## Design

Chosen by the user on 2026-12-25: "Your mix" in `design/android.html`; rules in `DESIGN.md`.

## Parts

- [x] **A1. Tools and an empty app** that loads the Rust library. *Check:* starts on a phone and a
  TV emulator
- [x] **A2. Core on Android:** `net` compiles, pairs by code, finds the PC, keeps its keys.
  *Check:* pairs with a test copy on the laptop; the Windows tests still pass
- [ ] **A3. Picture and sound.** *Check:* delay by stage and freezes, on a real phone over 5 GHz
- [ ] **A4. Touch and typing:** trackpad (tap, two-finger tap and scroll, drag) or direct touch;
  Android's keyboard plus a row with Esc, Tab, Ctrl, Alt, Win, arrows and F keys. *Check:* text
  with accents and emoji arrives intact; nothing stays held after a disconnect
- [ ] **A5. On-screen gamepad:** two sticks, D-pad, A B X Y, LB RB, LT RT, L3 R3, Start, Back,
  Guide. On and off with one tap; around or over the game; size, see-through, position; several fingers at once. *Check:*
  each control seen by the PC; a game played with it
- [ ] **A6. Real controllers and rumble**, on phone and TV
- [ ] **A7. TV interface** (steps in `tasks/tv.md`): everything by controller or remote, including pairing and settings.
  Holding Start opens a menu. Mouse mode: left stick moves, right stick scrolls, A and B click;
  a keyboard on the screen for text. *Check:* from a fresh install to playing without a phone,
  mouse or keyboard
- [ ] **A8. Release:** signed APK, readme, licences, notes

- [ ] **A9. Waking the PC** (asked for on 2026-12-25). On the same network the phone calls itself.
  From elsewhere it asks every other paired device that is awake to call, because a sleeping PC
  hears only its own network. A helper wakes only devices that it is paired with itself. Play wakes
  the PC too. *Check:* a sleeping PC wakes from the phone, at home and over Tailscale

## Checked so far, in the emulator (x86-64, Android 16)

- Pairing by address, restart keeps the pairing, the picture of the laptop in all three layouts.
- Against `cargo run -p stream --example hear -- FOLDER PORT`, which prints input and applies none:
  taps, movement, typing, backspace, Ctrl+A, Esc, buttons, sticks, L3, triggers, Guide, three
  fingers at once, nothing held after leaving.
- Waking: button and Play, with the stand-in stopped and started. No real machine was woken.
- Back, by gesture and with the button bar, from every page. Back closes the keyboard, then opens
  the session panel, then disconnects. Test this with real swipes: a `BACK` key event hides mistakes.
  Once, right after an install, one swipe left the app from the trackpad; 11 later tries were fine.
- Controllers simulated with `adb shell uinput`: DualSense, a Sony one that Android has no names for,
  and a generic one with triggers on Z and RZ. Buttons, triggers, sticks and D-pad are all correct.
- Not checked: sound that one can hear, delay, vibration, real controllers, a mouse on the phone,
  accents and emoji on a real PC, direct touch, the picture behind the keyboard when sideways.

Order: A1 to A4 on the phone first, since everything stands on them. Then A5, A6, A7, A8.

## Risks

| Risk | Answer |
|---|---|
| Decoders differ a lot, mostly in cheap TV boxes | Ask the device what it can do; offer 720p and 1080p, 60 Hz; show the delay by stage |
| Wi-Fi power saving adds delay | Low-latency Wi-Fi lock while viewing |
| The TV itself adds delay | Ask for game mode through Android; the rest is a TV setting |
| Guide or Home may never reach an app | Holding Start opens the menu instead |
| Emulators say nothing about delay or real decoders | Real phone and TV needed for A3, A6 and A7 |
