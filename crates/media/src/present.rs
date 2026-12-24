//! Low-latency presentation of decoded frames.

use crate::clock::Ns;
use crate::{DecodedFrame, Gpu, Result};
use windows::Win32::Foundation::HWND;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentMode {
    /// Show frames at once. May tear.
    Immediate,
    /// Wait for the display's refresh. Never tears.
    Vsync,
}

pub struct Presenter {}

impl Presenter {
    /// Draws into `hwnd`, which must outlive the presenter.
    pub fn new(_gpu: &Gpu, _hwnd: HWND, _mode: PresentMode) -> Result<Self> {
        todo!("T4")
    }

    /// Scales the frame to the window, keeping its aspect ratio. Returns when `Present` returned.
    pub fn present(&mut self, _frame: &DecodedFrame) -> Result<Ns> {
        todo!("T4")
    }
}
