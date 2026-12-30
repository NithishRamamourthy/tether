//! What a mouse and a keyboard mean on a phone or TV: a finger, a few keys, and text.
//!
//! Kotlin carries it out as an accessibility service. That one knows one finger, text, and the
//! buttons of the system, and nothing else, so everything is brought down to these here.

use proto::wire::{InputEvent, MouseButton};

/// 65535 is the right or bottom edge.
type Point = (u16, u16);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hand {
    Down(Point),
    Move(Point),
    Up,
    /// 120 is one notch of the wheel. Positive is up, or right.
    Scroll {
        at: Point,
        by: i16,
        across: bool,
    },
    /// `back`, `home` or `recents`.
    Do(&'static str),
    Text(char),
    /// `enter`, `delete`, `erase`, `tab`, `up`, `down`, `left`, `right`, `start`, `end`.
    Key(&'static str),
}

/// How far one count of a raw mouse goes.
const COUNT: i32 = 40;

const SHIFTS: [u8; 2] = [0x2a, 0x36];
const CTRL: u8 = 0x1d;
const ALT: u8 = 0x38;

/// Where a row of keys begins, what it types, and what with Shift.
const ROWS: [(u8, &str, &str); 6] = [
    (0x02, "1234567890-=", "!@#$%^&*()_+"),
    (0x10, "qwertyuiop[]", "QWERTYUIOP{}"),
    (0x1e, "asdfghjkl;'`", "ASDFGHJKL:\"~"),
    (0x2b, "\\zxcvbnm,./", "|ZXCVBNM<>?"),
    (0x39, " ", " "),
    (0x56, "\\", "|"),
];

#[derive(Default)]
pub struct Hands {
    at: Point,
    is_down: bool,
    has_shift: bool,
    /// Ctrl and Alt. With them a letter is no letter.
    held: [bool; 2],
}

impl Hands {
    pub fn is_down(&self) -> bool {
        self.is_down
    }

    pub fn take(&mut self, event: InputEvent) -> Option<Hand> {
        match event {
            InputEvent::MoveTo { x, y } => self.go((x, y)),
            InputEvent::MoveBy { dx, dy } => {
                let by = |from: u16, by: i16| {
                    (i32::from(from) + i32::from(by) * COUNT).clamp(0, u16::MAX.into()) as u16
                };
                self.go((by(self.at.0, dx), by(self.at.1, dy)))
            }
            InputEvent::Button {
                button: MouseButton::Left,
                down,
            } => {
                let changed = self.is_down != down;
                self.is_down = down;
                changed.then_some(if down { Hand::Down(self.at) } else { Hand::Up })
            }
            InputEvent::Button { button, down: true } => match button {
                MouseButton::Right => Some(Hand::Do("back")),
                MouseButton::Middle => Some(Hand::Do("home")),
                _ => None,
            },
            InputEvent::Wheel { horizontal, delta } if delta != 0 => Some(Hand::Scroll {
                at: self.at,
                by: delta,
                across: horizontal,
            }),
            InputEvent::Key {
                scan,
                extended,
                down,
            } => self.key(scan, extended, down),
            InputEvent::Text(text) => match text {
                '\n' | '\r' => Some(Hand::Key("enter")),
                '\t' => Some(Hand::Key("tab")),
                '\u{8}' => Some(Hand::Key("erase")),
                text => (!text.is_control()).then_some(Hand::Text(text)),
            },
            InputEvent::ReleaseAll => {
                self.has_shift = false;
                self.held = [false; 2];
                std::mem::take(&mut self.is_down).then_some(Hand::Up)
            }
            _ => None,
        }
    }

    /// A finger that does not touch leaves no trace, so only the place is noted then.
    fn go(&mut self, to: Point) -> Option<Hand> {
        let moved = std::mem::replace(&mut self.at, to) != to;
        (self.is_down && moved).then_some(Hand::Move(to))
    }

    fn key(&mut self, scan: u8, extended: bool, down: bool) -> Option<Hand> {
        if SHIFTS.contains(&scan) && !extended {
            self.has_shift = down;
            return None;
        }
        if let Some(at) = [CTRL, ALT].iter().position(|key| *key == scan) {
            self.held[at] = down;
            return None;
        }
        if !down {
            return None;
        }
        let key = match (scan, extended) {
            (0x01, false) => return Some(Hand::Do("back")),
            // The Windows key.
            (0x5b | 0x5c, true) => return Some(Hand::Do("home")),
            // Alt+Tab.
            (0x0f, false) if self.held[1] => return Some(Hand::Do("recents")),
            (0x1c, _) => "enter",
            (0x0e, false) => "erase",
            (0x0f, false) => "tab",
            (0x53, true) => "delete",
            (0x48, true) => "up",
            (0x50, true) => "down",
            (0x4b, true) => "left",
            (0x4d, true) => "right",
            (0x47, true) => "start",
            (0x4f, true) => "end",
            _ => return self.letter(scan, extended),
        };
        Some(Hand::Key(key))
    }

    /// The PC says which key it was and not which letter. Without its layout we take the American
    /// one. A viewer that knows the letter sends [`InputEvent::Text`].
    fn letter(&self, scan: u8, extended: bool) -> Option<Hand> {
        if extended || self.held != [false; 2] {
            return None;
        }
        ROWS.iter().find_map(|(first, plain, shifted)| {
            let place = usize::from(scan.checked_sub(*first)?);
            let row = if self.has_shift { shifted } else { plain };
            row.chars().nth(place).map(Hand::Text)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(events: &[InputEvent]) -> Vec<Hand> {
        let mut hands = Hands::default();
        events.iter().filter_map(|e| hands.take(*e)).collect()
    }

    fn key(scan: u8, down: bool) -> InputEvent {
        InputEvent::Key {
            scan,
            extended: false,
            down,
        }
    }

    #[test]
    fn a_finger_moves_only_while_it_touches() {
        let left = |down| InputEvent::Button {
            button: MouseButton::Left,
            down,
        };
        let to = |x, y| InputEvent::MoveTo { x, y };
        let done = all(&[
            to(5, 5),
            left(true),
            left(true),
            to(9, 9),
            to(9, 9),
            InputEvent::ReleaseAll,
            to(1, 1),
            left(false),
        ]);
        assert_eq!(done, [Hand::Down((5, 5)), Hand::Move((9, 9)), Hand::Up]);
    }

    #[test]
    fn keys_type_letters_or_do_something() {
        let done = all(&[
            key(0x2a, true),
            key(0x10, true),
            key(0x10, false),
            key(0x2a, false),
            key(0x35, true),
            key(0x2c, true),
            key(0x1c, true),
            // Ctrl+C is no letter.
            key(0x1d, true),
            key(0x2e, true),
            key(0x1d, false),
            key(0x01, true),
            InputEvent::Text('é'),
            InputEvent::Text('\n'),
            InputEvent::Text('\u{1b}'),
        ]);
        let expected = [
            Hand::Text('Q'),
            Hand::Text('/'),
            Hand::Text('z'),
            Hand::Key("enter"),
            Hand::Do("back"),
            Hand::Text('é'),
            Hand::Key("enter"),
        ];
        assert_eq!(done, expected);
    }
}
