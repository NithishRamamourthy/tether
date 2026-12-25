//! Opus sound, in slices short enough to add little delay.

use crate::ff::{CodecContext, Frame, Packet, check};
use crate::{MediaError, Result};
use ffmpeg_sys_next as sys;
use std::ffi::{CStr, c_int};
use std::ptr;

pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
/// Moments per slice: 5 ms.
pub const SLICE_FRAMES: usize = 240;
/// Interleaved samples per slice.
pub const SLICE_SAMPLES: usize = SLICE_FRAMES * CHANNELS;
const BITRATE: i64 = 160_000;

pub struct Encoder {
    codec: CodecContext,
    packet: Packet,
    input: Frame,
    next_pts: i64,
}

impl Encoder {
    pub fn new() -> Result<Self> {
        // SAFETY: a NUL-terminated name. The returned codec is static.
        let codec = open(unsafe { sys::avcodec_find_encoder_by_name(c"libopus".as_ptr()) })?;
        // The low-delay mode looks ahead 2.5 ms instead of 6.5. Keep every slice small enough
        // that a packet can hold two.
        for (name, value) in [
            (c"application", c"lowdelay"),
            (c"frame_duration", c"5"),
            (c"vbr", c"constrained"),
        ] {
            // SAFETY: the context is live, and both strings are NUL-terminated.
            check("av_opt_set", unsafe {
                sys::av_opt_set((*codec.0).priv_data, name.as_ptr(), value.as_ptr(), 0)
            })?;
        }
        let input = Frame::new()?;
        // SAFETY: the context is configured before it is opened, and so is the blank frame
        // before its buffer is allocated. Both are ours alone.
        unsafe {
            (*codec.0).bit_rate = BITRATE;
            check(
                "avcodec_open2",
                sys::avcodec_open2(codec.0, ptr::null(), ptr::null_mut()),
            )?;
            let f = &mut *input.as_ptr();
            f.nb_samples = SLICE_FRAMES as c_int;
            f.format = sys::AVSampleFormat::AV_SAMPLE_FMT_FLT as c_int;
            f.sample_rate = SAMPLE_RATE as c_int;
            sys::av_channel_layout_default(&mut f.ch_layout, CHANNELS as c_int);
            check("av_frame_get_buffer", sys::av_frame_get_buffer(f, 0))?;
        }
        Ok(Self {
            codec,
            packet: Packet::new()?,
            input,
            next_pts: 0,
        })
    }

    /// Compresses one slice of interleaved samples.
    pub fn encode(&mut self, slice: &[f32; SLICE_SAMPLES]) -> Result<Vec<u8>> {
        // SAFETY: after `av_frame_make_writable`, the frame's buffer is ours and holds one
        // slice. A received packet holds `size` readable bytes until it is reused.
        unsafe {
            let input = self.input.as_ptr();
            check("av_frame_make_writable", sys::av_frame_make_writable(input))?;
            ptr::copy_nonoverlapping(slice.as_ptr(), (*input).data[0].cast(), SLICE_SAMPLES);
            (*input).pts = self.next_pts;
            self.next_pts += SLICE_FRAMES as i64;
            check(
                "avcodec_send_frame",
                sys::avcodec_send_frame(self.codec.0, input),
            )?;
            check(
                "avcodec_receive_packet",
                sys::avcodec_receive_packet(self.codec.0, self.packet.0),
            )?;
            let packet = &*self.packet.0;
            Ok(std::slice::from_raw_parts(packet.data, packet.size as usize).to_vec())
        }
    }
}

pub struct Decoder {
    codec: CodecContext,
    packet: Packet,
    output: Frame,
}

impl Decoder {
    pub fn new() -> Result<Self> {
        // SAFETY: a NUL-terminated name. The returned codec is static.
        let codec = open(unsafe { sys::avcodec_find_decoder_by_name(c"libopus".as_ptr()) })?;
        // SAFETY: the context is live and configured.
        unsafe {
            (*codec.0).request_sample_fmt = sys::AVSampleFormat::AV_SAMPLE_FMT_FLT;
            check(
                "avcodec_open2",
                sys::avcodec_open2(codec.0, ptr::null(), ptr::null_mut()),
            )?;
        }
        Ok(Self {
            codec,
            packet: Packet::new()?,
            output: Frame::new()?,
        })
    }

    /// Returns interleaved samples. An error leaves the decoder usable.
    pub fn decode(&mut self, data: &[u8]) -> Result<Vec<f32>> {
        // FFmpeg would take an empty packet for the end of the stream.
        if data.is_empty() {
            return Err(MediaError::Unsupported("empty sound packet".into()));
        }
        self.packet.fill(data, sys::AV_NOPTS_VALUE)?;
        // SAFETY: all objects are live. A received frame in this format has one plane with
        // `nb_samples` samples for each of the channels.
        unsafe {
            check(
                "avcodec_send_packet",
                sys::avcodec_send_packet(self.codec.0, self.packet.0),
            )?;
            let frame = self.output.as_ptr();
            check(
                "avcodec_receive_frame",
                sys::avcodec_receive_frame(self.codec.0, frame),
            )?;
            let frame = &*frame;
            if frame.format != sys::AVSampleFormat::AV_SAMPLE_FMT_FLT as c_int
                || frame.ch_layout.nb_channels != CHANNELS as c_int
            {
                return Err(MediaError::Unsupported("unexpected sound format".into()));
            }
            let len = frame.nb_samples as usize * CHANNELS;
            Ok(std::slice::from_raw_parts(frame.data[0].cast::<f32>(), len).to_vec())
        }
    }
}

fn open(codec: *const sys::AVCodec) -> Result<CodecContext> {
    if codec.is_null() {
        let name: &CStr = c"libopus";
        return Err(MediaError::Unsupported(format!(
            "{} is missing from this FFmpeg",
            name.to_string_lossy()
        )));
    }
    let context = CodecContext::new(codec)?;
    // SAFETY: the context is live and ours alone.
    unsafe {
        let c = &mut *context.0;
        c.sample_rate = SAMPLE_RATE as c_int;
        c.sample_fmt = sys::AVSampleFormat::AV_SAMPLE_FMT_FLT;
        c.time_base = sys::AVRational {
            num: 1,
            den: SAMPLE_RATE as c_int,
        };
        sys::av_channel_layout_default(&mut c.ch_layout, CHANNELS as c_int);
    }
    Ok(context)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_survives_with_little_delay() {
        let (mut encoder, mut decoder) = (Encoder::new().unwrap(), Decoder::new().unwrap());
        let tone = |n: usize| (n as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5;
        let (mut largest, mut out) = (0, Vec::new());
        for slice in 0..200 {
            let samples: [f32; SLICE_SAMPLES] = std::array::from_fn(|i| {
                let n = slice * SLICE_FRAMES + i / 2;
                // The right channel stays silent.
                if i % 2 == 0 { tone(n) } else { 0.0 }
            });
            let packet = encoder.encode(&samples).unwrap();
            largest = largest.max(packet.len());
            let decoded = decoder.decode(&packet).unwrap();
            assert_eq!(decoded.len(), SLICE_SAMPLES);
            out.extend(decoded);
        }
        assert!(largest <= 400, "{largest}");
        // Find the delay at which the output matches best.
        let error = |delay: usize| -> f32 {
            (5000..9000)
                .map(|n| (out[n * 2] - tone(n - delay)).abs())
                .sum::<f32>()
                / 4000.0
        };
        let best = (0..100)
            .min_by(|&a, &b| error(a).total_cmp(&error(b)))
            .unwrap();
        assert!(error(best) < 0.02, "{} at {best}", error(best));
        let right: f32 = (5000..9000).map(|n| out[n * 2 + 1].abs()).sum::<f32>() / 4000.0;
        assert!(right < 0.01, "{right}");
    }

    #[test]
    fn rubbish_is_an_error_and_does_no_lasting_harm() {
        let (mut encoder, mut decoder) = (Encoder::new().unwrap(), Decoder::new().unwrap());
        assert!(decoder.decode(&[]).is_err());
        for len in 1..300usize {
            let bytes: Vec<u8> = (0..len).map(|i| (i * 37 + len * 101) as u8).collect();
            let _ = decoder.decode(&bytes);
        }
        let packet = encoder.encode(&[0.1; SLICE_SAMPLES]).unwrap();
        assert_eq!(decoder.decode(&packet).unwrap().len(), SLICE_SAMPLES);
    }
}
