//! The D3D11 device behind each side of the pipeline.

use crate::clock::{self, Ns};
use crate::{MediaError, Result};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
use windows::core::{Interface, PCWSTR};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vendor {
    Amd,
    Intel,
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

impl Gpu {
    /// Opens the adapter owning the `index`th attached display, counted across all adapters.
    pub fn for_display(index: u32) -> Result<Self> {
        // SAFETY: standard COM creation; every out-parameter is a valid local.
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            let mut remaining = index;
            let mut adapter_index = 0;
            while let Ok(adapter) = factory.EnumAdapters1(adapter_index) {
                adapter_index += 1;
                let mut output_index = 0;
                while let Ok(output) = adapter.EnumOutputs(output_index) {
                    output_index += 1;
                    if !output.GetDesc()?.AttachedToDesktop.as_bool() {
                        continue;
                    }
                    if remaining == 0 {
                        return Self::create(&adapter, output.cast()?);
                    }
                    remaining -= 1;
                }
            }
        }
        Err(MediaError::NoSuchDisplay(index))
    }

    /// The display's current refresh rate, rounded to whole hertz.
    pub fn refresh_hz(&self) -> Result<u32> {
        let mut mode = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        // SAFETY: a live output, a NUL-terminated name that outlives the call, and a structure
        // that states its size.
        let known = unsafe {
            let name = self.output.GetDesc()?.DeviceName;
            EnumDisplaySettingsW(PCWSTR(name.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode)
        };
        // Zero and one stand for the hardware's default.
        Ok(match mode.dmDisplayFrequency {
            hz if known.as_bool() && hz > 1 => hz,
            _ => 60,
        })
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
        assert!((24..=1000).contains(&gpu.refresh_hz().unwrap()));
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
