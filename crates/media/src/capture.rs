//! Desktop Duplication capture.

use crate::rotate::Rotator;
use crate::{CapturedFrame, FrameTimes, Gpu, MediaError, Result, Size, clock, gpu};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::Interface;

/// Pause between attempts to reopen a display that is briefly unavailable.
const REOPEN_INTERVAL: Duration = Duration::from_millis(20);

pub enum CaptureEvent {
    Frame(CapturedFrame),
    /// Nothing on screen changed within the timeout.
    Idle,
    /// The display mode changed. Later frames have this size, so recreate the encoder.
    Resized(Size),
}

pub struct Capturer {
    gpu: Gpu,
    display: DisplayId,
    /// `None` after Windows revoked access, until the display can be reopened.
    duplication: Option<IDXGIOutputDuplication>,
    /// Holds the newest image, also for those who still have an older frame. The graphics driver
    /// runs their commands in order, so they never see half of one. A texture for each frame was
    /// 1 ms slower.
    texture: ID3D11Texture2D,
    /// `None` unless the display is rotated.
    rotator: Option<Rotator>,
    /// Of the upright image.
    size: Size,
    refresh_hz: u32,
    /// Whether HDR is wanted, for when the display has it.
    wants_hdr: bool,
    hdr: bool,
    next_id: u64,
}

/// Finds the same display again after a mode change makes the `IDXGIOutput` stale.
struct DisplayId {
    adapter: LUID,
    device_name: [u16; 32],
}

struct Opened {
    duplication: IDXGIOutputDuplication,
    rotator: Option<Rotator>,
    size: Size,
    refresh_hz: u32,
    hdr: bool,
}

enum Acquired {
    Frame(CapturedFrame),
    PointerOnly,
    TimedOut,
    AccessLost,
}

impl Capturer {
    /// Captures the display that `gpu` was opened for.
    ///
    /// Windows allows one duplication of a display per process, so a second `Capturer` for the
    /// same display fails until the first is dropped.
    pub fn new(gpu: &Gpu) -> Result<Self> {
        let display = DisplayId::of(&gpu.output)?;
        let opened = open(&gpu.device, &gpu.output, false)?;
        Ok(Self {
            texture: create_texture(&gpu.device, opened.size, false)?,
            gpu: gpu.clone(),
            display,
            duplication: Some(opened.duplication),
            rotator: opened.rotator,
            size: opened.size,
            refresh_hz: opened.refresh_hz,
            wants_hdr: false,
            hdr: false,
            next_id: 0,
        })
    }

    pub fn size(&self) -> Size {
        self.size
    }

    /// The display's refresh rate, rounded to whole hertz.
    pub fn refresh_hz(&self) -> u32 {
        self.refresh_hz
    }

    /// Whether HDR frames are welcome. If that makes a difference, `Resized` comes next.
    pub fn want_hdr(&mut self, wants: bool) {
        if self.wants_hdr != wants {
            self.wants_hdr = wants;
            // A display that shows HDR later revokes access, and is then opened again anyway.
            if self.hdr || self.display.find().is_ok_and(|output| gpu::is_hdr(&output)) {
                self.duplication = None;
            }
        }
    }

    /// Whether Windows denies access now, as while it is locked or asks for permission.
    pub fn is_shut_out(&self) -> bool {
        self.duplication.is_none()
    }

    /// Waits up to `timeout` for the desktop to change.
    ///
    /// Starting a capture makes Windows compose the desktop once, so the first frame arrives even
    /// if nothing moves. That took 5 to 28 ms on the Iris Xe laptop; a shorter timeout can return
    /// `Idle` first.
    ///
    /// While Windows denies access (lock screen, UAC prompt, mode switch) this keeps trying to
    /// reopen the display and reports `Idle`. A lost GPU is an error.
    pub fn next_frame(&mut self, timeout: Duration) -> Result<CaptureEvent> {
        let start = Instant::now();
        loop {
            if self.duplication.is_none() {
                match self.reopen() {
                    Ok(Some(size)) => return Ok(CaptureEvent::Resized(size)),
                    Ok(None) => {}
                    Err(MediaError::Windows(e)) if !is_device_lost(&e) => {
                        let left = timeout.saturating_sub(start.elapsed());
                        if left.is_zero() {
                            return Ok(CaptureEvent::Idle);
                        }
                        std::thread::sleep(left.min(REOPEN_INTERVAL));
                        continue;
                    }
                    Err(e) => return Err(e),
                }
            }
            match self.acquire(timeout.saturating_sub(start.elapsed()))? {
                Acquired::Frame(frame) => return Ok(CaptureEvent::Frame(frame)),
                Acquired::TimedOut => return Ok(CaptureEvent::Idle),
                Acquired::AccessLost => self.duplication = None,
                Acquired::PointerOnly => {}
            }
            if start.elapsed() >= timeout {
                return Ok(CaptureEvent::Idle);
            }
        }
    }

    /// Duplicates the display again. Returns the new size if it changed.
    fn reopen(&mut self) -> Result<Option<Size>> {
        let opened = open(&self.gpu.device, &self.display.find()?, self.wants_hdr)?;
        let resized = (opened.size, opened.hdr) != (self.size, self.hdr);
        if resized {
            self.texture = create_texture(&self.gpu.device, opened.size, opened.hdr)?;
            self.size = opened.size;
            self.hdr = opened.hdr;
        }
        self.rotator = opened.rotator;
        if opened.refresh_hz != self.refresh_hz {
            // The pace of everything that follows depends on it, so all of it begins again.
            return Err(MediaError::OtherRefresh);
        }
        self.duplication = Some(opened.duplication);
        Ok(resized.then_some(self.size))
    }

    fn acquire(&mut self, timeout: Duration) -> Result<Acquired> {
        let Some(duplication) = &self.duplication else {
            return Ok(Acquired::AccessLost);
        };
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        // SAFETY: the duplication is live and both out-parameters are valid locals.
        let acquired =
            unsafe { duplication.AcquireNextFrame(whole_ms(timeout), &mut info, &mut resource) };
        match acquired {
            Ok(()) => {}
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(Acquired::TimedOut),
            Err(e) if is_device_lost(&e) => return Err(e.into()),
            // Normally DXGI_ERROR_ACCESS_LOST. Reopening is the remedy for the rest too.
            Err(_) => return Ok(Acquired::AccessLost),
        }

        // Zero means that only the pointer changed. The first result after opening is usually one
        // of these; the desktop image follows it.
        let copied = match resource {
            Some(image) if info.LastPresentTime != 0 => self.copy(&image).map(Some),
            _ => Ok(None),
        };
        // SAFETY: the frame acquired above has not been released yet.
        let released = unsafe { duplication.ReleaseFrame() };
        if released.is_err() {
            // Our copy is unaffected. The next call reopens the display, or reports a lost GPU.
            self.duplication = None;
        }

        let Some(captured) = copied? else {
            return Ok(Acquired::PointerOnly);
        };
        let id = self.next_id;
        self.next_id += 1;
        Ok(Acquired::Frame(CapturedFrame {
            texture: self.texture.clone(),
            size: self.size,
            hdr: self.hdr,
            id,
            times: FrameTimes {
                composed: clock::from_qpc(info.LastPresentTime),
                captured,
                ..Default::default()
            },
        }))
    }

    /// Copies the desktop image into our texture and returns when the copy was submitted.
    ///
    /// The GPU may still be working at that time. Later commands on the same context run after
    /// the copy, so users of the texture need no extra wait.
    fn copy(&self, image: &IDXGIResource) -> Result<clock::Ns> {
        let source: ID3D11Texture2D = image.cast()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: the texture is live and the out-parameter is a valid local.
        unsafe { source.GetDesc(&mut desc) };
        let expected = match &self.rotator {
            Some(rotator) => rotator.turned(self.size),
            None => self.size,
        };
        // `CopyResource` fails silently on a mismatch, so check first.
        if desc.Format != pixel_format(self.hdr)
            || (desc.Width, desc.Height) != (expected.width, expected.height)
        {
            return Err(MediaError::Unsupported(format!(
                "desktop image is {}x{} format {}, expected {}x{} format {}",
                desc.Width,
                desc.Height,
                desc.Format.0,
                expected.width,
                expected.height,
                pixel_format(self.hdr).0,
            )));
        }
        if let Some(rotator) = &self.rotator {
            rotator.draw(&self.gpu, &source, &self.texture, self.size)?;
        }
        // SAFETY: both textures belong to this device and, if one is copied to the other, have
        // the same size and format.
        unsafe {
            if self.rotator.is_none() {
                self.gpu.context.CopyResource(&self.texture, &source);
            }
            // Start the copy now instead of when the driver's command buffer next fills.
            self.gpu.context.Flush();
        }
        Ok(clock::now())
    }
}

impl DisplayId {
    fn of(output: &IDXGIOutput1) -> Result<Self> {
        // SAFETY: plain COM calls on a live output.
        unsafe {
            let adapter: IDXGIAdapter = output.GetParent()?;
            Ok(Self {
                adapter: adapter.GetDesc()?.AdapterLuid,
                device_name: output.GetDesc()?.DeviceName,
            })
        }
    }

    fn find(&self) -> Result<IDXGIOutput1> {
        // A factory lists displays as they were when it was created, so make a new one.
        // SAFETY: standard COM creation and calls on live objects.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory1()?;
            let adapter: IDXGIAdapter = factory.EnumAdapterByLuid(self.adapter)?;
            let mut index = 0;
            loop {
                // Ends with DXGI_ERROR_NOT_FOUND if the display is not there.
                let output = adapter.EnumOutputs(index)?;
                if output.GetDesc()?.DeviceName == self.device_name {
                    return Ok(output.cast()?);
                }
                index += 1;
            }
        }
    }
}

fn open(device: &ID3D11Device, output: &IDXGIOutput1, wants_hdr: bool) -> Result<Opened> {
    // `DuplicateOutput` converts HDR desktops to BGRA8; `DuplicateOutput1` does not.
    // SAFETY: the device and output are live COM objects.
    let with_hdr = (wants_hdr && gpu::is_hdr(output))
        .then(|| unsafe {
            let output: IDXGIOutput5 = output.cast()?;
            output.DuplicateOutput1(device, 0, &[pixel_format(true)])
        })
        .and_then(windows::core::Result::ok);
    let hdr = with_hdr.is_some();
    let duplication = match with_hdr {
        Some(duplication) => duplication,
        // SAFETY: as above.
        None => unsafe { output.DuplicateOutput(device)? },
    };
    // SAFETY: plain COM call on a live duplication.
    let desc = unsafe { duplication.GetDesc() };
    // Windows hands over the image before rotating it, so it would arrive sideways.
    let rotator = Rotator::new(device, desc.Rotation)?;
    let size = if rotator.is_some() {
        // The desktop's own measure leaves no doubt about which side is which.
        // SAFETY: plain COM call on a live output.
        let area = unsafe { output.GetDesc()? }.DesktopCoordinates;
        Size {
            width: (area.right - area.left).unsigned_abs(),
            height: (area.bottom - area.top).unsigned_abs(),
        }
    } else {
        Size {
            width: desc.ModeDesc.Width,
            height: desc.ModeDesc.Height,
        }
    };
    Ok(Opened {
        duplication,
        rotator,
        size,
        refresh_hz: rounded_hz(desc.ModeDesc.RefreshRate),
        hdr,
    })
}

fn pixel_format(hdr: bool) -> DXGI_FORMAT {
    if hdr {
        DXGI_FORMAT_R16G16B16A16_FLOAT
    } else {
        DXGI_FORMAT_B8G8R8A8_UNORM
    }
}

pub(crate) fn create_texture(
    device: &ID3D11Device,
    size: Size,
    hdr: bool,
) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size.width,
        Height: size.height,
        MipLevels: 1,
        ArraySize: 1,
        Format: pixel_format(hdr),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        // Shader input for the encoder's colour conversion. Some drivers also require
        // render-target binding before the D3D11 video processor accepts a texture.
        BindFlags: (D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET).0 as u32,
        ..Default::default()
    };
    let mut texture = None;
    // SAFETY: the description and out-parameter are valid locals.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture))? };
    texture.ok_or_else(|| MediaError::Unsupported("D3D11 returned no texture".into()))
}

/// Errors that reopening the display cannot fix, because the device itself is gone.
fn is_device_lost(error: &windows::core::Error) -> bool {
    [
        DXGI_ERROR_DEVICE_REMOVED,
        DXGI_ERROR_DEVICE_RESET,
        DXGI_ERROR_DEVICE_HUNG,
    ]
    .contains(&error.code())
}

/// Rounds up, so a wait under a millisecond does not become a busy loop. Never returns
/// `u32::MAX`, which means "wait forever".
pub(crate) fn whole_ms(timeout: Duration) -> u32 {
    let ms = timeout.as_nanos().div_ceil(1_000_000);
    ms.min(u128::from(u32::MAX - 1)) as u32
}

/// Some virtual displays report no rate; Windows treats those as 60 Hz.
fn rounded_hz(rate: DXGI_RATIONAL) -> u32 {
    let (numerator, denominator) = (u64::from(rate.Numerator), u64::from(rate.Denominator));
    if numerator == 0 || denominator == 0 {
        return 60;
    }
    ((numerator + denominator / 2) / denominator).max(1) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard, PoisonError};

    /// Windows allows one duplication of a display per process, so hardware tests take turns.
    fn capturer() -> (MutexGuard<'static, ()>, Capturer) {
        static DISPLAY: Mutex<()> = Mutex::new(());
        let guard = DISPLAY.lock().unwrap_or_else(PoisonError::into_inner);
        let capturer = Capturer::new(&Gpu::for_display(0).unwrap()).unwrap();
        (guard, capturer)
    }

    fn expect_frame(capturer: &mut Capturer) -> CapturedFrame {
        match capturer.next_frame(Duration::from_secs(2)).unwrap() {
            CaptureEvent::Frame(frame) => frame,
            CaptureEvent::Idle => panic!("no frame within the timeout"),
            CaptureEvent::Resized(size) => panic!("unexpected resize to {size:?}"),
        }
    }

    #[test]
    fn refresh_rates_round_to_the_nearest_hertz() {
        let hz = |n, d| {
            rounded_hz(DXGI_RATIONAL {
                Numerator: n,
                Denominator: d,
            })
        };
        assert_eq!(hz(60_000, 1_001), 60);
        assert_eq!(hz(89_999, 1_000), 90);
        assert_eq!(hz(279_957, 1_000), 280);
        assert_eq!(hz(4_294_967_295, 4_294_967_295), 1);
        assert_eq!(hz(0, 0), 60);
    }

    #[test]
    fn timeouts_round_up_and_never_mean_forever() {
        assert_eq!(whole_ms(Duration::ZERO), 0);
        assert_eq!(whole_ms(Duration::from_nanos(1)), 1);
        assert_eq!(whole_ms(Duration::from_millis(16)), 16);
        assert_eq!(whole_ms(Duration::from_micros(16_100)), 17);
        assert_eq!(whole_ms(Duration::MAX), u32::MAX - 1);
    }

    #[test]
    fn first_call_returns_a_timestamped_frame() {
        let (_guard, mut capturer) = capturer();
        let frame = expect_frame(&mut capturer);
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: the texture is live and the out-parameter is a valid local.
        unsafe { frame.texture.GetDesc(&mut desc) };
        assert_eq!(frame.size, capturer.size());
        assert_eq!(
            (desc.Width, desc.Height),
            (frame.size.width, frame.size.height)
        );
        assert_eq!(desc.Format, DXGI_FORMAT_B8G8R8A8_UNORM);
        assert!(frame.times.composed > 0);
        assert!(frame.times.captured <= clock::now());
        assert!(capturer.refresh_hz() > 0);
    }

    #[test]
    fn texture_can_be_a_shader_input() {
        let (_guard, mut capturer) = capturer();
        let frame = expect_frame(&mut capturer);
        let mut view = None;
        // SAFETY: the texture belongs to this device and the out-parameter is a valid local.
        unsafe {
            capturer
                .gpu
                .device
                .CreateShaderResourceView(&frame.texture, None, Some(&mut view))
                .unwrap();
        }
        assert!(view.is_some());
    }

    #[test]
    fn frame_ids_increase() {
        let (_guard, mut capturer) = capturer();
        let first = expect_frame(&mut capturer).id;
        capturer.duplication = None;
        assert_eq!(expect_frame(&mut capturer).id, first + 1);
    }

    #[test]
    fn calls_return_within_the_timeout() {
        let (_guard, mut capturer) = capturer();
        for timeout in [0, 5, 50].map(Duration::from_millis) {
            let start = Instant::now();
            capturer.next_frame(timeout).unwrap();
            // Generous, because other tests load the CPU and GPU. This is about not hanging.
            let limit = timeout + Duration::from_secs(1);
            assert!(
                start.elapsed() < limit,
                "{:?} for {timeout:?}",
                start.elapsed()
            );
        }
    }

    #[test]
    fn a_size_change_is_reported_once() {
        let (_guard, mut capturer) = capturer();
        let real = capturer.size();
        // Pretend the display had another mode when Windows revoked access.
        capturer.size = Size {
            width: 640,
            height: 480,
        };
        capturer.duplication = None;
        match capturer.next_frame(Duration::from_secs(2)).unwrap() {
            CaptureEvent::Resized(size) => assert_eq!(size, real),
            _ => panic!("expected a resize"),
        }
        assert_eq!(expect_frame(&mut capturer).size, real);
    }

    #[test]
    fn a_missing_display_is_idle_until_it_returns() {
        let (_guard, mut capturer) = capturer();
        let name = std::mem::take(&mut capturer.display.device_name);
        capturer.duplication = None;
        let start = Instant::now();
        let event = capturer.next_frame(Duration::from_millis(60)).unwrap();
        assert!(matches!(event, CaptureEvent::Idle));
        assert!(start.elapsed() >= Duration::from_millis(60));

        capturer.display.device_name = name;
        expect_frame(&mut capturer);
    }
}
