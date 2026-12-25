//! Translates what a keyboard hook reports into scan codes, which mean the same key on every
//! keyboard layout.

use proto::wire::InputEvent;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MAPVK_VK_TO_VSC_EX, MapVirtualKeyW, VIRTUAL_KEY, VK_NUMLOCK, VK_PAUSE, VK_RSHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{KBDLLHOOKSTRUCT, LLKHF_EXTENDED, LLKHF_UP};

/// Pause has no scan code of its own: keyboards send a sequence for it. This one is unused.
pub const PAUSE: (u8, bool) = (0x45, true);

/// Returns `None` for keys that have no scan code, and for ones the host makes up by itself.
pub fn from_hook(key: &KBDLLHOOKSTRUCT) -> Option<InputEvent> {
    let mut extended = key.flags.contains(LLKHF_EXTENDED);
    let scan = match key.scanCode {
        // Programs that type, such as an on-screen keyboard, may give only a virtual key.
        0 => {
            // SAFETY: a plain call.
            let code = unsafe { MapVirtualKeyW(key.vkCode, MAPVK_VK_TO_VSC_EX) };
            extended = code >> 8 == 0xE0;
            (code & 0xFF) as u8
        }
        // Layouts with AltGr add a left Ctrl with a code above 255. The host adds its own.
        code => u8::try_from(code).ok()?,
    };
    let (scan, extended) = match VIRTUAL_KEY(key.vkCode as u16) {
        // Windows marks these as extended, but injecting the extended code does nothing.
        VK_RSHIFT => (0x36, false),
        VK_NUMLOCK => (0x45, false),
        VK_PAUSE => PAUSE,
        _ => (scan, extended),
    };
    (scan != 0).then_some(InputEvent::Key {
        scan,
        extended,
        down: !key.flags.contains(LLKHF_UP),
    })
}
