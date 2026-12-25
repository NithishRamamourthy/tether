//! Valve's text format: names and values in quotes, and braces around what belongs together.

/// Deeper than any file of Steam that we read.
const DEEPEST: usize = 16;

#[derive(Debug, PartialEq)]
pub enum Vdf {
    Text(String),
    Group(Vec<(String, Vdf)>),
}

impl Vdf {
    /// Never fails: a file that ends too early or makes no sense gives what came before.
    pub fn parse(text: &str) -> Self {
        Self::Group(group(&mut Tokens(text), 0))
    }

    /// Steam writes names sometimes with capitals and sometimes without.
    pub fn get(&self, name: &str) -> Option<&Self> {
        let mut all = self.children().iter();
        all.find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, value)| value)
    }

    pub fn text(&self, name: &str) -> Option<&str> {
        self.get(name).and_then(Self::as_text)
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            Self::Group(_) => None,
        }
    }

    pub fn children(&self) -> &[(String, Self)] {
        match self {
            Self::Text(_) => &[],
            Self::Group(all) => all,
        }
    }
}

enum Token {
    Text(String),
    Open,
    Close,
}

struct Tokens<'a>(&'a str);

impl Iterator for Tokens<'_> {
    type Item = Token;

    fn next(&mut self) -> Option<Token> {
        loop {
            self.0 = self
                .0
                .trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
            match self.0.strip_prefix("//") {
                Some(comment) => self.0 = comment.split_once('\n').map_or("", |(_, rest)| rest),
                None => break,
            }
        }
        let first = self.0.chars().next()?;
        let rest = &self.0[first.len_utf8()..];
        match first {
            '{' | '}' => {
                self.0 = rest;
                Some(if first == '{' {
                    Token::Open
                } else {
                    Token::Close
                })
            }
            '"' => {
                self.0 = rest;
                Some(Token::Text(self.quoted()))
            }
            _ => {
                let ends = |c: char| c.is_whitespace() || matches!(c, '{' | '}' | '"');
                let (word, rest) = self.0.split_at(self.0.find(ends).unwrap_or(self.0.len()));
                self.0 = rest;
                Some(Token::Text(word.into()))
            }
        }
    }
}

impl Tokens<'_> {
    /// The rest of a text whose first quote is already gone.
    fn quoted(&mut self) -> String {
        let mut text = String::new();
        let mut letters = self.0.char_indices();
        while let Some((at, letter)) = letters.next() {
            match letter {
                '"' => {
                    self.0 = &self.0[at + 1..];
                    return text;
                }
                '\\' => match letters.next() {
                    Some((_, 'n')) => text.push('\n'),
                    Some((_, 't')) => text.push('\t'),
                    Some((_, other)) => text.push(other),
                    None => {}
                },
                other => text.push(other),
            }
        }
        self.0 = "";
        text
    }
}

fn group(tokens: &mut Tokens, depth: usize) -> Vec<(String, Vdf)> {
    let mut all = Vec::new();
    while let Some(Token::Text(name)) = tokens.next() {
        match tokens.next() {
            Some(Token::Text(value)) => all.push((name, Vdf::Text(value))),
            Some(Token::Open) if depth < DEEPEST => {
                all.push((name, Vdf::Group(group(tokens, depth + 1))));
            }
            Some(Token::Open) => {
                // Nothing after this can be trusted to be in its place.
                tokens.0 = "";
                break;
            }
            Some(Token::Close) | None => break,
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steams_files_are_understood() {
        let text = "\u{feff}// made by hand\n\"AppState\"\n{\n\t\"appid\"\t\t\"570\"\n\t\"name\" \
                    \"A \\\"B\\\" C:\\\\x\"\n\tplain word // here too\n\t\"more\" { \"a\" \"b\" }\n\
                    \t\"last\" \"1\"\n}\n";
        let all = Vdf::parse(text);
        let app = all.get("appstate").unwrap();
        assert_eq!(app.text("AppID"), Some("570"));
        assert_eq!(app.text("name"), Some(r#"A "B" C:\x"#));
        assert_eq!(app.text("plain"), Some("word"));
        assert_eq!(app.get("more").unwrap().text("a"), Some("b"));
        assert_eq!(app.text("last"), Some("1"));
        assert_eq!(app.text("more"), None);
    }

    #[test]
    fn broken_files_do_no_harm() {
        let deep = "\"a\"{".repeat(200_000);
        for text in [
            "",
            "{",
            "}",
            "\"",
            "\"a",
            "\"a\\",
            "\"a\" {",
            "\"a\" }",
            "{}{}",
            "\"a\" \"b",
            "//",
            "/",
            "\"ä\\€\" ü{",
            &deep,
        ] {
            let _ = Vdf::parse(text).children().len();
        }
        assert_eq!(Vdf::parse("\"a\" \"b\" {").text("a"), Some("b"));
    }
}
