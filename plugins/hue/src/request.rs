use std::fmt;

use zeroize::Zeroizing;

use crate::facts;
use crate::key::AppKey;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
        }
    }
}

/// Which question an answer belongs to. Give it back together with the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ticket(pub(crate) u64);

/// One message for the bridge. Send it once, over HTTPS, to the bridge whose identity was checked, and nowhere else.
///
/// Only this crate can make one. It can't be copied, so sending the same one again is a choice, not an accident.
pub struct Request {
    ticket: Ticket,
    method: Method,
    path: String,
    key: Option<Zeroizing<String>>,
    body: Vec<u8>,
}

/// One HTTP header. Printing it hides the value when that is the key.
#[derive(Clone, Copy)]
pub struct Header<'a> {
    pub name: &'static str,
    pub value: &'a str,
    /// The value is the key. Don't log it.
    pub secret: bool,
}

impl Request {
    pub(crate) fn pair() -> Self {
        let body = serde_json::json!({ "devicetype": facts::DEVICE_TYPE }).to_string().into_bytes();
        Self { ticket: Ticket(0), method: Method::Post, path: facts::PAIR_PATH.to_owned(), key: None, body }
    }

    pub(crate) fn get(ticket: Ticket, path: &str, key: &AppKey) -> Self {
        Self { ticket, method: Method::Get, path: path.to_owned(), key: Some(key.for_header()), body: Vec::new() }
    }

    pub(crate) fn put(ticket: Ticket, path: String, body: Vec<u8>, key: &AppKey) -> Self {
        Self { ticket, method: Method::Put, path, key: Some(key.for_header()), body }
    }

    pub fn ticket(&self) -> Ticket {
        self.ticket
    }

    pub fn method(&self) -> Method {
        self.method
    }

    /// Starts with "/". The app puts `https://` and the bridge's address in front.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The headers this message needs, **the key included**. Host and Content-Length are up to the app.
    pub fn headers(&self) -> impl Iterator<Item = Header<'_>> {
        let key = self.key.as_ref().map(|key| Header { name: facts::KEY_HEADER, value: key, secret: true });
        let json = Header { name: "content-type", value: "application/json", secret: false };
        key.into_iter().chain((!self.body.is_empty()).then_some(json))
    }

    /// JSON, or empty. Never holds the key.
    pub fn body(&self) -> &[u8] {
        &self.body
    }
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request")
            .field("method", &self.method)
            .field("path", &self.path)
            .field("headers", &self.headers().collect::<Vec<_>>())
            .field("body", &String::from_utf8_lossy(&self.body))
            .finish()
    }
}

impl fmt::Debug for Header<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.name, if self.secret { "(hidden)" } else { self.value })
    }
}
