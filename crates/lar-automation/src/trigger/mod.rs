//! Triggers: one watcher task per trigger, each sending [`TriggerEvent`]s to the runner.
//!
//! This file is the contract. `time`, `state` and `sun` each expose `arm` and `validate` with the
//! same shape as the dispatchers below and match on their own `Trigger` variants.

pub mod start;
pub mod state;
pub mod sun;
pub mod time;
pub mod timer;

use std::sync::{Arc, Mutex, PoisonError};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use lar_config::{Common, Trigger};
use lar_core::{Bus, Clock, Kv, StateReader};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::template::Templates;

/// One firing of one trigger.
#[derive(Clone, Debug, PartialEq)]
pub struct TriggerEvent {
    /// The trigger's position in the automation's list.
    pub idx: usize,
    /// The trigger's `id`, or its index as a string, as in HA.
    pub id: String,
    /// "time" | "state" | "numeric_state" | "sun" | "homeassistant" | "manual".
    pub platform: &'static str,
    /// Timed triggers only: the deadline this fire belongs to.
    pub scheduled: Option<Timestamp>,
    /// When the trigger actually fired.
    pub fired_at: Timestamp,
    /// Becomes the `trigger` variable.
    pub vars: Value,
    /// For `RunRecord::trigger`, for example "time 00:00:00".
    pub summary: String,
}

/// Everything a trigger watcher needs from the rest of the program.
pub struct ArmCtx {
    /// The automation's id, for logs.
    pub automation: String,
    /// The time source.
    pub clock: Arc<dyn Clock>,
    /// The home time zone.
    pub tz: TimeZone,
    /// Current states.
    pub states: Arc<dyn StateReader>,
    /// The event bus (state triggers listen here).
    pub bus: Bus,
    /// For rendering trigger templates.
    pub templates: Arc<Templates>,
    /// Durable storage (the `lar/last_fire/<automation>` deadline).
    pub kv: Arc<dyn Kv>,
    /// The home's position, if configured; the sun trigger needs it.
    pub location: Option<Location>,
    /// Watchers end within 1 s of this being cancelled.
    pub cancel: CancellationToken,
}

/// Where the home is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Location {
    /// Degrees north.
    pub latitude: f64,
    /// Degrees east.
    pub longitude: f64,
    /// Metres above sea level.
    pub elevation: f64,
}

/// The next deadline of one timed trigger, for the UI. None when unknown or not timed.
#[derive(Clone, Default)]
pub struct NextSlot(Arc<Mutex<Option<Timestamp>>>);

impl NextSlot {
    /// Records the next deadline.
    pub fn set(&self, t: Option<Timestamp>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = t;
    }

    /// The last recorded deadline.
    pub fn get(&self) -> Option<Timestamp> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The fields every trigger kind shares.
pub fn common(t: &Trigger) -> &Common {
    match t {
        Trigger::Time { common, .. }
        | Trigger::State { common, .. }
        | Trigger::NumericState { common, .. }
        | Trigger::Sun { common, .. }
        | Trigger::Start { common } => common,
    }
}

/// The id a trigger event carries: the configured `id`, or the index as a string.
pub fn trigger_id(t: &Trigger, idx: usize) -> String {
    common(t).id.clone().unwrap_or_else(|| idx.to_string())
}

/// Spawns the watcher for one trigger and returns once it's armed. Dispatches to time/state/sun.
/// A disabled trigger is not armed.
pub async fn arm(
    t: &Trigger,
    idx: usize,
    ctx: &ArmCtx,
    tx: mpsc::Sender<TriggerEvent>,
    next: NextSlot,
) -> Result<(), String> {
    if !common(t).enabled {
        return Ok(());
    }
    match t {
        Trigger::Time { .. } => time::arm(t, idx, ctx, tx, next).await,
        Trigger::State { .. } | Trigger::NumericState { .. } => {
            state::arm(t, idx, ctx, tx, next).await
        }
        Trigger::Sun { .. } => sun::arm(t, idx, ctx, tx, next).await,
        Trigger::Start { .. } => start::arm(t, idx, ctx, tx, next).await,
    }
}

/// Problems with one trigger's settings, one message each. `location` is the configured home.
pub fn validate(t: &Trigger, location: Option<&Location>) -> Vec<String> {
    match t {
        Trigger::Time { .. } => time::validate(t, location),
        Trigger::State { .. } | Trigger::NumericState { .. } => state::validate(t, location),
        Trigger::Sun { .. } => sun::validate(t, location),
        Trigger::Start { .. } => start::validate(t),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_slot_set_get_and_shared_between_clones() {
        let slot = NextSlot::default();
        assert_eq!(slot.get(), None);
        let other = slot.clone();
        let t: Timestamp = "2026-11-08T08:00:00Z".parse().unwrap();
        slot.set(Some(t));
        assert_eq!(other.get(), Some(t));
        other.set(None);
        assert_eq!(slot.get(), None);
    }

    #[test]
    fn trigger_id_defaults_to_index() {
        let mk = |id: Option<&str>| Trigger::Time {
            at: vec!["00:00:00".into()],
            weekday: vec![],
            common: Common {
                id: id.map(String::from),
                enabled: true,
            },
        };
        assert_eq!(trigger_id(&mk(None), 2), "2");
        assert_eq!(trigger_id(&mk(Some("midnight")), 2), "midnight");
    }
}
