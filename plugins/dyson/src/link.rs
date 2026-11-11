//! The connection to one Dyson: connect, subscribe, poll, watchdog, reconnect (card DC, D16).

use std::collections::hash_map::RandomState;
use std::future::Future;
use std::hash::{BuildHasher, Hasher};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use lar_mqtt::{
    Client, ConnectOptions, ConnectReturnCode, MqttError, Password, Protocol, QoS, connect,
    random_client_id,
};
use lar_plugin_api::{Ctx, Redactor};
use serde_json::json;
use tokio::sync::{Notify, watch};
use tokio::time::{Instant, MissedTickBehavior};
use tracing::{debug, info, warn};

use crate::Timings;
use crate::config::{DeviceConfig, TemperatureUnit};
use crate::entities::{Ids, render};
use crate::protocol::{
    Applied, DeviceState, command_topic, request_current_state, request_environment, status_topic,
};

/// A session that lasted this long resets the backoff.
const STABLE_AFTER: Duration = Duration::from_secs(60);
/// The most a graceful DISCONNECT may delay shutdown.
const DISCONNECT_WAIT: Duration = Duration::from_millis(500);
/// The message shown for a refused login. It never includes the credential.
pub(crate) const CREDENTIAL_REFUSED: &str = "the credential was refused";

/// What every link shares: timings, units and the secret redactor.
pub(crate) struct Settings {
    pub timings: Timings,
    pub env_interval: Duration,
    pub silence: Duration,
    pub protocol: Protocol,
    pub unit: TemperatureUnit,
    pub redact: Redactor,
}

/// Why a session ended.
enum Fail {
    /// The cancellation token fired.
    Cancelled,
    /// The Dyson turned our login away; retrying fast would be pointless.
    CredentialRefused,
    /// Anything else, already redacted.
    Other(String),
}

impl Fail {
    fn mqtt(e: &MqttError, redact: &Redactor) -> Self {
        match e {
            MqttError::Refused(
                ConnectReturnCode::BadCredentials | ConnectReturnCode::NotAuthorized,
            ) => Fail::CredentialRefused,
            other => Fail::Other(redact.apply(&other.to_string())),
        }
    }
}

struct Shared {
    state: DeviceState,
    client: Option<Client>,
    last_error: Option<String>,
    down_since: Instant,
}

/// One Dyson: its entities, cached state and connection.
pub(crate) struct Link {
    pub cfg: DeviceConfig,
    pub ids: Ids,
    shared: Mutex<Shared>,
    /// Asks the loop to connect now (connect on demand).
    wake: Notify,
    connected: watch::Sender<bool>,
    /// Counts CURRENT-STATE and STATE-CHANGE messages applied.
    seq: watch::Sender<u64>,
    /// Tells the health task something changed.
    changed: Arc<Notify>,
}

/// Exponential backoff from `base`, capped at `max`, with +-20 % jitter.
fn backoff_delay(base: Duration, max: Duration, attempt: u32, fraction: f64) -> Duration {
    let raw = base.saturating_mul(1u32 << attempt.min(20)).min(max);
    raw.mul_f64(0.8 + 0.4 * fraction.clamp(0.0, 1.0))
}

/// A pseudo-random number in `0.0..1.0` without a rand crate (std seeds `RandomState` from the OS).
fn jitter_fraction() -> f64 {
    let bits = RandomState::new().build_hasher().finish() >> 11;
    // 53 bits fit an f64 mantissa exactly.
    bits as f64 / (1u64 << 53) as f64
}

/// Runs `f`, unless the plugin is cancelled first.
async fn or_cancel<T>(ctx: &Ctx, f: impl Future<Output = T>) -> Result<T, Fail> {
    tokio::select! {
        biased;
        () = ctx.cancelled() => Err(Fail::Cancelled),
        v = f => Ok(v),
    }
}

impl Link {
    /// A link that has not connected yet.
    pub(crate) fn new(cfg: DeviceConfig, ids: Ids, changed: Arc<Notify>) -> Self {
        Self {
            cfg,
            ids,
            shared: Mutex::new(Shared {
                state: DeviceState::default(),
                client: None,
                last_error: None,
                down_since: Instant::now(),
            }),
            wake: Notify::new(),
            connected: watch::channel(false).0,
            seq: watch::channel(0).0,
            changed,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The cached device state.
    pub(crate) fn state(&self) -> DeviceState {
        self.lock().state.clone()
    }

    /// The live client, if connected.
    fn client_now(&self) -> Option<Client> {
        self.lock().client.clone().filter(|c| !c.is_closed())
    }

    /// If disconnected: for how long, and why.
    pub(crate) fn down_info(&self) -> Option<(Duration, String)> {
        let sh = self.lock();
        if sh.client.is_some() {
            return None;
        }
        let why = sh
            .last_error
            .clone()
            .unwrap_or_else(|| "not connected yet".to_string());
        Some((sh.down_since.elapsed(), why))
    }

    /// A receiver for the applied-state counter.
    pub(crate) fn seq_rx(&self) -> watch::Receiver<u64> {
        self.seq.subscribe()
    }

    /// Publishes all nine entities from the cached state.
    pub(crate) fn publish(&self, ctx: &Ctx, s: &Settings) {
        let (state, connected, last_error) = {
            let sh = self.lock();
            (sh.state.clone(), sh.client.is_some(), sh.last_error.clone())
        };
        let rendered = render(
            &self.ids,
            &self.cfg.name,
            &state,
            connected,
            last_error.as_deref(),
            s.unit,
        );
        for (id, st, mut attrs) in rendered {
            if id == self.ids.connected {
                attrs.insert("host".into(), json!(self.cfg.host));
            }
            if let Err(e) = ctx.publish(&id, st, attrs) {
                warn!(entity = %id, error = %e, "could not publish a Dyson entity");
            }
        }
    }

    /// Sends both state requests (QoS 0).
    pub(crate) async fn request_all(
        &self,
        client: &Client,
        now: jiff::Timestamp,
    ) -> Result<(), MqttError> {
        let topic = command_topic(&self.cfg.product_type, &self.cfg.serial);
        client
            .publish(&topic, request_current_state(now), QoS::AtMostOnce, false)
            .await?;
        client
            .publish(&topic, request_environment(now), QoS::AtMostOnce, false)
            .await
    }

    /// The connection for an action. A disconnected Dyson is asked to connect, and the wait is
    /// bounded by `connect_wait` (D16).
    pub(crate) async fn ensure_connected(&self, s: &Settings) -> Result<Client, String> {
        if let Some(c) = self.client_now() {
            return Ok(c);
        }
        self.wake.notify_one();
        let mut rx = self.connected.subscribe();
        let up = matches!(
            tokio::time::timeout(s.timings.connect_wait, rx.wait_for(|c| *c)).await,
            Ok(Ok(_))
        );
        if up && let Some(c) = self.client_now() {
            return Ok(c);
        }
        Err(match self.lock().last_error.clone() {
            Some(e) => format!("not connected ({e})"),
            None => "not connected".to_string(),
        })
    }

    /// Merges one status message into the cached state.
    fn apply(&self, ctx: &Ctx, payload: &[u8]) -> Option<Applied> {
        let applied = self.lock().state.apply(payload, ctx.now());
        match applied {
            Ok(Applied::State) => {
                self.seq.send_modify(|n| *n += 1);
                Some(Applied::State)
            }
            Ok(a) => Some(a),
            Err(_) => {
                // The error text could quote the payload, so it stays out of the log.
                warn!(device = %self.cfg.name, "ignoring an unparseable Dyson message");
                None
            }
        }
    }

    /// Records a disconnect and tells everyone.
    fn mark_down(&self, ctx: &Ctx, s: &Settings, error: Option<String>) {
        self.forget_client(error);
        self.publish(ctx, s);
        self.changed.notify_one();
    }

    /// Drops the connection without publishing. On cancellation (Lar stopping) the entities keep
    /// their last states, so they are saved and restored as real values instead of a one-second
    /// `unavailable` at every restart. A plugin stopped or reloaded while Lar runs is marked
    /// unavailable by the supervisor.
    fn forget_client(&self, error: Option<String>) {
        {
            let mut sh = self.lock();
            if sh.client.take().is_some() {
                sh.down_since = Instant::now();
            }
            sh.last_error = error;
        }
        self.connected.send_replace(false);
    }

    /// One connection, from CONNECT to its end. `Ok` means cancelled.
    async fn session(
        &self,
        ctx: &Ctx,
        s: &Settings,
        up_since: &mut Option<Instant>,
    ) -> Result<(), Fail> {
        let t = &s.timings;
        let name = &self.cfg.name;
        let fail = |e: MqttError| Fail::mqtt(&e, &s.redact);
        let mut opts = ConnectOptions::new(&self.cfg.host, self.cfg.port, random_client_id("lar-"));
        opts.username = Some(self.cfg.serial.clone());
        opts.password = Some(Password::new(self.cfg.credential.clone()));
        opts.protocol = s.protocol;
        opts.keep_alive = Duration::from_secs(60);
        opts.connect_timeout = t.first_state;
        opts.ack_timeout = t.refresh_wait;
        let (client, mut events) = or_cancel(ctx, connect(opts)).await?.map_err(fail)?;

        let status = status_topic(&self.cfg.product_type, &self.cfg.serial);
        let granted = or_cancel(ctx, client.subscribe(&status, QoS::AtMostOnce))
            .await?
            .map_err(fail)?;
        if granted.is_none() {
            return Err(Fail::Other(format!(
                "{name} refused the status subscription"
            )));
        }
        self.lock().state = DeviceState::default();
        or_cancel(ctx, self.request_all(&client, ctx.now()))
            .await?
            .map_err(fail)?;

        // Wait for the first CURRENT-STATE, and for the environment data the same request asked
        // for, so the first publish doesn't show the sensors as `unknown` for a moment (a gap in
        // their history at every reconnect). Without a state by the deadline the attempt fails;
        // without environment data it goes on, and the sensors fill in when it arrives.
        let deadline = Instant::now() + t.first_state;
        let (mut got_state, mut got_env) = (false, false);
        while !(got_state && got_env) {
            let got = or_cancel(ctx, tokio::time::timeout_at(deadline, events.recv())).await?;
            let msg = match got {
                Err(_) if got_state => break,
                Err(_) => return Err(Fail::Other(format!("no state from {name}"))),
                Ok(r) => r.map_err(fail)?,
            };
            if msg.topic == status {
                match self.apply(ctx, &msg.payload) {
                    Some(Applied::State) => got_state = true,
                    Some(Applied::Environment) => got_env = true,
                    _ => {}
                }
            }
        }

        {
            let mut sh = self.lock();
            sh.client = Some(client.clone());
            sh.last_error = None;
        }
        *up_since = Some(Instant::now());
        self.connected.send_replace(true);
        info!(device = %name, "connected to Dyson");
        self.publish(ctx, s);
        self.changed.notify_one();

        let command = command_topic(&self.cfg.product_type, &self.cfg.serial);
        let mut env = tokio::time::interval_at(Instant::now() + s.env_interval, s.env_interval);
        env.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut last_msg = Instant::now();
        loop {
            tokio::select! {
                () = ctx.cancelled() => {
                    // A slow DISCONNECT must not hold up shutdown.
                    let _ = tokio::time::timeout(DISCONNECT_WAIT, client.disconnect()).await;
                    return Ok(());
                }
                msg = events.recv() => {
                    let msg = msg.map_err(fail)?;
                    last_msg = Instant::now();
                    if msg.topic == status
                        && matches!(self.apply(ctx, &msg.payload), Some(Applied::State | Applied::Environment))
                    {
                        self.publish(ctx, s);
                    }
                }
                _ = env.tick() => {
                    client
                        .publish(&command, request_environment(ctx.now()), QoS::AtMostOnce, false)
                        .await
                        .map_err(fail)?;
                }
                () = tokio::time::sleep_until(last_msg + s.silence) => {
                    return Err(Fail::Other(format!(
                        "no messages from {name} for {}s",
                        s.silence.as_secs()
                    )));
                }
                // Already connected: nothing to do.
                () = self.wake.notified() => {}
            }
        }
    }

    /// Keeps the Dyson connected until cancelled (D16).
    pub(crate) async fn run(&self, ctx: &Ctx, s: &Settings) {
        let mut attempt: u32 = 0;
        loop {
            if ctx.is_cancelled() {
                self.forget_client(None);
                return;
            }
            let mut up_since = None;
            let outcome = self.session(ctx, s, &mut up_since).await;
            let (reason, refused) = match outcome {
                Ok(()) | Err(Fail::Cancelled) => {
                    self.forget_client(None);
                    return;
                }
                Err(Fail::CredentialRefused) => (CREDENTIAL_REFUSED.to_string(), true),
                Err(Fail::Other(m)) => (m, false),
            };
            if up_since.is_some_and(|t: Instant| t.elapsed() >= STABLE_AFTER) {
                attempt = 0;
            }
            let t = &s.timings;
            // A refused login only retries at the slowest pace.
            let delay = if refused {
                backoff_delay(t.backoff_max, t.backoff_max, 0, jitter_fraction())
            } else {
                backoff_delay(t.backoff_base, t.backoff_max, attempt, jitter_fraction())
            };
            attempt = attempt.saturating_add(1);
            warn!(device = %self.cfg.name, %reason, ?delay, "Dyson connection lost; reconnecting");
            self.mark_down(ctx, s, Some(reason));
            tokio::select! {
                () = ctx.cancelled() => return,
                () = self.wake.notified() => debug!(device = %self.cfg.name, "reconnect requested"),
                () = tokio::time::sleep(delay) => {}
            }
        }
    }
}
