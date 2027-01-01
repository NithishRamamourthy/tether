//! Shows this PC in a web browser, for devices without Tether.
//!
//! It stands between the browser and this PC's own Tether, and is a viewer like any other for the
//! latter: it pairs with a code, connects over the loopback interface and gets the same stream. To
//! the browser it speaks HTTPS and WebRTC. So whatever a stranger sends reaches code without rights of
//! its own, and [`door`] only passes on what the PC itself allows.
//!
//! ```text
//! browser -- HTTPS: the page, pairing, the offer -- here -- QUIC -- Tether on this PC
//!         -- WebRTC over UDP: picture, sound, input        -- UDP  --
//! ```
//!
//! No other computer is involved, no port is opened in a router, and nothing of this runs until the
//! user turns it on.

mod door;
mod http;
mod show;
#[cfg(test)]
mod stand_in;
#[cfg(test)]
mod tests;

use http::{Request, Response, Timed};
use net::{DeviceId, Store};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::runtime::Handle;
use tokio::sync::Semaphore;
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{interval, sleep};

/// Next to [`net::PORT`].
pub const PORT: u16 = 48711;
/// Browsers open a few connections at once.
const MAX_CONNECTIONS: usize = 24;
/// For a whole request. Pairing and connecting take their own time.
const REQUEST_LIMIT: Duration = Duration::from_secs(10);
const SWEEP_INTERVAL: Duration = Duration::from_secs(600);
/// The prefix makes browsers refuse it from anywhere but this very address, and without HTTPS.
const COOKIE: &str = "__Host-tether";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Net(#[from] net::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("no random numbers")]
    Random,
    #[error("the browser's offer cannot be used: {0}")]
    Offer(String),
    #[error("{0}")]
    Refused(String),
}

pub type Result<T> = std::result::Result<T, Error>;

pub struct Options {
    /// For nothing else. Holds the certificate and the keys of the browsers.
    pub folder: PathBuf,
    /// How to keep keys in a folder on this system.
    pub open: fn(&Path) -> net::Result<Store>,
    /// This PC's own Tether.
    pub host: SocketAddr,
    /// Where browsers find us.
    pub address: SocketAddr,
    /// Runs first on each thread that handles pictures.
    pub begin_thread: fn(),
    /// A browser is gone for good, so the PC need not know it any longer.
    pub forget: Box<dyn Fn(DeviceId) + Send + Sync>,
}

/// Answers browsers until it is dropped.
pub struct Web {
    listening: JoinHandle<()>,
    shows: show::Shows,
    address: SocketAddr,
    fingerprint: DeviceId,
}

impl Drop for Web {
    fn drop(&mut self) {
        self.listening.abort();
        self.shows.end();
    }
}

impl Web {
    /// Must be called inside a Tokio runtime.
    pub async fn start(options: Options) -> Result<Self> {
        let (tls, fingerprint) = net::web::server(&(options.open)(&options.folder)?)?;
        let listener = TcpListener::bind(options.address).await?;
        let address = listener.local_addr()?;
        let options = Arc::new(options);
        let shows = show::Shows::default();
        Ok(Self {
            listening: tokio::spawn(listen(listener, tls, options, shows.clone())),
            shows,
            address,
            fingerprint,
        })
    }

    pub fn port(&self) -> u16 {
        self.address.port()
    }

    /// What the browser calls the certificate's SHA-256 fingerprint.
    pub fn fingerprint(&self) -> String {
        let text = self.fingerprint.to_string().to_uppercase();
        let pairs = text.as_bytes().chunks(2).map(String::from_utf8_lossy);
        pairs.collect::<Vec<_>>().join(" ")
    }
}

/// The address to open in a browser. With `pin`, for a QR code, nobody has to type that. Browsers do
/// not send what follows the `#`.
pub fn link(ip: Ipv4Addr, port: u16, pin: Option<&str>) -> String {
    let pin = pin.map_or(String::new(), |pin| format!("#{pin}"));
    format!("https://{ip}:{port}/{pin}")
}

async fn listen(
    listener: TcpListener,
    tls: Arc<rustls::ServerConfig>,
    options: Arc<Options>,
    shows: show::Shows,
) {
    let places = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let mut work = JoinSet::new();
    let mut sweeps = interval(SWEEP_INTERVAL);
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else {
                    // Out of handles, most likely. That passes.
                    sleep(Duration::from_millis(100)).await;
                    continue;
                };
                let Ok(place) = places.clone().try_acquire_owned() else {
                    continue;
                };
                let (tls, options, shows) = (tls.clone(), options.clone(), shows.clone());
                let runtime = Handle::current();
                work.spawn_blocking(move || {
                    let _place = place;
                    // A connection that breaks is the browser's problem.
                    let _ = answer(stream, tls, &options, &shows, &runtime);
                });
            }
            Some(_) = work.join_next() => {}
            _ = sweeps.tick() => {
                for id in door::sweep(&options) {
                    (options.forget)(id);
                }
            }
        }
    }
}

fn answer(
    stream: tokio::net::TcpStream,
    tls: Arc<rustls::ServerConfig>,
    options: &Arc<Options>,
    shows: &show::Shows,
    runtime: &Handle,
) -> Option<()> {
    let stream = stream.into_std().ok()?;
    stream.set_nonblocking(false).ok()?;
    // The address at which the browser reaches us will do for the picture too.
    let here = stream.local_addr().ok()?;
    let _ = stream.set_nodelay(true);
    let tls = rustls::ServerConnection::new(tls).ok()?;
    let mut stream = rustls::StreamOwned::new(tls, Timed::new(stream, REQUEST_LIMIT));
    let request = Request::read(&mut stream)?;
    let response = runtime.block_on(respond(&request, here, options, shows));
    stream.sock.allow(REQUEST_LIMIT);
    response.write(&mut stream).ok()?;
    stream.conn.send_close_notify();
    let _ = stream.conn.complete_io(&mut stream.sock);
    Some(())
}

async fn respond(
    request: &Request,
    here: SocketAddr,
    options: &Arc<Options>,
    shows: &show::Shows,
) -> Response {
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/") => Response::page("text/html; charset=utf-8", include_str!("page/page.html")),
        ("GET", "/page.js") => Response::page(
            "text/javascript; charset=utf-8",
            include_str!("page/page.js"),
        ),
        ("GET", "/page.css") => {
            Response::page("text/css; charset=utf-8", include_str!("page/page.css"))
        }
        ("POST", "/pair" | "/show" | "/leave") if !request.is_from_our_page() => {
            Response::text(403, "Open the page itself.")
        }
        ("POST", "/pair") => pair(request, options).await,
        ("POST", "/show") => {
            let Some(visitor) = visitor(request, options) else {
                return Response::text(401, "");
            };
            match shows.start(visitor, &request.body, here, options).await {
                Ok(answer) => Response::text(200, answer),
                // Removed on the PC.
                Err(Error::Net(net::Error::NotPaired)) => Response::text(401, ""),
                Err(error) => Response::text(502, sentence(&error)),
            }
        }
        ("POST", "/leave") => {
            let id = visitor(request, options).and_then(|visitor| visitor.remove(options));
            if let Some(id) = id {
                (options.forget)(id);
            }
            Response {
                cookie: Some(cookie("", Some(Duration::ZERO))),
                ..Response::text(200, "")
            }
        }
        _ => Response::text(404, "There is nothing here."),
    }
}

fn visitor(request: &Request, options: &Options) -> Option<door::Visitor> {
    door::find(options, request.cookie(COOKIE)?)
}

/// Three lines: the code, the browser's name, and whether to remember it.
async fn pair(request: &Request, options: &Options) -> Response {
    let mut lines = request.body.lines();
    let (Some(pin), Some(name), Some(remember)) = (lines.next(), lines.next(), lines.next()) else {
        return Response::text(400, "");
    };
    match door::pair(options, pin, name, remember == "1").await {
        Ok(token) => Response {
            cookie: Some(cookie(&token.text, token.keep)),
            ..Response::text(200, "")
        },
        Err(error) => Response::text(403, sentence(&error)),
    }
}

fn cookie(value: &str, keep: Option<Duration>) -> String {
    let keep = keep.map_or(String::new(), |t| format!("; Max-Age={}", t.as_secs()));
    format!("{COOKIE}={value}; Path=/; Secure; HttpOnly; SameSite=Strict{keep}")
}

/// Errors begin small, because they usually follow a colon.
fn sentence(error: &Error) -> String {
    let text = error.to_string();
    let mut letters = text.chars();
    let first = letters.next().map(|c| c.to_uppercase().to_string());
    let end = if text.ends_with('.') { "" } else { "." };
    format!("{}{}{end}", first.unwrap_or_default(), letters.as_str())
}
