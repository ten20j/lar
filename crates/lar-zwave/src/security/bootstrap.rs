//! The S2 pairing state machine: a pure function of its inputs, with no clock and no I/O.
//! The caller (card IN's `include`) carries out each [`Action`] and feeds back what happens,
//! including timer expiry (card BS).

#![allow(unused_variables)] // bodies are `todo!()` until card BS

use std::fmt;
use std::time::Duration;

use super::crypto::DerivedKeys;
use super::s2::KeyRef;
use super::{Keys, Redacted, SecurityClass};
use crate::NodeId;

/// What Lar may grant (D63, D75).
#[derive(Clone, PartialEq, Eq)]
pub struct GrantPolicy {
    /// The sensor's PIN. `None`: grant S2 Unauthenticated only.
    pub pin: Option<u16>,
    /// Whether S2 Access Control may be granted.
    pub allow_access_control: bool,
}

impl fmt::Debug for GrantPolicy {
    // The PIN must never reach a log (rule 6).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GrantPolicy")
            .field("pin", &self.pin.map(|_| "<redacted>"))
            .field("allow_access_control", &self.allow_access_control)
            .finish()
    }
}

/// The timers of the pairing flow (the specification's TA1…TA5 and TAI1…; card BS confirms).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timer {
    /// Waiting for the KEX Report.
    Ta1,
    /// Waiting for the Public Key Report.
    Ta2,
    /// Waiting for the Echo of the KEX Set.
    Ta3,
    /// Waiting for the Network Key Report.
    Ta4,
    /// Waiting for the Transfer End.
    Ta5,
    /// The joining node's waits (for `Joining`).
    Tai1,
    /// The joining node's waits (for `Joining`).
    Tai2,
}

/// One thing that happened, as the state machine sees it.
pub enum Input<'a> {
    /// Pairing starts.
    Start,
    /// A Security 2 command from the node: plain (from `Outcome::NotEncrypted`) or decrypted
    /// (with the key used).
    FromNode {
        /// The command.
        plain: &'a [u8],
        /// The key it was decrypted with; `None` if it was not encrypted.
        key: Option<KeyRef>,
    },
    /// A timer ran out.
    TimerFired(Timer),
    /// A frame to the node could not be sent.
    SendFailed,
}

impl fmt::Debug for Input<'_> {
    // Commands during pairing carry keys, so only lengths are shown.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Input::Start => f.write_str("Start"),
            Input::FromNode { plain, key } => f
                .debug_struct("FromNode")
                .field("plain", &Redacted(plain.len()))
                .field("key", key)
                .finish(),
            Input::TimerFired(t) => f.debug_tuple("TimerFired").field(t).finish(),
            Input::SendFailed => f.write_str("SendFailed"),
        }
    }
}

/// What the caller must do next.
#[derive(PartialEq)]
pub enum Action {
    /// Send this S2 command to the node, plain (`key: None`) or encrypted with `key`.
    Send {
        /// The command.
        plain: Vec<u8>,
        /// The key to encrypt with, if any.
        key: Option<KeyRef>,
    },
    /// Tell the S2 layer which key to use with the node now.
    UseKey(KeyRef),
    /// Tell the S2 layer the temporary keys, once known.
    SetTempKeys(DerivedKeys),
    /// Start a timer.
    StartTimer(Timer, Duration),
    /// Stop a timer.
    StopTimer(Timer),
    /// For the user: the DSK digits the node sent after the PIN block, to compare with its label.
    ShowDsk(String),
    /// Pairing worked, with these classes granted.
    Done {
        /// The granted classes.
        granted: Vec<SecurityClass>,
    },
    /// Pairing failed, after sending KEX Fail where the specification says to.
    Failed(String),
}

impl fmt::Debug for Action {
    // `Send` may carry a network key, so only its length is shown.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Action::Send { plain, key } => f
                .debug_struct("Send")
                .field("plain", &Redacted(plain.len()))
                .field("key", key)
                .finish(),
            Action::UseKey(k) => f.debug_tuple("UseKey").field(k).finish(),
            Action::SetTempKeys(k) => f.debug_tuple("SetTempKeys").field(k).finish(),
            Action::StartTimer(t, d) => f.debug_tuple("StartTimer").field(t).field(d).finish(),
            Action::StopTimer(t) => f.debug_tuple("StopTimer").field(t).finish(),
            Action::ShowDsk(d) => f.debug_tuple("ShowDsk").field(d).finish(),
            Action::Done { granted } => f.debug_struct("Done").field("granted", granted).finish(),
            Action::Failed(why) => f.debug_tuple("Failed").field(why).finish(),
        }
    }
}

/// The controller's side.
pub struct Including {
    #[allow(dead_code)] // the fields are read once card BS fills the bodies
    own: NodeId,
    #[allow(dead_code)]
    node: NodeId,
    #[allow(dead_code)]
    keys: Keys,
    #[allow(dead_code)]
    policy: GrantPolicy,
}

impl Including {
    /// Pairing of `node`, by the controller `own`.
    pub fn new(own: NodeId, node: NodeId, keys: &Keys, policy: GrantPolicy) -> Self {
        todo!("card BS")
    }

    /// Feeds one input; returns what to do.
    pub fn step(&mut self, input: Input<'_>) -> Vec<Action> {
        todo!("card BS")
    }
}

/// The sensor's side, for `SimNode` (card IN's tests and card E).
pub struct Joining {
    #[allow(dead_code)] // the fields are read once card BS fills the bodies
    own: NodeId,
    #[allow(dead_code)]
    requested: Vec<SecurityClass>,
}

impl Joining {
    /// A joining node that asks for these classes.
    pub fn new(own: NodeId, requested: Vec<SecurityClass>) -> Self {
        todo!("card BS")
    }

    /// What the "label" says: the PIN of this node's public key.
    pub fn pin(&self) -> u16 {
        todo!("card BS")
    }

    /// Feeds one input; returns what to do.
    pub fn step(&mut self, input: Input<'_>) -> Vec<Action> {
        todo!("card BS")
    }

    /// The keys the controller granted; available after `Action::Done`.
    pub fn granted_keys(&self) -> Option<Keys> {
        todo!("card BS")
    }
}
