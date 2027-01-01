//! This device on the network: one UDP port that both accepts and makes connections.

use crate::error::Close;
use crate::identity::Identity;
use crate::pairing::{self, Desk};
use crate::ticket::{self, Offer, Request, Scanned};
use crate::{Device, DeviceId, Error, Pin, Result, Store, cable, tls, wake};
use quinn::{Connection, Endpoint, Incoming, RecvStream, SendStream, VarInt};
use ring::rand::{SecureRandom, SystemRandom};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

/// The usual port, for connecting by address when discovery cannot reach.
pub const PORT: u16 = 48710;

const HANDSHAKE_LIMIT: Duration = Duration::from_secs(5);
const PAIRING_LIMIT: Duration = Duration::from_secs(10);
/// Connections that have not proven anything yet.
const MAX_STRANGERS: usize = 16;
/// The first byte each side sends on a session's control stream.
const READY: u8 = 1;
const REFUSED: u8 = 0;

/// Something another device did.
pub enum Event {
    Connected(Session),
    Panel(Panel),
    Mouse(Mouse),
    Paired(Device),
    PairingFailed(Error),
    /// A phone has scanned our [`Node::show_request`] and the code of this device.
    Handed(Offer),
}

/// An open connection to a paired device.
pub struct Session {
    pub device: Device,
    pub connection: Connection,
    pub control: (SendStream, RecvStream),
    /// Whether the other side understands typed text, and not only keys.
    pub text: bool,
    /// Whether the other side ignores messages that it does not know, so that new ones may be sent.
    pub more: bool,
}

/// An open connection to a paired device for its panel. What goes through is not our business here.
pub struct Panel {
    pub device: Device,
    pub connection: Connection,
    pub stream: (SendStream, RecvStream),
}

impl Panel {
    /// Tells the other side that there is none, at least now.
    pub fn refuse(self) {
        Close::NoPanel.close(&self.connection);
    }
}

/// An open connection to a paired computer that shares its mouse and keyboard with this one.
pub struct Mouse {
    pub device: Device,
    pub connection: Connection,
    pub stream: (SendStream, RecvStream),
}

impl Mouse {
    /// Tells the other side that this is not wanted, at least now.
    pub fn refuse(self) {
        Close::NoMouse.close(&self.connection);
    }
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
    /// The secret of the request being shown, if any.
    request: Mutex<Option<[u8; ticket::SECRET]>>,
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
        let endpoint = Endpoint::server(tls::server(&identity, tls::ALL)?, address)?;
        let node = Self(Arc::new(Inner {
            endpoint,
            id: identity.id(),
            identity,
            name: name.into(),
            store,
            desk: Desk::default(),
            request: Mutex::default(),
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

    /// Whether the last PIN can still be used.
    pub fn is_pairing(&self) -> bool {
        self.0.desk.is_open(Instant::now())
    }

    /// Withdraws the PIN.
    pub fn hide_pin(&self) {
        self.0.desk.close();
    }

    /// Where others can reach this device, for a QR code.
    fn own_sockets(&self) -> Result<Vec<SocketAddr>> {
        let at = self.address()?;
        let all = match at.ip().is_unspecified() {
            true => wake::own_addresses(),
            false => return Ok(vec![at]),
        };
        Ok(all.into_iter().map(|ip| (ip, at.port()).into()).collect())
    }

    /// The QR code that goes with a PIN of [`Node::show_pin`].
    pub fn offer(&self, pin: Pin) -> Result<Offer> {
        Ok(Offer {
            id: self.id(),
            pin,
            addresses: self.own_sockets()?,
        })
    }

    /// For a QR code that asks a phone for the offer of another device. It works once, until the next
    /// one or [`Node::hide_request`].
    pub fn show_request(&self) -> Result<Request> {
        let mut secret = [0; ticket::SECRET];
        SystemRandom::new()
            .fill(&mut secret)
            .map_err(|_| Error::Crypto("no random numbers".into()))?;
        *self.request() = Some(secret);
        Ok(Request {
            id: self.id(),
            secret,
            addresses: self.own_sockets()?,
        })
    }

    pub fn hide_request(&self) {
        *self.request() = None;
    }

    fn request(&self) -> std::sync::MutexGuard<'_, Option<[u8; ticket::SECRET]>> {
        let request = &self.0.request;
        request.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Gives `offer` to the device that shows `request`. That one then pairs by itself.
    pub async fn hand_over(&self, offer: &Offer, request: &Request) -> Result<()> {
        let node = &self.0;
        let connection = node
            .dial(&request.addresses, &[tls::HANDING], Some(request.id))
            .await?;
        let text = offer.text();
        let talk = async {
            let mut stream = connection.open_bi().await?;
            stream.0.write_all(&request.secret).await?;
            stream
                .0
                .write_all(&(text.len() as u16).to_be_bytes())
                .await?;
            stream.0.write_all(text.as_bytes()).await?;
            read_ready(&mut stream.1).await
        };
        let result = timeout(HANDSHAKE_LIMIT, talk)
            .await
            .unwrap_or(Err(Error::Unreachable));
        Close::Done.close(&connection);
        result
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
        let connection = node.dial(addresses, &[tls::PAIRING], expected).await?;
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
        let protocols = [
            tls::SESSION,
            tls::SESSION_WITHOUT_MORE,
            tls::SESSION_WITHOUT_TEXT,
        ];
        let connection = self.0.dial(addresses, &protocols, Some(id)).await?;
        let (text, more) = abilities(tls::protocol(&connection).as_deref());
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
            text,
            more,
        })
    }

    /// Opens the panel of a paired device. An older one refuses with [`Error::TooOld`].
    pub async fn panel(&self, addresses: &[SocketAddr], id: DeviceId) -> Result<Panel> {
        let (device, connection, stream) = self.open(addresses, id, tls::PANEL).await?;
        Ok(Panel {
            device,
            connection,
            stream,
        })
    }

    /// Shares the mouse and keyboard with a paired computer. An older one refuses with
    /// [`Error::TooOld`].
    pub async fn mouse(&self, addresses: &[SocketAddr], id: DeviceId) -> Result<Mouse> {
        let (device, connection, stream) = self.open(addresses, id, tls::MOUSE).await?;
        Ok(Mouse {
            device,
            connection,
            stream,
        })
    }

    /// Connects to a paired device for something with a single stream.
    async fn open(
        &self,
        addresses: &[SocketAddr],
        id: DeviceId,
        protocol: &[u8],
    ) -> Result<(Device, Connection, (SendStream, RecvStream))> {
        let device = self.0.store.find(id)?.ok_or(Error::NotPaired)?;
        let connection = self.0.dial(addresses, &[protocol], Some(id)).await?;
        let greet = async {
            let mut stream = connection.open_bi().await?;
            stream.0.write_all(&[READY]).await?;
            read_ready(&mut stream.1).await?;
            Ok(stream)
        };
        let stream = timeout(HANDSHAKE_LIMIT, greet)
            .await
            .unwrap_or(Err(Error::Unreachable))?;
        Ok((device, connection, stream))
    }

    /// Tells a paired device how to wake this one, and learns the same about it. If this works,
    /// the device is there. It does not disturb a session, and starts none.
    pub async fn greet(&self, addresses: &[SocketAddr], id: DeviceId) -> Result<()> {
        let node = &self.0;
        node.store.find(id)?.ok_or(Error::NotPaired)?;
        let connection = node.dial(addresses, &[tls::GREETING], Some(id)).await?;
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

    /// Asks a paired device that is awake to wake `sleeper`. A sleeping machine hears only its own
    /// network, so from elsewhere someone there has to call.
    pub async fn wake_through(
        &self,
        addresses: &[SocketAddr],
        helper: DeviceId,
        sleeper: DeviceId,
    ) -> Result<()> {
        let node = &self.0;
        node.store.find(helper)?.ok_or(Error::NotPaired)?;
        let connection = node.dial(addresses, &[tls::WAKING], Some(helper)).await?;
        let ask = async {
            let mut stream = connection.open_bi().await?;
            stream.0.write_all(sleeper.as_bytes()).await?;
            read_ready(&mut stream.1).await
        };
        let result = timeout(HANDSHAKE_LIMIT, ask)
            .await
            .unwrap_or(Err(Error::Unreachable));
        Close::Done.close(&connection);
        result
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
    /// Tries all addresses at once, except that cables go first, and keeps the first that answers.
    /// The losers are dropped before they say anything, so the other side ignores them.
    async fn dial(
        &self,
        addresses: &[SocketAddr],
        protocols: &[&[u8]],
        expected: Option<DeviceId>,
    ) -> Result<Connection> {
        let config = tls::client(&self.identity, protocols, expected)?;
        let mut dials = JoinSet::new();
        let (cables, others) = cable::sort(addresses);
        let head_start = if cables.is_empty() {
            Duration::ZERO
        } else {
            cable::HEAD_START
        };
        for (addresses, wait) in [(cables, Duration::ZERO), (others, head_start)] {
            for address in addresses {
                let (endpoint, config) = (self.endpoint.clone(), config.clone());
                dials.spawn(async move {
                    sleep(wait).await;
                    // One that cannot be used at all is the same as one that does not answer.
                    let connecting = endpoint
                        .connect_with(config, address, "tether")
                        .map_err(|_| Error::Unreachable)?;
                    let connection = timeout(HANDSHAKE_LIMIT, connecting).await;
                    Ok(connection.map_err(|_| Error::Unreachable)??)
                });
            }
        }
        let mut problem = Error::Unreachable;
        while let Some(result) = dials.join_next().await {
            match result {
                Ok(Ok(connection)) => return Ok(connection),
                Ok(Err(Error::Unreachable)) | Err(_) => {}
                Ok(Err(error)) => problem = error,
            }
        }
        Err(problem)
    }

    async fn welcome(&self, incoming: Incoming) -> Result<Option<Event>> {
        let connection = timeout(HANDSHAKE_LIMIT, incoming)
            .await
            .map_err(|_| Error::Unreachable)??;
        let protocol = tls::protocol(&connection);
        match protocol.as_deref() {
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
            Some(tls::SESSION | tls::SESSION_WITHOUT_MORE | tls::SESSION_WITHOUT_TEXT) => {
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
                let (text, more) = abilities(protocol.as_deref());
                Ok(Some(Event::Connected(Session {
                    device,
                    connection,
                    control,
                    text,
                    more,
                })))
            }
            Some(which @ (tls::PANEL | tls::MOUSE)) => {
                let is_panel = which == tls::PANEL;
                // Checked before a single stream is accepted.
                let Some(device) = self.store.find(tls::peer_id(&connection)?)? else {
                    Close::NotPaired.close(&connection);
                    return Ok(None);
                };
                let greet = async {
                    let mut stream = connection.accept_bi().await?;
                    // This one is all that a panel needs. With the mouse goes the clipboard.
                    if is_panel {
                        connection.set_max_concurrent_bi_streams(0u8.into());
                        connection.set_max_concurrent_uni_streams(0u8.into());
                    }
                    read_ready(&mut stream.1).await?;
                    stream.0.write_all(&[READY]).await?;
                    Ok::<_, Error>(stream)
                };
                let stream = timeout(HANDSHAKE_LIMIT, greet)
                    .await
                    .unwrap_or(Err(Error::Unreachable))?;
                Ok(Some(if is_panel {
                    Event::Panel(Panel {
                        device,
                        connection,
                        stream,
                    })
                } else {
                    Event::Mouse(Mouse {
                        device,
                        connection,
                        stream,
                    })
                }))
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
            Some(tls::WAKING) => {
                // Checked before a single stream is accepted.
                if self.store.find(tls::peer_id(&connection)?)?.is_none() {
                    Close::NotPaired.close(&connection);
                    return Ok(None);
                }
                let help = async {
                    let mut stream = connection.accept_bi().await?;
                    let mut id = [0; 32];
                    stream.1.read_exact(&mut id).await?;
                    let id = DeviceId::from_bytes(id);
                    // Only what we are paired with ourselves, and only as that device told us.
                    let known = self.store.find(id)?.and(self.store.sleeper(id));
                    let woken = match known {
                        Some(sleeper) => tokio::task::spawn_blocking(move || sleeper.wake())
                            .await
                            .is_ok_and(|result| result.is_ok()),
                        None => false,
                    };
                    let answer = if woken { READY } else { REFUSED };
                    stream.0.write_all(&[answer]).await?;
                    connection.closed().await;
                    Ok(None)
                };
                timeout(HANDSHAKE_LIMIT, help)
                    .await
                    .unwrap_or(Err(Error::Unreachable))
            }
            Some(tls::HANDING) => {
                let take = async {
                    let mut stream = connection.accept_bi().await?;
                    let mut secret = [0; ticket::SECRET];
                    stream.1.read_exact(&mut secret).await?;
                    let mut len = [0; 2];
                    stream.1.read_exact(&mut len).await?;
                    let mut text = vec![0; u16::from_be_bytes(len).into()];
                    if text.len() > ticket::MAX_LEN {
                        return Err(Error::Protocol);
                    }
                    stream.1.read_exact(&mut text).await?;
                    // Only who has seen our screen knows it, and it works once.
                    let is_ours = self.take_request(&secret);
                    let offer = match std::str::from_utf8(&text).map(Scanned::parse) {
                        Ok(Ok(Scanned::Offer(offer))) if is_ours => Some(offer),
                        _ => None,
                    };
                    let answer = if offer.is_some() { READY } else { REFUSED };
                    stream.0.write_all(&[answer]).await?;
                    connection.closed().await;
                    Ok(offer.map(Event::Handed))
                };
                timeout(HANDSHAKE_LIMIT, take)
                    .await
                    .unwrap_or(Err(Error::Unreachable))
            }
            _ => Err(Error::Protocol),
        }
    }

    fn take_request(&self, secret: &[u8; ticket::SECRET]) -> bool {
        let mut request = self.request.lock().unwrap_or_else(PoisonError::into_inner);
        // As numbers, so that the time it takes says nothing about how much is right.
        let secret = u128::from_be_bytes(*secret);
        request
            .take_if(|shown| u128::from_be_bytes(*shown) == secret)
            .is_some()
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

/// [`Session::text`] and [`Session::more`].
fn abilities(protocol: Option<&[u8]>) -> (bool, bool) {
    let more = protocol == Some(tls::SESSION);
    (more || protocol == Some(tls::SESSION_WITHOUT_MORE), more)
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
            .dial(&addresses, &[tls::SESSION], None)
            .await
            .unwrap();
        let mut control = connection.open_bi().await.unwrap();
        let _ = control.0.write_all(&[READY]).await;
        let error = read_ready(&mut control.1).await.unwrap_err();
        assert!(matches!(error, Error::NotPaired), "{error:?}");
        assert!(events.try_recv().is_err());
    }

    #[tokio::test]
    async fn a_panel_is_for_paired_devices_and_disturbs_no_session() {
        let (pc, mut events) = node("panel-pc");
        let (phone, _events) = node("panel-phone");
        let addresses = [pc.address().unwrap()];
        let device = |node: &Node| Device {
            id: node.id(),
            name: "other".into(),
        };
        phone.store().trust(device(&pc)).unwrap();
        let refused = phone.panel(&addresses, pc.id()).await;
        assert!(matches!(refused, Err(Error::NotPaired)));
        assert!(events.try_recv().is_err());

        pc.store().trust(device(&phone)).unwrap();
        let session = phone.connect(&addresses, pc.id()).await.unwrap();
        let _at_pc = events.recv().await;
        let mut panel = phone.panel(&addresses, pc.id()).await.unwrap();
        let Some(Event::Panel(mut same)) = events.recv().await else {
            panic!("no panel");
        };
        same.stream.0.write_all(b"hello").await.unwrap();
        let mut hello = [0; 5];
        panel.stream.1.read_exact(&mut hello).await.unwrap();
        assert_eq!(&hello, b"hello");
        assert!(session.connection.close_reason().is_none());
        same.refuse();
        let ended: Error = panel.connection.closed().await.into();
        assert!(matches!(ended, Error::NoPanel));
        // The same way in, but told apart.
        let mouse = phone.mouse(&addresses, pc.id()).await.unwrap();
        let Some(Event::Mouse(same)) = events.recv().await else {
            panic!("no mouse");
        };
        same.refuse();
        let ended: Error = mouse.connection.closed().await.into();
        assert!(matches!(ended, Error::NoMouse));
        // An older version refuses what it does not know.
        let node = &phone.0;
        let unknown = node.dial(&addresses, &[b"tether-other/1"], None).await;
        assert!(matches!(unknown, Err(Error::TooOld)), "{unknown:?}");
    }

    #[tokio::test]
    async fn text_is_allowed_unless_one_side_is_older() {
        let (pc, mut events) = node("text-pc");
        let (phone, _events) = node("text-phone");
        for (a, b) in [(&pc, &phone), (&phone, &pc)] {
            let device = Device {
                id: b.id(),
                name: "other".into(),
            };
            a.store().trust(device).unwrap();
        }
        let addresses = [pc.address().unwrap()];
        let session = phone.connect(&addresses, pc.id()).await.unwrap();
        assert!(session.text);
        let Some(Event::Connected(same)) = events.recv().await else {
            panic!("no session");
        };
        assert!(same.text && same.more);
        let old = phone
            .0
            .dial(&addresses, &[tls::SESSION_WITHOUT_TEXT], None)
            .await
            .unwrap();
        let mut control = old.open_bi().await.unwrap();
        control.0.write_all(&[READY]).await.unwrap();
        let Some(Event::Connected(session)) = events.recv().await else {
            panic!("no session");
        };
        assert!(!session.text && !session.more);
    }

    fn trust(who: &Node, whom: &Node) {
        let device = Device {
            id: whom.id(),
            name: "other".into(),
        };
        who.store().trust(device).unwrap();
    }

    #[tokio::test]
    async fn a_helper_wakes_only_its_own_devices_and_only_for_its_own_devices() {
        let (helper, _events) = node("help-laptop");
        let (phone, _events) = node("help-phone");
        let (pc, _events) = node("help-pc");
        let at = [helper.address().unwrap()];
        trust(&phone, &helper);
        let ask = || phone.wake_through(&at, helper.id(), pc.id());
        let result = ask().await;
        assert!(matches!(result, Err(Error::NotPaired)), "{result:?}");
        trust(&helper, &phone);
        assert!(ask().await.is_err(), "the helper does not know the PC");
        trust(&helper, &pc);
        assert!(ask().await.is_err(), "the PC never told how to wake it");
        helper
            .store()
            .learn(pc.id(), wake::example(), at[0])
            .unwrap();
        ask().await.unwrap();
        helper.store().remove(pc.id()).unwrap();
        assert!(ask().await.is_err());
    }

    /// The attacker accepts the victim's connection, opens its own to the PC, and passes every
    /// byte along while the user types the right PIN.
    #[tokio::test]
    async fn relaying_the_right_pin_fails() {
        let (pc, mut events) = node("relay-pc");
        let (laptop, _events) = node("relay-laptop");
        let (attacker, _events) = node("relay-attacker");
        let trap = Endpoint::server(
            tls::server(&attacker.0.identity, tls::ALL).unwrap(),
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
                    .dial(&pc_address, &[tls::PAIRING], None)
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
