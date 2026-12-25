//! The conversation with the Discord app, on a thread of its own.

use super::pipe::{News, Pipe, Wake, kind};
use super::secret;
use super::view::{self, Offer, Phase, View};
use super::web::{Post, Proof, Refusal, Tokens, exchange};
use crate::message::DiscordAction;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

const ANSWER: Duration = Duration::from_secs(15);
/// How long the user may think about Discord's question.
const THINKING: Duration = Duration::from_secs(10 * 60);
const MAX_SERVERS: usize = 30;
const MAX_OFFERS: usize = 200;
/// Between two questions about the channels of a server.
const LIST_PAUSE: Duration = Duration::from_millis(250);
const LIST_AGE: Duration = Duration::from_secs(10 * 60);
const UNDONE: &str = "Discord undoes this when the panel closes";

pub(super) struct Setting {
    pub client: String,
    pub secret: String,
    pub folder: PathBuf,
    /// The names of the pipes, without their number.
    pub prefix: String,
    pub post: Post,
    /// Until we look for Discord again.
    pub retry: Duration,
    /// Until the user is asked again after a no.
    pub quiet: Duration,
}

/// Between this thread and the source.
pub(super) struct Shared {
    view: Mutex<View>,
    orders: Mutex<VecDeque<DiscordAction>>,
    pub wake: Wake,
}

impl Shared {
    pub fn new() -> std::io::Result<Self> {
        Ok(Self {
            view: Mutex::new(View::new(Phase::Closed, None)),
            orders: Mutex::default(),
            wake: Wake::new()?,
        })
    }

    pub fn view(&self) -> MutexGuard<'_, View> {
        self.view.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn order(&self, action: DiscordAction) {
        self.orders().push_back(action);
        self.wake.wake();
    }

    fn orders(&self) -> MutexGuard<'_, VecDeque<DiscordAction>> {
        self.orders.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Why a conversation ended.
#[derive(Debug, PartialEq)]
enum End {
    /// The panel does not show Discord any more.
    Stopped,
    /// Discord went away, or said something that makes no sense.
    Closed,
    /// The user said no, or nothing.
    Declined,
    /// Discord does not know the application, or not with this secret.
    Unknown,
    /// No answer from discord.com.
    Unreachable,
}

impl From<std::io::Error> for End {
    fn from(_: std::io::Error) -> Self {
        Self::Closed
    }
}

pub(super) fn run(setting: &Setting, shared: &Shared) {
    // Discord limits how often one may knock.
    let mut failures = 0;
    loop {
        let (end, was_there) = match Pipe::open(&setting.prefix, &shared.wake) {
            None => (End::Closed, false),
            Some(pipe) => {
                let mut talk = Talk::new(setting, shared, pipe);
                let end = talk.run().err().unwrap_or(End::Closed);
                failures = if talk.view.state == Phase::Ready {
                    0
                } else {
                    failures + 1
                };
                (end, true)
            }
        };
        let (view, pause) = match end {
            End::Stopped => return,
            End::Closed if was_there => (
                View::new(Phase::Closed, None),
                (setting.retry * 2_u32.pow(failures.min(5))).min(Duration::from_secs(60)),
            ),
            End::Closed => (View::new(Phase::Closed, None), setting.retry),
            End::Declined => (
                View::new(
                    Phase::Closed,
                    Some("Discord did not allow it. Open this page again to be asked again"),
                ),
                setting.quiet,
            ),
            End::Unknown => (
                View::new(
                    Phase::Setup,
                    Some("Discord does not accept this ID and secret"),
                ),
                setting.quiet,
            ),
            End::Unreachable => (
                View::new(Phase::Closed, Some("discord.com did not answer")),
                setting.quiet,
            ),
        };
        *shared.view() = view;
        let until = Instant::now() + pause;
        loop {
            if shared.wake.is_stopped() {
                return;
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            shared.wake.sleep(left);
        }
        shared.orders().clear();
    }
}

#[derive(Deserialize)]
struct Message {
    #[serde(default)]
    cmd: String,
    evt: Option<String>,
    #[serde(default)]
    data: Value,
    nonce: Option<String>,
}

impl Message {
    fn is_error(&self) -> bool {
        self.evt.as_deref() == Some("ERROR")
    }
}

/// What an answer will be about.
enum Question {
    Settings,
    Channel,
    Servers,
    /// The id of a server.
    Channels(String),
    Order,
    Other,
}

/// All voice channels, by server.
#[derive(Clone, Default)]
struct List {
    servers: BTreeMap<String, String>,
    offers: BTreeMap<String, Vec<Offer>>,
}

/// The phone may open the page again and again. Discord is not asked for everything each time.
struct Cached {
    /// Whose list it is.
    owner: (String, String),
    time: Instant,
    list: List,
}

static LIST: Mutex<Option<Cached>> = Mutex::new(None);

fn cache() -> MutexGuard<'static, Option<Cached>> {
    LIST.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Discord may count each refresh token only once, and two pages may open in quick succession.
static RENEWING: Mutex<()> = Mutex::new(());

struct Talk<'a> {
    setting: &'a Setting,
    shared: &'a Shared,
    pipe: Pipe<'a>,
    count: u64,
    questions: BTreeMap<String, Question>,
    view: View,
    me: String,
    /// The channel whose events we get.
    followed: Option<String>,
    list: List,
    to_list: VecDeque<String>,
    next_list: Instant,
    /// Whether we muted and deafened.
    set: [bool; 2],
}

impl<'a> Talk<'a> {
    fn new(setting: &'a Setting, shared: &'a Shared, pipe: Pipe<'a>) -> Self {
        Self {
            setting,
            shared,
            pipe,
            count: 0,
            questions: BTreeMap::new(),
            view: View::new(Phase::Closed, None),
            me: String::new(),
            followed: None,
            list: List::default(),
            to_list: VecDeque::new(),
            next_list: Instant::now(),
            set: [false; 2],
        }
    }

    fn run(&mut self) -> Result<(), End> {
        let hello = json!({"v": 1, "client_id": self.setting.client});
        self.pipe
            .write(kind::HANDSHAKE, hello.to_string().as_bytes())?;
        let deadline = Instant::now() + ANSWER;
        while self.next(deadline)?.evt.as_deref() != Some("READY") {}
        self.sign_in()?;
        self.stay()
    }

    fn show(&self) {
        *self.shared.view() = self.view.clone();
    }

    /// Nothing if there is no message for us in time, or somebody woke us.
    fn receive(&mut self, time: Duration) -> Result<Option<Message>, End> {
        let news = self.pipe.next(time)?;
        if self.shared.wake.is_stopped() {
            return Err(End::Stopped);
        }
        let News::Frame(kind, body) = news else {
            return Ok(None);
        };
        match kind {
            kind::FRAME => serde_json::from_slice(&body)
                .map(Some)
                .map_err(|_| End::Closed),
            kind::PING => {
                self.pipe.write(kind::PONG, &body)?;
                Ok(None)
            }
            kind::CLOSE => {
                const WRONG_CLIENT: u64 = 4000;
                let reason: Value = serde_json::from_slice(&body).unwrap_or_default();
                if reason["code"] == WRONG_CLIENT {
                    Err(End::Unknown)
                } else {
                    Err(End::Closed)
                }
            }
            _ => Ok(None),
        }
    }

    fn next(&mut self, deadline: Instant) -> Result<Message, End> {
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if let Some(message) = self.receive(left)? {
                return Ok(message);
            }
            if left.is_zero() {
                return Err(End::Closed);
            }
        }
    }

    /// Returns the number under which the answer will come.
    fn send(&mut self, command: &str, event: Option<&str>, args: Value) -> Result<String, End> {
        self.count += 1;
        let nonce = self.count.to_string();
        let mut message = json!({"cmd": command, "args": args, "nonce": nonce});
        if let Some(event) = event {
            message["evt"] = event.into();
        }
        self.pipe
            .write(kind::FRAME, message.to_string().as_bytes())?;
        Ok(nonce)
    }

    fn ask(&mut self, question: Question, command: &str, args: Value) -> Result<(), End> {
        let nonce = self.send(command, None, args)?;
        // Those that were never answered.
        while self.questions.len() >= 100 {
            self.questions.pop_first();
        }
        self.questions.insert(nonce, question);
        Ok(())
    }

    /// Asks and waits. The inner error is Discord's refusal.
    fn ask_now(
        &mut self,
        command: &str,
        args: Value,
        time: Duration,
    ) -> Result<Result<Value, ()>, End> {
        let nonce = self.send(command, None, args)?;
        let deadline = Instant::now() + time;
        loop {
            let message = self.next(deadline)?;
            if message.nonce.as_ref() == Some(&nonce) {
                return Ok(if message.is_error() {
                    Err(())
                } else {
                    Ok(message.data)
                });
            }
        }
    }

    fn sign_in(&mut self) -> Result<(), End> {
        let mut tokens = secret::tokens(&self.setting.folder, &self.setting.client);
        if let Some(old) = tokens.take_if(|tokens| tokens.is_old()) {
            tokens = self.renew(&old)?;
        }
        if let Some(first) = tokens {
            if self.authenticate(&first)? {
                return Ok(());
            }
            if let Some(second) = self.renew(&first)?
                && self.authenticate(&second)?
            {
                return Ok(());
            }
        }
        self.view.state = Phase::Asking;
        self.show();
        let args = json!({
            "client_id": self.setting.client,
            "scopes": ["rpc", "rpc.voice.read", "rpc.voice.write"],
        });
        let asked = Instant::now();
        let answer = self.ask_now("AUTHORIZE", args, THINKING);
        let answer = match answer {
            Err(End::Closed) if asked.elapsed() >= THINKING => return Err(End::Declined),
            other => other?,
        };
        let answer = answer.map_err(|()| End::Declined)?;
        let code = answer["code"].as_str().ok_or(End::Declined)?;
        let tokens = self
            .exchange(&Proof::Code(code))
            .map_err(|refusal| match refusal {
                Refusal::Client => End::Unknown,
                Refusal::Grant | Refusal::Unreachable => End::Unreachable,
            })?;
        self.keep(Some(tokens.clone()));
        if self.authenticate(&tokens)? {
            Ok(())
        } else {
            Err(End::Declined)
        }
    }

    fn exchange(&self, proof: &Proof) -> Result<Tokens, Refusal> {
        let Setting {
            post,
            client,
            secret,
            ..
        } = self.setting;
        exchange(*post, client, secret, proof)
    }

    /// If this fails, the user is only asked again next time.
    fn keep(&self, tokens: Option<Tokens>) {
        let Setting {
            folder,
            client,
            secret,
            ..
        } = self.setting;
        let _ = secret::save_tokens(folder, client, secret, tokens);
    }

    /// Nothing if the user has to be asked again.
    fn renew(&self, old: &Tokens) -> Result<Option<Tokens>, End> {
        let _only_one = RENEWING.lock().unwrap_or_else(PoisonError::into_inner);
        if self.shared.wake.is_stopped() {
            return Err(End::Stopped);
        }
        match secret::tokens(&self.setting.folder, &self.setting.client) {
            Some(now) if now.access != old.access => return Ok(Some(now)),
            _ => {}
        }
        match self.exchange(&Proof::Refresh(&old.refresh)) {
            Ok(new) => {
                self.keep(Some(new.clone()));
                Ok(Some(new))
            }
            Err(Refusal::Grant) => {
                self.keep(None);
                Ok(None)
            }
            Err(Refusal::Client) => Err(End::Unknown),
            Err(Refusal::Unreachable) => Err(End::Unreachable),
        }
    }

    fn authenticate(&mut self, tokens: &Tokens) -> Result<bool, End> {
        let args = json!({"access_token": tokens.access});
        let Ok(data) = self.ask_now("AUTHENTICATE", args, ANSWER)? else {
            return Ok(false);
        };
        self.me = view::id(&data["user"]["id"]).unwrap_or_default();
        Ok(true)
    }

    /// Until the end.
    fn stay(&mut self) -> Result<(), End> {
        self.view = View::new(Phase::Ready, None);
        for event in ["VOICE_SETTINGS_UPDATE", "VOICE_CHANNEL_SELECT"] {
            self.send("SUBSCRIBE", Some(event), json!({}))?;
        }
        self.ask(Question::Settings, "GET_VOICE_SETTINGS", json!({}))?;
        self.ask(Question::Channel, "GET_SELECTED_VOICE_CHANNEL", json!({}))?;
        self.recall();
        loop {
            self.show();
            let orders = std::mem::take(&mut *self.shared.orders());
            for order in orders {
                self.carry_out(order)?;
            }
            if self.next_list <= Instant::now() {
                self.go_on_listing()?;
            }
            let time = self.next_list.saturating_duration_since(Instant::now());
            if let Some(message) = self.receive(time)? {
                self.take(message)?;
            }
        }
    }

    fn carry_out(&mut self, order: DiscordAction) -> Result<(), End> {
        let (command, args) = match order {
            DiscordAction::Mute(on) => ("SET_VOICE_SETTINGS", json!({"mute": on})),
            DiscordAction::Deafen(on) => ("SET_VOICE_SETTINGS", json!({"deaf": on})),
            DiscordAction::Leave => ("SELECT_VOICE_CHANNEL", json!({"channel_id": null})),
            // The user chose this on the phone, and that is what `force` asks for: without it
            // Discord refuses to move somebody who is in another channel.
            DiscordAction::Join(id) => (
                "SELECT_VOICE_CHANNEL",
                json!({"channel_id": id, "force": true}),
            ),
        };
        // Discord takes back what we set as soon as we go. Whoever muted themselves has to know.
        for (key, is_set) in ["mute", "deaf"].into_iter().zip(&mut self.set) {
            *is_set = args[key].as_bool().unwrap_or(*is_set);
        }
        self.view.note = self.set.contains(&true).then(|| UNDONE.into());
        self.ask(Question::Order, command, args)
    }

    fn take(&mut self, message: Message) -> Result<(), End> {
        if message.cmd == "DISPATCH" {
            return self.happened(&message);
        }
        let question = message.nonce.as_ref();
        let question = question.and_then(|nonce| self.questions.remove(nonce));
        let data = &message.data;
        match question.unwrap_or(Question::Other) {
            Question::Order if message.is_error() => {
                self.view.note = Some("Discord did not do that".into());
            }
            _ if message.is_error() => {}
            Question::Settings => self.view.set_voice(data),
            Question::Order if message.cmd == "SET_VOICE_SETTINGS" => self.view.set_voice(data),
            Question::Channel => {
                let server = data["guild_id"].as_str();
                let server = server.and_then(|id| self.list.servers.get(id));
                let server = server.map_or("", String::as_str);
                self.view.channel = view::channel(data, server, &self.me);
                self.follow(self.view.channel.as_ref().map(|c| c.id.clone()))?;
                self.offer();
            }
            Question::Servers => self.take_servers(data),
            Question::Channels(server) => {
                if let Some(name) = self.list.servers.get(&server) {
                    let offers = view::offers(data, name);
                    self.list.offers.insert(server, offers);
                    self.offer();
                }
                if self.to_list.is_empty() {
                    self.remember();
                }
            }
            Question::Order | Question::Other => {}
        }
        Ok(())
    }

    fn happened(&mut self, message: &Message) -> Result<(), End> {
        let data = &message.data;
        let speaker = data["user_id"].as_str().unwrap_or_default();
        match message.evt.as_deref().unwrap_or_default() {
            "VOICE_SETTINGS_UPDATE" => self.view.set_voice(data),
            "VOICE_CHANNEL_SELECT" => {
                self.follow(view::id(&data["channel_id"]))?;
                if self.followed.is_none() {
                    self.view.channel = None;
                    self.offer();
                }
            }
            "VOICE_STATE_CREATE" | "VOICE_STATE_UPDATE" => {
                if let Some(person) = view::person(data, &self.me) {
                    self.view.set_person(person);
                    self.offer();
                }
            }
            "VOICE_STATE_DELETE" => {
                if let Some(id) = view::id(&data["user"]["id"]) {
                    self.view.remove_person(&id);
                    self.offer();
                }
            }
            "SPEAKING_START" => self.view.set_speaking(speaker, true),
            "SPEAKING_STOP" => self.view.set_speaking(speaker, false),
            _ => {}
        }
        Ok(())
    }

    /// Gets the events of this channel from now on, and then asks who is in it, so that nobody is
    /// missed in between.
    fn follow(&mut self, channel: Option<String>) -> Result<(), End> {
        if channel == self.followed {
            return Ok(());
        }
        let before = std::mem::replace(&mut self.followed, channel.clone());
        for (command, channel) in [("UNSUBSCRIBE", before), ("SUBSCRIBE", channel)] {
            let Some(channel) = channel else { continue };
            for event in [
                "VOICE_STATE_CREATE",
                "VOICE_STATE_UPDATE",
                "VOICE_STATE_DELETE",
                "SPEAKING_START",
                "SPEAKING_STOP",
            ] {
                self.send(command, Some(event), json!({"channel_id": channel}))?;
            }
        }
        if self.followed.is_some() {
            self.ask(Question::Channel, "GET_SELECTED_VOICE_CHANNEL", json!({}))?;
        }
        Ok(())
    }

    /// One question at a time.
    fn go_on_listing(&mut self) -> Result<(), End> {
        match self.to_list.pop_front() {
            Some(server) => {
                let args = json!({"guild_id": server});
                self.ask(Question::Channels(server), "GET_CHANNELS", args)?;
                self.next_list = Instant::now()
                    + if self.to_list.is_empty() {
                        LIST_AGE
                    } else {
                        LIST_PAUSE
                    };
            }
            None => {
                self.ask(Question::Servers, "GET_GUILDS", json!({}))?;
                self.next_list = Instant::now() + LIST_AGE;
            }
        }
        Ok(())
    }

    fn take_servers(&mut self, data: &Value) {
        let servers = data["guilds"].as_array().into_iter().flatten();
        let servers = servers.filter_map(|s| Some((view::id(&s["id"])?, view::name(&s["name"])?)));
        // In Discord's order.
        let servers: Vec<_> = servers.take(MAX_SERVERS).collect();
        self.to_list = servers.iter().map(|(id, _)| id.clone()).collect();
        self.list.servers = servers.into_iter().collect();
        let List { servers, offers } = &mut self.list;
        offers.retain(|id, _| servers.contains_key(id));
        if !self.to_list.is_empty() {
            self.next_list = Instant::now();
            // The name of the server that the user is in was not known before.
            if let Some(channel) = &self.view.channel
                && channel.server.is_empty()
            {
                let args = json!({});
                let _ = self.ask(Question::Channel, "GET_SELECTED_VOICE_CHANNEL", args);
            }
        }
        self.offer();
    }

    fn offer(&mut self) {
        let here = self.view.channel.as_ref();
        self.view.channels = self
            .list
            .offers
            .values()
            .flatten()
            .take(MAX_OFFERS)
            .map(|offer| Offer {
                people: here.filter(|c| c.id == offer.id).map(|c| c.people.len()),
                ..offer.clone()
            })
            .collect();
    }

    fn owner(&self) -> (String, String) {
        (self.setting.prefix.clone(), self.me.clone())
    }

    fn remember(&self) {
        *cache() = Some(Cached {
            owner: self.owner(),
            time: Instant::now(),
            list: self.list.clone(),
        });
    }

    fn recall(&mut self) {
        self.next_list = Instant::now();
        if let Some(cached) = &*cache()
            && cached.owner == self.owner()
            && cached.time.elapsed() < LIST_AGE
        {
            self.list = cached.list.clone();
            self.next_list = cached.time + LIST_AGE;
        }
        self.offer();
    }
}
