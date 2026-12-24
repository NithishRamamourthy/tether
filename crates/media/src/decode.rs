//! D3D11VA hardware decoding.

use crate::{Codec, DecodedFrame, EncodedFrame, Gpu, Result};

pub struct Decoder {}

impl Decoder {
    pub fn new(_gpu: &Gpu, _codec: Codec) -> Result<Self> {
        todo!("T4")
    }

    /// Decodes one access unit and returns its frame without waiting for another.
    pub fn decode(&mut self, _frame: &EncodedFrame) -> Result<DecodedFrame> {
        todo!("T4")
    }
}
