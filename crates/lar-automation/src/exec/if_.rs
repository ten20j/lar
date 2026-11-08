//! The `if:` step.

use std::sync::Arc;

use lar_config::{Step, StepKind};

use super::condition::holds;
use super::{Executor, Flow, Scope, StepError, StepOut};

/// Runs one `if` step.
pub(crate) async fn run(ex: &Arc<Executor>, step: &Step, scope: &mut Scope, path: &str) -> StepOut {
    let StepKind::If {
        conditions,
        then,
        else_,
    } = &step.kind
    else {
        return Err(StepError::Failed("not an if step".into()));
    };
    let (branch, name) = if holds(ex, scope, conditions)? {
        (then, "then")
    } else {
        (else_, "else")
    };
    let summary = format!("if {} → {name}", name == "then");
    if branch.is_empty() {
        return Ok((Flow::Next, summary));
    }
    // A child scope keeps branch variables from leaking out (D12).
    let mut child = scope.child();
    let flow = ex
        .run_sequence(branch, &mut child, &format!("{path}/{name}"))
        .await?;
    Ok((flow, summary))
}
