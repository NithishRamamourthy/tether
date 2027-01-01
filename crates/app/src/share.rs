//! Lets paired devices view this one, for the command line and the window alike.

use crate::deck::{Deck, Rights, User};
use net::ticket::Offer;
use net::{Device, DeviceId, Event};
use std::collections::HashMap;
use tokio::sync::mpsc::Receiver;
use tokio::task::JoinHandle;

/// Encoders and gamepads end there.
const MAX_VIEWERS: usize = 4;

pub enum Notice {
    Paired(Device),
    PairingFailed(net::Error),
    /// A phone has scanned the code of a device that lets us pair with it.
    Handed(Offer),
    /// Who, and the address it came from.
    Viewing(Device, String),
    Left(Device, Option<host::HostError>),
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
    let mut viewers: HashMap<DeviceId, (net::Connection, JoinHandle<()>)> = HashMap::new();
    let mut deck = Deck::default();
    while let Some(event) = events.recv().await {
        match event {
            Event::Paired(device) => tell(Notice::Paired(device)),
            Event::PairingFailed(error) => tell(Notice::PairingFailed(error)),
            Event::Handed(offer) => tell(Notice::Handed(offer)),
            Event::Mouse(link) => share_mouse(link),
            Event::Panel(panel) => deck.open(panel, user.clone(), rights.clone()),
            Event::Connected(session) => {
                let device = session.device.clone();
                // The same device is back after its connection broke.
                if let Some((connection, serving)) = viewers.remove(&device.id) {
                    connection.close(0u32.into(), b"");
                    let _ = serving.await;
                }
                viewers.retain(|_, (_, serving)| !serving.is_finished());
                if viewers.len() >= MAX_VIEWERS {
                    let why = "four devices use the other device already";
                    tokio::spawn(host::refuse(session, why));
                    continue;
                }
                let Some(options) = options(device.id) else {
                    let why = "you may not see the other device's screen";
                    tokio::spawn(host::refuse(session, why));
                    continue;
                };
                let connection = session.connection.clone();
                let address = connection.remote_address().to_string();
                tell(Notice::Viewing(device.clone(), address));
                let tell = tell.clone();
                let id = device.id;
                let serving = tokio::spawn(async move {
                    let result = host::serve(session, options).await;
                    tell(Notice::Left(device, result.err()));
                });
                viewers.insert(id, (connection, serving));
            }
        }
    }
}
