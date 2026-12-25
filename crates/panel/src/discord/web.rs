//! The one thing for which we talk to discord.com: turning an approval into a sign-in, and
//! renewing it.

use serde::{Deserialize, Serialize};
use std::ffi::c_void;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::Win32::Networking::WinHttp::*;
use windows::core::{HSTRING, PCWSTR, w};

/// As the user has to enter it at Discord. Nothing ever listens there: the answer comes through
/// the pipe.
const REDIRECT: &str = "http://127.0.0.1";
const MAX_ANSWER: usize = 64 << 10;

/// Not printable, on purpose.
#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Tokens {
    pub access: String,
    pub refresh: String,
    /// Seconds since 1970.
    pub ends: u64,
}

impl Tokens {
    /// An hour early, so that it does not end while it is in use.
    pub fn is_old(&self) -> bool {
        self.ends < now() + 3600
    }

    #[cfg(test)]
    pub fn made_up(access: &str, refresh: &str) -> Self {
        Self {
            access: access.into(),
            refresh: refresh.into(),
            ends: now() + 7 * 24 * 3600,
        }
    }
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap_or(Duration::ZERO).as_secs()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Refusal {
    /// The approval or the old sign-in does not count any more.
    Grant,
    /// The ID and the secret do not belong together.
    Client,
    /// No answer, or none that makes sense.
    Unreachable,
}

/// Sends a form and returns the status and the answer. Tests bring their own.
pub(super) type Post = fn(&str) -> Option<(u32, Vec<u8>)>;

pub(super) enum Proof<'a> {
    Code(&'a str),
    Refresh(&'a str),
}

pub(super) fn exchange(
    post: Post,
    client: &str,
    secret: &str,
    proof: &Proof,
) -> Result<Tokens, Refusal> {
    let mut fields = vec![("client_id", client), ("client_secret", secret)];
    match proof {
        Proof::Code(code) => fields.extend([
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", REDIRECT),
        ]),
        Proof::Refresh(token) => {
            fields.extend([("grant_type", "refresh_token"), ("refresh_token", token)]);
        }
    }
    let (status, answer) = post(&form(&fields)).ok_or(Refusal::Unreachable)?;
    parse(status, &answer)
}

fn parse(status: u32, answer: &[u8]) -> Result<Tokens, Refusal> {
    #[derive(Deserialize)]
    struct Good {
        access_token: String,
        refresh_token: String,
        expires_in: u64,
    }
    #[derive(Deserialize)]
    struct Bad {
        error: String,
    }
    if status == 200 {
        let good: Good = serde_json::from_slice(answer).map_err(|_| Refusal::Unreachable)?;
        return Ok(Tokens {
            access: good.access_token,
            refresh: good.refresh_token,
            ends: now().saturating_add(good.expires_in),
        });
    }
    let word = serde_json::from_slice::<Bad>(answer).map(|bad| bad.error);
    match word.as_deref() {
        Ok("invalid_client") => Err(Refusal::Client),
        Ok("invalid_grant") => Err(Refusal::Grant),
        _ if status == 401 => Err(Refusal::Client),
        _ => Err(Refusal::Unreachable),
    }
}

fn form(fields: &[(&str, &str)]) -> String {
    let mut text = String::new();
    for (name, value) in fields {
        if !text.is_empty() {
            text.push('&');
        }
        text.push_str(name);
        text.push('=');
        for byte in value.bytes() {
            if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                text.push(byte.into());
            } else {
                text.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    text
}

/// A session, connection or request of WinHTTP.
struct Handle(*mut c_void);

impl Handle {
    fn new(handle: *mut c_void) -> Option<Self> {
        (!handle.is_null()).then_some(Self(handle))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: WinHTTP gave us this handle, and only this closes it.
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// To the one address that may learn the secret. WinHTTP checks its certificate, and we follow no
/// redirection to another.
pub(super) fn post(form: &str) -> Option<(u32, Vec<u8>)> {
    let headers = HSTRING::from("Content-Type: application/x-www-form-urlencoded\r\n");
    let length = u32::try_from(form.len()).ok()?;
    // SAFETY: the handles are used only while they are open, and close in reverse order. All
    // pointers are to live locals, with their true lengths, and WinHTTP is used without callbacks,
    // so it keeps none of them after a call.
    unsafe {
        let session = Handle::new(WinHttpOpen(
            w!("panel/1.0"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        WinHttpSetTimeouts(session.0, 5000, 5000, 10_000, 10_000).ok()?;
        let server = WinHttpConnect(session.0, w!("discord.com"), 443, 0);
        let server = Handle::new(server)?;
        let request = Handle::new(WinHttpOpenRequest(
            server.0,
            w!("POST"),
            w!("/api/oauth2/token"),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        WinHttpSetOption(
            Some(request.0),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes()),
        )
        .ok()?;
        WinHttpSendRequest(
            request.0,
            Some(&headers),
            Some(form.as_ptr().cast()),
            length,
            length,
            0,
        )
        .ok()?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).ok()?;
        let mut status = 0_u32;
        let mut size = size_of_val(&status) as u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &mut size,
            std::ptr::null_mut(),
        )
        .ok()?;
        let mut answer = Vec::new();
        let mut piece = [0_u8; 4096];
        loop {
            let mut read = 0;
            WinHttpReadData(
                request.0,
                piece.as_mut_ptr().cast(),
                piece.len() as u32,
                &mut read,
            )
            .ok()?;
            if read == 0 {
                return Some((status, answer));
            }
            answer.extend(&piece[..read as usize]);
            if answer.len() > MAX_ANSWER {
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_form_is_escaped() {
        let text = form(&[("a", "x&y=z"), ("redirect_uri", REDIRECT)]);
        assert_eq!(text, "a=x%26y%3Dz&redirect_uri=http%3A%2F%2F127.0.0.1");
    }

    #[test]
    fn answers_are_understood() {
        let good = br#"{"access_token":"a","refresh_token":"r","expires_in":604800,"scope":"x"}"#;
        let tokens = parse(200, good).ok().unwrap();
        assert_eq!(
            (tokens.access.as_str(), tokens.refresh.as_str()),
            ("a", "r")
        );
        assert!(!tokens.is_old());
        let refused = |status, text: &str| parse(status, text.as_bytes()).err();
        assert_eq!(refused(200, "{}"), Some(Refusal::Unreachable));
        assert_eq!(
            refused(400, r#"{"error":"invalid_grant"}"#),
            Some(Refusal::Grant)
        );
        assert_eq!(
            refused(401, r#"{"error":"invalid_client"}"#),
            Some(Refusal::Client)
        );
        assert_eq!(refused(502, "<html>"), Some(Refusal::Unreachable));
    }

    /// An empty form, so nobody is named and nothing can be granted.
    #[test]
    #[ignore = "talks to discord.com"]
    fn discord_answers_and_refuses_an_empty_form() {
        let (status, answer) = post("").unwrap();
        assert!((400..500).contains(&status), "{status}");
        assert!(parse(status, &answer).is_err());
        println!("{status} {}", String::from_utf8_lossy(&answer));
    }
}
