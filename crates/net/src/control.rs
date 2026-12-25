//! Messages on a session's control stream.

use crate::{Error, Result};
use proto::wire::Control;
use quinn::{RecvStream, SendStream};

pub async fn send(stream: &mut SendStream, message: &Control) -> Result<()> {
    let bytes = message.encode();
    stream
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .await?;
    Ok(stream.write_all(&bytes).await?)
}

/// Not cancel-safe: a message that was half read is lost.
pub async fn receive(stream: &mut RecvStream) -> Result<Control> {
    let mut len = [0; 4];
    stream.read_exact(&mut len).await?;
    let len = u32::from_be_bytes(len) as usize;
    if len > Control::MAX_LEN {
        return Err(Error::Protocol);
    }
    let mut bytes = vec![0; len];
    stream.read_exact(&mut bytes).await?;
    Control::parse(&bytes).map_err(|_| Error::Protocol)
}
