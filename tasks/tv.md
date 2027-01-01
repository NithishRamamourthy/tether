# Plan: Tether on Android TV

Part A7 of `tasks/android.md`, with the TV side of A6. Status: approved and built on 2026-12-25 as 0.2.0.
Checked in the TV emulator with simulated controllers and a stand-in PC that only prints the input it
gets. Open: everything that needs a real TV, a real controller or the picture of a real PC.

**Goal:** from a fresh install to playing a game and using the whole Windows desktop, with only a
DualSense or an Xbox controller. No phone, mouse or keyboard. The same APK as on the phone.

## How it is operated

**Menus of the app.** D-pad or left stick moves a white ring, A / cross chooses, B / circle goes
back, LB and RB change page. The TV remote works too. Hints at the bottom show the names of the
controller in hand: cross and circle, or A and B.

**On the PC there are two modes.** Holding Start / Options for 0.8 s opens the menu, which switches them.
Start goes to the game at once as usual, and is let go when the menu opens.

*Game:* everything goes to the game, up to four controllers. PlayStation controllers are a DualShock 4
there, all others an Xbox 360 one.

*Desktop:*

| Control | Does |
|---|---|
| Left stick | Pointer, faster the further it is pushed |
| LT / L2 held | Slow pointer, for small targets |
| Right stick | Scroll, both ways |
| A / cross | Click; hold to drag |
| B / circle | Right click |
| X / square | Keyboard |
| Y / triangle | Windows key |
| D-pad | Arrow keys |
| LB, RB / L1, R1 | Previous and next window (Alt+Tab) |
| View / Create | Esc |
| Start / Options, short | Enter |
| R3 | Middle click |
| RT / R2 | Double click |

**Keyboard.** Our own, along the bottom, with Ctrl, Alt, Win, Esc, Tab, F keys and arrows.
X deletes, Y is space, LB and RB move the text cursor, Start is Enter, B closes it.

**Menu (hold Start):** Desktop or Game, keyboard, Alt+Tab, Task Manager, Xbox button, measurements,
disconnect. Picture quality and sound are in the settings.

**Remote only:** the ring moves the pointer, OK clicks, Back opens the menu.

## Steps

- [x] **T1. Starts as a TV app.** TV launcher entry with banner, TV or phone interface chosen at
  start, 32-bit ARM for cheaper boxes. *Check:* opens from the launcher of the TV emulator
- [x] **T2. Home, pairing and settings by controller,** in the chosen design. Address and code can be
  entered without Android's keyboard. *Check:* fresh install to paired, once with a simulated
  DualSense, once with an Xbox controller, once with a remote. Pairing was done with the
  DualSense only; the Xbox names and the remote were checked on the home page and while connected
- [ ] **T3. Playing.** Hold-Start menu, right button names, rumble per controller, four controllers,
  TV game mode, the best refresh rate. *Check:* nothing stays pressed when the menu opens, a
  controller drops out, or the connection ends (all three passed, with two controllers). Open: rumble, four
  controllers, game mode and refresh rate of a real TV
- [ ] **T4. Desktop mode.** The table above. *Check:* against the stand-in, every row (passed; LT
  only that it sends nothing by itself); then, still open, on the
  laptop: open a folder, drag a window, scroll a page, switch windows
- [ ] **T5. Keyboard.** *Check:* sign in to a web page, use Ctrl+C and Ctrl+V, type an accent. Typing, shift and
  Ctrl+C reach the stand-in; a real web page is open
- [ ] **T6. On the real TV,** with both controllers: delay by stage, sound, an hour of play

After T2 and after T4 the user gets an APK to try.

## Risks

| Risk | Answer |
|---|---|
| Home / PS / Xbox button belongs to Android TV and may leave the app | Never needed: hold Start, and "Xbox button" in the menu |
| B counts as "back" on Android | B goes to the PC during a session, and back in our menus |
| Older TV boxes mislabel the DualSense | Handled since 0.1.2; checked only with a simulated one |
| Slow decoders and weak Wi-Fi in cheap boxes | Ask the device; fall back to 1080p60; recommend a cable |
| Administrator prompts and the sign-in screen block ordinary input | Needs the Tether service on the PC |
| Games need ViGEmBus on the PC | Desktop mode does not; the TV says when it is missing |

## Extras

The user wants all that work with the Tether already on the PC, and none that need a new one.

- In: the TV as another screen of the PC (`second_monitor`), the PC's screen in the TV's size
  (`match_display`), own button layout, dead zones and pointer speed, the DualSense touchpad as a
  mouse where the TV passes it on.
- In since 0.4.11: the page Steam (`SteamPage` in `Tv.kt`, with the panel's own connection), and
  PlayStation controllers for games (`Control::Abilities`, `PadChange::PlayStation`).
- In from 0.4.12 on: pairing with the help of a phone that scans the TV's code and the PC's.
- Out for now: sleep and shut down, changing modes by itself, surround sound.

Not possible with the present driver: a DualSense for games, and so adaptive triggers and its haptics.
Possible but not built: motion and the finger on the touchpad (`DS4_REPORT_EX` of the driver).
