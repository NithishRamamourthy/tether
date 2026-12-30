//! What the user's window and the agent say to each other over a pipe: one request, one answer.
//!
//! The agent has the rights of Windows itself and the other side does not, so everything here is
//! treated like input from the network.

use net::{Device, DeviceId};

/// Raise it with every change. The two sides can differ while an update is under way.
const VERSION: u8 = 4;
pub const MAX_LEN: usize = 64 << 10;
const MAX_TEXT: usize = 8 << 10;
const MAX_DEVICES: usize = 100;
const MAX_VIEWERS: usize = 8;

#[derive(Debug, PartialEq, thiserror::Error)]
#[error("the other part of Tether has another version or sent nonsense")]
pub struct Malformed;

type Result<T> = std::result::Result<T, Malformed>;

#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Status,
    /// The text of the settings file. The agent uses what concerns sharing.
    Settings(String),
    Forget(DeviceId),
    /// Needs administrator rights, because it lets a new device in.
    ShowPin,
    HidePin,
    /// Ends the session of this device, if it views this machine now.
    Disconnect(DeviceId),
    /// Pauses the shared mouse, or goes on.
    PauseMouse(bool),
    StopMouse,
}

/// How the last pairing went.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Paired {
    /// Counts the attempts, so that the same words twice are told apart.
    pub number: u32,
    pub worked: bool,
    pub words: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub id: DeviceId,
    pub devices: Vec<Device>,
    pub viewers: Vec<Device>,
    pub problem: Option<String>,
    pub paired: Paired,
    pub settings: String,
    /// The mouse that another device shares with this one.
    pub mouse: Option<Mouse>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mouse {
    pub id: DeviceId,
    pub paused: bool,
    pub there: Option<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Status(Box<Status>),
    Done,
    Pin(String),
    Failed(String),
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(len).ok_or(Malformed)?;
        self.0 = rest;
        Ok(taken)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<usize> {
        let bytes = self.take(2)?;
        Ok(usize::from(bytes[0]) << 8 | usize::from(bytes[1]))
    }

    fn bool(&mut self) -> Result<bool> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Malformed),
        }
    }

    fn text(&mut self) -> Result<String> {
        let len = self.u16()?;
        if len > MAX_TEXT {
            return Err(Malformed);
        }
        let text = std::str::from_utf8(self.take(len)?).map_err(|_| Malformed)?;
        Ok(text.into())
    }

    fn optional(&mut self) -> Result<Option<String>> {
        Ok(if self.bool()? {
            Some(self.text()?)
        } else {
            None
        })
    }

    fn id(&mut self) -> Result<DeviceId> {
        self.text()?.parse().map_err(|_| Malformed)
    }

    fn device(&mut self) -> Result<Device> {
        Ok(Device {
            id: self.id()?,
            name: self.text()?,
        })
    }

    fn devices(&mut self, max: usize) -> Result<Vec<Device>> {
        let count = usize::from(self.u8()?);
        if count > max {
            return Err(Malformed);
        }
        (0..count).map(|_| self.device()).collect()
    }

    fn end(self) -> Result<()> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(Malformed)
        }
    }
}

fn write_devices(out: &mut Vec<u8>, devices: &[Device], max: usize) {
    let devices = &devices[..devices.len().min(max)];
    out.push(devices.len() as u8);
    for device in devices {
        write_text(out, &device.id.to_string());
        write_text(out, &device.name);
    }
}

fn write_text(out: &mut Vec<u8>, text: &str) {
    let mut end = text.len().min(MAX_TEXT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    out.extend((end as u16).to_be_bytes());
    out.extend(&text.as_bytes()[..end]);
}

fn write_optional(out: &mut Vec<u8>, text: Option<&str>) {
    out.push(text.is_some().into());
    if let Some(text) = text {
        write_text(out, text);
    }
}

fn versioned(bytes: &[u8]) -> Result<(u8, Reader<'_>)> {
    let mut r = Reader(bytes);
    if r.u8()? != VERSION {
        return Err(Malformed);
    }
    Ok((r.u8()?, r))
}

impl Request {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![VERSION];
        match self {
            Self::Status => out.push(1),
            Self::Settings(text) => {
                out.push(2);
                write_text(&mut out, text);
            }
            Self::Forget(id) => {
                out.push(3);
                write_text(&mut out, &id.to_string());
            }
            Self::ShowPin => out.push(4),
            Self::HidePin => out.push(5),
            Self::Disconnect(id) => {
                out.push(6);
                write_text(&mut out, &id.to_string());
            }
            Self::PauseMouse(paused) => out.extend([7, (*paused).into()]),
            Self::StopMouse => out.push(8),
        }
        out
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let (tag, mut r) = versioned(bytes)?;
        let request = match tag {
            1 => Self::Status,
            2 => Self::Settings(r.text()?),
            3 => Self::Forget(r.id()?),
            4 => Self::ShowPin,
            5 => Self::HidePin,
            6 => Self::Disconnect(r.id()?),
            7 => Self::PauseMouse(r.bool()?),
            8 => Self::StopMouse,
            _ => return Err(Malformed),
        };
        r.end()?;
        Ok(request)
    }

    /// Whatever gives a device access to this machine. All else can at most take access away, or
    /// change the picture.
    pub fn needs_administrator(&self) -> bool {
        match self {
            Self::ShowPin | Self::HidePin => true,
            Self::Status
            | Self::Settings(_)
            | Self::Forget(_)
            | Self::Disconnect(_)
            | Self::PauseMouse(_)
            | Self::StopMouse => false,
        }
    }
}

impl Answer {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![VERSION];
        match self {
            Self::Status(status) => {
                out.push(1);
                write_text(&mut out, &status.id.to_string());
                write_devices(&mut out, &status.devices, MAX_DEVICES);
                write_devices(&mut out, &status.viewers, MAX_VIEWERS);
                write_optional(&mut out, status.problem.as_deref());
                out.extend(status.paired.number.to_be_bytes());
                out.push(status.paired.worked.into());
                write_text(&mut out, &status.paired.words);
                write_text(&mut out, &status.settings);
                out.push(status.mouse.is_some().into());
                if let Some(mouse) = &status.mouse {
                    write_text(&mut out, &mouse.id.to_string());
                    out.push(mouse.paused.into());
                    out.push(mouse.there.is_some().into());
                    out.push(mouse.there.unwrap_or_default().into());
                }
            }
            Self::Done => out.push(2),
            Self::Pin(pin) => {
                out.push(3);
                write_text(&mut out, pin);
            }
            Self::Failed(reason) => {
                out.push(4);
                write_text(&mut out, reason);
            }
        }
        out
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let (tag, mut r) = versioned(bytes)?;
        let answer = match tag {
            1 => {
                let id = r.id()?;
                Self::Status(Box::new(Status {
                    id,
                    devices: r.devices(MAX_DEVICES)?,
                    viewers: r.devices(MAX_VIEWERS)?,
                    problem: r.optional()?,
                    paired: Paired {
                        number: (r.u16()? as u32) << 16 | r.u16()? as u32,
                        worked: r.bool()?,
                        words: r.text()?,
                    },
                    settings: r.text()?,
                    mouse: if r.bool()? {
                        Some(Mouse {
                            id: r.id()?,
                            paused: r.bool()?,
                            there: match (r.bool()?, r.bool()?) {
                                (true, there) => Some(there),
                                (false, _) => None,
                            },
                        })
                    } else {
                        None
                    },
                }))
            }
            2 => Self::Done,
            3 => Self::Pin(r.text()?),
            4 => Self::Failed(r.text()?),
            _ => return Err(Malformed),
        };
        r.end()?;
        Ok(answer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn id(digit: char) -> DeviceId {
        digit.to_string().repeat(64).parse().unwrap()
    }

    fn status() -> Status {
        Status {
            id: id('a'),
            devices: vec![Device {
                id: id('b'),
                name: "PC é".into(),
            }],
            viewers: vec![
                Device {
                    id: id('b'),
                    name: "PC é".into(),
                },
                Device {
                    id: id('c'),
                    name: "TV".into(),
                },
            ],
            problem: None,
            paired: Paired {
                number: 0x0102_0304,
                worked: true,
                words: "PC é".into(),
            },
            settings: "share = true\n".into(),
            mouse: Some(Mouse {
                id: id('b'),
                paused: false,
                there: Some(true),
            }),
        }
    }

    #[test]
    fn requests_round_trip() {
        for request in [
            Request::Status,
            Request::Settings("share = false\n".into()),
            Request::Forget(id('c')),
            Request::ShowPin,
            Request::HidePin,
            Request::Disconnect(id('b')),
            Request::PauseMouse(true),
            Request::StopMouse,
        ] {
            let bytes = request.encode();
            assert_eq!(Request::parse(&bytes).unwrap(), request);
            for len in 0..bytes.len() {
                assert!(Request::parse(&bytes[..len]).is_err(), "cut at {len}");
            }
            assert!(Request::parse(&[&bytes[..], &[0]].concat()).is_err());
            let other_version = [&[VERSION + 1], &bytes[1..]].concat();
            assert!(Request::parse(&other_version).is_err());
        }
    }

    #[test]
    fn answers_round_trip() {
        for answer in [
            Answer::Status(status().into()),
            Answer::Done,
            Answer::Pin("012345".into()),
            Answer::Failed("no".into()),
        ] {
            let bytes = answer.encode();
            assert_eq!(Answer::parse(&bytes).unwrap(), answer);
            for len in 0..bytes.len() {
                assert!(Answer::parse(&bytes[..len]).is_err(), "cut at {len}");
            }
        }
    }

    #[test]
    fn too_much_is_cut_and_still_fits() {
        let mut large = status();
        // Names have at most 40 characters.
        large.devices = vec![
            Device {
                id: id('d'),
                name: "é".repeat(40)
            };
            300
        ];
        large.settings = "é".repeat(MAX_TEXT);
        let bytes = Answer::Status(large.into()).encode();
        assert!(bytes.len() <= MAX_LEN, "{}", bytes.len());
        let Answer::Status(read) = Answer::parse(&bytes).unwrap() else {
            panic!("not a status");
        };
        assert_eq!(read.devices.len(), MAX_DEVICES);
        assert_eq!(read.settings.len(), MAX_TEXT);
    }

    #[test]
    fn only_harmless_requests_need_no_rights() {
        assert!(Request::ShowPin.needs_administrator());
        assert!(!Request::Status.needs_administrator());
        assert!(!Request::Forget(id('a')).needs_administrator());
    }

    proptest! {
        #[test]
        fn nothing_panics(bytes in prop::collection::vec(any::<u8>(), 0..400)) {
            let _ = Request::parse(&bytes);
            let _ = Answer::parse(&bytes);
        }

        #[test]
        fn known_tags_with_random_bodies(tag in 0u8..9, mut bytes in prop::collection::vec(any::<u8>(), 0..400)) {
            bytes.splice(0..0, [VERSION, tag]);
            let _ = Request::parse(&bytes);
            let _ = Answer::parse(&bytes);
        }

        #[test]
        fn a_damaged_status_is_an_error_or_a_status(at in 0usize..200, value in any::<u8>()) {
            let mut bytes = Answer::Status(status().into()).encode();
            let at = at % bytes.len();
            bytes[at] = value;
            let _ = Answer::parse(&bytes);
        }
    }
}
