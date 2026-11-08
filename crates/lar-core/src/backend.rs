//! The plugin-facing backend: ownership-checked publishing and health reporting.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use lar_plugin_api::{
    Attributes, BoxFuture, CtxBackend, EntityDesc, EntityId, Event, Health, PluginError,
    PublishError, UNKNOWN,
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
    /// Backs the plugins' kv namespaces; card A uses it.
    #[allow(dead_code)]
    kv: Arc<dyn Kv>,
    owned: RwLock<HashMap<&'static str, HashSet<EntityId>>>,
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
    pub fn owner_of(&self, _entity: &EntityId) -> Option<&'static str> {
        todo!("card A")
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
        _domain: &'static str,
        _entities: &[EntityDesc],
    ) -> Result<(), PublishError> {
        todo!("card A")
    }

    fn kv_get(
        &self,
        _domain: &'static str,
        _key: &str,
    ) -> BoxFuture<'static, Result<Option<Vec<u8>>, PluginError>> {
        todo!("card A")
    }

    fn kv_put(&self, _domain: &'static str, _key: &str, _value: Vec<u8>) {
        todo!("card A")
    }
}
