# Tether

Use one Windows PC from another, or turn your laptop into a second monitor, with as little delay as possible. One app for both machines, written in Rust, and one for Android phones and TVs.

![Home page: both screens side by side in a landscape, and below them the choice between sharing the mouse, a second monitor and control](docs/images/home.png)

## What it does

- **Second monitor with one click.** The laptop becomes an extra display of the PC, in its own resolution and refresh rate.
- **One mouse and keyboard for both PCs.** Push the pointer over the edge of one screen and it goes on at the other. No video is sent, and it works in both directions.
- **Remote control** with sound, keyboard, mouse and gamepads.
- **From a phone or TV** too: play with an on-screen gamepad or a real controller, type, and use the whole desktop.
- **A panel for your desk**: the phone shows how the PC is doing, what is playing and more, and has buttons for the PC.
- **Copy and paste** text, pictures, files and folders in both directions, or drop files on the picture of the other PC.
- **Works away from home** through [Tailscale](https://tailscale.com), and can wake a sleeping PC.
- **Lock screen and permission prompts** can be reached too, if you turn that on.
- **Your devices in one list.** See which are online or when they were last seen, who is connected now, and rename, remove or disconnect them.
- **Only paired devices get in.** You pair once with a six-digit code. Everything is encrypted.

> [!NOTE]
> This is version 0.4.1 on Windows, and 0.4.0 on phone and TV. Video, control, pairing and sound have run between two machines. Copy and paste between two machines, gamepads, waking, Tailscale and access before sign-in are built, but have not been tried on real machines yet. The second monitor works, but has only been used briefly.

## Download

| Device | Download |
|---|---|
| Windows PC or laptop | [Tether-0.4.1-x64.msi](https://github.com/NithishRamamourthy/tether/releases/download/v0.4.1/Tether-0.4.1-x64.msi) |
| Android phone | [Tether-Android-Phone-0.4.0.apk](https://github.com/NithishRamamourthy/tether/releases/download/v0.4.0/Tether-Android-Phone-0.4.0.apk) |
| Android TV | [Tether-Android-TV-0.4.0.apk](https://github.com/NithishRamamourthy/tether/releases/download/v0.4.0/Tether-Android-TV-0.4.0.apk) |

There is also a [portable Windows version](https://github.com/NithishRamamourthy/tether/releases/download/v0.4.1/Tether-0.4.1-portable.zip) that needs no installing. All versions are under [Releases](../../releases).

> [!TIP]
> This repository is private, so the links only work while you are signed in to GitHub.

## Install

### Windows

You need Windows 11 (64-bit) and, on the machine that is viewed, an AMD, Intel or NVIDIA graphics chip that can encode HEVC. NVIDIA is new and has not been tried on a real card yet: it needs driver 570 or newer.

1. Run the `.msi` on **both** machines. Use the same version on each. Windows may warn about an unknown publisher, because the file is not signed.
2. If your home Wi-Fi is marked as public in Windows, tick the box about public networks.
3. On one machine, open the page **This PC** or **This laptop** and choose **Show a code**.
4. On the other, choose **Pair a device** and type the code.

### Android phone or TV

It needs Android 10 or later. Both downloads are the same app, which shows the interface that fits the device.

1. Open the `.apk` on the phone or TV. Android asks you to allow installing from that source.
2. On the PC, turn on **Allow connections** and choose **Show a code**.
3. In the app, choose **Pair a PC** and type the code.

Games need [ViGEmBus](https://github.com/nefarius/ViGEmBus) on the PC. Using the desktop does not.

> [!NOTE]
> The TV version and controllers have only been tried in emulators. Accents and emoji, and waking a PC through another one, need Tether 0.2.0 on the PC.

## Use

On **Home**, choose what the other machine is for, then **Start**:

- **Share mouse**: one mouse and keyboard for both. Drag the laptop in the picture to where it really stands, then push the pointer over that edge. From then on, it starts by itself when both are on the network.
- **Second monitor**: this screen becomes an extra display of the other machine.
- **Control**: see and use the other machine's screen.

A touch screen or pen here also works there. The settings have switches for HDR, sharper colored text and your microphone.

Files dropped on the picture are pasted at that place. Files that you cut go to the recycle bin of the machine they came from, once all of them have arrived.

**Pause** gives each machine its own mouse and keyboard back, and **Resume** goes on where you were. A paused video window waits in the taskbar. Meanwhile both machines may turn their screens off and sleep, as usual.

If something goes wrong, **Save a report** in the settings puts a file on your desktop that tells what has happened. It is not sent to anyone.

In all three, hold `Ctrl+Alt+Shift` and press:

| Key | What it does |
|---|---|
| `Q` | Pauses, or goes on |
| `Z` | Brings the keyboard and mouse back to this machine, or gives them away |

These work while viewing:

| Key | What it does |
|---|---|
| `S` | Shows the delay and other measurements, with buttons to pause, for full screen and to stop |
| `D` | Shows the next screen of the other machine, if it has several |
| `X` | Switches between full screen and a window |
| `W` | Stops |
| `End` or `Delete` | Presses Ctrl+Alt+Del on the other machine, if it can be reached before sign-in |

| This device | Settings | Measurements |
|---|---|---|
| ![Page about this device, with pairing, second monitor and drivers](docs/images/this-device.png) | ![Settings, with a group for the shared mouse](docs/images/settings.png) | ![Panel with delay, frame rate, bitrate and losses](docs/images/measurements.png) |

The measurements in the picture are from one laptop viewing itself.

### On a phone

![A game on the phone, with sticks and buttons around the picture](docs/images/phone-play.png)

**Play** shows the PC with a gamepad around the picture. A connected controller takes over from it. **Trackpad** makes the phone a touchpad and keyboard for the desktop. The Back gesture opens the menu, and a second one disconnects. Pinch the picture to zoom in on it. If the PC has several screens, the menu switches between them.

Under **Touch** in that menu, **Fingers** passes every finger on, as if the PC had a touch screen. A pen like the S Pen always works as a pen, with pressure and tilt. **Microphone** lets programs on the PC hear the phone.

With a USB cable there is less delay than on Wi-Fi: plug the phone in, turn on **USB tethering** in Android's settings, and start. Tether prefers a cable whenever there is one, also between PCs. While that is on, the PC may use the phone's mobile data. The app follows the light or dark mode of the phone.

Tether asks for your finger, face or the phone's code when you open it, and again after five minutes away. **App lock** in the settings turns that off. A phone without a screen lock is not asked.

| Home | While the PC sleeps | Typing on the PC | Settings, in light mode |
|---|---|---|---|
| ![Home page of the phone app, with the PC in a landscape, and Play, Panel and Trackpad](docs/images/phone-home.png) | ![The same page at night, with a dark screen and the button Wake](docs/images/phone-asleep.png) | ![The PC's desktop above the phone's keyboard, with Esc, Tab, Ctrl, Alt, Shift and Win](docs/images/phone-typing.png) | ![Settings for the on-screen gamepad and the trackpad](docs/images/phone-settings.png) |

### The panel

![The page Desk, with the time, the song that plays, and the PC's load drawn as hills](docs/images/panel-desk.png)

Put the phone beside the PC and choose **Panel** in the app. The hills are live graphs of the last minute.

| Page | What it shows and does |
|---|---|
| Desk | Clock, the song that plays, load of the processor and graphics card with its temperature, memory, disk and network |
| Sound | Play, skip and seek, the volume of every program, microphone off |
| Keys | Your own shortcuts, lock, screen off, and sleep, restart and shut down if you allow them |
| Games | Installed games from Steam and Epic. Start one on the PC, or start it and play on the phone |
| Claude | Limits of Claude and Codex, and which sessions work or wait for you |
| Discord | Who is in your voice channel and who speaks, mute, deafen, leave and join |
| Day | Weather by the hour, timers and a note |

Hold any part to move, resize or remove it, or to add others. Each phone keeps its own pages.

| Sound | Keys | Games |
|---|---|---|
| ![Now playing with a slider for each program](docs/images/panel-sound.png) | ![Shortcuts and power buttons](docs/images/panel-keys.png) | ![Covers of installed games](docs/images/panel-games.png) |

| Claude and Codex | Discord | Arranging a page |
|---|---|---|
| ![Limits with reset times, and two sessions](docs/images/panel-claude.png) | ![A voice channel with four people](docs/images/panel-discord.png) | ![Widgets with handles, and more of them to add](docs/images/panel-arranging.png) |

**The PC decides what a phone may do.** The page **Panel** in the Windows app has the switches and your shortcuts. Sleep, restart and shut down, Claude and Codex, and Discord are off until you turn them on. A phone only ever sends the number of a shortcut or game, never a command.

![The page Panel in the Windows app, with switches and a list of shortcuts](docs/images/panel-windows.png)

- **Discord** needs an application of your own, which is free. The page explains the steps. Discord undoes a mute from the phone when the panel closes.
- **Claude**'s limits come from files that Claude writes on the PC, so they can be hours old. The panel shows their age. Tether never uses your Claude sign-in.
- **Weather** comes from [Open-Meteo](https://open-meteo.com). Only the city that you type is sent there.
- **Timers** ring with the app closed. Android asks to allow notifications for the first one. They can be a little late unless you also allow exact alarms.
- **Temperature** of the graphics card appears only if its driver tells Windows.

The songs, games and names in the pictures are made up.

### On a TV, or with a controller

![Home page on the TV, with Play here, Desktop and Second monitor](docs/images/tv-home.png)

| Menu while playing | Keyboard for the controller | What the buttons do |
|---|---|---|
| ![Menu beside the game, to switch between games and the desktop](docs/images/tv-menu.png) | ![On-screen keyboard below the PC's desktop](docs/images/tv-keyboard.png) | ![List of controller buttons and what each does on the desktop](docs/images/tv-controller.png) |

The game and the desktop in these pictures are drawn examples, shown by the app in Android emulators.

In the menus, the D-pad moves, A / ✕ chooses, B / ○ goes back. While connected, hold Menu / Options for the menu, where the controller is set to games or the desktop. On the desktop:

| Control | What it does |
|---|---|
| Left stick, right stick | Moves the pointer, scrolls |
| A / ✕, B / ○ | Click (hold to drag), right click |
| X / □ | Keyboard |
| Y / △ | Windows key |
| LB, RB / L1, R1 | Previous and next window |
| D-pad, Menu / Options | Arrow keys, Enter |

The page **Controller** in the app changes them. A TV remote works as well: its ring moves the pointer, OK clicks, Back opens the menu.

### Your devices

Home shows every paired device. More is on the page **This PC** or **This laptop**:

- **Rename** gives a device your own name for it, on this machine only.
- **Rights** says what that device may do here: see the screen, control it, share the clipboard, open the panel. A right that you take away ends at once.
- **Remove** takes it off the list. It then needs a new code to connect.
- **Replace** is offered when a device pairs under a name that is already in the list, for example after setting up that device again.
- **Disconnect** appears while another device is connected to this one. It ends that session, but the device stays paired.
- **Why?** appears when a device cannot be reached. It checks the network, the device's last address, Tether and Tailscale, and says what to try.

## How fast it is

Delay from capturing a frame on one machine to showing it on the other, over Wi-Fi:

| Direction | Median | 95% of frames within |
|---|---|---|
| Laptop (Core i7-13700H, Iris Xe) to PC | 9.2 ms | 15.5 ms |
| PC (Ryzen 7 9800X3D, RX 9070 XT) to laptop | 4.8 ms | 8.2 ms |

Short freezes of about 0.1 seconds sometimes happened on Wi-Fi. A cable has not been measured yet. More in [docs/benchmarks](docs/benchmarks/README.md).

## Known limits

- The panel has only been tried with an Android emulator and one laptop. Apple Music, Discord, Steam and Epic games, and the power buttons have not been tried for real.
- The panel does not work while Tether runs as administrator.
- Sharing the mouse has been tried with a stand-in for the second machine, not between two real ones yet. It works between Windows machines only, and not while one views the other. Files cannot be dragged across.
- While a program with administrator rights is in front, the shared mouse and keyboard may not reach it, or may not leave it.
- Up to four devices can use one machine at once, each with its own quality. They share its one mouse and keyboard. A fifth is turned away. Each sees one display at a time, and can switch.
- A display driver installed by version 0.4.4 or older has one display, so only one device at a time can have a second monitor. **Allow several** on the page about that machine changes this.
- Cut files (`Ctrl+X`) are only copied when the machine they come from has **Reach this device before sign-in** on, when they are on a network or USB drive, and when something in them could not be copied.
- Files can be dropped on the picture, but not dragged out of it.
- Choosing the screen, and the clipboard together with access before sign-in, need Tether 0.4.7 on both machines.
- A PC without any screen can only be seen if Tether's display driver is installed on it.
- Without access before sign-in, a locked machine shows its wallpaper at most: the picture stands still when Windows asks for the PIN or password, and Tether then says so. Turn on **Reach this device before sign-in** on that machine to unlock it from afar.
- Without access before sign-in, Windows ignores the viewer's input while a program with administrator rights is in front.
- HDR needs HEVC, and a screen on both sides that shows it. While another device without HDR views the same screen, nobody gets it. It has not been tried on real screens yet.
- **Sharper colored text** is for viewing on Windows. Both graphics cards then handle twice as many pixels, which takes longer.
- The microphone needs Steam's virtual one on the PC that should hear you.
- HDR, sharper text, touch, pen and microphone need Tether 0.4.8 on both devices.

## Build it yourself

You need [Rust](https://rustup.rs) (stable) and the C++ tools of Visual Studio Build Tools.

```powershell
powershell -ExecutionPolicy Bypass -File scripts/setup.ps1    # downloads FFmpeg and libclang, checked by hash
cargo run --release -p tether
cargo test --workspace
```

`scripts/package.ps1` builds the portable zip and the `.msi` into `dist`. The `.msi` needs Python 3.12.

The Android app needs more tools; [HANDOFF.md](HANDOFF.md) has the steps.

[SPEC.md](SPEC.md) has the design and its reasons, [HANDOFF.md](HANDOFF.md) the code map and pitfalls, and [tasks/todo.md](tasks/todo.md) what is left to do.

## Licence

[MIT](LICENSE). FFmpeg and the display driver have their own licences; see [THIRD-PARTY.md](THIRD-PARTY.md).
