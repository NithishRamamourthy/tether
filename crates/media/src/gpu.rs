//! The D3D11 device behind each side of the pipeline.

use crate::clock::{self, Ns};
use crate::{MediaError, Result};
use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
use windows::core::{Interface, PCWSTR};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vendor {
    Amd,
    Intel,
    Nvidia,
    Other(u32),
}

/// A D3D11 device on the adapter that drives a given display.
#[derive(Clone)]
pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub output: IDXGIOutput1,
    pub name: String,
    pub vendor: Vendor,
}

/// Names a display, to look up its current mode. That is cheap and needs no GPU device.
#[derive(Clone, Copy)]
pub struct Display([u16; 32]);

impl Display {
    /// By the name that Windows gave it, NUL-terminated.
    pub fn named(name: [u16; 32]) -> Self {
        Self(name)
    }

    /// The name that [`Display::named`] takes.
    pub fn name(&self) -> [u16; 32] {
        self.0
    }

    /// The `index`th attached display, counted across all adapters.
    pub fn find(index: u32) -> Result<Self> {
        Self::of(&find_display(index)?.1)
    }

    fn of(output: &IDXGIOutput1) -> Result<Self> {
        // SAFETY: plain COM call on a live output.
        Ok(Self(unsafe { output.GetDesc() }?.DeviceName))
    }

    fn mode(&self) -> Option<DEVMODEW> {
        let mut mode = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        // SAFETY: a NUL-terminated name that outlives the call, and a structure that states its
        // size.
        let found = unsafe {
            EnumDisplaySettingsW(PCWSTR(self.0.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode)
        };
        // One that is off the desktop can still answer, without a size.
        (found.as_bool() && mode.dmPelsWidth > 0).then_some(mode)
    }

    /// The refresh rate, rounded to whole hertz.
    pub fn refresh_hz(&self) -> u32 {
        // Zero and one stand for the hardware's default.
        match self.mode().map(|m| m.dmDisplayFrequency) {
            Some(hz) if hz > 1 => hz,
            _ => 60,
        }
    }

    /// Whether it shows HDR now.
    pub fn is_hdr(&self) -> bool {
        let output = find_output(|desc| desc.DeviceName == self.0);
        output.is_ok_and(|found| found.is_some_and(|(_, output)| is_hdr(&output)))
    }

    /// Its place on the desktop, in pixels. `None` if it was removed.
    pub fn rect(&self) -> Option<RECT> {
        let mode = self.mode()?;
        // SAFETY: for a display, unlike a printer, Windows fills in this side of the union.
        let at = unsafe { mode.Anonymous1.Anonymous2.dmPosition };
        Some(RECT {
            left: at.x,
            top: at.y,
            right: at.x + mode.dmPelsWidth as i32,
            bottom: at.y + mode.dmPelsHeight as i32,
        })
    }
}

/// Whether the display shows HDR now.
pub fn is_hdr(output: &IDXGIOutput1) -> bool {
    let desc = output.cast::<IDXGIOutput6>().and_then(|output| {
        // SAFETY: plain COM call on a live output.
        unsafe { output.GetDesc1() }
    });
    desc.is_ok_and(|desc| desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020)
}

fn find_display(index: u32) -> Result<(IDXGIAdapter1, IDXGIOutput1)> {
    let mut remaining = index;
    find_output(|_| {
        let found = remaining == 0;
        remaining = remaining.saturating_sub(1);
        found
    })?
    .ok_or(MediaError::NoSuchDisplay(index))
}

/// The first attached display that is `wanted`, and the adapter that renders it.
fn find_output(
    mut wanted: impl FnMut(&DXGI_OUTPUT_DESC) -> bool,
) -> Result<Option<(IDXGIAdapter1, IDXGIOutput1)>> {
    // SAFETY: standard COM creation and enumeration.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut adapter_index = 0;
        while let Ok(adapter) = factory.EnumAdapters1(adapter_index) {
            adapter_index += 1;
            let mut output_index = 0;
            while let Ok(output) = adapter.EnumOutputs(output_index) {
                output_index += 1;
                let desc = output.GetDesc()?;
                if desc.AttachedToDesktop.as_bool() && wanted(&desc) {
                    return Ok(Some((adapter, output.cast()?)));
                }
            }
        }
    }
    Ok(None)
}

/// Keeps other threads off the device context, for several calls that belong together.
pub struct Exclusive(ID3D11Multithread);

impl Exclusive {
    pub fn of(context: &ID3D11DeviceContext) -> Result<Self> {
        let lock: ID3D11Multithread = context.cast()?;
        // SAFETY: a live context whose protection `Gpu::create` has switched on. `drop` leaves.
        unsafe { lock.Enter() };
        Ok(Self(lock))
    }
}

impl Drop for Exclusive {
    fn drop(&mut self) {
        // SAFETY: entered by this thread in `of`; the raw lock makes this type stay on it.
        unsafe { self.0.Leave() };
    }
}

impl Gpu {
    /// Opens the adapter that renders `display`.
    pub fn of(display: &Display) -> Result<Self> {
        let (adapter, output) =
            find_output(|desc| desc.DeviceName == display.0)?.ok_or(MediaError::DisplayGone)?;
        Self::create(&adapter, output)
    }

    /// Opens the adapter owning the `index`th attached display, counted across all adapters.
    pub fn for_display(index: u32) -> Result<Self> {
        let (adapter, output) = find_display(index)?;
        Self::create(&adapter, output)
    }

    pub fn display(&self) -> Result<Display> {
        Display::of(&self.output)
    }

    /// Fails once the driver has restarted. Nothing made with this one works from then on.
    pub fn check(&self) -> Result<()> {
        // SAFETY: a plain call on a live device.
        unsafe { self.device.GetDeviceRemovedReason() }.map_err(Into::into)
    }

    /// Blocks until the GPU has finished everything submitted so far, and returns the time.
    ///
    /// For measurement only: it stops the CPU from preparing the next frame meanwhile.
    pub fn wait_idle(&self) -> Result<Ns> {
        let desc = D3D11_QUERY_DESC {
            Query: D3D11_QUERY_EVENT,
            MiscFlags: 0,
        };
        let mut query = None;
        // SAFETY: a valid descriptor and out-parameter.
        unsafe { self.device.CreateQuery(&desc, Some(&mut query))? };
        let query =
            query.ok_or_else(|| MediaError::Unsupported("D3D11 returned no query".into()))?;
        let mut done = 0i32;
        // SAFETY: the query is live, and an event query writes one 32-bit BOOL.
        unsafe {
            self.context.End(&query);
            self.context.Flush();
            while done == 0 {
                self.context.GetData(
                    &query,
                    Some((&raw mut done).cast()),
                    size_of_val(&done) as u32,
                    0,
                )?;
                std::hint::spin_loop();
            }
        }
        Ok(clock::now())
    }

    fn create(adapter: &IDXGIAdapter1, output: IDXGIOutput1) -> Result<Self> {
        let mut device = None;
        let mut context = None;
        // SAFETY: the adapter is live and the out-parameters are valid locals.
        let desc = unsafe {
            D3D11CreateDevice(
                adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            adapter.GetDesc1()?
        };
        let (Some(device), Some(context)) = (device, context) else {
            return Err(MediaError::Unsupported("D3D11 returned no device".into()));
        };
        // FFmpeg and the vendor encoders touch the context from their own threads.
        // SAFETY: plain COM call on a live context.
        unsafe {
            let _ = context
                .cast::<ID3D11Multithread>()?
                .SetMultithreadProtected(true);
            // Lets our small jobs run ahead of a busy game. Only a hint, so failure is harmless.
            let _ = device.cast::<IDXGIDevice>()?.SetGPUThreadPriority(7);
        }
        let end = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        Ok(Self {
            device,
            context,
            output,
            name: String::from_utf16_lossy(&desc.Description[..end]),
            vendor: match desc.VendorId {
                0x1002 => Vendor::Amd,
                0x8086 => Vendor::Intel,
                0x10de => Vendor::Nvidia,
                id => Vendor::Other(id),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_the_primary_display() {
        let gpu = Gpu::for_display(0).unwrap();
        assert!(!gpu.name.is_empty());
        let display = gpu.display().unwrap();
        assert!((24..=1000).contains(&display.refresh_hz()));
        let rect = display.rect().unwrap();
        // SAFETY: plain COM call on a live output.
        let size = unsafe { gpu.output.GetDesc() }.unwrap().DesktopCoordinates;
        assert!(rect.right - rect.left >= size.right - size.left);
    }

    #[test]
    fn waits_for_the_gpu() {
        let before = clock::now();
        assert!(Gpu::for_display(0).unwrap().wait_idle().unwrap() >= before);
    }

    #[test]
    fn missing_display_is_an_error() {
        assert!(matches!(
            Gpu::for_display(999),
            Err(MediaError::NoSuchDisplay(999))
        ));
    }
}
