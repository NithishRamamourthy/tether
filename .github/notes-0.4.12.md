## Download

| Device | Download |
|---|---|
| Windows PC or laptop | [Tether-0.4.12-x64.msi](https://github.com/hawk0x/tether/releases/download/v0.4.12/Tether-0.4.12-x64.msi) |
| Android phone | [Tether-Android-Phone-0.4.12.apk](https://github.com/hawk0x/tether/releases/download/v0.4.12/Tether-Android-Phone-0.4.12.apk) |
| Android TV | [Tether-Android-TV-0.4.12.apk](https://github.com/hawk0x/tether/releases/download/v0.4.12/Tether-Android-TV-0.4.12.apk) |

**Windows:** install it on your PCs, over the version you have. Settings and paired devices stay.

**Phone and TV:** uninstall the Tether that you have first, then install this one and pair again.

> **Nobody has tried this version on a real PC, phone or TV yet.** It compiles and its automatic tests pass on GitHub. The page for browsers ran there in Chrome, Edge and Firefox on Linux, with a stand-in for the PC. If something is wrong, use **Save a report** in the settings, then go back to [0.4.11](https://github.com/hawk0x/tether/releases/tag/v0.4.11).

## Read this first if your PC has an AMD graphics card

**Installing the display driver for a second monitor has crashed the graphics driver of a PC with an AMD card, with Tether 0.4.9.** Once the picture came back, and once Windows froze.

- Since 0.4.11 it is installed more carefully: with one display instead of four, and without its new Direct3D 12 part. It is tried only once until Windows restarts.
- The cause is not proven, and this has not been tried on an AMD card. Save your work before you install that driver.
- Everything else in Tether works without it. Nothing below needs it.

## New since 0.4.11

- **Clicks that arrive on bad Wi-Fi.** Every click, key and controller button goes out a second time 2 ms later, unless the other device has confirmed it by then. In a simulation with lost packets, fewer than half as many clicks came late. Nothing to turn on.
- **Pair by scanning.** Beside its code, the PC shows a picture of it. In Tether on the phone, choose to pair a device and then **Scan a code**. A TV and most PCs have no camera, so their pairing page shows a picture too: on the phone, scan that one first and then the one of the PC to view. Typing the code works as before.
- **View your PC in a browser**, on a device without Tether, with picture, sound, mouse, keyboard and touch. It is off until you turn on **View in a browser** on the page **This PC**. Each browser has to be paired with a code of its own.

Scanning needs 0.4.12 on every device that takes part. An older version at either end goes on as before.

**Before you use the browser view:** use it only on networks that you trust, or over Tailscale. The browser warns about the page, because your PC makes the certificate itself. The PC's graphics card has to make H.264 video for it. A browser cannot reach the sign-in screen or windows with administrator rights. The [README](https://github.com/hawk0x/tether#in-a-web-browser) has the details.

## Before you install the phone or TV app

**It has a temporary key of its own**, and Android only updates an app with the same key. So none of 0.4.11, 0.4.9 and 0.4.0 can be updated.

1. Uninstall Tether on the phone or TV. This removes its settings and paired PCs.
2. Open the `.apk`, and allow installing from that source when Android asks. It needs Android 10 or later.
3. On the PC, turn on **Allow connections** and choose **Show a code**.
4. In the app, choose **Pair a PC**, then scan the code with the phone or type it.

**You need to uninstall and pair once more** when the version with the lasting key comes. From then on, updates keep everything. If you would rather wait for that, 0.4.11 on the phone or TV also works with 0.4.12 on the PC.

## Chrome or Windows warns

The Windows files are not signed, so both may warn. Compare the SHA-256 first, in PowerShell:

```powershell
Get-FileHash "$HOME\Downloads\Tether-0.4.12-x64.msi"
```

```text
66679172d5c881dec0c6ea6e8669c88fca003572c38c6dbcbe444f4a939fe87f  Tether-0.4.12-x64.msi
c9cce0dab83e02a415991ef4f73575457fddf9e2474a6aa8e25ef1c7012300ef  Tether-0.4.12-portable.zip
f41e622a0e60d2fe45d301ae7e5a43cb4f2361069ccd66d5aad42799d5227f8c  Tether-Android-Phone-0.4.12.apk
f41e622a0e60d2fe45d301ae7e5a43cb4f2361069ccd66d5aad42799d5227f8c  Tether-Android-TV-0.4.12.apk
```

If it is the same, the file is the one from this page. In Chrome, open the downloads with `Ctrl+J` and choose to keep it. In Windows, **More info** shows **Run anyway**. If a warning names a virus, delete the file.

The licences of the libraries inside are in `Tether-0.4.12-licences.txt`. Everything was built on GitHub from commit [865d39b](https://github.com/hawk0x/tether/commit/865d39b0ad6763fd8031823e26386a9becabc90f).
