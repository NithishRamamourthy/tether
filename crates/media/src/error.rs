use std::ffi::CStr;

pub type Result<T> = std::result::Result<T, MediaError>;

#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    #[error("Windows: {0}")]
    Windows(#[from] windows::core::Error),
    #[error("FFmpeg {call}: {message}")]
    Ffmpeg { call: &'static str, message: String },
    #[error("no display with index {0}")]
    NoSuchDisplay(u32),
    #[error("the display is gone")]
    DisplayGone,
    #[error("the display has another refresh rate now")]
    OtherRefresh,
    #[error("the window was closed")]
    WindowGone,
    #[error("unsupported: {0}")]
    Unsupported(String),
}

impl MediaError {
    pub(crate) fn ffmpeg(call: &'static str, code: i32) -> Self {
        let mut buf = [0 as std::ffi::c_char; 128];
        // SAFETY: the buffer is writable for its stated length and is always NUL-terminated.
        let message = unsafe {
            ffmpeg_sys_next::av_strerror(code, buf.as_mut_ptr(), buf.len());
            CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned()
        };
        Self::Ffmpeg { call, message }
    }
}
