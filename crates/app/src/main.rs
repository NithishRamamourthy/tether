//! The command line. The windowed app will sit on the same functions.

use media::present::PresentMode;
use net::discovery::{Change, Discovery, Found};
use net::{DeviceId, Event, Node, PORT, Store};
use proto::wire::VideoCodec;
use std::error::Error;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;
use tokio::runtime::Runtime;
use tokio::task::JoinHandle;
use tokio::time::timeout;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const HELP: &str = "\
On the machine to be seen:
  tether host                 waits for viewers, and shows a PIN for pairing
      --display N             display to share, counted from 0
      --fps N  --mbps N       upper limits
      --view-only             ignores the viewer's keyboard and mouse

On the machine you sit at:
  tether list                 lists devices on this network
  tether pair PIN [IP]        pairs with the device that shows PIN
  tether view [NAME or IP]    shows the paired device's screen
      --second-monitor        makes this screen an extra monitor of that device
      --windowed              in a window instead of the full screen
      --vsync                 never tears, but adds a little delay
      --codec av1             instead of hevc, if the host has an AMD card
      --view-only             sends no keyboard and mouse input
      --no-sound              leaves the host's sound on the host
      --display N  --mbps N
      --seconds N             stops by itself and prints a summary
      --csv FILE              saves the timing of every frame
      --wait-gpu              measures until the graphics card is done
      --simulate loss=2,mbps=20    pretends that the network is this bad
      --hide-from-capture --mute   for testing on a single machine
  tether forget               forgets every paired device

The second monitor, on the machine that got one:
  tether display              tells whether it is there
  tether display remove       removes it; it also goes when the viewer leaves
  tether display install      installs the driver for it, which otherwise happens on first use
  tether display uninstall    removes the driver

While viewing, hold Ctrl+Alt+Shift and press
  Z   to give the keyboard and mouse back to this machine, or to take them again
  X   to switch between the full screen and a window
  Q   to quit

Keys and paired devices are kept in %LOCALAPPDATA%\\Tether, or in TETHER_FOLDER if set.";

const SEARCH: Duration = Duration::from_secs(5);

fn main() {
    if let Err(error) = run() {
        eprintln!("Error: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let mut arguments = Arguments(std::env::args().skip(1).collect());
    let command = arguments.next().unwrap_or_default();
    match command.as_str() {
        "host" => {
            let options = host::Options {
                display: arguments.value("--display")?.unwrap_or(0),
                max_fps: arguments.value("--fps")?,
                max_mbps: arguments.value("--mbps")?,
                view_only: arguments.flag("--view-only"),
                second: Default::default(),
            };
            arguments.end()?;
            media::process::prepare()?;
            Runtime::new()?.block_on(serve(options))
        }
        "list" => {
            arguments.end()?;
            Runtime::new()?.block_on(list())
        }
        "pair" => {
            let pin = arguments.next().ok_or("which PIN?")?.parse()?;
            let address = arguments.next().map(|ip| ip.parse()).transpose()?;
            arguments.end()?;
            Runtime::new()?.block_on(pair(&pin, address))
        }
        "forget" => {
            arguments.end()?;
            let store = store()?;
            for device in store.devices()? {
                store.remove(device.id)?;
                println!("Forgot {}", device.name);
            }
            Ok(())
        }
        "view" => view(arguments),
        "display" => display(arguments),
        _ => {
            println!("{HELP}");
            Ok(())
        }
    }
}

/// Takes options out one by one, so that whatever is left over is a mistake.
struct Arguments(Vec<String>);

impl Arguments {
    fn flag(&mut self, name: &str) -> bool {
        let before = self.0.len();
        self.0.retain(|a| a != name);
        self.0.len() < before
    }

    fn value<T: std::str::FromStr>(&mut self, name: &str) -> Result<Option<T>>
    where
        T::Err: std::fmt::Display,
    {
        let Some(index) = self.0.iter().position(|a| a == name) else {
            return Ok(None);
        };
        self.0.remove(index);
        if index >= self.0.len() {
            return Err(format!("{name} needs a value").into());
        }
        let text = self.0.remove(index);
        match text.parse() {
            Ok(value) => Ok(Some(value)),
            Err(error) => Err(format!("{name} {text}: {error}").into()),
        }
    }

    /// The next one that is not an option.
    fn next(&mut self) -> Option<String> {
        let index = self.0.iter().position(|a| !a.starts_with("--"))?;
        Some(self.0.remove(index))
    }

    fn end(self) -> Result<()> {
        match self.0.first() {
            Some(extra) => Err(format!("{extra} is not understood; see tether help").into()),
            None => Ok(()),
        }
    }
}

fn store() -> Result<Store> {
    Ok(Store::open(match std::env::var("TETHER_FOLDER") {
        Ok(folder) => folder,
        Err(_) => format!("{}\\Tether", std::env::var("LOCALAPPDATA")?),
    })?)
}

fn own_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

fn anywhere(port: u16) -> SocketAddr {
    SocketAddr::from(([0, 0, 0, 0], port))
}

/// Binds a node that only makes connections.
fn client() -> Result<Node> {
    Ok(Node::bind(anywhere(0), &own_name(), store()?)?.0)
}

/// Manages the virtual display on this machine.
fn display(mut arguments: Arguments) -> Result<()> {
    let action = arguments.next().unwrap_or_default();
    match action.as_str() {
        "" => {
            println!(
                "{}",
                if monitor::is_attached() {
                    "The virtual display is in use."
                } else if monitor::is_installed() {
                    "The driver is installed. The virtual display is not in use."
                } else {
                    "The driver is not installed."
                }
            );
        }
        "remove" => {
            println!(
                "{}",
                if monitor::detach()? {
                    "Removed the virtual display."
                } else {
                    "There is no virtual display in use."
                }
            );
        }
        "install" => {
            if monitor::is_installed() {
                println!("The driver is installed already.");
            } else {
                host::second::install(monitor::Mode {
                    width: 1920,
                    height: 1080,
                    hz: 60,
                })?;
                println!("Installed the driver.");
            }
        }
        "uninstall" => {
            host::second::uninstall()?;
            println!("Removed the driver.");
        }
        // The rest is for our own use.
        "install-now" => {
            let mut number = || -> Result<u32> {
                Ok(arguments
                    .next()
                    .ok_or("three numbers are needed")?
                    .parse()?)
            };
            let mode = monitor::Mode::new(number()?, number()?, number()?).ok_or("no such mode")?;
            monitor::install(&monitor::driver_folder(), mode)?;
        }
        "uninstall-now" => monitor::uninstall(&monitor::driver_folder())?,
        "guard" => host::second::guard(arguments.next().ok_or("which process?")?.parse()?)?,
        other => return Err(format!("{other} is not understood; see tether help").into()),
    }
    arguments.end()
}

async fn serve(options: host::Options) -> Result<()> {
    let name = own_name();
    let (node, mut events) = Node::bind(anywhere(PORT), &name, store()?)?;
    let _announced = Discovery::start(node.id(), &name, PORT)?;
    println!("{name} can be viewed by its paired devices. Press Ctrl+C to stop.");
    show_pin(&node)?;
    // Only a person at this machine gets to ask for another PIN. Showing one after a failed
    // attempt would let an attacker go on guessing.
    let (pressed, mut enter) = tokio::sync::mpsc::channel(1);
    std::thread::spawn(move || {
        let mut line = String::new();
        while std::io::stdin().read_line(&mut line).is_ok_and(|n| n > 0) {
            if pressed.blocking_send(()).is_err() {
                break;
            }
        }
    });
    let mut current: Option<(net::Connection, JoinHandle<()>)> = None;
    loop {
        let event = tokio::select! {
            event = events.recv() => event,
            Some(()) = enter.recv() => {
                show_pin(&node)?;
                continue;
            }
        };
        let Some(event) = event else {
            return Ok(());
        };
        match event {
            Event::Paired(device) => println!("Paired with {}", device.name),
            Event::PairingFailed(error) => println!("Pairing failed: {error}"),
            Event::Connected(session) => {
                // One viewer at a time, and the newest wins: it is usually the same device,
                // back after its connection broke.
                if let Some((connection, serving)) = current.take() {
                    connection.close(0u32.into(), b"");
                    let _ = serving.await;
                }
                let name = session.device.name.clone();
                println!(
                    "{name} is viewing, from {}",
                    session.connection.remote_address()
                );
                let connection = session.connection.clone();
                let options = options.clone();
                let serving = tokio::spawn(async move {
                    match host::serve(session, options).await {
                        Ok(()) => println!("{name} left"),
                        Err(error) => println!("{name} left: {error}"),
                    }
                });
                current = Some((connection, serving));
            }
        }
    }
}

fn show_pin(node: &Node) -> Result<()> {
    println!(
        "To pair another device, type this PIN there within two minutes: {} (Enter for a new one)",
        node.show_pin()?
    );
    Ok(())
}

async fn list() -> Result<()> {
    let node = client()?;
    let all = search(&node, |_| false).await?;
    if all.is_empty() {
        println!("No devices found. Is `tether host` running on the other machine?");
    }
    for found in all {
        let paired = node.store().find(found.device.id)?.is_some();
        println!(
            "{}  {:?}  {}",
            found.device.name,
            found.addresses,
            if paired { "paired" } else { "not paired" }
        );
    }
    Ok(())
}

async fn pair(pin: &net::Pin, address: Option<IpAddr>) -> Result<()> {
    let node = client()?;
    let (addresses, id) = match address {
        Some(ip) => (vec![(ip, PORT).into()], None),
        None => {
            let mut found = search(&node, |_| false).await?;
            match found.len() {
                0 => return Err("no device found; add its IP address after the PIN".into()),
                1 => {}
                _ => return Err("several devices found; add the right IP address after the PIN, see `tether list`".into()),
            }
            let found = found.remove(0);
            (found.addresses, Some(found.device.id))
        }
    };
    let device = node.pair(&addresses, id, pin).await?;
    println!("Paired with {}", device.name);
    node.shut_down().await;
    Ok(())
}

fn view(mut arguments: Arguments) -> Result<()> {
    let options = viewer::Options {
        display: arguments.value("--display")?.unwrap_or(0),
        fullscreen: !arguments.flag("--windowed"),
        present: if arguments.flag("--vsync") {
            PresentMode::Vsync
        } else {
            PresentMode::Immediate
        },
        codec: match arguments.value::<String>("--codec")?.as_deref() {
            None | Some("hevc") => VideoCodec::Hevc,
            Some("av1") => VideoCodec::Av1,
            Some(other) => return Err(format!("unknown codec {other}").into()),
        },
        max_mbps: arguments.value("--mbps")?,
        hide_from_capture: arguments.flag("--hide-from-capture"),
        audio: !arguments.flag("--no-sound"),
        mute: arguments.flag("--mute"),
        view_only: arguments.flag("--view-only"),
        second_monitor: arguments.flag("--second-monitor"),
        wait_gpu: arguments.flag("--wait-gpu"),
        length: arguments.value("--seconds")?.map(Duration::from_secs),
        csv: arguments.value("--csv")?,
        simulation: arguments.value("--simulate")?,
    };
    let target = arguments.next();
    arguments.end()?;
    media::process::prepare()?;

    let runtime = Runtime::new()?;
    let _inside = runtime.enter();
    let node = client()?;
    let (host, addresses) = runtime.block_on(find(&node, target.as_deref()))?;
    let report = viewer::run(runtime.handle(), node, host, addresses, options, |line| {
        println!("{line}");
    })?;

    let summary = &report.summary;
    println!("\nSummary of {:.0} s", report.seconds);
    print!("{}", summary.table());
    println!(
        "  Frames     {} shown, {} skipped for a newer one, {:.1} fps",
        summary.presented,
        summary.frames - summary.presented,
        summary.presented as f64 / report.seconds.max(0.001)
    );
    println!(
        "  Network    {:.2}% of packets lost, {} times beyond repair, {} connections, {:.1} Mbit/s",
        report.packets_lost_percent,
        report.breaks,
        report.connections,
        summary.bytes as f64 * 8.0 / report.seconds.max(0.001) / 1e6
    );
    println!(
        "  Freezes    longest {:.0} ms, {} over 100 ms, {} keyframes",
        summary.longest_freeze_ms, summary.freezes_over_100_ms, summary.keyframes
    );
    Ok(())
}

/// Finds a paired device by name or address, or the only one there is.
async fn find(node: &Node, target: Option<&str>) -> Result<(DeviceId, Vec<SocketAddr>)> {
    let paired = node.store().devices()?;
    if paired.is_empty() {
        return Err("no paired device yet; run `tether pair PIN` first".into());
    }
    if let Some(ip) = target.and_then(|t| t.parse::<IpAddr>().ok()) {
        // An address does not say which device it is. Each wrong guess is refused at once.
        let addresses = vec![SocketAddr::from((ip, PORT))];
        for device in paired.iter().rev() {
            if let Ok(session) = node.connect(&addresses, device.id).await {
                session.connection.close(0u32.into(), b"");
                return Ok((device.id, addresses));
            }
        }
        return Err(format!("no paired device answers at {ip}").into());
    }
    let wanted = |found: &Found| {
        paired.iter().any(|d| d.id == found.device.id)
            && target.is_none_or(|name| found.device.name.eq_ignore_ascii_case(name))
    };
    let all = search(node, wanted).await?;
    let found = all.into_iter().find(wanted).ok_or(
        "the paired device was not found on this network; try its IP address, for example over Tailscale",
    )?;
    Ok((found.device.id, found.addresses))
}

/// Looks for devices for a few seconds, or until one is `enough`.
async fn search(node: &Node, enough: impl Fn(&Found) -> bool) -> Result<Vec<Found>> {
    let mut discovery = Discovery::start(node.id(), &own_name(), node.address()?.port())?;
    let mut all: Vec<Found> = Vec::new();
    let _ = timeout(SEARCH, async {
        while let Some(change) = discovery.next().await {
            match change {
                Change::Found(found) => {
                    all.retain(|f| f.device.id != found.device.id);
                    let done = enough(&found);
                    all.push(found);
                    if done {
                        break;
                    }
                }
                Change::Lost(id) => all.retain(|f| f.device.id != id),
            }
        }
    })
    .await;
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_come_in_any_order_and_mistakes_are_errors() {
        let new = |line: &str| Arguments(line.split(' ').map(String::from).collect());
        let mut arguments = new("--mbps 20 view --windowed laptop");
        assert_eq!(arguments.value("--mbps").unwrap(), Some(20));
        assert!(arguments.flag("--windowed"));
        assert!(!arguments.flag("--vsync"));
        assert_eq!(arguments.next().as_deref(), Some("view"));
        assert_eq!(arguments.next().as_deref(), Some("laptop"));
        assert!(arguments.end().is_ok());
        assert!(new("--mbps").value::<u32>("--mbps").is_err());
        assert!(new("--mbps x").value::<u32>("--mbps").is_err());
        assert!(new("--typo").end().is_err());
    }
}
