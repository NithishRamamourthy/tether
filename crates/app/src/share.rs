//! Lets paired devices view this one, for the command line and the window alike.

use crate::deck::{Deck, Rights, User};
use net::{Device, DeviceId, Event};
use tokio::sync::mpsc::Receiver;
use tokio::task::JoinHandle;

pub enum Notice {
    Paired(Device),
    PairingFailed(net::Error),
    /// Who, and the address it came from.
    Viewing(Device, String),
    Left(String, Option<host::HostError>),
}

/// Runs until the node is gone. `options` is asked again for each viewer, and `rights` while a
/// phone uses its panel.
pub async fn run(
    events: &mut Receiver<Event>,
    options: impl Fn() -> host::Options,
    user: User,
    rights: impl Fn(DeviceId) -> Option<Rights> + Clone + Send + Sync + 'static,
    share_mouse: impl Fn(net::Mouse),
    tell: impl Fn(Notice) + Clone + Send + 'static,
) {
    let mut current: Option<(net::Connection, JoinHandle<()>)> = None;
    let mut deck = Deck::default();
    while let Some(event) = events.recv().await {
        match event {
            Event::Paired(device) => tell(Notice::Paired(device)),
            Event::PairingFailed(error) => tell(Notice::PairingFailed(error)),
            Event::Mouse(link) => share_mouse(link),
            Event::Panel(panel) => deck.open(panel, user.clone(), rights.clone()),
            Event::Connected(session) => {
                // One viewer at a time, and the newest wins: it is usually the same device,
                // back after its connection broke.
                if let Some((connection, serving)) = current.take() {
                    connection.close(0u32.into(), b"");
                    let _ = serving.await;
                }
                let name = session.device.name.clone();
                let connection = session.connection.clone();
                let address = connection.remote_address().to_string();
                tell(Notice::Viewing(session.device.clone(), address));
                let (options, tell) = (options(), tell.clone());
                let serving = tokio::spawn(async move {
                    let result = host::serve(session, options).await;
                    tell(Notice::Left(name, result.err()));
                });
                current = Some((connection, serving));
            }
        }
    }
}
