//! The row that turns Tether's service on and off, and those for devices that it keeps out.

use super::{App, row};
use crate::service::State;
use eframe::egui::{Button, Ui};

const NAME: &str = "Reach this device before sign-in";

/// What the row says and offers.
#[derive(Debug, PartialEq)]
enum Offer {
    Wait,
    Install,
    TurnOn,
    TurnOff,
}

fn offer(installed_copy: bool, service: State, busy: bool) -> (Offer, &'static str) {
    match (busy, service, installed_copy) {
        (true, ..) => (Offer::Wait, "Working. Windows may ask for permission."),
        (_, State::Running, _) => (
            Offer::TurnOff,
            "On, also for the lock screen and permission prompts.",
        ),
        (_, State::Stopped, _) => (
            Offer::TurnOff,
            "Added, but not running. It starts again with Windows.",
        ),
        (_, State::Absent, true) => (
            Offer::TurnOn,
            "Also shows the lock screen and permission prompts. Runs with full rights, and turns \
             off the shared clipboard when others view this device.",
        ),
        (_, State::Absent, false) => (
            Offer::Install,
            "Only for an installed Tether. Other programs could change this copy, and would \
             then get full rights.",
        ),
    }
}

impl App {
    pub(super) fn reach_row(&mut self, ui: &mut Ui) {
        let (offer, words) = {
            let reach = &self.backend.state().reach;
            offer(reach.installed_copy, reach.service, reach.busy)
        };
        let button = match offer {
            Offer::Wait => "Wait",
            Offer::Install => "Install Tether",
            Offer::TurnOn => "Turn on",
            Offer::TurnOff => "Remove",
        };
        row(ui, NAME, words, |ui| {
            let button = ui.add_enabled(offer != Offer::Wait, Button::new(button));
            if button.clicked() {
                match offer {
                    Offer::Wait => {}
                    Offer::Install => self.backend.install(),
                    Offer::TurnOn => self.backend.turn_reach_on(),
                    Offer::TurnOff => self.backend.turn_reach_off(),
                }
            }
        });
    }

    /// Offers to let in devices that this user has paired, and the service does not know.
    pub(super) fn kept_out_row(&mut self, ui: &mut Ui) {
        let (names, busy) = {
            let state = self.backend.state();
            let kept_out = |id| state.reach.kept_out.contains(&id);
            let devices = state.devices.iter().filter(|d| kept_out(d.id));
            let names: Vec<_> = devices.map(|d| d.name.clone()).collect();
            (names.join(", "), state.reach.busy)
        };
        if names.is_empty() {
            return;
        }
        let words = format!("{names} can be viewed from here, but cannot connect yet.");
        row(ui, "New device", &words, |ui| {
            if ui.add_enabled(!busy, Button::new("Let it in")).clicked() {
                self.backend.let_in();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_portable_copy_offers_only_to_install() {
        assert_eq!(offer(false, State::Absent, false).0, Offer::Install);
        assert_eq!(offer(true, State::Absent, false).0, Offer::TurnOn);
    }

    #[test]
    fn a_service_can_be_removed_from_any_copy() {
        for installed_copy in [false, true] {
            for service in [State::Running, State::Stopped] {
                assert_eq!(offer(installed_copy, service, false).0, Offer::TurnOff);
                assert_eq!(offer(installed_copy, service, true).0, Offer::Wait);
            }
        }
    }
}
