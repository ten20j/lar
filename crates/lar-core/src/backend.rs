//! The plugin-facing backend. Stub: card A2 implements it.

use lar_plugin_api::{Attributes, CtxBackend, EntityId, Health, PublishError};

/// Core's implementation of [`CtxBackend`].
pub struct CoreBackend {
    _private: (),
}

impl CtxBackend for CoreBackend {
    fn publish(
        &self,
        _domain: &'static str,
        _entity: &EntityId,
        _state: String,
        _attributes: Attributes,
    ) -> Result<(), PublishError> {
        todo!("card A2")
    }

    fn set_health(&self, _domain: &'static str, _health: Health) {
        todo!("card A2")
    }

    fn now(&self) -> jiff::Timestamp {
        todo!("card A2")
    }
}
