//! The process behind a phone's panel, spoken to as the process that holds the connection does.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn it_answers_refuses_and_ends_with_its_input() {
    let folder = std::env::temp_dir().join(format!("tether-panel-test-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_tether"))
        .args(["panel", "--view-only"])
        .env("TETHER_FOLDER", &folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (mut input, mut output) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
    // Nothing here could do harm, even if it were not refused.
    for request in [r#"{"do":{"key":"none"}}"#, r#"{"watch":["keys"]}"#] {
        input
            .write_all(&(request.len() as u32).to_be_bytes())
            .unwrap();
        input.write_all(request.as_bytes()).unwrap();
    }
    let mut hear = || {
        let mut length = [0; 4];
        output.read_exact(&mut length).unwrap();
        let mut text = vec![0; u32::from_be_bytes(length) as usize];
        output.read_exact(&mut text).unwrap();
        String::from_utf8(text).unwrap()
    };
    assert!(hear().contains("viewing only"));
    assert!(hear().contains(r#""power":false"#));
    drop(input);
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(10), "it goes on");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::remove_dir_all(&folder).unwrap();
}
