//! Copy on one machine and paste on the other: text, pictures, files and folders.
//!
//! ```text
//! board thread:  Windows' clipboard. Notices copies, and offers what the other side copied
//! link task:     tells the other side about copies, and brings over what is pasted
//! ```
//!
//! Only the kind of content is announced when something is copied, and short text with it. The
//! rest is sent when somebody pastes. Everything runs on the connection of a session, so only a
//! paired device gets here.

mod board;
mod bridge;
mod error;
mod files;
mod link;
mod names;
mod object;
mod pace;
mod read;
#[cfg(test)]
mod tests;
mod wire;

use board::Board;
pub use bridge::{Helper, Task};
use error::{Error, Result};
use net::Connection;
use net::media::Role;
use std::time::Duration;
use tokio::sync::mpsc::unbounded_channel;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use wire::Hello;

const STOP_LIMIT: Duration = Duration::from_secs(2);

/// The shared clipboard of one session. Ends with [`Clipboard::stop`] or when dropped.
pub struct Clipboard {
    link: JoinHandle<()>,
    board: Option<Board>,
}

/// Shares the clipboard for as long as the connection lasts, if the other side does so too.
///
/// With `view_only`, nothing goes from the viewer to the host, on whichever side it is set.
/// A clipboard that does not work is no reason to end the session, so there are no errors.
/// Must be called inside a Tokio runtime.
pub fn start(connection: &Connection, role: Role, view_only: bool) -> Clipboard {
    share(connection, role, view_only, is_same_machine(connection))
}

/// The same, but the helper does the work. It calls [`start_as_helper`].
pub fn start_through(
    connection: &Connection,
    role: Role,
    view_only: bool,
    helper: &Helper,
) -> Clipboard {
    let (connection, helper) = (connection.clone(), helper.clone());
    let link = tokio::spawn(async move {
        if !is_same_machine(&connection) {
            bridge::run(connection, role, view_only, helper).await;
        }
    });
    Clipboard { link, board: None }
}

/// For a process that [`Helper::new`] has started, with the connection from [`net::local::join`].
pub fn start_as_helper(connection: &Connection, role: Role, view_only: bool) -> Clipboard {
    // The helper hears only that the process between it and the other machine has everything.
    read::ONLY_COPY.store(true, std::sync::atomic::Ordering::SeqCst);
    share(connection, role, view_only, false)
}

/// Both ends on one machine have the same clipboard already.
fn is_same_machine(connection: &Connection) -> bool {
    let peer = connection.remote_address().ip();
    peer.is_loopback() || connection.local_ip() == Some(peer)
}

fn share(connection: &Connection, role: Role, view_only: bool, same_machine: bool) -> Clipboard {
    let allow = match role {
        Role::Host => Hello {
            sends: true,
            receives: !view_only,
        },
        Role::Viewer => Hello {
            sends: !view_only,
            receives: true,
        },
    };
    let (copied, copies) = unbounded_channel();
    let board = if same_machine {
        None
    } else {
        Board::start(copied).ok()
    };
    let show = board.as_ref().map(Board::remote);
    let connection = connection.clone();
    let link = tokio::spawn(async move {
        if let Some(show) = show {
            // It ends with the connection.
            let _ = link::run(connection, role, allow, copies, move |o| show.show(o)).await;
        }
    });
    Clipboard { link, board }
}

impl Clipboard {
    /// Takes back what can no longer be pasted, so that no program waits for it.
    pub async fn stop(mut self) {
        // First, because the board may be waiting for the link.
        self.link.abort();
        if let Some(thread) = self.board.take().and_then(Board::quit) {
            let join = tokio::task::spawn_blocking(move || thread.join());
            let _ = timeout(STOP_LIMIT, join).await;
        }
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        self.link.abort();
    }
}
