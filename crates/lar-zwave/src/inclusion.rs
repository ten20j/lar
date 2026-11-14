//! Pairing and removal of a device (D62, D65, D75, card IN). Only `zwave-cli` reaches these.
//!
//! Sources (facts only, no code copied):
//! - Silicon Labs, *Z-Wave Host API Specification* / INS12350, Add Node To Network and Remove
//!   Node From Network: after "protocol done" (add) or "removing slave" (remove) the host sends the
//!   Stop mode, and the stick then answers "done". Layouts are in `api`.
//! - Z-Wave JS (MIT): `packages/zwave-js/src/lib/controller/Controller.ts` (`beginInclusion`,
//!   `handleAddNodeStatusReport`: S2 bootstrapping starts after the stick says "done", and
//!   `bootstrapLifelineAndS2`), and `packages/cc/src/lib/Security2/shared.ts` (`KEXFailType`:
//!   `Decrypt` is 0x05) for the failure code sent when the node's KEX Set echo cannot be read.
//! - Z-Wave Alliance, Security 2 Command Class: KEX Fail, with the timers in `bootstrap`.

use std::collections::VecDeque;
use std::sync::{Arc, MutexGuard};
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until, timeout_at};
use tracing::debug;

use crate::api::{self, AddMode, AddStatus, RemoveMode, RemoveStatus};
use crate::cc::{
    self, Report, association_get, association_set, battery_get, ids,
    multi_channel_association_get, multi_channel_association_set, parse_supervision_get,
    supervision_report_success, wake_up_interval_get, wake_up_interval_set,
    wake_up_no_more_information,
};
use crate::driver::{Controller, Inner};
use crate::security::SecurityClass;
use crate::security::bootstrap::{Action, GrantPolicy, Including, Input, Timer};
use crate::security::s2::{Encapsulated, KeyRef, Outcome, S2};
use crate::serial::link::Expect;
use crate::{Error, NodeId};

/// How long the protocol part of pairing may take once the stick has found a device.
const PROTOCOL_STEP: Duration = Duration::from_secs(60);
/// How long one question to the new node may wait for its answer.
const SETUP_STEP: Duration = Duration::from_secs(10);
/// How long the stick may take to say "done" after a Stop.
const STOP_SETTLE: Duration = Duration::from_secs(10);
/// KEX Fail type "Decrypt" (Z-Wave JS `KEXFailType.Decrypt`): the node's KEX Set echo was not readable.
const KEX_FAIL_DECRYPT: u8 = 0x05;
/// The S2 command class and its KEX Fail command, sent in the clear.
const S2_KEX_FAIL: [u8; 2] = [ids::SECURITY_2, 0x07];

/// Progress lines for the person pressing buttons: "Waiting for a device: press its button now",
/// "Found node 9"…
pub trait InclusionUi: Send + Sync {
    /// Shows one line.
    fn status(&self, text: &str);
}

/// A device that was paired.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Included {
    /// The new node id.
    pub node: NodeId,
    /// Generic device class.
    pub generic: u8,
    /// Specific device class.
    pub specific: u8,
    /// The command classes in its node information frame.
    pub command_classes: Vec<u8>,
    /// The security classes it was granted.
    pub granted: Vec<SecurityClass>,
    /// The highest granted class, which its frames use.
    pub class: Option<SecurityClass>,
    /// The rest of its DSK, to compare with its label.
    pub dsk: Option<String>,
    /// Whether the lifeline was set.
    pub lifeline: bool,
    /// The wake-up interval it reported, in seconds.
    pub wake_up_seconds: Option<u32>,
    /// Its battery level, if it answered.
    pub battery: Option<u8>,
}

/// A device that was removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Removed {
    /// The node id; `None`: a device left that wasn't in this network.
    pub node: Option<NodeId>,
}

/// Locks the S2 state; a panic elsewhere must not stop pairing.
fn s2(inner: &Inner) -> MutexGuard<'_, S2> {
    inner.s2.lock().unwrap_or_else(|e| e.into_inner())
}

/// "5 minutes" or "90 seconds", for messages.
fn say(d: Duration) -> String {
    let s = d.as_secs();
    if d.as_millis() < 1000 {
        format!("{} ms", d.as_millis())
    } else if s >= 60 && s.is_multiple_of(60) {
        format!("{} minutes", s / 60)
    } else {
        format!("{s} seconds")
    }
}

/// Asks the stick to stop pairing or removal. Errors are only logged: this runs on the way out.
async fn stop_add(inner: &Inner) {
    if let Err(e) = inner
        .link
        .request(api::add_node(AddMode::Stop), Expect::AckOnly)
        .await
    {
        debug!("could not stop pairing: {e}");
    }
}

async fn stop_remove(inner: &Inner) {
    if let Err(e) = inner
        .link
        .request(api::remove_node(RemoveMode::Stop), Expect::AckOnly)
        .await
    {
        debug!("could not stop removal: {e}");
    }
}

/// Removes one device from the network.
pub(crate) async fn exclude(
    ctrl: &Controller,
    wait: Duration,
    ui: &dyn InclusionUi,
) -> Result<Removed, Error> {
    let inner = &ctrl.inner;
    // See `include`: end a mode a killed run left on.
    stop_add(inner).await;
    stop_remove(inner).await;
    let (mut status, _guard) = inner.subscribe_status();
    inner
        .link
        .request(api::remove_node(RemoveMode::Any), Expect::AckOnly)
        .await?;
    ui.status("Removal mode is on. Put the device into removal mode now.");
    let deadline = Instant::now() + wait;
    // Set once the stick named the device; then only "done" is awaited.
    let mut removed: Option<Option<NodeId>> = None;
    let mut limit = deadline;
    loop {
        let frame = match timeout_at(limit, status.recv()).await {
            Err(_) if removed.is_some() => {
                // The device is gone even if the stick never said "done".
                return Ok(Removed {
                    node: removed.flatten(),
                });
            }
            Err(_) => {
                stop_remove(inner).await;
                return Err(Error::Inclusion(format!(
                    "no device was removed within {}",
                    say(wait)
                )));
            }
            Ok(None) => return Err(Error::Closed),
            Ok(Some(f)) => f,
        };
        if frame.func != api::func::REMOVE_NODE_FROM_NETWORK {
            continue;
        }
        let parsed = match api::parse_remove_node_status(&frame) {
            Ok(p) => p,
            Err(e) => {
                debug!("unreadable remove status: {e}");
                continue;
            }
        };
        match parsed {
            RemoveStatus::Ready => ui.status("Waiting for a device to remove."),
            RemoveStatus::NodeFound => ui.status("A device answered."),
            RemoveStatus::RemovingSlave { node } | RemoveStatus::RemovingController { node } => {
                let node = (node != 0).then_some(node);
                match node {
                    Some(n) => ui.status(&format!("Node {n} is leaving the network.")),
                    None => ui.status("A device that is not in this network is leaving."),
                }
                removed = Some(node);
                // The stick finishes after the Stop (Host API Specification).
                stop_remove(inner).await;
                limit = Instant::now() + STOP_SETTLE;
            }
            RemoveStatus::Done { node } => {
                let named = (node != 0).then_some(node);
                // FR: some sticks send no id here; use the one from "removing".
                let node = named.or_else(|| removed.flatten());
                return Ok(Removed { node });
            }
            RemoveStatus::Failed => {
                stop_remove(inner).await;
                return Err(Error::Inclusion(
                    "the stick could not remove the device".into(),
                ));
            }
            RemoveStatus::Other(code) => debug!("remove status {code}"),
        }
    }
}

/// What the stick found.
struct Found {
    node: NodeId,
    generic: u8,
    specific: u8,
    command_classes: Vec<u8>,
}

/// Pairs one device with S2, then sets up its lifeline and wake-up interval.
pub(crate) async fn include(
    ctrl: &Controller,
    policy: GrantPolicy,
    wait: Duration,
    ui: &dyn InclusionUi,
) -> Result<Included, Error> {
    let inner = &ctrl.inner;
    // A run that was killed leaves the stick in pairing or removal mode, and then the stick
    // answers a new start with "failed" at once. Ending both modes first is harmless.
    stop_add(inner).await;
    stop_remove(inner).await;
    let (mut status, _status_guard) = inner.subscribe_status();
    inner
        .link
        .request(api::add_node(AddMode::Any), Expect::AckOnly)
        .await?;
    ui.status("Pairing mode is on. Put the device into pairing mode now.");

    let mut deadline = Instant::now() + wait;
    let mut found: Option<Found> = None;
    let mut route = None;
    let mut stopped = false;
    loop {
        let frame = match timeout_at(deadline, status.recv()).await {
            Err(_) => {
                stop_add(inner).await;
                return Err(Error::Inclusion(match found {
                    Some(f) => format!(
                        "node {} answered but the stick did not finish pairing in time",
                        f.node
                    ),
                    None => format!("no device was found within {}", say(wait)),
                }));
            }
            Ok(None) => return Err(Error::Closed),
            Ok(Some(f)) => f,
        };
        if frame.func != api::func::ADD_NODE_TO_NETWORK {
            continue;
        }
        let parsed = match api::parse_add_node_status(&frame) {
            Ok(p) => p,
            Err(e) => {
                debug!("unreadable add status: {e}");
                continue;
            }
        };
        match parsed {
            AddStatus::Ready => ui.status("Waiting for a device."),
            AddStatus::NodeFound => ui.status("A device answered."),
            AddStatus::AddingSlave {
                node,
                generic,
                specific,
                command_classes,
            } => {
                // Routed at once: the node may start talking before the stick says "done".
                route = Some(inner.route_node(node));
                ui.status(&format!("Found node {node}."));
                found = Some(Found {
                    node,
                    generic,
                    specific,
                    command_classes,
                });
                deadline = Instant::now() + PROTOCOL_STEP;
            }
            AddStatus::ProtocolDone => {
                stop_add(inner).await;
                stopped = true;
            }
            AddStatus::Done { node } => {
                let Some(f) = found.as_ref() else {
                    return Err(Error::Inclusion(
                        "the stick ended pairing without a device".into(),
                    ));
                };
                if node != 0 && node != f.node {
                    debug!("done names node {node}, adding named {}", f.node);
                }
                break;
            }
            AddStatus::Failed => {
                // The host must end the mode after a failure (Z-Wave host API).
                stop_add(inner).await;
                return Err(Error::Inclusion(
                    "the stick could not add the device".into(),
                ));
            }
            AddStatus::Other(4) => {
                if !stopped {
                    stop_add(inner).await;
                }
                return Err(Error::Inclusion(
                    "a controller, not a sensor, tried to join; this is not supported".into(),
                ));
            }
            AddStatus::Other(code) => debug!("add status {code}"),
        }
    }
    let (Some(found), Some((rx, _route_guard))) = (found, route) else {
        return Err(Error::Inclusion(
            "the stick ended pairing without a device".into(),
        ));
    };
    ui.status(&format!(
        "Node {} joined the network. Setting up security.",
        found.node
    ));
    let mut session = Session {
        inner,
        node: found.node,
        rx,
        secure: false,
        battery: None,
        dsk: None,
    };

    let mut granted = Vec::new();
    let mut class = None;
    let mut dsk = None;
    if found.command_classes.contains(&ids::SECURITY_2) {
        let mut sm = Including::new(inner.info.own_node, found.node, &inner.keys, policy);
        let outcome = session.bootstrap(&mut sm, ui).await;
        // Whatever happened, the temporary key is no longer wanted.
        s2(inner).set_temp_keys(found.node, None);
        match outcome {
            Ok(g) => {
                dsk = session.dsk.take();
                class = g.iter().max().copied();
                if let Some(c) = class {
                    inner.set_class(found.node, c);
                }
                granted = g;
            }
            Err(why) => {
                return Err(Error::Inclusion(format!(
                    "node {n} joined without security ({why}); run `zwave-cli exclude`, \
                     then pair it again",
                    n = found.node
                )));
            }
        }
        session.secure = true;
        if let Some(c) = class {
            ui.status(&format!("Security done: {}.", c.name()));
        }
    } else {
        ui.status("The device does not offer S2; it is paired without security.");
    }

    let setup = session.setup(&found.command_classes, ui).await;
    // The node must sleep again at once; the answer does not matter.
    if let Err(e) = session.send_cmd(&wake_up_no_more_information()).await {
        debug!("wake up no more information failed: {e}");
    }
    Ok(Included {
        node: found.node,
        generic: found.generic,
        specific: found.specific,
        command_classes: found.command_classes,
        granted,
        class,
        dsk,
        lifeline: setup.lifeline,
        wake_up_seconds: setup.wake_up_seconds,
        battery: session.battery,
    })
}

/// What the setup after pairing learned.
struct Setup {
    lifeline: bool,
    wake_up_seconds: Option<u32>,
}

/// One frame from the routed node, after S2 had its say.
enum Raw {
    /// A command: decrypted (with the key used), or sent in the clear (`key` is `None`).
    Command { plain: Vec<u8>, key: Option<KeyRef> },
    /// A frame that is not S2 at all.
    Plain(Vec<u8>),
    /// An S2 frame that could not be read.
    Undecryptable(String),
    /// A frame Lar had to send in answer could not be sent.
    SendFailed,
    /// A Nonce Report arrived and the command that waited for it went out.
    Resent,
    /// Nothing for the caller (a nonce was answered, a duplicate dropped).
    Nothing,
}

/// What the state machine's actions led to.
enum Step {
    Continue,
    Done(Vec<SecurityClass>),
    Failed(String),
}

/// Timer bookkeeping for one run of the state machine, and what decides a wrong PIN.
#[derive(Default)]
struct Boot {
    timers: Vec<(Timer, Instant)>,
    /// The temporary keys are set: the node's next encrypted frame must open with them.
    temp_set: bool,
    /// A frame was decrypted since the temporary keys were set.
    echo_seen: bool,
    /// The rest of the DSK, for the label check.
    dsk: Option<String>,
}

/// The conversation with one new node over the routed channel.
struct Session<'a> {
    inner: &'a Arc<Inner>,
    node: NodeId,
    rx: mpsc::UnboundedReceiver<Vec<u8>>,
    /// Commands to the node go inside S2 (set after a successful key exchange).
    secure: bool,
    battery: Option<u8>,
    dsk: Option<String>,
}

impl Session<'_> {
    /// Sends a command in S2 with the node's current key.
    /// Returns `true` if only a Nonce Get went out and the command waits for the Nonce Report.
    async fn send_encrypted(&self, cmd: &[u8]) -> Result<bool, Error> {
        // One lock, released before the frame goes out.
        let made = s2(self.inner).encapsulate(self.node, cmd);
        match made {
            // With no SPAN the Nonce Get goes first; the command follows on the Nonce Report,
            // which `receive` turns into `Outcome::Resend`.
            Ok(Encapsulated::Frame(f)) => {
                self.inner.send_plain(self.node, &f).await?;
                Ok(false)
            }
            Ok(Encapsulated::NeedNonce(f)) => {
                self.inner.send_plain(self.node, &f).await?;
                Ok(true)
            }
            Err(e) => {
                debug!("cannot encrypt for node {}: {e}", self.node);
                Err(Error::Rejected("an S2 frame (no key or too long)"))
            }
        }
    }

    /// Sends a command to the node: in S2 once the node is secure, otherwise as it is.
    async fn send_cmd(&self, cmd: &[u8]) -> Result<(), Error> {
        if self.secure {
            self.send_encrypted(cmd).await.map(|_| ())
        } else {
            self.inner.send_plain(self.node, cmd).await
        }
    }

    /// Sends a command that has no answer, and waits until it has really left. S2 keeps one
    /// held command per node, so the next command must not start before the Nonce Report came.
    async fn send_settled(&mut self, cmd: &[u8]) -> Result<(), Error> {
        if !self.secure {
            return self.inner.send_plain(self.node, cmd).await;
        }
        if !self.send_encrypted(cmd).await? {
            return Ok(());
        }
        let deadline = Instant::now() + SETUP_STEP;
        loop {
            let Ok(Some(raw)) = timeout_at(deadline, self.rx.recv()).await else {
                return Err(Error::Timeout("the nonce report of a new node"));
            };
            match self.receive(raw).await {
                Raw::Resent => return Ok(()),
                Raw::SendFailed => return Err(Error::Rejected("a frame to a new node")),
                _ => {}
            }
        }
    }

    /// Runs one raw command from the node through S2 and answers what S2 asks for.
    async fn receive(&self, raw: Vec<u8>) -> Raw {
        if raw.first() != Some(&ids::SECURITY_2) {
            return Raw::Plain(raw);
        }
        let outcome = s2(self.inner).receive(self.node, &raw);
        match outcome {
            Outcome::NotEncrypted(plain) => Raw::Command { plain, key: None },
            Outcome::Decrypted { key, plain } => Raw::Command {
                plain,
                key: Some(key),
            },
            Outcome::Reply(frame) => {
                // A lost Nonce Report only makes the node ask again.
                if let Err(e) = self.inner.send_plain(self.node, &frame).await {
                    debug!("nonce report to node {} failed: {e}", self.node);
                }
                Raw::Nothing
            }
            Outcome::Resend(frame) => match self.inner.send_plain(self.node, &frame).await {
                Ok(()) => Raw::Resent,
                Err(_) => Raw::SendFailed,
            },
            Outcome::Failed { reason, reply } => {
                if let Some(frame) = reply
                    && let Err(e) = self.inner.send_plain(self.node, &frame).await
                {
                    debug!("resync to node {} failed: {e}", self.node);
                }
                Raw::Undecryptable(reason)
            }
            Outcome::SpanReady | Outcome::Ignored(_) => Raw::Nothing,
        }
    }

    /// Carries out the state machine's actions in order.
    async fn apply(
        &self,
        sm: &mut Including,
        boot: &mut Boot,
        first: Vec<Action>,
        ui: &dyn InclusionUi,
    ) -> Step {
        let mut queue: VecDeque<Action> = first.into();
        while let Some(action) = queue.pop_front() {
            match action {
                Action::Send { plain, key } => {
                    let sent = if key.is_some() {
                        self.send_encrypted(&plain).await.map(|_| ())
                    } else {
                        self.inner.send_plain(self.node, &plain).await
                    };
                    if let Err(e) = sent {
                        debug!("pairing frame to node {} failed: {e}", self.node);
                        queue.extend(sm.step(Input::SendFailed));
                    }
                }
                Action::UseKey(k) => s2(self.inner).use_key(self.node, k),
                Action::SetTempKeys(keys) => {
                    s2(self.inner).set_temp_keys(self.node, Some(keys));
                    boot.temp_set = true;
                }
                Action::StartTimer(t, d) => {
                    boot.timers.retain(|(x, _)| *x != t);
                    boot.timers.push((t, Instant::now() + d));
                }
                Action::StopTimer(t) => boot.timers.retain(|(x, _)| *x != t),
                Action::ShowDsk(rest) => {
                    // The PIN block is not part of it; the user already has that.
                    ui.status(&format!(
                        "The device's DSK after the PIN block: {rest}. Compare it with the label."
                    ));
                    boot.dsk = Some(rest);
                }
                Action::Done { granted } => return Step::Done(granted),
                Action::Failed(why) => return Step::Failed(why),
            }
        }
        Step::Continue
    }

    /// The S2 key exchange (card BS's state machine, driven here).
    async fn bootstrap(
        &mut self,
        sm: &mut Including,
        ui: &dyn InclusionUi,
    ) -> Result<Vec<SecurityClass>, String> {
        let mut boot = Boot::default();
        let first = sm.step(Input::Start);
        let mut step = self.apply(sm, &mut boot, first, ui).await;
        loop {
            match step {
                Step::Done(granted) => {
                    self.dsk = boot.dsk.take();
                    return Ok(granted);
                }
                Step::Failed(why) => return Err(why),
                Step::Continue => {}
            }
            let next = boot.timers.iter().copied().min_by_key(|(_, at)| *at);
            let alarm = async {
                match next {
                    Some((_, at)) => sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                raw = self.rx.recv() => {
                    let Some(raw) = raw else {
                        return Err("the connection to the stick closed".into());
                    };
                    step = self.on_raw(sm, &mut boot, raw, ui).await;
                }
                () = alarm => {
                    if let Some((timer, _)) = next {
                        boot.timers.retain(|(x, _)| *x != timer);
                        let actions = sm.step(Input::TimerFired(timer));
                        step = self.apply(sm, &mut boot, actions, ui).await;
                    }
                }
            }
        }
    }

    /// One routed frame during the key exchange.
    async fn on_raw(
        &self,
        sm: &mut Including,
        boot: &mut Boot,
        raw: Vec<u8>,
        ui: &dyn InclusionUi,
    ) -> Step {
        match self.receive(raw).await {
            Raw::Command { plain, key } => {
                if key.is_some() {
                    boot.echo_seen = true;
                }
                let actions = sm.step(Input::FromNode { plain: &plain, key });
                self.apply(sm, boot, actions, ui).await
            }
            Raw::Undecryptable(why) => {
                if boot.temp_set && !boot.echo_seen {
                    // The node's KEX Set echo must open with the temporary key. If it does not,
                    // the PIN was wrong: fail at once, as Z-Wave JS does, instead of waiting for
                    // the 240 s timer. KEX Fail goes out in the clear.
                    debug!(
                        "node {}: first encrypted frame unreadable: {why}",
                        self.node
                    );
                    let mut fail = S2_KEX_FAIL.to_vec();
                    fail.push(KEX_FAIL_DECRYPT);
                    if let Err(e) = self.inner.send_plain(self.node, &fail).await {
                        debug!("KEX Fail could not be sent: {e}");
                    }
                    Step::Failed(
                        "the device's answer could not be decrypted: the PIN is probably wrong"
                            .into(),
                    )
                } else {
                    debug!("node {}: unreadable frame during pairing: {why}", self.node);
                    Step::Continue
                }
            }
            Raw::SendFailed => {
                let actions = sm.step(Input::SendFailed);
                self.apply(sm, boot, actions, ui).await
            }
            Raw::Plain(_) | Raw::Resent | Raw::Nothing => Step::Continue,
        }
    }

    /// Answers a Supervision Get and returns the command inside it; other commands pass through.
    async fn unwrap_supervision(&self, cmd: Vec<u8>) -> Vec<u8> {
        if cmd.first() != Some(&ids::SUPERVISION) {
            return cmd;
        }
        match parse_supervision_get(&cmd) {
            Ok(Some(get)) => {
                if let Err(e) = self
                    .send_cmd(&supervision_report_success(get.session_id))
                    .await
                {
                    debug!("supervision report failed: {e}");
                }
                get.inner
            }
            _ => cmd,
        }
    }

    /// Waits for a report that `want` accepts; answers nonces and drops everything else.
    async fn wait_report(
        &mut self,
        limit: Duration,
        want: impl Fn(&Report) -> bool,
    ) -> Option<Report> {
        let deadline = Instant::now() + limit;
        loop {
            let raw = timeout_at(deadline, self.rx.recv()).await.ok()??;
            let plain = match self.receive(raw).await {
                // D64: once the node is secure, an unprotected command is not believed.
                Raw::Command { key: None, .. } | Raw::Plain(_) if self.secure => continue,
                Raw::Command { plain, .. } | Raw::Plain(plain) => plain,
                _ => continue,
            };
            let inner_cmd = self.unwrap_supervision(plain).await;
            if let Ok(Some(report)) = cc::parse(&inner_cmd) {
                if let Report::Battery { level, .. } = &report {
                    self.battery = Some(*level);
                }
                if want(&report) {
                    return Some(report);
                }
            }
        }
    }

    /// Sends a command and waits for the report it asks for.
    async fn ask(&mut self, cmd: &[u8], want: impl Fn(&Report) -> bool) -> Option<Report> {
        if let Err(e) = self.send_cmd(cmd).await {
            debug!("command to node {} failed: {e}", self.node);
            return None;
        }
        self.wait_report(SETUP_STEP, want).await
    }

    /// D65: lifeline, wake-up interval and destination, battery.
    async fn setup(&mut self, nif: &[u8], ui: &dyn InclusionUi) -> Setup {
        let own = self.inner.info.own_node;
        let (set, get) = if nif.contains(&ids::MULTI_CHANNEL_ASSOCIATION) {
            (
                multi_channel_association_set(1, &[own]),
                multi_channel_association_get(1),
            )
        } else {
            (association_set(1, &[own]), association_get(1))
        };
        let mut lifeline = false;
        if self.send_settled(&set).await.is_ok() {
            // Ask back, so "set" means the node says so.
            let report = self
                .ask(&get, |r| matches!(r, Report::Association { group: 1, .. }))
                .await;
            lifeline =
                matches!(report, Some(Report::Association { nodes, .. }) if nodes.contains(&own));
        }
        if lifeline {
            ui.status("Lifeline set: the device reports to Lar.");
        } else {
            ui.status("Could not confirm the lifeline; the device may not report to Lar.");
        }

        let mut wake_up_seconds = None;
        let report = self
            .ask(&wake_up_interval_get(), |r| {
                matches!(r, Report::WakeUpInterval { .. })
            })
            .await;
        if let Some(Report::WakeUpInterval { seconds, .. }) = report {
            wake_up_seconds = Some(seconds);
            // Same interval, with Lar as the one to wake up.
            if let Err(e) = self.send_settled(&wake_up_interval_set(seconds, own)).await {
                debug!("wake up interval set failed: {e}");
            } else {
                ui.status(&format!("Wake-up interval {seconds} s, destination Lar."));
            }
        } else {
            ui.status("The device did not report a wake-up interval.");
        }

        let battery = self
            .ask(&battery_get(), |r| matches!(r, Report::Battery { .. }))
            .await;
        if battery.is_none() {
            ui.status("The device did not report its battery level.");
        }
        Setup {
            lifeline,
            wake_up_seconds,
        }
    }
}
