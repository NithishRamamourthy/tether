# Software by others

Tether's own code is under the [MIT License](LICENSE). It uses the following, each under its own licence.

| Software | Licence | How Tether uses it |
|---|---|---|
| [FFmpeg](https://ffmpeg.org) 9.1, [build by BtbN](https://github.com/BtbN/FFmpeg-Builds/releases/tag/autobuild-2026-12-24-14-01) | LGPL 3.0 | Unchanged, as separate DLLs beside the program, which you can replace. The licence is in `FFmpeg-LICENSE.txt` in each release. Its source is FFmpeg commit `dc3fa0e87b` |
| [Virtual Display Driver](https://github.com/VirtualDrivers/Virtual-Display-Driver) 26.12.3 | MIT | Unchanged, in the folder `driver`, with its licence. Installed only after asking |
| [ViGEmBus](https://github.com/nefarius/ViGEmBus) | BSD 3-Clause | Not included. Tether only opens its page |
| Steam Streaming Speakers, by Valve | Proprietary | Not included. Tether installs the copy that Steam has put on the machine |
| Rust libraries, listed in `Cargo.lock` | Mostly MIT or Apache 2.0; also BSD, ISC, Zlib, BSL 1.0, Unicode 3.0 and WTFPL | Built into the program |
| [ZXing](https://github.com/zxing/zxing) core 3.5.3 | Apache 2.0 | Built into the Android app. Reads QR codes |
| AndroidX and Jetpack Compose, Kotlin | Apache 2.0 | Built into the Android app |
| [Open-Meteo](https://open-meteo.com) | CC BY 4.0 for its data | Not included. The Android app asks it for the weather in the city that the user typed, and names it there |
| Fonts Figtree and Literata | SIL Open Font License 1.1 | Built into the Android app, with their licences in `android/licenses` |
| Fonts that come with egui | SIL Open Font License 1.1, Ubuntu Font Licence 1.0 and others | Built into the program |

Sunshine, Moonlight and TailRemote inspired Tether, and [PhoneBox](https://github.com/ersinkoc/phonebox) its panel. No code was copied from them.

All these licence texts are in one file beside the downloads, from 0.4.9 on: `Tether-0.4.9-licences.txt`. `python scripts/licences.py OUT.txt` writes it, and each release needs its own.
