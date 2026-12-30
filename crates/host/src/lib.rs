//! Streams this machine's screen to a paired viewer.
//!
//! ```text
//! video thread:    capture -> encode -> Handoff
//! send thread:     Handoff -> packets and parity -> UDP
//! sound thread:    capture -> encode -> UDP
//! receive thread:  UDP -> reports -> bitrate, parity, keyframes
//!                      -> input -> Windows, or the gamepad driver on a thread of its own
//! cursor thread:   the pointer's position and visibility -> UDP, its image -> QUIC
//! ```

mod cursor;
pub mod desktop;
mod error;
pub mod matching;
pub mod rate;
mod receive;
pub mod second;
mod send;
mod shared;
mod sound;
pub mod speaker;
mod video;

pub use error::{HostError, Result};

use media::Display;
use monitor::Mode;
use net::media::Role;
use net::{ConnectionError, Session, control};
use proto::wire::{Control, Start};
use second::{SecondError, SecondMonitor};
use shared::Shared;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread::JoinHandle;
use std::time::Duration;
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::time::timeout;

const START_LIMIT: Duration = Duration::from_secs(5);
const FAREWELL: Duration = Duration::from_secs(2);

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
    /// Pass the same one to every session.
    pub second: SecondMonitor,
    /// Wake its waiters to end the session, because the person at this machine wants that.
    pub dismiss: Arc<Notify>,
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
        control::send(&mut session.control.0, &Control::Failed(why.into())).await
    };
    if let Ok(Ok(())) = timeout(START_LIMIT, answer).await {
        let _ = timeout(FAREWELL, session.connection.closed()).await;
    }
    session.connection.close(0u32.into(), b"");
}

/// Serves one viewer until either side closes the connection.
///
/// Windows allows one capture of a display per process, so wait for this to return before
/// serving another viewer. To end it early, close the session's connection, and the viewer comes
/// back. After `replaced` it does not.
pub async fn serve(mut session: Session, options: Options, replaced: Arc<Notify>) -> Result<()> {
    let first = timeout(START_LIMIT, control::receive(&mut session.control.1))
        .await
        .map_err(|_| net::Error::Unreachable)??;
    let Control::Start(start) = first else {
        return Err(net::Error::Protocol.into());
    };
    let second = options.second.clone();
    let displays = async {
        let display = open_second(&mut session, &second, &start).await?;
        let matched = matching::open(&mut session, &second, &options, &start).await?;
        Ok::<_, HostError>((display, matched))
    };
    let result = match displays.await {
        Ok(displays) => stream(&mut session, options, start, displays, &replaced).await,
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
        speaker::release(ended || removed);
        second.release(ended || removed);
    })
    .await;
    // A lost connection is how every session ends.
    result.map(|_| ())
}

/// Prepares the virtual display if the viewer wants one, and otherwise removes it.
async fn open_second(
    session: &mut Session,
    second: &SecondMonitor,
    start: &Start,
) -> Result<Option<Display>> {
    let second = second.clone();
    let Some((width, height)) = start.second_monitor else {
        if start.match_display.is_none() {
            let _ = tokio::task::spawn_blocking(move || second.release(true)).await;
        }
        return Ok(None);
    };
    let mode =
        Mode::new(width.into(), height.into(), start.max_fps.into()).ok_or(SecondError::Mode)?;
    control::send(&mut session.control.0, &Control::Preparing).await?;
    let name = tokio::task::spawn_blocking(move || second.open(mode))
        .await
        .map_err(std::io::Error::other)??;
    Ok(Some(Display::named(name)))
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
    (second, matched): (Option<Display>, Option<Display>),
    replaced: &Notify,
) -> Result<End> {
    let address = session.connection.remote_address().ip();
    let same_machine = address.is_loopback() || session.connection.local_ip() == Some(address);
    let (sender, receiver) = net::media::open(session, Role::Host, None)?;
    let port = sender.port()?;
    let shared = Arc::new(Shared::new(
        options,
        second,
        matched,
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
        spawn("send", &shared, &say, send::run)?,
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
    // With the rights of Windows itself, it would read files that the user may not.
    let allowed = shared.options.clipboard && !desktop::is_system();
    let clipboard = allowed
        .then(|| clipboard::start(&session.connection, Role::Host, shared.options.view_only));
    let started = Control::Started { port };
    let mut result = control::send(&mut session.control.0, &started).await;
    // Reading a message must not be cut short, so this one future lives as long as the stream.
    let requests = listen(&mut session.control.1, !shared.options.view_only);
    tokio::pin!(requests);
    let dismiss = shared.options.dismiss.clone();
    let dismissed = dismiss.notified();
    tokio::pin!(dismissed);
    let mut end = End::Closed;
    while result.is_ok() {
        let why = tokio::select! {
            _ = session.connection.closed() => break,
            () = &mut requests => break,
            () = &mut dismissed => "The other device ended the connection.",
            () = replaced.notified() => "Another device took over the connection.",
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
                continue;
            }
        };
        // After a mere failure, a viewer would try again.
        let why = Control::Notice(why.into());
        let _ = control::send(&mut session.control.0, &why).await;
        let _ = control::send(&mut session.control.0, &Control::Removed).await;
        let _ = timeout(FAREWELL, session.connection.closed()).await;
        end = End::Removed;
        break;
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
async fn listen(stream: &mut net::RecvStream, allowed: bool) {
    while let Ok(message) = control::receive(stream).await {
        if message == Control::SecureAttention && allowed {
            desktop::secure_attention();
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
