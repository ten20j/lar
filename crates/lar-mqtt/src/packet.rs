//! MQTT packets: types, encoding, incremental decoding and topic filters.

use std::fmt;

use crate::{ConnectReturnCode, MqttError, Protocol, QoS};

/// The CONNECT packet. `Debug` is written by hand so the password prints as `<redacted>`.
#[derive(Clone, PartialEq, Eq)]
pub struct Connect {
    /// The protocol version.
    pub protocol: Protocol,
    /// The client id.
    pub client_id: String,
    /// Whether to start a clean session.
    pub clean_session: bool,
    /// The keep-alive interval in seconds.
    pub keep_alive_secs: u16,
    /// The user name, if any.
    pub username: Option<String>,
    /// The password bytes, if any.
    pub password: Option<Vec<u8>>,
}

impl fmt::Debug for Connect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Connect")
            .field("protocol", &self.protocol)
            .field("client_id", &self.client_id)
            .field("clean_session", &self.clean_session)
            .field("keep_alive_secs", &self.keep_alive_secs)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// The PUBLISH packet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Publish {
    /// Set on a re-delivery.
    pub dup: bool,
    /// The QoS.
    pub qos: QoS,
    /// The retain flag.
    pub retain: bool,
    /// The topic.
    pub topic: String,
    /// `Some` exactly when `qos` is `AtLeastOnce`.
    pub pkid: Option<u16>,
    /// The payload bytes.
    pub payload: Vec<u8>,
}

/// Every packet kind Lar speaks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Packet {
    /// Client to broker: open the session.
    Connect(Connect),
    /// Broker to client: the answer to CONNECT.
    ConnAck {
        /// Whether the broker kept a session.
        session_present: bool,
        /// Accepted or why not.
        code: ConnectReturnCode,
    },
    /// A message, in either direction.
    Publish(Publish),
    /// Acknowledges a QoS 1 PUBLISH.
    PubAck {
        /// The acknowledged packet id.
        pkid: u16,
    },
    /// Client to broker: subscribe.
    Subscribe {
        /// The packet id.
        pkid: u16,
        /// Topic filters and requested QoS.
        topics: Vec<(String, QoS)>,
    },
    /// Broker to client: the answer to SUBSCRIBE.
    SubAck {
        /// The packet id.
        pkid: u16,
        /// The granted QoS per filter; `None` is 0x80, refused.
        granted: Vec<Option<QoS>>,
    },
    /// Client to broker: unsubscribe.
    Unsubscribe {
        /// The packet id.
        pkid: u16,
        /// Topic filters.
        topics: Vec<String>,
    },
    /// Broker to client: the answer to UNSUBSCRIBE.
    UnsubAck {
        /// The packet id.
        pkid: u16,
    },
    /// Keep-alive request.
    PingReq,
    /// Keep-alive answer.
    PingResp,
    /// Client to broker: goodbye.
    Disconnect,
}

/// The largest value the remaining-length field can carry.
const MAX_REMAINING: usize = 268_435_455;

fn proto(msg: impl Into<String>) -> MqttError {
    MqttError::Protocol(msg.into())
}

fn put_str(out: &mut Vec<u8>, s: &str) -> Result<(), MqttError> {
    put_bytes(out, s.as_bytes())
}

fn put_bytes(out: &mut Vec<u8>, b: &[u8]) -> Result<(), MqttError> {
    let len = u16::try_from(b.len()).map_err(|_| proto("string longer than 65535 bytes"))?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(b);
    Ok(())
}

fn qos_bits(q: QoS) -> u8 {
    match q {
        QoS::AtMostOnce => 0,
        QoS::AtLeastOnce => 1,
    }
}

fn qos_from(b: u8) -> Result<QoS, MqttError> {
    match b {
        0 => Ok(QoS::AtMostOnce),
        1 => Ok(QoS::AtLeastOnce),
        other => Err(proto(format!("unsupported QoS {other}"))),
    }
}

impl Packet {
    /// Appends this packet's wire bytes to `out`; on error `out` is left as it was.
    pub fn encode(&self, out: &mut Vec<u8>) -> Result<(), MqttError> {
        let mut body = Vec::new();
        let first: u8 = match self {
            Packet::Connect(c) => {
                put_str(&mut body, c.protocol.name())?;
                body.push(c.protocol.level());
                let mut flags = 0u8;
                if c.username.is_some() {
                    flags |= 0x80;
                }
                if c.password.is_some() {
                    flags |= 0x40;
                }
                if c.clean_session {
                    flags |= 0x02;
                }
                body.push(flags);
                body.extend_from_slice(&c.keep_alive_secs.to_be_bytes());
                put_str(&mut body, &c.client_id)?;
                if let Some(u) = &c.username {
                    put_str(&mut body, u)?;
                }
                if let Some(p) = &c.password {
                    put_bytes(&mut body, p)?;
                }
                0x10
            }
            Packet::ConnAck {
                session_present,
                code,
            } => {
                body.push(u8::from(*session_present));
                body.push(code.to_byte());
                0x20
            }
            Packet::Publish(p) => {
                if p.pkid.is_some() != (p.qos == QoS::AtLeastOnce) {
                    return Err(proto("a packet id goes with QoS 1 and only QoS 1"));
                }
                put_str(&mut body, &p.topic)?;
                if let Some(id) = p.pkid {
                    body.extend_from_slice(&id.to_be_bytes());
                }
                body.extend_from_slice(&p.payload);
                0x30 | (u8::from(p.dup) << 3) | (qos_bits(p.qos) << 1) | u8::from(p.retain)
            }
            Packet::PubAck { pkid } => {
                body.extend_from_slice(&pkid.to_be_bytes());
                0x40
            }
            Packet::Subscribe { pkid, topics } => {
                if topics.is_empty() {
                    return Err(proto("SUBSCRIBE needs at least one topic"));
                }
                body.extend_from_slice(&pkid.to_be_bytes());
                for (t, q) in topics {
                    put_str(&mut body, t)?;
                    body.push(qos_bits(*q));
                }
                0x82
            }
            Packet::SubAck { pkid, granted } => {
                body.extend_from_slice(&pkid.to_be_bytes());
                body.extend(granted.iter().map(|g| g.map_or(0x80, qos_bits)));
                0x90
            }
            Packet::Unsubscribe { pkid, topics } => {
                if topics.is_empty() {
                    return Err(proto("UNSUBSCRIBE needs at least one topic"));
                }
                body.extend_from_slice(&pkid.to_be_bytes());
                for t in topics {
                    put_str(&mut body, t)?;
                }
                0xA2
            }
            Packet::UnsubAck { pkid } => {
                body.extend_from_slice(&pkid.to_be_bytes());
                0xB0
            }
            Packet::PingReq => 0xC0,
            Packet::PingResp => 0xD0,
            Packet::Disconnect => 0xE0,
        };
        if body.len() > MAX_REMAINING {
            return Err(proto("packet longer than 268435455 bytes"));
        }
        out.push(first);
        let mut n = body.len();
        loop {
            // The remainder of a division by 128 always fits in a u8.
            let mut b = (n % 128) as u8;
            n /= 128;
            if n > 0 {
                b |= 0x80;
            }
            out.push(b);
            if n == 0 {
                break;
            }
        }
        out.extend_from_slice(&body);
        Ok(())
    }
}

/// A cursor over one packet body.
struct Reader<'a> {
    b: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], MqttError> {
        if self.b.len() < n {
            return Err(proto("packet body too short"));
        }
        let (head, tail) = self.b.split_at(n);
        self.b = tail;
        Ok(head)
    }

    fn u8(&mut self) -> Result<u8, MqttError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, MqttError> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    fn bytes(&mut self) -> Result<&'a [u8], MqttError> {
        let n = usize::from(self.u16()?);
        self.take(n)
    }

    fn string(&mut self) -> Result<String, MqttError> {
        let b = self.bytes()?;
        String::from_utf8(b.to_vec()).map_err(|_| proto("string is not valid UTF-8"))
    }

    fn rest(&mut self) -> &'a [u8] {
        std::mem::take(&mut self.b)
    }

    fn is_empty(&self) -> bool {
        self.b.is_empty()
    }
}

fn decode_packet(first: u8, body: &[u8]) -> Result<Packet, MqttError> {
    let kind = first >> 4;
    let flags = first & 0x0f;
    let want_flags = match kind {
        3 => flags,
        8 | 10 => 0x2,
        _ => 0,
    };
    if flags != want_flags {
        return Err(proto(format!(
            "bad flags {flags:#x} for packet type {kind}"
        )));
    }
    let mut r = Reader { b: body };
    let packet = match kind {
        1 => {
            let name = r.string()?;
            let level = r.u8()?;
            let protocol = match (name.as_str(), level) {
                ("MQIsdp", 3) => Protocol::V31,
                ("MQTT", 4) => Protocol::V311,
                _ => {
                    return Err(proto(format!(
                        "unsupported protocol {name:?} level {level}"
                    )));
                }
            };
            let cf = r.u8()?;
            if cf & 0x01 != 0 {
                return Err(proto("reserved CONNECT flag set"));
            }
            let keep_alive_secs = r.u16()?;
            let client_id = r.string()?;
            if cf & 0x04 != 0 {
                // A will is read and dropped: Lar never acts on one.
                r.string()?;
                r.bytes()?;
            }
            let username = if cf & 0x80 != 0 {
                Some(r.string()?)
            } else {
                None
            };
            let password = if cf & 0x40 != 0 {
                Some(r.bytes()?.to_vec())
            } else {
                None
            };
            Packet::Connect(Connect {
                protocol,
                client_id,
                clean_session: cf & 0x02 != 0,
                keep_alive_secs,
                username,
                password,
            })
        }
        2 => {
            // In 3.1 the first byte is reserved zero, so reading bit 0 is right for both versions.
            let ack = r.u8()?;
            let code = ConnectReturnCode::from_byte(r.u8()?);
            Packet::ConnAck {
                session_present: ack & 0x01 != 0,
                code,
            }
        }
        3 => {
            let qos = qos_from((flags >> 1) & 0x03)?;
            let topic = r.string()?;
            let pkid = if qos == QoS::AtLeastOnce {
                Some(r.u16()?)
            } else {
                None
            };
            Packet::Publish(Publish {
                dup: flags & 0x08 != 0,
                qos,
                retain: flags & 0x01 != 0,
                topic,
                pkid,
                payload: r.rest().to_vec(),
            })
        }
        4 => Packet::PubAck { pkid: r.u16()? },
        8 => {
            let pkid = r.u16()?;
            let mut topics = Vec::new();
            while !r.is_empty() {
                let t = r.string()?;
                topics.push((t, qos_from(r.u8()?)?));
            }
            if topics.is_empty() {
                return Err(proto("SUBSCRIBE without topics"));
            }
            Packet::Subscribe { pkid, topics }
        }
        9 => {
            let pkid = r.u16()?;
            let mut granted = Vec::new();
            for &c in r.rest() {
                granted.push(match c {
                    0x80 => None,
                    0 | 1 => Some(qos_from(c)?),
                    other => return Err(proto(format!("bad SUBACK code {other:#x}"))),
                });
            }
            Packet::SubAck { pkid, granted }
        }
        10 => {
            let pkid = r.u16()?;
            let mut topics = Vec::new();
            while !r.is_empty() {
                topics.push(r.string()?);
            }
            if topics.is_empty() {
                return Err(proto("UNSUBSCRIBE without topics"));
            }
            Packet::Unsubscribe { pkid, topics }
        }
        11 => Packet::UnsubAck { pkid: r.u16()? },
        12 => Packet::PingReq,
        13 => Packet::PingResp,
        14 => Packet::Disconnect,
        5..=7 => return Err(proto("QoS 2 packets are not supported")),
        other => return Err(proto(format!("invalid packet type {other}"))),
    };
    if !r.is_empty() {
        return Err(proto("unexpected bytes at the end of the packet"));
    }
    Ok(packet)
}

/// Incremental: keeps partial packets between calls.
pub struct Decoder {
    buf: Vec<u8>,
    max_packet: usize,
    failed: bool,
}

impl Decoder {
    /// A decoder that rejects any packet longer than `max_packet` bytes.
    pub fn new(max_packet: usize) -> Self {
        Self {
            buf: Vec::new(),
            max_packet,
            failed: false,
        }
    }

    /// Appends `bytes` and returns every packet now complete; a partial one waits for the next call.
    /// After an error the decoder stays failed, because the stream has lost its framing.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<Packet>, MqttError> {
        if self.failed {
            return Err(proto("decoder failed earlier"));
        }
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        let mut pos = 0;
        let result = loop {
            match self.next_packet(pos) {
                Ok(Some((packet, used))) => {
                    out.push(packet);
                    pos += used;
                }
                Ok(None) => break Ok(()),
                Err(e) => break Err(e),
            }
        };
        self.buf.drain(..pos);
        match result {
            Ok(()) => Ok(out),
            Err(e) => {
                self.failed = true;
                self.buf = Vec::new();
                Err(e)
            }
        }
    }

    /// Decodes the packet starting at `pos` if all of it has arrived; returns it and its length.
    fn next_packet(&self, pos: usize) -> Result<Option<(Packet, usize)>, MqttError> {
        let data = &self.buf[pos..];
        let Some(&first) = data.first() else {
            return Ok(None);
        };
        let mut remaining = 0usize;
        let mut len_bytes = 0usize;
        loop {
            let Some(&b) = data.get(1 + len_bytes) else {
                return Ok(None);
            };
            remaining |= usize::from(b & 0x7f) << (7 * len_bytes);
            len_bytes += 1;
            if b & 0x80 == 0 {
                break;
            }
            if len_bytes == 4 {
                return Err(proto("remaining length longer than 4 bytes"));
            }
        }
        let header = 1 + len_bytes;
        let total = header + remaining;
        if total > self.max_packet {
            return Err(proto(format!(
                "packet of {total} bytes exceeds the {} byte limit",
                self.max_packet
            )));
        }
        if data.len() < total {
            return Ok(None);
        }
        let packet = decode_packet(first, &data[header..total])?;
        Ok(Some((packet, total)))
    }
}

/// MQTT topic filter matching with `+` (one level) and `#` (the rest, last level only).
pub fn topic_matches(filter: &str, topic: &str) -> bool {
    // Spec 4.7.2: a wildcard at the first level never matches a `$SYS`-style topic.
    if topic.starts_with('$') && (filter.starts_with('+') || filter.starts_with('#')) {
        return false;
    }
    let mut f = filter.split('/');
    let mut t = topic.split('/');
    loop {
        match (f.next(), t.next()) {
            // `#` also matches its parent level, so `a/#` matches `a`.
            (Some("#"), _) => return f.next().is_none(),
            (Some("+"), Some(_)) => {}
            (Some(a), Some(b)) if a == b => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connect_debug_hides_the_password() {
        let c = Connect {
            protocol: Protocol::V31,
            client_id: "c".into(),
            clean_session: true,
            keep_alive_secs: 60,
            username: Some("u".into()),
            password: Some(b"hunter2".to_vec()),
        };
        let text = format!("{c:?} {:?}", Packet::Connect(c.clone()));
        assert!(!text.contains("hunter2"), "{text}");
        assert!(!text.contains("104, 117"), "{text}");
        assert!(text.contains("<redacted>"));
    }
}
