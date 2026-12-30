//! Brings pictures from the GPU into ordinary memory, for programs that cannot take them there.

use crate::{DecodedFrame, Gpu, Result, Size};
use windows::Win32::Graphics::Direct3D11::*;

pub struct Readback {
    gpu: Gpu,
    staging: Option<(Size, ID3D11Texture2D)>,
}

impl Readback {
    pub fn new(gpu: &Gpu) -> Self {
        Self {
            gpu: gpu.clone(),
            staging: None,
        }
    }

    /// The visible part without gaps between the lines: first the brightness, then the colours.
    /// An odd last line or column is left out. Waits until the GPU is done.
    pub fn nv12(&mut self, frame: &DecodedFrame) -> Result<(Size, Vec<u8>)> {
        let size = Size {
            width: frame.size.width & !1,
            height: frame.size.height & !1,
        };
        let staging = self.staging(frame, size)?;
        let context = &self.gpu.context;
        let (width, height) = (size.width as usize, size.height as usize);
        let mut out = Vec::with_capacity(width * height * 3 / 2);
        let corner = D3D11_BOX {
            right: size.width,
            bottom: size.height,
            back: 1,
            ..Default::default()
        };
        // SAFETY: live objects on one device. While it is mapped, the texture has one and a half
        // times `height` lines, `RowPitch` bytes apart, each with at least `width` bytes.
        unsafe {
            let from = &frame.texture;
            let index = frame.array_index;
            context.CopySubresourceRegion(&staging, 0, 0, 0, 0, from, index, Some(&corner));
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let start = map.pData.cast::<u8>().cast_const();
            for line in 0..height * 3 / 2 {
                let line = start.add(line * map.RowPitch as usize);
                out.extend_from_slice(std::slice::from_raw_parts(line, width));
            }
            context.Unmap(&staging, 0);
        }
        Ok((size, out))
    }

    fn staging(&mut self, frame: &DecodedFrame, size: Size) -> Result<ID3D11Texture2D> {
        if let Some((has, texture)) = &self.staging
            && *has == size
        {
            return Ok(texture.clone());
        }
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        let mut staging = None;
        // SAFETY: a live texture and device, and valid locals.
        unsafe {
            frame.texture.GetDesc(&mut desc);
            desc.Width = size.width;
            desc.Height = size.height;
            desc.ArraySize = 1;
            desc.MipLevels = 1;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            desc.MiscFlags = 0;
            self.gpu
                .device
                .CreateTexture2D(&desc, None, Some(&mut staging))?;
        }
        let staging = staging
            .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_UNEXPECTED))?;
        self.staging = Some((size, staging.clone()));
        Ok(staging)
    }
}
