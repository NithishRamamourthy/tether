# Design: Dusk

Warm and calm. Your two screens stand in a landscape at dusk, and below them is one clear thing to
do. The user chose it on 2026-12-26; the mockup is `design/dusk-landscape.html`. The code is `crates/app/src/theme.rs` (colors, type,
parts), `scene.rs` (the landscape and the screens) and `window/home.rs`.

## The idea

The PC's wallpaper continues onto the other screen when that becomes its second monitor. The
picture is therefore also the status: a dark screen is not connected, a grey picture is a device
that is off, and the same picture twice means remote control.

## Colors

| Role | Light | Dark |
|---|---|---|
| Ground | `#f8ece6` | `#2a1c2b` |
| Text | `#33202f` | `#fbeee8` |
| Quiet text | `#715366` | `#c9adbd` |
| Soft fill: quiet buttons, fields | `#ecd8d0` | `#443145` |
| Accent: the main action, switches that are on, focus | `#b0375a` | `#ffb199` |
| Text on the accent | `#ffffff` | `#3a1420` |
| Good | `#1f6b3a` | `#9fdcae` |
| Problem | `#a3261f` | `#ff9d92` |

The app follows the light or dark mode of Windows. A test keeps all text at 4.5 to 1 or better.

## Type

Fonts that come with Windows, so nothing has to be shipped. Sitka 34 for the title of a page,
and only there. Segoe UI 15 for text, 13 for notes, Segoe UI Semibold for names and the main
action. If a font is missing, the built-in one takes its place.

## Shapes and space

- Buttons are pills, 44 high. Fields for digits have corners of 10. No borders, no shadows.
- Space comes in 4, 8, 16, 24 and 32.
- Pages other than Home are a sheet at the right, 600 wide, beside a small Home. In a narrow window
  the sheet covers all.
- Rows are separated by space and a thin line, not by boxes.

## Parts

- **Main button:** accent fill. At most one on a page.
- **Quiet button:** soft fill. For everything else, also for what deletes; that asks once more.
- **Switch:** accent when on, soft when off, always beside its name.
- **Menu at the top:** plain text; the current page is semibold and in the full text color.
- **The screens:** the laptop stands where it stands in the room. It can be dragged, or moved with
  the arrow keys. The glowing line between the screens is where the mouse crosses.
- **What for:** Share mouse, Second monitor or Control, always in this order, with one main button
  for Start, Pause or Resume.
- **Motion:** only the wallpaper and the switches move. Nothing does if Windows has animations off.

## Never

- Two main buttons on a page.
- A box around every group.
- A status shown by color alone; words say it too.

## Android: phone and TV

Chosen on 2026-12-25: a mix of "Dusk glass" and "Handheld". The mockup is `design/android.html`,
"Your mix".

- **The console:** the wallpaper is its body. The game sits in the middle, uncovered, in a dark
  frame. Buttons are raised plum shapes that sink when pressed; joysticks are peach.
- **Two layouts:** "Around the game" is the usual one. "Over the game" fills the screen with the
  picture, and the same controls turn to glass.
- **Always dark**, on both phone and TV. Colors are those of the dark column above.
- **Type:** Literata for titles, Figtree for the rest, both shipped with the app (SIL Open Font
  License).
- **Main button:** raised peach, one per screen. On the TV, the focused control has a white ring.
- The PC's last picture on the home screens stays on the device, and can be turned off.
