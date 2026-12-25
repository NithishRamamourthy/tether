//! From words such as `Ctrl+Shift+S` to the keys of Windows.

use windows::Win32::UI::Input::KeyboardAndMouse::*;

pub const ENTER: u16 = VK_RETURN.0;
pub const TAB: u16 = VK_TAB.0;

const LONGEST: usize = 60;

const MODIFIERS: [(&str, VIRTUAL_KEY); 7] = [
    ("ctrl", VK_CONTROL),
    ("control", VK_CONTROL),
    ("shift", VK_SHIFT),
    ("alt", VK_MENU),
    ("win", VK_LWIN),
    ("windows", VK_LWIN),
    ("altgr", VK_RMENU),
];

/// The names are written without spaces, `Page Up` is `pageup`.
const NAMED: [(&str, VIRTUAL_KEY); 66] = [
    ("enter", VK_RETURN),
    ("return", VK_RETURN),
    ("esc", VK_ESCAPE),
    ("escape", VK_ESCAPE),
    ("tab", VK_TAB),
    ("space", VK_SPACE),
    ("backspace", VK_BACK),
    ("delete", VK_DELETE),
    ("del", VK_DELETE),
    ("insert", VK_INSERT),
    ("ins", VK_INSERT),
    ("home", VK_HOME),
    ("end", VK_END),
    ("pageup", VK_PRIOR),
    ("pgup", VK_PRIOR),
    ("pagedown", VK_NEXT),
    ("pgdn", VK_NEXT),
    ("left", VK_LEFT),
    ("right", VK_RIGHT),
    ("up", VK_UP),
    ("down", VK_DOWN),
    ("printscreen", VK_SNAPSHOT),
    ("prtsc", VK_SNAPSHOT),
    ("pause", VK_PAUSE),
    ("capslock", VK_CAPITAL),
    ("numlock", VK_NUMLOCK),
    ("scrolllock", VK_SCROLL),
    ("menu", VK_APPS),
    ("numplus", VK_ADD),
    ("numminus", VK_SUBTRACT),
    ("nummultiply", VK_MULTIPLY),
    ("numdivide", VK_DIVIDE),
    ("numdecimal", VK_DECIMAL),
    ("playpause", VK_MEDIA_PLAY_PAUSE),
    ("mediaplaypause", VK_MEDIA_PLAY_PAUSE),
    ("nexttrack", VK_MEDIA_NEXT_TRACK),
    ("medianext", VK_MEDIA_NEXT_TRACK),
    ("previoustrack", VK_MEDIA_PREV_TRACK),
    ("mediaprevious", VK_MEDIA_PREV_TRACK),
    ("mediastop", VK_MEDIA_STOP),
    ("volumeup", VK_VOLUME_UP),
    ("volumedown", VK_VOLUME_DOWN),
    ("volumemute", VK_VOLUME_MUTE),
    ("mute", VK_VOLUME_MUTE),
    ("browserback", VK_BROWSER_BACK),
    ("browserforward", VK_BROWSER_FORWARD),
    ("plus", VK_OEM_PLUS),
    ("=", VK_OEM_PLUS),
    ("minus", VK_OEM_MINUS),
    ("-", VK_OEM_MINUS),
    ("comma", VK_OEM_COMMA),
    (",", VK_OEM_COMMA),
    ("period", VK_OEM_PERIOD),
    (".", VK_OEM_PERIOD),
    // Where these are on a US keyboard.
    (";", VK_OEM_1),
    ("semicolon", VK_OEM_1),
    ("/", VK_OEM_2),
    ("slash", VK_OEM_2),
    ("`", VK_OEM_3),
    ("backtick", VK_OEM_3),
    ("[", VK_OEM_4),
    ("\\", VK_OEM_5),
    ("backslash", VK_OEM_5),
    ("]", VK_OEM_6),
    ("'", VK_OEM_7),
    ("quote", VK_OEM_7),
];

/// The keys in the order in which they go down: modifiers, then at most one other.
pub fn parse(words: &str) -> Option<Vec<u16>> {
    if words.len() > LONGEST {
        return None;
    }
    let mut words = words.to_lowercase();
    words.retain(|c| c != ' ');
    // The plus key itself, as in `Ctrl++`.
    if words == "+" || words.ends_with("++") {
        words.pop();
        words.push_str("plus");
    }
    let parts: Vec<_> = words.split('+').collect();
    let (last, before) = parts.split_last()?;
    let mut keys = Vec::with_capacity(parts.len());
    for part in before {
        keys.push(modifier(part)?);
    }
    keys.push(modifier(last).or_else(|| other(last))?);
    let twice = (1..keys.len()).any(|i| keys[..i].contains(&keys[i]));
    (!twice && !is_reserved(&keys)).then_some(keys)
}

/// Windows ignores these two unless they come from a real keyboard.
fn is_reserved(keys: &[u16]) -> bool {
    let has = |key: VIRTUAL_KEY| keys.contains(&key.0);
    has(VK_CONTROL) && has(VK_MENU) && has(VK_DELETE) || keys == [VK_LWIN.0, u16::from(b'L')]
}

fn modifier(word: &str) -> Option<u16> {
    let found = MODIFIERS.iter().find(|(name, _)| *name == word);
    found.map(|(_, key)| key.0)
}

fn other(word: &str) -> Option<u16> {
    if let [letter] = word.as_bytes()
        && letter.is_ascii_alphanumeric()
    {
        // Windows numbers these keys as ASCII does.
        return Some(letter.to_ascii_uppercase().into());
    }
    if let Some((_, key)) = NAMED.iter().find(|(name, _)| *name == word) {
        return Some(key.0);
    }
    let number = |text: &str, highest: u16| {
        let plain = !text.starts_with('0') || text == "0";
        let digits = plain && text.bytes().all(|b| b.is_ascii_digit());
        let number = digits.then(|| text.parse::<u16>().ok()).flatten();
        number.filter(|number| *number <= highest)
    };
    if let Some(rest) = word.strip_prefix('f') {
        let number = number(rest, 24).filter(|number| *number > 0)?;
        return Some(VK_F1.0 + number - 1);
    }
    let rest = word.strip_prefix("num")?;
    Some(VK_NUMPAD0.0 + number(rest, 9)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usual_combinations_are_understood() {
        for (words, keys) in [
            ("Ctrl+Shift+S", vec![VK_CONTROL.0, VK_SHIFT.0, 0x53]),
            (" win + d ", vec![VK_LWIN.0, 0x44]),
            ("F5", vec![0x74]),
            ("F24", vec![0x87]),
            ("7", vec![0x37]),
            ("Num 7", vec![0x67]),
            ("Win", vec![VK_LWIN.0]),
            ("Alt+Shift", vec![VK_MENU.0, VK_SHIFT.0]),
            ("Ctrl++", vec![VK_CONTROL.0, VK_OEM_PLUS.0]),
            ("+", vec![VK_OEM_PLUS.0]),
            ("Ctrl+-", vec![VK_CONTROL.0, VK_OEM_MINUS.0]),
            ("Page Down", vec![VK_NEXT.0]),
            ("Volume Up", vec![VK_VOLUME_UP.0]),
            ("Ctrl+L", vec![VK_CONTROL.0, 0x4C]),
        ] {
            assert_eq!(parse(words), Some(keys), "{words}");
        }
    }

    #[test]
    fn everything_else_is_refused() {
        let long = "Ctrl+".repeat(1000);
        for words in [
            "",
            " ",
            "Ctrl+",
            "+S",
            "Ctrl+++",
            "A+B",
            "S+Ctrl",
            "Ctrl+Ctrl+A",
            "F0",
            "F25",
            "F05",
            "F+5",
            "F-1",
            "Num10",
            "Num",
            "hello",
            "ä",
            "Ctrl+ä",
            "Ctrl+\0",
            "Ctrl\nA",
            "Win+L",
            "Ctrl+Alt+Del",
            "Alt+Ctrl+Delete",
            &long,
        ] {
            assert_eq!(parse(words), None, "{words}");
        }
    }

    #[test]
    fn each_name_is_there_once() {
        let names = MODIFIERS.iter().chain(&NAMED).map(|(name, _)| name);
        let different: std::collections::BTreeSet<_> = names.collect();
        assert_eq!(different.len(), MODIFIERS.len() + NAMED.len());
    }
}
