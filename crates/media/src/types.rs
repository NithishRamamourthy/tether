use stream::picture::{FrameTimes, Size};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;

/// A BGRA8 texture owned by the capturer, valid until its next `next_frame` call.
#[derive(Clone)]
pub struct CapturedFrame {
    pub texture: ID3D11Texture2D,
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
