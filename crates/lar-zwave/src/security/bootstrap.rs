//! The S2 pairing state machine: a pure function of its inputs, with no clock and no I/O.
//! The caller (card IN's `include`) carries out each [`Action`] and feeds back what happens,
//! including timer expiry (card BS).
//!
//! Protocol sources (facts only, no code copied):
//! - Z-Wave Alliance, *Application, Management and Transport Command Class Specification*,
//!   Security 2 Command Class, bootstrapping (KEX Get/Report/Set/Fail, Public Key Report,
//!   Network Key Get/Report/Verify, Transfer End, and the timers TA1..TA5, TAI1, TAI2,
//!   TB1..TB5).
//! - Z-Wave JS (MIT): `packages/cc/src/cc/Security2CC.ts` for the byte layouts of each command,
//!   `packages/cc/src/lib/_Types.ts` (`Security2Command`) for the command ids,
//!   `packages/cc/src/lib/Security2/shared.ts` (`inclusionTimeouts`, `KEXFailType`) for the
//!   timers and the KEX Fail codes, and `packages/zwave-js/src/lib/controller/Controller.ts`
//!   (`bootstrapLifelineAndS2` and the S2 bootstrap method, search `getKeyExchangeParameters`)
//!   for the order of the steps and the checks on each.
//!
//! The flow, with the controller on the left:
//!
//! ```text
//! KEX Get                 ->            (plain)
//!                         <-  KEX Report (plain)           TA1
//! KEX Set                 ->            (plain)
//!                         <-  Public Key Report (plain)    TA2
//! Public Key Report       ->            (plain)            then both derive the temporary key
//!                         <-  KEX Set, echo (temp key)     TAI2
//! KEX Report, echo        ->            (temp key)
//! for each granted key:
//!                         <-  Network Key Get (temp key)   TA3
//! Network Key Report      ->            (temp key)
//!                         <-  Network Key Verify (new key) TA4
//! Transfer End, verified  ->            (temp key)
//!                         <-  Transfer End, complete       TA5
//! ```
//!
//! The joining node's Public Key Report hides its first two bytes when it was granted S2
//! Authenticated or S2 Access Control; the controller fills them in from the PIN the user typed.

use std::fmt;
use std::time::Duration;

use super::crypto::{DerivedKeys, KeyPair, dsk_pin, dsk_text, temp_keys};
use super::s2::KeyRef;
use super::{Keys, NetworkKey, Redacted, SecurityClass};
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

/// The timers of the pairing flow.
///
/// `Including` uses `Ta1`..`Ta5` (10 s each) and `Tai2` (240 s, from sending its public key to
/// receiving the KEX Set echo). It never needs the specification's `TAI1` (the user granting
/// keys), because the caller's [`GrantPolicy`] already says what to grant. `Joining` uses
/// `Tai1` for its two long waits (the specification's TB1, 30 s, and TB2, 240 s) and `Tai2`
/// for its short waits (TB3..TB5, 10 s each).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timer {
    /// Waiting for the KEX Report.
    Ta1,
    /// Waiting for the Public Key Report.
    Ta2,
    /// Waiting for the Network Key Get (after the KEX Report echo or a Transfer End).
    Ta3,
    /// Waiting for the Network Key Verify.
    Ta4,
    /// Waiting for the node's final Transfer End.
    Ta5,
    /// The joining node's long waits (for `Joining`); see the type's note.
    Tai1,
    /// `Including`: waiting for the KEX Set echo. `Joining`: its short waits.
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
///
/// `UseKey(k)` means: from now on, `k` is the key for this node, for what is sent and for what
/// is received. The machine emits it at the moment the peer switches: after sending a Network Key
/// Report (the node answers under the new key), and before the Transfer End that goes back under
/// the temporary key. Actions must be carried out in order.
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

// ---------------------------------------------------------------------------------------------
// Wire format (Security 2 command class, 0x9F).

/// The Security 2 command class id.
const CC_S2: u8 = 0x9F;
const KEX_GET: u8 = 0x04;
const KEX_REPORT: u8 = 0x05;
const KEX_SET: u8 = 0x06;
const KEX_FAIL: u8 = 0x07;
const PUBLIC_KEY_REPORT: u8 = 0x08;
const NETWORK_KEY_GET: u8 = 0x09;
const NETWORK_KEY_REPORT: u8 = 0x0A;
const NETWORK_KEY_VERIFY: u8 = 0x0B;
const TRANSFER_END: u8 = 0x0C;

/// KEX Fail types (the specification's KEX_FAIL_*).
mod fail {
    /// No key the node asked for can be granted.
    pub const KEX_KEY: u8 = 0x01;
    /// No common KEX scheme.
    pub const KEX_SCHEME: u8 = 0x02;
    /// No common ECDH curve.
    pub const KEX_CURVES: u8 = 0x03;
    /// Bootstrapping cancelled (also used for timeouts and odd frames).
    pub const CANCEL: u8 = 0x06;
    /// A command came with the wrong security level (plain, or the wrong key).
    pub const AUTH: u8 = 0x07;
    /// A key was requested that was not granted.
    pub const GET: u8 = 0x08;
    /// A key could not be verified.
    pub const VERIFY: u8 = 0x09;
    /// An echo differs from the original.
    pub const REPORT: u8 = 0x0A;
}

/// KEX scheme 1 is bit 1 of the scheme byte (bit 0 is unused).
const SCHEME_1: u8 = 0x02;
/// Curve25519 is bit 0 of the curve byte.
const CURVE_25519: u8 = 0x01;
/// The three S2 key bits in a key byte (bit 7 is S0, which this phase does not grant).
const S2_KEY_BITS: u8 = 0x07;

const TIMEOUT_SHORT: u64 = 10;
const TIMEOUT_LONG: u64 = 240;
const TIMEOUT_TB1: u64 = 30;

fn frame(cmd: u8, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(2 + payload.len());
    v.push(CC_S2);
    v.push(cmd);
    v.extend_from_slice(payload);
    v
}

fn send(plain: Vec<u8>, key: Option<KeyRef>) -> Action {
    Action::Send { plain, key }
}

/// The key bit of a class in KEX and Network Key commands.
fn class_bit(c: SecurityClass) -> u8 {
    match c {
        SecurityClass::S2Unauthenticated => 0x01,
        SecurityClass::S2Authenticated => 0x02,
        SecurityClass::S2AccessControl => 0x04,
    }
}

/// The classes in a key byte, lowest first. Bits that are not S2 classes are ignored.
fn classes_in(mask: u8) -> Vec<SecurityClass> {
    [
        SecurityClass::S2Unauthenticated,
        SecurityClass::S2Authenticated,
        SecurityClass::S2AccessControl,
    ]
    .into_iter()
    .filter(|c| mask & class_bit(*c) != 0)
    .collect()
}

fn mask_of(classes: &[SecurityClass]) -> u8 {
    classes.iter().fold(0, |m, c| m | class_bit(*c))
}

/// The class named by a byte with exactly one S2 key bit set.
fn single_class(mask: u8) -> Option<SecurityClass> {
    let classes = classes_in(mask);
    if mask & !S2_KEY_BITS == 0 && classes.len() == 1 {
        classes.first().copied()
    } else {
        None
    }
}

fn hides_pin_block(granted: &[SecurityClass]) -> bool {
    granted.iter().any(|c| {
        matches!(
            c,
            SecurityClass::S2Authenticated | SecurityClass::S2AccessControl
        )
    })
}

/// KEX Report and KEX Set share one layout: flags, schemes, curves, keys.
struct Kex {
    echo: bool,
    csa: bool,
    schemes: u8,
    curves: u8,
    keys: u8,
    raw: [u8; 4],
}

fn parse_kex(f: &[u8]) -> Option<Kex> {
    let [flags, schemes, curves, keys] = *f.get(2..6)?.first_chunk::<4>()?;
    Some(Kex {
        echo: flags & 0x01 != 0,
        csa: flags & 0x02 != 0,
        schemes,
        curves,
        keys,
        raw: [flags, schemes, curves, keys],
    })
}

/// The same four bytes with the echo flag set.
fn echoed(raw: [u8; 4]) -> [u8; 4] {
    [raw[0] | 0x01, raw[1], raw[2], raw[3]]
}

/// A Public Key Report: whether it comes from the including node, and the key.
fn parse_public_key(f: &[u8]) -> Option<(bool, [u8; 32])> {
    let flags = *f.get(2)?;
    let key = *f.get(3..35)?.first_chunk::<32>()?;
    Some((flags & 0x01 != 0, key))
}

fn network_key_from_bytes(bytes: &[u8]) -> Option<NetworkKey> {
    let mut hex = String::with_capacity(32);
    for b in bytes {
        hex.push_str(&format!("{b:02x}"));
    }
    NetworkKey::from_hex(&hex).ok()
}

/// Timer bookkeeping and the failure path, shared by both sides.
#[derive(Default)]
struct Run {
    timer: Option<Timer>,
    finished: bool,
}

impl Run {
    fn arm(&mut self, out: &mut Vec<Action>, t: Timer, secs: u64) {
        self.disarm(out);
        out.push(Action::StartTimer(t, Duration::from_secs(secs)));
        self.timer = Some(t);
    }

    fn disarm(&mut self, out: &mut Vec<Action>) {
        if let Some(t) = self.timer.take() {
            out.push(Action::StopTimer(t));
        }
    }

    /// Ends pairing with a failure, sending KEX Fail (plain, as the specification allows) first
    /// when `code` is given. Nothing is sent after this.
    fn fail(&mut self, code: Option<u8>, why: impl Into<String>) -> Vec<Action> {
        let mut out = Vec::new();
        self.disarm(&mut out);
        self.finished = true;
        if let Some(c) = code {
            out.push(send(frame(KEX_FAIL, &[c]), None));
        }
        out.push(Action::Failed(why.into()));
        out
    }

    /// Ends pairing without sending anything (the peer sent KEX Fail).
    fn peer_failed(&mut self, f: &[u8]) -> Vec<Action> {
        let code = f.get(2).copied().unwrap_or(0);
        self.fail(
            None,
            format!("the other side cancelled pairing (KEX Fail type {code})"),
        )
    }

    /// Ends pairing with success.
    fn done(&mut self, granted: Vec<SecurityClass>) -> Vec<Action> {
        let mut out = Vec::new();
        self.disarm(&mut out);
        self.finished = true;
        out.push(Action::Done { granted });
        out
    }

    /// Handles the input kinds both sides treat the same way. `None`: the side must look at it.
    fn common(&mut self, input: &Input<'_>, started: bool) -> Option<Vec<Action>> {
        if self.finished {
            return Some(Vec::new());
        }
        match input {
            // A timer that was already stopped can still fire in the caller's queue.
            Input::TimerFired(t) => Some(if self.timer == Some(*t) {
                self.timer = None;
                self.fail(
                    Some(fail::CANCEL),
                    format!("pairing timed out waiting for the node ({t:?})"),
                )
            } else {
                Vec::new()
            }),
            Input::SendFailed => Some(if started {
                self.fail(
                    Some(fail::CANCEL),
                    "a pairing command could not be sent to the node",
                )
            } else {
                Vec::new()
            }),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The controller's side.

#[derive(Clone, Copy, PartialEq, Eq)]
enum IState {
    Idle,
    WaitReport,
    WaitPublicKey,
    WaitEcho,
    WaitKeyGet,
    WaitVerify(SecurityClass),
    WaitTransferEnd,
}

/// The controller's side.
pub struct Including {
    #[allow(dead_code)] // kept for debugging; the commands carry no node ids
    own: NodeId,
    #[allow(dead_code)]
    node: NodeId,
    keys: Keys,
    policy: GrantPolicy,
    state: IState,
    run: Run,
    /// The four payload bytes of the node's KEX Report, to echo back.
    report: [u8; 4],
    /// The four payload bytes of the KEX Set sent.
    set: [u8; 4],
    granted: Vec<SecurityClass>,
    transferred: Vec<SecurityClass>,
}

impl Including {
    /// Pairing of `node`, by the controller `own`.
    pub fn new(own: NodeId, node: NodeId, keys: &Keys, policy: GrantPolicy) -> Self {
        Including {
            own,
            node,
            keys: keys.clone(),
            policy,
            state: IState::Idle,
            run: Run::default(),
            report: [0; 4],
            set: [0; 4],
            granted: Vec::new(),
            transferred: Vec::new(),
        }
    }

    /// Feeds one input; returns what to do.
    pub fn step(&mut self, input: Input<'_>) -> Vec<Action> {
        if let Some(out) = self.run.common(&input, self.state != IState::Idle) {
            return out;
        }
        match input {
            Input::Start => {
                if self.state != IState::Idle {
                    return Vec::new();
                }
                self.state = IState::WaitReport;
                let mut out = vec![send(frame(KEX_GET, &[]), None)];
                self.run.arm(&mut out, Timer::Ta1, TIMEOUT_SHORT);
                out
            }
            Input::FromNode { plain, key } => self.on_frame(plain, key),
            Input::TimerFired(_) | Input::SendFailed => Vec::new(),
        }
    }

    /// The classes that may be granted out of those asked for (D63): Unauthenticated always,
    /// Authenticated and Access Control only with a PIN (Access Control also only if allowed),
    /// and only where Lar has the key.
    fn grantable(&self, asked: &[SecurityClass]) -> Vec<SecurityClass> {
        asked
            .iter()
            .copied()
            .filter(|c| {
                let allowed = match c {
                    SecurityClass::S2Unauthenticated => true,
                    SecurityClass::S2Authenticated => self.policy.pin.is_some(),
                    SecurityClass::S2AccessControl => {
                        self.policy.pin.is_some() && self.policy.allow_access_control
                    }
                };
                allowed && self.keys.get(*c).is_some()
            })
            .collect()
    }

    fn on_frame(&mut self, f: &[u8], key: Option<KeyRef>) -> Vec<Action> {
        if self.state == IState::Idle || f.len() < 2 || f[0] != CC_S2 {
            return Vec::new();
        }
        let cmd = f[1];
        if cmd == KEX_FAIL {
            return self.run.peer_failed(f);
        }
        match (self.state, cmd) {
            (IState::WaitReport, KEX_REPORT) => self.on_kex_report(f, key),
            (IState::WaitPublicKey, PUBLIC_KEY_REPORT) => self.on_public_key(f, key),
            (IState::WaitEcho, KEX_SET) => self.on_echo(f, key),
            (IState::WaitKeyGet, NETWORK_KEY_GET) => self.on_key_get(f, key),
            (IState::WaitVerify(class), NETWORK_KEY_VERIFY) => self.on_verify(class, key),
            (IState::WaitTransferEnd, TRANSFER_END) => self.on_transfer_end(f, key),
            // A repeat of an earlier command (the node retries) or one out of turn: wait on.
            _ => Vec::new(),
        }
    }

    fn on_kex_report(&mut self, f: &[u8], key: Option<KeyRef>) -> Vec<Action> {
        if key.is_some() {
            return self
                .run
                .fail(Some(fail::AUTH), "the KEX Report was encrypted");
        }
        let Some(kex) = parse_kex(f) else {
            return self
                .run
                .fail(Some(fail::CANCEL), "the KEX Report is too short");
        };
        if kex.echo {
            return self
                .run
                .fail(Some(fail::VERIFY), "the KEX Report has the echo flag set");
        }
        if kex.schemes & SCHEME_1 == 0 {
            return self.run.fail(
                Some(fail::KEX_SCHEME),
                "the node does not support KEX scheme 1",
            );
        }
        if kex.curves & CURVE_25519 == 0 {
            return self.run.fail(
                Some(fail::KEX_CURVES),
                "the node does not support Curve25519",
            );
        }
        if kex.csa {
            // Client-side authentication is not supported (Z-Wave JS cancels here too).
            return self.run.fail(
                Some(fail::CANCEL),
                "the node asks for client-side authentication",
            );
        }
        let granted = self.grantable(&classes_in(kex.keys));
        if granted.is_empty() {
            return self.run.fail(
                Some(fail::KEX_KEY),
                format!(
                    "none of the security classes the node asked for can be granted \
                     (it asked for {:?}; a PIN is needed for S2 Authenticated)",
                    classes_in(kex.keys)
                ),
            );
        }
        self.report = kex.raw;
        // KEX Set: no echo, no CSA, scheme 1, Curve25519, the granted keys.
        self.set = [0, SCHEME_1, CURVE_25519, mask_of(&granted)];
        self.granted = granted;
        self.state = IState::WaitPublicKey;
        let mut out = vec![send(frame(KEX_SET, &self.set), None)];
        self.run.arm(&mut out, Timer::Ta2, TIMEOUT_SHORT);
        out
    }

    fn on_public_key(&mut self, f: &[u8], key: Option<KeyRef>) -> Vec<Action> {
        if key.is_some() {
            return self
                .run
                .fail(Some(fail::AUTH), "the Public Key Report was encrypted");
        }
        let Some((from_including, mut node_pub)) = parse_public_key(f) else {
            return self
                .run
                .fail(Some(fail::CANCEL), "the Public Key Report is too short");
        };
        if from_including {
            return self.run.fail(
                Some(fail::CANCEL),
                "the node's Public Key Report claims to come from the including node",
            );
        }
        let Ok(pair) = KeyPair::generate() else {
            return self
                .run
                .fail(Some(fail::CANCEL), "could not make an X25519 key pair");
        };
        let my_pub = pair.public();
        // Our key goes out first, so the node does not give up while we work.
        let mut report = vec![0x01];
        report.extend_from_slice(&my_pub);
        let mut out = vec![send(frame(PUBLIC_KEY_REPORT, &report), None)];
        self.run.arm(&mut out, Timer::Tai2, TIMEOUT_LONG);

        // The node hides the first two bytes of its key when it asks for a key that needs a PIN;
        // the PIN is those two bytes as one number. Without the right PIN the keys below differ.
        if hides_pin_block(&self.granted)
            && let Some(pin) = self.policy.pin
        {
            node_pub[..2].copy_from_slice(&pin.to_be_bytes());
        }
        // The first block of the DSK is the PIN, which the user already has.
        let dsk = dsk_text(&node_pub);
        let rest = dsk.split_once('-').map_or(dsk.as_str(), |(_, rest)| rest);
        out.push(Action::ShowDsk(rest.to_owned()));

        let Ok(shared) = pair.agree(&node_pub) else {
            let mut fail = self
                .run
                .fail(Some(fail::CANCEL), "the node's public key was refused");
            out.append(&mut fail);
            return out;
        };
        out.push(Action::SetTempKeys(temp_keys(&shared, &my_pub, &node_pub)));
        out.push(Action::UseKey(KeyRef::Temp));
        self.state = IState::WaitEcho;
        out
    }

    fn on_echo(&mut self, f: &[u8], key: Option<KeyRef>) -> Vec<Action> {
        if key != Some(KeyRef::Temp) {
            return self.run.fail(
                Some(fail::AUTH),
                "the KEX Set echo was not encrypted with the temporary key (wrong PIN?)",
            );
        }
        let Some(kex) = parse_kex(f) else {
            return self
                .run
                .fail(Some(fail::CANCEL), "the KEX Set echo is too short");
        };
        if !kex.echo || kex.raw != echoed(self.set) {
            return self.run.fail(
                Some(fail::AUTH),
                "the KEX Set echo differs from the KEX Set sent",
            );
        }
        self.state = IState::WaitKeyGet;
        let mut out = vec![send(
            frame(KEX_REPORT, &echoed(self.report)),
            Some(KeyRef::Temp),
        )];
        self.run.arm(&mut out, Timer::Ta3, TIMEOUT_SHORT);
        out
    }

    fn on_key_get(&mut self, f: &[u8], key: Option<KeyRef>) -> Vec<Action> {
        if key != Some(KeyRef::Temp) {
            return self.run.fail(
                Some(fail::AUTH),
                "the Network Key Get was not encrypted with the temporary key",
            );
        }
        let Some(class) = f.get(2).copied().and_then(single_class) else {
            return self.run.fail(
                Some(fail::GET),
                "the Network Key Get names no single S2 key",
            );
        };
        if !self.granted.contains(&class) || self.transferred.contains(&class) {
            return self.run.fail(
                Some(fail::GET),
                format!(
                    "the node asked for a key it was not granted: {}",
                    class.name()
                ),
            );
        }
        let Some(network_key) = self.keys.get(class) else {
            return self
                .run
                .fail(Some(fail::CANCEL), "Lar has no key for the requested class");
        };
        let mut payload = vec![class_bit(class)];
        payload.extend_from_slice(network_key.bytes());
        self.state = IState::WaitVerify(class);
        let mut out = vec![
            send(frame(NETWORK_KEY_REPORT, &payload), Some(KeyRef::Temp)),
            // The node proves it got the key by sending the Verify under it.
            Action::UseKey(KeyRef::Class(class)),
        ];
        self.run.arm(&mut out, Timer::Ta4, TIMEOUT_SHORT);
        out
    }

    fn on_verify(&mut self, class: SecurityClass, key: Option<KeyRef>) -> Vec<Action> {
        match key {
            Some(KeyRef::Class(c)) if c == class => {}
            None => {
                return self
                    .run
                    .fail(Some(fail::AUTH), "the Network Key Verify was not encrypted");
            }
            Some(_) => {
                return self.run.fail(
                    Some(fail::VERIFY),
                    format!(
                        "the Network Key Verify was not encrypted with the new key ({})",
                        class.name()
                    ),
                );
            }
        }
        self.transferred.push(class);
        // The Transfer End goes back under the temporary key, whatever comes next.
        let mut out = vec![
            Action::UseKey(KeyRef::Temp),
            send(frame(TRANSFER_END, &[0x02]), Some(KeyRef::Temp)),
        ];
        if self.transferred.len() == self.granted.len() {
            self.state = IState::WaitTransferEnd;
            self.run.arm(&mut out, Timer::Ta5, TIMEOUT_SHORT);
        } else {
            self.state = IState::WaitKeyGet;
            self.run.arm(&mut out, Timer::Ta3, TIMEOUT_SHORT);
        }
        out
    }

    fn on_transfer_end(&mut self, f: &[u8], key: Option<KeyRef>) -> Vec<Action> {
        if key.is_none() {
            return self
                .run
                .fail(Some(fail::AUTH), "the final Transfer End was not encrypted");
        }
        let Some(flags) = f.get(2) else {
            return self
                .run
                .fail(Some(fail::CANCEL), "the Transfer End is too short");
        };
        if flags & 0x01 == 0 {
            return self.run.fail(
                Some(fail::VERIFY),
                "the node did not confirm that the key exchange is complete",
            );
        }
        let mut granted = self.granted.clone();
        granted.sort();
        self.run.done(granted)
    }
}

// ---------------------------------------------------------------------------------------------
// The sensor's side.

#[derive(Clone, Copy, PartialEq, Eq)]
enum JState {
    Idle,
    WaitKexGet,
    WaitKexSet,
    WaitPublicKey,
    WaitReportEcho,
    WaitNetworkKey(SecurityClass),
    WaitTransferEnd(SecurityClass),
}

/// The sensor's side, for `SimNode` (card IN's tests and card E).
pub struct Joining {
    #[allow(dead_code)] // kept for debugging
    own: NodeId,
    requested: Vec<SecurityClass>,
    /// `None` after the key was used, or if the system could not make one.
    pair: Option<KeyPair>,
    public: [u8; 32],
    state: JState,
    run: Run,
    /// The four payload bytes of our KEX Report.
    report: [u8; 4],
    /// The four payload bytes of the KEX Set we accepted.
    set: [u8; 4],
    granted: Vec<SecurityClass>,
    /// Granted classes still to ask for, highest class last (popped from the end).
    to_request: Vec<SecurityClass>,
    received: Keys,
    got_any_key: bool,
}

impl Joining {
    /// A joining node that asks for these classes.
    pub fn new(own: NodeId, requested: Vec<SecurityClass>) -> Self {
        let (pair, public) = match KeyPair::generate() {
            Ok(p) => {
                let public = p.public();
                (Some(p), public)
            }
            // `Start` reports this as a failure; a broken system generator is not recoverable.
            Err(_) => (None, [0; 32]),
        };
        Joining {
            own,
            requested,
            pair,
            public,
            state: JState::Idle,
            run: Run::default(),
            report: [0; 4],
            set: [0; 4],
            granted: Vec::new(),
            to_request: Vec::new(),
            received: Keys::default(),
            got_any_key: false,
        }
    }

    /// What the "label" says: the PIN of this node's public key.
    pub fn pin(&self) -> u16 {
        dsk_pin(&self.public)
    }

    /// Feeds one input; returns what to do.
    pub fn step(&mut self, input: Input<'_>) -> Vec<Action> {
        if let Some(out) = self.run.common(&input, self.state != JState::Idle) {
            return out;
        }
        match input {
            Input::Start => {
                if self.state != JState::Idle {
                    return Vec::new();
                }
                if self.pair.is_none() {
                    return self.run.fail(None, "could not make an X25519 key pair");
                }
                self.state = JState::WaitKexGet;
                let mut out = Vec::new();
                self.run.arm(&mut out, Timer::Tai1, TIMEOUT_TB1);
                out
            }
            Input::FromNode { plain, key } => self.on_frame(plain, key),
            Input::TimerFired(_) | Input::SendFailed => Vec::new(),
        }
    }

    /// The keys the controller granted, so far; complete after `Action::Done`. A node needs the
    /// first key before `Done`: it sends its Network Key Verify under it.
    pub fn granted_keys(&self) -> Option<Keys> {
        self.got_any_key.then(|| self.received.clone())
    }

    fn on_frame(&mut self, f: &[u8], key: Option<KeyRef>) -> Vec<Action> {
        if f.len() < 2 || f[0] != CC_S2 {
            return Vec::new();
        }
        let cmd = f[1];
        if cmd == KEX_FAIL {
            return self.run.peer_failed(f);
        }
        match (self.state, cmd) {
            // Without `Start`, the first KEX Get also begins pairing.
            (JState::Idle | JState::WaitKexGet, KEX_GET) => self.on_kex_get(key),
            (JState::WaitKexSet, KEX_SET) => self.on_kex_set(f, key),
            (JState::WaitPublicKey, PUBLIC_KEY_REPORT) => self.on_public_key(f, key),
            (JState::WaitReportEcho, KEX_REPORT) => self.on_report_echo(f, key),
            (JState::WaitNetworkKey(class), NETWORK_KEY_REPORT) => {
                self.on_network_key(class, f, key)
            }
            (JState::WaitTransferEnd(_), TRANSFER_END) => self.on_transfer_end(f, key),
            _ => Vec::new(),
        }
    }

    fn on_kex_get(&mut self, key: Option<KeyRef>) -> Vec<Action> {
        if key.is_some() {
            return self.run.fail(Some(fail::AUTH), "the KEX Get was encrypted");
        }
        self.report = [0, SCHEME_1, CURVE_25519, mask_of(&self.requested)];
        self.state = JState::WaitKexSet;
        let mut out = vec![send(frame(KEX_REPORT, &self.report), None)];
        self.run.arm(&mut out, Timer::Tai1, TIMEOUT_LONG);
        out
    }

    fn on_kex_set(&mut self, f: &[u8], key: Option<KeyRef>) -> Vec<Action> {
        if key.is_some() {
            return self.run.fail(Some(fail::AUTH), "the KEX Set was encrypted");
        }
        let Some(kex) = parse_kex(f) else {
            return self
                .run
                .fail(Some(fail::CANCEL), "the KEX Set is too short");
        };
        if kex.echo {
            return self.run.fail(
                Some(fail::VERIFY),
                "the first KEX Set has the echo flag set",
            );
        }
        if kex.schemes != SCHEME_1 {
            return self.run.fail(
                Some(fail::KEX_SCHEME),
                "the KEX Set selects an unsupported scheme",
            );
        }
        if kex.curves != CURVE_25519 {
            return self.run.fail(
                Some(fail::KEX_CURVES),
                "the KEX Set selects an unsupported curve",
            );
        }
        let granted = classes_in(kex.keys);
        let asked = mask_of(&self.requested);
        if granted.is_empty() || kex.keys & !asked != 0 {
            return self.run.fail(
                Some(fail::KEX_KEY),
                "the KEX Set grants keys the node did not ask for",
            );
        }
        self.set = kex.raw;
        // Keys are requested from the highest class down.
        self.to_request = granted.clone();
        self.granted = granted;
        let mut shown = self.public;
        if hides_pin_block(&self.granted) {
            // The PIN block stays secret: the user types it from the label.
            shown[..2].fill(0);
        }
        let mut payload = vec![0x00];
        payload.extend_from_slice(&shown);
        self.state = JState::WaitPublicKey;
        let mut out = vec![send(frame(PUBLIC_KEY_REPORT, &payload), None)];
        self.run.arm(&mut out, Timer::Tai2, TIMEOUT_SHORT);
        out
    }

    fn on_public_key(&mut self, f: &[u8], key: Option<KeyRef>) -> Vec<Action> {
        if key.is_some() {
            return self
                .run
                .fail(Some(fail::AUTH), "the Public Key Report was encrypted");
        }
        let Some((from_including, controller_pub)) = parse_public_key(f) else {
            return self
                .run
                .fail(Some(fail::CANCEL), "the Public Key Report is too short");
        };
        if !from_including {
            return self.run.fail(
                Some(fail::CANCEL),
                "the controller's key is not marked as the including node's",
            );
        }
        let Some(pair) = self.pair.take() else {
            return self.run.fail(Some(fail::CANCEL), "no key pair");
        };
        let Ok(shared) = pair.agree(&controller_pub) else {
            return self.run.fail(
                Some(fail::CANCEL),
                "the controller's public key was refused",
            );
        };
        let temp = temp_keys(&shared, &controller_pub, &self.public);
        let mut out = vec![
            Action::SetTempKeys(temp),
            Action::UseKey(KeyRef::Temp),
            send(frame(KEX_SET, &echoed(self.set)), Some(KeyRef::Temp)),
        ];
        self.state = JState::WaitReportEcho;
        self.run.arm(&mut out, Timer::Tai2, TIMEOUT_SHORT);
        out
    }

    fn on_report_echo(&mut self, f: &[u8], key: Option<KeyRef>) -> Vec<Action> {
        if key != Some(KeyRef::Temp) {
            return self.run.fail(
                Some(fail::AUTH),
                "the KEX Report echo was not encrypted with the temporary key",
            );
        }
        let Some(kex) = parse_kex(f) else {
            return self
                .run
                .fail(Some(fail::CANCEL), "the KEX Report echo is too short");
        };
        if !kex.echo || kex.raw != echoed(self.report) {
            return self.run.fail(
                Some(fail::REPORT),
                "the KEX Report echo differs from the KEX Report sent",
            );
        }
        self.request_next()
    }

    /// Asks for the next granted key (highest class first), or finishes if there is none.
    fn request_next(&mut self) -> Vec<Action> {
        let Some(class) = self.to_request.pop() else {
            return Vec::new();
        };
        self.state = JState::WaitNetworkKey(class);
        let mut out = vec![send(
            frame(NETWORK_KEY_GET, &[class_bit(class)]),
            Some(KeyRef::Temp),
        )];
        self.run.arm(&mut out, Timer::Tai2, TIMEOUT_SHORT);
        out
    }

    fn on_network_key(
        &mut self,
        asked: SecurityClass,
        f: &[u8],
        key: Option<KeyRef>,
    ) -> Vec<Action> {
        if key != Some(KeyRef::Temp) {
            return self.run.fail(
                Some(fail::AUTH),
                "the Network Key Report was not encrypted with the temporary key",
            );
        }
        let (Some(bit), Some(bytes)) = (f.get(2), f.get(3..19)) else {
            return self
                .run
                .fail(Some(fail::CANCEL), "the Network Key Report is too short");
        };
        if single_class(*bit) != Some(asked) {
            return self.run.fail(
                Some(fail::REPORT),
                "the Network Key Report is for a different key",
            );
        }
        let Some(network_key) = network_key_from_bytes(bytes) else {
            return self
                .run
                .fail(Some(fail::CANCEL), "the network key is not valid");
        };
        match asked {
            SecurityClass::S2Unauthenticated => {
                self.received.s2_unauthenticated = Some(network_key)
            }
            SecurityClass::S2Authenticated => self.received.s2_authenticated = Some(network_key),
            SecurityClass::S2AccessControl => self.received.s2_access_control = Some(network_key),
        }
        self.got_any_key = true;
        self.state = JState::WaitTransferEnd(asked);
        // The Verify goes out under the new key; the controller answers under the temporary key.
        let mut out = vec![
            Action::UseKey(KeyRef::Class(asked)),
            send(frame(NETWORK_KEY_VERIFY, &[]), Some(KeyRef::Class(asked))),
            Action::UseKey(KeyRef::Temp),
        ];
        self.run.arm(&mut out, Timer::Tai2, TIMEOUT_SHORT);
        out
    }

    fn on_transfer_end(&mut self, f: &[u8], key: Option<KeyRef>) -> Vec<Action> {
        if key != Some(KeyRef::Temp) {
            return self.run.fail(
                Some(fail::AUTH),
                "the Transfer End was not encrypted with the temporary key",
            );
        }
        let Some(flags) = f.get(2) else {
            return self
                .run
                .fail(Some(fail::CANCEL), "the Transfer End is too short");
        };
        if flags & 0x02 == 0 {
            return self.run.fail(
                Some(fail::VERIFY),
                "the controller did not accept the key verification",
            );
        }
        if !self.to_request.is_empty() {
            return self.request_next();
        }
        // All keys are in: tell the controller the exchange is complete. No answer is expected.
        let mut out = vec![send(frame(TRANSFER_END, &[0x01]), Some(KeyRef::Temp))];
        out.append(&mut self.run.done(self.granted.clone()));
        out
    }
}
