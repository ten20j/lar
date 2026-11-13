//! Logging setup and the `--capture FILE` writer.
//!
//! `lar-airplay` reports every RTSP message (as plain bytes, after decryption) and every UDP packet it
//! sends or gets as trace events on the target `lar_airplay::tap`. This module listens for them. A
//! capture line never holds a secret: every binary value in a plist shows as `<N bytes>` (so `shk`
//! becomes `<32 bytes>`), and pairing bodies show only as TLV tags and lengths.

use std::fmt::Write as _;
use std::fs::File;
use std::io::Write as _;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use anyhow::Context;
use lar_airplay::plist::{self, Value};
use lar_airplay::rtsp::{parse_request, parse_response};
use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::filter::filter_fn;
use tracing_subscriber::layer::{Context as LayerContext, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;

/// The trace target `lar-airplay` uses for capture events.
const TAP: &str = "lar_airplay::tap";
/// One `udp` line is written per this many audio packets.
const AUDIO_EVERY: u64 = 100;

/// Sets up logging to stderr (by `-v` count) and, when `path` is given, the capture file.
pub fn init(verbose: u8, path: Option<&Path>) -> anyhow::Result<()> {
    let max = match verbose {
        0 => tracing::Level::WARN,
        1 => tracing::Level::INFO,
        2 => tracing::Level::DEBUG,
        _ => tracing::Level::TRACE,
    };
    // The tap events carry whole decrypted messages, so they never go to the screen.
    let screen = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .with_filter(filter_fn(move |m| m.target() != TAP && *m.level() <= max));
    let capture = match path {
        Some(path) => {
            let file = File::create(path)
                .with_context(|| format!("can't create the capture file {}", path.display()))?;
            let layer = CaptureLayer::new(file);
            layer.line("capture of airplay-cli; secrets are not written");
            Some(layer.with_filter(filter_fn(|m| m.target() == TAP)))
        }
        None => None,
    };
    tracing_subscriber::registry()
        .with(screen)
        .with(capture)
        .try_init()
        .context("can't set up logging")
}

/// Writes tap events to the capture file.
struct CaptureLayer {
    out: Mutex<File>,
    start: Instant,
    audio: AtomicU64,
}

impl CaptureLayer {
    fn new(file: File) -> Self {
        Self {
            out: Mutex::new(file),
            start: Instant::now(),
            audio: AtomicU64::new(0),
        }
    }

    /// Writes one event, with the seconds since the start in front of its first line.
    fn line(&self, text: &str) {
        let stamp = format!("[{:8.3}] ", self.start.elapsed().as_secs_f64());
        let mut body = String::new();
        for (i, line) in text.lines().enumerate() {
            if i == 0 {
                body.push_str(&stamp);
            } else {
                body.push_str(&" ".repeat(stamp.len()));
            }
            body.push_str(line);
            body.push('\n');
        }
        if let Ok(mut out) = self.out.lock() {
            // A full disk must not stop a play, so write errors are ignored.
            let _ = out.write_all(body.as_bytes());
            let _ = out.flush();
        }
    }
}

/// What a tap event carries.
#[derive(Default)]
struct TapFields {
    dir: Option<String>,
    wire: Option<String>,
    kind: Option<String>,
    len: Option<u64>,
}

impl Visit for TapFields {
    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "dir" => self.dir = Some(value.to_string()),
            "wire" => self.wire = Some(value.to_string()),
            "kind" => self.kind = Some(value.to_string()),
            _ => {}
        }
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        if field.name() == "len" {
            self.len = Some(value);
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        // A `%` value arrives here; its Debug is its Display.
        if field.name() == "wire" {
            self.wire = Some(format!("{value:?}"));
        }
    }
}

impl<S: Subscriber> Layer<S> for CaptureLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: LayerContext<'_, S>) {
        let mut f = TapFields::default();
        event.record(&mut f);
        if let (Some(dir), Some(wire)) = (&f.dir, &f.wire) {
            self.line(&format_rtsp(dir, wire));
        } else if let Some(kind) = &f.kind {
            let len = f.len.unwrap_or(0);
            if kind == "audio" {
                let n = self.audio.fetch_add(1, Ordering::Relaxed) + 1;
                if n.is_multiple_of(AUDIO_EVERY) {
                    self.line(&format!("udp audio {len} bytes (packet {n})"));
                }
            } else {
                self.line(&format!("udp {kind} {len} bytes"));
            }
        }
    }
}

/// Decodes a hex string; None when it isn't one.
fn from_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

/// One RTSP or HTTP message (`dir` is "send" or "recv", `wire_hex` its plain bytes in hex) as capture text.
pub fn format_rtsp(dir: &str, wire_hex: &str) -> String {
    let arrow = if dir == "send" { ">" } else { "<" };
    let Some(wire) = from_hex(wire_hex) else {
        return format!("{arrow} (unreadable message)");
    };
    let mut out = String::new();
    let (headers, body) = if wire.starts_with(b"RTSP/") || wire.starts_with(b"HTTP/") {
        match parse_response(&wire) {
            Ok(Some((r, _))) => {
                let _ = write!(out, "{arrow} {} {} {}", r.status, r.reason, r.protocol);
                (r.headers, r.body)
            }
            _ => return format!("{arrow} (unreadable response)"),
        }
    } else {
        match parse_request(&wire) {
            Ok(Some((r, _))) => {
                let _ = write!(out, "{arrow} {} {} {}", r.method, r.uri, r.protocol);
                (r.headers, r.body)
            }
            _ => return format!("{arrow} (unreadable request)"),
        }
    };
    for (name, value) in &headers {
        let _ = write!(out, "\n    {name}: {value}");
    }
    if !body.is_empty() {
        let kind = headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("content-type"))
            .map_or("", |(_, v)| v.as_str());
        let _ = write!(out, "\n    body: {}", describe_body(kind, &body));
    }
    out
}

/// A body as text that is safe to keep: plists as lines, pairing bodies as tags and lengths.
fn describe_body(content_type: &str, body: &[u8]) -> String {
    let kind = content_type.to_ascii_lowercase();
    if kind.contains("binary-plist") {
        return match plist::from_bplist(body) {
            Ok(value) => format!("plist\n{}", render_plist(&value, 6)),
            Err(_) => format!("<{} bytes, not a plist>", body.len()),
        };
    }
    if kind.contains("octet-stream") {
        return format!("tlv {}", tlv_summary(body));
    }
    if kind.starts_with("text/parameters")
        && body.len() <= 256
        && let Ok(text) = std::str::from_utf8(body)
    {
        return text.trim_end().replace("\r\n", "; ");
    }
    format!("<{} bytes>", body.len())
}

/// "tag:length" for each TLV8 item; the values are never shown.
fn tlv_summary(body: &[u8]) -> String {
    let mut parts = Vec::new();
    let mut at = 0usize;
    while let (Some(tag), Some(len)) = (body.get(at), body.get(at + 1)) {
        parts.push(format!("{tag:02x}:{len}"));
        at += 2 + usize::from(*len);
    }
    if parts.is_empty() {
        format!("<{} bytes>", body.len())
    } else {
        parts.join(" ")
    }
}

/// A plist as `key = value` lines, each line indented by `indent` spaces. Raw bytes show as `<N bytes>`.
pub fn render_plist(value: &Value, indent: usize) -> String {
    let mut out = String::new();
    render_into(&mut out, "", value, indent);
    out.trim_end().to_string()
}

fn render_into(out: &mut String, path: &str, value: &Value, indent: usize) {
    let pad = " ".repeat(indent);
    match value {
        Value::Dict(pairs) => {
            for (key, v) in pairs {
                let child = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                render_into(out, &child, v, indent);
            }
        }
        Value::Array(items) => {
            if items.is_empty() {
                let _ = writeln!(out, "{pad}{path} = []");
            }
            for (i, v) in items.iter().enumerate() {
                render_into(out, &format!("{path}[{i}]"), v, indent);
            }
        }
        Value::Bool(b) => {
            let _ = writeln!(out, "{pad}{path} = {b}");
        }
        Value::Int(n) => {
            let _ = writeln!(out, "{pad}{path} = {n}");
        }
        Value::Real(x) | Value::Date(x) => {
            let _ = writeln!(out, "{pad}{path} = {x}");
        }
        Value::String(s) => {
            let _ = writeln!(out, "{pad}{path} = {s}");
        }
        Value::Data(d) => {
            let _ = writeln!(out, "{pad}{path} = <{} bytes>", d.len());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lar_airplay::rtsp::Request;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn a_setup_request_hides_the_stream_key() {
        let body = Value::dict(vec![(
            "streams",
            Value::Array(vec![Value::dict(vec![
                ("type", Value::Int(96)),
                ("shk", Value::Data(vec![0xAB; 32])),
            ])]),
        )]);
        let req = Request::new("SETUP", "rtsp://127.0.0.1/1", "RTSP/1.0")
            .with_header("CSeq", 4)
            .with_body("application/x-apple-binary-plist", plist::to_bplist(&body));
        let text = format_rtsp("send", &hex(&req.encode()));
        assert!(
            text.starts_with("> SETUP rtsp://127.0.0.1/1 RTSP/1.0"),
            "{text}"
        );
        assert!(text.contains("streams[0].type = 96"), "{text}");
        assert!(text.contains("streams[0].shk = <32 bytes>"), "{text}");
        assert!(!text.to_lowercase().contains("abab"), "{text}");
    }

    #[test]
    fn a_pairing_body_shows_tags_and_lengths_only() {
        let req = Request::new("POST", "/pair-setup", "HTTP/1.1")
            .with_body("application/octet-stream", vec![6, 1, 1, 3, 2, 0xDE, 0xAD]);
        let text = format_rtsp("send", &hex(&req.encode()));
        assert!(text.contains("tlv 06:1 03:2"), "{text}");
        assert!(!text.to_lowercase().contains("dead"), "{text}");
    }

    #[test]
    fn a_response_shows_its_status() {
        let resp = lar_airplay::rtsp::Response::new("RTSP/1.0", 200, "OK").with_header("CSeq", 3);
        let text = format_rtsp("recv", &hex(&resp.encode()));
        assert!(text.starts_with("< 200 OK RTSP/1.0"), "{text}");
        assert!(text.contains("CSeq: 3"));
    }

    #[test]
    fn the_volume_parameter_is_readable() {
        let req = Request::new("SET_PARAMETER", "rtsp://x/1", "RTSP/1.0")
            .with_body("text/parameters", b"volume: -24.000000\r\n".to_vec());
        let text = format_rtsp("send", &hex(&req.encode()));
        assert!(text.contains("body: volume: -24.000000"), "{text}");
    }

    #[test]
    fn bad_hex_and_bad_messages_do_not_panic() {
        assert!(format_rtsp("send", "zz").contains("unreadable"));
        assert!(format_rtsp("recv", "abc").contains("unreadable"));
        assert!(format_rtsp("recv", &hex(b"RTSP/1.0 garbage")).contains("unreadable"));
    }
}
