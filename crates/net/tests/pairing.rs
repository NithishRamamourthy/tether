//! Two real nodes on the loopback interface, and people who should not get in.

#![allow(clippy::unwrap_used)] // Test helpers outside #[test] functions.

use net::ticket::Scanned;
use net::{Error, Event, Node, Pin, Store};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use tokio::sync::mpsc::Receiver;
use tokio::time::timeout;

struct Peer {
    node: Node,
    events: Receiver<Event>,
    folder: PathBuf,
}

impl Peer {
    fn new(name: &str) -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let folder =
            std::env::temp_dir().join(format!("tether-net-{}-{count}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        Self::in_folder(name, folder)
    }

    fn in_folder(name: &str, folder: PathBuf) -> Self {
        let local = "127.0.0.1:0".parse().unwrap();
        let (node, events) = Node::bind(local, name, Store::open(&folder).unwrap()).unwrap();
        Self {
            node,
            events,
            folder,
        }
    }

    fn at(&self) -> [SocketAddr; 1] {
        [self.node.address().unwrap()]
    }

    async fn event(&mut self) -> Event {
        timeout(Duration::from_secs(10), self.events.recv())
            .await
            .expect("no event")
            .unwrap()
    }

    fn trusts(&self, other: &Peer) -> bool {
        self.node.store().find(other.node.id()).unwrap().is_some()
    }

    async fn pair_with(&self, host: &Peer, pin: &Pin) -> Result<net::Device, Error> {
        self.node.pair(&host.at(), Some(host.node.id()), pin).await
    }
}

fn other_than(pin: &Pin) -> Pin {
    let number: u32 = pin.to_string().parse().unwrap();
    format!("{:06}", (number + 1) % 1_000_000).parse().unwrap()
}

#[tokio::test]
async fn pair_then_connect_both_ways() {
    let (mut pc, mut laptop) = (Peer::new("PC"), Peer::new("Laptop"));
    let pin = pc.node.show_pin().unwrap();
    let seen = laptop.pair_with(&pc, &pin).await.unwrap();
    assert_eq!((seen.id, seen.name.as_str()), (pc.node.id(), "PC"));
    let Event::Paired(device) = pc.event().await else {
        panic!("not paired")
    };
    assert_eq!(
        (device.id, device.name.as_str()),
        (laptop.node.id(), "Laptop")
    );

    let session = laptop.node.connect(&pc.at(), pc.node.id()).await.unwrap();
    assert_eq!(session.device.name, "PC");
    let Event::Connected(session) = pc.event().await else {
        panic!("not connected")
    };
    assert_eq!(session.device.id, laptop.node.id());

    pc.node
        .connect(&laptop.at(), laptop.node.id())
        .await
        .unwrap();
    assert!(matches!(laptop.event().await, Event::Connected(_)));
}

#[tokio::test]
async fn a_dead_address_does_not_stop_a_good_one() {
    let (pc, laptop) = (Peer::new("PC"), Peer::new("Laptop"));
    let pin = pc.node.show_pin().unwrap();
    let addresses = ["127.0.0.1:9".parse().unwrap(), pc.at()[0]];
    laptop.node.pair(&addresses, None, &pin).await.unwrap();
}

/// A device with several network cards is dialled at all of its addresses at once.
#[tokio::test]
async fn connections_that_are_not_used_do_not_count_as_failures() {
    for _ in 0..10 {
        let (mut pc, laptop) = (Peer::new("PC"), Peer::new("Laptop"));
        let pin = pc.node.show_pin().unwrap();
        let addresses = pc.at().repeat(4);
        let id = Some(pc.node.id());
        laptop.node.pair(&addresses, id, &pin).await.unwrap();
        match pc.event().await {
            Event::Paired(_) => {}
            Event::PairingFailed(error) => panic!("{error}"),
            _ => panic!("neither paired nor failed"),
        }
        let more = timeout(Duration::from_millis(100), pc.events.recv()).await;
        assert!(more.is_err(), "another event after pairing");
    }
}

#[tokio::test]
async fn wrong_pins_fail_and_run_out() {
    let (mut pc, laptop) = (Peer::new("PC"), Peer::new("Laptop"));
    let pin = pc.node.show_pin().unwrap();
    for _ in 0..3 {
        let result = laptop.pair_with(&pc, &other_than(&pin)).await;
        assert!(matches!(result, Err(Error::WrongPin)), "{result:?}");
        assert!(matches!(
            pc.event().await,
            Event::PairingFailed(Error::WrongPin)
        ));
    }
    // Out of attempts: now even the right PIN is refused.
    let result = laptop.pair_with(&pc, &pin).await;
    assert!(matches!(result, Err(Error::NotPairing)), "{result:?}");
    assert!(!pc.trusts(&laptop) && !laptop.trusts(&pc));
}

#[tokio::test]
async fn a_used_pin_is_refused() {
    let (pc, laptop, thief) = (Peer::new("PC"), Peer::new("Laptop"), Peer::new("Thief"));
    let pin = pc.node.show_pin().unwrap();
    laptop.pair_with(&pc, &pin).await.unwrap();
    let result = thief.pair_with(&pc, &pin).await;
    assert!(matches!(result, Err(Error::NotPairing)), "{result:?}");
    assert!(!pc.trusts(&thief));
}

#[tokio::test]
async fn without_a_pin_on_screen_nobody_can_pair() {
    let (pc, laptop) = (Peer::new("PC"), Peer::new("Laptop"));
    let pin = "123456".parse().unwrap();
    let result = laptop.pair_with(&pc, &pin).await;
    assert!(matches!(result, Err(Error::NotPairing)), "{result:?}");
}

#[tokio::test]
async fn an_unpaired_device_cannot_connect() {
    let (mut pc, stranger) = (Peer::new("PC"), Peer::new("Stranger"));
    // Honest software refuses by itself.
    let result = stranger.node.connect(&pc.at(), pc.node.id()).await;
    assert!(matches!(result, Err(Error::NotPaired)));

    // A stranger that claims to be paired is refused by the PC. Pairing and then removing it on
    // one side leaves exactly that state.
    let pin = pc.node.show_pin().unwrap();
    stranger.pair_with(&pc, &pin).await.unwrap();
    assert!(matches!(pc.event().await, Event::Paired(_)));
    pc.node.store().remove(stranger.node.id()).unwrap();
    let result = stranger.node.connect(&pc.at(), pc.node.id()).await;
    assert!(matches!(result, Err(Error::NotPaired)));
    assert!(
        timeout(Duration::from_millis(300), pc.events.recv())
            .await
            .is_err(),
        "the PC must not report a connection"
    );
}

#[tokio::test]
async fn a_changed_identity_is_not_trusted() {
    let (pc, laptop) = (Peer::new("PC"), Peer::new("Laptop"));
    let pin = pc.node.show_pin().unwrap();
    laptop.pair_with(&pc, &pin).await.unwrap();

    // Same name and same place, but another key.
    let impostor = Peer::new("PC");
    let result = laptop.node.connect(&impostor.at(), pc.node.id()).await;
    assert!(matches!(result, Err(Error::WrongDevice)), "accepted");
    assert!(laptop.trusts(&pc) && !laptop.trusts(&impostor));
}

#[tokio::test]
async fn identity_and_pairing_survive_a_restart() {
    let (mut pc, laptop) = (Peer::new("PC"), Peer::new("Laptop"));
    let pin = pc.node.show_pin().unwrap();
    laptop.pair_with(&pc, &pin).await.unwrap();
    pc.event().await;
    let (id, folder) = (laptop.node.id(), laptop.folder.clone());
    laptop.node.shut_down().await;
    let laptop = Peer::in_folder("Laptop", folder);
    assert_eq!(laptop.node.id(), id);
    laptop.node.connect(&pc.at(), pc.node.id()).await.unwrap();
}

#[tokio::test]
async fn two_people_with_the_same_pin_only_one_gets_in() {
    let (pc, a, b) = (Peer::new("PC"), Peer::new("A"), Peer::new("B"));
    let pin = pc.node.show_pin().unwrap();
    let (first, second) = tokio::join!(a.pair_with(&pc, &pin), b.pair_with(&pc, &pin));
    assert_eq!(
        u32::from(first.is_ok()) + u32::from(second.is_ok()),
        1,
        "{first:?} {second:?}"
    );
    assert_eq!(pc.node.store().devices().unwrap().len(), 1);
}

#[tokio::test]
async fn paired_devices_greet_each_other_without_a_session() {
    let (mut pc, laptop) = (Peer::new("PC"), Peer::new("Laptop"));
    let early = laptop.node.greet(&pc.at(), pc.node.id()).await;
    assert!(matches!(early, Err(Error::NotPaired)), "{early:?}");
    let pin = pc.node.show_pin().unwrap();
    laptop.pair_with(&pc, &pin).await.unwrap();
    assert!(matches!(pc.event().await, Event::Paired(_)));
    laptop.node.greet(&pc.at(), pc.node.id()).await.unwrap();
    // Whether there is anything to tell depends on the network of this machine. Both ends run
    // on it, so they tell the same.
    let (one, other) = (
        laptop.node.store().sleeper(pc.node.id()),
        pc.node.store().sleeper(laptop.node.id()),
    );
    assert_eq!(one, other);
    assert!(pc.events.try_recv().is_err());

    // The PC no longer trusts the laptop, which does not know that yet.
    pc.node.store().remove(laptop.node.id()).unwrap();
    let late = laptop.node.greet(&pc.at(), pc.node.id()).await;
    assert!(matches!(late, Err(Error::NotPaired)), "{late:?}");
    assert_eq!(pc.node.store().sleeper(laptop.node.id()), None);
}

#[tokio::test]
async fn a_scanned_offer_pairs_like_a_typed_pin() {
    let (pc, phone) = (Peer::new("PC"), Peer::new("Phone"));
    let shown = pc.node.offer(pc.node.show_pin().unwrap()).unwrap().text();
    let Scanned::Offer(offer) = Scanned::parse(&shown).unwrap() else {
        panic!("another kind");
    };
    let pair = |peer: &Peer| {
        let (node, offer) = (peer.node.clone(), offer.clone());
        async move {
            node.pair(&offer.addresses, Some(offer.id), &offer.pin)
                .await
        }
    };
    pair(&phone).await.unwrap();
    assert!(pc.trusts(&phone) && phone.trusts(&pc));
    // A photo of the code is worth nothing afterwards.
    let thief = Peer::new("Thief");
    let result = pair(&thief).await;
    assert!(matches!(result, Err(Error::NotPairing)), "{result:?}");
    // The code names the device, so one that only has its address is not asked to pair.
    let impostor = Peer::new("PC");
    impostor.node.show_pin().unwrap();
    let result = thief
        .node
        .pair(&impostor.at(), Some(offer.id), &offer.pin)
        .await;
    assert!(matches!(result, Err(Error::WrongDevice)), "{result:?}");
}

#[tokio::test]
async fn a_phone_hands_an_offer_to_a_tv_once() {
    let (pc, mut tv, phone) = (Peer::new("PC"), Peer::new("TV"), Peer::new("Phone"));
    let offer = pc.node.offer(pc.node.show_pin().unwrap()).unwrap();
    let scan = |text: String| match Scanned::parse(&text).unwrap() {
        Scanned::Request(request) => request,
        Scanned::Offer(_) => panic!("another kind"),
    };
    let old = scan(tv.node.show_request().unwrap().text());
    let shown = scan(tv.node.show_request().unwrap().text());
    // Only who sees the TV now can make it pair.
    let refused = phone.node.hand_over(&offer, &old).await;
    assert!(refused.is_err());
    phone.node.hand_over(&offer, &shown).await.unwrap();
    let Event::Handed(got) = tv.event().await else {
        panic!("nothing was handed over");
    };
    assert_eq!(got, offer);
    assert!(phone.node.hand_over(&offer, &shown).await.is_err());
    let hidden = scan(tv.node.show_request().unwrap().text());
    tv.node.hide_request();
    assert!(phone.node.hand_over(&offer, &hidden).await.is_err());

    let to = Some(got.id);
    tv.node.pair(&got.addresses, to, &got.pin).await.unwrap();
    assert!(pc.trusts(&tv) && tv.trusts(&pc));
    // The phone was only the messenger.
    assert!(!pc.trusts(&phone) && !tv.trusts(&phone));
    assert!(phone.node.store().devices().unwrap().is_empty());
}
