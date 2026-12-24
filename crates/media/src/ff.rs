//! Owning wrappers for the few FFmpeg objects shared by the encoder and decoder.
#![allow(dead_code)] // Remove once both users have landed.

use crate::{Gpu, MediaError, Result};
use ffmpeg_sys_next as sys;
use std::ffi::c_void;
use windows::core::Interface;

/// Mirrors `AVD3D11VADeviceContext` from libavutil/hwcontext_d3d11va.h, which the bindings omit.
#[repr(C)]
pub(crate) struct D3d11DeviceContext {
    pub device: *mut c_void,
    pub device_context: *mut c_void,
    pub video_device: *mut c_void,
    pub video_context: *mut c_void,
    pub lock: Option<unsafe extern "C" fn(*mut c_void)>,
    pub unlock: Option<unsafe extern "C" fn(*mut c_void)>,
    pub lock_ctx: *mut c_void,
    pub bind_flags: u32,
    pub misc_flags: u32,
}

/// Turns a negative FFmpeg return code into an error.
pub(crate) fn check(call: &'static str, code: i32) -> Result<i32> {
    if code < 0 {
        Err(MediaError::ffmpeg(call, code))
    } else {
        Ok(code)
    }
}

/// An owned `AVBufferRef`.
pub(crate) struct Buffer(*mut sys::AVBufferRef);

impl Buffer {
    /// # Safety
    /// `raw` must be null or a reference the caller hands over.
    pub unsafe fn from_raw(call: &'static str, raw: *mut sys::AVBufferRef) -> Result<Self> {
        if raw.is_null() {
            Err(MediaError::ffmpeg(call, sys::AVERROR(sys::ENOMEM)))
        } else {
            Ok(Self(raw))
        }
    }

    pub fn as_ptr(&self) -> *mut sys::AVBufferRef {
        self.0
    }

    /// Returns a new reference for FFmpeg to own.
    pub fn new_ref(&self) -> *mut sys::AVBufferRef {
        // SAFETY: self.0 is a live reference.
        unsafe { sys::av_buffer_ref(self.0) }
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        // SAFETY: we own exactly one reference.
        unsafe { sys::av_buffer_unref(&mut self.0) }
    }
}

// SAFETY: AVBufferRef uses atomic reference counts.
unsafe impl Send for Buffer {}

/// An owned `AVFrame`.
pub(crate) struct Frame(*mut sys::AVFrame);

impl Frame {
    pub fn new() -> Result<Self> {
        // SAFETY: plain allocation.
        let raw = unsafe { sys::av_frame_alloc() };
        if raw.is_null() {
            Err(MediaError::ffmpeg(
                "av_frame_alloc",
                sys::AVERROR(sys::ENOMEM),
            ))
        } else {
            Ok(Self(raw))
        }
    }

    pub fn as_ptr(&self) -> *mut sys::AVFrame {
        self.0
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        // SAFETY: we own the frame.
        unsafe { sys::av_frame_free(&mut self.0) }
    }
}

// SAFETY: a frame has one owner, and its buffers are atomically counted.
unsafe impl Send for Frame {}

/// Wraps our existing D3D11 device so FFmpeg works on the same textures.
pub(crate) fn hw_device(gpu: &Gpu) -> Result<Buffer> {
    // SAFETY: the context is freshly allocated for D3D11VA, so `hwctx` points to the struct
    // mirrored above. FFmpeg releases the device reference it is given.
    unsafe {
        let device = Buffer::from_raw(
            "av_hwdevice_ctx_alloc",
            sys::av_hwdevice_ctx_alloc(sys::AVHWDeviceType::AV_HWDEVICE_TYPE_D3D11VA),
        )?;
        let context = (*device.as_ptr()).data.cast::<sys::AVHWDeviceContext>();
        let d3d11 = (*context).hwctx.cast::<D3d11DeviceContext>();
        (*d3d11).device = gpu.device.clone().into_raw();
        check(
            "av_hwdevice_ctx_init",
            sys::av_hwdevice_ctx_init(device.as_ptr()),
        )?;
        Ok(device)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffmpeg_accepts_our_device() {
        let gpu = Gpu::for_display(0).unwrap();
        hw_device(&gpu).unwrap();
    }
}
