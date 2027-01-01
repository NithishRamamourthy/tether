//! What QR codes say. They replace typing, and nothing else: pairing is the same as with a typed PIN.
//!
//! - A PC that shows a PIN also shows an [`Offer`]. Whoever scans it knows the PIN, the address and
//!   exactly which device to expect.
//! - A device without a camera, such as a TV, shows a [`Request`]. A phone that has scanned both codes
//!   hands the PC's offer over, and the TV then pairs by itself. The phone gets nothing out of it.
//!
//! The texts use only digits, capitals and a few signs, which makes the codes smaller.

use crate::{DeviceId, Error, Pin, Result};
use std::net::SocketAddr;

const OFFER: &str = "TETHER:1";
const REQUEST: &str = "TETHER:2";
const MAX_ADDRESSES: usize = 4;
pub(crate) const SECRET: usize = 16;
/// Longer than any offer.
pub(crate) const MAX_LEN: usize = 300;

/// On a device that lets one other device pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub id: DeviceId,
    pub pin: Pin,
    pub addresses: Vec<SocketAddr>,
}

/// On a device that waits for an offer.
#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    pub id: DeviceId,
    /// Shows that an offer comes from someone who has seen this code.
    pub(crate) secret: [u8; SECRET],
    pub addresses: Vec<SocketAddr>,
}

/// What was scanned.
#[derive(Clone, PartialEq, Eq)]
pub enum Scanned {
    Offer(Offer),
    Request(Request),
}

fn write(kind: &str, id: DeviceId, secret: &str, addresses: &[SocketAddr]) -> String {
    let mut text = format!("{kind}/{id}/{secret}");
    for address in addresses.iter().take(MAX_ADDRESSES) {
        text += &format!("/{address}");
    }
    text.to_uppercase()
}

impl Offer {
    pub fn text(&self) -> String {
        write(OFFER, self.id, &self.pin.to_string(), &self.addresses)
    }
}

impl Request {
    pub fn text(&self) -> String {
        let secret: String = self.secret.iter().map(|b| format!("{b:02x}")).collect();
        write(REQUEST, self.id, &secret, &self.addresses)
    }
}

impl Scanned {
    /// The text may be anything that is printed anywhere.
    pub fn parse(text: &str) -> Result<Self> {
        if text.len() > MAX_LEN || !text.is_ascii() {
            return Err(Error::NoTicket);
        }
        let mut parts = text.split('/');
        let mut next = || parts.next().ok_or(Error::NoTicket);
        let (kind, id, secret) = (next()?, next()?, next()?);
        let id = id.parse().map_err(|_| Error::NoTicket)?;
        let addresses = parts
            .map(|part| part.parse().map_err(|_| Error::NoTicket))
            .collect::<Result<Vec<_>>>()?;
        if addresses.is_empty() || addresses.len() > MAX_ADDRESSES {
            return Err(Error::NoTicket);
        }
        match kind {
            OFFER => Ok(Self::Offer(Offer {
                id,
                pin: secret.parse().map_err(|_| Error::NoTicket)?,
                addresses,
            })),
            REQUEST => {
                let number = u128::from_str_radix(secret, 16).map_err(|_| Error::NoTicket)?;
                if secret.len() != SECRET * 2 {
                    return Err(Error::NoTicket);
                }
                Ok(Self::Request(Request {
                    id,
                    secret: number.to_be_bytes(),
                    addresses,
                }))
            }
            _ => Err(Error::NoTicket),
        }
    }
}

/// A QR code: how many squares each side has, and which are dark, row by row. The caller leaves a
/// light border around it.
pub fn code(text: &str) -> Option<(usize, Vec<bool>)> {
    let code = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium).ok()?;
    let side = code.size();
    let all = (0..side).flat_map(|y| (0..side).map(move |x| (x, y)));
    Some((
        side as usize,
        all.map(|(x, y)| code.get_module(x, y)).collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn id() -> DeviceId {
        "0123456789abcdef".repeat(4).parse().unwrap()
    }

    fn addresses(count: u8) -> Vec<SocketAddr> {
        (0..count)
            .map(|n| ([192, 168, 1, n], 48710).into())
            .collect()
    }

    #[test]
    fn both_kinds_survive_being_written_and_read() {
        let offer = Offer {
            id: id(),
            pin: "012345".parse().unwrap(),
            addresses: addresses(2),
        };
        let text = offer.text();
        assert_eq!(
            text,
            format!(
                "TETHER:1/{}/012345/192.168.1.0:48710/192.168.1.1:48710",
                "0123456789ABCDEF".repeat(4)
            )
        );
        assert!(Scanned::parse(&text).unwrap() == Scanned::Offer(offer));
        let request = Request {
            id: id(),
            secret: [7; SECRET],
            // More than fit.
            addresses: addresses(9),
        };
        let Scanned::Request(read) = Scanned::parse(&request.text()).unwrap() else {
            panic!("another kind");
        };
        assert_eq!(read.secret, request.secret);
        assert_eq!(read.addresses, addresses(4));
    }

    #[test]
    fn other_codes_are_refused() {
        let hex = "0".repeat(64);
        for text in [
            "",
            "https://example.com/a/b/c",
            "TETHER:1",
            &format!("TETHER:1/{hex}/123456"),
            &format!("TETHER:1/{hex}/12345/1.2.3.4:5"),
            &format!("TETHER:3/{hex}/123456/1.2.3.4:5"),
            &format!("TETHER:2/{hex}/+{}/1.2.3.4:5", "0".repeat(30)),
            &format!("TETHER:1/{hex}/123456/evil.example:5"),
            &format!("TETHER:1/{hex}/123456{}", "/1.2.3.4:5".repeat(5)),
        ] {
            assert!(Scanned::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn a_code_has_its_three_corners() {
        let (side, dark) = code("TETHER:1/").unwrap();
        assert_eq!(dark.len(), side * side);
        for corner in [0, side - 7, side * (side - 7)] {
            let row: Vec<_> = dark[corner + side..corner + side + 7].to_vec();
            assert_eq!(row, [true, false, false, false, false, false, true]);
        }
    }

    /// The phone's tests read that file with the phone's own reader.
    #[test]
    fn the_phone_is_tested_with_our_codes() {
        let offer = Offer {
            id: id(),
            pin: "012345".parse().unwrap(),
            addresses: addresses(4),
        };
        let (side, dark) = code(&offer.text()).unwrap();
        let rows = dark.chunks(side).map(|row| {
            let signs = row.iter().map(|&dark| if dark { '#' } else { '.' });
            signs.collect::<String>()
        });
        let text = offer.text() + "\n" + &rows.collect::<Vec<_>>().join("\n") + "\n";
        let file = include_str!("../../../android/app/src/test/resources/code.txt");
        assert_eq!(file.replace('\r', ""), text);
    }

    proptest! {
        #[test]
        fn any_text_can_be_read(text in ".{0,320}") {
            let _ = Scanned::parse(&text);
        }
    }
}
