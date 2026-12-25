//! Which relative paths may be created on this machine.

/// Explorer takes no longer ones from another program: 260 with the zero at the end.
const MAX_PATH: usize = 259;
const MAX_NAME: usize = 255;

/// Whether `path` is relative and stays inside the folder it is put in, and whether Windows takes
/// every name in it literally: no drives, no other data streams, no devices such as `NUL`, and no
/// ending that Windows would drop.
pub fn is_safe(path: &str) -> bool {
    path.encode_utf16().count() <= MAX_PATH && path.split('\\').all(is_safe_name)
}

fn is_safe_name(name: &str) -> bool {
    let bad = |c: char| c < ' ' || matches!(c, '<' | '>' | ':' | '"' | '/' | '|' | '?' | '*');
    !name.is_empty()
        && !name.ends_with(['.', ' '])
        && !name.contains(bad)
        && name.encode_utf16().count() <= MAX_NAME
        && !is_device(name)
}

/// `nul.txt` is as much a device as `NUL` is.
fn is_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let stem = stem.to_uppercase();
    let numbered = |prefix| {
        stem.strip_prefix(prefix).is_some_and(|rest: &str| {
            let mut rest = rest.chars();
            matches!(rest.next(), Some('0'..='9' | '¹' | '²' | '³')) && rest.next().is_none()
        })
    };
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || numbered("COM")
        || numbered("LPT")
}

#[cfg(test)]
mod tests {
    use super::is_safe;

    #[test]
    fn ordinary_names_pass() {
        for path in [
            "a.txt",
            "Folder\\Unterordner\\Bericht 2026 (final).tar.gz",
            ".gitignore",
            " leading space",
            "日本語\\файл",
            "console.log",
            "com10",
            "company",
            "null",
            "a..b",
        ] {
            assert!(is_safe(path), "{path}");
        }
        assert!(is_safe(&format!("a\\{}", "b".repeat(255))));
    }

    #[test]
    fn dangerous_names_do_not() {
        for path in [
            "",
            "\\a",
            "\\\\server\\share\\a",
            "\\\\?\\C:\\a",
            "a\\",
            "a\\\\b",
            "C:\\a",
            "C:a",
            "a.txt:hidden",
            "a.txt::$DATA",
            ".",
            "..",
            "..\\a",
            "a\\..\\..\\b",
            "a\\.\\b",
            "../a",
            "a/b",
            "a.",
            "a ",
            "a\\b. .\\c",
            "... ",
            "NUL",
            "nul.txt",
            "a\\con",
            "Aux.tar.gz",
            "com1",
            "COM¹.txt",
            "lpt9 .x",
            "conin$",
            "a*",
            "a?",
            "a\0b",
            "a\nb",
            "a|b",
            "\"a\"",
        ] {
            assert!(!is_safe(path), "{path:?}");
        }
        assert!(!is_safe(&"a".repeat(256)));
        assert!(!is_safe(&"a\\".repeat(130)));
    }
}
