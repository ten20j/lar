//! The `condition:` step (a condition used as a step). Stub: card XA fills this in.
#![allow(dead_code)]

use std::sync::Arc;

use lar_config::Step;

use super::{Executor, Scope, StepOut};

/// Runs one `condition` step.
pub(crate) async fn run(
    _ex: &Arc<Executor>,
    _step: &Step,
    _scope: &mut Scope,
    _path: &str,
) -> StepOut {
    todo!("card XA")
}
