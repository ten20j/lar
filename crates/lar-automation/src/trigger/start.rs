//! `trigger: homeassistant` / `trigger: lar` with `event: start` (phase 7, §5.6).
//!
//! Nothing watches anything here. The runner calls [`event`] once per start trigger, after it has
//! armed every trigger of every automation, so plugins are set up and restored states are in
//! place when the run begins. That is why [`arm`] does nothing: firing from `arm` would let a
//! start run begin before the automation's other triggers (or other automations) are armed.

use jiff::Timestamp;
use lar_config::Trigger;
use serde_json::json;
use tokio::sync::mpsc;

use super::{ArmCtx, NextSlot, TriggerEvent, trigger_id};

/// Arms a `Trigger::Start`. There is nothing to watch; the runner fires it with [`event`].
pub async fn arm(
    _t: &Trigger,
    _idx: usize,
    _ctx: &ArmCtx,
    _tx: mpsc::Sender<TriggerEvent>,
    _next: NextSlot,
) -> Result<(), String> {
    Ok(())
}

/// Problems with a start trigger. The parser already rejects every `event` except `start`.
pub fn validate(_t: &Trigger) -> Vec<String> {
    Vec::new()
}

/// The event the runner sends for a start trigger. `trigger.platform` is "homeassistant" for both
/// spellings, as in HA.
pub fn event(t: &Trigger, idx: usize, now: Timestamp) -> TriggerEvent {
    let id = trigger_id(t, idx);
    TriggerEvent {
        idx,
        vars: json!({
            "platform": "homeassistant",
            "event": "start",
            "id": id,
            "idx": idx.to_string(),
            "description": "Home Assistant start",
        }),
        id,
        platform: "homeassistant",
        scheduled: None,
        fired_at: now,
        summary: "homeassistant start".into(),
    }
}
