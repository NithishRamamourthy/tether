//! A finished picture that is drawn over the video.

use crate::present::created;
use crate::{Gpu, MediaError, Result, Size};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// Lives on the GPU. Making one takes a while and may happen on any thread, so that the thread
/// that shows the video only has to draw it.
#[derive(Clone)]
pub struct Overlay {
    pub(crate) view: ID3D11ShaderResourceView,
    /// The left and top edge in the window, in pixels.
    pub(crate) at: (u32, u32),
    pub(crate) size: Size,
}

impl Overlay {
    /// `pixels` are BGRA, row by row, with colors already multiplied by their opacity. `gpu`
    /// must be the presenter's.
    pub fn new(gpu: &Gpu, pixels: &[u8], size: Size, at: (u32, u32)) -> Result<Self> {
        let bytes = u64::from(size.width) * u64::from(size.height) * 4;
        if bytes == 0 || pixels.len() as u64 != bytes {
            return Err(MediaError::Unsupported("overlay of the wrong size".into()));
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.width,
            Height: size.height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: pixels.as_ptr().cast(),
            SysMemPitch: size.width * 4,
            SysMemSlicePitch: 0,
        };
        let (mut texture, mut view) = (None, None);
        // SAFETY: the pixels cover the whole texture at this pitch, as checked above.
        unsafe {
            gpu.device
                .CreateTexture2D(&desc, Some(&data), Some(&mut texture))?;
            gpu.device
                .CreateShaderResourceView(&created(texture)?, None, Some(&mut view))?;
        }
        Ok(Self {
            view: created(view)?,
            at,
            size,
        })
    }
}
