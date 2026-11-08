//! The state machine: the current state of every entity, with Home Assistant's
//! `last_changed` / `last_updated` rules.

use std::collections::BTreeMap;
use std::sync::{Arc, PoisonError, RwLock};

use lar_plugin_api::{
    Attributes, EntityId, Event, MAX_STATE_LEN, PublishError, State, UNAVAILABLE,
};

use crate::StateReader;
use crate::bus::Bus;
use crate::clock::Clock;

/// Holds the current state of every entity.
///
/// The map is keyed by the entity id as a `String`, so `get(&str)` needs no
/// conversion and `all()` is sorted for free.
pub struct StateMachine {
    states: RwLock<BTreeMap<String, Arc<State>>>,
    bus: Bus,
    clock: Arc<dyn Clock>,
}

impl StateMachine {
    /// An empty state machine that emits on `bus` and stamps with `clock`.
    pub fn new(bus: Bus, clock: Arc<dyn Clock>) -> Self {
        Self {
            states: RwLock::new(BTreeMap::new()),
            bus,
            clock,
        }
    }

    /// Some(new) if anything changed, None if identical. Emits StateChanged.
    pub fn set(
        &self,
        id: &EntityId,
        state: impl Into<String>,
        attributes: Attributes,
    ) -> Result<Option<Arc<State>>, PublishError> {
        self.set_inner(id, state.into(), attributes)
    }

    /// Loads persisted states at startup, without events. Overwrites existing entries.
    pub fn restore(&self, states: Vec<State>) {
        let mut map = self.states.write().unwrap_or_else(PoisonError::into_inner);
        for s in states {
            map.insert(s.entity_id.as_str().to_owned(), Arc::new(s));
        }
    }

    /// Marks these entities `unavailable`, keeping their attributes.
    /// Unknown ids are skipped.
    pub fn mark_unavailable(&self, ids: &[EntityId]) {
        for id in ids {
            let attrs = {
                let map = self.states.read().unwrap_or_else(PoisonError::into_inner);
                match map.get(id.as_str()) {
                    Some(s) => s.attributes.clone(),
                    None => continue,
                }
            };
            // Cannot fail: "unavailable" is short.
            let _ = self.set_inner(id, UNAVAILABLE.to_owned(), attrs);
        }
    }

    fn set_inner(
        &self,
        id: &EntityId,
        state: String,
        attributes: Attributes,
    ) -> Result<Option<Arc<State>>, PublishError> {
        if state.chars().count() > MAX_STATE_LEN {
            return Err(PublishError::TooLong);
        }
        let now = self.clock.now();
        let mut map = self.states.write().unwrap_or_else(PoisonError::into_inner);
        let old = map.get(id.as_str()).cloned();
        let last_changed = match &old {
            Some(o) if o.state == state && o.attributes == attributes => return Ok(None),
            Some(o) if o.state == state => o.last_changed,
            _ => now,
        };
        let new = Arc::new(State {
            entity_id: id.clone(),
            state,
            attributes,
            last_changed,
            last_updated: now,
        });
        map.insert(id.as_str().to_owned(), Arc::clone(&new));
        // Send before releasing the lock, so two updates to one entity always reach the bus
        // (and the store) in the order they were applied. broadcast::send never blocks.
        self.bus.send(Event::StateChanged {
            entity_id: id.clone(),
            old,
            new: Arc::clone(&new),
        });
        drop(map);
        Ok(Some(new))
    }
}

impl StateReader for StateMachine {
    fn get(&self, entity_id: &str) -> Option<Arc<State>> {
        let map = self.states.read().unwrap_or_else(PoisonError::into_inner);
        map.get(entity_id).cloned()
    }

    fn all(&self) -> Vec<Arc<State>> {
        let map = self.states.read().unwrap_or_else(PoisonError::into_inner);
        map.values().cloned().collect()
    }
}
