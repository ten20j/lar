//! `trigger: sun` (D10). Stub: card S3 fills this in.

use lar_config::Trigger;
use tokio::sync::mpsc;

use super::{ArmCtx, Location, NextSlot, TriggerEvent};

/// Arms a `Trigger::Sun`.
pub async fn arm(
    _t: &Trigger,
    _idx: usize,
    _ctx: &ArmCtx,
    _tx: mpsc::Sender<TriggerEvent>,
    _next: NextSlot,
) -> Result<(), String> {
    todo!("card S3")
}

/// Problems with a sun trigger, including a missing `latitude`/`longitude` in `lar.yaml`.
pub fn validate(_t: &Trigger, _location: Option<&Location>) -> Vec<String> {
    todo!("card S3")
}
