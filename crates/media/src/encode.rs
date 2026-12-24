//! BGRA to NV12 conversion and hardware encoding.

use crate::{CapturedFrame, Codec, EncodedFrame, Gpu, Result, Size};

#[derive(Clone, Copy, Debug)]
pub struct EncoderConfig {
    pub codec: Codec,
    pub size: Size,
    pub fps: u32,
    pub bitrate_bps: u64,
}

pub struct Encoder {}

impl Encoder {
    pub fn new(_gpu: &Gpu, _config: &EncoderConfig) -> Result<Self> {
        todo!("T3")
    }

    /// Encodes one frame and blocks until its compressed data is ready.
    pub fn encode(
        &mut self,
        _frame: &CapturedFrame,
        _force_keyframe: bool,
    ) -> Result<EncodedFrame> {
        todo!("T3")
    }
}
