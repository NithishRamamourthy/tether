//! Gamepads: read with XInput on the viewer, and shown to the host's programs as Xbox 360 pads, or
//! as DualShock 4 if a phone or TV has a PlayStation controller.
//!
//! The host needs a driver for that, which the user installs. `vigem` talks to it.

mod host;
mod vigem;
pub mod watch;
pub mod xinput;

pub use host::Pads;
pub use vigem::is_driver_installed;

use proto::wire::{InputEvent, PadChange};

/// Where the driver's author offers it.
pub const DRIVER_PAGE: &str = "https://github.com/nefarius/ViGEmBus/releases/latest";

/// Everything that a pad's user can press and move, as XInput has it. The default is a pad that
/// nobody touches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PadState {
    pub buttons: u16,
    /// Left and right.
    pub triggers: (u8, u8),
    /// Horizontal and vertical, where up and right are positive.
    pub left: (i16, i16),
    pub right: (i16, i16),
    /// Show it as a PlayStation controller. Never so for a pad from XInput.
    pub playstation: bool,
}

impl PadState {
    /// Strength of the large and of the small motor.
    pub const STILL: (u8, u8) = (0, 0);

    /// The same pad while nobody touches it.
    fn untouched(self) -> Self {
        Self {
            playstation: self.playstation,
            ..Self::default()
        }
    }

    /// [`PadChange::Gone`] leaves it as it is.
    fn apply(&mut self, change: PadChange) {
        match change {
            PadChange::Buttons(buttons) => self.buttons = buttons,
            PadChange::Triggers { left, right } => self.triggers = (left, right),
            PadChange::Stick { right: false, x, y } => self.left = (x, y),
            PadChange::Stick { right: true, x, y } => self.right = (x, y),
            PadChange::PlayStation => self.playstation = true,
            PadChange::Gone => {}
        }
    }

    /// What to send to a host that knows `old`, or does not know this pad yet. Buttons come
    /// last, so that a stick is in place when a program sees the button.
    pub fn changes(&self, old: Option<&Self>, pad: u8) -> Vec<InputEvent> {
        let known = old.copied().unwrap_or_default();
        let mut all = Vec::new();
        let mut add = |change| all.push(InputEvent::Pad { pad, change });
        if self.triggers != known.triggers {
            let (left, right) = self.triggers;
            add(PadChange::Triggers { left, right });
        }
        for (right, now, before) in [
            (false, self.left, known.left),
            (true, self.right, known.right),
        ] {
            if now != before {
                let (x, y) = now;
                add(PadChange::Stick { right, x, y });
            }
        }
        if old.is_none_or(|old| old.buttons != self.buttons) {
            add(PadChange::Buttons(self.buttons));
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_lead_to_the_new_state() {
        let old = PadState {
            buttons: 1,
            left: (5, 6),
            ..Default::default()
        };
        let new = PadState {
            buttons: 0x9001,
            triggers: (1, 255),
            left: (5, 6),
            right: (i16::MIN, i16::MAX),
            playstation: false,
        };
        for from in [None, Some(old)] {
            let mut state = from.unwrap_or_default();
            for event in new.changes(from.as_ref(), 2) {
                let InputEvent::Pad { pad: 2, change } = event else {
                    panic!("{event:?}");
                };
                state.apply(change);
            }
            assert_eq!(state, new);
        }
        assert!(new.changes(Some(&new), 0).is_empty());
        // A pad that nobody touches is announced all the same.
        assert_eq!(PadState::default().changes(None, 0).len(), 1);
    }
}
