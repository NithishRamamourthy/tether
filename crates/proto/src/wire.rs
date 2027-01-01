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
    /// For web browsers, which all know it. Only from 0.4.12 on.
    H264 = 3,
}

impl VideoCodec {
    fn from_byte(byte: u8) -> Result<Self> {
        match byte {
            1 => Ok(Self::Hevc),
            2 => Ok(Self::Av1),
            3 => Ok(Self::H264),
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

/// Viewer to host: how many nanoseconds later pictures should be captured, so that they are ready
/// just before the viewer's display takes them. Negative is earlier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shift(pub i32);

impl Shift {
    /// Longer than the period of any display worth the effort.
    const MAX: i32 = 25_000_000;

    pub fn write(self, out: &mut Vec<u8>) {
        out.extend(self.0.to_be_bytes());
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut r = Reader(bytes);
        let shift = i32::from_be_bytes(r.array()?);
        r.end()?;
        if !(-Self::MAX..=Self::MAX).contains(&shift) {
            return Err(ProtoError::Malformed);
        }
        Ok(Self(shift))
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

/// What is new about a gamepad. The first change also connects it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadChange {
    /// Bits as in XInput, and [`PadChange::TOUCHPAD`].
    Buttons(u16),
    Triggers {
        left: u8,
        right: u8,
    },
    /// Travels in steps of 4, which is finer than sticks are. The middle and both ends are exact.
    Stick {
        right: bool,
        x: i16,
        y: i16,
    },
    /// Programs should see a PlayStation controller. The first change of a pad, or none, and only
    /// for hosts with that ability, see [`Control::Abilities`].
    PlayStation,
    /// The pad was unplugged.
    Gone,
}

impl PadChange {
    /// The button under the touchpad of a PlayStation controller. XInput leaves this bit unused.
    pub const TOUCHPAD: u16 = 0x0800;
}

/// Stick positions have 14 bits on the wire.
fn stick_to_wire(value: i16) -> u32 {
    // The top step stands for i16::MAX, so only values next to that may round up to it.
    let steps = match i32::from(value) {
        32764.. => 8191,
        value => ((value + 2) >> 2).min(8190),
    };
    steps as u32 & 0x3FFF
}

fn stick_from_wire(bits: u32) -> i16 {
    // Moves the sign to the top and back.
    match (((bits & 0x3FFF) << 18) as i32) >> 18 {
        8191 => i16::MAX,
        steps => (steps * 4) as i16,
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
    /// Lets go of every key and mouse button.
    ReleaseAll,
    /// `pad` is below [`InputEvent::PADS`].
    Pad {
        pad: u8,
        change: PadChange,
    },
    /// One character that was typed on a keyboard without scan codes, such as a phone's. Only
    /// for sessions that allow it.
    Text(char),
    /// A finger on the picture, with a place as in `MoveTo` but an eighth as fine. This and the
    /// pen only for hosts with that ability, see [`Control::Abilities`].
    Touch {
        /// Below [`InputEvent::FINGERS`], and the same until the finger is lifted.
        finger: u8,
        phase: Phase,
        x: u16,
        y: u16,
    },
    /// How a pen is held. Counts from the `PenAt` that follows.
    Pen(Pen),
    PenAt {
        x: u16,
        y: u16,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Phase {
    Down,
    Move,
    Up,
    /// It was no touch after all, for example the palm of a hand.
    Cancel,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pen {
    /// Near enough to be seen, or touching.
    pub near: bool,
    pub down: bool,
    /// Its button is pressed.
    pub barrel: bool,
    pub eraser: bool,
    /// At most [`Pen::MAX_PRESSURE`].
    pub pressure: u16,
    /// Degrees to the right and towards the user, from -90 to 90.
    pub tilt: (i8, i8),
}

impl Pen {
    pub const MAX_PRESSURE: u16 = 1024;
}

impl InputEvent {
    pub const PADS: usize = 4;
    /// Windows takes no more at once.
    pub const FINGERS: usize = 10;

    /// Every event is this long, so a packet's event count follows from its length.
    pub const LEN: usize = 5;

    pub fn encode(&self) -> [u8; Self::LEN] {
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
            Self::Text(c) => {
                let [a, b, c, d] = u32::from(c).to_be_bytes();
                [10, a, b, c, d]
            }
            Self::Touch {
                finger,
                phase,
                x,
                y,
            } => {
                let what = u32::from(finger & 15) << 28 | (phase as u32) << 26;
                let place = u32::from(x >> 3) << 13 | u32::from(y >> 3);
                let [a, b, c, d] = (what | place).to_be_bytes();
                [11, a, b, c, d]
            }
            Self::Pen(pen) => {
                let bits = [pen.near, pen.down, pen.barrel, pen.eraser];
                let bits = bits.iter().fold(0, |bits, &on| bits << 1 | u16::from(on));
                let [a, b] = (bits << 12 | pen.pressure.min(Pen::MAX_PRESSURE)).to_be_bytes();
                [12, a, b, pen.tilt.0 as u8, pen.tilt.1 as u8]
            }
            Self::PenAt { x, y } => pair(13, x.to_be_bytes(), y.to_be_bytes()),
            Self::Pad { pad, change } => match change {
                PadChange::Buttons(buttons) => {
                    let [high, low] = buttons.to_be_bytes();
                    [7, pad, high, low, 1]
                }
                PadChange::Gone => [7, pad, 0, 0, 0],
                PadChange::PlayStation => [14, pad, 0, 0, 0],
                PadChange::Triggers { left, right } => [8, pad, left, right, 0],
                PadChange::Stick { right, x, y } => {
                    let place = u32::from(pad) << 30 | u32::from(right) << 29;
                    let position = stick_to_wire(x) << 14 | stick_to_wire(y);
                    let [a, b, c, d] = (place | position).to_be_bytes();
                    [9, a, b, c, d]
                }
            },
        }
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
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
            7 => {
                let (pad, buttons) = (pad(r.u8()?)?, r.u16()?);
                let change = match (r.bool()?, buttons) {
                    (true, _) => PadChange::Buttons(buttons),
                    (false, 0) => PadChange::Gone,
                    (false, _) => return Err(ProtoError::Malformed),
                };
                Self::Pad { pad, change }
            }
            8 => {
                let pad = pad(r.u8()?)?;
                let (left, right) = (r.u8()?, r.u8()?);
                Self::Pad {
                    pad,
                    change: PadChange::Triggers { left, right },
                }
            }
            9 => {
                let bits = r.u32()?;
                if bits & 1 << 28 != 0 {
                    return Err(ProtoError::Malformed);
                }
                Self::Pad {
                    pad: (bits >> 30) as u8,
                    change: PadChange::Stick {
                        right: bits & 1 << 29 != 0,
                        x: stick_from_wire(bits >> 14),
                        y: stick_from_wire(bits),
                    },
                }
            }
            10 => char::from_u32(r.u32()?)
                .filter(|c| !c.is_control())
                .map(Self::Text)
                .ok_or(ProtoError::Malformed)?,
            11 => {
                let bits = r.u32()?;
                let finger = (bits >> 28) as u8;
                if usize::from(finger) >= Self::FINGERS {
                    return Err(ProtoError::Malformed);
                }
                // So that the last place is the very edge again.
                let place = |bits: u32| {
                    let bits = (bits & 0x1fff) as u16;
                    bits << 3 | bits >> 10
                };
                Self::Touch {
                    finger,
                    phase: match bits >> 26 & 3 {
                        0 => Phase::Down,
                        1 => Phase::Move,
                        2 => Phase::Up,
                        _ => Phase::Cancel,
                    },
                    x: place(bits >> 13),
                    y: place(bits),
                }
            }
            12 => {
                let (bits, tilt) = (r.u16()?, (r.u8()? as i8, r.u8()? as i8));
                let pressure = bits & 0xfff;
                let is_tilt = |angle: i8| (-90..=90).contains(&angle);
                if pressure > Pen::MAX_PRESSURE || !is_tilt(tilt.0) || !is_tilt(tilt.1) {
                    return Err(ProtoError::Malformed);
                }
                Self::Pen(Pen {
                    near: bits & 1 << 15 != 0,
                    down: bits & 1 << 14 != 0,
                    barrel: bits & 1 << 13 != 0,
                    eraser: bits & 1 << 12 != 0,
                    pressure,
                    tilt,
                })
            }
            13 => Self::PenAt {
                x: r.u16()?,
                y: r.u16()?,
            },
            14 => Self::Pad {
                pad: pad(r.u8()?)?,
                change: PadChange::PlayStation,
            },
            _ => return Err(ProtoError::Malformed),
        })
    }
}

fn pad(byte: u8) -> Result<u8> {
    if usize::from(byte) < InputEvent::PADS {
        Ok(byte)
    } else {
        Err(ProtoError::Malformed)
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
    /// How strongly the motors of the viewer's gamepad should run.
    Rumble {
        pad: u8,
        large: u8,
        small: u8,
    },
    /// The viewer's gamepad has no effect: the host lacks the driver, or the driver refused.
    NoGamepad {
        installed: bool,
    },
    /// Something that the person at the viewer should know. The session goes on.
    Notice(String),
    /// Viewer to host: act as if Ctrl+Alt+Del was pressed there.
    SecureAttention,
    /// The sizes of the displays that the viewer can choose from, and which one it sees.
    Displays {
        shown: u8,
        sizes: Vec<(u16, u16)>,
    },
    /// Viewer to host: show this one of them.
    Show(u8),
    /// Viewer to host: what else its pictures may have from now on. Without this, neither.
    Look {
        /// 10-bit HDR, when the host's display shows that.
        hdr: bool,
        /// Colours in the full resolution.
        sharp: bool,
    },
    /// Host to viewer: what else it takes from now on.
    Abilities {
        /// Fingers and pens.
        touch: bool,
        /// The viewer's microphone.
        microphone: bool,
        /// `OneWindow`.
        windows: bool,
        /// `PadChange::PlayStation`.
        playstation: bool,
    },
    /// Viewer to host: show only the window that is in front now, or the whole screen again. Host
    /// to viewer: which of these it shows from now on.
    OneWindow(bool),
    /// From a newer version. Ignore it.
    Unknown,
}

impl Control {
    /// In place of a pad's number.
    const NO_GAMEPAD: u8 = 255;
    pub const MAX_LEN: usize = 512 << 10;
    const MAX_REASON: usize = 500;
    pub const MAX_DISPLAYS: usize = 16;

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
            Self::Rumble { pad, large, small } => out.extend([8, *pad, *large, *small]),
            Self::NoGamepad { installed } => {
                out.extend([8, Self::NO_GAMEPAD, (*installed).into()]);
            }
            Self::SecureAttention => out.push(7),
            Self::Displays { shown, sizes } => {
                out.extend([10, *shown]);
                for (width, height) in sizes.iter().take(Self::MAX_DISPLAYS) {
                    out.extend(width.to_be_bytes());
                    out.extend(height.to_be_bytes());
                }
            }
            Self::Show(index) => out.extend([11, *index]),
            Self::Look { hdr, sharp } => out.extend([12, u8::from(*hdr) | u8::from(*sharp) << 1]),
            Self::Abilities {
                touch,
                microphone,
                windows,
                playstation,
            } => {
                let bits = [*touch, *microphone, *windows, *playstation].map(u8::from);
                out.extend([13, bits[0] | bits[1] << 1 | bits[2] << 2 | bits[3] << 3]);
            }
            Self::OneWindow(on) => out.extend([14, u8::from(*on)]),
            Self::Unknown => out.push(0),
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
            8 => match r.u8()? {
                Self::NO_GAMEPAD => Self::NoGamepad {
                    installed: r.bool()?,
                },
                number => Self::Rumble {
                    pad: pad(number)?,
                    large: r.u8()?,
                    small: r.u8()?,
                },
            },
            7 => Self::SecureAttention,
            10 => {
                let shown = r.u8()?;
                let mut sizes = Vec::new();
                while !r.0.is_empty() && sizes.len() < Self::MAX_DISPLAYS {
                    sizes.push((r.u16()?, r.u16()?));
                }
                if usize::from(shown) >= sizes.len() {
                    return Err(ProtoError::Malformed);
                }
                Self::Displays { shown, sizes }
            }
            11 => Self::Show(r.u8()?),
            12 => {
                let bits = r.u8()?;
                Self::Look {
                    hdr: bits & 1 != 0,
                    sharp: bits & 2 != 0,
                }
            }
            13 => {
                let bits = r.u8()?;
                Self::Abilities {
                    touch: bits & 1 != 0,
                    microphone: bits & 2 != 0,
                    windows: bits & 4 != 0,
                    playstation: bits & 8 != 0,
                }
            }
            14 => Self::OneWindow(r.bool()?),
            _ => return Ok(Self::Unknown),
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

    #[test]
    fn a_shift_arrives_and_a_senseless_one_does_not() {
        for shift in [0, -4_000_000, 25_000_000] {
            let bytes = written(|out| Shift(shift).write(out));
            assert_eq!(Shift::parse(&bytes), Ok(Shift(shift)));
        }
        let bytes = written(|out| Shift(i32::MIN).write(out));
        assert!(Shift::parse(&bytes).is_err());
        assert!(Shift::parse(&[0; 5]).is_err());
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
            any::<char>()
                .prop_filter("typed", |c| !c.is_control())
                .prop_map(InputEvent::Text),
            (0..InputEvent::FINGERS as u8, 0u8..4, any::<(u16, u16)>()).prop_map(
                |(finger, phase, (x, y))| {
                    let phases = [Phase::Down, Phase::Move, Phase::Up, Phase::Cancel];
                    // As fine as it travels.
                    let [x, y] = [x, y].map(|at| at & !7 | at >> 13);
                    InputEvent::Touch {
                        finger,
                        phase: phases[usize::from(phase)],
                        x,
                        y,
                    }
                }
            ),
            (
                any::<[bool; 4]>(),
                0..=Pen::MAX_PRESSURE,
                (-90i8..=90, -90i8..=90)
            )
                .prop_map(|([near, down, barrel, eraser], pressure, tilt)| {
                    InputEvent::Pen(Pen {
                        near,
                        down,
                        barrel,
                        eraser,
                        pressure,
                        tilt,
                    })
                }),
            any::<(u16, u16)>().prop_map(|(x, y)| InputEvent::PenAt { x, y }),
            any::<(u16, u16)>().prop_map(|(x, y)| InputEvent::MoveTo { x, y }),
            any::<(i16, i16)>().prop_map(|(dx, dy)| InputEvent::MoveBy { dx, dy }),
            any::<(bool, i16)>()
                .prop_map(|(horizontal, delta)| InputEvent::Wheel { horizontal, delta }),
            Just(InputEvent::ReleaseAll),
            (0u8..4, pad_change()).prop_map(|(pad, change)| InputEvent::Pad { pad, change }),
        ]
    }

    fn pad_change() -> impl Strategy<Value = PadChange> {
        let stick = || (0u32..1 << 14).prop_map(stick_from_wire);
        prop_oneof![
            any::<u16>().prop_map(PadChange::Buttons),
            any::<(u8, u8)>().prop_map(|(left, right)| PadChange::Triggers { left, right }),
            (any::<bool>(), stick(), stick()).prop_map(|(right, x, y)| PadChange::Stick {
                right,
                x,
                y
            }),
            Just(PadChange::PlayStation),
            Just(PadChange::Gone),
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

        /// Whatever arrives for a pad is refused, or means exactly one thing.
        #[test]
        fn pad_events_with_random_bodies(tag in 7u8..=9, body in any::<[u8; 4]>()) {
            let mut bytes = vec![0, 0, 0, 0, tag];
            bytes.extend(body);
            if let Ok(packet) = InputPacket::parse(&bytes) {
                let InputEvent::Pad { pad, .. } = packet.events[0] else {
                    panic!("{packet:?}");
                };
                prop_assert!(usize::from(pad) < InputEvent::PADS);
                let again = written(|out| InputPacket::write(0, &packet.events, out));
                prop_assert_eq!(InputPacket::parse(&again).unwrap(), packet);
            }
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
    fn sticks_arrive_almost_exactly() {
        for value in i16::MIN..=i16::MAX {
            let arrived = stick_from_wire(stick_to_wire(value));
            assert!(arrived.abs_diff(value) <= 3, "{value} arrived as {arrived}");
        }
    }

    #[test]
    fn the_middle_and_the_ends_of_a_stick_are_exact() {
        for value in [0, i16::MIN, i16::MAX] {
            assert_eq!(stick_from_wire(stick_to_wire(value)), value);
        }
    }

    #[test]
    fn hostile_pad_messages_are_refused() {
        for event in [
            [7, 4, 0, 0, 1],    // No such pad.
            [7, 255, 0, 0, 0],  // Neither.
            [7, 0, 0, 0, 2],    // Neither there nor gone.
            [7, 0, 0, 1, 0],    // Gone, but with a button pressed.
            [8, 4, 0, 0, 0],    // No such pad.
            [9, 0x10, 0, 0, 0], // The unused bit.
        ] {
            let mut bytes = vec![0; 4];
            bytes.extend(event);
            assert!(InputPacket::parse(&bytes).is_err(), "{event:?}");
        }
        for message in [
            &[8][..],
            &[8, 4, 1, 1],
            &[8, 254, 1, 1],
            &[8, 0, 1],
            &[8, 0, 1, 1, 1],
            &[8, 255],
            &[8, 255, 2],
            &[8, 255, 1, 0],
        ] {
            assert!(Control::parse(message).is_err(), "{message:?}");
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
            Control::Displays {
                shown: 1,
                sizes: vec![(2560, 1440), (1920, 1080)],
            },
            Control::Show(1),
            Control::Abilities {
                touch: true,
                microphone: false,
                windows: true,
                playstation: true,
            },
            Control::OneWindow(true),
            Control::Look {
                hdr: false,
                sharp: true,
            },
            Control::Rumble {
                pad: 3,
                large: 255,
                small: 1,
            },
            Control::NoGamepad { installed: false },
            Control::NoGamepad { installed: true },
            Control::SecureAttention,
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
