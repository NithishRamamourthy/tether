//! What plays now, as every player tells it to Windows for its own media controls.

use crate::message::{Action, MediaAction};
use crate::source::{MAX_PICTURE, Source};
use crate::volume::short_id;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionMediaProperties as Properties,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::{Buffer, DataReader, InputStreamOptions};
use windows::Win32::Foundation::{E_FAIL, FILETIME};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IBindCtx, STREAM_SEEK_END,
    STREAM_SEEK_SET,
};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::UI::Shell::{
    IShellItem, SHCreateItemFromParsingName, SHCreateMemStream, SIGDN_NORMALDISPLAY,
};
use windows::core::{Error, HSTRING, Result};

/// A player that hangs must not take the panel with it.
const PATIENCE: Duration = Duration::from_secs(2);
/// In milliseconds. The phone counts by itself, and less than this nobody notices.
const DRIFT: u64 = 1000;
/// Covers often come later than the title, and until then some players still show the old one.
/// Nothing tells us, so we look again at these times after a new title.
const COVER_LOOKS: [Duration; 5] = [
    Duration::ZERO,
    Duration::from_secs(1),
    Duration::from_secs(3),
    Duration::from_secs(10),
    Duration::from_secs(30),
];
/// Longer than any cover, so that a player cannot fill our memory.
const MAX_COVER: u64 = 32 << 20;
/// In pixels, for covers that would be too long to send.
const SMALL_COVER: u32 = 600;
/// Windows counts time in 100 ns.
const TICKS: i64 = 10_000;

const REFUSED: &str = "The player did not do this";
const GONE: &str = "This player is closed";

pub(crate) struct Media {
    manager: Option<Manager>,
    /// The id of the player that the phone picked.
    chosen: Option<String>,
    /// The id of the player that the phone sees. Its buttons mean this one.
    shown: Option<String>,
    /// By what Windows calls a player.
    names: BTreeMap<String, String>,
    cover: Cover,
    clock: Clock,
    /// After a jump: the last word of the player before it, and where the title is since then.
    /// Some players say nothing about it for seconds.
    jumped: Option<(i64, Times)>,
    /// What was told, without the position.
    told: Value,
    playing: bool,
}

struct Player {
    id: String,
    /// What Windows calls it.
    app: String,
    session: Session,
}

impl Media {
    pub fn new() -> Self {
        Self {
            manager: None,
            chosen: None,
            shown: None,
            names: BTreeMap::new(),
            cover: Cover::default(),
            clock: Clock::default(),
            jumped: None,
            told: Value::Null,
            playing: false,
        }
    }

    /// Every player once, in Windows' order, and the id of the one that Windows prefers.
    fn players(&mut self) -> Result<(Vec<Player>, Option<String>)> {
        let manager = match &self.manager {
            Some(manager) => manager.clone(),
            None => {
                let manager = Manager::RequestAsync()?;
                let manager = wait(|done| manager.when(done))?;
                self.manager.insert(manager).clone()
            }
        };
        let id =
            |session: &Session| Ok::<_, Error>(session.SourceAppUserModelId()?.to_string_lossy());
        let sessions = manager.GetSessions()?;
        let mut players = Vec::<Player>::new();
        for n in 0..sessions.Size()? {
            // One that closes just now is no reason to miss the others.
            let Ok(session) = sessions.GetAt(n) else {
                continue;
            };
            let Ok(app) = id(&session) else { continue };
            let id = short_id(&app);
            if players.iter().all(|player| player.id != id) {
                players.push(Player { id, app, session });
            }
        }
        // It is an error if there is none.
        let current = manager.GetCurrentSession().and_then(|s| id(&s)).ok();
        Ok((players, current.map(short_id)))
    }

    fn look(&mut self) -> Result<Option<(Value, Option<u64>, u64)>> {
        let (players, current) = self.players()?;
        if !players.iter().any(|p| Some(&p.id) == self.chosen.as_ref()) {
            self.chosen = None;
        }
        let wanted = self.chosen.as_ref().or(current.as_ref());
        let player = players.iter().find(|p| Some(&p.id) == wanted);
        let Some(player) = player.or(players.first()) else {
            return Ok(None);
        };
        self.names
            .retain(|app, _| players.iter().any(|player| player.app == *app));
        let list: Vec<_> = players
            .iter()
            .map(|player| {
                let name = self.names.entry(player.app.clone());
                let name = name.or_insert_with_key(|app| name_of(app));
                json!({ "id": player.id, "name": name })
            })
            .collect();

        let track = Track::read(&player.session, is_apple(&player.app));
        let info = player.session.GetPlaybackInfo()?;
        self.playing = match info.PlaybackStatus()? {
            Status::Playing => true,
            // Between two titles. The button must not flicker.
            Status::Changing => self.playing,
            _ => false,
        };
        let rate = info.PlaybackRate().and_then(|rate| rate.Value());
        let mut times = Times::read(&player.session).unwrap_or_default();
        match self.jumped {
            Some((before, jumped)) if before == times.updated => times = jumped,
            _ => self.jumped = None,
        }
        let length = times.length();
        let position = times.position(self.playing, rate.unwrap_or(1.0), now());
        let can = info.Controls()?;

        self.cover.follow((&player.id, &track));
        self.shown = Some(player.id.clone());
        let state = json!({
            "player": player.id,
            "players": list,
            "title": track.title,
            "artist": track.artist,
            "album": track.album,
            "playing": self.playing,
            "length": length,
            "can_seek": length.is_some() && can.IsPlaybackPositionEnabled().unwrap_or(false),
            "can_next": can.IsNextEnabled().unwrap_or(false),
            "can_previous": can.IsPreviousEnabled().unwrap_or(false),
            "picture": self.cover.name,
        });
        Ok(Some((state, position, length.unwrap_or(u64::MAX))))
    }
}

impl Source for Media {
    fn read(&mut self) -> Value {
        let (mut state, position, length) = match self.look() {
            Ok(Some(state)) => state,
            other => {
                if other.is_err() {
                    // The service behind it may have started anew.
                    self.manager = None;
                }
                self.told = Value::Null;
                self.shown = None;
                return Value::Null;
            }
        };
        // Whatever is sent carries the position of that moment.
        let news = state != self.told;
        self.told = state.clone();
        let position = position.map(|position| {
            self.clock
                .settle(position, length, self.playing, news, Instant::now())
        });
        state["position"] = json!(position);
        state
    }

    fn act(&mut self, action: Action) -> std::result::Result<(), String> {
        let Action::Media(action) = action else {
            return Err("This cannot be done here".into());
        };
        let (players, _) = self.players().map_err(|_| GONE)?;
        let find = |id: Option<&String>| players.iter().find(|player| Some(&player.id) == id);
        if let MediaAction::Player(id) = action {
            find(Some(&id)).ok_or(GONE)?;
            self.chosen = Some(id);
            return Ok(());
        }
        let session = &find(self.shown.as_ref()).ok_or(GONE)?.session;
        let mut jump = None;
        let started = match action {
            MediaAction::Toggle => session.TryTogglePlayPauseAsync(),
            MediaAction::Next => session.TrySkipNextAsync(),
            MediaAction::Previous => session.TrySkipPreviousAsync(),
            MediaAction::Seek(position) => {
                let times = Times::read(session).map_err(|_| REFUSED)?;
                let position = times.ticks_at(position);
                let jumped = Times {
                    position,
                    updated: now(),
                    ..times
                };
                jump = Some((times.updated, jumped));
                session.TryChangePlaybackPositionAsync(position)
            }
            MediaAction::Player(_) => return Ok(()),
        };
        match started.and_then(|started| wait(|done| started.when(done))) {
            Ok(true) => {
                self.jumped = jump.or(self.jumped);
                Ok(())
            }
            _ => Err(REFUSED.into()),
        }
    }

    fn picture(&mut self, name: &str) -> Option<Vec<u8>> {
        // An older one is no longer wanted either.
        (self.cover.name.as_deref() == Some(name)).then(|| self.cover.bytes.clone())
    }
}

type Done<T> = Box<dyn FnOnce(Result<T>) + Send>;

/// A result on its way from a thread of Windows to ours.
struct Carried<T>(Result<T>);

// SAFETY: only for what `wait` gets: plain values, and objects of Windows. Both threads are in
// the multithreaded apartment, whose threads may share objects, and only one has it at a time.
unsafe impl<T> Send for Carried<T> {}

/// The result of something that Windows does in the background, but only if it comes soon.
fn wait<T: 'static>(start: impl FnOnce(Done<T>) -> Result<()>) -> Result<T> {
    let (done, result) = channel();
    start(Box::new(move |value| {
        // Nobody listens any more if it took too long.
        let _ = done.send(Carried(value));
    }))?;
    result
        .recv_timeout(PATIENCE)
        .map_err(|_| Error::from_hresult(E_FAIL))?
        .0
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Track {
    title: String,
    artist: String,
    album: String,
}

impl Track {
    /// With empty words for what the player does not tell.
    fn read(session: &Session, apple: bool) -> TrackWithCover {
        let Ok(properties) = properties(session) else {
            return TrackWithCover::default();
        };
        let text = |text: Result<HSTRING>| text.unwrap_or_default().to_string_lossy();
        let mut artist = text(properties.Artist());
        if artist.is_empty() {
            artist = text(properties.AlbumArtist());
        }
        let mut album = text(properties.AlbumTitle());
        if apple {
            (artist, album) = split_apple(artist, album);
        }
        TrackWithCover {
            track: Self {
                title: text(properties.Title()),
                artist,
                album,
            },
            properties: Some(properties),
        }
    }
}

/// The properties also lead to the cover, which is read only if it is needed.
#[derive(Default)]
struct TrackWithCover {
    track: Track,
    properties: Option<Properties>,
}

impl std::ops::Deref for TrackWithCover {
    type Target = Track;

    fn deref(&self) -> &Track {
        &self.track
    }
}

fn properties(session: &Session) -> Result<Properties> {
    let properties = session.TryGetMediaPropertiesAsync()?;
    wait(|done| properties.when(done))
}

/// Apple Music tells the album as a part of the artist: `Artist — Album`.
fn split_apple(artist: String, album: String) -> (String, String) {
    match artist.split_once(" — ") {
        Some((artist, album_too)) if album.is_empty() => (artist.into(), album_too.into()),
        _ => (artist, album),
    }
}

/// Where the title is, in Windows' own time.
#[derive(Clone, Copy, Debug, Default)]
struct Times {
    start: i64,
    end: i64,
    position: i64,
    /// When the player said so.
    updated: i64,
}

impl Times {
    fn read(session: &Session) -> Result<Self> {
        let times = session.GetTimelineProperties()?;
        Ok(Self {
            start: times.StartTime()?.ticks(),
            end: times.EndTime()?.ticks(),
            position: times.Position()?.ticks(),
            updated: times.LastUpdatedTime()?.ticks(),
        })
    }

    /// In milliseconds. Live streams have none, and some players never tell it.
    fn length(&self) -> Option<u64> {
        let ticks = self.end.checked_sub(self.start)?;
        u64::try_from(ticks / TICKS).ok().filter(|ms| *ms > 0)
    }

    /// In milliseconds. Players tell it now and then, so the time since then is added.
    fn position(&self, playing: bool, rate: f64, now: i64) -> Option<u64> {
        let length = self.length()?;
        let mut position = self.position.saturating_sub(self.start) / TICKS;
        // Without a time, or with one from the future, the position is all that there is.
        if playing && self.updated > 0 && now > self.updated {
            let passed = (now - self.updated) / TICKS;
            position = position.saturating_add((passed as f64 * rate) as i64);
        }
        Some(u64::try_from(position).unwrap_or(0).min(length))
    }

    fn ticks_at(&self, position: u64) -> i64 {
        let ms = position.min(self.length().unwrap_or(0));
        self.start.saturating_add(ms as i64 * TICKS)
    }
}

/// The same clock as the one in [`Times`].
fn now() -> i64 {
    // SAFETY: a plain call.
    let FILETIME {
        dwLowDateTime: low,
        dwHighDateTime: high,
    } = unsafe { GetSystemTimeAsFileTime() };
    (i64::from(high) << 32) | i64::from(low)
}

/// Knows what the phone shows, which counts on by itself. So it hears about the position only
/// when it is wrong there.
#[derive(Default)]
struct Clock {
    told: Option<(u64, Instant, bool)>,
}

impl Clock {
    /// Returns the position to tell, which is the last one again if that will do. With `news`,
    /// a message goes out anyway.
    fn settle(
        &mut self,
        position: u64,
        length: u64,
        playing: bool,
        news: bool,
        now: Instant,
    ) -> u64 {
        if let Some((told, at, was_playing)) = self.told
            && !news
            && playing == was_playing
        {
            let passed = if playing {
                (now - at).as_millis() as u64
            } else {
                0
            };
            if (told + passed).min(length).abs_diff(position) <= DRIFT {
                return told;
            }
        }
        self.told = Some((position, now, playing));
        position
    }
}

/// The picture of the current title.
#[derive(Default)]
struct Cover {
    of: Option<(String, Track)>,
    since: Option<Instant>,
    looks: usize,
    /// Changes with the picture.
    name: Option<String>,
    bytes: Vec<u8>,
}

impl Cover {
    fn follow(&mut self, (player, track): (&str, &TrackWithCover)) {
        let same = matches!(&self.of, Some((p, t)) if p == player && *t == track.track);
        if !same {
            self.of = Some((player.into(), track.track.clone()));
            self.since = None;
            self.looks = 0;
        }
        let passed = self.since.get_or_insert_with(Instant::now).elapsed();
        if !is_due(self.looks, passed) {
            return;
        }
        self.looks += 1;
        let bytes = track.properties.as_ref().map(cover);
        let bytes = bytes.and_then(|bytes| bytes.ok()).and_then(fit);
        // One that cannot be read just now is still the right one for this title.
        if bytes.is_none() && same {
            return;
        }
        self.name = bytes
            .as_ref()
            .map(|bytes| format!("media:{}", short_id(bytes)));
        self.bytes = bytes.unwrap_or_default();
    }
}

fn is_due(looks: usize, passed: Duration) -> bool {
    COVER_LOOKS.get(looks).is_some_and(|after| passed >= *after)
}

fn cover(properties: &Properties) -> Result<Vec<u8>> {
    let failed = || Error::from_hresult(E_FAIL);
    let opening = properties.Thumbnail()?.OpenReadAsync()?;
    let stream = wait(|done| opening.when(done))?;
    let size = stream.Size()?;
    if size == 0 || size > MAX_COVER {
        return Err(failed());
    }
    let size = size as u32;
    let buffer = Buffer::Create(size)?;
    let reading = stream.ReadAsync(&buffer, size, InputStreamOptions::None)?;
    let buffer = wait(|done| reading.when(done))?;
    let mut bytes = vec![0; buffer.Length()? as usize];
    DataReader::FromBuffer(&buffer)?.ReadBytes(&mut bytes)?;
    Ok(bytes)
}

/// Makes it something that the phone takes.
fn fit(bytes: Vec<u8>) -> Option<Vec<u8>> {
    let known = bytes.starts_with(&[0xFF, 0xD8, 0xFF]) || bytes.starts_with(b"\x89PNG");
    if known && bytes.len() <= MAX_PICTURE {
        return Some(bytes);
    }
    shrink(&bytes).ok().filter(|b| b.len() <= MAX_PICTURE)
}

/// Draws the picture again as a small JPEG.
fn shrink(bytes: &[u8]) -> Result<Vec<u8>> {
    let failed = || Error::from_hresult(E_FAIL);
    // SAFETY: COM is ready on this thread, and the objects are live. The streams have copies of
    // their own, and the buffer at the end has the length that is given.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let input = SHCreateMemStream(Some(bytes)).ok_or_else(failed)?;
        let picture = factory
            .CreateDecoderFromStream(&input, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?
            .GetFrame(0)?;
        let (mut width, mut height) = (0, 0);
        picture.GetSize(&mut width, &mut height)?;
        let (width, height) = small_size(width, height);
        let small = factory.CreateBitmapScaler()?;
        small.Initialize(&picture, width, height, WICBitmapInterpolationModeFant)?;
        let plain = factory.CreateFormatConverter()?;
        plain.Initialize(
            &small,
            &GUID_WICPixelFormat24bppBGR,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;

        let output = SHCreateMemStream(None).ok_or_else(failed)?;
        let encoder = factory.CreateEncoder(&GUID_ContainerFormatJpeg, std::ptr::null())?;
        encoder.Initialize(&output, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.ok_or_else(failed)?;
        frame.Initialize(None)?;
        frame.SetSize(width, height)?;
        frame.SetPixelFormat(&mut GUID_WICPixelFormat24bppBGR.clone())?;
        frame.WriteSource(&plain, std::ptr::null())?;
        frame.Commit()?;
        encoder.Commit()?;

        let mut len = 0;
        output.Seek(0, STREAM_SEEK_END, Some(&mut len))?;
        output.Seek(0, STREAM_SEEK_SET, None)?;
        let mut bytes = vec![0; len as usize];
        let mut read = 0;
        output
            .Read(bytes.as_mut_ptr().cast(), len as u32, Some(&mut read))
            .ok()?;
        bytes.truncate(read as usize);
        Ok(bytes)
    }
}

/// With the same shape, and never larger than before.
fn small_size(width: u32, height: u32) -> (u32, u32) {
    let longest = width.max(height).max(SMALL_COVER);
    let scale = |side: u32| {
        let side = u64::from(side) * u64::from(SMALL_COVER) / u64::from(longest);
        (side as u32).max(1)
    };
    (scale(width), scale(height))
}

fn is_apple(app: &str) -> bool {
    app.starts_with("AppleInc.AppleMusicWin_")
}

/// What the user calls the player that Windows calls `app`.
fn name_of(app: &str) -> String {
    known(app)
        .map(String::from)
        .or_else(|| start_menu_name(app))
        .unwrap_or_else(|| readable(app))
}

/// Those whose own word says little, or that have many of them.
fn known(app: &str) -> Option<&'static str> {
    if is_apple(app) {
        return Some("Apple Music");
    }
    // A folder says nothing about the program in it.
    let app = app.rsplit('\\').next()?.to_ascii_lowercase();
    [
        ("spotify", "Spotify"),
        ("msedge", "Microsoft Edge"),
        ("microsoftedge", "Microsoft Edge"),
        ("chrome", "Google Chrome"),
        ("firefox", "Firefox"),
        // Firefox names itself after its folder. This is the usual one.
        ("308046b0af4a39cb", "Firefox"),
        ("brave", "Brave"),
        ("opera", "Opera"),
        ("vivaldi", "Vivaldi"),
        ("zunemusic", "Media Player"),
        ("vlc", "VLC"),
    ]
    .into_iter()
    .find(|(word, _)| app.contains(word))
    .map(|(_, name)| name)
}

/// The name in the Start menu, if it is there.
fn start_menu_name(app: &str) -> Option<String> {
    if app.is_empty() || app.contains(['\\', '/', ':']) {
        return None;
    }
    let path = HSTRING::from(format!(r"shell:AppsFolder\{app}"));
    // SAFETY: COM is ready on this thread. The string is NUL-terminated, and ours to free.
    let name = unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&path, None::<&IBindCtx>).ok()?;
        let raw = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?;
        let name = String::from_utf16_lossy(raw.as_wide());
        CoTaskMemFree(Some(raw.0.cast_const().cast()));
        name
    };
    // It repeats what it does not know.
    (!name.is_empty() && !name.contains(['!', '_'])).then_some(name)
}

/// Makes the best of `Maker.SomePlayer_1a2b3c!App` or `some_player.exe`.
fn readable(app: &str) -> String {
    let file = app.rsplit(['\\', '/']).next().unwrap_or_default();
    let word = match file.split_once('!') {
        Some((package, _)) => {
            let name = package.split('_').next().unwrap_or_default();
            name.rsplit('.').next().unwrap_or_default()
        }
        None => file.strip_suffix(".exe").unwrap_or(file),
    };
    let mut name = String::new();
    for letter in word.chars() {
        let after_small = name.chars().last().is_some_and(char::is_lowercase);
        if name.is_empty() {
            name.extend(letter.to_uppercase());
        } else if letter == '_' {
            name.push(' ');
        } else {
            if letter.is_uppercase() && after_small {
                name.push(' ');
            }
            name.push(letter);
        }
    }
    if name.is_empty() {
        "Player".into()
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

    const SECOND: i64 = 1000 * TICKS;

    fn com() {
        // SAFETY: the thread belongs to one test.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.unwrap();
    }

    #[test]
    fn apple_music_hides_the_album_in_the_artist() {
        let split = |artist: &str, album: &str| split_apple(artist.into(), album.into());
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(split("A — B", ""), pair("A", "B"));
        assert_eq!(split("A — B — C", ""), pair("A", "B — C"));
        assert_eq!(split("A - B", ""), pair("A - B", ""));
        assert_eq!(split("A — B", "C"), pair("A — B", "C"));
        assert_eq!(split("", ""), pair("", ""));
    }

    #[test]
    fn players_have_readable_names() {
        assert_eq!(
            name_of("AppleInc.AppleMusicWin_nzyj5cx40ttqa!App"),
            "Apple Music"
        );
        assert_eq!(name_of("Spotify.exe"), "Spotify");
        assert_eq!(name_of("MSEdge"), "Microsoft Edge");
        assert_eq!(known(r"C:\chrome\thing.exe"), None);
        assert_eq!(readable("Maker.SomePlayer_1a2b!App"), "Some Player");
        assert_eq!(readable(r"C:\Users\me\some_player.exe"), "Some player");
        assert_eq!(readable(""), "Player");
    }

    #[test]
    fn the_position_goes_on_since_the_player_told_it() {
        let times = Times {
            start: 5 * SECOND,
            end: 105 * SECOND,
            position: 15 * SECOND,
            updated: 1000 * SECOND,
        };
        let now = 1020 * SECOND;
        assert_eq!(times.length(), Some(100_000));
        assert_eq!(times.position(false, 1.0, now), Some(10_000));
        assert_eq!(times.position(true, 1.0, now), Some(30_000));
        assert_eq!(times.position(true, 2.0, now), Some(50_000));
        assert_eq!(times.position(true, 1.0, 9000 * SECOND), Some(100_000));
        assert_eq!(times.position(true, 1.0, 0), Some(10_000));
        assert_eq!(times.ticks_at(2000), 7 * SECOND);
        assert_eq!(times.ticks_at(u64::MAX), 105 * SECOND);
        assert_eq!(Times::default().length(), None);
        assert_eq!(Times::default().position(true, 1.0, now), None);
    }

    #[test]
    fn the_phone_hears_of_the_position_only_when_it_is_wrong() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut clock = Clock::default();
        let end = 100_000;
        assert_eq!(clock.settle(10_000, end, true, true, start), 10_000);
        assert_eq!(clock.settle(10_500, end, true, false, at(500)), 10_000);
        assert_eq!(clock.settle(14_100, end, true, false, at(5000)), 10_000);
        // The user moved it.
        assert_eq!(clock.settle(50_000, end, true, false, at(5500)), 50_000);
        assert_eq!(clock.settle(50_500, end, true, false, at(6000)), 50_000);
        // Something else goes out, so the old position would be wrong.
        assert_eq!(clock.settle(51_000, end, true, true, at(6500)), 51_000);
        assert_eq!(clock.settle(51_100, end, false, false, at(6600)), 51_100);
        assert_eq!(clock.settle(51_100, end, false, false, at(60_000)), 51_100);
        // At the end it stands still, here and there.
        assert_eq!(clock.settle(99_000, end, true, true, at(61_000)), 99_000);
        assert_eq!(clock.settle(end, end, true, false, at(90_000)), 99_000);
    }

    #[test]
    fn covers_are_looked_for_a_few_times() {
        assert!(is_due(0, Duration::ZERO));
        assert!(!is_due(1, Duration::from_millis(500)));
        assert!(is_due(1, Duration::from_secs(1)));
        assert!(!is_due(COVER_LOOKS.len(), Duration::from_secs(9999)));
    }

    #[test]
    fn covers_keep_their_shape() {
        assert_eq!(small_size(3000, 1500), (600, 300));
        assert_eq!(small_size(100, 50), (100, 50));
        assert_eq!(small_size(100_000, 1), (600, 1));
    }

    /// A bitmap with noise, which no phone format makes small.
    #[test]
    fn covers_that_do_not_fit_are_drawn_again() {
        com();
        let (width, height) = (1000u32, 800u32);
        let size = width * height * 3;
        let mut bitmap = b"BM".to_vec();
        bitmap.extend((54 + size).to_le_bytes());
        for number in [0, 54, 40, width, height, 1 | 24 << 16, 0, size, 0, 0, 0, 0] {
            bitmap.extend(number.to_le_bytes());
        }
        let mut seed = 1u32;
        bitmap.extend((0..size).map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 24) as u8
        }));
        let small = fit(bitmap).unwrap();
        assert!(small.starts_with(&[0xFF, 0xD8]) && small.len() <= MAX_PICTURE);
        assert_eq!(fit(b"nothing".to_vec()), None);
        let fine = b"\x89PNG and so on".to_vec();
        assert_eq!(fit(fine.clone()), Some(fine));
    }

    #[test]
    fn a_player_that_never_answers_is_given_up() {
        let started = Instant::now();
        assert!(
            wait::<()>(|done| {
                std::mem::forget(done);
                Ok(())
            })
            .is_err()
        );
        assert!(started.elapsed() < PATIENCE * 2);
    }

    /// It does not print what plays, only its shape.
    #[test]
    #[ignore = "reads this machine"]
    fn read_for_real() {
        com();
        let mut media = Media::new();
        for _ in 0..6 {
            let started = Instant::now();
            let mut now = media.read();
            let took = started.elapsed();
            if now.is_null() {
                println!("nothing plays, in {took:?}");
            } else {
                for key in ["title", "artist", "album"] {
                    let len = now[key].as_str().unwrap().chars().count();
                    now[key] = json!(format!("{len} letters"));
                }
                now["players"] = json!(now["players"].as_array().unwrap().len());
                println!(
                    "{now}, cover {} bytes, in {took:?}",
                    media.cover.bytes.len()
                );
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        let unknown = media.act(Action::Media(MediaAction::Player("none".into())));
        assert_eq!(unknown, Err(GONE.into()));
    }
}
