//! S2 sessions: SPANs, nonces and encapsulation for each node (D64, card S2).
//!
//! Sources (facts only, no code copied):
//! - Z-Wave Alliance, Security 2 Command Class: Message Encapsulation, Nonce Get, Nonce Report,
//!   the extension format and the additional authenticated data.
//! - Z-Wave JS (MIT) `packages/cc/src/cc/Security2CC.ts` (`getAuthenticationData`,
//!   `Security2CCMessageEncapsulation.from` and `serialize`, `Security2CCNonceReport`),
//!   `packages/cc/src/lib/Security2/Extension.ts` (extension bytes and validation) and
//!   `packages/core/src/security/Manager2.ts` (SPAN states, sequence numbers).
//!
//! One deliberate difference from Z-Wave JS: when a frame does not decrypt with an existing
//! SPAN, Z-Wave JS tries up to five later nonces and a previous-nonce rule for crossing frames.
//! Here the answer is always a resync (a Nonce Report with SOS), as D64 says. The sensors
//! send one frame at a time, so a crossing is rare, and a resync costs one extra frame.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use super::crypto::{DerivedKeys, Span, ccm_open, ccm_seal, mix_entropy, network_keys};
use super::{Keys, Random, Redacted, SecurityClass};
use crate::{HomeId, NodeId};

/// The Security 2 command class id.
const CC_SECURITY_2: u8 = 0x9F;
const NONCE_GET: u8 = 0x01;
const NONCE_REPORT: u8 = 0x02;
const MESSAGE_ENCAPSULATION: u8 = 0x03;
/// KEX Get, KEX Report, KEX Set, KEX Fail and Public Key Report: never encrypted.
const PLAIN_COMMANDS: std::ops::RangeInclusive<u8> = 0x04..=0x08;

/// The CCM tag is 8 bytes (specification: Message Encapsulation).
const TAG_LEN: usize = 8;
/// Extension types (Extension.ts `S2ExtensionType`). The low 6 bits of the type byte.
const EXT_SPAN: u8 = 0x01;
const EXT_MPAN: u8 = 0x02;
const EXT_MGRP: u8 = 0x03;
const EXT_MOS: u8 = 0x04;
/// Bit 7 of the type byte: another extension follows. Bit 6: critical.
const EXT_MORE: u8 = 0x80;
const EXT_CRITICAL: u8 = 0x40;
/// A SPAN extension: length 18, critical, type 1, then the 16-byte sender entropy.
const SPAN_EXT_LEN: usize = 18;
/// The most bytes Lar puts in one frame. It is the safe size for 9.6 and 40 kbit/s frames.
const MAX_FRAME: usize = 64;
/// What an encapsulation adds around the plain command, at worst (with the SPAN extension):
/// two header bytes, sequence number, flags, 18 extension bytes and the tag.
const MAX_OVERHEAD: usize = 2 + 2 + SPAN_EXT_LEN + TAG_LEN;

/// Which key a node's S2 frames use right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyRef {
    /// One of the three network keys.
    Class(SecurityClass),
    /// The temporary key of a pairing in progress.
    Temp,
}

/// What [`S2::receive`] decided. `Debug` shows lengths, not bytes (nonces and plain text are secret).
#[derive(PartialEq)]
pub enum Outcome {
    /// Decrypted: the inner command and the key that worked.
    Decrypted {
        /// The key that worked.
        key: KeyRef,
        /// The inner command.
        plain: Vec<u8>,
    },
    /// Send this back (a Nonce Report); nothing else happens.
    Reply(Vec<u8>),
    /// A Nonce Report made a SPAN for a frame Lar was holding or had sent: send this.
    Resend(Vec<u8>),
    /// A Nonce Report made a SPAN; nothing was waiting.
    SpanReady,
    /// An S2 command that is never encrypted (KEX Get/Report/Set/Fail, Public Key Report): pass it on.
    NotEncrypted(Vec<u8>),
    /// A duplicate, an unknown critical extension, or a frame too short to read.
    Ignored(&'static str),
    /// Could not decrypt; `reply`, if any, resyncs the node (a Nonce Report with SOS).
    Failed {
        /// Why, for the log.
        reason: String,
        /// A Nonce Report to send to the node.
        reply: Option<Vec<u8>>,
    },
}

impl fmt::Debug for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Outcome::Decrypted { key, plain } => f
                .debug_struct("Decrypted")
                .field("key", key)
                .field("plain", &Redacted(plain.len()))
                .finish(),
            Outcome::Reply(b) => f.debug_tuple("Reply").field(&Redacted(b.len())).finish(),
            Outcome::Resend(b) => f.debug_tuple("Resend").field(&Redacted(b.len())).finish(),
            Outcome::SpanReady => f.write_str("SpanReady"),
            Outcome::NotEncrypted(b) => f
                .debug_tuple("NotEncrypted")
                .field(&Redacted(b.len()))
                .finish(),
            Outcome::Ignored(why) => f.debug_tuple("Ignored").field(why).finish(),
            Outcome::Failed { reason, reply } => f
                .debug_struct("Failed")
                .field("reason", reason)
                .field("reply", &reply.as_ref().map(|r| Redacted(r.len())))
                .finish(),
        }
    }
}

/// What [`S2::encapsulate`] made.
#[derive(Debug, PartialEq)]
pub enum Encapsulated {
    /// An encrypted frame, ready to send.
    Frame(Vec<u8>),
    /// No SPAN yet: send this Nonce Get; the frame waits inside.
    NeedNonce(Vec<u8>),
}

/// Where the nonce generator shared with one node stands.
#[derive(Default)]
enum SpanState {
    /// Nothing is agreed.
    #[default]
    None,
    /// Lar sent its receiver entropy and waits for a frame that carries the sender entropy.
    LocalEi([u8; 16]),
    /// The node sent its receiver entropy; Lar's next frame creates the SPAN.
    RemoteEi([u8; 16]),
    /// Both entropies are known. Both directions draw nonces from this one generator.
    Active { key: KeyRef, span: Span },
}

/// Everything Lar knows about the S2 side of one node.
#[derive(Default)]
struct Peer {
    class: Option<SecurityClass>,
    /// Set by `use_key`: wins over the class (pairing).
    key_override: Option<KeyRef>,
    temp: Option<DerivedKeys>,
    state: SpanState,
    /// The sequence number of the last frame accepted from the node (duplicate check).
    last_rx_seq: Option<u8>,
    /// The sequence number of the last frame sent to the node.
    tx_seq: Option<u8>,
    /// A command waiting for a Nonce Report, with the key chosen when it was queued.
    held: Option<(Vec<u8>, KeyRef)>,
    /// The last command sent, kept until the node answers, in case it lost the SPAN.
    last_sent: Option<Vec<u8>>,
    /// Whether `last_sent` was already sent a second time.
    resent: bool,
}

/// All S2 state of one node (Lar's controller, or a `SimNode` playing a sensor).
pub struct S2 {
    own: NodeId,
    home: HomeId,
    derived: Vec<(SecurityClass, DerivedKeys)>,
    rng: Arc<dyn Random>,
    peers: HashMap<NodeId, Peer>,
}

impl fmt::Debug for S2 {
    // The state holds keys and generators (rule 6).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("S2(…)")
    }
}

impl S2 {
    /// A fresh S2 layer with no sessions.
    pub fn new(own: NodeId, home: HomeId, keys: &Keys, rng: Arc<dyn Random>) -> Self {
        let derived = [
            SecurityClass::S2Unauthenticated,
            SecurityClass::S2Authenticated,
            SecurityClass::S2AccessControl,
        ]
        .into_iter()
        .filter_map(|class| keys.get(class).map(|k| (class, network_keys(k))))
        .collect();
        S2 {
            own,
            home,
            derived,
            rng,
            peers: HashMap::new(),
        }
    }

    /// D63: a known class; plain reports from this node are dropped from now on.
    pub fn set_class(&mut self, node: NodeId, class: SecurityClass) {
        self.peers.entry(node).or_default().class = Some(class);
    }

    /// The class set with [`S2::set_class`], if any.
    pub fn class_of(&self, node: NodeId) -> Option<SecurityClass> {
        self.peers.get(&node).and_then(|p| p.class)
    }

    /// During pairing: use this key with `node` from now on. Forgets the node's SPAN.
    pub fn use_key(&mut self, node: NodeId, key: KeyRef) {
        let peer = self.peers.entry(node).or_default();
        peer.key_override = Some(key);
        peer.state = SpanState::None;
        peer.last_sent = None;
    }

    /// Sets or clears the temporary keys of a pairing.
    pub fn set_temp_keys(&mut self, node: NodeId, keys: Option<DerivedKeys>) {
        let peer = self.peers.entry(node).or_default();
        if keys.is_none() && peer.key_override == Some(KeyRef::Temp) {
            peer.key_override = None;
        }
        peer.temp = keys;
        // A SPAN made from other keys is worth nothing now.
        peer.state = SpanState::None;
        peer.last_sent = None;
    }

    /// Handles one Security 2 command (CC 0x9F) from `from`.
    pub fn receive(&mut self, from: NodeId, frame: &[u8]) -> Outcome {
        if frame.len() < 2 || frame[0] != CC_SECURITY_2 {
            return Outcome::Ignored("not a Security 2 command");
        }
        match frame[1] {
            NONCE_GET => self.receive_nonce_get(from, frame),
            NONCE_REPORT => self.receive_nonce_report(from, frame),
            MESSAGE_ENCAPSULATION => self.receive_encapsulation(from, frame),
            c if PLAIN_COMMANDS.contains(&c) => Outcome::NotEncrypted(frame.to_vec()),
            _ => Outcome::Ignored("this command is only valid inside an encapsulation"),
        }
    }

    /// Encrypts `plain` for `to` with its current key.
    pub fn encapsulate(&mut self, to: NodeId, plain: &[u8]) -> Result<Encapsulated, S2Error> {
        if plain.len() + MAX_OVERHEAD > MAX_FRAME {
            return Err(S2Error::TooLong);
        }
        match self.seal(to, plain, None)? {
            Some(frame) => Ok(Encapsulated::Frame(frame)),
            None => {
                // No SPAN yet: ask for the node's entropy and keep the command until it comes.
                // One command waits per node; the driver sends one at a time (D66).
                let seq = self.next_seq(to);
                // The key is bound now, so a later `use_key` cannot change what this command uses.
                let peer = self.peers.entry(to).or_default();
                let key = send_key(&self.derived, peer).ok_or(S2Error::NoKey(to))?;
                peer.held = Some((plain.to_vec(), key));
                Ok(Encapsulated::NeedNonce(vec![CC_SECURITY_2, NONCE_GET, seq]))
            }
        }
    }

    /// The next sequence number for a frame to `node`.
    fn next_seq(&mut self, node: NodeId) -> u8 {
        let peer = self.peers.entry(node).or_default();
        bump_seq(peer, &*self.rng)
    }

    /// Encrypts `plain` if a SPAN exists or can be made now. `Ok(None)`: no SPAN, a Nonce Get is needed.
    fn seal(
        &mut self,
        to: NodeId,
        plain: &[u8],
        forced: Option<KeyRef>,
    ) -> Result<Option<Vec<u8>>, S2Error> {
        let no_key = || S2Error::NoKey(to);
        let to8 = u8::try_from(to).map_err(|_| no_key())?;
        let own8 = u8::try_from(self.own).map_err(|_| no_key())?;
        let peer = self.peers.entry(to).or_default();
        let key = match &peer.state {
            SpanState::Active { key, .. } => Some(*key),
            _ if forced.is_some() => forced,
            _ => send_key(&self.derived, peer),
        }
        .ok_or_else(no_key)?;
        let dm = material(&self.derived, peer, key)
            .ok_or_else(no_key)?
            .clone();
        let (sender_ei, nonce) = match std::mem::take(&mut peer.state) {
            SpanState::Active { key, mut span } => {
                let nonce = span.next_nonce();
                peer.state = SpanState::Active { key, span };
                (None, nonce)
            }
            SpanState::RemoteEi(receiver_ei) => {
                // The node gave its entropy: add ours, and both sides can make the SPAN.
                let mut sender_ei = [0u8; 16];
                self.rng.fill(&mut sender_ei);
                let mei = mix_entropy(&sender_ei, &receiver_ei);
                let mut span = Span::new(&mei, &dm.personalization);
                let nonce = span.next_nonce();
                peer.state = SpanState::Active { key, span };
                (Some(sender_ei), nonce)
            }
            other => {
                peer.state = other;
                return Ok(None);
            }
        };
        let seq = bump_seq(peer, &*self.rng);
        let frame = build_encapsulation(
            &dm,
            (own8, to8),
            self.home,
            seq,
            sender_ei.as_ref(),
            &nonce,
            plain,
        );
        peer.last_sent = Some(plain.to_vec());
        peer.resent = false;
        Ok(Some(frame))
    }

    /// Starts a new SPAN exchange: new receiver entropy, and the Nonce Report that carries it.
    fn new_nonce_report(&mut self, node: NodeId) -> Vec<u8> {
        let mut receiver_ei = [0u8; 16];
        self.rng.fill(&mut receiver_ei);
        let peer = self.peers.entry(node).or_default();
        peer.state = SpanState::LocalEi(receiver_ei);
        let seq = bump_seq(peer, &*self.rng);
        // Flags: SOS (bit 0) set, MOS clear.
        let mut report = vec![CC_SECURITY_2, NONCE_REPORT, seq, 0x01];
        report.extend_from_slice(&receiver_ei);
        report
    }

    /// A frame that did not decrypt: forget the SPAN and ask the node to start over.
    fn resync(&mut self, from: NodeId, reason: &str) -> Outcome {
        Outcome::Failed {
            reason: reason.to_string(),
            reply: Some(self.new_nonce_report(from)),
        }
    }

    fn receive_nonce_get(&mut self, from: NodeId, frame: &[u8]) -> Outcome {
        let Some(&seq) = frame.get(2) else {
            return Outcome::Ignored("Nonce Get too short");
        };
        if !accept_seq(self.peers.entry(from).or_default(), seq) {
            return Outcome::Ignored("duplicate");
        }
        Outcome::Reply(self.new_nonce_report(from))
    }

    fn receive_nonce_report(&mut self, from: NodeId, frame: &[u8]) -> Outcome {
        if frame.len() < 4 {
            return Outcome::Ignored("Nonce Report too short");
        }
        let (seq, flags) = (frame[2], frame[3]);
        // Without SOS the report only says "multicast out of sync" (MOS); Lar has no multicast.
        if flags & 0x01 == 0 {
            return Outcome::Ignored("Nonce Report without receiver entropy");
        }
        let Some(receiver_ei) = frame.get(4..20).and_then(|b| <[u8; 16]>::try_from(b).ok()) else {
            return Outcome::Ignored("Nonce Report too short");
        };
        let peer = self.peers.entry(from).or_default();
        if !accept_seq(peer, seq) {
            return Outcome::Ignored("duplicate");
        }
        peer.state = SpanState::RemoteEi(receiver_ei);
        // A frame that waited for this nonce goes first. Otherwise, if the node could not read
        // the last frame, send that again, once.
        let (plain, forced, is_resend) =
            match (peer.held.take(), peer.last_sent.clone(), peer.resent) {
                (Some((held, key)), _, _) => (held, Some(key), false),
                (None, Some(last), false) => (last, None, true),
                _ => return Outcome::SpanReady,
            };
        match self.seal(from, &plain, forced) {
            Ok(Some(frame)) => {
                if is_resend {
                    self.peers.entry(from).or_default().resent = true;
                }
                Outcome::Resend(frame)
            }
            Ok(None) => Outcome::SpanReady,
            Err(e) => Outcome::Failed {
                reason: e.to_string(),
                reply: None,
            },
        }
    }

    fn receive_encapsulation(&mut self, from: NodeId, frame: &[u8]) -> Outcome {
        let (Ok(from8), Ok(own8)) = (u8::try_from(from), u8::try_from(self.own)) else {
            return Outcome::Ignored("not a classic node id");
        };
        if frame.len() < 4 + TAG_LEN {
            return Outcome::Ignored("frame too short");
        }
        let (seq, flags) = (frame[2], frame[3]);
        let limit = frame.len() - TAG_LEN;
        let (header_end, sender_ei) = if flags & 0x01 != 0 {
            match parse_extensions(&frame[4..limit], false) {
                Some(e) if e.multicast => return Outcome::Ignored("multicast is not supported"),
                Some(e) => (4 + e.used, e.sender_ei),
                None => {
                    // The sender used up a nonce for this frame; do the same to stay in step.
                    if let Some(Peer {
                        state: SpanState::Active { span, .. },
                        ..
                    }) = self.peers.get_mut(&from)
                    {
                        span.next_nonce();
                    }
                    return Outcome::Ignored("unusable extension");
                }
            }
        } else {
            (4, None)
        };

        let peer = self.peers.entry(from).or_default();
        // Before any nonce is used (D64), so a repeated frame cannot move the SPAN.
        if peer.last_rx_seq == Some(seq) {
            return Outcome::Ignored("duplicate");
        }
        // Authenticated data: sender, receiver, home id, whole frame length, then the
        // sequence number, flags and extensions as sent (Security2CC.ts `getAuthenticationData`).
        let aad = build_aad((from8, own8), self.home, frame.len(), &frame[2..header_end]);
        let sealed = &frame[header_end..];

        let found: Result<(KeyRef, Vec<u8>), &'static str> = match std::mem::take(&mut peer.state) {
            SpanState::Active { key, mut span } => {
                let nonce = span.next_nonce();
                let opened = material(&self.derived, peer, key)
                    .and_then(|dm| ccm_open(&dm.ccm, &nonce, &aad, sealed));
                match opened {
                    Some(plain) => {
                        peer.state = SpanState::Active { key, span };
                        Ok((key, plain))
                    }
                    None => Err("authentication failed with the current SPAN"),
                }
            }
            SpanState::LocalEi(receiver_ei) => match sender_ei {
                None => Err("the frame has no sender entropy"),
                Some(sender_ei) => {
                    let mei = mix_entropy(&sender_ei, &receiver_ei);
                    let mut hit = None;
                    for (key, dm) in candidates(&self.derived, peer) {
                        let mut span = Span::new(&mei, &dm.personalization);
                        let nonce = span.next_nonce();
                        if let Some(plain) = ccm_open(&dm.ccm, &nonce, &aad, sealed) {
                            hit = Some((key, span, plain));
                            break;
                        }
                    }
                    match hit {
                        Some((key, span, plain)) => {
                            peer.state = SpanState::Active { key, span };
                            Ok((key, plain))
                        }
                        None => Err("no key opened the frame"),
                    }
                }
            },
            SpanState::None | SpanState::RemoteEi(_) => Err("no SPAN with this node"),
        };
        let (key, mut plain) = match found {
            Ok(hit) => hit,
            Err(reason) => return self.resync(from, reason),
        };

        let peer = self.peers.entry(from).or_default();
        peer.last_rx_seq = Some(seq);
        // The node is talking, so it has a working SPAN; nothing to send again.
        peer.last_sent = None;
        peer.resent = false;
        if peer.class.is_none()
            && let KeyRef::Class(class) = key
        {
            // D63: the class is learned the first time a key opens a frame.
            peer.class = Some(class);
        }
        if flags & 0x02 != 0 {
            match parse_extensions(&plain, true) {
                Some(e) => {
                    plain.drain(..e.used);
                }
                None => return Outcome::Ignored("unusable encrypted extension"),
            }
        }
        if plain.len() < 2 {
            return Outcome::Ignored("no command inside the encapsulation");
        }
        Outcome::Decrypted { key, plain }
    }
}

/// Why a frame could not be encrypted.
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum S2Error {
    /// Lar has no key for this node.
    #[error("no key for node {0}")]
    NoKey(NodeId),
    /// The payload does not fit in one frame.
    #[error("payload too long")]
    TooLong,
}

/// The key material for `key`, if Lar has it.
fn material<'a>(
    derived: &'a [(SecurityClass, DerivedKeys)],
    peer: &'a Peer,
    key: KeyRef,
) -> Option<&'a DerivedKeys> {
    match key {
        KeyRef::Class(class) => derived.iter().find(|(c, _)| *c == class).map(|(_, d)| d),
        KeyRef::Temp => peer.temp.as_ref(),
    }
}

/// The key a new SPAN to this node uses: the one `use_key` named, else the node's class, else
/// the temporary key.
fn send_key(derived: &[(SecurityClass, DerivedKeys)], peer: &Peer) -> Option<KeyRef> {
    let mut options: Vec<KeyRef> = peer.key_override.into_iter().collect();
    options.extend(peer.class.map(KeyRef::Class));
    if peer.temp.is_some() {
        options.push(KeyRef::Temp);
    }
    options
        .into_iter()
        .find(|k| material(derived, peer, *k).is_some())
}

/// The keys to try on a frame that starts a new SPAN, best guess first: the pairing key, the
/// temporary key, then the classes Lar has keys for, highest first. A node whose class is known
/// may also speak a lower class (Z-Wave JS does the same), never a higher one.
fn candidates(derived: &[(SecurityClass, DerivedKeys)], peer: &Peer) -> Vec<(KeyRef, DerivedKeys)> {
    let mut order: Vec<KeyRef> = peer.key_override.into_iter().collect();
    if peer.temp.is_some() {
        order.push(KeyRef::Temp);
    }
    for class in [
        SecurityClass::S2AccessControl,
        SecurityClass::S2Authenticated,
        SecurityClass::S2Unauthenticated,
    ] {
        if peer.class.is_none_or(|top| class <= top) {
            order.push(KeyRef::Class(class));
        }
    }
    let mut out: Vec<(KeyRef, DerivedKeys)> = Vec::new();
    for key in order {
        if out.iter().any(|(k, _)| *k == key) {
            continue;
        }
        if let Some(dm) = material(derived, peer, key) {
            out.push((key, dm.clone()));
        }
    }
    out
}

/// The next sequence number: random for the first frame to a node, then one more each time.
fn bump_seq(peer: &mut Peer, rng: &dyn Random) -> u8 {
    let seq = match peer.tx_seq {
        Some(last) => last.wrapping_add(1),
        None => {
            let mut b = [0u8; 1];
            rng.fill(&mut b);
            b[0]
        }
    };
    peer.tx_seq = Some(seq);
    seq
}

/// Stores `seq` as the node's last and returns true, or returns false for a repeat.
fn accept_seq(peer: &mut Peer, seq: u8) -> bool {
    if peer.last_rx_seq == Some(seq) {
        return false;
    }
    peer.last_rx_seq = Some(seq);
    true
}

/// The additional authenticated data: sender, receiver, home id, total command length (CC id
/// and command byte included), then sequence number, flags and the unencrypted extensions.
fn build_aad(nodes: (u8, u8), home: HomeId, total_len: usize, header: &[u8]) -> Vec<u8> {
    let mut aad = vec![nodes.0, nodes.1];
    aad.extend_from_slice(&home.0.to_be_bytes());
    let len = u16::try_from(total_len).unwrap_or(u16::MAX);
    aad.extend_from_slice(&len.to_be_bytes());
    aad.extend_from_slice(header);
    aad
}

/// Builds a Message Encapsulation: header, the SPAN extension if `sender_ei` is given, then
/// the sealed command. `nodes` is (sender, receiver).
fn build_encapsulation(
    dm: &DerivedKeys,
    nodes: (u8, u8),
    home: HomeId,
    seq: u8,
    sender_ei: Option<&[u8; 16]>,
    nonce: &[u8; 13],
    plain: &[u8],
) -> Vec<u8> {
    let mut frame = vec![
        CC_SECURITY_2,
        MESSAGE_ENCAPSULATION,
        seq,
        u8::from(sender_ei.is_some()),
    ];
    if let Some(ei) = sender_ei {
        // Length 18, critical, type SPAN, no further extension.
        frame.push(SPAN_EXT_LEN as u8);
        frame.push(EXT_CRITICAL | EXT_SPAN);
        frame.extend_from_slice(ei);
    }
    let total = frame.len() + plain.len() + TAG_LEN;
    let aad = build_aad(nodes, home, total, &frame[2..]);
    frame.extend_from_slice(&ccm_seal(&dm.ccm, nonce, &aad, plain));
    frame
}

/// What the extensions of one frame said.
struct Extensions {
    /// How many bytes the extensions use.
    used: usize,
    /// The sender's entropy from a SPAN extension.
    sender_ei: Option<[u8; 16]>,
    /// An MGRP extension was present (multicast).
    multicast: bool,
}

/// Reads the extension list at the start of `buf`. `None`: the whole command must be dropped
/// (a critical extension Lar does not know, or a length that does not fit).
/// Known extensions are stepped over by their fixed length, not the length byte, so a wrong
/// length byte cannot swallow ciphertext (Extension.ts `getExtensionLength`).
fn parse_extensions(buf: &[u8], encrypted: bool) -> Option<Extensions> {
    let mut out = Extensions {
        used: 0,
        sender_ei: None,
        multicast: false,
    };
    let mut off = 0;
    loop {
        let actual = usize::from(*buf.get(off)?);
        let type_byte = *buf.get(off + 1)?;
        let ext_type = type_byte & 0x3F;
        let expected = match ext_type {
            EXT_SPAN | EXT_MPAN => Some(18),
            EXT_MGRP => Some(3),
            EXT_MOS => Some(2),
            _ => None,
        };
        if type_byte & EXT_CRITICAL != 0 && expected.is_none() {
            return None;
        }
        let step = expected.unwrap_or(actual);
        if step < 2 || off + step > buf.len() {
            return None;
        }
        // SPAN, MGRP and MOS are never encrypted; MPAN always is. A misplaced one is skipped.
        let right_place = match ext_type {
            EXT_MPAN => encrypted,
            EXT_SPAN | EXT_MGRP | EXT_MOS => !encrypted,
            _ => false,
        };
        if right_place && actual == step {
            match ext_type {
                EXT_SPAN => {
                    out.sender_ei = buf.get(off + 2..off + 18).and_then(|b| b.try_into().ok());
                }
                EXT_MGRP => out.multicast = true,
                _ => {}
            }
        }
        off += step;
        if type_byte & EXT_MORE == 0 {
            break;
        }
    }
    out.used = off;
    Some(out)
}
