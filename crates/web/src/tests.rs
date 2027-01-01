//! Browsers that may come in and some that may not, with a stand-in for the PC behind.

use crate::http::{Request, Response};
use crate::show::Shows;
use crate::stand_in::{QUIET, StandIn, options, pictures};
use crate::{COOKIE, Options, door, respond};
use proto::packet::Kind;
use proto::wire::{InputEvent, InputPacket, MouseButton, Report, Status, VideoCodec};
use std::net::{SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use str0m::channel::{ChannelConfig, ChannelId, Reliability};
use str0m::media::{Direction, MediaKind};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, Input, Output, Rtc};

struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Place {
    pc: StandIn,
    options: Arc<Options>,
    shows: Shows,
    web: PathBuf,
    _folder: Folder,
}

impl Place {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("tether-web-{}-{name}", std::process::id()));
        let web = folder.join("web");
        std::fs::create_dir_all(&web).unwrap();
        let pc = StandIn::start(&folder.join("pc"));
        Self {
            options: Arc::new(options(&web, &pc, 0)),
            pc,
            shows: Shows::default(),
            web,
            _folder: Folder(folder),
        }
    }

    async fn ask(&self, path: &str, cookie: &str, body: &str) -> Response {
        let head = format!(
            "POST {path} HTTP/1.1\r\nHost: pc\r\nOrigin: https://pc\r\nX-Tether: 1\r\n\
             Cookie: {COOKIE}={cookie}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let request = Request::read(&mut head.as_bytes()).unwrap();
        let here = SocketAddr::from(([127, 0, 0, 1], 1));
        respond(&request, here, &self.options, &self.shows).await
    }

    /// Pairs as a person would, and returns the cookie.
    async fn pair(&self, remember: u8) -> String {
        let pin = self.pc.node.show_pin().unwrap();
        let body = format!("{pin}\nTest browser\n{remember}");
        let response = self.ask("/pair", "", &body).await;
        assert_eq!(response.status, 200);
        let cookie = response.cookie.unwrap();
        for part in ["; Secure", "; HttpOnly", "; SameSite=Strict"] {
            assert!(cookie.contains(part), "{cookie}");
        }
        assert_eq!(cookie.contains("Max-Age"), remember == 1);
        let value = cookie.split(['=', ';']).nth(1).unwrap();
        value.into()
    }

    fn browsers(&self) -> usize {
        std::fs::read_dir(&self.web).unwrap().count()
    }
}

/// The half of WebRTC that is a browser.
struct Browser {
    rtc: Rtc,
    socket: UdpSocket,
    lossy: ChannelId,
    sure: ChannelId,
    frames: Vec<Vec<u8>>,
    sounds: Vec<Vec<u8>>,
    statuses: Vec<Status>,
    words: Vec<Vec<u8>>,
    open: bool,
    gone: bool,
}

impl Browser {
    /// `codec` is the page's word for it.
    async fn visit(place: &Place, cookie: &str, codec: &str) -> Result<Self, Response> {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut rtc = Rtc::new(Instant::now());
        let here = Candidate::host(socket.local_addr().unwrap(), "udp").unwrap();
        rtc.add_local_candidate(here);
        let mut changes = rtc.sdp_api();
        for kind in [MediaKind::Video, MediaKind::Audio] {
            changes.add_media(kind, Direction::RecvOnly, None, None, None);
        }
        let lossy = changes.add_channel_with_config(ChannelConfig {
            label: "now".into(),
            ordered: false,
            reliability: Reliability::MaxRetransmits { retransmits: 0 },
            ..ChannelConfig::default()
        });
        let sure = changes.add_channel("sure".into());
        let (offer, pending) = changes.apply().unwrap();
        let body = format!("{codec} 60\n{}", offer.to_sdp_string());
        let response = place.ask("/show", cookie, &body).await;
        if response.status != 200 {
            println!("{}", String::from_utf8_lossy(&response.body));
            return Err(response);
        }
        let answer =
            str0m::change::SdpAnswer::from_sdp_string(std::str::from_utf8(&response.body).unwrap())
                .unwrap();
        rtc.sdp_api().accept_answer(pending, answer).unwrap();
        Ok(Self {
            rtc,
            socket,
            lossy,
            sure,
            frames: Vec::new(),
            sounds: Vec::new(),
            statuses: Vec::new(),
            words: Vec::new(),
            open: false,
            gone: false,
        })
    }

    /// Looks until that is so.
    async fn until(&mut self, what: &str, is_so: impl Fn(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !is_so(self) {
            assert!(Instant::now() < end, "waited in vain for {what}");
            self.step();
            tokio::task::yield_now().await;
        }
    }

    fn step(&mut self) {
        let due = loop {
            match self.rtc.poll_output().unwrap() {
                Output::Timeout(due) => break due,
                Output::Transmit(packet) => {
                    let _ = self.socket.send_to(&packet.contents, packet.destination);
                }
                Output::Event(event) => self.event(event),
            }
        };
        let wait = due.saturating_duration_since(Instant::now());
        let wait = wait.clamp(Duration::from_millis(1), Duration::from_millis(5));
        self.socket.set_read_timeout(Some(wait)).unwrap();
        let mut buffer = [0; 2048];
        let input = match self.socket.recv_from(&mut buffer) {
            Ok((len, source)) => Input::Receive(
                Instant::now(),
                Receive {
                    proto: Protocol::Udp,
                    source,
                    destination: self.socket.local_addr().unwrap(),
                    contents: buffer[..len].try_into().unwrap(),
                },
            ),
            Err(_) => Input::Timeout(Instant::now()),
        };
        self.rtc.handle_input(input).unwrap();
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::MediaData(media) if media.params.spec().codec.is_video() => {
                self.frames.push(media.data.to_vec());
            }
            Event::MediaData(media) => self.sounds.push(media.data.to_vec()),
            Event::ChannelOpen(id, _) => self.open |= id == self.lossy,
            Event::ChannelData(data) if data.id == self.lossy => {
                assert_eq!(data.data[0], Kind::Status as u8);
                self.statuses.push(Status::parse(&data.data[1..]).unwrap());
            }
            Event::ChannelData(data) if data.id == self.sure => self.words.push(data.data),
            Event::ChannelClose(_) | Event::Closed => self.gone = true,
            _ => {}
        }
    }

    fn say(&mut self, kind: Kind, write: impl FnOnce(&mut Vec<u8>)) {
        let mut bytes = vec![kind as u8];
        write(&mut bytes);
        let mut channel = self.rtc.channel(self.lossy).unwrap();
        channel.write(true, &bytes).unwrap();
    }

    fn report(&mut self) {
        let report = Report {
            time: 77,
            ..Report::default()
        };
        self.say(Kind::Report, |bytes| report.write(bytes));
    }
}

/// The parts of a picture, without the delimiter in front, which may be left out on the way.
fn units(picture: &[u8]) -> Vec<Vec<u8>> {
    let mut units = vec![Vec::new()];
    for &byte in picture {
        let last = units.last_mut().unwrap();
        last.push(byte);
        if last.ends_with(&[0, 0, 1]) {
            last.truncate(last.len() - 3);
            units.push(Vec::new());
        }
    }
    for unit in &mut units {
        let len = unit
            .iter()
            .rposition(|&byte| byte != 0)
            .map_or(0, |n| n + 1);
        unit.truncate(len);
    }
    units.retain(|unit| !unit.is_empty() && ![9, 0x46].contains(&unit[0]));
    units
}

const WRONG: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[tokio::test(flavor = "multi_thread")]
async fn a_stranger_gets_nothing() {
    let place = Place::new("stranger");
    for cookie in ["", WRONG, "../pc", &WRONG[1..], "%2e%2e"] {
        let refused = Browser::visit(&place, cookie, "h264").await.err().unwrap();
        assert_eq!((refused.status, refused.body), (401, Vec::new()));
        assert_eq!(place.ask("/leave", cookie, "").await.status, 200);
    }
    // Nobody asked for a code on the PC.
    let response = place.ask("/pair", "", "123456\nMallory\n1").await;
    assert_eq!((response.status, response.cookie), (403, None));
    assert_eq!(place.browsers(), 0);
    assert!(place.pc.node.store().devices().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_code_has_to_be_right_and_works_once() {
    let place = Place::new("code");
    let pin = place.pc.node.show_pin().unwrap().to_string();
    let wrong = if pin == "000000" { "000001" } else { "000000" };
    for (pin, status) in [(wrong, 403), (&*pin, 200), (&*pin, 403)] {
        let body = format!("{pin}\nTest browser\n0");
        assert_eq!(place.ask("/pair", "", &body).await.status, status);
    }
    let devices = place.pc.node.store().devices().unwrap();
    let names: Vec<_> = devices.iter().map(|device| device.name.as_str()).collect();
    assert_eq!((names, place.browsers()), (vec!["Test browser"], 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_picture_and_the_sound_arrive_whole() {
    let place = Place::new("picture");
    let cookie = place.pair(0).await;
    for (word, codec) in [("h264", VideoCodec::H264), ("h265", VideoCodec::Hevc)] {
        let mut browser = Browser::visit(&place, &cookie, word).await.ok().unwrap();
        browser
            .until(word, |b| b.frames.len() > 5 && b.sounds.len() > 20)
            .await;
        // str0m hands HEVC out in parts, where browsers wait for the whole picture.
        let all: Vec<_> = pictures(codec).iter().flat_map(|p| units(p)).collect();
        for unit in browser.frames.iter().flat_map(|frame| units(frame)) {
            assert!(all.contains(&unit), "{word}: {}", unit.len());
        }
        assert!(browser.sounds.iter().all(|sound| sound[..] == QUIET));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn clicks_arrive_once_and_are_confirmed() {
    let place = Place::new("clicks");
    let cookie = place.pair(0).await;
    let mut browser = Browser::visit(&place, &cookie, "h264").await.ok().unwrap();
    browser.until("the channel", |b| b.open).await;
    browser.report();
    let click = |down| InputEvent::Button {
        button: MouseButton::Left,
        down,
    };
    let events = vec![InputEvent::MoveTo { x: 1, y: 2 }, click(true), click(false)];
    // As if it did not know that the first one arrived.
    for _ in 0..3 {
        browser.say(Kind::Input, |bytes| InputPacket::write(0, &events, bytes));
    }
    browser
        .until("the confirmation", |b| {
            b.statuses.iter().any(|s| s.next_input == 3 && s.echo == 77)
        })
        .await;
    let heard = place.pc.heard.clone();
    browser
        .until("the input", |_| heard.events.lock().unwrap().len() >= 3)
        .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(*heard.events.lock().unwrap(), events);
}

#[tokio::test(flavor = "multi_thread")]
async fn who_is_removed_on_the_pc_stays_out() {
    let place = Place::new("removed");
    let cookie = place.pair(1).await;
    assert!(Browser::visit(&place, &cookie, "h264").await.is_ok());
    let store = place.pc.node.store();
    store.remove(store.devices().unwrap()[0].id).unwrap();
    let refused = Browser::visit(&place, &cookie, "h264").await.err().unwrap();
    assert_eq!(refused.status, 401);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_browser_is_forgotten_when_its_time_is_over_or_it_leaves() {
    let place = Place::new("time");
    let old = place.pair(1).await;
    let folder = std::fs::read_dir(&place.web).unwrap().next().unwrap();
    std::fs::write(folder.unwrap().path().join("until"), "1").unwrap();
    let refused = Browser::visit(&place, &old, "h264").await.err().unwrap();
    assert_eq!(refused.status, 401);
    assert_eq!(door::sweep(&place.options).len(), 1);
    assert_eq!(place.browsers(), 0);

    let cookie = place.pair(1).await;
    place.ask("/leave", &cookie, "").await;
    assert_eq!(place.browsers(), 0);
    let refused = Browser::visit(&place, &cookie, "h264").await.err().unwrap();
    assert_eq!(refused.status, 401);
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_it_off_ends_what_runs() {
    let place = Place::new("off");
    let cookie = place.pair(0).await;
    let mut browser = Browser::visit(&place, &cookie, "h264").await.ok().unwrap();
    browser.until("a picture", |b| !b.frames.is_empty()).await;
    place.shows.end();
    browser
        .until("the reason", |b| {
            b.words
                .iter()
                .any(|w| w.ends_with(b"turned off on the PC."))
        })
        .await;
    browser.until("the end", |b| b.gone).await;
}

/// Needs Node, and for each browser in `TETHER_BROWSERS` its driver, as in `chrome=chromedriver,firefox=geckodriver`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs browsers"]
async fn real_browsers_show_the_picture() {
    let browsers = std::env::var("TETHER_BROWSERS").unwrap();
    let mut failed = Vec::new();
    for browser in browsers.split(',') {
        let (name, driver) = browser.split_once('=').unwrap();
        let place = Place::new(name);
        // At an address in the network, since browsers use no others for WebRTC.
        let probe = UdpSocket::bind("0.0.0.0:0").unwrap();
        probe.connect("192.0.2.1:9").unwrap();
        let ip = probe.local_addr().unwrap().ip();
        let mut options = options(&place.web, &place.pc, 0);
        options.address.set_ip(ip);
        let web = crate::Web::start(options).await.unwrap();
        let status = tokio::process::Command::new("node")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/src/visit.mjs"))
            .args([driver, name])
            .arg(format!("https://{ip}:{}/", web.port()))
            .arg(place.pc.node.show_pin().unwrap().to_string())
            .arg(std::env::temp_dir().join(format!("tether-in-{name}.png")))
            .status()
            .await
            .unwrap();
        if !status.success() {
            failed.push(name);
            continue;
        }
        let events = place.pc.heard.events.lock().unwrap();
        let is_a = |event: &InputEvent| matches!(event, InputEvent::Key { scan: 0x1e, .. });
        assert_eq!(events.iter().filter(|event| is_a(event)).count(), 2);
        let is_click = |event: &InputEvent| matches!(event, InputEvent::Button { .. });
        assert_eq!(events.iter().filter(|event| is_click(event)).count(), 60);
    }
    assert!(failed.is_empty(), "{failed:?}");
}
