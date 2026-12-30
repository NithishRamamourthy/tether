use super::*;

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
}
