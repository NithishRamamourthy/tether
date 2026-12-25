//! The app's icon: two linked screens, drawn here so that it is sharp in every size.

/// Width and height are `size`. Four bytes per pixel: red, green, blue, alpha.
pub fn rgba(size: u32) -> Vec<u8> {
    const ROSE: [u8; 3] = [176, 55, 90];
    const WHITE: [u8; 3] = [255, 255, 255];
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let at = |v: u32| (v as f32 + 0.5) / size as f32;
            let (x, y) = (at(x), at(y));
            // Each screen is a frame: inside the outer edge, but not inside the inner one.
            let within =
                |l: f32, t: f32, r: f32, b: f32| (l..r).contains(&x) && (t..b).contains(&y);
            let front = within(0.40, 0.44, 0.88, 0.80);
            let hole = within(0.48, 0.52, 0.80, 0.72);
            let back = within(0.12, 0.20, 0.60, 0.56) && !within(0.20, 0.28, 0.52, 0.48);
            let white = (front && !hole) || (back && !front);
            // Rounded corners.
            let corner = |v: f32| (0.18 - v.min(1.0 - v)).max(0.0);
            let inside = corner(x).hypot(corner(y)) <= 0.18;
            pixels.extend(if white { WHITE } else { ROSE });
            pixels.push(if inside { 255 } else { 0 });
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_icon_has_every_pixel_and_clear_corners() {
        let icon = super::rgba(32);
        assert_eq!(icon.len(), 32 * 32 * 4);
        assert_eq!(icon[3], 0);
        assert_eq!(icon[(16 * 32 + 16) * 4 + 3], 255);
    }
}
