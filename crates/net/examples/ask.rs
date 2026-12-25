//! Stands in for a phone: pairs with a PC, opens its panel, sends the requests given and prints
//! what comes back, with everything long cut short.
//!
//!     cargo run -p net --example ask -- FOLDER IP:PORT PIN SECONDS REQUEST...

use net::{Node, Store};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = std::env::args().skip(1);
    let mut next = || arguments.next().ok_or("see the first lines of this file");
    let (folder, address) = (next()?, next()?.parse()?);
    let (pin, seconds) = (next()?.parse()?, next()?.parse()?);
    let (node, _events) = Node::bind(([0, 0, 0, 0], 0).into(), "Test phone", Store::open(folder)?)?;
    let pc = match node.store().devices()?.pop() {
        Some(pc) => pc,
        None => node.pair(&[address], None, &pin).await?,
    };
    let mut panel = node.panel(&[address], pc.id).await?;
    for request in arguments {
        let length = (request.len() as u32).to_be_bytes();
        panel.stream.0.write_all(&length).await?;
        panel.stream.0.write_all(request.as_bytes()).await?;
    }
    let hear = async {
        loop {
            let mut length = [0; 4];
            panel.stream.1.read_exact(&mut length).await?;
            let mut bytes = vec![0; u32::from_be_bytes(length) as usize];
            panel.stream.1.read_exact(&mut bytes).await?;
            let text: String = String::from_utf8_lossy(&bytes).chars().take(400).collect();
            println!("{} bytes: {text}", bytes.len());
        }
    };
    let heard: Result<net::Result<()>, _> =
        tokio::time::timeout(Duration::from_secs(seconds), hear).await;
    if let Ok(Err(error)) = heard {
        println!("Ended: {error}");
    }
    node.shut_down().await;
    Ok(())
}
