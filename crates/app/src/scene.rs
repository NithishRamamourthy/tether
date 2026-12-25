//! The landscape behind everything, and the two screens that stand in it. The picture on the first
//! screen continues on the second when they are one desktop.

use crate::theme::{Back, NIGHT, Palette};
use eframe::egui::{
    Align2, Color32, EventFilter, FontId, Key, Mesh, Painter, Pos2, Rect, Response, Sense, Shape,
    Stroke, StrokeKind, Ui, Vec2, WidgetInfo, WidgetType, pos2, vec2,
};
use mouse::Side;

/// What the second screen shows.
#[derive(Clone, Copy, PartialEq)]
pub enum Link {
    None,
    /// It continues the first one.
    Extended,
    /// It shows the same.
    Mirrored,
}

/// The state of the other device, as the landscape tells it.
#[derive(Clone, Copy, PartialEq)]
pub enum Sky {
    /// It is off.
    Night,
    /// It is there. The sun is just above the hills.
    Dusk,
    /// The two are connected, and the sun is up.
    Day,
}

pub struct Desk<'a> {
    pub link: Link,
    /// Whether the first device is there.
    pub online: bool,
    /// Whether this device, the second one, is a laptop.
    pub laptop: bool,
    pub side: Side,
    /// The shared mouse, and whether it is on the first screen.
    pub mouse: Option<bool>,
    /// What the second screen says while it shows nothing.
    pub words: &'a str,
    /// What the second screen is called, for screen readers.
    pub name: &'a str,
    pub animate: bool,
}

/// The landscape is 1040 units wide. The first screen shows the part from 0 to 576.
const FIRST: Rect = Rect {
    min: pos2(0.0, 40.0),
    max: pos2(576.0, 364.0),
};
const SECOND: Rect = Rect {
    min: pos2(600.0, 139.0),
    max: pos2(960.0, 364.0),
};
const SUN: (f32, f32, f32) = (455.0, 165.0, 46.0);
const HILLS: [&[(f32, f32)]; 4] = [
    &[
        (-60.0, 230.0),
        (60.0, 165.0),
        (190.0, 190.0),
        (300.0, 243.0),
        (410.0, 190.0),
        (530.0, 132.0),
        (640.0, 190.0),
        (760.0, 236.0),
        (880.0, 180.0),
        (1000.0, 155.0),
        (1100.0, 190.0),
    ],
    &[
        (-60.0, 270.0),
        (80.0, 250.0),
        (230.0, 250.0),
        (370.0, 224.0),
        (500.0, 235.0),
        (640.0, 270.0),
        (780.0, 240.0),
        (940.0, 222.0),
        (1100.0, 260.0),
    ],
    &[
        (-60.0, 320.0),
        (110.0, 294.0),
        (300.0, 300.0),
        (450.0, 278.0),
        (600.0, 290.0),
        (760.0, 314.0),
        (910.0, 285.0),
        (1100.0, 290.0),
    ],
    &[
        (-60.0, 350.0),
        (110.0, 322.0),
        (280.0, 335.0),
        (460.0, 345.0),
        (640.0, 325.0),
        (860.0, 344.0),
        (1100.0, 330.0),
    ],
];
const BEZEL: f32 = 5.0;

/// The hills behind everything, for a window of [`BACK`].
const BACK: Vec2 = vec2(960.0, 700.0);
const BACK_HILLS: [&[(f32, f32)]; 4] = [
    &[
        (-100.0, 380.0),
        (0.0, 350.0),
        (150.0, 306.0),
        (290.0, 335.0),
        (450.0, 345.0),
        (610.0, 300.0),
        (780.0, 266.0),
        (960.0, 330.0),
        (1060.0, 370.0),
    ],
    &[
        (-100.0, 440.0),
        (0.0, 420.0),
        (170.0, 384.0),
        (350.0, 410.0),
        (530.0, 412.0),
        (700.0, 385.0),
        (840.0, 372.0),
        (960.0, 400.0),
        (1060.0, 420.0),
    ],
    &[
        (-100.0, 490.0),
        (0.0, 486.0),
        (240.0, 463.0),
        (480.0, 474.0),
        (720.0, 478.0),
        (960.0, 468.0),
        (1060.0, 466.0),
    ],
    &[
        (-100.0, 600.0),
        (0.0, 590.0),
        (240.0, 568.0),
        (480.0, 580.0),
        (720.0, 584.0),
        (960.0, 566.0),
        (1060.0, 560.0),
    ],
];
const STARS: [(f32, f32); 8] = [
    (90.0, 120.0),
    (40.0, 205.0),
    (262.0, 96.0),
    (640.0, 70.0),
    (760.0, 215.0),
    (880.0, 130.0),
    (240.0, 255.0),
    (700.0, 90.0),
];

/// The height of a hill at `x`: a smooth curve through its points.
fn height(hill: &[(f32, f32)], x: f32) -> f32 {
    let last = hill.len() - 1;
    let x = x.clamp(hill[0].0, hill[last].0);
    let i = hill.partition_point(|p| p.0 <= x).clamp(1, last) - 1;
    let slope = |i: usize| {
        let (a, b) = (hill[i.saturating_sub(1)], hill[(i + 1).min(last)]);
        (b.1 - a.1) / (b.0 - a.0)
    };
    let ((x0, y0), (x1, y1)) = (hill[i], hill[i + 1]);
    let width = x1 - x0;
    let t = (x - x0) / width;
    let (t2, t3) = (t * t, t * t * t);
    (2.0 * t3 - 3.0 * t2 + 1.0) * y0
        + (t3 - 2.0 * t2 + t) * width * slope(i)
        + (3.0 * t2 - 2.0 * t3) * y1
        + (t3 - t2) * width * slope(i + 1)
}

/// Draws a hill between `from` and `to`, down to `bottom`.
fn hill(
    painter: &Painter,
    points: &[(f32, f32)],
    (from, to): (f32, f32),
    bottom: f32,
    color: Color32,
    place: impl Fn(f32, f32) -> Pos2,
) {
    let steps = ((place(to, 0.0).x - place(from, 0.0).x) / 3.0).ceil();
    let steps = steps.max(1.0) as u32;
    let mut ground = Mesh::default();
    let mut edge = Vec::with_capacity(steps as usize + 1);
    for step in 0..=steps {
        let x = from + (to - from) * step as f32 / steps as f32;
        let top = place(x, height(points, x));
        ground.colored_vertex(top, color);
        ground.colored_vertex(pos2(top.x, bottom), color);
        edge.push(top);
        if step > 0 {
            let i = step * 2;
            ground.add_triangle(i - 2, i - 1, i);
            ground.add_triangle(i - 1, i, i + 1);
        }
    }
    painter.add(ground);
    // Lines have smooth edges, which bare triangles have not.
    painter.add(Shape::line(edge, Stroke::new(1.5, color)));
}

/// Draws the landscape behind everything. Returns the color for words on the sky.
pub fn backdrop(ui: &Ui, rect: Rect, palette: &Palette, sky: Sky, animate: bool) -> Color32 {
    let time = |seconds| if animate { seconds } else { 0.0 };
    let id = ui.id().with("sky");
    let night = ui
        .ctx()
        .animate_bool_with_time(id, sky == Sky::Night, time(0.6));
    let sun = match sky {
        Sky::Night => 420.0,
        Sky::Dusk => 322.0,
        Sky::Day => 118.0,
    };
    let sun = ui
        .ctx()
        .animate_value_with_time(id.with("sun"), sun, time(0.8));
    let mix = |pick: fn(&Back) -> Color32| pick(&palette.back).lerp_to_gamma(pick(&NIGHT), night);
    let scale = rect.size() / BACK;
    let place = |x: f32, y: f32| rect.min + vec2(x, y) * scale;
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, mix(|back| back.sky));
    if night > 0.0 {
        for (x, y) in STARS {
            painter.circle_filled(place(x, y), 1.4, NIGHT.words.gamma_multiply(night * 0.8));
        }
    }
    let radius = 42.0 * scale.min_elem();
    let color = palette.sun.gamma_multiply(1.0 - night);
    painter.circle_filled(place(98.0, sun), radius, color);
    let colors = [
        mix(|back| back.hills[0]),
        mix(|back| back.hills[1]),
        mix(|back| back.hills[2]),
        mix(|back| back.hills[3]),
    ];
    for (points, color) in BACK_HILLS.iter().zip(colors) {
        hill(painter, points, (0.0, BACK.x), rect.bottom(), color, place);
    }
    mix(|back| back.words)
}

/// Draws the `view` part of the wallpaper so that it fills `rect`.
fn landscape(painter: &Painter, rect: Rect, view: Rect, palette: &Palette) {
    let scale = rect.width() / view.width();
    let place = |x: f32, y: f32| rect.min + (vec2(x, y) - view.min.to_vec2()) * scale;
    let mut sky = Mesh::default();
    for y in [view.top(), view.bottom()] {
        let way = ((y + 60.0) / 448.0).clamp(0.0, 1.0);
        let color = palette.sky[0].lerp_to_gamma(palette.sky[1], way);
        sky.colored_vertex(place(view.left(), y), color);
        sky.colored_vertex(place(view.right(), y), color);
    }
    sky.add_triangle(0, 1, 2);
    sky.add_triangle(1, 2, 3);
    painter.add(sky);
    let (x, y, radius) = SUN;
    painter.circle_filled(place(x, y), radius * scale, palette.sun);
    for (points, color) in HILLS.iter().zip(palette.hills) {
        let across = (view.left(), view.right());
        hill(painter, points, across, rect.bottom(), color, place);
    }
}

fn bezel(painter: &Painter, rect: Rect, palette: &Palette) {
    let edge = Stroke::new(BEZEL, palette.bezel);
    painter.rect_stroke(rect, 8.0, edge, StrokeKind::Inside);
}

fn stand(painter: &Painter, screen: Rect, palette: &Palette, scale: f32) {
    let bottom = screen.center_bottom();
    let neck = vec2(screen.width() * 0.14, 30.0 * scale);
    let neck = Rect::from_center_size(bottom + vec2(0.0, 15.0 * scale), neck);
    painter.rect_filled(neck, 0.0, palette.metal);
    let foot = vec2(screen.width() * 0.36, 8.0 * scale);
    let foot = Rect::from_center_size(bottom + vec2(0.0, 32.0 * scale), foot);
    painter.rect_filled(foot, 2.0, palette.bezel);
}

fn pointer(painter: &Painter, screen: Rect) {
    let tip = screen.min + screen.size() * vec2(0.68, 0.62);
    let size = (screen.height() / 11.0).clamp(12.0, 24.0);
    let at = |x: f32, y: f32| tip + vec2(x, y) * size;
    let edge = Stroke::new(1.0, Color32::from_gray(20));
    // Two shapes, because the whole one is not convex.
    for points in [
        vec![
            at(0.24, 0.62),
            at(0.46, 1.12),
            at(0.62, 1.05),
            at(0.4, 0.55),
        ],
        vec![at(0.0, 0.0), at(0.0, 0.92), at(0.66, 0.66)],
    ] {
        painter.add(Shape::convex_polygon(points, Color32::WHITE, edge));
    }
}

/// What a screen has below it: a stand, or the base of a laptop.
const STAND: f32 = 36.0;
const BASE: f32 = 14.0;
const GAP: f32 = 24.0;
const FLOOR: f32 = 324.0 + STAND;

/// Where the corners of both screens are, what both need, and the line where the mouse crosses.
fn places(side: Side, laptop: bool) -> (Pos2, Pos2, Vec2, [Pos2; 2]) {
    let (first, second) = (FIRST.size(), SECOND.size());
    let foot = if laptop { BASE } else { STAND };
    let beside = FLOOR - second.y - foot;
    let over = (first.x - second.x) / 2.0;
    let half = GAP / 2.0;
    match side {
        Side::Right => (
            pos2(0.0, 0.0),
            pos2(first.x + GAP, beside),
            vec2(first.x + GAP + second.x, FLOOR),
            [
                pos2(first.x + half, beside),
                pos2(first.x + half, beside + second.y),
            ],
        ),
        Side::Left => (
            pos2(second.x + GAP, 0.0),
            pos2(0.0, beside),
            vec2(first.x + GAP + second.x, FLOOR),
            [
                pos2(second.x + half, beside),
                pos2(second.x + half, beside + second.y),
            ],
        ),
        Side::Above => {
            let top = second.y + foot + GAP;
            (
                pos2(0.0, top),
                pos2(over, 0.0),
                vec2(first.x, top + FLOOR),
                [pos2(over, top - half), pos2(over + second.x, top - half)],
            )
        }
        Side::Below => {
            let top = FLOOR + GAP;
            (
                pos2(0.0, 0.0),
                pos2(over, top),
                vec2(first.x, top + second.y + foot),
                [pos2(over, top - half), pos2(over + second.x, top - half)],
            )
        }
    }
}

/// Where the user has put the second screen, seen from the first.
fn side_of(way: Vec2) -> Side {
    let reach = (FIRST.size() + SECOND.size()) / 2.0;
    let way = way / reach;
    match (way.x.abs() > way.y.abs(), way.x > 0.0, way.y > 0.0) {
        (true, true, _) => Side::Right,
        (true, false, _) => Side::Left,
        (false, _, true) => Side::Below,
        (false, _, false) => Side::Above,
    }
}

/// Lets the user drag the second screen, or move it with the arrow keys.
fn moved(ui: &mut Ui, response: &Response, middle: Pos2) -> Option<Side> {
    if response.has_focus() {
        let filter = EventFilter {
            horizontal_arrows: true,
            vertical_arrows: true,
            ..Default::default()
        };
        ui.memory_mut(|memory| memory.set_focus_lock_filter(response.id, filter));
        for (key, side) in [
            (Key::ArrowLeft, Side::Left),
            (Key::ArrowRight, Side::Right),
            (Key::ArrowUp, Side::Above),
            (Key::ArrowDown, Side::Below),
        ] {
            if ui.input(|input| input.key_pressed(key)) {
                return Some(side);
            }
        }
    }
    response
        .drag_stopped()
        .then(|| side_of(response.rect.center() + travelled(ui, response) - middle))
}

/// How far the second screen has been dragged.
fn travelled(ui: &Ui, response: &Response) -> Vec2 {
    let id = response.id.with("way");
    let mut way: Vec2 = ui.data(|data| data.get_temp(id)).unwrap_or_default();
    if response.drag_started() {
        way = Vec2::ZERO;
    }
    if !response.dragged() && !response.drag_stopped() {
        return Vec2::ZERO;
    }
    if response.dragged() {
        way += response.drag_delta();
        ui.data_mut(|data| data.insert_temp(id, way));
    }
    way
}

/// Draws both screens in the middle of `space`, standing on its lower edge. Returns the side that
/// the user has moved the second one to.
pub fn show(ui: &mut Ui, space: Rect, palette: &Palette, desk: &Desk) -> Option<Side> {
    let (first, second, size, crossing) = places(desk.side, desk.laptop);
    let scale = (space.height() / size.y)
        .min(space.width() / (size.x + 50.0))
        .max(0.05);
    let corner = pos2(
        space.center().x - size.x * scale / 2.0,
        space.bottom() - size.y * scale,
    );
    let place = |at: Pos2| corner + at.to_vec2() * scale;
    let first = Rect::from_min_size(place(first), FIRST.size() * scale);
    let second = Rect::from_min_size(place(second), SECOND.size() * scale);

    let id = ui.id().with("second screen");
    let response = ui.interact(second, id, Sense::click_and_drag());
    let side = match desk.side {
        Side::Left => "left of",
        Side::Right => "right of",
        Side::Above => "above",
        Side::Below => "below",
    };
    let label = format!(
        "{}, {side} the other device. The arrow keys move it.",
        desk.name
    );
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &label));
    let new_side = moved(ui, &response, first.center());
    let second = second.translate(if new_side.is_some() {
        Vec2::ZERO
    } else {
        travelled(ui, &response)
    });
    if response.dragged() {
        ui.ctx().set_cursor_icon(eframe::egui::CursorIcon::Grabbing);
    } else if response.hovered() {
        ui.ctx().set_cursor_icon(eframe::egui::CursorIcon::Grab);
    }

    let painter = ui.painter();
    // With the second screen on the left, that one shows the left part of the picture.
    let (view, rest_view) = if desk.side == Side::Left {
        let way = vec2(SECOND.width() + GAP, 0.0);
        let left = Rect::from_min_size(pos2(0.0, SECOND.top()), SECOND.size());
        (FIRST.translate(way), left)
    } else {
        (FIRST, SECOND)
    };
    if desk.online {
        landscape(
            &painter.with_clip_rect(first.shrink(2.0)),
            first,
            view,
            palette,
        );
    } else {
        painter.rect_filled(first, 8.0, Color32::from_rgb(0x18, 0x11, 0x1f));
    }
    bezel(painter, first, palette);
    stand(painter, first, palette, scale);

    painter.rect_filled(second, 8.0, palette.blank);
    painter.text(
        second.center(),
        Align2::CENTER_CENTER,
        desk.words,
        FontId::proportional((34.0 * scale).clamp(9.0, 15.0)),
        palette.on_blank,
    );
    let id = ui.id().with("link");
    let linked = desk.link != Link::None;
    let time = if desk.animate { 0.6 } else { 0.0 };
    let way = ui.ctx().animate_bool_with_time(id, linked, time);
    // While the picture leaves, it is still the one that was there.
    let link = if linked {
        ui.data_mut(|data| data.insert_temp(id, desk.link == Link::Mirrored));
        desk.link
    } else if ui.data(|data| data.get_temp(id)).unwrap_or(false) {
        Link::Mirrored
    } else {
        Link::Extended
    };
    if way > 0.0 {
        let rest = (1.0 - way).powi(3);
        let from = if desk.side == Side::Left { 1.0 } else { -1.0 };
        landscape(
            &painter.with_clip_rect(second.shrink(2.0)),
            second.translate(vec2(from * second.width() * rest, 0.0)),
            if link == Link::Mirrored {
                view
            } else {
                rest_view
            },
            palette,
        );
    }
    bezel(painter, second, palette);
    if desk.laptop {
        let size = vec2(second.width() * 1.1, BASE * scale);
        let middle = second.center_bottom() + vec2(0.0, size.y / 2.0);
        let base = Rect::from_center_size(middle, size);
        painter.rect_filled(base, size.y / 2.0, palette.metal);
    } else {
        stand(painter, second, palette, scale);
    }
    if let Some(there) = desk.mouse {
        if !response.dragged() {
            let line = Stroke::new((6.0 * scale).max(3.0), palette.sun);
            painter.line_segment(crossing.map(place), line);
        }
        pointer(painter, if there { first } else { second });
    }
    if response.has_focus() {
        let edge = Stroke::new(2.0, palette.sun);
        painter.rect_stroke(second.expand(4.0), 11.0, edge, StrokeKind::Outside);
    }
    new_side
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hills_pass_through_their_points_and_cover_both_screens() {
        for hill in HILLS {
            for &(x, y) in hill {
                assert!((height(hill, x) - y).abs() < 0.01);
            }
            for x in 0..=960 {
                let y = height(hill, x as f32);
                assert!((100.0..=360.0).contains(&y), "{y} at {x}");
            }
        }
    }

    #[test]
    fn a_dragged_screen_goes_to_the_nearest_side() {
        for side in [Side::Left, Side::Right, Side::Above, Side::Below] {
            for laptop in [true, false] {
                let (first, second, size, _) = places(side, laptop);
                let first = Rect::from_min_size(first, FIRST.size());
                let second = Rect::from_min_size(second, SECOND.size());
                assert!(!first.intersects(second));
                let all = Rect::from_min_size(Pos2::ZERO, size);
                assert!(all.contains_rect(first) && all.contains_rect(second));
                assert_eq!(side_of(second.center() - first.center()), side);
            }
        }
    }
}
