//! Pairing codes as digits and as a picture for a camera, here and in a window of its own.

use super::{DIGIT, digits_width, draw_digits, note, row};
use crate::backend::PairingCode;
use crate::system::WindowThread;
use crate::theme::{self, heading};
use eframe::egui::{
    self, CentralPanel, Color32, CornerRadius, Frame, Key, Margin, Rect, Sense, Ui,
    ViewportBuilder, ViewportCommand, vec2,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// Large enough for a phone's camera at arm's length.
const QR: f32 = 232.0;
/// As many squares as cameras want around it.
const BORDER: usize = 4;

/// Always dark on light, since not every camera reads it the other way round.
pub fn qr(ui: &mut Ui, text: &str, label: &str) {
    let Some((side, dark)) = net::ticket::code(text) else {
        return;
    };
    let (rect, response) = ui.allocate_exact_size(vec2(QR, QR), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 10.0, Color32::WHITE);
    let edge = QR / (side + 2 * BORDER) as f32;
    // On whole pixels, so that no light lines show between the squares.
    let at = |n: usize| {
        let pixels = ui.ctx().pixels_per_point();
        (((n + BORDER) as f32) * edge * pixels).round() / pixels
    };
    for (index, _) in dark.iter().enumerate().filter(|(_, dark)| **dark) {
        let (x, y) = (index % side, index / side);
        let square = Rect::from_min_max(
            rect.min + vec2(at(x), at(y)),
            rect.min + vec2(at(x + 1), at(y + 1)),
        );
        painter.rect_filled(square, CornerRadius::ZERO, Color32::BLACK);
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, label));
}

fn digits(ui: &mut Ui, digits: &str) {
    let (rect, response) = ui.allocate_exact_size(vec2(digits_width(), DIGIT.y), Sense::hover());
    draw_digits(ui, rect.min, digits, false);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, digits));
}

/// The code while it can be used. Returns whether the user wants to hide it.
pub fn show(ui: &mut Ui, name: &str, code: &PairingCode, how: &str, scan: &str) -> bool {
    let left = code.until.saturating_duration_since(Instant::now());
    let words = format!("{how} within {} s.", left.as_secs());
    let mut hide = false;
    row(ui, name, &words, |ui| hide = ui.button("Hide").clicked());
    digits(ui, &code.pin.to_string());
    ui.add_space(8.0);
    note(ui, scan);
    qr(ui, &code.qr, scan);
    ui.separator();
    ui.ctx().request_repaint_after(Duration::from_secs(1));
    hide
}

struct Alone {
    pin: String,
    qr: String,
    over: Arc<AtomicBool>,
}

impl eframe::App for Alone {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let frame = Frame::central_panel(ui.style()).inner_margin(Margin::same(24));
        CentralPanel::default().frame(frame).show(ui, |ui| {
            ui.label(heading("Pairing code"));
            ui.add_space(8.0);
            note(
                ui,
                "Type it on the other device within two minutes, or scan the picture with Tether \
                 on a phone. That device will then be able to control this one completely.",
            );
            ui.add_space(8.0);
            digits(ui, &self.pin);
            ui.add_space(12.0);
            qr(ui, &self.qr, "The same code for a camera");
            ui.add_space(12.0);
            let keys = [Key::Escape, Key::Enter];
            let pressed = ui.input(|i| keys.iter().any(|&key| i.key_pressed(key)));
            if ui.button("Close").clicked() || pressed || self.over.load(Relaxed) {
                ui.ctx().send_viewport_cmd(ViewportCommand::Close);
            }
        });
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }
}

/// For a program with administrator rights: normal ones cannot read its window or press its buttons.
/// Returns once the user has closed it, or `over` is set. Fails if it could not be kept secret, and
/// then nothing was shown.
pub fn show_alone(pin: &str, qr: &str, over: Arc<AtomicBool>) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("Tether")
            .with_inner_size([400.0, 560.0])
            .with_resizable(false)
            .with_always_on_top(),
        ..Default::default()
    };
    let (pin, qr) = (pin.into(), qr.into());
    eframe::run_native(
        "Tether code",
        options,
        Box::new(move |creation| {
            theme::apply(&creation.egui_ctx);
            if !WindowThread::current().hide_from_capture() {
                return Err("the code could not be kept secret".into());
            }
            Ok(Box::new(Alone { pin, qr, over }))
        }),
    )
}
