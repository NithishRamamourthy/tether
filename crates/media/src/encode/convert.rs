//! BGRA to NV12 on the GPU, drawn straight into the encoder's input texture.

use crate::gpu::Exclusive;
use crate::{Gpu, MediaError, Result, Size};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{PCSTR, s};

const SHADER: &str = include_str!("convert.hlsl");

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
}

impl Converter {
    /// `target` is an NV12 render target at least as large as the frames to convert.
    pub fn new(gpu: &Gpu, source_size: Size, target: &ID3D11Texture2D) -> Result<Self> {
        let bytecode = compile(SHADER, s!("vertex"), s!("vs_5_0"))?;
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
            luma: plane(gpu, s!("luma"), target, DXGI_FORMAT_R8_UNORM, 1)?,
            chroma: plane(gpu, s!("chroma"), target, DXGI_FORMAT_R8G8_UNORM, 2)?,
            source_size,
        })
    }

    /// Queues the conversion. The GPU runs it before anything submitted later.
    pub fn convert(&self, source: &ID3D11Texture2D) -> Result<()> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: the out-parameter is a valid local.
        unsafe { source.GetDesc(&mut desc) };
        let size = Size {
            width: desc.Width,
            height: desc.Height,
        };
        if size != self.source_size
            || desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM
            || desc.BindFlags & D3D11_BIND_SHADER_RESOURCE.0 as u32 == 0
        {
            return Err(MediaError::Unsupported(format!(
                "encoder input must be a {}x{} BGRA8 texture with D3D11_BIND_SHADER_RESOURCE, \
                 got {}x{} format {} bind flags {:#x}",
                self.source_size.width,
                self.source_size.height,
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

fn plane(
    gpu: &Gpu,
    entry: PCSTR,
    texture: &ID3D11Texture2D,
    format: DXGI_FORMAT,
    subsampling: u32,
) -> Result<Plane> {
    let bytecode = compile(SHADER, entry, s!("ps_5_0"))?;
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
