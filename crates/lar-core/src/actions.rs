//! The action registry: routes `domain.name` calls to the plugin that declared them.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use lar_plugin_api::{ActionCall, ActionDesc, ActionKind, Ctx, EntityId, Integration};

use crate::backend::CoreBackend;
use crate::{ActionDispatcher, DispatchError};

/// How long one action call may run before it is aborted.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone)]
struct Handler {
    /// The plugin's domain, for error messages.
    owner: &'static str,
    plugin: Arc<dyn Integration>,
    ctx: Ctx,
}

/// Who handles one `domain.name`.
enum Route {
    /// One plugin handles every call.
    Service(Handler),
    /// Each owner handles the calls aimed at its own entities (D1).
    Entity(BTreeMap<&'static str, Handler>),
}

/// Maps `domain.name` to the plugin that handles it.
pub struct ActionRegistry {
    // Plugins register after a (possibly retried) setup, long after the registry is shared.
    routes: RwLock<HashMap<String, Route>>,
    /// Entity routing asks this who owns a target (D1).
    owners: Arc<CoreBackend>,
}

impl ActionRegistry {
    /// An empty registry; `owners` tells entity actions which plugin owns each target.
    pub fn new(owners: Arc<CoreBackend>) -> Self {
        Self {
            routes: RwLock::new(HashMap::new()),
            owners,
        }
    }

    /// Removes everything `owner` registered.
    pub fn unregister(&self, owner: &'static str) {
        let mut map = self.routes.write().unwrap_or_else(PoisonError::into_inner);
        map.retain(|_, route| match route {
            Route::Service(h) => h.owner != owner,
            Route::Entity(owners) => {
                owners.remove(owner);
                !owners.is_empty()
            }
        });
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
        let mut map = self.routes.write().unwrap_or_else(PoisonError::into_inner);
        let mut batch: HashMap<String, ActionKind> = HashMap::new();
        for a in actions {
            let key = format!("{}.{}", a.domain, a.name);
            if let Some(&kind) = batch.get(&key) {
                if kind != a.kind {
                    return Err(format!(
                        "action {key} is declared as both a service and an entity action by {owner}"
                    ));
                }
                continue;
            }
            batch.insert(key.clone(), a.kind);
            match (map.get(&key), a.kind) {
                (Some(Route::Service(h)), ActionKind::Service) if h.owner != owner => {
                    return Err(format!("action {key} is already registered by {}", h.owner));
                }
                (Some(Route::Service(h)), ActionKind::Entity) if h.owner != owner => {
                    return Err(format!(
                        "action {key} is already registered by {} as a service action",
                        h.owner
                    ));
                }
                (Some(Route::Entity(owners)), ActionKind::Service) => {
                    if let Some(other) = owners.keys().find(|o| **o != owner) {
                        return Err(format!(
                            "action {key} is already registered by {other} as an entity action"
                        ));
                    }
                }
                _ => {}
            }
        }
        let handler = Handler { owner, plugin, ctx };
        for (key, kind) in batch {
            match kind {
                ActionKind::Service => {
                    map.insert(key, Route::Service(handler.clone()));
                }
                ActionKind::Entity => {
                    let route = map
                        .entry(key)
                        .or_insert_with(|| Route::Entity(BTreeMap::new()));
                    match route {
                        Route::Entity(owners) => {
                            owners.insert(owner, handler.clone());
                        }
                        // Only this owner's own stale service route gets here (checked above).
                        Route::Service(_) => {
                            *route = Route::Entity(BTreeMap::from([(owner, handler.clone())]));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// The registered actions as `domain.name`, sorted.
    pub fn names(&self) -> Vec<String> {
        let map = self.routes.read().unwrap_or_else(PoisonError::into_inner);
        let mut names: Vec<String> = map.keys().cloned().collect();
        names.sort();
        names
    }

    /// The actions `owner` registered, as `domain.name`, sorted.
    pub fn actions_of(&self, owner: &str) -> Vec<String> {
        let map = self.routes.read().unwrap_or_else(PoisonError::into_inner);
        let mut names: Vec<String> = map
            .iter()
            .filter(|(_, route)| match route {
                Route::Service(h) => h.owner == owner,
                Route::Entity(owners) => owners.contains_key(owner),
            })
            .map(|(k, _)| k.clone())
            .collect();
        names.sort();
        names
    }

    /// Calls one plugin in its own task, so a panic or a hang becomes an error, not a crash.
    async fn invoke(
        key: &str,
        handler: Handler,
        call: ActionCall,
    ) -> Result<serde_json::Value, DispatchError> {
        let Handler { owner, plugin, ctx } = handler;
        let mut task = tokio::spawn(async move { plugin.call(&ctx, call).await });
        match tokio::time::timeout(CALL_TIMEOUT, &mut task).await {
            Err(_) => {
                task.abort();
                Err(DispatchError::Timeout {
                    action: key.to_owned(),
                    secs: CALL_TIMEOUT.as_secs(),
                })
            }
            Ok(Ok(result)) => result.map_err(DispatchError::Plugin),
            // A task that was cancelled (runtime shutting down) died just as a panic would.
            Ok(Err(_)) => Err(DispatchError::Panicked(owner.to_owned())),
        }
    }

    /// Splits an entity call into one call per owning plugin, in order of first appearance.
    fn plan_entity_call(
        &self,
        key: &str,
        owners: &BTreeMap<&'static str, Handler>,
        call: &ActionCall,
    ) -> Result<Vec<(Handler, Vec<EntityId>)>, DispatchError> {
        if call.target.is_empty() {
            return Err(DispatchError::NoTarget(key.to_owned()));
        }
        let mut groups: Vec<(Handler, Vec<EntityId>)> = Vec::new();
        for t in &call.target {
            let owner = self
                .owners
                .owner_of(t)
                .ok_or_else(|| DispatchError::UnknownEntity(t.to_string()))?;
            let handler = owners
                .get(owner)
                .ok_or_else(|| DispatchError::NotSupported {
                    entity: t.to_string(),
                    action: key.to_owned(),
                })?;
            match groups.iter_mut().find(|(h, _)| h.owner == owner) {
                Some((_, targets)) => targets.push(t.clone()),
                None => groups.push((handler.clone(), vec![t.clone()])),
            }
        }
        Ok(groups)
    }
}

#[async_trait]
impl ActionDispatcher for ActionRegistry {
    async fn call(&self, call: ActionCall) -> Result<serde_json::Value, DispatchError> {
        let key = format!("{}.{}", call.domain, call.name);
        // The lock is released before any await.
        let groups = {
            let map = self.routes.read().unwrap_or_else(PoisonError::into_inner);
            match map.get(&key) {
                None => return Err(DispatchError::UnknownAction(key)),
                Some(Route::Service(h)) => vec![(h.clone(), call.target.clone())],
                Some(Route::Entity(owners)) => self.plan_entity_call(&key, owners, &call)?,
            }
        };
        let mut responses = Vec::with_capacity(groups.len());
        for (handler, target) in groups {
            let owner = handler.owner;
            let sub = ActionCall {
                target,
                ..call.clone()
            };
            // Stop at the first error.
            responses.push((owner, Self::invoke(&key, handler, sub).await?));
        }
        if responses.len() == 1 {
            return Ok(responses.remove(0).1);
        }
        let mut map = serde_json::Map::new();
        for (owner, value) in responses {
            map.insert(owner.to_owned(), value);
        }
        Ok(serde_json::Value::Object(map))
    }
}
