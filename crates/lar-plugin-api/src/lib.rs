//! The contract between Lar's core and its integrations (Phase 0 plan section 5.4).

pub mod ctx;
pub mod integration;
#[cfg(feature = "testing")]
pub mod testing;
pub mod types;

pub use ctx::{Ctx, CtxBackend};
pub use integration::Integration;
pub use types::{
    ActionCall, ActionDesc, Attributes, EntityDesc, EntityId, Event, Health, InvalidEntityId,
    MAX_STATE_LEN, PluginConfig, PluginError, PublishError, Setup, State, UNAVAILABLE, UNKNOWN,
};
