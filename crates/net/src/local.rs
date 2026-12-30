//! A connection between two programs on this machine. A process with all rights leaves part of a
//! session's work to one with the rights of a normal user this way.

use crate::identity::Identity;
use crate::{Connection, DeviceId, Error, Result, tls};
use quinn::Endpoint;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;
use tokio::time::timeout;

const LIMIT: Duration = Duration::from_secs(10);

/// Waits for the one program that got the invitation.
pub struct Host {
    endpoint: Endpoint,
    guest: DeviceId,
}

impl Host {
    /// The invitation is one line. Whoever has it can come, so pass it on where nobody else can
    /// read it.
    pub fn open() -> Result<(Self, String)> {
        let (own, guest) = (Identity::generate()?, Identity::generate()?);
        let config = tls::server(&own, &[tls::LOCAL])?;
        let endpoint = Endpoint::server(config, (Ipv4Addr::LOCALHOST, 0).into())?;
        let port = endpoint.local_addr()?.port();
        let bytes = guest.to_bytes();
        let key: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let host = Self {
            endpoint,
            guest: guest.id(),
        };
        Ok((host, format!("{port} {} {key}", own.id())))
    }

    pub async fn guest(self) -> Result<Connection> {
        let wait = async {
            while let Some(incoming) = self.endpoint.accept().await {
                // Any program on this machine can knock.
                if let Ok(connection) = incoming.await
                    && tls::peer_id(&connection).is_ok_and(|id| id == self.guest)
                {
                    return Ok(connection);
                }
            }
            Err(Error::Unreachable)
        };
        timeout(LIMIT, wait).await.map_err(|_| Error::Unreachable)?
    }
}

pub async fn join(invitation: &str) -> Result<Connection> {
    let mut words = invitation.split_whitespace();
    let mut next = || words.next().ok_or(Error::Protocol);
    let port: u16 = next()?.parse().map_err(|_| Error::Protocol)?;
    let host: DeviceId = next()?.parse()?;
    let key = next()?.as_bytes();
    let digit = |byte: u8| char::from(byte).to_digit(16).map(|digit| digit as u8);
    let bytes: Option<Vec<u8>> = key
        .chunks(2)
        .map(|pair| match pair {
            &[a, b] => Some(digit(a)? * 16 + digit(b)?),
            _ => None,
        })
        .collect();
    let own = bytes.as_deref().and_then(Identity::from_bytes);
    let config = tls::client(&own.ok_or(Error::Protocol)?, &[tls::LOCAL], Some(host))?;
    let endpoint = Endpoint::client((Ipv4Addr::LOCALHOST, 0).into())?;
    let at = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let connecting = endpoint
        .connect_with(config, at, "tether")
        .map_err(|_| Error::Unreachable)?;
    Ok(timeout(LIMIT, connecting)
        .await
        .map_err(|_| Error::Unreachable)??)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_the_one_with_the_invitation_gets_in() {
        let (host, invitation) = Host::open().unwrap();
        let (_other, forged) = Host::open().unwrap();
        // The right place, but another key.
        let mut words: Vec<_> = invitation.split(' ').collect();
        words[2] = forged.split(' ').next_back().unwrap();
        let stranger = words.join(" ");
        let guest = tokio::spawn(host.guest());
        let stranger = join(&stranger).await;
        let friend = join(&invitation).await.unwrap();
        let guest = guest.await.unwrap().unwrap();
        let (mut send, _receive) = friend.open_bi().await.unwrap();
        send.write_all(b"hello").await.unwrap();
        let (_send, mut receive) = guest.accept_bi().await.unwrap();
        let mut words = [0; 5];
        receive.read_exact(&mut words).await.unwrap();
        assert_eq!(&words, b"hello");
        if let Ok(stranger) = stranger {
            stranger.closed().await;
        }
        for bad in ["", "1", "1 2 3", "70000 a b"] {
            assert!(join(bad).await.is_err(), "{bad}");
        }
    }
}
