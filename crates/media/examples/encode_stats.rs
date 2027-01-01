//! Encodes a moving test pattern and reports encode times.
//!
//! cargo run --release -p media --example encode_stats -- --size 2880x1800 --fps 90

use media::encode::{Encoder, EncoderConfig};
use media::{CapturedFrame, Codec, FrameTimes, Gpu, Size, clock};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{PCSTR, s};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const USAGE: &str = "options (defaults shown):
  --size 2560x1440   frame size
  --fps 60           frame rate
  --mbps 50          bitrate in Mbit/s
  --codec hevc       hevc or av1
  --seconds 10       stream length
  --out PATH         output file (default: encode_stats.h265 or .obu in the temp folder)
  --keyframe-every 0 also force a keyframe every N frames
  --unpaced          encode as fast as possible";

struct Args {
    config: EncoderConfig,
    seconds: u32,
    out: PathBuf,
    keyframe_every: u64,
    unpaced: bool,
}

fn parse_args() -> Result<Args> {
    let mut args = Args {
        config: EncoderConfig {
            codec: Codec::Hevc,
            size: Size {
                width: 2560,
                height: 1440,
            },
            fps: 60,
            bitrate_bps: 50_000_000,
            look: Default::default(),
        },
        seconds: 10,
        out: PathBuf::new(),
        keyframe_every: 0,
        unpaced: false,
    };
    let mut input = std::env::args().skip(1);
    while let Some(flag) = input.next() {
        if flag == "--unpaced" {
            args.unpaced = true;
            continue;
        }
        let value = input.next().ok_or(USAGE)?;
        match flag.as_str() {
            "--size" => {
                let (width, height) = value.split_once('x').ok_or(USAGE)?;
                args.config.size = Size {
                    width: width.parse()?,
                    height: height.parse()?,
                };
            }
            "--fps" => args.config.fps = value.parse()?,
            "--mbps" => args.config.bitrate_bps = (value.parse::<f64>()? * 1e6) as u64,
            "--codec" => {
                args.config.codec = match value.as_str() {
                    "hevc" => Codec::Hevc,
                    "av1" => Codec::Av1,
                    "h264" => Codec::H264,
                    _ => return Err(USAGE.into()),
                }
            }
            "--seconds" => args.seconds = value.parse()?,
            "--out" => args.out = value.into(),
            "--keyframe-every" => args.keyframe_every = value.parse()?,
            _ => return Err(USAGE.into()),
        }
    }
    if args.out.as_os_str().is_empty() {
        args.out = std::env::temp_dir().join(match args.config.codec {
            Codec::Hevc => "encode_stats.h265",
            Codec::Av1 => "encode_stats.obu",
            Codec::H264 => "encode_stats.h264",
        });
    }
    Ok(args)
}

fn main() -> Result<()> {
    let args = parse_args()?;
    let config = args.config;
    let gpu = Gpu::for_display(0)?;
    let pattern = Pattern::new(&gpu, config.size)?;
    let mut encoder = Encoder::new(&gpu, &config)?;
    let mut out = BufWriter::new(File::create(&args.out)?);
    println!(
        "{} on {}: {}x{} at {} fps, {:.1} Mbit/s{}",
        encoder.name(),
        gpu.name,
        config.size.width,
        config.size.height,
        config.fps,
        config.bitrate_bps as f64 / 1e6,
        if args.unpaced { ", unpaced" } else { "" }
    );

    let frames = args.seconds as u64 * config.fps as u64;
    let mut encode_ms = Vec::with_capacity(frames as usize);
    let (mut bytes, mut largest, mut keyframes) = (0, 0, 0);
    let mut late = 0;
    let start = Instant::now();
    for id in 0..frames {
        if !args.unpaced {
            let due = start + Duration::from_secs_f64(id as f64 / config.fps as f64);
            if Instant::now() > due + Duration::from_millis(1) {
                late += 1;
            }
            wait_until(due);
        }
        // Drawing finishes before the clock starts, so only the encoder is measured.
        pattern.draw(id)?;
        let captured = clock::now();
        let frame = CapturedFrame {
            hdr: false,
            texture: pattern.texture.clone(),
            size: config.size,
            id,
            times: FrameTimes {
                composed: captured,
                captured,
                ..Default::default()
            },
        };
        let force = args.keyframe_every != 0 && id % args.keyframe_every == 0;
        let packet = encoder.encode(&frame, force)?;
        encode_ms.push((packet.times.encoded - captured) as f64 / 1e6);
        bytes += packet.data.len();
        largest = largest.max(packet.data.len());
        keyframes += packet.keyframe as u64;
        out.write_all(&packet.data)?;
    }
    let elapsed = start.elapsed().as_secs_f64();
    out.flush()?;

    encode_ms.sort_by(f64::total_cmp);
    if encode_ms.is_empty() {
        return Err("no frames to encode".into());
    }
    let percentile = |p: f64| encode_ms[((encode_ms.len() - 1) as f64 * p).round() as usize];
    println!("frames      {frames} ({keyframes} keyframes) in {elapsed:.2} s");
    println!("throughput  {:.1} fps", frames as f64 / elapsed);
    if !args.unpaced {
        println!("late        {late} frames started over 1 ms behind schedule");
    }
    println!(
        "packets     {:.1} KB average, {:.1} KB largest, {:.1} Mbit/s at {} fps",
        bytes as f64 / frames as f64 / 1e3,
        largest as f64 / 1e3,
        bytes as f64 * 8.0 / frames as f64 * config.fps as f64 / 1e6,
        config.fps
    );
    println!(
        "encode ms   p50 {:.2}  p95 {:.2}  p99 {:.2}  max {:.2}",
        percentile(0.50),
        percentile(0.95),
        percentile(0.99),
        percentile(1.0)
    );
    println!("written to  {}", args.out.display());
    Ok(())
}

fn wait_until(due: Instant) {
    let remaining = due.saturating_duration_since(Instant::now());
    std::thread::sleep(remaining.saturating_sub(Duration::from_millis(2)));
    while Instant::now() < due {
        std::hint::spin_loop();
    }
}

/// A desktop-like picture: scrolling text-sized detail, a moving gradient and a noisy "video".
const SHADER: &str = "
cbuffer Frame : register(b0) { uint2 size; uint frame; uint unused; };

float4 vertex(uint id : SV_VertexID) : SV_Position {
    return float4(id == 1 ? 3 : -1, id == 2 ? -3 : 1, 0, 1);
}

uint hash(uint2 p, uint seed) {
    uint h = p.x * 374761393u + p.y * 668265263u + seed * 2246822519u;
    h = (h ^ (h >> 13)) * 1274126177u;
    return h ^ (h >> 16);
}

float4 pixel(float4 position : SV_Position) : SV_Target {
    uint2 p = uint2(position.xy);
    if (p.x * 2 < size.x) {
        // Text: 1 px strokes in 8x16 cells, three pixels of scrolling per frame.
        p.y += frame * 3;
        uint2 cell = p / uint2(8, 16);
        uint2 stroke = (p % uint2(8, 16)) / uint2(1, 2);
        bool ink = stroke.x < 6 && stroke.y > 0 && stroke.y < 7 && cell.y % 8 != 0
            && hash(cell, 1) % 6 != 0 && (hash(cell, 2) >> (stroke.x + stroke.y * 5) % 32 & 1);
        float3 colour = hash(uint2(0, cell.y), 3) % 4 ? 0.1 : float3(0.0, 0.3, 0.8);
        return float4(ink ? colour : 0.97, 1);
    }
    if (p.y * 2 < size.y) {
        float2 uv = position.xy / size;
        float t = frame * 0.03;
        return float4(0.5 + 0.5 * sin(float3(uv.x * 9 + t, uv.y * 11 - t, (uv.x + uv.y) * 7 + t)), 1);
    }
    // Film grain over blocks that move sideways.
    uint2 block = (p + uint2(frame * 5, 0)) / 48;
    float3 colour = float3(hash(block, 4) % 256, hash(block, 5) % 256, hash(block, 6) % 256) / 255;
    float grain = (hash(p, frame) % 32) / 255.0;
    return float4(colour * 0.85 + grain, 1);
}
";

struct Pattern {
    context: ID3D11DeviceContext,
    texture: ID3D11Texture2D,
    target: ID3D11RenderTargetView,
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    constants: ID3D11Buffer,
    done: ID3D11Query,
    size: Size,
}

impl Pattern {
    fn new(gpu: &Gpu, size: Size) -> Result<Self> {
        let vertex_code = compile(s!("vertex"), s!("vs_5_0"))?;
        let pixel_code = compile(s!("pixel"), s!("ps_5_0"))?;
        let texture_desc = D3D11_TEXTURE2D_DESC {
            Width: size.width,
            Height: size.height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            ..Default::default()
        };
        let buffer_desc = D3D11_BUFFER_DESC {
            ByteWidth: 16,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        let query_desc = D3D11_QUERY_DESC {
            Query: D3D11_QUERY_EVENT,
            MiscFlags: 0,
        };
        let device = &gpu.device;
        let (mut texture, mut target, mut vertex) = (None, None, None);
        let (mut pixel, mut constants, mut done) = (None, None, None);
        // SAFETY: the descriptions and bytecode are valid, and every out-parameter is a local.
        unsafe {
            device.CreateTexture2D(&texture_desc, None, Some(&mut texture))?;
            let texture = texture.as_ref().ok_or("no texture")?;
            device.CreateRenderTargetView(texture, None, Some(&mut target))?;
            device.CreateVertexShader(&vertex_code, None, Some(&mut vertex))?;
            device.CreatePixelShader(&pixel_code, None, Some(&mut pixel))?;
            device.CreateBuffer(&buffer_desc, None, Some(&mut constants))?;
            device.CreateQuery(&query_desc, Some(&mut done))?;
        }
        Ok(Self {
            context: gpu.context.clone(),
            texture: texture.ok_or("no texture")?,
            target: target.ok_or("no render target")?,
            vertex: vertex.ok_or("no vertex shader")?,
            pixel: pixel.ok_or("no pixel shader")?,
            constants: constants.ok_or("no constant buffer")?,
            done: done.ok_or("no query")?,
            size,
        })
    }

    /// Draws one frame and waits until the GPU has finished it.
    fn draw(&self, frame: u64) -> Result<()> {
        let constants = [self.size.width, self.size.height, frame as u32, 0];
        let viewport = D3D11_VIEWPORT {
            Width: self.size.width as f32,
            Height: self.size.height as f32,
            MaxDepth: 1.0,
            ..Default::default()
        };
        // SAFETY: every object belongs to this context's device, and `constants` has the 16 bytes
        // the buffer holds. A null result pointer is allowed when only the status matters.
        unsafe {
            let context = &self.context;
            context.UpdateSubresource(&self.constants, 0, None, constants.as_ptr().cast(), 0, 0);
            context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.pixel, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            context.RSSetViewports(Some(&[viewport]));
            context.OMSetRenderTargets(Some(&[Some(self.target.clone())]), None);
            context.Draw(3, 0);
            context.OMSetRenderTargets(None, None);
            context.End(&self.done);
            let mut finished = 0i32;
            while finished == 0 {
                context.GetData(&self.done, Some((&raw mut finished).cast()), 4, 0)?;
            }
        }
        Ok(())
    }
}

fn compile(entry: PCSTR, target: PCSTR) -> Result<Vec<u8>> {
    let mut code: Option<ID3DBlob> = None;
    // SAFETY: the source pointer and length describe a static string, and the blob is read only
    // within its stated size while it is alive.
    unsafe {
        D3DCompile(
            SHADER.as_ptr().cast(),
            SHADER.len(),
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
        let code = code.ok_or("no shader bytecode")?;
        let bytes = code.GetBufferPointer().cast::<u8>();
        Ok(std::slice::from_raw_parts(bytes, code.GetBufferSize()).to_vec())
    }
}
