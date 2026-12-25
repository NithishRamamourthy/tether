//! Turns text from a phone's keyboard into input for the host.
//!
//! Such a keyboard delivers words and emoji, not keys. The host types them as text. Shortcuts
//! still have to be keys, and so does everything for a host that does not know text yet.

use proto::wire::InputEvent;

const SHIFT: u8 = 0x2A;
const ENTER: u8 = 0x1C;
const TAB: u8 = 0x0F;

/// The keys of the US layout by scan code: the first one, then the characters without and with
/// Shift.
const ROWS: [(u8, &str, &str); 5] = [
    (0x02, "1234567890-=", "!@#$%^&*()_+"),
    (0x10, "qwertyuiop[]", "QWERTYUIOP{}"),
    (0x1E, "asdfghjkl;'`", "ASDFGHJKL:\"~"),
    (0x2B, "\\zxcvbnm,./", "|ZXCVBNM<>?"),
    (0x39, " ", " "),
];

/// The scan code, and whether Shift is needed.
fn key(c: char) -> Option<(u8, bool)> {
    match c {
        '\n' => return Some((ENTER, false)),
        '\t' => return Some((TAB, false)),
        _ => {}
    }
    ROWS.iter().find_map(|&(first, plain, shifted)| {
        let find = |row: &str| row.chars().position(|k| k == c);
        find(plain)
            .map(|n| (first + n as u8, false))
            .or_else(|| find(shifted).map(|n| (first + n as u8, true)))
    })
}

fn press(scan: u8, down: bool) -> InputEvent {
    InputEvent::Key {
        scan,
        extended: false,
        down,
    }
}

/// How the host gets the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Text,
    /// Ctrl, Alt or the like is held, or the host is too old for text.
    Keys,
}

/// What to send for `text`, and how many characters cannot be sent this way.
pub fn events(text: &str, by: By) -> (Vec<InputEvent>, usize) {
    let (mut events, mut lost) = (Vec::new(), 0);
    for c in text.chars() {
        // Enter and Tab do something, instead of only adding a character.
        let as_key = by == By::Keys || matches!(c, '\n' | '\t');
        match key(c) {
            Some((scan, shift)) if as_key => {
                if shift {
                    events.push(press(SHIFT, true));
                }
                events.extend([press(scan, true), press(scan, false)]);
                if shift {
                    events.push(press(SHIFT, false));
                }
            }
            _ if as_key || c.is_control() => lost += 1,
            _ => events.push(InputEvent::Text(c)),
        }
    }
    (events, lost)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_where_the_layout_has_them() {
        for (c, expected) in [
            ('a', (0x1E, false)),
            ('Z', (0x2C, true)),
            ('0', (0x0B, false)),
            ('+', (0x0D, true)),
            ('`', (0x29, false)),
            ('\'', (0x28, false)),
            ('/', (0x35, false)),
            ('\\', (0x2B, false)),
            (' ', (0x39, false)),
            ('\n', (ENTER, false)),
        ] {
            assert_eq!(key(c), Some(expected), "{c:?}");
        }
        assert_eq!(key('é'), None);
    }

    #[test]
    fn text_stays_text_except_for_enter() {
        let (sent, lost) = events("é🚣\n", By::Text);
        let expected = [
            InputEvent::Text('é'),
            InputEvent::Text('🚣'),
            press(ENTER, true),
            press(ENTER, false),
        ];
        assert_eq!((sent.as_slice(), lost), (&expected[..], 0));
    }

    #[test]
    fn keys_go_down_and_up_again() {
        let (sent, lost) = events("aBé\r", By::Keys);
        assert_eq!(lost, 2);
        let expected = [
            press(0x1E, true),
            press(0x1E, false),
            press(SHIFT, true),
            press(0x30, true),
            press(0x30, false),
            press(SHIFT, false),
        ];
        assert_eq!(sent, expected);
    }
}
