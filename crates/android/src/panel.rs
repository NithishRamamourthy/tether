//! The panel of a paired device. Kotlin understands what goes through; this keeps the connection.

use crate::app::{News, Reach};
use net::{DeviceId, Error, Node, Result};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use tokio::sync::mpsc::{Receiver, Sender, channel};
use tokio::task::JoinHandle;
use tokio::time::sleep;

/// The same limits as on the other side, in `crates/panel/src/message.rs`.
const MAX_REQUEST: usize = 4 << 10;
const MAX_UPDATE: usize = 1 << 20;
const RETRY: Duration = Duration::from_secs(3);
/// A connection that lasted this long was a good one, and worth another at once.
const GOOD: Duration = Duration::from_secs(5);
/// For what only a person can change.
const LONG_RETRY: Duration = Duration::from_secs(10);
/// Requests that may wait. More only come together while the connection hangs.
const WAITING: usize = 256;

pub struct Panel {
    pub id: DeviceId,
    requests: Sender<String>,
    task: JoinHandle<()>,
}

impl Panel {
    pub fn start(runtime: &Runtime, node: Node, reach: Reach, id: DeviceId, news: News) -> Self {
        let (requests, waiting) = channel(WAITING);
        let task = runtime.spawn(keep(node, reach, id, news, waiting));
        Self { id, requests, task }
    }

    pub fn send(&self, json: String) {
        if json.len() <= MAX_REQUEST {
            // While the connection hangs, old requests are no loss: the last state counts.
            let _ = self.requests.try_send(json);
        }
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        // The connection closes with it.
        self.task.abort();
    }
}

async fn keep(node: Node, reach: Reach, id: DeviceId, news: News, mut requests: Receiver<String>) {
    news.tell(&["panel-state", "connecting", ""]);
    let mut told = "connecting";
    let mut since = Instant::now();
    loop {
        let addresses = reach.addresses(id).await;
        let error = match node.panel(&addresses, id).await {
            Ok(panel) => {
                // What was asked of an earlier connection means nothing to this one.
                while requests.try_recv().is_ok() {}
                news.tell(&["panel-state", "connected", ""]);
                told = "connected";
                since = Instant::now();
                let error = serve(panel, &news, &mut requests).await;
                // A short break in the network needs no words of its own.
                error.err().unwrap_or(Error::Unreachable)
            }
            Err(error) => error,
        };
        let (word, wait) = match error {
            Error::TooOld => ("old", LONG_RETRY),
            Error::NoPanel => ("off", LONG_RETRY),
            Error::NotPaired => ("unpaired", LONG_RETRY),
            _ if told == "connected" => {
                news.tell(&["panel-state", "connecting", ""]);
                told = "connecting";
                if since.elapsed() < GOOD {
                    sleep(RETRY).await;
                }
                continue;
            }
            _ => ("gone", RETRY),
        };
        if told != word {
            news.tell(&["panel-state", word, &error.to_string()]);
            told = word;
        }
        sleep(wait).await;
    }
}

/// Dropping the panel closes its connection.
struct Closing(net::Connection);

impl Drop for Closing {
    fn drop(&mut self) {
        self.0.close(0u32.into(), b"");
    }
}

async fn serve(panel: net::Panel, news: &News, requests: &mut Receiver<String>) -> Result<()> {
    let _closing = Closing(panel.connection);
    let (mut to_pc, mut from_pc) = panel.stream;
    let ask = async {
        while let Some(json) = requests.recv().await {
            let mut bytes = (json.len() as u32).to_be_bytes().to_vec();
            bytes.extend(json.as_bytes());
            to_pc.write_all(&bytes).await?;
        }
        Ok(())
    };
    let hear = async {
        loop {
            let mut len = [0; 4];
            from_pc.read_exact(&mut len).await?;
            let len = u32::from_be_bytes(len) as usize;
            if len > MAX_UPDATE {
                return Err(Error::Protocol);
            }
            let mut bytes = vec![0; len];
            from_pc.read_exact(&mut bytes).await?;
            if let Ok(json) = String::from_utf8(bytes) {
                news.tell(&["panel", &json]);
            }
        }
    };
    tokio::select! {
        result = ask => result,
        result = hear => result,
    }
}
