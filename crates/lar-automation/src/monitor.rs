//! The monitor: alerts when an automation fails or a plugin stays down, and the post-run
//! reports of the first week.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use lar_config::MonitorConfig;
use lar_core::{ActionDispatcher, Bus, Clock};
use lar_plugin_api::{ActionCall, Event, Health, RunOutcome, RunRecord, StepResult};
use serde_json::{Map, Value, json};
use tokio::sync::broadcast::{Receiver, error::RecvError};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// What the monitor needs from the rest of the program.
pub struct MonitorDeps {
    /// Where `AutomationRan` and `PluginHealth` events come from.
    pub bus: Bus,
    /// Where alerts go (the `notify` actions from the config).
    pub dispatcher: Arc<dyn ActionDispatcher>,
    /// The time source.
    pub clock: Arc<dyn Clock>,
    /// The home time zone, for `report_every_run_until`.
    pub tz: TimeZone,
    /// Cancelled at shutdown.
    pub cancel: CancellationToken,
}

/// At most one failure alert per automation in this window.
const THROTTLE: SignedDuration = SignedDuration::from_secs(15 * 60);
/// How often plugin outages are checked.
const CHECK_EVERY: Duration = Duration::from_secs(60);

/// Starts the monitor task.
pub fn spawn(config: MonitorConfig, deps: MonitorDeps) -> JoinHandle<()> {
    // Subscribe before the task starts, so no event sent right after `spawn` is missed.
    let rx = deps.bus.subscribe();
    let notify = config.notify.clone().into_vec();
    let monitor = Monitor {
        config,
        notify,
        deps,
        throttle: HashMap::new(),
        down: HashMap::new(),
    };
    tokio::spawn(monitor.run(rx))
}

struct Throttle {
    last_alert: Timestamp,
    suppressed: u32,
}

struct Outage {
    since: Timestamp,
    reason: String,
    alerted: bool,
}

struct Monitor {
    config: MonitorConfig,
    notify: Vec<String>,
    deps: MonitorDeps,
    throttle: HashMap<String, Throttle>,
    down: HashMap<&'static str, Outage>,
}

impl Monitor {
    async fn run(mut self, mut rx: Receiver<Event>) {
        let mut tick = self.deps.clock.sleep(CHECK_EVERY);
        loop {
            tokio::select! {
                () = self.deps.cancel.cancelled() => return,
                () = &mut tick => {
                    self.check_outages().await;
                    tick = self.deps.clock.sleep(CHECK_EVERY);
                }
                ev = rx.recv() => match ev {
                    Ok(Event::AutomationRan { record }) => self.on_run(&record).await,
                    Ok(Event::PluginHealth { domain, health }) => self.on_health(domain, health).await,
                    Ok(Event::StateChanged { .. }) => {}
                    Err(RecvError::Lagged(n)) => tracing::warn!("monitor missed {n} events"),
                    Err(RecvError::Closed) => return,
                },
            }
        }
    }

    async fn on_run(&mut self, rec: &RunRecord) {
        // Standalone script runs are not automations; their callers report for them.
        if rec.automation.starts_with("script.") {
            return;
        }
        let name = rec.alias.as_deref().unwrap_or(&rec.automation);
        if rec.outcome.is_failure() {
            self.on_failure(rec, name).await;
            return;
        }
        let message = match &rec.outcome {
            RunOutcome::Ok | RunOutcome::ConditionsFalse => {
                let d = rec.finished.duration_since(rec.started);
                format!("Finished in {}.", fmt_duration(d))
            }
            RunOutcome::Stopped(reason) => format!("Stopped: {reason}."),
            _ => return,
        };
        let Some(until) = self.config.report_every_run_until else {
            return;
        };
        if self.deps.clock.now().to_zoned(self.deps.tz.clone()).date() > until {
            return;
        }
        let data = self.config.report_data.clone();
        self.send(&format!("Lar: {name} \u{2713}"), &message, &data)
            .await;
    }

    async fn on_failure(&mut self, rec: &RunRecord, name: &str) {
        let now = self.deps.clock.now();
        let mut more = 0;
        match self.throttle.get_mut(&rec.automation) {
            Some(t) if now.duration_since(t.last_alert) < THROTTLE => {
                t.suppressed += 1;
                return;
            }
            Some(t) => {
                more = t.suppressed;
                t.suppressed = 0;
                t.last_alert = now;
            }
            None => {
                self.throttle.insert(
                    rec.automation.clone(),
                    Throttle {
                        last_alert: now,
                        suppressed: 0,
                    },
                );
            }
        }
        let mut message = match &rec.outcome {
            RunOutcome::Failed(r) | RunOutcome::Missed(r) => r.clone(),
            _ => String::new(),
        };
        let bad_step = rec.steps.iter().rev().find(|s| {
            matches!(
                s.result,
                StepResult::Failed(_) | StepResult::ErrorContinued(_)
            )
        });
        if let Some(step) = bad_step {
            message.push_str(&format!(" (at {})", step.path));
        }
        if more > 0 {
            message.push_str(&format!(" ({more} more failures since the last alert)"));
        }
        let data = self.config.data.clone();
        self.send(&format!("Lar: {name} failed"), &message, &data)
            .await;
    }

    async fn on_health(&mut self, domain: &'static str, health: Health) {
        match health {
            Health::Down(reason) => {
                let since = self.deps.clock.now();
                self.down.entry(domain).or_insert(Outage {
                    since,
                    reason,
                    alerted: false,
                });
            }
            Health::Ok => {
                if let Some(o) = self.down.remove(domain)
                    && o.alerted
                {
                    let msg = format!("{domain} is working again.");
                    self.send(&format!("Lar: {domain} recovered"), &msg, &Map::new())
                        .await;
                }
            }
            // Reduced function is not an outage; leave any outage timer as it is.
            Health::Degraded(_) => {}
        }
    }

    async fn check_outages(&mut self) {
        let now = self.deps.clock.now();
        let limit =
            SignedDuration::try_from(self.config.plugin_down_after).unwrap_or(SignedDuration::MAX);
        let mut due: Vec<(&'static str, String)> = Vec::new();
        for (domain, o) in &mut self.down {
            if !o.alerted && now.duration_since(o.since) > limit {
                o.alerted = true;
                due.push((domain, o.reason.clone()));
            }
        }
        due.sort();
        for (domain, reason) in due {
            self.send(&format!("Lar: {domain} is down"), &reason, &Map::new())
                .await;
        }
    }

    /// Tries each notify action in order until one works; never retries.
    async fn send(&self, title: &str, message: &str, extra: &Map<String, Value>) {
        let mut data = extra.clone();
        data.insert("title".into(), json!(title));
        data.insert("message".into(), json!(message));
        for action in &self.notify {
            let Some((domain, name)) = action.split_once('.') else {
                tracing::warn!(action, "monitor: notify action is not domain.name");
                continue;
            };
            // `notify.<name>` belongs to the plugin whose domain is `<name>`.
            if self.down.contains_key(name) {
                tracing::warn!(action, "monitor: skipping notify through a down plugin");
                continue;
            }
            let call = ActionCall {
                domain: domain.into(),
                name: name.into(),
                target: Vec::new(),
                data: Value::Object(data.clone()),
            };
            match self.deps.dispatcher.call(call).await {
                Ok(_) => return,
                Err(e) => tracing::warn!(action, "monitor: notify failed: {e}"),
            }
        }
        tracing::error!(title, "monitor: no notify action worked; alert dropped");
    }
}

fn fmt_duration(d: SignedDuration) -> String {
    let ms = d.as_millis().max(0);
    if ms < 1000 {
        format!("{ms} ms")
    } else if ms < 60_000 {
        format!("{} s", ms / 1000)
    } else {
        format!("{} min {} s", ms / 60_000, (ms / 1000) % 60)
    }
}
