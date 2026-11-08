//! The `repeat:` step.

use std::sync::Arc;

use lar_config::{Step, StepKind};
use serde_json::{Map, json};

use super::condition::holds;
use super::{Executor, Scope, StepError, StepOut};

/// Most passes one `repeat` may make.
const MAX_PASSES: u64 = 10_000;

/// Runs one `repeat` step.
pub(crate) async fn run(ex: &Arc<Executor>, step: &Step, scope: &mut Scope, path: &str) -> StepOut {
    let StepKind::Repeat {
        count,
        while_,
        until,
        sequence,
    } = &step.kind
    else {
        return Err(StepError::Failed("not a repeat step".into()));
    };
    let count = match count {
        None => None,
        Some(c) => {
            let text = ex
                .deps
                .templates
                .render_str(c, &scope.vars)
                .map_err(StepError::Failed)?;
            let n: i64 = text.trim().parse().map_err(|_| {
                StepError::Failed(format!("repeat count `{}` is not an integer", text.trim()))
            })?;
            Some(
                u64::try_from(n)
                    .map_err(|_| StepError::Failed(format!("repeat count {n} is negative")))?,
            )
        }
    };
    let mut passes: u64 = 0;
    loop {
        if scope.cancel.is_cancelled() {
            return Err(StepError::Cancelled);
        }
        match count {
            Some(c) if passes >= c => break,
            None if !while_.is_empty() && !holds(ex, scope, while_)? => break,
            _ => {}
        }
        if passes >= MAX_PASSES {
            return Err(StepError::Failed(format!("repeat ran {MAX_PASSES} times")));
        }
        passes += 1;
        let mut child = scope.child();
        let mut info = Map::new();
        info.insert("index".into(), json!(passes));
        info.insert("first".into(), json!(passes == 1));
        if let Some(c) = count {
            info.insert("last".into(), json!(passes == c));
        }
        child.vars.set("repeat", info.into());
        let flow = ex
            .run_sequence(
                sequence,
                &mut child,
                &format!("{path}/repeat[{passes}]/sequence"),
            )
            .await?;
        if let super::Flow::Stop { .. } = flow {
            return Ok((flow, format!("repeat: stopped in pass {passes}")));
        }
        if !until.is_empty() && holds(ex, &child, until)? {
            break;
        }
        tokio::task::yield_now().await;
    }
    Ok((super::Flow::Next, format!("repeat: {passes} passes")))
}
