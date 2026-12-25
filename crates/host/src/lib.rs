//! Streams this machine's screen to a paired viewer.
//!
//! ```text
//! video thread:    capture -> encode -> Handoff
//! send thread:     Handoff -> packets and parity -> UDP
//! sound thread:    capture -> encode -> UDP
//! receive thread:  UDP -> reports -> bitrate, parity, keyframes
//!                      -> input -> Windows
//! cursor thread:   the pointer's position and visibility -> UDP, its image -> QUIC
//! ```

mod cursor;
mod error;
pub mod rate;
mod receive;
mod send;
mod shared;
mod sound;
mod video;

pub use error::{HostError, Result};

use net::media::Role;
use net::{Session, control};
use proto::wire::Control;
use shared::Shared;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::time::timeout;

const START_LIMIT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Counted across all attached displays.
    pub display: u32,
    /// Limits below what the displays and the default would give.
    pub max_fps: Option<u32>,
    pub max_mbps: Option<u32>,
    /// Ignore the viewer's keyboard and mouse.
    pub view_only: bool,
}

/// Ends the threads when `serve` returns or is dropped.
struct StopOnDrop(Arc<Shared>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// Serves one viewer until either side closes the connection.
///
/// Windows allows one capture of a display per process, so wait for this to return before
/// serving another viewer. To end it early, close the session's connection.
pub async fn serve(mut session: Session, options: Options) -> Result<()> {
    let first = timeout(START_LIMIT, control::receive(&mut session.control.1))
        .await
        .map_err(|_| net::Error::Unreachable)??;
    let Control::Start(start) = first else {
        return Err(net::Error::Protocol.into());
    };
    let (sender, receiver) = net::media::open(&session, Role::Host, None)?;
    let port = sender.port()?;
    let shared = Arc::new(Shared::new(options, start, sender));
    let stop = StopOnDrop(shared.clone());
    let (say, mut to_say) = unbounded_channel();

    let threads = [
        spawn("receive", &shared, &say, move |s| receive::run(s, receiver))?,
        spawn("send", &shared, &say, send::run)?,
        spawn("sound", &shared, &say, sound::run)?,
        spawn("video", &shared, &say, video::run)?,
        spawn("cursor", &shared, &say, {
            let say = say.clone();
            move |s| cursor::run(s, &say)
        })?,
    ];
    let started = Control::Started { port };
    let mut result = control::send(&mut session.control.0, &started).await;
    while result.is_ok() {
        tokio::select! {
            _ = session.connection.closed() => break,
            Some(message) = to_say.recv() => {
                result = control::send(&mut session.control.0, &message).await;
                if let Control::Failed(_) = message {
                    // Give the message time to arrive; the viewer then closes.
                    let _ = timeout(Duration::from_secs(2), session.connection.closed()).await;
                    break;
                }
            }
        }
    }
    drop(stop);
    session.connection.close(0u32.into(), b"");
    let _ = tokio::task::spawn_blocking(move || {
        for thread in threads {
            let _ = thread.join();
        }
    })
    .await;
    // A lost connection is how every session ends.
    Ok(())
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
