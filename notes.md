## Download

| Device | Download |
|---|---|
| Windows PC or laptop | [Tether-0.4.9-x64.msi](https://github.com/NithishRamamourthy/tether/releases/download/v0.4.9/Tether-0.4.9-x64.msi) |
| Android phone and TV | Stay with [0.4.0](https://github.com/NithishRamamourthy/tether/releases/tag/v0.4.0). It works with 0.4.9 on the PC |

Install it on both PCs, over the version you have. Settings and paired devices stay.

> **Nobody has tried this version on a real PC, phone, TV or NVIDIA card yet.** It compiles, and its automatic tests pass on GitHub. If something is wrong, use **Save a report** in the settings, then go back to [0.4.7](https://github.com/NithishRamamourthy/tether/releases/tag/v0.4.7).

## New since 0.4.7

- **One mouse for several PCs.** On the PC in the middle, start **Share mouse** for one PC, then for the next. Up to four fit, one at each side.
- **Files over the edge.** Drag files against the edge of a shared mouse, let go on the field there, and paste them on the other PC.
- **Controllers go along** with the shared mouse. The other PC needs the gamepad driver ViGEmBus.
- **One window only** while you view: `Ctrl+Alt+Shift+O`.
- **HDR**, **sharper colored text** and **your microphone** for the other PC. All three are off until you turn them on in the settings.
- **Touch screens and pens**, with pressure and tilt.
- **A network cable goes before Wi-Fi** whenever both PCs have one.

Most of this needs 0.4.9 on both PCs. The [README](https://github.com/NithishRamamourthy/tether#new-in-049) says how to use each.

## Waits for the next phone and TV app

New apps are built, but cannot install over yours until the key that signed 0.4.0 is stored on GitHub. These come with them: the phone as second monitor, as TV remote and with its own screen on the PC, copy and paste between phone and PC, a phone or TV with the shared mouse, the app lock, zoom, and HDR, pen and microphone from the phone.

## Chrome or Windows warns

The files are not signed, so both may warn. Compare the SHA-256 first, in PowerShell:

```powershell
Get-FileHash "$HOME\Downloads\Tether-0.4.9-x64.msi"
```

SUMS

If it is the same, the file is the one from this page. In Chrome, open the downloads with `Ctrl+J` and choose to keep it. In Windows, **More info** shows **Run anyway**. If a warning names a virus, delete the file.
