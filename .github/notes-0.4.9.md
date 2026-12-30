## Download

| Device | Download |
|---|---|
| Windows PC or laptop | [Tether-0.4.9-x64.msi](https://github.com/hawk0x/tether/releases/download/v0.4.9/Tether-0.4.9-x64.msi) |
| Android phone | [Tether-Android-Phone-0.4.9.apk](https://github.com/hawk0x/tether/releases/download/v0.4.9/Tether-Android-Phone-0.4.9.apk) |
| Android TV | [Tether-Android-TV-0.4.9.apk](https://github.com/hawk0x/tether/releases/download/v0.4.9/Tether-Android-TV-0.4.9.apk) |

**Windows:** install it on both PCs, over the version you have. Settings and paired devices stay.

**Phone and TV:** uninstall the Tether that you have first, then install this one and pair again.

## Before you install the phone or TV app

**It has a temporary key**, not the one that signed 0.4.0, and Android only updates an app with the same key.

1. Uninstall Tether on the phone or TV. This removes its settings and paired PCs.
2. Open the `.apk`, and allow installing from that source when Android asks. It needs Android 10 or later.
3. On the PC, turn on **Allow connections** and choose **Show a code**.
4. In the app, choose **Pair a PC** and type the code.

**You need to uninstall and pair once more** when the version with the lasting key comes. From then on, updates keep everything.

To leave 0.4.0 as it is, use [Tether test](https://github.com/hawk0x/tether/releases/tag/v0.4.9-test.1), the same app under another name, which installs beside it. 0.4.0 also still works with 0.4.9 on the PC.

> **Nobody has tried this version on a real PC, phone, TV or NVIDIA card yet.** It compiles, and its automatic tests pass on GitHub. If something is wrong, use **Save a report** in the settings, then go back to [0.4.7](https://github.com/hawk0x/tether/releases/tag/v0.4.7).

## New since 0.4.7

- **One mouse for several PCs.** On the PC in the middle, start **Share mouse** for one PC, then for the next. Up to four fit, one at each side.
- **Files over the edge.** Drag files against the edge of a shared mouse, let go on the field there, and paste them on the other PC.
- **Controllers go along** with the shared mouse. The other PC needs the gamepad driver ViGEmBus.
- **One window only** while you view: `Ctrl+Alt+Shift+O`.
- **HDR**, **sharper colored text** and **your microphone** for the other PC. All three are off until you turn them on in the settings.
- **Touch screens and pens**, with pressure and tilt.
- **A network cable goes before Wi-Fi** whenever both PCs have one.

Most of this needs 0.4.9 on both PCs. The [README](https://github.com/hawk0x/tether#new-in-049) says how to use each.

## New on phone and TV since 0.4.0

- **The phone** as second monitor, as remote for the TV, and with its own screen on the PC.
- **Copy and paste** between phone and PC.
- **The shared mouse** also reaches a phone or TV.
- **HDR, pen, several fingers and microphone** from the phone.
- **One window only, switching screens and zoom** while you view.
- **App lock**: Tether asks for your finger, face or the phone's code.

These need 0.4.9 on the PC. The app also has seven fixes that came after the Windows files, listed at [Tether test](https://github.com/hawk0x/tether/releases/tag/v0.4.9-test.1). It was built from commit [d93daeb](https://github.com/hawk0x/tether/commit/d93daeb80c5a94acdf70ebb90b1a08d3ceecd9d9).

## Chrome or Windows warns

The Windows files are not signed, so both may warn. Compare the SHA-256 first, in PowerShell:

```powershell
Get-FileHash "$HOME\Downloads\Tether-0.4.9-x64.msi"
```

```text
5cdd7ffceb82a46b273bfcc3f8aa5c0b8c5f85464ffede5e55aaed6da3de8adc  Tether-0.4.9-x64.msi
a15d8f1c208c6d4896ced2a85417248d5bed644890997fdd01ff38d830b7f629  Tether-0.4.9-portable.zip
a596eedf07c9169f187e88579780612980f0968c70b63d055aef159e101b1107  Tether-Android-Phone-0.4.9.apk
a596eedf07c9169f187e88579780612980f0968c70b63d055aef159e101b1107  Tether-Android-TV-0.4.9.apk
```

If it is the same, the file is the one from this page. In Chrome, open the downloads with `Ctrl+J` and choose to keep it. In Windows, **More info** shows **Run anyway**. If a warning names a virus, delete the file.

The licences of the libraries inside are in `Tether-0.4.9-licences.txt`.
