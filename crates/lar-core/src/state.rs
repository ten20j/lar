//! The state machine. Stub: card A1 implements it.

use std::sync::Arc;

use lar_plugin_api::{Attributes, EntityId, PublishError, State};

use crate::StateReader;
use crate::bus::Bus;
use crate::clock::Clock;

/// Holds the current state of every entity.
pub struct StateMachine {
    _private: (),
}

impl StateMachine {
    /// An empty state machine that emits on `bus` and stamps with `clock`.
    pub fn new(_bus: Bus, _clock: Arc<dyn Clock>) -> Self {
        todo!("card A1")
    }

    /// Some(new) if anything changed, None if identical. Emits StateChanged.
    pub fn set(
        &self,
        _id: &EntityId,
        _state: impl Into<String>,
        _attributes: Attributes,
    ) -> Result<Option<Arc<State>>, PublishError> {
        todo!("card A1")
    }

    /// Loads persisted states at startup, without events.
    pub fn restore(&self, _states: Vec<State>) {
        todo!("card A1")
    }

    /// Marks these entities `unavailable`, keeping their attributes.
    pub fn mark_unavailable(&self, _ids: &[EntityId]) {
        todo!("card A1")
    }
}

impl StateReader for StateMachine {
    fn get(&self, _entity_id: &str) -> Option<Arc<State>> {
        todo!("card A1")
    }

    fn all(&self) -> Vec<Arc<State>> {
        todo!("card A1")
    }
}
