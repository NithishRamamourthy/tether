//! What a transfer does to a stream that shares the network with it.

use super::*;
use std::net::UdpSocket;
use std::sync::Mutex;
use std::sync::mpsc::channel;
use std::thread;

const DELAY: Duration = Duration::from_millis(2);
/// What a router holds before it drops packets.
const MAX_QUEUE: Duration = Duration::from_millis(150);

type Waits = Arc<Mutex<Vec<Duration>>>;

/// Passes packets on between the viewer and `host`. Those from the host go through a queue with
/// a limited rate, and `waits` gets how long each one stood there.
fn slow_way(host: SocketAddr, bytes_per_second: f64, waits: Waits) -> SocketAddr {
    let any = SocketAddr::from(([127, 0, 0, 1], 0));
    let (near, far) = (UdpSocket::bind(any).unwrap(), UdpSocket::bind(any).unwrap());
    let address = near.local_addr().unwrap();
    let viewer = Arc::new(Mutex::new(None));
    let (hold, held) = channel::<(Instant, Vec<u8>)>();
    let from_viewer = (near.try_clone().unwrap(), far.try_clone().unwrap());
    let seen = viewer.clone();
    thread::spawn(move || {
        let mut packet = vec![0; 65_536];
        // Windows reports here that an earlier packet found nobody. The test ends the process.
        loop {
            if let Ok((len, from)) = from_viewer.0.recv_from(&mut packet) {
                *seen.lock().unwrap() = Some(from);
                let _ = from_viewer.1.send_to(&packet[..len], host);
            }
        }
    });
    thread::spawn(move || {
        let mut packet = vec![0; 65_536];
        let mut free = Instant::now();
        loop {
            let Ok(len) = far.recv(&mut packet) else {
                continue;
            };
            let now = Instant::now();
            let wait = free.saturating_duration_since(now);
            if wait > MAX_QUEUE {
                continue;
            }
            waits.lock().unwrap().push(wait);
            free = free.max(now) + Duration::from_secs_f64(len as f64 / bytes_per_second);
            let _ = hold.send((free + DELAY, packet[..len].to_vec()));
        }
    });
    thread::spawn(move || {
        while let Ok((at, packet)) = held.recv() {
            thread::sleep(at.saturating_duration_since(Instant::now()));
            let to = *viewer.lock().unwrap();
            let _ = near.send_to(&packet, to.unwrap());
        }
    });
    address
}

/// Megabytes a second, and the median and 95th percentile of the waiting in ms.
async fn measure(mbps: f64, paced: bool) -> (f64, f64, f64) {
    const SIZE: usize = 40_000_000;
    let waits = Waits::default();
    let devices = Devices::through({
        let waits = waits.clone();
        move |host| slow_way(host, mbps * 1e6 / 8.0, waits)
    })
    .await;
    let start = Instant::now();
    if paced {
        let folder = Folder::new();
        let path = folder.write("a", &noise(SIZE));
        let mut viewer = devices.end(Role::Viewer, BOTH);
        let host = devices.end(Role::Host, BOTH);
        viewer.copy(copied(&[]));
        host.copy(files(&[path]));
        let offered = viewer.offer().await;
        waits.lock().unwrap().clear();
        spawn_blocking(move || {
            let object = object(offered);
            list(&object).unwrap();
            let mut all = vec![0; SIZE];
            read(&stream(&object, 0).unwrap(), &mut all).unwrap();
        })
        .await
        .unwrap();
    } else {
        let host = devices.host.clone();
        waits.lock().unwrap().clear();
        tokio::spawn(async move {
            let mut send = host.open_uni().await.unwrap();
            send.write_all(&vec![7; SIZE]).await.unwrap();
            send.finish().unwrap();
            host.closed().await;
        });
        let mut receive = devices.viewer.accept_uni().await.unwrap();
        receive.read_to_end(SIZE).await.unwrap();
    }
    let rate = SIZE as f64 / start.elapsed().as_secs_f64() / 1e6;
    let mut waits = waits.lock().unwrap().clone();
    waits.sort();
    let at = |share: f64| waits[(waits.len() as f64 * share) as usize].as_secs_f64() * 1e3;
    (rate, at(0.5), at(0.95))
}

/// `cargo test -p clipboard -- --ignored --nocapture transfers_leave_the_network_free`
#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement of half a minute, for a machine that is otherwise idle"]
async fn transfers_leave_the_network_free() {
    for mbps in [50.0, 150.0, 300.0] {
        for paced in [false, true] {
            let (rate, median, p95) = measure(mbps, paced).await;
            println!(
                "{mbps} Mbit/s, {}: {rate:.1} MB/s, packets wait {median:.1} ms (95%: {p95:.1})",
                if paced { "paced" } else { "plain QUIC" }
            );
            if paced {
                assert!(median < 12.0, "the stream would lower its quality");
            }
        }
    }
}
