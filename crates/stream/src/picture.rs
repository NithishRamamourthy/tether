//! Compressed pictures on their way, whoever made them.

use crate::clock::Ns;
use proto::wire::VideoCodec;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    Hevc,
    Av1,
    H264,
}

impl From<VideoCodec> for Codec {
    fn from(codec: VideoCodec) -> Self {
        match codec {
            VideoCodec::Hevc => Self::Hevc,
            VideoCodec::Av1 => Self::Av1,
            VideoCodec::H264 => Self::H264,
        }
    }
}

/// When each stage finished, on the [`crate::clock`] timeline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameTimes {
    /// The system composed the image.
    pub composed: Ns,
    /// The image is in a texture we own.
    pub captured: Ns,
    /// The compressed frame is in memory.
    pub encoded: Ns,
    /// The decoder returned the frame.
    pub decoded: Ns,
    /// `Present` returned.
    pub presented: Ns,
}

pub struct EncodedFrame {
    /// One complete access unit: Annex B for HEVC and H.264, OBUs for AV1.
    pub data: Vec<u8>,
    pub keyframe: bool,
    /// Visible size. The coded size may be padded to satisfy the codec.
    pub size: Size,
    pub id: u64,
    pub times: FrameTimes,
}
