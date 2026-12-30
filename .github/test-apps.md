Test apps of Tether 0.4.9 for Android phones and Android TV. For Windows, use [Tether 0.4.9](https://github.com/NithishRamamourthy/tether/releases/tag/v0.4.9).

**Nobody has run these on a real phone or TV yet.** They build, and their automatic tests pass.

## Which file

- **Phone:** `Tether-test-Phone-0.4.9.apk`
- **TV:** `Tether-test-TV-0.4.9.apk`

Both are the same app, which shows the interface that fits the device. It needs Android 10 or later.

## Before you install

- **It is an app of its own, called Tether test.** It installs beside Tether 0.4.0 and changes nothing in it.
- **Pair it anew.** It does not know the PCs that Tether is paired with. On the PC it is listed with "(test)" behind the name of the device.
- **It is signed with a temporary key.** No later version can update it in place. The next test version needs this one uninstalled first, which removes its pairings and settings.
- **The regular app comes later,** signed with the key of the earlier releases. It will update Tether 0.4.0 in place and keep its pairings. You can then uninstall Tether test.

## Install

1. Open the `.apk` on the phone or TV, and allow installing from that source when Android asks.
2. On the PC, turn on **Allow connections** and choose **Show a code**.
3. In Tether test, choose **Pair a PC** and type the code.

## New since 0.4.0

Everything that the [README](https://github.com/NithishRamamourthy/tether#readme) marks as needing the next app: app lock, the phone's clipboard, the phone as a second monitor or as the remote of a TV, the phone's screen on the PC, zoom, touch, pen, HDR and microphone. The PC needs Tether 0.4.9 for these.

It also has seven fixes that came after 0.4.9:

- The phone's screen on the PC no longer stays damaged or empty while nothing changes on the phone.
- After a pause in the network or another app, the PC shows the same screen and window as before.
- With direct touch or a pen, a tap beside the picture no longer presses the edge of the PC's screen.
- Sending a copied picture no longer ends the app after Android has cleared its cache.
- As the remote of a TV, the arrows come back when you close the keyboard.
- The TV's list of PCs scrolls.
- A PC that pairs before the phone has found it is no longer taken for a phone.

## Check the download

Both files have this SHA-256:

```
5a0c9d4d93abc0ca1fa5eade7f1f668225e8b03a03984eeefcecfebf5da36435
```

The licences of the libraries inside are in `Tether-0.4.9-licences.txt`.
