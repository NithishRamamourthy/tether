//! BGRA to NV12 conversion and hardware encoding.
//!
//! The converter draws into one NV12 texture that the encoder reads in place, so no frame is
//! copied and none can queue up. AMF and NVENC take that D3D11 texture directly. Quick Sync takes
//! a QSV frame that is only a mapping of it.
//!
//! The stream is BT.709 matrix, primaries and transfer, limited range, 8-bit 4:2:0, with chroma
//! at the codecs' default position: on the even luma columns, halfway between two rows. With a
//! [`Look`] it is 10-bit HDR, or two pictures in one, or both.

mod convert;

use crate::ff::{self, Buffer, CodecContext, Frame, Packet, check};
use crate::gpu::Vendor;
use crate::{CapturedFrame, Codec, EncodedFrame, Gpu, Look, MediaError, Result, Size, clock};
use convert::Converter;
pub(crate) use convert::{compile, created};
use ffmpeg_sys_next as sys;
use std::ffi::{CStr, c_int};
use std::time::{Duration, Instant};
use std::{ptr, thread};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, ID3D11Texture2D,
};
use windows::core::Interface;

/// Far longer than any healthy encode, so reaching it means the encoder stalled.
const PACKET_TIMEOUT: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug)]
pub struct EncoderConfig {
    pub codec: Codec,
    pub size: Size,
    pub fps: u32,
    pub bitrate_bps: u64,
    pub look: Look,
}

/// 0.1 bits per pixel, kept within 10 to 150 Mbps. That is 12 Mbps for 1080p60,
/// 47 for 2880x1800 at 90 fps and 103 for 2560x1440 at 280 fps.
pub fn default_bitrate_mbps(size: Size, fps: u32) -> u32 {
    let pixels_per_second = u64::from(size.width) * u64::from(size.height) * u64::from(fps);
    ((pixels_per_second + 5_000_000) / 10_000_000).clamp(10, 150) as u32
}

pub struct Encoder {
    codec: CodecContext,
    packet: Packet,
    converter: Converter,
    /// The one input frame. It wraps the texture the converter draws into.
    input: Frame,
    name: &'static CStr,
    size: Size,
    next_pts: i64,
}

// SAFETY: FFmpeg's contexts and the encoders behind them may move between threads, as long as only
// one uses them at a time. The textures are on a device that all threads may use.
unsafe impl Send for Encoder {}

impl Encoder {
    pub fn new(gpu: &Gpu, config: &EncoderConfig) -> Result<Self> {
        let name = encoder_name(gpu.vendor, config.codec)?;
        Self::open(gpu, config, name).map_err(|error| {
            MediaError::Unsupported(format!(
                "{} on {} cannot encode {}x{} at {} fps and {} bit/s: {error}",
                name.to_string_lossy(),
                gpu.name,
                config.size.width,
                config.size.height,
                config.fps,
                config.bitrate_bps,
            ))
        })
    }

    fn open(gpu: &Gpu, config: &EncoderConfig, name: &'static CStr) -> Result<Self> {
        let Size { width, height } = config.size;
        if config.look.hdr && config.codec != Codec::Hevc {
            return Err(MediaError::Unsupported("HDR needs HEVC".into()));
        }
        // D3D11 textures end at 16384. Checking first also keeps the arithmetic below in range.
        if width == 0 || height == 0 || width > 16384 || height > 16384 {
            return Err(MediaError::Unsupported("size out of range".into()));
        }
        if config.fps == 0 || config.fps > 1000 {
            return Err(MediaError::Unsupported("frame rate out of range".into()));
        }
        if config.bitrate_bps == 0 || config.bitrate_bps > i32::MAX as u64 {
            return Err(MediaError::Unsupported("bitrate out of range".into()));
        }

        let device = ff::hw_device(gpu)?;
        let frames = texture_pool(&device, coded_size(config), config.look.hdr)?;
        let texture_frame = Frame::new()?;
        // SAFETY: `frames` is an initialised frame pool and `texture_frame` is blank.
        check("av_hwframe_get_buffer", unsafe {
            sys::av_hwframe_get_buffer(frames.as_ptr(), texture_frame.as_ptr(), 0)
        })?;
        let texture = frame_texture(&texture_frame)?;
        let converter = Converter::new(gpu, config.size, config.look, &texture)?;

        let (input, frames) = if gpu.vendor == Vendor::Intel {
            map_to_qsv(&device, &frames, &texture_frame)?
        } else {
            (texture_frame, frames)
        };
        let codec = open_codec(name, config, &input, &frames)?;
        Ok(Self {
            codec,
            packet: Packet::new()?,
            converter,
            input,
            name,
            size: config.size,
            next_pts: 0,
        })
    }

    /// FFmpeg's name for the encoder in use, such as `hevc_qsv`.
    pub fn name(&self) -> &'static str {
        self.name.to_str().unwrap_or("unknown")
    }

    /// Changes the bitrate from the next frame on. Returns false if this encoder cannot do that
    /// while running, and has to be replaced instead. Either way the next frame is a keyframe,
    /// so make few changes.
    pub fn set_bitrate(&mut self, bitrate_bps: u64) -> bool {
        // FFmpeg passes changes on to Quick Sync and NVENC only.
        let nvenc = is(self.name, "nvenc");
        if !(nvenc || is(self.name, "qsv")) || bitrate_bps == 0 || bitrate_bps > i32::MAX as u64 {
            return false;
        }
        // SAFETY: the context is open, and FFmpeg compares these fields before every frame.
        unsafe {
            let c = &mut *self.codec.0;
            c.bit_rate = bitrate_bps as i64 - 1;
            c.rc_max_rate = bitrate_bps as i64;
            if nvenc {
                c.rc_buffer_size = frame_share(bitrate_bps as i64, c.framerate.num);
            }
        }
        true
    }

    /// Encodes one frame and blocks until its compressed data is ready.
    ///
    /// The texture needs `D3D11_BIND_SHADER_RESOURCE`. The device context's state is cleared.
    pub fn encode(&mut self, frame: &CapturedFrame, force_keyframe: bool) -> Result<EncodedFrame> {
        self.converter.convert(&frame.texture)?;

        let pts = self.next_pts;
        self.next_pts += 1;
        // SAFETY: we own the frame. Nothing reads it between calls, because the previous call
        // returned only after that frame's packet was complete.
        unsafe {
            let input = self.input.as_ptr();
            (*input).pts = pts;
            (*input).pict_type = if force_keyframe || pts == 0 {
                sys::AVPictureType::AV_PICTURE_TYPE_I
            } else {
                sys::AVPictureType::AV_PICTURE_TYPE_NONE
            };
            check(
                "avcodec_send_frame",
                sys::avcodec_send_frame(self.codec.0, input),
            )?;
        }
        self.receive()?;

        // SAFETY: the packet is live, and only this call changes it.
        let packet = unsafe { &*self.packet.0 };
        if packet.pts != pts || packet.data.is_null() {
            return Err(MediaError::Ffmpeg {
                call: "avcodec_receive_packet",
                message: format!("got the packet of frame {} instead of {pts}", packet.pts),
            });
        }
        // SAFETY: a received packet holds `size` readable bytes until it is reused.
        let data = unsafe { std::slice::from_raw_parts(packet.data, packet.size as usize) };
        let data = data.to_vec();
        let keyframe = packet.flags & sys::AV_PKT_FLAG_KEY != 0;
        let mut times = frame.times;
        times.encoded = clock::now();
        Ok(EncodedFrame {
            data,
            keyframe,
            size: self.size,
            id: frame.id,
            times,
        })
    }

    /// Waits for the packet of the frame just sent.
    fn receive(&mut self) -> Result<()> {
        let deadline = Instant::now() + PACKET_TIMEOUT;
        loop {
            // SAFETY: both objects are live. The call drops the packet's previous contents.
            let code = unsafe { sys::avcodec_receive_packet(self.codec.0, self.packet.0) };
            if code != sys::AVERROR(sys::EAGAIN) {
                return check("avcodec_receive_packet", code).map(drop);
            }
            if Instant::now() >= deadline {
                return Err(MediaError::Ffmpeg {
                    call: "avcodec_receive_packet",
                    message: format!("no packet within {PACKET_TIMEOUT:?}"),
                });
            }
            thread::yield_now();
        }
    }
}

fn encoder_name(vendor: Vendor, codec: Codec) -> Result<&'static CStr> {
    match (vendor, codec) {
        (Vendor::Intel, Codec::Hevc) => Ok(c"hevc_qsv"),
        (Vendor::Amd, Codec::Hevc) => Ok(c"hevc_amf"),
        (Vendor::Amd, Codec::Av1) => Ok(c"av1_amf"),
        (Vendor::Nvidia, Codec::Hevc) => Ok(c"hevc_nvenc"),
        (Vendor::Intel, Codec::H264) => Ok(c"h264_qsv"),
        (Vendor::Amd, Codec::H264) => Ok(c"h264_amf"),
        (Vendor::Nvidia, Codec::H264) => Ok(c"h264_nvenc"),
        (Vendor::Intel | Vendor::Nvidia, Codec::Av1) => Err(MediaError::Unsupported(
            "AV1 encoding on Intel and NVIDIA; use HEVC".into(),
        )),
        (Vendor::Other(id), _) => Err(MediaError::Unsupported(format!(
            "encoding on GPU vendor {id:#06x}; only AMD, Intel and NVIDIA are supported"
        ))),
    }
}

/// Whose encoder that is, by the end of its name.
fn is(name: &CStr, maker: &str) -> bool {
    name.to_bytes().ends_with(maker.as_bytes())
}

/// 4:2:0 video has even dimensions, so an odd edge is repeated once. Two pictures in one have whole
/// blocks each, so that they share none.
fn coded_size(config: &EncoderConfig) -> Size {
    let (block, halves) = if config.look.sharp { (16, 2) } else { (2, 1) };
    Size {
        width: config.size.width.next_multiple_of(block),
        height: config.size.height.next_multiple_of(block) * halves,
    }
}

/// A pool holding a single NV12 or P010 render target, padded to whole 16-pixel blocks.
fn texture_pool(device: &Buffer, size: Size, hdr: bool) -> Result<Buffer> {
    // SAFETY: the context is freshly allocated for a D3D11VA device, so `hwctx` has the type
    // used here, and it is configured before it is initialised.
    unsafe {
        let frames = Buffer::from_raw(
            "av_hwframe_ctx_alloc",
            sys::av_hwframe_ctx_alloc(device.as_ptr()),
        )?;
        let context = (*frames.as_ptr()).data.cast::<sys::AVHWFramesContext>();
        (*context).format = sys::AVPixelFormat::AV_PIX_FMT_D3D11;
        (*context).sw_format = if hdr {
            sys::AVPixelFormat::AV_PIX_FMT_P010LE
        } else {
            sys::AVPixelFormat::AV_PIX_FMT_NV12
        };
        (*context).width = size.width.next_multiple_of(16) as c_int;
        (*context).height = size.height.next_multiple_of(16) as c_int;
        (*context).initial_pool_size = 1;
        let d3d11 = (*context).hwctx.cast::<sys::AVD3D11VAFramesContext>();
        (*d3d11).BindFlags = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;
        check(
            "av_hwframe_ctx_init",
            sys::av_hwframe_ctx_init(frames.as_ptr()),
        )?;
        Ok(frames)
    }
}

fn frame_texture(frame: &Frame) -> Result<ID3D11Texture2D> {
    // SAFETY: a D3D11 frame's `data[0]` is an ID3D11Texture2D that the frame keeps alive while
    // it is borrowed here. Cloning takes a reference of our own.
    unsafe {
        ID3D11Texture2D::from_raw_borrowed(&(*frame.as_ptr()).data[0].cast())
            .cloned()
            .ok_or_else(|| MediaError::Unsupported("FFmpeg returned no texture".into()))
    }
}

/// Wraps a D3D11 frame as a QSV frame over the same texture, and returns it with its pool.
fn map_to_qsv(device: &Buffer, frames: &Buffer, texture: &Frame) -> Result<(Frame, Buffer)> {
    let flags = sys::AV_HWFRAME_MAP_READ as c_int | sys::AV_HWFRAME_MAP_DIRECT as c_int;
    // SAFETY: all inputs are live and initialised, and each out-parameter is a valid local that
    // receives a reference we then own.
    unsafe {
        let mut raw = ptr::null_mut();
        check(
            "av_hwdevice_ctx_create_derived",
            sys::av_hwdevice_ctx_create_derived(
                &mut raw,
                sys::AVHWDeviceType::AV_HWDEVICE_TYPE_QSV,
                device.as_ptr(),
                0,
            ),
        )?;
        let qsv_device = Buffer::from_raw("av_hwdevice_ctx_create_derived", raw)?;

        let mut raw = ptr::null_mut();
        check(
            "av_hwframe_ctx_create_derived",
            sys::av_hwframe_ctx_create_derived(
                &mut raw,
                sys::AVPixelFormat::AV_PIX_FMT_QSV,
                qsv_device.as_ptr(),
                frames.as_ptr(),
                flags,
            ),
        )?;
        let qsv_frames = Buffer::from_raw("av_hwframe_ctx_create_derived", raw)?;

        let mapped = Frame::new()?;
        (*mapped.as_ptr()).format = sys::AVPixelFormat::AV_PIX_FMT_QSV as c_int;
        (*mapped.as_ptr()).hw_frames_ctx = qsv_frames.new_ref();
        check(
            "av_hwframe_map",
            sys::av_hwframe_map(mapped.as_ptr(), texture.as_ptr(), flags),
        )?;
        Ok((mapped, qsv_frames))
    }
}

fn open_codec(
    name: &CStr,
    config: &EncoderConfig,
    input: &Frame,
    frames: &Buffer,
) -> Result<CodecContext> {
    // SAFETY: `name` is NUL-terminated and the returned codec is static.
    let codec = unsafe { sys::avcodec_find_encoder_by_name(name.as_ptr()) };
    if codec.is_null() {
        return Err(MediaError::Unsupported("missing from this FFmpeg".into()));
    }
    let size = coded_size(config);
    let rate = RateControl::new(name, config);

    let context = CodecContext::new(codec)?;
    // SAFETY: the context and frame are live and exclusively ours. The context is fully
    // configured before it is opened, and it owns the frame-pool reference it is given.
    unsafe {
        let c = &mut *context.0;
        c.width = size.width as c_int;
        c.height = size.height as c_int;
        (*input.as_ptr()).width = c.width;
        (*input.as_ptr()).height = c.height;
        let pool = (*frames.as_ptr()).data.cast::<sys::AVHWFramesContext>();
        c.pix_fmt = (*pool).format;
        c.sw_pix_fmt = (*pool).sw_format;
        c.hw_frames_ctx = frames.new_ref();
        c.time_base = sys::AVRational {
            num: 1,
            den: config.fps as c_int,
        };
        c.framerate = sys::AVRational {
            num: config.fps as c_int,
            den: 1,
        };
        c.color_range = sys::AVColorRange::AVCOL_RANGE_MPEG;
        if config.look.hdr {
            c.colorspace = sys::AVColorSpace::AVCOL_SPC_BT2020_NCL;
            c.color_primaries = sys::AVColorPrimaries::AVCOL_PRI_BT2020;
            c.color_trc = sys::AVColorTransferCharacteristic::AVCOL_TRC_SMPTE2084;
        } else {
            c.colorspace = sys::AVColorSpace::AVCOL_SPC_BT709;
            c.color_primaries = sys::AVColorPrimaries::AVCOL_PRI_BT709;
            c.color_trc = sys::AVColorTransferCharacteristic::AVCOL_TRC_BT709;
        }
        c.chroma_sample_location = sys::AVChromaLocation::AVCHROMA_LOC_LEFT;
        // AMF holds back one frame without this flag.
        c.flags |= sys::AV_CODEC_FLAG_LOW_DELAY as c_int;
        c.max_b_frames = 0;
        c.bit_rate = rate.target;
        c.rc_max_rate = rate.max;
        c.rc_buffer_size = rate.buffer;
        c.gop_size = rate.gop;
    }
    set_options(&context, &options(name, config))?;
    // SAFETY: the context was allocated for this codec and is not open yet.
    check("avcodec_open2", unsafe {
        sys::avcodec_open2(context.0, codec, ptr::null_mut())
    })?;
    Ok(context)
}

/// Rate control and keyframe spacing, in FFmpeg's terms.
struct RateControl {
    target: i64,
    max: i64,
    buffer: c_int,
    gop: c_int,
}

impl RateControl {
    fn new(name: &CStr, config: &EncoderConfig) -> Self {
        let max = config.bitrate_bps as i64;
        if is(name, "qsv") {
            // `low_delay_brc` holds each frame to its share of the bitrate, but the driver only
            // honours it in VBR, which FFmpeg selects when the target is below the maximum. The
            // buffer then adds no delay. It only caps the packet, and a packet over the cap
            // fails the encode, so allow for a frame that does not compress at all.
            let Size { width, height } = coded_size(config);
            let raw_bits = width as u64 * height as u64 * if config.look.hdr { 24 } else { 12 };
            Self {
                target: max - 1,
                max,
                buffer: raw_bits.min(c_int::MAX as u64) as c_int,
                // Quick Sync's value for "never".
                gop: 65535,
            }
        } else {
            Self {
                target: max,
                max,
                buffer: frame_share(max, config.fps as c_int),
                // Each one's value for "never". To NVENC, 0 would mean "always".
                gop: if is(name, "nvenc") { c_int::MAX } else { 0 },
            }
        }
    }
}

/// One frame's share of the bitrate.
fn frame_share(bitrate_bps: i64, fps: c_int) -> c_int {
    (bitrate_bps / i64::from(fps)).max(1) as c_int
}

fn set_options(context: &CodecContext, options: &[(&CStr, &CStr)]) -> Result<()> {
    for (option, value) in options {
        // SAFETY: the context's private data is an AVOptions object, and both strings are
        // NUL-terminated.
        let code = unsafe {
            let encoder = (*context.0).priv_data;
            sys::av_opt_set(encoder, option.as_ptr(), value.as_ptr(), 0)
        };
        if code < 0 {
            return Err(MediaError::Unsupported(format!(
                "encoder option {option:?} = {value:?}: {}",
                MediaError::ffmpeg("av_opt_set", code)
            )));
        }
    }
    Ok(())
}

fn options(name: &CStr, config: &EncoderConfig) -> Vec<(&'static CStr, &'static CStr)> {
    let mut options = usual_options(name, config);
    if config.look.hdr {
        options.push((c"profile", c"main10"));
    }
    options
}

fn usual_options(name: &CStr, config: &EncoderConfig) -> Vec<(&'static CStr, &'static CStr)> {
    let h264 = config.codec == Codec::H264;
    if is(name, "nvenc") {
        let mut options = vec![
            (c"preset", c"p1"),
            (c"tune", c"ull"),
            (c"rc", c"cbr"),
            // Keeps frames nearer to their share of the bitrate, for a quick look at each first.
            (c"multipass", c"qres"),
            // Without this, FFmpeg fills all its surfaces before it hands out the first packet.
            (c"delay", c"0"),
            (c"zerolatency", c"1"),
            (c"forced-idr", c"1"),
        ];
        // The level follows the size and rate by itself. Main tier would cap the bitrate.
        options.push(if h264 {
            (c"profile", c"high")
        } else {
            (c"tier", c"high")
        });
        return options;
    }
    let mut options = vec![(c"async_depth", c"1"), (c"forced_idr", c"1")];
    if is(name, "qsv") {
        options.extend([
            (c"preset", c"veryfast"),
            (c"low_power", c"1"),
            (c"low_delay_brc", c"1"),
        ]);
        if h264 {
            options.push((c"profile", c"high"));
        }
        return options;
    }
    options.extend([
        (c"usage", c"ultralowlatency"),
        (c"quality", c"speed"),
        (c"rc", c"cbr"),
        (c"enforce_hrd", c"1"),
        (c"filler_data", c"0"),
        (c"preencode", c"0"),
        (c"preanalysis", c"0"),
        (c"level", amf_level(config)),
    ]);
    if h264 {
        options.extend([
            (c"latency", c"1"),
            (c"frame_skipping", c"0"),
            (c"profile", c"constrained_high"),
        ]);
        return options;
    }
    options.push((c"skip_frame", c"0"));
    if name == c"av1_amf" {
        options.extend([
            (c"latency", c"lowest_latency"),
            (c"header_insertion_mode", c"frame"),
            (c"bf", c"0"),
        ]);
    } else {
        options.extend([
            (c"latency", c"1"),
            (c"header_insertion_mode", c"idr"),
            // Main tier stops at 60 Mbit/s for level 5.2.
            (c"profile_tier", c"high"),
        ]);
    }
    options
}

/// AMF raises the level for the frame size but not for the frame rate. HEVC and AV1 have the
/// same limits on luma samples per second. Those of H.264 are about half as high.
fn amf_level(config: &EncoderConfig) -> &'static CStr {
    let size = coded_size(config);
    let samples = size.width as u64 * size.height as u64 * config.fps as u64;
    if config.codec == Codec::H264 {
        return match samples {
            0..=530_841_600 => c"5.2",
            530_841_601..=1_069_547_520 => c"6.0",
            1_069_547_521..=2_139_095_040 => c"6.1",
            _ => c"6.2",
        };
    }
    match samples {
        0..=1_069_547_520 => c"5.2",
        1_069_547_521..=2_139_095_040 => c"6.1",
        _ => c"6.2",
    }
}

#[cfg(test)]
mod tests;
