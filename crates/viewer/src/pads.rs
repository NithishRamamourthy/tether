//! Sends this machine's gamepads to the host, while the viewer has the input, and runs their
//! motors as the host's programs want.

use crate::link::Link;
use crate::{Viewer, lock};
use input::gamepad::watch::{Motors, Watcher};
use input::gamepad::xinput::XInput;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// In front of words that the user should read, but that say nothing about the connection.
pub const NOTE: &str = "Note: ";

/// What the other threads say about gamepads.
#[derive(Default)]
pub struct Pads {
    has_input: AtomicBool,
    motors: Mutex<Motors>,
    told: AtomicBool,
}

impl Pads {
    /// Whether keyboard and mouse go to the host. The pads follow them. Called on the window's
    /// thread, so it must never wait.
    pub fn input_is(&self, has_input: bool) {
        self.has_input.store(has_input, Relaxed);
    }

    pub fn rumble(&self, pad: u8, motors: (u8, u8)) {
        if let Some(pad) = lock(&self.motors).get_mut(usize::from(pad)) {
            *pad = motors;
        }
    }

    /// Why the host has no pad for ours, in words for the user, but only the first time.
    pub fn problem(&self, installed: bool) -> Option<&'static str> {
        if self.told.swap(true, Relaxed) {
            return None;
        }
        Some(if installed {
            "Note: Your controller does not work on the other device, because the gamepad driver \
             there did not accept it."
        } else {
            "Note: Your controller does not work on the other device, because the gamepad driver \
             is not installed there. Tether on that device shows where to get it."
        })
    }
}

/// Runs until the viewer ends.
pub fn run(viewer: &Viewer) {
    // Without a raised priority it still works.
    let _ = media::process::raise_priority();
    let mut watcher = Watcher::new(XInput);
    let mut link: Option<Arc<Link>> = None;
    while !viewer.stopping() {
        let current = viewer.link();
        if link.as_ref().map(Arc::as_ptr) != current.as_ref().map(Arc::as_ptr) {
            // A new session knows no pads.
            watcher.sent = Default::default();
            *lock(&viewer.pads.motors) = Motors::default();
            link = current;
        }
        let has_input = link.is_some() && viewer.pads.has_input.load(Relaxed);
        let motors = *lock(&viewer.pads.motors);
        let events = watcher.step(Instant::now(), has_input, &motors);
        if let Some(link) = &link
            && !events.is_empty()
        {
            link.inputs(&events);
        }
        std::thread::sleep(watcher.pause(has_input));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_problem_is_told_once_and_marked_as_a_note() {
        let pads = Pads::default();
        assert!(pads.problem(false).is_some_and(|p| p.starts_with(NOTE)));
        assert!(pads.problem(false).is_none());
        let pads = Pads::default();
        assert!(pads.problem(true).is_some_and(|p| p.starts_with(NOTE)));
    }
}
