//! The look of the window, as `DESIGN.md` describes it.

use eframe::egui::{
    self, Button, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Pos2, Rect,
    Response, RichText, Sense, Shape, Stroke, StrokeKind, TextStyle, Theme, Ui, Vec2, WidgetInfo,
    WidgetType, pos2, vec2,
};
use std::f32::consts::TAU;
use std::sync::Arc;
use std::time::Duration;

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
    /// The landscape behind everything, by day or evening.
    pub back: Back,
}

pub struct Back {
    pub sky: Color32,
    pub hills: [Color32; 4],
    /// What is written on the sky.
    pub words: Color32,
}

/// The same landscape while the other device is off.
pub const NIGHT: Back = Back {
    sky: rgb(0x241a38),
    hills: [rgb(0x2f2046), rgb(0x271a3b), rgb(0x1d132e), rgb(0x140d21)],
    words: rgb(0xfbeee8),
};

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

pub const LIGHT: Palette = Palette {
    ground: rgb(0xf8ece6),
    text: rgb(0x33202f),
    quiet: rgb(0x715366),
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
    back: Back {
        sky: rgb(0xfbcdb6),
        hills: [rgb(0xee9d96), rgb(0xcd6c86), rgb(0x94467a), rgb(0x5a2a5c)],
        words: rgb(0x33202f),
    },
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
    back: Back {
        sky: rgb(0x54305c),
        hills: [rgb(0x7d3a67), rgb(0x5b2857), rgb(0x3e1c46), rgb(0x260f31)],
        words: rgb(0xfbeee8),
    },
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

/// Turns while something is going on. Without animations it takes a step each second, because a sign
/// that stands still looks stuck.
pub fn busy(ui: &mut Ui) {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
    response.widget_info(|| WidgetInfo::new(WidgetType::ProgressIndicator));
    let now = ui.input(|input| input.time);
    let turn = if crate::system::wants_animations() {
        ui.ctx().request_repaint();
        now * 0.8
    } else {
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        now.floor() / 4.0
    };
    let colors = palette(ui);
    let radius = rect.width() / 2.0 - 1.5;
    ui.painter()
        .circle_stroke(rect.center(), radius, Stroke::new(2.5, colors.soft));
    let arc = (0..=20).map(|step| {
        let part = turn.fract() as f32 + step as f32 / 20.0 * 0.3;
        rect.center() + radius * Vec2::angled(part * TAU)
    });
    ui.painter()
        .add(Shape::line(arc.collect(), Stroke::new(2.5, colors.accent)));
}

pub fn strong(text: impl Into<String>) -> RichText {
    RichText::new(text).font(FontId::new(15.0, FontFamily::Name(STRONG.into())))
}

pub fn title(text: impl Into<String>) -> RichText {
    RichText::new(text).font(FontId::new(34.0, FontFamily::Name(TITLE.into())))
}

/// Above a group on a page.
pub fn heading(text: impl Into<String>) -> RichText {
    title(text).size(23.0)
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

#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Mouse,
    AddScreen,
    Control,
    Desktop,
    Laptop,
    Phone,
    Plus,
}

/// Drawn, because no font of Windows has all of them.
pub fn draw_icon(ui: &Ui, center: Pos2, icon: Icon, color: Color32) {
    let line = Stroke::new(1.5, color);
    let painter = ui.painter();
    let screen = |x: f32, y: f32, width: f32, height: f32| {
        let rect = Rect::from_center_size(center + vec2(x, y), vec2(width, height));
        painter.rect_stroke(rect, 2.5, line, StrokeKind::Middle);
    };
    let lines = |points: &[(f32, f32)]| {
        let points = points.iter().map(|&(x, y)| center + vec2(x, y)).collect();
        painter.add(Shape::line(points, line));
    };
    match icon {
        Icon::Mouse => {
            let rect = Rect::from_center_size(center, vec2(10.0, 17.0));
            painter.rect_stroke(rect, 5.0, line, StrokeKind::Middle);
            lines(&[(0.0, -5.0), (0.0, -2.0)]);
        }
        Icon::AddScreen => {
            screen(-3.0, -2.0, 14.0, 10.0);
            lines(&[(-6.0, 7.0), (0.0, 7.0)]);
            lines(&[(8.0, -4.0), (8.0, 4.0)]);
            lines(&[(5.0, 0.0), (11.0, 0.0)]);
        }
        Icon::Control => {
            screen(0.0, 0.0, 20.0, 14.0);
            lines(&[(-3.0, 3.0), (3.0, -3.0)]);
            lines(&[(-1.0, -3.0), (3.0, -3.0), (3.0, 1.0)]);
        }
        Icon::Laptop => {
            screen(0.0, -2.0, 16.0, 11.0);
            lines(&[(-11.0, 6.5), (11.0, 6.5)]);
        }
        Icon::Desktop => {
            screen(0.0, -3.0, 20.0, 13.0);
            lines(&[(0.0, 4.0), (0.0, 7.5)]);
            lines(&[(-5.0, 7.5), (5.0, 7.5)]);
        }
        Icon::Phone => {
            screen(0.0, 0.0, 11.0, 19.0);
            lines(&[(-1.5, 6.5), (1.5, 6.5)]);
        }
        Icon::Plus => {
            lines(&[(0.0, -7.0), (0.0, 7.0)]);
            lines(&[(-7.0, 0.0), (7.0, 0.0)]);
        }
    }
}

fn galley(ui: &Ui, text: RichText, width: f32) -> Arc<egui::Galley> {
    let text = egui::WidgetText::from(text);
    text.into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        width,
        TextStyle::Body,
    )
}

/// A ground that shows whether something is chosen, under the pointer or has the keyboard.
fn choice_ground(ui: &Ui, response: &Response, on: Option<Color32>, radius: f32) {
    let palette = palette(ui);
    let painter = ui.painter();
    let fill = match on {
        Some(fill) => Some(fill),
        None if response.hovered() && ui.is_enabled() => {
            Some(palette.soft.lerp_to_gamma(palette.text, 0.1))
        }
        None => None,
    };
    if let Some(fill) = fill {
        painter.rect_filled(response.rect, radius, fill);
    }
    if response.has_focus() {
        let edge = Stroke::new(2.0, palette.accent);
        painter.rect_stroke(response.rect, radius, edge, StrokeKind::Inside);
    }
}

/// One of a few things to choose from, side by side. `icon` is optional.
pub fn segment(ui: &mut Ui, icon: Option<Icon>, text: &str, on: bool, fill: Color32) -> Response {
    let colors = palette(ui);
    let color = if on { colors.text } else { colors.quiet };
    let color = if ui.is_enabled() || on {
        color
    } else {
        color.gamma_multiply(0.5)
    };
    // Always as wide as if chosen, so that nothing moves.
    let bold = galley(ui, strong(text), f32::INFINITY);
    let words = if on {
        bold.clone()
    } else {
        galley(ui, RichText::new(text), f32::INFINITY)
    };
    let before = if icon.is_some() { 48.0 } else { 20.0 };
    let size = vec2(before + bold.size().x + 20.0, 44.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    choice_ground(ui, &response, on.then_some(fill), 22.0);
    if let Some(icon) = icon {
        draw_icon(ui, rect.left_center() + vec2(28.0, 0.0), icon, color);
    }
    let middle = (rect.left() + before + rect.right() - 20.0) / 2.0;
    let corner = pos2(middle, rect.center().y) - words.size() / 2.0;
    ui.painter()
        .galley_with_override_text_color(corner, words, color);
    let enabled = ui.is_enabled();
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, enabled, on, text)
    });
    response
}

const CHIP_TEXT: f32 = 170.0;
const CHIP_REST: f32 = 60.0;

fn chip_words(ui: &Ui, name: &str, words: &str) -> [Arc<egui::Galley>; 2] {
    let quiet = RichText::new(words).size(13.0);
    [
        galley(ui, RichText::new(name), CHIP_TEXT),
        galley(ui, quiet, CHIP_TEXT),
    ]
}

pub fn chip_width(ui: &Ui, name: &str, words: &str) -> f32 {
    let [name, words] = chip_words(ui, name, words);
    name.size().x.max(words.size().x) + CHIP_REST
}

/// A device, or something like it, in a row of several.
pub fn chip(ui: &mut Ui, icon: Icon, name: &str, words: &str, on: bool) -> Response {
    let colors = palette(ui);
    let [top, below] = chip_words(ui, name, words);
    let size = vec2(chip_width(ui, name, words), 52.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    choice_ground(ui, &response, on.then_some(colors.soft), 16.0);
    draw_icon(ui, rect.left_center() + vec2(25.0, 0.0), icon, colors.text);
    let left = rect.left() + 46.0;
    let height = top.size().y
        + if words.is_empty() {
            0.0
        } else {
            below.size().y
        };
    let y = rect.center().y - height / 2.0;
    let second = pos2(left, y + top.size().y);
    let painter = ui.painter();
    painter.galley_with_override_text_color(pos2(left, y), top, colors.text);
    if !words.is_empty() {
        painter.galley_with_override_text_color(second, below, colors.quiet);
    }
    let label = format!("{name}, {words}");
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, on, &label)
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
                (p.quiet, p.soft),
                (p.back.words, p.back.sky),
                (NIGHT.words, NIGHT.sky),
            ] {
                let ratio = contrast(text, ground);
                assert!(ratio >= 4.5, "{text:?} on {ground:?}: {ratio}");
            }
            assert!(contrast(p.accent, p.ground) >= 3.0);
        }
    }
}
