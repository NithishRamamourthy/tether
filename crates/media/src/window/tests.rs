//! With a small window of our own, which takes no focus.

use super::*;
use crate::capture::CaptureEvent;
use crate::hub::View;
use windows::Win32::Foundation::{COLORREF, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Gdi::{CreateSolidBrush, InvalidateRect, UpdateWindow};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: passes on what Windows gave us.
    unsafe { DefWindowProcW(window, message, w, l) }
}

/// Filled with one colour, 0x00BBGGRR.
struct Own(HWND);

impl Own {
    fn new() -> Self {
        // SAFETY: the class and the window have valid names and a valid procedure.
        unsafe {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(procedure),
                lpszClassName: w!("tether-test"),
                hbrBackground: CreateSolidBrush(COLORREF(0x0010_80F0)),
                ..Default::default()
            });
            let window = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("tether-test"),
                w!("Tether test"),
                WS_POPUP,
                40,
                40,
                160,
                120,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
            let _ = UpdateWindow(window);
            Self(window)
        }
    }

    fn number(&self) -> Window {
        Window(self.0.0 as u64)
    }

    fn pump(&self) {
        let mut message = MSG::default();
        // SAFETY: a plain message loop on the window's thread.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
        }
    }

    fn resize(&self, width: i32, height: i32) {
        // SAFETY: a live window of this thread.
        unsafe {
            let flags = SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOZORDER;
            SetWindowPos(self.0, None, 0, 0, width, height, flags).unwrap();
        }
    }
}

impl Drop for Own {
    fn drop(&mut self) {
        // SAFETY: created by this thread. It may be gone already.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// The pixel in the middle, as blue, green, red.
fn middle(gpu: &Gpu, frame: &CapturedFrame) -> [u8; 3] {
    pixel(gpu, frame, frame.size.width / 2, frame.size.height / 2)
}

fn pixel(gpu: &Gpu, frame: &CapturedFrame, x: u32, y: u32) -> [u8; 3] {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: a copy for the processor, mapped while it is read.
    unsafe {
        frame.texture.GetDesc(&mut desc);
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let mut copy = None;
        gpu.device
            .CreateTexture2D(&desc, None, Some(&mut copy))
            .unwrap();
        let copy = copy.unwrap();
        gpu.context.CopyResource(&copy, &frame.texture);
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        gpu.context
            .Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map))
            .unwrap();
        let at = (y * map.RowPitch + x * 4) as usize;
        let pixel = std::slice::from_raw_parts(map.pData.cast::<u8>().add(at), 3);
        let pixel = [pixel[0], pixel[1], pixel[2]];
        gpu.context.Unmap(&copy, 0);
        pixel
    }
}

#[track_caller]
fn frame(own: &Own, view: &mut View, wanted: Size) -> CapturedFrame {
    for _ in 0..300 {
        own.pump();
        if let CaptureEvent::Frame(frame) = view.next_frame(Duration::from_millis(10)).unwrap()
            && frame.size == wanted
        {
            return frame;
        }
    }
    panic!("no picture of the window");
}

/// On the whole screen, as when it is shared.
#[test]
fn a_hidden_window_is_missing_on_the_screen() {
    // SAFETY: a plain call for this thread.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let own = Own::new();
    // SAFETY: a live window of this thread, in front of all others without taking the focus.
    unsafe {
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        SetWindowPos(own.0, Some(HWND_TOPMOST), 0, 0, 0, 0, flags).unwrap();
    }
    let display = own.number().display().unwrap();
    let corner = display.rect().unwrap();
    let rect = own.number().rect().unwrap();
    let (x, y) = (rect.left - corner.left + 80, rect.top - corner.top + 60);
    let mut view = View::of(&display, false).unwrap();
    let gpu = view.gpu().clone();
    // Whether our colour is there within a moment, after `hide`.
    let mut seen = |hide: bool, wanted: bool| {
        own.number().hide_from_capture(hide).unwrap();
        let since = Instant::now();
        while since.elapsed() < Duration::from_secs(3) {
            own.pump();
            // SAFETY: a live window of this thread. Without a change there is no new image.
            let _ = unsafe { InvalidateRect(Some(own.0), None, true) };
            if let CaptureEvent::Frame(frame) = view.next_frame(Duration::from_millis(20)).unwrap()
            {
                let found = pixel(&gpu, &frame, x as u32, y as u32);
                if (found == [0x10, 0x80, 0xF0]) == wanted {
                    return true;
                }
            }
        }
        false
    };
    if !seen(false, true) {
        // Someone has a program in front of everything, such as a video in full screen.
        return println!("not checked: the window is covered");
    }
    assert!(seen(true, false), "it is gone");
    assert!(seen(false, true), "it is back");
}

/// The capture of the window alone, which works also when it is covered.
#[test]
fn a_hidden_window_cannot_be_captured_either() {
    // SAFETY: a plain call for this thread.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    for hide in [true, false] {
        let own = Own::new();
        own.number().hide_from_capture(hide).unwrap();
        let Ok(mut view) = View::of_window(own.number()) else {
            assert!(hide);
            continue;
        };
        let gpu = view.gpu().clone();
        let (since, mut seen) = (Instant::now(), false);
        while !seen && since.elapsed() < Duration::from_secs(1) {
            own.pump();
            if let CaptureEvent::Frame(frame) = view.next_frame(Duration::from_millis(20)).unwrap()
            {
                seen = middle(&gpu, &frame) == [0x10, 0x80, 0xF0];
            }
        }
        assert_eq!(seen, !hide);
    }
}

#[test]
fn a_window_is_captured_resized_and_closed() {
    // As the whole program is. Otherwise Windows would scale it.
    // SAFETY: a plain call for this thread.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let own = Own::new();
    let size = |width, height| Size { width, height };
    let rect = own.number().rect().unwrap();
    assert_eq!((rect.left, rect.top), (40, 40));
    let mut view = View::of_window(own.number()).unwrap();
    assert_eq!(view.size(), size(160, 120));
    let gpu = view.gpu().clone();
    let first = frame(&own, &mut view, size(160, 120));
    assert_eq!(middle(&gpu, &first), [0x10, 0x80, 0xF0]);
    // Another viewer shares the capture.
    let mut second = View::of_window(own.number()).unwrap();
    frame(&own, &mut second, size(160, 120));

    own.resize(200, 100);
    frame(&own, &mut view, size(200, 100));
    assert_eq!(view.size(), size(200, 100));

    let number = own.number();
    drop(own);
    let start = Instant::now();
    let error = loop {
        match view.next_frame(Duration::from_millis(10)) {
            Ok(_) => assert!(start.elapsed() < Duration::from_secs(5)),
            Err(error) => break error,
        }
    };
    assert!(matches!(error, MediaError::WindowGone), "{error}");
    assert!(View::of_window(number).is_err());
}
