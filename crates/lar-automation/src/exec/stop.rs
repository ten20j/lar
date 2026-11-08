//! The `stop:` step.

use std::sync::Arc;

use lar_config::{Step, StepKind};

use super::{Executor, Flow, Scope, StepError, StepOut};

/// Runs one `stop` step.
pub(crate) async fn run(
    ex: &Arc<Executor>,
    step: &Step,
    scope: &mut Scope,
    _path: &str,
) -> StepOut {
    let StepKind::Stop { reason, error } = &step.kind else {
        return Err(StepError::Failed("not a stop step".into()));
    };
    let reason = ex
        .deps
        .templates
        .render_str(reason, &scope.vars)
        .map_err(StepError::Failed)?;
    let summary = format!("stop: {reason}");
    Ok((
        Flow::Stop {
            reason,
            error: *error,
        },
        summary,
    ))
}
