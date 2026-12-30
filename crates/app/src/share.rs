//! Lets paired devices view this one, for the command line and the window alike.

use crate::deck::{Deck, Rights, User};
use net::{Device, DeviceId, Event};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;
use tokio::sync::mpsc::Receiver;
use tokio::task::JoinHandle;
use tokio::time::timeout;

/// Longer than a viewer that answers needs to say goodbye.
const GOODBYE: Duration = Duration::from_secs(3);

pub enum Notice {
    Paired(Device),
    PairingFailed(net::Error),
    /// Who, and the address it came from.
    Viewing(Device, String),
    Left(String, Option<host::HostError>),
}

struct Current {
    device: DeviceId,
    connection: net::Connection,
    replaced: Arc<Notify>,
    serving: JoinHandle<()>,
}

impl Current {
    /// Makes room for the next viewer.
    async fn end(mut self, next: DeviceId) {
        // Another device would come back at once, and the two would take turns without end. The
        // same device has only lost its connection.
        if next != self.device {
            self.replaced.notify_one();
            if timeout(GOODBYE, &mut self.serving).await.is_ok() {
                return;
            }
        }
        self.connection.close(0u32.into(), b"");
        let _ = self.serving.await;
    }
}

/// Runs until the node is gone. `options` is asked again for each viewer, and gives nothing if it may
/// not see this screen. `rights` is asked again and again while a phone uses its panel.
pub async fn run(
    events: &mut Receiver<Event>,
    options: impl Fn(DeviceId) -> Option<host::Options>,
    user: User,
    rights: impl Fn(DeviceId) -> Option<Rights> + Clone + Send + Sync + 'static,
    share_mouse: impl Fn(net::Mouse),
    tell: impl Fn(Notice) + Clone + Send + 'static,
) {
    let mut current: Option<Current> = None;
    let mut deck = Deck::default();
    while let Some(event) = events.recv().await {
        match event {
            Event::Paired(device) => tell(Notice::Paired(device)),
            Event::PairingFailed(error) => tell(Notice::PairingFailed(error)),
            Event::Mouse(link) => share_mouse(link),
            Event::Panel(panel) => deck.open(panel, user.clone(), rights.clone()),
            Event::Connected(session) => {
                let Some(options) = options(session.device.id) else {
                    let why = "you may not see the other device's screen";
                    tokio::spawn(host::refuse(session, why));
                    continue;
                };
                // One viewer at a time, and the newest wins.
                if let Some(current) = current.take() {
                    current.end(session.device.id).await;
                }
                let name = session.device.name.clone();
                let connection = session.connection.clone();
                let address = connection.remote_address().to_string();
                tell(Notice::Viewing(session.device.clone(), address));
                let tell = tell.clone();
                let device = session.device.id;
                let replaced = Arc::new(Notify::new());
                let serving = tokio::spawn({
                    let replaced = replaced.clone();
                    async move {
                        let result = host::serve(session, options, replaced).await;
                        tell(Notice::Left(name, result.err()));
                    }
                });
                current = Some(Current {
                    device,
                    connection,
                    replaced,
                    serving,
                });
            }
        }
    }
}
