//! Installs Tether for this machine, updates it, and removes it again.
//!
//! The part without administrator rights asks its questions first. Then Windows asks once, and a
//! second copy of this program, with those rights, does everything in one go or not at all.

mod files;
mod firewall;
pub mod msi;
pub mod plan;
mod registry;

use crate::dialog::{self, Outcome};
use crate::service::{self, State};
use crate::{Arguments, Result, rights, tray, vault, window};
use net::ticket::Offer;
use net::{Device, Store};
use plan::{Choices, Step, Undo};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile,
};
use windows::Win32::UI::Shell::{
    FOLDERID_CommonPrograms, FOLDERID_LocalAppData, FOLDERID_ProgramFiles, IShellLinkW, ShellLink,
};
use windows::core::{HSTRING, Interface, w};

const PROGRAM: &str = "tether.exe";
/// More would not fit in the question about them, and nobody would read it.
const MAX_NEW_DEVICES: usize = 10;
const QUIT_LIMIT: Duration = Duration::from_secs(5);

/// Where Tether gets installed.
pub fn folder() -> windows::core::Result<PathBuf> {
    Ok(rights::known_folder(&FOLDERID_ProgramFiles)?.join("Tether"))
}

/// Whether this is the installed copy, and not a portable one.
pub fn is_installed_copy() -> bool {
    let own = std::env::current_exe().and_then(|p| p.canonicalize());
    let installed = folder().map(|f| f.join(PROGRAM).canonicalize());
    matches!((own, installed), (Ok(own), Ok(Ok(installed))) if own == installed)
}

/// Some files of the kit, so that nothing is asked for in vain.
fn kit() -> Result<PathBuf> {
    let program = std::env::current_exe()?;
    let kit = program.parent().ok_or("this program has no folder")?;
    match files::missing(kit) {
        Some(file) => Err(format!("{file} is missing beside this program").into()),
        None => Ok(kit.to_path_buf()),
    }
}

/// Shows an error as well, because there may be no terminal to print it to.
fn shown(result: Result<()>) -> Result<()> {
    if let Err(error) = &result {
        dialog::warn(&format!("{error}."));
    }
    result
}

fn need_administrator() -> Result<()> {
    if rights::is_elevated() {
        rights::restrict_libraries()?;
        Ok(())
    } else {
        Err("this needs administrator rights".into())
    }
}

// ---- Commands ----

/// `tether install`
pub fn install(mut arguments: Arguments) -> Result<()> {
    let now = arguments.flag("--now");
    let choices = Choices {
        public: arguments.flag("--public"),
        service: arguments.flag("--service"),
    };
    let user: Option<String> = arguments.value("--user")?;
    arguments.end()?;
    if now {
        return shown(install_now(choices, user.as_deref()));
    }
    shown(prepare_install())
}

fn prepare_install() -> Result<()> {
    if is_installed_copy() {
        return Err(
            "this copy is installed already. To update, start Install in the new kit".into(),
        );
    }
    if msi::is_installed() {
        return Err(
            "Tether was installed from its .msi file. To update, open the .msi file of the new \
             version, or remove Tether in Windows' settings first"
                .into(),
        );
    }
    kit()?;
    // Before the elevated part, which must not write into the user's folders.
    user_store()?.own_id()?;

    let state = service::state();
    let network = if firewall::is_public_now() {
        "Windows calls the network that you use now public, so choose Yes if it is your own."
    } else {
        "The network that you use now is private, so No is enough here."
    };
    let Some(public) = dialog::ask(&format!(
        "Tether will be installed in Program Files.\n\n\
         Should other devices also reach it on public networks? Only paired devices get in.\n\n\
         {network}"
    )) else {
        return Ok(());
    };
    let service = if state == State::Absent {
        let Some(service) = dialog::ask(
            "Should paired devices also reach this device before you sign in, and see the lock \
             screen and permission prompts?\n\n\
             Tether then runs as a Windows service with full rights. You can change this at any \
             time in Tether.",
        ) else {
            return Ok(());
        };
        service
    } else {
        false
    };
    if !quit_windows() {
        return Ok(());
    }
    let mut line = format!("install --now --user {}", rights::own_user()?);
    for (on, option) in [(public, " --public"), (service, " --service")] {
        if on {
            line.push_str(option);
        }
    }
    let done = dialog::as_administrator(&std::env::current_exe()?, &line)?;
    match done {
        // The window must not get administrator rights just because this program has them.
        Outcome::Done if rights::is_elevated() => dialog::tell("Tether is installed."),
        Outcome::Done => {
            std::process::Command::new(folder()?.join(PROGRAM)).spawn()?;
        }
        Outcome::Refused => dialog::tell("Nothing was changed."),
        Outcome::Failed => std::process::exit(1),
    }
    Ok(())
}

/// Asks all windows to quit. Returns false if one is still there after a while.
pub fn quit() -> bool {
    let start = Instant::now();
    while tray::quit_running() {
        if start.elapsed() > QUIT_LIMIT {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    true
}

/// Two copies cannot both wait for other devices. Returns false if the user gives up.
fn quit_windows() -> bool {
    loop {
        if quit() {
            return true;
        }
        if !dialog::confirm("Tether is still open. Quit it beside the clock, then choose OK.") {
            return false;
        }
    }
}

/// `tether uninstall`
pub fn uninstall(mut arguments: Arguments) -> Result<()> {
    let now = arguments.flag("--now");
    let driver = arguments.flag("--driver");
    arguments.end()?;
    if now {
        return shown(uninstall_now(driver));
    }
    shown((|| {
        if !is_installed_copy() {
            return Err("this copy is not installed. Remove Tether in Windows' settings".into());
        }
        if msi::is_installed() {
            return Err("remove Tether in Windows' settings, in the list of apps".into());
        }
        let question = "Remove Tether from this device?\n\n\
             The paired devices of each user are kept, in case it comes back.";
        if !dialog::confirm(question) {
            return Ok(());
        }
        let driver = monitor::is_installed()
            && match dialog::ask(
                "Also remove the display driver, which the second monitor needs? Choose No if \
                 another program uses it.",
            ) {
                Some(driver) => driver,
                None => return Ok(()),
            };
        if !quit_windows() {
            return Ok(());
        }
        let line = if driver {
            "uninstall --now --driver"
        } else {
            "uninstall --now"
        };
        let done = dialog::as_administrator(&std::env::current_exe()?, line)?;
        if done == Outcome::Refused {
            dialog::tell("Nothing was changed.");
        }
        Ok(())
    })())
}

/// `tether browsers let-in`, for our own use after Windows has asked.
pub fn browsers(mut arguments: Arguments) -> Result<()> {
    let action = arguments.next();
    arguments.end()?;
    if action.as_deref() != Some("let-in") {
        return Err("see tether help".into());
    }
    shown((|| {
        need_administrator()?;
        Ok(firewall::let_browsers_in(&std::env::current_exe()?)?)
    })())
}

pub fn browsers_are_let_in() -> bool {
    std::env::current_exe().is_ok_and(|program| firewall::lets_browsers_in(&program))
}

/// `tether service ...`
pub fn service(mut arguments: Arguments) -> Result<()> {
    let action = arguments.next().unwrap_or_default();
    let user: Option<String> = arguments.value("--user")?;
    arguments.end()?;
    match action.as_str() {
        "run" => service::run(),
        "" => {
            println!(
                "{}",
                match service::state() {
                    State::Running => "The service is running.",
                    State::Stopped => "The service is installed, but not running.",
                    State::Absent => "The service is not installed.",
                }
            );
            Ok(())
        }
        // The rest is for our own use, after Windows has asked.
        "add" => shown(add_service(user.as_deref())),
        "remove" => shown(need_administrator().and_then(|()| remove_service())),
        "trust" => shown(trust(user.as_deref())),
        "show-code" => shown(show_code()),
        other => Err(format!("{other} is not understood; see tether help").into()),
    }
}

// ---- With administrator rights ----

fn user_store() -> Result<Store> {
    let folder = rights::known_folder(&FOLDERID_LocalAppData)?.join("Tether");
    Ok(Store::existing(folder))
}

/// The keys to hand to the agent.
struct Handover {
    from: Store,
    devices: Vec<Device>,
}

/// Reads the user's keys, and asks about every device that would be new to the agent.
///
/// Any program of the user could have put a device on their list. With the service, that device
/// would control this machine's permission prompts, and so everything. Normal programs can press
/// no buttons in a window with administrator rights, so the answer is the user's own.
fn ask_for_handover(user: Option<&str>) -> Result<Handover> {
    if user != Some(rights::own_user()?.as_str()) {
        return Err(
            "the keys belong to the user who asked. Make that user an administrator, or sign in \
             as one and turn this on there"
                .into(),
        );
    }
    let from = user_store()?;
    let own = from
        .id()?
        .ok_or("Tether has no keys yet. Open it once, then try again")?;
    // A folder that is not there yet knows nobody.
    let known = match vault::open() {
        Ok(folder) => {
            let agent = vault::store(&folder);
            if agent.id()? == Some(own) {
                agent.devices()?
            } else {
                Vec::new()
            }
        }
        Err(vault::VaultError::Io(_, e)) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error.into()),
    };
    let devices = vault::new_devices(&from.devices()?, &known, Some(own));
    if devices.len() > MAX_NEW_DEVICES {
        return Err(format!(
            "there are more than {MAX_NEW_DEVICES} new devices. Forget those that you do not use"
        )
        .into());
    }
    if !devices.is_empty()
        && !dialog::confirm(&format!(
            "These devices will be able to see and control this one completely, with the lock \
             screen and permission prompts:\n\n{}\nChoose Cancel if one of them is not yours.",
            vault::describe(&devices)
        ))
    {
        return Err("Nothing was changed".into());
    }
    Ok(Handover { from, devices })
}

fn no_undo() -> Undo {
    Box::new(|| {})
}

/// Takes one of the steps that concern the service.
fn take_service_step(step: Step, program: &Path, keys: Option<&Handover>) -> Result<Undo> {
    let registered = service::state() != State::Absent;
    // What was there before stays if something fails.
    let if_new = |undo: fn()| -> Undo {
        if registered {
            no_undo()
        } else {
            Box::new(undo)
        }
    };
    Ok(match step {
        Step::Keys => {
            let keys = keys.ok_or("there are no keys")?;
            let folder = vault::create()?;
            vault::store(&folder).take_over(&keys.from, &keys.devices)?;
            if_new(|| {
                let _ = vault::delete();
            })
        }
        Step::Attention => {
            registry::allow_attention()?;
            if_new(|| {
                let _ = registry::restore_attention();
            })
        }
        Step::RegisterService => {
            let folder = program.parent().ok_or("this program has no folder")?;
            if !rights::is_safe_program_folder(folder)? {
                return Err("normal users can change Tether's folder".into());
            }
            service::register(program)?;
            if_new(|| {
                let _ = service::unregister();
            })
        }
        Step::StartService => {
            service::start()?;
            Box::new(|| {
                let _ = service::stop();
            })
        }
        Step::StopService => {
            service::stop()?;
            Box::new(|| {
                let _ = service::start();
            })
        }
        _ => return Err("this step does not concern the service".into()),
    })
}

fn install_now(choices: Choices, user: Option<&str>) -> Result<()> {
    need_administrator()?;
    let kit = kit()?;
    if msi::is_installed() {
        return Err("Tether was installed from its .msi file".into());
    }
    let folder = folder()?;
    if kit.canonicalize()? == folder.canonicalize().unwrap_or_default() {
        return Err("this copy is installed already".into());
    }
    let program = folder.join(PROGRAM);
    let keys = if choices.service {
        Some(ask_for_handover(user)?)
    } else {
        None
    };
    let state = service::state();
    let steps = plan::install(choices, state != State::Absent, state == State::Running);
    let is_update = program.exists();
    files::tidy(&folder);
    let result = plan::run(&steps, |step| -> Result<Undo> {
        Ok(match step {
            Step::Files => {
                let replaced = files::copy(&kit, &folder)?;
                Box::new(move || replaced.undo())
            }
            Step::Shortcut => {
                let link = shortcut()?;
                make_shortcut(&link, &program)?;
                if is_update {
                    no_undo()
                } else {
                    Box::new(move || {
                        let _ = std::fs::remove_file(link);
                    })
                }
            }
            Step::Firewall { public } => {
                let before = firewall::allow(&program, public)?;
                let program = program.clone();
                Box::new(move || {
                    let _ = firewall::restore(&program, before);
                })
            }
            Step::AppList => {
                registry::add_app(&program, size_kb(&folder))?;
                if is_update {
                    no_undo()
                } else {
                    Box::new(|| {
                        let _ = registry::remove_app();
                    })
                }
            }
            step => take_service_step(step, &program, keys.as_ref())?,
        })
    });
    files::tidy(&folder);
    explained(result)
}

fn explained(result: std::result::Result<(), (Step, Box<dyn std::error::Error>)>) -> Result<()> {
    result.map_err(|(step, error)| {
        let doing = match step {
            Step::StopService => "stopping the service",
            Step::Files => "copying the files",
            Step::Shortcut => "making the entry in the Start menu",
            Step::Firewall { .. } => "changing the firewall",
            Step::AppList => "making the entry in the list of apps",
            Step::Keys => "preparing the keys",
            Step::Attention => "allowing Ctrl+Alt+Del",
            Step::RegisterService => "adding the service",
            Step::StartService => "starting the service",
        };
        format!("Everything is as it was before, because {doing} failed: {error}").into()
    })
}

fn size_kb(folder: &Path) -> u32 {
    let size = |file| std::fs::metadata(folder.join(file)).map_or(0, |m| m.len());
    (files::KIT.into_iter().map(size).sum::<u64>() / 1024) as u32
}

fn add_service(user: Option<&str>) -> Result<()> {
    need_administrator()?;
    let program = service::own_program()?;
    let keys = ask_for_handover(user)?;
    explained(plan::run(&plan::service(), |step| {
        take_service_step(step, &program, Some(&keys))
    }))
}

/// Lets the agent know devices that the user has paired since.
fn trust(user: Option<&str>) -> Result<()> {
    need_administrator()?;
    let keys = ask_for_handover(user)?;
    vault::store(&vault::open()?).take_over(&keys.from, &keys.devices)?;
    Ok(())
}

fn remove_service() -> Result<()> {
    service::unregister()?;
    registry::restore_attention()?;
    vault::delete()?;
    Ok(())
}

/// Goes on after an error, so that as much as possible is removed.
fn uninstall_now(driver: bool) -> Result<()> {
    need_administrator()?;
    let folder = folder()?;
    let mut problems = Vec::new();
    let mut attempt = |what: &str, result: Result<()>| {
        if let Err(error) = result {
            problems.push(format!("{what}: {error}"));
        }
    };
    if driver {
        let removed = monitor::uninstall(&monitor::driver_folder());
        attempt("Display driver", removed.map_err(Into::into));
    }
    attempt("Service", service::unregister());
    attempt(
        "Ctrl+Alt+Del",
        registry::restore_attention().map_err(Into::into),
    );
    attempt("Keys of the service", vault::delete().map_err(Into::into));
    attempt("Firewall", firewall::remove().map_err(Into::into));
    attempt("Start menu", remove_shortcut());
    crate::autostart::remove_for_all();
    let in_use = files::delete(&folder);
    let later = in_use.iter().try_for_each(|path| files::delete_later(path));
    attempt("Files", later.map_err(Into::into));
    attempt("List of apps", registry::remove_app().map_err(Into::into));
    if problems.is_empty() {
        dialog::tell(
            "Tether was removed. Windows deletes this program itself when it starts next time.",
        );
        Ok(())
    } else {
        Err(format!("Not everything was removed.\n\n{}", problems.join("\n")).into())
    }
}

fn shortcut() -> windows::core::Result<PathBuf> {
    Ok(rights::known_folder(&FOLDERID_CommonPrograms)?.join("Tether.lnk"))
}

fn make_shortcut(link: &Path, program: &Path) -> windows::core::Result<()> {
    // SAFETY: standard COM creation and calls on live objects, with strings that outlive them.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        shell.SetPath(&HSTRING::from(program))?;
        if let Some(folder) = program.parent() {
            shell.SetWorkingDirectory(&HSTRING::from(folder))?;
        }
        shell.SetDescription(w!("View and control your other device"))?;
        shell
            .cast::<IPersistFile>()?
            .Save(&HSTRING::from(link), true)
    }
}

fn remove_shortcut() -> Result<()> {
    match std::fs::remove_file(shortcut()?) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// Gets a pairing code from the agent and shows it. It never passes through a normal program,
/// since any of those could use it to pair a device of its own.
fn show_code() -> Result<()> {
    use crate::agent::message::{Answer, Request};
    use crate::agent::pipe::{Kind, ask};
    const LIFETIME: Duration = Duration::from_secs(120);

    need_administrator()?;
    let runtime = tokio::runtime::Runtime::new()?;
    let ask = |request| runtime.block_on(ask(Kind::Administrator, &request));
    let attempts = |answer: &std::result::Result<Answer, _>| match answer {
        Ok(Answer::Status(status)) => Some(status.paired.number),
        _ => None,
    };
    // The administrator's pipe also tells how things are, so one identity check covers both.
    let status = ask(Request::Status);
    let before = attempts(&status);
    let Answer::Pin(pin) = ask(Request::ShowPin)? else {
        return Err("Tether's service gave no code".into());
    };
    let qr = match status {
        Ok(Answer::Status(status)) => Offer {
            id: status.id,
            pin: pin.parse()?,
            addresses: net::own_addresses()
                .into_iter()
                .map(|ip| (ip, net::PORT).into())
                .collect(),
        }
        .text(),
        _ => String::new(),
    };
    let closer = dialog::Closer::default();
    let over = Arc::new(AtomicBool::new(false));
    let shown = std::thread::scope(|scope| {
        scope.spawn(|| {
            let start = Instant::now();
            while !closer.is_closed() {
                std::thread::sleep(Duration::from_millis(500));
                let used = attempts(&ask(Request::Status)).is_some_and(|n| Some(n) != before);
                if used || start.elapsed() > LIFETIME {
                    over.store(true, Relaxed);
                    closer.close();
                }
            }
        });
        if window::code::show_alone(&pin, &qr, over.clone()).is_ok() {
            closer.is_over();
            return Ok(());
        }
        // Without a picture, if this graphics driver has no window for it.
        let (first, second) = pin.split_at_checked(3).unwrap_or((&pin, ""));
        dialog::show_secret(
            &format!(
                "Pairing code:   {first} {second}\n\n\
                 Type it on the other device within two minutes. That device will then be able \
                 to control this one completely."
            ),
            &closer,
        )
    });
    // Closing the box withdraws the code.
    let _ = ask(Request::HidePin);
    Ok(shown?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::STGM_READ;

    #[test]
    fn this_is_a_portable_copy() {
        assert!(!is_installed_copy());
        assert!(folder().unwrap().ends_with("Program Files\\Tether"));
        assert!(kit().is_err());
    }

    #[test]
    fn nothing_happens_without_administrator_rights() {
        // Someone may run the tests as an administrator. Then this must not go on.
        if rights::is_elevated() {
            return;
        }
        for result in [
            install_now(Choices::default(), None),
            uninstall_now(false),
            add_service(None),
            trust(None),
            show_code(),
        ] {
            assert!(result.unwrap_err().to_string().contains("administrator"));
        }
    }

    #[test]
    fn another_administrator_does_not_get_the_keys_of_a_user() {
        for user in [None, Some("S-1-5-21-1-2-3-1001")] {
            assert!(ask_for_handover(user).is_err());
        }
    }

    #[test]
    fn a_shortcut_leads_to_the_program() {
        let link = std::env::temp_dir().join(format!("tether-{}.lnk", std::process::id()));
        let program = std::env::current_exe().unwrap();
        make_shortcut(&link, &program).unwrap();
        let mut path = [0; 520];
        // SAFETY: standard COM calls on live objects, and a buffer that states its size.
        unsafe {
            let shell: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            let file: IPersistFile = shell.cast().unwrap();
            file.Load(&HSTRING::from(link.as_path()), STGM_READ)
                .unwrap();
            shell.GetPath(&mut path, std::ptr::null_mut(), 0).unwrap();
        }
        let end = path.iter().position(|&c| c == 0).unwrap();
        let found = PathBuf::from(String::from_utf16_lossy(&path[..end]));
        std::fs::remove_file(&link).unwrap();
        assert_eq!(
            found.canonicalize().unwrap(),
            program.canonicalize().unwrap()
        );
    }
}
