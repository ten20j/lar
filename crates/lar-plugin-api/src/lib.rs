//! The contract between Lar's core and its integrations (Phase 0 plan section 5.4, Phase 1 section 5.3).

pub mod ctx;
pub mod integration;
pub mod runs;
#[cfg(feature = "testing")]
pub mod testing;
pub mod types;

pub use ctx::{Ctx, CtxBackend};
pub use integration::Integration;
pub use runs::{AutomationInfo, RunOutcome, RunRecord, RunSummary, StepResult, StepTrace};
pub use types::{
    ActionCall, ActionDesc, ActionKind, Attributes, BoxFuture, EntityDesc, EntityId, Event, Health,
    InvalidEntityId, MAX_STATE_LEN, PluginConfig, PluginError, PublishError, Redactor, Setup,
    State, UNAVAILABLE, UNKNOWN, slugify,
};
