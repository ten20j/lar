//! The `action:` step, including `script.<id>` calls.

use std::sync::Arc;

use lar_config::{Step, StepKind};
use lar_plugin_api::{ActionCall, EntityId};
use serde_json::Value;

use super::{Executor, Flow, Scope, StepError, StepOut};

/// Runs one `action` step.
pub(crate) async fn run(ex: &Arc<Executor>, step: &Step, scope: &mut Scope, path: &str) -> StepOut {
    let StepKind::Call {
        action,
        target,
        data,
        response_variable,
    } = &step.kind
    else {
        return Err(StepError::Failed("not a call step".into()));
    };
    let templates = &ex.deps.templates;

    // Targets may be templates; each must be a valid entity id once rendered.
    let mut targets = Vec::with_capacity(target.len());
    for t in target {
        let rendered = if crate::template::Templates::is_template(t) {
            templates.render_str(t, &scope.vars).map_err(failed)?
        } else {
            t.clone()
        };
        let id = EntityId::new(rendered.trim())
            .map_err(|e| StepError::Failed(format!("invalid target {rendered:?}: {e}")))?;
        targets.push(id);
    }

    let rendered = templates
        .render_value(&Value::Object(data.clone()), &scope.vars)
        .map_err(failed)?;

    let summary = if targets.is_empty() {
        action.clone()
    } else {
        let names: Vec<&str> = targets.iter().map(EntityId::as_str).collect();
        format!("{action} → {}", names.join(", "))
    };

    let response = if let Some(id) = action.strip_prefix("script.") {
        let Some(host) = ex.scripts.get().and_then(|w| w.upgrade()) else {
            return Err(StepError::Failed("scripts are not available".into()));
        };
        let fields = match rendered {
            Value::Object(m) => m,
            _ => serde_json::Map::new(),
        };
        host.call_script(id, fields, scope, path).await?
    } else {
        let Some((domain, name)) = action.split_once('.') else {
            return Err(StepError::Failed(format!(
                "action {action:?} must look like domain.name"
            )));
        };
        ex.deps
            .dispatcher
            .call(ActionCall {
                domain: domain.to_owned(),
                name: name.to_owned(),
                target: targets,
                data: rendered,
            })
            .await
            .map_err(|e| StepError::Failed(e.to_string()))?
    };

    if let Some(var) = response_variable {
        scope.vars.set(var, response);
    }
    Ok((Flow::Next, summary))
}

fn failed(e: String) -> StepError {
    StepError::Failed(e)
}
