//! Streams this machine's screen to a paired viewer.
//!
//! ```text
//! video thread:    capture, shared with other viewers -> encode -> Handoff
//! send thread:     Handoff -> packets and parity -> UDP
//! recording:       one for all viewers -> each one's sound thread
//! sound thread:    encode -> UDP
//! receive thread:  UDP -> reports -> bitrate, parity, keyframes
//!                      -> input -> Windows, or the gamepad driver on a thread of its own
//! cursor thread:   the pointer's position and visibility -> UDP, its image -> QUIC
//! ```

mod cursor;
pub mod desktop;
mod dismiss;
mod error;
mod hearing;
mod held;
pub mod matching;
mod receive;
mod recording;
mod screens;
pub mod second;
mod shared;
mod sound;
pub mod speaker;
mod video;
pub mod window;

pub use dismiss::Dismiss;
pub use error::{HostError, Result};
pub use window::WindowShare;

use media::{Display, Look};
use monitor::Mode;
use net::media::Role;
use net::{ConnectionError, DeviceId, Session, control};
use proto::wire::{Control, Start};
use second::{SecondError, SecondMonitor};
use shared::{Shared, Shown};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread::JoinHandle;
use std::time::Duration;
use stream::serve::{FAREWELL, START_LIMIT, start_of};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::time::timeout;

/// Between two looks for a display.
const NO_DISPLAY_INTERVAL: Duration = Duration::from_millis(700);

#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Counted across all attached displays.
    pub display: u32,
    /// Limits below what the displays and the default would give.
    pub max_fps: Option<u32>,
    pub max_mbps: Option<u32>,
    /// Ignore the viewer's keyboard, mouse and gamepads.
    pub view_only: bool,
    /// Share the clipboard. With `view_only`, only towards the viewer.
    pub clipboard: bool,
    /// Does the clipboard's work if this process has too many rights for it.
    pub clipboard_helper: Option<clipboard::Helper>,
    /// Pass the same one to every session.
    pub second: SecondMonitor,
    /// Pass the same one to every session.
    pub dismiss: Dismiss,
    /// Becomes true when a viewer could not see the lock screen or a permission prompt here.
    pub shut_out: Arc<AtomicBool>,
}

/// Ends the threads when `serve` returns or is dropped.
struct StopOnDrop(Arc<Shared>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// Tells a viewer why it cannot be served.
pub async fn refuse(mut session: Session, why: &str) {
    let answer = async {
        // Before it has said what it wants, it does not listen.
        control::receive(&mut session.control.1).await?;
        let reason = Control::Failed(why.into());
        control::send(&mut session.control.0, &reason).await
    };
    if let Ok(Ok(())) = timeout(START_LIMIT, answer).await {
        let _ = timeout(FAREWELL, session.connection.closed()).await;
    }
    session.connection.close(0u32.into(), b"");
}

/// Serves one viewer until either side closes the connection. There may be several at once, but
/// only one from each device. To end it early, close the session's connection.
pub async fn serve(mut session: Session, options: Options) -> Result<()> {
    let start = start_of(&mut session).await?;
    let second = options.second.clone();
    let id = session.device.id;
    let displays = async {
        let alone = start.second_monitor.is_none() && has_no_display(&second, id).await;
        let size = if alone {
            let usual = start.match_display.unwrap_or((1920, 1080));
            let why = "The other device has no screen that is on, so it shows an extra one.";
            control::send(&mut session.control.0, &Control::Notice(why.into())).await?;
            Some(usual)
        } else {
            start.second_monitor
        };
        let display = open_second(&mut session, &second, &start, size).await?;
        let matched = !alone && matching::open(&mut session, &second, &options, &start).await?;
        Ok::<_, HostError>(Shown {
            second: display,
            stands_in: matched,
            window: None,
        })
    };
    let result = match displays.await {
        Ok(shown) => stream(&mut session, options, start, shown).await,
        Err(error) => {
            // The viewer shows the reason, and then closes.
            let reason = Control::Failed(error.to_string());
            let _ = control::send(&mut session.control.0, &reason).await;
            let _ = timeout(FAREWELL, session.connection.closed()).await;
            Err(error)
        }
    };
    let ended = match session.connection.close_reason() {
        Some(ConnectionError::ApplicationClosed(close)) => close.error_code == 0u32.into(),
        _ => false,
    };
    session.connection.close(0u32.into(), b"");
    let removed = matches!(result, Ok(End::Removed));
    let _ = tokio::task::spawn_blocking(move || {
        speaker::release(id, ended || removed);
        second.release(id, ended || removed);
    })
    .await;
    // A lost connection is how every session ends.
    result.map(|_| ())
}

/// Like [`serve`], but shows only one window and lets the viewer use only that. The clipboard is
/// not shared, and no display changes.
///
/// The caller has checked that this device may have this window.
pub async fn serve_window(
    mut session: Session,
    options: Options,
    share: WindowShare,
) -> Result<()> {
    let start = Start {
        second_monitor: None,
        match_display: None,
        ..start_of(&mut session).await?
    };
    let start = Start {
        audio: start.audio && share.sound,
        ..start
    };
    let options = Options {
        clipboard: false,
        ..options
    };
    let id = session.device.id;
    window::restore(share.window);
    let shown = Shown {
        window: Some(share.window),
        ..Default::default()
    };
    let result = stream(&mut session, options, start, shown).await;
    session.connection.close(0u32.into(), b"");
    let _ = tokio::task::spawn_blocking(move || speaker::release(id, true)).await;
    result.map(|_| ())
}

/// Whether this viewer would see nothing, because all displays are unplugged or have left by being
/// switched off, and the driver is there to help. A virtual one that is there for anyone else
/// will do.
async fn has_no_display(second: &SecondMonitor, id: DeviceId) -> bool {
    // Displays also go for a moment while they change their mode.
    for _ in 0..2 {
        let second = second.clone();
        let look = move || {
            let own = second.display_of(id);
            let mut all = (0..).map_while(|index| Display::find(index).ok());
            monitor::is_installed() && all.all(|display| Some(display.name()) == own)
        };
        if !tokio::task::spawn_blocking(look).await.unwrap_or_default() {
            return false;
        }
        tokio::time::sleep(NO_DISPLAY_INTERVAL).await;
    }
    true
}

/// Prepares the virtual display if the viewer wants one, and otherwise removes the one that it
/// had before.
async fn open_second(
    session: &mut Session,
    second: &SecondMonitor,
    start: &Start,
    size: Option<(u16, u16)>,
) -> Result<Option<Display>> {
    let (second, device) = (second.clone(), session.device.clone());
    let Some((width, height)) = size else {
        if start.match_display.is_none() {
            let _ = tokio::task::spawn_blocking(move || second.release(device.id, true)).await;
        }
        return Ok(None);
    };
    let mode =
        Mode::new(width.into(), height.into(), start.max_fps.into()).ok_or(SecondError::Mode)?;
    control::send(&mut session.control.0, &Control::Preparing).await?;
    let opened = tokio::task::spawn_blocking(move || second.open(&device, mode))
        .await
        .map_err(std::io::Error::other)??;
    if let Some(notice) = opened.notice {
        control::send(&mut session.control.0, &Control::Notice(notice)).await?;
    }
    Ok(Some(Display::named(opened.name)))
}

enum End {
    Closed,
    /// Someone at this machine took the virtual display away.
    Removed,
}

async fn stream(
    session: &mut Session,
    options: Options,
    start: Start,
    shown: Shown,
) -> Result<End> {
    let address = session.connection.remote_address().ip();
    let same_machine = address.is_loopback() || session.connection.local_ip() == Some(address);
    let (sender, receiver) = net::media::open(session, Role::Host, None)?;
    let port = sender.port()?;
    let shared = Arc::new(Shared::new(
        session.device.id,
        options,
        shown,
        start,
        sender,
        same_machine,
    ));
    let stop = StopOnDrop(shared.clone());
    let (say, mut to_say) = unbounded_channel();

    let threads = [
        spawn("receive", &shared, &say, {
            let say = say.clone();
            move |s| receive::run(s, receiver, say)
        })?,
        spawn("send", &shared, &say, |s| Ok(stream::send::run(s)?))?,
        spawn("sound", &shared, &say, {
            let say = say.clone();
            move |s| sound::run(s, &say)
        })?,
        spawn("video", &shared, &say, {
            let say = say.clone();
            move |s| video::run(s, &say)
        })?,
        spawn("cursor", &shared, &say, {
            let say = say.clone();
            move |s| cursor::run(s, &say)
        })?,
    ];
    let (connection, view_only) = (&session.connection, shared.options.view_only);
    let clipboard = match &shared.options.clipboard_helper {
        _ if !shared.options.clipboard => None,
        Some(helper) => Some(clipboard::start_through(
            connection,
            Role::Host,
            view_only,
            helper,
        )),
        // With the rights of Windows itself, it would read files that the user may not.
        None if desktop::is_system() => None,
        None => Some(clipboard::start(connection, Role::Host, view_only)),
    };
    let started = Control::Started { port };
    let mut result = control::send(&mut session.control.0, &started).await;
    if session.more
        && let Some(displays) = shared.displays()
    {
        let _ = say.send(displays);
    }
    let allowed = !shared.options.view_only && shared.shown.window.is_none();
    if session.more && allowed {
        let _ = say.send(Control::Abilities {
            touch: true,
            microphone: tokio::task::spawn_blocking(audio::microphone::is_installed)
                .await
                .unwrap_or(false),
        });
    }
    // Reading a message must not be cut short, so this one future lives as long as the stream.
    let requests = listen(&mut session.control.1, allowed, &shared, &say);
    tokio::pin!(requests);
    let mut asked = shared.options.dismiss.listen();
    let dismissed = dismiss::wait(&mut asked, shared.device);
    tokio::pin!(dismissed);
    let mut end = End::Closed;
    while result.is_ok() {
        tokio::select! {
            _ = session.connection.closed() => break,
            () = &mut requests => break,
            () = &mut dismissed => {
                // After a mere failure, a viewer would try again.
                let why = Control::Notice("The other device ended the connection.".into());
                let _ = control::send(&mut session.control.0, &why).await;
                let _ = control::send(&mut session.control.0, &Control::Removed).await;
                let _ = timeout(FAREWELL, session.connection.closed()).await;
                end = End::Removed;
                break;
            }
            Some(message) = to_say.recv() => {
                result = control::send(&mut session.control.0, &message).await;
                if let Control::Failed(_) | Control::Removed = message {
                    if message == Control::Removed {
                        end = End::Removed;
                    }
                    // Give the message time to arrive; the viewer then closes.
                    let _ = timeout(FAREWELL, session.connection.closed()).await;
                    break;
                }
            }
        }
    }
    drop(stop);
    if let Some(clipboard) = clipboard {
        clipboard.stop().await;
    }
    let _ = tokio::task::spawn_blocking(move || {
        for thread in threads {
            let _ = thread.join();
        }
    })
    .await;
    Ok(end)
}

/// Handles what the viewer asks for during the stream. Ends with the connection.
async fn listen(
    stream: &mut net::RecvStream,
    allowed: bool,
    shared: &Shared,
    say: &UnboundedSender<Control>,
) {
    while let Ok(message) = control::receive(stream).await {
        match message {
            Control::SecureAttention if allowed => desktop::secure_attention(),
            Control::Look { hdr, sharp } => shared.set_look(Look { hdr, sharp }),
            Control::Show(index) => {
                shared.choose(index);
                if let Some(displays) = shared.displays() {
                    let _ = say.send(displays);
                }
            }
            _ => {}
        }
    }
}

/// Tells the viewer, and with that ends the session, if a thread panics.
struct EndOnPanic(UnboundedSender<Control>);

impl Drop for EndOnPanic {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let _ = self.0.send(Control::Failed("internal error".into()));
        }
    }
}

fn spawn(
    name: &str,
    shared: &Arc<Shared>,
    say: &UnboundedSender<Control>,
    body: impl FnOnce(&Shared) -> Result<()> + Send + 'static,
) -> Result<JoinHandle<()>> {
    let (shared, say) = (shared.clone(), say.clone());
    Ok(std::thread::Builder::new()
        .name(format!("host {name}"))
        .spawn(move || {
            let _end = EndOnPanic(say.clone());
            if let Err(error) = media::process::raise_priority()
                .map_err(HostError::from)
                .and_then(|()| body(&shared))
            {
                let _ = say.send(Control::Failed(error.to_string()));
            }
        })?)
}
