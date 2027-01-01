//! Without arguments, Tether opens its window. With them, it is a command line tool.

mod agent;
mod autostart;
mod backend;
mod deck;
mod dialog;
mod helper;
mod icon;
mod install;
mod mice;
mod report;
mod rights;
mod scene;
mod service;
mod settings;
mod share;
mod system;
mod tailscale;
mod theme;
mod tray;
mod vault;
mod window;

use media::present::PresentMode;
use net::discovery::{Change, Discovery, Found};
use net::{DeviceId, Node, PORT, Store};
use proto::wire::VideoCodec;
use settings::{Right, Settings};
use share::Notice;
use std::error::Error;
use std::io::Write;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::runtime::Runtime;
use tokio::time::timeout;
use windows::Win32::System::Console::{FreeConsole, GetConsoleProcessList};

/// What the driver offers at first. Others are added when a viewer needs them.
const USUAL_MODE: monitor::Mode = monitor::Mode {
    width: 1920,
    height: 1080,
    hz: 60,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const HELP: &str = "\
Without anything after it, tether opens its window. For the command line:

On the machine to be seen:
  tether host                 waits for viewers, and shows a PIN for pairing
      --display N             display to share, counted from 0
      --fps N  --mbps N       upper limits
      --view-only             ignores the viewer's keyboard, mouse and gamepads
      --no-clipboard          keeps the clipboards apart

On the machine you sit at:
  tether list                 lists devices on this network
  tether pair PIN [IP]        pairs with the device that shows PIN
  tether view [NAME or IP]    shows the paired device's screen
      --second-monitor        makes this screen an extra monitor of that device
      --match                 gives that device this screen's resolution meanwhile;
                              not together with --second-monitor
      --windowed              in a window instead of the full screen
      --vsync                 never tears, but adds a little delay
      --codec av1             instead of hevc, if the host has an AMD card
      --view-only             sends no keyboard, mouse and gamepad input
      --hdr                   shows HDR, if both screens do
      --sharp-colors          sharper coloured text, for more work on both graphics cards
      --microphone            lets programs there hear this machine's microphone
      --no-gamepad            leaves the gamepads to this machine
      --measurements          shows the delay and more from the start
      --swap-buttons          swaps the left and right mouse buttons
      --reverse-scroll        scrolls the other way
      --keep-windows-keys     leaves the Windows key and Alt+Tab with this machine
      --no-clipboard          keeps the clipboards apart
      --no-sound              leaves the host's sound on the host
      --display N  --fps N  --mbps N
      --seconds N             stops by itself and prints a summary
      --csv FILE              saves the timing of every frame
      --wait-gpu              measures until the graphics card is done
      --simulate loss=2,mbps=20    pretends that the network is this bad
      --hide-from-capture --mute   for testing on a single machine
  tether forget               forgets every paired device

When there is no sound:
  tether sound                tells what this machine plays and whether it can be recorded;
                              run it on both, on the machine to be seen while music plays
  tether speaker              tells whether the virtual speaker is there
  tether speaker install      installs it from Steam's folder

The second monitor, on the machine that got one:
  tether display              tells whether it is there
  tether display remove       removes it; it also goes when the viewer leaves
  tether display install      installs the driver for it, which otherwise happens on first use
  tether display prepare      lets several devices have a second monitor at once
  tether display uninstall    removes the driver

Installing this copy for the whole machine:
  tether install              copies it to Program Files; also updates an older version
  tether uninstall            removes the installed copy
  tether service              tells whether devices can connect before anyone signs in

While viewing, hold Ctrl+Alt+Shift and press
  Z   to give the keyboard and mouse back to this machine, or to take them again
  S   to show measurements and free the mouse for the buttons there, or to hide them
  X   to switch between the full screen and a window
  D   to see the next display of the other machine
  Delete or End  to press Ctrl+Alt+Del on the other machine, if it can be reached
      before sign-in
  Q   to pause, and to go on. Meanwhile this machine has its keyboard and mouse, and
      the connection and the second monitor stay
  W   to stop

Keys and paired devices are kept in %LOCALAPPDATA%\\Tether, or in TETHER_FOLDER if set.";

const SEARCH: Duration = Duration::from_secs(5);

fn main() {
    if let Err(error) = run() {
        eprintln!("Error: {error}");
        let unfinished = matches!(
            error.downcast_ref(),
            Some(monitor::MonitorError::Unfinished)
        );
        std::process::exit(if unfinished { monitor::UNFINISHED } else { 1 });
    }
}

fn run() -> Result<()> {
    let mut arguments = Arguments(std::env::args().skip(1).collect());
    let quiet = arguments.flag(autostart::QUIET);
    if arguments.0.is_empty() {
        media::process::prepare()?;
        leave_console();
        let folder = folder()?;
        return window::run(&folder, quiet).inspect_err(|error| {
            // There is no console to read it in.
            let place = folder.display();
            system::alarm(&format!(
                "Tether could not start: {error}.\n\nIts files are in {place}."
            ));
        });
    }
    let command = arguments.next().unwrap_or_default();
    match command.as_str() {
        "host" => {
            let options = host::Options {
                display: arguments.value("--display")?.unwrap_or(0),
                max_fps: arguments.value("--fps")?,
                max_mbps: arguments.value("--mbps")?,
                view_only: arguments.flag("--view-only"),
                clipboard: !arguments.flag("--no-clipboard"),
                clipboard_helper: None,
                second: Default::default(),
                dismiss: Default::default(),
                shut_out: Default::default(),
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
        "speaker" => speaker(arguments),
        "sound" => {
            arguments.end()?;
            println!("Listening for five seconds...");
            println!("{}", audio::check::run());
            Ok(())
        }
        "display" => display(arguments),
        "install" => install::install(arguments),
        "uninstall" => install::uninstall(arguments),
        "service" => install::service(arguments),
        "browsers" => install::browsers(arguments),
        // For the package for Windows Installer.
        "msi" => install::msi::run(arguments),
        "quit" => {
            arguments.end()?;
            install::quit();
            Ok(())
        }
        // For `deck`. A phone is on the other end of our input.
        "panel" => {
            let view_only = arguments.flag("--view-only");
            arguments.end()?;
            if host::desktop::is_system() || rights::is_raised() {
                return Err("this must only have the rights of a normal user".into());
            }
            let output = std::io::stdout();
            Ok(panel::run(folder()?, view_only, std::io::stdin(), output)?)
        }
        // For `helper`, which says on our input what to do.
        "clipboard" => {
            arguments.end()?;
            if host::desktop::is_system() || rights::is_raised() {
                return Err("this must only have the rights of a normal user".into());
            }
            helper::run_clipboard()
        }
        // Only the service starts it.
        "agent" => agent::run(),
        _ => {
            println!("{HELP}");
            Ok(())
        }
    }
}

/// Older versions of Windows ignore our manifest and open a console for us. Closes it.
fn leave_console() {
    let mut processes = [0; 2];
    // SAFETY: a valid array. One that others use as well belongs to a shell.
    unsafe {
        if GetConsoleProcessList(&mut processes) == 1 {
            let _ = FreeConsole();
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

fn folder() -> Result<PathBuf> {
    Ok(match std::env::var_os("TETHER_FOLDER") {
        Some(folder) => folder.into(),
        None => PathBuf::from(std::env::var("LOCALAPPDATA")?).join("Tether"),
    })
}

fn store() -> Result<Store> {
    Ok(Store::open(folder()?)?)
}

fn own_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

fn anywhere(port: u16) -> SocketAddr {
    SocketAddr::from(([0, 0, 0, 0], port))
}

/// For testing on a machine where Tether already runs, TETHER_PORT makes the command line use
/// another port.
fn port() -> u16 {
    std::env::var("TETHER_PORT")
        .ok()
        .and_then(|port| port.parse().ok())
        .unwrap_or(PORT)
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
                if monitor::remove()? {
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
                host::second::install(USUAL_MODE)?;
                println!("Installed the driver.");
            }
        }
        "uninstall" => {
            host::second::uninstall()?;
            println!("Removed the driver.");
        }
        "prepare" => match host::second::prepare()? {
            monitor::Several::Yes(count) => println!("The driver has {count} displays now."),
            _ => println!("The driver still has one display. Restarting Windows may help."),
        },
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
        "prepare-now" => {
            monitor::prepare()?;
        }
        "uninstall-now" => monitor::uninstall(&monitor::driver_folder())?,
        "guard" => host::second::guard(arguments.next().ok_or("which process?")?.parse()?)?,
        "guard-layout" => {
            host::matching::guard(arguments.next().ok_or("which process?")?.parse()?)?;
        }
        other => return Err(format!("{other} is not understood; see tether help").into()),
    }
    arguments.end()
}

/// Manages the virtual speaker on this machine.
fn speaker(mut arguments: Arguments) -> Result<()> {
    match arguments.next().unwrap_or_default().as_str() {
        "" if audio::speaker::is_installed() => println!("The virtual speaker is installed."),
        "" => println!("{}", host::speaker::advice()),
        "install" => {
            host::speaker::install()?;
            println!("The virtual speaker is installed.");
        }
        // The rest is for our own use.
        "install-now" => audio::speaker::install()?,
        "guard" => {
            let process = arguments.next().ok_or("which process?")?.parse()?;
            let mut id = || arguments.next().unwrap_or_default();
            host::speaker::guard(process, [id(), id(), id()])?;
        }
        other => return Err(format!("{other} is not understood; see tether help").into()),
    }
    arguments.end()
}

async fn serve(options: host::Options) -> Result<()> {
    let name = own_name();
    let (node, mut events) = Node::bind(anywhere(port()), &name, store()?)?;
    let _announced = Discovery::start_as(node.id(), &name, Some(port()), system::kind())?;
    println!("{name} can be viewed by its paired devices. Press Ctrl+C to stop.");
    show_pin(&node)?;
    let folder = folder()?;
    host::speaker::start(&folder);
    let rights = {
        let (folder, store, view_only) = (folder.clone(), Arc::new(store()?), options.view_only);
        move |id| {
            let settings = Settings::load(&folder).ok()?;
            let known = store.find(id).is_ok_and(|device| device.is_some());
            let allowed = settings.allows(id, Right::Panel);
            let view_only = view_only || settings.forbids(id, Right::Control);
            (allowed && known).then_some(deck::Rights { view_only })
        }
    };
    let options = {
        let folder = folder.clone();
        move |id| {
            let settings = Settings::load(&folder).ok()?;
            (!settings.forbids(id, Right::See)).then(|| host::Options {
                view_only: options.view_only || settings.forbids(id, Right::Control),
                clipboard: options.clipboard && !settings.forbids(id, Right::Clipboard),
                ..options.clone()
            })
        }
    };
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
    let sharing = share::run(
        &mut events,
        options,
        deck::User::Own(folder),
        rights,
        // That needs the window.
        net::Mouse::refuse,
        |notice| match notice {
            Notice::Handed(_) => {}
            Notice::Paired(device) => println!("Paired with {}", device.name),
            Notice::PairingFailed(error) => println!("Pairing failed: {error}"),
            Notice::Viewing(device, address) => {
                println!("{} is viewing, from {address}", device.name)
            }
            Notice::Left(device, None) => println!("{} left", device.name),
            Notice::Left(device, Some(error)) => println!("{} left: {error}", device.name),
        },
    );
    tokio::pin!(sharing);
    loop {
        tokio::select! {
            () = &mut sharing => return Ok(()),
            Some(()) = enter.recv() => show_pin(&node)?,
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
        Some(ip) => (vec![(ip, port()).into()], None),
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

fn viewer_options(arguments: &mut Arguments) -> Result<viewer::Options> {
    Ok(viewer::Options {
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
        gamepads: !arguments.flag("--no-gamepad"),
        measurements: arguments.flag("--measurements"),
        swap_buttons: arguments.flag("--swap-buttons"),
        reverse_scroll: arguments.flag("--reverse-scroll"),
        windows_keys: !arguments.flag("--keep-windows-keys"),
        max_fps: arguments.value("--fps")?,
        clipboard: !arguments.flag("--no-clipboard"),
        second_monitor: arguments.flag("--second-monitor"),
        match_display: arguments.flag("--match"),
        hdr: arguments.flag("--hdr"),
        sharp: arguments.flag("--sharp-colors"),
        microphone: arguments.flag("--microphone"),
        wait_gpu: arguments.flag("--wait-gpu"),
        length: arguments.value("--seconds")?.map(Duration::from_secs),
        csv: arguments.value("--csv")?,
        simulation: arguments.value("--simulate")?,
        ..Default::default()
    })
}

fn addresses_in(list: &str) -> std::result::Result<Vec<SocketAddr>, std::net::AddrParseError> {
    list.split(',').map(str::parse).collect()
}

fn view(mut arguments: Arguments) -> Result<()> {
    let options = viewer_options(&mut arguments)?;
    let (moved, addresses) = tokio::sync::watch::channel(Vec::new());
    let moved = Arc::new(moved);
    // The window that started us holds the other end of our input, and drops it to stop us.
    if arguments.flag("--quit-with-input") {
        let moved = moved.clone();
        let quit = options.quit.clone();
        let (pause, resume) = (options.pause.clone(), options.resume.clone());
        std::thread::spawn(move || {
            for line in std::io::stdin().lines().map_while(std::io::Result::ok) {
                match line.as_str() {
                    backend::PAUSE => pause.notify_one(),
                    backend::RESUME => resume.notify_one(),
                    line => {
                        // The device is somewhere else now.
                        if let Some(Ok(new)) = line.strip_prefix(backend::MOVED).map(addresses_in) {
                            moved.send_replace(new);
                        }
                    }
                }
            }
            quit.notify_one();
            // Nobody could stop a viewer that hangs now, so it must not outlive this.
            std::thread::sleep(Duration::from_secs(5));
            std::process::exit(1);
        });
    }
    // The window knows already where the device is.
    let known = match arguments.value::<DeviceId>("--device")? {
        Some(id) => {
            let at: String = arguments.value("--at")?.ok_or("--device needs --at")?;
            Some((id, addresses_in(&at)?))
        }
        None => None,
    };
    let target = arguments.next();
    arguments.end()?;
    media::process::prepare()?;

    let runtime = Runtime::new()?;
    let _inside = runtime.enter();
    let node = client()?;
    let (host, first) = match known {
        Some(known) => known,
        None => runtime.block_on(find(&node, target.as_deref()))?,
    };
    // Unless the window has told already where the device went.
    moved.send_if_modified(|now| {
        let is_first = now.is_empty();
        if is_first {
            *now = first;
        }
        is_first
    });
    let report = viewer::run(runtime.handle(), node, host, addresses, options, |line| {
        // Whoever reads this may be gone. `println` would panic then.
        let _ = writeln!(std::io::stdout(), "{line}");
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
        let addresses = vec![SocketAddr::from((ip, port()))];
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
    if let Some(found) = all.into_iter().find(wanted) {
        return Ok((found.device.id, found.addresses));
    }
    let peers = tokio::task::spawn_blocking(tailscale::peers).await?;
    for device in &paired {
        if target.is_none_or(|name| device.name.eq_ignore_ascii_case(name))
            && let Some(peer) = tailscale::find(&peers, &device.name, &[])
        {
            return Ok((device.id, vec![(peer.address, PORT).into()]));
        }
    }
    Err(
        "the paired device was not found on this network or in Tailscale; try its IP address"
            .into(),
    )
}

/// Looks for devices for a few seconds, or until one is `enough`.
async fn search(node: &Node, enough: impl Fn(&Found) -> bool) -> Result<Vec<Found>> {
    let mut discovery = Discovery::start(node.id(), &own_name(), None)?;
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

    #[test]
    fn the_viewer_understands_the_settings() {
        let read = |settings: settings::Settings| {
            let mut arguments = Arguments(settings.view_options());
            let options = viewer_options(&mut arguments).unwrap();
            arguments.end().unwrap();
            options
        };
        let usual = read(settings::Settings::default());
        assert!(usual.windows_keys && usual.audio && usual.fullscreen);
        assert!(!usual.measurements && !usual.swap_buttons && !usual.reverse_scroll);
        assert_eq!((usual.max_fps, usual.max_mbps), (None, None));
        assert!(!usual.hdr && !usual.sharp && !usual.microphone);
        let changed = read(settings::Settings {
            hdr: true,
            sharp_colors: true,
            microphone: true,
            measurements: true,
            swap_buttons: true,
            reverse_scroll: true,
            windows_keys: false,
            view_fps: Some(60),
            view_mbps: Some(20),
            ..Default::default()
        });
        assert!(changed.measurements && changed.swap_buttons && changed.reverse_scroll);
        assert!(!changed.windows_keys && changed.hdr && changed.sharp && changed.microphone);
        assert_eq!((changed.max_fps, changed.max_mbps), (Some(60), Some(20)));
    }
}
