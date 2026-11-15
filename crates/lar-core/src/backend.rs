//! The plugin-facing backend: ownership-checked publishing and health reporting.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use lar_plugin_api::{
    Attributes, BoxFuture, CtxBackend, EntityDesc, EntityId, Event, Health, PluginError,
    PublishError, State, UNKNOWN,
};

use crate::bus::Bus;
use crate::clock::Clock;
use crate::kv::Kv;
use crate::state::StateMachine;

/// Core's implementation of [`CtxBackend`].
pub struct CoreBackend {
    states: Arc<StateMachine>,
    bus: Bus,
    clock: Arc<dyn Clock>,
    /// Backs the plugins' kv namespaces.
    kv: Arc<dyn Kv>,
    owned: RwLock<HashMap<&'static str, HashSet<EntityId>>>,
    /// Friendly names from declarations, used to fill in `friendly_name` on publish.
    names: RwLock<HashMap<EntityId, String>>,
    health: Mutex<HashMap<&'static str, Health>>,
}

impl CoreBackend {
    /// A backend that publishes into `states` and announces health changes on `bus`.
    pub fn new(
        states: Arc<StateMachine>,
        bus: Bus,
        clock: Arc<dyn Clock>,
        kv: Arc<dyn Kv>,
    ) -> Self {
        Self {
            states,
            bus,
            clock,
            kv,
            owned: RwLock::new(HashMap::new()),
            names: RwLock::new(HashMap::new()),
            health: Mutex::new(HashMap::new()),
        }
    }

    /// Records the entities `domain` declared and gives each without a state (restored or
    /// otherwise) the state `unknown`.
    pub fn declare(&self, domain: &'static str, ids: &[EntityId]) {
        {
            let mut owned = self.owned.write().unwrap_or_else(PoisonError::into_inner);
            owned.entry(domain).or_default().extend(ids.iter().cloned());
        }
        for id in ids {
            if crate::StateReader::get(self.states.as_ref(), id.as_str()).is_none() {
                // Cannot fail: "unknown" is short.
                let _ = self.states.set(id, UNKNOWN, Attributes::new());
            }
        }
    }

    /// The plugin that owns `entity`, if any.
    pub fn owner_of(&self, entity: &EntityId) -> Option<&'static str> {
        let owned = self.owned.read().unwrap_or_else(PoisonError::into_inner);
        owned
            .iter()
            .find(|(_, ids)| ids.contains(entity))
            .map(|(&domain, _)| domain)
    }

    /// Like [`declare`](Self::declare), and remembers each entity's name.
    pub fn declare_described(&self, domain: &'static str, entities: &[EntityDesc]) {
        self.remember_names(entities);
        let ids: Vec<EntityId> = entities.iter().map(|e| e.id.clone()).collect();
        self.declare(domain, &ids);
    }

    fn remember_names(&self, entities: &[EntityDesc]) {
        let mut names = self.names.write().unwrap_or_else(PoisonError::into_inner);
        for e in entities {
            if let Some(n) = &e.name {
                names.insert(e.id.clone(), n.clone());
            }
        }
    }

    /// The entities `domain` declared, sorted.
    pub fn entities(&self, domain: &'static str) -> Vec<EntityId> {
        let owned = self.owned.read().unwrap_or_else(PoisonError::into_inner);
        let mut ids: Vec<EntityId> = owned
            .get(domain)
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default();
        ids.sort();
        ids
    }

    /// Marks the given entities `unavailable`, keeping their attributes.
    pub fn mark_unavailable(&self, ids: &[EntityId]) {
        self.states.mark_unavailable(ids);
    }

    /// The last health `domain` reported, if any.
    pub fn health(&self, domain: &'static str) -> Option<Health> {
        let health = self.health.lock().unwrap_or_else(PoisonError::into_inner);
        health.get(domain).cloned()
    }
}

impl CtxBackend for CoreBackend {
    fn publish(
        &self,
        domain: &'static str,
        entity: &EntityId,
        state: String,
        attributes: Attributes,
    ) -> Result<(), PublishError> {
        let is_owner = {
            let owned = self.owned.read().unwrap_or_else(PoisonError::into_inner);
            owned.get(domain).is_some_and(|s| s.contains(entity))
        };
        if !is_owner {
            return Err(PublishError::NotOwned(entity.clone()));
        }
        let mut attributes = attributes;
        if !attributes.contains_key("friendly_name") {
            let names = self.names.read().unwrap_or_else(PoisonError::into_inner);
            if let Some(name) = names.get(entity) {
                attributes.insert("friendly_name".to_owned(), name.clone().into());
            }
        }
        self.states.set(entity, state, attributes).map(|_| ())
    }

    fn set_health(&self, domain: &'static str, health: Health) {
        let mut map = self.health.lock().unwrap_or_else(PoisonError::into_inner);
        if map.get(domain) == Some(&health) {
            return;
        }
        map.insert(domain, health.clone());
        // Sent under the lock so two changes reach the bus in the order they were applied;
        // broadcast::send never blocks.
        self.bus.send(Event::PluginHealth { domain, health });
    }

    fn now(&self) -> jiff::Timestamp {
        self.clock.now()
    }

    fn add_entities(
        &self,
        domain: &'static str,
        entities: &[EntityDesc],
    ) -> Result<(), PublishError> {
        {
            // One write lock for the check and the insert, so a concurrent add can't slip between.
            let mut owned = self.owned.write().unwrap_or_else(PoisonError::into_inner);
            for e in entities {
                if let Some((&owner, _)) = owned
                    .iter()
                    .find(|(d, ids)| **d != domain && ids.contains(&e.id))
                {
                    return Err(PublishError::OwnedByOther {
                        entity: e.id.clone(),
                        owner: owner.to_owned(),
                    });
                }
            }
            owned
                .entry(domain)
                .or_default()
                .extend(entities.iter().map(|e| e.id.clone()));
        }
        self.remember_names(entities);
        for e in entities {
            if crate::StateReader::get(self.states.as_ref(), e.id.as_str()).is_none() {
                // Cannot fail: "unknown" is short.
                let _ = self.states.set(&e.id, UNKNOWN, Attributes::new());
            }
        }
        Ok(())
    }

    fn kv_get(
        &self,
        domain: &'static str,
        key: &str,
    ) -> BoxFuture<'static, Result<Option<Vec<u8>>, PluginError>> {
        let fut = self.kv.get(&kv_key(domain, key));
        Box::pin(async move { fut.await.map_err(|e| PluginError::Other(e.into())) })
    }

    fn kv_put(&self, domain: &'static str, key: &str, value: Vec<u8>) {
        self.kv.put(&kv_key(domain, key), value);
    }

    fn state(&self, entity_id: &str) -> Option<Arc<State>> {
        crate::StateReader::get(self.states.as_ref(), entity_id)
    }

    fn subscribe(&self) -> tokio::sync::broadcast::Receiver<Event> {
        self.bus.subscribe()
    }
}

/// A plugin's key in the shared store, namespaced by its domain.
fn kv_key(domain: &str, key: &str) -> String {
    format!("plugin/{domain}/{key}")
}
