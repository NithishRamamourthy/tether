//! BGRA to NV12 on the GPU, drawn straight into the encoder's input texture. Or HDR to P010.

use crate::gpu::Exclusive;
use crate::{Gpu, Look, MediaError, Result, Size};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{PCSTR, s};

const SHADER: &str = include_str!("convert.hlsl");
const LOOK_SHADER: &str = include_str!("look.hlsl");

/// Matches the constant buffer in look.hlsl.
#[repr(C)]
struct Constants {
    half_size: [u32; 2],
    sharp: u32,
    hdr: u32,
}

struct Plane {
    shader: ID3D11PixelShader,
    target: ID3D11RenderTargetView,
    viewport: D3D11_VIEWPORT,
}

pub(super) struct Converter {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    vertex: ID3D11VertexShader,
    sampler: ID3D11SamplerState,
    luma: Plane,
    chroma: Plane,
    source_size: Size,
    hdr: bool,
    /// For look.hlsl only.
    constants: Option<ID3D11Buffer>,
}

impl Converter {
    /// `target` is an NV12 or P010 render target at least as large as the frames to convert, or
    /// twice as high if `look` is sharp.
    pub fn new(gpu: &Gpu, source_size: Size, look: Look, target: &ID3D11Texture2D) -> Result<Self> {
        let (shader, constants) = if look == Look::default() {
            (SHADER, None)
        } else {
            (LOOK_SHADER, Some(constants(gpu, look, target)?))
        };
        let formats = if look.hdr {
            [DXGI_FORMAT_R16_UNORM, DXGI_FORMAT_R16G16_UNORM]
        } else {
            [DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM]
        };
        let bytecode = compile(shader, s!("vertex"), s!("vs_5_0"))?;
        let mut vertex = None;
        let mut sampler = None;
        let desc = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            ..Default::default()
        };
        // SAFETY: the bytecode is a compiled vertex shader and the out-parameters are valid locals.
        unsafe {
            gpu.device
                .CreateVertexShader(&bytecode, None, Some(&mut vertex))?;
            gpu.device.CreateSamplerState(&desc, Some(&mut sampler))?;
        }
        Ok(Self {
            device: gpu.device.clone(),
            context: gpu.context.clone(),
            vertex: created(vertex)?,
            sampler: created(sampler)?,
            luma: plane(gpu, shader, s!("luma"), target, formats[0], 1)?,
            chroma: plane(gpu, shader, s!("chroma"), target, formats[1], 2)?,
            source_size,
            hdr: look.hdr,
            constants,
        })
    }

    /// Queues the conversion. The GPU runs it before anything submitted later.
    pub fn convert(&self, source: &ID3D11Texture2D) -> Result<()> {
        let format = if self.hdr {
            DXGI_FORMAT_R16G16B16A16_FLOAT
        } else {
            DXGI_FORMAT_B8G8R8A8_UNORM
        };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: the out-parameter is a valid local.
        unsafe { source.GetDesc(&mut desc) };
        let size = Size {
            width: desc.Width,
            height: desc.Height,
        };
        if size != self.source_size
            || desc.Format != format
            || desc.BindFlags & D3D11_BIND_SHADER_RESOURCE.0 as u32 == 0
        {
            return Err(MediaError::Unsupported(format!(
                "encoder input must be a {}x{} texture of format {} with D3D11_BIND_SHADER_RESOURCE, \
                 got {}x{} format {} bind flags {:#x}",
                self.source_size.width,
                self.source_size.height,
                format.0,
                size.width,
                size.height,
                desc.Format.0,
                desc.BindFlags,
            )));
        }
        let mut view = None;
        // SAFETY: the texture was checked above. The context is shared with the capturer, so all
        // state the draws rely on is set here, and the textures are unbound again afterwards.
        unsafe {
            self.device
                .CreateShaderResourceView(source, None, Some(&mut view))?;
            let context = &self.context;
            // Other viewers' encoders draw with the same context.
            let _alone = Exclusive::of(context)?;
            context.ClearState();
            context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex, None);
            context.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            context.PSSetShaderResources(0, Some(&[view]));
            if let Some(constants) = &self.constants {
                context.PSSetConstantBuffers(0, Some(&[Some(constants.clone())]));
            }
            for plane in [&self.luma, &self.chroma] {
                context.OMSetRenderTargets(Some(&[Some(plane.target.clone())]), None);
                context.RSSetViewports(Some(&[plane.viewport]));
                context.PSSetShader(&plane.shader, None);
                context.Draw(3, 0);
            }
            context.ClearState();
        }
        Ok(())
    }
}

fn constants(gpu: &Gpu, look: Look, target: &ID3D11Texture2D) -> Result<ID3D11Buffer> {
    let mut size = D3D11_TEXTURE2D_DESC::default();
    let mut buffer = None;
    // SAFETY: a live texture and a valid out-parameter.
    unsafe { target.GetDesc(&mut size) };
    let constants = Constants {
        half_size: [size.Width, size.Height / 2],
        sharp: look.sharp.into(),
        hdr: look.hdr.into(),
    };
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: size_of::<Constants>() as u32,
        Usage: D3D11_USAGE_IMMUTABLE,
        BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
        ..Default::default()
    };
    let data = D3D11_SUBRESOURCE_DATA {
        pSysMem: (&raw const constants).cast(),
        ..Default::default()
    };
    // SAFETY: the data is as large as the description says and outlives the call.
    unsafe {
        gpu.device
            .CreateBuffer(&desc, Some(&data), Some(&mut buffer))?
    };
    created(buffer)
}

fn plane(
    gpu: &Gpu,
    source: &str,
    entry: PCSTR,
    texture: &ID3D11Texture2D,
    format: DXGI_FORMAT,
    subsampling: u32,
) -> Result<Plane> {
    let bytecode = compile(source, entry, s!("ps_5_0"))?;
    let mut shader = None;
    let mut target = None;
    let mut size = D3D11_TEXTURE2D_DESC::default();
    // The view's format selects the plane.
    let desc = D3D11_RENDER_TARGET_VIEW_DESC {
        Format: format,
        ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2DARRAY,
        Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 {
            Texture2DArray: D3D11_TEX2D_ARRAY_RTV {
                MipSlice: 0,
                FirstArraySlice: 0,
                ArraySize: 1,
            },
        },
    };
    // SAFETY: the bytecode is a compiled pixel shader, the description matches the union member
    // set above, and the out-parameters are valid locals.
    unsafe {
        texture.GetDesc(&mut size);
        gpu.device
            .CreatePixelShader(&bytecode, None, Some(&mut shader))?;
        gpu.device
            .CreateRenderTargetView(texture, Some(&desc), Some(&mut target))?;
    }
    Ok(Plane {
        shader: created(shader)?,
        target: created(target)?,
        viewport: D3D11_VIEWPORT {
            Width: (size.Width / subsampling) as f32,
            Height: (size.Height / subsampling) as f32,
            MaxDepth: 1.0,
            ..Default::default()
        },
    })
}

pub(crate) fn compile(source: &str, entry: PCSTR, target: PCSTR) -> Result<Vec<u8>> {
    let mut code: Option<ID3DBlob> = None;
    // SAFETY: the source pointer and length describe a live string, and the blob is read only
    // within its stated size while it is alive.
    unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            None,
            None,
            None,
            entry,
            target,
            0,
            0,
            &mut code,
            None,
        )?;
        let code = created(code)?;
        let bytes = code.GetBufferPointer().cast::<u8>();
        Ok(std::slice::from_raw_parts(bytes, code.GetBufferSize()).to_vec())
    }
}

/// Unwraps a D3D11 out-parameter after its call succeeded.
pub(crate) fn created<T>(object: Option<T>) -> Result<T> {
    object.ok_or_else(|| MediaError::Unsupported("D3D11 created no object".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs no graphics card.
    #[test]
    fn shaders_compile() {
        for source in [SHADER, LOOK_SHADER] {
            for entry in [s!("luma"), s!("chroma")] {
                compile(source, entry, s!("ps_5_0")).unwrap();
            }
            compile(source, s!("vertex"), s!("vs_5_0")).unwrap();
        }
    }
}
