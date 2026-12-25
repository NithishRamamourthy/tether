//! The two screens. The picture on the first continues on the second when they are one desktop.

use crate::theme::Palette;
use eframe::egui::{
    Align2, Color32, FontId, Mesh, Painter, Rect, Shape, Stroke, StrokeKind, Ui, pos2, vec2,
};

/// What the second screen shows.
#[derive(Clone, Copy, PartialEq)]
pub enum Link {
    None,
    /// It continues the first one.
    Extended,
    /// It shows the same.
    Mirrored,
}

pub struct Desk<'a> {
    pub link: Link,
    /// Whether the first device is there.
    pub online: bool,
    /// Whether this device, the second one, is a laptop.
    pub laptop: bool,
    pub words: &'a str,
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

/// Draws the `view` part of the landscape so that it fills `rect`.
fn landscape(painter: &Painter, rect: Rect, view: Rect, palette: &Palette, online: bool) {
    // A device that is off has no color.
    let tone = |color: Color32| {
        if online {
            return color;
        }
        let light = u32::from(color.r()) * 3 + u32::from(color.g()) * 6 + u32::from(color.b());
        Color32::from_gray((38 + light / 30) as u8)
    };
    let scale = rect.width() / view.width();
    let place = |x: f32, y: f32| rect.min + (vec2(x, y) - view.min.to_vec2()) * scale;

    let mut sky = Mesh::default();
    for y in [view.top(), view.bottom()] {
        let way = ((y + 60.0) / 448.0).clamp(0.0, 1.0);
        let color = tone(palette.sky[0].lerp_to_gamma(palette.sky[1], way));
        sky.colored_vertex(place(view.left(), y), color);
        sky.colored_vertex(place(view.right(), y), color);
    }
    sky.add_triangle(0, 1, 2);
    sky.add_triangle(1, 2, 3);
    painter.add(sky);
    let (x, y, radius) = SUN;
    painter.circle_filled(place(x, y), radius * scale, tone(palette.sun));

    for (hill, color) in HILLS.iter().zip(palette.hills) {
        let color = tone(color);
        let steps = (rect.width() / 3.0).ceil().max(1.0) as u32;
        let mut ground = Mesh::default();
        let mut edge = Vec::with_capacity(steps as usize + 1);
        for step in 0..=steps {
            let x = view.left() + view.width() * step as f32 / steps as f32;
            let top = place(x, height(hill, x));
            ground.colored_vertex(top, color);
            ground.colored_vertex(pos2(top.x, rect.bottom()), color);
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
}

fn bezel(painter: &Painter, rect: Rect, palette: &Palette) {
    let edge = Stroke::new(BEZEL, palette.bezel);
    painter.rect_stroke(rect, 8.0, edge, StrokeKind::Inside);
}

fn stand(painter: &Painter, screen: Rect, palette: &Palette) {
    let bottom = screen.center_bottom();
    let neck = Rect::from_center_size(bottom + vec2(0.0, 10.0), vec2(screen.width() * 0.16, 20.0));
    painter.rect_filled(neck, 0.0, palette.metal);
    let foot = Rect::from_center_size(bottom + vec2(0.0, 21.5), vec2(screen.width() * 0.36, 5.0));
    painter.rect_filled(foot, 2.0, palette.bezel);
}

/// Draws both screens in the middle of the available width, `height` high.
pub fn show(ui: &mut Ui, palette: &Palette, desk: &Desk, height: f32) {
    let (space, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), height),
        eframe::egui::Sense::hover(),
    );
    let painter = ui.painter_at(space);
    // Below the screens stand 24 points of metal.
    let scale = ((height - 24.0) / FIRST.height()).min(space.width() / 1010.0);
    let floor = space.bottom() - 24.0;
    let left = space.center().x - 484.0 * scale;

    let size = FIRST.size() * scale;
    let first = Rect::from_min_size(pos2(left, floor - size.y), size);
    landscape(
        &painter.with_clip_rect(first.shrink(2.0)),
        first,
        FIRST,
        palette,
        desk.online,
    );
    bezel(&painter, first, palette);
    stand(&painter, first, palette);

    let size = SECOND.size() * scale;
    // A laptop has its base where the other screen has its foot.
    let bottom = if desk.laptop { floor + 15.0 } else { floor };
    let corner = pos2(left + SECOND.left() * scale, bottom - size.y);
    let second = Rect::from_min_size(corner, size);
    painter.rect_filled(second, 8.0, palette.blank);
    painter.text(
        second.center(),
        Align2::CENTER_CENTER,
        desk.words,
        FontId::proportional(14.0),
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
        let view = if link == Link::Mirrored {
            FIRST
        } else {
            SECOND
        };
        landscape(
            &painter.with_clip_rect(second.shrink(2.0)),
            second.translate(vec2(-second.width() * rest, 0.0)),
            view,
            palette,
            true,
        );
    }
    bezel(&painter, second, palette);
    if desk.laptop {
        let size = vec2(second.width() * 1.12, 9.0);
        let base = Rect::from_center_size(second.center_bottom() + vec2(0.0, 4.5), size);
        painter.rect_filled(base, 4.0, palette.metal);
    } else {
        stand(&painter, second, palette);
    }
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
}
