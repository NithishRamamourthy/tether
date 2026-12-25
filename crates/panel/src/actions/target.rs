//! What an "Open" step names: a program with or without arguments, a file, a folder or a page.

use std::path::Path;

const LONGEST: usize = 2000;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Target {
    pub file: String,
    pub arguments: String,
    /// Where a program starts. Many look there for their own files.
    pub folder: Option<String>,
}

impl Target {
    /// Only a quoted program can have arguments. Without quotes, nobody could tell where a path
    /// with spaces ends, and Windows would guess.
    pub fn parse(words: &str) -> Option<Self> {
        let words = words.trim();
        if words.len() > LONGEST || words.chars().any(char::is_control) {
            return None;
        }
        let (file, arguments) = match words.strip_prefix('"') {
            None => (words, ""),
            Some(rest) => {
                let (file, arguments) = rest.split_once('"')?;
                if !arguments.is_empty() && !arguments.starts_with(' ') {
                    return None;
                }
                (file.trim(), arguments.trim())
            }
        };
        if file.is_empty() || file.contains('"') {
            return None;
        }
        let folder = match file.split_once(':') {
            Some((scheme, rest)) if scheme.len() > 1 => {
                let is_web = ["http", "https"]
                    .iter()
                    .any(|s| scheme.eq_ignore_ascii_case(s));
                let is_page = rest.strip_prefix("//").is_some_and(|rest| !rest.is_empty());
                if !is_web || !is_page || !arguments.is_empty() {
                    return None;
                }
                None
            }
            // `C:name` depends on where this process happens to be, and so does `a\b`.
            _ if Path::new(file).is_absolute() => {
                let parent = Path::new(file).parent();
                parent.and_then(Path::to_str).map(String::from)
            }
            Some(_) => return None,
            None if file.contains(['\\', '/']) || file == ".." || file == "." => return None,
            // A name such as `notepad`, which Windows finds. Not in the folder of this process.
            None => std::env::var("USERPROFILE").ok(),
        };
        Some(Self {
            file: file.into(),
            arguments: arguments.into(),
            folder,
        })
    }

    /// An address that this program has put together itself.
    pub fn address(address: String) -> Self {
        Self {
            file: address,
            arguments: String::new(),
            folder: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(words: &str) -> Option<(String, String)> {
        Target::parse(words).map(|t| (t.file, t.arguments))
    }

    #[test]
    fn programs_files_and_pages() {
        for (words, file, arguments) in [
            (r"D:\My Projects", r"D:\My Projects", ""),
            (r"C:\a b\x.exe -n", r"C:\a b\x.exe -n", ""),
            (
                r#" "C:\a b\x.exe" -n "c d" "#,
                r"C:\a b\x.exe",
                r#"-n "c d""#,
            ),
            (r#""C:\x.exe""#, r"C:\x.exe", ""),
            (r"\\server\share\a", r"\\server\share\a", ""),
            ("notepad", "notepad", ""),
            (r#""notepad.exe" a.txt"#, "notepad.exe", "a.txt"),
            (
                "https://example.com/?a=b&c",
                "https://example.com/?a=b&c",
                "",
            ),
            ("HTTP://example.com", "HTTP://example.com", ""),
        ] {
            let expected = Some((file.to_string(), arguments.to_string()));
            assert_eq!(parts(words), expected, "{words}");
        }
        let target = Target::parse(r"C:\a\x.exe").unwrap();
        assert_eq!(target.folder.as_deref(), Some(r"C:\a"));
    }

    #[test]
    fn everything_else_is_refused() {
        let long = format!(r"C:\{}", "a".repeat(LONGEST));
        for words in [
            "",
            "  ",
            "\"\"",
            "\" \" a",
            "\"C:\\x.exe",
            r#""C:\x.exe"-n"#,
            r#"C:\x".exe"#,
            "C:\\x\0.exe",
            "C:\\x\n.exe",
            r"C:x.exe",
            r"..\x.exe",
            "a/b",
            "..",
            "shell:startup",
            "javascript:alert(1)",
            "file:///C:/x.exe",
            "ms-settings:display",
            "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}",
            "http:",
            "https://",
            r#""https://example.com" -n"#,
            &long,
        ] {
            assert_eq!(parts(words), None, "{words}");
        }
    }
}
