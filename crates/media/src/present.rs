//! Low-latency presentation of decoded frames.

use crate::clock::{self, Ns};
use crate::overlay::Overlay;
use crate::{DecodedFrame, Gpu, MediaError, Result, Size};
use std::cell::OnceCell;
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, RECT, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::{Interface, PCSTR, s};

/// How long a V-sync present may wait for the display. Longer means the window is hidden.
const VSYNC_TIMEOUT: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentMode {
    /// Show frames at once. May tear.
    Immediate,
    /// Wait for the display's refresh. Never tears.
    Vsync,
}

pub struct Presenter {
    // Declared before the swapchain: all views of it must be released first.
    target: Option<ID3D11RenderTargetView>,
    swapchain: IDXGISwapChain1,
    renderer: Renderer,
    hwnd: HWND,
    size: Size,
    /// Whether the window shows HDR now.
    hdr: bool,
    /// Whether its display can. Asked anew when the window's size changes.
    can_hdr: Option<bool>,
    flags: DXGI_SWAP_CHAIN_FLAG,
    tearing: bool,
    /// Set in V-sync mode only.
    vsync: Option<VsyncGate>,
}

impl Presenter {
    /// Draws into `hwnd`, which must outlive the presenter.
    ///
    /// The process should be per-monitor DPI aware. Otherwise Windows reports, and then
    /// stretches, a smaller window than the one on screen.
    pub fn new(gpu: &Gpu, hwnd: HWND, mode: PresentMode) -> Result<Self> {
        let size = client_size(hwnd)?;
        // SAFETY: COM calls on live objects; `hwnd` is valid by this function's contract.
        unsafe {
            let adapter = gpu.device.cast::<IDXGIDevice>()?.GetAdapter()?;
            let factory: IDXGIFactory2 = adapter.GetParent()?;
            let tearing = mode == PresentMode::Immediate && supports_tearing(&factory);
            let flags = match mode {
                PresentMode::Vsync => DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT,
                PresentMode::Immediate if tearing => DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING,
                PresentMode::Immediate => DXGI_SWAP_CHAIN_FLAG(0),
            };
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                // A minimised window has no area, but a swapchain must have some.
                Width: size.width.max(1),
                Height: size.height.max(1),
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                // One on screen, one replaceable, one to draw into. Immediate frames replace the
                // waiting one, so the third buffer avoids blocking without adding a queue.
                BufferCount: 3,
                Scaling: DXGI_SCALING_NONE,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                Flags: flags.0 as u32,
                ..Default::default()
            };
            let swapchain = factory.CreateSwapChainForHwnd(&gpu.device, hwnd, &desc, None, None)?;
            factory
                .MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER | DXGI_MWA_NO_WINDOW_CHANGES)?;
            // Immediate mode keeps DXGI's default limit of three frames. A limit of one made the
            // worst stalls about twice as long on Iris Xe and did not improve the median.
            let vsync = match mode {
                PresentMode::Vsync => Some(VsyncGate::new(&swapchain)?),
                PresentMode::Immediate => None,
            };
            Ok(Self {
                target: None,
                swapchain,
                renderer: Renderer::new(gpu)?,
                hwnd,
                size: Size {
                    width: desc.Width,
                    height: desc.Height,
                },
                hdr: false,
                can_hdr: None,
                flags,
                tearing,
                vsync,
            })
        }
    }

    /// Waits until `present` can show a frame without blocking; false means it timed out.
    ///
    /// Always true in immediate mode. In V-sync mode at most one frame waits for the display, so
    /// call this first, then decode everything that has arrived and present only the newest.
    /// A frame chosen before the wait is up to one refresh older than it needs to be.
    pub fn ready(&mut self, timeout: Duration) -> bool {
        self.vsync.as_mut().is_none_or(|gate| gate.wait(timeout))
    }

    /// Scales the frame to the window, keeping its aspect ratio. Returns when `Present` returned.
    ///
    /// Returns `None`, and shows nothing, while the window is minimised, or hidden in V-sync
    /// mode. Present the last frame again when the window is resized or restored, since no new
    /// one may arrive.
    pub fn present(&mut self, frame: &DecodedFrame) -> Result<Option<Ns>> {
        self.present_with(Some(frame), None)
    }

    /// Like [`Self::present`], with something drawn over the frame. Without a frame, the rest of
    /// the window is black.
    pub fn present_with(
        &mut self,
        frame: Option<&DecodedFrame>,
        overlay: Option<&Overlay>,
    ) -> Result<Option<Ns>> {
        let size = client_size(self.hwnd)?;
        if size.width == 0 || size.height == 0 {
            return Ok(None);
        }
        if !self.ready(VSYNC_TIMEOUT) {
            return Ok(None);
        }
        let hdr = frame.is_some_and(|frame| frame.hdr) && self.can_hdr();
        let target = self.target_for(size, hdr)?;
        match frame {
            Some(frame) => self.renderer.draw(frame, &target, size, hdr)?,
            None => self.renderer.clear(&target),
        }
        if let Some(overlay) = overlay {
            self.renderer.draw_overlay(overlay, &target, hdr);
        }
        let (interval, flags) = match (&self.vsync, self.tearing) {
            (Some(_), _) => (1, DXGI_PRESENT(0)),
            (None, true) => (0, DXGI_PRESENT_ALLOW_TEARING),
            (None, false) => (0, DXGI_PRESENT(0)),
        };
        // SAFETY: a live swapchain, and flags that match how it was created.
        unsafe { self.swapchain.Present(interval, flags) }.ok()?;
        let presented = clock::now();
        if let Some(gate) = &mut self.vsync {
            gate.open = false;
        }
        Ok(Some(presented))
    }

    fn can_hdr(&mut self) -> bool {
        *self.can_hdr.get_or_insert_with(|| {
            // SAFETY: a live swapchain.
            let output = unsafe { self.swapchain.GetContainingOutput() };
            output
                .and_then(|output| output.cast())
                .is_ok_and(|output| crate::gpu::is_hdr(&output))
        })
    }

    /// The back buffer, changed first if the window or the kind of picture has changed.
    fn target_for(&mut self, size: Size, hdr: bool) -> Result<ID3D11RenderTargetView> {
        if (size, hdr) != (self.size, self.hdr) {
            self.target = None;
            let (format, colors) = if hdr {
                (
                    DXGI_FORMAT_R10G10B10A2_UNORM,
                    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020,
                )
            } else {
                (
                    DXGI_FORMAT_B8G8R8A8_UNORM,
                    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                )
            };
            // SAFETY: the only view of the buffers was just released, and `draw` leaves none
            // bound to the context. The flags must match those used at creation.
            unsafe {
                self.swapchain
                    .ResizeBuffers(0, size.width, size.height, format, self.flags)?;
                if hdr != self.hdr {
                    self.swapchain
                        .cast::<IDXGISwapChain3>()?
                        .SetColorSpace1(colors)?;
                }
            }
            if size != self.size {
                self.can_hdr = None;
            }
            self.size = size;
            self.hdr = hdr;
        }
        if let Some(target) = &self.target {
            return Ok(target.clone());
        }
        // SAFETY: in D3D11, buffer 0 always names the current back buffer.
        let buffer: ID3D11Texture2D = unsafe { self.swapchain.GetBuffer(0) }?;
        let target = self.renderer.target_view(&buffer)?;
        self.target = Some(target.clone());
        Ok(target)
    }
}

/// Lets one frame at a time wait for the display.
struct VsyncGate {
    handle: HANDLE,
    /// A successful wait uses up the signal, so remember it until the next present.
    open: bool,
}

impl VsyncGate {
    fn new(swapchain: &IDXGISwapChain1) -> Result<Self> {
        let swapchain: IDXGISwapChain2 = swapchain.cast()?;
        // SAFETY: the swapchain was created with the waitable flag. The caller owns the handle.
        unsafe {
            swapchain.SetMaximumFrameLatency(1)?;
            Ok(Self {
                handle: swapchain.GetFrameLatencyWaitableObject(),
                open: false,
            })
        }
    }

    fn wait(&mut self, timeout: Duration) -> bool {
        if !self.open {
            let millis = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
            // SAFETY: we own the handle until drop.
            let result = unsafe { WaitForSingleObject(self.handle, millis) };
            self.open = result == WAIT_OBJECT_0;
        }
        self.open
    }
}

impl Drop for VsyncGate {
    fn drop(&mut self) {
        // SAFETY: we own the handle and nothing uses it afterwards.
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

fn client_size(hwnd: HWND) -> Result<Size> {
    let mut rect = RECT::default();
    // SAFETY: valid out-parameter; a dead window is reported as an error.
    unsafe { GetClientRect(hwnd, &mut rect) }?;
    Ok(Size {
        width: rect.right.max(0) as u32,
        height: rect.bottom.max(0) as u32,
    })
}

fn supports_tearing(factory: &IDXGIFactory2) -> bool {
    let mut allowed = 0i32;
    factory.cast::<IDXGIFactory5>().is_ok_and(|factory| {
        // SAFETY: this feature writes one 32-bit BOOL.
        unsafe {
            factory.CheckFeatureSupport(
                DXGI_FEATURE_PRESENT_ALLOW_TEARING,
                (&raw mut allowed).cast(),
                size_of_val(&allowed) as u32,
            )
        }
        .is_ok()
    }) && allowed != 0
}

/// Matches the constant buffer in present.hlsl.
#[repr(C)]
struct Placement {
    origin: [f32; 2],
    scale: [f32; 2],
    visible: [f32; 2],
    texture_size: [f32; 2],
}

/// Matches the second constant buffer in present.hlsl.
#[repr(C)]
struct Kind {
    half_size: [i32; 2],
    sharp: u32,
    hdr: u32,
    hdr_target: u32,
    unused: [i32; 3],
}

/// For HDR, and for colours in the full resolution. Made when the first such picture comes.
struct LookShaders {
    pixel: ID3D11PixelShader,
    overlay_pixel: ID3D11PixelShader,
    kind: ID3D11Buffer,
}

/// Converts NV12 and P010 frames to RGB in any render target.
struct Renderer {
    gpu: Gpu,
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    placement: ID3D11Buffer,
    point: ID3D11SamplerState,
    linear: ID3D11SamplerState,
    overlay_vertex: ID3D11VertexShader,
    overlay_pixel: ID3D11PixelShader,
    blend: ID3D11BlendState,
    look: OnceCell<LookShaders>,
}

impl Renderer {
    fn new(gpu: &Gpu) -> Result<Self> {
        let vertex_code = compile(s!("vs_main"), s!("vs_5_0"))?;
        let pixel_code = compile(s!("ps_main"), s!("ps_5_0"))?;
        // Made now, because making them when the overlay opens would hold up a frame.
        let overlay_vertex_code = compile(s!("vs_overlay"), s!("vs_5_0"))?;
        let overlay_pixel_code = compile(s!("ps_overlay"), s!("ps_5_0"))?;
        let buffer = D3D11_BUFFER_DESC {
            ByteWidth: size_of::<Placement>() as u32,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        let (mut vertex, mut pixel, mut placement) = (None, None, None);
        let (mut overlay_vertex, mut overlay_pixel, mut blend) = (None, None, None);
        // SAFETY: valid bytecode and descriptors, and out-parameters that are locals.
        unsafe {
            gpu.device
                .CreateVertexShader(&vertex_code, None, Some(&mut vertex))?;
            gpu.device
                .CreatePixelShader(&pixel_code, None, Some(&mut pixel))?;
            gpu.device
                .CreateBuffer(&buffer, None, Some(&mut placement))?;
            gpu.device
                .CreateVertexShader(&overlay_vertex_code, None, Some(&mut overlay_vertex))?;
            gpu.device
                .CreatePixelShader(&overlay_pixel_code, None, Some(&mut overlay_pixel))?;
            gpu.device
                .CreateBlendState(&premultiplied(), Some(&mut blend))?;
        }
        Ok(Self {
            gpu: gpu.clone(),
            vertex: created(vertex)?,
            pixel: created(pixel)?,
            placement: created(placement)?,
            point: sampler(gpu, D3D11_FILTER_MIN_MAG_MIP_POINT)?,
            linear: sampler(gpu, D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT)?,
            overlay_vertex: created(overlay_vertex)?,
            overlay_pixel: created(overlay_pixel)?,
            blend: created(blend)?,
            look: OnceCell::new(),
        })
    }

    fn look(&self) -> Result<&LookShaders> {
        if let Some(look) = self.look.get() {
            return Ok(look);
        }
        let shader = |entry| {
            let code = compile(entry, s!("ps_5_0"))?;
            let mut shader = None;
            // SAFETY: a compiled pixel shader and a valid out-parameter.
            unsafe {
                self.gpu
                    .device
                    .CreatePixelShader(&code, None, Some(&mut shader))?;
            }
            created(shader)
        };
        let desc = D3D11_BUFFER_DESC {
            ByteWidth: size_of::<Kind>() as u32,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        let mut kind = None;
        // SAFETY: a valid descriptor and out-parameter.
        unsafe { self.gpu.device.CreateBuffer(&desc, None, Some(&mut kind))? };
        let look = LookShaders {
            pixel: shader(s!("ps_look"))?,
            overlay_pixel: shader(s!("ps_overlay_hdr"))?,
            kind: created(kind)?,
        };
        Ok(self.look.get_or_init(|| look))
    }

    fn target_view(&self, texture: &ID3D11Texture2D) -> Result<ID3D11RenderTargetView> {
        let mut view = None;
        // SAFETY: a live texture and a valid out-parameter.
        unsafe {
            self.gpu
                .device
                .CreateRenderTargetView(texture, None, Some(&mut view))?;
        }
        created(view)
    }

    /// Reads one plane of one array slice. The format selects the plane.
    fn plane(&self, frame: &DecodedFrame, format: DXGI_FORMAT) -> Result<ID3D11ShaderResourceView> {
        let desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
            Format: format,
            ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2DARRAY,
            Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2DArray: D3D11_TEX2D_ARRAY_SRV {
                    MostDetailedMip: 0,
                    MipLevels: 1,
                    FirstArraySlice: frame.array_index,
                    ArraySize: 1,
                },
            },
        };
        let mut view = None;
        // SAFETY: a live texture, and a descriptor whose union field matches ViewDimension.
        unsafe {
            self.gpu.device.CreateShaderResourceView(
                &frame.texture,
                Some(&desc),
                Some(&mut view),
            )?;
        }
        created(view)
    }

    fn draw(
        &self,
        frame: &DecodedFrame,
        target: &ID3D11RenderTargetView,
        target_size: Size,
        hdr_target: bool,
    ) -> Result<()> {
        let formats = if frame.hdr {
            [DXGI_FORMAT_R16_UNORM, DXGI_FORMAT_R16G16_UNORM]
        } else {
            [DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM]
        };
        let luma = self.plane(frame, formats[0])?;
        let chroma = self.plane(frame, formats[1])?;
        let look = if frame.hdr || frame.halves.is_some() {
            Some(self.look()?)
        } else {
            None
        };
        let half = frame.halves.unwrap_or_default();
        let kind = Kind {
            half_size: [half.width as i32, half.height as i32],
            sharp: frame.halves.is_some().into(),
            hdr: frame.hdr.into(),
            hdr_target: hdr_target.into(),
            unused: [0; 3],
        };
        let mut texture = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: a live texture and a valid local.
        unsafe { frame.texture.GetDesc(&mut texture) };

        let (x, y, shown) = fit(frame.size, target_size);
        let placement = Placement {
            origin: [x as f32, y as f32],
            scale: [
                frame.size.width as f32 / shown.width as f32,
                frame.size.height as f32 / shown.height as f32,
            ],
            visible: [frame.size.width as f32, frame.size.height as f32],
            texture_size: [texture.Width as f32, texture.Height as f32],
        };
        let viewport = D3D11_VIEWPORT {
            TopLeftX: x as f32,
            TopLeftY: y as f32,
            Width: shown.width as f32,
            Height: shown.height as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let luma_sampler = if shown == frame.size {
            &self.point
        } else {
            &self.linear
        };
        let context = &self.gpu.context;
        // SAFETY: every object is live and belongs to this device; `placement` matches the size
        // of its buffer. All state the draw depends on is set, as an overlay may have changed it.
        unsafe {
            context.UpdateSubresource(
                &self.placement,
                0,
                None,
                (&raw const placement).cast(),
                0,
                0,
            );
            context.ClearRenderTargetView(target, &[0.0, 0.0, 0.0, 1.0]);
            context.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
            context.OMSetBlendState(None, None, u32::MAX);
            context.OMSetDepthStencilState(None, 0);
            context.RSSetState(None);
            context.RSSetViewports(Some(&[viewport]));
            context.IASetInputLayout(None);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(look.map_or(&self.pixel, |look| &look.pixel), None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.placement.clone())]));
            if let Some(look) = look {
                context.UpdateSubresource(&look.kind, 0, None, (&raw const kind).cast(), 0, 0);
                context.PSSetConstantBuffers(1, Some(&[Some(look.kind.clone())]));
            }
            context.PSSetSamplers(
                0,
                Some(&[Some(luma_sampler.clone()), Some(self.linear.clone())]),
            );
            context.PSSetShaderResources(0, Some(&[Some(luma), Some(chroma)]));
            context.Draw(3, 0);
            // The decoder writes to this texture next, and a resize needs the target unbound.
            context.PSSetShaderResources(0, Some(&[None, None]));
            context.OMSetRenderTargets(None, None);
        }
        Ok(())
    }

    fn clear(&self, target: &ID3D11RenderTargetView) {
        // SAFETY: a live view of this device.
        unsafe {
            self.gpu
                .context
                .ClearRenderTargetView(target, &[0.0, 0.0, 0.0, 1.0]);
        }
    }

    /// One small quad. All that takes time was done when the overlay was made.
    fn draw_overlay(&self, overlay: &Overlay, target: &ID3D11RenderTargetView, hdr: bool) {
        let look = self.look.get().filter(|_| hdr);
        let viewport = D3D11_VIEWPORT {
            TopLeftX: overlay.at.0 as f32,
            TopLeftY: overlay.at.1 as f32,
            Width: overlay.size.width as f32,
            Height: overlay.size.height as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let context = &self.gpu.context;
        // SAFETY: every object is live and belongs to this device, and all state that the draw
        // depends on is set.
        unsafe {
            context.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
            context.OMSetBlendState(&self.blend, None, u32::MAX);
            context.OMSetDepthStencilState(None, 0);
            context.RSSetState(None);
            context.RSSetViewports(Some(&[viewport]));
            context.IASetInputLayout(None);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.overlay_vertex, None);
            context.PSSetShader(
                look.map_or(&self.overlay_pixel, |look| &look.overlay_pixel),
                None,
            );
            context.PSSetSamplers(0, Some(&[Some(self.point.clone())]));
            context.PSSetShaderResources(2, Some(&[Some(overlay.view.clone())]));
            context.Draw(3, 0);
            context.PSSetShaderResources(2, Some(&[None]));
            context.OMSetRenderTargets(None, None);
        }
    }
}

/// Centres `source` in `target` at the largest size that keeps its shape.
/// Whole-pixel offsets keep a 1:1 picture exact. Returns the left and top edge and the size.
pub fn fit(source: Size, target: Size) -> (u32, u32, Size) {
    let (sw, sh) = (
        u64::from(source.width.max(1)),
        u64::from(source.height.max(1)),
    );
    let (tw, th) = (u64::from(target.width), u64::from(target.height));
    let (width, height) = if sw * th >= sh * tw {
        (tw, (sh * tw + sw / 2) / sw)
    } else {
        ((sw * th + sh / 2) / sh, th)
    };
    let (width, height) = (width.max(1) as u32, height.max(1) as u32);
    (
        target.width.saturating_sub(width) / 2,
        target.height.saturating_sub(height) / 2,
        Size { width, height },
    )
}

/// Blending for colors that are already multiplied by their opacity.
fn premultiplied() -> D3D11_BLEND_DESC {
    let mut desc = D3D11_BLEND_DESC::default();
    desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
        BlendEnable: true.into(),
        SrcBlend: D3D11_BLEND_ONE,
        DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
        BlendOp: D3D11_BLEND_OP_ADD,
        SrcBlendAlpha: D3D11_BLEND_ONE,
        DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
        BlendOpAlpha: D3D11_BLEND_OP_ADD,
        RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
    };
    desc
}

fn sampler(gpu: &Gpu, filter: D3D11_FILTER) -> Result<ID3D11SamplerState> {
    let desc = D3D11_SAMPLER_DESC {
        Filter: filter,
        AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
        ComparisonFunc: D3D11_COMPARISON_NEVER,
        MaxLOD: f32::MAX,
        ..Default::default()
    };
    let mut state = None;
    // SAFETY: a valid descriptor and out-parameter.
    unsafe { gpu.device.CreateSamplerState(&desc, Some(&mut state)) }?;
    created(state)
}

pub(crate) fn created<T>(object: Option<T>) -> Result<T> {
    object.ok_or_else(|| MediaError::Unsupported("D3D11 returned no object".into()))
}

fn compile(entry: PCSTR, target: PCSTR) -> Result<Vec<u8>> {
    let source = include_bytes!("present.hlsl");
    let mut code = None;
    let mut errors = None;
    // SAFETY: the source pointer and length describe a static slice; the rest are static strings
    // and valid out-parameters.
    let result = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            s!("present.hlsl"),
            None,
            None,
            entry,
            target,
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(error) = result {
        let detail = errors.map(|blob| String::from_utf8_lossy(&bytes(&blob)).into_owned());
        return Err(MediaError::Unsupported(format!(
            "shader: {}",
            detail.unwrap_or_else(|| error.to_string())
        )));
    }
    Ok(bytes(&created(code)?))
}

fn bytes(blob: &ID3DBlob) -> Vec<u8> {
    // SAFETY: a blob's pointer is valid for its stated size while the blob is alive.
    unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize())
            .to_vec()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::decode::Decoder;
    use crate::decode::tests::{clip, encoded};
    use crate::{Codec, FrameTimes};

    /// Draws through the real shader into a texture and returns its BGRA pixels, row by row.
    pub(crate) fn render(gpu: &Gpu, frame: &DecodedFrame, size: Size) -> Vec<[u8; 4]> {
        render_with(gpu, frame, None, size)
    }

    fn render_with(
        gpu: &Gpu,
        frame: &DecodedFrame,
        overlay: Option<&Overlay>,
        size: Size,
    ) -> Vec<[u8; 4]> {
        let texture = |usage, bind: D3D11_BIND_FLAG, access: u32| {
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
                Usage: usage,
                BindFlags: bind.0 as u32,
                CPUAccessFlags: access,
                MiscFlags: 0,
            };
            let mut texture = None;
            // SAFETY: a valid descriptor and out-parameter.
            unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut texture)) }.unwrap();
            texture.unwrap()
        };
        let target = texture(D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET, 0);
        let staging = texture(
            D3D11_USAGE_STAGING,
            D3D11_BIND_FLAG(0),
            D3D11_CPU_ACCESS_READ.0 as u32,
        );
        let renderer = Renderer::new(gpu).unwrap();
        let view = renderer.target_view(&target).unwrap();
        renderer.draw(frame, &view, size, false).unwrap();
        if let Some(overlay) = overlay {
            renderer.draw_overlay(overlay, &view, false);
            // The next frame must come out as if there had been no overlay.
            renderer.draw(frame, &view, size, false).unwrap();
            renderer.draw_overlay(overlay, &view, false);
        }

        let mut pixels = Vec::new();
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: both textures match. While mapped, each of the `height` rows holds at least
        // `width` four-byte pixels.
        unsafe {
            gpu.context.CopyResource(&staging, &target);
            gpu.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))
                .unwrap();
            for y in 0..size.height as usize {
                let row = map.pData.cast::<u8>().add(y * map.RowPitch as usize);
                pixels.extend_from_slice(std::slice::from_raw_parts(
                    row.cast::<[u8; 4]>(),
                    size.width as usize,
                ));
            }
            gpu.context.Unmap(&staging, 0);
        }
        pixels
    }

    /// A frame in slice 1 of a two-slice array, with padding right and below. Slice 0 and the
    /// padding are zero, which shows as vivid green if it is ever sampled.
    fn synthetic(gpu: &Gpu, size: Size, luma: impl Fn(u32, u32) -> u8) -> DecodedFrame {
        let (width, height) = (
            size.width.next_multiple_of(64) + 64,
            size.height.next_multiple_of(64) + 64,
        );
        let pitch = width as usize;
        let mut good = vec![0u8; pitch * height as usize * 3 / 2];
        for y in 0..size.height {
            for x in 0..size.width {
                good[y as usize * pitch + x as usize] = luma(x, y);
            }
        }
        for y in 0..size.height.div_ceil(2) as usize {
            let row = (height as usize + y) * pitch;
            good[row..row + size.width.next_multiple_of(2) as usize].fill(128);
        }
        let green = vec![0u8; good.len()];
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 2,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let slices = [&green, &good].map(|bytes| D3D11_SUBRESOURCE_DATA {
            pSysMem: bytes.as_ptr().cast(),
            SysMemPitch: width,
            SysMemSlicePitch: 0,
        });
        let mut texture = None;
        // SAFETY: one initialiser per slice, each covering both NV12 planes at this pitch.
        unsafe {
            gpu.device
                .CreateTexture2D(&desc, Some(slices.as_ptr()), Some(&mut texture))
        }
        .unwrap();
        DecodedFrame {
            texture: texture.unwrap(),
            array_index: 1,
            size,
            hdr: false,
            halves: None,
            id: 0,
            times: FrameTimes::default(),
            _frame: crate::ff::Frame::new().unwrap(),
        }
    }

    /// Needs no graphics card.
    #[test]
    fn shaders_compile() {
        for entry in [s!("vs_main"), s!("vs_overlay")] {
            compile(entry, s!("vs_5_0")).unwrap();
        }
        for entry in [
            s!("ps_main"),
            s!("ps_overlay"),
            s!("ps_look"),
            s!("ps_overlay_hdr"),
        ] {
            compile(entry, s!("ps_5_0")).unwrap();
        }
    }

    #[test]
    fn one_to_one_is_exact_for_every_pixel() {
        let gpu = Gpu::for_display(0).unwrap();
        for (width, height) in [(2880, 1800), (1080, 1920), (1923, 1081)] {
            let size = Size { width, height };
            // Harsh neighbouring values, so that any blending between pixels would show.
            let luma = |x: u32, y: u32| 16 + ((x * 97 + y * 61) % 220) as u8;
            let pixels = render(&gpu, &synthetic(&gpu, size, luma), size);
            for (i, pixel) in pixels.iter().enumerate() {
                let (x, y) = (i as u32 % width, i as u32 / width);
                let grey = f32::from(luma(x, y) - 16) * 255.0 / 219.0;
                for channel in &pixel[..3] {
                    // Chroma 128 is exactly neutral, so only rounding may differ.
                    let error = (f32::from(*channel) - grey).abs();
                    assert!(error <= 1.0, "{x},{y}: {pixel:?} vs {grey}");
                }
            }
        }
    }

    #[test]
    fn scaling_never_shows_padding_or_other_slices() {
        let gpu = Gpu::for_display(0).unwrap();
        let source = Size {
            width: 1277,
            height: 719,
        };
        let frame = synthetic(&gpu, source, |_, _| 235);
        for (width, height) in [(1920, 1080), (801, 603), (400, 1000), (2, 2), (1, 900)] {
            let target = Size { width, height };
            let (left, top, shown) = fit(source, target);
            let pixels = render(&gpu, &frame, target);
            for (i, pixel) in pixels.iter().enumerate() {
                let (x, y) = (i as u32 % width, i as u32 / width);
                let inside = (left..left + shown.width).contains(&x)
                    && (top..top + shown.height).contains(&y);
                let expected = if inside { [255; 4] } else { [0, 0, 0, 255] };
                assert_eq!(*pixel, expected, "{x},{y} in {target:?}");
            }
        }
    }

    #[test]
    fn an_overlay_is_copied_exactly_and_touches_nothing_else() {
        let gpu = Gpu::for_display(0).unwrap();
        let size = Size {
            width: 501,
            height: 303,
        };
        let frame = synthetic(&gpu, size, |x, y| 16 + ((x * 97 + y * 61) % 220) as u8);
        let plain = render(&gpu, &frame, size);
        // Two pictures: one inside, and one that sticks out on the right and below.
        for (width, height, at) in [(77, 41, (13, 9)), (300, 200, (400, 250))] {
            let picture = Size { width, height };
            let color = |x: u32, y: u32| match (x + y) % 3 {
                0 => [0; 4],
                1 => [(x % 251) as u8, (y % 251) as u8, 7, 255],
                _ => [40, 20, 60, 128],
            };
            let pixels: Vec<u8> = (0..width * height)
                .flat_map(|i| color(i % width, i / width))
                .collect();
            let overlay = Overlay::new(&gpu, &pixels, picture, at).unwrap();
            let seen = render_with(&gpu, &frame, Some(&overlay), size);
            for (i, (seen, below)) in seen.iter().zip(&plain).enumerate() {
                let (x, y) = (i as u32 % size.width, i as u32 / size.width);
                let inside =
                    (at.0..at.0 + width).contains(&x) && (at.1..at.1 + height).contains(&y);
                let over = if inside {
                    color(x - at.0, y - at.1)
                } else {
                    [0; 4]
                };
                for channel in 0..3 {
                    let rest = f32::from(255 - over[3]) / 255.0;
                    let expected = f32::from(over[channel]) + f32::from(below[channel]) * rest;
                    let error = (f32::from(seen[channel]) - expected).abs();
                    assert!(error <= 1.0, "{x},{y}: {seen:?}, expected {expected}");
                }
            }
        }
    }

    #[test]
    fn an_overlay_needs_all_of_its_pixels() {
        let gpu = Gpu::for_display(0).unwrap();
        let size = |width, height| Size { width, height };
        assert!(Overlay::new(&gpu, &[0; 15], size(2, 2), (0, 0)).is_err());
        assert!(Overlay::new(&gpu, &[], size(0, 2), (0, 0)).is_err());
        assert!(Overlay::new(&gpu, &[0; 16], size(2, 2), (0, 0)).is_ok());
    }

    #[test]
    fn colours_survive_the_whole_path() {
        let gpu = Gpu::for_display(0).unwrap();
        let size = Size {
            width: 640,
            height: 360,
        };
        let graph = ["red", "0x00ff00", "blue", "white", "black"]
            .iter()
            .enumerate()
            .map(|(i, colour)| format!("color={colour}:s=128x360:r=30,format=gbrp[c{i}];"))
            .collect::<String>()
            + "[c0][c1][c2][c3][c4]hstack=5,scale=out_color_matrix=bt709:out_range=tv";
        for codec in [Codec::Hevc, Codec::Av1] {
            let mut decoder = Decoder::new(&gpu, codec).unwrap();
            for unit in &clip(codec, &graph, 3) {
                let frame = decoder.decode(&encoded(unit, size, 0)).unwrap();
                let pixels = render(&gpu, &frame, size);
                let expected = [
                    [0, 0, 255],
                    [0, 255, 0],
                    [255, 0, 0],
                    [255, 255, 255],
                    [0, 0, 0],
                ];
                for (i, colour) in expected.iter().enumerate() {
                    let seen = pixels[180 * 640 + 64 + i * 128];
                    for (a, b) in seen.iter().zip(colour) {
                        assert!(a.abs_diff(*b) <= 6, "{codec:?} {i}: {seen:?} vs {colour:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn fit_keeps_shape_and_centres() {
        let size = |width, height| Size { width, height };
        assert_eq!(
            fit(size(2560, 1440), size(2560, 1440)),
            (0, 0, size(2560, 1440))
        );
        assert_eq!(
            fit(size(2560, 1440), size(2880, 1800)),
            (0, 90, size(2880, 1620))
        );
        assert_eq!(
            fit(size(1080, 1920), size(2880, 1800)),
            (933, 0, size(1013, 1800))
        );
        assert_eq!(fit(size(8192, 1), size(100, 100)), (0, 49, size(100, 1)));
    }

    #[test]
    fn presents_through_resize_and_minimise() {
        use windows::Win32::UI::WindowsAndMessaging::*;
        let gpu = Gpu::for_display(0).unwrap();
        let source = Size {
            width: 320,
            height: 200,
        };
        let frame = synthetic(&gpu, source, |x, _| 16 + (x % 200) as u8);
        for mode in [PresentMode::Immediate, PresentMode::Vsync] {
            // SAFETY: "STATIC" is a built-in window class, so no procedure of ours is involved.
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                    windows::core::w!("STATIC"),
                    None,
                    WS_POPUP | WS_VISIBLE,
                    0,
                    0,
                    320,
                    200,
                    None,
                    None,
                    None,
                    None,
                )
            }
            .unwrap();
            let mut presenter = Presenter::new(&gpu, hwnd, mode).unwrap();
            // With V-sync, a busy or hidden display may take a while to accept a frame.
            let is_shown = |presenter: &mut Presenter, frame, may_wait: bool| {
                let tries = if mode == PresentMode::Vsync && may_wait {
                    20
                } else {
                    1
                };
                (0..tries).any(|_| presenter.present_with(frame, None).unwrap().is_some())
            };
            for (width, height) in [(320, 200), (411, 173), (0, 0), (100, 333)] {
                // SAFETY: a live window owned by this thread.
                unsafe { SetWindowPos(hwnd, None, 0, 0, width, height, SWP_NOACTIVATE) }.unwrap();
                for _ in 0..5 {
                    let shown = is_shown(&mut presenter, Some(&frame), width > 0);
                    assert_eq!(shown, width > 0, "{width}x{height}");
                }
                // The overlay can also change while there is no frame.
                assert_eq!(is_shown(&mut presenter, None, width > 0), width > 0);
                if width > 0 {
                    let (width, height) = (width as u32, height as u32);
                    assert_eq!(presenter.size, Size { width, height });
                }
            }
            drop(presenter);
            // SAFETY: a live window owned by this thread, no longer used by a swapchain.
            unsafe { DestroyWindow(hwnd) }.unwrap();
        }
    }
}
