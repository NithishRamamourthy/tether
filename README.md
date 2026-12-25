# Tether

Use one Windows PC from another, or turn your laptop into a second monitor, with as little delay as possible. One app for both machines, written in Rust.

![Home page, with buttons to extend the desktop to this laptop and to control the other device, and the list of paired devices](docs/images/home.png)

## What it does

- **Second monitor with one click.** The laptop becomes an extra display of the PC, in its own resolution and refresh rate.
- **Remote control** with sound, keyboard, mouse and gamepads.
- **Copy and paste** text, pictures, files and folders in both directions.
- **Works away from home** through [Tailscale](https://tailscale.com), and can wake a sleeping PC.
- **Lock screen and permission prompts** can be reached too, if you turn that on.
- **Your devices in one list.** See which are online or when they were last seen, who is connected now, and rename, remove or disconnect them.
- **Only paired devices get in.** You pair once with a six-digit code. Everything is encrypted.

> [!NOTE]
> This is version 0.1.4. Video, control, pairing and sound have run between two machines. Copy and paste between two machines, gamepads, waking, Tailscale and access before sign-in are built, but have not been tried on real machines yet. The second monitor works, but has only been used briefly.

## Install

You need Windows 11 (64-bit) and, on the machine that is viewed, an Intel or AMD graphics chip that can encode HEVC. NVIDIA encoding is not supported.

1. Download the `.msi` from [Releases](../../releases) and run it on **both** machines. Use the same version on each. Windows may warn about an unknown publisher, because the file is not signed.
2. If your home Wi-Fi is marked as public in Windows, tick the box about public networks.
3. On one machine, open the page **This PC** or **This laptop** and choose **Show a code**.
4. On the other, choose **Pair a device** and type the code.

The portable `.zip` does the same without installing.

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

[SPEC.md](SPEC.md) has the design and its reasons, [HANDOFF.md](HANDOFF.md) the code map and pitfalls, and [tasks/todo.md](tasks/todo.md) what is left to do.

## Licence

[MIT](LICENSE). FFmpeg and the display driver have their own licences; see [THIRD-PARTY.md](THIRD-PARTY.md).
