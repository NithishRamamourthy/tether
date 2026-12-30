//! Draws the panel into memory. Direct2D does this on the processor here, on a thread of its
//! own, so the graphics card and the video never wait for text.

use crate::Result;
use crate::panel::{
    Button, Choice, HEIGHT, NOTE_HEIGHT, NOTE_WIDTH, Numbers, PADDING, Place, Rect, WIDTH, buttons,
};
use media::Size;
use std::ffi::c_void;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::core::w;

/// The colors of `DESIGN.md` that the panel needs. The window's are in `crates/app/src/theme.rs`.
struct Look {
    ground: u32,
    text: u32,
    quiet: u32,
    soft: u32,
    accent: u32,
    on_accent: u32,
}

const LIGHT: Look = Look {
    ground: 0xf8ece6,
    text: 0x33202f,
    quiet: 0x715366,
    soft: 0xecd8d0,
    accent: 0xb0375a,
    on_accent: 0xffffff,
};

const DARK: Look = Look {
    ground: 0x2a1c2b,
    text: 0xfbeee8,
    quiet: 0xc9adbd,
    soft: 0x443145,
    accent: 0xffb199,
    on_accent: 0x3a1420,
};

fn color(hex: u32) -> D2D1_COLOR_F {
    let part = |shift: u32| (hex >> shift & 0xff) as f32 / 255.0;
    D2D1_COLOR_F {
        r: part(16),
        g: part(8),
        b: part(0),
        a: 1.0,
    }
}

fn mix(from: D2D1_COLOR_F, to: D2D1_COLOR_F, amount: f32) -> D2D1_COLOR_F {
    let mix = |from: f32, to: f32| from + (to - from) * amount;
    D2D1_COLOR_F {
        r: mix(from.r, to.r),
        g: mix(from.g, to.g),
        b: mix(from.b, to.b),
        a: 1.0,
    }
}

/// Whether programs should be light, as chosen in the settings of Windows.
fn wants_light() -> bool {
    let mut light = 1u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: static names, and a local of the stated size. If it fails, the local stays 1.
    let _ = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut light).cast()),
            Some(&mut size),
        )
    };
    light != 0
}

/// What the panel shows at one moment.
#[derive(Clone, Copy)]
pub struct Content<'a> {
    pub numbers: &'a Numbers,
    /// Otherwise the mouse belongs to the host, and a line says how to get it.
    pub buttons: bool,
    pub hovered: Option<Button>,
    pub choice: Choice,
    pub fullscreen: bool,
}

pub struct Artist {
    direct2d: ID2D1Factory,
    name: IDWriteTextFormat,
    value: IDWriteTextFormat,
    small_name: IDWriteTextFormat,
    small_value: IDWriteTextFormat,
    button: IDWriteTextFormat,
    note: IDWriteTextFormat,
}

impl Artist {
    pub fn new() -> Result<Self> {
        // SAFETY: plain calls that create objects. They stay on this thread.
        let (direct2d, write): (_, IDWriteFactory) = unsafe {
            (
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
                DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?,
            )
        };
        let format = |size, weight, alignment| -> Result<IDWriteTextFormat> {
            // SAFETY: static strings and plain values.
            unsafe {
                let format = write.CreateTextFormat(
                    w!("Segoe UI"),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("en-us"),
                )?;
                format.SetTextAlignment(alignment)?;
                format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                Ok(format)
            }
        };
        let (normal, strong) = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD);
        let (left, right) = (
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        );
        Ok(Self {
            direct2d,
            name: format(15.0, normal, left)?,
            value: format(15.0, strong, right)?,
            small_name: format(13.0, normal, left)?,
            small_value: format(13.0, normal, right)?,
            button: format(15.0, normal, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            note: format(13.0, normal, DWRITE_TEXT_ALIGNMENT_CENTER)?,
        })
    }

    /// Returns BGRA pixels with colors multiplied by their opacity.
    pub fn draw(&self, place: &Place, content: &Content) -> Result<Vec<u8>> {
        self.paint(place, |page, look| self.fill(page, look, content))
    }

    /// The same for a line of text.
    pub fn draw_note(&self, place: &Place, words: &str) -> Result<Vec<u8>> {
        self.paint(place, |page, look| {
            let all = Rect {
                left: 0.0,
                top: 0.0,
                right: NOTE_WIDTH,
                bottom: NOTE_HEIGHT,
            };
            page.pill(all, 16.0, color(look.ground))?;
            let room = Rect {
                left: PADDING,
                right: NOTE_WIDTH - PADDING,
                ..all
            };
            page.text(words, &self.button, room, color(look.text))
        })
    }

    fn paint(
        &self,
        place: &Place,
        fill: impl FnOnce(&Page, &Look) -> Result<()>,
    ) -> Result<Vec<u8>> {
        let look = if wants_light() { &LIGHT } else { &DARK };
        let memory = Memory::new(place.size)?;
        let properties = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            ..Default::default()
        };
        let area = RECT {
            left: 0,
            top: 0,
            right: place.size.width as i32,
            bottom: place.size.height as i32,
        };
        // SAFETY: live objects of this thread, and a rectangle inside the bitmap. Everything is
        // drawn between `BeginDraw` and `EndDraw`, which reports any error.
        unsafe {
            let target = self.direct2d.CreateDCRenderTarget(&properties)?;
            target.BindDC(memory.context, &area)?;
            target.SetDpi(96.0 * place.scale, 96.0 * place.scale);
            // Colored fringes need an opaque background.
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            target.BeginDraw();
            target.Clear(None);
            let drawn = fill(&Page { target: &target }, look);
            target.EndDraw(None, None)?;
            drawn?;
        }
        Ok(memory.pixels())
    }

    fn fill(&self, page: &Page, look: &Look, content: &Content) -> Result<()> {
        let all = Rect {
            left: 0.0,
            top: 0.0,
            right: WIDTH,
            bottom: HEIGHT,
        };
        page.pill(all, 16.0, color(look.ground))?;
        let mut top = PADDING;
        for line in lines(content.numbers) {
            let height = if line.small { 20.0 } else { 26.0 };
            let row = Rect {
                left: PADDING,
                top,
                right: WIDTH - PADDING,
                bottom: top + height,
            };
            let (name, value, ink) = if line.small {
                (&self.small_name, &self.small_value, look.quiet)
            } else {
                (&self.name, &self.value, look.text)
            };
            page.text(line.name, name, row, color(ink))?;
            page.text(&line.value, value, row, color(ink))?;
            top += height;
        }
        if !content.buttons {
            // In their place.
            let (_, row) = buttons(None).next().expect("Pause is always there");
            let words = "Press Ctrl+Alt+Shift+Z\nto use the mouse here";
            return page.text(words, &self.note, row, color(look.quiet));
        }
        for (button, rect) in buttons(content.choice) {
            let screen;
            let (words, fill, ink) = match button {
                Button::Display => {
                    let (shown, count) = content.choice.unwrap_or_default();
                    screen = format!("Screen {} of {count}", shown + 1);
                    (screen.as_str(), look.soft, look.text)
                }
                Button::Fullscreen if content.fullscreen => ("Window", look.soft, look.text),
                Button::Fullscreen => ("Full screen", look.soft, look.text),
                Button::Pause => ("Pause", look.accent, look.on_accent),
                Button::Stop => ("Stop", look.soft, look.text),
            };
            let lift = if content.hovered == Some(button) {
                0.1
            } else {
                0.0
            };
            let radius = (rect.bottom - rect.top) / 2.0;
            page.pill(rect, radius, mix(color(fill), color(ink), lift))?;
            page.text(words, &self.button, rect, color(ink))?;
        }
        Ok(())
    }
}

struct Line {
    name: &'static str,
    value: String,
    small: bool,
}

/// The rows from top to bottom. [`crate::panel::HEIGHT`] has room for exactly these.
fn lines(numbers: &Numbers) -> impl Iterator<Item = Line> {
    let show = |value: Option<f64>, digits: usize, unit: &str| match value {
        Some(value) => format!("{value:.digits$}{unit}"),
        None => "–".into(),
    };
    let [encoding, network, decoding, display, total] = numbers.delays;
    [
        ("Delay", total, 1, " ms", false),
        ("Encoding", encoding, 1, " ms", true),
        ("Network", network, 1, " ms", true),
        ("Decoding", decoding, 1, " ms", true),
        ("Display", display, 1, " ms", true),
        ("Frames per second", numbers.fps, 0, "", false),
        ("Bitrate", numbers.mbps, 1, " Mbit/s", false),
        ("Lost packets", numbers.lost_percent, 1, " %", false),
        (
            "Longest freeze in 10 s",
            numbers.longest_freeze_ms,
            0,
            " ms",
            false,
        ),
    ]
    .into_iter()
    .map(move |(name, value, digits, unit, small)| Line {
        name,
        value: show(value, digits, unit),
        small,
    })
}

struct Page<'a> {
    target: &'a ID2D1RenderTarget,
}

fn native(rect: Rect) -> D2D_RECT_F {
    D2D_RECT_F {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    }
}

impl Page<'_> {
    fn brush(&self, color: D2D1_COLOR_F) -> Result<ID2D1SolidColorBrush> {
        // SAFETY: a live target and a valid local.
        Ok(unsafe { self.target.CreateSolidColorBrush(&color, None) }?)
    }

    fn pill(&self, rect: Rect, radius: f32, color: D2D1_COLOR_F) -> Result<()> {
        let shape = D2D1_ROUNDED_RECT {
            rect: native(rect),
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: a live target that is being drawn to, and a valid local.
        unsafe {
            self.target
                .FillRoundedRectangle(&shape, &self.brush(color)?)
        };
        Ok(())
    }

    fn text(
        &self,
        words: &str,
        format: &IDWriteTextFormat,
        rect: Rect,
        color: D2D1_COLOR_F,
    ) -> Result<()> {
        let words: Vec<u16> = words.encode_utf16().collect();
        // SAFETY: a live target that is being drawn to, and valid locals.
        unsafe {
            self.target.DrawText(
                &words,
                format,
                &native(rect),
                &self.brush(color)?,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        Ok(())
    }
}

/// A bitmap in ordinary memory that Direct2D can draw to.
struct Memory {
    context: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *const u8,
    length: usize,
}

impl Memory {
    fn new(size: Size) -> Result<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.width as i32,
                // Negative means that the first row is at the top.
                biHeight: -(size.height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        // SAFETY: a valid description and out-parameter. `drop` releases both objects.
        unsafe {
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let context = CreateCompatibleDC(None);
            let previous = SelectObject(context, bitmap.into());
            Ok(Self {
                context,
                bitmap,
                previous,
                bits: bits.cast(),
                length: size.width as usize * size.height as usize * 4,
            })
        }
    }

    fn pixels(&self) -> Vec<u8> {
        // SAFETY: the bitmap holds four bytes for each pixel and lives as long as `self`. The
        // flush makes sure that Windows has finished drawing.
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts(self.bits, self.length).to_vec()
        }
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        // SAFETY: our own objects, each released once.
        unsafe {
            SelectObject(self.context, self.previous);
            let _ = DeleteDC(self.context);
            let _ = DeleteObject(self.bitmap.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::place;

    fn draw(dpi: u32, buttons: bool, hovered: Option<Button>) -> (Size, Vec<u8>) {
        let client = Size {
            width: 2880,
            height: 1800,
        };
        let place = place(client, dpi).unwrap();
        let numbers = Numbers {
            delays: [Some(7.1), Some(1.9), Some(2.4), Some(0.9), Some(12.4)],
            fps: Some(90.0),
            mbps: Some(58.2),
            lost_percent: Some(0.0),
            longest_freeze_ms: None,
        };
        let content = Content {
            numbers: &numbers,
            buttons,
            hovered,
            choice: None,
            fullscreen: true,
        };
        let pixels = Artist::new().unwrap().draw(&place, &content).unwrap();
        (place.size, pixels)
    }

    #[test]
    fn the_panel_is_opaque_with_round_corners_at_every_scale() {
        for dpi in [96, 144, 192, 288] {
            let (size, pixels) = draw(dpi, true, None);
            assert_eq!(pixels.len(), (size.width * size.height * 4) as usize);
            let opacity = |x: u32, y: u32| pixels[((y * size.width + x) * 4 + 3) as usize];
            assert_eq!(opacity(0, 0), 0, "at {dpi}");
            assert_eq!(opacity(size.width - 1, size.height - 1), 0, "at {dpi}");
            for part in 1..10 {
                let at = (size.width * part / 10, size.height * part / 10);
                assert_eq!(opacity(at.0, at.1), 255, "at {dpi}");
            }
            // Multiplied colors are never brighter than their opacity.
            assert!(pixels.chunks(4).all(|p| p[..3].iter().all(|c| *c <= p[3])));
        }
    }

    #[test]
    fn the_buttons_change_when_the_mouse_is_theirs() {
        let plain = draw(96, true, None);
        assert_ne!(plain, draw(96, false, None));
        assert_ne!(plain, draw(96, true, Some(Button::Stop)));
        assert_ne!(
            draw(96, true, Some(Button::Fullscreen)),
            draw(96, true, Some(Button::Stop))
        );
    }

    #[test]
    fn rows_end_above_the_buttons() {
        let height: f32 = lines(&Numbers::default())
            .map(|line| if line.small { 20.0 } else { 26.0 })
            .sum();
        assert_eq!(PADDING + height + 12.0, buttons(None).next().unwrap().1.top);
    }

    /// Writes the pictures into the folder in TETHER_PICTURES, to look at them.
    #[test]
    #[ignore = "for looking at the panel"]
    fn pictures() {
        let folder = std::path::PathBuf::from(std::env::var("TETHER_PICTURES").unwrap());
        for (name, buttons) in [("buttons", true), ("captured", false)] {
            let (size, pixels) = draw(192, buttons, Some(Button::Fullscreen));
            let mut file = b"BM".to_vec();
            file.extend((54 + pixels.len() as u32).to_le_bytes());
            for n in [0, 54, 40, size.width] {
                file.extend(n.to_le_bytes());
            }
            file.extend((-(size.height as i32)).to_le_bytes());
            file.extend([1, 0, 32, 0]);
            file.extend([0; 24]);
            file.extend(pixels);
            std::fs::write(folder.join(format!("{name}.bmp")), file).unwrap();
        }
    }
}
