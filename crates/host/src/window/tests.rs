use super::*;
use crate::{Options, serve_window};
use net::media::Role;
use net::{Device, Event, Node, Store, control};
use proto::wire::{Control, PadChange, Report, Start, VideoCodec};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

fn key(scan: u8, extended: bool, down: bool) -> InputEvent {
    InputEvent::Key {
        scan,
        extended,
        down,
    }
}

#[test]
fn keys_of_windows_itself_stay_out() {
    let mut held = Held::default();
    for scan in WIN {
        assert!(!held.stays(key(scan, true, true)));
        assert!(held.stays(key(scan, true, false)));
    }
    assert!(held.stays(key(TAB, false, true)));
    // Either Alt key.
    for extended in [false, true] {
        assert!(held.stays(key(ALT, extended, true)));
        for scan in [TAB, ESC, F4] {
            assert!(!held.stays(key(scan, false, true)));
        }
        assert!(held.stays(key(0x1e, false, true)));
        assert!(held.stays(key(ALT, extended, false)));
        assert!(held.stays(key(TAB, false, true)));
    }
    assert!(held.stays(key(CTRL, false, true)));
    assert!(!held.stays(key(ESC, false, true)));
    assert!(held.stays(key(0x2e, false, true)), "Ctrl+C");
    assert!(held.stays(InputEvent::Text('a')));
    let change = PadChange::Buttons(1);
    assert!(!held.stays(InputEvent::Pad { pad: 0, change }));
}

extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: passes on what Windows gave us.
    unsafe { DefWindowProcW(window, message, w, l) }
}

/// A window on a thread of its own, which takes no focus.
fn window() -> (Window, std::sync::mpsc::Sender<()>) {
    let (say, said) = std::sync::mpsc::channel();
    let (close, closing) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        // SAFETY: the class and the window have valid names and a valid procedure, and the
        // window is used only on this thread.
        unsafe {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(procedure),
                lpszClassName: w!("tether-host-test"),
                ..Default::default()
            });
            let window = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("tether-host-test"),
                w!("Tether test"),
                WS_POPUP,
                40,
                40,
                320,
                240,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
            say.send(Window(window.0 as u64)).unwrap();
            let mut message = MSG::default();
            while closing.try_recv() == Err(std::sync::mpsc::TryRecvError::Empty) {
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&message);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = DestroyWindow(window);
        }
    });
    (said.recv().unwrap(), close)
}

/// The whole way over the network, without input.
#[tokio::test(flavor = "multi_thread")]
async fn a_window_is_streamed_until_it_closes() {
    // As the whole program is. Another test may have done it already.
    let _ = media::process::prepare();
    let node = |name: &str| {
        let folder =
            std::env::temp_dir().join(format!("tether-host-window-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let store = Store::with_key(folder, &[7; 32]).unwrap();
        Node::bind(([127, 0, 0, 1], 0).into(), name, store).unwrap()
    };
    let ((pc, mut events), (other, _)) = (node("pc"), node("other"));
    for (a, b) in [(&pc, &other), (&other, &pc)] {
        let (id, name) = (b.id(), "other".into());
        a.store().trust(Device { id, name }).unwrap();
    }
    let mut viewer = other
        .connect(&[pc.address().unwrap()], pc.id())
        .await
        .unwrap();
    let Some(Event::Connected(host)) = events.recv().await else {
        panic!("no session");
    };
    let (window, close) = window();
    let options = Options {
        view_only: true,
        ..Default::default()
    };
    let share = WindowShare {
        window,
        sound: false,
    };
    let served = tokio::spawn(serve_window(host, options, share));
    let start = Start {
        codec: VideoCodec::Hevc,
        max_fps: 60,
        max_mbps: 10,
        audio: true,
        second_monitor: None,
        match_display: None,
    };
    control::send(&mut viewer.control.0, &Control::Start(start))
        .await
        .unwrap();
    let port = loop {
        match control::receive(&mut viewer.control.1).await.unwrap() {
            Control::Started { port } => break port,
            Control::Failed(why) => panic!("{why}"),
            _ => {}
        }
    };
    let (sender, mut receiver) = net::media::open(&viewer, Role::Viewer, Some(port)).unwrap();
    let header = tokio::task::spawn_blocking(move || {
        let mut assembler = stream::assembler::Assembler::new();
        receiver.set_timeout(Duration::from_millis(20)).unwrap();
        let mut payload = Vec::new();
        let since = Instant::now();
        while since.elapsed() < Duration::from_secs(15) {
            let time = since.elapsed().as_micros() as _;
            payload.clear();
            let report = Report {
                time,
                broken: Some(0),
                ..Default::default()
            };
            report.write(&mut payload);
            sender.send(proto::packet::Kind::Report, &payload).unwrap();
            if let Ok(Some(packet)) = receiver.receive()
                && packet.kind == proto::packet::Kind::Video
                && let Some(frame) = assembler.push(packet.payload, Instant::now()).pop()
            {
                return frame.header;
            }
        }
        panic!("no picture");
    })
    .await
    .unwrap();
    assert_eq!((header.width, header.height), (320, 240));
    assert!(header.keyframe);
    drop(close);
    let why = loop {
        if let Control::Failed(why) = control::receive(&mut viewer.control.1).await.unwrap() {
            break why;
        }
    };
    assert_eq!(why, "the window was closed");
    viewer.connection.close(0u32.into(), b"");
    served.await.unwrap().unwrap();
}
