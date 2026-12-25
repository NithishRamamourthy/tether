# Implementation Plan: the Panel

Status: 2026-12-26, plan accepted, design of the mockup (P1) approved, processor temperature dropped by the user on 2026-12-26, built on 2026-12-26 (Windows 0.2.0, Android 0.3.0). Ticked tasks are built and tested on the laptop with an Android emulator; "open" names what needs the user. Phone only: the user does not want it on the TV. Asked for after reading
[PhoneBox](https://github.com/ersinkoc/phonebox) (MIT). A separate file because `plan.md` and `todo.md`
still hold open tasks of the first plan.

## Overview

A new **Panel** in the Android app, for the phone: pages of widgets that show and control the PC.
It works without streaming, and also while another device streams. The PC side is Rust and part of
Tether; the widgets are Kotlin.

## What is in it

| Group | Widgets |
|---|---|
| PC | Processor load; graphics card load and temperature; memory; disk (busy and full); network (down and up) |
| Sound | Now playing (Apple Music and any player Windows knows), volume per app, output volume, microphone mute |
| Actions | Shortcut buttons, macros, app launcher |
| Power | Lock, screen off, sleep, restart, shut down; wake exists already |
| Games | Installed games with covers: Steam and Epic |
| Claude and Codex | Usage limits, running sessions |
| Discord | Voice channel, who is in it, mute, deafen, leave, join |
| Everyday | Clock, weather, timers, notes |

**Out for now:** the TV, other game stores, lyrics, answering Claude's permission questions from the phone, Discord chat and
notifications, Spotify, OBS, smart home, plugins, a layout editor in the browser, translations.

## What the research showed

| Topic | Finding | Consequence |
|---|---|---|
| Apple Music | Its Windows app reports to Windows' own media controls. No account or key needed. Artist and album arrive as one text, "Artist — Album" | Title, cover, play, pause, skip work; volume through the app mixer. Seeking only if the app allows it (P5 checks). **No playlists, library or search** |
| Discord | Its local interface admits only an app's own testers until Discord approves the app | The user makes a small free Discord application once and enters its ID and secret on the PC. The desktop app must run |
| Claude usage | The documented source is `rate_limits` in the data for Claude Code's status line (Pro and Max). Docs do not say that the desktop app runs status lines. PhoneBox instead uses Claude's sign-in token on an undocumented address | We use the documented source and never touch the token. The user works in the desktop app, so this may not work at all. P15a tests it first |
| Claude sessions | Claude Code writes a status file per session in `~/.claude/sessions` (undocumented; hooks are the documented way) | Read the files; fall back to hooks if the format changes |
| Codex usage | The installed `codex` program answers it itself (`app-server`) | Ask that program; no token handling |
| Processor temperature | Windows offers none to normal programs | Left out. The user decided that on 2026-12-26 |

On the laptop, Apple Music, Discord, Steam and the Claude and Codex folders are present; Epic is not.
The PC has Steam and Epic (told by the user).

## Architecture decisions

| Decision | Why |
|---|---|
| Own protocol name, `tether-panel/1`, beside sessions, pairing, greeting and waking | `share::run` allows one viewer and the newest wins, so a panel as a session would end the laptop's stream. Several panels may be open at once |
| Paired devices only, checked before a stream is accepted | Same rule as everywhere else in `net::node` |
| The work happens in its own process, `tether panel`, **with the signed-in user's rights** | With the service installed, the agent holds the connection with system rights. Starting apps or reading files from there would hand system rights to a phone. It also cannot see the user's media, sound or Discord properly |
| The phone sends only the number of an action; the PC holds what it does | A phone can never send a command, path or key sequence |
| Readers run only while a visible widget needs them | An idle panel must cost nothing |
| At most one small update a second, plus changes at once; pictures through `clipboard::pace` | Must not delay a stream |
| Layout is kept on each phone | They differ in shape; nothing to synchronise |
| Weather, timers, clock and notes run on the phone | They work with the PC off |
| Code is our own. Anything taken from PhoneBox gets its notice in `THIRD-PARTY.md` | MIT asks for it |

### Rights

| Action | Default |
|---|---|
| See stats and what is playing, control media, volume and microphone | On |
| Run shortcuts, start games | On, but the shortcut list starts empty |
| Lock, screen off | On |
| Sleep, restart, shut down | **Off**, and need a hold on the button |
| Claude and Codex | **Off** |
| Discord | **Off** until set up |

"View only" on the PC also stops every panel action. Removing a device closes its panel at once.

## Dependency graph

```
P1 mockup ── P4 page on phone ─────────────────────────────┐
P2 connection ── P3 user process ── P4 first widget (stats)│
                                     ├─ P5 now playing ── P6 volumes + microphone
                                     ├─ P7 layout
                                     ├─ P9 shortcuts on PC ── P10 buttons ── P11 macros
                                     ├─ P12 power
                                     ├─ P13 Steam + Epic
                                     ├─ P15 Claude ── P16 Codex
                                     ├─ P17 Discord connection ── P18 Discord widget
                                     └─ P19 clock + weather ── P20 timers + notes
all ── P21 security + delay ── P22 release
```

## Tasks

Every task also needs: `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`,
`cargo fmt --all`, and for Android `bash target/bld.sh`, all clean.

### Phase 1: one widget from end to end

- [x] **P1. Mockup** (S, needs nothing). The phone and the PC's Panel settings, in the approved Dusk and Handheld mix.
  - Accept: phone upright and sideways, edit mode, PC asleep. **You approve it before P4.**
  - Files: `design/panel.html`
- [x] **P2. Panel connection** (M, needs nothing). Protocol name, messages, `Node::panel`, `Event::Panel`.
  - Accept: an unpaired device is cut off before any stream; a panel and a session run side by side; an older PC gives "Update Tether on the PC".
  - Verify: tests in `net` and `proto`, including cut-off and oversized messages.
  - Files: `crates/proto/src/panel.rs`, `crates/net/src/{tls,node}.rs`, `crates/app/src/share.rs`
- [x] **P3. User process** (M, needs P2). `tether panel`, started by the window or by the agent with the user's token.
  - Accept: never runs with system rights, also with the service installed; ends with its parent; before sign-in the panel says nobody is signed in.
  - Verify: test that it refuses to run as system. Installing or starting the service for the check needs your OK.
  - Files: `crates/panel/src/lib.rs`, `crates/app/src/{main,agent}.rs`, `crates/app/src/agent/pipe.rs`
- [x] **P4. PC stats** (split in two, needs P1–P3)
  - **P4a. Readers** (M): processor, graphics, memory, disks, network. Accept: within a few percent of Task Manager on both machines; missing values are absent, never zero. Files: `crates/panel/src/{stats,gpu,sensors}.rs`
  - **P4b. Panel page on the phone** (M): the Panel entry and the stats widgets. Accept: updates each second, reconnects by itself, offers to wake a sleeping PC. Files: `crates/android/src/panel.rs`, `Panel.kt`, `Widgets.kt`

**Checkpoint 1:** live stats on the phone while the laptop streams, with stream delay unchanged in the benchmark. You look at it.

### Phase 2: sound and arranging

- [x] **P5. Now playing** (M, needs P4). Cover, title, artist, position, play, pause, skip, choice of player.
  - Accept: works with Apple Music and a browser; "Artist — Album" is split; a new song shows within a second.
  - Verify: tests for the splitting; by hand with Apple Music. Playing it needs you.
  - Files: `crates/panel/src/media.rs`, `crates/proto/src/panel.rs`, `Widgets.kt`
- [x] **P6. Volumes and microphone** (M, needs P4). Slider per app, output volume, microphone mute.
  - Accept: a slider follows changes made on the PC; Tether's own sound capture is not affected.
  - Files: `crates/panel/src/volume.rs`, `crates/proto/src/panel.rs`, `Widgets.kt`
- [x] **P7. Pages you arrange** (split in two, needs P4)
  - **P7a. Grid and storage** (M): widget sizes, pages, swiping, saving. Accept: survives restart, rotation and an unknown widget type. Verify: unit tests. Files: `PanelLayout.kt`, `Panel.kt`, tests
  - **P7b. Editing** (M): hold to edit, drag, resize, add, remove, reset. Accept: a first layout is useful unedited. Files: `PanelEdit.kt`, `Panel.kt`
- ~~P8. Panel on the TV~~ Dropped on 2026-12-26.

**Checkpoint 2:** a panel you would leave on your desk. Good moment for a first test build.

### Phase 3: actions

- [x] **P9. Shortcut list on the PC** (M, needs P3). Settings page: open an app, file or web page, or press keys; name and icon.
  - Accept: only the PC can change the list; the phone gets number, name and icon only.
  - Files: `crates/panel/src/actions.rs`, `crates/app/src/window/panel.rs`, `crates/app/src/settings.rs`
- [x] **P10. Buttons and launcher** (S, needs P9). Accept: apps start with normal user rights; an unknown number is refused; failures show on the phone. Files: `Widgets.kt`, `crates/panel/src/actions.rs`
- [x] **P11. Macros** (S, needs P10). Steps: keys, text, open, wait. Accept: length and time are limited; no key stays down when it stops midway. Files: `crates/panel/src/actions.rs`, `crates/app/src/window/panel.rs`
- [x] **P12. Power** (M, needs P4). Accept: the last three are off by default and need a hold; a replayed or late request does nothing. Verify: tests with a stand-in; sleep, restart and shut down for real only with you. Files: `crates/panel/src/power.rs`, `Widgets.kt`, `crates/app/src/window/panel.rs`
- [x] **P13. Games: Steam and Epic** (M, needs P10). Accept: every installed game with cover or icon; "Play" starts it, "Play here" also starts the stream. Verify: tests on sample files. Files: `crates/panel/src/games.rs`, `Games.kt`
- ~~P14. Other game stores~~ Dropped on 2026-12-26: the user has Steam and Epic.

**Checkpoint 3:** start a game from the phone and play it there.

### Phase 4: Claude, Codex and Discord

- [x] **P15. Claude** (split in two, needs P4)
  - **P15a. Test the sources** (S): does the status line run in the Claude desktop app, where the user works? Accept: a written answer. Changing your Claude settings needs your OK. If it does not run, we choose together: sessions without usage, or another documented source
  - **P15b. Widget** (M): five-hour and weekly limits with reset times and age of the value; sessions with working, waiting, idle. Accept: titles, prompts and tokens never leave the PC. Files: `crates/panel/src/claude.rs`, `Widgets.kt`
- [x] **P16. Codex** (M, needs P15b). Same widget, asked through the `codex` program. Accept: no program, no error. Files: `crates/panel/src/codex.rs`, `Widgets.kt`
- [x] **P17. Discord connection** (M, needs P9). Setup page with steps; sign-in through Discord's own window; secret encrypted by Windows. Accept: secret and login never reach the phone or a log; reconnects when Discord restarts. **You create the Discord application and approve it.** Files: `crates/panel/src/discord.rs`, `crates/app/src/window/panel.rs`
- [x] **P18. Discord widget** (M, needs P17). Channel, members, who speaks, mute, deafen, leave, join. Verify: tests with a stand-in pipe; by hand with you in a channel. Files: `crates/panel/src/discord.rs`, `Widgets.kt`

**Checkpoint 4:** all services work with your accounts.

### Phase 5: everyday widgets and release

- [x] **P19. Clock and weather** (M, needs P7). Weather from Open-Meteo for a city you type. No key or location permission; only the city goes out. Accept: last weather stays, with its age, when offline. Files: `Everyday.kt`, `Weather.kt`, tests
- [x] **P20. Timers and notes** (M, needs P7). Accept: a timer rings with the app closed; Android asks for notifications only when the first timer is set. Files: `Everyday.kt`, `Timers.kt`, manifest
- [ ] **P21. Security and delay** (M, needs all). Review of the panel's messages and rights, fuzz tests, one hour with stream and panel together. Accept: no open serious finding; no measurable added delay
- [x] **P22. Release** (M, needs P21). README, screenshots, notices, Windows 0.2.0, Android 0.3.0. Publishing needs your go-ahead

**Checkpoint 5:** installed on PC, laptop and phone.

## Order

P2 to P4 come first and in this order. After Checkpoint 1 the groups do not depend on each other, so
their order can change. They share `proto/panel.rs` and `Widgets.kt`, so they are built one at a time.

## Risks

| Risk | Impact | Mitigation |
|---|---|---|
| Phone gains system rights through the service | High | Separate process with the user's rights, built and tested in P3 before any action exists |
| Panel delays the stream | High | Own connection, small updates, measured at Checkpoint 1 and in P21 |
| Claude usage cannot be read in the desktop app | Medium | P15a tests it before the widget is built |
| Discord changes or closes its local interface | Medium | Kept in one file; the rest of the panel does not need it |
| Apple Music reports position or cover badly | Medium | P5 tests the real app first; hide what it does not report |
| Codex or Claude change their files | Medium | Treat unknown content as "not available" |
| Panel left on all day burns into the screen | Low | Dim after a while, shift the picture slightly |
| No real phone has been tested yet | High | You test at each checkpoint |

## Open: needs the user's devices or accounts

- Apple Music for real: cover, position, and the split of artist and album (P5)
- Changing volumes and muting the microphone (P6)
- A real shortcut, macro and power button (P10 to P12), and games of Steam and Epic on the PC (P13)
- Discord: creating the application, approving it, and whether servers are listed with these rights (P17, P18)
- The graphics card's temperature on the PC (P4a)
- `start_as_user` with the service installed (P3)
- P21: the security review is done and its findings are fixed. One hour of stream and panel together, and the delay, are not measured

Claude's limits (P15a): the desktop app tells no program its limits. Two undocumented files hold them, often hours old; see `HANDOFF.md`.

## Open questions

None. Answered on 2026-12-26: Claude Code is used in the desktop app; the PC has Steam and Epic.
