## Download

| Device | Download |
|---|---|
| Windows PC or laptop | [Tether-0.4.11-x64.msi](https://github.com/hawk0x/tether/releases/download/v0.4.11/Tether-0.4.11-x64.msi) |
| Android phone | [Tether-Android-Phone-0.4.11.apk](https://github.com/hawk0x/tether/releases/download/v0.4.11/Tether-Android-Phone-0.4.11.apk) |
| Android TV | [Tether-Android-TV-0.4.11.apk](https://github.com/hawk0x/tether/releases/download/v0.4.11/Tether-Android-TV-0.4.11.apk) |

**Windows:** install it on your PCs, over the version you have. Settings and paired devices stay.

**Phone and TV:** uninstall the Tether that you have first, then install this one and pair again.

> **Nobody has tried this version on a real PC, phone, TV, controller or game yet.** It compiles, its automatic tests pass on GitHub, and an Android emulator showed the Steam page with made-up games and every button of a simulated PS5 controller. If something is wrong, use **Save a report** in the settings, then go back to [0.4.9](https://github.com/hawk0x/tether/releases/tag/v0.4.9).

## Read this first if your PC has an AMD graphics card

**Installing the display driver for a second monitor has crashed the graphics driver of a PC with an AMD card, with Tether 0.4.9.** Once the picture came back, and once Windows froze.

- 0.4.11 installs it more carefully: with one display instead of four, and without its new Direct3D 12 part. It tries only once until Windows restarts. If an earlier try has left something, it removes that and asks for a restart first.
- The cause is not proven, and this has not been tried on an AMD card. Save your work before you install that driver.
- Everything else in Tether works without it. Nothing below needs it.
- A display driver that is already installed stays as it is, until you remove it and install it again.

## New since 0.4.9

- **PlayStation controllers are PlayStation controllers in games.** A PS5 or PS4 controller at the phone or TV has all its buttons, how far L2 and R2 are pressed, and ordinary vibration. Games see a PS4 controller, because the gamepad driver [ViGEmBus](https://github.com/nefarius/ViGEmBus), which the PC needs, cannot make a PS5 one. So adaptive triggers, fine vibration, motion, the light and swipes on the touchpad do nothing. If a game knows only Xbox controllers, choose **Xbox** under **What games see** in the app.
- **A Steam page in the TV app.** It shows the Steam games installed on the PC. Choose one with a controller or the remote, and it starts on the PC and plays on the TV. It stays empty while Tether runs as administrator on the PC.
- **Finding a PC while you pair.** The sign beside "Looking for PCs" moves now, and the search asks the network every five seconds while the page is open. Before, it soon asked only once an hour.

The first two need 0.4.11 on both the PC and the phone or TV. An older version at either end goes on as before. The [README](https://github.com/hawk0x/tether#playstation-controllers) has the details.

## Before you install the phone or TV app

**It has a temporary key of its own**, and Android only updates an app with the same key. So neither 0.4.9 nor 0.4.0 can be updated.

1. Uninstall Tether on the phone or TV. This removes its settings and paired PCs.
2. Open the `.apk`, and allow installing from that source when Android asks. It needs Android 10 or later.
3. On the PC, turn on **Allow connections** and choose **Show a code**.
4. In the app, choose **Pair a PC** and type the code.

**You need to uninstall and pair once more** when the version with the lasting key comes. From then on, updates keep everything. If you would rather wait for that, 0.4.9 on the phone or TV also works with 0.4.11 on the PC.

## Chrome or Windows warns

The Windows files are not signed, so both may warn. Compare the SHA-256 first, in PowerShell:

```powershell
Get-FileHash "$HOME\Downloads\Tether-0.4.11-x64.msi"
```

```text
6285c9378492894783853bd048889f0f0f903636ee4023d5401861e2603eeb82  Tether-0.4.11-x64.msi
8eb27cfe552a867dfcb0d39d5e581ed294f1f3e179fdd795fdcd95bd2d358a66  Tether-0.4.11-portable.zip
ca20be2de74dc1c5a339fc7603bc7e4c3037fb75c3ed3980e941dac2f5d51cbd  Tether-Android-Phone-0.4.11.apk
ca20be2de74dc1c5a339fc7603bc7e4c3037fb75c3ed3980e941dac2f5d51cbd  Tether-Android-TV-0.4.11.apk
```

If it is the same, the file is the one from this page. In Chrome, open the downloads with `Ctrl+J` and choose to keep it. In Windows, **More info** shows **Run anyway**. If a warning names a virus, delete the file.

The licences of the libraries inside are in `Tether-0.4.11-licences.txt`. Everything was built on GitHub from commit [7c1a84c](https://github.com/hawk0x/tether/commit/7c1a84cbf7091cd319dd51e655aaa3479c3a0094).
