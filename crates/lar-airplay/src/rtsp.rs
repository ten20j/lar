//! Requests and responses for RTSP/1.0 and HTTP/1.1.

/// An RTSP or HTTP request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// For example "SETUP".
    pub method: String,
    /// The request target.
    pub uri: String,
    /// "RTSP/1.0" or "HTTP/1.1".
    pub protocol: String,
    /// Header names and values, in order.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Vec<u8>,
}

/// An RTSP or HTTP response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    /// "RTSP/1.0" or "HTTP/1.1".
    pub protocol: String,
    /// The status code.
    pub status: u16,
    /// The reason phrase.
    pub reason: String,
    /// Header names and values, in order.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Vec<u8>,
}

/// The first header called `name`, ignoring case (header names are case-insensitive).
fn find_header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// Writes the headers, the Content-Length (when there is a body) and the body.
/// A caller-supplied Content-Length is kept, so it is never written twice.
fn encode_tail(out: &mut Vec<u8>, headers: &[(String, String)], body: &[u8]) {
    for (n, v) in headers {
        out.extend_from_slice(n.as_bytes());
        out.extend_from_slice(b": ");
        out.extend_from_slice(v.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    if !body.is_empty() && find_header(headers, "Content-Length").is_none() {
        out.extend_from_slice(format!("Content-Length: {}\r\n", body.len()).as_bytes());
    }
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(body);
}

impl Request {
    /// A request with no headers and no body.
    pub fn new(method: &str, uri: &str, protocol: &str) -> Self {
        Self {
            method: method.to_string(),
            uri: uri.to_string(),
            protocol: protocol.to_string(),
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    /// Adds a header.
    pub fn with_header(mut self, name: &str, value: impl ToString) -> Self {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }

    /// Sets the body and its Content-Type.
    pub fn with_body(mut self, content_type: &str, body: Vec<u8>) -> Self {
        self.headers
            .push(("Content-Type".to_string(), content_type.to_string()));
        self.body = body;
        self
    }

    /// The first header with this name, case-insensitive.
    pub fn header(&self, name: &str) -> Option<&str> {
        find_header(&self.headers, name)
    }

    /// The wire form; adds Content-Length when the body isn't empty.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = format!("{} {} {}\r\n", self.method, self.uri, self.protocol).into_bytes();
        encode_tail(&mut out, &self.headers, &self.body);
        out
    }
}

impl Response {
    /// A response with no headers and no body.
    pub fn new(protocol: &str, status: u16, reason: &str) -> Self {
        Self {
            protocol: protocol.to_string(),
            status,
            reason: reason.to_string(),
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    /// Adds a header.
    pub fn with_header(mut self, name: &str, value: impl ToString) -> Self {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }

    /// Sets the body and its Content-Type.
    pub fn with_body(mut self, content_type: &str, body: Vec<u8>) -> Self {
        self.headers
            .push(("Content-Type".to_string(), content_type.to_string()));
        self.body = body;
        self
    }

    /// The first header with this name, case-insensitive.
    pub fn header(&self, name: &str) -> Option<&str> {
        find_header(&self.headers, name)
    }

    /// The wire form; adds Content-Length when the body isn't empty.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = format!("{} {} {}\r\n", self.protocol, self.status, self.reason).into_bytes();
        encode_tail(&mut out, &self.headers, &self.body);
        out
    }
}

/// The longest request or status line plus headers.
pub const MAX_HEAD: usize = 16 * 1024;
/// The longest body.
pub const MAX_BODY: usize = 1024 * 1024;

/// A message split into its start line, headers and body, before the start line is read.
struct Parts {
    start: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    used: usize,
}

/// Splits one message off the front of `buf`. `Ok(None)` means "not complete yet".
fn split_message(buf: &[u8]) -> Result<Option<Parts>, RtspError> {
    let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
        // No end of head yet. Give up once more than the limit has arrived, so a peer
        // cannot make us buffer without bound.
        if buf.len() > MAX_HEAD {
            return Err(RtspError::TooLarge);
        }
        return Ok(None);
    };
    let head_len = end + 4;
    if head_len > MAX_HEAD {
        return Err(RtspError::TooLarge);
    }
    let head = std::str::from_utf8(&buf[..end])
        .map_err(|_| RtspError::Malformed("head is not UTF-8".to_string()))?;
    let mut lines = head.split("\r\n");
    let start = lines.next().unwrap_or("").to_string();
    let mut headers = Vec::new();
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            return Err(RtspError::Malformed(format!("bad header line {line:?}")));
        };
        let name = name.trim();
        if name.is_empty() {
            return Err(RtspError::Malformed("empty header name".to_string()));
        }
        headers.push((name.to_string(), value.trim().to_string()));
    }
    // No Content-Length means no body (RTSP and our HTTP use never rely on read-to-close).
    let body_len = match find_header(&headers, "Content-Length") {
        None => 0,
        Some(v) => v
            .parse::<usize>()
            .map_err(|_| RtspError::Malformed(format!("bad Content-Length {v:?}")))?,
    };
    if body_len > MAX_BODY {
        return Err(RtspError::TooLarge);
    }
    let used = head_len + body_len;
    if buf.len() < used {
        return Ok(None);
    }
    Ok(Some(Parts {
        start,
        headers,
        body: buf[head_len..used].to_vec(),
        used,
    }))
}

/// True for "RTSP/x" and "HTTP/x" protocol tokens.
fn is_protocol(s: &str) -> bool {
    s.starts_with("RTSP/") || s.starts_with("HTTP/")
}

/// Ok(None) until a whole message is in `buf`; Ok(Some((message, bytes used))) once it is.
pub fn parse_request(buf: &[u8]) -> Result<Option<(Request, usize)>, RtspError> {
    let Some(p) = split_message(buf)? else {
        return Ok(None);
    };
    let mut it = p.start.splitn(3, ' ');
    let (Some(method), Some(uri), Some(protocol)) = (it.next(), it.next(), it.next()) else {
        return Err(RtspError::Malformed(format!(
            "bad request line {:?}",
            p.start
        )));
    };
    if method.is_empty() || uri.is_empty() || !is_protocol(protocol) {
        return Err(RtspError::Malformed(format!(
            "bad request line {:?}",
            p.start
        )));
    }
    Ok(Some((
        Request {
            method: method.to_string(),
            uri: uri.to_string(),
            protocol: protocol.to_string(),
            headers: p.headers,
            body: p.body,
        },
        p.used,
    )))
}

/// Ok(None) until a whole message is in `buf`; Ok(Some((message, bytes used))) once it is.
pub fn parse_response(buf: &[u8]) -> Result<Option<(Response, usize)>, RtspError> {
    let Some(p) = split_message(buf)? else {
        return Ok(None);
    };
    let mut it = p.start.splitn(3, ' ');
    let protocol = it.next().unwrap_or("");
    let status = it.next().and_then(|s| s.parse::<u16>().ok());
    let (true, Some(status)) = (is_protocol(protocol), status) else {
        return Err(RtspError::Malformed(format!(
            "bad status line {:?}",
            p.start
        )));
    };
    // The reason phrase may be missing.
    let reason = it.next().unwrap_or("");
    Ok(Some((
        Response {
            protocol: protocol.to_string(),
            status,
            reason: reason.to_string(),
            headers: p.headers,
            body: p.body,
        },
        p.used,
    )))
}

/// Why a message could not be read.
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum RtspError {
    /// The message is not valid RTSP or HTTP.
    #[error("malformed message: {0}")]
    Malformed(String),
    /// The head or body is over its limit.
    #[error("message too large")]
    TooLarge,
}
