//! `trigger: time`. Stub: card S2 fills this in.

use lar_config::Trigger;
use tokio::sync::mpsc;

use super::{ArmCtx, Location, NextSlot, TriggerEvent};

/// Arms a `Trigger::Time`: one watcher over all its `at` times and weekdays.
pub async fn arm(
    _t: &Trigger,
    _idx: usize,
    _ctx: &ArmCtx,
    _tx: mpsc::Sender<TriggerEvent>,
    _next: NextSlot,
) -> Result<(), String> {
    todo!("card S2")
}

/// Problems with a `Trigger::Time`'s `at` and `weekday` values.
pub fn validate(_t: &Trigger, _location: Option<&Location>) -> Vec<String> {
    todo!("card S2")
}
