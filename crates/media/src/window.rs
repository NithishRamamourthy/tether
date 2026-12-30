//! Captures one window with Windows.Graphics.Capture, also while others cover it.
//!
//! The picture is the window as it is seen, without the invisible frame around it. That is also
//! what [`Window::rect`] gives, so that positions in the picture can be turned into those on the desktop.
//! Menus and tooltips are windows of their own, and are not in it.

use crate::capture::{create_texture, whole_ms};
use crate::{CapturedFrame, Display, FrameTimes, Gpu, MediaError, Result, Size, clock};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct3D11::{D3D11_BOX, ID3D11Texture2D};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW, MonitorFromWindow,
};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOTOWNER, GetAncestor, GetClassNameW, GetForegroundWindow, IsWindow,
    SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
};
use windows::core::Interface;

const FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;
/// One that we copy from and one that Windows draws.
const BUFFERS: i32 = 2;
/// A window that keeps its size for this long is not being dragged.
const SETTLED: Duration = Duration::from_millis(80);

/// The number of a window, which Windows gives. It is used again once the window is gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Window(pub u64);

impl Window {
    /// The one that the user works in, or the one that its dialog belongs to. `None` if that is the
    /// desktop or the taskbar.
    pub fn in_front() -> Option<Self> {
        let mut name = [0; 32];
        // SAFETY: plain calls, and a buffer that states its size. Windows checks the handles.
        let (window, len) = unsafe {
            let window = GetAncestor(GetForegroundWindow(), GA_ROOTOWNER);
            (window, GetClassNameW(window, &mut name))
        };
        let name = String::from_utf16_lossy(&name[..len.max(0) as usize]);
        let shell = [
            "Progman",
            "WorkerW",
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
        ];
        (!window.is_invalid() && !shell.contains(&name.as_str())).then_some(Self(window.0 as u64))
    }

    pub fn handle(self) -> HWND {
        HWND(self.0 as usize as *mut _)
    }

    pub fn exists(self) -> bool {
        // SAFETY: any value may be asked about.
        unsafe { IsWindow(Some(self.handle())) }.as_bool()
    }

    /// Leaves a window of this program out of everything that records or shares the screen, or
    /// takes it in again. The person in front of the screen sees no difference.
    pub fn hide_from_capture(self, hide: bool) -> Result<()> {
        let how = if hide {
            WDA_EXCLUDEFROMCAPTURE
        } else {
            WDA_NONE
        };
        // SAFETY: Windows checks the handle, and refuses windows of other programs.
        unsafe { SetWindowDisplayAffinity(self.handle(), how) }?;
        Ok(())
    }

    /// Where it is on the desktop, as it is seen.
    pub fn rect(self) -> Option<RECT> {
        let mut rect = RECT::default();
        // SAFETY: a buffer of the stated size. Windows checks the handle.
        unsafe {
            DwmGetWindowAttribute(
                self.handle(),
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&raw mut rect).cast(),
                size_of::<RECT>() as u32,
            )
        }
        .ok()?;
        (rect.right > rect.left && rect.bottom > rect.top).then_some(rect)
    }

    /// The display that shows most of it.
    pub fn display(self) -> Option<Display> {
        let mut info = MONITORINFOEXW {
            monitorInfo: MONITORINFO {
                cbSize: size_of::<MONITORINFOEXW>() as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: a structure that states its size. Windows checks the handles.
        unsafe {
            let monitor = MonitorFromWindow(self.handle(), MONITOR_DEFAULTTONEAREST);
            GetMonitorInfoW(monitor, (&raw mut info).cast())
        }
        .as_bool()
        .then(|| Display::named(info.szDevice))
    }
}

/// Says that there is a new picture. Windows calls it on a thread of its own.
#[derive(Default)]
struct News {
    is_new: Mutex<bool>,
    changed: Condvar,
}

impl News {
    fn tell(&self) {
        *self.is_new.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.changed.notify_all();
    }

    /// Returns whether there is something new.
    fn wait(&self, timeout: Duration) -> bool {
        let is_new = self.is_new.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut is_new, _) = self
            .changed
            .wait_timeout_while(is_new, timeout, |is_new| !*is_new)
            .unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut is_new)
    }
}

pub struct WindowCapturer {
    gpu: Gpu,
    window: Window,
    device: IDirect3DDevice,
    item: GraphicsCaptureItem,
    running: Running,
    news: Arc<News>,
    /// The size that the window has now, and since when. Whoever drags its edge changes it many
    /// times a second, and each time needs another encoder.
    changing: Option<(Size, Instant)>,
    /// Holds the newest image, as in [`crate::capture::Capturer`].
    texture: ID3D11Texture2D,
    size: Size,
    refresh_hz: u32,
    next_id: u64,
}

// SAFETY: the pool and the session are agile objects, as all of Windows.Graphics.Capture, and the
// pool was made to be used from any thread. The rest is as in `Capturer`.
unsafe impl Send for WindowCapturer {}

impl WindowCapturer {
    /// `gpu` should be the one of the window's display.
    pub fn new(gpu: &Gpu, window: Window) -> Result<Self> {
        if !window.exists() {
            return Err(MediaError::WindowGone);
        }
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        // SAFETY: Windows checks the handle.
        let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(window.handle()) }?;
        let dxgi: IDXGIDevice = gpu.device.cast()?;
        // SAFETY: a live device.
        let device: IDirect3DDevice =
            unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }?.cast()?;
        let size = whole(item.Size()?);
        let news = Arc::new(News::default());
        let running = Running::start(&item, &device, size, &news)?;
        Ok(Self {
            texture: create_texture(&gpu.device, size, false)?,
            gpu: gpu.clone(),
            window,
            device,
            item,
            running,
            news,
            changing: None,
            size,
            refresh_hz: window.display().map_or(60, |d| d.refresh_hz()).max(1),
            next_id: 0,
        })
    }

    pub fn size(&self) -> Size {
        self.size
    }

    /// Of the display that showed it at the start.
    pub fn refresh_hz(&self) -> u32 {
        self.refresh_hz
    }

    /// Waits up to `timeout` for the window to draw something new. While it is minimized, it
    /// does not. Once it is closed, this is an error.
    pub fn next_frame(&mut self, timeout: Duration) -> Result<crate::capture::CaptureEvent> {
        use crate::capture::CaptureEvent;
        let start = Instant::now();
        loop {
            // Windows tells nobody when a window is closed, unless he has a message loop.
            if !self.window.exists() {
                return Err(MediaError::WindowGone);
            }
            if let Some((size, since)) = self.changing
                && since.elapsed() >= SETTLED
            {
                // A pool of another size gets no picture before the window draws again, but a new
                // capture begins with one.
                self.changing = None;
                self.running = Running::start(&self.item, &self.device, size, &self.news)?;
                self.texture = create_texture(&self.gpu.device, size, false)?;
                self.size = size;
                return Ok(CaptureEvent::Resized(size));
            }
            let mut left = timeout.saturating_sub(start.elapsed());
            if let Some((_, since)) = self.changing {
                left = left.min(SETTLED.saturating_sub(since.elapsed()));
            }
            if !self.news.wait(Duration::from_millis(whole_ms(left).into())) {
                if self.changing.is_some() && start.elapsed() < timeout {
                    continue;
                }
                return Ok(CaptureEvent::Idle);
            }
            // Only the newest one.
            let mut newest = None;
            while let Ok(frame) = self.running.pool.TryGetNextFrame() {
                newest = Some(frame);
            }
            let Some(frame) = newest else {
                continue;
            };
            let size = whole(frame.ContentSize()?);
            if size != self.size {
                if self.changing.is_none_or(|(known, _)| known != size) {
                    self.changing = Some((size, Instant::now()));
                }
                continue;
            }
            self.changing = None;
            let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
            // SAFETY: the surface of a frame is a texture of our device.
            let source: ID3D11Texture2D = unsafe { access.GetInterface() }?;
            let area = D3D11_BOX {
                right: size.width,
                bottom: size.height,
                back: 1,
                ..Default::default()
            };
            // SAFETY: both textures belong to this device and are at least this large: the pool
            // has the size of the content since it was opened.
            unsafe {
                self.gpu.context.CopySubresourceRegion(
                    &self.texture,
                    0,
                    0,
                    0,
                    0,
                    &source,
                    0,
                    Some(&area),
                );
                self.gpu.context.Flush();
            }
            // In units of 100 ns, on the clock of all other times.
            let composed = frame.SystemRelativeTime()?.duration.max(0) as u64 * 100;
            let id = self.next_id;
            self.next_id += 1;
            return Ok(CaptureEvent::Frame(CapturedFrame {
                hdr: false,
                texture: self.texture.clone(),
                size,
                id,
                times: FrameTimes {
                    composed,
                    captured: clock::now(),
                    ..Default::default()
                },
            }));
        }
    }
}

/// A capture that is going on.
struct Running {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
}

impl Running {
    fn start(
        item: &GraphicsCaptureItem,
        device: &IDirect3DDevice,
        size: Size,
        news: &Arc<News>,
    ) -> Result<Self> {
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            device,
            FORMAT,
            BUFFERS,
            SizeInt32 {
                Width: size.width as i32,
                Height: size.height as i32,
            },
        )?;
        let news = news.clone();
        pool.FrameArrived(&TypedEventHandler::new(move |_, _| {
            news.tell();
            Ok(())
        }))?;
        let session = pool.CreateCaptureSession(item)?;
        let running = Self { pool, session };
        // The viewer draws the pointer itself.
        running.session.SetIsCursorCaptureEnabled(false)?;
        // Older versions of Windows 10 insist on the yellow border.
        let _ = running.session.SetIsBorderRequired(false);
        running.session.StartCapture()?;
        Ok(running)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// A window that is only a title bar still needs a picture.
fn whole(size: SizeInt32) -> Size {
    Size {
        width: size.Width.max(1) as u32,
        height: size.Height.max(1) as u32,
    }
}

#[cfg(test)]
mod tests;
