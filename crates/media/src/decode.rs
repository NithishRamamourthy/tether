//! D3D11VA hardware decoding.

use crate::ff::{self, Buffer, D3d11DeviceContext, Frame, check};
use crate::{Codec, DecodedFrame, EncodedFrame, Gpu, MediaError, Result, clock};
use ffmpeg_sys_next as sys;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC};
use windows::core::Interface;

/// Surfaces beyond the codec's reference frames: one on screen, one waiting, two spare.
const EXTRA_SURFACES: i32 = 4;

/// Larger than any D3D11 decoder supports. Bounds what a hostile stream can make us allocate.
const MAX_PIXELS: i64 = 8192 * 8192;

pub struct Decoder {
    // Declared before `_device`: the codec must be freed while our reference is alive.
    codec: Context,
    packet: Packet,
    _device: Buffer,
    gpu: Gpu,
    /// False if the driver cannot sample decoder surfaces, so each frame needs one GPU copy.
    zero_copy: bool,
    /// Set at start and after any error: only a keyframe can be decoded correctly next.
    needs_keyframe: bool,
    /// Tags each access unit, so a frame can be matched to the packet it came from.
    sequence: i64,
}

impl Decoder {
    pub fn new(gpu: &Gpu, codec: Codec) -> Result<Self> {
        let zero_copy = can_sample_decoder_surfaces(gpu);
        Self::with_sharing(gpu, codec, zero_copy)
    }

    fn with_sharing(gpu: &Gpu, codec: Codec, zero_copy: bool) -> Result<Self> {
        let device = ff::hw_device(gpu)?;
        if zero_copy {
            // SAFETY: `hw_device` returns an initialised D3D11VA context, whose `hwctx` has this
            // layout. FFmpeg adds these flags to every surface pool it creates from the device.
            unsafe {
                let context = (*device.as_ptr()).data.cast::<sys::AVHWDeviceContext>();
                (*(*context).hwctx.cast::<D3d11DeviceContext>()).bind_flags =
                    D3D11_BIND_SHADER_RESOURCE.0 as u32;
            }
        }
        Ok(Self {
            codec: Context::open(codec, &device)?,
            packet: Packet::new()?,
            _device: device,
            gpu: gpu.clone(),
            zero_copy,
            needs_keyframe: true,
            sequence: 0,
        })
    }

    /// Decodes one access unit and returns its frame without waiting for another.
    ///
    /// After an error, every call fails until it is given a keyframe. The codec cannot always
    /// tell that an earlier access unit was lost, so the caller must also ask for a keyframe
    /// when it knows of a gap.
    ///
    /// `times.decoded` is when the driver accepted the work. The GPU may still be decoding then;
    /// anything that samples the texture waits for it on the GPU. Measuring the true decode time
    /// needs a readback, as `examples/play.rs --wait-gpu` does.
    pub fn decode(&mut self, frame: &EncodedFrame) -> Result<DecodedFrame> {
        if self.needs_keyframe {
            if !frame.keyframe {
                return Err(invalid("waiting for a keyframe"));
            }
            self.codec.flush();
        }
        // Assume failure, so that every early return below leaves the flag set.
        self.needs_keyframe = true;
        let decoded = self.decode_one(frame)?;
        self.needs_keyframe = false;
        Ok(decoded)
    }

    fn decode_one(&mut self, frame: &EncodedFrame) -> Result<DecodedFrame> {
        // FFmpeg reads an empty packet as "end of stream" and would refuse all later input.
        if frame.data.is_empty() {
            return Err(invalid("empty access unit"));
        }
        self.sequence += 1;
        self.packet.fill(&frame.data, self.sequence)?;
        // SAFETY: both objects are live, and the packet owns padded data.
        let sent = unsafe { sys::avcodec_send_packet(self.codec.0, self.packet.0) };
        check("avcodec_send_packet", sent)?;

        // Drain fully, so that nothing can queue up inside the codec.
        let mut output = None;
        while let Some(candidate) = self.codec.receive()? {
            // SAFETY: the frame is live and was just filled in.
            if unsafe { (*candidate.as_ptr()).pts } == self.sequence {
                output = Some(candidate);
            }
        }
        let output = output.ok_or_else(|| invalid("the access unit produced no frame"))?;
        self.wrap(output, frame)
    }

    fn wrap(&self, output: Frame, source: &EncodedFrame) -> Result<DecodedFrame> {
        // SAFETY: the codec filled in this frame and we own it.
        let raw = unsafe { &*output.as_ptr() };
        if raw.flags & sys::AV_FRAME_FLAG_CORRUPT != 0 || raw.decode_error_flags != 0 {
            return Err(invalid("the access unit is damaged"));
        }
        if raw.format != sys::AVPixelFormat::AV_PIX_FMT_D3D11 as i32 {
            return Err(MediaError::Unsupported("software decoding".into()));
        }
        let size = source.size;
        if size.width == 0
            || size.height == 0
            || size.width > raw.width.max(0) as u32
            || size.height > raw.height.max(0) as u32
        {
            return Err(invalid("the stated size does not fit the decoded picture"));
        }
        let surface = raw.data[0].cast();
        // SAFETY: for AV_PIX_FMT_D3D11, data[0] is an ID3D11Texture2D the frame keeps alive.
        // Cloning takes our own reference.
        let texture = unsafe { ID3D11Texture2D::from_raw_borrowed(&surface) }
            .ok_or_else(|| invalid("the decoder returned no texture"))?
            .clone();
        let array_index = raw.data[1] as usize as u32;

        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: a live texture and a valid local.
        unsafe { texture.GetDesc(&mut desc) };
        if desc.Format != DXGI_FORMAT_NV12 {
            return Err(MediaError::Unsupported("only 8-bit 4:2:0 video".into()));
        }
        let (texture, array_index) = if self.zero_copy {
            (texture, array_index)
        } else {
            (self.copy_slice(&texture, array_index, desc)?, 0)
        };
        let mut times = source.times;
        times.decoded = clock::now();
        Ok(DecodedFrame {
            texture,
            array_index,
            size,
            id: source.id,
            times,
            _frame: output,
        })
    }

    /// The fallback for drivers without samplable decoder surfaces.
    fn copy_slice(
        &self,
        source: &ID3D11Texture2D,
        slice: u32,
        mut desc: D3D11_TEXTURE2D_DESC,
    ) -> Result<ID3D11Texture2D> {
        desc.ArraySize = 1;
        desc.BindFlags = D3D11_BIND_SHADER_RESOURCE.0 as u32;
        desc.MiscFlags = 0;
        let mut copy = None;
        // SAFETY: valid descriptor and out-parameter. Both textures have one mip level and the
        // same size and format, so `slice` is the source subresource index.
        unsafe {
            self.gpu
                .device
                .CreateTexture2D(&desc, None, Some(&mut copy))?;
            let copy = copy.ok_or_else(|| invalid("D3D11 returned no texture"))?;
            self.gpu
                .context
                .CopySubresourceRegion(&copy, 0, 0, 0, 0, source, slice, None);
            Ok(copy)
        }
    }
}

fn invalid(message: &str) -> MediaError {
    MediaError::Ffmpeg {
        call: "decode",
        message: message.into(),
    }
}

/// Asks the driver for a texture array that is both a decoder target and a shader input.
fn can_sample_decoder_surfaces(gpu: &Gpu) -> bool {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: 1920,
        Height: 1088,
        MipLevels: 1,
        ArraySize: 2,
        Format: DXGI_FORMAT_NV12,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_DECODER.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture = None;
    // SAFETY: valid descriptor and out-parameter; the texture is dropped straight away.
    unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut texture)) }.is_ok()
}

/// An open `AVCodecContext`.
struct Context(*mut sys::AVCodecContext);

impl Context {
    fn open(codec: Codec, device: &Buffer) -> Result<Self> {
        // By name, because looking AV1 up by id can return a software library instead.
        let name = match codec {
            Codec::Hevc => c"hevc",
            Codec::Av1 => c"av1",
        };
        // SAFETY: the name is NUL-terminated. The context is private to us until it is opened,
        // and `Context` frees it on every path after allocation.
        unsafe {
            let decoder = sys::avcodec_find_decoder_by_name(name.as_ptr());
            if decoder.is_null() {
                return Err(MediaError::Unsupported(format!("{codec:?} decoding")));
            }
            let raw = sys::avcodec_alloc_context3(decoder);
            if raw.is_null() {
                return Err(MediaError::ffmpeg(
                    "avcodec_alloc_context3",
                    sys::AVERROR(sys::ENOMEM),
                ));
            }
            let context = Self(raw);
            (*raw).hw_device_ctx = device.new_ref();
            (*raw).get_format = Some(choose_d3d11);
            (*raw).extra_hw_frames = EXTRA_SURFACES;
            (*raw).flags |= sys::AV_CODEC_FLAG_LOW_DELAY as i32;
            (*raw).thread_count = 1; // Frame threads would each add a frame of delay.
            (*raw).err_recognition = sys::AV_EF_EXPLODE;
            (*raw).max_pixels = MAX_PIXELS;
            check(
                "avcodec_open2",
                sys::avcodec_open2(raw, decoder, std::ptr::null_mut()),
            )?;
            Ok(context)
        }
    }

    fn flush(&mut self) {
        // SAFETY: the context is open.
        unsafe { sys::avcodec_flush_buffers(self.0) }
    }

    /// Returns `None` when the codec needs more input.
    fn receive(&mut self) -> Result<Option<Frame>> {
        let frame = Frame::new()?;
        // SAFETY: the context is open and the frame is live.
        let code = unsafe { sys::avcodec_receive_frame(self.0, frame.as_ptr()) };
        if code == sys::AVERROR(sys::EAGAIN) {
            return Ok(None);
        }
        check("avcodec_receive_frame", code)?;
        Ok(Some(frame))
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: we own the context.
        unsafe { sys::avcodec_free_context(&mut self.0) }
    }
}

// SAFETY: one owner at a time uses the context, and it is not tied to the creating thread.
unsafe impl Send for Context {}

/// Picks the D3D11 format. Offering nothing else makes FFmpeg fail instead of using software.
unsafe extern "C" fn choose_d3d11(
    _context: *mut sys::AVCodecContext,
    mut offered: *const sys::AVPixelFormat,
) -> sys::AVPixelFormat {
    // SAFETY: FFmpeg passes a list terminated by AV_PIX_FMT_NONE.
    unsafe {
        while *offered != sys::AVPixelFormat::AV_PIX_FMT_NONE {
            if *offered == sys::AVPixelFormat::AV_PIX_FMT_D3D11 {
                return *offered;
            }
            offered = offered.add(1);
        }
    }
    sys::AVPixelFormat::AV_PIX_FMT_NONE
}

/// An owned `AVPacket`.
struct Packet(*mut sys::AVPacket);

impl Packet {
    fn new() -> Result<Self> {
        // SAFETY: plain allocation.
        let raw = unsafe { sys::av_packet_alloc() };
        if raw.is_null() {
            Err(MediaError::ffmpeg(
                "av_packet_alloc",
                sys::AVERROR(sys::ENOMEM),
            ))
        } else {
            Ok(Self(raw))
        }
    }

    /// Copies `data` in. `av_new_packet` adds the zeroed padding that FFmpeg's bit readers need.
    fn fill(&mut self, data: &[u8], pts: i64) -> Result<()> {
        let len = i32::try_from(data.len()).map_err(|_| invalid("oversized access unit"))?;
        // SAFETY: the packet is live, and after `av_new_packet` its data holds `len` bytes.
        unsafe {
            sys::av_packet_unref(self.0);
            check("av_new_packet", sys::av_new_packet(self.0, len))?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), (*self.0).data, data.len());
            (*self.0).pts = pts;
        }
        Ok(())
    }
}

impl Drop for Packet {
    fn drop(&mut self) {
        // SAFETY: we own the packet.
        unsafe { sys::av_packet_free(&mut self.0) }
    }
}

// SAFETY: a packet has one owner, and its buffer is atomically counted.
unsafe impl Send for Packet {}

#[cfg(test)]
#[path = "../examples/play/split.rs"]
mod split;

#[cfg(test)]
pub(crate) mod tests {
    use super::split::{self, AccessUnit};
    use super::*;
    use crate::{FrameTimes, Size, present};
    use std::path::Path;
    use std::process::Command;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Encodes an FFmpeg filter graph with a software encoder, so this runs on any machine.
    pub(crate) fn clip(codec: Codec, graph: &str, frames: u32) -> Vec<AccessUnit> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let ffmpeg =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../third_party/ffmpeg/bin/ffmpeg.exe");
        let file = std::env::temp_dir().join(format!(
            "tether-{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let encoder: &[&str] = match codec {
            Codec::Hevc => &[
                "-c:v",
                "libkvazaar",
                "-kvazaar-params",
                "preset=ultrafast,gop=0,qp=12,period=5",
                "-f",
                "hevc",
            ],
            Codec::Av1 => &[
                "-c:v",
                "libaom-av1",
                "-usage",
                "realtime",
                "-cpu-used",
                "8",
                "-lag-in-frames",
                "0",
                "-crf",
                "10",
                "-f",
                "ivf",
            ],
        };
        let output = Command::new(ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", graph])
            .args(["-frames:v", &frames.to_string(), "-pix_fmt", "yuv420p"])
            .args(["-colorspace", "bt709", "-color_range", "tv", "-g", "5"])
            .args(encoder)
            .arg(&file)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let bytes = std::fs::read(&file).unwrap();
        let _ = std::fs::remove_file(&file);
        let units = match codec {
            Codec::Hevc => split::hevc(&bytes),
            Codec::Av1 => split::ivf(&bytes),
        };
        assert_eq!(units.len(), frames as usize, "access units in the clip");
        units
    }

    pub(crate) fn encoded(unit: &AccessUnit, size: Size, id: u64) -> EncodedFrame {
        EncodedFrame {
            data: unit.data.clone(),
            keyframe: unit.keyframe,
            size,
            id,
            times: FrameTimes {
                captured: id + 1,
                ..Default::default()
            },
        }
    }

    const SMALL: Size = Size {
        width: 640,
        height: 360,
    };

    /// Frame N is a flat grey whose luma is 40 + 10 * N.
    const GREY_STEPS: &str = "color=black:s=640x360:r=30,format=yuv420p,\
                              geq=lum='40+10*N':cb=128:cr=128";

    /// The luma that `GREY_STEPS` had when this picture was made.
    fn grey_of(gpu: &Gpu, frame: &DecodedFrame) -> f32 {
        let pixels = present::tests::render(gpu, frame, frame.size);
        let [_, green, _, _] = pixels[pixels.len() / 2];
        f32::from(green) * 219.0 / 255.0 + 16.0
    }

    fn one_in_one_out(codec: Codec, zero_copy: bool) {
        let gpu = Gpu::for_display(0).unwrap();
        let mut decoder = Decoder::with_sharing(&gpu, codec, zero_copy).unwrap();
        for (n, unit) in clip(codec, GREY_STEPS, 12).iter().enumerate() {
            let id = 1000 + n as u64;
            let frame = decoder.decode(&encoded(unit, SMALL, id)).unwrap();
            assert_eq!((frame.id, frame.size), (id, SMALL));
            assert_eq!(frame.times.captured, id + 1);
            assert!(frame.times.decoded > 0);
            // The picture itself must be this one, not just its label.
            let (seen, expected) = (grey_of(&gpu, &frame), 40.0 + 10.0 * n as f32);
            assert!((seen - expected).abs() < 3.0, "{n}: {seen} vs {expected}");
        }
    }

    #[test]
    fn hevc_returns_each_frame_at_once() {
        one_in_one_out(Codec::Hevc, true);
    }

    #[test]
    fn av1_returns_each_frame_at_once() {
        one_in_one_out(Codec::Av1, true);
    }

    #[test]
    fn copy_fallback_gives_the_same_picture() {
        one_in_one_out(Codec::Hevc, false);
    }

    #[test]
    fn frames_stay_valid_while_later_ones_decode() {
        let gpu = Gpu::for_display(0).unwrap();
        let mut decoder = Decoder::new(&gpu, Codec::Hevc).unwrap();
        let mut held = std::collections::VecDeque::new();
        for (n, unit) in clip(Codec::Hevc, GREY_STEPS, 12).iter().enumerate() {
            held.push_back(decoder.decode(&encoded(unit, SMALL, n as u64)).unwrap());
            if held.len() > 3 {
                held.pop_front();
            }
            for frame in &held {
                let expected = 40.0 + 10.0 * frame.id as f32;
                assert!((grey_of(&gpu, frame) - expected).abs() < 3.0);
            }
        }
    }

    fn resolution_change(codec: Codec) {
        let gpu = Gpu::for_display(0).unwrap();
        let mut decoder = Decoder::new(&gpu, codec).unwrap();
        for (width, height) in [(640, 360), (360, 640), (1278, 718), (640, 360)] {
            // kvazaar needs multiples of 8, which also gives us a padded picture.
            let graph = format!("testsrc2=s={width}x{height}:r=30,pad=ceil(iw/8)*8:ceil(ih/8)*8");
            let size = Size { width, height };
            for (n, unit) in clip(codec, &graph, 3).iter().enumerate() {
                let frame = decoder.decode(&encoded(unit, size, n as u64)).unwrap();
                assert_eq!(frame.size, size);
            }
        }
    }

    #[test]
    fn hevc_resolution_changes_mid_stream() {
        resolution_change(Codec::Hevc);
    }

    #[test]
    fn av1_resolution_changes_mid_stream() {
        resolution_change(Codec::Av1);
    }

    fn recovers(codec: Codec, damage: impl Fn(&mut Vec<u8>)) {
        let gpu = Gpu::for_display(0).unwrap();
        let mut decoder = Decoder::new(&gpu, codec).unwrap();
        let units = clip(codec, GREY_STEPS, 12);
        assert!(!units[1].keyframe && !units[3].keyframe);
        let keyframe = (4..12).find(|&n| units[n].keyframe).unwrap();

        // Joining in the middle of a stream.
        assert!(decoder.decode(&encoded(&units[1], SMALL, 1)).is_err());
        for (n, unit) in units.iter().enumerate().take(2) {
            decoder.decode(&encoded(unit, SMALL, n as u64)).unwrap();
        }
        let mut bad = encoded(&units[2], SMALL, 2);
        damage(&mut bad.data);
        assert!(decoder.decode(&bad).is_err(), "damage went unnoticed");
        assert!(decoder.decode(&encoded(&units[3], SMALL, 3)).is_err());
        for (n, unit) in units.iter().enumerate().skip(keyframe) {
            let frame = decoder.decode(&encoded(unit, SMALL, n as u64)).unwrap();
            assert!((grey_of(&gpu, &frame) - (40.0 + 10.0 * n as f32)).abs() < 3.0);
        }
    }

    #[test]
    fn hevc_recovers_from_bad_input() {
        recovers(Codec::Hevc, Vec::clear);
        recovers(Codec::Hevc, |data| data.fill(0xff));
        recovers(Codec::Hevc, |data| data.fill(0));
        recovers(Codec::Hevc, |data| data.truncate(7));
    }

    #[test]
    fn av1_recovers_from_bad_input() {
        recovers(Codec::Av1, Vec::clear);
        recovers(Codec::Av1, |data| data.fill(0xff));
        recovers(Codec::Av1, |data| data.fill(0));
        recovers(Codec::Av1, |data| data.truncate(3));
    }

    #[test]
    fn a_lost_hevc_reference_is_an_error() {
        let gpu = Gpu::for_display(0).unwrap();
        let mut decoder = Decoder::new(&gpu, Codec::Hevc).unwrap();
        let units = clip(Codec::Hevc, GREY_STEPS, 4);
        decoder.decode(&encoded(&units[0], SMALL, 0)).unwrap();
        assert!(decoder.decode(&encoded(&units[2], SMALL, 2)).is_err());
    }

    #[test]
    fn a_size_larger_than_the_picture_is_an_error() {
        let gpu = Gpu::for_display(0).unwrap();
        let mut decoder = Decoder::new(&gpu, Codec::Hevc).unwrap();
        let units = clip(Codec::Hevc, GREY_STEPS, 1);
        let size = Size {
            width: 1920,
            height: 1080,
        };
        assert!(decoder.decode(&encoded(&units[0], size, 0)).is_err());
    }
}
