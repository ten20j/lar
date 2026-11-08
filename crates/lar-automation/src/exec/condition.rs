//! The `condition:` step (a condition used as a step).

use std::sync::Arc;

use lar_config::{Condition, Step, StepKind};

use super::{Executor, Flow, Scope, StepError, StepOut};
use crate::condition::{EvalCtx, evaluate_all};

/// Evaluates `conds` (AND) against the executor's state and the scope's variables.
/// Shared with `if`; a template error becomes `Failed`.
pub(super) fn holds(ex: &Executor, scope: &Scope, conds: &[Condition]) -> Result<bool, StepError> {
    let ctx = EvalCtx {
        states: ex.deps.states.as_ref(),
        templates: &ex.deps.templates,
        vars: &scope.vars,
        now: ex.deps.clock.now(),
        tz: &ex.deps.tz,
    };
    evaluate_all(conds, &ctx).map_err(StepError::Failed)
}

/// Runs one `condition` step.
pub(crate) async fn run(
    ex: &Arc<Executor>,
    step: &Step,
    scope: &mut Scope,
    _path: &str,
) -> StepOut {
    let StepKind::Condition(cond) = &step.kind else {
        return Err(StepError::Failed("not a condition step".into()));
    };
    if holds(ex, scope, std::slice::from_ref(cond))? {
        Ok((Flow::Next, "condition true".into()))
    } else {
        Ok((
            Flow::Stop {
                reason: "condition failed".into(),
                error: false,
            },
            "condition false".into(),
        ))
    }
}
