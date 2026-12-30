//! An encoder that takes its pictures from a surface gets none while nothing changes on the
//! screen, and so cannot answer a wish for a keyframe.

use std::time::{Duration, Instant};

/// Longer than Android goes on repeating the last picture.
const PATIENCE: Duration = Duration::from_secs(1);

/// Notices that a wish for a keyframe stays without an answer. One for each start of an encoder.
#[derive(Default)]
pub struct Still {
    asked: Option<Instant>,
    /// Before its first picture, an encoder may just be slow to start.
    has_drawn: bool,
}

impl Still {
    /// `picture` is what came out just now, and whether it is a keyframe. Returns whether to start
    /// the encoder anew, which draws the screen again.
    pub fn look(&mut self, asks: bool, picture: Option<bool>, now: Instant) -> bool {
        self.has_drawn |= picture.is_some();
        if picture == Some(true) {
            self.asked = None;
        } else if asks {
            self.asked.get_or_insert(now);
        }
        self.has_drawn && self.asked.is_some_and(|at| now - at > PATIENCE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_still_screen_is_drawn_again_for_a_keyframe() {
        let start = Instant::now();
        let at = |millis| start + Duration::from_millis(millis);
        let mut still = Still::default();
        // It is slow to start.
        assert!(!still.look(true, None, at(0)));
        assert!(!still.look(true, None, at(5000)));
        assert!(!still.look(false, Some(true), at(5100)));
        // Nobody asks, so nothing is wrong with silence.
        assert!(!still.look(false, None, at(60_000)));
        assert!(!still.look(true, None, at(60_100)));
        // Other pictures are no answer.
        assert!(!still.look(false, Some(false), at(60_600)));
        assert!(still.look(false, None, at(61_200)));
    }
}
