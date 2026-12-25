//! What the phone and this process say to each other: JSON, each message behind its length.
//!
//! A phone is paired, but it may be lost or older than this program. So whatever it sends is
//! checked here, and it can only choose among things that this PC offers.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{self, Read, Write};

/// Longer than any request has reason to be.
pub const MAX_REQUEST: usize = 4 << 10;
/// Also for the phone. A picture is the longest message.
pub const MAX_UPDATE: usize = 1 << 20;

/// One part of the panel. The phone gets news only about those that it watches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Topic {
    Stats,
    Media,
    Volume,
    Keys,
    Games,
    Ai,
    Discord,
}

impl Topic {
    pub const ALL: [Self; 7] = [
        Self::Stats,
        Self::Media,
        Self::Volume,
        Self::Keys,
        Self::Games,
        Self::Ai,
        Self::Discord,
    ];

    pub fn word(self) -> &'static str {
        match self {
            Self::Stats => "stats",
            Self::Media => "media",
            Self::Volume => "volume",
            Self::Keys => "keys",
            Self::Games => "games",
            Self::Ai => "ai",
            Self::Discord => "discord",
        }
    }

    /// The name of a picture starts with its topic and a colon.
    pub fn of_picture(name: &str) -> Option<Self> {
        let (word, _) = name.split_once(':')?;
        Self::ALL.into_iter().find(|topic| topic.word() == word)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    /// Everything that is on the screen now, in place of what was before.
    Watch(Vec<Topic>),
    Do(Action),
    Picture(String),
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Media(MediaAction),
    Volume(VolumeAction),
    /// The id of a shortcut.
    Key(String),
    Power(PowerAction),
    /// The id of a game.
    Game(String),
    Discord(DiscordAction),
}

impl Action {
    pub fn topic(&self) -> Topic {
        match self {
            Self::Media(_) => Topic::Media,
            Self::Volume(_) => Topic::Volume,
            Self::Key(_) | Self::Power(_) => Topic::Keys,
            Self::Game(_) => Topic::Games,
            Self::Discord(_) => Topic::Discord,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaAction {
    Toggle,
    Next,
    Previous,
    /// In milliseconds from the start.
    Seek(u64),
    /// Follow this player from now on.
    Player(String),
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VolumeAction {
    Output { percent: u8 },
    App { id: String, percent: u8 },
    MuteOutput(bool),
    MuteApp { id: String, on: bool },
    MuteMicrophone(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerAction {
    Lock,
    ScreenOff,
    Sleep,
    Restart,
    ShutDown,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscordAction {
    Mute(bool),
    Deafen(bool),
    Leave,
    /// The id of a voice channel that was offered.
    Join(String),
}

/// Returns nothing at the end of the input. A message that makes no sense is an inner error:
/// a newer phone may know requests that we do not.
pub fn read_request(input: &mut impl Read) -> io::Result<Option<Result<Request, String>>> {
    let mut len = [0; 4];
    match input.read_exact(&mut len) {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        other => other?,
    }
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_REQUEST {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "too long"));
    }
    let mut bytes = vec![0; len];
    input.read_exact(&mut bytes)?;
    Ok(Some(
        serde_json::from_slice(&bytes).map_err(|error| error.to_string()),
    ))
}

/// Leaves out what would be too long for the phone.
pub fn write_update(output: &mut impl Write, update: &Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(update)?;
    if bytes.len() > MAX_UPDATE {
        return Ok(());
    }
    output.write_all(&(bytes.len() as u32).to_be_bytes())?;
    output.write_all(&bytes)?;
    output.flush()
}

pub fn state(topic: Topic, value: Value) -> Value {
    json!({ topic.word(): value })
}

/// The user forbade this on the PC.
pub fn off() -> Value {
    json!({ "off": true })
}

pub fn failed(words: &str) -> Value {
    json!({ "failed": words })
}

pub fn picture(name: &str, bytes: Option<&[u8]>) -> Value {
    json!({ "picture": { "name": name, "data": bytes.map(base64) } })
}

pub fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let at = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let bits = at(0) << 16 | at(1) << 8 | at(2);
        for i in 0..4 {
            if i <= chunk.len() {
                text.push(LETTERS[(bits >> (18 - 6 * i) & 63) as usize].into());
            } else {
                text.push('=');
            }
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Request, serde_json::Error> {
        serde_json::from_str(text)
    }

    /// The Kotlin side writes exactly these.
    #[test]
    fn requests_have_these_words() {
        use Action::*;
        for (text, action) in [
            (r#"{"do":{"media":"toggle"}}"#, Media(MediaAction::Toggle)),
            (
                r#"{"do":{"media":{"seek":1500}}}"#,
                Media(MediaAction::Seek(1500)),
            ),
            (
                r#"{"do":{"volume":{"app":{"id":"x","percent":40}}}}"#,
                Volume(VolumeAction::App {
                    id: "x".into(),
                    percent: 40,
                }),
            ),
            (
                r#"{"do":{"volume":{"mute_microphone":true}}}"#,
                Volume(VolumeAction::MuteMicrophone(true)),
            ),
            (r#"{"do":{"key":"a1"}}"#, Key("a1".into())),
            (
                r#"{"do":{"power":"screen_off"}}"#,
                Power(PowerAction::ScreenOff),
            ),
            (r#"{"do":{"game":"steam:570"}}"#, Game("steam:570".into())),
            (
                r#"{"do":{"discord":"leave"}}"#,
                Discord(DiscordAction::Leave),
            ),
        ] {
            assert_eq!(parse(text).unwrap(), Request::Do(action), "{text}");
        }
        assert_eq!(
            parse(r#"{"watch":["stats","ai"]}"#).unwrap(),
            Request::Watch(vec![Topic::Stats, Topic::Ai])
        );
        assert!(parse(r#"{"do":{"run":"cmd.exe"}}"#).is_err());
        assert!(parse(r#"{"do":{"volume":{"output":{"percent":900}}}}"#).is_err());
    }

    #[test]
    fn long_requests_are_refused_before_they_are_read() {
        let mut input = &u32::MAX.to_be_bytes()[..];
        assert!(read_request(&mut input).is_err());
        assert!(read_request(&mut &b""[..]).unwrap().is_none());
    }

    #[test]
    fn base64_is_the_usual_one() {
        for (bytes, text) in [("", ""), ("M", "TQ=="), ("Ma", "TWE="), ("Man", "TWFu")] {
            assert_eq!(base64(bytes.as_bytes()), text);
        }
    }
}
