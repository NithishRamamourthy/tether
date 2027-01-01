//! Viewing this device in a web browser.
//!
//! Browsers get a host of their own, here in the window's process and on the loopback interface only,
//! even if Tether's service shares this device with the others. A browser's key has to be kept on this
//! device, where the user's other programs could find it. So it must not open more than those programs
//! can reach anyway, and the service would: the lock screen, and windows with administrator rights.

use super::{Backend, PIN_LIFETIME, PairingCode, RETRY_INTERVAL, Shared, lock};
use crate::deck::{Rights, User};
use crate::share::{self, Notice};
use crate::{anywhere, dialog, install, own_name};
use net::{Device, DeviceId, Node, Store};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Instant;
use tokio::time::sleep;
use web::Web;

#[derive(Default)]
pub struct Browsers {
    pub paired: Vec<Device>,
    pub viewers: Vec<DeviceId>,
    pub code: Option<PairingCode>,
    /// Where to find the page, and how to know its certificate. `None` while it is off.
    pub page: Option<(String, String)>,
    pub problem: Option<String>,
    /// Windows' firewall has no rule for them yet.
    pub kept_out: bool,
    node: Option<Node>,
}

impl Browsers {
    fn read(&mut self) {
        let devices = self.node.as_ref().map(|node| node.store().devices());
        match devices {
            Some(Ok(devices)) => self.paired = devices,
            Some(Err(error)) => self.problem = Some(error.to_string()),
            None => {}
        }
    }
}

impl Backend {
    pub fn show_browser_code(&self) {
        let mut state = self.state();
        let Some(Ok(pin)) = state.browsers.node.as_ref().map(Node::show_pin) else {
            return;
        };
        let ip = own_address();
        state.browsers.code = Some(PairingCode {
            until: Instant::now() + PIN_LIFETIME,
            qr: web::link(ip, web::PORT, Some(&pin.to_string())),
            pin,
        });
        state.message = None;
    }

    pub fn hide_browser_code(&self) {
        let browsers = &mut self.state().browsers;
        if let Some(node) = &browsers.node {
            node.hide_pin();
        }
        browsers.code = None;
    }

    pub fn forget_browser(&self, id: DeviceId) {
        self.shared.forget_browser(id);
    }

    /// Asks Windows for administrator rights to change the firewall.
    pub fn let_browsers_in(&self) {
        let shared = self.shared.clone();
        self.runtime.spawn_blocking(move || {
            let result = std::env::current_exe()
                .and_then(|program| Ok(dialog::as_administrator(&program, "browsers let-in")?));
            let kept_out = !install::browsers_are_let_in();
            shared.update(|state| {
                state.browsers.kept_out = kept_out;
                if let Err(error) = result {
                    state.fail(error);
                }
            });
        });
    }
}

/// Where a browser on another device most likely reaches this one.
fn own_address() -> Ipv4Addr {
    let all = net::own_addresses();
    all.first().copied().unwrap_or(Ipv4Addr::LOCALHOST)
}

impl Shared {
    fn forget_browser(&self, id: DeviceId) {
        self.dismiss.ask(Some(id));
        self.update(|state| {
            if let Some(node) = &state.browsers.node
                && let Err(error) = node.store().remove(id)
            {
                state.fail(error);
            }
            state.browsers.read();
        });
    }

    /// Nothing of it runs while it is off.
    pub(super) async fn serve_browsers(self: Arc<Self>) {
        loop {
            if !lock(&self.settings).browsers {
                self.browsers_changed.notified().await;
                continue;
            }
            let result = self.clone().show_page().await;
            self.update(|state| {
                state.browsers = Browsers {
                    problem: result.as_ref().err().map(ToString::to_string),
                    ..Browsers::default()
                };
            });
            if result.is_err() {
                tokio::select! {
                    () = self.browsers_changed.notified() => {}
                    () = sleep(RETRY_INTERVAL) => {}
                }
            }
        }
    }

    /// Returns once the user has turned it off.
    async fn show_page(self: Arc<Self>) -> web::Result<()> {
        let folder = self.folder.join("browsers");
        let local = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let store = Store::open(folder.join("pc"))?;
        let (node, mut events) = Node::bind(local, &own_name(), store)?;
        let page = Web::start(web::Options {
            folder: folder.join("page"),
            open: |folder| Store::open(folder),
            host: node.address()?,
            address: anywhere(web::PORT),
            begin_thread: || {
                let _ = media::process::raise_priority();
            },
            forget: Box::new({
                let shared = Arc::downgrade(&self);
                move |id| {
                    if let Some(shared) = shared.upgrade() {
                        shared.forget_browser(id);
                    }
                }
            }),
        })
        .await?;
        // The last one is that in Tailscale, if it runs.
        let (first, last) = (own_address(), net::own_addresses().pop());
        let mut link = web::link(first, page.port(), None);
        if let Some(last) = last.filter(|&last| last != first) {
            link += &format!(" or {}", web::link(last, page.port(), None));
        }
        let kept_out = !install::browsers_are_let_in();
        self.update(|state| {
            state.browsers = Browsers {
                page: Some((link, page.fingerprint())),
                kept_out,
                node: Some(node.clone()),
                ..Browsers::default()
            };
            state.browsers.read();
        });
        let tell = {
            let shared = self.clone();
            move |notice| shared.hear_of_browser(notice)
        };
        let serve = share::run(
            &mut events,
            self.viewer_options(),
            User::Own(self.folder.clone()),
            // The panel is for phones with Tether.
            |_| None::<Rights>,
            net::Mouse::refuse,
            tell,
        );
        tokio::select! {
            () = serve => {}
            () = self.browsers_changed.notified() => {}
        }
        drop(page);
        node.shut_down().await;
        Ok(())
    }

    fn hear_of_browser(&self, notice: Notice) {
        match &notice {
            Notice::Viewing(device, _) => self.log(&format!("{} is viewing", device.name)),
            Notice::Left(device, _) => self.log(&format!("{} has left", device.name)),
            _ => {}
        }
        self.update(|state| match notice {
            Notice::Paired(device) => {
                state.browsers.code = None;
                state.browsers.read();
                state.tell(format!("Paired with {}.", device.name));
            }
            Notice::PairingFailed(error) => {
                let node = &state.browsers.node;
                if !node.as_ref().is_some_and(Node::is_pairing) {
                    state.browsers.code = None;
                }
                state.fail(format!("Pairing with a browser failed: {error}."));
            }
            Notice::Viewing(device, _) => state.browsers.viewers.push(device.id),
            Notice::Left(device, _) => state.browsers.viewers.retain(|&id| id != device.id),
            Notice::Handed(_) => {}
        });
    }
}
