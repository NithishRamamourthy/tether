# Tether

Use one Windows PC from another, or turn your laptop into a second monitor, with as little delay as possible. One app for both machines, written in Rust, and one for Android phones and TVs.

![Home page: both screens side by side in a landscape, and below them the choice between sharing the mouse, a second monitor and control](docs/images/home.png)

## What it does

- **Second monitor with one click.** The laptop becomes an extra display of the PC, in its own resolution and refresh rate.
- **One mouse and keyboard for up to five PCs**, and for phones and TVs. Push the pointer over the edge of one screen and it goes on at the other. No video is sent, and it works in both directions.
- **Remote control** with sound, keyboard, mouse and gamepads.
- **From a phone or TV** too: play with an on-screen gamepad or a real controller, type, and use the whole desktop.
- **A panel for your desk**: the phone shows how the PC is doing, what is playing and more, and has buttons for the PC.
- **Copy and paste** text, pictures, files and folders in both directions, or drop files on the picture of the other PC.
- **Works away from home** through [Tailscale](https://tailscale.com), and can wake a sleeping PC.
- **Unlock a locked PC from afar**, and answer permission prompts, if you [turn that on](#reach-a-locked-pc).
- **Up to four devices at once** on one PC, for example a phone, a laptop and a TV.
- **PCs with several screens**: switch between them while you watch, or show only one window.
- **The phone's screen on the PC**, with the PC's mouse as a finger.
- **The phone as remote for a TV**: trackpad, arrows and keyboard.
- **Your devices in one list.** See which are online or when they were last seen, who is connected now, and rename, remove or disconnect them.
- **Only paired devices get in.** You pair once with a six-digit code, and decide what each device may do. Everything is encrypted.

> [!NOTE]
> The latest release is 0.4.11. **What is new since 0.4.1 has hardly been tried on a real PC, phone or TV yet.** It compiles and its automatic tests pass. Before that, video, control, pairing and sound have run between two machines. Copy and paste between two machines, gamepads, waking and Tailscale have not been tried on real machines yet. The second monitor works, but has only been used briefly.

## Download

| Device | Download |
|---|---|
| Windows PC or laptop | [Tether-0.4.11-x64.msi](https://github.com/hawk0x/tether/releases/download/v0.4.11/Tether-0.4.11-x64.msi) |
| Android phone | [Tether-Android-Phone-0.4.11.apk](https://github.com/hawk0x/tether/releases/download/v0.4.11/Tether-Android-Phone-0.4.11.apk) |
| Android TV | [Tether-Android-TV-0.4.11.apk](https://github.com/hawk0x/tether/releases/download/v0.4.11/Tether-Android-TV-0.4.11.apk) |

There is also a [portable Windows version](https://github.com/hawk0x/tether/releases/download/v0.4.11/Tether-0.4.11-portable.zip) that needs no installing. All versions are under [Releases](../../releases).

### Before you install the phone or TV app

**The 0.4.11 app has a temporary key of its own.** Android only updates an app with the same key, so it cannot update 0.4.9 or 0.4.0:

1. **Uninstall the Tether that you have** on the phone or TV. This removes its settings and paired PCs.
2. Install 0.4.11 and [pair it again](#android-phone-or-tv). On the PC, you can remove the old entry of the phone or TV.

**You need to do the same once more** when the version with the lasting key comes. From then on, updates install over the app and keep everything.

If you would rather wait for that, [0.4.9](https://github.com/hawk0x/tether/releases/tag/v0.4.9) on the phone or TV also works with 0.4.11 on the PC, without what is [new in 0.4.11](#new-in-0411). [0.4.0](https://github.com/hawk0x/tether/releases/tag/v0.4.0) works too, also without what was [new in 0.4.9](#new-on-phone-and-tv).

### If Chrome or Windows warns

The Windows files are not signed, and hardly anybody has downloaded them, so both may warn. Chrome may block the download: open its list of downloads with `Ctrl+J` and choose to keep the file. Windows may speak of an unknown publisher: **More info** shows **Run anyway**.

First make sure that it is the right file. In PowerShell:

```powershell
Get-FileHash "$HOME\Downloads\Tether-0.4.11-x64.msi"
```

It has to show the same SHA-256 as the [release page](https://github.com/hawk0x/tether/releases/tag/v0.4.11). If it does not, or if a warning names a virus, delete the file.

## Coming in 0.4.12

**Not released yet**, so the downloads above do not have it. It is for Windows, phone and TV. The page for browsers has been tried in Chrome, Edge and Firefox on Linux, with a stand-in for the PC. Nothing of it has been tried on a real PC, phone or TV.

- **Clicks that arrive on bad Wi-Fi.** Every click, key and controller button goes out a second time 2 ms later, unless the other device has confirmed it by then. In a simulation with lost packets, fewer than half as many clicks came late. Nothing to turn on.
- **Pair by scanning.** Beside its code, the PC shows a picture of it. In Tether on the phone, choose to pair a device and then **Scan a code**. A TV and most PCs have no camera, so their pairing page shows a picture too: on the phone, scan that one first and then the one of the PC to view. Typing works as before. Scanning needs 0.4.12 on every device that takes part.
- **[View your PC in a browser](#in-a-web-browser)**, on a device without Tether.

## New in 0.4.11

For Windows, phone and TV. The first two need it on both the PC and the phone or TV. Not tried on real devices yet:

- [PlayStation controllers](#playstation-controllers) of a phone or TV are PlayStation controllers in games.
- The TV app has a page [Steam](#on-a-tv-or-with-a-controller), which starts your Steam games and shows them on the TV.
- While you pair, the sign beside "Looking for PCs" moves, on the phone, the TV and Windows. The search goes on for as long as the page is open: it asks the network every five seconds, where before it soon asked only once an hour.
- The display driver is installed with one display and an older, tried part of Windows (Direct3D 11). One PC's graphics driver crashed when it was installed with four and Direct3D 12. Whether this is the cure is not known yet, and it has not been tried on an AMD card. Save your work before you install that driver. Everything else works without it.

## New in 0.4.9

For Windows. Most of this needs 0.4.9 or newer on both PCs.

| New | How to use it |
|---|---|
| One mouse for several PCs | On the PC in the middle, choose **Share mouse** and **Start** for one PC, then for the next. Each stands at its own side, and up to four fit. The others may have an older Tether |
| Files over the edge | While the mouse is shared, drag files against the edge, let go on the field there, and paste them on the other PC with `Ctrl+V`. **Files over the edge** in the settings turns it off |
| Controllers go along | While the mouse is on another PC, so is your controller. That PC needs [ViGEmBus](https://github.com/nefarius/ViGEmBus). **Controllers go along** in the settings turns it off |
| One window only | Press `Ctrl+Alt+Shift+O` while you view. Again for the whole screen |
| HDR | Turn on **HDR** in the settings of the PC you view from. Both screens have to show HDR |
| Sharper colored text | Turn on **Sharper colored text** in the settings of the PC you view from. It takes more work on both graphics cards |
| Touch and pen | Use the touch screen or pen of the PC you view from. Pressure and tilt go along |
| Your microphone | Turn on **Microphone** in the settings of the PC you view from. The other PC needs Steam's virtual microphone |
| Cable before Wi-Fi | Nothing to do: Tether uses a network cable whenever both PCs have one |

### New on phone and TV

The app has this since 0.4.9, and 0.4.0 has none of it:

- the phone as a second monitor, as a remote for the TV, and its screen on the PC
- copy and paste between phone and PC
- a phone or TV as one of the devices with the shared mouse
- HDR, several fingers, pen and microphone from the phone, and less delay over a USB cable
- one window only, switching between the PC's screens, and pinch to zoom
- a lock that asks for your finger, face or the phone's code
- pictures timed to the display, and mice and controllers sent at once
- finding a PC at its new address, and as many pictures as a weak device can show

## New in 0.4.7

All of this came to Windows with 0.4.7, since 0.4.1. The numbers say which step brought it. Steps 0.4.2 to 0.4.6 had no release of their own. Settings and paired devices stay as they are.

**A locked PC** (0.4.2)

- With **Reach this device before sign-in** on, the picture follows to Windows' sign-in screen and back, so you can type the PIN or password from afar.
- With it off, the viewer now says that the PC is locked, instead of only freezing. The PC offers the switch the next time you open Tether there.

**Several devices** (0.4.2, 0.4.5)

- Up to four devices can use one PC at once, each with its own quality. Before, they pushed each other out. A fifth is told why it cannot join.
- The PC lists who is connected, with a **Disconnect** for each.
- **Allow several** lets more than one of them have a second monitor.

**Less delay, at the same picture quality** (0.4.3, 0.4.7)

- Tether's work goes ahead of a game on the graphics card. The game may lose a few frames.
- Windows does not look for other Wi-Fi networks during a session, which may have caused short freezes.
- A change of quality no longer stops the picture for a moment.

**Safety** (0.4.4, 0.4.6)

- **Rights** beside each paired device: see the screen, control it, share the clipboard, open the panel.
- One wrong pairing code no longer hides the code. It stays for its three tries.

**Screens, files and clipboard** (0.4.7)

- Switch between the PC's screens with `Ctrl+Alt+Shift+D`, or in the panel over the picture.
- Drop files on the picture to paste them there.
- Files that you cut go to the recycle bin of the PC they came from, once all have arrived.
- Copy and paste also works while **Reach this device before sign-in** is on.
- A PC with no screen connected can be seen, if Tether's display driver is installed.

**Fewer hiccups** (0.4.2, 0.4.6)

- Settings and pairings survive a power cut, and the PC's usual speakers come back after one.
- A PC is found again after its address has changed.
- A laptop that cannot keep up gets as many pictures as it can show, and no longer drops them again and again.
- A paused view lets both machines sleep.
- A new refresh rate is followed at once, and the viewer survives a restart of its graphics driver.

**Help** (0.4.6, 0.4.7)

- **Save a report** in the settings writes what has happened to a file on your desktop. It is not sent to anyone.
- A line on Home says when another device has a newer Tether.

## Install

### Windows

You need Windows 11 (64-bit) and, on the machine that is viewed, an AMD, Intel or NVIDIA graphics chip that can encode HEVC. NVIDIA is new and has not been tried on a real card yet: it needs driver 570 or newer.

1. Run the `.msi` on **both** machines, over the version you have. Use the same version on each.
2. If your home Wi-Fi is marked as public in Windows, tick the box about public networks.
3. On one machine, open the page **This PC** or **This laptop** and choose **Show a code**.
4. On the other, choose **Pair a device** and type the code.

### Android phone or TV

It needs Android 10 or later. Both downloads are the same app, which shows the interface that fits the device.

1. Open the `.apk` on the phone or TV. Android asks you to allow installing from that source.
2. On the PC, turn on **Allow connections** and choose **Show a code**.
3. In the app, choose **Pair a PC**, choose the PC or type its address, and type the code.

Games need [ViGEmBus](https://github.com/nefarius/ViGEmBus) on the PC. Using the desktop does not.

> [!NOTE]
> The TV version and controllers have only been tried in emulators. Accents and emoji, and waking a PC through another one, need Tether 0.2.0 on the PC.

## Use

On **Home**, choose what the other machine is for, then **Start**:

- **Share mouse**: one mouse and keyboard for both. Drag the laptop in the picture to where it really stands, then push the pointer over that edge. From then on, it starts by itself when both are on the network. To share with more devices, choose the next one below the picture and start that too, on the same PC. Up to four fit, one at each side.
- **Second monitor**: this screen becomes an extra display of the other machine.
- **Control**: see and use the other machine's screen.

A phone or TV has to [let this PC in](#let-a-pc-use-your-phone-or-tv) first, which needs the app from 0.4.9 on.

A touch screen or pen here also works there. The settings have switches for HDR, sharper colored text and your microphone.

Files dropped on the picture are pasted at that place. Files that you cut go to the recycle bin of the machine they came from, once all of them have arrived.

### Reach a locked PC

Windows shows its sign-in screen only to programs with special rights, so this is off at first. Turn it on once, on the PC that you want to unlock from afar:

1. Install Tether there with the `.msi`. The portable version cannot do it.
2. Open Tether on that PC, and there the page **This PC** or **This laptop**.
3. Beside **Reach this device before sign-in**, choose **Turn on**. Windows asks for your permission.

Then connect as usual. Click or press a key to get from the wallpaper to the sign-in screen, and type your PIN or password. `Ctrl+Alt+Shift+End` presses Ctrl+Alt+Del there. **Remove** in the same place turns it off again. Tether never stores your PIN or password.

This also works with the 0.4.0 app on the phone, since the change is on the PC.

### While you view or share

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
| `O` | Shows only the window that is in front there, or everything again |
| `X` | Switches between full screen and a window |
| `W` | Stops |
| `End` or `Delete` | Presses Ctrl+Alt+Del on the other machine, if it can be reached before sign-in |

| This device | Settings | Measurements |
|---|---|---|
| ![Page about this device, with pairing, second monitor and drivers](docs/images/this-device.png) | ![Settings, with a group for the shared mouse](docs/images/settings.png) | ![Panel with delay, frame rate, bitrate and losses](docs/images/measurements.png) |

The measurements in the picture are from one laptop viewing itself.

### On a phone

Pinching, switching screens, fingers, pen, microphone, the USB cable and the app lock below need the app from 0.4.9 on. The 0.4.0 app has the rest.

![A game on the phone, with sticks and buttons around the picture](docs/images/phone-play.png)

**Play** shows the PC with a gamepad around the picture. A connected controller takes over from it. **Trackpad** makes the phone a touchpad and keyboard for the desktop. The Back gesture opens the menu, and a second one disconnects. Pinch the picture to zoom in on it. If the PC has several screens, the menu switches between them.

Under **Touch** in that menu, **Fingers** passes every finger on, as if the PC had a touch screen. A pen like the S Pen always works as a pen, with pressure and tilt. **Microphone** lets programs on the PC hear the phone.

With a USB cable there is less delay than on Wi-Fi: plug the phone in, turn on **USB tethering** in Android's settings, and start. Tether prefers a cable whenever there is one, also between PCs. While that is on, the PC may use the phone's mobile data. The app follows the light or dark mode of the phone.

Tether asks for your finger, face or the phone's code when you open it, and again after five minutes away. **App lock** in the settings turns that off. A phone without a screen lock is not asked.

| Home | While the PC sleeps | Typing on the PC | Settings, in light mode |
|---|---|---|---|
| ![Home page of the phone app, with the PC in a landscape, and Play, Panel and Trackpad](docs/images/phone-home.png) | ![The same page at night, with a dark screen and the button Wake](docs/images/phone-asleep.png) | ![The PC's desktop above the phone's keyboard, with Esc, Tab, Ctrl, Alt, Shift and Win](docs/images/phone-typing.png) | ![Settings for the on-screen gamepad and the trackpad](docs/images/phone-settings.png) |

### Let a PC use your phone or TV

This needs the app from 0.4.9 on. In the app, **Settings** has these at the end:

- **Let others control it** on a phone, **Phone as remote** on a TV: turn on Tether under Accessibility in Android's settings, which Tether needs to tap and type for the other device. If Android greys that out, open Tether's page in the list of apps, then the menu at the top, and choose **Allow restricted settings**. Then pair the devices with the code shown there. You can switch off each device again.
- **Show this screen**: choose the PC, and allow it when Android asks. On that PC, choose the phone, **Control** and **Start**. The PC's mouse works as a finger if you also allow control. It goes on until you stop it here or in the notification, or lock the phone. Sound comes along from apps that allow it.

For a TV, pair the phone with it, and the TV appears on the phone's Home with **Remote**.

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

**Steam** at the top of the TV app, from 0.4.11 on, shows the Steam games that are installed on the PC. Choose one with A / ✕ or OK, and it starts on the PC and plays on the TV. LB and RB / L1 and R1 change pages. It uses the [panel](#the-panel) of the PC, so that has to be on there, as it is at first.

#### PlayStation controllers

With 0.4.11 on both the PC and the phone or TV, a PS5 or PS4 controller is a PlayStation controller for games as well, so those that know it show ✕ ○ □ △. The driver on the PC, ViGEmBus, can only make a PS4 controller, so that is what games see of a DualSense, too:

| On the DualSense | In games |
|---|---|
| ✕ ○ □ △, D-pad, sticks, L1, R1, L3, R3, Options | The same |
| L2, R2 | The same, with how far they are pressed, but without the resistance of adaptive triggers |
| Create | **Share** of the PS4 controller. Where Android does not pass the touchpad on, it also presses the touchpad |
| Pressing the touchpad | The same, but not where the finger is |
| PS | The same if Android passes it on. Otherwise **Press the PS button** in the menu |
| Vibration | Ordinary rumble, without the finer haptics |
| Motion, light, microphone button, speaker | Nothing |

Some games know only Xbox controllers and then do not react. Steam translates for its own games if **PlayStation controller support** is on in its controller settings. For others, choose **Xbox** under **What games see**, on the page **Controller** at **In games**. Older versions on either side show an Xbox controller, as before.

### Your devices

Home shows every paired device. More is on the page **This PC** or **This laptop**:

- **Rename** gives a device your own name for it, on this machine only.
- **Rights** says what that device may do here: see the screen, control it, share the clipboard, open the panel. A right that you take away ends at once.
- **Remove** takes it off the list. It then needs a new code to connect.
- **Replace** is offered when a device pairs under a name that is already in the list, for example after setting up that device again.
- **Disconnect** appears while another device is connected to this one. It ends that session, but the device stays paired.
- **Why?** appears when a device cannot be reached. It checks the network, the device's last address, Tether and Tailscale, and says what to try.

### In a web browser

This comes with 0.4.12, which is [not released yet](#coming-in-0412). A device without Tether can then view and control a Windows PC in its browser. It is off until you turn it on:

1. On the PC, open **This PC** and turn on **View in a browser**. Windows asks once to let browsers through its firewall.
2. Choose **Show a code** beside **Code for a browser**. Scan the picture with the camera of the other device, or open the address shown there and type the code.
3. The browser warns that it does not know the page, because your PC made the certificate itself. Go on if the address is the one on the PC. To be sure, compare the fingerprint in the browser's details about the certificate with the one on the PC.

What to know about it:

- The PC and the other device have to be in the same network, or both in Tailscale. Nothing goes through another server, and no port is opened in your router.
- Only on networks that you trust, or over Tailscale: whoever controls the network could show you a page of their own, and the fingerprint is the only way to notice.
- A browser is paired until it is closed, or for 90 days if you choose so. The list on the PC shows each one, with **Remove**.
- Tether has to be open on the PC. A browser cannot reach the sign-in screen or windows with administrator rights, even if **Reach this device before sign-in** is on.
- It has picture, sound, mouse, keyboard and touch. The PC plays its sound as well. Shared clipboard, files, controllers, pen pressure, microphone, HDR and a second monitor need Tether.
- The picture has at most 120 frames a second, and browsers add some delay of their own. Tether's own apps stay the faster way.

## How fast it is

Delay from capturing a frame on one machine to showing it on the other, over Wi-Fi:

| Direction | Median | 95% of frames within |
|---|---|---|
| Laptop with Intel graphics to PC | 9.2 ms | 15.5 ms |
| PC with an AMD graphics card to laptop | 4.8 ms | 8.2 ms |

Short freezes of about 0.1 seconds sometimes happened on Wi-Fi. A cable has not been measured yet. More in [docs/benchmarks](docs/benchmarks/README.md).

## Known limits

- PlayStation controllers in games and the Steam page of the TV app are new in 0.4.11. They have not been tried with a real controller, game or TV yet.
- The panel has only been tried with an Android emulator and one laptop. Apple Music, Discord, Steam and Epic games, and the power buttons have not been tried for real.
- The panel, and with it the Steam page on the TV, does not work while Tether runs as administrator.
- Sharing the mouse has been tried with a stand-in for the second machine, not between two real ones yet. It does not work while one machine views another.
- With several devices around one PC, the mouse and keyboard of each reach all the others, always through that PC. The clipboard goes only between that PC and each other one, and so do files. A controller goes from the PC it is plugged into to its neighbour, and programs on the first PC still see it. Phones and TVs take no controller, no clipboard and no files this way.
- On a phone or TV, the shared mouse is one finger. The arrow keys work best on Android 13 or later.
- Some apps on the phone, such as banks and films, hide their picture and sound from the PC.
- While a program with administrator rights is in front, the shared mouse and keyboard may not reach it, or may not leave it.
- Up to four devices can use one machine at once, each with its own quality. They share its one mouse and keyboard. A fifth is turned away. Each sees one display at a time, and can switch.
- The display driver starts with one display, so only one device at a time can have a second monitor. **Allow several** on the page about that machine changes this. Versions 0.4.5 to 0.4.9 installed it with four at once.
- If a device needs a size that the display driver does not have yet, it gets the nearest one until the other machine has restarted.
- Cut files (`Ctrl+X`) are only copied when the machine they come from has **Reach this device before sign-in** on, when they are on a network or USB drive, and when something in them could not be copied.
- Files can be dropped on the picture, but not dragged out of it. Between two devices with a shared mouse, they are let go at the edge and pasted.
- Pictures from the phone arrive on the PC as PNG, which a few programs cannot paste.
- Choosing the screen, and the clipboard together with access before sign-in, need Tether 0.4.7 on both machines. Older versions still connect, without these.
- An older Tether on a PC ignores the rights of single devices, so do not go back to one if you rely on them.
- A PC without any screen can only be seen if Tether's display driver is installed on it.
- Without access before sign-in, a locked machine shows its wallpaper at most: the picture stands still when Windows asks for the PIN or password, and Tether then says so. Turn on **Reach this device before sign-in** on that machine to unlock it from afar.
- Without access before sign-in, Windows ignores the viewer's input while a program with administrator rights is in front.
- HDR needs HEVC, and a screen on both sides that shows it. While another device without HDR views the same screen, nobody gets it. It has not been tried on real screens yet.
- From 0.4.12 on, the page for browsers needs a browser with H.264 video, and the PC's graphics card has to make that for it. This has not been tried on a real PC, and neither have phones, tablets and Safari.
- **Sharper colored text** is for viewing on Windows. Both graphics cards then handle twice as many pixels, which takes longer.
- The microphone needs Steam's virtual one on the PC that should hear you.
- HDR, sharper text, touch, pen, microphone and showing one window need Tether 0.4.9 or newer on both devices.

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
