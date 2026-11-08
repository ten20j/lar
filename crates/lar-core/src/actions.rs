//! The action registry: routes `domain.name` calls to the plugin that declared them.

use std::collections::HashMap;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use lar_plugin_api::{ActionCall, ActionDesc, ActionKind, Ctx, Integration};

use crate::backend::CoreBackend;
use crate::{ActionDispatcher, DispatchError};

/// How long one action call may run before it is aborted.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(30);

struct Handler {
    /// The plugin's domain, for error messages.
    owner: &'static str,
    plugin: Arc<dyn Integration>,
    ctx: Ctx,
    kind: ActionKind,
}

/// Maps `domain.name` to the plugin that handles it.
pub struct ActionRegistry {
    // Plugins register after a (possibly retried) setup, long after the registry is shared.
    handlers: RwLock<HashMap<String, Handler>>,
    /// Entity routing asks this who owns a target (D1); card A uses it.
    #[allow(dead_code)]
    owners: Arc<CoreBackend>,
}

impl ActionRegistry {
    /// An empty registry; `owners` tells entity actions which plugin owns each target.
    pub fn new(owners: Arc<CoreBackend>) -> Self {
        Self {
            handlers: RwLock::new(HashMap::new()),
            owners,
        }
    }

    /// Removes everything `owner` registered.
    pub fn unregister(&self, _owner: &'static str) {
        todo!("card A")
    }

    /// Registers every action of one plugin, all or nothing. Fails with a message naming the
    /// plugin that already holds one of the actions.
    pub fn register(
        &self,
        owner: &'static str,
        plugin: Arc<dyn Integration>,
        ctx: Ctx,
        actions: &[ActionDesc],
    ) -> Result<(), String> {
        let mut map = self
            .handlers
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        for a in actions {
            let key = format!("{}.{}", a.domain, a.name);
            if let Some(h) = map.get(&key)
                && h.owner != owner
            {
                return Err(format!("action {key} is already registered by {}", h.owner));
            }
        }
        for a in actions {
            map.insert(
                format!("{}.{}", a.domain, a.name),
                Handler {
                    owner,
                    plugin: Arc::clone(&plugin),
                    ctx: ctx.clone(),
                    kind: a.kind,
                },
            );
        }
        Ok(())
    }

    /// The registered actions as `domain.name`, sorted.
    pub fn names(&self) -> Vec<String> {
        let map = self.handlers.read().unwrap_or_else(PoisonError::into_inner);
        let mut names: Vec<String> = map.keys().cloned().collect();
        names.sort();
        names
    }
}

#[async_trait]
impl ActionDispatcher for ActionRegistry {
    async fn call(&self, call: ActionCall) -> Result<serde_json::Value, DispatchError> {
        let key = format!("{}.{}", call.domain, call.name);
        let (owner, plugin, ctx) = {
            let map = self.handlers.read().unwrap_or_else(PoisonError::into_inner);
            match map.get(&key) {
                Some(h) if h.kind == ActionKind::Entity => todo!("card A: entity routing"),
                Some(h) => (h.owner, Arc::clone(&h.plugin), h.ctx.clone()),
                None => return Err(DispatchError::UnknownAction(key)),
            }
        };
        // A spawned task turns a panic or a hang in the plugin into an error, not a crash.
        let mut task = tokio::spawn(async move { plugin.call(&ctx, call).await });
        match tokio::time::timeout(CALL_TIMEOUT, &mut task).await {
            Err(_) => {
                task.abort();
                Err(DispatchError::Timeout {
                    action: key,
                    secs: CALL_TIMEOUT.as_secs(),
                })
            }
            Ok(Ok(result)) => result.map_err(DispatchError::Plugin),
            // A task that was cancelled (runtime shutting down) died just as a panic would.
            Ok(Err(_)) => Err(DispatchError::Panicked(owner.to_owned())),
        }
    }
}
