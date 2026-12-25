//! This device on the network: one UDP port that both accepts and makes connections.

use crate::error::Close;
use crate::identity::Identity;
use crate::pairing::{self, Desk};
use crate::{Device, DeviceId, Error, Pin, Result, Store, tls, wake};
use quinn::{Connection, Endpoint, Incoming, RecvStream, SendStream, VarInt};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinSet;
use tokio::time::timeout;

/// The usual port, for connecting by address when discovery cannot reach.
pub const PORT: u16 = 48710;

const HANDSHAKE_LIMIT: Duration = Duration::from_secs(5);
const PAIRING_LIMIT: Duration = Duration::from_secs(10);
/// Connections that have not proven anything yet.
const MAX_STRANGERS: usize = 16;
/// The first byte each side sends on a session's control stream.
const READY: u8 = 1;

/// Something another device did.
pub enum Event {
    Connected(Session),
    Paired(Device),
    PairingFailed(Error),
}

/// An open connection to a paired device.
pub struct Session {
    pub device: Device,
    pub connection: Connection,
    pub control: (SendStream, RecvStream),
}

#[derive(Clone)]
pub struct Node(Arc<Inner>);

struct Inner {
    endpoint: Endpoint,
    identity: Identity,
    id: DeviceId,
    name: String,
    store: Store,
    desk: Desk,
}

impl Node {
    /// Starts listening. Must be called inside a Tokio runtime.
    pub fn bind(
        address: SocketAddr,
        name: &str,
        store: Store,
    ) -> Result<(Self, mpsc::Receiver<Event>)> {
        let identity = store.identity()?;
        // Report a damaged list now, instead of silently refusing everyone later.
        store.devices()?;
        let endpoint = Endpoint::server(tls::server(&identity)?, address)?;
        let node = Self(Arc::new(Inner {
            endpoint,
            id: identity.id(),
            identity,
            name: name.into(),
            store,
            desk: Desk::default(),
        }));
        let (sender, events) = mpsc::channel(16);
        tokio::spawn(listen(node.0.clone(), sender));
        Ok((node, events))
    }

    pub fn id(&self) -> DeviceId {
        self.0.id
    }

    pub fn address(&self) -> Result<SocketAddr> {
        Ok(self.0.endpoint.local_addr()?)
    }

    pub fn store(&self) -> &Store {
        &self.0.store
    }

    /// Returns a PIN to show. It works once, for two minutes and at most three attempts.
    pub fn show_pin(&self) -> Result<Pin> {
        self.0.desk.open(Instant::now())
    }

    /// Withdraws the PIN.
    pub fn hide_pin(&self) {
        self.0.desk.close();
    }

    /// Pairs with the device showing `pin`. Afterwards each trusts the other.
    ///
    /// `expected` is the id from discovery. It is not needed for safety, which rests on the PIN.
    pub async fn pair(
        &self,
        addresses: &[SocketAddr],
        expected: Option<DeviceId>,
        pin: &Pin,
    ) -> Result<Device> {
        let node = &self.0;
        let connection = node.dial(addresses, tls::PAIRING, expected).await?;
        let joined = pairing::join(&connection, node.id, &node.name, pin, &node.store);
        let result = timeout(PAIRING_LIMIT, joined)
            .await
            .unwrap_or(Err(Error::Unreachable));
        if let Err(error) = &result {
            reason(error).close(&connection);
        }
        result
    }

    /// Opens a session with a paired device.
    pub async fn connect(&self, addresses: &[SocketAddr], id: DeviceId) -> Result<Session> {
        let device = self.0.store.find(id)?.ok_or(Error::NotPaired)?;
        let connection = self.0.dial(addresses, tls::SESSION, Some(id)).await?;
        let greet = async {
            let mut control = connection.open_bi().await?;
            control.0.write_all(&[READY]).await?;
            read_ready(&mut control.1).await?;
            Ok(control)
        };
        let control = timeout(HANDSHAKE_LIMIT, greet)
            .await
            .unwrap_or(Err(Error::Unreachable))?;
        Ok(Session {
            device,
            connection,
            control,
        })
    }

    /// Tells a paired device how to wake this one, and learns the same about it. If this works,
    /// the device is there. It does not disturb a session, and starts none.
    pub async fn greet(&self, addresses: &[SocketAddr], id: DeviceId) -> Result<()> {
        let node = &self.0;
        node.store.find(id)?.ok_or(Error::NotPaired)?;
        let connection = node.dial(addresses, tls::GREETING, Some(id)).await?;
        let talk = async {
            let mut stream = connection.open_bi().await?;
            wake::send(&mut stream.0, &wake::own_adapters()).await?;
            wake::receive(&mut stream.1).await
        };
        let theirs = timeout(HANDSHAKE_LIMIT, talk)
            .await
            .unwrap_or(Err(Error::Unreachable))?;
        Close::Done.close(&connection);
        node.store.learn(id, theirs, connection.remote_address())
    }

    /// Closes every connection and waits until the other sides have been told.
    pub async fn shut_down(&self) {
        self.0
            .endpoint
            .close(VarInt::from_u32(Close::Done as u32), b"");
        self.0.endpoint.wait_idle().await;
    }
}

impl Inner {
    /// Tries all addresses at once and keeps the first that answers. The losers are dropped
    /// before they say anything, so the other side ignores them.
    async fn dial(
        &self,
        addresses: &[SocketAddr],
        protocol: &[u8],
        expected: Option<DeviceId>,
    ) -> Result<Connection> {
        let config = tls::client(&self.identity, protocol, expected)?;
        let mut dials = JoinSet::new();
        for &address in addresses {
            // An address that cannot be used at all is the same as one that does not answer.
            if let Ok(connecting) = self
                .endpoint
                .connect_with(config.clone(), address, "tether")
            {
                dials.spawn(timeout(HANDSHAKE_LIMIT, connecting));
            }
        }
        let mut problem = Error::Unreachable;
        while let Some(result) = dials.join_next().await {
            match result {
                Ok(Ok(Ok(connection))) => return Ok(connection),
                Ok(Ok(Err(error))) => problem = error.into(),
                _ => {}
            }
        }
        Err(problem)
    }

    async fn welcome(&self, incoming: Incoming) -> Result<Option<Event>> {
        let connection = timeout(HANDSHAKE_LIMIT, incoming)
            .await
            .map_err(|_| Error::Unreachable)??;
        match tls::protocol(&connection).as_deref() {
            Some(tls::PAIRING) => {
                // The other side dials all our addresses and drops the connections it does not
                // need. Those are no attempts, and must not take the PIN off the screen.
                let Ok(Ok(streams)) = timeout(HANDSHAKE_LIMIT, connection.accept_bi()).await else {
                    return Ok(None);
                };
                let work = pairing::host(
                    &connection,
                    streams,
                    self.id,
                    &self.name,
                    &self.desk,
                    &self.store,
                );
                let result = timeout(PAIRING_LIMIT, work)
                    .await
                    .unwrap_or(Err(Error::Unreachable));
                Ok(Some(match result {
                    Ok(device) => Event::Paired(device),
                    Err(error) => {
                        reason(&error).close(&connection);
                        Event::PairingFailed(error)
                    }
                }))
            }
            Some(tls::SESSION) => {
                // Checked before a single stream is accepted.
                let Some(device) = self.store.find(tls::peer_id(&connection)?)? else {
                    Close::NotPaired.close(&connection);
                    return Ok(None);
                };
                let greet = async {
                    let mut control = connection.accept_bi().await?;
                    read_ready(&mut control.1).await?;
                    control.0.write_all(&[READY]).await?;
                    Ok::<_, Error>(control)
                };
                let control = timeout(HANDSHAKE_LIMIT, greet)
                    .await
                    .unwrap_or(Err(Error::Unreachable))?;
                Ok(Some(Event::Connected(Session {
                    device,
                    connection,
                    control,
                })))
            }
            Some(tls::GREETING) => {
                // Checked before a single stream is accepted.
                let id = tls::peer_id(&connection)?;
                if self.store.find(id)?.is_none() {
                    Close::NotPaired.close(&connection);
                    return Ok(None);
                }
                let talk = async {
                    let mut stream = connection.accept_bi().await?;
                    let theirs = wake::receive(&mut stream.1).await?;
                    wake::send(&mut stream.0, &wake::own_adapters()).await?;
                    self.store.learn(id, theirs, connection.remote_address())?;
                    // The other side closes once it has the answer.
                    connection.closed().await;
                    Ok(None)
                };
                timeout(HANDSHAKE_LIMIT, talk)
                    .await
                    .unwrap_or(Err(Error::Unreachable))
            }
            _ => Err(Error::Protocol),
        }
    }
}

async fn read_ready(stream: &mut RecvStream) -> Result<()> {
    let mut byte = [0];
    stream.read_exact(&mut byte).await?;
    if byte == [READY] {
        Ok(())
    } else {
        Err(Error::Protocol)
    }
}

fn reason(error: &Error) -> Close {
    match error {
        Error::WrongPin => Close::WrongPin,
        Error::NotPairing => Close::NotPairing,
        _ => Close::Failed,
    }
}

/// Each newcomer gets its own task, so a slow or hostile one delays nobody.
async fn listen(node: Arc<Inner>, events: mpsc::Sender<Event>) {
    let strangers = Arc::new(Semaphore::new(MAX_STRANGERS));
    while let Some(incoming) = node.endpoint.accept().await {
        let Ok(place) = strangers.clone().try_acquire_owned() else {
            incoming.refuse();
            continue;
        };
        let (node, events) = (node.clone(), events.clone());
        tokio::spawn(async move {
            // Failed handshakes are the newcomer's problem and need no event.
            if let Ok(Some(event)) = node.welcome(incoming).await {
                drop(place);
                let _ = events.send(event).await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str) -> (Node, mpsc::Receiver<Event>) {
        let folder =
            std::env::temp_dir().join(format!("tether-node-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let local = SocketAddr::from(([127, 0, 0, 1], 0));
        Node::bind(local, name, Store::open(folder).unwrap()).unwrap()
    }

    /// Software without our own checks, which was never paired, tries to open a session.
    #[tokio::test]
    async fn a_stranger_is_cut_off_before_any_stream() {
        let (pc, mut events) = node("cut-pc");
        let (stranger, _events) = node("cut-stranger");
        let addresses = [pc.address().unwrap()];
        let connection = stranger
            .0
            .dial(&addresses, tls::SESSION, None)
            .await
            .unwrap();
        let mut control = connection.open_bi().await.unwrap();
        let _ = control.0.write_all(&[READY]).await;
        let error = read_ready(&mut control.1).await.unwrap_err();
        assert!(matches!(error, Error::NotPaired), "{error:?}");
        assert!(events.try_recv().is_err());
    }

    /// The attacker accepts the victim's connection, opens its own to the PC, and passes every
    /// byte along while the user types the right PIN.
    #[tokio::test]
    async fn relaying_the_right_pin_fails() {
        let (pc, mut events) = node("relay-pc");
        let (laptop, _events) = node("relay-laptop");
        let (attacker, _events) = node("relay-attacker");
        let trap = Endpoint::server(
            tls::server(&attacker.0.identity).unwrap(),
            SocketAddr::from(([127, 0, 0, 1], 0)),
        )
        .unwrap();
        let trap_address = trap.local_addr().unwrap();
        let pc_address = [pc.address().unwrap()];
        let relay = tokio::spawn({
            let attacker = attacker.clone();
            async move {
                let victim = trap.accept().await.unwrap().await.unwrap();
                let target = attacker
                    .0
                    .dial(&pc_address, tls::PAIRING, None)
                    .await
                    .unwrap();
                let (mut to_victim, mut from_victim) = victim.accept_bi().await.unwrap();
                let (mut to_target, mut from_target) = target.open_bi().await.unwrap();
                let forward = async {
                    while let Ok(Some(chunk)) = from_victim.read_chunk(1024, true).await {
                        to_target.write_all(&chunk.bytes).await.unwrap();
                    }
                };
                let back = async {
                    while let Ok(Some(chunk)) = from_target.read_chunk(1024, true).await {
                        to_victim.write_all(&chunk.bytes).await.unwrap();
                    }
                    victim.close(3u32.into(), b"");
                };
                tokio::join!(forward, back);
            }
        });

        let pin = pc.show_pin().unwrap();
        let result = laptop.pair(&[trap_address], None, &pin).await;
        assert!(matches!(result, Err(Error::WrongPin)), "{result:?}");
        let event = timeout(PAIRING_LIMIT, events.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(event, Event::PairingFailed(Error::WrongPin)));
        for node in [&pc, &laptop] {
            assert!(node.store().devices().unwrap().is_empty());
        }
        relay.await.unwrap();
    }
}
