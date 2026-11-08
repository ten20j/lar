//! The `parallel:` step.

use std::sync::Arc;

use futures_util::future::join_all;
use lar_config::{Step, StepKind};

use super::{Executor, Flow, Scope, StepError, StepOut};

/// Runs one `parallel` step.
pub(crate) async fn run(ex: &Arc<Executor>, step: &Step, scope: &mut Scope, path: &str) -> StepOut {
    let StepKind::Parallel(branches) = &step.kind else {
        return Err(StepError::Failed("not a parallel step".into()));
    };
    let mut children: Vec<Scope> = branches.iter().map(|_| scope.child()).collect();
    let paths: Vec<String> = (0..branches.len())
        .map(|i| format!("{path}/parallel[{i}]"))
        .collect();
    let results = join_all(
        branches
            .iter()
            .zip(children.iter_mut())
            .zip(&paths)
            .map(|((steps, child), p)| ex.run_sequence(steps, child, p)),
    )
    .await;
    // The first failure in branch order wins; a `Stop` only ends its own branch.
    for r in results {
        r?;
    }
    Ok((Flow::Next, format!("parallel: {} branches", branches.len())))
}
