//! What the two sides say to each other, inside sealed packets or on the control stream.
//!
//! All numbers are big endian. Times are nanoseconds on the sender's own clock.

use crate::{ProtoError, Result};

/// Reads fields one after another. Running out of bytes is an error.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn bytes(&mut self, len: usize) -> Result<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(len).ok_or(ProtoError::Malformed)?;
        self.0 = rest;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let (taken, rest) = self.0.split_first_chunk().ok_or(ProtoError::Malformed)?;
        self.0 = rest;
        Ok(*taken)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.array::<1>()?[0])
    }

    fn u16(&mut self) -> Result<u16> {
        self.array().map(u16::from_be_bytes)
    }

    fn i16(&mut self) -> Result<i16> {
        self.array().map(i16::from_be_bytes)
    }

    fn u32(&mut self) -> Result<u32> {
        self.array().map(u32::from_be_bytes)
    }

    fn u64(&mut self) -> Result<u64> {
        self.array().map(u64::from_be_bytes)
    }

    fn bool(&mut self) -> Result<bool> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(ProtoError::Malformed),
        }
    }

    /// Everything must have been read.
    fn end(self) -> Result<()> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(ProtoError::Malformed)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum VideoCodec {
    Hevc = 1,
    Av1 = 2,
}

impl VideoCodec {
    fn from_byte(byte: u8) -> Result<Self> {
        match byte {
            1 => Ok(Self::Hevc),
            2 => Ok(Self::Av1),
            _ => Err(ProtoError::Malformed),
        }
    }
}

/// In front of every compressed frame, before it is split into packets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoHeader {
    pub codec: VideoCodec,
    pub keyframe: bool,
    pub width: u16,
    pub height: u16,
    pub composed: u64,
    pub captured: u64,
    pub encoded: u64,
}

impl VideoHeader {
    pub const LEN: usize = 30;

    pub fn write(&self, out: &mut Vec<u8>) {
        out.extend([self.codec as u8, self.keyframe.into()]);
        out.extend(self.width.to_be_bytes());
        out.extend(self.height.to_be_bytes());
        for time in [self.composed, self.captured, self.encoded] {
            out.extend(time.to_be_bytes());
        }
    }

    /// Returns the header and the compressed picture after it.
    pub fn parse(bytes: &[u8]) -> Result<(Self, &[u8])> {
        let mut r = Reader(bytes);
        let header = Self {
            codec: VideoCodec::from_byte(r.u8()?)?,
            keyframe: r.bool()?,
            width: r.u16()?,
            height: r.u16()?,
            composed: r.u64()?,
            captured: r.u64()?,
            encoded: r.u64()?,
        };
        Ok((header, r.0))
    }
}

/// Viewer to host, many times a second: how the stream is arriving.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Echoed in the next [`Status`].
    pub time: u64,
    /// The picture is broken up to this frame, so a keyframe with a higher id is needed. It is
    /// repeated until that keyframe arrives, so losing a report does no harm.
    pub broken: Option<u32>,
    /// Totals since the start of the stream.
    pub packets_received: u64,
    pub packets_expected: u64,
    pub bytes_received: u64,
    /// How long packets currently wait in network queues, in microseconds.
    pub queue_us: u32,
}

impl Report {
    pub fn write(&self, out: &mut Vec<u8>) {
        out.extend(self.time.to_be_bytes());
        out.push(self.broken.is_some().into());
        out.extend(self.broken.unwrap_or(0).to_be_bytes());
        for total in [
            self.packets_received,
            self.packets_expected,
            self.bytes_received,
        ] {
            out.extend(total.to_be_bytes());
        }
        out.extend(self.queue_us.to_be_bytes());
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut r = Reader(bytes);
        let time = r.u64()?;
        let is_broken = r.bool()?;
        let broken = r.u32()?;
        let report = Self {
            time,
            broken: is_broken.then_some(broken),
            packets_received: r.u64()?,
            packets_expected: r.u64()?,
            bytes_received: r.u64()?,
            queue_us: r.u32()?,
        };
        r.end()?;
        Ok(report)
    }
}

/// Where the host's cursor is and how it looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CursorState {
    /// False if a program hides it.
    pub visible: bool,
    /// Whether it is on the streamed display, and not on another one.
    pub inside: bool,
    /// The [`CursorShape::id`] to show. Zero until a shape is known.
    pub shape: u32,
    /// Position in the picture, where 65535 is the right or bottom edge.
    pub x: u16,
    pub y: u16,
}

/// Host to viewer: the answer to a [`Report`] or an input packet. Also sent on its own when
/// something in it changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// The newest [`Report::time`], and how long ago it arrived.
    pub echo: u64,
    pub echo_age: u64,
    pub time: u64,
    /// The newest frame that was sent completely. Zero before the first.
    pub last_frame: u32,
    /// All input events before this number have been applied.
    pub next_input: u32,
    pub cursor: CursorState,
}

impl Status {
    pub fn write(&self, out: &mut Vec<u8>) {
        for time in [self.echo, self.echo_age, self.time] {
            out.extend(time.to_be_bytes());
        }
        out.extend(self.last_frame.to_be_bytes());
        out.extend(self.next_input.to_be_bytes());
        out.extend([u8::from(self.cursor.visible), self.cursor.inside.into()]);
        out.extend(self.cursor.shape.to_be_bytes());
        out.extend(self.cursor.x.to_be_bytes());
        out.extend(self.cursor.y.to_be_bytes());
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut r = Reader(bytes);
        let status = Self {
            echo: r.u64()?,
            echo_age: r.u64()?,
            time: r.u64()?,
            last_frame: r.u32()?,
            next_input: r.u32()?,
            cursor: CursorState {
                visible: r.bool()?,
                inside: r.bool()?,
                shape: r.u32()?,
                x: r.u16()?,
                y: r.u16()?,
            },
        };
        r.end()?;
        Ok(status)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MouseButton {
    Left = 1,
    Right = 2,
    Middle = 3,
    Back = 4,
    Forward = 5,
}

impl MouseButton {
    fn from_byte(byte: u8) -> Result<Self> {
        Ok(match byte {
            1 => Self::Left,
            2 => Self::Right,
            3 => Self::Middle,
            4 => Self::Back,
            5 => Self::Forward,
            _ => return Err(ProtoError::Malformed),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputEvent {
    /// A hardware scan code, so the host's keyboard layout applies.
    Key {
        scan: u8,
        extended: bool,
        down: bool,
    },
    Button {
        button: MouseButton,
        down: bool,
    },
    /// Position in the picture, where 65535 is the right or bottom edge.
    MoveTo {
        x: u16,
        y: u16,
    },
    /// Raw mouse counts, for games.
    MoveBy {
        dx: i16,
        dy: i16,
    },
    /// 120 per notch; positive is up, or right.
    Wheel {
        horizontal: bool,
        delta: i16,
    },
    /// Lets go of every key and button.
    ReleaseAll,
}

impl InputEvent {
    /// Every event is this long, so a packet's event count follows from its length.
    const LEN: usize = 5;

    fn encode(&self) -> [u8; Self::LEN] {
        let pair = |tag: u8, a: [u8; 2], b: [u8; 2]| [tag, a[0], a[1], b[0], b[1]];
        match *self {
            Self::Key {
                scan,
                extended,
                down,
            } => [1, scan, extended.into(), down.into(), 0],
            Self::Button { button, down } => [2, button as u8, down.into(), 0, 0],
            Self::MoveTo { x, y } => pair(3, x.to_be_bytes(), y.to_be_bytes()),
            Self::MoveBy { dx, dy } => pair(4, dx.to_be_bytes(), dy.to_be_bytes()),
            Self::Wheel { horizontal, delta } => {
                pair(5, [horizontal.into(), 0], delta.to_be_bytes())
            }
            Self::ReleaseAll => [6, 0, 0, 0, 0],
        }
    }

    fn parse(bytes: &[u8]) -> Result<Self> {
        let mut r = Reader(bytes);
        Ok(match r.u8()? {
            1 => Self::Key {
                scan: r.u8()?,
                extended: r.bool()?,
                down: r.bool()?,
            },
            2 => Self::Button {
                button: MouseButton::from_byte(r.u8()?)?,
                down: r.bool()?,
            },
            3 => Self::MoveTo {
                x: r.u16()?,
                y: r.u16()?,
            },
            4 => Self::MoveBy {
                dx: r.i16()?,
                dy: r.i16()?,
            },
            5 => {
                let horizontal = r.bool()?;
                r.u8()?;
                Self::Wheel {
                    horizontal,
                    delta: r.i16()?,
                }
            }
            6 => Self::ReleaseAll,
            _ => return Err(ProtoError::Malformed),
        })
    }
}

/// Input events with consecutive numbers, starting at `first`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputPacket {
    pub first: u32,
    pub events: Vec<InputEvent>,
}

impl InputPacket {
    pub const MAX_EVENTS: usize = 200;

    pub fn write<'a>(
        first: u32,
        events: impl IntoIterator<Item = &'a InputEvent>,
        out: &mut Vec<u8>,
    ) {
        out.extend(first.to_be_bytes());
        for event in events.into_iter().take(Self::MAX_EVENTS) {
            out.extend(event.encode());
        }
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut r = Reader(bytes);
        let first = r.u32()?;
        let (events, rest) = r.0.as_chunks::<{ InputEvent::LEN }>();
        if !rest.is_empty() || events.len() > Self::MAX_EVENTS {
            return Err(ProtoError::Malformed);
        }
        Ok(Self {
            first,
            events: events
                .iter()
                .map(|e| InputEvent::parse(e))
                .collect::<Result<_>>()?,
        })
    }
}

/// One slice of sound, together with the one before it, so that a single lost packet costs
/// nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioPacket<'a> {
    /// Counts slices, starting anywhere.
    pub number: u32,
    /// When the slice was captured.
    pub time: u64,
    pub current: &'a [u8],
    /// Empty if there was none.
    pub previous: &'a [u8],
}

impl<'a> AudioPacket<'a> {
    pub const MAX_SLICE: usize = 500;

    pub fn write(&self, out: &mut Vec<u8>) {
        out.extend(self.number.to_be_bytes());
        out.extend(self.time.to_be_bytes());
        out.extend((self.current.len() as u16).to_be_bytes());
        out.extend(self.current);
        out.extend(self.previous);
    }

    pub fn parse(bytes: &'a [u8]) -> Result<Self> {
        let mut r = Reader(bytes);
        let (number, time, len) = (r.u32()?, r.u64()?, r.u16()?);
        let current = r.bytes(len.into())?;
        if current.is_empty() || current.len() > Self::MAX_SLICE || r.0.len() > Self::MAX_SLICE {
            return Err(ProtoError::Malformed);
        }
        Ok(Self {
            number,
            time,
            current,
            previous: r.0,
        })
    }
}

/// What the viewer asks for when a session begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Start {
    pub codec: VideoCodec,
    /// The viewer's refresh rate; more frames than that would be wasted.
    pub max_fps: u16,
    /// Zero lets the host decide.
    pub max_mbps: u16,
    pub audio: bool,
    /// Extend the host's desktop onto a new display of this width and height, and show that.
    pub second_monitor: Option<(u16, u16)>,
    /// Let the shared display have this width and height, and `max_fps` as its refresh rate, for
    /// as long as the viewer is there. Never together with `second_monitor`.
    pub match_display: Option<(u16, u16)>,
}

/// A cursor image. The pixels are straight-alpha RGBA, top row first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CursorShape {
    /// Never zero.
    pub id: u32,
    pub width: u16,
    pub height: u16,
    pub hot_x: u16,
    pub hot_y: u16,
    pub rgba: Vec<u8>,
}

impl CursorShape {
    pub const MAX_SIDE: u16 = 256;
}

/// Messages on the control stream, each preceded by its length.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Control {
    Start(Start),
    /// The host is ready for media packets at this UDP port.
    Started {
        port: u16,
    },
    CursorShape(CursorShape),
    /// The host cannot continue, for this reason.
    Failed(String),
    /// The host needs more time before it can start, for example to ask a person.
    Preparing,
    /// Someone took the second monitor away on the host. Do not ask for it again.
    Removed,
    /// Something that the person at the viewer should know. The session goes on.
    Notice(String),
}

impl Control {
    pub const MAX_LEN: usize = 512 << 10;
    const MAX_REASON: usize = 500;

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        match self {
            Self::Start(start) => {
                out.extend([1, start.codec as u8]);
                out.extend(start.max_fps.to_be_bytes());
                out.extend(start.max_mbps.to_be_bytes());
                out.push(start.audio.into());
                // No display is that small, so zero stands for none.
                for size in [start.second_monitor, start.match_display] {
                    let (width, height) = size.unwrap_or_default();
                    out.extend(width.to_be_bytes());
                    out.extend(height.to_be_bytes());
                }
            }
            Self::Started { port } => {
                out.push(2);
                out.extend(port.to_be_bytes());
            }
            Self::CursorShape(shape) => {
                out.push(3);
                out.extend(shape.id.to_be_bytes());
                for n in [shape.width, shape.height, shape.hot_x, shape.hot_y] {
                    out.extend(n.to_be_bytes());
                }
                out.extend(&shape.rgba);
            }
            Self::Failed(reason) | Self::Notice(reason) => {
                out.push(if matches!(self, Self::Failed(_)) {
                    4
                } else {
                    9
                });
                out.extend(
                    reason
                        .chars()
                        .take(Self::MAX_REASON / 4)
                        .collect::<String>()
                        .bytes(),
                );
            }
            Self::Preparing => out.push(5),
            Self::Removed => out.push(6),
        }
        out
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut r = Reader(bytes);
        let message = match r.u8()? {
            1 => {
                let start = Start {
                    codec: VideoCodec::from_byte(r.u8()?)?,
                    max_fps: r.u16()?,
                    max_mbps: r.u16()?,
                    audio: r.bool()?,
                    second_monitor: Some((r.u16()?, r.u16()?)).filter(|&size| size != (0, 0)),
                    match_display: Some((r.u16()?, r.u16()?)).filter(|&size| size != (0, 0)),
                };
                if start.second_monitor.is_some() && start.match_display.is_some() {
                    return Err(ProtoError::Malformed);
                }
                Self::Start(start)
            }
            2 => Self::Started { port: r.u16()? },
            3 => {
                let id = r.u32()?;
                let (width, height) = (r.u16()?, r.u16()?);
                let (hot_x, hot_y) = (r.u16()?, r.u16()?);
                let sides = 1..=CursorShape::MAX_SIDE;
                if id == 0
                    || !sides.contains(&width)
                    || !sides.contains(&height)
                    || hot_x >= width
                    || hot_y >= height
                {
                    return Err(ProtoError::Malformed);
                }
                let rgba = r.bytes(usize::from(width) * usize::from(height) * 4)?;
                Self::CursorShape(CursorShape {
                    id,
                    width,
                    height,
                    hot_x,
                    hot_y,
                    rgba: rgba.to_vec(),
                })
            }
            tag @ (4 | 9) => {
                let reason = r.bytes(r.0.len().min(Self::MAX_REASON))?;
                let reason = String::from_utf8_lossy(reason).into_owned();
                if tag == 4 {
                    Self::Failed(reason)
                } else {
                    Self::Notice(reason)
                }
            }
            5 => Self::Preparing,
            6 => Self::Removed,
            _ => return Err(ProtoError::Malformed),
        };
        r.end()?;
        Ok(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn written(write: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
        let mut out = Vec::new();
        write(&mut out);
        out
    }

    fn event() -> impl Strategy<Value = InputEvent> {
        let button = (1u8..=5).prop_map(|b| MouseButton::from_byte(b).unwrap());
        prop_oneof![
            any::<(u8, bool, bool)>().prop_map(|(scan, extended, down)| InputEvent::Key {
                scan,
                extended,
                down
            }),
            (button, any::<bool>()).prop_map(|(button, down)| InputEvent::Button { button, down }),
            any::<(u16, u16)>().prop_map(|(x, y)| InputEvent::MoveTo { x, y }),
            any::<(i16, i16)>().prop_map(|(dx, dy)| InputEvent::MoveBy { dx, dy }),
            any::<(bool, i16)>()
                .prop_map(|(horizontal, delta)| InputEvent::Wheel { horizontal, delta }),
            Just(InputEvent::ReleaseAll),
        ]
    }

    proptest! {
        #[test]
        fn no_parser_panics(bytes in prop::collection::vec(any::<u8>(), 0..1200)) {
            let _ = VideoHeader::parse(&bytes);
            let _ = Report::parse(&bytes);
            let _ = Status::parse(&bytes);
            let _ = InputPacket::parse(&bytes);
            let _ = AudioPacket::parse(&bytes);
            let _ = Control::parse(&bytes);
        }

        #[test]
        fn control_tags_with_random_bodies(tag in 0u8..12, mut bytes in prop::collection::vec(any::<u8>(), 0..64)) {
            bytes.insert(0, tag);
            let _ = Control::parse(&bytes);
        }

        #[test]
        fn input_round_trip(first in any::<u32>(), events in prop::collection::vec(event(), 0..=200)) {
            let bytes = written(|out| InputPacket::write(first, &events, out));
            prop_assert!(bytes.len() <= crate::packet::MAX_PAYLOAD);
            prop_assert_eq!(InputPacket::parse(&bytes).unwrap(), InputPacket { first, events });
        }

        #[test]
        fn report_round_trip(time in any::<u64>(), broken in any::<Option<u32>>(), n in any::<[u64; 3]>(), queue_us in any::<u32>()) {
            let report = Report {
                time, broken, queue_us,
                packets_received: n[0], packets_expected: n[1], bytes_received: n[2],
            };
            prop_assert_eq!(Report::parse(&written(|out| report.write(out))).unwrap(), report);
        }
    }

    #[test]
    fn fixed_messages_round_trip() {
        let header = VideoHeader {
            codec: VideoCodec::Av1,
            keyframe: true,
            width: 2880,
            height: 1800,
            composed: 1,
            captured: 2,
            encoded: 3,
        };
        let mut bytes = written(|out| header.write(out));
        assert_eq!(bytes.len(), VideoHeader::LEN);
        bytes.extend(b"picture");
        assert_eq!(
            VideoHeader::parse(&bytes).unwrap(),
            (header, &b"picture"[..])
        );

        let status = Status {
            echo: 1,
            echo_age: 2,
            time: 3,
            last_frame: 4,
            next_input: 5,
            cursor: CursorState {
                visible: true,
                inside: true,
                shape: 6,
                x: 7,
                y: 8,
            },
        };
        assert_eq!(
            Status::parse(&written(|out| status.write(out))).unwrap(),
            status
        );

        let audio = AudioPacket {
            number: 9,
            time: 10,
            current: b"now",
            previous: b"before",
        };
        assert_eq!(
            AudioPacket::parse(&written(|out| audio.write(out))).unwrap(),
            audio
        );
    }

    #[test]
    fn control_messages_round_trip() {
        let shape = CursorShape {
            id: 1,
            width: 2,
            height: 1,
            hot_x: 1,
            hot_y: 0,
            rgba: vec![7; 8],
        };
        for message in [
            Control::Start(Start {
                codec: VideoCodec::Hevc,
                max_fps: 280,
                max_mbps: 0,
                audio: true,
                second_monitor: None,
                match_display: Some((2560, 1440)),
            }),
            Control::Start(Start {
                codec: VideoCodec::Av1,
                max_fps: 90,
                max_mbps: 20,
                audio: false,
                second_monitor: Some((2880, 1800)),
                match_display: None,
            }),
            Control::Preparing,
            Control::Removed,
            Control::Started { port: 5 },
            Control::CursorShape(shape.clone()),
            Control::Failed("no display".into()),
            Control::Notice("no such mode".into()),
        ] {
            assert_eq!(Control::parse(&message.encode()).unwrap(), message);
        }
        let both = Control::Start(Start {
            codec: VideoCodec::Hevc,
            max_fps: 60,
            max_mbps: 0,
            audio: false,
            second_monitor: Some((1920, 1080)),
            match_display: Some((1920, 1080)),
        });
        assert!(Control::parse(&both.encode()).is_err());
        assert!(Control::parse(&[9; Control::MAX_REASON + 2]).is_err());
        let largest = CursorShape {
            width: 256,
            height: 256,
            rgba: vec![0; 256 * 256 * 4],
            ..shape.clone()
        };
        assert!(Control::CursorShape(largest).encode().len() <= Control::MAX_LEN);
        for bad in [
            CursorShape {
                id: 0,
                ..shape.clone()
            },
            CursorShape {
                width: 3,
                ..shape.clone()
            },
            CursorShape { hot_x: 2, ..shape },
        ] {
            assert!(Control::parse(&Control::CursorShape(bad).encode()).is_err());
        }
    }
}
