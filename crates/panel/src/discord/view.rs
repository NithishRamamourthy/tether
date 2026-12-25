//! What the phone gets to see of Discord, and how it is read from Discord's messages.

use serde::Serialize;
use serde_json::Value;

const MAX_PEOPLE: usize = 100;
const MAX_NAME: usize = 80;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Phase {
    /// The ID or the secret is missing or wrong.
    Setup,
    Closed,
    /// Discord shows the user a question.
    Asking,
    Ready,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct View {
    pub state: Phase,
    pub note: Option<String>,
    pub muted: Option<bool>,
    pub deafened: Option<bool>,
    pub channel: Option<Channel>,
    pub channels: Vec<Offer>,
}

/// The voice channel that the user is in.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Channel {
    pub id: String,
    pub name: String,
    pub server: String,
    pub people: Vec<Person>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Person {
    pub id: String,
    pub name: String,
    pub speaking: bool,
    pub muted: bool,
    pub me: bool,
}

/// A channel that the phone may join.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Offer {
    pub id: String,
    pub name: String,
    pub server: String,
    /// Discord tells it only for the channel that the user is in.
    pub people: Option<usize>,
}

impl View {
    pub fn new(state: Phase, note: Option<&str>) -> Self {
        Self {
            state,
            note: note.map(Into::into),
            muted: None,
            deafened: None,
            channel: None,
            channels: Vec::new(),
        }
    }

    /// Discord leaves out what has not changed.
    pub fn set_voice(&mut self, settings: &Value) {
        let read = |key: &str, before| settings[key].as_bool().or(before);
        self.muted = read("mute", self.muted);
        self.deafened = read("deaf", self.deafened);
    }

    pub fn set_person(&mut self, mut person: Person) {
        let Some(channel) = &mut self.channel else {
            return;
        };
        match channel.people.iter_mut().find(|p| p.id == person.id) {
            Some(known) => {
                person.speaking = known.speaking;
                *known = person;
            }
            None => {
                channel.people.push(person);
                channel.people.truncate(MAX_PEOPLE);
            }
        }
    }

    pub fn remove_person(&mut self, id: &str) {
        if let Some(channel) = &mut self.channel {
            channel.people.retain(|person| person.id != id);
        }
    }

    pub fn set_speaking(&mut self, id: &str, speaking: bool) {
        let people = self.channel.iter_mut().flat_map(|c| &mut c.people);
        for person in people.filter(|person| person.id == id) {
            person.speaking = speaking;
        }
    }
}

/// Ids are long numbers in text.
pub(super) fn id(value: &Value) -> Option<String> {
    let text = value.as_str()?;
    let is_number = (1..=20).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit());
    is_number.then(|| text.to_owned())
}

/// Other people choose these.
pub(super) fn name(value: &Value) -> Option<String> {
    let text: String = value
        .as_str()?
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME)
        .collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

pub(super) fn channel(value: &Value, server: &str, me: &str) -> Option<Channel> {
    let people = value["voice_states"].as_array();
    Some(Channel {
        id: id(&value["id"])?,
        // A call between friends has no name.
        name: name(&value["name"]).unwrap_or_else(|| "Call".into()),
        server: server.into(),
        people: people
            .into_iter()
            .flatten()
            .filter_map(|state| person(state, me))
            .take(MAX_PEOPLE)
            .collect(),
    })
}

pub(super) fn person(value: &Value, me: &str) -> Option<Person> {
    let user = &value["user"];
    let id = id(&user["id"])?;
    let state = &value["voice_state"];
    let is = |key: &str| state[key].as_bool().unwrap_or(false);
    Some(Person {
        name: [&value["nick"], &user["global_name"], &user["username"]]
            .into_iter()
            .find_map(name)
            .unwrap_or_else(|| "Somebody".into()),
        speaking: false,
        muted: is("mute") || is("self_mute") || is("suppress"),
        me: id == me,
        id,
    })
}

/// The voice channels among all channels of a server.
pub(super) fn offers(value: &Value, server: &str) -> Vec<Offer> {
    const VOICE: u64 = 2;
    let channels = value["channels"].as_array();
    channels
        .into_iter()
        .flatten()
        .filter(|channel| channel["type"] == VOICE)
        .filter_map(|channel| {
            Some(Offer {
                id: id(&channel["id"])?,
                name: name(&channel["name"])?,
                server: server.into(),
                people: None,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn state(id: &str, nick: Value, muted: bool) -> Value {
        json!({"nick": nick, "user": {"id": id, "username": "someone"},
            "voice_state": {"self_mute": muted}, "volume": 100})
    }

    #[test]
    fn a_channel_and_its_people_are_understood() {
        let value = json!({"id": "5", "name": "Lounge", "type": 2, "voice_states": [
            state("1", json!("Ana"), false), state("2", json!(null), true), {"user": {}}, 7]});
        let channel = channel(&value, "Club", "2").unwrap();
        let person = |id: &str, name: &str, own| Person {
            id: id.into(),
            name: name.into(),
            speaking: false,
            muted: own,
            me: own,
        };
        assert_eq!(
            channel.people,
            [person("1", "Ana", false), person("2", "someone", true)]
        );
        for wrong in [json!(null), json!({"id": "../x"}), json!({"id": 5})] {
            assert!(super::channel(&wrong, "", "").is_none());
        }
    }

    #[test]
    fn people_come_speak_and_go() {
        let mut view = View::new(Phase::Ready, None);
        view.set_speaking("1", true);
        view.channel = channel(&json!({"id": "5"}), "", "");
        let add = |view: &mut View, muted| {
            view.set_person(person(&state("1", json!("Ana"), muted), "2").unwrap());
        };
        add(&mut view, false);
        view.set_speaking("1", true);
        add(&mut view, true);
        let people = &view.channel.as_ref().unwrap().people;
        assert_eq!(people.len(), 1);
        assert!(people[0].speaking && people[0].muted);
        view.remove_person("1");
        assert!(view.channel.unwrap().people.is_empty());
    }

    #[test]
    fn only_voice_channels_are_offered() {
        let value = json!({"channels": [{"id": "1", "name": "chat", "type": 0},
            {"id": "2", "name": "a\u{7}\n", "type": 2}, {"id": "3", "type": 2}]});
        let offers = offers(&value, "Club");
        assert_eq!(offers.len(), 1);
        assert_eq!((offers[0].id.as_str(), offers[0].name.as_str()), ("2", "a"));
        assert!(super::offers(&json!(null), "").is_empty());
    }

    #[test]
    fn settings_that_are_not_mentioned_stay() {
        let mut view = View::new(Phase::Ready, None);
        view.set_voice(&json!({"mute": true}));
        view.set_voice(&json!({"deaf": false, "mode": {}}));
        assert_eq!((view.muted, view.deafened), (Some(true), Some(false)));
    }
}
