//! Requests and responses for RTSP/1.0 and HTTP/1.1. Card RT writes the bodies.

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
    pub fn with_header(self, name: &str, value: impl ToString) -> Self {
        let _ = (name, value);
        todo!("card RT")
    }

    /// Sets the body and its Content-Type.
    pub fn with_body(self, content_type: &str, body: Vec<u8>) -> Self {
        let _ = (content_type, body);
        todo!("card RT")
    }

    /// The first header with this name, case-insensitive.
    pub fn header(&self, name: &str) -> Option<&str> {
        let _ = name;
        todo!("card RT")
    }

    /// The wire form; adds Content-Length when the body isn't empty.
    pub fn encode(&self) -> Vec<u8> {
        todo!("card RT")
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
    pub fn with_header(self, name: &str, value: impl ToString) -> Self {
        let _ = (name, value);
        todo!("card RT")
    }

    /// Sets the body and its Content-Type.
    pub fn with_body(self, content_type: &str, body: Vec<u8>) -> Self {
        let _ = (content_type, body);
        todo!("card RT")
    }

    /// The first header with this name, case-insensitive.
    pub fn header(&self, name: &str) -> Option<&str> {
        let _ = name;
        todo!("card RT")
    }

    /// The wire form; adds Content-Length when the body isn't empty.
    pub fn encode(&self) -> Vec<u8> {
        todo!("card RT")
    }
}

/// The longest request or status line plus headers.
pub const MAX_HEAD: usize = 16 * 1024;
/// The longest body.
pub const MAX_BODY: usize = 1024 * 1024;

/// Ok(None) until a whole message is in `buf`; Ok(Some((message, bytes used))) once it is.
pub fn parse_request(buf: &[u8]) -> Result<Option<(Request, usize)>, RtspError> {
    let _ = buf;
    todo!("card RT")
}

/// Ok(None) until a whole message is in `buf`; Ok(Some((message, bytes used))) once it is.
pub fn parse_response(buf: &[u8]) -> Result<Option<(Response, usize)>, RtspError> {
    let _ = buf;
    todo!("card RT")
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
