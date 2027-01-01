//! As much of HTTP/1.1 as a browser needs to load one page and send two kinds of requests. One
//! request per connection. Everything that arrives is from strangers.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

const MAX_HEAD: usize = 8 << 10;
/// A browser's offer has about 10 kB.
const MAX_BODY: usize = 64 << 10;

/// A connection that ends at its deadline, however slowly the other side sends.
pub struct Timed {
    stream: TcpStream,
    deadline: Instant,
}

impl Timed {
    pub fn new(stream: TcpStream, limit: Duration) -> Self {
        Self {
            stream,
            deadline: Instant::now() + limit,
        }
    }

    /// For the answer, since finding it may have taken a while.
    pub fn allow(&mut self, limit: Duration) {
        self.deadline = Instant::now() + limit;
    }

    fn left(&self) -> io::Result<Option<Duration>> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(Some(left))
    }
}

impl Read for Timed {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.stream.set_read_timeout(self.left()?)?;
        self.stream.read(buffer)
    }
}

impl Write for Timed {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.stream.set_write_timeout(self.left()?)?;
        self.stream.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub path: String,
    headers: Vec<(String, String)>,
    pub body: String,
}

impl Request {
    /// `None` if this is not a request that a browser would send to us.
    pub fn read(stream: &mut impl Read) -> Option<Self> {
        let mut bytes = Vec::new();
        let mut buffer = [0; 4096];
        let end = loop {
            if let Some(end) = find(&bytes, b"\r\n\r\n") {
                break end;
            }
            if bytes.len() > MAX_HEAD {
                return None;
            }
            let count = stream.read(&mut buffer).ok().filter(|&count| count > 0)?;
            bytes.extend(&buffer[..count]);
        };
        let head = std::str::from_utf8(&bytes[..end]).ok()?;
        let mut lines = head.split("\r\n");
        let mut first = lines.next()?.split(' ');
        let (method, path, version) = (first.next()?, first.next()?, first.next()?);
        if version != "HTTP/1.1" || first.next().is_some() {
            return None;
        }
        let headers = lines
            .map(|line| {
                let (name, value) = line.split_once(':')?;
                Some((name.to_ascii_lowercase(), value.trim().to_string()))
            })
            .collect::<Option<Vec<_>>>()?;
        let mut request = Self {
            method: method.into(),
            path: path.into(),
            headers,
            body: String::new(),
        };
        if request.header("transfer-encoding").is_some() {
            return None;
        }
        let len = match request.header("content-length") {
            Some(len) => len.parse().ok().filter(|&len| len <= MAX_BODY)?,
            None => 0,
        };
        let mut body = bytes.split_off(end + 4);
        while body.len() < len {
            let count = stream.read(&mut buffer).ok().filter(|&count| count > 0)?;
            body.extend(&buffer[..count]);
        }
        body.truncate(len);
        request.body = String::from_utf8(body).ok()?;
        Some(request)
    }

    /// The value, if the header is there exactly once.
    pub fn header(&self, name: &str) -> Option<&str> {
        let mut all = self.headers.iter().filter(|(other, _)| other == name);
        let (_, value) = all.next()?;
        all.next().is_none().then_some(value)
    }

    pub fn cookie(&self, name: &str) -> Option<&str> {
        let all = self.header("cookie")?.split(';');
        let mut pairs = all.filter_map(|pair| pair.trim().split_once('='));
        pairs.find(|(other, _)| *other == name).map(|(_, v)| v)
    }

    /// Whether our own page sent this, and not another website behind its visitor's back.
    pub fn is_from_our_page(&self) -> bool {
        let (Some(host), Some(origin)) = (self.header("host"), self.header("origin")) else {
            return false;
        };
        origin.strip_prefix("https://") == Some(host) && self.header("x-tether").is_some()
    }
}

fn find(all: &[u8], part: &[u8]) -> Option<usize> {
    all.windows(part.len()).position(|window| window == part)
}

pub struct Response {
    pub status: u16,
    pub kind: &'static str,
    pub body: Vec<u8>,
    pub cookie: Option<String>,
}

impl Response {
    pub fn text(status: u16, text: impl Into<String>) -> Self {
        Self {
            status,
            kind: "text/plain; charset=utf-8",
            body: text.into().into_bytes(),
            cookie: None,
        }
    }

    pub fn page(kind: &'static str, body: &str) -> Self {
        Self {
            kind,
            ..Self::text(200, body)
        }
    }

    pub fn write(&self, stream: &mut impl Write) -> io::Result<()> {
        // Nothing from elsewhere runs on our page, and no other page may hold it.
        let mut head = format!(
            "HTTP/1.1 {} X\r\n\
             Content-Type: {}\r\n\
             Content-Length: {}\r\n\
             Connection: close\r\n\
             Cache-Control: no-store\r\n\
             Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; \
             connect-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'none'; \
             frame-ancestors 'none'\r\n\
             Cross-Origin-Opener-Policy: same-origin\r\n\
             Cross-Origin-Resource-Policy: same-origin\r\n\
             Referrer-Policy: no-referrer\r\n\
             X-Content-Type-Options: nosniff\r\n",
            self.status,
            self.kind,
            self.body.len()
        );
        if let Some(cookie) = &self.cookie {
            head += &format!("Set-Cookie: {cookie}\r\n");
        }
        head += "\r\n";
        stream.write_all(head.as_bytes())?;
        stream.write_all(&self.body)?;
        stream.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn read(text: &str) -> Option<Request> {
        Request::read(&mut text.as_bytes())
    }

    #[test]
    fn a_request_is_read_whole_however_it_arrives() {
        struct Slow<'a>(&'a [u8]);
        impl Read for Slow<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                let Some((first, rest)) = self.0.split_first() else {
                    return Ok(0);
                };
                (buffer[0], self.0) = (*first, rest);
                Ok(1)
            }
        }
        let text = "POST /pair HTTP/1.1\r\nHost: a:1\r\nCookie: x=1; t=ab\r\n\
                    Content-Length: 5\r\n\r\nhello and more";
        let request = Request::read(&mut Slow(text.as_bytes())).unwrap();
        assert_eq!(Some(&request), read(text).as_ref());
        assert_eq!(
            (request.method.as_str(), request.body.as_str()),
            ("POST", "hello")
        );
        assert_eq!(request.cookie("t"), Some("ab"));
        assert_eq!(request.cookie("y"), None);
    }

    #[test]
    fn only_our_own_page_may_ask() {
        let asks = |headers: &str| {
            read(&format!("POST / HTTP/1.1\r\n{headers}\r\n"))
                .unwrap()
                .is_from_our_page()
        };
        assert!(asks("Host: a:1\r\nOrigin: https://a:1\r\nX-Tether: 1\r\n"));
        for bad in [
            "Host: a:1\r\nOrigin: https://evil.example\r\nX-Tether: 1\r\n",
            "Host: a:1\r\nOrigin: http://a:1\r\nX-Tether: 1\r\n",
            "Host: a:1\r\nOrigin: null\r\nX-Tether: 1\r\n",
            "Host: a:1\r\nOrigin: https://a:1\r\n",
            "Host: a:1\r\nX-Tether: 1\r\n",
            "Host: a:1\r\nOrigin: https://a:1\r\nOrigin: https://b\r\nX-Tether: 1\r\n",
        ] {
            assert!(!asks(bad), "{bad}");
        }
    }

    #[test]
    fn what_is_too_large_or_odd_is_dropped() {
        for bad in [
            "",
            "GET /",
            "GET / HTTP/1.1\r\n",
            "GET / HTTP/2\r\n\r\n",
            "GET /  HTTP/1.1\r\n\r\n",
            "GET / HTTP/1.1\r\nno colon\r\n\r\n",
            "POST / HTTP/1.1\r\nContent-Length: 99999999\r\n\r\n",
            "POST / HTTP/1.1\r\nContent-Length: -1\r\n\r\n",
            "POST / HTTP/1.1\r\nContent-Length: 9\r\n\r\nshort",
            "POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
        ] {
            assert_eq!(read(bad), None, "{bad}");
        }
        assert_eq!(
            read(&format!(
                "GET / HTTP/1.1\r\nA: {}",
                "b".repeat(MAX_HEAD * 2)
            )),
            None
        );
    }

    proptest! {
        #[test]
        fn any_bytes_can_be_read(bytes in prop::collection::vec(any::<u8>(), 0..600)) {
            let _ = Request::read(&mut &bytes[..]);
        }

        #[test]
        fn any_head_can_be_read(text in "(GET|POST) /[ -~]{0,20} HTTP/1.1\r\n([a-zA-Z-]{1,16}: ?[ -~]{0,20}\r\n){0,5}\r\n.{0,20}") {
            let _ = read(&text);
        }
    }
}
