//! `trigger: state` and `trigger: numeric_state`. Stub: card S1 fills this in.

use lar_config::Trigger;
use tokio::sync::mpsc;

use super::{ArmCtx, Location, NextSlot, TriggerEvent};

/// Arms a `Trigger::State` or `Trigger::NumericState`.
pub async fn arm(
    _t: &Trigger,
    _idx: usize,
    _ctx: &ArmCtx,
    _tx: mpsc::Sender<TriggerEvent>,
    _next: NextSlot,
) -> Result<(), String> {
    todo!("card S1")
}

/// Problems with a state trigger's settings.
pub fn validate(_t: &Trigger, _location: Option<&Location>) -> Vec<String> {
    todo!("card S1")
}
