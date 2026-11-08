//! The `delay:` step.

use std::sync::Arc;
use std::time::Duration;

use lar_config::{DurationSpec, Step, StepKind};

use super::{Executor, Flow, Scope, StepError, StepOut};

/// Runs one `delay` step.
pub(crate) async fn run(
    ex: &Arc<Executor>,
    step: &Step,
    scope: &mut Scope,
    _path: &str,
) -> StepOut {
    let StepKind::Delay(spec) = &step.kind else {
        return Err(StepError::Failed("not a delay step".into()));
    };
    let d = match spec {
        DurationSpec::Fixed(d) => *d,
        DurationSpec::Template(t) => {
            let text = ex
                .deps
                .templates
                .render_str(t, &scope.vars)
                .map_err(StepError::Failed)?;
            parse_rendered(&text).map_err(StepError::Failed)?
        }
    };
    tokio::select! {
        biased;
        () = scope.cancel.cancelled() => Err(StepError::Cancelled),
        () = ex.deps.clock.sleep(d) => Ok((Flow::Next, format!("delay {d:?}"))),
    }
}

/// A rendered duration: seconds (`90`, `1.5`) or `H:MM[:SS]`, the forms card K accepts.
/// lar-config exposes no string parser (only serde visitors), so this mirrors K's private one.
pub(super) fn parse_rendered(text: &str) -> Result<Duration, String> {
    let text = text.trim();
    let bad = || format!("`{text}` is not a duration");
    if text.contains(':') {
        let parts: Vec<&str> = text.split(':').collect();
        if !(2..=3).contains(&parts.len()) {
            return Err(bad());
        }
        let mut secs = 0.0_f64;
        for p in &parts {
            let n: f64 = p.trim().parse().map_err(|_| bad())?;
            if !n.is_finite() || n < 0.0 {
                return Err(bad());
            }
            secs = secs * 60.0 + n;
        }
        if parts.len() == 2 {
            // H:MM was folded as MM:SS above; scale up to hours and minutes.
            secs *= 60.0;
        }
        return Duration::try_from_secs_f64(secs).map_err(|_| bad());
    }
    let n: f64 = text.parse().map_err(|_| bad())?;
    Duration::try_from_secs_f64(n).map_err(|_| bad())
}
