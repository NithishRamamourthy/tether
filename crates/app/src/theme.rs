//! The look of the window, as `DESIGN.md` describes it.

use eframe::egui::{
    self, Button, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Response,
    RichText, Sense, Stroke, TextStyle, Theme, Ui, vec2,
};
use std::sync::Arc;

pub struct Palette {
    pub ground: Color32,
    pub text: Color32,
    pub quiet: Color32,
    pub soft: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub good: Color32,
    pub problem: Color32,
    pub bezel: Color32,
    pub metal: Color32,
    /// A screen that shows nothing, and what is written on it.
    pub blank: Color32,
    pub on_blank: Color32,
    pub sky: [Color32; 2],
    pub sun: Color32,
    /// From the farthest to the nearest.
    pub hills: [Color32; 4],
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

pub const LIGHT: Palette = Palette {
    ground: rgb(0xf8ece6),
    text: rgb(0x33202f),
    quiet: rgb(0x785a6c),
    soft: rgb(0xecd8d0),
    accent: rgb(0xb0375a),
    on_accent: rgb(0xffffff),
    good: rgb(0x1f6b3a),
    problem: rgb(0xa3261f),
    bezel: rgb(0x3b2836),
    metal: rgb(0x6b5063),
    blank: rgb(0x33253a),
    on_blank: rgb(0xcfcbd6),
    sky: [rgb(0xffd9b8), rgb(0xf59b8b)],
    sun: rgb(0xfff3df),
    hills: [rgb(0xd9738a), rgb(0xa94c78), rgb(0x6d2f63), rgb(0x3f1d47)],
};

pub const DARK: Palette = Palette {
    ground: rgb(0x2a1c2b),
    text: rgb(0xfbeee8),
    quiet: rgb(0xc9adbd),
    soft: rgb(0x443145),
    accent: rgb(0xffb199),
    on_accent: rgb(0x3a1420),
    good: rgb(0x9fdcae),
    problem: rgb(0xff9d92),
    bezel: rgb(0x120b13),
    metal: rgb(0x5a4359),
    blank: rgb(0x33253a),
    on_blank: rgb(0xcfcbd6),
    sky: [rgb(0x3b2150), rgb(0xc25a75)],
    sun: rgb(0xffd9a8),
    hills: [rgb(0x8d3a6c), rgb(0x5f2759), rgb(0x3d1a45), rgb(0x210f2b)],
};

pub fn palette(ui: &Ui) -> &'static Palette {
    if ui.visuals().dark_mode {
        &DARK
    } else {
        &LIGHT
    }
}

const STRONG: &str = "strong";
const TITLE: &str = "title";

pub fn apply(context: &egui::Context) {
    context.set_fonts(fonts());
    for (theme, palette) in [(Theme::Light, &LIGHT), (Theme::Dark, &DARK)] {
        context.style_mut_of(theme, |style| {
            style.spacing.item_spacing = vec2(8.0, 8.0);
            style.spacing.button_padding = vec2(20.0, 8.0);
            style.spacing.interact_size.y = 44.0;
            for (text, size) in [
                (TextStyle::Body, 15.0),
                (TextStyle::Button, 15.0),
                (TextStyle::Small, 13.0),
            ] {
                style.text_styles.insert(text, FontId::proportional(size));
            }
            let visuals = &mut style.visuals;
            visuals.panel_fill = palette.ground;
            visuals.window_fill = palette.ground;
            visuals.extreme_bg_color = palette.soft;
            visuals.weak_text_color = Some(palette.quiet);
            visuals.selection.bg_fill = palette.accent;
            visuals.selection.stroke = Stroke::new(2.0, palette.on_accent);
            visuals.widgets.noninteractive.fg_stroke.color = palette.text;
            visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette.soft);
            let widgets = &mut visuals.widgets;
            for (widget, fill) in [
                (&mut widgets.inactive, palette.soft),
                (
                    &mut widgets.hovered,
                    palette.soft.lerp_to_gamma(palette.text, 0.1),
                ),
                (
                    &mut widgets.active,
                    palette.soft.lerp_to_gamma(palette.text, 0.2),
                ),
                (&mut widgets.open, palette.soft),
            ] {
                widget.bg_fill = fill;
                widget.weak_bg_fill = fill;
                widget.fg_stroke = Stroke::new(1.5, palette.text);
                widget.bg_stroke = Stroke::NONE;
                widget.corner_radius = CornerRadius::same(22);
                widget.expansion = 0.0;
            }
        });
    }
}

/// Windows has the fonts already. The built-in ones follow, for symbols and as a replacement.
fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let builtin = fonts.families[&FontFamily::Proportional].clone();
    let windows = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    for (family, file) in [
        (FontFamily::Proportional, "segoeui.ttf"),
        (FontFamily::Name(STRONG.into()), "seguisb.ttf"),
        (FontFamily::Name(TITLE.into()), "SitkaVF.ttf"),
    ] {
        let mut names = builtin.clone();
        if let Ok(bytes) = std::fs::read(format!(r"{windows}\Fonts\{file}")) {
            let font = Arc::new(FontData::from_owned(bytes));
            fonts.font_data.insert(file.into(), font);
            names.insert(0, file.into());
        }
        fonts.families.insert(family, names);
    }
    fonts
}

pub fn strong(text: impl Into<String>) -> RichText {
    RichText::new(text).font(FontId::new(15.0, FontFamily::Name(STRONG.into())))
}

pub fn title(text: impl Into<String>) -> RichText {
    RichText::new(text).font(FontId::new(34.0, FontFamily::Name(TITLE.into())))
}

pub fn digit() -> FontId {
    FontId::proportional(24.0)
}

/// The one button on a page that most people want.
pub fn main_button(ui: &mut Ui, text: &str) -> Response {
    let palette = palette(ui);
    ui.scope(|ui| {
        let widgets = &mut ui.visuals_mut().widgets;
        for (widget, mix) in [
            (&mut widgets.inactive, 0.0),
            (&mut widgets.hovered, 0.12),
            (&mut widgets.active, 0.24),
        ] {
            widget.weak_bg_fill = palette.accent.lerp_to_gamma(palette.text, mix);
        }
        ui.add(Button::new(strong(text).color(palette.on_accent)))
    })
    .inner
}

/// A word in the menu at the top.
pub fn menu_item(ui: &mut Ui, text: &str, here: bool) -> Response {
    let palette = palette(ui);
    let words = if here {
        strong(text).color(palette.text)
    } else {
        RichText::new(text).color(palette.quiet)
    };
    let response = ui.add(Button::new(words).frame_when_inactive(false));
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, here, text)
    });
    response
}

pub fn switch(ui: &mut Ui, name: &str, on: &mut bool) {
    let palette = palette(ui);
    let (space, mut response) = ui.allocate_exact_size(vec2(48.0, 44.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, *on, name));
    let rect = egui::Rect::from_center_size(space.center(), vec2(48.0, 28.0));
    let way = ui.ctx().animate_bool_responsive(response.id, *on);
    let fill = palette.soft.lerp_to_gamma(palette.accent, way);
    let knob = palette.quiet.lerp_to_gamma(palette.on_accent, way);
    let painter = ui.painter();
    painter.rect_filled(rect, 14.0, fill);
    let x = egui::lerp(rect.left() + 14.0..=rect.right() - 14.0, way);
    painter.circle_filled(egui::pos2(x, rect.center().y), 10.0, knob);
    if response.has_focus() {
        let edge = Stroke::new(2.0, palette.text);
        painter.rect_stroke(rect.expand(3.0), 17.0, edge, egui::StrokeKind::Inside);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: Color32, b: Color32) -> f32 {
        let light = |c: Color32| {
            let c = egui::Rgba::from(c);
            0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b() + 0.05
        };
        let (a, b) = (light(a), light(b));
        a.max(b) / a.min(b)
    }

    #[test]
    fn all_text_is_readable() {
        assert!((contrast(Color32::BLACK, Color32::WHITE) - 21.0).abs() < 0.1);
        for p in [LIGHT, DARK] {
            for (text, ground) in [
                (p.text, p.ground),
                (p.quiet, p.ground),
                (p.good, p.ground),
                (p.problem, p.ground),
                (p.text, p.soft),
                (p.on_accent, p.accent),
                (p.on_blank, p.blank),
            ] {
                let ratio = contrast(text, ground);
                assert!(ratio >= 4.5, "{text:?} on {ground:?}: {ratio}");
            }
            assert!(contrast(p.accent, p.ground) >= 3.0);
        }
    }
}
