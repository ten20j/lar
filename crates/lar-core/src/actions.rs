//! The action registry. Stub: card A2 implements it.

use async_trait::async_trait;
use lar_plugin_api::ActionCall;

use crate::{ActionDispatcher, DispatchError};

/// Maps `domain.name` to the plugin that handles it.
pub struct ActionRegistry {
    _private: (),
}

#[async_trait]
impl ActionDispatcher for ActionRegistry {
    async fn call(&self, _call: ActionCall) -> Result<serde_json::Value, DispatchError> {
        todo!("card A2")
    }
}
