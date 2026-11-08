//! Lar's configuration model and loader (Phase 0 plan section 5.6).

pub mod load;
pub mod model;
pub mod secrets;

pub use load::load;
pub use model::{
    ActionStep, ApiConfig, Automation, Config, ConfigError, ConfigErrors, LarConfig, Mode,
    OneOrMany, StoreConfig, Target, Trigger,
};
