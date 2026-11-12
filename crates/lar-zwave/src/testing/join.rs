//! The pairing side of `SimNode`: playing a sensor that joins the network (card IN).
//!
//! [`SimJoiner`] runs card BS's `Joining` state machine on top of a real [`S2`] layer, so a test
//! can pair it through `MockStick` and the real driver. After pairing it answers the setup
//! questions of D65 (lifeline, wake-up interval, battery) the way a Ring sensor would, and records
//! every command it receives.

use std::sync::{Arc, Mutex, MutexGuard};

use super::SimResponder;
use crate::cc::ids;
use crate::security::bootstrap::{Action, Input, Joining};
use crate::security::s2::{Encapsulated, Outcome, S2};
use crate::security::{Keys, Random, SecurityClass};
use crate::{HomeId, NodeId};

/// The wake-up interval a fresh `SimJoiner` reports: 4 hours.
pub const DEFAULT_WAKE_UP_SECONDS: u32 = 14_400;
/// The battery level a fresh `SimJoiner` reports.
pub const DEFAULT_BATTERY: u8 = 87;

/// A fake sensor that joins the network. Cheap to clone; clones share one state.
#[derive(Clone)]
pub struct SimJoiner {
    state: Arc<Mutex<Joiner>>,
}

struct Joiner {
    controller: NodeId,
    joining: Joining,
    /// The sensor's S2 layer. It holds the controller's keys from the start; what the controller
    /// really sent is checked through [`SimJoiner::granted_keys`].
    s2: S2,
    /// `Joining` has no classes to ask for: the sensor speaks in the clear.
    plain_only: bool,
    paired: bool,
    class: Option<SecurityClass>,
    failure: Option<String>,
    received: Vec<Vec<u8>>,
    interval: u32,
    wake_destination: NodeId,
    battery: u8,
    /// Association groups set by the controller: (group, nodes).
    groups: Vec<(u8, Vec<NodeId>)>,
}

/// Locks the state; a panic in another test thread must not hide the result.
fn lock(m: &Mutex<Joiner>) -> MutexGuard<'_, Joiner> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl SimJoiner {
    /// A sensor `id` that asks for the `requested` classes (none: a sensor without S2).
    /// `keys` are the controller's keys, so the sensor can use whatever it is granted.
    pub fn new(
        id: NodeId,
        controller: NodeId,
        home: HomeId,
        requested: Vec<SecurityClass>,
        keys: &Keys,
        rng: Arc<dyn Random>,
    ) -> Self {
        let plain_only = requested.is_empty();
        SimJoiner {
            state: Arc::new(Mutex::new(Joiner {
                controller,
                joining: Joining::new(id, requested),
                s2: S2::new(id, home, keys, rng),
                plain_only,
                paired: false,
                class: None,
                failure: None,
                received: Vec::new(),
                interval: DEFAULT_WAKE_UP_SECONDS,
                wake_destination: 0,
                battery: DEFAULT_BATTERY,
                groups: Vec::new(),
            })),
        }
    }

    /// The PIN on the sensor's "label".
    pub fn pin(&self) -> u16 {
        lock(&self.state).joining.pin()
    }

    /// Whether the key exchange finished.
    pub fn paired(&self) -> bool {
        lock(&self.state).paired
    }

    /// The highest class the controller granted.
    pub fn class(&self) -> Option<SecurityClass> {
        lock(&self.state).class
    }

    /// Why the key exchange failed, if it did.
    pub fn failure(&self) -> Option<String> {
        lock(&self.state).failure.clone()
    }

    /// The keys the controller sent during pairing.
    pub fn granted_keys(&self) -> Option<Keys> {
        lock(&self.state).joining.granted_keys()
    }

    /// Every command received after pairing, decrypted, in order.
    pub fn received(&self) -> Vec<Vec<u8>> {
        lock(&self.state).received.clone()
    }

    /// The nodes the controller put in association group `group`.
    pub fn group(&self, group: u8) -> Vec<NodeId> {
        lock(&self.state)
            .groups
            .iter()
            .find(|(g, _)| *g == group)
            .map(|(_, n)| n.clone())
            .unwrap_or_default()
    }

    /// The node that gets the wake-up notifications now (0: none was set).
    pub fn wake_up_destination(&self) -> NodeId {
        lock(&self.state).wake_destination
    }

    /// Wraps `command` for the controller; the result is the frame to inject. With no SPAN it is
    /// a Nonce Get, and the command goes out when the Nonce Report reaches [`SimJoiner::handle`].
    pub fn secure(&self, command: &[u8]) -> Vec<u8> {
        let mut j = lock(&self.state);
        let to = j.controller;
        match j.s2.encapsulate(to, command) {
            Ok(Encapsulated::Frame(f) | Encapsulated::NeedNonce(f)) => f,
            // Nothing goes out; the test that asked for the impossible then sees no event.
            Err(_) => Vec::new(),
        }
    }

    /// What the sensor does with a command from the controller: the frames it answers with.
    pub fn handle(&self, payload: &[u8]) -> Vec<Vec<u8>> {
        let mut guard = lock(&self.state);
        let j = &mut *guard;
        let mut out = Vec::new();
        if payload.first() != Some(&ids::SECURITY_2) {
            j.command(payload.to_vec(), &mut out);
            return out;
        }
        let from = j.controller;
        match j.s2.receive(from, payload) {
            Outcome::NotEncrypted(plain) => j.pair_step(
                Input::FromNode {
                    plain: &plain,
                    key: None,
                },
                &mut out,
            ),
            Outcome::Decrypted { key, plain } => {
                if j.paired {
                    j.command(plain, &mut out);
                } else {
                    j.pair_step(
                        Input::FromNode {
                            plain: &plain,
                            key: Some(key),
                        },
                        &mut out,
                    );
                }
            }
            Outcome::Reply(r) | Outcome::Resend(r) => out.push(r),
            Outcome::Failed { reply, .. } => out.extend(reply),
            Outcome::SpanReady | Outcome::Ignored(_) => {}
        }
        out
    }

    /// For `MockStick::set_responder`: answers SendData to this node.
    pub fn responder(&self) -> SimResponder {
        let me = self.clone();
        Box::new(move |_node, payload| me.handle(payload))
    }
}

impl Joiner {
    /// Feeds the pairing state machine and carries out what it asks.
    fn pair_step(&mut self, input: Input<'_>, out: &mut Vec<Vec<u8>>) {
        for action in self.joining.step(input) {
            match action {
                Action::Send { plain, key: None } => out.push(plain),
                Action::Send {
                    plain,
                    key: Some(_),
                } => {
                    if let Ok(Encapsulated::Frame(f) | Encapsulated::NeedNonce(f)) =
                        self.s2.encapsulate(self.controller, &plain)
                    {
                        out.push(f);
                    }
                }
                Action::UseKey(k) => self.s2.use_key(self.controller, k),
                Action::SetTempKeys(k) => self.s2.set_temp_keys(self.controller, Some(k)),
                Action::Done { granted } => {
                    // The last frame (Transfer End) was sealed above, before the temporary key goes.
                    self.s2.set_temp_keys(self.controller, None);
                    self.class = granted.iter().max().copied();
                    if let Some(c) = self.class {
                        self.s2.set_class(self.controller, c);
                    }
                    self.paired = true;
                }
                Action::Failed(why) => self.failure = Some(why),
                Action::StartTimer(..) | Action::StopTimer(_) | Action::ShowDsk(_) => {}
            }
        }
    }

    /// A command after pairing: record it and answer the questions of D65.
    fn command(&mut self, plain: Vec<u8>, out: &mut Vec<Vec<u8>>) {
        let reply: Option<Vec<u8>> = match (plain.first().copied(), plain.get(1).copied()) {
            // Wake Up Interval Set: 3 bytes of seconds, then the node.
            (Some(ids::WAKE_UP), Some(0x04)) if plain.len() >= 6 => {
                self.interval = u32::from_be_bytes([0, plain[2], plain[3], plain[4]]);
                self.wake_destination = NodeId::from(plain[5]);
                None
            }
            (Some(ids::WAKE_UP), Some(0x05)) => {
                let s = self.interval.to_be_bytes();
                let dest = u8::try_from(self.wake_destination).unwrap_or(0);
                Some(vec![ids::WAKE_UP, 0x06, s[1], s[2], s[3], dest])
            }
            (Some(ids::BATTERY), Some(0x02)) => Some(vec![ids::BATTERY, 0x03, self.battery]),
            // Association and Multi Channel Association Set: group, then node ids.
            (Some(ids::ASSOCIATION | ids::MULTI_CHANNEL_ASSOCIATION), Some(0x01))
                if plain.len() >= 3 =>
            {
                let nodes = plain[3..].iter().map(|n| NodeId::from(*n)).collect();
                self.groups.retain(|(g, _)| *g != plain[2]);
                self.groups.push((plain[2], nodes));
                None
            }
            (Some(class @ (ids::ASSOCIATION | ids::MULTI_CHANNEL_ASSOCIATION)), Some(0x02))
                if plain.len() >= 3 =>
            {
                let group = plain[2];
                // Report: group, max nodes, reports to follow, node ids.
                let mut r = vec![class, 0x03, group, 5, 0];
                if let Some((_, nodes)) = self.groups.iter().find(|(g, _)| *g == group) {
                    r.extend(nodes.iter().filter_map(|n| u8::try_from(*n).ok()));
                }
                Some(r)
            }
            _ => None,
        };
        self.received.push(plain);
        if let Some(r) = reply {
            if self.plain_only {
                out.push(r);
            } else if let Ok(Encapsulated::Frame(f) | Encapsulated::NeedNonce(f)) =
                self.s2.encapsulate(self.controller, &r)
            {
                out.push(f);
            }
        }
    }
}
