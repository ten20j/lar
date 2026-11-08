//! Server-sent events from `/api/homeappliances/events`.
//!
//! An incremental parser for the WHATWG event-stream format:
//! <https://html.spec.whatwg.org/multipage/server-sent-events.html#parsing-an-event-stream>.
//! Home Connect's event names and payloads are described at
//! <https://api-docs.home-connect.com/events/>. The parser is deliberately transport-agnostic: the
//! caller feeds it whatever chunks `reqwest::Response::chunk` returns, which may split a frame
//! anywhere (even inside a multi-byte character or between `\r` and `\n`).

// Card HB is the first caller; drop this allow when it lands.
#![allow(dead_code)]

/// The largest event (all its lines together) the parser accepts, in bytes.
pub(crate) const MAX_EVENT_BYTES: usize = 1024 * 1024;

/// One dispatched event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SseEvent {
    /// The `event:` field; `message` when the frame had none, as the spec says.
    pub event: String,
    /// The `data:` lines joined with `\n`.
    pub data: String,
    /// The `id:` field (for Home Connect, the appliance's haId).
    pub id: Option<String>,
}

/// The stream broke the parser's limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SseError;

impl std::fmt::Display for SseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "event larger than {MAX_EVENT_BYTES} bytes")
    }
}

impl std::error::Error for SseError {}

/// Turns raw bytes into [`SseEvent`]s, keeping partial lines between calls.
#[derive(Debug, Default)]
pub(crate) struct SseParser {
    line: Vec<u8>,
    /// A `\r` just ended a line, so a following `\n` belongs to the same terminator.
    skip_lf: bool,
    event: Option<String>,
    data: Vec<String>,
    id: Option<String>,
    /// Bytes buffered for the event in progress, for the size limit.
    size: usize,
}

impl SseParser {
    /// A parser with nothing buffered.
    pub fn new() -> Self {
        Self::default()
    }

    /// Consumes `bytes` and returns every event they completed. After an error the partial event
    /// is discarded and the parser can keep going, but callers normally reconnect instead.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<SseEvent>, SseError> {
        let mut out = Vec::new();
        for &b in bytes {
            if self.skip_lf {
                self.skip_lf = false;
                if b == b'\n' {
                    continue;
                }
            }
            match b {
                b'\n' => self.end_line(&mut out),
                b'\r' => {
                    self.skip_lf = true;
                    self.end_line(&mut out);
                }
                _ => {
                    self.line.push(b);
                    if self.size + self.line.len() > MAX_EVENT_BYTES {
                        self.reset();
                        return Err(SseError);
                    }
                }
            }
        }
        Ok(out)
    }

    fn reset(&mut self) {
        self.line.clear();
        self.event = None;
        self.data.clear();
        self.id = None;
        self.size = 0;
    }

    fn end_line(&mut self, out: &mut Vec<SseEvent>) {
        let raw = std::mem::take(&mut self.line);
        if raw.is_empty() {
            self.dispatch(out);
            return;
        }
        self.size += raw.len();
        let line = String::from_utf8_lossy(&raw);
        if line.starts_with(':') {
            return;
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (&*line, ""),
        };
        match field {
            "event" => self.event = Some(value.to_string()),
            "data" => self.data.push(value.to_string()),
            "id" => self.id = Some(value.to_string()),
            // `retry` and unknown fields are ignored, as the spec says.
            _ => {}
        }
    }

    fn dispatch(&mut self, out: &mut Vec<SseEvent>) {
        // Home Connect's KEEP-ALIVE has an empty `data:` line, so any field makes a frame; a
        // lone blank line (nothing buffered) does not.
        let any = self.event.is_some() || !self.data.is_empty() || self.id.is_some();
        if any {
            out.push(SseEvent {
                event: self.event.take().unwrap_or_else(|| "message".to_string()),
                data: self.data.join("\n"),
                id: self.id.take(),
            });
        }
        self.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(input: &[u8]) -> Vec<SseEvent> {
        SseParser::new().feed(input).unwrap()
    }

    fn ev(event: &str, data: &str, id: Option<&str>) -> SseEvent {
        SseEvent {
            event: event.into(),
            data: data.into(),
            id: id.map(Into::into),
        }
    }

    const SAMPLE: &[u8] = b": hello\nevent: STATUS\ndata: {\"a\":1}\nid: HA1\n\nevent: KEEP-ALIVE\ndata:\nid: HA1\n\n";

    #[test]
    fn basic_frames() {
        assert_eq!(
            all(SAMPLE),
            [
                ev("STATUS", "{\"a\":1}", Some("HA1")),
                ev("KEEP-ALIVE", "", Some("HA1"))
            ]
        );
    }

    #[test]
    fn crlf_and_lone_cr() {
        assert_eq!(all(b"event: A\r\ndata: x\r\n\r\n"), [ev("A", "x", None)]);
        assert_eq!(all(b"event: A\rdata: x\r\r"), [ev("A", "x", None)]);
    }

    #[test]
    fn multi_line_data_joined() {
        assert_eq!(
            all(b"data: one\ndata: two\ndata\n\n"),
            [ev("message", "one\ntwo\n", None)]
        );
    }

    #[test]
    fn colon_and_space_rules() {
        // Only one leading space is dropped; a second is data.
        assert_eq!(all(b"data:  x\n\n"), [ev("message", " x", None)]);
        assert_eq!(all(b"data:x\n\n"), [ev("message", "x", None)]);
        // A field with no colon has an empty value; a colon inside a value stays.
        assert_eq!(all(b"event\n\n"), [ev("", "", None)]);
        assert_eq!(all(b"data: a:b\n\n"), [ev("message", "a:b", None)]);
    }

    #[test]
    fn comments_unknown_fields_and_blank_lines_ignored() {
        assert_eq!(all(b"\n\n: only a comment\n\nretry: 5\nfoo: bar\n\n"), []);
    }

    #[test]
    fn incomplete_frame_waits() {
        let mut p = SseParser::new();
        assert!(p.feed(b"event: A\ndata: x\n").unwrap().is_empty());
        assert_eq!(p.feed(b"\n").unwrap(), [ev("A", "x", None)]);
    }

    #[test]
    fn split_at_every_byte_gives_same_events() {
        let want = all(SAMPLE);
        for cut in 0..=SAMPLE.len() {
            let mut p = SseParser::new();
            let mut got = p.feed(&SAMPLE[..cut]).unwrap();
            got.extend(p.feed(&SAMPLE[cut..]).unwrap());
            assert_eq!(got, want, "cut at {cut}");
        }
        // One byte at a time, with CRLF line ends and a multi-byte character.
        let crlf = "event: E\r\ndata: caf\u{e9}\r\n\r\n".as_bytes();
        let mut p = SseParser::new();
        let mut got = Vec::new();
        for b in crlf {
            got.extend(p.feed(&[*b]).unwrap());
        }
        assert_eq!(got, [ev("E", "caf\u{e9}", None)]);
    }

    #[test]
    fn oversized_event_is_an_error() {
        let mut p = SseParser::new();
        let chunk = vec![b'x'; 64 * 1024];
        p.feed(b"data: ").unwrap();
        let mut failed = false;
        for _ in 0..20 {
            if p.feed(&chunk).is_err() {
                failed = true;
                break;
            }
        }
        assert!(failed);
        // Many small lines add up too.
        let mut p = SseParser::new();
        let line = format!("data: {}\n", "y".repeat(1000));
        let mut failed = false;
        for _ in 0..1100 {
            if p.feed(line.as_bytes()).is_err() {
                failed = true;
                break;
            }
        }
        assert!(failed);
        // And the parser recovers afterwards.
        assert_eq!(
            p.feed(b"data: ok\n\n").unwrap(),
            [ev("message", "ok", None)]
        );
    }
}
