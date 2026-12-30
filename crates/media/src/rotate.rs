//! Turns the image of a rotated display upright.
//!
//! Windows hands the image over as the panel shows it, before turning it. Displays that are not
//! rotated never come here.

use crate::encode::{compile, created};
use crate::gpu::Exclusive;
use crate::{Gpu, Result, Size};
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::s;

const SHADER: &str = include_str!("rotate.hlsl");

pub struct Rotator {
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    /// A quarter turn swaps width and height.
    sideways: bool,
}

impl Rotator {
    /// Returns `None` if the display is not rotated.
    pub fn new(device: &ID3D11Device, rotation: DXGI_MODE_ROTATION) -> Result<Option<Self>> {
        let entry = match rotation {
            DXGI_MODE_ROTATION_ROTATE90 => s!("turn90"),
            DXGI_MODE_ROTATION_ROTATE180 => s!("turn180"),
            DXGI_MODE_ROTATION_ROTATE270 => s!("turn270"),
            _ => return Ok(None),
        };
        let (mut vertex, mut pixel) = (None, None);
        let vertex_code = compile(SHADER, s!("vertex"), s!("vs_5_0"))?;
        let pixel_code = compile(SHADER, entry, s!("ps_5_0"))?;
        // SAFETY: compiled shaders of the matching kinds, and valid out-parameters.
        unsafe {
            device.CreateVertexShader(&vertex_code, None, Some(&mut vertex))?;
            device.CreatePixelShader(&pixel_code, None, Some(&mut pixel))?;
        }
        Ok(Some(Self {
            vertex: created(vertex)?,
            pixel: created(pixel)?,
            sideways: rotation != DXGI_MODE_ROTATION_ROTATE180,
        }))
    }

    /// The size before turning, for an upright size, and the other way round.
    pub fn turned(&self, size: Size) -> Size {
        if self.sideways {
            Size {
                width: size.height,
                height: size.width,
            }
        } else {
            size
        }
    }

    /// Draws `source` upright into `target`, whose size is `size`.
    pub fn draw(
        &self,
        gpu: &Gpu,
        source: &ID3D11Texture2D,
        target: &ID3D11Texture2D,
        size: Size,
    ) -> Result<()> {
        let (mut input, mut output) = (None, None);
        let viewport = D3D11_VIEWPORT {
            Width: size.width as f32,
            Height: size.height as f32,
            MaxDepth: 1.0,
            ..Default::default()
        };
        // SAFETY: textures of this device and valid out-parameters. The context is shared with
        // the encoder, which also sets all state that it needs, so clearing it is fine.
        unsafe {
            gpu.device
                .CreateShaderResourceView(source, None, Some(&mut input))?;
            gpu.device
                .CreateRenderTargetView(target, None, Some(&mut output))?;
            let context = &gpu.context;
            let _alone = Exclusive::of(context)?;
            context.ClearState();
            context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.pixel, None);
            context.PSSetShaderResources(0, Some(&[input]));
            context.OMSetRenderTargets(Some(&[output]), None);
            context.RSSetViewports(Some(&[viewport]));
            context.Draw(3, 0);
            context.ClearState();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texture(gpu: &Gpu, size: Size, pixels: Option<&[u32]>, staging: bool) -> ID3D11Texture2D {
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
            Usage: if staging {
                D3D11_USAGE_STAGING
            } else {
                D3D11_USAGE_DEFAULT
            },
            BindFlags: if staging {
                0
            } else {
                (D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET).0 as u32
            },
            CPUAccessFlags: if staging {
                D3D11_CPU_ACCESS_READ.0 as u32
            } else {
                0
            },
            ..Default::default()
        };
        let data = pixels.map(|pixels| D3D11_SUBRESOURCE_DATA {
            pSysMem: pixels.as_ptr().cast(),
            SysMemPitch: size.width * 4,
            SysMemSlicePitch: 0,
        });
        let data = data.as_ref().map(std::ptr::from_ref);
        let mut texture = None;
        // SAFETY: the data, if any, is alive and as large as the description says.
        unsafe {
            gpu.device
                .CreateTexture2D(&desc, data, Some(&mut texture))
                .unwrap();
        }
        texture.unwrap()
    }

    fn read(gpu: &Gpu, texture_: &ID3D11Texture2D, size: Size) -> Vec<u32> {
        let copy = texture(gpu, size, None, true);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        let mut pixels = Vec::new();
        // SAFETY: a readable copy of the same size. Rows are read within their stated pitch,
        // before the texture is unmapped.
        unsafe {
            gpu.context.CopyResource(&copy, texture_);
            gpu.context
                .Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .unwrap();
            for y in 0..size.height {
                let row = mapped
                    .pData
                    .cast::<u8>()
                    .add((y * mapped.RowPitch) as usize);
                pixels.extend_from_slice(std::slice::from_raw_parts(
                    row.cast::<u32>(),
                    size.width as usize,
                ));
            }
            gpu.context.Unmap(&copy, 0);
        }
        pixels
    }

    #[test]
    fn images_are_turned_clockwise() {
        let gpu = Gpu::for_display(0).unwrap();
        // Three pixels wide and two high.
        let size = Size {
            width: 3,
            height: 2,
        };
        let pixel = |n: u32| 0xff00_0000 | (n * 0x10_20_30);
        let source: Vec<u32> = (1..=6).map(pixel).collect();
        let source = texture(&gpu, size, Some(&source), false);
        for (rotation, expected) in [
            (DXGI_MODE_ROTATION_ROTATE90, [4, 1, 5, 2, 6, 3]),
            (DXGI_MODE_ROTATION_ROTATE180, [6, 5, 4, 3, 2, 1]),
            (DXGI_MODE_ROTATION_ROTATE270, [3, 6, 2, 5, 1, 4]),
        ] {
            let rotator = Rotator::new(&gpu.device, rotation).unwrap().unwrap();
            let upright = rotator.turned(size);
            let target = texture(&gpu, upright, None, false);
            rotator.draw(&gpu, &source, &target, upright).unwrap();
            assert_eq!(read(&gpu, &target, upright), expected.map(pixel));
        }
        for none in [DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED] {
            assert!(Rotator::new(&gpu.device, none).unwrap().is_none());
        }
    }
}
