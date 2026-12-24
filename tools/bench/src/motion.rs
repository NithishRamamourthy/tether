//! An animated window, so that Desktop Duplication has something new every refresh.
//!
//! A page of text scrolls while detailed tiles move over it. Everything is drawn once at
//! startup; each frame is only a few GPU copies, to disturb the measurement little.

use crate::error::{BenchError, Result};
use crate::window::{Layout, Window};
use media::{Gpu, clock};
use std::ffi::c_void;
use std::time::Duration;
use windows::Win32::Foundation::{COLORREF, DXGI_STATUS_OCCLUDED};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::core::{Interface, w};

const LINE_HEIGHT: u32 = 24;
const PAGE_LINES: u32 = 100;
const PAGE_HEIGHT: u32 = LINE_HEIGHT * PAGE_LINES;
const SCROLL_PER_SECOND: f64 = 600.0;
const TILE: u32 = 160;
const TILES: u32 = 6;

pub struct Drawn {
    pub frames: u64,
    pub seconds: f64,
}

impl Drawn {
    pub fn fps(&self) -> f64 {
        self.frames as f64 / self.seconds.max(1e-9)
    }
}

/// Animates until `stopping` returns true. Calls `on_shown` once the window is visible.
pub fn run(display: u32, on_shown: impl FnOnce(), stopping: impl Fn() -> bool) -> Result<Drawn> {
    let gpu = Gpu::for_display(display)?;
    let rect = Layout::for_display(&gpu, false)?.motion;
    let width = ((rect.right - rect.left) as u32).max(TILE);
    let height = ((rect.bottom - rect.top) as u32).max(TILE);

    let text = texture(
        &gpu,
        width,
        PAGE_HEIGHT + height,
        &text_page(width, height)?,
    )?;
    let tile = texture(&gpu, TILE, TILE, &tile_pixels())?;
    let window = Window::motion(rect)?;
    let swapchain = swapchain(&gpu, &window, width, height)?;
    on_shown();

    let start = clock::now();
    let elapsed = || (clock::now() - start) as f64 / 1e9;
    let mut frames = 0;
    while !stopping() {
        // The motion window has no controls; only a request to close it can arrive here.
        if window.pump() {
            break;
        }
        draw(&gpu, &swapchain, &text, &tile, (width, height), elapsed())?;
        // SAFETY: plain COM call on a live swapchain. An interval of 1 waits for the refresh.
        let status = unsafe { swapchain.Present(1, DXGI_PRESENT(0)) };
        status.ok()?;
        if status == DXGI_STATUS_OCCLUDED {
            // Present no longer waits while nothing is visible, so do not spin.
            std::thread::sleep(Duration::from_millis(5));
        }
        frames += 1;
    }
    Ok(Drawn {
        frames,
        seconds: elapsed(),
    })
}

fn draw(
    gpu: &Gpu,
    swapchain: &IDXGISwapChain1,
    text: &ID3D11Texture2D,
    tile: &ID3D11Texture2D,
    (width, height): (u32, u32),
    seconds: f64,
) -> Result<()> {
    let scroll = (seconds * SCROLL_PER_SECOND) as u32 % PAGE_HEIGHT;
    let view = D3D11_BOX {
        left: 0,
        top: scroll,
        front: 0,
        right: width,
        bottom: scroll + height,
        back: 1,
    };
    // SAFETY: all textures share one device and format. The view stays inside the text texture,
    // which is PAGE_HEIGHT + height tall, and `bounce` keeps every tile inside the back buffer.
    unsafe {
        let target: ID3D11Texture2D = swapchain.GetBuffer(0)?;
        let context = &gpu.context;
        context.CopySubresourceRegion(&target, 0, 0, 0, 0, text, 0, Some(&view));
        for n in 0..TILES {
            let speed = 250.0 + 70.0 * f64::from(n);
            let x = bounce(seconds * speed, width - TILE);
            let y = bounce(seconds * speed * 0.7 + f64::from(n) * 211.0, height - TILE);
            context.CopySubresourceRegion(&target, 0, x, y, 0, tile, 0, None);
        }
    }
    Ok(())
}

/// Moves back and forth between 0 and `range`.
fn bounce(distance: f64, range: u32) -> u32 {
    if range == 0 {
        return 0;
    }
    let position = distance as u64 % (2 * u64::from(range));
    position.min(2 * u64::from(range) - position) as u32
}

fn swapchain(gpu: &Gpu, window: &Window, width: u32, height: u32) -> Result<IDXGISwapChain1> {
    let desc = DXGI_SWAP_CHAIN_DESC1 {
        Width: width,
        Height: height,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
        ..Default::default()
    };
    // SAFETY: the device is live and the caller keeps the window until the swapchain is gone.
    unsafe {
        let device: IDXGIDevice1 = gpu.device.cast()?;
        device.SetMaximumFrameLatency(1)?;
        let factory: IDXGIFactory2 = device.GetAdapter()?.GetParent()?;
        Ok(factory.CreateSwapChainForHwnd(&gpu.device, window.handle(), &desc, None, None)?)
    }
}

/// Uploads BGRA pixels, four bytes each, without row padding.
fn texture(gpu: &Gpu, width: u32, height: u32, pixels: &[u32]) -> Result<ID3D11Texture2D> {
    assert_eq!(pixels.len(), width as usize * height as usize);
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_IMMUTABLE,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..Default::default()
    };
    let data = D3D11_SUBRESOURCE_DATA {
        pSysMem: pixels.as_ptr().cast(),
        SysMemPitch: width * 4,
        SysMemSlicePitch: 0,
    };
    let mut texture = None;
    // SAFETY: the assertion above guarantees that `pixels` covers the whole texture.
    unsafe {
        gpu.device
            .CreateTexture2D(&desc, Some(&data), Some(&mut texture))?;
    }
    texture.ok_or_else(|| BenchError::Run("D3D11 returned no texture".into()))
}

/// Draws the page, followed by enough of its start again to scroll without a seam.
fn text_page(width: u32, height: u32) -> Result<Vec<u32>> {
    let total = PAGE_HEIGHT + height;
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(total as i32), // Negative: the first row is the top one.
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    // SAFETY: every GDI object is created here, used by this thread only and freed below.
    // The bitmap holds width * total 32-bit pixels, zeroed by Windows, and GdiFlush completes
    // all drawing before they are copied.
    unsafe {
        let dc = CreateCompatibleDC(None);
        let bitmap = match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(bitmap) => bitmap,
            Err(error) => {
                let _ = DeleteDC(dc);
                return Err(error.into());
            }
        };
        let font = CreateFontW(
            LINE_HEIGHT as i32 - 6,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            FIXED_PITCH.0 as u32,
            w!("Consolas"),
        );
        let old_bitmap = SelectObject(dc, bitmap.into());
        let old_font = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        for row in 0..total.div_ceil(LINE_HEIGHT) {
            let line = row % PAGE_LINES;
            let colours = [0x00D4D4D4, 0x00D69C56, 0x007891CE, 0x0055996A];
            SetTextColor(dc, COLORREF(colours[line as usize % colours.len()]));
            let text: Vec<u16> = text_line(line, width / 6).encode_utf16().collect();
            let _ = TextOutW(dc, 8, (row * LINE_HEIGHT) as i32, &text);
        }
        let _ = GdiFlush();
        let pixels =
            std::slice::from_raw_parts(bits.cast::<u32>(), (width * total) as usize).to_vec();
        SelectObject(dc, old_font);
        SelectObject(dc, old_bitmap);
        let _ = DeleteObject(font.into());
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        Ok(pixels)
    }
}

/// Text that looks like source code and differs from line to line.
fn text_line(line: u32, length: u32) -> String {
    const WORDS: [&str; 12] = [
        "let",
        "frame",
        "=",
        "decoder.next(",
        "&mut",
        "queue)",
        "if",
        "latency",
        "<",
        "0x3F",
        "{",
        "return",
    ];
    let mut text = format!("{line:4}  {}", "    ".repeat(line as usize % 4));
    let mut n = line;
    while text.len() < length as usize {
        n = scramble(n);
        text.push_str(WORDS[n as usize % WORDS.len()]);
        text.push(' ');
    }
    text
}

/// A colour gradient with fine noise, which is hard to compress.
fn tile_pixels() -> Vec<u32> {
    (0..TILE * TILE)
        .map(|n| {
            let (x, y) = (n % TILE, n / TILE);
            let noise = scramble(n) % 48;
            let (red, green) = (x * 200 / TILE + noise, y * 200 / TILE + noise);
            (red << 16) | (green << 8) | (200 - red / 2)
        })
        .collect()
}

fn scramble(n: u32) -> u32 {
    let n = (n ^ (n >> 15))
        .wrapping_add(0x9E37_79B9)
        .wrapping_mul(0x85EB_CA6B);
    n ^ (n >> 13)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounce_turns_around_at_the_ends() {
        let positions: Vec<u32> = (0..=8).map(|d| bounce(f64::from(d), 4)).collect();
        assert_eq!(positions, [0, 1, 2, 3, 4, 3, 2, 1, 0]);
        assert_eq!(bounce(12.0, 0), 0);
    }

    /// Opens a window for two seconds: `cargo test -p bench -- --ignored --nocapture`.
    #[test]
    #[ignore = "opens a window"]
    fn animates_at_the_refresh_rate() {
        crate::loopback::prepare_process().unwrap();
        let mut mode = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        let gpu = Gpu::for_display(0).unwrap();
        // SAFETY: the device name is NUL-terminated and the mode is a valid local.
        unsafe {
            let name = gpu.output.GetDesc().unwrap().DeviceName;
            let name = windows::core::PCWSTR(name.as_ptr());
            assert!(EnumDisplaySettingsW(name, ENUM_CURRENT_SETTINGS, &mut mode).as_bool());
        }
        let refresh = f64::from(mode.dmDisplayFrequency);
        let end = clock::now() + 2_000_000_000;
        let drawn = run(0, || (), || clock::now() >= end).unwrap();
        println!("drew {:.1} fps on a {refresh} Hz display", drawn.fps());
        assert!((drawn.fps() / refresh - 1.0).abs() < 0.1);
    }
}
