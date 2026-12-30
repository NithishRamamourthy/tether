//! Lets the clipboard work while the service's agent shares this device. The work is done by
//! `tether clipboard`, a process with the rights of the user who is signed in.

use crate::service::launch;
use clipboard::{Helper, Task};
use net::media::Role;
use std::io::Write;
use tokio::sync::oneshot;

/// For the agent only: nobody else can start a process as somebody else.
pub fn clipboard() -> Helper {
    Helper::new(|task| {
        let program = std::env::current_exe()?;
        let (mut child, _) = launch::start_as_user(&program, "clipboard")?;
        let mut input = child
            .take_input()
            .ok_or_else(|| std::io::Error::other("no input"))?;
        // Not on the command line, which every program can read.
        writeln!(input, "{}", line(&task))?;
        // Closing it ends the process.
        Ok(Box::new(input))
    })
}

fn line(task: &Task) -> String {
    let role = match task.role {
        Role::Host => "host",
        Role::Viewer => "viewer",
    };
    let way = if task.view_only { "one" } else { "both" };
    format!("{role} {way} {}", task.invitation)
}

fn parse(line: &str) -> Option<Task> {
    let (role, rest) = line.trim_end().split_once(' ')?;
    let (way, invitation) = rest.split_once(' ')?;
    Some(Task {
        role: match role {
            "host" => Role::Host,
            "viewer" => Role::Viewer,
            _ => return None,
        },
        view_only: way != "both",
        invitation: invitation.into(),
    })
}

/// Shares the clipboard until the input or the connection ends.
pub fn run_clipboard() -> crate::Result<()> {
    let mut words = String::new();
    std::io::stdin().read_line(&mut words)?;
    let task = parse(&words).ok_or("what to do is missing")?;
    let (ended, input_ended) = oneshot::channel::<()>();
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
        drop(ended);
    });
    tokio::runtime::Runtime::new()?.block_on(async {
        let connection = net::local::join(&task.invitation).await?;
        let clipboard = clipboard::start_as_helper(&connection, task.role, task.view_only);
        tokio::select! {
            _ = connection.closed() => {}
            _ = input_ended => {}
        }
        clipboard.stop().await;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_survives_its_line() {
        for (role, view_only) in [(Role::Host, true), (Role::Viewer, false)] {
            let task = Task {
                role,
                view_only,
                invitation: "1 ab cd".into(),
            };
            let read = parse(&format!("{}\r\n", line(&task))).unwrap();
            assert!(matches!(
                (read.role, role),
                (Role::Host, Role::Host) | (Role::Viewer, Role::Viewer)
            ));
            assert_eq!(
                (read.view_only, read.invitation),
                (view_only, task.invitation)
            );
        }
        assert!(parse("host").is_none() && parse("guest both 1 a b").is_none());
    }
}
