//! What two devices say to each other that share a mouse and keyboard. Every message has the same
//! length.

use crate::wire::InputEvent;

/// How many steps a movement has for each unit of 1/96 inch, so that slow ones are not lost.
pub const STEPS: f32 = 16.0;

/// One end of a desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Above,
    Below,
}

impl Side {
    pub fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::Above => Self::Below,
            Self::Below => Self::Above,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message {
    /// Whoever has the mouse gets this from the hands at the other computer. Movements are in
    /// [`STEPS`].
    Input(InputEvent),
    /// The mouse goes to you, and arrives at this part of the edge between us: 0 is the top or
    /// the left end, 65535 the other one.
    Enter { at: u16 },
    /// The mouse is mine again.
    Take,
    /// Your screen has mine at this side.
    Neighbour(Side),
    /// Everybody uses their own mouse until this is taken back. The connection stays.
    Pause(bool),
    /// Nothing is new, but I am here.
    Alive,
}

#[derive(Debug, PartialEq)]
pub struct Malformed;

const SIDES: [Side; 4] = [Side::Left, Side::Right, Side::Above, Side::Below];

impl Message {
    pub const LEN: usize = 1 + InputEvent::LEN;

    pub fn encode(&self) -> [u8; Self::LEN] {
        let mut out = [0; Self::LEN];
        match *self {
            Self::Input(event) => {
                out[0] = 1;
                out[1..].copy_from_slice(&event.encode());
            }
            Self::Enter { at } => {
                let [high, low] = at.to_be_bytes();
                out[..3].copy_from_slice(&[2, high, low]);
            }
            Self::Take => out[0] = 3,
            Self::Neighbour(side) => {
                let number = SIDES.iter().position(|&s| s == side).unwrap_or_default();
                out[..2].copy_from_slice(&[4, number as u8]);
            }
            Self::Pause(paused) => out[..2].copy_from_slice(&[5, paused.into()]),
            Self::Alive => out[0] = 6,
        }
        out
    }

    pub fn parse(bytes: &[u8; Self::LEN]) -> Result<Self, Malformed> {
        let message = match bytes[0] {
            1 => match InputEvent::parse(&bytes[1..]).map_err(|_| Malformed)? {
                // These mean nothing here.
                InputEvent::Pad { .. } | InputEvent::MoveTo { .. } => {
                    return Err(Malformed);
                }
                event => Self::Input(event),
            },
            2 => Self::Enter {
                at: u16::from_be_bytes([bytes[1], bytes[2]]),
            },
            3 => Self::Take,
            4 => Self::Neighbour(*SIDES.get(usize::from(bytes[1])).ok_or(Malformed)?),
            5 => Self::Pause(bytes[1] != 0),
            6 => Self::Alive,
            _ => return Err(Malformed),
        };
        Ok(message)
    }

    /// Adds a movement to the one before, if they fit into one. The mouse may report thousands
    /// in a second.
    pub fn joined(self, next: Self) -> Option<Self> {
        let by = |message| match message {
            Self::Input(InputEvent::MoveBy { dx, dy }) => Some((dx, dy)),
            _ => None,
        };
        let ((ax, ay), (bx, by)) = (by(self)?, by(next)?);
        Some(Self::Input(InputEvent::MoveBy {
            dx: ax.checked_add(bx)?,
            dy: ay.checked_add(by)?,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn moved(dx: i16, dy: i16) -> Message {
        Message::Input(InputEvent::MoveBy { dx, dy })
    }

    #[test]
    fn messages_round_trip() {
        let mut all = vec![
            moved(-5, 300),
            Message::Input(InputEvent::Key {
                scan: 30,
                extended: true,
                down: true,
            }),
            Message::Input(InputEvent::ReleaseAll),
            Message::Input(InputEvent::Text('ä')),
            Message::Enter { at: 0x1234 },
            Message::Take,
            Message::Pause(true),
            Message::Pause(false),
            Message::Alive,
        ];
        all.extend(SIDES.map(Message::Neighbour));
        for message in all {
            assert_eq!(Message::parse(&message.encode()), Ok(message));
        }
        let place = InputEvent::MoveTo { x: 1, y: 2 };
        let place = [&[1][..], &place.encode()].concat();
        assert!(Message::parse(&place.try_into().unwrap()).is_err());
    }

    #[test]
    fn movements_are_joined_and_nothing_else() {
        assert_eq!(moved(1, 2).joined(moved(3, -4)), Some(moved(4, -2)));
        assert_eq!(moved(i16::MAX, 0).joined(moved(1, 0)), None);
        assert_eq!(moved(1, 2).joined(Message::Alive), None);
        assert_eq!(Message::Take.joined(moved(1, 2)), None);
    }

    proptest! {
        #[test]
        fn nothing_panics(bytes in any::<[u8; Message::LEN]>()) {
            let _ = Message::parse(&bytes);
        }
    }
}
