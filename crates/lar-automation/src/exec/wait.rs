//! The `wait_template:` step.

use std::sync::Arc;
use std::time::Duration;

use lar_config::{DurationSpec, Step, StepKind};
use lar_plugin_api::Event;
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;
use tokio::time::Instant;

use super::delay::parse_rendered;
use super::{Executor, Flow, Scope, StepError, StepOut};

/// Templates that use `now()` change without any state change, so re-check this often.
const RECHECK: Duration = Duration::from_secs(60);

/// Runs one `wait_template` step.
pub(crate) async fn run(
    ex: &Arc<Executor>,
    step: &Step,
    scope: &mut Scope,
    _path: &str,
) -> StepOut {
    let StepKind::WaitTemplate {
        template,
        timeout,
        continue_on_timeout,
    } = &step.kind
    else {
        return Err(StepError::Failed("not a wait_template step".into()));
    };
    let timeout = match timeout {
        None => None,
        Some(DurationSpec::Fixed(d)) => Some(*d),
        Some(DurationSpec::Template(t)) => {
            let text = ex
                .deps
                .templates
                .render_str(t, &scope.vars)
                .map_err(StepError::Failed)?;
            Some(parse_rendered(&text).map_err(StepError::Failed)?)
        }
    };
    let started = Instant::now();
    // Subscribe before the first check, so a change in between is not missed.
    let mut rx = ex.deps.bus.subscribe();
    let check = |scope: &Scope| {
        ex.deps
            .templates
            .eval_bool(template, &scope.vars)
            .map_err(StepError::Failed)
    };
    let mut timer = timeout.map(|d| ex.deps.clock.sleep(d));
    let mut tick = ex.deps.clock.sleep(RECHECK);
    let mut done = check(scope)?;
    while !done {
        let mut recheck = false;
        tokio::select! {
            biased;
            () = scope.cancel.cancelled() => return Err(StepError::Cancelled),
            () = async { match timer.as_mut() { Some(t) => t.await, None => std::future::pending().await } } => break,
            () = &mut tick => {
                tick = ex.deps.clock.sleep(RECHECK);
                recheck = true;
            }
            ev = rx.recv() => match ev {
                Ok(Event::StateChanged { .. }) | Err(RecvError::Lagged(_)) => recheck = true,
                Ok(_) => {}
                // The bus is gone; only the timers and cancellation can end the wait now.
                Err(RecvError::Closed) => {
                    rx = ex.deps.bus.subscribe();
                    tokio::task::yield_now().await;
                }
            },
        }
        if recheck {
            done = check(scope)?;
        }
    }
    let elapsed = started.elapsed();
    let remaining = timeout.map(|d| d.saturating_sub(elapsed).as_secs_f64());
    scope.vars.set(
        "wait",
        json!({"completed": done, "remaining": remaining, "trigger": null}),
    );
    if done {
        let summary = format!("wait: completed after {:.1} s", elapsed.as_secs_f64());
        return Ok((Flow::Next, summary));
    }
    let after = timeout.map_or(0.0, |d| d.as_secs_f64());
    let summary = format!("wait: timed out after {after} s");
    if *continue_on_timeout {
        Ok((Flow::Next, summary))
    } else {
        Ok((
            Flow::Stop {
                reason: "wait_template timed out".into(),
                error: false,
            },
            summary,
        ))
    }
}
