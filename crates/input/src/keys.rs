//! Translates what a keyboard hook reports into scan codes, which mean the same key on every
//! keyboard layout.

use proto::wire::InputEvent;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MAPVK_VK_TO_VSC_EX, MapVirtualKeyW, VIRTUAL_KEY, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN,
    VK_NUMLOCK, VK_PAUSE, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN,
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

/// One bit for each key that is held together with others, or zero.
pub fn modifier(key: VIRTUAL_KEY) -> u8 {
    match key {
        VK_LCONTROL => 1,
        VK_RCONTROL => 2,
        VK_LMENU => 4,
        VK_RMENU => 8,
        VK_LSHIFT => 16,
        VK_RSHIFT => 32,
        VK_LWIN => 64,
        VK_RWIN => 128,
        _ => 0,
    }
}

/// Whether Ctrl, Alt and Shift are held together, which starts each of our shortcuts.
pub fn is_shortcut(held: u8) -> bool {
    held & 3 != 0 && held & 12 != 0 && held & 48 != 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_A;

    #[test]
    fn each_modifier_has_its_own_bit() {
        let all = [
            VK_LCONTROL,
            VK_RCONTROL,
            VK_LMENU,
            VK_RMENU,
            VK_LSHIFT,
            VK_RSHIFT,
            VK_LWIN,
            VK_RWIN,
        ];
        assert_eq!(all.map(modifier).iter().sum::<u8>(), u8::MAX);
        assert_eq!(modifier(VK_A), 0);
    }

    #[test]
    fn a_shortcut_takes_three_modifiers() {
        let held = |keys: &[VIRTUAL_KEY]| keys.iter().map(|&key| modifier(key)).sum();
        assert!(is_shortcut(held(&[VK_LCONTROL, VK_RMENU, VK_LSHIFT])));
        assert!(!is_shortcut(held(&[VK_LCONTROL, VK_RCONTROL, VK_LSHIFT])));
    }
}
