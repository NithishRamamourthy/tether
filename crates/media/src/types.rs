use crate::clock::Ns;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    Hevc,
    Av1,
}

/// When each stage finished, on the [`crate::clock`] timeline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameTimes {
    /// Windows composed the desktop image.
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

/// A BGRA8 texture owned by the capturer, valid until its next `next_frame` call.
pub struct CapturedFrame {
    pub texture: ID3D11Texture2D,
    pub size: Size,
    pub id: u64,
    pub times: FrameTimes,
}

pub struct EncodedFrame {
    /// One complete access unit: Annex B for HEVC, OBUs for AV1.
    pub data: Vec<u8>,
    pub keyframe: bool,
    /// Visible size. The coded size may be padded to satisfy the codec.
    pub size: Size,
    pub id: u64,
    pub times: FrameTimes,
}

/// An NV12 slice of the decoder's texture array. Dropping it returns the slice to the pool.
pub struct DecodedFrame {
    pub texture: ID3D11Texture2D,
    pub array_index: u32,
    /// Visible size, at the texture's top-left corner.
    pub size: Size,
    pub id: u64,
    pub times: FrameTimes,
    pub(crate) _frame: crate::ff::Frame,
}
