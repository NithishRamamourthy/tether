//! Plays a raw HEVC (`.h265`) or AV1 (`.ivf`) clip through the real decoder and presenter.
//!
//! Frames "arrive" at the chosen rate, as they would from the network. Every one is decoded, and
//! the newest is shown when the display can take it. Esc quits.

#[path = "play/split.rs"]
mod split;

use media::clock::{self, Ns};
use media::decode::Decoder;
use media::present::{PresentMode, Presenter};
use media::{Codec, DecodedFrame, EncodedFrame, FrameTimes, Gpu, Size};
use std::time::Duration;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

type Error = Box<dyn std::error::Error>;

const USAGE: &str = "usage: play <clip.h265|clip.ivf> <width>x<height> [--fps N] [--vsync] \
                     [--fullscreen] [--wait-gpu]
  --fps N       arrival rate, 60 by default; 0 means as fast as possible
  --wait-gpu    also wait for the GPU to finish each decode, to measure its true cost";

struct Options {
    path: String,
    size: Size,
    fps: u32,
    mode: PresentMode,
    fullscreen: bool,
    wait_gpu: bool,
}

fn options() -> Option<Options> {
    let mut args = std::env::args().skip(1);
    let path = args.next()?;
    let (width, height) = args
        .next()?
        .split_once('x')
        .map(|(w, h)| (w.parse(), h.parse()))?;
    let mut options = Options {
        path,
        size: Size {
            width: width.ok()?,
            height: height.ok()?,
        },
        fps: 60,
        mode: PresentMode::Immediate,
        fullscreen: false,
        wait_gpu: false,
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--fps" => options.fps = args.next()?.parse().ok()?,
            "--vsync" => options.mode = PresentMode::Vsync,
            "--fullscreen" => options.fullscreen = true,
            "--wait-gpu" => options.wait_gpu = true,
            _ => return None,
        }
    }
    Some(options)
}

fn main() -> Result<(), Error> {
    let options = options().ok_or(USAGE)?;
    let file = std::fs::read(&options.path)?;
    let (codec, units) = if file.starts_with(b"DKIF") {
        (Codec::Av1, split::ivf(&file))
    } else {
        (Codec::Hevc, split::hevc(&file))
    };

    let gpu = Gpu::for_display(0)?;
    let hwnd = open_window(options.size, options.fullscreen)?;
    let mut decoder = Decoder::new(&gpu, codec)?;
    let mut presenter = Presenter::new(&gpu, hwnd, options.mode)?;
    println!(
        "{}: {codec:?} {}x{}, {} frames at {} fps, {:?}",
        gpu.name,
        options.size.width,
        options.size.height,
        units.len(),
        options.fps,
        options.mode
    );

    let period: Ns = 1_000_000_000_u64
        .checked_div(options.fps.into())
        .unwrap_or(0);
    let (mut decode, mut finish, mut present, mut total) = (vec![], vec![], vec![], vec![]);
    let mut replaced = 0;
    let mut newest: Option<DecodedFrame> = None;
    let mut next = 0;
    let start = clock::now();
    while pump_messages() && (next < units.len() || newest.is_some()) {
        // Decode everything that has arrived; later frames depend on every earlier one.
        while let Some(unit) = units.get(next) {
            let now = clock::now();
            let arrival = if period == 0 {
                now
            } else {
                start + next as u64 * period
            };
            if arrival > now {
                break;
            }
            let frame = decoder.decode(&EncodedFrame {
                data: unit.data.clone(),
                keyframe: unit.keyframe,
                size: options.size,
                id: next as u64,
                times: FrameTimes {
                    encoded: arrival,
                    ..Default::default()
                },
            })?;
            decode.push(frame.times.decoded - now);
            if options.wait_gpu {
                wait_for_gpu(&gpu, &frame)?;
                finish.push(clock::now() - now);
            }
            replaced += u32::from(newest.replace(frame).is_some());
            next += 1;
            if period == 0 {
                break;
            }
        }

        // Wait for the display or the next arrival, whichever comes first.
        let until_next = match units.get(next) {
            Some(_) if period == 0 => Duration::from_millis(100),
            Some(_) => {
                Duration::from_nanos((start + next as u64 * period).saturating_sub(clock::now()))
            }
            None => Duration::from_millis(100),
        };
        if newest.is_none() {
            std::thread::sleep(until_next);
        } else if presenter.ready(until_next)
            && let Some(frame) = newest.take()
        {
            let before = clock::now();
            let presented = presenter.present(&frame)?;
            // Nothing was shown because the window is hidden.
            let Some(presented) = presented else {
                continue;
            };
            present.push(presented - before);
            total.push(presented - frame.times.encoded);
        }
    }
    let seconds = (clock::now() - start) as f64 / 1e9;

    println!(
        "{} decoded, {} presented, {replaced} replaced by a newer frame, {seconds:.2} s",
        decode.len(),
        present.len()
    );
    report("decode (submit)", decode);
    report("decode (GPU done)", finish);
    report("present", present);
    report("arrival to presented", total);
    Ok(())
}

fn report(name: &str, mut samples: Vec<Ns>) {
    if samples.is_empty() {
        return;
    }
    samples.sort_unstable();
    let at = |percent: usize| samples[(samples.len() - 1) * percent / 100] as f64 / 1e6;
    println!(
        "{name:<21} p50 {:6.2}  p95 {:6.2}  p99 {:6.2}  max {:6.2} ms",
        at(50),
        at(95),
        at(99),
        at(100)
    );
}

/// Copies a corner of the frame to the CPU, which cannot finish before the decode has.
fn wait_for_gpu(gpu: &Gpu, frame: &DecodedFrame) -> Result<(), Error> {
    const SIDE: u32 = 16;
    let corner = D3D11_BOX {
        right: SIDE,
        bottom: SIDE,
        back: 1,
        ..Default::default()
    };
    // SAFETY: the staging texture has the frame's format and holds the copied corner. The
    // mapping is only used to wait, never read.
    unsafe {
        let mut source = D3D11_TEXTURE2D_DESC::default();
        frame.texture.GetDesc(&mut source);
        let desc = D3D11_TEXTURE2D_DESC {
            Width: SIDE,
            Height: SIDE,
            MipLevels: 1,
            ArraySize: 1,
            Format: source.Format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        let mut staging = None;
        gpu.device
            .CreateTexture2D(&desc, None, Some(&mut staging))?;
        let staging = staging.ok_or("no staging texture")?;
        gpu.context.CopySubresourceRegion(
            &staging,
            0,
            0,
            0,
            0,
            &frame.texture,
            frame.array_index,
            Some(&corner),
        );
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        gpu.context
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
        gpu.context.Unmap(&staging, 0);
    }
    Ok(())
}

fn open_window(video: Size, fullscreen: bool) -> Result<HWND, Error> {
    // SAFETY: plain window creation with static strings and a window procedure that lives as
    // long as the process.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: w!("tether-play"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let (style, x, y, width, height) = if fullscreen {
            let (width, height) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
            (WS_POPUP, 0, 0, width, height)
        } else {
            let mut rect = RECT {
                right: video.width as i32,
                bottom: video.height as i32,
                ..Default::default()
            };
            AdjustWindowRect(&mut rect, WS_OVERLAPPEDWINDOW, false)?;
            let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
            (WS_OVERLAPPEDWINDOW, 0, 0, width, height)
        };
        Ok(CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class.lpszClassName,
            w!("Tether play"),
            style | WS_VISIBLE,
            x,
            y,
            width,
            height,
            None,
            None,
            Some(instance),
            None,
        )?)
    }
}

/// Returns false once the window has closed.
fn pump_messages() -> bool {
    let mut message = MSG::default();
    // SAFETY: a valid local; called on the thread that made the window.
    unsafe {
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            if message.message == WM_QUIT {
                return false;
            }
            DispatchMessageW(&message);
        }
    }
    true
}

extern "system" fn on_message(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    const ESCAPE: usize = 0x1b;
    // SAFETY: called by Windows with a valid window.
    unsafe {
        match message {
            // Ends the loop first: the presenter must not outlive its window.
            WM_CLOSE => PostQuitMessage(0),
            WM_KEYDOWN if wparam.0 == ESCAPE => PostQuitMessage(0),
            _ => return DefWindowProcW(hwnd, message, wparam, lparam),
        }
    }
    LRESULT(0)
}
