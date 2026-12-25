# Tether

Use one Windows PC from another, or turn your laptop into a second monitor, with as little delay as possible. One app for both machines, written in Rust, and one for Android phones and TVs.

![Home page, with buttons to extend the desktop to this laptop and to control the other device, and the list of paired devices](docs/images/home.png)

## What it does

- **Second monitor with one click.** The laptop becomes an extra display of the PC, in its own resolution and refresh rate.
- **Remote control** with sound, keyboard, mouse and gamepads.
- **From a phone or TV** too: play with an on-screen gamepad or a real controller, type, and use the whole desktop.
- **Copy and paste** text, pictures, files and folders in both directions.
- **Works away from home** through [Tailscale](https://tailscale.com), and can wake a sleeping PC.
- **Lock screen and permission prompts** can be reached too, if you turn that on.
- **Your devices in one list.** See which are online or when they were last seen, who is connected now, and rename, remove or disconnect them.
- **Only paired devices get in.** You pair once with a six-digit code. Everything is encrypted.

> [!NOTE]
> This is version 0.1.4. Video, control, pairing and sound have run between two machines. Copy and paste between two machines, gamepads, waking, Tailscale and access before sign-in are built, but have not been tried on real machines yet. The second monitor works, but has only been used briefly.

## Download

| Device | Download |
|---|---|
| Windows PC or laptop | [Tether-0.1.4-x64.msi](https://github.com/NithishRamamourthy/tether/releases/download/v0.1.4/Tether-0.1.4-x64.msi) |
| Android phone | [Tether-Android-Phone-0.2.1.apk](https://github.com/NithishRamamourthy/tether/releases/download/v0.1.4/Tether-Android-Phone-0.2.1.apk) |
| Android TV | [Tether-Android-TV-0.2.1.apk](https://github.com/NithishRamamourthy/tether/releases/download/v0.1.4/Tether-Android-TV-0.2.1.apk) |

There is also a [portable Windows version](https://github.com/NithishRamamourthy/tether/releases/download/v0.1.4/Tether-0.1.4-portable.zip) that needs no installing. All versions are under [Releases](../../releases).

> [!TIP]
> This repository is private, so the links only work while you are signed in to GitHub.

## Install

### Windows

You need Windows 11 (64-bit) and, on the machine that is viewed, an Intel or AMD graphics chip that can encode HEVC. NVIDIA encoding is not supported.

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
> The TV version and controllers have only been tried in emulators. Accents and emoji, and waking a PC through another one, need a Windows version later than 0.1.4.

## Use

Choose **Extend to this laptop** for a second monitor, or **Control** to see and use the other machine's screen. While viewing, hold `Ctrl+Alt+Shift` and press:

| Key | What it does |
|---|---|
| `S` | Shows the delay and other measurements, with buttons for full screen and disconnecting |
| `Z` | Gives the keyboard and mouse back to this machine, or takes them again |
| `X` | Switches between full screen and a window |
| `End` or `Delete` | Presses Ctrl+Alt+Del on the other machine, if it can be reached before sign-in |
| `Q` | Quits |

| This device | Settings | Measurements |
|---|---|---|
| ![Page about this device, with pairing, second monitor and drivers](docs/images/this-device.png) | ![Settings for viewing another device](docs/images/settings.png) | ![Panel with delay, frame rate, bitrate and losses](docs/images/measurements.png) |

The measurements in the picture are from one laptop viewing itself.

### On a phone

![A game on the phone, with sticks and buttons around the picture](docs/images/phone-play.png)

**Play** shows the PC with a gamepad around the picture. A connected controller takes over from it. **Trackpad** makes the phone a touchpad and keyboard for the desktop. The Back gesture opens the menu, and a second one disconnects.

| Home | Typing on the PC | Settings |
|---|---|---|
| ![Home page of the phone app with the PC's last picture](docs/images/phone-home.png) | ![The PC's desktop above the phone's keyboard, with Esc, Tab, Ctrl, Alt, Shift and Win](docs/images/phone-typing.png) | ![Settings for the on-screen gamepad and the trackpad](docs/images/phone-settings.png) |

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

Home lists every paired device.

- **Rename** gives a device your own name for it, on this machine only.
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

- One viewer at a time, and one display of the other machine.
- Cut (`Ctrl+X`) only copies, and files cannot be dragged into the viewer.
- Without access before sign-in, Windows ignores the viewer's input while a program with administrator rights is in front.
- With access before sign-in turned on, that machine does not share its clipboard.
- No HDR.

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
