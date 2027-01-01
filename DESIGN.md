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

## The page for browsers

`crates/web/src/page` has the same colors and shapes, with the fonts that the device has. While the
PC is shown, there is only its picture and one button, **Menu**, which is faint until it is needed.

## Android: phone and TV

Chosen on 2026-12-26: "Dusk landscape", the same as on Windows. The mockup is
`design/dusk-landscape-android.html`. The code is `Look.kt` (colors, type, parts) and `Scene.kt`
(the landscape), both in `android/app/src/main/java/app/tether/`.

- **One landscape** lies behind every page: sky, sun and four hills. It never changes places, it only
  moves: each page says where its sun and hills are (`Behind(Scene(...))`).
- **It is the status too.** Night with stars and dark screens is a PC that is off. On the panel, the
  hills rise with the last minute of graphics card, processor and memory.
- **Dock and sheet:** what can be done lies on a flat surface at the bottom, or on a sheet with round
  corners at the top. Sideways and on the TV the sheet is on the right. No borders and no shadows.
- **Words** lie on the sky or on the sheet, never over the sun. Use `Look.onSky` and `Look.onHill`.
- **Phones follow light and dark mode. The TV is always dark.** Colors are those of the table above.
- **Type:** Literata for titles, Figtree for the rest, both shipped with the app (SIL Open Font
  License).
- **Main button:** accent fill, one per page. On the TV, the focused control has a ring.
- **Playing:** "Around the game" is the usual layout, with the landscape around the picture. "Over the
  game" fills the screen with the picture, and the controls let it through.
- **Panel:** pages with a clock or the readings of the PC lie in the landscape itself. All others have
  a sheet, with what is most worth knowing as the headline above it (`headline` in `Panel.kt`).
  Sideways, a sheet is arranged like upright.
- The PC's last picture on the home screens stays on the device, and can be turned off.
