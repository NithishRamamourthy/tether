## Download

| Device | Download |
|---|---|
| Windows PC or laptop | [Tether-0.4.7-x64.msi](https://github.com/NithishRamamourthy/tether/releases/download/v0.4.7/Tether-0.4.7-x64.msi) |
| Android phone and TV | Stay with [0.4.0](https://github.com/NithishRamamourthy/tether/releases/tag/v0.4.0). It works with 0.4.7 on the PC |

Install it on both PCs, over the version you have. Settings and paired devices stay.

> **Nobody has tried this version on a real PC, phone, TV or NVIDIA card yet.** It compiles, and its automatic tests pass on GitHub. If something is wrong, go back to [0.4.1](https://github.com/NithishRamamourthy/tether/releases/tag/v0.4.1), and use **Save a report** in the settings first.

## New since 0.4.1

- **Unlock a locked PC from afar.** Turn on **Reach this device before sign-in** once, on the page **This PC** or **This laptop** of the PC that you want to unlock. Then type its PIN or password from the phone or the other PC. Without it, the viewer now says that the PC is locked instead of only freezing.
- **Up to four devices on one PC at once.** They no longer push each other out.
- **Less delay at the same picture quality.** Tether goes ahead of a game on the graphics card, and Windows leaves other Wi-Fi networks alone during a session. The game may lose a few frames.
- **Switch between the PC's screens** with `Ctrl+Alt+Shift+D`.
- **Drop files on the picture** to paste them there. Cut files go to the recycle bin of the PC they came from, once all have arrived.
- **Copy and paste** also works while the PC can be reached before sign-in.
- **Rights for each paired device**: see, control, clipboard and panel.
- **Fewer hiccups**: after a power cut, a new address, a driver restart, a new refresh rate, or on a laptop that cannot keep up.
- **Save a report** puts a file on your desktop that tells what has happened. It is not sent to anyone.

The [README](https://github.com/NithishRamamourthy/tether#new-since-041) has every change.

## Not in this release

- **New phone and TV apps.** They are built, but cannot install over yours until the key that signed 0.4.0 is stored on GitHub. The app lock, zoom and smoother pictures on the phone come with them.
- HDR, pen and microphone.

## Chrome or Windows warns

The files are not signed, so both may warn. Compare the SHA-256 first, in PowerShell:

```powershell
Get-FileHash "$HOME\Downloads\Tether-0.4.7-x64.msi"
```

SUMS

If it is the same, the file is the one from this page. In Chrome, open the downloads with `Ctrl+J` and choose to keep it. In Windows, **More info** shows **Run anyway**. If a warning names a virus, delete the file.
