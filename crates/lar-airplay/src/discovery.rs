//! Finding speakers: a small mDNS / DNS-SD client for `_airplay._tcp`.
//!
//! Sources: RFC 1035 (message format, name compression), RFC 6762 (mDNS; section 6.7 for
//! "legacy unicast" answers to a query sent from an ordinary port; the cache-flush bit in the
//! class field is ignored because the class is never read), RFC 6763 (DNS-SD records), and
//! pyatv at commit b277a4c8222e (see the notes on `usable`).

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use tokio::net::UdpSocket;
use tokio::time::Instant;

use crate::AirPlayError;

/// The service this client looks for.
const SERVICE: &str = "_airplay._tcp.local";
/// The mDNS multicast group and port (RFC 6762 section 3).
const MDNS_DEST: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(224, 0, 0, 251)), 5353);
/// When the three queries go out (D84), counted from the start.
const SEND_AT: [Duration; 3] = [
    Duration::ZERO,
    Duration::from_millis(500),
    Duration::from_millis(1500),
];
/// After this long, a speaker with a missing SRV, TXT or A record gets one direct query.
const FOLLOW_UP_AT: Duration = Duration::from_millis(1500);
/// A name may follow at most this many compression pointers.
const MAX_JUMPS: usize = 128;
/// The most records one discovery keeps, so a noisy network can't grow memory without bound.
const MAX_RECORDS: usize = 4096;
/// The most direct queries one discovery sends.
const MAX_FOLLOW_UPS: usize = 24;

const TYPE_A: u16 = 1;
const TYPE_PTR: u16 = 12;
const TYPE_TXT: u16 = 16;
const TYPE_AAAA: u16 = 28;
const TYPE_SRV: u16 = 33;

/// One speaker, as its DNS-SD records describe it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpeakerInfo {
    /// The instance name, for example "Living Room".
    pub name: String,
    /// The SRV target, for example "Living-Room.local".
    pub host: String,
    /// Its addresses.
    pub addrs: Vec<IpAddr>,
    /// The AirPlay port.
    pub port: u16,
    /// The `deviceid` TXT entry.
    pub device_id: String,
    /// The `model` TXT entry.
    pub model: String,
    /// The `osvers` entry.
    pub os_version: Option<String>,
    /// The `srcvers` entry.
    pub source_version: Option<String>,
    /// The `features` entry as one 64-bit number.
    pub features: u64,
    /// The `flags` entry.
    pub flags: u32,
    /// The `acl` entry.
    pub acl: Option<u32>,
}

/// Feature bit names from pyatv `protocols/airplay/utils.py`, `AirPlayFlags`.
const FEATURE_UNIFIED_MEDIA_CONTROL: u32 = 38;
const FEATURE_SYSTEM_PAIRING: u32 = 43;
const FEATURE_CORE_UTILS_PAIRING: u32 = 48;

impl SpeakerInfo {
    fn has_feature(&self, bit: u32) -> bool {
        self.features & (1u64 << bit) != 0
    }

    /// Feature bit 38 or 48 (pyatv `get_protocol_version`: `SupportsUnifiedMediaControl` or
    /// `SupportsCoreUtilsPairingAndEncryption` means AirPlay 2).
    pub fn airplay2(&self) -> bool {
        self.has_feature(FEATURE_UNIFIED_MEDIA_CONTROL)
            || self.has_feature(FEATURE_CORE_UTILS_PAIRING)
    }

    /// Feature bit 43 or 48 (pyatv `auth/__init__.py`, `extract_credentials`: `SupportsSystemPairing`
    /// or `SupportsCoreUtilsPairingAndEncryption` selects transient credentials).
    pub fn transient_pairing(&self) -> bool {
        self.has_feature(FEATURE_SYSTEM_PAIRING) || self.has_feature(FEATURE_CORE_UTILS_PAIRING)
    }

    /// Flags 0x8, 0x200 or 0x0800_0000 (D80; pyatv `get_pairing_requirement` treats the PIN and legacy-pairing bits as mandatory pairing).
    pub fn pin_required(&self) -> bool {
        self.flags & (0x8 | 0x200 | 0x0800_0000) != 0
    }

    /// Flags 0x80, or pw=true (pyatv `is_password_required`).
    pub fn password_required(&self) -> bool {
        // The pw=true case is folded into `flags` by `speakers`, which sets bit 7 for it.
        self.flags & 0x80 != 0
    }

    /// acl == 1 (pyatv `update_service_details`: `acl == "1"` means the home restricts access).
    pub fn home_only(&self) -> bool {
        self.acl == Some(1)
    }

    /// Ok, or the first reason in D80's order, in words a user understands.
    ///
    /// The order is: AirPlay 2, transient pairing, PIN, password, home members only.
    pub fn usable(&self) -> Result<(), String> {
        if !self.airplay2() {
            return Err("doesn't support AirPlay 2".into());
        }
        if !self.transient_pairing() {
            return Err("doesn't support pairing without a PIN".into());
        }
        if self.pin_required() {
            return Err("needs a PIN to pair; turn the PIN off on the speaker".into());
        }
        if self.password_required() {
            return Err("is protected by a password".into());
        }
        if self.home_only() {
            return Err(
                "only people who share this home can play to it; in the Home app, allow everyone on this network to play".into(),
            );
        }
        Ok(())
    }

    /// The model starts with "AudioAccessory" (pyatv `is_remote_control_supported`).
    pub fn is_homepod(&self) -> bool {
        self.model.starts_with("AudioAccessory")
    }

    /// Flags bit 17; unconfirmed until L1.
    pub fn session_active(&self) -> bool {
        self.flags & (1 << 17) != 0
    }
}

/// "0xLOW,0xHIGH" or "0xVALUE" (pyatv utils.parse_features).
///
/// pyatv's pattern is `^0x[0-9A-Fa-f]{1,8}(,0x[0-9A-Fa-f]{1,8})?$`; the second number is the high half.
pub fn parse_features(text: &str) -> Option<u64> {
    fn word(part: &str) -> Option<u64> {
        let digits = part.strip_prefix("0x")?;
        if digits.is_empty() || digits.len() > 8 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u64::from_str_radix(digits, 16).ok()
    }
    match text.split_once(',') {
        None => word(text),
        Some((low, high)) => Some(word(low)? | (word(high)? << 32)),
    }
}

/// A DNS question for `name` with the given type, class IN, id 0, no flags.
fn question(name: &str, qtype: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(name.len() + 18);
    out.extend_from_slice(&[0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    for label in name.split('.').filter(|l| !l.is_empty()) {
        let bytes = label.as_bytes();
        // A label is at most 63 bytes; longer input is cut rather than panicking.
        let len = bytes.len().min(63);
        out.push(len as u8);
        out.extend_from_slice(&bytes[..len]);
    }
    out.push(0);
    out.extend_from_slice(&qtype.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out
}

/// One PTR question, id 0, no flags.
pub fn query(service: &str) -> Vec<u8> {
    question(service, TYPE_PTR)
}

/// One DNS resource record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Record {
    /// A pointer from a service to an instance.
    Ptr {
        /// The service name.
        name: String,
        /// The instance name.
        target: String,
    },
    /// Where an instance listens.
    Srv {
        /// The instance name.
        name: String,
        /// The port.
        port: u16,
        /// The host name.
        target: String,
    },
    /// Key-value text.
    Txt {
        /// The instance name.
        name: String,
        /// The entries.
        entries: Vec<(String, String)>,
    },
    /// An IPv4 address.
    A {
        /// The host name.
        name: String,
        /// The address.
        addr: Ipv4Addr,
    },
    /// An IPv6 address.
    Aaaa {
        /// The host name.
        name: String,
        /// The address.
        addr: Ipv6Addr,
    },
    /// A record type this client ignores.
    Other {
        /// The record's name.
        name: String,
        /// Its type code.
        rtype: u16,
    },
}

fn bad(why: &'static str) -> DnsError {
    DnsError::Malformed(why)
}

/// Reads a possibly compressed name starting at `start`; returns it (without a trailing dot) and the
/// offset just after the name's first encoding (RFC 1035 section 4.1.4).
fn read_name(b: &[u8], start: usize) -> Result<(String, usize), DnsError> {
    let mut pos = start;
    let mut end: Option<usize> = None;
    let mut jumps = 0usize;
    // Length on the wire: every label's length byte and bytes, plus the final zero byte.
    let mut wire_len = 1usize;
    let mut out = String::new();
    loop {
        let len = *b.get(pos).ok_or_else(|| bad("name runs past the end"))? as usize;
        match len & 0xC0 {
            0 => {
                if len == 0 {
                    pos += 1;
                    break;
                }
                let label = b
                    .get(pos + 1..pos + 1 + len)
                    .ok_or_else(|| bad("label runs past the end"))?;
                wire_len += len + 1;
                if wire_len > 255 {
                    return Err(bad("name longer than 255 bytes"));
                }
                if !out.is_empty() {
                    out.push('.');
                }
                out.push_str(&String::from_utf8_lossy(label));
                pos += 1 + len;
            }
            0xC0 => {
                let low = *b
                    .get(pos + 1)
                    .ok_or_else(|| bad("pointer runs past the end"))?
                    as usize;
                let target = ((len & 0x3F) << 8) | low;
                // A pointer must go backwards; this alone rules out a pointer to itself.
                if target >= pos {
                    return Err(bad("pointer does not point backwards"));
                }
                jumps += 1;
                if jumps > MAX_JUMPS {
                    return Err(bad("too many pointers in a name"));
                }
                if end.is_none() {
                    end = Some(pos + 2);
                }
                pos = target;
            }
            // 0x40 and 0x80 are reserved label types (a 64-byte label would look like this).
            _ => return Err(bad("label longer than 63 bytes or of unknown type")),
        }
    }
    Ok((out, end.unwrap_or(pos)))
}

fn be16(b: &[u8], at: usize) -> Result<u16, DnsError> {
    let s = b.get(at..at + 2).ok_or_else(|| bad("message cut short"))?;
    Ok(u16::from_be_bytes([s[0], s[1]]))
}

/// RFC 6763 section 6: a TXT record is length-prefixed strings; an entry without `=` has an empty value.
fn parse_txt(rdata: &[u8]) -> Result<Vec<(String, String)>, DnsError> {
    let mut entries = Vec::new();
    let mut pos = 0;
    while pos < rdata.len() {
        let len = rdata[pos] as usize;
        let s = rdata
            .get(pos + 1..pos + 1 + len)
            .ok_or_else(|| bad("TXT string runs past the record"))?;
        pos += 1 + len;
        if s.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(s);
        match text.split_once('=') {
            Some((k, v)) => entries.push((k.to_string(), v.to_string())),
            None => entries.push((text.into_owned(), String::new())),
        }
    }
    Ok(entries)
}

/// Every record in every section; name compression handled; loops and overruns are errors.
pub fn parse_message(bytes: &[u8]) -> Result<Vec<Record>, DnsError> {
    if bytes.len() < 12 {
        return Err(bad("shorter than the 12-byte header"));
    }
    let questions = be16(bytes, 4)? as usize;
    let records = be16(bytes, 6)? as usize + be16(bytes, 8)? as usize + be16(bytes, 10)? as usize;
    let mut pos = 12;
    for _ in 0..questions {
        let (_, next) = read_name(bytes, pos)?;
        pos = next + 4;
        if pos > bytes.len() {
            return Err(bad("question runs past the end"));
        }
    }
    let mut out = Vec::new();
    for _ in 0..records {
        let (name, next) = read_name(bytes, pos)?;
        // type (2), class (2), ttl (4), rdlength (2)
        let rtype = be16(bytes, next)?;
        let rdlen = be16(bytes, next + 8)? as usize;
        let start = next + 10;
        let end = start + rdlen;
        let rdata = bytes
            .get(start..end)
            .ok_or_else(|| bad("record data runs past the end"))?;
        pos = end;
        let record = match rtype {
            TYPE_PTR => {
                let (target, name_end) = read_name(bytes, start)?;
                if name_end > end {
                    return Err(bad("PTR target overruns its record"));
                }
                Record::Ptr { name, target }
            }
            TYPE_SRV => {
                if rdlen < 7 {
                    return Err(bad("SRV record too short"));
                }
                let port = be16(bytes, start + 4)?;
                let (target, name_end) = read_name(bytes, start + 6)?;
                if name_end > end {
                    return Err(bad("SRV target overruns its record"));
                }
                Record::Srv { name, port, target }
            }
            TYPE_TXT => Record::Txt {
                name,
                entries: parse_txt(rdata)?,
            },
            TYPE_A => {
                let a: [u8; 4] = rdata
                    .try_into()
                    .map_err(|_| bad("A record is not 4 bytes"))?;
                Record::A {
                    name,
                    addr: Ipv4Addr::from(a),
                }
            }
            TYPE_AAAA => {
                let a: [u8; 16] = rdata
                    .try_into()
                    .map_err(|_| bad("AAAA record is not 16 bytes"))?;
                Record::Aaaa {
                    name,
                    addr: Ipv6Addr::from(a),
                }
            }
            rtype => Record::Other { name, rtype },
        };
        out.push(record);
    }
    Ok(out)
}

/// What the records say about one instance, before it is known to be complete.
#[derive(Default)]
struct Partial {
    name: String,
    srv: Option<(u16, String)>,
    txt: Option<Vec<(String, String)>>,
}

/// Strips `suffix` (and the dot before it) from `name`, ignoring case.
fn strip_suffix_ci<'a>(name: &'a str, suffix: &str) -> Option<&'a str> {
    let cut = name.len().checked_sub(suffix.len() + 1)?;
    if !name.is_char_boundary(cut) || !name.is_char_boundary(cut + 1) {
        return None;
    }
    let (head, tail) = name.split_at(cut + 1);
    (head.ends_with('.') && tail.eq_ignore_ascii_case(suffix)).then(|| &head[..cut])
}

/// Groups the records by `_airplay._tcp` instance, in the order the PTR records first appear.
fn group(records: &[Record]) -> Vec<(String, Partial)> {
    let mut order: Vec<String> = Vec::new();
    let mut map: HashMap<String, Partial> = HashMap::new();
    for r in records {
        if let Record::Ptr { name, target } = r {
            if !name.eq_ignore_ascii_case(SERVICE) {
                continue;
            }
            let key = target.to_ascii_lowercase();
            if let std::collections::hash_map::Entry::Vacant(slot) = map.entry(key.clone()) {
                let display = strip_suffix_ci(target, SERVICE).unwrap_or(target);
                order.push(key.clone());
                slot.insert(Partial {
                    name: display.to_string(),
                    ..Partial::default()
                });
            }
        }
    }
    for r in records {
        match r {
            Record::Srv { name, port, target } => {
                if let Some(p) = map.get_mut(&name.to_ascii_lowercase()) {
                    p.srv.get_or_insert((*port, target.clone()));
                }
            }
            Record::Txt { name, entries } => {
                if let Some(p) = map.get_mut(&name.to_ascii_lowercase()) {
                    // Packets can repeat a TXT; keep the first complete one.
                    p.txt.get_or_insert_with(|| entries.clone());
                }
            }
            _ => {}
        }
    }
    order
        .into_iter()
        .filter_map(|k| map.remove(&k).map(|p| (k, p)))
        .collect()
}

/// The IPv4 addresses the records give for `host`, without repeats.
///
/// D84 is IPv4 only: the AAAA records of a HomePod are often link-local, which a plain socket can't
/// use without a scope id.
fn addresses(records: &[Record], host: &str) -> Vec<IpAddr> {
    let mut out: Vec<IpAddr> = Vec::new();
    for r in records {
        if let Record::A { name, addr } = r {
            let ip = IpAddr::V4(*addr);
            if name.eq_ignore_ascii_case(host) && !out.contains(&ip) {
                out.push(ip);
            }
        }
    }
    out
}

fn txt_get<'a>(entries: &'a [(String, String)], key: &str) -> Option<&'a str> {
    entries
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
}

/// Parses "0x80404" or "524292" style numbers from a `flags` or `sf` entry (pyatv `_get_flags`
/// reads it as hexadecimal).
fn parse_hex_u32(text: &str) -> Option<u32> {
    let digits = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    u32::from_str_radix(digits, 16).ok()
}

/// Joins PTR → SRV, TXT → A by name, without regard to case.
///
/// An instance needs a PTR, an SRV and a TXT to appear; without an SRV there is no port, and without
/// a TXT nothing is known about what the speaker can do.
pub fn speakers(records: &[Record]) -> Vec<SpeakerInfo> {
    group(records)
        .into_iter()
        .filter_map(|(_, p)| {
            let (port, host) = p.srv?;
            let txt = p.txt?;
            let get = |key: &str| txt_get(&txt, key);
            let mut flags = get("flags")
                .or_else(|| get("sf"))
                .and_then(parse_hex_u32)
                .unwrap_or(0);
            if get("pw").is_some_and(|v| v.eq_ignore_ascii_case("true")) {
                flags |= 0x80;
            }
            Some(SpeakerInfo {
                addrs: addresses(records, &host),
                name: p.name,
                host,
                port,
                device_id: get("deviceid").unwrap_or_default().to_string(),
                model: get("model").unwrap_or_default().to_string(),
                os_version: get("osvers").map(str::to_string),
                source_version: get("srcvers").map(str::to_string),
                features: get("features")
                    .or_else(|| get("ft"))
                    .and_then(parse_features)
                    .unwrap_or(0),
                flags,
                acl: get("acl").and_then(|v| v.parse().ok()),
            })
        })
        .collect()
}

/// D84: three sends to 224.0.0.251:5353 from an ordinary port, answers collected for `timeout`.
pub async fn discover(timeout: Duration) -> Result<Vec<SpeakerInfo>, AirPlayError> {
    discover_via(MDNS_DEST, timeout).await
}

/// Direct questions for what a half-seen instance is still missing, as (destination, packet).
fn follow_ups(
    records: &[Record],
    sources: &HashMap<String, SocketAddr>,
    fallback: SocketAddr,
) -> Vec<(SocketAddr, Vec<u8>)> {
    let mut out = Vec::new();
    for (key, p) in group(records) {
        let to = sources.get(&key).copied().unwrap_or(fallback);
        let instance = format!("{}.{SERVICE}", p.name);
        if p.srv.is_none() {
            out.push((to, question(&instance, TYPE_SRV)));
        }
        if p.txt.is_none() {
            out.push((to, question(&instance, TYPE_TXT)));
        }
        if let Some((_, host)) = &p.srv
            && addresses(records, host).is_empty()
        {
            out.push((to, question(host, TYPE_A)));
        }
        if out.len() >= MAX_FOLLOW_UPS {
            out.truncate(MAX_FOLLOW_UPS);
            break;
        }
    }
    out
}

/// The same, sent to `dest` (a fake responder on 127.0.0.1 in tests).
pub async fn discover_via(
    dest: SocketAddr,
    timeout: Duration,
) -> Result<Vec<SpeakerInfo>, AirPlayError> {
    let socket = UdpSocket::bind(("0.0.0.0", 0))
        .await
        .map_err(|e| AirPlayError::Io(format!("can't open a discovery socket: {e}")))?;
    let packet = query(SERVICE);
    let start = Instant::now();
    let deadline = start + timeout;

    let mut records: Vec<Record> = Vec::new();
    // Where each instance's PTR came from, so a direct query can go to that device.
    let mut sources: HashMap<String, SocketAddr> = HashMap::new();
    // The clock: three sends, then the follow-up at the same moment as the third (it runs after it).
    let mut events: Vec<(Duration, bool)> = SEND_AT.iter().map(|d| (*d, true)).collect();
    events.push((FOLLOW_UP_AT, false));
    let mut next = 0usize;
    let mut sent_any = false;
    let mut last_error: Option<std::io::Error> = None;
    let mut buf = vec![0u8; 9000];

    loop {
        // The next event on the clock, or the end of the listening time.
        let due = events.get(next).map(|(d, send)| (start + *d, *send));
        let (wake, ending) = match due {
            Some((t, _)) if t < deadline => (t, false),
            _ => (deadline, true),
        };
        tokio::select! {
            _ = tokio::time::sleep_until(wake) => {
                if ending {
                    break;
                }
                let is_send = events[next].1;
                next += 1;
                if is_send {
                    match socket.send_to(&packet, dest).await {
                        Ok(_) => sent_any = true,
                        Err(e) => last_error = Some(e),
                    }
                } else {
                    for (to, pkt) in follow_ups(&records, &sources, dest) {
                        if let Err(e) = socket.send_to(&pkt, to).await {
                            last_error = Some(e);
                        }
                    }
                }
            }
            got = socket.recv_from(&mut buf) => {
                let Ok((n, from)) = got else { continue };
                match parse_message(&buf[..n]) {
                    Ok(found) => {
                        for r in &found {
                            if let Record::Ptr { name, target } = r
                                && name.eq_ignore_ascii_case(SERVICE)
                            {
                                sources.entry(target.to_ascii_lowercase()).or_insert(from);
                            }
                        }
                        if records.len() + found.len() <= MAX_RECORDS {
                            records.extend(found);
                        }
                    }
                    Err(e) => tracing::debug!(%from, "ignored an mDNS packet: {e}"),
                }
            }
        }
    }
    if !sent_any && let Some(e) = last_error {
        return Err(AirPlayError::Io(format!(
            "can't send the discovery query: {e}"
        )));
    }
    Ok(speakers(&records))
}

/// Why a DNS message could not be read.
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum DnsError {
    /// The message is cut short, loops, or is otherwise invalid.
    #[error("DNS message: {0}")]
    Malformed(&'static str),
}
