//! Test helpers that play the other side of the radio: `SimNode`, a fake sensor (card DR).
//! Hidden from the docs; the crate's own tests and other crates' tests use it.

pub mod join;

use std::sync::{Arc, Mutex, MutexGuard};

use crate::cc::ids;
use crate::security::s2::{Encapsulated, Outcome, S2};
use crate::security::{Keys, Random, SecurityClass};
use crate::{HomeId, NodeId};

/// The shape `MockStick::set_responder` takes: node id and payload in, frames from the node out.
pub type SimResponder = Box<dyn FnMut(u8, &[u8]) -> Vec<Vec<u8>> + Send>;

/// A fake sensor: its own S2 layer, helpers that build its reports, and a responder to plug into
/// `MockStick::set_responder`. Cheap to clone; clones share one state.
#[derive(Clone)]
pub struct SimNode {
    state: Arc<Mutex<Sim>>,
}

struct Sim {
    id: NodeId,
    controller: NodeId,
    s2: S2,
    received: Vec<Vec<u8>>,
}

/// Locks the state; a panic in another test thread must not hide the result.
fn lock(m: &Mutex<Sim>) -> MutexGuard<'_, Sim> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl SimNode {
    /// A sensor `id` that talks S2 with `controller`, using `keys` and `class`.
    pub fn new(
        id: NodeId,
        controller: NodeId,
        home: HomeId,
        keys: &Keys,
        class: SecurityClass,
        rng: Arc<dyn Random>,
    ) -> Self {
        let mut s2 = S2::new(id, home, keys, rng);
        s2.set_class(controller, class);
        SimNode {
            state: Arc::new(Mutex::new(Sim {
                id,
                controller,
                s2,
                received: Vec::new(),
            })),
        }
    }

    /// The sensor's node id.
    pub fn id(&self) -> NodeId {
        lock(&self.state).id
    }

    /// Runs `f` on the sensor's S2 layer (for pairing code and special cases).
    pub fn with_s2<R>(&self, f: impl FnOnce(&mut S2) -> R) -> R {
        f(&mut lock(&self.state).s2)
    }

    /// Every command the sensor received from the controller so far, decrypted.
    pub fn received(&self) -> Vec<Vec<u8>> {
        lock(&self.state).received.clone()
    }

    /// Wraps `command` for the controller. The result is the frame to inject. With no SPAN it
    /// is a Nonce Get; the command then waits inside, and goes out when the controller's
    /// Nonce Report reaches [`SimNode::handle`]. Empty if the command cannot be encrypted.
    pub fn secure(&self, command: &[u8]) -> Vec<u8> {
        let mut sim = lock(&self.state);
        let to = sim.controller;
        match sim.s2.encapsulate(to, command) {
            Ok(Encapsulated::Frame(f) | Encapsulated::NeedNonce(f)) => f,
            // Nothing goes out; the test that asked for the impossible then sees no event.
            Err(_) => Vec::new(),
        }
    }

    /// What the sensor does with a command from the controller: the frames it answers with.
    /// This is the body of [`SimNode::responder`].
    pub fn handle(&self, payload: &[u8]) -> Vec<Vec<u8>> {
        let mut sim = lock(&self.state);
        if payload.first() != Some(&ids::SECURITY_2) {
            sim.received.push(payload.to_vec());
            return Vec::new();
        }
        let from = sim.controller;
        match sim.s2.receive(from, payload) {
            Outcome::Decrypted { plain, .. } => {
                sim.received.push(plain);
                Vec::new()
            }
            Outcome::Reply(r) | Outcome::Resend(r) => vec![r],
            Outcome::Failed { reply, .. } => reply.into_iter().collect(),
            Outcome::SpanReady | Outcome::NotEncrypted(_) | Outcome::Ignored(_) => Vec::new(),
        }
    }

    /// For `MockStick::set_responder`: answers SendData to this node.
    pub fn responder(&self) -> SimResponder {
        let me = self.clone();
        Box::new(move |_node, payload| me.handle(payload))
    }

    /// Notification Report (v8) with no parameters.
    pub fn notification(kind: u8, event: u8) -> Vec<u8> {
        vec![
            ids::NOTIFICATION,
            0x05,
            0x00,
            0x00,
            0x00,
            0xFF,
            kind,
            event,
            0x00,
        ]
    }

    /// Door opened: Access Control, event 0x16.
    pub fn door_open() -> Vec<u8> {
        Self::notification(0x06, 0x16)
    }

    /// Door closed: Access Control, event 0x17.
    pub fn door_closed() -> Vec<u8> {
        Self::notification(0x06, 0x17)
    }

    /// A Supervision Get that wraps `inner`, asking for no status updates.
    pub fn supervised(session_id: u8, inner: &[u8]) -> Vec<u8> {
        let mut v = vec![
            ids::SUPERVISION,
            0x01,
            session_id & 0x3F,
            u8::try_from(inner.len()).unwrap_or(u8::MAX),
        ];
        v.extend_from_slice(inner);
        v
    }

    /// Wake Up Notification.
    pub fn wake_up_notification() -> Vec<u8> {
        vec![ids::WAKE_UP, 0x07]
    }

    /// Battery Report; 0xFF means "low".
    pub fn battery(level: u8) -> Vec<u8> {
        vec![ids::BATTERY, 0x03, level]
    }
}

/// Reads one line of a `zwave-cli watch --capture` file. A `frame` line gives the node and the
/// plain bytes, or the wire bytes if there is no `plain=`. Event lines, comments and damaged lines
/// give `None`. The line is `TIME frame node=N [cc=..] [key=..] [rssi=..] wire=HEX [plain=HEX]`.
#[doc(hidden)]
pub fn parse_capture_line(line: &str) -> Option<(NodeId, Vec<u8>)> {
    let mut words = line.split_whitespace();
    let _time = words.next()?;
    if words.next()? != "frame" {
        return None;
    }
    let (mut node, mut wire, mut plain) = (None, None, None);
    for word in words {
        match word.split_once('=') {
            Some(("node", v)) => node = v.parse::<NodeId>().ok(),
            Some(("wire", v)) => wire = from_hex(v),
            Some(("plain", v)) => plain = from_hex(v),
            _ => {}
        }
    }
    Some((node?, plain.or(wire)?))
}

/// Decodes lower- or upper-case hex; `None` for odd length or other characters.
fn from_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.is_ascii() {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

#[cfg(test)]
mod capture_tests {
    use super::parse_capture_line;

    #[test]
    fn plain_is_preferred_and_other_lines_are_skipped() {
        let t = "2026-11-12T20:15:03Z";
        assert_eq!(
            parse_capture_line(&format!(
                "{t} frame node=9 cc=notification wire=9f03aa plain=7105"
            )),
            Some((9, vec![0x71, 0x05]))
        );
        assert_eq!(
            parse_capture_line(&format!("{t} frame node=3 wire=800350")),
            Some((3, vec![0x80, 0x03, 0x50]))
        );
        assert_eq!(
            parse_capture_line(&format!("{t} event node   3 plain battery 80%")),
            None
        );
        assert_eq!(
            parse_capture_line("# zwave-cli watch capture, home DEADBEEF"),
            None
        );
        assert_eq!(
            parse_capture_line(&format!("{t} frame node=3 wire=80035")),
            None
        );
        assert_eq!(parse_capture_line(""), None);
    }
}
