//! Against a stand-in for the Discord app, behind a pipe with a name of its own.

use super::pipe::{Frame, kind, take_frame, to_bytes};
use super::*;
use crate::config::Config;
use serde_json::json;
use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::Instant;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_NOWAIT, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
    PeekNamedPipe, SetNamedPipeHandleState,
};
use windows::core::HSTRING;

const CLIENT: &str = "123456789012345678";

/// The Discord app, for one connection. Dropping it closes the pipe.
struct App {
    send: Option<Sender<Vec<u8>>>,
    /// Everything that it was told, except what `answer` answers.
    heard: Receiver<Value>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl App {
    fn open(prefix: &str) -> Self {
        // SAFETY: the name is a live string, and the new handle has no other owner.
        let mut pipe = unsafe {
            let handle = CreateNamedPipeW(
                &HSTRING::from(format!("{prefix}0")),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_NOWAIT,
                1,
                1 << 16,
                1 << 16,
                0,
                None,
            );
            assert!(!handle.is_invalid());
            File::from_raw_handle(handle.0)
        };
        let (send, to_send) = channel::<Vec<u8>>();
        let (tell, heard) = channel();
        let thread = std::thread::spawn(move || {
            let handle = HANDLE(pipe.as_raw_handle());
            let mut incoming = Vec::new();
            let mut is_connected = false;
            loop {
                match to_send.try_recv() {
                    Ok(bytes) if pipe.write_all(&bytes).is_err() => return,
                    Err(TryRecvError::Disconnected) => return,
                    _ => {}
                }
                if !is_connected {
                    // SAFETY: the pipe is open. In this mode the call returns at once.
                    let result = unsafe { ConnectNamedPipe(handle, None) };
                    const CONNECTED: i32 = 0x8007_0217_u32 as i32;
                    is_connected = result.is_err_and(|e| e.code().0 == CONNECTED);
                    if is_connected {
                        // SAFETY: as above.
                        unsafe { SetNamedPipeHandleState(handle, Some(&PIPE_WAIT), None, None) }
                            .unwrap();
                    }
                }
                let mut there = 0;
                // SAFETY: the pipe is open, and the output is a local.
                let peeked =
                    unsafe { PeekNamedPipe(handle, None, 0, None, Some(&mut there), None) };
                if is_connected && peeked.is_err() {
                    return;
                }
                if there == 0 {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                }
                let mut bytes = vec![0; there as usize];
                pipe.read_exact(&mut bytes).unwrap();
                incoming.extend(bytes);
                while let Some((kind, body)) = take_frame(&mut incoming).unwrap() {
                    let message: Value = serde_json::from_slice(&body).unwrap();
                    let (answer, is_known) = answer(kind, &message);
                    for (kind, body) in answer {
                        pipe.write_all(&to_bytes(kind, &body)).unwrap();
                    }
                    if !is_known && tell.send(message).is_err() {
                        return;
                    }
                }
            }
        });
        Self {
            send: Some(send),
            heard,
            thread: Some(thread),
        }
    }

    fn raw(&self, bytes: Vec<u8>) {
        self.send.as_ref().unwrap().send(bytes).unwrap();
    }

    fn say(&self, message: &Value) {
        self.raw(to_bytes(kind::FRAME, message.to_string().as_bytes()));
    }

    fn event(&self, name: &str, data: Value) {
        self.say(&json!({"cmd": "DISPATCH", "evt": name, "data": data}));
    }

    /// Waits for this command.
    fn hear(&self, command: &str) -> Value {
        loop {
            let message = self.heard.recv_timeout(Duration::from_secs(10)).unwrap();
            if message["cmd"] == command {
                return message;
            }
        }
    }

    fn answer(&self, to: &Value, event: Option<&str>, data: Value) {
        self.say(&json!({"cmd": to["cmd"], "nonce": to["nonce"], "evt": event, "data": data}));
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.send = None;
        let _ = self.thread.take().unwrap().join();
    }
}

/// What the app says by itself. Anything else is for the test.
fn answer(kind: u32, message: &Value) -> (Vec<Frame>, bool) {
    let frame = |message: Value| vec![(kind::FRAME, message.to_string().into_bytes())];
    if kind == kind::HANDSHAKE {
        assert_eq!(*message, json!({"v": 1, "client_id": CLIENT}));
        let ready = json!({"cmd": "DISPATCH", "evt": "READY", "data": {"v": 1}});
        return (frame(ready), true);
    }
    if kind != kind::FRAME {
        return (Vec::new(), false);
    }
    let person = |id: &str, name: &str| json!({"nick": name, "user": {"id": id, "username": "x"}, "voice_state": {}});
    let data = match message["cmd"].as_str().unwrap() {
        "AUTHENTICATE" if message["args"]["access_token"] == "good" => json!({"user": {"id": "9"}}),
        "AUTHENTICATE" => {
            let error = json!({"cmd": "AUTHENTICATE", "evt": "ERROR",
                "nonce": message["nonce"], "data": {"code": 4009}});
            return (frame(error), true);
        }
        "GET_VOICE_SETTINGS" => json!({"mute": false, "deaf": false}),
        "GET_SELECTED_VOICE_CHANNEL" => json!({"id": "50", "name": "Lounge", "guild_id": "7",
            "type": 2, "voice_states": [person("9", "Me"), person("2", "Ana")]}),
        "GET_GUILDS" => json!({"guilds": [{"id": "7", "name": "Club"}]}),
        "GET_CHANNELS" => json!({"channels": [{"id": "50", "name": "Lounge", "type": 2},
            {"id": "51", "name": "Games", "type": 2}, {"id": "52", "name": "chat", "type": 0}]}),
        "SUBSCRIBE" | "UNSUBSCRIBE" => json!({}),
        _ => return (Vec::new(), false),
    };
    let answer = json!({"cmd": message["cmd"], "nonce": message["nonce"], "data": data});
    (frame(answer), true)
}

/// A panel with a folder and a pipe name of its own.
struct Panel {
    folder: PathBuf,
    outside: Outside,
    discord: Discord,
}

fn good_post(_: &str) -> Option<(u32, Vec<u8>)> {
    let answer = json!({"access_token": "good", "refresh_token": "next", "expires_in": 604_800});
    Some((200, answer.to_string().into_bytes()))
}

fn no_post(_: &str) -> Option<(u32, Vec<u8>)> {
    None
}

impl Panel {
    /// With a sign-in from before, or else the user has to be asked.
    fn new(token: Option<&str>, post: web::Post) -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "tether-discord-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        );
        let folder = std::env::temp_dir().join(&name);
        let _ = std::fs::remove_dir_all(&folder);
        save_secret(&folder, "made-up").unwrap();
        if let Some(token) = token {
            let tokens = web::Tokens::made_up(token, "old");
            secret::save_tokens(&folder, CLIENT, "made-up", Some(tokens)).unwrap();
        }
        let config = Config {
            discord_id: CLIENT.into(),
            ..Config::default()
        };
        config.save(&folder).unwrap();
        let outside = Outside {
            prefix: format!(r"\\.\pipe\{name}-"),
            post,
            retry: Duration::from_millis(20),
            quiet: Duration::from_secs(600),
        };
        let config = Arc::new(Current::new(folder.clone()));
        Self {
            discord: Discord::with(config, outside.clone()),
            folder,
            outside,
        }
    }

    fn app(&self) -> App {
        App::open(&self.outside.prefix)
    }

    fn wait(&mut self, what: &str, is_so: impl Fn(&Value) -> bool) -> Value {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let now = self.discord.read();
            if is_so(&now) {
                return now;
            }
            assert!(Instant::now() < end, "{what}: {now}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn wait_for(&mut self, state: &str) -> Value {
        self.wait(state, |now| now["state"] == state)
    }

    fn act(&mut self, action: DiscordAction) -> Result<(), String> {
        self.discord.act(Action::Discord(action))
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn without_an_id_or_a_secret_it_asks_for_them() {
    let mut panel = Panel::new(None, no_post);
    assert_eq!(panel.discord.read()["state"], "closed");
    forget(&panel.folder).unwrap();
    assert_eq!(panel.discord.read()["state"], "setup");
    assert!(panel.act(DiscordAction::Mute(true)).is_err());
    assert!(is_client(CLIENT));
    for wrong in ["", "12", "12345678901234567x", "123456789012345678901"] {
        assert!(!is_client(wrong));
    }
}

#[test]
fn the_user_is_asked_once_and_then_it_is_ready() {
    let mut panel = Panel::new(None, good_post);
    let app = panel.app();
    panel.wait_for("asking");
    let question = app.hear("AUTHORIZE");
    assert_eq!(
        question["args"]["scopes"],
        json!(["rpc", "rpc.voice.read", "rpc.voice.write"])
    );
    app.answer(&question, None, json!({"code": "made-up-code"}));
    let now = panel.wait("a list", |now| {
        now["state"] == "ready" && now["channels"].as_array().is_some_and(|c| c.len() == 2)
    });
    assert!(!now.to_string().contains("made-up"));
    drop(app);
    panel.wait_for("closed");
    // The sign-in was kept, so nobody is asked again.
    let app = panel.app();
    panel.wait_for("ready");
    assert!(app.heard.try_iter().all(|m| m["cmd"] != "AUTHORIZE"));
}

#[test]
fn a_no_is_a_no() {
    let mut panel = Panel::new(None, no_post);
    let app = panel.app();
    let question = {
        panel.wait_for("asking");
        app.hear("AUTHORIZE")
    };
    app.answer(
        &question,
        Some("ERROR"),
        json!({"code": 5000, "message": "no"}),
    );
    let now = panel.wait("a note", |now| !now["note"].is_null());
    assert_eq!(now["state"], "closed");
    drop(app);
    let app = panel.app();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(panel.discord.read()["state"], "closed");
    assert!(app.heard.try_recv().is_err());
}

#[test]
fn an_old_sign_in_is_renewed() {
    let mut panel = Panel::new(Some("bad"), good_post);
    let _app = panel.app();
    panel.wait_for("ready");
    let kept = secret::tokens(&panel.folder, CLIENT).unwrap();
    assert_eq!(
        (kept.access.as_str(), kept.refresh.as_str()),
        ("good", "next")
    );
}

#[test]
fn it_tells_who_is_there_and_who_speaks() {
    let mut panel = Panel::new(Some("good"), no_post);
    let app = panel.app();
    let now = panel.wait("people and server", |now| {
        now["channel"]["server"] == "Club" && now["channels"][0]["people"] == 2
    });
    assert_eq!(now["channel"]["name"], "Lounge");
    assert_eq!(now["channel"]["people"][0]["me"], true);
    app.event("SPEAKING_START", json!({"user_id": "2"}));
    panel.wait("speaking", |now| {
        now["channel"]["people"][1]["speaking"] == true
    });
    app.event("SPEAKING_STOP", json!({"user_id": "2"}));
    panel.wait("silence", |now| {
        now["channel"]["people"][1]["speaking"] == false
    });
    app.event(
        "VOICE_STATE_CREATE",
        json!({"nick": "Rui", "user": {"id": "3"}, "voice_state": {"self_mute": true}}),
    );
    panel.wait("a third", |now| {
        now["channel"]["people"][2]["muted"] == true
    });
    app.event("VOICE_STATE_DELETE", json!({"user": {"id": "3"}}));
    panel.wait("two", |now| {
        now["channel"]["people"].as_array().unwrap().len() == 2
    });
    app.event("VOICE_CHANNEL_SELECT", json!({"channel_id": null}));
    panel.wait("no channel", |now| now["channel"].is_null());
}

#[test]
fn it_mutes_and_joins_only_what_was_offered() {
    let mut panel = Panel::new(Some("good"), no_post);
    let app = panel.app();
    panel.wait("a list", |now| !now["channels"][1].is_null());
    panel.act(DiscordAction::Mute(true)).unwrap();
    let order = app.hear("SET_VOICE_SETTINGS");
    assert_eq!(order["args"], json!({"mute": true}));
    app.answer(&order, None, json!({"mute": true, "deaf": false}));
    let now = panel.wait("muted", |now| now["muted"] == true);
    assert!(now["note"].as_str().unwrap().contains("undoes"));

    for id in ["99", "52", "", "50\"}"] {
        assert!(panel.act(DiscordAction::Join(id.into())).is_err());
    }
    panel.act(DiscordAction::Join("51".into())).unwrap();
    let order = app.hear("SELECT_VOICE_CHANNEL");
    assert_eq!(order["args"], json!({"channel_id": "51", "force": true}));
    app.answer(&order, Some("ERROR"), json!({"code": 5003}));
    panel.wait("a refusal", |now| {
        now["note"].as_str().is_some_and(|n| n.contains("did not"))
    });
    panel.act(DiscordAction::Leave).unwrap();
    let order = app.hear("SELECT_VOICE_CHANNEL");
    assert_eq!(order["args"], json!({"channel_id": null}));
}

#[test]
fn it_survives_nonsense_and_answers_pings() {
    let mut panel = Panel::new(Some("good"), no_post);
    let too_long = [1_u32.to_le_bytes(), u32::MAX.to_le_bytes()].concat();
    for nonsense in [to_bytes(kind::FRAME, b"{nonsense"), too_long] {
        let app = panel.app();
        panel.wait_for("ready");
        app.raw(to_bytes(9, b"a kind that nobody knows"));
        app.raw(to_bytes(kind::PING, b"{\"p\":1}"));
        let pong = app.heard.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(pong, json!({"p": 1}));
        app.raw(nonsense);
        panel.wait_for("closed");
    }
}

#[test]
fn an_application_that_discord_does_not_know_needs_setup() {
    let mut panel = Panel::new(None, no_post);
    let app = panel.app();
    panel.wait_for("asking");
    app.raw(to_bytes(kind::CLOSE, br#"{"code":4000,"message":"x"}"#));
    let now = panel.wait_for("setup");
    assert!(now["note"].is_string());
}

#[test]
fn dropping_it_ends_the_thread_at_once() {
    let mut panel = Panel::new(Some("good"), no_post);
    let _app = panel.app();
    panel.wait_for("ready");
    let shared = Arc::downgrade(&panel.discord.talk.as_ref().unwrap().shared);
    let start = Instant::now();
    panel.discord.talk = None;
    while shared.strong_count() > 0 {
        assert!(start.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(5));
    }
}
