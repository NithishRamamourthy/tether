//! The UDP path for video, sound and input, beside the control connection.
//!
//! Every packet is sealed with keys that only the two ends of the session's TLS connection can
//! derive, so nothing here needs to be trusted until it has been opened.

use crate::{Error, Result, Session};
use proto::packet::{Kind, MAX_DATAGRAM, Opened, Opener, Sealer, Secret};
use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// Room for a large keyframe, should this process be interrupted while one arrives.
const SOCKET_BUFFER: usize = 4 << 20;
/// A UDP send cannot be larger than this.
const MAX_BATCH: usize = 50 * MAX_DATAGRAM;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Host,
    Viewer,
}

/// The sending half. Any thread may use it.
pub struct MediaSender {
    socket: Arc<UdpSocket>,
    sealer: Mutex<(Sealer, Vec<u8>)>,
    peer: Arc<Mutex<Option<SocketAddr>>>,
    /// Windows cuts a large send into packets of [`MAX_DATAGRAM`] bytes.
    segments: bool,
}

/// Sealed packets that are waiting to be sent together, which is much cheaper than one by one.
#[derive(Default)]
pub struct Batch(Vec<u8>);

/// The receiving half, for one thread.
pub struct MediaReceiver {
    socket: Arc<UdpSocket>,
    opener: Opener,
    buffer: Vec<u8>,
    role: Role,
    peer: Arc<Mutex<Option<SocketAddr>>>,
}

/// Opens the path. The viewer passes the port that the host told it.
///
/// The host answers to wherever the newest authentic packet came from, so the viewer has to send
/// first. That also opens the viewer's firewall, and lets it move to another network.
pub fn open(
    session: &Session,
    role: Role,
    host_port: Option<u16>,
) -> Result<(MediaSender, MediaReceiver)> {
    let secret = |from_host: bool| {
        let mut bytes = [0; 32];
        let label: &[u8] = if from_host {
            b"tether media from host"
        } else {
            b"tether media from viewer"
        };
        session
            .connection
            .export_keying_material(&mut bytes, label, b"")
            .map_err(|_| Error::Crypto("no TLS exporter".into()))?;
        Ok::<_, Error>(Secret::new(&bytes))
    };
    let peer = host_port.map(|port| {
        let mut address = session.connection.remote_address();
        address.set_port(port);
        address
    });
    // On the loopback interface stay there, so that tests need no firewall permission.
    let local = match session.connection.remote_address().ip() {
        ip if ip.is_loopback() => Ipv4Addr::LOCALHOST,
        _ => Ipv4Addr::UNSPECIFIED,
    };
    let socket = UdpSocket::bind((local, 0))?;
    let segments = tune(&socket);
    let (socket, peer) = (Arc::new(socket), Arc::new(Mutex::new(peer)));
    let host = role == Role::Host;
    let sealer = Sealer::new(secret(host)?).map_err(crypto)?;
    Ok((
        MediaSender {
            socket: socket.clone(),
            sealer: Mutex::new((sealer, Vec::with_capacity(MAX_DATAGRAM))),
            peer: peer.clone(),
            segments,
        },
        MediaReceiver {
            socket,
            opener: Opener::new(secret(!host)?),
            buffer: vec![0; 2048],
            role,
            peer,
        },
    ))
}

/// Makes room in a socket for streaming.
pub fn make_room(socket: &UdpSocket) {
    tune(socket);
}

/// Makes room in the socket, and returns whether it cuts large sends into packets.
#[cfg(windows)]
fn tune(socket: &UdpSocket) -> bool {
    use std::os::windows::io::AsRawSocket;
    use windows::Win32::Networking::WinSock::{
        IPPROTO_UDP, SO_RCVBUF, SO_SNDBUF, SOCKET, SOL_SOCKET, UDP_SEND_MSG_SIZE, setsockopt,
    };
    let socket = SOCKET(socket.as_raw_socket() as usize);
    let set = |level, option, value: u32| {
        // SAFETY: the socket is open, and the option is a 32-bit integer passed as its bytes.
        unsafe { setsockopt(socket, level, option, Some(&value.to_ne_bytes())) == 0 }
    };
    // Only hints, so failure is harmless.
    set(SOL_SOCKET, SO_RCVBUF, SOCKET_BUFFER as u32);
    set(SOL_SOCKET, SO_SNDBUF, SOCKET_BUFFER as u32);
    set(IPPROTO_UDP.0, UDP_SEND_MSG_SIZE, MAX_DATAGRAM as u32)
}

/// Makes room in the socket. The system may allow less, which is harmless.
#[cfg(not(windows))]
fn tune(socket: &UdpSocket) -> bool {
    let socket = socket2::SockRef::from(socket);
    let _ = socket.set_recv_buffer_size(SOCKET_BUFFER);
    let _ = socket.set_send_buffer_size(SOCKET_BUFFER);
    false
}

fn crypto(error: proto::ProtoError) -> Error {
    Error::Crypto(error.to_string())
}

impl MediaSender {
    pub fn port(&self) -> Result<u16> {
        Ok(self.socket.local_addr()?.port())
    }

    /// Sends one packet. A network that is briefly gone looks like packet loss, not an error.
    pub fn send(&self, kind: Kind, payload: &[u8]) -> proto::Result<()> {
        let Some(peer) = *self.peer.lock().unwrap_or_else(PoisonError::into_inner) else {
            return Ok(());
        };
        let mut guard = self.sealer.lock().unwrap_or_else(PoisonError::into_inner);
        let (sealer, datagram) = &mut *guard;
        sealer.seal(kind, payload, datagram)?;
        let _ = self.socket.send_to(datagram, peer);
        Ok(())
    }

    /// Adds a packet to `batch`, and sends the batch if no other packet can join it.
    pub fn send_later(&self, kind: Kind, payload: &[u8], batch: &mut Batch) -> proto::Result<()> {
        {
            let mut guard = self.sealer.lock().unwrap_or_else(PoisonError::into_inner);
            let (sealer, datagram) = &mut *guard;
            sealer.seal(kind, payload, datagram)?;
            batch.0.extend(&*datagram);
        }
        // Only the last packet of a send may be shorter than the others.
        let full = batch.0.len() + MAX_DATAGRAM > MAX_BATCH;
        if !self.segments || full || !batch.0.len().is_multiple_of(MAX_DATAGRAM) {
            self.flush(batch);
        }
        Ok(())
    }

    pub fn flush(&self, batch: &mut Batch) {
        let peer = *self.peer.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(peer) = peer
            && !batch.0.is_empty()
        {
            let _ = self.socket.send_to(&batch.0, peer);
        }
        batch.0.clear();
    }
}

impl MediaReceiver {
    /// How long [`Self::receive`] may wait. Zero means not at all.
    ///
    /// Do not use a short timeout to poll: Windows can lose a packet that arrives just as the
    /// time runs out.
    pub fn set_timeout(&self, timeout: Duration) -> Result<()> {
        self.socket.set_nonblocking(timeout.is_zero())?;
        if !timeout.is_zero() {
            self.socket.set_read_timeout(Some(timeout))?;
        }
        Ok(())
    }

    /// Waits for one authentic packet. Returns `None` on a timeout, and for anything that is not
    /// from the other end.
    pub fn receive(&mut self) -> Result<Option<Opened<'_>>> {
        let (len, from) = match self.socket.recv_from(&mut self.buffer) {
            Ok(received) => received,
            // Windows reports an unreachable peer, or an oversized packet, on the next read.
            Err(e) => {
                return match e.kind() {
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::ConnectionReset => {
                        Ok(None)
                    }
                    // Elsewhere, an unreachable peer. It may only be restarting.
                    ErrorKind::ConnectionRefused => Ok(None),
                    // WSAEMSGSIZE and WSAENETRESET.
                    _ if matches!(e.raw_os_error(), Some(10040 | 10052)) => Ok(None),
                    _ => Err(e.into()),
                };
            }
        };
        let Ok(opened) = self.opener.open(&mut self.buffer[..len]) else {
            return Ok(None);
        };
        if self.role == Role::Host {
            let mut peer = self.peer.lock().unwrap_or_else(PoisonError::into_inner);
            *peer = Some(from);
        }
        Ok(Some(opened))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proto::packet::MAX_PAYLOAD;

    fn pair() -> (MediaSender, MediaReceiver) {
        let socket = || Arc::new(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap());
        let (a, b) = (socket(), socket());
        let to = b.local_addr().unwrap();
        let segments = tune(&a);
        assert!(segments);
        let sealer = Sealer::new(Secret::new(&[1; 32])).unwrap();
        let sender = MediaSender {
            socket: a,
            sealer: Mutex::new((sealer, Vec::new())),
            peer: Arc::new(Mutex::new(Some(to))),
            segments,
        };
        let receiver = MediaReceiver {
            socket: b,
            opener: Opener::new(Secret::new(&[1; 32])),
            buffer: vec![0; 2048],
            role: Role::Host,
            peer: Arc::default(),
        };
        receiver.set_timeout(Duration::from_secs(2)).unwrap();
        (sender, receiver)
    }

    #[test]
    fn a_batch_arrives_as_separate_packets() {
        let (sender, mut receiver) = pair();
        let mut batch = Batch::default();
        // Fewer than fill the default receive buffer.
        for n in 0..40u8 {
            let payload = vec![n; MAX_PAYLOAD];
            sender
                .send_later(Kind::Video, &payload, &mut batch)
                .unwrap();
        }
        // A shorter one ends the batch by itself.
        sender
            .send_later(Kind::Video, &[40; 7], &mut batch)
            .unwrap();
        assert!(batch.0.is_empty());
        for n in 0..=40u8 {
            let packet = receiver.receive().unwrap().expect("a packet is missing");
            assert_eq!((packet.sequence, packet.payload[0]), (n.into(), n));
        }
        // Strangers are ignored, and the peer is learned from authentic packets only.
        assert_eq!(
            *receiver.peer.lock().unwrap(),
            Some(sender.socket.local_addr().unwrap())
        );
        let stranger = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        stranger
            .send_to(&[1; 100], receiver.socket.local_addr().unwrap())
            .unwrap();
        assert!(receiver.receive().unwrap().is_none());
        assert_eq!(
            *receiver.peer.lock().unwrap(),
            Some(sender.socket.local_addr().unwrap())
        );
    }
}
