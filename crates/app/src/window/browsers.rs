//! Turning on that web browsers can view this device, and the browsers that have paired.

use super::{App, code, note, row, section, switch};
use crate::settings::Settings;
use crate::theme::palette;
use eframe::egui::{Button, RichText, Ui};

const CODE: &str = "Code for a browser";

impl App {
    pub(super) fn browser_rows(&mut self, ui: &mut Ui, settings: &mut Settings) {
        section(ui, "In a web browser", "");
        let (page, problem, kept_out, pairing, paired, viewers) = {
            let browsers = &self.backend.state().browsers;
            (
                browsers.page.clone(),
                browsers.problem.clone(),
                browsers.kept_out,
                browsers.code.clone(),
                browsers.paired.clone(),
                browsers.viewers.clone(),
            )
        };
        let words = match (&page, problem) {
            _ if !settings.browsers => {
                "For devices without Tether, on this network or in Tailscale.".into()
            }
            (_, Some(problem)) => format!("It does not work: {problem}."),
            (Some((link, _)), None) => format!("Open {link} there. Works while Tether is open."),
            (None, None) => "Starting.".into(),
        };
        switch(ui, "View in a browser", &words, &mut settings.browsers);
        let Some((_, fingerprint)) = page.filter(|_| settings.browsers) else {
            return;
        };
        if kept_out {
            let words = "Windows' firewall keeps browsers out.";
            row(ui, "Firewall", words, |ui| {
                if ui.button("Let them in").clicked() {
                    self.backend.let_browsers_in();
                }
            });
        }
        match pairing.filter(|code| !code.is_over()) {
            Some(pairing) => {
                let how = "Type this on the page";
                let scan = "Or scan this with the camera of a phone or tablet.";
                if code::show(ui, CODE, &pairing, how, scan) {
                    self.backend.hide_browser_code();
                }
                note(
                    ui,
                    format!(
                        "The browser warns that it does not know this page, because this device \
                         made the certificate itself. To be sure, compare its SHA-256 \
                         fingerprint: {fingerprint}"
                    ),
                );
            }
            None => row(ui, CODE, "Lets one new browser pair.", |ui| {
                let button = ui.add_enabled(settings.share, Button::new("Show a code"));
                if button.clicked() {
                    self.backend.show_browser_code();
                }
            }),
        }
        for browser in &paired {
            let removing = self.forgetting == Some(browser.id);
            let words = match (removing, viewers.contains(&browser.id)) {
                (true, _) => "Remove it? It then needs a new code to connect.",
                (_, true) => "Connected now.",
                (_, false) => "Paired.",
            };
            row(ui, &browser.name, words, |ui| {
                if !removing {
                    if ui.button("Remove").clicked() {
                        self.forgetting = Some(browser.id);
                    }
                    return;
                }
                if ui.button("Keep").clicked() {
                    self.forgetting = None;
                }
                let really = RichText::new("Remove it").color(palette(ui).problem);
                if ui.button(really).clicked() {
                    self.backend.forget_browser(browser.id);
                    self.forgetting = None;
                }
            });
        }
    }
}
