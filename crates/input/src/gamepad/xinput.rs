//! Reads the gamepads of this machine, and runs their motors.

use super::{PadState, vigem};
use windows::Win32::UI::Input::XboxController::{
    XINPUT_STATE, XINPUT_VIBRATION, XInputGetState, XInputSetState,
};

/// Where gamepads come from, so that everything else can be tested without one.
pub trait Source {
    /// `None` if there is no pad in this slot. Asking about an empty one is slow.
    fn read(&mut self, slot: u8) -> Option<PadState>;
    /// Whether a host on this machine made the pad. Sending that one on could go in circles.
    fn is_virtual(&mut self, slot: u8) -> bool;
    /// Strength of the large and of the small motor.
    fn rumble(&mut self, slot: u8, motors: (u8, u8));
}

pub struct XInput;

impl Source for XInput {
    fn read(&mut self, slot: u8) -> Option<PadState> {
        let mut state = XINPUT_STATE::default();
        // SAFETY: a valid local.
        if unsafe { XInputGetState(slot.into(), &mut state) } != 0 {
            return None;
        }
        let pad = state.Gamepad;
        Some(PadState {
            buttons: pad.wButtons.0,
            triggers: (pad.bLeftTrigger, pad.bRightTrigger),
            left: (pad.sThumbLX, pad.sThumbLY),
            right: (pad.sThumbRX, pad.sThumbRY),
            playstation: false,
        })
    }

    fn is_virtual(&mut self, slot: u8) -> bool {
        vigem::is_ours(slot)
    }

    fn rumble(&mut self, slot: u8, (large, small): (u8, u8)) {
        let full = |strength: u8| u16::from(strength) * 257;
        let speeds = XINPUT_VIBRATION {
            wLeftMotorSpeed: full(large),
            wRightMotorSpeed: full(small),
        };
        // SAFETY: a valid local. It fails if the pad was just unplugged.
        unsafe { XInputSetState(slot.into(), &speeds) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Works with and without a pad. Shows what a look into each slot costs.
    #[test]
    fn windows_answers() {
        for slot in 0..4 {
            let start = std::time::Instant::now();
            let found = XInput.read(slot).is_some();
            println!("slot {slot}: {found}, {:?}", start.elapsed());
        }
        // There are only four.
        assert_eq!(XInput.read(4), None);
    }
}
