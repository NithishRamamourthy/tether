//! Leaves the clipboard to another process, which has the rights of the user at the screen. We
//! only pass bytes on: this process may have all rights, and would reach files that the user may
//! not.

use crate::link::PIECE;
use crate::pace::Pace;
use net::media::Role;
use net::{Connection, RecvStream, SendStream, local};
use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::sleep;

/// Nobody may be signed in yet.
const RETRY_INTERVAL: Duration = Duration::from_secs(5);

type Start = dyn Fn(Task) -> io::Result<Box<dyn Send>> + Send + Sync;

/// What the other process needs to know for [`crate::start_as_helper`].
#[derive(Clone)]
pub struct Task {
    /// For [`local::join`]. A secret of the two.
    pub invitation: String,
    pub role: Role,
    pub view_only: bool,
}

/// Starts the other process. It ends when what this returns is dropped.
#[derive(Clone)]
pub struct Helper(Arc<Start>);

impl Helper {
    pub fn new(start: impl Fn(Task) -> io::Result<Box<dyn Send>> + Send + Sync + 'static) -> Self {
        Self(Arc::new(start))
    }

    async fn start(&self, role: Role, view_only: bool) -> Option<(Box<dyn Send>, Connection)> {
        let (host, invitation) = local::Host::open().ok()?;
        let start = self.0.clone();
        let task = Task {
            invitation,
            role,
            view_only,
        };
        let process = spawn_blocking(move || start(task)).await.ok()?.ok()?;
        Some((process, host.guest().await.ok()?))
    }
}

impl std::fmt::Debug for Helper {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Helper")
    }
}

/// Runs until the connection ends.
pub async fn run(connection: Connection, role: Role, view_only: bool, helper: Helper) {
    let (_process, inner) = loop {
        if let Some(started) = helper.start(role, view_only).await {
            break started;
        }
        tokio::select! {
            () = sleep(RETRY_INTERVAL) => {}
            _ = connection.closed() => return,
        }
    };
    join(&connection, &inner).await;
    inner.close(0u32.into(), b"");
}

/// Makes one connection of two. Only the way to the other machine needs a pace.
async fn join(outer: &Connection, inner: &Connection) {
    let pace = Arc::new(Pace::new(outer.rtt(), Instant::now()));
    // All of them end when this is dropped.
    let mut streams = JoinSet::new();
    loop {
        let (outer_streams, inner_streams) = tokio::select! {
            streams = outer.accept_bi() => {
                let (Ok(outer), Ok(inner)) = (streams, inner.open_bi().await) else { return };
                (outer, inner)
            }
            streams = inner.accept_bi() => {
                let (Ok(inner), Ok(outer)) = (streams, outer.open_bi().await) else { return };
                (outer, inner)
            }
        };
        while streams.try_join_next().is_some() {}
        let paced = Some((outer.clone(), pace.clone()));
        streams.spawn(async move {
            let ((to_outer, from_outer), (to_inner, from_inner)) = (outer_streams, inner_streams);
            // Everything else on the outer connection goes first.
            let _ = to_outer.set_priority(-1);
            tokio::join!(
                pass(from_inner, to_outer, paced),
                pass(from_outer, to_inner, None),
            );
        });
    }
}

async fn pass(mut from: RecvStream, mut to: SendStream, pace: Option<(Connection, Arc<Pace>)>) {
    let mut buffer = vec![0; PIECE];
    let stopped = to.stopped();
    tokio::pin!(stopped);
    loop {
        let read = tokio::select! {
            read = from.read(&mut buffer) => read,
            // Whoever gets this wants no more of it.
            _ = &mut stopped => {
                let _ = from.stop(0u32.into());
                return;
            }
        };
        let count = match read {
            Ok(Some(count)) => count,
            Ok(None) => {
                let _ = to.finish();
                return;
            }
            // Half of the content must not look like all of it.
            Err(_) => {
                let _ = to.reset(1u32.into());
                return;
            }
        };
        if let Some((connection, pace)) = &pace {
            let (wait, window) = pace.book(count, connection.rtt(), Instant::now());
            connection.set_send_window(window);
            if !wait.is_zero() {
                sleep(wait).await;
            }
        }
        if to.write_all(&buffer[..count]).await.is_err() {
            let _ = from.stop(0u32.into());
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn pair() -> (Connection, Connection) {
        let (host, invitation) = local::Host::open().unwrap();
        let (a, b) = tokio::join!(host.guest(), local::join(&invitation));
        (a.unwrap(), b.unwrap())
    }

    #[tokio::test]
    async fn streams_go_through_whole_and_broken_ones_stay_broken() {
        let (viewer, outer) = pair().await;
        let helper = Helper::new(|task| {
            // It answers with what it hears, but never finishes an answer that begins with 1.
            tokio::runtime::Handle::current().spawn(async move {
                let inner = local::join(&task.invitation).await.unwrap();
                while let Ok((mut send, mut receive)) = inner.accept_bi().await {
                    let words = receive.read_to_end(1 << 20).await.unwrap();
                    send.write_all(&words).await.unwrap();
                    if words[0] == 1 {
                        let _ = send.reset(1u32.into());
                    }
                }
            });
            Ok(Box::new(()))
        });
        let bridge = tokio::spawn(run(outer, Role::Host, false, helper));
        for (first, works) in [(0, true), (1, false), (2, true)] {
            let words = vec![first; 200_000];
            let (mut send, mut receive) = viewer.open_bi().await.unwrap();
            send.write_all(&words).await.unwrap();
            send.finish().unwrap();
            let back = receive.read_to_end(1 << 20).await;
            assert_eq!(back.is_ok_and(|back| back == words), works);
        }
        viewer.close(0u32.into(), b"");
        bridge.await.unwrap();
    }
}
