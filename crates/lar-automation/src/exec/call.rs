//! The `action:` step, including `script.<id>` calls. Stub: card X0 fills this in.
#![allow(dead_code)]

use std::sync::Arc;

use lar_config::Step;

use super::{Executor, Scope, StepOut};

/// Runs one `action` step.
pub(crate) async fn run(
    _ex: &Arc<Executor>,
    _step: &Step,
    _scope: &mut Scope,
    _path: &str,
) -> StepOut {
    todo!("card X0")
}
