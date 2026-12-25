//! Copies pointer images from one machine to the other.

use proto::wire::CursorShape;
use std::ffi::c_void;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLEAR: [u8; 4] = [0; 4];
const BLACK: [u8; 4] = [0, 0, 0, 255];
const WHITE: [u8; 4] = [255; 4];

/// Reads a pointer image. Its `id` is left at zero.
///
/// Of an animated pointer this is the first picture. `None` if the pointer is gone already, or
/// is too large to send.
pub fn read(cursor: HCURSOR) -> Option<CursorShape> {
    let mut info = ICONINFO::default();
    // SAFETY: Windows checks the handle. It then hands us two bitmaps to delete.
    unsafe { GetIconInfo(HICON(cursor.0), &mut info) }.ok()?;
    let (mask, colour) = (Bitmap(info.hbmMask), Bitmap(info.hbmColor));
    let has_colour = !colour.0.is_invalid();
    let (width, mask_rows) = mask.size()?;
    // Without colours, the mask holds two pictures, one above the other.
    let height = if has_colour { mask_rows } else { mask_rows / 2 };
    let max = u32::from(CursorShape::MAX_SIDE);
    if width == 0 || height == 0 || width > max || height > max {
        return None;
    }
    let count = (width * height) as usize;
    let mask = mask.pixels(width, mask_rows)?;
    let colour = if has_colour {
        colour.pixels(width, height)?
    } else {
        mask.get(count..)?.to_vec()
    };
    let transparent: Vec<bool> = mask[..count].iter().map(|p| p[0] != 0).collect();
    Some(CursorShape {
        id: 0,
        width: width as u16,
        height: height as u16,
        hot_x: info.xHotspot.min(width - 1) as u16,
        hot_y: info.yHotspot.min(height - 1) as u16,
        rgba: combine(&transparent, &colour, width as usize).into_flattened(),
    })
}

/// Turns the two layers of a classic pointer into one with transparency. The colours are in the
/// order blue, green, red, alpha.
fn combine(transparent: &[bool], colour: &[[u8; 4]], width: usize) -> Vec<[u8; 4]> {
    let has_alpha = colour.iter().any(|p| p[3] != 0);
    // Some pointers, like the text beam, invert what is below them. Transparency cannot express
    // that, so draw them black with a white outline, which shows on any background.
    let inverts = |i: usize| !has_alpha && transparent[i] && colour[i][..3] != [0; 3];
    let near_inverted = |i: usize| {
        let (x, y) = ((i % width) as isize, (i / width) as isize);
        let (w, h) = (width as isize, (colour.len() / width) as isize);
        (-1..=1).any(|dy| {
            (-1..=1).any(|dx| {
                let (x, y) = (x + dx, y + dy);
                (0..w).contains(&x) && (0..h).contains(&y) && inverts((y * w + x) as usize)
            })
        })
    };
    (0..colour.len())
        .map(|i| {
            let [b, g, r, a] = colour[i];
            if has_alpha {
                [r, g, b, a]
            } else if !transparent[i] {
                [r, g, b, 255]
            } else if inverts(i) {
                BLACK
            } else if near_inverted(i) {
                WHITE
            } else {
                CLEAR
            }
        })
        .collect()
}

/// Whether nothing of it can be seen. Some games hide the pointer this way.
pub fn is_blank(shape: &CursorShape) -> bool {
    shape.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 0)
}

/// A pointer image of our own.
pub struct Cursor(isize);

impl Cursor {
    /// Returns `None` if Windows refuses it, or the shape is not as large as it says.
    pub fn new(shape: &CursorShape) -> Option<Self> {
        let (width, height) = (i32::from(shape.width), i32::from(shape.height));
        let (pixels, _) = shape.rgba.as_chunks::<4>();
        if pixels.is_empty() || pixels.len() != (width * height) as usize {
            return None;
        }
        let bgra: Vec<[u8; 4]> = pixels.iter().map(|&[r, g, b, a]| [b, g, r, a]).collect();
        // Rows of a mask are padded to 16 bits. It is ignored, because the colours have alpha.
        let mask = vec![0u8; (width as usize).div_ceil(16) * 2 * height as usize];
        // SAFETY: both buffers are as large as the sizes say. Windows copies the bitmaps, and
        // ours are deleted afterwards.
        unsafe {
            let mask = Bitmap(CreateBitmap(
                width,
                height,
                1,
                1,
                Some(mask.as_ptr().cast()),
            ));
            let colour = Bitmap(CreateBitmap(
                width,
                height,
                1,
                32,
                Some(bgra.as_ptr().cast()),
            ));
            let info = ICONINFO {
                fIcon: false.into(),
                xHotspot: shape.hot_x.into(),
                yHotspot: shape.hot_y.into(),
                hbmMask: mask.0,
                hbmColor: colour.0,
            };
            CreateIconIndirect(&info).ok().map(|i| Self(i.0 as isize))
        }
    }

    /// Valid until `self` is dropped.
    pub fn handle(&self) -> HCURSOR {
        HCURSOR(self.0 as *mut _)
    }
}

impl Drop for Cursor {
    fn drop(&mut self) {
        // SAFETY: our own cursor, destroyed once.
        let _ = unsafe { DestroyCursor(self.handle()) };
    }
}

struct Bitmap(HBITMAP);

impl Bitmap {
    fn size(&self) -> Option<(u32, u32)> {
        let mut info = BITMAP::default();
        // SAFETY: a buffer of the stated size. Windows checks the handle.
        let written = unsafe {
            GetObjectW(
                self.0.into(),
                size_of::<BITMAP>() as i32,
                Some((&raw mut info).cast::<c_void>()),
            )
        };
        (written != 0).then_some((
            u32::try_from(info.bmWidth).ok()?,
            u32::try_from(info.bmHeight).ok()?,
        ))
    }

    /// Reads the pixels with 32 bits each, top row first.
    fn pixels(&self, width: u32, height: u32) -> Option<Vec<[u8; 4]>> {
        let mut pixels = vec![[0u8; 4]; (width * height) as usize];
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: the buffer holds `height` rows of `width` pixels of 32 bits, which need no
        // padding. The screen's device context is released again.
        let rows = unsafe {
            let screen = GetDC(None);
            let rows = GetDIBits(
                screen,
                self.0,
                0,
                height,
                Some(pixels.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS,
            );
            ReleaseDC(None, screen);
            rows
        };
        (rows == height as i32).then_some(pixels)
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: our own bitmap, deleted once.
            let _ = unsafe { DeleteObject(self.0.into()) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pointers_of_windows_survive_the_trip() {
        for name in [
            IDC_ARROW, IDC_IBEAM, IDC_SIZEWE, IDC_HAND, IDC_WAIT, IDC_CROSS,
        ] {
            // SAFETY: loads a pointer that is part of Windows.
            let original = unsafe { LoadCursorW(None, name) }.unwrap();
            let shape = read(original).unwrap();
            assert!(!is_blank(&shape));
            let copy = Cursor::new(&shape).unwrap();
            assert_eq!(read(copy.handle()).unwrap(), shape);
        }
    }

    #[test]
    fn a_wrong_size_and_a_dead_handle_are_refused() {
        let shape = |width, len| CursorShape {
            id: 1,
            width,
            height: 2,
            hot_x: 0,
            hot_y: 0,
            rgba: vec![9; len],
        };
        assert!(Cursor::new(&shape(2, 16)).is_some());
        assert!(Cursor::new(&shape(2, 12)).is_none());
        assert!(Cursor::new(&shape(0, 0)).is_none());
        assert!(read(HCURSOR(12345 as *mut _)).is_none());
    }

    #[test]
    fn inverting_pixels_become_black_with_an_outline() {
        let (on, off) = ([255, 255, 255, 0], [0; 4]);
        // One inverting pixel among transparent ones, then a black and a white one.
        let colour = [off, off, on, off, off, off, on];
        let transparent = [true, true, true, true, true, false, false];
        assert_eq!(
            combine(&transparent, &colour, 7),
            [CLEAR, WHITE, BLACK, WHITE, CLEAR, BLACK, WHITE]
        );
        // With alpha, the mask means nothing.
        let blue = [255, 0, 0, 128];
        assert_eq!(
            combine(&[true, false], &[blue, off], 2),
            [[0, 0, 255, 128], CLEAR]
        );
    }
}
