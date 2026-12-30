use stream::picture::{FrameTimes, Size};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;

/// How a stream differs from the usual 8-bit one, whose colours have half the resolution.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    /// 10-bit BT.2020 with PQ. The frames have to be HDR too.
    pub hdr: bool,
    /// Colours in the full resolution, for text. Twice the pixels for encoder and decoder.
    pub sharp: bool,
}

/// A texture owned by the capturer, valid until its next `next_frame` call. BGRA8, or linear
/// 16-bit floats if it is HDR.
#[derive(Clone)]
pub struct CapturedFrame {
    pub texture: ID3D11Texture2D,
    pub size: Size,
    pub hdr: bool,
    pub id: u64,
    pub times: FrameTimes,
}

/// An NV12 or, for HDR, P010 slice of the decoder's texture array. Dropping it returns the slice to the pool.
pub struct DecodedFrame {
    pub texture: ID3D11Texture2D,
    pub array_index: u32,
    /// Visible size, at the texture's top-left corner.
    pub size: Size,
    pub hdr: bool,
    /// The size of each half, if the picture is made of two. See `encode/look.hlsl`.
    pub halves: Option<Size>,
    pub id: u64,
    pub times: FrameTimes,
    pub(crate) _frame: crate::ff::Frame,
}
