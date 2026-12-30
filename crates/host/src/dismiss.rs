//! Lets the person at this machine end sessions.

use net::DeviceId;
use tokio::sync::broadcast::{Receiver, Sender, error::RecvError};

/// Pass the same one to every session.
#[derive(Clone, Debug)]
pub struct Dismiss(Sender<Option<DeviceId>>);

impl Default for Dismiss {
    fn default() -> Self {
        Self(Sender::new(16))
    }
}

impl Dismiss {
    /// Ends the session of one device, or all of them.
    pub fn ask(&self, device: Option<DeviceId>) {
        // Without any session, nobody listens.
        let _ = self.0.send(device);
    }

    pub(crate) fn listen(&self) -> Receiver<Option<DeviceId>> {
        self.0.subscribe()
    }
}

/// Returns when `own` is meant.
pub(crate) async fn wait(asked: &mut Receiver<Option<DeviceId>>, own: DeviceId) {
    loop {
        match asked.recv().await {
            Ok(Some(id)) if id != own => {}
            // Who asks that often wants everyone gone.
            Ok(_) | Err(RecvError::Lagged(_)) => return,
            Err(RecvError::Closed) => std::future::pending().await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn one_or_all() {
        let [a, b] = ['a', 'b'].map(|d| d.to_string().repeat(64).parse::<DeviceId>().unwrap());
        let dismiss = Dismiss::default();
        dismiss.ask(None);
        let (mut at_a, mut at_b) = (dismiss.listen(), dismiss.listen());
        dismiss.ask(Some(a));
        wait(&mut at_a, a).await;
        let soon = std::time::Duration::from_millis(20);
        assert!(
            tokio::time::timeout(soon, wait(&mut at_b, b))
                .await
                .is_err()
        );
        dismiss.ask(None);
        wait(&mut at_a, a).await;
        wait(&mut at_b, b).await;
    }
}
