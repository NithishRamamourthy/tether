//! Desktop Duplication capture.

use crate::{CapturedFrame, Gpu, Result, Size};
use std::time::Duration;

pub enum CaptureEvent {
    Frame(CapturedFrame),
    /// Nothing on screen changed within the timeout.
    Idle,
    /// The display mode changed. Later frames have this size, so recreate the encoder.
    Resized(Size),
}

pub struct Capturer {}

impl Capturer {
    /// Captures the display that `gpu` was opened for.
    pub fn new(_gpu: &Gpu) -> Result<Self> {
        todo!("T2")
    }

    pub fn size(&self) -> Size {
        todo!("T2")
    }

    /// The display's refresh rate, rounded to whole hertz.
    pub fn refresh_hz(&self) -> u32 {
        todo!("T2")
    }

    pub fn next_frame(&mut self, _timeout: Duration) -> Result<CaptureEvent> {
        todo!("T2")
    }
}
